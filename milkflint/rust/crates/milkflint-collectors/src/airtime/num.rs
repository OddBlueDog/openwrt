//! The policy's numbers and texts, which are ucode's.
//!
//! A number is an integer or a double ([`Num`]), which shows in the state
//! file (`45` or `45.0`), with ucode's arithmetic (an integer divided by an
//! integer is one), comparisons (`null` as 0) and `min`/`max` (the first of
//! equals), so the state is the ucode service's byte for byte.

use std::cmp::Ordering;

use milkflint_core::ucjson;
use serde_json::Value;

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

/// One or more digits and nothing else.
pub(super) fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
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
    use milkflint_core::uc::truthy;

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
    fn numbers_past_64_bits() {
        let past = json!(u64::MAX);
        assert_eq!(Num::of(&past), Num::Int(i64::MAX));
        assert_eq!(uc_text(&past), "18446744073709551615");
        assert_eq!(uc_text(&json!(-7)), "-7");
        assert_eq!(Num::Dbl(2.5).to_value(), json!(2.5));
        assert_eq!(Num::Dbl(f64::NAN).to_value(), json!(null));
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

    fn any_num() -> impl Strategy<Value = Num> {
        prop_oneof![
            Just(Num::Null),
            any::<i64>().prop_map(Num::Int),
            any::<f64>().prop_map(Num::Dbl)
        ]
    }

    proptest! {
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
    }
}
