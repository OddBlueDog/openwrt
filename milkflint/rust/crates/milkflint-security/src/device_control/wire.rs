//! ubus wire policies and argument structs for `milkflint.devicecontrol`.

use milkflint_ubus::{ArgType, Policy};
use serde::Deserialize;
use serde_json::Value;

pub const PAUSE_POLICY: &Policy = &[("macs", ArgType::Array), ("until", ArgType::Int32)];
pub const EXTRA_POLICY: &Policy = &[("macs", ArgType::Array), ("until", ArgType::Int32)];
pub const RESUME_POLICY: &Policy = &[("macs", ArgType::Array)];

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
