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
//! `resolv` module made them (`lookup.rs`).
//!
//! An encrypted DNS server is known by its host name, looked up where
//! dnsproxy looks it up: at its bootstrap servers. The router's own DNS goes
//! through those very servers, and one that filters may refuse the others'
//! names. A server or a route whose address isn't known isn't asked, and a
//! sample has no time for it (nor for the main server: `dns_asked` is false).
//! `null` is one that didn't answer.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{Ipv4Addr, SocketAddr};
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use milkflint_core::{uc, ucjson};
use milkflint_sys::tz;
use milkflint_sys::uci::{self, Package};
use milkflint_sys::{Cmd, Host, Root, Runner, kept};
use serde_json::{Map, Value, json};
use tracing::warn;

use super::dns;
use super::dns_path::{DNSPROXY_PORT, DnsPath, Forward, Lookups, Target, bootstrap_servers};
use super::icmp;
use super::lookup::{dns_lookup, question_id, resolve};
use super::model::{
    self, PATH_EVERY, QUARTER, RESOLVE_EVERY, RESOLVE_RETRY, ROUTE_EVERY, Settings,
};
use crate::append;
use crate::told::Told;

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
/// The clock was set when it moved this many seconds more or less than the
/// time that went by.
const CLOCK_SET: u64 = 60;
const PING: &str = "/bin/ping";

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

/// Whether there are day files in `dir`.
pub(super) fn has_days(root: &Root, dir: &str) -> bool {
    root.list(dir).iter().any(|n| {
        Path::new(n)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"))
    })
}

/// Whether the day files are kept on the router's storage
/// (`milkflint.logs.persist_netquality`). They stay where they are while
/// the settings can't be read.
pub(super) fn on_storage(root: &Root) -> bool {
    kept::chosen_since(root, "persist_netquality", || has_days(root, HISTORY))
}

/// The last hour a sysupgrade carried over ([`CARRIED`]): read once, as the
/// probe first starts on the new image, and taken only while its newest
/// sample is recent, so a copy left behind can't bring back an old hour, and
/// while Network Quality is kept after a restart. An earlier image's flash
/// carried it either way: with the switch off it's removed unread.
fn carried(root: &Root, now: i64) -> Value {
    let path = format!("{HISTORY}/{CARRIED}");
    let Some(text) = root.read(&path).ok().flatten() else {
        return Value::Null;
    };
    if let Err(e) = std::fs::remove_file(root.path(&path)) {
        warn!("{path}: {e}");
    }
    if !on_storage(root) {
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

/// A round's times, in ms (`null`: no answer).
struct Times {
    /// When, epoch seconds.
    t: i64,
    gateway: Value,
    internet: Value,
    /// Each DNS server's that was asked.
    servers: Map<String, Value>,
    /// The routes', when they were due.
    routes: Option<Value>,
}

/// The probe and what it carries from round to round.
#[derive(Debug)]
pub struct Probe<R> {
    host: Host<R>,
    /// The nameservers (tests); `None`: `/etc/resolv.conf`'s.
    nameservers: Option<Vec<SocketAddr>>,
    dns_path: DnsPath,
    path: Option<Lookups>,
    path_at: i64,
    settings_cache: Option<(UciStamp, Settings)>,
    dnsproxy_cache: Option<(UciStamp, Option<Arc<Package>>)>,
    addrs: HashMap<String, Addr>,
    /// Pre-serialized `ucjson` strings for the last hour's samples (O(1) per
    /// round instead of re-cloning and re-formatting all 720 samples every 5 s).
    samples: VecDeque<String>,
    samples_bytes: usize,
    state_buf: String,
    state_told: Told,
    /// The last round's time, by the clock and by the steady one.
    last: Option<(i64, i64)>,
    minute: Option<i64>,
    minute_rounds: Vec<Value>,
    gw_addr: Option<Value>,
    gw_answers: bool,
    route_at: i64,
    quarter: Option<i64>,
    quarter_minutes: Vec<Value>,
    /// The day files' folder now (`None` before the first minute).
    history_dir: Option<&'static str>,
    /// The folder the other one's day files were last moved into: until a
    /// move there works, it's tried again each minute.
    moved_to: Option<&'static str>,
    last_pruned: Option<(String, i64)>,
    native_icmp: bool,
    icmp_id: u16,
    icmp_seq: u16,
}

impl<R: Runner + 'static> Probe<R> {
    /// A probe carrying on from the last run's samples (a restart of the
    /// service), or from those a sysupgrade carried over ([`CARRIED`]), and
    /// from its gateway if it answered.
    pub fn new(host: Host<R>) -> Self {
        let prev: Value = host
            .root
            .read(STATE)
            .ok()
            .flatten()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        let prev = if prev.is_null() {
            carried(&host.root, host.now())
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
            host,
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
            state_told: Told::default(),
            last: None,
            minute: None,
            minute_rounds: Vec::new(),
            gw_addr,
            gw_answers,
            route_at: 0,
            quarter: None,
            quarter_minutes: Vec::new(),
            history_dir: None,
            moved_to: None,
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
        let stamp = uci_stamp(&self.host.root, "milkflint");
        // (settings that can't be read don't say that they are the defaults)
        if let Some((cached_stamp, cached)) = &self.settings_cache
            && (*cached_stamp == stamp
                || uci::unreadable(&self.host.root, &["milkflint"]).is_some())
        {
            return cached.clone();
        }
        let milkflint = self.host.uci("milkflint");
        let mut s =
            Settings::from_section(milkflint.as_ref().and_then(|p| p.section("netquality")));
        s.persist = on_storage(&self.host.root);
        self.settings_cache = Some((stamp, s.clone()));
        s
    }

    /// UCI `dnsproxy`, parsed again only when its files have changed.
    fn dnsproxy(&mut self) -> Option<Arc<Package>> {
        let stamp = uci_stamp(&self.host.root, "dnsproxy");
        if let Some((cached_stamp, cached)) = &self.dnsproxy_cache
            && *cached_stamp == stamp
        {
            return cached.clone();
        }
        let pkg = self.host.uci("dnsproxy").map(Arc::new);
        self.dnsproxy_cache = Some((stamp, pkg.clone()));
        pkg
    }

    /// The router's own nameservers.
    fn nameservers(&self) -> Vec<SocketAddr> {
        self.nameservers
            .clone()
            .unwrap_or_else(|| dns::nameservers(&self.host.root.read_or_empty("/etc/resolv.conf")))
    }

    /// The address kept for a host name.
    fn addr(&self, host: &str) -> Option<String> {
        self.addrs.get(host)?.addr.clone()
    }

    /// Looks up those of `hosts` that are due, all at once: an hour after
    /// the last time, a minute after a failure. `bootstrap`: servers to ask
    /// before the router's own. Whether any were due.
    async fn look_up(&mut self, hosts: Vec<String>, bootstrap: Vec<SocketAddr>) -> bool {
        let now = self.host.now();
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
            let next = self.host.now().saturating_add(if found.is_some() {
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
        let now = self.host.now();
        let fresh = now >= self.path_at && now.saturating_sub(self.path_at) < PATH_EVERY;
        let path = if let Some(path) = self.path.take().filter(|_| fresh) {
            path
        } else {
            self.path_at = now;
            self.dns_path.lookups(&self.host.root)
        };
        let to_dnsproxy = |f: &Forward| f.local && f.port == DNSPROXY_PORT;
        let dnsproxy = if path.forwards.iter().any(to_dnsproxy) {
            self.dnsproxy()
        } else {
            None
        };
        let dnsproxy = dnsproxy.as_deref();
        let (mut targets, hosts) = self.targets(s, &path, dnsproxy);
        let bootstrap = dnsproxy.map_or_else(Vec::new, bootstrap_servers);
        if self.look_up(hosts, bootstrap).await {
            targets = self.targets(s, &path, dnsproxy).0;
        }
        self.path = Some(path);
        targets
    }

    /// Those servers with the addresses kept, and the host names among them.
    fn targets(
        &mut self,
        s: &Settings,
        path: &Lookups,
        dnsproxy: Option<&Package>,
    ) -> (Vec<Target>, Vec<String>) {
        let mut hosts = Vec::new();
        let addrs = &self.addrs;
        let mut kept = |host: &str| {
            hosts.push(host.to_owned());
            addrs.get(host)?.addr.clone()
        };
        let manual = s.dns_server.as_ref();
        let targets = self
            .dns_path
            .dns_targets(&self.host.root, dnsproxy, manual, &mut kept, path);
        (targets, hosts)
    }

    /// One ping to each route's server, all at once: `{ uk: ms|null, ... }`,
    /// without those whose address isn't known.
    async fn route_round(&mut self, routes: &[model::Route]) -> Value {
        let hosts = self.route_addrs(routes).await;
        let mut set = tokio::task::JoinSet::new();
        for (i, h) in hosts.into_iter().enumerate() {
            let Some(h) = h else { continue };
            let host = self.host.clone();
            drop(set.spawn(async move { (i, ping(&host, Some(&h), 2).await) }));
        }
        let mut got = vec![None; routes.len()];
        while let Some(Ok((i, v))) = set.join_next().await {
            if let Some(slot) = got.get_mut(i) {
                *slot = Some(v);
            }
        }
        route_times(routes, got)
    }

    /// Pings `hosts`, each with its timeout in seconds, all at once: IPv4
    /// addresses over one raw socket, others by `/bin/ping`. One that isn't
    /// known isn't asked. `None` where there are no raw sockets.
    async fn ping_all(&mut self, hosts: &[(Option<&str>, u64)]) -> Option<Vec<Option<Value>>> {
        let router = &self.host;
        let v4 = |host: Option<&str>| host?.parse::<Ipv4Addr>().ok();
        let batch: Vec<(Ipv4Addr, Duration)> = hosts
            .iter()
            .filter_map(|&(host, timeout)| Some((v4(host)?, Duration::from_secs(timeout))))
            .collect();
        let others = async {
            let mut times = Vec::new();
            for &(host, timeout) in hosts.iter().filter(|(h, _)| v4(*h).is_none()) {
                times.push(match host {
                    Some(_) => Some(ping(router, host, timeout).await),
                    None => None,
                });
            }
            times
        };
        let native = icmp::ping_batch(&batch, self.icmp_id, &mut self.icmp_seq, &*router.clock);
        let (native, others) = tokio::join!(native, others);
        let (mut native, mut others) = (native?.into_iter(), others.into_iter());
        let time = |&(host, _): &(Option<&str>, u64)| {
            if v4(host).is_some() {
                native.next().map(Value::from)
            } else {
                others.next().flatten()
            }
        };
        Some(hosts.iter().map(time).collect())
    }

    /// The gateway, the internet target, the DNS servers and (when due) the
    /// routes' servers, all timed at once.
    async fn probe_native(
        &mut self,
        s: &Settings,
        gw: Option<&str>,
        dns_ts: &[Target],
        routes_due: bool,
    ) -> Option<Times> {
        let t = self.host.now();
        let known = if routes_due {
            self.route_addrs(&s.routes).await
        } else {
            Vec::new()
        };
        let mut hosts = vec![(gw, 1), (s.ping_target.as_str(), 2)];
        hosts.extend(known.iter().map(|h| (h.as_deref(), 2)));
        let dns = probe_dns_servers(dns_ts, s.dns_domain.as_str());
        let (times, servers) = tokio::join!(self.ping_all(&hosts), dns);
        let mut times = times?.into_iter();
        let mut next = || times.next().flatten().unwrap_or(Value::Null);
        Some(Times {
            t,
            gateway: next(),
            internet: next(),
            servers,
            routes: routes_due.then(|| route_times(&s.routes, times)),
        })
    }

    /// Where the day files go, as `s` has it: the files already in the
    /// other folder moved here first (at the first minute, and when the
    /// switch changes; a move that failed is tried again each minute), so
    /// the history carries on.
    fn history_dir(&mut self, s: &Settings) -> &'static str {
        let (want, other) = if s.persist {
            (HISTORY, HISTORY_RAM)
        } else {
            (HISTORY_RAM, HISTORY)
        };
        if self.moved_to != Some(want) {
            // the sysupgrade's last hour stays for [`carried`]: it's read at the start
            match move_days(&self.host.root, other, want) {
                Ok(_) => self.moved_to = Some(want),
                Err(e) => warn!("{other} to {want}: {e}"),
            }
        }
        if self.history_dir != Some(want) {
            self.history_dir = Some(want);
            self.last_pruned = None;
        }
        want
    }

    /// Appends a line to a history file.
    fn append(&self, name: &str, line: &Value) {
        let dir = self.history_dir.unwrap_or(HISTORY_RAM);
        let path = self.host.root.path(format!("{dir}/{name}"));
        if let Err(e) = append::line(&path, &model::history_line(line)) {
            let path = path.display();
            warn!("{path}: {e}");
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

    /// The day's minutes before `t` that no quarter hour has yet: a restart
    /// or a power cut came before its end.
    fn unsummed(&self, folder: &str, day: &str, t: i64) -> Vec<Value> {
        let lines = |name: String| {
            let text = self.host.root.read_lossy(format!("{folder}/{name}.jsonl"));
            model::day_lines(&text.unwrap_or_default())
        };
        let at = |l: &Value| l.get("t").and_then(Value::as_i64);
        let quarters = lines(format!("{day}-15m"));
        let from = quarters
            .last()
            .and_then(at)
            .map_or(0, |q| q.saturating_add(QUARTER));
        let mut left = lines(day.to_owned());
        left.retain(|l| at(l).is_some_and(|m| (from..t).contains(&m)));
        left
    }

    /// The line for the minute starting at `t`, then the day files older
    /// than `history_days` deleted (pruned once per UTC day or setting change).
    fn record_minute(&mut self, t: i64, s: &Settings) {
        let line = model::minute_line(t, &self.minute_rounds, &s.routes, self.gw_answers);
        let folder = self.history_dir(s);
        let dir = self.host.root.path(folder);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            let dir = dir.display();
            warn!("{dir}: {e}");
        }
        let day = tz::day_name(t);
        if self.quarter.is_none() {
            for before in self.unsummed(folder, &day, t) {
                self.record_quarter(before);
            }
        }
        self.append(&format!("{day}.jsonl"), &line);
        self.record_quarter(line);
        let needs_prune = self
            .last_pruned
            .as_ref()
            .is_none_or(|(d, days)| *d != day || *days != s.history_days);
        if needs_prune {
            let names = self.host.root.list(folder);
            for f in model::expired_days(&names, t, s.history_days) {
                drop(std::fs::remove_file(dir.join(f)));
            }
            self.last_pruned = Some((day, s.history_days));
        }
    }

    /// One round; returns how long to wait before the next.
    pub async fn round(&mut self) -> Duration {
        let s = self.settings();
        let started = self.host.clock.monotonic();
        let gw = model::gateway(&self.host.root.read_or_empty("/proc/net/route"));
        let dns_ts = self.dns_targets(&s).await;
        if let Some(g) = gw
            .as_ref()
            .filter(|g| self.gw_addr.as_ref() != Some(&json!(g)))
        {
            self.gw_addr = Some(json!(g));
            self.gw_answers = false;
        }

        let due = self.routes_due(&s, self.host.now()).await;
        let native = if self.native_icmp {
            self.probe_native(&s, gw.as_deref(), &dns_ts, due).await
        } else {
            None
        };
        let times = if let Some(times) = native {
            times
        } else {
            // without raw sockets (not root) there won't be any later either
            self.native_icmp = false;
            self.probe_subprocess(&s, gw.as_deref(), &dns_ts, due).await
        };
        let t = times.t;
        self.clock_set(t);

        if !times.gateway.is_null() {
            self.gw_answers = true;
        }
        // `None`: its address isn't known, so it wasn't asked
        let main = dns_ts.first().and_then(|d| times.servers.get(&d.key));
        let main = main.cloned();
        // no answer: where lookups go may have changed, so the next round
        // looks again rather than counting them lost until then
        if main == Some(Value::Null) {
            self.path = None;
        }
        let mut sample = Map::new();
        drop(sample.insert("t".to_owned(), json!(t)));
        drop(sample.insert("gateway".to_owned(), times.gateway));
        drop(sample.insert("internet".to_owned(), times.internet));
        drop(sample.insert("dns_servers".to_owned(), Value::Object(times.servers)));
        if main.is_none() {
            drop(sample.insert("dns_asked".to_owned(), json!(false)));
        }
        // there either way: a page from an earlier version needs it
        drop(sample.insert("dns".to_owned(), main.unwrap_or(Value::Null)));
        if let Some(routes) = times.routes {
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
        let took = self.host.clock.monotonic().saturating_sub(started);
        let interval = Duration::from_secs(u64::try_from(s.interval).unwrap_or(5));
        interval.saturating_sub(took)
    }

    /// A round at `t`. If the clock was set since the last one, as it is
    /// when a router without a battery has started, the times of those
    /// before it were wrong: the minute they're in isn't recorded, and the
    /// quarter hour starts over as after a restart.
    fn clock_set(&mut self, t: i64) {
        let steady = self.host.steady();
        if let Some((then, steady_then)) = self.last.replace((t, steady))
            && t.saturating_sub(then)
                .abs_diff(steady.saturating_sub(steady_then))
                > CLOCK_SET
        {
            self.minute = None;
            self.minute_rounds.clear();
            self.quarter = None;
            self.quarter_minutes.clear();
        }
    }

    /// Whether the routes' servers are asked this round: every
    /// [`ROUTE_EVERY`], but not over a backup line kept for little use.
    async fn routes_due(&mut self, s: &Settings, t: i64) -> bool {
        // (either way: the clock may be set back)
        if s.routes.is_empty() || t.abs_diff(self.route_at) < ROUTE_EVERY {
            return false;
        }
        self.route_at = t;
        !self.on_metered_backup().await
    }

    /// Whether Multi-WAN is sending traffic over a link marked to use little
    /// data.
    async fn on_metered_backup(&self) -> bool {
        let metered = model::metered_links(self.host.uci("mwan3").as_ref());
        if metered.is_empty() {
            return false;
        }
        let status =
            Cmd::new("/bin/ubus").args(["call", "mwan3", "status", r#"{"section":"policies"}"#]);
        let out = self.host.run(status).await.unwrap_or_default();
        let policies = serde_json::from_slice(&out.stdout).unwrap_or_default();
        model::carries(&policies, &metered)
    }

    /// The same, one after another, the pings by `/bin/ping`.
    async fn probe_subprocess(
        &mut self,
        s: &Settings,
        gw: Option<&str>,
        dns_ts: &[Target],
        routes_due: bool,
    ) -> Times {
        let gateway = ping(&self.host, gw, 1).await;
        let t = self.host.now();
        Times {
            t,
            gateway,
            internet: ping(&self.host, s.ping_target.as_str(), 2).await,
            servers: probe_dns_servers(dns_ts, s.dns_domain.as_str()).await,
            routes: if routes_due {
                Some(self.route_round(&s.routes).await)
            } else {
                None
            },
        }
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
        self.state_buf.reserve(need);
        self.state_buf.push_str(head_prefix);
        self.state_buf.push_str(", \"samples\": [");
        for (i, sample_json) in self.samples.iter().enumerate() {
            self.state_buf.push_str(if i == 0 { " " } else { ", " });
            self.state_buf.push_str(sample_json);
        }
        self.state_buf.push_str(" ] }");
        let root = &self.host.root;
        let saved = root.write_atomic(STATE, self.state_buf.as_bytes(), 0o644);
        self.state_told.say(STATE, saved);
    }

    /// Runs until the process is stopped.
    pub async fn run(&mut self) {
        if let Err(e) = std::fs::create_dir_all(self.host.root.path(DIR)) {
            warn!("{DIR}: {e}");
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

/// `ping -c 1 -W <timeout> <target>`'s round-trip time in ms, `null` when
/// nothing answered or the target can't be one.
async fn ping<R: Runner>(host: &Host<R>, target: Option<&str>, timeout: u64) -> Value {
    let Some(target) = target.filter(|h| model::host_ok(h)) else {
        return Value::Null;
    };
    let cmd = Cmd::new(PING)
        .args(["-c", "1", "-W", &timeout.to_string(), target])
        // -W counts from the echo sent; a host name is looked up first
        .timeout(Duration::from_secs(timeout.saturating_add(10)))
        .max_stdout(64 * 1024);
    host.run(cmd)
        .await
        .and_then(|out| model::ping_time(&out.stdout_text()))
        .unwrap_or(Value::Null)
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
    use std::time::Instant;

    use super::super::tests::{Says, dns_server};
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
    async fn routes_are_left_alone_over_a_backup_kept_for_little_use() {
        let (_dir, root) = fixture("config netquality 'netquality'\n");
        let status = |share: u8| {
            Output::ok(format!(
                r#"{{"policies":{{"ipv4":{{"mf_ipv4":[{{"interface":"wan_usb","percent":{share}}}]}}}}}}"#
            ))
        };
        let runner = FakeRunner::new()
            .answer("/bin/ubus call mwan3 status", status(100))
            .answer("/bin/ubus call mwan3 status", status(0));
        let clock = FakeClock::new(1_795_974_065);
        let mut p = Probe::new(Host::new(root.clone(), runner.clone(), clock));
        let s = p.settings();
        // no Multi-WAN, or no link marked: nothing is asked
        assert!(p.routes_due(&s, 1000).await);
        assert!(!p.routes_due(&s, 1001).await);
        assert_eq!(runner.seen().len(), 0);
        std::fs::write(
            root.path("/etc/config/mwan3"),
            "config interface 'wan_usb'\n\toption mf_metered '1'\n",
        )
        .unwrap();
        // the backup is carrying: left out, and not asked about again until due
        assert!(!p.routes_due(&s, 2000).await);
        assert!(!p.routes_due(&s, 2001).await);
        // back on the main line
        assert!(p.routes_due(&s, 3000).await);
        // and where Multi-WAN doesn't say
        assert!(p.routes_due(&s, 4000).await);
        assert_eq!(runner.seen().len(), 3);
    }

    #[tokio::test]
    async fn routes_go_on_after_the_clock_is_set_back() {
        let (_dir, root) = fixture("config netquality 'netquality'\n");
        let mut p = Probe::new(Host::new(
            root,
            FakeRunner::new(),
            FakeClock::new(1_795_974_065),
        ));
        let s = p.settings();
        assert!(p.routes_due(&s, 1_795_974_065).await);
        assert!(!p.routes_due(&s, 1_795_974_064).await);
        // an hour back: not an hour without the routes
        assert!(p.routes_due(&s, 1_795_970_465).await);
        assert!(!p.routes_due(&s, 1_795_970_470).await);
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
        let mut p = Probe::new(Host::new(root.clone(), runner.clone(), clock.clone()));
        let wait = p.round().await;
        assert_eq!(wait, Duration::from_secs(5));
        let text = root.read(STATE).unwrap().unwrap();
        assert_eq!(
            text,
            "{ \"interval\": 5, \"targets\": { \"gateway\": \"10.0.2.2\", \"internet\": \"1.1.1.1\", \"dns_server\": \"127.0.0.1\", \"dns_domain\": \"bad domain\", \"dns_servers\": [ { \"key\": \"127.0.0.1\", \"host\": \"127.0.0.1\", \"addr\": \"127.0.0.1\" } ], \"routes\": [ ] }, \"resolver\": \"resolv\", \"gateway_answers\": true, \"samples\": [ { \"t\": 1795974065, \"gateway\": 0.135, \"internet\": 9.93, \"dns_servers\": { \"127.0.0.1\": null }, \"dns\": null } ] }"
        );
        assert_eq!(runner.seen().len(), 2);
        // a restart carries the samples and the gateway's answers on
        let p2 = Probe::new(Host::new(root.clone(), runner, clock));
        assert_eq!(p2.samples().len(), 1);
        assert!(p2.gw_answers);
    }

    #[tokio::test]
    async fn servers_without_a_name_to_ask_for() {
        let server = |key: &str, addr: Option<&str>| Target {
            key: key.into(),
            host: key.into(),
            addr: addr.map(str::to_owned),
        };
        // (one whose own address isn't known has no time at all)
        let servers = [server("a", Some("127.0.0.1#9")), server("b", None)];
        let times = probe_dns_servers(&servers, None).await;
        assert_eq!(Value::Object(times), json!({ "a": null }));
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
        let p = Probe::new(Host::new(root.clone(), FakeRunner::new(), clock.clone()));
        assert_eq!(p.samples().len(), 2);
        assert!(p.gw_answers);
        assert!(!root.exists(&carried_file));

        // one left behind for hours (the probe was off): not taken, and gone too
        std::fs::write(root.path(&carried_file), hour(now - 2 * 3600)).unwrap();
        let p = Probe::new(Host::new(root.clone(), FakeRunner::new(), clock.clone()));
        assert_eq!(p.samples().len(), 0);
        assert!(!root.exists(&carried_file));

        // a restart of the service carries on from /tmp, and leaves the carried file alone
        std::fs::write(root.path(STATE), hour(now)).unwrap();
        std::fs::write(root.path(&carried_file), hour(now - 240)).unwrap();
        let p = Probe::new(Host::new(root.clone(), FakeRunner::new(), clock.clone()));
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
            let p = Probe::new(Host::new(root.clone(), FakeRunner::new(), clock.clone()));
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
        let mut p = Probe::new(Host::new(root.clone(), runner, clock.clone()));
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

    #[test]
    fn a_line_a_power_cut_left_half_written_spoils_only_itself() {
        let (_dir, root) = fixture("config netquality 'netquality'\n");
        let p = Probe::new(Host::new(
            root.clone(),
            FakeRunner::new(),
            FakeClock::new(0),
        ));
        let day = format!("{HISTORY_RAM}/2026-11-29.jsonl");
        root.mkdir_all(HISTORY_RAM);
        std::fs::write(root.path(&day), "{\"t\":60}\n{\"t\":12").unwrap();
        p.append("2026-11-29.jsonl", &json!({ "t": 180 }));
        p.append("2026-11-29.jsonl", &json!({ "t": 240 }));
        let text = root.read(&day).unwrap().unwrap();
        assert_eq!(text, "{\"t\":60}\n{\"t\":12\n{\"t\":180}\n{\"t\":240}\n");
        assert_eq!(
            model::day_lines(&text),
            [json!({ "t": 60 }), json!({ "t": 180 }), json!({ "t": 240 })]
        );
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
        let mut p = Probe::new(Host::new(root.clone(), runner, clock.clone()));
        for _ in 0..4 {
            let _ = p.round().await;
            clock.advance(Duration::from_secs(5));
        }
        let mut left = root.list(HISTORY_RAM);
        left.sort();
        assert_eq!(left, ["2026-11-28.jsonl", "2026-11-29.jsonl", "notes.txt"]);
    }

    /// `n` minutes of rounds, 5 s apart.
    async fn minutes(p: &mut Probe<FakeRunner>, clock: &FakeClock, n: u64) {
        for _ in 0..n * 12 {
            let _ = p.round().await;
            clock.advance(Duration::from_secs(5));
        }
    }

    #[tokio::test]
    async fn a_folder_that_was_deleted_is_made_again() {
        let (_dir, root) = fixture(
            "config netquality 'netquality'\n\toption routes '0'\n\toption dns_domain 'x y'\n",
        );
        let clock = FakeClock::new(1_795_953_600);
        let mut p = Probe::new(Host::new(root.clone(), FakeRunner::new(), clock.clone()));
        minutes(&mut p, &clock, 2).await;
        std::fs::remove_dir_all(root.path(HISTORY_RAM)).unwrap();
        minutes(&mut p, &clock, 2).await;
        let day = root.read_or_empty(format!("{HISTORY_RAM}/2026-11-29.jsonl"));
        assert_eq!(day.lines().count(), 2);
    }

    /// A router without a battery starts at the last time it knew. What was
    /// lost before the time servers set the clock is no outage of that day.
    #[tokio::test]
    async fn rounds_from_before_the_clock_was_set_are_in_no_minute() {
        let (_dir, root) = fixture(
            "config netquality 'netquality'\n\toption routes '0'\n\toption dns_domain 'x y'\n",
        );
        // 2026-11-28 12:00:30 UTC, in truth noon the next day
        let noon = 1_795_953_600;
        let clock = FakeClock::new(noon + 30 - 86_400);
        let mut p = Probe::new(Host::new(root.clone(), FakeRunner::new(), clock.clone()));
        for _ in 0..3 {
            let _ = p.round().await;
            clock.advance(Duration::from_secs(5));
        }
        clock.set_wall(noon);
        minutes(&mut p, &clock, 2).await;
        // ... and an hour too far
        clock.set_wall(noon - 3600);
        minutes(&mut p, &clock, 1).await;
        let _ = p.round().await;
        assert_eq!(root.list(HISTORY_RAM), ["2026-11-29.jsonl"]);
        let day = root.read_or_empty(format!("{HISTORY_RAM}/2026-11-29.jsonl"));
        let kept: Vec<Value> = model::day_lines(&day);
        let at: Vec<_> = kept.iter().map(|l| (&l["t"], &l["internet"][3])).collect();
        assert_eq!(
            at,
            [
                (&json!(noon), &json!(12)),
                (&json!(noon - 3600), &json!(12)),
            ]
        );
    }

    #[tokio::test]
    async fn the_minutes_before_a_restart_are_in_their_quarter() {
        let (_dir, root) = fixture("config netquality 'netquality'\n\toption routes '0'\n");
        // 2026-11-29 12:00:00 UTC
        let noon = 1_795_953_600;
        let probe = || {
            Probe::new(Host::new(
                root.clone(),
                FakeRunner::new(),
                FakeClock::new(0),
            ))
        };
        let quarters = || -> Vec<(i64, i64)> {
            let text = root.read_or_empty(format!("{HISTORY_RAM}/2026-11-29-15m.jsonl"));
            model::day_lines(&text)
                .iter()
                .map(|l| (l["t"].as_i64().unwrap(), l["internet"][3].as_i64().unwrap()))
                .collect()
        };
        let s = Settings::from_section(None);
        let minute = |p: &mut Probe<FakeRunner>, m: i64| {
            p.minute_rounds = vec![json!({ "internet": 9 })];
            p.record_minute(noon + m * 60, &s);
        };
        let mut first = probe();
        for m in 0..20 {
            minute(&mut first, m);
        }
        assert_eq!(quarters(), [(noon, 15)]);
        // a power cut five minutes into the second quarter, back in the fourth
        let mut second = probe();
        for m in 46..62 {
            minute(&mut second, m);
        }
        assert_eq!(quarters(), [(noon, 15), (noon + 900, 5), (noon + 2700, 14)]);
        // and a restart in the middle of one
        let mut third = probe();
        for m in 62..77 {
            minute(&mut third, m);
        }
        assert_eq!(quarters().last(), Some(&(noon + 3600, 15)));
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
        let mut p = Probe::new(Host::new(root.clone(), runner, clock.clone()));
        minutes(&mut p, &clock, 1).await;
        assert!(root.exists(format!("{HISTORY}/2026-11-28.jsonl")));
        // in the way no more: the next minute moves them
        std::fs::remove_file(root.path(HISTORY_RAM)).unwrap();
        minutes(&mut p, &clock, 1).await;
        assert!(root.exists(format!("{HISTORY_RAM}/2026-11-28.jsonl")));
        assert!(!root.exists(HISTORY));
    }

    /// Started (after a crash) while `milkflint` is broken by hand: that
    /// doesn't say that nothing is kept after a restart.
    #[tokio::test]
    async fn the_day_files_stay_while_the_settings_cannot_be_read() {
        for (here, other) in [(HISTORY, HISTORY_RAM), (HISTORY_RAM, HISTORY)] {
            let (_dir, root) = fixture("config netquality 'netquality\n");
            root.mkdir_all(here);
            let day = root.path(format!("{here}/2026-11-29.jsonl"));
            std::fs::write(&day, "{\"t\":1}\n").unwrap();
            let clock = FakeClock::new(1_795_976_465);
            let host = Host::new(root.clone(), FakeRunner::new(), clock.clone());
            minutes(&mut Probe::new(host), &clock, 1).await;
            assert!(!has_days(&root, other), "{other}");
            let days = std::fs::read_to_string(&day).unwrap();
            assert!(days.lines().count() > 1, "written on in {here}: {days}");
        }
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
        let mut p = Probe::new(Host::new(root.clone(), runner, clock.clone()));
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

    /// The loop, on a router whose /tmp takes nothing: it goes on.
    #[tokio::test(start_paused = true)]
    async fn rounds_until_its_stopped() {
        let (_dir, root) = fixture(&format!(
            "config netquality 'netquality'\n\toption interval '10'\n{NO_ROUTES}"
        ));
        std::fs::remove_dir(root.path(DIR)).unwrap();
        std::fs::write(root.path(DIR), "").unwrap();
        let runner = FakeRunner::new();
        let logged = milkflint_ubus::testing::Logged::by(env!("CARGO_CRATE_NAME"));
        let mut p = Probe::new(Host::new(
            root.clone(),
            runner.clone(),
            FakeClock::new(1_795_974_065),
        ));
        let ended = tokio::time::timeout(Duration::from_secs(25), p.run()).await;
        assert!(ended.is_err());
        // the gateway and the internet target, three times
        assert_eq!(runner.seen().len(), 6);
        assert_eq!(p.samples().len(), 3);
        assert_eq!(root.read(DIR).unwrap().as_deref(), Some(""));
        // the folder, and the state: said once
        assert_eq!(logged.lines().len(), 2);
    }

    /// Pings over a raw socket where there may be one, by /bin/ping where
    /// not; a target that isn't an IPv4 address by /bin/ping either way.
    #[tokio::test]
    async fn native_pings_or_the_programs() {
        let (_dir, root) = fixture(
            "config netquality 'netquality'\n\toption ping_target '::1'\n\toption dns_domain 'bad domain'\n\toption route_uk '127.0.0.2'\n\toption route_eu '127.3'\n\toption route_us 'bad name'\n",
        );
        // the gateway: 127.0.0.1
        std::fs::write(
            root.path("/proc/net/route"),
            ROUTE.replace("0202000A", "0100007F"),
        )
        .unwrap();
        let mut runner = FakeRunner::new();
        for _ in 0..2 {
            runner = runner
                .answer("/bin/ping -c 1 -W 1 127.0.0.1", pinged("0.100"))
                .answer("/bin/ping -c 1 -W 2 ::1", pinged("0.200"))
                .answer("/bin/ping -c 1 -W 2 127.0.0.2", pinged("0.300"))
                .answer("/bin/ping -c 1 -W 2 127.3", pinged("0.400"));
        }
        let clock = FakeClock::new(1_795_974_065);
        let mut p = Probe::new(Host::new(root, runner.clone(), clock.clone())).with_native_icmp();
        let _ = p.round().await;
        let raw = milkflint_sys::sock::Stamped::icmp().is_ok();
        assert_eq!(p.native_icmp, raw);
        let s = p.samples().pop().unwrap();
        assert_eq!(s["internet"], json!(0.2));
        assert!(
            s["gateway"].is_number() && s["routes"]["uk"].is_number(),
            "{s}"
        );
        if raw {
            let programs: Vec<String> = runner.seen().iter().map(Cmd::display).collect();
            assert_eq!(
                programs,
                ["/bin/ping -c 1 -W 2 ::1", "/bin/ping -c 1 -W 2 127.3"]
            );
            assert_eq!(s["routes"]["eu"], json!(0.4));
        }
        // its address isn't known: not asked, not lost
        assert_eq!(s["routes"].get("us"), None);
        // the routes aren't due again so soon
        clock.advance(Duration::from_secs(5));
        let _ = p.round().await;
        let next = p.samples().pop().unwrap();
        assert!(next["gateway"].is_number());
        assert_eq!(next.get("routes"), None);
    }

    #[tokio::test]
    async fn the_routers_own_nameservers() {
        let (_dir, root) = fixture("");
        std::fs::write(root.path("/etc/resolv.conf"), "nameserver 192.0.2.53\n").unwrap();
        let p = Probe::new(Host::new(root, FakeRunner::new(), FakeClock::new(0)));
        assert_eq!(p.nameservers(), ["192.0.2.53:53".parse().unwrap()]);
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
    fn probe(root: &Root, runner: FakeRunner, own: SocketAddr) -> (Probe<FakeRunner>, FakeClock) {
        let clock = FakeClock::new(1_795_974_065);
        let mut p = Probe::new(Host::new(root.clone(), runner, clock.clone()));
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
        let times = |p: &Probe<FakeRunner>| {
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
        // Like a UCI commit, replace the file. A same-size rewrite can
        // share its timestamp with the original on the VM's tmpfs.
        root.write_atomic(
            "/etc/config/dnsproxy",
            format!(
                "config dnsproxy 'global'\n\toption enabled '1'\n\nconfig dnsproxy 'servers'\n{}",
                servers(own)
            )
            .as_bytes(),
            0o600,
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
        let host = Host::new(Root::at("/none"), runner.clone(), FakeClock::new(0));
        assert_eq!(ping(&host, Some("-f"), 1).await, Value::Null);
        assert_eq!(ping(&host, None, 1).await, Value::Null);
        assert_eq!(runner.seen().len(), 0);
        assert_eq!(ping(&host, Some("1.1.1.1"), 1).await, json!(1.0));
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
        let mut p = Probe::new(Host::new(root.clone(), runner, clock.clone()));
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
        let mut p = Probe::new(Host::new(root.clone(), runner.clone(), clock.clone()));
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
        // settings that can't be read: as they were
        std::fs::write(root.path("/etc/config/milkflint"), "config 'half\n").unwrap();
        assert_eq!(p.settings().interval, 15);
    }
}
