//! MilkFlint's always-on recorders: each a long-running tool of its own
//! (`/usr/libexec/milkflint/<name>`, a procd service of its feature), so a
//! recorder that fails stops alone and procd starts it again; and the
//! objects their pages read.

#![forbid(unsafe_code)]

pub mod airtime;
pub mod data_statistics;
pub mod devices_seen;
pub mod logs;
pub mod network_quality;
pub mod sensors;
pub mod ucode;

#[cfg(test)]
use tempfile as _;
