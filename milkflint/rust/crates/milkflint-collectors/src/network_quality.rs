//! Feature "network-quality": the probe and the page's object.
//!
//! The probe (`netquality`, procd service `milkflint-network-quality`) and
//! `milkflint.netquality` (its samples and minute history for the page).
//! Replaces `features/network-quality/rpcd.uc` and `bin/netquality`.

pub mod dns;
pub use milkflint_sys::dns_path;
pub mod icmp;
pub mod model;
pub mod probe;
pub mod service;
pub mod wire;

use milkflint_sys::{Root, SystemClock, SystemRunner};
use milkflint_ubus::Object;

/// The feature's objects.
pub fn objects() -> Vec<Object> {
    service::objects(Root::system(), SystemClock)
}

/// The probe, until the process is stopped.
pub async fn run() {
    let mut p = probe::Probe::new(
        Root::system(),
        SystemRunner,
        SystemClock,
        probe::Paths::from_env(),
    );
    if std::env::var_os("NETQUALITY_PING").is_none() {
        p = p.with_native_icmp();
    }
    p.run().await;
}
