//! ucode's value rules for JSON from files and arguments.
//!
//! Covers banIP's runtime and report and the monitor's state: truthiness,
//! `+x`, `${x}`, `trim`, and `split(trim(x), /[ \t]+/)`.

use milkflint_core::uc::{self, Num};
pub use milkflint_core::uc::{
    c_str, ltrim, plus, prop as get, rtrim, split_blank, trim, truthy, uniq,
};
use milkflint_sys::uci::UciValue;
use serde_json::Value;

/// `v.key`, `null` when missing.
pub fn field(v: Option<&Value>, key: &str) -> Value {
    get(v, key).cloned().unwrap_or(Value::Null)
}

/// `v.key ?? other` (only `null` and missing give way).
pub fn or(v: Option<&Value>, other: Value) -> Value {
    match v {
        None | Some(Value::Null) => other,
        Some(x) => x.clone(),
    }
}

/// A number as a reply holds it (NaN, which JSON can't, as `null`).
pub fn num(n: Num) -> Value {
    n.to_json().unwrap_or(Value::Null)
}

/// `${v}`.
pub fn template(v: Option<&Value>) -> String {
    uc::template(v)
}

/// The plugin's `as_list(v)`: a list as it is, a single value's words.
pub fn as_list(v: Option<&UciValue>) -> Vec<String> {
    match v {
        Some(UciValue::List(l)) => l.clone(),
        Some(UciValue::Single(s)) if !s.is_empty() => split_blank(trim(s))
            .into_iter()
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

/// [`as_list`] for a JSON value (an option's value as `current()` has it).
pub fn as_list_value(v: Option<&Value>) -> Vec<Value> {
    match v {
        Some(Value::Array(a)) => a.clone(),
        Some(Value::String(s)) if !s.is_empty() => split_blank(trim(s))
            .into_iter()
            .map(|w| Value::String(w.to_owned()))
            .collect(),
        // a number or a boolean: ucode splits its text
        Some(x @ (Value::Number(_) | Value::Bool(_))) => {
            let text = template(Some(x));
            split_blank(trim(&text))
                .into_iter()
                .map(|w| Value::String(w.to_owned()))
                .collect()
        }
        _ => Vec::new(),
    }
}

/// A uci value as ucode's cursor gives it.
pub fn uci_value(v: Option<&UciValue>) -> Value {
    v.map_or(Value::Null, UciValue::to_ucode)
}

/// `int(a / b)` for ucode integers: an integer division, toward zero.
pub const fn idiv(a: i64, b: i64) -> i64 {
    match a.checked_div(b) {
        Some(q) => q,
        None => 0,
    }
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
    fn splits_as_ucode() {
        assert_eq!(split_blank(""), [""]);
        assert_eq!(split_blank("a  b\tc"), ["a", "b", "c"]);
        assert_eq!(split_blank("a b\0 c"), ["a", "b"]);
        assert_eq!(
            as_list(Some(&UciValue::Single(" a  b ".into()))),
            ["a", "b"]
        );
        assert_eq!(as_list(Some(&UciValue::Single("   ".into()))), [""]);
        assert_eq!(
            as_list(Some(&UciValue::Single(String::new()))),
            Vec::<String>::new()
        );
        assert_eq!(as_list(None), Vec::<String>::new());
    }

    #[test]
    fn values() {
        assert!(truthy(Some(&json!("0"))));
        assert!(!truthy(Some(&json!(0))));
        assert!(!truthy(Some(&json!(""))));
        assert!(truthy(Some(&json!([]))));
        assert_eq!(plus(Some(&json!("12"))), Num::Int(12));
        assert_eq!(plus(None), Num::Int(0));
        assert_eq!(plus(Some(&json!(true))), Num::Int(1));
        assert!(matches!(plus(Some(&json!([]))), Num::NaN));
        assert_eq!(idiv(7, 2), 3);
        assert_eq!(idiv(-7, 2), -3);
        assert_eq!(idiv(1, 0), 0);
    }
}
