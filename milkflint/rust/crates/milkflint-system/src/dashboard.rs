//! Feature "dashboard" (Home): `milkflint.sensors` (the sensor recorder's
//! samples) and `milkflint.home` (Home's layout and live 2-second metrics
//! history kept in RAM). Replaces `features/dashboard/rpcd.uc`.

pub mod metrics;
pub mod model;
pub mod service;
pub mod wire;

use milkflint_sys::{Root, SystemClock};
use milkflint_ubus::Object;

/// The feature's objects.
pub fn objects() -> Vec<Object> {
    service::objects(Root::system(), SystemClock)
}
