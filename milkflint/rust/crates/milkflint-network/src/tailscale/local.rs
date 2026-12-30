//! Tailscale's own API: HTTP on tailscaled's socket, as its command line
//! uses it.
//!
//! For reading, a ping and a new key: the page asks every few seconds, and
//! the command line is a large program to start each time. Changes to the
//! settings go through the command line ([`super::service`]), which checks
//! them.

use std::path::PathBuf;
use std::time::Duration;

use milkflint_sys::Root;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::UnixStream;
use tokio::time::timeout;

/// tailscaled's socket.
pub const SOCKET: &str = "/var/run/tailscale/tailscaled.sock";
/// A reply bigger than this isn't read (a tailnet of thousands is a few MB).
const MAX_REPLY: u64 = 16 << 20;

/// tailscaled, at its socket.
#[derive(Debug, Clone)]
pub struct Local {
    socket: PathBuf,
}

/// The body of an HTTP reply that says it went well (200, or 204 for one
/// with nothing in it).
fn body(reply: &[u8]) -> Option<&[u8]> {
    let end = reply.windows(4).position(|w| w == b"\r\n\r\n")?;
    let (head, rest) = reply.split_at_checked(end)?;
    let status = head.split(|b| *b == b' ').nth(1)?;
    matches!(status, b"200" | b"204")
        .then(|| rest.get(4..))
        .flatten()
}

impl Local {
    /// The router's, or a test's under its own root.
    pub fn new(root: &Root) -> Self {
        Self {
            socket: root.path(SOCKET),
        }
    }

    /// `method path`'s reply; `None` when tailscaled isn't there, refuses,
    /// or hasn't answered whole within `wait`.
    ///
    /// HTTP/1.0: the reply comes unchunked and ends with the connection.
    async fn request(&self, method: &str, path: &str, wait: Duration) -> Option<Vec<u8>> {
        let exchange = async {
            let mut s = UnixStream::connect(&self.socket).await.ok()?;
            let head = format!(
                "{method} /localapi/v0/{path} HTTP/1.0\r\nHost: local-tailscaled.sock\r\nContent-Length: 0\r\n\r\n"
            );
            s.write_all(head.as_bytes()).await.ok()?;
            let mut reply = Vec::new();
            let _: usize = s.take(MAX_REPLY).read_to_end(&mut reply).await.ok()?;
            body(&reply).map(<[u8]>::to_vec)
        };
        timeout(wait, exchange).await.ok().flatten()
    }

    /// Reads `path`.
    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Option<T> {
        let reply = self.request("GET", path, Duration::from_secs(5)).await?;
        serde_json::from_slice(&reply).ok()
    }

    /// Asks for `path`, something that takes a while.
    pub async fn post<T: DeserializeOwned>(&self, path: &str, wait: Duration) -> Option<T> {
        let reply = self.request("POST", path, wait).await?;
        serde_json::from_slice(&reply).ok()
    }

    /// Has `path` done, something with nothing to say in reply; whether it
    /// was.
    pub async fn ask(&self, path: &str, wait: Duration) -> bool {
        self.request("POST", path, wait).await.is_some()
    }
}

/// A pretend tailscaled for tests: answers each request by its path.
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing, reason = "tests")]
pub(crate) mod testing {
    use std::sync::{Arc, Mutex};

    use tokio::net::UnixListener;

    use super::*;

    /// The start of a path, and what it gets, one after the other.
    type Answers = (String, Vec<String>);

    /// What it's been asked, and what it answers.
    #[derive(Debug, Clone, Default)]
    pub(crate) struct FakeTailscaled {
        answers: Arc<Mutex<Vec<Answers>>>,
        pub(crate) asked: Arc<Mutex<Vec<String>>>,
    }

    impl FakeTailscaled {
        /// Listens at `root`'s socket.
        pub(crate) fn listen(root: &Root) -> Self {
            let fake = Self::default();
            let path = root.path(SOCKET);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let listener = UnixListener::bind(path).unwrap();
            let me = fake.clone();
            drop(tokio::spawn(async move {
                loop {
                    let (mut s, _) = listener.accept().await.unwrap();
                    let mut buf = vec![0_u8; 4096];
                    let n = s.read(&mut buf).await.unwrap();
                    let text = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let line = text.lines().next().unwrap_or_default().to_owned();
                    let reply = me.reply(&line);
                    me.asked.lock().unwrap().push(line);
                    // a client that has gone away is the client's business
                    drop(s.write_all(reply.as_bytes()).await);
                }
            }));
            fake
        }

        /// From now on, a request whose path starts with `path` gets `json`.
        pub(crate) fn answer(&self, path: &str, json: &str) {
            self.answer_each(path, &[json]);
        }

        /// One of these each time, the last from then on.
        pub(crate) fn answer_each(&self, path: &str, json: &[&str]) {
            let mut a = self.answers.lock().unwrap();
            a.retain(|(p, _)| p != path);
            a.push((
                path.to_owned(),
                json.iter().map(|&j| j.to_owned()).collect(),
            ));
        }

        fn reply(&self, line: &str) -> String {
            let path = line
                .split(' ')
                .nth(1)
                .and_then(|p| p.strip_prefix("/localapi/v0/"))
                .unwrap_or_default();
            let found = self
                .answers
                .lock()
                .unwrap()
                .iter_mut()
                .find(|(p, _)| path.starts_with(p.as_str()))
                .map(|(_, each)| match each.len() {
                    1 => each[0].clone(),
                    _ => each.remove(0),
                });
            found.map_or_else(
                || "HTTP/1.0 404 Not Found\r\n\r\nno such thing".to_owned(),
                |j| format!("HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{j}"),
            )
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use serde_json::{Value, json};

    use super::testing::FakeTailscaled;
    use super::*;

    #[test]
    fn a_replys_body() {
        assert_eq!(body(b"HTTP/1.0 200 OK\r\nA: b\r\n\r\n{}"), Some(&b"{}"[..]));
        assert_eq!(body(b"HTTP/1.0 200 OK\r\n\r\n"), Some(&b""[..]));
        assert_eq!(body(b"HTTP/1.0 204 No Content\r\n\r\n"), Some(&b""[..]));
        assert_eq!(body(b"HTTP/1.0 403 Forbidden\r\n\r\n{}"), None);
        assert_eq!(body(b"HTTP/1.0 200 OK\r\nA: b"), None);
        assert_eq!(body(b""), None);
    }

    #[tokio::test]
    async fn asks_and_reads_the_answer() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let local = Local::new(&root);
        assert_eq!(local.get::<Value>("status").await, None, "nothing there");

        let fake = FakeTailscaled::listen(&root);
        fake.answer("status", "{ \"Version\": \"1\" }");
        fake.answer("broken", "{ \"Version\": ");
        assert_eq!(
            local.get::<Value>("status?peers=false").await,
            Some(json!({ "Version": "1" }))
        );
        assert_eq!(local.get::<Value>("broken").await, None);
        assert_eq!(local.get::<Value>("missing").await, None);
        assert_eq!(
            fake.asked.lock().unwrap().first().map(String::as_str),
            Some("GET /localapi/v0/status?peers=false HTTP/1.0")
        );
    }
}
