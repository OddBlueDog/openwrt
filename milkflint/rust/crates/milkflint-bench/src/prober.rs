//! `bench-prober`: the router's pings during a test bench run.
//!
//! ICMP echo, [`RATE`] a second each, to every member and to two internet
//! targets (Network Quality's ping target, and the Vultr host the run's
//! plan names), each with its own sequence numbers, so loss counts
//! exactly. A reply's time is the kernel's receive timestamp
//! (`SO_TIMESTAMP`). `bench-runner` starts it in its own process group (its
//! watchdog's kill ends it too); it stops with the run. Every second it
//! appends what it knows to `probes.jsonl`:
//!
//! ```text
//! {"t": <router ms>, "r": {"<target>": [[n, sent, rtt ms | null], ...]}}
//! ```
//!
//! (`null`: no reply within [`LOST_MS`]), and the last second's figures to
//! `live-probes.json`. Exit 1 without a run to probe or a raw socket.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use milkflint_core::inet;
use milkflint_sys::icmp::checksum;
use milkflint_sys::resolv;
use milkflint_sys::sock::Stamped;
use milkflint_sys::uci::UciValue;
use serde_json::{Map, Value, json};

use crate::model::dotted;
use crate::os::{self, Lines, Sent, ToolEnv, ToolRun};
use crate::uv;

/// Pings a second to each target.
pub const RATE: f64 = 5.0;
/// How long a reply may take.
pub const LOST_MS: f64 = 3000.0;
/// The internet targets a plan may name (as Network Quality's routes).
pub const FAR: [(&str, &str); 3] = [
    ("uk", "lon-gb-ping.vultr.com"),
    ("eu", "fra-de-ping.vultr.com"),
    ("us", "nj-us-ping.vultr.com"),
];

/// `/^[A-Za-z0-9.-]{1,253}$/`.
pub fn host_name(s: &str) -> bool {
    (1..=253).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

/// An echo request: `id`, `seq`, then `milkflnt`.
pub fn echo(id: u16, seq: u16) -> Vec<u8> {
    let mut body = Vec::with_capacity(16);
    body.extend_from_slice(&id.to_be_bytes());
    body.extend_from_slice(&seq.to_be_bytes());
    body.extend_from_slice(b"milkflnt");
    let mut head = vec![8, 0, 0, 0];
    head.extend_from_slice(&body);
    let mut p = vec![8, 0];
    p.extend_from_slice(&checksum(&head).to_be_bytes());
    p.extend_from_slice(&body);
    p
}

/// The sequence number of an echo reply to `id` (an IPv4 packet, its
/// header first), `None` for anything else.
pub fn reply_seq(d: &[u8], id: u16) -> Option<u16> {
    let ihl = usize::from(d.first().copied().unwrap_or(0) & 15).saturating_mul(4);
    let at = |i: usize| d.get(ihl.saturating_add(i)).copied();
    let whole = ihl >= 20 && ihl.saturating_add(8) <= d.len();
    if !whole || at(0) != Some(0) || at(1) != Some(0) {
        return None;
    }
    let got = u16::from_be_bytes([at(4)?, at(5)?]);
    (got == id).then_some(u16::from_be_bytes([at(6)?, at(7)?]))
}

/// A probe on its way.
#[derive(Debug, Clone)]
struct Probe {
    key: String,
    n: i64,
    sent: Sent,
}

/// `int(x)` as a value (`null` for NaN).
fn int_v(x: f64) -> Value {
    uv::trunc(x).map_or(Value::Null, Value::from)
}

/// The probes on their way and the ones done since the last flush, kept
/// in ucode's objects' order: on their way by when they were sent, done
/// by target.
#[derive(Debug, Default)]
pub struct Book {
    pending: Vec<(u16, Probe)>,
    done: Vec<(String, Vec<Value>)>,
}

impl Book {
    /// A book for these targets' keys.
    pub fn new<'a>(keys: impl IntoIterator<Item = &'a str>) -> Self {
        let mut b = Self::default();
        for k in keys {
            if !b.done.iter().any(|(d, _)| d == k) {
                b.done.push((k.to_owned(), Vec::new()));
            }
        }
        b
    }

    /// Whether none is on its way.
    pub const fn idle(&self) -> bool {
        self.pending.is_empty()
    }

    /// A probe sent as `seq`.
    pub fn sent(&mut self, seq: u16, key: &str, n: i64, sent: Sent) {
        let p = Probe {
            key: key.to_owned(),
            n,
            sent,
        };
        if let Some(slot) = self.pending.iter_mut().find(|(s, _)| *s == seq) {
            slot.1 = p;
        } else {
            self.pending.push((seq, p));
        }
    }

    fn push(&mut self, key: &str, item: Value) {
        if let Some(slot) = self.done.iter_mut().find(|(k, _)| k == key) {
            slot.1.push(item);
        } else {
            self.done.push((key.to_owned(), vec![item]));
        }
    }

    /// The reply to `seq`, stamped `stamp` (wall clock, ms) and read at `now`
    /// (steady); `false` when nothing is waiting for it.
    pub fn answered(&mut self, seq: u16, stamp: Option<f64>, now: f64) -> bool {
        let Some(i) = self.pending.iter().position(|(s, _)| *s == seq) else {
            return false;
        };
        let p = self.pending.remove(i).1;
        let rtt = os::rounded(p.sent.took(stamp, now), 100.0);
        self.push(&p.key, json!([p.n, int_v(p.sent.at), rtt]));
        true
    }

    /// The probes `LOST_MS` old at `t` without a reply: lost.
    pub fn expire(&mut self, t: f64) {
        let (lost, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|(_, p)| t - p.sent.at >= LOST_MS);
        self.pending = kept;
        for (_, p) in lost {
            self.push(&p.key, json!([p.n, int_v(p.sent.at), null]));
        }
    }

    /// The second's line for `probes.jsonl` and `live-probes.json`; the
    /// done lists start again.
    pub fn flush(&mut self, t: f64) -> (Value, Value) {
        let mut r = Map::new();
        let mut live = Map::new();
        uv::set(&mut live, "t", int_v(t));
        for (key, list) in &mut self.done {
            if list.is_empty() {
                continue;
            }
            let items = std::mem::take(list);
            let rtts: Vec<f64> = items.iter().filter_map(|x| uv::at(x, 2).as_f64()).collect();
            let total = items.len();
            let lost = total.saturating_sub(rtts.len());
            uv::set(
                &mut live,
                key,
                json!([median(rtts).map_or(Value::Null, uv::double), lost, total]),
            );
            uv::set(&mut r, key, Value::Array(items));
        }
        (json!({ "t": int_v(t), "r": r }), Value::Object(live))
    }
}

/// The upper median.
pub fn median(mut v: Vec<f64>) -> Option<f64> {
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied()
}

/// A target: its key in the files, as the request named it, and its address.
#[derive(Debug, Clone)]
struct Target {
    key: Value,
    name: String,
    ip: String,
    n: i64,
}

impl ToolEnv {
    /// An IPv4 address for `host` (itself when it's one), looked up in 2 s
    /// at most; none when a filter gave its own
    /// ([`resolv::is_another_host`]).
    async fn resolve4(&self, host: &str) -> Option<String> {
        if dotted(host) {
            return Some(host.to_owned());
        }
        if !host_name(host) {
            return None;
        }
        let servers = resolv::nameservers(&self.host.root.read_or_empty("/etc/resolv.conf"));
        let answers = resolv::query(&servers, &[host.to_owned()], Duration::from_secs(2)).await;
        answers
            .into_iter()
            .flat_map(|(_, record)| record.a)
            .find(|a| a.parse().is_ok_and(resolv::is_another_host))
    }

    /// Network Quality's ping target (`1.1.1.1` when none is set; a list
    /// is none).
    fn ping_target(&self) -> Option<String> {
        let settings = self.host.uci("milkflint");
        match settings
            .as_ref()
            .and_then(|p| p.get("netquality", "ping_target"))
        {
            None => Some("1.1.1.1".to_owned()),
            Some(UciValue::Single(s)) => Some(s.clone()),
            Some(UciValue::List(_)) => None,
        }
    }
}

/// The echo requests' id: `pid & 0xffff`.
fn echo_id(pid: u32) -> u16 {
    u16::try_from(pid & 0xffff).unwrap_or(0)
}

/// The address to send to (musl's `inet_pton`: no leading zeros).
fn v4(ip: &str) -> Option<SocketAddr> {
    match inet::pton(ip)? {
        inet::Ip::V4(b) => Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::from(b)), 0)),
        inet::Ip::V6(_) => None,
    }
}

/// The far host for the region the run asks for (the first when it asks for
/// none of them).
fn far_host(req: &Value) -> &'static str {
    let region = uv::get(uv::get(req, "options"), "latency").as_str();
    let far = FAR.iter().find(|(k, _)| Some(*k) == region);
    far.map_or(FAR[0].1, |(_, host)| *host)
}

/// What to ping: the members (IPv4 only, for now), the WAN ping target and
/// the far host.
async fn targets(env: &ToolEnv, req: &Value) -> Vec<Target> {
    let mut out: Vec<Target> = Vec::new();
    for m in uv::list(uv::get(req, "members")) {
        if let Some(ip) = uv::get(m, "ip").as_str().filter(|ip| dotted(ip)) {
            let key = uv::get(m, "id").clone();
            out.push(Target {
                name: milkflint_core::uc::template(Some(&key)),
                key,
                ip: ip.to_owned(),
                n: 0,
            });
        }
    }
    let far = far_host(req).to_owned();
    for (name, host) in [("wan", env.ping_target()), ("far", Some(far))] {
        let Some(host) = host else { continue };
        if let Some(ip) = env.resolve4(&host).await {
            out.push(Target {
                key: json!(name),
                name: name.to_owned(),
                ip,
                n: 0,
            });
        }
    }
    out
}

/// A run's pings: the socket, the book, the files.
struct Pinger<'a> {
    env: &'a ToolEnv,
    run: ToolRun,
    sock: Stamped,
    id: u16,
    book: Book,
    out: Lines,
}

impl Pinger<'_> {
    /// The replies waiting.
    fn receive(&mut self) {
        while let Some((d, stamp)) = self.sock.recv(256) {
            if let Some(seq) = reply_seq(&d, self.id) {
                let _ = self.book.answered(seq, stamp, self.env.now());
            }
        }
    }

    /// The second's figures, to the files.
    fn flush(&mut self, t: f64) {
        let (second, figures) = self.book.flush(t);
        self.out.push(&second);
        os::save_json(
            &self.env.host.root,
            &format!("{}/live-probes.json", self.run.dir),
            &figures,
        );
    }

    /// Pings until the run is over, then waits for the replies on their
    /// way, `LOST_MS` at most.
    async fn probe(&mut self, mut targets: Vec<Target>) {
        let env = self.env;
        let t0 = uv::num(uv::get(&self.run.req, "t0"));
        let count = targets.len();
        let gap = 1000.0 / RATE / uv::f(i64::try_from(count).unwrap_or(1));
        let mut seq: u16 = 0;
        let mut next_send = uv::max(env.now(), t0);
        let mut turn: usize = 0;
        let mut next_flush = env.now() + 1000.0;
        let mut drain_until: Option<f64> = None;
        let mut next_check = 0.0;
        loop {
            let t = env.now();
            // Poll the stop file and runner four times a second. The
            // scheduled end can be sooner than the next poll.
            if drain_until.is_none() && t >= next_check {
                next_check = uv::min(t + 250.0, self.run.end);
                if env.over(&self.run, t) {
                    drain_until = Some(uv::min(t, self.run.end) + LOST_MS);
                }
            }
            if let Some(d) = drain_until
                && (t >= d || self.book.idle())
            {
                break;
            }
            if drain_until.is_none()
                && t >= next_send
                && let Some(x) = targets.get_mut(turn)
            {
                let sent = Sent::now(env.host.clock.as_ref());
                // A stop-file check or a deschedule can itself take us
                // past the end. Don't count an extra ping as loss.
                if sent.at >= self.run.end {
                    continue;
                }
                seq = seq.wrapping_add(1);
                let n = x.n;
                x.n = x.n.saturating_add(1);
                self.book.sent(seq, &x.name, n, sent);
                let _sent = v4(&x.ip).is_some_and(|to| self.sock.send_to(&echo(self.id, seq), to));
                turn = turn.saturating_add(1).checked_rem(count).unwrap_or(0);
                next_send += gap;
                if next_send < sent.at {
                    next_send = sent.at + gap;
                }
            }
            let next_event = drain_until.unwrap_or_else(|| uv::min(next_send, next_check));
            let wait = uv::max(
                1.0,
                uv::trunc(uv::min(next_event, next_flush) - env.now()).map_or(1.0, uv::f),
            );
            self.sock.wait(Duration::from_secs_f64(wait / 1000.0)).await;
            self.receive();
            let now = env.now();
            if now >= next_flush {
                self.book.expire(now);
                self.flush(now);
                next_flush += 1000.0;
                if next_flush < now {
                    next_flush = now + 1000.0;
                }
            }
        }
        self.receive();
        self.book.expire(env.now() + LOST_MS);
        self.flush(env.now());
    }
}

/// Probes the run `request.json` names; the exit code.
pub async fn run(env: &ToolEnv) -> u8 {
    let Some(run) = env.run("prober") else {
        return 1;
    };
    let targets = targets(env, &run.req).await;
    let list: Vec<Value> = targets
        .iter()
        .map(|x| json!({ "key": x.key, "ip": x.ip }))
        .collect();
    os::save_json(
        &env.host.root,
        &format!("{}/probes-targets.json", run.dir),
        &Value::Array(list),
    );
    if targets.is_empty() {
        return 0;
    }
    let Ok(sock) = Stamped::icmp() else {
        return 1;
    };
    // pings start with the run and stop with it (it ends, is stopped, or the
    // runner is gone)
    let mut p = Pinger {
        env,
        sock,
        id: echo_id(env.pid),
        book: Book::new(targets.iter().map(|x| x.name.as_str())),
        out: Lines::open(&env.host.root, &format!("{}/probes.jsonl", run.dir)),
        run,
    };
    p.probe(targets).await;
    0
}

/// `bench-prober`.
pub fn main() -> u8 {
    milkflint_sys::block_on(async { run(&ToolEnv::system()).await }).unwrap_or(1)
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "tests"
)]
mod tests {
    use super::*;
    use crate::os::tests::{Jumping, Running, lines_of, router_with_run, tool_env};
    use milkflint_core::ucjson;
    use milkflint_sys::{Clock, Host, SystemClock, SystemRunner};
    use proptest::prelude::*;

    #[test]
    fn echo_requests_and_replies() {
        let p = echo(0x1234, 7);
        assert_eq!(p.len(), 16);
        assert_eq!(&p[..2], &[8, 0]);
        // the checksum over the whole packet folds to 0
        assert_eq!(checksum(&p), 0);
        assert_eq!(&p[4..], b"\x12\x34\x00\x07milkflnt");
        let mut reply = vec![
            0x45, 0, 0, 36, 0, 0, 0, 0, 64, 1, 0, 0, 1, 1, 1, 1, 192, 168, 1, 1,
        ];
        reply.extend_from_slice(&p);
        reply[20] = 0;
        assert_eq!(reply_seq(&reply, 0x1234), Some(7));
        assert_eq!(reply_seq(&reply, 0x1235), None);
        reply[20] = 8;
        assert_eq!(reply_seq(&reply, 0x1234), None);
        assert_eq!(reply_seq(&reply[..27], 0x1234), None);
        assert_eq!(reply_seq(&[], 0), None);
        // a header shorter than there is
        reply[20] = 0;
        let short = [&[0x44; 16], &reply[20..]].concat();
        assert_eq!(reply_seq(&short, 0x1234), None);
        assert_eq!(echo_id(0x1_2345), 0x2345);
    }

    #[test]
    fn addresses_and_names() {
        assert!(dotted("1.1.1.1") && dotted("999.0.0.01"));
        assert!(
            !dotted("1.1.1") && !dotted("1.1.1.1.") && !dotted("1.1.1.1234") && !dotted("a.b.c.d")
        );
        assert!(
            host_name("lon-gb-ping.vultr.com")
                && !host_name("")
                && !host_name("a b")
                && !host_name(&"a".repeat(254))
        );
        assert!(
            v4("192.168.1.2").is_some()
                && v4("999.0.0.1").is_none()
                && v4("01.2.3.4").is_none()
                && v4("::1").is_none()
        );
    }

    #[test]
    fn the_far_host_is_the_regions() {
        for (region, host) in FAR {
            assert_eq!(far_host(&json!({ "options": { "latency": region } })), host);
        }
        assert_eq!(far_host(&json!({})), FAR[0].1);
    }

    fn sent(at: f64, wall: f64) -> Sent {
        Sent { at, wall }
    }

    #[test]
    fn a_second_of_probes() {
        let mut b = Book::new(["m1", "wan", "far"]);
        b.sent(1, "m1", 0, sent(1000.4, 5000.0));
        b.sent(2, "wan", 0, sent(1040.0, 5040.0));
        b.sent(3, "far", 0, sent(1080.0, 5080.0));
        b.sent(4, "m1", 1, sent(1120.0, 5120.0));
        assert!(b.answered(2, Some(5052.345), 1060.0));
        assert!(!b.answered(2, Some(5052.345), 1060.0));
        assert!(b.answered(1, Some(5000.25), 1060.0));
        // three seconds for a reply: the last one's aren't over
        b.expire(4080.0);
        assert!(!b.idle());
        b.expire(4130.0);
        let (second, figures) = b.flush(4100.9);
        assert_eq!(
            ucjson::to_string(&second),
            "{ \"t\": 4100, \"r\": { \"m1\": [ [ 0, 1000, 0.25 ], [ 1, 1120, null ] ], \"wan\": [ [ 0, 1040, 12.35 ] ], \"far\": [ [ 0, 1080, null ] ] } }"
        );
        assert_eq!(
            ucjson::to_string(&figures),
            "{ \"t\": 4100, \"m1\": [ 0.25, 1, 2 ], \"wan\": [ 12.35, 0, 1 ], \"far\": [ null, 1, 1 ] }"
        );
        assert!(b.idle());
        let (second, figures) = b.flush(5100.0);
        assert_eq!(ucjson::to_string(&second), "{ \"t\": 5100, \"r\": { } }");
        assert_eq!(ucjson::to_string(&figures), "{ \"t\": 5100 }");
    }

    #[test]
    fn medians() {
        assert_eq!(median(vec![]), None);
        assert_eq!(median(vec![3.0, 1.0]), Some(3.0));
        assert_eq!(median(vec![3.0, 1.0, 2.0]), Some(2.0));
    }

    #[test]
    fn the_wall_clock_set_before_a_reply() {
        let mut b = Book::new(["wan", "wan"]);
        b.sent(1, "wan", 0, sent(1000.0, 5000.0));
        b.sent(1, "wan", 1, sent(1200.0, 5200.0));
        b.sent(2, "new", 0, sent(1300.0, 5300.0));
        // NTP set the clock back meanwhile: the steady one's time then
        assert!(b.answered(1, Some(90.0), 1212.5));
        // or an hour forward
        assert!(b.answered(2, Some(3_605_300.0), 1307.0));
        let (second, _) = b.flush(2000.0);
        assert_eq!(
            second["r"],
            json!({ "wan": [[1, 1200, 12.5]], "new": [[0, 1300, 7.0]] })
        );
    }

    #[test]
    fn nothing_to_probe() {
        // on the router itself, without a run
        assert_eq!(main(), 1);
    }

    /// A name server at `addr` answering every question with `address`,
    /// through an alias.
    fn name_server(addr: &str, address: [u8; 4]) {
        let sock = std::net::UdpSocket::bind(addr).unwrap();
        drop(std::thread::spawn(move || {
            let mut q = [0_u8; 512];
            while let Ok((n, from)) = sock.recv_from(&mut q) {
                let mut a = q[..n].to_vec();
                a[2] |= 0x80;
                if q[n - 3] == 1 {
                    a[7] = 2;
                    a.extend_from_slice(b"\xc0\x0c\0\x05\0\x01\0\0\0\x3c\0\x04\x01a\x01b\0");
                    a[n + 11] = 5;
                    a.extend_from_slice(b"\x01a\x01b\0\0\x01\0\x01\0\0\0\x3c\0\x04");
                    a.extend_from_slice(&address);
                }
                let _ = sock.send_to(&a, from);
            }
        }));
    }

    #[tokio::test]
    async fn a_run_is_probed() {
        if std::env::var_os("MILKFLINT_LINUX").is_none() {
            return;
        }
        name_server("127.0.0.31:53", [127, 0, 0, 1]);
        let now = ToolEnv::system().now();
        let (_tmp, root, dir) = router_with_run(json!({
            "t0": now, "end": now + 1500.0, "options": { "latency": "eu" },
            "members": [{ "id": "m1", "ip": "127.0.0.2" }, { "id": "m2", "ip": "fe80::1" }],
        }));
        root.mkdir_all("/etc/config");
        os::write(&root, "/etc/resolv.conf", "nameserver 127.0.0.31\n");
        os::write(
            &root,
            "/etc/config/milkflint",
            "config netquality 'netquality'\n\toption ping_target '127.0.0.3'\n",
        );
        let env = tool_env(&root);
        assert_eq!(run(&env).await, 0);
        // a filter's answer for the far host is no target
        assert_eq!(
            os::load_json(&root, &format!("{dir}/probes-targets.json")),
            json!([{ "key": "m1", "ip": "127.0.0.2" }, { "key": "wan", "ip": "127.0.0.3" }])
        );
        let mut answered = [0, 0];
        let seconds = lines_of(&root, &format!("{dir}/probes.jsonl"));
        assert_eq!(seconds.len(), 2, "a line a second");
        for second in seconds {
            for (key, count) in ["m1", "wan"].iter().zip(&mut answered) {
                for probe in uv::list(&second["r"][key]) {
                    assert_eq!(probe[0], json!(*count), "{second}");
                    assert!(probe[2].as_f64().is_some_and(|ms| ms < 1000.0), "{second}");
                    *count += 1;
                }
            }
        }
        assert!((6..=8).contains(&answered[0]) && (6..=8).contains(&answered[1]));
        let live = os::load_json(&root, &format!("{dir}/live-probes.json"));
        assert_eq!(live["m1"][1], 0);
    }

    /// The router's clock, five seconds on from the twentieth look: the
    /// prober was held up that long.
    #[derive(Debug, Default)]
    struct HeldUp(std::sync::atomic::AtomicU32);

    impl Clock for HeldUp {
        fn monotonic(&self) -> Duration {
            let looks = self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            SystemClock.monotonic() + Duration::from_secs(if looks < 20 { 0 } else { 5 })
        }
        fn unix_micros(&self) -> u64 {
            SystemClock.unix_micros()
        }
    }

    #[tokio::test]
    async fn a_prober_held_up_doesnt_send_what_it_missed() {
        if std::env::var_os("MILKFLINT_LINUX").is_none() {
            return;
        }
        let now = ToolEnv::system().now();
        let (_tmp, root, dir) = router_with_run(json!({
            "t0": now, "end": now + 7000.0, "members": [{ "id": "m1", "ip": "127.0.0.2" }],
        }));
        root.mkdir_all("/etc/config");
        let settings = "config netquality 'netquality'\n\tlist ping_target '127.0.0.3'\n";
        os::write(&root, "/etc/config/milkflint", settings);
        os::write(&root, "/etc/resolv.conf", "");
        let env = ToolEnv {
            host: Host::new(root.clone(), SystemRunner, HeldUp::default()),
            ..tool_env(&root)
        };
        assert_eq!(run(&env).await, 0);
        let sent: usize = lines_of(&root, &format!("{dir}/probes.jsonl"))
            .iter()
            .map(|second| uv::list(&second["r"]["m1"]).len())
            .sum();
        // five a second, for the two it ran: not the 25 of the others too
        assert!((6..=14).contains(&sent), "{sent}");
    }

    async fn unanswered(clock: impl Clock + 'static, end: u32) -> Vec<Value> {
        let (_tmp, root, dir) = router_with_run(json!({ "t0": 0, "end": end }));
        let env = ToolEnv {
            host: Host::new(root.clone(), SystemRunner, clock),
            ..tool_env(&root)
        };
        // The socket is only a timer. An empty IP records an unanswered
        // probe without sending any packet.
        let mut pinger = Pinger {
            env: &env,
            run: env.run("prober").unwrap(),
            sock: Stamped::udp(false).unwrap(),
            id: 1,
            book: Book::new(["m1"]),
            out: Lines::open(&root, &format!("{dir}/probes.jsonl")),
        };
        pinger
            .probe(vec![Target {
                name: "m1".to_owned(),
                key: json!("m1"),
                ip: String::new(),
                n: 0,
            }])
            .await;
        lines_of(&root, &format!("{dir}/probes.jsonl"))
            .iter()
            .flat_map(|s| uv::list(&s["r"]["m1"]))
            .cloned()
            .collect()
    }

    #[tokio::test(start_paused = true)]
    async fn the_run_ends_between_two_checks_for_a_stop_file() {
        // Only the first ping falls in the run. A second would be due
        // at 1200, before the next check for a stop file at 1250.
        let clock = Running::from(Duration::from_secs(1));
        assert_eq!(unanswered(clock, 1150).await, [json!([0, 1000, null])]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_ping_ready_in_time_but_stamped_at_the_end_is_not_sent() {
        // The run is still live on the check at 120 ms, but the clock
        // reaches its end by the time the ping would actually go out.
        let clock = Jumping::by(Duration::from_millis(40), 0);
        assert_eq!(unanswered(clock, 160).await, Vec::<Value>::new());
    }

    #[tokio::test(start_paused = true)]
    async fn a_reply_still_out_at_the_runs_end_is_waited_for() {
        if std::env::var_os("MILKFLINT_LINUX").is_none() {
            return;
        }
        // nobody has this address on the devices' link
        let (_tmp, root, dir) = router_with_run(json!({
            "t0": 1000, "end": 1300, "members": [{ "id": "m1", "ip": "192.0.2.9" }],
        }));
        root.mkdir_all("/etc/config");
        let settings = "config netquality 'netquality'\n\tlist ping_target '127.0.0.3'\n";
        os::write(&root, "/etc/config/milkflint", settings);
        os::write(&root, "/etc/resolv.conf", "");
        // a clock that moves only while everything waits: the time it takes
        // to get ready isn't the run's
        let clock = Running::from(Duration::from_secs(1));
        let env = ToolEnv {
            host: Host::new(root.clone(), SystemRunner, clock),
            ..tool_env(&root)
        };
        let run = tokio::time::timeout(Duration::from_secs(20), run(&env)).await;
        assert_eq!(run, Ok(0));
        // three seconds from the end
        let ended = env.now();
        assert!((4300.0..4310.0).contains(&ended), "{ended}");
        // a line each second and one at the end, both pings in them
        let seconds = lines_of(&root, &format!("{dir}/probes.jsonl"));
        assert_eq!(seconds.len(), 4);
        let pings = seconds.iter().flat_map(|s| uv::list(&s["r"]["m1"]));
        let replies: Vec<&Value> = pings.map(|ping| &ping[2]).collect();
        assert_eq!(replies, [&Value::Null; 2]);
    }

    #[tokio::test]
    async fn a_run_with_nothing_to_ping_is_left_at_once() {
        // a member that joined over IPv6, and a ping target nobody knows
        let (_tmp, root, dir) = router_with_run(json!({
            "end": ToolEnv::system().now() + 60_000.0,
            "members": [{ "id": "m1", "ip": "fe80::1" }],
        }));
        root.mkdir_all("/etc/config");
        let settings = "config netquality 'netquality'\n\toption ping_target 'no host'\n";
        os::write(&root, "/etc/config/milkflint", settings);
        os::write(&root, "/etc/resolv.conf", "");
        let env = tool_env(&root);
        let left = tokio::time::timeout(Duration::from_secs(10), run(&env)).await;
        assert_eq!(left, Ok(0));
        let targets = os::load_json(&root, &format!("{dir}/probes-targets.json"));
        assert_eq!(targets, json!([]));
    }

    #[tokio::test]
    async fn addresses_looked_up() {
        let (_tmp, root, _) = router_with_run(json!({}));
        root.mkdir_all("/etc/config");
        let env = tool_env(&root);
        assert_eq!(
            env.resolve4("192.0.2.1").await.as_deref(),
            Some("192.0.2.1")
        );
        assert_eq!(env.resolve4("no name").await, None);
        assert_eq!(env.resolve4("a.example").await, None);
        assert_eq!(env.ping_target().as_deref(), Some("1.1.1.1"));
        os::write(
            &root,
            "/etc/config/milkflint",
            "config netquality 'netquality'\n\tlist ping_target '127.0.0.3'\n",
        );
        assert_eq!(env.ping_target(), None);
        assert!(targets(&env, &json!({})).await.is_empty());
        if std::env::var_os("MILKFLINT_LINUX").is_some() {
            name_server("127.0.0.32:53", [192, 0, 2, 7]);
            os::write(&root, "/etc/resolv.conf", "nameserver 127.0.0.32\n");
            assert_eq!(targets(&env, &json!({})).await[0].ip, "192.0.2.7");
        }
    }

    proptest! {
        #[test]
        fn any_packet_never_panics(d in prop::collection::vec(any::<u8>(), 0..80), id in any::<u16>()) {
            let _ = reply_seq(&d, id);
            let _ = checksum(&d);
        }
    }
}
