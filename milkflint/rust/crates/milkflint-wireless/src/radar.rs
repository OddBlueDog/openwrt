//! Feature "radar-scan": `milkflint.radarscan`, a DFS radar scan of the 5
//! GHz radio's radar channels.
//!
//! Start, stop, its progress and results, and the chip's radar reports.
//! Replaces `features/radar-scan/rpcd.uc` and `bin/radar-scan`.
//!
//! The scan ([`scan_main`], `/usr/libexec/milkflint/radar-scan`) only
//! listens: the radio's network goes down (`wifi down`) and a monitor
//! interface, which transmits nothing, is tuned to each block in turn; mt76
//! arms the chip's radar detector in monitor mode on radar channels, so
//! radar there is handled as in normal use. The kernel puts the block's
//! channels off limits for 30 minutes, which it watches for, and with the
//! MilkFlint driver the chip's reports say which pattern matched. Its
//! events go to the system log as `radar-scan` lines in hostapd's DFS
//! format, so radar-log keeps them. `bin/radar-scan-watchdog` (shell) brings
//! the network back if it dies or overruns; a stop request ends it within a
//! second.
//!
//! The scan is started directly, not through `start-stop-daemon -x`: that
//! matches by the program's file, and every feature here is the same
//! binary.

pub mod model;

use std::collections::HashMap;
use std::ffi::OsString;
use std::sync::Arc;
use std::time::{Duration, Instant};

use milkflint_core::{fs::FileLock, names, uc, ucjson};
use milkflint_sys::nl80211::{self, Nl80211};
use milkflint_sys::uci::Uci;
use milkflint_sys::{Clock, Cmd, Root, Runner, SystemClock, SystemRunner};
use milkflint_ubus::{ArgType, Bus, HandlerError, NO_ARGS, Object, Policy, Status};
use serde::Deserialize;
use serde_json::{Map, Value, json};

const DIR: &str = "/tmp/milkflint";
/// The scan's state.
pub const STATE: &str = "/tmp/milkflint/radar-scan.json";
const REQUEST: &str = "/tmp/milkflint/radar-scan-request.json";
const STOP: &str = "/tmp/milkflint/radar-scan.stop";
const LOCK: &str = "/tmp/milkflint/radar-scan.lock";
const TOOL: &str = "/usr/libexec/milkflint/radar-scan";
const WATCHDOG: &str = "/usr/libexec/milkflint/radar-scan-watchdog";
const IFNAME: &str = "radarscan0";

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

/// The scan's process is there: an integer pid whose command line names
/// radar-scan.
fn alive(root: &Root, pid: Option<&Value>) -> bool {
    pid.and_then(Value::as_i64)
        .filter(|&p| p > 0)
        .and_then(|p| root.read_bytes(format!("/proc/{p}/cmdline")).ok().flatten())
        .is_some_and(|c| c.windows(10).any(|w| w == b"radar-scan"))
}

fn running(root: &Root, s: Option<&Value>, now: i64) -> bool {
    s.is_some_and(|s| {
        let state = s.get("state").and_then(Value::as_str);
        if !matches!(state, Some("starting" | "running")) {
            return false;
        }
        if alive(root, s.get("pid")) {
            return true;
        }
        // Grace window between writing initial state and radar-scan recording its PID.
        state == Some("starting")
            && s.get("pid").is_none()
            && s.get("started").and_then(Value::as_i64).is_some_and(|at| {
                let age = now.saturating_sub(at);
                (0..=15).contains(&age)
            })
    })
}

fn valid_phy(root: &Root, p: Option<&str>) -> bool {
    p.is_some_and(|p| {
        names::is_phy(p)
            && root
                .read_bytes(format!("/sys/class/ieee80211/{p}/index"))
                .ok()
                .flatten()
                .is_some()
    })
}

fn write_json(root: &Root, path: &str, v: &Value) {
    std::fs::create_dir_all(root.path(DIR)).unwrap_or(());
    if let Err(e) = root.write_atomic(path, ucjson::to_string(v).as_bytes(), 0o644) {
        tracing::error!("couldn't write {path}: {e}");
    }
}

#[derive(Debug)]
struct Radar<R, C> {
    root: Root,
    runner: R,
    clock: C,
}

impl<R: Runner, C: Clock> Radar<R, C> {
    fn now(&self) -> i64 {
        i64::try_from(self.clock.unix_secs()).unwrap_or(i64::MAX)
    }

    async fn iw_channels(&self, phy: &str) -> String {
        let cmd = Cmd::new("/usr/sbin/iw")
            .args(["phy", phy, "channels"])
            .timeout(Duration::from_secs(10));
        self.runner
            .run(cmd)
            .await
            .map_or_else(|_| String::new(), |o| o.stdout_text())
    }

    /// Listens on these blocks (`{ freq, width, center }`) of the 5 GHz
    /// radio, `seconds` each, its network down meanwhile.
    async fn start(&self, a: &Args) -> Value {
        let radio = a
            .radio
            .as_deref()
            .filter(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
        let wireless = Uci::new(self.root.clone()).load("wireless").ok().flatten();
        let Some(radio) =
            radio.filter(|r| wireless.as_ref().and_then(|w| w.get_str(r, "band")) == Some("5g"))
        else {
            return json!({ "error": "invalid radio" });
        };
        if !valid_phy(&self.root, a.phy.as_deref()) {
            return json!({ "error": "invalid phy" });
        }
        let phy = a.phy.as_deref().unwrap_or_default();
        let Some(seconds) = a
            .seconds
            .filter(|s| (model::MIN_S..=model::MAX_S).contains(s))
        else {
            return json!({ "error": "invalid seconds" });
        };
        let asked = a.blocks.as_ref().and_then(Value::as_array);
        let Some(asked) = asked.filter(|b| {
            !b.is_empty()
                && b.len() <= 8
                && i64::try_from(b.len())
                    .unwrap_or(i64::MAX)
                    .saturating_mul(seconds)
                    <= model::MAX_TOTAL_S
        }) else {
            return json!({ "error": "invalid blocks" });
        };
        let dfs: HashMap<i64, String> = model::dfs_states(&self.iw_channels(phy).await, 0)
            .into_iter()
            .map(|(ch, (state, _))| (ch, state))
            .collect();
        let blocks = match model::blocks(asked, &dfs) {
            Ok(b) => b,
            Err(e) => return json!({ "error": e }),
        };
        self.launch(radio, phy, seconds, &blocks)
    }

    fn launch(&self, radio: &str, phy: &str, seconds: i64, blocks: &[Value]) -> Value {
        // The watchdog holds the same lock while removing the old monitor
        // interface and bringing the AP back.
        if std::fs::create_dir_all(self.root.path(DIR)).is_err() {
            return json!({ "error": "couldn't create the scan directory" });
        }
        let _guard = match FileLock::try_acquire(&self.root.path(LOCK)) {
            Ok(Some(guard)) => guard,
            Ok(None) => return json!({ "error": "busy" }),
            Err(_) => return json!({ "error": "couldn't lock the scan state" }),
        };
        if running(&self.root, self.root.read_json(STATE).as_ref(), self.now()) {
            return json!({ "error": "busy" });
        }
        if let Err(e) = std::fs::remove_file(self.root.path(STOP))
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return json!({ "error": "couldn't clear the previous stop request" });
        }
        let run = format!(
            "{}-{}",
            std::process::id(),
            self.clock.monotonic().as_nanos()
        );
        let request =
            json!({ "run": run, "radio": radio, "phy": phy, "seconds": seconds, "blocks": blocks });
        if self.root.write_json(REQUEST, &request, 0o644).is_err() {
            return json!({ "error": "couldn't save the scan request" });
        }
        let waiting: Vec<Value> = blocks
            .iter()
            .map(|b| with(b, "status", json!("waiting")))
            .collect();
        let state = json!({
            "state": "starting", "started": self.now(), "run": run, "radio": radio, "phy": phy, "seconds": seconds,
            "blocks": waiting,
        });
        if self.root.write_json(STATE, &state, 0o644).is_err() {
            return json!({ "error": "couldn't save the scan state" });
        }
        if let Err(e) = self.runner.start(Cmd::new(TOOL).arg(run)) {
            tracing::error!("couldn't start the radar scan: {e}");
            write_json(
                &self.root,
                STATE,
                &json!({"state":"done","ended":self.now(),
                "error":"couldn't start the radar scan"}),
            );
            return json!({ "error": "couldn't start the radar scan" });
        }
        let total = i64::try_from(blocks.len())
            .unwrap_or(0)
            .saturating_mul(seconds);
        json!({ "started": true, "seconds": total })
    }

    /// Ends the scan early: it stops listening within a second and brings
    /// 5 GHz back.
    fn stop(&self) -> Value {
        // none to stop (it may have ended a moment ago): not an error
        if !running(&self.root, self.root.read_json(STATE).as_ref(), self.now()) {
            return json!({ "stopping": false });
        }
        std::fs::create_dir_all(self.root.path(DIR)).unwrap_or(());
        if let Err(e) = std::fs::write(self.root.path(STOP), b"") {
            tracing::error!("couldn't ask the scan to stop: {e}");
            return json!({ "stopping": false, "error": "couldn't ask the scan to stop" });
        }
        json!({ "stopping": true })
    }

    /// The last scan, whether its process is alive, and the clock.
    fn status(&self) -> Result<Value, HandlerError> {
        let mut s = self.root.read_json(STATE).unwrap_or(Value::Null);
        if s.is_null() {
            s = json!({ "state": "none" });
        }
        // the plugin set properties on what it read: an array took them and
        // was answered (no table: rpcd's "no data"); anything else threw
        if s.is_array() {
            return Err(Status::NoData.into());
        }
        if s.get("state").and_then(Value::as_str) == Some("starting")
            && s.get("pid").is_none()
            && !running(&self.root, Some(&s), self.now())
        {
            s = with(&s, "state", json!("done"));
            s = with(&s, "error", json!("the radar scan did not start"));
        }
        let alive = alive(&self.root, s.get("pid"));
        let obj = s
            .as_object_mut()
            .ok_or_else(|| HandlerError::unknown("the scan's state isn't an object"))?;
        let _: Option<Value> = obj.insert("alive".to_owned(), json!(alive));
        let _: Option<Value> = obj.insert("now".to_owned(), json!(self.now()));
        Ok(s)
    }

    /// The chip's radar reports (the last 8, from scans and normal use);
    /// `reports` null when the driver doesn't keep them.
    fn reports(&self, a: &ReportsArgs) -> Value {
        if !valid_phy(&self.root, a.phy.as_deref()) {
            return json!({ "error": "invalid phy" });
        }
        let phy = a.phy.as_deref().unwrap_or_default();
        let text = self
            .root
            .read(format!(
                "/sys/kernel/debug/ieee80211/{phy}/mt76/rdd_reports"
            ))
            .ok()
            .flatten();
        json!({ "reports": text.map(|t| model::parse_reports(&t)), "now": self.now() })
    }
}

/// `v` (an object) with `key` set: an existing key keeps its place, a new
/// one goes last (as ucode's objects).
fn with(v: &Value, key: &str, val: Value) -> Value {
    let mut m = v.as_object().cloned().unwrap_or_default();
    let _: Option<Value> = m.insert(key.to_owned(), val);
    Value::Object(m)
}

/// `milkflint.radarscan`.
pub fn objects_with<R: Runner + 'static, C: Clock + 'static>(
    root: Root,
    runner: R,
    clock: C,
) -> Vec<Object> {
    let radar = Arc::new(Radar {
        root,
        runner,
        clock,
    });
    vec![
        Object::new("milkflint.radarscan")
            .method_on(&radar, "start", START, |r, _, a: Args| async move {
                Ok::<_, HandlerError>(r.start(&a).await)
            })
            .method_on(&radar, "stop", NO_ARGS, |r, _, ()| {
                std::future::ready(Ok::<_, HandlerError>(r.stop()))
            })
            .method_on(&radar, "status", NO_ARGS, |r, _, ()| {
                std::future::ready(r.status())
            })
            .method_on(&radar, "reports", REPORTS, |r, _, a: ReportsArgs| {
                std::future::ready(Ok::<_, HandlerError>(r.reports(&a)))
            }),
    ]
}

/// The feature's objects, on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Root::system(), SystemRunner, SystemClock)
}

/// The scan in progress: its state, saved after every change.
#[derive(Debug)]
struct Scanner {
    root: Root,
    runner: SystemRunner,
    nl: Nl80211,
    state: Map<String, Value>,
}

impl Scanner {
    fn now() -> i64 {
        i64::try_from(SystemClock.unix_secs()).unwrap_or(i64::MAX)
    }

    fn set(&mut self, key: &str, v: Value) {
        let _: Option<Value> = self.state.insert(key.to_owned(), v);
    }

    fn save(&self) {
        write_json(&self.root, STATE, &Value::Object(self.state.clone()));
    }

    /// A stop requested after launch belongs to us. Never take the radio
    /// down without a published owner and a running watchdog.
    fn prepare(&mut self, runner: &impl Runner, watchdog: Cmd) -> Option<u8> {
        let stopped = self.stop_asked();
        if stopped {
            self.set("stopped", json!(true));
        } else {
            let state = Value::Object(self.state.clone());
            if self.root.write_json(STATE, &state, 0o644).is_err() {
                return Some(1);
            }
            match runner.start(watchdog) {
                Ok(()) => return None,
                Err(e) => tracing::error!("couldn't start the watchdog: {e}"),
            }
            self.set(
                "error",
                json!("couldn't start the watchdog, Wi-Fi was left on"),
            );
        }
        self.set("state", json!("done"));
        self.set("ended", json!(Self::now()));
        self.save();
        Some(u8::from(!stopped))
    }

    async fn run(&self, program: &str, args: &[&str]) -> bool {
        let cmd = Cmd::new(program)
            .args(args)
            .timeout(Duration::from_secs(60));
        self.runner.run(cmd).await.is_ok_and(|out| out.success())
    }

    async fn log(&self, msg: &str) {
        let _ = self
            .run("/usr/bin/logger", &["-t", "radar-scan", msg])
            .await;
    }

    fn stop_asked(&self) -> bool {
        self.root.exists(STOP)
    }

    fn ifindex(&self, name: &str) -> Option<u32> {
        self.root
            .read_line(format!("/sys/class/net/{name}/ifindex"))
            .and_then(|i| i.parse().ok())
    }

    fn phy_there(&self, phy: &str) -> bool {
        self.root
            .read_bytes(format!("/sys/class/ieee80211/{phy}/index"))
            .ok()
            .flatten()
            .is_some()
    }

    async fn dfs(&self, phy: &str) -> HashMap<i64, (String, i64)> {
        let cmd = Cmd::new("/usr/sbin/iw")
            .args(["phy", phy, "channels"])
            .timeout(Duration::from_secs(10));
        let text = self
            .runner
            .run(cmd)
            .await
            .map_or_else(|_| String::new(), |o| o.stdout_text());
        model::dfs_states(&text, Self::now())
    }

    fn reports(&self, phy: &str) -> Vec<Value> {
        self.root
            .read(format!(
                "/sys/kernel/debug/ieee80211/{phy}/mt76/rdd_reports"
            ))
            .ok()
            .flatten()
            .map_or_else(Vec::new, |t| model::parse_reports(&t))
    }

    fn block(&mut self, i: usize) -> Option<&mut Map<String, Value>> {
        self.state
            .get_mut("blocks")?
            .as_array_mut()?
            .get_mut(i)?
            .as_object_mut()
    }

    fn set_block(&mut self, i: usize, key: &str, v: Value) {
        if let Some(b) = self.block(i) {
            let _: Option<Value> = b.insert(key.to_owned(), v);
        }
    }

    fn block_value(&self, i: usize) -> Value {
        self.state
            .get("blocks")
            .and_then(|b| b.get(i))
            .cloned()
            .unwrap_or(Value::Null)
    }

    /// Tunes the monitor to block `i`; `false` (the block failed) when the
    /// radio won't.
    fn tune(&mut self, i: usize, b: &Value) -> bool {
        let int = |k: &str| {
            b.get(k)
                .and_then(Value::as_i64)
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(0)
        };
        let width = b
            .get("width")
            .and_then(Value::as_i64)
            .and_then(model::nl_width)
            .and_then(|w| u32::try_from(w).ok())
            .unwrap_or(0);
        let tuned = match self.ifindex(IFNAME) {
            Some(ifindex) => self
                .nl
                .set_channel(ifindex, int("freq"), width, int("center"))
                .map_err(|e| nl80211::error_text(&e)),
            None => Err(nl80211::libnl_error(19).to_owned()),
        };
        if let Err(err) = tuned {
            self.set_block(i, "status", json!("failed"));
            self.set_block(i, "error", json!(err));
            self.save();
            return false;
        }
        true
    }

    /// The system log's line for radar heard in a block.
    async fn heard(&self, fields: &str, after: i64, fresh: &[Value]) {
        let detail = fresh.first().map_or_else(String::new, |r| {
            let n = |k: &str| r.get(k).and_then(Value::as_f64).unwrap_or(0.0);
            format!(
                " type={} pulses={}",
                uc::template(r.get("type")),
                uc::template(Some(&json!(n("periodic_pulses") + n("long_pulses")))),
            )
        });
        self.log(&format!(
            "{IFNAME}: DFS-RADAR-DETECTED {fields} scan=1 after={after}{detail}"
        ))
        .await;
    }

    /// A block's end: its time, and what it found.
    async fn end_block(&mut self, i: usize, fields: &str, elapsed: i64, seconds: i64, radar: bool) {
        let ended = Self::now();
        self.set_block(i, "ended", json!(ended));
        self.set_block(i, "elapsed", json!(elapsed));
        let status = if radar {
            "radar"
        } else if elapsed < seconds {
            "stopped"
        } else {
            "clear"
        };
        self.set_block(i, "status", json!(status));
        self.log(&format!(
            "{IFNAME}: DFS-SCAN-END {fields} result={status} listened={elapsed}"
        ))
        .await;
        self.save();
    }

    /// Listens on block `i` for `seconds` (or until stopped); `None`, or why
    /// the scan can't go on.
    async fn listen(&mut self, phy: &str, i: usize, seconds: i64) -> Option<String> {
        let b = self.block_value(i);
        if !self.tune(i, &b) {
            return None;
        }
        let freq = b
            .get("freq")
            .and_then(Value::as_i64)
            .and_then(|v| u32::try_from(v).ok());
        let seq = |r: &Value| r.get("seq").and_then(Value::as_f64).unwrap_or(0.0);
        let seq0 = self.reports(phy).last().map_or(0.0, seq);
        let before = self.dfs(phy).await;
        let started = Self::now();
        let mono = Instant::now();
        let limit = Duration::from_secs(u64::try_from(seconds.max(0)).unwrap_or(0));
        let elapsed_secs = || i64::try_from(mono.elapsed().as_secs()).unwrap_or(i64::MAX);
        self.set_block(i, "status", json!("listening"));
        self.set_block(i, "started", json!(started));
        self.set_block(i, "elapsed", json!(0));
        self.set_block(i, "reports", json!([]));
        self.set_block(i, "off_limits", json!([]));
        self.save();
        let fields = model::fields(&b);
        self.log(&format!(
            "{IFNAME}: DFS-SCAN-START {fields} seconds={seconds}"
        ))
        .await;
        let channels: Vec<i64> = b
            .get("channels")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_i64)
            .collect();
        let mut lost = None;
        let mut heard_after: Option<i64> = None;
        let mut off_limits: Vec<i64> = Vec::new();
        while mono.elapsed() < limit {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if self.stop_asked() {
                break;
            }
            // still listening there: anything starting the network again moves the radio
            let now_freq = self
                .ifindex(IFNAME)
                .and_then(|x| self.nl.interface_info(x).ok())
                .and_then(|info| info.wiphy_freq);
            if now_freq.is_none() || now_freq != freq {
                lost = Some(
                    if self.phy_there(phy) {
                        "the 5 GHz network was started again during the scan"
                    } else {
                        "the Wi-Fi driver was reloaded during the scan"
                    }
                    .to_owned(),
                );
                break;
            }
            let now = self.dfs(phy).await;
            let off: Vec<i64> = channels
                .iter()
                .copied()
                .filter(|ch| model::newly_off(&now, &before, *ch))
                .collect();
            let fresh: Vec<Value> = self
                .reports(phy)
                .into_iter()
                .filter(|r| seq(r) > seq0)
                .collect();
            let elapsed = elapsed_secs();
            if (!off.is_empty() || !fresh.is_empty()) && heard_after.is_none() {
                heard_after = Some(elapsed);
                self.set_block(i, "heard_after", json!(elapsed));
                self.heard(&fields, elapsed, &fresh).await;
            }
            for ch in off {
                if !off_limits.contains(&ch) {
                    off_limits.push(ch);
                }
            }
            self.set_block(i, "off_limits", json!(off_limits));
            self.set_block(i, "reports", Value::Array(fresh));
            self.set_block(i, "elapsed", json!(elapsed));
            self.save();
        }
        self.end_block(i, &fields, elapsed_secs(), seconds, heard_after.is_some())
            .await;
        lost
    }

    async fn wait_for_down(&mut self, bus: &Bus, radio: &str, wiphy: Option<u32>) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(20) && !self.stop_asked() {
            let status: Value = bus
                .call_with_timeout("network.wireless", "status", &(), Duration::from_secs(1))
                .await
                .unwrap_or_default();
            if radio_down(&status, radio) && !ap_up(&mut self.nl, wiphy) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        false
    }

    /// The scan: the network down, the monitor up, each block heard; then
    /// everything put back.
    async fn scan(&mut self, req: &Value) -> Option<String> {
        let radio = req
            .get("radio")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let phy = req
            .get("phy")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let seconds = req.get("seconds").and_then(Value::as_i64).unwrap_or(0);
        let index = self
            .root
            .read(format!("/sys/class/ieee80211/{phy}/index"))
            .ok()
            .flatten();
        let wiphy = uc::to_number(index.as_deref().map_or("-1", uc::trim))
            .as_i64()
            .and_then(|w| u32::try_from(w).ok());
        if self.stop_asked() {
            return None;
        }
        if !self.run("/sbin/wifi", &["down", &radio]).await {
            return Some("couldn't stop the 5 GHz network".into());
        }
        // netifd can still be removing interfaces after the AP disappears.
        // A monitor created during that window can be deleted under us.
        let bus = Bus::start(Vec::new());
        let down = self.wait_for_down(&bus, &radio, wiphy).await;
        bus.stop();
        if self.stop_asked() {
            return None;
        }
        if !down {
            return Some("couldn't confirm the 5 GHz network stopped".into());
        }
        let added = match wiphy {
            Some(w) => self
                .nl
                .new_interface(w, IFNAME, nl80211::IFTYPE_MONITOR)
                .map_err(|e| nl80211::error_text(&e)),
            None => Err(nl80211::libnl_error(19).to_owned()),
        };
        if let Err(err) = added {
            return Some(format!("can't add the listening interface: {err}"));
        }
        if !self.run("/sbin/ip", &["link", "set", IFNAME, "up"]).await {
            return Some("couldn't bring the listening interface up".into());
        }
        self.set("state", json!("running"));
        self.save();
        let count = self
            .state
            .get("blocks")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let mut lost: Option<String> = None;
        for i in 0..count {
            if self.stop_asked() || lost.is_some() {
                self.set_block(i, "status", json!("skipped"));
                continue;
            }
            lost = self.listen(&phy, i, seconds).await;
        }
        lost
    }
}

/// `radar-scan`: the scan the request file asks for, with its watchdog.
pub fn scan_main(args: &[OsString]) -> u8 {
    let Some(run) = args.first().and_then(|s| s.to_str()) else {
        return 1;
    };
    run_worker(scan_async(run))
}

fn run_worker(worker: impl Future<Output = u8>) -> u8 {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 1;
    };
    rt.block_on(worker)
}

fn pending_request(root: &Root, run: &str, now: i64) -> Option<Value> {
    let state = root.read_json(STATE)?;
    if state.get("run")?.as_str()? != run
        || state.get("state")?.as_str()? != "starting"
        || state.get("pid").is_some()
        || !running(root, Some(&state), now)
    {
        return None;
    }
    root.read_json(REQUEST)
        .filter(|r| r.get("run").and_then(Value::as_str) == Some(run))
}

async fn scan_async(run: &str) -> u8 {
    let root = Root::system();
    let Ok(guard) = FileLock::acquire(&root.path(LOCK)) else {
        return 1;
    };
    let Some(req) = pending_request(&root, run, Scanner::now()) else {
        tracing::error!("no pending request for scan {run}");
        return 1;
    };
    let radio = req
        .get("radio")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let seconds = req.get("seconds").and_then(Value::as_i64).unwrap_or(0);
    let blocks = req
        .get("blocks")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let pid = std::process::id();
    let total = i64::try_from(blocks.len())
        .unwrap_or(0)
        .saturating_mul(seconds);
    let started = Scanner::now();
    let deadline = started.saturating_add(total).saturating_add(120);
    let waiting: Vec<Value> = blocks
        .iter()
        .map(|b| with(b, "status", json!("waiting")))
        .collect();
    let state = json!({
        "state": "starting", "pid": pid, "run": run, "radio": radio, "phy": req.get("phy"), "seconds": req.get("seconds"),
        "started": started, "deadline": deadline, "blocks": waiting,
    });
    let mut s = Scanner {
        root,
        runner: SystemRunner,
        nl: Nl80211::new(),
        state: state.as_object().cloned().unwrap_or_default(),
    };
    let watchdog = Cmd::new(WATCHDOG).args([
        pid.to_string(),
        deadline.to_string(),
        radio.clone(),
        run.to_owned(),
    ]);
    if let Some(code) = s.prepare(&SystemRunner, watchdog) {
        return code;
    }
    drop(guard);
    s.log(&format!(
        "radar scan of {} block(s), {} s each: {radio} off until it ends",
        blocks.len(),
        uc::template(req.get("seconds"))
    ))
    .await;
    let phy = req
        .get("phy")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let mut error = s.scan(&req).await;
    let _ = s.run("/sbin/ip", &["link", "set", IFNAME, "down"]).await;
    if let Some(ifindex) = s.ifindex(IFNAME) {
        let _: Option<()> = s.nl.del_interface(ifindex).ok();
    }
    // unless something already started the network again, or the radio went
    // with a driver reload (whoever reloaded it brings Wi-Fi back; a second
    // `wifi up` meanwhile can leave the other band down)
    let index = s
        .root
        .read(format!("/sys/class/ieee80211/{phy}/index"))
        .ok()
        .flatten();
    let wiphy = index.and_then(|t| t.trim().parse::<u32>().ok());
    if !ap_up(&mut s.nl, wiphy) && s.phy_there(&phy) && !s.run("/sbin/wifi", &["up", &radio]).await
    {
        // Leave the state active. Once we exit, the watchdog can retry.
        s.set(
            "error",
            json!("couldn't restart 5 GHz, waiting for the watchdog"),
        );
        s.save();
        return 1;
    }
    if !ap_returned(&s.root, &phy, &mut s.nl).await {
        const MISSING: &str = "couldn't confirm the 5 GHz access point returned";
        error = Some(error.map_or_else(|| MISSING.into(), |e| format!("{e}. {MISSING}")));
    }
    s.set("state", json!("done"));
    s.set("ended", json!(Scanner::now()));
    s.set("stopped", json!(s.stop_asked()));
    s.set("error", json!(error));
    // Only the next launch clears STOP. Removing it after publishing
    // "done" could consume the next scan's stop request.
    s.save();
    let why = error
        .as_ref()
        .map_or_else(String::new, |e| format!(" ({e})"));
    s.log(&format!("radar scan ended{why} on {radio}")).await;
    0
}

fn radio_down(status: &Value, radio: &str) -> bool {
    status.get(radio).is_some_and(|r| {
        r.get("up").and_then(Value::as_bool) == Some(false)
            && r.get("pending").and_then(Value::as_bool) == Some(false)
    })
}

fn ap_up(nl: &mut Nl80211, wiphy: Option<u32>) -> bool {
    wiphy.is_some()
        && nl
            .interfaces()
            .unwrap_or_default()
            .iter()
            .any(|i| i.wiphy == wiphy && i.iftype == Some(nl80211::IFTYPE_AP))
}

// netifd returns before hostapd creates the AP. Its interface can be back
// while DFS still requires a channel availability check before beaconing.
async fn ap_returned(root: &Root, phy: &str, nl: &mut Nl80211) -> bool {
    let path = format!("/sys/class/ieee80211/{phy}/index");
    wait_for_ap(
        || {
            let idx = root.read_line(&path).and_then(|i| i.parse().ok());
            ap_up(nl, idx)
        },
        Duration::from_millis(500),
    )
    .await
}

async fn wait_for_ap(mut present: impl FnMut() -> bool, interval: Duration) -> bool {
    for _ in 0..24 {
        if present() {
            return true;
        }
        tokio::time::sleep(interval).await;
    }
    present()
}

/// `milkflintd radar-scan-watchdog-end`: the watchdog's last word in the
/// state, after it ended a scan and attempted to restart 5 GHz.
pub fn watchdog_end_main(args: &[OsString]) -> u8 {
    let [run, result] = args else { return 1 };
    let Some(run) = run.to_str() else { return 1 };
    run_worker(async {
        let root = Root::system();
        let state = root.read_json(STATE).unwrap_or_default();
        if state.get("run").and_then(Value::as_str) != Some(run)
            || state.get("state").and_then(Value::as_str) == Some("done")
        {
            return 0;
        }
        let returned = result == "requested"
            && ap_returned(
                &root,
                state.get("phy").and_then(Value::as_str).unwrap_or_default(),
                &mut Nl80211::new(),
            )
            .await;
        watchdog_end(&root, run, returned)
    })
}

fn watchdog_end(root: &Root, run: &str, returned: bool) -> u8 {
    let mut s = root
        .read_json(STATE)
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    if s.get("run").and_then(Value::as_str) != Some(run)
        || s.get("state").and_then(Value::as_str) == Some("done")
    {
        return 0;
    }
    if let Some(m) = s.as_object_mut() {
        let _: Option<Value> = m.insert("state".to_owned(), json!("done"));
        let _: Option<Value> = m.insert("ended".to_owned(), json!(Scanner::now()));
        let _: Option<Value> = m.insert(
            "error".to_owned(),
            if returned {
                json!("the watchdog ended the scan and the 5 GHz access point returned")
            } else {
                json!("the watchdog ended the scan but couldn't confirm the 5 GHz access point returned")
            },
        );
        if let Some(blocks) = m.get_mut("blocks").and_then(Value::as_array_mut) {
            for b in blocks.iter_mut().filter_map(Value::as_object_mut) {
                if matches!(
                    b.get("status").and_then(Value::as_str),
                    Some("listening" | "waiting")
                ) {
                    let _: Option<Value> = b.insert("status".to_owned(), json!("stopped"));
                }
            }
        }
    }
    match root.write_atomic(STATE, ucjson::to_string(&s).as_bytes(), 0o644) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use milkflint_sys::{FakeClock, FakeRunner};

    fn radar() -> (tempfile::TempDir, Radar<FakeRunner, FakeClock>) {
        let dir = tempfile::tempdir().unwrap();
        let radar = Radar {
            root: Root::at(dir.path()),
            runner: FakeRunner::new(),
            clock: FakeClock::new(1000),
        };
        (dir, radar)
    }

    #[test]
    fn failed_launch_and_missing_child_do_not_leave_the_page_busy() {
        let (_dir, mut r) = radar();
        r.runner = FakeRunner::new().fail_start(std::io::ErrorKind::NotFound);
        let reply = r.launch("radio1", "phy1", 60, &[]);
        assert!(reply.get("error").is_some());
        assert_eq!(r.status().unwrap()["state"], "done");
        // none to stop is no error for the page to show
        assert_eq!(r.stop(), json!({ "stopping": false }));
        r.runner = FakeRunner::new();
        assert_eq!(r.launch("radio1", "phy1", 60, &[])["started"], true);
        let state = r.status().unwrap();
        let run = state["run"].as_str().unwrap();
        assert_eq!(state["state"], "starting");
        assert!(pending_request(&r.root, run, r.now()).is_some());
        assert!(pending_request(&r.root, "stale", r.now()).is_none());
        r.clock.advance(Duration::from_secs(16));
        assert!(pending_request(&r.root, run, r.now()).is_none());
        assert_eq!(r.status().unwrap()["state"], "done");
    }

    #[test]
    fn stop_before_worker_start_and_watchdog_failure_leave_wifi_alone() {
        let (_dir, r) = radar();
        assert_eq!(r.launch("radio1", "phy1", 60, &[])["started"], true);
        // a stop that can't be left for the scan says so
        std::fs::create_dir(r.root.path(STOP)).unwrap();
        assert_eq!(r.stop()["stopping"], false);
        assert!(r.stop().get("error").is_some());
        std::fs::remove_dir(r.root.path(STOP)).unwrap();
        assert_eq!(r.stop(), json!({ "stopping": true }));
        let mut scanner = Scanner {
            root: r.root.clone(),
            runner: SystemRunner,
            nl: Nl80211::new(),
            state: r
                .root
                .read_json(STATE)
                .unwrap()
                .as_object()
                .unwrap()
                .clone(),
        };
        let runner = FakeRunner::new().fail_start(std::io::ErrorKind::NotFound);
        assert_eq!(scanner.prepare(&runner, Cmd::new(WATCHDOG)), Some(0));
        assert_eq!(runner.seen().len(), 0);
        assert_eq!(r.status().unwrap()["stopped"], true);
        r.clock.advance(Duration::from_secs(1));
        assert_eq!(r.launch("radio1", "phy1", 60, &[])["started"], true);
        scanner.state = r
            .root
            .read_json(STATE)
            .unwrap()
            .as_object()
            .unwrap()
            .clone();
        assert_eq!(scanner.prepare(&runner, Cmd::new(WATCHDOG)), Some(1));
        assert_eq!(runner.seen().len(), 1);
        let status = r.status().unwrap();
        assert_eq!(status["state"], "done");
        assert!(status["error"].as_str().unwrap().contains("watchdog"));
    }

    #[test]
    fn wait_for_netifd_to_finish_removing_interfaces_on_the_requested_radio() {
        let status = json!({
            "radio0": {"up": false, "pending": false},
            "radio1": {"up": false, "pending": true},
            "radio2": {"up": true, "pending": false}
        });
        assert!(radio_down(&status, "radio0"));
        assert!(!radio_down(&status, "radio1"));
        assert!(!radio_down(&status, "radio2"));
        assert!(!radio_down(&Value::Null, "radio1"));
    }

    #[tokio::test]
    async fn recovery_waits_for_the_access_point_and_times_out_if_missing() {
        let mut checks = 0;
        assert!(
            wait_for_ap(
                || {
                    checks += 1;
                    checks == 3
                },
                Duration::ZERO
            )
            .await
        );
        assert_eq!(checks, 3);
        assert!(!wait_for_ap(|| false, Duration::ZERO).await);
    }

    #[test]
    fn watchdog_owns_cleanup_only_for_its_run() {
        let (_dir, r) = radar();
        let blocks = [json!({"freq":5260,"width":20,"center":5260})];
        assert_eq!(r.launch("radio1", "phy1", 60, &blocks)["started"], true);
        let first = r.root.read_json(STATE).unwrap();
        let old = first["run"].as_str().unwrap();
        let lock = FileLock::acquire(&r.root.path(LOCK)).unwrap();
        assert_eq!(watchdog_end(&r.root, old, true), 0);
        assert_eq!(r.launch("radio1", "phy1", 60, &blocks)["error"], "busy");
        drop(lock);
        r.clock.advance(Duration::from_millis(1));
        assert_eq!(r.launch("radio1", "phy1", 60, &blocks)["started"], true);
        let second = r.root.read_json(STATE).unwrap();
        let new = second["run"].as_str().unwrap();
        assert_ne!(old, new);
        assert_eq!(watchdog_end(&r.root, old, false), 0);
        assert_eq!(r.root.read_json(STATE).unwrap(), second);
        assert_eq!(watchdog_end(&r.root, new, false), 0);
        let status = r.status().unwrap();
        assert_eq!(status["blocks"][0]["status"], "stopped");
        assert!(
            status["error"]
                .as_str()
                .unwrap()
                .contains("couldn't confirm")
        );
    }
}
