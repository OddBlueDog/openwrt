//! The page's allowlists, without input or output.

/// A hostname or an IPv4/IPv6 address the tools may be given: never a
/// leading `-` (an option) or `.`, no `..`, no spaces, slashes or shell
/// syntax; `_` only for DNS lookups (`_dmarc.example.com`).
pub fn host(raw: Option<&str>, allow_underscore: bool) -> Option<String> {
    let s = raw?.trim();
    if s.is_empty() || s.len() > 253 || s.starts_with('-') || s.starts_with('.') || s.contains("..")
    {
        return None;
    }
    if s.contains(':') {
        let ok = s
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
            && s.bytes().any(|b| b.is_ascii_hexdigit());
        return ok.then(|| s.to_owned());
    }
    let mut bytes = s.bytes();
    let first_ok = bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphanumeric() || (allow_underscore && b == b'_'));
    let rest_ok = bytes.all(|b| {
        b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || (allow_underscore && b == b'_')
    });
    (first_ok && rest_ok).then(|| s.to_owned())
}

/// A DNS server: none (`""`), an address, or a dotted name; `None` for
/// anything else.
pub fn server(raw: Option<&str>) -> Option<String> {
    match raw {
        None | Some("") => Some(String::new()),
        Some(r) => host(Some(r), false).filter(|s| s.contains(':') || s.contains('.')),
    }
}

/// A device name's shape (`exists` decides whether it's there).
pub fn device_name(raw: &str) -> Option<String> {
    let s = raw.trim();
    let mut bytes = s.bytes();
    let ok = (1..=32).contains(&s.len())
        && bytes.next().is_some_and(|b| b.is_ascii_alphanumeric())
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    ok.then(|| s.to_owned())
}

/// A number in `min..=max`, `default` when not given, `None` when out of
/// range.
pub fn int(raw: Option<i64>, min: i64, max: i64, default: i64) -> Option<i64> {
    match raw {
        None => Some(default),
        Some(v) if (min..=max).contains(&v) => Some(v),
        Some(_) => None,
    }
}

/// The record types a lookup may ask for (`""`: nslookup's own).
pub fn record_type(raw: &str) -> Option<String> {
    let t = raw.trim().to_ascii_uppercase();
    matches!(
        t.as_str(),
        "" | "A" | "AAAA" | "ANY" | "CNAME" | "MX" | "NS" | "PTR" | "SOA" | "SRV" | "TXT"
    )
    .then_some(t)
}

/// Whether an IPv4 neighbour is multicast or above (224.0.0.0 up).
pub fn ipv4_multicast(dst: &str) -> bool {
    milkflint_core::uc::to_number(dst.split('.').next().unwrap_or_default()).as_f64() >= 224.0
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
    fn hosts() {
        for good in [
            "openwrt.org",
            "1.1.1.1",
            "::1",
            "fe80::1",
            "a-b.c",
            " x.org ",
        ] {
            assert!(host(Some(good), false).is_some(), "{good}");
        }
        for bad in [
            "",
            "-c1",
            ".x",
            "a..b",
            "a b",
            "a;b",
            "$(id)",
            "a/b",
            ":::",
            "x_y",
            "\u{e9}.org",
        ] {
            assert_eq!(host(Some(bad), false), None, "{bad}");
        }
        assert!(host(Some("_dmarc.example.com"), true).is_some());
        assert_eq!(host(None, false), None);
        assert_eq!(host(Some(&"a".repeat(254)), false), None);
    }

    #[test]
    fn servers_and_types() {
        assert_eq!(server(None).as_deref(), Some(""));
        assert_eq!(server(Some("9.9.9.9")).as_deref(), Some("9.9.9.9"));
        assert_eq!(server(Some("x")), None);
        assert_eq!(record_type(" aaaa ").as_deref(), Some("AAAA"));
        assert_eq!(record_type("AXFR"), None);
        assert_eq!(int(None, 1, 10, 5), Some(5));
        assert_eq!(int(Some(11), 1, 10, 5), None);
        assert!(ipv4_multicast("239.255.255.250"));
        assert!(!ipv4_multicast("192.168.1.1"));
    }

    proptest! {
        #[test]
        fn accepted_hosts_are_never_options_or_shell(s in "\\PC{0,40}") {
            if let Some(h) = host(Some(&s), true) {
                prop_assert!(!h.starts_with('-'));
                prop_assert!(h.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_:".contains(&b)));
            }
        }
    }
}
