//! Signalling a process without the pid-reuse race.
//!
//! A handle on the process itself (a pidfd, Linux 5.3+) is taken first, the caller checks it is the
//! process meant (its `/proc/<pid>/stat`), and the signal goes through the
//! handle. If the process ended and its pid was given to another meanwhile,
//! the handle still names the old one, and the signal fails instead of
//! reaching the new one.

use std::io;

/// A signal the Processes sheet sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// `SIGHUP`.
    Hup,
    /// `SIGTERM`.
    Term,
    /// `SIGKILL`.
    Kill,
}

/// Sends `signal` to process `pid` (if `pid > 0`); ignores errors (already gone).
pub fn send_pid(pid: i64, signal: Signal) {
    if let Some(p) = i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    {
        rustix::process::kill_process(p, to_rustix(signal)).unwrap_or(());
    }
}

/// Sends `signal` to process group `pgid` (if `pgid > 0`); ignores errors.
pub fn send_group(pgid: i64, signal: Signal) {
    if let Some(g) = i32::try_from(pgid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    {
        rustix::process::kill_process_group(g, to_rustix(signal)).unwrap_or(());
    }
}

const fn to_rustix(signal: Signal) -> rustix::process::Signal {
    match signal {
        Signal::Hup => rustix::process::Signal::HUP,
        Signal::Term => rustix::process::Signal::TERM,
        Signal::Kill => rustix::process::Signal::KILL,
    }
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
        imp::open(pid).map(|inner| Self { inner })
    }

    /// Sends it `signal`.
    ///
    /// # Errors
    /// It has ended (`ESRCH`), or it may not be signalled (`EPERM`).
    pub fn signal(&self, signal: Signal) -> io::Result<()> {
        imp::send(&self.inner, signal)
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

    use rustix::process::{Pid, PidfdFlags, Signal as Sig, pidfd_open, pidfd_send_signal};

    #[derive(Debug)]
    pub(super) struct Handle(OwnedFd);

    pub(super) fn open(pid: u32) -> io::Result<Handle> {
        let pid = i32::try_from(pid)
            .ok()
            .and_then(Pid::from_raw)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a process id"))?;
        Ok(Handle(pidfd_open(pid, PidfdFlags::empty())?))
    }

    pub(super) fn send(h: &Handle, signal: super::Signal) -> io::Result<()> {
        let sig = match signal {
            super::Signal::Hup => Sig::HUP,
            super::Signal::Term => Sig::TERM,
            super::Signal::Kill => Sig::KILL,
        };
        Ok(pidfd_send_signal(&h.0, sig)?)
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

    #[derive(Debug)]
    pub(super) struct Handle;

    pub(super) fn open(_: u32) -> io::Result<Handle> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "pidfds are Linux's",
        ))
    }

    pub(super) fn send(_: &Handle, _: super::Signal) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "pidfds are Linux's",
        ))
    }

    #[expect(clippy::unused_async, reason = "the Linux one waits")]
    pub(super) async fn exited(_: Handle) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "pidfds are Linux's",
        ))
    }
}
