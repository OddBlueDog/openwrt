//! DNS on the wire, as ucode's `resolv` module asks and reads it.
//!
//! The ucode probe timed its lookups through `resolv`: one `A` question with an
//! EDNS0 record for 4096-byte answers, the `RD` and `AD` flags; an answer's
//! `A` records counted under the name they're for, so a name that is a
//! `CNAME` has none of its own (checked in the VM: `www.github.com` gives
//! `{ CNAME: [...] }`, its address under `github.com`).

use std::fmt::Write as _;
use std::net::{Ipv4Addr, SocketAddr};

use milkflint_sys::resolv;

/// `RD` (recursion desired) and `AD`, as resolv sets them.
const FLAGS: u16 = 0x0120;
/// The answer size EDNS0 offers.
const EDNS_SIZE: u16 = 4096;
const TYPE_A: u16 = 1;
const TYPE_OPT: u16 = 41;
const CLASS_IN: u16 = 1;
/// The most compression pointers a name may follow.
const MAX_JUMPS: usize = 64;

/// An `A` question for `name`; `None` for a name DNS can't carry (an empty
/// label, one over 63 bytes, a name over 253).
pub fn query(id: u16, name: &str) -> Option<Vec<u8>> {
    let name = name.strip_suffix('.').unwrap_or(name);
    if name.is_empty() || name.len() > 253 {
        return None;
    }
    let mut q = Vec::with_capacity(name.len().saturating_add(29));
    q.extend_from_slice(&id.to_be_bytes());
    q.extend_from_slice(&FLAGS.to_be_bytes());
    // one question, one additional record (EDNS0)
    q.extend_from_slice(&[0, 1, 0, 0, 0, 0, 0, 1]);
    for label in name.split('.') {
        let len = u8::try_from(label.len())
            .ok()
            .filter(|l| (1..=63).contains(l))?;
        q.push(len);
        q.extend_from_slice(label.as_bytes());
    }
    q.push(0);
    q.extend_from_slice(&TYPE_A.to_be_bytes());
    q.extend_from_slice(&CLASS_IN.to_be_bytes());
    // OPT: root name, type 41, the UDP size, no extended flags, no data
    q.push(0);
    q.extend_from_slice(&TYPE_OPT.to_be_bytes());
    q.extend_from_slice(&EDNS_SIZE.to_be_bytes());
    q.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    Some(q)
}

/// What an answer says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// Its question's id.
    pub id: u16,
    /// Its result: 0 an answer, 2 server failure, 3 no such name.
    pub rcode: u8,
    /// Each `A` record: the name it's for (as `dn_expand` writes it) and
    /// the address.
    pub a: Vec<(String, Ipv4Addr)>,
}

impl Reply {
    /// The addresses for `name` itself (resolv's `r[name].A`), ignoring
    /// trailing dots and ASCII case.
    pub fn addresses<'a>(&'a self, name: &'a str) -> impl Iterator<Item = Ipv4Addr> + 'a {
        let want = name.trim_end_matches('.');
        self.a
            .iter()
            .filter(move |(n, _)| n.trim_end_matches('.').eq_ignore_ascii_case(want))
            .map(|(_, a)| *a)
    }

    /// The name's address, an alias's under the name it points to; `None`
    /// when it has none, or a filter gave its own ([`resolv::is_another_host`]).
    pub fn host(&self) -> Option<Ipv4Addr> {
        self.a
            .iter()
            .map(|(_, a)| *a)
            .find(|a| resolv::is_another_host(*a))
    }
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    let two = b.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes([*two.first()?, *two.get(1)?]))
}

/// A name at `at`: its text (labels joined by dots, `.` and `\` in a label
/// escaped, other unprintable bytes as `\DDD`, as `dn_expand` writes them)
/// and where the record goes on.
fn name_at(b: &[u8], mut at: usize) -> Option<(String, usize)> {
    let mut out = String::new();
    let mut next = None;
    let mut jumps = 0_usize;
    loop {
        let len = *b.get(at)?;
        match len & 0xc0 {
            0xc0 => {
                let ptr = usize::from(u16_at(b, at)? & 0x3fff);
                if next.is_none() {
                    next = Some(at.checked_add(2)?);
                }
                jumps = jumps.checked_add(1)?;
                if jumps > MAX_JUMPS {
                    return None;
                }
                at = ptr;
            }
            0 if len == 0 => {
                return Some((out, next.unwrap_or(at.checked_add(1)?)));
            }
            0 => {
                let start = at.checked_add(1)?;
                let label = b.get(start..start.checked_add(usize::from(len))?)?;
                if !out.is_empty() {
                    out.push('.');
                }
                for &c in label {
                    match c {
                        b'.' | b'\\' => {
                            out.push('\\');
                            out.push(char::from(c));
                        }
                        0x21..=0x7e => out.push(char::from(c)),
                        // writing to a String can't fail
                        _ => write!(out, "\\{c:03}").unwrap_or(()),
                    }
                }
                if out.len() > 1024 {
                    return None;
                }
                at = start.checked_add(usize::from(len))?;
            }
            _ => return None,
        }
    }
}

/// Skips a DNS wire name at `at` without allocating, returning where the
/// following fields begin while validating bounds and compression jumps.
fn skip_name(b: &[u8], mut at: usize) -> Option<usize> {
    let mut next = None;
    let mut jumps = 0_usize;
    let mut len_seen = 0_usize;
    loop {
        let len = *b.get(at)?;
        match len & 0xc0 {
            0xc0 => {
                let ptr = usize::from(u16_at(b, at)? & 0x3fff);
                if next.is_none() {
                    next = Some(at.checked_add(2)?);
                }
                jumps = jumps.checked_add(1)?;
                if jumps > MAX_JUMPS {
                    return None;
                }
                at = ptr;
            }
            0 if len == 0 => {
                return Some(next.unwrap_or(at.checked_add(1)?));
            }
            0 => {
                let start = at.checked_add(1)?;
                let end = start.checked_add(usize::from(len))?;
                if end > b.len() {
                    return None;
                }
                len_seen = len_seen.saturating_add(usize::from(len)).saturating_add(1);
                if len_seen > 1025 {
                    return None;
                }
                at = end;
            }
            _ => return None,
        }
    }
}

/// Reads an answer; `None` for bytes that aren't one.
pub fn parse(b: &[u8]) -> Option<Reply> {
    let id = u16_at(b, 0)?;
    let flags = u16_at(b, 2)?;
    // a question, not an answer
    if flags & 0x8000 == 0 {
        return None;
    }
    let questions = u16_at(b, 4)?;
    let answers = u16_at(b, 6)?;
    let mut at = 12_usize;
    for _ in 0..questions {
        let after = skip_name(b, at)?;
        at = after.checked_add(4)?;
    }
    let mut a = Vec::with_capacity(usize::from(answers).min(8));
    for _ in 0..answers {
        let after = skip_name(b, at)?;
        let rtype = u16_at(b, after)?;
        let class = u16_at(b, after.checked_add(2)?)?;
        let len = usize::from(u16_at(b, after.checked_add(8)?)?);
        let data_at = after.checked_add(10)?;
        let data = b.get(data_at..data_at.checked_add(len)?)?;
        if let ([w, x, y, z], TYPE_A, CLASS_IN) = (data, rtype, class) {
            let (name, _) = name_at(b, at)?;
            a.push((name, Ipv4Addr::new(*w, *x, *y, *z)));
        }
        at = data_at.checked_add(len)?;
    }
    let rcode = u8::try_from(flags & 0x000f).ok()?;
    Some(Reply { id, rcode, a })
}

/// A server as resolv takes one: an address, `#port` optional (53).
pub fn server(text: &str) -> Option<SocketAddr> {
    resolv::parse_server(text)
}

/// The nameservers of a `resolv.conf` (at most three, as libc's; the
/// router itself when there are none).
pub fn nameservers(resolv_conf: &str) -> Vec<SocketAddr> {
    let mut out = resolv::nameservers(resolv_conf);
    if out.is_empty() {
        out.push(SocketAddr::new(
            std::net::IpAddr::V4(Ipv4Addr::LOCALHOST),
            53,
        ));
    }
    out
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn asks_as_resolv_did() {
        // what ucode's resolv sent for openwrt.org, caught in the VM
        assert_eq!(
            query(0xf4f0, "openwrt.org").unwrap(),
            hex("f4f001200001000000000001076f70656e777274036f726700000100010000291000000000000000")
        );
        assert!(query(1, "a..b").is_none());
        assert!(query(1, "").is_none());
        assert!(query(1, &"a".repeat(64)).is_none());
        assert_eq!(query(1, "openwrt.org."), query(1, "openwrt.org"));
    }

    /// An answer for `name` with these records (a CNAME by pointer, A).
    fn answer(id: u16, rcode: u8) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(&id.to_be_bytes());
        b.extend_from_slice(&(0x8180_u16 | u16::from(rcode)).to_be_bytes());
        b.extend_from_slice(&[0, 1, 0, 2, 0, 0, 0, 0]);
        // question: www.github.com A IN (at 12)
        b.extend_from_slice(b"\x03www\x06github\x03com\x00\x00\x01\x00\x01");
        // CNAME www.github.com -> github.com (a pointer to offset 16)
        b.extend_from_slice(&[0xc0, 12, 0, 5, 0, 1, 0, 0, 0, 60, 0, 2, 0xc0, 16]);
        // A github.com
        b.extend_from_slice(&[0xc0, 16, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 20, 254, 76, 112]);
        b
    }

    #[test]
    fn reads_answers_by_their_names() {
        let r = parse(&answer(7, 0)).unwrap();
        assert_eq!(r.id, 7);
        assert_eq!(r.rcode, 0);
        assert_eq!(r.addresses("www.github.com").count(), 0);
        assert_eq!(
            r.addresses("github.com").collect::<Vec<_>>(),
            vec![Ipv4Addr::new(20, 254, 76, 112)]
        );
        // a host is found through its alias, not at a filter's address
        assert_eq!(r.host(), Some(Ipv4Addr::new(20, 254, 76, 112)));
        let blocked = Reply {
            a: vec![("dns.example".to_owned(), Ipv4Addr::UNSPECIFIED)],
            ..r
        };
        assert_eq!(blocked.host(), None);
        assert_eq!(parse(&answer(7, 3)).unwrap().rcode, 3);
        // a query isn't an answer; a cut one isn't either
        assert!(parse(&query(1, "openwrt.org").unwrap()).is_none());
        let full = answer(7, 0);
        assert!(parse(&full[..full.len() - 2]).is_none());
        // a pointer to itself
        let mut l = full[..12].to_vec();
        l[5] = 1;
        l.extend_from_slice(&[0xc0, 12]);
        assert!(parse(&l).is_none());
    }

    #[test]
    fn servers_and_resolv_conf() {
        assert_eq!(server("10.0.2.3"), Some("10.0.2.3:53".parse().unwrap()));
        assert_eq!(
            server("127.0.0.1#5354"),
            Some("127.0.0.1:5354".parse().unwrap())
        );
        assert_eq!(server("::1#5354"), Some("[::1]:5354".parse().unwrap()));
        assert_eq!(server("::1"), Some("[::1]:53".parse().unwrap()));
        assert_eq!(server("1.2.3.4#99999"), None);
        assert_eq!(server("example.com"), None);
        assert_eq!(
            nameservers("search lan\nnameserver 127.0.0.1\nnameserver ::1\n"),
            vec!["127.0.0.1:53".parse().unwrap(), "[::1]:53".parse().unwrap()]
        );
        assert_eq!(nameservers(""), vec!["127.0.0.1:53".parse().unwrap()]);
    }

    proptest! {
        #[test]
        fn any_bytes_never_panic(b in prop::collection::vec(any::<u8>(), 0..600)) {
            let _ = parse(&b);
        }

        #[test]
        fn names_round_trip(labels in prop::collection::vec("[a-z0-9-]{1,20}", 1..5)) {
            let name = labels.join(".");
            let q = query(9, &name).unwrap();
            let (got, _) = name_at(&q, 12).unwrap();
            prop_assert_eq!(got, name);
        }

        #[test]
        fn server_text_never_panics(s in ".{0,40}") {
            let _ = server(&s);
            let _ = nameservers(&s);
        }
    }
}
