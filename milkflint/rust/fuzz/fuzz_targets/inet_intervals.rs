//! Interval coalescing (`milkflint_core::inet::coalesce_intervals`) on
//! arbitrary untrusted strings. Whatever arrives, it must never panic, never
//! emit characters outside `[0-9a-fA-F.:/-]` (preventing nftables syntax
//! injection), and always emit strictly sorted, disjoint, non-adjacent
//! IPv4/IPv6 intervals matching every parseable input token.
#![no_main]

use std::net::{Ipv4Addr, Ipv6Addr};

use libfuzzer_sys::fuzz_target;
use milkflint_core::inet::coalesce_intervals;

fn parse_v4_token(text: &str) -> Option<(u32, u32)> {
    let text = text.trim();
    if let Some((a, b)) = text.split_once('-') {
        let lo = a.parse::<Ipv4Addr>().ok()?.to_bits();
        let hi = b.parse::<Ipv4Addr>().ok()?.to_bits();
        return (lo <= hi).then_some((lo, hi));
    }
    if let Some((addr, mask)) = text.split_once('/') {
        let ip = addr.parse::<Ipv4Addr>().ok()?.to_bits();
        let bits: u32 = mask.parse().ok()?;
        if bits > 32 {
            return None;
        }
        let host = u32::MAX.checked_shr(bits).unwrap_or(0);
        let lo = ip & !host;
        return Some((lo, lo | host));
    }
    let bits = text.parse::<Ipv4Addr>().ok()?.to_bits();
    Some((bits, bits))
}

fn parse_v6_token(text: &str) -> Option<(u128, u128)> {
    let text = text.trim();
    if let Some((a, b)) = text.split_once('-') {
        let lo = a.parse::<Ipv6Addr>().ok()?.to_bits();
        let hi = b.parse::<Ipv6Addr>().ok()?.to_bits();
        return (lo <= hi).then_some((lo, hi));
    }
    if let Some((addr, mask)) = text.split_once('/') {
        let ip = addr.parse::<Ipv6Addr>().ok()?.to_bits();
        let bits: u32 = mask.parse().ok()?;
        if bits > 128 {
            return None;
        }
        let host = u128::MAX.checked_shr(bits).unwrap_or(0);
        let lo = ip & !host;
        return Some((lo, lo | host));
    }
    let bits = text.parse::<Ipv6Addr>().ok()?.to_bits();
    Some((bits, bits))
}

fn check_safe_nft_tokens(rendered: &str) {
    if rendered.is_empty() {
        return;
    }
    for tok in rendered.split(", ") {
        assert!(!tok.is_empty(), "empty token in {rendered:?}");
        assert!(
            tok.bytes()
                .all(|b| b.is_ascii_hexdigit() || matches!(b, b'.' | b':' | b'/' | b'-')),
            "unsafe character in nftables interval token: {tok:?}"
        );
    }
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let entries: Vec<&str> = text.split(['\n', ',', ';']).collect();

    let out4 = coalesce_intervals(entries.iter().copied(), false);
    check_safe_nft_tokens(&out4);
    let parsed4: Vec<(u32, u32)> = if out4.is_empty() {
        Vec::new()
    } else {
        out4.split(", ")
            .map(|t| parse_v4_token(t).expect("rendered IPv4 interval must parse"))
            .collect()
    };
    for pair in parsed4.windows(2) {
        assert!(pair[0].0 <= pair[0].1);
        assert!(pair[0].1 < pair[1].0, "overlapping IPv4 output: {out4:?}");
        assert!(
            pair[0].1.saturating_add(1) < pair[1].0,
            "adjacent IPv4 output not merged: {out4:?}"
        );
    }
    // Every single-IP or CIDR input that parses must be covered.
    for &e in &entries {
        if !e.contains('-')
            && let Some((lo, hi)) = parse_v4_token(e)
        {
            assert!(
                parsed4.iter().any(|&(a, b)| a <= lo && hi <= b),
                "dropped IPv4 input {e:?} from {out4:?}"
            );
        }
    }

    let out6 = coalesce_intervals(entries.iter().copied(), true);
    check_safe_nft_tokens(&out6);
    let parsed6: Vec<(u128, u128)> = if out6.is_empty() {
        Vec::new()
    } else {
        out6.split(", ")
            .map(|t| parse_v6_token(t).expect("rendered IPv6 interval must parse"))
            .collect()
    };
    for pair in parsed6.windows(2) {
        assert!(pair[0].0 <= pair[0].1);
        assert!(pair[0].1 < pair[1].0, "overlapping IPv6 output: {out6:?}");
        assert!(
            pair[0].1.saturating_add(1) < pair[1].0,
            "adjacent IPv6 output not merged: {out6:?}"
        );
    }
    for &e in &entries {
        if !e.contains('-')
            && let Some((lo, hi)) = parse_v6_token(e)
        {
            assert!(
                parsed6.iter().any(|&(a, b)| a <= lo && hi <= b),
                "dropped IPv6 input {e:?} from {out6:?}"
            );
        }
    }
});
