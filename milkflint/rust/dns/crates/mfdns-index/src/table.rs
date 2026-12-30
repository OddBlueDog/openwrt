//! A validated index, and looking names up in it.

use crate::domain::{Domain, Suffixes};
use crate::exact::{Bounds, Exact};
use crate::format::{HEADER_LEN, Header, MASKS_LEN, Masks, REST_LEN, Reader, SetWidth, place};
use crate::lists::{ListId, ListSet};
use crate::siphash::{SipHasher13, siphash13};
use crate::{IndexError, Walk};

const PIECE: usize = 64 * 1024;

const fn packed([b0, b1, b2, b3, b4]: [u8; REST_LEN]) -> u64 {
    u64::from_be_bytes([0, 0, 0, b0, b1, b2, b3, b4])
}

/// Check 16 nibbles, 8 bytes or 4 little-endian pairs per word. Adding
/// (radix - palette) to a number carries out of its field exactly when
/// the number is out of range. In a valid word no carry can cross a
/// boundary. In an invalid one the first such carry already rejects it.
fn sets_in_range(bytes: &[u8], width: SetWidth, palette: u32) -> bool {
    let radix = width.palette_max();
    if palette == radix || bytes.is_empty() {
        return true;
    }
    if palette == 0 {
        return false;
    }
    // One low bit in each field, then its high bit and the addend.
    let ones = u64::MAX
        .checked_div(u64::from(radix.saturating_sub(1)))
        .unwrap_or(0);
    let high = ones.wrapping_mul(u64::from(radix / 2));
    let add = ones.wrapping_mul(u64::from(radix.saturating_sub(palette)));
    let valid = |word: &[u8; 8]| {
        let x = u64::from_le_bytes(*word);
        let sum = x.wrapping_add(add);
        // A bit carries if both inputs are set, or one is set and
        // the result bit is clear (a carry arrived from below).
        let carries = (x & add) | ((x | add) & !sum);
        carries & high == 0
    };
    let (words, tail) = bytes.as_chunks::<8>();
    let mut last = [0; 8];
    for (slot, byte) in last.iter_mut().zip(tail) {
        *slot = *byte;
    }
    words.iter().all(valid) && valid(&last)
}

/// An immutable backing store and the result of validating it. Owning
/// the storage here lets a candidate replace an active mapping without
/// self-references or another validation of either file.
#[derive(Debug)]
pub struct Validated<B> {
    storage: B,
    checksum: u64,
    bounds: Bounds,
}

impl<B: AsRef<[u8]>> Validated<B> {
    /// Check the whole file once. The storage must always expose the same bytes.
    ///
    /// # Errors
    /// The same [`IndexError`] as [`Index::validate`].
    pub fn new(storage: B) -> Result<Self, IndexError> {
        let index = Index::validate(storage.as_ref())?;
        Ok(Self {
            checksum: index.checksum,
            bounds: index.exact.bounds(),
            storage,
        })
    }

    /// The validated trailer, for matching a load request.
    pub const fn checksum(&self) -> u64 {
        self.checksum
    }

    /// Borrow the sections using only the fixed-size header and directory.
    ///
    /// # Errors
    /// [`IndexError`] if the backing store no longer exposes the same layout.
    pub fn view(&self) -> Result<Index<'_>, IndexError> {
        let (mut index, exact) = Index::sections(self.storage.as_ref())?;
        if index.checksum != self.checksum {
            return Err(IndexError::Checksum);
        }
        index.exact =
            Exact::view(exact, index.header.lists, self.bounds).map_err(IndexError::Exact)?;
        Ok(index)
    }
}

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
        let (mut index, exact) = Self::sections(file)?;
        let header = index.header;
        // Keep the large sections hot while checking them. Finish hashing
        // even a bad section: damage takes precedence over structural errors.
        let mut hash = SipHasher13::new(header.key);
        hash.update(file.get(..HEADER_LEN).ok_or(IndexError::Short)?);
        hash.update(index.buckets);
        let buckets = index.check_buckets(&mut hash);
        let sets = index.check_sets(&mut hash);
        hash.update(index.palette);
        let palette = index.check_palette();
        hash.update(index.lists);
        let lists = index.check_lists();
        hash.update(exact);
        if hash.finish() != index.checksum {
            return Err(IndexError::Checksum);
        }
        // Keep the original error order for correctly sealed but malformed files.
        let mut reachable = true;
        index.exact = Exact::validate_with(exact, header.lists, |domain| {
            reachable = reachable && index.reaches(domain);
        })
        .map_err(IndexError::Exact)?;
        buckets?;
        sets?;
        palette?;
        lists?;
        if !reachable {
            return Err(IndexError::Sets);
        }
        let exact_count = u32::try_from(index.exact.len()).unwrap_or(u32::MAX);
        if header.rules > header.entries.saturating_add(exact_count) {
            return Err(IndexError::Header);
        }
        Ok(index)
    }

    fn sections(file: &'a [u8]) -> Result<(Self, &'a [u8]), IndexError> {
        let header = Header::decode(file)?;
        let layout = header
            .layout()
            .filter(|layout| layout.checksum.end == file.len());
        let layout = layout.ok_or(IndexError::Length)?;
        let section = |range| file.get(range).ok_or(IndexError::Length);

        let stored = section(layout.checksum)?;
        let index = Self {
            header,
            buckets: section(layout.buckets)?,
            rests: section(layout.rests)?,
            sets: section(layout.sets)?,
            palette: section(layout.palette)?,
            lists: section(layout.lists)?,
            exact: Exact::EMPTY,
            checksum: Reader { bytes: stored }.u64().ok_or(IndexError::Length)?,
        };
        Ok((index, section(layout.exact)?))
    }

    /// The bucket table starts at 0, never steps back and ends at the
    /// number of entries; within each bucket the stored bits ascend
    /// strictly, so no key is there twice.
    fn check_buckets(&self, hash: &mut SipHasher13) -> Result<(), IndexError> {
        let mut remaining = self.rests;
        let mut checked = || {
            let (edges, _) = self.buckets.as_chunks::<4>();
            let (first, edges) = edges.split_first().ok_or(IndexError::Buckets)?;
            if *first != [0; 4] {
                return Err(IndexError::Buckets);
            }
            let (entries, _) = self.rests.as_chunks::<REST_LEN>();
            let mut start = 0;
            let mut hashed = 0;
            for &edge in edges {
                let end =
                    usize::try_from(u32::from_le_bytes(edge)).map_err(|_| IndexError::Buckets)?;
                let bucket = entries.get(start..end).ok_or(IndexError::Buckets)?;
                while end > hashed {
                    let size = PIECE.min(remaining.len());
                    let (piece, rest) = remaining
                        .split_at_checked(size)
                        .ok_or(IndexError::Buckets)?;
                    hash.update(piece);
                    remaining = rest;
                    hashed = self.rests.len().saturating_sub(rest.len()) / REST_LEN;
                }
                if !bucket
                    .iter()
                    .copied()
                    .map(packed)
                    .is_sorted_by(|before, after| before < after)
                {
                    return Err(IndexError::Order);
                }
                start = end;
            }
            if start != entries.len() {
                return Err(IndexError::Buckets);
            }
            Ok(())
        };
        let result = checked();
        hash.update(remaining);
        result
    }

    /// Every entry's palette number is a member of the palette. A spare
    /// high nibble is always zero, even when every number would be valid.
    fn check_sets(&self, hash: &mut SipHasher13) -> Result<(), IndexError> {
        let palette = self.header.palette;
        let mut valid = true;
        for bytes in self.sets.chunks(PIECE) {
            hash.update(bytes);
            valid &= sets_in_range(bytes, self.header.set_width, palette);
        }
        if self.header.set_width == SetWidth::Half && self.header.entries % 2 == 1 {
            valid &= self.sets.last().is_some_and(|byte| byte & 0xf0 == 0);
        }
        if valid { Ok(()) } else { Err(IndexError::Sets) }
    }

    /// No palette member names a list the index does not have.
    fn check_palette(&self) -> Result<(), IndexError> {
        let known = ListSet::first(self.header.lists);
        let (members, _) = self.palette.as_chunks::<MASKS_LEN>();
        let in_range = members.iter().all(|member| {
            Masks::decode(member)
                .is_some_and(|masks| masks.descendants.union(masks.host).is_subset_of(known))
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

    /// The stored bits of entries `start` up to `end`.
    fn rests_of(&self, start: usize, end: usize) -> Option<&'a [u8]> {
        self.rests
            .get(start.checked_mul(REST_LEN)?..end.checked_mul(REST_LEN)?)
    }

    /// What the index holds for the name whose hash is `hash`, if it holds
    /// an entry for it: one read of the bucket table, one of a bucket.
    fn set_number(&self, hash: u64) -> Option<usize> {
        let (bucket, rest) = place(hash, self.header.bucket_bits);
        let offset = usize::try_from(bucket).ok()?.checked_mul(4)?;
        let [a0, a1, a2, a3, b0, b1, b2, b3] = *self.buckets.get(offset..)?.first_chunk::<8>()?;
        let start = usize::try_from(u32::from_le_bytes([a0, a1, a2, a3])).ok()?;
        let end = usize::try_from(u32::from_le_bytes([b0, b1, b2, b3])).ok()?;
        let (entries, _) = self.rests_of(start, end)?.as_chunks::<REST_LEN>();
        let target = packed(rest);
        let found = entries
            .binary_search_by_key(&target, |stored| packed(*stored))
            .ok()?;
        let entry = start.checked_add(found)?;
        let set = match self.header.set_width {
            SetWidth::Half => usize::from((self.sets.get(entry / 2)? >> ((entry & 1) << 2)) & 15),
            SetWidth::One => usize::from(*self.sets.get(entry)?),
            SetWidth::Two => {
                let at = entry.checked_mul(2)?;
                usize::from(u16::from_le_bytes(
                    *self.sets.get(at..)?.first_chunk::<2>()?,
                ))
            }
        };
        Some(set)
    }

    fn probe(&self, hash: u64) -> Option<(Masks, bool)> {
        let set = self.set_number(hash)?;
        let masks = Masks::decode(self.palette.get(set.checked_mul(MASKS_LEN)?..)?)?;
        Some((masks, u32::try_from(set).ok()? >= self.header.exact_split))
    }

    /// Validation must also reject a correctly sealed index whose
    /// markers would make the lookup skip a real exception. Check the
    /// entire path, not just the last hash or a marker on a parent.
    fn reaches(&self, domain: Domain<'_>) -> bool {
        let skip = usize::from(self.header.walk == Walk::FromTwoLabels);
        for (depth, suffix) in domain.suffixes().enumerate().skip(skip) {
            if depth >= usize::from(self.header.deepest) {
                return false;
            }
            let Some(number) = self.set_number(siphash13(self.header.key, suffix.as_bytes()))
            else {
                return false;
            };
            if suffix == domain {
                return u32::try_from(number).is_ok_and(|n| n >= self.header.exact_split);
            }
        }
        false
    }

    /// The rules that block `domain`, walking down from its shortest
    /// suffix that can have one.
    ///
    /// The walk stops at the first suffix with no entry, since nothing at
    /// or under a name is listed unless the name has one. A name no list
    /// mentions is therefore settled by one probe.
    pub const fn hits<'d>(&self, domain: Domain<'d>) -> Hits<'_, 'd> {
        Hits {
            index: self,
            whole: domain,
            suffixes: Some(domain.suffixes()),
            depth: 0,
            probes: 0,
            saw_exact: false,
        }
    }

    /// Exceptions, `$important` rules, type-restricted rules and allowlist
    /// names, all matched by their full text.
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
    /// Those of them that block both the suffix itself and everything
    /// under it.
    pub subtree: ListSet,
}

/// The rules of an [`Index`] that block one name, shortest suffix first.
#[derive(Clone, Debug)]
pub struct Hits<'a, 'd> {
    index: &'a Index<'a>,
    whole: Domain<'d>,
    /// `None` once the walk has ended.
    suffixes: Option<Suffixes<'d>>,
    /// Labels in the suffix last taken.
    depth: u8,
    probes: u32,
    saw_exact: bool,
}

impl Hits<'_, '_> {
    /// Whether a suffix probed so far may have exact rules. Only a
    /// string match can confirm them. On a negative result the walk must
    /// reach the end before ruling out a more specific exception.
    pub const fn saw_exact(&self) -> bool {
        self.saw_exact
    }

    /// Finish looking for exact markers, including ones below a first
    /// ordinary hit. With no marked entries there is no need to continue.
    pub fn may_have_exact(mut self) -> bool {
        if self.index.header.exact_split == self.index.header.palette {
            return false;
        }
        while !self.saw_exact && self.next().is_some() {}
        self.saw_exact
    }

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
            let Some((masks, exact)) = self.index.probe(siphash13(header.key, suffix.as_bytes()))
            else {
                self.suffixes = None;
                return None;
            };
            self.saw_exact |= exact;
            let lists = if suffix == self.whole {
                masks.host
            } else {
                masks.descendants
            };
            if !lists.is_empty() {
                return Some(Hit {
                    suffix,
                    lists,
                    subtree: masks.host.intersection(masks.descendants),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn the_first_out_of_range_field_is_detected_in_every_position() {
        for (width, limit, fields) in [
            (SetWidth::Half, 13_u32, 16),
            (SetWidth::One, 243, 8),
            (SetWidth::Two, 513, 4),
        ] {
            let radix = width.palette_max();
            let ones = u64::MAX
                .checked_div(u64::from(radix.saturating_sub(1)))
                .unwrap();
            let good = u64::from(limit.saturating_sub(1)).wrapping_mul(ones);
            assert!(sets_in_range(&good.to_le_bytes(), width, limit));
            for i in 0_u32..fields {
                let invalid = good.wrapping_add(1_u64 << i.saturating_mul(radix.trailing_zeros()));
                assert!(
                    !sets_in_range(&invalid.to_le_bytes(), width, limit),
                    "{width:?} {i}"
                );
            }
        }
    }

    proptest! {
        #[test]
        fn parallel_bounds_agree_with_each_number_in_isolation(
            input in proptest::collection::vec(any::<u8>(),0..80),
            limit in any::<u16>(),
        ) {
            let limit = u32::from(limit);
            for width in [SetWidth::Half,SetWidth::One,SetWidth::Two] {
                let palette = limit.checked_rem(width.palette_max().saturating_add(1)).unwrap();
                let bytes = if width == SetWidth::Two {
                    input.as_chunks::<2>().0.as_flattened()
                } else { input.as_slice() };
                let reference = match width {
                    SetWidth::Half => bytes.iter().all(|b| u32::from(b&15)<palette && u32::from(b>>4)<palette),
                    SetWidth::One => bytes.iter().all(|b| u32::from(*b)<palette),
                    SetWidth::Two => bytes.as_chunks::<2>().0.iter().all(|b| u32::from(u16::from_le_bytes(*b))<palette),
                };
                prop_assert_eq!(sets_in_range(bytes,width,palette),reference);
            }
        }
    }
}
