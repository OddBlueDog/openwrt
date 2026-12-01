//! `milkflint.selftest`: methods that exercise the ubus layer against the
//! real ubusd (rust/dev/ubus-selftest.sh calls them in the VM). Never
//! started by the init script, and in no ACL, so the web interface can't
//! reach it.

use std::time::Duration;

use milkflint_ubus::{ArgType, Call, HandlerError, NO_ARGS, Object, Policy};
use serde::Deserialize;
use serde_json::{Value, json};

const ECHO: &Policy = &[
    ("text", ArgType::String),
    ("n", ArgType::Int32),
    ("big", ArgType::Int64),
    ("flag", ArgType::Bool),
    ("f", ArgType::Double),
    ("list", ArgType::Array),
    ("obj", ArgType::Table),
];

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
struct Ms {
    ms: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
struct Bytes {
    bytes: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
struct Target {
    object: String,
    method: String,
    args: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
struct Pattern {
    pattern: Option<String>,
}

#[allow(clippy::unused_async, reason = "handlers are async")]
async fn echo(call: Call, args: Value) -> Result<Value, HandlerError> {
    Ok(json!({ "args": args, "session": call.session(), "method": call.method() }))
}

#[allow(clippy::unused_async, reason = "handlers are async")]
#[allow(
    clippy::panic,
    reason = "the point: a panicking handler must cost only its call"
)]
async fn panic(_: Call, (): ()) -> Result<Value, HandlerError> {
    panic!("selftest: a handler panicking on purpose");
}

async fn sleep(_: Call, args: Ms) -> Result<Value, HandlerError> {
    let ms = args.ms.unwrap_or(100);
    tokio::time::sleep(Duration::from_millis(ms)).await;
    Ok(json!({ "slept": ms }))
}

#[allow(clippy::unused_async, reason = "handlers are async")]
async fn big(_: Call, args: Bytes) -> Result<Value, HandlerError> {
    let n = args.bytes.unwrap_or(1024).min(4 << 20);
    Ok(json!({ "text": "x".repeat(n) }))
}

async fn call_other(call: Call, t: Target) -> Result<Value, HandlerError> {
    let args = t.args.unwrap_or_else(|| json!({}));
    call.bus()
        .call(&t.object, &t.method, &args)
        .await
        .map_err(HandlerError::from)
}

async fn list(call: Call, p: Pattern) -> Result<Value, HandlerError> {
    let found = call.bus().list(p.pattern.as_deref()).await?;
    Ok(
        json!({ "objects": found.into_iter().map(|o| json!({"path": o.path, "id": o.id, "signature": o.signature})).collect::<Vec<_>>() }),
    )
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
struct Notify {
    method: String,
    data: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
struct Watch {
    pattern: String,
    ms: Option<u64>,
}

async fn notify(call: Call, n: Notify) -> Result<Value, HandlerError> {
    let data = n.data.unwrap_or_else(|| json!({}));
    call.bus().notify(call.object(), &n.method, &data).await?;
    Ok(json!({ "sent": n.method }))
}

/// What arrives within `ms` (a subscription or a listener).
async fn collect(mut notices: milkflint_ubus::Notices, ms: u64) -> Value {
    let mut got = Vec::new();
    let now = tokio::time::Instant::now();
    let deadline = now.checked_add(Duration::from_millis(ms)).unwrap_or(now);
    while let Ok(Some(n)) = tokio::time::timeout_at(deadline, notices.recv()).await {
        got.push(json!({ "object": n.object, "method": n.method, "data": n.data::<Value>().ok() }));
    }
    json!({ "notices": got })
}

async fn subscribe(call: Call, w: Watch) -> Result<Value, HandlerError> {
    let notices = call.bus().subscribe(&w.pattern);
    Ok(collect(notices, w.ms.unwrap_or(2000).min(20_000)).await)
}

async fn listen(call: Call, w: Watch) -> Result<Value, HandlerError> {
    let notices = call.bus().listen(&w.pattern);
    Ok(collect(notices, w.ms.unwrap_or(2000).min(20_000)).await)
}

const NOTIFY: &Policy = &[("method", ArgType::String), ("data", ArgType::Table)];
const WATCH: &Policy = &[("pattern", ArgType::String), ("ms", ArgType::Int32)];
const SLEEP: &Policy = &[("ms", ArgType::Int32)];
const BIG: &Policy = &[("bytes", ArgType::Int32)];
const CALL: &Policy = &[
    ("object", ArgType::String),
    ("method", ArgType::String),
    ("args", ArgType::Table),
];
const LIST: &Policy = &[("pattern", ArgType::String)];

pub(crate) fn objects() -> Vec<Object> {
    vec![
        Object::new("milkflint.selftest")
            .method("echo", ECHO, echo)
            .method("panic", NO_ARGS, panic)
            .method_with_timeout("sleep", SLEEP, Duration::from_secs(2), sleep)
            .method("big", BIG, big)
            .method("call", CALL, call_other)
            .method("list", LIST, list)
            .method("notify", NOTIFY, notify)
            .method_with_timeout("subscribe", WATCH, Duration::from_secs(25), subscribe)
            .method_with_timeout("listen", WATCH, Duration::from_secs(25), listen),
    ]
}
