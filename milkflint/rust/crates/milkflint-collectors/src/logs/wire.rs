//! `milkflint.logs`' calls: their arguments (as the ucode plugin declared
//! them, for `ubus -v list` and rpcd's checks) and replies.

use milkflint_ubus::{ArgType, Policy};
use serde::{Deserialize, Serialize};

/// `read`: `{ kind: 'system', lines: 500, hide_banip: true }`.
pub const READ: &Policy = &[
    ("kind", ArgType::String),
    ("lines", ArgType::Int32),
    ("hide_banip", ArgType::Bool),
];

/// `read`'s arguments.
#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ReadArgs {
    /// `system` (none, or anything else), `kernel`, `wifi`, `radar`,
    /// `debug`, `dns`, `banip`, `crash`.
    pub kind: Option<String>,
    /// How many of the newest lines: 1 to 5000, else 500.
    pub lines: Option<i64>,
    /// Leave banIP's lines out of the system and kernel logs, before the
    /// newest are counted.
    pub hide_banip: Option<bool>,
}

/// `read`'s reply.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Lines {
    /// Oldest first.
    pub lines: Vec<String>,
    /// Fewer lines than asked for: only the newest that fit in one reply.
    pub truncated: bool,
}

/// `status`'s reply: the settings, where the logs are, how big, and
/// whether the keeper runs.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[allow(
    clippy::struct_excessive_bools,
    reason = "the reply's shape: a switch each"
)]
pub struct Status {
    /// The logs are kept on the router's storage.
    pub persist: bool,
    /// The Wi-Fi log is written.
    pub wifi: bool,
    /// What the Wi-Fi log adds to its device lines.
    pub channel: bool,
    /// MU/OFDMA counters.
    pub mu: bool,
    /// 802.11k requests.
    pub rrm: bool,
    /// Network Quality rounds.
    pub net: bool,
    /// The radar log.
    pub radar: bool,
    /// The debug log's counters.
    pub counters: bool,
    /// The debug log's snapshots.
    pub snapshot: bool,
    /// The DNS log.
    pub dns: bool,
    /// banIP is on or has run since the last restart: its lines may be in
    /// the system and kernel logs.
    pub banip: bool,
    /// The memory error checker is turned on.
    pub kfence: bool,
    /// KFENCE watches allocations now; `null` when the kernel has none.
    pub kfence_active: Option<bool>,
    /// The keeper runs.
    pub recording: bool,
    /// Where the logs are written.
    pub dir: &'static str,
    /// The saved system log's size (both halves); `null` when there's none,
    /// and what's read is the live one.
    pub system_bytes: Option<u64>,
    /// The Wi-Fi log's.
    pub wifi_bytes: Option<u64>,
    /// The radar log's.
    pub radar_bytes: Option<u64>,
    /// The debug log's.
    pub debug_bytes: Option<u64>,
    /// The DNS log's.
    pub dns_bytes: Option<u64>,
    /// The kernel's crash reports kept since the last restart (pstore).
    pub crash_reports: usize,
    /// The memory errors KFENCE reported in the kernel log.
    pub memory_reports: usize,
}
