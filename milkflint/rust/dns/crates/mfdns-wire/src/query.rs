//! A query from a device.

use core::fmt;

use crate::name::{Name, NameError};
use crate::reader::{HEADER_LEN, Header, Reader, flag};
use crate::reply::{Asked, Echo};
use crate::{Class, RecordType};

/// Bit 15 of an OPT record's flags: the asker wants DNSSEC records
/// (RFC 3225).
const DNSSEC_OK: u32 = 0x8000;

/// Why a packet is not a query the filter handles. Each says enough to
/// choose between dropping the packet and a header-only answer
/// ([`refusal`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryError {
    /// Shorter than a header.
    Short,
    /// The response bit is set. Never answered: two servers that answer
    /// each other's answers never stop.
    Response,
    /// Not a standard query (opcode 0); the opcode it carries.
    Opcode(u8),
    /// Not exactly one question; the count it claims.
    Questions(u16),
    /// The packet ends inside the question.
    Truncated,
    /// The question's name is not a name.
    Name(NameError),
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Short => f.write_str("shorter than a header"),
            Self::Response => f.write_str("a response, not a query"),
            Self::Opcode(opcode) => write!(f, "opcode {opcode}, not a standard query"),
            Self::Questions(count) => write!(f, "{count} questions, not one"),
            Self::Truncated => f.write_str("the packet ends inside the question"),
            Self::Name(error) => write!(f, "the question's name: {error}"),
        }
    }
}

impl core::error::Error for QueryError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Name(error) => Some(error),
            Self::Short
            | Self::Response
            | Self::Opcode(_)
            | Self::Questions(_)
            | Self::Truncated => None,
        }
    }
}

/// What a query's OPT record says (RFC 6891), as far as an answer made
/// here needs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edns {
    pub(crate) dnssec_ok: bool,
}

impl Edns {
    /// True when the asker set the DO bit, which an answer copies.
    pub const fn dnssec_ok(self) -> bool {
        self.dnssec_ok
    }
}

/// A standard query with one question: a validated view of a packet.
///
/// The header and the question are checked in full. What follows the
/// question is passed on to the resolver as it came and is read only to
/// find the OPT record, so that an answer made here can carry one too.
#[derive(Clone, Debug)]
pub struct Query<'a> {
    packet: &'a [u8],
    header: Header,
    name: Name,
    kind: RecordType,
    class: Class,
    /// Offset just past the question.
    question_end: usize,
    edns: Option<Edns>,
}

impl<'a> Query<'a> {
    /// Checks that `packet` is a standard query with one question.
    ///
    /// # Errors
    ///
    /// [`QueryError`] says what it is instead.
    pub fn parse(packet: &'a [u8]) -> Result<Self, QueryError> {
        let header = Header::read(packet).ok_or(QueryError::Short)?;
        if header.flags & flag::RESPONSE != 0 {
            return Err(QueryError::Response);
        }
        if header.opcode() != 0 {
            return Err(QueryError::Opcode(header.opcode()));
        }
        if header.questions != 1 {
            return Err(QueryError::Questions(header.questions));
        }
        let mut reader = Reader::new(packet, HEADER_LEN);
        let name = reader.name().map_err(|error| match error {
            NameError::Truncated => QueryError::Truncated,
            other => QueryError::Name(other),
        })?;
        let kind = RecordType(reader.u16().ok_or(QueryError::Truncated)?);
        let class = Class(reader.u16().ok_or(QueryError::Truncated)?);
        let question_end = reader.position();
        let edns = find_opt(packet, header, reader);
        Ok(Self {
            packet,
            header,
            name,
            kind,
            class,
            question_end,
            edns,
        })
    }

    /// The whole packet, as it arrived.
    pub const fn packet(&self) -> &'a [u8] {
        self.packet
    }

    /// The asker's ID for this query.
    pub const fn id(&self) -> u16 {
        self.header.id
    }

    /// The name asked about, in the case it was asked in.
    pub const fn name(&self) -> &Name {
        &self.name
    }

    /// The record type asked for.
    pub const fn kind(&self) -> RecordType {
        self.kind
    }

    /// The class asked in: [`Class::IN`] for all but a few diagnostic
    /// queries.
    pub const fn class(&self) -> Class {
        self.class
    }

    /// The OPT record's content, when what follows the question is
    /// well-formed and holds exactly one.
    pub const fn edns(&self) -> Option<Edns> {
        self.edns
    }

    /// The question as it sits in the packet: name, type and class.
    pub fn question(&self) -> &'a [u8] {
        self.packet
            .get(HEADER_LEN..self.question_end)
            .unwrap_or_default()
    }

    /// What an answer made here repeats of this query's header and OPT
    /// record.
    pub const fn echo(&self) -> Echo {
        let flags = self.header.flags & (flag::RECURSION_DESIRED | flag::CHECKING_DISABLED);
        Echo {
            flags,
            edns: self.edns,
        }
    }

    /// All that an answer needs of this query.
    pub fn asked(&self) -> Asked<'a> {
        Asked {
            id: self.header.id,
            echo: self.echo(),
            question: self.question(),
        }
    }
}

/// The ID in a message's first two octets, if it has them.
pub fn id_of(packet: &[u8]) -> Option<u16> {
    packet.first_chunk::<2>().map(|id| u16::from_be_bytes(*id))
}

/// Writes `id` over a message's first two octets: how a query is passed
/// on under an ID of the filter's own, and its answer handed back under
/// the asker's. Nothing is written to a packet shorter than that.
pub const fn set_id(packet: &mut [u8], id: u16) {
    if let Some(first) = packet.first_chunk_mut::<2>() {
        *first = id.to_be_bytes();
    }
}

/// Looks for the OPT record in what follows the question. `None` unless
/// the rest of the packet is well-formed records up to its last byte, with
/// one OPT, owned by the root, in the additional section (RFC 6891, 6.1.1).
fn find_opt(packet: &[u8], header: Header, mut reader: Reader<'_>) -> Option<Edns> {
    let before_additional = u32::from(header.answers).checked_add(u32::from(header.authorities))?;
    let records = before_additional.checked_add(u32::from(header.additionals))?;
    let mut found = None;
    for index in 0..records {
        let record = reader.record().ok()?;
        if record.kind == RecordType::OPT {
            if index < before_additional || !record.root_owner || found.is_some() {
                return None;
            }
            found = Some(Edns {
                dnssec_ok: record.ttl & DNSSEC_OK != 0,
            });
        }
    }
    found.filter(|_| reader.position() == packet.len())
}

/// The header-only answer to a packet that cannot be answered properly:
/// its ID, opcode and RD bit, the response bit, `rcode`, and no sections.
/// Twelve bytes, so never more out than came in.
///
/// `None` for a packet shorter than a header and for a response.
pub fn refusal(packet: &[u8], rcode: crate::Rcode) -> Option<[u8; HEADER_LEN]> {
    let header = Header::read(packet).filter(|header| header.flags & flag::RESPONSE == 0)?;
    let flags = flag::RESPONSE
        | (header.flags & (flag::OPCODE | flag::RECURSION_DESIRED))
        | u16::from(rcode.0) & flag::RCODE;
    let [id_high, id_low] = header.id.to_be_bytes();
    let [flags_high, flags_low] = flags.to_be_bytes();
    Some([
        id_high, id_low, flags_high, flags_low, 0, 0, 0, 0, 0, 0, 0, 0,
    ])
}
