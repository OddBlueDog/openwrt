//! Whether a device is in use, from what its connections carry.
//!
//! An open connection says nothing: a phone in a drawer holds dozens. So the
//! kernel's byte counts are read for each connection a device started to the
//! internet, and a device is in use while it moves more than the chatter of
//! an idle one, two readings running, until it is quiet for two.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::net::IpAddr;

use milkflint_sys::netlink::Address;

use crate::addresses::Addresses;

/// Bytes both ways in one tick that idle devices stay under: notifications,
/// keep-alives, a mail check.
pub const BUSY_BYTES: u64 = 64 * 1024;
/// Readings running that start and end use.
const TICKS: u8 = 2;
/// The shortest prefix taken for a network at home: a provider's own link
/// can be a far larger one, with half the internet in it.
const HOME_BITS: u8 = 48;

/// One connection, as `/proc/net/nf_conntrack` lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flow {
    /// Its protocol, addresses and ports, as one number.
    pub key: u64,
    /// Who started it, and where to.
    pub src: IpAddr,
    pub dst: IpAddr,
    /// Both ways; 0 if the kernel wasn't counting when it began.
    pub bytes: u64,
}

/// A line of `/proc/net/nf_conntrack`; none for one that isn't.
pub fn parse_flow(line: &str) -> Option<Flow> {
    let mut words = line.split_ascii_whitespace();
    let protocol = words.nth(3)?;
    let (mut src, mut dst, mut sport, mut dport) = (None, None, "", "");
    let mut bytes = 0_u64;
    // the first of each is the way it was started; then the reply's
    for word in words {
        let Some((key, value)) = word.split_once('=') else {
            continue;
        };
        match key {
            "src" if src.is_none() => src = value.parse().ok(),
            "dst" if dst.is_none() => dst = value.parse().ok(),
            "sport" if sport.is_empty() => sport = value,
            "dport" if dport.is_empty() => dport = value,
            "bytes" => bytes = bytes.saturating_add(value.parse().unwrap_or(0)),
            _ => {}
        }
    }
    let (src, dst) = (src?, dst?);
    let mut hasher = DefaultHasher::new();
    (protocol, src, dst, sport, dport).hash(&mut hasher);
    Some(Flow {
        key: hasher.finish(),
        src,
        dst,
        bytes,
    })
}

/// The router's own IPv6 networks, whose addresses are as public as any
/// other's; IPv4's at home are private.
#[derive(Debug, Default)]
pub struct Home(Vec<(u128, u128)>);

impl Home {
    /// From the addresses of its interfaces.
    pub fn new(addresses: &[Address]) -> Self {
        let network = |a: &Address| {
            let octets: [u8; 16] = a.address.as_deref()?.try_into().ok()?;
            let mask = u128::MAX.checked_shl(128_u32.checked_sub(a.prefixlen.into())?)?;
            (a.prefixlen >= HOME_BITS).then(|| (u128::from_be_bytes(octets) & mask, mask))
        };
        Self(addresses.iter().filter_map(network).collect())
    }

    fn has(&self, address: IpAddr) -> bool {
        let IpAddr::V6(address) = address else {
            return false;
        };
        self.0
            .iter()
            .any(|(network, mask)| address.to_bits() & mask == *network)
    }
}

/// Whether an address can be out on the internet: not a private one, nor
/// anything only a link or a site has.
const fn is_internet(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(a) => {
            !(a.is_private()
                || a.is_loopback()
                || a.is_link_local()
                || a.is_multicast()
                || a.is_broadcast()
                || a.is_unspecified())
        }
        IpAddr::V6(a) => {
            !(a.is_loopback()
                || a.is_unicast_link_local()
                || a.is_unique_local()
                || a.is_multicast()
                || a.is_unspecified())
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Use {
    busy: u8,
    quiet: u8,
    active: bool,
    /// Seconds that count only if use goes on.
    waiting: i64,
}

impl Use {
    /// Takes in one reading, `elapsed` seconds after the one before, and
    /// returns how many to count: none while idle, and at the start of use
    /// those that were waiting too.
    fn tick(&mut self, busy: bool, elapsed: i64) -> i64 {
        if busy {
            self.busy = self.busy.saturating_add(1);
            self.quiet = 0;
            self.waiting = self.waiting.saturating_add(elapsed);
        } else {
            self.quiet = self.quiet.saturating_add(1);
            self.busy = 0;
            self.waiting = 0;
        }
        if self.active {
            self.active = self.quiet < TICKS;
            self.waiting = 0;
            if self.active { elapsed } else { 0 }
        } else if self.busy >= TICKS {
            self.active = true;
            std::mem::take(&mut self.waiting)
        } else {
            0
        }
    }
}

/// Each device's use, from one reading of the connections to the next.
#[derive(Debug, Default)]
pub struct Meter {
    /// The bytes of each connection of the devices' at the last reading;
    /// none before the first.
    flows: Option<HashMap<u64, u64>>,
    devices: HashMap<[u8; 6], Use>,
}

impl Meter {
    /// Reads the connections there are now, a line each, for the devices
    /// whose `addresses` are known, `elapsed` seconds after the last
    /// reading. Returns the seconds to count for each of `macs`.
    pub fn read(
        &mut self,
        conntrack: impl Iterator<Item = String>,
        macs: &[[u8; 6]],
        addresses: &Addresses,
        home: &Home,
        elapsed: i64,
    ) -> HashMap<[u8; 6], i64> {
        let first = self.flows.is_none();
        let before = self.flows.take().unwrap_or_default();
        let mut now = HashMap::with_capacity(before.len());
        let mut moved: HashMap<[u8; 6], u64> = HashMap::new();
        for flow in conntrack.filter_map(|line| parse_flow(&line)) {
            let Some(mac) = addresses.owner(&flow.src) else {
                continue;
            };
            if home.has(flow.dst) || !is_internet(flow.dst) {
                continue;
            }
            let _ = now.insert(flow.key, flow.bytes);
            // a count that went back was set back, or is a new connection's
            // with the same ends: all of it is new
            let delta = before.get(&flow.key).map_or(flow.bytes, |&last| {
                flow.bytes.checked_sub(last).unwrap_or(flow.bytes)
            });
            let total = moved.entry(mac).or_default();
            *total = total.saturating_add(delta);
        }
        self.flows = Some(now);
        if first {
            return HashMap::new();
        }
        self.devices.retain(|mac, _| macs.contains(mac));
        macs.iter()
            .map(|mac| {
                let busy = moved.get(mac).is_some_and(|&b| b >= BUSY_BYTES);
                let device = self.devices.entry(*mac).or_default();
                (*mac, device.tick(busy, elapsed))
            })
            .collect()
    }

    /// Whether `mac` is in use.
    pub fn active(&self, mac: [u8; 6]) -> bool {
        self.devices.get(&mac).is_some_and(|u| u.active)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use std::net::Ipv6Addr;

    use milkflint_sys::netlink::Neighbor;

    use super::super::budget::TICK_S;
    use super::*;

    const KID: [u8; 6] = [2, 0, 0, 0, 0, 1];
    const MIB: u64 = 1 << 20;

    fn line(src: &str, dst: &str, port: u16, up: u64, down: u64) -> String {
        format!(
            "ipv4     2 tcp      6 431999 ESTABLISHED src={src} dst={dst} sport={port} \
             dport=443 packets=1 bytes={up} src={dst} dst=198.51.100.2 sport=443 \
             dport={port} packets=1 bytes={down} [ASSURED] mark=0 zone=0 use=2\n"
        )
    }

    #[test]
    fn a_line_is_who_started_it_where_to_and_both_ways_bytes() {
        let flow = parse_flow(&line("192.168.1.10", "203.0.113.9", 5000, 100, 900)).unwrap();
        assert_eq!(flow.src, "192.168.1.10".parse::<IpAddr>().unwrap());
        assert_eq!(flow.dst, "203.0.113.9".parse::<IpAddr>().unwrap());
        assert_eq!(flow.bytes, 1000);
        let other = parse_flow(&line("192.168.1.10", "203.0.113.9", 5001, 0, 0)).unwrap();
        assert_ne!(flow.key, other.key);
        // no counts yet, v6, and things that are no connection
        let v6 = "ipv6     10 udp      17 29 src=2001:db8::10 dst=2001:db8:ffff::1 sport=1 dport=2";
        assert_eq!(parse_flow(v6).unwrap().bytes, 0);
        for text in [
            "",
            "ipv4 2 tcp 6",
            "ipv4 2 tcp 6 1 src=nonsense dst=1.2.3.4",
        ] {
            assert_eq!(parse_flow(text), None, "{text}");
        }
    }

    /// The kid's device at its addresses.
    fn kids() -> Addresses {
        let at = |address: &str| Neighbor {
            family: 2,
            ifindex: 3,
            state: 2,
            dst: Some(address.parse().unwrap()),
            lladdr: Some(KID.to_vec()),
            confirmed: None,
        };
        let mut known = Addresses::default();
        assert!(known.learn(&[at("192.168.1.10"), at("2001:db8:1::10")], |_| true));
        known
    }

    /// A device in use or not, read again and again.
    struct Readings {
        meter: Meter,
        home: Home,
    }

    impl Readings {
        /// The first reading: where counting starts from.
        fn from(text: &str, home: Home) -> Self {
            let mut meter = Meter::default();
            let lines = text.lines().map(str::to_owned);
            assert!(meter.read(lines, &[KID], &kids(), &home, 0).is_empty());
            Self { meter, home }
        }

        /// The seconds to count of the `elapsed` ones since the last.
        fn then(&mut self, text: &str, elapsed: i64) -> i64 {
            let lines = text.lines().map(str::to_owned);
            self.meter.read(lines, &[KID], &kids(), &self.home, elapsed)[&KID]
        }
    }

    /// One connection from `src` to `dst` that has carried `total`.
    fn carried(src: &str, dst: &str, total: u64) -> String {
        line(src, dst, 5000, 0, total)
    }

    /// The seconds counted over readings of one connection with these
    /// totals, 30 seconds apart.
    fn counted(dst: &str, totals: &[u64]) -> Vec<i64> {
        let text = |total: &u64| carried("192.168.1.10", dst, *total);
        let (first, others) = totals.split_first().unwrap();
        let mut readings = Readings::from(&text(first), Home::default());
        others.iter().map(|t| readings.then(&text(t), 30)).collect()
    }

    #[test]
    fn use_takes_two_busy_ticks_to_start_and_two_quiet_ones_to_end() {
        assert_eq!(
            counted("203.0.113.9", &[50, 51, 52, 53, 53, 53].map(|n| n * MIB)),
            [0, 60, 30, 30, 0]
        );
        // one burst is not use
        assert_eq!(
            counted("203.0.113.9", &[0, MIB, MIB, 2 * MIB, 2 * MIB]),
            [0; 4]
        );
    }

    #[test]
    fn what_counts_is_the_time_that_passed() {
        let text = |n| carried("192.168.1.10", "203.0.113.9", n * MIB);
        let mut readings = Readings::from(&text(0), Home::default());
        // held up between two of them: that long is counted
        assert_eq!(readings.then(&text(1), 29), 0);
        assert_eq!(readings.then(&text(2), 45), 29 + 45);
        assert_eq!(readings.then(&text(3), 31), 31);
        // what waited for use that didn't go on is not counted later
        for (n, counts) in [(3, 30), (3, 0), (4, 0), (4, 0), (5, 0), (6, 60)] {
            assert_eq!(readings.then(&text(n), 30), counts, "{n}");
        }
    }

    #[test]
    fn an_idle_devices_chatter_and_the_network_at_home_count_for_nothing() {
        assert_eq!(counted("203.0.113.9", &[0, 1000, 2000, 3000]), [0; 3]);
        assert_eq!(counted("192.168.9.5", &[0, MIB, 2 * MIB, 3 * MIB]), [0; 3]);
    }

    #[test]
    fn public_ipv6_addresses_at_home_are_not_the_internet() {
        let own = |address: &str, prefixlen| Address {
            family: 10,
            prefixlen,
            ifindex: 3,
            address: Some(address.parse::<Ipv6Addr>().unwrap().octets().to_vec()),
            local: None,
        };
        let count = |dst: &str| {
            let home = Home::new(&[
                own("2001:db8:1::1", 64),
                own("2001:db8:1:10::1", 60),
                // a provider's link that has half its network on it
                own("2001:db8:ffff::2", 32),
            ]);
            let text = |n| carried("2001:db8:1::10", dst, n * MIB);
            let mut readings = Readings::from(&text(0), home);
            let _ = readings.then(&text(1), 30);
            readings.then(&text(2), 30)
        };
        assert_eq!(count("2001:db8:1::20"), 0);
        assert_eq!(count("2001:db8:1:1f::20"), 0);
        assert_eq!(count("2001:db8:2::20"), 60);
    }

    /// Ten minutes of music, with every connection's count set back every 30
    /// seconds, wherever that falls between two readings. Times here are in
    /// half seconds, readings on the whole ones.
    #[test]
    fn a_steady_stream_counts_whenever_the_counts_are_set_back() {
        const EVERY: u64 = 60;
        const LASTS: u64 = 1200;
        const RATE: u64 = 8 * 1024;
        let tick = u64::try_from(TICK_S).unwrap() * 2;
        let whenever = (tick..tick * 2).flat_map(|s| (1..EVERY).step_by(2).map(move |b| (s, b)));
        for (start, set_back) in whenever {
            let text = |now: u64| {
                let next = (now + EVERY - set_back) / EVERY * EVERY + set_back;
                let from = next.saturating_sub(EVERY).max(start);
                let bytes = now.min(start + LASTS).saturating_sub(from) * RATE;
                carried("192.168.1.10", "203.0.113.9", bytes)
            };
            let mut readings = Readings::from(&text(0), Home::default());
            let counted: i64 = (1..40)
                .map(|n| readings.then(&text(n * tick), TICK_S))
                .sum();
            // it may start a reading or two late, and ends one late
            assert!(
                (560..=640).contains(&counted),
                "from {start}, set back at {set_back}: {counted}"
            );
        }
    }

    #[test]
    fn a_count_that_goes_back_is_all_new() {
        assert_eq!(
            counted("203.0.113.9", &[90 * MIB, MIB, 2 * MIB, MIB]),
            [0, 60, 30]
        );
    }

    #[test]
    fn only_the_counted_devices_connections_are_kept() {
        let ours = carried("192.168.1.10", "203.0.113.9", 0);
        let others: String = (0..500)
            .map(|port| line("192.168.1.99", "203.0.113.9", port, 0, MIB))
            .collect();
        let readings = Readings::from(&format!("{others}{ours}"), Home::default());
        assert_eq!(readings.meter.flows.map(|flows| flows.len()), Some(1));
    }

    #[test]
    fn a_device_no_longer_counted_is_forgotten() {
        let text = |n| carried("192.168.1.10", "203.0.113.9", n * MIB);
        let mut readings = Readings::from(&text(0), Home::default());
        for n in 1..=2 {
            let _ = readings.then(&text(n), 30);
        }
        let mut meter = readings.meter;
        assert!(meter.active(KID));
        let none = meter.read(std::iter::empty(), &[], &kids(), &Home::default(), 30);
        assert!(none.is_empty());
        assert!(!meter.active(KID));
    }
}
