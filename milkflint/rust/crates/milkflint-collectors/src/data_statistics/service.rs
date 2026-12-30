//! The feature's handlers: nlbwmon's tables and the history's files.

use std::sync::Arc;
use std::time::Duration;

use milkflint_sys::uci::Uci;
use milkflint_sys::{Cmd, Host, Root, Runner};
use milkflint_ubus::{HandlerError, NO_ARGS, Object, Status};
use serde_json::{Value, json};

use super::model;
use super::wire::{self, History, HistoryArgs, Periods, UsageArgs};

/// nlbwmon's client.
pub const NLBW: &str = "/usr/sbin/nlbw";
/// What nlbw may write before it's cut off: past a ubus message.
const NLBW_MAX: usize = 8 << 20;
/// How long it may take: less than the call's own deadline.
const NLBW_TIMEOUT: Duration = Duration::from_secs(25);

/// Whether milkflint.datastats says Data usage is on (anything but `'0'`)
/// and, with `history`, the 24-hour history too (`'1'`); `None` when the
/// settings can't be read.
pub fn switches(root: &Root) -> Option<(bool, bool)> {
    let p = Uci::new(root.clone()).load("milkflint").ok()?;
    let get = |o: &str| p.as_ref().and_then(|p| p.get_str("datastats", o));
    Some((get("enabled") != Some("0"), get("history") == Some("1")))
}

/// [`switches`] for the page: as with none set while they can't be read.
fn shown(root: &Root) -> (bool, bool) {
    switches(root).unwrap_or((true, false))
}

/// nlbw's output, empty when it couldn't be run.
async fn nlbw<R: Runner>(host: &Host<R>, args: &[&str]) -> String {
    let cmd = Cmd::new(NLBW)
        .args(args.iter().copied())
        .timeout(NLBW_TIMEOUT)
        .max_stdout(NLBW_MAX);
    let out = host.run(cmd).await;
    out.map_or_else(String::new, |o| o.stdout_text())
}

async fn periods<R: Runner>(host: &Host<R>) -> Periods {
    let (enabled, _) = shown(&host.root);
    if !host.root.is_executable(NLBW) {
        return Periods {
            installed: false,
            enabled,
            periods: Vec::new(),
        };
    }
    let out = nlbw(host, &["-c", "list"]).await;
    Periods {
        installed: true,
        enabled,
        periods: model::periods(&out),
    }
}

/// The hour files in `dir` that are read at `now`: their names and text, in
/// the folder's own order, as ucode's `lsdir()` gives it.
fn hour_files(root: &Root, dir: &str, now: i64) -> Vec<(String, String)> {
    let Ok(entries) = std::fs::read_dir(root.path(dir)) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|f| model::hour_start(f).is_some() && !model::expired(f, now, false))
        .map(|f| {
            // (a power cut can leave any bytes at the end of a file)
            let text = root.read_lossy(format!("{dir}/{f}")).unwrap_or_default();
            (f, text)
        })
        .collect()
}

fn history<R>(host: &Host<R>, args: HistoryArgs) -> History {
    let (enabled, on) = shown(&host.root);
    if !(enabled && on) {
        return History {
            on: false,
            since: Value::Null,
            windows: json!({}),
            series: Vec::new(),
        };
    }
    let now = host.now();
    let mac = args.mac.unwrap_or_default().to_ascii_lowercase();
    // what the sampler has yet to move first, so nothing is missed that it
    // moves just now
    let dir = model::history_dir(&host.root);
    let mut files = hour_files(&host.root, model::other_dir(dir), now);
    let here = hour_files(&host.root, dir, now);
    // one it has moved, and is about to delete: its lines are here already,
    // in front of the hour's others
    files.retain(|(f, text)| !here.iter().any(|(h, t)| h == f && t.starts_with(text)));
    files.extend(here);
    let lines: Vec<Value> = files
        .iter()
        .flat_map(|(_, text)| text.split('\n'))
        .filter(|l| !l.is_empty())
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    History {
        on: true,
        since: model::since(&lines, now).map_or(Value::Null, crate::ucode::int_json),
        windows: Value::Object(model::windows(&lines, now)),
        series: model::series(&lines, &mac, now),
    }
}

async fn usage<R: Runner>(host: &Host<R>, args: UsageArgs) -> Result<Value, HandlerError> {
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
    let out = nlbw(host, &a).await;
    match serde_json::from_str::<Value>(&out).unwrap_or(Value::Null) {
        Value::Null => Ok(json!({ "columns": [], "data": [] })),
        table @ Value::Object(_) => Ok(table),
        // a reply that isn't an object: rpcd's "no data"
        _ => Err(Status::NoData.into()),
    }
}

/// The feature's object, on this host.
pub fn objects_with<R: Runner + 'static>(host: Host<R>) -> Vec<Object> {
    let host = Arc::new(host);
    vec![
        Object::new("milkflint.traffic")
            .method_on(&host, "periods", NO_ARGS, |h, _, (): ()| async move {
                Ok::<_, HandlerError>(periods(&h).await)
            })
            .method_on(&host, "history", wire::HISTORY, |h, _, args| async move {
                Ok::<_, HandlerError>(history(&h, args))
            })
            .method_on(&host, "usage", wire::USAGE, |h, _, args| async move {
                usage(&h, args).await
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
        let host = Host::new(root.clone(), runner, FakeClock::new(NOW));
        let server = Bus::start_at(fake.path(), objects_with(host));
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
    async fn bytes_a_power_cut_left_hide_only_their_line() {
        let (_dir, root, _fake, _server, client) = setup(
            FakeRunner::new(),
            "config datastats 'datastats'\n\toption history '1'\n",
        )
        .await;
        // just switched on: nothing written yet
        let got: Value = client
            .call("milkflint.traffic", "history", &json!({}))
            .await
            .unwrap();
        assert_eq!(
            (&got["on"], &got["since"], &got["series"]),
            (&json!(true), &Value::Null, &json!([]))
        );
        std::fs::create_dir_all(root.path(model::DIR_RAM)).unwrap();
        let now = i64::try_from(NOW).unwrap();
        let mut text = format!(
            "{{\"t\":{},\"d\":{{\"aa:00:00:00:00:09\":[100,5]}}}}\n",
            now - 60
        )
        .into_bytes();
        text.extend_from_slice(b"{\"t\":\0\xff\n");
        std::fs::write(root.path(model::hour_file(model::DIR_RAM, now)), text).unwrap();
        let got: Value = client
            .call("milkflint.traffic", "history", &json!({}))
            .await
            .unwrap();
        assert_eq!(got["series"], json!([[now - 60, 100, 5]]));
    }

    /// The Logs page just had Data usage kept somewhere else: the sampler
    /// moves the files at its next look.
    #[tokio::test]
    async fn the_history_is_whole_while_its_files_move() {
        let (_dir, root, _fake, _server, client) = setup(
            FakeRunner::new(),
            "config datastats 'datastats'\n\toption history '1'\n",
        )
        .await;
        let now = i64::try_from(NOW).unwrap();
        let line = |ago: i64, down: i64| {
            let t = now - ago;
            format!("{{\"t\":{t},\"d\":{{\"aa:00:00:00:00:09\":[{down},0]}}}}\n")
        };
        let write = |dir: &str, ago: i64, text: &str| {
            std::fs::create_dir_all(root.path(dir)).unwrap();
            std::fs::write(root.path(model::hour_file(dir, now - ago)), text).unwrap();
        };
        let downs = async || {
            let got: Value = client
                .call("milkflint.traffic", "history", &json!({}))
                .await
                .unwrap();
            let series = got["series"].as_array().unwrap().clone();
            series.iter().map(|p| p[1].clone()).collect::<Vec<_>>()
        };
        for db in ["/etc/nlbwmon", "/var/lib/nlbwmon"] {
            let nlbwmon = format!("config nlbwmon\n\toption database_directory '{db}'\n");
            std::fs::write(root.path("/etc/config/nlbwmon"), nlbwmon).unwrap();
            let to = model::history_dir(&root);
            let from = model::other_dir(to);
            write(from, 7200, &line(7200, 1));
            write(from, 60, &line(60, 2));
            assert_eq!(downs().await, [1, 2], "none moved yet");
            // its own line of this hour, from before an earlier move
            write(to, 60, &line(30, 3));
            assert_eq!(downs().await, [1, 2, 3], "part of an hour in each");
            write(to, 60, &(line(60, 2) + &line(30, 3)));
            assert_eq!(downs().await, [1, 2, 3], "moved, not deleted yet");
            for dir in [from, to] {
                std::fs::remove_dir_all(root.path(dir)).unwrap();
            }
        }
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
