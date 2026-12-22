//! System helpers. Each command-line tool keeps the exact interface of the
//! C or ucode program it replaces (arguments, output, exit codes), so the
//! scripts calling it under `/usr/libexec/milkflint/` don't change.

#![forbid(unsafe_code)]

pub mod bcrypt;
pub mod dashboard;
pub mod maintenance;
pub mod pkg_update;
pub mod rtprio;
pub mod storage;
pub mod themes;
pub mod upgrade;

#[cfg(test)]
use tempfile as _;

/// `perror()`'s text for an OS error: Rust's message without its
/// "(os error N)" suffix.
pub(crate) fn os_message(e: &std::io::Error) -> String {
    let text = e.to_string();
    match text.rfind(" (os error ") {
        Some(at) => text.get(..at).unwrap_or(&text).to_owned(),
        None => text,
    }
}
