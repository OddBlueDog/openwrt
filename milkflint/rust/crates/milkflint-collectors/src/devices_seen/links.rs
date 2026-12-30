//! `milkflint.devices links`: the port each wired device is on and how fast
//! that port's link runs, for All devices.

use std::collections::BTreeMap;

use milkflint_core::names::format_mac;
use milkflint_sys::{Root, bridge};

use super::wire::{Link, Links};

const NET: &str = "/sys/class/net";
/// An Ethernet port's speed now, in Mbit/s. None for one without a link, and
/// for what has no speed (Wi-Fi, a tunnel).
fn speed(root: &Root, port: &str) -> Option<u32> {
    root.read_line(format!("{NET}/{port}/speed"))?
        .parse::<i64>()
        .ok()
        .and_then(|n| u32::try_from(n).ok())
        // SPEED_UNKNOWN is -1, which some drivers give as an unsigned number
        .filter(|n| (1..u32::MAX).contains(n))
}

/// Every device learned on an Ethernet port with a link.
///
/// One that moved to another subnet's port stays in the old bridge's table
/// for some minutes: it's where it was heard last.
pub fn links(root: &Root) -> Links {
    let heard = bridge::heard(root);
    let mut on: BTreeMap<&str, Vec<[u8; 6]>> = BTreeMap::new();
    for (mac, source) in heard.iter() {
        if source.wireless {
            continue;
        }
        on.entry(&source.port).or_default().push(*mac);
    }
    let mut out = Links::default();
    for (port, macs) in on {
        let Some(speed) = speed(root, port) else {
            continue;
        };
        for mac in &macs {
            let link = Link {
                port: port.to_owned(),
                recent: heard.get(mac).is_some_and(bridge::Heard::recent),
                speed,
                shared: macs.len() > 1,
            };
            drop(out.devices.insert(format_mac(mac), link));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENTRY: usize = 16;
    const OWN: u8 = 1;
    const LEARNED: u8 = 0;

    fn put(root: &Root, file: &str, bytes: &[u8]) {
        let path = root.path(format!("{NET}/{file}"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn entry(last: u8, port: u16, own: u8) -> [u8; ENTRY] {
        let [low, high] = port.to_le_bytes();
        let mut e = [0_u8; ENTRY];
        e[..8].copy_from_slice(&[2, 0xaa, 0, 0, 0, last, low, own]);
        e[8] = 77; // its age
        e[12] = high;
        e
    }

    fn bridge(root: &Root, name: &str, ports: &[(&str, &str)], table: &[[u8; ENTRY]]) {
        for (port, number) in ports {
            put(
                root,
                &format!("{name}/brif/{port}/port_no"),
                format!("{number}\n").as_bytes(),
            );
        }
        put(root, &format!("{name}/brforward"), &table.concat());
    }

    fn said(root: &Root) -> Vec<(String, String, u32, bool)> {
        links(root)
            .devices
            .into_iter()
            .map(|(mac, l)| (mac, l.port, l.speed, l.shared))
            .collect()
    }

    #[test]
    fn each_wired_device_with_its_ports_speed() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        assert!(said(&root).is_empty(), "a router without a bridge");
        put(&root, "lan1/speed", b"2500\n");
        put(&root, "lan2/speed", b"100\n");
        put(&root, "lan3/speed", b"-1\n");
        put(&root, "lan4/speed", b"4294967295\n");
        // Even if a driver reports a numeric speed, a radio isn't a cable.
        put(&root, "phy1-ap0/speed", b"1000\n");
        put(&root, "phy1-ap0/phy80211/index", b"1\n");
        let ports = [
            ("lan1", "0x1"),
            ("lan2", "0x2"),
            ("lan3", "0x3"),
            ("lan4", "0x4"),
            ("phy1-ap0", "0x6"),
            ("lan5", "0x101"),
        ];
        put(&root, "lan5/speed", b"1000\n");
        let table = [
            entry(1, 1, LEARNED),
            entry(2, 2, LEARNED),
            // on two VLANs: still one device
            entry(2, 2, LEARNED),
            entry(9, 2, OWN),
            // no link any more, and no speed known
            entry(3, 3, LEARNED),
            entry(4, 4, LEARNED),
            // on Wi-Fi
            entry(6, 6, LEARNED),
            // a port that has gone
            entry(7, 7, LEARNED),
            // a port number over 255
            entry(5, 0x101, LEARNED),
        ];
        bridge(&root, "br-lan", &ports, &table);
        assert!(
            bridge::heard(&root)
                .get(&[2, 0xaa, 0, 0, 0, 6])
                .unwrap()
                .wireless
        );
        let one = |last, port: &str, speed| {
            (
                format!("02:aa:00:00:00:0{last}"),
                port.to_owned(),
                speed,
                false,
            )
        };
        assert_eq!(
            said(&root),
            [
                one(1, "lan1", 2500),
                one(2, "lan2", 100),
                one(5, "lan5", 1000)
            ]
        );
    }

    #[test]
    fn a_device_that_moved_is_where_it_was_heard_last() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        put(&root, "lan1/speed", b"1000\n");
        put(&root, "lan2/speed", b"100\n");
        let heard = |last, ticks: u16| {
            let mut e = entry(last, 1, LEARNED);
            e[8..10].copy_from_slice(&ticks.to_le_bytes());
            e
        };
        // plugged into the guests' port a moment ago; the other two stayed
        let guest = [heard(1, 300), heard(3, 0)];
        bridge(&root, "br-guest", &[("lan2", "0x1")], &guest);
        let home = [heard(1, 20_000), heard(2, 5)];
        bridge(&root, "br-lan", &[("lan1", "0x1")], &home);
        let ports: Vec<_> = said(&root)
            .into_iter()
            .map(|(mac, port, _, shared)| (mac, port, shared))
            .collect();
        let on =
            |last, port: &str, shared| (format!("02:aa:00:00:00:0{last}"), port.to_owned(), shared);
        assert_eq!(
            ports,
            [
                on(1, "lan2", true),
                on(2, "lan1", false),
                on(3, "lan2", true)
            ]
        );
    }

    #[test]
    fn carrier_and_age_matter_even_if_the_link_reports_a_speed() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        put(&root, "lan1/speed", b"1000");
        put(&root, "lan2/speed", b"1000");
        put(&root, "lan2/carrier", b"0");
        let mut old = entry(3, 1, LEARNED);
        old[8..12].copy_from_slice(&6000_u32.to_ne_bytes());
        let mut group = entry(4, 1, LEARNED);
        group[0] = 1;
        bridge(
            &root,
            "br-lan",
            &[("lan1", "1"), ("lan2", "2")],
            &[entry(1, 1, LEARNED), entry(2, 2, LEARNED), old, group],
        );
        let devices = links(&root).devices;
        assert_eq!(devices.len(), 2);
        assert!(devices["02:aa:00:00:00:01"].recent);
        assert!(!devices["02:aa:00:00:00:03"].recent);
    }

    #[test]
    fn devices_behind_one_port_share_its_link() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        put(&root, "lan1/speed", b"1000\n");
        bridge(
            &root,
            "br-lan",
            &[("lan1", "0x1")],
            &[entry(1, 1, LEARNED), entry(9, 1, OWN)],
        );
        assert!(!said(&root)[0].3, "the router's own address is no device");
        // another one on the same cable, on a VLAN with a bridge of its own
        bridge(
            &root,
            "br-guest",
            &[("lan1.20", "0x1")],
            &[entry(2, 1, LEARNED)],
        );
        let all = said(&root);
        assert_eq!(all.len(), 2);
        assert!(
            all.iter()
                .all(|(_, port, _, shared)| port == "lan1" && *shared)
        );
    }
}
