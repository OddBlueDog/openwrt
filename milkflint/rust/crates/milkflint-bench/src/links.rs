//! Where each member is connected.
//!
//! The neighbour table's hardware address for its IP, the bridge port that
//! address was learned on, and for a Wi-Fi port the station's signal and
//! rates (as the plugin read them through ucode's `rtnl` and `nl80211`).

use std::collections::HashMap;
use std::sync::Mutex;

use milkflint_core::inet;
use milkflint_sys::netlink::{self, Neighbor};
use milkflint_sys::nl80211::{IfaceInfo, Nl80211, RateInfo, Station};
use milkflint_sys::{Root, bridge};
use serde_json::{Map, Value, json};

use crate::uv;

/// The kernel's tables the bench reads (a fake in tests).
pub trait Net: Send + Sync + std::fmt::Debug {
    /// The IPv4 then IPv6 neighbour tables, in the kernel's order.
    fn neighbors(&self) -> Vec<Neighbor>;
    /// The Wi-Fi interfaces.
    fn wifi(&self) -> Vec<IfaceInfo>;
    /// The stations of a Wi-Fi interface (`None`: the dump failed).
    fn stations(&self, ifindex: u32) -> Option<Vec<Station>>;
    /// The router's own IPv4 addresses.
    fn local_v4(&self) -> Vec<String>;
}

/// The kernel itself.
#[derive(Debug, Default)]
pub struct SystemNet(Mutex<Nl80211>);

impl SystemNet {
    fn nl(&self) -> std::sync::MutexGuard<'_, Nl80211> {
        milkflint_core::lock(&self.0)
    }
}

fn ip_text(ip: std::net::IpAddr) -> String {
    match ip {
        std::net::IpAddr::V4(a) => inet::ntop(&inet::Ip::V4(a.octets())),
        std::net::IpAddr::V6(a) => inet::ntop(&inet::Ip::V6(a.octets())),
    }
}

impl Net for SystemNet {
    fn neighbors(&self) -> Vec<Neighbor> {
        [netlink::AF_INET, netlink::AF_INET6]
            .into_iter()
            .flat_map(|family| netlink::neighbors(family).unwrap_or_default())
            .collect()
    }

    fn wifi(&self) -> Vec<IfaceInfo> {
        self.nl().interfaces().unwrap_or_default()
    }

    fn stations(&self, ifindex: u32) -> Option<Vec<Station>> {
        self.nl().stations(ifindex).ok()
    }

    fn local_v4(&self) -> Vec<String> {
        netlink::addresses(netlink::AF_INET)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|a| {
                let b: [u8; 4] = a.local?.as_slice().try_into().ok()?;
                Some(inet::ntop(&inet::Ip::V4(b)))
            })
            .collect()
    }
}

/// `NL80211_ATTR_CHANNEL_WIDTH` in MHz.
const WIDTH_MHZ: [i64; 14] = [20, 20, 40, 80, 80, 160, 5, 10, 1, 2, 4, 8, 16, 320];

/// The band of a frequency.
pub const fn band(freq: i64) -> &'static str {
    if freq < 3000 {
        "2.4"
    } else if freq < 5950 {
        "5"
    } else {
        "6"
    }
}

/// The channel of a frequency (ucode's integer division).
pub const fn channel(freq: i64) -> i64 {
    if freq == 2484 {
        return 14;
    }
    let base = if freq < 3000 {
        2407
    } else if freq < 5950 {
        5000
    } else {
        5950
    };
    freq.saturating_sub(base) / 5
}

/// The Wi-Fi generation a rate was sent with.
pub fn generation(rate: Option<&RateInfo>) -> Option<i64> {
    let r = rate?;
    if r.eht_mcs.is_some() {
        Some(7)
    } else if r.he_mcs.is_some() {
        Some(6)
    } else if r.vht_mcs.is_some() {
        Some(5)
    } else {
        r.mcs.map(|_| 4)
    }
}

/// A rate in Mbit/s.
pub fn mbit(rate: Option<&RateInfo>) -> Value {
    rate.and_then(|r| r.bitrate32.or_else(|| r.bitrate.map(u32::from)))
        .map_or(Value::Null, |b| uv::double(f64::from(b) / 10.0))
}

/// One Wi-Fi member's link: the station's signal and rates on `dev`.
fn wifi_link(
    net: &dyn Net,
    dev: &str,
    mac: &str,
    ifaces: &HashMap<String, IfaceInfo>,
    station_cache: &mut HashMap<u32, Option<Vec<Station>>>,
) -> Map<String, Value> {
    let i = ifaces.get(dev);
    let st = i
        .and_then(|i| i.ifindex)
        .and_then(|idx| {
            station_cache
                .entry(idx)
                .or_insert_with(|| net.stations(idx))
                .as_deref()
        })
        .and_then(|list| {
            list.iter()
                .find(|s| s.mac.map(milkflint_sys::nl80211::format_mac).as_deref() == Some(mac))
        });
    let mut out = Map::new();
    uv::set(&mut out, "kind", json!("wifi"));
    uv::set(&mut out, "dev", json!(dev));
    let (Some(st), Some(i)) = (st, i) else {
        return out;
    };
    let freq = i.wiphy_freq.map_or(0, i64::from);
    let width = i
        .channel_width
        .and_then(|w| usize::try_from(w).ok())
        .and_then(|w| WIDTH_MHZ.get(w))
        .map_or(Value::Null, |w| Value::from(*w));
    uv::set(
        &mut out,
        "ssid",
        i.ssid.clone().map_or(Value::Null, Value::from),
    );
    uv::set(&mut out, "band", json!(band(freq)));
    uv::set(&mut out, "channel", json!(channel(freq)));
    uv::set(&mut out, "width", width);
    uv::set(
        &mut out,
        "signal",
        st.signal.map_or(Value::Null, Value::from),
    );
    uv::set(&mut out, "tx_mbit", mbit(st.tx_bitrate.as_ref()));
    uv::set(&mut out, "rx_mbit", mbit(st.rx_bitrate.as_ref()));
    uv::set(
        &mut out,
        "generation",
        generation(st.tx_bitrate.as_ref())
            .or_else(|| generation(st.rx_bitrate.as_ref()))
            .map_or(Value::Null, Value::from),
    );
    out
}

/// The neighbours that have a hardware address, by their own (the last
/// entry for one counts), with it as text.
pub fn resolved(net: &dyn Net) -> HashMap<String, (String, Neighbor)> {
    net.neighbors()
        .into_iter()
        .filter_map(|n| Some((ip_text(n.dst?), (n.lladdr_text()?, n))))
        .filter(|(_, (mac, _))| mac != "00:00:00:00:00:00")
        .collect()
}

/// `ip -> link` for the members' addresses (`refresh_links`).
pub fn refresh(net: &dyn Net, root: &Root, ips: &[&Value]) -> Map<String, Value> {
    let mut out = Map::new();
    let neigh = resolved(net);
    let heard = bridge::heard(root);
    let names = netlink::ifnames(root);
    let mut ifaces: Option<HashMap<String, IfaceInfo>> = None;
    let mut station_cache: HashMap<u32, Option<Vec<Station>>> = HashMap::new();
    for ip_v in ips {
        let Some(ip) = ip_v.as_str() else {
            continue;
        };
        let Some((mac, n)) = neigh.get(ip) else {
            continue;
        };
        // its port, or the device itself when no bridge has heard it
        let port = bridge::source(n, &heard).map(|h| &h.port);
        let dev = port.or_else(|| names.get(&n.ifindex));
        let dev_text = dev.map_or("null", String::as_str);
        let wifi = root.exists(format!("/sys/class/net/{dev_text}/phy80211/name"));
        let mut link = Map::new();
        if wifi {
            let ifs = ifaces.get_or_insert_with(|| {
                net.wifi()
                    .into_iter()
                    .filter(|i| i.wiphy_freq.is_some_and(|f| f != 0))
                    .filter_map(|i| Some((i.ifname.clone()?, i)))
                    .collect()
            });
            uv::set(&mut link, "mac", json!(mac));
            link.extend(wifi_link(net, dev_text, mac, ifs, &mut station_cache));
        } else {
            // unreadable or -1 without a link
            let speed_text = root.read_or_empty(format!("/sys/class/net/{dev_text}/speed"));
            let speed = uv::trim(&speed_text).parse::<i64>().ok().filter(|s| *s > 0);
            uv::set(&mut link, "kind", json!("wired"));
            uv::set(&mut link, "mac", json!(mac));
            uv::set(&mut link, "dev", json!(dev));
            uv::set(&mut link, "port", json!(dev));
            uv::set(&mut link, "speed", json!(speed));
        }
        uv::set(&mut out, ip, Value::Object(link));
    }
    out
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    reason = "tests"
)]
pub(crate) mod tests {
    use super::*;

    /// A pretend kernel.
    #[derive(Debug, Default)]
    pub(crate) struct FakeNet {
        pub(crate) neigh: Vec<Neighbor>,
        pub(crate) wifi: Vec<IfaceInfo>,
        pub(crate) stations: HashMap<u32, Vec<Station>>,
        pub(crate) local: Vec<String>,
    }

    impl Net for FakeNet {
        fn neighbors(&self) -> Vec<Neighbor> {
            self.neigh.clone()
        }
        fn wifi(&self) -> Vec<IfaceInfo> {
            self.wifi.clone()
        }
        fn stations(&self, ifindex: u32) -> Option<Vec<Station>> {
            self.stations.get(&ifindex).cloned()
        }
        fn local_v4(&self) -> Vec<String> {
            self.local.clone()
        }
    }

    const PHONE: [u8; 6] = [2, 0, 0, 0, 2, 0];
    const MAC: [u8; 6] = [0x52, 0x55, 0xc0, 0xa8, 1, 2];

    fn neighbor(dst: &str, ifindex: i32, mac: [u8; 6]) -> Neighbor {
        Neighbor {
            family: netlink::AF_INET,
            ifindex,
            state: 2,
            dst: dst.parse().ok(),
            lladdr: Some(mac.to_vec()),
            confirmed: None,
        }
    }

    /// The LAN [`vm_like`]'s neighbours are on: the phone on Wi-Fi, the Mac
    /// on a cable, and `br-lan.1` the bridge's VLAN 1.
    pub(crate) fn lan(root: &Root) {
        let put = |path: &str, bytes: &[u8]| {
            let path = root.path(format!("/sys/class/net/{path}"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        put("br-lan/ifindex", b"5\n");
        put("br-lan.1/ifindex", b"6\n");
        put("br-lan/brif/eth0/port_no", b"0x1\n");
        put("br-lan/brif/phy1-ap0/port_no", b"0x2\n");
        // the kernel's table: an address, its port's number, not the
        // router's own, and when it was heard
        let entry =
            |mac: [u8; 6], port: u8| [&mac[..], &[port, 0, 1, 0, 0, 0, 0, 0, 0, 0]].concat();
        put(
            "br-lan/brforward",
            &[entry(MAC, 1), entry(PHONE, 2)].concat(),
        );
        put("eth0/speed", b"1000\n");
        put("phy1-ap0/phy80211/name", b"phy1\n");
    }

    pub(crate) fn vm_like() -> FakeNet {
        let sta = Station {
            mac: Some(PHONE),
            signal: Some(-27),
            tx_bitrate: Some(RateInfo {
                bitrate: Some(195),
                vht_mcs: Some(0),
                ..RateInfo::default()
            }),
            rx_bitrate: Some(RateInfo {
                bitrate: Some(130),
                ..RateInfo::default()
            }),
            ..Station::default()
        };
        let other = Station {
            mac: Some([2, 0, 0, 0, 9, 9]),
            ..Station::default()
        };
        FakeNet {
            neigh: vec![
                neighbor("192.168.1.110", 5, PHONE),
                neighbor("192.168.1.2", 5, MAC),
                neighbor("0.0.0.0", 1, [0; 6]),
            ],
            wifi: vec![
                IfaceInfo {
                    ifname: Some("phy1-ap0".into()),
                    ifindex: Some(9),
                    iftype: Some(3),
                    ssid: Some("milkflint-vm".into()),
                    wiphy_freq: Some(5180),
                    channel_width: Some(3),
                    ..IfaceInfo::default()
                },
                // the router's own link to another network
                IfaceInfo {
                    ifname: Some("phy0-sta0".into()),
                    ifindex: Some(10),
                    iftype: Some(2),
                    wiphy_freq: Some(2412),
                    ..IfaceInfo::default()
                },
            ],
            // the phone, and a device that's no member
            stations: HashMap::from([(9, vec![sta, other])]),
            local: vec!["192.168.1.1".into()],
        }
    }

    #[test]
    fn members_links() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        lan(&root);
        let ips = [
            json!("192.168.1.110"),
            json!("192.168.1.2"),
            json!("192.168.1.9"),
        ];
        // on the bridge itself, or on its VLAN 1, as the VLANs page sets it up
        for ifindex in [5, 6] {
            let mut net = vm_like();
            for n in &mut net.neigh {
                n.ifindex = ifindex;
            }
            let out = refresh(&net, &root, &ips.iter().collect::<Vec<_>>());
            assert_eq!(
                milkflint_core::ucjson::to_string(&Value::Object(out)),
                "{ \"192.168.1.110\": { \"mac\": \"02:00:00:00:02:00\", \"kind\": \"wifi\", \"dev\": \"phy1-ap0\", \"ssid\": \"milkflint-vm\", \"band\": \"5\", \"channel\": 36, \"width\": 80, \"signal\": -27, \"tx_mbit\": 19.5, \"rx_mbit\": 13.0, \"generation\": 5 }, \"192.168.1.2\": { \"kind\": \"wired\", \"mac\": \"52:55:c0:a8:01:02\", \"dev\": \"eth0\", \"port\": \"eth0\", \"speed\": 1000 } }"
            );
        }
    }

    #[test]
    fn a_member_on_no_port_the_tables_name() {
        let tmp = tempfile::tempdir().unwrap();
        let root = Root::at(tmp.path());
        lan(&root);
        let mut net = vm_like();
        // before anything was sent to it: what it sends with
        let sta = &mut net.stations.get_mut(&9).unwrap()[0];
        sta.tx_bitrate = None;
        sta.rx_bitrate.as_mut().unwrap().he_mcs = Some(1);
        let link = &refresh(&net, &root, &[&json!("192.168.1.110")])["192.168.1.110"];
        assert_eq!(
            (&link["generation"], &link["tx_mbit"]),
            (&json!(6), &Value::Null)
        );
        // its station is gone, and the other's device
        net.stations.clear();
        net.neigh[1].ifindex = 99;
        let ips = [json!("192.168.1.110"), json!("192.168.1.2"), Value::Null];
        let out = refresh(&net, &root, &ips.iter().collect::<Vec<_>>());
        assert_eq!(
            Value::Object(out),
            json!({
                "192.168.1.110": { "mac": "02:00:00:00:02:00", "kind": "wifi", "dev": "phy1-ap0" },
                "192.168.1.2": { "mac": "52:55:c0:a8:01:02", "kind": "wired", "dev": null, "port": null, "speed": null },
            })
        );
    }

    #[test]
    fn the_kernels_tables() {
        if std::env::var_os("MILKFLINT_LINUX").is_none() {
            return;
        }
        // near says something to far's own address: it finds far's hardware address
        let read = |path: &str| std::fs::read_to_string(path).unwrap();
        let far = read("/proc/net/if_inet6")
            .lines()
            .find(|l| l.starts_with("fe80") && l.ends_with(" far"))
            .map(|l| std::net::Ipv6Addr::from(u128::from_str_radix(&l[..32], 16).unwrap()))
            .unwrap();
        let near: u32 = read("/sys/class/net/near/ifindex").trim().parse().unwrap();
        let socket = std::net::UdpSocket::bind("[::]:0").unwrap();
        let _ = socket
            .send_to(b"hello", std::net::SocketAddrV6::new(far, 9, 0, near))
            .unwrap();
        let net = SystemNet::default();
        let known = (0..200).find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            resolved(&net).remove(&far.to_string())
        });
        let (mac, n) = known.unwrap();
        assert_eq!(mac, read("/sys/class/net/far/address").trim());
        assert_eq!(n.ifindex, i32::try_from(near).unwrap());
        let local = net.local_v4();
        assert!(local.contains(&"127.0.0.1".to_owned()) && local.contains(&"192.0.2.1".to_owned()));
        // no Wi-Fi here
        assert!(net.wifi().is_empty() && net.stations(1).is_none());
    }

    #[test]
    fn generations() {
        let rate = |r: RateInfo| generation(Some(&r));
        let d = RateInfo::default;
        assert_eq!(
            rate(RateInfo {
                eht_mcs: Some(1),
                he_mcs: Some(1),
                ..d()
            }),
            Some(7)
        );
        assert_eq!(
            rate(RateInfo {
                he_mcs: Some(1),
                ..d()
            }),
            Some(6)
        );
        assert_eq!(
            rate(RateInfo {
                mcs: Some(1),
                ..d()
            }),
            Some(4)
        );
        assert_eq!((rate(d()), generation(None)), (None, None));
    }

    #[test]
    fn channels() {
        assert_eq!(
            (channel(2412), channel(2484), channel(5180), channel(5955)),
            (1, 14, 36, 1)
        );
        assert_eq!((band(2412), band(5180), band(5955)), ("2.4", "5", "6"));
    }
}
