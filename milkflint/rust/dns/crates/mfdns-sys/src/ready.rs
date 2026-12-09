//! The readiness loop: one `epoll` set, waited on with the time to the
//! nearest deadline, or for ever when there is none. A front with
//! nothing in flight therefore never wakes until a packet comes.
//!
//! Each descriptor is watched under a token of the caller's, and an event
//! is its token alone: what it means follows from what the descriptor was
//! watched for. Watching is level-triggered, so what one wait leaves
//! unread is reported again by the next.

use core::time::Duration;
use std::os::fd::AsFd;

use nix::errno::Errno;
use nix::sys::epoll::{Epoll, EpollCreateFlags, EpollEvent, EpollFlags, EpollTimeout};

use crate::{Error, system};

/// The most events one wait reports.
pub const EVENTS: usize = 64;

/// What a descriptor is watched for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interest {
    /// Something to read, or the other end gone.
    Read,
    /// Room to write: for a connection being made, that it was made or
    /// failed.
    Write,
}

impl Interest {
    const fn flags(self) -> EpollFlags {
        match self {
            Self::Read => EpollFlags::EPOLLIN,
            Self::Write => EpollFlags::EPOLLOUT,
        }
    }
}

/// The set of descriptors the loop waits on.
#[derive(Debug)]
pub struct Ready {
    epoll: Epoll,
}

/// Room for what one wait reports.
#[derive(Debug)]
pub struct Events {
    all: [EpollEvent; EVENTS],
    count: usize,
}

impl Default for Events {
    fn default() -> Self {
        Self {
            all: [EpollEvent::empty(); EVENTS],
            count: 0,
        }
    }
}

impl Events {
    /// The tokens of the descriptors the last wait found ready.
    pub fn tokens(&self) -> impl Iterator<Item = u64> + '_ {
        self.all.iter().take(self.count).map(EpollEvent::data)
    }
}

impl Ready {
    /// An empty set.
    ///
    /// # Errors
    ///
    /// [`Error::System`] if the system has none to give.
    pub fn new() -> Result<Self, Error> {
        let epoll = Epoll::new(EpollCreateFlags::EPOLL_CLOEXEC)
            .map_err(system("opening the readiness loop"))?;
        Ok(Self { epoll })
    }

    /// Watches `fd` for `interest`, under `token`.
    ///
    /// # Errors
    ///
    /// [`Error::System`] if it cannot be watched, or already is.
    pub fn watch(&self, fd: impl AsFd, interest: Interest, token: u64) -> Result<(), Error> {
        self.epoll
            .add(fd, EpollEvent::new(interest.flags(), token))
            .map_err(system("watching a descriptor"))
    }

    /// Watches `fd`, which is watched already, for `interest` under
    /// `token` instead.
    ///
    /// # Errors
    ///
    /// [`Error::System`] if it was not being watched.
    pub fn change(&self, fd: impl AsFd, interest: Interest, token: u64) -> Result<(), Error> {
        let mut event = EpollEvent::new(interest.flags(), token);
        self.epoll
            .modify(fd, &mut event)
            .map_err(system("watching a descriptor for something else"))
    }

    /// Stops watching `fd`. A descriptor that is closed stops being
    /// watched by itself.
    ///
    /// # Errors
    ///
    /// [`Error::System`] if it was not being watched.
    pub fn unwatch(&self, fd: impl AsFd) -> Result<(), Error> {
        self.epoll
            .delete(fd)
            .map_err(system("no longer watching a descriptor"))
    }

    /// Waits until a descriptor is ready or `timeout` has passed, rounded
    /// up to the millisecond so that the deadline has come when it
    /// returns; for ever if `timeout` is `None`. A wait a signal cuts
    /// short reports nothing.
    ///
    /// # Errors
    ///
    /// [`Error::System`] if the wait fails.
    pub fn wait(&self, events: &mut Events, timeout: Option<Duration>) -> Result<(), Error> {
        let timeout = timeout.map_or(EpollTimeout::NONE, |left| {
            let millis = left.as_micros().div_ceil(1000);
            EpollTimeout::try_from(millis).unwrap_or(EpollTimeout::MAX)
        });
        events.count = match self.epoll.wait(&mut events.all, timeout) {
            Ok(count) => count,
            Err(Errno::EINTR) => 0,
            Err(errno) => return Err(system("waiting for the readiness loop")(errno)),
        };
        Ok(())
    }
}
