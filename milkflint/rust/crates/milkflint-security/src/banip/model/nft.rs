//! banIP's nftables table as nft lists it: its sets, its rules' counters,
//! and the elements of its sets as `<element>\t<packets>\t<expires>` lines
//! (the plugin's `DUMP_AWK`, done here as it read nft's text).

use serde_json::{Map, Value, json};

use super::uc::{get, num, plus, template, truthy};

/// `nft -tj list sets table inet banIP`: `[ (name, type) ]` of banIP's own
/// table (names a set may have).
pub fn sets(json_text: &str) -> Vec<(String, Value)> {
    let parsed = super::super::model::json_or_null(json_text);
    let mut out = Vec::new();
    for s in listed(&parsed, "set") {
        if get(Some(s), "table").and_then(Value::as_str) != Some("banIP") {
            continue;
        }
        let Some(name) = get(Some(s), "name").and_then(Value::as_str) else {
            continue;
        };
        if !set_name_ok(name) {
            continue;
        }
        let ty = match get(Some(s), "type") {
            Some(Value::Array(parts)) => json!(
                parts
                    .iter()
                    .map(|p| template(Some(p)))
                    .collect::<Vec<_>>()
                    .join(" . ")
            ),
            other => other.cloned().unwrap_or(Value::Null),
        };
        out.push((name.to_owned(), ty));
    }
    out
}

/// `^[A-Za-z0-9_.]{1,64}$`.
pub fn set_name_ok(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'.')
}

/// The `what`s (`set`, `rule`, `counter`) of a listing.
fn listed<'a>(j: &'a Value, what: &'static str) -> impl Iterator<Item = &'a Value> {
    get(Some(j), "nftables")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(move |x| get(Some(x), what))
        .filter(|v| truthy(*v))
}

/// A rule's facts: the set it matches (and whether as `!=`), its ports,
/// its counter, its verdict.
#[derive(Debug, Default)]
struct RuleFacts {
    set: Option<String>,
    invert: bool,
    ports: Option<String>,
    packets: Option<Value>,
    verdict: Option<&'static str>,
}

fn rule_facts(r: &Value, accept_counts: bool) -> RuleFacts {
    let mut f = RuleFacts::default();
    let exprs = get(Some(r), "expr").and_then(Value::as_array);
    for e in exprs.into_iter().flatten() {
        let m = get(Some(e), "match");
        if let Some(Value::String(right)) = get(m, "right")
            && let Some(name) = right.strip_prefix('@')
        {
            f.set = Some(name.to_owned());
            f.invert = get(m, "op").and_then(Value::as_str) == Some("!=");
        }
        let left = get(m, "left");
        let dport = get(get(left, "payload"), "field").and_then(Value::as_str) == Some("dport")
            || get(get(left, "th"), "field").and_then(Value::as_str) == Some("dport");
        if dport {
            let right = get(m, "right");
            let texts = |a: &Vec<Value>| a.iter().map(|v| template(Some(v))).collect::<Vec<_>>();
            let port = |p: &Value| {
                let range = get(Some(p), "range").and_then(Value::as_array);
                range.map_or_else(|| template(Some(p)), |ends| texts(ends).join("-"))
            };
            let ports = get(right, "set").and_then(Value::as_array);
            f.ports = Some(ports.map_or_else(
                || template(right),
                |ports| ports.iter().map(port).collect::<Vec<_>>().join(" "),
            ));
        }
        if let Some(c) = get(Some(e), "counter").filter(|c| truthy(*c)) {
            f.packets = get(Some(c), "packets").filter(|p| !p.is_null()).cloned();
        }
        let has = |k: &str| e.as_object().is_some_and(|o| o.contains_key(k));
        if accept_counts && has("accept") {
            f.verdict = Some("accept");
        }
        if has("drop") {
            f.verdict = Some("drop");
        }
        let goto_reject =
            get(get(Some(e), "goto"), "target").and_then(Value::as_str) == Some("_reject");
        if goto_reject || has("reject") {
            f.verdict = Some("reject");
        }
    }
    f
}

/// `set_rules()`: banIP's rules by the set they match, from its two
/// chains' listings (`nft -t -j list chain inet banIP _inbound|_outbound`).
pub fn set_rules(inbound: &str, outbound: &str) -> Map<String, Value> {
    let mut out = Map::new();
    for (dir, text) in [("in", inbound), ("out", outbound)] {
        let parsed = super::super::model::json_or_null(text);
        for rule in listed(&parsed, "rule") {
            let facts = rule_facts(rule, true);
            let (Some(set), Some(verdict)) = (facts.set.filter(|s| !s.is_empty()), facts.verdict)
            else {
                continue;
            };
            // in one chain or both, in one rule or more
            let mut entry = out
                .get(&set)
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_else(|| {
                    [("in", json!(false)), ("out", json!(false))]
                        .into_iter()
                        .chain(
                            ["in_packets", "out_packets", "ports", "verdict"]
                                .map(|k| (k, Value::Null)),
                        )
                        .map(|(k, v)| (k.to_owned(), v))
                        .collect()
                });
            drop(entry.insert(dir.to_owned(), json!(true)));
            let key = format!("{dir}_packets");
            let packets = facts.packets.map_or(Value::Null, |new| {
                num(super::status::add(plus(entry.get(&key)), plus(Some(&new))))
            });
            drop(entry.insert(key, packets));
            let verdict = if facts.invert { "allow-only" } else { verdict };
            drop(entry.insert("verdict".into(), json!(verdict)));
            if let Some(ports) = facts.ports.filter(|p| !p.is_empty()) {
                drop(entry.insert("ports".into(), json!(ports)));
            }
            drop(out.insert(set, Value::Object(entry)));
        }
    }
    out
}

/// The flood counters (`cnt_*`) of `nft -j list counters table inet
/// banIP`: `{ name: packets }`, or `None` when that isn't JSON.
pub fn flood(text: &str) -> Option<Map<String, Value>> {
    let j = if text.is_empty() {
        Value::Null
    } else {
        milkflint_core::ucjson::parse(text).ok()?
    };
    let counters = listed(&j, "counter").filter_map(|c| {
        let name = get(Some(c), "name")?.as_str()?.strip_prefix("cnt_")?;
        Some((name.to_owned(), super::uc::field(Some(c), "packets")))
    });
    Some(counters.collect())
}

/// The monitor's `read_counters()`: the packets each dropping or rejecting
/// rule has counted (`<chain>/<set>/<handle>`), and the flood counters'
/// sum.
pub fn read_counters(inbound: &str, outbound: &str, counters: &str) -> (Map<String, Value>, i64) {
    let mut rules = Map::new();
    for (chain, text) in [("_inbound", inbound), ("_outbound", outbound)] {
        for r in listed(&super::super::model::json_or_null(text), "rule") {
            let f = rule_facts(r, false);
            if let (Some(packets), Some(_)) = (f.packets, f.verdict) {
                let set = f.set.unwrap_or_default();
                let handle = template(get(Some(r), "handle"));
                drop(rules.insert(format!("{chain}/{set}/{handle}"), packets));
            }
        }
    }
    let floods = flood(counters).unwrap_or_default();
    let total = floods
        .values()
        .filter_map(|packets| plus(Some(packets)).as_i64())
        .fold(0, i64::saturating_add);
    (rules, total)
}

/// The plugin's `DUMP_AWK`, a line at a time: nft's listing of a table (or
/// of one set, its header indented one step less) to `<element>\t<packets>
/// \t<expires>` lines, per set.
#[derive(Debug, Default)]
pub struct Dump {
    name: String,
    on: bool,
}

/// What a line of the listing gave.
#[derive(Debug, PartialEq, Eq)]
pub enum DumpLine {
    /// Nothing to write.
    None,
    /// Lines for the set: `(set, lines, the set's list ended)`.
    Elements(String, Vec<String>, bool),
}

/// awk's default field splitting: runs of spaces, tabs and newlines.
fn awk_fields(s: &str) -> impl Iterator<Item = &str> {
    s.split([' ', '\t', '\n']).filter(|w| !w.is_empty())
}

impl Dump {
    /// A dump at its start.
    pub fn new() -> Self {
        Self::default()
    }

    /// One line of nft's listing (without its newline).
    pub fn line(&mut self, line: &str) -> DumpLine {
        // /^\tset [A-Za-z0-9_.]+ \{$/ { name = $2; on = 0; next }
        if let Some(name) = line
            .strip_prefix("\tset ")
            .and_then(|r| r.strip_suffix(" {"))
            .filter(|n| {
                !n.is_empty()
                    && n.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'.')
            })
        {
            name.clone_into(&mut self.name);
            self.on = false;
            return DumpLine::None;
        }
        // name != "" && /elements = \{/ { on = 1; sub(/.*elements = \{/, "") }
        let text = if !self.name.is_empty()
            && let Some(at) = line.rfind("elements = {")
        {
            self.on = true;
            line.get(at.saturating_add(12)..).unwrap_or_default()
        } else {
            line
        };
        if !self.on {
            return DumpLine::None;
        }
        let end = text.contains('}');
        let cleaned: String = text
            .chars()
            .map(|c| {
                if matches!(c, '{' | '}' | '\t') {
                    ' '
                } else {
                    c
                }
            })
            .collect();
        let mut out = Vec::new();
        for part in cleaned.split(',') {
            let words: Vec<&str> = awk_fields(part).collect();
            let Some(first) = words.first() else {
                continue;
            };
            let mut val = (*first).to_owned();
            let mut idx = 1;
            while let Some(word) = words
                .get(idx)
                .filter(|x| !matches!(**x, "counter" | "timeout" | "expires"))
            {
                val.push(' ');
                val.push_str(word);
                idx = idx.saturating_add(1);
            }
            let (mut pkts, mut exp) = ("", "");
            while idx.saturating_add(1) < words.len() {
                if words.get(idx) == Some(&"packets") {
                    pkts = words
                        .get(idx.saturating_add(1))
                        .copied()
                        .unwrap_or_default();
                }
                if words.get(idx) == Some(&"expires") {
                    exp = words
                        .get(idx.saturating_add(1))
                        .copied()
                        .unwrap_or_default();
                }
                idx = idx.saturating_add(1);
            }
            out.push(format!("{val}\t{pkts}\t{exp}"));
        }
        let name = self.name.clone();
        if end {
            self.on = false;
            self.name.clear();
        }
        if out.is_empty() && !end {
            return DumpLine::None;
        }
        DumpLine::Elements(name, out, end)
    }
}

/// awk's reading of a number from text: its longest decimal start.
pub fn awk_num(s: &str) -> f64 {
    let t = s.trim_start_matches([' ', '\t', '\n']);
    let b = t.as_bytes();
    let mut end = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    let digits_from = end;
    while b.get(end).is_some_and(u8::is_ascii_digit) {
        end = end.saturating_add(1);
    }
    if b.get(end) == Some(&b'.') {
        end = end.saturating_add(1);
        while b.get(end).is_some_and(u8::is_ascii_digit) {
            end = end.saturating_add(1);
        }
    }
    if end == digits_from {
        return 0.0;
    }
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let mut x = end.saturating_add(1);
        if matches!(b.get(x), Some(b'+' | b'-')) {
            x = x.saturating_add(1);
        }
        if b.get(x).is_some_and(u8::is_ascii_digit) {
            while b.get(x).is_some_and(u8::is_ascii_digit) {
                x = x.saturating_add(1);
            }
            end = x;
        }
    }
    t.get(..end)
        .and_then(|n| n.parse::<f64>().ok())
        .unwrap_or(0.0)
}

/// The IPv4 range an element of a copy covers, as the plugin's gawk
/// program worked it out: `a-b`, `a/len`, or `a`.
pub fn v4_span(v: &str) -> (f64, f64) {
    let ip = |s: &str| {
        let mut parts = s.split('.');
        let mut n = 0.0_f64;
        for _ in 0..4 {
            n = n.mul_add(256.0, awk_num(parts.next().unwrap_or_default()));
        }
        n
    };
    if let Some((a, b)) = v.split_once('-') {
        let b = b.split('-').next().unwrap_or_default();
        return (ip(a), ip(b));
    }
    if let Some((a, len)) = v.split_once('/') {
        let len = len.split('/').next().unwrap_or_default();
        let size = (32.0 - awk_num(len)).exp2();
        let lo = ip(a);
        let lo = lo - lo % size;
        return (lo, lo + size - 1.0);
    }
    let a = ip(v);
    (a, a)
}

/// One line of a survey's file, as the plugin's awk paged them.
#[derive(Debug)]
pub struct Survey<'a> {
    /// The filter (trimmed): a substring of the element.
    pub q: &'a str,
    /// Only elements with hits.
    pub hits: bool,
    /// Rows to skip.
    pub offset: u64,
    /// Rows to give.
    pub limit: u64,
    /// Lines read.
    pub total: u64,
    /// Lines that matched.
    pub matched: u64,
}

impl Survey<'_> {
    /// Whether `line` is one to give.
    pub fn line(&mut self, line: &str) -> bool {
        self.total = self.total.saturating_add(1);
        let mut f = line.split('\t');
        let first = f.next().unwrap_or_default();
        let second = f.next().unwrap_or_default();
        if !(self.q.is_empty() || first.contains(self.q)) || (self.hits && awk_num(second) <= 0.0) {
            return false;
        }
        self.matched = self.matched.saturating_add(1);
        self.matched > self.offset && self.matched <= self.offset.saturating_add(self.limit)
    }
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::indexing_slicing,
    clippy::float_cmp,
    reason = "tests"
)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn validates_the_entire_set_name() {
        assert!(set_name_ok("blocklist.v4"));
        assert!(!set_name_ok("blocklist.v4\0extra"));
        assert!(!set_name_ok("bad name"));
    }

    const TABLE: &str = "table inet banIP {\n\
        \tset allowlist.v4 {\n\t\ttype ipv4_addr\n\t\tflags interval\n\t\telements = { 192.168.1.0/24 }\n\t}\n\
        \tset debl.v4 {\n\t\ttype ipv4_addr\n\t\tflags interval\n\t\tcounter\n\
        \t\telements = { 1.2.3.4 counter packets 5 bytes 300, 5.6.7.0/24 counter packets 0 bytes 0,\n\
        \t\t\t     9.9.9.9-9.9.9.20 counter packets 1 bytes 60 }\n\t}\n\
        \tset blocklist.v4 {\n\t\ttype ipv4_addr\n\t\tflags interval,timeout\n\
        \t\telements = { 7.7.7.7 timeout 2h expires 1h59m10s }\n\t}\n\
        \tset allowlist.v4MAC {\n\t\ttype ether_addr . ipv4_addr\n\
        \t\telements = { aa:bb:cc:dd:ee:ff . 0.0.0.0/0 }\n\t}\n\
        \tset empty.v4 {\n\t\ttype ipv4_addr\n\t}\n}\n";

    fn dump_all(text: &str) -> Vec<(String, Vec<String>)> {
        let mut d = Dump::new();
        let mut out: Vec<(String, Vec<String>)> = Vec::new();
        for l in text.split('\n') {
            if let DumpLine::Elements(name, lines, _) = d.line(l) {
                match out.iter_mut().find(|(n, _)| *n == name) {
                    Some(slot) => slot.1.extend(lines),
                    None => out.push((name, lines)),
                }
            }
        }
        out
    }

    #[test]
    fn a_table_listed() {
        let got = dump_all(TABLE);
        assert_eq!(
            got,
            vec![
                (
                    "allowlist.v4".to_owned(),
                    vec!["192.168.1.0/24\t\t".to_owned()]
                ),
                (
                    "debl.v4".to_owned(),
                    vec![
                        "1.2.3.4\t5\t".to_owned(),
                        "5.6.7.0/24\t0\t".to_owned(),
                        "9.9.9.9-9.9.9.20\t1\t".to_owned()
                    ]
                ),
                (
                    "blocklist.v4".to_owned(),
                    vec!["7.7.7.7\t\t1h59m10s".to_owned()]
                ),
                (
                    "allowlist.v4MAC".to_owned(),
                    vec!["aa:bb:cc:dd:ee:ff . 0.0.0.0/0\t\t".to_owned()]
                ),
            ]
        );
        // a set listed alone has its header one step further in
        let alone =
            "table inet banIP {\n\t\tset debl.v4 {\n\t\t\telements = { 1.2.3.4 }\n\t\t}\n}\n"
                .replace("\t\tset ", "\tset ");
        assert_eq!(
            dump_all(&alone),
            vec![("debl.v4".to_owned(), vec!["1.2.3.4\t\t".to_owned()])]
        );
    }

    #[test]
    fn rules_and_counters() {
        let inbound = r#"{"nftables": [{"metainfo": {}}, {"rule": {"handle": 7, "expr": [
            {"match": {"op": "==", "left": {"meta": {"key": "nfproto"}}, "right": "ipv4"}},
            {"match": {"op": "==", "left": {"payload": {"protocol": "ip", "field": "saddr"}}, "right": "@debl.v4"}},
            {"counter": {"packets": 3, "bytes": 180}}, {"drop": null}]}},
          {"rule": {"handle": 8, "expr": [
            {"match": {"op": "!=", "left": {"payload": {"field": "saddr"}}, "right": "@allowlist.v4"}},
            {"match": {"op": "==", "left": {"th": {"field": "dport"}}, "right": {"set": [22, {"range": [1000, 2000]}]}}},
            {"counter": {"packets": 1, "bytes": 1}}, {"goto": {"target": "_reject"}}]}}]}"#;
        let outbound = r#"{"nftables": [{"rule": {"handle": 9, "expr": [{"match": {"right": "@debl.v4"}}, {"counter": {"packets": 2}}, {"jump": {"target": "x"}}, {"reject": null}]}}]}"#;
        let r = set_rules(inbound, outbound);
        assert_eq!(
            r["debl.v4"],
            json!({ "in": true, "out": true, "in_packets": 3, "out_packets": 2, "ports": null, "verdict": "reject" })
        );
        assert_eq!(r["allowlist.v4"]["verdict"], "allow-only");
        assert_eq!(r["allowlist.v4"]["ports"], "22 1000-2000");
        assert_eq!(set_rules("", "not json"), Map::new());
        let (rules, flood_sum) = read_counters(
            inbound,
            outbound,
            r#"{"nftables": [{"counter": {"name": "cnt_icmpflood", "packets": 4}}, {"counter": {"name": "x", "packets": 9}}]}"#,
        );
        assert_eq!(
            Value::Object(rules),
            json!({
                "_inbound/debl.v4/7": 3, "_inbound/allowlist.v4/8": 1, "_outbound/debl.v4/9": 2,
            })
        );
        assert_eq!(flood_sum, 4);
        assert_eq!(
            flood(r#"{"nftables": [{"counter": {"name": "cnt_synflood", "packets": 4}}]}"#),
            Some(serde_json::from_value(json!({ "synflood": 4 })).unwrap())
        );
        assert_eq!(flood(""), Some(Map::new()));
        assert_eq!(flood("x"), None);
        let s = sets(
            r#"{"nftables": [{"set": {"family": "inet", "name": "debl.v4", "table": "banIP", "type": "ipv4_addr"}}, {"set": {"name": "m", "table": "banIP", "type": ["ether_addr", "ipv4_addr"]}}, {"set": {"name": "x;y", "table": "banIP"}}, {"set": {"name": "z", "table": "fw4"}}]}"#,
        );
        assert_eq!(
            s,
            vec![
                ("debl.v4".to_owned(), json!("ipv4_addr")),
                ("m".to_owned(), json!("ether_addr . ipv4_addr"))
            ]
        );
    }

    #[test]
    fn spans_and_pages() {
        assert_eq!(v4_span("1.2.3.4"), (16_909_060.0, 16_909_060.0));
        assert_eq!(v4_span("1.2.3.0/24"), (16_909_056.0, 16_909_311.0));
        assert_eq!(v4_span("1.2.3.4-1.2.3.10"), (16_909_060.0, 16_909_066.0));
        assert_eq!(awk_num("12abc"), 12.0);
        assert_eq!(awk_num("x"), 0.0);
        assert_eq!(awk_num(" -1.5e2x"), -150.0);
        let mut s = Survey {
            q: "1.2",
            hits: false,
            offset: 1,
            limit: 1,
            total: 0,
            matched: 0,
        };
        let given: Vec<bool> = [
            "1.2.3.4\t0\t",
            "5.6.7.8\t1\t",
            "1.2.9.9\t3\t",
            "1.2.0.1\t\t",
        ]
        .iter()
        .map(|l| s.line(l))
        .collect();
        assert_eq!(given, [false, false, true, false]);
        assert_eq!((s.total, s.matched), (4, 3));
        let mut h = Survey {
            q: "",
            hits: true,
            offset: 0,
            limit: 10,
            total: 0,
            matched: 0,
        };
        assert!(!h.line("1.2.3.4\t0\t") && h.line("1.2.3.4\t2\t") && !h.line("x"));
    }

    /// A list with a rule for TCP and one for UDP, one that lets through,
    /// one without a counter, and rules of no list.
    #[test]
    fn rules_of_the_same_list() {
        let inbound = json!({ "nftables": [
            { "rule": { "handle": 1, "expr": [
                { "match": { "right": "@a.v4" } },
                { "match": { "left": { "payload": { "field": "dport" } }, "right": 22 } },
                { "counter": { "packets": 3 } }, { "drop": null },
            ] } },
            { "rule": { "handle": 2, "expr": [
                { "match": { "right": "@a.v4" } }, { "counter": { "packets": 4 } }, { "drop": null },
            ] } },
            { "rule": { "handle": 3, "expr": [
                { "match": { "right": "@b.v4" } }, { "accept": null },
            ] } },
            { "rule": { "handle": 4, "expr": [{ "counter": { "packets": 9 } }, { "drop": null }] } },
            { "rule": { "handle": 5, "expr": [{ "match": { "right": "@c.v4" } }] } },
            { "rule": { "handle": 6 } },
        ] })
        .to_string();
        let got = set_rules(&inbound, "");
        assert_eq!(
            Value::Object(got),
            json!({
                "a.v4": {
                    "in": true, "out": false, "in_packets": 7, "out_packets": null,
                    "ports": "22", "verdict": "drop",
                },
                "b.v4": {
                    "in": true, "out": false, "in_packets": null, "out_packets": null,
                    "ports": null, "verdict": "accept",
                },
            })
        );
        // what lets through isn't a drop; one that matches no list is
        let (rules, floods) = read_counters(&inbound, "", "broken");
        assert_eq!(
            Value::Object(rules),
            json!({ "_inbound/a.v4/1": 3, "_inbound/a.v4/2": 4, "_inbound//4": 9 })
        );
        assert_eq!(floods, 0);
    }

    #[test]
    fn listings_that_are_not_whole() {
        let counters = json!({ "nftables": [
            { "counter": { "name": null, "packets": 1 } }, { "counter": null }, 5,
            { "counter": { "name": "cnt_udpflood" } }, { "counter": { "packets": 1 } },
        ] });
        assert_eq!(
            flood(&counters.to_string()).map(Value::Object),
            Some(json!({ "udpflood": null }))
        );
        assert_eq!(read_counters("", "", &counters.to_string()).1, 0);
        assert_eq!(
            sets(r#"{ "nftables": [{ "set": { "table": "banIP" } }] }"#),
            []
        );
        assert_eq!(sets(r#"{ "nftables": 5 }"#), []);
        // elements before any set's name, and an exponent without digits
        let mut d = Dump::new();
        assert_eq!(d.line("\t\telements = { 1.2.3.4 }"), DumpLine::None);
        assert_eq!(
            (awk_num("1e"), awk_num("2.5e+3x"), awk_num("-")),
            (1.0, 2500.0, 0.0)
        );
    }

    proptest! {
        #[test]
        fn never_panics(lines in proptest::collection::vec("\\PC{0,60}", 0..10)) {
            let mut d = Dump::new();
            for l in &lines {
                let _ = d.line(l);
                let _ = v4_span(l);
                let _ = awk_num(l);
            }
            let text = lines.join("\n");
            let _ = sets(&text);
            let _ = set_rules(&text, &text);
            let _ = read_counters(&text, &text, &text);
            let _ = flood(&text);
        }
    }
}
