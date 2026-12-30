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
    /// The system's monotonic clock at the start, which other processes
    /// read too; zero off Linux, where the front does not run.
    started_monotonic: Duration,
}

impl Clock {
    /// Starts a clock at zero.
    pub fn start() -> Self {
        Self {
            started: Instant::now(),
            started_monotonic: monotonic(),
        }
    }

    /// How long ago the clock was started.
    pub fn now(&self) -> Duration {
        self.started.elapsed()
    }

    /// When a time of the system's monotonic clock is on this one; zero
    /// for one before the start.
    pub const fn of_monotonic(&self, seconds: u64) -> Duration {
        Duration::from_secs(seconds).saturating_sub(self.started_monotonic)
    }
}

#[cfg(target_os = "linux")]
fn monotonic() -> Duration {
    nix::time::clock_gettime(nix::time::ClockId::CLOCK_MONOTONIC)
        .map_or(Duration::ZERO, Duration::from)
}

#[cfg(not(target_os = "linux"))]
const fn monotonic() -> Duration {
    Duration::ZERO
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_of_the_systems_clock_on_this_one() {
        let clock = Clock {
            started: Instant::now(),
            started_monotonic: Duration::from_millis(9500),
        };
        assert_eq!(clock.of_monotonic(12), Duration::from_millis(2500));
        assert_eq!(clock.of_monotonic(9), Duration::ZERO);
    }
}
