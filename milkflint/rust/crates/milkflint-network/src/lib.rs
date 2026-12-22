//! MilkFlint's network features, each served by a process of its own.

#![forbid(unsafe_code)]

pub mod connections;
pub mod core_stats;
pub mod ddns;
pub mod diagnostics;
pub mod mode;
pub mod openvpn;
pub mod priorities;
pub mod processes;
pub mod speed_limits;
pub mod tailscale;
pub mod tuning;
pub mod upnp;
pub mod vpn;

#[cfg(test)]
use proptest as _;
#[cfg(test)]
use tempfile as _;
#[cfg(test)]
use tokio as _;
