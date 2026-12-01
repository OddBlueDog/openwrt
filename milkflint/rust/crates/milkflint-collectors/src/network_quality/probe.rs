//! The probe: pings and DNS lookups timed every few seconds.
//!
//! `/usr/libexec/milkflint/netquality`, procd service
//! `milkflint-network-quality`: every `interval` seconds it times a ping to
//! the WAN gateway, one to an internet target and a DNS lookup at each DNS
//! server devices use, and keeps the last hour of samples in
//! `/tmp/milkflint/netquality.json`; once a minute it pings a server each in
//! the UK, Europe and the US. Each minute's rounds are summed up in a line
//! of a day file under `/root/milkflint-netquality`, each quarter hour's in
//! a `-15m` file beside it: appended, never rewritten, whole days deleted
//! when they're too old. It only reads and measures.
//!
//! As the ucode probe measured: pings by `/bin/ping -c 1 -W <s>` (busybox's
//! own round-trip time, read from its output), DNS lookups as ucode's
//! `resolv` module made them (one `A` question with EDNS0, asked again
//! after a second, given up after two; the time from asking to the answer),
//! here natively over a UDP socket instead of in ucode.
//!
//! For tests: `NETQUALITY_PING` (a program standing in for ping),
//! `NETQUALITY_STATE`, `NETQUALITY_HISTORY` (where it writes).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use milkflint_core::{uc, ucjson};
use milkflint_sys::tz;
use milkflint_sys::uci::Uci;
use milkflint_sys::{Clock, Cmd, Root, Runner};
use serde_json::{Map, Value, json};
use tokio::net::UdpSocket;
use tracing::warn;

use super::dns;
use super::dns_path::{DnsPath, Lookups, Target};
use super::model::{
    self, PATH_EVERY, QUARTER, RESOLVE_EVERY, RESOLVE_RETRY, ROUTE_EVERY, Settings,
};

/// Where the probe keeps its files.
pub const DIR: &str = "/tmp/milkflint";
/// The last hour of samples, for `milkflint.netquality status`.
pub const STATE: &str = "/tmp/milkflint/netquality.json";
/// The minute and quarter-hour summaries, one file a UTC day.
pub const HISTORY: &str = "/root/milkflint-netquality";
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
    /// The day files' folder.
    pub history: String,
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

/// A whole number for the time and counts it keeps.
fn secs(clock: &impl Clock) -> i64 {
    i64::try_from(clock.unix_secs()).unwrap_or(i64::MAX)
}

/// The probe and what it carries from round to round.
#[derive(Debug)]
pub struct Probe<R, C> {
    root: Root,
    runner: R,
    clock: C,
    paths: Paths,
    dns_path: DnsPath,
    path: Option<Lookups>,
    path_at: i64,
    addrs: HashMap<String, Addr>,
    samples: Vec<Value>,
    minute: Option<i64>,
    minute_rounds: Vec<Value>,
    gw_addr: Option<Value>,
    gw_answers: bool,
    route_at: i64,
    quarter: Option<i64>,
    quarter_minutes: Vec<Value>,
}

impl<R: Runner + Clone + 'static, C: Clock> Probe<R, C> {
    /// A probe carrying on from the last run's samples (a restart of the
    /// service, not of the router), and from its gateway if it answered.
    pub fn new(root: Root, runner: R, clock: C, paths: Paths) -> Self {
        let prev: Value = root
            .read(&paths.state)
            .ok()
            .flatten()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        let samples = prev
            .get("samples")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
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
            dns_path: DnsPath::default(),
            path: None,
            path_at: 0,
            addrs: HashMap::new(),
            samples,
            minute: None,
            minute_rounds: Vec::new(),
            gw_addr,
            gw_answers,
            route_at: 0,
            quarter: None,
            quarter_minutes: Vec::new(),
        }
    }

    /// The samples kept.
    pub fn samples(&self) -> &[Value] {
        &self.samples
    }

    /// One ping's round-trip time in ms, `null` when nothing answered.
    async fn ping(&self, host: Option<&str>, timeout: u64) -> Value {
        ping(&self.runner, &self.paths.ping, host, timeout).await
    }

    /// A host name's address, looked up again after an hour (a minute
    /// after a failure).
    async fn route_addr(&mut self, host: &Value) -> Option<String> {
        let key = uc::template(Some(host));
        let now = secs(&self.clock);
        let cached = self.addrs.get(&key).cloned();
        if cached
            .as_ref()
            .is_none_or(|c| now >= c.next || c.next.saturating_sub(now) > RESOLVE_EVERY)
        {
            let a = match host.as_str() {
                Some(h) => resolve(&self.root, h).await,
                None => None,
            };
            let next = secs(&self.clock).saturating_add(if a.is_some() {
                RESOLVE_EVERY
            } else {
                RESOLVE_RETRY
            });
            let addr = a.or_else(|| cached.and_then(|c| c.addr));
            drop(self.addrs.insert(key.clone(), Addr { addr, next }));
        }
        self.addrs.get(&key).and_then(|c| c.addr.clone())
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
        let path = self
            .path
            .clone()
            .unwrap_or_else(|| self.dns_path.lookups(&self.root));
        let dnsproxy = Uci::new(self.root.clone()).load("dnsproxy").ok().flatten();
        // the host names it asks for, looked up (if due) before it's asked
        let mut asked: Vec<String> = Vec::new();
        let first = {
            let addrs = &self.addrs;
            let mut record = |h: &str| {
                asked.push(h.to_owned());
                addrs.get(h).and_then(|c| c.addr.clone())
            };
            self.dns_path.dns_targets(
                &self.root,
                dnsproxy.as_ref(),
                s.dns_server.as_ref(),
                &mut record,
                &path,
            )
        };
        if asked.is_empty() {
            return first;
        }
        for h in &asked {
            let _ = self.route_addr(&json!(h)).await;
        }
        let addrs = &self.addrs;
        let mut cached = |h: &str| addrs.get(h).and_then(|c| c.addr.clone());
        self.dns_path.dns_targets(
            &self.root,
            dnsproxy.as_ref(),
            s.dns_server.as_ref(),
            &mut cached,
            &path,
        )
    }

    /// One ping to each route's server, all at once: `{ uk: ms|null, ... }`.
    async fn route_round(&mut self, routes: &[model::Route]) -> Value {
        let mut hosts = Vec::new();
        for r in routes {
            hosts.push(self.route_addr(&r.host).await);
        }
        let mut set = tokio::task::JoinSet::new();
        for (i, h) in hosts.into_iter().enumerate() {
            let runner = self.runner.clone();
            let program = self.paths.ping.clone();
            drop(set.spawn(async move { (i, ping(&runner, &program, h.as_deref(), 2).await) }));
        }
        let mut got = vec![Value::Null; routes.len()];
        while let Some(Ok((i, v))) = set.join_next().await {
            if let Some(slot) = got.get_mut(i) {
                *slot = v;
            }
        }
        Value::Object(
            routes
                .iter()
                .zip(got)
                .map(|(r, v)| (r.key.to_owned(), v))
                .collect(),
        )
    }

    /// Appends a line to a history file.
    fn append(&self, name: &str, line: &Value) {
        let path = self.root.path(format!("{}/{name}", self.paths.history));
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
    /// than `history_days` deleted.
    fn record_minute(&mut self, t: i64, s: &Settings) {
        let line = model::minute_line(t, &self.minute_rounds, &s.routes, self.gw_answers);
        let dir = self.root.path(&self.paths.history);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            warn!("{}: {e}", dir.display());
        }
        self.append(&format!("{}.jsonl", tz::day_name(t)), &line);
        self.record_quarter(line);
        let names = self.root.list(&self.paths.history);
        for f in model::expired_days(&names, t, s.history_days) {
            drop(std::fs::remove_file(dir.join(f)));
        }
    }

    /// One round; returns how long to wait before the next.
    pub async fn round(&mut self) -> Duration {
        let uci = Uci::new(self.root.clone());
        let milkflint = uci.load("milkflint").ok().flatten();
        let s = Settings::from_section(milkflint.as_ref().and_then(|p| p.section("netquality")));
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
        let gw_ms = self.ping(gw.as_deref(), 1).await;
        if !gw_ms.is_null() {
            self.gw_answers = true;
        }
        let t = secs(&self.clock);
        let internet = self.ping(s.ping_target.as_str(), 2).await;
        let mut servers = Map::new();
        for d in &dns_ts {
            let v = match (&d.addr, s.dns_domain.as_str()) {
                (Some(addr), Some(domain)) => dns_lookup(domain, addr).await,
                _ => Value::Null,
            };
            drop(servers.insert(d.key.clone(), v));
        }
        let main = dns_ts
            .first()
            .and_then(|d| servers.get(&d.key))
            .cloned()
            .unwrap_or(Value::Null);
        // no answer: where lookups go may have changed, so the next round
        // looks again rather than counting them lost until then
        if main.is_null() {
            self.path = None;
        }
        let mut sample = Map::new();
        drop(sample.insert("t".to_owned(), json!(t)));
        drop(sample.insert("gateway".to_owned(), gw_ms));
        drop(sample.insert("internet".to_owned(), internet));
        drop(sample.insert("dns_servers".to_owned(), Value::Object(servers)));
        drop(sample.insert("dns".to_owned(), main));
        if !s.routes.is_empty() && t.saturating_sub(self.route_at) >= ROUTE_EVERY {
            self.route_at = t;
            let routes = self.route_round(&s.routes).await;
            drop(sample.insert("routes".to_owned(), routes));
        }
        let sample = Value::Object(sample);
        self.samples.push(sample.clone());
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
        if self.samples.len() > keep {
            let extra = self.samples.len().saturating_sub(keep);
            drop(self.samples.drain(..extra));
        }
        self.write_state(&s, gw.as_deref(), &dns_ts);
        let took = self.clock.monotonic().saturating_sub(started);
        let interval = Duration::from_secs(u64::try_from(s.interval).unwrap_or(5));
        interval.saturating_sub(took)
    }

    fn write_state(&self, s: &Settings, gw: Option<&str>, dns_ts: &[Target]) {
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
        let state = json!({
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
            "samples": self.samples
        });
        let text = ucjson::to_string(&state);
        if let Err(e) = self
            .root
            .write_atomic(&self.paths.state, text.as_bytes(), 0o644)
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

async fn recv(sock: Option<&UdpSocket>, buf: &mut [u8]) -> std::io::Result<(usize, SocketAddr)> {
    match sock {
        Some(s) => s.recv_from(buf).await,
        None => std::future::pending().await,
    }
}

/// Asks `servers` for `name`'s `A` records as resolv does (all at once,
/// again after `timeout / tries`, again at once after a server failure;
/// an answer of another kind, such as a refusal, waited past) and gives
/// the first answer or "no such name" with the time it took.
async fn ask(servers: &[SocketAddr], name: &str) -> Option<(dns::Reply, Duration)> {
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
    let mut next_send = t0;
    let mut buf4 = vec![0_u8; 4096];
    let mut buf6 = vec![0_u8; 4096];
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
        let got = tokio::time::timeout_at(until.into(), async {
            tokio::select! {
                r = recv(v4.as_ref(), &mut buf4) => r.map(|(n, from)| (buf4.get(..n).and_then(dns::parse), from)),
                r = recv(v6.as_ref(), &mut buf6) => r.map(|(n, from)| (buf6.get(..n).and_then(dns::parse), from)),
            }
        })
        .await;
        let (parsed, from) = match got {
            Ok(Ok(pair)) => pair,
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
            0 | 3 => return Some((reply, t0.elapsed())),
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
    match ask(&[addr], domain).await {
        Some((reply, took)) if reply.addresses(domain).next().is_some() => {
            serde_json::Number::from_f64(took.as_secs_f64() * 1000.0)
                .map_or(Value::Null, Value::Number)
        }
        _ => Value::Null,
    }
}

/// A host name's IPv4 address through the router's own resolver.
async fn resolve(root: &Root, host: &str) -> Option<String> {
    if !host.is_empty() && host.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return Some(host.to_owned());
    }
    if !model::domain_ok(host) {
        return None;
    }
    let servers = dns::nameservers(&root.read_or_empty("/etc/resolv.conf"));
    let (reply, _) = ask(&servers, host).await?;
    let mut out = String::new();
    let first = reply.addresses(host).next()?;
    write!(out, "{first}").ok()?;
    Some(out)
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
            ping: "/bin/ping".to_owned(),
        }
    }

    fn pinged(ms: &str) -> Output {
        Output::ok(format!(
            "PING x (x): 56 data bytes\n64 bytes from x: seq=0 ttl=64 time={ms} ms\n"
        ))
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
        let day = root
            .read(format!("{HISTORY}/2026-11-29.jsonl"))
            .unwrap()
            .unwrap();
        let first = day.lines().next().unwrap();
        assert_eq!(
            first,
            "{\"t\":1795995840,\"internet\":[12.0,12.0,0,12],\"dns\":[null,null,12,12],\"dns_servers\":{\"127.0.0.1\":[null,null,12,12]}}"
        );
        assert_eq!(day.lines().count(), 16);
        let next = root
            .read(format!("{HISTORY}/2026-11-30.jsonl"))
            .unwrap()
            .unwrap();
        assert_eq!(next.lines().count(), 3);
        let quarters = root
            .read(format!("{HISTORY}/2026-11-29-15m.jsonl"))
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
        std::fs::create_dir_all(root.path(HISTORY)).unwrap();
        for f in [
            "2026-11-27.jsonl",
            "2026-11-27-15m.jsonl",
            "2026-11-28.jsonl",
            "notes.txt",
        ] {
            std::fs::write(root.path(format!("{HISTORY}/{f}")), "").unwrap();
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
        let mut left = root.list(HISTORY);
        left.sort();
        assert_eq!(left, ["2026-11-28.jsonl", "2026-11-29.jsonl", "notes.txt"]);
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
}
