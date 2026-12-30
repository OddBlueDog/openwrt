//! Numbers as the ucode keeper wrote them: C's `printf` through ucode's
//! `sprintf`, and ucode's own number-to-text in template strings.

use milkflint_core::uc;
pub use milkflint_core::uc::number;
use serde_json::Value;

/// Appends formatted text (ucode's `t += sprintf(...)`).
pub fn add(t: &mut String, args: std::fmt::Arguments<'_>) {
    std::fmt::Write::write_fmt(t, args).unwrap_or(());
}

/// `%.<prec>f`: Rust's formatting rounds as C's does (exactly, ties to
/// even); not-a-number and the infinities as musl writes them.
pub fn fixed(x: f64, prec: usize) -> String {
    if x.is_nan() {
        return if x.is_sign_negative() { "-nan" } else { "nan" }.to_owned();
    }
    if x.is_infinite() {
        return if x < 0.0 { "-inf" } else { "inf" }.to_owned();
    }
    format!("{x:.prec$}")
}

/// `%d` of a ucode number: cut toward zero, not-a-number as 0.
#[allow(
    clippy::cast_possible_truncation,
    reason = "as ucode's conversion: cut toward zero, saturating"
)]
pub const fn int(x: f64) -> i64 {
    if x.is_nan() { 0 } else { x.trunc() as i64 }
}

/// A count as an exact double (counts this size are exact in one).
#[allow(clippy::cast_precision_loss, reason = "counters stay far below 2^53")]
pub const fn dbl(n: i64) -> f64 {
    n as f64
}

/// "640 B", "12 KB", "1.5 MB".
pub fn kb(bytes: f64) -> String {
    if bytes >= 1_048_576.0 {
        return format!("{} MB", fixed(bytes / 1_048_576.0, 1));
    }
    if bytes >= 1024.0 {
        return format!("{} KB", int(bytes / 1024.0));
    }
    format!("{} B", int(bytes))
}

/// "830 us", "1.2 ms".
pub fn ms_of_us(us: f64) -> String {
    if us >= 1000.0 {
        format!("{} ms", fixed(us / 1000.0, 1))
    } else {
        format!("{} us", int(us))
    }
}

/// A rate: "0.2", "830", "12.4k".
pub fn num(n: f64) -> String {
    if n >= 10_000.0 {
        return format!("{}k", fixed(n / 1000.0, 1));
    }
    if n > 0.0 && n < 9.95 {
        fixed(n, 1)
    } else {
        fixed(n, 0)
    }
}

/// Bits per second: "640 kbit/s", "92.4 Mbit/s".
pub fn bits(bps: f64) -> String {
    if bps >= 1_000_000.0 {
        format!("{} Mbit/s", fixed(bps / 1_000_000.0, 1))
    } else {
        format!("{} kbit/s", fixed(bps / 1000.0, 0))
    }
}

/// "1h 05m", "3m 20s".
pub fn span(s: i64) -> String {
    if s >= 3600 {
        format!("{}h {:02}m", s / 3600, s % 3600 / 60)
    } else {
        format!("{}m {:02}s", s / 60, s % 60)
    }
}

/// "230 ms", "3.21 s" (a lookup's time).
pub fn took(ms: i64) -> String {
    if ms >= 1000 {
        format!("{} s", fixed(dbl(ms) / 1000.0, 2))
    } else {
        format!("{ms} ms")
    }
}

/// A JSON value as `sprintf('%s', v)` writes it: as a template string does
/// ([`uc::template`]), but `null` is `(null)`.
pub fn s_arg(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => "(null)".to_owned(),
        Some(other) => uc::template(Some(other)),
    }
}

/// ucode's `int(text)` ([`milkflint_core::uc::int_text`], C's `strtoll`):
/// white space, a sign, decimal digits up to the first other byte; `None`
/// (NaN) for no digits or too many.
pub fn int_of(text: &[u8]) -> Option<i64> {
    // strtoll reads only the leading ASCII
    let end = text
        .iter()
        .position(|b| !b.is_ascii())
        .unwrap_or(text.len());
    let ascii = std::str::from_utf8(text.get(..end).unwrap_or_default()).unwrap_or_default();
    uc::int_text(ascii)
}

/// ucode's `hex(text)`.
///
/// An optional `0x`, then hex digits and nothing else (no white space
/// either, unlike [`milkflint_core::uc::hex`]), saturating at `i64::MAX`;
/// `None` (NaN) otherwise. Checked in the VM: `hex(" ff")` and
/// `hex("ff\n")` are NaN.
pub fn hex(text: &[u8]) -> Option<i64> {
    let body = text
        .strip_prefix(b"0x")
        .or_else(|| text.strip_prefix(b"0X"))
        .unwrap_or(text);
    if body.is_empty() {
        return None;
    }
    let mut n: u64 = 0;
    for b in body {
        let d = char::from(*b).to_digit(16)?;
        n = n.saturating_mul(16).saturating_add(u64::from(d));
    }
    Some(i64::try_from(n).unwrap_or(i64::MAX))
}

/// ucode's `trim()`: spaces, tabs, carriage returns and newlines.
pub fn trim(s: &[u8]) -> &[u8] {
    let ws = |b: &u8| matches!(b, b' ' | b'\t' | b'\r' | b'\n');
    let start = s.iter().position(|b| !ws(b)).unwrap_or(s.len());
    let end = s
        .iter()
        .rposition(|b| !ws(b))
        .map_or(start, |e| e.saturating_add(1));
    s.get(start..end.max(start)).unwrap_or_default()
}

/// `split(trim(readfile(path) ?? ''), '\n')`.
pub fn lines_of(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    trim(text).split(|b| *b == b'\n')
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

    /// What `sprintf` wrote in the VM (ucode 2026.01.16, musl).
    #[test]
    fn as_ucode_printed_them() {
        assert_eq!(fixed(9.94, 1), "9.9");
        assert_eq!(fixed(9.95, 0), "10");
        assert_eq!(fixed(0.5, 0), "0");
        assert_eq!(fixed(1.5, 0), "2");
        assert_eq!(fixed(2.5, 0), "2");
        assert_eq!(fixed(0.05, 1), "0.1");
        assert_eq!(fixed(f64::NAN, 0), "nan");
        assert_eq!(fixed(f64::INFINITY, 0), "inf");
        assert_eq!(fixed(f64::NEG_INFINITY, 0), "-inf");
        assert_eq!(format!("{}k", fixed(12345.0 / 1000.0, 1)), "12.3k");
        assert_eq!(int(3.99), 3);
        assert_eq!(int(-2.9), -2);
        assert_eq!(int(f64::NAN), 0);
        assert_eq!(kb(512.0), "512 B");
        assert_eq!(kb(1500.0), "1 KB");
        assert_eq!(kb(3_000_000.0), "2.9 MB");
        assert_eq!(kb(-1500.0), "-1500 B");
        assert_eq!(ms_of_us(830.0), "830 us");
        assert_eq!(ms_of_us(1250.0), "1.2 ms");
        assert_eq!(num(0.0), "0");
        assert_eq!(num(0.24), "0.2");
        assert_eq!(num(9.96), "10");
        assert_eq!(num(830.4), "830");
        assert_eq!(num(12_400.0), "12.4k");
        assert_eq!(bits(640_000.0), "640 kbit/s");
        assert_eq!(bits(92_400_000.0), "92.4 Mbit/s");
        assert_eq!(span(3700), "1h 01m");
        assert_eq!(span(200), "3m 20s");
        assert_eq!(took(230), "230 ms");
        assert_eq!(took(3210), "3.21 s");
    }

    #[test]
    fn template_text() {
        assert_eq!(uc::template(Some(&json!(null))), "null");
        assert_eq!(uc::template(Some(&json!(1.5))), "1.5");
        assert_eq!(uc::template(Some(&json!(2.0))), "2");
        assert_eq!(
            uc::template(Some(&json!(10_000_000_000_i64))),
            "10000000000"
        );
        assert_eq!(uc::template(Some(&json!("10.0.2.2"))), "10.0.2.2");
        assert_eq!(s_arg(None), "(null)");
    }

    /// `int()` and `hex()` as the VM's ucode answered them.
    #[test]
    fn ints_and_hex_as_ucode_read_them() {
        assert_eq!(int_of(b"057"), Some(57));
        assert_eq!(int_of(b"0x10"), Some(0));
        assert_eq!(int_of(b"12abc"), Some(12));
        assert_eq!(int_of(b" 12"), Some(12));
        assert_eq!(int_of(b"+5"), Some(5));
        assert_eq!(int_of(b"1e3"), Some(1));
        assert_eq!(int_of(b"-3.7"), Some(-3));
        assert_eq!(int_of(b""), None);
        assert_eq!(int_of(b" "), None);
        assert_eq!(int_of(b"99999999999999999999"), None);
        assert_eq!(int_of(b"\x0b7"), Some(7));
        assert_eq!(int_of(b"-9223372036854775808"), Some(i64::MIN));
        assert_eq!(int_of(b"12\xff"), Some(12));
        assert_eq!(hex(b"ffffffffffffffffff"), Some(i64::MAX));
        assert_eq!(hex(b"0x"), None);
        assert_eq!(int_of(b"\t7\n"), Some(7));
        assert_eq!(hex(b"ff"), Some(255));
        assert_eq!(hex(b"0x1f"), Some(31));
        assert_eq!(hex(b"0X1F"), Some(31));
        assert_eq!(hex(b"zz"), None);
        assert_eq!(hex(b"1g"), None);
        assert_eq!(hex(b" ff"), None);
        assert_eq!(hex(b"ff "), None);
        assert_eq!(hex(b"-1f"), None);
        assert_eq!(hex(b""), None);
        assert_eq!(hex(b"00000000"), Some(0));
        assert_eq!(trim(b"  x \n"), b"x");
        assert_eq!(trim(b" \n "), b"");
        assert_eq!(lines_of(b"").collect::<Vec<_>>(), vec![&b""[..]]);
    }
}
