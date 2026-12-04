//! `milkflint.openvpn`'s calls: their arguments. Every reply is a table,
//! `{ error: "<code>" }` when the call failed.

use std::collections::BTreeMap;

use milkflint_core::SecretString;
use milkflint_ubus::{ArgType, Policy};
use serde::Deserialize;

/// `server_setup`: `{ server }`.
pub const SERVER: &Policy = &[("server", ArgType::String)];

/// `device_new` and `device_files`: `{ server, device }`.
pub const DEVICE: &Policy = &[("server", ArgType::String), ("device", ArgType::String)];

/// `client_import`: `{ tunnel, config, files? }`.
pub const IMPORT: &Policy = &[
    ("tunnel", ArgType::String),
    ("config", ArgType::String),
    ("files", ArgType::Table),
];

/// `server_setup`'s arguments.
#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ServerArgs {
    /// The server's section (`ovpn_in`).
    pub server: Option<String>,
}

/// `device_new`'s and `device_files`' arguments.
#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DeviceArgs {
    /// The server's section (`ovpn_in`).
    pub server: Option<String>,
    /// The device's section, its certificate's common name.
    pub device: Option<String>,
}

/// `client_import`'s arguments.
#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ImportArgs {
    /// The tunnel it's for (`ovpn_out`, `ovpn_out2` …).
    pub tunnel: Option<String>,
    /// The provider's `.ovpn` file (it can hold keys and passwords).
    pub config: Option<SecretString>,
    /// The files it names (`ca.crt`, `ta.key` …) by name, read by the page.
    pub files: Option<BTreeMap<String, SecretString>>,
}
