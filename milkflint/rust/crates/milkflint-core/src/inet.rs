//! Addresses as ucode's `iptoarr()` reads them and `arrtoip()` prints
//! them: musl 1.2.5's `inet_pton` and `inet_ntop` (`src/network/`), so a
//! port accepts and writes exactly the text the plugin did.
//!
//! Rust's own `Ipv6Addr` differs in places that show: musl shortens the
//! longest run of zero groups counted in characters, so `0:0:1:0:0:1:1:1`
//! prints as `0:0:1::1:1:1` (a middle run beats a leading one of the same
//! length), where Rust prints `::1:0:0:1:1:1`.

use std::fmt::Write as _;

/// An address's bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ip {
    /// IPv4.
    V4([u8; 4]),
    /// IPv6.
    V6([u8; 16]),
}

impl Ip {
    /// Its bytes, 4 or 16 of them (`iptoarr()`'s array).
    pub const fn bytes(&self) -> &[u8] {
        match self {
            Self::V4(b) => b,
            Self::V6(b) => b,
        }
    }

    /// From 4 or 16 bytes (`arrtoip()`'s input), `None` for other lengths.
    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if let Ok(v4) = <[u8; 4]>::try_from(b) {
            return Some(Self::V4(v4));
        }
        <[u8; 16]>::try_from(b).ok().map(Self::V6)
    }
}

/// The byte at `at`, 0 past the end (the C string's NUL).
fn at(s: &[u8], at: usize) -> u8 {
    s.get(at).copied().unwrap_or(0)
}

fn hexval(c: u8) -> Option<u16> {
    match c {
        b'0'..=b'9' => Some(u16::from(c.wrapping_sub(b'0'))),
        b'a'..=b'f' => Some(u16::from(c.wrapping_sub(b'a').wrapping_add(10))),
        b'A'..=b'F' => Some(u16::from(c.wrapping_sub(b'A').wrapping_add(10))),
        _ => None,
    }
}

/// musl's `inet_pton(AF_INET)`.
#[allow(
    clippy::many_single_char_names,
    reason = "musl's own names, so the port reads beside the C"
)]
fn pton4(s: &[u8]) -> Option<[u8; 4]> {
    let mut a = [0_u8; 4];
    let mut p = 0_usize;
    for (i, slot) in a.iter_mut().enumerate() {
        let mut v = 0_u16;
        let mut j = 0_usize;
        while j < 3 && at(s, p.saturating_add(j)).is_ascii_digit() {
            v = v
                .saturating_mul(10)
                .saturating_add(u16::from(at(s, p.saturating_add(j)).wrapping_sub(b'0')));
            j = j.saturating_add(1);
        }
        if j == 0 || (j > 1 && at(s, p) == b'0') || v > 255 {
            return None;
        }
        *slot = u8::try_from(v).ok()?;
        let next = at(s, p.saturating_add(j));
        if next == 0 && i == 3 {
            return Some(a);
        }
        if next != b'.' {
            return None;
        }
        p = p.saturating_add(j).saturating_add(1);
    }
    None
}

/// musl's `inet_pton(AF_INET6)`.
#[allow(
    clippy::many_single_char_names,
    reason = "musl's own names, so the port reads beside the C"
)]
fn pton6(s: &[u8]) -> Option<[u8; 16]> {
    let mut ip = [0_u16; 8];
    let mut p = 0_usize;
    let mut brk: Option<usize> = None;
    let mut need_v4 = false;
    if at(s, 0) == b':' {
        p = 1;
        if at(s, 1) != b':' {
            return None;
        }
    }
    let mut i = 0_usize;
    loop {
        if at(s, p) == b':' && brk.is_none() {
            brk = Some(i);
            *ip.get_mut(i & 7)? = 0;
            p = p.saturating_add(1);
            if at(s, p) == 0 {
                break;
            }
            if i == 7 {
                return None;
            }
            i = i.saturating_add(1);
            continue;
        }
        let mut v = 0_u16;
        let mut j = 0_usize;
        while j < 4 {
            let Some(d) = hexval(at(s, p.saturating_add(j))) else {
                break;
            };
            v = v.wrapping_mul(16).wrapping_add(d);
            j = j.saturating_add(1);
        }
        if j == 0 {
            return None;
        }
        *ip.get_mut(i & 7)? = v;
        let next = at(s, p.saturating_add(j));
        if next == 0 && (brk.is_some() || i == 7) {
            break;
        }
        if i == 7 {
            return None;
        }
        if next != b':' {
            if next != b'.' || (i < 6 && brk.is_none()) {
                return None;
            }
            need_v4 = true;
            i = i.saturating_add(1);
            *ip.get_mut(i & 7)? = 0;
            break;
        }
        p = p.saturating_add(j).saturating_add(1);
        i = i.saturating_add(1);
    }
    if let Some(b) = brk {
        // the groups after the break move to the end, zeros fill the gap
        let gap = 7_usize.checked_sub(i)?;
        let count = i.checked_add(1)?.checked_sub(b)?;
        ip.copy_within(b..b.checked_add(count)?, b.checked_add(gap)?);
        for g in ip.get_mut(b..b.checked_add(gap)?)? {
            *g = 0;
        }
    }
    let mut a = [0_u8; 16];
    for (pair, g) in a.as_chunks_mut::<2>().0.iter_mut().zip(ip) {
        *pair = g.to_be_bytes();
    }
    if need_v4 {
        let tail = pton4(s.get(p..)?)?;
        a.get_mut(12..)?.copy_from_slice(&tail);
    }
    Some(a)
}

/// ucode's `iptoarr(text)`: IPv6 tried first, then IPv4; `None` (null)
/// for anything else. Like C, it reads up to a NUL.
pub fn pton(text: &str) -> Option<Ip> {
    let b = text.as_bytes();
    let s = b.split(|c| *c == 0).next().unwrap_or_default();
    pton6(s).map(Ip::V6).or_else(|| pton4(s).map(Ip::V4))
}

/// ucode's `arrtoip()`: musl's `inet_ntop`.
pub fn ntop(ip: &Ip) -> String {
    match ip {
        Ip::V4([a, b, c, d]) => format!("{a}.{b}.{c}.{d}"),
        Ip::V6(a) => ntop6(a),
    }
}

fn ntop6(a: &[u8; 16]) -> String {
    let mapped = a.get(..12) == Some(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff][..]);
    let mut buf = String::with_capacity(41);
    let hex_groups = if mapped { 6 } else { 8 };
    for (k, pair) in a.as_chunks::<2>().0.iter().take(hex_groups).enumerate() {
        let g = u16::from_be_bytes(*pair);
        if k > 0 {
            buf.push(':');
        }
        // writing to a String can't fail
        write!(buf, "{g:x}").unwrap_or(());
    }
    if mapped {
        write!(
            buf,
            ":{}.{}.{}.{}",
            at(a, 12),
            at(a, 13),
            at(a, 14),
            at(a, 15)
        )
        .unwrap_or(());
    }
    // the longest /(^0|:)[:0]{2,}/ becomes "::"
    let b = buf.as_bytes();
    let (mut best, mut max) = (0_usize, 2_usize);
    for i in 0..b.len() {
        if i != 0 && at(b, i) != b':' {
            continue;
        }
        let run = b
            .get(i..)
            .unwrap_or_default()
            .iter()
            .take_while(|c| matches!(**c, b':' | b'0'))
            .count();
        if run > max {
            best = i;
            max = run;
        }
    }
    if max > 3 {
        buf.replace_range(best..best.saturating_add(max), "::");
    }
    buf
}

/// conntrack.uc's `canonical()`: `arrtoip(iptoarr(text)) ?? text`.
pub fn canonical(text: &str) -> String {
    pton(text).map_or_else(|| text.to_owned(), |ip| ntop(&ip))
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

    fn arr(text: &str) -> Option<Vec<u8>> {
        pton(text).map(|ip| ip.bytes().to_vec())
    }

    /// What ucode 2026.01.16 on musl 1.2.5 gave in the VM.
    #[test]
    fn reads_as_iptoarr() {
        for bad in [
            "01.2.3.4",
            "1.2.3",
            "1.2.3.4 ",
            ":1::2",
            "1::2::3",
            "12345::",
            "256.1.1.1",
            "",
            "router",
        ] {
            assert_eq!(arr(bad), None, "{bad}");
        }
        assert_eq!(arr("::"), Some(vec![0; 16]));
        assert_eq!(
            arr("1::2:3:4:5:6:7"),
            Some(vec![0, 1, 0, 0, 0, 2, 0, 3, 0, 4, 0, 5, 0, 6, 0, 7])
        );
        assert_eq!(
            arr("1:2:3:4:5:6:7::"),
            Some(vec![0, 1, 0, 2, 0, 3, 0, 4, 0, 5, 0, 6, 0, 7, 0, 0])
        );
        assert_eq!(
            arr("::1.2.3.4"),
            Some(vec![0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4])
        );
        assert_eq!(
            arr("1:2:3:4:5:6:1.2.3.4"),
            Some(vec![0, 1, 0, 2, 0, 3, 0, 4, 0, 5, 0, 6, 1, 2, 3, 4])
        );
        assert_eq!(arr("192.168.1.37"), Some(vec![192, 168, 1, 37]));
        assert_eq!(arr("0.0.0.0"), Some(vec![0, 0, 0, 0]));
        assert_eq!(arr("1.2.3.4\0junk"), Some(vec![1, 2, 3, 4]));
    }

    #[test]
    fn prints_as_arrtoip() {
        for (text, want) in [
            ("0:0:1:0:0:1:1:1", "0:0:1::1:1:1"),
            ("::ffff:1.2.3.4", "::ffff:1.2.3.4"),
            ("::1.2.3.4", "::102:304"),
            ("1:0:0:2:0:0:0:3", "1:0:0:2::3"),
            ("1:0:2:3:4:5:6:7", "1:0:2:3:4:5:6:7"),
            ("::", "::"),
            ("1::", "1::"),
            ("fe80::", "fe80::"),
            (
                "2001:0db8:0000:0001:0001:0001:0001:0001",
                "2001:db8:0:1:1:1:1:1",
            ),
            ("2001:0db8:0000:0000:0000:0000:0000:0005", "2001:db8::5"),
            ("0000:0000:0000:0000:0000:0000:0000:0001", "::1"),
            ("192.168.1.37", "192.168.1.37"),
        ] {
            assert_eq!(canonical(text), want, "{text}");
        }
        assert_eq!(canonical("nonsense"), "nonsense");
        assert_eq!(Ip::from_bytes(&[1, 2, 3]), None);
    }

    proptest! {
        #[test]
        fn any_text_never_panics(s in "\\PC{0,48}") {
            let _ = canonical(&s);
        }

        #[test]
        fn addresses_read_back(b in prop::array::uniform16(any::<u8>())) {
            let ip = Ip::V6(b);
            prop_assert_eq!(pton(&ntop(&ip)), Some(ip));
            // the same address as Rust prints it reads the same
            let rust = std::net::Ipv6Addr::from(b).to_string();
            prop_assert_eq!(pton(&rust), Some(ip));
        }

        #[test]
        fn ipv4_reads_back(b in prop::array::uniform4(any::<u8>())) {
            let ip = Ip::V4(b);
            prop_assert_eq!(pton(&ntop(&ip)), Some(ip));
        }

        #[test]
        fn hex_and_colons_never_panic(s in "[0-9a-fA-F:.]{0,45}") {
            let _ = pton(&s);
        }
    }
}
