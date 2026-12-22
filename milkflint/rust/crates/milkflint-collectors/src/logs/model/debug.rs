//! The debug log's counters and snapshots.
//!
//! `/proc`'s numbers read and compared between two reads, CAKE's from `tc
//! -s -j`, the services and the WAN from procd and netifd, written as the
//! ucode keeper wrote them.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use super::fmt::{
    add, bits, dbl, fixed, hex, int, int_of, kb, lines_of, ms_of_us, num, number, s_arg, trim,
};
use super::lines::{find, has};
use milkflint_core::names::speed_limit_mac;
use milkflint_core::uc::{self, truthy};
use milkflint_core::uc_sort::sort_by;

/// Bytes as text (what's read is the router's own ASCII).
fn st(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn from(s: &[u8], at: usize) -> &[u8] {
    s.get(at..).unwrap_or_default()
}

/// `split(s, / +/)`: runs of spaces.
pub fn split_spaces(s: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut start = 0_usize;
    let mut i = 0_usize;
    while let Some(&b) = s.get(i) {
        if b == b' ' {
            out.push(s.get(start..i).unwrap_or_default());
            while s.get(i) == Some(&b' ') {
                i = i.saturating_add(1);
            }
            start = i;
        } else {
            i = i.saturating_add(1);
        }
    }
    out.push(s.get(start..).unwrap_or_default());
    out
}

/// `int(x)` of a field, a missing one being `null` (0 in arithmetic).
fn field(f: &[&[u8]], i: usize) -> i64 {
    f.get(i).and_then(|x| int_of(x)).unwrap_or(0)
}

/// One CPU's jiffies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Cpu {
    all: i64,
    idle: i64,
    irq: i64,
    si: i64,
}

/// Per CPU, from `/proc/stat`: jiffies in all, idle (with iowait), irq,
/// softirq.
pub fn cpu_times(stat: &[u8]) -> Vec<(String, Cpu)> {
    let mut out = Vec::new();
    for l in lines_of(stat) {
        let Some(r) = l.strip_prefix(b"cpu") else {
            continue;
        };
        let d = r.iter().take_while(|b| b.is_ascii_digit()).count();
        let sp = from(r, d).iter().take_while(|b| **b == b' ').count();
        if d == 0 || sp == 0 {
            continue;
        }
        let f: Vec<&[u8]> = from(r, d.saturating_add(sp))
            .split(|b| *b == b' ')
            .collect();
        let all = (0..8.min(f.len())).fold(0_i64, |a, i| a.saturating_add(field(&f, i)));
        let cpu = Cpu {
            all,
            idle: field(&f, 3).saturating_add(field(&f, 4)),
            irq: field(&f, 5),
            si: field(&f, 6),
        };
        out.push((st(r.get(..d).unwrap_or_default()), cpu));
    }
    out
}

fn by_cpu_number(x: &String, y: &String) -> i32 {
    let a = int_of(x.as_bytes()).unwrap_or(0);
    let b = int_of(y.as_bytes()).unwrap_or(0);
    i32::try_from(a.saturating_sub(b).clamp(-1, 1)).unwrap_or(0)
}

/// "cpu0 12% si 5%, cpu1 30% si 21%, ...": busy (all but idle), and the
/// softirq and irq shares when there are any.
pub fn cpu_text(was: &[(String, Cpu)], is: &[(String, Cpu)]) -> String {
    let before: HashMap<&str, &Cpu> = was.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let mut keys: Vec<String> = is.iter().map(|(k, _)| k.clone()).collect();
    sort_by(&mut keys, |x, y| by_cpu_number(x, y).cmp(&0));
    let now: HashMap<&str, &Cpu> = is.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let mut parts = Vec::new();
    for cpu in &keys {
        let (Some(q), Some(p)) = (now.get(cpu.as_str()), before.get(cpu.as_str())) else {
            continue;
        };
        let all = q.all.saturating_sub(p.all);
        if all <= 0 {
            continue;
        }
        let busy = 100.0 * dbl(all.saturating_sub(q.idle.saturating_sub(p.idle))) / dbl(all);
        let mut t = format!("cpu{cpu} {}%", fixed(busy, 0));
        let si = 100.0 * dbl(q.si.saturating_sub(p.si)) / dbl(all);
        let irq = 100.0 * dbl(q.irq.saturating_sub(p.irq)) / dbl(all);
        if si >= 0.5 {
            add(&mut t, format_args!(" si {}%", fixed(si, 0)));
        }
        if irq >= 0.5 {
            add(&mut t, format_args!(" irq {}%", fixed(irq, 0)));
        }
        parts.push(t);
    }
    parts.join(", ")
}

/// A CPU's backlog counters, from `/proc/net/softnet_stat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Softnet {
    /// The CPU (the line's last column, or its place).
    pub cpu: i64,
    /// Packets processed.
    pub done: i64,
    /// Dropped (backlog full).
    pub dropped: i64,
    /// Out of budget or time.
    pub squeezed: i64,
    /// Waiting now.
    pub backlog: i64,
}

/// Per CPU: processed, dropped, squeezed and waiting now.
pub fn softnet(text_: &[u8]) -> Vec<Softnet> {
    let mut out = Vec::new();
    for l in lines_of(text_) {
        let f: Vec<&[u8]> = l.split(|b| *b == b' ').collect();
        if f.len() < 3 {
            continue;
        }
        let h = |i: usize| f.get(i).and_then(|x| hex(x)).unwrap_or(0);
        out.push(Softnet {
            cpu: if f.len() > 12 {
                h(12)
            } else {
                i64::try_from(out.len()).unwrap_or(0)
            },
            done: h(0),
            dropped: h(1),
            squeezed: h(2),
            backlog: if f.len() > 11 { h(11) } else { 0 },
        });
    }
    out
}

/// Only what went up: "cpu1 squeezed +3".
pub fn softnet_text(a: &[Softnet], b: &[Softnet]) -> String {
    let mut parts = Vec::new();
    for (i, q) in b.iter().enumerate() {
        let Some(p) = a.get(i).filter(|p| p.cpu == q.cpu) else {
            continue;
        };
        for (k, qv, pv) in [
            ("dropped", q.dropped, p.dropped),
            ("squeezed", q.squeezed, p.squeezed),
        ] {
            if qv > pv {
                parts.push(format!("cpu{} {k} +{}", q.cpu, qv.saturating_sub(pv)));
            }
        }
    }
    parts.join(", ")
}

/// The threads that move packets: ksoftirqd, the NAPI threads, mt76's
/// workers (`/^(ksoftirqd\/|napi\/|mt76-)/`).
pub fn is_net_thread(comm: &[u8]) -> bool {
    comm.starts_with(b"ksoftirqd/") || comm.starts_with(b"napi/") || comm.starts_with(b"mt76-")
}

/// A process's name and CPU time so far, in ticks, from its
/// `/proc/<pid>/stat` (`/^[0-9]+ \((.*)\) (.*)$/`: the name up to the last
/// `) `).
pub fn proc_time(stat: &[u8]) -> Option<(String, i64)> {
    let s = trim(stat);
    let d = s.iter().take_while(|b| b.is_ascii_digit()).count();
    let r = from(s, d).strip_prefix(b" (").filter(|_| d > 0)?;
    let close = memchr::memmem::rfind(r, b") ")?;
    let name = r.get(..close)?;
    let rest = from(r, close.saturating_add(2));
    let f: Vec<&[u8]> = rest.split(|b| *b == b' ').collect();
    Some((st(name), field(&f, 11).saturating_add(field(&f, 12))))
}

/// The busiest of `b`'s processes since `a`: "mt76-tx phy6 13%, napi/phy6-28
/// 9%", the `top` busiest of those at 1% or more.
pub fn busiest(
    a: &[(String, (String, i64))],
    b: &[(String, (String, i64))],
    secs: f64,
    top: usize,
) -> String {
    let before: HashMap<&str, &(String, i64)> = a.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let mut list: Vec<(&str, f64)> = Vec::new();
    for (pid, (name, t)) in b {
        let Some((pname, pt)) = before.get(pid.as_str()) else {
            continue;
        };
        if pname != name {
            continue;
        }
        // ticks are 1/100 s
        let pct = dbl(t.saturating_sub(*pt)) / secs;
        if pct >= 1.0 {
            list.push((name.as_str(), pct));
        }
    }
    sort_by(&mut list, |x, y| {
        i32::from(y.1 > x.1)
            .saturating_sub(i32::from(y.1 < x.1))
            .cmp(&0)
    });
    list.iter()
        .take(top)
        .map(|(n, p)| format!("{n} {}%", fixed(*p, 0)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// An interrupt line's name and count so far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Irq {
    name: String,
    n: i64,
}

/// The Ethernet and Wi-Fi lines of `/proc/interrupts`, by number.
pub fn irq_counts(interrupts: &[u8]) -> Vec<(String, Irq)> {
    let mut out: Vec<(String, Irq)> = Vec::new();
    let mut cpus = 0_usize;
    for l in lines_of(interrupts) {
        if cpus == 0 {
            cpus = memchr::memmem::find_iter(l, b"CPU")
                .filter(|i| l.get(i.saturating_add(3)).is_some_and(u8::is_ascii_digit))
                .count();
            continue;
        }
        if !has(l, b"ethernet") && !has(l, b"mt7915e") {
            continue;
        }
        let f = split_spaces(trim(l));
        let n = (1..=cpus)
            .take_while(|i| *i < f.len())
            .fold(0_i64, |a, i| a.saturating_add(field(&f, i)));
        let key = f.first().map_or(String::new(), |k| {
            let end = k
                .iter()
                .rposition(|b| *b != b':')
                .map_or(0, |e| e.saturating_add(1));
            st(k.get(..end).unwrap_or_default())
        });
        let last = f.last().copied().unwrap_or_default();
        let h = last
            .iter()
            .take_while(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
            .count();
        let name = if h > 0 && last.get(h) == Some(&b'.') {
            from(last, h.saturating_add(1))
        } else {
            last
        };
        let irq = Irq { name: st(name), n };
        match out.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = irq,
            None => out.push((key, irq)),
        }
    }
    out
}

/// "ethernet 93 203, mt7915e 191" per second.
pub fn irq_text(a: &[(String, Irq)], b: &[(String, Irq)], secs: f64) -> String {
    let before: HashMap<&str, &Irq> = a.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let mut keys: Vec<&(String, Irq)> = b.iter().collect();
    sort_by(&mut keys, |x, y| by_cpu_number(&x.0, &y.0).cmp(&0));
    let mut order: Vec<(&str, Vec<String>)> = Vec::new();
    for (k, q) in keys {
        let Some(p) = before.get(k.as_str()) else {
            continue;
        };
        let v = num(dbl(q.n.saturating_sub(p.n)) / secs);
        match order.iter_mut().find(|(n, _)| *n == q.name) {
            Some(slot) => slot.1.push(v),
            None => order.push((q.name.as_str(), vec![v])),
        }
    }
    order
        .iter()
        .map(|(n, v)| format!("{n} {}", v.join(" ")))
        .collect::<Vec<_>>()
        .join(", ")
}

/// An interface's packets, errors and drops so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Hop {
    rx: i64,
    rx_err: i64,
    rx_drop: i64,
    tx: i64,
    tx_err: i64,
    tx_drop: i64,
}

/// `^(WAN|IFB|br-lan|phy[0-9]+-ap[0-9]+)$`.
fn is_hop(name: &[u8], wan: &[u8], ifb: &[u8]) -> bool {
    if name == wan || name == ifb || name == b"br-lan" {
        return true;
    }
    let Some(r) = name.strip_prefix(b"phy") else {
        return false;
    };
    let d = r.iter().take_while(|b| b.is_ascii_digit()).count();
    from(r, d)
        .strip_prefix(b"-ap")
        .filter(|_| d > 0)
        .is_some_and(|n| !n.is_empty() && n.iter().all(u8::is_ascii_digit))
}

/// The hops' counters from `/proc/net/dev`.
pub fn if_counts(dev: &[u8], wan: &str, ifb: &str) -> Vec<(String, Hop)> {
    let mut out: Vec<(String, Hop)> = Vec::new();
    for l in lines_of(dev) {
        let lead = l.iter().take_while(|b| **b == b' ').count();
        let r = from(l, lead);
        let nlen = r.iter().take_while(|b| **b != b' ' && **b != b':').count();
        let Some(after) = from(r, nlen).strip_prefix(b":").filter(|_| nlen > 0) else {
            continue;
        };
        let name = r.get(..nlen).unwrap_or_default();
        if !is_hop(name, wan.as_bytes(), ifb.as_bytes()) {
            continue;
        }
        let sp = after.iter().take_while(|b| **b == b' ').count();
        let f = split_spaces(from(after, sp));
        let hop = Hop {
            rx: field(&f, 1),
            rx_err: field(&f, 2),
            rx_drop: field(&f, 3),
            tx: field(&f, 9),
            tx_err: field(&f, 10),
            tx_drop: field(&f, 11),
        };
        let key = st(name);
        match out.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = hop,
            None => out.push((key, hop)),
        }
    }
    out
}

/// "eth1 rx 1234 tx 567, ..., phy7-ap0 rx 480 tx 1150 (tx drop +3)" per
/// second, in the order a download takes them; a radio's interface only
/// when it moved.
pub fn if_text(
    a: &[(String, Hop)],
    b: &[(String, Hop)],
    secs: f64,
    wan: &str,
    ifb: &str,
) -> String {
    let rank = |n: &str| -> i32 {
        if n == wan {
            0
        } else if n == ifb {
            1
        } else if n == "br-lan" {
            2
        } else {
            3
        }
    };
    let before: HashMap<&str, &Hop> = a.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let mut order: Vec<&(String, Hop)> = b.iter().collect();
    sort_by(&mut order, |x, y| {
        let (rx, ry) = (rank(&x.0), rank(&y.0));
        if rx == ry { x.0.cmp(&y.0) } else { rx.cmp(&ry) }
    });
    let mut parts = Vec::new();
    for (name, q) in order {
        let Some(p) = before.get(name.as_str()) else {
            continue;
        };
        let rx = q.rx.saturating_sub(p.rx);
        let tx = q.tx.saturating_sub(p.tx);
        if rx == 0 && tx == 0 && rank(name) == 3 {
            continue;
        }
        let mut t = format!(
            "{name} rx {} tx {}",
            num(dbl(rx) / secs),
            num(dbl(tx) / secs)
        );
        let bad: Vec<String> = [
            ("rx err", q.rx_err, p.rx_err),
            ("rx drop", q.rx_drop, p.rx_drop),
            ("tx err", q.tx_err, p.tx_err),
            ("tx drop", q.tx_drop, p.tx_drop),
        ]
        .iter()
        .filter(|(_, qv, pv)| qv > pv)
        .map(|(k, qv, pv)| format!("{k} +{}", qv.saturating_sub(*pv)))
        .collect();
        if !bad.is_empty() {
            add(&mut t, format_args!(" ({})", bad.join(", ")));
        }
        parts.push(t);
    }
    parts.join(", ")
}

/// A transmit queue's BQL state: its name (`tx-1`), the bytes in flight
/// (`None`: unreadable, NaN to ucode), its limit's text.
pub type Bql = (String, Option<i64>, String);

/// "tx-1 1514 of 24438 B": only queues with bytes in flight.
pub fn bql_text(queues: &[Bql]) -> String {
    queues
        .iter()
        .filter_map(|(q, n, limit)| {
            n.filter(|n| *n > 0)
                .map(|n| format!("{q} {n} of {limit} B"))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// A CAKE qdisc's counters.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CakeQ {
    bytes: f64,
    pkts: f64,
    drops: f64,
    backlog: f64,
    qlen: f64,
    mem: f64,
    limit: f64,
    av: f64,
    pk: f64,
    marks: f64,
}

/// Interfaces with CAKE, plus detailed counters and root qdiscs for the
/// WAN port and its ifb.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Cake {
    interfaces: Vec<String>,
    limited_devices: usize,
    q: Vec<(String, CakeQ)>,
    root: HashMap<String, String>,
    /// When it was read (monotonic s).
    t: f64,
}

impl Cake {
    fn status(&self) -> String {
        let n = self.limited_devices;
        let limits = || format!("{n} device speed limit{}", if n == 1 { "" } else { "s" });
        match (self.interfaces.is_empty(), n) {
            (true, 0) => "inactive on all interfaces".to_owned(),
            (true, _) => format!("enabled only for {}", limits()),
            (false, 0) => format!("enabled on {}", self.interfaces.join(", ")),
            (false, _) => format!("enabled on {}; {}", self.interfaces.join(", "), limits()),
        }
    }

    /// When it was read (monotonic s).
    pub const fn t(&self) -> f64 {
        self.t
    }

    /// Says when it was read.
    pub const fn set_t(&mut self, t: f64) {
        self.t = t;
    }

    /// What `dev`'s root qdisc is (`cake 8001:`).
    pub fn root(&self, dev: &str) -> Option<&str> {
        self.root.get(dev).map(String::as_str)
    }
}

/// ucode's `max(a, b)`: `b` only when it is bigger.
fn umax(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

/// A `tc -s -j qdisc show` section's list (`json(trim(x) || '[]')`), empty
/// when it isn't JSON or isn't a list.
pub fn qdiscs(section: Option<&[u8]>) -> Vec<Value> {
    let t = trim(section.unwrap_or_default());
    let t = if t.is_empty() { &b"[]"[..] } else { t };
    match serde_json::from_slice(t) {
        Ok(Value::Array(list)) => list,
        _ => Vec::new(),
    }
}

/// Read the same router-wide queue list as Smart Queue. A failed or
/// incomplete read cannot tell us that CAKE is off.
pub fn cake_now(tc: &[u8], devs: [&str; 2]) -> Option<Cake> {
    let rows = serde_json::from_slice::<Vec<Value>>(tc).ok()?;
    let mut out = Cake::default();
    let mut limited = HashSet::new();
    for q in &rows {
        let dev = q.get("dev")?.as_str()?.trim();
        let kind = q.get("kind")?.as_str()?;
        if dev.is_empty() || kind.is_empty() {
            return None;
        }
        if matches!(kind, "cake" | "cake_mq") {
            // Both directions embed the same client's MAC. Count the device
            // once and keep that identifier out of the periodic log.
            if let Some(mac) = speed_limit_mac(dev) {
                let _ = limited.insert(mac);
                continue;
            }
            if !out.interfaces.iter().any(|d| d == dev) {
                out.interfaces.push(dev.to_owned());
            }
        }
        // Guest networks and per-device limits can add many queues.
        // Only the WAN pair needs per-queue deltas in the debug log.
        if !devs.contains(&dev) {
            continue;
        }
        if truthy(q.get("root")) {
            drop(out.root.insert(
                dev.to_owned(),
                format!(
                    "{} {}",
                    uc::template(q.get("kind")),
                    uc::template(q.get("handle"))
                ),
            ));
        }
        if kind != "cake" {
            continue;
        }
        let (mut av, mut pk, mut marks) = (0.0, 0.0, 0.0);
        if let Some(tins) = q.get("tins").and_then(Value::as_array) {
            for t in tins {
                av = umax(av, number(t.get("avg_delay_us")));
                pk = umax(pk, number(t.get("peak_delay_us")));
                marks += number(t.get("ecn_mark"));
            }
        }
        let at = if truthy(q.get("root")) {
            "handle"
        } else {
            "parent"
        };
        let key = format!("{dev} {}", uc::template(q.get(at)));
        let n = |k: &str| number(q.get(k));
        let cq = CakeQ {
            bytes: n("bytes"),
            pkts: n("packets"),
            drops: n("drops"),
            backlog: n("backlog"),
            qlen: n("qlen"),
            mem: n("memory_used"),
            limit: n("memory_limit"),
            av,
            pk,
            marks,
        };
        match out.q.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = cq,
            None => out.q.push((key, cq)),
        }
    }
    out.limited_devices = limited.len();
    Some(out)
}

/// A number as ucode's template strings write it.
pub fn num_text(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 9.0e15 {
        format!("{}", int(x))
    } else if x.is_nan() {
        "NaN".to_owned()
    } else {
        milkflint_core::ucjson::g14(x)
    }
}

/// The CAKE qdiscs that moved: rate, drops, backlog, memory and delays.
pub fn cake_text(a: Option<&Cake>, b: &Cake, secs: f64) -> String {
    let status = b.status();
    let mut keys: Vec<&(String, CakeQ)> = b.q.iter().collect();
    sort_by(&mut keys, |x, y| x.0.cmp(&y.0));
    let mut parts = Vec::new();
    for (k, q) in keys {
        let prev = a.and_then(|a| a.q.iter().find(|(pk, _)| pk == k).map(|(_, v)| v));
        // A replacement can reuse a handle, including across a failed read.
        let p = prev.filter(|p| q.bytes >= p.bytes && q.pkts >= p.pkts && q.drops >= p.drops);
        let reset = prev.is_some() && p.is_none();
        let before = p.copied().unwrap_or_default();
        #[allow(clippy::float_cmp, reason = "ucode's ==: exact, on counters")]
        let still = q.bytes == before.bytes
            && q.pkts == before.pkts
            && q.drops == before.drops
            && q.marks == before.marks
            && q.backlog == 0.0
            && q.qlen == 0.0;
        if still && !reset {
            continue;
        }
        let mut t = k.clone();
        match p {
            Some(p) => add(
                &mut t,
                format_args!(
                    " {} {} pkt/s, drops +{}",
                    bits((q.bytes - p.bytes) * 8.0 / secs),
                    num((q.pkts - p.pkts) / secs),
                    int(q.drops - p.drops)
                ),
            ),
            None if reset => t.push_str(" (counters reset)"),
            None => t.push_str(" (first sample)"),
        }
        if let Some(p) = p.filter(|p| q.marks > p.marks) {
            add(&mut t, format_args!(", marks +{}", int(q.marks - p.marks)));
        }
        add(
            &mut t,
            format_args!(
                ", backlog {} {}p, mem {} of {}, delay av {} pk {}",
                kb(q.backlog),
                num_text(q.qlen),
                kb(q.mem),
                kb(q.limit),
                ms_of_us(q.av),
                ms_of_us(q.pk)
            ),
        );
        parts.push(t);
    }
    if !parts.is_empty() {
        format!("{status}; {}", parts.join("; "))
    } else if !b.q.is_empty() {
        format!("{status}; WAN queues idle")
    } else {
        status
    }
}

/// The ceilings: conntrack and memory; `warn` near them.
pub fn resources(ct: &[u8], ct_max: &[u8], meminfo: &[u8]) -> (&'static str, String) {
    let mut parts = Vec::new();
    let mut level = "info";
    let ct = trim(ct);
    let ct_max = trim(ct_max);
    if !ct.is_empty() {
        parts.push(format!("conntrack {} of {}", st(ct), st(ct_max)));
        if let (Some(c), Some(m)) = (int_of(ct), int_of(ct_max))
            && c.saturating_mul(10) >= m.saturating_mul(9)
        {
            level = "warn";
        }
    }
    let mut mem: HashMap<&str, i64> = HashMap::new();
    for k in ["MemAvailable", "Slab", "VmallocUsed"] {
        let mut pat = k.as_bytes().to_vec();
        pat.push(b':');
        for i in memchr::memmem::find_iter(meminfo, &pat) {
            let r = from(meminfo, i.saturating_add(pat.len()));
            let sp = r.iter().take_while(|b| **b == b' ').count();
            let d = from(r, sp)
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .count();
            if sp > 0
                && d > 0
                && from(r, sp.saturating_add(d)).starts_with(b" kB")
                && let Some(v) = int_of(from(r, sp).get(..d).unwrap_or_default())
            {
                let _ = mem.insert(k, v.saturating_mul(1024));
            }
        }
    }
    for k in ["MemAvailable", "Slab", "VmallocUsed"] {
        if let Some(v) = mem.get(k) {
            parts.push(format!("{k} {}", kb(dbl(*v))));
        }
    }
    if mem.get("MemAvailable").is_some_and(|m| *m < 64 * 1_048_576) {
        level = "warn";
    }
    (level, parts.join(", "))
}

/// A WAN interface: up, and for how long.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wan {
    /// netifd says it's up.
    pub up: bool,
    /// Seconds.
    pub uptime: i64,
}

/// netifd's `status` reply as the keeper keeps it.
pub fn wan_of(status: &Value) -> Wan {
    Wan {
        up: status.get("up") == Some(&Value::Bool(true)),
        uptime: int(number(status.get("uptime"))),
    }
}

/// "wan up 1h 05m, wan6 down".
pub fn wan_text(wan: &[(&'static str, Wan)]) -> String {
    wan.iter()
        .map(|(w, s)| {
            if s.up {
                format!("{w} up {}", super::fmt::span(s.uptime))
            } else {
                format!("{w} down")
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// "netifd", "hostapd", "dnsmasq/cfg01411c".
pub fn service_label(k: &str) -> String {
    let (name, inst) = k.split_once('/').unwrap_or(("", k));
    if name == "network" {
        return "netifd".to_owned();
    }
    if name == "wpad" {
        return inst.to_owned();
    }
    if inst == "instance1" || inst == name {
        name.to_owned()
    } else {
        k.to_owned()
    }
}

/// "1000Mb/s Full" from `ethtool <WAN port>`.
pub fn link_speed(out: Option<&[u8]>) -> Option<String> {
    let t = out.unwrap_or_default();
    let line = |key: &[u8]| {
        find(t, key).map(|i| {
            let r = from(t, i.saturating_add(key.len()));
            st(
                r.get(..r.iter().position(|b| *b == b'\n').unwrap_or(r.len()))
                    .unwrap_or_default(),
            )
        })
    };
    let speed = line(b"Speed: ")?;
    Some(match line(b"Duplex: ") {
        Some(d) => format!("{speed} {d}"),
        None => speed,
    })
}

/// `/proc/softirqs`: each kind's count per CPU.
pub fn softirqs(text_: &[u8]) -> Vec<(String, Vec<i64>)> {
    let mut out: Vec<(String, Vec<i64>)> = Vec::new();
    for l in lines_of(text_) {
        let lead = l.iter().take_while(|b| **b == b' ').count();
        let r = from(l, lead);
        let n = r
            .iter()
            .take_while(|b| b.is_ascii_uppercase() || **b == b'_')
            .count();
        let Some(after) = from(r, n).strip_prefix(b":").filter(|_| n > 0) else {
            continue;
        };
        if !after.starts_with(b" ") {
            continue;
        }
        let v: Vec<i64> = split_spaces(trim(after))
            .iter()
            .map(|x| int_of(x).unwrap_or(0))
            .collect();
        let key = st(r.get(..n).unwrap_or_default());
        match out.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = v,
            None => out.push((key, v)),
        }
    }
    out
}

/// "`NET_RX` 12 340 402 300, ..." per CPU per second, the kinds that ran.
pub fn softirq_text(a: &[(String, Vec<i64>)], b: &[(String, Vec<i64>)], secs: f64) -> String {
    let before: HashMap<&str, &Vec<i64>> = a.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let mut parts = Vec::new();
    for (k, v) in b {
        let Some(p) = before.get(k.as_str()) else {
            continue;
        };
        let mut any = false;
        let d: Vec<String> = v
            .iter()
            .enumerate()
            .map(|(i, x)| {
                let was = p.get(i);
                if was != Some(x) {
                    any = true;
                }
                num(dbl(x.saturating_sub(*was.unwrap_or(x))) / secs)
            })
            .collect();
        if any {
            parts.push(format!("{k} {}", d.join(" ")));
        }
    }
    parts.join(", ")
}

/// The default route's gateway, and whether it answers ARP (flags 0x2 is a
/// complete entry).
pub fn gateway_text(route: &[u8], arp: &[u8]) -> String {
    let mut gw = None;
    for line in lines_of(route) {
        let f: Vec<&[u8]> = line.split(|b| *b == b'\t').collect();
        if f.len() > 7
            && f.get(1) == Some(&&b"00000000"[..])
            && f.get(7) == Some(&&b"00000000"[..])
            && f.get(2) != Some(&&b"00000000"[..])
        {
            let h = f.get(2).copied().unwrap_or_default();
            let o = |a: usize| {
                hex(h
                    .get(a..a.saturating_add(2).min(h.len()))
                    .unwrap_or_default())
                .unwrap_or(0)
            };
            gw = Some(format!("{}.{}.{}.{}", o(6), o(4), o(2), o(0)));
            break;
        }
    }
    let Some(gw) = gw else {
        return "no default route".to_owned();
    };
    for line in lines_of(arp) {
        let f = split_spaces(line);
        if f.first().is_some_and(|ip| *ip == gw.as_bytes()) {
            let opt = |i: usize| f.get(i).map_or_else(|| "null".to_owned(), |x| st(x));
            let flags = f.get(2).and_then(|x| hex(x)).unwrap_or(0);
            let arp_state = if flags & 2 != 0 {
                format!("complete {}", opt(3))
            } else {
                "incomplete (no answer)".to_owned()
            };
            return format!("gateway {gw} via {}, ARP {arp_state}", opt(5));
        }
    }
    format!("gateway {gw}, not in the ARP table")
}

/// The driver's queues from mt76's `xmit-queues`: "MAIN 0 (12/12)".
pub fn xmit_queues(file: &[u8]) -> String {
    let mut parts = Vec::new();
    let mut i = 0;
    while i < file.len() {
        let r = from(file, i);
        let n = r.iter().take_while(|b| b.is_ascii_uppercase()).count();
        if n == 0 {
            i = i.saturating_add(1);
            continue;
        }
        let mut at = n;
        let mut nums = Vec::new();
        let mut ok = true;
        for _ in 0..3 {
            let sp = from(r, at).iter().take_while(|b| **b == b' ').count();
            at = at.saturating_add(sp);
            if r.get(at) != Some(&b'|') {
                ok = false;
                break;
            }
            at = at.saturating_add(1);
            let sp2 = from(r, at).iter().take_while(|b| **b == b' ').count();
            at = at.saturating_add(sp2);
            let d = from(r, at)
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .count();
            if d == 0 {
                ok = false;
                break;
            }
            nums.push(st(from(r, at).get(..d).unwrap_or_default()));
            at = at.saturating_add(d);
        }
        if ok {
            if let [queued, head, tail] = nums.as_slice() {
                parts.push(format!(
                    "{} {queued} ({head}/{tail})",
                    st(r.get(..n).unwrap_or_default())
                ));
            }
            i = i.saturating_add(at);
        } else {
            // a match can't start inside this run: past all of it
            i = i.saturating_add(n);
        }
    }
    parts.join(", ")
}

/// mac80211's `aql_pending` per queue: "VO 0, VI 0, BE 1200, ...".
pub fn aql_parts(t: &[u8]) -> String {
    let mut parts = Vec::new();
    for i in memchr::memchr_iter(b'\n', t) {
        let r = from(t, i.saturating_add(1));
        let n = r
            .iter()
            .take_while(|b| b.is_ascii_uppercase() || **b == b'/')
            .count();
        let sp = from(r, n).iter().take_while(|b| **b == b' ').count();
        let d = from(r, n.saturating_add(sp))
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if n > 0
            && sp > 0
            && d > 0
            && from(r, n.saturating_add(sp).saturating_add(d)).starts_with(b" us")
        {
            parts.push(format!(
                "{} {}",
                st(r.get(..n).unwrap_or_default()),
                st(from(r, n.saturating_add(sp)).get(..d).unwrap_or_default())
            ));
        }
    }
    parts.join(", ")
}

/// `name<sep>digits` pairs, as a global `/([<class>]+)<sep>([0-9]+)/g`
/// finds them: left to right, none overlapping the one before.
pub fn pairs(t: &[u8], sep: &[u8], class: impl Fn(u8) -> bool) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut last_end = 0_usize;
    for i in memchr::memmem::find_iter(t, sep) {
        if i < last_end {
            continue;
        }
        let head = t.get(..i).unwrap_or_default();
        let run = head.iter().rev().take_while(|b| class(**b)).count();
        let name_from = i.saturating_sub(run).max(last_end);
        let r = from(t, i.saturating_add(sep.len()));
        let d = r.iter().take_while(|b| b.is_ascii_digit()).count();
        if name_from < i && d > 0 {
            out.push((
                st(t.get(name_from..i).unwrap_or_default()),
                r.get(..d).unwrap_or_default().to_vec(),
            ));
            last_end = i.saturating_add(sep.len()).saturating_add(d);
        }
    }
    out
}

/// `ethtool -S <WAN port>`'s counters that aren't 0 ("all 0" when none).
pub fn ethtool_nonzero(t: &[u8]) -> String {
    let nz: Vec<String> = pairs(t, b": ", |b| b.is_ascii_alphanumeric() || b == b'_')
        .into_iter()
        .filter(|(_, v)| v != b"0")
        .map(|(k, v)| format!("{k} {}", st(&v)))
        .collect();
    if nz.is_empty() {
        "all 0".to_owned()
    } else {
        nz.join(", ")
    }
}

/// A qdisc's line in a snapshot, or `None` for an empty CAKE queue below
/// the root (counted instead).
pub fn tc_line(dev: &str, q: &Value) -> Option<String> {
    let field_of = |k: &str| q.get(k);
    let g = field_of;
    if !truthy(g("root"))
        && g("kind").and_then(Value::as_str) == Some("cake")
        && !truthy(g("packets"))
        && !truthy(g("backlog"))
    {
        return None;
    }
    let val = |k: &str| number(g(k));
    let parent = if truthy(g("parent")) {
        format!("parent {}", uc::template(g("parent")))
    } else {
        "root".to_owned()
    };
    let mut line = format!(
        "tc {dev} {} {} {parent}, sent {} {} pkts, dropped {}, overlimits {}, requeues {}, backlog {} {}p",
        s_arg(g("kind")),
        s_arg(g("handle")),
        kb(val("bytes")),
        int(val("packets")),
        int(val("drops")),
        int(val("overlimits")),
        int(val("requeues")),
        kb(val("backlog")),
        int(val("qlen"))
    );
    if g("memory_used").is_some_and(|v| !v.is_null()) {
        add(
            &mut line,
            format_args!(
                ", memory {} of {}",
                kb(val("memory_used")),
                kb(val("memory_limit"))
            ),
        );
    }
    if truthy(g("capacity_estimate")) {
        add(
            &mut line,
            format_args!(", capacity {}", bits(val("capacity_estimate") * 8.0)),
        );
    }
    if let Some(tins) = g("tins").and_then(Value::as_array) {
        for (i, tin) in tins.iter().enumerate() {
            let tv = |k: &str| number(tin.get(k));
            add(
                &mut line,
                format_args!(
                    "; tin {i}: delay pk {} av {} sp {}, drops {}, marks {}, flows sparse {} bulk {} unresponsive {}",
                    ms_of_us(tv("peak_delay_us")),
                    ms_of_us(tv("avg_delay_us")),
                    ms_of_us(tv("base_delay_us")),
                    int(tv("drops")),
                    int(tv("ecn_mark")),
                    int(tv("sparse_flows")),
                    int(tv("bulk_flows")),
                    int(tv("unresponsive_flows"))
                ),
            );
        }
    }
    Some(line)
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
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;

    #[test]
    fn cpus_softnet_threads() {
        let a = cpu_times(b"cpu  1 2 3\ncpu0 100 0 100 700 100 0 0 0 0 0\ncpu1 100 0 100 700 100 0 0 0 0 0\nintr 5\n");
        let b =
            cpu_times(b"cpu0 150 0 150 800 100 10 20 0 0 0\ncpu1 100 0 100 700 100 0 0 0 0 0\n");
        assert_eq!(cpu_text(&a, &b), "cpu0 57% si 9% irq 4%");
        let s1 = softnet(b"00000010 00000000 00000001 0 0 0 0 0 0 0 0 00000000 00000000\n00000010 00000001 00000002 0 0 0 0 0 0 0 0 00000000 00000001\n");
        let s2 = softnet(b"00000020 00000000 00000003 0 0 0 0 0 0 0 0 00000002 00000000\n00000010 00000005 00000002 0 0 0 0 0 0 0 0 00000000 00000001\n");
        assert_eq!(softnet_text(&s1, &s2), "cpu0 squeezed +2, cpu1 dropped +4");
        assert_eq!(s2[0].backlog, 2);
        assert_eq!(
            proc_time(b"812 (mt76-tx (phy1)) S 2 0 0 0 -1 0 0 0 0 0 30 12 0 0\n"),
            Some(("mt76-tx (phy1)".to_owned(), 42))
        );
        let a = vec![
            ("1".to_owned(), ("x".to_owned(), 10)),
            ("2".to_owned(), ("y".to_owned(), 10)),
            ("3".to_owned(), ("z".to_owned(), 5)),
        ];
        let b = vec![
            ("1".to_owned(), ("x".to_owned(), 30)),
            ("2".to_owned(), ("y".to_owned(), 30)),
            ("3".to_owned(), ("w".to_owned(), 90)),
        ];
        assert_eq!(busiest(&a, &b, 10.0, 8), "x 2%, y 2%");
        assert_eq!(busiest(&a, &b, 10.0, 1).matches('%').count(), 1);
    }

    /// Lists of `[key, id]` sorted by key alone in the VM (ucode's
    /// `sort()` with the busiest-first comparator): the shared port leaves
    /// ties as ucode did.
    #[test]
    fn ties_come_out_as_ucode_sorted_them() {
        let cases: Vec<Value> = serde_json::from_str(include_str!("sort-cases.json")).unwrap();
        assert!(cases.len() >= 30);
        for c in cases {
            let pairs = |v: &Value| -> Vec<(i64, i64)> {
                v.as_array()
                    .unwrap()
                    .iter()
                    .map(|p| (p[0].as_i64().unwrap(), p[1].as_i64().unwrap()))
                    .collect()
            };
            let mut v = pairs(&c["in"]);
            sort_by(&mut v, |x, y| {
                i32::from(y.0 > x.0)
                    .saturating_sub(i32::from(y.0 < x.0))
                    .cmp(&0)
            });
            assert_eq!(v, pairs(&c["out"]), "{}", c["in"]);
        }
    }

    #[test]
    fn interrupts_and_hops() {
        let i1 = irq_counts(b"           CPU0       CPU1       CPU2       CPU3\n 11:  1  2  3  4  GICv3  30 Level  arch_timer\n120:  100  0  0  0  GICv3 229 Level  15100000.ethernet\n121:  10  0  0  0  GICv3 230 Level  15100000.ethernet\n130:  5  5  0  0  GICv3 244 Level  mt7915e\n");
        let i2 = irq_counts(b"CPU0 CPU1 CPU2 CPU3\n120:  200  0  0  0  GICv3 229 Level  15100000.ethernet\n121:  30  0  0  0  GICv3 230 Level  15100000.ethernet\n130:  25  5  0  0  GICv3 244 Level  mt7915e\n");
        assert_eq!(irq_text(&i1, &i2, 10.0), "ethernet 10 2.0, mt7915e 2.0");
        let d1 = if_counts(b"Inter-|   Receive\n face |bytes\n  eth1: 1000 10 0 0 0 0 0 0 2000 20 0 0 0 0 0 0\nbr-lan: 1 1 0 0 0 0 0 0 1 1 0 0 0 0 0 0\nphy1-ap0: 5 5 0 0 0 0 0 0 5 5 0 0 0 0 0 0\n  eth0: 1 1 0 0 0 0 0 0 1 1 0 0 0 0 0 0\n", "eth1", "ifb4eth1");
        let d2 = if_counts(b"  eth1: 2000 110 1 0 0 0 0 0 4000 220 0 3 0 0 0 0\nbr-lan: 1 1 0 0 0 0 0 0 1 1 0 0 0 0 0 0\nphy1-ap0: 5 5 0 0 0 0 0 0 5 5 0 0 0 0 0 0\n", "eth1", "ifb4eth1");
        assert_eq!(
            if_text(&d1, &d2, 10.0, "eth1", "ifb4eth1"),
            "eth1 rx 10 tx 20 (rx err +1, tx drop +3), br-lan rx 0 tx 0"
        );
    }

    #[test]
    fn device_limits_count_once_without_logging_mac_addresses() {
        let wan = ["eth1", "ifb4eth1"];
        let mut rows = vec![
            json!({"dev":"sld020000000001","kind":"cake","root":true}),
            json!({"dev":"slu020000000001","kind":"cake","root":true}),
        ];
        let line = |rows: &[Value]| {
            let c = cake_now(&serde_json::to_vec(rows).unwrap(), wan).unwrap();
            cake_text(None, &c, 10.0)
        };
        assert_eq!(line(&rows), "enabled only for 1 device speed limit");
        rows.push(json!({"dev":"sld020000000002","kind":"cake","root":true}));
        rows.push(json!({"dev":"pppoe-wan","kind":"cake","root":true}));
        assert_eq!(line(&rows), "enabled on pppoe-wan; 2 device speed limits");
    }

    #[test]
    fn new_and_reset_queues_keep_backlogs_and_never_subtract_old_counters() {
        let sample = |bytes: u64, drops: u64, backlog: u64| {
            let rows = json!([
                {"dev":"eth1","kind":"cake","root":true,"handle":"1:","bytes":0},
                {"dev":"ifb4eth1","kind":"cake_mq","root":true,"handle":"2:"},
                {"dev":"ifb4eth1","kind":"cake","parent":"2:1","handle":"0:",
                 "bytes":bytes,"drops":drops,"backlog":backlog}
            ]);
            cake_now(&serde_json::to_vec(&rows).unwrap(), ["eth1", "ifb4eth1"]).unwrap()
        };
        let queued = sample(0, 0, 512);
        assert!(
            cake_text(None, &queued, 10.0).starts_with(
                "enabled on eth1, ifb4eth1; ifb4eth1 2:1 (first sample), backlog 512 B"
            )
        );
        let busy = sample(10000, 5, 0);
        let reset = sample(0, 0, 0);
        let line = cake_text(Some(&busy), &reset, 10.0);
        assert!(line.contains("ifb4eth1 2:1 (counters reset)"), "{line}");
        assert!(
            !line.contains("pkt/s") && !line.contains("drops +"),
            "{line}"
        );
        assert!(cake_text(Some(&reset), &busy, 10.0).contains("8 kbit/s 0 pkt/s, drops +5"));
    }

    #[test]
    fn cake_lines() {
        let tc1 = json!([
            {"dev": "eth1", "kind": "cake", "handle": "8001:", "root": true, "bytes": 1000, "packets": 10, "drops": 0, "backlog": 0, "qlen": 0, "memory_used": 2048, "memory_limit": 4_194_304, "tins": [{"avg_delay_us": 100, "peak_delay_us": 900, "ecn_mark": 1}, {"avg_delay_us": 300, "peak_delay_us": 200, "ecn_mark": 2}]}
        ]);
        let a = cake_now(tc1.to_string().as_bytes(), ["eth1", "ifb4eth1"]).unwrap();
        assert_eq!(a.root("eth1"), Some("cake 8001:"));
        assert_eq!(
            cake_text(None, &a, 10.0),
            "enabled on eth1; eth1 8001: (first sample), backlog 0 B 0p, mem 2 KB of 4.0 MB, delay av 300 us pk 900 us"
        );
        let tc2 = json!([
            {"dev": "eth1", "kind": "cake", "handle": "8001:", "root": true, "bytes": 1_251_000, "packets": 1010, "drops": 3, "backlog": 1514, "qlen": 1, "memory_used": 2048, "memory_limit": 4_194_304, "tins": [{"avg_delay_us": 1500, "peak_delay_us": 900, "ecn_mark": 5}]}
        ]);
        let b = cake_now(tc2.to_string().as_bytes(), ["eth1", "ifb4eth1"]).unwrap();
        assert_eq!(
            cake_text(Some(&a), &b, 10.0),
            "enabled on eth1; eth1 8001: 1.0 Mbit/s 100 pkt/s, drops +3, marks +2, backlog 1 KB 1p, mem 2 KB of 4.0 MB, delay av 1.5 ms pk 900 us"
        );
        assert_eq!(
            cake_text(Some(&b), &b, 10.0),
            "enabled on eth1; eth1 8001: 0 kbit/s 0 pkt/s, drops +0, backlog 1 KB 1p, mem 2 KB of 4.0 MB, delay av 1.5 ms pk 900 us"
        );
        assert_eq!(
            cake_text(Some(&a), &a, 10.0),
            "enabled on eth1; WAN queues idle"
        );
        assert_eq!(
            tc_line("eth1", &json!({"kind": "cake", "handle": "8001:", "root": true, "bytes": 5, "packets": 1, "capacity_estimate": 125_000, "memory_used": 10, "tins": [{"drops": 2}]})).unwrap(),
            "tc eth1 cake 8001: root, sent 5 B 1 pkts, dropped 0, overlimits 0, requeues 0, backlog 0 B 0p, memory 10 B of 0 B, capacity 1.0 Mbit/s; tin 0: delay pk 0 us av 0 us sp 0 us, drops 2, marks 0, flows sparse 0 bulk 0 unresponsive 0"
        );
        assert_eq!(
            tc_line(
                "eth1",
                &json!({"kind": "cake", "handle": "0:", "parent": "1:1"})
            ),
            None
        );
        assert_eq!(qdiscs(Some(b"not json")), Vec::<Value>::new());
    }

    #[test]
    fn resources_services_gateway() {
        let (level, t) = resources(
            b"900\n",
            b"1000\n",
            b"MemTotal: 1 kB\nMemAvailable:   40000 kB\nSlab:  5000 kB\nVmallocUsed: 10 kB\n",
        );
        assert_eq!(level, "warn");
        assert_eq!(
            t,
            "conntrack 900 of 1000, MemAvailable 39.1 MB, Slab 4.9 MB, VmallocUsed 10 KB"
        );
        assert_eq!(resources(b"", b"", b"").1, "");
        assert_eq!(service_label("network/instance1"), "netifd");
        assert_eq!(service_label("wpad/hostapd"), "hostapd");
        assert_eq!(service_label("dnsmasq/instance1"), "dnsmasq");
        assert_eq!(service_label("dnsmasq/cfg01411c"), "dnsmasq/cfg01411c");
        assert_eq!(
            link_speed(Some(
                b"Settings for eth1:\n\tSpeed: 1000Mb/s\n\tDuplex: Full\n"
            ))
            .as_deref(),
            Some("1000Mb/s Full")
        );
        assert_eq!(link_speed(None), None);
        let route = b"Iface\tDestination\tGateway \tFlags\nbr-lan\t0001A8C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\neth1\t00000000\t0202000A\t0003\t0\t0\t0\t00000000\t0\t0\t0   \n";
        let arp = b"IP address       HW type     Flags       HW address            Mask     Device\n10.0.2.2         0x1         0x2         52:55:0a:00:02:02     *        eth1\n";
        assert_eq!(
            gateway_text(route, arp),
            "gateway 10.0.2.2 via eth1, ARP complete 52:55:0a:00:02:02"
        );
        assert_eq!(
            gateway_text(route, b""),
            "gateway 10.0.2.2, not in the ARP table"
        );
        assert_eq!(gateway_text(b"", b""), "no default route");
        assert_eq!(
            wan_text(&[
                (
                    "wan",
                    Wan {
                        up: true,
                        uptime: 3700
                    }
                ),
                (
                    "wan6",
                    Wan {
                        up: false,
                        uptime: 0
                    }
                )
            ]),
            "wan up 1h 01m, wan6 down"
        );
    }

    #[test]
    fn driver_files() {
        assert_eq!(
            xmit_queues(b"     queue | hw-queued |      head |      tail |\n      MAIN |         0 |        12 |        12 |\n       MCU |         1 |         3 |         4 |\n"),
            "MAIN 0 (12/12), MCU 1 (3/4)"
        );
        assert_eq!(
            aql_parts(b"AC     AQL pending\nVO     0 us\nVI     5 us\nBC/MC  0 us\ntotal  5 us\n"),
            "VO 0, VI 5, BC/MC 0"
        );
        assert_eq!(
            ethtool_nonzero(
                b"NIC statistics:\n     tx_packets: 12\n     rx_errors: 0\n     rx-0.bytes: 00\n"
            ),
            "tx_packets 12, bytes 00"
        );
        assert_eq!(ethtool_nonzero(b""), "all 0");
        // as the global pattern: no match overlapping the one before
        assert_eq!(
            pairs(b"a: 1: 2 b: 3", b": ", |b| b.is_ascii_alphanumeric()).len(),
            2
        );
        assert_eq!(split_spaces(b"  a b "), vec![&b""[..], b"a", b"b", b""]);
        assert_eq!(split_spaces(b""), vec![&b""[..]]);
        let s1 = softirqs(b"                    CPU0       CPU1\n          HI:          0          1\n      NET_RX:        100        200\n");
        let s2 = softirqs(b"CPU0 CPU1\n          HI:          0          1\n      NET_RX:        150        200\n");
        assert_eq!(softirq_text(&s1, &s2, 1.0), "NET_RX 50 0");
        assert_eq!(
            bql_text(&[
                ("tx-0".into(), Some(0), "0".into()),
                ("tx-1".into(), Some(1514), "24438".into()),
                ("tx-2".into(), None, "?".into())
            ]),
            "tx-1 1514 of 24438 B"
        );
    }

    proptest! {
        #[test]
        fn proc_parsers_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..400)) {
            let _ = cpu_text(&cpu_times(&bytes), &cpu_times(&bytes));
            let _ = softnet_text(&softnet(&bytes), &softnet(&bytes));
            let _ = proc_time(&bytes);
            let _ = irq_text(&irq_counts(&bytes), &irq_counts(&bytes), 1.0);
            let _ = if_text(&if_counts(&bytes, "eth1", "ifb4eth1"), &if_counts(&bytes, "eth1", "ifb4eth1"), 0.0, "eth1", "ifb4eth1");
            let _ = resources(&bytes, &bytes, &bytes);
            let _ = link_speed(Some(&bytes));
            let _ = softirq_text(&softirqs(&bytes), &softirqs(&bytes), 0.0);
            let _ = gateway_text(&bytes, &bytes);
            let _ = xmit_queues(&bytes);
            let _ = aql_parts(&bytes);
            let _ = ethtool_nonzero(&bytes);
            if let Some(cake) = cake_now(&bytes, ["eth1", "x"]) {
                let _ = cake_text(None, &cake, 0.0);
            }
        }
    }
}
