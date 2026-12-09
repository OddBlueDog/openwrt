//! A validated index, and looking names up in it.

use crate::domain::{Domain, Suffixes};
use crate::exact::Exact;
use crate::format::{Header, MASKS_LEN, Masks, REST_LEN, Reader, SetWidth, checksum, place};
use crate::lists::{ListId, ListSet};
use crate::siphash::siphash13;
use crate::{IndexError, Walk};

/// An index file that passed every check: a view over its bytes.
///
/// Holding one is the proof that each section lies where the header says,
/// that every bucket, palette number and list set is in range, that the
/// buckets are sorted, and that the checksum matches. A lookup therefore
/// has nothing left to trust, and still reads through bounds-checked
/// accessors: there is no `unsafe` here to get wrong.
#[derive(Clone, Copy, Debug)]
pub struct Index<'a> {
    header: Header,
    buckets: &'a [u8],
    rests: &'a [u8],
    sets: &'a [u8],
    palette: &'a [u8],
    lists: &'a [u8],
    exact: Exact<'a>,
    checksum: u64,
}

impl<'a> Index<'a> {
    /// Checks `file` in full, in one pass over each section.
    ///
    /// # Errors
    ///
    /// [`IndexError`] names the first check that failed. A file that fails
    /// any of them must not be used.
    pub fn validate(file: &'a [u8]) -> Result<Self, IndexError> {
        let header = Header::decode(file)?;
        let layout = header
            .layout()
            .filter(|layout| layout.checksum.end == file.len());
        let layout = layout.ok_or(IndexError::Length)?;
        let section = |range| file.get(range).ok_or(IndexError::Length);

        let body = file
            .get(..layout.checksum.start)
            .ok_or(IndexError::Length)?;
        let stored = section(layout.checksum)?;
        if checksum(header.key, body) != *stored {
            return Err(IndexError::Checksum);
        }
        let index = Self {
            header,
            buckets: section(layout.buckets)?,
            rests: section(layout.rests)?,
            sets: section(layout.sets)?,
            palette: section(layout.palette)?,
            lists: section(layout.lists)?,
            exact: Exact::validate(section(layout.exact)?, header.lists)
                .map_err(IndexError::Exact)?,
            checksum: Reader { bytes: stored }.u64().ok_or(IndexError::Length)?,
        };
        index.check_buckets()?;
        index.check_sets()?;
        index.check_palette()?;
        index.check_lists()?;
        Ok(index)
    }

    /// The bucket table starts at 0, never steps back and ends at the
    /// number of entries; within each bucket the stored bits ascend
    /// strictly, so no key is there twice.
    fn check_buckets(&self) -> Result<(), IndexError> {
        let mut start = 0_usize;
        if self.bucket_edge(0) != Some(0) {
            return Err(IndexError::Buckets);
        }
        for bucket in 1..=self.bucket_count() {
            let end = self.bucket_edge(bucket).filter(|end| *end >= start);
            let end = end.ok_or(IndexError::Buckets)?;
            let (entries, _) = self
                .rests_of(start, end)
                .ok_or(IndexError::Buckets)?
                .as_chunks::<REST_LEN>();
            if !entries.is_sorted_by(|before, after| before < after) {
                return Err(IndexError::Order);
            }
            start = end;
        }
        let entries = usize::try_from(self.header.entries).ok();
        if entries == Some(start) {
            Ok(())
        } else {
            Err(IndexError::Buckets)
        }
    }

    /// Every entry's palette number is a member of the palette.
    fn check_sets(&self) -> Result<(), IndexError> {
        let palette = self.header.palette;
        let in_range = match self.header.set_width {
            SetWidth::One => self.sets.iter().all(|set| u32::from(*set) < palette),
            SetWidth::Two => {
                let (sets, _) = self.sets.as_chunks::<2>();
                sets.iter()
                    .all(|set| u32::from(u16::from_le_bytes(*set)) < palette)
            }
        };
        if in_range {
            Ok(())
        } else {
            Err(IndexError::Sets)
        }
    }

    /// No palette member names a list the index does not have.
    fn check_palette(&self) -> Result<(), IndexError> {
        let known = ListSet::first(self.header.lists);
        let (members, _) = self.palette.as_chunks::<MASKS_LEN>();
        let in_range = members.iter().all(|member| {
            Masks::decode(member)
                .is_some_and(|masks| masks.subtree.union(masks.host).is_subset_of(known))
        });
        if in_range {
            Ok(())
        } else {
            Err(IndexError::Palette)
        }
    }

    /// The `lists` section is exactly one non-empty UTF-8 name a list.
    fn check_lists(&self) -> Result<(), IndexError> {
        let mut rest = self.lists;
        for _ in 0..self.header.lists {
            let (name, after) = split_list_name(rest).ok_or(IndexError::Lists)?;
            if name.is_empty() || core::str::from_utf8(name).is_err() {
                return Err(IndexError::Lists);
            }
            rest = after;
        }
        if rest.is_empty() {
            Ok(())
        } else {
            Err(IndexError::Lists)
        }
    }

    /// The number of buckets.
    fn bucket_count(&self) -> usize {
        1_usize
            .checked_shl(u32::from(self.header.bucket_bits))
            .unwrap_or(0)
    }

    /// Entry `position` of the bucket table: where bucket `position`
    /// starts and the one before it ends.
    fn bucket_edge(&self, position: usize) -> Option<usize> {
        let at = position.checked_mul(4)?;
        let edge = self.buckets.get(at..)?.first_chunk::<4>()?;
        usize::try_from(u32::from_le_bytes(*edge)).ok()
    }

    /// The stored bits of entries `start` up to `end`.
    fn rests_of(&self, start: usize, end: usize) -> Option<&'a [u8]> {
        self.rests
            .get(start.checked_mul(REST_LEN)?..end.checked_mul(REST_LEN)?)
    }

    /// What the index holds for the name whose hash is `hash`, if it holds
    /// an entry for it: one read of the bucket table, one of a bucket.
    fn probe(&self, hash: u64) -> Option<Masks> {
        let (bucket, rest) = place(hash, self.header.bucket_bits);
        let bucket = usize::try_from(bucket).ok()?;
        let start = self.bucket_edge(bucket)?;
        let end = self.bucket_edge(bucket.checked_add(1)?)?;
        let (entries, _) = self.rests_of(start, end)?.as_chunks::<REST_LEN>();
        let entry = start.checked_add(entries.iter().position(|stored| *stored == rest)?)?;
        let set = match self.header.set_width {
            SetWidth::One => usize::from(*self.sets.get(entry)?),
            SetWidth::Two => {
                let at = entry.checked_mul(2)?;
                usize::from(u16::from_le_bytes(
                    *self.sets.get(at..)?.first_chunk::<2>()?,
                ))
            }
        };
        Masks::decode(self.palette.get(set.checked_mul(MASKS_LEN)?..)?)
    }

    /// The rules that block `domain`, walking down from its shortest
    /// suffix that can have one.
    ///
    /// The walk stops at the first suffix with no entry, since nothing at
    /// or under a name is listed unless the name has one. A name no list
    /// mentions is therefore settled by one probe.
    pub const fn hits<'d>(&self, domain: Domain<'d>) -> Hits<'a, 'd> {
        Hits {
            index: *self,
            whole: domain,
            suffixes: Some(domain.suffixes()),
            depth: 0,
            probes: 0,
        }
    }

    /// The exact-string table: the lists' exceptions, `$important` rules
    /// and allowlist names.
    pub const fn exact(&self) -> Exact<'a> {
        self.exact
    }

    /// The name the index gives list `list`, if it has that many.
    pub fn list_name(&self, list: ListId) -> Option<&'a str> {
        let mut rest = self.lists;
        if list.get() >= self.header.lists {
            return None;
        }
        for _ in 0..list.get() {
            (_, rest) = split_list_name(rest)?;
        }
        core::str::from_utf8(split_list_name(rest)?.0).ok()
    }

    /// The header, as it was read.
    pub const fn header(&self) -> &Header {
        &self.header
    }

    /// The file's checksum: what tells this index from any other build.
    pub const fn checksum(&self) -> u64 {
        self.checksum
    }
}

/// Splits one name, behind its length octet, off the front of the `lists`
/// section.
fn split_list_name(section: &[u8]) -> Option<(&[u8], &[u8])> {
    let (&len, rest) = section.split_first()?;
    rest.split_at_checked(usize::from(len))
}

/// One rule that blocks the name being looked up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit<'d> {
    /// The suffix of the name that the rule is on.
    pub suffix: Domain<'d>,
    /// The lists that have the rule.
    pub lists: ListSet,
}

/// The rules of an [`Index`] that block one name, shortest suffix first.
#[derive(Clone, Debug)]
pub struct Hits<'a, 'd> {
    index: Index<'a>,
    whole: Domain<'d>,
    /// `None` once the walk has ended.
    suffixes: Option<Suffixes<'d>>,
    /// Labels in the suffix last taken.
    depth: u8,
    probes: u32,
}

impl Hits<'_, '_> {
    /// How many entries the walk has looked for so far.
    pub const fn probes(&self) -> u32 {
        self.probes
    }
}

impl<'d> Iterator for Hits<'_, 'd> {
    type Item = Hit<'d>;

    fn next(&mut self) -> Option<Hit<'d>> {
        let header = self.index.header;
        loop {
            let suffix = self.suffixes.as_mut()?.next()?;
            self.depth = self.depth.saturating_add(1);
            // no rule is deeper than the deepest: nor is any entry
            if self.depth > header.deepest {
                self.suffixes = None;
                return None;
            }
            if self.depth == 1 && header.walk == Walk::FromTwoLabels {
                continue;
            }
            self.probes = self.probes.saturating_add(1);
            let Some(masks) = self.index.probe(siphash13(header.key, suffix.as_bytes())) else {
                self.suffixes = None;
                return None;
            };
            let lists = if suffix == self.whole {
                masks.subtree.union(masks.host)
            } else {
                masks.subtree
            };
            if !lists.is_empty() {
                return Some(Hit { suffix, lists });
            }
        }
    }
}
