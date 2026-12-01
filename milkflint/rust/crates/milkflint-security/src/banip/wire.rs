//! `milkflint.banip`'s methods' arguments, as the plugin declared them
//! (`ubus -v list` shows them: its samples' types).

use milkflint_core::SecretString;
use milkflint_ubus::{ArgType, NO_ARGS, Policy};
use serde::Deserialize;
use serde_json::Value;

/// `status`, `config`, `mail_get`, `mail_test`: none.
pub const NONE: &Policy = NO_ARGS;
/// `set { options: {}, milkflint: {} }`.
pub const SET: &Policy = &[("options", ArgType::Table), ("milkflint", ArgType::Table)];
/// `enable { on: false }`.
pub const ENABLE: &Policy = &[("on", ArgType::Bool)];
/// `action { name: '' }`.
pub const ACTION: &Policy = &[("name", ArgType::String)];
/// `list_get { list: '' }`.
pub const LIST_GET: &Policy = &[("list", ArgType::String)];
/// `list_set { list: '', text: '' }`.
pub const LIST_SET: &Policy = &[("list", ArgType::String), ("text", ArgType::String)];
/// `entry { list: '', op: '', value: '', comment: '' }`.
pub const ENTRY: &Policy = &[
    ("list", ArgType::String),
    ("op", ArgType::String),
    ("value", ArgType::String),
    ("comment", ArgType::String),
];
/// `unblock { address: '' }`, `lookup`, `flush`.
pub const ADDRESS: &Policy = &[("address", ArgType::String)];
/// `allow { address: '', comment: '' }`.
pub const ALLOW: &Policy = &[("address", ArgType::String), ("comment", ArgType::String)];
/// `search { query: '' }`.
pub const SEARCH: &Policy = &[("query", ArgType::String)];
/// `survey { set: '', offset: 0, limit: 100, filter: '', hits: false, fresh: false }`.
pub const SURVEY: &Policy = &[
    ("set", ArgType::String),
    ("offset", ArgType::Int32),
    ("limit", ArgType::Int32),
    ("filter", ArgType::String),
    ("hits", ArgType::Bool),
    ("fresh", ArgType::Bool),
];
/// `report { refresh: false }`.
pub const REPORT: &Policy = &[("refresh", ArgType::Bool)];
/// `drops { offset: 0, limit: 50, filter: {} }`.
pub const DROPS: &Policy = &[
    ("offset", ArgType::Int32),
    ("limit", ArgType::Int32),
    ("filter", ArgType::Table),
];
/// `log { lines: 200 }`.
pub const LOG: &Policy = &[("lines", ArgType::Int32)];
/// `feed { op: '', name: '', feed: {}, text: '' }`.
pub const FEED: &Policy = &[
    ("op", ArgType::String),
    ("name", ArgType::String),
    ("feed", ArgType::Table),
    ("text", ArgType::String),
];
/// `feed_test { url: '', rule: '', flag: '' }`.
pub const FEED_TEST: &Policy = &[
    ("url", ArgType::String),
    ("rule", ArgType::String),
    ("flag", ArgType::String),
];
/// `install { package: '' }`.
pub const INSTALL: &Policy = &[("package", ArgType::String)];
/// `mail_set { host: '', port: 587, tls: '', user: '', password: '', from: '' }`.
pub const MAIL_SET: &Policy = &[
    ("host", ArgType::String),
    ("port", ArgType::Int32),
    ("tls", ArgType::String),
    ("user", ArgType::String),
    ("password", ArgType::String),
    ("from", ArgType::String),
];

/// `set`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SetArgs {
    /// banIP options: value, or `null` to unset.
    pub options: Option<serde_json::Map<String, Value>>,
    /// MilkFlint's own banIP settings.
    pub milkflint: Option<serde_json::Map<String, Value>>,
}

/// `enable`'s.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct EnableArgs {
    /// On or off.
    pub on: Option<bool>,
}

/// `action`'s.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ActionArgs {
    /// `reload`, `restart` or `report`.
    pub name: Option<String>,
}

/// `list_get`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ListGetArgs {
    /// `allowlist` or `blocklist`.
    pub list: Option<String>,
}

/// `list_set`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ListArgs {
    /// `allowlist` or `blocklist`.
    pub list: Option<String>,
    /// The whole list (`list_set`).
    pub text: Option<String>,
}

/// `entry`'s.
#[derive(Debug, Default, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct EntryArgs {
    /// `allowlist` or `blocklist`.
    pub list: Option<String>,
    /// `add` or `remove`.
    pub op: Option<String>,
    /// The entry.
    pub value: Option<String>,
    /// Its comment.
    pub comment: Option<String>,
}

/// `unblock`'s, `lookup`'s, `flush`'s.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AddressArgs {
    /// An address or network.
    pub address: Option<String>,
}

/// `allow`'s.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AllowArgs {
    /// An address or network.
    pub address: Option<String>,
    /// `allow`'s comment.
    pub comment: Option<String>,
}

/// `search`'s.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SearchArgs {
    /// An address, a network, a domain or a MAC.
    pub query: Option<String>,
}

/// `survey`'s.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SurveyArgs {
    /// A set of banIP's.
    pub set: Option<String>,
    /// Rows to skip.
    pub offset: Option<i64>,
    /// Rows to give.
    pub limit: Option<i64>,
    /// A substring of the elements.
    pub filter: Option<String>,
    /// Only elements with hits.
    pub hits: Option<bool>,
    /// List the set again now.
    pub fresh: Option<bool>,
}

/// `report`'s.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ReportArgs {
    /// Have banIP make a new one.
    pub refresh: Option<bool>,
}

/// `drops`'s.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DropsArgs {
    /// Rows to skip.
    pub offset: Option<i64>,
    /// Rows to give.
    pub limit: Option<i64>,
    /// `{ dir, set, address, port, proto }`.
    pub filter: Option<serde_json::Map<String, Value>>,
}

/// `log`'s.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LogArgs {
    /// How many lines.
    pub lines: Option<i64>,
}

/// `feed`'s.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FeedArgs {
    /// `set`, `remove`, `import`, `adopt`, `reset`.
    pub op: Option<String>,
    /// A feed's name.
    pub name: Option<String>,
    /// A feed (`set`).
    pub feed: Option<Value>,
    /// Feeds as JSON (`import`).
    pub text: Option<String>,
}

/// `feed_test`'s.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FeedTestArgs {
    /// The list's address.
    pub url: Option<String>,
    /// Its rule.
    pub rule: Option<String>,
    /// Its flags.
    pub flag: Option<String>,
}

/// `install`'s.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InstallArgs {
    /// `msmtp` or `conntrack`.
    pub package: Option<String>,
}

/// `mail_set`'s.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MailArgs {
    /// The server.
    pub host: Option<String>,
    /// Its port.
    pub port: Option<i64>,
    /// `starttls`, `tls`, `off`.
    pub tls: Option<String>,
    /// The login.
    pub user: Option<String>,
    /// Its password.
    pub password: Option<SecretString>,
    /// The sender.
    pub from: Option<String>,
}
