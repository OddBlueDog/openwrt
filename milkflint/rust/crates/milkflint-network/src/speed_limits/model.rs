//! What the limits are and where they go: pure functions of the configs, the
//! router's routes and its network devices, so the tests need no router.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write as _};
use std::net::{Ipv4Addr, Ipv6Addr};

use milkflint_sys::uci::{Package, as_list};

/// The sections the All devices page writes (`milkflint.sl_<mac>`).
pub const SECTION_TYPE: &str = "speed_limit";
/// The highest limit, kbit/s (10 Gbit/s): the page's own bound.
pub const MAX_KBIT: u32 = 10_000_000;
/// The lowest, kbit/s: below the page's 0.5 Mbit/s, so a typed limit is never
/// dropped here.
pub const MIN_KBIT: u32 = 100;
/// The prefix of the ifb devices that carry a device's queues, then `d`
/// (what it downloads) or `u` (what it uploads) and its MAC's twelve digits:
/// fifteen characters, the most a device name has.
pub const IFB_PREFIX: &str = "sl";
/// The chain-0 filters' priority on each port.
const DEVICE_PREF: u32 = 10;

/// A device's MAC address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Mac([u8; 6]);

impl Mac {
    /// `aa:bb:cc:dd:ee:ff` (or with `-`), either case; `None` for anything
    /// else, or for a group (multicast) or all-zero address, which no device
    /// sends from.
    pub fn parse(text: &str) -> Option<Self> {
        let mut bytes = [0_u8; 6];
        let mut parts = text.trim().split([':', '-']);
        for b in &mut bytes {
            let p = parts.next()?;
            if p.len() != 2 {
                return None;
            }
            *b = u8::from_str_radix(p, 16).ok()?;
        }
        if parts.next().is_some() {
            return None;
        }
        let group = bytes.first().is_some_and(|b| b & 1 != 0);
        (!group && bytes != [0; 6]).then_some(Self(bytes))
    }

    /// Its twelve hex digits, lower case.
    pub fn hex(&self) -> String {
        self.0.iter().fold(String::with_capacity(12), |mut s, b| {
            write!(s, "{b:02x}").unwrap_or(());
            s
        })
    }
}

impl fmt::Display for Mac {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, byte) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(":")?;
            }
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

/// One device's limits, kbit/s; `None` is no limit that way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limit {
    /// The device.
    pub mac: Mac,
    /// What it downloads.
    pub down: Option<u32>,
    /// What it uploads.
    pub up: Option<u32>,
}

/// What the configs say.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Settings {
    /// The limits, by MAC, each device once.
    pub limits: Vec<Limit>,
    /// Access point mode: another router routes, so nothing here applies.
    pub ap: bool,
    /// Hardware offloading with WED is on: it wins, as it does over Smart
    /// Queue.
    pub wed: bool,
    /// The firewall's hardware flow offloading is on: wired devices'
    /// established connections pass the limits by.
    pub hw_offload: bool,
}

/// A rate option: a whole number of kbit/s in range, `None` otherwise (0 or
/// unset: no limit).
fn kbit(text: Option<&str>) -> Option<u32> {
    let n: u32 = text?.trim().parse().ok()?;
    (MIN_KBIT..=MAX_KBIT).contains(&n).then_some(n)
}

/// The settings from `milkflint` and `firewall`.
pub fn settings(milkflint: Option<&Package>, firewall: Option<&Package>) -> Settings {
    let mut limits: Vec<Limit> = Vec::new();
    for (_, s) in milkflint.into_iter().flat_map(|p| p.of_type(SECTION_TYPE)) {
        let Some(mac) = s.get_str("mac").and_then(Mac::parse) else {
            continue;
        };
        let (down, up) = (kbit(s.get_str("download")), kbit(s.get_str("upload")));
        // the first section for a device counts
        if (down.is_some() || up.is_some()) && !limits.iter().any(|l| l.mac == mac) {
            limits.push(Limit { mac, down, up });
        }
    }
    limits.sort_by_key(|l| l.mac);
    let get = |section: &str, option: &str| milkflint.and_then(|p| p.get_str(section, option));
    let hw_offload = firewall
        .into_iter()
        .flat_map(|p| p.of_type("defaults"))
        .next()
        .is_some_and(|(_, s)| s.get_str("flow_offloading_hw") == Some("1"));
    Settings {
        limits,
        ap: get("mode", "mode") == Some("ap"),
        wed: get("wifi", "wed") == Some("1"),
        hw_offload,
    }
}

/// The devices on the internet side, from the configs: those of the
/// networks in a zone that masquerades (the `wan` zone), a PPPoE network's
/// session device too.
pub fn wan_devices(network: Option<&Package>, firewall: Option<&Package>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let zones = firewall.into_iter().flat_map(|p| p.of_type("zone"));
    for (_, z) in zones.filter(|(_, z)| z.get_str("masq") == Some("1")) {
        for net in as_list(z.get("network")) {
            let Some(s) = network.and_then(|p| p.section(&net)) else {
                continue;
            };
            for option in ["device", "ifname"] {
                for dev in as_list(s.get(option)) {
                    if !dev.is_empty() && !dev.starts_with('@') {
                        let _ = out.insert(dev);
                    }
                }
            }
            if s.get_str("proto") == Some("pppoe") {
                let _ = out.insert(format!("pppoe-{net}"));
            }
        }
    }
    out
}

/// An IPv4 network.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Net4 {
    /// Its address, the host bits clear.
    pub addr: Ipv4Addr,
    /// Its prefix length.
    pub len: u8,
}

/// An IPv6 network.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Net6 {
    /// Its address, the host bits clear.
    pub addr: Ipv6Addr,
    /// Its prefix length.
    pub len: u8,
}

impl fmt::Display for Net4 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.addr, self.len)
    }
}

impl fmt::Display for Net6 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.addr, self.len)
    }
}

/// `fe80::/10`: link-local, the router's router advertisements among it.
pub const LINK_LOCAL6: Net6 = Net6 {
    addr: Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0),
    len: 10,
};
/// `ff00::/8`: multicast.
pub const MULTICAST6: Net6 = Net6 {
    addr: Ipv6Addr::new(0xff00, 0, 0, 0, 0, 0, 0, 0),
    len: 8,
};
/// `224.0.0.0/4`: multicast.
pub const MULTICAST4: Net4 = Net4 {
    addr: Ipv4Addr::new(224, 0, 0, 0),
    len: 4,
};
/// `255.255.255.255/32`: a broadcast (a device asking for an address).
pub const BROADCAST4: Net4 = Net4 {
    addr: Ipv4Addr::BROADCAST,
    len: 32,
};

impl Net6 {
    /// Whether it's inside `outer`.
    pub fn within(&self, outer: &Self) -> bool {
        self.len >= outer.len && mask6(self.addr, outer.len) == outer.addr
    }
}

/// `addr` with the bits past `len` cleared.
fn mask6(addr: Ipv6Addr, len: u8) -> Ipv6Addr {
    let bits = u128::from(addr);
    let keep = u128::MAX
        .checked_shl(128_u32.saturating_sub(u32::from(len)))
        .unwrap_or(0);
    Ipv6Addr::from(bits & keep)
}

/// The routes that matter here.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Routes {
    /// The IPv4 networks each device has on its link (no gateway).
    pub v4: BTreeMap<String, BTreeSet<Net4>>,
    /// The same for IPv6.
    pub v6: BTreeMap<String, BTreeSet<Net6>>,
    /// The devices a default route goes out of: the internet side.
    pub defaults: BTreeSet<String>,
}

const RTF_GATEWAY: u32 = 0x2;
const RTF_REJECT: u32 = 0x200;

/// `/proc/net/route` and `/proc/net/ipv6_route`.
///
/// `/proc/net/route` prints each address's bytes as a number in the CPU's
/// order: these are read for a little-endian router (the Flint 2, the VM).
pub fn routes(route: &str, ipv6_route: &str) -> Routes {
    let mut r = Routes::default();
    for line in route.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        let (Some(dev), Some(dest), Some(gw), Some(flags), Some(mask)) =
            (f.first(), f.get(1), f.get(2), f.get(3), f.get(7))
        else {
            continue;
        };
        let hex = |t: &str| u32::from_str_radix(t, 16).ok();
        let (Some(dest), Some(gw), Some(flags), Some(mask)) =
            (hex(dest), hex(gw), hex(flags), hex(mask))
        else {
            continue;
        };
        if flags & RTF_REJECT != 0 {
            continue;
        }
        if dest == 0 && mask == 0 {
            let _ = r.defaults.insert((*dev).to_owned());
        } else if gw == 0 && flags & RTF_GATEWAY == 0 && mask != 0 {
            let len = u8::try_from(mask.count_ones()).unwrap_or(32);
            let addr = Ipv4Addr::from((dest & mask).to_le_bytes());
            let _ =
                r.v4.entry((*dev).to_owned())
                    .or_default()
                    .insert(Net4 { addr, len });
        }
    }
    for line in ipv6_route.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        let (Some(dest), Some(len), Some(hop), Some(flags), Some(dev)) =
            (f.first(), f.get(1), f.get(4), f.get(8), f.get(9))
        else {
            continue;
        };
        let (Some(dest), Some(len), Some(hop), Some(flags)) = (
            u128::from_str_radix(dest, 16).ok(),
            u8::from_str_radix(len, 16).ok(),
            u128::from_str_radix(hop, 16).ok(),
            u32::from_str_radix(flags, 16).ok(),
        ) else {
            continue;
        };
        if flags & RTF_REJECT != 0 || *dev == "lo" || len > 128 {
            continue;
        }
        if dest == 0 && len == 0 {
            let _ = r.defaults.insert((*dev).to_owned());
        } else if hop == 0 && flags & RTF_GATEWAY == 0 && len > 0 {
            let addr = mask6(Ipv6Addr::from(dest), len);
            let _ =
                r.v6.entry((*dev).to_owned())
                    .or_default()
                    .insert(Net6 { addr, len });
        }
    }
    r
}

/// A network device, as `/sys/class/net` has it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NetDev {
    /// Ethernet frames (`type` 1): a MAC address to match.
    pub ether: bool,
    /// A bridge, with these ports.
    pub ports: Option<Vec<String>>,
    /// A bridge's port.
    pub brport: bool,
    /// The devices it sits on (`lower_*`: a VLAN's port or bridge; a DSA
    /// port's conduit too).
    pub lowers: Vec<String>,
    /// A VLAN device (`DEVTYPE=vlan`): its frames go in and out through
    /// its lower.
    pub vlan: bool,
}

/// The devices the frames of `name` go in and out by, into `out`: a
/// bridge's ports, a VLAN device's lower's (its frames go through the port
/// under it, or the bridge's ports), else `name` itself. A subnet's bridge
/// whose port is the LAN bridge's VLAN device (br-lan.9) gets the LAN
/// bridge's ports, never the VLAN device as well: a packet would meet its
/// device's filters twice on the way, and its queue would count it twice.
fn edges(name: &str, devs: &BTreeMap<String, NetDev>, out: &mut BTreeSet<String>, depth: u8) {
    let Some(d) = devs.get(name) else {
        return;
    };
    // a bridge on a VLAN on a bridge is as deep as it goes
    if depth > 4 {
        return;
    }
    let next = depth.saturating_add(1);
    if let Some(ports) = &d.ports {
        for p in ports {
            edges(p, devs, out, next);
        }
    } else if d.vlan && !d.lowers.is_empty() {
        for l in &d.lowers {
            edges(l, devs, out, next);
        }
    } else {
        let _ = out.insert(name.to_owned());
    }
}

/// Whether the device is one of these limits' own ifbs.
pub fn is_ours(name: &str) -> bool {
    name.len() == 15
        && name.starts_with(IFB_PREFIX)
        && name.get(2..3).is_some_and(|d| d == "d" || d == "u")
        && name
            .get(3..)
            .is_some_and(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Where the limits go: the ports devices are on, and the networks that
/// count as local (traffic to and from them is never limited).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Lan {
    /// The devices the filters go on: each local network's bridge's ports,
    /// or the network's own device when it has no bridge.
    pub ports: BTreeSet<String>,
    /// The local IPv4 networks.
    pub v4: BTreeSet<Net4>,
    /// The local IPv6 networks (not link-local or multicast: those count
    /// anyway).
    pub v6: BTreeSet<Net6>,
}

/// The local side, from the routes and devices.
///
/// Every Ethernet-type device with a network on its link that isn't the
/// internet side's (a default route's device, or one the configs put
/// there), nor a bridge's port, nor an ifb. A WireGuard or PPP device has
/// no MAC addresses, so it's never one: remote access peers and VPN
/// tunnels aren't local.
pub fn lan(routes: &Routes, devs: &BTreeMap<String, NetDev>, wan: &BTreeSet<String>) -> Lan {
    let internet = |name: &str| {
        routes.defaults.contains(name)
            || wan.contains(name)
            || name == "lo"
            || name.starts_with("ifb")
            || is_ours(name)
    };
    let no_v6: BTreeSet<Net6> = BTreeSet::new();
    let mut out = Lan::default();
    let names: BTreeSet<&String> = routes.v4.keys().chain(routes.v6.keys()).collect();
    for name in names {
        let Some(dev) = devs.get(name) else {
            continue;
        };
        if !dev.ether || dev.brport || internet(name) {
            continue;
        }
        let v4 = routes.v4.get(name);
        let v6: Vec<Net6> = routes
            .v6
            .get(name)
            .unwrap_or(&no_v6)
            .iter()
            .filter(|n| !n.within(&LINK_LOCAL6) && !n.within(&MULTICAST6))
            .copied()
            .collect();
        if v4.is_none_or(BTreeSet::is_empty) && v6.is_empty() {
            continue;
        }
        out.v4.extend(v4.into_iter().flatten().copied());
        out.v6.extend(v6);
        // a bridge's ports; a VLAN on a bridge (br-lan.3): that bridge's
        edges(name, devs, &mut out.ports, 0);
    }
    out.ports
        .retain(|p| !internet(p) && devs.get(p).is_some_and(|d| d.ether));
    out
}

/// One of a device's queues: an ifb with CAKE at its limit.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ifb {
    /// `sld…` or `slu…`.
    pub name: String,
    /// The limit, kbit/s.
    pub kbit: u32,
    /// What the device uploads (redirected as it arrives).
    pub upload: bool,
}

/// The ifb for what a device downloads or uploads.
pub fn ifb_name(mac: Mac, upload: bool) -> String {
    format!(
        "{IFB_PREFIX}{}{}",
        if upload { 'u' } else { 'd' },
        mac.hex()
    )
}

/// What a run puts in place.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Plan {
    /// The ifbs, one a device and way.
    pub ifbs: Vec<Ifb>,
    /// The ports that get the filters.
    pub ports: Vec<String>,
    /// The ports left alone: another ingress qdisc is there (Smart Queue's
    /// own, set on that port by hand).
    pub taken: Vec<String>,
    /// `tc -batch`'s lines: the ifbs' queues, then each port's filters.
    pub setup: String,
    /// What it does, in a few words, for the log.
    pub summary: String,
}

/// Why there are no limits now, if there aren't.
pub const fn off_reason(s: &Settings) -> Option<&'static str> {
    if s.ap {
        Some("off: access point mode, where the main router routes")
    } else if s.wed {
        Some(
            "off: hardware offloading (WED) is on, and the connections it forwards would pass the limits by",
        )
    } else if s.limits.is_empty() {
        Some("none set")
    } else {
        None
    }
}

/// One port's filters, one way: chain 0 sends a limited device's packets to
/// its own chain, which lets local traffic pass and redirects the rest of
/// its IPv4 and IPv6 to the device's ifb. Downloads are matched on the way
/// out of the port (to the device: `egress`, the other end the source),
/// uploads on the way in (`ingress`, the other end the destination).
///
/// Every filter is `protocol all`, the IP version read from the header: a
/// frame with its VLAN tag held aside (a trunk port's, and a VLAN subnet's
/// on its way through the switch bridge) is 802.1Q to tc, not IP. The
/// u32 offsets count from the IP header, where the tag held aside changes
/// nothing. The kernel holds a VLAN tag aside on both sides of tc: the
/// receive path takes it out before tc ingress, and on the way out a VLAN
/// device's tag is written into the frame only after tc egress, as the
/// port sends it (`validate_xmit_vlan`).
fn port_filters(t: &mut String, port: &str, s: &Settings, lan: &Lan, upload: bool) {
    let (hook, ether, end) = if upload {
        ("ingress", "src", "dst")
    } else {
        ("egress", "dst", "src")
    };
    let mut v4: Vec<Net4> = lan.v4.iter().copied().collect();
    let mut v6: Vec<Net6> = lan.v6.iter().copied().collect();
    v6.push(LINK_LOCAL6);
    if upload {
        v4.extend([MULTICAST4, BROADCAST4]);
        v6.push(MULTICAST6);
    }
    let mut chain: u32 = 0;
    for l in &s.limits {
        chain = chain.saturating_add(1);
        if (if upload { l.up } else { l.down }).is_none() {
            continue;
        }
        let ifb = ifb_name(l.mac, upload);
        writeln!(
            t,
            "filter add dev {port} {hook} pref {DEVICE_PREF} protocol all u32 match ether {ether} {} action goto chain {chain}",
            l.mac
        )
        .unwrap_or(());
        for n in &v4 {
            writeln!(t, "filter add dev {port} {hook} chain {chain} pref 1 protocol all u32 match u8 0x40 0xf0 at 0 match ip {end} {n} action ok").unwrap_or(());
        }
        for n in &v6 {
            writeln!(t, "filter add dev {port} {hook} chain {chain} pref 2 protocol all u32 match u8 0x60 0xf0 at 0 match ip6 {end} {n} action ok").unwrap_or(());
        }
        for (pref, version) in [(3, "0x40"), (4, "0x60")] {
            writeln!(t, "filter add dev {port} {hook} chain {chain} pref {pref} protocol all u32 match u8 {version} 0xf0 at 0 action mirred egress redirect dev {ifb}").unwrap_or(());
        }
    }
}

/// What to put in place for `s` on `lan`, leaving the `taken` ports alone.
pub fn plan(s: &Settings, lan: &Lan, taken: &BTreeSet<String>) -> Plan {
    if let Some(why) = off_reason(s) {
        return Plan {
            summary: why.to_owned(),
            ..Plan::default()
        };
    }
    let mut p = Plan::default();
    for l in &s.limits {
        for (kbit, upload) in [(l.down, false), (l.up, true)] {
            if let Some(kbit) = kbit {
                p.ifbs.push(Ifb {
                    name: ifb_name(l.mac, upload),
                    kbit,
                    upload,
                });
            }
        }
    }
    for i in &p.ifbs {
        // an upload has already crossed its link: CAKE's ingress mode counts
        // what it drops too
        writeln!(
            p.setup,
            "qdisc replace dev {} root cake bandwidth {}kbit besteffort{}",
            i.name,
            i.kbit,
            if i.upload { " ingress" } else { "" }
        )
        .unwrap_or(());
    }
    for port in &lan.ports {
        if taken.contains(port) {
            p.taken.push(port.clone());
            continue;
        }
        p.ports.push(port.clone());
        writeln!(p.setup, "qdisc add dev {port} clsact").unwrap_or(());
        port_filters(&mut p.setup, port, s, lan, false);
        port_filters(&mut p.setup, port, s, lan, true);
    }
    let devices = s.limits.len();
    p.summary = format!(
        "{devices} device{} limited, on {} port{}{}{}",
        if devices == 1 { "" } else { "s" },
        p.ports.len(),
        if p.ports.len() == 1 { "" } else { "s" },
        if p.ports.is_empty() {
            String::new()
        } else {
            format!(" ({})", p.ports.join(", "))
        },
        if p.taken.is_empty() {
            String::new()
        } else {
            format!(
                "; left alone, as another ingress queue is there: {}",
                p.taken.join(", ")
            )
        },
    );
    if s.hw_offload {
        p.summary.push_str(
            "; hardware flow offloading is on, so wired devices' established connections pass the limits by",
        );
    }
    p
}

/// A qdisc, as `tc -j qdisc show` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Qdisc {
    /// Its device.
    pub dev: String,
    /// `cake`, `clsact`, `ingress`...
    pub kind: String,
    /// The device's root qdisc.
    pub root: bool,
}

/// `tc -j qdisc show`'s list (nothing for what isn't one).
pub fn qdiscs(json: &str) -> Vec<Qdisc> {
    let Ok(serde_json::Value::Array(list)) = serde_json::from_str(json) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|q| {
            Some(Qdisc {
                dev: q.get("dev")?.as_str()?.to_owned(),
                kind: q.get("kind")?.as_str()?.to_owned(),
                root: q.get("root").and_then(serde_json::Value::as_bool) == Some(true),
            })
        })
        .collect()
}

/// Whether a device has tc ingress (an `ingress` or `clsact` qdisc).
pub fn has_ingress(qdiscs: &[Qdisc], dev: &str) -> bool {
    qdiscs
        .iter()
        .any(|q| q.dev == dev && (q.kind == "clsact" || q.kind == "ingress"))
}

/// Whether a device has a `clsact` qdisc, the kind these limits put on a
/// port (sqm-scripts' is an `ingress`).
pub fn has_clsact(qdiscs: &[Qdisc], dev: &str) -> bool {
    qdiscs.iter().any(|q| q.dev == dev && q.kind == "clsact")
}

/// Whether a device's root qdisc is CAKE.
pub fn has_cake(qdiscs: &[Qdisc], dev: &str) -> bool {
    qdiscs
        .iter()
        .any(|q| q.dev == dev && q.root && q.kind == "cake")
}
