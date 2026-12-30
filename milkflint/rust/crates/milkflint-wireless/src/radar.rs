//! Feature "radar-scan": `milkflint.radarscan`, a DFS radar scan of the 5
//! GHz radio's radar channels.
//!
//! Start, stop, its progress and results, and the chip's radar reports. The
//! scan itself is a program of its own ([`scan_main`],
//! `/usr/libexec/milkflint/radar-scan`): see `worker`.
//!
//! It is started directly, not through `start-stop-daemon -x`: that
//! matches by the program's file, and every feature here is the same
//! binary.

pub mod model;
mod worker;

use std::sync::Arc;

use milkflint_core::fs::FileLock;
use milkflint_sys::{Cmd, Host, Root, Runner};
use milkflint_ubus::{ArgType, HandlerError, NO_ARGS, Object, Policy};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::{last_scan, phy, reply, set};

pub use worker::{scan_main, watchdog_end_main};

const DIR: &str = "/tmp/milkflint";
/// The scan's state.
pub const STATE: &str = "/tmp/milkflint/radar-scan.json";
const STOP: &str = "/tmp/milkflint/radar-scan.stop";
const LOCK: &str = "/tmp/milkflint/radar-scan.lock";
const TOOL: &str = "/usr/libexec/milkflint/radar-scan";
/// When it was started by the steady clock, in the state only.
const STARTED_MONO: &str = "started_mono";

/// `start`'s arguments: `{ radio: 'radio', phy: 'phy', blocks: [], seconds: 60 }`.
pub const START: &Policy = &[
    ("radio", ArgType::String),
    ("phy", ArgType::String),
    ("blocks", ArgType::Array),
    ("seconds", ArgType::Int32),
];
/// `reports`' arguments: `{ phy: 'phy' }`.
pub const REPORTS: &Policy = &[("phy", ArgType::String)];

/// `start`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Args {
    /// The 5 GHz radio's uci section.
    pub radio: Option<String>,
    /// Its phy (`phy1`).
    pub phy: Option<String>,
    /// The blocks to listen on: `{ freq, width, center }`.
    pub blocks: Option<Value>,
    /// Seconds per block.
    pub seconds: Option<i64>,
}

/// `reports`' arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ReportsArgs {
    /// Its phy (`phy1`).
    pub phy: Option<String>,
}

/// The scan's process is there: its pid's command line names radar-scan.
fn alive(root: &Root, pid: Option<&Value>) -> bool {
    pid.and_then(Value::as_u64)
        .and_then(|p| root.read_lossy(format!("/proc/{p}/cmdline")))
        .is_some_and(|c| c.contains("radar-scan"))
}

/// The scan was started and hasn't written its pid yet: within 15 s, or it
/// never will. By the steady clock, as NTP may set the time meanwhile; a
/// scan asked of an older version has only the displayed time.
fn starting<R>(host: &Host<R>, s: &Map<String, Value>) -> bool {
    let since = |key: &str, now: i64| {
        let at = s.get(key).and_then(Value::as_i64)?;
        Some(now.saturating_sub(at))
    };
    is(s, "state", "starting")
        && !s.contains_key("pid")
        && since(STARTED_MONO, host.steady())
            .or_else(|| since("started", host.now()))
            .is_some_and(|age| (0..=15).contains(&age))
}

fn running<R>(host: &Host<R>, s: &Map<String, Value>) -> bool {
    starting(host, s)
        || (is(s, "state", "starting") || is(s, "state", "running"))
            && alive(&host.root, s.get("pid"))
}

fn is(m: &Map<String, Value>, key: &str, text: &str) -> bool {
    m.get(key).and_then(Value::as_str) == Some(text)
}

/// The chip's radar reports, oldest first; `None` when the driver doesn't
/// keep them.
fn chip_reports(root: &Root, phy: &str) -> Option<Vec<Value>> {
    let path = format!("/sys/kernel/debug/ieee80211/{phy}/mt76/rdd_reports");
    root.read_lossy(path).map(|t| model::parse_reports(&t))
}

/// A phy given by the page that is there.
fn checked<'a, R>(host: &Host<R>, phy: Option<&'a str>) -> Result<&'a str, &'static str> {
    phy.filter(|p| phy::number(&host.root, p).is_some())
        .ok_or("invalid phy")
}

fn seconds_in_all(blocks: usize, seconds: i64) -> i64 {
    i64::try_from(blocks)
        .unwrap_or(i64::MAX)
        .saturating_mul(seconds)
}

/// Listens on these blocks (`{ freq, width, center }`) of the 5 GHz
/// radio, `seconds` each, its network down meanwhile.
async fn start(host: &Host<impl Runner>, a: &Args) -> Result<Value, &'static str> {
    let wireless = host.uci("wireless");
    let band = |r: &str| wireless.as_ref()?.get_str(r, "band");
    let radio = a
        .radio
        .as_deref()
        .filter(|r| r.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .filter(|r| band(r) == Some("5g"))
        .ok_or("invalid radio")?;
    let phy = checked(host, a.phy.as_deref())?;
    let seconds = a
        .seconds
        .filter(|s| (model::MIN_S..=model::MAX_S).contains(s))
        .ok_or("invalid seconds")?;
    let asked = a
        .blocks
        .as_ref()
        .and_then(Value::as_array)
        .filter(|b| (1..=8).contains(&b.len()))
        .filter(|b| seconds_in_all(b.len(), seconds) <= model::MAX_TOTAL_S)
        .ok_or("invalid blocks")?;
    let channels = phy::iw(host, &["phy", phy, "channels"]).await;
    let radar: Vec<i64> = phy::radar_channels(&channels)
        .iter()
        .map(|c| c.channel)
        .collect();
    launch(host, radio, phy, seconds, model::blocks(asked, &radar)?)
}

fn launch(
    host: &Host<impl Runner>,
    radio: &str,
    phy: &str,
    seconds: i64,
    mut blocks: Vec<Value>,
) -> Result<Value, &'static str> {
    let root = &host.root;
    std::fs::create_dir_all(root.path(DIR)).map_err(|_| "couldn't create the scan directory")?;
    // The watchdog holds the same lock while removing the old monitor
    // interface and bringing the AP back.
    let _guard = FileLock::try_acquire(&root.path(LOCK))
        .map_err(|_| "couldn't lock the scan state")?
        .ok_or("busy")?;
    if running(host, &last_scan(root, STATE)) {
        return Err("busy");
    }
    root.remove(STOP);
    if root.exists(STOP) {
        return Err("couldn't clear the previous stop request");
    }
    for b in blocks.iter_mut().filter_map(Value::as_object_mut) {
        let _: Option<Value> = b.insert("status".to_owned(), json!("waiting"));
    }
    let total = seconds_in_all(blocks.len(), seconds);
    let run = format!(
        "{}-{}",
        std::process::id(),
        host.clock.monotonic().as_nanos()
    );
    let state = json!({
        "state": "starting", "started": host.now(), STARTED_MONO: host.steady(), "run": run, "radio": radio, "phy": phy,
        "seconds": seconds, "blocks": blocks,
    });
    root.write_json(STATE, &state, 0o644)
        .map_err(|_| "couldn't save the scan state")?;
    if let Err(e) = host.runner.start(Cmd::new(TOOL).arg(run)) {
        const ERROR: &str = "couldn't start the radar scan";
        tracing::error!("{ERROR}: {e}");
        let ended = json!({ "state": "done", "ended": host.now(), "error": ERROR });
        drop(root.write_json(STATE, &ended, 0o644));
        return Err(ERROR);
    }
    Ok(json!({ "started": true, "seconds": total }))
}

/// Ends the scan early: it stops listening within a second and brings
/// 5 GHz back.
fn stop<R>(host: &Host<R>) -> Value {
    // none to stop (it may have ended a moment ago): not an error
    if !running(host, &last_scan(&host.root, STATE)) {
        return json!({ "stopping": false });
    }
    if let Err(e) = std::fs::write(host.root.path(STOP), b"") {
        tracing::error!("couldn't ask the scan to stop: {e}");
        return json!({ "stopping": false, "error": "couldn't ask the scan to stop" });
    }
    json!({ "stopping": true })
}

/// The last scan, whether its process is alive, and the clock.
fn status<R>(host: &Host<R>) -> Value {
    let mut s = last_scan(&host.root, STATE);
    if is(&s, "state", "starting") && !s.contains_key("pid") && !starting(host, &s) {
        set(&mut s, "state", "done");
        set(&mut s, "error", "the radar scan did not start");
    }
    drop(s.remove(STARTED_MONO));
    let alive = alive(&host.root, s.get("pid"));
    set(&mut s, "alive", alive);
    set(&mut s, "now", host.now());
    Value::Object(s)
}

/// The chip's radar reports (the last 8, from scans and normal use);
/// `reports` null when the driver doesn't keep them.
fn reports<R>(host: &Host<R>, a: &ReportsArgs) -> Result<Value, &'static str> {
    let phy = checked(host, a.phy.as_deref())?;
    Ok(json!({ "reports": chip_reports(&host.root, phy), "now": host.now() }))
}

/// `milkflint.radarscan`.
pub fn objects_with(host: Host<impl Runner + 'static>) -> Vec<Object> {
    let host = Arc::new(host);
    let ok = |v: Value| std::future::ready(Ok::<_, HandlerError>(v));
    vec![
        Object::new("milkflint.radarscan")
            .method_on(&host, "start", START, |h, _, a: Args| async move {
                Ok::<_, HandlerError>(reply(start(&h, &a).await))
            })
            .method_on(&host, "stop", NO_ARGS, move |h, _, ()| ok(stop(&h)))
            .method_on(&host, "status", NO_ARGS, move |h, _, ()| ok(status(&h)))
            .method_on(&host, "reports", REPORTS, move |h, _, a: ReportsArgs| {
                ok(reply(reports(&h, &a)))
            }),
    ]
}

/// The feature's objects, on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Host::system())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use milkflint_sys::{FakeClock, FakeRunner, Output};
    use milkflint_ubus::testing::Served;

    use super::*;

    const CHANNELS: &str =
        "* 5260 MHz [52]\n DFS state: usable\n* 5280 MHz [56]\n DFS state: usable\n";

    fn host(runner: FakeRunner) -> (tempfile::TempDir, Host<FakeRunner>, FakeClock) {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        for d in [
            "/tmp",
            "/etc/config",
            "/sys/class/ieee80211/phy1",
            "/sys/kernel/debug/ieee80211/phy1/mt76",
        ] {
            root.mkdir_all(d);
        }
        let write = |path: &str, text: &str| std::fs::write(root.path(path), text).unwrap();
        write("/sys/class/ieee80211/phy1/index", "1\n");
        write(
            "/etc/config/wireless",
            "config wifi-device 'radio0'\n\toption band '2g'\nconfig wifi-device 'radio1'\n\toption band '5g'\n",
        );
        let clock = FakeClock::new(1000);
        (dir, Host::new(root, runner, clock.clone()), clock)
    }

    fn block() -> Value {
        json!({ "freq": 5260, "width": 40, "center": 5270 })
    }

    fn launched(host: &Host<FakeRunner>) -> Result<String, &'static str> {
        let _: Value = launch(host, "radio1", "phy1", 60, vec![block()])?;
        let s = last_scan(&host.root, STATE);
        Ok(s["run"].as_str().unwrap().to_owned())
    }

    #[tokio::test]
    async fn the_pages_calls() {
        let runner =
            FakeRunner::new().answer("/usr/sbin/iw phy phy1 channels", Output::ok(CHANNELS));
        let (_dir, host, _) = host(runner.clone());
        let reports = host
            .root
            .path("/sys/kernel/debug/ieee80211/phy1/mt76/rdd_reports");
        let bus = Served::new(objects_with(host)).await.unwrap();
        let call = async |method: &str, args: Value| {
            bus.call("milkflint.radarscan", method, args).await.unwrap()
        };
        let good = json!({ "radio": "radio1", "phy": "phy1", "blocks": [block()], "seconds": 60 });
        for (key, value, error) in [
            ("radio", json!("radio0"), "invalid radio"),
            ("radio", json!("radio-1"), "invalid radio"),
            ("phy", json!("phy0"), "invalid phy"),
            ("seconds", json!(9), "invalid seconds"),
            ("seconds", json!(3601), "invalid seconds"),
            ("blocks", json!([]), "invalid blocks"),
            ("blocks", json!(vec![block(); 9]), "invalid blocks"),
        ] {
            let mut args = good.clone();
            args[key] = value;
            assert_eq!(call("start", args).await, json!({ "error": error }));
        }
        // three blocks of an hour are too long
        let long = json!({ "radio": "radio1", "phy": "phy1", "blocks": vec![block(); 3], "seconds": 3600 });
        assert_eq!(
            call("start", long).await,
            json!({ "error": "invalid blocks" })
        );

        assert_eq!(
            call("status", json!({})).await,
            json!({ "state": "none", "alive": false, "now": 1000 })
        );
        assert_eq!(
            call("start", good.clone()).await,
            json!({ "started": true, "seconds": 60 })
        );
        let status = call("status", json!({})).await;
        let run = status["run"].as_str().unwrap();
        assert_eq!(
            runner.seen().last().map(Cmd::display),
            Some(format!("{TOOL} {run}"))
        );
        assert_eq!(
            status["blocks"],
            json!([{ "freq": 5260, "width": 40, "center": 5270, "channels": [52, 56], "status": "waiting" }])
        );
        assert_eq!(call("stop", json!({})).await, json!({ "stopping": true }));
        // iw says nothing now: no block is of radar channels
        assert_eq!(
            call("start", good).await,
            json!({ "error": "invalid block" })
        );

        let ask = json!({ "phy": "phy1" });
        assert_eq!(
            call("reports", ask.clone()).await,
            json!({ "reports": null, "now": 1000 })
        );
        std::fs::write(reports, "report 1 type 2\n").unwrap();
        assert_eq!(
            call("reports", ask).await["reports"],
            json!([{ "seq": 1, "pulses": [], "type": 2 }])
        );
        assert_eq!(
            call("reports", json!({})).await,
            json!({ "error": "invalid phy" })
        );
    }

    #[test]
    fn a_scan_that_doesnt_start_isnt_left_running() {
        let (_dir, h, clock) = host(FakeRunner::new());
        let broken = Host::new(
            h.root.clone(),
            FakeRunner::new().fail_start(std::io::ErrorKind::NotFound),
            clock.clone(),
        );
        assert_eq!(launched(&broken), Err("couldn't start the radar scan"));
        assert_eq!(status(&h)["state"], "done");
        // none to stop is no error for the page to show
        assert_eq!(stop(&h), json!({ "stopping": false }));
        // started, and it never wrote its pid
        assert!(launched(&h).is_ok());
        assert_eq!(launched(&h), Err("busy"));
        clock.advance(Duration::from_secs(16));
        let s = status(&h);
        assert_eq!(
            (&s["state"], &s["error"]),
            (&json!("done"), &json!("the radar scan did not start"))
        );
        assert!(launched(&h).is_ok());
    }

    #[test]
    fn setting_the_time_neither_ends_nor_keeps_a_scan_thats_starting() {
        let (_dir, h, clock) = host(FakeRunner::new());
        assert!(launched(&h).is_ok());
        for wall in [1_800_000_000, 5] {
            clock.set_wall(wall);
            let s = status(&h);
            assert_eq!(s["state"], "starting", "{wall}");
            assert_eq!(s.get(STARTED_MONO), None, "the page has no use for it");
            assert_eq!(launched(&h), Err("busy"), "{wall}");
        }
        clock.advance(Duration::from_secs(16));
        clock.set_wall(1000);
        assert_eq!(status(&h)["state"], "done");
        assert!(launched(&h).is_ok());
    }

    #[test]
    fn a_scan_an_older_version_started() {
        let (_dir, h, clock) = host(FakeRunner::new());
        let state = json!({ "state": "starting", "started": 1000, "run": "1-1" });
        h.root.write_json(STATE, &state, 0o644).unwrap();
        clock.advance(Duration::from_secs(15));
        assert_eq!(launched(&h), Err("busy"));
        clock.advance(Duration::from_secs(1));
        assert!(launched(&h).is_ok());
    }

    #[test]
    fn a_scan_runs_while_its_process_is_there() {
        let (_dir, h, _) = host(FakeRunner::new());
        h.root.mkdir_all("/proc/77");
        let cmdline = |text: &str| std::fs::write(h.root.path("/proc/77/cmdline"), text).unwrap();
        let state = json!({ "state": "running", "pid": 77 });
        h.root.write_json(STATE, &state, 0o644).unwrap();
        cmdline("/usr/libexec/milkflint/radar-scan\0run\0");
        assert_eq!(status(&h)["alive"], true);
        assert_eq!(launched(&h), Err("busy"));
        // another program has its number now
        cmdline("/bin/sh\0");
        assert_eq!(status(&h)["alive"], false);
        assert!(launched(&h).is_ok());
    }

    #[test]
    fn what_cant_be_written_is_said() {
        let (_dir, h, _) = host(FakeRunner::new());
        let dir = h.root.path(DIR);
        std::fs::write(&dir, "").unwrap();
        assert_eq!(launched(&h), Err("couldn't create the scan directory"));
        std::fs::remove_file(&dir).unwrap();
        h.root.mkdir_all(LOCK);
        assert_eq!(launched(&h), Err("couldn't lock the scan state"));
        std::fs::remove_dir(h.root.path(LOCK)).unwrap();
        h.root.mkdir_all(STATE);
        assert_eq!(launched(&h), Err("couldn't save the scan state"));
        std::fs::remove_dir(h.root.path(STATE)).unwrap();
        assert!(launched(&h).is_ok());
        // a stop that can't be left for the scan says so
        h.root.mkdir_all(STOP);
        assert_eq!(
            stop(&h),
            json!({ "stopping": false, "error": "couldn't ask the scan to stop" })
        );
        h.root.remove(STATE);
        assert_eq!(
            launched(&h),
            Err("couldn't clear the previous stop request")
        );
        assert_eq!(h.runner.seen().len(), 1);
    }

    #[test]
    fn the_watchdogs_lock_keeps_a_new_scan_out() {
        let (_dir, h, clock) = host(FakeRunner::new());
        let first = launched(&h).unwrap();
        h.root.remove(STATE);
        let lock = FileLock::acquire(&h.root.path(LOCK)).unwrap();
        assert_eq!(launched(&h), Err("busy"));
        drop(lock);
        clock.advance(Duration::from_millis(1));
        assert_ne!(launched(&h).unwrap(), first);
    }
}
