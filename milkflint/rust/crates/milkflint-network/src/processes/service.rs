//! The handler: the pidfd taken, `/proc/<pid>/stat` checked, the signal sent.

use std::sync::Arc;

use milkflint_sys::Root;
use milkflint_sys::signal::ProcessHandle;
use milkflint_ubus::{ArgType, Call, HandlerError, Object, Policy};
use serde::Deserialize;
use serde_json::{Value, json};

use super::model::{self, refusal};

/// `{ pid: 0, signal: 'string', start: 'string' }`.
pub const SIGNAL: &Policy = &[
    ("pid", ArgType::Int32),
    ("signal", ArgType::String),
    ("start", ArgType::String),
];

/// `signal`'s arguments.
#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SignalArgs {
    /// The process.
    pub pid: Option<i64>,
    /// HUP, TERM or KILL.
    pub signal: Option<String>,
    /// Its start tick as the sheet saw it (text: past INT32 after 248 days).
    pub start: Option<String>,
}

fn refused(why: &str) -> Value {
    json!({ "ok": false, "error": why })
}

/// Sends the signal, or says why not.
pub fn send(root: &Root, args: &SignalArgs) -> Value {
    let checked = (|| {
        let pid = model::pid(args.pid)?;
        let signal = model::signal(args.signal.as_deref())?;
        let started = model::start(args.start.as_deref())?;
        // the process held first: whatever the checks find is about it
        let handle = ProcessHandle::open(pid).map_err(|_| refusal::ENDED)?;
        let proc_stat = root
            .read_lossy(format!("/proc/{pid}/stat"))
            .ok_or(refusal::ENDED)?;
        model::check_stat(&proc_stat, &started)?;
        handle.signal(signal).map_err(|_| refusal::FAILED)
    })();
    match checked {
        Ok(()) => json!({ "ok": true }),
        Err(why) => refused(why),
    }
}

/// The `milkflint.processes` object.
pub fn objects(root: Root) -> Vec<Object> {
    let root = Arc::new(root);
    vec![Object::new("milkflint.processes").method(
        "signal",
        SIGNAL,
        move |_: Call, args: SignalArgs| {
            let root = Arc::clone(&root);
            async move { Ok::<_, HandlerError>(send(&root, &args)) }
        },
    )]
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use milkflint_ubus::testing::Served;

    use super::*;
    use crate::tests::write;

    #[tokio::test]
    async fn a_signal_reaches_the_process_the_sheet_saw_and_no_other() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let mut sleep = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let pid = sleep.id();
        let served = Served::new(objects(root.clone())).await.unwrap();
        let ask = async |args: Value| {
            served
                .call("milkflint.processes", "signal", args)
                .await
                .unwrap()
        };
        let no = |why: &str| json!({ "ok": false, "error": why });

        assert_eq!(
            ask(json!({ "pid": 1, "signal": "TERM" })).await,
            no(refusal::PID)
        );
        assert_eq!(
            ask(json!({ "pid": pid, "signal": "STOP" })).await,
            no(refusal::SIGNAL)
        );
        // gone between the list and the click
        assert_eq!(
            ask(json!({ "pid": pid, "signal": "TERM" })).await,
            no(refusal::ENDED)
        );
        // its name can be any bytes
        let mut stat = format!("{pid} (").into_bytes();
        stat.extend(b"caf\xe9) S 1 1 1 0 -1 0 0 0 0 0 7 3 0 0 20 0 1 0 555 1000 100");
        write(&root, &format!("/proc/{pid}/stat"), stat);
        // its handle is a pidfd, which only Linux has
        let linux = cfg!(target_os = "linux");
        let reused = if linux {
            refusal::REUSED
        } else {
            refusal::ENDED
        };
        assert_eq!(
            ask(json!({ "pid": pid, "signal": "TERM", "start": "556" })).await,
            no(reused)
        );
        assert_eq!(sleep.try_wait().unwrap(), None, "still there");
        let said = ask(json!({ "pid": pid, "signal": "TERM", "start": "555" })).await;
        if linux {
            assert_eq!(said, json!({ "ok": true }));
        } else {
            assert_eq!(said, no(refusal::ENDED));
            sleep.kill().unwrap();
        }
        assert!(!sleep.wait().unwrap().success());
        // a zombie no more: it's gone, and its handle can't be had
        assert_eq!(
            ask(json!({ "pid": pid, "signal": "KILL", "start": "555" })).await,
            no(refusal::ENDED)
        );
    }
}
