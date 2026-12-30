//! A response from the resolver behind the filter.

use core::fmt;

use crate::name::{Name, NameError};
use crate::reader::{HEADER_LEN, Header, Reader, Record, flag};
use crate::reply::Echo;
use crate::{Class, Rcode, RecordType};

/// Why bytes are not a response the filter can check and pass on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResponseError {
    /// Shorter than a header.
    Short,
    /// The response bit is not set.
    Query,
    /// Not the answer to a standard query; the opcode it carries.
    Opcode(u8),
    /// Not exactly one question echoed back; the count it claims.
    Questions(u16),
    /// The bytes end inside the question or inside an answer record.
    Truncated,
    /// A name in the question or the answer section is not a name.
    Name(NameError),
    /// A CNAME record's data is not exactly one name.
    Alias,
}

impl fmt::Display for ResponseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Short => f.write_str("shorter than a header"),
            Self::Query => f.write_str("a query, not a response"),
            Self::Opcode(opcode) => write!(f, "opcode {opcode}, not a standard query's answer"),
            Self::Questions(count) => write!(f, "{count} questions echoed, not one"),
            Self::Truncated => f.write_str("the bytes end inside the question or an answer"),
            Self::Name(error) => write!(f, "a name: {error}"),
            Self::Alias => f.write_str("a CNAME record whose data is not one name"),
        }
    }
}

impl core::error::Error for ResponseError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Name(error) => Some(error),
            Self::Short
            | Self::Query
            | Self::Opcode(_)
            | Self::Questions(_)
            | Self::Truncated
            | Self::Alias => None,
        }
    }
}

impl From<NameError> for ResponseError {
    fn from(error: NameError) -> Self {
        match error {
            NameError::Truncated => Self::Truncated,
            other => Self::Name(other),
        }
    }
}

/// The answer to a standard query: a validated view of a packet.
///
/// The header, the question and every record of the answer section are
/// checked, CNAME targets included, since those are what the filter reads.
/// The authority and additional sections are passed on as they came.
#[derive(Clone, Debug)]
pub struct Response<'a> {
    packet: &'a [u8],
    header: Header,
    name: Name,
    kind: RecordType,
    class: Class,
    /// Offset just past the question, where the answer section starts.
    question_end: usize,
    /// Position and inclusive remaining answer count at the first alias.
    first_cname: Option<(usize, u16)>,
}

impl<'a> Response<'a> {
    /// Checks that `packet` is the answer to a standard query, with the
    /// question echoed and a well-formed answer section.
    ///
    /// # Errors
    ///
    /// [`ResponseError`] says what it is instead.
    pub fn parse(packet: &'a [u8]) -> Result<Self, ResponseError> {
        let header = Header::read(packet).ok_or(ResponseError::Short)?;
        if header.flags & flag::RESPONSE == 0 {
            return Err(ResponseError::Query);
        }
        if header.opcode() != 0 {
            return Err(ResponseError::Opcode(header.opcode()));
        }
        if header.questions != 1 {
            return Err(ResponseError::Questions(header.questions));
        }
        let mut reader = Reader::new(packet, HEADER_LEN);
        let name = reader.name()?;
        let kind = RecordType(reader.u16().ok_or(ResponseError::Truncated)?);
        let class = Class(reader.u16().ok_or(ResponseError::Truncated)?);
        let question_end = reader.position();
        let mut first_cname = None;
        for left in (1..=header.answers).rev() {
            let at = reader.position();
            let record = reader.record()?;
            if is_alias(record) {
                if Name::validate(packet, record.data)? != record.data_end {
                    return Err(ResponseError::Alias);
                }
                first_cname = first_cname.or(Some((at, left)));
            }
        }
        Ok(Self {
            packet,
            header,
            name,
            kind,
            class,
            question_end,
            first_cname,
        })
    }

    /// The whole packet, as it arrived.
    pub const fn packet(&self) -> &'a [u8] {
        self.packet
    }

    /// The ID it answers.
    pub const fn id(&self) -> u16 {
        self.header.id
    }

    /// The response code's four header bits.
    pub fn rcode(&self) -> Rcode {
        // four bits
        Rcode(u8::try_from(self.header.flags & flag::RCODE).unwrap_or(u8::MAX))
    }

    /// True when the answer was cut to fit and the asker should retry over
    /// TCP.
    pub const fn truncated(&self) -> bool {
        self.header.flags & flag::TRUNCATED != 0
    }

    /// The name the echoed question asks about.
    pub const fn name(&self) -> &Name {
        &self.name
    }

    /// The record type the echoed question asks for.
    pub const fn kind(&self) -> RecordType {
        self.kind
    }

    /// The class of the echoed question.
    pub const fn class(&self) -> Class {
        self.class
    }

    /// The echoed question as it sits in the packet: name, type and class.
    pub fn question(&self) -> &'a [u8] {
        self.packet
            .get(HEADER_LEN..self.question_end)
            .unwrap_or_default()
    }

    /// What an answer made here in this one's place repeats of it: its RD
    /// and CD bits, which a response carries over from its query. Whether
    /// the query had an OPT record is not read from a response.
    pub const fn echo(&self) -> Echo {
        let flags = self.header.flags & (flag::RECURSION_DESIRED | flag::CHECKING_DISABLED);
        Echo { flags, edns: None }
    }

    /// The records of the answer section, in order.
    pub(crate) fn answers(&self) -> impl Iterator<Item = Record> + use<'a> {
        let mut reader = Reader::new(self.packet, self.question_end);
        // `parse` read these same records: none is left to fail
        (0..self.header.answers).map_while(move |_| reader.record().ok())
    }

    /// The target of every CNAME record in the answer section, in order.
    pub const fn aliases(&self) -> Aliases<'a> {
        let (start, left) = match self.first_cname {
            Some(found) => found,
            None => (self.question_end, 0),
        };
        Aliases {
            packet: self.packet,
            reader: Reader::new(self.packet, start),
            left,
        }
    }
}

/// Cuts how long each record of `packet`'s answer section may be kept to
/// `most` seconds, where it says longer. A packet that is not an answer
/// [`Response::parse`] accepts is left as it is.
pub fn cap_ttls(packet: &mut [u8], most: u32) {
    let Ok(response) = Response::parse(packet) else {
        return;
    };
    let (answers, mut at) = (response.header.answers, response.question_end);
    for _ in 0..answers {
        let Ok(record) = Reader::new(packet, at).record() else {
            return;
        };
        // the time to live, then the data's length, then the data
        let field = record.data.saturating_sub(6)..record.data.saturating_sub(2);
        if record.ttl > most
            && let Some(field) = packet.get_mut(field)
        {
            field.copy_from_slice(&most.to_be_bytes());
        }
        at = record.data_end;
    }
}

/// True for a CNAME record of the Internet class.
fn is_alias(record: Record) -> bool {
    record.kind == RecordType::CNAME && record.class == Class::IN
}

/// The name a CNAME record points at. `None` when the record's data is
/// longer or shorter than that name.
fn alias_target(packet: &[u8], record: Record) -> Option<Result<Name, NameError>> {
    match Name::read(packet, record.data) {
        Ok((name, end)) => (end == record.data_end).then_some(Ok(name)),
        Err(error) => Some(Err(error)),
    }
}

/// The CNAME targets of a [`Response`]'s answer section.
#[derive(Clone, Debug)]
pub struct Aliases<'a> {
    packet: &'a [u8],
    reader: Reader<'a>,
    left: u16,
}

impl Iterator for Aliases<'_> {
    type Item = Name;

    fn next(&mut self) -> Option<Name> {
        while let Some(left) = self.left.checked_sub(1) {
            self.left = left;
            // `Response::parse` read these same records: no error is left
            let record = self.reader.record().ok()?;
            if is_alias(record) {
                return alias_target(self.packet, record)?.ok();
            }
        }
        None
    }
}
