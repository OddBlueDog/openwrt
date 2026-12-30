//! Lookups and blocks for each five minutes of the last day: what a chart
//! of the day is drawn from before the hours are many.

use alloc::vec;
use alloc::vec::Vec;

use crate::{Lookup, Outcome};

/// How many five minutes are kept: a day of them.
pub const FIVE_MINUTES: u64 = 288;

/// How long each lasts, in seconds.
pub const FIVE_MINUTE_SECS: u64 = 300;

/// What was counted in five minutes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FiveMinutes {
    /// Which: five minutes since the front started.
    pub number: u64,
    /// Lookups that got a verdict.
    pub asked: u32,
    /// Of them, those answered as blocked.
    pub blocked: u32,
}

/// The two counts of one slot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Counts {
    asked: u32,
    blocked: u32,
}

/// The last day's five minutes: a ring that is all there from the start,
/// moved on when a lookup is recorded, never by a clock.
///
/// The five minutes numbered `n` are at `n % FIVE_MINUTES` while they are
/// one of the last [`FIVE_MINUTES`] up to the newest recorded in. Those
/// after it hold what they did a day before, and read as nothing; the
/// next lookup empties them on its way.
pub(crate) struct Ring {
    slots: Vec<Counts>,
    /// The newest five minutes a lookup was recorded in.
    newest: u64,
}

impl Ring {
    pub(crate) fn new() -> Self {
        Self {
            slots: vec![Counts::default(); usize::try_from(FIVE_MINUTES).unwrap_or(288)],
            newest: 0,
        }
    }

    /// Where the five minutes numbered `number` are kept.
    fn place(number: u64) -> usize {
        usize::try_from(number % FIVE_MINUTES).unwrap_or(0)
    }

    /// Whether the slot of the five minutes numbered `number` holds their
    /// own counts.
    const fn holds(&self, number: u64) -> bool {
        number <= self.newest && number.saturating_add(FIVE_MINUTES) > self.newest
    }

    pub(crate) fn record(&mut self, lookup: &Lookup<'_>) {
        let number = lookup.at.as_secs() / FIVE_MINUTE_SECS;
        if number > self.newest {
            // the slots passed over since the last lookup held a day ago:
            // emptied, at most a day of them
            let first = self
                .newest
                .saturating_add(1)
                .max(number.saturating_sub(FIVE_MINUTES.saturating_sub(1)));
            for passed in first..=number {
                if let Some(slot) = self.slots.get_mut(Self::place(passed)) {
                    *slot = Counts::default();
                }
            }
            self.newest = number;
        }
        // a lookup from before the day that ends now has no slot left
        let held = self.holds(number);
        let slot = self.slots.get_mut(Self::place(number));
        if let Some(slot) = slot.filter(|_| held) {
            slot.asked = slot.asked.saturating_add(1);
            if matches!(lookup.outcome, Outcome::Blocked | Outcome::App) {
                slot.blocked = slot.blocked.saturating_add(1);
            }
        }
    }

    /// The five minutes of the day that ends with those `now_secs` is in,
    /// oldest first: every one since the front started, those with
    /// nothing counted included.
    pub(crate) fn iter(&self, now_secs: u64) -> impl Iterator<Item = FiveMinutes> + '_ {
        let newest = now_secs / FIVE_MINUTE_SECS;
        let oldest = newest.saturating_sub(FIVE_MINUTES.saturating_sub(1));
        (oldest..=newest).map(move |number| {
            let counts = if self.holds(number) {
                self.slots
                    .get(Self::place(number))
                    .copied()
                    .unwrap_or_default()
            } else {
                Counts::default()
            };
            FiveMinutes {
                number,
                asked: counts.asked,
                blocked: counts.blocked,
            }
        })
    }

    pub(crate) fn clear(&mut self) {
        self.slots.fill(Counts::default());
    }

    pub(crate) const fn heap_bytes(&self) -> usize {
        self.slots.capacity().saturating_mul(size_of::<Counts>())
    }
}
