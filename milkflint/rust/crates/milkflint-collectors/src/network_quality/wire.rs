//! The feature's calls: their arguments (as the ucode plugin declared them,
//! for `ubus -v list` and rpcd's checks) and replies.

use milkflint_ubus::{ArgType, Policy};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;

/// `milkflint.netquality status`: `{ since: 0 }`.
pub const STATUS: &Policy = &[("since", ArgType::Int32)];
/// `milkflint.netquality history`: `{ span: 86400, step: 120 }`.
pub const HISTORY: &Policy = &[("span", ArgType::Int32), ("step", ArgType::Int32)];

/// `status`'s arguments.
#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct StatusArgs {
    /// Epoch seconds: samples newer than this (0, or none: the whole hour).
    pub since: Option<i64>,
}

/// `status`'s reply.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Status {
    /// `milkflint.netquality.enabled` is `'1'`.
    pub enabled: bool,
    /// The router's time, epoch seconds.
    pub now: u64,
    /// The probe's interval, `null` before its first round.
    pub interval: Value,
    /// What it measures.
    pub targets: Value,
    /// Whether the gateway has answered since the probe started; `null`
    /// without a gateway.
    pub gateway_answers: Value,
    /// The samples newer than `since`.
    pub samples: Value,
}

/// `history`'s arguments.
#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HistoryArgs {
    /// Seconds back from now (1 h to 8 days; 24 h by default).
    pub span: Option<i64>,
    /// A bucket's seconds (60 at least; 120 by default).
    pub step: Option<i64>,
}

/// A number ucode's `int()` may have made NaN of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UcInt {
    /// A whole number.
    Int(i64),
    /// NaN (a setting that isn't a number).
    NaN,
}

impl Serialize for UcInt {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Int(n) => s.serialize_i64(*n),
            Self::NaN => s.serialize_f64(f64::NAN),
        }
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for UcInt {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        std::borrow::Cow::Borrowed("UcInt")
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        <Option<i64> as schemars::JsonSchema>::json_schema(generator)
    }
}

/// `history`'s reply.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct History {
    /// The router's time, epoch seconds.
    pub now: i64,
    /// Where bucket 0 starts.
    pub start: i64,
    /// A bucket's seconds.
    pub step: i64,
    /// How many days the probe keeps (0: no history).
    pub days: UcInt,
    /// `{ i, internet, dns, gateway?, routes?, dns_servers? }`, oldest first.
    pub buckets: Vec<Value>,
}
