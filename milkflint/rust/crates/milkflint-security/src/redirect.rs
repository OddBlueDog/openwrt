//! Which interfaces a redirect of the devices' DNS lookups covers.
//!
//! As fw4 reads the firewall's settings: the inside zones that fw4
//! already lets reach the router's DNS, and the zones the DNS page's
//! intercept catches; and the sets of the redirect's nftables table.
//!
//! Shared by the two features that redirect lookups to a program of their
//! own on the router: AdGuard Home and the DNS filter.

use indexmap::IndexMap;
use milkflint_core::uc;
use milkflint_core::ucjson;
use milkflint_sys::uci::{Package, Section, UciValue, values};
use milkflint_sys::{Cmd, Runner};
use milkflint_ubus::Bus;
use serde_json::{Value, json};

// A listing that timed out or hit the capture limit says nothing about
// absent tables. Keep the previous decision until a complete listing.
pub(crate) async fn tables(runner: &impl Runner) -> Option<String> {
    let out = runner
        .run(Cmd::new("/usr/sbin/nft").args(["list", "tables"]))
        .await
        .ok()?;
    if !out.success() || out.truncated {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

pub(crate) fn has_table(list: &str, name: &str) -> bool {
    list.lines()
        .any(|line| line.trim().strip_prefix("table inet ") == Some(name))
}

/// netifd's interfaces, from its dump over ubus (`.interface ?? []`).
pub async fn interfaces(bus: &Bus) -> Vec<Value> {
    let dump: Option<Value> = bus.call("network.interface", "dump", &json!({})).await.ok();
    uc::prop(dump.as_ref(), "interface")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// `a != b` for two options (two lists are never the same).
fn differ(a: Option<&UciValue>, b: Option<&UciValue>) -> bool {
    match (a, b) {
        (None, None) => false,
        (Some(UciValue::Single(x)), Some(UciValue::Single(y))) => x != y,
        _ => true,
    }
}

fn fw_on(v: Option<&UciValue>) -> bool {
    matches!(
        v.and_then(UciValue::as_str),
        Some("1" | "on" | "true" | "yes")
    )
}

fn fw_off(v: Option<&UciValue>) -> bool {
    matches!(
        v.and_then(UciValue::as_str),
        Some("0" | "off" | "false" | "no")
    )
}

/// fw4's prefix match: `acc` is accept.
fn fw_accept(v: Option<&str>) -> bool {
    v.is_some_and(|s| !s.is_empty() && "accept".starts_with(&s.to_ascii_lowercase()))
}

fn fw_any_family(v: Option<&UciValue>) -> bool {
    match v {
        None => true,
        Some(UciValue::Single(s)) => matches!(s.as_str(), "any" | "all" | "*"),
        Some(UciValue::List(_)) => false,
    }
}

fn fw_words(v: Option<&UciValue>) -> Vec<String> {
    values(v)
        .iter()
        .flat_map(|x| {
            x.split(' ')
                .filter(|w| !w.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect()
}

/// `/^[0-9]+$/`.
pub(crate) fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

const DNS_PROTOS: &[&str] = &["tcp", "udp", "tcpudp", "all", "any", "*", "6", "17"];
const OTHER_PROTOS: &[&str] = &[
    "icmp",
    "icmpv6",
    "ipv6-icmp",
    "igmp",
    "esp",
    "ah",
    "gre",
    "sctp",
    "udplite",
];
const NARROWING: &[&str] = &[
    "src_ip",
    "src_mac",
    "src_port",
    "dest_ip",
    "ipset",
    "device",
    "start_time",
    "stop_time",
    "start_date",
    "stop_date",
    "weekdays",
    "monthdays",
    "utc_time",
    "limit",
    "mark",
    "dscp",
    "helper",
    "extra",
];

/// One of the protocols carries DNS, and fw4 reads them all.
fn fw_dns_proto(v: Option<&UciValue>) -> bool {
    let protos = fw_words(v);
    if protos.is_empty() {
        return true;
    }
    let mut dns = false;
    for p in protos.iter().map(|p| p.to_ascii_lowercase()) {
        if DNS_PROTOS.contains(&p.as_str()) {
            dns = true;
        } else if !OTHER_PROTOS.contains(&p.as_str()) && !digits(&p) {
            return false;
        }
    }
    dns
}

/// A port or range that holds 53, none that leaves it out, none fw4 can't
/// read.
fn fw_port_53(v: Option<&UciValue>) -> bool {
    let ports = fw_words(v);
    if ports.is_empty() {
        return true;
    }
    let (mut has, mut not) = (false, false);
    for p in &ports {
        let neg = p.starts_with('!');
        let body = if neg {
            p.get(1..).unwrap_or_default()
        } else {
            p
        };
        let body = body.replace(':', "-");
        let r: Vec<&str> = body.split('-').collect();
        let lo = r.first().copied().unwrap_or_default();
        let hi = r.get(1).copied().unwrap_or(lo);
        if r.len() > 2 || !digits(lo) || !digits(hi) {
            return false;
        }
        if let (Some(a), Some(b)) = (uc::int_text(lo), uc::int_text(hi))
            && a <= 53
            && 53 <= b
        {
            if neg {
                not = true;
            } else {
                has = true;
            }
        }
    }
    has && !not
}

/// Whether fw4 lets every device of zone `z` reach the router on port 53
/// by itself: its input policy, or a rule from it (or every zone) with
/// nothing narrowing who may.
fn fw_accepts_dns(fw: &Package, z: &Section, input_default: Option<&UciValue>) -> bool {
    let input = z.get("input").or(input_default);
    if fw_accept(input.and_then(UciValue::as_str)) {
        return true;
    }
    let star = UciValue::Single("*".to_owned());
    fw.of_type("rule").any(|(_, r)| {
        !(fw_off(r.get("enabled"))
            || !fw_accept(r.get_str("target"))
            || r.get("dest").is_some()
            || (differ(r.get("src"), z.get("name")) && differ(r.get("src"), Some(&star)))
            || !fw_any_family(r.get("family"))
            || !fw_dns_proto(r.get("proto"))
            || !fw_port_53(r.get("dest_port"))
            || NARROWING.iter().any(|o| r.get(o).is_some()))
    })
}

/// `/^milkflint_dns_intercept(_[a-z0-9_]+)?$/`.
fn is_intercept(name: &str) -> bool {
    match name.strip_prefix("milkflint_dns_intercept") {
        Some("") => true,
        Some(rest) => rest.strip_prefix('_').is_some_and(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        }),
        None => false,
    }
}

/// The interfaces of netifd's interfaces (`l3_device ?? device`, when
/// either is there).
fn l3_devices(ifaces: &[Value]) -> IndexMap<String, Value> {
    let mut l3 = IndexMap::new();
    for i in ifaces {
        let l3d = uc::prop(Some(i), "l3_device");
        let dev = uc::prop(Some(i), "device");
        if !(l3d.is_some_and(uc::truthy) || dev.is_some_and(uc::truthy)) {
            continue;
        }
        let Some(name) = uc::prop(Some(i), "interface").and_then(Value::as_str) else {
            continue;
        };
        let d = l3d
            .filter(|x| !x.is_null())
            .or(dev)
            .cloned()
            .unwrap_or(Value::Null);
        drop(l3.insert(name.to_owned(), d));
    }
    l3
}

/// The Tailscale page's zone. It masquerades, as the internet's does (home
/// devices reach the tailnet at the router's address), yet its devices are
/// the household's own: they ask the router for DNS when its page lets them.
const TAILNET: &str = "tailscale";

/// The redirect's interfaces: the inside zones' (no masquerading, or the
/// tailnet's, and the router's DNS open to them), and those the DNS page's
/// intercept covers.
pub fn zone_devices(firewall: Option<&Package>, ifaces: &[Value]) -> (Vec<String>, Vec<String>) {
    let l3 = l3_devices(ifaces);
    let Some(fw) = firewall else {
        return (Vec::new(), Vec::new());
    };
    let input_default = fw.of_type("defaults").find_map(|(_, d)| d.get("input"));
    let mut devices: IndexMap<String, Vec<String>> = IndexMap::new();
    let mut inside: Vec<String> = Vec::new();
    for (_, z) in fw.of_type("zone") {
        let mut devs = values(z.get("device"));
        for n in values(z.get("network")) {
            if let Some(d) = l3.get(&n).filter(|d| uc::truthy(*d)) {
                devs.push(uc::template(Some(d)));
            }
        }
        if let Some(name) = z.get_str("name") {
            drop(devices.insert(name.to_owned(), devs.clone()));
        }
        let masquerades = fw_on(z.get("masq")) || fw_on(z.get("masq6"));
        if (!masquerades || z.name == TAILNET)
            && !fw_off(z.get("enabled"))
            && fw_accepts_dns(fw, z, input_default)
        {
            for d in devs {
                if !inside.contains(&d) {
                    inside.push(d);
                }
            }
        }
    }
    let mut caught: Vec<String> = Vec::new();
    for (_, r) in fw.of_type("redirect") {
        if !is_intercept(&r.name) || r.get_str("enabled") == Some("0") {
            continue;
        }
        for d in r
            .get_str("src")
            .and_then(|s| devices.get(s))
            .into_iter()
            .flatten()
        {
            if !caught.contains(d) {
                caught.push(d.clone());
            }
        }
    }
    inside.sort();
    caught.sort();
    (inside, caught)
}

pub fn nft_set(name: &str, ty: &str, elems: &[String], interval: bool) -> String {
    let mut s = format!("\tset {name} {{\n\t\ttype {ty}\n");
    if interval {
        s.push_str("\t\tflags interval\n");
    }
    if !elems.is_empty() {
        let body = if interval && matches!(ty, "ipv4_addr" | "ipv6_addr") {
            milkflint_core::inet::coalesce_intervals(
                elems.iter().map(String::as_str),
                ty == "ipv6_addr",
            )
        } else {
            elems
                .iter()
                .filter(|d| {
                    ty != "ifname" || (d.len() < 16 && milkflint_core::names::is_device_name(d))
                })
                .map(|d| {
                    if ty == "ifname" {
                        ucjson::to_string(&Value::String(d.clone()))
                    } else {
                        d.clone()
                    }
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        if !body.is_empty() {
            s.push_str("\t\telements = { ");
            s.push_str(&body);
            s.push_str(" }\n");
        }
    }
    s.push_str("\t}\n");
    s
}

#[cfg(test)]
#[allow(clippy::panic_in_result_fn, reason = "tests")]
mod tests {
    use serde_json::json;

    use super::*;

    fn pkg(name: &str, text: &str) -> Package {
        Package::parse(name, text).unwrap()
    }

    #[test]
    fn zones_as_fw4_reads_them() {
        let fw = pkg(
            "firewall",
            "config defaults\n\toption input 'REJECT'\nconfig zone\n\toption name 'lan'\n\tlist network 'lan'\n\toption input 'ACCEPT'\nconfig zone\n\toption name 'wan'\n\tlist network 'wan'\n\toption input 'REJECT'\n\toption masq '1'\nconfig zone\n\toption name 'guest'\n\tlist network 'guest'\n\toption input 'REJECT'\nconfig rule\n\toption src 'guest'\n\toption dest_port '50-60'\n\toption target 'ACCEPT'\nconfig zone\n\toption name 'iot'\n\tlist network 'iot'\nconfig rule\n\toption src 'iot'\n\toption dest_port '53'\n\toption src_ip '10.0.0.1'\n\toption target 'ACCEPT'\nconfig redirect 'milkflint_dns_intercept_iot'\n\toption src 'iot'\n",
        );
        let ifaces = vec![
            json!({ "interface": "lan", "l3_device": "br-lan" }),
            json!({ "interface": "wan", "device": "eth1" }),
            json!({ "interface": "guest", "l3_device": "br-guest" }),
            json!({ "interface": "iot", "l3_device": "", "device": "br-iot" }),
        ];
        let (home, intercept) = zone_devices(Some(&fw), &ifaces);
        assert_eq!(home, vec!["br-guest".to_owned(), "br-lan".to_owned()]);
        assert_eq!(intercept, Vec::<String>::new());
        assert!(fw_port_53(Some(&UciValue::Single("50:60".into()))));
        assert!(!fw_port_53(Some(&UciValue::Single("53 !53".into()))));
        assert!(!fw_port_53(Some(&UciValue::Single("x".into()))));
        assert!(fw_dns_proto(Some(&UciValue::Single("icmp udp".into()))));
        assert!(!fw_dns_proto(Some(&UciValue::Single("icmp".into()))));
        assert!(!fw_dns_proto(Some(&UciValue::Single("udp bogus".into()))));
        assert!(fw_accept(Some("acc")) && !fw_accept(Some("")) && !fw_accept(Some("accepts")));
    }

    #[test]
    fn the_tailnets_devices_once_they_may_ask_the_router() {
        let zone = "config zone 'tailscale'\n\toption name 'tailscale'\n\tlist device 'tailscale0'\n\toption masq '1'\n\toption masq6 '1'\n";
        let home = |more: &str| {
            let fw = pkg(
                "firewall",
                &format!("{zone}\toption input 'REJECT'\n{more}"),
            );
            zone_devices(Some(&fw), &[]).0
        };
        assert_eq!(home(""), Vec::<String>::new());
        assert_eq!(
            home(
                "config rule 'tailscale_dns'\n\toption src 'tailscale'\n\tlist proto 'tcp'\n\tlist proto 'udp'\n\toption dest_port '53'\n\toption target 'ACCEPT'\n"
            ),
            ["tailscale0"]
        );
    }

    #[test]
    fn interval_sets_coalesce_without_auto_merge() {
        let v4 = nft_set(
            "vpn4_wg_out",
            "ipv4_addr",
            &[
                "192.168.1.7".to_owned(),
                "192.168.1.0/24".to_owned(),
                "192.168.2.0/24".to_owned(),
                "10.0.0.5".to_owned(),
            ],
            true,
        );
        assert!(!v4.contains("auto-merge"));
        assert!(v4.contains("\t\tflags interval\n"));
        assert!(v4.contains("elements = { 10.0.0.5, 192.168.1.0-192.168.2.255 }"));

        let v6 = nft_set(
            "vpn6_wg_out",
            "ipv6_addr",
            &[
                "fd00::1".to_owned(),
                "fd00::/64".to_owned(),
                "::1".to_owned(),
                "::/128".to_owned(),
            ],
            true,
        );
        assert!(!v6.contains("auto-merge"));
        assert!(v6.contains("elements = { ::/127, fd00::/64 }"));

        let empty = nft_set("vpn6_empty", "ipv6_addr", &[], true);
        assert!(!empty.contains("auto-merge") && !empty.contains("elements"));

        let ifaces = nft_set(
            "home",
            "ifname",
            &[
                "br-lan".to_owned(),
                "bad\nname".to_owned(),
                "bad\"quote".to_owned(),
                "bad*".to_owned(),
            ],
            false,
        );
        assert!(!ifaces.contains("bad"));
        assert!(ifaces.contains("elements = { \"br-lan\" }"));
    }
}
