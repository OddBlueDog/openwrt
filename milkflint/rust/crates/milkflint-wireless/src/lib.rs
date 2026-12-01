//! MilkFlint's Wi-Fi features, each served by a process of its own.

#![forbid(unsafe_code)]

pub mod mesh;
pub mod pkgdb;
pub mod radar;
pub mod roaming;
pub mod scan;
pub mod wifi;

#[cfg(test)]
use proptest as _;
#[cfg(test)]
use tempfile as _;
