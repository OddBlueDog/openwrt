//! Shared validators and formatters for router identifiers (MAC addresses,
//! network device names, radio phy names, and path segments).

use std::fmt::Write as _;

/// Formats a hardware address as lower-case `aa:bb:cc:dd:ee:ff`.
pub fn format_mac(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len().saturating_mul(3));
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            s.push(':');
        }
        // writing to a String can't fail
        write!(s, "{b:02x}").unwrap_or(());
    }
    s
}

/// Parses a 6-byte hardware address (`aa:bb:cc:dd:ee:ff` or `aa-bb-cc-dd-ee-ff`,
/// either case, consistent separator, strict hex digits).
pub fn parse_mac(text: &str) -> Option<[u8; 6]> {
    let sep = if text.contains(':') {
        ':'
    } else if text.contains('-') {
        '-'
    } else {
        return None;
    };
    let mut out = [0_u8; 6];
    let mut parts = text.split(sep);
    for slot in &mut out {
        let p = parts.next()?;
        if p.len() != 2 || !p.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        *slot = u8::from_str_radix(p, 16).ok()?;
    }
    parts.next().is_none().then_some(out)
}

/// Whether `text` is a colon-separated 6-byte MAC address (`aa:bb:cc:dd:ee:ff`,
/// either case).
pub fn is_mac(text: &str) -> bool {
    text.len() == 17 && text.contains(':') && parse_mac(text).is_some()
}

/// Whether `text` is a whole number written with digits only: no sign, no
/// space, not empty.
pub fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// Per-device speed limits use one ifb for each direction.
pub const SPEED_LIMIT_IFB_PREFIX: &str = "sl";

/// The twelve MAC digits in a speed limit's `sld<mac>` or `slu<mac>` ifb.
pub fn speed_limit_mac(name: &str) -> Option<&str> {
    let tail = name.strip_prefix(SPEED_LIMIT_IFB_PREFIX)?;
    let mac = tail.strip_prefix(['d', 'u'])?;
    (mac.len() == 12 && mac.bytes().all(|b| b.is_ascii_hexdigit())).then_some(mac)
}

/// Whether `name` is a safe device/interface name: `[A-Za-z0-9._-]`, non-empty,
/// not `.` or `..`, and not starting with `-` (so it can never be taken as an
/// option flag by `iw`/`ip`/`tc`).
pub fn is_device_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// Whether `name` is a Linux Wi-Fi radio name (`phy0`..`phy999`).
pub fn is_phy(name: &str) -> bool {
    name.strip_prefix("phy")
        .is_some_and(|n| (1..=3).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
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
    fn digits_and_nothing_else() {
        assert!(digits("0") && digits("007") && digits("99999999999999999999999"));
        for other in ["", " ", "+1", "-1", "1 ", "1.5", "0x1", "\u{663}"] {
            assert!(!digits(other), "{other:?}");
        }
    }

    #[test]
    fn mac_parsing_and_formatting() {
        let mac = parse_mac("AA:bb:0c:DD:ee:0F");
        assert_eq!(mac, Some([0xaa, 0xbb, 0x0c, 0xdd, 0xee, 0x0f]));
        assert_eq!(format_mac(&mac.unwrap_or_default()), "aa:bb:0c:dd:ee:0f");
        assert!(parse_mac("aa-bb-cc-dd-ee-ff").is_some());
        assert!(is_mac("aa:bb:cc:dd:ee:ff"));
        assert!(!is_mac("aa-bb-cc-dd-ee-ff"));
        for bad in [
            "",
            "aa:bb-cc:dd:ee:ff",
            "+a:+b:+c:+d:+e:+f",
            "aa:bb:cc:dd:ee",
            "aa:bb:cc:dd:ee:ff:00",
            "aa:bb:cc:dd:ee:fg",
            "a:bb:cc:dd:ee:ff",
        ] {
            assert_eq!(parse_mac(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn device_and_phy_names() {
        for good in ["eth1", "br-lan", "wlan0-1", "pppoe-wan", "lan1.10"] {
            assert!(is_device_name(good), "{good}");
        }
        for bad in ["", ".", "..", "-x", "--help", "a/b", "eth 1", "a\0b"] {
            assert!(!is_device_name(bad), "{bad}");
        }
        assert!(is_phy("phy0") && is_phy("phy12") && !is_phy("phy") && !is_phy("phy1234"));
    }

    #[test]
    fn a_speed_limits_device() {
        assert_eq!(speed_limit_mac("sldaabbccddeeff"), Some("aabbccddeeff"));
        assert_eq!(speed_limit_mac("sluAABBCCDDEE0f"), Some("AABBCCDDEE0f"));
        for other in [
            "",
            "sl",
            "sld",
            "slxaabbccddeeff",
            "sldaabbccddeef",
            "sldaabbccddeegg",
            "eth0",
        ] {
            assert_eq!(speed_limit_mac(other), None, "{other}");
        }
    }

    proptest! {
        #[test]
        fn accepted_device_names_are_path_and_flag_safe(s in "\\PC{0,24}") {
            if is_device_name(&s) {
                prop_assert!(!s.contains(['/', '\0']) && !matches!(s.as_str(), "" | "." | ".."));
                prop_assert!(!s.starts_with('-'));
            }
        }

        #[test]
        fn mac_round_trips(bytes in any::<[u8; 6]>()) {
            let text = format_mac(&bytes);
            prop_assert!(is_mac(&text));
            prop_assert_eq!(parse_mac(&text), Some(bytes));
        }
    }
}
