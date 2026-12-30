//! MilkFlint's security features, each served by a process of its own.

#![forbid(unsafe_code)]

pub mod addresses;
pub mod adguardhome;
pub mod apps;
pub mod banip;
pub mod crontab;
pub mod device_control;
pub mod dns;
pub mod dnsfilter;
pub mod firewall_cut;
pub mod https;
pub mod pkg_hook;
pub mod redirect;

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests;
