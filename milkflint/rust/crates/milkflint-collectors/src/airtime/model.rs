//! The airtime policy and the readers of the driver's files, without input
//! or output: `airtime-policy.uc` and `airtime-read.uc`, ported.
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
//!
//! Numbers are ucode's: an integer or a double ([`Num`]), which shows in
//! the state file (`45` or `45.0`), with ucode's arithmetic (an integer
//! divided by an integer is one), comparisons (`null` as 0) and `min`/`max`
//! (the first of equals), so the state is the ucode service's byte for byte.

use std::cmp::Ordering;

use milkflint_core::uc::truthy;
use milkflint_core::ucjson;
use serde_json::{Map, Value};

// ---- ucode's numbers ------------------------------------------------------

/// A number as ucode keeps it, or `null` for a field that isn't there
/// (`==` here is structural; ucode's comparison is [`Num::same`]).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Num {
    /// `null` (0 in arithmetic and comparisons, but equal only to `null`).
    #[default]
    Null,
    /// An integer.
    Int(i64),
    /// A double.
    Dbl(f64),
}

/// ucode's conversion of an integer to a double (C's: the nearest one),
/// in two exact halves and one rounding.
pub fn int_to_f64(i: i64) -> f64 {
    let high = i32::try_from(i >> 32).unwrap_or(0);
    let low = u32::try_from(i & 0xffff_ffff).unwrap_or(0);
    // (the product is exact: fused or not, one rounding)
    f64::from(high).mul_add(4_294_967_296.0, f64::from(low))
}

/// ucode's `int()` of a double: toward zero, saturating (NaN is 0 here;
/// [`Num::trunc`] keeps ucode's NaN).
pub fn trunc_to_i64(d: f64) -> i64 {
    const MANTISSA: u64 = (1 << 52) - 1;
    let bits = d.to_bits();
    let negative = bits >> 63 == 1;
    let field = (bits >> 52) & 0x7ff;
    if d.is_nan() || field == 0 {
        // NaN, zero and the subnormals
        return 0;
    }
    // |d| = mantissa * 2^shift
    let mantissa = (bits & MANTISSA) | (1 << 52);
    let shift = i64::try_from(field).unwrap_or(0).saturating_sub(1075);
    let magnitude = if shift >= 0 {
        // 2^63 and up (infinities too) saturate
        u32::try_from(shift)
            .ok()
            .filter(|&n| n <= 10)
            .and_then(|n| mantissa.checked_shl(n))
            .unwrap_or(u64::MAX)
    } else {
        u32::try_from(shift.saturating_neg())
            .ok()
            .and_then(|n| mantissa.checked_shr(n))
            .unwrap_or(0)
    };
    if negative {
        0_i64.checked_sub_unsigned(magnitude).unwrap_or(i64::MIN)
    } else {
        i64::try_from(magnitude).unwrap_or(i64::MAX)
    }
}

impl Num {
    /// 0.
    pub const ZERO: Self = Self::Int(0);

    /// A JSON value as ucode's arithmetic takes it: numbers as they are,
    /// `false`/`true` as 0/1, text as its number (NaN when it isn't one),
    /// anything else NaN; `null` stays `null`.
    pub fn of(v: &Value) -> Self {
        match v {
            Value::Null => Self::Null,
            Value::Bool(b) => Self::Int(i64::from(*b)),
            Value::Number(n) => n.as_i64().map_or_else(
                || {
                    if n.is_u64() {
                        Self::Int(i64::MAX)
                    } else {
                        Self::Dbl(n.as_f64().unwrap_or(f64::NAN))
                    }
                },
                Self::Int,
            ),
            Value::String(s) => Self::parse(s),
            Value::Array(_) | Value::Object(_) => Self::Dbl(f64::NAN),
        }
    }

    /// A field of a JSON object ([`Self::of`]; `null` when missing).
    pub fn field(obj: &Value, key: &str) -> Self {
        obj.get(key).map_or(Self::Null, Self::of)
    }

    /// Text as ucode reads a number from it (`+"010"` is 10, `+"1.50"` is
    /// 1.5): an integer when it's digits, else a double, NaN for neither.
    pub fn parse(s: &str) -> Self {
        let t = s.trim();
        if t.is_empty() {
            return Self::ZERO;
        }
        let unsigned = t.strip_prefix(['-', '+']).unwrap_or(t);
        if digits(unsigned)
            && let Ok(i) = t.parse::<i64>()
        {
            return Self::Int(i);
        }
        Self::Dbl(t.parse().unwrap_or(f64::NAN))
    }

    /// The value as a double (`null` as 0).
    pub fn f(self) -> f64 {
        match self {
            Self::Null => 0.0,
            Self::Int(i) => int_to_f64(i),
            Self::Dbl(d) => d,
        }
    }

    /// Whether it's `null`.
    pub const fn is_null(self) -> bool {
        matches!(self, Self::Null)
    }

    /// `x ?? d`.
    #[must_use]
    pub const fn or(self, d: Self) -> Self {
        match self {
            Self::Null => d,
            _ => self,
        }
    }

    /// ucode's truthiness: `null`, 0, 0.0 and NaN are false.
    pub fn truthy(self) -> bool {
        match self {
            Self::Null => false,
            Self::Int(i) => i != 0,
            Self::Dbl(d) => d != 0.0 && !d.is_nan(),
        }
    }

    const fn ints(self, o: Self) -> Option<(i64, i64)> {
        match (self, o) {
            (Self::Null | Self::Int(_), Self::Null | Self::Int(_)) => {
                Some((self.int_or_zero(), o.int_or_zero()))
            }
            _ => None,
        }
    }

    /// An integer's value, 0 for anything else.
    pub const fn int_or_zero(self) -> i64 {
        match self {
            Self::Int(i) => i,
            _ => 0,
        }
    }

    /// `self + o`.
    #[must_use]
    pub fn plus(self, o: Self) -> Self {
        self.ints(o).map_or_else(
            || Self::Dbl(self.f() + o.f()),
            |(a, b)| Self::Int(a.wrapping_add(b)),
        )
    }

    /// `self - o`.
    #[must_use]
    pub fn minus(self, o: Self) -> Self {
        self.ints(o).map_or_else(
            || Self::Dbl(self.f() - o.f()),
            |(a, b)| Self::Int(a.wrapping_sub(b)),
        )
    }

    /// `self * o`.
    #[must_use]
    pub fn times(self, o: Self) -> Self {
        self.ints(o).map_or_else(
            || Self::Dbl(self.f() * o.f()),
            |(a, b)| Self::Int(a.wrapping_mul(b)),
        )
    }

    /// `self / o`: integers divide to an integer (toward zero); anything
    /// divided by zero is Infinity, as in ucode.
    #[must_use]
    pub fn over(self, o: Self) -> Self {
        if o.f() == 0.0 {
            return Self::Dbl(f64::INFINITY);
        }
        self.ints(o).map_or_else(
            || Self::Dbl(self.f() / o.f()),
            |(a, b)| Self::Int(a.checked_div(b).unwrap_or(i64::MAX)),
        )
    }

    /// ucode's `int()`.
    #[must_use]
    pub fn trunc(self) -> Self {
        match self {
            Self::Null => Self::ZERO,
            Self::Int(_) => self,
            Self::Dbl(d) if d.is_nan() => self,
            Self::Dbl(d) => Self::Int(trunc_to_i64(d)),
        }
    }

    /// How ucode orders two numbers (`null` as 0); `None` with a NaN.
    pub fn order(self, o: Self) -> Option<Ordering> {
        self.ints(o)
            .map_or_else(|| self.f().partial_cmp(&o.f()), |(a, b)| Some(a.cmp(&b)))
    }

    /// `self < o`.
    pub fn lt(self, o: Self) -> bool {
        self.order(o) == Some(Ordering::Less)
    }

    /// `self <= o`.
    pub fn le(self, o: Self) -> bool {
        matches!(self.order(o), Some(Ordering::Less | Ordering::Equal))
    }

    /// `self > o`.
    pub fn gt(self, o: Self) -> bool {
        self.order(o) == Some(Ordering::Greater)
    }

    /// `self >= o`.
    pub fn ge(self, o: Self) -> bool {
        matches!(self.order(o), Some(Ordering::Greater | Ordering::Equal))
    }

    /// ucode's `self == o`: numbers by value, `null` only equal to `null`.
    pub fn same(self, o: Self) -> bool {
        match (self, o) {
            (Self::Null, Self::Null) => true,
            (Self::Null, _) | (_, Self::Null) => false,
            _ => self.order(o) == Some(Ordering::Equal),
        }
    }

    /// ucode's `min(self, o)`: `o` only when it's smaller.
    #[must_use]
    pub fn min(self, o: Self) -> Self {
        if o.lt(self) { o } else { self }
    }

    /// ucode's `max(self, o)`: `o` only when it's larger.
    #[must_use]
    pub fn max(self, o: Self) -> Self {
        if o.gt(self) { o } else { self }
    }

    /// As ucode's `%J` writes it.
    pub fn write_json(self, out: &mut String) {
        match self {
            Self::Null => out.push_str("null"),
            Self::Int(i) => push_int(out, i),
            Self::Dbl(d) => out.push_str(&json_double(d)),
        }
    }

    /// As ucode's string conversion writes it (`${n}`).
    pub fn to_text(self) -> String {
        match self {
            Self::Null => "null".to_owned(),
            Self::Int(i) => i.to_string(),
            Self::Dbl(d) => text_double(d),
        }
    }

    /// As a JSON value (a NaN or an infinity as `null`).
    pub fn to_value(self) -> Value {
        match self {
            Self::Null => Value::Null,
            Self::Int(i) => Value::from(i),
            Self::Dbl(d) => Value::from(d),
        }
    }
}

fn push_int(out: &mut String, i: i64) {
    use std::fmt::Write as _;
    // writing to a String can't fail
    write!(out, "{i}").unwrap_or(());
}

/// A double as ucode's `%J` writes it: `%.14g` with `.0` where it reads as
/// an integer, an infinity as `1e309` and NaN as the string `"NaN"`.
pub fn json_double(d: f64) -> String {
    if d.is_nan() {
        "\"NaN\"".to_owned()
    } else if d.is_infinite() {
        if d > 0.0 { "1e309" } else { "-1e309" }.to_owned()
    } else {
        ucjson::double(d)
    }
}

/// A double as ucode's string conversion writes it: `%.14g` (`5`, `-0`).
pub fn text_double(d: f64) -> String {
    if d.is_nan() {
        "NaN".to_owned()
    } else if d.is_infinite() {
        if d > 0.0 { "Infinity" } else { "-Infinity" }.to_owned()
    } else {
        let s = ucjson::double(d);
        // `%.14g` never ends in ".0": that's the `%J` suffix
        s.strip_suffix(".0")
            .map_or_else(|| s.clone(), str::to_owned)
    }
}

/// A JSON value as ucode's string conversion writes it (`${v}`).
pub fn uc_text(v: &Value) -> String {
    match v {
        Value::Null => "null".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::String(s) => s.clone(),
        Value::Number(n) => n.as_i64().map_or_else(
            || {
                n.as_u64().map_or_else(
                    || text_double(n.as_f64().unwrap_or(f64::NAN)),
                    |u| u.to_string(),
                )
            },
            |i| i.to_string(),
        ),
        Value::Array(_) | Value::Object(_) => ucjson::to_string(v),
    }
}

// ---- the policy's numbers -------------------------------------------------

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
const FAILED_SENDS: i64 = 12;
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

/// One or more digits and nothing else.
fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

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
    use serde_json::json;

    #[test]
    fn numbers_as_ucode_counts_them() {
        // (each as ucode 2026.01.16 answered in the VM)
        assert_eq!(Num::Int(7).over(Num::Int(2)), Num::Int(3));
        assert_eq!(Num::Int(-7).over(Num::Int(2)), Num::Int(-3));
        assert_eq!(Num::Int(1).over(Num::Int(0)), Num::Dbl(f64::INFINITY));
        assert_eq!(Num::Int(-1).over(Num::Dbl(0.0)), Num::Dbl(f64::INFINITY));
        assert_eq!(Num::Int(10).over(Num::Int(5)), Num::Int(2));
        assert_eq!(Num::Int(1).plus(Num::Dbl(0.5)), Num::Dbl(1.5));
        assert_eq!(Num::Null.minus(Num::Int(5)), Num::Int(-5));
        assert_eq!(Num::of(&json!(true)).plus(Num::Int(1)), Num::Int(2));
        assert!(Num::of(&json!("abc")).minus(Num::Int(1)).f().is_nan());
        assert_eq!(Num::Int(i64::MAX).plus(Num::Int(1)), Num::Int(i64::MIN));
        // null against numbers: 0 when ordered, equal only to null
        assert!(Num::Null.gt(Num::Int(-1)));
        assert!(!Num::Null.same(Num::ZERO));
        assert!(Num::Null.same(Num::Null));
        assert!(Num::Int(256).same(Num::of(&json!("256"))));
        // min and max keep the first of equals, and its type
        assert_eq!(Num::Dbl(1.0).min(Num::Int(1)), Num::Dbl(1.0));
        assert_eq!(Num::ZERO.max(Num::Dbl(0.0)), Num::ZERO);
        assert_eq!(Num::Dbl(0.0).max(Num::ZERO), Num::Dbl(0.0));
        assert!(Num::Dbl(f64::NAN).max(Num::Int(3)).f().is_nan());
        // text as a number, and a number as text
        assert_eq!(Num::parse("010"), Num::Int(10));
        assert_eq!(Num::parse("1.50"), Num::Dbl(1.5));
        assert_eq!(Num::parse(" 12"), Num::Int(12));
        assert_eq!(Num::parse(""), Num::ZERO);
        assert_eq!(Num::Dbl(5.0).to_text(), "5");
        assert_eq!(Num::Dbl(-0.0).to_text(), "-0");
        assert_eq!(Num::Dbl(1e21).to_text(), "1e+21");
        assert_eq!(Num::Dbl(50.5).to_text(), "50.5");
        assert_eq!(uc_text(&json!(["60"])), "[ \"60\" ]");
        assert_eq!(uc_text(&json!({ "a": 1 })), "{ \"a\": 1 }");
        assert_eq!(uc_text(&json!(null)), "null");
        // %J: NaN as a string, the infinities past the largest double
        let j = |n: Num| {
            let mut s = String::new();
            n.write_json(&mut s);
            s
        };
        assert_eq!(j(Num::Dbl(f64::NAN)), "\"NaN\"");
        assert_eq!(j(Num::Dbl(f64::INFINITY)), "1e309");
        assert_eq!(j(Num::Dbl(f64::NEG_INFINITY)), "-1e309");
        assert_eq!(j(Num::Dbl(45.0)), "45.0");
        assert_eq!(j(Num::Int(45)), "45");
        assert_eq!(j(Num::Null), "null");
        // truthiness: NaN is false, "0" true, every object true
        assert!(!Num::Dbl(f64::NAN).truthy());
        assert!(!Num::Dbl(-0.0).truthy());
        assert!(truthy(&json!("0")));
        assert!(truthy(&json!([])));
        assert!(truthy(&json!({})));
        assert!(!truthy(&json!("")));
        assert!(!truthy(&json!(0.0)));
        // int(): toward zero, NaN kept
        assert_eq!(Num::Dbl(-4.7).trunc(), Num::Int(-4));
        assert!(Num::Dbl(f64::NAN).trunc().f().is_nan());
        assert_eq!(Num::Null.trunc(), Num::ZERO);
    }

    #[test]
    fn conversions_round_as_c_does() {
        for i in [
            0,
            1,
            -1,
            255,
            1 << 31,
            -(1 << 31),
            (1 << 53) + 1,
            i64::MAX,
            i64::MIN,
        ] {
            // (Rust reads a decimal to the nearest double, as C converts)
            let want: f64 = i.to_string().parse().unwrap();
            assert_eq!(int_to_f64(i).to_bits(), want.to_bits(), "{i}");
        }
        for (d, want) in [
            (0.0, 0),
            (-0.0, 0),
            (0.9, 0),
            (-0.9, 0),
            (1.5, 1),
            (-2.5, -2),
            (2_251_799_813_685_248.5, 2_251_799_813_685_248),
            (9.2e18, 9_200_000_000_000_000_000),
            (1e19, i64::MAX),
            (-1e19, i64::MIN),
            (f64::INFINITY, i64::MAX),
            (f64::NEG_INFINITY, i64::MIN),
            (f64::NAN, 0),
            (5e-324, 0),
        ] {
            assert_eq!(trunc_to_i64(d), want, "{d}");
        }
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
        assert_eq!(Rate::mbit(Some(&he)), Num::Dbl(1200.9));
        assert_eq!(Rate::mbit(None), Num::Dbl(0.0));
    }

    fn any_value() -> impl Strategy<Value = Value> {
        let leaf = prop_oneof![
            Just(Value::Null),
            any::<bool>().prop_map(Value::Bool),
            any::<i64>().prop_map(|n| json!(n)),
            any::<f64>()
                .prop_filter("finite", |f| f.is_finite())
                .prop_map(|f| json!(f)),
            "[0-9a-z. +-]{0,8}".prop_map(Value::String),
        ];
        leaf.prop_recursive(3, 24, 6, |inner| {
            prop_oneof![
                prop::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
                prop::collection::btree_map("[a-z0-9_]{1,24}", inner, 0..6)
                    .prop_map(|m| Value::Object(m.into_iter().collect())),
            ]
        })
    }

    fn any_num() -> impl Strategy<Value = Num> {
        prop_oneof![
            Just(Num::Null),
            any::<i64>().prop_map(Num::Int),
            any::<f64>().prop_map(Num::Dbl)
        ]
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

        #[test]
        fn numbers_never_panic(a in any_num(), b in any_num(), v in any_value()) {
            for n in [a.plus(b), a.minus(b), a.times(b), a.over(b), a.min(b), a.max(b), a.trunc(), Num::of(&v)] {
                let mut s = String::new();
                n.write_json(&mut s);
                let _ = n.to_text();
                let _ = n.truthy();
            }
            let _ = (a.lt(b), a.ge(b), a.same(b));
            let _ = uc_text(&v);
            let _ = truthy(&v);
        }

        #[test]
        fn trunc_agrees_with_trunc(d in -4.0e18_f64..4.0e18) {
            prop_assert_eq!(int_to_f64(trunc_to_i64(d)).to_bits(), d.trunc().to_bits() & !(1 << 63) | (if d.trunc() < 0.0 { 1 << 63 } else { 0 }));
        }

        #[test]
        fn exact_integers_round_trip(i in -(1_i64 << 53)..(1_i64 << 53)) {
            prop_assert_eq!(trunc_to_i64(int_to_f64(i)), i);
        }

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
