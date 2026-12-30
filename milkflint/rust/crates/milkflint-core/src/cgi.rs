//! Shared HTTP/CGI framing for MilkFlint's JSON CGI endpoints under
//! `/www/cgi-bin/milkflint-*`.
//!
//! Enforces `POST`, `Content-Type: application/json`, bounded bodies,
//! `::ffff:` remote address normalization, and standard no-cache JSON replies.

use std::ffi::OsString;
use std::io::{Read, Write};

use serde_json::{Value, json};

use crate::ucjson;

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
        Self::from_vars(|k| std::env::var_os(k))
    }

    /// Reads them by `var`.
    fn from_vars(var: impl Fn(&str) -> Option<OsString>) -> Self {
        let var = |k: &str| var(k).map(|v| v.to_string_lossy().into_owned());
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

/// Parses `CONTENT_LENGTH`, a decimal number, within `1..=max`.
pub fn body_size(length: Option<&str>, max: usize) -> Option<usize> {
    let size = length?.trim().parse().ok()?;
    (1..=max).contains(&size).then_some(size)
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
        // a decimal number, as the web server reads it
        assert_eq!(body_size(Some(" 010 "), 256), Some(10));
        for not in [
            "0.5",
            "12.9",
            "0x10",
            "1e1",
            "-1",
            "",
            "99999999999999999999",
        ] {
            assert_eq!(body_size(Some(not), 256), None, "{not}");
        }
    }

    #[test]
    fn a_request_as_the_web_server_gives_it() {
        use std::os::unix::ffi::OsStringExt as _;
        let req = Request::from_vars(|k| {
            let v: &[u8] = match k {
                "REQUEST_METHOD" => b"POST",
                "CONTENT_TYPE" => b"application/json",
                "CONTENT_LENGTH" => b"12",
                "REMOTE_ADDR" => b"::ffff:192.168.1.5",
                "HTTP_USER_AGENT" => b"x\xffy",
                _ => return None,
            };
            Some(OsString::from_vec(v.to_vec()))
        });
        assert_eq!(
            req,
            Request {
                method: Some("POST".into()),
                content_type: Some("application/json".into()),
                content_length: Some("12".into()),
                remote_addr: Some("::ffff:192.168.1.5".into()),
                user_agent: Some("x\u{fffd}y".into()),
                cookie: None,
            }
        );
        // the tests' own environment has none of them
        assert_eq!(Request::from_env(), Request::default());
    }

    #[test]
    fn only_json_that_was_posted() {
        let status = |m, t| check_post_json(m, t).map_err(|(status, _)| status);
        assert_eq!(status(Some("POST"), Some("application/json")), Ok(()));
        for method in [None, Some("GET"), Some("post")] {
            assert_eq!(
                status(method, Some("application/json")),
                Err("405 Method Not Allowed")
            );
        }
        for kind in [None, Some("text/plain")] {
            assert_eq!(
                status(Some("POST"), kind),
                Err("415 Unsupported Media Type")
            );
        }
    }

    #[test]
    fn a_body_is_read_to_its_size() {
        assert_eq!(read_body(&mut &b"{\"a\":1}more"[..], 7), b"{\"a\":1}");
        assert_eq!(read_body(&mut &b"cut"[..], 7), b"cut");
    }

    #[test]
    fn writes_reply_with_and_without_cookie() {
        let mut out = Vec::new();
        write_reply(&mut out, "200 OK", &json!({ "ok": true }), Some("a=b"));
        let text = String::from_utf8(out).unwrap_or_default();
        assert!(text.starts_with("Status: 200 OK\r\nContent-Type: application/json\r\n"));
        assert!(text.contains("Set-Cookie: a=b\r\n\r\n{ \"ok\": true }\n"));

        let mut out = Vec::new();
        write_reply(&mut out, "200 OK", &json!({}), None);
        let text = String::from_utf8(out).unwrap_or_default();
        assert!(!text.contains("Set-Cookie") && text.ends_with("nosniff\r\n\r\n{ }\n"));
    }
}
