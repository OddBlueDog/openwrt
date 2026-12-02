//! JSON as ucode writes it (`sprintf('%J', v)`), byte for byte.
//!
//! The ucode code these features replace wrote their state files, and
//! checked some sizes (Home's layout: 4096 bytes), with ucode's formatting:
//! spaces inside braces (`{ "a": 1 }`, `[ ]` when empty), doubles as C's
//! `%.14g` with `.0` added when that looks like an integer (`45.0`, `1e+20`),
//! strings with only `"`, `\` and control characters escaped (`/` and UTF-8
//! as they are). Keys stay in insertion order (`serde_json`'s
//! `preserve_order`), as ucode's objects keep theirs. Checked against ucode
//! 2026.01.16 in the QEMU VM. [`to_string_pretty`] is `%.J`, [`parse`] is
//! ucode's `json(text)` (json-c's lenient reading).

use std::fmt::Write as _;

use serde_json::{Map, Number, Value};

mod parse;
pub use parse::parse;

/// `v` as `sprintf('%J', v)` writes it.
pub fn to_string(v: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, v, true);
    out
}

/// Appends `v` as `sprintf('%J', v)` into `out`.
pub fn write_to(out: &mut String, v: &Value) {
    write_value(out, v, true);
}

/// `v` as compact JSON (no spaces around delimiters, preserving `%J`'s
/// double formatting — unlike stripping spaces post-serialization, spaces
/// inside string values are kept intact).
pub fn to_compact_string(v: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, v, false);
    out
}

/// Appends `v` as compact JSON into `out`.
pub fn write_compact_to(out: &mut String, v: &Value) {
    write_value(out, v, false);
}

/// `v` as `sprintf('%.J', v)` writes it: one member a line, indented with
/// tabs, an empty object or array as `{`, a newline and its `}` (at the
/// container's own indent). Scalars as [`to_string`].
pub fn to_string_pretty(v: &Value) -> String {
    let mut out = String::new();
    write_pretty(&mut out, v, 0);
    out
}

fn indent(out: &mut String, level: usize) {
    for _ in 0..level {
        out.push('\t');
    }
}

fn write_pretty(out: &mut String, v: &Value, level: usize) {
    let inner = level.saturating_add(1);
    match v {
        Value::Array(items) => {
            out.push_str("[\n");
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(",\n");
                }
                indent(out, inner);
                write_pretty(out, item, inner);
            }
            if !items.is_empty() {
                out.push('\n');
            }
            indent(out, level);
            out.push(']');
        }
        Value::Object(map) => {
            out.push_str("{\n");
            for (i, (k, item)) in map.iter().enumerate() {
                if i > 0 {
                    out.push_str(",\n");
                }
                indent(out, inner);
                write_string(out, k);
                out.push_str(": ");
                write_pretty(out, item, inner);
            }
            if !map.is_empty() {
                out.push('\n');
            }
            indent(out, level);
            out.push('}');
        }
        other => write_value(out, other, true),
    }
}

fn write_value(out: &mut String, v: &Value, spaced: bool) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => write_number(out, n),
        Value::String(s) => write_string(out, s),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if spaced {
                    out.push_str(if i == 0 { " " } else { ", " });
                } else if i > 0 {
                    out.push(',');
                }
                write_value(out, item, spaced);
            }
            out.push_str(if spaced { " ]" } else { "]" });
        }
        Value::Object(map) => write_object(out, map, spaced),
    }
}

fn write_object(out: &mut String, map: &Map<String, Value>, spaced: bool) {
    out.push('{');
    for (i, (k, v)) in map.iter().enumerate() {
        if spaced {
            out.push_str(if i == 0 { " " } else { ", " });
        } else if i > 0 {
            out.push(',');
        }
        write_string(out, k);
        out.push_str(if spaced { ": " } else { ":" });
        write_value(out, v, spaced);
    }
    out.push_str(if spaced { " }" } else { "}" });
}

/// Fixed-size stack buffer for formatting numbers without heap allocation.
struct StackBuf {
    buf: [u8; 64],
    len: usize,
}

impl StackBuf {
    const fn new() -> Self {
        Self {
            buf: [0; 64],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        std::str::from_utf8(self.buf.get(..self.len).unwrap_or_default()).unwrap_or_default()
    }
}

impl std::fmt::Write for StackBuf {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let bytes = s.as_bytes();
        let end = self.len.checked_add(bytes.len()).ok_or(std::fmt::Error)?;
        let dst = self.buf.get_mut(self.len..end).ok_or(std::fmt::Error)?;
        dst.copy_from_slice(bytes);
        self.len = end;
        Ok(())
    }
}

fn write_number(out: &mut String, n: &Number) {
    if let Some(i) = n.as_i64() {
        write!(out, "{i}").unwrap_or(());
    } else if let Some(u) = n.as_u64() {
        write!(out, "{u}").unwrap_or(());
    } else if let Some(f) = n.as_f64() {
        write_double(out, f);
    }
}

/// Appends `s` as a JSON string, escaped as ucode escapes it (for writers
/// that build their JSON as they go).
pub fn write_str(out: &mut String, s: &str) {
    write_string(out, s);
}

fn write_double(out: &mut String, f: f64) {
    if f.is_nan() {
        out.push_str("\"NaN\"");
        return;
    }
    if f.is_infinite() {
        out.push_str(if f < 0.0 { "-1e309" } else { "1e309" });
        return;
    }
    let start = out.len();
    write_g14(out, f);
    if !out.get(start..).unwrap_or_default().contains(['.', 'e']) {
        out.push_str(".0");
    }
}

fn write_g14(out: &mut String, f: f64) {
    const PRECISION: i32 = 14;
    if f.is_nan() {
        out.push_str("NaN");
        return;
    }
    if f.is_infinite() {
        out.push_str(if f < 0.0 { "-Infinity" } else { "Infinity" });
        return;
    }
    if f == 0.0 {
        out.push_str(if f.is_sign_negative() { "-0" } else { "0" });
        return;
    }
    // 14 significant digits, in exponent form, to learn the exponent after
    // rounding (formatted on the stack to avoid heap allocation)
    let mut sci_buf = StackBuf::new();
    let sci_owned;
    let sci = if write!(sci_buf, "{f:.13e}").is_ok() {
        sci_buf.as_str()
    } else {
        sci_owned = format!("{f:.13e}");
        sci_owned.as_str()
    };
    let (mantissa, exp) = sci.split_once('e').unwrap_or((sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    if (-4..PRECISION).contains(&exp) {
        let decimals =
            usize::try_from(PRECISION.saturating_sub(1).saturating_sub(exp)).unwrap_or(0);
        let mut dec_buf = StackBuf::new();
        if write!(dec_buf, "{f:.decimals$}").is_ok() {
            out.push_str(trim_fraction(dec_buf.as_str()));
        } else {
            out.push_str(trim_fraction(&format!("{f:.decimals$}")));
        }
    } else {
        let mantissa = trim_fraction(mantissa);
        let sign = if exp < 0 { '-' } else { '+' };
        write!(out, "{mantissa}e{sign}{:02}", exp.unsigned_abs()).unwrap_or(());
    }
}

/// A double as ucode prints it: `%.14g`, then `.0` if that reads as an
/// integer. NaN is the string `"NaN"` and an infinity `1e309` or `-1e309`
/// (ucode 2026.01.16, checked in the VM), so the JSON still parses.
pub fn double(f: f64) -> String {
    let mut out = String::with_capacity(24);
    write_double(&mut out, f);
    out
}

/// C's `%.14g`: how ucode writes a double in a string (`${v}`).
pub fn g14(f: f64) -> String {
    let mut out = String::with_capacity(24);
    write_g14(&mut out, f);
    out
}

/// `1.2300` → `1.23`, `5.000` → `5`.
fn trim_fraction(s: &str) -> &str {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.')
    } else {
        s
    }
}

fn write_string(out: &mut String, s: &str) {
    out.push('"');
    let bytes = s.as_bytes();
    let mut start = 0;
    for (i, &b) in bytes.iter().enumerate() {
        let esc = match b {
            b'"' => Some("\\\""),
            b'\\' => Some("\\\\"),
            b'\n' => Some("\\n"),
            b'\t' => Some("\\t"),
            b'\r' => Some("\\r"),
            0x08 => Some("\\b"),
            0x0c => Some("\\f"),
            0x00..=0x1f => None,
            _ => continue,
        };
        if let Some(chunk) = s.get(start..i) {
            out.push_str(chunk);
        }
        if let Some(e) = esc {
            out.push_str(e);
        } else {
            // writing to a String can't fail
            write!(out, "\\u{b:04x}").unwrap_or(());
        }
        start = i.saturating_add(1);
    }
    if let Some(tail) = s.get(start..) {
        out.push_str(tail);
    }
    out.push('"');
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::approx_constant,
    reason = "tests (3.14159265358979 is one of the VM's cases, not PI)"
)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn objects_and_arrays_as_ucode_spaces_them() {
        let v = json!({"widgets": [{"id": "a-b", "size": {"w": 1, "h": 2}}], "arr": [], "o": {}});
        assert_eq!(
            to_string(&v),
            r#"{ "widgets": [ { "id": "a-b", "size": { "w": 1, "h": 2 } } ], "arr": [ ], "o": { } }"#
        );
    }

    #[test]
    fn numbers_as_the_vm_printed_them() {
        // ucode 2026.01.16's own output for these, in the QEMU VM
        let cases = [
            (1e20, "1e+20"),
            (1e21, "1e+21"),
            (0.000_001, "1e-06"),
            (1e-7, "1e-07"),
            (123_456_789.123, "123456789.123"),
            (-0.0, "-0.0"),
            (100.0, "100.0"),
            (1.5e300, "1.5e+300"),
            (0.1 + 0.2, "0.3"),
            (3.141_592_653_589_79, "3.1415926535898"),
            (1e15, "1e+15"),
            (1e16, "1e+16"),
            (25.5, "25.5"),
            (45.0, "45.0"),
            (-4.5, "-4.5"),
        ];
        for (f, want) in cases {
            assert_eq!(double(f), want, "{f}");
        }
        assert_eq!(
            to_string(&json!([
                12_345_678_901_234_567_890_u64,
                -3,
                9_007_199_254_740_993_i64
            ])),
            "[ 12345678901234567890, -3, 9007199254740993 ]"
        );
    }

    #[test]
    fn non_finite_as_ucode() {
        assert_eq!(double(f64::NAN), "\"NaN\"");
        assert_eq!(double(f64::INFINITY), "1e309");
        assert_eq!(double(f64::NEG_INFINITY), "-1e309");
    }

    #[test]
    fn strings_as_the_vm_printed_them() {
        let s = "a\nb\tc\r\u{7f}\u{8}\u{c}\u{1f600}</q\"\\\u{1}";
        assert_eq!(
            to_string(&json!(s)),
            "\"a\\nb\\tc\\r\u{7f}\\b\\f\u{1f600}</q\\\"\\\\\\u0001\""
        );
        let mut buf = String::new();
        write_to(
            &mut buf,
            &json!({"a": [1.0, 9.93, 1e-5, -0.0, 1e14], "s": "plain"}),
        );
        assert_eq!(
            buf,
            to_string(&json!({"a": [1.0, 9.93, 1e-5, -0.0, 1e14], "s": "plain"}))
        );
        let mut compact = String::new();
        write_compact_to(&mut compact, &json!({"k": [0.0, 12.5, "x y"]}));
        assert_eq!(compact, "{\"k\":[0.0,12.5,\"x y\"]}");
    }
}
