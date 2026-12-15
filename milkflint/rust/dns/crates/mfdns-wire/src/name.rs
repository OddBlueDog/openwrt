//! Domain names in wire form (RFC 1035, 3.1 and 4.1.4).

use core::fmt;

use crate::reader::HEADER_LEN;

/// The most octets a name takes on the wire, its root label included
/// (RFC 1035, 2.3.4).
pub const MAX_NAME: usize = 255;

/// The most octets in one label.
pub const MAX_LABEL: usize = 63;

/// The two high bits of a length octet that make it a compression pointer.
const POINTER: u8 = 0xC0;

/// Why bytes are not a domain name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameError {
    /// The bytes end inside the name.
    Truncated,
    /// A length octet uses the reserved `01` or `10` high bits.
    LabelType,
    /// A compression pointer does not point strictly backwards, to before
    /// the stretch of the name being read and after the header. Refusing
    /// anything else is what bounds the work and rules out loops.
    Pointer,
    /// More than 255 octets once uncompressed.
    TooLong,
    /// Text with an empty label, or one of more than 63 octets.
    Label,
}

impl fmt::Display for NameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Truncated => "the bytes end inside the name",
            Self::LabelType => "a label of a reserved type",
            Self::Pointer => "a compression pointer that does not point backwards",
            Self::TooLong => "a name of more than 255 octets",
            Self::Label => "an empty label or one of more than 63 octets",
        })
    }
}

impl core::error::Error for NameError {}

/// A domain name: validated, uncompressed, in wire form, case kept as it
/// arrived.
///
/// Holding one is the proof that its labels are 1 to 63 octets each and
/// that the whole is at most 255 with the root label. It owns its octets
/// (a compressed name is scattered over its message), so it is some 256
/// bytes: pass it by reference.
#[derive(Clone)]
pub struct Name {
    /// Octets used in `wire`, the root label's zero included: 1 to 255.
    len: u8,
    wire: [u8; MAX_NAME],
}

impl Name {
    /// The root: no labels.
    pub const ROOT: Self = Self {
        len: 1,
        wire: [0; MAX_NAME],
    };

    /// Reads the name that starts at `start` in `message`, following
    /// compression pointers, and returns it with the offset just past where
    /// it sat at `start` (past the first pointer, if it has one).
    ///
    /// # Errors
    ///
    /// [`NameError`] when the bytes are not a name. A pointer must land
    /// after the 12-byte header and before the stretch being read, so the
    /// first name of a message cannot hold one.
    pub fn read(message: &[u8], start: usize) -> Result<(Self, usize), NameError> {
        let mut wire = [0_u8; MAX_NAME];
        let (len, end) = Self::walk(message, start, Some(&mut wire))?;
        Ok((Self { len, wire }, end))
    }

    /// Validate a possibly compressed name without materializing it,
    /// returning the offset immediately after the name in the packet.
    ///
    /// # Errors
    /// The same [`NameError`] as [`Self::read`].
    pub fn validate(message: &[u8], start: usize) -> Result<usize, NameError> {
        Self::walk(message, start, None).map(|(_, end)| end)
    }

    fn walk(
        message: &[u8],
        start: usize,
        mut wire: Option<&mut [u8; MAX_NAME]>,
    ) -> Result<(u8, usize), NameError> {
        let mut used = 0_usize;
        let mut at = start;
        // a pointer must land before this: it only ever moves down
        let mut stretch = start;
        let mut resume = None;
        loop {
            let (&first, rest) = message
                .get(at..)
                .and_then(<[u8]>::split_first)
                .ok_or(NameError::Truncated)?;
            if first == 0 {
                // `used` is at most 254 here: every label left room for this
                let len = u8::try_from(used.saturating_add(1)).map_err(|_| NameError::TooLong)?;
                let end = resume.unwrap_or_else(|| at.saturating_add(1));
                return Ok((len, end));
            }
            if first & POINTER == POINTER {
                let &low = rest.first().ok_or(NameError::Truncated)?;
                let target = usize::from(u16::from_be_bytes([first & !POINTER, low]));
                if target < HEADER_LEN || target >= stretch {
                    return Err(NameError::Pointer);
                }
                if resume.is_none() {
                    resume = Some(at.saturating_add(2));
                }
                at = target;
                stretch = target;
                continue;
            }
            if first & POINTER != 0 {
                return Err(NameError::LabelType);
            }
            // a length octet and that many octets of label
            let size = usize::from(first).saturating_add(1);
            let label = message
                .get(at..)
                .and_then(|from| from.get(..size))
                .ok_or(NameError::Truncated)?;
            let end = used.saturating_add(size);
            // the root label's octet has to fit after it
            if end >= MAX_NAME {
                return Err(NameError::TooLong);
            }
            if let Some(out) = &mut wire {
                out.get_mut(used..end)
                    .ok_or(NameError::TooLong)?
                    .copy_from_slice(label);
            }
            used = end;
            at = at.saturating_add(size);
        }
    }

    /// Reads a name as people type it: labels joined by dots, with or
    /// without the final dot; `.` or nothing is the root. Octets are taken
    /// as they are (no `\` escapes), so a label cannot hold a dot.
    ///
    /// # Errors
    ///
    /// [`NameError::Label`] for an empty label or one over 63 octets,
    /// [`NameError::TooLong`] over 255 octets in wire form.
    pub fn from_text(text: &[u8]) -> Result<Self, NameError> {
        let text = text.strip_suffix(b".").unwrap_or(text);
        if text.is_empty() {
            return Ok(Self::ROOT);
        }
        let mut wire = [0_u8; MAX_NAME];
        let mut used = 0_usize;
        for label in text.split(|octet| *octet == b'.') {
            let size = u8::try_from(label.len())
                .ok()
                .filter(|size| (1..=MAX_LABEL).contains(&usize::from(*size)))
                .ok_or(NameError::Label)?;
            let start = used.saturating_add(1);
            let end = start.saturating_add(label.len());
            if end >= MAX_NAME {
                return Err(NameError::TooLong);
            }
            *wire.get_mut(used).ok_or(NameError::TooLong)? = size;
            wire.get_mut(start..end)
                .ok_or(NameError::TooLong)?
                .copy_from_slice(label);
            used = end;
        }
        let len = u8::try_from(used.saturating_add(1)).map_err(|_| NameError::TooLong)?;
        Ok(Self { len, wire })
    }

    /// The name's octets on the wire: each label behind its length, then
    /// the root label's zero. Never empty, never over 255.
    pub fn as_wire(&self) -> &[u8] {
        self.wire.get(..usize::from(self.len)).unwrap_or(&[0])
    }

    /// The labels from the left (the host's own first), without the root.
    pub fn labels(&self) -> Labels<'_> {
        Labels {
            rest: self.as_wire(),
        }
    }

    /// True for the root, the name of no labels.
    pub const fn is_root(&self) -> bool {
        self.len == 1
    }
}

/// DNS equality (RFC 1035, 2.3.3): the same labels, ASCII letters compared
/// without regard to case.
impl PartialEq for Name {
    fn eq(&self, other: &Self) -> bool {
        // a length octet is at most 63, below every letter, so ignoring
        // the case of letters compares the lengths exactly
        self.as_wire().eq_ignore_ascii_case(other.as_wire())
    }
}

impl Eq for Name {}

/// The name in presentation form with its final dot; octets that are not
/// printable ASCII, and dots and backslashes inside a label, as `\DDD`.
impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_root() {
            return f.write_str(".");
        }
        for label in self.labels() {
            for &octet in label {
                if octet.is_ascii_graphic() && octet != b'.' && octet != b'\\' {
                    fmt::Write::write_char(f, char::from(octet))?;
                } else {
                    write!(f, "\\{octet:03}")?;
                }
            }
            f.write_str(".")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Name({self})")
    }
}

/// The labels of a [`Name`], from the left.
#[derive(Clone, Debug)]
pub struct Labels<'a> {
    rest: &'a [u8],
}

impl<'a> Iterator for Labels<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<&'a [u8]> {
        let (&size, after) = self.rest.split_first()?;
        if size == 0 {
            return None;
        }
        let (label, rest) = after.split_at_checked(usize::from(size))?;
        self.rest = rest;
        Some(label)
    }
}

#[cfg(test)]
mod tests {
    use std::format;
    use std::string::{String, ToString};
    use std::vec::Vec;

    use super::*;

    /// The name at `start`, as text, and where it ends.
    fn read(message: &[u8], start: usize) -> Result<(String, usize), NameError> {
        Name::read(message, start).map(|(name, end)| (name.to_string(), end))
    }

    fn text(name: &str) -> Name {
        Name::from_text(name.as_bytes()).unwrap()
    }

    /// RFC 1035, 4.1.4: F.ISI.ARPA at 20, FOO.F.ISI.ARPA at 40 (a label and
    /// a pointer to 20), ARPA at 64 (a pointer to 26), the root at 92.
    fn rfc1035_example() -> Vec<u8> {
        let mut message = std::vec![0_u8; 93];
        message[20..32].copy_from_slice(b"\x01F\x03ISI\x04ARPA\x00");
        message[40..46].copy_from_slice(b"\x03FOO\xC0\x14");
        message[64..66].copy_from_slice(b"\xC0\x1A");
        message
    }

    #[test]
    fn rfc1035_compression_example() {
        let message = rfc1035_example();
        assert_eq!(read(&message, 20), Ok(("F.ISI.ARPA.".into(), 32)));
        assert_eq!(read(&message, 40), Ok(("FOO.F.ISI.ARPA.".into(), 46)));
        assert_eq!(read(&message, 64), Ok(("ARPA.".into(), 66)));
        assert_eq!(read(&message, 92), Ok((".".into(), 93)));
        let (pointed, _) = Name::read(&message, 40).unwrap();
        assert_eq!(pointed.as_wire(), b"\x03FOO\x01F\x03ISI\x04ARPA\x00");
        assert!(!pointed.is_root());
        assert!(Name::read(&message, 92).unwrap().0.is_root());
    }

    #[test]
    fn a_pointer_must_point_backwards_past_the_header() {
        let mut message = rfc1035_example();
        // to its own label, to itself, forwards, and into the header
        for target in [40_u8, 44, 45, 60, 11, 0] {
            message[44..46].copy_from_slice(&[0xC0, target]);
            assert_eq!(read(&message, 40), Err(NameError::Pointer), "{target}");
        }
        // the last place before the stretch, and the first after the header
        message[39] = 0;
        message[44..46].copy_from_slice(&[0xC0, 39]);
        assert_eq!(read(&message, 40), Ok(("FOO.".into(), 46)));
        message[12] = 0;
        message[44..46].copy_from_slice(&[0xC0, 12]);
        assert_eq!(read(&message, 40), Ok(("FOO.".into(), 46)));
        // the offset is 14 bits: both octets count
        let mut long = std::vec![0_u8; 0x0303];
        long[0x0300] = 0xC1;
        long[0x0301] = 0x02;
        long[0x0102] = 1;
        long[0x0103] = b'z';
        assert_eq!(read(&long, 0x0300), Ok(("z.".into(), 0x0302)));
    }

    #[test]
    fn a_chain_of_pointers_only_moves_down() {
        // 12: "a" then the root; 15: pointer to 12; 17: pointer to 15
        let mut message = std::vec![0_u8; 19];
        message[12..15].copy_from_slice(b"\x01a\x00");
        message[15..17].copy_from_slice(&[0xC0, 12]);
        message[17..19].copy_from_slice(&[0xC0, 15]);
        assert_eq!(read(&message, 17), Ok(("a.".into(), 19)));
        // 15 now points up to 17, which points back to 15
        message[15..17].copy_from_slice(&[0xC0, 17]);
        assert_eq!(read(&message, 17), Err(NameError::Pointer));
        // a label, then a pointer to that label: backwards from the
        // pointer, but inside the stretch it ends, so it would never stop
        message[12..17].copy_from_slice(b"\x01a\xC0\x0C\x00");
        assert_eq!(read(&message, 12), Err(NameError::Pointer));
    }

    #[test]
    fn truncation_and_reserved_label_types() {
        assert_eq!(read(b"", 0), Err(NameError::Truncated));
        assert_eq!(read(b"\x03ab", 0), Err(NameError::Truncated));
        assert_eq!(read(b"\x03abc", 0), Err(NameError::Truncated));
        assert_eq!(read(b"\x01a\xC0", 0), Err(NameError::Truncated));
        assert_eq!(read(b"\x00", 1), Err(NameError::Truncated));
        assert_eq!(read(b"\x00", 5), Err(NameError::Truncated));
        assert_eq!(read(b"\x40a\x00", 0), Err(NameError::LabelType));
        assert_eq!(read(b"\x80a\x00", 0), Err(NameError::LabelType));
        assert_eq!(read(b"\x3fa\x00", 0), Err(NameError::Truncated));
    }

    /// `labels` labels of `size` octets each in wire form, without the
    /// root label.
    fn labels_of(labels: usize, size: u8) -> Vec<u8> {
        let mut wire = Vec::new();
        for _ in 0..labels {
            wire.push(size);
            wire.extend(core::iter::repeat_n(b'x', usize::from(size)));
        }
        wire
    }

    #[test]
    fn the_longest_name_is_255_octets() {
        // 3 labels of 63 and one of 61: 3 * 64 + 62 + 1 = 255
        let longest = [labels_of(3, 63), labels_of(1, 61), std::vec![0]].concat();
        assert_eq!(longest.len(), 255);
        let (name, end) = Name::read(&longest, 0).unwrap();
        assert_eq!((name.as_wire(), end), (longest.as_slice(), 255));
        assert_eq!(name.labels().count(), 4);
        assert_eq!(name.labels().last().map(<[u8]>::len), Some(61));

        // one octet more
        let over = [labels_of(3, 63), labels_of(1, 62), std::vec![0]].concat();
        assert_eq!(over.len(), 256);
        assert_eq!(read(&over, 0), Err(NameError::TooLong));

        // 127 one-octet labels: the most labels a name can have
        let deepest = [labels_of(127, 1), std::vec![0]].concat();
        assert_eq!(deepest.len(), 255);
        assert_eq!(Name::read(&deepest, 0).unwrap().0.labels().count(), 127);
        let deeper = [labels_of(128, 1), std::vec![0]].concat();
        assert_eq!(read(&deeper, 0), Err(NameError::TooLong));
    }

    #[test]
    fn a_name_too_long_only_once_uncompressed() {
        // 200 octets of labels at 12, then 100 more that point back at them
        let first = [labels_of(100, 1), std::vec![0]].concat();
        let second = [labels_of(50, 1), std::vec![0xC0, 12]].concat();
        let message = [std::vec![0_u8; 12], first, second].concat();
        assert_eq!(Name::read(&message, 12).unwrap().0.labels().count(), 100);
        assert_eq!(read(&message, 213), Err(NameError::TooLong));
        // 27 labels in front of the 100 are the 127 that fit
        let fits = [labels_of(27, 1), std::vec![0xC0, 12]].concat();
        let message = [message, fits].concat();
        assert_eq!(Name::read(&message, 315).unwrap().0.labels().count(), 127);
    }

    #[test]
    fn text_in_and_out() {
        for (typed, shown) in [
            ("example.com", "example.com."),
            ("example.com.", "example.com."),
            ("WWW.Example.COM", "WWW.Example.COM."),
            ("", "."),
            (".", "."),
            ("_dmarc.a-b.c", "_dmarc.a-b.c."),
        ] {
            assert_eq!(text(typed).to_string(), shown);
        }
        assert_eq!(text("ab.c").as_wire(), b"\x02ab\x01c\x00");
        assert_eq!(text("").as_wire(), b"\x00");
        for typed in ["a..b", ".a", "..", "a.b..", &"x".repeat(64)] {
            assert_eq!(
                Name::from_text(typed.as_bytes()),
                Err(NameError::Label),
                "{typed}"
            );
        }
        assert_eq!(text(&"x".repeat(63)).labels().count(), 1);
        // 127 labels of one octet fit; 128 do not
        assert_eq!(text(&"a.".repeat(127)).as_wire().len(), 255);
        assert_eq!(
            Name::from_text("a.".repeat(128).as_bytes()),
            Err(NameError::TooLong)
        );
        // 253 octets of text without the final dot, and 254
        let widest = format!("{0}.{0}.{0}.{1}", "x".repeat(63), "y".repeat(61));
        assert_eq!(text(&widest).as_wire().len(), 255);
        assert_eq!(
            Name::from_text(format!("{widest}y").as_bytes()),
            Err(NameError::TooLong)
        );
    }

    #[test]
    fn labels_come_from_the_left() {
        let name = text("www.Example.com");
        let labels: Vec<&[u8]> = name.labels().collect();
        assert_eq!(labels, [b"www".as_slice(), b"Example", b"com"]);
        assert_eq!(Name::ROOT.labels().count(), 0);
        assert_eq!(Name::ROOT.as_wire(), b"\x00");
    }

    #[test]
    fn odd_octets_are_escaped_when_shown() {
        let (name, _) = Name::read(b"\x05a.b\\c\x04\x00 \xff~\x01!\x00", 0).unwrap();
        assert_eq!(name.to_string(), "a\\046b\\092c.\\000\\032\\255~.!.");
        assert_eq!(
            format!("{name:?}"),
            "Name(a\\046b\\092c.\\000\\032\\255~.!.)"
        );
    }

    #[test]
    fn equality_ignores_the_case_of_letters_only() {
        assert_eq!(text("Example.COM"), text("example.com"));
        assert_ne!(text("example.com"), text("example.org"));
        assert_ne!(text("example.com"), text("www.example.com"));
        // '[' and '{' differ by the same bit as 'A' and 'a', and are not letters
        assert_ne!(text("a[.com"), text("a{.com"));
        // one label "a!" against the labels "a" and an octet of value 1
        let one = Name::read(b"\x02a!\x00", 0).unwrap().0;
        let two = Name::read(b"\x01a\x01!\x00", 0).unwrap().0;
        assert_ne!(one, two);
        assert_eq!(Name::ROOT, text("."));
        assert_ne!(Name::ROOT, text("a"));
    }

    #[test]
    fn errors_say_what_is_wrong() {
        let all = [
            NameError::Truncated,
            NameError::LabelType,
            NameError::Pointer,
            NameError::TooLong,
            NameError::Label,
        ];
        let said: std::collections::BTreeSet<String> =
            all.iter().map(ToString::to_string).collect();
        assert_eq!(said.len(), all.len(), "each its own sentence");
        assert!(!said.contains(""));
    }
}
