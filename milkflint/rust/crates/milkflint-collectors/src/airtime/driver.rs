//! The radios and their driver: what a pass reads of a device and of the
//! channel, and what it sets, with the kernel's own controls (nl80211 and
//! mac80211's debugfs).

use std::fs::OpenOptions;
use std::io::Write as _;

use milkflint_core::uc::truthy;
use milkflint_sys::Root;
use milkflint_sys::nl80211::{self, Nl80211};
use serde_json::Value;
use tracing::debug;

use super::num::{Num, uc_text};
use super::read::{Attempts, Pace, Rate};
use crate::netdevs;

/// mac80211's debugfs.
pub const DEBUGFS: &str = "/sys/kernel/debug/ieee80211";

// ---- what a pass reads ----------------------------------------------------

/// What a test gives of a device in place of the driver's files.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Given {
    /// `tx_attempts` (`Some(None)`: none).
    pub attempts: Option<Option<Attempts>>,
    /// `ps`'s `dozing_ms`.
    pub dozed: Option<Num>,
    /// `tx_pace`.
    pub pace: Option<Option<Pace>>,
    /// Traffic waiting (`aqm`).
    pub backlog: Option<bool>,
}

/// A device as a station dump gives it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Station {
    /// Its address (lower case).
    pub mac: Value,
    /// ... as text.
    pub mac_text: String,
    /// dBm (averaged where the driver says).
    pub signal: Value,
    /// Mbit/s the router sends to it at.
    pub rate: Num,
    /// Mbit/s it sends at.
    pub rx_rate: Value,
    /// Counters.
    pub tx_packets: Num,
    /// ...
    pub tx_retries: Num,
    /// ...
    pub tx_failed: Num,
    /// ...
    pub tx_bytes: Num,
    /// ...
    pub rx_bytes: Num,
    /// us of air the router's frames to it took.
    pub air_tx: Num,
    /// ... its frames to the router.
    pub air_rx: Num,
    /// Its airtime weight (`null`: the driver shares the air by none).
    pub weight: Num,
    /// How the router sends to it.
    pub tx_bitrate: Option<Rate>,
    /// How it sends to the router.
    pub rx_bitrate: Option<Rate>,
    /// Each antenna's signal.
    pub chains: Value,
    /// Seconds connected.
    pub connected: Value,
    /// A test's stand-ins for the driver's files.
    pub given: Given,
}

/// A counter of the kernel's, `null` where the driver has none.
fn count(c: Option<u64>) -> Num {
    c.map_or(Num::Null, |c| {
        Num::Int(i64::try_from(c).unwrap_or(i64::MAX))
    })
}

impl Station {
    /// A device of a test's fixture (`airtime once`).
    pub fn from_json(v: &Value) -> Self {
        let pass = |k: &str| v.get(k).cloned().unwrap_or(Value::Null);
        let rate = |k: &str| v.get(k).filter(|r| !r.is_null()).map(Rate::from_json);
        let mac = pass("mac");
        Self {
            mac_text: uc_text(&mac),
            mac,
            signal: pass("signal"),
            rate: Num::field(v, "rate"),
            rx_rate: pass("rx_rate"),
            tx_packets: Num::field(v, "tx_packets"),
            tx_retries: Num::field(v, "tx_retries"),
            tx_failed: Num::field(v, "tx_failed"),
            tx_bytes: Num::field(v, "tx_bytes"),
            rx_bytes: Num::field(v, "rx_bytes"),
            air_tx: Num::field(v, "air_tx"),
            air_rx: Num::field(v, "air_rx"),
            weight: Num::field(v, "weight"),
            tx_bitrate: rate("tx_bitrate"),
            rx_bitrate: rate("rx_bitrate"),
            chains: pass("chains"),
            connected: pass("connected"),
            given: Given {
                attempts: v
                    .get("attempts")
                    .map(|a| truthy(a).then(|| Attempts::from_json(a))),
                dozed: v.get("dozed").map(Num::of),
                pace: v.get("pace").map(|p| truthy(p).then(|| Pace::from_json(p))),
                backlog: v.get("backlog").map(truthy),
            },
        }
    }

    /// A device as nl80211 gives it.
    pub fn from_nl80211(s: &nl80211::Station) -> Self {
        let rate = |r: &nl80211::RateInfo| Rate {
            bitrate32: count(r.bitrate32.map(u64::from)),
            bitrate: count(r.bitrate.map(u64::from)),
            mhz: i64::from(r.mhz),
            mcs: r.mcs.map_or(Value::Null, Value::from),
            vht_mcs: r.vht_mcs.map_or(Value::Null, Value::from),
            vht_nss: r.vht_nss.map_or(Value::Null, Value::from),
            he_mcs: r.he_mcs.map_or(Value::Null, Value::from),
            he_nss: r.he_nss.map_or(Value::Null, Value::from),
            eht_mcs: r.eht_mcs.map_or(Value::Null, Value::from),
            eht_nss: r.eht_nss.map_or(Value::Null, Value::from),
        };
        let packets = |c: Option<u32>| count(c.map(u64::from)).or(Num::ZERO);
        let bytes = |c: Option<u64>, short: Option<u32>| {
            count(c.or_else(|| short.map(u64::from))).or(Num::ZERO)
        };
        let tx = s.tx_bitrate.as_ref().map(rate);
        let rx = s.rx_bitrate.as_ref().map(rate);
        let mac = s
            .mac
            .map_or(Value::Null, |m| Value::String(nl80211::format_mac(m)));
        Self {
            mac_text: uc_text(&mac),
            mac,
            signal: s.signal_avg.or(s.signal).map_or(Value::Null, Value::from),
            rate: Rate::mbit(tx.as_ref()),
            rx_rate: Rate::mbit(rx.as_ref()).to_value(),
            tx_packets: packets(s.tx_packets),
            tx_retries: packets(s.tx_retries),
            tx_failed: packets(s.tx_failed),
            tx_bytes: bytes(s.tx_bytes64, s.tx_bytes),
            rx_bytes: bytes(s.rx_bytes64, s.rx_bytes),
            air_tx: count(s.tx_duration).or(Num::ZERO),
            air_rx: count(s.rx_duration).or(Num::ZERO),
            weight: count(s.airtime_weight.map(u64::from)),
            tx_bitrate: tx,
            rx_bitrate: rx,
            chains: s
                .chain_signal_avg
                .as_ref()
                .or(s.chain_signal.as_ref())
                .map_or(Value::Null, |c| c.iter().map(|&v| Value::from(v)).collect()),
            connected: s.connected_time.map_or(Value::Null, Value::from),
            given: Given::default(),
        }
    }
}

/// A radio's counters for its channel, ms since it started.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Air {
    /// On the channel.
    pub time: Num,
    /// Busy.
    pub busy: Num,
    /// The radio sending (`null` where the driver doesn't say).
    pub tx: Num,
    /// The noise it measures there, dBm.
    pub noise: Value,
}

impl Air {
    /// Channel `freq`'s, of the counters nl80211 gives of each channel.
    fn of_channel(list: &[nl80211::Survey], freq: Num) -> Option<Self> {
        list.iter()
            .find(|s| {
                count(s.frequency.map(u64::from)).same(freq) && s.time.is_some() && s.busy.is_some()
            })
            .map(|s| Self {
                time: count(s.time),
                busy: count(s.busy),
                tx: count(s.time_tx),
                noise: s.noise.map_or(Value::Null, Value::from),
            })
    }

    /// From a test's fixture.
    pub fn from_json(v: &Value) -> Self {
        Self {
            time: Num::field(v, "time"),
            busy: Num::field(v, "busy"),
            tx: Num::field(v, "tx"),
            noise: v.get("noise").cloned().unwrap_or(Value::Null),
        }
    }
}

/// An interface's channel, as nl80211 says.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Iface {
    /// `enum nl80211_chan_width`.
    pub channel_width: Value,
    /// MHz.
    pub center_freq1: Num,
}

impl Iface {
    fn from_nl80211(i: &nl80211::IfaceInfo) -> Self {
        Self {
            channel_width: i.channel_width.map_or(Value::Null, Value::from),
            center_freq1: count(i.center_freq1.map(u64::from)),
        }
    }
}

/// An access point.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ap {
    /// Its interface.
    pub dev: String,
    /// Its radio.
    pub phy: String,
    /// MHz.
    pub freq: Num,
    /// hostapd's channel.
    pub channel: Value,
    /// Its network's name.
    pub ssid: Value,
    /// Its devices (`None`: dumped from nl80211).
    pub stations: Option<Vec<Station>>,
    /// A test's channel counters (`None`: asked of the radio).
    pub survey: Option<Option<Air>>,
    /// A test's channel (`None`: asked of the radio).
    pub iface: Option<Option<Iface>>,
}

impl Ap {
    /// From a test's fixture.
    pub fn from_json(v: &Value) -> Self {
        let pass = |k: &str| v.get(k).cloned().unwrap_or(Value::Null);
        Self {
            dev: uc_text(&pass("dev")),
            phy: uc_text(&pass("phy")),
            freq: Num::field(v, "freq"),
            channel: pass("channel"),
            ssid: pass("ssid"),
            stations: match v.get("stations") {
                None | Some(Value::Null) => None,
                Some(Value::Array(l)) => Some(l.iter().map(Station::from_json).collect()),
                Some(_) => Some(Vec::new()),
            },
            survey: v
                .get("survey")
                .map(|s| truthy(s).then(|| Air::from_json(s))),
            iface: v.get("iface").map(|i| {
                truthy(i).then(|| Iface {
                    channel_width: i.get("channel_width").cloned().unwrap_or(Value::Null),
                    center_freq1: Num::field(i, "center_freq1"),
                })
            }),
        }
    }
}

// ---- the radio and its driver ---------------------------------------------

/// The radios: nl80211 and mac80211's debugfs (paths are absolute, under
/// [`DEBUGFS`]).
pub trait Driver {
    /// A successful empty dump confirms departures. A failed dump is unknown.
    fn stations(&mut self, dev: &str) -> Option<Vec<Station>>;
    /// The radio's counters for channel `freq`, `None` where it keeps none.
    fn survey(&mut self, dev: &str, freq: Num) -> Option<Air>;
    /// An interface's channel.
    fn interface(&mut self, dev: &str) -> Option<Iface>;
    /// Sets a device's airtime weight.
    fn set_weight(&mut self, dev: &str, mac: &str, weight: Num);
    /// A file's text, `None` when it can't be read.
    fn read(&mut self, path: &str) -> Option<String>;
    /// Returns true only when the driver accepts the complete write.
    fn write(&mut self, path: &str, text: &str) -> bool;
}

/// The router's radios.
#[derive(Debug)]
pub struct System {
    root: Root,
    nl: Nl80211,
}

impl System {
    /// nl80211, and files under `root`.
    pub const fn new(root: Root) -> Self {
        Self {
            root,
            nl: Nl80211::new(),
        }
    }

    fn ifindex(&self, dev: &str) -> Option<u32> {
        self.root
            .read_line(format!("/sys/class/net/{dev}/ifindex"))?
            .parse()
            .ok()
    }
}

impl Driver for System {
    /// Its VLANs' devices with them; unknown when any of them can't be read.
    fn stations(&mut self, dev: &str) -> Option<Vec<Station>> {
        let mut out = Vec::new();
        for netdev in netdevs::with_vlans(&self.root, dev) {
            let i = self.ifindex(&netdev)?;
            let list = self
                .nl
                .stations(i)
                .inspect_err(|e| debug!("{netdev}: stations: {e}"))
                .ok()?;
            out.extend(list.iter().map(Station::from_nl80211));
        }
        Some(out)
    }

    fn survey(&mut self, dev: &str, freq: Num) -> Option<Air> {
        Air::of_channel(&self.nl.survey(self.ifindex(dev)?).ok()?, freq)
    }

    fn interface(&mut self, dev: &str) -> Option<Iface> {
        let info = self.nl.interface_info(self.ifindex(dev)?).ok()?;
        Some(Iface::from_nl80211(&info))
    }

    fn set_weight(&mut self, dev: &str, mac: &str, weight: Num) {
        let (Some(i), Some(to), Num::Int(w)) = (self.ifindex(dev), nl80211::parse_mac(mac), weight)
        else {
            return;
        };
        let w = u16::try_from(w.max(0)).unwrap_or(u16::MAX);
        if let Err(e) = self.nl.set_airtime_weight(i, to, w) {
            debug!("{dev} {mac}: airtime weight: {e}");
        }
    }

    fn read(&mut self, path: &str) -> Option<String> {
        self.root.read(path).ok().flatten()
    }

    fn write(&mut self, path: &str, text: &str) -> bool {
        // debugfs makes no files: one that isn't there is a setting the
        // driver doesn't have
        let Ok(mut f) = OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(self.root.path(path))
        else {
            return false;
        };
        f.write_all(text.as_bytes()).is_ok()
    }
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use super::super::tests::write;
    use super::*;
    use serde_json::json;

    #[test]
    fn a_device_as_nl80211_gives_it() {
        let s = nl80211::Station {
            mac: Some([0xaa, 0, 0, 0, 0, 5]),
            signal: Some(-50),
            tx_bytes: Some(7),
            rx_bytes: Some(8),
            rx_bytes64: Some(1 << 40),
            tx_packets: Some(3),
            tx_duration: Some(u64::MAX),
            airtime_weight: Some(256),
            connected_time: Some(60),
            chain_signal: Some(vec![-51, -52]),
            tx_bitrate: Some(nl80211::RateInfo {
                bitrate32: Some(12_010),
                he_mcs: Some(11),
                he_nss: Some(2),
                mhz: 80,
                ..nl80211::RateInfo::default()
            }),
            ..nl80211::Station::default()
        };
        let got = Station::from_nl80211(&s);
        assert_eq!(got.mac_text, "aa:00:00:00:00:05");
        assert_eq!((&got.mac, &got.signal), (&json!(got.mac_text), &json!(-50)));
        assert!(got.rate.same(Num::Dbl(1201.0)));
        assert_eq!(got.rx_rate, json!(0.0));
        assert_eq!(got.tx_bitrate.unwrap().he_mcs, json!(11));
        assert_eq!(got.rx_bitrate, None);
        // the 64-bit count where the driver has one; what it has not is 0
        assert_eq!(
            (got.tx_bytes, got.rx_bytes),
            (Num::Int(7), Num::Int(1 << 40))
        );
        assert_eq!((got.tx_packets, got.tx_failed), (Num::Int(3), Num::ZERO));
        assert_eq!((got.air_tx, got.air_rx), (Num::Int(i64::MAX), Num::ZERO));
        assert_eq!(got.weight, Num::Int(256));
        assert_eq!(got.chains, json!([-51, -52]));
        assert_eq!(got.connected, json!(60));
        // the averages come first
        let averaged = Station::from_nl80211(&nl80211::Station {
            signal_avg: Some(-61),
            chain_signal_avg: Some(vec![-62]),
            ..s
        });
        assert_eq!(averaged.signal, json!(-61));
        assert_eq!(averaged.chains, json!([-62]));
        // and nothing at all: nulls, no address
        let none = Station::from_nl80211(&nl80211::Station::default());
        assert_eq!(
            (none.mac, none.signal, none.weight),
            (json!(null), json!(null), Num::Null)
        );
        assert_eq!((none.chains, none.connected), (json!(null), json!(null)));
    }

    #[test]
    fn a_channel_as_nl80211_gives_it() {
        let on = |mhz: u32, busy: Option<u64>| nl80211::Survey {
            frequency: Some(mhz),
            noise: Some(-92),
            time: Some(1000),
            busy,
            time_tx: None,
        };
        let list = [on(5180, Some(1)), on(5200, None), on(5200, Some(300))];
        let air = Air::of_channel(&list, Num::Int(5200)).unwrap();
        assert_eq!((air.time, air.busy), (Num::Int(1000), Num::Int(300)));
        assert_eq!((air.tx, air.noise), (Num::Null, json!(-92)));
        assert_eq!(Air::of_channel(&list, Num::Int(2412)), None);
        assert_eq!(Air::of_channel(&list[1..2], Num::Int(5200)), None);
        let info = nl80211::IfaceInfo {
            channel_width: Some(3),
            center_freq1: Some(5210),
            ..nl80211::IfaceInfo::default()
        };
        assert_eq!(
            Iface::from_nl80211(&info),
            Iface {
                channel_width: json!(3),
                center_freq1: Num::Int(5210),
            }
        );
    }

    /// In a fixture, an access point's devices left out are the radio's to
    /// say; an empty list is nobody there.
    #[test]
    fn an_access_point_of_a_fixture() {
        let of = |stations: Value| {
            let ap = Ap::from_json(&json!({ "dev": "a", "phy": "b", "stations": stations }));
            ap.stations.map(|l| l.len())
        };
        assert_eq!(Ap::from_json(&json!({ "dev": "a" })).stations, None);
        assert_eq!(of(Value::Null), None);
        assert_eq!(of(json!([])), Some(0));
        assert_eq!(of(json!([{ "mac": "aa:00:00:00:00:05" }])), Some(1));
    }

    /// The router's own driver where there's no radio: nothing is known,
    /// which isn't the same as nobody there.
    #[test]
    fn the_driver_without_a_radio() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        write(&root, "/sys/class/net/phy1-ap0/ifindex", "2000000000\n");
        let mut drv = System::new(root.clone());
        assert_eq!(drv.stations("phy1-ap0"), None);
        assert_eq!(drv.stations("gone"), None);
        assert_eq!(drv.survey("phy1-ap0", Num::Int(5180)), None);
        assert_eq!(drv.survey("gone", Num::Int(5180)), None);
        assert_eq!(drv.interface("phy1-ap0"), None);
        assert_eq!(drv.interface("gone"), None);
        drv.set_weight("phy1-ap0", "aa:00:00:00:00:01", Num::Int(80));
        drv.set_weight("phy1-ap0", "not a mac", Num::Int(80));
        // a setting is written where the driver has the file, and only there
        write(&root, "/there", "123456\n");
        assert!(drv.write("/there", "80\n"));
        assert_eq!(drv.read("/there").as_deref(), Some("80\n"));
        assert!(!drv.write("/none", "80\n"));
        assert!(!root.exists("/none"));
        assert_eq!(drv.read("/none"), None);
    }
}
