//! The service and the feature's call: what they read and set.
//!
//! Once a second (`airtime`, a procd service): every Wi-Fi device's link
//! measured, judged ([`super::model`]) and, where its band is on, its share
//! of the air set, all with the kernel's own controls:
//!
//! - the device's airtime weight (nl80211), which mac80211's airtime
//!   scheduler shares the air by;
//! - for a weak or lost device, its AQL limits for best effort and
//!   background (debugfs `aql`), so only a frame or two wait in the radio;
//! - with the MilkFlint mt76 (per-device `tx_tries` and `tx_pace`), how many
//!   times its frames are sent, and the part of the time its ordinary
//!   traffic may be sent for while a device that isn't paced has traffic
//!   waiting.
//!
//! On per band (`milkflint.wifi.airtime_2g`/`_5g`/`_6g` "1"), read every
//! second with the band's rates and goals. Off, a band's devices keep the
//! kernel's defaults; with every band off (as a new install is) it idles and
//! measures nothing, whether the page is open or not. Nothing is saved: a
//! device that joins again starts with a full share, and when a band is
//! switched off or the service stops, every device it changed gets the
//! defaults back. What it sees and does goes to `/tmp/milkflint/airtime.json`
//! for the page, with a minute of history; how busy the channel is it reads
//! only while someone looks (`status` touches `airtime.watch`).

use std::borrow::Cow;
use std::collections::VecDeque;
use std::fs::OpenOptions;
use std::future::Future;
use std::io::Write as _;
use std::os::unix::fs::MetadataExt as _;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use milkflint_core::uc::truthy;
use milkflint_sys::nl80211::{self, Nl80211};
use milkflint_sys::uci::{Uci, UciValue};
use milkflint_sys::{Clock, Root};
use milkflint_ubus::{Bus, Call, HandlerError, NO_ARGS, Object, Status};
use serde_json::{Map, Value, json};
use tracing::debug;

use super::model::{
    self, Attempts, AutoEntry, Band, Class, Figures, Num, Pace, Policy, Rate, Settings,
    WEIGHT_FULL, aql_limits, attempts_delta, auto_pace, band_of, block_of, decide, phy_of,
    settings_of, uc_text,
};
use super::wire::{self, Device, Json, Row, Sec};

/// mac80211's debugfs.
pub const DEBUGFS: &str = "/sys/kernel/debug/ieee80211";
/// Where the state is kept.
pub const STATE_DIR: &str = "/tmp/milkflint";
/// What the service sees and does, for the page.
pub const STATE: &str = "/tmp/milkflint/airtime.json";
/// Touched by `status`: someone is looking.
pub const WATCH: &str = "/tmp/milkflint/airtime.watch";
/// dnsmasq's leases.
const LEASES: &str = "/tmp/dhcp.leases";
/// Seconds of history kept for the page.
const HISTORY: usize = 60;
/// Seconds a look at the page keeps the channel being read.
const WATCH_FOR: i64 = 20;
/// Names and the radios' sections are read again after this many seconds.
const NAMES_EVERY: i64 = 30;
/// A state older than this many seconds says the service isn't running.
const FRESH: i64 = 5;
/// ubus calls of a pass (ucode's `connect(null, 5)`).
const UBUS_TIMEOUT: Duration = Duration::from_secs(5);
/// Between passes with every band off.
const IDLE_EVERY: Duration = Duration::from_millis(2000);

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

/// Counters of a station, kept for the next second.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Counters {
    tx_packets: Num,
    tx_retries: Num,
    tx_failed: Num,
    tx_bytes: Num,
    rx_bytes: Num,
    air_tx: Num,
    air_rx: Num,
}

impl Station {
    const fn counters(&self) -> Counters {
        Counters {
            tx_packets: self.tx_packets,
            tx_retries: self.tx_retries,
            tx_failed: self.tx_failed,
            tx_bytes: self.tx_bytes,
            rx_bytes: self.rx_bytes,
            air_tx: self.air_tx,
            air_rx: self.air_rx,
        }
    }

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
            bitrate32: r.bitrate32.map_or(Num::Null, |b| Num::Int(i64::from(b))),
            bitrate: r.bitrate.map_or(Num::Null, |b| Num::Int(i64::from(b))),
            mhz: i64::from(r.mhz),
            mcs: r.mcs.map_or(Value::Null, Value::from),
            vht_mcs: r.vht_mcs.map_or(Value::Null, Value::from),
            vht_nss: r.vht_nss.map_or(Value::Null, Value::from),
            he_mcs: r.he_mcs.map_or(Value::Null, Value::from),
            he_nss: r.he_nss.map_or(Value::Null, Value::from),
            eht_mcs: r.eht_mcs.map_or(Value::Null, Value::from),
            eht_nss: r.eht_nss.map_or(Value::Null, Value::from),
        };
        let count = |c: Option<u32>| Num::Int(i64::from(c.unwrap_or(0)));
        let big = |c: Option<u64>| c.map(|c| Num::Int(i64::try_from(c).unwrap_or(i64::MAX)));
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
            tx_packets: count(s.tx_packets),
            tx_retries: count(s.tx_retries),
            tx_failed: count(s.tx_failed),
            tx_bytes: big(s.tx_bytes64)
                .or_else(|| s.tx_bytes.map(|b| Num::Int(i64::from(b))))
                .unwrap_or(Num::ZERO),
            rx_bytes: big(s.rx_bytes64)
                .or_else(|| s.rx_bytes.map(|b| Num::Int(i64::from(b))))
                .unwrap_or(Num::ZERO),
            air_tx: big(s.tx_duration).unwrap_or(Num::ZERO),
            air_rx: big(s.rx_duration).unwrap_or(Num::ZERO),
            weight: s
                .airtime_weight
                .map_or(Num::Null, |w| Num::Int(i64::from(w))),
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
    fn stations(&mut self, dev: &str) -> Option<Vec<Station>> {
        let i = self.ifindex(dev)?;
        let list = self
            .nl
            .stations(i)
            .inspect_err(|e| debug!("{dev}: stations: {e}"))
            .ok()?;
        Some(list.iter().map(Station::from_nl80211).collect())
    }

    fn survey(&mut self, dev: &str, freq: Num) -> Option<Air> {
        let list = self.nl.survey(self.ifindex(dev)?).ok()?;
        let opt = |v: Option<u64>| {
            v.map_or(Num::Null, |v| {
                Num::Int(i64::try_from(v).unwrap_or(i64::MAX))
            })
        };
        list.iter()
            .find(|s| {
                s.frequency
                    .map_or(Num::Null, |f| Num::Int(i64::from(f)))
                    .same(freq)
                    && s.time.is_some()
                    && s.busy.is_some()
            })
            .map(|s| Air {
                time: opt(s.time),
                busy: opt(s.busy),
                tx: opt(s.time_tx),
                noise: s.noise.map_or(Value::Null, Value::from),
            })
    }

    fn interface(&mut self, dev: &str) -> Option<Iface> {
        let i = self.nl.interface(self.ifindex(dev)?).ok()?;
        Some(Iface {
            channel_width: i.channel_width.map_or(Value::Null, Value::from),
            center_freq1: i.center_freq1.map_or(Num::Null, |c| Num::Int(i64::from(c))),
        })
    }

    fn set_weight(&mut self, dev: &str, mac: &str, weight: Num) {
        let (Some(i), Some(mac)) = (self.ifindex(dev), nl80211::parse_mac(mac)) else {
            return;
        };
        let Num::Int(w) = weight else {
            return;
        };
        let clamped = w.clamp(0, i64::from(u16::MAX));
        if let Err(e) =
            self.nl
                .set_airtime_weight(i, mac, u16::try_from(clamped).unwrap_or(u16::MAX))
        {
            debug!("{dev} {mac:?}: airtime weight: {e}");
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

/// A device's file in debugfs.
fn station_path(phy: &str, dev: &str, mac: &str, file: &str) -> String {
    format!("{DEBUGFS}/{phy}/netdev:{dev}/stations/{mac}/{file}")
}

/// Remember best effort and background separately. If the driver takes
/// only one write, the next pass retries the other one, and we can still
/// undo the one that succeeded.
type AppliedAql = [Option<[i64; 2]>; 2];

fn set_aql(
    drv: &mut impl Driver,
    phy: &str,
    dev: &str,
    mac: &str,
    applied: &mut AppliedAql,
    limits: Option<[i64; 2]>,
) {
    if *applied == [limits; 2] {
        return;
    }
    let defaults = limits.is_none().then(|| {
        aql_limits(
            &drv.read(&format!("{DEBUGFS}/{phy}/aql_txq_limit"))
                .unwrap_or_default(),
        )
    });
    let path = station_path(phy, dev, mac, "aql");
    for (ac, current) in [2_usize, 3].into_iter().zip(applied) {
        if *current == limits {
            continue;
        }
        let l = limits
            .map(|[lo, hi]| [Num::Int(lo), Num::Int(hi)])
            .or_else(|| defaults.as_ref()?.get(ac).copied().flatten());
        let Some([lo, hi]) = l else {
            continue;
        };
        if drv.write(
            &path,
            &format!("limit {ac} {} {}\n", lo.to_text(), hi.to_text()),
        ) {
            *current = limits;
        }
    }
}

/// Writes a number to a device's file; `false` where it has none.
fn set_number(drv: &mut impl Driver, path: &str, n: Num) -> bool {
    drv.write(path, &format!("{}\n", n.to_text()))
}

// ---- the policy's memory --------------------------------------------------

/// A device's last reading.
#[derive(Debug, Clone, Copy)]
struct Prev {
    t: Num,
    c: Counters,
    att: Option<Attempts>,
    dozed: Num,
    paced: Option<Pace>,
}

/// A device the service knows: what it measured and what it set.
#[derive(Debug, Clone)]
struct Sta {
    dev: String,
    phy: String,
    mac: String,
    policy: Option<Policy>,
    applied_weight: Num,
    applied_aql: AppliedAql,
    applied_tries: Num,
    applied_pace: Num,
    prev: Option<Prev>,
    seen: bool,
}

/// A radio's channel reading, and when.
#[derive(Debug, Clone)]
struct LastAir {
    air: Air,
    t: Num,
}

/// A radio the service knows.
#[derive(Debug, Clone, Default)]
struct RadioState {
    phy: String,
    history: VecDeque<Sec>,
    air: Option<LastAir>,
}

/// What a pass is given.
#[derive(Debug, Clone, Copy)]
pub struct PassInput<'a> {
    /// The access points.
    pub aps: &'a [Ap],
    /// phy -> its wifi-device section.
    pub radio_of: &'a Map<String, Value>,
    /// The bands the policy is on for (by [`Band::index`]).
    pub on: [bool; 3],
    /// MAC -> name.
    pub known: &'a Map<String, Value>,
    /// Seconds, with a fraction.
    pub now: Num,
    /// Sets nothing, reads only what a test doesn't give.
    pub dry: bool,
    /// The page is looked at: the channel is read too.
    pub watched: bool,
    /// `milkflint.wifi`.
    pub wifi: Option<&'a Map<String, Value>>,
}

/// A device's second, measured.
#[derive(Debug, Clone, Copy)]
struct Entry {
    ap: usize,
    station: usize,
    sta: usize,
    paced: Option<Pace>,
    held: Num,
    backlog: bool,
    air: Num,
    air_tx: Num,
    air_rx: Num,
    tx_mbit: Num,
    rx_mbit: Num,
    asleep: Num,
}

/// The service's memory between seconds: the devices and radios it knows.
#[derive(Debug, Default)]
pub struct Airtime {
    stations: Vec<Sta>,
    radios: Vec<RadioState>,
}

impl Airtime {
    fn sta_index(&mut self, dev: &str, phy: &str, mac: &str) -> usize {
        if let Some(i) = self
            .stations
            .iter()
            .position(|s| s.dev == dev && s.mac == mac)
        {
            return i;
        }
        self.stations.push(Sta {
            dev: dev.to_owned(),
            phy: phy.to_owned(),
            mac: mac.to_owned(),
            policy: None,
            applied_weight: Num::Null,
            applied_aql: [None; 2],
            applied_tries: Num::ZERO,
            applied_pace: Num::ZERO,
            prev: None,
            seen: false,
        });
        self.stations.len().saturating_sub(1)
    }

    /// One second: every radio's devices measured, judged and, where the
    /// band is on (and the pass isn't dry), set. Returns the radios as the
    /// page reads them.
    pub fn pass(&mut self, p: &PassInput<'_>, drv: &mut impl Driver) -> Vec<Row> {
        for s in &mut self.stations {
            s.seen = false;
        }
        let mut groups: Vec<(&str, Vec<&Ap>)> = Vec::new();
        for ap in p.aps {
            match groups.iter_mut().find(|(phy, _)| *phy == ap.phy) {
                Some((_, aps)) => aps.push(ap),
                None => groups.push((&ap.phy, vec![ap])),
            }
        }
        let mut rows = Vec::with_capacity(groups.len());
        for (phy, aps) in &groups {
            // A missing hostapd status says nothing about the band. A
            // sibling AP on this radio can still supply its frequency.
            let first = aps.iter().copied().find(|ap| ap.freq.gt(Num::ZERO));
            // (no devices asked for on a radio whose band isn't known)
            let dumps: Option<Vec<Cow<'_, [Station]>>> = first.and_then(|_| {
                aps.iter()
                    .map(|ap| {
                        ap.stations.as_ref().map_or_else(
                            || drv.stations(&ap.dev).map(Cow::Owned),
                            |list| Some(Cow::Borrowed(list.as_slice())),
                        )
                    })
                    .collect()
            });
            if let (Some(first), Some(dumps)) = (first, dumps) {
                let band = band_of(first.freq);
                let on = p.on.get(band.index()).copied().unwrap_or(false);
                let cfg = settings_of(p.wifi, band);
                let cx = Radio {
                    phy,
                    on,
                    auto: on && cfg.strength.is_some(),
                    cfg,
                    p,
                };
                rows.push(self.radio_pass(&cx, first, aps, &dumps, drv));
            } else {
                // Shares depend on every AP. Don't make decisions from a
                // partial sample or lose the settings we have to restore.
                for s in &mut self.stations {
                    if s.phy == *phy && aps.iter().any(|ap| ap.dev == s.dev) {
                        s.seen = true;
                    }
                }
            }
        }
        // devices that left: nothing to give back, the kernel forgot them
        self.stations.retain(|s| s.seen);
        self.radios
            .retain(|r| groups.iter().any(|(phy, _)| *phy == r.phy));
        rows
    }

    fn radio_pass(
        &mut self,
        cx: &Radio<'_>,
        first: &Ap,
        aps: &[&Ap],
        dumps: &[Cow<'_, [Station]>],
        drv: &mut impl Driver,
    ) -> Row {
        let (p, cfg) = (cx.p, &cx.cfg);
        let mut radio = self
            .radios
            .iter()
            .position(|r| r.phy == cx.phy)
            .map_or_else(
                || RadioState {
                    phy: cx.phy.to_owned(),
                    ..RadioState::default()
                },
                |i| self.radios.swap_remove(i),
            );
        let mut row = Row {
            phy: cx.phy.to_owned(),
            radio: p.radio_of.get(cx.phy).cloned().unwrap_or(Value::Null),
            band: band_of(first.freq),
            channel: first.channel.clone(),
            on: cx.on,
            weights: true,
            pacing: false,
            rates: [cfg.full, cfg.pace, cfg.weak],
            goals: [cfg.goal_slow, cfg.goal_weak, cfg.goal_lost],
            devices: Vec::new(),
            width: None,
            channels: Vec::new(),
            busy: None,
            noise: Value::Null,
            auto: None,
            competing: None,
            other: None,
        };
        if let Some((width, channels)) = channel_block(first, p, drv) {
            row.width = Some(width);
            row.channels = channels;
        }
        let sent = channel_air(&mut radio, &mut row, first, p, drv);

        // each device's second, measured and judged; with the auto shares
        // what one may have depends on the others, so nothing is set until
        // every device has been looked at
        let mut entries = Vec::new();
        for (ai, (ap, stations)) in aps.iter().zip(dumps).enumerate() {
            for (si, s) in stations.iter().enumerate() {
                let e = self.measure(cx, ap, s, (ai, si), drv);
                if e.paced.is_some() {
                    row.pacing = true;
                }
                entries.push(e);
            }
        }
        row.auto = cfg.auto;
        if cx.auto && row.pacing {
            row.competing = Some(self.share(&entries, cfg));
        } else {
            // otherwise nothing of the auto shares is kept
            for e in &entries {
                if let Some(pol) = self.stations.get_mut(e.sta).and_then(|s| s.policy.as_mut()) {
                    pol.aim = 0;
                    pol.trim = 1.0;
                }
            }
        }
        for e in &entries {
            let (Some(ap), Some(s)) = (
                aps.get(e.ap),
                dumps.get(e.ap).and_then(|d| d.get(e.station)),
            ) else {
                continue;
            };
            if let Some((device, weights)) = self.apply(cx, ap, s, e, drv) {
                row.weights &= weights;
                row.devices.push(device);
            }
        }
        remember(&mut radio, &mut row, sent, p.now);
        self.radios.push(radio);
        row
    }

    /// The auto shares of the devices measured; how many that aren't paced
    /// wanted the air.
    fn share(&mut self, entries: &[Entry], cfg: &Settings) -> i64 {
        let mut autos: Vec<(usize, AutoEntry)> = entries
            .iter()
            .filter_map(|e| {
                let st = self.stations.get(e.sta)?.policy?;
                Some((
                    e.sta,
                    AutoEntry {
                        st,
                        air: e.air,
                        air_tx: e.air_tx,
                        backlog: e.backlog,
                        held: e.held,
                    },
                ))
            })
            .collect();
        let mut list: Vec<AutoEntry> = autos.iter().map(|(_, a)| *a).collect();
        let competing = auto_pace(&mut list, cfg);
        for ((sta, _), a) in autos.iter_mut().zip(list) {
            if let Some(s) = self.stations.get_mut(*sta) {
                s.policy = Some(a.st);
            }
        }
        competing
    }

    /// A device's second: its figures from its counters and the driver's
    /// files, and the policy's judgement.
    fn measure(
        &mut self,
        cx: &Radio<'_>,
        ap: &Ap,
        s: &Station,
        (ai, si): (usize, usize),
        drv: &mut impl Driver,
    ) -> Entry {
        let p = cx.p;
        let file = |name: &str| station_path(cx.phy, &ap.dev, &s.mac_text, name);
        let att = s
            .given
            .attempts
            .unwrap_or_else(|| model::attempts(drv.read(&file("tx_attempts")).as_deref()));
        let dozed = s
            .given
            .dozed
            .unwrap_or_else(|| model::dozed(drv.read(&file("ps")).as_deref()));
        let paced = match s.given.pace {
            Some(x) => x,
            None if p.dry => None,
            None => model::pace(drv.read(&file("tx_pace")).as_deref()),
        };
        let sta = self.sta_index(&ap.dev, cx.phy, &s.mac_text);
        // (a device new or back again is judged by its rate alone)
        let mut m = Measured::default();
        m.fig.rate = s.rate;
        if let Some(st) = self.stations.get_mut(sta) {
            st.seen = true;
            let reading = Prev {
                t: p.now,
                c: s.counters(),
                att,
                dozed,
                paced,
            };
            match st.prev.filter(|q| !restarted(q, &reading)) {
                Some(q) => m = measured(&q, &reading, s.rate),
                None => st.policy = None,
            }
            st.prev = Some(reading);
            st.policy = Some(decide(st.policy.as_ref(), &m.fig, &cx.cfg));
        }
        // traffic waiting for it is only asked for where the auto shares
        // need it
        let backlog = cx.auto
            && match s.given.backlog {
                Some(b) => b,
                None if p.dry => false,
                None => model::backlog(drv.read(&file("aqm")).as_deref()),
            };
        Entry {
            ap: ai,
            station: si,
            sta,
            paced,
            held: m.held,
            backlog,
            air: m.air_tx.plus(m.air_rx),
            air_tx: m.air_tx,
            air_rx: m.air_rx,
            tx_mbit: m.tx_mbit,
            rx_mbit: m.rx_mbit,
            asleep: m.asleep,
        }
    }

    /// What the policy wants of a device set (unless dry), and the device
    /// as the page reads it, with whether its driver shares the air by
    /// weight.
    fn apply(
        &mut self,
        cx: &Radio<'_>,
        ap: &Ap,
        s: &Station,
        e: &Entry,
        drv: &mut impl Driver,
    ) -> Option<(Device, bool)> {
        let (p, on, phy) = (cx.p, cx.on, cx.phy);
        let st = self.stations.get_mut(e.sta)?;
        let pol = st.policy?;
        // a driver without airtime weights: the policy can only watch
        let can = !s.weight.is_null();
        let want_weight = Num::Int(if on && can { pol.weight } else { WEIGHT_FULL });
        let want_aql = if on && can { pol.aql } else { None };
        let mut want_tries = if on && can {
            Num::Int(pol.tries)
        } else {
            Num::ZERO
        };
        let mut want_pace = match e.paced {
            None => st.applied_pace,
            Some(_) if on => Num::Int(pol.pace),
            Some(_) => Num::ZERO,
        };
        if p.dry {
            st.applied_aql = [want_aql; 2];
        } else {
            // off, only what this service set is put back
            if can && !s.weight.same(want_weight) && (on || !st.applied_weight.is_null()) {
                drv.set_weight(&ap.dev, &s.mac_text, want_weight);
            }
            // where the kernel has no such setting: nothing set, and the
            // page isn't told otherwise
            set_aql(
                drv,
                phy,
                &ap.dev,
                &s.mac_text,
                &mut st.applied_aql,
                want_aql,
            );
            if !want_tries.same(st.applied_tries)
                && !set_number(
                    drv,
                    &station_path(phy, &ap.dev, &s.mac_text, "tx_tries"),
                    want_tries,
                )
            {
                want_tries = st.applied_tries;
            }
            // against what the driver has, not what was last written (a
            // device that joined again has none)
            if let Some(paced) = e.paced
                && !want_pace.same(paced.share)
                && (on || st.applied_pace.truthy())
                && !set_number(
                    drv,
                    &station_path(phy, &ap.dev, &s.mac_text, "tx_pace"),
                    want_pace,
                )
            {
                want_pace = st.applied_pace;
            }
        }
        st.applied_weight = if on && can { want_weight } else { Num::Null };
        st.applied_tries = want_tries;
        st.applied_pace = want_pace;
        let pacing = want_pace.gt(Num::ZERO);
        let device = Device {
            mac: s.mac.clone(),
            name: p.known.get(&s.mac_text).cloned().unwrap_or(Value::Null),
            dev: ap.dev.clone(),
            ssid: ap.ssid.clone(),
            signal: s.signal.clone(),
            // the rate its link is judged by (the one right now is tx_phy's)
            rate: if pol.rate.truthy() { pol.rate } else { s.rate },
            rx_rate: s.rx_rate.clone(),
            delivery: pol.delivery,
            useful: pol.useful,
            class: pol.class,
            reason: pol.reason,
            // the weight the kernel has for it now (a change shows a
            // second later)
            weight: if p.dry {
                want_weight
            } else {
                s.weight.or(Num::Int(WEIGHT_FULL))
            },
            narrowed: st.applied_aql.iter().any(Option::is_some),
            tries: want_tries,
            paced: pol.paced,
            pace: want_pace,
            held: e.held,
            aim: if pacing { pol.aim } else { 0 },
            trim: if pacing { pol.trim } else { 1.0 },
            air_tx: e.air_tx,
            air_rx: e.air_rx,
            tx_mbit: e.tx_mbit,
            rx_mbit: e.rx_mbit,
            asleep: e.asleep,
            tx_phy: phy_of(s.tx_bitrate.as_ref()),
            rx_phy: phy_of(s.rx_bitrate.as_ref()),
            chains: s.chains.clone(),
            connected: s.connected.clone(),
        };
        Some((device, can))
    }

    /// Writes the state (`{ t, radios }`).
    pub fn write_state(&self, j: &mut Json, t: Num, rows: &[Row]) {
        let none = VecDeque::new();
        j.obj();
        j.key("t").num(t);
        j.key("radios").arr();
        for row in rows {
            let history = self
                .radios
                .iter()
                .find(|r| r.phy == row.phy)
                .map_or(&none, |r| &r.history);
            j.item();
            row.write(j, history);
        }
        j.end_arr();
        self.write_deferred(j, rows);
        j.end_obj();
    }

    fn write_deferred(&self, j: &mut Json, rows: &[Row]) {
        // Keep deferred restorations across a daemon restart without
        // publishing stale measurements to the page.
        let mut deferred = self
            .stations
            .iter()
            .filter(|s| {
                !rows.iter().any(|r| r.phy == s.phy)
                    && (s.applied_aql.iter().any(Option::is_some)
                        || s.applied_pace.truthy()
                        || s.applied_tries.truthy()
                        || !s.applied_weight.is_null())
            })
            .peekable();
        if deferred.peek().is_some() {
            j.key("deferred").arr();
            for s in deferred {
                j.item();
                j.value(&json!({"phy": s.phy, "devices": [{
                    "dev": s.dev, "mac": s.mac, "weight": s.applied_weight.to_value(),
                    "tries": s.applied_tries.to_value(), "pace": s.applied_pace.to_value(),
                    "narrowed": s.applied_aql.iter().any(Option::is_some),
                    "aql_pending": s.applied_aql.map(|limit| limit.is_some())
                }]}));
            }
            j.end_arr();
        }
    }

    /// Give back the settings the driver accepted, retaining failed
    /// debugfs restorations for another pass or a subsequent startup.
    pub fn release_all(&mut self, drv: &mut impl Driver) {
        self.stations.retain_mut(|st| {
            if !st.applied_weight.is_null() && !st.applied_weight.same(Num::Int(WEIGHT_FULL)) {
                drv.set_weight(&st.dev, &st.mac, Num::Int(WEIGHT_FULL));
            }
            st.applied_weight = Num::Null;
            set_aql(drv, &st.phy, &st.dev, &st.mac, &mut st.applied_aql, None);
            for (set, file) in [
                (&mut st.applied_tries, "tx_tries"),
                (&mut st.applied_pace, "tx_pace"),
            ] {
                if set.truthy()
                    && set_number(
                        drv,
                        &station_path(&st.phy, &st.dev, &st.mac, file),
                        Num::ZERO,
                    )
                {
                    *set = Num::ZERO;
                }
            }
            let owed = st.applied_aql.iter().any(Option::is_some)
                || st.applied_tries.truthy()
                || st.applied_pace.truthy();
            // a device that left took its files with it: the kernel forgot
            // what was set, and no later write could reach it
            owed && drv
                .read(&station_path(&st.phy, &st.dev, &st.mac, "aql"))
                .is_some()
        });
    }

    /// What an earlier run left set, if it ended without putting it back
    /// (killed, or a crash): its last state says which devices it had
    /// changed, and they're taken over, so the first pass corrects or
    /// releases them like any other.
    pub fn adopt(&mut self, text: Option<&str>) {
        let Some(old) = text.and_then(|t| serde_json::from_str::<Value>(t).ok()) else {
            return;
        };
        let radios = ["radios", "deferred"]
            .into_iter()
            .filter_map(|key| old.get(key).and_then(Value::as_array))
            .flatten();
        for r in radios {
            let devices = r.get("devices").and_then(Value::as_array);
            for d in devices.into_iter().flatten() {
                let field = |k: &str| d.get(k).cloned().unwrap_or(Value::Null);
                let (dev, mac) = (field("dev"), field("mac"));
                if !truthy(&dev) || !truthy(&mac) {
                    continue;
                }
                let weight = Num::field(d, "weight");
                let narrowed = truthy(&field("narrowed"));
                if weight.same(Num::Int(WEIGHT_FULL))
                    && !narrowed
                    && !truthy(&field("tries"))
                    && !truthy(&field("pace"))
                {
                    continue;
                }
                let (dev, mac) = (uc_text(&dev), uc_text(&mac));
                let phy = uc_text(&r.get("phy").cloned().unwrap_or(Value::Null));
                let i = self.sta_index(&dev, &phy, &mac);
                if let Some(st) = self.stations.get_mut(i) {
                    st.phy = phy;
                    st.policy = None;
                    st.prev = None;
                    st.applied_weight = weight;
                    st.applied_aql = std::array::from_fn(|queue| {
                        d.get("aql_pending")
                            .and_then(|q| q.get(queue))
                            .and_then(Value::as_bool)
                            .unwrap_or(narrowed)
                            .then_some([0, 0])
                    });
                    st.applied_tries = Num::field(d, "tries").or(Num::ZERO);
                    st.applied_pace = Num::field(d, "pace").or(Num::ZERO);
                }
            }
        }
    }
}

/// What every device of a radio's pass shares.
#[derive(Debug, Clone, Copy)]
struct Radio<'a> {
    phy: &'a str,
    /// The policy is on for its band.
    on: bool,
    /// ... with the auto shares.
    auto: bool,
    cfg: Settings,
    p: &'a PassInput<'a>,
}

/// Every channel the radio takes up, and its width (asked while the page
/// is looked at).
fn channel_block(first: &Ap, p: &PassInput<'_>, drv: &mut impl Driver) -> Option<(i64, Vec<Num>)> {
    if !p.watched {
        return None;
    }
    let info = match &first.iface {
        Some(given) => given.clone(),
        None if p.dry => None,
        None => drv.interface(&first.dev),
    };
    info.filter(|_| first.freq.truthy())
        .map(|i| block_of(&i.channel_width, i.center_freq1, first.freq))
}

/// How busy the channel was since the last pass (into `row`), and how much
/// of that was the radio itself sending (returned): the same second the
/// devices' figures are of, read while the page is looked at.
fn channel_air(
    radio: &mut RadioState,
    row: &mut Row,
    first: &Ap,
    p: &PassInput<'_>,
    drv: &mut impl Driver,
) -> Option<Num> {
    let air = if p.watched {
        match &first.survey {
            Some(given) => given.clone(),
            None if p.dry => None,
            None => drv.survey(&first.dev, first.freq),
        }
    } else {
        None
    };
    let (mut busy, mut sent) = (None, None);
    if let (Some(a), Some(then)) = (&air, &radio.air)
        && a.time.gt(then.air.time)
        && p.now.minus(then.t).lt(Num::Int(3))
    {
        let span = Num::Dbl(1.0).times(a.time.minus(then.air.time));
        let b = Num::Dbl(1.0).min(Num::Dbl(0.0).max(a.busy.minus(then.air.busy).over(span)));
        busy = Some(b);
        if !a.tx.is_null() && !then.air.tx.is_null() {
            sent = Some(b.min(Num::Dbl(0.0).max(a.tx.minus(then.air.tx).over(span))));
        }
    }
    row.noise = air.as_ref().map_or(Value::Null, |a| a.noise.clone());
    radio.air = air.map(|air| LastAir { air, t: p.now });
    row.busy = busy;
    sent
}

/// A minute of history: each second's air by class, and what other
/// networks and noise took of it (where the channel was read).
fn remember(radio: &mut RadioState, row: &mut Row, sent: Option<Num>, now: Num) {
    let mut by_class = [Num::ZERO; 4];
    let (mut heard, mut ours) = (Num::ZERO, Num::ZERO);
    for d in &row.devices {
        let i = match d.class {
            Class::Full => 0,
            Class::Slow => 1,
            Class::Weak => 2,
            Class::Lost => 3,
        };
        if let Some(slot) = by_class.get_mut(i) {
            *slot = slot.plus(d.air_tx.plus(d.air_rx));
        }
        heard = heard.plus(d.air_rx);
        ours = ours.plus(d.air_tx.plus(d.air_rx));
    }
    // the busy time that was neither the radio sending nor its devices;
    // where the radio doesn't say how long it sent, its devices' figures
    row.other = row.busy.map(|b| {
        let mine = sent.map_or(ours, |s| s.plus(heard));
        Num::Dbl(0.0).max(b.minus(mine)).f()
    });
    // (a second already there, from a pass that came early, is replaced)
    let sec = Sec::new(now.trunc(), by_class, row.other);
    match radio.history.back_mut() {
        Some(newest) if newest.t.same(sec.t) => *newest = sec,
        _ => radio.history.push_back(sec),
    }
    while radio.history.len() > HISTORY {
        drop(radio.history.pop_front());
    }
}

/// A device that joined again (its counters started over), or one read
/// again within the same moment: to start afresh.
fn restarted(then: &Prev, now: &Prev) -> bool {
    let secs = now.t.minus(then.t);
    secs.le(Num::ZERO) || now.c.tx_packets.lt(then.c.tx_packets) || now.c.air_tx.lt(then.c.air_tx)
}

/// A device's second between two readings (0 for what wasn't measured).
#[derive(Debug, Clone, Copy)]
struct Measured {
    fig: Figures,
    held: Num,
    air_tx: Num,
    air_rx: Num,
    tx_mbit: Num,
    rx_mbit: Num,
    asleep: Num,
}

impl Default for Measured {
    fn default() -> Self {
        Self {
            fig: Figures::default(),
            held: Num::ZERO,
            air_tx: Num::ZERO,
            air_rx: Num::ZERO,
            tx_mbit: Num::ZERO,
            rx_mbit: Num::ZERO,
            asleep: Num::ZERO,
        }
    }
}

/// What happened between readings `then` and `now` of a device sent to
/// at `rate`.
fn measured(then: &Prev, now: &Prev, rate: Num) -> Measured {
    let secs = now.t.minus(then.t);
    if secs.f() <= 0.0 {
        return Measured::default();
    }
    let ms = secs.times(Num::Dbl(1000.0));
    let us = secs.times(Num::Dbl(1e6));
    let mut m = Measured::default();
    if !now.dozed.is_null() && !then.dozed.is_null() && now.dozed.ge(then.dozed) {
        m.asleep = Num::Dbl(1.0).min(now.dozed.minus(then.dozed).over(ms));
    }
    if let (Some(a), Some(b)) = (now.paced, then.paced)
        && a.held.ge(b.held)
    {
        m.held = Num::Dbl(1.0).min(a.held.minus(b.held).over(us));
    }
    m.fig.rate = rate;
    if let Some(d) = now.att.and_then(|a| attempts_delta(then.att.as_ref(), &a)) {
        m.fig.sends = d.sends.f();
        m.fig.delivered = d.delivered.f();
        m.fig.failed = d.failed.f();
    } else {
        // without the driver's counters: packets and retries
        let (c, q) = (&now.c, &then.c);
        let pk = c.tx_packets.minus(q.tx_packets);
        let re = Num::ZERO.max(c.tx_retries.minus(q.tx_retries));
        let fl = Num::ZERO.max(c.tx_failed.minus(q.tx_failed));
        m.fig.sends = pk.plus(re).f();
        m.fig.delivered = Num::ZERO.max(pk.minus(fl)).f();
        m.fig.failed = fl.f();
    }
    let part = |a: Num, b: Num| Num::Dbl(1.0).min(Num::ZERO.max(a.minus(b)).over(us));
    let mbit = |a: Num, b: Num| Num::ZERO.max(a.minus(b)).times(Num::Int(8)).over(us);
    m.air_tx = part(now.c.air_tx, then.c.air_tx);
    m.air_rx = part(now.c.air_rx, then.c.air_rx);
    m.tx_mbit = mbit(now.c.tx_bytes, then.c.tx_bytes);
    m.rx_mbit = mbit(now.c.rx_bytes, then.c.rx_bytes);
    m.fig.asleep = m.asleep.f();
    m
}

/// The bands the policy is on for: `airtime_<band>` "1".
pub fn bands_on(wifi: Option<&Map<String, Value>>) -> [bool; 3] {
    Band::ALL.map(|b| {
        wifi.and_then(|w| w.get(&format!("airtime_{}", b.name())))
            .and_then(Value::as_str)
            == Some("1")
    })
}

// ---- the daemon -----------------------------------------------------------

/// A file's identity and size and time, to tell a change.
type Stamp = Option<(u64, u64, i64, i64)>;

fn stamp(root: &Root, path: &str) -> Stamp {
    let m = std::fs::metadata(root.path(path)).ok()?;
    Some((m.ino(), m.size(), m.mtime(), m.mtime_nsec()))
}

/// `milkflint.wifi`, read again when its file or its saved changes do
/// (`uci` writes a new file on commit and appends to the changes).
#[derive(Debug, Default)]
struct WifiConfig {
    stamps: Option<(Stamp, Stamp)>,
    section: Option<Map<String, Value>>,
}

impl WifiConfig {
    fn get(&mut self, root: &Root) -> Option<&Map<String, Value>> {
        let now = (
            stamp(root, "/etc/config/milkflint"),
            stamp(root, "/tmp/.uci/milkflint"),
        );
        if self.stamps != Some(now) {
            self.stamps = Some(now);
            self.section = Uci::new(root.clone())
                .load("milkflint")
                .ok()
                .flatten()
                .and_then(|p| p.section("wifi").map(|s| s.to_ucode(None)))
                .and_then(|v| match v {
                    Value::Object(m) => Some(m),
                    _ => None,
                });
        }
        self.section.as_ref()
    }
}

/// Seconds, with a fraction.
fn now_s(clock: &impl Clock) -> Num {
    let us = clock.unix_micros();
    let secs = i64::try_from(us / 1_000_000).unwrap_or(i64::MAX);
    let frac = i64::try_from(us % 1_000_000).unwrap_or(0);
    Num::Dbl(model::int_to_f64(secs) + model::int_to_f64(frac) / 1e6)
}

fn secs(clock: &impl Clock) -> i64 {
    i64::try_from(clock.unix_secs()).unwrap_or(i64::MAX)
}

/// To just after the next whole second by the clock: the passes are a
/// second apart by the clock, each in a second of its own.
fn to_next_second(clock: &impl Clock) -> Duration {
    let ms = (clock.unix_micros() % 1_000_000) / 1000;
    Duration::from_millis(1020_u64.saturating_sub(ms))
}

/// MAC -> name: dnsmasq's leases, then the reservations. A device with a
/// fixed address on several networks has a host section on each: its first
/// with a name names it, as All devices does.
fn names(root: &Root) -> Map<String, Value> {
    let mut out = Map::new();
    for line in root.read_or_empty(LEASES).split('\n') {
        let f: Vec<&str> = line.split(' ').collect();
        if let (Some(mac), Some(name)) = (f.get(1), f.get(3))
            && *name != "*"
        {
            drop(out.insert(mac.to_ascii_lowercase(), Value::String((*name).to_owned())));
        }
    }
    let mut given: Vec<String> = Vec::new();
    if let Ok(Some(dhcp)) = Uci::new(root.clone()).load("dhcp") {
        for (_, h) in dhcp.of_type("host") {
            let name = match h.get("name") {
                Some(v @ UciValue::Single(s)) if !s.is_empty() => v.to_ucode(),
                Some(v @ UciValue::List(_)) => v.to_ucode(),
                _ => continue,
            };
            let macs: Vec<&str> = match h.get("mac") {
                Some(UciValue::List(l)) => l.iter().map(String::as_str).collect(),
                Some(UciValue::Single(s)) => s.split(' ').collect(),
                None => vec![""],
            };
            for mac in macs {
                let mac = mac.to_ascii_lowercase();
                if given.contains(&mac) {
                    continue;
                }
                drop(out.insert(mac.clone(), name.clone()));
                given.push(mac);
            }
        }
    }
    out
}

/// An interface's phy.
fn phy_of_dev(root: &Root, dev: &str) -> String {
    root.read_or_empty(format!("/sys/class/net/{dev}/phy80211/name"))
        .trim()
        .to_owned()
}

/// phy -> its wifi-device section ("radio1"), from netifd.
async fn radio_names(bus: &Bus, root: &Root) -> Map<String, Value> {
    let mut out = Map::new();
    let status: Value = bus
        .call_with_timeout("network.wireless", "status", &(), UBUS_TIMEOUT)
        .await
        .unwrap_or(Value::Null);
    for (name, r) in status.as_object().into_iter().flatten() {
        let ifaces = r.get("interfaces").and_then(Value::as_array);
        for i in ifaces.into_iter().flatten() {
            let ifname = i.get("ifname").cloned().unwrap_or(Value::Null);
            if !truthy(&ifname) {
                continue;
            }
            let phy = phy_of_dev(root, &uc_text(&ifname));
            if !phy.is_empty() {
                drop(out.insert(phy, Value::String(name.clone())));
            }
        }
    }
    out
}

/// The access points hostapd runs; `None` without ubus.
async fn access_points(bus: &Bus, root: &Root) -> Option<Vec<Ap>> {
    let objects = match bus.list(Some("hostapd.*")).await {
        Ok(o) => o,
        Err(Status::NotFound) => Vec::new(),
        Err(_) => return None,
    };
    let mut out = Vec::new();
    for o in objects {
        let Some(dev) = model::ap_dev(&o.path) else {
            continue;
        };
        let phy = phy_of_dev(root, dev);
        if phy.is_empty() {
            continue;
        }
        let st: Value = bus
            .call_with_timeout(&o.path, "get_status", &(), UBUS_TIMEOUT)
            .await
            .unwrap_or_else(|_| json!({}));
        let field = |k: &str| st.get(k).cloned().unwrap_or(Value::Null);
        out.push(Ap {
            dev: dev.to_owned(),
            phy,
            freq: Num::field(&st, "freq").or(Num::ZERO),
            channel: field("channel"),
            ssid: field("ssid"),
            ..Ap::default()
        });
    }
    Some(out)
}

fn save(root: &Root, text: &str) {
    drop(std::fs::create_dir_all(root.path(STATE_DIR)));
    if let Err(e) = root.write_atomic(STATE, text.as_bytes(), 0o644) {
        debug!("{STATE}: {e}");
    }
}

fn save_idle(root: &Root, t: i64, airtime: &Airtime) {
    let mut j = Json::new(false);
    j.obj();
    j.key("t").int(t);
    j.key("idle").bool(true);
    j.key("radios").arr();
    j.end_arr();
    airtime.write_deferred(&mut j, &[]);
    j.end_obj();
    j.raw("\n");
    save(root, j.as_str());
}

/// The service between seconds.
#[derive(Debug)]
pub struct Daemon {
    airtime: Airtime,
    release_attempts: u8,
    known: Map<String, Value>,
    radio_of: Map<String, Value>,
    cached: i64,
    wifi: WifiConfig,
    json: Json,
}

impl Default for Daemon {
    fn default() -> Self {
        Self {
            airtime: Airtime::default(),
            release_attempts: 0,
            known: Map::new(),
            radio_of: Map::new(),
            cached: 0,
            wifi: WifiConfig::default(),
            json: Json::new(false),
        }
    }
}

impl Daemon {
    /// Takes over what an earlier run left set (its state file).
    pub fn adopt(&mut self, root: &Root) {
        self.airtime
            .adopt(root.read(STATE).ok().flatten().as_deref());
    }

    /// One tick: a pass where some band is on, nothing (once idle) where
    /// none is. Returns how long until the next.
    pub async fn tick(
        &mut self,
        root: &Root,
        clock: &impl Clock,
        bus: &Bus,
        drv: &mut impl Driver,
    ) -> Duration {
        let wifi = self.wifi.get(root);
        let on = bands_on(wifi);
        let watched = std::fs::metadata(root.path(WATCH))
            .ok()
            .map_or(0, |m| m.mtime())
            > secs(clock).saturating_sub(WATCH_FOR);
        if !on.contains(&true) {
            // off on every band: nothing to set, and no measuring either,
            // even with the page open
            // Retry transient write failures without polling stations.
            // A departed station's files may never come back.
            const MAX_ATTEMPTS: u8 = 3;
            if self.release_attempts < MAX_ATTEMPTS {
                self.airtime.release_all(drv);
                self.airtime.radios.clear();
                save_idle(root, secs(clock), &self.airtime);
                self.release_attempts = if self.airtime.stations.is_empty() {
                    MAX_ATTEMPTS
                } else {
                    self.release_attempts.saturating_add(1)
                };
            }
            return IDLE_EVERY;
        }
        self.release_attempts = 0;
        if bus.connected(Duration::from_secs(1)).await.is_ok() {
            if secs(clock).saturating_sub(self.cached) >= NAMES_EVERY {
                self.known = names(root);
                self.radio_of = radio_names(bus, root).await;
                self.cached = secs(clock);
            }
            if let Some(aps) = access_points(bus, root).await {
                let now = now_s(clock);
                let p = PassInput {
                    aps: &aps,
                    radio_of: &self.radio_of,
                    on,
                    known: &self.known,
                    now,
                    dry: false,
                    watched,
                    wifi,
                };
                let rows = self.airtime.pass(&p, drv);
                self.json.clear();
                self.airtime.write_state(&mut self.json, now.trunc(), &rows);
                self.json.raw("\n");
                save(root, self.json.as_str());
            }
        }
        to_next_second(clock)
    }

    /// Stopping: every device back on the kernel's defaults.
    pub fn stop(&mut self, root: &Root, clock: &impl Clock, drv: &mut impl Driver) {
        self.airtime.release_all(drv);
        save_idle(root, secs(clock), &self.airtime);
    }
}

/// Runs the service until `stop`, then gives every device back the
/// kernel's defaults.
pub async fn run(
    root: &Root,
    clock: &impl Clock,
    bus: &Bus,
    drv: &mut impl Driver,
    stop: impl Future<Output = ()>,
) {
    let mut d = Daemon::default();
    d.adopt(root);
    let mut stop = pin!(stop);
    let mut wait = Duration::from_millis(100);
    loop {
        tokio::select! {
            () = &mut stop => break,
            () = tokio::time::sleep(wait) => {}
        }
        wait = d.tick(root, clock, bus, drv).await;
    }
    d.stop(root, clock, drv);
}

// ---- airtime once: a test's passes ----------------------------------------

/// A test's input: `{ bands, radio_of, names, settings, steps: [{ t, aps,
/// (bands, settings, watched, files) }] }`.
struct Fixture {
    input: Value,
}

impl Fixture {
    fn read(path: &str) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        let input = serde_json::from_str(&text).map_err(|e| format!("{path}: {e}"))?;
        Ok(Self { input })
    }

    fn map(&self, key: &str) -> Map<String, Value> {
        self.input
            .get(key)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    }

    fn steps(&self) -> &[Value] {
        self.input
            .get("steps")
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice)
    }
}

fn bands_of(v: Option<&Value>) -> [bool; 3] {
    Band::ALL.map(|b| v.and_then(|v| v.get(b.name())).is_some_and(truthy))
}

fn aps_of(step: &Value) -> Vec<Ap> {
    step.get("aps")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |l| l.iter().map(Ap::from_json).collect())
}

/// `airtime once FILE`: the passes in FILE, nothing set on the router (and
/// nothing read of it that FILE gives), the last state as `%.J` writes it.
///
/// # Errors
/// FILE can't be read, or isn't JSON.
pub fn once(path: &str, drv: &mut impl Driver) -> Result<String, String> {
    let f = Fixture::read(path)?;
    let (radio_of, known) = (f.map("radio_of"), f.map("names"));
    let settings = f.input.get("settings").and_then(Value::as_object);
    let on = bands_of(f.input.get("bands"));
    let mut a = Airtime::default();
    let mut last = None;
    for step in f.steps() {
        let aps = aps_of(step);
        let now = Num::field(step, "t");
        let p = PassInput {
            aps: &aps,
            radio_of: &radio_of,
            on,
            known: &known,
            now,
            dry: true,
            watched: true,
            wifi: settings,
        };
        last = Some((now, a.pass(&p, drv)));
    }
    let mut j = Json::new(true);
    match last {
        Some((now, rows)) => a.write_state(&mut j, now.trunc(), &rows),
        None => j.null(),
    }
    j.raw("\n");
    Ok(j.as_str().to_owned())
}

/// A [`Driver`] for a test that applies: files read under a root, every
/// write and weight logged (not made), nothing asked of nl80211.
#[derive(Debug)]
pub struct Logged {
    root: Root,
    log: Vec<Value>,
}

impl Logged {
    /// Files under `root`.
    pub const fn new(root: Root) -> Self {
        Self {
            root,
            log: Vec::new(),
        }
    }
}

impl Driver for Logged {
    fn stations(&mut self, _dev: &str) -> Option<Vec<Station>> {
        Some(Vec::new())
    }

    fn survey(&mut self, _dev: &str, _freq: Num) -> Option<Air> {
        None
    }

    fn interface(&mut self, _dev: &str) -> Option<Iface> {
        None
    }

    fn set_weight(&mut self, dev: &str, mac: &str, weight: Num) {
        self.log
            .push(json!(["weight", dev, mac, weight.to_value()]));
    }

    fn read(&mut self, path: &str) -> Option<String> {
        self.root.read(path).ok().flatten()
    }

    fn write(&mut self, path: &str, text: &str) -> bool {
        // (as the ucode harness's stand-in for `open(path, 'w')`)
        let ok = self.root.path(path).is_file();
        if ok {
            self.log.push(json!([path, text]));
        }
        ok
    }
}

/// The passes in FILE applied as the service applies them, every write
/// logged.
///
/// The devices' driver files are under `root` (`step.files`, written
/// first). Printed: the last state, every write and weight in order, and
/// how many of those came before the final release
/// (`rust/dev/airtime-compare` runs the ucode service's own pass the same
/// way).
///
/// # Errors
/// FILE can't be read, or isn't JSON.
pub fn trace(root: &Root, path: &str) -> Result<String, String> {
    let f = Fixture::read(path)?;
    let (radio_of, known) = (f.map("radio_of"), f.map("names"));
    let mut drv = Logged::new(root.clone());
    let mut a = Airtime::default();
    let mut last = None;
    for step in f.steps() {
        for (file, text) in step
            .get("files")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            let at = root.path(file);
            if let Some(dir) = at.parent() {
                drop(std::fs::create_dir_all(dir));
            }
            drop(std::fs::write(at, uc_text(text)));
        }
        let pick = |k: &str| {
            step.get(k)
                .filter(|v| !v.is_null())
                .or_else(|| f.input.get(k))
        };
        let aps = aps_of(step);
        let now = Num::field(step, "t");
        let p = PassInput {
            aps: &aps,
            radio_of: &radio_of,
            on: bands_of(pick("bands")),
            known: &known,
            now,
            dry: false,
            watched: step
                .get("watched")
                .filter(|v| !v.is_null())
                .is_none_or(truthy),
            wifi: pick("settings").and_then(Value::as_object),
        };
        last = Some((now, a.pass(&p, &mut drv)));
    }
    let before = drv.log.len();
    a.release_all(&mut drv);
    let mut j = Json::new(true);
    j.obj();
    let state = j.key("state");
    match last {
        Some((now, rows)) => a.write_state(state, now.trunc(), &rows),
        None => state.null(),
    }
    j.key("writes")
        .value(&Value::Array(std::mem::take(&mut drv.log)));
    j.key("released")
        .int(i64::try_from(before).unwrap_or(i64::MAX));
    j.end_obj();
    j.raw("\n");
    Ok(j.as_str().to_owned())
}

/// `milkflintd dev-airtime-nl80211 DEV [MAC WEIGHT]`: what the service
/// reads of an interface through nl80211.
///
/// Its devices as `station_dump()` had them (their links as the state shows
/// them), the radio's survey, the interface's channel, and, given a device
/// and a weight, what setting that weight answers: for checking against
/// ucode's `nl80211` module on a router (`rust/dev/airtime-compare
/// nl80211`).
pub fn nl80211_report(root: &Root, dev: &str, set: Option<(&str, i64)>) -> String {
    let mut sys = System::new(root.clone());
    let mut j = Json::new(true);
    j.obj();
    j.key("stations").arr();
    for s in sys.stations(dev).unwrap_or_default() {
        j.item();
        j.obj();
        j.key("mac").value(&s.mac);
        j.key("signal").value(&s.signal);
        j.key("rate").num(s.rate);
        j.key("rx_rate").value(&s.rx_rate);
        for (k, n) in [
            ("tx_packets", s.tx_packets),
            ("tx_retries", s.tx_retries),
            ("tx_failed", s.tx_failed),
            ("tx_bytes", s.tx_bytes),
            ("rx_bytes", s.rx_bytes),
            ("air_tx", s.air_tx),
            ("air_rx", s.air_rx),
            ("weight", s.weight),
        ] {
            j.key(k).num(n);
        }
        j.key("chains").value(&s.chains);
        j.key("connected").value(&s.connected);
        let mut phy = |k: &str, r: Option<&Rate>| match phy_of(r) {
            Some(p) => {
                let j = j.key(k);
                j.obj();
                j.key("rate").num(p.rate);
                j.key("mhz").int(p.mhz);
                if let Some((kind, mcs, nss)) = &p.kind {
                    j.key(kind).bool(true);
                    j.key("mcs").value(mcs);
                    j.key("nss").value(nss);
                }
                j.end_obj();
            }
            None => j.key(k).null(),
        };
        phy("tx_phy", s.tx_bitrate.as_ref());
        phy("rx_phy", s.rx_bitrate.as_ref());
        j.end_obj();
    }
    j.end_arr();
    let index = sys.ifindex(dev);
    j.key("survey").arr();
    for v in index
        .and_then(|i| sys.nl.survey(i).ok())
        .unwrap_or_default()
    {
        j.item();
        j.obj();
        let n = |x: Option<u64>| {
            x.map_or(Num::Null, |x| {
                Num::Int(i64::try_from(x).unwrap_or(i64::MAX))
            })
        };
        j.key("frequency").num(n(v.frequency.map(u64::from)));
        j.key("time").num(n(v.time));
        j.key("busy").num(n(v.busy));
        j.key("time_tx").num(n(v.time_tx));
        j.key("noise")
            .num(v.noise.map_or(Num::Null, |x| Num::Int(i64::from(x))));
        j.end_obj();
    }
    j.end_arr();
    match sys.interface(dev) {
        Some(i) => {
            let j = j.key("interface");
            j.obj();
            j.key("channel_width").value(&i.channel_width);
            j.key("center_freq1").num(i.center_freq1);
            j.end_obj();
        }
        None => j.key("interface").null(),
    }
    if let Some((mac, weight)) = set {
        let answer = match (index, nl80211::parse_mac(mac), u16::try_from(weight)) {
            (Some(i), Some(m), Ok(w)) => sys
                .nl
                .set_airtime_weight(i, m, w)
                .map_or_else(|e| e.to_string(), |()| "ok".to_owned()),
            _ => "no such interface, address or weight".to_owned(),
        };
        j.key("set").str(&answer);
    }
    j.end_obj();
    j.raw("\n");
    j.as_str().to_owned()
}

// ---- milkflint.airtime ----------------------------------------------------

#[derive(Debug)]
struct Files<C> {
    root: Root,
    clock: C,
}

fn status<C: Clock>(f: &Files<C>) -> wire::Status {
    // reading it says someone is looking: the service reads how busy each
    // channel is as well
    drop(std::fs::create_dir_all(f.root.path(STATE_DIR)));
    drop(std::fs::write(f.root.path(WATCH), b""));
    let state = f
        .root
        .read(STATE)
        .ok()
        .flatten()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .unwrap_or(Value::Null);
    let now = f.clock.unix_secs();
    // ucode's `type(state?.t) == 'int' && now - state.t <= 5`, its integers
    // wrapping as ucode's do
    let t = match state.get("t") {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_u64().map(|u| i64::from_ne_bytes(u.to_ne_bytes()))),
        _ => None,
    };
    let now_i = i64::try_from(now).unwrap_or(i64::MAX);
    let idle = state.get("idle").is_some_and(truthy);
    let running = t.is_some_and(|t| now_i.wrapping_sub(t) <= FRESH) && !idle;
    let radios = if running {
        state
            .get("radios")
            .filter(|r| !r.is_null())
            .cloned()
            .unwrap_or_else(|| json!([]))
    } else {
        json!([])
    };
    wire::Status {
        running,
        now,
        radios,
    }
}

/// The feature's object, reading under `root`, telling time by `clock`.
pub fn objects<C: Clock + 'static>(root: Root, clock: C) -> Vec<Object> {
    let files = Arc::new(Files { root, clock });
    vec![
        Object::new("milkflint.airtime").method("status", NO_ARGS, move |_: Call, (): ()| {
            std::future::ready(Ok::<_, HandlerError>(status(&files)))
        }),
    ]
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
    use super::*;
    use milkflint_sys::FakeClock;
    use milkflint_ubus::testing::FakeUbusd;
    use proptest::prelude::*;

    const FIXTURE: &str = include_str!("testdata/airtime-fixture.json");

    fn write(root: &Root, path: &str, text: &str) {
        let at = root.path(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
    }

    /// `airtime once` on a fixture (nothing read of the router: an empty
    /// root).
    fn once_of(fixture: &Value) -> (String, Value) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f.json");
        std::fs::write(&path, fixture.to_string()).unwrap();
        let mut drv = Logged::new(Root::at(dir.path().join("root")));
        let text = once(&path.to_string_lossy(), &mut drv).unwrap();
        assert!(drv.log.is_empty(), "a dry pass sets nothing");
        let v = serde_json::from_str(&text).unwrap();
        (text, v)
    }

    fn fixture() -> Value {
        serde_json::from_str(FIXTURE).unwrap()
    }

    fn with_settings(settings: Value) -> Value {
        let mut f = fixture();
        f["settings"] = settings;
        f
    }

    /// The values at a field of every device of the first radio, as
    /// jsonfilter prints them (airtime.sh's checks).
    fn devices(state: &Value, field: &str) -> String {
        state["radios"][0]["devices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d[field].to_string())
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn once_is_the_ucode_services_byte_for_byte() {
        let (text, _) = once_of(&fixture());
        assert_eq!(text, include_str!("testdata/once-fixture.ucode.txt"));
        let (text, _) = once_of(&with_settings(json!({ "airtime_5g_auto": "balanced" })));
        assert_eq!(text, include_str!("testdata/once-auto.ucode.txt"));
    }

    /// The service's own file is `%J`, one line: the same passes written
    /// so are ucode's `%J` of the state its `once` printed.
    #[test]
    fn the_state_file_is_ucodes_compact_json() {
        let f = fixture();
        let mut a = Airtime::default();
        let mut drv = Logged::new(Root::at("/nonexistent"));
        let (radio_of, known) = (
            f["radio_of"].as_object().cloned().unwrap(),
            f["names"].as_object().cloned().unwrap(),
        );
        let mut last = None;
        for step in f["steps"].as_array().unwrap() {
            let aps = aps_of(step);
            let p = PassInput {
                aps: &aps,
                radio_of: &radio_of,
                on: bands_of(f.get("bands")),
                known: &known,
                now: Num::field(step, "t"),
                dry: true,
                watched: true,
                wifi: None,
            };
            last = Some((p.now, a.pass(&p, &mut drv)));
        }
        let (now, rows) = last.unwrap();
        let mut j = Json::new(false);
        a.write_state(&mut j, now.trunc(), &rows);
        let golden: Value =
            serde_json::from_str(include_str!("testdata/once-fixture.ucode.txt")).unwrap();
        assert_eq!(j.as_str(), milkflint_core::ucjson::to_string(&golden));
    }

    /// airtime.sh's checks of the policy on the made-up devices.
    #[test]
    fn the_policy_on_made_up_devices() {
        let (_, s) = once_of(&fixture());
        // full, slow (its rate dips in the last second: its share doesn't
        // follow one second), weak, lost, a good one whose frames only fail
        // while it sleeps, and a slow one below the very slow rate
        assert_eq!(
            devices(&s, "class"),
            r#""full" "slow" "weak" "lost" "full" "slow""#
        );
        assert_eq!(devices(&s, "weight"), "256 192 48 32 256 128");
        assert_eq!(devices(&s, "narrowed"), "false false true true false false");
        assert_eq!(devices(&s, "tries"), "0 0 6 2 0 0");
        // pacing: the weak, the lost and the slowest of the slow, each its
        // class's goal; the weak one held for 0.4 s of the last second
        assert_eq!(s["radios"][0]["pacing"], true);
        assert_eq!(devices(&s, "paced"), "false false true true false true");
        assert_eq!(devices(&s, "pace"), "0 0 120 50 0 170");
        assert_eq!(devices(&s, "held"), "0.0 0.0 0.4 0.0 0.0 0.0");
        assert_eq!(
            s["radios"][0]["rates"],
            json!({ "full": 60, "pace": 30, "weak": 12 })
        );
        assert_eq!(
            s["radios"][0]["goals"],
            json!({ "slow": 17, "weak": 12, "lost": 5 })
        );
        // the channel's second: busy 95%, the radio sending 86% and its
        // devices heard 2%: 7% other networks and noise, in the history too
        let r = &s["radios"][0];
        assert_eq!(
            format!(
                "{:.2} {:.2}",
                r["busy"].as_f64().unwrap(),
                r["other"].as_f64().unwrap()
            ),
            "0.95 0.07"
        );
        let last = r["history"].as_array().unwrap().last().unwrap();
        assert_eq!(format!("{:.2}", last["other"].as_f64().unwrap()), "0.07");
        // 160 MHz around 5250 MHz: channels 36 to 64
        assert_eq!((&r["channel"], &r["width"]), (&json!(36), &json!(160)));
        assert_eq!(r["channels"], json!([36, 40, 44, 48, 52, 56, 60, 64]));
        // a device's link in detail, and the radio's noise
        let d0 = &r["devices"][0];
        assert_eq!(r["noise"], -92);
        assert_eq!(
            d0["tx_phy"],
            json!({ "rate": 1_200_900, "mhz": 80, "he": true, "mcs": 11, "nss": 2 })
        );
        assert_eq!(
            (&d0["rx_phy"]["vht"], &d0["rx_phy"]["mhz"]),
            (&json!(true), &json!(160))
        );
        assert_eq!(
            (&d0["chains"], &d0["connected"]),
            (&json!([-58, -61]), &json!(3723))
        );
        assert_eq!(
            r["devices"][1]["tx_phy"],
            json!({ "rate": 130_000, "mhz": 40, "ht": true, "mcs": 15, "nss": 2 })
        );
        // nothing known of one: none
        assert_eq!(
            (&r["devices"][2]["tx_phy"], &r["devices"][2]["chains"]),
            (&Value::Null, &Value::Null)
        );
        assert_eq!(
            (&d0["name"], &r["devices"][1]["name"]),
            (&json!("laptop"), &Value::Null)
        );
    }

    #[test]
    fn counters_that_count_nothing_are_judged_as_none() {
        let strip = |counted: bool| {
            let mut f = fixture();
            for step in f["steps"].as_array_mut().unwrap() {
                for s in step["aps"][0]["stations"].as_array_mut().unwrap() {
                    let s = s.as_object_mut().unwrap();
                    if counted {
                        for k in ["1", "2", "3-4", "5-8", "9+"] {
                            s["attempts"][k] = json!(0);
                        }
                    } else {
                        let _ = s.remove("attempts");
                    }
                }
            }
            f
        };
        let (wed, none) = (strip(true), strip(false));
        let judged = |s: &Value| {
            format!(
                "{} {} {}",
                devices(s, "class"),
                devices(s, "weight"),
                devices(s, "tries")
            )
        };
        let (_, w) = once_of(&wed);
        let (_, n) = once_of(&none);
        assert_eq!(judged(&w), judged(&n));
        assert_ne!(judged(&w), "");
    }

    #[test]
    fn a_bands_settings_and_the_auto_shares() {
        let settings = |s: &Value| {
            let r = &s["radios"][0];
            format!(
                "{} {} {} {}",
                r["rates"],
                r["goals"],
                devices(s, "pace"),
                devices(s, "aim")
            )
        };
        let (_, s) = once_of(&with_settings(
            json!({ "airtime_5g_pace": "50", "airtime_5g_goal_slow": "25", "airtime_5g_goal_lost": "3" }),
        ));
        assert_eq!(
            settings(&s),
            r#"{"full":60,"pace":50,"weak":12} {"slow":25,"weak":12,"lost":3} 0 250 120 30 0 250 0 0 0 0 0 0"#
        );
        let (_, s) = once_of(&with_settings(
            json!({ "airtime_5g_weak": "100", "airtime_5g_goal_weak": "500", "airtime_5g_full": "abc" }),
        ));
        assert_eq!(
            settings(&s),
            r#"{"full":60,"pace":30,"weak":12} {"slow":17,"weak":12,"lost":5} 0 0 120 50 0 170 0 0 0 0 0 0"#
        );
        let auto = |s: &Value| {
            let r = &s["radios"][0];
            format!(
                "{} {} {} {} {} {}",
                r["auto"],
                r["competing"],
                r["rates"]["pace"],
                devices(s, "paced"),
                devices(s, "pace"),
                devices(s, "aim")
            )
        };
        for (strength, want) in [
            (
                "balanced",
                r#""balanced" 1 40.0 false true true true false true 0 317 50 50 0 159 0 317 50 50 0 159"#,
            ),
            (
                "gentle",
                r#""gentle" 2 26.7 false false true true false true 0 0 91 50 0 217 0 0 91 50 0 217"#,
            ),
            (
                "strict",
                r#""strict" 1 45.8 false true true true false true 0 300 50 50 0 106 0 300 50 50 0 106"#,
            ),
        ] {
            let (_, s) = once_of(&with_settings(json!({ "airtime_5g_auto": strength })));
            assert_eq!(auto(&s), want, "{strength}");
        }
        let (_, s) = once_of(&with_settings(json!({ "airtime_5g_auto": "loud" })));
        assert_eq!(
            format!(
                "{} {} {}",
                s["radios"][0]["rates"]["pace"],
                devices(&s, "pace"),
                devices(&s, "aim")
            ),
            "30 0 0 120 50 0 170 0 0 0 0 0 0"
        );
        let (_, s) = once_of(&with_settings(
            json!({ "airtime_5g_auto": "balanced", "airtime_5g_pace": "5" }),
        ));
        assert_eq!(
            auto(&s),
            r#""balanced" 1 40.0 false true true true false true 0 317 50 50 0 159 0 317 50 50 0 159"#
        );
        // the band off: auto changes nothing and says nothing of shares
        let mut f = with_settings(json!({ "airtime_5g_auto": "balanced" }));
        f["bands"]["5g"] = json!(false);
        let (_, s) = once_of(&f);
        assert_eq!(
            format!(
                "{} {} {}",
                s["radios"][0]["on"],
                devices(&s, "pace"),
                devices(&s, "aim")
            ),
            "false 0 0 0 0 0 0 0 0 0 0 0 0"
        );
        assert_eq!(devices(&s, "weight"), "256 256 256 256 256 256");
    }

    #[test]
    fn a_driver_without_pacing() {
        let text = FIXTURE.replace("\"pace\"", "\"nopace\"");
        let (_, s) = once_of(&serde_json::from_str(&text).unwrap());
        assert_eq!(s["radios"][0]["pacing"], false);
        assert_eq!(devices(&s, "paced"), "false false true true false true");
        assert_eq!(devices(&s, "pace"), "0 0 0 0 0 0");
        assert_eq!(devices(&s, "weight"), "256 192 48 32 256 128");
    }

    /// The passes applied, as the service applies them: the ucode service's
    /// own pass (its writes logged, in the VM) answered this, byte for
    /// byte: weights, AQL limits, tries and pacing set, the band switched
    /// off (each given back) and on, and the release at the end.
    #[test]
    fn applying_writes_what_the_ucode_service_wrote() {
        let text = include_str!("testdata/trace.json");
        let f: Value = serde_json::from_str(text).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path().join("root"));
        for (path, content) in f["initial"].as_object().unwrap() {
            write(&root, path, content.as_str().unwrap());
        }
        let path = dir.path().join("trace.json");
        std::fs::write(&path, text).unwrap();
        let out = trace(&root, &path.to_string_lossy()).unwrap();
        assert_eq!(out, include_str!("testdata/trace.ucode.txt"));
        let v: Value = serde_json::from_str(&out).unwrap();
        let writes = v["writes"].as_array().unwrap();
        assert!(writes.iter().any(|w| {
            w[1].as_str()
                .is_some_and(|t| t.starts_with("limit 2 1500 2500"))
        }));
        // given back: the radio's own limits, from aql_txq_limit
        assert!(writes.iter().any(|w| w[1] == "limit 2 2500 5000\n"));
        assert!(writes.iter().any(|w| w[0] == "weight" && w[3] == 256));
    }

    #[test]
    fn once_without_a_file_or_with_a_bad_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut drv = Logged::new(Root::at(dir.path()));
        assert!(once(&dir.path().join("none").to_string_lossy(), &mut drv).is_err());
        let bad = dir.path().join("bad.json");
        std::fs::write(&bad, "{").unwrap();
        assert!(once(&bad.to_string_lossy(), &mut drv).is_err());
        std::fs::write(&bad, "[1]").unwrap();
        assert_eq!(once(&bad.to_string_lossy(), &mut drv).unwrap(), "null\n");
        std::fs::write(&bad, r#"{ "steps": [ { "t": 5 } ] }"#).unwrap();
        assert_eq!(
            once(&bad.to_string_lossy(), &mut drv).unwrap(),
            "{\n\t\"t\": 5,\n\t\"radios\": [\n\t]\n}\n"
        );
    }

    // ---- the service ---------------------------------------------------

    /// Stations the test sets, files under a root, what was asked logged.
    #[derive(Debug)]
    struct Fake {
        files: Logged,
        stations: Vec<Station>,
        dump_failed: bool,
        refuse: Option<String>,
        asked: usize,
        weights: Vec<(String, String, Num)>,
    }

    impl Fake {
        fn new(root: &Root) -> Self {
            Self {
                files: Logged::new(root.clone()),
                stations: Vec::new(),
                dump_failed: false,
                refuse: None,
                asked: 0,
                weights: Vec::new(),
            }
        }
    }

    impl Driver for Fake {
        fn stations(&mut self, _dev: &str) -> Option<Vec<Station>> {
            self.asked += 1;
            (!self.dump_failed).then(|| self.stations.clone())
        }

        fn survey(&mut self, _dev: &str, _freq: Num) -> Option<Air> {
            self.asked += 1;
            Some(Air {
                time: Num::Int(100),
                busy: Num::Int(10),
                tx: Num::Null,
                noise: json!(-95),
            })
        }

        fn interface(&mut self, _dev: &str) -> Option<Iface> {
            self.asked += 1;
            Some(Iface {
                channel_width: json!(3),
                center_freq1: Num::Int(5210),
            })
        }

        fn set_weight(&mut self, dev: &str, mac: &str, weight: Num) {
            self.weights.push((dev.to_owned(), mac.to_owned(), weight));
        }

        fn read(&mut self, path: &str) -> Option<String> {
            self.files.read(path)
        }

        fn write(&mut self, path: &str, text: &str) -> bool {
            if self
                .refuse
                .as_deref()
                .is_some_and(|prefix| text.starts_with(prefix))
            {
                return false;
            }
            let ok = self.files.write(path, text);
            if ok {
                std::fs::write(self.files.root.path(path), text).unwrap();
            }
            ok
        }
    }

    fn station(mac: &str, rate: f64, packets: i64, weight: Option<i64>) -> Station {
        Station::from_json(&json!({
            "mac": mac, "signal": -60, "rate": rate, "rx_rate": rate,
            "tx_packets": packets, "tx_retries": 0, "tx_failed": 0, "tx_bytes": packets * 1500,
            "rx_bytes": 0, "air_tx": packets * 100, "air_rx": 0, "weight": weight,
        }))
        .tap_given()
    }

    trait TapGiven {
        fn tap_given(self) -> Self;
    }

    impl TapGiven for Station {
        // a station dump gives the driver's files nothing: they're read
        fn tap_given(mut self) -> Self {
            self.given = Given::default();
            self
        }
    }

    #[test]
    fn missing_hostapd_status_uses_a_sibling_on_the_same_radio() {
        for at in [0, 1] {
            let mut f = fixture();
            for step in f["steps"].as_array_mut().unwrap() {
                let aps = step["aps"].as_array_mut().unwrap();
                let missing = json!({"phy": aps[0]["phy"], "dev": "phy1-ap1",
                                     "freq": 0, "stations": []});
                aps.insert(at, missing);
            }
            assert_eq!(once_of(&f), once_of(&fixture()));
        }
    }

    #[test]
    fn partial_queue_writes_are_retried_and_released_individually() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let mut drv = Fake::new(&root);
        let mut applied = [None; 2];
        let limits = Some([1500, 2500]);
        write(&root, &station_path("phy1", "ap", "mac", "aql"), "");
        write(
            &root,
            &format!("{DEBUGFS}/phy1/aql_txq_limit"),
            "BE 2500 5000\nBK 5000 12000\n",
        );
        let mut apply = |drv: &mut Fake, next| {
            set_aql(drv, "phy1", "ap", "mac", &mut applied, next);
            applied
        };
        drv.refuse = Some("limit 3".into());
        assert_eq!(apply(&mut drv, limits), [limits, None]);
        drv.refuse = None;
        assert_eq!(apply(&mut drv, limits), [limits; 2]);
        assert_eq!(drv.files.log.len(), 2);
        drv.refuse = Some("limit 2".into());
        assert_eq!(apply(&mut drv, None), [limits, None]);
        drv.refuse = None;
        assert_eq!(apply(&mut drv, None), [None; 2]);
        assert_eq!(drv.files.log.len(), 4);
        assert_eq!(drv.files.log[3][1], "limit 2 2500 5000\n");
    }

    #[test]
    fn failed_samples_keep_restorations_until_a_successful_dump() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let mac = "aa:00:00:00:00:03";
        let phy = "phy1";
        let dev = "phy1-ap0";
        let old = json!({"radios": [{"phy": phy, "devices": [{
            "dev": dev, "mac": mac, "weight": 64, "narrowed": true,
            "tries": 6, "pace": 120
        }]}]});
        for file in ["tx_tries", "tx_pace", "aql"] {
            write(&root, &station_path(phy, dev, mac, file), "");
        }
        write(
            &root,
            &format!("{DEBUGFS}/{phy}/aql_txq_limit"),
            "AC\tAQL limit low\tAQL limit high\nBE\t2500\t\t5000\nBK\t5000\t\t12000\n",
        );
        let mut drv = Fake::new(&root);
        let mut airtime = Airtime::default();
        airtime.adopt(Some(&old.to_string()));
        let mut aps = [Ap {
            dev: dev.into(),
            phy: phy.into(),
            freq: Num::Int(5180),
            ..Ap::default()
        }];
        let empty = Map::new();
        for (freq, failed) in [(5180, true), (0, false), (5180, false)] {
            aps[0].freq = Num::Int(freq);
            drv.dump_failed = failed;
            let p = PassInput {
                aps: &aps,
                radio_of: &empty,
                known: &empty,
                on: [true; 3],
                now: Num::Int(100),
                dry: false,
                watched: false,
                wifi: None,
            };
            let rows = airtime.pass(&p, &mut drv);
            if !failed && freq != 0 {
                assert_eq!(rows.len(), 1);
                assert_eq!(airtime.stations.len(), 0);
                break;
            }
            assert_eq!(rows.len(), 0);
            assert_eq!(drv.files.log.len(), 0);
            assert_eq!(drv.weights.len(), 0);
            assert_eq!(airtime.stations.len(), 1);
            // A restarted service must still know what to undo.
            let mut j = Json::new(false);
            airtime.write_state(&mut j, Num::Int(100), &rows);
            let mut restarted = Airtime::default();
            restarted.adopt(Some(j.as_str()));
            let mut restore = Fake::new(&root);
            restarted.release_all(&mut restore);
            assert_eq!(
                restore.weights,
                vec![(dev.into(), mac.into(), Num::Int(256))]
            );
            assert_eq!(restore.files.log.len(), 4);
        }
        airtime.release_all(&mut drv);
        assert_eq!(drv.files.log.len(), 0);
    }

    async fn hostapd(_: Call, (): ()) -> Result<Value, HandlerError> {
        Ok(json!({ "status": "ENABLED", "ssid": "home", "freq": 5180, "channel": 36 }))
    }

    async fn wireless(_: Call, (): ()) -> Result<Value, HandlerError> {
        Ok(
            json!({ "radio1": { "up": true, "interfaces": [ { "section": "x", "ifname": "phy1-ap0" }, { "ifname": "" } ] } }),
        )
    }

    struct Rig {
        _dir: tempfile::TempDir,
        root: Root,
        _fake: FakeUbusd,
        _server: Bus,
        bus: Bus,
    }

    async fn rig() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        write(&root, "/sys/class/net/phy1-ap0/phy80211/name", "phy1\n");
        write(
            &root,
            "/tmp/dhcp.leases",
            "1796021727 AA:00:00:00:00:01 192.168.1.159 laptop 01:aa\n1796021727 aa:00:00:00:00:02 192.168.1.160 * 01:aa\n",
        );
        write(
            &root,
            "/etc/config/dhcp",
            "config host\n\toption name 'tv'\n\toption mac 'aa:00:00:00:00:03 AA:00:00:00:00:04'\n",
        );
        write(
            &root,
            "/etc/config/milkflint",
            "config wifi 'wifi'\n\toption airtime_5g '1'\n",
        );
        let aql = format!("{DEBUGFS}/phy1/aql_txq_limit");
        write(
            &root,
            &aql,
            "AC\tAQL limit low\tAQL limit high\nVO\t5000\t\t12000\nVI\t5000\t\t12000\nBE\t5000\t\t12000\nBK\t5000\t\t12000\n",
        );
        for mac in ["aa:00:00:00:00:01", "aa:00:00:00:00:03"] {
            for f in ["aql", "tx_tries"] {
                write(&root, &station_path("phy1", "phy1-ap0", mac, f), "");
            }
        }
        let fake = FakeUbusd::start().unwrap();
        let server = Bus::start_at(
            fake.path(),
            vec![
                Object::new("hostapd.phy1-ap0").method("get_status", NO_ARGS, hostapd),
                // an access point on no radio: left out
                Object::new("hostapd.ghost0").method("get_status", NO_ARGS, hostapd),
                Object::new("network.wireless").method("status", NO_ARGS, wireless),
            ],
        );
        server.connected(Duration::from_secs(5)).await.unwrap();
        let bus = Bus::start_at(fake.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();
        for _ in 0..50 {
            if fake.objects().len() == 3 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Rig {
            _dir: dir,
            root,
            _fake: fake,
            _server: server,
            bus,
        }
    }

    fn state(root: &Root) -> Value {
        serde_json::from_str(&root.read(STATE).unwrap().unwrap()).unwrap()
    }

    /// Six seconds of a good link and a weak one.
    async fn six_seconds(r: &Rig, clock: &FakeClock, drv: &mut Fake, d: &mut Daemon) {
        let mut packets = 0;
        for i in 0..6 {
            packets += 500;
            drv.stations = vec![
                station("aa:00:00:00:00:01", 1200.0, packets, Some(256)),
                station("aa:00:00:00:00:03", 6.0, packets, Some(256)),
            ];
            let wait = d.tick(&r.root, clock, &r.bus, drv).await;
            assert!(wait <= Duration::from_millis(1020), "{wait:?}");
            if i == 0 {
                // the first second: everyone full, names and the radio known
                let s = state(&r.root);
                assert_eq!(s["t"], 1_800_000_000);
                let radio = &s["radios"][0];
                assert_eq!(
                    (&radio["phy"], &radio["radio"], &radio["band"], &radio["on"]),
                    (&json!("phy1"), &json!("radio1"), &json!("5g"), &json!(true))
                );
                assert_eq!(devices(&s, "name"), r#""laptop" "tv""#);
                assert_eq!(devices(&s, "class"), r#""full" "full""#);
                // nobody looking: the channel isn't read
                assert_eq!(
                    (&radio["width"], &radio["noise"]),
                    (&Value::Null, &Value::Null)
                );
            }
            clock.advance(Duration::from_secs(1));
        }
    }

    #[tokio::test]
    async fn the_service_on_off_and_back() {
        let r = rig().await;
        let clock = FakeClock::new(1_800_000_000);
        let mut drv = Fake::new(&r.root);
        let mut d = Daemon::default();
        six_seconds(&r, &clock, &mut drv, &mut d).await;
        let s = state(&r.root);
        assert_eq!(devices(&s, "class"), r#""full" "weak""#);
        // the weak one's weight set (the kernel shows it a second later),
        // its queue allowance narrowed and its tries cut
        assert!(
            drv.weights
                .iter()
                .any(|(_, mac, w)| mac == "aa:00:00:00:00:03" && *w == Num::Int(80)),
            "{:?}",
            drv.weights
        );
        assert_eq!(devices(&s, "narrowed"), "false true");
        assert_eq!(devices(&s, "tries"), "0 6");
        let weak = |f: &str| {
            r.root
                .read(station_path("phy1", "phy1-ap0", "aa:00:00:00:00:03", f))
                .unwrap()
                .unwrap()
        };
        assert_eq!(weak("aql"), "limit 3 1500 2500\n");
        assert_eq!(weak("tx_tries"), "6\n");
        assert_eq!(s["radios"][0]["history"].as_array().unwrap().len(), 6);

        // someone looks: the channel too
        write(&r.root, WATCH, "");
        std::fs::File::open(r.root.path(WATCH))
            .unwrap()
            .set_modified(
                std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(clock.unix_secs()),
            )
            .unwrap();
        let _ = d.tick(&r.root, &clock, &r.bus, &mut drv).await;
        let s = state(&r.root);
        assert_eq!(
            (&s["radios"][0]["width"], &s["radios"][0]["noise"]),
            (&json!(80), &json!(-95))
        );
        assert_eq!(s["radios"][0]["channels"], json!([36, 40, 44, 48]));
        clock.advance(Duration::from_secs(1));

        // every band off: everything given back, and idle
        write(
            &r.root,
            "/etc/config/milkflint",
            "config wifi 'wifi'\n\toption airtime_5g '0'\n",
        );
        drv.weights.clear();
        let wait = d.tick(&r.root, &clock, &r.bus, &mut drv).await;
        assert_eq!(wait, Duration::from_secs(2));
        assert_eq!(
            drv.weights,
            vec![(
                "phy1-ap0".to_owned(),
                "aa:00:00:00:00:03".to_owned(),
                Num::Int(256)
            )]
        );
        assert_eq!(weak("aql"), "limit 3 5000 12000\n");
        assert_eq!(weak("tx_tries"), "0\n");
        assert_eq!(
            r.root.read(STATE).unwrap().unwrap(),
            format!(
                "{{ \"t\": {}, \"idle\": true, \"radios\": [ ] }}\n",
                clock.unix_secs()
            )
        );

        // off on every band, the page open: nothing measured at all
        let asked = drv.asked;
        for _ in 0..3 {
            clock.advance(Duration::from_secs(2));
            write(&r.root, WATCH, "");
            let _ = d.tick(&r.root, &clock, &r.bus, &mut drv).await;
        }
        assert_eq!(drv.asked, asked);
        assert!(drv.weights.len() == 1 && drv.files.log.len() <= 6);

        // on again (a change saved but not committed counts, as libuci's)
        write(
            &r.root,
            "/tmp/.uci/milkflint",
            "milkflint.wifi.airtime_5g='1'\n",
        );
        let _ = d.tick(&r.root, &clock, &r.bus, &mut drv).await;
        let s = state(&r.root);
        assert_eq!(s.get("idle"), None);
        // the history started over
        assert_eq!(s["radios"][0]["history"].as_array().unwrap().len(), 1);
        assert!(drv.asked > asked);
    }

    #[tokio::test]
    async fn what_an_earlier_run_left_set_is_given_back() {
        let r = rig().await;
        let clock = FakeClock::new(1_800_000_000);
        let mut drv = Fake::new(&r.root);
        // killed while it had narrowed a device that has left since
        write(
            &r.root,
            STATE,
            r#"{ "t": 5, "radios": [ { "phy": "phy1", "devices": [
            { "dev": "phy1-ap0", "mac": "aa:00:00:00:00:03", "weight": 64, "narrowed": true, "tries": 6, "pace": 0 },
            { "dev": "phy1-ap0", "mac": "aa:00:00:00:00:01", "weight": 256, "narrowed": false, "tries": 0, "pace": 0 },
            { "dev": "", "mac": "aa:00:00:00:00:09", "weight": 32 } ] } ] }"#,
        );
        write(&r.root, "/etc/config/milkflint", "config wifi 'wifi'\n");
        let mut d = Daemon::default();
        d.adopt(&r.root);
        let _ = d.tick(&r.root, &clock, &r.bus, &mut drv).await;
        assert_eq!(
            drv.weights,
            vec![(
                "phy1-ap0".to_owned(),
                "aa:00:00:00:00:03".to_owned(),
                Num::Int(256)
            )]
        );
        let weak = |f: &str| {
            r.root
                .read(station_path("phy1", "phy1-ap0", "aa:00:00:00:00:03", f))
                .unwrap()
                .unwrap()
        };
        assert_eq!(weak("aql"), "limit 3 5000 12000\n");
        assert_eq!(weak("tx_tries"), "0\n");
        assert_eq!(state(&r.root)["idle"], true);
    }

    #[tokio::test]
    async fn idle_retries_only_rejected_queues_even_across_restart() {
        let r = rig().await;
        let clock = FakeClock::new(1_800_000_000);
        write(&r.root, "/etc/config/milkflint", "config wifi 'wifi'\n");
        let mut d = Daemon::default();
        d.airtime.adopt(Some(
            r#"{"radios":[{"phy":"phy1","devices":[
            {"dev":"phy1-ap0","mac":"aa:00:00:00:00:03","weight":64,"narrowed":true,"tries":6}
        ]}]}"#,
        ));
        let mut drv = Fake::new(&r.root);
        drv.refuse = Some("limit 3".into());
        d.stop(&r.root, &clock, &mut drv);
        let saved = state(&r.root);
        assert_eq!(saved["idle"], true);
        assert_eq!(
            saved["deferred"][0]["devices"][0]["aql_pending"],
            json!([false, true])
        );
        assert_eq!(drv.files.log.len(), 2);
        let mut restarted = Daemon::default();
        restarted.adopt(&r.root);
        let _ = restarted.tick(&r.root, &clock, &r.bus, &mut drv).await;
        assert!(state(&r.root).get("deferred").is_some());
        drv.refuse = None;
        let _ = restarted.tick(&r.root, &clock, &r.bus, &mut drv).await;
        assert!(state(&r.root).get("deferred").is_none());
        assert_eq!(drv.weights.len(), 1);
        assert_eq!(drv.files.log.len(), 3);
        assert_eq!(drv.files.log[2][1], "limit 3 5000 12000\n");
        assert_eq!(drv.asked, 0);
    }

    #[tokio::test]
    async fn a_device_that_left_owes_nothing() {
        let r = rig().await;
        let clock = FakeClock::new(1_800_000_000);
        let mut d = Daemon::default();
        // one still there whose write is refused, one whose files went
        // with it
        d.airtime.adopt(Some(
            r#"{"radios":[{"phy":"phy1","devices":[
            {"dev":"phy1-ap0","mac":"aa:00:00:00:00:03","weight":256,"narrowed":false,"tries":6},
            {"dev":"phy1-ap0","mac":"aa:00:00:00:00:09","weight":64,"narrowed":true,"tries":6,"pace":120}
        ]}]}"#,
        ));
        let mut drv = Fake::new(&r.root);
        drv.refuse = Some("0".into());
        d.stop(&r.root, &clock, &mut drv);
        let saved = state(&r.root);
        let deferred = saved["deferred"].as_array().unwrap();
        assert_eq!(deferred.len(), 1);
        assert_eq!(deferred[0]["devices"][0]["mac"], "aa:00:00:00:00:03");
        assert_eq!(drv.files.log.len(), 0);
    }

    #[tokio::test]
    async fn stopping_gives_everything_back() {
        let r = rig().await;
        let clock = FakeClock::new(1_800_000_000);
        let mut drv = Fake::new(&r.root);
        drv.stations = vec![station("aa:00:00:00:00:03", 6.0, 0, Some(256))];
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let stop = async move {
            drop(rx.await);
        };
        let stopper = async move {
            tokio::time::sleep(Duration::from_millis(400)).await;
            let _ = tx.send(());
        };
        let ((), ()) = tokio::join!(run(&r.root, &clock, &r.bus, &mut drv, stop), stopper);
        assert_eq!(state(&r.root)["idle"], true);
        assert!(drv.asked >= 1);
    }

    #[test]
    fn a_device_with_a_section_on_each_network_keeps_its_first_name() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        write(
            &root,
            "/tmp/dhcp.leases",
            "1796021727 02:00:00:00:00:05 192.168.9.130 nas-lease 01:aa\n",
        );
        write(
            &root,
            "/etc/config/dhcp",
            "config host\n\toption name 'nas'\n\tlist mac '02:00:00:00:00:05'\n\toption ip '192.168.1.20'\n\
             config host\n\tlist mac '02:00:00:00:00:05'\n\toption ip '192.168.9.20'\n\
             config host\n\toption name 'other'\n\tlist mac '02:00:00:00:00:05'\n\toption ip '10.20.0.20'\n",
        );
        assert_eq!(names(&root).get("02:00:00:00:00:05"), Some(&json!("nas")));
    }

    #[tokio::test]
    async fn the_names_the_radios_and_the_access_points() {
        let r = rig().await;
        let names = names(&r.root);
        assert_eq!(names.get("aa:00:00:00:00:01"), Some(&json!("laptop")));
        assert_eq!(names.get("aa:00:00:00:00:02"), None);
        assert_eq!(names.get("aa:00:00:00:00:04"), Some(&json!("tv")));
        assert_eq!(
            radio_names(&r.bus, &r.root).await,
            json!({ "phy1": "radio1" }).as_object().cloned().unwrap()
        );
        let aps = access_points(&r.bus, &r.root).await.unwrap();
        assert_eq!(aps.len(), 1);
        assert_eq!(
            (
                aps[0].dev.as_str(),
                aps[0].phy.as_str(),
                aps[0].freq,
                &aps[0].ssid
            ),
            ("phy1-ap0", "phy1", Num::Int(5180), &json!("home"))
        );
    }

    // ---- milkflint.airtime -------------------------------------------

    async fn status_of(root: &Root, now: u64) -> Value {
        let fake = FakeUbusd::start().unwrap();
        let server = Bus::start_at(fake.path(), objects(root.clone(), FakeClock::new(now)));
        server.connected(Duration::from_secs(5)).await.unwrap();
        let client = Bus::start_at(fake.path(), Vec::new());
        client.connected(Duration::from_secs(5)).await.unwrap();
        for _ in 0..50 {
            if !fake.objects().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        client
            .call("milkflint.airtime", "status", &json!({}))
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn status_says_whether_it_runs_and_what_it_sees() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path("/tmp")).unwrap();
        let now = 1_800_000_000;
        // nothing yet (and /tmp/milkflint made, the look noted)
        assert_eq!(
            status_of(&root, now).await,
            json!({ "running": false, "now": now, "radios": [] })
        );
        assert_eq!(root.read(WATCH).unwrap().as_deref(), Some(""));
        let fresh = |t: i64, extra: &str| write(&root, STATE, &format!("{{ \"t\": {t}{extra} }}"));
        fresh(1_800_000_000 - 5, r#", "radios": [ { "phy": "phy1" } ]"#);
        assert_eq!(
            status_of(&root, now).await["radios"],
            json!([{ "phy": "phy1" }])
        );
        fresh(1_800_000_000 - 6, r#", "radios": [ 1 ]"#);
        assert_eq!(status_of(&root, now).await["running"], false);
        fresh(1_800_000_000, r#", "idle": true, "radios": [ ]"#);
        assert_eq!(status_of(&root, now).await["running"], false);
        fresh(1_800_000_000, "");
        assert_eq!(
            status_of(&root, now).await,
            json!({ "running": true, "now": now, "radios": [] })
        );
        write(
            &root,
            STATE,
            r#"{ "t": 18446744073709551615, "radios": [ 1 ] }"#,
        );
        assert_eq!(status_of(&root, now).await["running"], false);
        write(&root, STATE, r#"{ "t": 1800000000.0, "radios": [ 1 ] }"#);
        assert_eq!(status_of(&root, now).await["running"], false);
        write(&root, STATE, "{ \"t\": 18");
        assert_eq!(status_of(&root, now).await["running"], false);
        // the look is noted each time (the service reads the channel while
        // someone looks)
        let seen = std::fs::metadata(root.path(WATCH))
            .unwrap()
            .modified()
            .unwrap();
        std::fs::File::open(root.path(WATCH))
            .unwrap()
            .set_modified(std::time::SystemTime::UNIX_EPOCH)
            .unwrap();
        let _ = status_of(&root, now).await;
        assert!(
            std::fs::metadata(root.path(WATCH))
                .unwrap()
                .modified()
                .unwrap()
                >= seen
        );
    }

    fn any_json() -> impl Strategy<Value = Value> {
        let leaf = prop_oneof![
            Just(Value::Null),
            any::<bool>().prop_map(Value::Bool),
            any::<i64>().prop_map(|n| json!(n)),
            (-1e12_f64..1e12).prop_map(|f| json!(f)),
            "[a-z0-9:. -]{0,8}".prop_map(Value::String),
        ];
        leaf.prop_recursive(4, 40, 6, |inner| {
            prop_oneof![
                prop::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
                prop::collection::btree_map(
                    prop_oneof![
                        Just("t".to_owned()),
                        Just("aps".to_owned()),
                        Just("stations".to_owned()),
                        Just("mac".to_owned()),
                        Just("rate".to_owned()),
                        Just("tx_packets".to_owned()),
                        Just("air_tx".to_owned()),
                        Just("attempts".to_owned()),
                        Just("pace".to_owned()),
                        Just("survey".to_owned()),
                        Just("iface".to_owned()),
                        Just("freq".to_owned()),
                        Just("phy".to_owned()),
                        Just("dev".to_owned()),
                        Just("weight".to_owned()),
                        Just("1".to_owned()),
                        Just("failed".to_owned()),
                        Just("time".to_owned()),
                        Just("busy".to_owned()),
                        Just("dozed".to_owned()),
                        Just("held".to_owned()),
                        Just("tx_bitrate".to_owned()),
                        Just("mcs".to_owned()),
                        Just("channel_width".to_owned())
                    ],
                    inner,
                    0..6,
                )
                .prop_map(|m| Value::Object(m.into_iter().collect())),
            ]
        })
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        /// Whatever a fixture holds, the passes never panic (applying too).
        #[test]
        fn passes_never_panic(steps in prop::collection::vec(any_json(), 0..5), bands in any_json()) {
            let input = json!({ "bands": bands, "steps": steps, "settings": { "airtime_5g_auto": "balanced" } });
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("f.json");
            std::fs::write(&path, input.to_string()).unwrap();
            let root = Root::at(dir.path().join("root"));
            let _ = once(&path.to_string_lossy(), &mut Logged::new(root.clone()));
            let _ = trace(&root, &path.to_string_lossy());
            let mut a = Airtime::default();
            a.adopt(Some(&json!({ "radios": [ { "devices": steps } ] }).to_string()));
            a.release_all(&mut Logged::new(root));
        }
    }
}
