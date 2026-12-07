//! The feature's handlers: nlbwmon's tables and the history's files.

use std::sync::Arc;
use std::time::Duration;

use milkflint_sys::uci::Uci;
use milkflint_sys::{Clock, Cmd, Root, Runner};
use milkflint_ubus::{Call, HandlerError, NO_ARGS, Object, Status};
use serde_json::{Value, json};

use super::model;
use super::wire::{self, History, HistoryArgs, Periods, UsageArgs};

/// nlbwmon's client.
pub const NLBW: &str = "/usr/sbin/nlbw";
/// What nlbw may write before it's cut off: past a ubus message.
const NLBW_MAX: usize = 8 << 20;
/// How long it may take: less than the call's own deadline.
const NLBW_TIMEOUT: Duration = Duration::from_secs(25);

#[derive(Debug)]
struct State<R, C> {
    root: Root,
    runner: R,
    clock: C,
}

/// Whether milkflint.datastats says Data usage is on (anything but `'0'`)
/// and, with `history`, the 24-hour history too (`'1'`).
pub fn switches(root: &Root) -> (bool, bool) {
    let uci = Uci::new(root.clone());
    let p = uci.load("milkflint").ok().flatten();
    let get = |o: &str| p.as_ref().and_then(|p| p.get_str("datastats", o));
    (get("enabled") != Some("0"), get("history") == Some("1"))
}

impl<R: Runner, C: Clock> State<R, C> {
    /// nlbw's output, `None` when it couldn't be run.
    async fn nlbw(&self, args: &[&str]) -> Option<String> {
        let cmd = Cmd::new(NLBW)
            .args(args.iter().copied())
            .timeout(NLBW_TIMEOUT)
            .max_stdout(NLBW_MAX);
        self.runner.run(cmd).await.ok().map(|o| o.stdout_text())
    }
}

async fn periods<R: Runner, C: Clock>(state: Arc<State<R, C>>) -> Result<Periods, HandlerError> {
    let (enabled, _) = switches(&state.root);
    if !state.root.is_executable(NLBW) {
        return Ok(Periods {
            installed: false,
            enabled,
            periods: Vec::new(),
        });
    }
    let out = state.nlbw(&["-c", "list"]).await.unwrap_or_default();
    Ok(Periods {
        installed: true,
        enabled,
        periods: model::periods(&out),
    })
}

fn history<R: Runner, C: Clock>(state: &State<R, C>, args: HistoryArgs) -> History {
    let (enabled, on) = switches(&state.root);
    if !(enabled && on) {
        return History {
            on: false,
            since: Value::Null,
            windows: json!({}),
            series: Vec::new(),
        };
    }
    let now = i64::try_from(state.clock.unix_secs()).unwrap_or(i64::MAX);
    let mac = args.mac.unwrap_or_default().to_ascii_lowercase();
    let mut lines = Vec::new();
    // in the folder's own order, as ucode's lsdir() gives it
    let dir = model::history_dir(&state.root);
    let names: Vec<String> = std::fs::read_dir(state.root.path(dir)).map_or_else(
        |_| Vec::new(),
        |d| {
            d.filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        },
    );
    for f in names {
        if model::hour_start(&f).is_none() || model::expired(&f, now, false) {
            continue;
        }
        let text = state.root.read_or_empty(format!("{dir}/{f}"));
        lines.extend(
            text.split('\n')
                .filter(|l| !l.is_empty())
                .filter_map(|l| serde_json::from_str::<Value>(l).ok()),
        );
    }
    History {
        on: true,
        since: model::since(&lines, now).map_or(Value::Null, crate::ucode::int_json),
        windows: Value::Object(model::windows(&lines, now)),
        series: model::series(&lines, &mac, now),
    }
}

async fn usage<R: Runner, C: Clock>(
    state: Arc<State<R, C>>,
    args: UsageArgs,
) -> Result<Value, HandlerError> {
    let group = if args.group.as_deref() == Some("layer7") {
        "layer7"
    } else {
        "mac,ip"
    };
    let mut a = vec!["-c", "json", "-g", group, "-o", "-rx_bytes"];
    let period = args.period.unwrap_or_default();
    if model::is_period(&period) {
        a.extend(["-t", &period]);
    }
    let out = state.nlbw(&a).await.unwrap_or_default();
    match serde_json::from_str::<Value>(&out).unwrap_or(Value::Null) {
        Value::Null => Ok(json!({ "columns": [], "data": [] })),
        table @ Value::Object(_) => Ok(table),
        // a reply that isn't an object: rpcd's "no data"
        _ => Err(Status::NoData.into()),
    }
}

/// The objects, reading under `root`, running nlbw with `runner`, telling
/// time by `clock`.
pub fn objects<R: Runner + 'static, C: Clock + 'static>(
    root: Root,
    runner: R,
    clock: C,
) -> Vec<Object> {
    let state = Arc::new(State {
        root,
        runner,
        clock,
    });
    let (s1, s2, s3) = (Arc::clone(&state), Arc::clone(&state), state);
    vec![
        Object::new("milkflint.traffic")
            .method("periods", NO_ARGS, move |_: Call, (): ()| {
                periods(Arc::clone(&s1))
            })
            .method("history", wire::HISTORY, move |_: Call, args| {
                std::future::ready(Ok::<_, HandlerError>(history(&s2, args)))
            })
            .method("usage", wire::USAGE, move |_: Call, args| {
                usage(Arc::clone(&s3), args)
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
    use super::*;
    use milkflint_sys::{FakeClock, FakeRunner, Output};
    use milkflint_ubus::Bus;
    use milkflint_ubus::testing::FakeUbusd;

    const NOW: u64 = 1_800_000_000;

    async fn setup(
        runner: FakeRunner,
        config: &str,
    ) -> (tempfile::TempDir, Root, FakeUbusd, Bus, Bus) {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path("/etc/config")).unwrap();
        std::fs::write(root.path("/etc/config/milkflint"), config).unwrap();
        let fake = FakeUbusd::start().unwrap();
        let server = Bus::start_at(
            fake.path(),
            objects(root.clone(), runner, FakeClock::new(NOW)),
        );
        server.connected(Duration::from_secs(5)).await.unwrap();
        let client = Bus::start_at(fake.path(), Vec::new());
        client.connected(Duration::from_secs(5)).await.unwrap();
        (dir, root, fake, server, client)
    }

    #[tokio::test]
    async fn periods_need_nlbw() {
        let runner = FakeRunner::new().answer(
            "/usr/sbin/nlbw -c list",
            Output::ok("2026-10-01\n2026-11-01\nx\n"),
        );
        let (_dir, root, _fake, _server, client) = setup(
            runner,
            "config datastats 'datastats'\n\toption enabled '0'\n",
        )
        .await;
        let none: Value = client
            .call("milkflint.traffic", "periods", &json!({}))
            .await
            .unwrap();
        assert_eq!(
            none,
            json!({"installed": false, "enabled": false, "periods": []})
        );
        std::fs::create_dir_all(root.path("/usr/sbin")).unwrap();
        std::fs::write(root.path(NLBW), "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(
            root.path(NLBW),
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        let got: Value = client
            .call("milkflint.traffic", "periods", &json!({}))
            .await
            .unwrap();
        assert_eq!(
            got,
            json!({"installed": true, "enabled": false, "periods": ["2026-11-01", "2026-10-01"]})
        );
    }

    #[tokio::test]
    async fn usage_asks_nlbw() {
        let runner = FakeRunner::new()
            .answer(
                "/usr/sbin/nlbw -c json -g mac,ip -o -rx_bytes -t 2026-11-01",
                Output::ok(r#"{"columns":["mac","ip"],"data":[["aa:00:00:00:00:01",null]]}"#),
            )
            .answer(
                "/usr/sbin/nlbw -c json -g layer7 -o -rx_bytes",
                Output::ok("[1]"),
            )
            .answer(
                "/usr/sbin/nlbw -c json -g mac,ip -o -rx_bytes",
                Output::ok("not json"),
            );
        let (_dir, _root, _fake, _server, client) = setup(runner.clone(), "").await;
        let got: Value = client
            .call(
                "milkflint.traffic",
                "usage",
                &json!({"period": "2026-11-01", "group": "mac"}),
            )
            .await
            .unwrap();
        assert_eq!(
            got,
            json!({"columns": ["mac", "ip"], "data": [["aa:00:00:00:00:01", null]]})
        );
        let list: Result<Value, _> = client
            .call("milkflint.traffic", "usage", &json!({"group": "layer7"}))
            .await;
        assert_eq!(list, Err(Status::NoData));
        let bad: Value = client
            .call(
                "milkflint.traffic",
                "usage",
                &json!({"period": "2026-11-01; touch /tmp/x"}),
            )
            .await
            .unwrap();
        assert_eq!(bad, json!({"columns": [], "data": []}));
        assert_eq!(runner.seen().len(), 3);
    }

    #[tokio::test]
    async fn history_reads_the_hour_files() {
        let (_dir, root, _fake, _server, client) = setup(
            FakeRunner::new(),
            "config datastats 'datastats'\n\toption history '1'\n",
        )
        .await;
        std::fs::create_dir_all(root.path(model::DIR_RAM)).unwrap();
        let now = i64::try_from(NOW).unwrap();
        std::fs::write(
            root.path(model::hour_file(model::DIR_RAM, now)),
            format!("{{\"t\":{},\"d\":{{\"aa:00:00:00:00:09\":[100,5]}}}}\n{{\"t\":{},\"d\":{{\"aa:00:00:00:00:09\":[1,1],\"bb:00:00:00:00:01\":[2,2]}}}}\n{{\"t\":5,\"d\n", now - 60, now - 30),
        )
        .unwrap();
        std::fs::write(
            root.path(format!("{}/1970010100.jsonl", model::DIR_RAM)),
            "{\"t\":1,\"d\":{\"x\":[1,1]}}\n",
        )
        .unwrap();
        let got: Value = client
            .call(
                "milkflint.traffic",
                "history",
                &json!({"mac": "AA:00:00:00:00:09"}),
            )
            .await
            .unwrap();
        assert_eq!(got["on"], json!(true));
        assert_eq!(got["since"], json!(now - 60));
        assert_eq!(got["windows"]["aa:00:00:00:00:09"]["h1"], json!([101, 6]));
        assert_eq!(got["series"], json!([[now - 60, 100, 5], [now - 30, 1, 1]]));
        let all: Value = client
            .call("milkflint.traffic", "history", &json!({}))
            .await
            .unwrap();
        assert_eq!(all["series"], json!([[now - 60, 100, 5], [now - 30, 3, 3]]));
        std::fs::write(
            root.path("/etc/config/milkflint"),
            "config datastats 'datastats'\n\toption history '1'\n\toption enabled '0'\n",
        )
        .unwrap();
        let off: Value = client
            .call("milkflint.traffic", "history", &json!({}))
            .await
            .unwrap();
        assert_eq!(
            off,
            json!({"on": false, "since": null, "windows": {}, "series": []})
        );
    }
}
