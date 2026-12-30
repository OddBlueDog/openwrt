//! The bench's rules, without I/O.
//!
//! What a name, code, schedule or report may be, a run's state, the cards
//! and views the pages read, a stored run's pages. The state itself is
//! kept as the plugin kept it (see [`crate::uv`]).

use std::fmt::Write as _;

use milkflint_core::{b64, ucjson};
use serde_json::{Map, Value, json};

use crate::uv::{self, NULL};

/// The bench's folder (tmpfs: a reboot closes it).
pub const DIR: &str = "/tmp/milkflint-bench";
/// The open bench.
pub const STATE: &str = "/tmp/milkflint-bench/bench.json";
/// The stored runs, one folder each.
pub const RUNS: &str = "/tmp/milkflint-bench/runs";
/// The run the runner is to start.
pub const REQUEST: &str = "/tmp/milkflint-bench/request.json";
/// The members' last sign of life during a run (router ms).
pub const HEARTBEAT: &str = "/tmp/milkflint-bench/heartbeat";
/// The router's recorder.
pub const RUNNER: &str = "/usr/libexec/milkflint/bench-runner";
/// Ends members' rpcd sessions.
pub const SESSIONS: &str = "/usr/libexec/milkflint/bench-sessions";

/// What a member's session may call (the CGI grants exactly these).
pub const MEMBER_METHODS: [&str; 12] = [
    "sync", "poll", "rename", "report", "signal", "stop", "leave", "runs", "run_get", "start",
    "handoff", "kick",
];
/// A member's session ends after this long without a call.
pub const SESSION_S: i64 = 60;
pub const MAX_MEMBERS: usize = 12;
pub const MAX_CODE_FAILURES: i64 = 10;
/// A bench closes this long after it opened...
pub const BENCH_MS: f64 = 4.0 * 3600.0 * 1000.0;
/// ... or when no run is on and the coordinator hasn't been heard from
/// for this long.
pub const IDLE_MS: f64 = 30.0 * 60.0 * 1000.0;
/// Members not heard from for this long leave the bench.
pub const AWAY_MS: f64 = 15.0 * 60.0 * 1000.0;
/// A run starts this long after Start.
pub const LEAD_MS: f64 = 4000.0;
pub const MAX_PHASES: i64 = 40;
pub const MIN_PHASE_MS: i64 = 3000;
pub const MAX_PHASE_MS: i64 = 60000;
pub const MAX_RUN_MS: i64 = 600_000;
pub const MAX_SCHEDULE: usize = 24 * 1024;
/// After a run ends, members have this long to send what they hold.
pub const COLLECT_MS: f64 = 30000.0;
/// A runner that hasn't said it started within this long never will.
pub const RUNNER_START_MS: f64 = 10000.0;
pub const KEEP_RUNS: usize = 5;
pub const KEEP_BYTES: u64 = 32 * 1024 * 1024;
pub const REPORT_BYTES: usize = 32 * 1024;
pub const MEMBER_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_SDP: usize = 16 * 1024;
pub const MAILBOX: usize = 32;
pub const MAILBOX_BYTES: usize = 128 * 1024;
/// A `run_get` page: well under the 1 MB ubus carries in a message.
pub const PAGE_BYTES: usize = 256 * 1024;
pub const PHASE_KINDS: [&str; 9] = [
    "idle",
    "wan_down",
    "wan_up",
    "wan_both",
    "connect",
    "d2d",
    "dns",
    "household",
    "cooldown",
];
pub const ENDPOINTS: [&str; 2] = ["cloudflare", "dev"];
pub const LATENCY_TARGETS: [&str; 3] = ["uk", "eu", "us"];
pub const MAX_CUSTOM_SITES: usize = 8;
/// Crockford's base32: no I, L, O or U.
const CODE_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

pub const NOT_MEMBER: &str = "not a member";
pub const NOT_COORDINATOR: &str = "only the coordinator can do that";

/// `{ error }`.
pub fn error(why: &str) -> Value {
    json!({ "error": why })
}

/// Whether `s` has a control character (`/[[:cntrl:]]/` in the C locale).
pub fn has_cntrl(s: &str) -> bool {
    s.bytes().any(|b| b < 0x20 || b == 0x7f)
}

/// A name the bench takes: something besides blanks, 48 bytes at most, no
/// control characters.
pub fn valid_name(s: &str) -> bool {
    !uv::trim(s).is_empty() && s.len() <= 48 && !has_cntrl(s)
}

/// [`valid_name`] of a value (only text is one).
pub fn valid_name_value(v: &Value) -> bool {
    v.as_str().is_some_and(valid_name)
}

/// `m1` ... `m9999`.
pub fn valid_member_id(s: &str) -> bool {
    s.strip_prefix('m')
        .is_some_and(|d| (1..=4).contains(&d.len()) && d.bytes().all(|b| b.is_ascii_digit()))
}

/// A run's id: 12 lower-case hex digits.
pub fn valid_run_id(s: &str) -> bool {
    s.len() == 12 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// An rpcd session id: 32 lower-case hex digits.
pub fn valid_sid(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn label_ok(l: &[u8], first_letter: bool) -> bool {
    let (Some(&a), Some(&z)) = (l.first(), l.last()) else {
        return false;
    };
    let alnum = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    let first = if first_letter {
        a.is_ascii_lowercase()
    } else {
        alnum(a)
    };
    first
        && l.len() <= 63
        && (l.len() == 1 || (alnum(z) && l.iter().all(|&c| alnum(c) || c == b'-')))
}

/// A host name a plan may name: lower-case labels, the last one starting
/// with a letter, 253 bytes at most.
pub fn valid_host(s: &str) -> bool {
    if s.len() > 253 {
        return false;
    }
    let labels: Vec<&[u8]> = s.as_bytes().split(|b| *b == b'.').collect();
    labels.split_last().is_some_and(|(last, rest)| {
        !rest.is_empty() && rest.iter().all(|l| label_ok(l, false)) && label_ok(last, true)
    })
}

/// Lower-case hex of `bytes` (`random_hex`).
pub fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len().saturating_mul(2));
    for b in bytes {
        write!(s, "{b:02x}").unwrap_or(());
    }
    s
}

/// 128 random bits as base64url without padding: the QR code's token.
pub fn token_from(bytes: &[u8]) -> String {
    b64::encode(bytes)
        .trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_")
}

/// 40 random bits as 8 base32 characters: the code to type.
pub fn code_from(bytes: &[u8]) -> String {
    let mut v: u64 = 0;
    for b in bytes.iter().take(5) {
        v = (v << 8) | u64::from(*b);
    }
    let mut out = [b'0'; 8];
    for slot in out.iter_mut().rev() {
        let i = usize::try_from(v & 31).unwrap_or(0);
        *slot = CODE_ALPHABET.get(i).copied().unwrap_or(b'0');
        v >>= 5;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A typed code as the bench keeps it: no dashes or spaces, upper case,
/// the look-alikes base32 leaves out read as what they look like.
pub fn typed_code(s: &str) -> String {
    s.bytes()
        .filter(|b| *b != b'-' && *b != b' ')
        .map(|b| match b.to_ascii_uppercase() {
            b'O' => '0',
            b'I' | b'L' => '1',
            c => char::from(c),
        })
        .collect()
}

/// Text compared without telling how much of it matched.
pub fn same_secret(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0_u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// `v != secret` for a value that may not be text (`null != x`).
pub fn secret_matches(v: &Value, secret: &Value) -> bool {
    v.as_str()
        .zip(secret.as_str())
        .is_some_and(|(a, b)| same_secret(a, b))
}

/// `sprintf('%.0f', t)`: the heartbeat's text.
pub fn ms_text(t: f64) -> String {
    format!("{t:.0}")
}

// ---- A run ----

/// A run's state at `t`: `null` without one.
pub fn run_state(r: &Value, t: f64) -> Option<&'static str> {
    if !uv::truthy(r) {
        return None;
    }
    let ended = uv::get(r, "ended");
    if uv::truthy(ended) {
        let until = uv::num(uv::get(ended, "at")) + COLLECT_MS;
        return Some(if t < until { "collecting" } else { "done" });
    }
    if uv::truthy(uv::get(r, "stop")) {
        return Some("stopping");
    }
    Some(if t < uv::num(uv::get(r, "t0")) {
        "scheduled"
    } else {
        "running"
    })
}

/// Whether a run is on (scheduled, running or stopping).
pub fn active(r: &Value, t: f64) -> bool {
    matches!(run_state(r, t), Some("scheduled" | "running" | "stopping"))
}

/// Whether a run's schedule pairs members `a` and `b` (device to device).
pub fn paired(run: &Value, one: &str, other: &str) -> bool {
    uv::list(uv::get(uv::get(run, "schedule"), "phases"))
        .iter()
        .any(|p| {
            let pair = uv::get(p, "pair");
            let (x, y) = (uv::at(pair, 0), uv::at(pair, 1));
            (uv::is(x, one) && uv::is(y, other)) || (uv::is(x, other) && uv::is(y, one))
        })
}

/// A run as the pages see it.
pub fn run_info(r: &Value, t: f64, with_schedule: bool) -> Value {
    if !uv::truthy(r) {
        return Value::Null;
    }
    let mut out = Map::new();
    uv::set(&mut out, "id", uv::get(r, "id").clone());
    uv::set(
        &mut out,
        "state",
        run_state(r, t).map_or(Value::Null, Value::from),
    );
    for k in ["t0", "end", "started_by", "stop", "ended"] {
        uv::set(&mut out, k, uv::get(r, k).clone());
    }
    if with_schedule {
        uv::set(&mut out, "schedule", uv::get(r, "schedule").clone());
    }
    Value::Object(out)
}

/// A member as the pages show it; `link`: how it's connected.
pub fn card(m: &Value, t: f64, link: &Value) -> Value {
    let g = |k: &str| uv::get(m, k).clone();
    json!({
        "id": g("id"), "name": g("name"), "ip": g("ip"), "ua": g("ua"), "platform": g("platform"),
        "link": link, "seen_ms": uv::double(t - uv::num(uv::get(m, "seen"))), "visible": g("visible"),
        "clock_us": g("clock_us"), "phase": g("phase"), "note": g("note"), "joined": g("joined"),
        "live": g("live"),
    })
}

/// What a member measures now, as its polls say: the figures that are
/// numbers from 0 to a million, `null` when none is.
pub fn member_live(v: &Value) -> Value {
    let Some(o) = v.as_object() else {
        return Value::Null;
    };
    let mut out = Map::new();
    for k in ["r", "w", "d", "u", "p", "x", "o", "k", "g", "l"] {
        let x = o.get(k).unwrap_or(&NULL);
        if uv::is_number(x) && uv::num(x) >= 0.0 && uv::num(x) < 1e6 {
            uv::set(&mut out, k, x.clone());
        }
    }
    if out.is_empty() {
        Value::Null
    } else {
        Value::Object(out)
    }
}

/// The members, as `sort(values(B.members), (a, b) => a.joined - b.joined)`.
pub fn by_joined(members: &Map<String, Value>) -> Vec<&Value> {
    let mut v: Vec<&Value> = members.values().collect();
    milkflint_core::uc_sort::sort_by(&mut v, |a, b| {
        let d = uv::num(uv::get(a, "joined")) - uv::num(uv::get(b, "joined"));
        d.partial_cmp(&0.0).unwrap_or(std::cmp::Ordering::Equal)
    });
    v
}

// ---- A run's schedule ----

/// A phase as the router keeps it, and where the next one may start, or
/// why not.
fn checked_phase(
    p: &Value,
    at: i64,
    members: &Map<String, Value>,
) -> Result<(Value, i64), &'static str> {
    let member = |v: &Value| {
        v.as_str()
            .is_some_and(|id| members.get(id).is_some_and(uv::truthy))
    };
    if !p.is_object() || !uv::one_of(uv::get(p, "kind"), &PHASE_KINDS) {
        return Err("invalid phase");
    }
    let (Some(start), Some(dur)) = (
        uv::int_of(uv::get(p, "start")),
        uv::int_of(uv::get(p, "dur")),
    ) else {
        return Err("invalid phase times");
    };
    if start < at || !(MIN_PHASE_MS..=MAX_PHASE_MS).contains(&dur) {
        return Err("invalid phase times");
    }
    let label = uv::get(p, "label");
    if !label.is_null() && !valid_name_value(label) {
        return Err("invalid phase label");
    }
    let mut roles = Map::new();
    let roles_in = uv::get(p, "roles");
    if !roles_in.is_null() {
        let Some(given) = roles_in.as_object() else {
            return Err("invalid roles");
        };
        for (id, role) in given {
            let ok_role = role.as_str().is_some_and(|x| {
                (1..=16).contains(&x.len())
                    && x.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
            });
            if !members.get(id).is_some_and(uv::truthy) || !ok_role {
                return Err("invalid roles");
            }
            uv::set(&mut roles, id, role.clone());
        }
    }
    let mut q = Map::new();
    uv::set(&mut q, "kind", uv::get(p, "kind").clone());
    uv::set(&mut q, "start", uv::get(p, "start").clone());
    uv::set(&mut q, "dur", uv::get(p, "dur").clone());
    uv::set(&mut q, "label", label.clone());
    uv::set(&mut q, "roles", Value::Object(roles));
    let streams = uv::get(p, "streams");
    if !streams.is_null() {
        if !uv::int_of(streams).is_some_and(|n| (1..=8).contains(&n)) {
            return Err("invalid streams");
        }
        uv::set(&mut q, "streams", streams.clone());
    }
    let pair = uv::get(p, "pair");
    if !pair.is_null() {
        let ok = pair.is_array()
            && uv::list(pair).len() == 2
            && !uv::eq(uv::at(pair, 0), uv::at(pair, 1))
            && member(uv::at(pair, 0))
            && member(uv::at(pair, 1));
        if !ok {
            return Err("invalid pair");
        }
        uv::set(
            &mut q,
            "pair",
            Value::Array(vec![uv::at(pair, 0).clone(), uv::at(pair, 1).clone()]),
        );
    }
    let dir = uv::get(p, "dir");
    if !dir.is_null() {
        if !uv::one_of(dir, &["ab", "ba", "both"]) {
            return Err("invalid direction");
        }
        uv::set(&mut q, "dir", dir.clone());
    }
    Ok((Value::Object(q), start.saturating_add(dur)))
}

/// A schedule's options with their defaults, or why not.
fn checked_options(o: &Value) -> Result<Value, &'static str> {
    let Some(oo) = o.as_object() else {
        return Err("invalid options");
    };
    let or = |k: &str, d: Value| match oo.get(k) {
        None | Some(Value::Null) => d,
        Some(v) => v.clone(),
    };
    let endpoint = or("endpoint", json!("cloudflare"));
    let latency = or("latency", json!("uk"));
    let budget = or("budget_mb", json!(2000));
    // where browsers send their loads; the router itself never fetches anything
    if !uv::one_of(&endpoint, &ENDPOINTS) {
        return Err("invalid endpoint");
    }
    if !uv::one_of(&latency, &LATENCY_TARGETS) {
        return Err("invalid latency target");
    }
    if !uv::int_of(&budget).is_some_and(|b| (10..=100_000).contains(&b)) {
        return Err("invalid data budget");
    }
    // sites beyond the fixed list that browsers load and the router looks up
    let sites = or("custom_sites", json!([]));
    if !sites.is_array()
        || uv::list(&sites).len() > MAX_CUSTOM_SITES
        || !uv::list(&sites)
            .iter()
            .all(|n| n.as_str().is_some_and(valid_host))
    {
        return Err("invalid sites");
    }
    Ok(
        json!({ "endpoint": endpoint, "latency": latency, "budget_mb": budget, "custom_sites": sites }),
    )
}

/// The schedule as the router keeps it: phases in order, each 3 to 60 s,
/// roles and pairs only for this bench's members.
///
/// # Errors
/// Why the schedule isn't taken, as the plugin said it.
pub fn checked_schedule(s: &Value, members: &Map<String, Value>) -> Result<Value, &'static str> {
    let Some(so) = s.as_object() else {
        return Err("invalid schedule");
    };
    if ucjson::to_string(s).len() > MAX_SCHEDULE {
        return Err("the schedule is too long");
    }
    let phases_in = uv::get(s, "phases");
    let count = uv::list(phases_in).len();
    if !phases_in.is_array() || count == 0 || count > 40 {
        return Err("invalid phases");
    }
    let name = so.get("name").unwrap_or(&NULL);
    if !name.is_null() && !valid_name_value(name) {
        return Err("invalid plan name");
    }
    let dry = so.get("dry").unwrap_or(&NULL);
    if !dry.is_null() && !dry.is_boolean() {
        return Err("invalid dry");
    }
    let mut phases = Vec::new();
    let mut at: i64 = 0;
    for p in uv::list(phases_in) {
        let (q, next) = checked_phase(p, at, members)?;
        phases.push(q);
        at = next;
    }
    if at > MAX_RUN_MS {
        return Err("the run is too long");
    }
    let options = match so.get("options") {
        None | Some(Value::Null) => checked_options(&Value::Object(Map::new()))?,
        Some(v) => checked_options(v)?,
    };
    Ok(
        json!({ "name": name, "dry": dry.as_bool() == Some(true), "phases": phases, "length": at, "options": options }),
    )
}

// ---- Stored runs ----

/// A stored run in short, for the lists of them; `current`: it's the
/// bench's run.
pub fn run_summary(id: &str, meta: &Value, end: &Value, bytes: u64, current: bool) -> Value {
    let schedule = uv::get(meta, "schedule");
    let members: Vec<&Value> = uv::list(uv::get(meta, "members"))
        .iter()
        .map(|m| uv::get(m, "name"))
        .collect();
    json!({
        "id": id, "bench": uv::get(meta, "bench_name"), "plan": uv::get(schedule, "name"),
        "dry": uv::get(schedule, "dry"), "created_wall": uv::get(meta, "created_wall"),
        "length": uv::get(schedule, "length"), "members": members, "ended": uv::get(end, "reason"),
        "bytes": bytes, "current": current,
    })
}

/// A page of a stored run's part read from byte `from`: the whole lines in
/// `chunk` (up to [`PAGE_BYTES`] read) and where the next page starts
/// (`null`: the end).
pub fn page(chunk: &[u8], from: u64) -> Value {
    if chunk.is_empty() {
        return json!({ "lines": [], "next": null });
    }
    let full = chunk.len() == PAGE_BYTES;
    let cut = if full && let Some(i) = chunk.iter().rposition(|b| *b == b'\n') {
        i.saturating_add(1)
    } else {
        chunk.len()
    };
    let text = chunk.get(..cut).unwrap_or_default();
    let lines: Vec<Value> = text
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .map(|l| Value::from(String::from_utf8_lossy(l).into_owned()))
        .collect();
    let next = if full {
        Value::from(from.saturating_add(u64::try_from(cut).unwrap_or(u64::MAX)))
    } else {
        Value::Null
    };
    json!({ "lines": lines, "next": next })
}

/// A run's part `run_get` may read: the router's, its probes', its DNS
/// lookups', or a member's (`m-m<n>`).
pub fn valid_part(part: &Value) -> bool {
    uv::one_of(part, &["router", "probes", "dns"])
        || part
            .as_str()
            .is_some_and(|p| p.strip_prefix("m-").is_some_and(valid_member_id))
}

// ---- Joining ----

/// Why a join's name or platform isn't taken, if it isn't.
pub fn join_args(name: &Value, platform: &Value) -> Option<&'static str> {
    if !name.is_null() && !valid_name_value(name) {
        return Some("invalid name");
    }
    if !platform.is_null() && !valid_name_value(platform) {
        return Some("invalid platform");
    }
    None
}

/// `/^[0-9]{1,3}(\.[0-9]{1,3}){3}$/`.
pub fn dotted(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 4
        && parts
            .iter()
            .all(|p| (1..=3).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
}

/// An address the CGI may give: IPv4's digits and dots, or IPv6's.
pub fn valid_ip(s: &str) -> bool {
    let v6 = (2..=39).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit() || b == b':');
    dotted(s) || v6
}

/// A browser's user agent as kept: control characters out, 200 bytes at
/// most (cut where a character starts).
pub fn user_agent(ua: &str) -> String {
    let clean: String = ua.chars().filter(|c| !(c.is_ascii_control())).collect();
    let mut end = clean.len().min(200);
    while !clean.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    clean.get(..end).unwrap_or_default().to_owned()
}

/// The DHCP leases' host name for `ip`, for a member's first name.
pub fn lease_name(leases: &str, ip: &str) -> Option<String> {
    for line in leases.split('\n') {
        let f: Vec<&str> = line.split(' ').collect();
        let (Some(addr), Some(host)) = (f.get(2), f.get(3)) else {
            continue;
        };
        if *addr == ip && !host.is_empty() && *host != "*" && valid_name(host) {
            return Some((*host).to_owned());
        }
    }
    None
}

/// A new member's name: `name` as it is when the device named itself,
/// else a second device of the same kind is "Mac 2".
pub fn unique_name(name: &str, given: bool, taken: &[&Value]) -> String {
    let is_taken = |n: &str| taken.iter().any(|t| uv::is(t, n));
    if given || !is_taken(name) {
        return name.to_owned();
    }
    let mut n: u64 = 2;
    while is_taken(&format!("{name} {n}")) {
        n = n.saturating_add(1);
    }
    format!("{name} {n}")
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    reason = "tests"
)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn names_ids_and_hosts() {
        assert!(valid_name("Mac") && valid_name(" x ") && !valid_name("  ") && !valid_name(""));
        assert!(!valid_name("a\tb") && !valid_name("a\u{7f}") && valid_name("é"));
        assert!(valid_name(&"x".repeat(48)) && !valid_name(&"x".repeat(49)));
        assert!(valid_member_id("m1") && valid_member_id("m9999") && !valid_member_id("m12345"));
        assert!(!valid_member_id("m") && !valid_member_id("mx") && !valid_member_id("m1 "));
        assert!(valid_run_id("0123456789ab") && !valid_run_id("0123456789AB"));
        for ok in [
            "a.co",
            "www.bbc.co.uk",
            "x-1.example.com",
            "1.example.c0m",
            "a.b",
        ] {
            assert!(valid_host(ok), "{ok}");
        }
        for bad in [
            "com", "a..com", ".a.com", "a.com.", "a.1com", "-a.com", "a-.com", "A.com", "a.c-",
        ] {
            assert!(!valid_host(bad), "{bad}");
        }
        assert!(!valid_host(&format!("{}.com", "a".repeat(64))));
        assert!(valid_host(&format!("{}.com", "a".repeat(63))));
    }

    #[test]
    fn codes_and_tokens() {
        assert_eq!(code_from(&[0, 0, 0, 0, 0]), "00000000");
        assert_eq!(code_from(&[0xff; 5]), "ZZZZZZZZ");
        assert_eq!(code_from(&[0, 0, 0, 0, 33]), "00000011");
        assert_eq!(typed_code("abcd-efgh"), "ABCDEFGH");
        assert_eq!(typed_code("o il-O"), "0110");
        assert_eq!(token_from(&[0xfb; 16]), "-_v7-_v7-_v7-_v7-_v7-w");
        assert_eq!(hex(&[0, 0xab]), "00ab");
        assert!(same_secret("abc", "abc"));
        for other in ["abd", "acb", "ab"] {
            assert!(!same_secret("abc", other), "{other}");
        }
        assert_eq!(ms_text(2.5), "2");
        assert_eq!(ms_text(3.5), "4");
        assert_eq!(ms_text(12_345.678), "12346");
    }

    #[test]
    fn run_states() {
        let r = json!({ "t0": 1000, "ended": null });
        assert_eq!(run_state(&r, 500.0), Some("scheduled"));
        assert_eq!(run_state(&r, 1000.0), Some("running"));
        let r = json!({ "t0": 1000, "stop": { "by": "x" } });
        assert_eq!(run_state(&r, 5000.0), Some("stopping"));
        let r = json!({ "t0": 1000, "ended": { "reason": "x", "at": 2000.5 } });
        assert_eq!(run_state(&r, 32000.0), Some("collecting"));
        assert_eq!(run_state(&r, 32000.5), Some("done"));
        assert_eq!(run_state(&Value::Null, 0.0), None);
        assert!(!active(&r, 0.0));
    }

    fn members() -> Map<String, Value> {
        let v = json!({ "m1": { "id": "m1" }, "m2": { "id": "m2" } });
        v.as_object().unwrap().clone()
    }

    #[test]
    fn schedules() {
        let m = members();
        let ok = json!({ "name": "p", "phases": [
            { "kind": "idle", "start": 0, "dur": 3000 },
            { "kind": "d2d", "start": 3000, "dur": 60000, "pair": ["m1", "m2"], "dir": "ab", "streams": 2,
              "roles": { "m1": "a_b" } } ],
            "options": { "endpoint": "dev", "custom_sites": ["a.co"] } });
        let s = checked_schedule(&ok, &m).unwrap();
        assert_eq!(
            ucjson::to_string(&s),
            "{ \"name\": \"p\", \"dry\": false, \"phases\": [ { \"kind\": \"idle\", \"start\": 0, \"dur\": 3000, \"label\": null, \"roles\": { } }, { \"kind\": \"d2d\", \"start\": 3000, \"dur\": 60000, \"label\": null, \"roles\": { \"m1\": \"a_b\" }, \"streams\": 2, \"pair\": [ \"m1\", \"m2\" ], \"dir\": \"ab\" } ], \"length\": 63000, \"options\": { \"endpoint\": \"dev\", \"latency\": \"uk\", \"budget_mb\": 2000, \"custom_sites\": [ \"a.co\" ] } }"
        );
        let bad = |s: Value| checked_schedule(&s, &m).unwrap_err();
        assert_eq!(bad(json!([])), "invalid schedule");
        for (field, value, why) in [
            ("label", json!(""), "invalid phase label"),
            ("roles", json!([]), "invalid roles"),
            ("streams", json!(9), "invalid streams"),
            ("dir", json!("up"), "invalid direction"),
        ] {
            let mut phase = json!({ "kind": "idle", "start": 0, "dur": 3000 });
            phase[field] = value;
            assert_eq!(bad(json!({ "phases": [phase] })), why);
        }
        for (field, value, why) in [
            ("options", json!([]), "invalid options"),
            ("options", json!({ "endpoint": "x" }), "invalid endpoint"),
            (
                "options",
                json!({ "latency": "x" }),
                "invalid latency target",
            ),
            ("options", json!({ "custom_sites": ["x"] }), "invalid sites"),
            ("name", json!(""), "invalid plan name"),
        ] {
            let mut s = json!({ "phases": [{ "kind": "idle", "start": 0, "dur": 3000 }] });
            s[field] = value;
            assert_eq!(bad(s), why);
        }
        assert_eq!(bad(json!({ "phases": [] })), "invalid phases");
        assert_eq!(bad(json!({ "phases": [{ "kind": "x" }] })), "invalid phase");
        assert_eq!(
            bad(json!({ "phases": [{ "kind": "idle", "start": 0, "dur": 2999 }] })),
            "invalid phase times"
        );
        assert_eq!(
            bad(json!({ "phases": [{ "kind": "idle", "start": 0.0, "dur": 3000 }] })),
            "invalid phase times"
        );
        assert_eq!(
            bad(
                json!({ "phases": [{ "kind": "idle", "start": 0, "dur": 3000, "pair": ["m1", "m1"] }] })
            ),
            "invalid pair"
        );
        assert_eq!(
            bad(
                json!({ "phases": [{ "kind": "idle", "start": 0, "dur": 3000, "roles": { "m3": "a" } }] })
            ),
            "invalid roles"
        );
        assert_eq!(
            bad(json!({ "phases": [{ "kind": "idle", "start": 599_000, "dur": 3000 }] })),
            "the run is too long"
        );
        assert_eq!(
            bad(json!({ "phases": [{ "kind": "idle", "start": i64::MAX, "dur": 3000 }] })),
            "the run is too long"
        );
        assert_eq!(
            bad(
                json!({ "phases": [{ "kind": "idle", "start": 0, "dur": 3000 }], "options": { "budget_mb": 9 } })
            ),
            "invalid data budget"
        );
        assert_eq!(
            bad(json!({ "phases": [{ "kind": "idle", "start": 0, "dur": 3000 }], "dry": 1 })),
            "invalid dry"
        );
        let long = json!({ "phases": [{ "kind": "idle", "start": 0, "dur": 3000 }], "x": "y".repeat(25000) });
        assert_eq!(bad(long), "the schedule is too long");
    }

    #[test]
    fn a_stored_run_in_short() {
        let meta = json!({ "members": [{ "name": "Mac" }, 5], "schedule": { "name": "p" } });
        let s = run_summary("0a1b2c3d4e5f", &meta, &Value::Null, 7, true);
        assert_eq!(
            (&s["members"], &s["plan"], &s["bytes"], &s["current"]),
            (&json!(["Mac", null]), &json!("p"), &json!(7), &json!(true))
        );
        // a file someone else wrote
        let s = run_summary(
            "0a1b2c3d4e5f",
            &json!({ "members": 5 }),
            &Value::Null,
            7,
            true,
        );
        assert_eq!(s["members"], json!([]));
    }

    #[test]
    fn pages_end_at_whole_lines() {
        assert_eq!(page(b"", 0), json!({ "lines": [], "next": null }));
        assert_eq!(
            page(b"a\n\nb", 5),
            json!({ "lines": ["a", "b"], "next": null })
        );
        let mut full = vec![b'x'; PAGE_BYTES];
        full[10] = b'\n';
        assert_eq!(
            page(&full, 100),
            json!({ "lines": ["xxxxxxxxxx"], "next": 111 })
        );
        let whole = vec![b'y'; PAGE_BYTES];
        assert_eq!(page(&whole, 0)["next"], json!(PAGE_BYTES));
    }

    #[test]
    fn joining() {
        assert!(valid_ip("192.168.1.2") && valid_ip("fe80::1") && valid_ip("999.1.1.1"));
        assert!(
            !valid_ip("::ffff:1.2.3.4")
                && !valid_ip("1.2.3")
                && !valid_ip(":")
                && !valid_ip("g::1")
        );
        assert_eq!(user_agent("a\u{1}b\tc"), "abc");
        assert_eq!(user_agent(&"é".repeat(150)).len(), 200);
        assert_eq!(user_agent(&format!("x{}", "é".repeat(150))).len(), 199);
        let leases = "1 aa 192.168.1.5 * 01\n1 bb 192.168.1.6 Phone 01\n";
        assert_eq!(lease_name(leases, "192.168.1.6").as_deref(), Some("Phone"));
        assert_eq!(lease_name(leases, "192.168.1.5"), None);
        let a = json!("Mac");
        let b = json!("Mac 2");
        assert_eq!(unique_name("Mac", false, &[&a, &b]), "Mac 3");
        assert_eq!(unique_name("Mac", true, &[&a]), "Mac");
        assert_eq!(join_args(&json!("x\n"), &Value::Null), Some("invalid name"));
        assert_eq!(
            join_args(&json!("x"), &json!(" ")),
            Some("invalid platform")
        );
    }

    #[test]
    fn live_figures() {
        assert_eq!(
            member_live(&json!({ "r": 1, "w": -1, "d": 2.5, "z": 1, "u": 1e6 })),
            json!({ "r": 1, "d": 2.5 })
        );
        assert_eq!(member_live(&json!({ "r": "1" })), Value::Null);
        assert_eq!(member_live(&json!([1])), Value::Null);
    }

    proptest! {
        #[test]
        fn hostile_text_never_panics(s in ".{0,300}") {
            let _ = valid_host(&s);
            let _ = valid_name(&s);
            let _ = typed_code(&s);
            let _ = user_agent(&s);
            let _ = valid_ip(&s);
            let _ = lease_name(&s, "1.2.3.4");
        }
    }
}
