//! Which interfaces a redirect of the devices' DNS lookups covers.
//!
//! As fw4 reads the firewall's settings: the inside zones that fw4
//! already lets reach the router's DNS, and the zones the DNS page's
//! intercept catches; and the sets of the redirect's nftables table.
//!
//! Shared by the two features that redirect lookups to a program of their
//! own on the router: AdGuard Home and the DNS filter.

use std::collections::BTreeSet;

use indexmap::IndexMap;
use milkflint_core::{inet, names, uc, ucjson};
pub(crate) use milkflint_sys::netlink::dns::Previous;
use milkflint_sys::uci::{Package, Section, UciValue, as_list};
use milkflint_sys::{Cmd, Root, Runner, netlink, zones};
use milkflint_ubus::Bus;
use serde_json::{Value, json};

// An existing UDP socket otherwise keeps its old NAT decision even after
// the table changes. Do this after the kernel accepts the replacement.
pub(crate) async fn handover(root: &Root, previous: Previous) {
    if root != &Root::system() {
        return;
    }
    if let Err(error) = tokio::task::spawn_blocking(move || netlink::dns::refresh_local(&previous))
        .await
        .map_err(std::io::Error::other)
        .and_then(std::convert::identity)
    {
        tracing::warn!("couldn't refresh local UDP DNS mappings: {error}");
    }
}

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

/// netifd's interfaces, from its dump over ubus; `None` while it doesn't
/// answer (`network restart` ends it), which says nothing about them.
pub async fn interfaces(bus: &Bus) -> Option<Vec<Value>> {
    let dump: Value = bus
        .call("network.interface", "dump", &json!({}))
        .await
        .ok()?;
    dump.get("interface")?.as_array().cloned()
}

/// `a != b` for two options (two lists are never the same).
fn differ(a: Option<&UciValue>, b: Option<&UciValue>) -> bool {
    match (a, b) {
        (None, None) => false,
        (Some(UciValue::Single(x)), Some(UciValue::Single(y))) => x != y,
        _ => true,
    }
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
    let protos = as_list(v);
    if protos.is_empty() {
        return true;
    }
    let mut dns = false;
    for p in protos.iter().map(|p| p.to_ascii_lowercase()) {
        if DNS_PROTOS.contains(&p.as_str()) {
            dns = true;
        } else if !OTHER_PROTOS.contains(&p.as_str()) && !names::digits(&p) {
            return false;
        }
    }
    dns
}

/// A port or range that holds 53, none that leaves it out, none fw4 can't
/// read.
fn fw_port_53(v: Option<&UciValue>) -> bool {
    let ports = as_list(v);
    if ports.is_empty() {
        return true;
    }
    let (mut has, mut not) = (false, false);
    for p in &ports {
        let body = p.strip_prefix('!');
        let neg = body.is_some();
        let body = body.unwrap_or(p);
        let port = |s: &str| {
            if s.len() > 5 || !names::digits(s) {
                return None;
            }
            s.parse::<u16>().ok()
        };
        let (lo, hi) = body.split_once([':', '-']).unwrap_or((body, body));
        let (Some(a), Some(b)) = (port(lo), port(hi)) else {
            return false;
        };
        if a > b {
            return false;
        }
        if a <= 53 && 53 <= b {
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
        zones::enabled(r)
            && fw_accept(r.get_str("target"))
            && r.get("dest").is_none()
            && (!differ(r.get("src"), z.get("name")) || !differ(r.get("src"), Some(&star)))
            && fw_any_family(r.get("family"))
            && fw_dns_proto(r.get("proto"))
            && fw_port_53(r.get("dest_port"))
            && NARROWING.iter().all(|o| r.get(o).is_none())
    })
}

/// The interfaces of netifd's interfaces (`l3_device ?? device`, when
/// either is there).
fn l3_devices(ifaces: &[Value]) -> IndexMap<String, Value> {
    let named = |i: &Value| {
        let l3d = uc::prop(Some(i), "l3_device");
        let dev = uc::prop(Some(i), "device");
        let name = uc::prop(Some(i), "interface").and_then(Value::as_str)?;
        let either = l3d.is_some_and(uc::truthy) || dev.is_some_and(uc::truthy);
        let d = l3d.filter(|x| !x.is_null()).or(dev).filter(|_| either)?;
        Some((name.to_owned(), d.clone()))
    };
    ifaces.iter().filter_map(named).collect()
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
    let mut inside = BTreeSet::new();
    for z in zones::active(Some(fw)) {
        let mut devs = as_list(z.get("device"));
        let networks = as_list(z.get("network"));
        let live = networks.iter().filter_map(|n| l3.get(n));
        devs.extend(
            live.filter(|d| uc::truthy(*d))
                .map(|d| uc::template(Some(d))),
        );
        if (!zones::masquerades(z) || z.name == TAILNET) && fw_accepts_dns(fw, z, input_default) {
            inside.extend(devs.iter().cloned());
        }
        if let Some(name) = z.get_str("name") {
            devices.entry(name.to_owned()).or_default().extend(devs);
        }
    }
    let caught: BTreeSet<String> = fw
        .of_type("redirect")
        .filter(|(_, r)| zones::dns_intercept(r))
        .filter_map(|(_, r)| devices.get(r.get_str("src")?))
        .flatten()
        .cloned()
        .collect();
    (inside.into_iter().collect(), caught.into_iter().collect())
}

/// A set of the redirect's table: the interfaces `devices`.
pub fn device_set(name: &str, devices: &[String]) -> String {
    let names = devices
        .iter()
        .filter(|d| d.len() < 16 && names::is_device_name(d))
        .map(|d| ucjson::to_string(&Value::String(d.clone())));
    set(name, "ifname", &names.collect::<Vec<_>>().join(", "))
}

/// One of addresses and networks.
pub fn address_set(name: &str, addresses: &[String], v6: bool) -> String {
    let ty = if v6 { "ipv6_addr" } else { "ipv4_addr" };
    let body = inet::coalesce_intervals(addresses.iter().map(String::as_str), v6);
    set(name, &format!("{ty}\n\t\tflags interval"), &body)
}

fn set(name: &str, ty: &str, body: &str) -> String {
    let elements = if body.is_empty() {
        String::new()
    } else {
        format!("\t\telements = {{ {body} }}\n")
    };
    format!("\tset {name} {{\n\t\ttype {ty}\n{elements}\t}}\n")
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
        let v4 = address_set(
            "vpn4_wg_out",
            &[
                "192.168.1.7".to_owned(),
                "192.168.1.0/24".to_owned(),
                "192.168.2.0/24".to_owned(),
                "10.0.0.5".to_owned(),
            ],
            false,
        );
        assert!(!v4.contains("auto-merge"));
        assert!(v4.contains("\t\tflags interval\n"));
        assert!(v4.contains("elements = { 10.0.0.5, 192.168.1.0-192.168.2.255 }"));

        let v6 = address_set(
            "vpn6_wg_out",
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

        let empty = address_set("vpn6_empty", &[], true);
        assert!(!empty.contains("auto-merge") && !empty.contains("elements"));

        let ifaces = device_set(
            "home",
            &[
                "br-lan".to_owned(),
                "bad\nname".to_owned(),
                "bad\"quote".to_owned(),
                "bad*".to_owned(),
            ],
        );
        assert!(!ifaces.contains("bad"));
        assert!(ifaces.contains("elements = { \"br-lan\" }"));
    }

    /// A zone of its own whose devices reach the router's DNS by a rule, and
    /// each thing that keeps such a rule from letting them all.
    #[test]
    fn rules_that_open_the_routers_dns_to_a_zone() {
        let open = |more: &str| {
            let rule = [
                ("src", "iot"),
                ("target", "accept"),
                ("dest_port", "53"),
                ("proto", "udp"),
            ];
            let mut text =
                "config zone\n\toption name 'iot'\n\tlist device 'br-iot'\nconfig rule\n"
                    .to_owned();
            let changed = more.split_whitespace().next().unwrap_or_default();
            for (k, v) in rule.iter().filter(|(k, _)| *k != changed) {
                text = format!("{text}\toption {k} '{v}'\n");
            }
            if !more.is_empty() {
                text = format!("{text}\toption {more}\n");
            }
            !zone_devices(Some(&pkg("firewall", &text)), &[])
                .0
                .is_empty()
        };
        for all_of_it in [
            "",
            "src '*'",
            "family 'any'",
            "family '*'",
            "proto ''",
            "proto 'icmp 17'",
            "proto 'icmp\t17'",
            "dest_port ''",
            "dest_port '1-100 443'",
            "dest_port '!80 53'",
            "dest_port '80\t53'",
            "enabled '1'",
        ] {
            assert!(open(all_of_it), "{all_of_it}");
        }
        for not_all in [
            "src 'lan'",
            "target 'DROP'",
            "target ''",
            "dest 'wan'",
            "family 'ipv4'",
            "proto 'tcp nonsense'",
            "proto 'icmp 47'",
            "dest_port '80'",
            "dest_port '!80'",
            "dest_port '1-100 !53'",
            "dest_port '1-2-3'",
            "dest_port '1-99999'",
            "dest_port '53 70000'",
            "dest_port '53 200:100'",
            "dest_port '000053'",
            "dest_port 'dns'",
            "enabled 'off'",
            "enabled 'invalid'",
            "src_mac '02:00:00:00:00:01'",
        ] {
            assert!(!open(not_all), "{not_all}");
        }
    }

    #[test]
    fn an_intercept_uses_every_active_section_of_its_zone() {
        let fw = pkg(
            "firewall",
            "config zone\n option name lan\n option input ACCEPT\n option network 'lan\tguest'\n\
             config zone\n option name lan\n option input ACCEPT\n list device br-other\n\
             config zone\n option name lan\n option enabled off\n list device br-disabled\n\
             config zone\n option name wan\n option masq yes\n list device eth1\n\
             config redirect milkflint_dns_intercept\n option src lan\n\
             config redirect milkflint_dns_intercept_wan\n option src wan\n option enabled no\n",
        );
        let ifaces = [
            json!({"interface":"lan", "device":"br-lan"}),
            json!({"interface":"guest", "device":"br-guest"}),
        ];
        let (home, caught) = zone_devices(Some(&fw), &ifaces);
        assert_eq!(home, ["br-guest", "br-lan", "br-other"]);
        assert_eq!(caught, home);
    }

    #[test]
    fn a_zone_without_a_name_and_the_pages_intercept() {
        let zones = "config defaults\n\toption input 'ACCEPT'\n\
            config zone\n\tlist device 'br-lab'\n\tlist device 'br-lab'\n\
            config zone\n\toption name 'off'\n\tlist device 'br-off'\n\toption enabled '0'\n\
            config zone\n\toption name 'iot'\n\tlist device 'br-iot'\n\toption input 'DROP'\n\
            config zone\n\toption name 'odd'\n\tlist network 'odd'\n\tlist network 'down'\n";
        let intercepts = |sections: &[(&str, &str)]| {
            let all = sections
                .iter()
                .fold(zones.to_owned(), |text, (name, more)| {
                    format!("{text}config redirect '{name}'\n{more}")
                });
            let ifaces = [
                json!({ "interface": "odd", "device": "br-odd" }),
                json!({ "interface": "down" }),
                json!({ "device": "br-none" }),
            ];
            zone_devices(Some(&pkg("firewall", &all)), &ifaces)
        };
        let iot = "\toption src 'iot'\n";
        let (home, caught) = intercepts(&[
            ("milkflint_dns_intercept", iot),
            ("milkflint_dns_intercept_iot", iot),
            ("milkflint_dns_intercept_gone", "\toption src 'gone'\n"),
            ("milkflint_dns_intercept_any", ""),
        ]);
        // Without option name, fw4 skips the section altogether.
        assert_eq!(home, ["br-odd"]);
        assert_eq!(caught, ["br-iot"]);
        let off = format!("{iot}\toption enabled '0'\n");
        let (_, not_caught) = intercepts(&[
            ("milkflint_dns_intercept", &off),
            ("milkflint_dns_intercept_", iot),
            ("milkflint_dns_intercept_Iot", iot),
            ("milkflint_dns_interceptor", iot),
            ("dns_intercept", iot),
        ]);
        assert_eq!(not_caught, [""; 0]);
        assert_eq!(zone_devices(None, &[]), (Vec::new(), Vec::new()));
    }

    #[test]
    fn options_in_a_list_are_not_one_value() {
        let list = UciValue::List(vec!["iot".to_owned()]);
        assert!(differ(Some(&list), Some(&list)));
        assert!(differ(None, Some(&UciValue::Single("iot".to_owned()))));
        assert!(!differ(None, None));
        assert!(!fw_any_family(Some(&list)));
    }
}
