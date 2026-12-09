//! The clock: read here, handed on as a value.

use core::time::Duration;
use std::time::Instant;

/// A clock that never steps back, counting from when it was started.
///
/// Everything that needs the time is handed a [`Duration`] read from one
/// of these, so that a test can hand it any time it likes.
#[derive(Clone, Copy, Debug)]
pub struct Clock {
    started: Instant,
}

impl Clock {
    /// Starts a clock at zero.
    pub fn start() -> Self {
        Self {
            started: Instant::now(),
        }
    }

    /// How long ago the clock was started.
    pub fn now(&self) -> Duration {
        self.started.elapsed()
    }
}
