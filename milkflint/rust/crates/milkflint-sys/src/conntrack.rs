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
use std::io::Write as _;

use crate::uci::{Uci, UciValue, as_list};
use crate::{Root, netlink};

/// `index(a, '.') > 0`.
fn dotted(a: &str) -> bool {
    a.find('.').is_some_and(|i| i > 0)
}

/// Addresses currently associated with `macs`: IPv4 from `/tmp/dhcp.leases`
/// and UCI `dhcp` `host` reservations, plus IPv4 and IPv6 from `neighbors`.
pub fn addresses_of_with_neighbors(
    root: &Root,
    macs: &[String],
    neighbors: &[netlink::Neighbor],
) -> Vec<String> {
    let want: BTreeSet<String> = macs.iter().map(|m| m.to_ascii_lowercase()).collect();
    let mut out = BTreeSet::new();

    for line in root.read_or_empty("/tmp/dhcp.leases").lines() {
        let mut fields = line.split_whitespace();
        let _exp = fields.next();
        let mac = fields.next();
        let ip = fields.next();
        if let (Some(m), Some(addr)) = (mac, ip)
            && want.contains(&m.to_ascii_lowercase())
            && dotted(addr)
        {
            let _ = out.insert(addr.to_owned());
        }
    }

    if let Ok(Some(dhcp)) = Uci::new(root.clone()).load("dhcp") {
        for (_, sec) in dhcp.of_type("host") {
            let ip = sec.get("ip").and_then(UciValue::as_str);
            if let Some(addr) = ip.filter(|a| dotted(a)) {
                for m in as_list(sec.get("mac")) {
                    if want.contains(&m.to_ascii_lowercase()) {
                        let _ = out.insert(addr.to_owned());
                    }
                }
            }
        }
    }

    for n in neighbors.iter().filter(|n| n.listed_by_ip_neigh()) {
        let Some(mac) = n.lladdr_text() else {
            continue;
        };
        if want.contains(&mac)
            && let Some(dst) = n.dst
        {
            let _ = out.insert(dst.to_string());
        }
    }

    out.into_iter().collect()
}

/// Live router version: reads the kernel IPv4 + IPv6 neighbour tables via netlink.
pub fn addresses_of(root: &Root, macs: &[String]) -> Vec<String> {
    let mut neighs = netlink::neighbors(netlink::AF_INET).unwrap_or_default();
    neighs.extend(netlink::neighbors(netlink::AF_INET6).unwrap_or_default());
    addresses_of_with_neighbors(root, macs, &neighs)
}

/// Writes each address on its own line to `/proc/net/nf_conntrack` to drop
/// its open connections and flow-table entries; returns how many succeeded.
pub fn cut(root: &Root, addrs: &[String]) -> usize {
    let path = root.path("/proc/net/nf_conntrack");
    let mut count = 0_usize;
    for a in addrs {
        if a.contains(['\n', '\r', '\0']) {
            continue;
        }
        let Ok(mut f) = std::fs::OpenOptions::new().write(true).open(&path) else {
            break;
        };
        if writeln!(f, "{a}").is_ok() {
            count = count.saturating_add(1);
        }
    }
    count
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use std::fs;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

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
            netlink::Neighbor {
                family: netlink::AF_INET6,
                ifindex: 2,
                state: 2,
                dst: Some(IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1))),
                lladdr: Some(vec![0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01]),
                confirmed: Some(100),
            },
            netlink::Neighbor {
                family: netlink::AF_INET,
                ifindex: 2,
                state: 2,
                dst: Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 52))),
                lladdr: Some(vec![0x11, 0x22, 0x33, 0x44, 0x55, 0x66]),
                confirmed: Some(100),
            },
        ];
        let got = addresses_of_with_neighbors(&root, &["aa:bb:cc:dd:ee:01".to_owned()], &neighs);
        assert_eq!(got, vec!["192.168.1.50", "192.168.1.51", "fe80::1"]);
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
