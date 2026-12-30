//! An mDNS message read in full, and written afresh.
//!
//! Nothing of a packet is
//! forwarded as it came: its names are read out (compression undone) and
//! written again, so a record left out can't leave a pointer into it.

use std::collections::HashMap;

use mfdns_wire::{Entry, Message};
pub use mfdns_wire::{Name, Section};

use super::model::MAX_PAYLOAD;

/// Set in a response's flags.
pub const RESPONSE: u16 = 0x8000;
/// The opcode and the response code: anything but zero is ignored
/// (RFC 6762, 18.3 and 18.11).
const OPCODE_AND_RCODE: u16 = 0x780f;
/// The most questions and records read from one message: far above what a
/// device sends, and what bounds the work one packet costs.
pub const MAX_ENTRIES: usize = 512;

/// Record types.
pub mod kind {
    pub const A: u16 = 1;
    pub const PTR: u16 = 12;
    pub const TXT: u16 = 16;
    pub const AAAA: u16 = 28;
    pub const SRV: u16 = 33;
    pub const ANY: u16 = 255;
}

#[derive(Debug, Clone)]
pub struct Question {
    pub name: Name,
    pub kind: u16,
    /// With the top bit: a unicast answer is asked for.
    pub class: u16,
}

/// A record's data: what comes before a name in it, that name, and what
/// comes after. Data with no name is all `head`.
#[derive(Debug, Clone)]
pub struct Data<'a> {
    pub head: &'a [u8],
    pub name: Option<Name>,
    pub tail: &'a [u8],
}

#[derive(Debug, Clone)]
pub struct Record<'a> {
    pub section: Section,
    pub name: Name,
    pub kind: u16,
    /// With the top bit: other copies of the record are flushed.
    pub class: u16,
    pub ttl: u32,
    pub data: Data<'a>,
}

#[derive(Debug, Clone)]
pub struct Packet<'a> {
    pub id: u16,
    pub flags: u16,
    pub questions: Vec<Question>,
    /// Answers, then authorities, then additionals.
    pub records: Vec<Record<'a>>,
}

/// Where the name sits in a type's data.
enum Shape {
    /// None, or none that may be compressed: copied as it is.
    Opaque,
    /// An address of this many bytes.
    Address(usize),
    /// This many bytes, then a name that ends the data.
    Named(usize),
    /// A name, then more (NSEC).
    NameFirst,
    /// Names this reflector doesn't rewrite (SOA and the mail records of
    /// RFC 1035): no device announces them by multicast.
    Dropped,
}

const fn shape(kind: u16) -> Shape {
    match kind {
        kind::A => Shape::Address(4),
        kind::AAAA => Shape::Address(16),
        // NS, CNAME, PTR, DNAME
        2 | 5 | kind::PTR | 39 => Shape::Named(0),
        // MX, AFSDB, RT, KX
        15 | 18 | 21 | 36 => Shape::Named(2),
        kind::SRV => Shape::Named(6),
        // NSEC
        47 => Shape::NameFirst,
        // MD, MF, SOA, MB, MG, MR, MINFO, RP, PX
        3 | 4 | 6 | 7 | 8 | 9 | 14 | 17 | 26 => Shape::Dropped,
        _ => Shape::Opaque,
    }
}

/// A record's data taken apart; `Ok(None)` for a record to leave out, `Err`
/// for one that makes the whole message untrustworthy.
fn data<'a>(packet: &[u8], kind: u16, data: &'a [u8], at: usize) -> Result<Option<Data<'a>>, ()> {
    let opaque = Data {
        head: data,
        name: None,
        tail: &[],
    };
    let (skip, ends_data) = match shape(kind) {
        Shape::Opaque => return Ok(Some(opaque)),
        Shape::Address(size) => return Ok((data.len() == size).then_some(opaque)),
        Shape::Dropped => return Ok(None),
        Shape::Named(skip) => (skip, true),
        Shape::NameFirst => (0, false),
    };
    let head = data.get(..skip).ok_or(())?;
    let start = at.checked_add(skip).ok_or(())?;
    let (name, end) = Name::read(packet, start).map_err(drop)?;
    // where the name ends within the data
    let used = end.checked_sub(at).ok_or(())?;
    let tail = data.get(used..).ok_or(())?;
    if ends_data && !tail.is_empty() {
        return Err(());
    }
    Ok(Some(Data {
        head,
        name: Some(name),
        tail,
    }))
}

/// `packet` as a standard mDNS query or response, or `None` for anything
/// cut short, malformed or with more than [`MAX_ENTRIES`] entries.
pub fn parse(packet: &[u8]) -> Option<Packet<'_>> {
    if packet.len() > MAX_PAYLOAD {
        return None;
    }
    let message = Message::parse(packet)?;
    if message.flags() & OPCODE_AND_RCODE != 0 {
        return None;
    }
    let mut out = Packet {
        id: message.id(),
        flags: message.flags(),
        questions: Vec::new(),
        records: Vec::new(),
    };
    for (i, entry) in message.entries().enumerate() {
        if i >= MAX_ENTRIES {
            return None;
        }
        match entry.ok()? {
            Entry::Question { name, kind, class } => out.questions.push(Question {
                name,
                kind: kind.0,
                class: class.0,
            }),
            Entry::Record {
                section,
                name,
                kind,
                class,
                ttl,
                data: bytes,
                data_at,
            } => {
                if let Some(data) = data(packet, kind.0, bytes, data_at).ok()? {
                    out.records.push(Record {
                        section,
                        name,
                        kind: kind.0,
                        class: class.0,
                        ttl,
                        data,
                    });
                }
            }
        }
    }
    Some(out)
}

/// A message being written, and where each name in it starts, so a name
/// (or its end) written again is a pointer.
struct Writer {
    out: Vec<u8>,
    names: HashMap<Vec<u8>, u16>,
}

impl Writer {
    fn u16(&mut self, n: u16) {
        self.out.extend_from_slice(&n.to_be_bytes());
    }

    fn name(&mut self, name: &Name) -> Option<()> {
        let mut rest = name.as_wire();
        while let Some((&length, _)) = rest.split_first().filter(|(l, _)| **l != 0) {
            if let Some(&at) = self.names.get(rest) {
                self.u16(0xc000 | at);
                return Some(());
            }
            // a pointer reaches 14 bits
            if let Some(at) = u16::try_from(self.out.len()).ok().filter(|&a| a < 0x4000) {
                let _ = self.names.insert(rest.to_vec(), at);
            }
            let (label, after) = rest.split_at_checked(usize::from(length).checked_add(1)?)?;
            self.out.extend_from_slice(label);
            rest = after;
        }
        self.out.push(0);
        Some(())
    }

    fn record(&mut self, record: &Record<'_>) -> Option<()> {
        self.name(&record.name)?;
        self.u16(record.kind);
        self.u16(record.class);
        self.out.extend_from_slice(&record.ttl.to_be_bytes());
        let length_at = self.out.len();
        self.u16(0);
        self.out.extend_from_slice(record.data.head);
        if let Some(name) = &record.data.name {
            self.name(name)?;
        }
        self.out.extend_from_slice(record.data.tail);
        let length = self.out.len().checked_sub(length_at)?.checked_sub(2)?;
        let length = u16::try_from(length).ok()?.to_be_bytes();
        self.out
            .get_mut(length_at..length_at.checked_add(2)?)?
            .copy_from_slice(&length);
        Some(())
    }
}

/// The message in wire form; `None` when it wouldn't fit in one.
pub fn write(packet: &Packet<'_>) -> Option<Vec<u8>> {
    let count = |section| {
        let n = packet
            .records
            .iter()
            .filter(|r| r.section == section)
            .count();
        u16::try_from(n).ok()
    };
    let mut w = Writer {
        out: Vec::with_capacity(512),
        names: HashMap::new(),
    };
    w.u16(packet.id);
    w.u16(packet.flags);
    w.u16(u16::try_from(packet.questions.len()).ok()?);
    w.u16(count(Section::Answer)?);
    w.u16(count(Section::Authority)?);
    w.u16(count(Section::Additional)?);
    for q in &packet.questions {
        w.name(&q.name)?;
        w.u16(q.kind);
        w.u16(q.class);
    }
    for record in &packet.records {
        w.record(record)?;
        // stops a swollen one early
        if w.out.len() > MAX_PAYLOAD {
            return None;
        }
    }
    (w.out.len() <= MAX_PAYLOAD).then_some(w.out)
}

#[cfg(test)]
pub(crate) mod tests;
