//! The recorder's loop: the files it reads and writes, the calls it makes.

use std::time::Duration;

use milkflint_core::ucjson;
use milkflint_sys::{Clock, Root};
use milkflint_ubus::Bus;
use serde_json::{Map, Value, json};
use tracing::warn;

use super::model::{self, INTERVAL, WIFI_EVERY};

/// Where the recorder keeps its files.
pub const DIR: &str = "/tmp/milkflint";
/// The last hour of samples, for `milkflint.sensors`.
pub const STATE: &str = "/tmp/milkflint/sensors.json";
/// The Wi-Fi radios' sensors, for `milkflint stats`.
pub const WIFI_TEMPS: &str = "/tmp/milkflint/wifi-temps.json";
/// Until when (epoch s) the logs keeper saw the Wi-Fi firmware in trouble.
pub const WIFI_QUIET: &str = "/tmp/milkflint/wifi-quiet";
/// How long `milkflint stats` may take: less than a sample's interval.
const STATS_TIMEOUT: Duration = Duration::from_secs(8);

/// The router's temperatures, named as Home names them.
async fn temperatures(bus: &Bus) -> Map<String, Value> {
    // no stats this time: an empty sample, as the ucode recorder wrote
    bus.call_with_timeout::<_, Value>("milkflint", "stats", &json!({}), STATS_TIMEOUT)
        .await
        .map_or_else(|_| Map::new(), |stats| model::temperatures(&stats))
}

/// Reads the Wi-Fi radios' hwmon sensors and writes them for `milkflint
/// stats`.
pub fn wifi_temps(root: &Root, now: u64) {
    let mut temps = Map::new();
    for hw in root.list("/sys/class/hwmon") {
        let base = format!("/sys/class/hwmon/{hw}");
        let real = root.real_path(format!("{base}/device")).unwrap_or_default();
        if !model::is_wifi_device(&real) {
            continue;
        }
        for f in root
            .list(&base)
            .into_iter()
            .filter(|f| model::is_temp_input(f))
        {
            if let Some(v) = model::reading(&root.read_or_empty(format!("{base}/{f}"))) {
                drop(temps.insert(format!("{hw}/{f}"), json!(v)));
            }
        }
    }
    let text = ucjson::to_string(&json!({ "t": now, "temps": temps }));
    if let Err(e) = root.write_atomic(WIFI_TEMPS, text.as_bytes(), 0o644) {
        warn!("{WIFI_TEMPS}: {e}");
    }
}

/// Runs until the process is stopped.
pub async fn run(root: &Root, clock: &impl Clock, bus: &Bus) {
    if let Err(e) = std::fs::create_dir_all(root.path(DIR)) {
        warn!("{DIR}: {e}");
    }
    // carry on from the last run (a restart of the service, not the router)
    let prev = root.read_json(STATE);
    let mut samples = model::carried(prev.as_ref());
    let mut wifi_read: Option<Duration> = None;
    loop {
        let started = clock.monotonic();
        let now = clock.unix_secs();
        let quiet = root
            .read(WIFI_QUIET)
            .ok()
            .flatten()
            .and_then(|t| model::leading_int(&t));
        let now_i = i64::try_from(now).unwrap_or(i64::MAX);
        let due = wifi_read
            .is_none_or(|prev_m| started.saturating_sub(prev_m) >= Duration::from_secs(WIFI_EVERY));
        if model::calm(quiet, now_i) && due {
            wifi_read = Some(started);
            wifi_temps(root, now);
        }
        // ucode's `{ t: time(), c: temperatures() }`: the time first
        let t = clock.unix_secs();
        let c = temperatures(bus).await;
        model::push_sample(&mut samples, t, c);
        let text = ucjson::to_string(&json!({ "interval": INTERVAL, "samples": samples }));
        if let Err(e) = root.write_atomic(STATE, text.as_bytes(), 0o644) {
            warn!("{STATE}: {e}");
        }
        let took = clock.monotonic().saturating_sub(started);
        tokio::time::sleep(Duration::from_secs(INTERVAL).saturating_sub(took)).await;
    }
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
    use milkflint_sys::SystemClock;
    use milkflint_ubus::testing::FakeUbusd;
    use milkflint_ubus::{Call, HandlerError, NO_ARGS, Object};

    #[allow(clippy::unused_async, reason = "handlers are async")]
    async fn stats(_: Call, (): ()) -> Result<Value, HandlerError> {
        Ok(json!({ "temperatures": [{ "name": "cpu", "celsius": 51.27 }] }))
    }

    #[tokio::test]
    async fn records_samples_and_the_radios() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        // a radio with a sensor, and a thermal zone that isn't one
        let radio = root.path("/sys/devices/platform/wifi/ieee80211/phy0");
        std::fs::create_dir_all(&radio).unwrap();
        std::fs::create_dir_all(root.path("/sys/class/hwmon/hwmon1")).unwrap();
        std::fs::write(root.path("/sys/class/hwmon/hwmon1/temp1_input"), "47000\n").unwrap();
        std::fs::write(root.path("/sys/class/hwmon/hwmon1/temp1_max"), "90000\n").unwrap();
        std::os::unix::fs::symlink(&radio, root.path("/sys/class/hwmon/hwmon1/device")).unwrap();
        std::fs::create_dir_all(root.path("/sys/class/hwmon/hwmon0")).unwrap();
        std::fs::write(root.path("/sys/class/hwmon/hwmon0/temp1_input"), "30000\n").unwrap();
        // one sample left by the last run
        std::fs::create_dir_all(root.path(DIR)).unwrap();
        std::fs::write(
            root.path(STATE),
            r#"{ "interval": 10, "samples": [ { "t": 5, "c": { } } ] }"#,
        )
        .unwrap();

        let fake = FakeUbusd::start().unwrap();
        let server = Bus::start_at(
            fake.path(),
            vec![Object::new("milkflint").method("stats", NO_ARGS, stats)],
        );
        server.connected(Duration::from_secs(5)).await.unwrap();
        let bus = Bus::start_at(fake.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();

        let clock = SystemClock;
        let _ = tokio::time::timeout(Duration::from_millis(500), run(&root, &clock, &bus)).await;

        let state: Value = serde_json::from_str(&root.read(STATE).unwrap().unwrap()).unwrap();
        assert_eq!(state["interval"], 10);
        let samples = state["samples"].as_array().unwrap();
        assert_eq!(samples.len(), 2);
        assert_eq!(samples[1]["c"], json!({ "cpu": 51.3 }));
        let text = root.read(STATE).unwrap().unwrap();
        assert!(
            text.starts_with(r#"{ "interval": 10, "samples": [ { "t": 5, "c": { } }, { "t": "#),
            "{text}"
        );

        let wifi: Value = serde_json::from_str(&root.read(WIFI_TEMPS).unwrap().unwrap()).unwrap();
        assert_eq!(wifi["temps"], json!({ "hwmon1/temp1_input": 47000 }));
    }

    #[tokio::test]
    async fn leaves_the_firmware_alone_while_it_is_in_trouble() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path(DIR)).unwrap();
        let soon = SystemClock.unix_secs() + 120;
        std::fs::write(root.path(WIFI_QUIET), format!("{soon}\n")).unwrap();
        let fake = FakeUbusd::start().unwrap();
        let bus = Bus::start_at(fake.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();
        let _ =
            tokio::time::timeout(Duration::from_millis(300), run(&root, &SystemClock, &bus)).await;
        assert_eq!(root.read(WIFI_TEMPS).unwrap(), None);
        // and a sample without temperatures when stats can't be had
        let state: Value = serde_json::from_str(&root.read(STATE).unwrap().unwrap()).unwrap();
        assert_eq!(state["samples"][0]["c"], json!({}));
    }
}
