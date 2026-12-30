//! The statistics of MilkFlint's DNS filter.
//!
//! Three kinds, each with a switch of its own ([`Levels`]):
//!
//! - for each of the last 24 hours, how many lookups there were, how many
//!   were blocked, passed on or got no answer, how long answers took, and
//!   how often each list blocked ([`Hour`]); and with them, for each five
//!   minutes of the last day, how many lookups there were and how many
//!   were blocked ([`FiveMinutes`]);
//! - the busiest blocked and allowed names and the busiest devices of
//!   about the last day ([`Entry`]);
//! - the last 2,000 lookups, one by one ([`Row`]).
//!
//! All of it lives in RAM, in structures whose size is fixed when the
//! switch is turned on: a flood of made-up names fills nothing up. A kind
//! that is off has no memory at all, and recording does nothing for it.
//! Two totals stay whatever the switches say; they hold no name and no
//! device.
//!
//! A device is its address and nothing more: turning addresses into names
//! is for whoever reads the statistics.
//!
//! The crate has no dependencies and no `unsafe`, and it neither reads
//! the clock nor draws randomness: the time of each lookup and the seed of
//! its tables are handed in.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod hours;
mod minutes;
mod recent;
#[cfg(test)]
mod tests;
mod top;

use core::time::Duration;

use hours::Hours;
pub use hours::{HOURS, Hour, TOOK_BOUNDS_MICROS};
use minutes::Ring;
pub use minutes::{FIVE_MINUTE_SECS, FIVE_MINUTES, FiveMinutes};
use recent::Recent;
pub use recent::{RECENT, Row};
pub use top::Entry;
use top::Table;

/// The most memory all statistics together may hold, in bytes.
pub const CAP_BYTES: usize = 512 * 1024;

/// Slots in each table of names.
pub const NAME_SLOTS: usize = 256;

/// Slots in each table of devices.
pub const DEVICE_SLOTS: usize = 128;

/// The longest name a table keeps whole; a longer one keeps its end.
pub const NAME_KEY: usize = 64;

/// Half a day, in seconds: the age at which a generation of the top lists
/// is retired.
const HALF_DAY: u64 = 12 * 3600;

/// Whether one kind of statistics is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    /// Kept.
    On,
    /// Not kept: no memory, and nothing recorded.
    Off,
}

/// Which statistics are kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Levels {
    /// The counters of each hour, and of each five minutes.
    pub hourly: Keep,
    /// The busiest names and devices.
    pub names: Keep,
    /// The last lookups, one by one.
    pub recent: Keep,
}

/// What became of a lookup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Answered here for what it is (a special name, a query for ANY).
    Special,
    /// Answered as blocked.
    Blocked,
    /// Would have been blocked, but the filter only observes: passed on.
    Observed,
    /// Allowed by a rule that says so: passed on.
    Allowed,
    /// No rule about it: passed on and answered by the resolver.
    Forwarded,
    /// Passed on because the filter is paused.
    Paused,
    /// Passed on, and no answer came back in time.
    Failed,
    /// Asked for under another name, for safe results, and answered.
    Rewritten,
    /// Answered as blocked for being an app's. Its bits are apps, not
    /// lists.
    App,
}

/// One finished lookup, as it is recorded.
#[derive(Clone, Copy, Debug)]
pub struct Lookup<'a> {
    /// When, since the front started.
    pub at: Duration,
    /// The device that asked: its address, IPv4 mapped into IPv6.
    pub device: [u8; 16],
    /// The name asked, as text.
    pub name: &'a [u8],
    /// The record type asked for.
    pub kind: u16,
    /// What became of it.
    pub outcome: Outcome,
    /// The lists that blocked it or would have: a bit a list.
    pub lists: u64,
    /// How long it took to answer.
    pub took: Duration,
    /// Whom it was decided for, as the router's side names them.
    pub profile: u32,
}

/// What is counted whatever the switches say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    /// Lookups since the front started.
    pub asked: u64,
    /// Of them, those answered as blocked.
    pub blocked: u64,
}

/// A table of names or devices, to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Top {
    /// Names that were blocked, or would have been.
    BlockedNames,
    /// Names that were passed on.
    AllowedNames,
    /// Devices, by their lookups; each one's second count is how many of
    /// them were blocked.
    Devices,
}

/// One half day of the top lists.
struct Generation {
    blocked: Table<NAME_KEY>,
    allowed: Table<NAME_KEY>,
    devices: Table<16>,
}

impl Generation {
    fn new(seed: u64) -> Self {
        Self {
            blocked: Table::new(NAME_SLOTS, seed),
            allowed: Table::new(NAME_SLOTS, seed),
            devices: Table::new(DEVICE_SLOTS, seed),
        }
    }

    fn clear(&mut self) {
        self.blocked.clear();
        self.allowed.clear();
        self.devices.clear();
    }

    fn record(&mut self, lookup: &Lookup<'_>) {
        let blocked = match lookup.outcome {
            Outcome::Blocked | Outcome::Observed | Outcome::App => {
                self.blocked.add(lookup.name, 0);
                1
            }
            Outcome::Allowed | Outcome::Forwarded | Outcome::Paused | Outcome::Rewritten => {
                self.allowed.add(lookup.name, 0);
                0
            }
            Outcome::Special | Outcome::Failed => 0,
        };
        self.devices.add(&lookup.device, blocked);
    }

    const fn heap_bytes(&self) -> usize {
        self.blocked
            .heap_bytes()
            .saturating_add(self.allowed.heap_bytes())
            .saturating_add(self.devices.heap_bytes())
    }
}

/// The top lists: the half day in progress and the one before.
struct Tops {
    /// The half day in progress: half days since the front started.
    half_day: u64,
    generations: [Generation; 2],
}

impl Tops {
    fn new(seed: u64) -> Self {
        Self {
            half_day: 0,
            generations: [Generation::new(seed), Generation::new(seed)],
        }
    }

    /// Empties the generation at `which`.
    fn clear(&mut self, which: usize) {
        if let Some(generation) = self.generations.get_mut(which) {
            generation.clear();
        }
    }

    /// Moves on to the half day `at` is in: the generation that is now a
    /// day old is emptied and becomes the one in progress.
    fn turn_to(&mut self, at: Duration) {
        let now = at.as_secs() / HALF_DAY;
        if now == self.half_day {
            return;
        }
        // more than one half day on, and the other generation is stale too
        if now != self.half_day.saturating_add(1) {
            self.clear(1_usize.saturating_sub(Self::generation(now)));
        }
        self.clear(Self::generation(now));
        self.half_day = now;
    }

    /// Which of the two generations holds the half day numbered
    /// `half_day`.
    const fn generation(half_day: u64) -> usize {
        if half_day.is_multiple_of(2) { 0 } else { 1 }
    }

    fn record(&mut self, lookup: &Lookup<'_>) {
        self.turn_to(lookup.at);
        let current = Self::generation(self.half_day);
        if let Some(generation) = self.generations.get_mut(current) {
            generation.record(lookup);
        }
    }

    fn heap_bytes(&self) -> usize {
        self.generations.iter().map(Generation::heap_bytes).sum()
    }
}

/// The recorder: what the front tells of each lookup it counts, and what
/// the page reads back.
pub struct Stats {
    levels: Levels,
    seed: u64,
    totals: Totals,
    hours: Option<Hours>,
    minutes: Option<Ring>,
    tops: Option<Tops>,
    recent: Option<Recent>,
}

/// Shows the switches and the totals, never a name or a device: debug
/// output ends up in logs.
impl core::fmt::Debug for Stats {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Stats")
            .field("levels", &self.levels)
            .field("totals", &self.totals)
            .finish_non_exhaustive()
    }
}

impl Stats {
    /// Whether recording a lookup needs a printable name.
    pub const fn needs_name(&self) -> bool {
        self.tops.is_some() || self.recent.is_some()
    }

    /// A recorder that keeps what `levels` says, with all the memory it
    /// will ever hold allocated now. `seed` keys the tables of the top
    /// lists and should come from the system's random source.
    pub fn new(levels: Levels, seed: u64) -> Self {
        Self {
            levels,
            seed,
            totals: Totals::default(),
            hours: (levels.hourly == Keep::On).then(Hours::new),
            minutes: (levels.hourly == Keep::On).then(Ring::new),
            tops: (levels.names == Keep::On).then(|| Tops::new(seed)),
            recent: (levels.recent == Keep::On).then(Recent::new),
        }
    }

    /// What is kept.
    pub const fn levels(&self) -> Levels {
        self.levels
    }

    /// Changes what is kept. A kind that is turned off gives its memory
    /// back; one that is turned on starts empty; one that stays as it was
    /// keeps what it holds.
    pub fn set_levels(&mut self, levels: Levels) {
        if levels.hourly != self.levels.hourly {
            self.hours = (levels.hourly == Keep::On).then(Hours::new);
            self.minutes = (levels.hourly == Keep::On).then(Ring::new);
        }
        if levels.names != self.levels.names {
            self.tops = (levels.names == Keep::On).then(|| Tops::new(self.seed));
        }
        if levels.recent != self.levels.recent {
            self.recent = (levels.recent == Keep::On).then(Recent::new);
        }
        self.levels = levels;
    }

    /// Records one finished lookup.
    pub fn record(&mut self, lookup: &Lookup<'_>) {
        self.totals.asked = self.totals.asked.saturating_add(1);
        if matches!(lookup.outcome, Outcome::Blocked | Outcome::App) {
            self.totals.blocked = self.totals.blocked.saturating_add(1);
        }
        if let Some(hours) = &mut self.hours {
            hours.record(lookup);
        }
        if let Some(minutes) = &mut self.minutes {
            minutes.record(lookup);
        }
        if let Some(tops) = &mut self.tops {
            tops.record(lookup);
        }
        if let Some(recent) = &mut self.recent {
            recent.record(lookup);
        }
    }

    /// The two totals since the front started.
    pub const fn totals(&self) -> Totals {
        self.totals
    }

    /// The hours of the day that ends at `now`, oldest first; none if the
    /// hourly counters are off.
    pub fn hours(&self, now: Duration) -> impl Iterator<Item = &Hour> {
        self.hours
            .iter()
            .flat_map(move |hours| hours.iter(now.as_secs()))
    }

    /// The five minutes of the day that ends with those `now` is in,
    /// oldest first: every one since the front started, those with
    /// nothing counted included; none if the hourly counters are off.
    pub fn five_minutes(&self, now: Duration) -> impl Iterator<Item = FiveMinutes> + '_ {
        self.minutes
            .iter()
            .flat_map(move |minutes| minutes.iter(now.as_secs()))
    }

    /// The lines of one top list, in no order: those of the half day in
    /// progress and of the one before, so a key may come twice and its
    /// counts are to be added up. None if the top lists are off.
    pub fn top(&self, which: Top, now: Duration) -> impl Iterator<Item = Entry<'_>> {
        let fresh = self.tops.as_ref().filter(|tops| {
            // a generation is given only while it is under a day old
            (now.as_secs() / HALF_DAY).saturating_sub(tops.half_day) <= 1
        });
        let stale_too = fresh.is_some_and(|tops| now.as_secs() / HALF_DAY == tops.half_day);
        fresh.into_iter().flat_map(move |tops| {
            let current = Tops::generation(tops.half_day);
            let generations = [
                Some(current),
                stale_too.then_some(1_usize.saturating_sub(current)),
            ];
            generations
                .into_iter()
                .flatten()
                .filter_map(|at| tops.generations.get(at))
                .flat_map(move |generation| {
                    let (names, devices) = match which {
                        Top::BlockedNames => (Some(&generation.blocked), None),
                        Top::AllowedNames => (Some(&generation.allowed), None),
                        Top::Devices => (None, Some(&generation.devices)),
                    };
                    names
                        .into_iter()
                        .flat_map(Table::iter)
                        .chain(devices.into_iter().flat_map(Table::iter))
                })
        })
    }

    /// The last lookups, oldest first; none if they are not kept.
    pub fn recent(&self) -> impl Iterator<Item = Row<'_>> {
        self.recent.iter().flat_map(Recent::iter)
    }

    /// Forgets the hours and the five minutes, the top lists and the last
    /// lookups. The totals since the start stay.
    pub fn clear(&mut self) {
        if let Some(hours) = &mut self.hours {
            hours.clear();
        }
        if let Some(minutes) = &mut self.minutes {
            minutes.clear();
        }
        if let Some(tops) = &mut self.tops {
            tops.clear(0);
            tops.clear(1);
        }
        if let Some(recent) = &mut self.recent {
            recent.clear();
        }
    }

    /// Bytes held on the heap: at most [`CAP_BYTES`], whatever is on and
    /// whatever was recorded.
    pub fn heap_bytes(&self) -> usize {
        let hours = self.hours.as_ref().map_or(0, Hours::heap_bytes);
        let minutes = self.minutes.as_ref().map_or(0, Ring::heap_bytes);
        let tops = self.tops.as_ref().map_or(0, Tops::heap_bytes);
        let recent = self.recent.as_ref().map_or(0, Recent::heap_bytes);
        hours
            .saturating_add(minutes)
            .saturating_add(tops)
            .saturating_add(recent)
    }
}

// used by the unit tests
#[cfg(test)]
use proptest as _;
