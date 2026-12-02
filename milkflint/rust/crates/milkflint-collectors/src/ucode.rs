//! ucode's value rules where the ported code's results depend on them.
//!
//! How it compares, adds, indexes and converts the values it reads from
//! files it doesn't control. Checked in the QEMU VM (ucode 2026.01.16).

use milkflint_core::uc::{self, number};
use serde_json::{Number, Value};

/// A ucode exception ("left-hand side expression is not an array or
/// object"): rpcd answers the call with `UnknownError`, a tool stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Throw;

/// A whole number of JSON (`type(v) == 'int'`: `2.0` is a double).
pub fn whole(v: &Value) -> Option<i128> {
    uc::whole(v)
}

/// ucode's `a > b`: text against text by its bytes, whole numbers exactly,
/// anything else as numbers (NaN is never greater).
pub fn greater(a: &Value, b: &Value) -> bool {
    if let (Value::String(x), Value::String(y)) = (a, b) {
        return x.as_bytes() > y.as_bytes();
    }
    if let (Some(x), Some(y)) = (whole(a), whole(b)) {
        return x > y;
    }
    number(Some(a)) > number(Some(b))
}

/// ucode's `a >= b`, by the same rules as [`greater`].
pub fn greater_or_equal(a: &Value, b: &Value) -> bool {
    if let (Value::String(x), Value::String(y)) = (a, b) {
        return x.as_bytes() >= y.as_bytes();
    }
    if let (Some(x), Some(y)) = (whole(a), whole(b)) {
        return x >= y;
    }
    number(Some(a)) >= number(Some(b))
}

/// ucode's `a - b` as a sort's comparator sees it: by number.
pub fn compare(a: &Value, b: &Value) -> std::cmp::Ordering {
    if let (Some(x), Some(y)) = (whole(a), whole(b)) {
        return x.cmp(&y);
    }
    number(Some(a))
        .partial_cmp(&number(Some(b)))
        .unwrap_or(std::cmp::Ordering::Equal)
}

/// ucode's `max(...values)`: the first, replaced by each one greater than
/// it; `null` for none.
pub fn max(values: &[Value]) -> Value {
    let mut best: Option<&Value> = None;
    for v in values {
        if best.is_none_or(|b| greater(v, b)) {
            best = Some(v);
        }
    }
    best.cloned().unwrap_or(Value::Null)
}

/// A whole number as JSON: 64-bit when it fits, else unsigned (ucode's
/// integers go up to 2^64 - 1), else a double.
#[allow(
    clippy::cast_precision_loss,
    reason = "past 2^64 ucode's own arithmetic is a double too"
)]
pub fn int_json(n: i128) -> Value {
    if let Ok(i) = i64::try_from(n) {
        return Value::Number(i.into());
    }
    if let Ok(u) = u64::try_from(n) {
        return Value::Number(u.into());
    }
    Number::from_f64(n as f64).map_or(Value::Null, Value::Number)
}

/// ucode's `a + b`: text joins when either side is text; numbers (with
/// `null` 0 and booleans 0/1) add, whole ones exactly; anything else is
/// NaN, here `null` (JSON has no NaN).
pub fn add(a: &Value, b: &Value) -> Value {
    if matches!(a, Value::String(_)) || matches!(b, Value::String(_)) {
        return Value::String(uc::template(Some(a)) + &uc::template(Some(b)));
    }
    let as_int = |v: &Value| match v {
        Value::Null => Some(0),
        Value::Bool(x) => Some(i128::from(u8::from(*x))),
        other => whole(other),
    };
    if let (Some(x), Some(y)) = (as_int(a), as_int(b)) {
        return int_json(x.saturating_add(y));
    }
    if matches!(a, Value::Array(_) | Value::Object(_))
        || matches!(b, Value::Array(_) | Value::Object(_))
    {
        return Value::Null;
    }
    Number::from_f64(number(Some(a)) + number(Some(b))).map_or(Value::Null, Value::Number)
}

/// ucode's `a - b`: numbers only (text by its number, `null` 0, booleans
/// 0/1), whole ones exactly; NaN (here `null`) for anything else.
pub fn sub(a: &Value, b: &Value) -> Value {
    let as_int = |v: &Value| match v {
        Value::Null => Some(0),
        Value::Bool(x) => Some(i128::from(u8::from(*x))),
        Value::String(t) => t.trim().parse::<i64>().ok().map(i128::from),
        other => whole(other),
    };
    if let (Some(x), Some(y)) = (as_int(a), as_int(b)) {
        return int_json(x.saturating_sub(y));
    }
    Number::from_f64(number(Some(a)) - number(Some(b))).map_or(Value::Null, Value::Number)
}

/// `v[i]`: an array's element, an object's key `"i"`.
///
/// # Errors
/// ucode throws for anything else.
pub fn index(v: &Value, i: usize) -> Result<Value, Throw> {
    Ok(index_ref(v, i)?.cloned().unwrap_or(Value::Null))
}

/// `&v[i]`: an array's element or an object's key `"i"`, without cloning.
///
/// # Errors
/// ucode throws for anything else.
pub fn index_ref(v: &Value, i: usize) -> Result<Option<&Value>, Throw> {
    match v {
        Value::Array(a) => Ok(a.get(i)),
        Value::Object(o) => {
            let key = match i {
                0 => "0",
                1 => "1",
                2 => "2",
                3 => "3",
                _ => return Ok(o.get(&i.to_string())),
            };
            Ok(o.get(key))
        }
        _ => Err(Throw),
    }
}

/// `v.name`: an object's field, `null` of an array.
///
/// # Errors
/// ucode throws for anything else (`null` too).
pub fn field<'a>(v: &'a Value, name: &str) -> Result<Option<&'a Value>, Throw> {
    match v {
        Value::Object(o) => Ok(o.get(name)),
        Value::Array(_) => Ok(None),
        _ => Err(Throw),
    }
}

/// ucode's `int(text)`: blanks, a sign, decimal digits, the rest ignored;
/// `None` (NaN) without digits. Out of range saturates.
pub fn int_of_text(s: &str) -> Option<i64> {
    let s = s.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    let (negative, digits) = match s.as_bytes().first() {
        Some(b'-') => (true, s.get(1..).unwrap_or_default()),
        Some(b'+') => (false, s.get(1..).unwrap_or_default()),
        _ => (false, s),
    };
    let mut mag: u64 = 0;
    let mut any = false;
    for b in digits.bytes().take_while(u8::is_ascii_digit) {
        any = true;
        mag = mag
            .saturating_mul(10)
            .saturating_add(u64::from(b.saturating_sub(b'0')));
    }
    any.then(|| {
        if negative {
            if mag >= i64::MIN.unsigned_abs() {
                i64::MIN
            } else {
                i64::try_from(mag).map_or(i64::MIN, i64::saturating_neg)
            }
        } else {
            i64::try_from(mag).unwrap_or(i64::MAX)
        }
    })
}

/// ucode's `int(v)`: `None` for NaN.
#[allow(
    clippy::cast_possible_truncation,
    reason = "`as` saturates, as ucode's conversion of a double does"
)]
pub fn int_of(v: Option<&Value>) -> Option<i64> {
    match v {
        None | Some(Value::Null) => Some(0),
        Some(Value::Bool(b)) => Some(i64::from(*b)),
        Some(Value::String(s)) => int_of_text(s),
        Some(Value::Number(n)) => n.as_i64().or_else(|| {
            n.as_u64().map(|_| i64::MAX).or_else(|| {
                n.as_f64()
                    .filter(|f| f.is_finite())
                    .map(|f| f.trunc() as i64)
            })
        }),
        Some(_) => None,
    }
}

/// `+text` (ucode's number of a string a program printed): whole when it
/// has no fraction or exponent, else a double.
pub fn parse_number(s: &str) -> Option<Value> {
    let body = s.strip_prefix('-').unwrap_or(s);
    if !body.is_empty() && body.bytes().all(|b| b.is_ascii_digit()) {
        if s.starts_with('-') {
            if let Ok(n) = s.parse::<i64>() {
                return Some(Value::Number(n.into()));
            }
        } else if let Ok(n) = s.parse::<u64>() {
            return Some(Value::Number(n.into()));
        }
    }
    s.parse::<f64>()
        .ok()
        .and_then(Number::from_f64)
        .map(Value::Number)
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
    use milkflint_core::ucjson;
    use proptest::prelude::*;
    use serde_json::json;

    #[test]
    fn as_the_vm_answered() {
        // ucode 2026.01.16: [ int("0x10"), int("010"), int("7.9"), int("-3"),
        // int("+4"), int(""), int(" "), int(null), int(" 12 "), int("12abc"),
        // int(true), int(7.9), int(-7.9), int("1e3") ] =
        // [ 0, 10, 7, -3, 4, NaN, NaN, 0, 12, 12, 1, 7, -7, 1 ]
        let got: Vec<Option<i64>> = [
            json!("0x10"),
            json!("010"),
            json!("7.9"),
            json!("-3"),
            json!("+4"),
            json!(""),
            json!(" "),
            json!(null),
            json!(" 12 "),
            json!("12abc"),
            json!(true),
            json!(7.9),
            json!(-7.9),
            json!("1e3"),
        ]
        .iter()
        .map(|v| int_of(Some(v)))
        .collect();
        assert_eq!(
            got,
            [
                Some(0),
                Some(10),
                Some(7),
                Some(-3),
                Some(4),
                None,
                None,
                Some(0),
                Some(12),
                Some(12),
                Some(1),
                Some(7),
                Some(-7),
                Some(1)
            ]
        );
        // [ null + 900, "abc" + 900, true + 900, 1.5 + 900 ] =
        // [ 900, "abc900", 901, 901.5 ]
        assert_eq!(add(&json!(null), &json!(900)), json!(900));
        assert_eq!(add(&json!("abc"), &json!(900)), json!("abc900"));
        assert_eq!(add(&json!(true), &json!(900)), json!(901));
        assert_eq!(add(&json!(1.5), &json!(900)), json!(901.5));
        // lost = 0; lost += null; lost += "3"; lost += 2: "032"
        let lost = add(&add(&add(&json!(0), &json!(null)), &json!("3")), &json!(2));
        assert_eq!(lost, json!("032"));
        // 9223372036854775807 + 1 = 9223372036854775808
        assert_eq!(
            add(&json!(i64::MAX), &json!(1)),
            json!(9_223_372_036_854_775_808_u64)
        );
        assert_eq!(sub(&json!(5), &json!("2")), json!(3));
        assert_eq!(sub(&json!(5), &json!(1.5)), json!(3.5));
        assert_eq!(sub(&json!(5), &json!("x")), json!(null));
        assert_eq!(
            sub(&json!(0), &json!(i64::MIN)),
            json!(9_223_372_036_854_775_808_u64)
        );
        // [ max(1.5, "3", 2), max("abc", 1), max(1, "abc"), max(null, 1),
        // max(1, null) ] = [ "3", "abc", 1, 1, 1 ]
        assert_eq!(max(&[json!(1.5), json!("3"), json!(2)]), json!("3"));
        assert_eq!(max(&[json!("abc"), json!(1)]), json!("abc"));
        assert_eq!(max(&[json!(1), json!("abc")]), json!(1));
        assert_eq!(max(&[json!(null), json!(1)]), json!(1));
        assert_eq!(max(&[json!(1), json!(null)]), json!(1));
        assert_eq!(max(&[]), json!(null));
        // sort([3, "2", null, 1.5, "abc"], (a, b) => a - b) = [ null, 1.5, "2", 3, "abc" ]
        let mut v = vec![json!(3), json!("2"), json!(null), json!(1.5)];
        v.sort_by(compare);
        assert_eq!(v, vec![json!(null), json!(1.5), json!("2"), json!(3)]);
        // [ "10" > 9, null > -1, "abc" > 1, [1] > 0, true > 0 ] = [ true, true, false, false, true ]
        assert!(greater(&json!("10"), &json!(9)));
        assert!(greater(&json!(null), &json!(-1)));
        assert!(!greater(&json!("abc"), &json!(1)));
        assert!(!greater(&json!([1]), &json!(0)));
        assert!(greater(&json!(true), &json!(0)));
    }

    #[test]
    fn fields_and_indexes() {
        assert_eq!(field(&json!({"t": 1}), "t"), Ok(Some(&json!(1))));
        assert_eq!(field(&json!([1]), "t"), Ok(None));
        assert_eq!(field(&json!("x"), "t"), Err(Throw));
        assert_eq!(field(&json!(null), "t"), Err(Throw));
        assert_eq!(index(&json!([7, 8]), 1), Ok(json!(8)));
        assert_eq!(index(&json!({"0": 5}), 0), Ok(json!(5)));
        assert_eq!(index(&json!({}), 0), Ok(json!(null)));
        assert_eq!(index(&json!(5), 0), Err(Throw));
        assert_eq!(uc::prop(Some(&json!("x")), "t"), None);
    }

    #[test]
    fn numbers_a_program_printed() {
        assert_eq!(parse_number("12"), Some(json!(12)));
        assert_eq!(parse_number("0.016"), Some(json!(0.016)));
        assert_eq!(
            parse_number("12.000").map(|v| ucjson::to_string(&v)),
            Some("12.0".to_owned())
        );
        assert_eq!(parse_number(""), None);
        assert_eq!(parse_number("1.2.3"), None);
        assert_eq!(uc::template(Some(&json!(12.0))), "12");
        assert_eq!(uc::template(Some(&json!(1.5))), "1.5");
        assert_eq!(uc::template(Some(&json!([1]))), "[ 1 ]");
    }

    proptest! {
        #[test]
        fn never_panic(s in ".{0,40}") {
            let _ = int_of_text(&s);
            let _ = parse_number(&s);
            let v = Value::String(s);
            let _ = add(&v, &json!(1));
            let _ = greater(&v, &json!(1));
        }
    }
}
