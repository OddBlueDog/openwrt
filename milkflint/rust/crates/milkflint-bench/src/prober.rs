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

use std::io::Write as _;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use milkflint_core::{inet, ucjson};
use milkflint_sys::sock::Stamped;
use milkflint_sys::uci::{Uci, UciValue};
use serde_json::{Map, Value, json};

use crate::model::{REQUEST, RUNS};
use crate::os;
use crate::{dnswire, uv};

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

/// `/^[0-9]{1,3}(\.[0-9]{1,3}){3}$/`.
pub fn is_ipv4(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 4
        && parts
            .iter()
            .all(|p| (1..=3).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
}

/// `/^[A-Za-z0-9.-]{1,253}$/`.
pub fn host_name(s: &str) -> bool {
    (1..=253).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

/// The ICMP checksum of `p`.
pub fn checksum(p: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    for pair in p.chunks(2) {
        let hi = u32::from(pair.first().copied().unwrap_or(0));
        let lo = u32::from(pair.get(1).copied().unwrap_or(0));
        sum = sum.wrapping_add((hi << 8) | lo);
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xffff).wrapping_add(sum >> 16);
    }
    u16::try_from(!sum & 0xffff).unwrap_or(0)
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
    sent: f64,
    wall: f64,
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
    pub fn sent(&mut self, seq: u16, key: &str, n: i64, sent: f64, wall: f64) {
        let p = Probe {
            key: key.to_owned(),
            n,
            sent,
            wall,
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

    /// The reply to `seq`, received at `at` (wall clock, ms); `false` when
    /// nothing is waiting for it.
    pub fn answered(&mut self, seq: u16, at: f64) -> bool {
        self.answered_at(seq, at, None)
    }

    /// Like [`Self::answered`], falling back to `now_mono` when an NTP step
    /// makes the wall-clock receive timestamp earlier than the send timestamp.
    pub fn answered_at(&mut self, seq: u16, at: f64, now_mono: Option<f64>) -> bool {
        let Some(i) = self.pending.iter().position(|(s, _)| *s == seq) else {
            return false;
        };
        let p = self.pending.remove(i).1;
        let diff = if at >= p.wall {
            at - p.wall
        } else {
            now_mono.map_or(0.0, |m| (m - p.sent).max(0.0))
        };
        // two roundings, as ucode's `(at - wall) * 100 + 0.5`
        let scaled = diff * 100.0;
        let shifted = scaled + 0.5;
        let rtt = uv::trunc(shifted).map_or(Value::Null, |v| uv::double(uv::f(v) / 100.0));
        self.push(&p.key, json!([p.n, int_v(p.sent), rtt]));
        true
    }

    /// The probes `LOST_MS` old at `t` without a reply: lost.
    pub fn expire(&mut self, t: f64) {
        let (lost, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|(_, p)| t - p.sent >= LOST_MS);
        self.pending = kept;
        for (_, p) in lost {
            self.push(&p.key, json!([p.n, int_v(p.sent), null]));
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

/// What the prober runs on.
pub type ProbeEnv = os::ToolEnv;

impl ProbeEnv {
    /// An IPv4 address for `host` (itself when it's one), as the prober
    /// looked it up.
    async fn resolve4(&self, host: Option<&str>) -> Option<String> {
        let host = host?;
        if is_ipv4(host) {
            return Some(host.to_owned());
        }
        if !host_name(host) {
            return None;
        }
        let servers = dnswire::nameservers(&self.root.read_or_empty("/etc/resolv.conf"));
        let id = self
            .entropy
            .bytes(2)
            .and_then(|b| <[u8; 2]>::try_from(b).ok())
            .map_or(0, u16::from_be_bytes);
        let a = dnswire::resolve(&servers, host, id).await?;
        Some(inet::ntop(&inet::Ip::V4(a.octets())))
    }

    /// Network Quality's ping target (`1.1.1.1` when none is set; a list
    /// is none).
    fn ping_target(&self) -> Option<String> {
        let pkg = Uci::new(self.root.clone()).load("milkflint").ok().flatten();
        match pkg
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

/// What to ping: the members (IPv4 only, for now), the WAN ping target and
/// the far host.
async fn targets(env: &ProbeEnv, req: &Value) -> Vec<Target> {
    let mut out: Vec<Target> = Vec::new();
    for m in uv::list(uv::get(req, "members")) {
        if let Some(ip) = uv::get(m, "ip").as_str().filter(|ip| is_ipv4(ip)) {
            let key = uv::get(m, "id").clone();
            out.push(Target {
                name: milkflint_core::uc::template(Some(&key)),
                key,
                ip: ip.to_owned(),
                n: 0,
            });
        }
    }
    if let Some(ip) = env.resolve4(env.ping_target().as_deref()).await {
        out.push(Target {
            key: json!("wan"),
            name: "wan".to_owned(),
            ip,
            n: 0,
        });
    }
    let latency = uv::get(uv::get(req, "options"), "latency").as_str();
    let far = FAR
        .iter()
        .find(|(k, _)| Some(*k) == latency)
        .map_or(FAR[0].1, |(_, h)| *h);
    if let Some(ip) = env.resolve4(Some(far)).await {
        out.push(Target {
            key: json!("far"),
            name: "far".to_owned(),
            ip,
            n: 0,
        });
    }
    out
}

/// A run's pings: the socket, the book, the files.
struct Pinger<'a> {
    env: &'a ProbeEnv,
    dir: String,
    sock: Stamped,
    id: u16,
    book: Book,
    out: Option<std::fs::File>,
    runner: Option<i64>,
    end: f64,
}

impl Pinger<'_> {
    /// The replies waiting.
    fn receive(&mut self) {
        while let Some((d, at)) = self.sock.recv(256) {
            if let Some(seq) = reply_seq(&d, self.id) {
                let at = at.unwrap_or_else(|| self.env.clock.wall_ms());
                let _ = self.book.answered_at(seq, at, Some(self.env.now()));
            }
        }
    }

    /// The second's figures, to the files.
    fn flush(&mut self, t: f64) {
        let (second, figures) = self.book.flush(t);
        if let Some(f) = self.out.as_mut() {
            let mut text = ucjson::to_string(&second);
            text.push('\n');
            drop(f.write_all(text.as_bytes()));
        }
        os::save_json(
            &self.env.root,
            &format!("{}/live-probes.json", self.dir),
            &figures,
        );
    }

    /// The run is over: it ended, was stopped, or the runner is gone.
    fn over(&self, t: f64) -> bool {
        t >= self.end
            || os::exists(&self.env.root, &format!("{}/end.json", self.dir))
            || os::exists(&self.env.root, &format!("{}/stop", self.dir))
            || !self
                .runner
                .is_some_and(|p| os::runner_alive(&self.env.root, p))
    }

    /// Pings until the run is over, then waits for the replies on their
    /// way, `LOST_MS` at most.
    async fn probe(&mut self, mut targets: Vec<Target>, t0: f64) {
        let env = self.env;
        let count = targets.len();
        let gap = if count == 0 {
            1000.0
        } else {
            1000.0 / RATE / uv::f(i64::try_from(count).unwrap_or(1))
        };
        let mut seq: u16 = 0;
        let mut next_send = uv::max(env.now(), t0);
        let mut turn: usize = 0;
        let mut next_flush = env.now() + 1000.0;
        let mut drain_until: Option<f64> = None;
        let mut next_check = 0.0;
        loop {
            let t = env.now();
            // whether the run is over: four times a second is soon enough
            if drain_until.is_none() && t >= next_check {
                next_check = t + 250.0;
                if self.over(t) {
                    drain_until = Some(t + LOST_MS);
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
                seq = seq.wrapping_add(1);
                let n = x.n;
                x.n = x.n.saturating_add(1);
                self.book
                    .sent(seq, &x.name, n, env.now(), env.clock.wall_ms());
                if let Some(to) = v4(&x.ip) {
                    let _ = self.sock.send_to(&echo(self.id, seq), to);
                }
                turn = turn.saturating_add(1).checked_rem(count).unwrap_or(0);
                next_send += gap;
                if next_send < t {
                    next_send = t + gap;
                }
            }
            let next_event = drain_until.unwrap_or(next_send);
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
pub async fn run(env: &ProbeEnv) -> u8 {
    let req = os::load_json(&env.root, REQUEST);
    let Some(id) = uv::get(&req, "id")
        .as_str()
        .filter(|s| crate::model::valid_run_id(s))
    else {
        return 1;
    };
    let dir = format!("{RUNS}/{id}");
    os::write(
        &env.root,
        &format!("{dir}/prober.pid"),
        &env.pid.to_string(),
    );
    let targets = targets(env, &req).await;
    let list: Vec<Value> = targets
        .iter()
        .map(|x| json!({ "key": x.key, "ip": x.ip }))
        .collect();
    os::save_json(
        &env.root,
        &format!("{dir}/probes-targets.json"),
        &Value::Array(list),
    );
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
        out: std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(env.root.path(format!("{dir}/probes.jsonl")))
            .ok(),
        runner: os::pid_file(&env.root, &format!("{dir}/runner.pid")),
        end: uv::num(uv::get(&req, "end")),
        dir,
    };
    p.probe(targets, uv::num(uv::get(&req, "t0"))).await;
    0
}

/// `bench-prober`.
pub fn main() -> u8 {
    os::block_on(async { run(&ProbeEnv::system()).await }).unwrap_or(1)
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
    use milkflint_sys::Root;
    use proptest::prelude::*;
    use std::sync::Arc;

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
        assert_eq!(echo_id(0x1_2345), 0x2345);
    }

    #[test]
    fn addresses_and_names() {
        assert!(is_ipv4("1.1.1.1") && is_ipv4("999.0.0.01"));
        assert!(
            !is_ipv4("1.1.1")
                && !is_ipv4("1.1.1.1.")
                && !is_ipv4("1.1.1.1234")
                && !is_ipv4("a.b.c.d")
        );
        assert!(
            host_name("lon-gb-ping.vultr.com")
                && !host_name("")
                && !host_name("a b")
                && !host_name(&"a".repeat(254))
        );
        assert!(
            v4("192.168.1.2").is_some() && v4("999.0.0.1").is_none() && v4("01.2.3.4").is_none()
        );
    }

    #[test]
    fn a_second_of_probes() {
        let mut b = Book::new(["m1", "wan", "far"]);
        b.sent(1, "m1", 0, 1000.4, 5000.0);
        b.sent(2, "wan", 0, 1040.0, 5040.0);
        b.sent(3, "far", 0, 1080.0, 5080.0);
        b.sent(4, "m1", 1, 1120.0, 5120.0);
        assert!(b.answered(2, 5052.345));
        assert!(!b.answered(2, 5052.345));
        assert!(b.answered(1, 5000.25));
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

    #[tokio::test]
    async fn no_run_no_probes() {
        let dir = tempfile::tempdir().unwrap();
        let env = ProbeEnv {
            root: Root::at(dir.path()),
            clock: Arc::new(os::SystemBenchClock),
            entropy: Arc::new(os::SystemEntropy),
            pid: 77,
        };
        assert_eq!(run(&env).await, 1);
        std::fs::create_dir_all(env.root.path("/tmp/milkflint-bench")).unwrap();
        std::fs::write(env.root.path(REQUEST), "{\"id\":\"../../etc\"}").unwrap();
        assert_eq!(run(&env).await, 1);
    }

    proptest! {
        #[test]
        fn any_packet_never_panics(d in prop::collection::vec(any::<u8>(), 0..80), id in any::<u16>()) {
            let _ = reply_seq(&d, id);
            let _ = checksum(&d);
        }
    }
}
