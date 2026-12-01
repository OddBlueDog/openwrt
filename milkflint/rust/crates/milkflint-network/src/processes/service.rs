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
            .read(format!("/proc/{pid}/stat"))
            .ok()
            .flatten()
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
