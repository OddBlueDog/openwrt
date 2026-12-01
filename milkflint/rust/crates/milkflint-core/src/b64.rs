//! ucode's `b64enc()` and `b64dec()`, byte for byte (ucode 2026.01.16's
//! `lib.c`): padded standard base64 out; in, white space is skipped
//! anywhere, `=` ends the data, and anything else odd is null.

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn sym(i: u8) -> char {
    char::from(ALPHABET.get(usize::from(i & 0x3f)).copied().unwrap_or(b'A'))
}

/// `b64enc(bytes)`.
pub fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3).saturating_mul(4));
    for chunk in bytes.chunks(3) {
        let a = chunk.first().copied().unwrap_or(0);
        let b = chunk.get(1).copied().unwrap_or(0);
        let c = chunk.get(2).copied().unwrap_or(0);
        out.push(sym(a >> 2));
        out.push(sym(((a & 0x03) << 4) | (b >> 4)));
        out.push(if chunk.len() > 1 {
            sym(((b & 0x0f) << 2) | (c >> 6))
        } else {
            '='
        });
        out.push(if chunk.len() > 2 { sym(c & 0x3f) } else { '=' });
    }
    out
}

/// C's `isspace` in the C locale.
const fn space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

const fn value(c: u8) -> Option<u8> {
    match c {
        b'A'..=b'Z' => Some(c.wrapping_sub(b'A')),
        b'a'..=b'z' => Some(c.wrapping_sub(b'a').wrapping_add(26)),
        b'0'..=b'9' => Some(c.wrapping_sub(b'0').wrapping_add(52)),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// `b64dec(text)`: `None` (null) for text that isn't base64 as ucode reads
/// it. Like C, it reads up to a NUL.
pub fn decode(text: &str) -> Option<Vec<u8>> {
    let src = text
        .as_bytes()
        .split(|c| *c == 0)
        .next()
        .unwrap_or_default();
    let mut out: Vec<u8> = Vec::with_capacity(src.len().div_ceil(4).saturating_mul(3));
    // the byte being filled, and how many symbols of this group were read
    let mut partial = 0_u8;
    let mut state = 0_u8;
    let mut rest = src.iter().copied();
    let mut padded = false;
    for ch in rest.by_ref() {
        if space(ch) {
            continue;
        }
        if ch == b'=' {
            padded = true;
            break;
        }
        let v = value(ch)?;
        match state {
            0 => {
                partial = v << 2;
                state = 1;
            }
            1 => {
                out.push(partial | (v >> 4));
                partial = (v & 0x0f) << 4;
                state = 2;
            }
            2 => {
                out.push(partial | (v >> 2));
                partial = (v & 0x03) << 6;
                state = 3;
            }
            _ => {
                out.push(partial | v);
                partial = 0;
                state = 0;
            }
        }
    }
    if !padded {
        // the end: no partial group may be left
        return (state == 0).then_some(out);
    }
    match state {
        // "=" first or second in a group
        0 | 1 => return None,
        // one byte of data: a second "=" must follow (after any spaces)
        2 if rest.by_ref().find(|c| !space(*c)) != Some(b'=') => return None,
        _ => {}
    }
    // nothing but spaces after, and the bits past the last byte are zero
    if rest.any(|c| !space(c)) || partial != 0 {
        return None;
    }
    Some(out)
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

    #[test]
    fn as_ucode() {
        assert_eq!(encode(b"This is a test"), "VGhpcyBpcyBhIHRlc3Q=");
        assert_eq!(encode(b""), "");
        assert_eq!(encode(b"a"), "YQ==");
        assert_eq!(encode(b"ab"), "YWI=");
        assert_eq!(
            decode("VGhpcyBpcyBhIHRlc3Q=").as_deref(),
            Some(&b"This is a test"[..])
        );
        assert_eq!(decode(" YW\nI = ").as_deref(), Some(&b"ab"[..]));
        assert_eq!(decode("YQ==").as_deref(), Some(&b"a"[..]));
        assert_eq!(decode("YQ = =").as_deref(), Some(&b"a"[..]));
        assert_eq!(decode("").as_deref(), Some(&b""[..]));
        for bad in [
            "YQ=", "Y===", "=", "YWJj=", "YR==", "YWI=x", "Y", "YW", "a*bc",
        ] {
            assert_eq!(decode(bad), None, "{bad:?}");
        }
        assert_eq!(
            decode("YWJj\0!!").as_deref(),
            Some(&b"abc"[..]),
            "read up to the NUL"
        );
    }

    proptest! {
        #[test]
        fn round_trips(bytes in prop::collection::vec(any::<u8>(), 0..200)) {
            prop_assert_eq!(decode(&encode(&bytes)), Some(bytes));
        }

        #[test]
        fn any_text_never_panics(s in "\\PC{0,80}") {
            let _ = decode(&s);
        }
    }
}
