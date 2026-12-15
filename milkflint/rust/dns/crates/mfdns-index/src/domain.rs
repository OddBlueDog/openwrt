//! The form of a host name that the index is keyed on.

use core::fmt;

/// The most octets in a [`Domain`]: a name of 255 octets on the wire,
/// written with dots and without the last one.
pub const MAX_DOMAIN: usize = 253;

/// The most octets in one label.
const MAX_LABEL: usize = 63;

/// Why bytes are not a [`Domain`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DomainError {
    /// No octets at all: the root has no entry in an index.
    Empty,
    /// More than 253 octets.
    TooLong,
    /// An empty label, one over 63 octets, or a literal dot in a wire label.
    Label,
    /// An ASCII capital letter: the key form is lower case.
    UpperCase,
}

impl fmt::Display for DomainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "no name at all",
            Self::TooLong => "a name of more than 253 octets",
            Self::Label => "an empty label, one over 63 octets or one containing a dot",
            Self::UpperCase => "a capital letter in a name that must be lower case",
        })
    }
}

impl core::error::Error for DomainError {}

/// A host name as the index is keyed on it: lower case, labels of 1 to 63
/// octets joined by single dots, no dot at either end, 253 octets at most.
///
/// Both sides of a lookup meet in this form. A list's rule gets here
/// through [`Domain::new`]; a name off the wire through
/// [`Domain::from_labels`]. Whoever holds one holds the proof that the
/// two were brought to the same shape, so equal names hash equally.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Domain<'a>(&'a [u8]);

impl<'a> Domain<'a> {
    /// Checks that `text` is already in key form.
    ///
    /// # Errors
    ///
    /// [`DomainError`] says what is wrong with it.
    pub fn new(text: &'a [u8]) -> Result<Self, DomainError> {
        if text.is_empty() {
            return Err(DomainError::Empty);
        }
        if text.len() > MAX_DOMAIN {
            return Err(DomainError::TooLong);
        }
        let mut width = 0_usize;
        let mut uppercase = false;
        for &byte in text {
            if byte == b'.' {
                if width == 0 {
                    return Err(DomainError::Label);
                }
                if uppercase {
                    return Err(DomainError::UpperCase);
                }
                width = 0;
            } else {
                width = width.saturating_add(1);
                if width > MAX_LABEL {
                    return Err(DomainError::Label);
                }
                uppercase |= byte.is_ascii_uppercase();
            }
        }
        if width == 0 {
            return Err(DomainError::Label);
        }
        if uppercase {
            return Err(DomainError::UpperCase);
        }
        Ok(Self(text))
    }

    /// Brings a name's labels, as they come off the wire from the left,
    /// into key form in `buffer`: ASCII letters lowered, a dot between
    /// labels.
    ///
    /// A dot within a wire label cannot be represented in this form.
    /// Treating it as a separator would invent a different name.
    ///
    /// # Errors
    ///
    /// [`DomainError`] when the labels make no name in key form: none at
    /// all (the root), an empty, dotted or over-long label, or over 253 octets.
    pub fn from_labels<'l>(
        labels: impl IntoIterator<Item = &'l [u8]>,
        buffer: &'a mut [u8; MAX_DOMAIN],
    ) -> Result<Self, DomainError> {
        Self::join::<false>(labels, buffer)
    }

    /// Like [`Self::from_labels`], but replace a wire label containing
    /// a literal dot with one opaque byte outside the rule alphabet.
    /// Use only for matching rules, never for display or identity.
    ///
    /// # Errors
    /// [`DomainError`] for invalid lengths or the root.
    pub fn for_lookup<'l>(
        labels: impl IntoIterator<Item = &'l [u8]>,
        buffer: &'a mut [u8; MAX_DOMAIN],
    ) -> Result<Self, DomainError> {
        Self::join::<true>(labels, buffer)
    }

    fn join<'l, const OPAQUE: bool>(
        labels: impl IntoIterator<Item = &'l [u8]>,
        buffer: &'a mut [u8; MAX_DOMAIN],
    ) -> Result<Self, DomainError> {
        let mut used = 0_usize;
        let mut invalid_label = false;
        for label in labels {
            invalid_label |= label.is_empty() || label.len() > MAX_LABEL;
            if used > 0 {
                *buffer.get_mut(used).ok_or(DomainError::TooLong)? = b'.';
                used = used.saturating_add(1);
            }
            let end = used.saturating_add(label.len());
            let to = buffer.get_mut(used..end).ok_or(DomainError::TooLong)?;
            let mut dotted = false;
            for (lowered, octet) in to.iter_mut().zip(label) {
                dotted |= *octet == b'.';
                *lowered = octet.to_ascii_lowercase();
            }
            if OPAQUE && dotted {
                *to.first_mut().ok_or(DomainError::Label)? = 0;
                used = used.saturating_add(1);
            } else {
                invalid_label |= dotted;
                used = end;
            }
        }
        if used == 0 {
            return Err(DomainError::Empty);
        }
        if invalid_label {
            return Err(DomainError::Label);
        }
        Ok(Self(buffer.get(..used).ok_or(DomainError::TooLong)?))
    }

    /// The name's octets.
    pub const fn as_bytes(self) -> &'a [u8] {
        self.0
    }

    /// The name with each label in turn taken off its left end, shortest
    /// first: for `a.b.example.com`, `com`, `example.com`, `b.example.com`
    /// and the name itself.
    pub const fn suffixes(self) -> Suffixes<'a> {
        Suffixes {
            name: self.0,
            left: Some(self.0),
        }
    }
}

/// Shows the name; an octet that is not printable ASCII as `\DDD`.
impl fmt::Display for Domain<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for &octet in self.0 {
            if octet.is_ascii_graphic() && octet != b'\\' {
                fmt::Write::write_char(f, char::from(octet))?;
            } else {
                write!(f, "\\{octet:03}")?;
            }
        }
        Ok(())
    }
}

impl fmt::Debug for Domain<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Domain({self})")
    }
}

/// The suffixes of a [`Domain`], shortest first, the whole name last.
#[derive(Clone, Debug)]
pub struct Suffixes<'a> {
    name: &'a [u8],
    /// What lies left of the suffix last given, without the dot between
    /// them; `None` once the whole name has been given.
    left: Option<&'a [u8]>,
}

impl<'a> Iterator for Suffixes<'a> {
    type Item = Domain<'a>;

    fn next(&mut self) -> Option<Domain<'a>> {
        let left = self.left?;
        if let Some(dot) = left.iter().rposition(|octet| *octet == b'.') {
            self.left = left.get(..dot);
            self.name.get(dot.saturating_add(1)..).map(Domain)
        } else {
            self.left = None;
            Some(Domain(self.name))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::format;
    use std::string::{String, ToString};
    use std::vec::Vec;

    use super::*;

    fn domain(text: &str) -> Domain<'_> {
        Domain::new(text.as_bytes()).unwrap()
    }

    #[test]
    fn what_is_in_key_form() {
        for text in [
            "com",
            "example.com",
            "a.b-c.d_e.example.com",
            "xn--bcher-kva.example",
            "0.0.0.0",
        ] {
            assert_eq!(domain(text).as_bytes(), text.as_bytes());
        }
        // any octet may be in a label, except a capital letter or a dot
        assert!(Domain::new(b"we!rd.\x00\xff.example").is_ok());
        assert!(Domain::new("x".repeat(63).as_bytes()).is_ok());
        let widest = format!("{0}.{0}.{0}.{1}", "x".repeat(63), "y".repeat(61));
        assert_eq!(widest.len(), MAX_DOMAIN);
        assert!(Domain::new(widest.as_bytes()).is_ok());
    }

    #[test]
    fn what_is_not() {
        let too_long = format!("{0}.{0}.{0}.{1}", "x".repeat(63), "y".repeat(62));
        let cases: [(&str, DomainError); 10] = [
            ("", DomainError::Empty),
            (&too_long, DomainError::TooLong),
            (".", DomainError::Label),
            ("example.com.", DomainError::Label),
            (".example.com", DomainError::Label),
            ("example..com", DomainError::Label),
            (&"x".repeat(64), DomainError::Label),
            ("Example.com", DomainError::UpperCase),
            ("example.coM", DomainError::UpperCase),
            ("a.Z.c", DomainError::UpperCase),
        ];
        for (text, expected) in cases {
            assert_eq!(Domain::new(text.as_bytes()), Err(expected), "{text}");
        }
        // '@' and '[' sit either side of the capitals and are not letters
        assert!(Domain::new(b"@[.example").is_ok());
    }

    fn from_labels(labels: &[&[u8]]) -> Result<String, DomainError> {
        let mut buffer = [0xEE_u8; MAX_DOMAIN];
        Domain::from_labels(labels.iter().copied(), &mut buffer).map(|name| name.to_string())
    }

    #[test]
    fn labels_off_the_wire_become_the_key_form() {
        assert_eq!(
            from_labels(&[b"WWW", b"Example", b"COM"]),
            Ok("www.example.com".into())
        );
        assert_eq!(from_labels(&[b"com"]), Ok("com".into()));
        assert_eq!(
            from_labels(&[b"_Dmarc", b"a-B", b"c"]),
            Ok("_dmarc.a-b.c".into())
        );
        // only ASCII letters are lowered
        assert_eq!(from_labels(&[b"\xC9[", b"x"]), Ok("\\201[.x".into()));
        // A literal dot in a wire label is not a label boundary.
        assert_eq!(
            from_labels(&[b"ads.Example", b"com"]),
            Err(DomainError::Label)
        );
    }

    #[test]
    fn labels_that_make_no_name() {
        assert_eq!(from_labels(&[]), Err(DomainError::Empty));
        assert_eq!(from_labels(&[b""]), Err(DomainError::Empty));
        assert_eq!(from_labels(&[b"", b"com"]), Err(DomainError::Label));
        assert_eq!(from_labels(&[b"a", b"", b"c"]), Err(DomainError::Label));
        assert_eq!(from_labels(&[b"a.", b"com"]), Err(DomainError::Label));
        assert_eq!(from_labels(&[b".", b"com"]), Err(DomainError::Label));
        assert_eq!(from_labels(&[&[b'x'; 64]]), Err(DomainError::Label));
        // 253 octets fit the buffer exactly; one more label does not
        let label = [b'x'; 63];
        let last = [b'y'; 61];
        assert_eq!(
            from_labels(&[&label, &label, &label, &last]).map(|name| name.len()),
            Ok(253)
        );
        assert_eq!(
            from_labels(&[&label, &label, &label, &last, b"z"]),
            Err(DomainError::TooLong)
        );
        assert_eq!(
            from_labels(&[&label, &label, &label, &[b'y'; 62]]),
            Err(DomainError::TooLong)
        );
        assert_eq!(
            from_labels(&[&[b'x'; 127], &[b'x'; 127]]),
            Err(DomainError::TooLong)
        );
        assert_eq!(from_labels(&[&[b'x'; 254]]), Err(DomainError::TooLong));
    }

    fn suffixes(text: &str) -> Vec<String> {
        domain(text)
            .suffixes()
            .map(|suffix| suffix.to_string())
            .collect()
    }

    #[test]
    fn suffixes_come_shortest_first() {
        assert_eq!(
            suffixes("a.b.example.com"),
            ["com", "example.com", "b.example.com", "a.b.example.com"]
        );
        assert_eq!(suffixes("example.com"), ["com", "example.com"]);
        assert_eq!(suffixes("com"), ["com"]);
        assert_eq!(suffixes("a.b.c.d.e.f.g").len(), 7);
        let mut walk = domain("example.com").suffixes();
        assert_eq!(walk.nth(1), Some(domain("example.com")));
        assert_eq!(walk.next(), None);
        assert_eq!(walk.next(), None);
    }

    #[test]
    fn names_order_as_their_octets_do() {
        assert!(domain("a.example") < domain("b.example"));
        assert!(domain("a") < domain("a.b"));
        assert_eq!(domain("example.com"), domain("example.com"));
    }

    #[test]
    fn shown_as_text_with_odd_octets_escaped() {
        assert_eq!(domain("example.com").to_string(), "example.com");
        assert_eq!(
            Domain::new(b"a b\\c\x7f.x").unwrap().to_string(),
            "a\\032b\\092c\\127.x"
        );
        assert_eq!(
            format!("{:?}", domain("example.com")),
            "Domain(example.com)"
        );
    }

    #[test]
    fn errors_say_what_is_wrong() {
        let all = [
            DomainError::Empty,
            DomainError::TooLong,
            DomainError::Label,
            DomainError::UpperCase,
        ];
        let said: std::collections::BTreeSet<String> =
            all.iter().map(ToString::to_string).collect();
        assert_eq!(said.len(), all.len(), "each its own sentence");
        assert!(!said.contains(""));
    }
}
