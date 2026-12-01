//! What the bench needs of the system besides `milkflint-sys`: the
//! monotonic clock every bench process shares (ucode's `clock(true)`, in
//! ms), random bytes, and files written as ucode's `fs` wrote them.

use std::future::Future;
use std::io::Write as _;

use milkflint_core::{uc, ucjson};
use milkflint_sys::{Root, system_monotonic, system_realtime};
use serde_json::Value;

/// The clocks: the system's monotonic one (shared by the bench's
/// processes: the plugin, the runner, its prober), and the wall's.
pub trait BenchClock: Send + Sync + std::fmt::Debug {
    /// `CLOCK_MONOTONIC` in ms (`clock(true)[0] * 1000 + [1] / 1e6`).
    fn now_ms(&self) -> f64;
    /// The wall clock in ms (`clock()`).
    fn wall_ms(&self) -> f64;
    /// `time()`.
    fn wall_secs(&self) -> i64;
    /// `clock(true)[0]`: whole seconds.
    fn now_secs(&self) -> i64 {
        crate::uv::trunc(self.now_ms() / 1000.0).unwrap_or(0)
    }
    /// `c[0] * 1000 + c[1] / 1000000` in ucode's integers: whole ms.
    fn now_ms_int(&self) -> i64 {
        crate::uv::trunc(self.now_ms()).unwrap_or(0)
    }
}

/// The system's clocks.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemBenchClock;

fn ms((sec, nsec): (i64, i64)) -> f64 {
    uc::f64_of(sec.saturating_mul(1000)) + uc::f64_of(nsec) / 1_000_000.0
}

impl BenchClock for SystemBenchClock {
    fn now_ms(&self) -> f64 {
        ms(system_monotonic())
    }

    fn wall_ms(&self) -> f64 {
        ms(system_realtime())
    }

    fn wall_secs(&self) -> i64 {
        system_realtime().0
    }

    fn now_secs(&self) -> i64 {
        system_monotonic().0
    }

    fn now_ms_int(&self) -> i64 {
        let (sec, nsec) = system_monotonic();
        sec.saturating_mul(1000).saturating_add(nsec / 1_000_000)
    }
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

/// What the run's tools (the probers, the watchdog) run on.
#[derive(Debug)]
pub struct ToolEnv {
    pub root: Root,
    pub clock: std::sync::Arc<dyn BenchClock>,
    pub entropy: std::sync::Arc<dyn Entropy>,
    /// This process's id.
    pub pid: u32,
}

impl ToolEnv {
    /// The router itself.
    pub fn system() -> Self {
        Self {
            root: Root::system(),
            clock: std::sync::Arc::new(SystemBenchClock),
            entropy: std::sync::Arc::new(SystemEntropy),
            pid: std::process::id(),
        }
    }

    /// `clock(true)` in ms.
    pub fn now(&self) -> f64 {
        self.clock.now_ms()
    }

    /// `n` random bytes as lower-case hex (`""` without any).
    pub fn random_hex(&self, n: usize) -> String {
        self.entropy
            .bytes(n)
            .map_or_else(String::new, |b| crate::model::hex(&b))
    }
}

/// Runs a tool's work on a runtime of its own (one thread, as the ucode
/// programs had); `None` when there's none to be had.
pub fn block_on<F: Future>(work: F) -> Option<F::Output> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()
        .map(|rt| rt.block_on(work))
}

/// `json(readfile(path) ?? 'null')`, `null` when it isn't JSON.
pub fn load_json(root: &Root, path: &str) -> Value {
    root.read_bytes(path)
        .ok()
        .flatten()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null)
}

/// `save_json`: the value as `%J`, written whole (a missing folder: not
/// written, as ucode's `writefile` failed quietly).
pub fn save_json(root: &Root, path: &str, v: &Value) {
    drop(root.write_atomic(path, ucjson::to_string(v).as_bytes(), 0o644));
}

/// `writefile(path, text)`, atomically so concurrent readers never see
/// half-written pid/heartbeat/stop files.
pub fn write(root: &Root, path: &str, text: &str) {
    drop(root.write_atomic(path, text.as_bytes(), 0o644));
}

/// `open(path, 'a')` and a write: `false` when it can't be opened.
pub fn append(root: &Root, path: &str, text: &str) -> bool {
    std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(root.path(path))
        .is_ok_and(|mut f| f.write_all(text.as_bytes()).is_ok())
}

/// `mkdir(dir)`: one level, an error (it's there) ignored.
pub fn mkdir(root: &Root, dir: &str) {
    drop(std::fs::create_dir(root.path(dir)));
}

/// `unlink(path)`.
pub fn unlink(root: &Root, path: &str) {
    drop(std::fs::remove_file(root.path(path)));
}

/// `rmdir(path)`.
pub fn rmdir(root: &Root, path: &str) {
    drop(std::fs::remove_dir(root.path(path)));
}

/// `stat(path)?.size`.
pub fn size(root: &Root, path: &str) -> Option<u64> {
    std::fs::metadata(root.path(path)).ok().map(|m| m.len())
}

/// `stat(path) != null`.
pub fn exists(root: &Root, path: &str) -> bool {
    root.exists(path)
}

/// `stat(path)?.type == 'directory'`.
pub fn is_dir(root: &Root, path: &str) -> bool {
    std::fs::metadata(root.path(path)).is_ok_and(|m| m.is_dir())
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
    let text = root.read_or_empty(path);
    match uc::to_number(crate::uv::trim(&text)) {
        uc::Num::Int(i) if i > 0 => Some(i),
        _ => None,
    }
}
