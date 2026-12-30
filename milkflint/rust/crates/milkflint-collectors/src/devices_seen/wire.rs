//! The feature's calls: `milkflint.devices seen` and `links`, no arguments,
//! and `milkflint.devices forget {macs}`.

use std::collections::BTreeMap;

use milkflint_ubus::{ArgType, Policy};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `seen`'s reply: the record as the recorder keeps it.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Seen {
    /// Where the record starts (epoch s); `null` before it has seen anything.
    pub since: Value,
    /// `{ <mac>: [ first, last ] }`.
    pub devices: Value,
}

pub const FORGET_POLICY: &Policy = &[("macs", ArgType::Array)];

/// `forget`'s arguments: the devices, by MAC (`aa:bb:cc:dd:ee:ff`).
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ForgetArgs {
    #[serde(default)]
    pub macs: Option<Vec<Value>>,
}

/// `forget`'s reply.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Forgot {
    /// Neighbour entries deleted.
    pub neighbors: u32,
    /// Leases dnsmasq dropped.
    pub released: u32,
    /// The MACs left alone: they answer now.
    pub online: Vec<String>,
    /// The MACs whose lease dnsmasq still has (it lapses when it expires).
    pub kept: Vec<String>,
}

/// `links`' reply.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Links {
    /// The wired devices the router has heard lately, by MAC (lower case).
    pub devices: BTreeMap<String, Link>,
}

/// The cable a wired device is on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Link {
    /// The router's port (`lan2`).
    pub port: String,
    /// How fast the port's link runs, Mbit/s.
    pub speed: u32,
    /// Other devices are on the port too (a switch, an access point): the
    /// speed is of the link to that, not of this device's own.
    pub shared: bool,
    /// The bridge recently saw a frame from this MAC. Absent on older firmware.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub recent: bool,
}
