//! DNS on the wire, as `bench-dns` asked and read it.
//!
//! An `A` question with recursion desired, and from a reply its rcode, how
//! many `A` answers it has and the lowest TTL. Also an `A` lookup through
//! the router's resolver for the prober's targets (ucode's `resolv`).

use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use milkflint_sys::resolv;
use tokio::net::UdpSocket;

/// An `A` question for `name`, recursion desired.
pub fn packet(id: u16, name: &str) -> Vec<u8> {
    let [hi, lo] = id.to_be_bytes();
    let mut q = vec![hi, lo, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in name.split('.') {
        q.push(u8::try_from(label.len()).unwrap_or(u8::MAX));
        q.extend_from_slice(label.as_bytes());
    }
    q.extend_from_slice(&[0, 0, 1, 0, 1]);
    q
}

fn byte(d: &[u8], i: usize) -> usize {
    usize::from(d.get(i).copied().unwrap_or(0))
}

fn u16_at(d: &[u8], i: usize) -> usize {
    (byte(d, i) << 8) | byte(d, i.saturating_add(1))
}

fn u32_at(d: &[u8], i: usize) -> i64 {
    let b = |k: usize| i64::try_from(byte(d, i.saturating_add(k))).unwrap_or(0);
    (b(0) << 24) | (b(1) << 16) | (b(2) << 8) | b(3)
}

/// Where the name at `i` ends (a pointer ends it), `None` past 128 labels
/// or the end.
pub fn skip_name(d: &[u8], i: usize) -> Option<usize> {
    resolv::skip_name(d, i)
}

/// What a reply said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Answer {
    /// Its rcode.
    pub rc: u8,
    /// Its `A` answers.
    pub n: i64,
    /// The lowest TTL of its answers.
    pub ttl: Option<i64>,
}

/// A reply's rcode, `A` answers and lowest TTL; `None` if it isn't the
/// reply to `id`.
pub fn parse(d: &[u8], id: u16) -> Option<Answer> {
    if d.len() < 12 || u16_at(d, 0) != usize::from(id) || byte(d, 2) & 0x80 == 0 {
        return None;
    }
    let mut out = Answer {
        rc: u8::try_from(byte(d, 3) & 15).unwrap_or(0),
        n: 0,
        ttl: None,
    };
    let mut i = Some(12_usize);
    // ucode's `skip_name(d, i) + 4`: a name it can't read is null, and
    // null + 4 is 4
    for _ in 0..u16_at(d, 4) {
        let Some(at) = i else {
            break;
        };
        i = Some(skip_name(d, at).map_or(4, |x| x.saturating_add(4)));
    }
    for _ in 0..u16_at(d, 6) {
        let Some(at) = i.filter(|at| at.saturating_add(10) <= d.len()) else {
            break;
        };
        let Some(at) = skip_name(d, at).filter(|at| at.saturating_add(10) <= d.len()) else {
            break;
        };
        let ttl = u32_at(d, at.saturating_add(4));
        if u16_at(d, at) == 1 {
            out.n = out.n.saturating_add(1);
        }
        if out.ttl.is_none_or(|t| ttl < t) {
            out.ttl = Some(ttl);
        }
        i = Some(
            at.saturating_add(10)
                .saturating_add(u16_at(d, at.saturating_add(8))),
        );
    }
    Some(out)
}

/// The `A` records for `name` itself in the reply to `id` (none for an
/// alias's: ucode's `resolv` keyed them by their own names), with its
/// rcode.
pub fn a_records(d: &[u8], id: u16, name: &str) -> Option<(u8, Vec<Ipv4Addr>)> {
    let rc = parse(d, id)?.rc;
    let mut i = 12_usize;
    for _ in 0..u16_at(d, 4) {
        i = skip_name(d, i)?.saturating_add(4);
    }
    let mut out = Vec::new();
    for _ in 0..u16_at(d, 6) {
        let (owner, at) = resolv::read_name(d, i)?;
        let len = u16_at(d, at.saturating_add(8));
        let data = at.saturating_add(10);
        if u16_at(d, at) == 1
            && len == 4
            && owner.eq_ignore_ascii_case(name)
            && let Some(b) = d.get(data..data.saturating_add(4))
            && let Ok(b) = <[u8; 4]>::try_from(b)
        {
            out.push(Ipv4Addr::from(b));
        }
        i = data.saturating_add(len);
    }
    Some((rc, out))
}

/// The nameservers of a `resolv.conf` (three at most, as libc's).
pub fn nameservers(conf: &str) -> Vec<SocketAddr> {
    resolv::nameservers(conf).into_iter().take(3).collect()
}

async fn recv_opt(sock: Option<&UdpSocket>, buf: &mut [u8]) -> Option<(usize, SocketAddr)> {
    match sock {
        Some(s) => s.recv_from(buf).await.ok(),
        None => std::future::pending().await,
    }
}

/// `host`'s first IPv4 address through these servers, asked again after
/// a second, given up on after two (ucode's `resolv.query`, timeout 2000);
/// none when a filter gave its own ([`resolv::is_another_host`]).
pub async fn resolve(servers: &[SocketAddr], host: &str, id: u16) -> Option<Ipv4Addr> {
    if servers.is_empty() {
        return None;
    }
    let q = packet(id, host);
    let v4 = UdpSocket::bind("0.0.0.0:0").await.ok();
    let v6 = UdpSocket::bind("[::]:0").await.ok();
    let started = tokio::time::Instant::now();
    let mut buf4 = [0_u8; 4096];
    let mut buf6 = [0_u8; 4096];
    for round in 0..2_u32 {
        for s in servers {
            let sock = if s.is_ipv4() {
                v4.as_ref()
            } else {
                v6.as_ref()
            };
            if let Some(sock) = sock {
                drop(sock.send_to(&q, *s).await);
            }
        }
        let until =
            started.checked_add(Duration::from_millis(if round == 0 { 1000 } else { 2000 }))?;
        while tokio::time::Instant::now() < until {
            let left = until.saturating_duration_since(tokio::time::Instant::now());
            let pkt: Option<(&[u8], SocketAddr)> = tokio::select! {
                res = recv_opt(v4.as_ref(), &mut buf4) => res.and_then(|(n, from)| Some((buf4.get(..n)?, from))),
                res = recv_opt(v6.as_ref(), &mut buf6) => res.and_then(|(n, from)| Some((buf6.get(..n)?, from))),
                () = tokio::time::sleep(left) => None,
            };
            let Some((d, from)) = pkt else {
                break;
            };
            if !servers.contains(&from) {
                continue;
            }
            match a_records(d, id, host) {
                Some((0, list)) => {
                    return list.into_iter().find(|a| resolv::is_another_host(*a));
                }
                Some((3, _)) => return None,
                _ => {}
            }
        }
    }
    None
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    reason = "tests"
)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn reply(id: u16, answers: &[(u16, u32, &[u8])]) -> Vec<u8> {
        let mut d = packet(id, "www.example.com");
        d[2] |= 0x80;
        d[7] = u8::try_from(answers.len()).unwrap();
        for (ty, ttl, data) in answers {
            d.extend_from_slice(&[0xc0, 12]);
            d.extend_from_slice(&ty.to_be_bytes());
            d.extend_from_slice(&[0, 1]);
            d.extend_from_slice(&ttl.to_be_bytes());
            d.extend_from_slice(&u16::try_from(data.len()).unwrap().to_be_bytes());
            d.extend_from_slice(data);
        }
        d
    }

    #[tokio::test]
    async fn a_host_a_filter_blocks_has_no_address() {
        for (address, found) in [
            ([0, 0, 0, 0], None),
            ([192, 0, 2, 7], Some(Ipv4Addr::new(192, 0, 2, 7))),
        ] {
            let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let at = sock.local_addr().unwrap();
            let answering = tokio::spawn(async move {
                let mut buf = [0_u8; 512];
                let (_, from) = sock.recv_from(&mut buf).await.unwrap();
                let a = reply(7, &[(1, 60, &address)]);
                let _ = sock.send_to(&a, from).await.unwrap();
            });
            assert_eq!(resolve(&[at], "www.example.com", 7).await, found);
            answering.await.unwrap();
        }
    }

    #[test]
    fn questions_and_answers() {
        let q = packet(0x1234, "a.bc");
        assert_eq!(
            q,
            [
                0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 1, b'a', 2, b'b', b'c', 0, 0, 1, 0, 1
            ]
        );
        let d = reply(
            7,
            &[
                (5, 300, b"\x03www\xc0\x10"),
                (1, 60, &[1, 2, 3, 4]),
                (1, 4_000_000_000, &[5, 6, 7, 8]),
            ],
        );
        assert_eq!(
            parse(&d, 7),
            Some(Answer {
                rc: 0,
                n: 2,
                ttl: Some(60)
            })
        );
        assert_eq!(parse(&d, 8), None);
        assert_eq!(parse(&q, 0x1234), None);
        let (rc, a) = a_records(&d, 7, "WWW.example.com").unwrap();
        assert_eq!(
            (rc, a),
            (
                0,
                vec![Ipv4Addr::new(1, 2, 3, 4), Ipv4Addr::new(5, 6, 7, 8)]
            )
        );
        assert_eq!(
            a_records(&d, 7, "other.com").unwrap().1,
            Vec::<Ipv4Addr>::new()
        );
        // a truncated answer: as many as are whole
        assert_eq!(
            parse(&d[..d.len() - 5], 7),
            Some(Answer {
                rc: 0,
                n: 1,
                ttl: Some(60)
            })
        );
    }

    #[test]
    fn resolv_conf() {
        let s = nameservers(
            "search lan\nnameserver 127.0.0.1\nnameserver ::1\nnameserverx 1.1.1.1\nnameserver bad\n",
        );
        assert_eq!(s.len(), 2);
        assert!(s[1].is_ipv6());
    }

    proptest! {
        #[test]
        fn any_reply_never_panics(d in prop::collection::vec(any::<u8>(), 0..300), id in any::<u16>()) {
            let _ = parse(&d, id);
            let _ = a_records(&d, id, "x.com");
            let _ = skip_name(&d, 12);
        }
    }
}
