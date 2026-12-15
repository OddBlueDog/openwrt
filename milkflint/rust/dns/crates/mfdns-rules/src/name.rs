//! A host name out of a list.

use core::fmt;

/// The most octets in a [`Name`].
pub const MAX_NAME: usize = 253;

/// The most octets in one label.
const MAX_LABEL: usize = 63;

/// Why text out of a list is not a [`Name`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NameError {
    /// Not labels of 1 to 63 letters, digits, `-` and `_`, 253 octets in
    /// all.
    Invalid,
    /// An IPv4 address: four labels of digits.
    Address,
}

// Classify and fold in one table lookup. Zero is outside the rule alphabet.
const LOWER: [u8; 256] = {
    let mut table = [0; 256];
    let mut slots = table.as_mut_slice();
    let mut byte = 0_u8;
    while byte < 128 {
        let Some((slot, rest)) = slots.split_first_mut() else {
            break;
        };
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.') {
            *slot = byte.to_ascii_lowercase();
        }
        slots = rest;
        byte = byte.wrapping_add(1);
    }
    table
};

/// A checked name that still borrows its original spelling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Checked<'a> {
    text: &'a [u8],
    uppercase: bool,
    pub(crate) top_level: bool,
}

impl<'a> Checked<'a> {
    pub(crate) fn parse(text: &'a [u8]) -> Result<Self, NameError> {
        if text.len() > MAX_NAME {
            return Err(NameError::Invalid);
        }
        let mut width = 0_usize;
        let mut dots = 0_usize;
        let mut uppercase = false;
        let mut numeric = true;
        for &byte in text {
            match LOWER.get(usize::from(byte)).copied().unwrap_or(0) {
                0 => return Err(NameError::Invalid),
                b'.' => {
                    if !(1..=MAX_LABEL).contains(&width) {
                        return Err(NameError::Invalid);
                    }
                    dots = dots.saturating_add(1);
                    width = 0;
                }
                lower => {
                    uppercase |= lower != byte;
                    numeric &= byte.is_ascii_digit();
                    width = width.saturating_add(1);
                }
            }
        }
        if !(1..=MAX_LABEL).contains(&width) {
            return Err(NameError::Invalid);
        }
        if numeric && dots == 3 {
            return Err(NameError::Address);
        }
        Ok(Self {
            text,
            uppercase,
            top_level: dots == 0,
        })
    }

    pub(crate) fn lowered(self, scratch: &'a mut [u8; MAX_NAME]) -> &'a [u8] {
        if !self.uppercase {
            return self.text;
        }
        let out = scratch.get_mut(..self.text.len()).unwrap_or_default();
        out.copy_from_slice(self.text);
        out.make_ascii_lowercase();
        out
    }

    pub(crate) fn owned(self) -> Name {
        let mut text = [0; MAX_NAME];
        if let Some(used) = text.get_mut(..self.text.len()) {
            used.copy_from_slice(self.text);
            if self.uppercase {
                used.make_ascii_lowercase();
            }
        }
        Name {
            text,
            len: u8::try_from(self.text.len()).unwrap_or(0),
        }
    }
}

/// A host name out of a list: lower case, its labels 1 to 63 octets of
/// ASCII letters, digits, `-` and `_`, joined by single dots, 253 octets
/// at most, and not an IPv4 address.
///
/// It owns its octets, lowered: a rule outlives the line it was read from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Name {
    /// Octets used in `text`: 1 to 253.
    len: u8,
    text: [u8; MAX_NAME],
}

impl Name {
    /// A single host supplied to "Let it through". No rule syntax is
    /// accepted here. Only surrounding spaces and one final dot are optional.
    pub fn for_exception(input: &str) -> Option<Self> {
        let text = input.trim_matches(' ');
        let host = text.strip_suffix('.').unwrap_or(text);
        Self::parse(host.as_bytes())
            .ok()
            .filter(|name| !name.is_top_level())
    }

    /// Reads a name, lowering its letters.
    pub(crate) fn parse(text: &[u8]) -> Result<Self, NameError> {
        Checked::parse(text).map(Checked::owned)
    }

    /// The name's octets: lower-case ASCII.
    pub fn as_bytes(&self) -> &[u8] {
        self.text.get(..usize::from(self.len)).unwrap_or_default()
    }

    /// The name as text.
    pub fn as_str(&self) -> &str {
        // letters, digits, `-`, `_` and dots: always UTF-8
        core::str::from_utf8(self.as_bytes()).unwrap_or_default()
    }

    /// True for a name of one label: a whole top-level name.
    pub fn is_top_level(&self) -> bool {
        !self.as_bytes().contains(&b'.')
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Name({self})")
    }
}

#[cfg(test)]
mod tests {
    use std::format;
    use std::string::ToString;

    use super::*;

    #[test]
    fn exception_input_accepts_only_hostname_characters() {
        for byte in 0..=u8::MAX {
            let input = format!("a{}b.example", char::from(byte));
            let expected = byte.is_ascii_alphanumeric() || b"-_.".contains(&byte);
            assert_eq!(Name::for_exception(&input).is_some(), expected, "{input:?}");
        }
        let name = Name::for_exception(" _Service.Example. ").unwrap();
        assert_eq!(name.as_str(), "_service.example");
        assert_eq!(Name::for_exception("example."), None);
        assert_eq!(Name::for_exception("192.0.2.1."), None);
    }

    #[test]
    fn names_are_lowered_and_kept() {
        for (text, kept) in [
            ("example.com", "example.com"),
            ("WWW.Example.COM", "www.example.com"),
            ("a-b.c_d.e", "a-b.c_d.e"),
            ("_dmarc.example.com", "_dmarc.example.com"),
            ("-ads-.example.com", "-ads-.example.com"),
            ("xn--bcher-kva.example", "xn--bcher-kva.example"),
            ("com", "com"),
            ("0.example", "0.example"),
            ("1.2.3", "1.2.3"),
            ("1.2.3.4.5", "1.2.3.4.5"),
            ("1.2.3.x", "1.2.3.x"),
        ] {
            let name = Name::parse(text.as_bytes()).unwrap();
            assert_eq!(
                (name.as_str(), name.as_bytes()),
                (kept, kept.as_bytes()),
                "{text}"
            );
            assert_eq!(name.to_string(), kept);
        }
        let name = Name::parse(b"Example.com").unwrap();
        assert_eq!(format!("{name:?}"), "Name(example.com)");
        assert_eq!(name, Name::parse(b"EXAMPLE.COM").unwrap());
        assert_ne!(name, Name::parse(b"example.org").unwrap());
    }

    #[test]
    fn what_is_not_a_name() {
        let widest = format!("{0}.{0}.{0}.{1}", "x".repeat(63), "y".repeat(61));
        assert_eq!(widest.len(), 253);
        assert!(Name::parse(widest.as_bytes()).is_ok());
        assert!(Name::parse("x".repeat(63).as_bytes()).is_ok());
        for text in [
            "",
            ".",
            "example.com.",
            ".example.com",
            "example..com",
            "exa mple.com",
            "example.com/x",
            "*.example.com",
            "ex*mple.com",
            "example.com^",
            "b\u{fc}cher.example",
            "::1",
            "a:b",
            "ex@mple.com",
            "ex[mple.com",
            "ex`mple.com",
            "ex{mple.com",
            &"x".repeat(64),
            &format!("{widest}y"),
            &"x.".repeat(200),
        ] {
            assert_eq!(
                Name::parse(text.as_bytes()),
                Err(NameError::Invalid),
                "{text}"
            );
        }
        for text in ["0.0.0.0", "127.0.0.1", "192.168.1.300", "1.2.3.4"] {
            assert_eq!(
                Name::parse(text.as_bytes()),
                Err(NameError::Address),
                "{text}"
            );
        }
    }

    #[test]
    fn a_name_of_one_label_is_a_top_level_name() {
        assert!(Name::parse(b"zip").unwrap().is_top_level());
        assert!(!Name::parse(b"example.zip").unwrap().is_top_level());
    }
}
