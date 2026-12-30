//! `milkflint.autorate`'s reply.

use serde::Serialize;

/// What a line is doing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum State {
    /// No CAKE to shape yet (the device is away, or sqm hasn't started).
    #[default]
    Waiting,
    /// Its CAKE can't be changed without losing a setting of it.
    Unsupported,
    /// Its speed follows the line.
    Measuring,
    /// No traffic: not probing, at the typical speed.
    Idle,
    /// Too few reflectors answer: the speed holds.
    NoReply,
}

/// A direction's speeds, kbit/s.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Direction {
    /// What it's shaped at now.
    pub shaped: u32,
    pub min: u32,
    pub typical: u32,
    pub max: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Line {
    /// The queue's device.
    pub device: String,
    pub state: State,
    /// Added delay over the reflectors' usual, while measuring.
    pub delay_ms: Option<u32>,
    pub download: Option<Direction>,
    pub upload: Option<Direction>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Status {
    pub lines: Vec<Line>,
}
