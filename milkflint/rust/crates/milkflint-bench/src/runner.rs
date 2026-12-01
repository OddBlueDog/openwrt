//! `bench-runner`: the router's side of a test bench run.
//!
//! Once a second it records what the router does (CPU per core and the
//! network threads, softirqs and softnet drops, interface counters, Smart
//! Queue's CAKE per tin and queue, connection tracking), every 2 s the
//! members' Wi-Fi stations, every 5 s how many connections are offloaded,
//! the Ethernet driver's drop counters and dnsmasq's. It starts
//! `bench-prober` and `bench-dns` (in its own process group, so its
//! watchdog's kill ends them too), and `bench-watchdog` (on its own). It
//! ends the run when the schedule is over, when a member stops it (the
//! stop file), or when no member has been heard from for 15 s. The bench
//! writes the run to `request.json` and starts it; it only reads: it never
//! changes a setting, a queue or the flow table.

pub mod model;

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::sync::Arc;
use std::time::Duration;

use milkflint_core::{uc, ucjson};
use milkflint_sys::{Cmd, Root, Runner, SystemRunner};
use milkflint_ubus::Bus;
use serde_json::{Map, Value, json};
use tokio::task::JoinHandle;

use self::model::{Reading, r3v};
use crate::links::{Net, SystemNet};
use crate::model::{HEARTBEAT, REQUEST, RUNS};
use crate::os::{self, BenchClock, SystemBenchClock};
use crate::uv;

pub const WATCHDOG: &str = "/usr/libexec/milkflint/bench-watchdog";
pub const PROBER: &str = "/usr/libexec/milkflint/bench-prober";
pub const DNS: &str = "/usr/libexec/milkflint/bench-dns";
const PORTS: &str = "/usr/libexec/milkflint/ports";
const TC: &str = "/sbin/tc";
const ETHTOOL: &str = "/usr/sbin/ethtool";
const DEBUGFS: &str = "/sys/kernel/debug/ieee80211";
/// The members' polls are its heartbeat.
const HEARD_MS: f64 = 15000.0;
/// The watchdog's deadline: the schedule's end and this, never more than
/// `MAX_MS` after the start.
const SLACK_MS: i64 = 20000;
const MAX_MS: f64 = 660_000.0;
const TICK_MS: f64 = 200.0;
const SAMPLE_MS: f64 = 1000.0;
/// A run is 600 s at most: this many samples is a bound, not a limit hit.
const MAX_SAMPLES: u64 = 720;
const CT_EVERY_MS: f64 = 10000.0;
const CT_SHARE: f64 = 0.01;
/// How long a bounded command may hold up a sample.
const BOUND: Duration = Duration::from_secs(2);

/// What the runner runs on.
#[derive(Debug)]
pub struct RunEnv<R: Runner = SystemRunner> {
    pub root: Root,
    pub runner: Arc<R>,
    pub clock: Arc<dyn BenchClock>,
    pub net: Arc<dyn Net>,
    /// This process's id.
    pub pid: u32,
}

impl RunEnv<SystemRunner> {
    /// The router itself.
    pub fn system() -> Self {
        Self {
            root: Root::system(),
            runner: Arc::new(SystemRunner),
            clock: Arc::new(SystemBenchClock),
            net: Arc::new(SystemNet::new(Root::system())),
            pid: std::process::id(),
        }
    }
}

/// `bench-runner`.
pub fn main() -> u8 {
    os::block_on(async {
        let bus = Bus::start(Vec::new());
        let code = run(&RunEnv::system(), &bus).await;
        bus.stop();
        code
    })
    .unwrap_or(1)
}

/// A command whose output is waited for [`BOUND`] at most; one that
/// hasn't finished holds off the next until it does (tc and ethtool
/// need the kernel's network lock, and block while it's stuck).
#[derive(Debug, Clone, Copy)]
enum Job {
    Tc,
    Eth,
}

type Sections = Vec<(String, String)>;

struct Recorder<'a, R: Runner> {
    env: &'a RunEnv<R>,
    bus: &'a Bus,
    req: Value,
    dir: String,
    wan: String,
    ifb: String,
    local: HashSet<String>,
    watched: Vec<(String, String)>,
    watched_at: f64,
    job: Option<JoinHandle<Sections>>,
    macs: HashMap<String, String>,
    prev: Option<Reading>,
    ct_next: f64,
    live_cake: Value,
    last_off: Value,
    /// `router.jsonl`, open to append.
    out: Option<std::fs::File>,
}

impl<R: Runner> Drop for Recorder<'_, R> {
    fn drop(&mut self) {
        if let Some(h) = self.job.take() {
            h.abort();
        }
    }
}

/// `sections()` of commands' outputs: a name twice keeps its first place
/// and its last text.
fn put(out: &mut Sections, name: &str, text: String) {
    if let Some(slot) = out.iter_mut().find(|(n, _)| n == name) {
        slot.1 = text;
    } else {
        out.push((name.to_owned(), text));
    }
}

async fn job_output<R: Runner>(runner: Arc<R>, job: Job, wan: String, ifb: String) -> Sections {
    let mut out = Sections::new();
    let runs: Vec<(String, Cmd)> = match job {
        Job::Tc => [wan, ifb]
            .into_iter()
            .map(|d| {
                let cmd = Cmd::new(TC).args(["-s", "-j", "qdisc", "show", "dev", &d]);
                (d, cmd)
            })
            .collect(),
        Job::Eth => [wan, "eth0".to_owned()]
            .into_iter()
            .map(|d| {
                let cmd = Cmd::new(ETHTOOL).args(["-S", &d]);
                (d, cmd)
            })
            .collect(),
    };
    for (name, cmd) in runs {
        let text = runner
            .run(cmd.timeout(Duration::from_secs(600)).in_caller_group())
            .await
            .map_or_else(|_| String::new(), |o| o.stdout_text());
        put(&mut out, &name, text);
    }
    out
}

impl<R: Runner + 'static> Recorder<'_, R> {
    fn now(&self) -> f64 {
        self.env.clock.now_ms()
    }

    const fn root(&self) -> &Root {
        &self.env.root
    }

    async fn bounded(&mut self, job: Job) -> Option<Sections> {
        if let Some(h) = &self.job {
            if !h.is_finished() {
                return None;
            }
            self.job = None;
        }
        let mut handle = tokio::spawn(job_output(
            Arc::clone(&self.env.runner),
            job,
            self.wan.clone(),
            self.ifb.clone(),
        ));
        match tokio::time::timeout(BOUND, &mut handle).await {
            Ok(Ok(sections)) => Some(sections),
            Ok(Err(_)) => None,
            Err(_) => {
                self.job = Some(handle);
                None
            }
        }
    }

    /// The threads that move packets and the bench's way in: pid -> name,
    /// found again every 30 s.
    fn find_watched(&mut self, t: f64) {
        if t - self.watched_at < 30000.0 {
            return;
        }
        self.watched_at = t;
        self.watched = self
            .root()
            .list("/proc")
            .into_iter()
            .filter(|p| p.as_bytes().first().is_some_and(u8::is_ascii_digit))
            .filter_map(|p| {
                let comm = self.root().read_or_empty(format!("/proc/{p}/comm"));
                let name = uv::trim(&comm).to_owned();
                model::watched_thread(&name).then_some((p, name))
            })
            .collect();
    }

    fn ticks(&self, pid: &str, children: bool) -> Option<i64> {
        model::proc_ticks(
            &self.root().read_or_empty(format!("/proc/{pid}/stat")),
            children,
        )
    }

    fn pid_ticks(&self, file: &str) -> Option<i64> {
        os::pid_file(self.root(), &format!("{}/{file}", self.dir))
            .and_then(|p| self.ticks(&p.to_string(), false))
    }

    fn reading(&self, t: f64) -> Reading {
        let read = |p: &str| self.root().read_or_empty(p);
        Reading {
            t,
            cpu: model::cpu_times(&read("/proc/stat")),
            sirq: model::net_softirqs(&read("/proc/softirqs")),
            sn: model::softnet(&read("/proc/net/softnet_stat")),
            ifs: model::if_counts(&read("/proc/net/dev"), &self.wan, &self.ifb),
            th: self
                .watched
                .iter()
                .map(|(p, name)| (p.clone(), name.clone(), self.ticks(p, false)))
                .collect(),
            own: self.ticks("self", true),
            prober: self.pid_ticks("prober.pid"),
            dns: self.pid_ticks("dns.pid"),
        }
    }

    /// Member hardware address -> member, from the neighbour table.
    fn member_macs(&self) -> HashMap<String, String> {
        let mut by_ip: HashMap<String, String> = HashMap::new();
        for n in self.env.net.neighbors() {
            if !n.dst.is_empty() && !n.lladdr.is_empty() && n.lladdr != "00:00:00:00:00:00" {
                drop(by_ip.insert(n.dst, n.lladdr.to_ascii_lowercase()));
            }
        }
        let mut out = HashMap::new();
        for m in uv::list(uv::get(&self.req, "members")) {
            if let Some(mac) = uv::get(m, "ip").as_str().and_then(|ip| by_ip.get(ip)) {
                drop(out.insert(mac.clone(), uc::template(Some(uv::get(m, "id")))));
            }
        }
        out
    }

    /// Each AP's stations: the members' own, and every station's counters
    /// summed.
    fn stations(&self) -> Value {
        let mut sta = Map::new();
        let mut ap = Map::new();
        for i in self.env.net.wifi() {
            if i.iftype != Some(milkflint_sys::nl80211::IFTYPE_AP) || i.ifname.is_empty() {
                continue;
            }
            let phy_text = self
                .root()
                .read_or_empty(format!("/sys/class/net/{}/phy80211/name", i.ifname));
            let phy = uv::trim(&phy_text);
            let mut sums = [0_i64; 5];
            let list = i
                .ifindex
                .and_then(|x| self.env.net.stations(x))
                .unwrap_or_default();
            for s in list {
                let mac = s
                    .mac
                    .map_or_else(String::new, milkflint_sys::nl80211::format_mac);
                let base = format!("{DEBUGFS}/{phy}/netdev:{}/stations/{mac}", i.ifname);
                let airtime = self.root().read_or_empty(format!("{base}/airtime"));
                let aql = self.root().read(format!("{base}/aql")).ok().flatten();
                let (air_rx, air_tx, aql) = model::station_debug(&airtime, aql.as_deref());
                let u = |v: Option<u32>| i64::from(v.unwrap_or(0));
                sums[0] = sums[0].saturating_add(1);
                sums[1] = sums[1].saturating_add(u(s.tx_packets));
                sums[2] = sums[2].saturating_add(u(s.tx_retries));
                sums[3] = sums[3].saturating_add(u(s.tx_failed));
                sums[4] = sums[4]
                    .saturating_add(air_tx.unwrap_or(0))
                    .saturating_add(air_rx.unwrap_or(0));
                let Some(id) = self.macs.get(&mac) else {
                    continue;
                };
                let mbit = |r: Option<&milkflint_sys::nl80211::RateInfo>| {
                    r.and_then(|r| r.bitrate32.or_else(|| r.bitrate.map(u32::from)))
                        .map_or(Value::Null, |b| uv::double(f64::from(b) / 10.0))
                };
                let opt = |v: Option<i64>| v.map_or(Value::Null, Value::from);
                let bytes = |b64: Option<u64>, b32: Option<u32>| {
                    b64.map_or_else(|| Value::from(b32.unwrap_or(0)), Value::from)
                };
                uv::set(
                    &mut sta,
                    id,
                    json!({
                        "dev": i.ifname, "signal": s.signal, "tx_mbit": mbit(s.tx_bitrate.as_ref()),
                        "rx_mbit": mbit(s.rx_bitrate.as_ref()),
                        "c": [u(s.tx_packets), u(s.tx_retries), u(s.tx_failed), u(s.rx_packets),
                              bytes(s.tx_bytes64, s.tx_bytes), bytes(s.rx_bytes64, s.rx_bytes),
                              opt(air_tx), opt(air_rx)],
                        "aql": opt(aql),
                    }),
                );
            }
            uv::set(&mut ap, &i.ifname, json!(sums));
        }
        json!({ "sta": sta, "ap": ap })
    }

    fn members(&self) -> Vec<(String, String)> {
        uv::list(uv::get(&self.req, "members"))
            .iter()
            .map(|m| {
                (
                    uc::template(Some(uv::get(m, "id"))),
                    uc::template(Some(uv::get(m, "ip"))),
                )
            })
            .collect()
    }

    async fn dns_metrics(&self) -> Option<Value> {
        let reply: Value = self
            .bus
            .call_with_timeout("dnsmasq", "metrics", &json!({}), BOUND)
            .await
            .ok()?;
        let o = reply.as_object()?;
        let mut out = Map::new();
        for (k, v) in o {
            if let Some(rest) = k.strip_prefix("dns_")
                && !k.starts_with("dnssec")
            {
                uv::set(&mut out, rest, v.clone());
            }
        }
        Some(Value::Object(out))
    }

    async fn sample(&mut self, t: f64, n: u64) -> Map<String, Value> {
        self.find_watched(t);
        let cur = self.reading(t);
        let tc = self.bounded(Job::Tc).await.unwrap_or_default();
        let mut line = Map::new();
        uv::set(&mut line, "t", r3v(t));
        uv::set(
            &mut line,
            "cake",
            model::cake_now(&tc, [&self.wan, &self.ifb]),
        );
        let ct_text = self
            .root()
            .read("/proc/sys/net/netfilter/nf_conntrack_count")
            .ok()
            .flatten()
            .unwrap_or_else(|| "0".to_owned());
        uv::set(
            &mut line,
            "ct",
            model::int(uv::trim(&ct_text)).map_or(Value::Null, Value::from),
        );
        if n == 0 {
            uv::set(&mut line, "wan", Value::from(self.wan.clone()));
        }
        if let Some(prev) = &self.prev
            && t > prev.t
        {
            model::deltas(&mut line, prev, &cur);
        }
        if n.is_multiple_of(2) {
            if n.is_multiple_of(10) {
                self.macs = self.member_macs();
            }
            uv::set(&mut line, "wifi", self.stations());
        }
        if t >= self.ct_next {
            let c0 = self.now();
            let mut scan = self
                .root()
                .read("/proc/net/nf_conntrack")
                .ok()
                .flatten()
                .map_or(Value::Null, |text| {
                    model::conntrack(&text, &self.members(), &self.local)
                });
            let took = self.now() - c0;
            if let Some(o) = scan.as_object_mut() {
                uv::set(o, "ms", r3v(took));
            }
            uv::set(&mut line, "ct_scan", scan);
            self.ct_next = t + uv::max(CT_EVERY_MS, took / CT_SHARE);
        }
        if n.is_multiple_of(5) {
            let eth = self.bounded(Job::Eth).await.unwrap_or_default();
            uv::set(&mut line, "eth", model::eth_counters(&eth));
            if let Some(dns) = self.dns_metrics().await {
                uv::set(&mut line, "dns", dns);
            }
        }
        uv::set(&mut line, "cost_ms", r3v(self.now() - t));
        self.prev = Some(cur);
        line
    }

    fn live(&mut self, line: &Map<String, Value>) -> Value {
        let l = model::live(line, &self.wan, &self.ifb, &self.live_cake, &self.last_off);
        self.live_cake = line.get("cake").cloned().unwrap_or(Value::Null);
        self.last_off = l.get("off").cloned().unwrap_or(Value::Null);
        Value::Object(l)
    }
}

/// The WAN port (`ports wan`), `eth1` when it names none.
async fn wan_port<R: Runner>(runner: &R) -> String {
    let out = runner
        .run(Cmd::new(PORTS).arg("wan"))
        .await
        .map_or_else(|_| String::new(), |o| o.stdout_text());
    let dev = uv::trim(&out);
    if !dev.is_empty()
        && dev
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        dev.to_owned()
    } else {
        "eth1".to_owned()
    }
}

/// The watchdog's deadline in monotonic seconds: `int(deadline / 1000) + 1`
/// of the schedule's end and its slack, or of the longest a run may take.
fn watchdog_deadline(end: i64, started: f64) -> i64 {
    let slack = end.saturating_add(SLACK_MS);
    let most = started + MAX_MS;
    let secs = if uv::f(slack) < most {
        slack / 1000
    } else {
        uv::trunc(most / 1000.0).unwrap_or(0)
    };
    secs.saturating_add(1)
}

impl<R: Runner + 'static> Recorder<'_, R> {
    /// Why the run ends now, if it does: a member stopped it (the stop
    /// file), the schedule is over, or no member has been heard from.
    fn ended(&self, t: f64, end: f64, started: f64) -> Option<String> {
        let root = self.root();
        if let Some(stop) = root.read_bytes(format!("{}/stop", self.dir)).ok().flatten() {
            let text = String::from_utf8_lossy(&stop);
            return Some(if text.is_empty() {
                "stopped".to_owned()
            } else {
                uc::substr(&text, 0, Some(80))
            });
        }
        if t >= end {
            return Some("completed".to_owned());
        }
        let heard_text = root
            .read(HEARTBEAT)
            .ok()
            .flatten()
            .unwrap_or_else(|| "0".to_owned());
        let heard = uc::to_number(&heard_text).as_f64();
        let t0 = uv::num(uv::get(&self.req, "t0"));
        (t >= t0 && t - uv::max(heard, started) > HEARD_MS)
            .then(|| "no member has been heard from for 15 s".to_owned())
    }

    /// Samples once a second until the run ends; why it ended.
    async fn record(&mut self, end: f64, started: f64) -> String {
        let mut samples: u64 = 0;
        let mut next = self.now();
        loop {
            let t = self.now();
            if let Some(why) = self.ended(t, end, started) {
                return why;
            }
            if t >= next && samples < MAX_SAMPLES {
                let sample = self.sample(t, samples).await;
                samples = samples.saturating_add(1);
                if let Some(f) = self.out.as_mut() {
                    let mut text = ucjson::to_string(&Value::Object(sample.clone()));
                    text.push('\n');
                    drop(f.write_all(text.as_bytes()));
                }
                let shown = self.live(&sample);
                os::save_json(self.root(), &format!("{}/live.json", self.dir), &shown);
                next += SAMPLE_MS;
                // fell behind (a slow tc): no catching up in a burst
                if next < self.now() {
                    next = self.now() + SAMPLE_MS;
                }
            }
            let wait = uv::min(
                TICK_MS,
                uv::max(1.0, uv::trunc(next - self.now()).map_or(1.0, uv::f)),
            );
            tokio::time::sleep(Duration::from_secs_f64(wait.max(1.0) / 1000.0)).await;
        }
    }
}

/// Records the run `request.json` names; its exit code.
pub async fn run<R: Runner + 'static>(env: &RunEnv<R>, bus: &Bus) -> u8 {
    let req = os::load_json(&env.root, REQUEST);
    if !model::valid_request(&req) {
        return 1;
    }
    let id = uv::get(&req, "id").as_str().unwrap_or_default().to_owned();
    let dir = format!("{RUNS}/{id}");
    let started = env.clock.now_ms();
    if env.pid == 0 {
        return 1;
    }
    os::write(
        &env.root,
        &format!("{dir}/runner.pid"),
        &env.pid.to_string(),
    );
    let end = uv::int_of(uv::get(&req, "end")).unwrap_or(0);
    let deadline = watchdog_deadline(end, started);
    drop(env.runner.start(Cmd::new(WATCHDOG).args([
        env.pid.to_string(),
        deadline.to_string(),
        id.clone(),
    ])));
    // in this process's group, so the watchdog's kill ends them too; a
    // rehearsal sends nothing
    if !uv::eq(
        uv::get(uv::get(&req, "schedule"), "dry"),
        &Value::Bool(true),
    ) {
        drop(env.runner.start(Cmd::new(PROBER).in_caller_group()));
        drop(env.runner.start(Cmd::new(DNS).in_caller_group()));
    }
    let wan = wan_port(env.runner.as_ref()).await;
    let ifb = format!("ifb4{wan}");
    let local: HashSet<String> = env.net.local_v4().into_iter().collect();
    let out = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(env.root.path(format!("{dir}/router.jsonl")))
        .ok();
    let mut rec = Recorder {
        env,
        bus,
        req,
        dir: dir.clone(),
        wan,
        ifb,
        local,
        watched: Vec::new(),
        watched_at: 0.0,
        job: None,
        macs: HashMap::new(),
        prev: None,
        ct_next: 0.0,
        live_cake: Value::Null,
        last_off: Value::Null,
        out,
    };
    let reason = rec.record(uv::f(end), started).await;
    drop(rec.out.take());
    let at = env.clock.now_ms();
    os::save_json(
        &env.root,
        &format!("{dir}/end.json"),
        &json!({ "reason": reason, "at": uv::double(at) }),
    );
    0
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    reason = "tests"
)]
mod tests {
    use super::*;

    #[test]
    fn the_watchdogs_deadline() {
        // the schedule's end and 20 s, in whole seconds, one more
        assert_eq!(watchdog_deadline(100_000, 50_000.0), 121);
        // never more than 660 s after the start
        assert_eq!(watchdog_deadline(2_000_000, 1_000.5), 662);
    }
}
