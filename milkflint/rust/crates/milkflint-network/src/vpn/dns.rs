//! The VPN client tunnels' DNS forwarders (`bin/vpn-dns.uc`), their pure
//! logic.
//!
//! When "Use VPN's DNS" is on for a tunnel, the devices marked for it have
//! their port-53 lookups sent to a dnsmasq of the tunnel's own on its port
//! (5455 for slot 1, one more a slot), run as `dnsmasq`, which asks the
//! VPN's servers bound to the tunnel's device (`--server=<ip>@<tunnel>`:
//! with the device gone a lookup fails, it never goes out another way);
//! local names (the home domain, the tailnet's, the DNS page's records,
//! private reverse lookups) and the sites that go direct still come from the router's own
//! dnsmasq. While a tunnel's watcher has it down with the kill switch on,
//! its forwarder runs in refuse mode ([`Mode::Refuse`]): only the direct
//! sites' names are answered. One table ([`ruleset`]) holds every running
//! forwarder's redirect, each matching its own tunnel's mark; it stays
//! loaded in both modes, behind the watchers' down tables.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use milkflint_core::names::digits;
use milkflint_core::uc::{self, truthy};
use milkflint_sys::uci::{UciValue, list_items};
pub use milkflint_sys::vpn::split_macs;
use milkflint_sys::vpn::{DNSMASQ_LOCAL, IFACE, Tunnel, as_list, tailnet_endings};
use milkflint_sys::zones;
use serde_json::Value;

pub use milkflint_sys::vpn::{
    Configs, ForwarderMode as Mode, forwarder_mode, forwarder_wanted, forwarders,
};

/// The forwarders' table.
pub const TABLE: &str = "milkflint_vpn_dns";
/// Where its table goes for diagnostics.
pub const NFT_FILE: &str = "/var/run/milkflint/vpn-dns.nft";
/// The sites that go direct as every forwarder reads them.
///
/// Its text is [`direct_servers_text`], kept by `vpn-direct`, which the
/// VPN's service runs before it starts them. The service names it as each
/// forwarder's file, so procd starts them again when the list changed.
pub const DIRECT_SERVERS: &str = "/var/run/milkflint/vpn-direct.servers";

fn name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

/// The domains of one of dnsmasq's `rebind_domain` entries, as it splits them.
///
/// "/a.example/b.example/" is two, with or without the slashes at the ends.
/// An empty one stands for every name without a dot: "/" is that alone, and
/// "//a.example/" has it beside its domain. What isn't a name is left out.
fn rebind_domains(entry: &str) -> impl Iterator<Item = &str> {
    let list = uc::trim(entry);
    let list = list.strip_prefix('/').unwrap_or(list);
    let list = list.strip_suffix('/').unwrap_or(list);
    list.split('/').map(uc::trim).filter(|d| {
        d.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    })
}

/// An option as a template writes it (`${v}`): a list as `%J`.
fn text_of(v: &UciValue) -> String {
    uc::template(Some(&v.to_ucode()))
}

/// The arguments both modes start with: the tunnel's port.
fn base_args(cfg: &Configs, t: &Tunnel) -> Vec<String> {
    let cachesize = cfg
        .dnsmasq("cachesize")
        .map_or_else(|| "1000".to_owned(), text_of);
    vec![
        "--conf-file=/dev/null".to_owned(),
        "--keep-in-foreground".to_owned(),
        // none: procd keeps the pid, and every tunnel's forwarder would
        // take dnsmasq's one /var/run/dnsmasq.pid (two starting together,
        // the second fails)
        "--pid-file=".to_owned(),
        "--no-resolv".to_owned(),
        "--no-hosts".to_owned(),
        "--no-poll".to_owned(),
        format!("--port={}", t.dns_port()),
        format!(
            "--cache-size={}",
            if digits(&cachesize) {
                cachesize.as_str()
            } else {
                "1000"
            }
        ),
        "--local-ttl=0".to_owned(),
    ]
}

/// The forwarders' servers file's text: one `server=/<name>/127.0.0.1#53`
/// a line per direct site, answered by the router's own dnsmasq (which
/// fills fw4's sets).
pub fn direct_servers_text(names: &[String]) -> String {
    let mut t = String::new();
    for d in names {
        writeln!(t, "server=/{d}/{DNSMASQ_LOCAL}").unwrap_or(());
    }
    t
}

/// `--servers-file=` [`DIRECT_SERVERS`] with a site that goes direct, in
/// both modes.
///
/// The sites are in a file, not an argument each: procd hands ubus every
/// forwarder's command line as one argument (128 KB at most), which a long
/// list times the tunnels would pass.
fn direct_servers(cfg: &Configs) -> Option<String> {
    (!cfg.direct(None).is_empty()).then(|| format!("--servers-file={DIRECT_SERVERS}"))
}

/// A tunnel's forwarder's dnsmasq arguments for `mode`.
///
/// `None` when it shouldn't run (normal mode without "Use VPN's DNS" and
/// servers; refuse mode for a tunnel that isn't wanted). Refuse mode has
/// no resolver and no default server: everything is refused but the
/// direct sites. In normal mode the VPN's servers are asked bound to the
/// tunnel's device (`<ip>@<tunnel>`).
pub fn dnsmasq_args(cfg: &Configs, t: &Tunnel, mode: Mode) -> Option<Vec<String>> {
    let mut out = base_args(cfg, t);
    if mode == Mode::Refuse {
        if !cfg.wanted(t) {
            return None;
        }
        out.extend(direct_servers(cfg));
        return Some(out);
    }
    let servers = cfg.vpn_dns_servers(t)?;
    // a list never matches the name pattern (its text has brackets)
    let domain = cfg
        .dnsmasq("domain")
        .map_or_else(|| "lan".to_owned(), text_of);
    let domain_ok = name_ok(&domain);
    let rebind = cfg.dnsmasq("rebind_protection").and_then(UciValue::as_str) != Some("0");
    let rebind_localhost = cfg.dnsmasq("rebind_localhost").and_then(UciValue::as_str) == Some("1");
    // local domain names and private reverse lookups still come from the main dnsmasq
    if domain_ok {
        out.push(format!("--server=/{domain}/{DNSMASQ_LOCAL}"));
    }
    // ... and the tailnet's names, which its rebind_domain lets through below
    for ending in tailnet_endings(cfg.dhcp.as_ref()) {
        out.push(format!("--server=/{ending}/{DNSMASQ_LOCAL}"));
    }
    for rev in ["168.192.in-addr.arpa", "10.in-addr.arpa", "d.f.ip6.arpa"] {
        out.push(format!("--server=/{rev}/{DNSMASQ_LOCAL}"));
    }
    for n in 16..=31 {
        out.push(format!("--server=/{n}.172.in-addr.arpa/{DNSMASQ_LOCAL}"));
    }

    // custom DNS records defined on the DNS page (dhcp domain sections)
    let mut custom: Vec<String> = Vec::new();
    for (_, d) in cfg.dhcp.iter().flat_map(|p| p.of_type("domain")) {
        let raw = d.get("name").map_or_default(text_of);
        let name = uc::trim(&raw);
        if name.is_empty() || !name_ok(name) || custom.iter().any(|c| c == name) {
            continue;
        }
        custom.push(name.to_owned());
        out.push(format!("--server=/{name}/{DNSMASQ_LOCAL}"));
    }

    // sites that go direct (the VPN page): the router's own DNS fills their fw4 sets
    out.extend(direct_servers(cfg));
    out.extend(servers.iter().map(|s| format!("--server={s}@{}", t.name)));

    if rebind {
        out.push("--stop-dns-rebind".to_owned());
        if rebind_localhost {
            out.push("--rebind-localhost-ok".to_owned());
        }
        if domain_ok {
            out.push(format!("--rebind-domain-ok=/{domain}/"));
        }
        out.extend(custom.iter().map(|d| format!("--rebind-domain-ok=/{d}/")));
        // the exceptions the router's own DNS has, no more: its init script
        // passes over one that isn't in a list
        out.extend(
            list_items(cfg.dnsmasq("rebind_domain"))
                .iter()
                .flat_map(|entry| rebind_domains(entry))
                .map(|d| format!("--rebind-domain-ok=/{d}/")),
        );
        // the VPN's own domains, as its server pushed them (a work
        // network's names): their private addresses are its DNS's to give
        out.extend(
            cfg.pushed_domains(t)
                .iter()
                .filter(|d| name_ok(d))
                .map(|d| format!("--rebind-domain-ok=/{d}/")),
        );
    }
    Some(out)
}

/// A network's device, from netifd's `network.interface dump` (its l3
/// device, else its device), falling back to UCI's `device` (or `ifname`)
/// for one that isn't up yet.
pub fn l3_devices(cfg: &Configs, dump: Option<&Value>) -> BTreeMap<String, Value> {
    let mut l3: BTreeMap<String, Value> = BTreeMap::new();
    let list = dump
        .and_then(|d| d.get("interface"))
        .and_then(Value::as_array);
    for i in list.into_iter().flatten() {
        let (l3d, dev) = (i.get("l3_device"), i.get("device"));
        if truthy(l3d) || truthy(dev) {
            let v = l3d
                .filter(|v| !v.is_null())
                .or(dev)
                .cloned()
                .unwrap_or(Value::Null);
            drop(l3.insert(uc::template(i.get("interface")), v));
        }
    }
    for (_, i) in cfg.network.iter().flat_map(|p| p.of_type("interface")) {
        let (dev, ifname) = (i.get("device"), i.get("ifname"));
        if !truthy(l3.get(&i.name))
            && let Some(v) = dev.or(ifname)
        {
            drop(l3.insert(i.name.clone(), v.to_ucode()));
        }
    }
    l3
}

/// The firewall zones' devices (their own `device`s, then their networks'),
/// by zone name, and the inside zones' (no masquerading, not turned off),
/// each once in the order met.
pub fn zone_devs(
    cfg: &Configs,
    l3: &BTreeMap<String, Value>,
) -> (BTreeMap<String, Vec<Value>>, Vec<Value>) {
    let mut by_name: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut inside: Vec<Value> = Vec::new();
    for z in zones::active(cfg.firewall.as_ref()) {
        let mut devs: Vec<Value> = as_list(z.get("device"))
            .into_iter()
            .map(Value::String)
            .collect();
        for n in as_list(z.get("network")) {
            if let Some(d) = l3.get(&n).filter(|d| truthy(*d)) {
                devs.push(d.clone());
            }
        }
        if !zones::masquerades(z) {
            for d in &devs {
                if !inside.contains(d) {
                    inside.push(d.clone());
                }
            }
        }
        let name = uc::template(z.get("name").map(UciValue::to_ucode).as_ref());
        let devices = by_name.entry(name).or_default();
        for d in devs {
            if !devices.contains(&d) {
                devices.push(d);
            }
        }
    }
    (by_name, inside)
}

/// ucode's `sort(list)`: as text, byte by byte (musl's order for ties).
fn uc_sort(list: &mut [Value]) {
    milkflint_core::uc_sort::sort_by(list, |a, b| {
        uc::template(Some(a)).cmp(&uc::template(Some(b)))
    });
}

/// `zone_devices`: the inside zones' devices (`home`) and those of the
/// zones the DNS page's intercept covers (`intercept`), each sorted.
pub fn zone_devices(cfg: &Configs, l3: &BTreeMap<String, Value>) -> (Vec<Value>, Vec<Value>) {
    let (by_name, mut inside) = zone_devs(cfg, l3);
    let mut caught: Vec<Value> = Vec::new();
    for (_, r) in cfg.firewall.iter().flat_map(|p| p.of_type("redirect")) {
        if !zones::dns_intercept(r) {
            continue;
        }
        let src = uc::template(r.get("src").map(UciValue::to_ucode).as_ref());
        for d in by_name.get(&src).into_iter().flatten() {
            if !caught.contains(d) {
                caught.push(d.clone());
            }
        }
    }
    uc_sort(&mut inside);
    uc_sort(&mut caught);
    (inside, caught)
}

/// Whether `/etc/passwd`'s text has the account `user` (a line starting
/// `<user>:`).
pub fn has_user(passwd: &str, user: &str) -> bool {
    passwd
        .split('\n')
        .any(|l| l.strip_prefix(user).is_some_and(|r| r.starts_with(':')))
}

fn nft_set(t: &mut String, name: &str, elems: &[Value]) {
    let names: Vec<&str> = elems.iter().filter_map(super::model::ifname_ok).collect();
    // writing to a String can't fail
    write!(t, "\tset {name} {{\n\t\ttype ifname\n").unwrap_or(());
    if !names.is_empty() {
        let list: Vec<String> = names.iter().map(|d| format!("\"{d}\"")).collect();
        writeln!(t, "\t\telements = {{ {} }}", list.join(", ")).unwrap_or(());
    }
    t.push_str("\t}\n");
}

/// The forwarders' table: each running forwarder's port takes its tunnel's
/// marked devices' lookups.
///
/// Includes lookups to the router and those the DNS page intercepts.
/// dnsmasq selects the tunnel with @device. A subsequent route lookup
/// triggered by mwan3's OUTPUT mark can lose that device constraint. Stamp
/// the slot before mangle, while the original output device is still known.
pub fn ruleset(tunnels: &[Tunnel], home: &[Value], intercept: &[Value]) -> String {
    let mut t = format!("table inet {TABLE}\ndelete table inet {TABLE}\ntable inet {TABLE} {{\n");
    nft_set(&mut t, "home", home);
    nft_set(&mut t, "intercept", intercept);
    t.push_str(
        "\tchain upstream {\n\t\ttype filter hook output priority mangle - 1; policy accept;\n",
    );
    for tun in tunnels {
        writeln!(t, "\t\toifname \"{}\" meta l4proto {{ tcp, udp }} th dport 53 meta mark set meta mark & 0x0fffffff | {} counter", tun.name, tun.mark_hex()).unwrap_or(());
    }
    t.push_str("\t}\n");
    t.push_str(
        "\tchain dstnat {\n\t\ttype nat hook prerouting priority dstnat - 2; policy accept;\n",
    );
    for tun in tunnels {
        let (mark, port, name) = (tun.mark_match(), tun.dns_port(), &tun.name);
        // writing to a String can't fail
        writeln!(t, "\t\t{mark} meta l4proto {{ tcp, udp }} th dport 53 iifname @home fib daddr type local counter redirect to :{port} comment \"MilkFlint: {name}'s devices' lookups to the router go to its VPN DNS\"").unwrap_or(());
        writeln!(t, "\t\t{mark} meta l4proto {{ tcp, udp }} th dport 53 iifname @intercept counter redirect to :{port} comment \"MilkFlint: caught lookups from {name}'s devices go to its VPN DNS\"").unwrap_or(());
    }
    t.push_str("\t}\n}\n");
    t
}

/// What `vpn_device_addresses` asks for.
///
/// The MACs whose addresses go (the rules marking some home devices), and
/// the devices whose neighbours go (a whole zone's), each with the MACs
/// left out (a rule's `!<mac>` entries: every device but those).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Marked {
    /// The marked devices' MACs, one list a rule.
    pub macs: Vec<Vec<String>>,
    /// The zones' devices, and the MACs whose addresses are left out.
    pub zones: Vec<(Vec<Value>, Vec<String>)>,
}

/// The devices using tunnel `t` now, as its mark rules say.
///
/// A zone's listed devices (their MACs), else every neighbour on the
/// zone's devices but the `!<mac>` ones (and on `wg_out`'s home network,
/// `wg_out_skip`'s); a rule's IPv6 twin marks the same devices as the
/// rule.
pub fn marked(cfg: &Configs, l3: &BTreeMap<String, Value>, t: &Tunnel) -> Marked {
    let (by_name, _) = zone_devs(cfg, l3);
    let skip = if t.name == IFACE {
        cfg.legacy_skip()
    } else {
        Vec::new()
    };
    let rules: Vec<_> = cfg.mark_rules(t).collect();
    let mut out = Marked::default();
    for (zone, six, r) in &rules {
        if *six && rules.iter().any(|(z, s, _)| z == zone && !*s) {
            continue;
        }
        let (only, mut not) = split_macs(&as_list(r.get("src_mac")));
        if !only.is_empty() {
            out.macs.push(only);
            continue;
        }
        if *zone == "lan" {
            not.extend(skip.iter().cloned());
        }
        let src = uc::template(r.get("src").map(UciValue::to_ucode).as_ref());
        out.zones
            .push((by_name.get(&src).cloned().unwrap_or_default(), not));
    }
    out
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::too_many_lines,
    reason = "tests"
)]
mod tests;
