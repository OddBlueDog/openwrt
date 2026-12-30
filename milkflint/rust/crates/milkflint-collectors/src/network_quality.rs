//! Feature "network-quality": the probe and the page's object.
//!
//! The probe (`netquality`, procd service `milkflint-network-quality`) and
//! `milkflint.netquality` (its samples and minute history for the page).
//! Replaces `features/network-quality/rpcd.uc` and `bin/netquality`.

pub mod dns;
pub use milkflint_sys::dns_path;
pub mod icmp;
mod lookup;
pub mod model;
pub mod probe;
pub mod service;
pub mod wire;

use milkflint_sys::Host;
use milkflint_ubus::Object;

/// The feature's objects.
pub fn objects() -> Vec<Object> {
    service::objects_with(Host::system())
}

/// The probe, until the process is stopped.
pub async fn run() {
    probe::Probe::new(Host::system())
        .with_native_icmp()
        .run()
        .await;
}

#[cfg(test)]
#[allow(
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests;
