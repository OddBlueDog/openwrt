//! `sensor-history` (procd service `milkflint-dashboard`, feature
//! "dashboard"): replaces `features/dashboard/bin/sensor-history`.
//!
//! Every 10 s it reads the router's temperatures through the `milkflint`
//! object (`stats`, so they're named as Home names them) and keeps the last
//! hour in `/tmp/milkflint/sensors.json` for `milkflint.sensors`. Once a
//! minute it reads the Wi-Fi radios' own sensors into
//! `/tmp/milkflint/wifi-temps.json` for `milkflint stats` (each reading is
//! a firmware query, so not more often, and not while the logs keeper says
//! the firmware is in trouble). It only reads.

pub mod model;
pub mod service;

use milkflint_sys::Host;
use milkflint_ubus::Bus;

/// The recorder, until the process is stopped.
pub async fn run(bus: &Bus) {
    service::run(&Host::system(), bus).await;
}
