//! `milkflint.storage`'s arguments.

use milkflint_core::SecretString;
use milkflint_ubus::{ArgType, Policy};
use serde::Deserialize;

/// `folders`.
pub const FOLDERS_POLICY: &Policy = &[("path", ArgType::String)];
/// `password`.
pub const PASSWORD_POLICY: &Policy = &[("password", ArgType::String), ("account", ArgType::String)];
/// `eject`.
pub const EJECT_POLICY: &Policy = &[("device", ArgType::String)];

/// `folders`' arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FoldersArgs {
    /// A folder on a mounted USB drive (`/mnt/sda1/Films`).
    #[serde(default)]
    pub path: Option<String>,
}

/// `password`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PasswordArgs {
    /// The sharing account's new password: only ever on smbpasswd's stdin.
    #[serde(default)]
    pub password: Option<SecretString>,
    /// The account's name; the saved one (`milkflint.storage.account`) when left out.
    #[serde(default)]
    pub account: Option<String>,
}

/// `eject`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct EjectArgs {
    /// A USB drive (`sda`), or one of its partitions.
    #[serde(default)]
    pub device: Option<String>,
}
