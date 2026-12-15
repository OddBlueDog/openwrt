//! Talking to AdGuard Home itself.
//!
//! One HTTP/1.0 request to its web interface, and its DNS health check,
//! each bounded in time as the ucode
//! bounded them (a hung AdGuard Home still gets its connections: the kernel
//! answers them).

use std::net::SocketAddr;
use std::time::Duration;

use milkflint_core::ucjson;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::time::{Instant, timeout, timeout_at};

use super::model::{self, Reply};

/// A reply bigger than this is read as it is.
const MAX_REPLY: usize = 4 << 20;
/// Reads at most.
const MAX_READS: usize = 4096;

/// `method path` on its web interface at `address` (`host:port`, as
/// `web_address()`), with a JSON body and a cookie: the whole reply, or
/// `None` if it hasn't all come within `secs`.
pub async fn http(
    address: &str,
    method: &str,
    path: &str,
    body: Option<&Value>,
    cookie: Option<&str>,
    secs: u64,
) -> Option<Reply> {
    let secs = Duration::from_secs(secs);
    let until = Instant::now().checked_add(secs)?;
    let (raw_host, port_text) = address.rsplit_once(':')?;
    let host = raw_host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(raw_host);
    let port: u16 = port_text.parse().ok()?;
    let connect = timeout(
        secs.min(Duration::from_secs(3)),
        TcpStream::connect((host, port)),
    );
    let mut s = connect.await.ok()?.ok()?;
    let data = body.map_or_else(String::new, ucjson::to_string);
    let mut req =
        format!("{method} {path} HTTP/1.0\r\nHost: {address}\r\nAccept: application/json\r\n");
    if let Some(c) = cookie.filter(|c| !c.is_empty()) {
        req.push_str("Cookie: ");
        req.push_str(c);
        req.push_str("\r\n");
    }
    if body.is_some() {
        req.push_str("Content-Type: application/json\r\nContent-Length: ");
        req.push_str(&data.len().to_string());
        req.push_str("\r\n");
    } else if matches!(method, "POST" | "PUT" | "PATCH") {
        // AdGuard Home's CSRF middleware requires Content-Length: 0 with no
        // Content-Type header for body-less data-modifying requests.
        req.push_str("Content-Length: 0\r\n");
    }
    req.push_str("\r\n");
    req.push_str(&data);
    // SO_SNDTIMEO: a send that can't go within `secs` is given up (its
    // failure isn't looked at: the reply decides)
    drop(timeout(secs, s.write_all(req.as_bytes())).await);
    let mut resp: Vec<u8> = Vec::new();
    let mut buf = vec![0_u8; 65536];
    let mut whole = false;
    for _ in 0..MAX_READS {
        let Ok(read) = timeout_at(until, s.read(&mut buf)).await else {
            break;
        };
        match read {
            Ok(0) => {
                whole = true;
                break;
            }
            Ok(n) => {
                resp.extend_from_slice(buf.get(..n).unwrap_or_default());
                if resp.len() > MAX_REPLY {
                    whole = true;
                    break;
                }
            }
            Err(_) => break,
        }
    }
    if !whole {
        return None;
    }
    model::parse_reply(&resp)
}

/// What the health check found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alive {
    /// It answered.
    Yes,
    /// Nothing listens on its port (the kernel says so at once).
    Refused,
    /// No answer in time.
    No,
}

/// Asks `healthcheck.adguardhome.test.` (it answers that itself, asking
/// nothing upstream) at `addr`, with `id`, waiting up to `ms`.
pub async fn dns_alive(addr: SocketAddr, id: u16, ms: u64) -> Alive {
    let local: SocketAddr = if addr.is_ipv4() {
        SocketAddr::from(([0, 0, 0, 0], 0))
    } else {
        SocketAddr::from(([0_u16; 8], 0))
    };
    let Ok(s) = UdpSocket::bind(local).await else {
        return Alive::No;
    };
    if s.connect(addr).await.is_err() {
        return Alive::No;
    }
    if s.send(&model::healthcheck_query(id)).await.is_err() {
        return Alive::Refused;
    }
    let Some(until) = Instant::now().checked_add(Duration::from_millis(ms)) else {
        return Alive::No;
    };
    let mut buf = vec![0_u8; 1500];
    loop {
        match timeout_at(until, s.recv(&mut buf)).await {
            Err(_) => return Alive::No,
            // the port-unreachable reply to the query
            Ok(Err(_)) => return Alive::Refused,
            Ok(Ok(n)) => {
                if model::is_healthcheck_reply(buf.get(..n).unwrap_or_default(), id) {
                    return Alive::Yes;
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "tests"
)]
mod tests {
    use tokio::net::TcpListener;

    use super::*;

    #[tokio::test]
    async fn one_request_and_its_whole_reply() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut c, _) = l.accept().await.unwrap();
            let mut got = vec![0_u8; 4096];
            let n = c.read(&mut got).await.unwrap();
            c.write_all(b"HTTP/1.0 200 OK\r\nSet-Cookie: agh_session=ab; Path=/\r\n\r\n{\"a\":1}")
                .await
                .unwrap();
            String::from_utf8_lossy(&got[..n]).into_owned()
        });
        let addr = format!("127.0.0.1:{port}");
        let r = http(
            &addr,
            "POST",
            "/control/login",
            Some(&serde_json::json!({ "name": "m" })),
            Some("c=1"),
            5,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.body, "{\"a\":1}");
        let sent = server.await.unwrap();
        assert_eq!(
            sent,
            format!(
                "POST /control/login HTTP/1.0\r\nHost: {addr}\r\nAccept: application/json\r\nCookie: c=1\r\nContent-Type: application/json\r\nContent-Length: 15\r\n\r\n{{ \"name\": \"m\" }}"
            )
        );
    }

    #[tokio::test]
    async fn empty_post_sends_zero_length_without_content_type() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut c, _) = l.accept().await.unwrap();
            let mut got = vec![0_u8; 4096];
            let n = c.read(&mut got).await.unwrap();
            c.write_all(b"HTTP/1.0 200 OK\r\n\r\n").await.unwrap();
            String::from_utf8_lossy(&got[..n]).into_owned()
        });
        let addr = format!("127.0.0.1:{port}");
        let r = http(
            &addr,
            "POST",
            "/control/querylog_clear",
            None,
            Some("agh_session=ab"),
            5,
        )
        .await
        .unwrap();
        assert_eq!(r.status, 200);
        let sent = server.await.unwrap();
        assert_eq!(
            sent,
            format!(
                "POST /control/querylog_clear HTTP/1.0\r\nHost: {addr}\r\nAccept: application/json\r\nCookie: agh_session=ab\r\nContent-Length: 0\r\n\r\n"
            )
        );
    }

    #[tokio::test]
    async fn a_hung_server_is_given_up() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let _server = tokio::spawn(async move {
            let (_c, _) = l.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        let r = http(&format!("127.0.0.1:{port}"), "GET", "/x", None, None, 1).await;
        assert_eq!(r, None);
    }

    #[tokio::test]
    async fn health_check_answers_and_refusals() {
        let srv = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = srv.local_addr().unwrap();
        let echo = tokio::spawn(async move {
            let mut b = vec![0_u8; 512];
            let (n, from) = srv.recv_from(&mut b).await.unwrap();
            b[2] |= 0x80;
            let _ = srv.send_to(&b[..n], from).await.unwrap();
        });
        assert_eq!(dns_alive(addr, 0x4107, 1000).await, Alive::Yes);
        echo.await.unwrap();
        // nothing listens there now
        let gone = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let gone_addr = gone.local_addr().unwrap();
        drop(gone);
        assert_ne!(dns_alive(gone_addr, 7, 300).await, Alive::Yes);
    }
}
