//! The probe: pings and DNS lookups timed every few seconds.
//!
//! `/usr/libexec/milkflint/netquality`, procd service
//! `milkflint-network-quality`: every `interval` seconds it times a ping to
//! the WAN gateway, one to an internet target and a DNS lookup at each DNS
//! server devices use, and keeps the last hour of samples in
//! `/tmp/milkflint/netquality.json`; once a minute it pings a server each in
//! the UK, Europe and the US. Each minute's rounds are summed up in a line
//! of a day file, each quarter hour's in a `-15m` file beside it:
//! appended, never rewritten, whole days deleted when they're too old. The
//! day files are in RAM (`/tmp/milkflint-netquality`) unless the Logs page
//! keeps them after a restart (`milkflint.logs.persist_netquality`), on the
//! router's storage (`/root/milkflint-netquality`); a switch moves them
//! across. It only reads and measures.
//!
//! As the ucode probe measured: pings by `/bin/ping -c 1 -W <s>` (busybox's
//! own round-trip time, read from its output), DNS lookups as ucode's
//! `resolv` module made them (one `A` question with EDNS0, asked again
//! after a second, given up after two; the time from asking to the answer),
//! here natively over a UDP socket instead of in ucode.
//!
//! An encrypted DNS server is known by its host name, looked up where
//! dnsproxy looks it up: at its bootstrap servers. The router's own DNS goes
//! through those very servers, and one that filters may refuse the others'
//! names. A server or a route whose address isn't known isn't asked, and a
//! sample has no time for it (nor for the main server: `dns_asked` is false).
//! `null` is one that didn't answer.
//!
//! For tests: `NETQUALITY_PING` (a program standing in for ping),
//! `NETQUALITY_STATE`, `NETQUALITY_HISTORY`, `NETQUALITY_HISTORY_RAM`
//! (where it writes).

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Write as _;
use std::net::{Ipv4Addr, SocketAddr};
use std::os::unix::fs::MetadataExt as _;
use std::time::{Duration, Instant};

use milkflint_core::{uc, ucjson};
use milkflint_sys::tz;
use milkflint_sys::uci::{Package, Uci};
use milkflint_sys::{Clock, Cmd, Root, Runner, kept};
use serde_json::{Map, Value, json};
use tokio::net::UdpSocket;
use tracing::warn;

use super::dns;
use super::dns_path::{DNSPROXY_PORT, DnsPath, Lookups, Target, bootstrap_servers};
use super::icmp;
use super::model::{
    self, PATH_EVERY, QUARTER, RESOLVE_EVERY, RESOLVE_RETRY, ROUTE_EVERY, Settings,
};

/// Where the probe keeps its files.
pub const DIR: &str = "/tmp/milkflint";
/// The last hour of samples, for `milkflint.netquality status`.
pub const STATE: &str = "/tmp/milkflint/netquality.json";
/// The minute and quarter-hour summaries, one file a UTC day, kept after a
/// restart (on the router's storage).
pub const HISTORY: &str = "/root/milkflint-netquality";
/// The same, in RAM (the default).
pub const HISTORY_RAM: &str = "/tmp/milkflint-netquality";
/// The last hour's samples as a sysupgrade that keeps settings carries them,
/// while the Logs page keeps Network Quality after a restart.
///
/// In the storage's history folder (`/lib/upgrade/milkflint-netquality.sh`
/// copies them there, as `/tmp` doesn't survive a flash).
pub const CARRIED: &str = "last-hour.json";
/// How old the newest carried sample may be to be taken back: the hour, and
/// the minutes a flash and the first boot take.
const CARRIED_MAX_AGE: i64 = 3600 + 15 * 60;
const PING: &str = "/bin/ping";
/// A DNS lookup's whole time, and when it's asked again (resolv's
/// `timeout: 2000` with its two tries).
const DNS_TIMEOUT: Duration = Duration::from_millis(2000);
const DNS_TRIES: u32 = 2;

/// Where it reads and writes (the environment's overrides for tests).
#[derive(Debug, Clone)]
pub struct Paths {
    /// The samples' file.
    pub state: String,
    /// The day files' folder on the router's storage.
    pub history: String,
    /// The day files' folder in RAM.
    pub history_ram: String,
    /// The ping program.
    pub ping: String,
}

impl Paths {
    /// The router's, or the test environment's.
    pub fn from_env() -> Self {
        let var = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.to_owned());
        Self {
            state: var("NETQUALITY_STATE", STATE),
            history: var("NETQUALITY_HISTORY", HISTORY),
            history_ram: var("NETQUALITY_HISTORY_RAM", HISTORY_RAM),
            ping: var("NETQUALITY_PING", PING),
        }
    }
}

/// An address looked up: kept when a later lookup fails, so a DNS fault
/// shows in the DNS probe, not as routes lost.
#[derive(Debug, Clone)]
struct Addr {
    addr: Option<String>,
    next: i64,
}

impl Addr {
    /// Whether it's time to look it up again (or the clock went back).
    const fn due(&self, now: i64) -> bool {
        now >= self.next || self.next.saturating_sub(now) > RESOLVE_EVERY
    }
}

/// Metadata fingerprint of a UCI config file (avoids re-parsing unchanged
/// configs on every 5 s round).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    ino: u64,
    size: u64,
    mtime: i64,
    mtime_nsec: i64,
}

type UciStamp = (Option<FileStamp>, Option<FileStamp>);

fn file_stamp(root: &Root, path: &str) -> Option<FileStamp> {
    let m = std::fs::metadata(root.path(path)).ok()?;
    Some(FileStamp {
        ino: m.ino(),
        size: m.size(),
        mtime: m.mtime(),
        mtime_nsec: m.mtime_nsec(),
    })
}

fn uci_stamp(root: &Root, pkg: &str) -> UciStamp {
    (
        file_stamp(root, &format!("/etc/config/{pkg}")),
        file_stamp(root, &format!("/tmp/.uci/{pkg}")),
    )
}

fn f64_to_value(ms: Option<f64>) -> Value {
    ms.and_then(serde_json::Number::from_f64)
        .map_or(Value::Null, Value::Number)
}

/// A whole number for the time and counts it keeps.
fn secs(clock: &impl Clock) -> i64 {
    i64::try_from(clock.unix_secs()).unwrap_or(i64::MAX)
}

/// The last hour a sysupgrade carried over ([`CARRIED`]): read once, as the
/// probe first starts on the new image, and taken only while its newest
/// sample is recent, so a copy left behind can't bring back an old hour, and
/// while Network Quality is kept after a restart. An earlier image's flash
/// carried it either way: with the switch off it's removed unread.
fn carried(root: &Root, paths: &Paths, now: i64) -> Value {
    let path = format!("{}/{CARRIED}", paths.history);
    let Some(text) = root.read(&path).ok().flatten() else {
        return Value::Null;
    };
    if let Err(e) = std::fs::remove_file(root.path(&path)) {
        warn!("{path}: {e}");
    }
    if !kept::chosen_since(root, "persist_netquality") {
        return Value::Null;
    }
    let prev: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let newest = prev
        .get("samples")
        .and_then(Value::as_array)
        .and_then(|a| a.last())
        .and_then(|s| s.get("t"))
        .and_then(Value::as_i64);
    match newest {
        Some(t) if now.saturating_sub(t) <= CARRIED_MAX_AGE => prev,
        _ => Value::Null,
    }
}

/// The day files moved from `from` to `to` ([`kept::move_files`]), but
/// for the sysupgrade's last hour, which stays where [`carried`] reads it.
fn move_days(root: &Root, from: &str, to: &str) -> std::io::Result<usize> {
    let carried = format!("{from}/{CARRIED}");
    let held = root.read(&carried).ok().flatten();
    if held.is_some() {
        std::fs::remove_file(root.path(&carried))?;
    }
    let moved = kept::move_files(root, from, to);
    if let Some(text) = held {
        std::fs::create_dir_all(root.path(from))?;
        std::fs::write(root.path(&carried), text)?;
    }
    moved
}

/// The probe and what it carries from round to round.
#[derive(Debug)]
pub struct Probe<R, C> {
    root: Root,
    runner: R,
    clock: C,
    paths: Paths,
    /// The nameservers (tests); `None`: `/etc/resolv.conf`'s.
    nameservers: Option<Vec<SocketAddr>>,
    dns_path: DnsPath,
    path: Option<Lookups>,
    path_at: i64,
    settings_cache: Option<(UciStamp, Settings)>,
    dnsproxy_cache: Option<(UciStamp, Option<Package>)>,
    addrs: HashMap<String, Addr>,
    /// Pre-serialized `ucjson` strings for the last hour's samples (O(1) per
    /// round instead of re-cloning and re-formatting all 720 samples every 5 s).
    samples: VecDeque<String>,
    samples_bytes: usize,
    state_buf: String,
    minute: Option<i64>,
    minute_rounds: Vec<Value>,
    gw_addr: Option<Value>,
    gw_answers: bool,
    route_at: i64,
    quarter: Option<i64>,
    quarter_minutes: Vec<Value>,
    /// The day files' folder now (`None` before the first minute).
    history_dir: Option<String>,
    /// The folder the other one's day files were last moved into: until a
    /// move there works, it's tried again each minute.
    moved_to: Option<String>,
    history_dir_ready: bool,
    last_pruned: Option<(String, i64)>,
    native_icmp: bool,
    icmp_id: u16,
    icmp_seq: u16,
}

impl<R: Runner + Clone + 'static, C: Clock> Probe<R, C> {
    /// A probe carrying on from the last run's samples (a restart of the
    /// service), or from those a sysupgrade carried over ([`CARRIED`]), and
    /// from its gateway if it answered.
    pub fn new(root: Root, runner: R, clock: C, paths: Paths) -> Self {
        let prev: Value = root
            .read(&paths.state)
            .ok()
            .flatten()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        let prev = if prev.is_null() {
            carried(&root, &paths, secs(&clock))
        } else {
            prev
        };
        let mut samples = VecDeque::new();
        let mut samples_bytes = 0_usize;
        if let Some(arr) = prev.get("samples").and_then(Value::as_array) {
            samples.reserve(arr.len());
            for item in arr {
                let s = ucjson::to_string(item);
                samples_bytes = samples_bytes.saturating_add(s.len());
                samples.push_back(s);
            }
        }
        let gw = prev
            .get("targets")
            .and_then(|t| t.get("gateway"))
            .filter(|g| !g.is_null());
        let answered = prev.get("gateway_answers") == Some(&Value::Bool(true));
        let (gw_addr, gw_answers) = match gw {
            Some(g) if answered => (Some(g.clone()), true),
            _ => (None, false),
        };
        Self {
            root,
            runner,
            clock,
            paths,
            nameservers: None,
            dns_path: DnsPath::default(),
            path: None,
            path_at: 0,
            settings_cache: None,
            dnsproxy_cache: None,
            addrs: HashMap::new(),
            samples,
            samples_bytes,
            state_buf: String::new(),
            minute: None,
            minute_rounds: Vec::new(),
            gw_addr,
            gw_answers,
            route_at: 0,
            quarter: None,
            quarter_minutes: Vec::new(),
            history_dir: None,
            moved_to: None,
            history_dir_ready: false,
            last_pruned: None,
            native_icmp: false,
            icmp_id: question_id(),
            icmp_seq: 0,
        }
    }

    /// Enables in-process raw ICMP over IPv4 probing (falling back to `/bin/ping`
    /// for non-IPv4 targets or if raw sockets are unavailable).
    #[must_use]
    pub const fn with_native_icmp(mut self) -> Self {
        self.native_icmp = true;
        self
    }

    /// The samples kept.
    pub fn samples(&self) -> Vec<Value> {
        self.samples
            .iter()
            .filter_map(|s| serde_json::from_str(s).ok())
            .collect()
    }

    /// Loads `milkflint.netquality`, reusing the parsed settings when the
    /// underlying UCI files have not changed.
    fn settings(&mut self) -> Settings {
        let stamp = uci_stamp(&self.root, "milkflint");
        if let Some((cached_stamp, cached)) = &self.settings_cache
            && *cached_stamp == stamp
        {
            return cached.clone();
        }
        let uci = Uci::new(self.root.clone());
        let milkflint = uci.load("milkflint").ok().flatten();
        let mut s =
            Settings::from_section(milkflint.as_ref().and_then(|p| p.section("netquality")));
        s.persist = kept::chosen_in(milkflint.as_ref(), "persist_netquality");
        self.settings_cache = Some((stamp, s.clone()));
        s
    }

    /// Loads UCI `dnsproxy` only when needed, cached by file metadata.
    fn dnsproxy_pkg(&mut self) -> Option<&Package> {
        let stamp = uci_stamp(&self.root, "dnsproxy");
        let stale = self
            .dnsproxy_cache
            .as_ref()
            .is_none_or(|(cached_stamp, _)| *cached_stamp != stamp);
        if stale {
            let pkg = Uci::new(self.root.clone()).load("dnsproxy").ok().flatten();
            self.dnsproxy_cache = Some((stamp, pkg));
        }
        self.dnsproxy_cache.as_ref().and_then(|(_, p)| p.as_ref())
    }

    /// One ping's round-trip time in ms, `null` when nothing answered.
    async fn ping(&self, host: Option<&str>, timeout: u64) -> Value {
        ping(&self.runner, &self.paths.ping, host, timeout).await
    }

    /// The router's own nameservers.
    fn nameservers(&self) -> Vec<SocketAddr> {
        self.nameservers
            .clone()
            .unwrap_or_else(|| dns::nameservers(&self.root.read_or_empty("/etc/resolv.conf")))
    }

    /// The address kept for a host name.
    fn addr(&self, host: &str) -> Option<String> {
        self.addrs.get(host)?.addr.clone()
    }

    /// Looks up those of `hosts` that are due, all at once: an hour after
    /// the last time, a minute after a failure. `bootstrap`: servers to ask
    /// before the router's own. Whether any were due.
    async fn look_up(&mut self, hosts: Vec<String>, bootstrap: Vec<SocketAddr>) -> bool {
        let now = secs(&self.clock);
        let due: HashSet<String> = hosts
            .into_iter()
            .filter(|h| self.addrs.get(h).is_none_or(|c| c.due(now)))
            .collect();
        if due.is_empty() {
            return false;
        }
        let through = [bootstrap, self.nameservers()];
        let mut set = tokio::task::JoinSet::new();
        for host in due {
            let through = through.clone();
            drop(set.spawn(async move {
                let found = resolve(&through, &host).await;
                (host, found)
            }));
        }
        while let Some(Ok((host, found))) = set.join_next().await {
            let next = secs(&self.clock).saturating_add(if found.is_some() {
                RESOLVE_EVERY
            } else {
                RESOLVE_RETRY
            });
            let addr = found.or_else(|| self.addr(&host));
            drop(self.addrs.insert(host, Addr { addr, next }));
        }
        true
    }

    /// The routes' servers' addresses. Their names are ordinary ones, for the
    /// router's own DNS to answer.
    async fn route_addrs(&mut self, routes: &[model::Route]) -> Vec<Option<String>> {
        let hosts = routes
            .iter()
            .filter_map(|r| r.host.as_str().map(str::to_owned))
            .collect();
        let _: bool = self.look_up(hosts, Vec::new()).await;
        routes.iter().map(|r| self.addr(r.host.as_str()?)).collect()
    }

    /// The DNS servers devices' lookups go to, the main one first.
    async fn dns_targets(&mut self, s: &Settings) -> Vec<Target> {
        let now = secs(&self.clock);
        if self.path.is_none()
            || now.saturating_sub(self.path_at) >= PATH_EVERY
            || now < self.path_at
        {
            self.path = Some(self.dns_path.lookups(&self.root));
            self.path_at = now;
        }
        let needs_dnsproxy = self.path.as_ref().is_some_and(|p| {
            p.forwards
                .iter()
                .any(|f| f.local && f.port == DNSPROXY_PORT)
        });
        if needs_dnsproxy {
            let _ = self.dnsproxy_pkg();
        }
        let dnsproxy = if needs_dnsproxy {
            self.dnsproxy_cache.as_ref().and_then(|(_, p)| p.as_ref())
        } else {
            None
        };
        // The host names it asks for, and what it gives with the addresses kept.
        let mut hosts: Vec<String> = Vec::new();
        let first = {
            let Some(path) = self.path.as_ref() else {
                return Vec::new();
            };
            let addrs = &self.addrs;
            let mut record = |h: &str| {
                hosts.push(h.to_owned());
                addrs.get(h).and_then(|c| c.addr.clone())
            };
            self.dns_path.dns_targets(
                &self.root,
                dnsproxy,
                s.dns_server.as_ref(),
                &mut record,
                path,
            )
        };
        let bootstrap = dnsproxy.map_or_else(Vec::new, bootstrap_servers);
        if !self.look_up(hosts, bootstrap).await {
            return first;
        }
        let dnsproxy_pkg = if needs_dnsproxy {
            self.dnsproxy_cache.as_ref().and_then(|(_, p)| p.as_ref())
        } else {
            None
        };
        let Some(path) = self.path.as_ref() else {
            return Vec::new();
        };
        let addrs = &self.addrs;
        let mut cached = |h: &str| addrs.get(h).and_then(|c| c.addr.clone());
        self.dns_path.dns_targets(
            &self.root,
            dnsproxy_pkg,
            s.dns_server.as_ref(),
            &mut cached,
            path,
        )
    }

    /// One ping to each route's server, all at once: `{ uk: ms|null, ... }`,
    /// without those whose address isn't known.
    async fn route_round(&mut self, routes: &[model::Route]) -> Value {
        let hosts = self.route_addrs(routes).await;
        let mut set = tokio::task::JoinSet::new();
        for (i, h) in hosts.into_iter().enumerate() {
            let Some(h) = h else { continue };
            let runner = self.runner.clone();
            let program = self.paths.ping.clone();
            drop(set.spawn(async move { (i, ping(&runner, &program, Some(&h), 2).await) }));
        }
        let mut got = vec![None; routes.len()];
        while let Some(Ok((i, v))) = set.join_next().await {
            if let Some(slot) = got.get_mut(i) {
                *slot = Some(v);
            }
        }
        route_times(routes, got)
    }

    /// Runs gateway, internet, DNS, and (when due) route probes concurrently
    /// using native in-process ICMP over IPv4 (falling back to `/bin/ping` for
    /// non-IPv4 targets or if opening a raw socket fails).
    async fn probe_native(
        &mut self,
        s: &Settings,
        gw: Option<&str>,
        dns_ts: &[Target],
        routes_due: bool,
    ) -> Option<(Value, Value, Map<String, Value>, Option<Value>)> {
        let route_hosts = if routes_due {
            self.route_addrs(&s.routes).await
        } else {
            Vec::new()
        };

        // Collect all IPv4 targets into a single raw ICMP batch, keeping track
        // of any non-IPv4 targets (hostname or IPv6) for subprocess fallback.
        let mut batch: Vec<(Ipv4Addr, Duration)> =
            Vec::with_capacity(route_hosts.len().saturating_add(2));
        let mut push_ip = |host: Option<&str>, timeout_s: u64| -> (Option<usize>, Option<String>) {
            let Some(h) = host else {
                return (None, None);
            };
            h.parse::<Ipv4Addr>().map_or_else(
                |_| (None, Some(h.to_owned())),
                |ip| {
                    let idx = batch.len();
                    batch.push((ip, Duration::from_secs(timeout_s)));
                    (Some(idx), None)
                },
            )
        };

        let (gw_idx, gw_fb) = push_ip(gw, 1);
        let (inet_idx, inet_fb) = push_ip(s.ping_target.as_str(), 2);
        let mut route_slots: Vec<(Option<usize>, Option<String>)> =
            Vec::with_capacity(route_hosts.len());
        for h in &route_hosts {
            route_slots.push(push_ip(h.as_deref(), 2));
        }

        let runner = self.runner.clone();
        let program = self.paths.ping.clone();
        let fallback_fut = async {
            let gw_v = match gw_fb.as_deref() {
                Some(h) => Some(ping(&runner, &program, Some(h), 1).await),
                None => None,
            };
            let inet_v = match inet_fb.as_deref() {
                Some(h) => Some(ping(&runner, &program, Some(h), 2).await),
                None => None,
            };
            let mut r_vs = Vec::with_capacity(route_slots.len());
            for (_, fb) in &route_slots {
                let v = match fb.as_deref() {
                    Some(h) => Some(ping(&runner, &program, Some(h), 2).await),
                    None => None,
                };
                r_vs.push(v);
            }
            (gw_v, inet_v, r_vs)
        };

        let dns_fut = probe_dns_servers(dns_ts, s.dns_domain.as_str());
        let icmp_fut = icmp::ping_batch(&batch, self.icmp_id, &mut self.icmp_seq, &self.clock);

        let (icmp_res, (gw_fb_v, inet_fb_v, route_fb_vs), servers) =
            tokio::join!(icmp_fut, fallback_fut, dns_fut);

        let rtts = icmp_res?;
        let pick = |idx: Option<usize>, fb: Option<Value>| -> Value {
            idx.map_or_else(
                || fb.unwrap_or(Value::Null),
                |i| f64_to_value(rtts.get(i).copied().flatten()),
            )
        };
        let gw_ms = pick(gw_idx, gw_fb_v);
        let internet = pick(inet_idx, inet_fb_v);
        let routes_val = routes_due.then(|| {
            let found = route_slots
                .into_iter()
                .zip(route_fb_vs)
                // neither: its address isn't known, so it wasn't pinged
                .map(|((idx, host), fb)| (idx.is_some() || host.is_some()).then(|| pick(idx, fb)));
            route_times(&s.routes, found)
        });
        Some((gw_ms, internet, servers, routes_val))
    }

    /// Where the day files go, as `s` has it: the files already in the
    /// other folder moved here first (at the first minute, and when the
    /// switch changes; a move that failed is tried again each minute), so
    /// the history carries on.
    fn history_dir(&mut self, s: &Settings) -> String {
        let (want, other) = if s.persist {
            (self.paths.history.clone(), self.paths.history_ram.clone())
        } else {
            (self.paths.history_ram.clone(), self.paths.history.clone())
        };
        if self.moved_to.as_ref() != Some(&want) {
            // the sysupgrade's last hour stays for [`carried`]: it's read at the start
            match move_days(&self.root, &other, &want) {
                Ok(_) => self.moved_to = Some(want.clone()),
                Err(e) => warn!("{other} to {want}: {e}"),
            }
        }
        if self.history_dir.as_ref() != Some(&want) {
            self.history_dir = Some(want.clone());
            self.history_dir_ready = false;
            self.last_pruned = None;
        }
        want
    }

    /// Appends a line to a history file.
    fn append(&self, name: &str, line: &Value) {
        let dir = self
            .history_dir
            .as_deref()
            .unwrap_or(&self.paths.history_ram);
        let path = self.root.path(format!("{dir}/{name}"));
        let written = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|mut f| f.write_all(model::history_line(line).as_bytes()));
        if let Err(e) = written {
            warn!("{}: {e}", path.display());
        }
    }

    /// The quarter hour's minutes so far, summed up in `<day>-15m.jsonl`
    /// when it ends.
    fn record_quarter(&mut self, line: Value) {
        let t = line.get("t").and_then(Value::as_i64).unwrap_or(0);
        let q = t.saturating_sub(t.rem_euclid(QUARTER));
        if let Some(quarter) = self
            .quarter
            .filter(|&x| x != q && !self.quarter_minutes.is_empty())
        {
            let refs: Vec<&Value> = self.quarter_minutes.iter().collect();
            if let Ok(ql) = model::summary(("t", json!(quarter)), &refs) {
                self.append(
                    &format!("{}-15m.jsonl", tz::day_name(quarter)),
                    &Value::Object(ql),
                );
            }
        }
        if self.quarter != Some(q) {
            self.quarter_minutes.clear();
        }
        self.quarter = Some(q);
        self.quarter_minutes.push(line);
    }

    /// The line for the minute starting at `t`, then the day files older
    /// than `history_days` deleted (pruned once per UTC day or setting change).
    fn record_minute(&mut self, t: i64, s: &Settings) {
        let line = model::minute_line(t, &self.minute_rounds, &s.routes, self.gw_answers);
        let folder = self.history_dir(s);
        let dir = self.root.path(&folder);
        if !self.history_dir_ready {
            if let Err(e) = std::fs::create_dir_all(&dir) {
                warn!("{}: {e}", dir.display());
            } else {
                self.history_dir_ready = true;
            }
        }
        let day = tz::day_name(t);
        self.append(&format!("{day}.jsonl"), &line);
        self.record_quarter(line);
        let needs_prune = self
            .last_pruned
            .as_ref()
            .is_none_or(|(d, days)| *d != day || *days != s.history_days);
        if needs_prune {
            let names = self.root.list(&folder);
            for f in model::expired_days(&names, t, s.history_days) {
                drop(std::fs::remove_file(dir.join(f)));
            }
            self.last_pruned = Some((day, s.history_days));
        }
    }

    /// One round; returns how long to wait before the next.
    pub async fn round(&mut self) -> Duration {
        let s = self.settings();
        let started = self.clock.monotonic();
        let gw = model::gateway(&self.root.read_or_empty("/proc/net/route"));
        let dns_ts = self.dns_targets(&s).await;
        if let Some(g) = gw
            .as_ref()
            .filter(|g| self.gw_addr.as_ref() != Some(&json!(g)))
        {
            self.gw_addr = Some(json!(g));
            self.gw_answers = false;
        }

        let (t, gw_ms, internet, servers, routes_val) = if self.native_icmp {
            let t = secs(&self.clock);
            let routes_due = !s.routes.is_empty() && t.saturating_sub(self.route_at) >= ROUTE_EVERY;
            if let Some((gw_ms, internet, servers, routes_val)) = self
                .probe_native(&s, gw.as_deref(), &dns_ts, routes_due)
                .await
            {
                if routes_due {
                    self.route_at = t;
                }
                (t, gw_ms, internet, servers, routes_val)
            } else {
                // Raw socket unavailable (e.g. non-root): fall back permanently.
                self.native_icmp = false;
                self.probe_subprocess(&s, gw.as_deref(), &dns_ts).await
            }
        } else {
            self.probe_subprocess(&s, gw.as_deref(), &dns_ts).await
        };

        if !gw_ms.is_null() {
            self.gw_answers = true;
        }
        // `None`: its address isn't known, so it wasn't asked
        let main = dns_ts.first().and_then(|d| servers.get(&d.key)).cloned();
        // no answer: where lookups go may have changed, so the next round
        // looks again rather than counting them lost until then
        if main == Some(Value::Null) {
            self.path = None;
        }
        let mut sample = Map::new();
        drop(sample.insert("t".to_owned(), json!(t)));
        drop(sample.insert("gateway".to_owned(), gw_ms));
        drop(sample.insert("internet".to_owned(), internet));
        drop(sample.insert("dns_servers".to_owned(), Value::Object(servers)));
        if main.is_none() {
            drop(sample.insert("dns_asked".to_owned(), json!(false)));
        }
        // there either way: a page from an earlier version needs it
        drop(sample.insert("dns".to_owned(), main.unwrap_or(Value::Null)));
        if let Some(routes) = routes_val {
            drop(sample.insert("routes".to_owned(), routes));
        }
        let sample = Value::Object(sample);
        let sample_json = ucjson::to_string(&sample);
        self.samples_bytes = self.samples_bytes.saturating_add(sample_json.len());
        self.samples.push_back(sample_json);
        let m = t.saturating_sub(t.rem_euclid(60));
        if let Some(minute) = self.minute.filter(|&x| x != m && s.history_days > 0) {
            self.record_minute(minute, &s);
        }
        if self.minute != Some(m) {
            self.minute_rounds.clear();
        }
        self.minute = Some(m);
        self.minute_rounds.push(sample);
        let keep = s.keep();
        while self.samples.len() > keep {
            if let Some(old) = self.samples.pop_front() {
                self.samples_bytes = self.samples_bytes.saturating_sub(old.len());
            }
        }
        self.write_state(&s, gw.as_deref(), &dns_ts);
        let took = self.clock.monotonic().saturating_sub(started);
        let interval = Duration::from_secs(u64::try_from(s.interval).unwrap_or(5));
        interval.saturating_sub(took)
    }

    async fn probe_subprocess(
        &mut self,
        s: &Settings,
        gw: Option<&str>,
        dns_ts: &[Target],
    ) -> (i64, Value, Value, Map<String, Value>, Option<Value>) {
        let gw_ms = self.ping(gw, 1).await;
        let t = secs(&self.clock);
        let internet = self.ping(s.ping_target.as_str(), 2).await;
        let servers = probe_dns_servers(dns_ts, s.dns_domain.as_str()).await;
        let routes_val = if !s.routes.is_empty() && t.saturating_sub(self.route_at) >= ROUTE_EVERY {
            self.route_at = t;
            Some(self.route_round(&s.routes).await)
        } else {
            None
        };
        (t, gw_ms, internet, servers, routes_val)
    }

    fn write_state(&mut self, s: &Settings, gw: Option<&str>, dns_ts: &[Target]) {
        let first = dns_ts.first();
        let routes: Vec<Value> = s
            .routes
            .iter()
            .map(|r| {
                let addr = self
                    .addrs
                    .get(&uc::template(Some(&r.host)))
                    .and_then(|c| c.addr.clone());
                json!({ "key": r.key, "label": r.label, "host": r.host, "addr": addr })
            })
            .collect();
        let head = json!({
            "interval": s.interval,
            "targets": {
                "gateway": gw,
                "internet": s.ping_target,
                "dns_server": first.and_then(|d| d.addr.clone()).or_else(|| first.map(|d| d.host.clone())),
                "dns_domain": s.dns_domain,
                "dns_servers": dns_ts,
                "routes": routes
            },
            "resolver": "resolv",
            "gateway_answers": gw.map(|_| self.gw_answers),
        });
        let head_text = ucjson::to_string(&head);
        let head_prefix = head_text.strip_suffix(" }").unwrap_or(&head_text);
        let need = head_prefix
            .len()
            .saturating_add(self.samples_bytes)
            .saturating_add(self.samples.len().saturating_mul(2))
            .saturating_add(24);
        self.state_buf.clear();
        if self.state_buf.capacity() < need {
            self.state_buf
                .reserve(need.saturating_sub(self.state_buf.capacity()));
        }
        self.state_buf.push_str(head_prefix);
        self.state_buf.push_str(", \"samples\": [");
        for (i, sample_json) in self.samples.iter().enumerate() {
            self.state_buf.push_str(if i == 0 { " " } else { ", " });
            self.state_buf.push_str(sample_json);
        }
        self.state_buf.push_str(" ] }");
        if let Err(e) = self
            .root
            .write_atomic(&self.paths.state, self.state_buf.as_bytes(), 0o644)
        {
            warn!("{}: {e}", self.paths.state);
        }
    }

    /// Runs until the process is stopped.
    pub async fn run(&mut self) {
        let dir = self.root.path(DIR);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            warn!("{}: {e}", dir.display());
        }
        loop {
            let wait = self.round().await;
            tokio::time::sleep(wait).await;
        }
    }
}

/// Times DNS lookups across `dns_ts` (concurrently when more than one server),
/// preserving `dns_ts` key order. A server whose address isn't known isn't
/// asked, and has no key.
async fn probe_dns_servers(dns_ts: &[Target], domain: Option<&str>) -> Map<String, Value> {
    let known: Vec<(&str, &str)> = dns_ts
        .iter()
        .filter_map(|d| Some((d.key.as_str(), d.addr.as_deref()?)))
        .collect();
    let mut times = vec![Value::Null; known.len()];
    match (known.as_slice(), times.as_mut_slice(), domain) {
        (_, _, None) => {}
        ([(_, addr)], [time], Some(dom)) => *time = dns_lookup(dom, addr).await,
        (_, _, Some(dom)) => {
            let mut set = tokio::task::JoinSet::new();
            for (i, (_, addr)) in known.iter().enumerate() {
                let (dom, addr) = (dom.to_owned(), (*addr).to_owned());
                drop(set.spawn(async move { (i, dns_lookup(&dom, &addr).await) }));
            }
            while let Some(Ok((i, v))) = set.join_next().await {
                if let Some(slot) = times.get_mut(i) {
                    *slot = v;
                }
            }
        }
    }
    known
        .iter()
        .zip(times)
        .map(|((key, _), v)| ((*key).to_owned(), v))
        .collect()
}

/// Each route's time (`null` without an answer), in the routes' order: `{ uk:
/// ms|null, ... }`. One that wasn't pinged (`None`: its address isn't known)
/// is left out, which isn't the same as lost.
fn route_times(routes: &[model::Route], times: impl IntoIterator<Item = Option<Value>>) -> Value {
    let each = routes.iter().zip(times);
    Value::Object(
        each.filter_map(|(r, v)| Some((r.key.to_owned(), v?)))
            .collect(),
    )
}

/// `ping -c 1 -W <timeout> <host>`'s round-trip time in ms, `null` when
/// nothing answered or the host can't be one.
async fn ping(runner: &impl Runner, program: &str, host: Option<&str>, timeout: u64) -> Value {
    let Some(host) = host.filter(|h| model::host_ok(h)) else {
        return Value::Null;
    };
    let cmd = Cmd::new(program)
        .args(["-c", "1", "-W", &timeout.to_string(), host])
        // -W counts from the echo sent; a host name is looked up first
        .timeout(Duration::from_secs(timeout.saturating_add(10)))
        .max_stdout(64 * 1024);
    runner
        .run(cmd)
        .await
        .ok()
        .and_then(|out| model::ping_time(&out.stdout_text()))
        .unwrap_or(Value::Null)
}

/// A random question id.
fn question_id() -> u16 {
    let mut b = [0_u8; 2];
    getrandom::fill(&mut b).unwrap_or(());
    u16::from_be_bytes(b)
}

/// A socket for each family the servers need.
async fn sockets(servers: &[SocketAddr]) -> (Option<UdpSocket>, Option<UdpSocket>) {
    let v4 = if servers.iter().any(SocketAddr::is_ipv4) {
        UdpSocket::bind("0.0.0.0:0").await.ok()
    } else {
        None
    };
    let v6 = if servers.iter().any(SocketAddr::is_ipv6) {
        UdpSocket::bind("[::]:0").await.ok()
    } else {
        None
    };
    (v4, v6)
}

async fn readable(sock: Option<&UdpSocket>) -> std::io::Result<()> {
    match sock {
        Some(s) => s.readable().await,
        None => std::future::pending().await,
    }
}

async fn recv_any(
    v4: Option<&UdpSocket>,
    v6: Option<&UdpSocket>,
    buf: &mut [u8],
) -> std::io::Result<(usize, SocketAddr)> {
    loop {
        for sock in [v4, v6].into_iter().flatten() {
            match sock.try_recv_from(buf) {
                Ok(pair) => return Ok(pair),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
        }
        tokio::select! {
            r = readable(v4) => { r?; }
            r = readable(v6) => { r?; }
        }
    }
}

/// Asks `servers` for `name`'s `A` records as resolv does (all at once,
/// again after `timeout / tries`, again at once after a server failure;
/// an answer of another kind, such as a refusal, waited past) and gives
/// the first answer or "no such name" that's `wanted`, with the time it
/// took; nothing once every server has given one that isn't.
async fn ask(
    servers: &[SocketAddr],
    name: &str,
    wanted: fn(&dns::Reply) -> bool,
) -> Option<(dns::Reply, Duration)> {
    let t0 = Instant::now();
    let id = question_id();
    let q = dns::query(id, name)?;
    let (v4, v6) = sockets(servers).await;
    let send = async |to: &SocketAddr| {
        let sock = if to.is_ipv4() {
            v4.as_ref()
        } else {
            v6.as_ref()
        };
        if let Some(s) = sock {
            // an unreachable network: asked again later
            drop(s.send_to(&q, *to).await);
        }
    };
    let retry = DNS_TIMEOUT.checked_div(DNS_TRIES).unwrap_or(DNS_TIMEOUT);
    let deadline = t0.checked_add(DNS_TIMEOUT)?;
    let mut servfail_retries = servers.len().saturating_mul(2);
    let mut unwanted = HashSet::new();
    let mut next_send = t0;
    let mut buf = [0_u8; 4096];
    loop {
        let now = Instant::now();
        if now >= deadline {
            return None;
        }
        if now >= next_send {
            for to in servers {
                send(to).await;
            }
            next_send = next_send.checked_add(retry)?;
        }
        let until = next_send.min(deadline);
        let got =
            tokio::time::timeout_at(until.into(), recv_any(v4.as_ref(), v6.as_ref(), &mut buf))
                .await;
        let (parsed, from) = match got {
            Ok(Ok((n, from))) => (buf.get(..n).and_then(dns::parse), from),
            Ok(Err(_)) => {
                // Transient socket error (e.g. ICMP port unreachable): avoid busy-spinning
                // until the next retry or deadline.
                let pause =
                    Duration::from_millis(50).min(until.saturating_duration_since(Instant::now()));
                if !pause.is_zero() {
                    tokio::time::sleep(pause).await;
                }
                continue;
            }
            Err(_) => continue,
        };
        if !servers.contains(&from) {
            continue;
        }
        let Some(reply) = parsed.filter(|r| r.id == id) else {
            continue;
        };
        match reply.rcode {
            0 | 3 if wanted(&reply) => return Some((reply, t0.elapsed())),
            0 | 3 => {
                let _: bool = unwanted.insert(from);
                if servers.iter().all(|s| unwanted.contains(s)) {
                    return None;
                }
            }
            2 if servfail_retries > 0 => {
                servfail_retries = servfail_retries.saturating_sub(1);
                send(&from).await;
            }
            _ => {}
        }
    }
}

/// Time to resolve `domain` at `server` (`addr` or `addr#port`), in ms;
/// `null` on failure or for a name it may not ask.
async fn dns_lookup(domain: &str, server: &str) -> Value {
    if !model::domain_ok(domain) {
        return Value::Null;
    }
    let Some(addr) = dns::server(server) else {
        return Value::Null;
    };
    match ask(&[addr], domain, |_| true).await {
        Some((reply, took)) if reply.addresses(domain).next().is_some() => {
            serde_json::Number::from_f64(took.as_secs_f64() * 1000.0)
                .map_or(Value::Null, Value::Number)
        }
        _ => Value::Null,
    }
}

/// A host name's IPv4 address, from the first of `through` to know it (each
/// a list of servers asked at once).
async fn resolve(through: &[Vec<SocketAddr>], host: &str) -> Option<String> {
    if !host.is_empty() && host.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return Some(host.to_owned());
    }
    if !model::domain_ok(host) {
        return None;
    }
    for servers in through.iter().filter(|s| !s.is_empty()) {
        // of several, one that filters may say "no such name" first
        let known = ask(servers, host, |r| r.host().is_some()).await;
        if let Some(a) = known.and_then(|(reply, _)| reply.host()) {
            return Some(a.to_string());
        }
    }
    None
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
    use std::sync::{Arc, Mutex};

    use super::*;
    use milkflint_sys::{FakeClock, FakeRunner, Output};

    const ROUTE: &str = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\neth1\t00000000\t0202000A\t0003\t0\t0\t0\t00000000\t0\t0\t0\n";

    fn fixture(config: &str) -> (tempfile::TempDir, Root) {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        for d in ["/etc/config", "/proc/net", "/tmp/milkflint", "/root"] {
            std::fs::create_dir_all(root.path(d)).unwrap();
        }
        std::fs::write(root.path("/etc/config/milkflint"), config).unwrap();
        std::fs::write(root.path("/proc/net/route"), ROUTE).unwrap();
        // no dnsmasq: the WAN's resolver, which here is a closed port
        std::fs::create_dir_all(root.path("/tmp/resolv.conf.d")).unwrap();
        std::fs::write(
            root.path("/tmp/resolv.conf.d/resolv.conf.auto"),
            "nameserver 127.0.0.1\n",
        )
        .unwrap();
        (dir, root)
    }

    fn paths(_: &Root) -> Paths {
        Paths {
            state: STATE.to_owned(),
            history: HISTORY.to_owned(),
            history_ram: HISTORY_RAM.to_owned(),
            ping: "/bin/ping".to_owned(),
        }
    }

    fn pinged(ms: &str) -> Output {
        Output::ok(format!(
            "PING x (x): 56 data bytes\n64 bytes from x: seq=0 ttl=64 time={ms} ms\n"
        ))
    }

    #[test]
    fn a_route_that_wasnt_pinged_isnt_lost() {
        let route = |key| model::Route {
            key,
            label: "",
            host: Value::Null,
        };
        let routes = [route("uk"), route("eu"), route("us")];
        assert_eq!(
            route_times(&routes, [Some(json!(9.5)), None, Some(Value::Null)]),
            json!({ "uk": 9.5, "us": null })
        );
    }

    #[tokio::test]
    async fn a_round_without_routes() {
        let (_dir, root) = fixture(
            "config netquality 'netquality'\n\toption enabled '1'\n\toption routes '0'\n\toption dns_domain 'bad domain'\n",
        );
        let runner = FakeRunner::new()
            .answer("/bin/ping -c 1 -W 1 10.0.2.2", pinged("0.135"))
            .answer("/bin/ping -c 1 -W 2 1.1.1.1", pinged("9.930"));
        let clock = FakeClock::new(1_795_974_065);
        let mut p = Probe::new(root.clone(), runner.clone(), clock.clone(), paths(&root));
        let wait = p.round().await;
        assert_eq!(wait, Duration::from_secs(5));
        let text = root.read(STATE).unwrap().unwrap();
        assert_eq!(
            text,
            "{ \"interval\": 5, \"targets\": { \"gateway\": \"10.0.2.2\", \"internet\": \"1.1.1.1\", \"dns_server\": \"127.0.0.1\", \"dns_domain\": \"bad domain\", \"dns_servers\": [ { \"key\": \"127.0.0.1\", \"host\": \"127.0.0.1\", \"addr\": \"127.0.0.1\" } ], \"routes\": [ ] }, \"resolver\": \"resolv\", \"gateway_answers\": true, \"samples\": [ { \"t\": 1795974065, \"gateway\": 0.135, \"internet\": 9.93, \"dns_servers\": { \"127.0.0.1\": null }, \"dns\": null } ] }"
        );
        assert_eq!(runner.seen().len(), 2);
        // a restart carries the samples and the gateway's answers on
        let p2 = Probe::new(root.clone(), runner, clock, paths(&root));
        assert_eq!(p2.samples().len(), 1);
        assert!(p2.gw_answers);
    }

    #[tokio::test]
    async fn the_hour_a_sysupgrade_carried_is_taken_back_once() {
        let now = 1_795_974_065_i64;
        let carried_file = format!("{HISTORY}/{CARRIED}");
        let hour = |newest: i64| {
            format!(
                "{{ \"targets\": {{ \"gateway\": \"10.0.2.2\" }}, \"gateway_answers\": true, \"samples\": [ {{ \"t\": {}, \"internet\": 9.1 }}, {{ \"t\": {newest}, \"internet\": 9.4 }} ] }}",
                newest - 3000
            )
        };
        let netquality = "config netquality 'netquality'\n\toption enabled '1'\n";
        let (_dir, root) = fixture(&format!(
            "{netquality}config logs 'logs'\n\toption persist_netquality '1'\n"
        ));
        std::fs::create_dir_all(root.path(HISTORY)).unwrap();
        let clock = FakeClock::new(u64::try_from(now).unwrap());

        // the first start on the new image, a few minutes after the flash: taken, and gone
        std::fs::write(root.path(&carried_file), hour(now - 240)).unwrap();
        let p = Probe::new(root.clone(), FakeRunner::new(), clock.clone(), paths(&root));
        assert_eq!(p.samples().len(), 2);
        assert!(p.gw_answers);
        assert!(!root.exists(&carried_file));

        // one left behind for hours (the probe was off): not taken, and gone too
        std::fs::write(root.path(&carried_file), hour(now - 2 * 3600)).unwrap();
        let p = Probe::new(root.clone(), FakeRunner::new(), clock.clone(), paths(&root));
        assert_eq!(p.samples().len(), 0);
        assert!(!root.exists(&carried_file));

        // a restart of the service carries on from /tmp, and leaves the carried file alone
        std::fs::write(root.path(STATE), hour(now)).unwrap();
        std::fs::write(root.path(&carried_file), hour(now - 240)).unwrap();
        let p = Probe::new(root.clone(), FakeRunner::new(), clock.clone(), paths(&root));
        assert_eq!(p.samples().len(), 2);
        assert!(root.exists(&carried_file));

        // not kept after a restart (switched off, or no logs section): an earlier
        // image's flash carried it anyway; it's removed and not taken
        for config in [
            format!("{netquality}config logs 'logs'\n\toption persist_netquality '0'\n"),
            netquality.to_owned(),
        ] {
            let (_dir, root) = fixture(&config);
            std::fs::create_dir_all(root.path(HISTORY)).unwrap();
            std::fs::write(root.path(&carried_file), hour(now - 240)).unwrap();
            let p = Probe::new(root.clone(), FakeRunner::new(), clock.clone(), paths(&root));
            assert_eq!(p.samples().len(), 0);
            assert!(!root.exists(&carried_file));
        }
    }

    #[tokio::test]
    async fn minutes_and_quarters_are_written() {
        let (_dir, root) = fixture(
            "config netquality 'netquality'\n\toption enabled '1'\n\toption routes '0'\n\toption dns_domain 'bad domain'\n",
        );
        let mut runner = FakeRunner::new();
        for _ in 0..400 {
            runner = runner
                .answer("/bin/ping -c 1 -W 1", Output::ok("no answer\n"))
                .answer("/bin/ping -c 1 -W 2", pinged("12.000"));
        }
        // 2026-11-29 23:44:00 UTC, a round every 5 s past midnight
        let start = 1_795_995_840;
        let clock = FakeClock::new(start);
        let mut p = Probe::new(root.clone(), runner, clock.clone(), paths(&root));
        for _ in 0..(20 * 12) {
            let _ = p.round().await;
            clock.advance(Duration::from_secs(5));
        }
        // in RAM, as a router comes
        assert!(!root.exists(HISTORY));
        let day = root
            .read(format!("{HISTORY_RAM}/2026-11-29.jsonl"))
            .unwrap()
            .unwrap();
        let first = day.lines().next().unwrap();
        assert_eq!(
            first,
            "{\"t\":1795995840,\"internet\":[12.0,12.0,0,12],\"dns\":[null,null,12,12],\"dns_servers\":{\"127.0.0.1\":[null,null,12,12]}}"
        );
        assert_eq!(day.lines().count(), 16);
        let next = root
            .read(format!("{HISTORY_RAM}/2026-11-30.jsonl"))
            .unwrap()
            .unwrap();
        assert_eq!(next.lines().count(), 3);
        let quarters = root
            .read(format!("{HISTORY_RAM}/2026-11-29-15m.jsonl"))
            .unwrap()
            .unwrap();
        // the quarter it started in (one minute of it), then a whole one
        assert_eq!(
            quarters,
            "{\"t\":1795995000,\"internet\":[12.0,12.0,0,12],\"dns\":[null,null,12,12],\"dns_servers\":{\"127.0.0.1\":[null,null,12,12]}}\n\
             {\"t\":1795995900,\"internet\":[12.0,12.0,0,180],\"dns\":[null,null,180,180],\"dns_servers\":{\"127.0.0.1\":[null,null,180,180]}}\n"
        );
        // the gateway never answered: no gateway in the minutes
        assert!(!day.contains("gateway"));
        // the hour's samples, no more
        assert_eq!(p.samples().len(), 240);
    }

    #[tokio::test]
    async fn old_days_are_deleted() {
        let (_dir, root) = fixture(
            "config netquality 'netquality'\n\toption routes '0'\n\toption history_days '1'\n\toption dns_domain 'x y'\n",
        );
        std::fs::create_dir_all(root.path(HISTORY_RAM)).unwrap();
        for f in [
            "2026-11-27.jsonl",
            "2026-11-27-15m.jsonl",
            "2026-11-28.jsonl",
            "notes.txt",
        ] {
            std::fs::write(root.path(format!("{HISTORY_RAM}/{f}")), "").unwrap();
        }
        let mut runner = FakeRunner::new();
        for _ in 0..30 {
            runner = runner.answer("/bin/ping", Output::ok(""));
        }
        let clock = FakeClock::new(1_795_974_050);
        let mut p = Probe::new(root.clone(), runner, clock.clone(), paths(&root));
        for _ in 0..4 {
            let _ = p.round().await;
            clock.advance(Duration::from_secs(5));
        }
        let mut left = root.list(HISTORY_RAM);
        left.sort();
        assert_eq!(left, ["2026-11-28.jsonl", "2026-11-29.jsonl", "notes.txt"]);
    }

    /// `n` minutes of rounds, 5 s apart.
    async fn minutes(p: &mut Probe<FakeRunner, FakeClock>, clock: &FakeClock, n: u64) {
        for _ in 0..n * 12 {
            let _ = p.round().await;
            clock.advance(Duration::from_secs(5));
        }
    }

    #[tokio::test]
    async fn a_move_that_failed_is_tried_again() {
        let (_dir, root) = fixture(
            "config netquality 'netquality'\n\toption routes '0'\n\toption dns_domain 'x y'\n",
        );
        std::fs::create_dir_all(root.path(HISTORY)).unwrap();
        std::fs::write(
            root.path(format!("{HISTORY}/2026-11-28.jsonl")),
            "{\"t\":1}\n",
        )
        .unwrap();
        // RAM's folder can't be made: a file is in its place
        std::fs::write(root.path(HISTORY_RAM), "").unwrap();
        let mut runner = FakeRunner::new();
        for _ in 0..60 {
            runner = runner.answer("/bin/ping", Output::ok(""));
        }
        let clock = FakeClock::new(1_795_976_465);
        let mut p = Probe::new(root.clone(), runner, clock.clone(), paths(&root));
        minutes(&mut p, &clock, 1).await;
        assert!(root.exists(format!("{HISTORY}/2026-11-28.jsonl")));
        // in the way no more: the next minute moves them
        std::fs::remove_file(root.path(HISTORY_RAM)).unwrap();
        minutes(&mut p, &clock, 1).await;
        assert!(root.exists(format!("{HISTORY_RAM}/2026-11-28.jsonl")));
        assert!(!root.exists(HISTORY));
    }

    #[tokio::test]
    async fn the_switch_moves_the_day_files() {
        let off =
            "config netquality 'netquality'\n\toption routes '0'\n\toption dns_domain 'x y'\n";
        let (_dir, root) = fixture(off);
        // left on the storage from when they were kept there, and the sysupgrade's last hour
        std::fs::create_dir_all(root.path(HISTORY)).unwrap();
        std::fs::write(
            root.path(format!("{HISTORY}/2026-11-29.jsonl")),
            "{\"t\":1}\n",
        )
        .unwrap();
        let mut runner = FakeRunner::new();
        for _ in 0..60 {
            runner = runner.answer("/bin/ping", Output::ok(""));
        }
        // 2026-11-29 14:21:05 UTC
        let clock = FakeClock::new(1_795_976_465);
        let mut p = Probe::new(root.clone(), runner, clock.clone(), paths(&root));
        std::fs::write(root.path(format!("{HISTORY}/{CARRIED}")), "{}").unwrap();
        minutes(&mut p, &clock, 2).await;
        // off: in RAM, the older line first; the carried hour stays for its reader
        let ram = root
            .read(format!("{HISTORY_RAM}/2026-11-29.jsonl"))
            .unwrap()
            .unwrap();
        assert!(
            ram.starts_with("{\"t\":1}\n") && ram.lines().count() > 1,
            "{ram}"
        );
        assert_eq!(root.list(HISTORY), [CARRIED]);
        // on: back on the storage, nothing left in RAM
        std::fs::write(
            root.path("/etc/config/milkflint"),
            format!("{off}config logs 'logs'\n\toption persist_netquality '1'\n"),
        )
        .unwrap();
        minutes(&mut p, &clock, 1).await;
        let kept = root
            .read(format!("{HISTORY}/2026-11-29.jsonl"))
            .unwrap()
            .unwrap();
        assert!(kept.starts_with(&ram), "{kept}");
        assert!(kept.lines().count() > ram.lines().count());
        assert!(!root.exists(HISTORY_RAM));
    }

    #[tokio::test]
    async fn a_dns_server_that_answers() {
        // a pretend DNS server on a port of its own
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let at = server.local_addr().unwrap();
        let answering = tokio::spawn(async move {
            let mut buf = [0_u8; 512];
            for _ in 0..2 {
                let (n, from) = server.recv_from(&mut buf).await.unwrap();
                let q = &buf[..n];
                let mut a = q[..2].to_vec();
                a.extend_from_slice(&[0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0]);
                // the question back (without the OPT record), and an A
                let qend = 12 + q[12..].iter().position(|b| *b == 0).unwrap() + 5;
                a.extend_from_slice(&q[12..qend]);
                a.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 1, 2, 3, 4]);
                let _ = server.send_to(&a, from).await.unwrap();
            }
        });
        let v = dns_lookup("openwrt.org", &format!("127.0.0.1#{}", at.port())).await;
        assert!(
            v.as_f64().is_some_and(|ms| (0.0..2000.0).contains(&ms)),
            "{v}"
        );
        // the answer is for the name as asked, in its case
        let other = dns_lookup("OpenWrt.org", &format!("127.0.0.1#{}", at.port())).await;
        assert!(other.is_number());
        answering.await.unwrap();
        assert_eq!(dns_lookup("bad name", "127.0.0.1").await, Value::Null);
        assert_eq!(
            dns_lookup("openwrt.org", "not-an-address").await,
            Value::Null
        );
    }

    #[tokio::test]
    async fn nothing_answering_takes_the_whole_timeout() {
        let silent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let at = silent.local_addr().unwrap();
        let t0 = Instant::now();
        let v = dns_lookup("openwrt.org", &format!("127.0.0.1#{}", at.port())).await;
        assert_eq!(v, Value::Null);
        let took = t0.elapsed();
        assert!(took >= Duration::from_millis(1900) && took < Duration::from_millis(3000));
        // and it asked twice, a second apart
        let silent = silent.into_std().unwrap();
        silent.set_nonblocking(true).unwrap();
        let mut buf = [0_u8; 512];
        let mut n = 0;
        while silent.recv_from(&mut buf).is_ok() {
            n += 1;
        }
        assert_eq!(n, 2);
    }

    /// What a pretend DNS server says to a name.
    #[derive(Debug, Clone, Copy)]
    enum Says {
        /// This address.
        A(&'static str),
        /// An alias of another name, which has this address.
        Alias(&'static str, &'static str),
        /// No such name.
        NoName,
        /// It exists, without an address.
        Empty,
        /// It won't answer that.
        Refused,
    }

    /// A pretend DNS server on a port of its own, and the names it was asked
    /// for. A name it isn't told about gets no answer.
    async fn dns_server(
        told: &'static [(&'static str, Says)],
    ) -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
        let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let at = sock.local_addr().unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&asked);
        drop(tokio::spawn(async move {
            let mut buf = [0_u8; 512];
            while let Ok((n, from)) = sock.recv_from(&mut buf).await {
                let q = &buf[..n];
                let qend = 12 + q[12..].iter().position(|b| *b == 0).unwrap() + 5;
                let (name, _) = milkflint_sys::resolv::read_name(q, 12).unwrap();
                log.lock().unwrap().push(name.clone());
                let Some((_, says)) = told.iter().find(|(n, _)| *n == name) else {
                    continue;
                };
                let record = |owner: &[u8], ty: u8, data: &[u8]| {
                    let mut r = owner.to_vec();
                    r.extend_from_slice(&[0, ty, 0, 1, 0, 0, 0, 60, 0]);
                    r.push(u8::try_from(data.len()).unwrap());
                    r.extend_from_slice(data);
                    r
                };
                let ip = |a: &str| a.parse::<Ipv4Addr>().unwrap().octets();
                let (rcode, records) = match says {
                    Says::A(a) => (0, vec![record(&[0xc0, 12], 1, &ip(a))]),
                    Says::Alias(to, a) => {
                        let to = milkflint_sys::resolv::encode_name(to).unwrap();
                        (0, vec![record(&[0xc0, 12], 5, &to), record(&to, 1, &ip(a))])
                    }
                    Says::NoName => (3, Vec::new()),
                    Says::Empty => (0, Vec::new()),
                    Says::Refused => (5, Vec::new()),
                };
                let mut r = q[..2].to_vec();
                r.extend_from_slice(&[0x81, 0x80 | rcode, 0, 1, 0]);
                r.push(u8::try_from(records.len()).unwrap());
                r.extend_from_slice(&[0, 0, 0, 0]);
                r.extend_from_slice(&q[12..qend]);
                r.extend(records.concat());
                let _ = sock.send_to(&r, from).await;
            }
        }));
        (at, asked)
    }

    /// A router whose dnsmasq forwards to dnsproxy, which uses `servers`
    /// (the lines of its section), with a round's pings unanswered.
    fn encrypted(netquality: &str, servers: &str) -> (tempfile::TempDir, Root, FakeRunner) {
        let (dir, root) = fixture(&format!("config netquality 'netquality'\n{netquality}"));
        let conf = "/var/etc/dnsmasq.conf.cfg01411c";
        for d in ["/var/etc", "/proc/101"] {
            std::fs::create_dir_all(root.path(d)).unwrap();
        }
        for (path, text) in [
            (conf, "no-resolv\nserver=127.0.0.1#5453\n".to_owned()),
            ("/proc/101/comm", "dnsmasq\n".to_owned()),
            (
                "/proc/101/cmdline",
                format!("/usr/sbin/dnsmasq\0-C\0{conf}\0"),
            ),
            (
                "/etc/config/dnsproxy",
                format!(
                    "config dnsproxy 'global'\n\toption enabled '1'\n\nconfig dnsproxy 'servers'\n{servers}"
                ),
            ),
        ] {
            std::fs::write(root.path(path), text).unwrap();
        }
        let mut runner = FakeRunner::new();
        for _ in 0..60 {
            runner = runner.answer("/bin/ping", Output::ok(""));
        }
        (dir, root, runner)
    }

    /// The addresses the probe's file has for its DNS servers.
    fn dns_addresses(root: &Root) -> Vec<(String, Value)> {
        let state: Value = root.read_json(STATE).unwrap();
        state["targets"]["dns_servers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| (t["key"].as_str().unwrap().to_owned(), t["addr"].clone()))
            .collect()
    }

    /// The forum's report: the DNS server the lookups go to refuses the names
    /// of other encrypted DNS servers, which dnsproxy finds at its bootstrap
    /// servers.
    #[tokio::test]
    async fn a_filter_that_refuses_the_other_servers_names() {
        let (filter, _) = dns_server(&[
            ("dns.first.example", Says::A("192.0.2.1")),
            ("dns.second.example", Says::Empty),
            ("dns.third.example", Says::NoName),
        ])
        .await;
        let (bootstrap, _) = dns_server(&[
            ("dns.first.example", Says::A("192.0.2.1")),
            ("dns.second.example", Says::A("192.0.2.2")),
            ("dns.third.example", Says::A("192.0.2.3")),
        ])
        .await;
        let (_dir, root, runner) = encrypted(
            NO_ROUTES,
            &format!(
                "\tlist upstream 'https://dns.first.example/dns-query/abc'\n\tlist fallback 'https://dns.second.example/dns-query'\n\tlist fallback 'tls://dns.third.example'\n\tlist bootstrap '{bootstrap}'\n"
            ),
        );
        let (mut p, _) = probe(&root, runner, filter);
        let _ = p.round().await;
        assert_eq!(
            dns_addresses(&root),
            [
                ("dns.first.example".to_owned(), json!("192.0.2.1")),
                ("dns.second.example".to_owned(), json!("192.0.2.2")),
                ("dns.third.example".to_owned(), json!("192.0.2.3")),
            ]
        );
    }

    /// A probe whose own nameserver is `own`, and the clock it runs by.
    fn probe(
        root: &Root,
        runner: FakeRunner,
        own: SocketAddr,
    ) -> (Probe<FakeRunner, FakeClock>, FakeClock) {
        let clock = FakeClock::new(1_795_974_065);
        let mut p = Probe::new(root.clone(), runner, clock.clone(), paths(root));
        p.nameservers = Some(vec![own]);
        (p, clock)
    }

    /// No routes, and a domain that's asked nowhere: `null` for each server
    /// that would be.
    const NO_ROUTES: &str = "\toption routes '0'\n\toption dns_domain 'bad domain'\n";

    /// A server whose address nobody gives wasn't asked: no time for it, not
    /// a lookup without an answer. It's looked up again after a minute.
    #[tokio::test]
    async fn a_server_whose_address_is_unknown_isnt_asked() {
        let (own, asked) = dns_server(&[
            ("dns.first.example", Says::A("0.0.0.0")),
            ("dns.second.example", Says::A("192.0.2.2")),
        ])
        .await;
        let (_dir, root, runner) = encrypted(
            NO_ROUTES,
            "\tlist upstream 'https://dns.first.example/dns-query'\n\tlist upstream 'https://dns.second.example/dns-query'\n",
        );
        let (mut p, clock) = probe(&root, runner, own);
        let times = |p: &Probe<FakeRunner, FakeClock>| {
            let mut s = p.samples().pop().unwrap();
            let s = s.as_object_mut().unwrap();
            (
                s.remove("dns_servers").unwrap(),
                s.remove("dns").unwrap(),
                s.remove("dns_asked"),
            )
        };
        for _ in 0..12 {
            let _ = p.round().await;
            assert_eq!(
                times(&p),
                (
                    json!({"dns.second.example": null}),
                    Value::Null,
                    Some(json!(false))
                )
            );
            clock.advance(Duration::from_secs(5));
        }
        assert_eq!(asked.lock().unwrap().len(), 2, "once each in a minute");
        // where lookups go isn't read again each round, as it is while it's asked and silent
        assert!(p.path.is_some());

        // found: asked from then on
        let (own, asked) = dns_server(&[("dns.first.example", Says::A("192.0.2.1"))]).await;
        p.nameservers = Some(vec![own]);
        let _ = p.round().await;
        assert_eq!(*asked.lock().unwrap(), ["dns.first.example"]);
        assert_eq!(
            times(&p),
            (
                json!({"dns.first.example": null, "dns.second.example": null}),
                Value::Null,
                None
            )
        );
        assert!(p.path.is_none());

        // the minutes count only the rounds that asked it
        clock.advance(Duration::from_secs(60));
        let _ = p.round().await;
        let day = root
            .read(format!("{HISTORY_RAM}/2026-11-29.jsonl"))
            .unwrap()
            .unwrap();
        let minutes: Vec<Value> = day
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(minutes.len(), 2, "{day}");
        assert_eq!(minutes[0]["dns"], Value::Null);
        assert_eq!(
            minutes[0]["dns_servers"],
            json!({"dns.second.example": [null, null, 11, 11]})
        );
        assert_eq!(minutes[1]["dns"], json!([null, null, 1, 1]));
    }

    /// Bootstrap servers that filter, give an alias, or don't answer.
    #[tokio::test]
    async fn bootstrap_servers_of_all_kinds() {
        let (filter, _) = dns_server(&[
            ("dns.first.example", Says::NoName),
            ("dns.second.example", Says::A("0.0.0.0")),
            ("dns.third.example", Says::Refused),
        ])
        .await;
        let (other, _) = dns_server(&[
            ("dns.first.example", Says::A("192.0.2.1")),
            (
                "dns.second.example",
                Says::Alias("near.second.example", "192.0.2.2"),
            ),
            ("dns.third.example", Says::A("192.0.2.3")),
        ])
        .await;
        let (own, own_asked) = dns_server(&[("dns.fourth.example", Says::A("192.0.2.4"))]).await;
        let (_dir, root, runner) = encrypted(
            NO_ROUTES,
            &format!(
                "\tlist upstream 'https://dns.first.example/dns-query'\n\tlist upstream 'https://dns.second.example/dns-query'\n\tlist upstream 'tls://dns.third.example'\n\tlist upstream 'quic://dns.fourth.example'\n\tlist bootstrap '{filter}'\n\tlist bootstrap '{other}'\n"
            ),
        );
        let (mut p, _) = probe(&root, runner, own);
        let _ = p.round().await;
        let found = |k: &str, a: &str| (k.to_owned(), json!(a));
        assert_eq!(
            dns_addresses(&root),
            [
                found("dns.first.example", "192.0.2.1"),
                found("dns.second.example", "192.0.2.2"),
                found("dns.third.example", "192.0.2.3"),
                // the bootstrap servers didn't answer: the router's own DNS knew it
                found("dns.fourth.example", "192.0.2.4"),
            ]
        );
        assert_eq!(*own_asked.lock().unwrap(), ["dns.fourth.example"]);
    }

    /// An address is kept for an hour, and longer while nothing gives a new one.
    #[tokio::test]
    async fn an_address_is_looked_up_once_an_hour() {
        let (bootstrap, asked) = dns_server(&[("dns.first.example", Says::A("192.0.2.1"))]).await;
        let (own, own_asked) = dns_server(&[("dns.first.example", Says::NoName)]).await;
        let servers = |bootstrap: SocketAddr| {
            format!(
                "\tlist upstream 'https://dns.first.example/dns-query'\n\tlist bootstrap '{bootstrap}'\n"
            )
        };
        let (_dir, root, runner) = encrypted(NO_ROUTES, &servers(bootstrap));
        let (mut p, clock) = probe(&root, runner, own);
        for _ in 0..12 {
            let _ = p.round().await;
            clock.advance(Duration::from_secs(299));
        }
        assert_eq!(asked.lock().unwrap().len(), 1);
        clock.advance(Duration::from_secs(15));
        let _ = p.round().await;
        assert_eq!(asked.lock().unwrap().len(), 2);
        assert!(own_asked.lock().unwrap().is_empty());

        // nothing knows it any more: the address stays
        std::fs::write(
            root.path("/etc/config/dnsproxy"),
            format!(
                "config dnsproxy 'global'\n\toption enabled '1'\n\nconfig dnsproxy 'servers'\n{}",
                servers(own)
            ),
        )
        .unwrap();
        clock.advance(Duration::from_secs(3601));
        let _ = p.round().await;
        assert_eq!(own_asked.lock().unwrap().len(), 2);
        assert_eq!(
            dns_addresses(&root),
            [("dns.first.example".to_owned(), json!("192.0.2.1"))]
        );
    }

    /// Nothing answering holds a round up no longer for many names than for one.
    #[tokio::test]
    async fn names_are_looked_up_all_at_once() {
        let (silent, asked) = dns_server(&[]).await;
        let (_dir, root, runner) = encrypted(
            "\toption dns_domain 'bad domain'\n",
            &format!(
                "\tlist upstream 'https://dns.first.example/dns-query'\n\tlist upstream 'https://dns.second.example/dns-query'\n\tlist upstream 'https://dns.third.example/dns-query'\n\tlist upstream 'https://dns.fourth.example/dns-query'\n\tlist bootstrap '{silent}'\n"
            ),
        );
        let (mut p, _) = probe(&root, runner.clone(), silent);
        let t0 = Instant::now();
        let _ = p.round().await;
        // 6 s: the servers' at the bootstrap server and at the router's own, then
        // the routes'; one name after another they'd be 22 s
        assert!(t0.elapsed() < Duration::from_secs(12), "{:?}", t0.elapsed());
        // each twice
        assert_eq!(asked.lock().unwrap().len(), (4 * 2 + 3) * 2);
        // none is said to have failed
        let s = p.samples().pop().unwrap();
        assert_eq!(s["dns_servers"], json!({}));
        assert_eq!(s["routes"], json!({}));
        // only the gateway and the internet target were pinged
        assert_eq!(runner.seen().len(), 2);
    }

    /// A route's name is an ordinary one, for the router's own DNS alone; the
    /// address a filter gives for it isn't pinged, being this router's.
    #[tokio::test]
    async fn a_route_that_is_filtered_isnt_pinged() {
        let (bootstrap, asked) = dns_server(&[
            ("dns.first.example", Says::A("192.0.2.1")),
            ("uk.example", Says::A("192.0.2.9")),
        ])
        .await;
        let (own, _) = dns_server(&[
            ("uk.example", Says::A("0.0.0.0")),
            ("eu.example", Says::A("192.0.2.7")),
            ("us.example", Says::NoName),
        ])
        .await;
        let (_dir, root, runner) = encrypted(
            "\toption dns_domain 'bad domain'\n\toption route_uk 'uk.example'\n\toption route_eu 'eu.example'\n\toption route_us 'us.example'\n",
            &format!(
                "\tlist upstream 'https://dns.first.example/dns-query'\n\tlist bootstrap '{bootstrap}'\n"
            ),
        );
        let (mut p, _) = probe(&root, runner.clone(), own);
        let _ = p.round().await;
        assert_eq!(p.samples().pop().unwrap()["routes"], json!({"eu": null}));
        assert_eq!(*asked.lock().unwrap(), ["dns.first.example"]);
        let pinged: Vec<String> = runner.seen().iter().map(Cmd::display).collect();
        assert_eq!(pinged.len(), 3, "{pinged:?}");
        assert!(pinged[2].ends_with(" 192.0.2.7"), "{pinged:?}");
    }

    #[tokio::test]
    async fn pings_only_hosts() {
        let runner = FakeRunner::new().answer("/bin/ping", pinged("1.000"));
        assert_eq!(ping(&runner, "/bin/ping", Some("-f"), 1).await, Value::Null);
        assert_eq!(ping(&runner, "/bin/ping", None, 1).await, Value::Null);
        assert_eq!(runner.seen().len(), 0);
        assert_eq!(
            ping(&runner, "/bin/ping", Some("1.1.1.1"), 1).await,
            json!(1.0)
        );
        assert_eq!(runner.seen()[0].display(), "/bin/ping -c 1 -W 1 1.1.1.1");
    }

    #[tokio::test]
    async fn incremental_state_matches_full_ucjson_and_evicts() {
        // interval = 300 -> keep = 12; run 15 rounds so the VecDeque evicts 3.
        let (_dir, root) = fixture(
            "config netquality 'netquality'\n\toption enabled '1'\n\toption interval '300'\n\toption routes '0'\n\toption history_days '0'\n\toption dns_domain 'bad domain'\n",
        );
        let mut runner = FakeRunner::new();
        for i in 0..15_u32 {
            runner = runner
                .answer("/bin/ping -c 1 -W 1", pinged("0.250"))
                .answer("/bin/ping -c 1 -W 2", pinged(&format!("{}.125", i + 10)));
        }
        let start = 1_795_974_000_u64;
        let clock = FakeClock::new(start);
        let mut p = Probe::new(root.clone(), runner, clock.clone(), paths(&root));
        for _ in 0..15 {
            let _ = p.round().await;
            let text = root.read(STATE).unwrap().unwrap();
            let parsed: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(text, ucjson::to_string(&parsed));
            clock.advance(Duration::from_secs(300));
        }
        let samples = p.samples();
        assert_eq!(samples.len(), 12);
        assert_eq!(samples[0]["t"], json!(start + 3 * 300));
        assert_eq!(samples[11]["t"], json!(start + 14 * 300));
    }

    #[tokio::test]
    async fn settings_cache_reloads_when_uci_changes() {
        let (_dir, root) = fixture(
            "config netquality 'netquality'\n\toption enabled '1'\n\toption interval '5'\n\toption ping_target '1.1.1.1'\n\toption routes '0'\n\toption dns_domain 'bad domain'\n",
        );
        let runner = FakeRunner::new()
            .answer("/bin/ping -c 1 -W 1 10.0.2.2", pinged("0.200"))
            .answer("/bin/ping -c 1 -W 2 1.1.1.1", pinged("9.000"))
            .answer("/bin/ping -c 1 -W 1 10.0.2.2", pinged("0.200"))
            .answer("/bin/ping -c 1 -W 2 8.8.8.8", pinged("11.000"));
        let clock = FakeClock::new(1_795_974_065);
        let mut p = Probe::new(root.clone(), runner.clone(), clock.clone(), paths(&root));
        assert_eq!(p.round().await, Duration::from_secs(5));
        // Update config (different size + mtime invalidates cache)
        std::fs::write(
            root.path("/etc/config/milkflint"),
            "config netquality 'netquality'\n\toption enabled '1'\n\toption interval '15'\n\toption ping_target '8.8.8.8'\n\toption routes '0'\n\toption dns_domain 'bad domain'\n",
        )
        .unwrap();
        clock.advance(Duration::from_secs(5));
        assert_eq!(p.round().await, Duration::from_secs(15));
        let ran: Vec<String> = runner.seen().iter().map(Cmd::display).collect();
        assert!(
            ran.iter().any(|c| c == "/bin/ping -c 1 -W 2 8.8.8.8"),
            "{ran:?}"
        );
    }
}
