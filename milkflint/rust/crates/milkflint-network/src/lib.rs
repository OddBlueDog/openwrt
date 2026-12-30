//! MilkFlint's network features, each served by a process of its own.

#![forbid(unsafe_code)]

pub mod autorate;
pub mod connections;
pub mod core_stats;
pub mod ddns;
pub mod diagnostics;
pub mod mdns;
pub mod mode;
pub mod openvpn;
pub mod priorities;
pub mod processes;
pub mod speed_limits;
pub mod tailscale;
pub mod tuning;
pub mod upnp;
pub mod vpn;

use milkflint_sys::block_on;
use milkflint_ubus::Bus;

/// Runs a tool's work that asks others over ubus, with a connection of its
/// own that serves nothing; `None` when it can't be run at all.
fn with_bus<T>(work: impl AsyncFnOnce(&Bus) -> T) -> Option<T> {
    block_on(async {
        let bus = Bus::start(Vec::new());
        let done = work(&bus).await;
        bus.stop();
        done
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests;

#[cfg(test)]
use proptest as _;
#[cfg(test)]
use tempfile as _;
