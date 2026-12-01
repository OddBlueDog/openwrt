//! Time, so state machines with timeouts and hysteresis test without
//! waiting.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Wall time (for what people read) and monotonic time (for intervals).
pub trait Clock: Send + Sync + std::fmt::Debug {
    /// Microseconds since 1970.
    fn unix_micros(&self) -> u64;
    /// Time since an arbitrary start that never goes back.
    fn monotonic(&self) -> Duration;

    /// Seconds since 1970.
    fn unix_secs(&self) -> u64 {
        self.unix_micros() / 1_000_000
    }

    /// Milliseconds since 1970.
    fn unix_millis(&self) -> u64 {
        self.unix_micros() / 1_000
    }
}

/// System `CLOCK_MONOTONIC` as `(seconds, nanoseconds)` — shared across
/// processes on the same host (unlike `std::time::Instant`).
pub fn system_monotonic() -> (i64, i64) {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    (t.tv_sec, t.tv_nsec)
}

/// System `CLOCK_REALTIME` as `(seconds, nanoseconds)`.
pub fn system_realtime() -> (i64, i64) {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Realtime);
    (t.tv_sec, t.tv_nsec)
}

/// The system's clocks.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn unix_micros(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_micros()).unwrap_or(u64::MAX))
    }

    fn monotonic(&self) -> Duration {
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed()
    }
}

/// A clock that moves only when told (clones share it).
#[derive(Debug, Clone, Default)]
pub struct FakeClock {
    wall_us: Arc<AtomicU64>,
    mono_us: Arc<AtomicU64>,
}

impl FakeClock {
    /// Starts at `unix_secs`, monotonic 0.
    pub fn new(unix_secs: u64) -> Self {
        let clock = Self::default();
        clock
            .wall_us
            .store(unix_secs.saturating_mul(1_000_000), Ordering::SeqCst);
        clock
    }

    /// Moves both clocks on.
    pub fn advance(&self, by: Duration) {
        let us = u64::try_from(by.as_micros()).unwrap_or(u64::MAX);
        let _ = self.wall_us.fetch_add(us, Ordering::SeqCst);
        let _ = self.mono_us.fetch_add(us, Ordering::SeqCst);
    }

    /// Sets the wall clock alone (an NTP step).
    pub fn set_wall(&self, unix_secs: u64) {
        self.wall_us
            .store(unix_secs.saturating_mul(1_000_000), Ordering::SeqCst);
    }
}

impl Clock for FakeClock {
    fn unix_micros(&self) -> u64 {
        self.wall_us.load(Ordering::SeqCst)
    }

    fn monotonic(&self) -> Duration {
        Duration::from_micros(self.mono_us.load(Ordering::SeqCst))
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

    #[test]
    fn fake_clock_moves_when_told() {
        let c = FakeClock::new(1_700_000_000);
        assert_eq!(c.unix_secs(), 1_700_000_000);
        c.advance(Duration::from_millis(1500));
        assert_eq!(c.unix_millis(), 1_700_000_001_500);
        assert_eq!(c.monotonic(), Duration::from_millis(1500));
        c.set_wall(5);
        assert_eq!(c.unix_secs(), 5);
        assert_eq!(c.monotonic(), Duration::from_millis(1500));
    }

    #[test]
    fn system_clock_goes_forward() {
        let c = SystemClock;
        let a = c.monotonic();
        assert!(c.monotonic() >= a);
        assert!(c.unix_secs() > 1_600_000_000);
    }
}
