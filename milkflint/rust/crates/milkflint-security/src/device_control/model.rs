//! Pure logic for Device control: state parsing/pruning, fw4 rule
//! interpretation, schedule evaluation, nftables transaction builders, and
//! nlbwmon daily totals.
//!
//! As `bin/device-control.uc` did: maps keep insertion order (the state
//! file, the sets' fill order and `status` list devices as they were added,
//! the nlbwmon totals and "last seen" as they came), list options read as
//! fw4 reads them (`as_list`), and rule times are ucode numbers (a negative
//! or fractional time is kept, as ucode kept it). One deliberate
//! difference: a hand-edited state file's time that isn't a whole number
//! (or is past `i64`) is dropped, where ucode kept it and wrote it back.

use std::collections::HashSet;
use std::io;

use indexmap::IndexMap;
use milkflint_core::uc::{self, Num};
use milkflint_sys::nft::{Element, SetDelta, SetUpdate, replace_batch, update_batch};
use milkflint_sys::uci::{Package, UciValue};
use serde_json::{Map, Value, json};

pub const STATE_PATH: &str = "/etc/milkflint/device-control.json";
pub const RUN_DIR: &str = "/var/run/milkflint";
pub const LOADED_PATH: &str = "/var/run/milkflint/device-control-offset";
pub const TODAY_PATH: &str = "/var/run/milkflint/device-control-today.json";
pub const CLOCK_PATH: &str = "/var/run/milkflint/device-control-clock.json";
pub const PID_PATH: &str = "/var/run/milkflint/device-control.pid";
pub const PAUSED_SET: &str = "devctl_paused";
pub const EXTRA_SET: &str = "devctl_extra";
pub const MAX_DEVICES: usize = 64;
/// Longest duration a pause or extra time may be set for (a week and a day).
pub const MAX_S: i64 = 8 * 86_400;

const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
const PLAIN_KEYS: [&str; 13] = [
    "name",
    "enabled",
    "src",
    "dest",
    "src_mac",
    "proto",
    "target",
    "family",
    "log",
    "start_time",
    "stop_time",
    "weekdays",
    "ipset",
];

/// Lower-case colon-separated 6-byte MAC address (`aa:bb:cc:dd:ee:ff`).
pub fn is_mac(m: &str) -> bool {
    milkflint_core::names::is_mac(m) && !m.bytes().any(|b| b.is_ascii_uppercase())
}

/// Validates and deduplicates a requested MAC list (1..=64 entries, lower case).
pub fn macs_of(values: Option<&[Value]>) -> Option<Vec<String>> {
    let items = values?;
    if items.is_empty() || items.len() > MAX_DEVICES {
        return None;
    }
    let mut out = Vec::with_capacity(items.len());
    for v in items {
        let raw = v.as_str().unwrap_or_default();
        let m = raw.to_ascii_lowercase();
        if !is_mac(&m) {
            return None;
        }
        if !out.contains(&m) {
            out.push(m);
        }
    }
    Some(out)
}

/// Validates a requested `until` timestamp (0 = until resumed, or `now < until <= now + MAX_S`).
pub fn until_of(raw: Option<i64>, now: i64) -> Option<i64> {
    let v = raw?;
    (v == 0 || (v > now && now.checked_add(MAX_S).is_some_and(|max| v <= max))).then_some(v)
}

/// Persisted pause/extra-time state, pruned to still-active entries, in
/// the order the devices were added.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub paused: IndexMap<String, i64>,
    pub extra: IndexMap<String, i64>,
    pub changed: bool,
}

impl State {
    /// Parses state JSON and drops invalid or expired entries.
    pub fn from_json(raw: Option<&Value>, now: i64) -> Self {
        let mut out = Self::default();
        let Some(obj) = raw.and_then(Value::as_object) else {
            return out;
        };
        for (kind, is_paused) in [("paused", true), ("extra", false)] {
            let Some(entries) = obj.get(kind).and_then(Value::as_object) else {
                continue;
            };
            for (k, v) in entries {
                let mac = k.to_ascii_lowercase();
                let until = until_value(v);
                match until {
                    Some(u) if is_mac(&mac) && u >= 0 => {
                        let keep = if u == 0 { is_paused } else { u > now };
                        if keep {
                            let target = if is_paused {
                                &mut out.paused
                            } else {
                                &mut out.extra
                            };
                            let _ = target.insert(mac, u);
                        } else {
                            out.changed = true;
                        }
                    }
                    _ => out.changed = true,
                }
            }
        }
        out
    }

    /// Serializes `{ "paused": {...}, "extra": {...} }` as JSON.
    pub fn to_json(&self) -> Value {
        json!({
            "paused": map_to_value(&self.paused),
            "extra": map_to_value(&self.extra),
        })
    }
}

/// A double that is a whole number in `i64`'s range, as one.
fn whole(f: f64) -> Option<i64> {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "checked finite, whole and in range before converting"
    )]
    (f.is_finite() && f.fract() == 0.0 && f >= i64::MIN as f64 && f < i64::MAX as f64)
        .then_some(f as i64)
}

/// ucode's `+until` on a state file's value: `null` and `false` are 0,
/// `true` 1, text is read as a number. `None` for NaN and (deliberately)
/// for anything that isn't a whole number.
fn until_value(v: &Value) -> Option<i64> {
    match v {
        Value::Null => Some(0),
        Value::Bool(b) => Some(i64::from(*b)),
        Value::Number(n) => n.as_i64().or_else(|| whole(n.as_f64()?)),
        Value::String(s) => match uc::to_number(s) {
            Num::Int(i) => Some(i),
            Num::Double(f) => whole(f),
            Num::UInt(_) | Num::NaN => None,
        },
        Value::Array(_) | Value::Object(_) => None,
    }
}

/// An `i64` time as the double ucode compares it as (exact below 2^53).
#[allow(
    clippy::cast_precision_loss,
    reason = "Unix times and seconds of the day are far below 2^53"
)]
pub const fn as_f64(t: i64) -> f64 {
    t as f64
}

/// ucode's `v == true`: compared as numbers unless both are strings or
/// both arrays/objects, so `1` and `"1"` are true too.
#[allow(clippy::float_cmp, reason = "ucode compares the numbers exactly")]
pub fn loosely_true(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() == Some(1.0),
        Value::String(s) => uc::to_number(s).as_f64() == 1.0,
        Value::Null | Value::Array(_) | Value::Object(_) => false,
    }
}

pub fn map_to_value(m: &IndexMap<String, i64>) -> Value {
    let mut obj = Map::with_capacity(m.len());
    for (k, v) in m {
        drop(obj.insert(k.clone(), Value::from(*v)));
    }
    Value::Object(obj)
}

/// Parses a colon-separated 6-byte MAC address into its raw wire octets.
pub fn parse_mac_bytes(mac: &str) -> Option<[u8; 6]> {
    let mut parts = mac.split(':');
    let mut out = [0_u8; 6];
    for slot in &mut out {
        let part = parts.next()?;
        if part.len() != 2 || !part.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        *slot = u8::from_str_radix(part, 16).ok()?;
    }
    parts.next().is_none().then_some(out)
}

fn timeout_ms(until: i64, now: i64) -> Option<u64> {
    if until == 0 {
        None
    } else {
        let left_s = u64::try_from(until.saturating_sub(now).max(1)).unwrap_or(1);
        Some(left_s.saturating_mul(1000))
    }
}

/// Encodes an atomic `NETLINK_NETFILTER` batch that flushes and repopulates
/// both `fw4` Device control MAC sets from `st`.
///
/// # Errors
/// Invalid MAC or netlink encoding error.
pub fn nft_fill_batch(st: &State, now: i64) -> io::Result<(Vec<u8>, u32)> {
    let mut paused_keys = Vec::with_capacity(st.paused.len());
    for (mac, &until) in &st.paused {
        let Some(bytes) = parse_mac_bytes(mac) else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid MAC"));
        };
        paused_keys.push((bytes, timeout_ms(until, now)));
    }
    let mut extra_keys = Vec::with_capacity(st.extra.len());
    for (mac, &until) in &st.extra {
        let Some(bytes) = parse_mac_bytes(mac) else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid MAC"));
        };
        extra_keys.push((bytes, timeout_ms(until, now)));
    }
    let paused_elems: Vec<Element<'_>> = paused_keys
        .iter()
        .map(|(k, ms)| Element {
            key: k.as_slice(),
            timeout_ms: *ms,
        })
        .collect();
    let extra_elems: Vec<Element<'_>> = extra_keys
        .iter()
        .map(|(k, ms)| Element {
            key: k.as_slice(),
            timeout_ms: *ms,
        })
        .collect();
    replace_batch(
        "fw4",
        &[
            SetUpdate {
                set: PAUSED_SET,
                elements: &paused_elems,
            },
            SetUpdate {
                set: EXTRA_SET,
                elements: &extra_elems,
            },
        ],
    )
}

/// Encodes an atomic `NETLINK_NETFILTER` batch that updates `macs` in both
/// `fw4` Device control sets.
///
/// Destroys any prior entries for `macs` and inserts any active ones. Returns
/// `Ok(None)` when `macs` is empty.
///
/// # Errors
/// Invalid MAC or netlink encoding error.
pub fn nft_put_batch(st: &State, macs: &[String], now: i64) -> io::Result<Option<(Vec<u8>, u32)>> {
    if macs.is_empty() {
        return Ok(None);
    }
    let mut destroy_buf = Vec::with_capacity(macs.len());
    let mut add_paused_buf = Vec::new();
    let mut add_extra_buf = Vec::new();
    for mac in macs {
        let Some(bytes) = parse_mac_bytes(mac) else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid MAC"));
        };
        destroy_buf.push(bytes);
        if let Some(&until) = st.paused.get(mac) {
            add_paused_buf.push((bytes, timeout_ms(until, now)));
        }
        if let Some(&until) = st.extra.get(mac) {
            add_extra_buf.push((bytes, timeout_ms(until, now)));
        }
    }
    let destroy_keys: Vec<&[u8]> = destroy_buf.iter().map(<[u8; 6]>::as_slice).collect();
    let add_paused: Vec<Element<'_>> = add_paused_buf
        .iter()
        .map(|(k, ms)| Element {
            key: k.as_slice(),
            timeout_ms: *ms,
        })
        .collect();
    let add_extra: Vec<Element<'_>> = add_extra_buf
        .iter()
        .map(|(k, ms)| Element {
            key: k.as_slice(),
            timeout_ms: *ms,
        })
        .collect();
    update_batch(
        "fw4",
        &[
            SetDelta {
                set: PAUSED_SET,
                destroy: &destroy_keys,
                add: &add_paused,
            },
            SetDelta {
                set: EXTRA_SET,
                destroy: &destroy_keys,
                add: &add_extra,
            },
        ],
    )
}

// ---- fw4 schedule rules ----

/// A firewall rule that blocks particular devices from reaching the internet.
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceRule {
    pub macs: Vec<String>,
    /// Seconds of the day, as ucode computed them (it may be negative or
    /// have a fraction, for a time fw4 itself wouldn't take).
    pub start: Option<f64>,
    pub stop: Option<f64>,
    pub days: Option<Vec<usize>>,
    pub invert: bool,
    pub exempt: bool,
}

/// device-control.uc's `as_list`.
///
/// A list as it is; text split at runs of spaces and tabs once trimmed
/// (`[""]` for text that is only blanks, as ucode's `split` gives);
/// nothing for no value or empty text.
pub fn as_list(v: Option<&UciValue>) -> Vec<String> {
    match v {
        None => Vec::new(),
        Some(UciValue::List(items)) => items.clone(),
        Some(UciValue::Single(s)) if s.is_empty() => Vec::new(),
        Some(UciValue::Single(s)) => {
            let t = uc::trim(s);
            if t.is_empty() {
                return vec![String::new()];
            }
            t.split([' ', '\t'])
                .filter(|w| !w.is_empty())
                .map(str::to_owned)
                .collect()
        }
    }
}

/// fw4's `H[:M[:S]]` as seconds of the day, as device-control.uc read it.
///
/// Each part a ucode number (empty is 0), none NaN, hours at most 23 and
/// minutes and seconds at most 59. Not checked below: `-1` is -3600 and
/// `1.5` 5400, as in ucode.
pub fn parse_seconds(v: Option<&str>) -> Option<f64> {
    let parts: Vec<&str> = uc::trim(v?).split(':').collect();
    if parts.len() > 3 {
        return None;
    }
    let part = |i: usize| parts.get(i).map_or(0.0, |p| uc::to_number(p).as_f64());
    let (h, m, s) = (part(0), part(1), part(2));
    if h.is_nan() || m.is_nan() || s.is_nan() || h > 23.0 || m > 59.0 || s > 59.0 {
        return None;
    }
    Some(h.mul_add(3600.0, m.mul_add(60.0, s)))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Weekdays {
    None,
    Bad,
    Set { days: Vec<usize>, invert: bool },
}

fn parse_weekdays(v: Option<&UciValue>) -> Weekdays {
    let mut list = as_list(v);
    if list.is_empty() {
        return Weekdays::None;
    }
    let mut invert = false;
    if let Some(first) = list.first_mut()
        && let Some(stripped) = first.strip_prefix('!')
    {
        invert = true;
        *first = stripped.to_owned();
    }
    let mut days = Vec::new();
    for d in list {
        if d.is_empty() {
            continue;
        }
        let lc = d.to_ascii_lowercase();
        let prefix = lc.get(..3).unwrap_or(lc.as_str());
        let Some(idx) = DAYS.iter().position(|name| *name == prefix) else {
            return Weekdays::Bad;
        };
        days.push(idx);
    }
    Weekdays::Set { days, invert }
}

fn internet_zones(firewall: &Package) -> HashSet<String> {
    let mut out = HashSet::new();
    for (_, z) in firewall.of_type("zone") {
        // a zone without a name is ucode's key "null"; a list as a name is
        // no key a rule's dest could name
        let name = match z.get("name") {
            None => "null",
            Some(UciValue::Single(s)) => s.as_str(),
            Some(UciValue::List(_)) => continue,
        };
        let nets = as_list(z.get("network"));
        if name == "wan" || nets.iter().any(|n| n == "wan" || n == "wan6") {
            let _ = out.insert(name.to_owned());
        }
    }
    out
}

/// Extracts Device control rules from `/etc/config/firewall`.
pub fn device_rules(firewall: Option<&Package>) -> Vec<DeviceRule> {
    let Some(fw) = firewall else {
        return Vec::new();
    };
    let wan = internet_zones(fw);
    let mut out = Vec::new();
    let extra_exempt = format!("!{EXTRA_SET}");
    for (_, r) in fw.of_type("rule") {
        if r.get("enabled").and_then(UciValue::as_str) == Some("0") {
            continue;
        }
        let target = r
            .get("target")
            .and_then(UciValue::as_str)
            .unwrap_or_default();
        if !target.eq_ignore_ascii_case("REJECT") && !target.eq_ignore_ascii_case("DROP") {
            continue;
        }
        // to the internet zone, or to any zone: only that covers a device
        // sent through a VPN tunnel, and it's how Device control writes them
        let dest = r.get("dest").and_then(UciValue::as_str).unwrap_or_default();
        if dest != "*" && !wan.contains(dest) {
            continue;
        }
        let macs: Vec<String> = as_list(r.get("src_mac"))
            .into_iter()
            .map(|m| m.to_ascii_lowercase())
            .collect();
        if macs.is_empty() {
            continue;
        }
        if r.options
            .iter()
            .any(|(k, _)| !k.starts_with('.') && !PLAIN_KEYS.contains(&k.as_str()))
        {
            continue;
        }
        let proto: Vec<String> = as_list(r.get("proto"))
            .into_iter()
            .map(|p| p.to_ascii_lowercase())
            .collect();
        if !proto
            .iter()
            .any(|p| matches!(p.as_str(), "all" | "any" | "*"))
        {
            continue;
        }
        // any other ipset (or a list of them) isn't one of the page's rules
        let ipset = r.get("ipset");
        let exempt = ipset.and_then(UciValue::as_str) == Some(extra_exempt.as_str());
        if ipset.is_some() && !exempt {
            continue;
        }
        let (days, invert) = match parse_weekdays(r.get("weekdays")) {
            Weekdays::Bad => continue,
            Weekdays::None => (None, false),
            Weekdays::Set { days, invert } => (Some(days), invert),
        };
        out.push(DeviceRule {
            macs,
            start: parse_seconds(r.get("start_time").and_then(UciValue::as_str)),
            stop: parse_seconds(r.get("stop_time").and_then(UciValue::as_str)),
            days,
            invert,
            exempt,
        });
    }
    out
}

/// Local day (0 = Monday .. 6 = Sunday), second of the day, and Unix timestamp
/// of local midnight for Unix time `t` at UTC offset `off` seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalDay {
    pub day: usize,
    pub sec: i64,
    pub midnight: i64,
}

pub fn local_day(t: i64, off: i64) -> LocalDay {
    let l = t.saturating_add(off);
    let sec = l.rem_euclid(86_400);
    let days_since_epoch = l.div_euclid(86_400);
    let day_num = days_since_epoch.saturating_add(3).rem_euclid(7);
    let day = usize::try_from(day_num).unwrap_or(0);
    LocalDay {
        day,
        sec,
        midnight: t.saturating_sub(sec),
    }
}

fn rule_blocks(r: &DeviceRule, day: usize, sec: f64) -> bool {
    match (r.start, r.stop) {
        (Some(start), Some(stop)) => {
            let outside = if start <= stop {
                sec < start || sec > stop
            } else {
                sec <= start && sec >= stop
            };
            if outside {
                return false;
            }
        }
        (Some(start), None) if sec < start => return false,
        (None, Some(stop)) if sec > stop => return false,
        _ => {}
    }
    let Some(days) = &r.days else {
        return true;
    };
    let on = days.contains(&day);
    if r.invert { !on } else { on }
}

/// Whether `mac` is currently blocked at Unix time `t` with UTC offset `off`.
pub fn is_blocked(mac: &str, rules: &[DeviceRule], st: &State, t: i64, off: i64) -> bool {
    if let Some(&p) = st.paused.get(mac)
        && (p == 0 || p > t)
    {
        return true;
    }
    let extra = st.extra.get(mac).is_some_and(|&e| e > t);
    let l = local_day(t, off);
    rules.iter().any(|r| {
        r.macs.iter().any(|m| m == mac)
            && !(r.exempt && extra)
            && rule_blocks(r, l.day, as_f64(l.sec))
    })
}

/// Next Unix time after `now` where any rule, pause, extra time, or local
/// midnight could change blocking state (a double, as a rule's time may
/// have a fraction).
pub fn next_edge(rules: &[DeviceRule], st: &State, now: i64, off: i64) -> f64 {
    let l = local_day(now, off);
    let now = as_f64(now);
    let mut best = as_f64(l.midnight.saturating_add(86_400));
    let mut take = |t: f64| {
        if t > now && t < best {
            best = t;
        }
    };
    for k in [0_i64, 1_i64] {
        let day = as_f64(l.midnight.saturating_add(k.saturating_mul(86_400)));
        for r in rules {
            for edge in [r.start, r.stop].into_iter().flatten() {
                take(day + edge);
                take(day + edge + 1.0);
            }
        }
    }
    for &until in st.paused.values() {
        if until > 0 {
            take(as_f64(until));
        }
    }
    for &until in st.extra.values() {
        take(as_f64(until));
    }
    best
}

/// `YYYY-MM-DD` for UTC time `unix + off` (Howard Hinnant's civil-from-days algorithm).
pub fn date_of(unix: i64, off: i64) -> String {
    let days = unix
        .saturating_add(off)
        .div_euclid(86_400)
        .saturating_add(719_468);
    let era = days.div_euclid(146_097);
    let doe = days.rem_euclid(146_097);
    let yoe = (doe
        .saturating_sub(doe / 1460)
        .saturating_add(doe / 36_524)
        .saturating_sub(doe / 146_096))
        / 365;
    let base_year = yoe.saturating_add(era.saturating_mul(400));
    let doy = doe.saturating_sub(
        yoe.saturating_mul(365)
            .saturating_add(yoe / 4)
            .saturating_sub(yoe / 100),
    );
    let mp = (doy.saturating_mul(5).saturating_add(2)) / 153;
    let mday = doy
        .saturating_sub((mp.saturating_mul(153).saturating_add(2)) / 5)
        .saturating_add(1);
    let month = if mp < 10 {
        mp.saturating_add(3)
    } else {
        mp.saturating_sub(9)
    };
    let year = if month <= 2 {
        base_year.saturating_add(1)
    } else {
        base_year
    };
    format!("{year:04}-{month:02}-{mday:02}")
}

/// Parses `nlbw -c json -g mac` output into `{ mac: [rx_bytes, tx_bytes] }`,
/// each device where it first came.
pub fn parse_nlbw_totals(raw: &str) -> Option<IndexMap<String, [u64; 2]>> {
    let parsed: Value = serde_json::from_str(raw).ok()?;
    let cols = parsed.get("columns")?.as_array()?;
    let data = parsed.get("data")?.as_array()?;
    let col = |name: &str| cols.iter().position(|c| c.as_str() == Some(name));
    let (cm, crx, ctx) = (col("mac")?, col("rx_bytes")?, col("tx_bytes")?);
    let mut out: IndexMap<String, [u64; 2]> = IndexMap::new();
    for row in data {
        let Some(fields) = row.as_array() else {
            continue;
        };
        let mac = fields
            .get(cm)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !is_mac(&mac) {
            continue;
        }
        let rx = fields.get(crx).and_then(Value::as_u64).unwrap_or(0);
        let tx = fields.get(ctx).and_then(Value::as_u64).unwrap_or(0);
        let entry = out.entry(mac).or_insert([0, 0]);
        entry[0] = entry[0].saturating_add(rx);
        entry[1] = entry[1].saturating_add(tx);
    }
    Some(out)
}

/// Computes `today` field of `milkflint.devicecontrol status` from stored
/// midnight baseline JSON and current nlbwmon totals.
pub fn compute_today(
    baseline: Option<&Value>,
    now_totals: Option<&IndexMap<String, [u64; 2]>>,
) -> Value {
    let Some(base) = baseline else {
        return Value::Null;
    };
    let Some(base_totals) = base.get("totals").and_then(Value::as_object) else {
        return Value::Null;
    };
    let Some(current) = now_totals else {
        return Value::Null;
    };
    let mut devices = Map::new();
    for (mac, v) in current {
        let b = base_totals
            .get(mac)
            .and_then(Value::as_array)
            .map_or([0_u64, 0_u64], |arr| {
                [
                    arr.first().and_then(Value::as_u64).unwrap_or(0),
                    arr.get(1).and_then(Value::as_u64).unwrap_or(0),
                ]
            });
        // monthly counter rolled over since midnight -> all of current is today's
        let diff = if v[0] < b[0] || v[1] < b[1] {
            *v
        } else {
            [v[0].saturating_sub(b[0]), v[1].saturating_sub(b[1])]
        };
        drop(devices.insert(mac.clone(), json!([diff[0], diff[1]])));
    }
    json!({
        "since": base.get("since").cloned().unwrap_or(Value::Null),
        "midnight": base.get("midnight").cloned().unwrap_or(Value::Null),
        "devices": devices,
    })
}

/// Formats `seen` map (`mac -> seconds since last confirmed`) from kernel
/// netlink neighbour entries, each device where it first came.
pub fn seen_from_neighbors<S: std::hash::BuildHasher>(
    neighbors: &[milkflint_sys::netlink::Neighbor],
    ifnames: &std::collections::HashMap<i32, String, S>,
) -> Value {
    let mut out: IndexMap<String, u32> = IndexMap::new();
    for n in neighbors {
        if ifnames.get(&n.ifindex).is_some_and(|d| d == "lo") {
            continue;
        }
        let Some(confirmed) = n.confirmed else {
            continue;
        };
        let Some(mac) = n.lladdr_text() else {
            continue;
        };
        if !is_mac(&mac) || mac == "00:00:00:00:00:00" {
            continue;
        }
        // skip multicast group MACs (first byte odd)
        if n.lladdr
            .as_ref()
            .and_then(|b| b.first())
            .is_some_and(|b| b & 1 != 0)
        {
            continue;
        }
        let ago = confirmed / 100;
        let entry = out.entry(mac).or_insert(ago);
        if ago < *entry {
            *entry = ago;
        }
    }
    let mut obj = Map::with_capacity(out.len());
    for (mac, ago) in out {
        drop(obj.insert(mac, Value::from(ago)));
    }
    Value::Object(obj)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use super::*;

    #[test]
    fn mac_and_until_validation() {
        assert!(is_mac("aa:bb:cc:dd:ee:ff"));
        assert!(!is_mac("AA:BB:CC:DD:EE:FF"));
        assert!(!is_mac("not-a-mac"));
        assert_eq!(
            macs_of(Some(&[
                json!("AA:BB:CC:DD:EE:01"),
                json!("aa:bb:cc:dd:ee:01")
            ])),
            Some(vec!["aa:bb:cc:dd:ee:01".to_owned()])
        );
        assert_eq!(macs_of(Some(&[])), None);
        assert_eq!(until_of(Some(0), 1000), Some(0));
        assert_eq!(until_of(Some(1000), 1000), None);
        assert_eq!(until_of(Some(1001), 1000), Some(1001));
        assert_eq!(until_of(Some(1000 + MAX_S + 1), 1000), None);
        // past INT32_MAX (Y2038) works cleanly
        let y2040 = 2_209_000_000_i64;
        assert_eq!(until_of(Some(y2040 + 3600), y2040), Some(y2040 + 3600));
    }

    #[test]
    fn state_prunes_expired_and_invalid() {
        let raw = json!({
            "paused": { "AA:BB:CC:DD:EE:01": 0, "aa:bb:cc:dd:ee:02": 900, "aa:bb:cc:dd:ee:03": 1200 },
            "extra": { "aa:bb:cc:dd:ee:04": 0, "aa:bb:cc:dd:ee:05": 1500, "bad": 1500 }
        });
        let st = State::from_json(Some(&raw), 1000);
        assert!(st.changed);
        assert_eq!(st.paused.len(), 2);
        assert_eq!(st.paused.get("aa:bb:cc:dd:ee:01"), Some(&0));
        assert_eq!(st.paused.get("aa:bb:cc:dd:ee:03"), Some(&1200));
        assert_eq!(st.extra.len(), 1);
        assert_eq!(st.extra.get("aa:bb:cc:dd:ee:05"), Some(&1500));
    }

    #[test]
    fn overnight_rule_and_extra_exemption() {
        let rule = DeviceRule {
            macs: vec!["aa:bb:cc:dd:ee:01".to_owned()],
            start: parse_seconds(Some("21:00")),
            stop: parse_seconds(Some("07:00")),
            days: None,
            invert: false,
            exempt: true,
        };
        let mut st = State::default();
        // 1970-01-01 22:00 UTC -> blocked
        assert!(is_blocked(
            "aa:bb:cc:dd:ee:01",
            std::slice::from_ref(&rule),
            &st,
            22 * 3600,
            0
        ));
        // 1970-01-01 12:00 UTC -> free
        assert!(!is_blocked(
            "aa:bb:cc:dd:ee:01",
            std::slice::from_ref(&rule),
            &st,
            12 * 3600,
            0
        ));
        // With extra time -> unblocked even at 22:00
        let _ = st.extra.insert("aa:bb:cc:dd:ee:01".to_owned(), 23 * 3600);
        assert!(!is_blocked("aa:bb:cc:dd:ee:01", &[rule], &st, 22 * 3600, 0));
    }

    #[test]
    fn state_keeps_order_and_reads_values_as_ucode() {
        // `+null` and `+false` are 0 (paused until resumed), `+true` 1
        // (long past), text a number; a fraction is dropped on purpose
        let raw: Value = serde_json::from_str(
            r#"{"paused": {"aa:bb:cc:dd:ee:09": 5000, "aa:bb:cc:dd:ee:02": null,
                "aa:bb:cc:dd:ee:03": false, "aa:bb:cc:dd:ee:04": true,
                "aa:bb:cc:dd:ee:05": " 6000 ", "aa:bb:cc:dd:ee:06": 7000.5}}"#,
        )
        .unwrap();
        let st = State::from_json(Some(&raw), 1000);
        assert!(st.changed);
        let keys: Vec<&str> = st.paused.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "aa:bb:cc:dd:ee:09",
                "aa:bb:cc:dd:ee:02",
                "aa:bb:cc:dd:ee:03",
                "aa:bb:cc:dd:ee:05"
            ]
        );
        assert_eq!(st.paused.get("aa:bb:cc:dd:ee:05"), Some(&6000));
        assert_eq!(
            milkflint_core::ucjson::to_string(&st.to_json()),
            r#"{ "paused": { "aa:bb:cc:dd:ee:09": 5000, "aa:bb:cc:dd:ee:02": 0, "aa:bb:cc:dd:ee:03": 0, "aa:bb:cc:dd:ee:05": 6000 }, "extra": { } }"#
        );
    }

    #[test]
    fn lists_and_times_read_as_ucode() {
        let one = |s: &str| UciValue::Single(s.to_owned());
        assert_eq!(as_list(Some(&one(" a \t b  "))), ["a", "b"]);
        assert_eq!(as_list(Some(&one("  "))), [""]);
        assert_eq!(as_list(Some(&one(""))), Vec::<String>::new());
        assert_eq!(parse_seconds(Some("21:30")), Some(77_400.0));
        assert_eq!(parse_seconds(Some(" 7 ")), Some(25_200.0));
        assert_eq!(parse_seconds(Some("")), Some(0.0));
        assert_eq!(parse_seconds(Some("-1")), Some(-3600.0));
        assert_eq!(parse_seconds(Some("1.5")), Some(5400.0));
        assert_eq!(parse_seconds(Some("24")), None);
        assert_eq!(parse_seconds(Some("1:2:3:4")), None);
        assert_eq!(parse_seconds(Some("x")), None);
        assert!(loosely_true(&json!(1)) && loosely_true(&json!("1")) && loosely_true(&json!(true)));
        assert!(!loosely_true(&json!("true")) && !loosely_true(&Value::Null));
    }

    #[test]
    fn rules_as_the_page_writes_them() {
        let fw = Package::parse(
            "firewall",
            "config zone\n\toption name 'wan'\n\tlist network 'wan'\n\
             config rule\n\toption dest '*'\n\toption src_mac 'AA:BB:CC:DD:EE:01'\n\
             \toption proto 'all'\n\toption target 'REJECT'\n\toption ipset '!devctl_extra'\n\
             \toption start_time '21:00'\n\toption weekdays '!Sat Sun'\n\
             config rule\n\toption dest 'wan'\n\toption src_mac 'aa:bb:cc:dd:ee:02'\n\
             \toption proto 'all'\n\toption target 'DROP'\n\tlist ipset '!devctl_extra'\n\
             config rule\n\toption dest 'wan'\n\toption src_mac 'aa:bb:cc:dd:ee:03'\n\
             \toption proto 'tcp'\n\toption target 'DROP'\n",
        )
        .unwrap();
        let rules = device_rules(Some(&fw));
        // the ipset list and the tcp-only rule aren't the page's
        assert_eq!(rules.len(), 1);
        let r = rules.first().unwrap();
        assert_eq!(r.macs, ["aa:bb:cc:dd:ee:01"]);
        assert!(r.exempt && r.invert);
        assert_eq!(r.days, Some(vec![5, 6]));
        assert_eq!((r.start, r.stop), (Some(75_600.0), None));
        // 1970-01-01 was a Thursday: blocked from 21:00, never at weekends
        let st = State::default();
        assert!(is_blocked("aa:bb:cc:dd:ee:01", &rules, &st, 22 * 3600, 0));
        assert!(!is_blocked(
            "aa:bb:cc:dd:ee:01",
            &rules,
            &st,
            2 * 86_400 + 22 * 3600,
            0
        ));
        assert!((next_edge(&rules, &st, 3600, 0) - 75_600.0).abs() < f64::EPSILON);
    }

    #[test]
    fn civil_date_matches_known_dates() {
        assert_eq!(date_of(0, 0), "1970-01-01");
        assert_eq!(date_of(1_700_000_000, 0), "2023-11-14");
        assert_eq!(date_of(1_709_200_000, 0), "2024-02-29");
    }

    #[test]
    fn nlbw_and_today_diff() {
        let raw =
            r#"{"columns":["mac","rx_bytes","tx_bytes"],"data":[["AA:BB:CC:DD:EE:01",500,200]]}"#;
        let totals = parse_nlbw_totals(raw).unwrap();
        let base =
            json!({ "since": 100, "midnight": 0, "totals": { "aa:bb:cc:dd:ee:01": [100, 50] } });
        let out = compute_today(Some(&base), Some(&totals));
        assert_eq!(out["devices"]["aa:bb:cc:dd:ee:01"], json!([400, 150]));
    }

    #[test]
    fn mac_bytes_and_netlink_batches_encode_permanent_and_timed_entries() {
        assert_eq!(
            parse_mac_bytes("aa:bb:cc:dd:ee:01"),
            Some([0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01])
        );
        assert_eq!(
            parse_mac_bytes("AA:BB:CC:DD:EE:FF"),
            Some([0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff])
        );
        for bad in [
            "",
            "aa:bb:cc:dd:ee",
            "aa:bb:cc:dd:ee:01:02",
            "zz:bb:cc:dd:ee:01",
            "a:bb:cc:dd:ee:01",
        ] {
            assert_eq!(parse_mac_bytes(bad), None, "{bad}");
        }

        let mut st = State::default();
        let _ = st.paused.insert("aa:bb:cc:dd:ee:01".to_owned(), 0);
        let _ = st
            .paused
            .insert("aa:bb:cc:dd:ee:02".to_owned(), 1_700_003_600);
        let _ = st
            .extra
            .insert("aa:bb:cc:dd:ee:03".to_owned(), 1_700_000_000); // clamped to 1s

        let (fill, fill_ack) = nft_fill_batch(&st, 1_700_000_000).unwrap();
        assert_eq!(fill_ack, 5); // flush + add for each set, then commit
        assert!(
            fill.windows(6)
                .any(|w| w == [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01])
        );
        assert!(fill.windows(8).any(|w| w == 3_600_000_u64.to_be_bytes()));
        assert!(fill.windows(8).any(|w| w == 1_000_u64.to_be_bytes()));

        assert_eq!(nft_put_batch(&st, &[], 1_700_000_000).unwrap(), None);
        let (put, put_ack) = nft_put_batch(
            &st,
            &[
                "aa:bb:cc:dd:ee:01".to_owned(),
                "aa:bb:cc:dd:ee:03".to_owned(),
            ],
            1_700_000_000,
        )
        .unwrap()
        .unwrap();
        assert_eq!(put_ack, 5); // destroy + add for each set, then commit
        assert!(
            put.windows(6)
                .any(|w| w == [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01])
        );
        assert!(
            put.windows(6)
                .any(|w| w == [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x03])
        );

        // Max 64 devices fits cleanly in one batch.
        let mut max_state = State::default();
        for i in 0..MAX_DEVICES {
            let _ = max_state
                .paused
                .insert(format!("02:00:00:00:00:{i:02x}"), 1_700_003_600);
        }
        let (big, _) = nft_fill_batch(&max_state, 1_700_000_000).unwrap();
        assert!(big.len() < 8192, "len={}", big.len());

        // Invalid MAC in state or argument is rejected cleanly.
        let _ = st.paused.insert("bad-mac".to_owned(), 0);
        assert!(nft_fill_batch(&st, 1_700_000_000).is_err());
        assert!(nft_put_batch(&st, &["bad-mac".to_owned()], 1_700_000_000).is_err());
    }
}
