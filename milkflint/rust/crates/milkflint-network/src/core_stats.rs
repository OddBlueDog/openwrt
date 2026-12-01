//! The core `milkflint` object, feature name "core".
//!
//! Read-only figures LuCI's API doesn't expose: CPU, temperatures, the
//! neighbour table, the CAKE queues, where the network work runs, the
//! process list. Replaces `files/rpcd.uc`.

pub mod model;
pub mod service;

use milkflint_sys::{Root, SystemClock, SystemRunner};
use milkflint_ubus::Object;

/// The feature's objects.
pub fn objects() -> Vec<Object> {
    service::objects(service::Sys {
        root: Root::system(),
        runner: SystemRunner,
        clock: SystemClock,
    })
}
