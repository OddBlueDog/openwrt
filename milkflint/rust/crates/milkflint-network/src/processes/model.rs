//! The signal's checks, without input or output.

use milkflint_core::uc;
use milkflint_sys::signal::Signal;

use crate::core_stats::model::PF_KTHREAD;

/// Why a signal isn't sent: the text the sheet shows.
pub mod refusal {
    /// A pid out of range.
    pub const PID: &str = "PID must be a user-space process ID (2 or higher).";
    /// Another signal.
    pub const SIGNAL: &str = "Only HUP, TERM and KILL signals are supported.";
    /// A start tick that isn't one.
    pub const START: &str = "Invalid process start timestamp.";
    /// No such process.
    pub const ENDED: &str = "That process has already ended.";
    /// A kernel thread.
    pub const KERNEL: &str = "Kernel threads cannot be signalled.";
    /// The pid is someone else's now.
    pub const REUSED: &str = "That process has already ended and its PID was reused.";
    /// `kill` failed.
    pub const FAILED: &str = "Couldn\u{2019}t deliver the signal to that process.";
}

/// A pid the sheet may signal.
///
/// # Errors
/// [`refusal::PID`].
pub fn pid(pid: Option<i64>) -> Result<u32, &'static str> {
    pid.filter(|p| (2..=4_194_304).contains(p))
        .and_then(|p| u32::try_from(p).ok())
        .ok_or(refusal::PID)
}

/// The signal by its name.
///
/// # Errors
/// [`refusal::SIGNAL`].
pub fn signal(name: Option<&str>) -> Result<Signal, &'static str> {
    match name {
        Some("HUP") => Ok(Signal::Hup),
        Some("TERM") => Ok(Signal::Term),
        Some("KILL") => Ok(Signal::Kill),
        _ => Err(refusal::SIGNAL),
    }
}

/// The start tick to check, `""` for none (none, empty or `"0"` checks
/// nothing).
///
/// # Errors
/// [`refusal::START`].
pub fn start(raw: Option<&str>) -> Result<String, &'static str> {
    match raw {
        None | Some("") => Ok(String::new()),
        Some(s) if (1..=20).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()) => {
            Ok(s.to_owned())
        }
        Some(_) => Err(refusal::START),
    }
}

/// Checks `/proc/<pid>/stat` against what the sheet saw.
///
/// # Errors
/// [`refusal::ENDED`], [`refusal::KERNEL`] or [`refusal::REUSED`].
pub fn check_stat(proc_stat: &str, started: &str) -> Result<(), &'static str> {
    let open = proc_stat.find('(').ok_or(refusal::ENDED)?;
    let close = proc_stat
        .rfind(')')
        .filter(|c| *c >= open)
        .ok_or(refusal::ENDED)?;
    // f[0] is proc(5)'s field 3 (state), so field n is f[n - 3]
    let f: Vec<&str> = proc_stat
        .get(close.saturating_add(2)..)
        .unwrap_or_default()
        .split(' ')
        .collect();
    if f.len() < 20 {
        return Err(refusal::ENDED);
    }
    let flags = uc::to_number(f.get(6).copied().unwrap_or("0"))
        .as_i64()
        .unwrap_or(0);
    if flags & PF_KTHREAD != 0 {
        return Err(refusal::KERNEL);
    }
    if !started.is_empty() && started != "0" && f.get(19).copied().unwrap_or_default() != started {
        return Err(refusal::REUSED);
    }
    Ok(())
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use super::*;

    const STAT: &str =
        "1234 (sh) S 1 1234 1234 0 -1 4194560 10 0 0 0 7 3 0 0 20 0 1 0 555 1000 100";

    #[test]
    fn pids() {
        assert_eq!(pid(Some(2)), Ok(2));
        for bad in [
            None,
            Some(1),
            Some(0),
            Some(-1),
            Some(4_194_305),
            Some(5_000_000_000),
        ] {
            assert_eq!(pid(bad), Err(refusal::PID), "{bad:?}");
        }
    }

    #[test]
    fn signals_and_starts() {
        assert_eq!(signal(Some("TERM")), Ok(Signal::Term));
        assert_eq!(signal(Some("HUP")), Ok(Signal::Hup));
        assert_eq!(signal(Some("KILL")), Ok(Signal::Kill));
        assert_eq!(signal(None), Err(refusal::SIGNAL));
        assert_eq!(signal(Some("term")), Err(refusal::SIGNAL));
        assert_eq!(signal(Some("STOP")), Err(refusal::SIGNAL));
        assert_eq!(start(Some("555")).as_deref(), Ok("555"));
        assert_eq!(start(None).as_deref(), Ok(""));
        assert_eq!(start(Some("5a")), Err(refusal::START));
        assert_eq!(start(Some(&"1".repeat(21))), Err(refusal::START));
    }

    #[test]
    fn stat_checks() {
        assert_eq!(check_stat(STAT, "555"), Ok(()));
        assert_eq!(check_stat(STAT, ""), Ok(()));
        assert_eq!(check_stat(STAT, "0"), Ok(()));
        assert_eq!(check_stat(STAT, "556"), Err(refusal::REUSED));
        let kthread = "2 (kthreadd) S 0 0 0 0 -1 2129984 0 0 0 0 0 0 0 0 20 0 1 0 1 0 0";
        assert_eq!(check_stat(kthread, ""), Err(refusal::KERNEL));
        for cut in ["", "1234 (sh", "1234 )sh(", "1234 (sh) S 1 1234"] {
            assert_eq!(check_stat(cut, ""), Err(refusal::ENDED), "{cut}");
        }
    }
}
