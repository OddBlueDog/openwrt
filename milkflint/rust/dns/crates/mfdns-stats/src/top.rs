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
    count: u32,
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
        let (kept, len) = Self::fit(key);
        let Some(text) = kept.get(..usize::from(len)) else {
            return;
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
                && slot.len == len
                && slot.key == kept
            {
                slot.count = slot.count.saturating_add(1);
                slot.extra = slot.extra.saturating_add(extra);
                return;
            }
            from = at.saturating_add(1);
        }
        let fresh = Slot {
            key: kept,
            len,
            count: 1,
            over: 0,
            extra,
        };
        if self.slots.len() < self.capacity {
            self.tags.push(tag);
            self.slots.push(fresh);
            return;
        }
        // full: the key with the smallest count makes room
        let smallest = self
            .slots
            .iter()
            .enumerate()
            .min_by_key(|(_, slot)| slot.count)
            .map(|(at, _)| at);
        if let Some(at) = smallest
            && let (Some(slot), Some(held)) = (self.slots.get_mut(at), self.tags.get_mut(at))
        {
            let floor = slot.count;
            *slot = Slot {
                count: floor.saturating_add(1),
                over: floor,
                ..fresh
            };
            *held = tag;
        }
    }

    /// Forgets every key; the slots stay allocated.
    pub(crate) fn clear(&mut self) {
        self.tags.clear();
        self.slots.clear();
    }

    /// The keys held, in no order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = Entry<'_>> {
        self.slots.iter().map(|slot| Entry {
            key: slot.key.get(..usize::from(slot.len)).unwrap_or_default(),
            count: slot.count,
            over: slot.over,
            extra: slot.extra,
        })
    }

    /// Bytes this table holds on the heap.
    pub(crate) const fn heap_bytes(&self) -> usize {
        let tags = self.tags.capacity().saturating_mul(size_of::<u32>());
        tags.saturating_add(self.slots.capacity().saturating_mul(size_of::<Slot<K>>()))
    }
}
