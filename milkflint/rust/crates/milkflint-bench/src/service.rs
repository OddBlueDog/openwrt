//! The three objects and the bench they share.
//!
//! The bench is kept in memory and in [`STATE`] as the plugin kept it:
//! read once when the process starts (members' sessions end with it, so
//! they join again with their key), saved after each change that matters
//! (polls and the admin's status at most every 10 s; reports and signals
//! only with the next save). One call at a time changes it, as rpcd ran
//! the plugin's calls one after another. Times are the router's monotonic
//! clock in ms, which NTP can't step.

use std::sync::{Arc, Mutex, MutexGuard};

use milkflint_core::{uc, ucjson};
use milkflint_sys::uci::{Package, Uci, UciValue};
use milkflint_sys::{Cmd, Root, Runner, SystemRunner};
use milkflint_ubus::{Call, HandlerError, NO_ARGS, Object};
use serde_json::{Map, Value, json};

use crate::links::{self, Net, SystemNet};
use crate::model::{
    self, AWAY_MS, BENCH_MS, DIR, HEARTBEAT, IDLE_MS, KEEP_BYTES, KEEP_RUNS, LEAD_MS, MAILBOX,
    MAILBOX_BYTES, MAX_CODE_FAILURES, MAX_MEMBERS, MAX_PHASES, MAX_SDP, MEMBER_BYTES,
    MEMBER_METHODS, NOT_COORDINATOR, NOT_MEMBER, PAGE_BYTES, REPORT_BYTES, REQUEST, RUNNER,
    RUNNER_START_MS, RUNS, SESSION_S, SESSIONS, STATE, error,
};
use crate::os::{self, BenchClock, Entropy, SystemBenchClock, SystemEntropy};
use crate::uv::{self, NULL};
use crate::wire;

/// What the bench runs on (fakes in tests).
#[derive(Debug)]
pub struct Env<R: Runner = SystemRunner> {
    pub root: Root,
    pub runner: Arc<R>,
    pub clock: Arc<dyn BenchClock>,
    pub entropy: Arc<dyn Entropy>,
    pub net: Arc<dyn Net>,
}

impl Env<SystemRunner> {
    /// The router itself.
    pub fn system() -> Self {
        Self {
            root: Root::system(),
            runner: Arc::new(SystemRunner),
            clock: Arc::new(SystemBenchClock),
            entropy: Arc::new(SystemEntropy),
            net: Arc::new(SystemNet::new(Root::system())),
        }
    }
}

#[derive(Debug)]
struct Inner {
    /// The open bench (`null`: none).
    b: Value,
    saved_at: f64,
    /// ip -> where that member is connected, refreshed every 5 s at most.
    links: Map<String, Value>,
    links_at: f64,
    /// Smart Queue's shaped rates, refreshed every 30 s.
    shaper: Value,
    shaper_at: f64,
}

/// The bench and its objects' handlers.
#[derive(Debug)]
pub struct Bench<R: Runner = SystemRunner> {
    env: Env<R>,
    inner: Mutex<Inner>,
}

/// A call's view: the environment and the bench, locked.
pub(crate) struct Ctx<'a, R: Runner> {
    env: &'a Env<R>,
    s: MutexGuard<'a, Inner>,
}

type Reply = Result<Value, HandlerError>;

impl<R: Runner> Bench<R> {
    /// The bench as `STATE` has it.
    pub fn new(env: Env<R>) -> Self {
        let b = match os::load_json(&env.root, STATE) {
            v @ Value::Object(_) => v,
            _ => Value::Null,
        };
        Self {
            env,
            inner: Mutex::new(Inner {
                b,
                saved_at: 0.0,
                links: Map::new(),
                links_at: -1e9,
                shaper: Value::Null,
                shaper_at: -1e9,
            }),
        }
    }

    pub(crate) fn ctx(&self) -> Ctx<'_, R> {
        Ctx {
            env: &self.env,
            s: milkflint_core::lock(&self.inner),
        }
    }
}

fn template(v: &Value) -> String {
    uc::template(Some(v))
}

fn plus(v: Option<&UciValue>) -> Value {
    match v {
        None => Value::from(0),
        Some(UciValue::Single(s)) => uc::to_number(s).to_json().unwrap_or(Value::Null),
        Some(UciValue::List(_)) => Value::Null,
    }
}

fn opt(s: &milkflint_sys::uci::Section, k: &str) -> Value {
    s.get(k).map_or(Value::Null, UciValue::to_ucode)
}

impl<R: Runner> Ctx<'_, R> {
    const fn root(&self) -> &Root {
        &self.env.root
    }

    fn now(&self) -> f64 {
        self.env.clock.now_ms()
    }

    fn b(&self) -> Option<&Map<String, Value>> {
        self.s.b.as_object()
    }

    fn bm(&mut self) -> Option<&mut Map<String, Value>> {
        self.s.b.as_object_mut()
    }

    fn bget(&self, k: &str) -> &Value {
        uv::get(&self.s.b, k)
    }

    fn bset(&mut self, k: &str, v: Value) {
        if let Some(b) = self.bm() {
            uv::set(b, k, v);
        }
    }

    fn members(&self) -> &Map<String, Value> {
        uv::obj(self.bget("members"))
    }

    fn member(&self, id: &str) -> &Value {
        self.members().get(id).unwrap_or(&NULL)
    }

    fn member_mut(&mut self, id: &str) -> Option<&mut Map<String, Value>> {
        self.bm()?
            .get_mut("members")?
            .as_object_mut()?
            .get_mut(id)?
            .as_object_mut()
    }

    fn run_mut(&mut self) -> Option<&mut Map<String, Value>> {
        self.bm()?.get_mut("run")?.as_object_mut()
    }

    fn hex(&self, n: usize) -> Result<String, HandlerError> {
        self.env
            .entropy
            .bytes(n)
            .filter(|b| b.len() == n)
            .map(|b| model::hex(&b))
            .ok_or_else(|| HandlerError::unknown("no random bytes"))
    }

    fn random(&self, n: usize) -> Result<Vec<u8>, HandlerError> {
        self.env
            .entropy
            .bytes(n)
            .filter(|b| b.len() == n)
            .ok_or_else(|| HandlerError::unknown("no random bytes"))
    }

    fn save(&mut self) {
        os::mkdir(self.root(), DIR);
        if self.s.b.is_object() {
            os::save_json(self.root(), STATE, &self.s.b);
        } else {
            os::unlink(self.root(), STATE);
        }
        self.s.saved_at = self.now();
    }

    /// Ends these rpcd sessions, in the background (`bench-sessions`).
    fn end_sessions(&self, sids: &[&Value]) {
        let ok: Vec<&str> = sids
            .iter()
            .filter_map(|s| s.as_str())
            .filter(|s| model::valid_sid(s))
            .collect();
        if !ok.is_empty() {
            drop(self.env.runner.start(Cmd::new(SESSIONS).args(ok)));
        }
    }

    fn bench_closed(&mut self, why: &str) {
        if self.b().is_none() {
            return;
        }
        let run = self.bget("run");
        if uv::truthy(run) && !uv::truthy(uv::get(run, "ended")) {
            let path = format!("{RUNS}/{}/stop", template(uv::get(run, "id")));
            os::write(self.root(), &path, why);
        }
        let sids: Vec<Value> = self
            .members()
            .values()
            .map(|m| uv::get(m, "sid").clone())
            .collect();
        self.end_sessions(&sids.iter().collect::<Vec<_>>());
        self.s.b = Value::Null;
        self.save();
    }

    /// The member (its key) whose session this is.
    fn sid_member(&self, sid: Option<&str>) -> Option<String> {
        let _bench = self.b()?;
        let sid = sid?;
        self.members()
            .iter()
            .find(|(_, m)| uv::is(uv::get(m, "sid"), sid))
            .map(|(id, _)| id.clone())
    }

    /// What the runner says about the current run: started, ended, gone.
    fn check_run(&mut self, t: f64) {
        let run = self.bget("run");
        if !uv::truthy(run) || uv::truthy(uv::get(run, "ended")) {
            return;
        }
        let dir = format!("{RUNS}/{}", template(uv::get(run, "id")));
        let end = os::load_json(self.root(), &format!("{dir}/end.json"));
        if uv::truthy(&end) {
            if let Some(cur) = self.run_mut() {
                uv::set(cur, "ended", end);
            }
        } else {
            if uv::get(self.bget("run"), "pid").is_null() {
                let text = self.root().read_or_empty(format!("{dir}/runner.pid"));
                let pid = uc::to_number(uv::trim(&text));
                let v = if pid.as_f64() > 0.0 {
                    pid.to_json().unwrap_or(Value::Null)
                } else {
                    Value::Null
                };
                if let Some(cur) = self.run_mut() {
                    uv::set(cur, "pid", v);
                }
            }
            let cur = self.bget("run");
            let pid = uv::get(cur, "pid");
            let why = if uv::truthy(pid)
                && !uv::int_of(pid).is_some_and(|p| os::runner_alive(self.root(), p))
            {
                Some("the router stopped recording unexpectedly")
            } else if !uv::truthy(pid) && t - uv::num(uv::get(cur, "created")) > RUNNER_START_MS {
                Some("the router's recorder didn't start")
            } else if t > uv::num(uv::get(cur, "end")) + 60000.0 {
                Some("the run went past its end")
            } else {
                None
            };
            let Some(why) = why else {
                return;
            };
            let ended = json!({ "reason": why, "at": uv::double(t) });
            os::save_json(self.root(), &format!("{dir}/end.json"), &ended);
            if let Some(run_now) = self.run_mut() {
                uv::set(run_now, "ended", ended);
            }
        }
        if let Some(e) = self
            .run_mut()
            .and_then(|cur| cur.get_mut("ended"))
            .and_then(Value::as_object_mut)
            && e.get("at").is_none_or(Value::is_null)
        {
            uv::set(e, "at", uv::double(t));
        }
        self.save();
    }

    /// Closes a bench that has outlived its time, drops members long gone.
    fn tidy(&mut self, t: f64) {
        if self.b().is_none() {
            return;
        }
        self.check_run(t);
        if t - uv::num(self.bget("opened")) > BENCH_MS {
            return self.bench_closed("the bench closed");
        }
        if !model::active(self.bget("run"), t)
            && t - uv::num(self.bget("coordinator_seen")) > IDLE_MS
        {
            return self.bench_closed("the bench closed");
        }
        let coordinator = self.bget("coordinator").clone();
        let gone: Vec<String> = self
            .members()
            .iter()
            .filter(|(id, m)| {
                t - uv::num(uv::get(m, "seen")) > AWAY_MS
                    && !uv::eq(&Value::from(id.as_str()), &coordinator)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in &gone {
            let sid = uv::get(self.member(id), "sid").clone();
            self.end_sessions(&[&sid]);
            self.forget(id);
        }
        if !gone.is_empty() {
            self.save();
        }
    }

    /// `delete B.members[id]; delete B.mailbox[id]`.
    fn forget(&mut self, id: &str) {
        if let Some(b) = self.bm() {
            for k in ["members", "mailbox"] {
                if let Some(o) = b.get_mut(k).and_then(Value::as_object_mut) {
                    uv::delete(o, id);
                }
            }
        }
    }

    fn link_of(&mut self, ip: &Value) -> Value {
        let t = self.now();
        if t - self.s.links_at > 5000.0 {
            let ips: Vec<Value> = if self.b().is_some() {
                self.members()
                    .values()
                    .map(|m| uv::get(m, "ip").clone())
                    .collect()
            } else {
                Vec::new()
            };
            let refs: Vec<&Value> = ips.iter().collect();
            self.s.links = links::refresh(self.env.net.as_ref(), self.root(), &refs);
            self.s.links_at = t;
        }
        ip.as_str()
            .and_then(|ip| self.s.links.get(ip))
            .cloned()
            .unwrap_or(Value::Null)
    }

    /// The members' cards, by when they joined.
    fn cards(&mut self, t: f64) -> Vec<Value> {
        let members: Vec<Value> = model::by_joined(self.members())
            .into_iter()
            .cloned()
            .collect();
        members
            .iter()
            .map(|m| {
                let link = self.link_of(uv::get(m, "ip"));
                model::card(m, t, &link)
            })
            .collect()
    }

    fn admin_view(&mut self, t: f64) -> Value {
        if self.b().is_none() {
            return json!({ "bench": null, "now": uv::double(t) });
        }
        let opened = uv::num(self.bget("opened"));
        let seen = uv::num(self.bget("coordinator_seen"));
        let members = self.cards(t);
        let g = |k: &str| self.bget(k).clone();
        json!({
            "now": uv::double(t),
            "bench": {
                "id": g("id"), "name": g("name"), "opened": g("opened"),
                "closes": uv::double(uv::min(opened + BENCH_MS, seen + IDLE_MS)),
                "token": g("token"), "code": g("code"),
                "code_disabled": uv::num(self.bget("code_failures")) >= uv::f(MAX_CODE_FAILURES),
                "coordinator": g("coordinator"), "members": members,
                "run": model::run_info(self.bget("run"), t, false),
            }
        })
    }

    fn shaper(&mut self, t: f64) -> Value {
        if t - self.s.shaper_at < 30000.0 {
            return self.s.shaper.clone();
        }
        self.s.shaper_at = t;
        self.s.shaper = Value::Null;
        if let Ok(Some(sqm)) = Uci::new(self.root().clone()).load("sqm") {
            for (_, s) in sqm.of_type("queue") {
                if self.s.shaper.is_null() && s.get_str("enabled") == Some("1") {
                    self.s.shaper = json!({
                        "interface": opt(s, "interface"), "down_kbit": plus(s.get("download")),
                        "up_kbit": plus(s.get("upload")), "qdisc": opt(s, "qdisc"),
                    });
                }
            }
        }
        self.s.shaper.clone()
    }

    /// What a run is measured against, as configured.
    fn settings(&self) -> Value {
        let uci = Uci::new(self.root().clone());
        let load = |p: &str| uci.load(p).ok().flatten();
        let get = |p: &Option<Package>, s: &str, o: &str| {
            p.as_ref()
                .and_then(|p| p.get(s, o))
                .map_or(Value::Null, UciValue::to_ucode)
        };
        let milkflint = load("milkflint");
        let mut sqm = Vec::new();
        if let Some(p) = load("sqm") {
            for (_, s) in p.of_type("queue") {
                sqm.push(json!({
                    "interface": opt(s, "interface"), "enabled": opt(s, "enabled"),
                    "download": plus(s.get("download")), "upload": plus(s.get("upload")),
                    "qdisc": opt(s, "qdisc"), "script": opt(s, "script"), "use_mq": opt(s, "use_mq"),
                    "linklayer": opt(s, "linklayer"), "overhead": opt(s, "overhead"),
                }));
            }
        }
        let mut firewall = json!({});
        if let Some(p) = load("firewall") {
            for (_, s) in p.of_type("defaults") {
                firewall = json!({
                    "flow_offloading": opt(s, "flow_offloading"),
                    "flow_offloading_hw": opt(s, "flow_offloading_hw"),
                    "flow_offloading_bridge": opt(s, "flow_offloading_bridge"),
                });
            }
        }
        let mut wifi = Vec::new();
        if let Some(p) = load("wireless") {
            for (_, s) in p.of_type("wifi-device") {
                wifi.push(json!({
                    "radio": s.name, "band": opt(s, "band"), "channel": opt(s, "channel"),
                    "htmode": opt(s, "htmode"), "disabled": opt(s, "disabled"),
                }));
            }
        }
        let mut out = Map::new();
        uv::set(&mut out, "sqm", Value::Array(sqm));
        uv::set(&mut out, "firewall", firewall);
        uv::set(&mut out, "wifi", Value::Array(wifi));
        uv::set(&mut out, "dns", get(&milkflint, "dns", "mode"));
        let release = self.root().read_or_empty("/etc/openwrt_release");
        let banip = load("banip");
        let enabled = get(&banip, "global", "ban_enabled");
        if !enabled.is_null() {
            let feeds = get(&banip, "global", "ban_feed");
            let feeds = match feeds {
                Value::Array(_) => feeds,
                Value::String(s) if !s.is_empty() => {
                    Value::Array(s.split(' ').map(Value::from).collect())
                }
                _ => Value::Array(Vec::new()),
            };
            uv::set(
                &mut out,
                "banip",
                json!({ "enabled": enabled, "feeds": feeds }),
            );
        }
        let firmware = release
            .split_once("DISTRIB_DESCRIPTION='")
            .and_then(|(_, rest)| rest.split_once('\''))
            .map_or(Value::Null, |(v, _)| Value::from(v));
        uv::set(&mut out, "firmware", firmware);
        let model_text = self.root().read_or_empty("/tmp/sysinfo/model");
        let model = uv::trim(&model_text);
        uv::set(
            &mut out,
            "model",
            if model.is_empty() {
                Value::Null
            } else {
                Value::from(model)
            },
        );
        Value::Object(out)
    }

    // ---- Stored runs ----

    fn dir_bytes(&self, dir: &str) -> u64 {
        self.root()
            .list(dir)
            .iter()
            .filter_map(|f| os::size(self.root(), &format!("{dir}/{f}")))
            .fold(0_u64, u64::saturating_add)
    }

    fn remove_run(&self, id: &str) {
        let dir = format!("{RUNS}/{id}");
        for f in self.root().list(&dir) {
            os::unlink(self.root(), &format!("{dir}/{f}"));
        }
        os::rmdir(self.root(), &dir);
    }

    /// The stored runs, newest first: `(id, meta, end, bytes)`.
    fn stored_runs(&self) -> Vec<(String, Value, Value, u64)> {
        let mut out = Vec::new();
        for id in self.root().list(RUNS) {
            if !model::valid_run_id(&id) {
                continue;
            }
            let meta = os::load_json(self.root(), &format!("{RUNS}/{id}/meta.json"));
            if uv::truthy(&meta) {
                let end = os::load_json(self.root(), &format!("{RUNS}/{id}/end.json"));
                let bytes = self.dir_bytes(&format!("{RUNS}/{id}"));
                out.push((id, meta, end, bytes));
            }
        }
        milkflint_core::uc_sort::sort_by(&mut out, |a, b| {
            let d = uv::num(uv::get(&b.1, "created_wall")) - uv::num(uv::get(&a.1, "created_wall"));
            d.partial_cmp(&0.0).unwrap_or(std::cmp::Ordering::Equal)
        });
        out
    }

    fn summaries(&self, runs: &[(String, Value, Value, u64)]) -> Value {
        let current = uv::get(self.bget("run"), "id");
        Value::Array(
            runs.iter()
                .map(|(id, meta, end, bytes)| {
                    model::run_summary(id, meta, end, *bytes, uv::is(current, id))
                })
                .collect(),
        )
    }

    /// Keeps the newest runs that fit, never `keep`'s files.
    fn prune(&self, keep: &str) {
        let mut total: u64 = 0;
        let mut n: usize = 0;
        for (id, _, _, bytes) in self.stored_runs() {
            total = total.saturating_add(bytes);
            if id != keep {
                n = n.saturating_add(1);
                if n > KEEP_RUNS || total > KEEP_BYTES {
                    self.remove_run(&id);
                }
            }
        }
    }

    fn run_part(&self, id: &Value, part: &Value, from: &Value) -> Value {
        let Some(id) = id.as_str().filter(|i| model::valid_run_id(i)) else {
            return error("no such run");
        };
        if !os::is_dir(self.root(), &format!("{RUNS}/{id}")) {
            return error("no such run");
        }
        let Some(from) = uv::int_of(from).filter(|f| *f >= 0) else {
            return error("invalid cursor");
        };
        if uv::is(part, "meta") {
            let t = self.now();
            let meta = os::load_json(self.root(), &format!("{RUNS}/{id}/meta.json"));
            let end = os::load_json(self.root(), &format!("{RUNS}/{id}/end.json"));
            let r = self.bget("run");
            let state = if uv::is(uv::get(r, "id"), id) {
                model::run_state(r, t).map_or(Value::Null, Value::from)
            } else {
                json!("done")
            };
            return json!({ "meta": meta, "end": end, "state": state, "now": uv::double(t) });
        }
        if !model::valid_part(part) {
            return error("invalid part");
        }
        let path = self
            .root()
            .path(format!("{RUNS}/{id}/{}.jsonl", template(part)));
        model::page(&read_page(&path, from), from)
    }

    // ---- The join CGI's checks ----

    /// The member a join's credentials name (`Some`), a new member's
    /// go-ahead (`None`), or why not; counts wrong codes.
    fn credentials(&mut self, a: &Value, count: bool) -> Result<Option<String>, Value> {
        if self.b().is_none() {
            return Err(error("no bench is open"));
        }
        let (member, key) = (uv::get(a, "member"), uv::get(a, "key"));
        if !member.is_null() || !key.is_null() {
            let m = member
                .as_str()
                .filter(|id| model::valid_member_id(id))
                .filter(|id| uv::truthy(self.member(id)));
            let ok =
                m.is_some_and(|id| model::secret_matches(key, uv::get(self.member(id), "key")));
            return match (m, ok) {
                (Some(id), true) => Ok(Some(id.to_owned())),
                _ => Err(error(NOT_MEMBER)),
            };
        }
        let (token, code) = (uv::get(a, "token"), uv::get(a, "code"));
        if !token.is_null() {
            if !model::secret_matches(token, self.bget("token")) {
                return Err(error("invalid token"));
            }
        } else if !code.is_null() {
            let failures = || uv::num(self.bget("code_failures")) >= uv::f(MAX_CODE_FAILURES);
            if failures() {
                return Err(error("code disabled"));
            }
            let right = code.as_str().is_some_and(|c| {
                c.len() <= 16
                    && model::secret_matches(&Value::from(model::typed_code(c)), self.bget("code"))
            });
            if !right {
                if count {
                    let n = self.bget("code_failures");
                    let next = uv::int_of(n).map_or_else(
                        || uv::double(uv::num(n) + 1.0),
                        |i| Value::from(i.saturating_add(1)),
                    );
                    self.bset("code_failures", next);
                    self.save();
                }
                let disabled = uv::num(self.bget("code_failures")) >= uv::f(MAX_CODE_FAILURES);
                return Err(error(if disabled {
                    "code disabled"
                } else {
                    "invalid code"
                }));
            }
        } else {
            return Err(error("no credentials"));
        }
        if self.members().len() >= MAX_MEMBERS {
            return Err(error("the bench is full"));
        }
        Ok(None)
    }

    /// Every member call's start: the bench tidied, then the caller.
    fn caller(&mut self, call: &Call) -> Option<(String, f64)> {
        let t = self.now();
        self.tidy(t);
        self.sid_member(call.session()).map(|m| (m, t))
    }
}

/// Up to [`PAGE_BYTES`] of a file from byte `from` (nothing when it can't
/// be read there).
fn read_page(path: &std::path::Path, from: i64) -> Vec<u8> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let Ok(from) = u64::try_from(from) else {
        return Vec::new();
    };
    if f.seek(SeekFrom::Start(from)).is_err() {
        return Vec::new();
    }
    let mut out = Vec::new();
    drop(
        f.take(u64::try_from(PAGE_BYTES).unwrap_or(u64::MAX))
            .read_to_end(&mut out),
    );
    out
}

fn new_bench<R: Runner>(c: &Ctx<'_, R>, name: &str, t: f64) -> Result<Value, HandlerError> {
    let id = c.hex(6)?;
    let token = model::token_from(&c.random(16)?);
    let code = model::code_from(&c.random(5)?);
    Ok(json!({
        "id": id, "name": name, "opened": uv::double(t), "opened_wall": c.env.clock.wall_secs(),
        "token": token, "code": code, "code_failures": 0, "coordinator": null,
        "coordinator_seen": uv::double(t), "members": {}, "next_member": 1, "mailbox": {},
        "signal_n": 0, "run": null,
    }))
}

// ---- milkflint.bench ----

impl<R: Runner> Ctx<'_, R> {
    /// The open bench (`null`: none), with its join token and code.
    pub(crate) fn status(&mut self) -> Value {
        let t = self.now();
        self.tidy(t);
        if self.b().is_some() {
            self.bset("coordinator_seen", uv::double(t));
            if t - self.s.saved_at > 10000.0 {
                self.save();
            }
        }
        self.admin_view(t)
    }

    /// Opens a bench (`replace`: closes the open one first).
    pub(crate) fn create(&mut self, args: &Value) -> Reply {
        let t = self.now();
        self.tidy(t);
        let name = match uv::get(args, "name") {
            Value::Null => json!("Test bench"),
            v => v.clone(),
        };
        let Some(name) = name.as_str().filter(|n| model::valid_name(n)) else {
            return Ok(error("invalid name"));
        };
        if self.b().is_some() && uv::get(args, "replace").as_bool() != Some(true) {
            return Ok(error("a bench is open"));
        }
        self.bench_closed("a new bench opened");
        self.s.b = new_bench(self, uv::trim(name), t)?;
        self.save();
        Ok(self.admin_view(t))
    }

    pub(crate) fn close(&mut self) -> Value {
        let was = self.b().is_some();
        self.bench_closed("the bench closed");
        json!({ "closed": was })
    }

    /// A new join token and code (the old ones stop working), and wrong
    /// codes forgiven.
    pub(crate) fn rotate(&mut self) -> Reply {
        let t = self.now();
        self.tidy(t);
        if self.b().is_none() {
            return Ok(error("no bench is open"));
        }
        let token = model::token_from(&self.random(16)?);
        let code = model::code_from(&self.random(5)?);
        self.bset("token", Value::from(token));
        self.bset("code", Value::from(code));
        self.bset("code_failures", Value::from(0));
        self.save();
        Ok(self.admin_view(t))
    }

    /// Makes a member the coordinator.
    pub(crate) fn coordinate(&mut self, args: &Value) -> Value {
        let t = self.now();
        self.tidy(t);
        if self.b().is_none() {
            return error("no bench is open");
        }
        let member = uv::get(args, "member");
        let Some(id) = member
            .as_str()
            .filter(|id| model::valid_member_id(id) && uv::truthy(self.member(id)))
        else {
            return error("no such member");
        };
        let id = id.to_owned();
        self.bset("coordinator", Value::from(id));
        self.bset("coordinator_seen", uv::double(t));
        self.save();
        self.admin_view(t)
    }

    /// The stored runs, newest first.
    pub(crate) fn runs(&mut self) -> Value {
        let t = self.now();
        self.tidy(t);
        let runs = self.stored_runs();
        json!({ "runs": self.summaries(&runs) })
    }

    pub(crate) fn run_get(&mut self, args: &Value) -> Value {
        let t = self.now();
        self.tidy(t);
        self.run_part(uv::get(args, "run"), uv::get(args, "part"), from_arg(args))
    }

    pub(crate) fn run_delete(&mut self, args: &Value) -> Value {
        let t = self.now();
        self.tidy(t);
        let run = uv::get(args, "run");
        let Some(id) = run.as_str().filter(|id| {
            model::valid_run_id(id) && os::exists(self.root(), &format!("{RUNS}/{id}"))
        }) else {
            return error("no such run");
        };
        let current = uv::is(uv::get(self.bget("run"), "id"), id);
        if current && model::active(self.bget("run"), t) {
            return error("the run is still going");
        }
        self.remove_run(id);
        if current {
            self.bset("run", Value::Null);
            self.save();
        }
        json!({ "deleted": true })
    }
}

/// `req.args.from ?? 0`.
fn from_arg(args: &Value) -> &Value {
    static ZERO: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    match uv::get(args, "from") {
        Value::Null => ZERO.get_or_init(|| Value::from(0)),
        v => v,
    }
}

// ---- milkflint.bench.member ----

impl<R: Runner> Ctx<'_, R> {
    /// The router's clock, for the member's clock sync.
    pub(crate) fn sync(&self, call: &Call) -> Value {
        if self.sid_member(call.session()).is_none() {
            return error(NOT_MEMBER);
        }
        json!({ "now": uv::double(self.now()) })
    }

    /// The bench as this member sees it; also its heartbeat.
    pub(crate) fn poll(&mut self, call: &Call, args: &Value) -> Value {
        let Some((id, t)) = self.caller(call) else {
            return error(NOT_MEMBER);
        };
        let visible = uv::get(args, "visible").clone();
        let clock_us = uv::get(args, "clock_us");
        let phase = uv::get(args, "phase");
        let note = uv::get(args, "note");
        let live = model::member_live(uv::get(args, "live"));
        let clock_us = uv::int_of(clock_us)
            .filter(|v| *v >= 0)
            .map(|v| v.min(10_000_000));
        let phase = uv::int_of(phase).filter(|p| (-1..MAX_PHASES).contains(p));
        let note = note
            .as_str()
            .filter(|n| n.len() <= 64 && !model::has_cntrl(n))
            .map(str::to_owned);
        if let Some(m) = self.member_mut(&id) {
            uv::set(m, "seen", uv::double(t));
            if visible.is_boolean() {
                uv::set(m, "visible", visible);
            }
            if let Some(v) = clock_us {
                uv::set(m, "clock_us", Value::from(v));
            }
            if let Some(p) = phase {
                uv::set(m, "phase", Value::from(p));
            }
            if let Some(n) = note {
                uv::set(m, "note", Value::from(n));
            }
            uv::set(m, "live", live);
        }
        let mid = uv::get(self.member(&id), "id").clone();
        let mid_s = template(&mid);
        let coord = uv::eq(&mid, self.bget("coordinator"));
        if coord {
            self.bset("coordinator_seen", uv::double(t));
        }
        if model::active(self.bget("run"), t) && t - uv::num(self.bget("heartbeat")) >= 1000.0 {
            self.bset("heartbeat", uv::double(t));
            os::write(self.root(), HEARTBEAT, &model::ms_text(t));
        }
        let after = uv::int_of(uv::get(args, "signals")).unwrap_or(0);
        let after_v = Value::from(after);
        let boxed: Vec<Value> = uv::list(uv::get(self.bget("mailbox"), &mid_s))
            .iter()
            .filter(|s| uv::lt(&after_v, uv::get(s, "n")))
            .cloned()
            .collect();
        if let Some(b) = self.bm()
            && let Some(mb) = uv::obj_mut(b, "mailbox")
        {
            uv::set(mb, &mid_s, Value::Array(boxed.clone()));
        }
        if t - self.s.saved_at > 10000.0 {
            self.save();
        }
        let r = self.bget("run").clone();
        let with_schedule = uv::truthy(&r) && !uv::eq(uv::get(args, "run"), uv::get(&r, "id"));
        let mut run = model::run_info(&r, t, with_schedule);
        if let Some(o) = run.as_object_mut()
            && uv::one_of(o.get("state").unwrap_or(&NULL), &["running", "stopping"])
        {
            let dir = format!("{RUNS}/{}", template(uv::get(&r, "id")));
            let files = json!({
                "router": os::load_json(self.root(), &format!("{dir}/live.json")),
                "probes": os::load_json(self.root(), &format!("{dir}/live-probes.json")),
            });
            uv::set(o, "live", files);
        }
        let shaper = self.shaper(t);
        let members = self.cards(t);
        let g = |k: &str| self.bget(k).clone();
        let pick = |k: &str| if coord { g(k) } else { Value::Null };
        json!({
            "now": uv::double(t), "me": mid,
            "bench": {
                "id": g("id"), "name": g("name"), "coordinator": g("coordinator"),
                "token": pick("token"), "code": pick("code"),
                "code_disabled": if coord {
                    Value::Bool(uv::num(self.bget("code_failures")) >= uv::f(MAX_CODE_FAILURES))
                } else {
                    Value::Null
                },
                "shaper": shaper,
            },
            "members": members, "run": run, "signals": boxed,
        })
    }

    /// A member's name: its own, or anyone's for the coordinator.
    pub(crate) fn rename(&mut self, call: &Call, args: &Value) -> Value {
        let Some((me, _)) = self.caller(call) else {
            return error(NOT_MEMBER);
        };
        let my_id = uv::get(self.member(&me), "id").clone();
        let id = match uv::get(args, "member") {
            Value::Null => my_id.clone(),
            v => v.clone(),
        };
        if !uv::eq(&id, &my_id) && !uv::eq(&my_id, self.bget("coordinator")) {
            return error(NOT_COORDINATOR);
        }
        let Some(id) = id
            .as_str()
            .filter(|id| model::valid_member_id(id) && uv::truthy(self.member(id)))
            .map(str::to_owned)
        else {
            return error("no such member");
        };
        let Some(name) = uv::get(args, "name")
            .as_str()
            .filter(|n| model::valid_name(n))
        else {
            return error("invalid name");
        };
        let name = uv::trim(name).to_owned();
        if let Some(m) = self.member_mut(&id) {
            uv::set(m, "name", Value::from(name.clone()));
        }
        self.save();
        json!({ "name": name })
    }

    /// The member's results for a run, in order (`seq` from 0); a repeat is
    /// acknowledged, not stored again.
    pub(crate) fn report(&mut self, call: &Call, args: &Value) -> Value {
        let Some((me, t)) = self.caller(call) else {
            return error(NOT_MEMBER);
        };
        let r = self.bget("run");
        if !uv::truthy(r)
            || !uv::eq(uv::get(args, "run"), uv::get(r, "id"))
            || model::run_state(r, t) == Some("done")
        {
            return error("not the current run");
        }
        let seq = uv::get(args, "seq");
        let records = uv::get(args, "records");
        if uv::int_of(seq).is_none_or(|s| s < 0) || !records.is_array() {
            return error("invalid report");
        }
        let mid = uv::get(self.member(&me), "id").clone();
        let mid_s = template(&mid);
        let run_id = template(uv::get(r, "id"));
        if let Some(run) = self.run_mut()
            && run.get("seq").is_none_or(Value::is_null)
        {
            uv::set(run, "seq", json!({}));
        }
        let last = match uv::get(uv::get(self.bget("run"), "seq"), &mid_s) {
            Value::Null => Value::from(-1),
            v => v.clone(),
        };
        if uv::le(seq, &last) {
            return json!({ "stored": false });
        }
        let mut line = ucjson::to_string(&json!({ "m": mid, "seq": seq, "records": records }));
        line.push('\n');
        if line.len() > REPORT_BYTES {
            return error("the report is too long");
        }
        let path = format!("{RUNS}/{run_id}/m-{mid_s}.jsonl");
        let have = os::size(self.root(), &path).unwrap_or(0);
        if have.saturating_add(u64::try_from(line.len()).unwrap_or(u64::MAX)) > MEMBER_BYTES {
            return error("this member has sent all a run can hold");
        }
        if !os::append(self.root(), &path, &line) {
            return error("the run is gone");
        }
        let seq = seq.clone();
        if let Some(s) = self
            .run_mut()
            .and_then(|run| run.get_mut("seq"))
            .and_then(Value::as_object_mut)
        {
            uv::set(s, &mid_s, seq);
        }
        json!({ "stored": true })
    }

    /// A WebRTC offer or answer (`sdp`), or `bye`, for another member: only
    /// while a run is on, and only to a member the run pairs it with.
    pub(crate) fn signal(&mut self, call: &Call, args: &Value) -> Value {
        let Some((me, t)) = self.caller(call) else {
            return error(NOT_MEMBER);
        };
        let my_id = uv::get(self.member(&me), "id").clone();
        let to = uv::get(args, "to");
        let Some(to_id) = to
            .as_str()
            .filter(|id| model::valid_member_id(id) && uv::truthy(self.member(id)))
            .filter(|_| !uv::eq(to, &my_id))
            .map(str::to_owned)
        else {
            return error("no such member");
        };
        let pair = uv::get(args, "pair");
        let pair_ok = pair.as_str().is_some_and(|p| {
            (1..=24).contains(&p.len())
                && p.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        });
        if !pair_ok || !uv::one_of(uv::get(args, "kind"), &["offer", "answer", "bye"]) {
            return error("invalid signal");
        }
        let sdp = uv::get(args, "sdp");
        if !sdp.is_null() && sdp.as_str().is_none_or(|s| s.len() > MAX_SDP) {
            return error("invalid sdp");
        }
        let my = template(&my_id);
        if !model::active(self.bget("run"), t) || !model::paired(self.bget("run"), &my, &to_id) {
            return error("not paired in this run");
        }
        let entry_args = (pair.clone(), uv::get(args, "kind").clone(), sdp.clone());
        let sdp_len = sdp.as_str().map_or(0, str::len);
        // `B.mailbox[a.to] ??= []`, and what it holds
        let held = {
            let Some(bench) = self.bm() else {
                return error(NOT_MEMBER);
            };
            let Some(boxes) = uv::obj_mut(bench, "mailbox") else {
                return error(NOT_MEMBER);
            };
            let slot = boxes.entry(to_id.clone()).or_insert(Value::Null);
            if slot.is_null() {
                *slot = Value::Array(Vec::new());
            }
            let queued = uv::list(slot);
            let bytes = queued
                .iter()
                .map(|q| uv::get(q, "sdp").as_str().map_or(0, str::len))
                .fold(sdp_len, usize::saturating_add);
            (queued.len(), bytes)
        };
        if held.0 >= MAILBOX || held.1 > MAILBOX_BYTES {
            return error("the member's mailbox is full");
        }
        let signal_n = match uv::get(&self.s.b, "signal_n") {
            v if uv::is_int(v) => Value::from(uv::int_of(v).unwrap_or(0).saturating_add(1)),
            v => uv::double(uv::num(v) + 1.0),
        };
        self.bset("signal_n", signal_n.clone());
        let entry = json!({
            "n": signal_n, "from": my_id, "pair": entry_args.0, "kind": entry_args.1, "sdp": entry_args.2,
        });
        if let Some(Value::Array(queue)) = self
            .bm()
            .and_then(|bench| bench.get_mut("mailbox"))
            .and_then(Value::as_object_mut)
            .and_then(|boxes| boxes.get_mut(&to_id))
        {
            queue.push(entry);
        }
        json!({ "sent": signal_n })
    }

    /// Stops the current run.
    pub(crate) fn stop(&mut self, call: &Call) -> Value {
        let Some((me, t)) = self.caller(call) else {
            return error(NOT_MEMBER);
        };
        if !model::active(self.bget("run"), t) {
            return json!({ "stopping": false });
        }
        if !uv::truthy(uv::get(self.bget("run"), "stop")) {
            let name = uv::get(self.member(&me), "name").clone();
            let path = format!("{RUNS}/{}/stop", template(uv::get(self.bget("run"), "id")));
            let text = format!("stopped by {}", template(&name));
            if let Some(r) = self.run_mut() {
                uv::set(r, "stop", json!({ "by": name, "at": uv::double(t) }));
            }
            os::write(self.root(), &path, &text);
            self.save();
        }
        json!({ "stopping": true })
    }

    pub(crate) fn leave(&mut self, call: &Call) -> Value {
        let Some((me, _)) = self.caller(call) else {
            return error(NOT_MEMBER);
        };
        let m = self.member(&me).clone();
        self.end_sessions(&[uv::get(&m, "sid")]);
        let mid = uv::get(&m, "id");
        self.forget(&template(mid));
        if uv::eq(self.bget("coordinator"), mid) {
            self.bset("coordinator", Value::Null);
        }
        self.save();
        json!({ "left": true })
    }

    /// This bench's stored runs, newest first.
    pub(crate) fn member_runs(&mut self, call: &Call) -> Value {
        if self.caller(call).is_none() {
            return error(NOT_MEMBER);
        }
        let bench = self.bget("id").clone();
        let runs: Vec<_> = self
            .stored_runs()
            .into_iter()
            .filter(|r| uv::eq(uv::get(&r.1, "bench"), &bench))
            .collect();
        json!({ "runs": self.summaries(&runs) })
    }

    pub(crate) fn member_run_get(&mut self, call: &Call, args: &Value) -> Value {
        if self.caller(call).is_none() {
            return error(NOT_MEMBER);
        }
        let run = uv::get(args, "run");
        let ours = run
            .as_str()
            .filter(|id| model::valid_run_id(id))
            .is_some_and(|id| {
                let meta = os::load_json(self.root(), &format!("{RUNS}/{id}/meta.json"));
                uv::eq(uv::get(&meta, "bench"), self.bget("id"))
            });
        if !ours {
            return error("no such run");
        }
        self.run_part(run, uv::get(args, "part"), from_arg(args))
    }

    /// Starts a run (the coordinator's): it begins [`LEAD_MS`] from now.
    pub(crate) fn start(&mut self, call: &Call, args: &Value) -> Reply {
        let Some((me, t)) = self.caller(call) else {
            return Ok(error(NOT_MEMBER));
        };
        let m = self.member(&me).clone();
        if !uv::eq(uv::get(&m, "id"), self.bget("coordinator")) {
            return Ok(error(NOT_COORDINATOR));
        }
        if model::active(self.bget("run"), t) {
            return Ok(error("a run is on"));
        }
        let s = match model::checked_schedule(uv::get(args, "schedule"), self.members()) {
            Ok(s) => s,
            Err(why) => return Ok(error(why)),
        };
        let id = self.hex(6)?;
        let dir = format!("{RUNS}/{id}");
        os::mkdir(self.root(), DIR);
        os::mkdir(self.root(), RUNS);
        os::mkdir(self.root(), &dir);
        let t0 = uv::trunc(t + LEAD_MS).unwrap_or(0);
        let end = t0.saturating_add(uv::int_of(uv::get(&s, "length")).unwrap_or(0));
        let sorted: Vec<Value> = model::by_joined(self.members())
            .into_iter()
            .cloned()
            .collect();
        let mut members = Vec::new();
        for x in &sorted {
            let link = self.link_of(uv::get(x, "ip"));
            let g = |k: &str| uv::get(x, k).clone();
            members.push(json!({
                "id": g("id"), "name": g("name"), "ip": g("ip"), "ua": g("ua"),
                "platform": g("platform"), "link": link,
            }));
        }
        let meta = json!({
            "id": id, "bench": self.bget("id"), "bench_name": self.bget("name"), "created": uv::double(t),
            "created_wall": self.env.clock.wall_secs(), "t0": t0, "end": end, "schedule": s,
            "members": members, "coordinator": uv::get(&m, "name"), "settings": self.settings(),
        });
        os::save_json(self.root(), &format!("{dir}/meta.json"), &meta);
        let who: Vec<Value> = members
            .iter()
            .map(|x| json!({ "id": uv::get(x, "id"), "ip": uv::get(x, "ip") }))
            .collect();
        let request = json!({
            "id": id, "t0": t0, "end": end, "members": who, "schedule": s,
            "options": uv::get(&s, "options"),
        });
        os::save_json(self.root(), REQUEST, &request);
        os::write(self.root(), HEARTBEAT, &model::ms_text(t));
        self.bset("heartbeat", uv::double(t));
        self.bset(
            "run",
            json!({
                "id": id, "created": uv::double(t), "t0": t0, "end": end,
                "started_by": uv::get(&m, "name"), "schedule": s,
            }),
        );
        self.bset("mailbox", json!({}));
        self.save();
        self.prune(&id);
        drop(self.env.runner.start(Cmd::new(RUNNER)));
        Ok(json!({ "run": id, "t0": t0 }))
    }

    /// Makes another member the coordinator.
    pub(crate) fn handoff(&mut self, call: &Call, args: &Value) -> Value {
        let Some((me, _)) = self.caller(call) else {
            return error(NOT_MEMBER);
        };
        if !uv::eq(uv::get(self.member(&me), "id"), self.bget("coordinator")) {
            return error(NOT_COORDINATOR);
        }
        let Some(id) = uv::get(args, "member")
            .as_str()
            .filter(|id| model::valid_member_id(id) && uv::truthy(self.member(id)))
            .map(str::to_owned)
        else {
            return error("no such member");
        };
        self.bset("coordinator", Value::from(id.clone()));
        self.save();
        json!({ "coordinator": id })
    }

    /// Takes a member off the bench (its session ends).
    pub(crate) fn kick(&mut self, call: &Call, args: &Value) -> Value {
        let Some((me, _)) = self.caller(call) else {
            return error(NOT_MEMBER);
        };
        let my_id = uv::get(self.member(&me), "id").clone();
        if !uv::eq(&my_id, self.bget("coordinator")) {
            return error(NOT_COORDINATOR);
        }
        let member = uv::get(args, "member");
        let Some(id) = member
            .as_str()
            .filter(|id| model::valid_member_id(id) && uv::truthy(self.member(id)))
            .filter(|_| !uv::eq(member, &my_id))
            .map(str::to_owned)
        else {
            return error("no such member");
        };
        let sid = uv::get(self.member(&id), "sid").clone();
        self.end_sessions(&[&sid]);
        self.forget(&id);
        self.save();
        json!({ "kicked": id })
    }
}

// ---- milkflint.bench.join ----

impl<R: Runner> Ctx<'_, R> {
    /// Whether these credentials may join; what to grant the session the
    /// CGI then creates.
    pub(crate) fn check(&mut self, args: &Value) -> Value {
        let t = self.now();
        self.tidy(t);
        if let Some(why) = model::join_args(uv::get(args, "name"), uv::get(args, "platform")) {
            return error(why);
        }
        match self.credentials(args, true) {
            Err(e) => e,
            _ => json!({ "methods": MEMBER_METHODS, "timeout": SESSION_S }),
        }
    }

    /// The session the CGI created for these credentials: a new member, or
    /// the same member again (its old session ends).
    pub(crate) fn commit(&mut self, args: &Value) -> Reply {
        let t = self.now();
        self.tidy(t);
        let Some(sid) = uv::get(args, "sid")
            .as_str()
            .filter(|s| model::valid_sid(s))
        else {
            return Ok(error("invalid session"));
        };
        let Some(ip) = uv::get(args, "ip").as_str().filter(|s| model::valid_ip(s)) else {
            return Ok(error("invalid address"));
        };
        if let Some(why) = model::join_args(uv::get(args, "name"), uv::get(args, "platform")) {
            return Ok(error(why));
        }
        let existing = match self.credentials(args, false) {
            Err(e) => return Ok(e),
            Ok(m) => m,
        };
        let ua = uv::get(args, "ua").as_str().map(model::user_agent);
        let id = if let Some(id) = existing {
            let old = uv::get(self.member(&id), "sid").clone();
            self.end_sessions(&[&old]);
            if let Some(m) = self.member_mut(&id) {
                uv::set(m, "sid", Value::from(sid));
                uv::set(m, "ip", Value::from(ip));
                if let Some(ua) = ua {
                    uv::set(m, "ua", Value::from(ua));
                }
                uv::set(m, "seen", uv::double(t));
            }
            id
        } else {
            let n = self.bget("next_member").clone();
            let next = uv::int_of(&n).map_or_else(
                || uv::double(uv::num(&n) + 1.0),
                |i| Value::from(i.saturating_add(1)),
            );
            self.bset("next_member", next);
            let id = format!("m{}", template(&n));
            let given = uv::get(args, "name");
            let name = if let Value::String(own) = given {
                own.clone()
            } else {
                let leases = self.root().read_or_empty("/tmp/dhcp.leases");
                model::lease_name(&leases, ip)
                    .or_else(|| uv::get(args, "platform").as_str().map(str::to_owned))
                    .unwrap_or_else(|| format!("Device {}", uc::substr(&id, 1, None)))
            };
            let name = uv::trim(&name).to_owned();
            let taken: Vec<Value> = self
                .members()
                .values()
                .map(|x| uv::get(x, "name").clone())
                .collect();
            let name =
                model::unique_name(&name, !given.is_null(), &taken.iter().collect::<Vec<_>>());
            let key = self.hex(8)?;
            let m = json!({
                "id": id, "sid": sid, "key": key, "ip": ip, "ua": ua, "platform": uv::get(args, "platform"),
                "name": name, "joined": uv::double(t), "seen": uv::double(t), "visible": true,
                "clock_us": null, "phase": -1, "note": null,
            });
            if let Some(b) = self.bm()
                && let Some(members) = uv::obj_mut(b, "members")
            {
                uv::set(members, &id, m);
            }
            id
        };
        self.s.links_at = -1e9;
        self.save();
        let m = self.member(&id);
        Ok(json!({
            "member": uv::get(m, "id"), "key": uv::get(m, "key"), "bench": self.bget("id"),
            "name": uv::get(m, "name"),
        }))
    }
}

// ---- The objects ----

/// Serves `bench`'s three objects.
pub fn objects_with<R: Runner + 'static>(bench: Bench<R>) -> Vec<Object> {
    let b = Arc::new(bench);
    let admin = Object::new("milkflint.bench")
        .method_on(&b, "status", NO_ARGS, |b, _c, _a: Value| async move {
            Ok(b.ctx().status())
        })
        .method_on(&b, "create", wire::CREATE, |b, _c, a: Value| async move {
            b.ctx().create(&a)
        })
        .method_on(&b, "close", NO_ARGS, |b, _c, _a: Value| async move {
            Ok(b.ctx().close())
        })
        .method_on(&b, "rotate", NO_ARGS, |b, _c, _a: Value| async move {
            b.ctx().rotate()
        })
        .method_on(
            &b,
            "coordinate",
            wire::MEMBER,
            |b, _c, a: Value| async move { Ok(b.ctx().coordinate(&a)) },
        )
        .method_on(&b, "runs", NO_ARGS, |b, _c, _a: Value| async move {
            Ok(b.ctx().runs())
        })
        .method_on(&b, "run_get", wire::RUN_GET, |b, _c, a: Value| async move {
            Ok(b.ctx().run_get(&a))
        })
        .method_on(&b, "run_delete", wire::RUN, |b, _c, a: Value| async move {
            Ok(b.ctx().run_delete(&a))
        });
    let member = Object::new("milkflint.bench.member")
        .method_on(&b, "sync", NO_ARGS, |b, c, _a: Value| async move {
            Ok(b.ctx().sync(&c))
        })
        .method_on(&b, "poll", wire::POLL, |b, c, a: Value| async move {
            Ok(b.ctx().poll(&c, &a))
        })
        .method_on(&b, "rename", wire::RENAME, |b, c, a: Value| async move {
            Ok(b.ctx().rename(&c, &a))
        })
        .method_on(&b, "report", wire::REPORT, |b, c, a: Value| async move {
            Ok(b.ctx().report(&c, &a))
        })
        .method_on(&b, "signal", wire::SIGNAL, |b, c, a: Value| async move {
            Ok(b.ctx().signal(&c, &a))
        })
        .method_on(&b, "stop", NO_ARGS, |b, c, _a: Value| async move {
            Ok(b.ctx().stop(&c))
        })
        .method_on(&b, "leave", NO_ARGS, |b, c, _a: Value| async move {
            Ok(b.ctx().leave(&c))
        })
        .method_on(&b, "runs", NO_ARGS, |b, c, _a: Value| async move {
            Ok(b.ctx().member_runs(&c))
        })
        .method_on(&b, "run_get", wire::RUN_GET, |b, c, a: Value| async move {
            Ok(b.ctx().member_run_get(&c, &a))
        })
        .method_on(&b, "start", wire::START, |b, c, a: Value| async move {
            b.ctx().start(&c, &a)
        })
        .method_on(&b, "handoff", wire::MEMBER, |b, c, a: Value| async move {
            Ok(b.ctx().handoff(&c, &a))
        })
        .method_on(&b, "kick", wire::MEMBER, |b, c, a: Value| async move {
            Ok(b.ctx().kick(&c, &a))
        });
    let join = Object::new("milkflint.bench.join")
        .method_on(&b, "check", wire::CHECK, |b, _c, a: Value| async move {
            Ok(b.ctx().check(&a))
        })
        .method_on(&b, "commit", wire::COMMIT, |b, _c, a: Value| async move {
            b.ctx().commit(&a)
        });
    vec![admin, member, join]
}

/// The feature's objects, on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Bench::new(Env::system()))
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "tests"
)]
mod tests {
    use super::*;
    use std::time::Duration;

    use milkflint_sys::FakeRunner;
    use milkflint_ubus::Bus;
    use milkflint_ubus::testing::FakeUbusd;

    use crate::links::tests::vm_like;

    /// The router's clock, moved by hand.
    #[derive(Debug)]
    struct Clock(Mutex<f64>);

    impl BenchClock for Clock {
        fn now_ms(&self) -> f64 {
            *self.0.lock().unwrap()
        }
        fn wall_ms(&self) -> f64 {
            1.7e12 + self.now_ms()
        }
        fn wall_secs(&self) -> i64 {
            1_700_000_000
        }
    }

    /// Bytes that count up: tokens, codes and ids differ, and repeat each run.
    #[derive(Debug, Default)]
    struct Counting(Mutex<u8>);

    impl Entropy for Counting {
        fn bytes(&self, n: usize) -> Option<Vec<u8>> {
            let mut c = self.0.lock().unwrap();
            Some(
                (0..n)
                    .map(|_| {
                        *c = c.wrapping_add(1);
                        *c
                    })
                    .collect(),
            )
        }
    }

    struct Fixture {
        dir: tempfile::TempDir,
        clock: Arc<Clock>,
        runner: Arc<FakeRunner>,
        _ubusd: FakeUbusd,
        server: Bus,
        client: Bus,
    }

    impl Fixture {
        async fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir(dir.path().join("tmp")).unwrap();
            let clock = Arc::new(Clock(Mutex::new(5_000_000.0)));
            let runner = Arc::new(FakeRunner::new());
            let env = Env {
                root: Root::at(dir.path()),
                runner: Arc::clone(&runner),
                clock: Arc::<Clock>::clone(&clock),
                entropy: Arc::new(Counting::default()),
                net: Arc::new(vm_like()),
            };
            let ubusd = FakeUbusd::start().unwrap();
            let server = Bus::start_at(ubusd.path(), objects_with(Bench::new(env)));
            server.connected(Duration::from_secs(5)).await.unwrap();
            let client = Bus::start_at(ubusd.path(), Vec::new());
            client.connected(Duration::from_secs(5)).await.unwrap();
            Self {
                dir,
                clock,
                runner,
                _ubusd: ubusd,
                server,
                client,
            }
        }

        async fn call(&self, object: &str, method: &str, args: Value) -> Value {
            self.client.call(object, method, &args).await.unwrap()
        }

        /// A member's call, through its session.
        async fn member(&self, sid: &str, method: &str, args: Value) -> Value {
            let mut a = args;
            uv::set(a.as_object_mut().unwrap(), "ubus_rpc_session", json!(sid));
            self.call("milkflint.bench.member", method, a).await
        }

        fn read(&self, path: &str) -> Option<String> {
            Root::at(self.dir.path()).read(path).unwrap()
        }

        fn started(&self) -> Vec<String> {
            self.runner.seen().iter().map(Cmd::display).collect()
        }

        fn later(&self, ms: f64) {
            *self.clock.0.lock().unwrap() += ms;
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            self.client.stop();
            self.server.stop();
        }
    }

    const SID: &str = "0123456789abcdef0123456789abcdef";
    const SID2: &str = "fedcba9876543210fedcba9876543210";

    #[tokio::test]
    async fn a_member_joins_and_joins_again() {
        let f = Fixture::new().await;
        let b = f
            .call(
                "milkflint.bench",
                "create",
                json!({ "name": "Lab", "replace": true }),
            )
            .await;
        let token = b["bench"]["token"].as_str().unwrap().to_owned();
        assert_eq!(b["bench"]["name"], "Lab");
        assert_eq!(b["bench"]["members"], json!([]));

        // the CGI's checks, then the session it made
        let ok = f
            .call("milkflint.bench.join", "check", json!({ "token": token }))
            .await;
        assert_eq!(ok, json!({ "methods": MEMBER_METHODS, "timeout": 60 }));
        let wrong = f
            .call("milkflint.bench.join", "check", json!({ "token": "nope" }))
            .await;
        assert_eq!(wrong, json!({ "error": "invalid token" }));
        let joined = f
            .call(
                "milkflint.bench.join",
                "commit",
                json!({ "token": token, "sid": SID, "ip": "192.168.1.2", "ua": "UA", "platform": "Mac" }),
            )
            .await;
        assert_eq!(joined["member"], "m1");
        assert_eq!(joined["name"], "Mac");
        let key = joined["key"].as_str().unwrap().to_owned();
        assert_eq!(key.len(), 16);
        // the member again with its key: the same member, its old session ended
        let again = f
            .call(
                "milkflint.bench.join",
                "commit",
                json!({ "member": "m1", "key": key, "sid": SID2, "ip": "192.168.1.2" }),
            )
            .await;
        assert_eq!(again["member"], "m1");
        assert_eq!(
            f.started(),
            [format!("/usr/libexec/milkflint/bench-sessions {SID}")]
        );
        assert_eq!(
            f.member(SID, "sync", json!({})).await,
            json!({ "error": NOT_MEMBER })
        );
        assert_eq!(
            f.member(SID2, "sync", json!({})).await,
            json!({ "now": 5_000_000.0 })
        );
    }

    /// A bench with one member (`m1`, "Mac", session `SID`).
    async fn one_member() -> Fixture {
        let f = Fixture::new().await;
        let b = f
            .call("milkflint.bench", "create", json!({ "name": "Lab" }))
            .await;
        let token = b["bench"]["token"].clone();
        let joined = f
            .call(
                "milkflint.bench.join",
                "commit",
                json!({ "token": token, "sid": SID, "ip": "192.168.1.2", "platform": "Mac" }),
            )
            .await;
        assert_eq!(joined["member"], "m1");
        f
    }

    #[tokio::test]
    async fn a_run_from_its_start_to_the_bench_closing() {
        let f = one_member().await;
        // only the coordinator starts a run
        let plan = json!({ "schedule": { "name": "t", "dry": true, "options": { "endpoint": "dev" },
            "phases": [{ "kind": "idle", "start": 0, "dur": 3000, "roles": {} }] } });
        assert_eq!(
            f.member(SID, "start", plan.clone()).await,
            json!({ "error": NOT_COORDINATOR })
        );
        assert_eq!(
            f.call("milkflint.bench", "coordinate", json!({ "member": "m1" }))
                .await["bench"]["coordinator"],
            "m1"
        );
        let run = f.member(SID, "start", plan.clone()).await;
        let id = run["run"].as_str().unwrap().to_owned();
        assert_eq!(run["t0"], 5_004_000);
        assert_eq!(
            f.started().last().unwrap(),
            "/usr/libexec/milkflint/bench-runner"
        );
        let req: Value = serde_json::from_str(&f.read(REQUEST).unwrap()).unwrap();
        assert_eq!(
            (req["id"].as_str(), &req["t0"], &req["end"]),
            (Some(id.as_str()), &json!(5_004_000), &json!(5_007_000))
        );
        assert_eq!(req["members"], json!([{ "id": "m1", "ip": "192.168.1.2" }]));
        assert_eq!(f.read(HEARTBEAT).as_deref(), Some("5000000"));
        let meta: Value =
            serde_json::from_str(&f.read(&format!("{RUNS}/{id}/meta.json")).unwrap()).unwrap();
        assert_eq!(meta["members"][0]["link"]["kind"], "wired");
        assert_eq!(
            f.member(SID, "start", plan).await,
            json!({ "error": "a run is on" })
        );

        // a member stops it: the runner's stop file
        f.later(1000.0);
        assert_eq!(
            f.member(SID, "stop", json!({})).await,
            json!({ "stopping": true })
        );
        assert_eq!(
            f.read(&format!("{RUNS}/{id}/stop")).as_deref(),
            Some("stopped by Mac")
        );
        std::fs::write(
            f.dir
                .path()
                .join(format!("tmp/milkflint-bench/runs/{id}/end.json")),
            r#"{"reason":"stopped by Mac","at":5001000.5}"#,
        )
        .unwrap();
        let runs = f.call("milkflint.bench", "runs", json!({})).await;
        assert_eq!(runs["runs"][0]["ended"], "stopped by Mac");
        assert_eq!(runs["runs"][0]["dry"], true);

        // it leaves; the bench closes
        assert_eq!(
            f.member(SID, "leave", json!({})).await,
            json!({ "left": true })
        );
        assert_eq!(
            f.started().last().unwrap(),
            &format!("/usr/libexec/milkflint/bench-sessions {SID}")
        );
        assert_eq!(
            f.call("milkflint.bench", "close", json!({})).await,
            json!({ "closed": true })
        );
        assert_eq!(
            f.call("milkflint.bench", "status", json!({})).await["bench"],
            Value::Null
        );
        assert_eq!(f.read(STATE), None);
    }

    #[tokio::test]
    async fn wrong_codes_disable_the_code() {
        let f = Fixture::new().await;
        let b = f
            .call("milkflint.bench", "create", json!({ "name": "Lab" }))
            .await;
        let code = b["bench"]["code"].as_str().unwrap().to_owned();
        // typed as people type it: lower case, a space
        let typed = format!("{} {}", &code[..4], &code[4..]).to_lowercase();
        assert_eq!(
            f.call("milkflint.bench.join", "check", json!({ "code": typed }))
                .await["timeout"],
            60
        );
        for i in 1..10 {
            let r = f
                .call(
                    "milkflint.bench.join",
                    "check",
                    json!({ "code": "AAAAAAAA" }),
                )
                .await;
            assert_eq!(r, json!({ "error": "invalid code" }), "{i}");
        }
        let r = f
            .call(
                "milkflint.bench.join",
                "check",
                json!({ "code": "AAAAAAAA" }),
            )
            .await;
        assert_eq!(r, json!({ "error": "code disabled" }));
        let r = f
            .call("milkflint.bench.join", "check", json!({ "code": code }))
            .await;
        assert_eq!(r, json!({ "error": "code disabled" }));
        // a new code forgives them
        let rotated = f.call("milkflint.bench", "rotate", json!({})).await;
        let code = rotated["bench"]["code"].as_str().unwrap().to_owned();
        assert_eq!(
            f.call("milkflint.bench.join", "check", json!({ "code": code }))
                .await["timeout"],
            60
        );
        // and the bench, read again from its file, is the same
        let state: Value = serde_json::from_str(&f.read(STATE).unwrap()).unwrap();
        assert_eq!(state["code"], json!(code));
    }

    #[tokio::test]
    async fn a_stored_runs_pages() {
        let f = Fixture::new().await;
        let dir = f.dir.path().join("tmp/milkflint-bench/runs/0a1b2c3d4e5f");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("meta.json"), r#"{"id":"0a1b2c3d4e5f","bench_name":"Lab","created_wall":5,"schedule":{"name":"p","length":3000},"members":[{"name":"Mac"}]}"#).unwrap();
        std::fs::write(dir.join("router.jsonl"), "{\"t\":1}\n{\"t\":2}\n{\"t\":3").unwrap();
        let page = f
            .call(
                "milkflint.bench",
                "run_get",
                json!({ "run": "0a1b2c3d4e5f", "part": "router", "from": 0 }),
            )
            .await;
        // whole lines, as the file has them; the page is the whole file
        assert_eq!(
            page,
            json!({ "lines": ["{\"t\":1}", "{\"t\":2}", "{\"t\":3"], "next": null })
        );
        let rest = f
            .call(
                "milkflint.bench",
                "run_get",
                json!({ "run": "0a1b2c3d4e5f", "part": "router", "from": 8 }),
            )
            .await;
        assert_eq!(rest["lines"], json!(["{\"t\":2}", "{\"t\":3"]));
        let bad = f
            .call(
                "milkflint.bench",
                "run_get",
                json!({ "run": "../../etc", "part": "router" }),
            )
            .await;
        assert!(bad["error"].is_string(), "{bad}");
        assert_eq!(
            f.call(
                "milkflint.bench",
                "run_delete",
                json!({ "run": "0a1b2c3d4e5f" })
            )
            .await["deleted"],
            true
        );
        assert!(!dir.exists());
    }
}
