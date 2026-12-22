//! The feature's handlers: the files they read and write.

use std::sync::{Arc, Mutex};

use milkflint_core::ucjson;
use milkflint_sys::{Clock, Root};
use milkflint_ubus::{Call, HandlerError, NO_ARGS, Object};
use serde_json::{Value, json};

use super::metrics::{self, RingBuffer};
use super::model;
use super::wire::{
    self, History, HistoryArgs, HomeHistoryReply, HomeReply, LineSetArgs, LineSpeed, SaveReply,
    SetArgs,
};

/// The recorder's samples (features/dashboard's sensor-history).
pub const SENSORS: &str = "/tmp/milkflint/sensors.json";
/// Where Home's layout is kept (a conffile: upgrades and backups keep it).
pub const HOME_DIR: &str = "/etc/milkflint";
/// Home's layout.
pub const HOME_FILE: &str = "/etc/milkflint/home.json";
/// The internet line's speed, as typed on Home (a conffile too).
pub const LINE_FILE: &str = "/etc/milkflint/line.json";

#[derive(Debug)]
struct State<C> {
    root: Root,
    clock: Arc<C>,
    ring: Arc<Mutex<RingBuffer>>,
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

fn home_history<C: Clock>(state: &State<C>, args: &HistoryArgs) -> HomeHistoryReply {
    let since = args.since.unwrap_or(0);
    let (radios, samples) = state.ring.lock().map_or_else(
        |_| (Vec::new(), Vec::new()),
        |guard| {
            let radios = guard.radios().to_vec();
            let count = radios.len();
            let samples = guard
                .since(since)
                .into_iter()
                .map(|s| s.to_wire(count))
                .collect();
            (radios, samples)
        },
    );
    HomeHistoryReply {
        now: state.clock.unix_secs(),
        interval: metrics::INTERVAL_SECS,
        radios,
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

/// Removes a file `set` wrote; one that isn't there is as good.
fn forget<C>(state: &State<C>, file: &str) -> SaveReply {
    match std::fs::remove_file(state.root.path(file)) {
        Ok(()) => SaveReply::Saved { saved: true },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => SaveReply::Saved { saved: true },
        Err(_) => SaveReply::Error { error: "write" },
    }
}

/// Writes what `set` keeps, whole or not at all.
fn keep<C>(state: &State<C>, file: &str, text: &str) -> SaveReply {
    drop(std::fs::create_dir_all(state.root.path(HOME_DIR)));
    match state.root.write_atomic(file, text.as_bytes(), 0o644) {
        Ok(()) => SaveReply::Saved { saved: true },
        Err(_) => SaveReply::Error { error: "write" },
    }
}

fn home_set<C>(state: &State<C>, args: SetArgs) -> SaveReply {
    let Some(list) = args.widgets.filter(|w| !w.is_null()) else {
        return forget(state, HOME_FILE);
    };
    let Some(widgets) = model::widgets(&list) else {
        return SaveReply::Error { error: "widgets" };
    };
    let text = ucjson::to_string(&json!({ "widgets": widgets }));
    if text.len() > model::MAX_BYTES {
        return SaveReply::Error { error: "size" };
    }
    keep(state, HOME_FILE, &text)
}

fn line_get<C>(state: &State<C>) -> LineSpeed {
    // none typed, or a file that isn't what `set` writes: each way on its own
    let stored = state.root.read_json(LINE_FILE);
    let way = |name: &str| model::line_kbit(stored.as_ref().and_then(|s| s.get(name)));
    LineSpeed {
        down: way("down"),
        up: way("up"),
    }
}

fn line_set<C>(state: &State<C>, args: &LineSetArgs) -> SaveReply {
    let ways = [args.down, args.up];
    if ways
        .iter()
        .flatten()
        .any(|v| model::line_kbit(Some(&json!(v))).is_none())
    {
        return SaveReply::Error { error: "speed" };
    }
    let speed = LineSpeed {
        down: args.down,
        up: args.up,
    };
    if speed == LineSpeed::default() {
        return forget(state, LINE_FILE);
    }
    keep(state, LINE_FILE, &ucjson::to_string(&json!(speed)))
}

/// The objects, reading under `root`, telling time by `clock`, with an
/// explicit metrics ring (for tests) and optional background sampler.
pub fn objects_with_ring<C: Clock + 'static>(
    root: Root,
    clock: C,
    ring: Arc<Mutex<RingBuffer>>,
    spawn_sampler: bool,
) -> Vec<Object> {
    let clock = Arc::new(clock);
    if spawn_sampler && let Ok(handle) = tokio::runtime::Handle::try_current() {
        let _task = handle.spawn(metrics::run_loop(
            root.clone(),
            Arc::clone(&clock),
            Arc::clone(&ring),
        ));
    }
    let state = Arc::new(State { root, clock, ring });
    let (s1, s2, s3, s4, s5, s6) = (
        Arc::clone(&state),
        Arc::clone(&state),
        Arc::clone(&state),
        Arc::clone(&state),
        Arc::clone(&state),
        state,
    );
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
            })
            .method("history", wire::HISTORY, move |_: Call, args| {
                std::future::ready(Ok::<_, HandlerError>(home_history(&s4, &args)))
            }),
        Object::new("milkflint.line")
            .method("get", NO_ARGS, move |_: Call, (): ()| {
                std::future::ready(Ok::<_, HandlerError>(line_get(&s5)))
            })
            .method("set", wire::LINE_SET, move |_: Call, args| {
                std::future::ready(Ok::<_, HandlerError>(line_set(&s6, &args)))
            }),
    ]
}

/// The objects, reading under `root`, telling time by `clock`, starting the
/// 2-second in-RAM metrics sampler when a Tokio runtime is active.
pub fn objects<C: Clock + 'static>(root: Root, clock: C) -> Vec<Object> {
    objects_with_ring(root, clock, Arc::new(Mutex::new(RingBuffer::new())), true)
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
    async fn line_speed_saved_read_and_removed() {
        let (_dir, root, _fake, _server, client) = setup().await;
        let get = async || -> Value {
            client
                .call("milkflint.line", "get", &json!({}))
                .await
                .unwrap()
        };
        let set = async |args: Value| -> Value {
            client.call("milkflint.line", "set", &args).await.unwrap()
        };
        assert_eq!(get().await, json!({}));
        assert_eq!(
            set(json!({"down": 500_000, "up": 67_500})).await,
            json!({"saved": true})
        );
        assert_eq!(get().await, json!({"down": 500_000, "up": 67_500}));
        // one way on its own: the other isn't kept
        assert_eq!(set(json!({"up": 20_000})).await, json!({"saved": true}));
        assert_eq!(get().await, json!({"up": 20_000}));
        // a speed that can't be one changes nothing
        for bad in [
            json!({"down": 0}),
            json!({"down": -5, "up": 20_000}),
            json!({"down": 100_000_001}),
        ] {
            assert_eq!(set(bad).await, json!({"error": "speed"}));
        }
        assert_eq!(get().await, json!({"up": 20_000}));
        // it isn't Home's layout: resetting that leaves it
        let reset: Value = client
            .call("milkflint.home", "set", &json!({}))
            .await
            .unwrap();
        assert_eq!(reset, json!({"saved": true}));
        assert_eq!(get().await, json!({"up": 20_000}));
        // none either way: forgotten
        assert_eq!(set(json!({})).await, json!({"saved": true}));
        assert_eq!(root.read(LINE_FILE).unwrap(), None);
        assert_eq!(get().await, json!({}));
    }

    #[tokio::test]
    async fn line_speed_from_a_file_that_is_not_ours() {
        let (_dir, root, _fake, _server, client) = setup().await;
        std::fs::create_dir_all(root.path(HOME_DIR)).unwrap();
        for (text, says) in [
            ("{ not json", json!({})),
            ("[1, 2]", json!({})),
            (
                r#"{"down": "fast", "up": 20000, "x": 1}"#,
                json!({"up": 20_000}),
            ),
            (r#"{"down": 1e12, "up": 0}"#, json!({})),
        ] {
            std::fs::write(root.path(LINE_FILE), text).unwrap();
            let got: Value = client
                .call("milkflint.line", "get", &json!({}))
                .await
                .unwrap();
            assert_eq!(got, says, "{text}");
        }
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

    #[tokio::test]
    async fn home_history_returns_samples_since_over_ubus() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let ring = Arc::new(Mutex::new(RingBuffer::new()));
        {
            let mut guard = ring.lock().unwrap();
            guard.set_radios(&["phy0".to_owned(), "phy1".to_owned()]);
            guard.push(metrics::MetricSample {
                t: 1_700_000_000,
                cpu_bp: 1250,
                core_bp: [0, 1250, u16::MAX, 2500],
                mem_bp: 4500,
                wan_down: 500_000,
                wan_up: 100_000,
                wifi_down: 300_000,
                wifi_up: 50_000,
                radio_bps: [100_000, 250_000, u64::MAX, u64::MAX],
                devices: 6,
                wifi_clients: 5,
                conntrack: 200,
            });
            guard.push(metrics::MetricSample {
                t: 1_700_000_002,
                cpu_bp: 2500,
                core_bp: [1000, 2000, 3000, 4000],
                mem_bp: 4600,
                wan_down: 800_000,
                wan_up: 150_000,
                wifi_down: 600_000,
                wifi_up: 80_000,
                radio_bps: [220_000, 480_000, u64::MAX, u64::MAX],
                devices: 7,
                wifi_clients: 6,
                conntrack: 220,
            });
        }
        let fake = FakeUbusd::start().unwrap();
        let server = Bus::start_at(
            fake.path(),
            objects_with_ring(root, FakeClock::new(1_700_000_002), ring, false),
        );
        server.connected(Duration::from_secs(5)).await.unwrap();
        let client = Bus::start_at(fake.path(), Vec::new());
        client.connected(Duration::from_secs(5)).await.unwrap();

        let all: Value = client
            .call("milkflint.home", "history", &json!({}))
            .await
            .unwrap();
        assert_eq!(all["now"], 1_700_000_002);
        assert_eq!(all["interval"], 2);
        assert_eq!(all["radios"], json!(["phy0", "phy1"]));
        assert_eq!(all["samples"].as_array().unwrap().len(), 2);
        assert_eq!(all["samples"][0]["cpu"], 0.125);
        assert_eq!(all["samples"][0]["cores"], json!([0.0, 0.125, null, 0.25]));
        assert_eq!(all["samples"][0]["devices"], 6);

        let delta: Value = client
            .call(
                "milkflint.home",
                "history",
                &json!({"since": 1_700_000_000}),
            )
            .await
            .unwrap();
        assert_eq!(delta["samples"].as_array().unwrap().len(), 1);
        assert_eq!(delta["samples"][0]["t"], 1_700_000_002);
        assert_eq!(delta["samples"][0]["conntrack"], 220);
        assert_eq!(delta["samples"][0]["cores"], json!([0.1, 0.2, 0.3, 0.4]));
        assert_eq!(delta["samples"][0]["radios"], json!([220_000, 480_000]));
    }
}
