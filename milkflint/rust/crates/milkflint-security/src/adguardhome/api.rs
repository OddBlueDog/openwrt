//! Talking to AdGuard Home itself.
//!
//! One HTTP/1.0 request to its web interface, and its DNS health check,
//! each bounded in time as the ucode
//! bounded them (a hung AdGuard Home still gets its connections: the kernel
//! answers them).

use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use milkflint_core::ucjson;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::time::{Instant, timeout, timeout_at};

use super::model::{self, Reply};

/// A reply bigger than this is read as it is.
const MAX_REPLY: u64 = 4 << 20;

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
    let connect = timeout(
        secs.min(Duration::from_secs(3)),
        TcpStream::connect(address),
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
    let mut resp = Vec::new();
    let read = timeout_at(until, s.take(MAX_REPLY).read_to_end(&mut resp)).await;
    let _: usize = read.ok()?.ok()?;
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
/// nothing upstream) at `addr`, with `id`, and waits for the answer.
async fn asked(addr: SocketAddr, id: u16) -> io::Result<()> {
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    s.connect(addr).await?;
    let _: usize = s.send(&model::healthcheck_query(id)).await?;
    let mut buf = vec![0_u8; 1500];
    loop {
        let n = s.recv(&mut buf).await?;
        if model::is_healthcheck_reply(buf.get(..n).unwrap_or_default(), id) {
            return Ok(());
        }
    }
}

/// Whether its DNS answers its health check, waiting up to `ms`.
pub async fn dns_alive(addr: SocketAddr, id: u16, ms: u64) -> Alive {
    match timeout(Duration::from_millis(ms), asked(addr, id)).await {
        Ok(Ok(())) => Alive::Yes,
        // the port-unreachable reply to the query
        Ok(Err(e)) if e.kind() == io::ErrorKind::ConnectionRefused => Alive::Refused,
        _ => Alive::No,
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

    /// More than it keeps is read as far as that: a hung or endless reply
    /// neither fills the memory nor is waited for.
    #[tokio::test]
    async fn an_endless_reply_is_cut() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let server = tokio::spawn(async move {
            let (mut c, _) = l.accept().await.unwrap();
            let mut sent = c.write_all(b"HTTP/1.0 200 OK\r\n\r\n").await;
            while sent.is_ok() {
                sent = c.write_all(&[b'x'; 4096]).await;
            }
        });
        let r = http(&addr, "GET", "/", None, None, 30).await.unwrap();
        assert_eq!(r.status, 200);
        assert!(r.body.len() < 4 << 20 && r.body.len() > (4 << 20) - 64);
        server.await.unwrap();
        // no such address
        assert_eq!(http("nowhere", "GET", "/", None, None, 1).await, None);
    }

    /// Another program's packet isn't the answer; none at all is no answer.
    #[tokio::test]
    async fn only_its_own_answer_counts() {
        let srv = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = srv.local_addr().unwrap();
        assert_eq!(dns_alive(addr, 7, 50).await, Alive::No);
        let answers = tokio::spawn(async move {
            let mut b = vec![0_u8; 512];
            // the one above is still there
            let _ = srv.recv_from(&mut b).await.unwrap();
            let (n, from) = srv.recv_from(&mut b).await.unwrap();
            let _ = srv.send_to(b"other", from).await.unwrap();
            b[2] |= 0x80;
            let _ = srv.send_to(&b[..n], from).await.unwrap();
        });
        assert_eq!(dns_alive(addr, 8, 5000).await, Alive::Yes);
        answers.await.unwrap();
    }
}
