//! banIP's state as its own files give it (its runtime file, its report,
//! apk's database, `/proc`), and what a selection of lists costs in memory.

use milkflint_core::names;
use milkflint_core::uc::{self, Num};
use milkflint_sys::memory::{self, Reserve};
use serde_json::{Map, Value, json};

use super::uc::{field, get, idiv, num, plus};

/// `"31 641 (chains: 7, sets: 15, rules: 59)"` → `{ elements, chains, sets,
/// rules }` (`^([0-9 ]+)( \(chains: …, sets: …, rules: …\))?`).
pub fn counts(s: Option<&str>) -> Value {
    let s = super::uc::c_str(s.unwrap_or_default());
    let run = s
        .bytes()
        .take_while(|c| c.is_ascii_digit() || *c == b' ')
        .count();
    if run == 0 {
        return Value::Null;
    }
    let digits_then = |t: &str, lead: &str| -> Option<(String, usize)> {
        let rest = t.strip_prefix(lead)?;
        let n = rest.bytes().take_while(u8::is_ascii_digit).count();
        (n > 0).then(|| {
            (
                rest.get(..n).unwrap_or_default().to_owned(),
                lead.len().saturating_add(n),
            )
        })
    };
    // the group's leading space is the run's last character
    let group = (run >= 2 && s.as_bytes().get(run.saturating_sub(1)) == Some(&b' '))
        .then(|| {
            let mut at = run;
            let (chains, used_c) = digits_then(s.get(at..)?, "(chains: ")?;
            at = at.saturating_add(used_c);
            let (sets, used_s) = digits_then(s.get(at..)?, ", sets: ")?;
            at = at.saturating_add(used_s);
            let (rules, used_r) = digits_then(s.get(at..)?, ", rules: ")?;
            at = at.saturating_add(used_r);
            (s.as_bytes().get(at) == Some(&b')')).then_some((chains, sets, rules))
        })
        .flatten();
    let m1 = match &group {
        Some(_) => s.get(..run.saturating_sub(1)).unwrap_or_default(),
        None => s.get(..run).unwrap_or_default(),
    };
    let elements: String = m1.chars().filter(|c| *c != ' ').collect();
    let n = |t: Option<&str>| num(t.map_or(Num::Int(0), uc::to_number));
    json!({
        "elements": num(uc::to_number(&elements)),
        "chains": n(group.as_ref().map(|g| g.0.as_str())),
        "sets": n(group.as_ref().map(|g| g.1.as_str())),
        "rules": n(group.as_ref().map(|g| g.2.as_str())),
    })
}

/// `"key: value, key: value"` (banIP's runtime strings).
pub fn pairs(s: Option<&Value>) -> Map<String, Value> {
    let mut out = Map::new();
    let Some(Value::String(s)) = s else {
        return out;
    };
    for p in s.split(", ") {
        if let Some(i) = p.find(": ").filter(|i| *i > 0) {
            let k = p.get(..i).unwrap_or_default();
            let v = p.get(i.saturating_add(2)..).unwrap_or_default();
            drop(out.insert(k.to_owned(), Value::String(v.to_owned())));
        }
    }
    out
}

/// `"1m 5s"` → 65.
pub fn seconds(d: Option<&Value>) -> Value {
    let Some(d) = d.and_then(Value::as_str).map(super::uc::c_str) else {
        return Value::Null;
    };
    let parse = || -> Option<Value> {
        let (m, rest) = d.split_once("m ")?;
        let s = rest.strip_suffix('s')?;
        if !names::digits(m) || !names::digits(s) {
            return None;
        }
        let m = uc::to_number(m).as_i64()?;
        let s = uc::to_number(s).as_i64()?;
        Some(json!(m.saturating_mul(60).saturating_add(s)))
    };
    parse().unwrap_or(Value::Null)
}

/// `filter(a ?? [], (x) => x != '-')`.
fn listed(v: Option<&Value>) -> Value {
    match v {
        None | Some(Value::Null) => json!([]),
        Some(Value::Array(a)) => Value::Array(
            a.iter()
                .filter(|x| x.as_str() != Some("-"))
                .cloned()
                .collect(),
        ),
        // ucode's filter() of a non-array is null
        Some(_) => Value::Null,
    }
}

/// `runtime_info()`: banIP's runtime file as the page reads it.
pub fn runtime_info(rt: Option<&Value>) -> Value {
    let Some(rt) = rt.filter(|v| super::uc::truthy(*v)) else {
        return Value::Null;
    };
    let last = pairs(get(Some(rt), "last_run"));
    let nft = pairs(get(Some(rt), "nft_info"));
    let sys = pairs(get(Some(rt), "system_info"));
    let p = |m: &Map<String, Value>, k: &str| m.get(k).cloned().unwrap_or(Value::Null);
    let last_run = get(Some(rt), "last_run");
    let no_last = matches!(last_run, None | Some(Value::Null))
        || last_run.and_then(Value::as_str) == Some("-");
    json!({
        "status": field(Some(rt), "status"),
        "version": field(Some(rt), "backend_ver"),
        "counts": counts(get(Some(rt), "element_count").and_then(Value::as_str)),
        "sets": listed(get(Some(rt), "active_feeds")),
        "devices": listed(get(Some(rt), "wan_devices")),
        "interfaces": listed(get(Some(rt), "wan_interfaces")),
        "triggers": listed(get(Some(rt), "trigger_interfaces")),
        "vlan_allow": listed(get(Some(rt), "vlan_allow")),
        "vlan_block": listed(get(Some(rt), "vlan_block")),
        "uplink": listed(get(Some(rt), "active_uplink")),
        "nft": {
            "version": p(&nft, "ver"),
            "priority": p(&nft, "priority"),
            "policy": p(&nft, "policy"),
            "loglevel": p(&nft, "loglevel"),
            "expiry": p(&nft, "expiry"),
            "limits": p(&nft, "limit (icmp/syn/udp)"),
            "loglimit": p(&nft, "loglimit (rate/burst)"),
        },
        "flags": field(Some(rt), "run_flags"),
        "dirs": field(Some(rt), "run_info"),
        "last": if no_last {
            Value::Null
        } else {
            json!({
                "mode": p(&last, "mode"),
                "at": p(&last, "date / time"),
                "duration": seconds(last.get("duration")),
                "memory": p(&last, "memory"),
            })
        },
        "system": {
            "cores": num(plus(Some(&sys.get("cores").cloned().unwrap_or_else(|| json!(0))))),
            "log": p(&sys, "log"),
            "fetch": p(&sys, "fetch"),
        },
    })
}

/// The number of entries banIP's last run loaded (`entries()`): its
/// element count's digits before any `(`.
pub fn entries(rt: Option<&Value>) -> i64 {
    let count = get(rt, "element_count");
    let text = match count {
        None | Some(Value::Null) => "0".to_owned(),
        Some(v) => super::uc::template(Some(v)),
    };
    let before = text.split('(').next().unwrap_or_default();
    let digits: String = before.chars().filter(char::is_ascii_digit).collect();
    uc::to_number(&digits).as_i64().unwrap_or(0)
}

pub use milkflint_sys::memory::meminfo;

/// `{ total_kb, available_kb }`.
pub fn memory_json(text: &str) -> Value {
    let (total, available) = meminfo(text);
    json!({ "total_kb": total, "available_kb": available })
}

/// The CPUs `/proc/cpuinfo` lists (1 at least).
pub fn cpus(text: &str) -> i64 {
    let n = text
        .split('\n')
        .filter(|l| {
            super::uc::c_str(l)
                .strip_prefix("processor")
                .is_some_and(|r| r.trim_start_matches([' ', '\t']).starts_with(':'))
        })
        .count();
    i64::try_from(n).unwrap_or(0).max(1)
}

/// banIP's country file: `<code>\t<registry>\t<name>` lines.
pub fn countries(text: &str) -> Vec<Value> {
    text.split('\n')
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let (code, region, name) = (*f.first()?, *f.get(1)?, *f.get(2)?);
            let c = super::uc::c_str(code);
            let ok = c.len() == 2 && c.bytes().all(|b| b.is_ascii_lowercase());
            ok.then(|| json!({ "code": code, "region": region, "name": name }))
        })
        .collect()
}

/// banIP's version as apk's database has it (`P:banip` stanza's `V:`).
pub fn package_version(db: &str) -> Option<String> {
    milkflint_sys::pkgdb::apk_version_in(db, "banip")
}

/// Where the installed banIP's source is (its package's `U:`), when that's
/// openwrt/packages at a commit.
pub fn package_source(db: &str) -> Option<String> {
    let url = milkflint_sys::pkgdb::apk_field_in(db, "banip", "U:")?;
    let tail = url.strip_prefix("https://github.com/openwrt/packages/tree/")?;
    let (commit, path) = tail.split_once('/')?;
    let ok = (7..=40).contains(&commit.len())
        && commit
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        && path == "net/banip";
    ok.then_some(url)
}

/// A selection of lists (`selection()`), for [`estimate`].
#[derive(Debug, Clone)]
pub struct Selection {
    /// Feed names.
    pub feeds: Vec<String>,
    /// Country codes (the regions' too).
    pub countries: Vec<String>,
    /// How many ASNs.
    pub asns: usize,
    /// Counters on the rules and sets.
    pub counters: bool,
    /// banIP's split size.
    pub split: Num,
    /// Cores banIP loads with (`None`: all).
    pub cores: Option<Num>,
    /// IPv4 lists.
    pub v4: bool,
    /// IPv6 lists.
    pub v6: bool,
}

/// What a selection costs: `{ entries, per_entry, kept_kb, load_kb }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Estimate {
    /// Entries in all.
    pub entries: i64,
    /// Bytes an entry takes.
    pub per_entry: i64,
    /// Memory the loaded lists keep.
    pub kept_kb: i64,
    /// Memory banIP needs while it loads them.
    pub load_kb: i64,
}

fn meta_num(m: &Value, path: &[&str], default: i64) -> i64 {
    let mut v = Some(m);
    for k in path {
        v = get(v, k);
    }
    v.filter(|x| !x.is_null())
        .map_or(default, |x| plus(Some(x)).as_i64().unwrap_or(0))
}

/// `estimate(sel, known)`: `known` is entries per set from banIP's report.
pub fn estimate(meta: &Value, ncpu: i64, sel: &Selection, known: &Map<String, Value>) -> Estimate {
    let b = |k: &str, d: i64| meta_num(meta, &["bytes", k], d);
    let counter = if sel.counters {
        b("counter_base", 34).saturating_add(b("counter_per_cpu", 16).saturating_mul(ncpu))
    } else {
        0
    };
    let per = b("kept", 125)
        .saturating_add(b("copy", 24))
        .saturating_add(counter);
    let mut fams = Vec::new();
    if sel.v4 {
        fams.push("v4");
    }
    if sel.v6 {
        fams.push("v6");
    }
    let mut sizes: Vec<i64> = Vec::new();
    let feeds = get(Some(meta), "feeds");
    for f in &sel.feeds {
        if f == "country" || f == "asn" {
            continue;
        }
        for v in &fams {
            let k = format!("{f}.{v}");
            let n = known.get(&k).filter(|x| !x.is_null()).map_or_else(
                || {
                    get(get(feeds, f), v).filter(|x| !x.is_null()).map_or_else(
                        || {
                            if *v == "v4" && !super::uc::truthy(get(feeds, f)) {
                                meta_num(meta, &["unknown_entries"], 5000)
                            } else {
                                0
                            }
                        },
                        |x| plus(Some(x)).as_i64().unwrap_or(0),
                    )
                },
                |x| plus(Some(x)).as_i64().unwrap_or(0),
            );
            if n > 0 {
                sizes.push(n);
            }
        }
    }
    if sel.feeds.iter().any(|f| f == "country") {
        let (mut c4, mut c6) = (0_i64, 0_i64);
        for c in &sel.countries {
            c4 = c4.saturating_add(meta_num(meta, &["countries", c, "v4"], 0));
            c6 = c6.saturating_add(meta_num(meta, &["countries", c, "v6"], 0));
        }
        if sel.v4 && c4 != 0 {
            sizes.push(c4);
        }
        if sel.v6 && c6 != 0 {
            sizes.push(c6);
        }
    }
    if sel.feeds.iter().any(|f| f == "asn") && sel.asns > 0 {
        let asns = i64::try_from(sel.asns).unwrap_or(i64::MAX);
        let fam_n = i64::try_from(fams.len()).unwrap_or(0);
        sizes.push(
            asns.saturating_mul(meta_num(meta, &["asn_entries"], 500))
                .saturating_mul(fam_n),
        );
    }
    let entries = sizes.iter().fold(0_i64, |a, n| a.saturating_add(*n));
    milkflint_core::uc_sort::sort_by(&mut sizes, |x, y| y.cmp(x));
    let cores = sel.cores.map_or(ncpu, |c| c.as_i64().unwrap_or(1)).max(1);
    let split = sel.split.as_f64();
    #[allow(
        clippy::cast_possible_truncation,
        reason = "a split size within banIP's range"
    )]
    let chunk = if split >= 512.0 { split as i64 } else { 0 };
    let mut load: i64 = 0;
    let n = usize::try_from(cores)
        .unwrap_or(usize::MAX)
        .min(sizes.len());
    for s in sizes.iter().take(n) {
        let size = if chunk != 0 { (*s).min(chunk) } else { *s };
        load = load
            .saturating_add(size.saturating_mul(b("load", 400)))
            .saturating_add(b("load_base", 6_000_000));
    }
    load = load.saturating_add(b("run", 32_000_000));
    Estimate {
        entries,
        per_entry: per,
        kept_kb: idiv(entries.saturating_mul(per), 1024),
        load_kb: idiv(load, 1024),
    }
}

/// What stays free while banIP loads: 15 % of memory, 96 MB at least.
const RESERVE: Reserve = Reserve {
    percent: 15,
    floor_kb: 98_304,
};

/// `memory_check(est, now_entries, now_per)`: what stays free while banIP
/// loads a selection (the lists loaded now dropped first), against
/// banIP's reserve.
pub fn memory_check(
    meminfo_text: &str,
    est: &Estimate,
    now_entries: i64,
    now_per: i64,
) -> Map<String, Value> {
    let freed = idiv(now_entries.saturating_mul(now_per), 1024);
    let needed = est.kept_kb.saturating_add(est.load_kb);
    let a = memory::admit(meminfo_text, needed, freed, RESERVE);
    let mut m = Map::new();
    for (k, v) in [
        ("total_kb", json!(a.total_kb)),
        ("available_kb", json!(a.available_kb)),
        ("reserve_kb", json!(a.reserve_kb)),
        ("freed_kb", json!(a.freed_kb)),
        ("left_kb", json!(a.left_kb)),
        ("ok", json!(a.ok)),
    ] {
        drop(m.insert(k.to_owned(), v));
    }
    m
}

/// `sum(a, from)`: the last `from` of the series.
pub fn sum(a: Option<&Value>, from: usize) -> Value {
    let Some(items) = a.and_then(Value::as_array) else {
        return json!(0);
    };
    let start = items.len().saturating_sub(from);
    let mut total = Num::Int(0);
    for x in items.iter().skip(start) {
        total = add(total, plus(Some(x)));
    }
    num(total)
}

/// ucode's `+` of two numbers.
pub fn add(a: Num, b: Num) -> Num {
    match (a, b) {
        (Num::Int(x), Num::Int(y)) => x
            .checked_add(y)
            .map_or_else(|| Num::Double(a.as_f64() + b.as_f64()), Num::Int),
        _ => Num::Double(a.as_f64() + b.as_f64()),
    }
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
    fn element_counts_as_the_vm_read_them() {
        assert_eq!(
            counts(Some("31 641 (chains: 7, sets: 15, rules: 59)")),
            json!({ "elements": 31641, "chains": 7, "sets": 15, "rules": 59 })
        );
        assert_eq!(
            counts(Some("31 641 (chains: x)")),
            json!({ "elements": 31641, "chains": 0, "sets": 0, "rules": 0 })
        );
        assert_eq!(
            counts(Some("12")),
            json!({ "elements": 12, "chains": 0, "sets": 0, "rules": 0 })
        );
        assert_eq!(
            counts(Some(" ")),
            json!({ "elements": 0, "chains": 0, "sets": 0, "rules": 0 })
        );
        assert_eq!(counts(Some("x")), Value::Null);
        assert_eq!(counts(None), Value::Null);
    }

    #[test]
    fn runtime_strings() {
        let p = pairs(Some(&json!(
            "mode: restart, date / time: 2026-11-29 10:00:01, duration: 1m 5s, memory: 12 MB"
        )));
        assert_eq!(p["date / time"], "2026-11-29 10:00:01");
        assert_eq!(seconds(p.get("duration")), json!(65));
        assert_eq!(seconds(Some(&json!("5s"))), Value::Null);
        let rt = json!({ "status": "active", "element_count": "1 000 (chains: 1, sets: 2, rules: 3)", "active_feeds": ["debl.v4", "-"], "last_run": "-" });
        let info = runtime_info(Some(&rt));
        assert_eq!(info["sets"], json!(["debl.v4"]));
        assert_eq!(info["last"], Value::Null);
        assert_eq!(info["counts"]["elements"], 1000);
        assert_eq!(info["system"]["cores"], 0);
        assert_eq!(runtime_info(None), Value::Null);
        assert_eq!(entries(Some(&rt)), 1000);
        assert_eq!(entries(None), 0);
        assert_eq!(
            entries(Some(&json!({ "element_count": "12a3 (x 9)" }))),
            123
        );
    }

    #[test]
    fn proc_files() {
        assert_eq!(
            meminfo("MemTotal:       493076 kB\nMemFree: 1 kB\nMemAvailable:   404772 kB\n"),
            (493_076, 404_772)
        );
        assert_eq!(meminfo(""), (0, 0));
        assert_eq!(cpus("processor\t: 0\nprocessor\t: 1\nmodel name: x\n"), 2);
        assert_eq!(cpus(""), 1);
        let c =
            countries("de\tRIPE\tGermany\nXX\tx\ty\nfr\tRIPE\n\nus\tARIN\tUnited States\textra\n");
        assert_eq!(
            c,
            vec![
                json!({"code": "de", "region": "RIPE", "name": "Germany"}),
                json!({"code": "us", "region": "ARIN", "name": "United States"})
            ]
        );
    }

    #[test]
    fn apk_database() {
        let db = "P:foo\nV:1\n\nP:banip\nV:1.9.2-r1001\nU:https://github.com/openwrt/packages/tree/ccb56eff0a2e/net/banip\n\nP:x\nU:y\n";
        assert_eq!(package_version(db).as_deref(), Some("1.9.2-r1001"));
        assert_eq!(
            package_source(db).as_deref(),
            Some("https://github.com/openwrt/packages/tree/ccb56eff0a2e/net/banip")
        );
        assert_eq!(
            package_source("P:banip\nV:1\nU:https://evil.example/net/banip\n"),
            None
        );
        assert_eq!(
            package_source(
                "P:banip\nV:1\n\nU:https://github.com/openwrt/packages/tree/ccb56eff0a2e/net/banip\n"
            ),
            None
        );
        assert_eq!(package_version("P:banipx\nV:1\n"), None);
        assert_eq!(package_version(""), None);
    }

    #[test]
    fn memory() {
        let meta: Value = serde_json::from_str(include_str!(
            "../../../../../../../package/milkflint/milkflint-ui/files/features/banip/bin/banip-meta.json"
        ))
        .unwrap();
        let sel = Selection {
            feeds: vec!["debl".into(), "cinsscore".into(), "nosuch".into()],
            countries: Vec::new(),
            asns: 0,
            counters: false,
            split: Num::Int(0),
            cores: None,
            v4: true,
            v6: true,
        };
        let e = estimate(&meta, 2, &sel, &Map::new());
        assert_eq!(e.entries, 21000 + 240 + 15000 + 5000);
        assert_eq!(e.per_entry, 149);
        assert_eq!(e.kept_kb, (e.entries * 149) / 1024);
        let mut known = Map::new();
        drop(known.insert("debl.v4".into(), json!("100")));
        let e2 = estimate(&meta, 2, &sel, &known);
        assert_eq!(e2.entries, 100 + 240 + 15000 + 5000);
        let m = memory_check("MemTotal: 1000000 kB\nMemAvailable: 500000 kB\n", &e, 0, 0);
        assert_eq!(m["reserve_kb"], 150_000);
        assert_eq!(
            m.keys().collect::<Vec<_>>(),
            [
                "total_kb",
                "available_kb",
                "reserve_kb",
                "freed_kb",
                "left_kb",
                "ok"
            ]
        );
        assert_eq!(sum(Some(&json!([1, 2, 3, 4])), 2), json!(7));
        assert_eq!(sum(Some(&json!([1, 2.5])), 12), json!(3.5));
        assert_eq!(sum(None, 12), json!(0));
    }

    #[test]
    fn a_runtime_file_with_other_things_in_it() {
        assert_eq!(pairs(None), Map::new());
        for not in [
            json!(5),
            json!("65s"),
            json!("1m x"),
            json!("1m xs"),
            json!("m 5s"),
        ] {
            assert_eq!(seconds(Some(&not)), Value::Null, "{not}");
        }
        let rt = json!({
            "active_feeds": "debl.v4", "element_count": 5,
            "last_run": "mode: reload, duration: 0m 7s, odd",
        });
        let info = runtime_info(Some(&rt));
        assert_eq!(info["sets"], Value::Null);
        assert_eq!(info["devices"], json!([]));
        assert_eq!(info["counts"], Value::Null);
        assert_eq!(
            info["last"],
            json!({ "mode": "reload", "at": null, "duration": 7, "memory": null })
        );
        assert_eq!(entries(Some(&rt)), 5);
        assert_eq!(sum(Some(&json!([1, []])), 5), Value::Null);
    }

    /// Countries, networks and one family alone; what's known of a list
    /// counts before what the catalogue says.
    #[test]
    fn what_each_kind_of_list_costs() {
        let meta = json!({
            "bytes": { "kept": 100, "copy": 0, "counter_base": 10, "counter_per_cpu": 5,
                "load": 1, "load_base": 0, "run": 1024 },
            "feeds": { "a": { "v4": 1000 } },
            "countries": { "de": { "v4": 10, "v6": 4 }, "fr": { "v4": 5 } },
            "asn_entries": 7,
        });
        let sel = |feeds: &[&str], v4: bool, v6: bool| Selection {
            feeds: feeds.iter().map(|f| (*f).to_owned()).collect(),
            countries: vec!["de".into(), "fr".into(), "xx".into()],
            asns: 2,
            counters: false,
            split: Num::Int(0),
            cores: None,
            v4,
            v6,
        };
        let of = |sel: &Selection| estimate(&meta, 2, sel, &Map::new());
        for (feeds, v4, v6, entries) in [
            (&["country"][..], true, true, 19),
            (&["country"], true, false, 15),
            (&["country"], false, true, 4),
            (&["asn"], true, true, 28),
            (&["asn"], false, true, 14),
            (&["asn"], false, false, 0),
            (&["a"], true, true, 1000),
            (&["a"], false, true, 0),
        ] {
            assert_eq!(
                of(&sel(feeds, v4, v6)).entries,
                entries,
                "{feeds:?} {v4} {v6}"
            );
        }
        // a counter an entry, and lists loaded in pieces, two at a time
        let counted = Selection {
            counters: true,
            split: Num::Int(600),
            ..sel(&["a", "country"], true, true)
        };
        let e = of(&counted);
        assert_eq!(e.per_entry, 100 + 10 + 2 * 5);
        assert_eq!(e.load_kb, (600 + 15 + 1024) / 1024);
        let one = Selection {
            cores: Some(Num::Int(1)),
            split: Num::Int(511),
            ..counted
        };
        assert_eq!(of(&one).load_kb, (1000 + 1024) / 1024);
    }

    proptest! {
        #[test]
        fn never_panics(s in "\\PC{0,80}") {
            let _ = counts(Some(&s));
            let _ = pairs(Some(&json!(s)));
            let _ = seconds(Some(&json!(s)));
            let _ = meminfo(&s);
            let _ = countries(&s);
            let _ = package_version(&s);
            let _ = package_source(&s);
        }
    }
}
