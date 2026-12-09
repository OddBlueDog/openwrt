//! Signals, read as events in the readiness loop.
//!
//! The signals that stop the front are blocked and arrive on a
//! descriptor instead, so the loop sees them between two events and the
//! front stops where it stands. That also holds under a jail, where the
//! front can be the first process of a process namespace of its own: the
//! kernel drops a signal that such a process leaves at its default
//! action, but queues one that it has blocked (`pid_namespaces(7)`).

use std::os::fd::{AsFd, BorrowedFd};

use nix::sys::signal::{SigSet, Signal};
use nix::sys::signalfd::{SfdFlags, SignalFd};

use crate::{Error, system};

/// The signals that ask the front to stop: SIGTERM from procd, SIGINT
/// from a terminal.
#[derive(Debug)]
pub struct Signals {
    fd: SignalFd,
}

impl Signals {
    /// Blocks SIGTERM and SIGINT for the calling thread and returns the
    /// descriptor they arrive on instead. Call it first, before anything
    /// that could start a thread: a thread started later inherits the
    /// mask.
    ///
    /// # Errors
    ///
    /// [`Error::System`] if they cannot be blocked or the descriptor
    /// cannot be made.
    pub fn stopping() -> Result<Self, Error> {
        let mut set = SigSet::empty();
        set.add(Signal::SIGTERM);
        set.add(Signal::SIGINT);
        let setting_up = system("blocking the signals that stop the front");
        set.thread_block().map_err(&setting_up)?;
        let fd = SignalFd::with_flags(&set, SfdFlags::SFD_NONBLOCK | SfdFlags::SFD_CLOEXEC)
            .map_err(&setting_up)?;
        Ok(Self { fd })
    }

    /// Reads what has arrived: true if it was asked to stop.
    ///
    /// # Errors
    ///
    /// [`Error::System`] if the descriptor cannot be read.
    pub fn stop_asked(&self) -> Result<bool, Error> {
        let mut asked = false;
        while self
            .fd
            .read_signal()
            .map_err(system("reading a signal"))?
            .is_some()
        {
            asked = true;
        }
        Ok(asked)
    }
}

impl AsFd for Signals {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}
