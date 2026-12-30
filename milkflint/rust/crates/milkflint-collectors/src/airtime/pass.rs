//! A pass: every radio's devices measured, judged ([`super::policy`]) and,
//! where the band is on, set, with what's remembered of them between
//! seconds.

use std::borrow::Cow;
use std::collections::VecDeque;

use milkflint_core::uc::truthy;
use serde_json::{Map, Value, json};

use super::driver::{Air, Ap, DEBUGFS, Driver, Station};
use super::num::{Num, uc_text};
use super::policy::{
    AutoEntry, Band, Class, Figures, Policy, Settings, WEIGHT_FULL, auto_pace, band_of, decide,
    settings_of,
};
use super::read::{self, Attempts, Pace, aql_limits, attempts_delta, block_of, phy_of};
use super::wire::{Device, Json, Row, Sec};

/// Seconds of history kept for the page.
pub(super) const HISTORY: usize = 60;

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
}

/// A device's file in debugfs.
pub(super) fn station_path(phy: &str, dev: &str, mac: &str, file: &str) -> String {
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

/// A device's last reading, and when ([`PassInput::steady`]).
#[derive(Debug, Clone, Copy)]
struct Prev {
    t: Num,
    c: Counters,
    att: Option<Attempts>,
    dozed: Num,
    paced: Option<Pace>,
    /// How long it had been connected.
    connected: Num,
}

/// A device the service knows: what it measured and what it set.
#[derive(Debug, Clone)]
pub(super) struct Sta {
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

/// A radio's channel reading, and when ([`PassInput::steady`]).
#[derive(Debug, Clone)]
struct LastAir {
    air: Air,
    t: Num,
}

/// A radio the service knows.
#[derive(Debug, Clone, Default)]
pub(super) struct RadioState {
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
    /// The same by a clock that's never set: what's between two passes is
    /// measured by it.
    pub steady: Num,
    /// Sets nothing, reads only what a test doesn't give.
    pub dry: bool,
    /// The page is looked at: the channel is read too.
    pub watched: bool,
    /// `milkflint.wifi`.
    pub wifi: Option<&'a Map<String, Value>>,
}

/// A device's second, measured.
#[derive(Debug, Clone, Copy)]
struct Entry<'a> {
    ap: &'a Ap,
    station: &'a Station,
    /// Its place among those the service knows.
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
    pub(super) stations: Vec<Sta>,
    pub(super) radios: Vec<RadioState>,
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
        for (ap, stations) in aps.iter().zip(dumps) {
            for s in stations.iter() {
                let e = self.measure(cx, ap, s, drv);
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
            if let Some((device, weights)) = self.apply(cx, e, drv) {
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
    fn share(&mut self, entries: &[Entry<'_>], cfg: &Settings) -> i64 {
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
    fn measure<'a>(
        &mut self,
        cx: &Radio<'_>,
        ap: &'a Ap,
        s: &'a Station,
        drv: &mut impl Driver,
    ) -> Entry<'a> {
        let p = cx.p;
        let file = |name: &str| station_path(cx.phy, &ap.dev, &s.mac_text, name);
        let att = s
            .given
            .attempts
            .unwrap_or_else(|| read::attempts(drv.read(&file("tx_attempts")).as_deref()));
        let dozed = s
            .given
            .dozed
            .unwrap_or_else(|| read::dozed(drv.read(&file("ps")).as_deref()));
        let paced = match s.given.pace {
            Some(x) => x,
            None if p.dry => None,
            None => read::pace(drv.read(&file("tx_pace")).as_deref()),
        };
        let sta = self.sta_index(&ap.dev, cx.phy, &s.mac_text);
        // (a device new or back again is judged by its rate alone)
        let mut m = Measured::default();
        m.fig.rate = s.rate;
        if let Some(st) = self.stations.get_mut(sta) {
            st.seen = true;
            let reading = Prev {
                t: p.steady,
                c: s.counters(),
                att,
                dozed,
                paced,
                connected: Num::of(&s.connected),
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
                None => read::backlog(drv.read(&file("aqm")).as_deref()),
            };
        Entry {
            ap,
            station: s,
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
        e: &Entry<'_>,
        drv: &mut impl Driver,
    ) -> Option<(Device, bool)> {
        let (p, on, phy) = (cx.p, cx.on, cx.phy);
        let (ap, s) = (e.ap, e.station);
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

    pub(super) fn write_deferred(&self, j: &mut Json, rows: &[Row]) {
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
        && p.steady.minus(then.t).lt(Num::Int(3))
    {
        let span = Num::Dbl(1.0).times(a.time.minus(then.air.time));
        let b = Num::Dbl(1.0).min(Num::Dbl(0.0).max(a.busy.minus(then.air.busy).over(span)));
        busy = Some(b);
        if !a.tx.is_null() && !then.air.tx.is_null() {
            sent = Some(b.min(Num::Dbl(0.0).max(a.tx.minus(then.air.tx).over(span))));
        }
    }
    row.noise = air.as_ref().map_or(Value::Null, |a| a.noise.clone());
    radio.air = air.map(|air| LastAir { air, t: p.steady });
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
    secs.le(Num::ZERO)
        || now.connected.lt(then.connected)
        || now.c.tx_packets.lt(then.c.tx_packets)
        || now.c.air_tx.lt(then.c.air_tx)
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

/// What happened between readings `then` and the later `now` of a device
/// sent to at `rate`.
fn measured(then: &Prev, now: &Prev, rate: Num) -> Measured {
    let secs = now.t.minus(then.t);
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

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use super::super::tests::{Fake, write};
    use super::*;
    use milkflint_sys::Root;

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
                steady: Num::Int(100),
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

    #[test]
    fn a_device_that_joined_again_starts_afresh() {
        let reading = |t, packets, connected| Prev {
            t: Num::Int(t),
            c: Station {
                tx_packets: Num::Int(packets),
                ..Station::default()
            }
            .counters(),
            att: None,
            dozed: Num::ZERO,
            paced: None,
            connected,
        };
        let then = reading(100, 5, Num::Int(60));
        for (now, afresh) in [
            (reading(101, 9, Num::Int(61)), false),
            (reading(100, 5, Num::Int(60)), true),
            (reading(101, 2, Num::Int(61)), true),
            // more packets already than it had before
            (reading(101, 9, Num::Int(0)), true),
        ] {
            assert_eq!(restarted(&then, &now), afresh, "{now:?}");
        }
        // a driver that doesn't say how long
        let silent = |t| reading(t, 5, Num::Null);
        assert!(!restarted(&silent(100), &silent(101)));
    }

    #[test]
    fn queue_limits_that_arent_known_arent_put_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut drv = Fake::new(&Root::at(dir.path()));
        let mut applied = [Some([1500, 2500]); 2];
        set_aql(&mut drv, "phy1", "ap", "mac", &mut applied, None);
        assert_eq!(applied, [Some([1500, 2500]); 2]);
        assert_eq!(drv.files.log, Vec::<Value>::new());
    }
}
