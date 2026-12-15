//! ubus handlers and I/O helpers for `milkflint.devicecontrol`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use indexmap::IndexMap;
use milkflint_core::fs::FileLock;
use milkflint_core::uc::{self, Num};
use milkflint_core::ucjson;
use milkflint_sys::nft::{BatchSender, SystemNft};
use milkflint_sys::signal::{ProcessHandle, Signal};
use milkflint_sys::tz::Tz;
use milkflint_sys::uci::{Uci, UciValue};
use milkflint_sys::{Clock, Cmd, Root, Runner, SystemClock, SystemRunner, conntrack, netlink};
use milkflint_ubus::{Call, HandlerError, NO_ARGS, Object};
use serde_json::{Value, json};
use tracing::warn;

use super::model::{
    self, CLOCK_PATH, PAUSED_SET, PID_PATH, RUN_DIR, STATE_PATH, State, TODAY_PATH,
};
use super::wire::{EXTRA_POLICY, PAUSE_POLICY, RESUME_POLICY, ResumeArgs, UntilArgs};

/// Injectable runtime environment for Device control's handlers and daemon.
#[derive(Debug)]
pub struct Env<R: Runner = SystemRunner> {
    pub root: Root,
    pub runner: Arc<R>,
    pub clock: Arc<dyn Clock>,
    pub nft: Arc<dyn BatchSender>,
}

impl<R: Runner> Clone for Env<R> {
    fn clone(&self) -> Self {
        Self {
            root: self.root.clone(),
            runner: Arc::clone(&self.runner),
            clock: Arc::clone(&self.clock),
            nft: Arc::clone(&self.nft),
        }
    }
}

impl Env<SystemRunner> {
    pub fn system() -> Self {
        Self {
            root: Root::system(),
            runner: Arc::new(SystemRunner),
            clock: Arc::new(SystemClock),
            nft: Arc::new(SystemNft),
        }
    }
}

impl<R: Runner> Env<R> {
    pub fn now(&self) -> i64 {
        i64::try_from(self.clock.unix_secs()).unwrap_or(i64::MAX)
    }

    pub fn offset(&self, t: i64) -> i64 {
        Tz::load(&self.root).offset(t)
    }

    pub fn read_json(&self, path: &str) -> Option<Value> {
        self.root.read_json(path)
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
            || ["paused", "extra"]
                .iter()
                .any(|key| raw.get(*key).is_some_and(|v| !v.is_object()))
        {
            return None;
        }
        Some(State::from_json(Some(&raw), now))
    }

    // All writers, including fw4 restore and expiry pruning, share this
    // lock. Read the clock and the file only once the lock is ours.
    pub(super) fn state_lock(&self) -> std::io::Result<FileLock> {
        self.mkdir(RUN_DIR);
        FileLock::acquire(&self.root.path(format!("{RUN_DIR}/device-control.lock")))
    }

    pub fn mkdir(&self, dir: &str) {
        drop(std::fs::create_dir_all(self.root.path(dir)));
    }

    pub fn save_state(&self, st: &State) -> bool {
        self.mkdir("/etc/milkflint");
        let mut text = ucjson::to_string(&st.to_json());
        text.push('\n');
        self.root
            .write_atomic(STATE_PATH, text.as_bytes(), 0o600)
            .is_ok()
    }

    /// The clock file, from its JSON text (built by hand: its stratum may be
    /// NaN, which a `Value` can't hold).
    pub fn write_clock(&self, json_text: &str) -> bool {
        self.mkdir(RUN_DIR);
        let text = format!("{json_text}\n");
        self.root
            .write_atomic(CLOCK_PATH, text.as_bytes(), 0o644)
            .is_ok()
    }

    pub async fn sets_ready(&self) -> bool {
        let cmd = Cmd::new("/usr/sbin/nft")
            .args(["-t", "list", "set", "inet", "fw4", PAUSED_SET])
            .timeout(Duration::from_secs(5));
        self.runner.run(cmd).await.is_ok_and(|o| o.success())
    }

    pub fn fill(&self, st: &State, now: i64) -> bool {
        let started = Instant::now();
        let (batch, ack_seq) = match model::nft_fill_batch(st, now) {
            Ok(v) => v,
            Err(e) => {
                warn!(
                    "device-control op=fill elapsed_ms={} paused={} extra={} batch_bytes=0 errno={:?} error={e}",
                    started.elapsed().as_millis(),
                    st.paused.len(),
                    st.extra.len(),
                    e.raw_os_error(),
                );
                return false;
            }
        };
        if let Err(e) = self.nft.send_batch(&batch, ack_seq) {
            warn!(
                "device-control op=fill elapsed_ms={} paused={} extra={} batch_bytes={} errno={:?} error={e}",
                started.elapsed().as_millis(),
                st.paused.len(),
                st.extra.len(),
                batch.len(),
                e.raw_os_error(),
            );
            return false;
        }
        true
    }

    pub fn put(&self, st: &State, macs: &[String], now: i64) -> bool {
        let started = Instant::now();
        let batch = match model::nft_put_batch(st, macs, now) {
            Ok(Some(v)) => v,
            Ok(None) => return true,
            Err(e) => {
                warn!(
                    "device-control op=put elapsed_ms={} macs={} batch_bytes=0 errno={:?} error={e}",
                    started.elapsed().as_millis(),
                    macs.len(),
                    e.raw_os_error(),
                );
                return false;
            }
        };
        if let Err(e) = self.nft.send_batch(&batch.0, batch.1) {
            warn!(
                "device-control op=put elapsed_ms={} macs={} batch_bytes={} errno={:?} error={e}",
                started.elapsed().as_millis(),
                macs.len(),
                batch.0.len(),
                e.raw_os_error(),
            );
            return false;
        }
        true
    }

    pub async fn totals(&self) -> Option<IndexMap<String, [u64; 2]>> {
        let cmd = Cmd::new("/usr/sbin/nlbw")
            .args(["-c", "json", "-g", "mac"])
            .timeout(Duration::from_secs(5));
        let out = self.runner.run(cmd).await.ok()?;
        if !out.success() || out.truncated {
            return None;
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        model::parse_nlbw_totals(&stdout)
    }

    /// SIGHUP to the service, by its pid file (`+(readfile(PID) ?? '0')`).
    pub fn signal_service(&self) {
        let text = self.root.read(PID_PATH).ok().flatten().unwrap_or_default();
        let pid = match uc::to_number(&text) {
            Num::Int(i) => u32::try_from(i).unwrap_or(0),
            Num::UInt(_) | Num::Double(_) | Num::NaN => 0,
        };
        if pid > 1
            && let Ok(h) = ProcessHandle::open(pid)
        {
            drop(h.signal(Signal::Hup));
        }
    }

    pub fn clock_status(&self) -> Value {
        let mut ntp = false;
        let mut servers = false;
        if let Ok(Some(sys)) = Uci::new(self.root.clone()).load("system") {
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
        let k = self.read_json(CLOCK_PATH).filter(|v| !v.is_null());
        let synced = k.as_ref().map_or(Value::Null, |v| {
            Value::Bool(v.get("synced").is_some_and(model::loosely_true))
        });
        let stratum = k
            .as_ref()
            .and_then(|v| v.get("stratum"))
            .cloned()
            .unwrap_or(Value::Null);
        let at = k
            .as_ref()
            .and_then(|v| v.get("at"))
            .cloned()
            .unwrap_or(Value::Null);
        let uptime_raw = self
            .root
            .read("/proc/uptime")
            .ok()
            .flatten()
            .unwrap_or_else(|| "0".to_owned());
        let uptime_word = uptime_raw.split(' ').next().unwrap_or_default();
        let uptime = uc::to_number(uptime_word)
            .as_i64()
            .map_or(Value::Null, Value::from);
        json!({
            "ntp": ntp && servers,
            "synced": synced,
            "stratum": stratum,
            "at": at,
            "uptime": uptime,
        })
    }

    pub fn adguard_status(&self) -> Value {
        let installed = self.root.is_executable("/usr/bin/AdGuardHome");
        let enabled = Uci::new(self.root.clone())
            .load("adguardhome")
            .ok()
            .flatten()
            .and_then(|p| {
                p.get("config", "enabled")
                    .and_then(UciValue::as_str)
                    .map(str::to_owned)
            })
            .as_deref()
            == Some("1");
        let state = self
            .read_json("/var/run/milkflint/adguardhome.json")
            .and_then(|v| v.get("state").cloned())
            .unwrap_or(Value::Null);
        json!({ "installed": installed, "enabled": enabled, "state": state })
    }

    pub fn seen_status(&self) -> Value {
        let mut neighs = netlink::neighbors(netlink::AF_INET).unwrap_or_default();
        neighs.extend(netlink::neighbors(netlink::AF_INET6).unwrap_or_default());
        let names = netlink::ifnames(&self.root);
        model::seen_from_neighbors(&neighs, &names)
    }

    pub async fn status(&self) -> Value {
        let now = self.now();
        let st = self.load_state(now);
        let ready = self.sets_ready().await;
        let baseline = self.read_json(TODAY_PATH);
        let now_totals = if baseline.as_ref().and_then(|v| v.get("totals")).is_some() {
            self.totals().await
        } else {
            None
        };
        let today = model::compute_today(baseline.as_ref(), now_totals.as_ref());
        json!({
            "now": now,
            "offset": self.offset(now),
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

impl<R: Runner + 'static> Env<R> {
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
        tokio::task::spawn_blocking(move || {
            if let Err(err) = env.change_locked(&macs, mutate) {
                return json!({ "error": err });
            }
            if cut {
                let addrs = conntrack::addresses_of(&env.root, &macs);
                let _ = conntrack::cut(&env.root, &addrs);
            }
            env.signal_service();
            json!({ "ok": true })
        })
        .await
        .unwrap_or_else(|_| json!({ "error": "write" }))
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
    let e_status = env.clone();
    let e_pause = env.clone();
    let e_extra = env.clone();
    let e_resume = env;
    vec![
        Object::new("milkflint.devicecontrol")
            .method("status", NO_ARGS, move |_c: Call, (): ()| {
                let e = e_status.clone();
                async move { Ok::<_, HandlerError>(e.status().await) }
            })
            .method("pause", PAUSE_POLICY, move |_c: Call, args: UntilArgs| {
                let e = e_pause.clone();
                async move { Ok::<_, HandlerError>(e.pause(args).await) }
            })
            .method("extra", EXTRA_POLICY, move |_c: Call, args: UntilArgs| {
                let e = e_extra.clone();
                async move { Ok::<_, HandlerError>(e.extra(args).await) }
            })
            .method(
                "resume",
                RESUME_POLICY,
                move |_c: Call, args: ResumeArgs| {
                    let e = e_resume.clone();
                    async move { Ok::<_, HandlerError>(e.resume(args).await) }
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
    use milkflint_sys::{FakeClock, FakeRunner};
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
            root: Root::at(dir.path()),
            runner: Arc::new(runner),
            clock: Arc::new(FakeClock::new(1_700_000_000)),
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
        let _script = nft.answer(Err(std::io::Error::from_raw_os_error(2)));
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
        env.mkdir("/etc/milkflint");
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
        env.mkdir(&format!("{RUN_DIR}/device-control.lock"));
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
        let expected = model::nft_put_batch(&st, &[mac.to_owned()], env.now())
            .unwrap()
            .unwrap();
        let batches = nft.seen();
        assert_eq!(batches.len(), 2);
        assert_eq!(batches.last().unwrap().bytes, expected.0);
    }
}
