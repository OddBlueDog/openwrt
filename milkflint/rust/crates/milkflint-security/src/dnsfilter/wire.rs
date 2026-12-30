//! `milkflint.dnsfilter`'s arguments. Every one is checked again on the
//! router's side ([`super::model`]): these only say their types.

use milkflint_ubus::{ArgType, Policy};
use serde::Deserialize;

/// `enable`.
pub const ON_POLICY: &Policy = &[("on", ArgType::Bool), ("rules_only", ArgType::Bool)];
/// `pause`.
pub const PAUSE_POLICY: &Policy = &[("seconds", ArgType::Int32)];
/// `check`.
pub const CHECK_POLICY: &Policy = &[
    ("name", ArgType::String),
    ("type", ArgType::String),
    ("who", ArgType::String),
];
/// `top`.
pub const TOP_POLICY: &Policy = &[("list", ArgType::String)];
/// `recent`.
pub const RECENT_POLICY: &Policy = &[("newest", ArgType::Int32)];
/// `rules_set`.
pub const RULES_POLICY: &Policy = &[("text", ArgType::String)];
/// `allow`.
pub const ALLOW_POLICY: &Policy = &[("name", ArgType::String)];
/// `import`.
pub const IMPORT_POLICY: &Policy = &[
    ("id", ArgType::String),
    ("url", ArgType::String),
    ("text", ArgType::String),
    ("role", ArgType::String),
    ("plain", ArgType::String),
    ("tlds", ArgType::Bool),
    ("save", ArgType::Bool),
];
/// `remove`.
pub const REMOVE_POLICY: &Policy = &[("id", ArgType::String)];

/// A switch.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OnArgs {
    /// On or off.
    #[serde(default)]
    pub on: Option<bool>,
    /// On for the household's own rules and apps: the lists a first boot
    /// turns on are turned off, if they are the only ones on.
    #[serde(default)]
    pub rules_only: Option<bool>,
}

/// How long to pass everything on, in seconds; 0 ends a pause.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PauseArgs {
    #[serde(default)]
    pub seconds: Option<i64>,
}

/// A name to check, its DNS record type (name or number), and for whom.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CheckArgs {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    /// Whom for: a Device control person's or a network's section, or a
    /// device's MAC; everyone else when absent.
    #[serde(default)]
    pub who: Option<String>,
}

/// Which top list: `blocked`, `allowed` or `devices`.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TopArgs {
    #[serde(default)]
    pub list: Option<String>,
}

/// How many of the newest lookups.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RecentArgs {
    #[serde(default)]
    pub newest: Option<i64>,
}

/// The user's own rules, whole.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RulesArgs {
    #[serde(default)]
    pub text: Option<String>,
}

/// A name to let through.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AllowArgs {
    #[serde(default)]
    pub name: Option<String>,
}

/// A list of the user's own, tried, or (`save`) kept as `id`.
///
/// By its address (`url`) or its text, as a blocklist or an allowlist
/// (`role`), how its plain names are read (`plain`: `host` or
/// `subtree`), whether it may name whole top-level names.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ImportArgs {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub plain: Option<String>,
    #[serde(default)]
    pub tlds: Option<bool>,
    #[serde(default)]
    pub save: Option<bool>,
}

/// A list of the user's own to remove.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RemoveArgs {
    #[serde(default)]
    pub id: Option<String>,
}
