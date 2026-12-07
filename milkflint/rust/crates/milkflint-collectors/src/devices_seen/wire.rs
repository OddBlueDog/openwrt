//! The feature's calls: `milkflint.devices seen`, no arguments, and
//! `milkflint.devices forget {macs}`.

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
