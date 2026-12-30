//! `/usr/libexec/milkflint/banip-install <msmtp|conntrack>`: installs an
//! optional helper package for banIP (`msmtp` or `conntrack`).
//!
//! Records progress and the last 2000 bytes of log in
//! `/tmp/milkflint-banip/install.json`. Replaces `features/banip/bin/banip-install`.

use std::borrow::Cow;
use std::ffi::OsString;
use std::time::Duration;

use milkflint_core::ucjson;
use milkflint_sys::{Cmd, Host, Output, Runner, block_on};
use serde_json::{Value, json};

use super::{DIR, INSTALL};

const LOG: &str = "/tmp/milkflint-banip/install.log";
const APK: &str = "/usr/bin/apk";
const LOG_TAIL: usize = 2000;

/// Runs `apk update && apk add <pkg>` for `msmtp` or `conntrack`, updating
/// [`INSTALL`] atomically before and after.
pub async fn run<R: Runner>(host: &Host<R>, pkg: &str) -> u8 {
    if !matches!(pkg, "msmtp" | "conntrack") {
        return 2;
    }
    let root = &host.root;
    root.mkdir_all(DIR);
    let state = |state: &Value| {
        let text = format!("{}\n", ucjson::to_string(state));
        drop(root.write_atomic(INSTALL, text.as_bytes(), 0o644));
    };
    state(&json!({ "busy": true, "package": pkg, "started": host.now() }));

    let mut log: Vec<u8> = Vec::new();
    let mut ok = true;
    for args in [&["update"][..], &["add", pkg]] {
        let cmd = Cmd::new(APK).args(args).merge_stderr();
        let ran = host.run(cmd.timeout(Duration::from_mins(10))).await;
        ok = ran.as_ref().is_some_and(Output::success);
        log.extend(ran.into_iter().flat_map(|o| o.stdout));
        if !ok {
            break;
        }
    }

    drop(root.write_atomic(LOG, &log, 0o644));
    let start = log.len().saturating_sub(LOG_TAIL);
    let tail = String::from_utf8_lossy(log.get(start..).unwrap_or_default());
    state(&json!({
        "busy": false,
        "package": pkg,
        "ok": ok,
        "finished": host.now(),
        "log": tail,
    }));
    u8::from(!ok)
}

/// `/usr/libexec/milkflint/banip-install <msmtp|conntrack>`.
pub fn main(args: &[OsString]) -> u8 {
    let pkg = args
        .first()
        .map_or(Cow::Borrowed(""), |a| a.to_string_lossy());
    block_on(run(&Host::system(), &pkg)).unwrap_or(1)
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::unwrap_used,
    reason = "tests"
)]
mod tests {
    use milkflint_sys::{FakeClock, FakeRunner, Root};

    use super::*;

    #[tokio::test]
    async fn installs_allowed_packages_and_records_status() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let runner = FakeRunner::new()
            .answer("/usr/bin/apk update", Output::ok("fetch ok\n"))
            .answer("/usr/bin/apk add msmtp", Output::ok("installed msmtp\n"));
        let host = Host::new(root.clone(), runner, FakeClock::new(500));

        assert_eq!(run(&host, "badpkg").await, 2);
        assert!(!root.exists(INSTALL));

        assert_eq!(run(&host, "msmtp").await, 0);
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
        let host = Host::new(root.clone(), runner, FakeClock::new(600));
        assert_eq!(run(&host, "conntrack").await, 1);
        let st: Value = serde_json::from_str(&root.read(INSTALL).unwrap().unwrap()).unwrap();
        assert_eq!(st["ok"], false);
        assert!(st["log"].as_str().unwrap().contains("unsatisfiable"));
    }

    #[tokio::test]
    async fn without_the_package_lists_nothing_is_added() {
        for (update, log) in [
            (Some(Output::failed(4, "")), ""),
            // apk couldn't even be started
            (None, ""),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let runner = FakeRunner::new();
            let runner = match update {
                Some(out) => runner.answer("/usr/bin/apk update", out),
                None => runner,
            };
            let host = Host::new(Root::at(dir.path()), runner, FakeClock::new(700));
            assert_eq!(run(&host, "msmtp").await, 1);
            assert_eq!(host.runner.seen().len(), 1, "no add after a failed update");
            assert_eq!(
                host.root.read_json(INSTALL).unwrap(),
                json!({ "busy": false, "package": "msmtp", "ok": false, "finished": 700, "log": log })
            );
        }
    }

    /// The log's end is kept, cut between characters.
    #[tokio::test]
    async fn a_long_log_keeps_its_end() {
        let dir = tempfile::tempdir().unwrap();
        let text = "\u{e9}".repeat(3000) + "x";
        let runner = FakeRunner::new().answer(
            "/usr/bin/apk update",
            Output {
                code: Some(1),
                stdout: text.into_bytes(),
                ..Output::default()
            },
        );
        let host = Host::new(Root::at(dir.path()), runner, FakeClock::new(700));
        assert_eq!(run(&host, "msmtp").await, 1);
        let state = host.root.read_json(INSTALL).unwrap();
        let end = state["log"].as_str().unwrap();
        assert!(
            end.chars().count() <= 2000 && end.ends_with("\u{e9}x"),
            "{}",
            end.len()
        );
    }
}
