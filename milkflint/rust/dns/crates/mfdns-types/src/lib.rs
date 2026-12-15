//! DNS type selectors for `$dnstype`. Parsing a name and testing a wire
//! type must agree on the bit number, including after a list is reloaded.

#![no_std]
#![forbid(unsafe_code)]

/// The order is part of the index format. Bit 31 handles all other wire
/// types, which must still match a negative selector such as `~AAAA`.
const TYPES: [(&[u8], u16); 31] = [
    (b"A", 1),
    (b"AAAA", 28),
    (b"CNAME", 5),
    (b"HTTPS", 65),
    (b"SVCB", 64),
    (b"MX", 15),
    (b"TXT", 16),
    (b"NS", 2),
    (b"SOA", 6),
    (b"PTR", 12),
    (b"SRV", 33),
    (b"CAA", 257),
    (b"DS", 43),
    (b"DNSKEY", 48),
    (b"RRSIG", 46),
    (b"NAPTR", 35),
    (b"DNAME", 39),
    (b"TLSA", 52),
    (b"SSHFP", 44),
    (b"HINFO", 13),
    (b"NSEC", 47),
    (b"NSEC3", 50),
    (b"NSEC3PARAM", 51),
    (b"SPF", 99),
    (b"ANY", 255),
    (b"LOC", 29),
    (b"RP", 17),
    (b"CERT", 37),
    (b"URI", 256),
    (b"CDS", 59),
    (b"CDNSKEY", 60),
];

fn bit(position: usize) -> u32 {
    1_u32.wrapping_shl(u32::try_from(position).unwrap_or(31))
}

/// A set of wire types. Unrestricted rules need no bytes in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Types(u32);

impl Types {
    /// A rule with no type constraint.
    pub const ALL: Self = Self(u32::MAX);

    /// A single DNS type name, as used when checking a lookup by hand.
    pub fn wire_code(name: &[u8]) -> Option<u16> {
        TYPES
            .iter()
            .find_map(|(text, code)| text.eq_ignore_ascii_case(name).then_some(*code))
    }

    /// Reads the part after `dnstype=`. Start with the named types (all
    /// types if there are only exclusions), then subtract the exclusions.
    /// An empty selection or an unknown type never broadens the rule.
    pub fn parse(value: &[u8]) -> Option<Self> {
        let (mut include, mut exclude) = (0, 0);
        for token in value.split(|octet| *octet == b'|') {
            let (name, mask) = token
                .strip_prefix(b"~")
                .map_or((token, &mut include), |name| (name, &mut exclude));
            let index = TYPES
                .iter()
                .position(|(text, _)| text.eq_ignore_ascii_case(name))?;
            *mask |= bit(index);
        }
        let allowed = if include == 0 { u32::MAX } else { include };
        let mask = allowed & !exclude;
        (mask != 0).then_some(Self(mask))
    }

    /// True when the record's numeric wire type is covered.
    pub fn contains(self, code: u16) -> bool {
        self == Self::ALL
            || self.0
                & bit(TYPES
                    .iter()
                    .position(|(_, wire)| *wire == code)
                    .unwrap_or(TYPES.len()))
                != 0
    }

    /// Bytes of a restricted selector in the exact table.
    pub const fn encode(self) -> [u8; 4] {
        self.0.to_le_bytes()
    }

    /// Reads a restricted selector. An unrestricted rule omits the
    /// selector entirely, and the empty set is never a rule.
    pub const fn decode(bytes: [u8; 4]) -> Option<Self> {
        match u32::from_le_bytes(bytes) {
            0 | u32::MAX => None,
            mask => Some(Self(mask)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_wire_codes_are_one_to_one() {
        for (name, code) in TYPES {
            assert_eq!(Types::wire_code(name), Some(code));
            let selector = Types::parse(name).unwrap();
            assert_eq!(Types::decode(selector.encode()), Some(selector));
            for (other, wire) in TYPES {
                assert_eq!(selector.contains(wire), name == other);
            }
            assert!(!selector.contains(65000));
        }
        assert_eq!(Types::decode([0; 4]), None);
        assert_eq!(Types::decode(Types::ALL.encode()), None);
    }

    #[test]
    fn positive_negative_mixed_and_unknown_types() {
        let both = Types::parse(b"a|aaAa").unwrap();
        assert!(both.contains(1) && both.contains(28) && !both.contains(5));
        let except = Types::parse(b"~AAAA|~CNAME").unwrap();
        assert!(except.contains(65000) && except.contains(1));
        assert!(!except.contains(28) && !except.contains(5));
        assert_eq!(Types::parse(b"~MX|A|AAAA|A"), Some(both));
        for selection in [b"A|~A|AAAA".as_slice(), b"~A|AAAA|A", b"AAAA|A|~a"] {
            assert_eq!(Types::parse(selection), Types::parse(b"AAAA"));
        }
        assert_eq!(Types::parse(b"~A|A"), None);
        assert_eq!(Types::parse(b"A|~a"), None);
        assert_eq!(Types::wire_code(b"HTTPS"), Some(65));
        assert_eq!(Types::wire_code(b"~A"), None);
        for bad in [b"".as_slice(), b"A||AAAA", b"A|", b"A|~bogus", b"~~A", b"~"] {
            assert_eq!(Types::parse(bad), None);
        }
    }
}
