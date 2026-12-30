//! ubus wire policies and argument structs for `milkflint.devicecontrol`.

use milkflint_ubus::{ArgType, Policy};
use serde::Deserialize;
use serde_json::Value;

pub const PAUSE_POLICY: &Policy = &[("macs", ArgType::Array), ("until", ArgType::Int32)];
pub const EXTRA_POLICY: &Policy = &[("macs", ArgType::Array), ("until", ArgType::Int32)];
pub const RESUME_POLICY: &Policy = &[("macs", ArgType::Array)];

/// `block_apps` and `allow_apps`.
pub const APPS_POLICY: &Policy = &[
    ("target", ArgType::String),
    ("apps", ArgType::Array),
    ("until", ArgType::Int32),
];
pub const END_POLICY: &Policy = &[("target", ArgType::String), ("kind", ArgType::String)];
/// `bonus` and `session`.
pub const MINUTES_POLICY: &Policy = &[("target", ArgType::String), ("minutes", ArgType::Int32)];
pub const TARGET_POLICY: &Policy = &[("target", ArgType::String)];

#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AppsArgs {
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub apps: Option<Vec<String>>,
    #[serde(default)]
    pub until: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct EndArgs {
    #[serde(default)]
    pub target: Option<String>,
    /// `block` or `allow`.
    #[serde(default)]
    pub kind: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MinutesArgs {
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub minutes: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TargetArgs {
    #[serde(default)]
    pub target: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UntilArgs {
    #[serde(default)]
    pub macs: Option<Vec<Value>>,
    #[serde(default)]
    pub until: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ResumeArgs {
    #[serde(default)]
    pub macs: Option<Vec<Value>>,
}
