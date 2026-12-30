//! `adguardhome-monitor vpn-args`: the VPN devices' own dnsproxy's
//! arguments, one a line, for AdGuard Home's init script (its `vpn_args`,
//! which ran `adguardhome.uc` and `vpn-dns.uc` in `ucode -e`).
//!
//! The DNS page's servers (asked through one tunnel, [`model::served`]:
//! the dnsproxy's traffic carries its mark, from the monitor's table), and
//! while rebinding protection is on, answers with an inside address turned
//! into "no such name", as dnsmasq does. It listens on its own port
//! ([`VPN_PORT`]), never a tunnel's: that one's refusing forwarder may be
//! there (down, with the kill switch on). Nothing when it isn't needed: no
//! tunnel to serve (every one with devices has "Use VPN's DNS" on: their
//! own forwarders answer them), or the DNS page on the provider's servers.

use std::io::Write;

use milkflint_core::names;
use milkflint_sys::Root;
use milkflint_sys::uci::{self, Package, UciValue};
use milkflint_sys::vpn::Configs;

use super::model::{self, VPN_PORT};

/// The inside and special ranges an answer mustn't point at.
const BOGUS: [&str; 11] = [
    "0.0.0.0/8",
    "10.0.0.0/8",
    "100.64.0.0/10",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "::1/128",
    "::ffff:0:0/96",
    "fc00::/7",
    "fe80::/10",
];

/// The DNS page's servers as dnsproxy takes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upstreams {
    /// `--upstream`s.
    pub upstream: Vec<String>,
    /// `--fallback`s.
    pub fallback: Vec<String>,
    /// `--bootstrap`s.
    pub bootstrap: Vec<String>,
    /// `--upstream-mode`.
    pub mode: Option<String>,
}

fn single(p: Option<&Package>, section: &str, option: &str) -> Option<String> {
    p?.get(section, option).map(|v| match v {
        UciValue::Single(s) => s.clone(),
        // a list in a template: its %J
        UciValue::List(_) => milkflint_core::ucjson::to_string(&v.to_ucode()),
    })
}

/// A static server (`/^([0-9a-fA-F:.]+)(#([0-9]+))?$/`) as dnsproxy takes
/// it: `[v6]:port` or `v4:port`, port 53 unless given.
fn plain(s: &str) -> Option<String> {
    let (host, port) = s.split_once('#').map_or((s, None), |(h, p)| (h, Some(p)));
    let host_ok = !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.');
    let port_ok = port.is_none_or(names::digits);
    if !host_ok || !port_ok {
        return None;
    }
    let port = port.unwrap_or("53");
    Some(if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    })
}

/// `vpn_upstreams`: the DNS page's servers, or `None` when it uses the
/// internet provider's (they don't answer through a VPN).
pub fn upstreams(
    milkflint: Option<&Package>,
    dnsproxy: Option<&Package>,
    dhcp: Option<&Package>,
) -> Option<Upstreams> {
    let mode = milkflint
        .and_then(|m| m.get("dns", "mode"))
        .and_then(UciValue::as_str);
    let get =
        |section: &str, option: &str| model::as_list(dnsproxy.and_then(|d| d.get(section, option)));
    let enabled = dnsproxy
        .and_then(|d| d.get("global", "enabled"))
        .and_then(UciValue::as_str)
        == Some("1");
    if mode == Some("encrypted") && enabled {
        let upstream = get("servers", "upstream");
        if upstream.is_empty() {
            return None;
        }
        return Some(Upstreams {
            upstream,
            fallback: get("servers", "fallback"),
            bootstrap: get("servers", "bootstrap"),
            mode: single(dnsproxy, "global", "upstream_mode"),
        });
    }
    if mode == Some("static") {
        let list: Vec<String> = model::as_list(milkflint.and_then(|m| m.get("dns", "managed")))
            .iter()
            .filter_map(|s| plain(s))
            .collect();
        if list.is_empty() {
            return None;
        }
        let parallel = dhcp
            .and_then(|d| d.get("@dnsmasq[0]", "allservers"))
            .and_then(UciValue::as_str)
            == Some("1");
        return Some(Upstreams {
            upstream: list,
            fallback: Vec::new(),
            bootstrap: Vec::new(),
            mode: parallel.then(|| "parallel".to_owned()),
        });
    }
    None
}

/// The arguments, `None` when the dnsproxy isn't needed.
pub fn args(cfg: &Configs, dnsproxy: Option<&Package>) -> Option<Vec<String>> {
    // only its being there counts here
    let _ = model::served(cfg)?;
    let dhcp = cfg.dhcp.as_ref();
    let u = upstreams(cfg.milkflint.as_ref(), dnsproxy, dhcp)?;
    let mut out: Vec<String> = [
        "--listen",
        "127.0.0.1",
        "--port",
        &VPN_PORT.to_string(),
        "--timeout",
        "3s",
        "--cache",
        "--cache-size",
        "4194304",
        "--hosts-file-enabled=false",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    for (flag, list) in [
        ("--upstream", &u.upstream),
        ("--fallback", &u.fallback),
        ("--bootstrap", &u.bootstrap),
    ] {
        for x in list {
            out.push(flag.to_owned());
            out.push(x.clone());
        }
    }
    if let Some(m) = u.mode {
        out.push("--upstream-mode".to_owned());
        out.push(m);
    }
    let rebind = dhcp
        .and_then(|d| d.get("@dnsmasq[0]", "rebind_protection"))
        .and_then(UciValue::as_str);
    if rebind != Some("0") {
        for n in BOGUS {
            out.push("--bogus-nxdomain".to_owned());
            out.push(n.to_owned());
        }
    }
    Some(out)
}

/// The tool: the arguments one a line on `out`, nothing when none.
pub fn main(out: &mut impl Write) -> u8 {
    tool(&Root::system(), out);
    0
}

fn tool(root: &Root, out: &mut impl Write) {
    let dnsproxy = uci::load(root, "dnsproxy");
    if let Some(a) = args(&Configs::load(root), dnsproxy.as_ref()) {
        drop(writeln!(out, "{}", a.join("\n")));
    }
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    reason = "tests"
)]
mod tests {
    use super::*;

    #[test]
    fn the_tool_prints_an_argument_a_line_or_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let mut out = Vec::new();
        tool(&root, &mut out);
        assert_eq!(out, b"", "no VPN");
        root.mkdir_all("/etc/config");
        for (name, text) in [
            ("network", NET),
            ("firewall", FW),
            (
                "milkflint",
                "config dns 'dns'\n\toption mode 'static'\n\tlist managed '9.9.9.9'\n",
            ),
        ] {
            let path = format!("/etc/config/{name}");
            root.write_atomic(path, text.as_bytes(), 0o644).unwrap();
        }
        tool(&root, &mut out);
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.starts_with("--listen\n127.0.0.1\n--port\n5454\n"),
            "{text}"
        );
        assert!(text.contains("\n--upstream\n9.9.9.9:53\n"), "{text}");
    }

    fn pkg(name: &str, text: &str) -> Package {
        Package::parse(name, text).unwrap()
    }

    const NET: &str = "config interface 'wg_out'\n\toption proto 'wireguard'\n";
    const FW: &str = "config rule 'wg_out_mark_lan'\n\toption src 'lan'\n";

    fn cfg(
        mf: Option<&Package>,
        net: Option<&Package>,
        fw: Option<&Package>,
        dhcp: Option<&Package>,
    ) -> Configs {
        Configs {
            milkflint: mf.cloned(),
            network: net.cloned(),
            firewall: fw.cloned(),
            dhcp: dhcp.cloned(),
            ..Configs::default()
        }
    }

    #[test]
    fn static_servers_through_the_tunnel() {
        let (net, fw) = (pkg("network", NET), pkg("firewall", FW));
        let mf = pkg(
            "milkflint",
            "config dns 'dns'\n\toption mode 'static'\n\tlist managed '9.9.9.9'\n\tlist managed '2620:fe::fe#5353'\n\tlist managed 'dns.example'\n\tlist managed '1.1.1.1#'\n",
        );
        let a = args(&cfg(Some(&mf), Some(&net), Some(&fw), None), None).unwrap();
        assert_eq!(
            a[..14].join(" "),
            "--listen 127.0.0.1 --port 5454 --timeout 3s --cache --cache-size 4194304 --hosts-file-enabled=false --upstream 9.9.9.9:53 --upstream [2620:fe::fe]:5353"
        );
        assert_eq!(a.iter().filter(|x| *x == "--bogus-nxdomain").count(), 11);
        let dhcp = pkg(
            "dhcp",
            "config dnsmasq\n\toption rebind_protection '0'\n\toption allservers '1'\n",
        );
        let a = args(&cfg(Some(&mf), Some(&net), Some(&fw), Some(&dhcp)), None).unwrap();
        assert_eq!(a.len(), 16);
        assert_eq!(a[14..].join(" "), "--upstream-mode parallel");
        // no device through the VPN, or the VPN off
        assert_eq!(args(&cfg(Some(&mf), Some(&net), None, None), None), None);
        assert_eq!(args(&cfg(Some(&mf), None, Some(&fw), None), None), None);
        // the provider's servers
        let auto = pkg("milkflint", "config dns 'dns'\n\toption mode 'auto'\n");
        assert_eq!(
            args(&cfg(Some(&auto), Some(&net), Some(&fw), None), None),
            None
        );
    }

    #[test]
    fn encrypted_servers_and_use_vpns_dns() {
        let (net, fw) = (pkg("network", NET), pkg("firewall", FW));
        let mf = pkg("milkflint", "config dns 'dns'\n\toption mode 'encrypted'\n");
        let dp = pkg(
            "dnsproxy",
            "config dnsproxy 'global'\n\toption enabled '1'\n\tlist upstream_mode 'a'\n\tlist upstream_mode 'b'\nconfig dnsproxy 'servers'\n\tlist upstream 'https://dns.example/dns-query'\n\toption fallback 'tls://9.9.9.9'\n\tlist bootstrap '1.1.1.1'\n",
        );
        let a = args(&cfg(Some(&mf), Some(&net), Some(&fw), None), Some(&dp)).unwrap();
        assert_eq!(
            a[10..18].join(" "),
            "--upstream https://dns.example/dns-query --fallback tls://9.9.9.9 --bootstrap 1.1.1.1 --upstream-mode [ \"a\", \"b\" ]"
        );
        let off = pkg(
            "dnsproxy",
            "config dnsproxy 'global'\n\toption enabled '0'\n",
        );
        assert_eq!(
            args(&cfg(Some(&mf), Some(&net), Some(&fw), None), Some(&off)),
            None
        );
        let vpn_dns = pkg(
            "milkflint",
            "config dns 'dns'\n\toption mode 'encrypted'\nconfig vpn_client 'vpn_client'\n\toption use_vpn_dns '1'\n\toption dns '10.64.0.1'\n",
        );
        assert_eq!(
            args(&cfg(Some(&vpn_dns), Some(&net), Some(&fw), None), Some(&dp)),
            None
        );
    }

    #[test]
    fn the_tunnel_it_serves() {
        let mf = "config dns 'dns'\n\toption mode 'static'\n\tlist managed '9.9.9.9'\n\
                  config vpn_client 'vpn_client'\n\toption use_vpn_dns '1'\n\toption dns '10.64.0.1'\n\
                  config vpn_tunnel 'ovpn_out'\n\toption use_vpn_dns '0'\n\
                  config vpn_tunnels 'vpn_tunnels'\n\tlist order 'wg_out2'\n\tlist order 'ovpn_out'\n";
        let net = pkg(
            "network",
            "config interface 'wg_out'\n\toption proto 'wireguard'\n\
             config interface 'wg_out2'\n\toption proto 'wireguard'\n\
             config rule 'wg_out2_via'\n\toption mark '0x30000000/0xf0000000'\n\
             config interface 'ovpn_out'\n\toption proto 'none'\n\
             config rule 'ovpn_out_via'\n\toption mark '0x20000000/0xf0000000'\n",
        );
        let fw = pkg(
            "firewall",
            "config rule 'wg_out_mark_lan'\n\toption src 'lan'\n\
             config rule 'ovpn_out_mark_guest'\n\toption src 'guest'\n",
        );
        let mut c = cfg(Some(&pkg("milkflint", mf)), Some(&net), Some(&fw), None);
        c.openvpn = Some(pkg(
            "openvpn",
            "config openvpn 'ovpn_out'\n\toption enabled '1'\n",
        ));
        // wg_out has its own forwarder; wg_out2 (first in the order) has no
        // devices: ovpn_out
        assert_eq!(model::served(&c).map(|t| t.name), Some("ovpn_out".into()));
        let a = args(&c, None).unwrap();
        assert_eq!(a[..4].join(" "), "--listen 127.0.0.1 --port 5454");
        // OpenVPN with "Use VPN's DNS" on and nothing pushed yet: not it
        // (the next push would move it), none
        let mf_on = mf.replace("option use_vpn_dns '0'", "option use_vpn_dns '1'");
        c.milkflint = Some(pkg("milkflint", &mf_on));
        assert_eq!(model::served(&c), None);
        assert_eq!(args(&c, None), None);
    }

    /// No server on the DNS page answers through a VPN: no dnsproxy for it.
    #[test]
    fn pages_without_a_server() {
        let page = |text: &str| pkg("milkflint", &format!("config dns 'dns'\n{text}"));
        let encrypted = page("\toption mode 'encrypted'\n");
        let static_ = page("\toption mode 'static'\n\tlist managed 'dns.example'\n");
        let proxy = |servers: &str| {
            let text = format!(
                "config dnsproxy 'global'\n\toption enabled '1'\n\toption upstream_mode 'parallel'\n\
                 config dnsproxy 'servers'\n{servers}"
            );
            pkg("dnsproxy", &text)
        };
        assert_eq!(upstreams(Some(&encrypted), Some(&proxy("")), None), None);
        assert_eq!(upstreams(Some(&static_), None, None), None);
        let one = proxy("\tlist upstream 'tls://9.9.9.9'\n");
        let u = upstreams(Some(&encrypted), Some(&one), None).unwrap();
        assert_eq!(u.upstream, ["tls://9.9.9.9"]);
        assert_eq!(u.mode.as_deref(), Some("parallel"));
    }
}
