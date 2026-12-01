//! The feature's calls: their arguments (as the ucode plugin declared them,
//! for `ubus -v list` and rpcd's checks) and replies.

use milkflint_ubus::{ArgType, Policy};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `milkflint.sensors history`: `{ since: 0 }`.
pub const HISTORY: &Policy = &[("since", ArgType::Int32)];
/// `milkflint.home set`: `{ widgets: [] }`.
pub const SET: &Policy = &[("widgets", ArgType::Array)];

/// `history`'s arguments.
#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HistoryArgs {
    /// Epoch seconds: samples newer than this (0, or none: the whole hour).
    pub since: Option<i64>,
}

/// `history`'s reply.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct History {
    /// The router's time, epoch seconds.
    pub now: u64,
    /// The recorder's interval, `null` before its first sample.
    pub interval: Value,
    /// `{ t, c: { name: °C } }`, oldest first.
    pub samples: Value,
}

/// `set`'s arguments.
#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SetArgs {
    /// The layout; none removes it (Home follows the theme's again).
    pub widgets: Option<Value>,
}

/// A widget's grid dimensions on Home.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WidgetSize {
    pub w: i64,
    pub h: i64,
}

/// One widget entry in Home's layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WidgetEntry {
    pub id: String,
    pub size: WidgetSize,
}

/// `milkflint.home get`'s reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HomeReply {
    /// Saved widget layout; omitted when Home follows the theme's layout.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub widgets: Option<Vec<WidgetEntry>>,
}

/// `milkflint.home set`'s reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum SaveReply {
    /// Layout saved (or cleared).
    Saved { saved: bool },
    /// Saving failed (`"widgets"`, `"size"`, or `"write"`).
    Error { error: &'static str },
}
