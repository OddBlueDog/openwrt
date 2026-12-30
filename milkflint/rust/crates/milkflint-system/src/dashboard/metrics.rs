//! Low-overhead in-RAM ring buffer and 2-second metrics sampler for Home's
//! persistent graphs (Internet, Wi-Fi, Devices, Throughput, CPU, Connections,
//! and per-radio Wi-Fi bands).
//!
//! Designed for embedded routers:
//! - A ring of the last 64 samples (~6 KiB, `since` by binary search).
//! - Direct `/proc` reads into stack or reused buffers, zero subprocesses, and
//!   zero Wi-Fi firmware queries (reads mac80211's `debugfs` station list when
//!   available, falling back to quiet-aware throttled `nl80211` otherwise).

use std::collections::{HashSet, VecDeque};
use std::fs::File;
use std::io::Read as _;
use std::net::{IpAddr, Ipv4Addr};
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use milkflint_core::lock;
use milkflint_sys::netlink::{self, Address, Neighbor};
use milkflint_sys::nl80211::{self, IfaceInfo, Nl80211};
use milkflint_sys::uci::Uci;
use milkflint_sys::{Host, Root, Runner, wifi_quiet};

use super::wire::HomeHistorySample;

/// Seconds between recorded samples (matches the UI's `POLL_MS = 2000`).
pub const INTERVAL_SECS: u64 = 2;

/// Samples kept.
///
/// 64 samples at 2 s = 128 s, giving a small cushion past the 2-minute (60
/// sample) window every Home graph displays so the left edge never gaps on
/// slight poll jitter.
pub const CAPACITY: usize = 64;

/// Maximum Wi-Fi radios tracked for per-band sparklines.
pub const MAX_RADIOS: usize = 4;

/// The Flint 2's four cores, indexed by their `cpuN` suffix in `/proc/stat`.
pub const MAX_CORES: usize = 4;

/// Ticks between wired neighbour table refreshes (5 * 2 s = 10 s).
const NEIGHBOR_REFRESH_TICKS: u32 = 5;

/// Ticks between topology refreshes (15 * 2 s = 30 s).
const TOPO_REFRESH_TICKS: u32 = 15;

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

/// The last [`CAPACITY`] samples, oldest first.
#[derive(Debug, Default)]
pub struct RingBuffer {
    samples: VecDeque<MetricSample>,
    radios: Vec<String>,
}

impl RingBuffer {
    /// Current radio phy names matching each sample's `radio_bps` slots.
    pub fn radios(&self) -> &[String] {
        &self.radios
    }

    /// Updates the radio phy list (at most [`MAX_RADIOS`]); if the slot
    /// mapping changed, clears old `radio_bps` entries so mismatched slots
    /// are never misattributed.
    pub fn set_radios(&mut self, next: &[String]) {
        if self.radios == next {
            return;
        }
        next.clone_into(&mut self.radios);
        for s in &mut self.samples {
            s.radio_bps = [NONE_U64; MAX_RADIOS];
        }
    }

    /// Appends a sample; the oldest makes room for it.
    ///
    /// Keeps timestamps strictly increasing: a backwards clock step (e.g. NTP
    /// sync) resets stale samples so [`Self::since`]'s binary search stays
    /// sound; a duplicate second updates the newest slot in place.
    pub fn push(&mut self, sample: MetricSample) {
        if let Some(last) = self.samples.back_mut() {
            if sample.t == last.t {
                *last = sample;
                return;
            }
            if sample.t < last.t {
                self.samples.clear();
            }
        }
        if self.samples.len() == CAPACITY {
            let _: Option<MetricSample> = self.samples.pop_front();
        }
        self.samples.push_back(sample);
    }

    /// All samples with `t > since`, oldest first; all there are for a
    /// `since` below 0.
    pub fn since(&self, since: i64) -> Vec<MetricSample> {
        let old = |s: &MetricSample| u64::try_from(since).is_ok_and(|since| s.t <= since);
        let from = self.samples.partition_point(old);
        self.samples.iter().skip(from).copied().collect()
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

/// A decimal number as the kernel writes one.
fn number<T: FromStr>(bytes: &[u8]) -> Option<T> {
    std::str::from_utf8(bytes).ok()?.parse().ok()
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
        if let Some(i) = parts.next().and_then(number::<usize>)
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
        *slot = number(tok)?;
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
/// (`0..=10_000`), as the UI's `memoryInUse`: `total - available`.
pub fn parse_proc_meminfo(buf: &[u8]) -> Option<u16> {
    let kib = |name: &[u8]| -> Option<u64> {
        buf.split(|&b| b == b'\n')
            .find_map(|line| line.strip_prefix(name))?
            .split(u8::is_ascii_whitespace)
            .find(|word| !word.is_empty())
            .and_then(number)
    };
    let mem_total = kib(b"MemTotal:").filter(|&t| t > 0)?;
    let mem_avail = kib(b"MemAvailable:")?;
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
        let iface = line.get(..colon).unwrap_or_default().trim_ascii();
        if iface.is_empty() {
            continue;
        }
        let rest = line.get(colon.saturating_add(1)..).unwrap_or_default();
        let mut iter = rest
            .split(|&b| b == b' ' || b == b'\t' || b == b'\r')
            .filter(|t| !t.is_empty());
        let Some(rx) = iter.next().and_then(number) else {
            continue;
        };
        // Skip rx fields 1..=7 to reach field 8 (tx_bytes).
        let Some(tx) = iter.nth(7).and_then(number) else {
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

/// Adds a rate to a sum that may have none yet.
fn add(sum: &mut u64, bps: u64) {
    let so_far = if *sum == NONE_U64 { 0 } else { *sum };
    *sum = so_far.saturating_add(bps).min(NONE_U64 - 1);
}

/// Default IPv4 route from `/proc/net/route`: `(iface, gateway)`.
///
/// Picks the active (`RTF_UP = 0x1`) default route (`dest == 0, mask == 0`)
/// with the lowest metric.
pub fn parse_default_route(buf: &[u8]) -> Option<(String, Option<Ipv4Addr>)> {
    let routes = buf.split(|&b| b == b'\n').skip(1).filter_map(|line| {
        let cols: Vec<&[u8]> = line
            .split(u8::is_ascii_whitespace)
            .filter(|t| !t.is_empty())
            .collect();
        // Iface, Destination, Gateway, Flags, RefCnt, Use, Metric, Mask
        let [iface, dest, gw, flags, _, _, metric, mask, ..] = cols[..] else {
            return None;
        };
        let up = hex(flags).is_some_and(|flags| flags & 0x1 != 0);
        let default = hex(dest) == Some(0) && hex(mask) == Some(0);
        let gateway = hex(gw)
            .filter(|&raw| raw != 0)
            .map(|raw| Ipv4Addr::from(raw.to_ne_bytes()));
        (up && default).then(|| (number(metric).unwrap_or(u32::MAX), iface, gateway))
    });
    // the first of the lowest
    let (_, iface, gateway) = routes.min_by_key(|(metric, ..)| *metric)?;
    Some((String::from_utf8_lossy(iface).into_owned(), gateway))
}

/// A number in hexadecimal, as `/proc/net/route` has them.
fn hex(bytes: &[u8]) -> Option<u32> {
    u32::from_str_radix(std::str::from_utf8(bytes).ok()?, 16).ok()
}

/// Parses an integer count from `/proc/sys/net/netfilter/nf_conntrack_count`.
pub fn parse_conntrack_count(buf: &[u8]) -> Option<u32> {
    number(buf.trim_ascii()).filter(|&v| v != NONE_U32)
}

fn ipv4_in_subnet(ip: Ipv4Addr, net: Ipv4Addr, prefix: u8) -> bool {
    let host_bits = 32_u32.saturating_sub(u32::from(prefix));
    let mask = u32::MAX.checked_shl(host_bits).unwrap_or(0);
    (u32::from(ip) & mask) == (u32::from(net) & mask)
}

/// Extracts unique reachable neighbour MACs on the inside networks.
///
/// `inside` is the router's address and prefix on each (the LAN, guest
/// networks, subnets); the router's own addresses and the default gateway
/// aren't devices. One heard on an access point is there while it's among the
/// stations, counted apart; behind a mesh node or a 4-address client it never is.
fn collect_inside_neighbor_macs(
    heard: &milkflint_sys::bridge::Learned,
    aps: &[WifiIface],
    neighbors: &[Neighbor],
    inside: &[(Ipv4Addr, u8)],
    gateway: Option<Ipv4Addr>,
    out: &mut Vec<[u8; 6]>,
) {
    out.clear();
    for n in neighbors {
        if !milkflint_sys::bridge::online(n, heard)
            || milkflint_sys::bridge::source(n, heard)
                .is_some_and(|h| !h.relayed && aps.iter().any(|ap| ap.ifname == h.port))
        {
            continue;
        }
        let (Some(IpAddr::V4(ip)), Some(Ok(mac))) =
            (n.dst, n.lladdr.as_deref().map(<[u8; 6]>::try_from))
        else {
            continue;
        };
        let routers = gateway == Some(ip) || inside.iter().any(|(own, _)| *own == ip);
        let here = inside.iter().any(|(net, p)| ipv4_in_subnet(ip, *net, *p));
        if here && !routers && mac != [0; 6] && !out.contains(&mac) {
            out.push(mac);
        }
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
    /// Its bytes received and sent at the last tick.
    prev: Option<(u64, u64)>,
}

#[derive(Debug, Default)]
struct Topology {
    wan_dev: Option<String>,
    wan_prev: Option<(u64, u64)>,
    /// The router's address and prefix on each inside network, the LAN's first.
    inside: Vec<(Ipv4Addr, u8)>,
    gateway: Option<Ipv4Addr>,
    wifi: Vec<WifiIface>,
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

/// Resolve the active Multi-WAN IPv4 uplink's Linux netdev from `/etc/config/mwan3`
/// and `/var/run/mwan3/iface_state/*` so soft failover (where the dead primary
/// keeps the lowest-metric default route in the `main` table) still measures
/// live WAN throughput on the active online backup link.
fn mwan3_active_wan_dev(
    root: &Root,
    network: Option<&milkflint_sys::uci::Package>,
    lan_dev: &str,
) -> Option<String> {
    let mwan3 = Uci::new(root.clone()).load("mwan3").ok().flatten()?;
    if mwan3.get_str("globals", "enabled") == Some("0") {
        return None;
    }
    let globals_on = mwan3.get_str("globals", "enabled") == Some("1");
    let ifaces: Vec<(usize, &str)> = mwan3
        .of_type("interface")
        .filter(|(_, s)| s.get_str("enabled") == Some("1") && s.get_str("family") != Some("ipv6"))
        .map(|(idx, s)| (idx, s.name.as_str()))
        .collect();
    if ifaces.len() < 2 || (!globals_on && mwan3.section("globals").is_none()) {
        return None;
    }

    // Prefer members referenced by the managed IPv4 default policy (`mf_ipv4`);
    // fall back to all member sections for custom LuCI mwan3 configs.
    let policy_members = milkflint_sys::uci::values(mwan3.get("mf_ipv4", "use_member"));
    let use_policy_filter = !policy_members.is_empty();
    let metric = |iface: &str| {
        mwan3
            .of_type("member")
            .map(|(_, m)| m)
            .filter(|m| !use_policy_filter || policy_members.contains(&m.name))
            .filter(|m| m.get_str("interface") == Some(iface))
            .map(|m| {
                m.get_str("metric")
                    .and_then(|v| v.parse::<u32>().ok())
                    .filter(|&n| n > 0)
                    .unwrap_or(1)
            })
            .min()
            .unwrap_or(u32::MAX)
    };
    // the lowest metric first, then as they're listed
    let mut ordered: Vec<(u32, usize, &str)> = ifaces
        .into_iter()
        .map(|(idx, name)| (metric(name), idx, name))
        .collect();
    ordered.sort_unstable();

    ordered
        .into_iter()
        .filter(|(_, _, name)| {
            let state = root.read_line(format!("/var/run/mwan3/iface_state/{name}"));
            state.as_deref() == Some("online")
        })
        .find_map(|(_, _, name)| resolve_mwan3_netdev(root, network, name, lan_dev))
}

fn resolve_mwan3_netdev(
    root: &Root,
    network: Option<&milkflint_sys::uci::Package>,
    iface: &str,
    lan_dev: &str,
) -> Option<String> {
    let base = iface.strip_suffix("_4").unwrap_or(iface);
    if let Some(pkg) = network
        && pkg.get_str(base, "proto") == Some("pppoe")
        && let Some(name) = pkg.get_str(base, "pppname")
        && !matches!(name, "" | "." | "..")
        && !name.contains('/')
        && name != lan_dev
        && root.exists(format!("/sys/class/net/{name}"))
    {
        return Some(name.to_owned());
    }
    for cand in [format!("pppoe-{iface}"), format!("pppoe-{base}")] {
        if cand != lan_dev && root.exists(format!("/sys/class/net/{cand}")) {
            return Some(cand);
        }
    }
    let dev = network
        .and_then(|pkg| {
            pkg.get_str(iface, "device")
                .or_else(|| pkg.get_str(base, "device"))
        })
        .filter(|d| !d.is_empty() && *d != lan_dev)?;
    // a QMI or MBIM modem's is its control device; its network device beside it
    if let Some(modem) = dev.strip_prefix("/dev/") {
        return root
            .list(format!("/sys/class/usbmisc/{modem}/device/net"))
            .into_iter()
            .next();
    }
    root.exists(format!("/sys/class/net/{dev}"))
        .then(|| dev.to_owned())
}

fn select_wan_dev(
    root: &Root,
    network: Option<&milkflint_sys::uci::Package>,
    lan_dev: &str,
    uci_wan: Option<String>,
    default_route: Option<(String, Option<Ipv4Addr>)>,
) -> (Option<String>, Option<Ipv4Addr>) {
    match default_route {
        Some((iface, _gw)) if iface != lan_dev => {
            let active = mwan3_active_wan_dev(root, network, lan_dev).unwrap_or(iface);
            (Some(active), None)
        }
        Some((_, gw)) => (None, gw), // AP mode: default route goes via br-lan
        None => {
            // No IPv4 default route (e.g. WAN down or IPv6-only).
            let fallback = mwan3_active_wan_dev(root, network, lan_dev).or_else(|| {
                if root.exists("/sys/class/net/pppoe-wan") {
                    Some("pppoe-wan".to_owned())
                } else {
                    uci_wan.filter(|d| root.exists(format!("/sys/class/net/{d}")))
                }
            });
            (fallback, None)
        }
    }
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
            let value = uci.as_ref()?.get_str(section, opt)?;
            (!value.is_empty()).then(|| value.to_owned())
        };
        let lan_dev = uci_str("lan", "device").unwrap_or_else(|| "br-lan".to_owned());
        let uci_wan = uci_str("wan", "device");

        // 2. Default route from /proc/net/route
        let default_route = read_into(&self.root, "/proc/net/route", &mut self.scratch)
            .then(|| parse_default_route(&self.scratch))
            .flatten();

        let (next_wan, gateway) =
            select_wan_dev(&self.root, uci.as_ref(), &lan_dev, uci_wan, default_route);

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

        // 4. Wi-Fi AP interfaces via nl80211: name, index, phy
        let aps: Vec<(String, u32, u32)> = self
            .kernel
            .wifi_interfaces()
            .into_iter()
            .filter(IfaceInfo::serves_devices)
            .filter_map(|i| Some((i.ifname?, i.ifindex?, i.wiphy?)))
            .collect();
        let mut phys: Vec<u32> = aps.iter().map(|(_, _, phy)| *phy).collect();
        phys.sort_unstable();
        phys.dedup();
        phys.truncate(MAX_RADIOS);

        // each phy's name, as debugfs and the Wi-Fi page know it: OpenWrt names
        // the phys back to phy0/phy1 after a driver reload while their index
        // moves on, so `phy{index}` would miss debugfs from then on (and fall
        // back to nl80211 station dumps, which ask the firmware)
        let root = &self.root;
        let name = |phy: &u32| {
            aps.iter()
                .filter(|(_, _, of)| of == phy)
                .find_map(|(ap, ..)| root.read_line(format!("/sys/class/net/{ap}/phy80211/name")))
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| format!("phy{phy}"))
        };
        let radios: Vec<String> = phys.iter().map(name).collect();
        lock(&self.ring).set_radios(&radios);

        // the byte counters of an AP that's still there stay, so a topology
        // refresh never causes a missing tick on Wi-Fi charts
        let old = std::mem::take(&mut self.topo.wifi);
        self.topo.wifi = aps
            .iter()
            .filter_map(|(ifname, ifindex, wiphy)| {
                let radio_slot = phys.iter().position(|p| p == wiphy)?;
                Some(WifiIface {
                    ifname: ifname.clone(),
                    ifindex: *ifindex,
                    phy: radios.get(radio_slot)?.clone(),
                    radio_slot,
                    prev: old
                        .iter()
                        .find(|w| w.ifname == *ifname)
                        .and_then(|w| w.prev),
                })
            })
            .collect();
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
            let Ok(stations) = std::fs::read_dir(self.root.path(&dir)) else {
                any_missing_debugfs = true;
                continue;
            };
            self.wifi_macs.extend(
                stations
                    .flatten()
                    .filter_map(|s| nl80211::parse_mac(s.file_name().to_str()?)),
            );
        }
        if !any_missing_debugfs {
            return;
        }
        // Fallback when debugfs isn't mounted: throttle nl80211 dumps and
        // respect the logs-keeper's firmware quiet window.
        let now = i64::try_from(now_unix).unwrap_or(i64::MAX);
        if self.ticks_since_nl_sta >= NEIGHBOR_REFRESH_TICKS && wifi_quiet::calm(&self.root, now) {
            self.ticks_since_nl_sta = 0;
            self.nl_wifi_macs.clear();
            for ap in &self.topo.wifi {
                let macs = self.kernel.wifi_station_macs(ap.ifindex);
                self.nl_wifi_macs.extend(macs);
            }
        } else {
            self.ticks_since_nl_sta = self.ticks_since_nl_sta.saturating_add(1);
        }
        self.wifi_macs.extend(&self.nl_wifi_macs);
    }

    fn sample_net_dev(&mut self, dt_ms: u64, sample: &mut MetricSample) {
        if !read_into(&self.root, "/proc/net/dev", &mut self.scratch) {
            return;
        }
        let mut wan_seen = false;
        let wan_name = self.topo.wan_dev.as_deref().unwrap_or_default();
        let wan_prev = &mut self.topo.wan_prev;
        let wifi_list = &mut self.topo.wifi;

        scan_proc_net_dev(&self.scratch, |iface, rx, tx| {
            if !wan_name.is_empty() && iface == wan_name.as_bytes() {
                wan_seen = true;
                if let Some((prx, ptx)) = wan_prev.replace((rx, tx)) {
                    sample.wan_down = compute_rate_bps(prx, rx, dt_ms).unwrap_or(NONE_U64);
                    sample.wan_up = compute_rate_bps(ptx, tx, dt_ms).unwrap_or(NONE_U64);
                }
            }
            for ap in wifi_list
                .iter_mut()
                .filter(|ap| iface == ap.ifname.as_bytes())
            {
                let Some((prx, ptx)) = ap.prev.replace((rx, tx)) else {
                    continue;
                };
                // what the access point sent is the devices' download
                if let (Some(down), Some(up)) = (
                    compute_rate_bps(ptx, tx, dt_ms),
                    compute_rate_bps(prx, rx, dt_ms),
                ) {
                    add(&mut sample.wifi_down, down);
                    add(&mut sample.wifi_up, up);
                    if let Some(radio) = sample.radio_bps.get_mut(ap.radio_slot) {
                        add(radio, down.saturating_add(up));
                    }
                }
            }
        });

        if !wan_seen && self.topo.wan_dev.is_some() {
            self.wan_missing = true;
            self.topo.wan_prev = None;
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
                    &milkflint_sys::bridge::heard(&self.root),
                    &self.topo.wifi,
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

        lock(&self.ring).push(sample);
    }
}

/// Runs the 2-second sampling loop until the runtime shuts down.
pub async fn run_loop<R: Runner>(host: Host<R>, ring: Arc<Mutex<RingBuffer>>) {
    let clock = host.clock;
    let mut sampler = Sampler::new(host.root, SystemKernel::default(), ring);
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
    use milkflint_sys::{FakeClock, FakeRunner};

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
        let mut ring = RingBuffer::default();
        assert_eq!(ring.since(0), Vec::<MetricSample>::new());

        for i in 0_u64..100 {
            ring.push(MetricSample {
                t: 1000 + i * 2,
                devices: u16::try_from(i).unwrap_or(0),
                ..MetricSample::default()
            });
        }
        assert_eq!(ring.samples.len(), CAPACITY);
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
        assert_eq!(ring.samples.len(), 1);
        assert_eq!(ring.since(0).first().map(|s| s.t), Some(500));
        // a page that has nothing yet
        assert_eq!(ring.since(-1).len(), 1);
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

    /// Bytes that aren't what the kernel writes: nothing is made of them.
    #[test]
    fn what_the_kernel_doesnt_write() {
        for stat in [
            "",
            "cpu\n",
            "cpu  1 2 3\n",
            "cpu  1 2 x 4\n",
            "intr 1 2 3 4\n",
        ] {
            assert_eq!(parse_proc_stat_cpu(stat.as_bytes()), None, "{stat:?}");
        }
        // more fields than are counted, tabs, and a core this router hasn't
        assert_eq!(
            parse_proc_stat_cpu(b"cpu\t1 1 1 1 1 1 1 1 9 9 9\n"),
            Some(CpuCounters { total: 8, idle: 2 })
        );
        let cores = b"cpu 1 1 1 1\ncpu9 1 1 1 1\ncpux 1 1 1 1\ncpu1 2 0 0 2\nintr 1\n";
        let one = Some(CpuCounters { total: 4, idle: 2 });
        assert_eq!(parse_proc_stat_cores(cores), [None, one, None, None]);
        let same = CpuCounters { total: 8, idle: 2 };
        assert_eq!(compute_cpu_bp(same, same), None);

        for mem in [
            "",
            "MemTotal: 0 kB\nMemAvailable: 0 kB\n",
            "MemTotal: 100 kB\nMemFree: 10 kB\n",
            "MemTotal: kB\nMemAvailable: 10 kB\n",
        ] {
            assert_eq!(parse_proc_meminfo(mem.as_bytes()), None, "{mem:?}");
        }

        let mut seen = 0;
        let rows = "a\nb\nno counters\n: 1 2 3 4 5 6 7 8 9\n eth0: 1 2 3\n eth0: x 2 3 4 5 6 7 8 9\n eth1:1 0 0 0 0 0 0 0 9\n";
        scan_proc_net_dev(rows.as_bytes(), |name, rx, tx| {
            assert_eq!((name, rx, tx), (&b"eth1"[..], 1, 9));
            seen += 1;
        });
        assert_eq!(seen, 1);
        assert_eq!(compute_rate_bps(1, 2, 0), None);

        for count in ["", "x", "-1", "4294967295"] {
            assert_eq!(parse_conntrack_count(count.as_bytes()), None, "{count:?}");
        }
    }

    #[test]
    fn the_default_route_is_the_one_up_with_the_lowest_metric() {
        let route = |rows: &[&str]| {
            let text = format!("Iface\tDestination\n{}", rows.join("\n"));
            parse_default_route(text.as_bytes()).map(|(iface, gw)| (iface, gw.is_some()))
        };
        let eth1 = "eth1 00000000 0101A8C0 0003 0 0 10 00000000 0 0 0";
        let wwan = "wwan0 00000000 00000000 0001 0 0 20 00000000 0 0 0";
        assert_eq!(route(&[]), None);
        assert_eq!(route(&[wwan, eth1]), Some(("eth1".into(), true)));
        assert_eq!(route(&[wwan]), Some(("wwan0".into(), false)));
        for not in [
            "eth0 0001A8C0 00000000 0001 0 0 0 00FFFFFF 0 0 0",
            // half of everything, as a VPN has it: not the default
            "wg0 00000000 00000000 0001 0 0 0 00000080 0 0 0",
            "eth0 00000000 0101A8C0 0002 0 0 0 00000000 0 0 0",
            "eth0 00000000 0101A8C0 0003",
            "eth0 zzzzzzzz 0101A8C0 0003 0 0 0 00000000",
        ] {
            assert_eq!(route(&[not, eth1]), Some(("eth1".into(), true)), "{not}");
        }
    }

    #[test]
    fn a_network_and_its_prefix() {
        let ip = |last| Ipv4Addr::new(192, 168, 1, last);
        assert!(ipv4_in_subnet(ip(20), ip(1), 24));
        assert!(!ipv4_in_subnet(ip(20), ip(1), 28));
        assert!(!ipv4_in_subnet(ip(20), ip(1), 32) && ipv4_in_subnet(ip(1), ip(1), 32));
        assert!(ipv4_in_subnet(Ipv4Addr::new(10, 0, 0, 1), ip(1), 0));
    }

    /// A router as a tree of files, sampled by hand.
    struct Bench {
        _dir: tempfile::TempDir,
        ticks: u64,
        ring: Arc<Mutex<RingBuffer>>,
        sampler: Sampler<FakeKernel>,
    }

    impl Bench {
        fn new(kernel: FakeKernel, files: &[(&str, &str)]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let ring = Arc::<Mutex<RingBuffer>>::default();
            let bench = Self {
                ticks: 0,
                sampler: Sampler::new(Root::at(dir.path()), kernel, Arc::clone(&ring)),
                ring,
                _dir: dir,
            };
            for (path, text) in files {
                bench.write(path, text);
            }
            bench
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.sampler.root.path(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        /// A device with these bytes received and sent.
        fn counts(&self, rows: &[(&str, u64, u64)]) {
            let rows: Vec<String> = rows
                .iter()
                .map(|(dev, rx, tx)| format!("{dev}: {rx} 0 0 0 0 0 0 0 {tx} 0 0 0 0 0 0 0"))
                .collect();
            self.write("/proc/net/dev", &format!("a\nb\n{}\n", rows.join("\n")));
        }

        fn tick(&mut self) -> HomeHistorySample {
            self.ticks += 1;
            self.sampler
                .tick(1_700_000_000 + self.ticks * 2, self.ticks * 2000);
            let ring = lock(&self.ring);
            let radios = ring.radios().len();
            ring.since(0).pop().unwrap().to_wire(radios)
        }
    }

    const ROUTES: &str = "Iface\n";

    #[test]
    fn without_debugfs_the_firmware_is_asked_every_ten_seconds_unless_its_in_trouble() {
        let station = [0x02, 0, 0, 0, 0, 0x99];
        let mut kernel = fake_router_kernel();
        kernel.neighbors.clear();
        kernel.stations = vec![(9, vec![station])];
        let mut b = Bench::new(kernel, &[]);
        assert_eq!(b.tick().devices, 1);
        // gone: seen at the next question, not before
        b.sampler.kernel.stations.clear();
        for _ in 0..NEIGHBOR_REFRESH_TICKS {
            assert_eq!(b.tick().devices, 1);
        }
        assert_eq!(b.tick().devices, 0);
        // back, while the firmware is in trouble: not asked until it's over
        b.sampler.kernel.stations = vec![(9, vec![station])];
        b.write(wifi_quiet::FILE, "1700000040\n");
        while 1_700_000_000 + b.ticks * 2 < 1_700_000_038 {
            assert_eq!(b.tick().devices, 0);
        }
        assert_eq!(b.tick().devices, 1);
        // the radio named by its number, for want of a name
        assert_eq!(lock(&b.ring).radios(), ["phy1"]);
    }

    #[test]
    fn an_access_point_has_no_internet_line_and_the_router_before_it_is_no_device() {
        let mut kernel = fake_router_kernel();
        let router = Ipv4Addr::new(192, 168, 1, 254);
        kernel.neighbors.push(Neighbor {
            dst: Some(IpAddr::V4(router)),
            lladdr: Some(vec![0x02, 0, 0, 0, 0, 0xfe]),
            ..kernel.neighbors[0].clone()
        });
        // no address yet, an address that isn't a MAC, IPv6
        for (dst, lladdr) in [
            (IpAddr::V4(Ipv4Addr::new(192, 168, 1, 30)), vec![0; 6]),
            (IpAddr::V4(Ipv4Addr::new(192, 168, 1, 31)), vec![2, 0, 0]),
            (std::net::Ipv6Addr::LOCALHOST.into(), vec![2, 0, 0, 0, 0, 7]),
        ] {
            kernel.neighbors.push(Neighbor {
                dst: Some(dst),
                lladdr: Some(lladdr),
                ..kernel.neighbors[0].clone()
            });
        }
        let gateway = u32::from_ne_bytes(router.octets());
        let route = format!("{ROUTES}br-lan 00000000 {gateway:08X} 0003 0 0 0 00000000\n");
        let mut b = Bench::new(
            kernel,
            &[
                ("/proc/net/route", &route),
                ("/sys/class/net/br-lan/ifindex", "5\n"),
            ],
        );
        b.counts(&[("br-lan", 0, 0)]);
        let _ = b.tick();
        b.counts(&[("br-lan", 1000, 1000)]);
        let s = b.tick();
        assert_eq!((s.wan_down, s.wan_up), (None, None));
        assert_eq!(s.devices, 2, "the two wired ones");
    }

    #[test]
    fn the_line_moves_to_another_device() {
        let eth1 = format!("{ROUTES}eth1 00000000 0100000A 0003 0 0 0 00000000\n");
        let wwan = format!("{ROUTES}wwan0 00000000 0100000A 0003 0 0 0 00000000\n");
        let mut b = Bench::new(FakeKernel::default(), &[("/proc/net/route", &eth1)]);
        b.counts(&[("eth1", 1000, 1000), ("wwan0", 0, 0)]);
        assert_eq!(b.tick().wan_down, None, "nothing to compare with yet");
        b.counts(&[("eth1", 2000, 1500), ("wwan0", 0, 0)]);
        let s = b.tick();
        assert_eq!((s.wan_down, s.wan_up), (Some(4000), Some(2000)));
        // started again: its counters are from 0
        b.counts(&[("eth1", 10, 10), ("wwan0", 0, 0)]);
        assert_eq!(b.tick().wan_down, None);
        // it's gone: the next look finds the one there is
        b.counts(&[("wwan0", 500, 500)]);
        b.write("/proc/net/route", &wwan);
        assert_eq!(b.tick().wan_down, None);
        assert_eq!(b.tick().wan_down, None, "its first count");
        b.counts(&[("wwan0", 1500, 500)]);
        assert_eq!(b.tick().wan_down, Some(4000));
    }

    #[test]
    fn two_access_points_on_a_radio_add_up_and_another_radio_starts_afresh() {
        let mut kernel = fake_router_kernel();
        let ap = |ifindex, ifname: &str, wiphy| IfaceInfo {
            ifindex: Some(ifindex),
            ifname: Some(ifname.into()),
            iftype: Some(nl80211::IFTYPE_AP),
            wiphy,
            ..IfaceInfo::default()
        };
        // the last has no radio yet
        kernel.ifaces = vec![
            ap(9, "a1", Some(1)),
            ap(8, "a0", Some(0)),
            ap(7, "guest", Some(1)),
            ap(6, "new", None),
        ];
        let mut b = Bench::new(kernel, &[]);
        let all = |n| {
            [
                ("a0", n, n),
                ("a1", n, 2 * n),
                ("guest", n, n),
                ("new", n, n),
            ]
        };
        b.counts(&all(0));
        assert_eq!(b.tick().radios, [None, None]);
        b.counts(&all(1000));
        let s = b.tick();
        assert_eq!((s.wifi_down, s.wifi_up), (Some(16_000), Some(12_000)));
        assert_eq!(s.radios, [Some(8000), Some(20_000)]);
        // a radio turned off: what's kept isn't shown as another's
        let _ = b.sampler.kernel.ifaces.remove(1);
        for _ in 0..TOPO_REFRESH_TICKS {
            let _ = b.tick();
        }
        assert_eq!(b.tick().radios, [Some(0)]);
        let old = lock(&b.ring).since(0)[1].to_wire(1);
        assert_eq!((old.radios, old.wifi_down), (vec![None], Some(16_000)));
    }

    #[test]
    fn without_a_default_route() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let dev = |uci: &str| select_wan_dev(&root, None, "br-lan", Some(uci.to_owned()), None).0;
        assert_eq!(dev("eth1"), None, "it isn't there");
        root.mkdir_all("/sys/class/net/eth1");
        assert_eq!(dev("eth1").as_deref(), Some("eth1"));
        root.mkdir_all("/sys/class/net/pppoe-wan");
        assert_eq!(dev("eth1").as_deref(), Some("pppoe-wan"));
    }

    #[test]
    fn mwan3_as_luci_sets_it_up() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        for state in ["wan", "wanb", "wan6"] {
            root.mkdir_all("/var/run/mwan3/iface_state");
            root.write_atomic(
                format!("/var/run/mwan3/iface_state/{state}"),
                b"online\n",
                0o644,
            )
            .unwrap();
        }
        root.mkdir_all("/etc/config");
        for dev in ["pppoe-wan", "eth2"] {
            root.mkdir_all(format!("/sys/class/net/{dev}"));
        }
        let network = milkflint_sys::uci::Package::parse(
            "network",
            "config interface wanb\n option device eth2\nconfig interface lone\n option device ''\n",
        )
        .unwrap();
        let active = |mwan3: &str| {
            root.write_atomic("/etc/config/mwan3", mwan3.as_bytes(), 0o644)
                .unwrap();
            mwan3_active_wan_dev(&root, Some(&network), "br-lan")
        };
        let on = "config globals globals\n option mmx_mask '0x3F00'\n";
        let line = |name: &str| format!("config interface {name}\n option enabled 1\n");
        let member = |of: &str, metric: &str| {
            format!("config member\n option interface {of}\n option metric '{metric}'\n")
        };
        let two = format!("{on}{}{}", line("wan"), line("wanb"));
        assert_eq!(active(&two).as_deref(), Some("pppoe-wan"), "as listed");
        // each at its best member; one without a metric is a 1, and one
        // without a line is nobody's
        let members = format!(
            "{}{}{}config member\n option metric 1\n",
            member("wan", "5"),
            member("wan", "3"),
            member("wanb", "0"),
        );
        assert_eq!(active(&format!("{two}{members}")).as_deref(), Some("eth2"));
        // one line only, IPv6 aside: the kernel's route says it all
        let one = format!("{on}{}{}", line("wan"), line("wan6"));
        assert_eq!(active(&format!("{one} option family ipv6\n")), None);
        assert_eq!(active(&format!("{}{}", line("wan"), line("wanb"))), None);
        // a line with no device of its own yet
        let without = format!("{on}{}{}", line("lone"), line("gone"));
        assert_eq!(active(&without), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_sample_every_two_seconds() {
        let dir = tempfile::tempdir().unwrap();
        let ring = Arc::<Mutex<RingBuffer>>::default();
        let clock = FakeClock::new(1_700_000_000);
        let host = Host::new(Root::at(dir.path()), FakeRunner::new(), clock.clone());
        let run = run_loop(host, Arc::clone(&ring));
        let time = async {
            // between two samples
            tokio::time::sleep(Duration::from_secs(1)).await;
            for _ in 0..3 {
                clock.advance(Duration::from_secs(INTERVAL_SECS));
                tokio::time::sleep(Duration::from_secs(INTERVAL_SECS)).await;
            }
        };
        tokio::select! {
            () = run => {}
            () = time => {}
        }
        let times: Vec<u64> = lock(&ring).since(-1).iter().map(|s| s.t).collect();
        assert_eq!(
            times,
            [1_700_000_000, 1_700_000_002, 1_700_000_004, 1_700_000_006]
        );
    }

    /// Asked of the kernel the tests run on: a Mac has none of it.
    #[test]
    fn what_the_running_kernel_says() {
        let mut kernel = SystemKernel::default();
        assert_eq!(kernel.wifi_station_macs(0), Vec::<[u8; 6]>::new());
        let _: Vec<IfaceInfo> = kernel.wifi_interfaces();
        let _: Vec<Neighbor> = kernel.ipv4_neighbors();
        let loopback = kernel
            .ipv4_addresses()
            .iter()
            .any(|a| a.local.as_deref() == Some(&[127, 0, 0, 1]));
        assert_eq!(loopback, cfg!(target_os = "linux"));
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
        let ring = Arc::new(Mutex::new(RingBuffer::default()));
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
        let ring = Arc::new(Mutex::new(RingBuffer::default()));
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

        let ring = Arc::new(Mutex::new(RingBuffer::default()));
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

    #[test]
    fn a_modems_line_is_its_network_device() {
        let tmp = tempfile::tempdir().unwrap();
        let root = Root::at(tmp.path());
        let network = milkflint_sys::uci::Package::parse(
            "network",
            "config interface wwan
                option device /dev/cdc-wdm0
                option proto qmi",
        )
        .unwrap();
        // the line's own, and the one its script adds for IPv4
        for iface in ["wwan", "wwan_4"] {
            let active = || resolve_mwan3_netdev(&root, Some(&network), iface, "br-lan");
            let net = root.path("/sys/class/usbmisc/cdc-wdm0/device/net");
            let _ = std::fs::remove_dir_all(&net);
            assert_eq!(active(), None, "unplugged");
            std::fs::create_dir_all(net.join("wwan0")).unwrap();
            assert_eq!(active().as_deref(), Some("wwan0"));
        }
    }

    #[test]
    fn devices_behind_another_access_point_count_and_a_gone_station_does_not() {
        let tmp = tempfile::tempdir().unwrap();
        let root = Root::at(tmp.path());
        let ports = ["phy0-ap0", "phy0-ap0.sta1", "phy0-mesh0", "lan1"];
        let sys = |file: &str, bytes: &[u8]| {
            let path = root.path(format!("/sys/class/net/{file}"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        let mut table = Vec::new();
        let mut neighbors = Vec::new();
        for (n, port) in (1_u8..).zip(ports) {
            if port.starts_with("phy") {
                sys(&format!("{port}/phy80211/index"), b"0\n");
            }
            sys(
                &format!("br-lan/brif/{port}/port_no"),
                format!("0x{n}\n").as_bytes(),
            );
            // one device heard there 2 s ago
            table.extend([2, 0, 0, 0, 0, n, n, 0]);
            table.extend(200_u32.to_ne_bytes());
            table.extend([0; 4]);
            neighbors.push(Neighbor {
                family: netlink::AF_INET,
                ifindex: 5,
                state: 0x04,
                dst: Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20 + n))),
                lladdr: Some(vec![2, 0, 0, 0, 0, n]),
                confirmed: None,
            });
        }
        sys("br-lan/ifindex", b"5\n");
        sys("br-lan/brforward", &table);
        let ap = |ifname: &str| WifiIface {
            ifname: ifname.into(),
            ifindex: 9,
            phy: "phy0".into(),
            radio_slot: 0,
            prev: None,
        };
        let mut macs = Vec::new();
        collect_inside_neighbor_macs(
            &milkflint_sys::bridge::heard(&root),
            &[ap("phy0-ap0"), ap("phy0-ap0.sta1")],
            &neighbors,
            &[(Ipv4Addr::new(192, 168, 1, 1), 24)],
            None,
            &mut macs,
        );
        let last: Vec<u8> = macs.iter().map(|m| m[5]).collect();
        assert_eq!(last, [2, 3, 4]);
    }

    #[test]
    fn a_named_pppoe_session_takes_precedence_over_the_vlan_port() {
        let tmp = tempfile::tempdir().unwrap();
        let root = Root::at(tmp.path());
        let network = milkflint_sys::uci::Package::parse(
            "network",
            "config interface mfwan_lan4
                option device lan4.40
                option proto pppoe
                option pppname pppoe-mf_lan4",
        )
        .unwrap();
        let active = || resolve_mwan3_netdev(&root, Some(&network), "mfwan_lan4", "br-lan");
        std::fs::create_dir_all(root.path("/sys/class/net/lan4.40")).unwrap();
        assert_eq!(active().as_deref(), Some("lan4.40"));
        std::fs::create_dir_all(root.path("/sys/class/net/pppoe-mf_lan4")).unwrap();
        assert_eq!(active().as_deref(), Some("pppoe-mf_lan4"));
    }

    #[test]
    fn mwan3_active_wan_dev_handles_soft_failover_and_custom_tiers() {
        let tmp = tempfile::tempdir().unwrap();
        let root = Root::at(tmp.path());
        std::fs::create_dir_all(root.path("/etc/config")).unwrap();
        std::fs::create_dir_all(root.path("/var/run/mwan3/iface_state")).unwrap();
        std::fs::create_dir_all(root.path("/sys/class/net/eth1")).unwrap();
        std::fs::create_dir_all(root.path("/sys/class/net/lan1.35")).unwrap();
        std::fs::create_dir_all(root.path("/sys/class/net/lan3.35")).unwrap();

        std::fs::write(
            root.path("/etc/config/network"),
            "config interface 'lan'\n\toption device 'br-lan'\n\
             config interface 'wan'\n\toption device 'eth1'\n\toption proto 'dhcp'\n\
             config interface 'mfwan_lan1'\n\toption device 'lan1.35'\n\toption proto 'dhcp'\n\
             config interface 'mfwan_lan3'\n\toption device 'lan3.35'\n\toption proto 'dhcp'\n",
        )
        .unwrap();
        std::fs::write(
            root.path("/etc/config/mwan3"),
            "config globals 'globals'\n\toption enabled '1'\n\
             config interface 'mfwan_lan1'\n\toption enabled '1'\n\toption family 'ipv4'\n\
             config interface 'wan'\n\toption enabled '1'\n\toption family 'ipv4'\n\
             config member 'mf_m0'\n\toption interface 'mfwan_lan1'\n\toption metric '1'\n\
             config member 'mf_m1'\n\toption interface 'wan'\n\toption metric '2'\n\
             config policy 'mf_ipv4'\n\tlist use_member 'mf_m0'\n\tlist use_member 'mf_m1'\n",
        )
        .unwrap();

        let net = Uci::new(root.clone()).load("network").unwrap();

        // Both online: inverted dual-WAN primary (mfwan_lan1 on lan1.35) wins.
        std::fs::write(
            root.path("/var/run/mwan3/iface_state/mfwan_lan1"),
            "online\n",
        )
        .unwrap();
        std::fs::write(root.path("/var/run/mwan3/iface_state/wan"), "online\n").unwrap();
        assert_eq!(
            mwan3_active_wan_dev(&root, net.as_ref(), "br-lan").as_deref(),
            Some("lan1.35")
        );

        // Soft failover: primary mfwan_lan1 is offline in mwan3 while wan is online.
        std::fs::write(
            root.path("/var/run/mwan3/iface_state/mfwan_lan1"),
            "offline\n",
        )
        .unwrap();
        assert_eq!(
            mwan3_active_wan_dev(&root, net.as_ref(), "br-lan").as_deref(),
            Some("eth1")
        );

        // All offline: falls back to None (caller uses /proc/net/route).
        std::fs::write(root.path("/var/run/mwan3/iface_state/wan"), "offline\n").unwrap();
        assert_eq!(mwan3_active_wan_dev(&root, net.as_ref(), "br-lan"), None);

        // Custom tier ordering: wan listed first with metric 3, mfwan_lan3 listed second with metric 1.
        std::fs::write(
            root.path("/etc/config/mwan3"),
            "config globals 'globals'\n\toption enabled '1'\n\
             config interface 'wan'\n\toption enabled '1'\n\toption family 'ipv4'\n\
             config interface 'mfwan_lan3'\n\toption enabled '1'\n\toption family 'ipv4'\n\
             config member 'mf_m0'\n\toption interface 'wan'\n\toption metric '3'\n\
             config member 'mf_m1'\n\toption interface 'mfwan_lan3'\n\toption metric '1'\n\
             config policy 'mf_ipv4'\n\tlist use_member 'mf_m0'\n\tlist use_member 'mf_m1'\n",
        )
        .unwrap();
        std::fs::write(root.path("/var/run/mwan3/iface_state/wan"), "online\n").unwrap();
        std::fs::write(
            root.path("/var/run/mwan3/iface_state/mfwan_lan3"),
            "online\n",
        )
        .unwrap();
        assert_eq!(
            mwan3_active_wan_dev(&root, net.as_ref(), "br-lan").as_deref(),
            Some("lan3.35")
        );

        // mwan3 disabled: returns None.
        std::fs::write(
            root.path("/etc/config/mwan3"),
            "config globals 'globals'\n\toption enabled '0'\n\
             config interface 'wan'\n\toption enabled '1'\n\toption family 'ipv4'\n\
             config interface 'mfwan_lan3'\n\toption enabled '1'\n\toption family 'ipv4'\n",
        )
        .unwrap();
        assert_eq!(mwan3_active_wan_dev(&root, net.as_ref(), "br-lan"), None);
    }
}
