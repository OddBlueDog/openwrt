//! JSON as ucode's `json(text)` reads it: json-c's tokener in its default,
//! lenient mode (ucode 2026.01.16, json-c 0.18, checked in the QEMU VM).
//!
//! Beyond strict JSON it takes `'single'` quoted strings, a trailing comma
//! in an array or object, `//` and `/* */` comments, control characters
//! inside strings, leading zeros (`01`), `1.` and `1e`, and `true`,
//! `false`, `null`, `NaN` and `Infinity` in any case. It refuses `+1`,
//! `.5`, hex, unquoted keys, and more than 32 levels of nesting. A key given
//! twice keeps its first place and its last value. Whitespace and comments
//! may follow the value; anything else is "trailing garbage".
//!
//! `NaN` and the infinities have no `serde_json` form: they read as `null`
//! (ucode has them as doubles). An integer past `i64` is `u64` when it fits,
//! else `u64::MAX`; a negative one past `i64::MIN` is `i64::MIN`.

use serde_json::{Map, Number, Value};

/// json-c's `JSON_TOKENER_DEFAULT_DEPTH`.
const MAX_DEPTH: usize = 32;

/// Parses `text` as ucode's `json()` does; `Err` where it throws.
///
/// # Errors
/// The text isn't JSON json-c takes (the message is a short reason).
pub fn parse(text: &str) -> Result<Value, &'static str> {
    let mut p = Parser {
        s: text.as_bytes(),
        at: 0,
    };
    p.skip()?;
    if p.at >= p.s.len() {
        return Err("unexpected end of data");
    }
    let v = p.value(1)?;
    // a comment left open after the value ends the text, as json-c sees it
    p.skip().unwrap_or(());
    if p.at < p.s.len() {
        return Err("trailing garbage after JSON data");
    }
    Ok(v)
}

struct Parser<'a> {
    s: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.at).copied()
    }

    const fn bump(&mut self) {
        self.at = self.at.saturating_add(1);
    }

    /// White space (C's `isspace`) and comments.
    fn skip(&mut self) -> Result<(), &'static str> {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c) => self.bump(),
                Some(b'/') => match self.s.get(self.at.saturating_add(1)) {
                    Some(b'/') => {
                        while let Some(c) = self.peek() {
                            self.bump();
                            if c == b'\n' {
                                break;
                            }
                        }
                    }
                    Some(b'*') => {
                        self.at = self.at.saturating_add(2);
                        loop {
                            match self.peek() {
                                None => return Err("unexpected end of data"),
                                Some(b'*')
                                    if self.s.get(self.at.saturating_add(1)) == Some(&b'/') =>
                                {
                                    self.at = self.at.saturating_add(2);
                                    break;
                                }
                                Some(_) => self.bump(),
                            }
                        }
                    }
                    _ => return Err("unexpected character"),
                },
                _ => return Ok(()),
            }
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value, &'static str> {
        match self.peek() {
            None => Err("unexpected end of data"),
            Some(b'{') => {
                if depth > MAX_DEPTH {
                    return Err("nesting too deep");
                }
                self.bump();
                self.object(depth)
            }
            Some(b'[') => {
                if depth > MAX_DEPTH {
                    return Err("nesting too deep");
                }
                self.bump();
                self.array(depth)
            }
            Some(q @ (b'"' | b'\'')) => {
                self.bump();
                self.string(q).map(Value::String)
            }
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => self.word(),
        }
    }

    fn word(&mut self) -> Result<Value, &'static str> {
        let rest = self.s.get(self.at..).unwrap_or_default();
        for (word, v) in [
            (&b"true"[..], Some(Value::Bool(true))),
            (b"false", Some(Value::Bool(false))),
            (b"null", Some(Value::Null)),
            (b"nan", None),
            (b"infinity", None),
        ] {
            if rest.len() >= word.len()
                && rest
                    .get(..word.len())
                    .is_some_and(|w| w.eq_ignore_ascii_case(word))
            {
                self.at = self.at.saturating_add(word.len());
                return Ok(v.unwrap_or(Value::Null));
            }
        }
        Err("unexpected character")
    }

    fn object(&mut self, depth: usize) -> Result<Value, &'static str> {
        let mut map = Map::new();
        loop {
            self.skip()?;
            match self.peek() {
                None => return Err("unexpected end of data"),
                Some(b'}') => {
                    self.bump();
                    return Ok(Value::Object(map));
                }
                Some(q @ (b'"' | b'\'')) => {
                    self.bump();
                    let key = self.string(q)?;
                    self.skip()?;
                    if self.peek() != Some(b':') {
                        return Err("object property name separator ':' expected");
                    }
                    self.bump();
                    self.skip()?;
                    let v = self.value(depth.saturating_add(1))?;
                    drop(map.insert(key, v));
                    self.skip()?;
                    match self.peek() {
                        Some(b',') => self.bump(),
                        Some(b'}') => {}
                        None => return Err("unexpected end of data"),
                        Some(_) => return Err("object value separator ',' expected"),
                    }
                }
                Some(_) => return Err("quoted object property name expected"),
            }
        }
    }

    fn array(&mut self, depth: usize) -> Result<Value, &'static str> {
        let mut items = Vec::new();
        loop {
            self.skip()?;
            match self.peek() {
                None => return Err("unexpected end of data"),
                Some(b']') => {
                    self.bump();
                    return Ok(Value::Array(items));
                }
                Some(b',') => return Err("unexpected character"),
                Some(_) => {
                    items.push(self.value(depth.saturating_add(1))?);
                    self.skip()?;
                    match self.peek() {
                        Some(b',') => self.bump(),
                        Some(b']') => {}
                        None => return Err("unexpected end of data"),
                        Some(_) => return Err("array value separator ',' expected"),
                    }
                }
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, &'static str> {
        let digits = self
            .s
            .get(self.at..self.at.saturating_add(4))
            .ok_or("unexpected end of data")?;
        if !digits.iter().all(u8::is_ascii_hexdigit) {
            return Err("invalid string sequence");
        }
        let text = std::str::from_utf8(digits).map_err(|_| "invalid string sequence")?;
        let v = u32::from_str_radix(text, 16).map_err(|_| "invalid string sequence")?;
        self.at = self.at.saturating_add(4);
        Ok(v)
    }

    /// A string's body after its opening quote `q`, through the closing one.
    fn string(&mut self, q: u8) -> Result<String, &'static str> {
        let mut out: Vec<u8> = Vec::new();
        loop {
            let Some(c) = self.peek() else {
                return Err("unexpected end of data");
            };
            self.bump();
            if c == q {
                break;
            }
            if c != b'\\' {
                out.push(c);
                continue;
            }
            let Some(e) = self.peek() else {
                return Err("unexpected end of data");
            };
            self.bump();
            let ch = match e {
                b'"' => '"',
                b'\\' => '\\',
                b'/' => '/',
                b'b' => '\u{8}',
                b'f' => '\u{c}',
                b'n' => '\n',
                b'r' => '\r',
                b't' => '\t',
                b'u' => {
                    let hi = self.hex4()?;
                    if (0xd800..0xdc00).contains(&hi) {
                        let pair = self.s.get(self.at..self.at.saturating_add(2)) == Some(b"\\u");
                        let lo = if pair {
                            let save = self.at;
                            self.at = self.at.saturating_add(2);
                            match self.hex4() {
                                Ok(lo) if (0xdc00..0xe000).contains(&lo) => Some(lo),
                                _ => {
                                    self.at = save;
                                    None
                                }
                            }
                        } else {
                            None
                        };
                        lo.and_then(|lo| {
                            let cp = 0x10000_u32
                                .saturating_add((hi.saturating_sub(0xd800)) << 10)
                                .saturating_add(lo.saturating_sub(0xdc00));
                            char::from_u32(cp)
                        })
                        .unwrap_or('\u{fffd}')
                    } else {
                        char::from_u32(hi).unwrap_or('\u{fffd}')
                    }
                }
                _ => return Err("invalid string sequence"),
            };
            let mut buf = [0_u8; 4];
            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
        }
        // the input was UTF-8 and escapes add whole characters
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    fn number(&mut self) -> Result<Value, &'static str> {
        let start = self.at;
        let negative = self.peek() == Some(b'-');
        if negative {
            self.bump();
            // "-Infinity" (and "-nan" is refused, as json-c does)
            let rest = self.s.get(self.at..).unwrap_or_default();
            if rest.len() >= 8
                && rest
                    .get(..8)
                    .is_some_and(|w| w.eq_ignore_ascii_case(b"infinity"))
            {
                self.at = self.at.saturating_add(8);
                return Ok(Value::Null);
            }
        }
        let digits_from = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.bump();
        }
        if self.at == digits_from {
            return Err("number expected");
        }
        let mut double = false;
        if self.peek() == Some(b'.') {
            double = true;
            self.bump();
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.bump();
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            double = true;
            self.bump();
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.bump();
            }
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.bump();
            }
        }
        let text =
            std::str::from_utf8(self.s.get(start..self.at).unwrap_or_default()).unwrap_or_default();
        if double {
            // "1." and "1e" read as 1.0, as strtod reads their start
            let f = strtod_prefix(text);
            return Ok(Number::from_f64(f).map_or(Value::Null, Value::Number));
        }
        if let Ok(i) = text.parse::<i64>() {
            return Ok(Value::from(i));
        }
        if negative {
            return Ok(Value::from(i64::MIN));
        }
        Ok(Value::from(text.parse::<u64>().unwrap_or(u64::MAX)))
    }
}

/// The longest start of `text` that is a decimal number (C's `strtod`).
fn strtod_prefix(text: &str) -> f64 {
    let read = |end| text.get(..end).and_then(|t| t.parse().ok());
    (1..=text.len()).rev().find_map(read).unwrap_or(0.0)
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
    use crate::ucjson::to_string;
    use proptest::prelude::*;

    fn ok(t: &str) -> String {
        to_string(&parse(t).unwrap())
    }

    #[test]
    fn an_asterisk_alone_ends_no_comment() {
        assert_eq!(ok("/* 2*3 */[1]"), "[ 1 ]");
    }

    /// The VM's own answers (ucode 2026.01.16).
    #[test]
    fn as_the_vm_read_them() {
        for (t, want) in [
            ("{'a':1}", "{ \"a\": 1 }"),
            ("{\"a\":1,}", "{ \"a\": 1 }"),
            ("[1,2,]", "[ 1, 2 ]"),
            ("/*x*/{}", "{ }"),
            (" {\"a\": 1} ", "{ \"a\": 1 }"),
            ("{\"a\":1,\"a\":2,\"b\":3}", "{ \"a\": 2, \"b\": 3 }"),
            ("\"x\"", "\"x\""),
            ("[01]", "[ 1 ]"),
            ("[1.]", "[ 1.0 ]"),
            ("[1e]", "[ 1.0 ]"),
            ("[1e5]", "[ 100000.0 ]"),
            ("[1.5e+2]", "[ 150.0 ]"),
            ("[-0]", "[ 0 ]"),
            ("[True]", "[ true ]"),
            ("[\"a\tb\"]", "[ \"a\\tb\" ]"),
            ("[\"a\nb\"]", "[ \"a\\nb\" ]"),
            ("//c\n[1]", "[ 1 ]"),
            ("[1]//c", "[ 1 ]"),
            ("[1]/* x", "[ 1 ]"),
            ("['a\"b']", "[ \"a\\\"b\" ]"),
            ("[\"\\u00e9\\ud83d\\ude00\"]", "[ \"é😀\" ]"),
            ("[\"\\ud800x\"]", "[ \"\u{fffd}x\" ]"),
            ("[\"\\ud800\\u0041\"]", "[ \"\u{fffd}A\" ]"),
            ("[\"\\udc00\"]", "[ \"\u{fffd}\" ]"),
            (
                "[\"\\\"\\\\\\/\\b\\f\\n\\r\\t\"]",
                "[ \"\\\"\\\\/\\b\\f\\n\\r\\t\" ]",
            ),
            ("[1 , 2 ]", "[ 1, 2 ]"),
            ("[9223372036854775808]", "[ 9223372036854775808 ]"),
            ("[-9223372036854775809]", "[ -9223372036854775808 ]"),
            ("[18446744073709551616]", "[ 18446744073709551615 ]"),
            ("{\"a\":1}\n\n", "{ \"a\": 1 }"),
        ] {
            assert_eq!(ok(t), want, "{t}");
        }
        for bad in [
            "{} x",
            "{\"a\":1}{\"b\":2}",
            "",
            "  ",
            "[1] 2",
            "{\"a\" 1}x",
            concat!("{", "a:1}"),
            "[+1]",
            "[.5]",
            "[0x10]",
            "{\"a\":}",
            "[1 2]",
            "{\"a\" 1}",
            "#x\n[1]",
            "[ 'a\\'b' ]",
            "[\"\\x41\"]",
            "[\"\\u+041\"]",
            "{\"a\":1,,}",
            "[,1]",
            "[-nan]",
            "[-]",
            "/* x",
            "/ 1",
            "{",
            "{\"a\"",
            "{\"a\":",
            "{\"a\":1",
            "{\"a\":1 \"b\":2}",
            "[",
            "[1",
            "\"a",
            "\"a\\",
            "\"\\u00",
            "\"\\ud800\\u",
            "tru",
            "\u{feff}[1]",
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn nesting_stops_at_32() {
        let deep = |n: usize| format!("{}{}", "[".repeat(n), "]".repeat(n));
        assert!(parse(&deep(32)).is_ok());
        assert!(parse(&deep(33)).is_err());
        assert!(parse(&deep(100_000)).is_err());
        let objects = |n: usize| format!("{}1{}", "{\"a\":".repeat(n), "}".repeat(n));
        assert!(parse(&objects(32)).is_ok());
        assert!(parse(&objects(33)).is_err());
    }

    #[test]
    fn non_finite_reads_as_null() {
        assert_eq!(
            ok("[NaN, nan, Infinity, -Infinity, 1e400]"),
            "[ null, null, null, null, null ]"
        );
    }

    proptest! {
        #[test]
        fn never_panics(s in ".{0,200}") {
            let _ = parse(&s);
        }

        #[test]
        fn strict_json_reads_as_serde_does(v in proptest::collection::vec(any::<i32>(), 0..8)) {
            let text = serde_json::to_string(&v).unwrap();
            prop_assert_eq!(parse(&text).unwrap(), serde_json::from_str::<Value>(&text).unwrap());
        }
    }
}
