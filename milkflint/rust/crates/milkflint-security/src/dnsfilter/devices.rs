//! Who asked: the device behind each address the filter counts, by the
//! name the other pages give it.
//!
//! A device's name is the one All devices shows (`ui/src/lib/api/names.ts`,
//! `namesFromRouter`): the name given it there (its first dhcp host section
//! with one), else the one its DHCP lease holds, an IPv4 lease's before an
//! IPv6 one's. An address is a device's by the neighbour table (the MAC
//! using it now, IPv4 and IPv6 alike), else by a lease: dnsmasq's, and
//! odhcpd's (`DHCPv6`, and IPv4 where odhcpd hands those out). A `DHCPv6`
//! lease holds a DUID, not a MAC: it is the device's the neighbour table
//! has at one of its addresses, else the one its DUID holds, as All devices
//! places it.
//!
//! So a device that asks over IPv4 and IPv6 is one device, under its name;
//! one without a name goes by its IPv4 address, as All devices shows it,
//! and an address no device is known by, by itself.
//!
//! Nothing here reads a file: the service hands in what it read.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use milkflint_core::names::{format_mac, parse_mac};
use milkflint_sys::netlink::Neighbor;
use milkflint_sys::uci::{Package, as_list};
use serde::Serialize;

/// A device's address from the front's 16 octets: IPv4 when mapped.
pub fn address(octets: [u8; 16]) -> IpAddr {
    let v6 = Ipv6Addr::from(octets);
    v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4)
}

/// A MAC as the pages write it (`aa:bb:…`, lower case); none for one that
/// isn't, or is all zeros.
fn mac(text: &str) -> Option<String> {
    parse_mac(text)
        .filter(|m| *m != [0; 6])
        .map(|m| format_mac(&m))
}

/// The MAC in a DUID (hex, as odhcpd writes it): a `DUID-LLT`'s or a
/// `DUID-LL`'s on Ethernet (`0001 0001 <time> <mac>`, `0003 0001 <mac>`).
fn duid_mac(duid: &str) -> Option<String> {
    let hex = match duid.len() {
        28 if duid.starts_with("00010001") => duid.get(16..)?,
        20 if duid.starts_with("00030001") => duid.get(8..)?,
        _ => return None,
    };
    let pairs: Option<Vec<&str>> = hex
        .as_bytes()
        .chunks(2)
        .map(|pair| core::str::from_utf8(pair).ok())
        .collect();
    mac(&pairs?.join(":"))
}

/// A DHCP lease, as the devices' names and addresses need it.
#[derive(Debug)]
struct Lease {
    /// The MAC it was given to: dnsmasq's, odhcpd's for IPv4, the one in a
    /// `DHCPv6` lease's DUID (then the neighbour table's, where it has one).
    mac: Option<String>,
    /// Its addresses: a `DHCPv6` lease's own, not a prefix it delegates.
    addresses: Vec<IpAddr>,
    /// The name the device sent.
    name: Option<String>,
    /// When it runs out, as its file has it: the higher, the newer
    /// (`u64::MAX`: never).
    until: u64,
    /// An IPv4 lease, else a `DHCPv6` one.
    v4: bool,
}

/// dnsmasq's leases (`expiry mac address name client-id`; `*`: no name;
/// an expiry of 0: never). Its `DHCPv6` ones, which hold no MAC, are left
/// out: odhcpd serves those here.
fn dnsmasq_leases(text: &str) -> impl Iterator<Item = Lease> + '_ {
    text.lines().filter_map(|line| {
        let mut f = line.split_ascii_whitespace();
        let (expiry, owner, ip, name) = (f.next()?, f.next()?, f.next()?, f.next()?);
        let until = match expiry.parse::<u64>().ok()? {
            0 => u64::MAX,
            secs => secs,
        };
        Some(Lease {
            mac: Some(mac(owner)?),
            addresses: vec![IpAddr::V4(ip.parse::<Ipv4Addr>().ok()?)],
            name: (name != "*").then(|| name.to_owned()),
            until,
            v4: true,
        })
    })
}

/// A name from odhcpd's lease file: its first label; none for `-`, or for
/// one odhcpd marked broken or wrote with an escaped character (`\x20`).
fn odhcpd_name(word: &str) -> Option<String> {
    if word == "-" || word.contains('\\') {
        return None;
    }
    word.split('.')
        .next()
        .filter(|label| !label.is_empty())
        .map(str::to_owned)
}

/// odhcpd's leases, its lease file's lines that begin with a `#`:
///
/// ```text
/// # <interface> <duid> <iaid> <name> <until> <id> <length> <address>/128 …
/// # <interface> <mac> ipv4 <name> <until> <id> 32 <address>/32
/// ```
///
/// for `DHCPv6` and for IPv4 (where odhcpd hands those out). A delegated
/// prefix's length is not 128: none of its addresses is the device's. An
/// until of -1: never.
fn odhcpd_leases(text: &str) -> impl Iterator<Item = Lease> + '_ {
    text.lines().filter_map(|line| {
        let mut f = line.strip_prefix("# ")?.split_ascii_whitespace();
        let (_interface, id, iaid, name, until) =
            (f.next()?, f.next()?, f.next()?, f.next()?, f.next()?);
        let (_assigned, _length) = (f.next()?, f.next()?);
        let v4 = iaid == "ipv4";
        let whole = if v4 { "32" } else { "128" };
        let addresses: Vec<IpAddr> = f
            .filter_map(|a| {
                let (ip, length) = a.split_once('/')?;
                let ip = ip.parse::<IpAddr>().ok()?;
                (length == whole && ip.is_ipv4() == v4).then_some(ip)
            })
            .collect();
        Some(Lease {
            mac: if v4 { mac(id) } else { duid_mac(id) },
            addresses,
            name: odhcpd_name(name),
            until: u64::try_from(until.parse::<i64>().ok()?).unwrap_or(u64::MAX),
            v4,
        })
    })
}

/// The devices behind the addresses that ask, as one read of the router
/// found them.
#[derive(Debug, Default)]
pub struct Devices {
    /// Address -> the MAC of the device that has it.
    owner: HashMap<IpAddr, String>,
    /// MAC -> its name.
    names: HashMap<String, String>,
    /// MAC -> the IPv4 address it goes by.
    shown: HashMap<String, IpAddr>,
    /// Address -> the name of its `DHCPv6` lease, for an address no MAC is
    /// known for.
    unplaced: HashMap<IpAddr, String>,
}

/// The device behind an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Device<'a> {
    /// Its MAC, where the router knows it.
    pub mac: Option<&'a str>,
    /// Its name, where it has one.
    pub name: Option<&'a str>,
    /// The address it goes by: its IPv4 address where it has one, else the
    /// one it asked from.
    pub shown: IpAddr,
}

/// A row of the busiest devices: the addresses of one device, added up;
/// `top`'s row as it is sent (the addresses as text).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Busiest {
    /// The address it goes by (its IPv4 address where it has one, else the
    /// lowest it asked from): the row's key, and what the page shows when
    /// it has no name.
    pub key: IpAddr,
    /// Its name, where it has one.
    pub name: Option<String>,
    /// Its MAC, where the router knows it.
    pub mac: Option<String>,
    /// The addresses it asked from, lowest first (IPv4 before IPv6).
    pub addresses: Vec<IpAddr>,
    /// Its lookups counted.
    pub count: u32,
    /// The most the count can be over the truth by.
    pub over: u32,
    /// Its lookups blocked.
    pub blocked: u32,
}

/// What a device's addresses are added up under.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Who<'a> {
    Mac(&'a str),
    Address(IpAddr),
}

impl Devices {
    /// The devices from the neighbour table (both families), dnsmasq's
    /// lease file, odhcpd's and the dhcp config.
    pub fn new(
        neighbours: &[Neighbor],
        dnsmasq: &str,
        odhcpd: &str,
        dhcp: Option<&Package>,
    ) -> Self {
        let mut owner: HashMap<IpAddr, String> = HashMap::new();
        for n in neighbours.iter().filter(|n| n.listed_by_ip_neigh()) {
            if let (Some(ip), Some(m)) = (n.dst, n.lladdr_text().as_deref().and_then(mac)) {
                let _ = owner.entry(ip).or_insert(m);
            }
        }
        let mut leases: Vec<Lease> = dnsmasq_leases(dnsmasq)
            .chain(odhcpd_leases(odhcpd))
            .collect();
        // a DHCPv6 lease is the device's the neighbour table has at one of
        // its addresses (the MAC it uses now), else its DUID's
        for l in leases.iter_mut().filter(|l| !l.v4) {
            if let Some(m) = l.addresses.iter().find_map(|a| owner.get(a)) {
                l.mac = Some(m.clone());
            }
        }
        // newest first: a device's name and address are its newest lease's
        leases.sort_by_key(|l| core::cmp::Reverse(l.until));
        for l in &leases {
            if let Some(m) = &l.mac {
                for a in &l.addresses {
                    let _ = owner.entry(*a).or_insert_with(|| m.clone());
                }
            }
        }

        let mut names: HashMap<String, String> = HashMap::new();
        // the name given on All devices: a device with a fixed address on
        // several networks has a section on each, and its first with a
        // name names it
        for (_, h) in dhcp.into_iter().flat_map(|p| p.of_type("host")) {
            let Some(name) = h.get_str("name").filter(|n| !n.is_empty()) else {
                continue;
            };
            for m in as_list(h.get("mac")).iter().filter_map(|m| mac(m)) {
                let _ = names.entry(m).or_insert_with(|| name.to_owned());
            }
        }
        // else its leases', IPv4's before DHCPv6's
        for v4 in [true, false] {
            for l in leases.iter().filter(|l| l.v4 == v4) {
                if let (Some(m), Some(name)) = (&l.mac, &l.name) {
                    let _ = names.entry(m.clone()).or_insert_with(|| name.clone());
                }
            }
        }
        let mut unplaced: HashMap<IpAddr, String> = HashMap::new();
        for l in leases.iter().filter(|l| l.mac.is_none()) {
            if let Some(name) = &l.name {
                for a in &l.addresses {
                    let _ = unplaced.entry(*a).or_insert_with(|| name.clone());
                }
            }
        }

        // the IPv4 address a device goes by: its newest lease's that is
        // still its own, else its lowest in the neighbour table
        let mut shown: HashMap<String, IpAddr> = HashMap::new();
        for l in leases.iter().filter(|l| l.v4) {
            if let Some(m) = &l.mac
                && let Some(a) = l.addresses.iter().find(|a| owner.get(*a) == Some(m))
            {
                let _ = shown.entry(m.clone()).or_insert(*a);
            }
        }
        let mut v4: Vec<(&String, IpAddr)> = owner
            .iter()
            .filter(|(a, _)| a.is_ipv4())
            .map(|(a, m)| (m, *a))
            .collect();
        v4.sort_unstable();
        for (m, a) in v4 {
            let _ = shown.entry(m.clone()).or_insert(a);
        }

        Self {
            owner,
            names,
            shown,
            unplaced,
        }
    }

    /// The device behind `address`.
    pub fn of(&self, address: IpAddr) -> Device<'_> {
        self.owner.get(&address).map_or_else(
            || Device {
                mac: None,
                name: self.unplaced.get(&address).map(String::as_str),
                shown: address,
            },
            |m| Device {
                mac: Some(m.as_str()),
                name: self.names.get(m).map(String::as_str),
                shown: self.shown.get(m).copied().unwrap_or(address),
            },
        )
    }

    /// What a row of the last lookups shows for the device at `address`:
    /// its name, else the address it goes by.
    pub fn label(&self, address: IpAddr) -> String {
        let d = self.of(address);
        d.name.map_or_else(|| d.shown.to_string(), str::to_owned)
    }

    /// The busiest devices from the front's counts by address (`address,
    /// count, over, blocked`; an address can come more than once, once for
    /// each half of the day): each device's addresses as one row, added
    /// up, the busiest first.
    pub fn busiest(
        &self,
        counted: impl IntoIterator<Item = (IpAddr, u32, u32, u32)>,
    ) -> Vec<Busiest> {
        let mut rows: HashMap<Who<'_>, Busiest> = HashMap::new();
        for (address, count, over, blocked) in counted {
            let d = self.of(address);
            let row = rows
                .entry(d.mac.map_or(Who::Address(address), Who::Mac))
                .or_insert_with(|| Busiest {
                    key: d.shown,
                    name: d.name.map(str::to_owned),
                    mac: d.mac.map(str::to_owned),
                    addresses: Vec::new(),
                    count: 0,
                    over: 0,
                    blocked: 0,
                });
            if !row.addresses.contains(&address) {
                row.addresses.push(address);
            }
            row.count = row.count.saturating_add(count);
            row.over = row.over.saturating_add(over);
            row.blocked = row.blocked.saturating_add(blocked);
        }
        let mut rows: Vec<Busiest> = rows
            .into_values()
            .map(|mut r| {
                r.addresses.sort_unstable();
                // one with no IPv4 address goes by its lowest that asked,
                // whichever came first
                if r.mac.as_ref().is_some_and(|m| !self.shown.contains_key(m)) {
                    r.key = r.addresses.first().copied().unwrap_or(r.key);
                }
                r
            })
            .collect();
        rows.sort_by(|a, b| b.count.cmp(&a.count).then(a.key.cmp(&b.key)));
        rows
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::shadow_unrelated, reason = "tests")]
mod tests {
    use super::*;

    const REACHABLE: u16 = 0x02;
    const STALE: u16 = 0x04;
    const FAILED: u16 = 0x20;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    /// A neighbour table entry, as the kernel's dump has it.
    fn neighbour(at: &str, lladdr: Option<&str>, state: u16) -> Neighbor {
        let dst = ip(at);
        Neighbor {
            family: if dst.is_ipv4() { 2 } else { 10 },
            ifindex: 4,
            state,
            dst: Some(dst),
            lladdr: lladdr.map(|m| parse_mac(m).unwrap().to_vec()),
            confirmed: None,
        }
    }

    fn dhcp(text: &str) -> Package {
        Package::parse("dhcp", text).unwrap()
    }

    /// A laptop with a lease and a name, a phone with a private MAC and no
    /// name (`*`), each also asking over IPv6 (a ULA and a global address),
    /// and an address whose entry failed.
    const LEASES: &str = "\
1765400000 00:00:5e:00:53:01 192.168.1.20 laptop 01:00:00:5e:00:53:01
1765400100 02:00:00:00:00:02 192.168.1.21 * 01:02:00:00:00:00:02
";

    fn household() -> Vec<Neighbor> {
        vec![
            neighbour("192.168.1.20", Some("00:00:5e:00:53:01"), REACHABLE),
            neighbour("fd12:3456:789a:1::20", Some("00:00:5E:00:53:01"), STALE),
            neighbour("2001:db8:1::a1", Some("00:00:5e:00:53:01"), REACHABLE),
            neighbour("192.168.1.21", Some("02:00:00:00:00:02"), REACHABLE),
            neighbour("fd12:3456:789a:1::b2", Some("02:00:00:00:00:02"), STALE),
            neighbour("fd12:3456:789a:1::dead", None, FAILED),
        ]
    }

    #[test]
    fn a_devices_ipv4_and_ipv6_lookups_are_one_row_under_its_name() {
        let d = Devices::new(&household(), LEASES, "", None);
        let rows = d.busiest([
            (ip("fd12:3456:789a:1::20"), 300, 1, 10),
            (ip("192.168.1.20"), 48, 0, 2),
            // the same address again: the day's other half
            (ip("fd12:3456:789a:1::20"), 41, 0, 0),
            (ip("2001:db8:1::a1"), 5, 0, 0),
            (ip("192.168.1.21"), 7, 0, 1),
            (ip("fd12:3456:789a:1::b2"), 9, 0, 0),
            (ip("fd12:3456:789a:1::dead"), 3, 0, 0),
        ]);
        assert_eq!(
            rows,
            [
                Busiest {
                    key: ip("192.168.1.20"),
                    name: Some("laptop".to_owned()),
                    mac: Some("00:00:5e:00:53:01".to_owned()),
                    addresses: vec![
                        ip("192.168.1.20"),
                        ip("2001:db8:1::a1"),
                        ip("fd12:3456:789a:1::20")
                    ],
                    count: 394,
                    over: 1,
                    blocked: 12,
                },
                // no name: it goes by its IPv4 address, as All devices shows it
                Busiest {
                    key: ip("192.168.1.21"),
                    name: None,
                    mac: Some("02:00:00:00:00:02".to_owned()),
                    addresses: vec![ip("192.168.1.21"), ip("fd12:3456:789a:1::b2")],
                    count: 16,
                    over: 0,
                    blocked: 1,
                },
                // no MAC: by itself, as before
                Busiest {
                    key: ip("fd12:3456:789a:1::dead"),
                    name: None,
                    mac: None,
                    addresses: vec![ip("fd12:3456:789a:1::dead")],
                    count: 3,
                    over: 0,
                    blocked: 0,
                },
            ]
        );
        // the last lookups: the name, else the address the device goes by
        assert_eq!(d.label(ip("fd12:3456:789a:1::20")), "laptop");
        assert_eq!(d.label(ip("fd12:3456:789a:1::b2")), "192.168.1.21");
        assert_eq!(
            d.label(ip("fd12:3456:789a:1::dead")),
            "fd12:3456:789a:1::dead"
        );
        assert_eq!(d.label(ip("192.0.2.9")), "192.0.2.9");
        // nothing read: each address by itself
        let none = Devices::default();
        assert_eq!(none.label(ip("192.168.1.20")), "192.168.1.20");
        assert_eq!(none.busiest([(ip("192.168.1.20"), 1, 0, 0)])[0].mac, None);
    }

    #[test]
    fn the_name_given_on_all_devices_comes_before_the_leases() {
        let config = dhcp(
            "config host\n\toption name ''\n\toption mac '00:00:5e:00:53:01'\n\
             config host\n\toption name 'work-laptop'\n\toption mac '00:00:5E:00:53:01 02:00:00:00:00:02'\n\toption ip '192.168.1.20'\n\
             config host\n\toption name 'laptop-guest'\n\toption mac '00:00:5e:00:53:01'\n\toption ip '192.168.2.20'\n\
             config host\n\toption name 'printer'\n\tlist mac '00:00:5e:00:53:07'\n",
        );
        let mut table = household();
        table.push(neighbour("192.168.1.7", Some("00:00:5e:00:53:07"), STALE));
        let d = Devices::new(&table, LEASES, "", Some(&config));
        // a section with no name erases none; the first with one names it,
        // before its lease's
        assert_eq!(d.of(ip("fd12:3456:789a:1::20")).name, Some("work-laptop"));
        // one section can hold several MACs (in one value, or a list)
        assert_eq!(d.label(ip("192.168.1.21")), "work-laptop");
        assert_eq!(d.label(ip("192.168.1.7")), "printer");
        // no device at an address: no name
        assert_eq!(d.label(ip("192.168.1.8")), "192.168.1.8");
    }

    #[test]
    fn a_dhcpv6_lease_places_the_addresses_the_neighbour_table_lost() {
        let odhcpd = "\
# br-lan 000100012f3a4b5c00005e005301 1a2b3c4d laptop 1765400000 20 128 fd12:3456:789a:1::120/128 2001:db8:1::120/128
# br-lan 00030001020000000003 5 tablet.lan 1765400000 30 128 fd12:3456:789a:1::30/128
# br-lan 0002000000090102030405 6 desktop-x.lan 1765400000 40 128 fd12:3456:789a:1::40/128
# br-lan 0004aabbccddeeff00112233445566778899 7 broken\\x20my\\x20pc 1765400000 41 128 fd12:3456:789a:1::41/128
# br-lan 000100012f3a4b5c00005e005309 8 - 1765400000 42 128 fd12:3456:789a:1::b2/128 fd12:3456:789a:1::42/128
# br-lan 0003000100005e005308 9 router2 1765400000 1 56 2001:db8:2::/56
# br-lan 00:00:5e:00:53:05 ipv4 printer 1765400000 c0a80105 32 192.168.1.5/32
not a lease
";
        let d = Devices::new(&household(), LEASES, odhcpd, None);
        // the neighbour table lost ::120 (its entry gone), the DUID holds
        // the laptop's MAC: the laptop's
        assert_eq!(d.label(ip("fd12:3456:789a:1::120")), "laptop");
        assert_eq!(d.label(ip("2001:db8:1::120")), "laptop");
        // a DUID-LL, and a name with a domain: its first label
        assert_eq!(
            d.of(ip("fd12:3456:789a:1::30")).mac,
            Some("02:00:00:00:00:03")
        );
        assert_eq!(d.label(ip("fd12:3456:789a:1::30")), "tablet");
        // a DUID with no MAC: the lease's name for its address
        assert_eq!(d.of(ip("fd12:3456:789a:1::40")).mac, None);
        assert_eq!(d.label(ip("fd12:3456:789a:1::40")), "desktop-x");
        // a name odhcpd marked broken: none
        assert_eq!(d.label(ip("fd12:3456:789a:1::41")), "fd12:3456:789a:1::41");
        // a lease with one address the neighbour table has: all of them the
        // MAC's it saw there, not the DUID's
        assert_eq!(d.label(ip("fd12:3456:789a:1::42")), "192.168.1.21");
        // a delegated prefix is no device's address
        assert_eq!(d.of(ip("2001:db8:2::")).mac, None);
        // odhcpd's IPv4 leases, where it hands those out
        assert_eq!(d.label(ip("192.168.1.5")), "printer");
    }

    #[test]
    fn an_ipv4_leases_name_comes_before_a_dhcpv6_ones() {
        let odhcpd = "# br-lan 000100012f3a4b5c00005e005301 1 LAPTOP-V6 1765400000 20 128 fd12:3456:789a:1::120/128\n";
        let d = Devices::new(&household(), LEASES, odhcpd, None);
        assert_eq!(d.label(ip("fd12:3456:789a:1::120")), "laptop");
    }

    #[test]
    fn the_neighbour_table_wins_over_an_old_lease() {
        // .30 was the old phone's; the neighbour table has it at another
        // MAC now, and the old phone at no address of its own
        let leases = "\
1765400200 00:00:5e:00:53:0a 192.168.1.30 old-phone *
1765400400 00:00:5e:00:53:0b 192.168.1.34 nas *
0 00:00:5e:00:53:0b 192.168.1.31 nas *
1765400300 00:00:5e:00:53:0c 192.168.1.32 tv *
1765400000 00:00:5e:00:53:0c 192.168.1.33 tv *
duid 00:01:00:01:2f:3a:4b:5c:00:00:5e:00:53:01
1765400000 1234 fd12:3456:789a:1::99 dnsmasq-v6 00:01:00:01
";
        let table = [
            neighbour("192.168.1.30", Some("00:00:5e:00:53:0d"), REACHABLE),
            neighbour("192.168.1.33", Some("00:00:5e:00:53:0c"), REACHABLE),
            neighbour("192.168.1.40", Some("00:00:5e:00:53:0e"), STALE),
            neighbour("192.168.1.41", Some("00:00:5e:00:53:0e"), STALE),
            neighbour("fd12:3456:789a:1::e", Some("00:00:5e:00:53:0e"), STALE),
            neighbour("192.168.1.50", Some("00:00:00:00:00:00"), REACHABLE),
        ];
        let d = Devices::new(&table, leases, "", None);
        assert_eq!(d.of(ip("192.168.1.30")).mac, Some("00:00:5e:00:53:0d"));
        assert_eq!(d.label(ip("192.168.1.30")), "192.168.1.30");
        // a device with two leases goes by its newest's address; one that
        // never runs out (0) is the newest
        assert_eq!(d.of(ip("192.168.1.33")).shown, ip("192.168.1.32"));
        assert_eq!(d.of(ip("192.168.1.34")).shown, ip("192.168.1.31"));
        assert_eq!(d.label(ip("192.168.1.34")), "nas");
        // with none, by its lowest IPv4 address in the table
        assert_eq!(d.label(ip("fd12:3456:789a:1::e")), "192.168.1.40");
        // all zeros is no MAC; dnsmasq's DHCPv6 lines hold none either
        assert_eq!(d.of(ip("192.168.1.50")).mac, None);
        assert_eq!(d.of(ip("fd12:3456:789a:1::99")).mac, None);
    }

    #[test]
    fn a_device_with_no_ipv4_address_goes_by_its_lowest_that_asked() {
        let table = [
            neighbour("fd12:3456:789a:1::f2", Some("00:00:5e:00:53:0f"), STALE),
            neighbour("fd12:3456:789a:1::f1", Some("00:00:5e:00:53:0f"), REACHABLE),
        ];
        let d = Devices::new(&table, "", "", None);
        let rows = d.busiest([
            (ip("fd12:3456:789a:1::f2"), 2, 0, 0),
            (ip("fd12:3456:789a:1::f1"), 1, 0, 0),
        ]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].key, ip("fd12:3456:789a:1::f1"));
        assert_eq!(rows[0].count, 3);
    }

    #[test]
    fn a_devices_address_from_the_fronts_octets() {
        assert_eq!(
            address([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 192, 168, 1, 50]),
            ip("192.168.1.50")
        );
        assert_eq!(address(Ipv6Addr::LOCALHOST.octets()), ip("::1"));
        assert_eq!(
            duid_mac("000100012f3a4b5c00005e005301").as_deref(),
            Some("00:00:5e:00:53:01")
        );
        assert_eq!(duid_mac("0001000x2f3a4b5c00005e005301"), None);
        assert_eq!(duid_mac("00030006020000000003"), None);
        assert_eq!(duid_mac("0003000102000000000g"), None);
    }
}
