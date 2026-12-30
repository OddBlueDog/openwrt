//! DNS names and messages, as far as MilkFlint's DNS filter reads and
//! writes them (RFC 1035, 2308, 6891, 8482, 8914).
//!
//! Untrusted bytes become typed values here, once: a [`Query`] is a packet
//! from a device, a [`Response`] one from the resolver behind the filter,
//! a [`Name`] a domain name out of either. Code that holds one of them
//! holds the proof that lengths, counts and compression pointers were
//! checked, and cannot hold an unchecked one. A [`Reply`] goes the other
//! way: an answer the filter makes itself, written into a buffer the
//! caller owns. A query can also be asked again under another name
//! ([`write_renamed_query`]) and that name's answer given back as the first
//! one's ([`write_restored_answer`]). A [`Message`] is any packet read
//! section by section, for code that passes records on instead (multicast
//! DNS between subnets).
//!
//! The crate has no dependencies, no allocator and no `unsafe`, and does
//! no input or output: bytes in, values out. Nothing in it can panic; the
//! workspace's lints refuse indexing, unchecked arithmetic and `as`.

#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

mod message;
mod name;
mod query;
mod reader;
mod reply;
mod response;
mod rewrite;

pub use message::{Entries, Entry, Message, Section};
pub use name::{Labels, MAX_LABEL, MAX_NAME, Name, NameError};
pub use query::{Edns, Query, QueryError, id_of, refusal, set_id};
pub use reply::{
    Answer, Asked, Authority, BufferTooSmall, Echo, ExtendedError, REPLY_MAX, Reply, Ttl,
};
pub use response::{Aliases, Response, ResponseError, cap_ttls};
pub use rewrite::{write_renamed_query, write_restored_answer};

/// A record type (RFC 1035, 3.2.2, and its successors).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordType(pub u16);

impl RecordType {
    /// An IPv4 address.
    pub const A: Self = Self(1);
    /// Another name for the same thing.
    pub const CNAME: Self = Self(5);
    /// The start of a zone: in an answer made here, what makes it cacheable.
    pub const SOA: Self = Self(6);
    /// Host information: RFC 8482's stand-in answer to ANY.
    pub const HINFO: Self = Self(13);
    /// An IPv6 address.
    pub const AAAA: Self = Self(28);
    /// How to reach a service (RFC 9460).
    pub const SVCB: Self = Self(64);
    /// The same, for a web site (RFC 9460).
    pub const HTTPS: Self = Self(65);
    /// The EDNS pseudo-record (RFC 6891).
    pub const OPT: Self = Self(41);
    /// A query for every type at once.
    pub const ANY: Self = Self(255);
}

/// A class (RFC 1035, 3.2.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Class(pub u16);

impl Class {
    /// The Internet: the class of everything the filter decides about.
    pub const IN: Self = Self(1);
}

/// A response code: the header's four bits (RFC 1035, 4.1.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rcode(pub u8);

impl Rcode {
    /// No error.
    pub const NOERROR: Self = Self(0);
    /// The query could not be read.
    pub const FORMERR: Self = Self(1);
    /// The name does not exist.
    pub const NXDOMAIN: Self = Self(3);
    /// This kind of query is not supported.
    pub const NOTIMP: Self = Self(4);
}

// used by the tests in tests/
#[cfg(test)]
use proptest as _;
#[cfg(test)]
use simple_dns as _;
