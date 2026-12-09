//! Exact-string tables: what is said about names that must be matched as
//! the strings they are, never as hashes.
//!
//! A hash can lie, and the index is built so that its lie can only block.
//! Anything that lets a name through, or
//! that the user wrote, is therefore kept here as text. A list's
//! exceptions and `$important` rules, the names of lists added as
//! allowlists, and the user's own rules are all tables of this one form.
//!
//! ```text
//! count    4 B       the number of records
//! ends     4 B each  where each record ends, counted from the first one
//! records  each: 1 B tag (kind and scope), 8 B list set, then the name
//! ```
//!
//! Records ascend strictly by name and then tag, so a name is found by
//! binary search and a table has one encoding.

use core::fmt;

use crate::domain::{Domain, DomainError, Suffixes};
use crate::format::Reader;
use crate::lists::ListSet;

/// A record's octets before its name: the tag and the list set.
const FIXED: usize = 9;

/// What a record says about its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// Blocked.
    Block,
    /// Allowed, whatever blocks it at a lower rank.
    Allow,
    /// A blocklist's own exception: that list does not block the name.
    Exception,
    /// A blocklist's `$important` rule: its block stands over that list's
    /// exceptions.
    Important,
    /// A blocklist's `$important` exception: it stands over that list's
    /// `$important` rules too.
    ImportantException,
}

impl Kind {
    const fn code(self) -> u8 {
        match self {
            Self::Block => 0,
            Self::Allow => 1,
            Self::Exception => 2,
            Self::Important => 3,
            Self::ImportantException => 4,
        }
    }

    const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Block),
            1 => Some(Self::Allow),
            2 => Some(Self::Exception),
            3 => Some(Self::Important),
            4 => Some(Self::ImportantException),
            _ => None,
        }
    }
}

/// How much of the tree under its name a record covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Scope {
    /// The name and everything under it.
    Subtree,
    /// The name itself and nothing under it.
    Host,
}

/// One line of a table: for one name, what is said and by which lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Record<'a> {
    /// The name.
    pub domain: Domain<'a>,
    /// What is said about it.
    pub kind: Kind,
    /// Whether that covers the names under it.
    pub scope: Scope,
    /// The lists that say so. Empty in a table of the user's own rules.
    pub lists: ListSet,
}

impl<'a> Record<'a> {
    /// The tag octet: the kind above the scope's one bit.
    const fn tag(&self) -> u8 {
        let scope = match self.scope {
            Scope::Subtree => 0,
            Scope::Host => 1,
        };
        self.kind.code().wrapping_shl(1) | scope
    }

    /// Reads a record from exactly its own octets, for an index that names
    /// `lists` lists.
    fn decode(bytes: &'a [u8], lists: u8) -> Result<Self, ExactError> {
        let mut reader = Reader { bytes };
        let [tag] = reader.take::<1>().ok_or(ExactError::Ends)?;
        let set = ListSet::from_bits(reader.u64().ok_or(ExactError::Ends)?);
        let kind = Kind::from_code(tag.wrapping_shr(1)).ok_or(ExactError::Tag)?;
        let scope = if tag & 1 == 0 {
            Scope::Subtree
        } else {
            Scope::Host
        };
        if !set.is_subset_of(ListSet::first(lists)) {
            return Err(ExactError::Lists);
        }
        let domain = Domain::new(reader.bytes).map_err(ExactError::Name)?;
        Ok(Self {
            domain,
            kind,
            scope,
            lists: set,
        })
    }

    /// True if this record sorts strictly before `other` in a table: by
    /// name, then by tag. The list set is not part of the order.
    fn sorts_before(&self, other: &Self) -> bool {
        (self.domain, self.tag()) < (other.domain, other.tag())
    }
}

/// Why bytes are not an exact-string table, or records cannot be written
/// as one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExactError {
    /// The bytes end before the count or the list of ends does; or, when
    /// writing, the buffer is smaller than the table.
    Short,
    /// The ends do not cut the records' bytes into records: one is not
    /// past the one before by at least a record's fixed part, or the last
    /// is not the end of the bytes.
    Ends,
    /// A tag that names no kind.
    Tag,
    /// A record names a list the index does not have.
    Lists,
    /// A record's name is not in key form.
    Name(DomainError),
    /// The records do not ascend strictly by name and tag.
    Order,
}

impl fmt::Display for ExactError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Short => f.write_str("too short for an exact-string table"),
            Self::Ends => f.write_str("the records' ends do not match the records"),
            Self::Tag => f.write_str("a record of an unknown kind"),
            Self::Lists => f.write_str("a record naming a list the index does not have"),
            Self::Name(error) => write!(f, "a record's name: {error}"),
            Self::Order => f.write_str("records out of order"),
        }
    }
}

impl core::error::Error for ExactError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Name(error) => Some(error),
            Self::Short | Self::Ends | Self::Tag | Self::Lists | Self::Order => None,
        }
    }
}

/// A validated exact-string table over borrowed bytes.
#[derive(Clone, Copy, Debug)]
pub struct Exact<'a> {
    /// Each record's end, 4 octets each.
    ends: &'a [u8],
    records: &'a [u8],
    /// Lists the index names: every record's set is within them.
    lists: u8,
}

impl<'a> Exact<'a> {
    /// The table of no records.
    pub const EMPTY: Self = Self {
        ends: &[],
        records: &[],
        lists: 0,
    };

    /// Checks that `bytes` are a table for an index that names `lists`
    /// lists: every record whole, known, within the lists, in key form and
    /// in order, and nothing after the last.
    ///
    /// # Errors
    ///
    /// [`ExactError`] says which of those does not hold.
    pub fn validate(bytes: &'a [u8], lists: u8) -> Result<Self, ExactError> {
        let mut reader = Reader { bytes };
        let count = reader.u32().and_then(|count| usize::try_from(count).ok());
        let (ends, records) = count
            .and_then(|count| count.checked_mul(4))
            .and_then(|len| reader.bytes.split_at_checked(len))
            .ok_or(ExactError::Short)?;
        let table = Self {
            ends,
            records,
            lists,
        };
        let mut start = 0_usize;
        let mut previous: Option<Record<'a>> = None;
        for index in 0..table.len() {
            let end = table.end(index).ok_or(ExactError::Ends)?;
            let own = records.get(start..end).ok_or(ExactError::Ends)?;
            let record = Record::decode(own, lists)?;
            if previous.is_some_and(|before| !before.sorts_before(&record)) {
                return Err(ExactError::Order);
            }
            previous = Some(record);
            start = end;
        }
        if start == records.len() {
            Ok(table)
        } else {
            Err(ExactError::Ends)
        }
    }

    /// The length of the table that [`Exact::encode`] writes for `records`.
    pub fn encoded_len(records: &[Record<'_>]) -> usize {
        let names: usize = records
            .iter()
            .map(|record| record.domain.as_bytes().len())
            .sum();
        // a count, then an end and a fixed part for each record
        records
            .len()
            .saturating_mul(4 + FIXED)
            .saturating_add(names)
            .saturating_add(4)
    }

    /// Writes `records` as a table at the start of `out` and returns its
    /// length.
    ///
    /// # Errors
    ///
    /// [`ExactError::Order`] unless the records ascend strictly by name and
    /// then by kind and scope: sort them, and merge the list sets of
    /// records that agree on all three, first. [`ExactError::Short`] if
    /// `out` is smaller than [`Exact::encoded_len`].
    pub fn encode(records: &[Record<'_>], out: &mut [u8]) -> Result<usize, ExactError> {
        if !records.is_sorted_by(Record::sorts_before) {
            return Err(ExactError::Order);
        }
        let len = Self::encoded_len(records);
        let out = out.get_mut(..len).ok_or(ExactError::Short)?;
        let count = u32::try_from(records.len()).map_err(|_| ExactError::Short)?;
        let (head, tail) = out.split_at_mut_checked(4).ok_or(ExactError::Short)?;
        head.copy_from_slice(&count.to_le_bytes());
        let (ends, mut rest) = tail
            .split_at_mut_checked(records.len().saturating_mul(4))
            .ok_or(ExactError::Short)?;
        let mut end = 0_usize;
        let (slots, _) = ends.as_chunks_mut::<4>();
        for (record, slot) in records.iter().zip(slots) {
            let name = record.domain.as_bytes();
            let size = FIXED.saturating_add(name.len());
            end = end.saturating_add(size);
            let end_in_file = u32::try_from(end).map_err(|_| ExactError::Short)?;
            *slot = end_in_file.to_le_bytes();
            let (this, after) = rest.split_at_mut_checked(size).ok_or(ExactError::Short)?;
            let (fixed, name_out) = this.split_at_mut_checked(FIXED).ok_or(ExactError::Short)?;
            let (tag, set) = fixed.split_at_mut_checked(1).ok_or(ExactError::Short)?;
            tag.copy_from_slice(&[record.tag()]);
            set.copy_from_slice(&record.lists.bits().to_le_bytes());
            name_out.copy_from_slice(name);
            rest = after;
        }
        Ok(len)
    }

    /// The number of records.
    pub const fn len(&self) -> usize {
        self.ends.len() / 4
    }

    /// True for a table of no records.
    pub const fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// Where record `index` ends among the records' bytes.
    fn end(&self, index: usize) -> Option<usize> {
        let at = index.checked_mul(4)?;
        let end = self.ends.get(at..)?.first_chunk::<4>()?;
        usize::try_from(u32::from_le_bytes(*end)).ok()
    }

    /// Record `index`, in the table's order.
    pub fn get(&self, index: usize) -> Option<Record<'a>> {
        let start = match index.checked_sub(1) {
            Some(before) => self.end(before)?,
            None => 0,
        };
        let bytes = self.records.get(start..self.end(index)?)?;
        Record::decode(bytes, self.lists).ok()
    }

    /// The first record whose name is `name` or sorts after it.
    fn lower_bound(&self, name: Domain<'_>) -> usize {
        let (mut low, mut high) = (0, self.len());
        while low < high {
            let middle = low.midpoint(high);
            if self.get(middle).is_some_and(|record| record.domain < name) {
                low = middle.saturating_add(1);
            } else {
                high = middle;
            }
        }
        low
    }

    /// Every record that speaks about `domain`: those on the name itself,
    /// and those of [`Scope::Subtree`] on a name above it. Shortest name
    /// first.
    pub const fn matches<'d>(&self, domain: Domain<'d>) -> Matches<'a, 'd> {
        Matches {
            table: *self,
            whole: domain,
            suffixes: domain.suffixes(),
            at: None,
        }
    }
}

/// The records of an [`Exact`] table that speak about one name.
#[derive(Clone, Debug)]
pub struct Matches<'a, 'd> {
    table: Exact<'a>,
    whole: Domain<'d>,
    suffixes: Suffixes<'d>,
    /// The suffix being read and the next record to look at for it.
    at: Option<(Domain<'d>, usize)>,
}

impl<'a> Iterator for Matches<'a, '_> {
    type Item = Record<'a>;

    fn next(&mut self) -> Option<Record<'a>> {
        loop {
            let (suffix, index) = if let Some(at) = self.at {
                at
            } else {
                let suffix = self.suffixes.next()?;
                (suffix, self.table.lower_bound(suffix))
            };
            match self
                .table
                .get(index)
                .filter(|record| record.domain == suffix)
            {
                Some(record) => {
                    self.at = Some((suffix, index.saturating_add(1)));
                    if record.scope == Scope::Subtree || suffix == self.whole {
                        return Some(record);
                    }
                }
                None => self.at = None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::string::{String, ToString};
    use std::vec::Vec;

    use proptest::prelude::*;

    use super::*;
    use crate::domain::MAX_DOMAIN;

    /// The longest a record can be: its fixed part and the longest name.
    const RECORD_MAX: usize = FIXED + MAX_DOMAIN;

    fn record(name: &str, kind: Kind, scope: Scope, lists: u64) -> Record<'_> {
        Record {
            domain: Domain::new(name.as_bytes()).unwrap(),
            kind,
            scope,
            lists: ListSet::from_bits(lists),
        }
    }

    fn encoded(records: &[Record<'_>]) -> Vec<u8> {
        let mut out = std::vec![0xEE_u8; Exact::encoded_len(records)];
        assert_eq!(Exact::encode(records, &mut out), Ok(out.len()));
        out
    }

    /// What `table` says about `name`, as "name kind scope lists" lines.
    fn said(table: &Exact<'_>, name: &str) -> Vec<String> {
        table
            .matches(Domain::new(name.as_bytes()).unwrap())
            .map(|found| {
                std::format!(
                    "{} {:?} {:?} {}",
                    found.domain,
                    found.kind,
                    found.scope,
                    found.lists.bits()
                )
            })
            .collect()
    }

    #[test]
    fn a_table_octet_by_octet() {
        let records = [
            record("a.example", Kind::Exception, Scope::Subtree, 0b10),
            record("b.example", Kind::Important, Scope::Host, 1 << 63),
        ];
        let mut expected = Vec::new();
        expected.extend_from_slice(&[2, 0, 0, 0]);
        expected.extend_from_slice(&[18, 0, 0, 0, 36, 0, 0, 0]);
        expected.extend_from_slice(&[4, 2, 0, 0, 0, 0, 0, 0, 0]);
        expected.extend_from_slice(b"a.example");
        expected.extend_from_slice(&[7, 0, 0, 0, 0, 0, 0, 0, 0x80]);
        expected.extend_from_slice(b"b.example");
        assert_eq!(encoded(&records), expected);
        assert_eq!(encoded(&[]), [0, 0, 0, 0]);
    }

    #[test]
    fn every_kind_and_scope_reads_back() {
        let kinds = [
            Kind::Block,
            Kind::Allow,
            Kind::Exception,
            Kind::Important,
            Kind::ImportantException,
        ];
        let mut records = Vec::new();
        for kind in kinds {
            for scope in [Scope::Subtree, Scope::Host] {
                records.push(record("x.example", kind, scope, 0b101));
            }
        }
        let bytes = encoded(&records);
        let table = Exact::validate(&bytes, 3).unwrap();
        assert_eq!(table.len(), 10);
        assert!(!table.is_empty());
        let read: Vec<Record<'_>> = (0..12).filter_map(|index| table.get(index)).collect();
        assert_eq!(read, records);
        assert_eq!(table.get(10), None);
        // the tags are the numbers 0 to 9, in the order of the kinds
        let tags: Vec<u8> = (0..10).map(|index| bytes[4 + 40 + index * 18]).collect();
        assert_eq!(tags, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
    }

    #[test]
    fn the_empty_table() {
        let bytes = encoded(&[]);
        let table = Exact::validate(&bytes, 0).unwrap();
        assert!(table.is_empty());
        assert_eq!(table.len(), 0);
        assert_eq!(table.get(0), None);
        assert_eq!(said(&table, "example.com"), Vec::<String>::new());
        assert_eq!(said(&Exact::EMPTY, "example.com"), Vec::<String>::new());
        assert!(Exact::EMPTY.is_empty());
    }

    #[test]
    fn what_a_table_says_about_a_name() {
        let records = [
            record("ads.example.com", Kind::Block, Scope::Host, 0),
            record("cdn.example.com", Kind::Allow, Scope::Subtree, 0),
            record("com", Kind::Exception, Scope::Host, 1),
            record("example.com", Kind::Exception, Scope::Subtree, 0b01),
            record("example.com", Kind::Exception, Scope::Host, 0b10),
            record("example.com", Kind::Important, Scope::Subtree, 0b100),
            record("example.comx", Kind::Block, Scope::Subtree, 0),
            record("xexample.com", Kind::Block, Scope::Subtree, 0),
        ];
        let bytes = encoded(&records);
        let table = Exact::validate(&bytes, 3).unwrap();
        // on the name itself: both scopes
        assert_eq!(
            said(&table, "example.com"),
            [
                "example.com Exception Subtree 1",
                "example.com Exception Host 2",
                "example.com Important Subtree 4"
            ]
        );
        // under it: the subtree records only, shortest name first
        assert_eq!(
            said(&table, "a.cdn.example.com"),
            [
                "example.com Exception Subtree 1",
                "example.com Important Subtree 4",
                "cdn.example.com Allow Subtree 0"
            ]
        );
        assert_eq!(
            said(&table, "ads.example.com"),
            [
                "example.com Exception Subtree 1",
                "example.com Important Subtree 4",
                "ads.example.com Block Host 0"
            ]
        );
        assert_eq!(said(&table, "x.ads.example.com").len(), 2);
        // a host record on a top-level name says nothing of what is under it
        assert_eq!(said(&table, "com"), ["com Exception Host 1"]);
        assert_eq!(said(&table, "other.com"), Vec::<String>::new());
        // labels are whole: neither a longer last label nor a longer first
        assert_eq!(
            said(&table, "example.comx"),
            ["example.comx Block Subtree 0"]
        );
        assert_eq!(
            said(&table, "xexample.com"),
            ["xexample.com Block Subtree 0"]
        );
        assert_eq!(said(&table, "example.org"), Vec::<String>::new());
    }

    #[test]
    fn records_must_be_in_order_to_be_written() {
        let first = record("a.example", Kind::Allow, Scope::Subtree, 0);
        let second = record("b.example", Kind::Allow, Scope::Subtree, 0);
        let host = record("a.example", Kind::Allow, Scope::Host, 0);
        let other_lists = record("a.example", Kind::Allow, Scope::Subtree, 1);
        let mut out = [0_u8; 3 * RECORD_MAX];
        assert_eq!(
            Exact::encode(&[second, first], &mut out),
            Err(ExactError::Order)
        );
        assert_eq!(
            Exact::encode(&[first, first], &mut out),
            Err(ExactError::Order)
        );
        assert_eq!(
            Exact::encode(&[host, first], &mut out),
            Err(ExactError::Order)
        );
        // the same name, kind and scope twice, whatever the lists
        assert_eq!(
            Exact::encode(&[first, other_lists], &mut out),
            Err(ExactError::Order)
        );
        assert_eq!(
            Exact::encode(&[first, second, host], &mut out),
            Err(ExactError::Order)
        );
        assert_eq!(
            Exact::encode(&[first, host, second], &mut out),
            Ok(4 + 3 * 22)
        );
    }

    #[test]
    fn a_buffer_too_small_is_refused() {
        let records = [
            record("a.example", Kind::Allow, Scope::Subtree, 0),
            record("b.example", Kind::Allow, Scope::Subtree, 0),
        ];
        let len = Exact::encoded_len(&records);
        assert_eq!(len, 4 + 2 * (4 + 9 + 9));
        let mut out = std::vec![0_u8; len];
        for short in 0..len {
            assert_eq!(
                Exact::encode(&records, &mut out[..short]),
                Err(ExactError::Short),
                "{short}"
            );
        }
        assert_eq!(Exact::encode(&records, &mut out), Ok(len));
        // a longer buffer is written at its start and left alone after it
        let mut longer = std::vec![0xEE_u8; len + 3];
        assert_eq!(Exact::encode(&records, &mut longer), Ok(len));
        assert_eq!(longer[..len], out[..]);
        assert_eq!(longer[len..], [0xEE; 3]);
    }

    #[test]
    fn what_is_not_a_table() {
        let records = [
            record("a.example", Kind::Exception, Scope::Subtree, 0b01),
            record("b.example", Kind::Exception, Scope::Subtree, 0b10),
        ];
        let good = encoded(&records);
        assert!(Exact::validate(&good, 2).is_ok());
        let with = |at: usize, value: u8| {
            let mut bytes = good.clone();
            bytes[at] = value;
            bytes
        };
        let cases = [
            ("no count", good[..3].to_vec(), ExactError::Short),
            ("nothing at all", std::vec![], ExactError::Short),
            ("the ends cut off", good[..11].to_vec(), ExactError::Short),
            (
                "more records counted than ends",
                with(0, 200),
                ExactError::Short,
            ),
            ("a count beyond any file", with(3, 0xFF), ExactError::Short),
            (
                "the last record cut off",
                good[..good.len() - 1].to_vec(),
                ExactError::Ends,
            ),
            (
                "an octet after the last record",
                [good.clone(), std::vec![0]].concat(),
                ExactError::Ends,
            ),
            (
                "a first end inside the fixed part",
                with(4, 8),
                ExactError::Ends,
            ),
            ("a first end past the second", with(4, 40), ExactError::Ends),
            ("a first end of nothing", with(4, 0), ExactError::Ends),
            (
                "a second end before the first",
                with(8, 17),
                ExactError::Ends,
            ),
            ("a second end past the bytes", with(8, 37), ExactError::Ends),
            ("a tag of no kind", with(12, 10), ExactError::Tag),
            (
                "a tag of no kind, high bit",
                with(12, 0x80),
                ExactError::Tag,
            ),
            ("a list the index lacks", with(13, 0b101), ExactError::Lists),
            ("a list in the top bit", with(20, 0x80), ExactError::Lists),
            (
                "a capital in a name",
                with(21, b'A'),
                ExactError::Name(DomainError::UpperCase),
            ),
            (
                "an empty label",
                with(23, b'.'),
                ExactError::Name(DomainError::Label),
            ),
            (
                "the second name before the first",
                with(21, b'c'),
                ExactError::Order,
            ),
            (
                "the same name and tag twice",
                with(21, b'b'),
                ExactError::Order,
            ),
        ];
        for (what, bytes, expected) in cases {
            assert_eq!(
                Exact::validate(&bytes, 2).map(|table| table.len()),
                Err(expected),
                "{what}"
            );
        }
        // one record alone, its name of no octets
        let nameless = [1_u8, 0, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(
            Exact::validate(&nameless, 0).map(|table| table.len()),
            Err(ExactError::Name(DomainError::Empty))
        );
        // any other known tag on the first record leaves the order as it was
        assert!(Exact::validate(&with(12, 9), 2).is_ok());
        // fewer lists than the records name
        assert_eq!(
            Exact::validate(&good, 1).map(|table| table.len()),
            Err(ExactError::Lists)
        );
    }

    #[test]
    fn errors_say_what_is_wrong() {
        use core::error::Error;
        let all = [
            ExactError::Short,
            ExactError::Ends,
            ExactError::Tag,
            ExactError::Lists,
            ExactError::Name(DomainError::Label),
            ExactError::Order,
        ];
        let said: std::collections::BTreeSet<String> =
            all.iter().map(ToString::to_string).collect();
        assert_eq!(said.len(), all.len(), "each its own sentence");
        for error in all {
            assert_eq!(
                error.source().is_some(),
                matches!(error, ExactError::Name(_)),
                "{error}"
            );
        }
        let inner = ExactError::Name(DomainError::Label);
        assert!(inner.to_string().ends_with(&DomainError::Label.to_string()));
    }

    /// Names from a small alphabet, so that generated tables and queries
    /// share suffixes.
    fn any_name() -> impl Strategy<Value = String> {
        proptest::collection::vec("[ab]{1,2}", 1..5).prop_map(|labels| labels.join("."))
    }

    fn any_kind() -> impl Strategy<Value = Kind> {
        prop_oneof![
            Just(Kind::Block),
            Just(Kind::Allow),
            Just(Kind::Exception),
            Just(Kind::Important),
            Just(Kind::ImportantException),
        ]
    }

    proptest! {
        /// A table says about a name exactly what going through every
        /// record by hand says.
        #[test]
        fn a_table_agrees_with_reading_every_record(
            rows in proptest::collection::btree_map(
                (any_name(), any_kind(), prop_oneof![Just(Scope::Subtree), Just(Scope::Host)]),
                0_u64..8,
                0..40,
            ),
            asked in any_name(),
        ) {
            let mut records: Vec<Record<'_>> = rows
                .iter()
                .map(|((name, kind, scope), lists)| record(name, *kind, *scope, *lists))
                .collect();
            records.sort();
            let bytes = encoded(&records);
            let table = Exact::validate(&bytes, 3).unwrap();
            prop_assert_eq!(table.len(), records.len());

            let asked = Domain::new(asked.as_bytes()).unwrap();
            let mut found: Vec<Record<'_>> = table.matches(asked).collect();
            let mut expected: Vec<Record<'_>> = records
                .iter()
                .copied()
                .filter(|row| {
                    let name = row.domain.as_bytes();
                    let under = asked
                        .as_bytes()
                        .strip_suffix(name)
                        .is_some_and(|front| front.ends_with(b"."));
                    row.domain == asked || (row.scope == Scope::Subtree && under)
                })
                .collect();
            // the walk gives shorter names first; within a name, table order
            let shortest_first = found
                .windows(2)
                .all(|pair| pair[0].domain.as_bytes().len() <= pair[1].domain.as_bytes().len());
            prop_assert!(shortest_first);
            found.sort();
            expected.sort();
            prop_assert_eq!(found, expected);
        }

        #[test]
        fn any_bytes_are_a_table_or_an_error(bytes in proptest::collection::vec(any::<u8>(), 0..80)) {
            if let Ok(table) = Exact::validate(&bytes, 64) {
                // what validates reads back record by record and re-encodes the same
                let records: Vec<Record<'_>> = (0..table.len()).filter_map(|index| table.get(index)).collect();
                prop_assert_eq!(records.len(), table.len());
                prop_assert_eq!(encoded(&records), bytes);
            }
        }
    }
}
