//! Answers the filter makes itself, written into a caller's buffer.

use core::fmt;

use crate::query::Edns;
use crate::reader::flag;
use crate::{Class, Rcode, RecordType};

/// A buffer of this size holds any [`Reply`] to any [`crate::Query`]: the
/// header, the longest question, the largest record and the OPT record
/// come to well under it (a test adds them up).
pub const REPLY_MAX: usize = 512;

/// The largest UDP answer the filter says it can take, in the OPT record of
/// an answer it makes (the value the 2020 DNS flag day settled on).
pub(crate) const UDP_PAYLOAD: u16 = 1232;

/// A compression pointer to the question's name, which always starts right
/// after the header: every record written here is owned by that name.
pub(crate) const QUESTION_NAME: [u8; 2] = [0xC0, 0x0C];

/// The option code of an Extended DNS Error (RFC 8914).
const OPTION_EXTENDED_ERROR: u16 = 15;

/// A time to live in seconds, at most 2^31 - 1 (RFC 2181, section 8).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ttl(u32);

impl Ttl {
    /// The longest a record may be cached.
    pub const MAX: Self = Self(0x7FFF_FFFF);

    /// `seconds`, or [`Ttl::MAX`] if it is more than that.
    pub const fn from_secs(seconds: u32) -> Self {
        if seconds > Self::MAX.0 {
            Self::MAX
        } else {
            Self(seconds)
        }
    }

    /// The number of seconds.
    pub const fn as_secs(self) -> u32 {
        self.0
    }
}

/// An Extended DNS Error's info code (RFC 8914): why an answer is what it
/// is, for `dig` and the clients that read it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExtendedError(pub u16);

impl ExtendedError {
    /// The name is on a blocklist.
    pub const BLOCKED: Self = Self(15);
}

/// What an answer made here repeats of the query it answers, beside the ID
/// and the question.
///
/// That is the RD and CD bits, and whether it had an OPT record (and with
/// which DO bit): four bytes, so that it can be kept while the query waits
/// for the resolver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Echo {
    /// The query's RD and CD bits, where they sit in the header.
    pub(crate) flags: u16,
    pub(crate) edns: Option<Edns>,
}

/// The query an answer is written for: all that [`Reply::write`] needs of
/// it, so that an answer can be made after the packet itself is gone.
#[derive(Clone, Copy, Debug)]
pub struct Asked<'a> {
    /// The asker's ID.
    pub id: u16,
    /// What is repeated of its header and OPT record.
    pub echo: Echo,
    /// Its question, as it was on the wire: name, type and class.
    pub question: &'a [u8],
}

/// The answer section of a [`Reply`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// No records.
    Empty,
    /// One A record.
    A([u8; 4]),
    /// One AAAA record.
    Aaaa([u8; 16]),
    /// The HINFO record of RFC 8482, the whole answer to a query for ANY.
    Hinfo,
}

/// The authority section of a [`Reply`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Authority {
    /// No records.
    Empty,
    /// A SOA record, which is what makes an empty or NXDOMAIN answer
    /// cacheable for the reply's time to live (RFC 2308).
    Soa,
}

/// The buffer handed to [`Reply::write`] is smaller than the reply.
/// [`REPLY_MAX`] bytes are always enough.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BufferTooSmall;

impl fmt::Display for BufferTooSmall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the buffer is smaller than the reply")
    }
}

impl core::error::Error for BufferTooSmall {}

/// An answer made by the filter itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reply {
    /// The response code.
    pub rcode: Rcode,
    /// The answer section.
    pub answer: Answer,
    /// The authority section.
    pub authority: Authority,
    /// How long every record of the reply may be cached.
    pub ttl: Ttl,
    /// The reason, sent only to a query that carried an OPT record.
    pub extended_error: Option<ExtendedError>,
}

impl Reply {
    /// Writes this reply to the query `asked` describes into `buffer` and
    /// returns its length.
    ///
    /// The header answers the query's ID and copies its RD and CD bits; the
    /// question is echoed byte for byte, so its case is kept. An OPT record
    /// is added if, and only if, the query had one.
    ///
    /// # Errors
    ///
    /// [`BufferTooSmall`] if `buffer` is shorter than the reply.
    pub fn write(&self, asked: &Asked<'_>, buffer: &mut [u8]) -> Result<usize, BufferTooSmall> {
        let mut out = Writer { buffer, used: 0 };
        let flags = flag::RESPONSE
            | flag::RECURSION_AVAILABLE
            | asked.echo.flags
            | u16::from(self.rcode.0) & flag::RCODE;
        out.u16(asked.id)?;
        out.u16(flags)?;
        out.u16(1)?;
        out.u16(u16::from(self.answer != Answer::Empty))?;
        out.u16(u16::from(self.authority != Authority::Empty))?;
        out.u16(u16::from(asked.echo.edns.is_some()))?;
        out.put(asked.question)?;

        match self.answer {
            Answer::Empty => {}
            Answer::A(address) => self.record(&mut out, RecordType::A, &[&address])?,
            Answer::Aaaa(address) => self.record(&mut out, RecordType::AAAA, &[&address])?,
            // CPU "RFC8482", OS "": RFC 8482, 4.2
            Answer::Hinfo => self.record(&mut out, RecordType::HINFO, &[b"\x07RFC8482\x00"])?,
        }
        if self.authority == Authority::Soa {
            // MNAME: the question's name. RNAME: the root, which stands for
            // "no mailbox". Then serial, refresh, retry, expire, and the
            // minimum, which is what caps a negative answer's life.
            let numbers = [1, 3600, 600, 86400, self.ttl.0].map(u32::to_be_bytes);
            let [serial, refresh, retry, expire, minimum] = &numbers;
            let data: [&[u8]; 7] = [
                &QUESTION_NAME,
                &[0],
                serial,
                refresh,
                retry,
                expire,
                minimum,
            ];
            self.record(&mut out, RecordType::SOA, &data)?;
        }
        if let Some(edns) = asked.echo.edns {
            out.opt(edns)?;
            match self.extended_error {
                None => out.u16(0)?,
                Some(ExtendedError(code)) => {
                    out.u16(6)?;
                    out.u16(OPTION_EXTENDED_ERROR)?;
                    out.u16(2)?;
                    out.u16(code)?;
                }
            }
        }
        Ok(out.used)
    }

    /// Writes one record owned by the question's name, in the Internet
    /// class, its data the `data` pieces one after another.
    fn record(
        &self,
        out: &mut Writer<'_>,
        kind: RecordType,
        data: &[&[u8]],
    ) -> Result<(), BufferTooSmall> {
        let size = data.iter().map(|piece| piece.len()).sum::<usize>();
        out.put(&QUESTION_NAME)?;
        out.u16(kind.0)?;
        out.u16(Class::IN.0)?;
        out.put(&self.ttl.0.to_be_bytes())?;
        out.u16(u16::try_from(size).map_err(|_| BufferTooSmall)?)?;
        data.iter().try_for_each(|piece| out.put(piece))
    }
}

/// Appends to a buffer, refusing what does not fit.
pub(crate) struct Writer<'b> {
    pub(crate) buffer: &'b mut [u8],
    pub(crate) used: usize,
}

impl Writer<'_> {
    pub(crate) fn put(&mut self, bytes: &[u8]) -> Result<(), BufferTooSmall> {
        let end = self.used.checked_add(bytes.len()).ok_or(BufferTooSmall)?;
        self.buffer
            .get_mut(self.used..end)
            .ok_or(BufferTooSmall)?
            .copy_from_slice(bytes);
        self.used = end;
        Ok(())
    }

    pub(crate) fn u16(&mut self, value: u16) -> Result<(), BufferTooSmall> {
        self.put(&value.to_be_bytes())
    }

    /// An OPT record up to its data's length: the root, OPT, our payload
    /// size as the class, then extended rcode 0, version 0 and the flags
    /// as the time to live.
    pub(crate) fn opt(&mut self, edns: Edns) -> Result<(), BufferTooSmall> {
        self.put(&[0])?;
        self.u16(RecordType::OPT.0)?;
        self.u16(UDP_PAYLOAD)?;
        self.put(&[0, 0, if edns.dnssec_ok() { 0x80 } else { 0 }, 0])
    }
}
