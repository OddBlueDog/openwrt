//! ucode's value rules, where the bench's results depend on them.
//!
//! The bench is kept as ucode kept it (objects in insertion order, numbers
//! as ints or doubles, `null` for what's missing), so it reads, compares
//! and writes its state and its runs' files as the plugin did. Checked in
//! the QEMU VM (ucode 2026.01.16).

use std::cmp::Ordering;

use milkflint_core::uc;
pub use milkflint_core::uc::{double, f64_of as f, trim, trunc, truthy};
use serde_json::{Map, Value};

/// `null`, for lookups that find nothing.
pub static NULL: Value = Value::Null;

/// `v[k]`: `null` when `v` isn't an object or hasn't `k`.
pub fn get<'a>(v: &'a Value, k: &str) -> &'a Value {
    v.as_object().and_then(|o| o.get(k)).unwrap_or(&NULL)
}

/// `v[i]`: `null` when `v` isn't an array or is shorter.
pub fn at(v: &Value, i: usize) -> &Value {
    v.as_array().and_then(|a| a.get(i)).unwrap_or(&NULL)
}

/// `type(v) == 'int'` (`2.0` is a double).
pub fn is_int(v: &Value) -> bool {
    matches!(v, Value::Number(n) if !n.is_f64())
}

/// `type(v) == 'int' || type(v) == 'double'`.
pub const fn is_number(v: &Value) -> bool {
    matches!(v, Value::Number(_))
}

/// `v` as an integer, when it is one.
pub fn int_of(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) if n.is_i64() => n.as_i64(),
        Value::Number(n) if n.is_u64() => Some(i64::MAX),
        _ => None,
    }
}

/// The text of `v`, when it is text.
pub fn str_of(v: &Value) -> Option<&str> {
    v.as_str()
}

/// `+v` as arithmetic and comparisons take it: numbers as they are,
/// `null` and `false` 0, `true` 1, text by its number, anything else NaN.
pub fn num(v: &Value) -> f64 {
    uc::plus(Some(v)).as_f64()
}

/// ucode's `<`, `>` and friends: integers exactly, anything else as doubles
/// (`None`: NaN on a side, which every comparison takes as false).
pub fn compare(a: &Value, b: &Value) -> Option<Ordering> {
    if let (Some(x), Some(y)) = (int_of(a), int_of(b)) {
        return Some(x.cmp(&y));
    }
    if let (Value::String(x), Value::String(y)) = (a, b) {
        return Some(x.as_bytes().cmp(y.as_bytes()));
    }
    num(a).partial_cmp(&num(b))
}

/// `a < b`.
pub fn lt(a: &Value, b: &Value) -> bool {
    compare(a, b) == Some(Ordering::Less)
}

/// `a <= b`.
pub fn le(a: &Value, b: &Value) -> bool {
    matches!(compare(a, b), Some(Ordering::Less | Ordering::Equal))
}

/// `a == b`: `null` only equals `null`, text equals text, arrays and
/// objects only themselves, anything else compares as numbers.
pub fn eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Null, _) | (_, Value::Null) => false,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Array(_) | Value::Object(_), _) | (_, Value::Array(_) | Value::Object(_)) => {
            std::ptr::eq(a, b)
        }
        _ => {
            if let (Some(x), Some(y)) = (int_of(a), int_of(b)) {
                return x == y;
            }
            let (x, y) = (num(a), num(b));
            x == y
        }
    }
}

/// `v == s` for text `s`.
pub fn is(v: &Value, s: &str) -> bool {
    v.as_str() == Some(s)
}

/// `v in list` for a list of words.
pub fn one_of(v: &Value, list: &[&str]) -> bool {
    v.as_str().is_some_and(|s| list.contains(&s))
}

/// `v` as an object to read (empty when it isn't one).
pub fn obj(v: &Value) -> &Map<String, Value> {
    static EMPTY: std::sync::OnceLock<Map<String, Value>> = std::sync::OnceLock::new();
    v.as_object().unwrap_or_else(|| EMPTY.get_or_init(Map::new))
}

/// `v` as a list to read (empty when it isn't one).
pub fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

/// `o[k]` to change: made an object first when it isn't one.
pub fn obj_mut<'a>(o: &'a mut Map<String, Value>, k: &str) -> Option<&'a mut Map<String, Value>> {
    let slot = o.entry(k.to_owned()).or_insert(Value::Null);
    if !slot.is_object() {
        *slot = Value::Object(Map::new());
    }
    slot.as_object_mut()
}

/// `o[k] = v`, the key kept where it was (as ucode's objects keep theirs).
pub fn set(o: &mut Map<String, Value>, k: &str, v: Value) {
    drop(o.insert(k.to_owned(), v));
}

/// `delete o[k]`, the others kept in their order.
pub fn delete(o: &mut Map<String, Value>, k: &str) {
    drop(o.shift_remove(k));
}

/// ucode's `min(a, b)`: the first unless the second is smaller.
pub fn min(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

/// ucode's `max(a, b)`: the first unless the second is larger.
pub fn max(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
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
    use serde_json::json;

    #[test]
    fn truth_and_types() {
        for v in [json!(null), json!(false), json!(0), json!(0.0), json!("")] {
            assert!(!truthy(&v), "{v}");
        }
        for v in [json!([]), json!({}), json!("0"), json!(1), json!(-0.5)] {
            assert!(truthy(&v), "{v}");
        }
        assert!(is_int(&json!(5)) && !is_int(&json!(5.0)) && !is_int(&json!("5")));
    }

    #[test]
    fn comparisons_as_ucode_makes_them() {
        assert!(lt(&json!(null), &json!(1)));
        assert!(le(
            &json!(9_007_199_254_740_993_i64),
            &json!(9_007_199_254_740_993_i64)
        ));
        assert!(!le(
            &json!(9_007_199_254_740_993_i64),
            &json!(9_007_199_254_740_992_i64)
        ));
        assert!(eq(&json!(1), &json!(true)) && eq(&json!("1"), &json!(1)));
        assert!(!eq(&json!(null), &json!(0)) && !eq(&json!("a"), &json!("b")));
        assert!(!eq(&json!([1]), &json!([1])));
        assert!(!lt(&json!("x"), &json!(1)) && !lt(&json!(1), &json!("x")));
    }

    #[test]
    fn objects_keep_their_order() {
        let mut o = Map::new();
        set(&mut o, "a", json!(1));
        set(&mut o, "b", json!(2));
        set(&mut o, "c", json!(3));
        delete(&mut o, "a");
        set(&mut o, "b", json!(5));
        assert_eq!(Value::Object(o).to_string(), r#"{"b":5,"c":3}"#);
        assert_eq!(trunc(-2.7), Some(-2));
        assert!(max(f64::NAN, 3.0).is_nan());
        assert_eq!(trim(" \tx\r\n"), "x");
    }
}
