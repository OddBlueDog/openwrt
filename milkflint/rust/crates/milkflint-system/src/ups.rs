//! Feature "ups": a UPS on the USB port (Home's widget and its panel).
//!
//! Its monitor, `ups-monitor`, reads the UPS (battery, time left, load,
//! voltages) through the kernel's hidraw, as USB's HID Power Device class
//! describes it, so no other package is needed; or, for a UPS that only
//! apcupsd or NUT can read, through either when it's installed. At a power cut it
//! writes what's only in RAM, and once the battery is low it has the USB
//! drives unmounted, until the mains are back. It never switches the router
//! off: a router that's off doesn't start again by itself when the mains
//! are back before the battery is empty.
//!
//! It serves `milkflint.ups` itself, and runs only on a router with a UPS:
//! the feature's init starts it when `ups-monitor present` finds one, at
//! boot and from the hidraw hotplug script. No UPS: no process, and no such
//! object. Once started it stays when the UPS is unplugged, to say so.
//!
//! ```text
//! ups-monitor present   exit 0 when there's a UPS to follow
//! ups-monitor           the monitor (procd's instance)
//! ```

pub mod actions;
pub mod daemons;
pub mod descriptor;
pub mod model;
pub mod service;
pub mod usb;
pub mod wire;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use milkflint_sys::hidraw::Hidraw;
use milkflint_sys::{Host, Root};
use milkflint_ubus::{Bus, Call, HandlerError, NO_ARGS, Object};

use daemons::Daemon;
use service::{Env, Monitor, Shown};
use wire::{Readings, Status};

fn lock(shared: &Mutex<Shown>) -> MutexGuard<'_, Shown> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `milkflint.ups`, answering with what the monitor saw last.
pub fn objects_with(shared: &Arc<Mutex<Shown>>) -> Vec<Object> {
    vec![
        Object::new("milkflint.ups")
            .method_on(shared, "status", NO_ARGS, move |s, _: Call, (): ()| {
                let status = lock(&s).status.clone();
                async move { Ok::<Status, HandlerError>(status) }
            })
            .method_on(shared, "readings", NO_ARGS, move |s, _: Call, (): ()| {
                let readings = lock(&s).readings.clone();
                async move { Ok::<Readings, HandlerError>(readings) }
            }),
    ]
}

/// The feature's objects, for the schema: on the router they're the
/// monitor's own.
pub fn objects() -> Vec<Object> {
    objects_with(&Arc::default())
}

/// The monitor, until `stop`.
pub async fn run(stop: impl Future<Output = ()> + Send) {
    let env = Env {
        host: Host::system(),
        open: Hidraw::open,
        daemons: Daemon::on_router(),
    };
    let monitor = Monitor::new(env);
    let bus = Bus::start(objects_with(&monitor.shared()));
    monitor.run(stop).await;
    bus.stop();
}

/// `ups-monitor present`: exit 0 when there's a UPS to follow, 1 when not.
pub fn present_main() -> u8 {
    u8::from(!service::present(&Root::system()))
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "tests"
)]
mod tests;
