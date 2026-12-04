//! Feature "connections": `milkflint.connections`, the router's tracked
//! connections with who each belongs to.
//!
//! Replaces `features/connections/rpcd.uc` and its `bin/conntrack.uc` (the
//! reader: [`model`]; `addresses_of` and `cut`: [`milkflint_sys::conntrack`])
//! and `bin/zones.uc` ([`milkflint_sys::zones`]).
//!
//! `list { family?, addrs?, rows?, search? }` answers as before: the
//! summary always describes the whole table (up to 16,384 lines, then
//! `partial`); family, addrs and search only choose the rows, busiest
//! first, cut to `rows`. Ties come out in the plugin's order: the per-owner
//! list is sorted with ucode's own sort ([`milkflint_core::uc_sort`]), rows
//! of equal bytes later line first.
//!
//! The table is read a line at a time and left at the 16,384-line stop (the
//! plugin read all of it first), off the runtime's threads.

pub mod model;
pub mod service;

use milkflint_sys::Root;
use milkflint_ubus::Object;

/// The feature's objects.
pub fn objects() -> Vec<Object> {
    service::objects(Root::system())
}
