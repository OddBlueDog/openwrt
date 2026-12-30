//! The lookups that were passed to the resolver and wait for its answer.
//!
//! A table of a fixed number of slots, all allocated at the start. Each
//! waiting lookup holds one, and the ID it is passed on under is the
//! slot's number with the slot's generation above it, so an answer finds
//! its lookup without a search and an answer to a lookup long gone finds
//! nothing. The slots in use are linked in the order they were taken,
//! which is the order their deadlines fall in: the next one to expire is
//! always the first.

use alloc::vec;
use alloc::vec::Vec;
use core::time::Duration;

use mfdns_policy::{Rewrite, Screen};
use mfdns_stats::Outcome;
use mfdns_wire::Echo;

use crate::{ANSWER_WAIT, Peer};

/// How many lookups may wait at once.
pub const IN_FLIGHT: usize = 1024;

/// The longest question: a name of 255 octets, a type and a class.
const QUESTION_MAX: usize = 259;

/// The bits of an ID that are the slot's number.
const SLOT_BITS: u32 = 10;
const SLOT_MASK: u16 = 0x03FF;
/// The six bits of a slot's generation: 64 of them before they come round.
const GENERATION_MASK: u8 = 0x3F;

/// No slot: the end of a chain.
const NONE: u16 = 0;

/// Links are one-based. The wire ID and the free list remain zero-based.
fn offset(link: u16) -> usize {
    usize::from(link.wrapping_sub(1))
}

/// What is kept of a lookup while it waits.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Lookup {
    /// The port it came in on, which is also where its answer comes back.
    pub(crate) listener: u8,
    /// Who asked, and how to answer them.
    pub(crate) peer: Peer,
    /// The asker's own ID.
    pub(crate) id: u16,
    /// What an answer made here repeats of the query.
    pub(crate) echo: Echo,
    /// The record type asked for.
    pub(crate) kind: u16,
    /// Whether the answer's CNAME targets are to be checked.
    pub(crate) screen: Screen,
    /// The name asked for in place of its own, if one was.
    pub(crate) rewrite: Option<Rewrite>,
    /// What the rules said when it was passed on, and by which lists.
    pub(crate) outcome: Outcome,
    pub(crate) lists: u64,
    /// Nanoseconds since process start. One word covers over 580 years
    /// without rounding the answer deadline or the latency histogram.
    pub(crate) started_nanos: u64,
}

impl Lookup {
    pub(crate) const fn started(&self) -> Duration {
        Duration::from_nanos(self.started_nanos)
    }

    pub(crate) const fn deadline(&self) -> Duration {
        self.started().saturating_add(ANSWER_WAIT)
    }
}

#[derive(Clone, Copy)]
struct Slot {
    /// The lookup waiting here, if one is.
    lookup: Option<Lookup>,
    generation: u8,
    question_len: u16,
    /// The slots taken before and after this one, while it is in use.
    before: u16,
    after: u16,
}

/// The table of waiting lookups.
pub(crate) struct Waiting {
    slots: Vec<Slot>,
    /// Each slot's question, in a block of its own: untouched, and so
    /// never resident, for slots that are never used.
    questions: Vec<u8>,
    /// The slots not in use.
    free: Vec<u16>,
    /// The slot that has waited longest, and the one taken last.
    first: u16,
    last: u16,
    len: usize,
}

impl Waiting {
    pub(crate) fn new() -> Self {
        let slots = u16::try_from(IN_FLIGHT).unwrap_or(SLOT_MASK);
        Self {
            // Reserve once but touch slots only on first use. A vector
            // filled with None need not have an all-zero representation.
            slots: Vec::with_capacity(IN_FLIGHT),
            questions: vec![0; IN_FLIGHT.saturating_mul(QUESTION_MAX)],
            // the lowest numbers go out first: a quiet router touches few slots
            free: (0..slots).rev().collect(),
            first: NONE,
            last: NONE,
            len: 0,
        }
    }

    /// How many lookups are waiting.
    pub(crate) const fn len(&self) -> usize {
        self.len
    }

    /// How many of them are `device`'s.
    pub(crate) fn of_device(&self, device: &[u8; 16]) -> usize {
        let mut count = 0_usize;
        let mut at = self.first;
        while let Some(slot) = self.slots.get(offset(at)) {
            if slot
                .lookup
                .is_some_and(|lookup| lookup.peer.device == *device)
            {
                count = count.saturating_add(1);
            }
            at = slot.after;
        }
        count
    }

    fn question_range(index: u16) -> core::ops::Range<usize> {
        let start = usize::from(index).saturating_mul(QUESTION_MAX);
        start..start.saturating_add(QUESTION_MAX)
    }

    /// Takes a slot for `lookup` and its `question`, and returns the ID to
    /// pass the query on under. `None` when every slot is taken, or the
    /// question is longer than a question can be.
    pub(crate) fn add(&mut self, lookup: Lookup, question: &[u8]) -> Option<u16> {
        let question_len = u16::try_from(question.len())
            .ok()
            .filter(|_| question.len() <= QUESTION_MAX)?;
        let index = self.free.pop()?;
        let to = self
            .questions
            .get_mut(Self::question_range(index))?
            .get_mut(..question.len())?;
        to.copy_from_slice(question);
        let link = index.checked_add(1)?;
        // The free list hands out new slots in increasing order.
        if usize::from(index) == self.slots.len() {
            self.slots.push(Slot {
                lookup: None,
                generation: 0,
                question_len: 0,
                before: NONE,
                after: NONE,
            });
        }
        let before = self.last;
        let slot = self.slots.get_mut(usize::from(index))?;
        *slot = Slot {
            lookup: Some(lookup),
            generation: slot.generation,
            question_len,
            before,
            after: NONE,
        };
        let id = u16::from(slot.generation).checked_shl(SLOT_BITS)? | index;
        match self.slots.get_mut(offset(before)) {
            Some(previous) => previous.after = link,
            None => self.first = link,
        }
        self.last = link;
        self.len = self.len.saturating_add(1);
        Some(id)
    }

    /// The lookup that was passed on under `id` on `listener`, with its
    /// slot's number and its question: none if that slot is free, has been
    /// used again since, or belongs to another listener.
    pub(crate) fn find(&self, id: u16, listener: u8) -> Option<(u16, Lookup, &[u8])> {
        let index = id & SLOT_MASK;
        let slot = self.slots.get(usize::from(index))?;
        let lookup = slot.lookup.filter(|lookup| lookup.listener == listener)?;
        if u16::from(slot.generation) != id.checked_shr(SLOT_BITS)? {
            return None;
        }
        let question = self
            .questions
            .get(Self::question_range(index))?
            .get(..usize::from(slot.question_len))?;
        Some((index, lookup, question))
    }

    /// The lookup that has waited longest, with its slot's number and its
    /// question.
    pub(crate) fn oldest(&self) -> Option<(u16, &Lookup, &[u8])> {
        let index = self.first.checked_sub(1)?;
        let slot = self.slots.get(usize::from(index))?;
        let question = self
            .questions
            .get(Self::question_range(index))?
            .get(..usize::from(slot.question_len))?;
        Some((index, slot.lookup.as_ref()?, question))
    }

    /// Frees slot `index`: its lookup is answered or given up on.
    pub(crate) fn remove(&mut self, index: u16) {
        let Some(slot) = self
            .slots
            .get_mut(usize::from(index))
            .filter(|slot| slot.lookup.is_some())
        else {
            return;
        };
        let (before, after) = (slot.before, slot.after);
        slot.lookup = None;
        // an answer to this lookup that comes late finds another generation
        slot.generation = slot.generation.wrapping_add(1) & GENERATION_MASK;
        match self.slots.get_mut(offset(before)) {
            Some(previous) => previous.after = after,
            None => self.first = after,
        }
        match self.slots.get_mut(offset(after)) {
            Some(next) => next.before = before,
            None => self.last = before,
        }
        self.free.push(index);
        self.len = self.len.saturating_sub(1);
    }

    /// Bytes this table holds on the heap.
    pub(crate) const fn heap_bytes(&self) -> usize {
        self.slots
            .capacity()
            .saturating_mul(size_of::<Slot>())
            .saturating_add(self.questions.capacity())
            .saturating_add(self.free.capacity().saturating_mul(size_of::<u16>()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_slots_have_capacity_but_no_initialized_records() {
        let waiting = Waiting::new();
        assert_eq!(waiting.slots.len(), 0);
        assert!(waiting.slots.capacity() >= IN_FLIGHT);
        assert!(size_of::<Slot>() <= 88);
        assert!(waiting.oldest().is_none());
    }
}
