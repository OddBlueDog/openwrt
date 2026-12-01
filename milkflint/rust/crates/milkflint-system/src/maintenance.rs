//! Features "admin-password", "backup-reset" and "upgrade": whether root has
//! a password, the factory reset, and the firmware upgrade's check, start
//! and discard. Replace those features' `rpcd.uc`.
//!
//! The factory reset and the sysupgrade start as the plugins started them,
//! two seconds after the reply (so it reaches the page first), on their own
//! (`( … ) &`): they outlive this process.

use std::sync::Arc;
use std::time::Duration;

use milkflint_core::uc::trim;
use milkflint_sys::{Cmd, Root, Runner, SystemRunner};
use milkflint_ubus::{ArgType, Call, HandlerError, NO_ARGS, Object, Policy};
use serde::Deserialize;
use serde_json::{Value, json};

/// Where cgi-io leaves the uploaded image.
pub const IMAGE: &str = "/tmp/firmware.bin";
/// How long the reply has to get out before a reset or upgrade starts.
pub const LATER: Duration = Duration::from_secs(2);

/// Whether root's line in `/etc/shadow` has a password (the last root line
/// counts; a fresh install has `root::…`).
pub fn password_set(shadow: &str) -> bool {
    let mut hash: Option<&str> = None;
    for line in shadow.split('\n') {
        let mut f = line.split(':');
        if f.next() == Some("root") {
            hash = Some(f.next().unwrap_or(""));
        }
    }
    hash.is_some_and(|h| !h.is_empty())
}

/// `start`'s arguments: `{ keep: true, force: false }`.
pub const START: &Policy = &[("keep", ArgType::Bool), ("force", ArgType::Bool)];

/// `start`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct StartArgs {
    /// `false`: don't keep the settings (`-n`).
    pub keep: Option<bool>,
    /// `true`: install although the checks failed (`-F`).
    pub force: Option<bool>,
}

/// sysupgrade's command for these arguments.
pub fn sysupgrade(args: &StartArgs) -> Cmd {
    let mut cmd = Cmd::new("/sbin/sysupgrade");
    if args.keep == Some(false) {
        cmd = cmd.arg("-n");
    }
    if args.force == Some(true) {
        cmd = cmd.arg("-F");
    }
    cmd.arg(IMAGE)
}

#[derive(Debug)]
struct Maintenance<R> {
    root: Root,
    runner: Arc<R>,
    later: Duration,
    triggered: std::sync::atomic::AtomicBool,
}

impl<R: Runner + 'static> Maintenance<R> {
    /// Starts `cmd` after [`Self::later`], on its own.
    fn start_later(&self, cmd: Cmd) {
        if self
            .triggered
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            return;
        }
        let runner = Arc::clone(&self.runner);
        let later = self.later;
        drop(tokio::spawn(async move {
            tokio::time::sleep(later).await;
            if let Err(e) = runner.start(cmd.clone()) {
                tracing::error!("couldn't start {}: {e}", cmd.display());
            }
        }));
    }

    fn admin_status(&self) -> Value {
        let shadow = zeroize::Zeroizing::new(
            self.root
                .read("/etc/shadow")
                .ok()
                .flatten()
                .unwrap_or_default(),
        );
        json!({ "set": password_set(&shadow) })
    }

    fn factory_reset(&self) -> Value {
        self.start_later(Cmd::new("/sbin/firstboot").args(["-r", "-y"]));
        json!({ "scheduled": true })
    }

    fn present(&self) -> Option<u64> {
        std::fs::symlink_metadata(self.root.path(IMAGE))
            .ok()
            .filter(std::fs::Metadata::is_file)
            .map(|m| m.len())
    }

    /// `popen(cmd + ' 2>&1')`: the exit code and both outputs together.
    async fn run(&self, cmd: Cmd) -> (Option<i32>, String) {
        match self.runner.run(cmd.merge_stderr()).await {
            Ok(o) => (o.code, o.stdout_text()),
            Err(_) => (Some(-1), String::new()),
        }
    }

    async fn check(&self) -> Value {
        let Some(size) = self.present() else {
            return json!({ "present": false });
        };
        let sum = self
            .runner
            .run(
                Cmd::new("/usr/bin/sha256sum")
                    .arg(IMAGE)
                    .timeout(Duration::from_secs(20)),
            )
            .await
            .ok()
            .filter(milkflint_sys::Output::success)
            .map_or_default(|o| o.stdout_text());
        let (code, test) = self
            .run(
                Cmd::new("/sbin/sysupgrade")
                    .args(["--test", IMAGE])
                    .timeout(Duration::from_secs(25)),
            )
            .await;
        json!({
            "present": true,
            "size": size,
            "sha256": sum.split(' ').next().unwrap_or_default(),
            "test_ok": code == Some(0),
            "test_output": trim(&test),
        })
    }

    fn start(&self, args: &StartArgs) -> Value {
        if self.present().is_none() {
            return json!({ "started": false });
        }
        self.start_later(sysupgrade(args));
        json!({ "started": true })
    }

    fn discard(&self) -> Value {
        // gone already is fine
        std::fs::remove_file(self.root.path(IMAGE)).unwrap_or(());
        json!({ "discarded": true })
    }
}

fn shared<R: Runner + 'static>(root: Root, runner: R, later: Duration) -> Arc<Maintenance<R>> {
    Arc::new(Maintenance {
        root,
        runner: Arc::new(runner),
        later,
        triggered: std::sync::atomic::AtomicBool::new(false),
    })
}

/// `milkflint.adminpassword`.
pub fn admin_password_objects(root: Root) -> Vec<Object> {
    let m = shared(root, SystemRunner, LATER);
    vec![Object::new("milkflint.adminpassword").method(
        "status",
        NO_ARGS,
        move |_: Call, (): ()| {
            let m = Arc::clone(&m);
            async move { Ok::<_, HandlerError>(m.admin_status()) }
        },
    )]
}

/// `milkflint.maintenance`.
pub fn backup_reset_objects<R: Runner + 'static>(
    root: Root,
    runner: R,
    later: Duration,
) -> Vec<Object> {
    let m = shared(root, runner, later);
    vec![Object::new("milkflint.maintenance").method(
        "factory_reset",
        NO_ARGS,
        move |_: Call, (): ()| {
            let m = Arc::clone(&m);
            async move { Ok::<_, HandlerError>(m.factory_reset()) }
        },
    )]
}

/// `milkflint.upgrade`.
pub fn upgrade_objects<R: Runner + 'static>(root: Root, runner: R, later: Duration) -> Vec<Object> {
    let m = shared(root, runner, later);
    let (c, s, d) = (Arc::clone(&m), Arc::clone(&m), m);
    vec![
        Object::new("milkflint.upgrade")
            .method_with_timeout(
                "check",
                NO_ARGS,
                Duration::from_secs(50),
                move |_: Call, (): ()| {
                    let up = Arc::clone(&c);
                    async move { Ok::<_, HandlerError>(up.check().await) }
                },
            )
            .method("start", START, move |_: Call, a: StartArgs| {
                let up = Arc::clone(&s);
                async move { Ok::<_, HandlerError>(up.start(&a)) }
            })
            .method("discard", NO_ARGS, move |_: Call, (): ()| {
                let up = Arc::clone(&d);
                async move { Ok::<_, HandlerError>(up.discard()) }
            }),
    ]
}

/// The features' objects, on the router.
pub fn admin_password() -> Vec<Object> {
    admin_password_objects(Root::system())
}

/// The features' objects, on the router.
pub fn backup_reset() -> Vec<Object> {
    backup_reset_objects(Root::system(), SystemRunner, LATER)
}

/// The features' objects, on the router.
pub fn upgrade() -> Vec<Object> {
    upgrade_objects(Root::system(), SystemRunner, LATER)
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
    use milkflint_sys::{FakeRunner, Output};

    #[test]
    fn root_passwords() {
        assert!(!password_set(
            "root::0:0:99999:7:::\ndaemon:*:0:0:99999:7:::\n"
        ));
        assert!(password_set("root:$1$x$y:20000:0:99999:7:::\n"));
        assert!(!password_set(""));
        assert!(!password_set("root"));
        assert!(
            !password_set("root:$1$x:1\nroot::2"),
            "the last root line counts"
        );
        assert!(password_set("rooty::\nroot:*:1"));
    }

    #[test]
    fn sysupgrade_options() {
        let cmd = |keep, force| sysupgrade(&StartArgs { keep, force }).display();
        assert_eq!(cmd(None, None), "/sbin/sysupgrade /tmp/firmware.bin");
        assert_eq!(
            cmd(Some(true), Some(false)),
            "/sbin/sysupgrade /tmp/firmware.bin"
        );
        assert_eq!(
            cmd(Some(false), Some(true)),
            "/sbin/sysupgrade -n -F /tmp/firmware.bin"
        );
    }

    fn with_image(bytes: &[u8]) -> (tempfile::TempDir, Root) {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path("/tmp")).unwrap();
        if !bytes.is_empty() {
            std::fs::write(root.path(IMAGE), bytes).unwrap();
        }
        (dir, root)
    }

    #[tokio::test]
    async fn check_start_discard() {
        let (_dir, root) = with_image(b"firmware");
        let runner = FakeRunner::new()
            .answer(
                "/usr/bin/sha256sum",
                Output::ok("abc123  /tmp/firmware.bin\n"),
            )
            .answer(
                "/sbin/sysupgrade --test",
                Output {
                    code: Some(1),
                    stdout: b"Image check failed.\n\n".to_vec(),
                    ..Output::default()
                },
            );
        let m = shared(root.clone(), runner.clone(), Duration::ZERO);
        assert_eq!(
            m.check().await,
            json!({"present": true, "size": 8, "sha256": "abc123", "test_ok": false, "test_output": "Image check failed."})
        );
        assert_eq!(
            m.start(&StartArgs {
                keep: Some(false),
                force: None
            }),
            json!({"started": true})
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
        let seen: Vec<String> = runner.seen().iter().map(Cmd::display).collect();
        assert_eq!(
            seen.last().map(String::as_str),
            Some("/sbin/sysupgrade -n /tmp/firmware.bin")
        );
        assert_eq!(m.discard(), json!({"discarded": true}));
        assert_eq!(m.check().await, json!({"present": false}));
        assert_eq!(m.start(&StartArgs::default()), json!({"started": false}));
        assert_eq!(m.discard(), json!({"discarded": true}), "twice is fine");
    }

    #[tokio::test]
    async fn factory_reset_waits_for_the_reply() {
        let (_dir, root) = with_image(b"");
        let runner = FakeRunner::new();
        let m = shared(root, runner.clone(), Duration::from_millis(200));
        assert_eq!(m.factory_reset(), json!({"scheduled": true}));
        assert!(runner.seen().is_empty(), "not yet");
        tokio::time::sleep(Duration::from_millis(400)).await;
        let seen: Vec<String> = runner.seen().iter().map(Cmd::display).collect();
        assert_eq!(seen, ["/sbin/firstboot -r -y"]);
    }
}
