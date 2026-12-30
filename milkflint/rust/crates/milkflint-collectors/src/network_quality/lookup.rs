//! DNS lookups: the time one takes at a server, and a host name's address.
//!
//! As ucode's `resolv` module made them (one `A` question with EDNS0, asked
//! again after a second, given up after two; the time from asking to the
//! answer), natively over a UDP socket.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::net::UdpSocket;

use super::{dns, model};

/// A DNS lookup's whole time, and when it's asked again (resolv's
/// `timeout: 2000` with its two tries).
const DNS_TIMEOUT: Duration = Duration::from_millis(2000);
const DNS_TRIES: u32 = 2;

/// A random question id.
pub(super) fn question_id() -> u16 {
    let mut b = [0_u8; 2];
    getrandom::fill(&mut b).unwrap_or(());
    u16::from_be_bytes(b)
}

/// A socket on `any` for the servers of `family`, if there are any.
async fn socket(
    servers: &[SocketAddr],
    family: fn(&SocketAddr) -> bool,
    any: &str,
) -> Option<UdpSocket> {
    if !servers.iter().any(family) {
        return None;
    }
    UdpSocket::bind(any).await.ok()
}

async fn readable(sock: Option<&UdpSocket>) -> std::io::Result<()> {
    match sock {
        Some(s) => s.readable().await,
        None => std::future::pending().await,
    }
}

async fn recv_any(
    v4: Option<&UdpSocket>,
    v6: Option<&UdpSocket>,
    buf: &mut [u8],
) -> std::io::Result<(usize, SocketAddr)> {
    loop {
        for sock in [v4, v6].into_iter().flatten() {
            match sock.try_recv_from(buf) {
                Ok(pair) => return Ok(pair),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
        }
        tokio::select! {
            r = readable(v4) => { r?; }
            r = readable(v6) => { r?; }
        }
    }
}

/// Asks `servers` for `name`'s `A` records as resolv does (all at once,
/// again after `timeout / tries`, again at once after a server failure;
/// an answer of another kind, such as a refusal, waited past) and gives
/// the first answer or "no such name" that's `wanted`, with the time it
/// took; nothing once every server has given one that isn't.
async fn ask(
    servers: &[SocketAddr],
    name: &str,
    wanted: fn(&dns::Reply) -> bool,
) -> Option<(dns::Reply, Duration)> {
    let t0 = Instant::now();
    let id = question_id();
    let q = dns::query(id, name)?;
    let v4 = socket(servers, SocketAddr::is_ipv4, "0.0.0.0:0").await;
    let v6 = socket(servers, SocketAddr::is_ipv6, "[::]:0").await;
    let send = async |to: &SocketAddr| {
        let sock = if to.is_ipv4() {
            v4.as_ref()
        } else {
            v6.as_ref()
        };
        if let Some(s) = sock {
            // an unreachable network: asked again later
            drop(s.send_to(&q, *to).await);
        }
    };
    let retry = DNS_TIMEOUT.checked_div(DNS_TRIES).unwrap_or(DNS_TIMEOUT);
    let deadline = t0.checked_add(DNS_TIMEOUT)?;
    let mut servfail_retries = servers.len().saturating_mul(2);
    let mut unwanted = HashSet::new();
    let mut next_send = t0;
    let mut buf = [0_u8; 4096];
    loop {
        let now = Instant::now();
        if now >= deadline {
            return None;
        }
        if now >= next_send {
            for to in servers {
                send(to).await;
            }
            next_send = next_send.checked_add(retry)?;
        }
        let until = next_send.min(deadline);
        let got =
            tokio::time::timeout_at(until.into(), recv_any(v4.as_ref(), v6.as_ref(), &mut buf))
                .await;
        let (parsed, from) = match got {
            Ok(Ok((n, from))) => (buf.get(..n).and_then(dns::parse), from),
            Ok(Err(_)) => {
                // a socket's error may come again at once
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
            Err(_) => continue,
        };
        let Some(reply) = parsed.filter(|r| r.id == id && servers.contains(&from)) else {
            continue;
        };
        match reply.rcode {
            0 | 3 if wanted(&reply) => return Some((reply, t0.elapsed())),
            0 | 3 => {
                let _: bool = unwanted.insert(from);
                if servers.iter().all(|s| unwanted.contains(s)) {
                    return None;
                }
            }
            2 if servfail_retries > 0 => {
                servfail_retries = servfail_retries.saturating_sub(1);
                send(&from).await;
            }
            _ => {}
        }
    }
}

/// Time to resolve `domain` at `server` (`addr` or `addr#port`), in ms;
/// `null` on failure or for a name it may not ask.
pub(super) async fn dns_lookup(domain: &str, server: &str) -> Value {
    if !model::domain_ok(domain) {
        return Value::Null;
    }
    let Some(addr) = dns::server(server) else {
        return Value::Null;
    };
    match ask(&[addr], domain, |_| true).await {
        Some((reply, took)) if reply.addresses(domain).next().is_some() => {
            serde_json::Number::from_f64(took.as_secs_f64() * 1000.0)
                .map_or(Value::Null, Value::Number)
        }
        _ => Value::Null,
    }
}

/// A host name's IPv4 address, from the first of `through` to know it (each
/// a list of servers asked at once).
pub(super) async fn resolve(through: &[Vec<SocketAddr>], host: &str) -> Option<String> {
    if !host.is_empty() && host.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return Some(host.to_owned());
    }
    if !model::domain_ok(host) {
        return None;
    }
    for servers in through.iter().filter(|s| !s.is_empty()) {
        // of several, one that filters may say "no such name" first
        let known = ask(servers, host, |r| r.host().is_some()).await;
        if let Some(a) = known.and_then(|(reply, _)| reply.host()) {
            return Some(a.to_string());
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
    reason = "tests"
)]
mod tests {
    use super::super::tests::{Says, dns_server};
    use super::*;

    #[tokio::test]
    async fn a_dns_server_that_answers() {
        // a pretend DNS server on a port of its own
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let at = server.local_addr().unwrap();
        let answering = tokio::spawn(async move {
            let mut buf = [0_u8; 512];
            for _ in 0..2 {
                let (n, from) = server.recv_from(&mut buf).await.unwrap();
                let q = &buf[..n];
                let mut a = q[..2].to_vec();
                a.extend_from_slice(&[0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0]);
                // the question back (without the OPT record), and an A
                let qend = 12 + q[12..].iter().position(|b| *b == 0).unwrap() + 5;
                a.extend_from_slice(&q[12..qend]);
                a.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 1, 2, 3, 4]);
                let _ = server.send_to(&a, from).await.unwrap();
            }
        });
        let v = dns_lookup("openwrt.org", &format!("127.0.0.1#{}", at.port())).await;
        assert!(
            v.as_f64().is_some_and(|ms| (0.0..2000.0).contains(&ms)),
            "{v}"
        );
        // the answer is for the name as asked, in its case
        let other = dns_lookup("OpenWrt.org", &format!("127.0.0.1#{}", at.port())).await;
        assert!(other.is_number());
        answering.await.unwrap();
        assert_eq!(dns_lookup("bad name", "127.0.0.1").await, Value::Null);
        assert_eq!(
            dns_lookup("openwrt.org", "not-an-address").await,
            Value::Null
        );
    }

    #[tokio::test]
    async fn nothing_answering_takes_the_whole_timeout() {
        let silent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let at = silent.local_addr().unwrap();
        let t0 = Instant::now();
        let v = dns_lookup("openwrt.org", &format!("127.0.0.1#{}", at.port())).await;
        assert_eq!(v, Value::Null);
        let took = t0.elapsed();
        assert!(took >= Duration::from_millis(1900) && took < Duration::from_millis(3000));
        // and it asked twice, a second apart
        let silent = silent.into_std().unwrap();
        silent.set_nonblocking(true).unwrap();
        let mut buf = [0_u8; 512];
        let mut n = 0;
        while silent.recv_from(&mut buf).is_ok() {
            n += 1;
        }
        assert_eq!(n, 2);
    }

    #[tokio::test]
    async fn names_that_need_no_server_or_have_none() {
        assert_eq!(
            resolve(&[], "192.0.2.5").await.as_deref(),
            Some("192.0.2.5")
        );
        assert_eq!(resolve(&[], "bad name").await, None);
        assert_eq!(resolve(&[Vec::new()], "dns.example").await, None);
    }

    /// A server that failed is asked again at once, twice; an answer to
    /// another question isn't one. Each costs its time, no more.
    #[tokio::test]
    async fn servers_that_fail_or_answer_something_else() {
        let (own, asked) = dns_server(&[
            ("failed.example", Says::Failed),
            ("other.example", Says::AnotherQuestion),
        ])
        .await;
        let at = format!("127.0.0.1#{}", own.port());
        let t0 = Instant::now();
        let (failed, other) = tokio::join!(
            dns_lookup("failed.example", &at),
            dns_lookup("other.example", &at)
        );
        assert_eq!((failed, other), (Value::Null, Value::Null));
        assert!(t0.elapsed() < Duration::from_secs(4));
        let asked = asked.lock().unwrap();
        let times = |name: &str| asked.iter().filter(|n| *n == name).count();
        // as asked twice in the two seconds, and again after two failures
        assert_eq!(times("failed.example"), 4);
        assert_eq!(times("other.example"), 2);
    }

    /// The first to answer, of servers of both families.
    #[tokio::test]
    async fn servers_of_both_families() {
        let (own, _) = dns_server(&[("dns.example", Says::A("192.0.2.1"))]).await;
        let silent = "[::1]:9".parse().unwrap();
        let found = resolve(&[vec![silent, own]], "dns.example").await;
        assert_eq!(found.as_deref(), Some("192.0.2.1"));
    }
}
