//! The index of MilkFlint's DNS filter: which names the lists block.
//!
//! A rule names one host, or a name and everything under it. The index
//! holds an entry for every rule and for every ancestor of a rule, keyed
//! by a keyed hash of the name ([`siphash13`]). Looking a name up
//! ([`Index::hits`]) walks down from its two-label suffix and stops at the
//! first suffix that has no entry, so a name no list mentions costs one
//! probe, however many labels it has.
//!
//! A hash can only block: whatever lets a name through is matched as the
//! string it is, in an [`Exact`] table.
//!
//! An index is a file ([`format`] describes it) that one process builds
//! from untrusted lists and another uses. [`Index::validate`] is the line
//! between them: it checks every length, order and number in the file, and
//! only what passes can be looked into.
//!
//! The crate has no dependencies, no allocator and no `unsafe`, and does
//! no input or output: the file's bytes come in as a slice.

#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

mod domain;
mod exact;
pub mod format;
mod lists;
mod siphash;
mod table;
#[cfg(test)]
mod tests;

use core::fmt;

pub use domain::{Domain, DomainError, MAX_DOMAIN, Suffixes};
pub use exact::{Exact, ExactError, Kind, Matches, Record, Scope};
pub use lists::{ListId, ListSet, Lists, MAX_LISTS};
pub use siphash::{SipKey, siphash13};
pub use table::{Hit, Hits, Index};

/// Where a lookup's walk starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Walk {
    /// At the two-label suffix: no rule is on a whole top-level name.
    FromTwoLabels,
    /// At the top-level name: the index holds a list of whole top-level
    /// names, and every lookup pays one more probe for it.
    FromOneLabel,
}

/// Why bytes are not an index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexError {
    /// Shorter than a header.
    Short,
    /// Does not start as an index file does.
    Magic,
    /// Another version of the format; the one it claims.
    Version(u16),
    /// A header field out of range, or a reserved bit that is set.
    Header,
    /// The file is not as long as its header says it is.
    Length,
    /// The checksum does not match: the file is damaged or cut short.
    Checksum,
    /// The bucket table does not start at 0, steps back, or does not end
    /// at the number of entries.
    Buckets,
    /// A bucket's entries do not ascend strictly.
    Order,
    /// An entry's palette number is not in the palette.
    Sets,
    /// A palette member names a list the index does not have.
    Palette,
    /// The lists' names are not one non-empty UTF-8 name a list.
    Lists,
    /// The exact-string table is not one.
    Exact(ExactError),
}

impl fmt::Display for IndexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Short => f.write_str("shorter than an index header"),
            Self::Magic => f.write_str("not an index file"),
            Self::Version(version) => write!(f, "index format {version}, not {}", format::VERSION),
            Self::Header => f.write_str("a header field out of range"),
            Self::Length => f.write_str("not the length the header gives"),
            Self::Checksum => f.write_str("the checksum does not match"),
            Self::Buckets => f.write_str("a bucket table that does not cover the entries"),
            Self::Order => f.write_str("a bucket whose entries are out of order"),
            Self::Sets => f.write_str("an entry outside the palette"),
            Self::Palette => f.write_str("a palette member naming a list the index does not have"),
            Self::Lists => f.write_str("list names that do not match the header"),
            Self::Exact(error) => write!(f, "the exact-string table: {error}"),
        }
    }
}

impl core::error::Error for IndexError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Exact(error) => Some(error),
            Self::Short
            | Self::Magic
            | Self::Version(_)
            | Self::Header
            | Self::Length
            | Self::Checksum
            | Self::Buckets
            | Self::Order
            | Self::Sets
            | Self::Palette
            | Self::Lists => None,
        }
    }
}

// used by the unit tests
#[cfg(test)]
use proptest as _;
#[cfg(test)]
use siphasher as _;
