//! Feature "test-bench": a bench that devices on the LAN join to run one
//! test plan together, at the same moments, while the router records what
//! it does.
//!
//! - [`objects`]: `milkflint.bench` (the admin's: open, close and look
//!   after a bench, read the stored runs), `milkflint.bench.member` (a
//!   joined device's; start, handoff and kick only for the coordinator) and
//!   `milkflint.bench.join` (the join CGI's, in no ACL: only root reaches
//!   it), served by one process (`milkflintd serve test-bench`)
//! - [`cgi`]: `/cgi-bin/milkflint-test-bench`, which trades the bench's
//!   join token or code (or a member's key) for an rpcd session allowed
//!   only the member methods
//! - [`sessions`]: `bench-sessions SID...`, which ends members' sessions
//! - [`runner`]: `bench-runner`, the router's recorder during a run, with
//!   [`prober`] (`bench-prober`: pings), [`dns`] (`bench-dns`: lookups) and
//!   [`watchdog`] (`bench-watchdog`: ends a run that overruns)
//!
//! Replaces `features/test-bench/{rpcd.uc, cgi, bin/*}`.

#![forbid(unsafe_code)]

pub mod cgi;
pub mod dns;
pub mod dnswire;
pub mod links;
pub mod model;
pub mod os;
pub mod prober;
pub mod runner;
pub mod service;
pub mod sessions;
pub mod uv;
pub mod watchdog;
pub mod wire;

pub use service::objects;

#[cfg(test)]
use proptest as _;
#[cfg(test)]
use tempfile as _;
