//! Features "admin-password" and "backup-reset": whether root has a
//! password, and the factory reset. Replace those features' `rpcd.uc`.
//!
//! The factory reset starts as the plugin started it, two seconds after the
//! reply (so it reaches the page first), on its own (`( … ) &`): it outlives
//! this process.

use std::sync::Arc;
use std::time::Duration;

use milkflint_sys::{Cmd, Root, Runner, SystemRunner};
use milkflint_ubus::{Call, HandlerError, NO_ARGS, Object};
use serde_json::{Value, json};

/// How long the reply has to get out before a reset starts.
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

/// The features' objects, on the router.
pub fn admin_password() -> Vec<Object> {
    admin_password_objects(Root::system())
}

/// The features' objects, on the router.
pub fn backup_reset() -> Vec<Object> {
    backup_reset_objects(Root::system(), SystemRunner, LATER)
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
    use milkflint_sys::FakeRunner;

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

    #[tokio::test]
    async fn factory_reset_waits_for_the_reply() {
        let dir = tempfile::tempdir().unwrap();
        let runner = FakeRunner::new();
        let m = shared(
            Root::at(dir.path()),
            runner.clone(),
            Duration::from_millis(200),
        );
        assert_eq!(m.factory_reset(), json!({"scheduled": true}));
        assert!(runner.seen().is_empty(), "not yet");
        tokio::time::sleep(Duration::from_millis(400)).await;
        let seen: Vec<String> = runner.seen().iter().map(Cmd::display).collect();
        assert_eq!(seen, ["/sbin/firstboot -r -y"]);
    }
}
