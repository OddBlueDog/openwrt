//! `/cgi-bin/milkflint-adguardhome`: signing in to its web interface.
//!
//! Trades a one-time, 30-second token from `milkflint.adguardhome open`
//! (an admin session, router login on) for AdGuard Home's `HttpOnly`
//! session cookie, so opening it from
//! MilkFlint signs straight in without its cookie reaching JavaScript; and
//! ends that session on MilkFlint's sign-out (`{"logout":true}`).
//!
//! ```text
//! POST, Content-Type: application/json
//! {"token":"<32 chars>"}  -> Set-Cookie: agh_session=...; Path=/; HttpOnly; SameSite=Lax
//! {"logout":true}         -> its session ended, the cookie cleared
//! ```

use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt as _;

use milkflint_core::{cgi, uc};
use milkflint_sys::{Runner, block_on};
use serde_json::{Value, json};

use super::model::{self, OPEN_DIR, OPEN_TTL_S};
use super::service::Env;

/// The most a request's body may be.
const MAX_BODY: usize = 256;

/// What refuses a request, or `ok`, and the cookie that comes with it.
type Reply = (&'static str, Value, Option<String>);

fn refused(status: &'static str, why: &str) -> Reply {
    (status, json!({ "error": why }), None)
}

/// The answer to `req`, its body on `input`.
async fn answer<R: Runner>(env: &Env<R>, req: &cgi::Request, input: &mut impl Read) -> Reply {
    // another site's page can't send application/json here without a CORS
    // preflight, which this never answers
    if let Err((status, body)) =
        cgi::check_post_json(req.method.as_deref(), req.content_type.as_deref())
    {
        return (status, body, None);
    }
    let Some(size) = cgi::body_size(req.content_length.as_deref(), MAX_BODY) else {
        return refused("413 Payload Too Large", "invalid length");
    };
    let Ok(Value::Object(body)) = serde_json::from_slice(&cgi::read_body(input, size)) else {
        return refused("400 Bad Request", "invalid body");
    };
    if body
        .get("logout")
        .is_some_and(|v| model::loose_eq(v, &Value::Bool(true)))
    {
        if let Some(c) = model::cookie_session(req.cookie.as_deref().unwrap_or_default()) {
            let _ = env.logout_session(&c, 2).await;
        }
        let cleared = "agh_session=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax";
        return ("200 OK", json!({ "ok": true }), Some(cleared.to_owned()));
    }
    let token = body
        .get("token")
        .and_then(Value::as_str)
        .filter(|t| model::is_token(t));
    match token.map_or(Err("invalid token"), |t| redeemed(env, t)) {
        Ok(session) => (
            "200 OK",
            json!({ "ok": true }),
            Some(format!("{session}; Path=/; HttpOnly; SameSite=Lax")),
        ),
        Err(why) => refused("403 Forbidden", why),
    }
}

/// The session `token` stands for, once; or why there is none.
fn redeemed<R: Runner>(env: &Env<R>, token: &str) -> Result<String, &'static str> {
    let path = env.root.path(format!("{OPEN_DIR}/{token}"));
    // Atomically claim the one-time token before reading so concurrent POSTs
    // cannot redeem the same token twice.
    let claimed = format!("{OPEN_DIR}/.{token}.{}", std::process::id());
    let mtime = std::fs::symlink_metadata(&path)
        .ok()
        .filter(std::fs::Metadata::is_file)
        .map(|m| m.mtime());
    let Some(mtime) = mtime.filter(|_| std::fs::rename(&path, env.root.path(&claimed)).is_ok())
    else {
        return Err("invalid token");
    };
    let session = uc::trim(&env.root.read_lossy(&claimed).unwrap_or_default()).to_owned();
    env.root.remove(&claimed);
    let now = env.now();
    if now.saturating_sub(mtime) > OPEN_TTL_S
        || mtime > now.saturating_add(60)
        || !env.uses_router_login()
    {
        return Err("expired");
    }
    if !model::is_session(&session) {
        return Err("invalid session");
    }
    Ok(session)
}

/// The CGI as uhttpd runs it.
pub fn main(out: &mut impl Write) -> u8 {
    let req = cgi::Request::from_env();
    let mut stdin = std::io::stdin().lock();
    block_on(answer(&Env::system(), &req, &mut stdin)).map_or(1, |(status, body, cookie)| {
        cgi::write_reply(out, status, &body, cookie.as_deref());
        0
    })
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
    use std::net::SocketAddr;

    use milkflint_sys::{FakeClock, FakeRunner, Host, Root};

    use super::*;

    fn env(dir: &std::path::Path, now: u64) -> Env<FakeRunner> {
        Env {
            host: Host::new(Root::at(dir), FakeRunner::new(), FakeClock::new(now)),
            web: Some("127.0.0.1:1".to_owned()),
            dns: SocketAddr::from(([127, 0, 0, 1], 1)),
        }
    }

    async fn run(env: &Env<FakeRunner>, req: &cgi::Request, body: &str) -> String {
        let mut out = Vec::new();
        let (status, body, cookie) = answer(env, req, &mut body.as_bytes()).await;
        cgi::write_reply(&mut out, status, &body, cookie.as_deref());
        String::from_utf8(out).unwrap()
    }

    fn post(len: &str) -> cgi::Request {
        cgi::Request {
            method: Some("POST".into()),
            content_type: Some("application/json".into()),
            content_length: Some(len.into()),
            ..cgi::Request::default()
        }
    }

    #[tokio::test]
    async fn refusals() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path(), 1_700_000_000);
        let get = cgi::Request {
            method: Some("GET".into()),
            ..post("2")
        };
        assert!(
            run(&e, &get, "{}")
                .await
                .starts_with("Status: 405 Method Not Allowed\r\n")
        );
        let text = cgi::Request {
            content_type: Some("text/plain".into()),
            ..post("2")
        };
        assert!(run(&e, &text, "{}").await.starts_with("Status: 415"));
        assert!(run(&e, &post("0"), "{}").await.starts_with("Status: 413"));
        assert!(run(&e, &post("257"), "{}").await.starts_with("Status: 413"));
        assert!(run(&e, &post("abc"), "{}").await.starts_with("Status: 413"));
        assert!(run(&e, &post("2"), "[]").await.starts_with("Status: 400"));
        assert!(run(&e, &post("5"), "{} x").await.starts_with("Status: 400"));
        let bad = r#"{"token":"../../etc/shadow"}"#;
        assert_eq!(
            run(&e, &post(&bad.len().to_string()), bad).await,
            "Status: 403 Forbidden\r\nContent-Type: application/json\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\r\n{ \"error\": \"invalid token\" }\n"
        );
    }

    #[tokio::test]
    async fn a_token_once() {
        let dir = tempfile::tempdir().unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let e = env(dir.path(), now);
        let tok = "A".repeat(32);
        std::fs::create_dir_all(dir.path().join("var/run/milkflint/agh-open")).unwrap();
        let session = format!("agh_session={}", "ab".repeat(16));
        std::fs::write(
            dir.path().join(format!("var/run/milkflint/agh-open/{tok}")),
            format!("{session}\n"),
        )
        .unwrap();
        let body = format!("{{\"token\":\"{tok}\"}}");
        let got = run(&e, &post(&body.len().to_string()), &body).await;
        assert!(
            got.contains(&format!(
                "Set-Cookie: {session}; Path=/; HttpOnly; SameSite=Lax\r\n"
            )),
            "{got}"
        );
        let again = run(&e, &post(&body.len().to_string()), &body).await;
        assert!(again.contains("invalid token"));
        let out = run(&e, &post("15"), "{\"logout\":true}").await;
        assert!(
            out.contains("Set-Cookie: agh_session=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax\r\n")
        );
    }

    /// A token's file, written now; `off` is how far the clock is from that.
    async fn redeems(session: &str, off: i64) -> String {
        let dir = tempfile::tempdir().unwrap();
        let token = "B".repeat(32);
        let folder = dir.path().join("var/run/milkflint/agh-open");
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join(&token);
        std::fs::write(&file, session).unwrap();
        let written = std::fs::metadata(&file).unwrap().mtime();
        let e = env(dir.path(), u64::try_from(written + off).unwrap());
        let body = format!("{{\"token\":\"{token}\"}}");
        let got = run(&e, &post(&body.len().to_string()), &body).await;
        let left: Vec<_> = std::fs::read_dir(&folder).unwrap().collect();
        assert_eq!(left.len(), 0, "it is used up whatever came of it");
        got
    }

    #[tokio::test]
    async fn a_token_signs_in_for_half_a_minute_with_a_session_in_it() {
        let session = format!("agh_session={}", "ab".repeat(16));
        assert!(redeems(&session, 30).await.starts_with("Status: 200 OK"));
        for (inside, off, why) in [
            (session.as_str(), 31, "expired"),
            // the clock was set back since
            (&session, -61, "expired"),
            ("agh_session=x; Domain=evil", 0, "invalid session"),
            ("", 0, "invalid session"),
        ] {
            let got = redeems(inside, off).await;
            assert!(got.starts_with("Status: 403 Forbidden\r\n"), "{got}");
            assert!(
                got.contains(&format!("{{ \"error\": \"{why}\" }}")),
                "{got}"
            );
            assert!(!got.contains("Set-Cookie"), "{got}");
        }
    }

    /// Signing out ends the session in AdGuard Home too.
    #[tokio::test]
    async fn a_sign_out_ends_the_session_it_has() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = env(dir.path(), 1_700_000_000);
        let web = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        e.web = Some(web.local_addr().unwrap().to_string());
        let asked = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
            let (mut stream, _) = web.accept().await.unwrap();
            let mut request = vec![0; 1024];
            let n = stream.read(&mut request).await.unwrap();
            let answer = b"HTTP/1.1 302 Found\r\nContent-Length: 0\r\n\r\n";
            stream.write_all(answer).await.unwrap();
            String::from_utf8_lossy(&request[..n]).into_owned()
        });
        let session = format!("agh_session={}", "ab".repeat(16));
        let req = cgi::Request {
            cookie: Some(format!("a=b; {session}")),
            ..post("15")
        };
        let out = run(&e, &req, "{\"logout\":true}").await;
        assert!(out.contains("Set-Cookie: agh_session=; Path=/; Max-Age=0"));
        let asked = asked.await.unwrap();
        assert!(asked.starts_with("GET /control/logout "), "{asked}");
        assert!(asked.contains(&session), "{asked}");
    }
}
