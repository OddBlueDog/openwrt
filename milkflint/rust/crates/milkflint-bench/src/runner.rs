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
use std::sync::Arc;
use std::time::Duration;

use milkflint_core::uc;
use milkflint_sys::nl80211::{IFTYPE_AP, IfaceInfo, format_mac};
use milkflint_sys::{Cmd, Host, Root, Runner, SystemRunner};
use milkflint_ubus::Bus;
use serde_json::{Map, Value, json};
use tokio::task::JoinHandle;

use self::model::{Reading, r3v};
use crate::links::{self, Net, SystemNet};
use crate::model::{HEARTBEAT, REQUEST, RUNS};
use crate::os::{self, Lines};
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
    pub host: Host<R>,
    pub net: Arc<dyn Net>,
    /// This process's id.
    pub pid: u32,
}

impl RunEnv<SystemRunner> {
    /// The router itself.
    pub fn system() -> Self {
        let host = Host::system();
        Self {
            net: Arc::new(SystemNet::default()),
            host,
            pid: std::process::id(),
        }
    }
}

/// `bench-runner`.
pub fn main() -> u8 {
    milkflint_sys::block_on(async {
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
    /// `router.jsonl`.
    out: Lines,
}

impl<R: Runner> Drop for Recorder<'_, R> {
    fn drop(&mut self) {
        if let Some(h) = self.job.take() {
            h.abort();
        }
    }
}

/// The outputs of a job's commands, one for each of its devices.
async fn job_output<R: Runner>(runner: Arc<R>, job: Job, wan: String, ifb: String) -> Sections {
    let devs = match job {
        Job::Tc => vec![wan, ifb],
        Job::Eth if wan == "eth0" => vec![wan],
        Job::Eth => vec![wan, "eth0".to_owned()],
    };
    let mut out = Sections::new();
    for dev in devs {
        let cmd = match job {
            Job::Tc => Cmd::new(TC).args(["-s", "-j", "qdisc", "show", "dev", &dev]),
            Job::Eth => Cmd::new(ETHTOOL).args(["-S", &dev]),
        };
        let text = runner
            .run(cmd.timeout(Duration::from_secs(600)).in_caller_group())
            .await
            .map_or_else(|_| String::new(), |o| o.stdout_text());
        out.push((dev, text));
    }
    out
}

impl<R: Runner + 'static> Recorder<'_, R> {
    fn now(&self) -> f64 {
        os::now_ms(self.env.host.clock.as_ref())
    }

    const fn root(&self) -> &Root {
        &self.env.host.root
    }

    async fn bounded(&mut self, job: Job) -> Option<Sections> {
        if let Some(h) = &self.job {
            if !h.is_finished() {
                return None;
            }
            self.job = None;
        }
        let mut handle = tokio::spawn(job_output(
            Arc::clone(&self.env.host.runner),
            job,
            self.wan.clone(),
            self.ifb.clone(),
        ));
        if let Ok(done) = tokio::time::timeout(BOUND, &mut handle).await {
            return done.ok();
        }
        self.job = Some(handle);
        None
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
        let by_ip = links::resolved(self.env.net.as_ref());
        let mut out = HashMap::new();
        for m in uv::list(uv::get(&self.req, "members")) {
            if let Some((mac, _)) = uv::get(m, "ip").as_str().and_then(|ip| by_ip.get(ip)) {
                drop(out.insert(mac.clone(), uc::template(Some(uv::get(m, "id")))));
            }
        }
        out
    }

    /// Each AP's stations, and its VLANs' (only their own devices list
    /// them): the members' own, and every station's counters summed.
    fn stations(&self) -> Value {
        let mut sta = Map::new();
        let mut ap = Map::new();
        let ifaces = self.env.net.wifi();
        for i in &ifaces {
            let Some(dev) = i.ifname.as_deref().filter(|_| i.serves_devices()) else {
                continue;
            };
            let joined = access_point(&ifaces, dev);
            let phy_text = self
                .root()
                .read_or_empty(format!("/sys/class/net/{dev}/phy80211/name"));
            let phy = uv::trim(&phy_text);
            let mut sums = [0_i64; 5];
            let list = i
                .ifindex
                .and_then(|x| self.env.net.stations(x))
                .unwrap_or_default();
            for s in list {
                let mac = s.mac.map_or_else(String::new, format_mac);
                let base = format!("{DEBUGFS}/{phy}/netdev:{joined}/stations/{mac}");
                let airtime = self.root().read_or_empty(format!("{base}/airtime"));
                let aql = self.root().read(format!("{base}/aql")).ok().flatten();
                let air = model::station_debug(&airtime, aql.as_deref());
                model::add_station(&mut sums, &s, air);
                if let Some(id) = self.macs.get(&mac) {
                    uv::set(&mut sta, id, model::station(dev, &s, air));
                }
            }
            uv::set(&mut ap, dev, json!(sums));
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
            .read_or_empty("/proc/sys/net/netfilter/nf_conntrack_count");
        uv::set(&mut line, "ct", json!(model::int(&ct_text).unwrap_or(0)));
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
            if let Some(dns) = dns_metrics(self.bus).await {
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

/// The access point that `dev` is or belongs to. A VLAN's device is named
/// after its own (`phy1-ap0-net1`), and debugfs keeps the VLAN's stations
/// with the access point they joined.
fn access_point<'a>(ifaces: &'a [IfaceInfo], dev: &'a str) -> &'a str {
    ifaces
        .iter()
        .filter(|i| i.iftype == Some(IFTYPE_AP))
        .filter_map(|i| i.ifname.as_deref())
        .filter(|ap| {
            dev.strip_prefix(ap)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
        })
        .max_by_key(|ap| ap.len())
        .unwrap_or(dev)
}

/// dnsmasq's counters of its lookups.
async fn dns_metrics(bus: &Bus) -> Option<Value> {
    let reply: Value = bus
        .call_with_timeout("dnsmasq", "metrics", &json!({}), BOUND)
        .await
        .ok()?;
    let mut out = Map::new();
    for (k, v) in reply.as_object()? {
        if let Some(rest) = k.strip_prefix("dns_") {
            uv::set(&mut out, rest, v.clone());
        }
    }
    Some(Value::Object(out))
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
    /// file), the schedule is over, no member has been heard from, or the
    /// bench has given it up and said why.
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
        // (given up: what the bench said stays, not this)
        if t >= end || root.exists(format!("{}/end.json", self.dir)) {
            return Some("completed".to_owned());
        }
        let heard = uc::to_number(&root.read_or_empty(HEARTBEAT)).as_f64();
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
                let shown = self.live(&sample);
                self.out.push(&Value::Object(sample));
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
    let Host {
        root,
        runner,
        clock,
    } = &env.host;
    let req = os::load_json(root, REQUEST);
    if !model::valid_request(&req) {
        return 1;
    }
    let id = uv::get(&req, "id").as_str().unwrap_or_default().to_owned();
    let dir = format!("{RUNS}/{id}");
    let end_file = format!("{dir}/end.json");
    // the bench waits 10 s for a recorder, and then gives the run up
    if root.exists(&end_file) {
        return 1;
    }
    let started = os::now_ms(clock.as_ref());
    os::write(root, &format!("{dir}/runner.pid"), &env.pid.to_string());
    let end = uv::int_of(uv::get(&req, "end")).unwrap_or(0);
    let deadline = watchdog_deadline(end, started);
    drop(runner.start(Cmd::new(WATCHDOG).args([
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
        drop(runner.start(Cmd::new(PROBER).in_caller_group()));
        drop(runner.start(Cmd::new(DNS).in_caller_group()));
    }
    let wan = wan_port(runner.as_ref()).await;
    let ifb = format!("ifb4{wan}");
    let local: HashSet<String> = env.net.local_v4().into_iter().collect();
    let out = Lines::open(root, &format!("{dir}/router.jsonl"));
    let mut rec = Recorder {
        env,
        bus,
        req,
        dir: dir.clone(),
        wan,
        ifb,
        local,
        watched: Vec::new(),
        watched_at: f64::NEG_INFINITY,
        job: None,
        macs: HashMap::new(),
        prev: None,
        ct_next: 0.0,
        live_cake: Value::Null,
        last_off: Value::Null,
        out,
    };
    let reason = rec.record(uv::f(end), started).await;
    if !root.exists(&end_file) {
        let at = uv::double(os::now_ms(clock.as_ref()));
        os::save_json(root, &end_file, &json!({ "reason": reason, "at": at }));
    }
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
    use crate::links::tests::{FakeNet, vm_like};
    use crate::os::tests::{Running, lines_of, router_with_run};
    use milkflint_sys::nl80211::{IFTYPE_AP_VLAN, Station};
    use milkflint_sys::{FakeRunner, Lines as ProgramLines, Output, RawLines};
    use std::io;

    const TC_JSON: &str = r#"[{"kind":"cake","handle":"8001:","root":true,"bytes":10,"packets":PKT,
        "tins":[{"sent_bytes":PKT000,"peak_delay_us":900,"avg_delay_us":100}]}]"#;
    const CONNECTION: &str = "ipv4 2 tcp 6 300 ESTABLISHED src=192.168.1.110 dst=1.2.3.4 sport=1 dport=2 [OFFLOAD] mark=0\n";

    /// A router recording a run of `ms` for the member behind `vm_like`'s
    /// station, whose last word came at `heard`.
    fn recording(ms: i64, dry: bool, heard: &str) -> (tempfile::TempDir, Root, String) {
        let (tmp, root, dir) = router_with_run(json!({
            "t0": 100_000, "end": 100_000 + ms, "schedule": { "dry": dry },
            "members": [{ "id": "m1", "ip": "192.168.1.110" }, { "id": "m2", "ip": "192.168.1.99" }],
        }));
        let sta = "/sys/kernel/debug/ieee80211/phy1/netdev:phy1-ap0/stations/02:00:00:00:02:00";
        for (path, text) in [
            (HEARTBEAT, heard),
            ("/proc/stat", "cpu0 5 0 5 50 0 0 0 0 0 0\n"),
            ("/proc/softirqs", " NET_RX: 7\n"),
            ("/proc/net/softnet_stat", "0000000a 00000000 00000001\n"),
            (
                "/proc/net/dev",
                "eth5: 100 5 0 1 0 0 0 0 200 6 0 0 0 0 0 0\n",
            ),
            ("/proc/net/nf_conntrack", CONNECTION),
            ("/proc/sys/net/netfilter/nf_conntrack_count", "12\n"),
            ("/proc/9/comm", "dnsmasq\n"),
            (
                "/proc/9/stat",
                "9 (dnsmasq) S 1 9 9 0 -1 0 0 0 0 0 3 4 0 0\n",
            ),
            ("/proc/10/comm", "sh\n"),
            ("/sys/class/net/phy1-ap0/phy80211/name", "phy1\n"),
            (&format!("{sta}/airtime"), "RX: 12 us\nTX: 5 us\n"),
            (&format!("{dir}/prober.pid"), "9\n"),
        ] {
            root.mkdir_all(std::path::Path::new(path).parent().unwrap());
            os::write(&root, path, text);
        }
        (tmp, root, dir)
    }

    /// Records the run on `runner` from 99 s of uptime, without waiting.
    async fn record<R: Runner + 'static>(root: &Root, runner: &Arc<R>) {
        let nobody = Bus::start_at(root.path("/none.sock"), Vec::new());
        assert_eq!(run_on(root, runner, nobody).await, 0);
    }

    /// [`run`]'s exit code.
    async fn run_on<R: Runner + 'static>(root: &Root, runner: &Arc<R>, bus: Bus) -> u8 {
        run_with(root, runner, bus, vm_like()).await
    }

    async fn run_with<R: Runner + 'static>(
        root: &Root,
        runner: &Arc<R>,
        bus: Bus,
        net: FakeNet,
    ) -> u8 {
        let env = RunEnv {
            host: Host {
                root: root.clone(),
                runner: Arc::clone(runner),
                clock: Arc::new(Running::from(Duration::from_secs(99))),
            },
            net: Arc::new(net),
            pid: 77,
        };
        let code = run(&env, &bus).await;
        bus.stop();
        code
    }

    /// Someone who joined with an extra password: hostapd has them on a
    /// VLAN's device beside the access point's, and only that one lists them.
    #[tokio::test(start_paused = true)]
    async fn a_member_on_an_access_points_vlan_is_recorded() {
        let (_tmp, root, dir) = recording(2000, false, "100500");
        let mut net = vm_like();
        let wifi = |name: &str, ifindex: u32, iftype: u32| IfaceInfo {
            ifname: Some(name.into()),
            ifindex: Some(ifindex),
            iftype: Some(iftype),
            ..IfaceInfo::default()
        };
        // named like a VLAN, and an access point itself
        net.wifi.push(wifi("phy1-ap0-1", 11, IFTYPE_AP));
        net.wifi.push(wifi("phy1-ap0-net1", 12, IFTYPE_AP_VLAN));
        net.wifi.push(wifi("phy1-ap0-1-net1", 13, IFTYPE_AP_VLAN));
        let phone = net.stations.get_mut(&9).unwrap().remove(0);
        drop(net.stations.insert(12, vec![phone.clone()]));
        let other = "02:00:00:00:09:0a";
        let its = Station {
            mac: Some([2, 0, 0, 0, 9, 10]),
            ..Station::default()
        };
        drop(net.stations.insert(13, vec![its]));
        for dev in ["phy1-ap0-net1", "phy1-ap0-1-net1"] {
            root.mkdir_all(format!("/sys/class/net/{dev}/phy80211"));
            os::write(
                &root,
                &format!("/sys/class/net/{dev}/phy80211/name"),
                "phy1\n",
            );
        }
        let its_dir =
            format!("/sys/kernel/debug/ieee80211/phy1/netdev:phy1-ap0-1/stations/{other}");
        root.mkdir_all(&its_dir);
        os::write(&root, &format!("{its_dir}/airtime"), "RX: 7 us\nTX: 3 us\n");
        let nobody = Bus::start_at(root.path("/none.sock"), Vec::new());
        let runner = Arc::new(FakeRunner::new());
        assert_eq!(run_with(&root, &runner, nobody, net).await, 0);
        let first = &lines_of(&root, &format!("{dir}/router.jsonl"))[0];
        assert_eq!(
            first["wifi"],
            json!({
                "sta": { "m1": { "dev": "phy1-ap0-net1", "signal": -27, "tx_mbit": 19.5, "rx_mbit": 13.0,
                    "c": [0, 0, 0, 0, 0, 0, 5, 12], "aql": null } },
                // everyone once, with the device that lists them
                "ap": {
                    "phy1-ap0": [1, 0, 0, 0, 0],
                    "phy1-ap0-1": [0, 0, 0, 0, 0],
                    "phy1-ap0-net1": [1, 0, 0, 0, 17],
                    "phy1-ap0-1-net1": [1, 0, 0, 0, 10]
                }
            })
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_run_is_recorded() {
        let (_tmp, root, dir) = recording(11_000, false, "110000");
        let tc = |packets: &str| Output::ok(TC_JSON.replace("PKT", packets));
        let runner = Arc::new(
            FakeRunner::new()
                .answer("/usr/libexec/milkflint/ports wan", Output::ok("eth5\n"))
                .answer("/sbin/tc -s -j qdisc show dev ifb4eth5", tc("100"))
                .answer("/sbin/tc -s -j qdisc show dev ifb4eth5", tc("900"))
                .answer("/usr/sbin/ethtool -S eth5", Output::ok("  rx_drop: 3\n")),
        );
        let busy = async {
            tokio::time::sleep(Duration::from_millis(4500)).await;
            let stat = "9 (dnsmasq) S 1 9 9 0 -1 0 0 0 0 0 13 4 0 0\n";
            os::write(&root, "/proc/9/stat", stat);
        };
        tokio::join!(record(&root, &runner), busy);

        let started: Vec<String> = runner.seen().iter().take(4).map(Cmd::display).collect();
        assert_eq!(
            started,
            [
                "/usr/libexec/milkflint/bench-watchdog 77 132 0a1b2c3d4e5f",
                PROBER,
                DNS,
                "/usr/libexec/milkflint/ports wan"
            ]
        );
        let lines = lines_of(&root, &format!("{dir}/router.jsonl"));
        // one a second, but for the 2 s each fifth one waits for dnsmasq's
        // counters here (there's no ubusd)
        let at: Vec<f64> = lines.iter().map(|l| uv::num(&l["t"]) / 1000.0).collect();
        assert_eq!(at, [99.0, 102.0, 103.0, 104.0, 105.0, 106.0, 109.0, 110.0]);
        let first = &lines[0];
        assert_eq!(
            (&first["wan"], &first["ct"], &first["eth"]),
            (
                &json!("eth5"),
                &json!(12),
                &json!({ "eth5": { "rx_drop": 3 } })
            )
        );
        assert_eq!(
            first["wifi"],
            json!({
                "sta": { "m1": { "dev": "phy1-ap0", "signal": -27, "tx_mbit": 19.5, "rx_mbit": 13.0,
                    "c": [0, 0, 0, 0, 0, 0, 5, 12], "aql": null } },
                "ap": { "phy1-ap0": [2, 0, 0, 0, 17] }
            })
        );
        assert_eq!(
            (&first["ct_scan"]["off"], &first["ct_scan"]["m"]["m1"]),
            (&json!(1), &json!([1, 1, 1, 0, 1]))
        );
        // the tenth of a second it was busy (it's the prober here, too)
        let busy_in = |of: &dyn Fn(&Value) -> bool| lines.iter().position(of);
        assert_eq!(busy_in(&|l| l["self"][1] == 0.1), Some(3));
        assert_eq!(busy_in(&|l| l["th"]["dnsmasq"] == 0.1), Some(3));
        // the differences from the second one on; connections every 10 s
        assert_eq!((&first["dt"], &lines[1]["dt"]), (&Value::Null, &json!(3.0)));
        assert_eq!(lines[1]["cake"]["ifb4eth5 8001:"][1], 900);
        let scans: Vec<usize> = (0..8).filter(|i| !lines[*i]["ct_scan"].is_null()).collect();
        assert_eq!(scans, [0, 6]);
        let live = os::load_json(&root, &format!("{dir}/live.json"));
        assert_eq!(
            (&live["t"], &live["off"]),
            (&json!(110_000.0), &json!([1, 1]))
        );
        assert_eq!(
            os::load_json(&root, &format!("{dir}/end.json")),
            json!({ "reason": "completed", "at": 111_000.0 })
        );
    }

    /// Programs that take so long each (the kernel's network lock is held).
    #[derive(Debug)]
    struct Stuck(FakeRunner, Duration);

    impl Runner for Stuck {
        async fn run(&self, cmd: Cmd) -> io::Result<Output> {
            drop(self.0.run(cmd).await);
            tokio::time::sleep(self.1).await;
            Ok(Output::ok("[]"))
        }
        fn lines(&self, cmd: Cmd) -> io::Result<ProgramLines> {
            self.0.lines(cmd)
        }
        fn raw_lines(&self, cmd: Cmd) -> io::Result<RawLines> {
            self.0.raw_lines(cmd)
        }
        fn start(&self, cmd: Cmd) -> io::Result<()> {
            self.0.start(cmd)
        }
    }

    #[tokio::test(start_paused = true)]
    async fn stuck_programs_hold_up_no_sample_for_long_and_silence_ends_a_run() {
        let (_tmp, root, dir) = recording(60_000, true, "0");
        root.remove("/proc/net/nf_conntrack");
        let runner = Arc::new(Stuck(FakeRunner::new(), Duration::from_secs(5)));
        record(&root, &runner).await;
        let seen: Vec<String> = runner.0.seen().iter().map(Cmd::display).collect();
        // a rehearsal sends nothing; one stuck command at a time
        assert!(!seen.contains(&PROBER.to_owned()) && !seen.contains(&DNS.to_owned()));
        assert!(seen.len() < 8, "{seen:?}");
        let lines = lines_of(&root, &format!("{dir}/router.jsonl"));
        assert_eq!(lines.len(), 6);
        assert_eq!(lines[0]["wan"], "eth1");
        assert_eq!(lines[0]["ct_scan"], Value::Null);
        assert!(lines.iter().all(|l| uv::num(&l["cost_ms"]) <= 4000.0));
        let end = os::load_json(&root, &format!("{dir}/end.json"));
        assert_eq!(end["reason"], "no member has been heard from for 15 s");
    }

    #[tokio::test(start_paused = true)]
    async fn a_program_that_was_only_slow_is_asked_again() {
        let (_tmp, root, _) = recording(10_000, true, "105000");
        let runner = Arc::new(Stuck(FakeRunner::new(), Duration::from_millis(1100)));
        record(&root, &runner).await;
        let seen: Vec<String> = runner.0.seen().iter().map(Cmd::display).collect();
        let tc = "/sbin/tc -s -j qdisc show dev eth1";
        let times = seen.iter().filter(|s| *s == tc).count();
        assert!(times > 1, "{seen:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_run_that_was_given_up_is_left_alone() {
        // the bench saw no recorder for 10 s: it said so, and another run
        // may be on by now
        let given_up = "{ \"reason\": \"the router's recorder didn't start\", \"at\": 101500.0 }";
        let (_tmp, root, dir) = recording(60_000, false, "110000");
        let end = format!("{dir}/end.json");
        let runner = Arc::new(FakeRunner::new());
        let bench = async {
            tokio::time::sleep(Duration::from_millis(2500)).await;
            os::write(&root, &end, given_up);
        };
        tokio::join!(record(&root, &runner), bench);
        assert_eq!(root.read_or_empty(&end), given_up);
        let lines = lines_of(&root, &format!("{dir}/router.jsonl")).len();
        assert!((1..=3).contains(&lines), "{lines}");

        // one that starts late does nothing at all
        let late = Arc::new(FakeRunner::new());
        let nobody = Bus::start_at(root.path("/none.sock"), Vec::new());
        assert_eq!(run_on(&root, &late, nobody).await, 1);
        assert_eq!(late.seen().len(), 0);
        assert_eq!(root.read_or_empty(&end), given_up);
    }

    #[tokio::test(start_paused = true)]
    async fn a_member_stops_a_run() {
        for (text, why) in [("stopped by Mac", "stopped by Mac"), ("", "stopped")] {
            let (_tmp, root, dir) = recording(60_000, true, "0");
            os::write(&root, &format!("{dir}/stop"), text);
            record(&root, &Arc::new(FakeRunner::new())).await;
            let end = os::load_json(&root, &format!("{dir}/end.json"));
            assert_eq!(end, json!({ "reason": why, "at": 99_000.0 }));
        }
        // and without a run there's nothing to record
        assert_eq!(std::thread::spawn(main).join().unwrap(), 1);
    }

    #[tokio::test]
    async fn a_jobs_commands() {
        for (wan, devs) in [("eth0", &["eth0"][..]), ("eth1", &["eth1", "eth0"])] {
            let runner = Arc::new(FakeRunner::new());
            let out = job_output(Arc::clone(&runner), Job::Eth, wan.into(), String::new()).await;
            let of: Vec<&str> = out.iter().map(|(dev, _)| dev.as_str()).collect();
            assert_eq!(of, devs);
            assert_eq!(runner.seen().len(), devs.len());
        }
    }

    #[tokio::test]
    async fn dnsmasqs_counters() {
        let dnsmasq = milkflint_ubus::Object::new("dnsmasq").method(
            "metrics",
            milkflint_ubus::NO_ARGS,
            |_c, _a: Value| async {
                Ok::<_, milkflint_ubus::HandlerError>(
                    json!({ "dns_cache_inserted": 5, "leases_pruned_4": 1, "dnssec_max_sig_fail": 2 }),
                )
            },
        );
        let ubusd = milkflint_ubus::testing::FakeUbusd::start().unwrap();
        let bus = Bus::start_at(ubusd.path(), vec![dnsmasq]);
        bus.connected(Duration::from_secs(5)).await.unwrap();
        let (_tmp, root, dir) = recording(0, true, "99000");
        assert_eq!(run_on(&root, &Arc::new(FakeRunner::new()), bus).await, 0);
        let lines = lines_of(&root, &format!("{dir}/router.jsonl"));
        assert_eq!(lines[0]["dns"], json!({ "cache_inserted": 5 }));
    }

    #[test]
    fn the_watchdogs_deadline() {
        // the schedule's end and 20 s, in whole seconds, one more
        assert_eq!(watchdog_deadline(100_000, 50_000.0), 121);
        // never more than 660 s after the start
        assert_eq!(watchdog_deadline(2_000_000, 1_000.5), 662);
    }
}
