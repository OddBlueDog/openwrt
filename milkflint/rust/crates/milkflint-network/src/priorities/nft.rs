//! The table and both sets are replaced in single nft transactions. LAN
//! verdicts return from this hook only. Never write ECN, skb or ct marks.
use std::fmt::Write as _;

use super::detect::Flow;
use super::lan::Layout;
use super::policy::{Mode, Policy, Protocol, Source, TEAMS, Trust, ZOOM};

pub(super) const CLEAR: &str = "destroy table inet mf_priorities\n";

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
                let addrs = source
                    .lines()
                    .filter(|n| n.contains(':') == v6)
                    .collect::<Vec<_>>()
                    .join(", ");
                writeln!(out,"set {name}{family} {{ type {ty}; flags interval; auto-merge; elements = {{ {addrs} }}; }}").unwrap_or(());
            }
            writeln!(out,"set bulk{family} {{ type {ty} . {ty} . inet_proto . inet_service . inet_service; flags timeout; timeout 10s; size 16384; }}").unwrap_or(());
        }
        let special = if v6 {
            "::/128, ::1/128, ff00::/8, fe80::/10"
        } else {
            "0.0.0.0/8, 127.0.0.0/8, 169.254.0.0/16, 224.0.0.0/4, 255.255.255.255"
        };
        let local = layout
            .local
            .iter()
            .filter(|a| a.contains(':') == v6)
            .map(String::as_str)
            .chain([special])
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(out,"set local{family} {{ type {ty}; flags interval; auto-merge; elements = {{ {local} }}; }}").unwrap_or(());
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

pub(super) fn refresh(flows: &[(Flow, u64)]) -> String {
    let mut out = String::new();
    for family in ["4", "6"] {
        writeln!(out, "flush set inet mf_priorities bulk{family}").unwrap_or(());
        let mut entries = flows
            .iter()
            .filter(|(f, _)| f.src.is_ipv4() == (family == "4"))
            .peekable();
        if entries.peek().is_none() {
            continue;
        }
        write!(out, "add element inet mf_priorities bulk{family} {{ ").unwrap_or(());
        for (f, ms) in entries {
            let proto = if f.udp { "udp" } else { "tcp" };
            write!(
                out,
                "{} . {} . {proto} . {} . {} timeout {ms}ms, ",
                f.src, f.dst, f.sport, f.dport
            )
            .unwrap_or(());
        }
        out.push_str("}\n");
    }
    out
}
