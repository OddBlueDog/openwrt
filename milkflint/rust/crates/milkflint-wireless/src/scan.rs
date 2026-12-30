//! Feature "wifi-scan": `milkflint.wifiscan`, a scan of nearby Wi-Fi
//! networks and what the last one found.
//!
//! The scan runs in the background as `/usr/libexec/milkflint/wifi-scan
//! phy…` (this binary, [`scan_main`]): its radios leave their channel for
//! each of the others in turn (mac80211's software scan, as LuCI's Scan
//! button), so their devices hear nothing for a second or a few;
//! `NL80211_SCAN_FLAG_AP` lets a beaconing access point scan and `FLUSH`
//! empties the cache first, so only networks heard now are listed. It
//! writes [`STATE`], which `results` reads.

pub mod model;

use std::ffi::OsString;
use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};

use milkflint_core::ucjson;
use milkflint_sys::nl80211::{self, Bss, IFTYPE_AP, IfaceInfo, Nl80211, ScanEvent, ScanEvents};
use milkflint_sys::{Cmd, Host, Root, Runner};
use milkflint_ubus::{ArgType, HandlerError, NO_ARGS, Object, Policy};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::phy::{self, Kernel};
use crate::{last_scan, reply, set};

/// The last scan's state and results.
pub const STATE: &str = "/tmp/milkflint/wifi-scan.json";
/// A scan that hasn't finished by then died (it gives up after 30 s).
const STALE_S: u64 = 60;
/// How long a scan may take.
const TIMEOUT: Duration = Duration::from_secs(30);
const TOOL: &str = "/usr/libexec/milkflint/wifi-scan";

/// `start`'s arguments: `{ phys: [] }`.
pub const START: &Policy = &[("phys", ArgType::Array)];

/// `start`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct StartArgs {
    /// The radios to scan from (`phy0`…).
    pub phys: Option<Value>,
}

fn is_running(s: &Map<String, Value>) -> bool {
    s.get("state").and_then(Value::as_str) == Some("running")
}

/// The state lives in /tmp for this boot. Use elapsed time to decide
/// when a scan is stale, even if NTP has since reset the wall clock.
fn running<R>(host: &Host<R>, s: &Map<String, Value>) -> bool {
    if !is_running(s) {
        return false;
    }
    if let Some(at) = s.get("started_mono").and_then(Value::as_u64) {
        return host
            .clock
            .monotonic()
            .as_secs()
            .checked_sub(at)
            .is_some_and(|age| age < STALE_S);
    }
    // A scan started by an older version has only the displayed time.
    s.get("started")
        .and_then(Value::as_i64)
        .is_some_and(|at| host.now().abs_diff(at) < STALE_S)
}

/// Scans these radios from their access points, all at once.
fn start(host: &Host<impl Runner>, args: &StartArgs) -> Result<Value, &'static str> {
    let root = &host.root;
    let phys = args.phys.as_ref().and_then(Value::as_array);
    let phys = phys.filter(|p| (1..=8).contains(&p.len()));
    let mut names: Vec<&str> = Vec::new();
    for phy in phys.ok_or("invalid phys")? {
        let phy = phy.as_str().filter(|p| phy::number(root, p).is_some());
        let phy = phy.ok_or("invalid phy")?;
        if names.contains(&phy) {
            return Err("invalid phys");
        }
        names.push(phy);
    }
    let now = host.now();
    if running(host, &last_scan(root, STATE)) {
        return Err("busy");
    }
    let state = json!({
        "state": "running", "started": now, "phys": names,
        "started_mono": host.clock.monotonic().as_secs(),
    });
    root.write_json(STATE, &state, 0o644).map_err(|e| {
        tracing::error!("couldn't write {STATE}: {e}");
        "couldn't save scan state"
    })?;
    if let Err(e) = host.runner.start(Cmd::new(TOOL).args(&names)) {
        tracing::error!("couldn't start the scan: {e}");
        let failed = json!({ "state": "failed", "started": now });
        drop(root.write_json(STATE, &failed, 0o644));
        return Err("couldn't start the scan");
    }
    Ok(json!({ "started": true }))
}

/// The last scan (state none, running, done or failed) and the clock.
fn results<R>(host: &Host<R>) -> Value {
    let now = host.now();
    let mut s = last_scan(&host.root, STATE);
    if is_running(&s) && !running(host, &s) {
        set(&mut s, "state", "failed");
    }
    drop(s.remove("started_mono"));
    set(&mut s, "now", now);
    Value::Object(s)
}

/// `milkflint.wifiscan`.
pub fn objects_with(host: Host<impl Runner + 'static>) -> Vec<Object> {
    let host = Arc::new(host);
    let ok = |v: Value| std::future::ready(Ok::<_, HandlerError>(v));
    vec![
        Object::new("milkflint.wifiscan")
            .method_on(&host, "start", START, move |h, _, a: StartArgs| {
                ok(reply(start(&h, &a)))
            })
            .method_on(&host, "results", NO_ARGS, move |h, _, ()| ok(results(&h))),
    ]
}

/// The feature's objects, on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Host::system())
}

/// A radio being scanned from: its access point's channel, and how it went.
#[derive(Debug, Default, Serialize)]
struct Radio {
    phy: String,
    ifname: Option<String>,
    band: Option<&'static str>,
    mhz: Option<u32>,
    width: Option<u32>,
    center: Option<u32>,
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_ms: Option<u64>,
    #[serde(skip)]
    wiphy: Option<u32>,
    #[serde(skip)]
    ifindex: Option<u32>,
}

/// The radios named, each with its access point (where one runs).
fn radios(root: &Root, ifaces: &[IfaceInfo], args: &[OsString]) -> Vec<Radio> {
    let radio = |arg: &OsString| {
        let phy = arg.to_string_lossy().into_owned();
        let wiphy = phy::number(root, &phy);
        let runs = |i: &&IfaceInfo| {
            wiphy.is_some()
                && i.wiphy == wiphy
                && i.iftype == Some(IFTYPE_AP)
                && i.wiphy_freq.is_some_and(|f| f != 0)
        };
        let Some(ap) = ifaces.iter().find(runs) else {
            return Radio {
                phy,
                error: Some("no access point running".to_owned()),
                ..Radio::default()
            };
        };
        Radio {
            phy,
            ifname: ap.ifname.clone(),
            band: ap.wiphy_freq.and_then(model::band_of),
            mhz: ap.wiphy_freq,
            width: model::chan_width(ap.channel_width),
            center: ap.center_freq1,
            wiphy,
            ifindex: ap.ifindex,
            ..Radio::default()
        }
    };
    args.iter().map(radio).collect()
}

/// A refused scan's error: `busy` for the kernel's `EBUSY`, which the page
/// explains (another scan, or a radar (DFS) channel the radio mustn't leave
/// while it listens for radar); the error's text otherwise.
fn trigger_error(e: &io::Error) -> String {
    if e.kind() == io::ErrorKind::ResourceBusy {
        "busy".to_owned()
    } else {
        nl80211::error_text(e)
    }
}

/// While busy, the next completion belongs to the scan already in
/// progress. Consume it before retrying, without blocking the other radios.
enum Attempt {
    Busy,
    Started(Instant),
}

fn scan_radios(
    radios: &mut [Radio],
    mut trigger: impl FnMut(u32) -> io::Result<()>,
    mut next: impl FnMut(Duration) -> io::Result<Option<ScanEvent>>,
) {
    let start = Instant::now();
    let retry_window = Duration::from_secs(1);
    let mut pending = Vec::new();
    for r in radios {
        let Some(index) = r.ifindex.filter(|_| r.error.is_none()) else {
            continue;
        };
        let at = Instant::now();
        match trigger(index) {
            Ok(()) => pending.push((r, index, Attempt::Started(at))),
            Err(e) if e.kind() == io::ErrorKind::ResourceBusy => {
                pending.push((r, index, Attempt::Busy));
            }
            Err(e) => r.error = Some(trigger_error(&e)),
        }
    }
    while !pending.is_empty() {
        let retry = pending.iter().any(|(_, _, a)| matches!(a, Attempt::Busy));
        let limit = if retry { retry_window } else { TIMEOUT };
        let left = limit.saturating_sub(start.elapsed());
        let event = if left.is_zero() { Ok(None) } else { next(left) };
        let (wiphy, aborted) = match event {
            Ok(Some(ScanEvent::Done(id))) => (id, false),
            Ok(Some(ScanEvent::Aborted(id))) => (id, true),
            Ok(None) if retry => {
                pending.retain_mut(|(r, _, a)| {
                    if matches!(a, Attempt::Busy) {
                        r.error = Some("busy".into());
                        return false;
                    }
                    true
                });
                continue;
            }
            Ok(None) => break,
            Err(e) => {
                for (r, _, _) in pending {
                    r.error = Some(nl80211::error_text(&e));
                }
                return;
            }
        };
        let Some(pos) = pending
            .iter()
            .position(|(r, _, _)| r.wiphy.is_some() && r.wiphy == wiphy)
        else {
            continue;
        };
        let (r, index, attempt) = pending.swap_remove(pos);
        match attempt {
            Attempt::Busy => {
                let at = Instant::now();
                match trigger(index) {
                    Ok(()) => pending.push((r, index, Attempt::Started(at))),
                    Err(e) => r.error = Some(trigger_error(&e)),
                }
            }
            Attempt::Started(at) => {
                if aborted {
                    r.error = Some("scan aborted".to_owned());
                }
                r.duration_ms = Some(u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX));
            }
        }
    }
    for (r, _, _) in pending {
        r.error = Some("no answer in time".to_owned());
    }
}

/// Read only completed scans. A failed trigger leaves an older cache in
/// the kernel. A failed dump is different from a quiet channel.
fn networks(
    radios: &mut [Radio],
    own: &[String],
    mut dump: impl FnMut(u32) -> io::Result<Vec<Bss>>,
) -> Vec<Value> {
    let mut found = Map::new();
    for r in radios {
        let Some(ifindex) = r
            .ifindex
            .filter(|_| r.error.is_none() && r.duration_ms.is_some())
        else {
            continue;
        };
        let results = match dump(ifindex) {
            Ok(results) => results,
            Err(e) => {
                r.error = Some(nl80211::error_text(&e));
                continue;
            }
        };
        for bss in results {
            let Some(n) = model::network(&bss, &r.phy) else {
                continue;
            };
            let bssid = n.get("bssid").and_then(Value::as_str);
            let key = bssid.unwrap_or_default().to_owned();
            if own.contains(&key) {
                continue;
            }
            let signal = |v: &Value| v.get("signal").and_then(Value::as_i64).unwrap_or(-200);
            if found.get(&key).is_none_or(|seen| signal(&n) > signal(seen)) {
                let _: Option<Value> = found.insert(key, n);
            }
        }
    }
    found.into_iter().map(|(_, n)| n).collect()
}

/// `wifi-scan phy0 phy1`: scans the radios and writes [`STATE`]. Always
/// succeeds (0): what went wrong is in the state, per radio.
pub fn scan_main(args: &[OsString]) -> u8 {
    // listen before triggering: a scan can end before a later listener would hear it
    let events = ScanEvents::open().map(|mut events| move |left| events.next(left));
    scan(&Host::system(), &mut Nl80211::new(), events, args);
    0
}

fn scan<R>(
    host: &Host<R>,
    nl: &mut impl Kernel,
    events: io::Result<impl FnMut(Duration) -> io::Result<Option<ScanEvent>>>,
    args: &[OsString],
) {
    let started = host.now();
    let ifaces = nl.interfaces().unwrap_or_default();
    let own: Vec<String> = ifaces
        .iter()
        .filter(|i| i.iftype == Some(IFTYPE_AP))
        .filter_map(|i| i.mac.map(nl80211::format_mac))
        .collect();
    let mut radios = radios(&host.root, &ifaces, args);
    match events {
        Ok(next) => {
            let flags = nl80211::SCAN_FLAG_AP | nl80211::SCAN_FLAG_FLUSH;
            scan_radios(&mut radios, |i| nl.trigger_scan(i, flags), next);
        }
        Err(e) => {
            tracing::error!("no scan events: {e}");
            for r in radios.iter_mut().filter(|r| r.error.is_none()) {
                r.error = Some(nl80211::error_text(&e));
            }
        }
    }
    let networks = networks(&mut radios, &own, |index| nl.scan_results(index));
    let state = json!({
        "state": "done",
        "started": started,
        "finished": host.now(),
        "radios": radios,
        "networks": networks,
    });
    if let Err(e) = host.root.write_json(STATE, &state, 0o644) {
        tracing::error!("couldn't write {STATE}: {e}");
    }
}

/// `milkflintd dev-wifi-scan-fixture BSS.json [own-mac…]`, a dev check.
///
/// The scanner's parser on networks written as JSON (`[{ frequency, bssid, signal_mbm,
/// capability, information_elements: [{ type, data (base64) }] }]`, as
/// exported from a test radio), with the
/// state the scanner would write on stdout.
pub fn fixture_main(args: &[OsString], out: &mut dyn io::Write) -> u8 {
    use milkflint_core::b64;
    use milkflint_sys::nl80211::{Ie, parse_mac};
    let Some((file, own)) = args.split_first() else {
        return 2;
    };
    let Some(list) = std::fs::read_to_string(file)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    else {
        return 1;
    };
    let num = |b: &Value, k: &str| b.get(k).and_then(Value::as_i64);
    let bsses: Vec<Bss> = list
        .as_array()
        .into_iter()
        .flatten()
        .map(|b| Bss {
            bssid: b.get("bssid").and_then(Value::as_str).and_then(parse_mac),
            frequency: num(b, "frequency").and_then(|f| u32::try_from(f).ok()),
            signal_mbm: num(b, "signal_mbm").and_then(|f| i32::try_from(f).ok()),
            capability: num(b, "capability").and_then(|f| u16::try_from(f).ok()),
            information_elements: b.get("information_elements").and_then(Value::as_array).map(
                |l| {
                    l.iter()
                        .filter_map(|e| {
                            Some(Ie {
                                kind: u8::try_from(e.get("type")?.as_u64()?).ok()?,
                                data: b64::decode(e.get("data")?.as_str()?)?,
                            })
                        })
                        .collect()
                },
            ),
            ..Bss::default()
        })
        .collect();
    let own: Vec<String> = own
        .iter()
        .map(|m| m.to_string_lossy().to_ascii_lowercase())
        .collect();
    let networks: Vec<Value> = bsses
        .iter()
        .filter_map(|b| model::network(b, "phy0"))
        .filter(|n| {
            n.get("bssid")
                .and_then(Value::as_str)
                .is_none_or(|m| !own.iter().any(|o| o == m))
        })
        .collect();
    let state = json!({ "state": "done", "networks": networks });
    let ok = writeln!(out, "{}", ucjson::to_string(&state)).is_ok();
    u8::from(!ok)
}

#[cfg(test)]
#[allow(
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use milkflint_sys::nl80211::Ie;
    use milkflint_sys::{FakeClock, FakeRunner};
    use milkflint_ubus::testing::Served;

    use super::*;
    use crate::phy::testing::{FakeRadio, access_point};

    const TOOL_RUN: &str = "/usr/libexec/milkflint/wifi-scan phy0 phy1";

    fn host<R: Runner>(runner: R) -> (tempfile::TempDir, Host<R>, FakeClock) {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        for (phy, index) in [("phy0", "0\n"), ("phy1", "1\n")] {
            root.mkdir_all(format!("/sys/class/ieee80211/{phy}"));
            let path = root.path(format!("/sys/class/ieee80211/{phy}/index"));
            std::fs::write(path, index).unwrap();
        }
        let clock = FakeClock::new(1000);
        (dir, Host::new(root, runner, clock.clone()), clock)
    }

    type Next = fn(Duration) -> io::Result<Option<ScanEvent>>;

    fn state(host: &Host<impl Runner>, text: &str) {
        host.root.mkdir_all("/tmp/milkflint");
        std::fs::write(host.root.path(STATE), text).unwrap();
    }

    fn args(phys: Value) -> StartArgs {
        StartArgs { phys: Some(phys) }
    }

    #[tokio::test]
    async fn starting() {
        let runner = FakeRunner::new();
        let (_dir, host, _) = host(runner.clone());
        let bus = Served::new(objects_with(host)).await.unwrap();
        let call = async |method: &str, args: Value| {
            let reply = bus.call("milkflint.wifiscan", method, args).await;
            reply.unwrap()
        };
        for (phys, error) in [
            (json!([]), "invalid phys"),
            (json!(["phy0", "phy0"]), "invalid phys"),
            (json!(vec!["phy0"; 9]), "invalid phys"),
            (json!(["phy9"]), "invalid phy"),
            (json!(["phy0; reboot"]), "invalid phy"),
            (json!([0]), "invalid phy"),
        ] {
            let reply = call("start", json!({ "phys": phys })).await;
            assert_eq!(reply, json!({ "error": error }), "{phys}");
        }
        let none = call("start", json!({})).await;
        assert_eq!(none, json!({ "error": "invalid phys" }));
        assert_eq!(
            call("results", json!({})).await,
            json!({ "state": "none", "now": 1000 })
        );
        let both = json!({ "phys": ["phy0", "phy1"] });
        assert_eq!(
            call("start", both.clone()).await,
            json!({ "started": true })
        );
        let seen: Vec<String> = runner.seen().iter().map(Cmd::display).collect();
        assert_eq!(seen, [TOOL_RUN]);
        assert_eq!(call("start", both).await, json!({ "error": "busy" }));
        assert_eq!(
            call("results", json!({})).await,
            json!({ "state": "running", "started": 1000, "phys": ["phy0", "phy1"], "now": 1000 })
        );
    }

    #[test]
    fn wall_clock_steps_neither_end_a_live_scan_nor_revive_a_dead_one() {
        let runner = FakeRunner::new();
        let (_dir, host, clock) = host(runner.clone());
        let phys = args(json!(["phy0"]));
        assert!(start(&host, &phys).is_ok());
        for now in [10_000, 25] {
            clock.set_wall(now);
            assert_eq!(results(&host)["state"], "running");
            assert_eq!(start(&host, &phys), Err("busy"));
        }
        assert_eq!(runner.seen().len(), 1);
        clock.advance(Duration::from_secs(60));
        clock.set_wall(1000);
        assert_eq!(results(&host)["state"], "failed");
        assert!(start(&host, &phys).is_ok());
    }

    #[test]
    fn a_scan_that_died_is_over_after_a_minute() {
        let (_dir, host, clock) = host(FakeRunner::new());
        assert!(start(&host, &args(json!(["phy0"]))).is_ok());
        clock.advance(Duration::from_secs(59));
        assert_eq!(results(&host)["state"], "running");
        clock.advance(Duration::from_secs(1));
        assert_eq!(results(&host)["state"], "failed");
        // the clock set back doesn't bring it back
        clock.set_wall(500);
        assert_eq!(results(&host)["state"], "failed");
        clock.set_wall(995);
        assert_eq!(results(&host)["state"], "failed");
        // A pending scan written before an upgrade only has wall time.
        state(&host, r#"{ "state": "running", "started": 1000 }"#);
        assert_eq!(results(&host)["state"], "running");
        for odd in ["[1]", "not json", "\"x\""] {
            state(&host, odd);
            assert_eq!(results(&host)["state"], "none", "{odd}");
        }
    }

    #[test]
    fn a_scan_that_cant_start_can_be_tried_again() {
        let runner = FakeRunner::new().fail_start(io::ErrorKind::NotFound);
        let (_dir, host, _) = host(runner);
        let phys = args(json!(["phy0"]));
        assert_eq!(start(&host, &phys), Err("couldn't start the scan"));
        assert_eq!(results(&host)["state"], "failed");
        let host = Host::new(host.root, FakeRunner::new(), FakeClock::new(1001));
        assert!(start(&host, &phys).is_ok());
    }

    #[test]
    fn a_scan_that_cant_be_recorded_isnt_started() {
        let runner = FakeRunner::new();
        let (_dir, host, _) = host(runner.clone());
        host.root.mkdir_all("/tmp");
        std::fs::write(host.root.path("/tmp/milkflint"), "in the way").unwrap();
        assert_eq!(
            start(&host, &args(json!(["phy0"]))),
            Err("couldn't save scan state")
        );
        assert_eq!(runner.seen().len(), 0);
        // nor does the scan itself fall over it
        scan(&host, &mut FakeRadio::new(), Ok(|_| Ok(None)), &[]);
    }

    fn bss(last: u8, signal_mbm: i32) -> Bss {
        Bss {
            bssid: Some([2, 0, 0, 0, 0, last]),
            frequency: Some(5180),
            signal_mbm: Some(signal_mbm),
            information_elements: Some(vec![Ie {
                kind: 0,
                data: b"Next door".to_vec(),
            }]),
            ..Bss::default()
        }
    }

    #[test]
    fn a_scan_from_its_radio_to_the_page() {
        let mut nl = FakeRadio::new();
        let (_dir, host, _) = host(nl.clone());
        let own = Bss {
            bssid: access_point().mac,
            ..bss(0, -1000)
        };
        let elsewhere = Bss {
            frequency: Some(60_000),
            ..bss(9, -1000)
        };
        // the strongest of a network's records counts
        nl.air().heard = vec![bss(1, -7000), bss(1, -5000), bss(1, -9000), own, elsewhere];
        let mut events = [
            Ok(Some(ScanEvent::Done(Some(0)))),
            Ok(Some(ScanEvent::Done(Some(1)))),
        ]
        .into_iter();
        let next = |_| events.next().unwrap();
        let phys = [OsString::from("phy1"), OsString::from("phy0")];
        scan(&host, &mut nl, Ok(next), &phys);
        assert_eq!(nl.air().asked, ["scan 7 6", "results 7"]);
        let mut s = results(&host);
        let took = s["radios"][0].as_object_mut().unwrap();
        assert!(took.remove("duration_ms").unwrap().is_u64());
        assert_eq!(
            s["radios"],
            json!([
                { "phy": "phy1", "ifname": "phy1-ap0", "band": "5g", "mhz": 5180, "width": 80, "center": 5210, "error": null },
                { "phy": "phy0", "ifname": null, "band": null, "mhz": null, "width": null, "center": null,
                  "error": "no access point running" }
            ])
        );
        let networks = s["networks"].as_array().unwrap();
        assert_eq!(networks.len(), 1);
        assert_eq!(networks[0]["bssid"], "02:00:00:00:00:01");
        assert_eq!(networks[0]["ssid"], "Next door");
        assert_eq!(networks[0]["signal"], -50);
        assert_eq!(
            (&s["state"], &s["finished"]),
            (&json!("done"), &json!(1000))
        );

        // without the kernel's events there's no scan to wait for
        let deaf: io::Result<Next> = Err(io::Error::from_raw_os_error(2));
        scan(&host, &mut nl, deaf, &phys);
        let s = results(&host);
        assert_eq!(s["radios"][0]["error"], "No such file or directory");
        assert_eq!(s["radios"][1]["error"], "no access point running");
        assert_eq!(nl.air().asked.len(), 2);
    }

    fn radio(index: u32) -> Radio {
        Radio {
            phy: format!("phy{index}"),
            wiphy: Some(index),
            ifindex: Some(index),
            ..Radio::default()
        }
    }

    fn busy() -> io::Error {
        io::ErrorKind::ResourceBusy.into()
    }

    #[test]
    fn an_old_scan_completion_can_only_start_the_retry() {
        let mut radios = [radio(1), radio(2), radio(3), radio(4)];
        let mut calls = Vec::new();
        let mut events = [
            ScanEvent::Done(Some(2)),
            ScanEvent::Aborted(Some(1)),
            ScanEvent::Done(Some(4)),
            ScanEvent::Done(Some(1)),
        ]
        .into_iter();
        scan_radios(
            &mut radios,
            |i| {
                calls.push(i);
                match (i, calls.len()) {
                    // 4 is busy twice: another program scans from it
                    (1, 1) | (4, _) => Err(busy()),
                    (3, _) => Err(io::ErrorKind::InvalidInput.into()),
                    _ => Ok(()),
                }
            },
            |_| Ok(events.next()),
        );
        assert_eq!(calls, [1, 2, 3, 4, 1, 4]);
        assert_eq!(events.len(), 0);
        let done = |r: &Radio| r.duration_ms.is_some() && r.error.is_none();
        assert!(done(&radios[0]) && done(&radios[1]));
        // any other refusal is the answer, in its own words
        let refused = trigger_error(&io::ErrorKind::InvalidInput.into());
        assert_eq!(radios[2].error, Some(refused));
        assert_eq!(radios[3].error.as_deref(), Some("busy"));
    }

    #[test]
    fn failed_scans_do_not_read_the_cache_and_failed_dumps_are_visible() {
        let mut radios = [radio(1), radio(2), radio(3), radio(4)];
        let mut events = [ScanEvent::Done(Some(2)), ScanEvent::Aborted(Some(3))].into_iter();
        scan_radios(
            &mut radios,
            |i| if i == 1 { Err(busy()) } else { Ok(()) },
            |_| Ok(events.next()),
        );
        let mut calls = Vec::new();
        let found = networks(&mut radios, &[], |i| {
            calls.push(i);
            Err(io::Error::other("dump failed"))
        });
        assert_eq!(found.len(), 0);
        assert_eq!(calls, [2]);
        assert_eq!(radios[0].error.as_deref(), Some("busy"));
        assert_eq!(radios[1].error.as_deref(), Some("dump failed"));
        assert_eq!(radios[2].error.as_deref(), Some("scan aborted"));
        assert_eq!(radios[3].error.as_deref(), Some("no answer in time"));
    }

    #[test]
    fn a_lost_connection_ends_the_wait() {
        let mut radios = [radio(1), radio(2)];
        let lost = || io::Error::from_raw_os_error(105);
        scan_radios(&mut radios, |_| Ok(()), |_| Err(lost()));
        for r in radios {
            assert_eq!(r.error, Some(nl80211::error_text(&lost())));
        }
    }

    #[test]
    fn a_busy_radio_is_named_for_the_page() {
        // EBUSY: another scan, or a radar channel the radio mustn't leave
        assert_eq!(trigger_error(&io::Error::from_raw_os_error(16)), "busy");
        // anything else keeps the kernel's words, without "(os error N)"
        let gone = io::Error::from_raw_os_error(19);
        assert_eq!(trigger_error(&gone), nl80211::error_text(&gone));
        assert!(!trigger_error(&gone).contains("os error"));
    }

    #[test]
    fn a_kernel_without_wifi_is_said() {
        // off the router's own files, in the container the tests run in
        if std::env::var_os("MILKFLINT_LINUX").is_none() {
            return;
        }
        assert_eq!(scan_main(&["phy0".into()]), 0);
        let s = last_scan(&Root::system(), STATE);
        assert_eq!(s["radios"][0]["error"], "no access point running");
        assert_eq!(s["networks"], json!([]));
    }

    #[test]
    fn the_dev_check_reads_networks_from_a_file() {
        let run = |args: &[&str]| {
            let args: Vec<OsString> = args.iter().map(OsString::from).collect();
            let mut out = Vec::new();
            let code = fixture_main(&args, &mut out);
            (code, serde_json::from_slice(&out).unwrap_or(Value::Null))
        };
        assert_eq!(run(&[]), (2, Value::Null));
        assert_eq!(run(&["/nonexistent"]), (1, Value::Null));
        let data = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/");
        let (code, state) = run(&[&format!("{data}wifi-scan-bss.json"), "02:00:00:00:EE:00"]);
        let want = std::fs::read_to_string(format!("{data}wifi-scan-ucode.json")).unwrap();
        let want: Value = serde_json::from_str(&want).unwrap();
        assert_eq!((code, &state["networks"]), (0, &want["networks"]));
    }
}
