//! Sorted runs of hashed entries, and merging them.
//!
//! The builder never holds a list's text. Each rule becomes one 64-bit
//! entry (the top 61 bits of its name's hash, and three bits saying how far
//! the rule reaches), as does each ancestor of a rule (the same, with
//! no bit set). Entries are gathered in chunks of a fixed size; a
//! full chunk is sorted, its duplicates folded, and set aside as a run.
//! Memory therefore grows by one chunk at a time, with no reallocation
//! of what was gathered before, and is 8 bytes an entry.

use core::cmp::Reverse;
use std::collections::BinaryHeap;
use std::collections::binary_heap::PeekMut;

use mfdns_index::format::{Masks, bucket_bits};
use mfdns_index::{ListId, ListSet};

/// Entries in a chunk: 256 KiB of them.
pub(crate) const CHUNK: usize = 1 << 15;

/// Entry bit: the rule covers the name and everything under it.
pub(crate) const SUBTREE: u64 = 1;
/// Entry bit: the rule covers that host only.
pub(crate) const HOST: u64 = 2;
/// A wildcard has to remain distinct until `$badfilter` has been applied.
pub(crate) const DESCENDANTS: u64 = 4;
/// After removing these bits what remains is the hash.
const REACH: u64 = SUBTREE | HOST | DESCENDANTS;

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

/// Partition on the high byte in place. Uniform hashes leave about
/// 128 entries per partition at CHUNK size. The final sort also handles
/// pathological inputs (including a single occupied partition).
fn radix(entries: &mut [u64]) -> Option<()> {
    let digit = |key: u64| usize::try_from(key >> 56).ok();
    let mut ends = [0_usize; 256];
    for &key in entries.iter() {
        let count = ends.get_mut(digit(key)?)?;
        *count = count.saturating_add(1);
    }
    let mut next = [0_usize; 256];
    let mut total = 0_usize;
    for (start, end) in next.iter_mut().zip(&mut ends) {
        *start = total;
        total = total.saturating_add(*end);
        *end = total;
    }
    let mut start = 0;
    for (bucket, end) in ends.into_iter().enumerate() {
        // Swap each misplaced key into the first unfilled position of
        // its destination, advancing that cursor even on a self-swap.
        while let Some(&at) = next.get(bucket).filter(|&&at| at < end) {
            let dest = digit(*entries.get(at)?)?;
            let slot = next.get_mut(dest)?;
            if dest != bucket {
                entries.swap(at, *slot);
            }
            *slot = slot.saturating_add(1);
        }
        entries.get_mut(start..end)?.sort_unstable();
        start = end;
    }
    Some(())
}

impl Run {
    /// Sorts a chunk and folds the entries that share a key into one.
    pub(crate) fn seal(list: ListId, mut entries: Vec<u64>) -> Self {
        if entries.len() < 512 || radix(&mut entries).is_none() {
            entries.sort_unstable();
        }
        // the same key sorts together whatever its three low bits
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
        let mut merge = Merge::new(runs);
        loop {
            let mut reach = 0;
            let Some(key) = merge.next_key(|_, value| reach |= value & REACH) else {
                break;
            };
            entries.push(key | reach);
        }
        entries.shrink_to_fit();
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

    /// Whether this name already contributes to the rule count.
    pub(crate) fn blocks(&self, hash: u64) -> bool {
        let key = entry(hash, 0);
        self.entries
            .binary_search_by_key(&key, |held| held & !REACH)
            .ok()
            .and_then(|at| self.entries.get(at))
            .is_some_and(|held| held & REACH != 0)
    }

    /// Bytes this run holds on the heap.
    pub(crate) const fn heap_bytes(&self) -> usize {
        self.entries.capacity().saturating_mul(size_of::<u64>())
    }
}

/// The bucket count is often determined without a counting pass. The
/// longest run and the sum of lengths bound the distinct key count.
pub(crate) fn sizing(runs: &[Run]) -> (u8, usize) {
    let max = runs.iter().map(|run| run.entries.len()).max().unwrap_or(0);
    let total = runs.iter().map(|run| run.entries.len()).sum();
    let bits = |count| bucket_bits(u32::try_from(count).unwrap_or(u32::MAX)).min(super::MAX_BITS);
    if bits(max) == bits(total) {
        return (bits(max), total);
    }
    let mut merge = Merge::new(runs);
    let count = core::iter::from_fn(|| merge.next_key(|_, _| {})).count();
    (bits(count), count)
}

/// A cursor over one sorted run.
struct Cursor<'r> {
    list: ListId,
    rest: &'r [u64],
}

impl<'r> Cursor<'r> {
    const fn new(run: &'r Run) -> Self {
        Self {
            list: run.list,
            rest: run.entries.as_slice(),
        }
    }

    fn key(&self) -> Option<u64> {
        Some(entry(*self.rest.first()?, 0))
    }

    fn take(&mut self, visit: &mut impl FnMut(ListId, u64)) -> Option<()> {
        let (&current, rest) = self.rest.split_first()?;
        self.rest = rest;
        visit(self.list, current);
        Some(())
    }
}

/// The common one- and two-list cases need neither a heap nor an
/// allocation for cursors.
pub(crate) struct Merge<'r>(Heads<'r>);

enum Heads<'r> {
    One(Cursor<'r>),
    Pair(Cursor<'r>, Cursor<'r>),
    Many {
        cursors: Vec<Cursor<'r>>,
        heads: BinaryHeap<Reverse<(u64, usize)>>,
    },
}

impl<'r> Merge<'r> {
    pub(crate) fn new(runs: &'r [Run]) -> Self {
        Self(match runs {
            [one] => Heads::One(Cursor::new(one)),
            [left, right] => Heads::Pair(Cursor::new(left), Cursor::new(right)),
            _ => {
                let cursors: Vec<_> = runs.iter().map(Cursor::new).collect();
                let heads = cursors
                    .iter()
                    .enumerate()
                    .filter_map(|(i, c)| Some(Reverse((c.key()?, i))))
                    .collect();
                Heads::Many { cursors, heads }
            }
        })
    }

    /// Advance all runs with the smallest key. Counting can ignore the
    /// payload, and merging chunks of a single list only needs reach bits.
    fn next_key(&mut self, mut visit: impl FnMut(ListId, u64)) -> Option<u64> {
        match &mut self.0 {
            Heads::One(one) => {
                let key = one.key()?;
                one.take(&mut visit)?;
                Some(key)
            }
            Heads::Pair(left, right) => {
                let a = left.key();
                let b = right.key();
                let key = match (a, b) {
                    (Some(x), Some(y)) => x.min(y),
                    _ => a.or(b)?,
                };
                if a == Some(key) {
                    left.take(&mut visit)?;
                }
                if b == Some(key) {
                    right.take(&mut visit)?;
                }
                Some(key)
            }
            Heads::Many { cursors, heads } => {
                let Reverse((key, _)) = *heads.peek()?;
                while let Some(mut head) = heads.peek_mut() {
                    let Reverse((next, run)) = *head;
                    if next != key {
                        break;
                    }
                    let cursor = cursors.get_mut(run)?;
                    cursor.take(&mut visit)?;
                    if let Some(following) = cursor.key() {
                        *head = Reverse((following, run));
                    } else {
                        let _ = PeekMut::pop(head);
                    }
                }
                Some(key)
            }
        }
    }
}

impl Iterator for Merge<'_> {
    type Item = (u64, Masks);

    fn next(&mut self) -> Option<Self::Item> {
        let mut masks = Masks::default();
        let key = self.next_key(|id, value| {
            let list = ListSet::only(id);
            if value & (SUBTREE | DESCENDANTS) != 0 {
                masks.descendants = masks.descendants.union(list);
            }
            if value & (SUBTREE | HOST) != 0 {
                masks.host = masks.host.union(list);
            }
        })?;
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
            .map(|(key, masks)| (key, masks.descendants.bits(), masks.host.bits()))
            .collect()
    }

    #[test]
    fn an_entry_is_a_hash_with_its_reach_in_the_low_bits() {
        assert_eq!(entry(0xFFFF_FFFF_FFFF_FFFF, 0), 0xFFFF_FFFF_FFFF_FFF8);
        assert_eq!(entry(0xFFFF_FFFF_FFFF_FFFC, SUBTREE), 0xFFFF_FFFF_FFFF_FFF9);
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
                (0x200, 0b10, 0b10),
                (0x300, 0, 0b01),
                (0x400, 0, 0),
                (0x500, 0b10, 0b10),
            ]
        );
        assert_eq!(merged(&[]), []);
    }

    #[test]
    fn a_merge_releases_duplicate_capacity() {
        let runs: Vec<_> = (0..4).map(|_| Run::seal(list(0), vec![0, 8, 16])).collect();
        let run = Run::merged(list(0), &runs);
        assert_eq!(run.heap_bytes(), 24);
        assert_eq!(sizing(&runs), (0, 12));
    }

    proptest! {
        #[test]
        fn partition_matches_a_full_sort(mut data in proptest::collection::vec(any::<u64>(),512..1600)) {
            let mut expected = data.clone();
            expected.sort_unstable();
            let allocation = data.as_ptr();
            radix(&mut data).unwrap();
            prop_assert_eq!(data.as_ptr(),allocation);
            prop_assert_eq!(data,expected);
        }

        /// However the entries are cut into chunks and lists, the merge
        /// gives each key once, in order, with every list that had it.
        #[test]
        fn a_merge_agrees_with_one_sorted_map(
            entries in proptest::collection::vec((0_u64..40, 0_u64..8, 0_u8..3, 0_usize..5), 0..120),
        ) {
            let mut chunks: BTreeMap<(u8, usize), Vec<u64>> = BTreeMap::new();
            let mut expected: BTreeMap<u64, (u64, u64)> = BTreeMap::new();
            for (key, reach, list_number, chunk) in entries {
                let hash = key << 3;
                chunks.entry((list_number, chunk)).or_default().push(entry(hash, reach));
                let slot = expected.entry(hash).or_default();
                if reach & (SUBTREE | DESCENDANTS) != 0 {
                    slot.0 |= 1 << list_number;
                }
                if reach & (SUBTREE | HOST) != 0 {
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
