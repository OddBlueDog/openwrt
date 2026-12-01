//! The feature's call: `milkflint.devices seen`, no arguments.

use serde::Serialize;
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
