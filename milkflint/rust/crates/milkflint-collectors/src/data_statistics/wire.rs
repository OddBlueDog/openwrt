//! The feature's calls: their arguments (as the ucode plugin declared them,
//! for `ubus -v list` and rpcd's checks) and replies.

use milkflint_ubus::{ArgType, Policy};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `milkflint.traffic history`: `{ mac: '' }`.
pub const HISTORY: &Policy = &[("mac", ArgType::String)];
/// `milkflint.traffic usage`: `{ period: '', group: 'mac' }`.
pub const USAGE: &Policy = &[("period", ArgType::String), ("group", ArgType::String)];

/// `periods`' reply.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Periods {
    /// nlbw is there.
    pub installed: bool,
    /// Data usage is on (`milkflint.datastats.enabled` isn't `'0'`).
    pub enabled: bool,
    /// The accounting periods with data, newest first (`YYYY-MM-DD`).
    pub periods: Vec<String>,
}

/// `history`'s arguments.
#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HistoryArgs {
    /// One device's samples; `''` or none: the sum of all.
    pub mac: Option<String>,
}

/// `history`'s reply.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct History {
    /// The 24-hour history is on.
    pub on: bool,
    /// Its oldest sample read, `null` for none.
    pub since: Value,
    /// Each device's bytes over the last 1, 4, 8 and 24 hours.
    pub windows: Value,
    /// `[[t, down, up], ...]`, oldest first.
    pub series: Vec<Value>,
}

/// `usage`'s arguments.
#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UsageArgs {
    /// `YYYY-MM-DD`; anything else: the current period.
    pub period: Option<String>,
    /// `layer7`; anything else: by device (`mac,ip`).
    pub group: Option<String>,
}
