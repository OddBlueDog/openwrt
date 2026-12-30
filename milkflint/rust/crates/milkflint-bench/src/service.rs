//! The three objects and the bench they share.
//!
//! The bench is kept in memory and in [`STATE`] as the plugin kept it:
//! read once when the process starts (members go on with their sessions,
//! which are rpcd's), saved after each change that matters
//! (polls and the admin's status at most every 10 s; reports and signals
//! only with the next save). Reports are also in the run's files, which
//! give us their last numbers after a restart. One call at a time changes it, as rpcd ran
//! the plugin's calls one after another. Times are the router's monotonic
//! clock in ms, which NTP can't step.

mod admin;
mod join;
mod member;
mod runs;
mod settings;

use std::sync::{Arc, Mutex, MutexGuard};

use milkflint_core::uc;
use milkflint_sys::{Cmd, Host, Root, Runner, SystemRunner};
use milkflint_ubus::{HandlerError, NO_ARGS, Object};
use serde_json::{Map, Value, json};

use crate::links::{self, Net, SystemNet};
use crate::model::{self, AWAY_MS, BENCH_MS, DIR, IDLE_MS, RUNNER_START_MS, RUNS, SESSIONS, STATE};
use crate::os::{self, Entropy, SystemEntropy};
use crate::uv::{self, NULL};
use crate::wire;

/// More signals than members send between two saves (10 s).
const UNSAVED_SIGNALS: i64 = 10_000;

/// What the bench runs on (fakes in tests).
#[derive(Debug)]
pub struct Env<R: Runner = SystemRunner> {
    pub host: Host<R>,
    pub entropy: Arc<dyn Entropy>,
    pub net: Arc<dyn Net>,
}

impl Env<SystemRunner> {
    /// The router itself.
    pub fn system() -> Self {
        let host = Host::system();
        Self {
            entropy: Arc::new(SystemEntropy),
            net: Arc::new(SystemNet::default()),
            host,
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
        let b = match os::load_json(&env.host.root, STATE) {
            Value::Object(mut b) => {
                runs::recover_reports(&env.host.root, &mut b);
                // members pass over the numbers they've seen, some of them
                // given out since the last save
                let saved = b.get("signal_n").and_then(uv::int_of).unwrap_or(0);
                uv::set(
                    &mut b,
                    "signal_n",
                    json!(saved.saturating_add(UNSAVED_SIGNALS)),
                );
                Value::Object(b)
            }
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

impl<R: Runner> Ctx<'_, R> {
    const fn root(&self) -> &Root {
        &self.env.host.root
    }

    fn now(&self) -> f64 {
        os::now_ms(self.env.host.clock.as_ref())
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
        uv::put(self.bm(), k, v);
    }

    fn members(&self) -> &Map<String, Value> {
        uv::obj(self.bget("members"))
    }

    fn member(&self, id: &str) -> &Value {
        self.members().get(id).unwrap_or(&NULL)
    }

    /// The bench's object `k`, made when there's none.
    fn bobj(&mut self, k: &str) -> Option<&mut Map<String, Value>> {
        uv::obj_mut(self.bm()?, k)
    }

    /// `B.members[id][k] = v`.
    fn mset(&mut self, id: &str, k: &str, v: Value) {
        let member = self.bobj("members").and_then(|m| m.get_mut(id));
        uv::put(member.and_then(Value::as_object_mut), k, v);
    }

    /// `B.run[k] = v`.
    fn rset(&mut self, k: &str, v: Value) {
        uv::put(self.bobj("run"), k, v);
    }

    /// The member `id` names, if there's one.
    fn named(&self, id: &Value) -> Option<String> {
        id.as_str()
            .filter(|id| model::valid_member_id(id) && uv::truthy(self.member(id)))
            .map(str::to_owned)
    }

    fn random(&self, n: usize) -> Result<Vec<u8>, HandlerError> {
        self.env
            .entropy
            .bytes(n)
            .ok_or_else(|| HandlerError::unknown("no random bytes"))
    }

    fn hex(&self, n: usize) -> Result<String, HandlerError> {
        self.random(n).map(|b| model::hex(&b))
    }

    fn save(&mut self) {
        self.root().mkdir(DIR, 0o700);
        if self.s.b.is_object() {
            os::save_json(self.root(), STATE, &self.s.b);
        } else {
            self.root().remove(STATE);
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
            drop(self.env.host.runner.start(Cmd::new(SESSIONS).args(ok)));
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
        let pid = uv::int_of(uv::get(run, "pid"))
            .or_else(|| os::pid_file(self.root(), &format!("{dir}/runner.pid")));
        // looked for before what it said: it says how the run ended, then goes
        let gone = pid.is_some_and(|p| !os::runner_alive(self.root(), p));
        let end_file = format!("{dir}/end.json");
        let mut ended = os::load_json(self.root(), &end_file);
        if !uv::truthy(&ended) {
            let why = if gone {
                "the router stopped recording unexpectedly"
            } else if pid.is_none() && t - uv::num(uv::get(run, "created")) > RUNNER_START_MS {
                "the router's recorder didn't start"
            } else if t > uv::num(uv::get(run, "end")) + 60000.0 {
                "the run went past its end"
            } else {
                self.rset("pid", json!(pid));
                return;
            };
            ended = json!({ "reason": why, "at": uv::double(t) });
            os::save_json(self.root(), &end_file, &ended);
        }
        if let Some(e) = ended.as_object_mut()
            && e.get("at").is_none_or(Value::is_null)
        {
            uv::set(e, "at", uv::double(t));
        }
        self.rset("ended", ended);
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
        for k in ["members", "mailbox"] {
            drop(self.bobj(k).and_then(|o| o.shift_remove(id)));
        }
    }

    fn link_of(&mut self, ip: &Value) -> Value {
        let t = self.now();
        if t - self.s.links_at > 5000.0 {
            let ips: Vec<_> = self.members().values().map(|m| uv::get(m, "ip")).collect();
            self.s.links = links::refresh(self.env.net.as_ref(), self.root(), &ips);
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
}

// ---- The objects ----

/// The feature's objects, on `env`.
pub fn objects_with<R: Runner + 'static>(env: Env<R>) -> Vec<Object> {
    let b = Arc::new(Bench::new(env));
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
    objects_with(Env::system())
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
mod tests;
