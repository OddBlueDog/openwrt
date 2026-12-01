//! The VPN client's DNS forwarder (`bin/vpn-dns.uc`), its pure logic.
//!
//! When "Use VPN's DNS" is on, devices marked for the WireGuard client have
//! their port-53 lookups sent to a dnsmasq of their own on port 5455, run as
//! `adguardvpn`, whose lookups are marked for the tunnel; local names (the
//! home domain, the DNS page's records, private reverse lookups) and the
//! sites that go direct still come from the router's own dnsmasq. While the
//! tunnel watcher has the tunnel down with the kill switch on, the
//! forwarder runs in refuse mode ([`Mode::Refuse`]): only the direct sites'
//! names are answered. Its table ([`ruleset`]) stays loaded in both modes,
//! behind the watcher's down table.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use milkflint_core::uc::{self, truthy};
use milkflint_sys::Root;
use milkflint_sys::uci::{Package, Section, Uci, UciValue};
use milkflint_sys::vpn::{
    self, DNSMASQ_LOCAL, VPN_DNS_PORT, VPN_MARK, VPN_MASK, VPN_USER, as_list,
};
use serde_json::Value;

use super::model::loose_false;

/// The forwarder's table.
pub const TABLE: &str = "milkflint_vpn_dns";
/// Where its table goes for `nft -f`.
pub const NFT_FILE: &str = "/var/run/milkflint/vpn-dns.nft";

/// The configs the VPN reads, as a fresh cursor reads them (`None`: no
/// such file, or one libuci refuses).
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
}

impl Configs {
    /// The four configs under `root`.
    pub fn load(root: &Root) -> Self {
        let uci = Uci::new(root.clone());
        let get = |p: &str| uci.load(p).ok().flatten();
        Self {
            milkflint: get("milkflint"),
            network: get("network"),
            firewall: get("firewall"),
            dhcp: get("dhcp"),
        }
    }

    /// The tunnel is wanted (`vpn-watch.uc`'s `wanted`).
    pub fn wanted(&self) -> bool {
        vpn::wanted(
            self.milkflint.as_ref(),
            self.network.as_ref(),
            self.firewall.as_ref(),
        )
    }

    /// Its kill switch.
    pub fn killswitch(&self) -> bool {
        vpn::killswitch(self.network.as_ref())
    }

    /// "Use VPN's DNS" servers (`vpn_dns_servers`).
    pub fn servers(&self) -> Option<Vec<String>> {
        vpn::vpn_dns_servers(
            self.milkflint.as_ref(),
            self.network.as_ref(),
            self.firewall.as_ref(),
        )
    }

    /// The sites that go direct (`direct_domains`).
    pub fn direct(&self, skipped: Option<&mut Vec<String>>) -> Vec<String> {
        vpn::direct_domains(self.dhcp.as_ref(), skipped)
    }

    fn rules(&self) -> impl Iterator<Item = &Section> {
        self.firewall
            .iter()
            .flat_map(|f| f.of_type("rule"))
            .map(|(_, s)| s)
    }

    fn dnsmasq(&self, option: &str) -> Option<&UciValue> {
        self.dhcp.as_ref()?.get("@dnsmasq[0]", option)
    }
}

/// The forwarder's mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Asks the VPN's DNS.
    Normal,
    /// Answers only the direct sites (the tunnel down, the kill switch on).
    Refuse,
}

/// `forwarder_mode`: refuse while the tunnel is down with the kill switch on.
///
/// That is: the VPN is wanted, its kill switch on and the watcher's state
/// file (`state`, its text) says down; else normal. So the VPN turned off on its page while down never leaves a
/// refusing forwarder behind, whatever the state file still says.
pub fn forwarder_mode(cfg: &Configs, state: Option<&str>) -> Mode {
    if !cfg.wanted() || !cfg.killswitch() {
        return Mode::Normal;
    }
    let st = milkflint_core::ucjson::parse(state.unwrap_or("null")).unwrap_or(Value::Null);
    if st.as_object().is_some_and(|o| loose_false(o.get("up"))) {
        Mode::Refuse
    } else {
        Mode::Normal
    }
}

/// `/^[A-Za-z0-9.-]+$/`.
fn name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

/// `/^[0-9]+$/`.
fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// An option as a template writes it (`${v}`): a list as `%J`.
fn text_of(v: &UciValue) -> String {
    uc::template(Some(&v.to_ucode()))
}

/// The arguments both modes start with.
fn base_args(cfg: &Configs) -> Vec<String> {
    let cachesize = cfg
        .dnsmasq("cachesize")
        .map_or_else(|| "1000".to_owned(), text_of);
    vec![
        "--conf-file=/dev/null".to_owned(),
        "--keep-in-foreground".to_owned(),
        "--no-resolv".to_owned(),
        "--no-hosts".to_owned(),
        "--no-poll".to_owned(),
        format!("--port={VPN_DNS_PORT}"),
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

/// One `--server=/<name>/127.0.0.1#53` per direct site: answered by the
/// router's own dnsmasq (which fills fw4's sets), in both modes.
fn direct_servers(cfg: &Configs) -> impl Iterator<Item = String> {
    cfg.direct(None)
        .into_iter()
        .map(|d| format!("--server=/{d}/{DNSMASQ_LOCAL}"))
}

/// The forwarder's dnsmasq arguments for `mode`.
///
/// `None` when it shouldn't run (normal mode without "Use VPN's DNS").
/// Refuse mode has no resolver
/// and no default server: everything is refused but the direct sites.
pub fn dnsmasq_args(cfg: &Configs, mode: Mode) -> Option<Vec<String>> {
    let mut out = base_args(cfg);
    if mode == Mode::Refuse {
        out.extend(direct_servers(cfg));
        return Some(out);
    }
    let servers = cfg.servers()?;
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
    out.extend(servers.iter().map(|s| format!("--server={s}")));

    if rebind {
        out.push("--stop-dns-rebind".to_owned());
        if rebind_localhost {
            out.push("--rebind-localhost-ok".to_owned());
        }
        if domain_ok {
            out.push(format!("--rebind-domain-ok=/{domain}/"));
        }
        out.extend(custom.iter().map(|d| format!("--rebind-domain-ok=/{d}/")));
        for d in as_list(cfg.dnsmasq("rebind_domain")) {
            // replace(d, /^\/|\/$/g, ''): one leading and one trailing slash
            let one = d.strip_prefix('/').unwrap_or(&d);
            let clean = uc::trim(one.strip_suffix('/').unwrap_or(one));
            if name_ok(clean) {
                out.push(format!("--rebind-domain-ok=/{clean}/"));
            }
        }
    }
    Some(out)
}

/// A firewall rule that marks devices for the tunnel
/// (`/^wg_out_mark_[a-z0-9_]+$/`).
pub fn is_mark_rule(name: &str) -> bool {
    name.strip_prefix("wg_out_mark_").is_some_and(|s| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    })
}

/// `/^milkflint_dns_intercept(_[a-z0-9_]+)?$/`.
fn is_intercept(name: &str) -> bool {
    name.strip_prefix("milkflint_dns_intercept")
        .is_some_and(|rest| {
            rest.is_empty()
                || rest.strip_prefix('_').is_some_and(|s| {
                    !s.is_empty()
                        && s.bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                })
        })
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
    for (_, z) in cfg.firewall.iter().flat_map(|p| p.of_type("zone")) {
        let mut devs: Vec<Value> = as_list(z.get("device"))
            .into_iter()
            .map(Value::String)
            .collect();
        for n in as_list(z.get("network")) {
            if let Some(d) = l3.get(&n).filter(|d| truthy(*d)) {
                devs.push(d.clone());
            }
        }
        if z.get_str("masq") != Some("1") && z.get_str("enabled") != Some("0") {
            for d in &devs {
                if !inside.contains(d) {
                    inside.push(d.clone());
                }
            }
        }
        let name = uc::template(z.get("name").map(UciValue::to_ucode).as_ref());
        drop(by_name.insert(name, devs));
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
        if !is_intercept(&r.name) || r.get_str("enabled") == Some("0") {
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

/// The forwarder's account's uid in `/etc/passwd`'s text, as its table
/// writes it (`+m[2]` of `(^|\n)adguardvpn:[^:]*:([0-9]+):`).
pub fn vpn_uid(passwd: &str) -> Option<String> {
    let head = format!("{VPN_USER}:");
    let mut from = 0_usize;
    while let Some(at) = passwd.get(from..).and_then(|s| s.find(&head)) {
        let start = from.saturating_add(at);
        from = start.saturating_add(1);
        if start > 0 && passwd.as_bytes().get(start.saturating_sub(1)) != Some(&b'\n') {
            continue;
        }
        let rest = passwd
            .get(start.saturating_add(head.len())..)
            .unwrap_or_default();
        let Some((_, after)) = rest.split_once(':') else {
            continue;
        };
        let n = after.bytes().take_while(u8::is_ascii_digit).count();
        if n > 0 && after.as_bytes().get(n) == Some(&b':') {
            let num = uc::to_number(after.get(..n).unwrap_or_default());
            return num.to_json().map(|v| uc::template(Some(&v)));
        }
    }
    None
}

/// Whether the forwarder's table is wanted: its account is there, and it
/// runs (refuse mode, or "Use VPN's DNS" on with servers).
pub fn ruleset_wanted(cfg: &Configs, mode: Mode, uid: Option<&str>) -> bool {
    uid.is_some() && (mode == Mode::Refuse || cfg.servers().is_some())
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

/// The forwarder's table: the marked devices' lookups to the router (and
/// those the DNS page's intercept catches) go to it, and its own lookups
/// out through the tunnel.
pub fn ruleset(uid: &str, home: &[Value], intercept: &[Value]) -> String {
    let mark = format!("meta mark & {VPN_MASK} == {VPN_MARK}");
    let mut t = format!("table inet {TABLE}\ndelete table inet {TABLE}\ntable inet {TABLE} {{\n");
    nft_set(&mut t, "home", home);
    nft_set(&mut t, "intercept", intercept);
    t.push_str(
        "\tchain dstnat {\n\t\ttype nat hook prerouting priority dstnat - 2; policy accept;\n",
    );
    // writing to a String can't fail
    writeln!(t, "\t\t{mark} meta l4proto {{ tcp, udp }} th dport 53 iifname @home fib daddr type local counter redirect to :{VPN_DNS_PORT} comment \"MilkFlint: VPN devices' lookups to the router go to VPN DNS\"").unwrap_or(());
    writeln!(t, "\t\t{mark} meta l4proto {{ tcp, udp }} th dport 53 iifname @intercept counter redirect to :{VPN_DNS_PORT} comment \"MilkFlint: caught lookups from VPN devices go to VPN DNS\"").unwrap_or(());
    t.push_str("\t}\n\tchain vpn_out {\n\t\ttype route hook output priority mangle; policy accept;\n\t\tfib daddr type local return\n");
    writeln!(t, "\t\tmeta skuid {uid} meta mark set meta mark & 0x0fffffff | {VPN_MARK} counter comment \"MilkFlint: VPN DNS lookups go out through the tunnel\"").unwrap_or(());
    t.push_str("\t}\n}\n");
    t
}

/// What `vpn_device_addresses` asks for.
///
/// The MACs whose addresses go (the rules marking some home devices), and the devices whose
/// neighbours go (a whole zone's), each with the MACs left out (the
/// skipped devices, for the home network's rule only).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Marked {
    /// The marked devices' MACs, one list a rule.
    pub macs: Vec<Vec<String>>,
    /// The zones' devices, and the MACs whose addresses are left out.
    pub zones: Vec<(Vec<Value>, Vec<String>)>,
}

/// The devices using the VPN client now, as the firewall's mark rules
/// say: some home devices (their MACs), else every neighbour on the
/// zone's devices but the skipped MACs (home only); guest zones whole.
pub fn marked(cfg: &Configs, l3: &BTreeMap<String, Value>) -> Marked {
    let (by_name, _) = zone_devs(cfg, l3);
    let mut skip: Vec<String> = Vec::new();
    for r in cfg.rules() {
        if r.name == "wg_out_skip" && r.get_str("enabled") != Some("0") {
            skip = as_list(r.get("src_mac"));
        }
    }
    let mut out = Marked::default();
    for r in cfg.rules() {
        if r.get_str("enabled") == Some("0") || !is_mark_rule(&r.name) {
            continue;
        }
        let macs = as_list(r.get("src_mac"));
        if !macs.is_empty() {
            out.macs.push(macs);
            continue;
        }
        let not = if r.name == "wg_out_mark_lan" {
            skip.clone()
        } else {
            Vec::new()
        };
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
