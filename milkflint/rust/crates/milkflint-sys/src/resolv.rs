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

/// Where the wire name at `at` ends (skipping labels or a 2-byte pointer);
/// `None` if malformed, truncated, or exceeding 128 labels.
pub fn skip_name(p: &[u8], mut pos: usize) -> Option<usize> {
    for _ in 0..128 {
        let len = *p.get(pos)?;
        if len == 0 {
            return pos.checked_add(1);
        }
        if len & 0xc0 == 0xc0 {
            let after = pos.checked_add(2)?;
            return (after <= p.len()).then_some(after);
        }
        if len > 63 {
            return None;
        }
        pos = pos.checked_add(1)?.checked_add(usize::from(len))?;
    }
    None
}

/// A (maybe compressed) name at `at`: its text and where the record goes on.
pub fn read_name(p: &[u8], at: usize) -> Option<(String, usize)> {
    let mut labels: Vec<String> = Vec::new();
    let mut total_len = 0_usize;
    let mut pos = at;
    let mut end = None;
    // pointers can't go on for ever
    for _ in 0..128 {
        let len = *p.get(pos)?;
        if len == 0 {
            let after = end.unwrap_or(pos.checked_add(1)?);
            return Some((labels.join("."), after));
        }
        if len & 0xc0 == 0xc0 {
            let target = usize::from(be16(p, pos)? & 0x3fff);
            if end.is_none() {
                end = Some(pos.checked_add(2)?);
            }
            pos = target;
            continue;
        }
        if len > 63 {
            return None;
        }
        let from = pos.checked_add(1)?;
        let to = from.checked_add(usize::from(len))?;
        total_len = total_len.saturating_add(usize::from(len)).saturating_add(1);
        if total_len > 1024 {
            return None;
        }
        labels.push(String::from_utf8_lossy(p.get(from..to)?).into_owned());
        pos = to;
    }
    None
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
    match s.recv_from(&mut buf).await {
        Ok((n, from)) => {
            buf.truncate(n);
            Some((buf, from))
        }
        Err(_) => None,
    }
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
    let has_usable = servers.iter().any(|s| {
        if s.is_ipv4() {
            v4.is_some()
        } else {
            v6.is_some()
        }
    });
    if !has_usable {
        return answers;
    }
    let Some(deadline) = tokio::time::Instant::now().checked_add(timeout) else {
        return answers;
    };
    while !pending.is_empty() && tokio::time::Instant::now() < deadline {
        for s in servers {
            let sock = if s.is_ipv4() {
                v4.as_ref()
            } else {
                v6.as_ref()
            };
            if let Some(sock) = sock {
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
