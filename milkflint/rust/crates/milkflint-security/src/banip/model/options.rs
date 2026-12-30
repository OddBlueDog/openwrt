//! banIP's options as the page may set them: each value checked against
//! banIP's own rules (`banip-options.json`, read at run time as the plugin
//! read it: its patterns are POSIX EREs, see [`super::ere`]).

use std::collections::HashSet;

use milkflint_core::{inet, names};
use milkflint_sys::uci::Package;
use serde_json::{Map, Value};

use super::ere::{self, Regex};
use super::uc::{as_list, get, plus, uci_value};

/// The rules: `{ options: {}, items: {}, milkflint: {} }` as the file has
/// them (the plugin's default when it's missing or isn't JSON).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec(pub Value);

impl Spec {
    /// From the file's text (`None`: no file).
    pub fn from_text(text: Option<&str>) -> Self {
        let v = text
            .and_then(|t| milkflint_core::ucjson::parse(t).ok())
            .filter(|v| !v.is_null());
        Self(
            v.unwrap_or_else(|| serde_json::json!({ "options": {}, "items": {}, "milkflint": {} })),
        )
    }

    /// `spec().options`, as an object (empty when it isn't one).
    pub fn options(&self) -> Map<String, Value> {
        get(Some(&self.0), "options")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    }

    /// `spec().options[name]`.
    pub fn option(&self, name: &str) -> Option<&Value> {
        get(get(Some(&self.0), "options"), name)
    }

    /// `spec().milkflint`.
    pub fn milkflint(&self) -> Map<String, Value> {
        get(Some(&self.0), "milkflint")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    }

    fn item_pattern(&self, item: Option<&Value>) -> Option<&Value> {
        let name = item.and_then(Value::as_str)?;
        get(get(Some(&self.0), "items"), name)
    }
}

/// What a check found wrong (`Err` is the plugin throwing: a pattern in
/// the rules that musl refuses).
pub type Check = Result<Option<&'static str>, ere::Refused>;

/// The feed names and country codes a value is checked against.
#[derive(Debug, Clone, Default)]
pub struct Ctx {
    /// The catalogue's feed names.
    pub feeds: HashSet<String>,
    /// Country code → registry (`banip.countries`), in the file's order.
    pub countries: Map<String, Value>,
}

fn str_of(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str)
}

fn type_is(o: &Value, t: &str) -> bool {
    str_of(o.get("type")) == Some(t)
}

/// `regexp(pattern)` of a rule's pattern (a non-string, as ucode would
/// stringify it), as musl reads it (in a bracket `\x01` is a backslash, an
/// `x`, `0` and `1`, so the file's patterns hold such characters as
/// themselves).
fn compile(p: &Value) -> Result<Regex, ere::Refused> {
    Regex::new(&super::uc::template(Some(p)))
}

/// `int_ok`: `-?[0-9]{1,9}` within the rule's min and max.
fn int_ok(v: &str, o: &Value) -> bool {
    let digits = v.strip_prefix('-').unwrap_or(v);
    if digits.len() > 9 || !names::digits(digits) {
        return false;
    }
    let n = v.parse::<i64>().unwrap_or(0);
    let bound = |key: &str, default: f64| {
        o.get(key)
            .filter(|x| !x.is_null())
            .map_or(default, |x| plus(Some(x)).as_f64())
    };
    #[allow(clippy::cast_precision_loss, reason = "nine digits fit a double")]
    let n = n as f64;
    n >= bound("min", -2_147_483_648.0) && n <= bound("max", 2_147_483_647.0)
}

/// `ports_ok`: every `n` or `a-b` word a port, `a <= b`.
fn ports_ok(v: &str) -> bool {
    for t in v.split(' ') {
        let (a, b) = match t.split_once('-') {
            Some((a, b)) => (a, Some(b)),
            None => (t, None),
        };
        if !names::digits(a) || !b.is_none_or(names::digits) {
            continue;
        }
        let num = |s: &str| s.parse::<u64>().unwrap_or(u64::MAX);
        let lo = num(a);
        let hi = b.map_or(lo, num);
        if !(1..=65535).contains(&lo) || hi < lo || hi > 65535 {
            return false;
        }
    }
    true
}

/// banIP combines log terms, so skips back-references and patterns
/// which match an empty line.
pub fn regex_ok(term: &str) -> bool {
    let t = term
        .strip_prefix("first:")
        .or_else(|| term.strip_prefix("last:"))
        .unwrap_or(term);
    !t.replace(r"\\", "")
        .as_bytes()
        .windows(2)
        .any(|pair| matches!(pair, [b'\\', b'1'..=b'9']))
        && Regex::new(t).is_ok_and(|re| !re.is_match(""))
}

fn index_of(values: Option<&Value>, v: &str) -> bool {
    values
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(v)))
}

/// `check_value(name, value, ctx)`: `None` when banIP takes it, else what's
/// wrong.
///
/// # Errors
/// The rules hold a pattern musl refuses (the plugin threw: `internal`).
pub fn check_value(spec: &Spec, name: &str, value: &Value, ctx: Option<&Ctx>) -> Check {
    let Some(o) = spec.option(name).filter(|o| super::uc::truthy(*o)) else {
        return Ok(Some("unknown"));
    };
    if type_is(o, "list") {
        let Some(items) = value.as_array() else {
            return Ok(Some("type"));
        };
        if items.len() > 1000 {
            return Ok(Some("too_many"));
        }
        let pattern = spec.item_pattern(o.get("item"));
        let re = pattern
            .filter(|p| super::uc::truthy(*p))
            .map(compile)
            .transpose()?;
        let item = str_of(o.get("item"));
        let mut seen = HashSet::new();
        for v in items {
            let Some(s) = v.as_str().filter(|s| !s.contains('\0')) else {
                return Ok(Some("item"));
            };
            if !re.as_ref().is_some_and(|r| r.is_match(s)) {
                return Ok(Some("item"));
            }
            if !seen.insert(s) {
                return Ok(Some("duplicate"));
            }
            match item {
                Some("feed") => {
                    if let Some(c) = ctx
                        && s != "allowlist"
                        && s != "blocklist"
                        && !c.feeds.contains(s)
                    {
                        return Ok(Some("feed"));
                    }
                }
                Some("country") => {
                    if let Some(c) = ctx
                        && !super::uc::truthy(c.countries.get(s))
                    {
                        return Ok(Some("country"));
                    }
                }
                Some("asn") if plus(Some(v)).as_f64() > 4_294_967_295.0 => {
                    return Ok(Some("item"));
                }
                Some("logterm") if !regex_ok(s) => {
                    return Ok(Some("regex"));
                }
                _ => {}
            }
        }
        return Ok(None);
    }
    let Some(s) = value.as_str() else {
        return Ok(Some("type"));
    };
    Ok(match str_of(o.get("type")) {
        Some("bool") => (s != "0" && s != "1").then_some("bool"),
        Some("int") => (!int_ok(s, o)).then_some("range"),
        Some("enum") => (!index_of(o.get("values"), s)).then_some("value"),
        Some("path") => {
            let ok = (2..=121).contains(&s.len())
                && s.starts_with('/')
                && s.bytes()
                    .skip(1)
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'/' | b'-'))
                && !s.contains("..");
            (!ok).then_some("path")
        }
        Some("string") => {
            let re = compile(o.get("pattern").unwrap_or(&Value::Null))?;
            if s.contains('\0') || !re.is_match(s) {
                Some("format")
            } else if str_of(o.get("check")) == Some("ports") && !ports_ok(s) {
                Some("range")
            } else if str_of(o.get("check")) == Some("address") && inet::pton(s).is_none() {
                Some("format")
            } else {
                None
            }
        }
        _ => Some("type"),
    })
}

/// `check_milkflint(name, value)`: one of MilkFlint's own banIP settings.
///
/// # Errors
/// As [`check_value`].
pub fn check_milkflint(spec: &Spec, name: &str, value: &Value) -> Check {
    let mf = spec.milkflint();
    let Some(o) = mf.get(name).filter(|o| super::uc::truthy(*o)) else {
        return Ok(Some("unknown"));
    };
    let Some(s) = value.as_str() else {
        return Ok(Some("type"));
    };
    if type_is(o, "enum") {
        return Ok((!index_of(o.get("values"), s)).then_some("value"));
    }
    if type_is(o, "int") {
        return Ok((!int_ok(s, o)).then_some("range"));
    }
    let re = compile(o.get("pattern").unwrap_or(&Value::Null))?;
    Ok((s.contains('\0') || !re.is_match(s)).then_some("format"))
}

/// `current(c)`: `banip.global` as it is, every option the rules know, a
/// list as a list.
pub fn current(spec: &Spec, banip: Option<&Package>) -> Map<String, Value> {
    let mut out = Map::new();
    for (name, o) in spec.options() {
        let v = banip.and_then(|p| p.get("global", &name));
        let value = if type_is(&o, "list") {
            Value::Array(as_list(v).into_iter().map(Value::String).collect())
        } else {
            uci_value(v)
        };
        drop(out.insert(name, value));
    }
    out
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
    use serde_json::json;

    const OPTIONS: &str = include_str!(
        "../../../../../../../package/milkflint/milkflint-ui/files/features/banip/bin/banip-options.json"
    );

    fn spec() -> Spec {
        Spec::from_text(Some(OPTIONS))
    }

    fn ctx() -> Ctx {
        let mut c = Ctx::default();
        let _ = c.feeds.insert("debl".to_owned());
        drop(c.countries.insert("de".to_owned(), json!("RIPE")));
        drop(c.countries.insert("zz".to_owned(), json!("")));
        c
    }

    fn check(name: &str, v: &Value) -> Option<&'static str> {
        check_value(&spec(), name, v, Some(&ctx())).unwrap()
    }

    #[test]
    fn every_kind_of_value() {
        assert_eq!(check("ban_reboot", &json!("1")), Some("unknown"));
        assert_eq!(check("ban_debug", &json!("1")), None);
        assert_eq!(check("ban_debug", &json!("2")), Some("bool"));
        assert_eq!(check("ban_debug", &json!(1)), Some("type"));
        assert_eq!(check("ban_debug", &json!(["1"])), Some("type"));
        assert_eq!(check("ban_triggerdelay", &json!("300")), None);
        assert_eq!(check("ban_triggerdelay", &json!("301")), Some("range"));
        assert_eq!(check("ban_triggerdelay", &json!("0300")), None);
        assert_eq!(check("ban_nicelimit", &json!("-20")), None);
        assert_eq!(check("ban_nicelimit", &json!("-21")), Some("range"));
        assert_eq!(check("ban_cores", &json!("1234567890")), Some("range"));
        assert_eq!(check("ban_cores", &json!("")), Some("range"));
        assert_eq!(check("ban_fetchcmd", &json!("curl")), None);
        assert_eq!(check("ban_fetchcmd", &json!("nc")), Some("value"));
        assert_eq!(check("ban_basedir", &json!("/tmp/x")), None);
        assert_eq!(check("ban_basedir", &json!("/tmp/../etc")), Some("path"));
        assert_eq!(check("ban_basedir", &json!("tmp")), Some("path"));
        assert_eq!(check("ban_basedir", &json!("/")), Some("path"));
        assert_eq!(
            check("ban_basedir", &json!(format!("/{}", "a".repeat(120)))),
            None
        );
        assert_eq!(
            check("ban_basedir", &json!(format!("/{}", "a".repeat(121)))),
            Some("path")
        );
        assert_eq!(check("ban_basedir", &json!("/tmp/a b")), Some("path"));
        assert_eq!(check("ban_allowflag", &json!("udp 51820")), None);
        assert_eq!(check("ban_allowflag", &json!("udp 70000")), Some("range"));
        assert_eq!(check("ban_allowflag", &json!("udp 0")), Some("range"));
        assert_eq!(check("ban_allowflag", &json!("20-10")), Some("range"));
        assert_eq!(check("ban_allowflag", &json!("udp;reboot")), Some("format"));
        assert_eq!(check("ban_resolver", &json!("9.9.9.9")), None);
        assert_eq!(check("ban_resolver", &json!("9.9.9")), Some("format"));
        assert_eq!(check("ban_authkey", &json!("two words")), Some("format"));
        assert_eq!(check("ban_authkey", &json!("a'b")), Some("format"));
        assert_eq!(check("ban_mailreceiver", &json!("me@example.com")), None);
        assert_eq!(check("ban_nftexpiry", &json!("1h")), None);
        assert_eq!(check("ban_nftexpiry", &json!("1h$(x)")), Some("format"));
    }

    #[test]
    fn lists() {
        assert_eq!(check("ban_feed", &json!(["debl", "allowlist"])), None);
        assert_eq!(check("ban_feed", &json!(["nosuch"])), Some("feed"));
        assert_eq!(
            check("ban_feed", &json!(["debl", "debl"])),
            Some("duplicate")
        );
        assert_eq!(check("ban_feed", &json!(["Debl"])), Some("item"));
        assert_eq!(check("ban_feed", &json!([5])), Some("item"));
        assert_eq!(check("ban_feed", &json!("debl")), Some("type"));
        assert_eq!(
            check("ban_feed", &json!(vec!["debl"; 1001])),
            Some("too_many")
        );
        assert_eq!(check("ban_country", &json!(["de"])), None);
        assert_eq!(check("ban_country", &json!(["zz"])), Some("country"));
        assert_eq!(check("ban_country", &json!(["fr"])), Some("country"));
        assert_eq!(check("ban_asn", &json!(["4294967295"])), None);
        assert_eq!(check("ban_asn", &json!(["4294967296"])), Some("item"));
        assert_eq!(check("ban_asn", &json!(["0"])), Some("item"));
        assert_eq!(check("ban_region", &json!(["RIPE"])), None);
        assert_eq!(check("ban_dev", &json!(["eth1", "br-lan.10"])), None);
        assert_eq!(check("ban_dev", &json!(["eth1 x"])), Some("item"));
        assert_eq!(check("ban_dev", &json!(["-wan"])), Some("item"));
        assert_eq!(check("ban_dev", &json!(["wan:1"])), Some("item"));
        assert_eq!(check("ban_allowurl", &json!(["https://a.b/c.txt"])), None);
        assert_eq!(
            check("ban_allowurl", &json!(["https://a.b/$(x)"])),
            Some("item")
        );
        // the log terms' rule: any text without control characters (the
        // file holds the characters themselves: musl reads `\x01` inside a
        // bracket as `\`, `x`, `0` and `1`, which refused banIP's own
        // default terms)
        assert_eq!(check("ban_logterm", &json!(["luci login"])), None);
        assert_eq!(check("ban_logterm", &json!(["luci: failed login"])), None);
        assert_eq!(
            check("ban_logterm", &json!(["Exit before auth from"])),
            None
        );
        assert_eq!(check("ban_logterm", &json!(["port 22"])), None);
        assert_eq!(check("ban_logterm", &json!(["a\u{1}b"])), Some("item"));
        assert_eq!(check("ban_logterm", &json!(["a\nb"])), Some("item"));
        assert_eq!(check("ban_logterm", &json!(["a\u{7f}b"])), Some("item"));
        assert_eq!(check("ban_logterm", &json!(["a(b"])), Some("regex"));
        assert_eq!(
            check("ban_logterm", &json!(["first:\"GET /wp-login"])),
            None
        );
        assert_eq!(check("ban_logterm", &json!(["first:"])), Some("regex"));
        assert_eq!(check("ban_logterm", &json!(["first:.*"])), Some("regex"));
        assert_eq!(
            check("ban_logterm", &json!([r"last:(user)\1"])),
            Some("regex")
        );
        assert_eq!(check("ban_logterm", &json!([r"user\\1"])), None);
        assert_eq!(check("ban_logterm", &json!(["last:a|b"])), None);
        assert_eq!(check("ban_logterm", &json!(["a|b"])), None);
        assert_eq!(check("ban_feed", &json!([])), None);
        // no catalogue to check against
        assert_eq!(
            check_value(&spec(), "ban_feed", &json!(["nosuch"]), None).unwrap(),
            None
        );
    }

    #[test]
    fn milkflint_settings() {
        let s = spec();
        let c = |n: &str, v: Value| check_milkflint(&s, n, &v).unwrap();
        assert_eq!(c("schedule", json!("weekly")), None);
        assert_eq!(c("schedule", json!("hourly")), Some("value"));
        assert_eq!(c("time", json!("23:59")), None);
        assert_eq!(c("time", json!("24:00")), Some("format"));
        assert_eq!(c("day", json!("6")), None);
        assert_eq!(c("day", json!("7")), Some("range"));
        assert_eq!(c("day", json!(6)), Some("type"));
        assert_eq!(c("nope", json!("x")), Some("unknown"));
    }

    #[test]
    fn missing_or_broken_rules() {
        let none = Spec::from_text(None);
        assert_eq!(
            check_value(&none, "ban_debug", &json!("1"), None).unwrap(),
            Some("unknown")
        );
        let broken = Spec::from_text(Some("{ not json"));
        assert_eq!(broken, none);
        let bad = Spec::from_text(Some(
            r#"{"options":{"x":{"type":"string","pattern":"(a"}}}"#,
        ));
        assert!(check_value(&bad, "x", &json!("a"), None).is_err());
    }

    #[test]
    fn as_the_config_has_it() {
        let p = Package::parse(
            "banip",
            "config banip 'global'\n\toption ban_feed 'debl  cinsscore'\n\toption ban_debug '1'\n\tlist ban_dev 'eth1'\n",
        )
        .unwrap();
        let c = current(&spec(), Some(&p));
        assert_eq!(c["ban_feed"], json!(["debl", "cinsscore"]));
        assert_eq!(c["ban_debug"], json!("1"));
        assert_eq!(c["ban_dev"], json!(["eth1"]));
        assert_eq!(c["ban_cores"], json!(null));
        assert_eq!(c.keys().next().map(String::as_str), Some("ban_enabled"));
    }

    /// A NUL ends the text for musl's `regexec`: what comes after it would
    /// get past the rules.
    #[test]
    fn a_nul_is_never_taken() {
        for (name, value, why) in [
            ("ban_debug", "1\0", "bool"),
            ("ban_triggerdelay", "30\0", "range"),
            ("ban_fetchcmd", "curl\0", "value"),
            ("ban_basedir", "/tmp/x\0", "path"),
            ("ban_mailreceiver", "me@example.com\0x", "format"),
        ] {
            assert_eq!(check(name, &json!(value)), Some(why), "{name}");
        }
        assert_eq!(check("ban_feed", &json!(["debl\0"])), Some("item"));
        let s = spec();
        let ours = |name: &str, v: &str| check_milkflint(&s, name, &json!(v)).unwrap();
        assert_eq!(ours("schedule", "weekly\0"), Some("value"));
        assert_eq!(ours("day", "6\0"), Some("range"));
        assert_eq!(ours("time", "23:59\0x"), Some("format"));
    }

    #[test]
    fn rules_of_a_kind_that_is_not_known() {
        let odd = Spec::from_text(Some(
            r#"{ "options": {
                "x": { "type": "colour" }, "n": { "type": "string", "pattern": 5 },
                "l": { "type": "list", "item": "nothing" }
            } }"#,
        ));
        let of = |name: &str, v: Value| check_value(&odd, name, &v, None).unwrap();
        assert_eq!(of("x", json!("red")), Some("type"));
        assert_eq!(
            (of("n", json!("15")), of("n", json!("1"))),
            (None, Some("format"))
        );
        assert_eq!(
            (of("l", json!(["a"])), of("l", json!([]))),
            (Some("item"), None)
        );
    }

    proptest! {
        #[test]
        fn never_panics(name in "ban_[a-z]{2,14}", v in "\\PC{0,60}", list in proptest::collection::vec("\\PC{0,30}", 0..5)) {
            let s = spec();
            let _ = check_value(&s, &name, &json!(v), Some(&ctx()));
            let _ = check_value(&s, &name, &json!(list), Some(&ctx()));
            let _ = check_milkflint(&s, &name, &json!(v));
        }
    }
}
