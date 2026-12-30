//! The airtime policy, without input or output: `airtime-policy.uc`,
//! ported.
//!
//! The router's own airtime fairness gives every busy device an equal share
//! of the air, however slow its link. A device at the edge of range then
//! takes as long on the air as one in the same room, for a hundredth of the
//! data, and a device that has stopped answering takes it for nothing. This
//! policy looks at what each device's link is worth (the rate the router
//! sends to it at, times the share of its frames that get through) and
//! gives the poor ones less:
//!
//! - `full`: at or above the band's good-link rate (60 Mbit/s on 5 and
//!   6 GHz, 15 on 2.4, unless set otherwise): a full share;
//! - `slow`: below that, a share that shrinks with the square root of the
//!   useful rate; below the very slow rate (30 and 8 Mbit/s) it is paced;
//! - `weak`: below the weak rate (12 and 4 Mbit/s): the same curve down to
//!   a floor, a frame or two queued in the radio, fewer tries per frame;
//! - `lost`: frames keep failing with none through while it's awake: the
//!   smallest share, one frame in the radio, sent twice.
//!
//! A lower rate is believed only once frames went through at it in two
//! seconds close together (a phone that stopped listening comes back at
//! whatever rate the radio fell back to), and a second with nothing through
//! leaves the delivery share alone. Where the driver can pace (the MilkFlint
//! mt76's `tx_pace`), paced devices are held to their class's airtime goal
//! (17%, 12%, 5%), or, with a band's shares worked out as it goes
//! ([`auto_pace`]), to a share by their rate against the others wanting the
//! air.

use serde_json::{Map, Value};

use super::num::{Num, int_to_f64, trunc_to_i64, uc_text};

/// mac80211's default airtime weight.
pub const WEIGHT_FULL: i64 = 256;
/// A weak device's smallest share.
pub const WEIGHT_FLOOR: i64 = 48;
/// A device not answering.
pub const WEIGHT_LOST: i64 = 32;
/// AQL limits for best effort and background, us of air queued in the
/// radio (`[low, high]`): a frame or two at a weak device's rates.
pub const AQL_WEAK: [i64; 2] = [1500, 2500];
/// ... and one for a device not answering.
pub const AQL_LOST: [i64; 2] = [500, 500];
/// Times a frame is sent before it's given up on (0: the driver's own).
pub const TRIES_WEAK: i64 = 6;
/// ... for a device not answering.
pub const TRIES_LOST: i64 = 2;

/// How much of the previous seconds the delivery share keeps.
const KEEP: f64 = 0.6;
/// A second counts for the delivery share with this many frames sent.
const MIN_SENDS: f64 = 4.0;
/// A lower rate is believed from seconds with this many frames through,
/// two of them no more than [`LOW_WITHIN`] seconds apart.
const MIN_FRAMES: f64 = 8.0;
const LOW_WITHIN: i64 = 3;
/// A step down in class needs this many seconds in a row, a step up this.
const DOWN_AFTER: i64 = 2;
const UP_AFTER: i64 = 3;
/// Within a class, a new weight step waits this many seconds.
const WEIGHT_AFTER: i64 = 3;
/// Lost after this many failed frames with none through.
const LOST_FAILED: f64 = 3.0;
/// What a frame sent 9 or more times, or given up on, counts as.
pub(super) const FAILED_SENDS: i64 = 12;
/// Weights are set in steps, so that a small change of rate changes
/// nothing.
const STEPS: [i64; 11] = [256, 224, 192, 160, 128, 112, 96, 80, 64, 48, 32];

/// Auto: paced from where the share beside one good link would be under
/// four fifths of an even split.
const GATE: f64 = 2.0 / 3.0;
/// Auto: a device that isn't paced wants the air with traffic waiting or
/// this much of the last second; those taking less never leave more than
/// [`LIGHT_MAX`] to the others.
const BUSY_AIR: f64 = 0.05;
const LIGHT_MAX: f64 = 0.5;
/// Auto: the trim's rules (see [`auto_pace`]).
const TRIM_HELD: f64 = 0.5;
const TRIM_BAND: f64 = 0.1;
const TRIM_GAIN: f64 = 0.5;
const TRIM_MIN: f64 = 0.5;
const TRIM_MAX: f64 = 1.25;

/// A Wi-Fi band.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Band {
    /// 2.4 GHz.
    G2,
    /// 5 GHz.
    G5,
    /// 6 GHz.
    G6,
}

impl Band {
    /// All three, in the order the settings name them.
    pub const ALL: [Self; 3] = [Self::G2, Self::G5, Self::G6];

    /// `2g`, `5g`, `6g`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::G2 => "2g",
            Self::G5 => "5g",
            Self::G6 => "6g",
        }
    }

    /// Its place in [`Self::ALL`].
    pub const fn index(self) -> usize {
        match self {
            Self::G2 => 0,
            Self::G5 => 1,
            Self::G6 => 2,
        }
    }

    /// Useful rate (Mbit/s) of a good link.
    const fn full(self) -> i64 {
        match self {
            Self::G2 => 15,
            Self::G5 | Self::G6 => 60,
        }
    }

    /// ... below which a slow link is paced.
    const fn pace(self) -> i64 {
        match self {
            Self::G2 => 8,
            Self::G5 | Self::G6 => 30,
        }
    }

    /// ... of a weak link.
    const fn weak(self) -> i64 {
        match self {
            Self::G2 => 4,
            Self::G5 | Self::G6 => 12,
        }
    }
}

/// The band of a frequency (MHz).
pub fn band_of(freq: Num) -> Band {
    if freq.gt(Num::Int(5925)) {
        Band::G6
    } else if freq.gt(Num::Int(4900)) {
        Band::G5
    } else {
        Band::G2
    }
}

/// The strengths of the auto shares.
const STRENGTHS: [(&str, f64); 3] = [("gentle", 0.5), ("balanced", 1.0), ("strict", 1.5)];

/// A band's settings as the policy uses them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    /// Useful rates, Mbit/s: a good link from `full`, a slow one paced
    /// below `pace`, a weak one below `weak`.
    pub full: Num,
    /// See `full`.
    pub pace: Num,
    /// See `full`.
    pub weak: Num,
    /// Airtime goals, percent.
    pub goal_slow: Num,
    /// See `goal_slow`.
    pub goal_weak: Num,
    /// See `goal_slow`.
    pub goal_lost: Num,
    /// The auto shares' strength by name (`None`: the goals).
    pub auto: Option<&'static str>,
    /// ... and as a number.
    pub strength: Option<f64>,
}

/// The rate below which a slow link is paced in auto, Mbit/s to one place,
/// and not below the weak rate.
pub fn auto_pace_rate(full: Num, weak: Num, strength: f64) -> Num {
    // (ucode multiplies, then adds: two roundings, no fused multiply-add)
    let tenths = full.f() * GATE.powf(1.0 / strength) * 10.0;
    let r = trunc_to_i64(tenths + 0.5);
    Num::Dbl(int_to_f64(r) / 10.0).max(weak)
}

/// `^[0-9]+(\.[0-9]+)?$`.
fn rate_text(s: &str) -> bool {
    let (whole, frac) = s.split_once('.').unwrap_or((s, "0"));
    let digits = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    digits(whole) && digits(frac)
}

/// A setting that is a number in its range, or `def`.
fn setting(
    raw: Option<&Map<String, Value>>,
    band: Band,
    name: &str,
    lo: i64,
    hi: i64,
    def: i64,
) -> Num {
    let key = format!("airtime_{}_{name}", band.name());
    let Some(v) = raw.and_then(|r| r.get(&key)).filter(|v| !v.is_null()) else {
        return Num::Int(def);
    };
    if !rate_text(&uc_text(v)) {
        return Num::Int(def);
    }
    let n = Num::of(v);
    if n.ge(Num::Int(lo)) && n.le(Num::Int(hi)) {
        n
    } else {
        Num::Int(def)
    }
}

/// A band's settings from `milkflint.wifi`.
///
/// Those are `airtime_<band>_full`, `_pace`, `_weak`, `_goal_slow`,
/// `_goal_weak`, `_goal_lost` and `_auto`. A rate or goal that isn't a number in its range is the default; rates
/// out of order (weak <= pace <= full; with auto weak <= full) are all
/// three the defaults; with auto, `pace` is where pacing starts by the
/// gate, the pace setting unused.
pub fn settings_of(raw: Option<&Map<String, Value>>, band: Band) -> Settings {
    let mut full = setting(raw, band, "full", 1, 10000, band.full());
    let mut pace = setting(raw, band, "pace", 1, 10000, band.pace());
    let mut weak = setting(raw, band, "weak", 1, 10000, band.weak());
    let key = format!("airtime_{}_auto", band.name());
    let named = match raw.and_then(|r| r.get(&key)) {
        Some(Value::String(s)) => STRENGTHS.iter().find(|(n, _)| n == s).copied(),
        _ => None,
    };
    let reset = if named.is_none() {
        weak.gt(pace) || pace.gt(full)
    } else {
        weak.gt(full)
    };
    if reset {
        full = Num::Int(band.full());
        pace = Num::Int(band.pace());
        weak = Num::Int(band.weak());
    }
    if let Some((_, strength)) = named {
        pace = auto_pace_rate(full, weak, strength);
    }
    Settings {
        full,
        pace,
        weak,
        goal_slow: setting(raw, band, "goal_slow", 1, 100, 17),
        goal_weak: setting(raw, band, "goal_weak", 1, 100, 12),
        goal_lost: setting(raw, band, "goal_lost", 1, 100, 5),
        auto: named.map(|(n, _)| n),
        strength: named.map(|(_, s)| s),
    }
}

/// A device's class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// A good link.
    Full,
    /// A slow one.
    Slow,
    /// A weak one.
    Weak,
    /// Not answering.
    Lost,
}

impl Class {
    /// Its name in the state.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Slow => "slow",
            Self::Weak => "weak",
            Self::Lost => "lost",
        }
    }

    const fn rank(self) -> u8 {
        match self {
            Self::Full => 3,
            Self::Slow => 2,
            Self::Weak => 1,
            Self::Lost => 0,
        }
    }
}

/// The weight for a useful rate: the square-root curve, in steps (`full`:
/// the band's good-link rate).
pub fn weight_for(useful: f64, full: Num) -> i64 {
    if useful >= full.f() {
        return WEIGHT_FULL;
    }
    let target = useful * int_to_f64(WEIGHT_FULL) * int_to_f64(WEIGHT_FULL);
    for s in STEPS {
        if int_to_f64(s.saturating_mul(s)) * full.f() <= target {
            return s.max(WEIGHT_FLOOR);
        }
    }
    WEIGHT_FLOOR
}

fn class_for(useful: f64, cfg: &Settings) -> Class {
    if useful >= cfg.full.f() {
        Class::Full
    } else if useful < cfg.weak.f() {
        Class::Weak
    } else {
        Class::Slow
    }
}

/// A second's figures of a device.
#[derive(Debug, Clone, Copy, Default)]
pub struct Figures {
    /// Mbit/s the router sends to it at (0 when not known yet).
    pub rate: Num,
    /// Transmissions of its frames, repeats included.
    pub sends: f64,
    /// Frames that got through.
    pub delivered: f64,
    /// Frames given up on.
    pub failed: f64,
    /// The share of the second it spent in power save.
    pub asleep: f64,
}

/// A device's state, kept from second to second: what the service applies
/// and what the page shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Policy {
    /// The share of its transmissions that got a frame through, 0..1.
    pub delivery: f64,
    /// The rate its link is judged by.
    pub rate: Num,
    /// Seconds left in which a second lower rate is believed.
    pub low: i64,
    /// Its class.
    pub class: Class,
    /// Seconds in a row its rate said another class.
    pub streak: i64,
    /// The class its rate said last.
    pub want: Class,
    /// Frames given up on with none through.
    pub failed_run: f64,
    /// `rate * delivery`, Mbit/s.
    pub useful: f64,
    /// Its airtime weight.
    pub weight: i64,
    /// Its AQL limits for best effort and background (`None`: the radio's).
    pub aql: Option<[i64; 2]>,
    /// Tries per frame (0: the driver's own).
    pub tries: i64,
    /// Why it's held back.
    pub reason: Option<&'static str>,
    /// Seconds a new weight step has been the one.
    pub weight_streak: i64,
    /// That step.
    pub weight_want: i64,
    /// Whether it's paced.
    pub paced: bool,
    /// Seconds in a row it would be paced (or not) otherwise.
    pub pace_streak: i64,
    /// Its part of the time, thousandths (0: not paced).
    pub pace: i64,
    /// Auto: its share of the air, thousandths.
    pub aim: i64,
    /// Auto: the factor its pacing is trimmed by.
    pub trim: f64,
}

/// The rate a link is judged by: the one the router sends to it at, but a
/// lower one than before only once frames went through at it in two
/// seconds close together (after a silence the first frames go out at
/// whatever the radio had fallen back to). `(rate, low)`.
fn judged_rate(rate: Num, low: i64, s: &Figures) -> (Num, i64) {
    if s.rate.gt(Num::ZERO) && (rate.le(Num::ZERO) || s.rate.ge(rate)) {
        (s.rate, 0)
    } else if s.rate.gt(Num::ZERO) && s.delivered >= MIN_FRAMES {
        if low > 0 {
            (s.rate, 0)
        } else {
            (rate, LOW_WITHIN)
        }
    } else if low > 0 {
        (rate, low.saturating_sub(1))
    } else {
        (rate, low)
    }
}

/// The share of its transmissions that got a frame through, and its run
/// of frames given up on with none through. A second it partly slept
/// leaves out the frames given up on (it wasn't listening), and one with
/// nothing through leaves the share alone (that's not answering).
fn delivery_after(delivery: f64, failed_run: f64, s: &Figures) -> (f64, f64) {
    let slept = s.asleep > 0.0;
    let sends = if slept {
        // (whole and half frames: exact, fused or not)
        let rest = s.failed.mul_add(-int_to_f64(FAILED_SENDS), s.sends);
        if rest > s.delivered {
            rest
        } else {
            s.delivered
        }
    } else {
        s.sends
    };
    let share = if sends >= MIN_SENDS && s.delivered > 0.0 {
        let now = Num::Dbl(1.0)
            .min(Num::Dbl(0.0).max(Num::Dbl(s.delivered / sends)))
            .f();
        // (two roundings, as ucode's: no fused multiply-add)
        let kept = KEEP * delivery;
        let added = (1.0 - KEEP) * now;
        kept + added
    } else {
        delivery
    };
    let run = if s.delivered > 0.0 {
        0.0
    } else if slept {
        failed_run
    } else {
        failed_run + s.failed
    };
    (share, run)
}

/// The class after a second its rate said `want`: lost at once, and back
/// with the first frame through; other steps wait a little. `(class,
/// streak)`.
fn class_after(class: Class, streak: i64, last_want: Class, want: Class) -> (Class, i64) {
    if want == Class::Lost || class == Class::Lost {
        return (want, 0);
    }
    if want == class {
        return (class, 0);
    }
    let streak = if want == last_want {
        streak.saturating_add(1)
    } else {
        1
    };
    let after = if want.rank() < class.rank() {
        DOWN_AFTER
    } else {
        UP_AFTER
    };
    if streak >= after {
        (want, 0)
    } else {
        (class, streak)
    }
}

/// What a class gets: weight, AQL limits, tries, and why.
fn class_settings(
    class: Class,
    useful: f64,
    cfg: &Settings,
) -> (i64, Option<[i64; 2]>, i64, Option<&'static str>) {
    match class {
        Class::Lost => (
            WEIGHT_LOST,
            Some(AQL_LOST),
            TRIES_LOST,
            Some("not answering"),
        ),
        Class::Weak => (
            weight_for(useful, cfg.full),
            Some(AQL_WEAK),
            TRIES_WEAK,
            Some("weak link"),
        ),
        Class::Slow => (weight_for(useful, cfg.full), None, 0, Some("slow link")),
        Class::Full => (WEIGHT_FULL, None, 0, None),
    }
}

/// A change of class takes its weight at once; within one a new step
/// waits a little. `(weight, weight_streak)`.
fn held_weight(prev: Option<&Policy>, same_class: bool, target: i64) -> (i64, i64) {
    let Some(p) = prev.filter(|p| same_class && target != p.weight) else {
        return (target, 0);
    };
    let streak = if p.weight_want == target {
        p.weight_streak.saturating_add(1)
    } else {
        1
    };
    if streak < WEIGHT_AFTER {
        (p.weight, streak)
    } else {
        (target, 0)
    }
}

/// Paced: lost and weak always, slow below the very slow rate, waiting a
/// little either way as for a step of class. `(paced, pace_streak)`.
fn paced_after(prev: Option<&Policy>, still_slow: bool, below: bool) -> (bool, i64) {
    let paced = prev.is_some_and(|p| p.paced);
    if !still_slow {
        return (below, 0);
    }
    if below == paced {
        return (paced, 0);
    }
    let streak = prev.map_or(0, |p| p.pace_streak).saturating_add(1);
    if streak >= if below { DOWN_AFTER } else { UP_AFTER } {
        (below, 0)
    } else {
        (paced, streak)
    }
}

/// A device's state after another second (`prev`: so far; `None` for a
/// device new to the policy).
pub fn decide(prev: Option<&Policy>, s: &Figures, cfg: &Settings) -> Policy {
    let was = prev.map(|p| p.class);
    let (rate, low) = judged_rate(
        prev.map_or(Num::ZERO, |p| p.rate).or(Num::ZERO),
        prev.map_or(0, |p| p.low),
        s,
    );
    let (delivery, failed_run) = delivery_after(
        prev.map_or(1.0, |p| p.delivery),
        prev.map_or(0.0, |p| p.failed_run),
        s,
    );
    let useful = rate.f() * delivery;
    // no rate yet (it has just joined): nothing to judge it by
    let want = if failed_run >= LOST_FAILED {
        Class::Lost
    } else if rate.gt(Num::ZERO) {
        class_for(useful, cfg)
    } else {
        Class::Full
    };
    let (class, streak) = class_after(
        prev.map_or(Class::Full, |p| p.class),
        prev.map_or(0, |p| p.streak),
        prev.map_or(Class::Full, |p| p.want),
        want,
    );
    let (target, aql, tries, reason) = class_settings(class, useful, cfg);
    let (weight, weight_streak) = held_weight(prev, was == Some(class), target);
    let below = matches!(class, Class::Lost | Class::Weak)
        || (class == Class::Slow && useful < cfg.pace.f());
    let (paced, pace_streak) = paced_after(
        prev,
        class == Class::Slow && was == Some(Class::Slow),
        below,
    );
    // its class's goal, in thousandths of the time
    let goal = match class {
        Class::Lost => cfg.goal_lost,
        Class::Weak => cfg.goal_weak,
        _ => cfg.goal_slow,
    };
    let tenths = goal.f() * 10.0;
    Policy {
        delivery,
        rate,
        low,
        class,
        streak,
        want,
        failed_run,
        useful,
        weight,
        aql,
        tries,
        reason,
        weight_streak,
        weight_want: target,
        paced,
        pace_streak,
        pace: if paced { trunc_to_i64(tenths + 0.5) } else { 0 },
        // for auto_pace(): the share it had for the second just measured
        // and its trim, while it stays paced
        aim: if paced { prev.map_or(0, |p| p.aim) } else { 0 },
        trim: if paced {
            prev.map_or(1.0, |p| p.trim)
        } else {
            1.0
        },
    }
}

/// A device for [`auto_pace`]: its state after [`decide`], and its last
/// second.
#[derive(Debug, Clone, Copy)]
pub struct AutoEntry {
    /// What [`decide`] returned (its `aim`, `trim` and `pace` are set).
    pub st: Policy,
    /// The share of the second it took, both ways.
    pub air: Num,
    /// ... the router sending to it alone.
    pub air_tx: Num,
    /// Best effort or background traffic waiting for it.
    pub backlog: bool,
    /// The share of the second its traffic was held back.
    pub held: Num,
}

/// A trim moved by `ratio ** gain` (ucode's `**` is C's `pow()`, which
/// can round differently from `sqrt()`: the state shows the trim to 14
/// digits).
fn trimmed(trim: f64, ratio: f64, gain: f64) -> f64 {
    trim * ratio.powf(gain)
}

fn auto_weight(useful: f64, cfg: &Settings) -> f64 {
    let u = Num::Dbl(useful).max(Num::Dbl(0.1)).min(cfg.full).f();
    (u / cfg.full.f()).powf(cfg.strength.unwrap_or(0.0))
}

/// The auto shares of a band's devices after [`decide`] had their second:
///
/// ```text
/// share = left x w / (the sum of w over the devices wanting the air)
/// w     = (useful rate / good-link rate) ^ strength
/// ```
///
/// (none wanting it counts as one; `left` is what devices using under 5%
/// leave, at least half). A paced device's `aim` is its share, at least
/// the not-answering goal; after a second it was mostly held back, its
/// `trim` moves its pacing towards what it measured it took (repeats in),
/// by the square root of the difference, within half and 1.25 times; one
/// not answering keeps its goal. Returns how many devices that aren't
/// paced wanted the air.
pub fn auto_pace(list: &mut [AutoEntry], cfg: &Settings) -> i64 {
    let mut sum = 0.0;
    let mut light = 0.0;
    let mut competing: i64 = 0;
    for e in list.iter() {
        if e.st.class == Class::Lost {
            continue;
        }
        if e.st.paced {
            sum += auto_weight(e.st.useful, cfg);
        } else if e.backlog || e.air.or(Num::ZERO).f() >= BUSY_AIR {
            sum += auto_weight(e.st.useful, cfg);
            competing = competing.saturating_add(1);
        } else {
            light += e.air.or(Num::ZERO).f();
        }
    }
    if competing == 0 {
        sum += 1.0;
    }
    let left = Num::Dbl(1.0 - LIGHT_MAX).max(Num::Dbl(1.0 - light)).f();
    let goal_tenths = cfg.goal_lost.f() * 10.0;
    let floor = Num::Int(trunc_to_i64(goal_tenths + 0.5));
    for e in list.iter_mut() {
        let st = &mut e.st;
        if !st.paced {
            continue;
        }
        if st.class == Class::Lost {
            st.aim = st.pace;
            st.trim = 1.0;
            continue;
        }
        let took = e.air_tx.or(Num::ZERO).f();
        if st.aim > 0 && e.held.or(Num::ZERO).f() >= TRIM_HELD && took > 0.0 {
            let ratio = int_to_f64(st.aim) / 1000.0 / took;
            if ratio > 1.0 + TRIM_BAND || ratio < 1.0 - TRIM_BAND {
                st.trim = Num::Dbl(TRIM_MAX)
                    .min(Num::Dbl(TRIM_MIN).max(Num::Dbl(trimmed(st.trim, ratio, TRIM_GAIN))))
                    .f();
            }
        }
        // ucode's `min(1000, max(floor, int(...)))`, as it orders them
        let share = Num::Int(trunc_to_i64(
            1000.0 * left * auto_weight(st.useful, cfg) / sum + 0.5,
        ));
        st.aim = Num::Int(1000).min(floor.max(share)).int_or_zero();
        let scaled = int_to_f64(st.aim) * st.trim;
        let pace = Num::Int(trunc_to_i64(scaled + 0.5));
        st.pace = Num::Int(1000).min(Num::Int(1).max(pace)).int_or_zero();
    }
    competing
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
    use serde_json::json;

    use super::super::tests::any_value;

    #[test]
    fn a_class_waits_longer_to_rise_than_to_fall() {
        use Class::{Full, Lost, Slow, Weak};
        // seconds in a row that want another class, until it changes
        let waits = |from: Class, want: Class| {
            let (mut streak, mut last) = (0, from);
            for n in 1..10 {
                let (class, next) = class_after(from, streak, last, want);
                if class == want {
                    assert_eq!(next, 0);
                    return n;
                }
                (streak, last) = (next, want);
            }
            0
        };
        assert_eq!((waits(Full, Slow), waits(Slow, Weak)), (2, 2));
        assert_eq!((waits(Weak, Slow), waits(Slow, Full)), (3, 3));
        // lost at once, and back at once
        assert_eq!((waits(Full, Lost), waits(Lost, Weak)), (1, 1));
        // a second of its own class starts the wait over
        assert_eq!(class_after(Slow, 2, Full, Slow), (Slow, 0));
        assert_eq!(class_after(Slow, 2, Weak, Full), (Slow, 1));
    }

    #[test]
    fn each_frequencys_band() {
        for (i, (mhz, name)) in [(2412, "2g"), (5180, "5g"), (5955, "6g")]
            .into_iter()
            .enumerate()
        {
            let band = band_of(Num::Int(mhz));
            assert_eq!((band.name(), band.index()), (name, i));
            assert_eq!(Band::ALL.get(i), Some(&band));
        }
        // the worst link last
        let ranks = [Class::Full, Class::Slow, Class::Weak, Class::Lost].map(Class::rank);
        assert_eq!(ranks, [3, 2, 1, 0]);
    }

    #[test]
    fn a_device_without_a_rate_is_judged_full() {
        let cfg = settings_of(None, Band::G5);
        let p = decide(None, &fig(0.0, 0.0, 0.0, 0.0, 0.0), &cfg);
        assert_eq!(p.class, Class::Full);
    }

    #[test]
    fn a_bands_settings() {
        let cfg = |v: Value| settings_of(v.as_object(), Band::G5);
        let rates = |s: &Settings| {
            [
                s.full,
                s.pace,
                s.weak,
                s.goal_slow,
                s.goal_weak,
                s.goal_lost,
            ]
            .map(Num::to_text)
            .join(" ")
        };
        // (airtime.sh's: unset, the defaults)
        assert_eq!(rates(&settings_of(None, Band::G5)), "60 30 12 17 12 5");
        assert_eq!(rates(&settings_of(None, Band::G2)), "15 8 4 17 12 5");
        assert_eq!(
            rates(&cfg(
                json!({ "airtime_5g_pace": "50", "airtime_5g_goal_slow": "25", "airtime_5g_goal_lost": "3" })
            )),
            "60 50 12 25 12 3"
        );
        // settings that make no sense together are the defaults
        assert_eq!(
            rates(&cfg(
                json!({ "airtime_5g_weak": "100", "airtime_5g_goal_weak": "500", "airtime_5g_full": "abc" })
            )),
            "60 30 12 17 12 5"
        );
        // another band's settings are its own
        assert_eq!(
            rates(&cfg(json!({ "airtime_2g_full": "100" }))),
            "60 30 12 17 12 5"
        );
        // numbers, decimals and leading zeros as ucode reads them; lists
        // and values past 64 bits aren't numbers in range
        let s = cfg(json!({
            "airtime_5g_full": 45, "airtime_5g_pace": "30.5", "airtime_5g_weak": "007",
            "airtime_5g_goal_slow": ["20"], "airtime_5g_goal_weak": "12.25",
            "airtime_5g_goal_lost": "99999999999999999999"
        }));
        assert_eq!(s.full, Num::Int(45));
        assert_eq!(s.pace, Num::Dbl(30.5));
        assert_eq!(s.weak, Num::Int(7));
        assert_eq!(s.goal_slow, Num::Int(17));
        assert_eq!(s.goal_weak, Num::Dbl(12.25));
        assert_eq!(s.goal_lost, Num::Int(5));
        // auto: the very slow rate from the gate, to one place
        for (name, pace) in [("balanced", 40.0), ("gentle", 26.7), ("strict", 45.8)] {
            let s = cfg(json!({ "airtime_5g_auto": name }));
            assert_eq!(s.pace, Num::Dbl(pace), "{name}");
            assert_eq!(s.auto, Some(name));
        }
        let s = cfg(json!({ "airtime_5g_auto": "loud" }));
        assert_eq!((s.pace, s.auto, s.strength), (Num::Int(30), None, None));
        // with auto, a very slow rate out of order is not used
        let s = cfg(json!({ "airtime_5g_auto": "balanced", "airtime_5g_pace": "5" }));
        assert_eq!(s.pace, Num::Dbl(40.0));
        // ... but a weak rate above the good one is all three defaults
        let s = cfg(json!({ "airtime_5g_auto": "strict", "airtime_5g_weak": "70" }));
        assert_eq!(
            (s.full, s.weak, s.pace),
            (Num::Int(60), Num::Int(12), Num::Dbl(45.8))
        );
        // the gate never below the weak rate
        assert_eq!(
            auto_pace_rate(Num::Int(20), Num::Int(18), 1.0),
            Num::Int(18)
        );
    }

    #[test]
    fn weights_in_steps() {
        let full = Num::Int(60);
        assert_eq!(weight_for(60.0, full), 256);
        assert_eq!(weight_for(59.9, full), 224);
        assert_eq!(weight_for(40.0, full), 192);
        assert_eq!(weight_for(15.0, full), 128);
        assert_eq!(weight_for(5.0, full), 64);
        assert_eq!(weight_for(1.0, full), 48);
        assert_eq!(weight_for(0.0, full), 48);
        assert_eq!(weight_for(-3.0, full), 48);
    }

    fn fig(rate: f64, sends: f64, delivered: f64, failed: f64, asleep: f64) -> Figures {
        Figures {
            rate: Num::Dbl(rate),
            sends,
            delivered,
            failed,
            asleep,
        }
    }

    /// airtime.sh's spell: a phone that stops listening without saying so
    /// isn't taken for a slow link; a slow one still is.
    #[test]
    fn a_silent_spell_is_not_a_slow_link() {
        let cfg = settings_of(json!({ "airtime_5g_auto": "strict" }).as_object(), Band::G5);
        let mut st: Option<Policy> = None;
        let mut sec = |f: Figures| {
            st = Some(decide(st.as_ref(), &f, &cfg));
            st.unwrap_or_else(|| decide(None, &f, &cfg))
        };
        let mut out = Vec::new();
        for _ in 0..5 {
            let _ = sec(fig(1200.0, 22.0, 20.0, 0.0, 0.6));
        }
        let before = sec(fig(1200.0, 22.0, 20.0, 0.0, 0.6)).delivery;
        let mut last = None;
        for _ in 0..6 {
            last = Some(sec(fig(1200.0, 15.0, 0.0, 2.0, 0.0)));
        }
        out.push(last.unwrap().class.name().to_owned());
        let p = sec(fig(36.0, 1.0, 1.0, 0.0, 0.9));
        out.extend([
            p.class.name().to_owned(),
            p.paced.to_string(),
            p.tries.to_string(),
        ]);
        for _ in 0..10 {
            let _ = sec(fig(72.0, 2.0, 2.0, 0.0, 0.95));
        }
        let _ = sec(fig(36.0, 12.0, 12.0, 0.0, 0.3));
        for _ in 0..5 {
            let _ = sec(fig(36.0, 1.0, 1.0, 0.0, 0.95));
        }
        let p = sec(fig(36.0, 1.0, 1.0, 0.0, 0.95));
        out.extend([
            p.class.name().to_owned(),
            p.paced.to_string(),
            (p.useful >= 60.0).to_string(),
            (p.delivery >= before - 0.001).to_string(),
        ]);
        let mut p = p;
        for _ in 0..4 {
            p = sec(fig(20.0, 110.0, 100.0, 0.0, 0.0));
        }
        out.extend([p.class.name().to_owned(), p.paced.to_string()]);
        assert_eq!(
            out.join(" "),
            "lost full false 0 full false true true slow true"
        );
    }

    #[derive(Default)]
    struct Sim {
        auto: Option<&'static str>,
        secs: Option<usize>,
        laptop: Option<(f64, f64, bool)>,
        held: Option<f64>,
        over: Option<f64>,
        extra: Vec<(f64, f64, bool)>,
    }

    /// airtime.sh's sim: a phone at 8.6 Mbit/s beside a laptop with a good
    /// link, second by second: `(aim, pace, trim, took, competing, the
    /// last five paces)`.
    fn sim(o: &Sim) -> (i64, i64, f64, f64, i64, Vec<i64>) {
        let cfg = settings_of(
            json!({ "airtime_5g_auto": o.auto.unwrap_or("balanced") }).as_object(),
            Band::G5,
        );
        let good = fig(1000.0, 100.0, 100.0, 0.0, 0.0);
        let (mut laptop, mut phone): (Option<Policy>, Option<Policy>) = (None, None);
        let (mut took, mut paces, mut competing) = (0.0, Vec::new(), 0);
        for _ in 0..o.secs.unwrap_or(20) {
            let l = decide(laptop.as_ref(), &good, &cfg);
            let p = decide(phone.as_ref(), &fig(8.6, 100.0, 100.0, 0.0, 0.0), &cfg);
            let (air, air_tx, backlog) = o.laptop.unwrap_or((0.7, 0.7, true));
            let mut list = vec![
                AutoEntry {
                    st: l,
                    air: Num::Dbl(air),
                    air_tx: Num::Dbl(air_tx),
                    backlog,
                    held: Num::ZERO,
                },
                AutoEntry {
                    st: p,
                    air: Num::Dbl(took),
                    air_tx: Num::Dbl(took),
                    backlog: true,
                    held: Num::Dbl(o.held.unwrap_or(0.8)),
                },
            ];
            for &(air, air_tx, backlog) in &o.extra {
                list.push(AutoEntry {
                    st: decide(None, &good, &cfg),
                    air: Num::Dbl(air),
                    air_tx: Num::Dbl(air_tx),
                    backlog,
                    held: Num::ZERO,
                });
            }
            competing = auto_pace(&mut list, &cfg);
            laptop = Some(list[0].st);
            phone = Some(list[1].st);
            took = int_to_f64(list[1].st.pace) / 1000.0 * o.over.unwrap_or(1.25);
            paces.push(list[1].st.pace);
        }
        let p = phone.unwrap();
        (
            p.aim,
            p.pace,
            p.trim,
            took,
            competing,
            paces[paces.len() - 5..].to_vec(),
        )
    }

    #[test]
    fn the_auto_shares_second_by_second() {
        // its share is 8.6/68.6; what it takes is 1.25 times its pacing, so
        // the pacing is trimmed until it's within a tenth, then left alone
        let (aim, _, _, took, _, last) = sim(&Sim::default());
        assert_eq!(aim, 125);
        assert!((took / 0.125 - 1.0).abs() <= 0.1, "{took}");
        assert!(last.iter().all(|&p| p == last[0]), "{last:?}");
        // a second it wasn't mostly held back says nothing of its share
        let (_, pace, trim, ..) = sim(&Sim {
            held: Some(0.3),
            ..Sim::default()
        });
        assert_eq!((pace, trim), (125, 1.0));
        // however far off, within half and 1.25 times the share
        let (_, pace, trim, ..) = sim(&Sim {
            over: Some(3.0),
            ..Sim::default()
        });
        assert_eq!((pace, trim), (63, 0.5));
        // a device using 2% of the air leaves the rest
        let (aim, _, _, _, competing, _) = sim(&Sim {
            held: Some(0.0),
            extra: vec![(0.02, 0.02, false)],
            ..Sim::default()
        });
        assert_eq!((aim, competing), (123, 1));
        // a second good link wanting the air: smaller
        let (aim, _, _, _, competing, _) = sim(&Sim {
            held: Some(0.0),
            extra: vec![(0.3, 0.3, true)],
            ..Sim::default()
        });
        assert_eq!((aim, competing), (67, 2));
        // nobody else wanting it: its share is ready for one
        let (aim, _, _, _, competing, _) = sim(&Sim {
            held: Some(0.0),
            laptop: Some((0.01, 0.01, false)),
            ..Sim::default()
        });
        assert_eq!((aim, competing), (124, 0));
        // stricter: a smaller share; gentler: a larger one
        let strict = sim(&Sim {
            auto: Some("strict"),
            secs: Some(8),
            ..Sim::default()
        })
        .0;
        let gentle = sim(&Sim {
            auto: Some("gentle"),
            secs: Some(8),
            ..Sim::default()
        })
        .0;
        assert!(strict < 125 && gentle > 125, "{strict} {gentle}");
    }

    #[test]
    fn a_lost_device_keeps_its_goal() {
        let cfg = settings_of(
            json!({ "airtime_5g_auto": "balanced" }).as_object(),
            Band::G5,
        );
        let mut st = None;
        for _ in 0..3 {
            st = Some(decide(st.as_ref(), &fig(6.0, 30.0, 0.0, 2.0, 0.0), &cfg));
        }
        let lost = st.unwrap();
        assert_eq!(
            (lost.class, lost.weight, lost.aql, lost.tries, lost.pace),
            (Class::Lost, 32, Some(AQL_LOST), 2, 50)
        );
        let mut entries = [AutoEntry {
            st: lost,
            air: Num::ZERO,
            air_tx: Num::ZERO,
            backlog: true,
            held: Num::Dbl(0.9),
        }];
        assert_eq!(auto_pace(&mut entries, &cfg), 0);
        assert_eq!(
            (entries[0].st.aim, entries[0].st.trim, entries[0].st.pace),
            (50, 1.0, 50)
        );
    }

    proptest! {
        #[test]
        fn settings_never_panic_and_stay_in_range(raw in prop::collection::btree_map(prop_oneof![
            Just("airtime_5g_full".to_owned()), Just("airtime_5g_pace".to_owned()), Just("airtime_5g_weak".to_owned()),
            Just("airtime_5g_goal_slow".to_owned()), Just("airtime_5g_goal_weak".to_owned()), Just("airtime_5g_goal_lost".to_owned()),
            Just("airtime_5g_auto".to_owned())], any_value(), 0..7)) {
            let m: Map<String, Value> = raw.into_iter().collect();
            let s = settings_of(Some(&m), Band::G5);
            for g in [s.goal_slow, s.goal_weak, s.goal_lost] {
                prop_assert!(g.ge(Num::Int(1)) && g.le(Num::Int(100)));
            }
            prop_assert!(s.weak.le(s.full));
        }

        #[test]
        fn the_policy_stays_in_its_bounds(
            steps in prop::collection::vec((0.0_f64..3000.0, 0.0_f64..500.0, 0.0_f64..500.0, 0.0_f64..50.0, 0.0_f64..1.0, any::<bool>(), 0.0_f64..1.0), 1..40),
            strength in prop_oneof![Just(None), Just(Some("gentle")), Just(Some("balanced")), Just(Some("strict"))],
        ) {
            let raw = strength.map(|s| json!({ "airtime_5g_auto": s }));
            let cfg = settings_of(raw.as_ref().and_then(Value::as_object), Band::G5);
            let mut st: Option<Policy> = None;
            let mut other: Option<Policy> = None;
            for (rate, sends, delivered, failed, asleep, backlog, air) in steps {
                let p = decide(st.as_ref(), &fig(rate, sends, delivered, failed, asleep), &cfg);
                let o = decide(other.as_ref(), &fig(1000.0, 10.0, 10.0, 0.0, 0.0), &cfg);
                prop_assert!((WEIGHT_LOST..=WEIGHT_FULL).contains(&p.weight));
                prop_assert!((0.0..=1.0).contains(&p.delivery));
                prop_assert!((0..=1000).contains(&p.pace));
                let mut list = [
                    AutoEntry { st: p, air: Num::Dbl(air), air_tx: Num::Dbl(air), backlog, held: Num::Dbl(asleep) },
                    AutoEntry { st: o, air: Num::Dbl(0.5), air_tx: Num::Dbl(0.5), backlog: true, held: Num::ZERO },
                ];
                let competing = auto_pace(&mut list, &cfg);
                prop_assert!((0..=2).contains(&competing));
                let [a, b] = list;
                prop_assert!((0..=1000).contains(&a.st.aim) && (0..=1000).contains(&a.st.pace));
                prop_assert!(!a.st.paced || a.st.pace >= 1);
                prop_assert!((TRIM_MIN..=TRIM_MAX).contains(&a.st.trim) || (a.st.trim - 1.0).abs() < f64::EPSILON);
                st = Some(a.st);
                other = Some(b.st);
            }
        }
    }
}
