//! The recorder's arithmetic, without I/O.
//!
//! The kernel's tables read as the ucode runner read them, and each
//! sample's line worked out from the one before. Numbers are kept as ucode
//! had them: counters as integers (`None` where ucode's `int()` gave NaN),
//! shares as doubles cut to a thousandth ([`r3`]).

use std::collections::{BTreeMap, HashSet};

use milkflint_core::uc;
use milkflint_sys::nl80211::Station;
use serde_json::{Map, Value, json};

use crate::links::mbit;
use crate::uv;

/// A run's request (`request.json`) as the runner takes it.
pub fn valid_request(req: &Value) -> bool {
    req.is_object()
        && uv::get(req, "id")
            .as_str()
            .is_some_and(crate::model::valid_run_id)
        && uv::is_int(uv::get(req, "end"))
}

/// `int(x * 1000 + 0.5) / 1000.0`: a third of the size, all the report
/// needs.
pub fn r3(x: f64) -> f64 {
    // two roundings, as ucode's `x * 1000 + 0.5` (not a fused one)
    let scaled = x * 1000.0;
    let shifted = scaled + 0.5;
    uv::trunc(shifted).map_or(f64::NAN, |i| uv::f(i) / 1000.0)
}

/// [`r3`] as a value.
pub fn r3v(x: f64) -> Value {
    uv::double(r3(x))
}

/// `split(trim(text), '\n')`.
pub fn lines(text: &str) -> Vec<&str> {
    uv::trim(text).split('\n').collect()
}

/// `int(x)` of a field (`None`: NaN).
pub fn int(x: &str) -> Option<i64> {
    uc::int_text(x)
}

/// `(a != null && b != null && b >= a) ? b - a : null`.
pub fn delta(a: Option<i64>, b: Option<i64>) -> Value {
    match (a, b) {
        (Some(a), Some(b)) if b >= a => Value::from(b.wrapping_sub(a)),
        _ => Value::Null,
    }
}

/// [`delta`] as a number.
pub fn delta_n(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    delta(a, b).as_i64()
}

/// One CPU's jiffies so far: in all (the first eight fields), idle (with
/// iowait), irq and softirq.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cpu {
    pub all: Option<i64>,
    pub idle: Option<i64>,
    pub irq: Option<i64>,
    pub si: Option<i64>,
}

fn add(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    a?.checked_add(b?)
}

fn sub(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    a?.checked_sub(b?)
}

/// `/proc/stat`'s CPUs, by number (a CPU missing in between is `None`).
pub fn cpu_times(stat: &str) -> Vec<Option<Cpu>> {
    let mut cpus: BTreeMap<usize, Cpu> = BTreeMap::new();
    for l in lines(stat) {
        let Some(rest) = l.strip_prefix("cpu") else {
            continue;
        };
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let (num, tail) = rest.split_at(digits);
        let fields = tail.trim_start_matches(' ');
        if digits == 0 || fields.len() == tail.len() {
            continue;
        }
        let number = int(num).and_then(|i| usize::try_from(i).ok());
        let Some(i) = number.filter(|i| *i < 4096) else {
            continue;
        };
        let f: Vec<Option<i64>> = fields.split(' ').map(int).collect();
        // a field past the end is null, which adds as 0
        let at = |k: usize| f.get(k).copied().unwrap_or(Some(0));
        let mut all = Some(0_i64);
        for k in 0..f.len().min(8) {
            all = add(all, at(k));
        }
        let cpu = Cpu {
            all,
            idle: add(at(3), at(4)),
            irq: at(5),
            si: at(6),
        };
        let _ = cpus.insert(i, cpu);
    }
    let count = cpus
        .last_key_value()
        .map_or(0, |(i, _)| i.saturating_add(1));
    (0..count).map(|i| cpus.remove(&i)).collect()
}

/// `/proc/softirqs`' `NET_RX` and `NET_TX` so far, per CPU.
pub fn net_softirqs(text: &str) -> (Vec<Option<i64>>, Vec<Option<i64>>) {
    let (mut rx, mut tx) = (Vec::new(), Vec::new());
    for l in lines(text) {
        let t = l.trim_start_matches(' ');
        let (list, rest) = if let Some(r) = t.strip_prefix("NET_RX:") {
            (&mut rx, r)
        } else if let Some(r) = t.strip_prefix("NET_TX:") {
            (&mut tx, r)
        } else {
            continue;
        };
        if !rest.starts_with(' ') {
            continue;
        }
        *list = uv::trim(rest)
            .split(' ')
            .filter(|x| !x.is_empty())
            .map(int)
            .collect();
        // `split(trim(x), / +/)` of nothing is one empty field
        if list.is_empty() {
            list.push(None);
        }
    }
    (rx, tx)
}

/// `/proc/net/softnet_stat` per CPU: processed, dropped, squeezed.
pub fn softnet(text: &str) -> Vec<[Option<i64>; 3]> {
    lines(text)
        .into_iter()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(' ').collect();
            (f.len() >= 3).then(|| {
                let h = |i: usize| f.get(i).and_then(|x| uc::hex(x));
                [h(0), h(1), h(2)]
            })
        })
        .collect()
}

/// The network's interfaces the runner counts: the WAN port, its ifb, the
/// Ethernet ports, the bridge, the Wi-Fi APs.
pub fn watched_iface(name: &str, wan: &str, ifb: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    name == wan
        || name == ifb
        || name.strip_prefix("eth").is_some_and(digits)
        || name.strip_prefix("lan").is_some_and(digits)
        || name == "br-lan"
        || name.strip_prefix("phy").is_some_and(|r| {
            r.split_once("-ap")
                .is_some_and(|(a, b)| digits(a) && digits(b))
        })
        || name.strip_prefix("wlan").is_some_and(|r| {
            !r.is_empty()
                && r.bytes()
                    .all(|b| b.is_ascii_digit() || b == b'.' || b == b'-')
        })
}

/// `/proc/net/dev`'s counters of the watched interfaces: rx bytes, tx
/// bytes, rx packets, tx packets, rx drops, tx drops, rx errors, tx errors.
pub fn if_counts(text: &str, wan: &str, ifb: &str) -> Vec<(String, [Option<i64>; 8])> {
    let mut out: Vec<(String, [Option<i64>; 8])> = Vec::new();
    for l in lines(text) {
        let t = l.trim_start_matches(' ');
        let Some(colon) = t.find(':') else {
            continue;
        };
        let (name, rest) = t.split_at(colon);
        if name.is_empty() || name.contains(' ') || !watched_iface(name, wan, ifb) {
            continue;
        }
        let rest = rest.get(1..).unwrap_or_default().trim_start_matches(' ');
        let f: Vec<Option<i64>> = rest.split(' ').filter(|x| !x.is_empty()).map(int).collect();
        let g = |i: usize| f.get(i).copied().flatten();
        let row = [g(0), g(8), g(1), g(9), g(3), g(11), g(2), g(10)];
        out.push((name.to_owned(), row));
    }
    out
}

/// A process's CPU so far in ticks, from its `/proc/<pid>/stat`;
/// `children`: with its waited-for children's.
pub fn proc_ticks(stat: &str, children: bool) -> Option<i64> {
    let s = uv::trim(stat);
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let rest = s.get(digits..)?.strip_prefix(" (")?;
    let close = rest.rfind(") ")?;
    let f: Vec<&str> = rest.get(close.saturating_add(2)..)?.split(' ').collect();
    // a field past the end is `int(null)`: 0
    let g = |i: usize| f.get(i).map_or(Some(0), |x| int(x));
    let mut t = add(g(11), g(12));
    if children {
        t = add(t, add(g(13), g(14)));
    }
    t
}

/// The threads that move packets, and the bench's way in.
pub fn watched_thread(name: &str) -> bool {
    name.starts_with("ksoftirqd/")
        || name.starts_with("napi/")
        || name.starts_with("mt76-")
        || matches!(name, "rpcd" | "uhttpd" | "dnsmasq")
}

/// Each CAKE qdisc of `tc -s -j qdisc` on the WAN port and its ifb.
///
/// The WAN port's for uploads, the ifb's for downloads: `"<dev> <handle or
/// parent>": [bytes, packets, drops, backlog, [per tin: sent bytes, drops,
/// ECN marks, backlog, target, peak, average, sparse flows, bulk flows]]`.
pub fn cake_now(sections: &[(String, String)], devs: [&str; 2]) -> Value {
    let mut out = Map::new();
    let z = |v: &Value| if v.is_null() { json!(0) } else { v.clone() };
    for dev in devs {
        let text = sections
            .iter()
            .rev()
            .find(|(n, _)| n == dev)
            .map_or("", |(_, t)| t.as_str());
        let trimmed = uv::trim(text);
        let list: Value = serde_json::from_str(if trimmed.is_empty() { "[]" } else { trimmed })
            .unwrap_or(Value::Null);
        for q in uv::list(&list) {
            if !uv::is(uv::get(q, "kind"), "cake") {
                continue;
            }
            let at = if uv::truthy(uv::get(q, "root")) {
                uv::get(q, "handle")
            } else {
                uv::get(q, "parent")
            };
            let key = format!("{dev} {}", uc::template(Some(at)));
            let tins = match uv::get(q, "tins") {
                Value::Null => Value::Array(Vec::new()),
                Value::Array(tins) => Value::Array(
                    tins.iter()
                        .map(|t| {
                            json!([
                                z(uv::get(t, "sent_bytes")),
                                z(uv::get(t, "drops")),
                                z(uv::get(t, "ecn_mark")),
                                z(uv::get(t, "backlog_bytes")),
                                z(uv::get(t, "target_us")),
                                z(uv::get(t, "peak_delay_us")),
                                z(uv::get(t, "avg_delay_us")),
                                z(uv::get(t, "sparse_flows")),
                                z(uv::get(t, "bulk_flows")),
                            ])
                        })
                        .collect(),
                ),
                _ => Value::Null,
            };
            let row = json!([
                z(uv::get(q, "bytes")),
                z(uv::get(q, "packets")),
                z(uv::get(q, "drops")),
                z(uv::get(q, "backlog")),
                tins
            ]);
            uv::set(&mut out, &key, row);
        }
    }
    Value::Object(out)
}

/// The Ethernet driver's counters of things gone wrong, from `ethtool
/// -S`, per device; devices without any left out.
pub fn eth_counters(sections: &[(String, String)]) -> Value {
    const WORDS: [&str; 10] = [
        "drop", "err", "fifo", "over", "miss", "discard", "fail", "abort", "timeout", "full",
    ];
    let mut out = Map::new();
    for (dev, text) in sections {
        let mut c = Map::new();
        for l in text.split('\n') {
            let t = l.trim_start_matches(' ');
            let Some(colon) = t.find(':') else {
                continue;
            };
            let (name, rest) = t.split_at(colon);
            let value = rest.get(1..).unwrap_or_default().trim_start_matches(' ');
            if name.is_empty() || value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let lower = name.to_ascii_lowercase();
            if !WORDS.iter().any(|w| lower.contains(w)) {
                continue;
            }
            uv::set(
                &mut c,
                uv::trim(name),
                int(value).map_or(Value::Null, Value::from),
            );
        }
        if !c.is_empty() {
            uv::set(&mut out, dev, Value::Object(c));
        }
    }
    Value::Object(out)
}

/// `RX: n us`, `TX: n us` of a station's `airtime` file and the sum of
/// its `aql` file's `Q depth:` line's `n us`.
pub fn station_debug(airtime: &str, aql: Option<&str>) -> Air {
    let rx = first_us(airtime, "RX: ");
    let tx = first_us(airtime, "TX: ");
    let aql = aql.and_then(|text| {
        let at = text.find("Q depth:")?;
        let line = text
            .get(at.saturating_add(8)..)?
            .split('\n')
            .next()
            .unwrap_or_default();
        let mut sum = 0_i64;
        for n in all_us(line) {
            sum = sum.saturating_add(n);
        }
        Some(sum)
    });
    (rx, tx, aql)
}

/// A station's air: the router's µs of its frames and to it, and what's
/// queued for it (`station_debug`).
pub type Air = (Option<i64>, Option<i64>, Option<i64>);

fn count(v: Option<u32>) -> i64 {
    v.map_or(0, i64::from)
}

/// A station into its AP's sums: stations, packets sent, retries, given
/// up on, µs of air both ways.
pub fn add_station(sums: &mut [i64; 5], s: &Station, (rx, tx, _): Air) {
    let one = [
        1,
        count(s.tx_packets),
        count(s.tx_retries),
        count(s.tx_failed),
        tx.unwrap_or(0).saturating_add(rx.unwrap_or(0)),
    ];
    for (sum, n) in sums.iter_mut().zip(one) {
        *sum = sum.saturating_add(n);
    }
}

/// A member's own station on `dev`: its signal, rates and counters.
pub fn station(dev: &str, s: &Station, (rx, tx, aql): Air) -> Value {
    let bytes = |b64: Option<u64>, b32: Option<u32>| b64.unwrap_or_else(|| b32.unwrap_or(0).into());
    json!({
        "dev": dev, "signal": s.signal, "tx_mbit": mbit(s.tx_bitrate.as_ref()),
        "rx_mbit": mbit(s.rx_bitrate.as_ref()),
        "c": [count(s.tx_packets), count(s.tx_retries), count(s.tx_failed), count(s.rx_packets),
              bytes(s.tx_bytes64, s.tx_bytes), bytes(s.rx_bytes64, s.rx_bytes), tx, rx],
        "aql": aql,
    })
}

/// The first `<tag><digits> us` in `text` (a regex's first match).
fn first_us(text: &str, tag: &str) -> Option<i64> {
    let mut from = 0;
    while let Some(off) = text.get(from..)?.find(tag) {
        let start = from.saturating_add(off).saturating_add(tag.len());
        let rest = text.get(start..)?;
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && rest.get(digits..).is_some_and(|r| r.starts_with(" us")) {
            return int(rest.get(..digits)?);
        }
        from = from.saturating_add(off).saturating_add(1);
    }
    None
}

/// Every `<digits> us` in `text` (`match(text, /([0-9]+) us/g)`).
fn all_us(text: &str) -> Vec<i64> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b.get(i).is_some_and(u8::is_ascii_digit) {
            let start = i;
            while b.get(i).is_some_and(u8::is_ascii_digit) {
                i = i.saturating_add(1);
            }
            if b.get(i..i.saturating_add(3)) == Some(b" us") {
                if let Some(n) = text.get(start..i).and_then(int) {
                    out.push(n);
                }
                i = i.saturating_add(3);
            }
        } else {
            i = i.saturating_add(1);
        }
    }
    out
}

/// Connections tracked and offloaded, in all and each member's own (its
/// address as the original source or destination), leaving out those to
/// the router itself.
pub fn conntrack<S: std::hash::BuildHasher>(
    text: &str,
    members: &[(String, String)],
    local: &HashSet<String, S>,
) -> Value {
    let keys: Vec<(String, String, String)> = members
        .iter()
        .map(|(id, ip)| (id.clone(), format!(" src={ip} "), format!(" dst={ip} ")))
        .collect();
    let (mut n, mut off_n) = (0_i64, 0_i64);
    let mut rows = vec![[0_i64; 5]; keys.len()];
    for l in text.split('\n').filter(|l| !l.is_empty()) {
        n = n.saturating_add(1);
        let off = l.contains("[OFFLOAD]") || l.contains("[HW_OFFLOAD]");
        off_n = off_n.saturating_add(i64::from(off));
        // the original direction's destination: the router's own address,
        // not one offloading takes
        let to = l.split(" dst=").nth(1).and_then(|r| r.split(' ').next());
        if to.is_some_and(|to| local.contains(to)) {
            continue;
        }
        let row = keys
            .iter()
            .zip(&mut rows)
            .find(|((_, src, dst), _)| l.contains(src.as_str()) || l.contains(dst.as_str()));
        if let Some((_, row)) = row {
            let tcp = l.contains(" tcp ");
            let udp = !tcp && l.contains(" udp ");
            let live =
                off || (tcp && l.contains(" ESTABLISHED ")) || (udp && l.contains("[ASSURED]"));
            for (sum, counts) in row.iter_mut().zip([true, off, tcp, udp, live]) {
                *sum = sum.saturating_add(i64::from(counts));
            }
        }
    }
    let mut mm = Map::new();
    for ((id, _, _), row) in keys.iter().zip(rows).filter(|(_, row)| row[0] > 0) {
        uv::set(&mut mm, id, json!(row));
    }
    json!({ "n": n, "off": off_n, "m": mm })
}

/// What one second's sample read, kept for the next one's differences.
#[derive(Debug, Clone, Default)]
pub struct Reading {
    pub t: f64,
    pub cpu: Vec<Option<Cpu>>,
    pub sirq: (Vec<Option<i64>>, Vec<Option<i64>>),
    pub sn: Vec<[Option<i64>; 3]>,
    pub ifs: Vec<(String, [Option<i64>; 8])>,
    /// pid -> (name, ticks)
    pub th: Vec<(String, String, Option<i64>)>,
    pub own: Option<i64>,
    pub prober: Option<i64>,
    pub dns: Option<i64>,
}

fn share(d: Option<i64>, all: i64) -> Value {
    d.map_or(Value::Null, |d| r3v(uv::f(d) / uv::f(all)))
}

/// The differences since the sample before, as the line's `dt`, `cpu`,
/// `sirq`, `sn`, `if`, `th` and `self`.
pub fn deltas(line: &mut Map<String, Value>, prev: &Reading, cur: &Reading) {
    let dt = ((cur.t - prev.t) / 1000.0).max(0.0);
    uv::set(line, "dt", r3v(dt));
    let cpu: Vec<Value> = cur
        .cpu
        .iter()
        .enumerate()
        .map(|(i, q)| {
            let p = prev.cpu.get(i).copied().flatten();
            let (Some(p), Some(q)) = (p, *q) else {
                return Value::Null;
            };
            match sub(q.all, p.all) {
                Some(all) if all > 0 => json!([
                    share(sub(Some(all), sub(q.idle, p.idle)), all),
                    share(sub(q.si, p.si), all),
                    share(sub(q.irq, p.irq), all),
                ]),
                _ => Value::Null,
            }
        })
        .collect();
    uv::set(line, "cpu", Value::Array(cpu));
    let sirq: Vec<Value> = (0..cur.sirq.0.len())
        .map(|i| {
            let g = |v: &Vec<Option<i64>>| v.get(i).copied().flatten();
            json!([
                delta(g(&prev.sirq.0), g(&cur.sirq.0)),
                delta(g(&prev.sirq.1), g(&cur.sirq.1))
            ])
        })
        .collect();
    uv::set(line, "sirq", Value::Array(sirq));
    let sn: Vec<Value> = cur
        .sn
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let p = prev.sn.get(i);
            Value::Array(
                row.iter()
                    .enumerate()
                    .map(|(k, v)| delta(p.and_then(|p| p.get(k).copied().flatten()), *v))
                    .collect(),
            )
        })
        .collect();
    uv::set(line, "sn", Value::Array(sn));
    let mut ifs = Map::new();
    for (name, c) in &cur.ifs {
        let Some((_, p)) = prev.ifs.iter().find(|(n, _)| n == name) else {
            continue;
        };
        let d: Vec<Value> = c
            .iter()
            .zip(p.iter())
            .map(|(v, was)| delta(*was, *v))
            .collect();
        let moved = [0, 1, 4, 5, 6, 7]
            .iter()
            .any(|i| d.get(*i).is_some_and(uv::truthy));
        if moved {
            uv::set(&mut ifs, name, Value::Array(d));
        }
    }
    uv::set(line, "if", Value::Object(ifs));
    let mut th: Vec<(String, f64)> = Vec::new();
    for (pid, name, ticks) in &cur.th {
        let Some((_, was_name, was)) = prev.th.iter().find(|(p, _, _)| p == pid) else {
            continue;
        };
        if was_name != name {
            continue;
        }
        let Some(d) = delta_n(*was, *ticks).filter(|d| *d > 0) else {
            continue;
        };
        let add = uv::f(d) / (dt * 100.0);
        if let Some(slot) = th.iter_mut().find(|(n, _)| n == name) {
            slot.1 += add;
        } else {
            th.push((name.clone(), add));
        }
    }
    let mut thm = Map::new();
    for (name, s) in th {
        uv::set(&mut thm, &name, r3v(s));
    }
    uv::set(line, "th", Value::Object(thm));
    let cost =
        |a: Option<i64>, b: Option<i64>| r3v(uv::f(delta_n(a, b).unwrap_or(0)) / (dt * 100.0));
    uv::set(
        line,
        "self",
        json!([
            cost(prev.own, cur.own),
            cost(prev.prober, cur.prober),
            cost(prev.dns, cur.dns)
        ]),
    );
}

/// Smart Queue's delay one way since the sample before: `[average, peak]`.
///
/// In µs, as the UI's `cakeDelay()`: each tin's average weighted by the
/// bytes it sent meanwhile, the peak of those that sent a twentieth of them
/// and of the busiest; none with fewer than 256 packets between the
/// samples.
pub fn cake_delay(cake: &Value, was: &Value, down: bool, ifb: &str) -> Value {
    let n = |v: &Value| uv::int_of(v).unwrap_or(0);
    let prefix = format!("{ifb} ");
    let (mut packets, mut tins) = (0_i64, Vec::new());
    for (k, q) in uv::obj(cake) {
        let p = uv::get(was, k);
        if k.starts_with(&prefix) != down || !uv::truthy(p) {
            continue;
        }
        packets = packets.saturating_add(n(uv::at(q, 1)).saturating_sub(n(uv::at(p, 1))).max(0));
        for (i, t) in uv::list(uv::at(q, 4)).iter().enumerate() {
            let sent = n(uv::at(t, 0));
            let before = uv::at(uv::at(uv::at(p, 4), i), 0);
            let before = if before.is_null() { sent } else { n(before) };
            let bytes = sent.saturating_sub(before);
            if bytes > 0 {
                tins.push((bytes, n(uv::at(t, 6)), n(uv::at(t, 5))));
            }
        }
    }
    let (mut total, mut sum, mut busiest) = (0_i64, 0_i64, 0_i64);
    for (bytes, avg, _) in &tins {
        total = total.saturating_add(*bytes);
        sum = sum.saturating_add(bytes.saturating_mul(*avg));
        busiest = busiest.max(*bytes);
    }
    if total == 0 || packets < 256 {
        return Value::Null;
    }
    let mut pk = 0_i64;
    for (bytes, _, peak) in &tins {
        if bytes.saturating_mul(20) >= total || *bytes == busiest {
            pk = pk.max(*peak);
        }
    }
    json!([sum.checked_div(total).unwrap_or(0), pk])
}

/// What the bench's pages show while the run is on: the last sample in
/// short. `was`: the sample before's CAKE figures; `last_off`: the last
/// offloading figures seen.
pub fn live(
    line: &Map<String, Value>,
    wan: &str,
    ifb: &str,
    was: &Value,
    last_off: &Value,
) -> Map<String, Value> {
    let g = |k: &str| line.get(k).unwrap_or(&uv::NULL);
    let cpu: Vec<Value> = uv::list(g("cpu"))
        .iter()
        .map(|c| {
            if uv::truthy(c) {
                json!([uv::at(c, 0), uv::at(c, 1)])
            } else {
                Value::Null
            }
        })
        .collect();
    let mut l = Map::new();
    uv::set(&mut l, "t", g("t").clone());
    uv::set(&mut l, "cpu", Value::Array(cpu));
    uv::set(&mut l, "self", g("self").clone());
    let w = uv::get(g("if"), wan);
    let dt = uv::num(g("dt"));
    if uv::truthy(w) && uv::truthy(g("dt")) {
        let bits =
            |i: usize| uv::trunc(uv::num(uv::at(w, i)) * 8.0 / dt).map_or(Value::Null, Value::from);
        uv::set(&mut l, "wan", json!([bits(0), bits(1)]));
    }
    let down = cake_delay(g("cake"), was, true, ifb);
    let up = cake_delay(g("cake"), was, false, ifb);
    if uv::truthy(&down) {
        uv::set(&mut l, "down", down);
    }
    if uv::truthy(&up) {
        uv::set(&mut l, "up", up);
    }
    let scan = g("ct_scan");
    if uv::truthy(scan) {
        uv::set(
            &mut l,
            "off",
            json!([uv::get(scan, "off"), uv::get(scan, "n")]),
        );
    } else if uv::truthy(last_off) {
        uv::set(&mut l, "off", last_off.clone());
    }
    l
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
    use milkflint_core::ucjson;
    use proptest::prelude::*;

    const STAT: &str = "cpu  10 0 10 100 0 0 0 0 0 0\ncpu0 5 0 5 50 1 2 3 0 0 0\ncpu1 5 0 5 50 0 0 0 0 0 0\nintr 1 2\n";
    const STAT2: &str =
        "cpu  10 0 10 100 0 0 0 0 0 0\ncpu0 15 0 5 130 1 4 13 0 0 0\ncpu1 5 0 5 50 0 0 0 0 0 0\n";

    #[test]
    fn cpus() {
        let c = cpu_times(STAT);
        assert_eq!(c.len(), 2);
        assert_eq!(
            c[0],
            Some(Cpu {
                all: Some(66),
                idle: Some(51),
                irq: Some(2),
                si: Some(3)
            })
        );
        assert_eq!(cpu_times("cpu2 1 2 3\n")[..2], [None, None]);
        assert_eq!(cpu_times("cpu2 1 2 3\n")[2].unwrap().all, Some(6));
        assert_eq!(cpu_times("cpu4096 1 2 3\ncpu99999999999999999999 1\n"), []);
        assert_eq!(
            net_softirqs("NET_TX: \nNET_RX:\n"),
            (vec![], vec![None]),
            "a line cut short"
        );
    }

    #[test]
    fn a_line_from_two_samples() {
        let a = Reading {
            t: 1000.0,
            cpu: cpu_times(STAT),
            sirq: net_softirqs("    CPU0 CPU1\n  NET_TX:  1  2\n  NET_RX:  10   20\n"),
            sn: softnet("0000000a 00000000 00000001\n"),
            ifs: if_counts(
                "Inter-|\n face |\n  eth1: 100 5 0 1 0 0 0 0 200 6 0 0 0 0 0 0\n    lo: 1 1 0 0 0 0 0 0 1 1 0 0 0 0 0 0\n",
                "eth1",
                "ifb4eth1",
            ),
            th: vec![
                ("12".into(), "ksoftirqd/0".into(), Some(10)),
                ("13".into(), "dnsmasq".into(), Some(5)),
                ("14".into(), "dnsmasq".into(), Some(5)),
            ],
            own: Some(1),
            prober: None,
            dns: Some(4),
        };
        let b = Reading {
            t: 3000.0,
            cpu: cpu_times(STAT2),
            sirq: net_softirqs("  NET_TX:  1  5\n  NET_RX:  15 20\n"),
            sn: softnet("0000000f 00000000 00000001\n00000001 0 0\n"),
            ifs: if_counts(
                "  eth1: 1100 15 0 1 0 0 0 0 200 6 0 0 0 0 0 0\n",
                "eth1",
                "ifb4eth1",
            ),
            th: vec![
                ("12".into(), "ksoftirqd/0".into(), Some(30)),
                ("13".into(), "dnsmasq".into(), Some(9)),
                ("14".into(), "dnsmasq".into(), Some(7)),
            ],
            own: Some(3),
            prober: None,
            dns: Some(4),
        };
        let mut line = Map::new();
        deltas(&mut line, &a, &b);
        assert_eq!(
            ucjson::to_string(&Value::Object(line)),
            "{ \"dt\": 2.0, \"cpu\": [ [ 0.216, 0.098, 0.02 ], null ], \"sirq\": [ [ 5, 0 ], [ 0, 3 ] ], \"sn\": [ [ 5, 0, 0 ], [ null, null, null ] ], \"if\": { \"eth1\": [ 1000, 0, 10, 0, 0, 0, 0, 0 ] }, \"th\": { \"ksoftirqd/0\": 0.1, \"dnsmasq\": 0.03 }, \"self\": [ 0.01, 0.0, 0.0 ] }"
        );
    }

    #[test]
    fn the_last_sample_in_short() {
        let cake = |sent: i64, packets: i64| json!({ "eth1 8001:": [0, packets, 0, 0, [[sent, 0, 0, 0, 0, 900, 100, 0, 0]]] });
        let line = json!({
            "t": 5.0, "dt": 2.0, "cpu": [null, [0.5, 0.1, 0.0]], "self": [0.1, 0.0, 0.0],
            "if": { "eth1": [1000, 500] }, "cake": cake(9000, 400),
        });
        let line = line.as_object().unwrap();
        let l = live(line, "eth1", "ifb4eth1", &cake(1000, 100), &json!([3, 9]));
        assert_eq!(
            Value::Object(l),
            json!({
                "t": 5.0, "cpu": [null, [0.5, 0.1]], "self": [0.1, 0.0, 0.0],
                "wan": [4000, 2000], "up": [100, 900], "off": [3, 9],
            })
        );
        // no connections counted so far
        let l = live(line, "eth1", "ifb4eth1", &Value::Null, &Value::Null);
        assert_eq!(l.get("off"), None);
    }

    #[test]
    fn what_is_new_since_the_last_sample_has_no_difference() {
        let row = [Some(1); 8];
        let cpu = Cpu {
            all: Some(9),
            idle: Some(1),
            irq: Some(1),
            si: Some(1),
        };
        let was = Reading {
            t: 0.0,
            cpu: vec![Some(cpu)],
            th: vec![("9".into(), "dnsmasq".into(), Some(1))],
            ..Reading::default()
        };
        let is = Reading {
            t: 1000.0,
            cpu: vec![None],
            ifs: vec![("phy0-ap0".into(), row)],
            // 9 is another program's number by now
            th: vec![
                ("9".into(), "rpcd".into(), Some(5)),
                ("10".into(), "rpcd".into(), Some(5)),
            ],
            ..Reading::default()
        };
        let mut line = Map::new();
        deltas(&mut line, &was, &is);
        assert_eq!(
            (&line["cpu"], &line["if"], &line["th"]),
            (&json!([null]), &json!({}), &json!({}))
        );
    }

    #[test]
    fn processes_ticks() {
        let s = "123 (a) b) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15";
        assert_eq!(proc_ticks(s, false), Some(11 + 12));
        assert_eq!(proc_ticks(s, true), Some(11 + 12 + 13 + 14));
        assert_eq!(proc_ticks("x", false), None);
        assert!(
            watched_thread("napi/eth0-0") && watched_thread("rpcd") && !watched_thread("rpcd2")
        );
        assert!(
            watched_iface("phy0-ap1", "eth1", "ifb4eth1") && watched_iface("wlan0.1", "a", "b")
        );
        assert!(
            !watched_iface("phy0-ap", "a", "b")
                && !watched_iface("eth", "a", "b")
                && !watched_iface("lo", "a", "b")
        );
    }

    #[test]
    fn cake_and_its_delay() {
        let tc = r#"[{"kind":"cake","handle":"8001:","root":true,"bytes":10,"packets":100,"drops":1,"backlog":0,
            "tins":[{"sent_bytes":1000,"drops":0,"ecn_mark":0,"backlog_bytes":0,"target_us":5000,"peak_delay_us":900,"avg_delay_us":100,"sparse_flows":1,"bulk_flows":0},
                    {"sent_bytes":50,"peak_delay_us":5000,"avg_delay_us":2000}]},
            {"kind":"fq_codel","handle":"0:","root":true}]"#;
        let tc2 = tc
            .replace("\"packets\":100", "\"packets\":400")
            .replace("\"sent_bytes\":1000", "\"sent_bytes\":3000")
            .replace("\"sent_bytes\":50", "\"sent_bytes\":100");
        let s1 = vec![
            ("ifb4eth1".to_owned(), tc.to_owned()),
            ("eth1".to_owned(), String::new()),
        ];
        let s2 = vec![
            ("ifb4eth1".to_owned(), tc2),
            ("eth1".to_owned(), "not json".to_owned()),
        ];
        let a = cake_now(&s1, ["eth1", "ifb4eth1"]);
        let b = cake_now(&s2, ["eth1", "ifb4eth1"]);
        assert_eq!(
            ucjson::to_string(&a),
            "{ \"ifb4eth1 8001:\": [ 10, 100, 1, 0, [ [ 1000, 0, 0, 0, 5000, 900, 100, 1, 0 ], [ 50, 0, 0, 0, 0, 5000, 2000, 0, 0 ] ] ] }"
        );
        // a class's CAKE goes by its parent; tins that aren't a list are none
        let class = r#"[{"kind":"cake","handle":"8002:","parent":"1:2","tins":5},{"kind":"cake"}]"#;
        assert_eq!(
            cake_now(
                &[("eth1".to_owned(), class.to_owned())],
                ["eth1", "ifb4eth1"]
            ),
            json!({ "eth1 1:2": [0, 0, 0, 0, null], "eth1 null": [0, 0, 0, 0, []] })
        );
        // 2000 bytes at 100 us and 50 at 2000 us; the second tin sent a 41st
        assert_eq!(cake_delay(&b, &a, true, "ifb4eth1"), json!([146, 900]));
        assert_eq!(cake_delay(&b, &a, false, "ifb4eth1"), Value::Null);
        assert_eq!(cake_delay(&a, &a, true, "ifb4eth1"), Value::Null);
    }

    #[test]
    fn the_ethernet_drivers_counters() {
        let s = [
            (
                "eth1".to_owned(),
                "NIC statistics:\n     rx_dropped: 5\n     tx_packets: 9\n     RX_FIFO_errors: 2"
                    .to_owned(),
            ),
            ("eth0".to_owned(), String::new()),
        ];
        assert_eq!(
            eth_counters(&s),
            json!({ "eth1": { "rx_dropped": 5, "RX_FIFO_errors": 2 } })
        );
    }

    #[test]
    fn stations_airtime() {
        assert_eq!(
            station_debug(
                "RX: 12 us\nTX: 5 us\n",
                Some("AC AQL\nQ depth: VO: 1 us VI: 2 us BE: 30 us\nQ limit")
            ),
            (Some(12), Some(5), Some(33))
        );
        assert_eq!(station_debug("", None), (None, None, None));
        // a tag without its number isn't it
        assert_eq!(first_us("RX: none, RX: 7 us", "RX: "), Some(7));
        assert_eq!(
            all_us("1 us 22 30 ms 99999999999999999999 us 4 us5"),
            [1, 4]
        );
    }

    #[test]
    fn connections() {
        let text = "ipv4     2 tcp      6 300 ESTABLISHED src=192.168.1.2 dst=1.2.3.4 sport=1 dport=2 src=1.2.3.4 dst=192.168.1.2 [ASSURED] mark=0\n\
                    ipv4     2 udp      17 30 src=192.168.1.2 dst=192.168.1.1 sport=1 dport=53 src=192.168.1.1 dst=192.168.1.2\n\
                    ipv4     2 udp      17 30 src=8.8.8.8 dst=192.168.1.9 sport=1 dport=2 [OFFLOAD] [ASSURED] mark=0\n\n";
        let members = vec![
            ("m1".to_owned(), "192.168.1.2".to_owned()),
            ("m2".to_owned(), "192.168.1.9".to_owned()),
        ];
        let local: HashSet<String> = ["192.168.1.1".to_owned()].into();
        assert_eq!(
            conntrack(text, &members, &local),
            json!({ "n": 3, "off": 1, "m": { "m1": [1, 0, 1, 0, 1], "m2": [1, 1, 0, 1, 1] } })
        );
    }

    #[test]
    fn rounding() {
        assert_eq!(r3(0.1234), 0.123);
        assert_eq!(r3(0.1235), 0.124);
        assert_eq!(r3(-0.0004), 0.0);
        assert_eq!(ucjson::to_string(&r3v(1_812_345.678_9)), "1812345.679");
    }

    proptest! {
        #[test]
        fn odd_kernel_text_never_panics(s in "[ -~\n]{0,400}") {
            let _ = cpu_times(&s);
            let _ = net_softirqs(&s);
            let _ = softnet(&s);
            let _ = if_counts(&s, "eth1", "ifb4eth1");
            let _ = proc_ticks(&s, true);
            let _ = eth_counters(&[("eth1".to_owned(), s.clone())]);
            let _ = station_debug(&s, Some(&s));
            let _ = conntrack(&s, &[("m1".to_owned(), "1.2.3.4".to_owned())], &HashSet::new());
        }
    }
}
