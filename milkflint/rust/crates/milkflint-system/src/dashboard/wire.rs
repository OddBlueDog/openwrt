//! The feature's calls: their arguments (as the ucode plugin declared them,
//! for `ubus -v list` and rpcd's checks) and replies.

use milkflint_ubus::{ArgType, Policy};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `milkflint.sensors history`: `{ since: 0 }`.
pub const HISTORY: &Policy = &[("since", ArgType::Int32)];
/// `milkflint.home set`: `{ widgets: [] }`.
pub const SET: &Policy = &[("widgets", ArgType::Array)];
/// `milkflint.line set`: `{ down: 0, up: 0 }`.
pub const LINE_SET: &Policy = &[("down", ArgType::Int32), ("up", ArgType::Int32)];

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
    /// Saving failed (`"widgets"`, `"size"`, `"speed"`, or `"write"`).
    Error { error: &'static str },
}

/// The internet line's speed as the user typed it on Home: `milkflint.line
/// get`'s reply and what's kept. Home measures how full the line is against
/// it; nothing is limited by it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LineSpeed {
    /// Download, kbit/s; omitted when none was typed (Smart Queue's limit stands).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub down: Option<i64>,
    /// Upload, kbit/s; omitted when none was typed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub up: Option<i64>,
}

/// `milkflint.line set`'s arguments.
#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LineSetArgs {
    /// Download, kbit/s; none to forget it.
    pub down: Option<i64>,
    /// Upload, kbit/s; none to forget it.
    pub up: Option<i64>,
}

/// One 2-second metrics sample from the router's in-RAM ring buffer.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HomeHistorySample {
    /// Epoch seconds (router clock).
    pub t: u64,
    /// Overall CPU utilization in `[0, 1]`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu: Option<f64>,
    /// CPU utilization in `[0, 1]` by core number, null where no delta was available.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cores: Vec<Option<f64>>,
    /// Memory in-use share in `[0, 1]`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory: Option<f64>,
    /// WAN download rate, bit/s.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wan_down: Option<u64>,
    /// WAN upload rate, bit/s.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wan_up: Option<u64>,
    /// Total Wi-Fi download rate (to devices), bit/s.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wifi_down: Option<u64>,
    /// Total Wi-Fi upload rate (from devices), bit/s.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wifi_up: Option<u64>,
    /// Devices online (Wi-Fi + wired).
    pub devices: u32,
    /// Tracked connections (`nf_conntrack_count`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conntrack: Option<u32>,
    /// Combined down + up bit/s per radio in [`HomeHistoryReply::radios`] order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub radios: Vec<Option<u64>>,
}

/// `milkflint.home history`'s reply.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HomeHistoryReply {
    /// The router's time, epoch seconds.
    pub now: u64,
    /// Seconds between samples.
    pub interval: u64,
    /// Radio phy names (`["phy0", "phy1"]`) matching each sample's `radios` slots.
    pub radios: Vec<String>,
    /// Samples newer than `since`, oldest first.
    pub samples: Vec<HomeHistorySample>,
}
