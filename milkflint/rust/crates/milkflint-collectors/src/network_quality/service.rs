//! The feature's handlers: the probe's files, read.

use std::sync::Arc;

use milkflint_core::uc;
use milkflint_sys::uci::{Section, Uci, UciValue};
use milkflint_sys::{Clock, Root};
use milkflint_ubus::{Call, HandlerError, Object};
use serde_json::Value;

use super::model;
use super::probe::{HISTORY, HISTORY_RAM, STATE};
use super::wire::{self, History, HistoryArgs, Status, StatusArgs, UcInt};
use crate::ucode;

#[derive(Debug)]
struct State<C> {
    root: Root,
    clock: C,
}

impl<C: Clock> State<C> {
    /// `milkflint.netquality` (`get_all`), `None` when there is none.
    fn settings(&self) -> Option<Section> {
        Uci::new(self.root.clone())
            .load("milkflint")
            .ok()
            .flatten()?
            .section("netquality")
            .cloned()
    }

    /// Where the day files are: on the router's storage while the Logs page
    /// keeps them after a restart, else in RAM; the other place's until the
    /// probe moves them there, at its next minute after the switch.
    fn history_dir(&self) -> &'static str {
        let (want, other) = if milkflint_sys::kept::chosen_since(&self.root, "persist_netquality") {
            (HISTORY, HISTORY_RAM)
        } else {
            (HISTORY_RAM, HISTORY)
        };
        let days = |dir: &str| {
            self.root.list(dir).iter().any(|n| {
                std::path::Path::new(n)
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"))
            })
        };
        if days(want) || !days(other) {
            want
        } else {
            other
        }
    }

    fn now(&self) -> i64 {
        i64::try_from(self.clock.unix_secs()).unwrap_or(i64::MAX)
    }
}

/// An exception in the ucode plugin: rpcd's answer to it.
fn thrown(what: &str) -> HandlerError {
    HandlerError::unknown(format!(
        "{what}: a value of the wrong type in the probe's files"
    ))
}

fn status<C: Clock>(state: &State<C>, args: &StatusArgs) -> Result<Status, HandlerError> {
    let stored: Value = state.root.read_json(STATE).unwrap_or(Value::Null);
    let s = state.settings();
    let field = |name: &str| {
        uc::prop(Some(&stored), name)
            .cloned()
            .unwrap_or(Value::Null)
    };
    let samples = model::newer(uc::prop(Some(&stored), "samples"), args.since.unwrap_or(0))
        .map_err(|_| thrown("status"))?;
    Ok(Status {
        enabled: s.as_ref().and_then(|s| s.get_str("enabled")) == Some("1"),
        now: state.clock.unix_secs(),
        interval: field("interval"),
        targets: field("targets"),
        gateway_answers: field("gateway_answers"),
        samples,
    })
}

fn history<C: Clock>(state: &State<C>, args: &HistoryArgs) -> Result<History, HandlerError> {
    let (span, step) = model::span_step(args.span, args.step);
    let now = state.now();
    let start = now.saturating_sub(span);
    let s = state.settings();
    let root = &state.root;
    let dir = state.history_dir();
    let mut read =
        |name: &str| model::day_lines(&root.read_or_empty(format!("{dir}/{name}.jsonl")));
    let buckets = model::history(start, step, now, &mut read).map_err(|_| thrown("history"))?;
    let days = s
        .as_ref()
        .and_then(|s| s.get("history_days"))
        .map_or_else(|| Value::from(7), UciValue::to_ucode);
    let days = ucode::int_of(Some(&days)).map_or(UcInt::NaN, UcInt::Int);
    Ok(History {
        now,
        start,
        step,
        days,
        buckets,
    })
}

/// The objects, reading under `root`, telling time by `clock`.
pub fn objects<C: Clock + 'static>(root: Root, clock: C) -> Vec<Object> {
    let state = Arc::new(State { root, clock });
    let (s1, s2) = (Arc::clone(&state), state);
    vec![
        Object::new("milkflint.netquality")
            .method("status", wire::STATUS, move |_: Call, args| {
                std::future::ready(status(&s1, &args))
            })
            .method("history", wire::HISTORY, move |_: Call, args| {
                std::future::ready(history(&s2, &args))
            }),
    ]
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
    use std::time::Duration;

    use super::*;
    use milkflint_sys::{FakeClock, tz};
    use milkflint_ubus::testing::FakeUbusd;
    use milkflint_ubus::{Bus, Status as UbusStatus};
    use serde_json::json;

    const NOW: u64 = 1_795_974_080;

    async fn setup() -> (tempfile::TempDir, Root, FakeUbusd, Bus, Bus) {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        for d in ["/etc/config", "/tmp/milkflint", HISTORY, HISTORY_RAM] {
            std::fs::create_dir_all(root.path(d)).unwrap();
        }
        let fake = FakeUbusd::start().unwrap();
        let server = Bus::start_at(fake.path(), objects(root.clone(), FakeClock::new(NOW)));
        server.connected(Duration::from_secs(5)).await.unwrap();
        let client = Bus::start_at(fake.path(), Vec::new());
        client.connected(Duration::from_secs(5)).await.unwrap();
        (dir, root, fake, server, client)
    }

    #[tokio::test]
    async fn status_reads_the_probes_file() {
        let (_dir, root, _fake, _server, client) = setup().await;
        let none: Value = client
            .call("milkflint.netquality", "status", &json!({}))
            .await
            .unwrap();
        assert_eq!(
            none,
            json!({"enabled": false, "now": NOW, "interval": null, "targets": null, "gateway_answers": null, "samples": []})
        );
        std::fs::write(
            root.path("/etc/config/milkflint"),
            "config netquality 'netquality'\n\toption enabled '1'\n",
        )
        .unwrap();
        std::fs::write(
            root.path(STATE),
            r#"{ "interval": 5, "targets": { "gateway": null }, "gateway_answers": null, "samples": [ { "t": 100, "internet": 9.5 }, { "t": 110 } ] }"#,
        )
        .unwrap();
        let got: Value = client
            .call("milkflint.netquality", "status", &json!({"since": 100}))
            .await
            .unwrap();
        assert_eq!(got["enabled"], json!(true));
        assert_eq!(got["interval"], json!(5));
        assert_eq!(got["samples"], json!([{"t": 110}]));
        // a sample that isn't an object: ucode's exception
        std::fs::write(root.path(STATE), r#"{ "samples": [ "x" ] }"#).unwrap();
        let bad: Result<Value, _> = client
            .call("milkflint.netquality", "status", &json!({}))
            .await;
        assert_eq!(bad, Err(UbusStatus::UnknownError));
        // a 64-bit since: taken (rpcd refused it)
        std::fs::write(root.path(STATE), r#"{ "samples": [ { "t": 100 } ] }"#).unwrap();
        let wide: Value = client
            .call(
                "milkflint.netquality",
                "status",
                &json!({"since": 5_000_000_000_i64}),
            )
            .await
            .unwrap();
        assert_eq!(wide["samples"], json!([]));
    }

    #[tokio::test]
    async fn history_buckets_the_day_files() {
        let (_dir, root, _fake, _server, client) = setup().await;
        let now = i64::try_from(NOW).unwrap();
        let day = tz::day_name(now);
        // in RAM, as a router comes
        std::fs::write(
            root.path(format!("{HISTORY_RAM}/{day}.jsonl")),
            format!(
                "{{\"t\":{},\"internet\":[9.0,10.0,0,12],\"dns\":null}}\n{{\"t\":{},\"internet\":[8.0,8.0,1,12],\"dns\":null}}\n{{\"t\":5,\"in",
                now - 300,
                now - 240
            ),
        )
        .unwrap();
        let got: Value = client
            .call(
                "milkflint.netquality",
                "history",
                &json!({"span": 3600, "step": 600}),
            )
            .await
            .unwrap();
        assert_eq!(
            got,
            json!({"now": now, "start": now - 3600, "step": 600, "days": 7, "buckets": [
                {"i": 5, "internet": [8.0, 10.0, 1, 24], "dns": null}
            ]})
        );
        std::fs::write(
            root.path("/etc/config/milkflint"),
            "config netquality 'netquality'\n\toption history_days '3'\n",
        )
        .unwrap();
        let d: Value = client
            .call("milkflint.netquality", "history", &json!({}))
            .await
            .unwrap();
        assert_eq!(
            (d["days"].clone(), d["step"].clone()),
            (json!(3), json!(120))
        );
        // kept after a restart: RAM's day files until the probe moves them,
        // then the storage's
        std::fs::write(
            root.path("/etc/config/milkflint"),
            "config logs 'logs'\n\toption persist_netquality '1'\n",
        )
        .unwrap();
        let hour = json!({"span": 3600, "step": 600});
        let kept: Value = client
            .call("milkflint.netquality", "history", &hour)
            .await
            .unwrap();
        assert_eq!(kept["buckets"], got["buckets"]);
        std::fs::write(root.path(format!("{HISTORY}/{day}.jsonl")), "").unwrap();
        let moved: Value = client
            .call("milkflint.netquality", "history", &hour)
            .await
            .unwrap();
        assert_eq!(moved["buckets"], json!([]));
    }
}
