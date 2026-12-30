//! Strict accounting on top of the Connections page's streaming reader.
//! A partial pass isn't evidence that any previously seen tuple is idle.
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read};
use std::net::IpAddr;

use milkflint_sys::Root;
use milkflint_sys::netlink::{self, Neighbor};

use super::detect::{Flow, Sample};
use super::lan::Layout;
use super::policy::{Policy, Source};
use crate::connections::model::{Reader, inside};

type Samples = HashMap<Flow, Sample>;
const MISSING: &str = "Connection counters are unavailable or incomplete.";

pub(super) fn read(
    root: &Root,
    layout: &Layout,
    policy: &Policy,
    ms: u64,
) -> Result<Samples, &'static str> {
    let mut neighbors = HashMap::new();
    if !layout.lans.values().all(|l| l.skip.is_empty())
        || policy
            .rules
            .iter()
            .any(|r| r.enabled && matches!(r.device, Source::Mac(_)))
    {
        for family in [netlink::AF_INET, netlink::AF_INET6] {
            let known = netlink::neighbors(family).map_err(|_| "Device addresses unavailable.")?;
            neighbors.extend(known.iter().filter_map(ether));
        }
    }
    let file = std::fs::File::open(root.path("/proc/net/nf_conntrack")).map_err(|_| MISSING)?;
    parse(
        BufReader::with_capacity(65536, file),
        layout,
        policy,
        &neighbors,
        ms,
    )
}

/// A device's address and its MAC, when the kernel knows both.
pub(super) fn ether(n: &Neighbor) -> Option<(IpAddr, String)> {
    n.dst.zip(n.lladdr_text())
}

pub(super) fn parse(
    mut input: impl BufRead,
    layout: &Layout,
    policy: &Policy,
    neighbors: &HashMap<IpAddr, String>,
    ms: u64,
) -> Result<Samples, &'static str> {
    let mut reader = Reader::new(&layout.place, true);
    let mut line = String::with_capacity(512);
    loop {
        line.clear();
        let size = input
            .by_ref()
            .take(2048)
            .read_line(&mut line)
            .map_err(|_| MISSING)?;
        if size == 0 {
            break;
        }
        // cut short, or longer than any
        if !line.ends_with('\n') {
            return Err(MISSING);
        }
        if matches!(line.split_ascii_whitespace().nth(2), Some("tcp" | "udp")) {
            let mut counters = line
                .split_ascii_whitespace()
                .filter_map(|t| t.strip_prefix("bytes="));
            for _ in 0..2 {
                if counters
                    .next()
                    .and_then(|n| n.parse::<i64>().ok())
                    .is_none_or(|n| n < 0)
                {
                    return Err(MISSING);
                }
            }
            if line.matches(" src=").count() != 2 || counters.next().is_some() {
                return Err(MISSING);
            }
        }
        if !reader.line(line.trim_end()) {
            return Err("Connection table exceeds the scan limit.");
        }
    }
    let mut samples = Samples::new();
    // The table isn't read in one go: a connection moving in the kernel's
    // table meanwhile can show twice. Which counters are its own can't be
    // told, so it sits this sample out (the detector keeps its history for
    // the next); the others' evidence stands.
    let mut twice = HashSet::new();
    for entry in reader.finish().entries {
        if entry.inbound || entry.owner == "router" || entry.in_bytes <= 0 || entry.out_bytes <= 0 {
            continue;
        }
        let udp = entry.l4 == "udp";
        // Offloaded connections on MilkFlint's 6.12 omit timeout and TCP state.
        let established = entry.state.as_deref() == Some("ESTABLISHED")
            || (entry.offloaded && entry.state.is_none());
        if !udp && (entry.l4 != "tcp" || !established) {
            continue;
        }
        let addr = entry.remote.as_deref().ok_or(MISSING)?;
        let src = entry.owner.parse().map_err(|_| MISSING)?;
        let dst: IpAddr = addr.parse().map_err(|_| MISSING)?;
        if dst.is_multicast()
            || dst.is_unspecified()
            || dst.is_loopback()
            || layout.local.contains(addr)
            || inside(addr, &layout.place.inside)
            || layout
                .lans
                .values()
                .any(|l| l.sources.iter().any(|n| n.contains(dst)))
        {
            continue;
        }
        let ether = neighbors.get(&src).map(String::as_str);
        if !layout
            .lans
            .values()
            .any(|l| l.main && l.sources.iter().any(|n| n.contains(src)) && !l.skipped(ether))
        {
            continue;
        }
        let port = |p: Option<i64>| p.and_then(|n| u16::try_from(n).ok()).ok_or(MISSING);
        let flow = Flow {
            src,
            dst,
            udp,
            sport: port(entry.lport)?,
            dport: port(entry.rport)?,
        };
        if policy.protected(flow, ether) {
            continue;
        }
        let sample = Sample {
            ms,
            up: entry.out_bytes.unsigned_abs(),
            down: entry.in_bytes.unsigned_abs(),
        };
        if samples.insert(flow, sample).is_some() {
            let _again = twice.insert(flow);
        }
    }
    samples.retain(|flow, _| !twice.contains(flow));
    Ok(samples)
}
