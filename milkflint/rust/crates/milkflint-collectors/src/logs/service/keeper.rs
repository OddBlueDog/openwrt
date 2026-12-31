//! `logs-keeper` (procd service `milkflint-logs`): the logs' writer.
//!
//! It follows the system log and keeps up to four logs, as the init script's arguments say (`persist=1
//! wifi=1 channel=1 mu=1 rrm=1 net=1 counters=0 snapshot=0 dns=0 size=3
//! interval=10`): the whole system log on the router's storage, the Wi-Fi
//! log, the debug log and the DNS log. Replaces the ucode
//! `features/logs/bin/logs-keeper`; `features/logs/init` documents what
//! each log holds.
//!
//! Each line of the system log is sorted with plain byte code
//! ([`crate::logs::model::lines`]), written with one `write` and no
//! allocation of its own; every `interval` seconds a tick samples the
//! devices, the radios and the counters. A log reaching half its size
//! becomes `<file>.old`.

use std::collections::HashMap;
use std::io::Write as _;
use std::ops::Deref;
use std::sync::Arc;
use std::time::Duration;

use crate::append;
use crate::logs::stations::StationSource;
use crate::told::Told;
use milkflint_core::ucjson;
use milkflint_sys::{Cmd, Host, Output, Runner, SystemRunner, Tz, wifi_quiet};
use milkflint_ubus::{Bus, Notice};
use serde_json::{Map, Value};
use tracing::warn;

use super::super::model::cake::Cake;
use super::super::model::debug::{Softnet, Wan};
use super::super::model::dns::Dns;
use super::super::model::fmt::{int_of, span};
use super::super::model::lines::{
    WifiLines, banip_drop, dns_service, fw_trouble, notable, stamped, tagged,
};
use super::super::model::net::Net;
use super::super::model::rrm::{Beacon, beacon};
use super::super::model::wifi::{Counters, Mu, Survey};
use super::sample::{Ask, Radio, StationSample};
use super::{DISK, LOGREAD, RAM};

/// The keeper's own state: what each log already has from this boot.
pub const STATE: &str = "/tmp/milkflint-logs/keeper.json";
/// The ucode keeper's 802.11k subscriber's pids (cleaned up at start).
const RRM_PID: &str = "/tmp/milkflint-logs/rrm-subscribe.pid";
/// Its replies' file.
const RRM_EVENTS: &str = "/tmp/milkflint-logs/rrm-events";
/// After a firmware-trouble line, no firmware queries for this long.
pub const QUIET_S: i64 = 120;
/// The Network Quality probe's file.
pub const NETQUALITY: &str = "/tmp/milkflint/netquality.json";
/// mac80211's debugfs.
pub const DEBUGFS: &str = "/sys/kernel/debug/ieee80211";
/// The DHCP leases (device names).
pub const LEASES: &str = "/tmp/dhcp.leases";
/// The board's ports by role.
const PORTS: &str = "/usr/libexec/milkflint/ports";
/// How often a changed state file is written at most (and at every tick,
/// and when the keeper stops).
const STATE_EVERY: Duration = Duration::from_secs(1);

/// The settings, as the init script passes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "the switches")]
pub struct Args {
    /// The system log on the router's storage, and the other logs there.
    pub persist: bool,
    /// The Wi-Fi log.
    pub wifi: bool,
    /// How busy the channel was (with `wifi`).
    pub channel: bool,
    /// The MU/OFDMA counters (with `wifi`).
    pub mu: bool,
    /// The 802.11k requests (with `wifi`).
    pub rrm: bool,
    /// The Network Quality rounds (with `wifi`).
    pub net: bool,
    /// The debug log's counters.
    pub counters: bool,
    /// The debug log's snapshots.
    pub snapshot: bool,
    /// The DNS log.
    pub dns: bool,
    /// Half a log's size, bytes.
    pub half: u64,
    /// Seconds between samples.
    pub interval: u64,
}

impl Args {
    /// From `name=value` arguments (others ignored, the last of a name
    /// counts).
    pub fn parse(argv: &[String]) -> Self {
        let mut given: HashMap<&str, &str> = HashMap::new();
        for a in argv {
            if let Some((k, v)) = a.split_once('=')
                && !k.is_empty()
                && k.bytes().all(|b| b.is_ascii_lowercase())
            {
                let _ = given.insert(k, v);
            }
        }
        let is_one = |k: &str| given.get(k) == Some(&"1");
        let not_zero = |k: &str| given.get(k) != Some(&"0");
        // int(args[name] ?? fallback), in range, else the fallback
        let setting = |k: &str, fallback: i64, lo: i64, hi: i64| -> i64 {
            given
                .get(k)
                .map_or(Some(fallback), |v| int_of(v.as_bytes()))
                .filter(|v| (lo..=hi).contains(v))
                .unwrap_or(fallback)
        };
        let wifi = is_one("wifi");
        let half = u64::try_from(setting("size", 3, 1, 100))
            .unwrap_or(3)
            .saturating_mul(1024 * 1024 / 2);
        Self {
            persist: is_one("persist"),
            wifi,
            channel: wifi && not_zero("channel"),
            mu: wifi && not_zero("mu"),
            rrm: wifi && not_zero("rrm"),
            net: wifi && not_zero("net"),
            counters: is_one("counters"),
            snapshot: is_one("snapshot"),
            dns: is_one("dns"),
            half,
            interval: u64::try_from(setting("interval", 10, 2, 300)).unwrap_or(10),
        }
    }

    /// Anything to sample every interval.
    pub const fn sampling(&self) -> bool {
        self.wifi || self.counters || self.snapshot || self.dns
    }
}

/// A log file: lines appended, moved to `<path>.old` once it reaches half
/// the log's size.
#[derive(Debug)]
pub(crate) struct LogFile {
    path: std::path::PathBuf,
    fd: Option<std::fs::File>,
    size: u64,
    half: u64,
    buf: Vec<u8>,
}

impl LogFile {
    fn new(path: std::path::PathBuf, half: u64) -> Self {
        Self {
            path,
            fd: None,
            size: 0,
            half,
            buf: Vec::with_capacity(512),
        }
    }

    fn open(&mut self) {
        self.fd = append::open(&self.path).ok();
        self.size = std::fs::metadata(&self.path).map_or(0, |m| m.len());
    }

    /// Appends the line made of `parts`, with one write. A line that can't
    /// be written is lost, and the next one tries the file again.
    pub(crate) fn write(&mut self, parts: &[&[u8]]) {
        self.buf.clear();
        for p in parts {
            self.buf.extend_from_slice(p);
        }
        self.buf.push(b'\n');
        let len = u64::try_from(self.buf.len()).unwrap_or(u64::MAX);
        if self.fd.is_none() {
            self.open();
        }
        if self.size > 0 && self.size.saturating_add(len) > self.half {
            let mut old = self.path.clone().into_os_string();
            old.push(".old");
            if std::fs::rename(&self.path, old).is_err() {
                // it can't be kept: the storage isn't filled with it
                drop(std::fs::remove_file(&self.path));
            }
            self.open();
        }
        let file = self.fd.as_mut();
        if file.is_some_and(|f| f.write_all(&self.buf).is_ok()) {
            self.size = self.size.saturating_add(len);
        } else {
            self.fd = None;
        }
    }
}

/// A log and what it already had from this boot.
#[derive(Debug)]
pub(crate) struct Target {
    /// Its path (the state file's key).
    pub(crate) path: String,
    pub(crate) file: LogFile,
    /// The last line's time (ms) it had when this started: the RAM
    /// buffer's lines up to it aren't written again.
    since: i64,
    fresh: bool,
}

/// The bounded jobs' slot (tc and ethtool, which need the kernel's network
/// lock): one at a time; one that hasn't finished stops new ones.
#[derive(Debug, Default)]
pub(crate) struct Job {
    pub(crate) pending: Option<tokio::task::JoinHandle<HashMap<String, Output>>>,
    /// Since when (by the steady clock) they haven't answered.
    pub(crate) stuck: Option<i64>,
}

/// What the keeper needs from the system.
#[derive(Debug)]
pub struct Env<R = SystemRunner> {
    /// Files, programs and time.
    pub host: Host<R>,
    /// ubus.
    pub bus: Bus,
    /// The Wi-Fi station table.
    pub stations: Arc<dyn StationSource>,
    /// A snapshot's load window (1 s).
    pub measure: Duration,
}

impl<R> Deref for Env<R> {
    type Target = Host<R>;

    fn deref(&self) -> &Host<R> {
        &self.host
    }
}

/// The counters at the last tick (the debug log).
#[derive(Debug, Clone, Default)]
pub(crate) struct Tick {
    pub(crate) t: f64,
    pub(crate) cpu: Vec<(String, super::super::model::debug::Cpu)>,
    pub(crate) irq: Vec<(String, super::super::model::debug::Irq)>,
    pub(crate) thr: Vec<(String, (String, i64))>,
    pub(crate) sn: Vec<Softnet>,
    pub(crate) ifs: Vec<(String, super::super::model::debug::Hop)>,
}

/// Once a minute: the WAN port's link, the WAN, the services.
#[derive(Debug, Clone, Default)]
pub(crate) struct Slow {
    pub(crate) carrier: Option<i64>,
    pub(crate) timeouts: Option<i64>,
    pub(crate) speed: Option<String>,
    pub(crate) wan: Vec<(String, Wan)>,
    pub(crate) svc: Vec<(String, i64)>,
}

/// 802.11k's state.
#[derive(Debug, Default)]
pub(crate) struct Rrm {
    /// Per interface: each device's RM Enabled Capabilities' first byte.
    pub(crate) caps: HashMap<String, HashMap<String, i64>>,
    /// Per device: when it was last asked, on which interface, why.
    pub(crate) asked: HashMap<String, (i64, String)>,
    /// Link measurement reports since the last sample.
    pub(crate) events: Vec<Value>,
}

/// The keeper.
#[derive(Debug)]
pub struct Keeper<R: Runner + 'static> {
    pub(crate) env: Env<R>,
    pub(crate) args: Args,
    pub(crate) wan: String,
    pub(crate) ifb: String,
    start_ms: i64,
    pub(crate) tz: Tz,
    state: Map<String, Value>,
    state_dirty: bool,
    /// (the warning is a line of the log it's keeping)
    state_told: Told,
    state_saved: Duration,
    pub(crate) system: Option<Target>,
    pub(crate) wifi_log: Option<Target>,
    pub(crate) debug_log: Option<Target>,
    pub(crate) dns_log: Option<Target>,
    wifi_lines: WifiLines,
    /// The beacon reports since the last sample, each once.
    pub(crate) beacons: Vec<Beacon>,
    dns: Option<Dns>,
    pub(crate) quiet_until: i64,
    pub(crate) names: HashMap<String, String>,
    net: Net,
    pub(crate) prev: HashMap<String, Counters>,
    pub(crate) stations: Vec<StationSample>,
    pub(crate) noises: HashMap<String, Option<i64>>,
    pub(crate) radios: Vec<Radio>,
    pub(crate) to_ask: Vec<Ask>,
    pub(crate) signals: HashMap<String, Option<i64>>,
    pub(crate) homes: HashMap<String, String>,
    pub(crate) job: Job,
    pub(crate) cnt: Option<Tick>,
    pub(crate) cake_prev: Option<Cake>,
    pub(crate) slow: Option<Slow>,
    pub(crate) last_snapshot: i64,
    pub(crate) rrm: Rrm,
    pub(crate) chan_prev: HashMap<String, Survey>,
    pub(crate) mu_prev: HashMap<String, Mu>,
    ticks: u64,
    pub(crate) net_threads: Vec<String>,
    pub(crate) eth_queues: Option<Vec<String>>,
    dns_out: Vec<(&'static str, Vec<u8>)>,
}

impl<R: Runner + 'static> Drop for Keeper<R> {
    fn drop(&mut self) {
        if let Some(h) = self.job.pending.take() {
            h.abort();
        }
        if self.state_dirty {
            self.save_state();
        }
    }
}

/// A log's last line's time in the state (its key is there from the
/// start: no allocation per line).
fn mark(state: &mut Map<String, Value>, target: Option<&Target>, ms: i64) {
    if let Some(slot) = target.and_then(|t| state.get_mut(&t.path)) {
        *slot = Value::from(ms);
    }
}

/// The WAN port (`ports wan`: eth1 on the GL-MT6000), whose link, queues
/// and CAKE the debug counters follow; eth1 when it says nothing usable.
async fn wan_port<R: Runner>(host: &Host<R>) -> String {
    let out = host
        .run(Cmd::new(PORTS).arg("wan").timeout(Duration::from_secs(10)))
        .await
        .map_or_else(Vec::new, |o| o.stdout);
    let dev = super::super::model::fmt::trim(&out);
    if !dev.is_empty()
        && dev
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
    {
        String::from_utf8_lossy(dev).into_owned()
    } else {
        "eth1".to_owned()
    }
}

impl<R: Runner + 'static> Keeper<R> {
    /// The time now, as logread writes it.
    pub(crate) fn stamp(&self) -> String {
        self.tz.local(self.now()).ctime()
    }

    /// Epoch seconds.
    pub(crate) fn now(&self) -> i64 {
        self.env.now()
    }

    /// Epoch milliseconds, as the system log's lines have them.
    fn now_ms(&self) -> i64 {
        i64::try_from(self.env.clock.unix_millis()).unwrap_or(i64::MAX)
    }

    /// Monotonic seconds (ucode's `clock(true)`).
    pub(crate) fn mono(&self) -> f64 {
        self.env.clock.monotonic().as_secs_f64()
    }

    /// A Wi-Fi log line (`wifi-stats`).
    pub(crate) fn wifi_line(&mut self, level: &str, text: &str) {
        let stamp = self.stamp();
        if let Some(w) = self.wifi_log.as_mut() {
            w.file.write(&[
                stamp.as_bytes(),
                b" daemon.",
                level.as_bytes(),
                b" wifi-stats: ",
                text.as_bytes(),
            ]);
        }
    }

    /// A debug log line.
    pub(crate) fn debug_line(&mut self, level: &str, tag: &str, text: &str) {
        let stamp = self.stamp();
        if let Some(d) = self.debug_log.as_mut() {
            d.file.write(&[
                stamp.as_bytes(),
                b" daemon.",
                level.as_bytes(),
                b" ",
                tag.as_bytes(),
                b": ",
                text.as_bytes(),
            ]);
        }
    }

    fn uptime(&self) -> String {
        let up = self.bytes_of("/proc/uptime");
        let first = up.split(|b| *b == b' ').next().unwrap_or_default();
        span(int_of(first).unwrap_or(0))
    }

    fn target(&mut self, path: String) -> Target {
        let since = self.state.get(&path).and_then(Value::as_i64);
        let fresh = since.is_none();
        if fresh {
            let _ = self.state.insert(path.clone(), Value::from(0));
        }
        Target {
            file: LogFile::new(self.env.root.path(&path), self.args.half),
            path,
            since: since.unwrap_or(0),
            fresh,
        }
    }

    /// Writes the state file (`{ "<log path>": <ms of its last line> }`).
    pub(crate) fn save_state(&mut self) {
        let text = ucjson::to_string(&Value::Object(self.state.clone()));
        let saved = self.env.root.write_atomic(STATE, text.as_bytes(), 0o644);
        self.state_told.say(STATE, saved);
        self.state_dirty = false;
        self.state_saved = self.env.clock.monotonic();
    }

    /// The ucode keeper's 802.11k subscriber (`ubus subscribe | awk`)
    /// outlived it: stopped, with its files.
    async fn legacy_rrm(&self) {
        let pids = self
            .env
            .root
            .read(RRM_PID)
            .ok()
            .flatten()
            .unwrap_or_default();
        for pid in pids.split_whitespace() {
            if pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            // only its own two programs
            let comm = self
                .env
                .root
                .read_line(format!("/proc/{pid}/comm"))
                .unwrap_or_default();
            if comm == "ubus" || comm == "awk" {
                drop(self.env.run(Cmd::new("/bin/kill").arg(pid)).await);
            }
        }
        drop(std::fs::remove_file(self.env.root.path(RRM_PID)));
        drop(std::fs::remove_file(self.env.root.path(RRM_EVENTS)));
    }

    /// Starts: the logs' headers, the state file.
    pub async fn start(env: Env<R>, args: Args) -> Self {
        let wan = wan_port(&env).await;
        let ifb = format!("ifb4{wan}");
        let now = env.now();
        drop(std::fs::create_dir_all(env.root.path(RAM)));
        if args.persist {
            drop(std::fs::create_dir_all(env.root.path(DISK)));
        }
        let state = env
            .root
            .read_bytes(STATE)
            .ok()
            .flatten()
            .and_then(|t| serde_json::from_slice::<Value>(&t).ok())
            .and_then(|v| match v {
                Value::Object(m) => Some(m),
                _ => None,
            })
            .unwrap_or_default();
        let tz = Tz::load(&env.root);
        let mut k = Self {
            wan,
            ifb,
            start_ms: now.saturating_mul(1000),
            tz,
            state,
            state_dirty: false,
            state_told: Told::default(),
            state_saved: env.clock.monotonic(),
            system: None,
            wifi_log: None,
            debug_log: None,
            dns_log: None,
            wifi_lines: WifiLines::default(),
            beacons: Vec::new(),
            dns: args.dns.then(|| Dns::new(now)),
            quiet_until: 0,
            names: HashMap::new(),
            net: Net::new(now),
            prev: HashMap::new(),
            stations: Vec::new(),
            noises: HashMap::new(),
            radios: Vec::new(),
            to_ask: Vec::new(),
            signals: HashMap::new(),
            homes: HashMap::new(),
            job: Job::default(),
            cnt: None,
            cake_prev: None,
            slow: None,
            last_snapshot: 0,
            rrm: Rrm::default(),
            chan_prev: HashMap::new(),
            mu_prev: HashMap::new(),
            ticks: 0,
            net_threads: Vec::new(),
            eth_queues: None,
            dns_out: Vec::new(),
            env,
            args,
        };
        let dir = if args.persist { DISK } else { RAM };
        if args.persist {
            k.system = Some(k.target(format!("{DISK}/system.log")));
        }
        if args.wifi {
            k.wifi_log = Some(k.target(format!("{dir}/wifi.log")));
        }
        if args.counters || args.snapshot {
            k.debug_log = Some(k.target(format!("{dir}/debug.log")));
        }
        if args.dns {
            k.dns_log = Some(k.target(format!("{dir}/dns.log")));
        }
        // (since the run before, whose lines' times are in the state)
        k.clock_set_back(k.now_ms());
        k.save_state();
        k.headers();
        let leases = k.bytes_of(LEASES);
        if let Some(d) = k.dns.as_mut() {
            d.read_hosts(&leases);
        }
        k.legacy_rrm().await;
        k
    }

    fn headers(&mut self) {
        let stamp = self.stamp();
        let up = self.uptime();
        let again = |t: &Target| if t.fresh { "started" } else { "again" };
        if let Some(sys) = self.system.as_mut().filter(|t| t.fresh) {
            let line = format!(
                "{stamp} user.notice milkflint-logs: ---- recording started, router up {up}; the lines of this boot still in RAM follow ----"
            );
            sys.file.write(&[line.as_bytes()]);
        }
        let a = self.args;
        if let Some(w) = self.wifi_log.as_mut() {
            let off: Vec<&str> = [
                (a.channel, "channel use"),
                (a.mu, "MU/OFDMA"),
                (a.rrm, "802.11k"),
                (a.net, "Network Quality"),
            ]
            .iter()
            .filter(|(on, _)| !on)
            .map(|(_, what)| *what)
            .collect();
            let without = if off.is_empty() {
                String::new()
            } else {
                format!(" (without {})", off.join(", "))
            };
            let line = format!(
                "{stamp} user.notice milkflint-logs: ---- recording {}, router up {up}: Wi-Fi events, and devices every {} s{without} ----",
                again(w),
                a.interval
            );
            w.file.write(&[line.as_bytes()]);
        }
        if let Some(d) = self.debug_log.as_mut() {
            let what: Vec<String> = [
                a.counters
                    .then(|| format!("counters every {} s", a.interval)),
                a.snapshot
                    .then(|| "a snapshot when the internet, DNS or a device stops".to_owned()),
            ]
            .into_iter()
            .flatten()
            .collect();
            let line = format!(
                "{stamp} user.notice milkflint-logs: ---- recording {}, router up {up}: {} ----",
                again(d),
                what.join(", and ")
            );
            d.file.write(&[line.as_bytes()]);
        }
        if let Some(d) = self.dns_log.as_mut() {
            let line = format!(
                "{stamp} user.notice milkflint-logs: ---- recording {}, router up {up}: lookups over 500 ms, failed or not answered, a summary every minute, and the DNS services' errors and restarts ----",
                again(d)
            );
            d.file.write(&[line.as_bytes()]);
        }
    }

    /// The Wi-Fi firmware in trouble (`what` the driver said): no firmware
    /// queries from here or the dashboard for [`QUIET_S`] after its last
    /// such line.
    fn fw_trouble(&mut self, what: &[u8]) {
        let now = self.now();
        let was = now < self.quiet_until;
        self.quiet_until = now.saturating_add(QUIET_S);
        drop(std::fs::create_dir_all(
            self.env.root.path("/tmp/milkflint"),
        ));
        let text = format!("{}\n", self.quiet_until);
        if let Err(e) = self
            .env
            .root
            .write_atomic(wifi_quiet::FILE, text.as_bytes(), 0o644)
        {
            warn!("{}: {e}", wifi_quiet::FILE);
        }
        if !was {
            let stamp = self.stamp();
            if let Some(w) = self.wifi_log.as_mut() {
                w.file.write(&[
                    stamp.as_bytes(),
                    b" daemon.warn wifi-stats: the Wi-Fi firmware is in trouble (",
                    what,
                    format!("): no firmware queries from the logs or the dashboard until {QUIET_S} s after its last such line").as_bytes(),
                ]);
            }
        }
    }

    /// One line from `logread -f -t`: `<ctime> [<epoch>.<ms>] <facility.level>
    /// <tag>: <message>`.
    pub fn on_log_line(&mut self, line: &[u8]) {
        let Some(m) = stamped(line) else {
            if let Some(sys) = self.system.as_mut() {
                sys.file.write(&[line]);
            }
            return;
        };
        let ms = int_of(m.secs)
            .unwrap_or(0)
            .saturating_mul(1000)
            .saturating_add(int_of(m.frac).unwrap_or(0));
        // from before this started, going by its time: the RAM buffer's, or
        // the clock was set back and this is the first line since
        if ms <= self.start_ms && self.now_ms() < self.start_ms {
            self.clock_set_back(ms.saturating_sub(1));
        }
        // only what happens from now on: the RAM buffer's lines are the past
        let now_on = ms > self.start_ms;
        if now_on && let Some((whole, group)) = fw_trouble(m.rest) {
            let what = group.unwrap_or(whole).to_vec();
            self.fw_trouble(&what);
        }
        let mut wrote = false;
        let t = tagged(m.rest);
        let text: [&[u8]; 3] = [m.ctime, b" ", m.rest];
        // the DNS log: lookups are timed and kept out of system.log, the
        // DNS services' lines copied
        let mut is_lookup = false;
        if let (Some(dns), Some(t)) = (self.dns.as_mut(), t.as_ref()) {
            if t.tag == b"dnsmasq" {
                let mut out = std::mem::take(&mut self.dns_out);
                is_lookup = dns.line(ms, t.msg, now_on, &mut out);
                self.dns_lines(&mut out);
                self.dns_out = out;
            }
            let since = self.dns_log.as_ref().map_or(i64::MAX, |d| d.since);
            if !is_lookup && ms > since && dns_service(t.level, t.tag, t.msg) {
                if let Some(d) = self.dns_log.as_mut() {
                    d.file.write(&text);
                }
                mark(&mut self.state, self.dns_log.as_ref(), ms);
                wrote = true;
            }
        }
        if let Some(sys) = self.system.as_mut()
            && !is_lookup
            && !banip_drop(m.rest)
            && ms > sys.since
        {
            sys.file.write(&text);
            mark(&mut self.state, self.system.as_ref(), ms);
            wrote = true;
        }
        if self.wifi_log.is_some()
            && let Some(t) = t.as_ref()
            && self.wifi_lines.is_wifi(t.tag, t.msg)
            && self.wifi_log.as_ref().is_some_and(|w| ms > w.since)
        {
            if let Some(w) = self.wifi_log.as_mut() {
                w.file.write(&text);
            }
            mark(&mut self.state, self.wifi_log.as_ref(), ms);
            wrote = true;
            // A device's scan table can have a network several times over:
            // one that says the same again takes no other's place.
            if self.args.rrm
                && self.beacons.len() < 1024
                && let Some(b) = beacon(m.rest)
                && !self.beacons.contains(&b)
            {
                self.beacons.push(b);
            }
        }
        if self.args.counters
            && now_on
            && let Some(t) = t.as_ref()
            && notable(t.tag, t.msg, self.wan.as_bytes())
            && let Some(d) = self.debug_log.as_mut()
        {
            d.file
                .write(&[m.ctime, b" daemon.warn counters: SYSLOG ", m.rest]);
        }
        if wrote {
            self.state_dirty = true;
            if self.env.clock.monotonic().saturating_sub(self.state_saved) >= STATE_EVERY {
                self.save_state();
            }
        }
    }

    /// The DNS log's own lines.
    fn dns_lines(&mut self, out: &mut Vec<(&'static str, Vec<u8>)>) {
        if out.is_empty() {
            return;
        }
        let stamp = self.stamp();
        if let Some(d) = self.dns_log.as_mut() {
            for (level, text) in out.iter() {
                d.file.write(&[
                    stamp.as_bytes(),
                    b" daemon.",
                    level.as_bytes(),
                    b" dns: ",
                    text,
                ]);
            }
        }
        out.clear();
    }

    /// A notification from hostapd: a link measurement's report is kept
    /// for the next sample.
    pub fn on_notice(&mut self, n: &Notice) {
        if n.method == "link-measurement-report"
            && self.rrm.events.len() < 1024
            && let Ok(v) = n.data::<Value>()
        {
            self.rrm.events.push(v);
        }
    }

    /// Every interval.
    pub async fn tick(&mut self) {
        let per_minute = 60_u64.checked_div(self.args.interval).unwrap_or(1).max(1);
        let minute = self.ticks.is_multiple_of(per_minute);
        self.ticks = self.ticks.saturating_add(1);
        self.tz = Tz::load(&self.env.root);
        let now = self.now();
        self.clock_set_back(self.now_ms());
        if let Some(dns) = self.dns.as_mut() {
            let mut out = std::mem::take(&mut self.dns_out);
            if dns.tick(now, &mut out) {
                let leases = self.env.root.read_bytes(LEASES).ok().flatten();
                dns.read_hosts(&leases.unwrap_or_default());
            }
            self.dns_lines(&mut out);
            self.dns_out = out;
        }
        if minute && (self.args.wifi || self.args.snapshot) {
            self.names = super::super::model::wifi::names(&self.bytes_of(LEASES));
        }
        let mut trouble: Vec<String> = Vec::new();
        if let Some(net) = self.net_rounds() {
            trouble.push(net);
        }
        // a stuck daemon mustn't hold up the system log: 5 s a call
        let conn = self
            .env
            .bus
            .connected(Duration::from_millis(500))
            .await
            .is_ok();
        // the firmware in trouble: no Wi-Fi samples (the last one stays for
        // a snapshot)
        let calm = self.now() >= self.quiet_until;
        if conn && (self.args.wifi || self.args.snapshot) && calm {
            let notx = self.sample(minute).await;
            if !notx.is_empty() {
                trouble.push(format!("NO TX: {}", notx.join(", ")));
            }
        }
        if conn && self.args.wifi && calm {
            self.radio_lines(minute).await;
        }
        if conn && self.args.rrm {
            self.rrm_replies();
            if minute && calm {
                let devs: Vec<String> = self.radios.iter().map(|r| r.dev.clone()).collect();
                for dev in devs {
                    self.rrm_caps(&dev).await;
                }
            }
            if calm {
                let asks = self.to_ask.clone();
                for a in asks {
                    self.rrm_ask(&a).await;
                }
            }
        }
        if self.args.counters {
            self.counters(conn, minute).await;
        }
        if self.args.snapshot && !trouble.is_empty() {
            self.snapshot(conn, &trouble.join("; ")).await;
        }
        if self.state_dirty {
            self.save_state();
        }
    }

    /// If the clock was set back to `ms`: what comes now is still new, and
    /// the firmware isn't left alone until the clock has caught up.
    fn clock_set_back(&mut self, ms: i64) {
        self.start_ms = self.start_ms.min(ms);
        self.quiet_until = self.quiet_until.min((ms / 1000).saturating_add(QUIET_S));
        let logs = [&mut self.system, &mut self.wifi_log, &mut self.dns_log];
        for log in logs.into_iter().flatten() {
            log.since = log.since.min(ms);
        }
    }

    /// The Network Quality probe's rounds since the last sample; the line
    /// when it's trouble.
    fn net_rounds(&mut self) -> Option<String> {
        let nq: Value = match self.env.root.read_bytes(NETQUALITY).ok().flatten() {
            None => Value::Null,
            Some(t) => serde_json::from_slice(&t).ok()?,
        };
        let r = self.net.rounds(&nq)?;
        let level = if r.lost { "warn" } else { "info" };
        if let Some(note) = &r.note {
            if self.args.net {
                self.wifi_line("info", note);
            }
            if self.args.counters {
                self.debug_line("info", "counters", note);
            }
        }
        if self.args.net {
            self.wifi_line(level, &r.text);
        }
        if self.args.counters {
            self.debug_line(level, "counters", &r.text);
        }
        r.lost.then_some(r.text)
    }
}

/// Runs the keeper with these arguments until logread stops (logd
/// restarted: procd starts it again) or the process is stopped.
pub async fn run<R: Runner + 'static>(env: Env<R>, command_line: &[String]) -> u8 {
    let args = Args::parse(command_line);
    let bus = env.bus.clone();
    let programs = Arc::clone(&env.runner);
    let mut k = Keeper::start(env, args).await;
    // -t adds each line's time in ms; -l (more lines than logd holds)
    // prints the RAM buffer first, which -f alone doesn't, then it follows
    let Ok(mut lines) = programs.raw_lines(Cmd::new(LOGREAD).args(["-f", "-t", "-l", "1000000"]))
    else {
        warn!("no logread");
        return 1;
    };
    let mut notices = args.rrm.then(|| bus.subscribe("hostapd.*"));
    let every = Duration::from_secs(args.interval);
    let first = tokio::time::Instant::now()
        .checked_add(every)
        .unwrap_or_else(tokio::time::Instant::now);
    let mut ticker = tokio::time::interval_at(first, every);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            line = lines.next() => match line {
                Some(l) => k.on_log_line(&l),
                None => break,
            },
            _ = ticker.tick(), if args.sampling() => k.tick().await,
            notice = async {
                match notices.as_mut() {
                    Some(n) => n.recv().await,
                    None => std::future::pending().await,
                }
            } => match notice {
                Some(n) => k.on_notice(&n),
                None => notices = None,
            },
        }
    }
    k.save_state();
    1
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::indexing_slicing,
    reason = "tests"
)]
mod tests;
