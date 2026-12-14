//! Low-overhead in-RAM ring buffer and 2-second metrics sampler for Home's
//! persistent graphs (Internet, Wi-Fi, Devices, Throughput, CPU, Connections,
//! and per-radio Wi-Fi bands).
//!
//! Designed for embedded routers:
//! - Fixed-size `[MetricSample; 64]` ring buffer (~6 KiB total RAM, L1-cache
//!   resident, zero heap allocations per tick, O(1) push, O(log N + k) `since`
//!   query via binary search).
//! - Direct `/proc` reads into stack or reused buffers, zero subprocesses, and
//!   zero Wi-Fi firmware queries (reads mac80211's `debugfs` station list when
//!   available, falling back to quiet-aware throttled `nl80211` otherwise).

use std::collections::HashSet;
use std::fs::File;
use std::io::Read as _;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use milkflint_sys::netlink::{self, Address, Neighbor};
use milkflint_sys::nl80211::{self, IfaceInfo, Nl80211};
use milkflint_sys::uci::{Uci, UciValue};
use milkflint_sys::{Clock, Root};

use super::wire::HomeHistorySample;

/// Seconds between recorded samples (matches the UI's `POLL_MS = 2000`).
pub const INTERVAL_SECS: u64 = 2;

/// Ring buffer capacity (power of 2 for bitmask wraparound).
///
/// 64 samples at 2 s = 128 s, giving a small cushion past the 2-minute (60
/// sample) window every Home graph displays so the left edge never gaps on
/// slight poll jitter.
pub const CAPACITY: usize = 64;
const MASK: usize = CAPACITY - 1;

/// Maximum Wi-Fi radios tracked for per-band sparklines.
pub const MAX_RADIOS: usize = 4;

/// The Flint 2's four cores, indexed by their `cpuN` suffix in `/proc/stat`.
pub const MAX_CORES: usize = 4;

/// Ticks between wired neighbour table refreshes (5 * 2 s = 10 s).
const NEIGHBOR_REFRESH_TICKS: u32 = 5;

/// Ticks between topology refreshes (15 * 2 s = 30 s).
const TOPO_REFRESH_TICKS: u32 = 15;

/// Quiet file written by `logs-keeper` while the Wi-Fi firmware is in trouble.
const WIFI_QUIET: &str = "/tmp/milkflint/wifi-quiet";
const QUIET_MAX_AHEAD: i64 = 600;

/// Linux `NUD_REACHABLE | NUD_DELAY | NUD_PROBE`: answered recently.
const NUD_REACHABLE_MASK: u16 = 0x02 | 0x08 | 0x10;

/// Sentinel values so `MetricSample` stays compact and `Copy` with no `Option`
/// tag padding.
const NONE_U16: u16 = u16::MAX;
const NONE_U32: u32 = u32::MAX;
const NONE_U64: u64 = u64::MAX;

/// One 2-second snapshot kept in RAM (~96 bytes, `Copy`, zero heap pointers).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MetricSample {
    /// Epoch seconds (router clock).
    pub t: u64,
    /// WAN download bit/s (`u64::MAX` = absent).
    pub wan_down: u64,
    /// WAN upload bit/s (`u64::MAX` = absent).
    pub wan_up: u64,
    /// Total Wi-Fi download bit/s (AP TX; `u64::MAX` = absent).
    pub wifi_down: u64,
    /// Total Wi-Fi upload bit/s (AP RX; `u64::MAX` = absent).
    pub wifi_up: u64,
    /// Per-radio combined (down + up) bit/s in `RingBuffer::radios` order.
    pub radio_bps: [u64; MAX_RADIOS],
    /// Tracked connections from `nf_conntrack_count` (`u32::MAX` = absent).
    pub conntrack: u32,
    /// Overall CPU usage in basis points `0..=10_000` (`u16::MAX` = absent).
    pub cpu_bp: u16,
    /// Per-core usage in the same units as `cpu_bp`.
    pub core_bp: [u16; MAX_CORES],
    /// Memory in-use share in basis points `0..=10_000` (`u16::MAX` = absent).
    pub mem_bp: u16,
    /// Online devices (Wi-Fi + reachable wired LAN devices).
    pub devices: u16,
    /// Online Wi-Fi stations.
    pub wifi_clients: u16,
}

impl Default for MetricSample {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl MetricSample {
    const EMPTY: Self = Self {
        t: 0,
        wan_down: NONE_U64,
        wan_up: NONE_U64,
        wifi_down: NONE_U64,
        wifi_up: NONE_U64,
        radio_bps: [NONE_U64; MAX_RADIOS],
        conntrack: NONE_U32,
        cpu_bp: NONE_U16,
        core_bp: [NONE_U16; MAX_CORES],
        mem_bp: NONE_U16,
        devices: 0,
        wifi_clients: 0,
    };

    /// Converts this compact sample into its ubus wire representation.
    pub fn to_wire(self, radio_count: usize) -> HomeHistorySample {
        let count = radio_count.min(MAX_RADIOS);
        let radios = self
            .radio_bps
            .get(..count)
            .unwrap_or_default()
            .iter()
            .map(|&v| (v != NONE_U64).then_some(v))
            .collect();
        let share = |bp: u16| (bp != NONE_U16).then(|| f64::from(bp) / 10_000.0);
        let core_count = self
            .core_bp
            .iter()
            .rposition(|&v| v != NONE_U16)
            .map_or(0, |i| i.saturating_add(1));
        HomeHistorySample {
            t: self.t,
            cpu: share(self.cpu_bp),
            cores: self
                .core_bp
                .into_iter()
                .take(core_count)
                .map(share)
                .collect(),
            memory: share(self.mem_bp),
            wan_down: (self.wan_down != NONE_U64).then_some(self.wan_down),
            wan_up: (self.wan_up != NONE_U64).then_some(self.wan_up),
            wifi_down: (self.wifi_down != NONE_U64).then_some(self.wifi_down),
            wifi_up: (self.wifi_up != NONE_U64).then_some(self.wifi_up),
            devices: u32::from(self.devices),
            conntrack: (self.conntrack != NONE_U32).then_some(self.conntrack),
            radios,
        }
    }
}

/// Fixed-capacity circular buffer of [`MetricSample`]s in chronological order.
#[derive(Debug)]
pub struct RingBuffer {
    samples: [MetricSample; CAPACITY],
    head: usize,
    len: usize,
    radios: Vec<String>,
}

impl Default for RingBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl RingBuffer {
    /// Creates an empty ring buffer (~6 KiB).
    pub const fn new() -> Self {
        Self {
            samples: [MetricSample::EMPTY; CAPACITY],
            head: 0,
            len: 0,
            radios: Vec::new(),
        }
    }

    /// Number of stored samples (`0..=CAPACITY`).
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether no samples have been recorded yet.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Current radio phy names matching each sample's `radio_bps` slots.
    pub fn radios(&self) -> &[String] {
        &self.radios
    }

    /// Updates the radio phy list; if the slot mapping changed, clears old
    /// `radio_bps` entries so mismatched slots are never misattributed.
    pub fn set_radios(&mut self, next: &[String]) {
        if self.radios == next {
            return;
        }
        self.radios.clear();
        self.radios.extend(next.iter().take(MAX_RADIOS).cloned());
        for s in &mut self.samples {
            s.radio_bps = [NONE_U64; MAX_RADIOS];
        }
    }

    /// Appends a sample in O(1) time with zero allocations.
    ///
    /// Keeps timestamps strictly increasing: a backwards clock step (e.g. NTP
    /// sync) resets stale samples so [`Self::since`]'s binary search stays
    /// sound; a duplicate second updates the newest slot in place.
    pub fn push(&mut self, sample: MetricSample) {
        if self.len > 0 {
            let last_idx = self.head.wrapping_sub(1) & MASK;
            if let Some(last) = self.samples.get_mut(last_idx) {
                if sample.t < last.t {
                    self.head = 0;
                    self.len = 0;
                } else if sample.t == last.t {
                    *last = sample;
                    return;
                }
            }
        }
        if let Some(slot) = self.samples.get_mut(self.head) {
            *slot = sample;
        }
        self.head = self.head.wrapping_add(1) & MASK;
        if self.len < CAPACITY {
            self.len = self.len.saturating_add(1);
        }
    }

    /// Returns all samples with `t > since` in chronological order in
    /// O(log N + k) time.
    pub fn since(&self, since: i64) -> Vec<MetricSample> {
        if self.len == 0 {
            return Vec::new();
        }
        let (first, second): (&[MetricSample], &[MetricSample]) = if self.len < CAPACITY {
            (self.samples.get(..self.len).unwrap_or_default(), &[])
        } else {
            (
                self.samples.get(self.head..).unwrap_or_default(),
                self.samples.get(..self.head).unwrap_or_default(),
            )
        };
        if since < 0 {
            let mut out = Vec::with_capacity(self.len);
            out.extend_from_slice(first);
            out.extend_from_slice(second);
            return out;
        }
        let threshold = u64::try_from(since).unwrap_or(0);
        let a_start = first.partition_point(|s| s.t <= threshold);
        let a = first.get(a_start..).unwrap_or_default();
        let b = if a_start < first.len() {
            // Everything in `second` is strictly newer than `first`.
            second
        } else {
            let b_start = second.partition_point(|s| s.t <= threshold);
            second.get(b_start..).unwrap_or_default()
        };
        let mut out = Vec::with_capacity(a.len().saturating_add(b.len()));
        out.extend_from_slice(a);
        out.extend_from_slice(b);
        out
    }
}

/// Cumulative CPU jiffies from a `cpu` or `cpuN` line of `/proc/stat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuCounters {
    /// Sum of `user..=steal` (fields 1..=8).
    pub total: u64,
    /// `idle + iowait` (fields 4 + 5).
    pub idle: u64,
}

/// Parses an ASCII unsigned decimal integer from `bytes`.
fn parse_u64_ascii(bytes: &[u8]) -> Option<u64> {
    if bytes.is_empty() {
        return None;
    }
    let mut val = 0_u64;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        val = val
            .saturating_mul(10)
            .saturating_add(u64::from(b.saturating_sub(b'0')));
    }
    Some(val)
}

/// Parses the aggregate `cpu` line from the beginning of `/proc/stat` in O(1)
/// with zero heap allocations.
pub fn parse_proc_stat_cpu(buf: &[u8]) -> Option<CpuCounters> {
    let line = buf.split(|&b| b == b'\n').next()?;
    let rest = line
        .strip_prefix(b"cpu ")
        .or_else(|| line.strip_prefix(b"cpu\t"))?;
    parse_cpu_fields(rest)
}

/// Keep a missing core's slot empty, so its neighbours never change identity.
fn parse_proc_stat_cores(buf: &[u8]) -> [Option<CpuCounters>; MAX_CORES] {
    let mut cores = [None; MAX_CORES];
    for line in buf.split_inclusive(|&b| b == b'\n').skip(1).take(MAX_CORES) {
        // The last line of a bounded read can be incomplete.
        let Some(row) = line
            .strip_suffix(b"\n")
            .and_then(|s| s.strip_prefix(b"cpu"))
        else {
            break;
        };
        let mut parts = row.splitn(2, u8::is_ascii_whitespace);
        if let Some(i) = parts
            .next()
            .and_then(parse_u64_ascii)
            .and_then(|n| usize::try_from(n).ok())
            && let Some(slot) = cores.get_mut(i)
        {
            *slot = parts.next().and_then(parse_cpu_fields);
        }
    }
    cores
}

fn parse_cpu_fields(rest: &[u8]) -> Option<CpuCounters> {
    let mut fields = [0_u64; 8];
    let mut count = 0_usize;
    for tok in rest
        .split(|&b| b == b' ' || b == b'\t')
        .filter(|t| !t.is_empty())
    {
        let Some(slot) = fields.get_mut(count) else {
            break;
        };
        *slot = parse_u64_ascii(tok)?;
        count = count.saturating_add(1);
    }
    if count < 4 {
        return None;
    }
    let total = fields
        .iter()
        .take(count)
        .fold(0_u64, |acc, &v| acc.saturating_add(v));
    let idle = fields
        .get(3)
        .copied()
        .unwrap_or(0)
        .saturating_add(fields.get(4).copied().unwrap_or(0));
    Some(CpuCounters { total, idle })
}

/// Computes CPU utilization in basis points (`0..=10_000`) from two readings.
pub fn compute_cpu_bp(prev: CpuCounters, cur: CpuCounters) -> Option<u16> {
    let total = cur.total.checked_sub(prev.total)?;
    let total_u128 = u128::from(total);
    let idle = cur.idle.saturating_sub(prev.idle).min(total);
    let busy = total.saturating_sub(idle);
    let bp = u128::from(busy)
        .saturating_mul(10_000)
        .saturating_add(total_u128 >> 1)
        .checked_div(total_u128)?;
    Some(u16::try_from(bp.min(10_000)).unwrap_or(10_000))
}

/// Parses `/proc/meminfo` (first ~512 bytes) into memory-in-use basis points
/// (`0..=10_000`), matching the UI's `memoryInUse` formula:
/// `total - (available ?? (free + buffered + cached))`.
pub fn parse_proc_meminfo(buf: &[u8]) -> Option<u16> {
    let mut total: Option<u64> = None;
    let mut free: Option<u64> = None;
    let mut available: Option<u64> = None;
    let mut buffers: Option<u64> = None;
    let mut cached: Option<u64> = None;

    for line in buf.split(|&b| b == b'\n') {
        let Some(colon) = line.iter().position(|&b| b == b':') else {
            continue;
        };
        let key = line.get(..colon).unwrap_or_default();
        let val = line
            .get(colon.saturating_add(1)..)
            .unwrap_or_default()
            .split(|&b| b == b' ' || b == b'\t' || b == b'\r')
            .find(|t| !t.is_empty())
            .and_then(parse_u64_ascii);
        match key {
            b"MemTotal" => total = val,
            b"MemFree" => free = val,
            b"MemAvailable" => available = val,
            b"Buffers" => buffers = val,
            b"Cached" => cached = val,
            _ => {}
        }
        if total.is_some() && available.is_some() {
            break;
        }
    }
    let mem_total = total.filter(|&t| t > 0)?;
    let mem_avail = available.or_else(|| {
        Some(
            free?
                .saturating_add(buffers.unwrap_or(0))
                .saturating_add(cached.unwrap_or(0)),
        )
    })?;
    let used = mem_total.saturating_sub(mem_avail);
    let total_u128 = u128::from(mem_total);
    let bp = u128::from(used)
        .saturating_mul(10_000)
        .saturating_add(total_u128 >> 1)
        .checked_div(total_u128)?;
    Some(u16::try_from(bp.min(10_000)).unwrap_or(10_000))
}

/// Scans `/proc/net/dev` in a single pass with zero heap allocations, invoking
/// `each(iface_bytes, rx_bytes, tx_bytes)` for every interface row.
pub fn scan_proc_net_dev(buf: &[u8], mut each: impl FnMut(&[u8], u64, u64)) {
    for line in buf.split(|&b| b == b'\n').skip(2) {
        let Some(colon) = line.iter().position(|&b| b == b':') else {
            continue;
        };
        let iface = trim_ascii(line.get(..colon).unwrap_or_default());
        if iface.is_empty() {
            continue;
        }
        let rest = line.get(colon.saturating_add(1)..).unwrap_or_default();
        let mut iter = rest
            .split(|&b| b == b' ' || b == b'\t' || b == b'\r')
            .filter(|t| !t.is_empty());
        let Some(rx) = iter.next().and_then(parse_u64_ascii) else {
            continue;
        };
        // Skip rx fields 1..=7 to reach field 8 (tx_bytes).
        let Some(tx) = iter.nth(7).and_then(parse_u64_ascii) else {
            continue;
        };
        each(iface, rx, tx);
    }
}

/// Computes bit/s from two monotonic byte counters over `dt_ms` milliseconds.
pub fn compute_rate_bps(prev: u64, cur: u64, dt_ms: u64) -> Option<u64> {
    if dt_ms == 0 || cur < prev {
        return None;
    }
    let delta = cur.saturating_sub(prev);
    let dt_u128 = u128::from(dt_ms);
    let bps = u128::from(delta)
        .saturating_mul(8_000)
        .saturating_add(dt_u128 >> 1)
        .checked_div(dt_u128)?;
    Some(u64::try_from(bps.min(u128::from(NONE_U64 - 1))).unwrap_or(NONE_U64 - 1))
}

/// Default IPv4 route from `/proc/net/route`: `(iface, gateway)`.
///
/// Picks the active (`RTF_UP = 0x1`) default route (`dest == 0, mask == 0`)
/// with the lowest metric.
pub fn parse_default_route(buf: &[u8]) -> Option<(String, Option<Ipv4Addr>)> {
    let mut best: Option<(u32, &[u8], Option<Ipv4Addr>)> = None;
    for line in buf.split(|&b| b == b'\n').skip(1) {
        let mut cols = line
            .split(|&b| b == b'\t' || b == b' ' || b == b'\r')
            .filter(|t| !t.is_empty());
        let (Some(iface), Some(dest), Some(gw), Some(flags)) =
            (cols.next(), cols.next(), cols.next(), cols.next())
        else {
            continue;
        };
        // cols 4, 5, 6, 7: RefCnt, Use, Metric, Mask
        let (Some(_refcnt), Some(_use_cnt), Some(metric_b), Some(mask)) =
            (cols.next(), cols.next(), cols.next(), cols.next())
        else {
            continue;
        };
        if dest != b"00000000" || mask != b"00000000" {
            continue;
        }
        let flags_val = parse_hex_u32(flags).unwrap_or(0);
        // RTF_UP = 0x0001
        if flags_val & 0x1 == 0 {
            continue;
        }
        let metric = parse_u64_ascii(metric_b)
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(u32::MAX);
        let gateway = parse_hex_u32(gw)
            .filter(|&raw| raw != 0)
            .map(|raw| Ipv4Addr::from(raw.to_ne_bytes()));
        if best.is_none_or(|(m, _, _)| metric < m) {
            best = Some((metric, iface, gateway));
        }
    }
    best.map(|(_, iface, gw)| (String::from_utf8_lossy(iface).into_owned(), gw))
}

/// Parses an integer count from `/proc/sys/net/netfilter/nf_conntrack_count`.
pub fn parse_conntrack_count(buf: &[u8]) -> Option<u32> {
    let val = parse_u64_ascii(trim_ascii(buf))?;
    u32::try_from(val).ok().filter(|&v| v != NONE_U32)
}

const fn trim_ascii(mut b: &[u8]) -> &[u8] {
    while let Some((&first, rest)) = b.split_first() {
        if first.is_ascii_whitespace() {
            b = rest;
        } else {
            break;
        }
    }
    while let Some((&last, rest)) = b.split_last() {
        if last.is_ascii_whitespace() {
            b = rest;
        } else {
            break;
        }
    }
    b
}

fn parse_hex_u32(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() || bytes.len() > 8 {
        return None;
    }
    let mut out = 0_u32;
    for &b in bytes {
        let d = match b {
            b'0'..=b'9' => b.saturating_sub(b'0'),
            b'a'..=b'f' => b.saturating_sub(b'a').saturating_add(10),
            b'A'..=b'F' => b.saturating_sub(b'A').saturating_add(10),
            _ => return None,
        };
        out = out.wrapping_shl(4) | u32::from(d);
    }
    Some(out)
}

fn ipv4_in_subnet(ip: Ipv4Addr, net: Ipv4Addr, prefix: u8) -> bool {
    if prefix == 0 {
        return true;
    }
    let mask = if prefix >= 32 {
        u32::MAX
    } else {
        u32::MAX.wrapping_shl(u32::from(32_u8.saturating_sub(prefix)))
    };
    (u32::from(ip) & mask) == (u32::from(net) & mask)
}

/// Extracts unique reachable neighbour MACs on the inside networks.
///
/// `inside` is the router's address and prefix on each (the LAN, guest
/// networks, subnets); the router's own addresses and the default gateway
/// aren't devices.
pub fn collect_inside_neighbor_macs(
    neighbors: &[Neighbor],
    inside: &[(Ipv4Addr, u8)],
    gateway: Option<Ipv4Addr>,
    out: &mut Vec<[u8; 6]>,
) {
    out.clear();
    for n in neighbors {
        if n.state & NUD_REACHABLE_MASK == 0 {
            continue;
        }
        let Some(IpAddr::V4(ip)) = n.dst else {
            continue;
        };
        if gateway == Some(ip)
            || inside.iter().any(|(own, _)| *own == ip)
            || !inside.iter().any(|(net, p)| ipv4_in_subnet(ip, *net, *p))
        {
            continue;
        }
        let Some(mac_slice) = n.lladdr.as_deref() else {
            continue;
        };
        let Ok(mac) = <[u8; 6]>::try_from(mac_slice) else {
            continue;
        };
        if mac == [0; 6] || out.contains(&mac) {
            continue;
        }
        out.push(mac);
    }
}

/// Reads at most `buf.len()` bytes from `path` under `root` with zero heap
/// allocations.
fn read_prefix<'a>(root: &Root, path: &str, buf: &'a mut [u8]) -> Option<&'a [u8]> {
    let mut file = File::open(root.path(path)).ok()?;
    let n = file.read(buf).ok()?;
    buf.get(..n)
}

/// Reads `path` under `root` into a reusable `Vec<u8>` buffer (zero allocation
/// once warmed up).
#[allow(
    clippy::verbose_file_reads,
    reason = "reuses scratch Vec<u8> across 2-second ticks to avoid heap allocations"
)]
fn read_into(root: &Root, path: &str, buf: &mut Vec<u8>) -> bool {
    buf.clear();
    File::open(root.path(path))
        .and_then(|mut f| f.read_to_end(buf))
        .is_ok()
}

/// Whether the Wi-Fi firmware quiet window is inactive (safe to query nl80211
/// if debugfs is unavailable).
fn wifi_calm(root: &Root, now: u64) -> bool {
    let mut buf = [0_u8; 32];
    let Some(bytes) = read_prefix(root, WIFI_QUIET, &mut buf) else {
        return true;
    };
    let Ok(text) = std::str::from_utf8(bytes) else {
        return true;
    };
    let trimmed = text.trim();
    let Ok(until) = trimmed.parse::<i64>() else {
        return true;
    };
    let now_i = i64::try_from(now).unwrap_or(i64::MAX);
    !(until > now_i && until.saturating_sub(now_i) <= QUIET_MAX_AHEAD)
}

/// Kernel netlink / nl80211 boundary so the sampler runs deterministically in
/// unit tests without Linux sockets.
pub trait KernelSource: Send {
    /// IPv4 neighbour table (`RTM_GETNEIGH`).
    fn ipv4_neighbors(&mut self) -> Vec<Neighbor>;
    /// IPv4 interface addresses (`RTM_GETADDR`).
    fn ipv4_addresses(&mut self) -> Vec<Address>;
    /// Wireless interfaces (`NL80211_CMD_GET_INTERFACE`).
    fn wifi_interfaces(&mut self) -> Vec<IfaceInfo>;
    /// Connected station MACs on `ifindex` (fallback when debugfs is absent).
    fn wifi_station_macs(&mut self, ifindex: u32) -> Vec<[u8; 6]>;
}

/// Live Linux kernel source with one persistent `Nl80211` socket.
#[derive(Debug, Default)]
pub struct SystemKernel {
    nl: Nl80211,
}

impl KernelSource for SystemKernel {
    fn ipv4_neighbors(&mut self) -> Vec<Neighbor> {
        netlink::neighbors(netlink::AF_INET).unwrap_or_default()
    }

    fn ipv4_addresses(&mut self) -> Vec<Address> {
        netlink::addresses(netlink::AF_INET).unwrap_or_default()
    }

    fn wifi_interfaces(&mut self) -> Vec<IfaceInfo> {
        self.nl.interfaces().unwrap_or_default()
    }

    fn wifi_station_macs(&mut self, ifindex: u32) -> Vec<[u8; 6]> {
        self.nl
            .stations(ifindex)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|s| s.mac)
            .collect()
    }
}

#[derive(Debug, Clone)]
struct WifiIface {
    ifname: String,
    ifindex: u32,
    /// Its phy's name (`phy1`), as debugfs has it.
    phy: String,
    /// Slot index in `RingBuffer::radios` (`0..MAX_RADIOS`).
    radio_slot: usize,
    prev_rx: Option<u64>,
    prev_tx: Option<u64>,
}

#[derive(Debug, Default)]
struct Topology {
    wan_dev: Option<String>,
    wan_prev: Option<(u64, u64)>,
    /// The router's address and prefix on each inside network, the LAN's first.
    inside: Vec<(Ipv4Addr, u8)>,
    gateway: Option<Ipv4Addr>,
    wifi: Vec<WifiIface>,
    radios: Vec<String>,
}

/// Stateful 2-second metrics sampler holding reusable buffers and previous
/// counters.
#[derive(Debug)]
pub struct Sampler<K> {
    root: Root,
    kernel: K,
    ring: Arc<Mutex<RingBuffer>>,
    topo: Topology,
    prev_cpu: Option<CpuCounters>,
    prev_cores: [Option<CpuCounters>; MAX_CORES],
    prev_mono_ms: Option<u64>,
    ticks_since_topo: u32,
    ticks_since_neigh: u32,
    ticks_since_nl_sta: u32,
    wan_missing: bool,
    /// Reused scratch buffer for `/proc/net/dev` and `/proc/net/route`.
    scratch: Vec<u8>,
    /// Reused set of online Wi-Fi MACs.
    wifi_macs: HashSet<[u8; 6]>,
    /// Cached fallback Wi-Fi MACs (used only when debugfs is absent).
    nl_wifi_macs: Vec<[u8; 6]>,
    /// Cached reachable LAN neighbour MACs (refreshed every 10 s).
    wired_macs: Vec<[u8; 6]>,
}

impl<K: KernelSource> Sampler<K> {
    /// Creates a new sampler feeding `ring`.
    pub fn new(root: Root, kernel: K, ring: Arc<Mutex<RingBuffer>>) -> Self {
        Self {
            root,
            kernel,
            ring,
            topo: Topology::default(),
            prev_cpu: None,
            prev_cores: [None; MAX_CORES],
            prev_mono_ms: None,
            // Force topology & neighbour discovery on the first tick.
            ticks_since_topo: TOPO_REFRESH_TICKS,
            ticks_since_neigh: NEIGHBOR_REFRESH_TICKS,
            ticks_since_nl_sta: NEIGHBOR_REFRESH_TICKS,
            wan_missing: false,
            scratch: Vec::with_capacity(4096),
            wifi_macs: HashSet::with_capacity(32),
            nl_wifi_macs: Vec::new(),
            wired_macs: Vec::new(),
        }
    }

    /// The router's IPv4 address and prefix length on each of `devs`.
    ///
    /// Asked of rtnetlink: the LAN's device, then the guest networks' and
    /// subnets' (the zones that don't masquerade), so wired devices are
    /// counted on all of them.
    fn addresses_on(&mut self, devs: &[String]) -> Vec<(Ipv4Addr, u8)> {
        let ifindexes: Vec<u32> = devs
            .iter()
            .filter_map(|dev| {
                self.root
                    .read_line(format!("/sys/class/net/{dev}/ifindex"))
                    .and_then(|s| s.parse::<u32>().ok())
            })
            .collect();
        self.kernel
            .ipv4_addresses()
            .into_iter()
            .filter(|a| ifindexes.contains(&a.ifindex))
            .filter_map(|a| {
                let raw = a.local.or(a.address)?;
                let octets: [u8; 4] = raw.as_slice().try_into().ok()?;
                Some((Ipv4Addr::from(octets), a.prefixlen))
            })
            .collect()
    }

    fn refresh_topology(&mut self) {
        self.ticks_since_topo = 0;
        self.wan_missing = false;

        // 1. Read UCI network config (lan.device, wan.device)
        let uci = Uci::new(self.root.clone()).load("network").ok().flatten();
        let uci_str = |section: &str, opt: &str| -> Option<String> {
            uci.as_ref().and_then(|p| match p.get(section, opt)? {
                UciValue::Single(s) if !s.is_empty() => Some(s.clone()),
                UciValue::Single(_) | UciValue::List(_) => None,
            })
        };
        let lan_dev = uci_str("lan", "device").unwrap_or_else(|| "br-lan".to_owned());
        let uci_wan = uci_str("wan", "device");

        // 2. Default route from /proc/net/route
        let default_route = read_into(&self.root, "/proc/net/route", &mut self.scratch)
            .then(|| parse_default_route(&self.scratch))
            .flatten();

        let (next_wan, gateway) = match default_route {
            Some((iface, _gw)) if iface != lan_dev => (Some(iface), None),
            Some((_, gw)) => (None, gw), // AP mode: default route goes via br-lan
            None => {
                // No IPv4 default route (e.g. WAN down or IPv6-only).
                let fallback = if self.root.exists("/sys/class/net/pppoe-wan") {
                    Some("pppoe-wan".to_owned())
                } else {
                    uci_wan.filter(|d| self.root.exists(format!("/sys/class/net/{d}")))
                };
                (fallback, None)
            }
        };

        if self.topo.wan_dev != next_wan {
            self.topo.wan_dev = next_wan;
            self.topo.wan_prev = None;
        }
        self.topo.gateway = gateway;

        // 3. The router's IPv4 address + prefix length on each inside network
        let mut devs = vec![lan_dev];
        let firewall = Uci::new(self.root.clone()).load("firewall").ok().flatten();
        for net in milkflint_sys::zones::inside_networks(firewall.as_ref()) {
            if let Some(dev) = uci_str(&net, "device")
                && !devs.contains(&dev)
            {
                devs.push(dev);
            }
        }
        self.topo.inside = self.addresses_on(&devs);

        // 4. Wi-Fi AP interfaces via nl80211
        let ifaces = self.kernel.wifi_interfaces();
        let mut phys: Vec<u32> = ifaces
            .iter()
            .filter(|i| i.serves_devices())
            .filter_map(|i| i.wiphy)
            .collect();
        phys.sort_unstable();
        phys.dedup();
        phys.truncate(MAX_RADIOS);

        // each phy's name, as debugfs and the Wi-Fi page know it: OpenWrt names
        // the phys back to phy0/phy1 after a driver reload while their index
        // moves on, so `phy{index}` would miss debugfs from then on (and fall
        // back to nl80211 station dumps, which ask the firmware)
        let mut next_radios: Vec<String> = phys.iter().map(|p| format!("phy{p}")).collect();
        for info in &ifaces {
            if let (Some(ifname), Some(wiphy)) = (&info.ifname, info.wiphy)
                && let Some(slot) = phys.iter().position(|&p| p == wiphy)
                && let Some(name) = self
                    .root
                    .read_line(format!("/sys/class/net/{ifname}/phy80211/name"))
                    .filter(|n| !n.is_empty())
                && let Some(entry) = next_radios.get_mut(slot)
            {
                *entry = name;
            }
        }
        if let Ok(mut guard) = self.ring.lock() {
            guard.set_radios(&next_radios);
        }
        self.topo.radios = next_radios;

        // Preserve previous byte counters for unchanged AP interfaces so a
        // topology refresh never causes a missing tick on Wi-Fi charts.
        let mut next_wifi = Vec::new();
        for info in ifaces {
            if !info.serves_devices() {
                continue;
            }
            let (Some(ifname), Some(ifindex), Some(wiphy)) =
                (info.ifname, info.ifindex, info.wiphy)
            else {
                continue;
            };
            let Some(radio_slot) = phys.iter().position(|&p| p == wiphy) else {
                continue;
            };
            let Some(phy) = self.topo.radios.get(radio_slot).cloned() else {
                continue;
            };
            let prev = self.topo.wifi.iter().find(|w| w.ifname == ifname);
            next_wifi.push(WifiIface {
                ifname,
                ifindex,
                phy,
                radio_slot,
                prev_rx: prev.and_then(|p| p.prev_rx),
                prev_tx: prev.and_then(|p| p.prev_tx),
            });
        }
        self.topo.wifi = next_wifi;
    }

    fn collect_wifi_macs(&mut self, now_unix: u64) {
        self.wifi_macs.clear();
        if self.topo.wifi.is_empty() {
            return;
        }
        let mut any_missing_debugfs = false;
        for ap in &self.topo.wifi {
            let dir = format!(
                "/sys/kernel/debug/ieee80211/{}/netdev:{}/stations",
                ap.phy, ap.ifname
            );
            match std::fs::read_dir(self.root.path(&dir)) {
                Ok(entries) => {
                    for entry in entries.flatten() {
                        if let Some(mac) = entry.file_name().to_str().and_then(nl80211::parse_mac) {
                            let _ = self.wifi_macs.insert(mac);
                        }
                    }
                }
                Err(_) => {
                    any_missing_debugfs = true;
                }
            }
        }
        if !any_missing_debugfs {
            return;
        }
        // Fallback when debugfs isn't mounted: throttle nl80211 dumps and
        // respect the logs-keeper's firmware quiet window.
        if self.ticks_since_nl_sta >= NEIGHBOR_REFRESH_TICKS && wifi_calm(&self.root, now_unix) {
            self.ticks_since_nl_sta = 0;
            self.nl_wifi_macs.clear();
            for ap in &self.topo.wifi {
                for mac in self.kernel.wifi_station_macs(ap.ifindex) {
                    if !self.nl_wifi_macs.contains(&mac) {
                        self.nl_wifi_macs.push(mac);
                    }
                }
            }
        } else {
            self.ticks_since_nl_sta = self.ticks_since_nl_sta.saturating_add(1);
        }
        for &mac in &self.nl_wifi_macs {
            let _ = self.wifi_macs.insert(mac);
        }
    }

    fn sample_net_dev(&mut self, dt_ms: u64, sample: &mut MetricSample) {
        if !read_into(&self.root, "/proc/net/dev", &mut self.scratch) {
            return;
        }
        let mut wan_seen = false;
        let mut wifi_down_sum = 0_u64;
        let mut wifi_up_sum = 0_u64;
        let mut wifi_any = false;
        let mut radio_sum = [0_u64; MAX_RADIOS];
        let mut radio_any = [false; MAX_RADIOS];

        let wan_name = self.topo.wan_dev.as_deref();
        let wan_prev = &mut self.topo.wan_prev;
        let wifi_list = &mut self.topo.wifi;

        scan_proc_net_dev(&self.scratch, |iface, rx, tx| {
            if let Some(w) = wan_name
                && iface == w.as_bytes()
            {
                wan_seen = true;
                if let Some((prx, ptx)) = *wan_prev {
                    if let Some(down) = compute_rate_bps(prx, rx, dt_ms) {
                        sample.wan_down = down;
                    }
                    if let Some(up) = compute_rate_bps(ptx, tx, dt_ms) {
                        sample.wan_up = up;
                    }
                }
                *wan_prev = Some((rx, tx));
            }
            for ap in wifi_list.iter_mut() {
                if iface == ap.ifname.as_bytes() {
                    if let (Some(prx), Some(ptx)) = (ap.prev_rx, ap.prev_tx)
                        && let (Some(down), Some(up)) = (
                            compute_rate_bps(ptx, tx, dt_ms),
                            compute_rate_bps(prx, rx, dt_ms),
                        )
                    {
                        wifi_down_sum = wifi_down_sum.saturating_add(down);
                        wifi_up_sum = wifi_up_sum.saturating_add(up);
                        wifi_any = true;
                        if let (Some(rs), Some(ra)) = (
                            radio_sum.get_mut(ap.radio_slot),
                            radio_any.get_mut(ap.radio_slot),
                        ) {
                            *rs = rs.saturating_add(down).saturating_add(up);
                            *ra = true;
                        }
                    }
                    ap.prev_rx = Some(rx);
                    ap.prev_tx = Some(tx);
                }
            }
        });

        if self.topo.wan_dev.is_some() && !wan_seen {
            self.wan_missing = true;
            self.topo.wan_prev = None;
        }
        if wifi_any {
            sample.wifi_down = wifi_down_sum.min(NONE_U64 - 1);
            sample.wifi_up = wifi_up_sum.min(NONE_U64 - 1);
        }
        for (slot, (&any, &sum)) in radio_any.iter().zip(radio_sum.iter()).enumerate() {
            if any && let Some(out) = sample.radio_bps.get_mut(slot) {
                *out = sum.min(NONE_U64 - 1);
            }
        }
    }

    /// Executes one 2-second sampling pass and pushes a sample into the ring.
    pub fn tick(&mut self, now_unix: u64, now_mono_ms: u64) {
        if self.ticks_since_topo >= TOPO_REFRESH_TICKS || self.wan_missing {
            self.refresh_topology();
        } else {
            self.ticks_since_topo = self.ticks_since_topo.saturating_add(1);
        }

        let dt_ms = self
            .prev_mono_ms
            .and_then(|p| now_mono_ms.checked_sub(p))
            .unwrap_or(0);
        self.prev_mono_ms = Some(now_mono_ms);

        let mut sample = MetricSample {
            t: now_unix,
            ..MetricSample::default()
        };

        // 1. CPU: one read covers the aggregate and all four cores.
        let mut stat_buf = [0_u8; 1024];
        let stat = read_prefix(&self.root, "/proc/stat", &mut stat_buf).unwrap_or_default();
        let cpu = parse_proc_stat_cpu(stat);
        let cores = parse_proc_stat_cores(stat);
        let usage = |prev: Option<CpuCounters>, cur| {
            prev.zip(cur)
                .and_then(|(a, b)| compute_cpu_bp(a, b))
                .unwrap_or(NONE_U16)
        };
        sample.cpu_bp = usage(self.prev_cpu, cpu);
        for ((bp, prev), cur) in sample.core_bp.iter_mut().zip(self.prev_cores).zip(cores) {
            *bp = usage(prev, cur);
        }
        self.prev_cpu = cpu;
        self.prev_cores = cores;

        // 2. Memory (/proc/meminfo, first 512 B on stack)
        let mut mem_buf = [0_u8; 512];
        if let Some(bp) =
            read_prefix(&self.root, "/proc/meminfo", &mut mem_buf).and_then(parse_proc_meminfo)
        {
            sample.mem_bp = bp;
        }

        // 3. WAN & Wi-Fi traffic (/proc/net/dev, single pass over reused buffer)
        self.sample_net_dev(dt_ms, &mut sample);

        // 4. Tracked connections (/proc/sys/net/netfilter/nf_conntrack_count)
        let mut ct_buf = [0_u8; 32];
        if let Some(ct) = read_prefix(
            &self.root,
            "/proc/sys/net/netfilter/nf_conntrack_count",
            &mut ct_buf,
        )
        .and_then(parse_conntrack_count)
        {
            sample.conntrack = ct;
        }

        // 5. Online devices: Wi-Fi stations (every 2 s) + wired neighbours (every 10 s)
        self.collect_wifi_macs(now_unix);
        if self.ticks_since_neigh >= NEIGHBOR_REFRESH_TICKS {
            self.ticks_since_neigh = 0;
            if self.topo.inside.is_empty() {
                self.wired_macs.clear();
            } else {
                let neigh = self.kernel.ipv4_neighbors();
                collect_inside_neighbor_macs(
                    &neigh,
                    &self.topo.inside,
                    self.topo.gateway,
                    &mut self.wired_macs,
                );
            }
        } else {
            self.ticks_since_neigh = self.ticks_since_neigh.saturating_add(1);
        }

        let wifi_count = self.wifi_macs.len();
        let wired_count = self
            .wired_macs
            .iter()
            .filter(|m| !self.wifi_macs.contains(*m))
            .count();
        sample.wifi_clients = u16::try_from(wifi_count).unwrap_or(u16::MAX);
        sample.devices = u16::try_from(wifi_count.saturating_add(wired_count)).unwrap_or(u16::MAX);

        if let Ok(mut guard) = self.ring.lock() {
            guard.push(sample);
        }
    }
}

/// Runs the 2-second sampling loop until the runtime shuts down.
pub async fn run_loop<C: Clock>(root: Root, clock: Arc<C>, ring: Arc<Mutex<RingBuffer>>) {
    let mut sampler = Sampler::new(root, SystemKernel::default(), ring);
    let period = Duration::from_secs(INTERVAL_SECS);
    loop {
        let started = clock.monotonic();
        let now_unix = clock.unix_secs();
        let mono_ms = u64::try_from(started.as_millis()).unwrap_or(u64::MAX);
        sampler.tick(now_unix, mono_ms);
        let elapsed = clock.monotonic().saturating_sub(started);
        tokio::time::sleep(period.saturating_sub(elapsed)).await;
    }
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::float_cmp,
    reason = "tests"
)]
mod tests {
    use super::*;

    #[derive(Debug, Default)]
    struct FakeKernel {
        neighbors: Vec<Neighbor>,
        addresses: Vec<Address>,
        ifaces: Vec<IfaceInfo>,
        stations: Vec<(u32, Vec<[u8; 6]>)>,
    }

    impl KernelSource for FakeKernel {
        fn ipv4_neighbors(&mut self) -> Vec<Neighbor> {
            self.neighbors.clone()
        }
        fn ipv4_addresses(&mut self) -> Vec<Address> {
            self.addresses.clone()
        }
        fn wifi_interfaces(&mut self) -> Vec<IfaceInfo> {
            self.ifaces.clone()
        }
        fn wifi_station_macs(&mut self, ifindex: u32) -> Vec<[u8; 6]> {
            self.stations
                .iter()
                .find(|(idx, _)| *idx == ifindex)
                .map_or_default(|(_, macs)| macs.clone())
        }
    }

    #[test]
    fn ring_buffer_o1_wraparound_and_binary_search_since() {
        let mut ring = RingBuffer::new();
        assert!(ring.is_empty());
        assert_eq!(ring.since(0), Vec::<MetricSample>::new());

        for i in 0_u64..100 {
            ring.push(MetricSample {
                t: 1000 + i * 2,
                devices: u16::try_from(i).unwrap_or(0),
                ..MetricSample::default()
            });
        }
        assert_eq!(ring.len(), CAPACITY);
        let all = ring.since(0);
        assert_eq!(all.len(), CAPACITY);
        assert_eq!(all.first().map(|s| s.t), Some(1000 + 36 * 2));
        assert_eq!(all.last().map(|s| s.t), Some(1000 + 99 * 2));

        // Query mid-ring across wrap boundary
        let newer = ring.since(1000 + 90 * 2);
        assert_eq!(newer.len(), 9);
        assert_eq!(newer.first().map(|s| s.t), Some(1000 + 91 * 2));
        assert_eq!(newer.last().map(|s| s.t), Some(1000 + 99 * 2));

        // Query past end
        assert_eq!(ring.since(1000 + 99 * 2), Vec::<MetricSample>::new());

        // Duplicate second overwrites in place
        ring.push(MetricSample {
            t: 1000 + 99 * 2,
            devices: 777,
            ..MetricSample::default()
        });
        assert_eq!(
            ring.since(1000 + 98 * 2).first().map(|s| s.devices),
            Some(777)
        );

        // Backwards clock step resets cleanly so monotonicity holds
        ring.push(MetricSample {
            t: 500,
            devices: 3,
            ..MetricSample::default()
        });
        assert_eq!(ring.len(), 1);
        assert_eq!(ring.since(0).first().map(|s| s.t), Some(500));
    }

    #[test]
    fn core_slots_survive_a_missing_cpu_and_a_truncated_read() {
        let stat = b"cpu 1 0 0 3\ncpu0 2 0 0 6\ncpu2 4 0 0 8\ncpu3 1 2 3 4";
        assert_eq!(
            parse_proc_stat_cores(stat),
            [
                Some(CpuCounters { total: 8, idle: 6 }),
                None,
                Some(CpuCounters { total: 12, idle: 8 }),
                None,
            ]
        );
    }

    #[test]
    fn parses_proc_stat_meminfo_netdev_route_and_conntrack() {
        let stat = b"cpu  100 10 40 800 50 0 0 0 0 0\ncpu0 50 5 20 400 25 0 0 0 0 0\n";
        let c1 = parse_proc_stat_cpu(stat).unwrap();
        assert_eq!(c1.total, 1000);
        assert_eq!(c1.idle, 850);
        let c2 = CpuCounters {
            total: 1200,
            idle: 950,
        };
        // busy = 100 / 200 = 50.00% = 5000 bp
        assert_eq!(compute_cpu_bp(c1, c2), Some(5000));

        let mem = b"MemTotal:        1000000 kB\nMemFree:          150000 kB\nMemAvailable:     700000 kB\nBuffers:           50000 kB\nCached:           500000 kB\n";
        // used = 300000 / 1000000 = 30.00% = 3000 bp
        assert_eq!(parse_proc_meminfo(mem), Some(3000));

        let netdev = b"Inter-|   Receive                                                |  Transmit\n face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n  eth1: 1000000    100    0    0    0     0          0         0   250000     50    0    0    0     0       0          0\nphy1-ap0:  50000     10    0    0    0     0          0         0   800000     80    0    0    0     0       0          0\n";
        let mut seen = Vec::new();
        scan_proc_net_dev(netdev, |name, rx, tx| {
            seen.push((String::from_utf8_lossy(name).into_owned(), rx, tx));
        });
        assert_eq!(
            seen,
            vec![
                ("eth1".to_owned(), 1_000_000, 250_000),
                ("phy1-ap0".to_owned(), 50_000, 800_000),
            ]
        );
        // 100_000 bytes in 2000 ms = 400_000 bit/s
        assert_eq!(compute_rate_bps(1_000_000, 1_100_000, 2000), Some(400_000));
        // Counter reset
        assert_eq!(compute_rate_bps(500, 100, 2000), None);

        // 192.168.1.1 in little-endian hex = 0101A8C0
        let gw_hex = format!("{:08X}", u32::from_ne_bytes([192, 168, 1, 1]));
        let route = format!(
            "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\n\
             eth1\t00000000\t{gw_hex}\t0003\t0\t0\t10\t00000000\t0\t0\t0\n\
             br-lan\t0001A8C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\n"
        );
        let (iface, gw) = parse_default_route(route.as_bytes()).unwrap();
        assert_eq!(iface, "eth1");
        assert_eq!(gw, Some(Ipv4Addr::new(192, 168, 1, 1)));

        assert_eq!(parse_conntrack_count(b"412\n"), Some(412));
    }

    fn fake_router_kernel() -> FakeKernel {
        FakeKernel {
            addresses: vec![Address {
                family: netlink::AF_INET,
                prefixlen: 24,
                ifindex: 5,
                address: Some(vec![192, 168, 1, 1]),
                local: Some(vec![192, 168, 1, 1]),
            }],
            neighbors: vec![
                // Wired device on LAN
                Neighbor {
                    family: netlink::AF_INET,
                    ifindex: 5,
                    state: 0x02, // NUD_REACHABLE
                    dst: Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20))),
                    lladdr: Some(vec![0x11, 0x22, 0x33, 0x44, 0x55, 0x66]),
                    confirmed: None,
                },
                // Same MAC as Wi-Fi station: must not be double-counted
                Neighbor {
                    family: netlink::AF_INET,
                    ifindex: 5,
                    state: 0x02,
                    dst: Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 21))),
                    lladdr: Some(vec![0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01]),
                    confirmed: None,
                },
            ],
            ifaces: vec![IfaceInfo {
                ifindex: Some(9),
                ifname: Some("phy1-ap0".to_owned()),
                iftype: Some(nl80211::IFTYPE_AP),
                wiphy: Some(1),
                ..IfaceInfo::default()
            }],
            stations: Vec::new(),
        }
    }

    #[test]
    fn sampler_finds_a_renamed_phy_in_debugfs_without_asking_nl80211() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path("/proc/sys/net/netfilter")).unwrap();
        std::fs::create_dir_all(root.path("/proc/net")).unwrap();
        std::fs::create_dir_all(root.path("/sys/class/net/br-lan")).unwrap();
        std::fs::write(root.path("/sys/class/net/br-lan/ifindex"), "5\n").unwrap();
        // after a driver reload: the phy's index is 4, and OpenWrt has named it phy1 again
        std::fs::create_dir_all(root.path("/sys/class/net/phy1-ap0/phy80211")).unwrap();
        std::fs::write(root.path("/sys/class/net/phy1-ap0/phy80211/name"), "phy1\n").unwrap();
        std::fs::create_dir_all(
            root.path(
                "/sys/kernel/debug/ieee80211/phy1/netdev:phy1-ap0/stations/aa:bb:cc:dd:ee:01",
            ),
        )
        .unwrap();
        let mut kernel = fake_router_kernel();
        if let Some(ap) = kernel.ifaces.first_mut() {
            ap.wiphy = Some(4);
        }
        // what an nl80211 station dump (a firmware query) would answer: never asked
        kernel.stations = vec![(9, vec![[0x02, 0, 0, 0, 0, 0x99]])];
        let ring = Arc::new(Mutex::new(RingBuffer::new()));
        let mut runner = Sampler::new(root, kernel, Arc::clone(&ring));
        for i in 0..12_u64 {
            runner.tick(1_700_000_000 + i * 2, 10_000 + i * 2_000);
        }
        let (radios, recorded) = {
            let guard = ring.lock().unwrap();
            (guard.radios().to_vec(), guard.since(0))
        };
        assert_eq!(radios, vec!["phy1".to_owned()]);
        let last = recorded.last().unwrap().to_wire(1);
        // the station debugfs lists and the wired neighbour (the other neighbour is that station)
        assert_eq!(last.devices, 2);
    }

    #[test]
    fn wired_devices_on_a_subnet_count_as_online_too() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path("/proc/net")).unwrap();
        std::fs::create_dir_all(root.path("/etc/config")).unwrap();
        for (dev, ifindex) in [("br-lan", "5\n"), ("br-net1", "7\n")] {
            std::fs::create_dir_all(root.path(format!("/sys/class/net/{dev}"))).unwrap();
            std::fs::write(root.path(format!("/sys/class/net/{dev}/ifindex")), ifindex).unwrap();
        }
        std::fs::write(
            root.path("/etc/config/network"),
            "config interface 'lan'\n\toption device 'br-lan'\n\
             config interface 'net1'\n\toption device 'br-net1'\n\
             config interface 'wan'\n\toption device 'eth1'\n",
        )
        .unwrap();
        std::fs::write(
            root.path("/etc/config/firewall"),
            "config zone\n\toption name 'lan'\n\tlist network 'lan'\n\
             config zone\n\toption name 'net1'\n\tlist network 'net1'\n\
             config zone\n\toption name 'wan'\n\tlist network 'wan'\n\toption masq '1'\n",
        )
        .unwrap();
        let neighbor = |ifindex: i32, ip: [u8; 4], last: u8| Neighbor {
            family: netlink::AF_INET,
            ifindex,
            state: 0x02,
            dst: Some(IpAddr::V4(Ipv4Addr::from(ip))),
            lladdr: Some(vec![0x02, 0, 0, 0, 0, last]),
            confirmed: None,
        };
        let address = |ifindex: u32, ip: [u8; 4]| Address {
            family: netlink::AF_INET,
            prefixlen: 24,
            ifindex,
            address: Some(ip.to_vec()),
            local: Some(ip.to_vec()),
        };
        let kernel = FakeKernel {
            addresses: vec![address(5, [192, 168, 1, 1]), address(7, [192, 168, 30, 1])],
            neighbors: vec![
                neighbor(5, [192, 168, 1, 20], 1),
                // a camera plugged into a port of the subnet's
                neighbor(7, [192, 168, 30, 9], 2),
                // the internet side's router, and the router's own address on the subnet: neither is a device
                neighbor(3, [10, 0, 0, 1], 3),
                neighbor(7, [192, 168, 30, 1], 4),
            ],
            ifaces: Vec::new(),
            stations: Vec::new(),
        };
        let ring = Arc::new(Mutex::new(RingBuffer::new()));
        let mut runner = Sampler::new(root, kernel, Arc::clone(&ring));
        for i in 0..12_u64 {
            runner.tick(1_700_000_000 + i * 2, 10_000 + i * 2_000);
        }
        let last = ring.lock().unwrap().since(0).last().unwrap().to_wire(0);
        assert_eq!(last.devices, 2);
    }

    #[test]
    fn sampler_records_wan_wifi_cpu_memory_devices_and_conntrack() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path("/proc/sys/net/netfilter")).unwrap();
        std::fs::create_dir_all(root.path("/proc/net")).unwrap();
        std::fs::create_dir_all(root.path("/sys/class/net/br-lan")).unwrap();
        std::fs::create_dir_all(
            root.path(
                "/sys/kernel/debug/ieee80211/phy1/netdev:phy1-ap0/stations/aa:bb:cc:dd:ee:01",
            ),
        )
        .unwrap();
        std::fs::create_dir_all(
            root.path(
                "/sys/kernel/debug/ieee80211/phy1/netdev:phy1-ap0/stations/aa:bb:cc:dd:ee:02",
            ),
        )
        .unwrap();

        std::fs::write(root.path("/sys/class/net/br-lan/ifindex"), "5\n").unwrap();
        std::fs::write(
            root.path("/proc/net/route"),
            "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\n\
             eth1\t00000000\t0100000A\t0003\t0\t0\t0\t00000000\t0\t0\t0\n",
        )
        .unwrap();
        std::fs::write(
            root.path("/proc/stat"),
            "cpu  100 0 0 900 0 0 0 0 0 0\n\
             cpu0 25 0 0 225 0 0 0 0 0 0\n\
             cpu1 25 0 0 225 0 0 0 0 0 0\n\
             cpu2 25 0 0 225 0 0 0 0 0 0\n\
             cpu3 25 0 0 225 0 0 0 0 0 0\n",
        )
        .unwrap();
        std::fs::write(
            root.path("/proc/meminfo"),
            "MemTotal:        1000000 kB\nMemFree:          150000 kB\nMemAvailable:     600000 kB\n",
        )
        .unwrap();
        std::fs::write(
            root.path("/proc/net/dev"),
            "Inter-|\n face |\n\
             eth1: 10000 0 0 0 0 0 0 0 5000 0 0 0 0 0 0 0\n\
             phy1-ap0: 2000 0 0 0 0 0 0 0 8000 0 0 0 0 0 0 0\n",
        )
        .unwrap();
        std::fs::write(
            root.path("/proc/sys/net/netfilter/nf_conntrack_count"),
            "128\n",
        )
        .unwrap();

        let ring = Arc::new(Mutex::new(RingBuffer::new()));
        let mut runner = Sampler::new(root.clone(), fake_router_kernel(), Arc::clone(&ring));

        // Tick 1: baseline counters
        runner.tick(1_700_000_000, 10_000);

        // Advance counters by 2 s
        std::fs::write(
            root.path("/proc/stat"),
            "cpu  125 0 0 975 0 0 0 0 0 0\n\
             cpu0 25 0 0 250 0 0 0 0 0 0\n\
             cpu1 30 0 0 245 0 0 0 0 0 0\n\
             cpu2 33 0 0 242 0 0 0 0 0 0\n\
             cpu3 37 0 0 238 0 0 0 0 0 0\n",
        )
        .unwrap();
        std::fs::write(
            root.path("/proc/net/dev"),
            "Inter-|\n face |\n\
             eth1: 110000 0 0 0 0 0 0 0 35000 0 0 0 0 0 0 0\n\
             phy1-ap0: 12000 0 0 0 0 0 0 0 63000 0 0 0 0 0 0 0\n",
        )
        .unwrap();
        std::fs::write(
            root.path("/proc/sys/net/netfilter/nf_conntrack_count"),
            "140\n",
        )
        .unwrap();

        // Tick 2: deltas computed
        runner.tick(1_700_000_002, 12_000);

        let (radios, recorded) = {
            let guard = ring.lock().unwrap();
            (guard.radios().to_vec(), guard.since(0))
        };
        assert_eq!(radios, vec!["phy1".to_owned()]);
        assert_eq!(recorded.len(), 2);

        assert_eq!(
            recorded[0].to_wire(radios.len()).cores,
            Vec::<Option<f64>>::new()
        );
        let s2 = recorded[1].to_wire(radios.len());
        assert_eq!(s2.t, 1_700_000_002);
        assert_eq!(s2.cpu, Some(0.25));
        assert_eq!(s2.cores, vec![Some(0.0), Some(0.2), Some(0.32), Some(0.48)]);
        assert_eq!(s2.memory, Some(0.4));
        assert_eq!(s2.wan_down, Some(400_000));
        assert_eq!(s2.wan_up, Some(120_000));
        assert_eq!(s2.wifi_down, Some(220_000));
        assert_eq!(s2.wifi_up, Some(40_000));
        assert_eq!(s2.radios, vec![Some(260_000)]);
        assert_eq!(s2.devices, 3);
        assert_eq!(s2.conntrack, Some(140));
    }
}
