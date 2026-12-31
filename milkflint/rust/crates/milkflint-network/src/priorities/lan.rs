//! At ingress there is no routing decision yet. Select routed LAN devices
//! from netifd. With Smart Queue, exclude anything that could take a policy
//! route past its queue.
use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;

use milkflint_sys::{
    uci::{Package, Section, as_list},
    vpn::split_macs,
    zones,
};
use serde_json::Value;

use super::policy::{Network, mac};
use crate::connections::model::{Prefix, Where};

#[derive(Debug, Default)]
pub(super) struct Lan {
    pub(super) main: bool,
    pub(super) sources: Vec<Network>,
    pub(super) skip: Vec<(Vec<String>, Vec<String>)>,
}

impl Lan {
    /// Leaves out what may not go by the internet connection: the devices the
    /// firewall marks for a VPN, and a network with an exit node. True when
    /// there's any.
    fn leave_out(&mut self, name: &str, fw: &Package, net: &Package) -> Result<bool, &'static str> {
        let before = self.skip.len();
        for rule in steering(fw, name) {
            let (only, except) = split_macs(&as_list(rule.get("src_mac")));
            if !only.iter().chain(&except).all(|m| mac(m)) {
                return Err("Invalid policy routing device");
            }
            self.skip.push((only, except));
        }
        if rules(net).any(|r| exit_node(r) == Some(name)) {
            self.skip.push((Vec::new(), Vec::new()));
        }
        Ok(self.skip.len() > before)
    }

    pub(super) fn skipped(&self, ether: Option<&str>) -> bool {
        self.skip.iter().any(|(only, except)| {
            let matches = |m: &String| ether.is_some_and(|e| m.eq_ignore_ascii_case(e));
            ether.is_none()
                || (only.is_empty() || only.iter().any(matches)) && !except.iter().any(matches)
        })
    }
}

#[derive(Debug, Default)]
pub(super) struct Layout {
    pub(super) lans: BTreeMap<String, Lan>,
    pub(super) local: BTreeSet<String>,
    pub(super) place: Where,
    pub(super) warning: Option<&'static str>,
}

/// Which way out the priorities are for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ways {
    /// Smart Queue's connection alone: its CAKE is what sorts uploads and
    /// puts downloads' marks back, so what may leave another way is left out.
    Queue,
    /// Any of them. The marks go on and come back at the local networks, so
    /// the way in between doesn't matter.
    Any,
}

const SKIPPED: &str = "Devices that may use a VPN or policy route are skipped.";

/// The main routing table's number.
const MAIN: u64 = 254;

/// The devices with a default route in the main table.
pub(super) fn wans(dump: &Value) -> BTreeSet<&str> {
    interfaces(dump)
        .filter(|(_, _, i)| {
            i.get("route")
                .and_then(Value::as_array)
                .is_some_and(|rs| rs.iter().any(|r| main_default(i, r)))
        })
        .map(|(_, dev, _)| dev)
        .collect()
}

/// Whether a network's route is a default one in the main table. netifd gives
/// a route a `table` only when the route names one itself. The others are in
/// the network's own, if it has one for that family: a VPN tunnel's are.
fn main_default(network: &Value, route: &Value) -> bool {
    let v6 = route
        .get("target")
        .and_then(Value::as_str)
        .is_some_and(|t| t.contains(':'));
    let own = network.get(if v6 { "ip6table" } else { "ip4table" });
    route.get("mask").and_then(Value::as_u64) == Some(0)
        && route
            .get("table")
            .or(own)
            .is_none_or(|t| t.as_u64() == Some(MAIN))
}

/// Each network that's up: its name, its device and all netifd says of it.
fn interfaces(dump: &Value) -> impl Iterator<Item = (&str, &str, &Value)> {
    dump.get("interface")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|i| i.get("up").and_then(Value::as_bool) == Some(true))
        .filter_map(|i| {
            let name = i.get("interface").and_then(Value::as_str)?;
            let dev = i
                .get("l3_device")
                .and_then(Value::as_str)
                .filter(|n| device(n))?;
            Some((name, dev, i))
        })
}

/// netifd's routing rules in use, both families'.
fn rules(net: &Package) -> impl Iterator<Item = &Section> {
    net.of_type("rule")
        .chain(net.of_type("rule6"))
        .map(|(_, r)| r)
        .filter(|r| r.get_str("disabled") != Some("1"))
}

/// fw4 reads targets case-insensitively, accepting the first matching
/// prefix (MARK comes before MASQUERADE).
fn marks(rule: &Section) -> bool {
    zones::enabled(rule)
        && rule
            .get_str("target")
            .is_some_and(|t| !t.is_empty() && "mark".starts_with(&t.to_ascii_lowercase()))
}

/// The rules that mark what network `name` sends before the router chooses
/// its route. fw4 has only those from a zone to anywhere (`dest '*'`) there:
/// one without a source zone marks what the router itself sends, and the
/// others come once the route is chosen.
fn steering<'a>(fw: &'a Package, name: &str) -> impl Iterator<Item = &'a Section> {
    let sources: Vec<&str> = zones::active(Some(fw))
        .filter(|z| as_list(z.get("network")).iter().any(|n| n == name))
        .filter_map(|z| z.get_str("name"))
        .collect();
    fw.of_type("rule").map(|(_, r)| r).filter(move |r| {
        marks(r)
            && r.get_str("dest") == Some("*")
            && r.get_str("src").is_some_and(|z| sources.contains(&z))
    })
}

/// Whether the Tailscale page wrote a rule. All but its exit node's leave the
/// way to the internet alone.
fn tailscale(rule: &Section) -> bool {
    rule.name.starts_with("tailscale_")
}

/// The network a rule of that page sends through an exit node.
fn exit_node(rule: &Section) -> Option<&str> {
    rule.get_str("in")
        .filter(|_| rule.name.starts_with("tailscale_exit_"))
}

fn device(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 15
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

impl Layout {
    pub(super) fn read(
        fw: &Package,
        net: &Package,
        dump: &Value,
        addresses: &Value,
        ways: Ways,
    ) -> Result<Self, &'static str> {
        let mut layout = Self::default();
        let inside = zones::inside_networks(Some(fw));
        if !dump.get("interface").is_some_and(Value::is_array) {
            return Err("Missing network status");
        }
        let mut by_mark = rules(net).any(|r| r.get("tos").is_some());
        for (name, dev, i) in interfaces(dump) {
            if !inside.iter().any(|n| n == name)
                || i.get("proto").and_then(Value::as_str) != Some("static")
            {
                continue;
            }
            let lan = layout.lans.entry(dev.to_owned()).or_default();
            lan.main |= name == "lan";
            if ways == Ways::Queue && lan.leave_out(name, fw, net)? {
                layout.warning = Some(SKIPPED);
            }
            by_mark |= steering(fw, name).any(|r| r.get("dscp").is_some());
        }
        match ways {
            Ways::Queue => layout.one_way(net, wans(dump).len())?,
            // The marks go on before the router chooses a route or the
            // firewall looks at a packet, so a route that goes by them would
            // change with them.
            Ways::Any if by_mark => {
                return Err("A route is chosen by DSCP, which the priorities would change");
            }
            Ways::Any => {}
        }
        layout.addresses(addresses)?;
        Ok(layout)
    }

    /// Whether everything that isn't left out goes by the one connection.
    fn one_way(&self, net: &Package, wans: usize) -> Result<(), &'static str> {
        if wans > 1 {
            return Err("Multiple internet connections are active");
        }
        for r in rules(net) {
            // VPN DNS forwarders bind to their own tunnel. The LAN
            // never matches those output-only rules. Forwarded traffic
            // uses the mark rules guarded by the MAC exclusions above.
            if r.get_str("out")
                .is_some_and(milkflint_sys::vpn::is_tunnel_name)
                || tailscale(r)
            {
                continue;
            }
            if let Some((tunnel, suffix)) = r.name.rsplit_once('_')
                && milkflint_sys::vpn::is_tunnel_name(tunnel)
                && matches!(suffix, "main" | "via" | "kill" | "main6" | "via6" | "kill6")
                && r.get_str("mark").is_some()
                && self.warning.is_some()
            {
                continue;
            }
            return Err("A custom policy route makes the internet path ambiguous");
        }
        Ok(())
    }

    fn addresses(&mut self, addresses: &Value) -> Result<(), &'static str> {
        for entry in addresses.as_array().ok_or("Missing interface addresses")? {
            let dev = entry
                .get("ifname")
                .and_then(Value::as_str)
                .unwrap_or_default();
            for addr in entry
                .get("addr_info")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let Some(ip) = addr
                    .get("local")
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse::<IpAddr>().ok())
                else {
                    continue;
                };
                let _router = self.place.router.insert(ip.to_string());
                let _new = self.local.insert(ip.to_string());
                let Some(lan) = self.lans.get_mut(dev) else {
                    continue;
                };
                let mask = addr
                    .get("prefixlen")
                    .and_then(Value::as_u64)
                    .ok_or("Missing subnet mask")?;
                let network =
                    Network::parse(&format!("{ip}/{mask}")).ok_or("Invalid LAN prefix")?;
                let cidr = network.cidr();
                let _subnet = self.local.insert(cidr.clone());
                lan.sources.push(network);
                if lan.main {
                    self.place
                        .inside
                        .push(Prefix::parse(&cidr).ok_or("Invalid LAN subnet")?);
                }
            }
        }
        self.lans.retain(|_, l| !l.sources.is_empty());
        if !self.lans.values().any(|l| l.main) {
            return Err("Waiting for the main LAN");
        }
        Ok(())
    }
}
