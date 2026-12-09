//! Sorted runs of hashed entries, and merging them.
//!
//! The builder never holds a list's text. Each rule becomes one 64-bit
//! entry (the top 62 bits of its name's hash, and two bits saying how far
//! the rule reaches), as does each ancestor of a rule (the same, with
//! neither bit set). Entries are gathered in chunks of a fixed size; a
//! full chunk is sorted, its duplicates folded, and set aside as a run.
//! Memory therefore grows by one chunk at a time, with no reallocation
//! of what was gathered before, and is 8 bytes an entry.

use core::cmp::Reverse;
use std::collections::BinaryHeap;

use mfdns_index::format::Masks;
use mfdns_index::{ListId, ListSet};

/// Entries in a chunk: 256 KiB of them.
pub(crate) const CHUNK: usize = 1 << 15;

/// Entry bit: the rule covers the name and everything under it.
pub(crate) const SUBTREE: u64 = 1;
/// Entry bit: the rule covers that host only.
pub(crate) const HOST: u64 = 2;
/// Both of an entry's bits: what is left is the hash.
const REACH: u64 = SUBTREE | HOST;

/// An entry for a name whose hash is `hash`, reaching as `reach` says
/// (no bit for an ancestor of rules).
pub(crate) const fn entry(hash: u64, reach: u64) -> u64 {
    (hash & !REACH) | reach
}

/// One list's entries from one chunk: ascending, each key once.
#[derive(Debug)]
pub(crate) struct Run {
    list: ListId,
    entries: Vec<u64>,
}

impl Run {
    /// Sorts a chunk and folds the entries that share a key into one.
    pub(crate) fn seal(list: ListId, mut entries: Vec<u64>) -> Self {
        entries.sort_unstable();
        // the same key sorts together whatever its two low bits
        entries.dedup_by(|next, kept| {
            let same = (*next ^ *kept) & !REACH == 0;
            if same {
                *kept |= *next & REACH;
            }
            same
        });
        entries.shrink_to_fit();
        Self { list, entries }
    }

    /// One list's runs merged into one, each key once: the index is then
    /// merged from one run a list, so the merge across lists has as many
    /// heads as there are lists rather than one for each chunk read. The
    /// runs are left as they were, for the caller to drop.
    pub(crate) fn merged(list: ListId, runs: &[Self]) -> Self {
        let total = runs.iter().map(|run| run.entries.len()).sum();
        let mut entries = Vec::with_capacity(total);
        entries.extend(Merge::new(runs).map(|(key, masks)| {
            let subtree = if masks.subtree.is_empty() { 0 } else { SUBTREE };
            let host = if masks.host.is_empty() { 0 } else { HOST };
            key | subtree | host
        }));
        Self { list, entries }
    }

    /// The entries of rules, as against those of ancestors alone.
    pub(crate) fn rules(&self) -> usize {
        self.entries
            .iter()
            .filter(|held| **held & REACH != 0)
            .count()
    }

    /// True if it holds no entry.
    pub(crate) const fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Takes `reach` off the entry of `hash`, if the run has one: the rule
    /// is switched off and what is left is, at most, an ancestor.
    pub(crate) fn clear(&mut self, hash: u64, reach: u64) {
        let key = entry(hash, 0);
        let found = self
            .entries
            .binary_search_by(|held| (held & !REACH).cmp(&key));
        if let Some(held) = found.ok().and_then(|at| self.entries.get_mut(at)) {
            *held &= !reach;
        }
    }

    /// Bytes this run holds on the heap.
    pub(crate) const fn heap_bytes(&self) -> usize {
        self.entries.capacity().saturating_mul(size_of::<u64>())
    }
}

/// Every key of some runs once, ascending, with the lists that have a
/// rule on it.
pub(crate) struct Merge<'r> {
    runs: &'r [Run],
    /// The next entry of each run.
    at: Vec<usize>,
    /// The key each run is at, smallest on top.
    heads: BinaryHeap<Reverse<(u64, usize)>>,
}

impl<'r> Merge<'r> {
    pub(crate) fn new(runs: &'r [Run]) -> Self {
        let heads = runs
            .iter()
            .enumerate()
            .filter_map(|(run, held)| Some(Reverse((entry(*held.entries.first()?, 0), run))))
            .collect();
        Self {
            runs,
            at: vec![0; runs.len()],
            heads,
        }
    }
}

impl Iterator for Merge<'_> {
    type Item = (u64, Masks);

    fn next(&mut self) -> Option<(u64, Masks)> {
        let Reverse((key, _)) = *self.heads.peek()?;
        let mut masks = Masks::default();
        while let Some(Reverse((next, run))) = self.heads.peek().copied() {
            if next != key {
                break;
            }
            let _: Option<Reverse<(u64, usize)>> = self.heads.pop();
            let held = self.runs.get(run)?;
            let position = self.at.get_mut(run)?;
            let entry_here = *held.entries.get(*position)?;
            let list = ListSet::only(held.list);
            if entry_here & SUBTREE != 0 {
                masks.subtree = masks.subtree.union(list);
            }
            if entry_here & HOST != 0 {
                masks.host = masks.host.union(list);
            }
            *position = position.saturating_add(1);
            if let Some(following) = held.entries.get(*position) {
                self.heads.push(Reverse((entry(*following, 0), run)));
            }
        }
        Some((key, masks))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use proptest::prelude::*;

    use super::*;

    fn list(number: u8) -> ListId {
        ListId::new(number).unwrap()
    }

    fn merged(runs: &[Run]) -> Vec<(u64, u64, u64)> {
        Merge::new(runs)
            .map(|(key, masks)| (key, masks.subtree.bits(), masks.host.bits()))
            .collect()
    }

    #[test]
    fn an_entry_is_a_hash_with_its_reach_in_the_low_bits() {
        assert_eq!(entry(0xFFFF_FFFF_FFFF_FFFF, 0), 0xFFFF_FFFF_FFFF_FFFC);
        assert_eq!(entry(0xFFFF_FFFF_FFFF_FFFC, SUBTREE), 0xFFFF_FFFF_FFFF_FFFD);
        assert_eq!(entry(0x1003, HOST), 0x1002);
        assert_eq!(entry(0x1000, SUBTREE | HOST), 0x1003);
    }

    #[test]
    fn a_chunk_is_sorted_and_its_duplicates_folded() {
        let chunk = vec![
            entry(0x300, SUBTREE),
            entry(0x100, 0),
            entry(0x200, HOST),
            entry(0x100, SUBTREE),
            entry(0x200, 0),
            entry(0x300, HOST),
            entry(0x100, 0),
        ];
        let run = Run::seal(list(0), chunk);
        assert_eq!(
            run.entries,
            [
                entry(0x100, SUBTREE),
                entry(0x200, HOST),
                entry(0x300, SUBTREE | HOST)
            ]
        );
        assert_eq!(run.heap_bytes(), 3 * 8);
        assert_eq!(Run::seal(list(0), Vec::new()).entries, Vec::<u64>::new());
    }

    #[test]
    fn a_rule_switched_off_leaves_what_else_the_entry_says() {
        let mut run = Run::seal(
            list(0),
            vec![
                entry(0x100, SUBTREE),
                entry(0x200, SUBTREE | HOST),
                entry(0x300, HOST),
            ],
        );
        run.clear(0x200, SUBTREE);
        run.clear(0x303, HOST);
        // not there, and there without that reach
        run.clear(0x400, SUBTREE);
        run.clear(0x100, HOST);
        assert_eq!(
            run.entries,
            [entry(0x100, SUBTREE), entry(0x200, HOST), entry(0x300, 0)]
        );
    }

    #[test]
    fn runs_merge_into_each_key_once_with_its_lists() {
        let runs = [
            Run::seal(
                list(0),
                vec![entry(0x100, SUBTREE), entry(0x300, HOST), entry(0x500, 0)],
            ),
            Run::seal(
                list(1),
                vec![
                    entry(0x100, HOST),
                    entry(0x200, SUBTREE),
                    entry(0x500, SUBTREE),
                ],
            ),
            // a second chunk of the first list
            Run::seal(list(0), vec![entry(0x100, HOST), entry(0x400, 0)]),
            Run::seal(list(5), Vec::new()),
        ];
        assert_eq!(
            merged(&runs),
            [
                (0x100, 0b01, 0b11),
                (0x200, 0b10, 0),
                (0x300, 0, 0b01),
                (0x400, 0, 0),
                (0x500, 0b10, 0),
            ]
        );
        assert_eq!(merged(&[]), []);
    }

    proptest! {
        /// However the entries are cut into chunks and lists, the merge
        /// gives each key once, in order, with every list that had it.
        #[test]
        fn a_merge_agrees_with_one_sorted_map(
            entries in proptest::collection::vec((0_u64..40, 0_u64..4, 0_u8..3, 0_usize..5), 0..120),
        ) {
            let mut chunks: BTreeMap<(u8, usize), Vec<u64>> = BTreeMap::new();
            let mut expected: BTreeMap<u64, (u64, u64)> = BTreeMap::new();
            for (key, reach, list_number, chunk) in entries {
                let hash = key << 2;
                chunks.entry((list_number, chunk)).or_default().push(entry(hash, reach));
                let slot = expected.entry(hash).or_default();
                if reach & SUBTREE != 0 {
                    slot.0 |= 1 << list_number;
                }
                if reach & HOST != 0 {
                    slot.1 |= 1 << list_number;
                }
            }
            let runs: Vec<Run> = chunks
                .into_iter()
                .map(|((list_number, _), chunk)| Run::seal(list(list_number), chunk))
                .collect();
            let expected: Vec<(u64, u64, u64)> =
                expected.into_iter().map(|(key, (subtree, host))| (key, subtree, host)).collect();
            prop_assert_eq!(merged(&runs), expected);
        }
    }
}
