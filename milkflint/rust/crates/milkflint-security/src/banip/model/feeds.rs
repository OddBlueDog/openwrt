//! The feed catalogue: banIP's own (`banip.feeds`), the page's own feeds
//! (`/etc/milkflint/banip-feeds.json`) and banIP's custom feed file.
//!
//! Feeds are checked as luci-app-banip's custom feed editor checks them
//! (their addresses reach banIP's downloader and their rules banIP's
//! parser, so nothing odd may get through).

use milkflint_core::{names, ucjson};
use serde_json::{Map, Value, json};

use super::lists::{Kind, parse_entry};
use super::uc::{c_str, get, split_blank, trim, truthy};

/// A feed's fields, in the order the custom file has them.
pub const FEED_KEYS: [&str; 6] = ["url_4", "url_6", "rule", "chain", "descr", "flag"];

/// FNV-1a, 32 bits, as hex: tells a file MilkFlint wrote from one edited by
/// hand.
pub fn hash(s: &str) -> String {
    let mut h: u32 = 0x811c_9dc5;
    for b in s.bytes() {
        h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
    }
    format!("{h:08x}")
}

/// `^[a-z0-9]{3,15}$`.
fn name_ok(name: &str) -> bool {
    (3..=15).contains(&name.len())
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// The plugin's `URL_RE`: `http(s)://` and the characters a list address
/// may have.
fn url_ok(u: &str) -> bool {
    let rest = u
        .strip_prefix("https://")
        .or_else(|| u.strip_prefix("http://"));
    rest.is_some_and(|r| {
        !r.is_empty()
            && r.bytes().all(|c| {
                c.is_ascii_alphanumeric()
                    || matches!(
                        c,
                        b']' | b'['
                            | b'{'
                            | b'}'
                            | b'/'
                            | b'.'
                            | b'?'
                            | b'&'
                            | b'+'
                            | b'_'
                            | b'@'
                            | b'%'
                            | b'='
                            | b':'
                            | b'~'
                            | b'#'
                            | b'-'
                    )
            })
    })
}

/// `^(feed|suricata)( [^ "\\\x00-\x1f]{1,40}| "){1,3}$`.
pub fn rule_ok(rule: &str) -> bool {
    let Some(rest) = rule
        .strip_prefix("feed")
        .or_else(|| rule.strip_prefix("suricata"))
    else {
        return false;
    };
    let Some(rest) = rest.strip_prefix(' ') else {
        return false;
    };
    let parts: Vec<&str> = rest.split(' ').collect();
    (1..=3).contains(&parts.len())
        && parts.iter().all(|p| {
            *p == "\""
                || ((1..=40).contains(&p.len())
                    && p.bytes().all(|c| c != b'"' && c != b'\\' && c >= 0x20))
        })
}

/// One of a flag's words: `gz`, `tcp`, `udp`, a port or a range of them.
fn flag_word(w: &str) -> bool {
    if matches!(w, "gz" | "tcp" | "udp") {
        return true;
    }
    let digits = |s: &str| s.len() <= 5 && names::digits(s);
    match w.split_once('-') {
        Some((a, b)) => digits(a) && digits(b),
        None => digits(w),
    }
}

/// A feed's `flag`: such words, one space between.
fn flag_ok(f: &str) -> bool {
    !f.is_empty() && f.split(' ').all(flag_word)
}

/// `check_feed(name, f)`: `None` when fine, else the field that isn't.
pub fn check_feed(name: Option<&Value>, f: Option<&Value>) -> Option<&'static str> {
    let Some(name) = name.and_then(Value::as_str) else {
        return Some("name");
    };
    if !name_ok(name) || name == "allowlist" || name == "blocklist" {
        return Some("name");
    }
    let Some(obj) = f.and_then(Value::as_object) else {
        return Some("feed");
    };
    for (k, v) in obj {
        if !FEED_KEYS.contains(&k.as_str()) || !v.is_string() {
            return Some("field");
        }
    }
    let text = |k: &str| obj.get(k).and_then(Value::as_str);
    let descr = text("descr");
    if !descr.is_some_and(|d| {
        (3..=40).contains(&d.len()) && !d.bytes().any(|c| c < 0x20 || c == b'"' || c == b'\\')
    }) {
        return Some("descr");
    }
    if !truthy(obj.get("url_4")) && !truthy(obj.get("url_6")) {
        return Some("url");
    }
    for k in ["url_4", "url_6"] {
        if let Some(u) = text(k).filter(|u| !u.is_empty())
            && (u.len() > 400 || !url_ok(u))
        {
            return Some(if k == "url_4" { "url_4" } else { "url_6" });
        }
    }
    if !text("rule").is_some_and(rule_ok) {
        return Some("rule");
    }
    if let Some(c) = text("chain").filter(|c| !c.is_empty())
        && !matches!(c, "in" | "out" | "inout")
    {
        return Some("chain");
    }
    if let Some(fl) = text("flag").filter(|fl| !fl.is_empty())
        && !flag_ok(fl)
    {
        return Some("flag");
    }
    None
}

/// `clean_feed(f)`: the fields in the file's order, empty ones left out.
pub fn clean_feed(f: Option<&Value>) -> Value {
    let mut out = Map::new();
    for k in FEED_KEYS {
        // `f[k] != null && f[k] != ''`: ucode's truthiness, as `''` equals
        // a 0 and a `false`
        if let Some(v) = get(f, k).filter(|v| truthy(*v)) {
            drop(out.insert(k.to_owned(), v.clone()));
        }
    }
    Value::Object(out)
}

/// The page's own feeds file read: the object when it has a `feeds`
/// object, else `{ feeds: {}, hash: null }`.
pub fn own_feeds(parsed: Option<Value>) -> Map<String, Value> {
    match parsed {
        Some(Value::Object(o)) if o.get("feeds").is_some_and(Value::is_object) => o,
        _ => {
            let mut o = Map::new();
            drop(o.insert("feeds".into(), json!({})));
            drop(o.insert("hash".into(), Value::Null));
            o
        }
    }
}

/// `own.feeds`.
pub fn own_list(own: &Map<String, Value>) -> Map<String, Value> {
    own.get("feeds")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

/// What banIP's custom feed file should hold: nothing while the page has
/// no feeds of its own, else banIP's catalogue with the page's feeds put in
/// (a feed of the same name replacing banIP's), as `%.J`.
pub fn custom_text(builtin: &Map<String, Value>, own: &Map<String, Value>) -> String {
    let feeds = own_list(own);
    if feeds.is_empty() {
        return String::new();
    }
    let mut all = builtin.clone();
    for (k, v) in &feeds {
        drop(all.insert(k.clone(), clean_feed(Some(v))));
    }
    let mut text = ucjson::to_string_pretty(&Value::Object(all));
    text.push('\n');
    text
}

/// `builtin`: banIP's own catalogue in use; `ours`: the custom file is the
/// one the page wrote; `edited`: someone else changed it.
pub fn custom_state(own: &Map<String, Value>, text: &str) -> &'static str {
    if trim(text).is_empty() {
        return if own_list(own).is_empty() {
            "builtin"
        } else {
            "edited"
        };
    }
    match own.get("hash") {
        Some(Value::String(h)) if *h == hash(text) => "ours",
        _ => "edited",
    }
}

/// The feeds banIP uses: its custom file's (`text`) when that loads, else
/// its own.
pub fn in_use(builtin: &Map<String, Value>, text: &str) -> Map<String, Value> {
    match ucjson::parse(text) {
        Ok(Value::Object(o)) if !o.is_empty() => o,
        _ => builtin.clone(),
    }
}

/// The catalogue banIP uses: `{ feeds, state, custom_loads }` as `config`
/// gives it.
pub fn catalogue(builtin: &Map<String, Value>, own: &Map<String, Value>, text: &str) -> Value {
    let mine = own_list(own);
    let mut feeds = Vec::new();
    for (name, f) in &in_use(builtin, text) {
        if !f.is_object() {
            continue;
        }
        let field = |k: &str| get(Some(f), k).cloned().unwrap_or(Value::Null);
        let theirs = builtin.get(name).filter(|v| !v.is_null());
        let changed = theirs.is_some_and(|b| {
            ucjson::to_string(&clean_feed(Some(b))) != ucjson::to_string(&clean_feed(Some(f)))
        });
        let chain = match get(Some(f), "chain") {
            None | Some(Value::Null) => json!("in"),
            Some(c) => c.clone(),
        };
        feeds.push(json!({
            "name": name,
            "url_4": field("url_4"),
            "url_6": field("url_6"),
            "rule": field("rule"),
            "chain": chain,
            "flag": field("flag"),
            "descr": field("descr"),
            "builtin": theirs.is_some(),
            "own": mine.get(name).is_some_and(|v| !v.is_null()),
            "changed": changed,
        }));
    }
    json!({
        "feeds": feeds,
        "state": custom_state(own, text),
        "custom_loads": trim(text).is_empty() || ucjson::parse(text).is_ok_and(|v| !v.is_null()),
    })
}

/// An array index as ucode reads one: negative from the end.
fn at<'a>(items: &[&'a str], i: i64) -> Option<&'a str> {
    let len = i64::try_from(items.len()).ok()?;
    let i = if i < 0 { len.checked_add(i)? } else { i };
    items.get(usize::try_from(i).ok()?).copied()
}

/// `+text` as an array index (a fraction cut off; NaN: none).
fn index_of(text: Option<&str>, default: i64) -> Option<i64> {
    text.map_or(Some(default), |t| milkflint_core::uc::to_number(t).as_i64())
}

/// `content:"a.b.c.d"`: the first such IPv4 address in a Suricata line.
fn suricata_address(line: &str) -> Option<&str> {
    let l = c_str(line);
    let mut from = 0;
    while let Some(at) = l.get(from..).and_then(|r| r.find("content:\"")) {
        let start = from.saturating_add(at).saturating_add(9);
        let rest = l.get(start..).unwrap_or_default();
        let mut pos = 0;
        let mut ok = true;
        for part in 0..4 {
            let digits = rest
                .get(pos..)
                .unwrap_or_default()
                .bytes()
                .take_while(u8::is_ascii_digit)
                .count();
            if !(1..=3).contains(&digits) {
                ok = false;
                break;
            }
            pos = pos.saturating_add(digits);
            let want = if part < 3 { b'.' } else { b'"' };
            if rest.as_bytes().get(pos) != Some(&want) {
                ok = false;
                break;
            }
            pos = pos.saturating_add(1);
        }
        if ok {
            return rest.get(..pos.saturating_sub(1));
        }
        from = from.saturating_add(at).saturating_add(1);
    }
    None
}

/// What a feed's rule finds in a download (`feed_test`): `{ v4, v6, sample }`.
pub fn count_rule(text: &str, rule: &str) -> Value {
    let parts: Vec<&str> = rule.split(' ').collect();
    let a = parts.get(1).copied().unwrap_or("1");
    let two = a.len() == 2 && names::digits(a);
    let one = a.len() == 1 && names::digits(a);
    let digit = |i: usize| {
        a.get(i..=i)
            .and_then(|d| d.parse::<i64>().ok())
            .unwrap_or(0)
    };
    let (col, col2, sep, prefix) = if two {
        (Some(digit(0)), digit(1), parts.get(2).copied(), None)
    } else if one {
        (Some(digit(0)), 0, parts.get(2).copied(), None)
    } else {
        (
            index_of(parts.get(2).copied(), 1),
            0,
            parts.get(3).copied(),
            Some(a),
        )
    };
    let suricata = parts.first() == Some(&"suricata");
    let (mut v4, mut v6) = (0_u64, 0_u64);
    let mut sample: Vec<String> = Vec::new();
    for l in text.split('\n') {
        let ip: String = if suricata {
            match suricata_address(l) {
                Some(addr) => addr.to_owned(),
                None => continue,
            }
        } else {
            if prefix.is_some_and(|p| !l.starts_with(p)) {
                continue;
            }
            let fields: Vec<&str> = sep
                .filter(|s| !s.is_empty())
                .map_or_else(|| split_blank(trim(l)), |s| l.split(s).collect());
            let first = col
                .and_then(|c| at(&fields, c.saturating_sub(1)))
                .unwrap_or_default();
            let mut ip = trim(first).to_owned();
            if col2 != 0
                && let Some(second) = at(&fields, col2.saturating_sub(1))
            {
                ip = format!("{ip}/{}", trim(second));
            }
            ip
        };
        if ip.is_empty() || ip.starts_with('#') {
            continue;
        }
        let e = parse_entry(&ip.to_ascii_lowercase());
        match e.kind {
            Kind::V4 => v4 = v4.saturating_add(1),
            Kind::V6 => v6 = v6.saturating_add(1),
            _ => continue,
        }
        if sample.len() < 5 {
            sample.push(e.value.unwrap_or_default());
        }
    }
    json!({ "v4": v4, "v6": v6, "sample": sample })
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

    fn feed(v: &Value) -> Option<&'static str> {
        check_feed(Some(&json!("mylist")), Some(v))
    }

    #[test]
    fn feeds_as_the_editor_checks_them() {
        let good = json!({ "url_4": "https://example.com/list.txt", "rule": "feed 1", "descr": "my list", "chain": "in" });
        assert_eq!(feed(&good), None);
        assert_eq!(check_feed(Some(&json!("ab")), Some(&good)), Some("name"));
        assert_eq!(
            check_feed(Some(&json!("allowlist")), Some(&good)),
            Some("name")
        );
        assert_eq!(check_feed(Some(&json!(5)), Some(&good)), Some("name"));
        assert_eq!(
            check_feed(Some(&json!("Mylist")), Some(&good)),
            Some("name")
        );
        assert_eq!(
            check_feed(Some(&json!("mylist")), Some(&json!([]))),
            Some("feed")
        );
        assert_eq!(
            feed(&json!({ "url_4": "https://a.b", "rule": "feed 1", "descr": "abc", "x": "1" })),
            Some("field")
        );
        assert_eq!(
            feed(&json!({ "url_4": 5, "rule": "feed 1", "descr": "abc" })),
            Some("field")
        );
        assert_eq!(
            feed(&json!({ "url_4": "https://a.b", "rule": "feed 1", "descr": "ab" })),
            Some("descr")
        );
        assert_eq!(
            feed(&json!({ "url_4": "https://a.b", "rule": "feed 1", "descr": "a\"bc" })),
            Some("descr")
        );
        assert_eq!(
            feed(&json!({ "rule": "feed 1", "descr": "abc" })),
            Some("url")
        );
        assert_eq!(
            feed(&json!({ "url_4": "", "url_6": "", "rule": "feed 1", "descr": "abc" })),
            Some("url")
        );
        assert_eq!(
            feed(&json!({ "url_4": "http://x.y/$(reboot)", "rule": "feed 1", "descr": "abc" })),
            Some("url_4")
        );
        assert_eq!(
            feed(
                &json!({ "url_4": "https://a.b", "url_6": "ftp://a.b", "rule": "feed 1", "descr": "abc" })
            ),
            Some("url_6")
        );
        assert_eq!(
            feed(&json!({ "url_4": "https://a.b/c]d[e{f}", "rule": "feed 1", "descr": "abc" })),
            None
        );
        assert_eq!(
            feed(
                &json!({ "url_4": format!("https://{}", "a".repeat(400)), "rule": "feed 1", "descr": "abc" })
            ),
            Some("url_4")
        );
    }

    #[test]
    fn feed_rules_and_flags() {
        for bad in [
            "feed",
            "feed  1",
            "feeds 1",
            "feed 1 2 3 4",
            "feed a\\b",
            "feed 1\t2",
            "suricata x\"y",
        ] {
            assert_eq!(
                feed(&json!({ "url_4": "https://a.b", "rule": bad, "descr": "abc" })),
                Some("rule"),
                "{bad}"
            );
        }
        for ok in [
            "feed 1",
            "feed 13 ,",
            "feed 1 \"",
            "suricata 1",
            "feed ip 2 ;",
        ] {
            assert_eq!(
                feed(&json!({ "url_4": "https://a.b", "rule": ok, "descr": "abc" })),
                None,
                "{ok}"
            );
        }
        assert_eq!(
            feed(
                &json!({ "url_4": "https://a.b", "rule": "feed 1", "descr": "abc", "chain": "fwd" })
            ),
            Some("chain")
        );
        assert_eq!(
            feed(
                &json!({ "url_4": "https://a.b", "rule": "feed 1", "descr": "abc", "flag": "gz tcp 80-443" })
            ),
            None
        );
        assert_eq!(
            feed(
                &json!({ "url_4": "https://a.b", "rule": "feed 1", "descr": "abc", "flag": "gz  tcp" })
            ),
            Some("flag")
        );
        assert_eq!(
            feed(
                &json!({ "url_4": "https://a.b", "rule": "feed 1", "descr": "abc", "flag": "123456" })
            ),
            Some("flag")
        );
    }

    #[test]
    fn the_custom_file() {
        let builtin: Map<String, Value> = serde_json::from_value(json!({
            "debl": { "url_4": "https://d/4", "rule": "feed 1", "descr": "x" }
        }))
        .unwrap();
        let mut own = own_feeds(None);
        assert_eq!(custom_text(&builtin, &own), "");
        assert_eq!(custom_state(&own, ""), "builtin");
        drop(own.insert("feeds".into(), json!({ "mine": { "descr": "mine", "rule": "feed 1", "url_4": "https://m", "flag": "" } })));
        let text = custom_text(&builtin, &own);
        assert_eq!(
            text,
            "{\n\t\"debl\": {\n\t\t\"url_4\": \"https://d/4\",\n\t\t\"rule\": \"feed 1\",\n\t\t\"descr\": \"x\"\n\t},\n\t\"mine\": {\n\t\t\"url_4\": \"https://m\",\n\t\t\"rule\": \"feed 1\",\n\t\t\"descr\": \"mine\"\n\t}\n}\n"
        );
        assert_eq!(custom_state(&own, &text), "edited");
        drop(own.insert("hash".into(), json!(hash(&text))));
        assert_eq!(custom_state(&own, &text), "ours");
        assert_eq!(custom_state(&own, "  \n"), "edited");
        let cat = catalogue(&builtin, &own, &text);
        assert_eq!(cat["state"], "ours");
        assert_eq!(cat["feeds"][1]["own"], true);
        assert_eq!(cat["feeds"][1]["builtin"], false);
        assert_eq!(cat["feeds"][0]["chain"], "in");
        let broken = catalogue(&builtin, &own, "{ broken");
        assert_eq!(broken["custom_loads"], false);
        assert_eq!(broken["feeds"][0]["name"], "debl");
        assert_eq!(hash(""), "811c9dc5");
        assert_eq!(hash("a"), "e40c292c");
    }

    #[test]
    fn rules_on_a_download() {
        let text = "# list\n1.2.3.4\n5.6.7.8 # x\n2001:db8::1\n\nbad\n10.0.0.0/8\n";
        assert_eq!(
            count_rule(text, "feed 1"),
            json!({ "v4": 3, "v6": 1, "sample": ["1.2.3.4", "5.6.7.8", "2001:db8::1", "10.0.0.0/8"] })
        );
        assert_eq!(
            count_rule("1.2.3.0,24\n", "feed 12 ,"),
            json!({ "v4": 1, "v6": 0, "sample": ["1.2.3.0/24"] })
        );
        assert_eq!(
            count_rule("ip;9.9.9.9\nx;8.8.8.8\n", "feed ip 2 ;"),
            json!({ "v4": 1, "v6": 0, "sample": ["9.9.9.9"] })
        );
        assert_eq!(
            count_rule(
                "alert ip [1.2.3.4] any (content:\"x\"; content:\"5.6.7.8\";)\n",
                "suricata 1"
            ),
            json!({ "v4": 1, "v6": 0, "sample": ["5.6.7.8"] })
        );
        assert_eq!(
            count_rule("a b c\n", "feed 0"),
            json!({ "v4": 0, "v6": 0, "sample": [] })
        );
        assert_eq!(
            count_rule("x 1.1.1.1\n", "feed 0"),
            json!({ "v4": 1, "v6": 0, "sample": ["1.1.1.1"] }),
            "0: the last field"
        );
        assert_eq!(
            count_rule("", "feed x y"),
            json!({ "v4": 0, "v6": 0, "sample": [] })
        );
    }

    #[test]
    fn a_custom_file_of_other_things() {
        let builtin = Map::new();
        let cat = catalogue(
            &builtin,
            &own_feeds(None),
            r#"{ "x": 5, "y": { "chain": "out" } }"#,
        );
        assert_eq!(cat["feeds"].as_array().map(Vec::len), Some(1));
        assert_eq!(
            (&cat["feeds"][0]["name"], &cat["feeds"][0]["chain"]),
            (&json!("y"), &json!("out"))
        );
        for (line, found) in [
            (
                r#"content:"1.2.3"; content:"1.2.3.4x"; content:"1.2.3.4""#,
                Some("1.2.3.4"),
            ),
            (r#"content:"1.2.3.4567""#, None),
        ] {
            assert_eq!(suricata_address(line), found, "{line}");
        }
        let six = (1..=6)
            .map(|n| format!("1.1.1.{n}\n"))
            .collect::<Vec<_>>()
            .concat();
        let counted = count_rule(&six, "feed 1");
        assert_eq!(counted["v4"], 6);
        assert_eq!(counted["sample"].as_array().map(Vec::len), Some(5));
    }

    proptest! {
        #[test]
        fn never_panics(name in "\\PC{0,20}", rule in "\\PC{0,50}", text in "\\PC{0,200}") {
            let f = json!({ "url_4": "https://a.b", "rule": rule, "descr": "abc" });
            let _ = check_feed(Some(&json!(name)), Some(&f));
            let _ = count_rule(&text, &rule);
            let _ = suricata_address(&text);
        }
    }
}
