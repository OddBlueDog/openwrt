//! Names looked up as ucode's `resolv` module looks them up.
//!
//! `resolv.query(names, { type: [ 'A', 'AAAA' ], timeout })`: A and AAAA
//! questions over UDP to the nameservers of `/etc/resolv.conf` (the router's
//! own dnsmasq), every answer record kept under the name it's for, so a
//! CNAME's addresses come under the name it points to.
//!
//! Every question goes to every server at once, again each second until it
//! has an answer or the time is up (a lost packet costs a second, not the
//! whole wait); the first answer that matches its question counts.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use milkflint_core::inet::{self, Ip};
use tokio::net::UdpSocket;

/// What the answers held for one name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Record {
    /// IPv4 addresses, in the answers' order.
    pub a: Vec<String>,
    /// IPv6 addresses (musl's `inet_ntop` text).
    pub aaaa: Vec<String>,
    /// The names it's an alias of.
    pub cname: Vec<String>,
}

/// The answers: each name a record was for, in the order first seen.
pub type Answers = Vec<(String, Record)>;

const TYPE_A: u16 = 1;
const TYPE_CNAME: u16 = 5;
const TYPE_AAAA: u16 = 28;

/// Parses a server string as `resolv` takes one: `ADDR` or `ADDR#PORT`
/// (with optional `[...]` around IPv6 addresses, default port 53).
pub fn parse_server(text: &str) -> Option<SocketAddr> {
    let (addr, port) = match text.rsplit_once('#') {
        Some((a, p)) if !p.is_empty() && p.len() <= 5 && p.bytes().all(|c| c.is_ascii_digit()) => {
            (a, p.parse::<u16>().ok()?)
        }
        _ => (text, 53),
    };
    let addr = addr
        .strip_prefix('[')
        .and_then(|a| a.strip_suffix(']'))
        .unwrap_or(addr);
    Some(SocketAddr::new(addr.parse::<IpAddr>().ok()?, port))
}

/// Whether a name's address can be another host's. A filter may answer a
/// blocked name with `0.0.0.0` or `127.0.0.1`: what's sent there reaches
/// this router.
pub const fn is_another_host(a: Ipv4Addr) -> bool {
    !(a.octets()[0] == 0 || a.is_loopback() || a.is_multicast() || a.is_broadcast())
}

/// The nameservers of a `resolv.conf` text (port 53), in order.
pub fn nameservers(conf: &str) -> Vec<SocketAddr> {
    conf.lines()
        .filter_map(|l| {
            let mut w = l.split_ascii_whitespace();
            (w.next() == Some("nameserver"))
                .then(|| w.next())
                .flatten()
                .and_then(|a| a.parse::<IpAddr>().ok())
        })
        .map(|ip| SocketAddr::new(ip, 53))
        .collect()
}

/// A name in DNS's wire form; `None` when it can't be one (an empty or too
/// long label, a name past 253 bytes).
pub fn encode_name(name: &str) -> Option<Vec<u8>> {
    let name = name.strip_suffix('.').unwrap_or(name);
    if name.is_empty() || name.len() > 253 {
        return None;
    }
    let mut out = Vec::with_capacity(name.len().saturating_add(2));
    for label in name.split('.') {
        let len = u8::try_from(label.len())
            .ok()
            .filter(|l| (1..=63).contains(l))?;
        out.push(len);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    Some(out)
}

/// One question: id, recursion desired, the name and type, class IN.
fn question(id: u16, wire_name: &[u8], qtype: u16) -> Vec<u8> {
    let mut q = Vec::with_capacity(wire_name.len().saturating_add(16));
    q.extend_from_slice(&id.to_be_bytes());
    q.extend_from_slice(&[0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]);
    q.extend_from_slice(wire_name);
    q.extend_from_slice(&qtype.to_be_bytes());
    q.extend_from_slice(&1_u16.to_be_bytes());
    q
}

fn be16(p: &[u8], at: usize) -> Option<u16> {
    let b = p.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes([*b.first()?, *b.get(1)?]))
}

// The 255 octets of a DNS name include the final zero. Count label
// lengths as well as their data, including any suffix reached by pointer.
const LABEL_BYTES: usize = 254;

fn scan_name(
    p: &[u8],
    mut pos: usize,
    expand: bool,
    mut label: impl FnMut(&[u8]),
) -> Option<usize> {
    let mut left = LABEL_BYTES;
    let mut jumps = 64_u8;
    let mut end = None;
    loop {
        let len = *p.get(pos)?;
        match len {
            0 => return Some(end.unwrap_or(pos.checked_add(1)?)),
            1..=63 => {
                let from = pos.checked_add(1)?;
                pos = from.checked_add(usize::from(len))?;
                left = left.checked_sub(1)?.checked_sub(usize::from(len))?;
                label(p.get(from..pos)?);
            }
            0xc0..=0xff => {
                let target = usize::from(be16(p, pos)? & 0x3fff);
                if !expand {
                    return pos.checked_add(2);
                }
                if end.is_none() {
                    end = Some(pos.checked_add(2)?);
                }
                // A cycle can consist entirely of pointers.
                jumps = jumps.checked_sub(1)?;
                pos = target;
            }
            _ => return None,
        }
    }
}

/// Where the wire name ends, skipping a complete pointer without following it.
pub fn skip_name(p: &[u8], pos: usize) -> Option<usize> {
    scan_name(p, pos, false, |_| {})
}

/// Visit a name's labels, expanding pointers. Return the position after the
/// original name or pointer, or None for an invalid or overlong name.
pub fn walk_name(p: &[u8], pos: usize, label: impl FnMut(&[u8])) -> Option<usize> {
    scan_name(p, pos, true, label)
}

/// A (maybe compressed) name at `at`: its text and where the record goes on.
pub fn read_name(p: &[u8], at: usize) -> Option<(String, usize)> {
    let mut text = String::new();
    let end = walk_name(p, at, |bytes| {
        if !text.is_empty() {
            text.push('.');
        }
        text.push_str(&String::from_utf8_lossy(bytes));
    })?;
    Some((text, end))
}

/// Offset of the answers after a whole DNS header and all questions,
/// including the last question's type and class.
pub fn answer_offset(p: &[u8]) -> Option<usize> {
    let mut at = 12;
    for _ in 0..be16(p, 4)? {
        at = walk_name(p, at, |_| {})?.checked_add(4)?;
    }
    (at <= p.len()).then_some(at)
}

/// A reply's records, when it answers question `id` for `wire_name`/`qtype`.
/// Transient server errors (`SERVFAIL`, `REFUSED`, ...) return `None` so
/// another server or retry can still answer.
fn parse_reply(p: &[u8], id: u16, wire_name: &[u8], qtype: u16) -> Option<Records> {
    if be16(p, 0)? != id || p.get(2)? & 0x80 == 0 || be16(p, 4)? != 1 {
        return None;
    }
    let rcode = p.get(3)? & 0x0f;
    // NOERROR (0) and NXDOMAIN (3) are authoritative outcomes; transient
    // failures (SERVFAIL=2, REFUSED=5, ...) let fallback servers answer.
    if rcode != 0 && rcode != 3 {
        return None;
    }
    let ancount = be16(p, 6)?;
    // the question must be ours (names compared without case, class IN)
    let qend = 12_usize.checked_add(wire_name.len())?;
    let qname = p.get(12..qend)?;
    if !qname.eq_ignore_ascii_case(wire_name)
        || be16(p, qend)? != qtype
        || be16(p, qend.checked_add(2)?)? != 1
    {
        return None;
    }
    let mut at = qend.checked_add(4)?;
    let mut out = Vec::new();
    for _ in 0..ancount {
        let (owner, next) = read_name(p, at)?;
        let rtype = be16(p, next)?;
        let rclass = be16(p, next.checked_add(2)?)?;
        let rdlen = usize::from(be16(p, next.checked_add(8)?)?);
        let data_at = next.checked_add(10)?;
        let data = p.get(data_at..data_at.checked_add(rdlen)?)?.to_vec();
        if rclass == 1 {
            out.push((owner, rtype, data, data_at));
        }
        at = data_at.checked_add(rdlen)?;
    }
    Some(out)
}

fn record_for<'a>(answers: &'a mut Answers, name: &str) -> Option<&'a mut Record> {
    if !answers.iter().any(|(n, _)| n == name) {
        answers.push((name.to_owned(), Record::default()));
    }
    answers.iter_mut().find(|(n, _)| n == name).map(|(_, r)| r)
}

/// One reply's records, each under the name it's for.
type Records = Vec<(String, u16, Vec<u8>, usize)>;

fn add_records(answers: &mut Answers, reply: &[u8], records: Records) {
    for (owner, rtype, data, data_at) in records {
        let Some(r) = record_for(answers, &owner) else {
            continue;
        };
        match rtype {
            TYPE_A => {
                if let Ok(b) = <[u8; 4]>::try_from(data.as_slice()) {
                    r.a.push(inet::ntop(&Ip::V4(b)));
                }
            }
            TYPE_AAAA => {
                if let Ok(b) = <[u8; 16]>::try_from(data.as_slice()) {
                    r.aaaa.push(inet::ntop(&Ip::V6(b)));
                }
            }
            TYPE_CNAME => {
                if let Some((target, _)) =
                    read_name(reply, data_at).filter(|(t, _)| !r.cname.contains(t))
                {
                    r.cname.push(target);
                }
            }
            _ => {}
        }
    }
}

/// A random id for a question.
fn random_id() -> u16 {
    let mut b = [0_u8; 2];
    getrandom::fill(&mut b).unwrap_or(());
    u16::from_ne_bytes(b)
}

/// A question waiting for its answer: id, name (wire form), type, packet.
type Pending = Vec<(u16, Vec<u8>, u16, Vec<u8>)>;

/// The next datagram and sender on `sock` (never, without one).
async fn recv(sock: Option<&UdpSocket>) -> Option<(Vec<u8>, SocketAddr)> {
    let Some(s) = sock else {
        return std::future::pending().await;
    };
    let mut buf = vec![0_u8; 4096];
    let (n, from) = s.recv_from(&mut buf).await.ok()?;
    buf.truncate(n);
    Some((buf, from))
}

fn from_expected_server(servers: &[SocketAddr], from: SocketAddr) -> bool {
    servers.iter().any(|s| match (s, from) {
        (SocketAddr::V4(a), SocketAddr::V4(b)) => a == &b,
        (SocketAddr::V6(a), SocketAddr::V6(b)) => a == &b,
        (SocketAddr::V4(a), SocketAddr::V6(b)) => {
            b.ip().to_ipv4_mapped() == Some(*a.ip()) && b.port() == a.port()
        }
        (SocketAddr::V6(a), SocketAddr::V4(b)) => {
            a.ip().to_ipv4_mapped() == Some(*b.ip()) && a.port() == b.port()
        }
    })
}

/// Looks `names` up (A and AAAA) at `servers`, waiting at most `timeout`.
/// A name that can't be asked (malformed) is left out; no server, or no
/// answer, is no records.
pub async fn query(servers: &[SocketAddr], names: &[String], timeout: Duration) -> Answers {
    let mut answers = Answers::new();
    let mut pending: Pending = Vec::new();
    for n in names {
        let Some(wire) = encode_name(n) else { continue };
        for qtype in [TYPE_A, TYPE_AAAA] {
            let id = random_id();
            let q = question(id, &wire, qtype);
            pending.push((id, wire.clone(), qtype, q));
        }
    }
    if pending.is_empty() || servers.is_empty() {
        return answers;
    }
    let v4 = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await.ok();
    let v6 = UdpSocket::bind((Ipv6Addr::UNSPECIFIED, 0)).await.ok();
    let socket = |s: &SocketAddr| if s.is_ipv4() { &v4 } else { &v6 }.as_ref();
    if servers.iter().all(|s| socket(s).is_none()) {
        return answers;
    }
    let Some(deadline) = tokio::time::Instant::now().checked_add(timeout) else {
        return answers;
    };
    while !pending.is_empty() && tokio::time::Instant::now() < deadline {
        for s in servers {
            if let Some(sock) = socket(s) {
                for (_, _, _, q) in &pending {
                    drop(sock.send_to(q, s).await);
                }
            }
        }
        let until = tokio::time::Instant::now()
            .checked_add(Duration::from_secs(1))
            .map_or(deadline, |r| r.min(deadline));
        while !pending.is_empty() {
            let got = tokio::time::timeout_at(until, async {
                tokio::select! {
                    r = recv(v4.as_ref()) => r,
                    r = recv(v6.as_ref()) => r,
                }
            })
            .await;
            match got {
                Ok(Some((reply, from))) if from_expected_server(servers, from) => {
                    take_reply(&mut answers, &mut pending, &reply);
                }
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => break,
            }
        }
    }
    answers
}

fn take_reply(answers: &mut Answers, pending: &mut Pending, reply: &[u8]) {
    let found = pending
        .iter()
        .enumerate()
        .find_map(|(i, (id, wire, qtype, _))| {
            parse_reply(reply, *id, wire, *qtype).map(|records| (i, records))
        });
    if let Some((i, records)) = found {
        let _ = pending.remove(i);
        add_records(answers, reply, records);
    }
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

    #[test]
    fn servers_as_resolv_takes_them() {
        let at = |t: &str| parse_server(t).map(|a| a.to_string());
        assert_eq!(at("1.1.1.1").as_deref(), Some("1.1.1.1:53"));
        assert_eq!(at("1.1.1.1#5353").as_deref(), Some("1.1.1.1:5353"));
        assert_eq!(at("1.1.1.1#65535").as_deref(), Some("1.1.1.1:65535"));
        assert_eq!(at("[2001:db8::1]#54").as_deref(), Some("[2001:db8::1]:54"));
        assert_eq!(at("2001:db8::1").as_deref(), Some("[2001:db8::1]:53"));
        for bad in [
            "",
            "one.example",
            "1.1.1.1#",
            "1.1.1.1#65536",
            "1.1.1.1#000053",
            "1.1.1.1#+53",
            "[1.1.1.1",
        ] {
            assert_eq!(at(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_name_ends_where_it_says() {
        assert_eq!(skip_name(b"\x03www\0rest", 0), Some(5));
        assert_eq!(skip_name(b"xx\x01a\xc0\x0crest", 2), Some(6));
        // the longest label, and one past it (neither a label nor a pointer)
        let label = |len: u8| {
            let mut p = vec![len];
            p.resize(usize::from(len) + 1, b'a');
            p.push(0);
            p
        };
        assert_eq!(skip_name(&label(63), 0), Some(65));
        assert_eq!(skip_name(&label(64), 0), None);
        // a pointer's second byte must be there
        assert_eq!(skip_name(b"\x01a\xc0", 0), None);
        assert_eq!(skip_name(b"\x01a", 0), None);
        assert_eq!(skip_name(b"", 0), None);
    }

    #[test]
    fn the_longest_name() {
        let name = |len: usize| "a.".repeat(len / 2) + if len % 2 == 1 { "a" } else { "" };
        assert_eq!(name(253).len(), 253);
        assert!(encode_name(&name(253)).is_some());
        assert_eq!(encode_name(&format!("{}bb", name(252))), None);
    }

    #[test]
    fn only_the_servers_asked_may_answer() {
        let at = |t: &str| t.parse::<SocketAddr>().unwrap();
        let v4 = [at("192.0.2.1:53")];
        assert!(from_expected_server(&v4, at("192.0.2.1:53")));
        assert!(!from_expected_server(&v4, at("192.0.2.2:53")));
        assert!(!from_expected_server(&v4, at("192.0.2.1:54")));
        // the same server through an IPv6 socket
        assert!(from_expected_server(&v4, at("[::ffff:192.0.2.1]:53")));
        assert!(!from_expected_server(&v4, at("[::ffff:192.0.2.1]:54")));
        assert!(!from_expected_server(&v4, at("[::ffff:192.0.2.2]:53")));
        assert!(!from_expected_server(&v4, at("[2001:db8::1]:53")));
        let v6 = [at("[2001:db8::1]:53"), at("[::ffff:192.0.2.1]:53")];
        assert!(from_expected_server(&v6, at("[2001:db8::1]:53")));
        assert!(!from_expected_server(&v6, at("[2001:db8::1]:54")));
        assert!(from_expected_server(&v6, at("192.0.2.1:53")));
        assert!(!from_expected_server(&v6, at("192.0.2.1:54")));
        assert!(!from_expected_server(&v6, at("192.0.2.2:53")));
        assert!(!from_expected_server(&[], at("192.0.2.1:53")));
    }

    #[test]
    fn only_an_answer_to_the_question_counts() {
        let www = encode_name("www.example.com").unwrap();
        let q = question(0x1234, &www, TYPE_A);
        let good = answer(&q);
        let read = |p: &[u8]| parse_reply(p, 0x1234, &www, TYPE_A).map(|r| r.len());
        assert_eq!(read(&good), Some(2));
        let qend = 12 + www.len();
        // each of these alone makes it someone else's answer, or none
        for (what, byte, value) in [
            ("its id", 1, 0x35),
            ("a question, not an answer", 2, 0x01),
            ("no question in it", 5, 0),
            ("two questions in it", 5, 2),
            ("the server failed", 3, 0x82),
            ("the server refused", 3, 0x85),
            ("another name", 13, b'x'),
            ("another type", qend + 1, 28),
            ("another class", qend + 3, 3),
        ] {
            let mut p = good.clone();
            assert_ne!(p[byte], value, "{what}");
            p[byte] = value;
            assert_eq!(read(&p), None, "{what}");
        }
        // no such name is an answer; so is the name in capitals
        let mut p = good.clone();
        p[3] = 0x83;
        assert_eq!(read(&p), Some(2));
        let mut p = good;
        p[13] = b'W';
        assert_eq!(read(&p), Some(2));
    }

    #[test]
    fn wire_limit_is_on_the_expanded_name_including_the_root() {
        let mut wire = [1, b'a'].repeat(126);
        wire.push(0);
        let at = wire.len();
        wire.extend_from_slice(b"\x01b\xc0\x00");
        let (name, end) = read_name(&wire, at).unwrap();
        assert_eq!(name.len(), 253);
        assert_eq!(end, at + 4);
        assert_eq!(skip_name(&wire, at), Some(end));
        let longer = wire.len();
        wire.extend_from_slice(b"\x02bc\xc0\x00");
        assert_eq!(read_name(&wire, longer), None);
        let mut plain = [1, b'a'].repeat(127);
        plain.push(0);
        assert_eq!(skip_name(&plain, 0), Some(255));
        drop(plain.splice(0..2, [2, b'x', b'y']));
        assert_eq!(skip_name(&plain, 0), None);
        assert_eq!(read_name(&plain, 0), None);
    }

    #[test]
    fn names_that_never_end_or_run_on() {
        assert_eq!(read_name(b"\xc0\x00", 0), None);
        let label = |len: u8| {
            let mut p = vec![len];
            p.resize(usize::from(len) + 1, b'a');
            p.push(0);
            p
        };
        assert_eq!(read_name(&label(63), 0), Some(("a".repeat(63), 65)));
        assert_eq!(read_name(&label(64), 0), None);
        // Even with only a handful of labels, each length octet counts.
        let long = |n: usize| {
            let mut p = Vec::new();
            for _ in 0..n {
                p.push(63);
                p.extend_from_slice(&[b'a'; 63]);
            }
            p.push(0);
            p
        };
        assert_eq!(read_name(&long(3), 0).map(|(_, end)| end), Some(193));
        assert_eq!(read_name(&long(4), 0), None);
        assert_eq!(read_name(&long(16), 0), None);
        assert_eq!(read_name(&long(17), 0), None);
    }

    #[test]
    fn a_questions_id_cant_be_guessed() {
        let ids: std::collections::BTreeSet<u16> = (0..64).map(|_| random_id()).collect();
        assert!(ids.len() > 32, "{ids:?}");
    }

    #[test]
    fn records_that_say_nothing() {
        let a = encode_name("a.b").unwrap();
        let mut reply = answer(&question(7, &a, TYPE_A));
        let mut elsewhere = rr(true, &[], TYPE_A, &[192, 0, 2, 9]);
        elsewhere[5] = 3; // another class
        let records = [
            elsewhere,
            rr(true, &[], TYPE_A, &[192, 0, 2]),
            rr(true, &[], TYPE_AAAA, &[192, 0, 2, 1]),
            rr(true, &[], TYPE_CNAME, &[0xc0]),
            rr(true, &[], 16, b"\x01x"),
            rr(true, &[], TYPE_CNAME, &a),
            rr(true, &[], TYPE_CNAME, &a),
        ];
        reply[7] = u8::try_from(records.len()).unwrap();
        reply.extend(records.concat());
        let read = parse_reply(&reply, 7, &a, TYPE_A).unwrap();
        assert_eq!(read.len(), 6);
        let mut answers = Answers::new();
        add_records(&mut answers, &reply, read);
        let only = Record {
            cname: vec!["a.b".to_owned()],
            ..Record::default()
        };
        assert_eq!(answers, [("a.b".to_owned(), only)]);
        assert_eq!(skip_name(&[1, b'a'].repeat(200), 0), None);
    }

    #[tokio::test]
    async fn a_server_on_ipv6_and_a_wait_without_end() {
        let sock = UdpSocket::bind("[::1]:0").await.unwrap();
        let at = [sock.local_addr().unwrap()];
        let names = ["www.example.com".to_owned()];
        let answers = async {
            let mut buf = [0_u8; 512];
            for _ in 0..2 {
                let (n, from) = sock.recv_from(&mut buf).await.unwrap();
                let _ = sock.send_to(&answer(&buf[..n]), from).await;
            }
        };
        let (got, ()) = tokio::join!(query(&at, &names, Duration::from_secs(5)), answers);
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(query(&at, &names, Duration::MAX).await, Answers::new());
        assert_eq!(
            query(&at, &[], Duration::from_secs(5)).await,
            Answers::new()
        );
    }

    fn rr(name_ptr: bool, owner: &[u8], rtype: u16, data: &[u8]) -> Vec<u8> {
        let mut r = Vec::new();
        if name_ptr {
            r.extend_from_slice(&[0xc0, 12]);
        } else {
            r.extend_from_slice(owner);
        }
        r.extend_from_slice(&rtype.to_be_bytes());
        r.extend_from_slice(&[0, 1, 0, 0, 0, 60]);
        r.extend_from_slice(&u16::try_from(data.len()).unwrap().to_be_bytes());
        r.extend_from_slice(data);
        r
    }

    /// A reply to `q`: www.example.com is a CNAME of example.com, which
    /// has one address of each family; anything else is NXDOMAIN.
    fn answer(q: &[u8]) -> Vec<u8> {
        let qend = q.len() - 4;
        let qname = &q[12..qend];
        let qtype = u16::from_be_bytes([q[qend], q[qend + 1]]);
        let www = encode_name("www.example.com").unwrap();
        let apex = encode_name("example.com").unwrap();
        let mut records = Vec::new();
        let mut rcode = 0;
        if qname == www.as_slice() {
            records.push(rr(true, &[], TYPE_CNAME, &apex));
            let at = |t, d: &[u8]| rr(false, &apex, t, d);
            records.push(if qtype == TYPE_A {
                at(TYPE_A, &[93, 184, 216, 34])
            } else {
                let mut v6 = [0_u8; 16];
                v6[0] = 0x26;
                v6[1] = 0x06;
                v6[15] = 1;
                at(TYPE_AAAA, &v6)
            });
        } else {
            rcode = 3;
        }
        let mut r = q[..12].to_vec();
        r[2] = 0x81;
        r[3] = 0x80 | rcode;
        r[6..8].copy_from_slice(&u16::try_from(records.len()).unwrap().to_be_bytes());
        r.extend_from_slice(&q[12..]);
        for x in records {
            r.extend_from_slice(&x);
        }
        r
    }

    /// A right answer, sent from somewhere other than the server asked.
    #[tokio::test]
    async fn an_answer_from_elsewhere_is_not_taken() {
        let asked = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let elsewhere = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let at = asked.local_addr().unwrap();
        let (sent, mut was_sent) = tokio::sync::mpsc::unbounded_channel();
        drop(tokio::spawn(async move {
            let mut buf = [0_u8; 512];
            while let Ok((n, from)) = asked.recv_from(&mut buf).await {
                let _ = elsewhere.send_to(&answer(&buf[..n]), from).await;
                let _ = sent.send(());
            }
        }));
        let names = ["www.example.com".to_owned()];
        let got = query(&[at], &names, Duration::from_millis(400)).await;
        assert!(was_sent.try_recv().is_ok(), "nothing was answered");
        assert_eq!(got, Answers::new());
    }

    async fn server(drop_first: bool) -> SocketAddr {
        let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = sock.local_addr().unwrap();
        drop(tokio::spawn(async move {
            let mut buf = [0_u8; 512];
            let mut dropped = !drop_first;
            while let Ok((n, from)) = sock.recv_from(&mut buf).await {
                if !dropped {
                    dropped = true;
                    continue;
                }
                let _ = sock.send_to(&answer(&buf[..n]), from).await;
            }
        }));
        addr
    }

    #[tokio::test]
    async fn names_and_aliases() {
        let at = server(false).await;
        let got = query(
            &[at],
            &[
                "www.example.com".to_owned(),
                "nope.invalid".to_owned(),
                "a..b".to_owned(),
            ],
            Duration::from_secs(2),
        )
        .await;
        let find = |n: &str| got.iter().find(|(k, _)| k == n).map(|(_, r)| r.clone());
        assert_eq!(find("www.example.com").unwrap().cname, ["example.com"]);
        let apex = find("example.com").unwrap();
        assert_eq!(apex.a, ["93.184.216.34"]);
        assert_eq!(apex.aaaa, ["2606::1"]);
        assert_eq!(find("nope.invalid"), None);
    }

    #[tokio::test]
    async fn a_lost_packet_is_sent_again() {
        let at = server(true).await;
        let started = std::time::Instant::now();
        let got = query(
            &[at],
            &["www.example.com".to_owned()],
            Duration::from_millis(2500),
        )
        .await;
        assert!(
            got.iter()
                .any(|(n, r)| n == "example.com" && !r.a.is_empty())
        );
        assert!(started.elapsed() < Duration::from_millis(2400));
    }

    #[tokio::test]
    async fn no_server_no_answers() {
        assert_eq!(
            query(&[], &["x.y".to_owned()], Duration::from_millis(50)).await,
            Answers::new()
        );
        // nothing listening: the time is up, nothing found
        let none = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = none.local_addr().unwrap();
        drop(none);
        let got = query(&[addr], &["x.y".to_owned()], Duration::from_millis(300)).await;
        assert_eq!(got, Answers::new());
    }

    #[test]
    fn resolv_conf() {
        assert_eq!(
            nameservers("search lan\nnameserver 127.0.0.1\nnameserver ::1\n# x\nnameserver bad\n"),
            vec![
                "127.0.0.1:53".parse::<SocketAddr>().unwrap(),
                "[::1]:53".parse().unwrap()
            ]
        );
    }

    #[test]
    fn a_blocked_names_address_is_no_other_host() {
        for blocked in ["0.0.0.0", "0.0.0.1", "127.0.0.1", "127.0.0.53", "224.0.0.1"] {
            assert!(!is_another_host(blocked.parse().unwrap()), "{blocked}");
        }
        assert!(!is_another_host(Ipv4Addr::BROADCAST));
        // a server of one's own at home is one
        for host in ["9.9.9.9", "192.168.1.5", "10.0.0.1", "100.64.0.1"] {
            assert!(is_another_host(host.parse().unwrap()), "{host}");
        }
    }

    #[test]
    fn wire_names() {
        assert_eq!(encode_name("a.bc").unwrap(), b"\x01a\x02bc\x00");
        assert_eq!(encode_name("a.bc.").unwrap(), b"\x01a\x02bc\x00");
        for bad in ["", ".", "a..b", &"x".repeat(64), &"a.".repeat(130)] {
            assert_eq!(encode_name(bad), None, "{bad}");
        }
    }

    proptest! {
        #[test]
        fn replies_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..300)) {
            let wire = encode_name("a.b").unwrap();
            let _ = parse_reply(&bytes, 0, &wire, TYPE_A);
            let _ = read_name(&bytes, 0);
            let mut answers = Answers::new();
            let mut pending: Pending = vec![(u16::from_be_bytes([bytes.first().copied().unwrap_or(0), bytes.get(1).copied().unwrap_or(0)]), wire, TYPE_A, Vec::new())];
            take_reply(&mut answers, &mut pending, &bytes);
        }
    }
}
