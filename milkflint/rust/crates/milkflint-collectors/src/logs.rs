//! Feature "logs": `milkflint.logs` and the always-on `logs-keeper`.
//!
//! The object reads the system, kernel, Wi-Fi, radar, debug, DNS and crash
//! logs and says how they're kept; the keeper writes them. Replaces
//! `features/logs/rpcd.uc`, `bin/logs-keeper` and `bin/log-lines.uc`.

pub mod model;
pub mod service;
pub mod stations;
pub mod wire;

use std::sync::Arc;
use std::time::Duration;

use crate::logs::stations::SystemStations;
use milkflint_sys::{Root, SystemClock, SystemRunner};
use milkflint_ubus::{Bus, Object};

pub use service::keeper::{Args, Env, Keeper};

/// The feature's objects.
pub fn objects() -> Vec<Object> {
    service::objects(Root::system(), SystemRunner)
}

/// `logs-keeper <name=value>...`: runs until logread stops (exit 1, as the
/// ucode keeper: procd starts it again) or the process is stopped.
pub async fn keeper(bus: Bus, args: &[String]) -> u8 {
    let env = Env {
        root: Root::system(),
        clock: SystemClock,
        runner: SystemRunner,
        bus,
        stations: Arc::new(SystemStations::default()),
        measure: Duration::from_secs(1),
    };
    service::keeper::run(env, args).await
}
