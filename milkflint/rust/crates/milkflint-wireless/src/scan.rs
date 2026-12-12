//! Feature "wifi-scan": `milkflint.wifiscan`, a scan of nearby Wi-Fi
//! networks and what the last one found. Replaces `features/wifi-scan/`
//! (`rpcd.uc` and `bin/wifi-scan`).
//!
//! The scan runs in the background as `/usr/libexec/milkflint/wifi-scan
//! phy…` (this binary, [`scan_main`]): its radios leave their channel for
//! each of the others in turn (mac80211's software scan, as LuCI's Scan
//! button), so their devices hear nothing for a second or a few;
//! `NL80211_SCAN_FLAG_AP` lets a beaconing access point scan and `FLUSH`
//! empties the cache first, so only networks heard now are listed. It
//! writes [`STATE`], which `results` reads.
//!
//! One difference on purpose: the scan asks for any network (an empty
//! SSID). The plugin's nl80211 module sent its empty string with the NUL
//! after it, a one-byte SSID no network has, so no access point answered
//! the probes and only beacons were heard.

pub mod model;

use std::ffi::OsString;
use std::sync::Arc;
use std::time::{Duration, Instant};

use milkflint_core::{names, uc, ucjson};
use milkflint_sys::nl80211::{self, Nl80211, ScanEvent, ScanEvents};
use milkflint_sys::{Clock, Cmd, Root, Runner, SystemClock, SystemRunner};
use milkflint_ubus::{ArgType, HandlerError, Object, Policy};
use serde::Deserialize;
use serde_json::{Map, Value, json};

/// The last scan's state and results.
pub const STATE: &str = "/tmp/milkflint/wifi-scan.json";
/// A scan that hasn't finished by then died (it gives up after 30 s).
const STALE_S: f64 = 60.0;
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

/// ucode's `time() - v` for a JSON value (text read as a number; NaN for
/// none).
fn age(now: i64, started: Option<&Value>) -> f64 {
    #[allow(clippy::cast_precision_loss, reason = "ucode's own double arithmetic")]
    let now = now as f64;
    now - uc::plus(started).as_f64()
}

fn running(s: Option<&Value>, now: i64) -> bool {
    s.is_some_and(|s| {
        s.get("state").and_then(Value::as_str) == Some("running")
            && age(now, s.get("started")) < STALE_S
    })
}

#[derive(Debug)]
struct Scan<R, C> {
    root: Root,
    runner: R,
    clock: C,
}

impl<R: Runner, C: Clock> Scan<R, C> {
    fn now(&self) -> i64 {
        i64::try_from(self.clock.unix_secs()).unwrap_or(i64::MAX)
    }

    /// Scans these radios from their access points, all at once.
    fn start(&self, args: &StartArgs) -> Value {
        let Some(phys) = args
            .phys
            .as_ref()
            .and_then(Value::as_array)
            .filter(|p| !p.is_empty() && p.len() <= 8)
        else {
            return json!({ "error": "invalid phys" });
        };
        let mut names = Vec::with_capacity(phys.len());
        for p in phys {
            let name = p.as_str().filter(|n| names::is_phy(n));
            match name {
                Some(n)
                    if self
                        .root
                        .read_bytes(format!("/sys/class/ieee80211/{n}/index"))
                        .ok()
                        .flatten()
                        .is_some() =>
                {
                    if names.iter().any(|seen| seen == n) {
                        return json!({ "error": "invalid phys" });
                    }
                    names.push(n.to_owned());
                }
                _ => return json!({ "error": "invalid phy" }),
            }
        }
        let now = self.now();
        if running(self.root.read_json(STATE).as_ref(), now) {
            return json!({ "error": "busy" });
        }
        let state = json!({ "state": "running", "started": now, "phys": phys });
        if let Err(e) = self.root.write_json(STATE, &state, 0o644) {
            tracing::error!("couldn't write {STATE}: {e}");
            return json!({ "error": "couldn't save scan state" });
        }
        if let Err(e) = self.runner.start(Cmd::new(TOOL).args(&names)) {
            tracing::error!("couldn't start the scan: {e}");
            write_state(&self.root, &json!({ "state": "failed", "started": now }));
            return json!({ "error": "couldn't start the scan" });
        }
        json!({ "started": true })
    }

    /// The last scan (state none, running, done or failed) and the clock.
    fn results(&self) -> Result<Value, HandlerError> {
        let now = self.now();
        let mut s = self.root.read_json(STATE).unwrap_or(Value::Null);
        if s.is_null() {
            s = json!({ "state": "none" });
        }
        // the plugin set a property on what it read: an array took it and was
        // answered (no table: rpcd's "no data"); anything else threw
        if s.is_array() {
            return Err(milkflint_ubus::Status::NoData.into());
        }
        let stale =
            s.get("state").and_then(Value::as_str) == Some("running") && !running(Some(&s), now);
        let obj = s
            .as_object_mut()
            .ok_or_else(|| HandlerError::unknown("the scan's state isn't an object"))?;
        if stale {
            let _: Option<Value> = obj.insert("state".to_owned(), json!("failed"));
        }
        let _: Option<Value> = obj.insert("now".to_owned(), json!(now));
        Ok(s)
    }
}

fn write_state(root: &Root, state: &Value) {
    if let Err(e) = root.write_json(STATE, state, 0o644) {
        tracing::error!("couldn't write {STATE}: {e}");
    }
}

/// `milkflint.wifiscan`.
pub fn objects_with<R: Runner + 'static, C: Clock + 'static>(
    root: Root,
    runner: R,
    clock: C,
) -> Vec<Object> {
    let scan = Arc::new(Scan {
        root,
        runner,
        clock,
    });
    vec![
        Object::new("milkflint.wifiscan")
            .method_on(&scan, "start", START, |s, _, a: StartArgs| async move {
                Ok::<_, HandlerError>(s.start(&a))
            })
            .method_on(
                &scan,
                "results",
                milkflint_ubus::NO_ARGS,
                |s, _, ()| async move { s.results() },
            ),
    ]
}

/// The feature's objects, on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Root::system(), SystemRunner, SystemClock)
}

/// A radio being scanned from.
#[derive(Debug)]
struct Radio {
    phy: String,
    wiphy: Option<u32>,
    ifindex: Option<u32>,
    fields: Map<String, Value>,
    error: Option<String>,
    duration_ms: Option<u64>,
}

impl Radio {
    fn to_json(&self) -> Value {
        let mut m = self.fields.clone();
        let _: Option<Value> = m.insert("error".to_owned(), json!(self.error));
        if let Some(d) = self.duration_ms {
            let _: Option<Value> = m.insert("duration_ms".to_owned(), json!(d));
        }
        Value::Object(m)
    }
}

/// The radios named, each with its access point (where one runs).
fn radios(root: &Root, ifaces: &[nl80211::IfaceInfo], args: &[OsString]) -> Vec<Radio> {
    args.iter()
        .map(|arg| {
            let phy = arg.to_string_lossy().into_owned();
            let index = root
                .read(format!("/sys/class/ieee80211/{phy}/index"))
                .ok()
                .flatten();
            let index = index.as_deref().map_or("-1", uc::trim);
            let wiphy = uc::to_number(index)
                .as_i64()
                .and_then(|w| u32::try_from(w).ok());
            let ap = ifaces.iter().find(|i| {
                wiphy.is_some()
                    && i.wiphy == wiphy
                    && i.iftype == Some(nl80211::IFTYPE_AP)
                    && i.wiphy_freq.is_some_and(|f| f != 0)
            });
            let mut fields = Map::new();
            for (k, v) in [
                ("phy", json!(phy)),
                ("ifname", json!(ap.and_then(|i| i.ifname.clone()))),
                (
                    "band",
                    json!(ap.and_then(|i| i.wiphy_freq).and_then(model::band_of)),
                ),
                ("mhz", json!(ap.and_then(|i| i.wiphy_freq))),
                (
                    "width",
                    json!(ap.and_then(|i| model::chan_width(i.channel_width))),
                ),
                ("center", json!(ap.and_then(|i| i.center_freq1))),
            ] {
                let _: Option<Value> = fields.insert(k.to_owned(), v);
            }
            Radio {
                phy,
                wiphy,
                ifindex: ap.and_then(|i| i.ifindex),
                fields,
                error: ap.is_none().then(|| "no access point running".to_owned()),
                duration_ms: None,
            }
        })
        .collect()
}

/// A refused scan's error: `busy` for the kernel's `EBUSY`, which the page
/// explains (another scan, or a radar (DFS) channel the radio mustn't leave
/// while it listens for radar); the error's text otherwise.
fn trigger_error(e: &std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::ResourceBusy {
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
    mut trigger: impl FnMut(u32) -> std::io::Result<()>,
    mut next: impl FnMut(Duration) -> std::io::Result<Option<ScanEvent>>,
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
            Err(e) if e.kind() == std::io::ErrorKind::ResourceBusy => {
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
    mut dump: impl FnMut(u32) -> std::io::Result<Vec<nl80211::Bss>>,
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
            let key = n
                .get("bssid")
                .map_or_else(|| "null".to_owned(), |b| uc::template(Some(b)));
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
    let root = Root::system();
    let clock = SystemClock;
    let now = || i64::try_from(clock.unix_secs()).unwrap_or(i64::MAX);
    let started = now();
    let mut nl = Nl80211::new();
    let ifaces = nl.interfaces().unwrap_or_default();
    let own: Vec<String> = ifaces
        .iter()
        .filter(|i| i.iftype == Some(nl80211::IFTYPE_AP))
        .filter_map(|i| i.mac.map(nl80211::format_mac))
        .collect();
    let mut radios = radios(&root, &ifaces, args);
    // listen before triggering: a scan can end before a later listener would hear it
    match ScanEvents::open() {
        Ok(mut events) => {
            let flags = nl80211::SCAN_FLAG_AP | nl80211::SCAN_FLAG_FLUSH;
            scan_radios(
                &mut radios,
                |i| nl.trigger_scan(i, flags),
                |left| events.next(left),
            );
        }
        Err(e) => {
            tracing::error!("no scan events: {e}");
            let msg = nl80211::error_text(&e);
            for r in &mut radios {
                if r.error.is_none() {
                    r.error = Some(msg.clone());
                }
            }
        }
    }
    let networks = networks(&mut radios, &own, |index| nl.scan_results(index));
    let state = json!({
        "state": "done",
        "started": started,
        "finished": now(),
        "radios": radios.iter().map(Radio::to_json).collect::<Vec<_>>(),
        "networks": networks,
    });
    write_state(&root, &state);
    0
}

/// `milkflintd dev-wifi-scan-fixture BSS.json [own-mac…]`, a dev check.
///
/// The scanner's parser on networks written as JSON (`[{ frequency, bssid, signal_mbm,
/// capability, information_elements: [{ type, data (base64) }] }]`, as
/// exported from a test radio), with the
/// state the scanner would write on stdout.
pub fn fixture_main(args: &[OsString], out: &mut dyn std::io::Write) -> u8 {
    use milkflint_core::b64;
    use milkflint_sys::nl80211::{Bss, Ie, parse_mac};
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
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use super::*;
    use milkflint_sys::{FakeClock, FakeRunner};

    fn scan() -> (tempfile::TempDir, Scan<FakeRunner, FakeClock>, FakeRunner) {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        for p in ["phy0", "phy1"] {
            let f = root.path(format!("/sys/class/ieee80211/{p}/index"));
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "0\n").unwrap();
        }
        std::fs::create_dir_all(root.path("/tmp")).unwrap();
        let runner = FakeRunner::new();
        let clock = FakeClock::new(1000);
        (
            dir,
            Scan {
                root,
                runner: runner.clone(),
                clock,
            },
            runner,
        )
    }

    #[test]
    fn starting() {
        let (_dir, s, runner) = scan();
        let start = |v: Value| s.start(&StartArgs { phys: Some(v) });
        assert_eq!(start(json!([])), json!({ "error": "invalid phys" }));
        assert_eq!(
            start(json!(["phy0", "phy0"])),
            json!({ "error": "invalid phys" })
        );
        assert_eq!(
            start(json!(vec!["phy0"; 9])),
            json!({ "error": "invalid phys" })
        );
        assert_eq!(start(json!(["phy9"])), json!({ "error": "invalid phy" }));
        assert_eq!(
            start(json!(["phy0; reboot"])),
            json!({ "error": "invalid phy" })
        );
        assert_eq!(start(json!([0])), json!({ "error": "invalid phy" }));
        assert_eq!(
            s.start(&StartArgs::default()),
            json!({ "error": "invalid phys" })
        );
        assert_eq!(start(json!(["phy0", "phy1"])), json!({ "started": true }));
        let seen: Vec<String> = runner.seen().iter().map(Cmd::display).collect();
        assert_eq!(seen, ["/usr/libexec/milkflint/wifi-scan phy0 phy1"]);
        assert_eq!(start(json!(["phy0"])), json!({ "error": "busy" }));
        assert_eq!(
            s.results().unwrap(),
            json!({ "state": "running", "started": 1000, "phys": ["phy0", "phy1"], "now": 1000 })
        );
    }

    #[test]
    fn stale_and_odd_states() {
        let (_dir, s, _) = scan();
        std::fs::create_dir_all(s.root.path("/tmp/milkflint")).unwrap();
        assert_eq!(
            s.results().unwrap(),
            json!({ "state": "none", "now": 1000 })
        );
        s.root
            .write_atomic(STATE, br#"{"state":"running","started":"900"}"#, 0o644)
            .unwrap();
        assert_eq!(
            s.results().unwrap(),
            json!({ "state": "failed", "started": "900", "now": 1000 })
        );
        s.root
            .write_atomic(STATE, br#"{"state":"running","started":"950"}"#, 0o644)
            .unwrap();
        assert_eq!(s.results().unwrap()["state"], "running");
        s.root.write_atomic(STATE, b"[1]", 0o644).unwrap();
        assert!(s.results().is_err());
        s.root.write_atomic(STATE, b"not json", 0o644).unwrap();
        assert_eq!(
            s.results().unwrap(),
            json!({ "state": "none", "now": 1000 })
        );
    }

    fn radio(index: u32) -> Radio {
        Radio {
            phy: format!("phy{index}"),
            wiphy: Some(index),
            ifindex: Some(index),
            fields: Map::new(),
            error: None,
            duration_ms: None,
        }
    }

    #[test]
    fn an_old_scan_completion_can_only_start_the_retry() {
        let mut radios = [radio(1), radio(2), radio(3)];
        let mut calls = Vec::new();
        let mut events = [
            ScanEvent::Done(Some(2)),
            ScanEvent::Aborted(Some(1)),
            ScanEvent::Done(Some(1)),
        ]
        .into_iter();
        scan_radios(
            &mut radios,
            |i| {
                calls.push(i);
                match i {
                    1 if calls.len() == 1 => Err(std::io::ErrorKind::ResourceBusy.into()),
                    3 => Err(std::io::ErrorKind::InvalidInput.into()),
                    _ => Ok(()),
                }
            },
            |_| Ok(events.next()),
        );
        assert_eq!(calls, [1, 2, 3, 1]);
        assert_eq!(events.len(), 0);
        assert!(radios[0].duration_ms.is_some() && radios[0].error.is_none());
        assert!(radios[1].duration_ms.is_some() && radios[1].error.is_none());
        assert!(radios[2].error.is_some());
    }

    #[test]
    fn failed_scans_do_not_read_the_cache_and_failed_dumps_are_visible() {
        let mut radios = [radio(1), radio(2), radio(3), radio(4)];
        let mut events = [ScanEvent::Done(Some(2)), ScanEvent::Aborted(Some(3))].into_iter();
        scan_radios(
            &mut radios,
            |i| {
                if i == 1 {
                    Err(std::io::ErrorKind::ResourceBusy.into())
                } else {
                    Ok(())
                }
            },
            |_| Ok(events.next()),
        );
        let mut calls = Vec::new();
        let found = networks(&mut radios, &[], |i| {
            calls.push(i);
            Err(std::io::Error::other("dump failed"))
        });
        assert_eq!(found.len(), 0);
        assert_eq!(calls, [2]);
        assert_eq!(radios[0].error.as_deref(), Some("busy"));
        assert_eq!(radios[1].error.as_deref(), Some("dump failed"));
        assert_eq!(radios[2].error.as_deref(), Some("scan aborted"));
        assert_eq!(radios[3].error.as_deref(), Some("no answer in time"));
    }

    #[test]
    fn failed_launch_allows_immediate_retry() {
        let (_dir, mut s, _) = scan();
        let args = StartArgs {
            phys: Some(json!(["phy0"])),
        };
        s.runner = FakeRunner::new().fail_start(std::io::ErrorKind::NotFound);
        assert!(s.start(&args).get("error").is_some());
        assert_eq!(s.results().unwrap()["state"], "failed");
        s.runner = FakeRunner::new();
        assert_eq!(s.start(&args)["started"], true);
    }

    #[test]
    fn unrecordable_scans_do_not_launch() {
        let (_dir, s, runner) = scan();
        std::fs::write(s.root.path("/tmp/milkflint"), "blocked").unwrap();
        let reply = s.start(&StartArgs {
            phys: Some(json!(["phy0"])),
        });
        assert!(reply.get("error").is_some());
        assert_eq!(runner.seen().len(), 0);
    }

    #[test]
    fn a_busy_radio_is_named_for_the_page() {
        // EBUSY: another scan, or a radar channel the radio mustn't leave
        assert_eq!(
            trigger_error(&std::io::Error::from_raw_os_error(16)),
            "busy"
        );
        // anything else keeps the kernel's words, without "(os error N)"
        assert_eq!(
            trigger_error(&std::io::Error::from_raw_os_error(19)),
            nl80211::error_text(&std::io::Error::from_raw_os_error(19))
        );
        assert!(!trigger_error(&std::io::Error::from_raw_os_error(19)).contains("os error"));
    }
}
