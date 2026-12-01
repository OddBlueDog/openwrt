//! `/usr/libexec/milkflint/banip-install <msmtp|conntrack>`: installs an
//! optional helper package for banIP (`msmtp` or `conntrack`).
//!
//! Records progress and the last 2000 bytes of log in
//! `/tmp/milkflint-banip/install.json`. Replaces `features/banip/bin/banip-install`.

use std::ffi::OsString;
use std::sync::Arc;
use std::time::Duration;

use milkflint_core::{uc, ucjson};
use milkflint_sys::{Clock, Cmd, Root, Runner, SystemClock, SystemRunner};
use serde_json::json;

use super::{DIR, INSTALL};

const LOG: &str = "/tmp/milkflint-banip/install.log";
const APK: &str = "/usr/bin/apk";
const LOG_TAIL: usize = 2000;

/// Runs `apk update && apk add <pkg>` for `msmtp` or `conntrack`, updating
/// [`INSTALL`] atomically before and after.
pub async fn run<R: Runner>(root: &Root, runner: &R, clock: &dyn Clock, pkg: &str) -> u8 {
    if !matches!(pkg, "msmtp" | "conntrack") {
        return 2;
    }
    drop(std::fs::create_dir_all(root.path(DIR)));
    let started = i64::try_from(clock.unix_secs()).unwrap_or(i64::MAX);
    let busy = format!(
        "{}\n",
        ucjson::to_string(&json!({
            "busy": true,
            "package": pkg,
            "started": started,
        }))
    );
    drop(root.write_atomic(INSTALL, busy.as_bytes(), 0o644));

    let timeout = Duration::from_mins(10);
    let mut log_bytes: Vec<u8> = Vec::new();
    let ok = match runner
        .run(Cmd::new(APK).arg("update").merge_stderr().timeout(timeout))
        .await
    {
        Ok(up) => {
            log_bytes.extend_from_slice(&up.stdout);
            if up.code == Some(0) {
                match runner
                    .run(
                        Cmd::new(APK)
                            .args(["add", pkg])
                            .merge_stderr()
                            .timeout(timeout),
                    )
                    .await
                {
                    Ok(add) => {
                        log_bytes.extend_from_slice(&add.stdout);
                        add.code == Some(0)
                    }
                    Err(_) => false,
                }
            } else {
                false
            }
        }
        Err(_) => false,
    };

    drop(root.write_atomic(LOG, &log_bytes, 0o644));
    let start = log_bytes.len().saturating_sub(LOG_TAIL);
    let tail_raw = String::from_utf8_lossy(log_bytes.get(start..).unwrap_or_default());
    // If tail sliced mid-UTF-8 codepoint, uc::substr / lossy keeps valid JSON text.
    let tail = uc::substr(&tail_raw, -2000, None);
    let finished = i64::try_from(clock.unix_secs()).unwrap_or(i64::MAX);
    let done = format!(
        "{}\n",
        ucjson::to_string(&json!({
            "busy": false,
            "package": pkg,
            "ok": ok,
            "finished": finished,
            "log": tail,
        }))
    );
    drop(root.write_atomic(INSTALL, done.as_bytes(), 0o644));
    u8::from(!ok)
}

/// CLI entry point for `/usr/libexec/milkflint/banip-install`.
pub fn main(args: &[OsString]) -> u8 {
    let pkg = args
        .first()
        .map_or_else(String::new, |a| a.to_string_lossy().into_owned());
    if !matches!(pkg.as_str(), "msmtp" | "conntrack") {
        return 2;
    }
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 1;
    };
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    rt.block_on(run(&Root::system(), &SystemRunner, &*clock, &pkg))
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::unwrap_used,
    reason = "tests"
)]
mod tests {
    use milkflint_sys::{FakeClock, FakeRunner, Output};
    use serde_json::Value;

    use super::*;

    #[tokio::test]
    async fn installs_allowed_packages_and_records_status() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let clock = FakeClock::new(500);
        let runner = FakeRunner::new()
            .answer("/usr/bin/apk update", Output::ok("fetch ok\n"))
            .answer("/usr/bin/apk add msmtp", Output::ok("installed msmtp\n"));

        assert_eq!(run(&root, &runner, &clock, "badpkg").await, 2);
        assert!(!root.exists(INSTALL));

        assert_eq!(run(&root, &runner, &clock, "msmtp").await, 0);
        let st: Value = serde_json::from_str(&root.read(INSTALL).unwrap().unwrap()).unwrap();
        assert_eq!(st["busy"], false);
        assert_eq!(st["package"], "msmtp");
        assert_eq!(st["ok"], true);
        assert_eq!(st["finished"], 500);
        assert_eq!(st["log"], "fetch ok\ninstalled msmtp\n");
    }

    #[tokio::test]
    async fn records_failure_when_apk_fails() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let clock = FakeClock::new(600);
        let runner = FakeRunner::new()
            .answer("/usr/bin/apk update", Output::ok("ok\n"))
            .answer(
                "/usr/bin/apk add conntrack",
                Output {
                    code: Some(1),
                    stdout: b"ERROR: unsatisfiable\n".to_vec(),
                    ..Output::default()
                },
            );
        assert_eq!(run(&root, &runner, &clock, "conntrack").await, 1);
        let st: Value = serde_json::from_str(&root.read(INSTALL).unwrap().unwrap()).unwrap();
        assert_eq!(st["ok"], false);
        assert!(st["log"].as_str().unwrap().contains("unsatisfiable"));
    }
}
