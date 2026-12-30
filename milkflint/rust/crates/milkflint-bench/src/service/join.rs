//! `milkflint.bench.join`: the join CGI's checks, and the member it makes.

use milkflint_core::uc;
use milkflint_sys::Runner;
use serde_json::{Value, json};

use super::{Ctx, Reply, template};
use crate::model::{
    self, MAX_CODE_FAILURES, MAX_MEMBERS, MEMBER_METHODS, NOT_MEMBER, SESSION_S, error,
};
use crate::uv;

impl<R: Runner> Ctx<'_, R> {
    /// Whether too many wrong codes were typed.
    pub(super) fn code_disabled(&self) -> bool {
        uv::num(self.bget("code_failures")) >= uv::f(MAX_CODE_FAILURES)
    }

    /// The member a join's credentials name (`Some`), a new member's
    /// go-ahead (`None`), or why not; counts wrong codes.
    fn credentials(&mut self, a: &Value, count: bool) -> Result<Option<String>, Value> {
        if self.b().is_none() {
            return Err(error("no bench is open"));
        }
        let (member, key) = (uv::get(a, "member"), uv::get(a, "key"));
        if !member.is_null() || !key.is_null() {
            return self
                .named(member)
                .filter(|id| model::secret_matches(key, uv::get(self.member(id), "key")))
                .map(Some)
                .ok_or_else(|| error(NOT_MEMBER));
        }
        let (token, code) = (uv::get(a, "token"), uv::get(a, "code"));
        if !token.is_null() {
            if !model::secret_matches(token, self.bget("token")) {
                return Err(error("invalid token"));
            }
        } else if !code.is_null() {
            if self.code_disabled() {
                return Err(error("code disabled"));
            }
            let right = code.as_str().is_some_and(|c| {
                c.len() <= 16
                    && model::secret_matches(&Value::from(model::typed_code(c)), self.bget("code"))
            });
            if !right {
                if count {
                    let next = uv::plus_one(self.bget("code_failures"));
                    self.bset("code_failures", next);
                    self.save();
                }
                return Err(error(if self.code_disabled() {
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
            self.mset(&id, "sid", Value::from(sid));
            self.mset(&id, "ip", Value::from(ip));
            if let Some(ua) = ua {
                self.mset(&id, "ua", Value::from(ua));
            }
            self.mset(&id, "seen", uv::double(t));
            id
        } else {
            let n = self.bget("next_member").clone();
            self.bset("next_member", uv::plus_one(&n));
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
            uv::put(self.bobj("members"), &id, m);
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
