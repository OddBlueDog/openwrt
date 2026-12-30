//! The monitor's state (`/tmp/milkflint-banip/state.json`) and log parser.
//!
//! Tracks banIP's runs (start, stage, each list that failed and why, the end,
//! an error), the drops it logs (counted per five minutes, kept as lines),
//! its log monitor's blocks, and the rules' counters every five minutes.
//!
//! The state is kept as the JSON it's written as, its keys in the order
//! ucode's object had them, so the file is the plugin's byte for byte.

use milkflint_core::uc;
use serde_json::{Map, Value, json};

use super::uc::{c_str, get, idiv, plus, truthy};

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
    /// When the rules' counters were last read.
    pub sampled: i64,
    /// `logread` gives the log from its beginning, and a monitor before
    /// this one saw it up to here (ms): until a line is newer.
    pub seen: Option<i64>,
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

/// Whether `s` has characters, and only ones `ok` takes.
fn all(s: &str, ok: impl Fn(u8) -> bool) -> bool {
    !s.is_empty() && s.bytes().all(ok)
}

const fn digit(c: u8) -> bool {
    c.is_ascii_digit()
}

const fn lower(c: u8) -> bool {
    c.is_ascii_lowercase()
}

/// `^(.{24}) \[([0-9]+)\.([0-9]+)\] ([a-z0-9]+)\.([a-z]+) ([^:]+): (.*)$`:
/// `logread -t`'s line as (seconds, milliseconds' digits, level, tag,
/// message).
pub fn log_line(line: &str) -> Option<(&str, &str, &str, &str, &str)> {
    let rest = c_str(line).get(24..)?.strip_prefix(" [")?;
    let (secs, rest) = rest.split_once('.')?;
    let (ms, rest) = rest.split_once("] ")?;
    let (facility, rest) = rest.split_once('.')?;
    let (level, rest) = rest.split_once(' ')?;
    let (tag, msg) = rest.split_once(':')?;
    let msg = msg.strip_prefix(' ')?;
    let ok = all(secs, digit)
        && all(ms, digit)
        && all(facility, |c| lower(c) || digit(c))
        && all(level, lower)
        && !tag.is_empty();
    ok.then_some((secs, ms, level, tag, msg))
}

/// `^banIP-[^ ]*\[[0-9]+\]$`: banIP's own tag.
pub fn banip_tag(tag: &str) -> bool {
    tag.strip_prefix("banIP-")
        .and_then(|t| t.strip_suffix(']')?.rsplit_once('['))
        .is_some_and(|(name, pid)| !name.contains(' ') && all(pid, digit))
}

/// A drop's line: `banIP/<chain>/<policy>[/<set>]: <netfilter's fields>`.
fn drop_parts(msg: &str) -> Option<(&str, &str, Option<&str>, &str)> {
    let msg = c_str(msg);
    msg.match_indices("banIP/").find_map(|(at, prefix)| {
        let rest = msg.get(at..)?.strip_prefix(prefix)?;
        let (head, fields) = rest.split_once(": ")?;
        let mut parts = head.split('/');
        let (chain, policy, set) = (parts.next()?, parts.next()?, parts.next());
        let ok = parts.next().is_none()
            && all(chain, |c| lower(c) || c == b'-')
            && all(policy, lower)
            && set
                .is_none_or(|s| all(s, |c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.')));
        ok.then_some((chain, policy, set, fields))
    })
}

/// `'<x>'` right after `prefix` at the start: the x (one or more of
/// anything but a quote), and the rest after its closing quote.
fn quoted<'a>(msg: &'a str, prefix: &str) -> Option<(&'a str, &'a str)> {
    msg.strip_prefix(prefix)?
        .split_once('\'')
        .filter(|(x, _)| !x.is_empty())
}

/// `^can't load (initial|split) file .*nfset '([^']+)'`: the set.
fn cant_load(msg: &str) -> Option<&str> {
    let rest = msg
        .strip_prefix("can't load initial file ")
        .or_else(|| msg.strip_prefix("can't load split file "))?;
    // the longest match: the last "nfset '<x>'" there is
    rest.rmatch_indices("nfset '")
        .find_map(|(at, prefix)| quoted(rest.get(at..)?, prefix))
        .map(|(name, _)| name)
}

/// `^add IP( range)? '([^']+)' \((.*)\) to (blocklist\.v[46])`: whether
/// it's a range, the address, the detail, the set.
fn add_ip(msg: &str) -> Option<(bool, &str, &str, &str)> {
    let after = msg.strip_prefix("add IP")?;
    let (range, quote) = after
        .strip_prefix(" range")
        .map_or((false, after), |r| (true, r));
    let (addr, tail) = quoted(quote, " '")?;
    let inner = tail.strip_prefix(" (")?;
    // the longest match: the last ") to blocklist.v4|6"
    let (detail, set) = inner.rmatch_indices(") to ").find_map(|(at, to)| {
        let (detail, rest) = (inner.get(..at)?, inner.get(at..)?);
        let set = rest.strip_prefix(to)?.get(..12)?;
        matches!(set, "blocklist.v4" | "blocklist.v6").then_some((detail, set))
    })?;
    Some((range, addr, detail, set))
}

/// A count, 0 when there is none.
fn int(v: Option<&Value>) -> i64 {
    plus(v).as_i64().unwrap_or(0)
}

impl Monitor {
    /// The state read at the start (`read`: the file's JSON).
    pub fn start(read: Option<Value>, now: i64) -> Self {
        let mut state = match read {
            Some(Value::Object(o)) if int(o.get("version")) == 1 => o,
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
        let seen = Some(int(state.get("last_ms")));
        Self {
            state,
            dirty: true,
            urgent: true,
            saved: 0,
            sampled: 0,
            seen,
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

    /// The clock was set back to `now`: what was noted at a time still to
    /// come is noted now, or nothing would be until then.
    pub fn set_back(&mut self, now: i64) {
        self.saved = self.saved.min(now);
        self.sampled = self.sampled.min(now);
        self.seen = self.seen.map(|ms| ms.min(now.saturating_mul(1000)));
        if int(self.state.get("report_at")) > now {
            drop(self.state.insert("report_at".into(), json!(now)));
        }
        if let Some(s) = obj(&mut self.state, "series")
            && int(s.get("end")) > now
        {
            drop(s.insert("end".into(), json!(slot_of(now))));
        }
    }

    /// `state.<key>`.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.state.get(key)
    }

    /// `advance(t)`: the series moved on to `t`'s slot.
    pub fn advance(&mut self, t: i64) {
        let now = slot_of(t);
        let Some(s) = obj(&mut self.state, "series") else {
            return;
        };
        let end = int(s.get("end"));
        // the first time: this slot alone
        let new = match end {
            0 => 1,
            _ => idiv(now.saturating_sub(end), STEP),
        };
        let new = usize::try_from(new).unwrap_or(0).min(SLOTS);
        if new == 0 {
            return;
        }
        for kind in ["counted", "logged", "flood"] {
            let slots = s.get(kind).and_then(Value::as_array);
            let mut slots = slots.cloned().unwrap_or_default();
            slots.extend(std::iter::repeat_n(json!(0), new));
            let old = slots.len().saturating_sub(SLOTS);
            drop(s.insert(kind.into(), slots.split_off(old).into()));
        }
        drop(s.insert("end".into(), json!(now)));
    }

    /// `count(kind, n, t)`: `n` more in `t`'s slot.
    pub fn count(&mut self, kind: &str, n: i64, t: i64) {
        self.advance(t);
        let slot = obj(&mut self.state, "series").and_then(|s| {
            let back = idiv(int(s.get("end")).saturating_sub(slot_of(t)), STEP);
            let slots = s.get_mut(kind)?.as_array_mut()?;
            let last = slots.len().checked_sub(1)?;
            slots.get_mut(last.checked_sub(usize::try_from(back).ok()?)?)
        });
        if let Some(slot) = slot {
            *slot = json!(int(Some(slot)).saturating_add(n));
        }
        self.dirty = true;
    }

    fn stage(&mut self, s: &str) {
        if let Some(r) = obj(&mut self.state, "run") {
            drop(r.insert("stage".into(), json!(s)));
            self.dirty = true;
            self.urgent = true;
        }
    }

    fn result(&mut self, set: &str, what: &Value) {
        if let Some(results) =
            obj(&mut self.state, "run").and_then(|run| run.get_mut("results")?.as_object_mut())
        {
            drop(results.insert(set.to_owned(), what.clone()));
            self.dirty = true;
        }
    }

    fn finish(&mut self, t: i64, ok: bool, error: Option<&str>) {
        // a run whose start wasn't seen: nothing is known of it
        let mut r = obj(&mut self.state, "run").cloned().unwrap_or_else(|| {
            ["action", "started"]
                .into_iter()
                .map(|k| (k.to_owned(), Value::Null))
                .collect()
        });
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
            let v = json!(int(e.get(key)).saturating_add(1));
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
        self.count("logged", 1, t);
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
        let number = |digits: &str| digits.parse::<i64>().unwrap_or(0);
        let t = number(secs);
        let at_ms = t.saturating_mul(1000).saturating_add(number(ms));
        if self.seen.is_some_and(|seen| at_ms <= seen) {
            return out;
        }
        // new, and so is all that follows, of the same moment or (the clock
        // was set back) of one before it
        self.seen = None;
        drop(self.state.insert("last_ms".into(), json!(at_ms)));
        if tag == "kernel" && msg.contains("banIP/") {
            self.on_drop(t, msg, &mut out);
        } else if banip_tag(tag) {
            self.on_banip(t, level, msg, &mut out);
        }
        out
    }

    /// `sample(t)` with the counters read now: the drops since the last
    /// sample (a rule made again counts from 0) and the floods.
    pub fn sample(&mut self, t: i64, rules: &Map<String, Value>, flood: i64) {
        let was = self.state.get("counters");
        if truthy(get(was, "at")) {
            // what one counted since: all of it when it's new, none known
            // when it's less than before
            let since = |now: i64, before: Option<&Value>, new: i64| {
                before.map_or(Some(new), |b| {
                    now.checked_sub(int(Some(b))).filter(|d| *d >= 0)
                })
            };
            let old = get(was, "rules");
            let dropped = rules
                .iter()
                .filter_map(|(k, v)| since(int(Some(v)), get(old, k), int(Some(v))))
                .fold(0, i64::saturating_add);
            let floods = since(flood, get(was, "flood"), 0).unwrap_or(0);
            self.count("counted", dropped, t);
            self.count("flood", floods, t);
        }
        drop(self.state.insert(
            "counters".into(),
            json!({ "at": t, "rules": rules, "flood": flood }),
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
        let due = int(self.state.get("report_due"));
        if due != 0 && now >= due {
            return true;
        }
        if truthy(self.state.get("run")) {
            return false;
        }
        if truthy(self.state.get("nft")) && stale() {
            return true;
        }
        let at = int(self.state.get("report_at"));
        truthy(get(self.state.get("counters"), "at"))
            && now.saturating_sub(at) >= 1800
            && truthy(get(self.state.get("last"), "ok"))
            && watched_at().is_some_and(|watched| watched > at)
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

    fn rules(v: Value) -> Map<String, Value> {
        serde_json::from_value(v).unwrap()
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

    const DROP: &str = "kern.warn kernel: banIP/inbound/drop/debl.v4: IN=eth1 OUT= SRC=1.2.3.4 \
                        DST=10.0.0.1 PROTO=TCP SPT=1234 DPT=22";

    /// The log's time is when it read a line: a burst of drops, and what
    /// banIP says meanwhile, have the same.
    #[test]
    fn lines_of_one_moment_all_count() {
        let mut m = Monitor::start(None, 1_000_000);
        let tag = "user.notice banIP-1.9.2-r1001[9]";
        let t = 1_795_985_021_u64;
        let _ = m.on_line(&line(t, "100", &format!("{tag}: start banIP processing")));
        for _ in 0..3 {
            assert_eq!(m.on_line(&line(t, "106", DROP)).len(), 1);
        }
        let _ = m.on_line(&line(t, "106", &format!("{tag}: finish banIP processing")));
        assert_eq!(&m.get("series").unwrap()["logged"], &json!([3]));
        assert_eq!(m.get("run"), Some(&Value::Null), "the run has ended");
    }

    /// The monitor started again reads the log from its beginning: what it
    /// has seen counts once.
    #[test]
    fn after_a_restart_only_what_is_new_counts() {
        let t = 1_795_985_021_u64;
        let log: Vec<String> = ["106", "106", "109"]
            .iter()
            .map(|ms| line(t, ms, DROP))
            .collect();
        let new = [line(t, "110", DROP), line(t, "110", DROP)];
        let mut m = Monitor::start(None, 1_000_000);
        let took =
            |m: &mut Monitor, lines: &[String]| lines.iter().map(|l| m.on_line(l).len()).sum();
        let first: usize = took(&mut m, &log);
        assert_eq!(first, 3);
        let mut m = Monitor::start(serde_json::from_str(&m.text()).ok(), 1_000_000);
        let again: usize = took(&mut m, &log);
        let later: usize = took(&mut m, &new);
        assert_eq!((again, later), (0, 2));
        assert_eq!(&m.get("series").unwrap()["logged"], &json!([5]));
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
        m.sample(now, &rules(json!({ "_inbound/debl.v4/7": 10 })), 3);
        assert_eq!(
            m.get("series").unwrap()["counted"][SLOTS - 1],
            0,
            "the first sample only sets the base"
        );
        m.sample(
            now + 300,
            &rules(json!({ "_inbound/debl.v4/7": 15, "_inbound/x/8": 2 })),
            4,
        );
        let series = m.get("series").unwrap();
        assert_eq!(series["counted"][SLOTS - 1], 7);
        assert_eq!(series["flood"][SLOTS - 1], 1);
        // a rule made again starts from 0: no negative counts
        m.sample(now + 600, &rules(json!({ "_inbound/debl.v4/7": 1 })), 0);
        assert_eq!(m.get("series").unwrap()["counted"][SLOTS - 1], 0);
        // an old line goes in its own slot, a too old one nowhere
        m.count("logged", 1, now + 600 - 300);
        assert_eq!(m.get("series").unwrap()["logged"][SLOTS - 2], 1);
        m.count("logged", 1, 1);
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

    #[test]
    fn lines_that_are_not_the_logs() {
        for rest in [
            "x",
            " [a.1] user.err t: m",
            " [1.x] user.err t: m",
            " [1.2]user.err t: m",
            " [1.2] USER.err t: m",
            " [1.2] user t: m",
            " [1.2] user.3 t: m",
            " [1.2] user.err : m",
            " [1.2] user.err t",
        ] {
            assert_eq!(log_line(&format!("{T}{rest}")), None, "{rest}");
        }
        assert!(!banip_tag("banIP-x[1") && !banip_tag("banIP-x]") && !banip_tag("banIP-x[]"));
    }

    /// Only banIP's own prefix is a drop: a text that starts like one isn't.
    #[test]
    fn what_a_drop_starts_with() {
        for (msg, parts) in [
            (
                "banIP/inbound/drop: a",
                Some(("inbound", "drop", None, "a")),
            ),
            (
                "banIP/x banIP/pre-ct/drop/a_b.v4: ",
                Some(("pre-ct", "drop", Some("a_b.v4"), "")),
            ),
            ("banIP/inbound: a", None),
            ("banIP//drop: a", None),
            ("banIP/inbound/: a", None),
            ("banIP/inbound/drop/: a", None),
            ("banIP/inbound/drop/a/b: a", None),
            ("banIP/inbound/drop:a", None),
        ] {
            assert_eq!(drop_parts(msg), parts, "{msg}");
        }
    }

    /// Every way a list of a run fails, as the page names it.
    #[test]
    fn what_became_of_each_list() {
        let mut m = Monitor::start(None, 0);
        let at = std::cell::Cell::new(0);
        let say = |m: &mut Monitor, msg: &str| {
            at.set(at.get() + 1);
            m.on_line(&line(
                1000 + at.get(),
                "0",
                &format!("user.notice banIP-1[9]: {msg}"),
            ))
        };
        // no run was seen to start: its end is kept, its lists' ends aren't
        let _ = say(&mut m, "skip empty feed 'a'");
        let _ = say(&mut m, "start banIP domain lookup");
        assert_eq!(m.get("run"), None);
        let _ = say(&mut m, "finish banIP processing");
        assert_eq!(
            m.get("last"),
            Some(&json!({ "action": null, "started": null, "finished": 1003, "ok": true }))
        );
        for msg in [
            "start banIP processing (reload)",
            "start banIP domain lookup",
            "processing for feed 'a.v4' failed",
            "skip empty feed 'b'",
            "skip incomplete feed 'c'",
            "remove unknown feed 'd'",
            "skip feed 'e' in allowlistonly mode",
            "can't load split file to nfset 'f.v6'",
            "skip feed 'g' for now",
            "can't load initial file",
            "download for feed '' failed",
            "add IP '1.2.3.4' to nowhere",
        ] {
            assert_eq!(say(&mut m, msg), Vec::new(), "{msg}");
        }
        assert_eq!(m.get("run").unwrap()["stage"], "domains");
        assert_eq!(
            m.get("run").unwrap()["results"],
            json!({
                "a.v4": "failed", "b": "empty", "c": "incomplete", "d": "unknown",
                "e": "skipped", "f.v6": "load",
            })
        );
        assert_eq!(
            say(&mut m, "received a suspicious remote IP '9.9.9\t9'"),
            [Append::Event("1016\tremote\t9.9.9 9\t\t".to_owned())]
        );
        assert_eq!(
            say(
                &mut m,
                "add IP '1.2.3.4' (a) to blocklist.v5 (b) to blocklist.v6x"
            ),
            [Append::Event(
                "1017\tmonitor\t1.2.3.4\tblocklist.v6\ta) to blocklist.v5 (b".to_owned()
            )]
        );
        let events = m.get("events").unwrap();
        assert_eq!(*events, json!({ "autoblocked": 1, "remote": 1 }));
        // a device's own connection dropped on its way out; not banIP's line
        let out = m.on_line(&line(
            2000,
            "0",
            "kern.warn kernel: banIP/outbound/reject/debl.v4: SRC=192.168.1.2 =x SRC=1.1.1.1",
        ));
        assert_eq!(
            out,
            [Append::Drop(
                "2000\tout\t\treject\tdebl.v4\t\t\t192.168.1.2\t\t\t\t\t".to_owned()
            )]
        );
        assert_eq!(m.on_line(&line(2001, "0", "kern.warn kernel: banIP/x")), []);
        assert_eq!(
            m.on_line(&line(2002, "0", "user.err other: banIP/ broke")),
            []
        );
        assert_eq!(m.get("error"), Some(&Value::Null));
    }

    /// Its own file, broken: nothing is counted, and the log goes on.
    #[test]
    fn a_state_with_other_things_in_it() {
        let broken = json!({ "version": "1", "series": 5, "events": 5, "run": { "results": 5 } });
        let mut m = Monitor::start(Some(broken.clone()), 7);
        let tag = "user.notice banIP-1[9]";
        for (at, rest) in [
            (1000, "kern.warn kernel: banIP/inbound/drop: x=1".to_owned()),
            (
                1001,
                format!("{tag}: received a suspicious remote IP '9.9.9.9'"),
            ),
            (1002, format!("{tag}: skip empty feed 'a'")),
        ] {
            let _ = m.on_line(&line(at, "0", &rest));
        }
        for key in ["series", "events", "run"] {
            assert_eq!(m.get(key), broken.get(key), "{key}");
        }
        m.sample(1300, &rules(json!({ "a": 1 })), 0);
        m.sample(1600, &rules(json!({ "a": 2 })), 0);
        assert_eq!(m.get("counters").unwrap()["at"], 1600);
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
