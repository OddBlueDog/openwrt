//! ucode's conversions, for ports that must turn text into numbers as the
//! ucode they replace did. Checked in the VM (ucode 2026.01.16):
//!
//! | ucode | result |
//! | --- | --- |
//! | `+""`, `+"  "`, `+null` | `0` |
//! | `+"12"`, `+" 12\n"` | `12` |
//! | `+"0x10"` | `16` |
//! | `+"1.5"`, `+"1e3"` | `1.5`, `1000.0` (doubles) |
//! | `+"12abc"` | NaN |
//! | `+"9999999999999999999999"` | `18446744073709551615` (saturates) |
//! | `hex("ff")`, `hex("")`, `hex("0f,ff")` | `255`, NaN, NaN |
//! | `hex` of 72 bits of `f` | `9223372036854775807` (saturates) |
//!
//! And its other everyday rules: what `trim` takes off, what `if (v)`
//! counts as true.

use serde_json::{Number, Value};

/// What ucode's `trim`, `ltrim` and `rtrim` take off: space, tab, CR and
/// LF only (not `\v` or `\f`, which `str::trim` would).
const TRIM: [char; 4] = [' ', '\t', '\r', '\n'];

/// ucode's `trim(s)`.
pub fn trim(s: &str) -> &str {
    s.trim_matches(TRIM)
}

/// ucode's `ltrim(s)`.
pub fn ltrim(s: &str) -> &str {
    s.trim_start_matches(TRIM)
}

/// ucode's `rtrim(s)`.
pub fn rtrim(s: &str) -> &str {
    s.trim_end_matches(TRIM)
}

/// ucode's truthiness (`if (v)`, `v ? a : b`, `!v`): `null` (a missing
/// value too), `false`, 0, NaN and `""` are false; everything else is
/// true, an empty array or object too. Takes a `&Value` or an
/// `Option<&Value>`.
pub fn truthy<'a>(v: impl Into<Option<&'a Value>>) -> bool {
    match v.into() {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        // JSON has no NaN: only 0 (and -0.0) is false
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// A number as ucode holds one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Num {
    /// An integer.
    Int(i64),
    /// An integer past `i64::MAX` (ucode's unsigned 64-bit).
    UInt(u64),
    /// A double.
    Double(f64),
    /// Not a number.
    NaN,
}

impl Num {
    /// The number as JSON, `None` for NaN.
    pub fn to_json(self) -> Option<Value> {
        match self {
            Self::Int(i) => Some(Value::from(i)),
            Self::UInt(u) => Some(Value::from(u)),
            Self::Double(f) => Number::from_f64(f).map(Value::Number),
            Self::NaN => None,
        }
    }

    /// As a double (NaN for NaN).
    #[allow(
        clippy::cast_precision_loss,
        reason = "ucode compares these as doubles too"
    )]
    pub const fn as_f64(self) -> f64 {
        match self {
            Self::Int(i) => i as f64,
            Self::UInt(u) => u as f64,
            Self::Double(f) => f,
            Self::NaN => f64::NAN,
        }
    }

    /// As an integer, cut toward zero (`int()`), `None` for NaN.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "ucode's int() cuts toward zero, saturating"
    )]
    pub fn as_i64(self) -> Option<i64> {
        match self {
            Self::Int(i) => Some(i),
            Self::UInt(u) => Some(i64::try_from(u).unwrap_or(i64::MAX)),
            Self::Double(f) if f.is_nan() => None,
            Self::Double(f) => Some(f.trunc() as i64),
            Self::NaN => None,
        }
    }
}

/// `v?.key`: an object's property; nothing of anything else (an array,
/// `null`, a missing value).
pub fn prop<'a>(v: Option<&'a Value>, key: &str) -> Option<&'a Value> {
    v.and_then(Value::as_object).and_then(|o| o.get(key))
}

/// ucode's `+v` of a JSON value: numbers as they are, `null` (and a
/// missing value) and `false` 0, `true` 1, text by [`to_number`], arrays
/// and objects NaN.
pub fn plus(v: Option<&Value>) -> Num {
    match v {
        None | Some(Value::Null) => Num::Int(0),
        Some(Value::Bool(b)) => Num::Int(i64::from(*b)),
        Some(Value::Number(n)) => n
            .as_i64()
            .map(Num::Int)
            .or_else(|| n.as_u64().map(Num::UInt))
            .or_else(|| n.as_f64().map(Num::Double))
            .unwrap_or(Num::NaN),
        Some(Value::String(s)) => to_number(s),
        Some(Value::Array(_) | Value::Object(_)) => Num::NaN,
    }
}

/// A number's truth (`n || x`): neither 0 nor NaN.
pub const fn num_truthy(n: Num) -> bool {
    match n {
        Num::Int(i) => i != 0,
        Num::UInt(u) => u != 0,
        Num::Double(f) => f.is_normal() || f.is_subnormal(),
        Num::NaN => false,
    }
}

/// `v == false` as ucode compares (`0`, `""` and `"0"` too; never `null`).
pub fn loose_false(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => !*b,
        Some(Value::Number(_) | Value::String(_)) => {
            let n = plus(v);
            !matches!(n, Num::NaN) && !num_truthy(n)
        }
        _ => false,
    }
}

/// A JSON value as a double to compare or add, as the collectors' and the
/// dashboard's ports read one.
///
/// [`plus`]'s, but text by Rust's float parser once trimmed of white space
/// (`"0x10"` is NaN, `"inf"` infinite), where [`plus`] reads it as ucode
/// does. The ports that use it were proven against their ucode with it;
/// new code takes `plus(v).as_f64()`.
pub fn number(v: Option<&Value>) -> f64 {
    match v {
        None | Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                0.0
            } else {
                t.parse().unwrap_or(f64::NAN)
            }
        }
        Some(_) => f64::NAN,
    }
}

/// ucode's `+text`.
pub fn to_number(text: &str) -> Num {
    let t = text.trim_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    if t.is_empty() {
        return Num::Int(0);
    }
    let (negative, body) = match t.as_bytes().first() {
        Some(b'-') => (true, t.get(1..).unwrap_or_default()),
        Some(b'+') => (false, t.get(1..).unwrap_or_default()),
        _ => (false, t),
    };
    if let Some(hexits) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        return parse_digits(hexits, 16).map_or(Num::NaN, |u| signed(negative, u));
    }
    if !body.is_empty() && body.bytes().all(|b| b.is_ascii_digit()) {
        return parse_digits(body, 10).map_or(Num::NaN, |u| signed(negative, u));
    }
    // a decimal with a fraction or an exponent (not "inf"/"nan" words)
    let float_chars = body
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-'));
    if float_chars && body.bytes().any(|b| b.is_ascii_digit()) {
        return t.parse::<f64>().map_or(Num::NaN, Num::Double);
    }
    Num::NaN
}

/// Digits in `radix`, saturating at `u64::MAX`; `None` for any other
/// character or none.
fn parse_digits(s: &str, radix: u32) -> Option<u64> {
    if s.is_empty() {
        return None;
    }
    let mut n: u64 = 0;
    for c in s.chars() {
        let d = c.to_digit(radix)?;
        n = n
            .saturating_mul(u64::from(radix))
            .saturating_add(u64::from(d));
    }
    Some(n)
}

fn signed(negative: bool, u: u64) -> Num {
    match (negative, i64::try_from(u)) {
        (false, Ok(i)) => Num::Int(i),
        (false, Err(_)) => Num::UInt(u),
        (true, Ok(i)) => Num::Int(i.saturating_neg()),
        (true, Err(_)) => Num::Int(i64::MIN),
    }
}

/// ucode's `hex(text)`: hex digits (an `0x` first allowed), saturating at
/// `i64::MAX`; `None` (NaN) for anything else.
pub fn hex(text: &str) -> Option<i64> {
    // no white space or sign (`hex(" ff")` is NaN)
    let body = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    parse_digits(body, 16).map(|u| i64::try_from(u).unwrap_or(i64::MAX))
}

/// ucode's `int(text)` for a string.
///
/// C's `strtoll(text, _, 10)`: white space, a sign, then digits; the rest
/// is ignored. `None` (NaN) when no digit comes first or the number doesn't
/// fit. `int(null)` is 0: that's the caller's `unwrap_or(0)`.
///
/// | ucode | result |
/// | --- | --- |
/// | `int("1500 src=")`, `int(" 12")`, `int("+7")` | `1500`, `12`, `7` |
/// | `int("-0")`, `int("0x10")` | `0`, `0` |
/// | `int("abc")`, `int("")`, `int("99999999999999999999")` | NaN |
pub fn int_text(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    let mut i = b
        .iter()
        .take_while(|c| matches!(**c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r'))
        .count();
    let negative = match b.get(i) {
        Some(b'-') => {
            i = i.saturating_add(1);
            true
        }
        Some(b'+') => {
            i = i.saturating_add(1);
            false
        }
        _ => false,
    };
    let digits = b.get(i..).unwrap_or_default();
    let len = digits.iter().take_while(|c| c.is_ascii_digit()).count();
    if len == 0 {
        return None;
    }
    let mut n: i64 = 0;
    for d in digits.get(..len).unwrap_or_default() {
        let v = i64::from(d.wrapping_sub(b'0'));
        n = n.checked_mul(10)?;
        n = if negative {
            n.checked_sub(v)?
        } else {
            n.checked_add(v)?
        };
    }
    Some(n)
}

/// A value as a ucode template string writes it (`${v}`): `null`, `true`,
/// an integer, a double as `%.14g` (`24.0` is `24`), a string as it is, an
/// array or object as `%J` writes it. `None` (a missing property) is
/// `null`.
pub fn template(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => "null".to_owned(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n
            .as_i64()
            .map(|i| i.to_string())
            .or_else(|| n.as_u64().map(|u| u.to_string()))
            .or_else(|| n.as_f64().map(crate::ucjson::g14))
            .unwrap_or_default(),
        Some(other) => crate::ucjson::to_string(other),
    }
}

/// ucode's `substr(text, ofs, len)`, in bytes.
///
/// A negative `ofs` counts from the end; a negative `len` leaves that many
/// bytes off the end; `None` takes the rest. Both are clamped, never an
/// error. A cut through a UTF-8 character is mended as Rust strings need.
pub fn substr(text: &str, ofs: i64, len: Option<i64>) -> String {
    let b = text.as_bytes();
    let total = i64::try_from(b.len()).unwrap_or(i64::MAX);
    let start = if ofs < 0 {
        total.saturating_add(ofs).max(0)
    } else {
        ofs.min(total)
    };
    let rest = total.saturating_sub(start);
    let take = match len {
        None => rest,
        Some(l) if l < 0 => rest.saturating_add(l).max(0),
        Some(l) => l.min(rest),
    };
    let from = usize::try_from(start).unwrap_or(0);
    let to = from.saturating_add(usize::try_from(take).unwrap_or(0));
    String::from_utf8_lossy(b.get(from..to).unwrap_or_default()).into_owned()
}

/// The pattern MilkFlint's plugins use for a file's number:
/// `const n = +trim(s ?? ''); n == n ? n : null` (a missing file is 0).
pub fn num(text: Option<&str>) -> Option<Value> {
    to_number(text.unwrap_or_default()).to_json()
}

/// A whole number of JSON (`type(v) == 'int'`: `2.0` is a double).
pub fn whole(v: &Value) -> Option<i128> {
    match v {
        Value::Number(n) if n.is_i64() => n.as_i64().map(i128::from),
        Value::Number(n) if n.is_u64() => n.as_u64().map(i128::from),
        _ => None,
    }
}

/// `int(x)` of a double: toward zero, saturating (`None` for NaN).
#[allow(
    clippy::cast_possible_truncation,
    reason = "ucode's int() cuts toward zero, saturating"
)]
pub const fn trunc(x: f64) -> Option<i64> {
    if x.is_nan() {
        None
    } else {
        Some(x.trunc() as i64)
    }
}

/// An integer's value as a double (ucode's double arithmetic).
#[allow(clippy::cast_precision_loss, reason = "ucode uses doubles too")]
pub const fn f64_of(i: i64) -> f64 {
    i as f64
}

/// A double as a JSON value (`null` for NaN/infinity).
pub fn double(f: f64) -> Value {
    Number::from_f64(f).map_or(Value::Null, Value::Number)
}

/// What a C function sees of a string: up to its first NUL.
pub fn c_str(s: &str) -> &str {
    s.split('\0').next().unwrap_or_default()
}

/// `split(s, /[ \t]+/)` (a regex split stops at a NUL, as C reads).
pub fn split_blank(s: &str) -> Vec<&str> {
    let s = c_str(s);
    let mut out = Vec::new();
    let mut rest = s;
    loop {
        if let Some(at) = rest.find([' ', '\t']) {
            out.push(rest.get(..at).unwrap_or_default());
            let after = rest.get(at..).unwrap_or_default();
            rest = after.trim_start_matches([' ', '\t']);
        } else {
            out.push(rest);
            return out;
        }
    }
}

/// ucode's `uniq()` of strings: the first of each, in order.
pub fn uniq(items: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    items
        .into_iter()
        .filter(|s| seen.insert(s.clone()))
        .collect()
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

    #[test]
    fn hex_as_ucode() {
        for bad in [" ff", "ff ", "ff\n", "-ff", "+ff", "", "0x"] {
            assert_eq!(hex(bad), None, "{bad:?}");
        }
        assert_eq!(
            (hex("0xff"), hex("0Xff"), hex("ff")),
            (Some(255), Some(255), Some(255))
        );
        assert_eq!(hex("ffffffffffffffffff"), Some(i64::MAX));
    }

    #[test]
    fn numbers_as_json_and_back() {
        use serde_json::json;
        let of = |t: &str| to_number(t);
        assert_eq!(of("7").to_json(), Some(json!(7)));
        assert_eq!(of("18446744073709551615").to_json(), Some(json!(u64::MAX)));
        assert_eq!(of("2.5").to_json(), Some(json!(2.5)));
        assert_eq!(of("x").to_json(), None);
        assert_eq!(of("18446744073709551615").as_i64(), Some(i64::MAX));
        assert_eq!(of("-2.9").as_i64(), Some(-2));
        assert_eq!(Num::Double(f64::NAN).as_i64(), None);
        assert_eq!(of("x").as_i64(), None);
        assert!((of("3").as_f64() - 3.0).abs() < 1e-9 && of("x").as_f64().is_nan());
        assert!(
            (of("18446744073709551615").as_f64() / 1.844_674_407_370_955_2e19 - 1.0).abs() < 1e-9
        );
        assert!((of("2.5").as_f64() - 2.5).abs() < 1e-9);
        // below i64 a number stops at its end
        assert_eq!(of("-9223372036854775809"), Num::Int(i64::MIN));
        assert_eq!((of("+5"), of("-")), (Num::Int(5), Num::NaN));
        assert_eq!(num(Some(" 12\n")), Some(json!(12)));
        assert_eq!((num(None), num(Some("x"))), (Some(json!(0)), None));
        assert_eq!((whole(&json!(5)), whole(&json!(-5))), (Some(5), Some(-5)));
        assert_eq!(whole(&json!(u64::MAX)), Some(i128::from(u64::MAX)));
        assert_eq!((whole(&json!(2.0)), whole(&json!("5"))), (None, None));
        assert_eq!((trunc(-2.9), trunc(f64::NAN)), (Some(-2), None));
        assert_eq!(trunc(1e300), Some(i64::MAX));
        assert_eq!(
            (double(f64_of(3)), double(f64::NAN)),
            (json!(3.0), json!(null))
        );
    }

    #[test]
    fn what_equals_false() {
        use serde_json::json;
        for v in [
            json!(false),
            json!(0),
            json!(0.0),
            json!(""),
            json!("0"),
            json!(" "),
        ] {
            assert!(loose_false(Some(&v)), "{v}");
        }
        for v in [
            json!(true),
            json!(1),
            json!(u64::MAX),
            json!("x"),
            json!(null),
            json!([]),
            json!({}),
        ] {
            assert!(!loose_false(Some(&v)), "{v}");
        }
        assert!(!loose_false(None));
        assert!(num_truthy(Num::UInt(1)) && num_truthy(Num::Double(1e-310)));
        assert!(!num_truthy(Num::NaN) && !num_truthy(Num::Double(f64::NAN)));
    }

    #[test]
    fn words_and_firsts() {
        assert_eq!(split_blank("a \t b  c"), ["a", "b", "c"]);
        assert_eq!(split_blank(" a "), ["", "a", ""]);
        assert_eq!(split_blank("a\0 b"), ["a"]);
        assert_eq!(split_blank(""), [""]);
        let list = ["b", "a", "b"].map(str::to_owned);
        assert_eq!(uniq(list), ["b", "a"]);
    }

    #[test]
    fn templates_as_ucode() {
        use serde_json::json;
        let t = |v: Value| template(Some(&v));
        assert_eq!(template(None), "null");
        assert_eq!(t(json!(24.0)), "24");
        assert_eq!(t(json!(1e20)), "1e+20");
        assert_eq!(t(json!(0.1_f64 + 0.2_f64)), "0.3");
        assert_eq!(t(json!(-0.0)), "-0");
        assert_eq!(
            t(json!([1, "a", {"b": 2.5}])),
            r#"[ 1, "a", { "b": 2.5 } ]"#
        );
        assert_eq!(t(json!({})), "{ }");
        assert_eq!(t(json!(true)), "true");
        assert_eq!(t(json!("x")), "x");
    }

    #[test]
    fn substr_as_ucode() {
        assert_eq!(substr("abcdef", 2, None), "cdef");
        assert_eq!(substr("abcdef", -2, None), "ef");
        assert_eq!(substr("abcdef", -10, Some(2)), "ab");
        assert_eq!(substr("abcdef", 1, Some(-2)), "bcd");
        assert_eq!(substr("abcdef", 0, Some(-10)), "");
        assert_eq!(substr("abcdef", 10, Some(3)), "");
        assert_eq!(substr("abcdef", 4, Some(100)), "ef");
        assert_eq!(substr("- TERMINATE", 0, Some(-1)), "- TERMINAT");
    }

    #[test]
    fn int_of_text_as_ucode() {
        assert_eq!(int_text("1500 src=1.2.3.4"), Some(1500));
        assert_eq!(int_text(" 12"), Some(12));
        assert_eq!(int_text("+7"), Some(7));
        assert_eq!(int_text("-0"), Some(0));
        assert_eq!(int_text("-12"), Some(-12));
        assert_eq!(int_text("0x10"), Some(0));
        assert_eq!(int_text("abc"), None);
        assert_eq!(int_text(""), None);
        assert_eq!(int_text("-"), None);
        assert_eq!(int_text("99999999999999999999"), None);
        assert_eq!(int_text("9223372036854775807"), Some(i64::MAX));
        assert_eq!(int_text("-9223372036854775808"), Some(i64::MIN));
    }
    use serde_json::json;

    #[test]
    fn as_the_vm_converts() {
        assert_eq!(to_number(""), Num::Int(0));
        assert_eq!(to_number("  "), Num::Int(0));
        assert_eq!(to_number("12\n"), Num::Int(12));
        assert_eq!(to_number("12abc"), Num::NaN);
        assert_eq!(to_number("1.5"), Num::Double(1.5));
        assert_eq!(to_number(" 0x10"), Num::Int(16));
        assert_eq!(to_number("-3"), Num::Int(-3));
        assert_eq!(to_number("1e3"), Num::Double(1000.0));
        assert_eq!(to_number("9999999999999999999999"), Num::UInt(u64::MAX));
        assert_eq!(to_number("inf"), Num::NaN);
        assert_eq!(num(None), Some(json!(0)));
        assert_eq!(num(Some("31232\n")), Some(json!(31232)));
        assert_eq!(num(Some("x")), None);
    }

    #[test]
    fn trims_as_ucode() {
        let s = " \t\r\n\x0b x \x0c\n\r\t ";
        assert_eq!(trim(s), "\x0b x \x0c");
        assert_eq!(ltrim(s), "\x0b x \x0c\n\r\t ");
        assert_eq!(rtrim(s), " \t\r\n\x0b x \x0c");
        assert_eq!((trim(""), trim(" \n")), ("", ""));
    }

    #[test]
    fn truth_as_ucode() {
        for f in [
            json!(null),
            json!(false),
            json!(0),
            json!(0.0),
            json!(-0.0),
            json!(""),
        ] {
            assert!(!truthy(&f), "{f}");
            assert!(!truthy(Some(&f)), "{f}");
        }
        for t in [
            json!(true),
            json!(1),
            json!(-1),
            json!(0.5),
            json!(u64::MAX),
            json!("0"),
            json!(" "),
            json!([]),
            json!({}),
        ] {
            assert!(truthy(&t), "{t}");
        }
        assert!(!truthy(None));
        assert!(Some(&json!(2)).is_some_and(truthy));
    }

    #[test]
    fn values_as_numbers() {
        let p = |v: Value| plus(Some(&v));
        assert_eq!(plus(None), Num::Int(0));
        assert_eq!(p(json!(null)), Num::Int(0));
        assert_eq!(
            (p(json!(false)), p(json!(true))),
            (Num::Int(0), Num::Int(1))
        );
        assert_eq!(p(json!(-3)), Num::Int(-3));
        assert_eq!(p(json!(u64::MAX)), Num::UInt(u64::MAX));
        assert_eq!(p(json!(2.5)), Num::Double(2.5));
        assert_eq!(p(json!(" 0x10 ")), Num::Int(16));
        assert_eq!((p(json!([])), p(json!({}))), (Num::NaN, Num::NaN));
        // the looser reading: text by Rust's parser
        let n = |v: Value| number(Some(&v));
        assert_eq!(
            (number(None), n(json!(null)), n(json!(true))),
            (0.0, 0.0, 1.0)
        );
        assert_eq!(
            (n(json!(" 12 ")), n(json!("")), n(json!(7))),
            (12.0, 0.0, 7.0)
        );
        assert!(n(json!("0x10")).is_nan() && n(json!([])).is_nan());
        assert!(n(json!("inf")).is_infinite());
    }

    #[test]
    fn properties() {
        let o = json!({ "a": 1 });
        assert_eq!(prop(Some(&o), "a"), Some(&json!(1)));
        assert_eq!(prop(Some(&o), "b"), None);
        assert_eq!(prop(Some(&json!([1])), "0"), None);
        assert_eq!(prop(None, "a"), None);
    }

    #[test]
    fn hex_as_the_vm() {
        assert_eq!(hex("ff"), Some(255));
        assert_eq!(hex("e"), Some(14));
        assert_eq!(hex(""), None);
        assert_eq!(hex("0f,ff"), None);
        assert_eq!(hex(&"f".repeat(18)), Some(i64::MAX));
    }
}
