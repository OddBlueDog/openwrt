//! Checked reads from a message: the header and resource records.

use crate::name::{Name, NameError};
use crate::{Class, RecordType};

/// A message's fixed header (RFC 1035, 4.1.1).
pub(crate) const HEADER_LEN: usize = 12;

/// The header's flag bits, as one big-endian word.
pub(crate) mod flag {
    /// Set in a response.
    pub(crate) const RESPONSE: u16 = 0x8000;
    /// The kind of query: 0 is a standard one.
    pub(crate) const OPCODE: u16 = 0x7800;
    /// How far `OPCODE` sits from bit 0.
    pub(crate) const OPCODE_SHIFT: u32 = 11;
    /// The answer was cut to fit.
    pub(crate) const TRUNCATED: u16 = 0x0200;
    /// The asker wants the name followed to an answer.
    pub(crate) const RECURSION_DESIRED: u16 = 0x0100;
    /// The server follows names to an answer.
    pub(crate) const RECURSION_AVAILABLE: u16 = 0x0080;
    /// The asker does its own DNSSEC checking.
    pub(crate) const CHECKING_DISABLED: u16 = 0x0010;
    /// The response code.
    pub(crate) const RCODE: u16 = 0x000F;
}

/// The fixed header's fields.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Header {
    pub(crate) id: u16,
    pub(crate) flags: u16,
    pub(crate) questions: u16,
    pub(crate) answers: u16,
    pub(crate) authorities: u16,
    pub(crate) additionals: u16,
}

impl Header {
    /// Reads the header, if `message` holds all 12 bytes of one.
    pub(crate) fn read(message: &[u8]) -> Option<Self> {
        let mut reader = Reader::new(message, 0);
        Some(Self {
            id: reader.u16()?,
            flags: reader.u16()?,
            questions: reader.u16()?,
            answers: reader.u16()?,
            authorities: reader.u16()?,
            additionals: reader.u16()?,
        })
    }

    /// The opcode: 0 is a standard query.
    pub(crate) fn opcode(self) -> u8 {
        // four bits after the shift
        u8::try_from((self.flags & flag::OPCODE) >> flag::OPCODE_SHIFT).unwrap_or(u8::MAX)
    }
}

/// One resource record: its fixed fields and where its data lies.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Record {
    pub(crate) kind: RecordType,
    pub(crate) class: Class,
    pub(crate) ttl: u32,
    /// True when the owner name is the root, written as itself.
    pub(crate) root_owner: bool,
    /// Offset of the record's data in the message.
    pub(crate) data: usize,
    /// Offset just past the data.
    pub(crate) data_end: usize,
}

/// A position in a message; every read is bounds-checked and moves it on.
#[derive(Clone, Debug)]
pub(crate) struct Reader<'a> {
    message: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    pub(crate) const fn new(message: &'a [u8], at: usize) -> Self {
        Self { message, at }
    }

    /// Where the next read starts.
    pub(crate) const fn position(&self) -> usize {
        self.at
    }

    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let chunk = self.message.get(self.at..)?.first_chunk::<N>()?;
        self.at = self.at.checked_add(N)?;
        Some(*chunk)
    }

    pub(crate) fn u8(&mut self) -> Option<u8> {
        self.take::<1>().map(|[octet]| octet)
    }

    pub(crate) fn u16(&mut self) -> Option<u16> {
        self.take().map(u16::from_be_bytes)
    }

    pub(crate) fn u32(&mut self) -> Option<u32> {
        self.take().map(u32::from_be_bytes)
    }

    /// Moves past `count` octets, if the message has them.
    fn skip(&mut self, count: usize) -> Option<()> {
        let end = self.at.checked_add(count)?;
        (end <= self.message.len()).then(|| self.at = end)
    }

    /// Reads a name, following its compression pointers.
    pub(crate) fn name(&mut self) -> Result<Name, NameError> {
        let (name, end) = Name::read(self.message, self.at)?;
        self.at = end;
        Ok(name)
    }

    /// Moves past a name without following a pointer, which is where a name
    /// ends in the place it is written. True if it was the root, as itself.
    fn skip_name(&mut self) -> Result<bool, NameError> {
        let start = self.at;
        loop {
            let size = self.u8().ok_or(NameError::Truncated)?;
            match size {
                0 => return Ok(self.at.checked_sub(1) == Some(start)),
                1..=63 => self.skip(usize::from(size)).ok_or(NameError::Truncated)?,
                0xC0..=0xFF => {
                    self.skip(1).ok_or(NameError::Truncated)?;
                    return Ok(false);
                }
                _ => return Err(NameError::LabelType),
            }
        }
    }

    /// Reads one resource record and moves past its data. The owner name
    /// and the data are bounds-checked, not interpreted.
    pub(crate) fn record(&mut self) -> Result<Record, NameError> {
        let root_owner = self.skip_name()?;
        let mut fixed = || {
            let kind = RecordType(self.u16()?);
            let class = Class(self.u16()?);
            let ttl = self.u32()?;
            let size = usize::from(self.u16()?);
            let data = self.at;
            self.skip(size)?;
            Some(Record {
                kind,
                class,
                ttl,
                root_owner,
                data,
                data_end: self.at,
            })
        };
        fixed().ok_or(NameError::Truncated)
    }
}
