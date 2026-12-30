//! ubus handlers and I/O helpers for `milkflint.devicecontrol`.

use std::collections::BTreeMap;
use std::io;
use std::ops::Deref;
use std::sync::Arc;
use std::time::Duration;

use indexmap::IndexMap;
use milkflint_core::fs::FileLock;
use milkflint_core::{uc, ucjson};
use milkflint_sys::nft::{BatchSender, SystemNft};
use milkflint_sys::signal::{Signal, send_pid};
use milkflint_sys::tz::Tz;
use milkflint_sys::uci::UciValue;
use milkflint_sys::{Cmd, Host, Runner, SystemRunner, conntrack, netlink};
use milkflint_ubus::{Call, HandlerError, NO_ARGS, Object};
use serde_json::{Map, Value, json};
use tokio::task::JoinError;
use tracing::warn;

use super::budget::{Period, Usage};
use super::controls::Time;
use super::limits::{self, Book, Config, Traffic};
use super::model::{
    self, CLOCK_PATH, CLOCK_SET_PATH, Override, PAUSED_SET, PID_PATH, RUN_DIR, STATE_PATH, State,
    TODAY_PATH,
};
use super::wire::{
    APPS_POLICY, AppsArgs, END_POLICY, EXTRA_POLICY, EndArgs, MINUTES_POLICY, MinutesArgs,
    PAUSE_POLICY, RESUME_POLICY, ResumeArgs, TARGET_POLICY, TargetArgs, UntilArgs,
};
use crate::apps::Catalog;
use crate::dnsfilter::policies::is_person;

/// Where Device control's handlers and service reach the system.
#[derive(Debug)]
pub struct Env<R = SystemRunner> {
    /// Files, programs and time.
    pub host: Host<R>,
    /// The firewall's sets.
    pub nft: Arc<dyn BatchSender>,
}

impl<R> Clone for Env<R> {
    fn clone(&self) -> Self {
        Self {
            host: self.host.clone(),
            nft: Arc::clone(&self.nft),
        }
    }
}

impl<R> Deref for Env<R> {
    type Target = Host<R>;

    fn deref(&self) -> &Host<R> {
        &self.host
    }
}

impl Env<SystemRunner> {
    /// The router's.
    pub fn system() -> Self {
        Self {
            host: Host::system(),
            nft: Arc::new(SystemNft),
        }
    }
}

/// Whether the firewall took a change to its sets; why it didn't is logged.
fn taken(op: &str, devices: usize, sent: &io::Result<()>) -> bool {
    if let Err(e) = sent {
        let errno = e.raw_os_error();
        warn!("device-control op={op} devices={devices} errno={errno:?} error={e}");
    }
    sent.is_ok()
}

impl<R: Runner> Env<R> {
    pub fn offset(&self, t: i64) -> i64 {
        Tz::load(&self.root).offset(t)
    }

    pub fn load_state(&self, now: i64) -> State {
        self.checked_state(now).unwrap_or_default()
    }

    // A missing file means no overrides. An unreadable or malformed
    // file must never be used to flush the firewall or replace the file.
    pub(super) fn checked_state(&self, now: i64) -> Option<State> {
        let Some(text) = self.root.read(STATE_PATH).ok()? else {
            return Some(State::default());
        };
        let raw: Value = serde_json::from_str(&text).ok()?;
        if !raw.is_object()
            || ["paused", "extra", "block_apps", "allow_apps"]
                .iter()
                .any(|key| raw.get(*key).is_some_and(|v| !v.is_object()))
        {
            return None;
        }
        Some(State::from_json(&raw, now))
    }

    // All writers, including fw4 restore and expiry pruning, share this
    // lock. Read the clock and the file only once the lock is ours.
    pub(super) fn state_lock(&self) -> io::Result<FileLock> {
        self.root.mkdir_all(RUN_DIR);
        FileLock::acquire(&self.root.path(format!("{RUN_DIR}/device-control.lock")))
    }

    pub fn save_state(&self, st: &State) -> bool {
        self.root.mkdir_all("/etc/milkflint");
        let mut text = ucjson::to_string(&st.to_json());
        text.push('\n');
        self.root
            .write_atomic(STATE_PATH, text.as_bytes(), 0o600)
            .is_ok()
    }

    /// The clock file, from its JSON text (built by hand: its stratum may be
    /// NaN, which a `Value` can't hold).
    pub fn write_clock(&self, json_text: &str) -> bool {
        self.root.mkdir_all(RUN_DIR);
        let text = format!("{json_text}\n");
        self.root
            .write_atomic(CLOCK_PATH, text.as_bytes(), 0o644)
            .is_ok()
    }

    pub async fn sets_ready(&self) -> bool {
        let cmd = Cmd::new("/usr/sbin/nft")
            .args(["-t", "list", "set", "inet", "fw4", PAUSED_SET])
            .timeout(Duration::from_secs(5));
        self.succeeds(cmd).await
    }

    /// Sends what a batch was made of for the firewall's sets.
    fn send(&self, batch: io::Result<(Vec<u8>, u32)>) -> io::Result<()> {
        batch.and_then(|(bytes, ack_seq)| self.nft.send_batch(&bytes, ack_seq))
    }

    pub fn fill(&self, st: &State, now: i64) -> bool {
        let devices = st.paused.len().saturating_add(st.extra.len());
        taken("fill", devices, &self.send(model::nft_fill_batch(st, now)))
    }

    pub fn put(&self, st: &State, macs: &[String], now: i64) -> bool {
        let batch = model::nft_put_batch(st, macs, now);
        taken("put", macs.len(), &self.send(batch))
    }

    /// Fills the set of devices out of time. It is there only while a limit
    /// takes the internet: without one there is nobody to put in it either.
    pub fn fill_limits(&self, off: &BTreeMap<String, i64>, now: i64) -> bool {
        let sent = self.send(model::nft_budget_batch(off, now));
        let no_set = matches!(&sent, Err(e) if e.kind() == io::ErrorKind::NotFound);
        (no_set && off.is_empty()) || taken("limits", off.len(), &sent)
    }

    /// Whether the clock can be read for schedules: set since the router
    /// started, or never set from outside at all.
    pub fn clock_set(&self) -> bool {
        let status = self.clock_status();
        self.root.exists(CLOCK_SET_PATH)
            || status.get("synced") == Some(&Value::Bool(true))
            || status.get("ntp") == Some(&Value::Bool(false))
    }

    /// What the app blocks and time limits come to now, without counting.
    fn standing(&self, state: &State, catalog: &Catalog) -> limits::Outcome {
        let package = self.uci("milkflint");
        let config = Config::read(package.as_ref(), catalog);
        let tz = Tz::load(&self.root);
        let offset = |t| tz.offset(t);
        let time = Time {
            now: self.now(),
            offset: &offset,
            clock_set: self.clock_set(),
        };
        let mut book = Book::load(&self.root);
        limits::evaluate(
            &config,
            state,
            &mut book,
            &Traffic::default(),
            catalog,
            &time,
        )
    }

    pub async fn totals(&self) -> Option<IndexMap<String, [u64; 2]>> {
        let cmd = Cmd::new("/usr/sbin/nlbw")
            .args(["-c", "json", "-g", "mac"])
            .timeout(Duration::from_secs(5));
        let out = self.run(cmd).await?;
        if !out.success() || out.truncated {
            return None;
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        model::parse_nlbw_totals(&stdout)
    }

    /// SIGHUP to the service.
    pub fn signal_service(&self) {
        self.signal_pid_file(PID_PATH, Signal::Hup);
    }

    /// Sends `signal` to the process whose pid is in `file`, if there is one.
    pub(super) fn signal_pid_file(&self, file: &str, signal: Signal) {
        let pid = self.root.read_or_empty(file).trim().parse().unwrap_or(0);
        // never the first of all, whatever the file says
        if pid > 1 {
            send_pid(pid, signal);
        }
    }

    pub fn clock_status(&self) -> Value {
        let mut ntp = false;
        let mut servers = false;
        if let Some(sys) = self.uci("system") {
            for (_, s) in sys.of_type("timeserver") {
                if s.get("enabled").and_then(UciValue::as_str) != Some("0") {
                    ntp = true;
                }
                if s.get("server").is_some() {
                    servers = true;
                }
            }
        }
        // JSON null is no clock file, as for ucode
        let k = self.root.read_json(CLOCK_PATH).filter(|v| !v.is_null());
        let of = |key: &str| k.as_ref().and_then(|v| v.get(key));
        let synced = k
            .as_ref()
            .map(|_| of("synced").is_some_and(model::loosely_true));
        // seconds, before the space and the idle time
        let uptime_raw = self.root.read_or_empty("/proc/uptime");
        let uptime_word = uptime_raw.split(' ').next().unwrap_or_default();
        let uptime = uc::to_number(uptime_word).as_i64();
        json!({
            "ntp": ntp && servers,
            "synced": synced,
            "stratum": of("stratum"),
            "at": of("at"),
            "uptime": uptime,
        })
    }

    pub fn adguard_status(&self) -> Value {
        let installed = self.root.is_executable("/usr/bin/AdGuardHome");
        let enabled = crate::adguardhome::model::enabled(self.uci("adguardhome").as_ref());
        let kept = self.root.read_json(crate::adguardhome::model::STATE);
        let state = kept.as_ref().and_then(|v| v.get("state"));
        json!({ "installed": installed, "enabled": enabled, "state": state })
    }

    pub fn seen_status(&self) -> Value {
        let names = netlink::ifnames(&self.root);
        model::seen_from_neighbors(&netlink::all_neighbors(), &names)
    }

    pub async fn status(&self) -> Value {
        let now = self.now();
        let st = self.load_state(now);
        let ready = self.sets_ready().await;
        let baseline = self.root.read_json(TODAY_PATH);
        let now_totals = match baseline.as_ref().and_then(|v| v.get("totals")) {
            Some(_) => self.totals().await,
            None => None,
        };
        let today = model::compute_today(baseline.as_ref(), now_totals.as_ref());
        let catalog = Catalog::load(&self.root);
        let outcome = self.standing(&st, &catalog);
        let kept: Map<String, Value> = outcome
            .apps
            .iter()
            .filter(|(_, b)| b.apps != 0)
            .map(|(target, b)| (target.clone(), json!(catalog.ids(b.apps))))
            .collect();
        let sessions = Book::load(&self.root).usage;
        let time_limits: Map<String, Value> = outcome
            .limits
            .iter()
            .map(|(target, s)| {
                let session = sessions.get(target).map_or(0, |u| u.session);
                let value = json!({
                    "limit": s.limit,
                    "used": s.used,
                    "left": s.left,
                    "out": s.blocks,
                    "session": if session > now { session } else { 0 },
                    "sessions": s.sessions,
                    "internet": s.internet,
                });
                (target.clone(), value)
            })
            .collect();
        json!({
            "now": now,
            "offset": self.offset(now),
            "blockedApps": kept,
            "limits": time_limits,
            "blockNow": st.block,
            "allow": st.allow,
            "paused": model::map_to_value(&st.paused),
            "extra": model::map_to_value(&st.extra),
            "ready": ready,
            "today": today,
            "seen": self.seen_status(),
            "clock": self.clock_status(),
            "adguard": self.adguard_status(),
        })
    }
}

/// The reply to a change: done, or why not (`write` for one that crashed).
fn answer(done: Result<Result<(), &'static str>, JoinError>) -> Value {
    match done.unwrap_or(Err("write")) {
        Ok(()) => json!({ "ok": true }),
        Err(error) => json!({ "error": error }),
    }
}

impl<R: Runner + 'static> Env<R> {
    // A change that leaves the firewall's sets alone: the service is woken
    // to work out what it means.
    async fn change_person(
        &self,
        target: Option<String>,
        change: impl FnOnce(&Self, &str) -> Result<(), &'static str> + Send + 'static,
    ) -> Value {
        let Some(target) = target.filter(|t| is_person(t)) else {
            return json!({ "error": "target" });
        };
        let env = self.clone();
        let done = tokio::task::spawn_blocking(move || {
            let guard = env.state_lock().map_err(|_| "write")?;
            change(&env, &target)?;
            drop(guard);
            env.signal_service();
            Ok(())
        });
        answer(done.await)
    }

    fn change_state(&self, change: impl FnOnce(&mut State)) -> Result<(), &'static str> {
        let mut state = self.checked_state(self.now()).ok_or("write")?;
        change(&mut state);
        self.save_state(&state).then_some(()).ok_or("write")
    }

    /// Changes what has been used of `target`'s limit, which must be for
    /// now.
    fn change_usage(
        &self,
        target: &str,
        change: impl FnOnce(&Period, &mut Usage),
    ) -> Result<(), &'static str> {
        let package = self.uci("milkflint");
        let config = Config::read(package.as_ref(), &Catalog::load(&self.root));
        let tz = Tz::load(&self.root);
        let offset = |t| tz.offset(t);
        let time = Time {
            now: self.now(),
            offset: &offset,
            clock_set: self.clock_set(),
        };
        let period = config
            .budgets
            .iter()
            .find(|b| b.target == target)
            .and_then(|b| b.period(&time))
            .ok_or("limit")?;
        let mut book = Book::load(&self.root);
        let usage = book.usage.entry(target.to_owned()).or_default();
        usage.roll(&period);
        change(&period, usage);
        self.root.mkdir_all(RUN_DIR);
        book.save(&self.root, limits::USAGE_PATH)
            .map_err(|_| "write")
    }

    /// The card's "block apps now" (`block`) and "allow apps".
    pub async fn override_apps(&self, args: AppsArgs, block: bool) -> Value {
        let now = self.now();
        let apps = args.apps.unwrap_or_default();
        let catalog = Catalog::load(&self.root);
        if apps.iter().any(|id| catalog.bit(id) == 0) || (block && apps.is_empty()) {
            return json!({ "error": "apps" });
        }
        // an allow always ends by itself
        let Some(until) = model::until_of(args.until, now).filter(|&u| block || u != 0) else {
            return json!({ "error": "until" });
        };
        self.change_person(args.target, move |env, target| {
            env.change_state(|state| {
                let change = Override { apps, until };
                let (into, other) = if block {
                    (&mut state.block, &mut state.allow)
                } else {
                    (&mut state.allow, &mut state.block)
                };
                // one replaces the other where they would fight
                if change.apps.is_empty() {
                    let _ = other.remove(target);
                } else if let Some(o) = other.get_mut(target) {
                    o.apps.retain(|a| !change.apps.contains(a));
                    if o.apps.is_empty() {
                        let _ = other.remove(target);
                    }
                }
                let _ = into.insert(target.to_owned(), change);
            })
        })
        .await
    }

    pub async fn end_override(&self, args: EndArgs) -> Value {
        let block = match args.kind.as_deref() {
            Some("block") => true,
            Some("allow") => false,
            _ => return json!({ "error": "kind" }),
        };
        self.change_person(args.target, move |env, target| {
            env.change_state(|state| {
                let overrides = if block {
                    &mut state.block
                } else {
                    &mut state.allow
                };
                let _ = overrides.remove(target);
            })
        })
        .await
    }

    /// Time added to today's limit.
    pub async fn bonus(&self, args: MinutesArgs) -> Value {
        let Some(seconds) = args
            .minutes
            .filter(|m| (1..=240).contains(m))
            .map(|m| m.saturating_mul(60))
        else {
            return json!({ "error": "minutes" });
        };
        self.change_person(args.target, move |env, target| {
            env.change_usage(target, |period, usage| usage.give(seconds, period.limit))
        })
        .await
    }

    /// The period's use forgotten.
    pub async fn reset(&self, args: TargetArgs) -> Value {
        self.change_person(args.target, |env, target| {
            env.change_usage(target, |period, usage| usage.reset(period))
        })
        .await
    }

    /// Starts a session of `minutes`, or with 0 stops it.
    pub async fn session(&self, args: MinutesArgs) -> Value {
        let Some(minutes) = args.minutes.filter(|m| (0..=24 * 60).contains(m)) else {
            return json!({ "error": "minutes" });
        };
        let now = self.now();
        self.change_person(args.target, move |env, target| {
            env.change_usage(target, |period, usage| {
                // what the one it replaces or stops has run
                usage.settle(now, period.limit);
                // A session can't outlive its allowance or the current window.
                let seconds = minutes.saturating_mul(60).min(usage.left(period.limit));
                (usage.session, usage.session_at) = if seconds > 0 {
                    (now.saturating_add(seconds).min(period.ends), now)
                } else {
                    (0, 0)
                };
            })
        })
        .await
    }

    // Keep the persistent overrides and both running sets in the same
    // order. There is no separate readiness probe: fw4 could reload between
    // that probe and the actual commit. Missing sets are an update failure.
    fn change_locked(
        &self,
        macs: &[String],
        mutate: impl FnOnce(&mut State, &[String], i64) -> Option<&'static str>,
    ) -> Result<(), &'static str> {
        let _guard = self.state_lock().map_err(|_| "write")?;
        let now = self.now();
        let mut st = self.checked_state(now).ok_or("write")?;
        let previous = st.clone();
        if let Some(err) = mutate(&mut st, macs, now) {
            return Err(err);
        }
        if !self.save_state(&st) {
            return Err("write");
        }
        if !self.put(&st, macs, now) {
            // A rejected transaction left the previous sets intact. Don't
            // let the next firewall reload apply the rejected override.
            if !self.save_state(&previous) {
                warn!("device-control: could not roll back the state file");
                return Err("write");
            }
            return Err("nft");
        }
        Ok(())
    }

    async fn apply_change(
        &self,
        macs_raw: Option<&[Value]>,
        cut: bool,
        mutate: impl FnOnce(&mut State, &[String], i64) -> Option<&'static str> + Send + 'static,
    ) -> Value {
        let Some(macs) = model::macs_of(macs_raw) else {
            return json!({ "error": "devices" });
        };
        let env = self.clone();
        // Waiting for another writer, fsync and the kernel ACK must not
        // occupy the ubus worker threads. Finish even if the caller leaves.
        let done = tokio::task::spawn_blocking(move || {
            env.change_locked(&macs, mutate)?;
            if cut {
                let live = conntrack::Live::read(&env.root);
                let _ = conntrack::cut(&env.root, &live.to_cut(&env.root, &macs));
            }
            env.signal_service();
            Ok(())
        });
        answer(done.await)
    }

    pub async fn pause(&self, args: UntilArgs) -> Value {
        let until_raw = args.until;
        self.apply_change(args.macs.as_deref(), true, move |st, macs, now| {
            let Some(until) = model::until_of(until_raw, now) else {
                return Some("until");
            };
            for m in macs {
                let _ = st.paused.insert(m.clone(), until);
                let _ = st.extra.shift_remove(m);
            }
            None
        })
        .await
    }

    pub async fn extra(&self, args: UntilArgs) -> Value {
        let until_raw = args.until;
        self.apply_change(args.macs.as_deref(), false, move |st, macs, now| {
            let Some(until) = model::until_of(until_raw, now).filter(|&u| u != 0) else {
                return Some("until");
            };
            for m in macs {
                let _ = st.extra.insert(m.clone(), until);
                let _ = st.paused.shift_remove(m);
            }
            None
        })
        .await
    }

    pub async fn resume(&self, args: ResumeArgs) -> Value {
        self.apply_change(args.macs.as_deref(), false, |st, macs, _now| {
            for m in macs {
                let _ = st.paused.shift_remove(m);
                let _ = st.extra.shift_remove(m);
            }
            None
        })
        .await
    }
}

/// `milkflint.devicecontrol` with injectable environment (for tests).
pub fn objects_with<R: Runner + 'static>(env: Env<R>) -> Vec<Object> {
    let e = Arc::new(env);
    vec![
        Object::new("milkflint.devicecontrol")
            .method_on(&e, "status", NO_ARGS, |e, _call: Call, (): ()| async move {
                Ok::<_, HandlerError>(e.status().await)
            })
            .method_on(
                &e,
                "pause",
                PAUSE_POLICY,
                |e, _call: Call, args: UntilArgs| async move {
                    Ok::<_, HandlerError>(e.pause(args).await)
                },
            )
            .method_on(
                &e,
                "extra",
                EXTRA_POLICY,
                |e, _call: Call, args: UntilArgs| async move {
                    Ok::<_, HandlerError>(e.extra(args).await)
                },
            )
            .method_on(
                &e,
                "resume",
                RESUME_POLICY,
                |e, _call: Call, args: ResumeArgs| async move {
                    Ok::<_, HandlerError>(e.resume(args).await)
                },
            )
            .method_on(&e, "apps", NO_ARGS, |e, _call: Call, (): ()| async move {
                Ok::<_, HandlerError>(json!(Catalog::load(&e.root)))
            })
            .method_on(
                &e,
                "block_apps",
                APPS_POLICY,
                |e, _call: Call, args: AppsArgs| async move {
                    Ok::<_, HandlerError>(e.override_apps(args, true).await)
                },
            )
            .method_on(
                &e,
                "allow_apps",
                APPS_POLICY,
                |e, _call: Call, args: AppsArgs| async move {
                    Ok::<_, HandlerError>(e.override_apps(args, false).await)
                },
            )
            .method_on(
                &e,
                "end_override",
                END_POLICY,
                |e, _call: Call, args: EndArgs| async move {
                    Ok::<_, HandlerError>(e.end_override(args).await)
                },
            )
            .method_on(
                &e,
                "bonus",
                MINUTES_POLICY,
                |e, _call: Call, args: MinutesArgs| async move {
                    Ok::<_, HandlerError>(e.bonus(args).await)
                },
            )
            .method_on(
                &e,
                "reset",
                TARGET_POLICY,
                |e, _call: Call, args: TargetArgs| async move {
                    Ok::<_, HandlerError>(e.reset(args).await)
                },
            )
            .method_on(
                &e,
                "session",
                MINUTES_POLICY,
                |e, _call: Call, args: MinutesArgs| async move {
                    Ok::<_, HandlerError>(e.session(args).await)
                },
            ),
    ]
}

/// `milkflint.devicecontrol` against the router.
pub fn objects() -> Vec<Object> {
    objects_with(Env::system())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use milkflint_sys::nft::FakeNft;
    use milkflint_sys::{FakeClock, FakeRunner, Root};
    use tempfile::tempdir;

    use super::*;

    fn test_env() -> (tempfile::TempDir, Env<FakeRunner>, FakeNft) {
        let dir = tempdir().unwrap();
        // what a router always has (ucode's mkdir makes one level)
        std::fs::create_dir_all(dir.path().join("etc")).unwrap();
        std::fs::create_dir_all(dir.path().join("var/run")).unwrap();
        let runner = FakeRunner::new();
        let nft = FakeNft::new();
        let env = Env {
            host: Host::new(Root::at(dir.path()), runner, FakeClock::new(1_700_000_000)),
            nft: Arc::new(nft.clone()),
        };
        (dir, env, nft)
    }

    #[tokio::test]
    async fn pause_extra_resume_roundtrip() {
        let (_dir, env, nft) = test_env();
        let mac = json!("AA:BB:CC:DD:EE:01");

        // pause indefinitely
        let paused = env
            .pause(UntilArgs {
                macs: Some(vec![mac.clone()]),
                until: Some(0),
            })
            .await;
        assert_eq!(paused, json!({ "ok": true }));
        let st = env.load_state(env.now());
        assert_eq!(st.paused.get("aa:bb:cc:dd:ee:01"), Some(&0));

        // extra rejects until=0
        let bad = env
            .extra(UntilArgs {
                macs: Some(vec![mac.clone()]),
                until: Some(0),
            })
            .await;
        assert_eq!(bad, json!({ "error": "until" }));

        // extra clears pause and sets extra
        let given = env
            .extra(UntilArgs {
                macs: Some(vec![mac.clone()]),
                until: Some(env.now() + 3600),
            })
            .await;
        assert_eq!(given, json!({ "ok": true }));
        let after_extra = env.load_state(env.now());
        assert!(after_extra.paused.is_empty());
        assert_eq!(
            after_extra.extra.get("aa:bb:cc:dd:ee:01"),
            Some(&(env.now() + 3600))
        );

        // resume clears both
        let resumed = env
            .resume(ResumeArgs {
                macs: Some(vec![mac]),
            })
            .await;
        assert_eq!(resumed, json!({ "ok": true }));
        let after_resume = env.load_state(env.now());
        assert!(after_resume.paused.is_empty() && after_resume.extra.is_empty());

        // Three netlink delta batches sent (pause, extra, resume), never spawning `nft -f`.
        let batches = nft.seen();
        assert_eq!(batches.len(), 3);
        let mac_bytes = [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01];
        assert!(
            batches
                .iter()
                .all(|b| b.bytes.windows(6).any(|w| w == mac_bytes))
        );
        assert!(
            batches[1]
                .bytes
                .windows(8)
                .any(|w| w == 3_600_000_u64.to_be_bytes())
        );
        assert_eq!(env.runner.seen(), Vec::<Cmd>::new());
    }

    #[tokio::test]
    async fn unavailable_firewall_does_not_persist_a_rejected_pause() {
        let (_dir, env, nft) = test_env();
        let _script = nft.answer(Err(io::Error::from_raw_os_error(2)));
        let mut previous = State::default();
        let _ = previous
            .extra
            .insert("aa:bb:cc:dd:ee:01".to_owned(), env.now() + 30);
        assert!(env.save_state(&previous));
        let res = env
            .pause(UntilArgs {
                macs: Some(vec![json!("aa:bb:cc:dd:ee:01")]),
                until: Some(0),
            })
            .await;
        assert_eq!(res, json!({ "error": "nft" }));
        assert_eq!(env.load_state(env.now()), previous);
        assert_eq!(env.runner.seen(), Vec::<Cmd>::new());
    }

    #[tokio::test]
    async fn bad_state_is_not_treated_as_an_empty_firewall() {
        let (_dir, env, nft) = test_env();
        env.root.mkdir_all("/etc/milkflint");
        for raw in ["{", "null", r#"{"paused":true}"#] {
            std::fs::write(env.root.path(STATE_PATH), raw).unwrap();
            assert!(!crate::device_control::daemon::restore(&env));
            let res = env
                .resume(ResumeArgs {
                    macs: Some(vec![json!("aa:bb:cc:dd:ee:01")]),
                })
                .await;
            assert_eq!(res, json!({ "error": "write" }));
            assert_eq!(env.root.read_or_empty(STATE_PATH), raw);
        }
        assert_eq!(nft.seen().len(), 0);
    }

    #[tokio::test]
    async fn a_lock_failure_changes_neither_file_nor_sets() {
        let (_dir, env, nft) = test_env();
        env.root.mkdir_all(format!("{RUN_DIR}/device-control.lock"));
        let res = env
            .pause(UntilArgs {
                macs: Some(vec![json!("aa:bb:cc:dd:ee:01")]),
                until: Some(0),
            })
            .await;
        assert_eq!(res, json!({ "error": "write" }));
        assert!(!env.root.exists(STATE_PATH));
        assert_eq!(nft.seen().len(), 0);
    }

    #[tokio::test]
    async fn simultaneous_changes_keep_the_same_order_on_disk_and_in_the_kernel() {
        let (_dir, env, nft) = test_env();
        let mac = "aa:bb:cc:dd:ee:01";
        let args = |until| UntilArgs {
            macs: Some(vec![json!(mac)]),
            until: Some(until),
        };
        let (pause, extra) = tokio::join!(env.pause(args(0)), env.extra(args(env.now() + 60)));
        assert_eq!(pause, json!({"ok": true}));
        assert_eq!(extra, json!({"ok": true}));
        let st = env.load_state(env.now());
        let expected = model::nft_put_batch(&st, &[mac.to_owned()], env.now()).unwrap();
        let batches = nft.seen();
        assert_eq!(batches.len(), 2);
        assert_eq!(batches.last().unwrap().bytes, expected.0);
    }

    const PERSON: &str = "config person 'devctl_kid1'\n\tlist device 'aa:bb:cc:dd:ee:01'\n\
        config devctl_budget 'devctl_kid1_budget'\n\toption target 'devctl_kid1'\n\
        \toption weekday_mins '10'\n\toption weekend_mins '10'\n\toption count 'session'\n";

    fn with_apps() -> (tempfile::TempDir, Env<FakeRunner>, FakeNft) {
        let (dir, env, nft) = test_env();
        env.root.mkdir_all("/etc/config");
        env.root.mkdir_all("/usr/share/milkflint");
        std::fs::write(env.root.path("/etc/config/milkflint"), PERSON).unwrap();
        std::fs::write(
            env.root.path(crate::apps::CATALOG_PATH),
            r#"{"apps":[{"id":"clips","name":"Clips","category":"video","domains":["clips.example"]},
                        {"id":"chat","name":"Chat","category":"social","domains":["chat.example"]}]}"#,
        )
        .unwrap();
        (dir, env, nft)
    }

    fn apps(ids: &[&str], until: i64) -> AppsArgs {
        AppsArgs {
            target: Some("devctl_kid1".to_owned()),
            apps: Some(ids.iter().map(|&i| i.to_owned()).collect()),
            until: Some(until),
        }
    }

    #[tokio::test]
    async fn apps_are_blocked_and_allowed_from_the_card() {
        let (_dir, env, nft) = with_apps();
        let ok = json!({"ok": true});
        let now = env.now();
        assert_eq!(
            env.override_apps(apps(&["clips", "chat"], 0), true).await,
            ok
        );
        let status = env.status().await;
        assert_eq!(
            status["blockedApps"],
            json!({"devctl_kid1": ["clips", "chat"]})
        );
        // allowing one takes it out of what is blocked now
        assert_eq!(
            env.override_apps(apps(&["chat"], now + 600), false).await,
            ok
        );
        let then = env.status().await;
        assert_eq!(then["blockedApps"], json!({"devctl_kid1": ["clips"]}));
        assert_eq!(then["blockNow"]["devctl_kid1"]["apps"], json!(["clips"]));
        // allowing everything ends the block
        assert_eq!(env.override_apps(apps(&[], now + 600), false).await, ok);
        assert_eq!(env.load_state(now).block.len(), 0);
        // so does allowing the only one blocked
        for (ids, block) in [(["clips"], true), (["clips"], false)] {
            let args = apps(&ids, now + 600);
            assert_eq!(env.override_apps(args, block).await, ok);
        }
        assert_eq!(env.load_state(now).block.len(), 0);
        let end = |kind: &str| EndArgs {
            target: Some("devctl_kid1".to_owned()),
            kind: Some(kind.to_owned()),
        };
        assert_eq!(env.end_override(end("allow")).await, ok);
        assert_eq!(env.override_apps(apps(&["clips"], 0), true).await, ok);
        assert_eq!(env.end_override(end("block")).await, ok);
        assert_eq!(env.load_state(now), State::default());
        // none of it touches the firewall
        assert_eq!(nft.seen().len(), 0);
        for (args, block, error) in [
            (apps(&["gone"], 0), true, "apps"),
            (apps(&[], 0), true, "apps"),
            (apps(&[], 0), false, "until"),
            (apps(&["clips"], now - 1), true, "until"),
        ] {
            assert_eq!(
                env.override_apps(args, block).await,
                json!({"error": error})
            );
        }
        let elsewhere = AppsArgs {
            target: Some("net_lan".to_owned()),
            ..apps(&["clips"], 0)
        };
        assert_eq!(
            env.override_apps(elsewhere, true).await,
            json!({"error": "target"})
        );
        assert_eq!(
            env.end_override(end("other")).await,
            json!({"error": "kind"})
        );
    }

    #[tokio::test]
    async fn a_session_stops_at_the_end_of_its_window_even_with_minutes_left() {
        let (_dir, env, _nft) = with_apps();
        // The fake router's clock reads 22:13:20 UTC.
        std::fs::write(
            env.root.path("/etc/config/milkflint"),
            format!("{PERSON}\toption start_time '21:00'\n\toption stop_time '22:15'\n"),
        )
        .unwrap();
        let args = MinutesArgs {
            target: Some("devctl_kid1".to_owned()),
            minutes: Some(5),
        };
        assert_eq!(env.session(args).await, json!({"ok": true}));
        assert_eq!(
            env.status().await["limits"]["devctl_kid1"]["session"],
            json!(env.now() + 100)
        );
    }

    #[tokio::test]
    async fn a_session_is_started_time_added_and_a_day_reset() {
        let (_dir, env, _nft) = with_apps();
        let ok = json!({"ok": true});
        let minutes = |minutes| MinutesArgs {
            target: Some("devctl_kid1".to_owned()),
            minutes: Some(minutes),
        };
        let limit = |status: Value| status["limits"]["devctl_kid1"].clone();
        assert_eq!(limit(env.status().await)["out"], json!(true));
        // no longer than what is left
        assert_eq!(env.session(minutes(60)).await, ok);
        let now = limit(env.status().await);
        assert_eq!(now["session"], json!(env.now() + 600));
        assert_eq!(now["out"], json!(false));
        assert_eq!(env.session(minutes(0)).await, ok);
        assert_eq!(limit(env.status().await)["session"], json!(0));
        assert_eq!(env.bonus(minutes(15)).await, ok);
        assert_eq!(limit(env.status().await)["left"], json!(1500));
        let target = || TargetArgs {
            target: Some("devctl_kid1".to_owned()),
        };
        assert_eq!(env.reset(target()).await, ok);
        assert_eq!(limit(env.status().await)["left"], json!(600));
        assert_eq!(env.bonus(minutes(0)).await, json!({"error": "minutes"}));
        assert_eq!(env.session(minutes(-1)).await, json!({"error": "minutes"}));
        let nobody = TargetArgs {
            target: Some("devctl_none".to_owned()),
        };
        assert_eq!(env.reset(nobody).await, json!({"error": "limit"}));
    }

    fn write(env: &Env<FakeRunner>, path: &str, text: &str) {
        let path = env.root.path(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// Every method on the bus, as the page and the forms call them.
    #[tokio::test]
    async fn the_methods_on_the_bus() {
        let (_dir, env, nft) = with_apps();
        let now = env.now();
        let (_fake, _server, client) = crate::tests::served(objects_with(env)).await;
        let object = "milkflint.devicecontrol";
        let call = async |method: &str, args: Value| -> Value {
            client.call(object, method, &args).await.unwrap()
        };
        let ok = json!({ "ok": true });
        let macs = json!(["aa:bb:cc:dd:ee:01"]);
        let kid = "devctl_kid1";
        for (method, args) in [
            ("pause", json!({ "macs": macs, "until": 0 })),
            ("extra", json!({ "macs": macs, "until": now + 60 })),
            ("resume", json!({ "macs": macs })),
            (
                "block_apps",
                json!({ "target": kid, "apps": ["clips"], "until": 0 }),
            ),
            (
                "allow_apps",
                json!({ "target": kid, "apps": ["chat"], "until": now + 60 }),
            ),
            ("end_override", json!({ "target": kid, "kind": "allow" })),
            ("session", json!({ "target": kid, "minutes": 5 })),
            ("bonus", json!({ "target": kid, "minutes": 5 })),
        ] {
            assert_eq!(call(method, args).await, ok, "{method}");
        }
        assert_eq!(nft.seen().len(), 3);
        let left = |status: &Value| status["limits"][kid]["left"].clone();
        let st = call("status", json!({})).await;
        assert_eq!(st["now"], json!(now));
        assert_eq!(st["blockNow"][kid]["apps"], json!(["clips"]));
        assert_eq!(st["allow"], json!({}));
        assert_eq!(left(&st), json!(900));
        assert_eq!(call("reset", json!({ "target": kid })).await, ok);
        assert_eq!(left(&call("status", json!({})).await), json!(600));
        assert_eq!(
            call("apps", json!({})).await["apps"][1]["id"],
            json!("chat")
        );
        let none = call("pause", json!({ "macs": [], "until": 0 })).await;
        assert_eq!(none, json!({ "error": "devices" }));
    }

    /// The state can't be written: said, and the firewall isn't asked.
    #[tokio::test]
    async fn a_change_that_cannot_be_written_is_said() {
        let (_dir, env, nft) = with_apps();
        crate::tests::full_flash(&env.root, STATE_PATH);
        crate::tests::full_flash(&env.root, limits::USAGE_PATH);
        let error = json!({ "error": "write" });
        let macs = Some(vec![json!("aa:bb:cc:dd:ee:01")]);
        let pause = UntilArgs {
            macs: macs.clone(),
            until: Some(0),
        };
        assert_eq!(env.pause(pause).await, error);
        assert_eq!(env.override_apps(apps(&["clips"], 0), true).await, error);
        let minutes = MinutesArgs {
            target: Some("devctl_kid1".to_owned()),
            minutes: Some(5),
        };
        assert_eq!(env.bonus(minutes).await, error);
        assert_eq!(nft.seen().len(), 0);
        // a time that can't be: said before anything is written
        let past = UntilArgs {
            macs,
            until: Some(1),
        };
        assert_eq!(env.pause(past).await, json!({ "error": "until" }));
    }

    /// The firewall refuses a change, and the state it had can't be put back
    /// either (the flash has just filled up).
    #[tokio::test]
    async fn a_refused_change_that_stays_in_the_file_is_no_mere_refusal() {
        #[derive(Debug)]
        struct Filling(Root);
        impl BatchSender for Filling {
            fn send_batch(&self, _batch: &[u8], _ack_seq: u32) -> io::Result<()> {
                crate::tests::full_flash(&self.0, STATE_PATH);
                Err(io::Error::from_raw_os_error(2))
            }
        }
        let (_dir, mut env, _nft) = test_env();
        env.nft = Arc::new(Filling(env.root.clone()));
        let pause = UntilArgs {
            macs: Some(vec![json!("aa:bb:cc:dd:ee:01")]),
            until: Some(0),
        };
        assert_eq!(env.pause(pause).await, json!({ "error": "write" }));
    }

    /// A MAC no batch can carry (from a settings file edited by hand).
    #[test]
    fn what_no_batch_can_carry_is_a_failure() {
        let (_dir, env, nft) = test_env();
        let mut state = State::default();
        let _ = state.paused.insert("printer".to_owned(), 0);
        assert!(!env.fill(&state, env.now()));
        assert!(!env.put(&state, &["printer".to_owned()], env.now()));
        let off = BTreeMap::from([("printer".to_owned(), 0)]);
        assert!(!env.fill_limits(&off, env.now()));
        assert_eq!(nft.seen().len(), 0);
    }

    /// The clock as the page shows it, and whether schedules may trust it.
    #[test]
    fn what_is_known_of_the_clock() {
        let (_dir, env, _nft) = test_env();
        let unknown =
            json!({ "ntp": false, "synced": null, "stratum": null, "at": null, "uptime": 0 });
        assert_eq!(env.clock_status(), unknown);
        // nobody sets it from outside: it is as good as it gets
        assert!(env.clock_set());
        let ntp = "config timeserver 'ntp'\n\tlist server '0.pool.example'\n";
        write(&env, "/etc/config/system", ntp);
        write(&env, "/proc/uptime", "4321.09 8000.00\n");
        assert!(!env.clock_set(), "not set yet");
        write(&env, CLOCK_PATH, r#"{"synced":false,"stratum":16,"at":5}"#);
        assert!(!env.clock_set());
        assert_eq!(
            env.clock_status(),
            json!({ "ntp": true, "synced": false, "stratum": 16, "at": 5, "uptime": 4321 })
        );
        write(&env, CLOCK_PATH, r#"{"synced":true,"stratum":2,"at":5}"#);
        assert!(env.clock_set());
        // lost again since: it has been set all the same
        write(&env, CLOCK_PATH, r#"{"synced":false}"#);
        write(&env, CLOCK_SET_PATH, "");
        assert!(env.clock_set());
        write(
            &env,
            "/etc/config/system",
            &format!("{ntp}\toption enabled '0'\n"),
        );
        assert_eq!(env.clock_status()["ntp"], json!(false));
    }

    #[tokio::test]
    async fn the_days_figures_and_adguard_home_in_the_status() {
        let (_dir, env, _nft) = test_env();
        let nlbw = "/usr/sbin/nlbw -c json -g mac";
        let counted = r#"{"columns":["mac","rx_bytes","tx_bytes"],
            "data":[["AA:BB:CC:DD:EE:01",500,200], "odd", ["none",1,1]]}"#;
        let output = milkflint_sys::Output::ok;
        let runner = FakeRunner::new()
            .answer("/usr/sbin/nft -t list set", output(""))
            .answer(nlbw, output(counted))
            .answer(nlbw, milkflint_sys::Output::failed(1, "no database"))
            .answer(
                nlbw,
                milkflint_sys::Output {
                    truncated: true,
                    ..output(counted)
                },
            );
        let env = Env {
            host: Host::new(env.root.clone(), runner, FakeClock::new(1_700_000_000)),
            ..env
        };
        // no midnight yet to count from
        write(&env, TODAY_PATH, "{}");
        write(
            &env,
            "/etc/config/adguardhome",
            "config adguardhome 'config'\n\toption enabled '1'\n",
        );
        write(
            &env,
            crate::adguardhome::model::STATE,
            r#"{"state":"active"}"#,
        );
        let st = env.status().await;
        assert_eq!((&st["ready"], &st["today"]), (&json!(true), &json!(null)));
        let adguard = json!({ "installed": false, "enabled": true, "state": "active" });
        assert_eq!(st["adguard"], adguard);
        let midnight = r#"{"since":100,"midnight":0,"totals":{"aa:bb:cc:dd:ee:01":[100,50]}}"#;
        write(&env, TODAY_PATH, midnight);
        let devices = json!({ "aa:bb:cc:dd:ee:01": [400, 150] });
        assert_eq!(
            env.status().await["today"],
            json!({ "since": 100, "midnight": 0, "devices": devices })
        );
        for _ in 0..2 {
            assert_eq!(env.status().await["today"], json!(null), "no figures");
        }
    }

    /// A crash in a change is no silent success.
    #[tokio::test]
    async fn a_change_that_crashes_is_said() {
        let (_dir, env, _nft) = test_env();
        let target = Some("devctl_kid1".to_owned());
        let r = env.change_person(target, |_, _| panic!("a crash")).await;
        assert_eq!(r, json!({ "error": "write" }));
    }

    /// Only a process of its own is told, whatever a file says.
    #[tokio::test]
    async fn a_change_wakes_the_service() {
        use tokio::signal::unix::{SignalKind, signal};
        let (_dir, env, _nft) = test_env();
        for none in ["", "0", "1", "-5", "nobody"] {
            write(&env, PID_PATH, none);
            env.signal_service();
        }
        let mut hup = signal(SignalKind::hangup()).unwrap();
        write(&env, PID_PATH, &format!("{}\n", std::process::id()));
        let pause = UntilArgs {
            macs: Some(vec![json!("aa:bb:cc:dd:ee:01")]),
            until: Some(0),
        };
        assert_eq!(env.pause(pause).await, json!({ "ok": true }));
        let told = tokio::time::timeout(Duration::from_secs(5), hup.recv()).await;
        assert_eq!(told, Ok(Some(())));
    }
}
