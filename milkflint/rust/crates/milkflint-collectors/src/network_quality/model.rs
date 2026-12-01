//! The probe's and the page's rules, without input or output: settings,
//! the minute and quarter-hour summaries, the history's buckets.

use std::collections::BTreeMap;

use milkflint_core::{uc, uc_sort, ucjson};
use milkflint_sys::tz;
use milkflint_sys::uci::Section;
use serde_json::{Map, Value, json};

use crate::ucode::{self, Throw};

/// Seconds between route pings.
pub const ROUTE_EVERY: i64 = 60;
/// Seconds before a host name is looked up again.
pub const RESOLVE_EVERY: i64 = 3600;
/// Seconds before a failed lookup is tried again.
pub const RESOLVE_RETRY: i64 = 60;
/// Seconds before where lookups go is worked out again.
pub const PATH_EVERY: i64 = 30;
/// Seconds in a quarter hour (the `-15m` files' lines).
pub const QUARTER: i64 = 900;
const DAY: i64 = 86_400;

/// Vultr's hosts for latency tests: one each in the UK, Europe and the US.
pub const ROUTES: [(&str, &str, &str); 3] = [
    ("uk", "UK", "lon-gb-ping.vultr.com"),
    ("eu", "Europe", "fra-de-ping.vultr.com"),
    ("us", "US", "nj-us-ping.vultr.com"),
];

/// A route's server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    /// `uk`, `eu`, `us`.
    pub key: &'static str,
    /// What the page shows.
    pub label: &'static str,
    /// Its host (a `route_<key>` setting may be a list: kept as ucode has it).
    pub host: Value,
}

/// `milkflint.netquality`, as the probe reads it each round.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Seconds between rounds (2 to 300).
    pub interval: i64,
    /// Days of minute summaries kept (0 to 31; 0: none written).
    pub history_days: i64,
    /// What `internet` pings.
    pub ping_target: Value,
    /// The domain the DNS probe resolves.
    pub dns_domain: Value,
    /// A DNS server to time instead of the ones devices use.
    pub dns_server: Option<Value>,
    /// The route servers (none when `routes` isn't `'1'`).
    pub routes: Vec<Route>,
}

/// A section's option as ucode's `get_all` shows it.
fn opt(s: Option<&Section>, name: &str) -> Option<Value> {
    s.and_then(|s| s.get(name))
        .map(milkflint_sys::uci::UciValue::to_ucode)
}

impl Settings {
    /// The probe's `settings()`.
    pub fn from_section(s: Option<&Section>) -> Self {
        let interval = ucode::int_of(Some(&opt(s, "interval").unwrap_or_else(|| json!(5))));
        let days = ucode::int_of(Some(&opt(s, "history_days").unwrap_or_else(|| json!(7))));
        let routes_on = opt(s, "routes").unwrap_or_else(|| json!("1")) == json!("1");
        Self {
            interval: interval.filter(|i| (2..=300).contains(i)).unwrap_or(5),
            history_days: days.filter(|d| (0..=31).contains(d)).unwrap_or(7),
            ping_target: opt(s, "ping_target").unwrap_or_else(|| json!("1.1.1.1")),
            dns_domain: opt(s, "dns_domain").unwrap_or_else(|| json!("openwrt.org")),
            dns_server: opt(s, "dns_server"),
            routes: if routes_on {
                ROUTES
                    .iter()
                    .map(|&(key, label, host)| Route {
                        key,
                        label,
                        host: opt(s, &format!("route_{key}")).unwrap_or_else(|| json!(host)),
                    })
                    .collect()
            } else {
                Vec::new()
            },
        }
    }

    /// The samples kept: an hour's.
    pub fn keep(&self) -> usize {
        usize::try_from(3600_i64.checked_div(self.interval).unwrap_or(720)).unwrap_or(720)
    }
}

/// A host `ping` may be given: `[A-Za-z0-9.:-]+`, and (unlike the ucode
/// probe, which let `-f` through as ping's flood option) not an option.
pub fn host_ok(host: &str) -> bool {
    !host.is_empty()
        && !host.starts_with('-')
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b':' | b'-'))
}

/// A name the DNS probe may ask for: `[A-Za-z0-9.-]+`.
pub fn domain_ok(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
}

/// `ping`'s round-trip time: `/time=([0-9.]+) ?ms/`'s number, `null` when
/// nothing answered.
pub fn ping_time(out: &str) -> Option<Value> {
    let mut rest = out;
    while let Some(at) = rest.find("time=") {
        let after = rest.get(at.saturating_add(5)..).unwrap_or_default();
        let n = after
            .bytes()
            .take_while(|b| b.is_ascii_digit() || *b == b'.')
            .count();
        let (num, tail) = after.split_at_checked(n).unwrap_or_default();
        let tail = tail.strip_prefix(' ').unwrap_or(tail);
        if n > 0 && tail.starts_with("ms") {
            return ucode::parse_number(num);
        }
        rest = after;
    }
    None
}

/// The IPv4 default gateway from `/proc/net/route`.
pub fn gateway(route: &str) -> Option<String> {
    route.split('\n').find_map(|line| {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() > 7
            && f.get(1) == Some(&"00000000")
            && f.get(7) == Some(&"00000000")
            && f.get(2) != Some(&"00000000")
        {
            f.get(2).map(|h| v4_addr(h))
        } else {
            None
        }
    })
}

/// ucode's `hex()` of two characters, 0 for what isn't hex (`%d` of NaN).
fn hex_byte(h: &str, at: usize) -> u32 {
    h.get(at..at.saturating_add(2))
        .and_then(|b| u32::from_str_radix(b, 16).ok())
        .unwrap_or(0)
}

/// A little-endian hex IPv4 address (`/proc/net/route`, `/proc/net/udp`).
pub fn v4_addr(h: &str) -> String {
    format!(
        "{}.{}.{}.{}",
        hex_byte(h, 6),
        hex_byte(h, 4),
        hex_byte(h, 2),
        hex_byte(h, 0)
    )
}

/// ucode's `int(v * 10 + 0.5) / 10.0`: a time to 0.1 ms.
#[allow(
    clippy::suboptimal_flops,
    reason = "ucode multiplies and adds in two steps: the same rounding"
)]
fn r1(v: &Value) -> Value {
    let t = ((uc::number(Some(v)) * 10.0 + 0.5).trunc()) / 10.0;
    serde_json::Number::from_f64(t).map_or(Value::Null, Value::Number)
}

/// A probe's values over a minute: `[typical (median), worst, lost,
/// rounds]`, times to 0.1 ms; `null` when it wasn't measured.
pub fn minute_stat(values: &[Value]) -> Value {
    if values.is_empty() {
        return Value::Null;
    }
    let mut got: Vec<&Value> = values.iter().filter(|v| !v.is_null()).collect();
    // ucode's sort(): musl's, ties in its order
    uc_sort::sort_by(&mut got, |a, b| ucode::compare(a, b));
    let lost = values.len().saturating_sub(got.len());
    let mid = got.len().saturating_sub(1).checked_div(2).unwrap_or(0);
    match (got.get(mid), got.last()) {
        (Some(m), Some(w)) => json!([r1(m), r1(w), lost, values.len()]),
        _ => json!([null, null, values.len(), values.len()]),
    }
}

/// Minute or quarter stats merged: the median of the typicals, the worst
/// worst, losses and rounds added up (the probe's and the page's
/// `merge()`, alike).
///
/// # Errors
/// A stat that isn't a list or an object throws, as in ucode.
pub fn merge(stats: &[Value]) -> Result<Value, Throw> {
    let stats: Vec<&Value> = stats.iter().filter(|x| !x.is_null()).collect();
    if stats.is_empty() {
        return Ok(Value::Null);
    }
    let mut typ = Vec::new();
    let mut worst = Vec::new();
    let mut lost = json!(0);
    let mut rounds = json!(0);
    for x in &stats {
        let t = ucode::index(x, 0)?;
        if !t.is_null() {
            typ.push(t);
        }
    }
    for x in &stats {
        let w = ucode::index(x, 1)?;
        if !w.is_null() {
            worst.push(w);
        }
    }
    for x in &stats {
        lost = ucode::add(&lost, &ucode::index(x, 2)?);
        rounds = ucode::add(&rounds, &ucode::index(x, 3)?);
    }
    uc_sort::sort_by(&mut typ, ucode::compare);
    let mid = typ.len().saturating_sub(1).checked_div(2).unwrap_or(0);
    Ok(json!([
        typ.get(mid).cloned().unwrap_or(Value::Null),
        if worst.is_empty() {
            Value::Null
        } else {
            ucode::max(&worst)
        },
        lost,
        rounds
    ]))
}

/// ucode's `for (let k, v in x)`: an object's keys and values, an array's
/// indexes and elements, nothing for anything else.
fn entries(x: Option<&Value>) -> Vec<(String, Value)> {
    match x {
        Some(Value::Object(o)) => o.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        Some(Value::Array(a)) => a
            .iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v.clone()))
            .collect(),
        _ => Vec::new(),
    }
}

/// A group of minutes summed up: `first` (the bucket's `i` or the quarter's
/// `t`), `internet`, `dns`, then `gateway`, `routes` and `dns_servers`
/// where any minute had them.
///
/// # Errors
/// A minute or a stat of the wrong type throws, as in ucode.
pub fn summary(first: (&str, Value), ms: &[&Value]) -> Result<Map<String, Value>, Throw> {
    let pick = |name: &str| -> Result<Vec<Value>, Throw> {
        ms.iter()
            .map(|m| Ok(ucode::field(m, name)?.cloned().unwrap_or(Value::Null)))
            .collect()
    };
    let mut b = Map::new();
    drop(b.insert(first.0.to_owned(), first.1));
    drop(b.insert("internet".to_owned(), merge(&pick("internet")?)?));
    drop(b.insert("dns".to_owned(), merge(&pick("dns")?)?));
    let gw = merge(&pick("gateway")?)?;
    if !gw.is_null() {
        drop(b.insert("gateway".to_owned(), gw));
    }
    for name in ["routes", "dns_servers"] {
        let mut by: Map<String, Value> = Map::new();
        for m in ms {
            for (k, v) in entries(ucode::field(m, name)?) {
                if let Value::Array(list) = by.entry(k).or_insert_with(|| json!([])) {
                    list.push(v);
                }
            }
        }
        if !by.is_empty() {
            let mut merged = Map::new();
            for (k, v) in by {
                let list = v.as_array().cloned().unwrap_or_default();
                drop(merged.insert(k, merge(&list)?));
            }
            drop(b.insert(name.to_owned(), Value::Object(merged)));
        }
    }
    Ok(b)
}

/// The minute starting at `t` summed up from its rounds (the probe's
/// samples): `{ t, internet, dns, gateway?, routes?, dns_servers? }`.
pub fn minute_line(t: i64, rounds: &[Value], routes: &[Route], with_gateway: bool) -> Value {
    let pick = |r: &Value, name: &str| r.get(name).cloned().unwrap_or(Value::Null);
    let mut line = Map::new();
    drop(line.insert("t".to_owned(), json!(t)));
    let internet: Vec<Value> = rounds.iter().map(|r| pick(r, "internet")).collect();
    drop(line.insert("internet".to_owned(), minute_stat(&internet)));
    let dns: Vec<Value> = rounds.iter().map(|r| pick(r, "dns")).collect();
    drop(line.insert("dns".to_owned(), minute_stat(&dns)));
    if with_gateway {
        let gw: Vec<Value> = rounds.iter().map(|r| pick(r, "gateway")).collect();
        drop(line.insert("gateway".to_owned(), minute_stat(&gw)));
    }
    let pinged: Vec<&Value> = rounds
        .iter()
        .filter(|r| r.get("routes").is_some_and(|x| !x.is_null()))
        .collect();
    if !pinged.is_empty() {
        let mut by = Map::new();
        for rt in routes {
            let v: Vec<Value> = pinged
                .iter()
                .map(|r| {
                    r.get("routes")
                        .and_then(|x| x.get(rt.key))
                        .cloned()
                        .unwrap_or(Value::Null)
                })
                .collect();
            drop(by.insert(rt.key.to_owned(), minute_stat(&v)));
        }
        drop(line.insert("routes".to_owned(), Value::Object(by)));
    }
    // each DNS server over the rounds that asked it
    let mut asked: Map<String, Value> = Map::new();
    for r in rounds {
        for (k, v) in entries(r.get("dns_servers")) {
            if let Value::Array(list) = asked.entry(k).or_insert_with(|| json!([])) {
                list.push(v);
            }
        }
    }
    if !asked.is_empty() {
        let by: Map<String, Value> = asked
            .into_iter()
            .map(|(k, v)| (k, minute_stat(v.as_array().map_or(&[][..], Vec::as_slice))))
            .collect();
        drop(line.insert("dns_servers".to_owned(), Value::Object(by)));
    }
    Value::Object(line)
}

/// A history line as the probe appends it: compact ucode JSON.
pub fn history_line(v: &Value) -> String {
    let mut s = ucjson::to_compact_string(v);
    s.push('\n');
    s
}

/// A day file's name: `YYYY-MM-DD.jsonl` or `YYYY-MM-DD-15m.jsonl` (the
/// probe's `/^[0-9-]{10}(-15m)?\.jsonl$/`).
pub fn is_day_file(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".jsonl") else {
        return false;
    };
    let stem = stem.strip_suffix("-15m").unwrap_or(stem);
    stem.len() == 10 && stem.bytes().all(|b| b.is_ascii_digit() || b == b'-')
}

/// A day file's lines: the whole file as one JSON list, line by line only
/// when that fails (a line cut short by a power cut), its bad lines left
/// out.
pub fn day_lines(text: &str) -> Vec<Value> {
    let text = text.trim();
    if text.is_empty() {
        return Vec::new();
    }
    let whole = format!("[{}]", text.replace('\n', ","));
    if let Ok(Value::Array(lines)) = serde_json::from_str::<Value>(&whole) {
        return lines;
    }
    text.split('\n')
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

/// `history`'s span and step from its arguments: span 1 h to 8 days (24 h
/// by default), step at least 60 s (120 by default).
pub fn span_step(span: Option<i64>, step: Option<i64>) -> (i64, i64) {
    (
        span.unwrap_or(DAY).clamp(3600, DAY.saturating_mul(8)),
        step.unwrap_or(120).max(60),
    )
}

/// The minute history from `start` to `now` in `step`-second buckets.
///
/// `[{ i, internet, dns, gateway?, routes?, dns_servers? }]`, bucket `i`
/// covering `start + i * step`. `read` gives a day file's lines by its
/// name (`2026-11-29`, `2026-11-29-15m`). Steps of whole quarter hours
/// read the `-15m` files, and the day's minutes the quarters don't cover
/// yet.
///
/// # Errors
/// A day file's last line, a minute or a stat of the wrong type throws,
/// as in ucode.
pub fn history(
    start: i64,
    step: i64,
    now: i64,
    read: &mut impl FnMut(&str) -> Vec<Value>,
) -> Result<Vec<Value>, Throw> {
    let quarters = step.checked_rem(QUARTER) == Some(0);
    let mut groups: BTreeMap<i128, Vec<Value>> = BTreeMap::new();
    let mut day = start.saturating_sub(start.checked_rem(DAY).unwrap_or(0));
    while day <= now {
        let name = tz::day_name(day);
        let mut lines = read(&if quarters {
            format!("{name}-15m")
        } else {
            name.clone()
        });
        let covered = match lines.last() {
            Some(last) => ucode::add(
                ucode::field(last, "t")?.unwrap_or(&Value::Null),
                &json!(QUARTER),
            ),
            None => json!(day),
        };
        if quarters && ucode::greater(&json!(day.saturating_add(DAY).min(now)), &covered) {
            let minutes = read(&name);
            lines.extend(minutes.into_iter().filter(|m| {
                ucode::greater_or_equal(uc::prop(Some(m), "t").unwrap_or(&Value::Null), &covered)
            }));
        }
        for m in lines {
            let Some(t) = uc::prop(Some(&m), "t").and_then(ucode::whole) else {
                continue;
            };
            if t < i128::from(start) {
                continue;
            }
            let i = t
                .saturating_sub(i128::from(start))
                .checked_div(i128::from(step))
                .unwrap_or(0);
            groups.entry(i).or_default().push(m);
        }
        let Some(next_day) = day.checked_add(DAY) else {
            break;
        };
        day = next_day;
    }
    groups
        .into_iter()
        .map(|(i, ms)| {
            let refs: Vec<&Value> = ms.iter().collect();
            summary(("i", ucode::int_json(i)), &refs).map(Value::Object)
        })
        .collect()
}

/// The samples newer than `since` (`filter(samples, (x) => x.t > since)`):
/// `null` when what's stored isn't a list.
///
/// # Errors
/// A sample that isn't an object or a list throws, as in ucode.
pub fn newer(samples: Option<&Value>, since: i64) -> Result<Value, Throw> {
    match samples {
        None | Some(Value::Null) => Ok(json!([])),
        Some(Value::Array(list)) => {
            let since = json!(since);
            let mut out = Vec::new();
            for x in list {
                if ucode::greater(ucode::field(x, "t")?.unwrap_or(&Value::Null), &since) {
                    out.push(x.clone());
                }
            }
            Ok(Value::Array(out))
        }
        Some(_) => Ok(Value::Null),
    }
}

/// The day files older than `days` before `t`, among `names` (the day
/// `days` ago stays, so a full `days` × 24 h are always there).
pub fn expired_days(names: &[String], t: i64, days: i64) -> Vec<String> {
    let oldest = tz::day_name(t.saturating_sub(days.saturating_mul(DAY)));
    names
        .iter()
        .filter(|f| is_day_file(f) && f.get(..10).is_some_and(|d| d < oldest.as_str()))
        .cloned()
        .collect()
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
    use milkflint_sys::uci::Package;
    use proptest::prelude::*;

    fn section(text: &str) -> Package {
        Package::parse("milkflint", text).unwrap()
    }

    #[test]
    fn settings_as_the_probe_reads_them() {
        let d = Settings::from_section(None);
        assert_eq!(d.interval, 5);
        assert_eq!(d.history_days, 7);
        assert_eq!(d.ping_target, json!("1.1.1.1"));
        assert_eq!(d.routes.len(), 3);
        assert_eq!(d.keep(), 720);
        let p = section(
            "config netquality 'netquality'\n\toption interval '1'\n\toption history_days '40'\n\toption routes '0'\n\tlist ping_target 'a'\n",
        );
        let s = Settings::from_section(p.section("netquality"));
        assert_eq!((s.interval, s.history_days), (5, 7));
        assert_eq!(s.routes, Vec::new());
        assert_eq!(s.ping_target, json!(["a"]));
        let p = section(
            "config netquality 'netquality'\n\toption interval '300x'\n\toption history_days '0'\n\toption route_eu 'example.net'\n",
        );
        let s = Settings::from_section(p.section("netquality"));
        assert_eq!((s.interval, s.history_days), (300, 0));
        assert_eq!(s.routes[1].host, json!("example.net"));
        assert_eq!(s.keep(), 12);
    }

    #[test]
    fn ping_output() {
        let busybox = "PING 1.1.1.1 (1.1.1.1): 56 data bytes\n64 bytes from 1.1.1.1: seq=0 ttl=64 time=9.930 ms\n";
        assert_eq!(ping_time(busybox), Some(json!(9.93)));
        assert_eq!(ping_time("time=12 ms"), Some(json!(12)));
        assert_eq!(ping_time("time=0.016ms"), Some(json!(0.016)));
        assert_eq!(ping_time("time= 5 ms time=7.5 ms"), Some(json!(7.5)));
        assert_eq!(ping_time("1 packets transmitted, 0 received"), None);
        assert!(host_ok("1.1.1.1") && host_ok("one.one.one.one") && host_ok("::1"));
        assert!(!host_ok("-f") && !host_ok("a b") && !host_ok("") && !host_ok("$(id)"));
    }

    #[test]
    fn the_gateway() {
        let route = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\neth1\t00000000\t0202000A\t0003\t0\t0\t0\t00000000\t0\t0\t0   \neth1\t0002000A\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\n";
        assert_eq!(gateway(route).as_deref(), Some("10.0.2.2"));
        assert_eq!(
            gateway("eth1\t0002000A\t00000000\t0001\t0\t0\t0\t00FFFFFF"),
            None
        );
        assert_eq!(gateway(""), None);
    }

    #[test]
    fn minute_stats() {
        assert_eq!(minute_stat(&[]), json!(null));
        assert_eq!(
            minute_stat(&[
                json!(9.93),
                json!(null),
                json!(8.37),
                json!(12),
                json!(0.04)
            ]),
            json!([8.4, 12.0, 1, 5])
        );
        assert_eq!(
            minute_stat(&[json!(null), json!(null)]),
            json!([null, null, 2, 2])
        );
        // the lower median of an even count
        assert_eq!(minute_stat(&[json!(1), json!(2)]), json!([1.0, 2.0, 0, 2]));
    }

    #[test]
    fn merges_as_ucode() {
        let m = merge(&[
            json!([8.4, 12.0, 1, 12]),
            json!(null),
            json!([null, null, 12, 12]),
            json!([9.1, 30.5, 0, 12]),
        ])
        .unwrap();
        assert_eq!(m, json!([8.4, 30.5, 13, 36]));
        assert_eq!(merge(&[]).unwrap(), json!(null));
        assert_eq!(merge(&[json!(null)]).unwrap(), json!(null));
        assert_eq!(merge(&[json!(5)]), Err(Throw));
        assert_eq!(merge(&[json!({})]).unwrap(), json!([null, null, 0, 0]));
    }

    #[test]
    fn minute_lines_and_summaries() {
        let routes = Settings::from_section(None).routes;
        let rounds = vec![
            json!({"t": 120, "gateway": 0.5, "internet": 9.0, "dns_servers": {"a": 4.0}, "dns": 4.0, "routes": {"uk": 8.7, "eu": null, "us": 8.0}}),
            json!({"t": 125, "gateway": null, "internet": 10.0, "dns_servers": {"a": 5.0, "b": null}, "dns": 5.0}),
        ];
        let line = minute_line(120, &rounds, &routes, true);
        assert_eq!(
            history_line(&line),
            "{\"t\":120,\"internet\":[9.0,10.0,0,2],\"dns\":[4.0,5.0,0,2],\"gateway\":[0.5,0.5,1,2],\"routes\":{\"uk\":[8.7,8.7,0,1],\"eu\":[null,null,1,1],\"us\":[8.0,8.0,0,1]},\"dns_servers\":{\"a\":[4.0,5.0,0,2],\"b\":[null,null,1,1]}}\n"
        );
        let no_gw = minute_line(120, &rounds[1..], &routes, false);
        assert!(no_gw.get("gateway").is_none() && no_gw.get("routes").is_none());
        let second = json!({"t": 180, "internet": [8.0, 9.0, 1, 12], "dns": null, "dns_servers": {"b": [1.0, 1.0, 0, 12]}});
        let q = summary(("t", json!(0)), &[&line, &second]).unwrap();
        assert_eq!(
            Value::Object(q),
            json!({"t": 0, "internet": [8.0, 10.0, 1, 14], "dns": [4.0, 5.0, 0, 2], "gateway": [0.5, 0.5, 1, 2],
                "routes": {"uk": [8.7, 8.7, 0, 1], "eu": [null, null, 1, 1], "us": [8.0, 8.0, 0, 1]},
                "dns_servers": {"a": [4.0, 5.0, 0, 2], "b": [1.0, 1.0, 1, 13]}})
        );
        // a field that is a list: its indexes become keys
        let odd = json!({"t": 1, "routes": [[1, 1, 0, 1]], "dns_servers": 5});
        let s = summary(("i", json!(0)), &[&odd]).unwrap();
        assert_eq!(s.get("routes"), Some(&json!({"0": [1, 1, 0, 1]})));
        assert!(s.get("dns_servers").is_none());
    }

    #[test]
    fn day_files() {
        assert!(is_day_file("2026-11-29.jsonl"));
        assert!(is_day_file("2026-11-29-15m.jsonl"));
        assert!(!is_day_file("2026-11-29.json"));
        assert!(!is_day_file("notes.jsonl"));
        assert!(is_day_file("----------.jsonl"));
        let names: Vec<String> = [
            "2026-11-20.jsonl",
            "2026-11-21-15m.jsonl",
            "2026-11-22.jsonl",
            "x.txt",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        // 2026-11-29 minus 7 days: 2026-11-22 stays
        assert_eq!(
            expired_days(&names, 1_795_974_080, 7),
            vec![
                "2026-11-20.jsonl".to_owned(),
                "2026-11-21-15m.jsonl".to_owned()
            ]
        );
        assert_eq!(day_lines(""), Vec::<Value>::new());
        assert_eq!(
            day_lines("{\"t\":1}\n{\"t\":2}\n"),
            vec![json!({"t": 1}), json!({"t": 2})]
        );
        assert_eq!(
            day_lines("{\"t\":1}\n{\"t\":2,\"inter\n{\"t\":3}"),
            vec![json!({"t": 1}), json!({"t": 3})]
        );
    }

    #[test]
    fn history_buckets() {
        let now = 1_795_974_080;
        let (span, step) = span_step(Some(7200), Some(600));
        let start = now - span;
        let day = tz::day_name(now);
        let lines = vec![
            json!({"t": start - 60, "internet": [1, 1, 0, 1], "dns": null}),
            json!({"t": start + 10, "internet": [5.0, 6.0, 0, 12], "dns": [1.0, 2.0, 0, 12], "gateway": [0.1, 0.2, 0, 12]}),
            json!({"t": "x"}),
            json!(5),
            json!({"t": start + 70, "internet": [3.0, 9.0, 1, 12], "dns": [1.0, 1.0, 0, 12]}),
            json!({"t": start + 1300, "internet": null, "dns": null, "routes": {"uk": [8.0, 8.0, 0, 1]}}),
        ];
        let mut read = |name: &str| {
            if name == day {
                lines.clone()
            } else {
                Vec::new()
            }
        };
        let b = history(start, step, now, &mut read).unwrap();
        assert_eq!(
            Value::Array(b),
            json!([
                {"i": 0, "internet": [3.0, 9.0, 1, 24], "dns": [1.0, 2.0, 0, 24], "gateway": [0.1, 0.2, 0, 12]},
                {"i": 2, "internet": null, "dns": null, "routes": {"uk": [8.0, 8.0, 0, 1]}}
            ])
        );
        // a last line that's a number throws (`lines[-1].t`)
        let mut bad = |_: &str| vec![json!(5)];
        assert_eq!(history(start, step, now, &mut bad), Err(Throw));
        assert_eq!(span_step(None, None), (86_400, 120));
        assert_eq!(span_step(Some(1), Some(-5)), (3600, 60));
        assert_eq!(
            span_step(Some(i64::MAX), Some(i64::MAX)),
            (691_200, i64::MAX)
        );
    }

    #[test]
    fn quarters_and_the_minutes_after_them() {
        let now = 1_795_974_080;
        let start = now - 3600 * 3;
        let day = tz::day_name(now);
        let q0 = now - now % 900 - 1800;
        let quarters = vec![json!({"t": q0, "internet": [1.0, 2.0, 0, 180], "dns": null})];
        let minutes = vec![
            json!({"t": q0 + 60, "internet": [9.0, 9.0, 0, 12], "dns": null}),
            json!({"t": q0 + 900, "internet": [4.0, 5.0, 0, 12], "dns": null}),
        ];
        let mut read = |name: &str| {
            if name == format!("{day}-15m") {
                quarters.clone()
            } else if name == day {
                minutes.clone()
            } else {
                Vec::new()
            }
        };
        let b = history(start, 900, now, &mut read).unwrap();
        let total: Vec<Value> = b.iter().map(|x| x["internet"][3].clone()).collect();
        assert_eq!(total, vec![json!(180), json!(12)]);
    }

    #[test]
    fn samples_since() {
        let s = json!([{"t": 5}, {"t": 10}, {"t": null}, [1], {"t": "11"}]);
        assert_eq!(newer(Some(&s), 9).unwrap(), json!([{"t": 10}, {"t": "11"}]));
        assert_eq!(
            newer(Some(&s), -1).unwrap().as_array().map(Vec::len),
            Some(5)
        );
        assert_eq!(newer(None, 0).unwrap(), json!([]));
        assert_eq!(newer(Some(&json!({})), 0).unwrap(), json!(null));
        assert_eq!(newer(Some(&json!(["x"])), 0), Err(Throw));
        assert_eq!(newer(Some(&json!([null])), 0), Err(Throw));
    }

    proptest! {
        #[test]
        fn untrusted_text_never_panics(s in ".{0,200}") {
            let _ = ping_time(&s);
            let _ = gateway(&s);
            let _ = is_day_file(&s);
            for line in day_lines(&s) {
                let _ = merge(std::slice::from_ref(&line));
                let _ = summary(("i", json!(0)), &[&line]);
            }
        }
    }
}
