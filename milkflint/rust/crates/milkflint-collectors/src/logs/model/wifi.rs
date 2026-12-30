//! The Wi-Fi log's samples.
//!
//! Each device's counters since the last sample, the files mac80211 and
//! the MilkFlint driver keep for it, the channel's survey, the radio's TWT
//! and MU/OFDMA counters, written as the ucode keeper wrote them.

use std::collections::HashMap;

use crate::logs::stations::Station;

use super::debug::pairs;
use super::fmt::{add, dbl, fixed, int_of, kb, lines_of, ms_of_us};
use super::lines::find;

fn from(s: &[u8], at: usize) -> &[u8] {
    s.get(at..).unwrap_or_default()
}

fn i(n: Option<u64>) -> i64 {
    n.and_then(|v| i64::try_from(v).ok()).unwrap_or(0)
}

/// Device names from the DHCP leases: `<mac lower case>`: its name, or its
/// address when it gave none.
pub fn names(leases: &[u8]) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for line in leases.split(|b| *b == b'\n') {
        let f: Vec<&[u8]> = line.split(|b| *b == b' ').collect();
        if let (Some(mac), Some(ip), Some(name)) = (f.get(1), f.get(2), f.get(3)) {
            let shown = if *name == b"*" { ip } else { name };
            drop(out.insert(
                String::from_utf8_lossy(mac).to_ascii_lowercase(),
                String::from_utf8_lossy(shown).into_owned(),
            ));
        }
    }
    out
}

/// The airtime mac80211 has queued for a device, in µs (its `aql` file's
/// `Q depth: VO: 0 us VI: 0 us BE: 1200 us BK: 0 us`), or `None` without
/// AQL.
pub fn queued(aql: &[u8]) -> Option<i64> {
    let at = find(aql, b"Q depth:")?;
    let r = from(aql, at.saturating_add(8));
    let line = r.get(..r.iter().position(|b| *b == b'\n').unwrap_or(r.len()))?;
    Some(us_sum(line))
}

/// The sum of a text's `<n> us`.
fn us_sum(t: &[u8]) -> i64 {
    let mut sum = 0_i64;
    let mut k = 0_usize;
    while k < t.len() {
        let d = from(t, k).iter().take_while(|b| b.is_ascii_digit()).count();
        if d == 0 {
            k = k.saturating_add(1);
            continue;
        }
        let end = k.saturating_add(d);
        if from(t, end).starts_with(b" us") {
            sum = sum.saturating_add(int_of(t.get(k..end).unwrap_or_default()).unwrap_or(0));
            k = end.saturating_add(3);
        } else {
            k = end;
        }
    }
    sum
}

/// A radio's whole queue (`aql_pending`'s `total  1200 us`).
pub fn phy_queued(pending: &[u8]) -> Option<i64> {
    memchr::memmem::find_iter(pending, b"total").find_map(|at| {
        let r = from(pending, at.saturating_add(5));
        let sp = r.iter().take_while(|b| **b == b' ').count();
        let d = from(r, sp)
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        (sp > 0 && d > 0 && from(r, sp.saturating_add(d)).starts_with(b" us"))
            .then(|| int_of(from(r, sp).get(..d).unwrap_or_default()))
            .flatten()
    })
}

/// A device's power save as the MilkFlint driver records it (debugfs
/// `ps`); `None` with another driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Sleep {
    /// Dozing now (non-zero).
    pub dozing: Option<i64>,
    /// For how long, ms.
    pub since_ms: Option<i64>,
    /// Dozes so far.
    pub dozes: Option<i64>,
    /// Time dozed so far, ms.
    pub dozing_ms: i64,
}

/// [`Sleep`] from the `ps` file (`/([a-z_]+) ([0-9]+)/g`).
pub fn sleep_of(ps: &[u8]) -> Option<Sleep> {
    if ps.is_empty() {
        return None;
    }
    let mut r: HashMap<String, Option<i64>> = HashMap::new();
    for (k, v) in pairs(ps, b" ", |b| b.is_ascii_lowercase() || b == b'_') {
        let _ = r.insert(k, int_of(&v));
    }
    let get = |k: &str| r.get(k).copied().flatten();
    Some(Sleep {
        dozing: get("dozing"),
        since_ms: get("since_ms"),
        dozes: get("dozes"),
        dozing_ms: get("dozing_ms")?,
    })
}

/// The airtime a device used so far, µs (mac80211's `RX: n us`, `TX: n
/// us`): (rx, tx).
pub fn airtime_of(airtime: &[u8]) -> Option<(i64, i64)> {
    let get = |key: &[u8]| {
        memchr::memmem::find_iter(airtime, key).find_map(|at| {
            let r = from(airtime, at.saturating_add(key.len()));
            let d = r.iter().take_while(|b| b.is_ascii_digit()).count();
            (d > 0 && from(r, d).starts_with(b" us"))
                .then(|| int_of(r.get(..d).unwrap_or_default()))
                .flatten()
        })
    };
    Some((get(b"RX: ")?, get(b"TX: ")?))
}

/// A device's counters at a sample.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Counters {
    txp: i64,
    txb: i64,
    retries: i64,
    failed: i64,
    rxp: i64,
    rxb: i64,
    /// Monotonic s.
    t: f64,
    dozing_ms: Option<i64>,
    dozes: Option<i64>,
    air: Option<(i64, i64)>,
}

impl Counters {
    /// From the station table, the sleep and airtime files, at `t`.
    pub fn new(s: &Station, sleep: Option<&Sleep>, air: Option<(i64, i64)>, t: f64) -> Self {
        Self {
            txp: i(s.tx_packets),
            txb: i(s.tx_bytes),
            retries: i(s.tx_retries),
            failed: i(s.tx_failed),
            rxp: i(s.rx_packets),
            rxb: i(s.rx_bytes),
            t,
            dozing_ms: sleep.map(|z| z.dozing_ms),
            dozes: sleep.and_then(|z| z.dozes),
            air,
        }
    }
}

/// A device's counters' change since the last sample.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Delta {
    txp: i64,
    txb: i64,
    retries: i64,
    failed: i64,
    rxp: i64,
    rxb: i64,
    secs: f64,
    asleep_ms: Option<i64>,
    dozes: Option<i64>,
    air: Option<(i64, i64)>,
}

impl Delta {
    /// Whether it sent or received anything.
    pub const fn moved(&self) -> bool {
        self.txp > 0 || self.rxp > 0
    }

    /// Whether nothing at all happened (no packets, no failures).
    pub const fn idle(&self) -> bool {
        self.txp == 0 && self.rxp == 0 && self.failed == 0
    }

    /// Whether it's talking to us while nothing reaches it.
    pub const fn no_tx(&self) -> bool {
        self.rxp >= 5 && self.txp == 0
    }
}

/// The change since `p`, or `None` for a new device or one that connected
/// again (its counters started over).
pub fn delta(cur: &Counters, p: Option<&Counters>) -> Option<Delta> {
    let p = p?;
    if cur.txp < p.txp || cur.rxp < p.rxp {
        return None;
    }
    let mut d = Delta {
        txp: cur.txp.saturating_sub(p.txp),
        txb: cur.txb.saturating_sub(p.txb),
        retries: cur.retries.saturating_sub(p.retries),
        failed: cur.failed.saturating_sub(p.failed),
        rxp: cur.rxp.saturating_sub(p.rxp),
        rxb: cur.rxb.saturating_sub(p.rxb),
        secs: cur.t - p.t,
        ..Delta::default()
    };
    // the sleep and airtime counters, where they didn't start over
    if let (Some(c), Some(was)) = (cur.dozing_ms, p.dozing_ms)
        && c >= was
    {
        d.asleep_ms = Some(c.saturating_sub(was));
        d.dozes = Some(cur.dozes.unwrap_or(0).saturating_sub(p.dozes.unwrap_or(0)));
    }
    if let (Some((crx, ctx)), Some((prx, ptx))) = (cur.air, p.air)
        && ctx >= ptx
    {
        d.air = Some((crx.saturating_sub(prx), ctx.saturating_sub(ptx)));
    }
    Some(d)
}

/// The kbit/s of a rate in 100 kbit/s.
fn kbits(rate: Option<u64>) -> i64 {
    i(rate).saturating_mul(100)
}

/// Why a device's window looks like trouble, or `None`.
pub fn trouble_of(d: Option<&Delta>, s: &Station) -> Option<String> {
    let d = d?;
    if d.no_tx() {
        return Some("no tx".to_owned());
    }
    if d.failed >= 5 {
        return Some(format!("{} failed", d.failed));
    }
    if d.txp >= 5 && d.retries >= d.txp {
        return Some("more retries than packets".to_owned());
    }
    let rate = kbits(s.tx_bitrate);
    if d.txp >= 20 && rate > 0 && rate <= 54_000 {
        return Some(format!("tx rate {} Mbit/s", rate / 1000));
    }
    None
}

/// What a device's line says, beyond its counters.
#[derive(Debug, Clone, Copy, Default)]
pub struct Extra<'a> {
    /// Its name from the leases.
    pub name: Option<&'a str>,
    /// AQL's queue for it, µs.
    pub queued: Option<i64>,
    /// The driver's power save record.
    pub sleep: Option<&'a Sleep>,
    /// Frames held while it sleeps (`num_ps_buf_frames`; `None`: NaN).
    pub held: Option<i64>,
    /// No counters before this sample.
    pub fresh: bool,
}

/// A device's line: (level, text).
pub fn station_text(
    dev: &str,
    s: &Station,
    d: Option<&Delta>,
    x: &Extra<'_>,
) -> (&'static str, String) {
    let mut text = format!("{dev} {}", s.mac);
    if let Some(name) = x.name.filter(|n| !n.is_empty()) {
        text.push(' ');
        text.push_str(name);
    }
    text.push_str(": ");
    text.push_str(
        &s.signal
            .map_or_else(|| "null".to_owned(), |v| v.to_string()),
    );
    text.push_str(" dBm");
    let mut level = "info";
    if let Some(d) = d {
        add(
            &mut text,
            format_args!(
                ", tx {} pkts {} ({} retries, {} fail), rx {} pkts {}",
                d.txp,
                kb(dbl(d.txb)),
                d.retries,
                d.failed,
                d.rxp,
                kb(dbl(d.rxb))
            ),
        );
        if d.no_tx() {
            text.push_str(", NO TX");
            level = "warn";
        }
        if d.failed >= 5 && d.failed.saturating_mul(20) >= d.txp {
            level = "warn";
        }
    }
    add(
        &mut text,
        format_args!(
            ", idle {} ms, {}/{} Mbit/s",
            i(s.inactive_time),
            kbits(s.tx_bitrate) / 1000,
            kbits(s.rx_bitrate) / 1000
        ),
    );
    if let Some(q) = x.queued {
        add(&mut text, format_args!(", queued {}", ms_of_us(dbl(q))));
    }
    // the share of the window: its airtime, and how much of it it slept
    if let Some(d) = d.filter(|d| d.secs > 0.0) {
        if let Some((rx, tx)) = d.air {
            let txp = dbl(tx) / 10_000.0 / d.secs;
            let rxp = dbl(rx) / 10_000.0 / d.secs;
            if txp >= 0.5 || rxp >= 0.5 {
                add(
                    &mut text,
                    format_args!(", airtime {}% tx {}% rx", fixed(txp, 0), fixed(rxp, 0)),
                );
            }
        }
        if let Some(asleep) = d.asleep_ms {
            let dozes = d.dozes.unwrap_or(0);
            if asleep > 0 || dozes > 0 {
                let share = dbl(asleep) / 10.0 / d.secs;
                let share = if share < 100.0 { share } else { 100.0 };
                add(
                    &mut text,
                    format_args!(
                        ", asleep {}% ({dozes} doze{})",
                        fixed(share, 0),
                        if dozes == 1 { "" } else { "s" }
                    ),
                );
            }
        }
    }
    if let Some(sl) = x.sleep
        && sl.dozing.is_some_and(|z| z != 0)
        && sl.since_ms.is_some_and(|ms| ms >= 1000)
    {
        add(
            &mut text,
            format_args!(
                ", dozing for {} s",
                fixed(dbl(sl.since_ms.unwrap_or(0)) / 1000.0, 1)
            ),
        );
    }
    if let Some(held) = x.held.filter(|h| *h > 0) {
        add(&mut text, format_args!(", {held} frames held (asleep)"));
    }
    if x.fresh {
        text.push_str(", first sample");
    }
    (level, text)
}

/// A radio's band from hostapd's frequency.
pub fn band(freq: f64) -> &'static str {
    if freq > 5925.0 {
        "6 GHz"
    } else if freq > 4900.0 {
        "5 GHz"
    } else {
        "2.4 GHz"
    }
}

/// The channel's time counters (iw's survey of the channel in use, in ms).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Survey {
    active: Option<i64>,
    busy: Option<i64>,
    rx: Option<i64>,
    bss_rx: Option<i64>,
    tx: Option<i64>,
    noise: Option<i64>,
}

impl Survey {
    /// The channel's noise floor, dBm.
    pub const fn noise(&self) -> Option<i64> {
        self.noise
    }
}

/// `<what>:\s+([0-9]+) ms` in a survey's block.
fn survey_ms(block: &[u8], what: &[u8]) -> Option<i64> {
    memchr::memmem::find_iter(block, what).find_map(|at| {
        let r = from(block, at.saturating_add(what.len())).strip_prefix(b":")?;
        let sp = r
            .iter()
            .take_while(|b| b.is_ascii_whitespace() || **b == 0x0b)
            .count();
        let d = from(r, sp)
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        (sp > 0 && d > 0 && from(r, sp.saturating_add(d)).starts_with(b" ms"))
            .then(|| int_of(from(r, sp).get(..d).unwrap_or_default()))
            .flatten()
    })
}

/// The survey of the channel in use, from `iw dev <dev> survey dump`.
pub fn survey(out: &[u8]) -> Option<Survey> {
    let mut blocks: Vec<&[u8]> = Vec::new();
    let mut rest = out;
    while let Some(at) = find(rest, b"Survey data from") {
        blocks.push(rest.get(..at).unwrap_or_default());
        rest = from(rest, at.saturating_add(16));
    }
    blocks.push(rest);
    let block = blocks
        .into_iter()
        .find(|b| find(b, b"[in use]").is_some())?;
    let noise = memchr::memmem::find_iter(block, b"noise:").find_map(|at| {
        let r = from(block, at.saturating_add(6));
        let sp = r
            .iter()
            .take_while(|b| b.is_ascii_whitespace() || **b == 0x0b)
            .count();
        let v = from(r, sp);
        let sign = usize::from(v.first() == Some(&b'-'));
        let d = from(v, sign)
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        (sp > 0 && d > 0 && from(v, sign.saturating_add(d)).starts_with(b" dBm"))
            .then(|| int_of(v.get(..sign.saturating_add(d)).unwrap_or_default()))
            .flatten()
    });
    Some(Survey {
        active: survey_ms(block, b"channel active time"),
        busy: survey_ms(block, b"channel busy time"),
        rx: survey_ms(block, b"channel receive time"),
        bss_rx: survey_ms(block, b"channel BSS receive time"),
        tx: survey_ms(block, b"channel transmit time"),
        noise,
    })
}

/// "channel busy 38% in 10 s: we sent 25%, heard our devices 5%, other
/// networks 6%, other energy 2%", between two surveys.
pub fn channel_text(a: Option<&Survey>, b: Option<&Survey>) -> Option<String> {
    let (a, b) = (a?, b?);
    let act = b.active?.saturating_sub(a.active?);
    if act <= 0 {
        return None;
    }
    let pct = |x: i64| format!("{}%", fixed(dbl(x.max(0)) * 100.0 / dbl(act), 0));
    let z = |v: Option<i64>| v.unwrap_or(0);
    let busy = z(b.busy).saturating_sub(z(a.busy));
    let tx = z(b.tx).saturating_sub(z(a.tx));
    let rx = z(b.rx).saturating_sub(z(a.rx));
    let mut t = format!(
        "channel busy {} in {} s: we sent {}",
        pct(busy),
        fixed(dbl(act) / 1000.0, 0),
        pct(tx)
    );
    if let (Some(pb), Some(bb)) = (a.bss_rx, b.bss_rx) {
        let ours = bb.saturating_sub(pb);
        add(
            &mut t,
            format_args!(
                ", heard our devices {}, other networks {}",
                pct(ours),
                pct(rx.saturating_sub(ours))
            ),
        );
    } else {
        add(&mut t, format_args!(", heard {}", pct(rx)));
    }
    add(
        &mut t,
        format_args!(
            ", other energy {}",
            pct(busy.saturating_sub(rx).saturating_sub(tx))
        ),
    );
    Some(t)
}

/// A radio's TWT agreements: the driver's `twt_stats` rows
/// (`/^ *[0-9]+ *\|/`).
pub fn twt_count(stats: &[u8]) -> usize {
    lines_of(stats)
        .filter(|l| {
            let sp = l.iter().take_while(|b| **b == b' ').count();
            let r = from(l, sp);
            let d = r.iter().take_while(|b| b.is_ascii_digit()).count();
            let sp2 = from(r, d).iter().take_while(|b| **b == b' ').count();
            d > 0 && from(r, d.saturating_add(sp2)).first() == Some(&b'|')
        })
        .count()
}

/// The AP interface's ethtool counters (`/([a-z0-9_]+): ([0-9]+)/g`); a
/// value too big for ucode's int is NaN (`None`).
pub type Mu = HashMap<String, Option<i64>>;

/// [`Mu`] from `ethtool -S`, `None` when it has none.
pub fn mu_counters(out: &[u8]) -> Option<Mu> {
    let c: Mu = pairs(out, b": ", |b| {
        b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'
    })
    .into_iter()
    .map(|(k, v)| (k, int_of(&v)))
    .collect();
    (!c.is_empty()).then_some(c)
}

/// The MU/OFDMA and beamforming counters over the minute, or `None` when
/// none moved.
pub fn mu_text(a: Option<&Mu>, b: Option<&Mu>) -> Option<String> {
    let (a, b) = (a?, b?);
    let d = |k: &str| -> i64 {
        let get = |m: &Mu| m.get(k).map_or(Some(0), |v| *v);
        match (get(b), get(a)) {
            (Some(x), Some(y)) => x.saturating_sub(y).max(0),
            // NaN: max(0, NaN) is 0
            _ => 0,
        }
    };
    let sum = |ks: &[&str]| ks.iter().fold(0_i64, |n, k| n.saturating_add(d(k)));
    let dl_ofdma = sum(&[
        "dl_he_2ru_cnt",
        "dl_he_3ru_cnt",
        "dl_he_4ru_cnt",
        "dl_he_5to8ru_cnt",
        "dl_he_9to16ru_cnt",
        "dl_he_gtr16ru_cnt",
    ]);
    let dl_mimo = sum(&[
        "dl_vht_2mu_cnt",
        "dl_vht_3mu_cnt",
        "dl_vht_4mu_cnt",
        "dl_he_2mu_cnt",
        "dl_he_3mu_cnt",
        "dl_he_4mu_cnt",
    ]);
    let ul_ofdma = sum(&[
        "ul_hetrig_su_cnt",
        "ul_hetrig_2ru_cnt",
        "ul_hetrig_3ru_cnt",
        "ul_hetrig_4ru_cnt",
        "ul_hetrig_5to8ru_cnt",
        "ul_hetrig_9to16ru_cnt",
        "ul_hetrig_gtr16ru_cnt",
    ]);
    let ul_mimo = sum(&[
        "ul_hetrig_2mu_cnt",
        "ul_hetrig_3mu_cnt",
        "ul_hetrig_4mu_cnt",
    ]);
    let mu = d("tx_mu_mpdu");
    let mu_ok = d("tx_mu_successful_mpdu");
    let att = d("tx_mpdu_attempts");
    let ok = d("tx_mpdu_success");
    let ebf = d("tx_pkt_ebf_cnt");
    let fb = d("tx_beamformer_rx_feedback_all");
    if dl_ofdma == 0
        && dl_mimo == 0
        && ul_ofdma == 0
        && ul_mimo == 0
        && mu == 0
        && ebf == 0
        && fb == 0
    {
        return None;
    }
    let mut t = format!(
        "DL OFDMA {dl_ofdma} PPDUs, DL MU-MIMO {dl_mimo}, UL OFDMA {ul_ofdma} (triggered), UL MU-MIMO {ul_mimo}"
    );
    if mu != 0 {
        add(
            &mut t,
            format_args!(
                "; MU MPDUs {mu}, {}% acked",
                fixed(dbl(mu_ok) * 100.0 / dbl(mu), 0)
            ),
        );
    }
    if att != 0 {
        add(
            &mut t,
            format_args!(
                "; all MPDUs {}% acked",
                fixed(dbl(ok) * 100.0 / dbl(att), 0)
            ),
        );
    }
    add(
        &mut t,
        format_args!("; beamformed {ebf} PPDUs, {fb} feedback reports"),
    );
    Some(t)
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::indexing_slicing,
    reason = "tests"
)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn station(txp: u64, rxp: u64) -> Station {
        Station {
            mac: "02:00:00:00:02:00".into(),
            signal: Some(-27),
            inactive_time: Some(350),
            tx_packets: Some(txp),
            tx_bytes: Some(txp * 1000),
            tx_retries: Some(1),
            tx_failed: Some(0),
            rx_packets: Some(rxp),
            rx_bytes: Some(rxp * 100),
            tx_bitrate: Some(60),
            rx_bitrate: Some(1950),
        }
    }

    #[test]
    fn a_device_line() {
        let s0 = station(10, 10);
        let s1 = station(60, 40);
        let a = Counters::new(
            &s0,
            Some(&Sleep {
                dozing_ms: 100,
                dozes: Some(2),
                ..Sleep::default()
            }),
            Some((1000, 2000)),
            100.0,
        );
        let b = Counters::new(
            &s1,
            Some(&Sleep {
                dozing_ms: 600,
                dozes: Some(3),
                ..Sleep::default()
            }),
            Some((101_000, 152_000)),
            110.0,
        );
        let d = delta(&b, Some(&a)).unwrap();
        let sl = Sleep {
            dozing: Some(1),
            since_ms: Some(2500),
            dozes: Some(3),
            dozing_ms: 600,
        };
        let (level, text) = station_text(
            "phy1-ap0",
            &s1,
            Some(&d),
            &Extra {
                name: Some("laptop"),
                queued: Some(1200),
                sleep: Some(&sl),
                held: Some(3),
                fresh: false,
            },
        );
        assert_eq!(level, "info");
        assert_eq!(
            text,
            "phy1-ap0 02:00:00:00:02:00 laptop: -27 dBm, tx 50 pkts 48 KB (0 retries, 0 fail), rx 30 pkts 2 KB, idle 350 ms, 6/195 Mbit/s, queued 1.2 ms, airtime 2% tx 1% rx, asleep 5% (1 doze), dozing for 2.5 s, 3 frames held (asleep)"
        );
        let (_, fresh) = station_text(
            "phy1-ap0",
            &s0,
            None,
            &Extra {
                fresh: true,
                ..Extra::default()
            },
        );
        assert_eq!(
            fresh,
            "phy1-ap0 02:00:00:00:02:00: -27 dBm, idle 350 ms, 6/195 Mbit/s, first sample"
        );
        // counters that started over: a new device
        assert_eq!(delta(&a, Some(&b)), None);
        assert_eq!(
            trouble_of(Some(&d), &s1).as_deref(),
            Some("tx rate 6 Mbit/s")
        );
        let quiet = Delta {
            rxp: 9,
            ..Delta::default()
        };
        assert_eq!(trouble_of(Some(&quiet), &s1).as_deref(), Some("no tx"));
        let (level, t) = station_text("x", &Station::default(), Some(&quiet), &Extra::default());
        assert_eq!(level, "warn");
        assert!(t.starts_with("x : null dBm, tx 0 pkts 0 B"), "{t}");
    }

    #[test]
    fn a_device_that_doesnt_get_its_packets() {
        let d = |txp: i64, retries: i64, failed: i64| Delta {
            txp,
            retries,
            failed,
            rxp: 1,
            secs: 10.0,
            ..Delta::default()
        };
        let s = station(0, 0);
        let why = |d: Delta| trouble_of(Some(&d), &s);
        assert_eq!(why(d(10, 0, 5)).as_deref(), Some("5 failed"));
        assert_eq!(
            why(d(10, 10, 4)).as_deref(),
            Some("more retries than packets")
        );
        assert_eq!(why(d(10, 9, 4)), None);
        assert_eq!(trouble_of(None, &s), None);
        // 5% or more of them failed: a warning
        let level = |d: Delta| station_text("x", &s, Some(&d), &Extra::default()).0;
        assert_eq!(level(d(100, 0, 5)), "warn");
        assert_eq!(level(d(101, 0, 5)), "info");
    }

    #[test]
    fn a_device_that_did_next_to_nothing() {
        let d = Delta {
            rxp: 1,
            secs: 10.0,
            air: Some((400, 400)),
            asleep_ms: Some(0),
            dozes: Some(0),
            ..Delta::default()
        };
        let text = station_text("x", &station(0, 0), Some(&d), &Extra::default()).1;
        assert!(text.ends_with("6/195 Mbit/s"), "{text}");
        let slept = Delta {
            asleep_ms: Some(20_000),
            dozes: Some(2),
            ..d
        };
        let text = station_text("x", &station(0, 0), Some(&slept), &Extra::default()).1;
        assert!(text.ends_with(", asleep 100% (2 dozes)"), "{text}");
    }

    #[test]
    fn driver_and_mac80211_files() {
        assert_eq!(queued(b"target 20000us interval 100000us ecn yes\nQ depth: VO: 0 us VI: 5 us BE: 1200 us BK: 1 us\nQ limit[low/high]: VO: 1/2\n"), Some(1206));
        assert_eq!(queued(b"nothing"), None);
        // only the times count
        assert_eq!(queued(b"Q depth: VO: 7 VI: 5 us"), Some(5));
        assert_eq!(
            phy_queued(b"AC     AQL pending\nVO     0 us\ntotal  1200 us\n"),
            Some(1200)
        );
        assert_eq!(
            sleep_of(b"dozing 1\nsince_ms 2500\ndozes 7\ndozing_ms 900\nlongest_ms 80\n"),
            Some(Sleep {
                dozing: Some(1),
                since_ms: Some(2500),
                dozes: Some(7),
                dozing_ms: 900
            })
        );
        assert_eq!(sleep_of(b"dozes 7\n"), None);
        assert_eq!(
            airtime_of(b"RX: 100 us\nTX: 200 us\nWeight: 256\n"),
            Some((100, 200))
        );
        assert_eq!(airtime_of(b"RX: 100 us\n"), None);
        assert_eq!(twt_count(b"  id | flow\n  1 | x\n 12  | y\nx | z\n"), 2);
        let n = names(b"1795 AA:BB:CC:DD:EE:FF 192.168.1.5 laptop *\n1795 11:22:33:44:55:66 192.168.1.6 * *\n");
        assert_eq!(
            n.get("aa:bb:cc:dd:ee:ff").map(String::as_str),
            Some("laptop")
        );
        assert_eq!(
            n.get("11:22:33:44:55:66").map(String::as_str),
            Some("192.168.1.6")
        );
        assert_eq!(band(5180.0), "5 GHz");
        assert_eq!(band(2437.0), "2.4 GHz");
        assert_eq!(band(5955.0), "6 GHz");
    }

    #[test]
    fn channel_use() {
        let one = b"Survey data from phy1-ap0\n\tfrequency:\t\t\t5180 MHz [in use]\n\tnoise:\t\t\t\t-92 dBm\n\tchannel active time:\t\t1000 ms\n\tchannel busy time:\t\t100 ms\n\tchannel receive time:\t\t50 ms\n\tchannel BSS receive time:\t20 ms\n\tchannel transmit time:\t\t30 ms\nSurvey data from phy1-ap0\n\tfrequency:\t\t\t5200 MHz\n";
        let two = b"Survey data from phy1-ap0\n\tfrequency:\t\t\t5180 MHz [in use]\n\tnoise:\t\t\t\t-92 dBm\n\tchannel active time:\t\t11000 ms\n\tchannel busy time:\t\t3900 ms\n\tchannel receive time:\t\t1050 ms\n\tchannel BSS receive time:\t520 ms\n\tchannel transmit time:\t\t2530 ms\n";
        let a = survey(one).unwrap();
        assert_eq!(a.noise, Some(-92));
        let b = survey(two).unwrap();
        assert_eq!(
            channel_text(Some(&a), Some(&b)).as_deref(),
            Some(
                "channel busy 38% in 10 s: we sent 25%, heard our devices 5%, other networks 5%, other energy 3%"
            )
        );
        assert_eq!(channel_text(Some(&b), Some(&a)), None);
        assert_eq!(survey(b"Survey data from x\n\tfrequency: 1 MHz\n"), None);
    }

    #[test]
    fn mu_counters_over_a_minute() {
        let a = mu_counters(b"NIC statistics:\n     dl_he_2ru_cnt: 10\n     tx_mu_mpdu: 100\n     tx_mu_successful_mpdu: 90\n     tx_mpdu_attempts: 1000\n     tx_mpdu_success: 900\n").unwrap();
        let b = mu_counters(b"     dl_he_2ru_cnt: 15\n     ul_hetrig_2mu_cnt: 2\n     tx_mu_mpdu: 200\n     tx_mu_successful_mpdu: 170\n     tx_mpdu_attempts: 2000\n     tx_mpdu_success: 1950\n     tx_pkt_ebf_cnt: 4\n").unwrap();
        assert_eq!(
            mu_text(Some(&a), Some(&b)).as_deref(),
            Some(
                "DL OFDMA 5 PPDUs, DL MU-MIMO 0, UL OFDMA 0 (triggered), UL MU-MIMO 2; MU MPDUs 100, 80% acked; all MPDUs 105% acked; beamformed 4 PPDUs, 0 feedback reports"
            )
        );
        assert_eq!(mu_text(Some(&a), Some(&a)), None);
        // beamforming alone; a counter ucode couldn't hold counts as still
        let c = mu_counters(b"tx_pkt_ebf_cnt: 9\ndl_he_2mu_cnt: 99999999999999999999\n").unwrap();
        assert_eq!(
            mu_text(Some(&a), Some(&c)).as_deref(),
            Some(
                "DL OFDMA 0 PPDUs, DL MU-MIMO 0, UL OFDMA 0 (triggered), UL MU-MIMO 0; beamformed 9 PPDUs, 0 feedback reports"
            )
        );
        assert_eq!(mu_counters(b"Settings for x:"), None);
    }

    proptest! {
        #[test]
        fn file_parsers_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..300)) {
            let _ = queued(&bytes);
            let _ = phy_queued(&bytes);
            let _ = sleep_of(&bytes);
            let _ = airtime_of(&bytes);
            let _ = twt_count(&bytes);
            let _ = names(&bytes);
            let s = survey(&bytes);
            let _ = channel_text(s.as_ref(), s.as_ref());
            let m = mu_counters(&bytes);
            let _ = mu_text(m.as_ref(), m.as_ref());
        }
    }
}
