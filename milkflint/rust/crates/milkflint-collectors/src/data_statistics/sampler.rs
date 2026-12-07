//! The sampler (`/usr/libexec/milkflint/usage-history`, procd instance
//! "history" of `milkflint-data-statistics`).
//!
//! While `milkflint.datastats.history` is `'1'` (and Data usage is on) it
//! reads nlbwmon's per-device totals every 5 minutes and appends what each
//! device moved since the last reading to the hour's file, beside
//! nlbwmon's database ([`model::history_dir`]: in RAM, or on the router's
//! storage, the files moved across when that changes). The first reading
//! is only a baseline, kept in
//! RAM (`/tmp/milkflint/usage-history.json`) so a respawn or `--once`
//! carries on; a gap of more than 15 minutes, or a clock that went
//! backwards, starts a new baseline. Nothing is written while the clock is
//! before 2026-01-01. An hour's file is deleted 24 h after the hour ends
//! (one from the future too, once ntpd has said the clock is right), and
//! the whole folder as soon as the switch is found off (the loop then
//! sleeps on until the service's next reload removes the instance).
//!
//! ```text
//! usage-history          the loop
//! usage-history --once   one tick, for tests
//! ```
//!
//! For tests: `USAGE_NOW` (the clock), `USAGE_NLBW` (a program standing in
//! for nlbw), `USAGE_STATE` (the baseline file), `USAGE_CLOCK` (ntpd's state
//! file).

use std::io::Write as _;
use std::time::Duration;

use milkflint_core::ucjson;
use milkflint_sys::{Clock, Cmd, Root, Runner, kept};
use serde_json::{Map, Value, json};
use tracing::warn;

use super::model::{self, CLOCK_SET, DIR, DIR_RAM, EVERY, MAX_GAP};
use super::service::{NLBW, switches};
use crate::ucode::{self, Throw};

/// The baseline.
pub const STATE: &str = "/tmp/milkflint/usage-history.json";
/// What ntpd last said (device-control's hotplug): `{ synced, stratum, at }`.
pub const CLOCK: &str = "/var/run/milkflint/device-control-clock.json";

/// What the environment sets (tests).
#[derive(Debug, Clone, Default)]
pub struct Env {
    /// `USAGE_NOW`.
    pub now: Option<String>,
    /// `USAGE_NLBW`.
    pub nlbw: Option<String>,
    /// `USAGE_STATE`.
    pub state: Option<String>,
    /// `USAGE_CLOCK`.
    pub clock: Option<String>,
}

impl Env {
    /// This process's.
    pub fn from_process() -> Self {
        let var = |k: &str| std::env::var(k).ok();
        Self {
            now: var("USAGE_NOW"),
            nlbw: var("USAGE_NLBW"),
            state: var("USAGE_STATE"),
            clock: var("USAGE_CLOCK"),
        }
    }
}

/// The sampler with what it reads from.
#[derive(Debug)]
pub struct Sampler<'a, R, C> {
    /// Files.
    pub root: &'a Root,
    /// nlbw.
    pub runner: &'a R,
    /// The clock.
    pub clock: &'a C,
    /// The environment's settings.
    pub env: &'a Env,
}

impl<R: Runner, C: Clock> Sampler<'_, R, C> {
    fn state(&self) -> &str {
        self.env.state.as_deref().unwrap_or(STATE)
    }

    fn on(&self) -> bool {
        let (enabled, history) = switches(self.root);
        enabled && history
    }

    /// The figures are gone while it's off, from the storage and RAM alike
    /// (quiet when they already are).
    fn remove_dir(&self) {
        for d in [DIR, DIR_RAM] {
            let dir = self.root.path(d);
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for e in entries.filter_map(Result::ok) {
                    drop(std::fs::remove_file(e.path()));
                }
                drop(std::fs::remove_dir(&dir));
            }
        }
        drop(std::fs::remove_file(self.root.path(self.state())));
    }

    /// Where the hour files go now, those in the other place moved here
    /// first (the Data usage switch changed).
    fn dir(&self) -> &'static str {
        let dir = model::history_dir(self.root);
        let other = if dir == DIR { DIR_RAM } else { DIR };
        if let Err(e) = kept::move_files(self.root, other, dir) {
            warn!("{other} to {dir}: {e}");
        }
        dir
    }

    /// Whether ntpd has said the clock is right.
    fn clock_synced(&self) -> bool {
        self.root
            .read(self.env.clock.as_deref().unwrap_or(CLOCK))
            .ok()
            .flatten()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .is_some_and(|v| v.get("synced") == Some(&Value::Bool(true)))
    }

    async fn nlbw(&self, args: &[&str]) -> Option<String> {
        let program = self.env.nlbw.as_deref().unwrap_or(NLBW);
        let cmd = Cmd::new(program)
            .args(args.iter().copied())
            .max_stdout(8 << 20);
        self.runner.run(cmd).await.ok().map(|o| o.stdout_text())
    }

    /// nlbwmon's totals, `None` when it didn't answer with JSON.
    async fn totals(&self) -> Result<Option<Map<String, Value>>, Throw> {
        let text = self.nlbw(&["-c", "json", "-g", "mac"]).await;
        let parsed = text.and_then(|t| serde_json::from_str::<Value>(&t).ok());
        // ucode's `parsed ? columns(parsed) : null`
        match parsed {
            None | Some(Value::Null | Value::Bool(false)) => Ok(None),
            Some(Value::Number(n)) if n.as_f64() == Some(0.0) => Ok(None),
            Some(Value::String(s)) if s.is_empty() => Ok(None),
            Some(v) => model::columns(&v).map(Some),
        }
    }

    /// The baseline, if it's one to count from at `now`.
    fn baseline(&self, now: i64) -> (Option<Map<String, Value>>, Value) {
        let s: Value = self
            .root
            .read(self.state())
            .ok()
            .flatten()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        let t = s.get("t").and_then(ucode::whole);
        let totals = s.get("totals").and_then(Value::as_object);
        match (t, totals) {
            (Some(t), Some(totals))
                if t <= i128::from(now)
                    && i128::from(now).saturating_sub(t) <= i128::from(MAX_GAP) =>
            {
                (
                    Some(totals.clone()),
                    s.get("period").cloned().unwrap_or(Value::Null),
                )
            }
            _ => (None, Value::Null),
        }
    }

    /// One pass: with the switch off it removes the figures (and the
    /// baseline); with it on, it reads the totals and appends what moved.
    /// Whether it was on.
    ///
    /// # Errors
    /// Where the ucode sampler threw (a baseline's total that isn't a list,
    /// a table row from nlbw that isn't one).
    pub async fn tick(&self) -> Result<bool, Throw> {
        if !self.on() {
            self.remove_dir();
            return Ok(false);
        }
        let now = self
            .env
            .now
            .as_deref()
            .and_then(ucode::int_of_text)
            .unwrap_or_else(|| i64::try_from(self.clock.unix_secs()).unwrap_or(i64::MAX));
        if now < CLOCK_SET {
            return Ok(true);
        }
        // old files go every tick, with or without nlbwmon answering; ones
        // from the future only once the clock is known to be right
        let synced = self.clock_synced();
        let dir = self.dir();
        if let Ok(entries) = std::fs::read_dir(self.root.path(dir)) {
            for e in entries.filter_map(Result::ok) {
                if model::expired(&e.file_name().to_string_lossy(), now, synced) {
                    drop(std::fs::remove_file(e.path()));
                }
            }
        }
        let Some(cur) = self.totals().await? else {
            return Ok(true);
        };
        let (prev, prev_period) = self.baseline(now);
        // totals fell: a new accounting period (count what's new) or
        // nlbwmon reloaded an older database (count nothing); the period is
        // asked for only then and at the first reading
        let fell = model::fell(prev.as_ref(), &cur).inspect_err(|_| self.drop_baseline())?;
        let period = if prev.is_none() || prev_period.is_null() || fell {
            self.nlbw(&["-c", "list"])
                .await
                .as_deref()
                .and_then(model::newest_period)
                .map_or(Value::Null, Value::String)
        } else {
            prev_period.clone()
        };
        let new_period =
            fell && !prev_period.is_null() && !period.is_null() && period != prev_period;
        drop(std::fs::create_dir_all(self.root.path("/tmp/milkflint")));
        let text = ucjson::to_string(&json!({ "t": now, "totals": cur, "period": period }));
        if let Err(e) = self.root.write_atomic(self.state(), text.as_bytes(), 0o644) {
            warn!("{}: {e}", self.state());
        }
        if prev.is_some() {
            let moved = model::moved(
                model::delta(prev.as_ref(), &cur, new_period)
                    .inspect_err(|_| self.drop_baseline())?,
            );
            // the switch may have been turned off while nlbw was read
            if !moved.is_empty() && self.on() {
                drop(std::fs::create_dir_all(self.root.path(dir)));
                let mut line = ucjson::to_string(&json!({ "t": now, "d": moved }));
                line.push('\n');
                let path = self.root.path(model::hour_file(dir, now));
                let written = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                    .and_then(|mut f| f.write_all(line.as_bytes()));
                if let Err(e) = written {
                    warn!("{}: {e}", path.display());
                }
            }
        }
        Ok(true)
    }

    /// A baseline that made ucode's sampler throw: it died there, and
    /// procd started it again into the same throw, tick after tick; this one
    /// lets it go, so the next tick starts a new one.
    fn drop_baseline(&self) {
        drop(std::fs::remove_file(self.root.path(self.state())));
    }

    /// A tick that threw (a baseline, or a table from nlbw, of the wrong
    /// kind): said once in the log.
    fn threw() {
        warn!("a baseline or an nlbw table of the wrong kind: that tick counted nothing");
    }

    /// `--once`: one tick; its exit status (254 where ucode threw).
    pub async fn once(&self) -> u8 {
        if self.tick().await.is_ok() {
            0
        } else {
            Self::threw();
            254
        }
    }

    /// The loop, until the process is stopped. While it's off it only
    /// keeps the folder away: the service's next reload removes the
    /// instance, and exiting would have procd start it again every few
    /// seconds.
    pub async fn run(&self) {
        loop {
            if self.tick().await.is_err() {
                Self::threw();
            }
            tokio::time::sleep(Duration::from_secs(EVERY)).await;
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use super::*;
    use milkflint_sys::{FakeClock, FakeRunner, Output};

    const T0: i64 = 1_800_000_000;

    struct Fixture {
        _dir: tempfile::TempDir,
        root: Root,
    }

    fn fixture(history: &str) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path("/etc/config")).unwrap();
        std::fs::write(
            root.path("/etc/config/milkflint"),
            format!(
                "config datastats 'datastats'\n\toption enabled '1'\n\toption history '{history}'\n"
            ),
        )
        .unwrap();
        Fixture { _dir: dir, root }
    }

    fn table(d: i64, u: i64) -> Output {
        Output::ok(format!(
            r#"{{"columns":["mac","conns","rx_bytes","rx_pkts","tx_bytes","tx_pkts"],"data":[["aa:00:00:00:00:01",1,{d},0,{u},0]]}}"#
        ))
    }

    async fn tick(f: &Fixture, now: i64, runner: &FakeRunner) -> u8 {
        let env = Env {
            now: Some(now.to_string()),
            ..Env::default()
        };
        Sampler {
            root: &f.root,
            runner,
            clock: &FakeClock::new(0),
            env: &env,
        }
        .once()
        .await
    }

    fn lines(f: &Fixture) -> Vec<String> {
        let mut out = Vec::new();
        for name in f.root.list(DIR_RAM) {
            let text = f.root.read(format!("{DIR_RAM}/{name}")).unwrap().unwrap();
            out.extend(text.lines().map(str::to_owned));
        }
        out
    }

    #[tokio::test]
    async fn as_usage_history_sh_runs_it() {
        let f = fixture("1");
        let r = FakeRunner::new()
            .answer("/usr/sbin/nlbw -c json", table(1000, 500))
            .answer("/usr/sbin/nlbw -c list", Output::ok("2026-11-01\n"));
        assert_eq!(tick(&f, T0, &r).await, 0);
        assert!(lines(&f).is_empty(), "the first reading is a baseline");
        assert_eq!(r.seen().len(), 2);
        let r = FakeRunner::new().answer("/usr/sbin/nlbw -c json", table(1500, 600));
        assert_eq!(tick(&f, T0 + 300, &r).await, 0);
        assert_eq!(r.seen().len(), 1, "no period list when nothing fell");
        assert_eq!(
            lines(&f),
            [format!(
                "{{ \"t\": {}, \"d\": {{ \"aa:00:00:00:00:01\": [ 500, 100 ] }} }}",
                T0 + 300
            )]
        );
        assert_eq!(
            f.root.read(STATE).unwrap().unwrap(),
            format!(
                "{{ \"t\": {}, \"totals\": {{ \"aa:00:00:00:00:01\": [ 1500, 600 ] }}, \"period\": \"2026-11-01\" }}",
                T0 + 300
            )
        );
        let r = FakeRunner::new().answer("/usr/sbin/nlbw -c json", table(1500, 600));
        assert_eq!(tick(&f, T0 + 600, &r).await, 0);
        assert_eq!(
            lines(&f).len(),
            1,
            "a device that didn't move leaves no line"
        );
        // the period started: the new reading for both directions
        let r = FakeRunner::new()
            .answer("/usr/sbin/nlbw -c json", table(40, 20))
            .answer(
                "/usr/sbin/nlbw -c list",
                Output::ok("2026-11-01\n2026-12-01\n"),
            );
        assert_eq!(tick(&f, T0 + 900, &r).await, 0);
        assert!(lines(&f).last().unwrap().ends_with("[ 40, 20 ] } }"));
        // fell in the same period: nothing counted
        let r = FakeRunner::new()
            .answer("/usr/sbin/nlbw -c json", table(5, 5))
            .answer("/usr/sbin/nlbw -c list", Output::ok("2026-12-01\n"));
        assert_eq!(tick(&f, T0 + 1200, &r).await, 0);
        assert_eq!(lines(&f).len(), 2);
        // a gap of over 15 minutes: a new baseline
        let r = FakeRunner::new()
            .answer("/usr/sbin/nlbw -c json", table(100, 800))
            .answer("/usr/sbin/nlbw -c list", Output::ok("2026-12-01\n"));
        assert_eq!(tick(&f, T0 + 2200, &r).await, 0);
        assert_eq!(lines(&f).len(), 2);
        // the clock before 2026: nothing at all
        std::fs::remove_file(f.root.path(STATE)).unwrap();
        assert_eq!(tick(&f, 100, &FakeRunner::new()).await, 0);
        assert!(f.root.read(STATE).unwrap().is_none());
    }

    #[tokio::test]
    async fn off_removes_the_figures() {
        let f = fixture("0");
        std::fs::create_dir_all(f.root.path(DIR)).unwrap();
        std::fs::write(f.root.path(format!("{DIR}/2027011508.jsonl")), "x\n").unwrap();
        std::fs::create_dir_all(f.root.path(DIR_RAM)).unwrap();
        std::fs::write(f.root.path(format!("{DIR_RAM}/2027011508.jsonl")), "x\n").unwrap();
        std::fs::create_dir_all(f.root.path("/tmp/milkflint")).unwrap();
        std::fs::write(f.root.path(STATE), "{}").unwrap();
        assert_eq!(tick(&f, T0, &FakeRunner::new()).await, 0);
        assert!(!f.root.exists(DIR) && !f.root.exists(DIR_RAM) && !f.root.exists(STATE));
        assert_eq!(tick(&f, T0, &FakeRunner::new()).await, 0);
    }

    #[tokio::test]
    async fn old_and_future_files() {
        let f = fixture("1");
        std::fs::create_dir_all(f.root.path(DIR_RAM)).unwrap();
        for n in ["1970010100.jsonl", "2096100100.jsonl", "notes.txt"] {
            std::fs::write(f.root.path(format!("{DIR_RAM}/{n}")), "x\n").unwrap();
        }
        // nlbw not answering: the old ones go anyway
        assert_eq!(tick(&f, T0, &FakeRunner::new()).await, 0);
        assert_eq!(f.root.list(DIR_RAM), ["2096100100.jsonl", "notes.txt"]);
        std::fs::create_dir_all(f.root.path("/var/run/milkflint")).unwrap();
        std::fs::write(f.root.path(CLOCK), r#"{"synced":true,"stratum":2,"at":1}"#).unwrap();
        assert_eq!(tick(&f, T0, &FakeRunner::new()).await, 0);
        assert_eq!(f.root.list(DIR_RAM), ["notes.txt"]);
    }

    #[tokio::test]
    async fn a_baseline_of_the_wrong_kind_is_let_go() {
        let f = fixture("1");
        std::fs::create_dir_all(f.root.path("/tmp/milkflint")).unwrap();
        std::fs::write(
            f.root.path(STATE),
            format!(r#"{{"t":{T0},"totals":{{"aa:00:00:00:00:01":"x"}},"period":"2026-11-01"}}"#),
        )
        .unwrap();
        let r = FakeRunner::new().answer("/usr/sbin/nlbw -c json", table(1, 1));
        assert_eq!(tick(&f, T0 + 300, &r).await, 254);
        assert!(f.root.read(STATE).unwrap().is_none());
        let r = FakeRunner::new()
            .answer("/usr/sbin/nlbw -c json", table(1, 1))
            .answer("/usr/sbin/nlbw -c list", Output::ok("2026-11-01\n"));
        assert_eq!(tick(&f, T0 + 600, &r).await, 0);
        assert!(f.root.read(STATE).unwrap().is_some());
    }

    #[tokio::test]
    async fn the_files_follow_nlbwmons_database() {
        let f = fixture("1");
        let hour = model::hour_file("", T0).trim_start_matches('/').to_owned();
        std::fs::create_dir_all(f.root.path(DIR)).unwrap();
        std::fs::write(f.root.path(format!("{DIR}/{hour}")), "x\n").unwrap();
        // nlbwmon in RAM (OpenWrt's default): the files move there
        assert_eq!(tick(&f, T0, &FakeRunner::new()).await, 0);
        assert_eq!(f.root.list(DIR_RAM), std::slice::from_ref(&hour));
        assert!(!f.root.exists(DIR));
        // nlbwmon on the storage: back they go
        std::fs::write(
            f.root.path("/etc/config/nlbwmon"),
            "config nlbwmon\n\toption database_directory '/etc/nlbwmon'\n",
        )
        .unwrap();
        assert_eq!(tick(&f, T0, &FakeRunner::new()).await, 0);
        assert_eq!(f.root.list(DIR), [hour]);
        assert!(!f.root.exists(DIR_RAM));
    }
}
