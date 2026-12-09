//! gzip (RFC 1952), read as it arrives: the header, the deflate stream
//! (`miniz_oxide`), and the trailer's CRC-32 and length, which say the
//! stream arrived whole and unchanged.
//!
//! One member, as HTTP's `Content-Encoding: gzip` sends: anything after
//! its trailer is an error, as is a stream that ends before it.

use miniz_oxide::inflate::stream::{InflateState, inflate};
use miniz_oxide::{DataFormat, MZFlush, MZStatus};

/// The two octets every gzip stream starts with.
pub(crate) const MAGIC: [u8; 2] = [0x1F, 0x8B];

/// The header's fixed part: magic, method, flags, time, extra flags, OS.
const FIXED: usize = 10;

/// The longest header taken: names and comments are not that long.
const HEADER_MAX: usize = 64 * 1024;

/// The trailer: CRC-32 and the length modulo 2^32, low octet first.
const TRAILER: usize = 8;

/// Octets written out of the inflater at a time.
const OUT: usize = 64 * 1024;

// the header's flags
const FHCRC: u8 = 0x02;
const FEXTRA: u8 = 0x04;
const FNAME: u8 = 0x08;
const FCOMMENT: u8 = 0x10;
const RESERVED: u8 = 0xE0;

/// Why bytes are not a gzip stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GzipError {
    /// A header that is not gzip's, or is longer than any real one.
    Header,
    /// The deflate stream is damaged.
    Data,
    /// The trailer does not match what was inflated.
    Trailer,
    /// The stream ended before its trailer.
    Truncated,
    /// Bytes after the trailer.
    Trailing,
}

/// Where the reader is in the stream.
enum Part {
    /// Gathering the header, which is complete once it parses.
    Header(Vec<u8>),
    /// Inflating.
    Data,
    /// Gathering the trailer.
    Trailer(Vec<u8>),
    /// Read whole and checked.
    Done,
}

/// A gzip stream being read.
pub(crate) struct Gunzip {
    part: Part,
    state: Box<InflateState>,
    out: Vec<u8>,
    crc: u32,
    len: u32,
}

/// The length of the complete header at the start of `bytes`, `None` if
/// more is needed.
fn header_len(bytes: &[u8]) -> Result<Option<usize>, GzipError> {
    let Some(fixed) = bytes.first_chunk::<FIXED>() else {
        return Ok(None);
    };
    let [m0, m1, method, flags, ..] = *fixed;
    if [m0, m1] != MAGIC || method != 8 || flags & RESERVED != 0 {
        return Err(GzipError::Header);
    }
    let mut at = FIXED;
    if flags & FEXTRA != 0 {
        let Some(xlen) = bytes.get(at..).and_then(<[u8]>::first_chunk::<2>) else {
            return Ok(None);
        };
        at = at
            .saturating_add(2)
            .saturating_add(usize::from(u16::from_le_bytes(*xlen)));
    }
    for flag in [FNAME, FCOMMENT] {
        if flags & flag != 0 {
            let Some(end) = bytes
                .get(at..)
                .and_then(|rest| rest.iter().position(|octet| *octet == 0))
            else {
                return Ok(None);
            };
            at = at.saturating_add(end).saturating_add(1);
        }
    }
    if flags & FHCRC != 0 {
        at = at.saturating_add(2);
    }
    Ok((bytes.len() >= at).then_some(at))
}

impl Gunzip {
    pub(crate) fn new() -> Self {
        Self {
            part: Part::Header(Vec::new()),
            state: InflateState::new_boxed(DataFormat::Raw),
            out: vec![0; OUT],
            crc: 0,
            len: 0,
        }
    }

    /// Reads the next `bytes` of the stream, handing what they inflate to
    /// `take`.
    pub(crate) fn feed(
        &mut self,
        mut bytes: &[u8],
        take: &mut dyn FnMut(&[u8]),
    ) -> Result<(), GzipError> {
        while !bytes.is_empty() {
            match &mut self.part {
                Part::Header(held) => {
                    // one octet more than any header: enough to know it is too long
                    let room = HEADER_MAX.saturating_add(1).saturating_sub(held.len());
                    let (now, later) = bytes.split_at(bytes.len().min(room));
                    let before = held.len();
                    held.extend_from_slice(now);
                    match header_len(held)? {
                        Some(len) => {
                            // what came after the header is the data's
                            let used = len.saturating_sub(before);
                            bytes = bytes.get(used..).unwrap_or_default();
                            self.part = Part::Data;
                        }
                        None if held.len() > HEADER_MAX => return Err(GzipError::Header),
                        None => bytes = later,
                    }
                }
                Part::Data => bytes = self.inflate(bytes, take)?,
                Part::Trailer(held) => {
                    let room = TRAILER.saturating_sub(held.len());
                    let (now, later) = bytes.split_at(bytes.len().min(room));
                    held.extend_from_slice(now);
                    bytes = later;
                    if let Some(trailer) = held.first_chunk::<TRAILER>() {
                        let (crc, len) = trailer.split_at(4);
                        if crc != self.crc.to_le_bytes() || len != self.len.to_le_bytes() {
                            return Err(GzipError::Trailer);
                        }
                        self.part = Part::Done;
                    }
                }
                Part::Done => return Err(GzipError::Trailing),
            }
        }
        Ok(())
    }

    /// Inflates from `bytes`; returns what is left once the deflate
    /// stream ends (the trailer's).
    fn inflate<'b>(
        &mut self,
        mut bytes: &'b [u8],
        take: &mut dyn FnMut(&[u8]),
    ) -> Result<&'b [u8], GzipError> {
        loop {
            let result = inflate(&mut self.state, bytes, &mut self.out, MZFlush::None);
            let written = self.out.get(..result.bytes_written).unwrap_or_default();
            if !written.is_empty() {
                self.crc = crc32(self.crc, written);
                // modulo 2^32, as the trailer has it; a piece is at most `OUT`
                let added = u32::try_from(written.len()).unwrap_or(u32::MAX);
                self.len = self.len.wrapping_add(added);
                take(written);
            }
            bytes = bytes.get(result.bytes_consumed..).unwrap_or_default();
            match result.status {
                Ok(MZStatus::StreamEnd) => {
                    self.part = Part::Trailer(Vec::with_capacity(TRAILER));
                    return Ok(bytes);
                }
                // more output may be waiting even with the input used up
                Ok(_) if result.bytes_written == self.out.len() => {}
                Ok(_) if bytes.is_empty() => return Ok(bytes),
                Ok(_) => {}
                // `Buf`: no progress is possible without more input
                Err(_) if bytes.is_empty() && result.bytes_written == 0 => return Ok(bytes),
                Err(_) => return Err(GzipError::Data),
            }
        }
    }

    /// The stream has ended: it must have been whole.
    pub(crate) const fn finish(&self) -> Result<(), GzipError> {
        match self.part {
            Part::Done => Ok(()),
            _ => Err(GzipError::Truncated),
        }
    }
}

/// CRC-32 (IEEE 802.3, reflected), eight tables made at compile time:
/// table 0 is the CRC of each octet, and table `t` that of an octet
/// followed by `t` zero octets, so eight octets are taken at a time
/// ("slicing by eight"). Every list is checked by it as it is inflated,
/// tens of megabytes at an update; an octet at a time, each step waits
/// on the one before, eight at a time they are looked up side by side.
#[expect(
    clippy::indexing_slicing,
    reason = "made at compile time, where an index out of bounds fails the build: n runs to 255, t to 7"
)]
#[expect(
    clippy::as_conversions,
    reason = "an octet's value as an index, at compile time, where `usize::from` cannot run"
)]
const CRC_TABLES: [[u32; 256]; 8] = {
    let mut tables = [[0_u32; 256]; 8];
    let (mut n, mut value) = (0_usize, 0_u32);
    while n < 256 {
        let mut c = value;
        let mut bit = 0;
        while bit < 8 {
            c = if c & 1 == 1 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            bit += 1;
        }
        tables[0][n] = c;
        n += 1;
        value += 1;
    }
    let mut t = 1;
    while t < 8 {
        n = 0;
        while n < 256 {
            let before = tables[t - 1][n];
            tables[t][n] = (before >> 8) ^ tables[0][(before & 0xFF) as usize];
            n += 1;
        }
        t += 1;
    }
    tables
};

/// Entry `octet` of table `table`.
fn crc_entry(table: usize, octet: u8) -> u32 {
    CRC_TABLES
        .get(table)
        .and_then(|entries| entries.get(usize::from(octet)))
        .copied()
        .unwrap_or(0)
}

/// `crc` carried on over `bytes`.
pub(crate) fn crc32(crc: u32, bytes: &[u8]) -> u32 {
    let mut c = !crc;
    let (eights, rest) = bytes.as_chunks::<8>();
    for eight in eights {
        let [o0, o1, o2, o3, o4, o5, o6, o7] = *eight;
        let [l0, l1, l2, l3] = (c ^ u32::from_le_bytes([o0, o1, o2, o3])).to_le_bytes();
        c = crc_entry(7, l0)
            ^ crc_entry(6, l1)
            ^ crc_entry(5, l2)
            ^ crc_entry(4, l3)
            ^ crc_entry(3, o4)
            ^ crc_entry(2, o5)
            ^ crc_entry(1, o6)
            ^ crc_entry(0, o7);
    }
    for octet in rest {
        let [low, ..] = c.to_le_bytes();
        c = crc_entry(0, low ^ *octet) ^ (c >> 8);
    }
    !c
}
