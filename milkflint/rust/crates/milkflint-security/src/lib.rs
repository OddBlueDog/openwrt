//! MilkFlint's security features, each served by a process of its own.

#![forbid(unsafe_code)]

pub mod adguardhome;
pub mod banip;
pub mod device_control;
pub mod dns;
pub mod dnsfilter;
pub mod https;
pub mod redirect;

#[cfg(test)]
use tempfile as _;
