//! The objects' methods and their arguments, as the plugin declared them
//! (`ubus -v list` shows the same types).

use milkflint_ubus::{ArgType, Policy};

pub const CREATE: &Policy = &[("name", ArgType::String), ("replace", ArgType::Bool)];
pub const MEMBER: &Policy = &[("member", ArgType::String)];
pub const RUN_GET: &Policy = &[
    ("run", ArgType::String),
    ("part", ArgType::String),
    ("from", ArgType::Int32),
];
pub const RUN: &Policy = &[("run", ArgType::String)];
pub const POLL: &Policy = &[
    ("run", ArgType::String),
    ("signals", ArgType::Int32),
    ("visible", ArgType::Bool),
    ("clock_us", ArgType::Int32),
    ("phase", ArgType::Int32),
    ("note", ArgType::String),
    ("live", ArgType::Table),
];
pub const RENAME: &Policy = &[("member", ArgType::String), ("name", ArgType::String)];
pub const REPORT: &Policy = &[
    ("run", ArgType::String),
    ("seq", ArgType::Int32),
    ("records", ArgType::Array),
];
pub const SIGNAL: &Policy = &[
    ("to", ArgType::String),
    ("pair", ArgType::String),
    ("kind", ArgType::String),
    ("sdp", ArgType::String),
];
pub const START: &Policy = &[("schedule", ArgType::Table)];
pub const CHECK: &Policy = &[
    ("token", ArgType::String),
    ("code", ArgType::String),
    ("member", ArgType::String),
    ("key", ArgType::String),
    ("name", ArgType::String),
    ("platform", ArgType::String),
];
pub const COMMIT: &Policy = &[
    ("token", ArgType::String),
    ("code", ArgType::String),
    ("member", ArgType::String),
    ("key", ArgType::String),
    ("name", ArgType::String),
    ("platform", ArgType::String),
    ("sid", ArgType::String),
    ("ip", ArgType::String),
    ("ua", ArgType::String),
];
