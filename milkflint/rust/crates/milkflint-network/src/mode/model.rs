//! What the mode feature works out without touching the router: addresses
//! and netmasks as `features/mode/rpcd.uc` checked them, ucode's ways of
//! reading a config's values, and the WAN port.

use milkflint_core::inet::{self, Ip};
use milkflint_core::names::digits;
use milkflint_core::ucjson;
use milkflint_sys::uci::UciValue;
use serde_json::{Map, Value};

/// Where the switch's progress and request are.
pub const DIR: &str = "/tmp/milkflint";
pub const STATE: &str = "/tmp/milkflint/mode.json";
pub const REQUEST: &str = "/tmp/milkflint/mode-request.json";
/// Held while a switch is started.
pub const LOCK: &str = "/tmp/milkflint/mode.lock";
/// The configs a switch copies first (and puts back if it fails).
pub const COPY: &str = "/tmp/milkflint/mode-before";
/// Where router mode's settings are kept in access point mode.
pub const SAVED: &str = "milkflint_router";
pub const CONFIGS: [&str; 8] = [
    "network",
    "dhcp",
    "firewall",
    "sqm",
    "upnpd",
    "wireless",
    "milkflint",
    SAVED,
];
/// The configs a switch writes whose services apply them.
pub const SERVICE_CONFIGS: [&str; 6] = ["network", "dhcp", "firewall", "sqm", "upnpd", "wireless"];
/// The LAN interface's options that addressing sets, in either mode.
pub const LAN_ADDRESSING: [&str; 9] = [
    "ipaddr",
    "netmask",
    "gateway",
    "dns",
    "broadcast",
    "ip6assign",
    "ip6hint",
    "ip6class",
    "ip6ifaceid",
];
pub const SWITCHER: &str = "/usr/libexec/milkflint/mode-switch";
pub const WATCHDOG: &str = "/usr/libexec/milkflint/mode-switch-watchdog";

/// How long a switch may take to prove the new mode works (`WAIT_S`).
pub fn wait_s(target: &str) -> i64 {
    if target == "ap" { 120 } else { 45 }
}

/// ucode's `split(text, /\s+/)`: at every run of white space (musl's
/// `[[:space:]]`), an empty piece before a leading run and after a
/// trailing one; `[""]` for empty text.
pub fn split_ws(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut piece = String::new();
    let mut in_space = false;
    for c in text.chars() {
        if matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r') {
            if !in_space {
                out.push(std::mem::take(&mut piece));
                in_space = true;
            }
        } else {
            in_space = false;
            piece.push(c);
        }
    }
    out.push(piece);
    out
}

/// mode-switch's `as_list`: a list as it is, a value split at white space,
/// nothing for none.
pub fn as_list(v: Option<&UciValue>) -> Vec<String> {
    milkflint_sys::uci::as_list(v)
}

/// A config's value as ucode has it: a string, an array, or null.
pub fn value_of(v: Option<&UciValue>) -> Value {
    v.map_or(Value::Null, UciValue::to_ucode)
}

/// rpcd.uc's `first()`: a list's first value, or the value.
pub fn first(v: Option<&UciValue>) -> Value {
    match v {
        None => Value::Null,
        Some(UciValue::Single(s)) => Value::String(s.clone()),
        Some(UciValue::List(l)) => l.first().map_or(Value::Null, |s| Value::String(s.clone())),
    }
}

/// ucode's `v == true`: compared as numbers unless both are strings or
/// both arrays/objects.
#[allow(clippy::float_cmp, reason = "ucode compares the numbers exactly")]
pub fn loosely_true(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() == Some(1.0),
        Value::String(s) => milkflint_core::uc::to_number(s).as_f64() == 1.0,
        Value::Null | Value::Array(_) | Value::Object(_) => false,
    }
}

/// rpcd.uc's `ip4()`: an IPv4 address (as `iptoarr` reads one) as a
/// number, `None` for anything else.
pub fn ip4(v: &Value) -> Option<u32> {
    match inet::pton(v.as_str()?)? {
        Ip::V4(b) => Some(u32::from_be_bytes(b)),
        Ip::V6(_) => None,
    }
}

/// A netmask's prefix length (none for one that isn't a netmask).
pub fn prefix_of(mask: &Value) -> Option<u32> {
    let m = ip4(mask)?;
    (0..=32_u32).find(|&p| m == mask_of(p))
}

const fn mask_of(p: u32) -> u32 {
    if p == 0 {
        0
    } else {
        u32::MAX << (32_u32.saturating_sub(p))
    }
}

/// A fixed address for access point mode (`ipaddr`, `netmask`,
/// `gateway`, `dns` of the request): the error, or none if it's fine.
pub fn static_error(a: &Value) -> Option<&'static str> {
    let null = Value::Null;
    let get = |k: &str| a.get(k).unwrap_or(&null);
    let Some(ip) = ip4(get("ipaddr")) else {
        return Some("invalid ipaddr");
    };
    let Some(p) = prefix_of(get("netmask")).filter(|p| (8..=30).contains(p)) else {
        return Some("invalid netmask");
    };
    let mask = mask_of(p);
    let host = ip & !mask;
    if host == 0 || host == !mask {
        return Some("invalid ipaddr");
    }
    match ip4(get("gateway")) {
        Some(gw)
            if gw & mask == ip & mask && gw != ip && (gw & !mask) != 0 && (gw & !mask) != !mask => {
        }
        _ => return Some("invalid gateway"),
    }
    match get("dns").as_array() {
        Some(d) if d.len() <= 3 && d.iter().all(|x| ip4(x).is_some()) => None,
        _ => Some("invalid dns"),
    }
}

/// The board's WAN port: `/etc/board.json`'s `network.wan.device` (or the
/// network config's wan device when it has none), up to its first
/// character outside `[A-Za-z0-9_-]` (eth1.2 is eth1).
pub fn wan_port(board: Option<&Value>, config_device: Option<&UciValue>) -> Option<String> {
    let from_board = board
        .and_then(|b| b.get("network"))
        .and_then(|n| n.get("wan"))
        .and_then(|w| w.get("device"))
        .filter(|d| !d.is_null());
    let dev = from_board.map_or_else(
        || config_device.and_then(UciValue::as_str).map(str::to_owned),
        |d| d.as_str().map(str::to_owned),
    )?;
    let end = dev
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .unwrap_or(dev.len());
    (end > 0).then(|| dev.get(..end).unwrap_or_default().to_owned())
}

/// A VLAN-filtering bridge's VLAN device as its bridge and VLAN ID: the
/// VLANs page moves the LAN onto `br-lan.1`. `None` for anything else.
pub fn vlan_device(dev: &str) -> Option<(&str, &str)> {
    let (bridge, vid) = dev.rsplit_once('.')?;
    let ok = !bridge.is_empty()
        && vid.len() <= 4
        && digits(vid)
        && vid.parse::<u16>().is_ok_and(|n| (1..=4094).contains(&n));
    ok.then_some((bridge, vid))
}

/// `^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$`.
pub fn dotted_quad(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 4 && parts.iter().all(|p| digits(p))
}

/// The state file's text marked failed halfway (`mode-switch stopped-halfway`).
///
/// `mode-switch-watchdog` has put the copies back: the mode is the one the
/// switch came from. As the watchdog's ucode made it (checked in the VM):
/// no file, or `null`, is an empty object; an array is written back as it
/// was (ucode set nothing on it); anything else that isn't an object, or
/// isn't JSON, is left alone (`None`: ucode threw).
pub fn stopped_halfway(text: Option<&str>, now: i64) -> Option<String> {
    let parsed = match text {
        None => Value::Null,
        Some(t) => serde_json::from_str(t).ok()?,
    };
    let mut s = match parsed {
        Value::Null => Map::new(),
        Value::Object(m) => m,
        a @ Value::Array(_) => return Some(ucjson::to_string(&a)),
        _ => return None,
    };
    let from = s.get("from").cloned().unwrap_or(Value::Null);
    for (k, v) in [
        ("state", Value::from("failed")),
        ("mode", from),
        ("error", Value::from("the switch stopped halfway")),
        ("finished", Value::from(now)),
    ] {
        drop(s.insert(k.to_owned(), v));
    }
    Some(ucjson::to_string(&Value::Object(s)))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn splits_as_ucode() {
        assert_eq!(split_ws(""), [""]);
        assert_eq!(split_ws("a  b"), ["a", "b"]);
        assert_eq!(split_ws(" a\t"), ["", "a", ""]);
    }

    #[test]
    fn values_as_ucode_has_them() {
        let one = UciValue::Single("a".to_owned());
        let list = UciValue::List(vec!["a".to_owned(), "b".to_owned()]);
        assert_eq!(value_of(None), Value::Null);
        assert_eq!(value_of(Some(&one)), json!("a"));
        assert_eq!(value_of(Some(&list)), json!(["a", "b"]));
        assert_eq!(first(None), Value::Null);
        assert_eq!(
            (first(Some(&one)), first(Some(&list))),
            (json!("a"), json!("a"))
        );
        assert_eq!(first(Some(&UciValue::List(Vec::new()))), Value::Null);
        for v in [json!(true), json!(1), json!(1.0), json!("1"), json!("0x1")] {
            assert!(loosely_true(&v), "{v}");
        }
        for v in [
            json!(false),
            json!(2),
            json!("true"),
            json!(null),
            json!([1]),
            json!({}),
        ] {
            assert!(!loosely_true(&v), "{v}");
        }
        assert_eq!(ip4(&json!("1.2.3.4")), Some(0x0102_0304));
        for v in [json!("::1"), json!("x"), json!(5)] {
            assert_eq!(ip4(&v), None, "{v}");
        }
    }

    #[test]
    fn static_addresses() {
        let ok = json!({ "ipaddr": "10.0.2.20", "netmask": "255.255.255.0", "gateway": "10.0.2.2", "dns": [ "10.0.2.3" ] });
        assert_eq!(static_error(&ok), None);
        let with = |k: &str, v: Value| {
            let mut a = ok.clone();
            a[k] = v;
            static_error(&a)
        };
        assert_eq!(with("ipaddr", json!("10.0.2.0")), Some("invalid ipaddr"));
        assert_eq!(with("ipaddr", json!("10.0.2.255")), Some("invalid ipaddr"));
        assert_eq!(with("ipaddr", json!("010.0.2.20")), Some("invalid ipaddr"));
        // a /30 is allowed: .20 is then its network's own address
        assert_eq!(
            with("netmask", json!("255.255.255.252")),
            Some("invalid ipaddr")
        );
        assert_eq!(
            with("netmask", json!("255.0.255.0")),
            Some("invalid netmask")
        );
        assert_eq!(
            with("netmask", json!("255.255.255.254")),
            Some("invalid netmask")
        );
        assert_eq!(with("gateway", json!("10.0.3.1")), Some("invalid gateway"));
        assert_eq!(with("gateway", json!("10.0.2.20")), Some("invalid gateway"));
        assert_eq!(with("dns", json!(["1.1.1.1", "x"])), Some("invalid dns"));
        assert_eq!(with("dns", json!("1.1.1.1")), Some("invalid dns"));
        assert_eq!(with("dns", json!([])), None);
    }

    #[test]
    fn wan_ports() {
        let board = json!({ "network": { "wan": { "device": "eth1.2" } } });
        assert_eq!(wan_port(Some(&board), None).as_deref(), Some("eth1"));
        let cfg = UciValue::Single("wan".to_owned());
        assert_eq!(
            wan_port(Some(&json!({})), Some(&cfg)).as_deref(),
            Some("wan")
        );
        assert_eq!(
            wan_port(
                Some(&json!({ "network": { "wan": { "device": 5 } } })),
                Some(&cfg)
            ),
            None
        );
        assert_eq!(
            wan_port(None, Some(&UciValue::Single(".x".to_owned()))),
            None
        );
    }

    #[test]
    fn vlan_devices() {
        assert_eq!(vlan_device("br-lan.1"), Some(("br-lan", "1")));
        assert_eq!(vlan_device("br-lan.4094"), Some(("br-lan", "4094")));
        for d in [
            "br-lan",
            "br-lan.0",
            "br-lan.4095",
            "br-lan.12345",
            "br-lan.x",
            ".5",
            "br-lan.",
        ] {
            assert_eq!(vlan_device(d), None, "{d}");
        }
    }

    /// What the watchdog's ucode wrote in the VM, `finished` at 1796067142.
    #[test]
    fn stopped_halfway_as_the_watchdog_wrote_it() {
        let at = |t: Option<&str>| stopped_halfway(t, 1_796_067_142);
        let fresh = r#"{ "state": "failed", "mode": null, "error": "the switch stopped halfway", "finished": 1796067142 }"#;
        assert_eq!(at(None).as_deref(), Some(fresh), "no file");
        assert_eq!(at(Some("null")).as_deref(), Some(fresh));
        assert_eq!(
            at(Some(r#"{ "state": "switching" }"#)).as_deref(),
            Some(fresh),
            "no from"
        );
        assert_eq!(
            at(Some(r#"{ "state": "switching", "target": "ap", "from": "router", "started": 1700000000, "pid": 1234, "x": 1.5, "y": 2.0, "u": "caf\u00e9 \/ \u0001" }"#)).as_deref(),
            Some(r#"{ "state": "failed", "target": "ap", "from": "router", "started": 1700000000, "pid": 1234, "x": 1.5, "y": 2.0, "u": "café / \u0001", "mode": "router", "error": "the switch stopped halfway", "finished": 1796067142 }"#),
            "the state keeps its place, the rest go last"
        );
        assert_eq!(
            at(Some("{\"a\":1,\"a\":2}\n")).as_deref(),
            Some(
                r#"{ "a": 2, "state": "failed", "mode": null, "error": "the switch stopped halfway", "finished": 1796067142 }"#
            ),
            "a repeated key: the last value, the first place"
        );
        assert_eq!(
            at(Some("[1]")).as_deref(),
            Some("[ 1 ]"),
            "an array: as it was"
        );
        for left in ["5", "\"x\"", "true", "nonsense", "{\"a\":1} trailing", ""] {
            assert_eq!(
                at(Some(left)),
                None,
                "{left:?}: ucode threw, nothing written"
            );
        }
    }
}
