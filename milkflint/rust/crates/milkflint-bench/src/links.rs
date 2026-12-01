//! Where each member is connected.
//!
//! The neighbour table's hardware address for its IP, the bridge port that
//! address was learned on, and for a Wi-Fi port the station's signal and
//! rates (as the plugin read them through ucode's `rtnl` and `nl80211`).

use std::collections::HashMap;
use std::sync::Mutex;

use milkflint_core::inet;
use milkflint_sys::nl80211::{Nl80211, RateInfo, Station};
use milkflint_sys::{Root, netlink};
use serde_json::{Map, Value, json};

use crate::uv;

/// A neighbour table entry, as rtnl gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Neigh {
    /// Its address.
    pub dst: String,
    /// Its device's name.
    pub dev: Option<String>,
    /// Its hardware address (`aa:bb:…`).
    pub lladdr: String,
}

/// A bridge forwarding entry, as rtnl gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fdb {
    /// The bridge.
    pub master: Option<String>,
    /// The hardware address.
    pub lladdr: Option<String>,
    /// The port.
    pub dev: Option<String>,
    /// `ndm_state`.
    pub state: u16,
    /// Its VLAN.
    pub vlan: Option<u16>,
}

/// A Wi-Fi interface (`NL80211_CMD_GET_INTERFACE`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiIface {
    pub ifname: String,
    pub ifindex: Option<u32>,
    pub iftype: Option<u32>,
    pub ssid: Option<String>,
    pub freq: Option<u32>,
    pub width: Option<u32>,
}

/// The kernel's tables the bench reads (a fake in tests).
pub trait Net: Send + Sync + std::fmt::Debug {
    /// The IPv4 then IPv6 neighbour tables, in the kernel's order.
    fn neighbors(&self) -> Vec<Neigh>;
    /// The bridges' forwarding entries.
    fn bridge(&self) -> Vec<Fdb>;
    /// The Wi-Fi interfaces.
    fn wifi(&self) -> Vec<WifiIface>;
    /// The stations of a Wi-Fi interface (`None`: the dump failed).
    fn stations(&self, ifindex: u32) -> Option<Vec<Station>>;
    /// The router's own IPv4 addresses.
    fn local_v4(&self) -> Vec<String>;
}

/// The kernel itself.
#[derive(Debug, Default)]
pub struct SystemNet {
    root: Root,
    nl: Mutex<Nl80211>,
}

impl SystemNet {
    /// Over the real `/sys` (for the interfaces' names).
    pub const fn new(root: Root) -> Self {
        Self {
            root,
            nl: Mutex::new(Nl80211::new()),
        }
    }

    fn nl(&self) -> std::sync::MutexGuard<'_, Nl80211> {
        milkflint_core::lock(&self.nl)
    }
}

fn ip_text(ip: std::net::IpAddr) -> String {
    match ip {
        std::net::IpAddr::V4(a) => inet::ntop(&inet::Ip::V4(a.octets())),
        std::net::IpAddr::V6(a) => inet::ntop(&inet::Ip::V6(a.octets())),
    }
}

impl Net for SystemNet {
    fn neighbors(&self) -> Vec<Neigh> {
        let names = netlink::ifnames(&self.root);
        let mut out = Vec::new();
        for family in [netlink::AF_INET, netlink::AF_INET6] {
            for n in netlink::neighbors(family).unwrap_or_default() {
                let (Some(dst), Some(lladdr)) = (n.dst, n.lladdr_text()) else {
                    continue;
                };
                out.push(Neigh {
                    dst: ip_text(dst),
                    dev: names.get(&n.ifindex).cloned(),
                    lladdr,
                });
            }
        }
        out
    }

    fn bridge(&self) -> Vec<Fdb> {
        let names = netlink::ifnames(&self.root);
        netlink::bridge_entries()
            .unwrap_or_default()
            .into_iter()
            .map(|e| Fdb {
                master: e
                    .master
                    .and_then(|m| i32::try_from(m).ok())
                    .and_then(|m| names.get(&m).cloned()),
                lladdr: e.lladdr_text(),
                dev: names.get(&e.ifindex).cloned(),
                state: e.state,
                vlan: e.vlan,
            })
            .collect()
    }

    fn wifi(&self) -> Vec<WifiIface> {
        self.nl()
            .interfaces()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|i| {
                Some(WifiIface {
                    ifname: i.ifname?,
                    ifindex: i.ifindex,
                    iftype: i.iftype,
                    ssid: i.ssid,
                    freq: i.wiphy_freq,
                    width: i.channel_width,
                })
            })
            .collect()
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

fn mbit(rate: Option<&RateInfo>) -> Value {
    rate.and_then(|r| r.bitrate32.or_else(|| r.bitrate.map(u32::from)))
        .map_or(Value::Null, |b| uv::double(f64::from(b) / 10.0))
}

/// One Wi-Fi member's link: the station's signal and rates on `dev`.
fn wifi_link(
    net: &dyn Net,
    dev: &str,
    mac: &str,
    ifaces: &HashMap<String, WifiIface>,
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
    let freq = i.freq.map_or(0, i64::from);
    let width = i
        .width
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

/// `ip -> link` for the members' addresses (`refresh_links`).
pub fn refresh(net: &dyn Net, root: &Root, ips: &[&Value]) -> Map<String, Value> {
    let mut out = Map::new();
    let mut neigh: HashMap<String, Neigh> = HashMap::new();
    for n in net.neighbors() {
        if !n.lladdr.is_empty() && n.lladdr != "00:00:00:00:00:00" && !n.dst.is_empty() {
            drop(neigh.insert(n.dst.clone(), n));
        }
    }
    let mut port: HashMap<String, Option<String>> = HashMap::new();
    for f in net.bridge() {
        if let (Some(master), Some(lladdr)) = (&f.master, &f.lladdr)
            && !lladdr.is_empty()
            && f.state & 128 == 0
            && f.vlan.is_none()
        {
            drop(port.insert(format!("{master} {lladdr}"), f.dev.clone()));
        }
    }
    let mut ifaces: Option<HashMap<String, WifiIface>> = None;
    let mut station_cache: HashMap<u32, Option<Vec<Station>>> = HashMap::new();
    for ip_v in ips {
        let Some(ip) = ip_v.as_str() else {
            continue;
        };
        let Some(n) = neigh.get(ip) else {
            continue;
        };
        let ndev = n.dev.clone();
        let key = format!("{} {}", ndev.as_deref().unwrap_or("null"), n.lladdr);
        let dev = port.get(&key).cloned().flatten().or(ndev);
        let dev_text = dev.clone().unwrap_or_else(|| "null".to_owned());
        let wifi = !dev_text.contains('/')
            && root
                .read_bytes(format!("/sys/class/net/{dev_text}/phy80211/name"))
                .ok()
                .flatten()
                .is_some();
        let mut link = Map::new();
        if wifi {
            let ifs = ifaces.get_or_insert_with(|| {
                net.wifi()
                    .into_iter()
                    .filter(|i| i.freq.is_some_and(|f| f != 0) && !i.ifname.is_empty())
                    .map(|i| (i.ifname.clone(), i))
                    .collect()
            });
            uv::set(&mut link, "mac", json!(n.lladdr));
            link.extend(wifi_link(
                net,
                &dev_text,
                &n.lladdr,
                ifs,
                &mut station_cache,
            ));
        } else {
            let speed_text = if dev_text.contains('/') {
                String::new()
            } else {
                root.read(format!("/sys/class/net/{dev_text}/speed"))
                    .ok()
                    .flatten()
                    .unwrap_or_default()
            };
            let speed = milkflint_core::uc::to_number(uv::trim(&speed_text));
            let speed = if speed.as_f64() > 0.0 {
                speed.to_json().unwrap_or(Value::Null)
            } else {
                Value::Null
            };
            let dv = dev.map_or(Value::Null, Value::from);
            uv::set(&mut link, "kind", json!("wired"));
            uv::set(&mut link, "mac", json!(n.lladdr));
            uv::set(&mut link, "dev", dv.clone());
            uv::set(&mut link, "port", dv);
            uv::set(&mut link, "speed", speed);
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
        pub(crate) neigh: Vec<Neigh>,
        pub(crate) fdb: Vec<Fdb>,
        pub(crate) wifi: Vec<WifiIface>,
        pub(crate) stations: HashMap<u32, Vec<Station>>,
        pub(crate) local: Vec<String>,
    }

    impl Net for FakeNet {
        fn neighbors(&self) -> Vec<Neigh> {
            self.neigh.clone()
        }
        fn bridge(&self) -> Vec<Fdb> {
            self.fdb.clone()
        }
        fn wifi(&self) -> Vec<WifiIface> {
            self.wifi.clone()
        }
        fn stations(&self, ifindex: u32) -> Option<Vec<Station>> {
            self.stations.get(&ifindex).cloned()
        }
        fn local_v4(&self) -> Vec<String> {
            self.local.clone()
        }
    }

    pub(crate) fn vm_like() -> FakeNet {
        let sta = Station {
            mac: Some([2, 0, 0, 0, 2, 0]),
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
        FakeNet {
            neigh: vec![
                Neigh {
                    dst: "192.168.1.110".into(),
                    dev: Some("br-lan".into()),
                    lladdr: "02:00:00:00:02:00".into(),
                },
                Neigh {
                    dst: "192.168.1.2".into(),
                    dev: Some("br-lan".into()),
                    lladdr: "52:55:c0:a8:01:02".into(),
                },
                Neigh {
                    dst: "0.0.0.0".into(),
                    dev: Some("lo".into()),
                    lladdr: "00:00:00:00:00:00".into(),
                },
            ],
            fdb: vec![
                Fdb {
                    master: Some("br-lan".into()),
                    lladdr: Some("52:55:c0:a8:01:02".into()),
                    dev: Some("eth0".into()),
                    state: 2,
                    vlan: None,
                },
                Fdb {
                    master: Some("br-lan".into()),
                    lladdr: Some("02:00:00:00:02:00".into()),
                    dev: Some("phy1-ap0".into()),
                    state: 2,
                    vlan: None,
                },
                Fdb {
                    master: Some("br-lan".into()),
                    lladdr: Some("02:00:00:00:02:00".into()),
                    dev: Some("eth9".into()),
                    state: 128,
                    vlan: None,
                },
            ],
            wifi: vec![WifiIface {
                ifname: "phy1-ap0".into(),
                ifindex: Some(9),
                iftype: Some(3),
                ssid: Some("milkflint-vm".into()),
                freq: Some(5180),
                width: Some(3),
            }],
            stations: HashMap::from([(9, vec![sta])]),
            local: vec!["192.168.1.1".into()],
        }
    }

    #[test]
    fn members_links() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path("/sys/class/net/phy1-ap0/phy80211")).unwrap();
        std::fs::write(root.path("/sys/class/net/phy1-ap0/phy80211/name"), "phy1\n").unwrap();
        std::fs::create_dir_all(root.path("/sys/class/net/eth0")).unwrap();
        std::fs::write(root.path("/sys/class/net/eth0/speed"), "1000\n").unwrap();
        let net = vm_like();
        let ips = [
            json!("192.168.1.110"),
            json!("192.168.1.2"),
            json!("192.168.1.9"),
        ];
        let refs: Vec<&Value> = ips.iter().collect();
        let out = refresh(&net, &root, &refs);
        assert_eq!(
            milkflint_core::ucjson::to_string(&Value::Object(out)),
            "{ \"192.168.1.110\": { \"mac\": \"02:00:00:00:02:00\", \"kind\": \"wifi\", \"dev\": \"phy1-ap0\", \"ssid\": \"milkflint-vm\", \"band\": \"5\", \"channel\": 36, \"width\": 80, \"signal\": -27, \"tx_mbit\": 19.5, \"rx_mbit\": 13.0, \"generation\": 5 }, \"192.168.1.2\": { \"kind\": \"wired\", \"mac\": \"52:55:c0:a8:01:02\", \"dev\": \"eth0\", \"port\": \"eth0\", \"speed\": 1000 } }"
        );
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
