//! `milkflint.bench`: the admin opens, closes and looks after the bench, and
//! reads the stored runs.

use milkflint_sys::Runner;
use milkflint_ubus::HandlerError;
use serde_json::{Value, json};

use super::{Ctx, Reply};
use crate::model::{self, BENCH_MS, IDLE_MS, error};
use crate::uv;

fn new_bench<R: Runner>(c: &Ctx<'_, R>, name: &str, t: f64) -> Result<Value, HandlerError> {
    let id = c.hex(6)?;
    let token = model::token_from(&c.random(16)?);
    let code = model::code_from(&c.random(5)?);
    Ok(json!({
        "id": id, "name": name, "opened": uv::double(t), "opened_wall": c.env.host.now(),
        "token": token, "code": code, "code_failures": 0, "coordinator": null,
        "coordinator_seen": uv::double(t), "members": {}, "next_member": 1, "mailbox": {},
        "signal_n": 0, "run": null,
    }))
}

impl<R: Runner> Ctx<'_, R> {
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
                "code_disabled": self.code_disabled(),
                "coordinator": g("coordinator"), "members": members,
                "run": model::run_info(self.bget("run"), t, false),
            }
        })
    }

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
        let Some(id) = self.named(uv::get(args, "member")) else {
            return error("no such member");
        };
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
        self.run_part(args)
    }

    pub(crate) fn run_delete(&mut self, args: &Value) -> Value {
        let t = self.now();
        self.tidy(t);
        let Some(id) = self.stored(uv::get(args, "run")) else {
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
