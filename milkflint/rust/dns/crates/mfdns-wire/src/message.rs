//! Any message, section by section: for code that passes records on rather
//! than answering them (multicast DNS between two networks, where a message
//! may hold many questions, or none, and records in every section).

use crate::name::{Name, NameError};
use crate::reader::{HEADER_LEN, Header, Reader};
use crate::{Class, RecordType};

/// The section a record is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    /// Records that answer (in a query: the answers the asker knows).
    Answer,
    /// The authority section.
    Authority,
    /// Records that save asking again.
    Additional,
}

/// One question or record, its names read and its bytes bounds-checked.
#[derive(Clone, Debug)]
pub enum Entry<'a> {
    /// A question.
    Question {
        /// What is asked about.
        name: Name,
        /// The record type asked for.
        kind: RecordType,
        /// The class field as sent: multicast DNS uses its top bit.
        class: Class,
    },
    /// A resource record.
    Record {
        /// Where it is.
        section: Section,
        /// Its owner.
        name: Name,
        /// Its type.
        kind: RecordType,
        /// The class field as sent: multicast DNS uses its top bit.
        class: Class,
        /// Its time to live, in seconds.
        ttl: u32,
        /// Its data, uninterpreted: a name in it may point elsewhere in
        /// the message.
        data: &'a [u8],
        /// Where the data starts in the message, to read such a name.
        data_at: usize,
    },
}

/// A message with a whole header; the rest is checked as it is walked.
#[derive(Clone, Copy, Debug)]
pub struct Message<'a> {
    packet: &'a [u8],
    header: Header,
}

impl<'a> Message<'a> {
    /// `None` when `packet` is shorter than a header.
    pub fn parse(packet: &'a [u8]) -> Option<Self> {
        let header = Header::read(packet)?;
        Some(Self { packet, header })
    }

    /// The ID.
    pub const fn id(&self) -> u16 {
        self.header.id
    }

    /// The header's second word: QR, opcode, AA, TC, RD, RA, Z, RCODE.
    pub const fn flags(&self) -> u16 {
        self.header.flags
    }

    /// The number of questions the header claims.
    pub const fn questions(&self) -> u16 {
        self.header.questions
    }

    /// Every question, then every record, as the header counts them. The
    /// first one that cannot be read is the last item.
    pub const fn entries(&self) -> Entries<'a> {
        Entries {
            packet: self.packet,
            reader: Reader::new(self.packet, HEADER_LEN),
            questions: self.header.questions,
            records: [
                self.header.answers,
                self.header.authorities,
                self.header.additionals,
            ],
            failed: false,
        }
    }
}

/// The questions and records of a [`Message`].
#[derive(Clone, Debug)]
pub struct Entries<'a> {
    packet: &'a [u8],
    reader: Reader<'a>,
    questions: u16,
    /// Left in the answer, authority and additional sections.
    records: [u16; 3],
    failed: bool,
}

impl<'a> Entries<'a> {
    fn question(&mut self) -> Result<Entry<'a>, NameError> {
        let name = self.reader.name()?;
        let kind = RecordType(self.reader.u16().ok_or(NameError::Truncated)?);
        let class = Class(self.reader.u16().ok_or(NameError::Truncated)?);
        Ok(Entry::Question { name, kind, class })
    }

    fn record(&mut self, section: Section) -> Result<Entry<'a>, NameError> {
        // the owner twice over: skipped with the record, then read
        let start = self.reader.position();
        let record = self.reader.record()?;
        let (name, _) = Name::read(self.packet, start)?;
        let data = self
            .packet
            .get(record.data..record.data_end)
            .ok_or(NameError::Truncated)?;
        Ok(Entry::Record {
            section,
            name,
            kind: record.kind,
            class: record.class,
            ttl: record.ttl,
            data,
            data_at: record.data,
        })
    }
}

impl<'a> Iterator for Entries<'a> {
    type Item = Result<Entry<'a>, NameError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.failed {
            return None;
        }
        let entry = if let Some(left) = self.questions.checked_sub(1) {
            self.questions = left;
            self.question()
        } else {
            let sections = [Section::Answer, Section::Authority, Section::Additional];
            let (left, section) = self
                .records
                .iter_mut()
                .zip(sections)
                .find(|(left, _)| **left > 0)?;
            *left = left.saturating_sub(1);
            self.record(section)
        };
        self.failed = entry.is_err();
        Some(entry)
    }
}

#[cfg(test)]
mod tests {
    use std::string::String;
    use std::vec::Vec;

    use super::*;

    /// A response: one question, a PTR in answers, an A in additionals
    /// whose owner points at the question's name.
    fn message() -> Vec<u8> {
        [
            b"\x00\x07\x84\x00\x00\x01\x00\x01\x00\x00\x00\x01".as_slice(),
            b"\x01a\x05local\x00\x00\x0c\x80\x01",
            b"\xc0\x0c\x00\x0c\x00\x01\x00\x00\x00\x78\x00\x02\xc0\x0c",
            b"\xc0\x0c\x00\x01\x80\x01\x00\x00\x00\x05\x00\x04\x0a\x00\x00\x01",
        ]
        .concat()
    }

    fn walk(packet: &[u8]) -> Vec<Result<String, NameError>> {
        Message::parse(packet)
            .unwrap()
            .entries()
            .map(|e| {
                e.map(|e| match e {
                    Entry::Question { name, kind, class } => {
                        std::format!("q {name} {} {:x}", kind.0, class.0)
                    }
                    Entry::Record {
                        section,
                        name,
                        kind,
                        class,
                        ttl,
                        data,
                        data_at,
                    } => std::format!(
                        "{section:?} {name} {} {:x} {ttl} {} @{data_at}",
                        kind.0,
                        class.0,
                        data.len()
                    ),
                })
            })
            .collect()
    }

    #[test]
    fn every_section_in_order() {
        let packet = message();
        let m = Message::parse(&packet).unwrap();
        assert_eq!((m.id(), m.flags(), m.questions()), (7, 0x8400, 1));
        assert_eq!(
            walk(&packet),
            [
                Ok(String::from("q a.local. 12 8001")),
                Ok(String::from("Answer a.local. 12 1 120 2 @37")),
                Ok(String::from("Additional a.local. 1 8001 5 4 @51")),
            ]
        );
    }

    /// A probe for a name in multicast DNS says in its authority section
    /// what it is about to claim (RFC 6762, 8.2).
    #[test]
    fn records_between_the_answers_and_the_additional_ones_are_the_authority_section() {
        let probe = [
            b"\x00\x00\x00\x00\x00\x01\x00\x00\x00\x02\x00\x01".as_slice(),
            b"\x01a\x05local\x00\x00\xff\x00\x01",
            b"\xc0\x0c\x00\x01\x00\x01\x00\x00\x00\x78\x00\x04\x0a\x00\x00\x01",
            b"\xc0\x0c\x00\x10\x00\x01\x00\x00\x00\x78\x00\x01\x00",
            b"\x00\x00\x29\x05\xa0\x00\x00\x00\x00\x00\x00",
        ]
        .concat();
        assert_eq!(
            walk(&probe),
            [
                Ok(String::from("q a.local. 255 1")),
                Ok(String::from("Authority a.local. 1 1 120 4 @37")),
                Ok(String::from("Authority a.local. 16 1 120 1 @53")),
                Ok(String::from("Additional . 41 5a0 0 0 @65")),
            ]
        );
    }

    #[test]
    fn multicast_dns_can_announce_without_a_question_or_ask_for_both_addresses() {
        let announcement = [
            b"\x00\x00\x84\x00\x00\x00\x00\x01\x00\x00\x00\x00".as_slice(),
            b"\x01a\x05local\x00\x00\x01\x80\x01\x00\x00\x00\x78\x00\x04\x0a\x00\x00\x01",
        ]
        .concat();
        assert_eq!(Message::parse(&announcement).unwrap().questions(), 0);
        assert_eq!(
            walk(&announcement),
            [Ok(String::from("Answer a.local. 1 8001 120 4 @31"))]
        );

        let request = [
            b"\x00\x00\x00\x00\x00\x02\x00\x00\x00\x00\x00\x00".as_slice(),
            b"\x01a\x05local\x00\x00\x01\x00\x01",
            b"\xc0\x0c\x00\x1c\x00\x01",
        ]
        .concat();
        assert_eq!(Message::parse(&request).unwrap().questions(), 2);
        assert_eq!(
            walk(&request),
            [
                Ok(String::from("q a.local. 1 1")),
                Ok(String::from("q a.local. 28 1")),
            ]
        );
    }

    #[test]
    fn the_first_bad_one_ends_it() {
        let packet = message();
        for cut in 12..packet.len() {
            let read = walk(&packet[..cut]);
            assert_eq!(read.last(), Some(&Err(NameError::Truncated)), "{cut}");
            assert_eq!(read.iter().filter(|e| e.is_err()).count(), 1, "{cut}");
        }
        // more records claimed than are there
        let mut over = packet;
        over[6..8].copy_from_slice(&[0xff, 0xff]);
        assert!(walk(&over).last().unwrap().is_err());
        assert!(Message::parse(&over[..11]).is_none());
    }
}
