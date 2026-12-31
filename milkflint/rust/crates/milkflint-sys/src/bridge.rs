//! Device presence from the kernel's IPv4 neighbour and bridge tables.
//!
//! A stale ARP entry can outlive a client by days. A recent source frame
//! is independent evidence: LAN peers can talk without routing a packet.
//! From the bridges' own tables in `/sys` (`brforward`, as `brctl
//! showmacs` reads them). `bridge fdb` would have the switch chip read out
//! its table as well, entry by entry, too much for a page that asks every
//! few seconds.

use std::collections::BTreeMap;
use std::io::{self, Read as _};

use crate::{Root, netlink::Neighbor};

/// Both `ndm_confirmed` and `brforward` ages are in hundredths of a second.
/// New, unconfirmed ARP entries start two base reachability periods in the
/// past (60 seconds by default). Never extend the grace on each page read.
const FRESH: u32 = 6_000;

/// Where a MAC last sent a frame.
#[derive(Debug, Clone)]
pub struct Heard {
    pub port: String,
    pub wireless: bool,
    /// By radio, but through a station that carries others' frames too (a
    /// 4-address client's port): the device isn't itself on the Wi-Fi.
    pub relayed: bool,
    pub bridge: i32,
    pub age: u32,
}

impl Heard {
    /// Zero also represents static, administratively installed FDB entries.
    pub const fn recent(&self) -> bool {
        self.age > 0 && self.age < FRESH
    }
}

/// The devices the bridges have learned.
#[derive(Debug, Clone, Default)]
pub struct Learned {
    /// A MAC can be learned on more than one bridge while moving networks,
    /// and is where one bridge is a port of another (a guest network on
    /// br-lan.9): one entry for each, the last heard first.
    heard: BTreeMap<[u8; 6], Vec<Heard>>,
    /// The bridge under a VLAN device (br-lan under br-lan.1), whose
    /// neighbours the bridge learns: their indexes.
    under: BTreeMap<i32, i32>,
}

impl Learned {
    pub fn insert(&mut self, mac: [u8; 6], heard: Heard) {
        let all = self.heard.entry(mac).or_default();
        // a bridge lists a MAC once for each VLAN it's on
        if let Some(same) = all.iter_mut().find(|h| h.bridge == heard.bridge) {
            if heard.age < same.age {
                *same = heard;
            }
        } else {
            all.push(heard);
        }
        all.sort_by_key(|h| h.age);
    }

    /// Where the MAC was heard last.
    pub fn get(&self, mac: &[u8; 6]) -> Option<&Heard> {
        self.heard.get(mac)?.first()
    }

    /// Every MAC, with where it was heard last.
    pub fn iter(&self) -> impl Iterator<Item = (&[u8; 6], &Heard)> {
        self.heard
            .iter()
            .filter_map(|(mac, all)| Some((mac, all.first()?)))
    }
}

/// Where the neighbour's MAC was heard on the neighbour's own network.
pub fn source<'a>(n: &Neighbor, heard: &'a Learned) -> Option<&'a Heard> {
    let mac = <&[u8; 6]>::try_from(n.lladdr.as_deref()?).ok()?;
    let bridge = heard.under.get(&n.ifindex).unwrap_or(&n.ifindex);
    heard.heard.get(mac)?.iter().find(|h| h.bridge == *bridge)
}

/// A live neighbour, a recent confirmation during ageing, or a frame from
/// this MAC on the same bridge. Don't transfer proof between networks.
pub fn online(n: &Neighbor, heard: &Learned) -> bool {
    const REACHABLE: u16 = 0x02;
    const STALE: u16 = 0x04;
    const CHECKING: u16 = 0x08 | 0x10;
    // A check of an old address can itself put it in DELAY or PROBE.
    // Without evidence of a response, a probe is not a positive result.
    let checking = n.state & CHECKING != 0;
    if n.state == REACHABLE || (checking && n.confirmed.is_none()) {
        return true;
    }
    if n.state != STALE && !checking {
        return false;
    }
    if n.confirmed.is_some_and(|age| age < FRESH) {
        return true;
    }
    source(n, heard).is_some_and(|h| h.recent() || (checking && h.age == 0))
}

/// Seconds since this very address last answered. `online` also takes a frame
/// from its MAC, which says nothing of one address among several on it: a
/// Wi-Fi repeater's own, and those of what's behind it.
pub fn answered(n: &Neighbor) -> Option<u32> {
    match n.state {
        // reachable
        0x02 => Some(0),
        // stale, or being checked
        0x04 | 0x08 | 0x10 => n.confirmed.map(|age| age / 100),
        _ => None,
    }
}

const NET: &str = "/sys/class/net";
/// The kernel's `struct __fdb_entry`: the address (6 bytes), the port's
/// number (low byte), whether it's the router's own, its age (4), the
/// number's high byte, then padding.
const ENTRY: usize = 16;
/// More than any home has; a table that's longer is cut off here.
const MAX_ENTRIES: usize = 8192;

/// The devices a bridge has learned, each with the number of its port and
/// how long ago it was last heard there.
fn learned(table: &[u8]) -> impl Iterator<Item = ([u8; 6], u16, u32)> + '_ {
    let (entries, _) = table.as_chunks::<ENTRY>();
    entries
        .iter()
        .filter_map(|&[a, b, c, d, e, f, low, own, s, t, u, v, high, ..]| {
            let number = u16::from_le_bytes([low, high]);
            (own == 0).then_some(([a, b, c, d, e, f], number, u32::from_ne_bytes([s, t, u, v])))
        })
}

/// A bridge's table. The kernel gives whole entries only, a page at most at
/// a time.
fn table(root: &Root, bridge: &str) -> io::Result<Vec<u8>> {
    let mut file = std::fs::File::open(root.path(format!("{NET}/{bridge}/brforward")))?;
    let mut out = Vec::new();
    let mut page = [0_u8; 256 * ENTRY];
    while out.len() < MAX_ENTRIES * ENTRY {
        let n = file.read(&mut page)?;
        let Some(read) = page.get(..n).filter(|r| !r.is_empty()) else {
            break;
        };
        out.extend_from_slice(read);
    }
    Ok(out)
}

/// A bridge's port.
#[derive(Debug)]
struct Port {
    /// The device: a VLAN on it, such as lan3.20, is the same physical port.
    base: String,
    wireless: bool,
    relayed: bool,
}

/// A bridge's ports, by number.
fn ports(root: &Root, bridge: &str) -> BTreeMap<u16, Port> {
    root.list(format!("{NET}/{bridge}/brif"))
        .into_iter()
        .filter_map(|port| {
            if root.read_line(format!("{NET}/{port}/carrier")).as_deref() == Some("0") {
                return None;
            }
            let text = root.read_line(format!("{NET}/{bridge}/brif/{port}/port_no"))?;
            let number = u16::from_str_radix(text.trim_start_matches("0x"), 16).ok()?;
            let (base, on_it) = port.split_once('.').unwrap_or((&port, ""));
            // The kernel's phy identifies Wi-Fi even on a renamed AP.
            let wireless = root.exists(format!("{NET}/{base}/phy80211"));
            Some((
                number,
                Port {
                    base: base.to_owned(),
                    wireless,
                    // hostapd's name for a 4-address client: phy1-ap0.sta1
                    relayed: wireless && on_it.starts_with("sta"),
                },
            ))
        })
        .collect()
}

fn index(root: &Root, dev: &str) -> Option<i32> {
    root.read_line(format!("{NET}/{dev}/ifindex"))?.parse().ok()
}

/// Most recent source port per MAC. A device that moves networks can
/// still be listed on its old bridge, or on a port with its cable out.
pub fn heard(root: &Root) -> Learned {
    let mut out = Learned::default();
    let devs = root.list(NET);
    let mut bridges: BTreeMap<&str, i32> = BTreeMap::new();
    // behind a port that is a bridge itself: the MAC, that bridge, and this one's index
    let mut behind = Vec::new();
    for bridge in &devs {
        let ports = ports(root, bridge);
        if ports.is_empty() {
            continue;
        }
        let number = index(root, bridge).unwrap_or_default();
        let _ = bridges.insert(bridge, number);
        let table = table(root, bridge).unwrap_or_default();
        for (mac, port, age) in learned(&table) {
            if mac == [0; 6] || mac[0] & 1 != 0 {
                continue;
            }
            let Some(port) = ports.get(&port) else {
                continue;
            };
            if devs.contains(&port.base) && root.exists(format!("{NET}/{}/brif", port.base)) {
                behind.push((mac, port.base.clone(), number));
            }
            out.insert(
                mac,
                Heard {
                    age,
                    port: port.base.clone(),
                    wireless: port.wireless,
                    relayed: port.relayed,
                    bridge: number,
                },
            );
        }
    }
    // its real port is the lower bridge's
    for (mac, lower, upper) in behind {
        let all = out.heard.entry(mac).or_default();
        let real = bridges
            .get(lower.as_str())
            .and_then(|i| all.iter().find(|h| h.bridge == *i))
            .cloned();
        if let (Some(real), Some(entry)) = (real, all.iter_mut().find(|h| h.bridge == upper)) {
            entry.port = real.port;
            entry.wireless = real.wireless;
            entry.relayed = real.relayed;
        }
    }
    for dev in &devs {
        if let Some((lower, _)) = dev.split_once('.')
            && let Some(bridge) = bridges.get(lower)
            && let Some(own) = index(root, dev)
        {
            let _ = out.under.insert(own, *bridge);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: [u8; 6] = [2, 0, 0, 0, 0, 1];

    fn client(state: u16, confirmed: Option<u32>) -> Neighbor {
        Neighbor {
            family: crate::netlink::AF_INET,
            ifindex: 7,
            dst: None,
            lladdr: Some(MAC.to_vec()),
            state,
            confirmed,
        }
    }

    #[test]
    fn stale_is_neither_a_disconnect_nor_permanent_proof() {
        let none = Learned::default();
        for state in [2, 8, 16] {
            assert!(online(&client(state, None), &none));
            assert_eq!(online(&client(state, Some(6100)), &none), state == 2);
        }
        for age in [None, Some(FRESH), Some(u32::MAX)] {
            assert!(!online(&client(4, age), &none));
        }
        for age in [0, 1, FRESH - 1] {
            assert!(online(&client(4, Some(age)), &none));
        }
    }

    #[test]
    fn an_address_answered_when_it_was_confirmed_whoever_its_mac_was_heard_for() {
        assert_eq!(answered(&client(2, Some(9000))), Some(0));
        assert_eq!(answered(&client(2, None)), Some(0));
        for state in [4, 8, 16] {
            assert_eq!(answered(&client(state, Some(12_345))), Some(123));
            assert_eq!(answered(&client(state, None)), None);
        }
        // failed, incomplete, set by hand
        for state in [0x01, 0x20, 0x40, 0x80] {
            assert_eq!(answered(&client(state, Some(1))), None);
        }
    }

    #[test]
    fn a_recent_source_frame_has_to_match_both_mac_and_bridge() {
        let n = client(4, Some(90_000));
        let seen = |mac, bridge, age| {
            let mut all = Learned::default();
            all.insert(
                mac,
                Heard {
                    port: "lan2".into(),
                    wireless: false,
                    relayed: false,
                    age,
                    bridge,
                },
            );
            all
        };
        let recent = seen(MAC, 7, 1);
        assert!(online(&n, &recent));
        assert!(!online(&n, &seen(MAC, 8, 1)));
        assert!(!online(&n, &seen([2; 6], 7, 1)));
        assert!(!online(&n, &seen(MAC, 7, FRESH)));
        let zero = seen(MAC, 7, 0);
        assert!(!online(&n, &zero));
        assert!(online(&client(8, Some(6100)), &zero));
        for state in [0, 1, 32, 64, 128] {
            assert!(!online(&client(state, Some(1)), &recent));
        }
        assert!(!online(&Neighbor { lladdr: None, ..n }, &recent));
    }

    fn put(root: &Root, file: &str, bytes: &[u8]) {
        let path = root.path(format!("{NET}/{file}"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// A bridge with one port, and the device learned there `age` ago.
    fn bridge(root: &Root, name: &str, number: i32, port: &str, age: u32) {
        put(
            root,
            &format!("{name}/ifindex"),
            format!("{number}\n").as_bytes(),
        );
        put(root, &format!("{name}/brif/{port}/port_no"), b"0x1\n");
        let mut entry = [0_u8; ENTRY];
        entry[..6].copy_from_slice(&MAC);
        entry[6] = 1;
        entry[8..12].copy_from_slice(&age.to_ne_bytes());
        put(root, &format!("{name}/brforward"), &entry);
    }

    #[test]
    fn a_vlan_devices_neighbours_are_learned_by_the_bridge_under_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        bridge(&root, "br-lan", 5, "lan3", 200);
        put(&root, "br-lan.1/ifindex", b"9\n");
        put(&root, "br-guest.1/ifindex", b"11\n");
        let heard = heard(&root);
        let on = |ifindex| Neighbor {
            ifindex,
            ..client(4, Some(90_000))
        };
        for ifindex in [5, 9] {
            assert!(online(&on(ifindex), &heard));
            assert_eq!(source(&on(ifindex), &heard).unwrap().port, "lan3");
        }
        assert!(!online(&on(11), &heard));
    }

    #[test]
    fn a_device_behind_a_bridge_in_a_bridge_is_on_its_real_port() {
        for (port, wireless) in [("lan3", false), ("phy0-ap0", true)] {
            // whichever says so a moment later
            for (home, guest) in [(200, 201), (201, 200)] {
                let dir = tempfile::tempdir().unwrap();
                let root = Root::at(dir.path());
                put(&root, "phy0-ap0/phy80211/index", b"0\n");
                bridge(&root, "br-lan", 5, port, home);
                bridge(&root, "br-guest", 7, "br-lan.9", guest);
                let heard = heard(&root);
                let there = source(&client(4, None), &heard).unwrap();
                assert_eq!((there.port.as_str(), there.wireless), (port, wireless));
                assert!(online(&client(4, None), &heard));
                assert_eq!(heard.get(&MAC).unwrap().port, port);
            }
        }
    }

    #[test]
    fn what_a_bridge_lists_that_is_no_device() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        bridge(&root, "br-lan", 5, "lan3", 200);
        // one with its cable out, and one the kernel gives no number for
        put(&root, "br-lan/brif/lan4/port_no", b"0x2\n");
        put(&root, "lan4/carrier", b"0\n");
        put(&root, "br-lan/brif/lan5/other", b"");
        let entry = |mac: [u8; 6], port: u8, own: u8, age: u32| {
            let mut e = [0_u8; ENTRY];
            e[..6].copy_from_slice(&mac);
            (e[6], e[7]) = (port, own);
            e[8..12].copy_from_slice(&age.to_ne_bytes());
            e
        };
        let mac = |last| [2, 0, 0, 0, 0, last];
        let table = [
            entry(mac(1), 1, 0, 300),
            // the same again, on another VLAN: the later counts
            entry(mac(1), 1, 0, 100),
            entry(mac(1), 1, 0, 200),
            entry(mac(2), 2, 0, 1),
            entry(mac(3), 3, 0, 1),
            entry(mac(4), 1, 1, 1),
            entry([0; 6], 1, 0, 1),
            entry([1, 0, 0x5e, 0, 0, 1], 1, 0, 1),
        ];
        put(&root, "br-lan/brforward", &table.concat());
        let heard = heard(&root);
        let all: Vec<_> = heard.iter().map(|(m, h)| (*m, h.age, h.recent())).collect();
        assert_eq!(all, [(mac(1), 100, true)]);
    }
}
