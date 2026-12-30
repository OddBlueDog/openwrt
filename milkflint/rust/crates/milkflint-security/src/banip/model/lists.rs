//! banIP's allowlist and blocklist lines, as banIP reads them, and the
//! addresses and networks in them.
//!
//! banIP (`banip-functions.sh`) reads the first word of each line: an IPv4
//! or IPv6 address or network (no leading zeros, a /32 or /128 at most, not
//! loopback, `0.0.0.0`, `::`, `::ffff:…` or link-local), a MAC address (with
//! an optional /0-48 range) followed by an IPv4 or IPv6 address it's bound
//! to, or a domain name (looked up at each run). `#` starts a comment.
//!
//! These checks decide what the page may write into the files banIP loads,
//! and what counts as reaching the household's own networks: each of the
//! plugin's patterns is written out here as plain string code, checked
//! against the VM's ucode.

use std::net::{Ipv4Addr, Ipv6Addr};

use milkflint_core::inet::{self, Ip};
use milkflint_core::names;

use super::uc::{c_str, ltrim, split_blank, trim};

/// What a line is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Empty, or only white space.
    Blank,
    /// `# …`.
    Comment,
    /// An IPv4 address or network.
    V4,
    /// An IPv6 address or network.
    V6,
    /// A MAC address, maybe with an address.
    Mac,
    /// A domain name.
    Domain,
    /// Something banIP wouldn't take.
    Invalid,
}

impl Kind {
    /// The plugin's name for it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Blank => "blank",
            Self::Comment => "comment",
            Self::V4 => "v4",
            Self::V6 => "v6",
            Self::Mac => "mac",
            Self::Domain => "domain",
            Self::Invalid => "invalid",
        }
    }

    /// One that puts something in banIP's sets.
    pub const fn is_address(self) -> bool {
        matches!(self, Self::V4 | Self::V6 | Self::Mac | Self::Domain)
    }
}

/// One line, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// What it is.
    pub kind: Kind,
    /// Its entry, lower-cased (`mac` kind: `<mac>[ <address>]`).
    pub value: Option<String>,
    /// A MAC entry's MAC.
    pub mac: Option<String>,
    /// A MAC entry's IPv4 address.
    pub ip4: Option<String>,
    /// A MAC entry's IPv6 address.
    pub ip6: Option<String>,
    /// Its comment (after `#`), trimmed.
    pub comment: Option<String>,
    /// Why it's invalid: `indent`, `extra`, `address`, `unknown`.
    pub reason: Option<&'static str>,
    /// Its line number, from 1 ([`parse_list`]).
    pub line: usize,
    /// The line as it is (a CR at its end taken off).
    pub text: String,
}

impl Entry {
    const fn new(kind: Kind) -> Self {
        Self {
            kind,
            value: None,
            mac: None,
            ip4: None,
            ip6: None,
            comment: None,
            reason: None,
            line: 0,
            text: String::new(),
        }
    }

    fn invalid(reason: &'static str) -> Self {
        Self {
            reason: Some(reason),
            ..Self::new(Kind::Invalid)
        }
    }

    fn address(kind: Kind, value: &str, comment: Option<String>) -> Self {
        Self {
            value: Some(value.to_owned()),
            comment,
            ..Self::new(kind)
        }
    }

    /// `${kind} ${value}`: how the plugin tells entries apart.
    pub fn key(&self) -> String {
        format!(
            "{} {}",
            self.kind.name(),
            self.value.as_deref().unwrap_or("null")
        )
    }
}

/// `25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9]?[0-9]`: 0-255 without a leading 0.
fn octet(s: &str) -> bool {
    s.len() <= 3
        && names::digits(s)
        && (s.len() == 1 || !s.starts_with('0'))
        && s.parse::<u16>().is_ok_and(|n| n <= 255)
}

/// A number in `0..=max` without a leading zero.
fn small(s: &str, max: u16) -> bool {
    octet(s) && s.parse::<u16>().is_ok_and(|n| n <= max)
}

/// The plugin's `V4` pattern: a dotted quad, maybe `/0`-`/32`.
pub fn v4_shape(s: &str) -> bool {
    let (addr, bits) = match s.split_once('/') {
        Some((a, b)) => (a, Some(b)),
        None => (s, None),
    };
    let parts: Vec<&str> = addr.split('.').collect();
    parts.len() == 4 && parts.iter().all(|p| octet(p)) && bits.is_none_or(|b| small(b, 32))
}

/// `v4_ok`: the shape, not `/0`, not `0.0.0.0`, and not overlapping `127.0.0.0/8`.
pub fn v4_ok(s: &str) -> bool {
    if s.contains('\0') || !v4_shape(s) {
        return false;
    }
    let (base, bits) = match s.split_once('/') {
        Some((a, b)) => (a, b.parse::<u32>().unwrap_or(0)),
        None => (s, 32),
    };
    let shift = 32_u32.saturating_sub(bits);
    // the first octet of the network's mask
    let mask = u32::MAX.checked_shl(shift).unwrap_or(0) & 0xff00_0000;
    bits != 0
        && base.parse::<Ipv4Addr>().is_ok_and(|ip| {
            !ip.is_unspecified()
                && !ip.is_loopback()
                && (u32::from(ip) & mask) != (0x7f00_0000 & mask)
        })
}

/// `v6_ok`: `[0-9a-f:]+` with a `:`, maybe `/1`-`/128`; an IPv6 address
/// that isn't `::`, `::1`, `::ffff:0:0/96`, `fe80::/10`, or overlapping `::1`.
pub fn v6_ok(s: &str) -> bool {
    let (addr, bits) = match s.split_once('/') {
        Some((a, b)) => (a, Some(b)),
        None => (s, None),
    };
    let hexish = |t: &str| {
        !t.is_empty()
            && t.bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c) || c == b':')
    };
    if !hexish(addr) || !addr.contains(':') {
        return false;
    }
    let prefix: u32 = match bits {
        Some(b) => {
            if b.len() > 3 || !names::digits(b) {
                return false;
            }
            let n = b.parse::<u32>().unwrap_or(u32::MAX);
            if n == 0 || n > 128 {
                return false;
            }
            n
        }
        None => 128,
    };
    let Some(Ip::V6(bytes)) = inet::pton(addr) else {
        return false;
    };
    let ip = Ipv6Addr::from(bytes);
    if ip.is_unspecified()
        || ip.is_loopback()
        || ip.to_ipv4_mapped().is_some()
        || (ip.segments()[0] & 0xffc0) == 0xfe80
    {
        return false;
    }
    let shift = 128_u32.saturating_sub(prefix);
    let mask = if shift == 128 { 0 } else { u128::MAX << shift };
    (u128::from(ip) & mask) != (u128::from(Ipv6Addr::LOCALHOST) & mask)
}

/// The plugin's `MAC` pattern: six lower-case hex pairs, maybe `/0`-`/48`;
/// the MAC itself when it matches.
pub fn mac_shape(s: &str) -> Option<&str> {
    let s = c_str(s);
    let (mac, bits) = match s.split_once('/') {
        Some((a, b)) => (a, Some(b)),
        None => (s, None),
    };
    let pairs: Vec<&str> = mac.split(':').collect();
    let hex2 = |p: &&str| {
        p.len() == 2
            && p.bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    };
    (pairs.len() == 6 && pairs.iter().all(hex2) && bits.is_none_or(|b| small(b, 48))).then_some(mac)
}

/// The plugin's `DOMAIN` pattern: `([a-z0-9_-]{1,63}\.)+[a-z]+`.
pub fn domain_shape(s: &str) -> bool {
    let s = c_str(s);
    let labels: Vec<&str> = s.split('.').collect();
    let (last, rest) = labels.split_last().unwrap_or((&"", &[]));
    !rest.is_empty()
        && !last.is_empty()
        && last.bytes().all(|c| c.is_ascii_lowercase())
        && rest.iter().all(|l| {
            (1..=63).contains(&l.len())
                && l.bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
        })
}

/// One line, as the plugin's `parse_entry` reads it (embedded NULs refused).
pub fn parse_entry(line: &str) -> Entry {
    let line = line.trim_end_matches('\r');
    if line.contains('\0') {
        return Entry::invalid("unknown");
    }
    let seen = line;
    if seen.bytes().all(|c| c == b' ' || c == b'\t') {
        return Entry::new(Kind::Blank);
    }
    if seen.trim_start_matches([' ', '\t']).starts_with('#') {
        let after = ltrim(line);
        let rest = after.get(1..).unwrap_or_default();
        return Entry {
            comment: Some(ltrim(rest).to_owned()),
            ..Entry::new(Kind::Comment)
        };
    }
    if seen.starts_with([' ', '\t']) {
        return Entry::invalid("indent");
    }
    let hash = line.find('#');
    let comment =
        hash.map(|h| trim(line.get(h.saturating_add(1)..).unwrap_or_default()).to_owned());
    let body = trim(hash.map_or(line, |h| line.get(..h).unwrap_or_default()));
    let words = split_blank(body);
    let first = words
        .first()
        .copied()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let one = words.len() == 1;
    if v4_ok(&first) {
        return if one {
            Entry::address(Kind::V4, &first, comment)
        } else {
            Entry::invalid("extra")
        };
    }
    let mac = mac_shape(&first).map(str::to_owned);
    if first.contains(':') && mac.is_none() {
        if v6_ok(&first) {
            return if one {
                Entry::address(Kind::V6, &first, comment)
            } else {
                Entry::invalid("extra")
            };
        }
        return Entry::invalid("address");
    }
    if let Some(mac) = mac {
        if words.len() > 2 {
            return Entry::invalid("extra");
        }
        let ip = words
            .get(1)
            .copied()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let base = Entry {
            mac: Some(mac),
            comment,
            ..Entry::new(Kind::Mac)
        };
        if ip.is_empty() {
            return Entry {
                value: Some(first),
                ..base
            };
        }
        if v4_ok(&ip) {
            return Entry {
                value: Some(format!("{first} {ip}")),
                ip4: Some(ip),
                ..base
            };
        }
        if v6_ok(&ip) {
            return Entry {
                value: Some(format!("{first} {ip}")),
                ip6: Some(ip),
                ..base
            };
        }
        return Entry::invalid("address");
    }
    if domain_shape(&first) && first.len() <= 253 {
        return if one {
            Entry::address(Kind::Domain, &first, comment)
        } else {
            Entry::invalid("extra")
        };
    }
    let digits = c_str(&first);
    if !digits.is_empty()
        && digits
            .bytes()
            .all(|c| c.is_ascii_digit() || c == b'.' || c == b'/')
    {
        return Entry::invalid("address");
    }
    Entry::invalid("unknown")
}

/// A list's text as entries, numbered (a last empty line isn't one).
pub fn parse_list(text: &str) -> Vec<Entry> {
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.last() == Some(&"") {
        let _: Option<&str> = lines.pop();
    }
    lines
        .iter()
        .enumerate()
        .map(|(i, l)| Entry {
            line: i.saturating_add(1),
            text: l.trim_end_matches('\r').to_owned(),
            ..parse_entry(l)
        })
        .collect()
}

/// A line as banIP writes them: the entry padded to 45 bytes, then the
/// comment (`%-45s# %s`).
pub fn format_entry(value: &str, comment: Option<&str>) -> String {
    comment.filter(|c| !c.is_empty()).map_or_else(
        || value.to_owned(),
        |c| {
            let pad = 45_usize.saturating_sub(value.len());
            format!("{value}{}# {c}", " ".repeat(pad))
        },
    )
}

/// An address or network: its family's bytes and prefix length.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Net {
    /// 4 or 6.
    pub fam: u8,
    /// Its bytes (4 or 16).
    pub bytes: Vec<u8>,
    /// The prefix length.
    pub bits: u32,
}

/// The plugin's `cidr()`: `1.2.3.0/24`, `2001:db8::/32`, `1.2.3.4`.
pub fn cidr(s: &str) -> Option<Net> {
    let s = c_str(s);
    let (addr, bits) = match s.split_once('/') {
        Some((a, b)) => (a, Some(b)),
        None => (s, None),
    };
    if addr.is_empty()
        || !addr
            .bytes()
            .all(|c| c.is_ascii_hexdigit() || c == b':' || c == b'.')
    {
        return None;
    }
    if let Some(b) = bits
        && (b.len() > 3 || !names::digits(b))
    {
        return None;
    }
    let bytes = match inet::pton(addr)? {
        Ip::V4(b) => b.to_vec(),
        Ip::V6(b) => b.to_vec(),
    };
    let max = u32::try_from(bytes.len().saturating_mul(8)).unwrap_or(0);
    let bits = bits.map_or(Some(max), |b| b.parse::<u32>().ok())?;
    if bits > max {
        return None;
    }
    Some(Net {
        fam: if bytes.len() == 4 { 4 } else { 6 },
        bytes,
        bits,
    })
}

/// A byte's mask for `bits` left of it (`bits` may be over 8 or below 1).
fn keep(bits: i64) -> u8 {
    if bits >= 8 {
        0xff
    } else if bits > 0 {
        u8::try_from((0xff_u32 << (8_i64.saturating_sub(bits))) & 0xff).unwrap_or(0)
    } else {
        0
    }
}

/// Whether two networks (or addresses) share any address.
pub fn overlaps(a: Option<&Net>, b: Option<&Net>) -> bool {
    let (Some(a), Some(b)) = (a, b) else {
        return false;
    };
    if a.fam != b.fam {
        return false;
    }
    let mut bits = i64::from(a.bits.min(b.bits));
    for (x, y) in a.bytes.iter().zip(&b.bytes) {
        if bits <= 0 {
            break;
        }
        let mask = keep(bits);
        if x & mask != y & mask {
            return false;
        }
        bits = bits.saturating_sub(8);
    }
    true
}

/// The network of an address and a prefix length: `192.168.1.0/24`.
/// `bits_text` is how the length reads (`${bits}`).
pub fn network(addr: &str, bits: i64, bits_text: &str) -> Option<String> {
    let ip = inet::pton(addr)?;
    let mut left = bits;
    let masked = match ip {
        Ip::V4(mut b) => {
            for x in &mut b {
                *x &= keep(left);
                left = left.saturating_sub(8);
            }
            Ip::V4(b)
        }
        Ip::V6(mut b) => {
            for x in &mut b {
                *x &= keep(left);
                left = left.saturating_sub(8);
            }
            Ip::V6(b)
        }
    };
    Some(format!("{}/{bits_text}", inet::ntop(&masked)))
}

/// The set elements a list entry puts in banIP's sets: `(set, element)`; a
/// domain's are its addresses (looked up).
pub fn elements_of(
    list: &str,
    e: &Entry,
    resolved: &dyn Fn(&str) -> Vec<String>,
) -> Vec<(String, String)> {
    let value = e.value.as_deref().unwrap_or_default();
    match e.kind {
        Kind::V4 => vec![(format!("{list}.v4"), value.to_owned())],
        Kind::V6 => vec![(format!("{list}.v6"), value.to_owned())],
        Kind::Mac => {
            let m = value.split(' ').next().unwrap_or_default();
            let mut out = Vec::new();
            if e.ip6.is_none() {
                out.push((
                    format!("{list}.v4MAC"),
                    format!("{m} . {}", e.ip4.as_deref().unwrap_or("0.0.0.0/0")),
                ));
            }
            if e.ip4.is_none() {
                out.push((
                    format!("{list}.v6MAC"),
                    format!("{m} . {}", e.ip6.as_deref().unwrap_or("::/0")),
                ));
            }
            out
        }
        Kind::Domain => resolved(value)
            .into_iter()
            .map(|a| {
                let fam = if a.contains(':') { "v6" } else { "v4" };
                (format!("{list}.{fam}"), a)
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Whether a set element (an address, a network `a/len`, a range `a-b`)
/// shares an address with `n`.
pub fn element_matches(n: &Net, value: &str) -> bool {
    let v = c_str(value);
    let range = v.split_once('-').filter(|(lo, hi)| {
        let class = |t: &str| {
            !t.is_empty()
                && t.bytes()
                    .all(|c| c.is_ascii_hexdigit() || c == b':' || c == b'.')
        };
        class(lo) && class(hi)
    });
    let Some((lo, hi)) = range else {
        return overlaps(Some(n), cidr(v).as_ref());
    };
    let bytes = |t: &str| match inet::pton(t) {
        Some(Ip::V4(b)) => Some(b.to_vec()),
        Some(Ip::V6(b)) => Some(b.to_vec()),
        None => None,
    };
    let (Some(lo), Some(hi)) = (bytes(lo), bytes(hi)) else {
        return false;
    };
    if lo.len() != n.bytes.len() || hi.len() != lo.len() {
        return false;
    }
    // the query's first and last address
    let mut first = n.bytes.clone();
    let mut last = n.bytes.clone();
    let mut left = i64::from(n.bits);
    for (f, l) in first.iter_mut().zip(last.iter_mut()) {
        let k = keep(left);
        *f &= k;
        *l = (*l & k) | !k;
        left = left.saturating_sub(8);
    }
    first <= hi && last >= lo
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::indexing_slicing,
    reason = "tests"
)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn kind(line: &str) -> (&'static str, Option<String>, Option<&'static str>) {
        let e = parse_entry(line);
        (e.kind.name(), e.value, e.reason)
    }

    #[test]
    fn lines_as_banip_reads_them() {
        let v = |s: &str| Some(s.to_owned());
        assert_eq!(kind(""), ("blank", None, None));
        assert_eq!(kind(" \t"), ("blank", None, None));
        assert_eq!(
            kind("\0junk"),
            ("invalid", None, Some("unknown")),
            "embedded NUL rejected"
        );
        assert_eq!(kind("  # note"), ("comment", None, None));
        assert_eq!(parse_entry("  #  note ").comment.as_deref(), Some("note "));
        assert_eq!(kind(" 1.2.3.4"), ("invalid", None, Some("indent")));
        assert_eq!(kind("1.2.3.4"), ("v4", v("1.2.3.4"), None));
        assert_eq!(kind("1.2.3.0/24 # x"), ("v4", v("1.2.3.0/24"), None));
        assert_eq!(
            parse_entry("1.2.3.0/24   # x  ").comment.as_deref(),
            Some("x")
        );
        assert_eq!(kind("1.2.3.4 5.6.7.8"), ("invalid", None, Some("extra")));
        for bad in [
            "01.2.3.4",
            "1.2.3.256",
            "127.0.0.1",
            "0.0.0.0",
            "1.2.3.4/33",
            "1.2.3.4/01",
            "1.2.3",
        ] {
            assert_eq!(kind(bad).2, Some("address"), "{bad}");
        }
        assert_eq!(kind("0.0.0.0/8"), ("invalid", None, Some("address")));
        assert_eq!(kind("2001:DB8::1"), ("v6", v("2001:db8::1"), None));
        assert_eq!(kind("2001:db8::/32"), ("v6", v("2001:db8::/32"), None));
        for bad in [
            "::",
            "::1",
            "fe80::1",
            "::ffff:1.2.3.4",
            "2001:db8::/129",
            "2001:db8::/",
            "2001:db8::/x",
            "2001:db8::x",
            "2001:db8:::1",
            "1:2:3:4:5:6:7:8:9",
        ] {
            assert_eq!(kind(bad).2, Some("address"), "{bad}");
        }
        assert_eq!(
            kind("aa:bb:cc:dd:ee:ff"),
            ("mac", v("aa:bb:cc:dd:ee:ff"), None)
        );
        let m = parse_entry("AA:BB:CC:DD:EE:FF 192.168.1.2 # tv");
        assert_eq!(
            (
                m.kind,
                m.value.as_deref(),
                m.mac.as_deref(),
                m.ip4.as_deref(),
                m.ip6.as_deref()
            ),
            (
                Kind::Mac,
                Some("aa:bb:cc:dd:ee:ff 192.168.1.2"),
                Some("aa:bb:cc:dd:ee:ff"),
                Some("192.168.1.2"),
                None
            )
        );
        assert_eq!(kind("aa:bb:cc:dd:ee:ff/24 2001:db8::5").0, "mac");
        assert_eq!(kind("aa:bb:cc:dd:ee:ff x").2, Some("address"));
        assert_eq!(kind("aa:bb:cc:dd:ee:ff 1.2.3.4 x").2, Some("extra"));
        assert_eq!(kind("aa:bb:cc:dd:ee:ff/49").2, Some("address"));
        assert_eq!(kind("Example.COM"), ("domain", v("example.com"), None));
        assert_eq!(kind("a_b-c.d9.org"), ("domain", v("a_b-c.d9.org"), None));
        assert_eq!(kind("example.c0m").2, Some("unknown"));
        assert_eq!(kind("localhost").2, Some("unknown"));
        assert_eq!(kind("1.2.3.4.5").2, Some("address"));
        assert_eq!(kind("a.b c").2, Some("extra"));
        assert_eq!(kind("2001:db8::1 x").2, Some("extra"));
        assert_eq!(kind(&format!("{}.com", "a".repeat(64))).2, Some("unknown"));
        assert_eq!(kind("1.2.3.4\r"), ("v4", v("1.2.3.4"), None));
    }

    #[test]
    fn lists_and_lines() {
        let l = parse_list("1.2.3.4\r\n\n# c\nbad line\n");
        assert_eq!(l.len(), 4);
        assert_eq!((l[0].line, l[0].text.as_str()), (1, "1.2.3.4"));
        assert_eq!(l[1].kind, Kind::Blank);
        assert_eq!(parse_list("").len(), 0);
        assert_eq!(parse_list("\n").len(), 1);
        assert_eq!(
            format_entry("192.168.1.0/24", Some("milkflint: inside network lan")),
            format!(
                "192.168.1.0/24{}# milkflint: inside network lan",
                " ".repeat(31)
            )
        );
        assert_eq!(format_entry("1.2.3.4", Some("")), "1.2.3.4");
        assert_eq!(
            format_entry(&"a".repeat(50), Some("x")),
            format!("{}# x", "a".repeat(50))
        );
    }

    #[test]
    fn networks() {
        let n = |s: &str| cidr(s).unwrap();
        assert_eq!(n("1.2.3.4").bits, 32);
        assert_eq!(n("2001:db8::/32").fam, 6);
        assert_eq!(cidr("1.2.3.4/33"), None);
        assert_eq!(cidr("1.2.3.4/"), None);
        assert_eq!(cidr("1.2.3.4/0032").map(|x| x.bits), None);
        assert_eq!(cidr("1.2.3.4/032").map(|x| x.bits), Some(32));
        assert_eq!(cidr("x"), None);
        assert!(overlaps(
            Some(&n("192.168.1.0/24")),
            Some(&n("192.168.1.50"))
        ));
        assert!(!overlaps(
            Some(&n("192.168.1.0/24")),
            Some(&n("192.168.2.1"))
        ));
        assert!(overlaps(Some(&n("0.0.0.0/0")), Some(&n("8.8.8.8"))));
        assert!(!overlaps(Some(&n("::/0")), Some(&n("8.8.8.8"))));
        assert!(!overlaps(None, Some(&n("8.8.8.8"))));
        assert_eq!(
            network("192.168.1.1", 24, "24").as_deref(),
            Some("192.168.1.0/24")
        );
        assert_eq!(
            network("fd00:1:2:3::1", 64, "64").as_deref(),
            Some("fd00:1:2:3::/64")
        );
        assert_eq!(
            network("10.1.2.3", 0, "null").as_deref(),
            Some("0.0.0.0/null")
        );
        assert_eq!(network("nope", 8, "8"), None);
    }

    #[test]
    fn elements() {
        let none = |_: &str| Vec::new();
        let e = parse_entry("aa:bb:cc:dd:ee:ff");
        assert_eq!(
            elements_of("allowlist", &e, &none),
            [
                (
                    "allowlist.v4MAC".to_owned(),
                    "aa:bb:cc:dd:ee:ff . 0.0.0.0/0".to_owned()
                ),
                (
                    "allowlist.v6MAC".to_owned(),
                    "aa:bb:cc:dd:ee:ff . ::/0".to_owned()
                )
            ]
        );
        let d = parse_entry("example.com");
        let found = |_: &str| vec!["1.2.3.4".to_owned(), "2001:db8::1".to_owned()];
        assert_eq!(
            elements_of("blocklist", &d, &found),
            [
                ("blocklist.v4".to_owned(), "1.2.3.4".to_owned()),
                ("blocklist.v6".to_owned(), "2001:db8::1".to_owned())
            ]
        );
        let q = cidr("10.0.0.0/8").unwrap();
        assert!(element_matches(&q, "10.1.2.3"));
        assert!(element_matches(&q, "9.0.0.0-10.0.0.0"));
        assert!(!element_matches(&q, "11.0.0.0-12.0.0.0"));
        assert!(element_matches(&q, "10.255.0.0/16"));
        assert!(!element_matches(&q, "2001:db8::-2001:db8::5"));
        assert!(!element_matches(&q, "junk"));
        assert!(!element_matches(&q, "1.2.3-1.2.3.4"));
        assert!(!element_matches(&q, "10.0.0.0-2001:db8::5"));
        // one address of one family, and none of a comment
        let of = |line: &str| elements_of("blocklist", &parse_entry(line), &none);
        for (line, set, value) in [
            ("1.2.3.4 # x", "blocklist.v4", "1.2.3.4"),
            ("2001:db8::/32", "blocklist.v6", "2001:db8::/32"),
            (
                "aa:bb:cc:dd:ee:ff 10.0.0.2",
                "blocklist.v4MAC",
                "aa:bb:cc:dd:ee:ff . 10.0.0.2",
            ),
            (
                "aa:bb:cc:dd:ee:ff fd00::2",
                "blocklist.v6MAC",
                "aa:bb:cc:dd:ee:ff . fd00::2",
            ),
        ] {
            assert_eq!(of(line), [(set.to_owned(), value.to_owned())], "{line}");
        }
        assert_eq!(of("# x"), []);
    }

    proptest! {
        #[test]
        fn never_panics(s in "\\PC{0,80}") {
            let _ = parse_entry(&s);
            let _ = parse_list(&s);
            if let Some(n) = cidr(&s) {
                let _ = element_matches(&n, &s);
            }
        }

        #[test]
        fn any_v4_text_is_read_back(a in any::<u8>(), b in any::<u8>(), c in any::<u8>(), d in any::<u8>(), bits in 0_u32..=32) {
            let text = format!("{a}.{b}.{c}.{d}/{bits}");
            let e = parse_entry(&text);
            let ip = u32::from(Ipv4Addr::new(a, b, c, d));
            let mask = if bits == 0 { 0 } else { u32::MAX << (32 - bits) };
            let lo_mask = mask & 0xff00_0000;
            let covers_loopback = (ip & lo_mask) == (0x7f00_0000 & lo_mask);
            let expected = if bits == 0 || (a, b, c, d) == (0, 0, 0, 0) || covers_loopback {
                Kind::Invalid
            } else {
                Kind::V4
            };
            prop_assert_eq!(e.kind, expected);
            prop_assert_eq!(cidr(&text).map(|n| n.bits), Some(bits));
        }

        #[test]
        fn a_network_overlaps_its_own_addresses(a in any::<[u8; 4]>(), bits in 0_u32..=32, host in any::<[u8; 4]>()) {
            let net = Net { fam: 4, bytes: a.to_vec(), bits };
            // the host with the network's bits
            let mut h = host;
            let mut left = i64::from(bits);
            for (x, y) in h.iter_mut().zip(a) {
                let k = keep(left);
                *x = (y & k) | (*x & !k);
                left -= 8;
            }
            let addr = Net { fam: 4, bytes: h.to_vec(), bits: 32 };
            prop_assert!(overlaps(Some(&net), Some(&addr)));
        }
    }
}
