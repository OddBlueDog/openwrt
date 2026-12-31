//! Signalling a process without the pid-reuse race.
//!
//! A handle on the process itself (a pidfd, Linux 5.3+) is taken first, the caller checks it is the
//! process meant (its `/proc/<pid>/stat`), and the signal goes through the
//! handle. If the process ended and its pid was given to another meanwhile,
//! the handle still names the old one, and the signal fails instead of
//! reaching the new one.

use std::io;

use rustix::process::Pid;

/// A signal the Processes sheet or a service sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// `SIGHUP`.
    Hup,
    /// `SIGTERM`.
    Term,
    /// `SIGKILL`.
    Kill,
    /// `SIGUSR1`: a service's own.
    Usr1,
}

/// Sends `signal` to process `pid` (if `pid > 0`); ignores errors (already gone).
pub fn send_pid(pid: i64, signal: Signal) {
    if let Ok(p) = process(pid) {
        rustix::process::kill_process(p, signal.to_rustix()).unwrap_or(());
    }
}

/// Sends `signal` to process group `pgid` (if `pgid > 0`); ignores errors.
pub fn send_group(pgid: i64, signal: Signal) {
    if let Ok(g) = process(pgid) {
        rustix::process::kill_process_group(g, signal.to_rustix()).unwrap_or(());
    }
}

impl Signal {
    const fn to_rustix(self) -> rustix::process::Signal {
        match self {
            Self::Hup => rustix::process::Signal::HUP,
            Self::Term => rustix::process::Signal::TERM,
            Self::Kill => rustix::process::Signal::KILL,
            Self::Usr1 => rustix::process::Signal::USR1,
        }
    }
}

/// `id` as a process's (0 would be the caller's own group, below that a
/// group or every process).
fn process(id: i64) -> io::Result<Pid> {
    i32::try_from(id)
        .ok()
        .filter(|id| *id > 0)
        .and_then(Pid::from_raw)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a process id"))
}

/// A process held by its pidfd.
#[derive(Debug)]
pub struct ProcessHandle {
    inner: imp::Handle,
}

impl ProcessHandle {
    /// Takes hold of process `pid`.
    ///
    /// # Errors
    /// No such process (`ESRCH`), or no pidfds (not Linux).
    pub fn open(pid: u32) -> io::Result<Self> {
        imp::open(process(pid.into())?).map(|inner| Self { inner })
    }

    /// Sends it `signal`.
    ///
    /// # Errors
    /// It has ended (`ESRCH`), or it may not be signalled (`EPERM`).
    pub fn signal(&self, signal: Signal) -> io::Result<()> {
        imp::send(&self.inner, signal.to_rustix())
    }

    /// Waits for it to end (its pidfd turns readable then); at once if it
    /// has. It need not be a child of this process.
    ///
    /// # Errors
    /// The pidfd can't be watched (outside a tokio runtime, or not Linux).
    pub async fn exited(self) -> io::Result<()> {
        imp::exited(self.inner).await
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::io;
    use std::os::fd::OwnedFd;

    use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};

    #[derive(Debug)]
    pub(super) struct Handle(OwnedFd);

    pub(super) fn open(pid: Pid) -> io::Result<Handle> {
        Ok(Handle(pidfd_open(pid, PidfdFlags::empty())?))
    }

    pub(super) fn send(h: &Handle, signal: Signal) -> io::Result<()> {
        Ok(pidfd_send_signal(&h.0, signal)?)
    }

    #[allow(
        unsafe_code,
        reason = "tokio's registration of a descriptor is unsafe since 1.54 (its I/O safety)"
    )]
    pub(super) async fn exited(h: Handle) -> io::Result<()> {
        // SAFETY: the registration owns the pidfd (an `OwnedFd` moved into
        // it), so it stays open, and is no other resource, for as long as
        // it is registered: closed only when the registration is dropped.
        let fd = unsafe {
            tokio::io::unix::AsyncFd::register_with_interest(h.0, tokio::io::Interest::READABLE)
        }?;
        drop(fd.readable().await?);
        Ok(())
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use std::io;

    use rustix::process::{Pid, Signal};

    fn unsupported<T>() -> io::Result<T> {
        let kind = io::ErrorKind::Unsupported;
        Err(io::Error::new(kind, "pidfds are Linux's"))
    }

    #[derive(Debug)]
    pub(super) struct Handle;

    pub(super) fn open(_: Pid) -> io::Result<Handle> {
        unsupported()
    }

    pub(super) fn send(_: &Handle, _: Signal) -> io::Result<()> {
        unsupported()
    }

    #[expect(clippy::unused_async, reason = "the Linux one waits")]
    pub(super) async fn exited(_: Handle) -> io::Result<()> {
        unsupported()
    }
}

#[cfg(test)]
#[allow(clippy::panic_in_result_fn, reason = "tests")]
mod tests {
    use super::*;
    use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
    use std::process::{Child, Command};
    use tokio::signal::unix::{SignalKind, signal};

    fn sleeper() -> io::Result<Child> {
        Command::new("/bin/sleep")
            .arg("60")
            .process_group(0)
            .spawn()
    }

    #[tokio::test]
    async fn each_signal_ends_a_process_or_its_group() -> io::Result<()> {
        // a program started with SIGHUP ignored, as `nohup` does, passes that on;
        // one that it handles itself is back to normal in those it starts
        let _handled = signal(SignalKind::hangup())?;
        for (signal, number) in [
            (Signal::Hup, 1),
            (Signal::Kill, 9),
            (Signal::Term, 15),
            (Signal::Usr1, signal_number()),
        ] {
            for send in [send_pid, send_group] {
                let mut child = sleeper()?;
                send(child.id().into(), signal);
                assert_eq!(child.wait()?.signal(), Some(number));
            }
        }
        Ok(())
    }

    /// `SIGUSR1`'s, which isn't the same everywhere.
    const fn signal_number() -> i32 {
        rustix::process::Signal::USR1.as_raw()
    }

    #[test]
    fn what_isnt_a_process_gets_none() {
        // -1 would be every process, 0 this one's group
        for id in [-1, 0, i64::MAX] {
            assert!(process(id).is_err(), "{id}");
            send_pid(id, Signal::Kill);
            send_group(id, Signal::Kill);
        }
        assert!(ProcessHandle::open(0).is_err() && ProcessHandle::open(u32::MAX).is_err());
    }

    #[tokio::test]
    #[cfg(target_os = "linux")]
    async fn a_process_held_is_signalled_until_it_ends() -> io::Result<()> {
        let mut child = sleeper()?;
        let held = ProcessHandle::open(child.id())?;
        let waited = ProcessHandle::open(child.id())?;
        held.signal(Signal::Term)?;
        waited.exited().await?;
        assert_eq!(child.wait()?.signal(), Some(15));
        // its number may be another's now; the handle isn't
        let gone = held.signal(Signal::Kill).map_err(|e| e.raw_os_error());
        assert_eq!(gone, Err(Some(rustix::io::Errno::SRCH.raw_os_error())));
        Ok(())
    }

    #[test]
    #[cfg(not(target_os = "linux"))]
    fn elsewhere_none_is_held() {
        let none = ProcessHandle::open(1).map(drop).map_err(|e| e.kind());
        assert_eq!(none, Err(io::ErrorKind::Unsupported));
    }
}
