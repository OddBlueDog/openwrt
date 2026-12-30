//! `bench-dns`: the router's DNS lookups during a test bench run.
//!
//! In the run's DNS and busy-household phases: the same sites the members'
//! browsers load, looked up over UDP, one at a time, every [`ROUND_MS`]:
//! - `cold`: a made-up name under the site (`mfb-<random>.<site>`), through
//!   dnsmasq: nothing has it cached, so dnsmasq asks its upstream;
//! - `up`: another made-up name, straight to that upstream (dnsproxy for
//!   encrypted DNS, else the first server dnsmasq uses): the difference is
//!   what dnsmasq adds;
//! - `warm` and `again`: the site's own host through dnsmasq twice; the
//!   second should come from dnsmasq's cache.
//!
//! Each lookup's time runs from its send to the kernel's receive timestamp
//! (`SO_TIMESTAMP`). dnsmasq's forwarded-queries counter, read before and
//! after each lookup through dnsmasq, tells a cached answer (no change)
//! from a forwarded one. `bench-runner` starts it; it stops with the run.
//! One line per lookup in `dns.jsonl`:
//!
//! ```text
//! {"t": <router ms>, "p": <phase>, "s": "<site>", "k": "cold|up|warm|again",
//!  "ms": <ms | null>, "rc": <rcode | null>, "n": <A answers>, "ttl": <lowest TTL | null>, "fw": <forwarded | null>}
//! ```
//!
//! (`null` ms: no answer in [`TIMEOUT_MS`]), after a first line saying
//! what the upstream is and which way lookups go in: `{"upstream":
//! "dnsproxy" | "server" | null, "via": "dnsmasq" | "adguardhome" |
//! "dnsfilter"}`. No addresses. Exit 1 without a run; 0 when it has no DNS
//! phase.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use milkflint_core::inet;
use milkflint_sys::Root;
use milkflint_sys::dns_path::DnsPath;
use milkflint_sys::sock::Stamped;
use milkflint_ubus::Bus;
use serde_json::{Value, json};

use crate::model::valid_host;
use crate::os::{self, Lines, Sent, ToolEnv, ToolRun};
use crate::{dnswire, uv};

/// The sites, as the UI's list (`features/test-bench/pages.ts`): the site,
/// and the host a browser loads.
pub const SITES: [(&str, &str); 10] = [
    ("google.com", "www.google.com"),
    ("youtube.com", "www.youtube.com"),
    ("facebook.com", "www.facebook.com"),
    ("instagram.com", "www.instagram.com"),
    ("reddit.com", "www.reddit.com"),
    ("bbc.co.uk", "www.bbc.co.uk"),
    ("wikipedia.org", "www.wikipedia.org"),
    ("amazon.co.uk", "www.amazon.co.uk"),
    ("netflix.com", "www.netflix.com"),
    ("apple.com", "www.apple.com"),
];
/// A plan's own sites, at most.
pub const MAX_CUSTOM: usize = 8;
/// A round of lookups at most this often in a phase.
pub const ROUND_MS: f64 = 10000.0;
/// How long one lookup waits for its answer.
pub const TIMEOUT_MS: f64 = 3000.0;
/// AdGuard Home's monitor's state (feature "adguardhome").
const ADGUARD_STATE: &str = "/var/run/milkflint/adguardhome.json";

/// Where lookups go in, so they take the path the devices' take.
///
/// dnsmasq, or the DNS filter's front while it has the redirect, or
/// AdGuard Home in front of it while it answers the devices (its monitor
/// says `active`).
pub fn router_dns(root: &Root) -> (Server, &'static str) {
    let state = os::load_json(root, ADGUARD_STATE);
    milkflint_sys::dns_path::dnsfilter_port(root).map_or_else(
        || {
            if uv::is(uv::get(&state, "state"), "active") {
                (Server::local(3053), "adguardhome")
            } else {
                (Server::local(53), "dnsmasq")
            }
        },
        |port| (Server::local(port), "dnsfilter"),
    )
}

/// A DNS server: its address as text and its port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub address: String,
    pub port: i64,
}

impl Server {
    fn local(port: i64) -> Self {
        Self {
            address: "127.0.0.1".to_owned(),
            port,
        }
    }

    /// Whether it's asked over IPv6 (`index(address, ':') >= 0`).
    fn v6(&self) -> bool {
        self.address.contains(':')
    }

    /// Where to send to (musl's `inet_pton`), `None` when it isn't one.
    fn socket_addr(&self) -> Option<SocketAddr> {
        let port = u16::try_from(self.port).ok()?;
        let ip = match inet::pton(&self.address)? {
            inet::Ip::V4(b) => IpAddr::V4(Ipv4Addr::from(b)),
            inet::Ip::V6(b) => IpAddr::V6(Ipv6Addr::from(b)),
        };
        Some(SocketAddr::new(ip, port))
    }
}

/// The sites to look up: the fixed list, then the plan's own (eight at
/// most, host names only).
pub fn sites(req: &Value) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = SITES
        .iter()
        .map(|(s, h)| ((*s).to_owned(), (*h).to_owned()))
        .collect();
    let custom = uv::get(uv::get(req, "options"), "custom_sites");
    for (i, name) in uv::list(custom).iter().enumerate() {
        if let Some(n) = name.as_str().filter(|n| i < MAX_CUSTOM && valid_host(n)) {
            out.push((n.to_owned(), n.to_owned()));
        }
    }
    out
}

/// A phase with lookups, as a window of router time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    /// The phase's index.
    pub p: usize,
    pub from: f64,
    pub to: f64,
}

/// The run's DNS and busy-household phases.
pub fn windows(req: &Value) -> Vec<Window> {
    let t0 = uv::num(uv::get(req, "t0"));
    uv::list(uv::get(uv::get(req, "schedule"), "phases"))
        .iter()
        .enumerate()
        .filter(|(_, p)| uv::one_of(uv::get(p, "kind"), &["dns", "household"]))
        .map(|(i, p)| {
            let from = t0 + uv::num(uv::get(p, "start"));
            Window {
                p: i,
                from,
                to: from + uv::num(uv::get(p, "dur")),
            }
        })
        .collect()
}

/// When a window's rounds start: half a second into the phase,
/// [`ROUND_MS`] apart, none in its last two seconds.
pub fn round_starts(w: &Window) -> Vec<f64> {
    let mut out = Vec::new();
    let mut at = w.from + 500.0;
    while at < w.to - 2000.0 && out.len() < 10_000 {
        out.push(at);
        at += ROUND_MS;
    }
    out
}

/// What one lookup found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lookup {
    /// Its time (`None`: no answer in [`TIMEOUT_MS`]).
    pub ms: Option<f64>,
    pub rc: Option<u8>,
    pub n: i64,
    pub ttl: Option<i64>,
}

impl Lookup {
    /// No answer.
    pub const NONE: Self = Self {
        ms: None,
        rc: None,
        n: 0,
        ttl: None,
    };
}

/// A lookup's line.
pub fn record(t: f64, p: usize, site: &str, k: &str, r: &Lookup, fw: Option<i64>) -> Value {
    json!({
        "t": uv::trunc(t), "p": p, "s": site, "k": k, "ms": r.ms.map(|ms| os::rounded(ms, 1000.0)), "rc": r.rc,
        "n": r.n, "ttl": r.ttl, "fw": fw,
    })
}

/// A name under `site` that nobody has looked up, so none has it cached. A
/// name is 253 characters at most: a longer site's first labels make way.
fn unheard_of(random: &str, mut site: &str) -> String {
    loop {
        let name = format!("mfb-{random}.{site}");
        match site.split_once('.') {
            Some((_, parent)) if name.len() > 253 => site = parent,
            _ => return name,
        }
    }
}

/// The prober's state: its sockets (one a family, made when first needed)
/// and its output.
struct Prober<'a> {
    env: &'a ToolEnv,
    bus: &'a Bus,
    run: ToolRun,
    via: Server,
    up: Option<Server>,
    v4: Option<Stamped>,
    v6: Option<Stamped>,
    out: Lines,
}

impl Prober<'_> {
    fn sock(&mut self, v6: bool) -> Option<&Stamped> {
        let slot = if v6 { &mut self.v6 } else { &mut self.v4 };
        if slot.is_none() {
            *slot = Stamped::udp(v6).ok();
        }
        slot.as_ref()
    }

    /// One lookup of `name` at `server`.
    async fn lookup(&mut self, server: &Server, name: &str) -> Lookup {
        let id_hex = self.env.random_hex(2);
        let id = u16::from_str_radix(&id_hex, 16).unwrap_or(0);
        let (clock, to) = (Arc::clone(&self.env.host.clock), server.socket_addr());
        let Some(s) = self.sock(server.v6()) else {
            return Lookup::NONE;
        };
        let sent = Sent::now(clock.as_ref());
        if !to.is_some_and(|to| s.send_to(&dnswire::packet(id, name), to)) {
            return Lookup::NONE;
        }
        loop {
            let left = TIMEOUT_MS - (os::now_ms(clock.as_ref()) - sent.at);
            if left <= 0.0 {
                return Lookup::NONE;
            }
            let ms = uv::max(1.0, uv::trunc(left).map_or(1.0, uv::f));
            s.wait(Duration::from_secs_f64(ms / 1000.0)).await;
            while let Some((d, stamp)) = s.recv(1500) {
                let Some(r) = dnswire::parse(&d, id) else {
                    continue;
                };
                return Lookup {
                    ms: Some(sent.took(stamp, os::now_ms(clock.as_ref()))),
                    rc: Some(r.rc),
                    n: r.n,
                    ttl: r.ttl,
                };
            }
        }
    }

    /// dnsmasq's forwarded-queries counter.
    async fn forwarded(&self) -> Option<i64> {
        let m: Value = self
            .bus
            .call_with_timeout("dnsmasq", "metrics", &json!({}), Duration::from_secs(2))
            .await
            .ok()?;
        uv::int_of(uv::get(&m, "dns_queries_forwarded"))
    }

    /// Through dnsmasq (or AdGuard Home in front), with its forwarded
    /// counter's change.
    async fn via_dnsmasq(&mut self, t: f64, p: usize, site: &str, k: &str, name: &str) {
        let before = self.forwarded().await;
        let via = self.via.clone();
        let r = self.lookup(&via, name).await;
        let after = self.forwarded().await;
        let fw = before.zip(after).map(|(b, a)| a.wrapping_sub(b));
        self.out.push(&record(t, p, site, k, &r, fw));
    }

    async fn round(&mut self, w: &Window, sites: &[(String, String)]) {
        for (site, host) in sites {
            let t = self.env.now();
            if t >= w.to || self.env.over(&self.run, t) {
                return;
            }
            let cold = unheard_of(&self.env.random_hex(5), site);
            self.via_dnsmasq(t, w.p, site, "cold", &cold).await;
            if let Some(up) = self.up.clone() {
                let at = self.env.now();
                let name = unheard_of(&self.env.random_hex(5), site);
                let r = self.lookup(&up, &name).await;
                self.out.push(&record(at, w.p, site, "up", &r, None));
            }
            let warm = self.env.now();
            self.via_dnsmasq(warm, w.p, site, "warm", host).await;
            let again = self.env.now();
            self.via_dnsmasq(again, w.p, site, "again", host).await;
        }
    }
}

/// Looks up names for the run `request.json` names; the exit code.
pub async fn run(env: &ToolEnv, bus: &Bus) -> u8 {
    let root = &env.host.root;
    let (via, via_name) = router_dns(root);
    let Some(run) = env.run("dns") else {
        return 1;
    };
    let sites = sites(&run.req);
    let windows = windows(&run.req);
    if windows.is_empty() {
        return 0;
    }
    // dnsmasq's upstream (from its running config, with the files it
    // includes, such as ctrld's)
    let path = DnsPath::default().lookups(root);
    let up = DnsPath::upstream(&path, root);
    let mut p = Prober {
        env,
        bus,
        via,
        up: up.as_ref().map(|u| Server {
            address: u.address.clone(),
            port: u.port,
        }),
        v4: None,
        v6: None,
        out: Lines::open(root, &format!("{}/dns.jsonl", run.dir)),
        run,
    };
    p.out
        .push(&json!({ "upstream": up.as_ref().map(|u| u.kind), "via": via_name }));
    for w in &windows {
        for at in round_starts(w) {
            loop {
                let t = env.now();
                if env.over(&p.run, t) {
                    return 0;
                }
                if t >= at {
                    break;
                }
                let ms = uv::trunc(uv::min(250.0, at - t)).map_or(1.0, uv::f) + 1.0;
                tokio::time::sleep(Duration::from_secs_f64(ms.max(0.0) / 1000.0)).await;
            }
            p.round(w, &sites).await;
        }
    }
    0
}

/// `bench-dns`.
pub fn main() -> u8 {
    milkflint_sys::block_on(async {
        let bus = Bus::start(Vec::new());
        let code = run(&ToolEnv::system(), &bus).await;
        bus.stop();
        code
    })
    .unwrap_or(1)
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    clippy::float_cmp,
    reason = "tests"
)]
mod tests {
    use super::*;
    use crate::model::{REQUEST, RUNS};
    use crate::os::tests::{Jumping, lines_of, router_with_run, tool_env};
    use milkflint_core::ucjson;
    use milkflint_sys::{Host, SystemRunner};

    #[test]
    fn the_way_in() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        assert_eq!(router_dns(&root).1, "dnsmasq");
        std::fs::create_dir_all(root.path("/var/run/milkflint")).unwrap();
        std::fs::write(root.path(ADGUARD_STATE), "{\"state\":\"active\"}").unwrap();
        assert_eq!(
            router_dns(&root),
            (
                Server {
                    address: "127.0.0.1".into(),
                    port: 3053
                },
                "adguardhome"
            )
        );
        std::fs::write(root.path(ADGUARD_STATE), "{\"state\":\"stopped\"}").unwrap();
        assert_eq!(router_dns(&root).0.port, 53);
        std::fs::write(root.path(ADGUARD_STATE), "not json").unwrap();
        assert_eq!(router_dns(&root).1, "dnsmasq");
        // the DNS filter's front, while it has the redirect
        let filter = "/var/run/milkflint/dnsfilter.json";
        std::fs::write(root.path(filter), "{\"redirect\":true,\"port\":5470}").unwrap();
        assert_eq!(
            (router_dns(&root).0.port, router_dns(&root).1),
            (5470, "dnsfilter")
        );
        std::fs::write(root.path(filter), "{\"redirect\":false,\"port\":5470}").unwrap();
        assert_eq!(router_dns(&root).1, "dnsmasq");
    }

    #[test]
    fn sites_and_windows() {
        let req = json!({
            "t0": 1000, "options": { "custom_sites": ["example.org", "Bad.Host", 5, "a.b", "c.d", "e.f", "g.h", "i.j", "k.l", "m.n"] },
            "schedule": { "phases": [
                { "kind": "idle", "start": 0, "dur": 5000 },
                { "kind": "dns", "start": 5000, "dur": 25000 },
                "x",
                { "kind": "household", "start": 30000, "dur": 3000 }
            ] }
        });
        let s = sites(&req);
        assert_eq!(s.len(), 10 + 6);
        assert_eq!(s[10], ("example.org".to_owned(), "example.org".to_owned()));
        assert_eq!(s.last().unwrap().0, "i.j");
        let w = windows(&req);
        assert_eq!(
            w,
            [
                Window {
                    p: 1,
                    from: 6000.0,
                    to: 31000.0
                },
                Window {
                    p: 3,
                    from: 31000.0,
                    to: 34000.0
                }
            ]
        );
        assert_eq!(round_starts(&w[0]), [6500.0, 16500.0, 26500.0]);
        assert_eq!(round_starts(&w[1]), [31500.0]);
        assert_eq!(windows(&json!({})), Vec::new());
    }

    #[test]
    fn lines() {
        let r = Lookup {
            ms: Some(0.2504),
            rc: Some(0),
            n: 2,
            ttl: Some(60),
        };
        assert_eq!(
            ucjson::to_string(&record(12345.9, 1, "google.com", "warm", &r, Some(0))),
            "{ \"t\": 12345, \"p\": 1, \"s\": \"google.com\", \"k\": \"warm\", \"ms\": 0.25, \"rc\": 0, \"n\": 2, \"ttl\": 60, \"fw\": 0 }"
        );
        assert_eq!(
            ucjson::to_string(&record(1.0, 0, "a.b", "up", &Lookup::NONE, None)),
            "{ \"t\": 1, \"p\": 0, \"s\": \"a.b\", \"k\": \"up\", \"ms\": null, \"rc\": null, \"n\": 0, \"ttl\": null, \"fw\": null }"
        );
    }

    /// A site of `len` characters, its first label `first` long.
    fn long_site(first: usize, len: usize) -> String {
        let label = "x".repeat(49);
        let mut site = "x".repeat(first);
        while site.len() + 50 + 8 <= len {
            site = format!("{site}.{label}");
        }
        let site = format!("{site}.{}.example", "y".repeat(len - site.len() - 9));
        assert_eq!(site.len(), len);
        assert!(valid_host(&site), "{site}");
        site
    }

    #[test]
    fn a_made_up_name_is_one_that_can_be_asked_for() {
        let random = "0123456789";
        assert_eq!(unheard_of(random, "a.example"), "mfb-0123456789.a.example");
        let fits = long_site(20, 238);
        assert_eq!(unheard_of(random, &fits), format!("mfb-{random}.{fits}"));
        for (first, len, goes) in [(20, 239, 20), (63, 253, 63), (1, 253, 1 + 50)] {
            let site = long_site(first, len);
            let name = unheard_of(random, &site);
            assert!(name.len() <= 253, "{} of {len}", name.len());
            assert_eq!(name, format!("mfb-{random}{}", &site[goes..]));
        }
    }

    /// A name server on `addr` answering each question with one address
    /// (after a reply to another question, which isn't its answer). One for
    /// a name too long to be one is refused, as DNS servers do.
    fn name_server(addr: &str) -> i64 {
        let sock = std::net::UdpSocket::bind(addr).unwrap();
        let port = sock.local_addr().unwrap().port();
        drop(std::thread::spawn(move || {
            let mut q = [0_u8; 512];
            while let Ok((n, from)) = sock.recv_from(&mut q) {
                let mut a = q[..n].to_vec();
                a[2] |= 0x80;
                if n - 12 - 4 > 255 {
                    a[3] |= 1;
                    let _ = sock.send_to(&a, from);
                    continue;
                }
                a[7] = 1;
                a.extend_from_slice(b"\xc0\x0c\0\x01\0\x01\0\0\0\x3c\0\x04\x01\x02\x03\x04");
                a[0] ^= 1;
                let _ = sock.send_to(&a, from);
                a[0] ^= 1;
                let _ = sock.send_to(&a, from);
            }
        }));
        i64::from(port)
    }

    #[tokio::test]
    async fn a_phases_lookups() {
        let (front, up) = (name_server("127.0.0.1:0"), name_server("[::1]:0"));
        let now = ToolEnv::system().now();
        let long = long_site(20, 253);
        let (_tmp, root, dir) = router_with_run(json!({
            "t0": now - 450.0, "end": now + 20_000.0, "options": { "custom_sites": ["a.example", long] },
            "schedule": { "phases": [
                { "kind": "dns", "start": 0, "dur": 5000 }, { "kind": "dns", "start": 60_000, "dur": 5000 }
            ] },
        }));
        for d in ["/var/run/milkflint", "/var/etc", "/proc/9"] {
            root.mkdir_all(d);
        }
        os::write(&root, "/proc/9/comm", "dnsmasq\n");
        os::write(
            &root,
            "/proc/9/cmdline",
            "/usr/sbin/dnsmasq\0-C\0/var/etc/dnsmasq.conf.cfg01411c\0-k\0",
        );
        os::write(
            &root,
            "/var/run/milkflint/dnsfilter.json",
            &format!("{{\"redirect\":true,\"port\":{front}}}"),
        );
        os::write(
            &root,
            "/var/etc/dnsmasq.conf.cfg01411c",
            &format!("no-resolv\nserver=::1#{up}\n"),
        );
        // dnsmasq's counter goes up by one between any two looks at it
        let forwarded = std::sync::atomic::AtomicI64::new(5);
        let dnsmasq = milkflint_ubus::Object::new("dnsmasq").method(
            "metrics",
            milkflint_ubus::NO_ARGS,
            move |_c, _a: Value| {
                let n = forwarded.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async move {
                    Ok::<_, milkflint_ubus::HandlerError>(json!({ "dns_queries_forwarded": n }))
                }
            },
        );
        let ubusd = milkflint_ubus::testing::FakeUbusd::start().unwrap();
        let bus = Bus::start_at(ubusd.path(), vec![dnsmasq]);
        bus.connected(Duration::from_secs(5)).await.unwrap();
        let env = tool_env(&root);
        let ends = async {
            // stopped once the round is in, long before the next phase
            for _ in 0..500 {
                if lines_of(&root, &format!("{dir}/dns.jsonl")).len() == 49 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            os::write(&root, &format!("{dir}/stop"), "stopped");
        };
        assert_eq!(tokio::join!(run(&env, &bus), ends).0, 0);
        bus.stop();
        let lines = lines_of(&root, &format!("{dir}/dns.jsonl"));
        assert_eq!(
            lines[0],
            json!({ "upstream": "server", "via": "dnsfilter" })
        );
        // 12 sites, 4 lookups each
        assert_eq!(lines.len(), 49);
        for (i, line) in lines[1..].iter().enumerate() {
            let k = ["cold", "up", "warm", "again"][i % 4];
            let fw = if k == "up" { Value::Null } else { json!(1) };
            assert_eq!(
                (
                    &line["k"],
                    &line["rc"],
                    &line["n"],
                    &line["ttl"],
                    &line["fw"]
                ),
                (&json!(k), &json!(0), &json!(1), &json!(60), &fw),
                "{line}"
            );
            assert!(line["ms"].as_f64().is_some_and(|ms| ms < 1000.0), "{line}");
        }
        assert_eq!(lines[44]["s"], "a.example");
        assert_eq!(lines[48]["s"], long.as_str());
    }

    #[tokio::test]
    async fn a_round_ends_with_its_phase_and_the_prober_with_the_last() {
        let front = name_server("127.0.0.1:0");
        let (_tmp, root, dir) = router_with_run(json!({
            "t0": 0, "end": 60_000,
            "schedule": { "phases": [{ "kind": "dns", "start": 0, "dur": 2600 }] },
        }));
        root.mkdir_all("/var/run/milkflint");
        let state = json!({ "redirect": true, "port": front }).to_string();
        os::write(&root, "/var/run/milkflint/dnsfilter.json", &state);
        // no name server to ask beside dnsmasq, and none has its counters
        let ubusd = milkflint_ubus::testing::FakeUbusd::start().unwrap();
        let bus = Bus::start_at(ubusd.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();
        let clock = Jumping::by(Duration::from_millis(20), 0);
        let env = ToolEnv {
            host: Host::new(root.clone(), SystemRunner, clock),
            ..tool_env(&root)
        };
        assert_eq!(run(&env, &bus).await, 0);
        bus.stop();
        let lines = lines_of(&root, &format!("{dir}/dns.jsonl"));
        assert_eq!(lines[0], json!({ "upstream": null, "via": "dnsfilter" }));
        // three lookups a site, and not every site's turn came
        assert!((4..30).contains(&(lines.len() - 1)), "{}", lines.len());
        for (i, line) in lines[1..].iter().enumerate() {
            let k = ["cold", "warm", "again"][i % 3];
            assert_eq!((&line["k"], &line["fw"]), (&json!(k), &Value::Null));
        }
    }

    #[tokio::test]
    async fn lookups_without_an_answer_or_a_steady_wall_clock() {
        let (_tmp, root, _) = router_with_run(json!({}));
        let bus = Bus::start_at(root.path("/none.sock"), Vec::new());
        let look = async |step: u64, ahead: i64, server: &Server| {
            let clock = Jumping::by(Duration::from_millis(step), ahead);
            let env = ToolEnv {
                host: Host::new(root.clone(), SystemRunner, clock),
                ..ToolEnv::system()
            };
            let mut p = Prober {
                run: ToolRun {
                    req: Value::Null,
                    dir: String::new(),
                    runner: None,
                    end: 0.0,
                },
                env: &env,
                bus: &bus,
                via: Server::local(0),
                up: None,
                v4: None,
                v6: None,
                out: Lines::open(&root, "/none/dns.jsonl"),
            };
            p.lookup(server, "a.example").await
        };
        let answering = Server::local(name_server("127.0.0.1:0"));
        let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let silent = Server::local(i64::from(silent.local_addr().unwrap().port()));
        assert_eq!(look(2000, 0, &silent).await, Lookup::NONE);
        for address in ["not an address", "::zz"] {
            let nowhere = Server {
                address: address.into(),
                port: 53,
            };
            assert_eq!(look(1, 0, &nowhere).await, Lookup::NONE);
        }
        // the wall clock set back, or forward, between the question and its
        // answer: the steady clock's time (it moves 1 ms at each look here)
        for ahead in [60, -60] {
            let r = look(1, ahead, &answering).await;
            assert_eq!((r.rc, r.n), (Some(0), 1));
            assert!(r.ms.is_some_and(|ms| (1.0..20.0).contains(&ms)), "{r:?}");
        }
        bus.stop();
    }

    #[tokio::test]
    async fn no_run_no_lookups() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let env = ToolEnv {
            pid: 7,
            ..tool_env(&root)
        };
        let bus = Bus::start_at(dir.path().join("none.sock"), Vec::new());
        assert_eq!(run(&env, &bus).await, 1);
        // a run without a DNS phase: its pid, and nothing else
        std::fs::create_dir_all(root.path(format!("{RUNS}/0a1b2c3d4e5f"))).unwrap();
        std::fs::write(
            root.path(REQUEST),
            "{\"id\":\"0a1b2c3d4e5f\",\"end\":1,\"schedule\":{\"phases\":[{\"kind\":\"idle\"}]}}",
        )
        .unwrap();
        assert_eq!(run(&env, &bus).await, 0);
        assert_eq!(
            std::fs::read_to_string(root.path(format!("{RUNS}/0a1b2c3d4e5f/dns.pid"))).unwrap(),
            "7"
        );
        assert!(!root.path(format!("{RUNS}/0a1b2c3d4e5f/dns.jsonl")).exists());
        bus.stop();
        // on the router itself, without a run
        assert_eq!(std::thread::spawn(main).join().unwrap(), 1);
    }
}
