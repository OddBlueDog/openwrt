//! The busiest keys of a stream, in a table that never grows.
//!
//! "Space-saving" (Metwally, Agrawal and El Abbadi): a fixed number of
//! slots, each a key and a count. A key that has a slot is counted there.
//! A key that has none takes the slot with the smallest count and starts
//! from that count, which is then the most it can have been miscounted
//! by. Whatever arrives, the table holds every key that makes up more
//! than one in `slots` of the stream, and the memory is what it was at
//! the start.

use alloc::vec::Vec;

/// One key's line in a table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry<'a> {
    /// The key: a name as text, or a device's address.
    pub key: &'a [u8],
    /// How often it was counted: never less than the truth.
    pub count: u32,
    /// The most `count` can be over the truth by.
    pub over: u32,
    /// A second count kept beside the first: for a device, how many of
    /// its lookups were blocked.
    pub extra: u32,
}

#[derive(Clone, Copy)]
struct Slot<const K: usize> {
    key: [u8; K],
    len: u8,
    over: u32,
    extra: u32,
}

/// A space-saving table of keys of at most `K` octets.
pub(crate) struct Table<const K: usize> {
    seed: u64,
    capacity: usize,
    /// A hash of each slot's key, in the slots' order: what is searched.
    tags: Vec<u32>,
    slots: Vec<Slot<K>>,
    /// Kept contiguous for eviction, in slot order.
    counts: Vec<u32>,
    /// Lower bound until the next full scan. Counts only increase.
    min_count: u32,
}

impl<const K: usize> Table<K> {
    /// A table of `capacity` slots, all of them allocated now. `seed`
    /// keys the hash, so that nobody outside can aim keys at one tag.
    pub(crate) fn new(capacity: usize, seed: u64) -> Self {
        Self {
            seed,
            capacity,
            tags: Vec::with_capacity(capacity),
            slots: Vec::with_capacity(capacity),
            counts: Vec::with_capacity(capacity),
            min_count: 0,
        }
    }

    /// The key as it is kept: itself, or if it is longer than a slot
    /// holds, a `~` and its end, which for a name is the part that tells
    /// whose it is.
    fn fit(key: &[u8]) -> ([u8; K], u8) {
        let mut kept = [0_u8; K];
        let tail = key.len().saturating_sub(K.saturating_sub(1));
        let (from, mark) = if key.len() > K {
            (key.get(tail..).unwrap_or_default(), 1)
        } else {
            (key, 0)
        };
        if mark == 1
            && let Some(first) = kept.first_mut()
        {
            *first = b'~';
        }
        for (to, octet) in kept.iter_mut().skip(mark).zip(from) {
            *to = *octet;
        }
        let len = from.len().saturating_add(mark).min(K);
        (kept, u8::try_from(len).unwrap_or(u8::MAX))
    }

    /// FNV-1a over the key, started from the seed: the upper half.
    fn tag(&self, key: &[u8]) -> u32 {
        let mut hash = 0xCBF2_9CE4_8422_2325_u64 ^ self.seed;
        for octet in key {
            hash = (hash ^ u64::from(*octet)).wrapping_mul(0x0000_0100_0000_01B3);
        }
        u32::try_from(hash >> 32).unwrap_or(0)
    }

    /// Counts `key` once, and adds `extra` to its second count.
    pub(crate) fn add(&mut self, key: &[u8], extra: u32) {
        let fitted = (key.len() > K).then(|| Self::fit(key));
        let text = match &fitted {
            Some((bytes, len)) => bytes.get(..usize::from(*len)).unwrap_or_default(),
            None => key,
        };
        let tag = self.tag(text);
        let mut from = 0_usize;
        while let Some(offset) = self
            .tags
            .get(from..)
            .and_then(|tags| tags.iter().position(|held| *held == tag))
        {
            let at = from.saturating_add(offset);
            if let Some(slot) = self.slots.get_mut(at)
                && usize::from(slot.len) == text.len()
                && slot.key.get(..text.len()) == Some(text)
                && let Some(count) = self.counts.get_mut(at)
            {
                *count = count.saturating_add(1);
                slot.extra = slot.extra.saturating_add(extra);
                return;
            }
            from = at.saturating_add(1);
        }
        let (kept, len) = fitted.unwrap_or_else(|| Self::fit(text));
        let fresh = Slot {
            key: kept,
            len,
            over: 0,
            extra,
        };
        if self.slots.len() < self.capacity {
            self.tags.push(tag);
            self.slots.push(fresh);
            self.counts.push(1);
            self.min_count = 1;
            return;
        }
        // full: the key with the smallest count makes room
        if let Some(at) = self.smallest()
            && let (Some(slot), Some(held), Some(count)) = (
                self.slots.get_mut(at),
                self.tags.get_mut(at),
                self.counts.get_mut(at),
            )
        {
            *slot = Slot {
                over: *count,
                ..fresh
            };
            *count = count.saturating_add(1);
            *held = tag;
        }
    }

    fn smallest(&mut self) -> Option<usize> {
        let mut min = *self.counts.first()?;
        let mut best = 0;
        for (at, &count) in self.counts.iter().enumerate() {
            if count == self.min_count {
                return Some(at);
            }
            if count < min {
                best = at;
                min = count;
            }
        }
        self.min_count = min;
        Some(best)
    }

    /// Forgets every key; the slots stay allocated.
    pub(crate) fn clear(&mut self) {
        self.tags.clear();
        self.slots.clear();
        self.counts.clear();
        self.min_count = 0;
    }

    /// The keys held, in no order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = Entry<'_>> {
        self.slots
            .iter()
            .zip(&self.counts)
            .map(|(slot, &count)| Entry {
                key: slot.key.get(..usize::from(slot.len)).unwrap_or_default(),
                count,
                over: slot.over,
                extra: slot.extra,
            })
    }

    /// Bytes this table holds on the heap.
    pub(crate) const fn heap_bytes(&self) -> usize {
        let tags = self
            .tags
            .capacity()
            .saturating_add(self.counts.capacity())
            .saturating_mul(size_of::<u32>());
        tags.saturating_add(self.slots.capacity().saturating_mul(size_of::<Slot<K>>()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tag is a hash of 32 bits, so two keys can have the same one: each
    /// is still counted on its own.
    #[test]
    fn two_keys_with_one_tag_are_two_keys() {
        let mut table = Table::<16>::new(8, 7);
        // (found by trying: the seed keeps anyone outside from doing so)
        let (first, second) = (b"a114877.example", b"a130574.example");
        assert_eq!(table.tag(first), table.tag(second));
        for key in [&first[..], second, second, first, second] {
            table.add(key, 1);
        }
        let mut counts: Vec<_> = table
            .iter()
            .map(|entry| (entry.key, entry.count, entry.extra))
            .collect();
        counts.sort_by_key(|(_, count, _)| *count);
        assert_eq!(counts, [(&first[..], 2, 2), (&second[..], 3, 3)]);
    }
}
