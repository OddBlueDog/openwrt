//! What the bench needs of the system besides `milkflint-sys`.
//!
//! The time in ms with its fractions, random bytes, the run its tools work
//! on, and files written as ucode's `fs` wrote them.

use std::io::Write as _;
use std::sync::Arc;

use milkflint_core::{uc, ucjson};
use milkflint_sys::{Clock, Host, Root};
use serde_json::Value;

use crate::model::{REQUEST, RUNS, valid_run_id};
use crate::uv;

/// The steady clock in ms, the same for every bench process (ucode's
/// `clock(true)`).
pub fn now_ms(clock: &dyn Clock) -> f64 {
    let t = clock.monotonic();
    uc::f64_of(i64::try_from(t.as_secs()).unwrap_or(i64::MAX))
        .mul_add(1000.0, f64::from(t.subsec_nanos()) / 1_000_000.0)
}

/// When a question left (ms), by the steady clock and by the wall clock the
/// kernel stamps what it receives with.
#[derive(Debug, Clone, Copy)]
pub struct Sent {
    pub at: f64,
    pub wall: f64,
}

impl Sent {
    /// Now.
    pub fn now(clock: &dyn Clock) -> Self {
        let at = now_ms(clock);
        let wall = uc::f64_of(i64::try_from(clock.unix_micros()).unwrap_or(i64::MAX)) / 1000.0;
        Self { at, wall }
    }

    /// How long the answer took that was stamped `stamp` and is read at
    /// `now` (steady): by the stamp, unless the wall clock was set
    /// meanwhile, which shows as an answer before its question or after
    /// `now`.
    pub fn took(self, stamp: Option<f64>, now: f64) -> f64 {
        let read = (now - self.at).max(0.0);
        stamp
            .map(|s| s - self.wall)
            .filter(|took| (0.0..=read + 1.0).contains(took))
            .unwrap_or(read)
    }
}

/// `ms` rounded to `1 / per` ms, as ucode's `int(ms * per + 0.5) / per`.
pub fn rounded(ms: f64, per: f64) -> Value {
    let scaled = ms * per;
    let shifted = scaled + 0.5;
    uv::trunc(shifted).map_or(Value::Null, |v| uv::double(uv::f(v) / per))
}

/// Random bytes (`/dev/urandom`).
pub trait Entropy: Send + Sync + std::fmt::Debug {
    /// `n` bytes, `None` when there are none to be had.
    fn bytes(&self, n: usize) -> Option<Vec<u8>>;
}

/// The kernel's random bytes.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemEntropy;

impl Entropy for SystemEntropy {
    fn bytes(&self, n: usize) -> Option<Vec<u8>> {
        let mut b = vec![0_u8; n];
        getrandom::fill(&mut b).ok()?;
        Some(b)
    }
}

/// What the run's probers run on.
#[derive(Debug)]
pub struct ToolEnv {
    pub host: Host,
    pub entropy: Arc<dyn Entropy>,
    /// This process's id.
    pub pid: u32,
}

/// The run a prober works on.
#[derive(Debug)]
pub struct ToolRun {
    /// `request.json`.
    pub req: Value,
    /// Its folder.
    pub dir: String,
    /// Its recorder's process.
    pub runner: Option<i64>,
    /// When its schedule is over (router ms).
    pub end: f64,
}

impl ToolEnv {
    /// The router itself.
    pub fn system() -> Self {
        Self {
            host: Host::system(),
            entropy: Arc::new(SystemEntropy),
            pid: std::process::id(),
        }
    }

    /// [`now_ms`].
    pub fn now(&self) -> f64 {
        now_ms(self.host.clock.as_ref())
    }

    /// `n` random bytes as lower-case hex (`""` without any).
    pub fn random_hex(&self, n: usize) -> String {
        self.entropy
            .bytes(n)
            .map_or_else(String::new, |b| crate::model::hex(&b))
    }

    /// The run `request.json` names, with this process's id noted in its
    /// `<tool>.pid`; `None` without one.
    pub fn run(&self, tool: &str) -> Option<ToolRun> {
        let root = &self.host.root;
        let req = load_json(root, REQUEST);
        let id = uv::get(&req, "id").as_str().filter(|s| valid_run_id(s))?;
        let dir = format!("{RUNS}/{id}");
        write(root, &format!("{dir}/{tool}.pid"), &self.pid.to_string());
        Some(ToolRun {
            runner: pid_file(root, &format!("{dir}/runner.pid")),
            end: uv::num(uv::get(&req, "end")),
            dir,
            req,
        })
    }

    /// Whether the run is over at `t`: it ended, was stopped, or its
    /// runner is gone.
    pub fn over(&self, run: &ToolRun, t: f64) -> bool {
        let root = &self.host.root;
        t >= run.end
            || root.exists(format!("{}/end.json", run.dir))
            || root.exists(format!("{}/stop", run.dir))
            || !run.runner.is_some_and(|p| runner_alive(root, p))
    }
}

/// `json(readfile(path) ?? 'null')`, `null` when it isn't JSON.
pub fn load_json(root: &Root, path: &str) -> Value {
    root.read_json(path).unwrap_or(Value::Null)
}

/// `save_json`: the value as `%J`, written whole (a missing folder: not
/// written, as ucode's `writefile` failed quietly).
pub fn save_json(root: &Root, path: &str, v: &Value) {
    write(root, path, &ucjson::to_string(v));
}

/// `writefile(path, text)`, atomically so concurrent readers never see
/// half-written pid/heartbeat/stop files.
pub fn write(root: &Root, path: &str, text: &str) {
    drop(root.write_atomic(path, text.as_bytes(), 0o644));
}

/// `v` as a line of a file of JSON lines.
pub fn json_line(v: &Value) -> String {
    let mut line = ucjson::to_string(v);
    line.push('\n');
    line
}

/// A file of JSON lines, open to append.
#[derive(Debug)]
pub struct Lines(Option<std::fs::File>);

impl Lines {
    /// The file at `path`, made when it isn't there; one that can't be
    /// opened takes no lines.
    pub fn open(root: &Root, path: &str) -> Self {
        Self(
            std::fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(root.path(path))
                .ok(),
        )
    }

    /// Adds `line` (with its newline); `false` when it can't be written.
    pub fn add(&mut self, line: &str) -> bool {
        let Some(f) = self.0.as_mut() else {
            return false;
        };
        let before = f.metadata().map(|m| m.len());
        let whole = f.write_all(line.as_bytes()).is_ok();
        if !whole {
            // no room: what did fit goes, or the next line would continue it
            drop(before.and_then(|len| f.set_len(len)));
        }
        whole
    }

    /// Adds `v` as a line, when it can be written.
    pub fn push(&mut self, v: &Value) {
        let _ = self.add(&json_line(v));
    }
}

/// `stat(path)?.size`, 0 when it isn't there.
pub fn size(root: &Root, path: &str) -> u64 {
    std::fs::metadata(root.path(path)).map_or(0, |m| m.len())
}

/// Whether process `pid` is a bench runner (its command line says so).
pub fn runner_alive(root: &Root, pid: i64) -> bool {
    root.read_bytes(format!("/proc/{pid}/cmdline"))
        .ok()
        .flatten()
        .is_some_and(|c| c.windows(12).any(|w| w == b"bench-runner"))
}

/// `+trim(readfile(path) ?? '')` of a pid file, when it's a positive
/// number.
pub fn pid_file(root: &Root, path: &str) -> Option<i64> {
    uc::to_number(uv::trim(&root.read_or_empty(path)))
        .as_i64()
        .filter(|pid| *pid > 0)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::arithmetic_side_effects, reason = "tests")]
pub(crate) mod tests {
    use std::time::Duration;

    use super::*;
    use milkflint_sys::{SystemClock, SystemRunner};
    use tokio::time::Instant;

    /// A steady clock at `at` that runs with tokio's (paused in tests that
    /// would wait).
    #[derive(Debug)]
    pub(crate) struct Running {
        started: Instant,
        at: Duration,
    }

    impl Running {
        pub(crate) fn from(at: Duration) -> Self {
            Self {
                started: Instant::now(),
                at,
            }
        }
    }

    impl Clock for Running {
        fn unix_micros(&self) -> u64 {
            SystemClock.unix_micros()
        }
        fn monotonic(&self) -> Duration {
            self.at + self.started.elapsed()
        }
    }

    /// A clock that jumps `step` at each look, its wall clock `ahead`.
    #[derive(Debug)]
    pub(crate) struct Jumping {
        now: std::sync::Mutex<Duration>,
        step: Duration,
        /// in seconds
        ahead: i64,
    }

    impl Jumping {
        pub(crate) fn by(step: Duration, ahead: i64) -> Self {
            Self {
                now: std::sync::Mutex::default(),
                step,
                ahead,
            }
        }
    }

    impl Clock for Jumping {
        fn monotonic(&self) -> Duration {
            let mut now = self.now.lock().unwrap();
            *now += self.step;
            *now
        }
        fn unix_micros(&self) -> u64 {
            SystemClock
                .unix_micros()
                .strict_add_signed(self.ahead * 1_000_000)
        }
    }

    /// The router's own time and random bytes, on a test's files.
    pub(crate) fn tool_env(root: &Root) -> ToolEnv {
        ToolEnv {
            host: Host::new(root.clone(), SystemRunner, SystemClock),
            ..ToolEnv::system()
        }
    }

    /// The run the tests' tools work on.
    pub(crate) const RUN: &str = "0a1b2c3d4e5f";

    /// A router with [`RUN`] on, asked for as `req` (its id added), recorded by
    /// process 77, and its folder.
    pub(crate) fn router_with_run(req: Value) -> (tempfile::TempDir, Root, String) {
        let tmp = tempfile::tempdir().unwrap();
        let root = Root::at(tmp.path());
        let dir = format!("{RUNS}/{RUN}");
        root.mkdir_all(&dir);
        root.mkdir_all("/proc/77");
        write(
            &root,
            "/proc/77/cmdline",
            "/usr/libexec/milkflint/bench-runner\0",
        );
        write(&root, &format!("{dir}/runner.pid"), "77\n");
        let mut req = req;
        uv::set(req.as_object_mut().unwrap(), "id", Value::from(RUN));
        save_json(&root, REQUEST, &req);
        (tmp, root, dir)
    }

    /// A file of JSON lines, parsed.
    pub(crate) fn lines_of(root: &Root, path: &str) -> Vec<Value> {
        root.read_or_empty(path)
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[test]
    fn a_run_is_over_when_it_says_so_or_its_recorder_is_gone() {
        let (_tmp, root, dir) = router_with_run(serde_json::json!({ "end": 5000 }));
        let env = tool_env(&root);
        let run = env.run("prober").unwrap();
        assert_eq!(
            pid_file(&root, &format!("{dir}/prober.pid")),
            Some(i64::from(env.pid))
        );
        assert!(!env.over(&run, 4999.0) && env.over(&run, 5000.0));
        for says in ["stop", "end.json"] {
            write(&root, &format!("{dir}/{says}"), "");
            assert!(env.over(&run, 0.0), "{says}");
            root.remove(format!("{dir}/{says}"));
        }
        // another program has its number by now
        write(&root, "/proc/77/cmdline", "/bin/sh\0");
        assert!(env.over(&run, 0.0));
        root.remove(format!("{dir}/runner.pid"));
        assert_eq!(env.run("dns").unwrap().runner, None);
        write(&root, REQUEST, "{\"id\":\"../../etc\"}");
        assert!(env.run("dns").is_none());
    }

    #[test]
    fn the_systems_clocks_and_random_bytes() {
        let env = ToolEnv::system();
        assert!(env.now() > 0.0 && env.now() <= env.now());
        assert!(Sent::now(env.host.clock.as_ref()).wall > 1.7e12);
        let (a, b) = (env.random_hex(8), env.random_hex(8));
        assert!(a.len() == 16 && a != b);
    }

    #[test]
    fn how_long_an_answer_took() {
        let sent = Sent {
            at: 1000.0,
            wall: 5000.0,
        };
        // by the kernel's stamp, not by when it was read
        assert_eq!(sent.took(Some(5002.5), 1010.0), 2.5);
        // no stamp, or the wall clock set back or forward
        for stamp in [None, Some(90.0), Some(3_605_000.0)] {
            assert_eq!(sent.took(stamp, 1010.0), 10.0);
        }
        assert_eq!(rounded(0.2504, 1000.0), 0.25);
        assert_eq!(rounded(12.345, 100.0), 12.35);
    }

    /// Runs itself again as a program that may write files of 512 bytes (or
    /// 1024: the shells differ), which fail like a full `/tmp`.
    #[test]
    fn a_line_there_is_no_room_for_leaves_none_of_it() {
        const SMALL: &str = "BENCH_TEST_SMALL_FILES";
        if std::env::var_os(SMALL).is_none() {
            let again = std::process::Command::new("/bin/sh")
                .args(["-c", "trap '' XFSZ; ulimit -f 1; exec \"$0\" \"$@\""])
                .arg(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "os::tests::a_line_there_is_no_room_for_leaves_none_of_it",
                ])
                .envs([(SMALL, "1"), ("LLVM_PROFILE_FILE", "/dev/null")])
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&again.stdout);
            assert!(said.contains("1 passed"), "{said}");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let root = Root::at(tmp.path());
        let mut lines = Lines::open(&root, "/x.jsonl");
        assert!(lines.add("1\n"));
        assert!(!lines.add(&json_line(&Value::from("x".repeat(3000)))));
        // (opened again: the Mac checks the limit where it last wrote)
        assert!(Lines::open(&root, "/x.jsonl").add("3\n"));
        assert_eq!(root.read_or_empty("/x.jsonl"), "1\n3\n");
    }

    #[test]
    fn a_file_that_cant_be_opened_takes_no_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let root = Root::at(tmp.path());
        assert!(!Lines::open(&root, "/none/x.jsonl").add("1\n"));
        assert_eq!(size(&root, "/x.jsonl"), 0);
        write(&root, "/y.jsonl", "0\n");
        let mut read_only = Lines(std::fs::File::open(root.path("/y.jsonl")).ok());
        assert!(!read_only.add("1\n"));
        assert_eq!(root.read_or_empty("/y.jsonl"), "0\n");
        let mut lines = Lines::open(&root, "/x.jsonl");
        lines.push(&Value::from(1));
        lines.push(&Value::Null);
        assert_eq!(root.read_or_empty("/x.jsonl"), "1\nnull\n");
        assert_eq!(size(&root, "/x.jsonl"), 7);
    }
}
