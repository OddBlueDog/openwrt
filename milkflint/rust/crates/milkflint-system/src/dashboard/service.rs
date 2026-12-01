//! The feature's handlers: the files they read and write.

use std::sync::Arc;

use milkflint_core::ucjson;
use milkflint_sys::{Clock, Root};
use milkflint_ubus::{Call, HandlerError, NO_ARGS, Object};
use serde_json::{Value, json};

use super::model;
use super::wire::{self, History, HistoryArgs, HomeReply, SaveReply, SetArgs};

/// The recorder's samples (features/dashboard's sensor-history).
pub const SENSORS: &str = "/tmp/milkflint/sensors.json";
/// Where Home's layout is kept (a conffile: upgrades and backups keep it).
pub const HOME_DIR: &str = "/etc/milkflint";
/// Home's layout.
pub const HOME_FILE: &str = "/etc/milkflint/home.json";

#[derive(Debug)]
struct State<C> {
    root: Root,
    clock: C,
}

fn history<C: Clock>(state: &State<C>, args: &HistoryArgs) -> History {
    let stored = state.root.read_json(SENSORS);
    let interval = stored
        .as_ref()
        .and_then(|s| s.get("interval"))
        .cloned()
        .unwrap_or(Value::Null);
    let samples = model::newer(
        stored.as_ref().and_then(|s| s.get("samples")),
        args.since.unwrap_or(0),
    );
    History {
        now: state.clock.unix_secs(),
        interval,
        samples,
    }
}

fn home_get<C>(state: &State<C>) -> HomeReply {
    let stored = state.root.read_json(HOME_FILE);
    // none saved, or a file that isn't what `set` writes: the theme's layout
    let widgets = stored
        .as_ref()
        .filter(|d| d.is_object())
        .and_then(|d| d.get("widgets"))
        .and_then(model::widgets);
    HomeReply { widgets }
}

fn home_set<C>(state: &State<C>, args: SetArgs) -> SaveReply {
    let Some(list) = args.widgets.filter(|w| !w.is_null()) else {
        let path = state.root.path(HOME_FILE);
        return match std::fs::remove_file(&path) {
            Ok(()) => SaveReply::Saved { saved: true },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => SaveReply::Saved { saved: true },
            Err(_) => SaveReply::Error { error: "write" },
        };
    };
    let Some(widgets) = model::widgets(&list) else {
        return SaveReply::Error { error: "widgets" };
    };
    let text = ucjson::to_string(&json!({ "widgets": widgets }));
    if text.len() > model::MAX_BYTES {
        return SaveReply::Error { error: "size" };
    }
    drop(std::fs::create_dir_all(state.root.path(HOME_DIR)));
    match state.root.write_atomic(HOME_FILE, text.as_bytes(), 0o644) {
        Ok(()) => SaveReply::Saved { saved: true },
        Err(_) => SaveReply::Error { error: "write" },
    }
}

/// The objects, reading under `root`, telling time by `clock`.
pub fn objects<C: Clock + 'static>(root: Root, clock: C) -> Vec<Object> {
    let state = Arc::new(State { root, clock });
    let (s1, s2, s3) = (Arc::clone(&state), Arc::clone(&state), state);
    vec![
        Object::new("milkflint.sensors").method("history", wire::HISTORY, move |_: Call, args| {
            std::future::ready(Ok::<_, HandlerError>(history(&s1, &args)))
        }),
        Object::new("milkflint.home")
            .method("get", NO_ARGS, move |_: Call, (): ()| {
                std::future::ready(Ok::<_, HandlerError>(home_get(&s2)))
            })
            .method("set", wire::SET, move |_: Call, args| {
                std::future::ready(Ok::<_, HandlerError>(home_set(&s3, args)))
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
    use milkflint_sys::FakeClock;
    use milkflint_ubus::Bus;
    use milkflint_ubus::testing::FakeUbusd;

    async fn setup() -> (tempfile::TempDir, Root, FakeUbusd, Bus, Bus) {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let fake = FakeUbusd::start().unwrap();
        let server = Bus::start_at(
            fake.path(),
            objects(root.clone(), FakeClock::new(1_700_000_000)),
        );
        server.connected(Duration::from_secs(5)).await.unwrap();
        let client = Bus::start_at(fake.path(), Vec::new());
        client.connected(Duration::from_secs(5)).await.unwrap();
        (dir, root, fake, server, client)
    }

    #[tokio::test]
    async fn history_filters_by_since() {
        let (_dir, root, _fake, _server, client) = setup().await;
        let none: Value = client
            .call("milkflint.sensors", "history", &json!({}))
            .await
            .unwrap();
        assert_eq!(
            none,
            json!({"now": 1_700_000_000, "interval": null, "samples": []})
        );
        std::fs::create_dir_all(root.path("/tmp/milkflint")).unwrap();
        std::fs::write(
            root.path(SENSORS),
            r#"{ "interval": 10, "samples": [ { "t": 100, "c": { "cpu": 50.0 } }, { "t": 110, "c": { } } ] }"#,
        )
        .unwrap();
        let some: Value = client
            .call("milkflint.sensors", "history", &json!({"since": 100}))
            .await
            .unwrap();
        assert_eq!(
            some,
            json!({"now": 1_700_000_000, "interval": 10, "samples": [{"t": 110, "c": {}}]})
        );
        let wide: Value = client
            .call(
                "milkflint.sensors",
                "history",
                &json!({"since": 5_000_000_000_i64}),
            )
            .await
            .unwrap();
        assert_eq!(wide["samples"], json!([]));
    }

    #[tokio::test]
    async fn home_layout_saved_read_and_removed() {
        let (_dir, root, _fake, _server, client) = setup().await;
        let empty: Value = client
            .call("milkflint.home", "get", &json!({}))
            .await
            .unwrap();
        assert_eq!(empty, json!({}));
        let layout = json!([{"id": "cpu", "size": {"w": 2, "h": 1}}]);
        let saved: Value = client
            .call("milkflint.home", "set", &json!({"widgets": layout}))
            .await
            .unwrap();
        assert_eq!(saved, json!({"saved": true}));
        assert_eq!(
            root.read(HOME_FILE).unwrap().unwrap(),
            r#"{ "widgets": [ { "id": "cpu", "size": { "w": 2, "h": 1 } } ] }"#
        );
        let got: Value = client
            .call("milkflint.home", "get", &json!({}))
            .await
            .unwrap();
        assert_eq!(got, json!({"widgets": layout}));
        let bad: Value = client
            .call("milkflint.home", "set", &json!({"widgets": [{"id": "X"}]}))
            .await
            .unwrap();
        assert_eq!(bad, json!({"error": "widgets"}));
        let removed: Value = client
            .call("milkflint.home", "set", &json!({}))
            .await
            .unwrap();
        assert_eq!(removed, json!({"saved": true}));
        assert_eq!(root.read(HOME_FILE).unwrap(), None);
    }

    #[tokio::test]
    async fn home_layout_too_big_for_its_file() {
        let (_dir, _root, _fake, _server, client) = setup().await;
        let id = "w".repeat(32);
        let list: Vec<Value> = (0..64)
            .map(|_| json!({"id": id, "size": {"w": 1, "h": 1}}))
            .collect();
        let r: Value = client
            .call("milkflint.home", "set", &json!({"widgets": list}))
            .await
            .unwrap();
        assert_eq!(r, json!({"error": "size"}));
    }

    #[tokio::test]
    async fn a_hand_edited_file_is_the_themes_layout() {
        let (_dir, root, _fake, _server, client) = setup().await;
        std::fs::create_dir_all(root.path(HOME_DIR)).unwrap();
        std::fs::write(root.path(HOME_FILE), "{ not json").unwrap();
        let got: Value = client
            .call("milkflint.home", "get", &json!({}))
            .await
            .unwrap();
        assert_eq!(got, json!({}));
    }
}
