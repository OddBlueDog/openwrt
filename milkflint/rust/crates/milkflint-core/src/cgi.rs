//! Shared HTTP/CGI framing for MilkFlint's JSON CGI endpoints under
//! `/www/cgi-bin/milkflint-*`.
//!
//! Enforces `POST`, `Content-Type: application/json`, bounded bodies,
//! `::ffff:` remote address normalization, and standard no-cache JSON replies.

use std::io::{Read, Write};

use serde_json::{Value, json};

use crate::{uc, ucjson};

/// A CGI request as uhttpd hands it over in the environment.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Request {
    /// `REQUEST_METHOD`.
    pub method: Option<String>,
    /// `CONTENT_TYPE`.
    pub content_type: Option<String>,
    /// `CONTENT_LENGTH`.
    pub content_length: Option<String>,
    /// `REMOTE_ADDR`.
    pub remote_addr: Option<String>,
    /// `HTTP_USER_AGENT`.
    pub user_agent: Option<String>,
    /// `HTTP_COOKIE`.
    pub cookie: Option<String>,
}

impl Request {
    /// Reads CGI variables from the process environment.
    pub fn from_env() -> Self {
        let var = |k: &str| std::env::var_os(k).map(|v| v.to_string_lossy().into_owned());
        Self {
            method: var("REQUEST_METHOD"),
            content_type: var("CONTENT_TYPE"),
            content_length: var("CONTENT_LENGTH"),
            remote_addr: var("REMOTE_ADDR"),
            user_agent: var("HTTP_USER_AGENT"),
            cookie: var("HTTP_COOKIE"),
        }
    }
}

/// Checks `/^application\/json[ \t]*(;|$)/` (another site's page cannot send
/// `application/json` without a CORS preflight, which these CGIs never answer).
pub fn is_json_type(content_type: &str) -> bool {
    content_type
        .strip_prefix("application/json")
        .is_some_and(|rest| {
            matches!(
                rest.trim_start_matches([' ', '\t']).bytes().next(),
                None | Some(b';')
            )
        })
}

/// Strips IPv4-mapped IPv6 prefix (`::ffff:192.168.1.5` -> `192.168.1.5`)
/// emitted by uhttpd when listening on `[::]`.
pub fn client_ip(addr: &str) -> &str {
    addr.strip_prefix("::ffff:")
        .filter(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
        .unwrap_or(addr)
}

/// Parses `CONTENT_LENGTH` as ucode's `+CONTENT_LENGTH` within `1..=max`.
pub fn body_size(length: Option<&str>, max: usize) -> Option<usize> {
    let n = uc::to_number(length.unwrap_or_default());
    let f = n.as_f64();
    let max_f = uc::f64_of(i64::try_from(max).unwrap_or(i64::MAX));
    if !(f > 0.0 && f <= max_f) {
        return None;
    }
    n.as_i64().and_then(|i| usize::try_from(i).ok())
}

/// Validates `POST` and `Content-Type: application/json`, returning the
/// refusal `(status, body)` when invalid.
///
/// # Errors
/// `405 Method Not Allowed` or `415 Unsupported Media Type`.
pub fn check_post_json(
    method: Option<&str>,
    content_type: Option<&str>,
) -> Result<(), (&'static str, Value)> {
    if method != Some("POST") {
        return Err(("405 Method Not Allowed", json!({ "error": "POST only" })));
    }
    if !is_json_type(content_type.unwrap_or_default()) {
        return Err((
            "415 Unsupported Media Type",
            json!({ "error": "application/json only" }),
        ));
    }
    Ok(())
}

/// Reads at most `size` bytes from `input`.
pub fn read_body(input: &mut impl Read, size: usize) -> Vec<u8> {
    let mut raw = Vec::new();
    drop(
        input
            .take(u64::try_from(size).unwrap_or(0))
            .read_to_end(&mut raw),
    );
    raw
}

/// Writes a CGI JSON reply with standard security/cache headers and an
/// optional `Set-Cookie` header.
pub fn write_reply(out: &mut impl Write, status: &str, body: &Value, cookie: Option<&str>) {
    let mut text = format!(
        "Status: {status}\r\n\
         Content-Type: application/json\r\n\
         Cache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\n"
    );
    if let Some(c) = cookie {
        text.push_str("Set-Cookie: ");
        text.push_str(c);
        text.push_str("\r\n");
    }
    text.push_str("\r\n");
    text.push_str(&ucjson::to_string(body));
    text.push('\n');
    out.write_all(text.as_bytes()).unwrap_or(());
    out.flush().unwrap_or(());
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
    use super::*;

    #[test]
    fn json_content_type_and_client_ip() {
        assert!(is_json_type("application/json"));
        assert!(is_json_type("application/json; charset=utf-8"));
        assert!(is_json_type("application/json \t; charset=utf-8"));
        assert!(!is_json_type("application/jsonx"));
        assert!(!is_json_type("text/plain"));

        assert_eq!(client_ip("::ffff:192.168.1.5"), "192.168.1.5");
        assert_eq!(client_ip("192.168.1.5"), "192.168.1.5");
        assert_eq!(client_ip("::1"), "::1");
        assert_eq!(client_ip("::ffff:notip"), "::ffff:notip");
    }

    #[test]
    fn body_size_bounds() {
        assert_eq!(body_size(Some("10"), 256), Some(10));
        assert_eq!(body_size(Some("256"), 256), Some(256));
        assert_eq!(body_size(Some("0"), 256), None);
        assert_eq!(body_size(Some("257"), 256), None);
        assert_eq!(body_size(Some("abc"), 256), None);
        assert_eq!(body_size(None, 256), None);
    }

    #[test]
    fn writes_reply_with_and_without_cookie() {
        let mut out = Vec::new();
        write_reply(&mut out, "200 OK", &json!({ "ok": true }), Some("a=b"));
        let text = String::from_utf8(out).unwrap_or_default();
        assert!(text.starts_with("Status: 200 OK\r\nContent-Type: application/json\r\n"));
        assert!(text.contains("Set-Cookie: a=b\r\n\r\n{ \"ok\": true }\n"));
    }
}
