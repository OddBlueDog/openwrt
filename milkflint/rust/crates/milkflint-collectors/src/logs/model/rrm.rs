//! 802.11k: how a device hears us, from its link measurement reports and
//! beacon reports.

use super::fmt::{add, fixed, hex, int};
use super::lines::find;

/// 802.11's RCPI in dBm, where measured.
pub fn rcpi_dbm(v: Option<f64>) -> Option<f64> {
    v.filter(|v| *v <= 220.0).map(|v| v / 2.0 - 110.0)
}

/// 802.11's RSNI in dB, where measured.
pub fn rsni_db(v: Option<f64>) -> Option<f64> {
    v.filter(|v| *v < 255.0).map(|v| v / 2.0 - 10.0)
}

/// "-54.0 dBm, SNR 30.5 dB".
pub fn heard_text(rcpi: Option<f64>, rsni: Option<f64>) -> String {
    let mut t = rcpi_dbm(rcpi).map_or_else(
        || "an unmeasured level".to_owned(),
        |p| format!("{} dBm", fixed(p, 1)),
    );
    if let Some(n) = rsni_db(rsni) {
        add(&mut t, format_args!(", SNR {} dB", fixed(n, 1)));
    }
    t
}

/// A link measurement's reading.
///
/// Apple's devices put their RSSI there as a signed byte (200 for -56 dBm) instead of 802.11's RCPI, and leave RSNI
/// at 0: of the two readings, the one nearer what we hear from the device
/// (`ours`) is taken, and then RSNI 0 means not measured.
pub fn lm_text(rcpi: Option<f64>, rsni: Option<f64>, ours: Option<f64>) -> String {
    let std = rcpi_dbm(rcpi);
    let signed = rcpi
        .filter(|r| *r >= 128.0 && *r < 255.0)
        .map(|r| r - 256.0);
    if let (Some(signed), Some(ours)) = (signed, ours) {
        let off = |a: f64| if a > ours { a - ours } else { ours - a };
        if std.is_none_or(|s| off(signed) < off(s)) {
            let mut t = format!("{} dBm (sent as an RSSI)", int(signed));
            if let Some(n) = rsni.filter(|r| *r != 0.0 && !r.is_nan() && *r < 255.0) {
                add(
                    &mut t,
                    format_args!(", SNR {} dB", fixed(n / 2.0 - 10.0, 1)),
                );
            }
            return t;
        }
    }
    heard_text(rcpi, rsni)
}

/// hostapd's `<dev>: BEACON-RESP-RX <mac> <token> <mode> <report hex>`
/// line, as
/// `/hostapd: ([^:]+): BEACON-RESP-RX ([0-9a-f:]{17}) [0-9]+ ([0-9a-f]{2}) ?([0-9a-f]*)/`
/// took it apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Beacon {
    /// The interface.
    pub dev: String,
    /// The device.
    pub mac: String,
    /// Its answer's mode (two hex digits; non-zero is a refusal).
    pub mode: String,
    /// The report's bytes.
    pub report: Vec<i64>,
}

fn is_hex_lower(b: u8) -> bool {
    b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
}

/// [`Beacon`] from a line's `<facility.level> <tag>: <message>`.
pub fn beacon(rest: &[u8]) -> Option<Beacon> {
    memchr::memmem::find_iter(rest, b"hostapd: ").find_map(|at| {
        let r = rest.get(at.saturating_add(9)..)?;
        let colon = r.iter().position(|b| *b == b':')?;
        if colon == 0 {
            return None;
        }
        let dev = r.get(..colon)?;
        let r = r.get(colon..)?.strip_prefix(b": BEACON-RESP-RX ")?;
        let mac = r.get(..17)?;
        if !mac.iter().all(|b| is_hex_lower(*b) || *b == b':') {
            return None;
        }
        let r = r.get(17..)?.strip_prefix(b" ")?;
        let d = r.iter().take_while(|b| b.is_ascii_digit()).count();
        let r = r.get(d..)?.strip_prefix(b" ").filter(|_| d > 0)?;
        let mode = r.get(..2).filter(|m| m.iter().all(|b| is_hex_lower(*b)))?;
        let after = r.get(2..).unwrap_or_default();
        let after = after.strip_prefix(b" ").unwrap_or(after);
        let h = after.iter().take_while(|b| is_hex_lower(**b)).count();
        let hexes = after.get(..h).unwrap_or_default();
        let report = hexes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| hex(p).unwrap_or(0))
            .collect();
        Some(Beacon {
            dev: String::from_utf8_lossy(dev).into_owned(),
            mac: String::from_utf8_lossy(mac).into_owned(),
            mode: String::from_utf8_lossy(mode).into_owned(),
            report,
        })
    })
}

/// A beacon report's line after `<who>: `.
pub fn beacon_text(b: &Beacon) -> String {
    let mode = hex(b.mode.as_bytes()).unwrap_or(0);
    if mode != 0 || b.report.len() < 21 {
        return format!("wouldn't give a beacon report (mode {})", b.mode);
    }
    let byte = |i: usize| b.report.get(i).copied().unwrap_or(0);
    let bssid = (15..21)
        .map(|i| format!("{:02x}", byte(i)))
        .collect::<Vec<_>>()
        .join(":");
    #[allow(clippy::cast_precision_loss, reason = "bytes")]
    let heard = heard_text(Some(byte(13) as f64), Some(byte(14) as f64));
    format!(
        "its scan table has {bssid} on ch {} at {heard} (beacon report)",
        byte(1)
    )
}

/// Whether hostapd's line is a beacon report (they're kept for the next
/// sample).
pub fn is_beacon_line(rest: &[u8]) -> bool {
    find(rest, b"BEACON-RESP-RX ").is_some()
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::indexing_slicing,
    reason = "tests"
)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn link_measurements() {
        assert_eq!(
            heard_text(Some(112.0), Some(81.0)),
            "-54.0 dBm, SNR 30.5 dB"
        );
        assert_eq!(heard_text(Some(255.0), Some(255.0)), "an unmeasured level");
        // Apple's RSSI as a signed byte: 200 is -56 dBm, nearer -55 than RCPI's -10
        assert_eq!(
            lm_text(Some(200.0), Some(0.0), Some(-55.0)),
            "-56 dBm (sent as an RSSI)"
        );
        assert_eq!(
            lm_text(Some(200.0), Some(40.0), Some(-55.0)),
            "-56 dBm (sent as an RSSI), SNR 10.0 dB"
        );
        // a real RCPI nearer what we hear
        assert_eq!(
            lm_text(Some(130.0), Some(60.0), Some(-45.0)),
            "-45.0 dBm, SNR 20.0 dB"
        );
        assert_eq!(lm_text(Some(200.0), None, None), "-10.0 dBm");
    }

    #[test]
    fn beacon_reports() {
        let report = format!("5124{}c850112233445566{}", "00".repeat(11), "0000");
        let line = format!(
            "daemon.notice hostapd: phy1-ap0: BEACON-RESP-RX 02:00:00:00:02:00 1 00 {report}"
        );
        let b = beacon(line.as_bytes()).unwrap();
        assert_eq!(
            (b.dev.as_str(), b.mac.as_str(), b.mode.as_str()),
            ("phy1-ap0", "02:00:00:00:02:00", "00")
        );
        assert_eq!(
            beacon_text(&b),
            "its scan table has 11:22:33:44:55:66 on ch 36 at -10.0 dBm, SNR 30.0 dB (beacon report)"
        );
        let refused =
            beacon(b"daemon.notice hostapd: phy1-ap0: BEACON-RESP-RX 02:00:00:00:02:00 1 04")
                .unwrap();
        assert_eq!(
            beacon_text(&refused),
            "wouldn't give a beacon report (mode 04)"
        );
        assert_eq!(
            beacon(b"hostapd: phy1-ap0: BEACON-RESP-RX 02:00:00:00:02:0 1 00"),
            None
        );
        // no interface before it
        assert_eq!(
            beacon(b"hostapd: : BEACON-RESP-RX 02:00:00:00:02:00 1 00"),
            None
        );
        assert!(is_beacon_line(line.as_bytes()));
    }

    proptest! {
        #[test]
        fn never_panics(bytes in prop::collection::vec(any::<u8>(), 0..200), r in any::<f64>(), n in any::<f64>(), o in any::<f64>()) {
            if let Some(b) = beacon(&bytes) { let _ = beacon_text(&b); }
            let _ = lm_text(Some(r), Some(n), Some(o));
        }
    }
}
