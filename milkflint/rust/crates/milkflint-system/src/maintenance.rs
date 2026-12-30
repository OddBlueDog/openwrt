//! Features "admin-password" and "backup-reset": whether root has a
//! password, and the factory reset. Replace those features' `rpcd.uc`.
//!
//! The factory reset starts as the plugin started it, two seconds after the
//! reply (so it reaches the page first), on its own (`( … ) &`): it outlives
//! this process.

use std::future::ready;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use milkflint_sys::{Cmd, Host, Root, Runner};
use milkflint_ubus::{Call, HandlerError, NO_ARGS, Object};
use serde_json::{Value, json};
use zeroize::Zeroizing;

/// How long the reply has to get out before a reset starts.
const LATER: Duration = Duration::from_secs(2);

/// Whether root's line in `/etc/shadow` has a password (the last root line
/// counts; a fresh install has `root::…`).
fn password_set(shadow: &str) -> bool {
    let mut hash: Option<&str> = None;
    for line in shadow.split('\n') {
        let mut f = line.split(':');
        if f.next() == Some("root") {
            hash = Some(f.next().unwrap_or(""));
        }
    }
    hash.is_some_and(|h| !h.is_empty())
}

fn admin_status(root: &Root) -> Value {
    let shadow = Zeroizing::new(root.read_lossy("/etc/shadow").unwrap_or_default());
    json!({ "set": password_set(&shadow) })
}

/// The factory reset, asked for once however often it's clicked.
#[derive(Debug)]
struct Reset<R> {
    host: Host<R>,
    asked: AtomicBool,
}

impl<R: Runner + 'static> Reset<R> {
    fn new(host: Host<R>) -> Arc<Self> {
        Arc::new(Self {
            host,
            asked: AtomicBool::new(false),
        })
    }

    /// Starts it after [`LATER`], on its own.
    fn factory_reset(self: &Arc<Self>) -> Value {
        if !self.asked.swap(true, Ordering::AcqRel) {
            let me = Arc::clone(self);
            drop(tokio::spawn(async move {
                tokio::time::sleep(LATER).await;
                let cmd = Cmd::new("/sbin/firstboot").args(["-r", "-y"]);
                if let Err(e) = me.host.runner.start(cmd) {
                    tracing::error!("couldn't start the factory reset: {e}");
                    // nothing has happened: it can be asked for again
                    me.asked.store(false, Ordering::Release);
                }
            }));
        }
        json!({ "scheduled": true })
    }
}

/// `milkflint.adminpassword`.
fn admin_password_objects(root: Root) -> Vec<Object> {
    vec![Object::new("milkflint.adminpassword").method_on(
        &Arc::new(root),
        "status",
        NO_ARGS,
        |root, _: Call, (): ()| ready(Ok::<_, HandlerError>(admin_status(&root))),
    )]
}

/// `milkflint.maintenance`.
fn backup_reset_objects<R: Runner + 'static>(host: Host<R>) -> Vec<Object> {
    vec![Object::new("milkflint.maintenance").method_on(
        &Reset::new(host),
        "factory_reset",
        NO_ARGS,
        |reset, _: Call, (): ()| ready(Ok::<_, HandlerError>(reset.factory_reset())),
    )]
}

/// The features' objects, on the router.
pub fn admin_password() -> Vec<Object> {
    admin_password_objects(Root::system())
}

/// The features' objects, on the router.
pub fn backup_reset() -> Vec<Object> {
    backup_reset_objects(Host::system())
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
    use milkflint_sys::{FakeRunner, SystemClock};
    use milkflint_ubus::testing::Served;

    /// A reset reads and writes no file itself.
    fn host(runner: &FakeRunner) -> Host<FakeRunner> {
        Host::new(Root::at("/nowhere"), runner.clone(), SystemClock)
    }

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
    async fn the_page_is_told_whether_there_is_a_password() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        root.mkdir_all("/etc");
        let served = Served::new(admin_password_objects(root.clone()))
            .await
            .unwrap();
        let mut answers = Vec::new();
        for shadow in ["", "root::0:0:99999:7:::\n", "root:$1$x$y:20000:::::\n"] {
            if !shadow.is_empty() {
                root.write_atomic("/etc/shadow", shadow.as_bytes(), 0o600)
                    .unwrap();
            }
            let reply = served.call("milkflint.adminpassword", "status", json!({}));
            answers.push(reply.await.unwrap());
        }
        assert_eq!(
            answers,
            [
                json!({"set": false}),
                json!({"set": false}),
                json!({"set": true})
            ]
        );
    }

    #[tokio::test]
    async fn the_page_gets_its_answer_before_the_reset() {
        let runner = FakeRunner::new();
        let served = Served::new(backup_reset_objects(host(&runner)))
            .await
            .unwrap();
        let reply = served.call("milkflint.maintenance", "factory_reset", json!({}));
        assert_eq!(reply.await.unwrap(), json!({"scheduled": true}));
        assert!(runner.seen().is_empty(), "not yet");
    }

    #[tokio::test(start_paused = true)]
    async fn clicking_again_is_still_one_reset() {
        let runner = FakeRunner::new();
        let reset = Reset::new(host(&runner));
        assert_eq!(reset.factory_reset(), reset.factory_reset());
        assert!(runner.seen().is_empty(), "the reply goes out first");
        tokio::time::sleep(LATER * 2).await;
        assert_eq!(reset.factory_reset(), json!({"scheduled": true}));
        tokio::time::sleep(LATER * 2).await;
        let seen: Vec<String> = runner.seen().iter().map(Cmd::display).collect();
        assert_eq!(seen, ["/sbin/firstboot -r -y"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_reset_that_couldnt_start_can_be_asked_for_again() {
        let runner = FakeRunner::new().fail_start(std::io::ErrorKind::OutOfMemory);
        let reset = Reset::new(host(&runner));
        for asked in 1..=2 {
            assert_eq!(reset.factory_reset(), json!({"scheduled": true}));
            tokio::time::sleep(LATER * 2).await;
            assert_eq!(runner.seen().len(), asked, "tried each time");
        }
    }

    #[test]
    fn the_routers_objects() {
        let objects: Vec<Object> = [admin_password(), backup_reset()]
            .into_iter()
            .flatten()
            .collect();
        let methods: Vec<(&str, Vec<&str>)> = objects
            .iter()
            .map(|o| (o.name(), o.method_names().collect()))
            .collect();
        assert_eq!(
            methods,
            [
                ("milkflint.adminpassword", vec!["status"]),
                ("milkflint.maintenance", vec!["factory_reset"])
            ]
        );
    }
}
