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

use milkflint_core::cgi as http;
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

/// The request as the web server gives it.
#[derive(Debug, Clone, Default)]
pub struct Request {
    pub method: Option<String>,
    pub content_type: Option<String>,
    pub content_length: Option<String>,
    pub remote_addr: Option<String>,
    pub user_agent: Option<String>,
}

impl Request {
    /// From the environment.
    pub fn from_env() -> Self {
        let var = |k: &str| std::env::var_os(k).map(|v| v.to_string_lossy().into_owned());
        Self {
            method: var("REQUEST_METHOD"),
            content_type: var("CONTENT_TYPE"),
            content_length: var("CONTENT_LENGTH"),
            remote_addr: var("REMOTE_ADDR"),
            user_agent: var("HTTP_USER_AGENT"),
        }
    }
}

/// A reply: its status line and body.
pub type Reply = (&'static str, Value);

fn refused(status: &'static str, why: &str) -> Reply {
    (status, json!({ "error": why }))
}

/// `/^application\/json[ \t]*(;|$)/`.
pub fn json_type(ct: &str) -> bool {
    http::is_json_type(ct)
}

/// `replace(addr, /^::ffff:([0-9.]+)$/, '$1')`: uhttpd listening on `[::]`
/// gives IPv4 clients as `::ffff:a.b.c.d`.
pub fn client_ip(addr: &str) -> &str {
    http::client_ip(addr)
}

/// The body's size to read, when it's one the CGI takes (`+CONTENT_LENGTH`
/// in 1..=2048).
pub fn body_size(length: Option<&str>) -> Option<usize> {
    http::body_size(length, MAX_BODY)
}

/// The request's checks before the bench is asked: the join's arguments.
///
/// # Errors
/// The reply that refuses it.
pub fn checked(req: &Request, body: &[u8]) -> Result<Map<String, Value>, Reply> {
    if req.method.as_deref() != Some("POST") {
        return Err(refused("405 Method Not Allowed", "POST only"));
    }
    // another site's page can't send application/json here without a CORS
    // preflight, which this never answers
    if !json_type(req.content_type.as_deref().unwrap_or_default()) {
        return Err(refused(
            "415 Unsupported Media Type",
            "application/json only",
        ));
    }
    if body_size(req.content_length.as_deref()).is_none() {
        return Err(refused("413 Payload Too Large", "invalid length"));
    }
    let Some(Value::Object(body)) = serde_json::from_slice::<Value>(body).ok() else {
        return Err(refused("400 Bad Request", "invalid body"));
    };
    let mut args = Map::new();
    for k in ARGS {
        let v = body.get(k).unwrap_or(&Value::Null);
        if v.is_null() {
            continue;
        }
        match v.as_str() {
            Some(s) if s.len() <= 64 => uv::set(&mut args, k, v.clone()),
            _ => return Err(refused("400 Bad Request", &format!("invalid {k}"))),
        }
    }
    Ok(args)
}

/// `{ error }` of a reply, when it has a true one.
fn error_of(v: &Value) -> Option<&Value> {
    Some(uv::get(v, "error")).filter(|e| uv::truthy(*e))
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
        other => {
            let why = other
                .as_ref()
                .and_then(error_of)
                .cloned()
                .unwrap_or_else(|| json!(BUSY));
            return ("403 Forbidden", json!({ "error": why }));
        }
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
        Some(done) if error_of(&done).is_none() => {
            let mut out = Map::new();
            uv::set(&mut out, "sid", json!(sid));
            if let Value::Object(d) = done {
                for (k, v) in d {
                    uv::set(&mut out, &k, v);
                }
            }
            ("200 OK", Value::Object(out))
        }
        other => {
            drop(call("session", "destroy", json!({ "ubus_rpc_session": sid })).await);
            let why = other
                .as_ref()
                .and_then(error_of)
                .cloned()
                .unwrap_or_else(|| json!(BUSY));
            ("403 Forbidden", json!({ "error": why }))
        }
    }
}

/// The reply as the CGI writes it.
pub fn write_reply(out: &mut impl Write, (status, body): &Reply) {
    http::write_reply(out, status, body, None);
}

/// The whole request: its checks, then the bench's.
pub async fn handle(
    req: &Request,
    input: &mut impl Read,
    bus: impl AsyncFnOnce() -> Option<Bus>,
) -> Reply {
    let body = if let Some(size) = body_size(req.content_length.as_deref())
        && req.method.as_deref() == Some("POST")
        && json_type(req.content_type.as_deref().unwrap_or_default())
    {
        http::read_body(input, size)
    } else {
        Vec::new()
    };
    let args = match checked(req, &body) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let ip = client_ip(req.remote_addr.as_deref().unwrap_or_default()).to_owned();
    let Some(bus) = bus().await else {
        return refused("503 Service Unavailable", BUSY);
    };
    let reply = join(
        &bus,
        args,
        &ip,
        req.user_agent.as_deref().unwrap_or_default(),
    )
    .await;
    bus.stop();
    reply
}

/// `/cgi-bin/milkflint-test-bench`.
pub fn main(out: &mut impl Write) -> u8 {
    let req = Request::from_env();
    let reply = crate::os::block_on(async {
        handle(&req, &mut std::io::stdin().lock(), async || {
            let bus = Bus::start(Vec::new());
            if bus.connected(CONNECT).await.is_ok() {
                Some(bus)
            } else {
                bus.stop();
                None
            }
        })
        .await
    })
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
        }
    }

    #[test]
    fn the_requests_it_refuses() {
        let r = |req: Request, body: &str| {
            checked(&req, body.as_bytes())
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
                r(post("9"), body).unwrap(),
                "400 Bad Request \"invalid body\"",
                "{body}"
            );
        }
        assert_eq!(
            r(post("9"), "{\"token\":5}").unwrap(),
            "400 Bad Request \"invalid token\""
        );
        assert_eq!(
            r(post("9"), &format!("{{\"name\":\"{}\"}}", "x".repeat(65))).unwrap(),
            "400 Bad Request \"invalid name\""
        );
        let ok = checked(
            &post("9"),
            br#"{"platform":"Mac","x":1,"token":"t","code":null}"#,
        )
        .unwrap();
        assert_eq!(
            Value::Object(ok).to_string(),
            r#"{"token":"t","platform":"Mac"}"#
        );
        assert_eq!(body_size(Some("0x10")), Some(16));
        assert_eq!(body_size(Some("12.9")), Some(12));
        assert_eq!(client_ip("::ffff:10.0.0.1"), "10.0.0.1");
        assert_eq!(client_ip("::FFFF:10.0.0.1"), "::FFFF:10.0.0.1");
        assert_eq!(client_ip("fe80::1"), "fe80::1");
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

    async fn broker(commit_error: bool, log: Arc<Mutex<Vec<String>>>) -> (FakeUbusd, Bus) {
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
                async {
                    Ok::<_, HandlerError>(
                        json!({ "ubus_rpc_session": "f".repeat(32), "timeout": 60 }),
                    )
                }
            })
            .method("grant", SESSION, move |c, a: Value| {
                l(&l2, "grant", &c, &a);
                async { Ok::<_, HandlerError>(json!({})) }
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
                    Ok::<_, HandlerError>(if commit_error {
                        json!({ "error": "the bench is full" })
                    } else {
                        json!({ "member": "m2", "key": "k", "bench": "b", "name": "Mac" })
                    })
                }
            });
        let fake = FakeUbusd::start().unwrap();
        let server = Bus::start_at(fake.path(), vec![session, join]);
        server.connected(Duration::from_secs(5)).await.unwrap();
        (fake, server)
    }

    async fn run(fake: &FakeUbusd, body: &str) -> String {
        let path = fake.path().to_path_buf();
        let reply = handle(
            &post(&body.len().to_string()),
            &mut body.as_bytes(),
            async move || {
                let bus = Bus::start_at(path, Vec::new());
                bus.connected(Duration::from_secs(5))
                    .await
                    .ok()
                    .map(|()| bus)
            },
        )
        .await;
        let mut out = Vec::new();
        write_reply(&mut out, &reply);
        String::from_utf8(out).unwrap()
    }

    #[tokio::test]
    async fn a_join_gets_a_session_for_the_member_methods() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let (fake, server) = broker(false, Arc::clone(&log)).await;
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
        let (fake, server) = broker(true, Arc::clone(&log)).await;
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
                remote_addr: Some(addr.clone()),
                user_agent: None,
            };
            let _ = checked(&req, &body);
            let _ = client_ip(&addr);
        }
    }

    #[tokio::test]
    async fn no_bus() {
        let reply = handle(&post("2"), &mut &b"{}"[..], async || None).await;
        assert_eq!(
            reply,
            (
                "503 Service Unavailable",
                json!({ "error": "the router is busy" })
            )
        );
    }
}
