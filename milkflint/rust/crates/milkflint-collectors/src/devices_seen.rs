//! Feature "devices-seen": when each device was first and last seen.
//!
//! The recorder (`devices-seen`, run by dnsmasq's events through
//! `/etc/hotplug.d/{dhcp,neigh}`) keeps `/etc/milkflint/devices-seen.json`,
//! `{ since, devices: { <mac>: [ first, last ] } }`, for the first-seen date
//! on the Devices page; `milkflint.devices seen` answers it. Replaces
//! `features/devices-seen/rpcd.uc` and `bin/devices-seen`. And
//! `milkflint.devices forget` (forget.rs): All devices' "Remove", and
//! `links` (links.rs): the port and link speed of each wired device.

pub mod forget;
pub mod links;
pub mod model;
pub mod recorder;
pub mod service;
pub mod wire;

use milkflint_sys::Root;
use milkflint_ubus::Object;

pub use recorder::main;

/// The feature's objects.
pub fn objects() -> Vec<Object> {
    service::objects(Root::system())
}
