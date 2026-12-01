//! banIP's rules and readings, without I/O: what the plugin (`rpcd.uc`),
//! its library (`bin/banip.uc`), the monitor and `banip-sync` decided, each
//! from the text they read.

pub mod drops;
pub mod ere;
pub mod feeds;
pub mod lists;
pub mod mail;
pub mod monitor;
pub mod nft;
pub mod options;
pub mod schedule;
pub mod status;
pub mod uc;

use serde_json::Value;

/// `json(text || 'null')` in a `try`: `null` for no text or text that
/// isn't JSON json-c takes.
pub fn json_or_null(text: &str) -> Value {
    if text.is_empty() {
        return Value::Null;
    }
    milkflint_core::ucjson::parse(text).unwrap_or(Value::Null)
}

/// `read_json(path)`: a file's JSON, `None` when it's missing, isn't JSON,
/// or is `null`.
pub fn read_json(text: Option<&str>) -> Option<Value> {
    let v = milkflint_core::ucjson::parse(text.unwrap_or("null")).ok()?;
    (!v.is_null()).then_some(v)
}
