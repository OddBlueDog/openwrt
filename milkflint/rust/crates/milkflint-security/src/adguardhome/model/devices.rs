//! The devices sent through the VPN tunnels, as its clients, and Device
//! control's people.

use std::net::IpAddr;

use indexmap::IndexMap;
use milkflint_core::{names, uc, ucjson};
use milkflint_sys::uci::{Package, UciValue};
use milkflint_sys::vpn;
use serde_json::{Map, Value, json};

use super::{
    DEVCTL_PREFIX, DNSMASQ, NOVPN_CLIENT, ROUTER_CLIENT, VPN_CLIENT, VPN_PORT, WEB_PORT, as_list,
    digits_dots, is, loose_eq, or_null, prefixes,
};
use crate::dnsfilter::policies;

/// The name of tunnel `name`'s client in it: [`VPN_CLIENT`] for `wg_out`.
pub fn vpn_client_name(name: &str) -> String {
    if name == vpn::IFACE {
        VPN_CLIENT.to_owned()
    } else {
        format!("Through the VPN {name} (MilkFlint)")
    }
}

/// A tunnel's client's name ([`vpn_client_name`]), any tunnel's.
pub fn is_vpn_client(name: &str) -> bool {
    name == VPN_CLIENT
        || name
            .strip_prefix("Through the VPN ")
            .and_then(|r| r.strip_suffix(" (MilkFlint)"))
            .is_some_and(vpn::is_tunnel_name)
}

/// MilkFlint's own clients in it (the rest were made in its web interface).
pub fn own_client(name: Option<&Value>) -> bool {
    match name {
        Some(Value::String(n)) => {
            is_vpn_client(n)
                || n == NOVPN_CLIENT
                || n == ROUTER_CLIENT
                || n.starts_with(DEVCTL_PREFIX)
        }
        _ => false,
    }
}

/// What the VPN client page sends through a tunnel (`vpn_devices`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VpnDevices {
    /// `all`, `only` or neither.
    pub home: Option<&'static str>,
    /// `only` those home devices.
    pub macs: Vec<String>,
    /// The devices a zone's rule leaves out (`!<mac>`; `wg_out`'s home
    /// network also `wg_out_skip`'s): `all` but those.
    pub skip: Vec<String>,
    /// The guest zones (`None` for a source that's a list).
    pub guests: Vec<String>,
}

/// The address in a web interface's setting that is MilkFlint's own:
/// `<IPv4 address>:3000`.
pub fn own_address(have: &str) -> Option<&str> {
    let (ip, port) = have.split_once(':')?;
    let ours = names::digits(port) && port.parse() == Ok(WEB_PORT);
    (ours && digits_dots(ip)).then_some(ip)
}

/// Tunnel `t`'s devices, `None` with it off or for no one.
///
/// From its mark rules (`<tunnel>_mark_<zone>`, matched by the exact
/// name, and their IPv6 twins): a rule's listed MACs, else its whole zone
/// but its `!<mac>` ones.
pub fn vpn_devices(cfg: &vpn::Configs, t: &vpn::Tunnel) -> Option<VpnDevices> {
    if !cfg.on(t) {
        return None;
    }
    let mut out = VpnDevices {
        home: None,
        macs: Vec::new(),
        skip: Vec::new(),
        guests: Vec::new(),
    };
    let lc = |l: Vec<String>| -> Vec<String> { l.iter().map(|m| m.to_ascii_lowercase()).collect() };
    let rules: Vec<_> = cfg.mark_rules(t).collect();
    for (zone, six, r) in &rules {
        // a twin marks the same devices as its rule
        if *six && rules.iter().any(|(z, s, _)| z == zone && !*s) {
            continue;
        }
        let (only, not) = vpn::split_macs(&as_list(r.get("src_mac")));
        match r.get("src") {
            Some(UciValue::Single(s)) if s == "lan" => {
                if only.is_empty() {
                    out.home = Some("all");
                    out.skip.extend(lc(not));
                    if t.name == vpn::IFACE {
                        out.skip.extend(lc(cfg.legacy_skip()));
                    }
                } else {
                    out.home = Some("only");
                    out.macs = lc(only);
                }
            }
            Some(UciValue::Single(s)) if !s.is_empty() => {
                out.skip.extend(lc(not));
                out.guests.push(s.clone());
            }
            // from no one zone
            _ => {}
        }
    }
    out.skip = uniq(&out.skip);
    out.guests = uniq(&out.guests);
    (out.home.is_some() || !out.guests.is_empty()).then_some(out)
}

/// An entry's list of addresses (`ids`, `skip`) as text.
pub fn strings_of(w: &Value, key: &str) -> Vec<String> {
    uc::prop(Some(w), key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|v| uc::template(Some(v)))
        .collect()
}

/// Whether a tunnel's entry has clients of its own: not `automatic`.
pub fn tunnelled(w: &Value) -> bool {
    matches!(
        uc::prop(Some(w), "state").and_then(Value::as_str),
        Some("tunnel" | "forwarder" | "direct")
    )
}

/// One of MilkFlint's VPN clients as it should be: its name, addresses
/// and upstreams.
pub type VpnClientPlan = (String, Vec<String>, Value);

/// The VPN tunnels' clients as the monitor's `vpn` needs them.
///
/// One a tunnel in priority order (no addresses: not tunnelled), then the
/// one for the devices they leave out ([`NOVPN_CLIENT`]), by their
/// addresses in that tunnel's own networks. An address a client of its web
/// interface has (`theirs`) stays theirs; one an earlier tunnel has stays
/// its. Each entry gets its `conflicts`: the names of the clients of its
/// web interface that have its addresses.
pub fn vpn_plan(
    vpn: &mut Map<String, Value>,
    theirs: &IndexMap<String, Value>,
    domain: &str,
    direct: &[String],
) -> Vec<VpnClientPlan> {
    let free = |l: &[String]| -> Vec<String> {
        l.iter()
            .filter(|id| !theirs.get(*id).is_some_and(uc::truthy))
            .cloned()
            .collect()
    };
    let mut plan: Vec<VpnClientPlan> = Vec::new();
    let mut taken: Vec<String> = Vec::new();
    let mut skips: Vec<String> = Vec::new();
    for (name, w) in vpn.iter_mut() {
        let tunnel = tunnelled(w);
        let w_ids = strings_of(w, "ids");
        let conflicts: Vec<Value> = if tunnel {
            let names: Vec<Value> = w_ids
                .iter()
                .filter_map(|id| theirs.get(id))
                .filter(|n| !n.is_null())
                .cloned()
                .collect();
            uniq(&names)
        } else {
            Vec::new()
        };
        let upstreams = Value::Array(vpn_client_upstreams(w, domain, direct));
        let entry = w.as_object_mut();
        drop(entry.map(|o| o.insert("conflicts".to_owned(), Value::Array(conflicts))));
        let ids: Vec<String> = if tunnel {
            free(&w_ids)
                .into_iter()
                .filter(|id| !taken.contains(id))
                .collect()
        } else {
            Vec::new()
        };
        taken.extend(ids.iter().cloned());
        if tunnel {
            // the device's address on another network isn't left out of
            // anything here: that network may have a tunnel of its own
            let mut left_out = free(&strings_of(w, "skip"));
            left_out.retain(|a| ids.iter().any(|id| identifies(id, a)));
            skips.extend(left_out);
        }
        plan.push((vpn_client_name(name), ids, upstreams));
    }
    let novpn: Vec<String> = uniq(&skips)
        .into_iter()
        .filter(|a| !taken.contains(a))
        .collect();
    plan.push((NOVPN_CLIENT.to_owned(), novpn, json!([])));
    plan
}

/// Tunnel `t` is down (`state`: its watcher's state file) with its kill
/// switch off: its devices may use the router's own DNS meanwhile.
pub fn tunnel_direct(cfg: &vpn::Configs, t: &vpn::Tunnel, state: Option<&str>) -> bool {
    if cfg.killswitch(t) {
        return false;
    }
    let st: Option<Value> = serde_json::from_str(state.unwrap_or("null")).ok();
    st.as_ref()
        .and_then(Value::as_object)
        .and_then(|o| o.get("up"))
        .is_some_and(|up| loose_eq(up, &Value::Bool(false)))
}

/// Whether tunnel `t` would have the VPN dnsproxy's answers: on, with
/// devices, and no forwarder of its own ("Use VPN's DNS" off; a WireGuard
/// tunnel's on without servers too, as before there were several).
fn wants_dnsproxy(cfg: &vpn::Configs, t: &vpn::Tunnel) -> bool {
    cfg.vpn_dns_servers(t).is_none() && (t.kind == vpn::Kind::WireGuard || !cfg.use_vpn_dns(t))
}

/// The tunnel the VPN dnsproxy serves: the first in priority order that's
/// on, has devices and wants it (`wants_dnsproxy`). The others without a
/// forwarder use its normal upstreams.
pub fn served(cfg: &vpn::Configs) -> Option<vpn::Tunnel> {
    cfg.tunnels()
        .into_iter()
        .find(|t| wants_dnsproxy(cfg, t) && vpn_devices(cfg, t).is_some())
}

/// A tunnel's client's upstreams in it.
///
/// dnsmasq for the home domain and the direct sites, then its forwarder
/// or the VPN dnsproxy (`port`; or, while the tunnel is down without a
/// kill switch, the router's own DNS).
pub fn vpn_client_upstreams(w: &Value, domain: &str, direct: &[String]) -> Vec<Value> {
    let mut out = vec![json!(format!("[/{domain}/]{DNSMASQ}"))];
    out.extend(direct.iter().map(|d| json!(format!("[/{d}/]{DNSMASQ}"))));
    if uc::prop(Some(w), "state").and_then(Value::as_str) == Some("direct") {
        out.push(json!(DNSMASQ));
    } else {
        let port = or_null(uc::prop(Some(w), "port"))
            .map_or_else(|| VPN_PORT.to_string(), |p| uc::template(Some(p)));
        out.push(json!(format!("127.0.0.1:{port}")));
    }
    out
}

/// An address's network (`net4`), for netifd's addresses.
pub fn net4(addr: &str, bits: u64) -> Option<String> {
    let ip: std::net::Ipv4Addr = addr.parse().ok()?;
    let bits = u32::try_from(bits).ok().filter(|b| *b <= 32)?;
    let mask = u32::MAX
        .checked_shl(32_u32.saturating_sub(bits))
        .unwrap_or(0);
    let net = std::net::Ipv4Addr::from(u32::from(ip) & mask);
    Some(format!("{net}/{bits}"))
}

/// Whether AdGuard Home takes a lookup from `ip` for the client with `id`:
/// an address, or a network such as `192.168.1.0/24` or `fd00:1::/64`.
///
/// It compares them as addresses, however they are written, and so does
/// this. A client with the address itself comes before one with a network
/// it is in.
pub fn identifies(id: &str, ip: &str) -> bool {
    let (net, bits) = id
        .split_once('/')
        .map_or((id, None), |(net, bits)| (net, Some(bits)));
    let (Ok(net), Ok(ip)) = (net.parse::<IpAddr>(), ip.parse::<IpAddr>()) else {
        return false;
    };
    let Some(bits) = bits else {
        return net == ip;
    };
    let Ok(bits) = bits.parse::<u32>() else {
        return false;
    };
    // the bits past the network's are the device's own
    match (net, ip) {
        (IpAddr::V4(net), IpAddr::V4(ip)) => 32_u32
            .checked_sub(bits)
            .is_some_and(|own| (net.to_bits() ^ ip.to_bits()).unbounded_shr(own) == 0),
        (IpAddr::V6(net), IpAddr::V6(ip)) => 128_u32
            .checked_sub(bits)
            .is_some_and(|own| (net.to_bits() ^ ip.to_bits()).unbounded_shr(own) == 0),
        _ => false,
    }
}

/// The subnets of a zone's networks that are up (`zone_subnets`).
pub fn zone_subnets(firewall: Option<&Package>, zone: &str, ifaces: &[Value]) -> Vec<String> {
    let mut nets: Vec<String> = Vec::new();
    for z in milkflint_sys::zones::active(firewall) {
        if z.get_str("name") == Some(zone) {
            nets.extend(milkflint_sys::uci::as_list(z.get("network")));
        }
    }
    let mut out = Vec::new();
    for i in ifaces {
        let Some(name) = uc::prop(Some(i), "interface").and_then(Value::as_str) else {
            continue;
        };
        if !nets.iter().any(|n| n == name) || !uc::prop(Some(i), "up").is_some_and(uc::truthy) {
            continue;
        }
        for a in uc::prop(Some(i), "ipv4-address")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let addr = uc::prop(Some(a), "address").and_then(Value::as_str);
            let mask = uc::prop(Some(a), "mask").and_then(Value::as_u64);
            out.extend(addr.zip(mask).and_then(|(ip, bits)| net4(ip, bits)));
        }
        out.extend(prefixes(uc::prop(Some(i), "ipv6-prefix-assignment")));
    }
    out
}

/// The addresses the devices with these MACs use now (`addresses_of`):
/// IPv4 from dnsmasq's leases, the fixed ones (dhcp host sections), and
/// `ip neigh show`'s (IPv6's too, not link-local), sorted.
pub fn addresses_of(
    macs: &[String],
    leases: &str,
    dhcp: Option<&Package>,
    neigh: &str,
) -> Vec<String> {
    let want: Vec<String> = macs.iter().map(|m| m.to_ascii_lowercase()).collect();
    let mut out: Vec<String> = Vec::new();
    let mut add = |a: &str| {
        if !a.is_empty() && !out.iter().any(|x| x == a) {
            out.push(a.to_owned());
        }
    };
    for line in leases.split('\n') {
        let f: Vec<&str> = uc::trim(line)
            .split([' ', '\t'])
            .filter(|w| !w.is_empty())
            .collect();
        if let (Some(mac), Some(ip)) = (f.get(1), f.get(2))
            && want.contains(&mac.to_ascii_lowercase())
            && digits_dots(ip)
        {
            add(ip);
        }
    }
    // every fixed address: a device has a host section on each network it has
    // one on, and a section LuCI shared may hold several MACs in one value
    for (_, h) in dhcp.into_iter().flat_map(|d| d.of_type("host")) {
        for m in h.get("mac").map_or_else(Vec::new, UciValue::as_words) {
            if let Some(ip) = h.get_str("ip")
                && want.contains(&m.to_ascii_lowercase())
                && digits_dots(ip)
            {
                add(ip);
            }
        }
    }
    for line in neigh.split('\n') {
        // `<address> dev <interface> lladdr <mac> …`
        let words: Vec<&str> = line.split(' ').collect();
        if let [ip, "dev", _, "lladdr", mac, ..] = words.as_slice()
            && want.iter().any(|w| w == mac)
            && *mac != "00:00:00:00:00:00"
            && ip.parse::<IpAddr>().is_ok()
            && !ip.starts_with("fe80:")
        {
            add(ip);
        }
    }
    out.sort();
    out
}

/// A person on the Device control page with `SafeSearch` on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    /// Their section (`devctl_xxxx`).
    pub id: String,
    /// Their name as AdGuard Home's client is called (their first device's
    /// MAC when they have none).
    pub name: String,
    /// Their devices.
    pub macs: Vec<String>,
}

/// Device control's people with `SafeSearch` on and devices.
pub fn people(milkflint: Option<&Package>) -> Vec<Person> {
    let mut out = Vec::new();
    for (_, p) in milkflint.into_iter().flat_map(|m| m.of_type("person")) {
        if !is(p.get("safesearch"), "1") || !policies::is_person(&p.name) {
            continue;
        }
        let macs: Vec<String> = as_list(p.get("device"))
            .iter()
            .map(|m| m.to_ascii_lowercase())
            .collect();
        let Some(first) = macs.first() else {
            continue;
        };
        let name = p
            .get("name")
            .map_or_else(|| first.clone(), |v| uc::template(Some(&v.to_ucode())));
        out.push(Person {
            id: p.name.clone(),
            name,
            macs,
        });
    }
    out
}

/// ucode's `uniq`: each once, in order.
pub fn uniq<T: PartialEq + Clone>(items: &[T]) -> Vec<T> {
    let mut out: Vec<T> = Vec::with_capacity(items.len());
    for i in items {
        if !out.contains(i) {
            out.push(i.clone());
        }
    }
    out
}

/// `sprintf('%J', sort([ ...ids ]))`: a client's addresses in a form two
/// lists compare in.
pub fn sorted_json(ids: Option<&Value>) -> String {
    let mut v: Vec<Value> = ids.and_then(Value::as_array).cloned().unwrap_or_default();
    milkflint_core::uc_sort::sort_by(&mut v, |a, b| {
        uc::template(Some(a)).cmp(&uc::template(Some(b)))
    });
    ucjson::to_string(&Value::Array(v))
}
