//! `milkflint.adguardhome`'s arguments, typed as the ucode plugin's
//! (`user: ''`, `password: ''`, `router_login: false`, `on: false`).

use milkflint_core::SecretString;
use milkflint_ubus::{ArgType, Policy};
use serde::Deserialize;

/// `setup`.
pub const SETUP_POLICY: &Policy = &[
    ("user", ArgType::String),
    ("password", ArgType::String),
    ("router_login", ArgType::Bool),
];
/// `fallback`, `enable`, `router_login`.
pub const ON_POLICY: &Policy = &[("on", ArgType::Bool)];
/// `credentials`.
pub const CREDENTIALS_POLICY: &Policy = &[("user", ArgType::String), ("password", ArgType::String)];

/// `setup`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SetupArgs {
    /// Its user name.
    #[serde(default)]
    pub user: Option<String>,
    /// ... and password.
    #[serde(default)]
    pub password: Option<SecretString>,
    /// MilkFlint's router login instead.
    #[serde(default)]
    pub router_login: Option<bool>,
}

/// A switch's argument.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OnArgs {
    /// On or off.
    #[serde(default)]
    pub on: Option<bool>,
}

/// `credentials`' arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CredentialsArgs {
    /// Its user name.
    #[serde(default)]
    pub user: Option<String>,
    /// ... and password.
    #[serde(default)]
    pub password: Option<SecretString>,
}
