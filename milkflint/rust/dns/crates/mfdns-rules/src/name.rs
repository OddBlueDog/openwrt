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
    /// Reads a name, lowering its letters.
    pub(crate) fn parse(text: &[u8]) -> Result<Self, NameError> {
        let len = u8::try_from(text.len()).map_err(|_| NameError::Invalid)?;
        let mut lowered = [0_u8; MAX_NAME];
        let to = lowered.get_mut(..text.len()).ok_or(NameError::Invalid)?;
        let mut labels = 0_usize;
        let mut numeric = 0_usize;
        for label in text.split(|octet| *octet == b'.') {
            let in_alphabet =
                |octet: &u8| octet.is_ascii_alphanumeric() || *octet == b'-' || *octet == b'_';
            if label.is_empty() || label.len() > MAX_LABEL || !label.iter().all(in_alphabet) {
                return Err(NameError::Invalid);
            }
            labels = labels.saturating_add(1);
            numeric = numeric.saturating_add(usize::from(label.iter().all(u8::is_ascii_digit)));
        }
        if labels == 4 && numeric == 4 {
            return Err(NameError::Address);
        }
        for (lower, octet) in to.iter_mut().zip(text) {
            *lower = octet.to_ascii_lowercase();
        }
        Ok(Self { len, text: lowered })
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
