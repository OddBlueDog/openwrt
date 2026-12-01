//! Feature "processes": `milkflint.processes signal`, the Processes sheet's
//! HUP, TERM or KILL to a user-space process. Replaces
//! `features/processes/rpcd.uc` (the list itself is the core object's).
//!
//! Its checks, as the ucode made them: a pid from 2 to 2^22 (never 0, a
//! group, or procd), only HUP/TERM/KILL, never a kernel thread, and when the
//! process's start tick is given it must still match. The signal now goes
//! through a pidfd taken before the checks, so a pid recycled between the
//! check and the signal can't be hit (the ucode ran `kill` by pid after).

pub mod model;
pub mod service;

use milkflint_sys::Root;
use milkflint_ubus::Object;

/// The feature's objects.
pub fn objects() -> Vec<Object> {
    service::objects(Root::system())
}
