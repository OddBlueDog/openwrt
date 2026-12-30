//! Dropping open connections of specific devices (`/proc/net/nf_conntrack`).
//!
//! Port of `features/connections/bin/conntrack.uc`'s `addresses_of` and `cut`:
//! finds IPv4/IPv6 addresses currently associated with a set of MACs (leases,
//! DHCP host reservations, and the kernel neighbour table) and writes each
//! address to `/proc/net/nf_conntrack`, which on OpenWrt drops both the
//! conntrack entry and any offloaded flow-table entry. As the ucode did: an
//! IPv4 address is one with a `.` after its first character, list options
//! read as its `as_list`, and the neighbours are those `ip neigh show`
//! lists.

use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead as _, BufReader, Write};
use std::net::IpAddr;

use crate::netlink::{Address, Neighbor};
use crate::uci::{self, UciValue, as_list};
use crate::{Root, netlink, zones};

const TABLE: &str = "/proc/net/nf_conntrack";

/// `index(a, '.') > 0`.
fn dotted(a: &str) -> bool {
    a.find('.').is_some_and(|i| i > 0)
}

/// The addresses known to be a device's, each with the device's MAC: IPv4
/// from `/tmp/dhcp.leases` and UCI `dhcp` `host` reservations, plus IPv4 and
/// IPv6 from `neighbors`.
fn known(root: &Root, neighbors: &[Neighbor]) -> Vec<(String, String)> {
    let mut out = Vec::new();

    for line in root.read_or_empty("/tmp/dhcp.leases").lines() {
        let mut fields = line.split_whitespace().skip(1);
        if let (Some(mac), Some(addr)) = (fields.next(), fields.next())
            && dotted(addr)
        {
            out.push((mac.to_ascii_lowercase(), addr.to_owned()));
        }
    }

    if let Some(dhcp) = uci::load(root, "dhcp") {
        for (_, sec) in dhcp.of_type("host") {
            let ip = sec.get("ip").and_then(UciValue::as_str);
            if let Some(addr) = ip.filter(|a| dotted(a)) {
                let macs = as_list(sec.get("mac")).into_iter();
                out.extend(macs.map(|m| (m.to_ascii_lowercase(), addr.to_owned())));
            }
        }
    }

    for n in neighbors.iter().filter(|n| n.listed_by_ip_neigh()) {
        if let (Some(mac), Some(dst)) = (n.lladdr_text(), n.dst) {
            out.push((mac, dst.to_string()));
        }
    }

    out
}

/// Addresses currently associated with `macs`, sorted.
pub fn addresses_of_with_neighbors(
    root: &Root,
    macs: &[String],
    neighbors: &[Neighbor],
) -> Vec<String> {
    let want: BTreeSet<String> = macs.iter().map(|m| m.to_ascii_lowercase()).collect();
    let of_them = known(root, neighbors)
        .into_iter()
        .filter_map(|(mac, addr)| want.contains(&mac).then_some(addr));
    let sorted: BTreeSet<String> = of_them.collect();
    sorted.into_iter().collect()
}

/// Live router version: reads the kernel IPv4 + IPv6 neighbour tables via netlink.
pub fn addresses_of(root: &Root, macs: &[String]) -> Vec<String> {
    addresses_of_with_neighbors(root, macs, &netlink::all_neighbors())
}

/// What a cut goes by, read once for it.
///
/// The kernel forgets a neighbour it hasn't sent to for a while, and an
/// offloaded connection doesn't count as sending. A device's IPv6 privacy
/// address, or an IPv4 address set on the device itself, is then in the
/// connection table alone, with nothing to say whose it is.
#[derive(Debug, Default)]
pub struct Live {
    /// Both ends of every connection, in either direction.
    pub connected: BTreeSet<IpAddr>,
    /// The router's own addresses, with their networks.
    pub addresses: Vec<Address>,
    pub neighbors: Vec<Neighbor>,
}

impl Live {
    /// The router's.
    pub fn read(root: &Root) -> Self {
        Self::with(root, netlink::all_addresses(), netlink::all_neighbors())
    }

    /// The connections there are now, with these addresses and neighbours.
    pub fn with(root: &Root, addresses: Vec<Address>, neighbors: Vec<Neighbor>) -> Self {
        let mut connected = BTreeSet::new();
        // a line at a time: a busy router has tens of thousands
        let table = File::open(root.path(TABLE)).into_iter();
        for line in table.flat_map(|file| BufReader::new(file).lines().map_while(Result::ok)) {
            let ends = line.split_ascii_whitespace().filter_map(|word| {
                let (end, address) = word.split_once('=')?;
                matches!(end, "src" | "dst").then(|| address.parse::<IpAddr>().ok())?
            });
            connected.extend(ends);
        }
        Self {
            connected,
            addresses,
            neighbors,
        }
    }

    /// The addresses with connections in the networks of `devices`
    /// (`br-lan.1`), without the router's own.
    pub fn on(&self, root: &Root, devices: &[String]) -> BTreeSet<IpAddr> {
        let names = netlink::ifnames(root);
        let on_one = |a: &&Address| {
            let name = i32::try_from(a.ifindex).ok().and_then(|i| names.get(&i));
            name.is_some_and(|name| devices.contains(name))
        };
        let networks: Vec<&Address> = self.addresses.iter().filter(on_one).collect();
        let own: BTreeSet<IpAddr> = self.addresses.iter().filter_map(Address::own).collect();
        let others = self.connected.difference(&own).copied();
        others
            .filter(|ip| networks.iter().any(|a| a.has_in_network(*ip)))
            .collect()
    }

    /// The addresses with connections in the home's networks that nothing
    /// gives to a device. Only where devices have MACs: a peer of Remote
    /// access is no unknown device.
    pub fn unknown(&self, root: &Root) -> BTreeSet<IpAddr> {
        let network = uci::load(root, "network");
        let device = |net: String| {
            let section = network.as_ref().and_then(|n| n.section(&net));
            let get = |option| section.and_then(|s| s.get_str(option)).map(str::to_owned);
            get("device").or_else(|| get("ifname")).unwrap_or(net)
        };
        let ethernet = |dev: &String| {
            let kind = root.read_line(format!("/sys/class/net/{dev}/type"));
            kind.as_deref() == Some("1")
        };
        let inside = zones::inside_networks(uci::load(root, "firewall").as_ref());
        let devices: Vec<String> = inside.into_iter().map(device).filter(ethernet).collect();
        let known: BTreeSet<IpAddr> = known(root, &self.neighbors)
            .iter()
            .filter_map(|(_, address)| address.parse().ok())
            .collect();
        let mut out = self.on(root, &devices);
        out.retain(|address| !known.contains(address));
        out
    }

    /// The addresses to cut for the devices with these MACs: theirs, and the
    /// unknown ones, as any of those may be theirs.
    pub fn to_cut(&self, root: &Root, macs: &[String]) -> Vec<String> {
        let mut out = addresses_of_with_neighbors(root, macs, &self.neighbors);
        out.extend(self.unknown(root).iter().map(IpAddr::to_string));
        out
    }
}

/// Ends an address's connections. The kernel takes each write for a command
/// of its own, and one with no address in it, such as a lone line end, for
/// everybody's connections.
fn end_connections(table: &mut impl Write, address: IpAddr) -> io::Result<()> {
    table.write_all(format!("{address}\n").as_bytes())
}

/// Writes each address to `/proc/net/nf_conntrack` to drop its open
/// connections and flow-table entries; returns how many succeeded.
pub fn cut(root: &Root, addrs: &[String]) -> usize {
    let mut count = 0_usize;
    for address in addrs.iter().filter_map(|a| a.parse().ok()) {
        let Ok(mut table) = OpenOptions::new().write(true).open(root.path(TABLE)) else {
            break;
        };
        if end_connections(&mut table, address).is_ok() {
            count = count.saturating_add(1);
        }
    }
    count
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use std::fs;
    use std::net::{Ipv4Addr, Ipv6Addr};

    use tempfile::tempdir;

    use super::*;

    #[test]
    fn addresses_of_combines_leases_uci_and_neighbors() {
        let dir = tempdir().unwrap();
        let root = Root::at(dir.path());
        fs::create_dir_all(root.path("/tmp")).unwrap();
        fs::write(
            root.path("/tmp/dhcp.leases"),
            "1700000000 AA:BB:CC:DD:EE:01 192.168.1.50 phone *\n\
             1700000000 11:22:33:44:55:66 192.168.1.99 other *\n",
        )
        .unwrap();
        fs::create_dir_all(root.path("/etc/config")).unwrap();
        fs::write(
            root.path("/etc/config/dhcp"),
            "config host\n\toption mac 'aa:bb:cc:dd:ee:01'\n\toption ip '192.168.1.51'\n",
        )
        .unwrap();
        let neighs = vec![
            Neighbor {
                family: netlink::AF_INET6,
                ifindex: 2,
                state: 2,
                dst: Some(IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1))),
                lladdr: Some(vec![0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01]),
                confirmed: Some(100),
            },
            Neighbor {
                family: netlink::AF_INET,
                ifindex: 2,
                state: 2,
                dst: Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 52))),
                lladdr: Some(vec![0x11, 0x22, 0x33, 0x44, 0x55, 0x66]),
                confirmed: Some(100),
            },
            // one that never answered
            Neighbor {
                family: netlink::AF_INET,
                ifindex: 2,
                state: 0x20,
                dst: Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 53))),
                lladdr: None,
                confirmed: None,
            },
        ];
        let got = addresses_of_with_neighbors(&root, &["aa:bb:cc:dd:ee:01".to_owned()], &neighs);
        assert_eq!(got, vec!["192.168.1.50", "192.168.1.51", "fe80::1"]);
        // with this machine's own neighbours, none of which is that device
        let phone = ["AA:bb:cc:dd:ee:01".to_owned()];
        assert_eq!(addresses_of(&root, &phone), got[..2]);
    }

    #[test]
    fn a_dot_after_the_first_character_makes_an_ipv4_address() {
        assert!(dotted("1.2.3.4"));
        for other in [".2.3.4", "fe80::1", ""] {
            assert!(!dotted(other), "{other}");
        }
    }

    /// A router with a home network, a guests' one whose devices reach the
    /// internet by IPv6 too, Remote access, and the internet on eth1.
    fn router() -> (tempfile::TempDir, Root) {
        let dir = tempdir().unwrap();
        let root = Root::at(dir.path());
        for (path, text) in [
            (
                "/etc/config/firewall",
                "config zone\n\toption name 'lan'\n\tlist network 'lan'\n\tlist network 'remote'\n\
                 config zone\n\toption name 'guest'\n\tlist network 'guest'\n\
                 config zone\n\toption name 'wan'\n\toption masq '1'\n\tlist network 'wan'\n",
            ),
            (
                "/etc/config/network",
                "config interface 'lan'\n\toption device 'br-lan.1'\n\
                 config interface 'guest'\n\toption ifname 'br-lan.3'\n\
                 config interface 'remote'\n\toption proto 'wireguard'\n\
                 config interface 'wan'\n\toption device 'eth1'\n",
            ),
            (
                "/tmp/dhcp.leases",
                "1700000000 02:00:00:00:00:01 192.168.1.10 phone *\n",
            ),
            (
                "/etc/config/dhcp",
                "config host\n\toption mac '02:00:00:00:00:02'\n\toption ip '192.168.1.20'\n",
            ),
            (TABLE, ""),
            ("/sys/class/net/eth1/ifindex", "2\n"),
            ("/sys/class/net/eth1/type", "1\n"),
            ("/sys/class/net/br-lan.1/ifindex", "5\n"),
            ("/sys/class/net/br-lan.1/type", "1\n"),
            ("/sys/class/net/br-lan.3/ifindex", "6\n"),
            ("/sys/class/net/br-lan.3/type", "1\n"),
            ("/sys/class/net/remote/ifindex", "7\n"),
            ("/sys/class/net/remote/type", "65534\n"),
        ] {
            let path = root.path(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        (dir, root)
    }

    /// The router's own addresses there.
    fn own() -> Vec<Address> {
        let at = |ifindex, ip: &str, prefixlen| {
            let (family, octets) = match ip.parse().unwrap() {
                IpAddr::V4(a) => (netlink::AF_INET, a.octets().to_vec()),
                IpAddr::V6(a) => (netlink::AF_INET6, a.octets().to_vec()),
            };
            Address {
                family,
                prefixlen,
                ifindex,
                address: Some(octets),
                local: None,
            }
        };
        vec![
            at(2, "203.0.113.7", 24),
            at(2, "fe80::7", 64),
            at(5, "192.168.1.1", 24),
            at(5, "2001:db8:1::1", 64),
            at(5, "fe80::1", 64),
            at(6, "192.168.3.1", 24),
            at(6, "2001:db8:1:3::1", 64),
            at(7, "10.9.0.1", 24),
        ]
    }

    fn neighbor(mac: u8, ip: &str) -> Neighbor {
        Neighbor {
            family: 0,
            ifindex: 5,
            state: 4,
            dst: ip.parse().ok(),
            lladdr: Some(vec![2, 0, 0, 0, 0, mac]),
            confirmed: None,
        }
    }

    /// A connection from `src` to `dst`, whose answers come to `back`.
    fn line(src: &str, dst: &str, back: &str) -> String {
        format!(
            "ipv4 2 tcp 6 86 ESTABLISHED src={src} dst={dst} sport=5 dport=443 packets=9 bytes=99 \
             src={dst} dst={back} sport=443 dport=5 packets=9 bytes=99 [ASSURED] mark=0 use=2\n"
        )
    }

    fn live(root: &Root, connections: &[String]) -> Live {
        fs::write(root.path(TABLE), connections.concat()).unwrap();
        let neighbors = vec![neighbor(1, "2001:db8:1::10"), neighbor(3, "2001:db8:1::30")];
        Live::with(root, own(), neighbors)
    }

    #[test]
    fn an_address_nobody_is_known_by_is_cut_too() {
        let (_dir, root) = router();
        let plain = |src: &str| line(src, "2001:db8:99::9", src);
        let nat = |src: &str| line(src, "198.51.100.9", "203.0.113.7");
        let live = live(
            &root,
            &[
                // the phone, by an address it has and by one that is forgotten
                nat("192.168.1.10"),
                plain("2001:db8:1::10"),
                plain("2001:db8:1::aaaa"),
                // others, known by a fixed address and by a neighbour entry
                nat("192.168.1.20"),
                plain("2001:db8:1::30"),
                // somebody's own IPv4 address, visited from outside: only
                // the answers have it
                "ipv4 2 tcp 6 86 ESTABLISHED src=198.51.100.7 dst=203.0.113.7 sport=5 dport=80 \
                 src=192.168.3.77 dst=198.51.100.7 sport=80 dport=5 [OFFLOAD] mark=0 use=2\n"
                    .to_owned(),
                // the router's own, on the home network and outside
                line("192.168.1.10", "192.168.1.1", "192.168.1.10"),
                line("2001:db8:1::1", "2001:db8:1::10", "2001:db8:1::1"),
                line("203.0.113.7", "203.0.113.1", "203.0.113.7"),
                // everyone at once, and what only a link knows
                line("192.168.1.10", "192.168.1.255", "192.168.1.10"),
                line("192.168.1.10", "224.0.0.251", "192.168.1.10"),
                line("fe80::7", "fe80::99", "fe80::7"),
                line("2001:db8:1::10", "ff02::fb", "2001:db8:1::10"),
                // Remote access: its peers have no MAC
                nat("10.9.0.2"),
            ],
        );
        let unknown = ["192.168.3.77", "2001:db8:1::aaaa"];
        assert_eq!(
            live.unknown(&root),
            unknown.map(|a| a.parse().unwrap()).into()
        );
        assert_eq!(
            live.to_cut(&root, &["02:00:00:00:00:01".to_owned()]),
            ["192.168.1.10", "2001:db8:1::10", unknown[0], unknown[1]]
        );
    }

    /// For a whole network: all there are, known or not.
    #[test]
    fn everything_connected_on_a_device() {
        let (_dir, root) = router();
        let nat = |src: &str| line(src, "198.51.100.9", "203.0.113.7");
        let inside = ["192.168.1.10", "192.168.3.77", "10.9.0.2"];
        let live = live(&root, &inside.map(nat));
        let on = |devices: &[&str]| -> Vec<String> {
            let devices: Vec<String> = devices.iter().map(|&d| d.to_owned()).collect();
            let found = live.on(&root, &devices);
            found.iter().map(IpAddr::to_string).collect()
        };
        assert_eq!(on(&["br-lan.1"]), ["192.168.1.10"]);
        assert_eq!(on(&["br-lan.3", "remote"]), ["10.9.0.2", "192.168.3.77"]);
        assert_eq!(on(&["br-lan", "../eth1", ""]), [""; 0]);
    }

    #[test]
    fn no_table_and_no_settings_have_no_addresses() {
        let dir = tempdir().unwrap();
        let root = Root::at(dir.path());
        let live = Live::with(&root, own(), Vec::new());
        assert_eq!((live.connected.len(), live.unknown(&root).len()), (0, 0));
        assert_eq!(
            Live::read(&root).to_cut(&root, &["02:00:00:00:00:05".to_owned()]),
            [""; 0]
        );
    }

    /// Each write, as the kernel's file gets it.
    struct Writes(Vec<Vec<u8>>);

    impl Write for Writes {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.push(bytes.to_vec());
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn an_address_is_one_write() {
        let mut table = Writes(Vec::new());
        end_connections(&mut table, IpAddr::from([192, 168, 1, 2])).unwrap();
        assert_eq!(table.0, [b"192.168.1.2\n"]);
    }

    #[test]
    fn each_address_is_written_on_its_own() {
        let dir = tempdir().unwrap();
        let root = Root::at(dir.path());
        let addrs = ["192.168.1.2", "x\ny", "", "fd00::2"].map(str::to_owned);
        // no conntrack in this kernel
        assert_eq!(cut(&root, &addrs), 0);
        root.mkdir_all("/proc/net");
        fs::write(root.path("/proc/net/nf_conntrack"), "").unwrap();
        assert_eq!(cut(&root, &addrs), 2, "two aren't addresses");
        // (each opens the file anew)
        assert_eq!(
            root.read_or_empty("/proc/net/nf_conntrack"),
            "fd00::2\n1.2\n"
        );
        assert_eq!(
            addresses_of(&root, &["02:00:00:00:00:05".to_owned()]),
            [""; 0]
        );
    }

    #[test]
    fn a_fixed_address_on_each_network_is_each_cut() {
        let dir = tempdir().unwrap();
        let root = Root::at(dir.path());
        fs::create_dir_all(root.path("/etc/config")).unwrap();
        fs::write(
            root.path("/etc/config/dhcp"),
            "config host\n\tlist mac '02:00:00:00:00:05'\n\toption ip '192.168.1.20'\n\
             config host\n\tlist mac '02:00:00:00:00:05'\n\toption ip '192.168.9.20'\n\
             config host\n\toption mac '02:00:00:00:00:06 02:00:00:00:00:05'\n\toption ip '10.20.0.20'\n\
             config host\n\tlist mac '02:00:00:00:00:05'\n\toption ip 'ignore'\n",
        )
        .unwrap();
        let got = addresses_of_with_neighbors(&root, &["02:00:00:00:00:05".to_owned()], &[]);
        assert_eq!(got, vec!["10.20.0.20", "192.168.1.20", "192.168.9.20"]);
    }
}
