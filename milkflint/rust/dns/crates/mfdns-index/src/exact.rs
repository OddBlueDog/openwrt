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
//! records  each: 1 B tag, 8 B list set, optional 4 B type selector, name
//! ```
//!
//! Records ascend strictly by name, kind, scope and type selector, so a name is found by
//! binary search and a table has one encoding.

use core::fmt;

use crate::Types;
use crate::domain::{Domain, DomainError, Suffixes};
use crate::format::Reader;
use crate::lists::ListSet;

/// A record's octets before its name: the tag and the list set.
const FIXED: usize = 9;
/// A type selector follows the list set.
const TYPED: u8 = 0x80;

/// What a record says about its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// Blocked.
    Block,
    /// Allowed, whatever blocks it at a lower rank.
    Allow,
    /// An explicit exception to ordinary blocks across lists.
    Exception,
    /// A blocklist's `$important` rule: its block stands over ordinary
    /// exceptions.
    Important,
    /// A blocklist's `$important` exception: it stands over ordinary
    /// `$important` rules too.
    ImportantException,
    /// An exclusion local to its source list.
    Exclusion,
}

impl Kind {
    const fn code(self) -> u8 {
        match self {
            Self::Block => 0,
            Self::Allow => 1,
            Self::Exception => 2,
            Self::Important => 3,
            Self::ImportantException => 4,
            Self::Exclusion => 5,
        }
    }

    const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Block),
            1 => Some(Self::Allow),
            2 => Some(Self::Exception),
            3 => Some(Self::Important),
            4 => Some(Self::ImportantException),
            5 => Some(Self::Exclusion),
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
    /// Strict descendants of the name, at any depth.
    Descendants,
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
    /// The record types this rule affects.
    pub types: Types,
    /// The lists that say so. Empty in a table of the user's own rules.
    pub lists: ListSet,
}

impl<'a> Record<'a> {
    /// Maximum encoded size with a type selector and a full-length domain.
    pub const MAX_ENCODED_LEN: usize = FIXED + 4 + crate::MAX_DOMAIN;

    /// Two low bits for scope and a separate flag for a type selector.
    fn tag(&self) -> u8 {
        let scope = match self.scope {
            Scope::Subtree => 0,
            Scope::Host => 1,
            Scope::Descendants => 2,
        };
        self.kind.code().wrapping_shl(2) | scope | if self.types == Types::ALL { 0 } else { TYPED }
    }

    fn prefix_len(&self) -> usize {
        if self.types == Types::ALL {
            FIXED
        } else {
            FIXED + 4
        }
    }

    /// Size of one encoded record, excluding its end offset.
    pub fn encoded_len(&self) -> usize {
        self.prefix_len()
            .saturating_add(self.domain.as_bytes().len())
    }

    /// Write one record, without its end offset, into the start of `out`.
    ///
    /// # Errors
    /// [`ExactError::Short`] if the buffer is too short.
    pub fn encode(&self, out: &mut [u8]) -> Result<usize, ExactError> {
        let size = self.encoded_len();
        let this = out.get_mut(..size).ok_or(ExactError::Short)?;
        let (fixed, payload) = this.split_at_mut_checked(FIXED).ok_or(ExactError::Short)?;
        let (tag, set) = fixed.split_at_mut_checked(1).ok_or(ExactError::Short)?;
        tag.copy_from_slice(&[self.tag()]);
        set.copy_from_slice(&self.lists.bits().to_le_bytes());
        let name_out = if self.types == Types::ALL {
            payload
        } else {
            let (selector, name) = payload.split_at_mut_checked(4).ok_or(ExactError::Short)?;
            selector.copy_from_slice(&self.types.encode());
            name
        };
        name_out.copy_from_slice(self.domain.as_bytes());
        Ok(size)
    }

    fn decode(bytes: &'a [u8], lists: u8) -> Result<Self, ExactError> {
        let mut reader = Reader { bytes };
        let [tag] = reader.take::<1>().ok_or(ExactError::Ends)?;
        let set = ListSet::from_bits(reader.u64().ok_or(ExactError::Ends)?);
        let kind = Kind::from_code((tag & !TYPED).wrapping_shr(2)).ok_or(ExactError::Tag)?;
        let scope = match tag & 3 {
            0 => Scope::Subtree,
            1 => Scope::Host,
            2 => Scope::Descendants,
            _ => return Err(ExactError::Tag),
        };
        let types = if tag & TYPED == 0 {
            Types::ALL
        } else {
            Types::decode(reader.take::<4>().ok_or(ExactError::Ends)?).ok_or(ExactError::Tag)?
        };
        if !set.is_subset_of(ListSet::first(lists)) {
            return Err(ExactError::Lists);
        }
        let domain = Domain::new(reader.bytes).map_err(ExactError::Name)?;
        Ok(Self {
            domain,
            kind,
            scope,
            types,
            lists: set,
        })
    }

    /// True if this record sorts strictly before `other` in a table: by
    /// name, kind, scope and types. The list set is not part of the order.
    fn sorts_before(&self, other: &Self) -> bool {
        (self.domain, self.kind, self.scope, self.types)
            < (other.domain, other.kind, other.scope, other.types)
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
    /// An unknown kind, scope or type selector.
    Tag,
    /// A record names a list the index does not have.
    Lists,
    /// A record's name is not in key form.
    Name(DomainError),
    /// The records do not ascend strictly by name, kind, scope and type selector.
    Order,
}

impl fmt::Display for ExactError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Short => f.write_str("too short for an exact-string table"),
            Self::Ends => f.write_str("the records' ends do not match the records"),
            Self::Tag => f.write_str("a record with an invalid tag or type selector"),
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
    bounds: Bounds,
    /// Lists the index names: every record's set is within them.
    lists: u8,
}

/// Only the summary needs to survive a move of the backing store.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bounds {
    lengths: [u64; 4],
    min_labels: u8,
    max_labels: u8,
}

impl<'a> Exact<'a> {
    pub(crate) const fn bounds(self) -> Bounds {
        self.bounds
    }

    /// The table of no records.
    pub const EMPTY: Self = Self {
        ends: &[],
        records: &[],
        bounds: Bounds {
            lengths: [0; 4],
            min_labels: u8::MAX,
            max_labels: 0,
        },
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
        Self::validate_with(bytes, lists, |_| {})
    }

    pub(crate) fn validate_with(
        bytes: &'a [u8],
        lists: u8,
        mut check: impl FnMut(Domain<'a>),
    ) -> Result<Self, ExactError> {
        let mut table = Self::view(bytes, lists, Self::EMPTY.bounds)?;
        let records = table.records;
        let mut start = 0_usize;
        let mut previous: Option<Record<'a>> = None;
        for index in 0..table.len() {
            let end = table.end(index).ok_or(ExactError::Ends)?;
            let own = records.get(start..end).ok_or(ExactError::Ends)?;
            let record = Record::decode(own, lists)?;
            if previous.is_some_and(|before| !before.sorts_before(&record)) {
                return Err(ExactError::Order);
            }
            if previous.is_none_or(|prior| prior.domain != record.domain) {
                check(record.domain);
            }
            let (word, bit) = length_bit(record.domain);
            *table
                .bounds
                .lengths
                .get_mut(word)
                .ok_or(ExactError::Short)? |= bit;
            let depth = u8::try_from(record.domain.suffixes().count()).unwrap_or(u8::MAX);
            table.bounds.min_labels = table.bounds.min_labels.min(depth);
            table.bounds.max_labels = table.bounds.max_labels.max(depth);
            previous = Some(record);
            start = end;
        }
        if start == records.len() {
            Ok(table)
        } else {
            Err(ExactError::Ends)
        }
    }

    /// Bind the two sections to their owner after a move.
    pub(crate) fn view(bytes: &'a [u8], lists: u8, bounds: Bounds) -> Result<Self, ExactError> {
        let mut reader = Reader { bytes };
        let count = reader.u32().and_then(|count| usize::try_from(count).ok());
        let (ends, records) = count
            .and_then(|count| count.checked_mul(4))
            .and_then(|len| reader.bytes.split_at_checked(len))
            .ok_or(ExactError::Short)?;
        Ok(Self {
            ends,
            records,
            bounds,
            lists,
        })
    }

    /// The length of the table that [`Exact::encode`] writes for `records`.
    pub fn encoded_len(records: &[Record<'_>]) -> usize {
        let names: usize = records.iter().map(Record::encoded_len).sum();
        // a count, then an end and a fixed part for each record
        records
            .len()
            .saturating_mul(4)
            .saturating_add(names)
            .saturating_add(4)
    }

    /// Writes `records` as a table at the start of `out` and returns its
    /// length.
    ///
    /// # Errors
    ///
    /// [`ExactError::Order`] unless the records ascend strictly by name and
    /// then by kind, scope and types: sort them, and merge the list sets of
    /// records that agree on all four, first. [`ExactError::Short`] if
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
            let size = record.encode(rest)?;
            end = end.saturating_add(size);
            let end_in_file = u32::try_from(end).map_err(|_| ExactError::Short)?;
            *slot = end_in_file.to_le_bytes();
            let after = rest.get_mut(size..).ok_or(ExactError::Short)?;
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

    fn bytes(&self, index: usize) -> Option<&'a [u8]> {
        let start = match index.checked_sub(1) {
            Some(before) => self.end(before)?,
            None => 0,
        };
        self.records.get(start..self.end(index)?)
    }

    /// Record `index`, in the table's order.
    pub fn get(&self, index: usize) -> Option<Record<'a>> {
        Record::decode(self.bytes(index)?, self.lists).ok()
    }

    // Validation has checked all prefixes and names. Compare just the name
    // during binary search, decoding the full record only for a match.
    fn name(&self, index: usize) -> Option<&'a [u8]> {
        let bytes = self.bytes(index)?;
        let prefix = if bytes.first()? & TYPED == 0 {
            FIXED
        } else {
            FIXED + 4
        };
        bytes.get(prefix..)
    }

    /// The first record whose name is `name` or sorts after it.
    fn lower_bound(&self, name: Domain<'_>) -> usize {
        let (mut low, mut high) = (0, self.len());
        while low < high {
            let middle = low.midpoint(high);
            if self.name(middle).is_some_and(|text| text < name.as_bytes()) {
                low = middle.saturating_add(1);
            } else {
                high = middle;
            }
        }
        low
    }

    /// All matching scopes, shortest name first. The caller checks record types.
    pub const fn matches<'d>(&self, domain: Domain<'d>) -> Matches<'a, 'd> {
        Matches {
            table: *self,
            whole: domain,
            suffixes: domain.suffixes(),
            depth: 0,
            at: None,
        }
    }
}

const fn length_bit(domain: Domain<'_>) -> (usize, u64) {
    let len = domain.as_bytes().len();
    (len / 64, 1_u64 << (len % 64))
}

/// The records of an [`Exact`] table that speak about one name.
#[derive(Clone, Debug)]
pub struct Matches<'a, 'd> {
    table: Exact<'a>,
    whole: Domain<'d>,
    suffixes: Suffixes<'d>,
    depth: u8,
    /// The suffix being read and the next record to look at for it.
    at: Option<(Domain<'d>, usize)>,
}

impl<'a> Iterator for Matches<'a, '_> {
    type Item = Record<'a>;

    fn next(&mut self) -> Option<Record<'a>> {
        if self.table.is_empty() {
            return None;
        }
        loop {
            let (suffix, index) = if let Some(at) = self.at {
                at
            } else {
                if self.depth >= self.table.bounds.max_labels {
                    return None;
                }
                let suffix = self.suffixes.next()?;
                self.depth = self.depth.saturating_add(1);
                let (word, bit) = length_bit(suffix);
                if self.depth < self.table.bounds.min_labels
                    || self.table.bounds.lengths.get(word)? & bit == 0
                {
                    continue;
                }
                (suffix, self.table.lower_bound(suffix))
            };
            if self.table.name(index) != Some(suffix.as_bytes()) {
                self.at = None;
                continue;
            }
            let record = self.table.get(index)?;
            self.at = Some((suffix, index.saturating_add(1)));
            if match record.scope {
                Scope::Host => suffix == self.whole,
                Scope::Descendants => suffix != self.whole,
                Scope::Subtree => true,
            } {
                return Some(record);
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
    const RECORD_MAX: usize = Record::MAX_ENCODED_LEN;

    fn record(name: &str, kind: Kind, scope: Scope, lists: u64) -> Record<'_> {
        Record {
            domain: Domain::new(name.as_bytes()).unwrap(),
            kind,
            scope,
            types: Types::ALL,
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
        expected.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
        expected.extend_from_slice(b"a.example");
        expected.extend_from_slice(&[13, 0, 0, 0, 0, 0, 0, 0, 0x80]);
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
            Kind::Exclusion,
        ];
        let mut records = Vec::new();
        for kind in kinds {
            for scope in [Scope::Subtree, Scope::Host, Scope::Descendants] {
                records.push(record("x.example", kind, scope, 0b101));
            }
        }
        let bytes = encoded(&records);
        let table = Exact::validate(&bytes, 3).unwrap();
        assert_eq!(table.len(), 18);
        let read: Vec<Record<'_>> = (0..table.len())
            .filter_map(|index| table.get(index))
            .collect();
        assert_eq!(read, records);
        assert_eq!(table.get(18), None);
        let tags: Vec<u8> = (0..18).map(|index| bytes[4 + 72 + index * 18]).collect();
        assert_eq!(
            tags,
            [
                0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14, 16, 17, 18, 20, 21, 22
            ]
        );
    }

    #[test]
    fn lengths_do_not_alias_and_never_substitute_for_a_string_match() {
        let long = std::format!("{}.example.com", "a".repeat(31));
        let other = std::format!("{}.example.com", "b".repeat(31));
        let records = [
            record(&long, Kind::Block, Scope::Host, 1),
            record("example.com", Kind::Exception, Scope::Host, 1),
        ];
        let bytes = encoded(&records);
        let table = Exact::validate(&bytes, 1).unwrap();
        assert_eq!(table.bounds.lengths, [(1 << 11) | (1 << 43), 0, 0, 0]);
        assert_eq!((table.bounds.min_labels, table.bounds.max_labels), (2, 3));
        assert_eq!(said(&table, &long).len(), 1);
        assert_eq!(said(&table, "example.com").len(), 1);
        assert_eq!(said(&table, &other), Vec::<String>::new());
    }

    #[test]
    fn every_distinct_exact_name_is_checked_once_and_a_maximum_record_fits() {
        let long = std::format!("{0}.{0}.{0}.{1}", "x".repeat(63), "x".repeat(61));
        let mut typed = record(&long, Kind::Block, Scope::Host, 1);
        typed.types = Types::parse(b"A").unwrap();
        assert_eq!(typed.domain.as_bytes().len(), MAX_DOMAIN);
        assert_eq!(typed.encoded_len(), Record::MAX_ENCODED_LEN);
        let mut bytes = [0_u8; Record::MAX_ENCODED_LEN];
        assert_eq!(typed.encode(&mut bytes), Ok(Record::MAX_ENCODED_LEN));
        assert_eq!(typed.encode(&mut bytes[1..]), Err(ExactError::Short));
        let file = encoded(&[
            record("short.example", Kind::Block, Scope::Host, 1),
            record("short.example", Kind::Exception, Scope::Subtree, 1),
            typed,
        ]);
        let mut checked = Vec::new();
        let table = Exact::validate_with(&file, 1, |name| checked.push(name.to_string())).unwrap();
        assert_eq!(checked, ["short.example", long.as_str()]);
        assert_eq!(table.bounds.lengths[3], 1 << 61);
        assert_eq!(table.matches(typed.domain).next(), Some(typed));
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
            ("a tag of no kind", with(12, 24), ExactError::Tag),
            (
                "invalid scope on a typed record",
                with(12, 0x83),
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
                (any_name(), any_kind(), prop_oneof![Just(Scope::Subtree), Just(Scope::Host), Just(Scope::Descendants)]),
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
                    (row.scope != Scope::Descendants && row.domain == asked) || (row.scope != Scope::Host && under)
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

    #[test]
    fn type_selector_is_optional_canonical_and_counted_in_record_order() {
        let base = record("wild.example", Kind::Exception, Scope::Descendants, 1);
        let only_a = Record {
            types: Types::parse(b"A").unwrap(),
            ..base
        };
        let only_aaaa = Record {
            types: Types::parse(b"AAAA").unwrap(),
            ..base
        };
        let records = [only_a, only_aaaa, base];
        let bytes = encoded(&records);
        let table = Exact::validate(&bytes, 1).unwrap();
        assert_eq!(bytes.len(), 4 + 3 * (4 + FIXED + 12) + 8);
        assert_eq!(
            table.matches(Domain::new(b"wild.example").unwrap()).count(),
            0
        );
        assert_eq!(
            table
                .matches(Domain::new(b"x.wild.example").unwrap())
                .collect::<Vec<_>>(),
            records
        );
        for bad in [[0; 4], [255; 4]] {
            let mut damaged = bytes.clone();
            let at = 4 + 3 * 4 + FIXED;
            damaged[at..at + 4].copy_from_slice(&bad);
            assert_eq!(Exact::validate(&damaged, 1).unwrap_err(), ExactError::Tag);
        }
        let mut damaged = bytes;
        damaged[4] = u8::try_from(FIXED + 3).unwrap();
        assert_eq!(Exact::validate(&damaged, 1).unwrap_err(), ExactError::Ends);
    }
}
