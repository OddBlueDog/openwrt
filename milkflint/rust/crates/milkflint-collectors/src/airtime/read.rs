//! The readers of the driver's files, and of a radio's channel and a
//! device's link as nl80211 gives them, without input or output:
//! `airtime-read.uc`, ported.

use milkflint_core::uc::truthy;
use serde_json::Value;

use super::num::{Num, digits, uc_text};
use super::policy::FAILED_SENDS;

// ---- the driver's counters ------------------------------------------------

/// The MilkFlint mt76's `tx_attempts`: frames sent once, twice, 3-4, 5-8
/// and 9+ times, and never answered (`null`: no such line).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Attempts {
    /// `1`.
    pub one: Num,
    /// `2`.
    pub two: Num,
    /// `3-4`.
    pub three_four: Num,
    /// `5-8`.
    pub five_eight: Num,
    /// `9+`.
    pub nine_plus: Num,
    /// `failed`.
    pub failed: Num,
}

impl Attempts {
    /// Sets the counter of a line's name.
    pub fn set(&mut self, name: &str, n: Num) {
        match name {
            "1" => self.one = n,
            "2" => self.two = n,
            "3-4" => self.three_four = n,
            "5-8" => self.five_eight = n,
            "9+" => self.nine_plus = n,
            "failed" => self.failed = n,
            _ => {}
        }
    }

    /// From a test's JSON object (`{ "1": 6263, "3-4": 1, ... }`).
    pub fn from_json(v: &Value) -> Self {
        let mut a = Self::default();
        if let Value::Object(m) = v {
            for (k, n) in m {
                a.set(k, Num::of(n));
            }
        }
        a
    }
}

/// The transmissions behind two readings of [`Attempts`] (the ranges count
/// as their middle).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Delta {
    /// Transmissions.
    pub sends: Num,
    /// Frames through.
    pub delivered: Num,
    /// Frames given up on.
    pub failed: Num,
}

/// What happened between readings `a` and `b`.
///
/// `None` when the counters started over, or when no frame was counted
/// (with Wireless Ethernet Dispatch attached the driver reads no frame's
/// tries and only `failed` moves: judged as without the counters, rather
/// than every frame failed).
pub fn attempts_delta(a: Option<&Attempts>, b: &Attempts) -> Option<Delta> {
    let a = a.copied().unwrap_or_default();
    let tries = [
        (b.one, a.one, Num::Int(1)),
        (b.two, a.two, Num::Int(2)),
        (b.three_four, a.three_four, Num::Dbl(3.5)),
        (b.five_eight, a.five_eight, Num::Dbl(6.5)),
        (b.nine_plus, a.nine_plus, Num::Int(FAILED_SENDS)),
    ];
    let mut frames = Num::ZERO;
    let mut sends = Num::ZERO;
    for (now, then, n) in tries {
        let d = now.or(Num::ZERO).minus(then.or(Num::ZERO));
        if d.lt(Num::ZERO) {
            return None;
        }
        frames = frames.plus(d);
        sends = sends.plus(d.times(n));
    }
    let failed = b.failed.or(Num::ZERO).minus(a.failed.or(Num::ZERO));
    if failed.lt(Num::ZERO) || frames.same(Num::ZERO) {
        return None;
    }
    Some(Delta {
        sends,
        delivered: Num::ZERO.max(frames.minus(failed)),
        failed,
    })
}

// ---- the driver's files ---------------------------------------------------

/// ucode's `int()` of digits: NaN past 64 bits.
fn int_of(s: &str) -> Num {
    s.parse::<i64>().map_or(Num::Dbl(f64::NAN), Num::Int)
}

/// hostapd's ubus object of an access point (`hostapd.phy1-ap0`): its
/// interface.
pub fn ap_dev(obj: &str) -> Option<&str> {
    obj.strip_prefix("hostapd.").filter(|d| !d.is_empty())
}

/// `tx_attempts`: a line a count, `<tries> <frames>` (`1 6263`, `3-4 1`,
/// `failed 0`); `None` without the file (or with an empty one).
pub fn attempts(text: Option<&str>) -> Option<Attempts> {
    let text = text.filter(|t| !t.is_empty())?;
    let mut out = Attempts::default();
    for line in text.split('\n') {
        let Some(sp) = line.find(' ').filter(|&i| i >= 1) else {
            continue;
        };
        let (name, rest) = line.split_at(sp);
        let count = rest.get(1..).unwrap_or_default();
        if digits(count) {
            out.set(name, int_of(count));
        }
    }
    Some(out)
}

/// `ps` (the firmware's power-save reports): its `dozing_ms <n>`, how long
/// the device has dozed so far; `null` without it.
pub fn dozed(text: Option<&str>) -> Num {
    const KEY: &str = "dozing_ms ";
    let text = text.unwrap_or_default();
    let Some(at) = text.find(KEY) else {
        return Num::Null;
    };
    let rest = text.get(at.saturating_add(KEY.len())..).unwrap_or_default();
    let n = rest.split('\n').next().unwrap_or_default();
    if digits(n) { int_of(n) } else { Num::Null }
}

/// The lines each idle TID of best effort and background starts with.
const IDLE: [&str; 8] = [
    "\n0 2 0 0 ",
    "\n1 3 0 0 ",
    "\n2 3 0 0 ",
    "\n3 2 0 0 ",
    "\n8 2 0 0 ",
    "\n9 3 0 0 ",
    "\n10 3 0 0 ",
    "\n11 2 0 0 ",
];

/// `aqm`: whether best effort or background (ACs 2 and 3) has packets
/// waiting.
///
/// mac80211's queues for the device: after the heading, a line a TID,
/// `<tid> <ac> <backlog-bytes> <backlog-packets> ...`. Nearly always
/// nothing waits, which the eight idle lines say without taking the file
/// apart.
pub fn backlog(text: Option<&str>) -> bool {
    let text = text.unwrap_or_default();
    if IDLE.iter().all(|l| text.contains(l)) {
        return false;
    }
    text.split('\n').skip(1).any(|line| {
        let mut f = line.split(' ');
        let (tid, ac, bytes, packets) = (f.next(), f.next(), f.next(), f.next());
        matches!(ac, Some("2" | "3"))
            && packets != Some("0")
            && tid.is_some_and(digits)
            && bytes.is_some_and(digits)
            && packets.is_some_and(digits)
    })
}

/// What the driver says of a device's pacing (`tx_pace`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Pace {
    /// The share it has, thousandths.
    pub share: Num,
    /// For how many us its traffic has been held back so far.
    pub held: Num,
}

impl Pace {
    /// From a test's JSON object (`{ "share": 250, "held": 0 }`).
    pub fn from_json(v: &Value) -> Self {
        Self {
            share: Num::field(v, "share"),
            held: Num::field(v, "held"),
        }
    }
}

/// `tx_pace`: `<share> <..> <..> <held us> ...`; `None` without the file or
/// its four numbers.
pub fn pace(text: Option<&str>) -> Option<Pace> {
    let text = text.filter(|t| !t.is_empty())?;
    let first = text.split('\n').next().unwrap_or_default();
    let mut fields = first.split(' ');
    let share = fields.next()?;
    let (second, third) = (fields.next()?, fields.next()?);
    let held = fields.next()?;
    (digits(share) && digits(second) && digits(third) && digits(held)).then(|| Pace {
        share: int_of(share),
        held: int_of(held),
    })
}

/// The radio's own AQL limits per AC (`aql_txq_limit`), `[VO, VI, BE, BK]`:
/// each `[low, high]`, as `/(VO|VI|BE|BK)[ \t]+([0-9]+)[ \t]+([0-9]+)/g`
/// finds them (a later one wins).
pub fn aql_limits(text: &str) -> [Option<[Num; 2]>; 4] {
    let mut out = [None; 4];
    let b = text.as_bytes();
    let blanks = |mut i: usize| {
        let from = i;
        while matches!(b.get(i), Some(b' ' | b'\t')) {
            i = i.saturating_add(1);
        }
        (i > from).then_some(i)
    };
    let number = |mut i: usize| {
        let from = i;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i = i.saturating_add(1);
        }
        (i > from).then(|| (text.get(from..i).map_or(Num::Dbl(f64::NAN), int_of), i))
    };
    let mut i = 0;
    while i < b.len() {
        let ac = match b.get(i..i.saturating_add(2)) {
            Some(b"VO") => Some(0),
            Some(b"VI") => Some(1),
            Some(b"BE") => Some(2),
            Some(b"BK") => Some(3),
            _ => None,
        };
        let found = ac.and_then(|slot| {
            let j = blanks(i.saturating_add(2))?;
            let (low, j) = number(j)?;
            let j = blanks(j)?;
            let (high, j) = number(j)?;
            Some((slot, [low, high], j))
        });
        match found {
            Some((slot, limits, end)) => {
                if let Some(slot) = out.get_mut(slot) {
                    *slot = Some(limits);
                }
                i = end;
            }
            None => i = i.saturating_add(1),
        }
    }
    out
}

// ---- the radio's channel and a device's link ------------------------------

/// The channel number of a frequency (MHz).
pub fn channel_of(mhz: Num) -> Num {
    if mhz.same(Num::Int(2484)) {
        return Num::Int(14);
    }
    let off = if mhz.lt(Num::Int(2484)) {
        mhz.minus(Num::Int(2407))
    } else if mhz.lt(Num::Int(5950)) {
        mhz.minus(Num::Int(5000))
    } else {
        mhz.minus(Num::Int(5950))
    };
    off.over(Num::Int(5)).trunc()
}

/// nl80211's channel width (`enum nl80211_chan_width`, as ucode's text of
/// it) in MHz; 20 for the narrower ones and anything else.
pub fn width_mhz(channel_width: &Value) -> i64 {
    match uc_text(channel_width).as_str() {
        "2" => 40,
        "3" | "4" => 80,
        "5" => 160,
        "13" => 320,
        _ => 20,
    }
}

/// The 20 MHz channels a radio's channel takes up, lowest first, and its
/// width (MHz). `channel_width` and `center_freq1`: what nl80211 says of
/// one of its interfaces; `freq`: the primary channel's.
pub fn block_of(channel_width: &Value, center_freq1: Num, freq: Num) -> (i64, Vec<Num>) {
    let width = width_mhz(channel_width);
    let center = if width > 20 && center_freq1.truthy() {
        center_freq1
    } else {
        freq
    };
    let half = Num::Int(width).over(Num::Int(2));
    let first = center.minus(half).plus(Num::Int(10));
    let last = center.plus(half).minus(Num::Int(10));
    // (as ucode's `for (f = first; f <= last; f += 20)`, at most its 16 steps)
    let mut channels = Vec::with_capacity(16);
    let mut f = first;
    while f.le(last) && channels.len() < 16 {
        channels.push(channel_of(f));
        f = f.plus(Num::Int(20));
    }
    (width, channels)
}

/// A rate as nl80211 gives it (or a test does).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rate {
    /// 100 kbit/s.
    pub bitrate32: Num,
    /// 100 kbit/s, 16 bits.
    pub bitrate: Num,
    /// 20, 40, 80, 160 or 320.
    pub mhz: i64,
    /// 802.11n's MCS.
    pub mcs: Value,
    /// 802.11ac's.
    pub vht_mcs: Value,
    /// ...
    pub vht_nss: Value,
    /// 802.11ax's.
    pub he_mcs: Value,
    /// ...
    pub he_nss: Value,
    /// 802.11be's.
    pub eht_mcs: Value,
    /// ...
    pub eht_nss: Value,
}

impl Rate {
    /// From a JSON object as ucode's nl80211 module gives it.
    pub fn from_json(v: &Value) -> Self {
        let flag = |k: &str| v.get(k).is_some_and(truthy);
        let mhz = if flag("width_320") {
            320
        } else if flag("width_160") || flag("width_80p80") {
            160
        } else if flag("width_80") {
            80
        } else if flag("width_40") {
            40
        } else {
            20
        };
        let pass = |k: &str| v.get(k).cloned().unwrap_or(Value::Null);
        Self {
            bitrate32: Num::field(v, "bitrate32"),
            bitrate: Num::field(v, "bitrate"),
            mhz,
            mcs: pass("mcs"),
            vht_mcs: pass("vht_mcs"),
            vht_nss: pass("vht_nss"),
            he_mcs: pass("he_mcs"),
            he_nss: pass("he_nss"),
            eht_mcs: pass("eht_mcs"),
            eht_nss: pass("eht_nss"),
        }
    }

    /// Mbit/s: `(bitrate32 ?? bitrate ?? 0) / 10.0`.
    pub fn mbit(r: Option<&Self>) -> Num {
        r.map_or(Num::ZERO, |r| r.bitrate32.or(r.bitrate).or(Num::ZERO))
            .over(Num::Dbl(10.0))
    }
}

/// A rate in the shape iwinfo's station list has: kbit/s, MHz, and which
/// of 802.11n/ac/ax/be it is with its MCS and streams.
#[derive(Debug, Clone, PartialEq)]
pub struct Phy {
    /// kbit/s.
    pub rate: Num,
    /// MHz.
    pub mhz: i64,
    /// `eht`, `he`, `vht` or `ht`, its MCS and streams.
    pub kind: Option<(&'static str, Value, Value)>,
}

/// A rate's [`Phy`], `None` without one.
pub fn phy_of(r: Option<&Rate>) -> Option<Phy> {
    let r = r?;
    let rate = r.bitrate32.or(r.bitrate).or(Num::ZERO).times(Num::Int(100));
    if !rate.truthy() {
        return None;
    }
    let kind = if !r.eht_mcs.is_null() {
        Some(("eht", r.eht_mcs.clone(), r.eht_nss.clone()))
    } else if !r.he_mcs.is_null() {
        Some(("he", r.he_mcs.clone(), r.he_nss.clone()))
    } else if !r.vht_mcs.is_null() {
        Some(("vht", r.vht_mcs.clone(), r.vht_nss.clone()))
    } else if !r.mcs.is_null() {
        // 802.11n numbers its rates 0-31: eight to a stream
        let nss = Num::of(&r.mcs).over(Num::Int(8)).trunc().plus(Num::Int(1));
        Some(("ht", r.mcs.clone(), nss.to_value()))
    } else {
        None
    };
    Some(Phy {
        rate,
        mhz: r.mhz,
        kind,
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
    use super::*;
    use proptest::prelude::*;
    use serde_json::{Map, json};

    #[test]
    fn counters_between_readings() {
        let a = |one, two, three, five, nine, failed| Attempts {
            one: Num::Int(one),
            two: Num::Int(two),
            three_four: Num::Int(three),
            five_eight: Num::Int(five),
            nine_plus: Num::Int(nine),
            failed: Num::Int(failed),
        };
        let d = attempts_delta(None, &a(10, 0, 2, 0, 1, 1)).unwrap();
        assert_eq!(
            (d.sends, d.delivered, d.failed),
            (Num::Dbl(29.0), Num::Int(12), Num::Int(1))
        );
        // started over
        assert_eq!(
            attempts_delta(Some(&a(10, 0, 0, 0, 0, 0)), &a(9, 0, 0, 0, 0, 0)),
            None
        );
        assert_eq!(
            attempts_delta(Some(&a(0, 0, 0, 0, 0, 5)), &a(1, 0, 0, 0, 0, 4)),
            None
        );
        // counted no frame (WED): judged as without the counters
        assert_eq!(
            attempts_delta(Some(&a(0, 0, 0, 0, 0, 0)), &a(0, 0, 0, 0, 0, 7)),
            None
        );
        // all failed: none delivered
        let d = attempts_delta(None, &a(0, 0, 0, 0, 2, 3)).unwrap();
        assert_eq!(d.delivered, Num::ZERO);
    }

    /// airtime.sh's: the readers on the driver's files, against what the
    /// patterns they replace answered (ucode, in the VM: 48 cases).
    #[test]
    fn the_readers_answer_as_the_patterns_did() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("testdata/readers.json")).unwrap();
        assert_eq!(cases.len(), 48);
        let mut seen = std::collections::BTreeSet::new();
        for c in &cases {
            let input = c["input"].as_str();
            let got = match c["reader"].as_str().unwrap() {
                "attempts" => attempts(input).map_or(Value::Null, |a| {
                    let mut m = Map::new();
                    for (k, n) in [
                        ("1", a.one),
                        ("2", a.two),
                        ("3-4", a.three_four),
                        ("5-8", a.five_eight),
                        ("9+", a.nine_plus),
                        ("failed", a.failed),
                    ] {
                        if !n.is_null() {
                            let _ = m.insert(k.to_owned(), n.to_value());
                        }
                    }
                    Value::Object(m)
                }),
                "dozed" => dozed(input).to_value(),
                "backlog" => json!(backlog(input)),
                "pace" => pace(input).map_or(
                    Value::Null,
                    |p| json!({ "share": p.share.to_value(), "held": p.held.to_value() }),
                ),
                "ap_dev" => ap_dev(input.unwrap_or_default()).map_or(Value::Null, |d| json!(d)),
                other => panic!("{other}"),
            };
            assert_eq!(got, c["want"], "{} on {:?}", c["reader"], c["input"]);
            let _ = seen.insert(format!("{} {}", c["reader"].as_str().unwrap(), c["want"]));
        }
        // each answer worth telling apart was among them
        for need in [
            "backlog true",
            "backlog false",
            "pace null",
            "dozed null",
            "attempts null",
            "ap_dev null",
            "ap_dev \"phy1-ap0\"",
            "dozed 6875060",
        ] {
            assert!(seen.contains(need), "{need}");
        }
    }

    #[test]
    fn the_radios_aql_limits() {
        let vm = "AC\tAQL limit low\tAQL limit high\nVO\t5000\t\t12000\nVI\t5000\t\t12000\nBE\t2500\t\t5000\nBK\t5000\t\t12000\nBC/MC\t50000\n";
        let i = |lo: i64, hi: i64| Some([Num::Int(lo), Num::Int(hi)]);
        assert_eq!(
            aql_limits(vm),
            [
                i(5000, 12000),
                i(5000, 12000),
                i(2500, 5000),
                i(5000, 12000)
            ]
        );
        // anywhere in the text, a later one winning; nothing but blanks
        // between; a number past 64 bits is NaN
        let l = aql_limits("xBE 1 2 BE  3\t4\nBK 5 x 6\nVO 1 99999999999999999999");
        assert_eq!(l[2], Some([Num::Int(3), Num::Int(4)]));
        assert_eq!(l[3], None);
        assert!(l[0].is_some_and(|[_, h]| h.f().is_nan()));
        assert_eq!(aql_limits(""), [None; 4]);
        assert_eq!(aql_limits("BE"), [None; 4]);
        assert_eq!(aql_limits("BE 1"), [None; 4]);
    }

    #[test]
    fn channels_and_rates() {
        assert_eq!(channel_of(Num::Int(2412)), Num::Int(1));
        assert_eq!(channel_of(Num::Int(2484)), Num::Int(14));
        assert_eq!(channel_of(Num::Int(5180)), Num::Int(36));
        assert_eq!(channel_of(Num::Int(5955)), Num::Int(1));
        assert_eq!(channel_of(Num::Dbl(5180.0)), Num::Int(36));
        // 160 MHz around 5250 MHz is channels 36 to 64
        let (w, ch) = block_of(&json!(5), Num::Int(5250), Num::Int(5180));
        assert_eq!(w, 160);
        assert_eq!(
            ch.iter().map(|c| c.int_or_zero()).collect::<Vec<_>>(),
            [36, 40, 44, 48, 52, 56, 60, 64]
        );
        // the widths ucode names, as text too; anything else 20
        for (v, mhz) in [
            (json!(0), 20),
            (json!(1), 20),
            (json!(2), 40),
            (json!(3), 80),
            (json!(4), 80),
            (json!("5"), 160),
            (json!(5.0), 160),
            (json!(13), 320),
            (json!(9), 20),
            (json!(null), 20),
            (json!("05"), 20),
        ] {
            assert_eq!(width_mhz(&v), mhz, "{v}");
        }
        // no centre: around the primary channel
        assert_eq!(
            block_of(&json!(2), Num::ZERO, Num::Int(5180)).1,
            [Num::Int(34), Num::Int(38)]
        );
        // an absurd centre can't loop for ever
        assert_eq!(
            block_of(&json!(13), Num::Dbl(1e300), Num::Int(5180))
                .1
                .len(),
            16
        );
        // a link in detail
        let he = Rate::from_json(
            &json!({ "bitrate": 12009, "bitrate32": 12009, "he_mcs": 11, "he_nss": 2, "width_80": true }),
        );
        let p = phy_of(Some(&he)).unwrap();
        assert_eq!(
            (p.rate, p.mhz, p.kind.as_ref().map(|k| k.0)),
            (Num::Int(1_200_900), 80, Some("he"))
        );
        let ht = Rate::from_json(&json!({ "bitrate": 1300, "mcs": 15, "width_40": true }));
        assert_eq!(
            phy_of(Some(&ht)).unwrap().kind,
            Some(("ht", json!(15), json!(2)))
        );
        assert_eq!(phy_of(Some(&Rate::from_json(&json!({ "mcs": 3 })))), None);
        assert_eq!(phy_of(None), None);
        let eht = Rate::from_json(
            &json!({ "bitrate32": 28820, "eht_mcs": 13, "width_160": 1, "width_320": true }),
        );
        assert_eq!(phy_of(Some(&eht)).unwrap().mhz, 320);
        // an old rate, of none of the four
        let ofdm = phy_of(Some(&Rate::from_json(&json!({ "bitrate": 540 })))).unwrap();
        assert_eq!((ofdm.rate, ofdm.kind), (Num::Int(54_000), None));
        assert_eq!(Rate::mbit(Some(&he)), Num::Dbl(1200.9));
        assert_eq!(Rate::mbit(None), Num::Dbl(0.0));
    }

    proptest! {
        #[test]
        fn readers_never_panic(text in "\\PC{0,200}", bytes in prop::collection::vec(prop_oneof![Just(b' '), Just(b'\n'), Just(b'\t'), b'0'..=b'9', Just(b'B'), Just(b'E'), Just(b'K'), Just(b'V'), Just(b'O'), Just(b'I')], 0..200)) {
            let lined = String::from_utf8_lossy(&bytes).into_owned();
            for t in [text.as_str(), lined.as_str()] {
                let _ = attempts(Some(t));
                let _ = dozed(Some(t));
                let _ = backlog(Some(t));
                let _ = pace(Some(t));
                let _ = aql_limits(t);
                let _ = ap_dev(t);
            }
        }

        #[test]
        fn attempts_read_back(counts in prop::array::uniform6(0..i64::MAX)) {
            let names = ["1", "2", "3-4", "5-8", "9+", "failed"];
            let text = names.iter().zip(counts).fold(String::new(), |t, (n, c)| t + &format!("{n} {c}\n"));
            let a = attempts(Some(&text)).unwrap();
            prop_assert_eq!([a.one, a.two, a.three_four, a.five_eight, a.nine_plus, a.failed], counts.map(Num::Int));
        }
    }
}
