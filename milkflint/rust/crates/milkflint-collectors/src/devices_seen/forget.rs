//! `milkflint.devices forget {macs}`: All devices' "Remove". What the
//! router remembers of devices that have left, dropped, so the page stops
//! listing them:
//!
//! - their IPv4 neighbour entries. A `STALE` entry is only collected once
//!   the table has `gc_thresh1` (128) entries, so on a home network it
//!   stays until a reboot;
//! - their `DHCPv4` leases (dnsmasq's lease file). dnsmasq has no call that
//!   drops a lease, so each is released as the device itself would release
//!   it: a `DHCPRELEASE` for its address and MAC (and client ID), sent to
//!   dnsmasq at the router's address on that network from a socket bound to
//!   the network's device, as dnsmasq's own `dhcp_release` tool does. The
//!   kernel delivers it as arriving on that device, so dnsmasq takes it.
//!   dnsmasq then rewrites the lease file and runs its script's `del`
//!   (hotplug's dhcp `remove`).
//!
//! A device confirmed recently by ARP or the bridge is left alone: its MAC comes back in `online`. A device's name
//! and reserved address (`/etc/config/dhcp`) are the page's to delete, a
//! UCI change like any other.

use std::collections::BTreeSet;
use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use milkflint_core::names::{format_mac, parse_mac};
use milkflint_sys::netlink::{self, AF_INET, Address, NUD_NOARP, NUD_PERMANENT, Neighbor};
use milkflint_sys::{Root, bridge};

use super::wire::Forgot;

/// dnsmasq's lease file (OpenWrt's default; the recorder reads it too).
pub const LEASES: &str = "/tmp/dhcp.leases";
/// The most MACs one call forgets.
pub const MAX_MACS: usize = 256;
/// How long the reply waits for dnsmasq to write the leases out: 20 looks,
/// 100 ms apart.
const LOOKS: u32 = 20;
const LOOK_GAP: Duration = Duration::from_millis(100);

/// A `DHCPv4` lease, as dnsmasq's file has it:
/// `<expiry> <mac> <ip> <hostname> <client-id or *>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease {
    pub mac: [u8; 6],
    pub ip: Ipv4Addr,
    /// The client ID the device sent (option 61), if any.
    pub client_id: Option<Vec<u8>>,
}

/// The file's IPv4 leases with an Ethernet MAC. (`DHCPv6` leases share the
/// file when dnsmasq serves them: a `duid` line, then lines with an IAID
/// and an IPv6 address; neither parses here.)
pub fn leases(text: &str) -> Vec<Lease> {
    text.lines()
        .filter_map(|line| {
            let mut f = line.split_ascii_whitespace();
            let _expiry = f.next()?;
            let mac = parse_mac(f.next()?)?;
            let ip = f.next()?.parse::<Ipv4Addr>().ok()?;
            let _name = f.next();
            let client_id = f.next().and_then(hex_bytes);
            Some(Lease { mac, ip, client_id })
        })
        .collect()
}

/// `01:aa:bb…` as bytes; `None` for `*` (no client ID) or anything else.
fn hex_bytes(text: &str) -> Option<Vec<u8>> {
    let bytes: Option<Vec<u8>> = text
        .split(':')
        .map(|p| {
            (p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| u8::from_str_radix(p, 16).ok())
                .flatten()
        })
        .collect();
    // option 61 holds at most 255 bytes, and dnsmasq's at least 1
    bytes.filter(|b| !b.is_empty() && b.len() <= 255)
}

const BOOTREQUEST: u8 = 1;
const HTYPE_ETHER: u8 = 1;
const DHCP_COOKIE: [u8; 4] = [99, 130, 83, 99];
const OPTION_MESSAGE_TYPE: u8 = 53;
const OPTION_SERVER_ID: u8 = 54;
const OPTION_CLIENT_ID: u8 = 61;
const OPTION_END: u8 = 255;
const DHCPRELEASE: u8 = 7;
/// A BOOTP message is 300 bytes at least (RFC 1542); the rest is padding.
const MIN_PACKET: usize = 300;

/// The `DHCPRELEASE` the device with `lease` would send to the server at
/// `server` (RFC 2131 4.4.6: `ciaddr` its address, the server identifier,
/// its client ID if it used one).
pub fn release_packet(lease: &Lease, server: Ipv4Addr, xid: u32) -> Vec<u8> {
    let mut p = Vec::with_capacity(MIN_PACKET);
    // op, htype, hlen, hops; xid; secs, flags
    p.extend_from_slice(&[BOOTREQUEST, HTYPE_ETHER, 6, 0]);
    p.extend_from_slice(&xid.to_be_bytes());
    p.extend_from_slice(&[0; 4]);
    // ciaddr, then yiaddr, siaddr, giaddr
    p.extend_from_slice(&lease.ip.octets());
    p.extend_from_slice(&[0; 12]);
    // chaddr (16), sname (64), file (128)
    p.extend_from_slice(&lease.mac);
    p.resize(236, 0);
    p.extend_from_slice(&DHCP_COOKIE);
    p.extend_from_slice(&[OPTION_MESSAGE_TYPE, 1, DHCPRELEASE]);
    p.extend_from_slice(&[OPTION_SERVER_ID, 4]);
    p.extend_from_slice(&server.octets());
    if let Some(id) = &lease.client_id
        && let Ok(len) = u8::try_from(id.len())
    {
        p.extend_from_slice(&[OPTION_CLIENT_ID, len]);
        p.extend_from_slice(id);
    }
    p.push(OPTION_END);
    if p.len() < MIN_PACKET {
        p.resize(MIN_PACKET, 0);
    }
    p
}

/// The router's IPv4 address whose network holds `ip`, with its device's
/// index: where a device with that address got its lease. The longest
/// prefix wins; a /31 or /32 holds no devices.
pub fn server_for(ip: Ipv4Addr, addrs: &[Address]) -> Option<(u32, Ipv4Addr)> {
    addrs
        .iter()
        .filter(|a| a.family == AF_INET && a.prefixlen > 0 && a.prefixlen < 31)
        .filter_map(|a| {
            let own = a.local.as_deref().or(a.address.as_deref())?;
            let own = Ipv4Addr::from(*own.first_chunk::<4>()?);
            let mask = u32::MAX.checked_shl(32_u32.saturating_sub(u32::from(a.prefixlen)))?;
            (u32::from(own) & mask == u32::from(ip) & mask && own != ip).then_some((
                a.prefixlen,
                a.ifindex,
                own,
            ))
        })
        .max_by_key(|(prefix, _, _)| *prefix)
        .map(|(_, ifindex, own)| (ifindex, own))
}

/// What forgetting needs of the system; a fake one in tests.
pub trait Kernel: Send + Sync + 'static {
    /// The IPv4 neighbour table.
    ///
    /// # Errors
    /// The kernel's.
    fn neighbors(&self) -> io::Result<Vec<Neighbor>>;
    /// The bridge can still hear clients that have stopped talking to the router.
    fn heard(&self) -> bridge::Learned {
        bridge::Learned::default()
    }
    /// Deletes one neighbour entry.
    ///
    /// # Errors
    /// The kernel's (no such entry).
    fn delete_neighbor(&self, ifindex: i32, dst: IpAddr) -> io::Result<()>;
    /// The interfaces' IPv4 addresses.
    ///
    /// # Errors
    /// The kernel's.
    fn addresses(&self) -> io::Result<Vec<Address>>;
    /// A device's name by its index.
    fn ifname(&self, ifindex: u32) -> Option<String>;
    /// Sends `packet` to dnsmasq at `server`, port 67, through `device`.
    ///
    /// # Errors
    /// No such device, or the send failed.
    fn send_release(&self, device: &str, server: Ipv4Addr, packet: &[u8]) -> io::Result<()>;
    /// dnsmasq's lease file, now ("" when there is none).
    fn lease_file(&self) -> String;
    /// A transaction ID for a packet.
    fn xid(&self) -> u32;
}

/// The router's.
#[derive(Debug, Clone)]
pub struct System {
    pub root: Root,
}

impl Kernel for System {
    fn neighbors(&self) -> io::Result<Vec<Neighbor>> {
        netlink::neighbors(AF_INET)
    }

    fn heard(&self) -> bridge::Learned {
        bridge::heard(&self.root)
    }

    fn delete_neighbor(&self, ifindex: i32, dst: IpAddr) -> io::Result<()> {
        netlink::delete_neighbor(ifindex, dst)
    }

    fn addresses(&self) -> io::Result<Vec<Address>> {
        netlink::addresses(AF_INET)
    }

    fn ifname(&self, ifindex: u32) -> Option<String> {
        let idx = i32::try_from(ifindex).ok()?;
        netlink::ifnames(&self.root).remove(&idx)
    }

    fn send_release(&self, device: &str, server: Ipv4Addr, packet: &[u8]) -> io::Result<()> {
        let sock = milkflint_sys::udp::bound_v4(device)?;
        let _: usize = sock.send_to(packet, (server, 67))?;
        Ok(())
    }

    fn lease_file(&self) -> String {
        self.root.read_or_empty(LEASES)
    }

    fn xid(&self) -> u32 {
        let mut b = [0_u8; 4];
        getrandom::fill(&mut b).unwrap_or(());
        u32::from_ne_bytes(b)
    }
}

/// The MACs asked for: each `aa:bb:cc:dd:ee:ff` (either case), one to
/// [`MAX_MACS`] of them. `None`: not that.
pub fn parse_macs(raw: Option<&[serde_json::Value]>) -> Option<BTreeSet<[u8; 6]>> {
    let raw = raw?;
    if raw.is_empty() || raw.len() > MAX_MACS {
        return None;
    }
    raw.iter()
        .map(|v| {
            let s = v.as_str()?;
            milkflint_core::names::is_mac(s)
                .then(|| parse_mac(s))
                .flatten()
        })
        .collect()
}

fn mac_of(n: &Neighbor) -> Option<[u8; 6]> {
    n.lladdr.as_deref()?.first_chunk::<6>().copied()
}

/// Forgets the devices `macs`: deletes their neighbour entries, releases
/// their leases and waits (up to 2 s) for dnsmasq to write the file out.
///
/// # Errors
/// A failed neighbour read must never be mistaken for an empty table.
pub async fn forget<K: Kernel>(k: &K, macs: &BTreeSet<[u8; 6]>) -> io::Result<Forgot> {
    let neighbors = k.neighbors()?;
    let heard = k.heard();
    // a device answering now isn't one that left
    let online: BTreeSet<[u8; 6]> = neighbors
        .iter()
        // If ARP is still checking an old address, err on the side of
        // preserving a lease until that check has finished.
        .filter(|n| n.state & super::model::PRESENT_STATES != 0 || bridge::online(n, &heard))
        .filter_map(mac_of)
        .chain(
            macs.iter()
                .filter(|m| heard.get(m).is_some_and(bridge::Heard::recent))
                .copied(),
        )
        .filter(|m| macs.contains(m))
        .collect();
    let gone: BTreeSet<[u8; 6]> = macs.difference(&online).copied().collect();

    let mut deleted = 0_u32;
    for n in &neighbors {
        let Some(mac) = mac_of(n) else { continue };
        let Some(dst) = n.dst else { continue };
        if !gone.contains(&mac) || n.state & (NUD_PERMANENT | NUD_NOARP) != 0 {
            continue;
        }
        if k.delete_neighbor(n.ifindex, dst).is_ok() {
            deleted = deleted.saturating_add(1);
        }
    }

    let held: Vec<Lease> = leases(&k.lease_file())
        .into_iter()
        .filter(|l| gone.contains(&l.mac))
        .collect();
    let addrs = if held.is_empty() {
        Vec::new()
    } else {
        k.addresses().unwrap_or_default()
    };
    let mut sent = false;
    for l in &held {
        let Some((ifindex, server)) = server_for(l.ip, &addrs) else {
            continue;
        };
        let Some(device) = k.ifname(ifindex) else {
            continue;
        };
        let packet = release_packet(l, server, k.xid());
        match k.send_release(&device, server, &packet) {
            Ok(()) => sent = true,
            Err(e) => {
                let ip = l.ip;
                tracing::warn!("forget: DHCPRELEASE for {ip} on {device}: {e}");
            }
        }
    }

    // dnsmasq writes the file once it has handled the packets
    let still = |kernel: &K| -> Vec<Lease> {
        leases(&kernel.lease_file())
            .into_iter()
            .filter(|l| held.iter().any(|h| h.mac == l.mac && h.ip == l.ip))
            .collect()
    };
    let mut left = if sent { still(k) } else { held.clone() };
    let mut looks = 0_u32;
    while sent && !left.is_empty() && looks < LOOKS {
        tokio::time::sleep(LOOK_GAP).await;
        left = still(k);
        looks = looks.saturating_add(1);
    }
    let kept: BTreeSet<String> = left.iter().map(|l| format_mac(&l.mac)).collect();
    let released = held.len().saturating_sub(left.len());
    Ok(Forgot {
        neighbors: deleted,
        released: u32::try_from(released).unwrap_or(u32::MAX),
        online: online.iter().map(|m| format_mac(m)).collect(),
        kept: kept.into_iter().collect(),
    })
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::panic_in_result_fn,
    clippy::unwrap_in_result,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::format_collect,
    reason = "tests"
)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use serde_json::json;

    const GONE: [u8; 6] = [0x02, 0x00, 0x00, 0x00, 0x0a, 0xbc];
    const HERE: [u8; 6] = [0x02, 0x00, 0x00, 0x00, 0x00, 0x48];
    const SUBNET: [u8; 6] = [0x02, 0x00, 0x00, 0x00, 0x00, 0x99];

    fn addr(ifindex: u32, ip: [u8; 4], prefix: u8) -> Address {
        Address {
            family: AF_INET,
            prefixlen: prefix,
            ifindex,
            address: Some(ip.to_vec()),
            local: Some(ip.to_vec()),
        }
    }

    fn neigh(ifindex: i32, ip: [u8; 4], mac: [u8; 6], state: u16) -> Neighbor {
        Neighbor {
            family: AF_INET,
            ifindex,
            state,
            dst: Some(IpAddr::V4(Ipv4Addr::from(ip))),
            lladdr: Some(mac.to_vec()),
            confirmed: None,
        }
    }

    #[derive(Default)]
    struct Fake {
        neighbors: Vec<Neighbor>,
        heard: bridge::Learned,
        failed: bool,
        no_socket: bool,
        addresses: Vec<Address>,
        file: Mutex<String>,
        /// what dnsmasq does with a release: drop the lease from the file
        dnsmasq_drops: bool,
        deleted: Mutex<Vec<(i32, IpAddr)>>,
        sent: Mutex<Vec<(String, Ipv4Addr, Vec<u8>)>>,
    }

    impl Kernel for Fake {
        fn neighbors(&self) -> io::Result<Vec<Neighbor>> {
            if self.failed {
                return Err(io::Error::other("neighbour table unavailable"));
            }
            Ok(self.neighbors.clone())
        }
        fn heard(&self) -> bridge::Learned {
            self.heard.clone()
        }
        fn delete_neighbor(&self, ifindex: i32, dst: IpAddr) -> io::Result<()> {
            self.deleted.lock().unwrap().push((ifindex, dst));
            Ok(())
        }
        fn addresses(&self) -> io::Result<Vec<Address>> {
            Ok(self.addresses.clone())
        }
        fn ifname(&self, ifindex: u32) -> Option<String> {
            match ifindex {
                5 => Some("br-lan".into()),
                9 => Some("br-net1".into()),
                _ => None,
            }
        }
        fn send_release(&self, device: &str, server: Ipv4Addr, packet: &[u8]) -> io::Result<()> {
            if self.no_socket {
                return Err(io::Error::other("no such device"));
            }
            self.sent
                .lock()
                .unwrap()
                .push((device.into(), server, packet.to_vec()));
            if self.dnsmasq_drops {
                let ciaddr = Ipv4Addr::from(*packet[12..16].first_chunk::<4>().unwrap());
                let mut f = self.file.lock().unwrap();
                *f = f
                    .lines()
                    .filter(|l| !l.contains(&format!(" {ciaddr} ")))
                    .map(|l| format!("{l}\n"))
                    .collect();
            }
            Ok(())
        }
        fn lease_file(&self) -> String {
            self.file.lock().unwrap().clone()
        }
        fn xid(&self) -> u32 {
            0x1234_5678
        }
    }

    const FILE: &str = "1800000000 02:00:00:00:0a:bc 192.168.1.50 * *\n\
        1800000000 02:00:00:00:00:48 192.168.1.60 laptop 01:02:00:00:00:00:48\n\
        1800000000 02:00:00:00:00:99 192.168.99.120 cam 01:02:00:00:00:00:99\n\
        duid 00:01:00:01:2a:3b:4c:5d:aa:bb:cc:dd:ee:ff\n\
        1800000000 1234 fd00::5 phone 00:01:00:01:aa\n";

    #[test]
    fn reads_the_ipv4_leases() {
        let l = leases(FILE);
        assert_eq!(l.len(), 3);
        assert_eq!(l[0].mac, GONE);
        assert_eq!(l[0].ip, Ipv4Addr::new(192, 168, 1, 50));
        assert_eq!(l[0].client_id, None);
        assert_eq!(
            l[1].client_id.as_deref(),
            Some(&[1, 0x02, 0x00, 0x00, 0x00, 0x00, 0x48][..])
        );
        assert_eq!(leases(""), Vec::new());
        assert_eq!(leases("x y z\n\n"), Vec::new());
    }

    #[test]
    fn the_release_is_what_dhcp_release_sends() {
        let l = &leases(FILE)[1];
        let p = release_packet(l, Ipv4Addr::new(192, 168, 1, 1), 0x0102_0304);
        assert_eq!(p.len(), MIN_PACKET);
        assert_eq!(&p[..4], &[1, 1, 6, 0]);
        assert_eq!(&p[4..8], &[1, 2, 3, 4]);
        // ciaddr the device's, yiaddr/siaddr/giaddr none
        assert_eq!(&p[12..16], &[192, 168, 1, 60]);
        assert_eq!(&p[16..28], &[0; 12]);
        assert_eq!(&p[28..34], &HERE);
        assert_eq!(&p[34..236], &[0; 202][..]);
        assert_eq!(&p[236..240], &DHCP_COOKIE);
        assert_eq!(&p[240..243], &[53, 1, 7]);
        assert_eq!(&p[243..249], &[54, 4, 192, 168, 1, 1]);
        assert_eq!(&p[249..251], &[61, 7]);
        assert_eq!(&p[251..258], &[1, 0x02, 0x00, 0x00, 0x00, 0x00, 0x48]);
        assert_eq!(p[258], 255);
        // no client ID: none sent
        let p = release_packet(&leases(FILE)[0], Ipv4Addr::new(192, 168, 1, 1), 1);
        assert_eq!(p[249], 255);
    }

    #[test]
    fn the_server_is_the_routers_address_on_that_network() {
        let addrs = [
            addr(5, [192, 168, 1, 1], 24),
            addr(9, [192, 168, 99, 1], 24),
            addr(2, [10, 0, 0, 2], 32),
        ];
        assert_eq!(
            server_for(Ipv4Addr::new(192, 168, 99, 120), &addrs),
            Some((9, Ipv4Addr::new(192, 168, 99, 1)))
        );
        assert_eq!(
            server_for(Ipv4Addr::new(192, 168, 1, 50), &addrs),
            Some((5, Ipv4Addr::new(192, 168, 1, 1)))
        );
        assert_eq!(server_for(Ipv4Addr::new(172, 16, 0, 9), &addrs), None);
        // the router's own address, and a /32 (a tunnel's end): no device's
        assert_eq!(server_for(Ipv4Addr::new(192, 168, 1, 1), &addrs), None);
        assert_eq!(server_for(Ipv4Addr::new(10, 0, 0, 2), &addrs), None);
    }

    #[test]
    fn macs_are_checked() {
        let one = parse_macs(Some(&[json!("02:00:00:00:0A:BC")])).unwrap();
        assert_eq!(one.into_iter().collect::<Vec<_>>(), vec![GONE]);
        assert_eq!(parse_macs(None), None);
        assert_eq!(parse_macs(Some(&[])), None);
        assert_eq!(parse_macs(Some(&[json!("02-00-00-00-0a-bc")])), None);
        assert_eq!(parse_macs(Some(&[json!("nope")])), None);
        assert_eq!(parse_macs(Some(&[json!(1)])), None);
        let many: Vec<_> = (0..=MAX_MACS).map(|_| json!("02:00:00:00:0a:bc")).collect();
        assert_eq!(parse_macs(Some(&many)), None);
    }

    fn fake(drops: bool) -> Fake {
        Fake {
            neighbors: vec![
                // the gone device: FAILED has no lladdr, an old STALE entry does
                neigh(5, [192, 168, 1, 50], GONE, 0x04),
                neigh(5, [192, 168, 1, 77], GONE, 0x04),
                neigh(5, [192, 168, 1, 60], HERE, 0x02),
                neigh(9, [192, 168, 99, 120], SUBNET, 0x04),
                // set by hand: kept
                neigh(5, [192, 168, 1, 250], SUBNET, NUD_PERMANENT),
            ],
            addresses: vec![
                addr(5, [192, 168, 1, 1], 24),
                addr(9, [192, 168, 99, 1], 24),
            ],
            file: Mutex::new(FILE.into()),
            dnsmasq_drops: drops,
            ..Fake::default()
        }
    }

    #[tokio::test(start_paused = true)]
    async fn forgets_gone_devices_and_leaves_one_answering() {
        let k = fake(true);
        let macs: BTreeSet<_> = [GONE, HERE, SUBNET].into();
        let got = forget(&k, &macs).await.unwrap();
        assert_eq!(got.neighbors, 3);
        assert_eq!(got.released, 2);
        assert_eq!(got.online, vec!["02:00:00:00:00:48".to_owned()]);
        assert_eq!(got.kept, Vec::<String>::new());
        let deleted = k.deleted.lock().unwrap().clone();
        assert_eq!(
            deleted,
            vec![
                (5, IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50))),
                (5, IpAddr::V4(Ipv4Addr::new(192, 168, 1, 77))),
                (9, IpAddr::V4(Ipv4Addr::new(192, 168, 99, 120))),
            ]
        );
        let sent = k.sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 2);
        assert_eq!(
            (sent[0].0.as_str(), sent[0].1),
            ("br-lan", Ipv4Addr::new(192, 168, 1, 1))
        );
        // the subnet's lease goes to dnsmasq on the subnet's bridge
        assert_eq!(
            (sent[1].0.as_str(), sent[1].1),
            ("br-net1", Ipv4Addr::new(192, 168, 99, 1))
        );
        // the device answering keeps its lease
        assert!(k.lease_file().contains("192.168.1.60"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_recent_source_frame_alone_protects_a_lease_and_saved_settings() {
        let mut k = fake(true);
        k.neighbors.clear();
        k.heard.insert(
            GONE,
            bridge::Heard {
                port: "lan2".into(),
                wireless: false,
                relayed: false,
                bridge: 5,
                age: 20,
            },
        );
        let got = forget(&k, &[GONE].into()).await.unwrap();
        assert_eq!(got.online, vec![format_mac(&GONE)]);
        assert!(k.sent.lock().unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_read_cannot_authorise_removal() {
        let mut k = fake(true);
        k.failed = true;
        assert!(forget(&k, &[GONE].into()).await.is_err());
        assert!(k.deleted.lock().unwrap().is_empty());
        assert!(k.sent.lock().unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_lease_dnsmasq_keeps_is_said() {
        let k = fake(false);
        let got = forget(&k, &[GONE].into()).await.unwrap();
        assert_eq!(got.released, 0);
        assert_eq!(got.kept, vec!["02:00:00:00:0a:bc".to_owned()]);
        assert_eq!(k.sent.lock().unwrap().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_lease_nobody_can_be_told_about_is_said() {
        // no address of the router's on its network, a device without a
        // name, a socket that can't be had: kept, and nothing waited for
        let mut elsewhere = fake(true);
        elsewhere.addresses = vec![addr(9, [192, 168, 99, 1], 24)];
        let mut unnamed = fake(true);
        unnamed.addresses = vec![addr(3, [192, 168, 1, 1], 24)];
        let mut closed = fake(true);
        closed.no_socket = true;
        let t0 = tokio::time::Instant::now();
        for k in [elsewhere, unnamed, closed] {
            let got = forget(&k, &[GONE].into()).await.unwrap();
            assert_eq!((got.released, got.kept.len()), (0, 1));
            assert!(k.sent.lock().unwrap().is_empty());
        }
        assert_eq!(t0.elapsed(), Duration::ZERO);
    }

    /// The container's own kernel, over its loopback.
    #[test]
    fn the_kernels_part() {
        if std::env::var_os("MILKFLINT_LINUX").is_none() {
            return;
        }
        let k = System {
            root: Root::system(),
        };
        let lo = Ipv4Addr::LOCALHOST;
        let addrs = k.addresses().unwrap();
        let own = addrs
            .iter()
            .find(|a| a.local.as_deref() == Some(&lo.octets()))
            .unwrap();
        assert_eq!(k.ifname(own.ifindex).as_deref(), Some("lo"));
        assert_eq!(k.ifname(u32::MAX), None);
        assert!(k.neighbors().is_ok());
        assert!(k.heard().get(&GONE).is_none());
        let index = i32::try_from(own.ifindex).unwrap();
        assert!(k.delete_neighbor(index, IpAddr::V4(lo)).is_err());
        assert_eq!(k.lease_file(), "");
        assert_ne!((k.xid(), k.xid()), (0, 0));
        // what dnsmasq would get
        let server = std::net::UdpSocket::bind((lo, 67)).unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        k.send_release("lo", lo, b"release").unwrap();
        let mut buf = [0; 16];
        let n = server.recv(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"release");
        assert!(k.send_release("none0", lo, b"release").is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn a_device_with_nothing_left_is_fine() {
        let k = Fake::default();
        let got = forget(&k, &[GONE].into()).await.unwrap();
        assert_eq!(
            (
                got.neighbors,
                got.released,
                got.online.len(),
                got.kept.len()
            ),
            (0, 0, 0, 0)
        );
    }
}
