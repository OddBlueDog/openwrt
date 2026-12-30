//! The 24-hour per-device history's rules, without input or output (the
//! port of `bin/usage-history.uc`): nlbwmon's totals, what moved between two
//! readings, the hour files and what the page reads from them.
//!
//! Hourly files `<YYYYMMDDHH>.jsonl` (the UTC hour of the sample) hold one
//! line per sample, `{ "t": <epoch>, "d": { "<mac>": [ down, up ] } }`, with
//! the devices that moved only. They're where nlbwmon keeps its database:
//! in RAM (`/tmp/milkflint-usage`) unless the Logs page keeps data usage
//! after a restart, on the router's storage (`/root/milkflint-usage`).

use milkflint_core::{uc, uc_sort};
use milkflint_sys::uci::Uci;
use milkflint_sys::{Root, kept, tz};
use serde_json::{Map, Value, json};

use crate::ucode::{self, Throw};

/// Where the hour files are kept after a restart (on the router's storage).
pub const DIR: &str = "/root/milkflint-usage";
/// Where they are in RAM (the default).
pub const DIR_RAM: &str = "/tmp/milkflint-usage";
/// nlbwmon's database folder when its config doesn't say (OpenWrt's, in RAM).
pub const NLBWMON_DEFAULT: &str = "/var/lib/nlbwmon";

/// Where the hour files are: beside nlbwmon's database, on the router's
/// storage ([`DIR`]) when that is (the Logs page's Data usage switch sets
/// nlbwmon's `database_directory`), else in RAM ([`DIR_RAM`]).
pub fn history_dir(root: &Root) -> &'static str {
    let nlbwmon = Uci::new(root.clone()).load("nlbwmon");
    let db = nlbwmon.map(|p| Some(p?.get_str("@nlbwmon[0]", "database_directory")?.to_owned()));
    let stored = db.map_or_else(
        // it can't be read: they stay where they are
        |_| root.exists(DIR),
        |db| kept::on_storage(db.as_deref().unwrap_or(NLBWMON_DEFAULT)),
    );
    if stored { DIR } else { DIR_RAM }
}

/// The one of the two places that isn't `dir`: the hour files are there
/// until the sampler moves them, at its first look after a switch.
pub fn other_dir(dir: &str) -> &'static str {
    if dir == DIR { DIR_RAM } else { DIR }
}

/// Seconds a sample is read, and an hour's file kept after the hour ends.
pub const KEEP: i64 = 86_400;
/// Seconds a line may be ahead of the clock.
pub const AHEAD: i64 = 300;
/// Seconds between readings.
pub const EVERY: u64 = 300;
/// A longer gap starts a new baseline.
pub const MAX_GAP: i64 = 900;
/// 2026-01-01 00:00 UTC: a clock before it isn't set yet.
pub const CLOCK_SET: i64 = 1_767_225_600;
/// The device-less bucket nlbwmon counts the router's own traffic in.
const NO_MAC: &str = "00:00:00:00:00:00";

/// `nlbw -c json -g mac`, parsed, as `{ "<mac>": [ down, up ] }`:
/// `rx_bytes` is the device's download, `tx_bytes` its upload.
///
/// # Errors
/// A row that isn't a list or an object throws, as in ucode.
pub fn columns(nlbw: &Value) -> Result<Map<String, Value>, Throw> {
    let mut out = Map::new();
    let (Some(cols), Some(data)) = (
        nlbw.get("columns").and_then(Value::as_array),
        nlbw.get("data").and_then(Value::as_array),
    ) else {
        return Ok(out);
    };
    let (mut cm, mut cr, mut ct) = (None, None, None);
    for (i, c) in cols.iter().enumerate() {
        match c.as_str() {
            Some("mac") => cm = Some(i),
            Some("rx_bytes") => cr = Some(i),
            Some("tx_bytes") => ct = Some(i),
            _ => {}
        }
    }
    let (Some(cm), Some(cr), Some(ct)) = (cm, cr, ct) else {
        return Ok(out);
    };
    for row in data {
        let mac = ucode::index(row, cm)?;
        let Some(mac) = mac.as_str().filter(|m| m.len() == 17) else {
            continue;
        };
        let k = mac.to_ascii_lowercase();
        let num = |v: Value| {
            if uc::whole(&v).is_some() { v } else { json!(0) }
        };
        let d = num(ucode::index(row, cr)?);
        let u = num(ucode::index(row, ct)?);
        let sum = match out.get(&k) {
            Some(Value::Array(p)) => json!([
                ucode::add(p.first().unwrap_or(&Value::Null), &d),
                ucode::add(p.get(1).unwrap_or(&Value::Null), &u)
            ]),
            _ => json!([d, u]),
        };
        drop(out.insert(k, sum));
    }
    Ok(out)
}

/// `c[0] < p[0] || c[1] < p[1]`.
fn fell_one(c: &Value, p: &Value) -> Result<bool, Throw> {
    Ok(ucode::greater(&ucode::index(p, 0)?, &ucode::index(c, 0)?)
        || ucode::greater(&ucode::index(p, 1)?, &ucode::index(c, 1)?))
}

/// Whether any device's total fell between two readings (nlbwmon's period
/// started, or it reloaded an older database).
///
/// # Errors
/// A total that isn't a list or an object throws, as in ucode.
pub fn fell(prev: Option<&Map<String, Value>>, cur: &Map<String, Value>) -> Result<bool, Throw> {
    let Some(prev) = prev else {
        return Ok(false);
    };
    for (mac, c) in cur {
        if let Some(p) = prev.get(mac).filter(|p| !p.is_null())
            && fell_one(c, p)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What each device moved between two readings.
///
/// A total that fell counts
/// the new reading in both directions in a new period, nothing in the same
/// one (a crash and reload); a device not in `prev` counts its whole
/// reading; no `prev` counts nothing.
///
/// # Errors
/// A total that isn't a list or an object throws, as in ucode.
pub fn delta(
    prev: Option<&Map<String, Value>>,
    cur: &Map<String, Value>,
    new_period: bool,
) -> Result<Map<String, Value>, Throw> {
    let mut out = Map::new();
    let Some(prev) = prev else {
        return Ok(out);
    };
    for (mac, c) in cur {
        let (c0, c1) = (ucode::index(c, 0)?, ucode::index(c, 1)?);
        let v = match prev.get(mac).filter(|p| !p.is_null()) {
            None => json!([c0, c1]),
            Some(p) if fell_one(c, p)? => {
                if new_period {
                    json!([c0, c1])
                } else {
                    json!([0, 0])
                }
            }
            Some(p) => json!([
                ucode::sub(&c0, &ucode::index(p, 0)?),
                ucode::sub(&c1, &ucode::index(p, 1)?)
            ]),
        };
        drop(out.insert(mac.clone(), v));
    }
    Ok(out)
}

/// The devices that moved: either direction above 0.
pub fn moved(d: Map<String, Value>) -> Map<String, Value> {
    d.into_iter()
        .filter(|(_, v)| {
            [0, 1]
                .iter()
                .any(|&i| ucode::greater(&ucode::index(v, i).unwrap_or(Value::Null), &json!(0)))
        })
        .collect()
}

/// The file in `dir` for the hour `t` falls in.
pub fn hour_file(dir: &str, t: i64) -> String {
    let d = tz::gmtime(t);
    format!(
        "{dir}/{}{:02}{:02}{:02}.jsonl",
        d.year, d.mon, d.mday, d.hour
    )
}

/// The start of the hour a file name (or path) stands for.
pub fn hour_start(name: &str) -> Option<i64> {
    let base = name.rsplit('/').next().unwrap_or(name);
    let stem = base.strip_suffix(".jsonl")?;
    if stem.len() != 10 || !stem.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = |a: usize, b: usize| stem.get(a..b).and_then(|s| s.parse::<i64>().ok());
    Some(tz::timegm(n(0, 4)?, n(4, 6)?, n(6, 8)?, n(8, 10)?, 0, 0))
}

/// Whether an hour's file should be deleted: 24 h after its hour ended,
/// or, once the clock is known to be right (`synced`), more than an hour in
/// the future. A name that isn't an hour file is never expired.
pub fn expired(name: &str, now: i64, synced: bool) -> bool {
    hour_start(name).is_some_and(|s| {
        s.saturating_add(3600).saturating_add(KEEP) <= now
            || (synced && s > now.saturating_add(3600))
    })
}

/// A line's time when the windows and the series read it.
fn valid(line: &Value, now: i64) -> Option<i128> {
    let t = line.get("t").and_then(uc::whole)?;
    line.get("d")
        .filter(|d| d.is_object())
        .map(|_| t)
        .filter(|t| {
            *t >= i128::from(now.saturating_sub(KEEP))
                && *t <= i128::from(now.saturating_add(AHEAD))
        })
}

/// The oldest time of the lines that are read.
pub fn since(lines: &[Value], now: i64) -> Option<i128> {
    lines.iter().filter_map(|l| valid(l, now)).min()
}

/// `v[i] ?? 0`.
fn or_zero(v: &Value, i: usize) -> Value {
    let x = ucode::index(v, i).ok();
    x.filter(|x| !x.is_null()).unwrap_or_else(|| json!(0))
}

/// Each device's bytes over the last 1, 4, 8 and 24 hours: `{ "<mac>": {
/// h1: [down, up], h4, h8, h24 } }`.
pub fn windows(lines: &[Value], now: i64) -> Map<String, Value> {
    const SPANS: [(&str, i64); 4] = [
        ("h1", 3600),
        ("h4", 14_400),
        ("h8", 28_800),
        ("h24", 86_400),
    ];
    let mut out = Map::new();
    for line in lines {
        let Some(t) = valid(line, now) else {
            continue;
        };
        for (mac, v) in line
            .get("d")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            if !v.is_array() {
                continue;
            }
            let w = out.entry(mac.clone()).or_insert_with(
                || json!({ "h1": [0, 0], "h4": [0, 0], "h8": [0, 0], "h24": [0, 0] }),
            );
            for (name, span) in SPANS {
                if t < i128::from(now.saturating_sub(span)) {
                    continue;
                }
                if let Some(Value::Array(pair)) = w.get_mut(name) {
                    for (i, slot) in pair.iter_mut().enumerate().take(2) {
                        *slot = ucode::add(slot, &or_zero(v, i));
                    }
                }
            }
        }
    }
    out
}

/// One device's samples, oldest first, `[[t, down, up], ...]`; the sum of
/// all devices but the router's own bucket when `mac` is `''`. Equal times
/// come out as ucode's (musl's) sort leaves them.
pub fn series(lines: &[Value], mac: &str, now: i64) -> Vec<Value> {
    let mut pts = Vec::new();
    for line in lines {
        let (Some(t), Some(d)) = (valid(line, now), line.get("d").and_then(Value::as_object))
        else {
            continue;
        };
        let (mut down, mut up) = (json!(0), json!(0));
        for (k, v) in d {
            let wanted = if mac.is_empty() {
                k != NO_MAC
            } else {
                k == mac
            };
            if wanted && v.is_array() {
                down = ucode::add(&down, &or_zero(v, 0));
                up = ucode::add(&up, &or_zero(v, 1));
            }
        }
        if mac.is_empty() || d.get(mac).is_some_and(|x| !x.is_null()) {
            pts.push((t, json!([ucode::int_json(t), down, up])));
        }
    }
    uc_sort::sort_by(&mut pts, |a, b| a.0.cmp(&b.0));
    pts.into_iter().map(|(_, p)| p).collect()
}

/// nlbwmon's newest accounting period (`YYYY-MM-DD`) of `nlbw -c list`.
pub fn newest_period(list: &str) -> Option<String> {
    list.trim()
        .split(['\n'])
        .filter(|l| is_period(l))
        .max_by(|a, b| a.as_bytes().cmp(b.as_bytes()))
        .map(str::to_owned)
}

/// `YYYY-MM-DD` (`/^\d{4}-\d{2}-\d{2}$/`): a period nlbw may be given.
pub fn is_period(l: &str) -> bool {
    l.len() == 10
        && l.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
}

/// The periods with data, newest first (`periods`).
pub fn periods(list: &str) -> Vec<String> {
    let mut p: Vec<String> = list
        .trim()
        .split(['\n'])
        .filter(|l| is_period(l))
        .map(str::to_owned)
        .collect();
    uc_sort::sort_by(&mut p, |a, b| b.as_bytes().cmp(a.as_bytes()));
    p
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

    const NOW: i64 = 1_800_000_000;

    fn map(v: &Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    /// ui-test-files/usage-history.sh's checks of the ucode module, here.
    #[test]
    fn as_usage_history_sh_checked_them() {
        assert_eq!(hour_file(DIR, NOW), format!("{DIR}/2027011508.jsonl"));
        // beside nlbwmon's database: in RAM unless that's on the storage
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        assert_eq!(history_dir(&root), DIR_RAM);
        std::fs::create_dir_all(root.path("/etc/config")).unwrap();
        let nlbwmon = |db: &str| {
            std::fs::write(
                root.path("/etc/config/nlbwmon"),
                format!("config nlbwmon\n\toption database_directory '{db}'\n"),
            )
            .unwrap();
        };
        nlbwmon("/var/lib/nlbwmon");
        assert_eq!(history_dir(&root), DIR_RAM);
        nlbwmon("/etc/nlbwmon");
        assert_eq!(history_dir(&root), DIR);
        let nlbw = json!({"columns": ["mac", "conns", "rx_bytes", "rx_pkts", "tx_bytes", "tx_pkts"],
            "data": [["AA:00:00:00:00:01", 1, 100, 0, 7, 0], ["bad", 1, 5, 0, 5, 0]]});
        assert_eq!(
            Value::Object(columns(&nlbw).unwrap()),
            json!({"aa:00:00:00:00:01": [100, 7]})
        );
        let a = |d: i64, u: i64| map(&json!({"a": [d, u]}));
        assert_eq!(
            Value::Object(delta(Some(&a(1000, 500)), &a(30, 600), true).unwrap()),
            json!({"a": [30, 600]})
        );
        assert_eq!(
            Value::Object(delta(Some(&a(1000, 500)), &a(30, 600), false).unwrap()),
            json!({"a": [0, 0]})
        );
        assert_eq!(
            Value::Object(delta(Some(&a(10, 500)), &a(30, 20), true).unwrap()),
            json!({"a": [30, 20]})
        );
        assert_eq!(
            Value::Object(delta(None, &a(30, 600), false).unwrap()),
            json!({})
        );
        assert_eq!(
            Value::Object(delta(Some(&Map::new()), &a(30, 600), false).unwrap()),
            json!({"a": [30, 600]})
        );
        let h = |t: i64| hour_file(DIR_RAM, t).rsplit('/').next().unwrap().to_owned();
        assert!(expired(&h(NOW - 26 * 3600), NOW, false));
        assert!(!expired(&h(NOW - 23 * 3600), NOW, false));
        assert!(expired("1970010100.jsonl", NOW, false));
        assert!(expired(&h(NOW + 3 * 3600), NOW, true));
        assert!(!expired(&h(NOW + 3 * 3600), NOW, false));
        assert!(!expired("notes.txt", NOW, false));
        let lines = vec![
            json!({"t": 5, "d": {}}),
            json!({"t": NOW - 100, "d": {"a": [1, 1]}}),
            json!({"t": NOW - 50, "d": {"a": [1, 1]}}),
        ];
        assert_eq!(since(&lines, NOW), Some(i128::from(NOW - 100)));
        let lines = vec![
            json!({"t": NOW - 3600, "d": {"a": [1, 10]}}),
            json!({"t": NOW - 3601, "d": {"a": [2, 20]}}),
            json!({"t": NOW - 14400, "d": {"a": [4, 40]}}),
            json!({"t": NOW - 14401, "d": {"a": [8, 80]}}),
            json!({"t": NOW - 28800, "d": {"a": [16, 160]}}),
            json!({"t": NOW - 28801, "d": {"a": [32, 320]}}),
            json!({"t": NOW - 86400, "d": {"a": [64, 640], "b": [1, 1]}}),
            json!({"t": NOW - 86401, "d": {"a": [999, 999]}}),
            json!({"t": NOW + 301, "d": {"a": [999, 999]}}),
            json!({"t": NOW + 300, "d": {"b": [5, 5]}}),
        ];
        let w = windows(&lines, NOW);
        assert_eq!(
            w["a"],
            json!({"h1": [1, 10], "h4": [7, 70], "h8": [31, 310], "h24": [127, 1270]})
        );
        assert_eq!(
            w["b"],
            json!({"h1": [5, 5], "h4": [5, 5], "h8": [5, 5], "h24": [6, 6]})
        );
        let s = series(&lines, "a", NOW);
        assert_eq!((s.len(), s[0][0].clone()), (7, json!(NOW - 86400)));
        assert_eq!(series(&lines, "", NOW)[0][1], json!(65));
        let one = vec![json!({"t": NOW - 60, "d": {"a": [1, 2], NO_MAC: [100, 200]}})];
        assert_eq!(series(&one, "", NOW)[0][1], json!(1));
        let bucket = vec![json!({"t": NOW - 60, "d": {NO_MAC: [100, 200]}})];
        assert_eq!(series(&bucket, NO_MAC, NOW)[0][1], json!(100));
        assert_eq!(
            Value::Object(windows(
                &[
                    json!({"t": 1, "d": {"a": [9, 9]}}),
                    json!({"t": 4_000_000_000_i64, "d": {"a": [9, 9]}})
                ],
                NOW
            )),
            json!({})
        );
    }

    #[test]
    fn figures_that_arent_a_list_or_are_one_short() {
        let odd = vec![json!({"t": NOW, "d": {"a": "x", "b": [7]}})];
        assert_eq!(
            Value::Object(windows(&odd, NOW)),
            json!({"b": {"h1": [7, 0], "h4": [7, 0], "h8": [7, 0], "h24": [7, 0]}})
        );
        assert_eq!(series(&odd, "a", NOW), [json!([NOW, 0, 0])]);
        assert_eq!(series(&odd, "b", NOW), [json!([NOW, 7, 0])]);
        // a line that isn't one of ours, among them
        let none = vec![json!({"t": NOW, "d": 5}), json!({"d": {}}), json!(5)];
        assert_eq!(windows(&none, NOW), Map::new());
        assert_eq!(series(&none, "", NOW), Vec::<Value>::new());
        assert_eq!(since(&none, NOW), None);
    }

    #[test]
    fn totals_that_fell() {
        let p = map(&json!({"a": [10, 10], "b": [5, 5]}));
        assert_eq!(
            fell(Some(&p), &map(&json!({"a": [11, 10], "c": [1, 1]}))),
            Ok(false)
        );
        assert_eq!(fell(Some(&p), &map(&json!({"a": [11, 9]}))), Ok(true));
        assert_eq!(fell(None, &map(&json!({"a": [0, 0]}))), Ok(false));
        assert_eq!(
            fell(Some(&map(&json!({"a": "x"}))), &map(&json!({"a": [1, 1]}))),
            Err(Throw)
        );
        let d = delta(Some(&p), &map(&json!({"a": [15, 10], "b": [5, 5]})), false).unwrap();
        assert_eq!(Value::Object(moved(d)), json!({"a": [5, 0]}));
    }

    #[test]
    fn nlbw_tables() {
        // the last of a column wins; text and missing counts are 0; the
        // same MAC twice adds up
        let t = json!({"columns": ["mac", "rx_bytes", "tx_bytes", "rx_bytes"],
            "data": [["aa:00:00:00:00:01", 1, 2, 3], ["AA:00:00:00:00:01", 1, "x", 4], ["aa:00:00:00:00:02", 1], {"0": "aa:00:00:00:00:03", "3": 7, "2": 1}]});
        assert_eq!(
            Value::Object(columns(&t).unwrap()),
            json!({"aa:00:00:00:00:01": [7, 2], "aa:00:00:00:00:02": [0, 0], "aa:00:00:00:00:03": [7, 1]})
        );
        assert_eq!(
            columns(&json!({"columns": ["mac", "rx_bytes", "tx_bytes"], "data": ["x"]})),
            Err(Throw)
        );
        assert_eq!(
            columns(&json!({"columns": ["mac"], "data": []}))
                .unwrap()
                .len(),
            0
        );
        assert_eq!(columns(&json!([1])).unwrap().len(), 0);
    }

    #[test]
    fn periods_and_hours() {
        let list = "2026-10-01\n2026-12-01\n2026-11-01\nbad\n2026-1-01x\n";
        assert_eq!(periods(list), ["2026-12-01", "2026-11-01", "2026-10-01"]);
        assert_eq!(newest_period(list).as_deref(), Some("2026-12-01"));
        assert_eq!(newest_period(""), None);
        assert!(is_period("2026-11-01"));
        assert!(!is_period("2026-11-01; id"));
        assert!(!is_period("2026-11-01\n2026-11-02"));
        assert_eq!(
            hour_start("/root/milkflint-usage/2027011508.jsonl"),
            Some(NOW - NOW % 3600)
        );
        assert_eq!(hour_start("2027011508.json"), None);
        assert_eq!(hour_start("202701150.jsonl"), None);
        // past its month's end, as timegm carries it
        assert_eq!(
            hour_start("2026139912.jsonl"),
            Some(tz::timegm(2027, 1, 99, 12, 0, 0))
        );
    }

    #[test]
    fn equal_times_as_ucode_sorts_them() {
        let lines: Vec<Value> = (0..20)
            .map(|i| json!({"t": NOW - 60 * (i % 3), "d": {"a": [i, 0]}}))
            .collect();
        let s = series(&lines, "a", NOW);
        let ts: Vec<i64> = s.iter().map(|p| p[0].as_i64().unwrap()).collect();
        let mut sorted = ts.clone();
        sorted.sort_unstable();
        assert_eq!(ts, sorted);
    }

    proptest! {
        #[test]
        fn untrusted_lines_never_panic(s in ".{0,200}", n in any::<i64>()) {
            let _ = hour_start(&s);
            let _ = expired(&s, n, true);
            let _ = periods(&s);
            let _ = newest_period(&s);
            if let Ok(v) = serde_json::from_str::<Value>(&s) {
                let lines = vec![v.clone()];
                let _ = windows(&lines, n);
                let _ = series(&lines, "", n);
                let _ = since(&lines, n);
                if let Ok(c) = columns(&v) {
                    let _ = fell(Some(&c), &c);
                    let _ = delta(Some(&c), &c, true);
                }
            }
        }
    }
}
