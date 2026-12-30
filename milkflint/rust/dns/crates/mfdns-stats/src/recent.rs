//! The last lookups, one by one: fixed records and one ring of bytes for
//! their names.

use alloc::vec;
use alloc::vec::Vec;
use core::time::Duration;

use crate::{Lookup, Outcome};

/// How many lookups are kept at most.
pub const RECENT: usize = 2000;

/// The bytes there are for their names. Names of the usual length fill
/// about half of it; long ones push the oldest lookups out sooner.
const NAME_BYTES: usize = 64 * 1024;

/// One lookup, as it is given back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    /// When the verdict was reached, since the front started.
    pub at: Duration,
    /// The device that asked: its address, IPv4 mapped into IPv6.
    pub device: [u8; 16],
    /// The name asked, as text.
    pub name: &'a [u8],
    /// The record type asked for.
    pub kind: u16,
    /// What became of it.
    pub outcome: Outcome,
    /// The lists that blocked it, or would have.
    pub lists: u64,
    /// How long the answer took.
    pub took: Duration,
    /// Whom it was decided for.
    pub profile: u32,
}

#[derive(Clone, Copy)]
struct Kept {
    at_secs: u32,
    took_micros: u32,
    lists: u64,
    device: [u8; 16],
    kind: u16,
    outcome: Outcome,
    name_at: u32,
    name_len: u8,
    profile: u32,
}

/// The bytes of the ring a name of `len` octets takes. An empty one (a
/// lookup of the root) takes one too: two rows never start at the same
/// place, and the oldest row is always the first one in the way.
fn room(len: usize) -> usize {
    len.max(1)
}

/// The last [`RECENT`] lookups, or fewer where their names are long.
pub(crate) struct Recent {
    /// A ring: `len` rows, the oldest at `oldest`.
    rows: Vec<Option<Kept>>,
    oldest: usize,
    len: usize,
    /// The names, each whole, one after another around the ring.
    names: Vec<u8>,
    /// Where the next name is written.
    free: usize,
}

impl Recent {
    pub(crate) fn new() -> Self {
        Self {
            rows: vec![None; RECENT],
            oldest: 0,
            len: 0,
            names: vec![0; NAME_BYTES],
            free: 0,
        }
    }

    /// Drops the oldest row.
    fn forget_oldest(&mut self) {
        let _: Option<Kept> = self.rows.get_mut(self.oldest).and_then(Option::take);
        self.oldest = self.oldest.saturating_add(1) % RECENT;
        self.len = self.len.saturating_sub(1);
    }

    pub(crate) fn record(&mut self, lookup: &Lookup<'_>) {
        // a name is at most 253 octets; anything longer is cut, not refused
        let name = lookup
            .name
            .get(..usize::from(u8::MAX))
            .unwrap_or(lookup.name);
        // names are kept whole: one that would run off the end starts over
        let start = if self.free.saturating_add(room(name.len())) > NAME_BYTES {
            0
        } else {
            self.free
        };
        let end = start.saturating_add(room(name.len()));
        if self.len == RECENT {
            self.forget_oldest();
        }
        if start < self.free {
            // starting over: the rows whose names lie past where the last
            // pass ended are older than any of that pass, so the oldest,
            // and are not in the way of the names written next. They go
            // first, so that the next oldest are those the names written
            // from the start of the ring overlap, in the order they do
            while let Some(Some(oldest)) = self.rows.get(self.oldest).filter(|_| self.len > 0) {
                if usize::try_from(oldest.name_at).unwrap_or(usize::MAX) >= self.free {
                    self.forget_oldest();
                } else {
                    break;
                }
            }
        }
        // the oldest rows' names are the ones in the way
        while let Some(Some(oldest)) = self.rows.get(self.oldest).filter(|_| self.len > 0) {
            let held = usize::try_from(oldest.name_at).unwrap_or(usize::MAX);
            let held_end = held.saturating_add(room(usize::from(oldest.name_len)));
            if held < end && start < held_end {
                self.forget_oldest();
            } else {
                break;
            }
        }
        if let Some(to) = self.names.get_mut(start..start.saturating_add(name.len())) {
            to.copy_from_slice(name);
        }
        self.free = end;
        let newest = self.oldest.saturating_add(self.len) % RECENT;
        if let Some(row) = self.rows.get_mut(newest) {
            *row = Some(Kept {
                at_secs: u32::try_from(lookup.at.as_secs()).unwrap_or(u32::MAX),
                took_micros: u32::try_from(lookup.took.as_micros()).unwrap_or(u32::MAX),
                lists: lookup.lists,
                profile: lookup.profile,
                device: lookup.device,
                kind: lookup.kind,
                outcome: lookup.outcome,
                name_at: u32::try_from(start).unwrap_or(u32::MAX),
                name_len: u8::try_from(name.len()).unwrap_or(u8::MAX),
            });
            self.len = self.len.saturating_add(1);
        }
    }

    /// The lookups kept, oldest first.
    pub(crate) fn iter(&self) -> impl Iterator<Item = Row<'_>> {
        (0..self.len).filter_map(move |step| {
            let kept = self
                .rows
                .get(self.oldest.saturating_add(step) % RECENT)?
                .as_ref()?;
            let start = usize::try_from(kept.name_at).ok()?;
            let name = self
                .names
                .get(start..start.saturating_add(usize::from(kept.name_len)))?;
            Some(Row {
                at: Duration::from_secs(u64::from(kept.at_secs)),
                device: kept.device,
                name,
                kind: kept.kind,
                outcome: kept.outcome,
                lists: kept.lists,
                profile: kept.profile,
                took: Duration::from_micros(u64::from(kept.took_micros)),
            })
        })
    }

    pub(crate) fn clear(&mut self) {
        self.rows.fill(None);
        self.oldest = 0;
        self.len = 0;
        self.free = 0;
    }

    pub(crate) const fn heap_bytes(&self) -> usize {
        let rows = self
            .rows
            .capacity()
            .saturating_mul(size_of::<Option<Kept>>());
        rows.saturating_add(self.names.capacity())
    }
}

#[cfg(test)]
mod tests {
    use alloc::format;
    use alloc::string::String;

    use proptest::prelude::*;

    use super::*;

    /// A name of `len` octets (at least the digits of `n`) that says
    /// which lookup it was, or none, as the root has.
    fn name_of(n: u64, len: usize) -> String {
        if len == 0 {
            return String::new();
        }
        let digits = format!("{n}");
        let pad = len.saturating_sub(digits.len());
        format!("{digits}{}", "a".repeat(pad))
    }

    /// Records lookup `n`, of a name of `len` octets.
    fn record(recent: &mut Recent, n: u64, len: usize) {
        recent.record(&Lookup {
            at: Duration::from_secs(n),
            device: [0; 16],
            name: name_of(n, len).as_bytes(),
            kind: 1,
            outcome: Outcome::Forwarded,
            lists: 0,
            profile: 0,
            took: Duration::ZERO,
        });
    }

    /// A lookup of the root has no name. Its row is in the way like any
    /// other once the ring comes round to it, and so are those behind it.
    #[test]
    fn a_row_with_no_name_does_not_shield_the_rows_behind_it() {
        let mut recent = Recent::new();
        // the first pass: the root first, then names that fill the ring
        record(&mut recent, 0, 0);
        let mut n = 1_u64;
        while recent.free.saturating_add(200) <= NAME_BYTES {
            record(&mut recent, n, 200);
            n = n.saturating_add(1);
        }
        // the second pass starts over the root's row and the one behind
        record(&mut recent, n, 200);
        let kept: Vec<u64> = recent.iter().map(|row| row.at.as_secs()).collect();
        assert_eq!(kept, (2..=n).collect::<Vec<_>>());
        for row in recent.iter() {
            assert_eq!(row.name, name_of(row.at.as_secs(), 200).as_bytes());
        }
    }

    /// Lookups of the root do not push out the ones next to them.
    #[test]
    fn rows_with_no_name_are_kept_like_any_other() {
        let mut recent = Recent::new();
        for (n, len) in (0_u64..).zip([0, 0, 9, 0, 0, 12]) {
            record(&mut recent, n, len);
        }
        let lens: Vec<usize> = recent.iter().map(|row| row.name.len()).collect();
        assert_eq!(lens, [0, 0, 9, 0, 0, 12]);
    }

    proptest! {
        /// However long the names, every row kept shows its own name:
        /// none is written over while its row is still there.
        #[test]
        fn every_row_kept_has_its_own_name(
            lens in proptest::collection::vec(
                prop_oneof![1 => Just(0_usize), 8 => 1_usize..=253],
                1..6000,
            ),
        ) {
            let mut recent = Recent::new();
            for (n, len) in (0_u64..).zip(&lens) {
                record(&mut recent, n, *len);
            }
            let mut rows = 0_usize;
            for row in recent.iter() {
                rows = rows.saturating_add(1);
                let n = row.at.as_secs();
                let len = lens.get(usize::try_from(n).unwrap()).copied().unwrap();
                let expected = name_of(n, len);
                prop_assert_eq!(row.name, expected.as_bytes());
            }
            // the newest is always kept
            prop_assert!((1..=RECENT).contains(&rows));
        }
    }
}
