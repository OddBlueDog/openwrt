//! `rtprio`: show or set a thread's scheduling policy (replaces
//! `package/milkflint/milkflint-rtprio/src/rtprio.c`; packet-steering.sh runs the
//! RSS rings' NAPI threads with it).
//!
//! ```text
//! rtprio PID                 print "PID policy priority"
//! rtprio PID fifo|rr PRIO    SCHED_FIFO/SCHED_RR at PRIO (1-99)
//! rtprio PID other           back to SCHED_OTHER (nice is left alone)
//! ```
//!
//! Exit 2 for bad usage, 1 when the kernel refuses, 0 otherwise.

use std::ffi::OsString;
use std::io::Write;

use milkflint_sys::sched::{self, Policy};

const USAGE: &str = "usage: rtprio PID [fifo|rr PRIO | other]\n";

/// C's `atoi`: leading blanks, a sign, digits; anything else ends it (0
/// when there are none). Out of range saturates.
pub fn atoi(s: &str) -> i32 {
    let s = s.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    let (negative, digits) = match s.as_bytes().first() {
        Some(b'-') => (true, s.get(1..).unwrap_or_default()),
        Some(b'+') => (false, s.get(1..).unwrap_or_default()),
        _ => (false, s),
    };
    let mut n: i64 = 0;
    for b in digits.bytes().take_while(u8::is_ascii_digit) {
        n = n
            .saturating_mul(10)
            .saturating_add(i64::from(b.saturating_sub(b'0')));
    }
    let n = if negative { n.saturating_neg() } else { n };
    i32::try_from(n).unwrap_or(if negative { i32::MIN } else { i32::MAX })
}

/// What to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// Print the policy.
    Show(i32),
    /// Set it, then print it.
    Set(i32, Policy, i32),
}

/// Reads the arguments (after the program name): `None` for usage the C
/// version refused.
pub fn parse(args: &[OsString]) -> Option<Request> {
    let args: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let pid = atoi(args.first()?);
    let Some(what) = args.get(1) else {
        return Some(Request::Show(pid));
    };
    match (what.as_str(), args.get(2), args.len()) {
        ("fifo", Some(prio), 3) => Some(Request::Set(pid, Policy::Fifo, atoi(prio))),
        ("rr", Some(prio), 3) => Some(Request::Set(pid, Policy::RoundRobin, atoi(prio))),
        ("other", _, _) => Some(Request::Set(pid, Policy::Other, 0)),
        _ => None,
    }
}

/// Runs `rtprio` with `args`, writing as the C version did.
pub fn main(args: &[OsString], out: &mut impl Write, err: &mut impl Write) -> u8 {
    let Some(request) = parse(args) else {
        err.write_all(USAGE.as_bytes()).unwrap_or(());
        return 2;
    };
    let pid = match request {
        Request::Show(pid) => pid,
        Request::Set(pid, policy, prio) => {
            if let Err(e) = sched::set(pid, policy, prio) {
                writeln!(err, "sched_setscheduler: {}", crate::os_message(&e)).unwrap_or(());
                return 1;
            }
            pid
        }
    };
    match sched::get(pid) {
        Ok((policy, prio)) => {
            let name = Policy::from_number(policy).map_or("?", Policy::name);
            writeln!(out, "{pid} {name} {prio}").unwrap_or(());
            0
        }
        Err(e) => {
            writeln!(err, "sched_getscheduler: {}", crate::os_message(&e)).unwrap_or(());
            1
        }
    }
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

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn atoi_like_c() {
        assert_eq!(atoi("42"), 42);
        assert_eq!(atoi("  -7x"), -7);
        assert_eq!(atoi("abc"), 0);
        assert_eq!(atoi("+3"), 3);
        assert_eq!(atoi("99999999999"), i32::MAX);
    }

    #[test]
    fn usage_as_the_c_version() {
        assert_eq!(parse(&args(&["12"])), Some(Request::Show(12)));
        assert_eq!(
            parse(&args(&["12", "fifo", "3"])),
            Some(Request::Set(12, Policy::Fifo, 3))
        );
        assert_eq!(
            parse(&args(&["12", "rr", "5"])),
            Some(Request::Set(12, Policy::RoundRobin, 5))
        );
        assert_eq!(
            parse(&args(&["12", "other"])),
            Some(Request::Set(12, Policy::Other, 0))
        );
        assert_eq!(
            parse(&args(&["12", "other", "extra"])),
            Some(Request::Set(12, Policy::Other, 0))
        );
        assert_eq!(parse(&args(&[])), None);
        assert_eq!(parse(&args(&["12", "fifo"])), None);
        assert_eq!(parse(&args(&["12", "fifo", "1", "2"])), None);
        assert_eq!(parse(&args(&["12", "idle"])), None);
    }

    #[test]
    fn bad_usage_exits_2() {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(main(&args(&[]), &mut out, &mut err), 2);
        assert_eq!(err, USAGE.as_bytes());
        assert_eq!(out, Vec::<u8>::new());
    }

    /// What it exits with and says, on each stream.
    fn rtprio(list: &[&str]) -> (u8, String, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = main(&args(list), &mut out, &mut err);
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (code, text(&out), text(&err))
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_process_of_its_own() {
        // no such process: the kernel's own words
        let gone = "sched_getscheduler: No such process\n";
        assert_eq!(rtprio(&["-5"]).0, 1);
        assert_eq!(rtprio(&["2147483647"]), (1, String::new(), gone.into()));
        let gone = "sched_setscheduler: No such process\n";
        assert_eq!(
            rtprio(&["2147483647", "other"]),
            (1, String::new(), gone.into())
        );
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pid = child.id().to_string();
        let plain = (0, format!("{pid} other 0\n"), String::new());
        assert_eq!(rtprio(&[&pid]), plain);
        assert_eq!(rtprio(&[&pid, "other"]), plain);
        child.kill().unwrap();
        let _ = child.wait().unwrap();
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn only_linux_has_these() {
        assert_eq!(rtprio(&["1"]).0, 1);
    }
}
