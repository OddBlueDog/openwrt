//! The VPN client tunnels' settings, as the features that follow them read
//! them.
//!
//! "Send through a VPN" runs several client tunnels at once, any mix of
//! WireGuard and OpenVPN. A client tunnel is a network interface named
//! `wg_out`, `wg_out2`... or `ovpn_out`, `ovpn_out2`... with a routing rule
//! `<name>_via` whose mark `0x<s>0000000/0xf0000000` gives its slot `s`
//! (1 to 15). The slot gives everything else a tunnel has of its own: its
//! mark, its routing table (`2100 + s - 1`), its rules' priorities
//! (`1000 + 10(s - 1)`) and its DNS forwarder's port (`5455 + s - 1`).
//! `wg_out` is slot 1, so a router set up before there were several keeps
//! its numbers.
//!
//! [`Configs`] is the configs a fresh cursor reads (`None` for one that
//! isn't there) and, for OpenVPN tunnels, the runtime files `ovpn-event`
//! writes when they connect. Its methods answer, per tunnel, what the VPN
//! feature's tools, its page's object and AdGuard Home's monitor ask:
//! whether it's on and wanted, its kill switch, "Use VPN's DNS" and its
//! servers, the firewall rules marking its devices; and the sites that go
//! direct, one list for every tunnel.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, Ipv6Addr};

use milkflint_core::uc;
use serde_json::Value;

use crate::Root;
use crate::uci::{Package, Section, Uci, UciValue};

/// The first client tunnel's interface, slot 1 (the only one before there
/// were several).
pub const IFACE: &str = "wg_out";
/// MilkFlint's state folder.
pub const RUN_DIR: &str = "/var/run/milkflint";
/// The single tunnel's watcher state, from before there were several: it
/// goes at the VPN's start.
pub const LEGACY_STATE_FILE: &str = "/var/run/milkflint/vpn-tunnel.json";
/// ... and its down table.
pub const LEGACY_DOWN_TABLE: &str = "milkflint_vpn_down";
/// The tunnels' marks' mask (a slot is its top four bits).
pub const VPN_MASK: &str = "0xf0000000";
/// Slot 1's DNS forwarder ("Use VPN's DNS"); slot `s` has `+ s - 1`.
pub const VPN_DNS_PORT: u16 = 5455;
/// The highest slot.
pub const MAX_SLOT: u8 = 15;
/// Slot 1's routing table; slot `s` has `+ s - 1`.
pub const TABLE_BASE: u32 = 2100;
/// Slot 1's first routing rule priority; slot `s` has `+ 10(s - 1)`.
pub const PRIORITY_BASE: u32 = 1000;
/// The account AdGuard Home's VPN dnsproxy runs as (its lookups are marked
/// by uid).
pub const VPN_USER: &str = "adguardvpn";
/// The account the tunnels' DNS forwarders run as (each bound to its
/// tunnel's device, marked by that device rather than by uid).
pub const FORWARDER_USER: &str = "dnsmasq";
/// The router's own dnsmasq, as dnsmasq's `--server` takes it.
pub const DNSMASQ_LOCAL: &str = "127.0.0.1#53";

/// A client tunnel's protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// WireGuard and `AmneziaWG` share the same routing, DNS and watch policy.
    WireGuard,
    /// OpenVPN (`proto none` and an `openvpn.<name>` instance).
    OpenVpn,
}

impl Kind {
    /// As the page's status says it.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WireGuard => "wireguard",
            Self::OpenVpn => "openvpn",
        }
    }
}

/// A client tunnel: its name (its interface's and its device's), protocol
/// and slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tunnel {
    /// `wg_out[N]` or `ovpn_out[N]`.
    pub name: String,
    /// Its protocol.
    pub kind: Kind,
    /// 1 to [`MAX_SLOT`].
    pub slot: u8,
}

impl Tunnel {
    /// `wg_out` as it was before there were several: WireGuard, slot 1.
    pub fn legacy() -> Self {
        Self {
            name: IFACE.to_owned(),
            kind: Kind::WireGuard,
            slot: 1,
        }
    }

    /// Its mark, as a number (`slot << 28`).
    pub fn mark(&self) -> u32 {
        u32::from(self.slot)
            .checked_mul(0x1000_0000)
            .unwrap_or_default()
    }

    /// Its mark as the firewall writes it (`0x<s>0000000`).
    pub fn mark_hex(&self) -> String {
        format!("{:#010x}", self.mark())
    }

    /// nft's match for its marked packets.
    pub fn mark_match(&self) -> String {
        format!("meta mark & {VPN_MASK} == {}", self.mark_hex())
    }

    /// Its routing table.
    pub fn table(&self) -> u32 {
        TABLE_BASE
            .saturating_add(u32::from(self.slot))
            .saturating_sub(1)
    }

    /// Its first routing rule's priority (`+1` its table, `+2` the kill
    /// switch).
    pub fn priority(&self) -> u32 {
        PRIORITY_BASE.saturating_add(u32::from(self.slot).saturating_sub(1).saturating_mul(10))
    }

    /// Its DNS forwarder's port.
    pub fn dns_port(&self) -> u16 {
        VPN_DNS_PORT.saturating_add(u16::from(self.slot).saturating_sub(1))
    }

    /// Its watcher's state file.
    pub fn state_file(&self) -> String {
        state_file(&self.name)
    }

    /// Its watcher's down table.
    pub fn down_table(&self) -> String {
        down_table(&self.name)
    }
}

/// The metric of an OpenVPN tunnel's "no IPv6" route (`ovpn-event`).
///
/// A server that gives no IPv6 has `unreachable default` in its table,
/// ahead of netifd's `default dev <tunnel>`, so devices' IPv6 is turned
/// away at once rather than sent into a tunnel that drops it.
pub const NO_IPV6_METRIC: &str = "1";

/// The tables with that route, in `ip -6 route show table all type
/// unreachable`'s lines (a client tunnel's slot's only).
pub fn no_ipv6_tables(listed: &str) -> Vec<u32> {
    let mut out = Vec::new();
    for line in listed.lines() {
        let w: Vec<&str> = line.split_whitespace().collect();
        if w.first() != Some(&"unreachable") || w.get(1) != Some(&"default") {
            continue;
        }
        let after = |key: &str| {
            w.iter()
                .position(|x| *x == key)
                .and_then(|i| w.get(i.saturating_add(1)))
                .copied()
        };
        let Some(table) = after("table").and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let ours = (TABLE_BASE..TABLE_BASE.saturating_add(u32::from(MAX_SLOT))).contains(&table);
        if ours && after("metric") == Some(NO_IPV6_METRIC) && !out.contains(&table) {
            out.push(table);
        }
    }
    out
}

/// `ip -6 route <verb> unreachable default table <table> metric 1`.
pub fn no_ipv6_route(verb: &str, table: u32) -> Vec<String> {
    [
        "-6",
        "route",
        verb,
        "unreachable",
        "default",
        "table",
        &table.to_string(),
        "metric",
        NO_IPV6_METRIC,
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect()
}

/// A tunnel's watcher's state file (`{ up, since, reason, dns_ok }`).
pub fn state_file(name: &str) -> String {
    format!("{RUN_DIR}/vpn-tunnel-{name}.json")
}

/// A tunnel's watcher's down table (in family `inet`).
pub fn down_table(name: &str) -> String {
    format!("{LEGACY_DOWN_TABLE}_{name}")
}

/// An OpenVPN tunnel's runtime file, as `ovpn-event` writes it (`{ up,
/// since, ipv4, ipv6, dns, domains, remote }`).
pub fn runtime_file(name: &str) -> String {
    format!("{RUN_DIR}/ovpn-{name}.json")
}

/// A client tunnel's name: `^(wg_out|ovpn_out)([2-9]|1[0-6])?$`.
pub fn is_tunnel_name(s: &str) -> bool {
    let Some(n) = s
        .strip_prefix("wg_out")
        .or_else(|| s.strip_prefix("ovpn_out"))
    else {
        return false;
    };
    match n.as_bytes() {
        [] => true,
        [d] => (b'2'..=b'9').contains(d),
        [b'1', d] => (b'0'..=b'6').contains(d),
        _ => false,
    }
}

/// The slot in a `<name>_via` rule's mark: `0x<s>0000000/0xf0000000`, `s`
/// one hex digit from 1 (either case).
pub fn parse_slot(mark: &str) -> Option<u8> {
    let (value, bits) = uc::trim(mark).split_once('/')?;
    if !bits.eq_ignore_ascii_case(VPN_MASK) {
        return None;
    }
    let digits = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))?;
    let (first, rest) = digits.split_at_checked(1)?;
    if rest != "0000000" {
        return None;
    }
    u8::from_str_radix(first, 16)
        .ok()
        .filter(|s| (1..=MAX_SLOT).contains(s))
}

/// The zone of one of `tunnel`'s mark rules, and whether it's the IPv6
/// twin.
///
/// The rules are `<tunnel>_mark_<zone>` and `<tunnel>_mark6_<zone>`,
/// `<zone>` of a-z, 0-9 and `_`. `wg_out2_mark_lan` is `wg_out2`'s, never
/// `wg_out`'s.
pub fn mark_rule_zone<'a>(tunnel: &str, rule: &'a str) -> Option<(&'a str, bool)> {
    let rest = rule.strip_prefix(tunnel)?;
    let (zone, six) = match rest.strip_prefix("_mark_") {
        Some(z) => (z, false),
        None => (rest.strip_prefix("_mark6_")?, true),
    };
    let ok = !zone.is_empty()
        && zone
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    ok.then_some((zone, six))
}

/// A mark rule's `src_mac` as fw4 reads it: the MACs it matches, and those
/// it matches all but (`!<mac>`).
pub fn split_macs(list: &[String]) -> (Vec<String>, Vec<String>) {
    let (mut only, mut not) = (Vec::new(), Vec::new());
    for m in list {
        let m = uc::trim(m);
        if let Some(n) = m.strip_prefix('!') {
            if !uc::trim(n).is_empty() {
                not.push(uc::trim(n).to_owned());
            }
        } else if !m.is_empty() {
            only.push(m.to_owned());
        }
    }
    let lower =
        |l: &[String]| -> Vec<String> { l.iter().map(|m| m.to_ascii_lowercase()).collect() };
    let not_lc = lower(&not);
    only.retain(|m| !not_lc.contains(&m.to_ascii_lowercase()));
    (only, not)
}

/// `vpn-dns.uc`'s `as_list`: a uci list, or an option's words
/// (`split(trim(v), /[ \t]+/)`; one of only spaces is one empty word).
pub fn as_list(v: Option<&UciValue>) -> Vec<String> {
    crate::uci::as_list(v)
}

/// `v == text`: only a single value can be.
fn is(v: Option<&UciValue>, text: &str) -> bool {
    v.and_then(UciValue::as_str) == Some(text)
}

/// An IPv4 address as dnsmasq reads one: four numbers up to 255, and none
/// with a 0 before it, which would be an octal one.
pub fn is_ipv4(s: &str) -> bool {
    s.parse::<Ipv4Addr>().is_ok()
}

/// An IPv6 address, without an interface or a port.
pub fn is_ipv6(s: &str) -> bool {
    s.parse::<Ipv6Addr>().is_ok()
}

/// The files of [`Configs::load`].
pub const CONFIGS: [&str; 5] = ["network", "firewall", "milkflint", "dhcp", "openvpn"];

/// The configs the VPN reads, as a fresh cursor reads them (`None`: no
/// such file, or one libuci refuses), and the OpenVPN tunnels' runtime
/// files.
#[derive(Debug, Clone, Default)]
pub struct Configs {
    /// `milkflint`.
    pub milkflint: Option<Package>,
    /// `network`.
    pub network: Option<Package>,
    /// `firewall`.
    pub firewall: Option<Package>,
    /// `dhcp`.
    pub dhcp: Option<Package>,
    /// `openvpn`.
    pub openvpn: Option<Package>,
    /// The OpenVPN tunnels' runtime files' text, by tunnel.
    pub runtime: BTreeMap<String, String>,
}

impl Configs {
    /// The configs under `root`, and the runtime files of the OpenVPN
    /// tunnels they have.
    pub fn load(root: &Root) -> Self {
        let uci = Uci::new(root.clone());
        let get = |p: &str| uci.load(p).ok().flatten();
        let mut cfg = Self {
            milkflint: get("milkflint"),
            network: get("network"),
            firewall: get("firewall"),
            dhcp: get("dhcp"),
            openvpn: get("openvpn"),
            runtime: BTreeMap::new(),
        };
        for t in cfg.tunnels() {
            if t.kind == Kind::OpenVpn
                && let Some(text) = root.read(runtime_file(&t.name)).ok().flatten()
            {
                drop(cfg.runtime.insert(t.name, text));
            }
        }
        cfg
    }

    /// The router is an access point (no VPN client there).
    pub fn ap(&self) -> bool {
        is(
            self.milkflint.as_ref().and_then(|m| m.get("mode", "mode")),
            "ap",
        )
    }

    /// The tunnels' priority (`milkflint.vpn_tunnels.order`), highest
    /// first: tunnel names only, each once.
    pub fn order(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let list = as_list(
            self.milkflint
                .as_ref()
                .and_then(|m| m.get("vpn_tunnels", "order")),
        );
        for n in list {
            if is_tunnel_name(&n) && !out.contains(&n) {
                out.push(n);
            }
        }
        out
    }

    /// A tunnel's kind and slot, from its interface, its OpenVPN instance
    /// and its `_via` rule's mark (`wg_out` without one: slot 1).
    fn resolve(&self, iface: &Section) -> Option<Tunnel> {
        if iface.stype != "interface" || !is_tunnel_name(&iface.name) {
            return None;
        }
        let kind = match iface.get_str("proto") {
            Some("wireguard" | "amneziawg") => Kind::WireGuard,
            Some("none")
                if self
                    .openvpn
                    .as_ref()
                    .and_then(|o| o.section(&iface.name))
                    .is_some_and(|s| s.stype == "openvpn") =>
            {
                Kind::OpenVpn
            }
            _ => return None,
        };
        let via = self
            .network
            .as_ref()
            .and_then(|n| n.get_str(&format!("{}_via", iface.name), "mark"))
            .and_then(parse_slot);
        let slot = match via {
            Some(s) => s,
            None if iface.name == IFACE => 1,
            None => return None,
        };
        Some(Tunnel {
            name: iface.name.clone(),
            kind,
            slot,
        })
    }

    /// The client tunnels, in priority order (those `order` names first,
    /// then the rest by slot), each slot once: a second tunnel claiming a
    /// slot is left out, as its mark is the first one's.
    pub fn tunnels(&self) -> Vec<Tunnel> {
        let mut all: Vec<Tunnel> = self
            .network
            .iter()
            .flat_map(|n| n.of_type("interface"))
            .filter_map(|(_, i)| self.resolve(i))
            .collect();
        let order = self.order();
        let rank = |t: &Tunnel| {
            order
                .iter()
                .position(|n| *n == t.name)
                .unwrap_or(usize::MAX)
        };
        all.sort_by(|a, b| {
            rank(a)
                .cmp(&rank(b))
                .then(a.slot.cmp(&b.slot))
                .then(a.name.cmp(&b.name))
        });
        let mut out: Vec<Tunnel> = Vec::new();
        for t in all {
            if !out.iter().any(|o| o.slot == t.slot) {
                out.push(t);
            }
        }
        out
    }

    /// Which WireGuard interfaces need the separate `AmneziaWG` tool.
    pub fn amneziawg(&self, name: &str) -> bool {
        self.network.as_ref().and_then(|n| n.get_str(name, "proto")) == Some("amneziawg")
    }

    /// The tunnel named so, if it is one.
    pub fn tunnel(&self, name: &str) -> Option<Tunnel> {
        self.tunnels().into_iter().find(|t| t.name == name)
    }

    /// Its interface isn't turned off, and (OpenVPN) its instance is on.
    pub fn on(&self, t: &Tunnel) -> bool {
        let iface_on = self
            .network
            .as_ref()
            .and_then(|n| n.section(&t.name))
            .is_some_and(|i| !is(i.get("disabled"), "1"));
        iface_on
            && (t.kind == Kind::WireGuard
                || is(
                    self.openvpn
                        .as_ref()
                        .and_then(|o| o.get(&t.name, "enabled")),
                    "1",
                ))
    }

    /// The firewall's rules.
    pub fn rules(&self) -> impl Iterator<Item = &Section> {
        self.firewall
            .iter()
            .flat_map(|f| f.of_type("rule"))
            .map(|(_, s)| s)
    }

    /// The tunnel's mark rules that are on, each with its zone and whether
    /// it's the IPv6 twin.
    pub fn mark_rules<'a>(
        &'a self,
        t: &'a Tunnel,
    ) -> impl Iterator<Item = (&'a str, bool, &'a Section)> + 'a {
        self.rules().filter_map(|r| {
            if !crate::zones::enabled(r) {
                return None;
            }
            mark_rule_zone(&t.name, &r.name).map(|(z, six)| (z, six, r))
        })
    }

    /// `wg_out_skip`'s MACs, when it's on: `wg_out`'s every-home-device-but
    /// list, in configs not saved since there were several tunnels.
    pub fn legacy_skip(&self) -> Vec<String> {
        let mut skip: Vec<String> = Vec::new();
        for r in self.rules() {
            if r.name == "wg_out_skip" && crate::zones::enabled(r) {
                skip = as_list(r.get("src_mac"));
            }
        }
        skip
    }

    /// Devices are marked for it (a mark rule of its on).
    pub fn has_devices(&self, t: &Tunnel) -> bool {
        self.mark_rules(t).next().is_some()
    }

    /// `vpn-watch.uc`'s `wanted`, per tunnel: not an access point, the
    /// tunnel on, and devices marked for it.
    pub fn wanted(&self, t: &Tunnel) -> bool {
        !self.ap() && self.on(t) && self.has_devices(t)
    }

    /// The wanted tunnels, in priority order.
    pub fn wanted_tunnels(&self) -> Vec<Tunnel> {
        self.tunnels()
            .into_iter()
            .filter(|t| self.wanted(t))
            .collect()
    }

    /// Some tunnel is wanted.
    pub fn any_wanted(&self) -> bool {
        self.tunnels().iter().any(|t| self.wanted(t))
    }

    /// `vpn-watch.uc`'s `killswitch`, per tunnel: `network.<tunnel>_kill`
    /// there and not turned off (`disabled` one of 1, true, yes, on,
    /// enabled).
    pub fn killswitch(&self, t: &Tunnel) -> bool {
        self.network
            .as_ref()
            .and_then(|n| n.section(&format!("{}_kill", t.name)))
            .is_some_and(|r| {
                !matches!(
                    r.get_str("disabled"),
                    Some("1" | "true" | "yes" | "on" | "enabled")
                )
            })
    }

    /// The page's own settings for it: `milkflint.<tunnel>`, or for
    /// `wg_out` without one, `milkflint.vpn_client` as before.
    pub fn meta(&self, t: &Tunnel) -> Option<&Section> {
        let m = self.milkflint.as_ref()?;
        m.section(&t.name).or_else(|| {
            if t.name == IFACE {
                m.section("vpn_client")
            } else {
                None
            }
        })
    }

    /// "Use VPN's DNS" is on for it.
    pub fn use_vpn_dns(&self, t: &Tunnel) -> bool {
        is(self.meta(t).and_then(|m| m.get("use_vpn_dns")), "1")
    }

    /// An OpenVPN tunnel's runtime file, as JSON (`None` for none, or one
    /// that isn't an object).
    pub fn runtime(&self, t: &Tunnel) -> Option<Value> {
        self.runtime
            .get(&t.name)
            .and_then(|text| milkflint_core::ucjson::parse(text).ok())
            .filter(Value::is_object)
    }

    /// The domains an OpenVPN tunnel's server pushed (`domains` in its
    /// runtime file): names inside the VPN, whose private addresses are
    /// its DNS's own to give.
    pub fn pushed_domains(&self, t: &Tunnel) -> Vec<String> {
        self.runtime(t)
            .as_ref()
            .and_then(|r| r.get("domains"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    }

    /// The tunnel carries IPv6: WireGuard with an IPv6 address, OpenVPN
    /// with one from its server (a non-empty `ipv6` in its runtime file).
    pub fn has_ipv6(&self, t: &Tunnel) -> bool {
        match t.kind {
            Kind::WireGuard => as_list(
                self.network
                    .as_ref()
                    .and_then(|n| n.get(&t.name, "addresses")),
            )
            .iter()
            .any(|a| a.contains(':')),
            Kind::OpenVpn => match self.runtime(t).as_ref().and_then(|r| r.get("ipv6")) {
                Some(Value::String(s)) => !uc::trim(s).is_empty(),
                Some(Value::Array(a)) => !a.is_empty(),
                _ => false,
            },
        }
    }

    /// `vpn-dns.uc`'s `vpn_dns_servers`, per tunnel: the VPN's DNS servers
    /// its forwarder asks.
    ///
    /// With the tunnel wanted and "Use VPN's DNS" on: the manual list, or
    /// for OpenVPN without one, what its server pushed (`dns` in its
    /// runtime file); the ones that can be used (IPv6 ones only when the
    /// tunnel carries IPv6), each once. `None` when its forwarder shouldn't
    /// run in its normal mode.
    pub fn vpn_dns_servers(&self, t: &Tunnel) -> Option<Vec<String>> {
        if !self.wanted(t) || !self.use_vpn_dns(t) {
            return None;
        }
        let mut list: Vec<String> = as_list(self.meta(t).and_then(|m| m.get("dns")))
            .iter()
            .map(|d| uc::trim(d).to_owned())
            .filter(|d| !d.is_empty())
            .collect();
        if list.is_empty() && t.kind == Kind::OpenVpn {
            list = self
                .runtime(t)
                .as_ref()
                .and_then(|r| r.get("dns"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|d| uc::trim(d).to_owned())
                .collect();
        }
        let has_v6 = self.has_ipv6(t);
        let mut out: Vec<String> = Vec::new();
        for ip in list {
            if (is_ipv4(&ip) || (has_v6 && is_ipv6(&ip))) && !out.contains(&ip) {
                out.push(ip);
            }
        }
        (!out.is_empty()).then_some(out)
    }

    /// The sites that go direct (`direct_domains`).
    pub fn direct(&self, skipped: Option<&mut Vec<String>>) -> Vec<String> {
        direct_domains(self.dhcp.as_ref(), skipped)
    }

    /// An option of the router's dnsmasq (`dhcp.@dnsmasq[0]`).
    pub fn dnsmasq(&self, option: &str) -> Option<&UciValue> {
        self.dhcp.as_ref()?.get("@dnsmasq[0]", option)
    }
}

/// The VPN page's host rule (`host_name`): two labels or more, each 1 to 63
/// of a-z, 0-9 and `-`, not starting or ending with `-`, the last starting
/// with a letter; 253 at most.
pub fn host_name(s: &str) -> bool {
    if s.len() > 253 {
        return false;
    }
    let labels: Vec<&str> = s.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    let label_ok = |l: &&str| {
        let b = l.as_bytes();
        !b.is_empty()
            && b.len() <= 63
            && b.first() != Some(&b'-')
            && b.last() != Some(&b'-')
            && b.iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
    };
    labels.iter().all(label_ok)
        && labels
            .last()
            .and_then(|l| l.as_bytes().first())
            .is_some_and(u8::is_ascii_lowercase)
}

/// `direct_domains`: the sites that go direct.
///
/// The `domain` list of dhcp section `wg_out_direct` (one list for every
/// tunnel; the name is kept from when there was one), in lower case, the
/// ones that pass the page's host rule, once each; the others (as written,
/// once each) into `skipped` when given.
pub fn direct_domains(
    dhcp: Option<&Package>,
    mut skipped: Option<&mut Vec<String>>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for d in as_list(dhcp.and_then(|p| p.get("wg_out_direct", "domain"))) {
        let raw = uc::trim(&d);
        let name = raw.to_ascii_lowercase();
        if raw.is_empty() || out.contains(&name) {
            continue;
        }
        if host_name(&name) {
            out.push(name);
        } else if let Some(s) = skipped.as_deref_mut()
            && !s.iter().any(|x| x == raw)
        {
            s.push(raw.to_owned());
        }
    }
    out
}

/// Where Tailscale answers the tailnet's names, on every device it runs on.
pub const TAILNET_DNS: &str = "100.100.100.100";

/// The ending of the tailnet's names (`tail1234.ts.net`) in the Tailscale
/// page's forward, an entry of the router's dnsmasq's `server` list
/// (`/tail1234.ts.net/100.100.100.100`); `None` for any other entry.
pub fn tailnet_ending(server: &str) -> Option<&str> {
    let (ending, address) = server.strip_prefix('/')?.split_once('/')?;
    (address == TAILNET_DNS).then_some(ending)
}

/// The endings only the router itself can answer: the tailnet's, while its
/// names are on. A VPN's DNS knows nothing of them.
pub fn tailnet_endings(dhcp: Option<&Package>) -> Vec<String> {
    as_list(dhcp.and_then(|p| p.get("@dnsmasq[0]", "server")))
        .iter()
        .filter_map(|s| tailnet_ending(s))
        .filter(|e| host_name(e))
        .map(str::to_owned)
        .collect()
}

// ---- the tunnels' DNS forwarders ---------------------------------------------

/// A forwarder's mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForwarderMode {
    /// Asks the VPN's DNS.
    Normal,
    /// Answers only the direct sites (the tunnel down, the kill switch on).
    Refuse,
}

/// `forwarder_mode`, per tunnel: refuse while the tunnel is down with the
/// kill switch on.
///
/// That is: the tunnel is wanted, its kill switch on and its watcher's
/// state file (`state`, its text) says down; else normal. So a tunnel
/// turned off on its page while down never leaves a refusing forwarder
/// behind, whatever the state file still says. An OpenVPN tunnel that
/// takes its DNS servers from its server and hasn't connected yet (since
/// boot: its runtime file is new) refuses too: the watcher hasn't said
/// down yet, and without this the router's own DNS would answer meanwhile.
pub fn forwarder_mode(cfg: &Configs, t: &Tunnel, state: Option<&str>) -> ForwarderMode {
    if !cfg.wanted(t) || !cfg.killswitch(t) {
        return ForwarderMode::Normal;
    }
    let st = milkflint_core::ucjson::parse(state.unwrap_or("null")).unwrap_or(Value::Null);
    let down = st.as_object().is_some_and(|o| uc::loose_false(o.get("up")));
    let connected = || uc::truthy(cfg.runtime(t).as_ref().and_then(|r| r.get("up")));
    let waiting = t.kind == Kind::OpenVpn
        && cfg.use_vpn_dns(t)
        && cfg.vpn_dns_servers(t).is_none()
        && !connected();
    if down || waiting {
        ForwarderMode::Refuse
    } else {
        ForwarderMode::Normal
    }
}

/// Whether a tunnel's forwarder runs in `mode`: refuse mode, or "Use
/// VPN's DNS" on with servers.
pub fn forwarder_wanted(cfg: &Configs, t: &Tunnel, mode: ForwarderMode) -> bool {
    match mode {
        ForwarderMode::Refuse => cfg.wanted(t),
        ForwarderMode::Normal => cfg.vpn_dns_servers(t).is_some(),
    }
}

/// The tunnels whose forwarder runs, each with its mode (`state` gives a
/// tunnel's watcher's state file text), in priority order.
pub fn forwarders(
    cfg: &Configs,
    state: impl Fn(&Tunnel) -> Option<String>,
) -> Vec<(Tunnel, ForwarderMode)> {
    cfg.wanted_tunnels()
        .into_iter()
        .filter_map(|t| {
            let mode = forwarder_mode(cfg, &t, state(&t).as_deref());
            forwarder_wanted(cfg, &t, mode).then_some((t, mode))
        })
        .collect()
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

    fn pkg(name: &str, text: &str) -> Package {
        Package::parse(name, text).unwrap()
    }

    #[test]
    fn the_tailnets_ending_in_dnsmasqs_forwards() {
        let dhcp = pkg(
            "dhcp",
            "config dnsmasq\n\tlist server '9.9.9.9'\n\tlist server '/corp.example/10.0.0.1'\n\
             \tlist server '/tail1234.ts.net/100.100.100.100'\n\tlist server '/bad name/100.100.100.100'\n",
        );
        assert_eq!(tailnet_endings(Some(&dhcp)), ["tail1234.ts.net"]);
        let none = pkg("dhcp", "config dnsmasq\n\tlist server '100.100.100.100'\n");
        assert_eq!(tailnet_endings(Some(&none)), Vec::<String>::new());
        assert_eq!(tailnet_endings(None), Vec::<String>::new());
    }

    const NET: &str =
        "config interface 'wg_out'\n\toption proto 'wireguard'\n\tlist addresses '10.64.0.2/32'\n";
    const FW: &str = "config rule 'wg_out_mark_lan'\n\toption src 'lan'\n";
    const MF: &str = "config vpn_client 'vpn_client'\n\toption use_vpn_dns '1'\n\toption dns ' 10.64.0.1  fd00::1 10.64.0.1 300.1.1.1 1.2.3'\n";

    /// Configs from texts (empty: no such config).
    fn cfg(mf: &str, net: &str, fw: &str, ovpn: &str) -> Configs {
        let p = |name: &str, text: &str| (!text.is_empty()).then(|| pkg(name, text));
        Configs {
            milkflint: p("milkflint", mf),
            network: p("network", net),
            firewall: p("firewall", fw),
            dhcp: None,
            openvpn: p("openvpn", ovpn),
            runtime: BTreeMap::new(),
        }
    }

    fn wg(c: &Configs) -> Tunnel {
        c.tunnel("wg_out").unwrap()
    }

    #[test]
    fn names_and_slots() {
        for ok in [
            "wg_out",
            "wg_out2",
            "wg_out9",
            "wg_out10",
            "wg_out16",
            "ovpn_out",
            "ovpn_out3",
        ] {
            assert!(is_tunnel_name(ok), "{ok}");
        }
        for bad in [
            "wg_out1",
            "wg_out0",
            "wg_out17",
            "wg_out20",
            "wg_out_kill",
            "wg_in",
            "ovpn_in",
            "xwg_out",
            "wg_out2 ",
            "",
        ] {
            assert!(!is_tunnel_name(bad), "{bad}");
        }
        assert_eq!(parse_slot("0x10000000/0xf0000000"), Some(1));
        assert_eq!(parse_slot(" 0xa0000000/0xF0000000 "), Some(10));
        assert_eq!(parse_slot("0XF0000000/0xf0000000"), Some(15));
        for bad in [
            "0x00000000/0xf0000000",
            "0x10000000",
            "0x10000000/0xff000000",
            "0x11000000/0xf0000000",
            "0x1000000/0xf0000000",
            "0xg0000000/0xf0000000",
            "10000000/0xf0000000",
            "",
        ] {
            assert_eq!(parse_slot(bad), None, "{bad}");
        }
        let t = Tunnel {
            name: "ovpn_out".into(),
            kind: Kind::OpenVpn,
            slot: 3,
        };
        assert_eq!(
            (
                t.mark(),
                t.mark_hex(),
                t.table(),
                t.priority(),
                t.dns_port()
            ),
            (0x3000_0000, "0x30000000".to_owned(), 2102, 1020, 5457)
        );
        assert_eq!(t.mark_match(), "meta mark & 0xf0000000 == 0x30000000");
        assert_eq!(
            t.state_file(),
            "/var/run/milkflint/vpn-tunnel-ovpn_out.json"
        );
        assert_eq!(t.down_table(), "milkflint_vpn_down_ovpn_out");
        assert_eq!(
            runtime_file("ovpn_out"),
            "/var/run/milkflint/ovpn-ovpn_out.json"
        );
        let l = Tunnel::legacy();
        assert_eq!(
            (l.mark_hex(), l.table(), l.priority(), l.dns_port()),
            ("0x10000000".to_owned(), 2100, 1000, 5455)
        );
        let fifteen = Tunnel { slot: 15, ..l };
        assert_eq!(
            (
                fifteen.mark_hex(),
                fifteen.table(),
                fifteen.priority(),
                fifteen.dns_port()
            ),
            ("0xf0000000".to_owned(), 2114, 1140, 5469)
        );
        assert_eq!(
            mark_rule_zone("wg_out", "wg_out_mark_lan"),
            Some(("lan", false))
        );
        assert_eq!(
            mark_rule_zone("wg_out", "wg_out_mark6_guest2"),
            Some(("guest2", true))
        );
        assert_eq!(mark_rule_zone("wg_out", "wg_out2_mark_lan"), None);
        assert_eq!(
            mark_rule_zone("wg_out2", "wg_out2_mark_lan"),
            Some(("lan", false))
        );
        assert_eq!(mark_rule_zone("wg_out", "wg_out_mark_"), None);
        assert_eq!(mark_rule_zone("wg_out", "wg_out_mark_A"), None);
        assert_eq!(mark_rule_zone("wg_out", "wg_out_skip"), None);
    }

    #[test]
    fn tunnels_in_priority_order() {
        let net = "config interface 'wg_out'\n\toption proto 'wireguard'\n\
                   config interface 'ovpn_out'\n\toption proto 'none'\n\toption device 'ovpn_out'\n\
                   config interface 'wg_out2'\n\toption proto 'wireguard'\n\
                   config interface 'ovpn_out2'\n\toption proto 'none'\n\
                   config interface 'wg_out3'\n\toption proto 'wireguard'\n\
                   config interface 'wg_out4'\n\toption proto 'static'\n\
                   config interface 'wg_in'\n\toption proto 'wireguard'\n\
                   config rule 'ovpn_out_via'\n\toption mark '0x20000000/0xf0000000'\n\
                   config rule 'wg_out2_via'\n\toption mark '0x30000000/0xf0000000'\n\
                   config rule 'ovpn_out2_via'\n\toption mark '0x40000000/0xf0000000'\n\
                   config rule 'wg_out4_via'\n\toption mark '0x50000000/0xf0000000'\n";
        // ovpn_out2 has no OpenVPN instance; wg_out3 no slot; wg_out4 isn't a tunnel's proto
        let ovpn =
            "config openvpn 'ovpn_out'\n\toption enabled '1'\nconfig ovpn_device 'ovpn_out2'\n";
        let c = cfg("", net, "", ovpn);
        let names = |c: &Configs| -> Vec<(String, u8)> {
            c.tunnels().into_iter().map(|t| (t.name, t.slot)).collect()
        };
        assert_eq!(
            names(&c),
            [
                ("wg_out".into(), 1),
                ("ovpn_out".into(), 2),
                ("wg_out2".into(), 3)
            ]
        );
        assert_eq!(c.tunnel("ovpn_out").unwrap().kind, Kind::OpenVpn);
        assert_eq!(c.tunnel("wg_out").unwrap().kind, Kind::WireGuard);
        assert_eq!(c.tunnel("wg_out3"), None);
        // the page's order first, the rest by slot
        let mf = "config vpn_tunnels 'vpn_tunnels'\n\tlist order 'wg_out2'\n\tlist order 'nope'\n\tlist order 'wg_out2'\n\tlist order 'ovpn_out'\n";
        let c = cfg(mf, net, "", ovpn);
        assert_eq!(c.order(), ["wg_out2", "ovpn_out"]);
        assert_eq!(
            names(&c),
            [
                ("wg_out2".into(), 3),
                ("ovpn_out".into(), 2),
                ("wg_out".into(), 1)
            ]
        );
        // a slot claimed twice: the first in order keeps it
        let twice =
            format!("{net}config rule 'wg_out_via'\n\toption mark '0x30000000/0xf0000000'\n");
        let c = cfg("", &twice, "", ovpn);
        assert_eq!(names(&c), [("ovpn_out".into(), 2), ("wg_out".into(), 3)]);
        assert_eq!(c.tunnel("wg_out2"), None);
    }

    #[test]
    fn wanted_and_the_kill_switch() {
        let c = cfg("", NET, FW, "");
        let t = wg(&c);
        assert_eq!(t, Tunnel::legacy(), "wg_out without a _via rule is slot 1");
        assert!(c.wanted(&t) && c.any_wanted());
        let ap = cfg("config mode 'mode'\n\toption mode 'ap'\n", NET, FW, "");
        assert!(!ap.wanted(&t));
        let off = cfg(
            "",
            NET,
            "config rule 'wg_out_mark_lan'\n\toption enabled '0'\n",
            "",
        );
        assert!(!off.wanted(&t) && !off.any_wanted());
        // the whole pattern
        let odd = cfg("", NET, "config rule 'wg_out_mark_'\n", "");
        assert!(!odd.wanted(&t));
        // another tunnel's rule isn't this one's
        let other = cfg("", NET, "config rule 'wg_out2_mark_lan'\n", "");
        assert!(!other.wanted(&t));
        // the IPv6 twin alone counts
        let six = cfg("", NET, "config rule 'wg_out_mark6_lan'\n", "");
        assert!(six.wanted(&t));
        let disabled = cfg(
            "",
            "config interface 'wg_out'\n\toption proto 'wireguard'\n\toption disabled '1'\n",
            FW,
            "",
        );
        assert!(!disabled.wanted(&wg(&disabled)));
        assert!(!c.killswitch(&t));
        let kill = cfg(
            "",
            &format!("{NET}config rule 'wg_out_kill'\n\toption action 'unreachable'\n"),
            "",
            "",
        );
        assert!(kill.killswitch(&t));
        let kill_off = cfg(
            "",
            &format!("{NET}config rule 'wg_out_kill'\n\toption disabled 'yes'\n"),
            "",
            "",
        );
        assert!(!kill_off.killswitch(&t));
        assert!(!Configs::default().killswitch(&t));
        // OpenVPN: its instance on too
        let net = "config interface 'ovpn_out'\n\toption proto 'none'\n\
                   config rule 'ovpn_out_via'\n\toption mark '0x20000000/0xf0000000'\n\
                   config rule 'ovpn_out_kill'\n";
        let fw = "config rule 'ovpn_out_mark_lan'\n\tlist src_mac '!AA:BB:CC:DD:EE:FF'\n";
        let on = cfg(
            "",
            net,
            fw,
            "config openvpn 'ovpn_out'\n\toption enabled '1'\n",
        );
        let o = on.tunnel("ovpn_out").unwrap();
        assert!(on.wanted(&o) && on.killswitch(&o) && !on.wanted(&t));
        let off = cfg(
            "",
            net,
            fw,
            "config openvpn 'ovpn_out'\n\toption enabled '0'\n",
        );
        assert!(!off.wanted(&off.tunnel("ovpn_out").unwrap()));
    }

    #[test]
    fn its_dns_servers() {
        let c = cfg(MF, NET, FW, "");
        let t = wg(&c);
        assert_eq!(c.vpn_dns_servers(&t), Some(vec!["10.64.0.1".to_owned()]));
        let net6 = format!("{NET}\tlist addresses 'fd00::2/128'\n");
        let c6 = cfg(MF, &net6, FW, "");
        assert_eq!(
            c6.vpn_dns_servers(&t),
            Some(vec!["10.64.0.1".to_owned(), "fd00::1".to_owned()])
        );
        assert_eq!(
            cfg(MF, NET, "config rule 'wg_out_mark_'\n", "").vpn_dns_servers(&t),
            None
        );
        let off =
            "config vpn_client 'vpn_client'\n\toption use_vpn_dns '0'\n\toption dns '10.64.0.1'\n";
        assert_eq!(cfg(off, NET, FW, "").vpn_dns_servers(&t), None);
        let bad =
            "config vpn_client 'vpn_client'\n\toption use_vpn_dns '1'\n\toption dns '1.2.3.256'\n";
        assert_eq!(cfg(bad, NET, FW, "").vpn_dns_servers(&t), None);
        assert_eq!(cfg("", NET, FW, "").vpn_dns_servers(&t), None);
        // milkflint.wg_out, once the page has saved, over vpn_client
        let own = format!(
            "{MF}config vpn_tunnel 'wg_out'\n\toption use_vpn_dns '1'\n\tlist dns '9.9.9.9'\n"
        );
        assert_eq!(
            cfg(&own, NET, FW, "").vpn_dns_servers(&t),
            Some(vec!["9.9.9.9".to_owned()])
        );
        // vpn_client is wg_out's only
        let net2 = "config interface 'wg_out2'\n\toption proto 'wireguard'\n\
                    config rule 'wg_out2_via'\n\toption mark '0x20000000/0xf0000000'\n";
        let c2 = cfg(MF, net2, "config rule 'wg_out2_mark_lan'\n", "");
        assert_eq!(c2.vpn_dns_servers(&c2.tunnel("wg_out2").unwrap()), None);
    }

    #[test]
    fn openvpns_pushed_servers() {
        let net = "config interface 'ovpn_out'\n\toption proto 'none'\n\
                   config rule 'ovpn_out_via'\n\toption mark '0x20000000/0xf0000000'\n";
        let fw = "config rule 'ovpn_out_mark_lan'\n";
        let ovpn = "config openvpn 'ovpn_out'\n\toption enabled '1'\n";
        let mf = "config vpn_tunnel 'ovpn_out'\n\toption use_vpn_dns '1'\n";
        let mut c = cfg(mf, net, fw, ovpn);
        let t = c.tunnel("ovpn_out").unwrap();
        assert_eq!(c.vpn_dns_servers(&t), None, "nothing pushed yet");
        drop(c.runtime.insert(
            "ovpn_out".into(),
            r#"{"up":true,"ipv4":"10.8.0.2","ipv6":null,"dns":["10.8.0.1","fd00:8::1"," 10.8.0.1"]}"#.into(),
        ));
        assert!(!c.has_ipv6(&t));
        assert_eq!(c.vpn_dns_servers(&t), Some(vec!["10.8.0.1".to_owned()]));
        drop(c.runtime.insert(
            "ovpn_out".into(),
            r#"{"up":true,"ipv6":"fd00:8::2/64","dns":["10.8.0.1","fd00:8::1"]}"#.into(),
        ));
        assert!(c.has_ipv6(&t));
        assert_eq!(
            c.vpn_dns_servers(&t),
            Some(vec!["10.8.0.1".to_owned(), "fd00:8::1".to_owned()])
        );
        // a manual list wins over the pushed one
        let manual = format!("{mf}\tlist dns '1.1.1.1'\n");
        let mut m = cfg(&manual, net, fw, ovpn);
        m.runtime = c.runtime.clone();
        assert_eq!(m.vpn_dns_servers(&t), Some(vec!["1.1.1.1".to_owned()]));
        // a runtime file that isn't JSON is none
        drop(c.runtime.insert("ovpn_out".into(), "junk".into()));
        assert_eq!(c.vpn_dns_servers(&t), None);
    }

    #[test]
    fn what_an_openvpn_server_gives() {
        let net = "config interface 'ovpn_out'\n\toption proto 'none'\n\
                   config interface 'wg_out'\n\toption proto 'amneziawg'\n\
                   config rule 'ovpn_out_via'\n\toption mark '0x20000000/0xf0000000'\n";
        let mut c = cfg("", net, "", "config openvpn 'ovpn_out'\n");
        let t = c.tunnel("ovpn_out").unwrap();
        assert_eq!(
            (t.kind.as_str(), wg(&c).kind.as_str()),
            ("openvpn", "wireguard")
        );
        assert!(c.amneziawg("wg_out") && !c.amneziawg("ovpn_out") && !c.amneziawg("wg_out2"));
        assert_eq!(c.pushed_domains(&t), Vec::<String>::new());
        for (text, domains, ipv6) in [
            (
                r#"{"domains":["corp.example",7,"b.example"],"ipv6":["fd00::2"]}"#,
                2,
                true,
            ),
            (r#"{"domains":"corp.example","ipv6":[]}"#, 0, false),
            (r#"{"ipv6":" "}"#, 0, false),
            (r#"["corp.example"]"#, 0, false),
        ] {
            drop(c.runtime.insert("ovpn_out".into(), text.into()));
            assert_eq!(
                (c.pushed_domains(&t).len(), c.has_ipv6(&t)),
                (domains, ipv6),
                "{text}"
            );
        }
    }

    #[test]
    fn when_a_forwarder_runs() {
        use ForwarderMode::{Normal, Refuse};
        let kill = format!("{NET}config rule 'wg_out_kill'\n");
        let (up, down) = (Some(r#"{"up":true}"#), Some(r#"{"up":false}"#));
        let runs = |c: &Configs, state: Option<&str>| -> Vec<(String, ForwarderMode)> {
            forwarders(c, |_| state.map(str::to_owned))
                .into_iter()
                .map(|(t, mode)| (t.name, mode))
                .collect()
        };
        let wg = |mode| vec![("wg_out".to_owned(), mode)];
        // with the kill switch: refusing while the tunnel is down
        let c = cfg(MF, &kill, FW, "");
        assert_eq!(runs(&c, up), wg(Normal));
        assert_eq!(runs(&c, down), wg(Refuse));
        assert_eq!(runs(&c, None), wg(Normal));
        assert_eq!(runs(&c, Some("junk")), wg(Normal));
        // without it, the VPN's DNS or none at all
        assert_eq!(runs(&cfg(MF, NET, FW, ""), down), wg(Normal));
        assert_eq!(runs(&cfg("", NET, FW, ""), down), []);
        assert_eq!(runs(&cfg("", &kill, FW, ""), down), wg(Refuse));
        assert_eq!(runs(&cfg("", &kill, FW, ""), up), []);
        // turned off while it was down: the old state file changes nothing
        assert_eq!(runs(&cfg(MF, &kill, "", ""), down), []);

        // OpenVPN whose server hasn't given its DNS yet refuses from boot
        let mut c = cfg(
            "config vpn_tunnel 'ovpn_out'\n\toption use_vpn_dns '1'\n",
            "config interface 'ovpn_out'\n\toption proto 'none'\n\
             config rule 'ovpn_out_via'\n\toption mark '0x20000000/0xf0000000'\n\
             config rule 'ovpn_out_kill'\n",
            "config rule 'ovpn_out_mark_lan'\n",
            "config openvpn 'ovpn_out'\n\toption enabled '1'\n",
        );
        let ovpn = |mode| vec![("ovpn_out".to_owned(), mode)];
        assert_eq!(runs(&c, None), ovpn(Refuse));
        // connected, and it has none to give: the router's own answers
        drop(c.runtime.insert("ovpn_out".into(), r#"{"up":true}"#.into()));
        assert_eq!(runs(&c, None), []);
        let with_dns = r#"{"up":true,"dns":["10.8.0.1"]}"#;
        drop(c.runtime.insert("ovpn_out".into(), with_dns.into()));
        assert_eq!(runs(&c, None), ovpn(Normal));
    }

    #[test]
    fn devices_left_out_of_a_tunnel() {
        let texts = |l: &[&str]| -> Vec<String> { l.iter().map(|s| (*s).to_owned()).collect() };
        let list = texts(&[
            "AA:00:00:00:00:01",
            " ! aa:00:00:00:00:02 ",
            "!",
            "",
            "Aa:00:00:00:00:02",
        ]);
        assert_eq!(
            split_macs(&list),
            (texts(&["AA:00:00:00:00:01"]), texts(&["aa:00:00:00:00:02"]))
        );
        let skip = |rule: &str| cfg("", NET, &format!("{FW}{rule}"), "").legacy_skip();
        let rule = "config rule 'wg_out_skip'\n\tlist src_mac 'aa:00:00:00:00:01'\n";
        assert_eq!(skip(rule), ["aa:00:00:00:00:01"]);
        assert_eq!(
            skip(&format!("{rule}\toption enabled '0'\n")),
            Vec::<String>::new()
        );
        assert_eq!(skip(""), Vec::<String>::new());
    }

    #[test]
    fn the_route_that_turns_ipv6_away() {
        let listed = "unreachable default dev lo table 2100 metric 1 pref medium\n\
                      unreachable default dev lo table 2100 metric 1 pref medium\n\
                      unreachable default dev lo table 2101 metric 4278198272 error -101\n\
                      unreachable default dev lo table 2115 metric 1\n\
                      unreachable default dev lo metric 1\n\
                      unreachable fd00::/8 dev lo table 2102 metric 1\n\
                      default dev wg_out table 2103 metric 1\n\
                      unreachable default dev lo table 2114 metric 1\n\
                      unreachable default table\n";
        assert_eq!(no_ipv6_tables(listed), [2100, 2114]);
        assert_eq!(
            no_ipv6_route("del", 2100).join(" "),
            "-6 route del unreachable default table 2100 metric 1"
        );
    }

    #[test]
    fn load_reads_the_runtime_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let w = |p: &str, t: &str| {
            let p = root.path(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, t).unwrap();
        };
        w(
            "/etc/config/network",
            "config interface 'ovpn_out'\n\toption proto 'none'\nconfig rule 'ovpn_out_via'\n\toption mark '0x20000000/0xf0000000'\n\
             config interface 'wg_out'\n\toption proto 'wireguard'\n",
        );
        w("/etc/config/openvpn", "config openvpn 'ovpn_out'\n");
        w("/var/run/milkflint/ovpn-ovpn_out.json", "{\"up\":true}");
        w("/var/run/milkflint/ovpn-wg_out.json", "{\"up\":true}");
        let c = Configs::load(&root);
        assert_eq!(c.runtime.keys().collect::<Vec<_>>(), ["ovpn_out"]);
        assert_eq!(c.tunnels().len(), 2);
    }

    #[test]
    fn the_sites_that_go_direct() {
        let dhcp = pkg(
            "dhcp",
            "config domain 'wg_out_direct'\n\tlist domain 'BBC.co.uk'\n\tlist domain ' tv.example '\n\tlist domain 'bbc.co.uk'\n\tlist domain 'bad_name'\n\tlist domain 'bad_name'\n\tlist domain '1.2.3.4'\n\tlist domain ''\n",
        );
        let mut skipped = Vec::new();
        assert_eq!(
            direct_domains(Some(&dhcp), Some(&mut skipped)),
            vec!["bbc.co.uk".to_owned(), "tv.example".to_owned()]
        );
        assert_eq!(skipped, vec!["bad_name".to_owned(), "1.2.3.4".to_owned()]);
        let words = pkg(
            "dhcp",
            "config domain 'wg_out_direct'\n\toption domain 'a.example\tb.example'\n",
        );
        assert_eq!(
            direct_domains(Some(&words), None),
            vec!["a.example".to_owned(), "b.example".to_owned()]
        );
        assert!(host_name("a-b.c9") && !host_name("a.9c") && !host_name("-a.b") && !host_name("a"));
        assert!(!host_name(&format!("{}.com", "a".repeat(64))));
        assert!(host_name(&"a.".repeat(126)[..251]) && !host_name(&"a.".repeat(128)[..255]));
        let c = Configs {
            dhcp: Some(pkg("dhcp", "config dnsmasq\n\toption port '53'\n")),
            ..Configs::default()
        };
        assert_eq!(c.dnsmasq("port").and_then(UciValue::as_str), Some("53"));
        assert_eq!((c.dnsmasq("x"), c.direct(None)), (None, Vec::new()));
        assert_eq!(
            as_list(Some(&UciValue::Single("  ".into()))),
            vec![String::new()]
        );
    }

    /// What the router's own dnsmasq starts with as `--server=<ip>@<tunnel>`,
    /// and what it stops at or reads as another address.
    #[test]
    fn addresses_dnsmasq_can_ask() {
        for ip in ["10.0.0.255", "0.0.0.0"] {
            assert!(is_ipv4(ip) && !is_ipv6(ip), "{ip}");
        }
        for ip in ["fd00::1", "::1", "1:2:3:4:5:6:7:8", "64:ff9b::192.0.2.1"] {
            assert!(is_ipv6(ip) && !is_ipv4(ip), "{ip}");
        }
        for not in [
            // the first is read as 8.0.0.1
            "010.0.0.1",
            "10.0.0.256",
            "10.0.0.0256",
            "10.0.0",
            "",
            ":",
            ":::",
            "abc:",
            "123456:1",
            "1:2:3:4:5:6:7:8:9",
            "fd00::1::2",
            "fd00::1#53",
        ] {
            assert!(!is_ipv4(not) && !is_ipv6(not), "{not}");
        }
    }
}
