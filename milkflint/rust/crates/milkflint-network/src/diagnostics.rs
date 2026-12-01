//! Feature "diagnostics": `milkflint.diagnostics`, the Diagnostics page's
//! ping, traceroute, DNS lookup, device scan and neighbour table. Replaces
//! `features/diagnostics/rpcd.uc`.
//!
//! Every argument is checked against the same allowlists before a program
//! runs, as before; the programs now run without a shell (the ucode quoted
//! them into `sh -c` with its output sent to `/tmp` files) and their output
//! is read straight from the pipes.

pub mod model;
pub mod service;

use milkflint_sys::{Root, SystemRunner};
use milkflint_ubus::Object;

/// The feature's objects.
pub fn objects() -> Vec<Object> {
    service::objects(Root::system(), SystemRunner)
}
