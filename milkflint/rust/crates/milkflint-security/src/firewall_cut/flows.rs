//! The connections there are, and which of them end when the policies
//! tighten.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::slice;
use std::str::FromStr;

use milkflint_sys::Root;
use milkflint_sys::conntrack::{Live, addresses_of_with_neighbors};
use milkflint_sys::netlink::Address;
use milkflint_sys::uci::{Package, as_list};

use super::policy::{ForwardRule, PortForward, Restrictions, Way, ZoneSnap};

/// Parsed connection tuple from one line of `/proc/net/nf_conntrack`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CtEntry {
    pub proto: Proto,
    pub tcp_active: bool,
    pub orig_src: IpAddr,
    pub orig_dst: IpAddr,
    pub orig_sport: Option<u16>,
    pub orig_dport: Option<u16>,
    pub reply_src: IpAddr,
    pub reply_dst: IpAddr,
    pub reply_sport: Option<u16>,
    pub reply_dport: Option<u16>,
}

/// Transport protocol number from `/proc/net/nf_conntrack`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Proto(pub u8);

impl Proto {
    fn from_uci(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "icmp" => Some(Self(1)),
            "igmp" => Some(Self(2)),
            "tcp" => Some(Self(6)),
            "udp" => Some(Self(17)),
            "gre" => Some(Self(47)),
            "esp" => Some(Self(50)),
            "ah" => Some(Self(51)),
            "icmpv6" | "ipv6-icmp" => Some(Self(58)),
            "sctp" => Some(Self(132)),
            other => other.parse::<u8>().ok().map(Self),
        }
    }
}

/// IPv4 or IPv6 CIDR prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cidr {
    net: IpAddr,
    prefix: u8,
}

impl Cidr {
    fn new(ip: IpAddr, prefix: u8) -> Option<Self> {
        let host_bits = |all: u32| all.checked_sub(u32::from(prefix));
        let net = match ip {
            IpAddr::V4(v4) => {
                let mask = u32::MAX.checked_shl(host_bits(32)?).unwrap_or(0);
                Ipv4Addr::from_bits(v4.to_bits() & mask).into()
            }
            IpAddr::V6(v6) => {
                let mask = u128::MAX.checked_shl(host_bits(128)?).unwrap_or(0);
                Ipv6Addr::from_bits(v6.to_bits() & mask).into()
            }
        };
        Some(Self { net, prefix })
    }

    fn parse(text: &str) -> Option<Self> {
        let (ip, mask) = match text.trim().split_once('/') {
            Some((ip, mask)) => (ip, Some(mask)),
            None => (text.trim(), None),
        };
        let ip: IpAddr = ip.parse().ok()?;
        let prefix = match (mask, ip) {
            (None, IpAddr::V4(_)) => 32,
            (None, IpAddr::V6(_)) => 128,
            (Some(m), IpAddr::V4(_)) if m.contains('.') => netmask_to_prefix(m.parse().ok()?)?,
            (Some(m), _) => m.parse().ok()?,
        };
        Self::new(ip, prefix)
    }

    fn contains(self, ip: IpAddr) -> bool {
        Self::new(ip, self.prefix) == Some(self)
    }
}

/// An address option as fw4's `parse_subnet` reads it. A network's name,
/// which it takes too, isn't resolved here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IpSpec {
    Cidr(Cidr),
    /// Some bits of an IPv6 address, such as the host part (`::5/-64`).
    Bits6 {
        value: u128,
        mask: u128,
    },
    Range(IpAddr, IpAddr),
}

impl IpSpec {
    fn parse(text: &str) -> Option<Self> {
        if let Some(cidr) = Cidr::parse(text) {
            return Some(Self::Cidr(cidr));
        }
        if let Some((ip, mask)) = text.split_once('/') {
            let value = ip.parse::<Ipv6Addr>().ok()?.to_bits();
            let mask = if let Some(bits) = mask.strip_prefix('-') {
                let bits: u32 = bits.parse().ok().filter(|b| *b <= 128)?;
                u128::MAX.checked_shr(bits).unwrap_or(0)
            } else {
                mask.parse::<Ipv6Addr>().ok()?.to_bits()
            };
            return Some(Self::Bits6 {
                value: value & mask,
                mask,
            });
        }
        let (lo, hi) = text.split_once('-')?;
        let (lo, hi): (IpAddr, IpAddr) = (lo.parse().ok()?, hi.parse().ok()?);
        (lo.is_ipv4() == hi.is_ipv4()).then_some(Self::Range(lo, hi))
    }

    fn contains(self, ip: IpAddr) -> bool {
        match self {
            Self::Cidr(cidr) => cidr.contains(ip),
            Self::Bits6 { value, mask } => {
                matches!(ip, IpAddr::V6(v6) if v6.to_bits() & mask == value)
            }
            Self::Range(lo, hi) => ip.is_ipv4() == lo.is_ipv4() && (lo..=hi).contains(&ip),
        }
    }
}

fn netmask_to_prefix(mask: Ipv4Addr) -> Option<u8> {
    let bits = mask.to_bits();
    let ones = u8::try_from(bits.leading_ones()).ok()?;
    (bits.count_ones() == u32::from(ones)).then_some(ones)
}

/// One field of a connection, as each side gives it: `[original, reply]`.
type Sides<T> = [Option<T>; 2];

/// Takes in a field's next value: the original direction's come first.
fn next_side<T: FromStr>(sides: &mut Sides<T>, value: &str) {
    if let Some(side) = sides.iter_mut().find(|s| s.is_none()) {
        *side = value.parse().ok();
    }
}

/// Parses one line of `/proc/net/nf_conntrack`.
pub(super) fn parse_conntrack_line(line: &str) -> Option<CtEntry> {
    // the family's name and number, the protocol's name
    let mut words = line.split_ascii_whitespace().skip(3);
    let proto_num: u8 = words.next()?.parse().ok()?;

    let mut tcp_active = false;
    let (mut src, mut dst): (Sides<IpAddr>, Sides<IpAddr>) = Default::default();
    let (mut sport, mut dport): (Sides<u16>, Sides<u16>) = Default::default();
    for word in words {
        match word.split_once('=') {
            Some(("src", v)) => next_side(&mut src, v),
            Some(("dst", v)) => next_side(&mut dst, v),
            Some(("sport", v)) => next_side(&mut sport, v),
            Some(("dport", v)) => next_side(&mut dport, v),
            _ => tcp_active |= matches!(word, "ESTABLISHED" | "[OFFLOAD]" | "[ASSURED]"),
        }
    }

    Some(CtEntry {
        proto: Proto(proto_num),
        tcp_active: proto_num == 6 && tcp_active,
        orig_src: src[0]?,
        orig_dst: dst[0]?,
        orig_sport: sport[0],
        orig_dport: dport[0],
        reply_src: src[1]?,
        reply_dst: dst[1]?,
        reply_sport: sport[1],
        reply_dport: dport[1],
    })
}

/// Zone-to-CIDR resolution and router-local address index.
#[derive(Debug, Default)]
pub(super) struct ZoneMap {
    router_ips: HashSet<IpAddr>,
    zones: HashMap<String, Vec<ZoneAddr>>,
    all_inside_cidrs: Vec<Cidr>,
}

/// What is on the zone's side of the router.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    Inside,
    /// The internet, by OpenWrt's own zone for it.
    Wan,
    /// Anywhere too, by a tunnel or a line with its own zone.
    Outside,
}

#[derive(Debug)]
struct ZoneAddr {
    cidrs: Vec<Cidr>,
    /// The router's own addresses in it.
    own: HashSet<IpAddr>,
    reach: Reach,
    /// Whether it masquerades IPv4, and IPv6.
    masq: bool,
    masq6: bool,
    is_lan: bool,
}

impl ZoneAddr {
    /// Whether a flow that isn't masqueraded can go by this outside zone.
    fn routes_plainly(&self, flow: &CtEntry) -> bool {
        let six = flow.orig_src.is_ipv6();
        let masquerades = if six { self.masq6 } else { self.masq };
        self.reach == Reach::Wan || (!masquerades && self.own.iter().any(|ip| ip.is_ipv6() == six))
    }
}

/// Each device's addresses, with their networks.
type DevCidrs = HashMap<String, Vec<(IpAddr, Cidr)>>;

/// Adds the addresses `/etc/config/network` gives; the interfaces' devices.
fn configured_addresses(
    net: &Package,
    router_ips: &mut HashSet<IpAddr>,
    dev_cidrs: &mut DevCidrs,
) -> HashMap<String, String> {
    let mut iface_dev: HashMap<String, String> = HashMap::new();
    for (_, s) in net.of_type("interface") {
        if let Some(dev) = s.get_str("device").or_else(|| s.get_str("ifname")) {
            drop(iface_dev.insert(s.name.clone(), dev.to_owned()));
        }
        let mask = s.get_str("netmask");
        // a tunnel's are in `addresses`, and only there once it's off
        for raw in as_list(s.get("ipaddr"))
            .into_iter()
            .chain(as_list(s.get("addresses")))
        {
            let parsed = match mask {
                Some(m) if !raw.contains('/') => Cidr::parse(&format!("{raw}/{m}")),
                _ => Cidr::parse(&raw),
            };
            let ip = raw.split('/').next().and_then(|x| x.parse::<IpAddr>().ok());
            let (Some(cidr), Some(ip)) = (parsed, ip) else {
                continue;
            };
            let _ = router_ips.insert(ip);
            if !cidr.net.is_loopback() {
                let device = iface_dev.get(&s.name).unwrap_or(&s.name);
                let entry = dev_cidrs.entry(device.clone()).or_default();
                if !entry.contains(&(ip, cidr)) {
                    entry.push((ip, cidr));
                }
            }
        }
    }
    iface_dev
}

impl ZoneMap {
    /// Builds the zone map from firewall zones, `/etc/config/network`, and live
    /// interface addresses.
    pub(super) fn build(
        zones: &[ZoneSnap],
        network: Option<&Package>,
        addrs: &[Address],
        ifnames: &HashMap<i32, String>,
    ) -> Self {
        let mut router_ips = HashSet::new();
        let mut dev_cidrs = DevCidrs::new();

        for a in addrs {
            let Some(ip) = a.own() else {
                continue;
            };
            let _ = router_ips.insert(ip);
            let on_link = matches!(ip, IpAddr::V6(v6) if v6.is_unicast_link_local());
            let device = i32::try_from(a.ifindex).ok().and_then(|i| ifnames.get(&i));
            if let (false, Some(device), Some(cidr)) = (
                ip.is_loopback() || on_link,
                device,
                Cidr::new(ip, a.prefixlen),
            ) {
                let of_device = dev_cidrs.entry(device.clone()).or_default();
                of_device.push((ip, cidr));
            }
        }

        let iface_dev = network.map_or_else(HashMap::new, |net| {
            configured_addresses(net, &mut router_ips, &mut dev_cidrs)
        });

        let mut zone_map: HashMap<String, Vec<ZoneAddr>> = HashMap::new();
        let mut all_inside_cidrs = Vec::new();

        for z in zones {
            let reach = if z.name == "wan" || z.networks.iter().any(|n| n == "wan" || n == "wan6") {
                Reach::Wan
            } else if z.masq || z.masq6 {
                Reach::Outside
            } else {
                Reach::Inside
            };
            let is_lan = z.name == "lan" || z.networks.iter().any(|n| n == "lan");
            let mut devs: BTreeSet<&str> = z.devices.iter().map(String::as_str).collect();
            for net_name in &z.networks {
                let _ = devs.insert(
                    iface_dev
                        .get(net_name)
                        .map_or(net_name.as_str(), String::as_str),
                );
                // a dial-up's own device: pppoe-wan
                devs.extend(dev_cidrs.keys().map(String::as_str).filter(|dev| {
                    dev.strip_suffix(net_name.as_str())
                        .is_some_and(|proto| proto.ends_with('-'))
                }));
            }
            let mut cidrs = Vec::new();
            let mut own = HashSet::new();
            for (ip, cidr) in devs.iter().filter_map(|dev| dev_cidrs.get(*dev)).flatten() {
                cidrs.push(*cidr);
                let _ = own.insert(*ip);
            }
            cidrs.extend(z.subnets.iter().filter_map(|sub| Cidr::parse(sub)));
            if reach == Reach::Inside {
                all_inside_cidrs.extend(cidrs.iter().copied());
            }
            // Several sections can contribute addresses to one zone.
            zone_map.entry(z.name.clone()).or_default().push(ZoneAddr {
                cidrs,
                own,
                reach,
                masq: z.masq,
                masq6: z.masq6,
                is_lan,
            });
        }

        Self {
            router_ips,
            zones: zone_map,
            all_inside_cidrs,
        }
    }

    fn is_router_ip(&self, ip: IpAddr) -> bool {
        ip.is_loopback() || ip.is_unspecified() || self.router_ips.contains(&ip)
    }

    /// True if the flow starts or terminates on the router itself (SSH, UI, DNS,
    /// local REDIRECT, or outbound router tunnel socket). Forwarded flows—plain,
    /// SNAT, DNAT, and hairpin NAT—never have a router IP as `orig_src` or `reply_src`.
    pub(super) fn is_local_flow(&self, ct: &CtEntry) -> bool {
        ct.orig_dst.is_loopback()
            || self.is_router_ip(ct.orig_src)
            || self.is_router_ip(ct.reply_src)
    }

    /// Whether `ip`, an end of `flow`, is in the zone.
    fn zone_contains(&self, zone_name: &str, ip: IpAddr, flow: &CtEntry) -> bool {
        if zone_name == "*" {
            return true;
        }
        let Some(parts) = self.zones.get(zone_name) else {
            return false;
        };
        parts.iter().any(|zone| {
            let known = zone.cidrs.iter().any(|c| c.contains(ip));
            if zone.reach == Reach::Inside {
                known
            } else {
                (known || !self.all_inside_cidrs.iter().any(|c| c.contains(ip)))
                    && self.goes_by(zone, flow)
            }
        })
    }

    /// Whether `flow` goes by this outside zone: a tunnel's far ends are
    /// anywhere, as the internet's are, but each has the router's own
    /// address there on the outside.
    fn goes_by(&self, zone: &ZoneAddr, flow: &CtEntry) -> bool {
        let outside = if flow.reply_dst != flow.orig_src {
            flow.reply_dst
        } else if self.is_router_ip(flow.orig_dst) {
            flow.orig_dst
        } else {
            return zone.routes_plainly(flow);
        };
        if zone.own.contains(&outside) {
            return true;
        }
        // an address that is gone: the zone's whose address isn't known, or
        // the internet's old one
        !self
            .zones
            .values()
            .flatten()
            .any(|z| z.own.contains(&outside))
            && (zone.reach == Reach::Wan || zone.own.is_empty())
    }

    fn is_lan_zone(&self, zone_name: &str) -> bool {
        self.zones
            .get(zone_name)
            .is_some_and(|parts| parts.iter().any(|z| z.is_lan))
    }
}

fn match_proto(rule_protos: &[String], proto: Proto) -> bool {
    let mut protos = rule_protos.iter();
    protos.any(|p| p == "all" || Proto::from_uci(p) == Some(proto))
}

/// Whether an option's values, some of them exclusions (`!`), take what
/// `hit` tells of each; `None` from it is one it can't read. fw4 leaves such
/// a rule out, so it takes nothing.
fn match_list(specs: &[String], hit: impl Fn(&str) -> Option<bool>) -> bool {
    let (mut includes, mut taken) = (false, false);
    for spec in specs {
        let (excluded, body) = spec
            .strip_prefix('!')
            .map_or((false, spec.as_str()), |rest| (true, rest));
        match (hit(body), excluded) {
            (None, _) | (Some(true), true) => return false,
            (Some(false), true) => {}
            (Some(hit), false) => {
                includes = true;
                taken |= hit;
            }
        }
    }
    !includes || taken
}

fn match_ip_list(specs: &[String], ip: IpAddr) -> bool {
    match_list(specs, |body| {
        IpSpec::parse(body).map(|spec| spec.contains(ip))
    })
}

fn parse_port_spec(spec: &str) -> Option<(u16, u16)> {
    let s = spec.trim();
    if let Some((a, b)) = s.split_once('-').or_else(|| s.split_once(':')) {
        let lo: u16 = a.trim().parse().ok()?;
        let hi: u16 = b.trim().parse().ok()?;
        Some((lo.min(hi), lo.max(hi)))
    } else {
        let p: u16 = s.parse().ok()?;
        Some((p, p))
    }
}

fn match_port_list(specs: &[String], port: Option<u16>) -> bool {
    if specs.is_empty() {
        return true;
    }
    let Some(port) = port else {
        return false;
    };
    match_list(specs, |body| {
        parse_port_spec(body).map(|(lo, hi)| (lo..=hi).contains(&port))
    })
}

fn effective_endpoints(
    ct: &CtEntry,
    zones: &ZoneMap,
) -> (IpAddr, IpAddr, Option<u16>, Option<u16>) {
    // DNATed port forward: orig_dst is a router WAN IP while reply_src is the real inside target.
    if zones.is_router_ip(ct.orig_dst) && !zones.is_router_ip(ct.reply_src) {
        (ct.orig_src, ct.reply_src, ct.orig_sport, ct.reply_sport)
    } else {
        (ct.orig_src, ct.orig_dst, ct.orig_sport, ct.orig_dport)
    }
}

/// The addresses of the devices the rules name.
#[derive(Debug, Default)]
struct MacIps {
    /// By the device's MAC.
    known: HashMap<String, HashSet<IpAddr>>,
    /// The home's addresses that nothing gives to a device: each may be any
    /// one's.
    unknown: BTreeSet<IpAddr>,
}

impl MacIps {
    /// Whether a rule for the devices `src_mac` names is for `ip`;
    /// `unknown` when that can't be told.
    fn takes(&self, src_mac: &[String], ip: IpAddr, unknown: bool) -> bool {
        if !src_mac.is_empty() && self.unknown.contains(&ip) {
            return unknown;
        }
        match_list(src_mac, |mac| {
            self.known.get(mac).map(|ips| ips.contains(&ip))
        })
    }

    /// Whom `ip` may be of: the devices the rules name, by MAC, and `None`
    /// for one they don't.
    fn whose(&self, ip: IpAddr) -> Vec<Option<&str>> {
        let unknown = self.unknown.contains(&ip);
        let named = self
            .known
            .iter()
            .filter(|(_, ips)| unknown || ips.contains(&ip));
        let mut who: Vec<_> = named.map(|(mac, _)| Some(mac.as_str())).collect();
        if unknown || who.is_empty() {
            who.push(None);
        }
        who
    }
}

fn mac_ips<'a>(rules: impl Iterator<Item = &'a ForwardRule>, root: &Root, live: &Live) -> MacIps {
    let mut known = HashMap::new();
    for rule in rules {
        for spec in rule
            .src_mac
            .iter()
            .chain(rule.marked_by.iter().flat_map(|m| &m.src_mac))
        {
            let mac = spec.strip_prefix('!').unwrap_or(spec).to_owned();
            let _ = known.entry(mac).or_insert_with_key(|mac: &String| {
                addresses_of_with_neighbors(root, slice::from_ref(mac), &live.neighbors)
                    .iter()
                    .filter_map(|s| s.parse().ok())
                    .collect()
            });
        }
    }
    let unknown = if known.is_empty() {
        BTreeSet::new()
    } else {
        live.unknown(root)
    };
    MacIps { known, unknown }
}

/// Whether a rule is for a connection; `unknown` when only the device it's
/// from can't be told.
fn matches_rule(
    rule: &ForwardRule,
    ct: &CtEntry,
    zones: &ZoneMap,
    macs: &MacIps,
    unknown: bool,
) -> bool {
    let (src_ip, dst_ip, sport, dport) = effective_endpoints(ct, zones);
    rule.family.matches(src_ip)
        && rule.family.matches(dst_ip)
        && match_proto(&rule.proto, ct.proto)
        && zones.zone_contains(&rule.src, src_ip, ct)
        && zones.zone_contains(&rule.dest, dst_ip, ct)
        && match_ip_list(&rule.src_ip, src_ip)
        && match_ip_list(&rule.dest_ip, dst_ip)
        && match_port_list(&rule.src_port, sport)
        && match_port_list(&rule.dest_port, dport)
        && macs.takes(&rule.src_mac, src_ip, unknown)
        && (rule.marked_by.is_empty()
            || rule
                .marked_by
                .iter()
                .any(|mark| matches_rule(mark, ct, zones, macs, unknown)))
}

/// The tunnel the device `mac` at `ip`, an end of `ct`, is put into: the last
/// rule that takes it sets the mark.
fn way(ways: &[Way], ip: IpAddr, mac: Option<&str>, ct: &CtEntry, zones: &ZoneMap) -> Option<u8> {
    let takes = |rule: &ForwardRule| {
        rule.family.matches(ip)
            && zones.zone_contains(&rule.src, ip, ct)
            && match_ip_list(&rule.src_ip, ip)
            && match_list(&rule.src_mac, |m| Some(Some(m) == mac))
    };
    let last = ways.iter().rfind(|(_, rule)| takes(rule))?;
    Some(last.0)
}

/// Whether the connection came in by this port forward.
fn came_by(forward: &PortForward, ct: &CtEntry, zones: &ZoneMap) -> bool {
    zones.is_router_ip(ct.orig_dst)
        && forward.dest_ip.parse() == Ok(ct.reply_src)
        && match_proto(&forward.proto, ct.proto)
        && zones.zone_contains(&forward.src, ct.orig_src, ct)
        && match_ip_list(&forward.src_ip, ct.orig_src)
        && match_port_list(&forward.src_dport, ct.orig_dport)
        && match_port_list(&forward.dest_port, ct.reply_sport)
}

/// Which end of a connection to cut: not the router's, and not one with a
/// session on the router itself while the other will do.
fn choose_cut_ip(
    src_ip: IpAddr,
    dst_ip: IpAddr,
    prefer_src: bool,
    zones: &ZoneMap,
    local_tcp_peers: &HashSet<IpAddr>,
) -> Option<IpAddr> {
    let ends = if prefer_src {
        [src_ip, dst_ip]
    } else {
        [dst_ip, src_ip]
    };
    let mut others = ends.into_iter().filter(|ip| !zones.is_router_ip(*ip));
    let quiet = others.clone().find(|ip| !local_tcp_peers.contains(ip));
    quiet.or_else(|| others.next())
}

/// Computes the deduplicated list of non-router IP addresses to evict from
/// `/proc/net/nf_conntrack` for `restrictions`.
pub(super) fn targets_to_cut(
    restrictions: &Restrictions,
    conntrack_text: &str,
    zones: &ZoneMap,
    root: &Root,
    live: &Live,
) -> Vec<String> {
    if restrictions.is_empty() {
        return Vec::new();
    }

    let entries: Vec<CtEntry> = conntrack_text
        .lines()
        .filter_map(parse_conntrack_line)
        .collect();

    // Non-router peers with an active TCP session directly to the router (SSH, web UI).
    // Avoiding cutting these IPs when the remote endpoint can be cut instead keeps
    // admin sessions alive during firewall rule edits.
    let mut local_tcp_peers = HashSet::new();
    for ct in &entries {
        if ct.tcp_active && zones.is_local_flow(ct) {
            local_tcp_peers.extend([ct.orig_src, ct.orig_dst]);
        }
    }

    let macs = mac_ips(
        restrictions
            .drop_rules
            .iter()
            .chain(&restrictions.removed_allows)
            .chain(&restrictions.allows)
            .chain(restrictions.ways.iter().flatten().map(|(_, rule)| rule)),
        root,
        live,
    );

    let mut cut_ips: BTreeSet<IpAddr> = BTreeSet::new();
    for ct in &entries {
        if zones.is_local_flow(ct) {
            continue;
        }
        let (src_ip, dst_ip, _, _) = effective_endpoints(ct, zones);

        // Moving a device into or out of a tunnel already ends this
        // connection by its home address. The same save can remove the
        // tunnel's forwarding or enable its kill switch. Cutting the far
        // end too would break other devices' connections to that server.
        let [before, now] = &restrictions.ways;
        let mut rerouted = false;
        for ip in [src_ip, dst_ip] {
            if zones.all_inside_cidrs.iter().any(|c| c.contains(ip))
                && macs
                    .whose(ip)
                    .into_iter()
                    .any(|mac| way(before, ip, mac, ct, zones) != way(now, ip, mac, ct, zones))
            {
                let _ = cut_ips.insert(ip);
                rerouted = true;
            }
        }
        if rerouted {
            continue;
        }

        let cut_ip =
            |prefer_src| choose_cut_ip(src_ip, dst_ip, prefer_src, zones, &local_tcp_peers);

        for pair in &restrictions.blocked_pairs {
            if pair.family.matches(src_ip)
                && pair.family.matches(dst_ip)
                && zones.zone_contains(&pair.src, src_ip, ct)
                && zones.zone_contains(&pair.dest, dst_ip, ct)
            {
                // Prefer cutting the restricted VLAN client so LAN hosts talking to the
                // same remote server stay unaffected, unless the source is main LAN or
                // anywhere (into a zone that closed).
                let prefer_src = pair.src != "*" && !zones.is_lan_zone(&pair.src);
                cut_ips.extend(cut_ip(prefer_src));
            }
        }

        for rule in &restrictions.drop_rules {
            if matches_rule(rule, ct, zones, &macs, true) {
                // Prefer cutting the remote destination for DROP rules (preserving any
                // local host's unrelated sessions), except MAC-targeted device blocks.
                let prefer_src = !rule.src_mac.is_empty()
                    || rule.marked_by.iter().any(|mark| !mark.src_mac.is_empty());
                cut_ips.extend(cut_ip(prefer_src));
            }
        }

        // an address that may be any device's counts as one that's blocked
        let any = |rules: &[ForwardRule], unknown| {
            let mut rules = rules.iter();
            rules.any(|r| matches_rule(r, ct, zones, &macs, unknown))
        };
        let by = |list: &[PortForward]| list.iter().any(|f| came_by(f, ct, zones));
        if (any(&restrictions.removed_allows, true) && !any(&restrictions.allows, false))
            || (by(&restrictions.removed_forwards) && !by(&restrictions.forwards))
        {
            // the visitor, not the device it came to
            cut_ips.extend(cut_ip(true));
        }
    }

    cut_ips.into_iter().map(|ip| ip.to_string()).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use milkflint_sys::netlink::AF_INET;

    use super::super::policy::snapshot_from_firewall;
    use super::*;

    /// The networks' addresses, as `/etc/config/network` may give them.
    #[test]
    fn the_configured_networks_of_a_zone() {
        let net = "config interface 'loopback'\n\toption device 'lo'\n\toption ipaddr '127.0.0.1/8'\n\
            config interface 'a'\n\toption ifname 'br-a'\n\toption ipaddr '10.1.0.1'\n\toption netmask '255.255.0.0'\n\
            config interface 'b'\n\tlist ipaddr '10.2.0.1/24'\n\tlist ipaddr '10.2.0.1/24'\n\tlist ipaddr 'none'\n\
            config interface 'c'\n\toption ipaddr '10.3.0.1'\n\toption netmask '255.0.255.0'\n\
            config interface 'd'\n\toption ipaddr '10.4.0.1/33'\n\tlist addresses 'fd00:4::1/64'\n";
        let zone = |name: &str| {
            let text = format!("config zone\n\toption name '{name}'\n\tlist network '{name}'\n");
            let fw = Package::parse("firewall", &text).unwrap();
            snapshot_from_firewall(Some(&fw), None).zones
        };
        let networks = ["loopback", "a", "b", "c", "d"];
        let zones: Vec<ZoneSnap> = networks.into_iter().flat_map(zone).collect();
        let net = Package::parse("network", net).unwrap();
        let unread = Address {
            family: AF_INET,
            prefixlen: 24,
            ifindex: 10,
            address: None,
            local: None,
        };
        let map = ZoneMap::build(&zones, Some(&net), &[unread], &HashMap::new());
        let cidrs = |name: &str| {
            map.zones[name]
                .iter()
                .flat_map(|z| z.cidrs.iter().copied())
                .collect::<Vec<_>>()
        };
        let one = |text: &str| vec![Cidr::parse(text).unwrap()];
        assert_eq!(cidrs("loopback"), []);
        assert_eq!(cidrs("a"), one("10.1.0.0/16"));
        assert_eq!(cidrs("b"), one("10.2.0.0/24"));
        assert_eq!(cidrs("c"), [], "no such netmask");
        assert_eq!(cidrs("d"), one("fd00:4::/64"));
        let everything = Cidr::parse("10.0.0.0/0").unwrap();
        assert!(everything.contains(Ipv4Addr::new(198, 18, 0, 2).into()));
        assert!(!everything.contains(Ipv6Addr::LOCALHOST.into()));
    }

    #[test]
    fn lines_of_conntrack_that_say_less_or_more() {
        let whole = "ipv4 2 tcp 6 src=10.0.0.1 dst=10.0.0.2 src=10.0.0.2 dst=10.0.0.1";
        let plain = parse_conntrack_line(whole).unwrap();
        assert_eq!((plain.orig_sport, plain.reply_dport), (None, None));
        assert!(!plain.tcp_active);
        let more = format!("{whole} src=10.0.0.9 dst=10.0.0.9 [ASSURED] use=2");
        let active = CtEntry {
            tcp_active: true,
            ..plain
        };
        assert_eq!(parse_conntrack_line(&more), Some(active));
        let half = whole.rsplit_once(' ').unwrap().0;
        for less in ["", "ipv4 2 tcp", "ipv4 2 tcp six", half] {
            assert_eq!(parse_conntrack_line(less), None, "{less}");
        }
    }
}
