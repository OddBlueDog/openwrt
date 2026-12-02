//! The monitor's state (`/tmp/milkflint-banip/state.json`) and log parser.
//!
//! Tracks banIP's runs (start, stage, each list that failed and why, the end,
//! an error), the drops it logs (counted per five minutes, kept as lines),
//! its log monitor's blocks, and the rules' counters every five minutes.
//!
//! The state is kept as the JSON it's written as, its keys in the order
//! ucode's object had them, so the file is the plugin's byte for byte.

use milkflint_core::uc::{self, Num};
use serde_json::{Map, Value, json};

use super::status::add;
use super::uc::{c_str, get, idiv, num, plus, template, truthy};

/// A slot's length, seconds.
pub const STEP: i64 = 300;
/// Slots kept: a day.
pub const SLOTS: usize = 288;

/// A line for one of the monitor's files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Append {
    /// `drops.tsv`.
    Drop(String),
    /// `events.tsv`.
    Event(String),
}

/// The monitor's state and when it's due to be written.
#[derive(Debug, Clone)]
pub struct Monitor {
    /// The state as it's written.
    pub state: Map<String, Value>,
    /// Changed since written.
    pub dirty: bool,
    /// To be written at once (a run's progress).
    pub urgent: bool,
    /// When it was last written.
    pub saved: i64,
}

fn obj<'a>(m: &'a mut Map<String, Value>, key: &str) -> Option<&'a mut Map<String, Value>> {
    m.get_mut(key).and_then(Value::as_object_mut)
}

/// `t - (t % STEP)`.
const fn slot_of(t: i64) -> i64 {
    t.saturating_sub(t.rem_euclid(STEP))
}

/// `clean(s)`: tabs and line ends as spaces.
fn clean(s: &str) -> String {
    s.chars()
        .map(|c| {
            if matches!(c, '\t' | '\n' | '\r') {
                ' '
            } else {
                c
            }
        })
        .collect()
}

/// A run of characters from `at` that `ok` takes, and where it ends.
fn run(s: &str, at: usize, ok: impl Fn(u8) -> bool) -> (usize, &str) {
    let rest = s.get(at..).unwrap_or_default();
    let n = rest.bytes().take_while(|c| ok(*c)).count();
    (at.saturating_add(n), rest.get(..n).unwrap_or_default())
}

/// `^(.{24}) \[([0-9]+)\.([0-9]+)\] ([a-z0-9]+)\.([a-z]+) ([^:]+): (.*)$`:
/// `logread -t`'s line as (seconds, milliseconds' digits, level, tag,
/// message).
pub fn log_line(line: &str) -> Option<(&str, &str, &str, &str, &str)> {
    let l = c_str(line);
    if l.as_bytes().get(24..26) != Some(b" [") || !l.is_char_boundary(24) {
        return None;
    }
    let (at, secs) = run(l, 26, |c| c.is_ascii_digit());
    if secs.is_empty() || l.as_bytes().get(at) != Some(&b'.') {
        return None;
    }
    let (at, ms) = run(l, at.saturating_add(1), |c| c.is_ascii_digit());
    if ms.is_empty() || l.as_bytes().get(at..at.saturating_add(2)) != Some(b"] ") {
        return None;
    }
    let (at, facility) = run(l, at.saturating_add(2), |c| {
        c.is_ascii_lowercase() || c.is_ascii_digit()
    });
    if facility.is_empty() || l.as_bytes().get(at) != Some(&b'.') {
        return None;
    }
    let (at, level) = run(l, at.saturating_add(1), |c| c.is_ascii_lowercase());
    if level.is_empty() || l.as_bytes().get(at) != Some(&b' ') {
        return None;
    }
    let (at, tag) = run(l, at.saturating_add(1), |c| c != b':');
    if tag.is_empty() || l.as_bytes().get(at..at.saturating_add(2)) != Some(b": ") {
        return None;
    }
    Some((
        secs,
        ms,
        level,
        tag,
        l.get(at.saturating_add(2)..).unwrap_or_default(),
    ))
}

/// `^banIP-[^ ]*\[[0-9]+\]$`: banIP's own tag.
pub fn banip_tag(tag: &str) -> bool {
    let Some(rest) = tag.strip_prefix("banIP-") else {
        return false;
    };
    let Some(body) = rest.strip_suffix(']') else {
        return false;
    };
    let Some(open) = body.rfind('[') else {
        return false;
    };
    let digits = body.get(open.saturating_add(1)..).unwrap_or_default();
    !digits.is_empty()
        && digits.bytes().all(|c| c.is_ascii_digit())
        && !body.get(..open).unwrap_or_default().contains(' ')
}

/// A drop's line: `banIP/<chain>/<policy>[/<set>]: <netfilter's fields>`.
fn drop_parts(msg: &str) -> Option<(&str, &str, Option<&str>, &str)> {
    let m = c_str(msg);
    let mut from = 0;
    while let Some(i) = m.get(from..).and_then(|r| r.find("banIP/")) {
        let start = from.saturating_add(i).saturating_add(6);
        from = from.saturating_add(i).saturating_add(1);
        let (at, chain) = run(m, start, |c| c.is_ascii_lowercase() || c == b'-');
        if chain.is_empty() || m.as_bytes().get(at) != Some(&b'/') {
            continue;
        }
        let (at, policy) = run(m, at.saturating_add(1), |c| c.is_ascii_lowercase());
        if policy.is_empty() {
            continue;
        }
        let (at, set) = if m.as_bytes().get(at) == Some(&b'/') {
            let (end, set) = run(m, at.saturating_add(1), |c| {
                c.is_ascii_alphanumeric() || c == b'_' || c == b'.'
            });
            if set.is_empty() {
                continue;
            }
            (end, Some(set))
        } else {
            (at, None)
        };
        if m.as_bytes().get(at..at.saturating_add(2)) != Some(b": ") {
            continue;
        }
        return Some((
            chain,
            policy,
            set,
            m.get(at.saturating_add(2)..).unwrap_or_default(),
        ));
    }
    None
}

/// `'<x>'` right after `prefix` at the start: the x (one or more of
/// anything but a quote), and the rest after its closing quote.
fn quoted<'a>(msg: &'a str, prefix: &str) -> Option<(&'a str, &'a str)> {
    let rest = msg.strip_prefix(prefix)?;
    let end = rest.find('\'')?;
    if end == 0 {
        return None;
    }
    Some((rest.get(..end)?, rest.get(end.saturating_add(1)..)?))
}

/// `^can't load (initial|split) file .*nfset '([^']+)'`: the set.
fn cant_load(msg: &str) -> Option<&str> {
    let rest = msg
        .strip_prefix("can't load initial file ")
        .or_else(|| msg.strip_prefix("can't load split file "))?;
    // the longest match: the last "nfset '<x>'" there is
    let mut best: Option<&str> = None;
    let mut from = 0;
    while let Some(i) = rest.get(from..).and_then(|r| r.find("nfset '")) {
        let at = from.saturating_add(i);
        if let Some((name, _)) = quoted(rest.get(at..).unwrap_or_default(), "nfset '") {
            best = Some(name);
        }
        from = at.saturating_add(1);
    }
    best
}

/// `^add IP( range)? '([^']+)' \((.*)\) to (blocklist\.v[46])`: whether
/// it's a range, the address, the detail, the set.
fn add_ip(msg: &str) -> Option<(bool, &str, &str, &str)> {
    let rest = msg.strip_prefix("add IP")?;
    let (range, rest) = match rest.strip_prefix(" range") {
        Some(r) if r.starts_with(" '") => (true, r),
        _ => (false, rest),
    };
    let (addr, after) = quoted(rest, " '")?;
    let inner = after.strip_prefix(" (")?;
    // the longest match: the last ") to blocklist.v4|6"
    let mut best: Option<(&str, &str)> = None;
    let mut from = 0;
    while let Some(i) = inner.get(from..).and_then(|r| r.find(") to blocklist.v")) {
        let at = from.saturating_add(i);
        let fam = inner.as_bytes().get(at.saturating_add(16)).copied();
        if matches!(fam, Some(b'4' | b'6')) {
            let set = inner
                .get(at.saturating_add(5)..at.saturating_add(17))
                .unwrap_or_default();
            best = Some((inner.get(..at).unwrap_or_default(), set));
        }
        from = at.saturating_add(1);
    }
    let (detail, set) = best?;
    Some((range, addr, detail, set))
}

impl Monitor {
    /// The state read at the start (`read`: the file's JSON).
    pub fn start(read: Option<Value>, now: i64) -> Self {
        let mut state = match read {
            // `state.version != 1`: ucode compares a string as a number
            Some(Value::Object(o))
                if matches!(o.get("version"), Some(Value::Number(_) | Value::String(_)))
                    && (plus(o.get("version")).as_f64() - 1.0).abs() < f64::EPSILON =>
            {
                o
            }
            _ => {
                let mut o = Map::new();
                drop(o.insert("version".into(), json!(1)));
                drop(o.insert("last_ms".into(), json!(0)));
                o
            }
        };
        drop(state.insert("started".into(), json!(now)));
        let missing = |s: &Map<String, Value>, k: &str| s.get(k).is_none_or(Value::is_null);
        if missing(&state, "series") {
            drop(state.insert(
                "series".into(),
                json!({ "step": STEP, "end": 0, "counted": [], "logged": [], "flood": [] }),
            ));
        }
        if missing(&state, "counters") {
            drop(state.insert("counters".into(), json!({})));
        }
        if missing(&state, "events") {
            drop(state.insert("events".into(), json!({ "autoblocked": 0, "remote": 0 })));
        }
        Self {
            state,
            dirty: true,
            urgent: true,
            saved: 0,
        }
    }

    /// The state's text, as `%J` writes it.
    pub fn text(&self) -> String {
        milkflint_core::ucjson::to_string(&Value::Object(self.state.clone()))
    }

    /// Whether to write it now (and then [`Self::written`]).
    pub const fn due(&self, now: i64) -> bool {
        self.dirty && (self.urgent || now.saturating_sub(self.saved) >= 5)
    }

    /// It was written at `now`.
    pub const fn written(&mut self, now: i64) {
        self.dirty = false;
        self.urgent = false;
        self.saved = now;
    }

    /// `state.<key>`.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.state.get(key)
    }

    fn series_get(&self, key: &str) -> Option<&Value> {
        get(self.state.get("series"), key)
    }

    /// `advance(t)`: the series moved on to `t`'s slot.
    pub fn advance(&mut self, t: i64) {
        let now = slot_of(t);
        let end_v = self.series_get("end").cloned();
        let Some(s) = obj(&mut self.state, "series") else {
            return;
        };
        let end = plus(end_v.as_ref());
        // `s.end == 0` (a string compares as a number)
        let is_zero = matches!(end_v, Some(Value::Number(_) | Value::String(_)))
            && end.as_f64().abs() < f64::MIN_POSITIVE;
        if is_zero {
            drop(s.insert("end".into(), json!(now)));
            for k in ["counted", "logged", "flood"] {
                drop(s.insert(k.into(), json!([0])));
            }
            return;
        }
        #[allow(clippy::cast_precision_loss, reason = "seconds since 1970")]
        let now_f = now as f64;
        if now_f <= end.as_f64() {
            return;
        }
        #[allow(clippy::cast_possible_truncation, reason = "int() of a count of slots")]
        let n = ((now_f - end.as_f64()) / 300.0).trunc() as i64;
        let n = usize::try_from(n).unwrap_or(0).min(SLOTS);
        for k in ["counted", "logged", "flood"] {
            if let Some(Value::Array(a)) = s.get_mut(k) {
                a.extend(std::iter::repeat_n(json!(0), n));
            }
        }
        loop {
            let long = matches!(s.get("counted"), Some(Value::Array(a)) if a.len() > SLOTS);
            if !long {
                break;
            }
            for k in ["counted", "logged", "flood"] {
                if let Some(Value::Array(a)) = s.get_mut(k)
                    && !a.is_empty()
                {
                    drop(a.remove(0));
                }
            }
        }
        drop(s.insert("end".into(), json!(now)));
    }

    /// `count(kind, n, t)`: `n` more in `t`'s slot.
    pub fn count(&mut self, kind: &str, n: &Value, t: i64) {
        self.advance(t);
        let end = plus(self.series_get("end")).as_i64().unwrap_or(0);
        let back = idiv(end.saturating_sub(slot_of(t)), STEP);
        if let Some(Value::Array(a)) = obj(&mut self.state, "series").and_then(|s| s.get_mut(kind))
        {
            let len = i64::try_from(a.len()).unwrap_or(0);
            let i = len.saturating_sub(1).saturating_sub(back);
            if let Some(slot) = usize::try_from(i).ok().and_then(|i| a.get_mut(i)) {
                *slot = num(add(plus(Some(slot)), plus(Some(n))));
            }
        }
        self.dirty = true;
    }

    fn run_mut(&mut self) -> Option<&mut Map<String, Value>> {
        obj(&mut self.state, "run")
    }

    fn stage(&mut self, s: &str) {
        if let Some(r) = self.run_mut() {
            drop(r.insert("stage".into(), json!(s)));
            self.dirty = true;
            self.urgent = true;
        }
    }

    fn result(&mut self, set: &str, what: &Value) {
        if let Some(r) = self.run_mut() {
            if r.get("results").is_none_or(Value::is_null) {
                drop(r.insert("results".into(), json!({})));
            }
            if let Some(Value::Object(res)) = r.get_mut("results") {
                drop(res.insert(set.to_owned(), what.clone()));
            }
            self.dirty = true;
        }
    }

    fn finish(&mut self, t: i64, ok: bool, error: Option<&str>) {
        let mut r = if let Some(Value::Object(o)) = self.state.get("run") {
            o.clone()
        } else {
            let mut o = Map::new();
            drop(o.insert("action".into(), Value::Null));
            drop(o.insert("started".into(), Value::Null));
            o
        };
        drop(r.insert("finished".into(), json!(t)));
        drop(r.insert("ok".into(), json!(ok)));
        if let Some(e) = error.filter(|e| !e.is_empty()) {
            drop(r.insert("error".into(), json!(e)));
        }
        drop(self.state.insert("last".into(), Value::Object(r)));
        drop(self.state.insert("run".into(), Value::Null));
        self.dirty = true;
        self.urgent = true;
        if ok {
            drop(
                self.state
                    .insert("report_due".into(), json!(t.saturating_add(5))),
            );
        }
    }

    fn bump_event(&mut self, key: &str) {
        if let Some(e) = obj(&mut self.state, "events") {
            let v = num(add(plus(e.get(key)), Num::Int(1)));
            drop(e.insert(key.to_owned(), v));
        }
        self.dirty = true;
    }

    fn on_drop(&mut self, t: i64, msg: &str, out: &mut Vec<Append>) {
        let Some((chain, policy, set, fields)) = drop_parts(msg) else {
            return;
        };
        let mut kv: Vec<(&str, &str)> = Vec::new();
        for w in fields.split(' ') {
            if let Some(p) = w.find('=').filter(|p| *p > 0) {
                let k = w.get(..p).unwrap_or_default();
                if !kv.iter().any(|(n, _)| *n == k) {
                    kv.push((k, w.get(p.saturating_add(1)..).unwrap_or_default()));
                }
            }
        }
        let val = |k: &str| kv.iter().find(|(n, _)| *n == k).map(|(_, v)| *v);
        // MAC=<to (6 bytes)>:<from (6 bytes)>:<type (2 bytes)>
        let mac = val("MAC").and_then(|m| {
            let mac_at = |s: &str| {
                s.len() >= 17
                    && s.bytes().take(17).enumerate().all(|(i, c)| {
                        if i % 3 == 2 {
                            c == b':'
                        } else {
                            c.is_ascii_digit() || (b'a'..=b'f').contains(&c)
                        }
                    })
            };
            let m = c_str(m);
            (mac_at(m)
                && m.as_bytes().get(17) == Some(&b':')
                && mac_at(m.get(18..).unwrap_or_default())
                && m.as_bytes().get(35) == Some(&b':'))
            .then(|| m.get(18..35).unwrap_or_default())
        });
        let dir = match chain {
            "inbound" => "in",
            "outbound" => "out",
            _ => "pre",
        };
        let kind = if dir == "pre" {
            uc::substr(chain, 4, None)
        } else {
            String::new()
        };
        let proto = val("PROTO").unwrap_or_default().to_ascii_lowercase();
        let line = [
            t.to_string(),
            dir.to_owned(),
            kind,
            policy.to_owned(),
            clean(set.unwrap_or_default()),
            clean(val("IN").unwrap_or_default()),
            clean(val("OUT").unwrap_or_default()),
            clean(val("SRC").unwrap_or_default()),
            clean(val("DST").unwrap_or_default()),
            clean(&proto),
            clean(val("SPT").or_else(|| val("TYPE")).unwrap_or_default()),
            clean(val("DPT").or_else(|| val("CODE")).unwrap_or_default()),
            mac.unwrap_or_default().to_owned(),
        ]
        .join("\t");
        out.push(Append::Drop(line));
        self.count("logged", &json!(1), t);
    }

    fn on_banip(&mut self, t: i64, level: &str, msg: &str, out: &mut Vec<Append>) {
        let msg_c = c_str(msg);
        if let Some(action) = msg_c
            .strip_prefix("start banIP processing (")
            .map(|r| r.bytes().take_while(u8::is_ascii_lowercase).count())
            .filter(|n| *n > 0)
            .and_then(|n| msg_c.get(24..24usize.saturating_add(n)))
        {
            drop(self.state.insert(
                "run".into(),
                json!({ "action": action, "started": t, "stage": "setup", "results": {} }),
            ));
            self.dirty = true;
            self.urgent = true;
        } else if msg_c.starts_with("start banIP download processes") {
            self.stage("lists");
        } else if msg_c.starts_with("start banIP domain lookup") {
            self.stage("domains");
        } else if msg_c.starts_with("finish banIP processing") {
            self.finish(t, true, None);
        } else if let Some((feed, _)) =
            quoted(msg_c, "download for feed '").filter(|(_, r)| r.starts_with(" failed"))
        {
            let set = feed.split('/').next().unwrap_or_default();
            self.result(set, &json!("download"));
        } else if let Some((feed, _)) =
            quoted(msg_c, "processing for feed '").filter(|(_, r)| r.starts_with(" failed"))
        {
            let was = get(get(self.state.get("run"), "results"), feed)
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or_else(|| json!("failed"));
            self.result(feed, &was);
        } else if let Some((feed, _)) = quoted(msg_c, "skip empty feed '") {
            self.result(feed, &json!("empty"));
        } else if let Some(set) = cant_load(msg_c) {
            self.result(set, &json!("load"));
        } else if let Some((feed, _)) = quoted(msg_c, "skip incomplete feed '") {
            self.result(feed, &json!("incomplete"));
        } else if let Some((feed, _)) = quoted(msg_c, "remove unknown feed '") {
            self.result(feed, &json!("unknown"));
        } else if let Some((feed, _)) =
            quoted(msg_c, "skip feed '").filter(|(_, r)| r.starts_with(" in allowlistonly mode"))
        {
            self.result(feed, &json!("skipped"));
        } else if let Some((feed, _)) =
            quoted(msg_c, "skip feed '").filter(|(_, r)| r.starts_with(", no valid auth-key set"))
        {
            // a list whose address needs a personal key and none is set
            self.result(feed, &json!("nokey"));
        } else if let Some((range, addr, detail, set)) = add_ip(msg_c) {
            let kind = if range { "range" } else { "monitor" };
            out.push(Append::Event(
                [
                    t.to_string(),
                    kind.to_owned(),
                    clean(addr),
                    clean(set),
                    clean(detail),
                ]
                .join("\t"),
            ));
            self.bump_event("autoblocked");
        } else if let Some((addr, _)) = quoted(msg_c, "received a suspicious remote IP '") {
            out.push(Append::Event(
                [
                    t.to_string(),
                    "remote".to_owned(),
                    clean(addr),
                    String::new(),
                    String::new(),
                ]
                .join("\t"),
            ));
            self.bump_event("remote");
        }
        if level == "err" || level == "emerg" {
            if truthy(self.state.get("run")) {
                self.finish(t, false, Some(msg));
            } else {
                drop(
                    self.state
                        .insert("error".into(), json!({ "at": t, "message": msg })),
                );
                self.dirty = true;
            }
        }
        if msg_c.starts_with("start banIP processing") {
            drop(self.state.insert("error".into(), Value::Null));
        }
    }

    /// One line from `logread -f -t -e banIP`: the lines it makes for the
    /// monitor's files.
    pub fn on_line(&mut self, line: &str) -> Vec<Append> {
        let mut out = Vec::new();
        let Some((secs, ms, level, tag, msg)) = log_line(line) else {
            return out;
        };
        let s = uc::to_number(secs);
        let ms_total = add(
            match s {
                Num::Int(i) => i
                    .checked_mul(1000)
                    .map_or(Num::Double(s.as_f64() * 1000.0), Num::Int),
                other => Num::Double(other.as_f64() * 1000.0),
            },
            uc::to_number(ms),
        );
        // the log's buffer again (a restart of the monitor): only what's new
        let last = plus(self.state.get("last_ms"));
        if ms_total.as_f64() <= last.as_f64() {
            return out;
        }
        drop(self.state.insert("last_ms".into(), num(ms_total)));
        let t = s.as_i64().unwrap_or(0);
        if tag == "kernel" && msg.contains("banIP/") {
            self.on_drop(t, msg, &mut out);
        } else if banip_tag(tag) {
            self.on_banip(t, level, msg, &mut out);
        }
        out
    }

    /// `sample(t)` with the counters read now: the drops since the last
    /// sample (a rule made again counts from 0) and the floods.
    pub fn sample(&mut self, t: i64, rules: &[(String, Value)], flood: &Value) {
        let was = self.state.get("counters").cloned().unwrap_or(Value::Null);
        let was_at = truthy(get(Some(&was), "at"));
        let mut dropped = Num::Int(0);
        for (k, v) in rules {
            let before = get(get(Some(&was), "rules"), k).filter(|b| !b.is_null());
            let vn = plus(Some(v));
            let d = match before {
                Some(b) if vn.as_f64() >= plus(Some(b)).as_f64() => num_sub(vn, plus(Some(b))),
                None if was_at => vn,
                _ => Num::Int(0),
            };
            dropped = add(dropped, d);
        }
        let was_flood = get(Some(&was), "flood").filter(|f| !f.is_null());
        let floods = match was_flood {
            Some(w) if plus(Some(flood)).as_f64() >= plus(Some(w)).as_f64() => {
                num_sub(plus(Some(flood)), plus(Some(w)))
            }
            _ => Num::Int(0),
        };
        if was_at {
            self.count("counted", &num(dropped), t);
            self.count("flood", &num(floods), t);
        }
        let rules_obj: Map<String, Value> =
            rules.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        drop(self.state.insert(
            "counters".into(),
            json!({ "at": t, "rules": rules_obj, "flood": flood }),
        ));
        self.dirty = true;
    }

    /// `state.report_due = null` and, when a report was started,
    /// `state.report_at = t`.
    pub fn reported(&mut self, t: Option<i64>) {
        drop(self.state.insert("report_due".into(), Value::Null));
        if let Some(t) = t {
            drop(self.state.insert("report_at".into(), json!(t)));
            self.dirty = true;
        }
    }

    /// `state.nft = loaded`.
    pub fn set_nft(&mut self, loaded: bool) {
        drop(self.state.insert("nft".into(), json!(loaded)));
    }

    /// Which report check fires now: the one due after a run, one when the
    /// lists' copy is behind (`stale`), or the half-hourly one while watched
    /// (`watched_at` newer than the last report).
    pub fn report_wanted(
        &self,
        now: i64,
        stale: impl FnOnce() -> bool,
        watched_at: impl FnOnce() -> Option<i64>,
    ) -> bool {
        let due = self.state.get("report_due").filter(|d| truthy(*d));
        #[allow(clippy::cast_precision_loss, reason = "seconds since 1970")]
        let now_f = now as f64;
        if let Some(d) = due
            && now_f >= plus(Some(d)).as_f64()
        {
            return true;
        }
        let running = truthy(self.state.get("run"));
        if !running && truthy(self.state.get("nft")) && stale() {
            return true;
        }
        let at = get(self.state.get("counters"), "at");
        let report_at = plus(self.state.get("report_at").filter(|v| !v.is_null())).as_f64();
        let since = now_f - report_at;
        !running
            && truthy(at)
            && since >= 1800.0
            && truthy(get(self.state.get("last"), "ok"))
            && watched_at().is_some_and(|w| {
                #[allow(clippy::cast_precision_loss, reason = "seconds since 1970")]
                let w_f = w as f64;
                w_f > report_at
            })
    }

    /// `template` of a value (for logs and tests).
    pub fn show(v: Option<&Value>) -> String {
        template(v)
    }
}

/// `a - b` as ucode subtracts numbers.
fn num_sub(a: Num, b: Num) -> Num {
    match (a, b) {
        (Num::Int(x), Num::Int(y)) => x
            .checked_sub(y)
            .map_or(Num::Double(a.as_f64() - b.as_f64()), Num::Int),
        (Num::NaN, _) | (_, Num::NaN) => Num::NaN,
        _ => Num::Double(a.as_f64() - b.as_f64()),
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

    const T: &str = "Sun Nov 29 20:43:41 2026";

    fn line(secs: u64, ms: &str, rest: &str) -> String {
        format!("{T} [{secs}.{ms}] {rest}")
    }

    #[test]
    fn log_lines() {
        let l = line(
            1_795_985_021,
            "373",
            "user.notice banIP-1.9.2-r1001[123]: start banIP processing (restart)",
        );
        assert_eq!(
            log_line(&l),
            Some((
                "1795985021",
                "373",
                "notice",
                "banIP-1.9.2-r1001[123]",
                "start banIP processing (restart)"
            ))
        );
        assert_eq!(log_line("short"), None);
        assert_eq!(
            log_line(&line(1, "2", "kern.warn kernel:x")),
            None,
            "a colon not followed by a space"
        );
        assert!(banip_tag("banIP-1.9.2-r1001[123]"));
        assert!(banip_tag("banIP-x[1][2]"));
        assert!(!banip_tag("banIP-x [1]"));
        assert!(!banip_tag("banIP-x[1a]"));
        assert!(!banip_tag("banip-x[1]"));
    }

    #[test]
    fn a_run_and_its_drops() {
        let mut m = Monitor::start(None, 1_000_000);
        assert_eq!(
            m.text(),
            r#"{ "version": 1, "last_ms": 0, "started": 1000000, "series": { "step": 300, "end": 0, "counted": [ ], "logged": [ ], "flood": [ ] }, "counters": { }, "events": { "autoblocked": 0, "remote": 0 } }"#
        );
        let tag = "user.notice banIP-1.9.2-r1001[9]";
        let t = 1_795_985_021_u64;
        assert_eq!(
            m.on_line(&line(
                t,
                "100",
                &format!("{tag}: start banIP processing (restart)")
            )),
            Vec::new()
        );
        assert_eq!(m.get("run").unwrap()["action"], "restart");
        for (ms, msg) in [
            ("101", format!("{tag}: start banIP download processes")),
            (
                "102",
                format!("{tag}: download for feed 'country.v4/us' failed"),
            ),
            (
                "103",
                format!("{tag}: processing for feed 'country.v4' failed"),
            ),
            (
                "104",
                format!("{tag}: skip feed 'urlhaus', no valid auth-key set"),
            ),
            (
                "105",
                format!("{tag}: can't load initial file to nfset 'a', nfset 'debl.v4'"),
            ),
        ] {
            let _ = m.on_line(&line(t, ms, &msg));
        }
        let run = m.get("run").unwrap().clone();
        assert_eq!(run["stage"], "lists");
        assert_eq!(
            run["results"],
            json!({ "country.v4": "download", "urlhaus": "nokey", "debl.v4": "load" })
        );
        let drop_ev = m.on_line(&line(t, "106", "kern.warn kernel: banIP/inbound/drop/debl.v4: IN=eth1 OUT= MAC=aa:bb:cc:dd:ee:ff:11:22:33:44:55:66:08:00 SRC=1.2.3.4 DST=10.0.0.1 LEN=60 PROTO=TCP SPT=1234 DPT=22 SRC=9.9.9.9"));
        assert_eq!(
            drop_ev,
            vec![Append::Drop(format!(
                "{t}\tin\t\tdrop\tdebl.v4\teth1\t\t1.2.3.4\t10.0.0.1\ttcp\t1234\t22\t11:22:33:44:55:66"
            ))]
        );
        let pre = m.on_line(&line(
            t,
            "107",
            "kern.warn kernel: [ 1.2] banIP/pre-icmp/drop: IN=eth1 PROTO=ICMP TYPE=8 CODE=0",
        ));
        assert_eq!(
            pre,
            vec![Append::Drop(format!(
                "{t}\tpre\ticmp\tdrop\t\teth1\t\t\t\ticmp\t8\t0\t"
            ))]
        );
        assert!(
            m.on_line(&line(t, "107", "kern.warn kernel: banIP/inbound/drop: x=1"))
                .is_empty(),
            "not newer"
        );
        let ev = m.on_line(&line(
            t,
            "108",
            &format!(
                "{tag}: add IP range '1.2.3.0/24' (x (y) to blocklist.v4) to blocklist.v4 set"
            ),
        ));
        assert_eq!(
            ev,
            vec![Append::Event(format!(
                "{t}\trange\t1.2.3.0/24\tblocklist.v4\tx (y) to blocklist.v4"
            ))]
        );
        let _ = m.on_line(&line(t, "109", &format!("{tag}: finish banIP processing")));
        let last = m.get("last").unwrap().clone();
        assert_eq!(last["ok"], true);
        assert_eq!(m.get("run"), Some(&Value::Null));
        assert_eq!(m.get("report_due"), Some(&json!(t + 5)));
        assert_eq!(m.get("events").unwrap()["autoblocked"], 1);
        assert_eq!(&m.get("series").unwrap()["logged"], &json!([2]));
    }

    #[test]
    fn run_errors_and_clear() {
        let mut m = Monitor::start(None, 1_000_000);
        let tag = "user.notice banIP-1.9.2-r1001[9]";
        let t = 1_795_985_021_u64;
        // an error with no run under way is kept as the error
        let _ = m.on_line(&line(
            t,
            "110",
            "user.err banIP-1.9.2-r1001[9]: something broke",
        ));
        assert_eq!(m.get("error").unwrap()["message"], "something broke");
        let _ = m.on_line(&line(t, "111", &format!("{tag}: start banIP processing")));
        assert_eq!(m.get("error"), Some(&Value::Null));
        let _ = m.on_line(&line(
            t,
            "112",
            &format!("{tag}: start banIP processing (reload)"),
        ));
        let _ = m.on_line(&line(t, "113", "user.err banIP-1.9.2-r1001[9]: oops"));
        assert_eq!(m.get("last").unwrap()["error"], "oops");
        assert_eq!(m.get("last").unwrap()["ok"], false);
    }

    #[test]
    fn slots_and_samples() {
        let mut m = Monitor::start(None, 0);
        m.advance(1_000_000);
        assert_eq!(m.get("series").unwrap()["end"], 999_900);
        m.advance(1_000_000 + 3 * 300);
        assert_eq!(m.get("series").unwrap()["counted"], json!([0, 0, 0, 0]));
        m.advance(1_000_000 + 10_000 * 300);
        assert_eq!(
            m.get("series").unwrap()["counted"]
                .as_array()
                .unwrap()
                .len(),
            SLOTS
        );
        let now = 1_000_000 + 10_000 * 300;
        m.sample(now, &[("_inbound/debl.v4/7".into(), json!(10))], &json!(3));
        assert_eq!(
            m.get("series").unwrap()["counted"][SLOTS - 1],
            0,
            "the first sample only sets the base"
        );
        m.sample(
            now + 300,
            &[
                ("_inbound/debl.v4/7".into(), json!(15)),
                ("_inbound/x/8".into(), json!(2)),
            ],
            &json!(4),
        );
        let series = m.get("series").unwrap();
        assert_eq!(series["counted"][SLOTS - 1], 7);
        assert_eq!(series["flood"][SLOTS - 1], 1);
        // a rule made again starts from 0: no negative counts
        m.sample(
            now + 600,
            &[("_inbound/debl.v4/7".into(), json!(1))],
            &json!(0),
        );
        assert_eq!(m.get("series").unwrap()["counted"][SLOTS - 1], 0);
        // an old line goes in its own slot, a too old one nowhere
        m.count("logged", &json!(1), now + 600 - 300);
        assert_eq!(m.get("series").unwrap()["logged"][SLOTS - 2], 1);
        m.count("logged", &json!(1), 1);
        assert!(m.due(now));
        m.written(now);
        assert!(!m.due(now));
    }

    #[test]
    fn a_state_read_back() {
        let kept = Monitor::start(
            Some(
                json!({ "version": 1, "last_ms": 5, "series": { "step": 300, "end": 600, "counted": [1], "logged": [2], "flood": [3] }, "x": 1 }),
            ),
            9,
        );
        assert_eq!(
            kept.text(),
            r#"{ "version": 1, "last_ms": 5, "series": { "step": 300, "end": 600, "counted": [ 1 ], "logged": [ 2 ], "flood": [ 3 ] }, "x": 1, "started": 9, "counters": { }, "events": { "autoblocked": 0, "remote": 0 } }"#
        );
        let old = Monitor::start(Some(json!({ "version": 2 })), 9);
        assert_eq!(old.get("last_ms"), Some(&json!(0)));
        let not = Monitor::start(Some(json!([1])), 9);
        assert_eq!(not.get("version"), Some(&json!(1)));
    }

    #[test]
    fn reports() {
        let mut m = Monitor::start(None, 0);
        assert!(!m.report_wanted(100, || true, || None), "no table seen yet");
        m.set_nft(true);
        assert!(m.report_wanted(100, || true, || None));
        assert!(!m.report_wanted(100, || false, || None));
        drop(m.state.insert("report_due".into(), json!(50)));
        assert!(m.report_wanted(100, || false, || None));
        m.reported(Some(100));
        assert!(!m.report_wanted(100, || false, || None));
        drop(m.state.insert("counters".into(), json!({ "at": 1 })));
        drop(m.state.insert("last".into(), json!({ "ok": true })));
        // half-hourly refresh only runs when watched since the last report
        assert!(!m.report_wanted(1900, || false, || None));
        assert!(!m.report_wanted(1900, || false, || Some(100)));
        assert!(!m.report_wanted(1899, || false, || Some(1500)));
        assert!(m.report_wanted(1900, || false, || Some(1500)));
        m.reported(Some(1900));
        assert!(!m.report_wanted(3700, || false, || Some(1500)));
        assert!(m.report_wanted(3700, || false, || Some(2000)));
    }

    proptest! {
        #[test]
        fn never_panics(rest in "\\PC{0,120}", secs in any::<u32>()) {
            let mut m = Monitor::start(None, 0);
            let _ = m.on_line(&line(u64::from(secs), "1", &rest));
            let _ = m.on_line(&rest);
            let _ = m.on_line(&line(u64::from(secs), "2", &format!("kern.warn kernel: banIP/{rest}")));
            let _ = m.on_line(&line(u64::from(secs), "3", &format!("user.err banIP-1[1]: {rest}")));
            let _ = m.text();
        }
    }
}
