//! `/cgi-bin/milkflint-test-bench`: joins a test bench.
//!
//! Trades the bench's join token (its QR code) or code, or a member's own
//! key when it joins again, for an rpcd session that may call only the
//! member methods (`milkflint.bench.member`). It's a CGI rather than a
//! method because rpcd can't create a session while it answers a call, and
//! because only the web server knows the device's address (`REMOTE_ADDR`),
//! which the bench needs to find how the device is connected.
//!
//! ```text
//! POST, Content-Type: application/json
//! {"token"|"code"|"member"+"key", "name"?, "platform"?}
//! -> {"sid", "member", "key", "bench", "name"} or {"error"}
//! ```

use std::io::{Read, Write};
use std::time::Duration;

use milkflint_core::cgi::{self as http, Request};
use milkflint_ubus::Bus;
use serde_json::{Map, Value, json};

use crate::uv;

/// The longest body read.
pub const MAX_BODY: usize = 2048;
/// The arguments passed on, in their order.
const ARGS: [&str; 6] = ["token", "code", "member", "key", "name", "platform"];
/// How long to wait for ubusd (ucode's `connect()` failed at once when it
/// wasn't there).
const CONNECT: Duration = Duration::from_secs(5);
const BUSY: &str = "the router is busy";

/// A reply: its status line and body.
pub type Reply = (&'static str, Value);

fn refused(status: &'static str, why: &str) -> Reply {
    (status, json!({ "error": why }))
}

/// The join's arguments, from a request the CGI takes.
///
/// # Errors
/// The reply that refuses it.
pub fn checked(req: &Request, input: &mut impl Read) -> Result<Map<String, Value>, Reply> {
    // another site's page can't send application/json here without a CORS
    // preflight, which this never answers
    http::check_post_json(req.method.as_deref(), req.content_type.as_deref())?;
    let Some(size) = http::body_size(req.content_length.as_deref(), MAX_BODY) else {
        return Err(refused("413 Payload Too Large", "invalid length"));
    };
    let Ok(Value::Object(body)) = serde_json::from_slice(&http::read_body(input, size)) else {
        return Err(refused("400 Bad Request", "invalid body"));
    };
    let mut args = Map::new();
    for k in ARGS {
        match body.get(k) {
            None | Some(Value::Null) => {}
            Some(Value::String(s)) if s.len() <= 64 => uv::set(&mut args, k, json!(s)),
            _ => return Err(refused("400 Bad Request", &format!("invalid {k}"))),
        }
    }
    Ok(args)
}

/// `{ error }` of a reply, when it has a true one.
fn error_of(v: &Value) -> Option<&Value> {
    Some(uv::get(v, "error")).filter(|e| uv::truthy(*e))
}

/// Why the bench took no join, as it said it.
fn denied(reply: Option<&Value>) -> Reply {
    let why = reply
        .and_then(error_of)
        .cloned()
        .unwrap_or_else(|| json!(BUSY));
    ("403 Forbidden", json!({ "error": why }))
}

/// Asks the bench and rpcd for the member's session.
pub async fn join(bus: &Bus, args: Map<String, Value>, ip: &str, ua: &str) -> Reply {
    let call = |obj: &'static str, method: &'static str, a: Value| async move {
        bus.call::<_, Value>(obj, method, &a)
            .await
            .ok()
            .filter(|v| uv::truthy(v))
    };
    let ok = match call("milkflint.bench.join", "check", Value::Object(args.clone())).await {
        Some(ok) if error_of(&ok).is_none() => ok,
        other => return denied(other.as_ref()),
    };
    let created = call(
        "session",
        "create",
        json!({ "timeout": uv::get(&ok, "timeout") }),
    )
    .await;
    let Some(sid) = created
        .as_ref()
        .and_then(|c| uv::get(c, "ubus_rpc_session").as_str())
    else {
        return refused("503 Service Unavailable", "no session");
    };
    let objects: Vec<Value> = uv::list(uv::get(&ok, "methods"))
        .iter()
        .map(|m| json!(["milkflint.bench.member", m]))
        .collect();
    let granted = bus
        .call::<_, Value>(
            "session",
            "grant",
            &json!({ "ubus_rpc_session": sid, "scope": "ubus", "objects": objects }),
        )
        .await
        .is_ok();
    if !granted {
        drop(call("session", "destroy", json!({ "ubus_rpc_session": sid })).await);
        return refused("503 Service Unavailable", "no session");
    }
    let mut commit = args;
    uv::set(&mut commit, "sid", json!(sid));
    uv::set(&mut commit, "ip", json!(ip));
    uv::set(&mut commit, "ua", json!(ua));
    match call("milkflint.bench.join", "commit", Value::Object(commit)).await {
        Some(Value::Object(done)) if !done.get("error").is_some_and(uv::truthy) => {
            let mut out = Map::new();
            uv::set(&mut out, "sid", json!(sid));
            out.extend(done);
            ("200 OK", Value::Object(out))
        }
        other => {
            drop(call("session", "destroy", json!({ "ubus_rpc_session": sid })).await);
            denied(other.as_ref())
        }
    }
}

/// The reply as the CGI writes it.
pub fn write_reply(out: &mut impl Write, (status, body): &Reply) {
    http::write_reply(out, status, body, None);
}

/// The whole request: its checks, then the bench's, asked through the bus
/// `connect` gives.
pub async fn handle(req: &Request, input: &mut impl Read, connect: impl FnOnce() -> Bus) -> Reply {
    let args = match checked(req, input) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let ip = http::client_ip(req.remote_addr.as_deref().unwrap_or_default());
    let ua = req.user_agent.as_deref().unwrap_or_default();
    let bus = connect();
    let reply = if bus.connected(CONNECT).await.is_ok() {
        join(&bus, args, ip, ua).await
    } else {
        refused("503 Service Unavailable", BUSY)
    };
    bus.stop();
    reply
}

/// `/cgi-bin/milkflint-test-bench`.
pub fn main(out: &mut impl Write) -> u8 {
    let req = Request::from_env();
    let reply = milkflint_sys::block_on(handle(&req, &mut std::io::stdin().lock(), || {
        Bus::start(Vec::new())
    }))
    .unwrap_or_else(|| refused("503 Service Unavailable", BUSY));
    write_reply(out, &reply);
    0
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
    use milkflint_ubus::testing::FakeUbusd;
    use milkflint_ubus::{ArgType, HandlerError, Object, Policy};
    use std::sync::{Arc, Mutex};

    fn post(len: &str) -> Request {
        Request {
            method: Some("POST".into()),
            content_type: Some("application/json".into()),
            content_length: Some(len.into()),
            remote_addr: Some("::ffff:192.168.1.20".into()),
            user_agent: Some("UA".into()),
            cookie: None,
        }
    }

    #[test]
    fn the_requests_it_refuses() {
        let r = |req: Request, body: &str| {
            checked(&req, &mut body.as_bytes())
                .err()
                .map(|(s, b)| format!("{s} {}", b["error"]))
        };
        assert_eq!(
            r(
                Request {
                    method: Some("GET".into()),
                    ..post("2")
                },
                "{}"
            )
            .unwrap(),
            "405 Method Not Allowed \"POST only\""
        );
        assert_eq!(
            r(
                Request {
                    method: None,
                    ..post("2")
                },
                "{}"
            )
            .unwrap(),
            "405 Method Not Allowed \"POST only\""
        );
        for ct in [
            "text/plain",
            " application/json",
            "application/jsonx",
            "application/json5",
        ] {
            assert_eq!(
                r(
                    Request {
                        content_type: Some(ct.into()),
                        ..post("2")
                    },
                    "{}"
                )
                .unwrap(),
                "415 Unsupported Media Type \"application/json only\"",
                "{ct}"
            );
        }
        for ct in [
            "application/json",
            "application/json; charset=utf-8",
            "application/json \t;x",
            "application/json  ",
        ] {
            assert!(
                r(
                    Request {
                        content_type: Some(ct.into()),
                        ..post("2")
                    },
                    "{}"
                )
                .is_none(),
                "{ct}"
            );
        }
        for len in ["", "0", "2049", "-1", "abc", "1e9"] {
            assert_eq!(
                r(post(len), "{}").unwrap(),
                "413 Payload Too Large \"invalid length\"",
                "{len}"
            );
        }
        for body in ["[]", "null", "nope", "\"x\"", "{"] {
            assert_eq!(
                r(post("300"), body).unwrap(),
                "400 Bad Request \"invalid body\"",
                "{body}"
            );
        }
        assert_eq!(
            r(post("300"), "{\"token\":5}").unwrap(),
            "400 Bad Request \"invalid token\""
        );
        assert_eq!(
            r(post("300"), &format!("{{\"name\":\"{}\"}}", "x".repeat(65))).unwrap(),
            "400 Bad Request \"invalid name\""
        );
        let ok = checked(
            &post("300"),
            &mut &br#"{"platform":"Mac","x":1,"token":"t","code":null}"#[..],
        )
        .unwrap();
        assert_eq!(
            Value::Object(ok).to_string(),
            r#"{"token":"t","platform":"Mac"}"#
        );
    }

    const SESSION: &Policy = &[
        ("ubus_rpc_session", ArgType::String),
        ("timeout", ArgType::Int32),
        ("scope", ArgType::String),
        ("objects", ArgType::Array),
    ];
    const JOIN: &Policy = &[
        ("token", ArgType::String),
        ("sid", ArgType::String),
        ("ip", ArgType::String),
        ("ua", ArgType::String),
    ];

    /// rpcd and the bench, `failing` at one step.
    async fn broker(failing: &'static str, log: Arc<Mutex<Vec<String>>>) -> (FakeUbusd, Bus) {
        // the session named is the call's (rpcd's session methods take it so)
        let l = |log: &Arc<Mutex<Vec<String>>>, what: &str, c: &milkflint_ubus::Call, a: &Value| {
            let sid = c.session().map_or_else(String::new, |s| format!("[{s}] "));
            log.lock().unwrap().push(format!("{what} {sid}{a}"));
        };
        let (l1, l2, l3, l4) = (
            Arc::clone(&log),
            Arc::clone(&log),
            Arc::clone(&log),
            Arc::clone(&log),
        );
        let session = Object::new("session")
            .method("create", SESSION, move |c, a: Value| {
                l(&l1, "create", &c, &a);
                async move {
                    Ok::<_, HandlerError>(if failing == "create" {
                        json!({})
                    } else {
                        json!({ "ubus_rpc_session": "f".repeat(32), "timeout": 60 })
                    })
                }
            })
            .method("grant", SESSION, move |c, a: Value| {
                l(&l2, "grant", &c, &a);
                async move {
                    if failing == "grant" {
                        return Err(HandlerError::unknown("no"));
                    }
                    Ok(json!({}))
                }
            })
            .method("destroy", SESSION, move |c, a: Value| {
                l(&l3, "destroy", &c, &a);
                async { Ok::<_, HandlerError>(json!({})) }
            });
        let join = Object::new("milkflint.bench.join")
            .method("check", JOIN, |_c, a: Value| async move {
                Ok::<_, HandlerError>(if a["token"] == "good" {
                    json!({ "timeout": 60, "methods": ["sync", "poll"] })
                } else {
                    json!({ "error": "this bench's code has changed" })
                })
            })
            .method("commit", JOIN, move |c, a: Value| {
                l(&l4, "commit", &c, &a);
                async move {
                    match failing {
                        "commit" => Err(HandlerError::unknown("no")),
                        "full" => Ok(json!({ "error": "the bench is full" })),
                        _ => Ok(json!({ "member": "m2", "key": "k", "bench": "b", "name": "Mac" })),
                    }
                }
            });
        let fake = FakeUbusd::start().unwrap();
        let server = Bus::start_at(fake.path(), vec![session, join]);
        server.connected(Duration::from_secs(5)).await.unwrap();
        (fake, server)
    }

    async fn run(fake: &FakeUbusd, body: &str) -> String {
        let reply = handle(&post(&body.len().to_string()), &mut body.as_bytes(), || {
            Bus::start_at(fake.path(), Vec::new())
        })
        .await;
        let mut out = Vec::new();
        write_reply(&mut out, &reply);
        String::from_utf8(out).unwrap()
    }

    #[tokio::test]
    async fn a_join_gets_a_session_for_the_member_methods() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let (fake, server) = broker("", Arc::clone(&log)).await;
        let out = run(&fake, r#"{"token":"good","name":null}"#).await;
        assert_eq!(
            out,
            "Status: 200 OK\r\nContent-Type: application/json\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\r\n\
             { \"sid\": \"ffffffffffffffffffffffffffffffff\", \"member\": \"m2\", \"key\": \"k\", \"bench\": \"b\", \"name\": \"Mac\" }\n"
        );
        let f = "f".repeat(32);
        assert_eq!(
            *log.lock().unwrap(),
            [
                "create {\"timeout\":60}".to_owned(),
                format!(
                    "grant [{f}] {{\"scope\":\"ubus\",\"objects\":[[\"milkflint.bench.member\",\"sync\"],[\"milkflint.bench.member\",\"poll\"]]}}"
                ),
                format!(
                    "commit {{\"token\":\"good\",\"sid\":\"{f}\",\"ip\":\"192.168.1.20\",\"ua\":\"UA\"}}"
                ),
            ]
        );
        server.stop();
    }

    #[tokio::test]
    async fn refused_by_the_bench() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let (fake, server) = broker("full", Arc::clone(&log)).await;
        let out = run(&fake, r#"{"token":"bad"}"#).await;
        assert!(out.starts_with("Status: 403 Forbidden\r\n"), "{out}");
        assert!(
            out.ends_with("{ \"error\": \"this bench's code has changed\" }\n"),
            "{out}"
        );
        assert!(log.lock().unwrap().is_empty());
        // the commit refused: its session is destroyed again
        let out = run(&fake, r#"{"token":"good"}"#).await;
        assert!(
            out.ends_with("{ \"error\": \"the bench is full\" }\n"),
            "{out}"
        );
        assert!(log.lock().unwrap().last().unwrap().starts_with("destroy "));
        server.stop();
    }

    #[tokio::test]
    async fn a_step_that_fails_leaves_no_session() {
        for (failing, status, why, destroyed) in [
            ("create", "503 Service Unavailable", "no session", false),
            ("grant", "503 Service Unavailable", "no session", true),
            ("commit", "403 Forbidden", BUSY, true),
        ] {
            let log = Arc::new(Mutex::new(Vec::new()));
            let (fake, server) = broker(failing, Arc::clone(&log)).await;
            let out = run(&fake, r#"{"token":"good"}"#).await;
            assert!(out.starts_with(&format!("Status: {status}\r\n")), "{out}");
            assert!(
                out.ends_with(&format!("{{ \"error\": \"{why}\" }}\n")),
                "{out}"
            );
            let last = log.lock().unwrap().last().unwrap().clone();
            assert_eq!(last.starts_with("destroy "), destroyed, "{last}");
            server.stop();
        }
    }

    proptest::proptest! {
        #[test]
        fn any_request_never_panics(
            body in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..300),
            ct in "[ -~]{0,30}",
            len in "[ -~]{0,8}",
            addr in "[ -~]{0,40}",
        ) {
            let req = Request {
                method: Some("POST".into()),
                content_type: Some(ct),
                content_length: Some(len),
                remote_addr: Some(addr),
                ..Request::default()
            };
            let _ = checked(&req, &mut &body[..]);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn no_bus() {
        let dir = tempfile::tempdir().unwrap();
        let reply = handle(&post("2"), &mut &b"{}"[..], || {
            Bus::start_at(dir.path().join("none.sock"), Vec::new())
        })
        .await;
        assert_eq!(
            reply,
            (
                "503 Service Unavailable",
                json!({ "error": "the router is busy" })
            )
        );
        // run by hand, without a web server's request
        let mut out = Vec::new();
        assert_eq!(
            std::thread::spawn(move || (main(&mut out), out))
                .join()
                .unwrap()
                .1
                .get(..30),
            Some(&b"Status: 405 Method Not Allowed"[..])
        );
    }
}
