//! Counters for each of the last 24 hours.

use alloc::vec;
use alloc::vec::Vec;

use crate::{Lookup, Outcome};

/// How many hours are kept.
pub const HOURS: u64 = 24;

/// The upper bound of each time-to-answer bucket but the last, in
/// microseconds: under 1, 2, 5, 10, 20, 50, 100, 200 and 500 ms, 1 s and
/// 2 s, and then everything slower.
pub const TOOK_BOUNDS_MICROS: [u64; 11] = [
    1_000, 2_000, 5_000, 10_000, 20_000, 50_000, 100_000, 200_000, 500_000, 1_000_000, 2_000_000,
];

/// What was counted in one hour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hour {
    /// Which hour: whole hours since the front started.
    pub number: u64,
    /// Lookups that got a verdict.
    pub asked: u32,
    /// Of them, those answered as blocked.
    pub blocked: u32,
    /// Those passed to the resolver and answered by it.
    pub forwarded: u32,
    /// Those passed to the resolver that never got an answer.
    pub failed: u32,
    /// How long answers took: a count for each bucket of
    /// [`TOOK_BOUNDS_MICROS`], and one for what was slower than them all.
    pub took: [u32; TOOK_BOUNDS_MICROS.len() + 1],
    /// Blocks, and what would have been blocked, by each list.
    pub by_list: [u32; 64],
}

impl Hour {
    const fn new(number: u64) -> Self {
        Self {
            number,
            asked: 0,
            blocked: 0,
            forwarded: 0,
            failed: 0,
            took: [0; 12],
            by_list: [0; 64],
        }
    }
}

fn count_at(counts: &mut [u32], at: usize) {
    if let Some(count) = counts.get_mut(at) {
        *count = count.saturating_add(1);
    }
}

/// The last 24 hours, an [`Hour`] each: a ring that is all there from the
/// start.
pub(crate) struct Hours {
    /// The hour numbered `n` is at `n % 24`, once something was counted
    /// in it.
    ring: Vec<Option<Hour>>,
}

impl Hours {
    pub(crate) fn new() -> Self {
        Self {
            ring: vec![None; usize::try_from(HOURS).unwrap_or(24)],
        }
    }

    pub(crate) fn record(&mut self, lookup: &Lookup<'_>) {
        let number = lookup.at.as_secs() / 3600;
        let at = usize::try_from(number % HOURS).unwrap_or(0);
        let Some(slot) = self.ring.get_mut(at) else {
            return;
        };
        // the hour that was here a day ago makes way
        if slot.as_ref().is_none_or(|hour| hour.number != number) {
            *slot = Some(Hour::new(number));
        }
        let Some(hour) = slot else { return };
        hour.asked = hour.asked.saturating_add(1);
        match lookup.outcome {
            Outcome::Blocked | Outcome::App => hour.blocked = hour.blocked.saturating_add(1),
            Outcome::Observed
            | Outcome::Allowed
            | Outcome::Forwarded
            | Outcome::Paused
            | Outcome::Rewritten => {
                hour.forwarded = hour.forwarded.saturating_add(1);
            }
            Outcome::Failed => hour.failed = hour.failed.saturating_add(1),
            Outcome::Special => {}
        }
        if lookup.outcome != Outcome::Failed {
            let micros = u64::try_from(lookup.took.as_micros()).unwrap_or(u64::MAX);
            let bucket = TOOK_BOUNDS_MICROS.iter().position(|bound| micros < *bound);
            let bucket = bucket.unwrap_or(TOOK_BOUNDS_MICROS.len());
            count_at(&mut hour.took, bucket);
        }
        if matches!(lookup.outcome, Outcome::Blocked | Outcome::Observed) {
            let mut bits = lookup.lists;
            while bits != 0 {
                let idx = usize::try_from(bits.trailing_zeros()).unwrap_or(64);
                count_at(&mut hour.by_list, idx);
                bits &= bits.wrapping_sub(1);
            }
        }
    }

    /// The hours of the day that ends with the hour `now_secs` is in,
    /// oldest first: those in which something was counted.
    pub(crate) fn iter(&self, now_secs: u64) -> impl Iterator<Item = &Hour> {
        let newest = now_secs / 3600;
        let oldest = newest.saturating_sub(HOURS.saturating_sub(1));
        (oldest..=newest).filter_map(move |number| {
            let at = usize::try_from(number % HOURS).ok()?;
            self.ring
                .get(at)?
                .as_ref()
                .filter(|hour| hour.number == number)
        })
    }

    pub(crate) fn clear(&mut self) {
        self.ring.fill(None);
    }

    pub(crate) const fn heap_bytes(&self) -> usize {
        self.ring
            .capacity()
            .saturating_mul(size_of::<Option<Hour>>())
    }
}
