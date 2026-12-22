//! The table and both sets are replaced in single nft transactions. LAN
//! verdicts return from this hook only. Never write ECN, skb or ct marks.
use std::fmt::Write as _;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use milkflint_core::inet::coalesce_intervals;
use milkflint_sys::nft::{Element, SetUpdate, replace_batch};

use super::detect::Flow;
use super::lan::Layout;
use super::policy::{Mode, Policy, Protocol, Source, TEAMS, Trust, ZOOM};

pub(super) const TABLE: &str = "mf_priorities";
/// Both tables: the classifier's, and the one that puts downloads' marks back
/// without Smart Queue (restore.rs).
pub(super) const CLEAR: &str =
    "destroy table inet mf_priorities\ndestroy table netdev mf_priorities\n";

fn overrides(out: &mut String, policy: &Policy, ip: &str, preset: bool) {
    let v6 = ip == "ip6";
    for (i, r) in policy
        .rules
        .iter()
        .enumerate()
        .filter(|(_, r)| r.enabled && r.preset == preset)
    {
        let mut line = String::new();
        if r.device.address().is_some_and(|a| a.is_ipv6() != v6) {
            continue;
        }
        match &r.device {
            Source::Any => (),
            Source::Mac(mac) => write!(line, "ether saddr {mac} ").unwrap_or(()),
            Source::Ip(a) => write!(line, "{ip} saddr {a} ").unwrap_or(()),
            Source::Subnet(n) => write!(line, "{ip} saddr {} ", n.cidr()).unwrap_or(()),
        }
        if let Some(n) = r.subnet {
            if n.0.is_ipv6() != v6 {
                continue;
            }
            write!(line, "{ip} daddr {} ", n.cidr()).unwrap_or(());
        }
        if let Some(dscp) = r.match_dscp {
            write!(line, "{ip} dscp {dscp} ").unwrap_or(());
        }
        let ports = r.ports(v6);
        let protocol = match r.protocol {
            Protocol::Any if ports.empty() && r.source_ports.empty() => "",
            Protocol::Any => "meta l4proto { tcp, udp } ",
            Protocol::Tcp => "meta l4proto tcp ",
            Protocol::Udp => "meta l4proto udp ",
        };
        line.push_str(protocol);
        if !r.source_ports.empty() {
            write!(line, "th sport {} ", r.source_ports).unwrap_or(());
        }
        if !ports.empty() {
            write!(line, "th dport {ports} ").unwrap_or(());
        }
        writeln!(
            out,
            "{line}counter name rule_{i} {ip} dscp set {} return",
            r.priority.dscp()
        )
        .unwrap_or(());
    }
}

// At most two set lookups per marked packet, independent of list length.
// The allow list is the complement of the deny list, over *both* keys.
fn trust_rules(out: &mut String, trust: &Trust, ip: &str) {
    if !trust.active() {
        return;
    }
    let mut macs = Vec::new();
    let mut ips = Vec::new();
    for source in &trust.exceptions {
        match source {
            Source::Mac(mac) => macs.push(mac.as_str()),
            Source::Ip(addr) if addr.is_ipv6() == (ip == "ip6") => ips.push(addr.to_string()),
            _ => (),
        }
    }
    let reset = format!("counter name ignored_client {ip} dscp set 0");
    let mut line = format!("{ip} dscp != 0");
    for (field, addresses) in [("ether", macs.join(", ")), (ip, ips.join(", "))] {
        if addresses.is_empty() {
            continue;
        }
        if trust.default {
            writeln!(out, "{line} {field} saddr {{ {addresses} }} {reset}").unwrap_or(());
        } else {
            write!(line, " {field} saddr != {{ {addresses} }}").unwrap_or(());
        }
    }
    if !trust.default {
        writeln!(out, "{line} {reset}").unwrap_or(());
    }
}

fn classes(out: &mut String, policy: &Policy, ip: &str, family: &str, main: bool) {
    let zone = if main { "home" } else { "guest" };
    writeln!(out, "chain {zone}{family} {{").unwrap_or(());
    overrides(out, policy, ip, false);
    if main {
        trust_rules(out, &policy.trust, ip);
    }
    if !policy.automatic {
        if main {
            writeln!(out, "{ip} dscp != 0 return").unwrap_or(());
            overrides(out, policy, ip, true);
        }
    } else if main {
        writeln!(out,"{ip} dscp {{ 48, 56 }} counter name reset_client {ip} dscp set 0 return\n{ip} dscp != 0 return").unwrap_or(());
        overrides(out, policy, ip, true);
        for (range, mark, name) in [
            ("50000-50019", 46, "teams_audio"),
            ("50020-50039", 34, "teams_video"),
        ] {
            writeln!(out,"udp dport 3478-3481 udp sport {range} {ip} daddr @teams{family} counter name {name} {ip} dscp set {mark} return").unwrap_or(());
        }
        writeln!(out,"udp dport {{ 3478-3479, 8801-8810 }} {ip} daddr @zoom{family} counter name zoom_media {ip} dscp set 34 return").unwrap_or(());
        if policy.downloads == Mode::Background || policy.p2p == Mode::Background {
            out.push_str("tcp flags & syn == syn return\n");
            writeln!(out,"meta l4proto {{ tcp, udp }} {ip} saddr . {ip} daddr . meta l4proto . th sport . th dport @bulk{family} counter name transfers {ip} dscp set 1 return").unwrap_or(());
        }
    } else {
        writeln!(
            out,
            "{ip} dscp != {{ 0, 1, 8 }} counter name reset_client {ip} dscp set 0 return"
        )
        .unwrap_or(());
    }
    out.push_str("}\n");
    if policy.watch {
        // A return from the class chain resumes here. The meter only
        // observes the result and cannot change forwarding or marking.
        writeln!(out,"chain measured_{zone}{family} {{\njump {zone}{family}\n{ip} dscp 32 update @watch_game {{ ether saddr counter }}\n{ip} dscp 46 update @watch_voice {{ ether saddr counter }}\n}}").unwrap_or(());
    }
}

/// The addresses of one family that aren't the internet: the router's, its
/// networks', and those that never leave a network.
pub(super) fn local(layout: &Layout, v6: bool) -> String {
    let special: &[&str] = if v6 {
        &["::/128", "::1/128", "ff00::/8", "fe80::/10"]
    } else {
        &[
            "0.0.0.0/8",
            "127.0.0.0/8",
            "169.254.0.0/16",
            "224.0.0.0/4",
            "255.255.255.255",
        ]
    };
    coalesce_intervals(
        layout
            .local
            .iter()
            .filter(|a| a.contains(':') == v6)
            .map(String::as_str)
            .chain(special.iter().copied()),
        v6,
    )
}

pub(super) fn render(layout: &Layout, policy: &Policy) -> String {
    let mut out = format!("{CLEAR}table inet mf_priorities {{\n");
    if policy.watch {
        for name in ["watch_game", "watch_voice"] {
            writeln!(
                out,
                "set {name} {{ type ether_addr; flags dynamic,timeout; timeout 1m; size 256; }}"
            )
            .unwrap_or(());
        }
    }
    if policy.trust.active() {
        out.push_str("counter ignored_client { }\n");
    }
    if policy.automatic {
        for name in [
            "teams_audio",
            "teams_video",
            "zoom_media",
            "transfers",
            "reset_client",
        ] {
            writeln!(out, "counter {name} {{ }}").unwrap_or(());
        }
    }
    for (i, _) in policy.rules.iter().enumerate().filter(|(_, r)| r.enabled) {
        writeln!(out, "counter rule_{i} {{ }}").unwrap_or(());
    }
    for (ip, family, ty) in [("ip", "4", "ipv4_addr"), ("ip6", "6", "ipv6_addr")] {
        let v6 = ip == "ip6";
        if policy.automatic {
            for (name, source) in [("teams", TEAMS), ("zoom", ZOOM)] {
                let addrs =
                    coalesce_intervals(source.lines().filter(|n| n.contains(':') == v6), v6);
                writeln!(
                    out,
                    "set {name}{family} {{ type {ty}; flags interval; elements = {{ {addrs} }}; }}"
                )
                .unwrap_or(());
            }
            writeln!(out,"set bulk{family} {{ type {ty} . {ty} . inet_proto . inet_service . inet_service; flags timeout; timeout 10s; size 16384; }}").unwrap_or(());
        }
        let local = local(layout, v6);
        writeln!(
            out,
            "set local{family} {{ type {ty}; flags interval; elements = {{ {local} }}; }}"
        )
        .unwrap_or(());
        classes(&mut out, policy, ip, family, true);
        classes(&mut out, policy, ip, family, false);
    }
    for (i, (dev, lan)) in layout.lans.iter().enumerate() {
        writeln!(out,"chain lan_{i} {{\ntype filter hook ingress device \"{dev}\" priority -10; policy accept;").unwrap_or(());
        out.push_str(
            "meta pkttype != host return\nip daddr @local4 return\nip6 daddr @local6 return\n",
        );
        for (only, except) in &lan.skip {
            if !only.is_empty() {
                write!(out, "ether saddr {{ {} }} ", only.join(", ")).unwrap_or(());
            }
            if !except.is_empty() {
                write!(out, "ether saddr != {{ {} }} ", except.join(", ")).unwrap_or(());
            }
            out.push_str("return\n");
        }
        let zone = if lan.main { "home" } else { "guest" };
        let prefix = if policy.watch { "measured_" } else { "" };
        for n in &lan.sources {
            let (ip, family) = if n.0.is_ipv4() {
                ("ip", "4")
            } else {
                ("ip6", "6")
            };
            writeln!(out, "{ip} saddr {} goto {prefix}{zone}{family}", n.cidr()).unwrap_or(());
        }
        out.push_str("}\n");
    }
    out.push_str("}\n");
    out
}

/// Encoded `NETLINK_NETFILTER` batch for atomically refreshing `bulk4` and `bulk6`.
#[derive(Debug)]
pub(super) struct RefreshBatch {
    pub(super) bytes: Vec<u8>,
    pub(super) ack_seq: u32,
    pub(super) v4: usize,
    pub(super) v6: usize,
}

/// Packs `ipv4_addr . ipv4_addr . inet_proto . inet_service . inet_service`
/// into the kernel's 4-byte-register-aligned concatenation layout (20 bytes).
pub(super) const fn flow_key_v4(
    src: Ipv4Addr,
    dst: Ipv4Addr,
    udp: bool,
    sport: u16,
    dport: u16,
) -> [u8; 20] {
    let [s0, s1, s2, s3] = src.octets();
    let [d0, d1, d2, d3] = dst.octets();
    let [sp0, sp1] = sport.to_be_bytes();
    let [dp0, dp1] = dport.to_be_bytes();
    let proto = if udp { 17 } else { 6 };
    [
        s0, s1, s2, s3, d0, d1, d2, d3, proto, 0, 0, 0, sp0, sp1, 0, 0, dp0, dp1, 0, 0,
    ]
}

/// Packs `ipv6_addr . ipv6_addr . inet_proto . inet_service . inet_service`
/// into the kernel's 4-byte-register-aligned concatenation layout (44 bytes).
pub(super) const fn flow_key_v6(
    src: Ipv6Addr,
    dst: Ipv6Addr,
    udp: bool,
    sport: u16,
    dport: u16,
) -> [u8; 44] {
    let [
        s0,
        s1,
        s2,
        s3,
        s4,
        s5,
        s6,
        s7,
        s8,
        s9,
        s10,
        s11,
        s12,
        s13,
        s14,
        s15,
    ] = src.octets();
    let [
        d0,
        d1,
        d2,
        d3,
        d4,
        d5,
        d6,
        d7,
        d8,
        d9,
        d10,
        d11,
        d12,
        d13,
        d14,
        d15,
    ] = dst.octets();
    let [sp0, sp1] = sport.to_be_bytes();
    let [dp0, dp1] = dport.to_be_bytes();
    let proto = if udp { 17 } else { 6 };
    [
        s0, s1, s2, s3, s4, s5, s6, s7, s8, s9, s10, s11, s12, s13, s14, s15, d0, d1, d2, d3, d4,
        d5, d6, d7, d8, d9, d10, d11, d12, d13, d14, d15, proto, 0, 0, 0, sp0, sp1, 0, 0, dp0, dp1,
        0, 0,
    ]
}

pub(super) fn refresh_batch(flows: &[(Flow, u64)]) -> io::Result<RefreshBatch> {
    let mut keys4 = Vec::new();
    let mut keys6 = Vec::new();
    for &(flow, timeout_ms) in flows {
        if timeout_ms == 0 {
            continue;
        }
        match (flow.src, flow.dst) {
            (IpAddr::V4(src), IpAddr::V4(dst)) => {
                keys4.push((
                    flow_key_v4(src, dst, flow.udp, flow.sport, flow.dport),
                    timeout_ms,
                ));
            }
            (IpAddr::V6(src), IpAddr::V6(dst)) => {
                keys6.push((
                    flow_key_v6(src, dst, flow.udp, flow.sport, flow.dport),
                    timeout_ms,
                ));
            }
            _ => {}
        }
    }
    let elems4: Vec<Element<'_>> = keys4
        .iter()
        .map(|(k, ms)| Element {
            key: k.as_slice(),
            timeout_ms: Some(*ms),
        })
        .collect();
    let elems6: Vec<Element<'_>> = keys6
        .iter()
        .map(|(k, ms)| Element {
            key: k.as_slice(),
            timeout_ms: Some(*ms),
        })
        .collect();
    let (bytes, ack_seq) = replace_batch(
        TABLE,
        &[
            SetUpdate {
                set: "bulk4",
                elements: &elems4,
            },
            SetUpdate {
                set: "bulk6",
                elements: &elems6,
            },
        ],
    )?;
    Ok(RefreshBatch {
        bytes,
        ack_seq,
        v4: elems4.len(),
        v6: elems6.len(),
    })
}
