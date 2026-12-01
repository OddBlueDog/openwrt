//! `milkflint.vpn`'s calls: their arguments (as the ucode plugin declared
//! them) and replies.

use milkflint_core::SecretString;
use milkflint_ubus::{ArgType, Policy};
use serde::Deserialize;

/// `pubkey`: `{ private_key: '' }`.
pub const PUBKEY: &Policy = &[("private_key", ArgType::String)];

/// `pubkey`'s arguments.
#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PubkeyArgs {
    /// A private key (base64).
    pub private_key: Option<SecretString>,
}
