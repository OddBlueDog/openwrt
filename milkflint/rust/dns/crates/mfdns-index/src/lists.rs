//! Which lists say something about a name: a bit a list.

/// The most lists one index can tell apart: a bit each in a 64-bit mask.
pub const MAX_LISTS: u8 = 64;

/// A list's number within one index: 0 to 63, in the order the index names
/// them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ListId(u8);

impl ListId {
    /// The list numbered `index`, if that is under [`MAX_LISTS`].
    pub const fn new(index: u8) -> Option<Self> {
        if index < MAX_LISTS {
            Some(Self(index))
        } else {
            None
        }
    }

    /// The list's number.
    pub const fn get(self) -> u8 {
        self.0
    }
}

/// A set of lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct ListSet(u64);

impl ListSet {
    /// No list.
    pub const EMPTY: Self = Self(0);

    /// The set whose bit `n` is set for list `n`.
    pub const fn from_bits(bits: u64) -> Self {
        Self(bits)
    }

    /// One bit a list.
    pub const fn bits(self) -> u64 {
        self.0
    }

    /// The set of `list` alone.
    pub fn only(list: ListId) -> Self {
        // a `ListId` is under 64, so the shift is always in range
        Self(1_u64.wrapping_shl(u32::from(list.0)))
    }

    /// The first `count` lists, 0 to `count - 1`: every list of an index
    /// that names `count` of them.
    pub fn first(count: u8) -> Self {
        1_u64
            .checked_shl(u32::from(count))
            .map_or(Self(u64::MAX), |bit| Self(bit.wrapping_sub(1)))
    }

    /// True for the set of no list.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// True if `list` is in the set.
    pub fn contains(self, list: ListId) -> bool {
        self.0 & Self::only(list).0 != 0
    }

    /// True if every list of this set is in `other`.
    pub const fn is_subset_of(self, other: Self) -> bool {
        self.0 & !other.0 == 0
    }

    /// The lists in either set.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// The lists of this set that are not in `other`.
    #[must_use]
    pub const fn minus(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// The lists in both sets.
    #[must_use]
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// The lists of the set, lowest number first.
    pub const fn iter(self) -> Lists {
        Lists { left: self.0 }
    }
}

impl IntoIterator for ListSet {
    type Item = ListId;
    type IntoIter = Lists;

    fn into_iter(self) -> Lists {
        self.iter()
    }
}

/// The lists of a [`ListSet`], lowest number first.
#[derive(Clone, Debug)]
pub struct Lists {
    left: u64,
}

impl Iterator for Lists {
    type Item = ListId;

    fn next(&mut self) -> Option<ListId> {
        // the lowest set bit is under 64, or there is none
        let lowest = u8::try_from(self.left.trailing_zeros())
            .ok()
            .and_then(ListId::new)?;
        self.left &= !ListSet::only(lowest).0;
        Some(lowest)
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;

    fn id(index: u8) -> ListId {
        ListId::new(index).unwrap()
    }

    fn numbers(set: ListSet) -> Vec<u8> {
        set.iter().map(ListId::get).collect()
    }

    #[test]
    fn a_list_number_is_under_64() {
        assert_eq!(ListId::new(0).map(ListId::get), Some(0));
        assert_eq!(ListId::new(63).map(ListId::get), Some(63));
        assert_eq!(ListId::new(64), None);
        assert_eq!(ListId::new(255), None);
        assert!(id(3) < id(4));
    }

    #[test]
    fn one_bit_a_list() {
        assert_eq!(ListSet::only(id(0)).bits(), 1);
        assert_eq!(ListSet::only(id(5)).bits(), 0b10_0000);
        assert_eq!(ListSet::only(id(63)).bits(), 1 << 63);
        assert_eq!(ListSet::from_bits(0b101).bits(), 0b101);
        assert_eq!(ListSet::default(), ListSet::EMPTY);
        assert!(ListSet::EMPTY.is_empty());
        assert!(!ListSet::only(id(63)).is_empty());
    }

    #[test]
    fn the_first_lists_of_an_index() {
        assert_eq!(ListSet::first(0), ListSet::EMPTY);
        assert_eq!(ListSet::first(1).bits(), 1);
        assert_eq!(ListSet::first(3).bits(), 0b111);
        assert_eq!(ListSet::first(63).bits(), u64::MAX >> 1);
        assert_eq!(ListSet::first(64).bits(), u64::MAX);
        assert_eq!(ListSet::first(200).bits(), u64::MAX);
    }

    #[test]
    fn set_arithmetic() {
        let low = ListSet::from_bits(0b0011);
        let mid = ListSet::from_bits(0b0110);
        assert_eq!(low.union(mid).bits(), 0b0111);
        assert_eq!(low.minus(mid).bits(), 0b0001);
        assert_eq!(mid.minus(low).bits(), 0b0100);
        assert_eq!(low.minus(low), ListSet::EMPTY);
        assert_eq!(low.intersection(mid).bits(), 0b0010);
        assert!(low.contains(id(0)) && low.contains(id(1)) && !low.contains(id(2)));
        assert!(low.is_subset_of(ListSet::first(2)));
        assert!(!low.is_subset_of(ListSet::first(1)));
        assert!(!mid.is_subset_of(low));
        assert!(ListSet::EMPTY.is_subset_of(ListSet::EMPTY));
    }

    #[test]
    fn lists_come_out_lowest_first() {
        assert_eq!(numbers(ListSet::EMPTY), Vec::<u8>::new());
        assert_eq!(numbers(ListSet::from_bits(0b1010_0001)), [0, 5, 7]);
        assert_eq!(numbers(ListSet::from_bits(1 << 63 | 1)), [0, 63]);
        assert_eq!(numbers(ListSet::first(64)).len(), 64);
        let through_into_iter: Vec<u8> = ListSet::first(3).into_iter().map(ListId::get).collect();
        assert_eq!(through_into_iter, [0, 1, 2]);
    }
}
