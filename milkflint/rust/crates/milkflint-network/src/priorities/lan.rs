//! At ingress there is no routing decision yet. Select routed LAN devices
//! from netifd, and exclude anything that could take a policy route.
use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;

use milkflint_sys::{
    uci::{Package, as_list},
    vpn::split_macs,
    zones::inside_networks,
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
    ) -> Result<Self, &'static str> {
        let mut layout = Self::default();
        let inside = inside_networks(Some(fw));
        let mut wan = BTreeSet::new();
        for i in dump
            .get("interface")
            .and_then(Value::as_array)
            .ok_or("Missing network status")?
        {
            let Some(name) = i.get("interface").and_then(Value::as_str) else {
                continue;
            };
            let Some(dev) = i
                .get("l3_device")
                .and_then(Value::as_str)
                .filter(|n| device(n))
            else {
                continue;
            };
            if i.get("up").and_then(Value::as_bool) != Some(true) {
                continue;
            }
            if i.get("route").and_then(Value::as_array).is_some_and(|rs| {
                rs.iter().any(|r| {
                    r.get("mask").and_then(Value::as_u64) == Some(0) && r.get("table").is_none()
                })
            }) {
                let _new = wan.insert(dev);
            }
            if !inside.iter().any(|n| n == name)
                || i.get("proto").and_then(Value::as_str) != Some("static")
            {
                continue;
            }
            let lan = layout.lans.entry(dev.to_owned()).or_default();
            lan.main |= name == "lan";
            let zone = fw
                .of_type("zone")
                .map(|(_, z)| z)
                .find(|z| as_list(z.get("network")).iter().any(|n| n == name))
                .and_then(|z| z.get_str("name"));
            for (_, rule) in fw.of_type("rule") {
                if rule.get_str("enabled") == Some("0")
                    || rule.get_str("target") != Some("MARK")
                    || rule
                        .get_str("src")
                        .is_some_and(|z| z != "*" && Some(z) != zone)
                {
                    continue;
                }
                let (only, except) = split_macs(&as_list(rule.get("src_mac")));
                if !only.iter().chain(&except).all(|m| mac(m)) {
                    return Err("Invalid policy routing device");
                }
                lan.skip.push((only, except));
                layout.warning = Some("Devices that may use a VPN or policy route are skipped.");
            }
        }
        if wan.len() > 1 {
            return Err("Multiple internet connections are active");
        }
        for (_, r) in net.of_type("rule").chain(net.of_type("rule6")) {
            if r.get_str("disabled") == Some("1") {
                continue;
            }
            // VPN DNS forwarders bind to their own tunnel. The LAN
            // never matches those output-only rules. Forwarded traffic
            // uses the mark rules guarded by the MAC exclusions above.
            if r.get_str("out")
                .is_some_and(milkflint_sys::vpn::is_tunnel_name)
            {
                continue;
            }
            if let Some((tunnel, suffix)) = r.name.rsplit_once('_')
                && milkflint_sys::vpn::is_tunnel_name(tunnel)
                && matches!(suffix, "main" | "via" | "kill" | "main6" | "via6" | "kill6")
                && r.get_str("mark").is_some()
                && layout.warning.is_some()
            {
                continue;
            }
            return Err("A custom policy route makes the internet path ambiguous");
        }
        layout.addresses(addresses)?;
        Ok(layout)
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
