//! The VPN client's settings, as the VPN feature's ucode reads them.
//!
//! From `features/vpn/bin/vpn-dns.uc` and `vpn-watch.uc`, for the features
//! that follow the VPN (AdGuard Home's monitor, the VPN's own): whether
//! it's wanted, its kill switch, "Use VPN's DNS" and its servers, and the
//! sites that go direct. Each function is the ucode's of the same name, on
//! the configs a cursor reads (`Package`s, `None` for one that isn't
//! there).

use milkflint_core::uc;

use crate::uci::{Package, UciValue};

/// The VPN client's interface.
pub const IFACE: &str = "wg_out";
/// The tunnel watcher's state (`{ up, since, reason, dns_ok }`).
pub const STATE_FILE: &str = "/var/run/milkflint/vpn-tunnel.json";
/// The VPN's routing mark.
pub const VPN_MARK: &str = "0x10000000";
/// ... and its mask.
pub const VPN_MASK: &str = "0xf0000000";
/// The VPN's DNS forwarder ("Use VPN's DNS").
pub const VPN_DNS_PORT: u16 = 5455;
/// The account the forwarders run as.
pub const VPN_USER: &str = "adguardvpn";
/// The router's own dnsmasq, as dnsmasq's `--server` takes it.
pub const DNSMASQ_LOCAL: &str = "127.0.0.1#53";

/// `vpn-dns.uc`'s `as_list`: a uci list, or an option's words
/// (`split(trim(v), /[ \t]+/)`; one of only spaces is one empty word).
pub fn as_list(v: Option<&UciValue>) -> Vec<String> {
    crate::uci::as_list(v)
}

/// `v == text`: only a single value can be.
fn is(v: Option<&UciValue>, text: &str) -> bool {
    v.and_then(UciValue::as_str) == Some(text)
}

/// `/^([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})$/`, each part
/// 255 at most.
pub fn is_ipv4(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|p| {
            (1..=3).contains(&p.len())
                && p.bytes().all(|b| b.is_ascii_digit())
                && p.parse::<u16>().is_ok_and(|v| v <= 255)
        })
}

/// A colon, only hex digits and colons, `::` once at most.
pub fn is_ipv6(s: &str) -> bool {
    s.contains(':')
        && s.bytes().all(|b| b.is_ascii_hexdigit() || b == b':')
        && s.split("::").count() <= 2
}

/// `wg_out` is a WireGuard interface that isn't turned off.
fn iface_on(network: Option<&Package>) -> bool {
    network
        .and_then(|n| n.section(IFACE))
        .is_some_and(|i| !is(i.get("disabled"), "1") && is(i.get("proto"), "wireguard"))
}

/// `/^wg_out_mark_[a-z0-9_]+$/`.
fn is_mark_rule(name: &str) -> bool {
    name.strip_prefix("wg_out_mark_").is_some_and(|s| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    })
}

/// `vpn-watch.uc`'s `wanted`: not an access point, `wg_out` a WireGuard
/// interface that's on, and a `wg_out_mark_*` rule on (devices marked for
/// it).
pub fn wanted(
    milkflint: Option<&Package>,
    network: Option<&Package>,
    firewall: Option<&Package>,
) -> bool {
    if is(milkflint.and_then(|m| m.get("mode", "mode")), "ap") || !iface_on(network) {
        return false;
    }
    firewall
        .into_iter()
        .flat_map(|f| f.of_type("rule"))
        .any(|(_, r)| !is(r.get("enabled"), "0") && r.name.starts_with("wg_out_mark_"))
}

/// `vpn-watch.uc`'s `killswitch`: `network.wg_out_kill` there and not
/// turned off (`disabled` one of 1, true, yes, on, enabled).
pub fn killswitch(network: Option<&Package>) -> bool {
    network
        .and_then(|n| n.section("wg_out_kill"))
        .is_some_and(|r| {
            !matches!(
                r.get_str("disabled"),
                Some("1" | "true" | "yes" | "on" | "enabled")
            )
        })
}

/// `vpn-dns.uc`'s `vpn_dns_servers`: the VPN's DNS servers to use.
///
/// With `wg_out` on, a source marked for it and "Use VPN's DNS" on
/// (`milkflint.vpn_client.use_vpn_dns`): its servers that can be used (IPv6
/// ones only when `wg_out` has an IPv6 address), each once; `None` when it
/// shouldn't run.
pub fn vpn_dns_servers(
    milkflint: Option<&Package>,
    network: Option<&Package>,
    firewall: Option<&Package>,
) -> Option<Vec<String>> {
    if is(milkflint.and_then(|m| m.get("mode", "mode")), "ap") || !iface_on(network) {
        return None;
    }
    let meta = milkflint?.section("vpn_client")?;
    if !is(meta.get("use_vpn_dns"), "1") {
        return None;
    }
    let source = firewall
        .into_iter()
        .flat_map(|f| f.of_type("rule"))
        .any(|(_, r)| !is(r.get("enabled"), "0") && is_mark_rule(&r.name));
    if !source {
        return None;
    }
    let iface = network.and_then(|n| n.section(IFACE));
    let has_v6 = as_list(iface.and_then(|i| i.get("addresses")))
        .iter()
        .any(|a| a.contains(':'));
    let mut out: Vec<String> = Vec::new();
    for raw in as_list(meta.get("dns")) {
        let ip = uc::trim(&raw);
        if (is_ipv4(ip) || (has_v6 && is_ipv6(ip))) && !out.iter().any(|o| o == ip) {
            out.push(ip.to_owned());
        }
    }
    (!out.is_empty()).then_some(out)
}

/// The VPN page's host rule (`host_name`): two labels or more, each 1 to 63
/// of a-z, 0-9 and `-`, not starting or ending with `-`, the last starting
/// with a letter; 253 at most.
pub fn host_name(s: &str) -> bool {
    if s.len() > 253 {
        return false;
    }
    let labels: Vec<&str> = s.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    let label_ok = |l: &&str| {
        let b = l.as_bytes();
        !b.is_empty()
            && b.len() <= 63
            && b.first() != Some(&b'-')
            && b.last() != Some(&b'-')
            && b.iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
    };
    labels.iter().all(label_ok)
        && labels
            .last()
            .and_then(|l| l.as_bytes().first())
            .is_some_and(u8::is_ascii_lowercase)
}

/// `direct_domains`: the sites that go direct.
///
/// The `domain` list of dhcp section `wg_out_direct`, in lower case, the
/// ones that pass the page's host rule, once each; the others (as written,
/// once each) into `skipped` when given.
pub fn direct_domains(
    dhcp: Option<&Package>,
    mut skipped: Option<&mut Vec<String>>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for d in as_list(dhcp.and_then(|p| p.get("wg_out_direct", "domain"))) {
        let raw = uc::trim(&d);
        let name = raw.to_ascii_lowercase();
        if raw.is_empty() || out.contains(&name) {
            continue;
        }
        if host_name(&name) {
            out.push(name);
        } else if let Some(s) = skipped.as_deref_mut()
            && !s.iter().any(|x| x == raw)
        {
            s.push(raw.to_owned());
        }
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
    reason = "tests"
)]
mod tests {
    use super::*;

    fn pkg(name: &str, text: &str) -> Package {
        Package::parse(name, text).unwrap()
    }

    const NET: &str =
        "config interface 'wg_out'\n\toption proto 'wireguard'\n\tlist addresses '10.64.0.2/32'\n";
    const FW: &str = "config rule 'wg_out_mark_lan'\n\toption src 'lan'\n";
    const MF: &str = "config vpn_client 'vpn_client'\n\toption use_vpn_dns '1'\n\toption dns ' 10.64.0.1  fd00::1 10.64.0.1 300.1.1.1 1.2.3'\n";

    #[test]
    fn wanted_and_the_kill_switch() {
        let (net, fw) = (pkg("network", NET), pkg("firewall", FW));
        assert!(wanted(None, Some(&net), Some(&fw)));
        let ap = pkg("milkflint", "config mode 'mode'\n\toption mode 'ap'\n");
        assert!(!wanted(Some(&ap), Some(&net), Some(&fw)));
        let off = pkg(
            "firewall",
            "config rule 'wg_out_mark_lan'\n\toption enabled '0'\n",
        );
        assert!(!wanted(None, Some(&net), Some(&off)));
        // a prefix is enough here (vpn_dns_servers wants the whole pattern)
        let odd = pkg("firewall", "config rule 'wg_out_mark_'\n");
        assert!(wanted(None, Some(&net), Some(&odd)));
        let disabled = pkg(
            "network",
            "config interface 'wg_out'\n\toption proto 'wireguard'\n\toption disabled '1'\n",
        );
        assert!(!wanted(None, Some(&disabled), Some(&fw)));
        assert!(!killswitch(Some(&net)));
        let kill = pkg(
            "network",
            "config interface 'wg_out_kill'\n\toption proto 'none'\n",
        );
        assert!(killswitch(Some(&kill)));
        let kill_off = pkg(
            "network",
            "config interface 'wg_out_kill'\n\toption disabled 'yes'\n",
        );
        assert!(!killswitch(Some(&kill_off)));
        assert!(!killswitch(None));
    }

    #[test]
    fn its_dns_servers() {
        let (net, fw, mf) = (
            pkg("network", NET),
            pkg("firewall", FW),
            pkg("milkflint", MF),
        );
        assert_eq!(
            vpn_dns_servers(Some(&mf), Some(&net), Some(&fw)),
            Some(vec!["10.64.0.1".to_owned()])
        );
        let net6 = pkg("network", &format!("{NET}\tlist addresses 'fd00::2/128'\n"));
        assert_eq!(
            vpn_dns_servers(Some(&mf), Some(&net6), Some(&fw)),
            Some(vec!["10.64.0.1".to_owned(), "fd00::1".to_owned()])
        );
        let no_mark = pkg("firewall", "config rule 'wg_out_mark_'\n");
        assert_eq!(vpn_dns_servers(Some(&mf), Some(&net), Some(&no_mark)), None);
        let off = pkg(
            "milkflint",
            "config vpn_client 'vpn_client'\n\toption use_vpn_dns '0'\n\toption dns '10.64.0.1'\n",
        );
        assert_eq!(vpn_dns_servers(Some(&off), Some(&net), Some(&fw)), None);
        let bad = pkg(
            "milkflint",
            "config vpn_client 'vpn_client'\n\toption use_vpn_dns '1'\n\toption dns '1.2.3.256'\n",
        );
        assert_eq!(vpn_dns_servers(Some(&bad), Some(&net), Some(&fw)), None);
        assert_eq!(vpn_dns_servers(None, Some(&net), Some(&fw)), None);
    }

    #[test]
    fn the_sites_that_go_direct() {
        let dhcp = pkg(
            "dhcp",
            "config domain 'wg_out_direct'\n\tlist domain 'BBC.co.uk'\n\tlist domain ' tv.example '\n\tlist domain 'bbc.co.uk'\n\tlist domain 'bad_name'\n\tlist domain 'bad_name'\n\tlist domain '1.2.3.4'\n\tlist domain ''\n",
        );
        let mut skipped = Vec::new();
        assert_eq!(
            direct_domains(Some(&dhcp), Some(&mut skipped)),
            vec!["bbc.co.uk".to_owned(), "tv.example".to_owned()]
        );
        assert_eq!(skipped, vec!["bad_name".to_owned(), "1.2.3.4".to_owned()]);
        let words = pkg(
            "dhcp",
            "config domain 'wg_out_direct'\n\toption domain 'a.example\tb.example'\n",
        );
        assert_eq!(
            direct_domains(Some(&words), None),
            vec!["a.example".to_owned(), "b.example".to_owned()]
        );
        assert!(host_name("a-b.c9") && !host_name("a.9c") && !host_name("-a.b") && !host_name("a"));
        assert!(!host_name(&format!("{}.com", "a".repeat(64))));
        assert_eq!(
            as_list(Some(&UciValue::Single("  ".into()))),
            vec![String::new()]
        );
        assert!(is_ipv4("10.0.0.255") && !is_ipv4("10.0.0.0256") && !is_ipv4("1.2.3"));
        assert!(is_ipv6("fd00::1") && !is_ipv6("fd00::1::2") && !is_ipv6("1.2.3.4"));
    }
}
