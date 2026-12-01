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
use milkflint_sys::Runner;
use serde_json::{Value, json};

use super::model::{self, OPEN_DIR, OPEN_TTL_S};
use super::service::Env;

/// The most a request's body may be.
const MAX_BODY: usize = 256;

/// A request as uhttpd hands it over.
#[derive(Debug, Default, Clone)]
pub struct Request {
    /// `REQUEST_METHOD`.
    pub method: Option<String>,
    /// `CONTENT_TYPE`.
    pub content_type: Option<String>,
    /// `CONTENT_LENGTH`.
    pub content_length: Option<String>,
    /// `HTTP_COOKIE`.
    pub cookie: Option<String>,
}

fn reply(out: &mut impl Write, status: &str, body: &Value, cookie: Option<&str>) {
    cgi::write_reply(out, status, body, cookie);
}

/// Answers `req` (its body on `input`) on `out`.
pub async fn handle<R: Runner>(
    env: &Env<R>,
    req: &Request,
    input: &mut impl Read,
    out: &mut impl Write,
) {
    if req.method.as_deref() != Some("POST") {
        return reply(
            out,
            "405 Method Not Allowed",
            &json!({ "error": "POST only" }),
            None,
        );
    }
    // another site's page can't send application/json here without a CORS
    // preflight, which this never answers
    if !cgi::is_json_type(req.content_type.as_deref().unwrap_or_default()) {
        return reply(
            out,
            "415 Unsupported Media Type",
            &json!({ "error": "application/json only" }),
            None,
        );
    }
    let Some(size) = cgi::body_size(req.content_length.as_deref(), MAX_BODY) else {
        return reply(
            out,
            "413 Payload Too Large",
            &json!({ "error": "invalid length" }),
            None,
        );
    };
    let raw = cgi::read_body(input, size);
    let body: Option<Value> = serde_json::from_slice(&raw).ok();
    let Some(Value::Object(body)) = body else {
        return reply(
            out,
            "400 Bad Request",
            &json!({ "error": "invalid body" }),
            None,
        );
    };
    if body
        .get("logout")
        .is_some_and(|v| model::loose_eq(v, &Value::Bool(true)))
    {
        if let Some(c) = model::cookie_session(req.cookie.as_deref().unwrap_or_default()) {
            let _ = env.logout_session(&c, 2).await;
        }
        return reply(
            out,
            "200 OK",
            &json!({ "ok": true }),
            Some("agh_session=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax"),
        );
    }
    let Some(token) = body
        .get("token")
        .and_then(Value::as_str)
        .filter(|t| model::is_token(t))
    else {
        return reply(
            out,
            "403 Forbidden",
            &json!({ "error": "invalid token" }),
            None,
        );
    };
    redeem_token(env, token, out);
}

fn redeem_token<R: Runner>(env: &Env<R>, token: &str, out: &mut impl Write) {
    let path = format!("{OPEN_DIR}/{token}");
    // Atomically claim the one-time token before reading so concurrent POSTs
    // cannot redeem the same token twice.
    let claimed = format!("{OPEN_DIR}/.{token}.{}", std::process::id());
    if std::fs::symlink_metadata(env.root.path(&path))
        .ok()
        .is_none_or(|m| !m.is_file())
        || std::fs::rename(env.root.path(&path), env.root.path(&claimed)).is_err()
    {
        return reply(
            out,
            "403 Forbidden",
            &json!({ "error": "invalid token" }),
            None,
        );
    }
    let mtime = std::fs::metadata(env.root.path(&claimed))
        .ok()
        .map(|m| m.mtime());
    let session = uc::trim(&env.read(&claimed).unwrap_or_default()).to_owned();
    env.unlink(&claimed);
    let Some(mtime) = mtime else {
        return reply(
            out,
            "403 Forbidden",
            &json!({ "error": "invalid token" }),
            None,
        );
    };
    let now = env.now();
    if now.saturating_sub(mtime) > OPEN_TTL_S
        || mtime > now.saturating_add(60)
        || !env.uses_router_login()
    {
        return reply(out, "403 Forbidden", &json!({ "error": "expired" }), None);
    }
    if !model::is_session(&session) {
        return reply(
            out,
            "403 Forbidden",
            &json!({ "error": "invalid session" }),
            None,
        );
    }
    reply(
        out,
        "200 OK",
        &json!({ "ok": true }),
        Some(&format!("{session}; Path=/; HttpOnly; SameSite=Lax")),
    );
}

fn var(name: &str) -> Option<String> {
    std::env::var_os(name).map(|v| v.to_string_lossy().into_owned())
}

/// The CGI as uhttpd runs it.
pub fn main(out: &mut impl Write) -> u8 {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 1;
    };
    let req = Request {
        method: var("REQUEST_METHOD"),
        content_type: var("CONTENT_TYPE"),
        content_length: var("CONTENT_LENGTH"),
        cookie: var("HTTP_COOKIE"),
    };
    let env = Env::system();
    let mut stdin = std::io::stdin().lock();
    rt.block_on(handle(&env, &req, &mut stdin, out));
    0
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
    use std::sync::Arc;

    use milkflint_sys::{FakeClock, FakeRunner, Root};

    use super::*;

    fn env(dir: &std::path::Path, now: u64) -> Env<FakeRunner> {
        Env {
            root: Root::at(dir),
            runner: Arc::new(FakeRunner::new()),
            clock: Arc::new(FakeClock::new(now)),
            web: Some("127.0.0.1:1".to_owned()),
            dns: SocketAddr::from(([127, 0, 0, 1], 1)),
        }
    }

    async fn run(env: &Env<FakeRunner>, req: &Request, body: &str) -> String {
        let mut out = Vec::new();
        handle(env, req, &mut body.as_bytes(), &mut out).await;
        String::from_utf8(out).unwrap()
    }

    fn post(len: &str) -> Request {
        Request {
            method: Some("POST".into()),
            content_type: Some("application/json".into()),
            content_length: Some(len.into()),
            cookie: None,
        }
    }

    #[tokio::test]
    async fn refusals() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path(), 1_700_000_000);
        let get = Request {
            method: Some("GET".into()),
            ..post("2")
        };
        assert!(
            run(&e, &get, "{}")
                .await
                .starts_with("Status: 405 Method Not Allowed\r\n")
        );
        let text = Request {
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
}
