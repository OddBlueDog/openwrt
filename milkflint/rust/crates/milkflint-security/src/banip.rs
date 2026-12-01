//! Feature "banip": banIP's ubus object (`milkflint.banip`), its log/counter
//! monitor (`banip-monitor`), and its router-state sync (`banip-sync`).
//!
//! Replaces `features/banip/{rpcd.uc, bin/banip.uc, bin/banip-monitor,
//! bin/banip-sync, bin/banip-install, bin/pkg-update.d/banip.uc}`.

pub mod model;
pub mod service;
pub mod wire;

pub use service::{objects, objects_with};
