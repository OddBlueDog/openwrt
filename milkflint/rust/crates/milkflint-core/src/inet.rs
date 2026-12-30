//! Addresses as ucode's `iptoarr()` reads them and `arrtoip()` prints
//! them: musl 1.2.5's `inet_pton` and `inet_ntop` (`src/network/`), so a
//! port accepts and writes exactly the text the plugin did.
//!
//! Rust's own `Ipv6Addr` differs in places that show: musl shortens the
//! longest run of zero groups counted in characters, so `0:0:1:0:0:1:1:1`
//! prints as `0:0:1::1:1:1` (a middle run beats a leading one of the same
//! length), where Rust prints `::1:0:0:1:1:1`.

use std::fmt::Write as _;
use std::net::{Ipv4Addr, Ipv6Addr};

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

fn parse_v4_interval(text: &str) -> Option<(u32, u32)> {
    let text = text.trim();
    if let Some((addr, mask)) = text.split_once('/') {
        let ip: Ipv4Addr = addr.parse().ok()?;
        let bits: u32 = mask.parse().ok()?;
        if bits > 32 {
            return None;
        }
        let host_mask = u32::MAX.checked_shr(bits).unwrap_or(0);
        let base = ip.to_bits() & !host_mask;
        Some((base, base | host_mask))
    } else {
        let ip: Ipv4Addr = text.parse().ok()?;
        let bits = ip.to_bits();
        Some((bits, bits))
    }
}

fn parse_v6_interval(text: &str) -> Option<(u128, u128)> {
    let text = text.trim();
    if let Some((addr, mask)) = text.split_once('/') {
        let ip: Ipv6Addr = addr.parse().ok()?;
        let bits: u32 = mask.parse().ok()?;
        if bits > 128 {
            return None;
        }
        let host_mask = u128::MAX.checked_shr(bits).unwrap_or(0);
        let base = ip.to_bits() & !host_mask;
        Some((base, base | host_mask))
    } else {
        let ip: Ipv6Addr = text.parse().ok()?;
        let bits = ip.to_bits();
        Some((bits, bits))
    }
}

fn format_v4_interval(lo: u32, hi: u32) -> String {
    let start = Ipv4Addr::from_bits(lo);
    if lo == hi {
        return start.to_string();
    }
    if lo == 0 && hi == u32::MAX {
        return "0.0.0.0/0".to_owned();
    }
    let span = hi.saturating_sub(lo);
    if let Some(len) = span.checked_add(1)
        && len.is_power_of_two()
        && lo & span == 0
    {
        let prefix = 32_u32.saturating_sub(len.trailing_zeros());
        return format!("{start}/{prefix}");
    }
    format!("{start}-{}", Ipv4Addr::from_bits(hi))
}

fn format_v6_interval(lo: u128, hi: u128) -> String {
    let start = Ipv6Addr::from_bits(lo);
    if lo == hi {
        return start.to_string();
    }
    if lo == 0 && hi == u128::MAX {
        return "::/0".to_owned();
    }
    let span = hi.saturating_sub(lo);
    if let Some(len) = span.checked_add(1)
        && len.is_power_of_two()
        && lo & span == 0
    {
        let prefix = 128_u32.saturating_sub(len.trailing_zeros());
        return format!("{start}/{prefix}");
    }
    format!("{start}-{}", Ipv6Addr::from_bits(hi))
}

/// Coalesces overlapping and adjacent IP addresses or CIDRs into minimal
/// disjoint nftables interval elements.
///
/// Pre-merging in userspace lets interval sets omit `auto-merge`, which avoids
/// `nftables` 1.1.x pulling every unrelated kernel interval set (such as
/// `banIP`'s ~100k-entry blocklists) into its cache on table installation.
pub fn coalesce_intervals<'a>(entries: impl IntoIterator<Item = &'a str>, v6: bool) -> String {
    if v6 {
        let mut ranges: Vec<(u128, u128)> =
            entries.into_iter().filter_map(parse_v6_interval).collect();
        ranges.sort_unstable();
        let mut merged: Vec<(u128, u128)> = Vec::with_capacity(ranges.len());
        for (lo, hi) in ranges {
            if let Some(last) = merged.last_mut()
                && lo <= last.1.saturating_add(1)
            {
                last.1 = last.1.max(hi);
            } else {
                merged.push((lo, hi));
            }
        }
        merged
            .into_iter()
            .map(|(lo, hi)| format_v6_interval(lo, hi))
            .collect::<Vec<_>>()
            .join(", ")
    } else {
        let mut ranges: Vec<(u32, u32)> =
            entries.into_iter().filter_map(parse_v4_interval).collect();
        ranges.sort_unstable();
        let mut merged: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
        for (lo, hi) in ranges {
            if let Some(last) = merged.last_mut()
                && lo <= last.1.saturating_add(1)
            {
                last.1 = last.1.max(hi);
            } else {
                merged.push((lo, hi));
            }
        }
        merged
            .into_iter()
            .map(|(lo, hi)| format_v4_interval(lo, hi))
            .collect::<Vec<_>>()
            .join(", ")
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
            "1.2.3.4.",
            "1:2:3:4:5:6:7::8",
            "1:2:3:4:5:6:7:8:9",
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
            ("FE80::ABCD:EF01", "fe80::abcd:ef01"),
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
        assert_eq!(Ip::from_bytes(&[1, 2, 3, 4]), Some(Ip::V4([1, 2, 3, 4])));
        assert_eq!(Ip::from_bytes(&[0; 16]), Some(Ip::V6([0; 16])));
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
            let rust = Ipv6Addr::from(b).to_string();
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

        #[test]
        fn coalesced_v4_intervals_are_exact_disjoint_and_non_adjacent(
            specs in prop::collection::vec((any::<u32>(), 0_u32..=32), 1..24),
            probes in prop::collection::vec(any::<u32>(), 1..32),
        ) {
            let inputs: Vec<String> = specs
                .iter()
                .map(|&(ip, bits)| {
                    let addr = Ipv4Addr::from_bits(ip);
                    if bits == 32 { addr.to_string() } else { format!("{addr}/{bits}") }
                })
                .collect();
            let expected: Vec<(u32, u32)> = specs
                .iter()
                .map(|&(ip, bits)| {
                    let host = u32::MAX.checked_shr(bits).unwrap_or(0);
                    let lo = ip & !host;
                    (lo, lo | host)
                })
                .collect();
            let rendered = coalesce_intervals(inputs.iter().map(String::as_str), false);
            let got: Vec<(u32, u32)> = rendered.split(", ").map(parse_rendered_v4).collect();
            for pair in got.windows(2) {
                prop_assert!(pair[0].0 <= pair[0].1);
                prop_assert!(pair[0].1 < pair[1].0);
                prop_assert!(pair[0].1.saturating_add(1) < pair[1].0);
            }
            for &(lo, hi) in &expected {
                for probe in [lo, hi, lo.saturating_sub(1), hi.saturating_add(1)] {
                    let want = expected.iter().any(|&(a, b)| (a..=b).contains(&probe));
                    let actual = got.iter().any(|&(a, b)| (a..=b).contains(&probe));
                    prop_assert_eq!(actual, want, "probe={} rendered={}", probe, rendered);
                }
            }
            for probe in probes {
                let want = expected.iter().any(|&(a, b)| (a..=b).contains(&probe));
                let actual = got.iter().any(|&(a, b)| (a..=b).contains(&probe));
                prop_assert_eq!(actual, want, "probe={} rendered={}", probe, rendered);
            }
        }

        #[test]
        fn coalesced_v6_intervals_are_exact_disjoint_and_non_adjacent(
            specs in prop::collection::vec((any::<u128>(), 0_u32..=128), 1..24),
            probes in prop::collection::vec(any::<u128>(), 1..32),
        ) {
            let inputs: Vec<String> = specs
                .iter()
                .map(|&(ip, bits)| {
                    let addr = Ipv6Addr::from_bits(ip);
                    if bits == 128 { addr.to_string() } else { format!("{addr}/{bits}") }
                })
                .collect();
            let expected: Vec<(u128, u128)> = specs
                .iter()
                .map(|&(ip, bits)| {
                    let host = u128::MAX.checked_shr(bits).unwrap_or(0);
                    let lo = ip & !host;
                    (lo, lo | host)
                })
                .collect();
            let rendered = coalesce_intervals(inputs.iter().map(String::as_str), true);
            let got: Vec<(u128, u128)> = rendered.split(", ").map(parse_rendered_v6).collect();
            for pair in got.windows(2) {
                prop_assert!(pair[0].0 <= pair[0].1);
                prop_assert!(pair[0].1 < pair[1].0);
                prop_assert!(pair[0].1.saturating_add(1) < pair[1].0);
            }
            for &(lo, hi) in &expected {
                for probe in [lo, hi, lo.saturating_sub(1), hi.saturating_add(1)] {
                    let want = expected.iter().any(|&(a, b)| (a..=b).contains(&probe));
                    let actual = got.iter().any(|&(a, b)| (a..=b).contains(&probe));
                    prop_assert_eq!(actual, want, "probe={} rendered={}", probe, rendered);
                }
            }
            for probe in probes {
                let want = expected.iter().any(|&(a, b)| (a..=b).contains(&probe));
                let actual = got.iter().any(|&(a, b)| (a..=b).contains(&probe));
                prop_assert_eq!(actual, want, "probe={} rendered={}", probe, rendered);
            }
        }

        #[test]
        fn arbitrary_strings_never_inject_into_coalesced_intervals(
            entries in prop::collection::vec("\\PC{0,64}", 0..24),
        ) {
            for v6 in [false, true] {
                let rendered = coalesce_intervals(entries.iter().map(String::as_str), v6);
                if rendered.is_empty() {
                    continue;
                }
                for tok in rendered.split(", ") {
                    prop_assert!(!tok.is_empty());
                    prop_assert!(
                        tok.bytes()
                            .all(|b| b.is_ascii_hexdigit() || matches!(b, b'.' | b':' | b'/' | b'-')),
                        "unsafe token: {tok:?}"
                    );
                }
            }
        }
    }

    fn parse_rendered_v4(s: &str) -> (u32, u32) {
        if let Some((a, b)) = s.split_once('-') {
            let lo: Ipv4Addr = a.parse().unwrap();
            let hi: Ipv4Addr = b.parse().unwrap();
            (lo.to_bits(), hi.to_bits())
        } else {
            parse_v4_interval(s).unwrap()
        }
    }

    fn parse_rendered_v6(s: &str) -> (u128, u128) {
        if let Some((a, b)) = s.split_once('-') {
            let lo: Ipv6Addr = a.parse().unwrap();
            let hi: Ipv6Addr = b.parse().unwrap();
            (lo.to_bits(), hi.to_bits())
        } else {
            parse_v6_interval(s).unwrap()
        }
    }

    #[test]
    fn coalesces_known_boundaries() {
        assert_eq!(
            coalesce_intervals(
                [
                    "192.168.1.1",
                    "192.168.1.0/24",
                    "10.64.1.2",
                    "192.168.1.255"
                ],
                false
            ),
            "10.64.1.2, 192.168.1.0/24"
        );
        assert_eq!(
            coalesce_intervals(["221.122.63.0/24", "221.122.64.0/24"], false),
            "221.122.63.0-221.122.64.255"
        );
        assert_eq!(
            coalesce_intervals(["0.0.0.0/1", "128.0.0.0/1"], false),
            "0.0.0.0/0"
        );
        assert_eq!(
            coalesce_intervals(["10.0.0.7/32", "10.0.0.9/33"], false),
            "10.0.0.7"
        );
        assert_eq!(
            coalesce_intervals(["::/128", "::1/128", "fe80::1", "fe80::/10"], true),
            "::/127, fe80::/10"
        );
        assert_eq!(coalesce_intervals(["::/1", "8000::/1"], true), "::/0");
        assert_eq!(
            coalesce_intervals(["2001:db8:1::/48", "2001:db8:2::/48", "::1/129"], true),
            "2001:db8:1::-2001:db8:2:ffff:ffff:ffff:ffff:ffff"
        );
    }
}
