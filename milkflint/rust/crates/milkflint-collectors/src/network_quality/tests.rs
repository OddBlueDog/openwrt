//! What the probe's and the lookups' tests share: a pretend DNS server.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};

use tokio::net::UdpSocket;

/// What a pretend DNS server says to a name.
#[derive(Debug, Clone, Copy)]
pub(super) enum Says {
    /// This address.
    A(&'static str),
    /// An alias of another name, which has this address.
    Alias(&'static str, &'static str),
    /// No such name.
    NoName,
    /// It exists, without an address.
    Empty,
    /// It won't answer that.
    Refused,
    /// It couldn't find out.
    Failed,
    /// An answer to a question nobody asked.
    AnotherQuestion,
}

/// A pretend DNS server on a port of its own, and the names it was asked
/// for. A name it isn't told about gets no answer.
pub(super) async fn dns_server(
    told: &'static [(&'static str, Says)],
) -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
    let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let at = sock.local_addr().unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&asked);
    drop(tokio::spawn(async move {
        let mut buf = [0_u8; 512];
        while let Ok((n, from)) = sock.recv_from(&mut buf).await {
            let q = &buf[..n];
            let qend = 12 + q[12..].iter().position(|b| *b == 0).unwrap() + 5;
            let (name, _) = milkflint_sys::resolv::read_name(q, 12).unwrap();
            log.lock().unwrap().push(name.clone());
            let Some((_, says)) = told.iter().find(|(n, _)| *n == name) else {
                continue;
            };
            let record = |owner: &[u8], ty: u8, data: &[u8]| {
                let mut r = owner.to_vec();
                r.extend_from_slice(&[0, ty, 0, 1, 0, 0, 0, 60, 0]);
                r.push(u8::try_from(data.len()).unwrap());
                r.extend_from_slice(data);
                r
            };
            let ip = |a: &str| a.parse::<Ipv4Addr>().unwrap().octets();
            let (rcode, records) = match says {
                Says::A(a) => (0, vec![record(&[0xc0, 12], 1, &ip(a))]),
                Says::Alias(to, a) => {
                    let to = milkflint_sys::resolv::encode_name(to).unwrap();
                    (0, vec![record(&[0xc0, 12], 5, &to), record(&to, 1, &ip(a))])
                }
                Says::NoName => (3, Vec::new()),
                Says::Empty => (0, Vec::new()),
                Says::Refused => (5, Vec::new()),
                Says::Failed => (2, Vec::new()),
                Says::AnotherQuestion => (0, vec![record(&[0xc0, 12], 1, &[1, 2, 3, 4])]),
            };
            let mut r = q[..2].to_vec();
            if matches!(says, Says::AnotherQuestion) {
                r[0] = !r[0];
            }
            r.extend_from_slice(&[0x81, 0x80 | rcode, 0, 1, 0]);
            r.push(u8::try_from(records.len()).unwrap());
            r.extend_from_slice(&[0, 0, 0, 0]);
            r.extend_from_slice(&q[12..qend]);
            r.extend(records.concat());
            let _ = sock.send_to(&r, from).await;
        }
    }));
    (at, asked)
}
