//! `bench-watchdog PID DEADLINE RUN`: the runner's watchdog.
//!
//! Every 2 s it looks at the runner `PID`. Gone without saying how its run
//! ended (no `end.json`), it says so. Still there at `DEADLINE` (the
//! router's monotonic clock, in seconds), it kills it and everything it
//! started (its process group: the prober, the DNS prober, a stuck `tc`),
//! ends its run and logs it. The runner starts it in a process group of
//! its own, before anything else. Arguments that aren't numbers (PID,
//! DEADLINE) or a run id (hex): exit 1.

use std::ffi::OsString;
use std::sync::Arc;
use std::time::Duration;

use milkflint_sys::signal::{Signal, send_group, send_pid};
use milkflint_sys::{Cmd, Root, Runner, SystemRunner};
use serde_json::json;

use crate::model::RUNS;
use crate::os::{self, BenchClock, SystemBenchClock};

/// How often it looks (`while sleep 2`).
pub const TICK: Duration = Duration::from_secs(2);
const LOGGER: &str = "/usr/bin/logger";
/// Why a run ended, as the watchdog says it.
pub const GONE: &str = "the router stopped recording unexpectedly";
pub const OVERRAN: &str = "the run went past its end, so its watchdog stopped it";

/// Its arguments, as the shell script took them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    /// The runner, as given (its `/proc` folder's name).
    pub pid: String,
    /// When it's past its end (monotonic seconds); `None` for a number too
    /// big for the shell's `test`, which is never "before" it.
    pub deadline: Option<i64>,
    /// The run (lower-case hex).
    pub run: String,
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// `PID DEADLINE RUN` (more are ignored), or `None` (exit 1).
pub fn args(given: &[OsString]) -> Option<Args> {
    let arg = |i: usize| given.get(i).map_or(Some(""), |a| a.to_str());
    let (pid, deadline, run) = (arg(0)?, arg(1)?, arg(2)?);
    let hex = !run.is_empty()
        && run
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    (digits(pid) && digits(deadline) && hex).then(|| Args {
        pid: pid.to_owned(),
        deadline: deadline.parse().ok(),
        run: run.to_owned(),
    })
}

/// The process group (field 5) of a `/proc/<pid>/stat` line.
/// Parses after the last `") "` so comm names containing spaces or
/// parentheses don't shift field indices.
pub fn stat_group(stat: &str) -> String {
    let line = stat.split('\n').next().unwrap_or_default();
    if let Some((_, rest)) = line.rsplit_once(") ") {
        // After ") ": field 3 is state (0), field 4 is ppid (1), field 5 is pgrp (2).
        return rest.split(' ').nth(2).unwrap_or_default().to_owned();
    }
    if !line.contains(' ') {
        return line.to_owned();
    }
    line.split(' ').nth(4).unwrap_or_default().to_owned()
}

/// The runner's group to kill, when it's one: a number above 1, not the
/// watchdog's own.
pub fn group_to_kill(group: &str, mine: &str) -> Option<i32> {
    if !digits(group) || group == mine {
        return None;
    }
    group.parse::<i32>().ok().filter(|g| *g > 1)
}

/// Sends signals (a fake in tests).
pub trait Signals: Send + Sync + std::fmt::Debug {
    /// `kill -9 PID`.
    fn kill(&self, pid: i32);
    /// `kill -9 -- -GROUP`.
    fn kill_group(&self, group: i32);
}

/// The kernel's.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemSignals;

impl Signals for SystemSignals {
    fn kill(&self, pid: i32) {
        send_pid(i64::from(pid), Signal::Kill);
    }

    fn kill_group(&self, group: i32) {
        send_group(i64::from(group), Signal::Kill);
    }
}

/// What the watchdog runs on.
#[derive(Debug)]
pub struct Dog<R: Runner = SystemRunner> {
    pub root: Root,
    pub runner: Arc<R>,
    pub clock: Arc<dyn BenchClock>,
    pub signals: Arc<dyn Signals>,
}

/// What a look found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// Still recording, before its deadline.
    Wait,
    /// The runner is gone.
    Gone,
    /// Past its deadline.
    Overran,
}

impl<R: Runner> Dog<R> {
    /// `grep -q bench-runner /proc/$PID/cmdline`.
    fn running(&self, pid: &str) -> bool {
        pid.parse::<i64>()
            .is_ok_and(|p| os::runner_alive(&self.root, p))
    }

    /// One look at the runner.
    pub fn look(&self, a: &Args) -> Look {
        if !self.running(&a.pid) {
            return Look::Gone;
        }
        match a.deadline {
            Some(d) if self.clock.now_secs() < d => Look::Wait,
            _ => Look::Overran,
        }
    }

    /// `end.json`, unless the runner wrote it.
    pub fn ended(&self, run: &str, reason: &str) {
        let path = format!("{RUNS}/{run}/end.json");
        if os::exists(&self.root, &path) {
            return;
        }
        let end = json!({ "reason": reason, "by": "watchdog", "at": self.clock.now_ms_int() });
        os::save_json(&self.root, &path, &end);
    }

    /// Kills the runner and its group.
    fn stop(&self, pid: &str) {
        let group = stat_group(&self.root.read_or_empty(format!("/proc/{pid}/stat")));
        let mine = stat_group(&self.root.read_or_empty("/proc/self/stat"));
        if let Some(g) = group_to_kill(&group, &mine) {
            self.signals.kill_group(g);
        }
        if let Ok(p) = pid.parse::<i32>() {
            self.signals.kill(p);
        }
    }

    /// Watches until the runner is gone or has been stopped; the exit code.
    pub async fn watch(&self, a: &Args, tick: Duration) -> u8 {
        loop {
            tokio::time::sleep(tick).await;
            match self.look(a) {
                Look::Wait => {}
                Look::Gone => {
                    self.ended(&a.run, GONE);
                    return 0;
                }
                Look::Overran => {
                    self.stop(&a.pid);
                    self.ended(&a.run, OVERRAN);
                    let msg = format!("test bench run {} went past its end: stopped", a.run);
                    drop(
                        self.runner
                            .run(Cmd::new(LOGGER).args(["-t", "bench-watchdog", &msg]))
                            .await,
                    );
                    return 0;
                }
            }
        }
    }
}

/// `bench-watchdog`.
pub fn main(given: &[OsString]) -> u8 {
    let Some(a) = args(given) else {
        return 1;
    };
    let dog = Dog {
        root: Root::system(),
        runner: Arc::new(SystemRunner),
        clock: Arc::new(SystemBenchClock),
        signals: Arc::new(SystemSignals),
    };
    os::block_on(async move { dog.watch(&a, TICK).await }).unwrap_or(1)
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
    use milkflint_sys::{FakeRunner, Output};
    use std::sync::Mutex;

    #[derive(Debug, Default)]
    struct Kills(Mutex<Vec<String>>);

    impl Signals for Kills {
        fn kill(&self, pid: i32) {
            self.0.lock().unwrap().push(format!("{pid}"));
        }
        fn kill_group(&self, group: i32) {
            self.0.lock().unwrap().push(format!("-{group}"));
        }
    }

    #[derive(Debug)]
    struct At(f64);

    impl BenchClock for At {
        fn now_ms(&self) -> f64 {
            self.0
        }
        fn wall_ms(&self) -> f64 {
            0.0
        }
        fn wall_secs(&self) -> i64 {
            0
        }
    }

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    #[test]
    fn its_arguments() {
        assert_eq!(
            args(&os(&["12", "300", "0a1b2c3d4e5f", "extra"])),
            Some(Args {
                pid: "12".into(),
                deadline: Some(300),
                run: "0a1b2c3d4e5f".into()
            })
        );
        // a deadline the shell's `test` can't read is never before it
        assert_eq!(
            args(&os(&["12", "99999999999999999999", "ab"]))
                .unwrap()
                .deadline,
            None
        );
        for bad in [
            &["", "1", "ab"][..],
            &["1", "1"],
            &["1x", "1", "ab"],
            &["1", "-1", "ab"],
            &["1", "1", "AB"],
            &["1", "1", "a/b"],
        ] {
            assert_eq!(args(&os(bad)), None, "{bad:?}");
        }
    }

    #[test]
    fn process_groups() {
        assert_eq!(stat_group("77 (bench-runner) S 1 77 77 0 -1\n"), "77");
        assert_eq!(stat_group("77"), "77");
        assert_eq!(stat_group("1 (a) S"), "");
        assert_eq!(group_to_kill("77", "80"), Some(77));
        assert_eq!(group_to_kill("80", "80"), None);
        assert_eq!(group_to_kill("1", "80"), None);
        assert_eq!(group_to_kill("", "80"), None);
        assert_eq!(group_to_kill("99999999999", "80"), None);
    }

    fn fixture(
        cmdline: &str,
        now_ms: f64,
    ) -> (
        tempfile::TempDir,
        Dog<FakeRunner>,
        Arc<Kills>,
        Arc<FakeRunner>,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path("/proc/77")).unwrap();
        std::fs::create_dir_all(root.path("/proc/self")).unwrap();
        std::fs::create_dir_all(root.path(format!("{RUNS}/abc"))).unwrap();
        std::fs::write(root.path("/proc/77/cmdline"), cmdline).unwrap();
        std::fs::write(
            root.path("/proc/77/stat"),
            "77 (bench-runner) T 1 77 77 0 -1 4194560\n",
        )
        .unwrap();
        std::fs::write(
            root.path("/proc/self/stat"),
            "90 (bench-watchdog) S 1 90 90 0\n",
        )
        .unwrap();
        let kills = Arc::new(Kills::default());
        let runner = Arc::new(FakeRunner::new().answer("/usr/bin/logger", Output::ok("")));
        let signals: Arc<dyn Signals> = Arc::<Kills>::clone(&kills);
        let dog = Dog {
            root,
            runner: Arc::clone(&runner),
            clock: Arc::new(At(now_ms)),
            signals,
        };
        (dir, dog, kills, runner)
    }

    fn end(dog: &Dog<FakeRunner>) -> Option<String> {
        dog.root.read(format!("{RUNS}/abc/end.json")).unwrap()
    }

    #[tokio::test]
    async fn a_runner_past_its_end_is_killed_with_its_group() {
        let (_d, dog, kills, runner) = fixture("/usr/libexec/milkflint/bench-runner\0", 500_250.5);
        let a = Args {
            pid: "77".into(),
            deadline: Some(500),
            run: "abc".into(),
        };
        assert_eq!(dog.watch(&a, Duration::ZERO).await, 0);
        assert_eq!(*kills.0.lock().unwrap(), ["-77", "77"]);
        assert_eq!(
            end(&dog).unwrap(),
            "{ \"reason\": \"the run went past its end, so its watchdog stopped it\", \"by\": \"watchdog\", \"at\": 500250 }"
        );
        assert_eq!(
            runner.seen()[0].display(),
            "/usr/bin/logger -t bench-watchdog test bench run abc went past its end: stopped"
        );
    }

    #[tokio::test]
    async fn before_its_end_it_waits() {
        let (_d, dog, kills, _r) = fixture(
            "/usr/bin/ucode\0/usr/libexec/milkflint/bench-runner\0",
            499_999.0,
        );
        let a = Args {
            pid: "77".into(),
            deadline: Some(500),
            run: "abc".into(),
        };
        assert_eq!(dog.look(&a), Look::Wait);
        assert!(kills.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_runner_gone_ends_its_run_unless_it_said_how() {
        let (_d, dog, kills, _r) = fixture("/bin/sh\0", 1000.0);
        let a = Args {
            pid: "77".into(),
            deadline: Some(500),
            run: "abc".into(),
        };
        assert_eq!(dog.watch(&a, Duration::ZERO).await, 0);
        assert!(kills.0.lock().unwrap().is_empty());
        assert_eq!(
            end(&dog).unwrap(),
            "{ \"reason\": \"the router stopped recording unexpectedly\", \"by\": \"watchdog\", \"at\": 1000 }"
        );
        std::fs::write(
            dog.root.path(format!("{RUNS}/abc/end.json")),
            "{\"reason\":\"completed\"}",
        )
        .unwrap();
        assert_eq!(dog.watch(&a, Duration::ZERO).await, 0);
        assert_eq!(end(&dog).unwrap(), "{\"reason\":\"completed\"}");
    }
}
