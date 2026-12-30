//! A thread's scheduling policy, through the system calls themselves.
//!
//! musl's `sched_setscheduler()` is a stub that fails with `ENOSYS` (which
//! is why busybox's `chrt` can't set one), so `rtprio` calls the kernel
//! directly, as the C helper it replaces did.
//!
//! The kernel's `struct sched_param` is one `int` (musl's has reserved
//! fields the kernel never reads), so a plain `c_int` is passed.

use std::io;

/// A scheduling policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// `SCHED_OTHER`: the normal time-sharing policy.
    Other,
    /// `SCHED_FIFO`: real-time, first in first out.
    Fifo,
    /// `SCHED_RR`: real-time, round robin.
    RoundRobin,
}

impl Policy {
    /// The kernel's number for it.
    pub const fn number(self) -> i32 {
        match self {
            Self::Other => 0,
            Self::Fifo => 1,
            Self::RoundRobin => 2,
        }
    }

    /// The name `rtprio` prints.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Other => "other",
            Self::Fifo => "fifo",
            Self::RoundRobin => "rr",
        }
    }

    /// The policy a kernel number stands for (`None` for batch, idle,
    /// deadline: `rtprio` prints `?`).
    pub const fn from_number(n: i32) -> Option<Self> {
        match n {
            0 => Some(Self::Other),
            1 => Some(Self::Fifo),
            2 => Some(Self::RoundRobin),
            _ => None,
        }
    }
}

/// Sets `pid`'s policy and priority.
///
/// # Errors
/// What the kernel says (`EINVAL` for a priority out of range, `ESRCH` for
/// no such thread, `EPERM` without the right).
pub fn set(pid: i32, policy: Policy, priority: i32) -> io::Result<()> {
    imp::set(pid, policy.number(), priority)
}

/// `pid`'s policy number and priority.
///
/// # Errors
/// What the kernel says.
pub fn get(pid: i32) -> io::Result<(i32, i32)> {
    imp::get(pid)
}

#[cfg(target_os = "linux")]
#[allow(
    unsafe_code,
    reason = "raw sched_* syscalls because musl stubs them with ENOSYS"
)]
mod imp {
    use std::io;

    use libc::{SYS_sched_getparam, SYS_sched_getscheduler, SYS_sched_setscheduler, c_int, c_long};

    fn check(ret: c_long) -> io::Result<c_long> {
        if ret < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(ret)
        }
    }

    pub(super) fn set(pid: i32, policy: i32, priority: i32) -> io::Result<()> {
        let param: c_int = priority;
        // SAFETY: sched_setscheduler(pid, policy, const struct sched_param *)
        // reads one int through its pointer; `param` is a live, aligned
        // c_int for the whole call, and the other arguments are plain ints.
        let ret = unsafe {
            libc::syscall(
                SYS_sched_setscheduler,
                c_long::from(pid),
                c_long::from(policy),
                &raw const param,
            )
        };
        check(ret).map(drop)
    }

    pub(super) fn get(pid: i32) -> io::Result<(i32, i32)> {
        // SAFETY: sched_getscheduler(pid) takes an int and touches no memory.
        let policy = unsafe { libc::syscall(SYS_sched_getscheduler, c_long::from(pid)) };
        let policy = check(policy)?;
        let mut param: c_int = 0;
        // SAFETY: sched_getparam(pid, struct sched_param *) writes one int
        // through its pointer; `param` is a live, aligned, writable c_int.
        let ret = unsafe { libc::syscall(SYS_sched_getparam, c_long::from(pid), &raw mut param) };
        let _: c_long = check(ret)?;
        Ok((i32::try_from(policy).unwrap_or(-1), param))
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use std::io;

    fn unsupported() -> io::Error {
        io::Error::new(io::ErrorKind::Unsupported, "scheduler policies are Linux's")
    }

    pub(super) fn set(_: i32, _: i32, _: i32) -> io::Result<()> {
        Err(unsupported())
    }

    pub(super) fn get(_: i32) -> io::Result<(i32, i32)> {
        Err(unsupported())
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
    use super::Policy;

    #[test]
    fn numbers_round_trip() {
        for p in [Policy::Other, Policy::Fifo, Policy::RoundRobin] {
            assert_eq!(Policy::from_number(p.number()), Some(p));
        }
        assert_eq!(Policy::from_number(3), None);
        let names = [Policy::Other, Policy::Fifo, Policy::RoundRobin].map(Policy::name);
        assert_eq!(names, ["other", "fifo", "rr"]);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_process_is_made_real_time_and_back() -> std::io::Result<()> {
        let mut child = std::process::Command::new("/bin/sleep").arg("60").spawn()?;
        let pid = i32::try_from(child.id()).unwrap_or_default();
        assert_eq!(super::get(pid)?, (0, 0));
        let changed = super::set(pid, Policy::RoundRobin, 10);
        // (a kernel with real-time groups may give a container none)
        if changed.is_ok() {
            assert_eq!(super::get(pid)?, (2, 10));
            super::set(pid, Policy::Other, 0)?;
        }
        let out_of_range = super::set(pid, Policy::Fifo, 100).map_err(|e| e.kind());
        assert_eq!(out_of_range, Err(std::io::ErrorKind::InvalidInput));
        child.kill()?;
        let _ = child.wait()?;
        let gone = super::get(pid).map_err(|e| e.raw_os_error());
        assert_eq!(gone, Err(Some(rustix::io::Errno::SRCH.raw_os_error())));
        Ok(())
    }

    #[test]
    #[cfg(not(target_os = "linux"))]
    fn elsewhere_there_are_none() {
        assert!(super::get(1).is_err() && super::set(1, Policy::Other, 0).is_err());
    }
}
