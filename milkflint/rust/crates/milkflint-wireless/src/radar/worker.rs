//! `/usr/libexec/milkflint/radar-scan`: the scan the feature started.
//!
//! It only listens: the radio's network goes down (`wifi down`) and a
//! monitor interface, which transmits nothing, is tuned to each block in
//! turn; mt76 arms the chip's radar detector in monitor mode on radar
//! channels, so radar there is handled as in normal use. The kernel puts the
//! block's channels off limits for 30 minutes, which it watches for, and
//! with the MilkFlint driver the chip's reports say which pattern matched.
//! Its events go to the system log as `radar-scan` lines in hostapd's DFS
//! format, so radar-log keeps them.
//!
//! `bin/radar-scan-watchdog` (shell) brings the network back if this dies or
//! overruns, and has [`watchdog_end_main`] write its last word; a stop
//! request ends the scan within a second.

use std::ffi::OsString;
use std::io;
use std::time::Duration;

use milkflint_core::{fs::FileLock, uc};
use milkflint_sys::nl80211::{IFTYPE_MONITOR, IfaceInfo, Nl80211, error_text};
use milkflint_sys::{Cmd, Host, Root, Runner, block_on};
use milkflint_ubus::Bus;
use serde_json::{Map, Value, json};
use tokio::time::Instant;

use super::{LOCK, STATE, STOP, chip_reports, is, model, seconds_in_all, starting};
use crate::phy::{self, Kernel, has_access_point};
use crate::{last_scan, set};

const WATCHDOG: &str = "/usr/libexec/milkflint/radar-scan-watchdog";
const IFNAME: &str = "radarscan0";

/// `radar-scan <run>`: the scan asked for as `run`, with its watchdog.
pub fn scan_main(args: &[OsString]) -> u8 {
    let Some(run) = args.first().and_then(|s| s.to_str()) else {
        return 1;
    };
    let work = async {
        let bus = Bus::start(Vec::new());
        scan(&Host::system(), Nl80211::new(), run, || radios(&bus)).await
    };
    block_on(work).unwrap_or(1)
}

/// netifd's radios (`ubus call network.wireless status`).
async fn radios(bus: &Bus) -> Value {
    bus.call_with_timeout("network.wireless", "status", &(), Duration::from_secs(1))
        .await
        .unwrap_or_default()
}

/// The scan in progress: its state, saved after every change.
struct Scanner<'a, R, K> {
    host: &'a Host<R>,
    nl: K,
    radio: String,
    phy: String,
    /// How long to listen on each block.
    seconds: i64,
    state: Map<String, Value>,
}

/// The scan `run`, and everything put back. `radios` gives [`radios`].
async fn scan<Fut: Future<Output = Value> + Send>(
    host: &Host<impl Runner>,
    nl: impl Kernel,
    run: &str,
    radios: impl Fn() -> Fut + Send + Sync,
) -> u8 {
    let Ok(guard) = FileLock::acquire(&host.root.path(LOCK)) else {
        return 1;
    };
    let state = last_scan(&host.root, STATE);
    if !is(&state, "run", run) || !starting(host, &state) {
        tracing::error!("no pending request for scan {run}");
        return 1;
    }
    let text = |k: &str| {
        let v = state.get(k).and_then(Value::as_str);
        v.unwrap_or_default().to_owned()
    };
    let mut s = Scanner {
        host,
        nl,
        radio: text("radio"),
        phy: text("phy"),
        seconds: state.get("seconds").and_then(Value::as_i64).unwrap_or(0),
        state,
    };
    if let Some(code) = s.prepare(run) {
        return code;
    }
    drop(guard);
    s.log(&format!(
        "radar scan of {} block(s), {} s each: {} off until it ends",
        s.blocks(),
        s.seconds,
        s.radio
    ))
    .await;
    let error = s.listen_on_all(radios).await.err();
    s.finish(error).await
}

impl<R: Runner, K: Kernel> Scanner<'_, R, K> {
    fn set(&mut self, key: &str, v: impl Into<Value>) {
        set(&mut self.state, key, v);
    }

    fn write(&self) -> io::Result<()> {
        let state = Value::Object(self.state.clone());
        self.host.root.write_json(STATE, &state, 0o644)
    }

    fn save(&self) {
        if let Err(e) = self.write() {
            tracing::error!("couldn't write {STATE}: {e}");
        }
    }

    /// This process as the scan's owner, and the watchdog over it. A stop
    /// requested after launch belongs to us. Never take the radio down
    /// without a published owner and a running watchdog: the exit status to
    /// end with then.
    fn prepare(&mut self, run: &str) -> Option<u8> {
        let pid = std::process::id();
        let started = self.host.now();
        let limit = seconds_in_all(self.blocks(), self.seconds).saturating_add(120);
        self.set("pid", pid);
        self.set("started", started);
        self.set("deadline", started.saturating_add(limit));
        let stopped = self.stop_asked();
        if stopped {
            self.set("stopped", true);
        } else {
            if self.write().is_err() {
                return Some(1);
            }
            // by the uptime, which setting the time doesn't move
            let deadline = self.host.steady().saturating_add(limit);
            let (pid, deadline) = (pid.to_string(), deadline.to_string());
            let watchdog = Cmd::new(WATCHDOG).args([&pid, &deadline, &self.radio, run]);
            match self.host.runner.start(watchdog) {
                Ok(()) => return None,
                Err(e) => tracing::error!("couldn't start the watchdog: {e}"),
            }
            self.set("error", "couldn't start the watchdog, Wi-Fi was left on");
        }
        self.done();
        Some(u8::from(!stopped))
    }

    fn done(&mut self) {
        self.set("state", "done");
        self.set("ended", self.host.now());
        self.save();
    }

    async fn runs(&self, program: &str, args: &[&str]) -> bool {
        let cmd = Cmd::new(program)
            .args(args)
            .timeout(Duration::from_secs(60));
        self.host.succeeds(cmd).await
    }

    async fn log(&self, msg: &str) {
        self.host.log("radar-scan", msg).await;
    }

    fn stop_asked(&self) -> bool {
        self.host.root.exists(STOP)
    }

    fn wiphy(&self) -> Option<u32> {
        phy::number(&self.host.root, &self.phy)
    }

    /// The listening interface.
    fn monitor(&mut self) -> Option<IfaceInfo> {
        self.nl
            .interfaces()
            .unwrap_or_default()
            .into_iter()
            .find(|i| i.ifname.as_deref() == Some(IFNAME))
    }

    /// The radio's channels, as they are now (by the steady clock: setting
    /// the time isn't radar).
    async fn dfs(&self) -> model::States {
        let channels = phy::iw(self.host, &["phy", &self.phy, "channels"]).await;
        model::dfs_states(&channels, self.host.steady())
    }

    fn reports(&self) -> Vec<Value> {
        chip_reports(&self.host.root, &self.phy).unwrap_or_default()
    }

    fn blocks(&self) -> usize {
        let blocks = self.state.get("blocks").and_then(Value::as_array);
        blocks.map_or(0, Vec::len)
    }

    fn block(&self, i: usize) -> Value {
        let block = self.state.get("blocks").and_then(|b| b.get(i));
        block.cloned().unwrap_or_default()
    }

    fn set_block(&mut self, i: usize, key: &str, v: impl Into<Value>) {
        let blocks = self.state.get_mut("blocks");
        if let Some(b) = blocks
            .and_then(|b| b.get_mut(i))
            .and_then(Value::as_object_mut)
        {
            set(b, key, v);
        }
    }

    /// The scan: the network down, the monitor up, each block heard. An
    /// error says why it couldn't go on.
    async fn listen_on_all<Fut: Future<Output = Value> + Send>(
        &mut self,
        radios: impl Fn() -> Fut + Send + Sync,
    ) -> Result<(), String> {
        if self.stop_asked() {
            return Ok(());
        }
        if !self.runs("/sbin/wifi", &["down", &self.radio]).await {
            return Err("couldn't stop the 5 GHz network".to_owned());
        }
        // netifd can still be removing interfaces after the AP disappears.
        // A monitor created during that window can be deleted under us.
        let down = self.wait_for_down(radios).await;
        if self.stop_asked() {
            return Ok(());
        }
        if !down {
            return Err("couldn't confirm the 5 GHz network stopped".to_owned());
        }
        self.wiphy()
            .ok_or_else(no_device)
            .and_then(|w| self.nl.add(w, IFNAME, IFTYPE_MONITOR))
            .map_err(|e| format!("can't add the listening interface: {}", error_text(&e)))?;
        if !self.runs("/sbin/ip", &["link", "set", IFNAME, "up"]).await {
            return Err("couldn't bring the listening interface up".to_owned());
        }
        self.set("state", "running");
        self.save();
        let mut heard = Ok(());
        for i in 0..self.blocks() {
            if self.stop_asked() || heard.is_err() {
                self.set_block(i, "status", "skipped");
            } else {
                heard = self.listen(i).await;
            }
        }
        heard
    }

    async fn wait_for_down<Fut: Future<Output = Value> + Send>(
        &mut self,
        radios: impl Fn() -> Fut + Send + Sync,
    ) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(20) && !self.stop_asked() {
            let wiphy = self.wiphy();
            if is_down(&radios().await, &self.radio) && !has_access_point(&mut self.nl, wiphy) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        false
    }

    /// Tunes the monitor to a block.
    fn tune(&mut self, block: &Value) -> io::Result<()> {
        let int = |k: &str| block.get(k).and_then(Value::as_i64).unwrap_or(0);
        let mhz = |k: &str| u32::try_from(int(k)).unwrap_or(0);
        let width = model::nl_width(int("width")).unwrap_or(0);
        let ifindex = self.monitor().and_then(|m| m.ifindex);
        let ifindex = ifindex.ok_or_else(no_device)?;
        self.nl.tune(ifindex, mhz("freq"), width, mhz("center"))
    }

    /// Listens on block `i` for its time (or until stopped); an error when
    /// the scan can't go on. A block the radio won't tune to only fails
    /// itself.
    async fn listen(&mut self, i: usize) -> Result<(), String> {
        let block = self.block(i);
        if let Err(e) = self.tune(&block) {
            self.set_block(i, "status", "failed");
            self.set_block(i, "error", error_text(&e));
            self.save();
            return Ok(());
        }
        let freq = block.get("freq").and_then(Value::as_u64);
        let seq = |r: &Value| r.get("seq").and_then(Value::as_f64).unwrap_or(0.0);
        let seq0 = self.reports().last().map_or(0.0, seq);
        let before = self.dfs().await;
        let mono = Instant::now();
        let limit = Duration::from_secs(u64::try_from(self.seconds).unwrap_or(0));
        let elapsed = || i64::try_from(mono.elapsed().as_secs()).unwrap_or(i64::MAX);
        self.set_block(i, "status", "listening");
        self.set_block(i, "started", self.host.now());
        self.set_block(i, "elapsed", 0);
        self.set_block(i, "reports", json!([]));
        self.set_block(i, "off_limits", json!([]));
        self.save();
        let fields = model::fields(&block);
        self.log(&format!(
            "{IFNAME}: DFS-SCAN-START {fields} seconds={}",
            self.seconds
        ))
        .await;
        let channels: Vec<i64> = block
            .get("channels")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_i64)
            .collect();
        let mut outcome = Ok(());
        let mut heard = false;
        let mut off_limits: Vec<i64> = Vec::new();
        while mono.elapsed() < limit {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if self.stop_asked() {
                break;
            }
            // still listening there: anything starting the network again moves the radio
            let tuned = self.monitor().and_then(|m| m.wiphy_freq).map(u64::from);
            if tuned.is_none() || tuned != freq {
                outcome = Err(if self.wiphy().is_some() {
                    "the 5 GHz network was started again during the scan".to_owned()
                } else {
                    "the Wi-Fi driver was reloaded during the scan".to_owned()
                });
                break;
            }
            let now = self.dfs().await;
            let mut fresh = self.reports();
            fresh.retain(|r| seq(r) > seq0);
            let off = channels
                .iter()
                .filter(|ch| model::newly_off(&now, &before, **ch));
            for ch in off {
                if !off_limits.contains(ch) {
                    off_limits.push(*ch);
                }
            }
            let elapsed = elapsed();
            let quiet = off_limits.is_empty() && fresh.is_empty();
            if !heard && !quiet {
                heard = true;
                self.set_block(i, "heard_after", elapsed);
                self.log(&radar_heard(&fields, elapsed, fresh.first()))
                    .await;
            }
            self.set_block(i, "off_limits", json!(off_limits));
            self.set_block(i, "reports", fresh);
            self.set_block(i, "elapsed", elapsed);
            self.save();
        }
        let elapsed = elapsed();
        let status = if heard {
            "radar"
        } else if elapsed < self.seconds {
            "stopped"
        } else {
            "clear"
        };
        self.set_block(i, "ended", self.host.now());
        self.set_block(i, "elapsed", elapsed);
        self.set_block(i, "status", status);
        self.log(&format!(
            "{IFNAME}: DFS-SCAN-END {fields} result={status} listened={elapsed}"
        ))
        .await;
        self.save();
        outcome
    }

    /// The network back, and the state's last word.
    async fn finish(&mut self, mut error: Option<String>) -> u8 {
        let _: bool = self
            .runs("/sbin/ip", &["link", "set", IFNAME, "down"])
            .await;
        if let Some(ifindex) = self.monitor().and_then(|m| m.ifindex) {
            drop(self.nl.remove(ifindex));
        }
        // unless something already started the network again, or the radio went
        // with a driver reload (whoever reloaded it brings Wi-Fi back; a second
        // `wifi up` meanwhile can leave the other band down)
        let wiphy = self.wiphy();
        if wiphy.is_some()
            && !has_access_point(&mut self.nl, wiphy)
            && !self.runs("/sbin/wifi", &["up", &self.radio]).await
        {
            // Leave the state active. Once we exit, the watchdog can retry.
            self.set("error", "couldn't restart 5 GHz, waiting for the watchdog");
            self.save();
            return 1;
        }
        if !ap_returned(&self.host.root, &self.phy, &mut self.nl).await {
            const MISSING: &str = "couldn't confirm the 5 GHz access point returned";
            error = Some(error.map_or_else(|| MISSING.to_owned(), |e| format!("{e}. {MISSING}")));
        }
        let why = error
            .as_ref()
            .map_or_else(String::new, |e| format!(" ({e})"));
        self.set("stopped", self.stop_asked());
        self.set("error", error);
        // Only the next launch clears STOP. Removing it after publishing
        // "done" could consume the next scan's stop request.
        self.done();
        self.log(&format!("radar scan ended{why} on {}", self.radio))
            .await;
        0
    }
}

/// The system log's line for radar heard in a block, with what the chip's
/// report says of it.
fn radar_heard(fields: &str, after: i64, report: Option<&Value>) -> String {
    let detail = report.map_or_else(String::new, |r| {
        let n = |k: &str| r.get(k).and_then(Value::as_i64).unwrap_or(0);
        format!(
            " type={} pulses={}",
            uc::template(r.get("type")),
            n("periodic_pulses").saturating_add(n("long_pulses")),
        )
    });
    format!("{IFNAME}: DFS-RADAR-DETECTED {fields} scan=1 after={after}{detail}")
}

fn no_device() -> io::Error {
    io::Error::from_raw_os_error(19)
}

fn is_down(status: &Value, radio: &str) -> bool {
    let radio = status.get(radio).unwrap_or(&Value::Null);
    radio.get("up") == Some(&json!(false)) && radio.get("pending") == Some(&json!(false))
}

/// netifd returns before hostapd creates the AP. Its interface can be back
/// while DFS still requires a channel availability check before beaconing.
async fn ap_returned(root: &Root, phy: &str, nl: &mut impl Kernel) -> bool {
    for _ in 0..24 {
        if has_access_point(nl, phy::number(root, phy)) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    has_access_point(nl, phy::number(root, phy))
}

/// `milkflintd radar-scan-watchdog-end <run> <result>`: the watchdog's last
/// word in the state, after it ended a scan and attempted to restart 5 GHz.
pub fn watchdog_end_main(args: &[OsString]) -> u8 {
    let [run, result] = args else { return 1 };
    let Some(run) = run.to_str() else { return 1 };
    let host = Host::system();
    block_on(watchdog_end(
        &host,
        Nl80211::new(),
        run,
        result == "requested",
    ))
    .unwrap_or(1)
}

/// The watchdog holds [`LOCK`] meanwhile, so no other scan can start.
async fn watchdog_end(
    host: &Host<impl Runner>,
    mut nl: impl Kernel,
    run: &str,
    requested: bool,
) -> u8 {
    let mut s = last_scan(&host.root, STATE);
    if !is(&s, "run", run) || is(&s, "state", "done") {
        return 0;
    }
    let phy = s.get("phy").and_then(Value::as_str).unwrap_or_default();
    let returned = requested && ap_returned(&host.root, phy, &mut nl).await;
    set(&mut s, "state", "done");
    set(&mut s, "ended", host.now());
    set(
        &mut s,
        "error",
        if returned {
            "the watchdog ended the scan and the 5 GHz access point returned"
        } else {
            "the watchdog ended the scan but couldn't confirm the 5 GHz access point returned"
        },
    );
    let blocks = s.get_mut("blocks").and_then(Value::as_array_mut);
    for b in blocks
        .into_iter()
        .flatten()
        .filter_map(Value::as_object_mut)
    {
        if is(b, "status", "listening") || is(b, "status", "waiting") {
            set(b, "status", "stopped");
        }
    }
    let state = Value::Object(s);
    u8::from(host.root.write_json(STATE, &state, 0o644).is_err())
}

#[cfg(test)]
#[allow(
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use milkflint_sys::FakeClock;
    use milkflint_ubus::testing::FakeUbusd;

    use super::*;
    use crate::phy::testing::{Air, FakeRadio, access_point};
    use crate::testing::says;

    const RUN: &str = "12-34";
    const REPORTS: &str = "/sys/kernel/debug/ieee80211/phy1/mt76/rdd_reports";
    const CLEAR: &str = "* 5260 MHz [52]\n DFS state: usable (for 9 sec)\n* 5280 MHz [56]\n DFS state: unavailable (for 600 sec)\n";
    const RADAR: &str = "* 5260 MHz [52]\n DFS state: unavailable (for 0 sec)\n* 5280 MHz [56]\n DFS state: unavailable (for 0 sec)\n";

    /// A scan just asked for, on a radio whose access point is up.
    struct Lab {
        _dir: tempfile::TempDir,
        radio: FakeRadio,
        host: Host<FakeRadio>,
    }

    impl Lab {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = Root::at(dir.path());
            for d in ["/tmp/milkflint", "/sys/class/ieee80211/phy1"] {
                root.mkdir_all(d);
            }
            std::fs::write(root.path("/sys/class/ieee80211/phy1/index"), "1\n").unwrap();
            let radio = FakeRadio::new();
            radio.air().channels = CLEAR.to_owned();
            // up for 40 s
            let clock = FakeClock::new(960);
            clock.advance(Duration::from_secs(40));
            let host = Host::new(root, radio.clone(), clock);
            let lab = Self {
                _dir: dir,
                radio,
                host,
            };
            let block = |freq: i64, width: i64, center: i64, channels: Value| json!({ "freq": freq, "width": width, "center": center, "channels": channels, "status": "waiting" });
            lab.write(&json!({
                "state": "starting", "started": 1000, "started_mono": 40, "run": RUN, "radio": "radio1", "phy": "phy1", "seconds": 3,
                "blocks": [block(5260, 40, 5270, json!([52, 56])), block(5500, 20, 5500, json!([100]))],
            }));
            lab
        }

        fn write(&self, state: &Value) {
            self.host.root.write_json(STATE, state, 0o644).unwrap();
        }

        fn state(&self) -> Value {
            self.host.root.read_json(STATE).unwrap()
        }

        fn stop(&self) {
            std::fs::write(self.host.root.path(STOP), "").unwrap();
        }

        /// Does `what` the `nth` time something starting with `line` is asked.
        fn at(
            &self,
            line: &'static str,
            nth: usize,
            mut what: impl FnMut(&Root, &mut Air) + Send + 'static,
        ) {
            let root = self.host.root.clone();
            let mut seen = 0;
            self.radio.on(move |asked, air| {
                if asked.starts_with(line) {
                    seen += 1;
                    if seen == nth {
                        what(&root, air);
                    }
                }
            });
        }

        async fn scan(&self) -> u8 {
            let down = || async { json!({ "radio1": { "up": false, "pending": false } }) };
            scan(&self.host, self.radio.clone(), RUN, down).await
        }

        fn asked(&self, line: &str) -> usize {
            let air = self.radio.air();
            air.asked.iter().filter(|a| a.starts_with(line)).count()
        }

        /// How each block went.
        fn blocks(&self) -> Vec<String> {
            let state = self.state();
            let blocks = state["blocks"].as_array().unwrap();
            blocks
                .iter()
                .map(|b| b["status"].as_str().unwrap().to_owned())
                .collect()
        }

        fn is_as_before(&self) {
            assert_eq!(self.radio.air().ifaces, [access_point()]);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn every_block_is_listened_on_and_the_network_comes_back() {
        let lab = Lab::new();
        assert_eq!(lab.scan().await, 0);
        let logged = |what: &str| format!("/usr/bin/logger -t radar-scan {what}");
        let pid = std::process::id();
        let steps: Vec<String> = lab
            .radio
            .air()
            .asked
            .iter()
            .filter(|a| !a.starts_with("/usr/sbin/iw"))
            .cloned()
            .collect();
        assert_eq!(
            steps,
            [
                // two blocks of 3 s, and two minutes more, by the uptime
                format!("{WATCHDOG} {pid} 166 radio1 {RUN}"),
                logged("radar scan of 2 block(s), 3 s each: radio1 off until it ends"),
                "/sbin/wifi down radio1".to_owned(),
                "add radarscan0".to_owned(),
                "/sbin/ip link set radarscan0 up".to_owned(),
                "tune 9 5260 2 5270".to_owned(),
                logged("radarscan0: DFS-SCAN-START freq=5260 chan_width=2 cf1=5270 seconds=3"),
                logged(
                    "radarscan0: DFS-SCAN-END freq=5260 chan_width=2 cf1=5270 result=clear listened=3"
                ),
                "tune 9 5500 1 5500".to_owned(),
                logged("radarscan0: DFS-SCAN-START freq=5500 chan_width=1 cf1=5500 seconds=3"),
                logged(
                    "radarscan0: DFS-SCAN-END freq=5500 chan_width=1 cf1=5500 result=clear listened=3"
                ),
                "/sbin/ip link set radarscan0 down".to_owned(),
                "remove 9".to_owned(),
                "/sbin/wifi up radio1".to_owned(),
                logged("radar scan ended on radio1"),
            ]
        );
        lab.is_as_before();
        let state = lab.state();
        assert_eq!(
            (&state["state"], &state["deadline"]),
            (&json!("done"), &json!(1126))
        );
        assert_eq!(
            (&state["error"], &state["stopped"]),
            (&Value::Null, &json!(false))
        );
        assert_eq!(lab.blocks(), ["clear", "clear"]);
        assert_eq!(state["blocks"][0]["elapsed"], 3);
        // the state is that scan's: it can't be run a second time
        assert_eq!(lab.scan().await, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn radar_is_reported_with_what_the_chip_says() {
        let lab = Lab::new();
        let reports = lab.host.root.path(REPORTS);
        std::fs::create_dir_all(reports.parent().unwrap()).unwrap();
        std::fs::write(&reports, "report 4 type 1\n").unwrap();
        // the third look at the channels: two seconds into the first block
        lab.at("/usr/sbin/iw", 3, move |_, air| {
            air.channels = RADAR.to_owned();
            let more = "report 4 type 1\nreport 5 type 3 periodic_pulses 10 long_pulses 2\n";
            std::fs::write(&reports, more).unwrap();
        });
        assert_eq!(lab.scan().await, 0);
        assert_eq!(lab.blocks(), ["radar", "clear"]);
        let block = &lab.state()["blocks"][0];
        assert_eq!(block["heard_after"], 2);
        // 56 was off limits before, and heard again
        assert_eq!(block["off_limits"], json!([52, 56]));
        assert_eq!(block["reports"].as_array().unwrap().len(), 1);
        assert_eq!(
            lab.asked("/usr/bin/logger -t radar-scan radarscan0: DFS-RADAR-DETECTED freq=5260 chan_width=2 cf1=5270 scan=1 after=2 type=3 pulses=12"),
            1
        );
        assert_eq!(
            radar_heard("f", 1, None),
            "radarscan0: DFS-RADAR-DETECTED f scan=1 after=1"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_ends_it_wherever_it_is() {
        for (line, nth, blocks) in [
            // before the network goes down; as it does; between the blocks'
            // looks; after the first block
            (WATCHDOG, 1, ["waiting", "waiting"]),
            ("/sbin/wifi down", 1, ["waiting", "waiting"]),
            ("/usr/sbin/iw", 2, ["stopped", "skipped"]),
            (
                "/usr/bin/logger -t radar-scan radarscan0: DFS-SCAN-END",
                1,
                ["clear", "skipped"],
            ),
        ] {
            let lab = Lab::new();
            lab.at(line, nth, |root, _| {
                std::fs::write(root.path(STOP), "").unwrap();
            });
            assert_eq!(lab.scan().await, 0);
            let state = lab.state();
            assert_eq!(lab.blocks(), blocks, "{line}");
            assert_eq!(
                (&state["stopped"], &state["error"]),
                (&json!(true), &Value::Null),
                "{line}"
            );
            lab.is_as_before();
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_scan_that_cant_be_watched_or_is_stopped_first_leaves_the_network_on() {
        let lab = Lab::new();
        lab.stop();
        assert_eq!(lab.scan().await, 0);
        assert_eq!(lab.state()["stopped"], true);

        let unwatched = Lab::new();
        unwatched.radio.air().refused = vec![(WATCHDOG, 2)];
        assert_eq!(unwatched.scan().await, 1);
        let error = "couldn't start the watchdog, Wi-Fi was left on";
        assert_eq!(unwatched.state()["error"], error);
        for lab in [lab, unwatched] {
            assert_eq!(lab.state()["state"], "done");
            assert_eq!(lab.asked("/sbin/wifi"), 0);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn whatever_fails_the_network_comes_back() {
        for (refused, error) in [
            ("/sbin/wifi down", "couldn't stop the 5 GHz network"),
            ("add", "can't add the listening interface: Resource busy"),
            (
                "/sbin/ip link set radarscan0 up",
                "couldn't bring the listening interface up",
            ),
        ] {
            let lab = Lab::new();
            lab.radio.air().refused = vec![(refused, 16)];
            assert_eq!(lab.scan().await, 0);
            let said = lab.state()["error"].as_str().unwrap().to_owned();
            // (Linux's words, or the Mac's)
            assert_eq!(said.replace("Device or resource", "Resource"), error);
            assert_eq!(lab.blocks(), ["waiting", "waiting"]);
            lab.is_as_before();
        }
        // a channel the radio won't go to fails its block alone
        let lab = Lab::new();
        lab.radio.air().refused = vec![("tune 9 5260", 22)];
        assert_eq!(lab.scan().await, 0);
        assert_eq!(lab.blocks(), ["failed", "clear"]);
        assert_eq!(lab.state()["blocks"][0]["error"], "Invalid argument");
        // the watchdog tries when `wifi up` can't
        let lab = Lab::new();
        lab.radio.air().refused = vec![("/sbin/wifi up", 1)];
        assert_eq!(lab.scan().await, 1);
        let state = lab.state();
        assert_eq!(state["state"], "running");
        assert_eq!(
            state["error"],
            "couldn't restart 5 GHz, waiting for the watchdog"
        );
        // an access point that never comes back is said
        let lab = Lab::new();
        lab.radio.air().refused = vec![("/sbin/ip link set radarscan0 up", 1)];
        lab.at("/sbin/wifi up", 1, |root, _| {
            std::fs::remove_dir_all(root.path("/sys/class/ieee80211/phy1")).unwrap();
        });
        assert_eq!(lab.scan().await, 0);
        assert_eq!(
            lab.state()["error"],
            "couldn't bring the listening interface up. couldn't confirm the 5 GHz access point returned"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_radio_that_moves_under_the_scan_ends_it() {
        // the network started again by something else
        let lab = Lab::new();
        lab.at("/usr/sbin/iw", 2, |_, air| {
            air.ifaces = vec![access_point()];
        });
        assert_eq!(lab.scan().await, 0);
        assert_eq!(
            lab.state()["error"],
            "the 5 GHz network was started again during the scan"
        );
        assert_eq!(lab.blocks(), ["stopped", "skipped"]);
        assert_eq!(lab.asked("/sbin/wifi up"), 0, "it's up already");

        // the driver gone before it could listen
        let lab = Lab::new();
        lab.at("/sbin/wifi down", 1, |root, _| {
            std::fs::remove_dir_all(root.path("/sys/class/ieee80211/phy1")).unwrap();
        });
        assert_eq!(lab.scan().await, 0);
        let error = lab.state()["error"].as_str().unwrap().to_owned();
        assert!(
            error.starts_with("can't add the listening interface: "),
            "{error}"
        );

        // the driver reloaded: whoever did it brings the network back
        let lab = Lab::new();
        lab.at("/usr/sbin/iw", 2, |root, air| {
            air.ifaces.clear();
            std::fs::remove_dir_all(root.path("/sys/class/ieee80211/phy1")).unwrap();
        });
        assert_eq!(lab.scan().await, 0);
        assert_eq!(
            lab.state()["error"],
            "the Wi-Fi driver was reloaded during the scan. couldn't confirm the 5 GHz access point returned"
        );
        assert_eq!(lab.asked("/sbin/wifi up"), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn the_network_has_twenty_seconds_to_go_down() {
        let lab = Lab::new();
        let busy = || async {
            json!({ "radio1": { "up": false, "pending": true }, "radio0": { "up": false, "pending": false } })
        };
        assert_eq!(scan(&lab.host, lab.radio.clone(), RUN, busy).await, 0);
        assert_eq!(
            lab.state()["error"],
            "couldn't confirm the 5 GHz network stopped"
        );
        assert_eq!(lab.asked("add"), 0);
        lab.is_as_before();
    }

    #[tokio::test]
    async fn netifd_is_asked_for_its_radios() {
        let ubusd = FakeUbusd::start().unwrap();
        let status = || json!({ "radio1": { "up": false, "pending": false } });
        let netifd = says("network.wireless", "status", status);
        let _netifd = Bus::start_at(ubusd.path(), vec![netifd]);
        let bus = Bus::start_at(ubusd.path(), Vec::new());
        // it answers once it's there
        while !is_down(&radios(&bus).await, "radio1") {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    #[test]
    fn a_radio_is_down_when_netifd_has_finished_with_it() {
        let radio = |up: Value, pending: Value| json!({ "r": { "up": up, "pending": pending } });
        assert!(is_down(&radio(json!(false), json!(false)), "r"));
        assert!(!is_down(&radio(json!(false), json!(true)), "r"));
        assert!(!is_down(&radio(json!(true), json!(false)), "r"));
        assert!(!is_down(&radio(json!(false), json!(false)), "other"));
        assert!(!is_down(&Value::Null, "r"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_scan_that_cant_be_recorded_changes_nothing() {
        let lab = Lab::new();
        let root = &lab.host.root;
        root.mkdir_all(LOCK);
        assert_eq!(lab.scan().await, 1, "no lock");
        std::fs::remove_dir(root.path(LOCK)).unwrap();
        root.remove(STATE);
        assert_eq!(lab.scan().await, 1, "no request");
        assert_eq!(lab.asked(""), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_state_that_cant_be_saved_doesnt_keep_the_network_down() {
        let lab = Lab::new();
        lab.at("/sbin/wifi down", 1, |root, _| {
            std::fs::remove_dir_all(root.path("/tmp/milkflint")).unwrap();
            std::fs::write(root.path("/tmp/milkflint"), "").unwrap();
        });
        assert_eq!(lab.scan().await, 0);
        lab.is_as_before();
    }

    #[tokio::test(start_paused = true)]
    async fn the_watchdogs_last_word_is_for_its_own_scan() {
        let end = async |lab: &Lab, run: &str, requested: bool| {
            watchdog_end(&lab.host, lab.radio.clone(), run, requested).await
        };
        let lab = Lab::new();
        let mut state = lab.state();
        state["state"] = json!("running");
        state["blocks"][0]["status"] = json!("clear");
        state["blocks"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "status": "listening" }));
        lab.write(&state);
        assert_eq!(end(&lab, "an-older-one", true).await, 0);
        assert_eq!(lab.state(), state);

        assert_eq!(end(&lab, RUN, true).await, 0);
        assert_eq!(
            lab.state()["error"],
            "the watchdog ended the scan and the 5 GHz access point returned"
        );
        assert_eq!(lab.blocks(), ["clear", "stopped", "stopped"]);
        // it has been said
        let done = lab.state();
        assert_eq!(end(&lab, RUN, false).await, 0);
        assert_eq!(lab.state(), done);

        for (requested, up) in [(false, true), (true, false)] {
            lab.write(&state);
            lab.radio.air().ifaces = if up { vec![access_point()] } else { Vec::new() };
            assert_eq!(end(&lab, RUN, requested).await, 0);
            let error =
                "the watchdog ended the scan but couldn't confirm the 5 GHz access point returned";
            assert_eq!(lab.state()["error"], error);
        }
    }

    #[test]
    fn the_programs_need_their_arguments() {
        use std::os::unix::ffi::OsStringExt as _;
        let odd = || OsString::from_vec(vec![0xff]);
        assert_eq!(scan_main(&[]), 1);
        assert_eq!(scan_main(&[odd()]), 1);
        assert_eq!(watchdog_end_main(&[]), 1);
        assert_eq!(watchdog_end_main(&[odd(), odd()]), 1);
        // a scan nobody asked for, and a watchdog without one
        assert_eq!(scan_main(&["no-such-run".into()]), 1);
        assert_eq!(
            watchdog_end_main(&["no-such-run".into(), "failed".into()]),
            0
        );
    }
}
