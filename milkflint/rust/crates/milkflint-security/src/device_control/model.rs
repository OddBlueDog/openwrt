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

use std::collections::{BTreeMap, HashSet};
use std::io;

use indexmap::IndexMap;
use milkflint_core::names;
use milkflint_core::uc::{self, Num};
use milkflint_sys::nft::{Element, SetDelta, SetUpdate, replace_batch, update_batch};
use milkflint_sys::tz::day_name;
use milkflint_sys::uci::{Package, Section, UciValue, as_list};
use milkflint_sys::zones;
use serde_json::{Map, Value, json};

use crate::firewall_cut::Family;

pub const STATE_PATH: &str = "/etc/milkflint/device-control.json";
pub const RUN_DIR: &str = "/var/run/milkflint";
pub const LOADED_PATH: &str = "/var/run/milkflint/device-control-offset";
pub const TODAY_PATH: &str = "/var/run/milkflint/device-control-today.json";
pub const CLOCK_PATH: &str = "/var/run/milkflint/device-control-clock.json";
pub const PID_PATH: &str = "/var/run/milkflint/device-control.pid";
pub const PAUSED_SET: &str = "devctl_paused";
pub const EXTRA_SET: &str = "devctl_extra";
/// Devices off the internet for having spent their time limit.
pub const BUDGET_SET: &str = "devctl_over";
/// There once the clock has been set since the router started.
pub const CLOCK_SET_PATH: &str = "/var/run/milkflint/device-control-clock-set";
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
    names::is_mac(m) && !m.bytes().any(|b| b.is_ascii_uppercase())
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

/// Apps blocked or allowed from the card, until it is ended or its time.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Override {
    /// Their ids; none, in an allow, is every app.
    #[serde(default)]
    pub apps: Vec<String>,
    /// Unix time; 0, in a block, is until it is ended.
    #[serde(default)]
    pub until: i64,
}

/// Persisted pause/extra-time state and overrides, pruned to still-active
/// entries, in the order the devices were added.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub paused: IndexMap<String, i64>,
    pub extra: IndexMap<String, i64>,
    /// By the person's section.
    pub block: BTreeMap<String, Override>,
    pub allow: BTreeMap<String, Override>,
    pub changed: bool,
}

impl State {
    /// Parses state JSON and drops invalid or expired entries.
    pub fn from_json(raw: &Value, now: i64) -> Self {
        let mut out = Self::default();
        let entries = |kind: &str| raw.get(kind).and_then(Value::as_object).into_iter();
        for (kind, is_paused, into) in [
            ("paused", true, &mut out.paused),
            ("extra", false, &mut out.extra),
        ] {
            for (k, v) in entries(kind).flatten() {
                let mac = k.to_ascii_lowercase();
                match until_value(v) {
                    Some(u) if is_mac(&mac) && (u > now || (u == 0 && is_paused)) => {
                        let _ = into.insert(mac, u);
                    }
                    _ => out.changed = true,
                }
            }
        }
        for (kind, lasts, into) in [
            ("block_apps", true, &mut out.block),
            ("allow_apps", false, &mut out.allow),
        ] {
            for (target, v) in entries(kind).flatten() {
                match serde_json::from_value::<Override>(v.clone()) {
                    Ok(o) if o.until > now || (lasts && o.until == 0) => {
                        let _ = into.insert(target.clone(), o);
                    }
                    _ => out.changed = true,
                }
            }
        }
        out
    }

    /// What is left of it at `now`.
    #[must_use]
    pub fn at(&self, now: i64) -> Self {
        Self::from_json(&self.to_json(), now)
    }

    /// Serializes `{ "paused": {...}, "extra": {...} }` as JSON, with
    /// `block_apps` and `allow_apps` when there are overrides.
    pub fn to_json(&self) -> Value {
        let mut out = json!({
            "paused": map_to_value(&self.paused),
            "extra": map_to_value(&self.extra),
        });
        // only when there are any: the file is otherwise as it always was
        for (kind, overrides) in [("block_apps", &self.block), ("allow_apps", &self.allow)] {
            if let (false, Some(object)) = (overrides.is_empty(), out.as_object_mut()) {
                let _ = object.insert(kind.to_owned(), json!(overrides));
            }
        }
        out
    }
}

/// A double that is a whole number in `i64`'s range, as one.
pub(super) fn whole(f: f64) -> Option<i64> {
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

fn timeout_ms(until: i64, now: i64) -> Option<u64> {
    if until == 0 {
        None
    } else {
        let left_s = u64::try_from(until.saturating_sub(now).max(1)).unwrap_or(1);
        Some(left_s.saturating_mul(1000))
    }
}

/// A device in a set, and how long it stays (`None`: until it is taken out).
type Key = ([u8; 6], Option<u64>);

fn key(mac: &str, until: i64, now: i64) -> io::Result<Key> {
    let bytes = names::parse_mac(mac)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid MAC"))?;
    Ok((bytes, timeout_ms(until, now)))
}

fn keys<'a>(
    devices: impl IntoIterator<Item = (&'a String, &'a i64)>,
    now: i64,
) -> io::Result<Vec<Key>> {
    let devices = devices.into_iter();
    devices.map(|(mac, until)| key(mac, *until, now)).collect()
}

fn elements(keys: &[Key]) -> Vec<Element<'_>> {
    keys.iter()
        .map(|(mac, timeout_ms)| Element {
            key: mac.as_slice(),
            timeout_ms: *timeout_ms,
        })
        .collect()
}

/// Encodes an atomic `NETLINK_NETFILTER` batch that flushes and repopulates
/// both `fw4` Device control MAC sets from `st`.
///
/// # Errors
/// Invalid MAC or netlink encoding error.
pub fn nft_fill_batch(st: &State, now: i64) -> io::Result<(Vec<u8>, u32)> {
    let (paused, extra) = (keys(&st.paused, now)?, keys(&st.extra, now)?);
    replace_batch(
        "fw4",
        &[
            SetUpdate {
                set: PAUSED_SET,
                elements: &elements(&paused),
            },
            SetUpdate {
                set: EXTRA_SET,
                elements: &elements(&extra),
            },
        ],
    )
}

/// Encodes an atomic `NETLINK_NETFILTER` batch that updates `macs` in both
/// `fw4` Device control sets: any prior entries go, the active ones come.
///
/// # Errors
/// Invalid MAC, none, or netlink encoding error.
pub fn nft_put_batch(st: &State, macs: &[String], now: i64) -> io::Result<(Vec<u8>, u32)> {
    let active = |set: &IndexMap<String, i64>| {
        let of = macs.iter().filter_map(|mac| set.get_key_value(mac));
        keys(of, now)
    };
    let (paused, extra) = (active(&st.paused)?, active(&st.extra)?);
    let all = macs.iter().map(|mac| key(mac, 0, now));
    let all = all.collect::<io::Result<Vec<_>>>()?;
    let destroy: Vec<&[u8]> = all.iter().map(|(mac, _)| mac.as_slice()).collect();
    let batch = update_batch(
        "fw4",
        &[
            SetDelta {
                set: PAUSED_SET,
                destroy: &destroy,
                add: &elements(&paused),
            },
            SetDelta {
                set: EXTRA_SET,
                destroy: &destroy,
                add: &elements(&extra),
            },
        ],
    )?;
    batch.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no devices"))
}

/// Encodes an atomic batch that fills the set of devices out of time with
/// `off`, each until its limit's period ends.
///
/// # Errors
/// Invalid MAC or netlink encoding error.
pub fn nft_budget_batch(off: &BTreeMap<String, i64>, now: i64) -> io::Result<(Vec<u8>, u32)> {
    let soonest = now.saturating_add(1);
    let out = off
        .iter()
        .map(|(mac, until)| key(mac, *until.max(&soonest), now))
        .collect::<io::Result<Vec<_>>>()?;
    replace_batch(
        "fw4",
        &[SetUpdate {
            set: BUDGET_SET,
            elements: &elements(&out),
        }],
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

/// fw4's days, 0 for Monday.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Weekdays {
    /// Not said: every day.
    None,
    Bad,
    Set {
        days: Vec<usize>,
        invert: bool,
    },
}

pub(super) fn parse_weekdays(v: Option<&UciValue>) -> Weekdays {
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

/// Extracts Device control rules from `/etc/config/firewall`.
pub fn device_rules(firewall: Option<&Package>) -> Vec<DeviceRule> {
    let Some(fw) = firewall else {
        return Vec::new();
    };
    let mut names = HashSet::new();
    let mut wan = HashSet::new();
    for z in zones::active(Some(fw)) {
        let Some(name) = z.get_str("name") else {
            continue;
        };
        let _ = names.insert(name);
        if name == "wan"
            || as_list(z.get("network"))
                .iter()
                .any(|n| n == "wan" || n == "wan6")
        {
            let _ = wan.insert(name);
        }
    }
    // fw4 skips a rule naming a zone that isn't active, and one without a
    // source is for what the router itself sends. Treating either as a
    // block would end the device's live connections at each start time.
    fw.of_type("rule")
        .filter(|(_, r)| {
            r.get_str("src")
                .is_some_and(|src| src == "*" || names.contains(src))
        })
        .filter_map(|(_, r)| device_rule(r, &wan))
        .collect()
}

/// `r` as one of the page's, `None` for any other: off, no block, not of
/// particular devices, not of everything, with an option the page's don't
/// have, or one fw4 skips the rule for.
fn device_rule(r: &Section, wan: &HashSet<&str>) -> Option<DeviceRule> {
    let one = |option: &str| r.get(option).and_then(UciValue::as_str);
    let any = |option: &str, of: &[&str]| {
        let mut values = as_list(r.get(option)).into_iter();
        values.any(|v| of.iter().any(|o| v.eq_ignore_ascii_case(o)))
    };
    let target = one("target").unwrap_or_default();
    let blocks = target.eq_ignore_ascii_case("REJECT") || target.eq_ignore_ascii_case("DROP");
    // to the internet zone, or to any zone: only that covers a device
    // sent through a VPN tunnel, and it's how Device control writes them
    let dest = one("dest").unwrap_or_default();
    let macs: Vec<String> = as_list(r.get("src_mac"))
        .into_iter()
        .map(|m| m.to_ascii_lowercase())
        .collect();
    let mut options = r.options.iter().map(|(k, _)| k.as_str());
    let plain = options.all(|k| k.starts_with('.') || PLAIN_KEYS.contains(&k));
    // fw4 takes a list for two of them only
    let list = |k: &str| r.get(k).is_some_and(|v| v.as_str().is_none());
    let single = !PLAIN_KEYS
        .iter()
        .any(|k| list(k) && !matches!(*k, "src_mac" | "proto"));
    let time = |option: &str| match one(option) {
        None => Some(None),
        some => parse_seconds(some).map(Some),
    };
    // any other ipset (or a list of them) isn't one of the page's rules
    let exempt = one("ipset").and_then(|set| set.strip_prefix('!')) == Some(EXTRA_SET);
    let pages = zones::enabled(r)
        && blocks
        && (dest == "*" || wan.contains(dest))
        && !macs.is_empty()
        && plain
        && single
        && Family::of(r).is_some()
        && any("proto", &["all", "any", "*"])
        && (exempt || r.get("ipset").is_none());
    let (days, invert) = match parse_weekdays(r.get("weekdays")) {
        Weekdays::Bad => return None,
        Weekdays::None => (None, false),
        Weekdays::Set { days, invert } => (Some(days), invert),
    };
    let (start, stop) = (time("start_time")?, time("stop_time")?);
    pages.then_some(DeviceRule {
        macs,
        start,
        stop,
        days,
        invert,
        exempt,
    })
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
    // 0 is until it is ended, which is no time to come
    for &until in st.paused.values().chain(st.extra.values()) {
        take(as_f64(until));
    }
    for apps in st.block.values().chain(st.allow.values()) {
        take(as_f64(apps.until));
    }
    best
}

/// `YYYY-MM-DD` for UTC time `unix + off`.
pub fn date_of(unix: i64, off: i64) -> String {
    day_name(unix.saturating_add(off))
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
    for fields in data.iter().filter_map(Value::as_array) {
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
) -> Option<Value> {
    let base = baseline?;
    let base_totals = base.get("totals")?.as_object()?;
    let current = now_totals?;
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
    Some(json!({
        "since": base.get("since"),
        "midnight": base.get("midnight"),
        "devices": Value::Object(devices),
    }))
}

/// Formats `seen` map (`mac -> seconds since last confirmed`) from kernel
/// netlink neighbour entries, each device where it first came.
pub fn seen_from_neighbors<S: std::hash::BuildHasher>(
    neighbors: &[milkflint_sys::netlink::Neighbor],
    ifnames: &std::collections::HashMap<i32, String, S>,
) -> Value {
    let mut out: IndexMap<String, u32> = IndexMap::new();
    let device = |mac: &Vec<u8>| {
        // not a group's address (its first byte is odd), nor none
        mac.len() == 6 && mac.first().is_some_and(|b| b & 1 == 0) && mac.iter().any(|b| *b != 0)
    };
    for n in neighbors {
        let local = ifnames.get(&n.ifindex).is_some_and(|d| d == "lo");
        if let (false, Some(confirmed), Some(mac)) =
            (local, n.confirmed, n.lladdr.as_ref().filter(|m| device(m)))
        {
            let ago = confirmed / 100;
            let entry = out.entry(names::format_mac(mac)).or_insert(ago);
            *entry = ago.min(*entry);
        }
    }
    json!(Map::from_iter(
        out.into_iter().map(|(mac, ago)| (mac, Value::from(ago)))
    ))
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
        let st = State::from_json(&raw, 1000);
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
        let st = State::from_json(&raw, 1000);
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
             config rule\n\toption src '*'\n\toption dest '*'\n\toption src_mac 'AA:BB:CC:DD:EE:01'\n\
             \toption proto 'all'\n\toption target 'REJECT'\n\toption ipset '!devctl_extra'\n\
             \toption start_time '21:00'\n\toption weekdays '!Sat Sun'\n\
             config rule\n\toption src '*'\n\toption dest 'wan'\n\toption src_mac 'aa:bb:cc:dd:ee:02'\n\
             \toption proto 'all'\n\toption target 'DROP'\n\tlist ipset '!devctl_extra'\n\
             config rule\n\toption src '*'\n\toption dest 'wan'\n\toption src_mac 'aa:bb:cc:dd:ee:03'\n\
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
    fn a_block_or_allow_from_the_card_ends_on_time() {
        let until = |until| Override {
            apps: vec!["clips".to_owned()],
            until,
        };
        let mut st = State::default();
        let next = |state: &State| whole(next_edge(&[], state, 3600, 0)).unwrap();
        // until it is ended: no time to look again at but midnight
        let _ = st.block.insert("devctl_kid1".to_owned(), until(0));
        assert_eq!(next(&st), 86_400);
        let _ = st.allow.insert("devctl_kid2".to_owned(), until(3725));
        assert_eq!(next(&st), 3725);
        let _ = st.block.insert("devctl_kid1".to_owned(), until(3661));
        assert_eq!(next(&st), 3661);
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
        let out = compute_today(Some(&base), Some(&totals)).unwrap();
        assert_eq!(out["devices"]["aa:bb:cc:dd:ee:01"], json!([400, 150]));
    }

    #[test]
    fn netlink_batches_encode_permanent_and_timed_entries() {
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

        assert!(nft_put_batch(&st, &[], 1_700_000_000).is_err());
        let (put, put_ack) = nft_put_batch(
            &st,
            &[
                "aa:bb:cc:dd:ee:01".to_owned(),
                "aa:bb:cc:dd:ee:03".to_owned(),
            ],
            1_700_000_000,
        )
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

    #[test]
    fn a_device_stays_online_when_fw4_skips_its_rule_or_zone() {
        let count = |zone: &str, rule: &str| {
            let text = format!(
                "config zone\n option name uplink\n list network wan\n {zone}\n\
                 config zone\n option name lan\n list network lan\n\
                 config zone\n option name old\n option enabled off\n\
                 config rule\n option dest uplink\n option src '*'\n option target REJECT\n\
                 option src_mac 'aa:bb:cc:dd:ee:01'\n option proto all\n {rule}\n"
            );
            device_rules(Some(&Package::parse("firewall", &text).unwrap())).len()
        };
        assert_eq!(count("option masq yes", "option enabled on"), 1);
        for bad in [
            "option enabled false",
            "option enabled off",
            "option enabled no",
            "list enabled 1",
            "option enabled 2",
        ] {
            assert_eq!(count("", bad), 0, "rule: {bad}");
            assert_eq!(count(bad, ""), 0, "zone: {bad}");
        }
        assert_eq!(count("option masq wrong", ""), 0);
        assert_eq!(count("", "option src old"), 0);
        assert_eq!(count("", "option src missing"), 0);
        for good in [
            "option src lan",
            "option family any",
            "option family inet",
            "option start_time 21:00\n option stop_time 7",
            "option weekdays 'mon tue'",
            "list src_mac aa:bb:cc:dd:ee:02",
            "list proto all",
        ] {
            assert_eq!(count("", good), 1, "{good}");
        }
        for bad in [
            "list src '*'",
            "list src lan",
            "list dest uplink",
            "list target REJECT",
            "list name kids",
            "list log 1",
            "list family ipv4",
            "option family both",
            "list start_time 21:00",
            "option start_time 25:00",
            "option stop_time late",
            "list weekdays mon",
        ] {
            assert_eq!(count("", bad), 0, "{bad}");
        }
    }

    /// Firewall rules that aren't the page's: of its shape but for one thing.
    #[test]
    fn rules_of_the_households_own_are_not_the_pages() {
        let base = [
            ("src", "*"),
            ("dest", "wan"),
            ("src_mac", "aa:bb:cc:dd:ee:01"),
            ("proto", "ANY"),
            ("target", "reject"),
        ];
        let rules = |changed: &[(&str, &str)]| {
            let mut text = "config zone\n\toption name 'wan6'\n\tlist network 'wan6'\n\
                            config zone\n\tlist network 'wan'\n\
                            config zone\n\toption name 'lan'\n\tlist network 'lan'\nconfig rule\n"
                .replace("'wan6'\n\tlist", "'wan'\n\tlist");
            let kept = base
                .iter()
                .filter(|(k, _)| !changed.iter().any(|(c, _)| c == k));
            for (k, v) in kept.chain(changed).filter(|(_, v)| !v.is_empty()) {
                text = format!("{text}\toption {k} '{v}'\n");
            }
            device_rules(Some(&Package::parse("firewall", &text).unwrap())).len()
        };
        assert_eq!(rules(&[]), 1);
        assert_eq!(rules(&[("ipset", "!devctl_extra"), ("weekdays", "mon")]), 1);
        for changed in [
            ("enabled", "0"),
            ("target", "ACCEPT"),
            ("target", ""),
            ("dest", "lan"),
            ("dest", ""),
            // what the router itself sends
            ("src", ""),
            ("src_mac", ""),
            ("dest_port", "80"),
            ("proto", "tcp"),
            ("proto", ""),
            ("ipset", "blocked"),
            ("weekdays", "someday"),
        ] {
            assert_eq!(rules(&[changed]), 0, "{changed:?}");
        }
        assert_eq!(device_rules(None), Vec::<DeviceRule>::new());
    }

    #[test]
    fn a_rules_hours_and_days() {
        let rule = |start: Option<f64>, stop: Option<f64>, days: Option<Vec<usize>>| DeviceRule {
            macs: Vec::new(),
            start,
            stop,
            days,
            invert: false,
            exempt: false,
        };
        let (eight, ten) = (Some(28_800.0), Some(36_000.0));
        for (r, sec, blocks) in [
            (rule(eight, ten, None), 28_799.0, false),
            (rule(eight, ten, None), 28_800.0, true),
            (rule(eight, ten, None), 36_001.0, false),
            // over midnight
            (rule(ten, eight, None), 30_000.0, false),
            (rule(ten, eight, None), 10.0, true),
            // from or until a time of the day
            (rule(eight, None, None), 28_799.0, false),
            (rule(eight, None, None), 80_000.0, true),
            (rule(None, eight, None), 28_801.0, false),
            (rule(None, eight, None), 0.0, true),
            (rule(None, None, Some(vec![1])), 0.0, true),
            (rule(None, None, Some(vec![2])), 0.0, false),
        ] {
            assert_eq!(rule_blocks(&r, 1, sec), blocks, "{r:?} {sec}");
        }
        let days = |v: &str| parse_weekdays(Some(&UciValue::Single(v.to_owned())));
        assert_eq!(days("Mon noday"), Weekdays::Bad);
        assert_eq!(
            days("! tuesday"),
            Weekdays::Set {
                days: vec![1],
                invert: true
            }
        );
    }

    #[test]
    fn a_state_edited_by_hand() {
        let raw = json!({
            "paused": { "aa:bb:cc:dd:ee:01": [], "aa:bb:cc:dd:ee:02": "never", "aa:bb:cc:dd:ee:03": -5,
                "aa:bb:cc:dd:ee:04": "5000.5" },
            "block_apps": { "devctl_a": { "apps": ["clips"], "until": 900 }, "devctl_b": 5 },
            "allow_apps": 5,
        });
        let st = State::from_json(&raw, 1000);
        let nothing = State {
            changed: true,
            ..State::default()
        };
        assert_eq!(st, nothing);
        assert!(!loosely_true(&json!([true])));
        let bad = |m: &str| macs_of(Some(&[json!("aa:bb:cc:dd:ee:01"), json!(m)]));
        assert_eq!(bad("printer"), None);
        assert_eq!(macs_of(None), None);
    }

    /// The counter starts again each month: what it has then is all today's.
    #[test]
    fn a_day_the_counters_start_again() {
        let totals = IndexMap::from([
            ("aa:bb:cc:dd:ee:01".to_owned(), [70, 20]),
            ("aa:bb:cc:dd:ee:02".to_owned(), [5, 6]),
        ]);
        let base = json!({ "totals": { "aa:bb:cc:dd:ee:01": [100, 10] } });
        let today = compute_today(Some(&base), Some(&totals)).unwrap();
        assert_eq!(
            today,
            json!({ "since": null, "midnight": null, "devices": {
                "aa:bb:cc:dd:ee:01": [70, 20], "aa:bb:cc:dd:ee:02": [5, 6]
            } })
        );
        assert_eq!(compute_today(None, Some(&totals)), None);
        assert_eq!(
            compute_today(Some(&json!({ "totals": 1 })), Some(&totals)),
            None
        );
        assert_eq!(compute_today(Some(&base), None), None);
    }

    #[test]
    fn when_a_device_was_last_seen() {
        let entry = |ifindex, mac: Option<&[u8]>, confirmed| milkflint_sys::netlink::Neighbor {
            family: 2,
            ifindex,
            state: 2,
            dst: None,
            lladdr: mac.map(<[u8]>::to_vec),
            confirmed,
        };
        let phone: &[u8] = &[2, 0, 0, 0, 0, 1];
        let seen = seen_from_neighbors(
            &[
                entry(3, Some(phone), Some(900)),
                entry(4, Some(phone), Some(500)),
                entry(4, Some(phone), Some(700)),
                // the router itself, one never heard of, a group, no address
                entry(1, Some(phone), Some(0)),
                entry(3, Some(&[2, 0, 0, 0, 0, 2]), None),
                entry(3, Some(&[1, 0, 0x5e, 0, 0, 1]), Some(100)),
                entry(3, Some(&[0; 6]), Some(100)),
                entry(3, None, Some(100)),
            ],
            &std::collections::HashMap::from([(1, "lo".to_owned())]),
        );
        assert_eq!(seen, json!({ "02:00:00:00:00:01": 5 }));
    }
}
