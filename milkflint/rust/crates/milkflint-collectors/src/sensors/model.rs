//! The recorder's rules, without input or output.

use serde_json::{Map, Value, json};

/// Seconds between samples.
pub const INTERVAL: u64 = 10;
/// Seconds between readings of the Wi-Fi radios' sensors.
pub const WIFI_EVERY: u64 = 60;
/// Samples kept: an hour.
pub const KEEP: usize = 360;
/// A quiet time further ahead than this is a clock that jumped back.
const QUIET_MAX: i64 = 600;

/// A temperature as the recorder keeps it: ucode's `int(c * 10 + 0.5) /
/// 10.0` (`int()` cuts toward zero, so -4.56 °C is -4.5).
#[allow(
    clippy::suboptimal_flops,
    reason = "ucode multiplies and adds in two steps: the same rounding"
)]
pub fn rounded(celsius: f64) -> f64 {
    (celsius * 10.0 + 0.5).trunc() / 10.0
}

/// `{ name: °C }` from `milkflint stats`'s `temperatures`.
pub fn temperatures(stats: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    for t in stats
        .get("temperatures")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let name = match t.get("name") {
            Some(Value::String(s)) => s.clone(),
            // ucode's key for a missing name: "null"
            None | Some(Value::Null) => "null".to_owned(),
            Some(other) => other.to_string(),
        };
        let celsius = t.get("celsius").and_then(Value::as_f64).unwrap_or(0.0);
        drop(out.insert(name, json!(rounded(celsius))));
    }
    out
}

/// Whether the Wi-Fi firmware may be asked: not before the logs keeper's
/// quiet time (`/tmp/milkflint/wifi-quiet`, epoch s) has passed, unless it
/// is absurdly far ahead.
pub const fn calm(quiet_until: Option<i64>, now: i64) -> bool {
    !matches!(quiet_until, Some(q) if q > now && q.saturating_sub(now) <= QUIET_MAX)
}

/// ucode's `int(text)` for the quiet file: its leading integer, `None`
/// for none (NaN).
pub fn leading_int(text: &str) -> Option<i64> {
    let t = text.trim();
    let digits_from = usize::from(t.starts_with(['-', '+']));
    let end = t
        .char_indices()
        .skip(digits_from)
        .find(|(_, c)| !c.is_ascii_digit())
        .map_or(t.len(), |(i, _)| i);
    if end <= digits_from {
        return None;
    }
    t.get(..end)?.parse().ok()
}

/// The samples carried over from the last run (`samples` if it's a list).
pub fn carried(state: Option<&Value>) -> Vec<Value> {
    state
        .and_then(|s| s.get("samples"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// Appends a sample, keeping the last [`KEEP`].
pub fn push_sample(samples: &mut Vec<Value>, t: u64, c: Map<String, Value>) {
    samples.push(json!({ "t": t, "c": Value::Object(c) }));
    if samples.len() > KEEP {
        let extra = samples.len().saturating_sub(KEEP);
        drop(samples.drain(..extra));
    }
}

/// `temp*_input` files of a Wi-Fi radio's hwmon, and their values in m°C:
/// `{ "hwmonN/tempM_input": value }`.
pub fn is_temp_input(file: &str) -> bool {
    file.strip_prefix("temp")
        .and_then(|r| r.strip_suffix("_input"))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// A reading if it's an integer (`-?[0-9]+`).
pub fn reading(text: &str) -> Option<i64> {
    let t = text.trim();
    let body = t.strip_prefix('-').unwrap_or(t);
    if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    t.parse().ok()
}

/// Whether a hwmon's device is a Wi-Fi radio (`…/ieee80211/phyN`).
pub fn is_wifi_device(real: &str) -> bool {
    real.rsplit_once("/ieee80211/")
        .and_then(|(_, phy)| phy.strip_prefix("phy"))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::float_cmp,
    reason = "tests"
)]
mod tests {
    use super::*;

    #[test]
    fn rounds_as_ucode() {
        // ucode: int(-4.56*10+0.5)/10.0 = -4.5; int(45.04*10+0.5)/10.0 = 45
        assert_eq!(rounded(-4.56), -4.5);
        assert_eq!(rounded(45.04), 45.0);
        assert_eq!(rounded(45.05), 45.1);
    }

    #[test]
    fn temperatures_by_name() {
        let stats = json!({"temperatures": [
            {"name": "cpu", "celsius": 51.27},
            {"name": "phy0", "celsius": 44}
        ]});
        assert_eq!(
            Value::Object(temperatures(&stats)),
            json!({"cpu": 51.3, "phy0": 44.0})
        );
        assert_eq!(temperatures(&json!({})).len(), 0);
    }

    #[test]
    fn quiet_time() {
        assert!(calm(None, 1000));
        assert!(!calm(Some(1100), 1000));
        assert!(calm(Some(1000), 1000));
        // a clock that jumped back: ignored
        assert!(calm(Some(1700), 1000));
        assert_eq!(leading_int(" 1234\n"), Some(1234));
        assert_eq!(leading_int("12ab"), Some(12));
        assert_eq!(leading_int("abc"), None);
        assert_eq!(leading_int(""), None);
    }

    #[test]
    fn keeps_an_hour() {
        let mut samples = Vec::new();
        for t in 0..400 {
            push_sample(&mut samples, t, Map::new());
        }
        assert_eq!(samples.len(), KEEP);
        assert_eq!(samples.first().and_then(|s| s.get("t")), Some(&json!(40)));
    }

    #[test]
    fn hwmon_names() {
        assert!(is_temp_input("temp1_input"));
        assert!(!is_temp_input("temp_input"));
        assert!(!is_temp_input("temp1_max"));
        assert_eq!(reading("45000\n"), Some(45_000));
        assert_eq!(reading("-12"), Some(-12));
        assert_eq!(reading("4.5"), None);
        assert!(is_wifi_device(
            "/sys/devices/platform/soc/18000000.wifi/ieee80211/phy0"
        ));
        assert!(!is_wifi_device(
            "/sys/devices/virtual/thermal/thermal_zone0"
        ));
    }

    #[test]
    fn carries_samples_over() {
        assert_eq!(carried(Some(&json!({"samples": [{"t": 1}]}))).len(), 1);
        assert_eq!(carried(Some(&json!({"samples": 3}))), Vec::<Value>::new());
        assert_eq!(carried(None), Vec::<Value>::new());
    }
}
