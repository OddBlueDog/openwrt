//! `milkflint.bench.member`: what a joined device may do; start, handoff and
//! kick only for the coordinator.

use milkflint_sys::{Cmd, Runner};
use milkflint_ubus::Call;
use serde_json::{Value, json};

use super::{Ctx, Reply, template};
use crate::model::{
    self, DIR, HEARTBEAT, LEAD_MS, MAILBOX, MAILBOX_BYTES, MAX_PHASES, MAX_SDP, MEMBER_BYTES,
    NOT_COORDINATOR, NOT_MEMBER, REPORT_BYTES, REQUEST, RUNNER, RUNS, error,
};
use crate::os;
use crate::uv::{self, NULL};

impl<R: Runner> Ctx<'_, R> {
    /// Every member call's start: the bench tidied, then the caller.
    fn caller(&mut self, call: &Call) -> Option<(String, f64)> {
        let t = self.now();
        self.tidy(t);
        self.sid_member(call.session()).map(|m| (m, t))
    }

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
        self.mset(&id, "seen", uv::double(t));
        if visible.is_boolean() {
            self.mset(&id, "visible", visible);
        }
        if let Some(v) = clock_us {
            self.mset(&id, "clock_us", Value::from(v));
        }
        if let Some(p) = phase {
            self.mset(&id, "phase", Value::from(p));
        }
        if let Some(n) = note {
            self.mset(&id, "note", Value::from(n));
        }
        self.mset(&id, "live", live);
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
        let boxed: Vec<Value> = uv::list(uv::get(self.bget("mailbox"), &mid_s))
            .iter()
            .filter(|s| uv::int_of(uv::get(s, "n")).is_some_and(|n| n > after))
            .cloned()
            .collect();
        uv::put(self.bobj("mailbox"), &mid_s, Value::Array(boxed.clone()));
        if t - self.s.saved_at > 10000.0 {
            self.save();
        }
        let r = self.bget("run").clone();
        let with_schedule = uv::truthy(&r) && !uv::eq(uv::get(args, "run"), uv::get(&r, "id"));
        let mut run = model::run_info(&r, t, with_schedule);
        // a page opened again during a run counts on from the reports before
        if with_schedule && let Some(o) = run.as_object_mut() {
            let last = uv::int_of(uv::get(uv::get(&r, "seq"), &id));
            let next = last.map_or(0, |n| n.saturating_add(1));
            uv::set(o, "next_seq", json!(next));
        }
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
                "code_disabled": coord.then(|| self.code_disabled()),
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
        let Some(id) = self.named(&id) else {
            return error("no such member");
        };
        let Some(name) = uv::get(args, "name")
            .as_str()
            .filter(|n| model::valid_name(n))
        else {
            return error("invalid name");
        };
        let name = uv::trim(name).to_owned();
        self.mset(&id, "name", Value::from(name.clone()));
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
        let records = uv::get(args, "records");
        let Some(seq) = uv::int_of(uv::get(args, "seq")).filter(|s| *s >= 0 && records.is_array())
        else {
            return error("invalid report");
        };
        let last = uv::int_of(uv::get(uv::get(r, "seq"), &me));
        if last.is_some_and(|last| seq <= last) {
            return json!({ "stored": false });
        }
        let line = os::json_line(&json!({ "m": me, "seq": seq, "records": records }));
        if line.len() > REPORT_BYTES {
            return error("the report is too long");
        }
        let path = format!("{RUNS}/{}/m-{me}.jsonl", template(uv::get(r, "id")));
        let have = os::size(self.root(), &path);
        if have.saturating_add(u64::try_from(line.len()).unwrap_or(u64::MAX)) > MEMBER_BYTES {
            return error("this member has sent all a run can hold");
        }
        if !os::Lines::open(self.root(), &path).add(&line) {
            return error("the run is gone");
        }
        let sent = self.bobj("run").and_then(|run| uv::obj_mut(run, "seq"));
        uv::put(sent, &me, json!(seq));
        json!({ "stored": true })
    }

    /// A WebRTC offer or answer (`sdp`), or `bye`, for another member: only
    /// while a run is on, and only to a member the run pairs it with.
    pub(crate) fn signal(&mut self, call: &Call, args: &Value) -> Value {
        let Some((me, t)) = self.caller(call) else {
            return error(NOT_MEMBER);
        };
        let my_id = uv::get(self.member(&me), "id").clone();
        let Some(to) = self.named(uv::get(args, "to")).filter(|id| *id != me) else {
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
        if !model::active(self.bget("run"), t) || !model::paired(self.bget("run"), &me, &to) {
            return error("not paired in this run");
        }
        let queued = uv::list(uv::get(self.bget("mailbox"), &to));
        let bytes = queued
            .iter()
            .chain([args])
            .map(|q| uv::get(q, "sdp").as_str().map_or(0, str::len))
            .fold(0_usize, usize::saturating_add);
        if queued.len() >= MAILBOX || bytes > MAILBOX_BYTES {
            return error("the member's mailbox is full");
        }
        let signal_n = uv::plus_one(self.bget("signal_n"));
        self.bset("signal_n", signal_n.clone());
        let entry = json!({
            "n": signal_n, "from": my_id, "pair": pair, "kind": uv::get(args, "kind"), "sdp": sdp,
        });
        let queue = self.bobj("mailbox").and_then(|b| b.get_mut(&to));
        if let Some(Value::Array(queue)) = queue {
            queue.push(entry);
        } else {
            uv::put(self.bobj("mailbox"), &to, json!([entry]));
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
            self.rset("stop", json!({ "by": name, "at": uv::double(t) }));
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
        let ours = self.stored(uv::get(args, "run")).is_some_and(|id| {
            let meta = os::load_json(self.root(), &format!("{RUNS}/{id}/meta.json"));
            uv::eq(uv::get(&meta, "bench"), self.bget("id"))
        });
        if !ours {
            return error("no such run");
        }
        self.run_part(args)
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
        for d in [DIR, RUNS, &dir] {
            self.root().mkdir(d, 0o700);
        }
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
            "created_wall": self.env.host.now(), "t0": t0, "end": end, "schedule": s,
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
        drop(self.env.host.runner.start(Cmd::new(RUNNER)));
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
        let Some(id) = self.named(uv::get(args, "member")) else {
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
        if !uv::eq(uv::get(self.member(&me), "id"), self.bget("coordinator")) {
            return error(NOT_COORDINATOR);
        }
        let Some(id) = self.named(uv::get(args, "member")).filter(|id| *id != me) else {
            return error("no such member");
        };
        let sid = uv::get(self.member(&id), "sid").clone();
        self.end_sessions(&[&sid]);
        self.forget(&id);
        self.save();
        json!({ "kicked": id })
    }
}
