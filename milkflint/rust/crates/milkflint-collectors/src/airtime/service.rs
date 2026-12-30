//! The service and the feature's call: what they read and set.
//!
//! Once a second (`airtime`, a procd service): every Wi-Fi device's link
//! measured, judged ([`super::policy`]) and, where its band is on, its share
//! of the air set, all with the kernel's own controls:
//!
//! - the device's airtime weight (nl80211), which mac80211's airtime
//!   scheduler shares the air by;
//! - for a weak or lost device, its AQL limits for best effort and
//!   background (debugfs `aql`), so only a frame or two wait in the radio;
//! - with the MilkFlint mt76 (per-device `tx_tries` and `tx_pace`), how many
//!   times its frames are sent, and the part of the time its ordinary
//!   traffic may be sent for while a device that isn't paced has traffic
//!   waiting.
//!
//! On per band (`milkflint.wifi.airtime_2g`/`_5g`/`_6g` "1"), read every
//! second with the band's rates and goals. Off, a band's devices keep the
//! kernel's defaults; with every band off (as a new install is) it idles and
//! measures nothing, whether the page is open or not. Nothing is saved: a
//! device that joins again starts with a full share, and when a band is
//! switched off or the service stops, every device it changed gets the
//! defaults back. What it sees and does goes to `/tmp/milkflint/airtime.json`
//! for the page, with a minute of history; how busy the channel is it reads
//! only while someone looks (`status` touches `airtime.watch`).

use std::future::Future;
use std::os::unix::fs::MetadataExt as _;
use std::sync::Arc;
use std::time::Duration;

use milkflint_core::uc::truthy;
use milkflint_sys::uci::{Uci, as_list};
use milkflint_sys::{Clock, Host, Root, Runner};
use milkflint_ubus::{Bus, HandlerError, NO_ARGS, Object, Status};
use serde_json::{Map, Value, json};
use tracing::debug;

use super::driver::{Ap, Driver};
use super::num::{Num, int_to_f64, uc_text};
use super::pass::{Airtime, PassInput, bands_on};
use super::read;
use super::wire::{self, Json};

/// Where the state is kept.
pub const STATE_DIR: &str = "/tmp/milkflint";
/// What the service sees and does, for the page.
pub const STATE: &str = "/tmp/milkflint/airtime.json";
/// Touched by `status`: someone is looking.
pub const WATCH: &str = "/tmp/milkflint/airtime.watch";
/// dnsmasq's leases.
const LEASES: &str = "/tmp/dhcp.leases";
/// Seconds a look at the page keeps the channel being read.
const WATCH_FOR: u64 = 20;
/// Names and the radios' sections are read again after this many seconds.
const NAMES_EVERY: u64 = 30;
/// A state older than this many seconds says the service isn't running.
const FRESH: u64 = 5;
/// ubus calls of a pass (ucode's `connect(null, 5)`).
const UBUS_TIMEOUT: Duration = Duration::from_secs(5);
/// Between passes with every band off.
const IDLE_EVERY: Duration = Duration::from_millis(2000);

// ---- the daemon -----------------------------------------------------------

/// A file's identity and size and time, to tell a change.
type Stamp = Option<(u64, u64, i64, i64)>;

fn stamp(root: &Root, path: &str) -> Stamp {
    let m = std::fs::metadata(root.path(path)).ok()?;
    Some((m.ino(), m.size(), m.mtime(), m.mtime_nsec()))
}

/// `milkflint.wifi`, read again when its file or its saved changes do
/// (`uci` writes a new file on commit and appends to the changes).
#[derive(Debug, Default)]
struct WifiConfig {
    stamps: Option<(Stamp, Stamp)>,
    section: Option<Map<String, Value>>,
}

impl WifiConfig {
    fn get(&mut self, root: &Root) -> Option<&Map<String, Value>> {
        let now = (
            stamp(root, "/etc/config/milkflint"),
            stamp(root, "/tmp/.uci/milkflint"),
        );
        // Keep the last readable policy on a failed reload and try again
        // next tick. A valid file without the section does turn it off.
        if self.stamps != Some(now)
            && let Ok(package) = Uci::new(root.clone()).load("milkflint")
        {
            self.stamps = Some(now);
            self.section = package.and_then(|p| p.section("wifi")?.to_ucode().as_object().cloned());
        }
        self.section.as_ref()
    }
}

/// Seconds, with a fraction.
fn now_s(clock: &dyn Clock) -> Num {
    let us = clock.unix_micros();
    let secs = i64::try_from(us / 1_000_000).unwrap_or(i64::MAX);
    let frac = i64::try_from(us % 1_000_000).unwrap_or(0);
    Num::Dbl(int_to_f64(secs) + int_to_f64(frac) / 1e6)
}

/// To just after the next whole second by the clock: the passes are a
/// second apart by the clock, each in a second of its own.
fn to_next_second(clock: &dyn Clock) -> Duration {
    let ms = (clock.unix_micros() % 1_000_000) / 1000;
    Duration::from_millis(1020_u64.saturating_sub(ms))
}

/// MAC -> name: dnsmasq's leases, then the reservations. A device with a
/// fixed address on several networks has a host section on each: its first
/// with a name names it, as All devices does.
fn names(root: &Root) -> Map<String, Value> {
    let mut out = Map::new();
    for line in root.read_or_empty(LEASES).split('\n') {
        let f: Vec<&str> = line.split(' ').collect();
        if let (Some(mac), Some(name)) = (f.get(1), f.get(3))
            && *name != "*"
        {
            drop(out.insert(mac.to_ascii_lowercase(), Value::String((*name).to_owned())));
        }
    }
    let mut given: Vec<String> = Vec::new();
    if let Ok(Some(dhcp)) = Uci::new(root.clone()).load("dhcp") {
        for (_, h) in dhcp.of_type("host") {
            let Some(name) = h.get_str("name").filter(|n| !n.is_empty()) else {
                continue;
            };
            for mac in as_list(h.get("mac")) {
                let mac = mac.to_ascii_lowercase();
                if !given.contains(&mac) {
                    drop(out.insert(mac.clone(), name.into()));
                    given.push(mac);
                }
            }
        }
    }
    out
}

/// An interface's phy.
fn phy_of_dev(root: &Root, dev: &str) -> String {
    root.read_or_empty(format!("/sys/class/net/{dev}/phy80211/name"))
        .trim()
        .to_owned()
}

/// phy -> its wifi-device section ("radio1"), from netifd.
async fn radio_names(bus: &Bus, root: &Root) -> Map<String, Value> {
    let mut out = Map::new();
    let status: Value = bus
        .call_with_timeout("network.wireless", "status", &(), UBUS_TIMEOUT)
        .await
        .unwrap_or(Value::Null);
    for (name, r) in status.as_object().into_iter().flatten() {
        let ifaces = r.get("interfaces").and_then(Value::as_array);
        for i in ifaces.into_iter().flatten() {
            let ifname = i.get("ifname").cloned().unwrap_or(Value::Null);
            if !truthy(&ifname) {
                continue;
            }
            let phy = phy_of_dev(root, &uc_text(&ifname));
            if !phy.is_empty() {
                drop(out.insert(phy, Value::String(name.clone())));
            }
        }
    }
    out
}

/// The access points hostapd runs; `None` without ubus.
async fn access_points(bus: &Bus, root: &Root) -> Option<Vec<Ap>> {
    let objects = match bus.list(Some("hostapd.*")).await {
        Ok(o) => o,
        Err(Status::NotFound) => Vec::new(),
        Err(_) => return None,
    };
    let mut out = Vec::new();
    for o in objects {
        let Some(dev) = read::ap_dev(&o.path) else {
            continue;
        };
        let phy = phy_of_dev(root, dev);
        if phy.is_empty() {
            continue;
        }
        let st: Value = bus
            .call_with_timeout(&o.path, "get_status", &(), UBUS_TIMEOUT)
            .await
            .unwrap_or_else(|_| json!({}));
        let field = |k: &str| st.get(k).cloned().unwrap_or(Value::Null);
        out.push(Ap {
            dev: dev.to_owned(),
            phy,
            freq: Num::field(&st, "freq").or(Num::ZERO),
            channel: field("channel"),
            ssid: field("ssid"),
            ..Ap::default()
        });
    }
    Some(out)
}

fn save(root: &Root, text: &str) {
    root.mkdir_all(STATE_DIR);
    if let Err(e) = root.write_atomic(STATE, text.as_bytes(), 0o644) {
        debug!("{STATE}: {e}");
    }
}

fn save_idle(root: &Root, t: i64, airtime: &Airtime) {
    let mut j = Json::new(false);
    j.obj();
    j.key("t").int(t);
    j.key("idle").bool(true);
    j.key("radios").arr();
    j.end_arr();
    airtime.write_deferred(&mut j, &[]);
    j.end_obj();
    j.raw("\n");
    save(root, j.as_str());
}

/// The service between seconds.
#[derive(Debug)]
pub struct Daemon {
    airtime: Airtime,
    release_attempts: u8,
    known: Map<String, Value>,
    radio_of: Map<String, Value>,
    cached: i64,
    wifi: WifiConfig,
    json: Json,
}

impl Default for Daemon {
    fn default() -> Self {
        Self {
            airtime: Airtime::default(),
            release_attempts: 0,
            known: Map::new(),
            radio_of: Map::new(),
            cached: 0,
            wifi: WifiConfig::default(),
            json: Json::new(false),
        }
    }
}

impl Daemon {
    /// Takes over what an earlier run left set (its state file).
    pub fn adopt(&mut self, root: &Root) {
        self.airtime
            .adopt(root.read(STATE).ok().flatten().as_deref());
    }

    /// One tick: a pass where some band is on, nothing (once idle) where
    /// none is. Returns how long until the next.
    pub async fn tick<R: Runner>(
        &mut self,
        host: &Host<R>,
        bus: &Bus,
        drv: &mut impl Driver,
    ) -> Duration {
        let root = &host.root;
        let wifi = self.wifi.get(root);
        let on = bands_on(wifi);
        // (either way: the clock may be set back)
        let watched = std::fs::metadata(root.path(WATCH))
            .is_ok_and(|m| host.now().abs_diff(m.mtime()) < WATCH_FOR);
        if !on.contains(&true) {
            // off on every band: nothing to set, and no measuring either,
            // even with the page open
            // Retry transient write failures without polling stations.
            // A departed station's files may never come back.
            const MAX_ATTEMPTS: u8 = 3;
            if self.release_attempts < MAX_ATTEMPTS {
                self.airtime.release_all(drv);
                self.airtime.radios.clear();
                save_idle(root, host.now(), &self.airtime);
                self.release_attempts = if self.airtime.stations.is_empty() {
                    MAX_ATTEMPTS
                } else {
                    self.release_attempts.saturating_add(1)
                };
            }
            return IDLE_EVERY;
        }
        self.release_attempts = 0;
        if bus.connected(Duration::from_secs(1)).await.is_ok() {
            // (either way, again)
            if host.now().abs_diff(self.cached) >= NAMES_EVERY {
                self.known = names(root);
                self.radio_of = radio_names(bus, root).await;
                self.cached = host.now();
            }
            if let Some(aps) = access_points(bus, root).await {
                let now = now_s(&*host.clock);
                let p = PassInput {
                    aps: &aps,
                    radio_of: &self.radio_of,
                    on,
                    known: &self.known,
                    now,
                    steady: Num::Dbl(host.clock.monotonic().as_secs_f64()),
                    dry: false,
                    watched,
                    wifi,
                };
                let rows = self.airtime.pass(&p, drv);
                self.json.clear();
                self.airtime.write_state(&mut self.json, now.trunc(), &rows);
                self.json.raw("\n");
                save(root, self.json.as_str());
            }
        }
        to_next_second(&*host.clock)
    }

    /// Stopping: every device back on the kernel's defaults.
    pub fn stop<R>(&mut self, host: &Host<R>, drv: &mut impl Driver) {
        self.airtime.release_all(drv);
        save_idle(&host.root, host.now(), &self.airtime);
    }
}

/// Runs the service until `stop`, then gives every device back the
/// kernel's defaults.
pub async fn run<R: Runner>(
    host: &Host<R>,
    bus: &Bus,
    drv: &mut impl Driver,
    stop: impl Future<Output = ()>,
) {
    let mut d = Daemon::default();
    d.adopt(&host.root);
    let ticks = async {
        let mut wait = Duration::from_millis(100);
        loop {
            tokio::time::sleep(wait).await;
            wait = d.tick(host, bus, drv).await;
        }
    };
    // (a tick is left only where it waits for ubus, never in the middle of
    // a pass)
    tokio::select! {
        () = stop => {}
        () = ticks => {}
    }
    d.stop(host, drv);
}

// ---- milkflint.airtime ----------------------------------------------------

fn status<R>(host: &Host<R>) -> wire::Status {
    // reading it says someone is looking: the service reads how busy each
    // channel is as well
    host.root.mkdir_all(STATE_DIR);
    drop(std::fs::write(host.root.path(WATCH), b""));
    let state = host
        .root
        .read(STATE)
        .ok()
        .flatten()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .unwrap_or(Value::Null);
    let now = host.clock.unix_secs();
    // After the clock moves back, wait for the next sample before
    // reporting a service as live.
    let age = state
        .get("t")
        .and_then(Value::as_u64)
        .and_then(|t| now.checked_sub(t));
    let idle = state.get("idle").is_some_and(truthy);
    let running = age.is_some_and(|s| s <= FRESH) && !idle;
    let radios = if running {
        state
            .get("radios")
            .filter(|r| r.is_array())
            .cloned()
            .unwrap_or_else(|| json!([]))
    } else {
        json!([])
    };
    wire::Status {
        running,
        now,
        radios,
    }
}

/// The feature's object, on this host.
pub fn objects_with<R: Runner + 'static>(host: Host<R>) -> Vec<Object> {
    let host = Arc::new(host);
    vec![Object::new("milkflint.airtime").method_on(
        &host,
        "status",
        NO_ARGS,
        |h, _, (): ()| async move { Ok::<_, HandlerError>(status(&h)) },
    )]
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
    use super::super::driver::DEBUGFS;
    use super::super::pass::station_path;
    use super::super::tests::{Fake, devices, station, write};
    use super::*;
    use milkflint_sys::{FakeClock, FakeRunner};
    use milkflint_ubus::Call;
    use milkflint_ubus::testing::FakeUbusd;

    #[tokio::test]
    async fn access_points_ubus_knows() {
        let r = rig().await;
        // one with nothing to say of itself: found all the same
        write(&r.root, "/sys/class/net/phy0-ap0/phy80211/name", "phy0\n");
        let _more = r.serve(vec![
            Object::new("hostapd.phy0-ap0"),
            Object::new("hostapd."),
        ]);
        r.has(5).await;
        let mut aps = access_points(&r.bus, &r.root).await.unwrap();
        aps.sort_by(|a, b| a.dev.cmp(&b.dev));
        let of = |a: &Ap| (a.dev.clone(), a.phy.clone(), a.freq);
        assert_eq!(aps.len(), 2);
        assert_eq!(of(&aps[0]), ("phy0-ap0".into(), "phy0".into(), Num::ZERO));
        assert_eq!(
            of(&aps[1]),
            ("phy1-ap0".into(), "phy1".into(), Num::Int(5180))
        );
        // no Wi-Fi at all: none, and that's known
        let bare = FakeUbusd::start().unwrap();
        let bus = Bus::start_at(bare.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();
        assert_eq!(access_points(&bus, &r.root).await, Some(Vec::new()));
        // without ubus it's not that there are none
        let none = Bus::start_at("/none", Vec::new());
        assert_eq!(access_points(&none, &r.root).await, None);
    }

    /// Everything is given back when the service is told to stop.
    #[tokio::test]
    async fn runs_until_its_told_to_stop() {
        let r = rig().await;
        let clock = FakeClock::new(1_800_000_000);
        let mut drv = Fake::new(&r.root);
        drv.stations = vec![station("aa:00:00:00:00:01", 1200.0, 500, Some(80))];
        let seen = async {
            while !r.root.exists(STATE) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(devices(&state(&r.root), "name"), r#""laptop""#);
        };
        run(&r.at(&clock), &r.bus, &mut drv, seen).await;
        assert_eq!(state(&r.root)["idle"], true);
        assert_eq!(drv.weights.last().unwrap().2, Num::Int(256));
        // a state that can't be written stops nothing
        std::fs::remove_dir_all(r.root.path(STATE_DIR)).unwrap();
        std::fs::write(r.root.path(STATE_DIR), "").unwrap();
        run(&r.at(&clock), &r.bus, &mut drv, std::future::ready(())).await;
        assert!(!r.root.exists(STATE));
    }

    /// Told to stop while hostapd keeps it waiting, it gives everything
    /// back at once: procd gives it five seconds.
    #[tokio::test]
    async fn stops_while_hostapd_doesnt_answer() {
        async fn never(_: Call, (): ()) -> Result<Value, HandlerError> {
            std::future::pending().await
        }
        let r = rig().await;
        write(&r.root, "/sys/class/net/phy1-ap1/phy80211/name", "phy1\n");
        let _stuck = r.serve(vec![Object::new("hostapd.phy1-ap1").method(
            "get_status",
            NO_ARGS,
            never,
        )]);
        r.has(4).await;
        write(
            &r.root,
            STATE,
            r#"{ "radios": [ { "phy": "phy1", "devices": [
            { "dev": "phy1-ap0", "mac": "aa:00:00:00:00:03", "weight": 64, "tries": 6 } ] } ] }"#,
        );
        let clock = FakeClock::new(1_800_000_000);
        let mut drv = Fake::new(&r.root);
        let soon = tokio::time::sleep(Duration::from_millis(500));
        let started = std::time::Instant::now();
        run(&r.at(&clock), &r.bus, &mut drv, soon).await;
        assert!(started.elapsed() < Duration::from_secs(3));
        assert_eq!(drv.weights.last().unwrap().2, Num::Int(256));
        assert_eq!(state(&r.root)["idle"], true);
    }

    /// What the driver refuses is asked for again, and the page isn't told
    /// it was set.
    #[tokio::test]
    async fn tries_and_pacing_the_driver_refuses() {
        let r = rig().await;
        let clock = FakeClock::new(1_800_000_000);
        let mac = "aa:00:00:00:00:03";
        write(
            &r.root,
            &station_path("phy1", "phy1-ap0", mac, "tx_pace"),
            "0 0 0 0\n",
        );
        let mut drv = Fake::new(&r.root);
        let mut d = Daemon::default();
        drv.refuse = Some("6\n".into());
        six_seconds(&r, &clock, &mut drv, &mut d).await;
        let s = state(&r.root);
        assert_eq!(devices(&s, "class"), r#""full" "weak""#);
        assert_eq!(devices(&s, "tries"), "0 0");
        assert_eq!(devices(&s, "pace"), "0 120");
        // (its counters read back from the driver's file as they were set)
        drv.refuse = Some("120\n".into());
        write(
            &r.root,
            &station_path("phy1", "phy1-ap0", mac, "tx_pace"),
            "0 0 0 0\n",
        );
        let _ = d.tick(&r.at(&clock), &r.bus, &mut drv).await;
        let s = state(&r.root);
        assert_eq!(devices(&s, "tries"), "0 6");
        assert_eq!(devices(&s, "pace"), "0 120");
    }

    async fn hostapd(_: Call, (): ()) -> Result<Value, HandlerError> {
        Ok(json!({ "status": "ENABLED", "ssid": "home", "freq": 5180, "channel": 36 }))
    }

    async fn wireless(_: Call, (): ()) -> Result<Value, HandlerError> {
        Ok(
            json!({ "radio1": { "up": true, "interfaces": [ { "section": "x", "ifname": "phy1-ap0" }, { "ifname": "" } ] } }),
        )
    }

    struct Rig {
        _dir: tempfile::TempDir,
        root: Root,
        fake: FakeUbusd,
        _server: Bus,
        bus: Bus,
    }

    impl Rig {
        /// The router with its time by `clock`; no program is run.
        fn at(&self, clock: &FakeClock) -> Host<FakeRunner> {
            Host::new(self.root.clone(), FakeRunner::new(), clock.clone())
        }

        fn serve(&self, objects: Vec<Object>) -> Bus {
            Bus::start_at(self.fake.path(), objects)
        }

        /// Until `n` objects are registered.
        async fn has(&self, n: usize) {
            for _ in 0..500 {
                if self.fake.objects().len() == n {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("not {n}: {:?}", self.fake.objects());
        }
    }

    async fn rig() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        write(&root, "/sys/class/net/phy1-ap0/phy80211/name", "phy1\n");
        write(
            &root,
            "/tmp/dhcp.leases",
            "1796021727 AA:00:00:00:00:01 192.168.1.159 laptop 01:aa\n1796021727 aa:00:00:00:00:02 192.168.1.160 * 01:aa\n",
        );
        write(
            &root,
            "/etc/config/dhcp",
            "config host\n\toption name 'tv'\n\toption mac 'aa:00:00:00:00:03 AA:00:00:00:00:04'\n",
        );
        write(
            &root,
            "/etc/config/milkflint",
            "config wifi 'wifi'\n\toption airtime_5g '1'\n",
        );
        let aql = format!("{DEBUGFS}/phy1/aql_txq_limit");
        write(
            &root,
            &aql,
            "AC\tAQL limit low\tAQL limit high\nVO\t5000\t\t12000\nVI\t5000\t\t12000\nBE\t5000\t\t12000\nBK\t5000\t\t12000\n",
        );
        for mac in ["aa:00:00:00:00:01", "aa:00:00:00:00:03"] {
            for f in ["aql", "tx_tries"] {
                write(&root, &station_path("phy1", "phy1-ap0", mac, f), "");
            }
        }
        let fake = FakeUbusd::start().unwrap();
        let server = Bus::start_at(
            fake.path(),
            vec![
                Object::new("hostapd.phy1-ap0").method("get_status", NO_ARGS, hostapd),
                // an access point on no radio: left out
                Object::new("hostapd.ghost0").method("get_status", NO_ARGS, hostapd),
                Object::new("network.wireless").method("status", NO_ARGS, wireless),
            ],
        );
        server.connected(Duration::from_secs(5)).await.unwrap();
        let bus = Bus::start_at(fake.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();
        let r = Rig {
            _dir: dir,
            root,
            fake,
            _server: server,
            bus,
        };
        r.has(3).await;
        r
    }

    fn state(root: &Root) -> Value {
        serde_json::from_str(&root.read(STATE).unwrap().unwrap()).unwrap()
    }

    /// Six seconds of a good link and a weak one.
    async fn six_seconds(r: &Rig, clock: &FakeClock, drv: &mut Fake, d: &mut Daemon) {
        let mut packets = 0;
        for i in 0..6 {
            packets += 500;
            drv.stations = vec![
                station("aa:00:00:00:00:01", 1200.0, packets, Some(256)),
                station("aa:00:00:00:00:03", 6.0, packets, Some(256)),
            ];
            let wait = d.tick(&r.at(clock), &r.bus, drv).await;
            assert!(wait <= Duration::from_millis(1020), "{wait:?}");
            if i == 0 {
                // the first second: everyone full, names and the radio known
                let s = state(&r.root);
                assert_eq!(s["t"], 1_800_000_000);
                let radio = &s["radios"][0];
                assert_eq!(
                    (&radio["phy"], &radio["radio"], &radio["band"], &radio["on"]),
                    (&json!("phy1"), &json!("radio1"), &json!("5g"), &json!(true))
                );
                assert_eq!(devices(&s, "name"), r#""laptop" "tv""#);
                assert_eq!(devices(&s, "class"), r#""full" "full""#);
                // nobody looking: the channel isn't read
                assert_eq!(
                    (&radio["width"], &radio["noise"]),
                    (&Value::Null, &Value::Null)
                );
            }
            clock.advance(Duration::from_secs(1));
        }
    }

    #[tokio::test]
    async fn the_service_on_off_and_back() {
        let r = rig().await;
        let clock = FakeClock::new(1_800_000_000);
        let mut drv = Fake::new(&r.root);
        let mut d = Daemon::default();
        six_seconds(&r, &clock, &mut drv, &mut d).await;
        let s = state(&r.root);
        assert_eq!(devices(&s, "class"), r#""full" "weak""#);
        // the weak one's weight set (the kernel shows it a second later),
        // its queue allowance narrowed and its tries cut
        assert!(
            drv.weights
                .iter()
                .any(|(_, mac, w)| mac == "aa:00:00:00:00:03" && *w == Num::Int(80)),
            "{:?}",
            drv.weights
        );
        assert_eq!(devices(&s, "narrowed"), "false true");
        assert_eq!(devices(&s, "tries"), "0 6");
        let weak = |f: &str| {
            r.root
                .read(station_path("phy1", "phy1-ap0", "aa:00:00:00:00:03", f))
                .unwrap()
                .unwrap()
        };
        assert_eq!(weak("aql"), "limit 3 1500 2500\n");
        assert_eq!(weak("tx_tries"), "6\n");
        assert_eq!(s["radios"][0]["history"].as_array().unwrap().len(), 6);

        // someone looks: the channel too
        write(&r.root, WATCH, "");
        std::fs::File::open(r.root.path(WATCH))
            .unwrap()
            .set_modified(
                std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(clock.unix_secs()),
            )
            .unwrap();
        let _ = d.tick(&r.at(&clock), &r.bus, &mut drv).await;
        let s = state(&r.root);
        assert_eq!(
            (&s["radios"][0]["width"], &s["radios"][0]["noise"]),
            (&json!(80), &json!(-95))
        );
        assert_eq!(s["radios"][0]["channels"], json!([36, 40, 44, 48]));
        // the look over, or the clock set back an hour since: not read
        for set_to in [1_800_000_026, 1_799_996_400] {
            clock.advance(Duration::from_secs(1));
            clock.set_wall(set_to);
            let _ = d.tick(&r.at(&clock), &r.bus, &mut drv).await;
            let noise = &state(&r.root)["radios"][0]["noise"];
            assert_eq!(*noise, Value::Null, "at {set_to}");
        }
        clock.advance(Duration::from_secs(1));
        clock.set_wall(1_800_000_007);

        // Replace the file as UCI does. On tmpfs a same-size rewrite can
        // have the same timestamp, leaving the previous config cached.
        r.root
            .write_atomic(
                "/etc/config/milkflint",
                b"config wifi 'wifi'\n\toption airtime_5g '0'\n",
                0o600,
            )
            .unwrap();
        // every band off: everything given back, and idle
        drv.weights.clear();
        let wait = d.tick(&r.at(&clock), &r.bus, &mut drv).await;
        assert_eq!(wait, Duration::from_secs(2));
        assert_eq!(
            drv.weights,
            vec![(
                "phy1-ap0".to_owned(),
                "aa:00:00:00:00:03".to_owned(),
                Num::Int(256)
            )]
        );
        assert_eq!(weak("aql"), "limit 3 5000 12000\n");
        assert_eq!(weak("tx_tries"), "0\n");
        assert_eq!(
            r.root.read(STATE).unwrap().unwrap(),
            format!(
                "{{ \"t\": {}, \"idle\": true, \"radios\": [ ] }}\n",
                clock.unix_secs()
            )
        );

        // off on every band, the page open: nothing measured at all
        let asked = drv.asked;
        for _ in 0..3 {
            clock.advance(Duration::from_secs(2));
            write(&r.root, WATCH, "");
            let _ = d.tick(&r.at(&clock), &r.bus, &mut drv).await;
        }
        assert_eq!(drv.asked, asked);
        assert!(drv.weights.len() == 1 && drv.files.log.len() <= 6);

        // on again (a change saved but not committed counts, as libuci's)
        write(
            &r.root,
            "/tmp/.uci/milkflint",
            "milkflint.wifi.airtime_5g='1'\n",
        );
        let _ = d.tick(&r.at(&clock), &r.bus, &mut drv).await;
        let s = state(&r.root);
        assert_eq!(s.get("idle"), None);
        // the history started over
        assert_eq!(s["radios"][0]["history"].as_array().unwrap().len(), 1);
        assert!(drv.asked > asked);
    }

    #[tokio::test]
    async fn a_clock_set_back_doesnt_stop_the_names() {
        let r = rig().await;
        let mut drv = Fake::new(&r.root);
        drv.stations = vec![station("aa:00:00:00:00:05", 1200.0, 0, Some(256))];
        let mut d = Daemon::default();
        let _ = d
            .tick(&r.at(&FakeClock::new(1_800_000_000)), &r.bus, &mut drv)
            .await;
        assert_eq!(devices(&state(&r.root), "name"), "null");
        write(
            &r.root,
            "/tmp/dhcp.leases",
            "1796021727 aa:00:00:00:00:05 192.168.1.161 phone 01:aa\n",
        );
        // the time servers put it an hour back
        let _ = d
            .tick(&r.at(&FakeClock::new(1_799_996_400)), &r.bus, &mut drv)
            .await;
        assert_eq!(devices(&state(&r.root), "name"), r#""phone""#);
    }

    /// The second between two passes is a second, whatever the time
    /// servers do to the clock: a weak device keeps its share, and its
    /// figures are that second's.
    #[tokio::test]
    async fn a_second_is_a_second_when_the_clock_is_set() {
        let r = rig().await;
        let clock = FakeClock::new(1_800_000_000);
        let mut drv = Fake::new(&r.root);
        let mut d = Daemon::default();
        six_seconds(&r, &clock, &mut drv, &mut d).await;
        let judged = |s: &Value| ["class", "tries", "tx_mbit"].map(|f| devices(s, f));
        let before = judged(&state(&r.root));
        assert_eq!(before[0], r#""full" "weak""#);
        for (packets, set_to) in [(3500, 1_799_996_400), (4000, 1_800_086_400)] {
            clock.set_wall(set_to);
            drv.stations = vec![
                station("aa:00:00:00:00:01", 1200.0, packets, Some(256)),
                station("aa:00:00:00:00:03", 6.0, packets, Some(256)),
            ];
            let _ = d.tick(&r.at(&clock), &r.bus, &mut drv).await;
            let s = state(&r.root);
            assert_eq!(s["t"], set_to);
            assert_eq!(judged(&s), before, "the clock set to {set_to}");
            clock.advance(Duration::from_secs(1));
        }
    }

    #[tokio::test]
    async fn what_an_earlier_run_left_set_is_given_back() {
        let r = rig().await;
        let clock = FakeClock::new(1_800_000_000);
        let mut drv = Fake::new(&r.root);
        // killed while it had narrowed a device that has left since
        write(
            &r.root,
            STATE,
            r#"{ "t": 5, "radios": [ { "phy": "phy1", "devices": [
            { "dev": "phy1-ap0", "mac": "aa:00:00:00:00:03", "weight": 64, "narrowed": true, "tries": 6, "pace": 0 },
            { "dev": "phy1-ap0", "mac": "aa:00:00:00:00:01", "weight": 256, "narrowed": false, "tries": 0, "pace": 0 },
            { "dev": "", "mac": "aa:00:00:00:00:09", "weight": 32 } ] } ] }"#,
        );
        write(&r.root, "/etc/config/milkflint", "config wifi 'wifi'\n");
        let mut d = Daemon::default();
        d.adopt(&r.root);
        let _ = d.tick(&r.at(&clock), &r.bus, &mut drv).await;
        assert_eq!(
            drv.weights,
            vec![(
                "phy1-ap0".to_owned(),
                "aa:00:00:00:00:03".to_owned(),
                Num::Int(256)
            )]
        );
        let weak = |f: &str| {
            r.root
                .read(station_path("phy1", "phy1-ap0", "aa:00:00:00:00:03", f))
                .unwrap()
                .unwrap()
        };
        assert_eq!(weak("aql"), "limit 3 5000 12000\n");
        assert_eq!(weak("tx_tries"), "0\n");
        assert_eq!(state(&r.root)["idle"], true);
    }

    #[tokio::test]
    async fn idle_retries_only_rejected_queues_even_across_restart() {
        let r = rig().await;
        let clock = FakeClock::new(1_800_000_000);
        write(&r.root, "/etc/config/milkflint", "config wifi 'wifi'\n");
        let mut d = Daemon::default();
        d.airtime.adopt(Some(
            r#"{"radios":[{"phy":"phy1","devices":[
            {"dev":"phy1-ap0","mac":"aa:00:00:00:00:03","weight":64,"narrowed":true,"tries":6}
        ]}]}"#,
        ));
        let mut drv = Fake::new(&r.root);
        drv.refuse = Some("limit 3".into());
        d.stop(&r.at(&clock), &mut drv);
        let saved = state(&r.root);
        assert_eq!(saved["idle"], true);
        assert_eq!(
            saved["deferred"][0]["devices"][0]["aql_pending"],
            json!([false, true])
        );
        assert_eq!(drv.files.log.len(), 2);
        let mut restarted = Daemon::default();
        restarted.adopt(&r.root);
        let _ = restarted.tick(&r.at(&clock), &r.bus, &mut drv).await;
        assert!(state(&r.root).get("deferred").is_some());
        drv.refuse = None;
        let _ = restarted.tick(&r.at(&clock), &r.bus, &mut drv).await;
        assert!(state(&r.root).get("deferred").is_none());
        assert_eq!(drv.weights.len(), 1);
        assert_eq!(drv.files.log.len(), 3);
        assert_eq!(drv.files.log[2][1], "limit 3 5000 12000\n");
        assert_eq!(drv.asked, 0);
    }

    /// A second its radio can't be read: a device with nothing but a smaller
    /// share is still in the state, for a run after this one to give back.
    #[tokio::test]
    async fn a_share_alone_is_remembered_while_the_radio_cant_be_read() {
        let r = rig().await;
        let clock = FakeClock::new(1_800_000_000);
        let mut d = Daemon::default();
        d.airtime.adopt(Some(
            r#"{"radios":[{"phy":"phy1","devices":[
            {"dev":"phy1-ap0","mac":"aa:00:00:00:00:03","weight":160,"narrowed":false,"tries":0,"pace":0}
        ]}]}"#,
        ));
        let mut drv = Fake::new(&r.root);
        drv.dump_failed = true;
        let _ = d.tick(&r.at(&clock), &r.bus, &mut drv).await;
        let kept = &state(&r.root)["deferred"][0]["devices"][0];
        assert_eq!(
            (&kept["mac"], &kept["weight"]),
            (&json!("aa:00:00:00:00:03"), &json!(160))
        );
        assert_eq!(drv.weights, Vec::new());
    }

    #[tokio::test]
    async fn a_device_that_left_owes_nothing() {
        let r = rig().await;
        let clock = FakeClock::new(1_800_000_000);
        let mut d = Daemon::default();
        // one still there whose write is refused, one whose files went
        // with it
        d.airtime.adopt(Some(
            r#"{"radios":[{"phy":"phy1","devices":[
            {"dev":"phy1-ap0","mac":"aa:00:00:00:00:03","weight":256,"narrowed":false,"tries":6},
            {"dev":"phy1-ap0","mac":"aa:00:00:00:00:09","weight":64,"narrowed":true,"tries":6,"pace":120}
        ]}]}"#,
        ));
        let mut drv = Fake::new(&r.root);
        drv.refuse = Some("0".into());
        d.stop(&r.at(&clock), &mut drv);
        let saved = state(&r.root);
        let deferred = saved["deferred"].as_array().unwrap();
        assert_eq!(deferred.len(), 1);
        assert_eq!(deferred[0]["devices"][0]["mac"], "aa:00:00:00:00:03");
        assert_eq!(drv.files.log.len(), 0);
    }

    #[tokio::test]
    async fn stopping_gives_everything_back() {
        let r = rig().await;
        let clock = FakeClock::new(1_800_000_000);
        let mut drv = Fake::new(&r.root);
        drv.stations = vec![station("aa:00:00:00:00:03", 6.0, 0, Some(256))];
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let stop = async move {
            drop(rx.await);
        };
        let stopper = async move {
            tokio::time::sleep(Duration::from_millis(400)).await;
            let _ = tx.send(());
        };
        let host = r.at(&clock);
        let ((), ()) = tokio::join!(run(&host, &r.bus, &mut drv, stop), stopper);
        assert_eq!(state(&r.root)["idle"], true);
        assert!(drv.asked >= 1);
    }

    #[test]
    fn a_device_with_a_section_on_each_network_keeps_its_first_name() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        write(
            &root,
            "/tmp/dhcp.leases",
            "1796021727 02:00:00:00:00:05 192.168.9.130 nas-lease 01:aa\n",
        );
        write(
            &root,
            "/etc/config/dhcp",
            "config host\n\toption name 'nas'\n\tlist mac '02:00:00:00:00:05'\n\toption ip '192.168.1.20'\n\
             config host\n\tlist mac '02:00:00:00:00:05'\n\toption ip '192.168.9.20'\n\
             config host\n\toption name 'other'\n\tlist mac '02:00:00:00:00:05'\n\toption ip '10.20.0.20'\n",
        );
        assert_eq!(names(&root).get("02:00:00:00:00:05"), Some(&json!("nas")));
    }

    #[tokio::test]
    async fn the_names_the_radios_and_the_access_points() {
        let r = rig().await;
        let names = names(&r.root);
        assert_eq!(names.get("aa:00:00:00:00:01"), Some(&json!("laptop")));
        assert_eq!(names.get("aa:00:00:00:00:02"), None);
        assert_eq!(names.get("aa:00:00:00:00:04"), Some(&json!("tv")));
        assert_eq!(
            radio_names(&r.bus, &r.root).await,
            json!({ "phy1": "radio1" }).as_object().cloned().unwrap()
        );
        let aps = access_points(&r.bus, &r.root).await.unwrap();
        assert_eq!(aps.len(), 1);
        assert_eq!(
            (
                aps[0].dev.as_str(),
                aps[0].phy.as_str(),
                aps[0].freq,
                &aps[0].ssid
            ),
            ("phy1-ap0", "phy1", Num::Int(5180), &json!("home"))
        );
    }

    // ---- milkflint.airtime -------------------------------------------

    async fn status_of(root: &Root, now: u64) -> Value {
        let fake = FakeUbusd::start().unwrap();
        let host = Host::new(root.clone(), FakeRunner::new(), FakeClock::new(now));
        let server = Bus::start_at(fake.path(), objects_with(host));
        server.connected(Duration::from_secs(5)).await.unwrap();
        let client = Bus::start_at(fake.path(), Vec::new());
        client.connected(Duration::from_secs(5)).await.unwrap();
        for _ in 0..50 {
            if !fake.objects().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        client
            .call("milkflint.airtime", "status", &json!({}))
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn unreadable_settings_during_a_reload_do_not_turn_airtime_off() {
        let r = rig().await;
        let clock = FakeClock::new(1_800_000_000);
        let mut drv = Fake::new(&r.root);
        let mut d = Daemon::default();
        let config = "/etc/config/milkflint";
        let host = r.at(&clock);
        let _ = d.tick(&host, &r.bus, &mut drv).await;
        assert_eq!(state(&r.root)["radios"][0]["on"], true);
        // A broken replacement is not a request to release the queues.
        write(&r.root, config, "config wifi 'unterminated\n");
        for _ in 0..2 {
            clock.advance(Duration::from_secs(1));
            let _ = d.tick(&host, &r.bus, &mut drv).await;
            assert_eq!(state(&r.root)["radios"][0]["on"], true);
        }
        write(&r.root, config, "config wifi wifi\noption airtime_5g 0\n");
        let _ = d.tick(&host, &r.bus, &mut drv).await;
        assert_eq!(state(&r.root)["idle"], true);
    }

    #[tokio::test]
    async fn status_says_whether_it_runs_and_what_it_sees() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path("/tmp")).unwrap();
        let now = 1_800_000_000;
        // nothing yet (and /tmp/milkflint made, the look noted)
        assert_eq!(
            status_of(&root, now).await,
            json!({ "running": false, "now": now, "radios": [] })
        );
        assert_eq!(root.read(WATCH).unwrap().as_deref(), Some(""));
        let fresh = |t: i64, extra: &str| write(&root, STATE, &format!("{{ \"t\": {t}{extra} }}"));
        fresh(1_800_000_000 - 5, r#", "radios": [ { "phy": "phy1" } ]"#);
        assert_eq!(
            status_of(&root, now).await["radios"],
            json!([{ "phy": "phy1" }])
        );
        fresh(1_800_000_000 - 6, r#", "radios": [ 1 ]"#);
        assert_eq!(status_of(&root, now).await["running"], false);
        // A clock correction must not make the last sample look live for
        // the next hour, even if the service has since stopped.
        for t in [1_800_003_600, i64::MAX, i64::MIN] {
            fresh(t, r#", "radios": [ { "phy": "phy1" } ]"#);
            assert_eq!(
                status_of(&root, now).await,
                json!({ "running": false, "now": now, "radios": [] })
            );
        }
        fresh(1_800_000_000, r#", "radios": {}"#);
        assert_eq!(status_of(&root, now).await["radios"], json!([]));
        fresh(1_800_000_000, r#", "idle": true, "radios": [ ]"#);
        assert_eq!(status_of(&root, now).await["running"], false);
        fresh(1_800_000_000, "");
        assert_eq!(
            status_of(&root, now).await,
            json!({ "running": true, "now": now, "radios": [] })
        );
        write(
            &root,
            STATE,
            r#"{ "t": 18446744073709551615, "radios": [ 1 ] }"#,
        );
        assert_eq!(status_of(&root, now).await["running"], false);
        write(&root, STATE, r#"{ "t": 1800000000.0, "radios": [ 1 ] }"#);
        assert_eq!(status_of(&root, now).await["running"], false);
        write(&root, STATE, "{ \"t\": 18");
        assert_eq!(status_of(&root, now).await["running"], false);
        // the look is noted each time (the service reads the channel while
        // someone looks)
        let seen = std::fs::metadata(root.path(WATCH))
            .unwrap()
            .modified()
            .unwrap();
        std::fs::File::open(root.path(WATCH))
            .unwrap()
            .set_modified(std::time::SystemTime::UNIX_EPOCH)
            .unwrap();
        let _ = status_of(&root, now).await;
        assert!(
            std::fs::metadata(root.path(WATCH))
                .unwrap()
                .modified()
                .unwrap()
                >= seen
        );
    }
}
