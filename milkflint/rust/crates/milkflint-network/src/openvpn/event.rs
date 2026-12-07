//! `ovpn-event`: a client tunnel's state, from OpenVPN's own scripts.
//!
//! OpenWrt's init has OpenVPN call `/usr/libexec/openvpn-hotplug <action>
//! <name>` on `up`, `route-up`, `down` …, which runs
//! `/etc/hotplug.d/openvpn/*` with `ACTION`, `INSTANCE` and OpenVPN's own
//! environment; `50-milkflint` runs this for `ovpn_out*` tunnels. It
//! writes `/var/run/milkflint/ovpn-<tunnel>.json` `{ up, since, ipv4,
//! ipv6, dns, domains, remote }`: the tunnel's addresses, the DNS servers
//! the server pushed (`dhcp-option DNS`/`DNS6` in `foreign_option_<n>`, and
//! 2.6's `dns_server_<n>_address_<m>`), the domains it pushed
//! (`dhcp-option DOMAIN`/`DOMAIN-SEARCH`, 2.6's `dns_search_domain_<n>`:
//! the VPN's own names, which its DNS may answer with private addresses),
//! and the server's address. When what the tunnel's DNS forwarder is
//! started with changed (the pushed servers it uses, or its IPv6 ones,
//! which it asks only while the tunnel has an IPv6 address; the domains),
//! the VPN's service reloads in the background, so its forwarder takes the
//! new ones. OpenVPN waits for its scripts, so this asks nothing of ubus
//! and returns at once.
//!
//! On `down` the addresses go and the DNS servers and domains stay, and
//! nothing reloads: the forwarder keeps them while the tunnel reconnects
//! (with the kill switch on, nothing leaves meanwhile anyway).
//!
//! A server that gives no IPv6 address: the tunnel's table gets
//! `unreachable default metric 1` while it's up ([`no_ipv6`]), so devices'
//! IPv6 is turned away at once, as for a WireGuard tunnel without IPv6.
//! `vpn-watch tidy` takes one left in a slot no OpenVPN tunnel has now.
//!
//! The tunnel's MTU ([`keep_mtu`]): the one set on the page, else
//! automatic. With offload (DCO) OpenVPN's own `mssfix` never runs, the
//! data packets never reaching it, so the device's MTU is what fw4's MSS
//! clamp (`mtu_fix`) goes by; at a provider's `tun-mtu 1500` every
//! full-size packet went out in two pieces. So an offloaded tunnel's
//! automatic MTU is what fits in one packet on the way to its server
//! ([`fitting_mtu`]); a tunnel OpenVPN carries itself keeps OpenVPN's.
//! It's worked out when the device opens (`up`, and `route-up` after it)
//! and kept in the state file as `mtu_auto`: a soft restart with
//! `persist-tun` keeps the device and runs neither hook. `ovpn-sync`
//! applies a change on the page to a tunnel that's up.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use milkflint_sys::uci::UciValue;
use milkflint_sys::{Cmd, Output, Runner, vpn};
use serde_json::{Value, json};

use super::names;
use super::service::Env;
use crate::vpn::dns;

/// The most DNS servers kept, and the most domains.
const MAX_DNS: usize = 8;

/// What OpenVPN told the script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// `up`, `route-up` or `down`.
    pub action: String,
    /// The tunnel (`ovpn_out` …).
    pub tunnel: String,
    /// Its IPv4 address.
    pub ipv4: Option<String>,
    /// Its IPv6 address.
    pub ipv6: Option<String>,
    /// The DNS servers pushed, in order, each once.
    pub dns: Vec<String>,
    /// The domains pushed, in order, each once.
    pub domains: Vec<String>,
    /// The server's address.
    pub remote: Option<String>,
    /// It reaches its server over TCP (`proto_1`: the config's `proto`; a
    /// `remote` line's own isn't in the environment).
    pub tcp: bool,
    /// The MTU OpenVPN was given (`tun_mtu`: the provider's `tun-mtu`).
    pub tun_mtu: Option<u32>,
}

/// The environment's DNS servers: `foreign_option_<n>` by `n`, then
/// `dns_server_<n>_address_<m>` by `n` and `m`.
fn dns_servers(vars: &[(String, String)]) -> Vec<String> {
    let mut pushed: Vec<(u32, u32, u32, IpAddr)> = Vec::new();
    for (k, v) in vars {
        if let Some(n) = k
            .strip_prefix("foreign_option_")
            .and_then(|n| n.parse::<u32>().ok())
        {
            let mut w = v.split_whitespace();
            if let (Some("dhcp-option"), Some("DNS" | "DNS6"), Some(ip), None) =
                (w.next(), w.next(), w.next(), w.next())
                && let Ok(ip) = ip.parse::<IpAddr>()
            {
                pushed.push((0, n, 0, ip));
            }
        } else if let Some(rest) = k.strip_prefix("dns_server_")
            && let Some((n, m)) = rest.split_once("_address_")
            && let (Ok(n), Ok(m)) = (n.parse::<u32>(), m.parse::<u32>())
            && let Ok(ip) = v.trim().parse::<IpAddr>()
        {
            pushed.push((1, n, m, ip));
        }
    }
    pushed.sort_unstable();
    let mut out: Vec<String> = Vec::new();
    for (_, _, _, ip) in pushed {
        let s = ip.to_string();
        if !out.contains(&s) && out.len() < MAX_DNS {
            out.push(s);
        }
    }
    out
}

/// A domain as dnsmasq takes one: letters, digits, dots and hyphens.
fn is_domain(d: &str) -> bool {
    !d.is_empty()
        && d.len() <= 253
        && d.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

/// The environment's domains: `dhcp-option DOMAIN` and `DOMAIN-SEARCH` in
/// `foreign_option_<n>` by `n`, then `dns_search_domain_<n>` by `n`.
fn domains(vars: &[(String, String)]) -> Vec<String> {
    let mut pushed: Vec<(u32, u32, &str)> = Vec::new();
    for (k, v) in vars {
        if let Some(n) = k
            .strip_prefix("foreign_option_")
            .and_then(|n| n.parse::<u32>().ok())
        {
            let mut w = v.split_whitespace();
            if let (Some("dhcp-option"), Some("DOMAIN" | "DOMAIN-SEARCH"), Some(d), None) =
                (w.next(), w.next(), w.next(), w.next())
            {
                pushed.push((0, n, d));
            }
        } else if let Some(n) = k
            .strip_prefix("dns_search_domain_")
            .and_then(|n| n.parse::<u32>().ok())
        {
            pushed.push((1, n, v.trim()));
        }
    }
    pushed.sort_unstable();
    let mut out: Vec<String> = Vec::new();
    for (_, _, d) in pushed {
        if is_domain(d) && !out.iter().any(|o| o == d) && out.len() < MAX_DNS {
            out.push(d.to_owned());
        }
    }
    out
}

/// The event in OpenVPN's environment, when it's one for a client
/// tunnel's state.
pub fn from_vars(vars: &[(String, String)]) -> Option<Event> {
    let get = |k: &str| vars.iter().find(|(n, _)| n == k).map(|(_, v)| v.trim());
    let action = get("ACTION").filter(|a| matches!(*a, "up" | "route-up" | "down"))?;
    let tunnel = get("INSTANCE").filter(|i| names::is_tunnel(i))?;
    let ipv4 = get("ifconfig_local")
        .and_then(|a| a.parse::<Ipv4Addr>().ok())
        .map(|a| a.to_string());
    let ipv6 = get("ifconfig_ipv6_local")
        .and_then(|a| a.parse::<Ipv6Addr>().ok())
        .map(|a| a.to_string());
    let remote = get("trusted_ip")
        .or_else(|| get("trusted_ip6"))
        .and_then(|a| a.parse::<IpAddr>().ok())
        .map(|a| a.to_string());
    Some(Event {
        action: action.to_owned(),
        tunnel: tunnel.to_owned(),
        ipv4,
        ipv6,
        dns: dns_servers(vars),
        domains: domains(vars),
        remote,
        tcp: get("proto_1").is_some_and(|p| p.starts_with("tcp")),
        tun_mtu: get("tun_mtu").and_then(|m| m.parse::<u32>().ok()),
    })
}

/// A state's list of strings under `key`: its DNS servers, its domains.
fn list_of(state: Option<&Value>, key: &str) -> Vec<String> {
    state
        .and_then(|s| s.get(key))
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
}

/// A state's DNS servers.
pub fn dns_of(state: Option<&Value>) -> Vec<String> {
    list_of(state, "dns")
}

/// The state after `ev` (`prev`: the state before, if any), with the
/// tunnel's automatic MTU (`mtu_auto`: the one before when `None`).
pub fn next_state(prev: Option<&Value>, ev: &Event, now: i64, mtu_auto: Option<u32>) -> Value {
    let was_up = prev
        .and_then(|p| p.get("up"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let prev_since = prev.and_then(|p| p.get("since")).and_then(Value::as_i64);
    let mtu_auto = mtu_auto.map_or_else(
        || {
            prev.and_then(|p| p.get("mtu_auto"))
                .cloned()
                .unwrap_or(Value::Null)
        },
        Value::from,
    );
    if ev.action == "down" {
        let remote = prev
            .and_then(|p| p.get("remote"))
            .cloned()
            .unwrap_or(Value::Null);
        return json!({
            "up": false, "since": now, "ipv4": null, "ipv6": null,
            "dns": dns_of(prev), "domains": list_of(prev, "domains"), "remote": remote,
            "mtu_auto": mtu_auto,
        });
    }
    let since = match (ev.action.as_str(), was_up, prev_since) {
        ("route-up", true, Some(s)) => s,
        _ => now,
    };
    json!({
        "up": true, "since": since, "ipv4": ev.ipv4, "ipv6": ev.ipv6,
        "dns": ev.dns, "domains": ev.domains, "remote": ev.remote,
        "mtu_auto": mtu_auto,
    })
}

/// The tunnel's DNS forwarder as the VPN's service would start it by these
/// configs: its dnsmasq's arguments (the servers it asks, the VPN's own
/// domains, or refusing while the tunnel is down), `None` for no forwarder.
fn forwarder_setup<R: Runner>(
    env: &Env<R>,
    cfg: &vpn::Configs,
    tunnel: &str,
) -> Option<Vec<String>> {
    let t = cfg.tunnel(tunnel)?;
    let state = env.root.read(t.state_file()).ok().flatten();
    let mode = dns::forwarder_mode(cfg, &t, state.as_deref());
    dns::forwarder_wanted(cfg, &t, mode)
        .then(|| dns::dnsmasq_args(cfg, &t, mode))
        .flatten()
}

/// One event: the state written, and whether it was one of ours.
///
/// The VPN's service is reloaded (in the background) when what the
/// tunnel's DNS forwarder is started with changed, but not on `down`; the
/// device gets its MTU while it's up.
pub async fn handle<R: Runner>(env: &Env<R>, vars: &[(String, String)]) -> bool {
    let Some(ev) = from_vars(vars) else {
        return false;
    };
    let path = names::client_state(&ev.tunnel);
    let prev = env.root.read_json(&path);
    let mtu_auto = if ev.action == "down" {
        None
    } else {
        auto_mtu(env, &ev).await
    };
    let next = next_state(prev.as_ref(), &ev, env.now(), mtu_auto);
    let before = (ev.action != "down")
        .then(|| forwarder_setup(env, &vpn::Configs::load(&env.root), &ev.tunnel));
    drop(env.root.write_json(&path, &next, 0o644));
    let cfg = vpn::Configs::load(&env.root);
    if let Some(before) = before
        && before != forwarder_setup(env, &cfg, &ev.tunnel)
    {
        drop(env.runner.start(Cmd::new(names::VPN_INIT).arg("reload")));
    }
    if let Some(t) = cfg.tunnel(&ev.tunnel) {
        drop(env.runner.start(no_ipv6(&ev, t.table())));
        if ev.action != "down" {
            let _set = keep_mtu(env, &cfg, &t);
        }
    }
    true
}

// ---- the tunnel's MTU ----

/// OpenVPN's data channel in each packet: opcode and peer ID (4), packet
/// ID (4) and the AEAD tag (16). Offload runs only AEAD ciphers.
const DATA_CHANNEL: u32 = 24;
/// UDP's header.
const UDP_HEADER: u32 = 8;
/// TCP's header with timestamps, and OpenVPN's length before each packet.
const TCP_HEADER: u32 = 20 + 12 + 2;
/// IPv6's smallest MTU: below it the tunnel would lose IPv6.
pub const MIN_MTU: u32 = 1280;
/// The most a tunnel is given: what the home network's devices send.
pub const MAX_MTU: u32 = 1500;

/// What fits in one packet on a line of `line` bytes to the server: less
/// its IP header (IPv4 or IPv6), UDP's or TCP's and OpenVPN's own, no more
/// than OpenVPN was given, from [`MIN_MTU`] to [`MAX_MTU`].
pub fn fitting_mtu(line: u32, server_v6: bool, tcp: bool, given: Option<u32>) -> u32 {
    let ip: u32 = if server_v6 { 40 } else { 20 };
    let transport = if tcp { TCP_HEADER } else { UDP_HEADER };
    let fits = line.saturating_sub(ip.saturating_add(transport).saturating_add(DATA_CHANNEL));
    given.map_or(fits, |g| fits.min(g)).clamp(MIN_MTU, MAX_MTU)
}

/// The device and the MTU `ip route get` gives for the way to the server
/// (`mtu N` or `mtu lock N`, a route's own or a learnt path MTU).
pub fn route_of(text: &str) -> (Option<&str>, Option<u32>) {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut dev = None;
    let mut mtu = None;
    for (i, w) in words.iter().enumerate() {
        let next = |n: usize| words.get(i.saturating_add(n)).copied();
        match *w {
            "dev" if dev.is_none() => {
                dev = next(1).filter(|d| milkflint_core::names::is_device_name(d));
            }
            "mtu" if mtu.is_none() => {
                let n = if next(1) == Some("lock") {
                    next(2)
                } else {
                    next(1)
                };
                mtu = n.and_then(|n| n.parse::<u32>().ok());
            }
            _ => {}
        }
    }
    (dev, mtu)
}

/// The line's MTU on the way to `server`: the smaller of its device's and
/// its route's.
async fn line_mtu<R: Runner>(env: &Env<R>, server: IpAddr) -> Option<u32> {
    let out = env
        .runner
        .run(Cmd::new(IP).args(["route".to_owned(), "get".to_owned(), server.to_string()]))
        .await
        .ok()
        .filter(Output::success)?;
    let text = out.stdout_text();
    let (dev, route) = route_of(&text);
    let device = dev
        .and_then(|d| env.root.read_line(format!("/sys/class/net/{d}/mtu")))
        .and_then(|m| m.trim().parse::<u32>().ok());
    match (device, route) {
        (Some(d), Some(r)) => Some(d.min(r)),
        (d, r) => d.or(r),
    }
}

/// The device is the kernel's (offload: `DEVTYPE=ovpn`).
fn offloaded<R: Runner>(env: &Env<R>, dev: &str) -> bool {
    env.root
        .read(format!("/sys/class/net/{dev}/uevent"))
        .ok()
        .flatten()
        .is_some_and(|u| u.lines().any(|l| l == "DEVTYPE=ovpn"))
}

/// A device's MTU now; `None` without the device.
fn device_mtu<R: Runner>(env: &Env<R>, dev: &str) -> Option<u32> {
    env.root
        .read_line(format!("/sys/class/net/{dev}/mtu"))
        .and_then(|m| m.trim().parse::<u32>().ok())
}

/// The tunnel's automatic MTU as its device opens: offloaded, what fits on
/// the way to its server; carried by OpenVPN, OpenVPN's own (`tun_mtu`),
/// as its `mssfix` works. `None` while that's unknown.
pub async fn auto_mtu<R: Runner>(env: &Env<R>, ev: &Event) -> Option<u32> {
    if !offloaded(env, &ev.tunnel) {
        return ev.tun_mtu;
    }
    let server = ev.remote.as_deref()?.parse::<IpAddr>().ok()?;
    let line = line_mtu(env, server).await?;
    Some(fitting_mtu(line, server.is_ipv6(), ev.tcp, ev.tun_mtu))
}

/// An MTU set on the page: from [`MIN_MTU`] to [`MAX_MTU`].
pub fn set_mtu(set: Option<&str>) -> Option<u32> {
    set.and_then(|m| m.trim().parse::<u32>().ok())
        .filter(|m| (MIN_MTU..=MAX_MTU).contains(m))
}

/// The MTU a client tunnel's device should have: the one set on the page
/// (`milkflint.<tunnel>.mtu`), else its state file's `mtu_auto`.
pub fn wanted_mtu<R: Runner>(env: &Env<R>, cfg: &vpn::Configs, t: &vpn::Tunnel) -> Option<u32> {
    set_mtu(
        cfg.meta(t)
            .and_then(|m| m.get("mtu"))
            .and_then(UciValue::as_str),
    )
    .or_else(|| {
        env.root
            .read_json(names::client_state(&t.name))
            .and_then(|s| s.get("mtu_auto").and_then(Value::as_u64))
            .and_then(|m| u32::try_from(m).ok())
    })
}

/// A client tunnel's device given the MTU it should have, when it's there
/// with another. Whether it was set.
pub fn keep_mtu<R: Runner>(env: &Env<R>, cfg: &vpn::Configs, t: &vpn::Tunnel) -> bool {
    let (Some(mtu), Some(now)) = (wanted_mtu(env, cfg, t), device_mtu(env, &t.name)) else {
        return false;
    };
    if now == mtu {
        return false;
    }
    env.runner
        .start(Cmd::new(IP).args([
            "link".to_owned(),
            "set".to_owned(),
            "dev".to_owned(),
            t.name.clone(),
            "mtu".to_owned(),
            mtu.to_string(),
        ]))
        .is_ok()
}

/// The tunnel's "no IPv6" route put in, or taken away.
///
/// Up without an IPv6 address from the server, devices' IPv6 is turned
/// away in the tunnel's table (`unreachable`, ahead of netifd's route into
/// the tunnel, which would send it to a server that drops it); up with
/// one, or down, that route goes.
pub fn no_ipv6(ev: &Event, table: u32) -> Cmd {
    let verb = if ev.action != "down" && ev.ipv6.is_none() {
        "replace"
    } else {
        "del"
    };
    Cmd::new(IP).args(vpn::no_ipv6_route(verb, table))
}

/// iproute2.
const IP: &str = "/sbin/ip";

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "tests"
)]
mod tests {
    use std::sync::Arc;

    use milkflint_sys::{FakeClock, FakeRunner, Root};

    use super::*;

    fn vars(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    const UP: &[(&str, &str)] = &[
        ("ACTION", "up"),
        ("INSTANCE", "ovpn_out2"),
        ("dev", "ovpn_out2"),
        ("ifconfig_local", "10.8.0.6"),
        ("ifconfig_ipv6_local", "fd00:0:0:0::6"),
        ("foreign_option_2", "dhcp-option DNS6 fd00::1"),
        ("foreign_option_1", "dhcp-option DNS 10.8.0.1"),
        ("foreign_option_10", "dhcp-option DOMAIN example.com"),
        ("foreign_option_3", "dhcp-option DNS 10.8.0.1"),
        ("foreign_option_4", "dhcp-option DNS not-an-ip"),
        ("dns_server_1_address_1", "10.8.0.2"),
        ("trusted_ip", "203.0.113.9"),
        ("trusted_port", "1194"),
    ];

    #[test]
    fn what_openvpn_says() {
        let ev = from_vars(&vars(UP)).unwrap();
        assert_eq!(ev.tunnel, "ovpn_out2");
        assert_eq!(ev.ipv4.as_deref(), Some("10.8.0.6"));
        assert_eq!(ev.ipv6.as_deref(), Some("fd00::6"));
        assert_eq!(ev.dns, ["10.8.0.1", "fd00::1", "10.8.0.2"]);
        assert_eq!(ev.domains, ["example.com"]);
        assert_eq!(ev.remote.as_deref(), Some("203.0.113.9"));
        // every way a server names its domains, each once, nothing that isn't a name
        let named = from_vars(&vars(&[
            ("ACTION", "up"),
            ("INSTANCE", "ovpn_out"),
            (
                "foreign_option_2",
                "dhcp-option DOMAIN-SEARCH lab.example.com",
            ),
            ("foreign_option_1", "dhcp-option DOMAIN corp.example.com"),
            ("foreign_option_3", "dhcp-option DOMAIN corp.example.com/#x"),
            ("dns_search_domain_1", "corp.example.com"),
            ("dns_search_domain_2", "vpn.example.net"),
        ]))
        .unwrap();
        assert_eq!(
            named.domains,
            ["corp.example.com", "lab.example.com", "vpn.example.net"]
        );
        // not ours
        assert!(from_vars(&vars(&[("ACTION", "up"), ("INSTANCE", "ovpn_in")])).is_none());
        assert!(from_vars(&vars(&[("ACTION", "ipchange"), ("INSTANCE", "ovpn_out")])).is_none());
        assert!(from_vars(&vars(&[("ACTION", "up"), ("INSTANCE", "../x")])).is_none());
        let bad = from_vars(&vars(&[
            ("ACTION", "up"),
            ("INSTANCE", "ovpn_out"),
            ("ifconfig_local", "1.2.3.4; reboot"),
            ("foreign_option_1", "dhcp-option DNS 1.1.1.1 extra"),
        ]))
        .unwrap();
        assert_eq!((bad.ipv4, bad.dns), (None, Vec::<String>::new()));
    }

    #[test]
    fn up_route_up_down() {
        let ev = from_vars(&vars(UP)).unwrap();
        let up = next_state(None, &ev, 100, Some(1440));
        assert_eq!(up["mtu_auto"], 1440);
        assert_eq!(up["since"], 100);
        assert_eq!(up["up"], true);
        let mut ru = ev.clone();
        ru.action = "route-up".into();
        assert_eq!(next_state(Some(&up), &ru, 105, None)["since"], 100);
        assert_eq!(next_state(None, &ru, 105, None)["since"], 105);
        let mut down = ev.clone();
        down.action = "down".into();
        let d = next_state(Some(&up), &down, 200, None);
        assert_eq!(
            d,
            json!({ "up": false, "since": 200, "ipv4": null, "ipv6": null,
                    "dns": ["10.8.0.1", "fd00::1", "10.8.0.2"], "domains": ["example.com"],
                    "remote": "203.0.113.9", "mtu_auto": 1440 })
        );
        // a fresh `up` starts the time again
        assert_eq!(next_state(Some(&up), &ev, 300, None)["since"], 300);
    }

    fn env(dir: &tempfile::TempDir, runner: FakeRunner) -> Env<FakeRunner> {
        Env {
            root: Root::at(dir.path()),
            runner: Arc::new(runner),
            clock: Arc::new(FakeClock::new(1_800_000_000)),
        }
    }

    #[tokio::test]
    async fn the_state_and_the_forwarder() {
        let dir = tempfile::tempdir().unwrap();
        let runner = FakeRunner::new();
        let e = env(&dir, runner.clone());
        std::fs::create_dir_all(e.root.path("/etc/config")).unwrap();
        let conf = |name: &str, text: &str| {
            std::fs::write(e.root.path(format!("/etc/config/{name}")), text).unwrap();
        };
        // an OpenVPN tunnel in slot 2, on, with devices marked for it
        conf(
            "network",
            "config interface 'ovpn_out2'\n\toption proto 'none'\n\
             config rule 'ovpn_out2_via'\n\toption mark '0x20000000/0xf0000000'\n",
        );
        conf(
            "openvpn",
            "config openvpn 'ovpn_out2'\n\toption enabled '1'\n",
        );
        conf(
            "firewall",
            "config rule 'ovpn_out2_mark_lan'\n\toption src 'lan'\n",
        );
        conf(
            "milkflint",
            "config vpn_tunnel 'ovpn_out2'\n\toption use_vpn_dns '1'\n",
        );
        let reloads = || {
            runner
                .seen()
                .iter()
                .filter(|c| c.display() == "/etc/init.d/milkflint-vpn reload")
                .count()
        };
        assert!(handle(&e, &vars(UP)).await);
        let st = e
            .root
            .read_json("/var/run/milkflint/ovpn-ovpn_out2.json")
            .unwrap();
        assert_eq!(st["ipv4"], "10.8.0.6");
        assert_eq!(reloads(), 1, "new DNS servers: reloaded");
        // the same servers again: nothing to do
        let mut ru = vars(UP);
        ru[0].1 = "route-up".into();
        assert!(handle(&e, &ru).await);
        assert_eq!(reloads(), 1);
        // another domain of the VPN's own: its forwarder lets that one's private addresses through too
        let mut more = vars(UP);
        more.push((
            "foreign_option_11".into(),
            "dhcp-option DOMAIN-SEARCH lab.example.com".into(),
        ));
        assert!(handle(&e, &more).await);
        assert_eq!(reloads(), 2, "a new domain: reloaded");
        assert!(handle(&e, &more).await);
        assert_eq!(reloads(), 2);
        // down keeps them
        ru[0].1 = "down".into();
        assert!(handle(&e, &ru).await);
        assert_eq!(reloads(), 2);
        // servers of its own: the pushed ones don't matter
        conf(
            "milkflint",
            "config vpn_tunnel 'ovpn_out2'\n\toption use_vpn_dns '1'\n\tlist dns '9.9.9.9'\n",
        );
        let other = vars(&[
            ("ACTION", "up"),
            ("INSTANCE", "ovpn_out2"),
            ("foreign_option_1", "dhcp-option DNS 10.9.9.9"),
        ]);
        assert!(handle(&e, &other).await);
        assert_eq!(reloads(), 3, "but this server names no domains: reloaded");
        // an IPv6 server of its own is asked once the tunnel has IPv6
        conf(
            "milkflint",
            "config vpn_tunnel 'ovpn_out2'\n\toption use_vpn_dns '1'\n\tlist dns '2001:db8::53'\n",
        );
        assert!(handle(&e, &other).await);
        assert_eq!(reloads(), 3, "no IPv6 yet: no forwarder either way");
        assert!(handle(&e, &vars(UP)).await);
        assert_eq!(reloads(), 4, "IPv6 now: the forwarder asks it");
        assert!(!handle(&e, &vars(&[("ACTION", "up"), ("INSTANCE", "ovpn_in")])).await);
    }

    #[tokio::test]
    async fn the_first_connection_ends_the_kill_switchs_wait_for_dns() {
        let dir = tempfile::tempdir().unwrap();
        let runner = FakeRunner::new();
        let e = env(&dir, runner.clone());
        std::fs::create_dir_all(e.root.path("/etc/config")).unwrap();
        let conf = |name: &str, text: &str| {
            std::fs::write(e.root.path(format!("/etc/config/{name}")), text).unwrap();
        };
        // an OpenVPN tunnel with the kill switch, its DNS from its server
        conf(
            "network",
            "config interface 'ovpn_out'\n\toption proto 'none'\n\
             config rule 'ovpn_out_via'\n\toption mark '0x10000000/0xf0000000'\n\
             config rule 'ovpn_out_kill'\n\toption mark '0x10000000/0xf0000000'\n\toption action 'unreachable'\n",
        );
        conf(
            "openvpn",
            "config openvpn 'ovpn_out'\n\toption enabled '1'\n",
        );
        conf(
            "firewall",
            "config rule 'ovpn_out_mark_lan'\n\toption src 'lan'\n",
        );
        conf(
            "milkflint",
            "config vpn_tunnel 'ovpn_out'\n\toption use_vpn_dns '1'\n",
        );
        let reloads = || {
            runner
                .seen()
                .iter()
                .filter(|c| c.display() == "/etc/init.d/milkflint-vpn reload")
                .count()
        };
        // a server that sends no DNS: the forwarder that refused while it connected goes
        // (the router's DNS answers from here, as the page says)
        assert!(
            handle(
                &e,
                &vars(&[
                    ("ACTION", "up"),
                    ("INSTANCE", "ovpn_out"),
                    ("ifconfig_local", "10.8.0.6")
                ])
            )
            .await
        );
        assert_eq!(reloads(), 1);
        // nothing more to change on its route-up
        assert!(
            handle(
                &e,
                &vars(&[
                    ("ACTION", "route-up"),
                    ("INSTANCE", "ovpn_out"),
                    ("ifconfig_local", "10.8.0.6")
                ])
            )
            .await
        );
        assert_eq!(reloads(), 1);
    }

    #[tokio::test]
    async fn a_server_without_ipv6_has_it_turned_away() {
        let dir = tempfile::tempdir().unwrap();
        let runner = FakeRunner::new();
        let e = env(&dir, runner.clone());
        std::fs::create_dir_all(e.root.path("/etc/config")).unwrap();
        // slot 2: table 2101
        std::fs::write(
            e.root.path("/etc/config/network"),
            "config interface 'ovpn_out2'\n\toption proto 'none'\n\
             config rule 'ovpn_out2_via'\n\toption mark '0x20000000/0xf0000000'\n",
        )
        .unwrap();
        std::fs::write(
            e.root.path("/etc/config/openvpn"),
            "config openvpn 'ovpn_out2'\n\toption enabled '1'\n",
        )
        .unwrap();
        let seen = |n: usize| runner.seen().get(n).map(Cmd::display);
        let up4 = vars(&[
            ("ACTION", "up"),
            ("INSTANCE", "ovpn_out2"),
            ("ifconfig_local", "10.8.0.6"),
        ]);
        assert!(handle(&e, &up4).await);
        assert_eq!(
            seen(0).as_deref(),
            Some("/sbin/ip -6 route replace unreachable default table 2101 metric 1")
        );
        // with an IPv6 address it goes through the tunnel
        let mut up6 = up4.clone();
        up6.push(("ifconfig_ipv6_local".into(), "fd00::6".into()));
        assert!(handle(&e, &up6).await);
        assert_eq!(
            seen(1).as_deref(),
            Some("/sbin/ip -6 route del unreachable default table 2101 metric 1")
        );
        // and down takes it away
        let mut down = up4;
        down[0].1 = "down".into();
        assert!(handle(&e, &down).await);
        assert_eq!(
            seen(2).as_deref(),
            Some("/sbin/ip -6 route del unreachable default table 2101 metric 1")
        );
    }

    #[test]
    fn what_fits_on_the_line() {
        // PPPoE (1492) to an IPv4 server over UDP, at the provider's tun-mtu 1500
        assert_eq!(fitting_mtu(1492, false, false, Some(1500)), 1440);
        // to an IPv6 one
        assert_eq!(fitting_mtu(1492, true, false, Some(1500)), 1420);
        // plain Ethernet
        assert_eq!(fitting_mtu(1500, false, false, None), 1448);
        // over TCP
        assert_eq!(fitting_mtu(1492, false, true, Some(1500)), 1414);
        // the provider asked for less: theirs
        assert_eq!(fitting_mtu(1500, false, false, Some(1400)), 1400);
        // never below what IPv6 needs, never above what devices send
        assert_eq!(fitting_mtu(1300, true, true, None), MIN_MTU);
        assert_eq!(fitting_mtu(9000, false, false, None), MAX_MTU);
        assert_eq!(fitting_mtu(0, false, false, Some(0)), MIN_MTU);
    }

    #[test]
    fn the_way_to_the_server() {
        assert_eq!(
            route_of(
                "203.0.113.9 via 192.0.2.1 dev pppoe-wan src 198.51.100.7 uid 0 \n    cache \n"
            ),
            (Some("pppoe-wan"), None)
        );
        assert_eq!(
            route_of(
                "203.0.113.9 dev eth1 src 198.51.100.7 uid 0 \n    cache expires 590sec mtu 1400 \n"
            ),
            (Some("eth1"), Some(1400))
        );
        assert_eq!(
            route_of(
                "2001:db8::1 from :: via fe80::1 dev wan proto static src 2001:db8::2 metric 512 mtu lock 1480 pref medium\n"
            ),
            (Some("wan"), Some(1480))
        );
        // nothing usable
        assert_eq!(
            route_of("RTNETLINK answers: Network is unreachable"),
            (None, None)
        );
        assert_eq!(route_of("1.2.3.4 dev ../x mtu big"), (None, None));
    }

    /// An OpenVPN tunnel in slot 2, on, its line (pppoe-wan, 1492), and its
    /// device at `device`: the kernel's (offload) or OpenVPN's own tun.
    fn mtu_router(
        dir: &tempfile::TempDir,
        set: Option<&str>,
        device: &str,
        offload: bool,
    ) -> Env<FakeRunner> {
        let route = Output::ok(
            "203.0.113.9 via 192.0.2.1 dev pppoe-wan src 198.51.100.7 uid 0 \n    cache \n",
        );
        let e = env(
            dir,
            FakeRunner::new().answer("/sbin/ip route get 203.0.113.9", route),
        );
        write_mtu_config(&e, set);
        for (path, text) in [
            ("/sys/class/net/pppoe-wan/mtu", "1492\n".to_owned()),
            ("/sys/class/net/ovpn_out2/mtu", format!("{device}\n")),
            (
                "/sys/class/net/ovpn_out2/uevent",
                if offload {
                    "DEVTYPE=ovpn\nINTERFACE=ovpn_out2\n"
                } else {
                    "INTERFACE=ovpn_out2\n"
                }
                .to_owned(),
            ),
        ] {
            let p = e.root.path(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        e
    }

    /// The tunnel's configs, with an MTU set on the page or none.
    fn write_mtu_config(e: &Env<FakeRunner>, set: Option<&str>) {
        for (path, text) in [
            (
                "/etc/config/network",
                "config interface 'ovpn_out2'\n\toption proto 'none'\n\
              config rule 'ovpn_out2_via'\n\toption mark '0x20000000/0xf0000000'\n"
                    .to_owned(),
            ),
            (
                "/etc/config/openvpn",
                "config openvpn 'ovpn_out2'\n\toption enabled '1'\n".to_owned(),
            ),
            (
                "/etc/config/milkflint",
                format!(
                    "config vpn_tunnel 'ovpn_out2'\n\toption use_vpn_dns '0'\n{}",
                    set.map_or_else(String::new, |m| format!("\toption mtu '{m}'\n"))
                ),
            ),
        ] {
            let p = e.root.path(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
    }

    fn mtu_set(e: &Env<FakeRunner>) -> Vec<String> {
        e.runner
            .seen()
            .iter()
            .map(Cmd::display)
            .filter(|c| c.starts_with("/sbin/ip link set"))
            .collect()
    }

    fn mtu_auto(e: &Env<FakeRunner>) -> Value {
        e.root
            .read_json("/var/run/milkflint/ovpn-ovpn_out2.json")
            .unwrap()["mtu_auto"]
            .clone()
    }

    const UP_V4: &[(&str, &str)] = &[
        ("ACTION", "up"),
        ("INSTANCE", "ovpn_out2"),
        ("ifconfig_local", "10.8.0.6"),
        ("trusted_ip", "203.0.113.9"),
        ("proto_1", "udp"),
        ("tun_mtu", "1500"),
    ];

    #[tokio::test]
    async fn an_offloaded_device_gets_what_fits_on_the_line() {
        // OpenVPN made it at the provider's 1500: what fits on PPPoE to an IPv4 server
        let dir = tempfile::tempdir().unwrap();
        let e = mtu_router(&dir, None, "1500", true);
        assert!(handle(&e, &vars(UP_V4)).await);
        assert_eq!(mtu_set(&e), ["/sbin/ip link set dev ovpn_out2 mtu 1440"]);
        assert_eq!(mtu_auto(&e), 1440);

        // one set on the page wins; the automatic one is kept for when it's cleared
        let dir = tempfile::tempdir().unwrap();
        let e = mtu_router(&dir, Some("1400"), "1500", true);
        assert!(handle(&e, &vars(UP_V4)).await);
        assert_eq!(mtu_set(&e), ["/sbin/ip link set dev ovpn_out2 mtu 1400"]);
        assert_eq!(mtu_auto(&e), 1440);

        // already right (a route-up after the up): nothing to do
        let dir = tempfile::tempdir().unwrap();
        let e = mtu_router(&dir, None, "1440", true);
        let mut ru = vars(UP_V4);
        ru[0].1 = "route-up".into();
        assert!(handle(&e, &ru).await);
        assert_eq!(mtu_set(&e), Vec::<String>::new());

        // down: left as it is, the automatic one kept
        let mut down = vars(UP_V4);
        down[0].1 = "down".into();
        assert!(handle(&e, &down).await);
        assert_eq!(mtu_set(&e), Vec::<String>::new());
        assert_eq!(mtu_auto(&e), 1440);

        // one out of range on the page counts as unset
        let dir = tempfile::tempdir().unwrap();
        let e = mtu_router(&dir, Some("9000"), "1500", true);
        assert!(handle(&e, &vars(UP_V4)).await);
        assert_eq!(mtu_set(&e), ["/sbin/ip link set dev ovpn_out2 mtu 1440"]);

        // no server address, or no answer from ip: left as OpenVPN made it
        let dir = tempfile::tempdir().unwrap();
        let e = mtu_router(&dir, None, "1500", true);
        let no_server: Vec<(&str, &str)> = UP_V4
            .iter()
            .copied()
            .filter(|(k, _)| *k != "trusted_ip")
            .collect();
        assert!(handle(&e, &vars(&no_server)).await);
        assert_eq!(mtu_set(&e), Vec::<String>::new());
        assert_eq!(mtu_auto(&e), Value::Null);
        let e = env(&dir, FakeRunner::new());
        assert!(handle(&e, &vars(UP_V4)).await);
        assert_eq!(mtu_set(&e), Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_tunnel_openvpn_carries_keeps_its_own() {
        // its mssfix works: OpenVPN's tun-mtu is its automatic one, the route isn't asked
        let dir = tempfile::tempdir().unwrap();
        let e = mtu_router(&dir, None, "1500", false);
        assert!(handle(&e, &vars(UP_V4)).await);
        assert_eq!(mtu_set(&e), Vec::<String>::new());
        assert_eq!(mtu_auto(&e), 1500);
        assert!(
            !e.runner
                .seen()
                .iter()
                .any(|c| c.display().starts_with("/sbin/ip route get"))
        );
        // one set on the page still goes to it
        let dir = tempfile::tempdir().unwrap();
        let e = mtu_router(&dir, Some("1400"), "1500", false);
        assert!(handle(&e, &vars(UP_V4)).await);
        assert_eq!(mtu_set(&e), ["/sbin/ip link set dev ovpn_out2 mtu 1400"]);
    }

    #[tokio::test]
    async fn a_change_on_the_page_reaches_a_tunnel_thats_up() {
        // connected (automatic 1440), then 1400 set on the page: ovpn-sync's keep_mtu
        let dir = tempfile::tempdir().unwrap();
        let e = mtu_router(&dir, None, "1500", true);
        assert!(handle(&e, &vars(UP_V4)).await);
        std::fs::write(e.root.path("/sys/class/net/ovpn_out2/mtu"), "1440\n").unwrap();
        write_mtu_config(&e, Some("1400"));
        let cfg = vpn::Configs::load(&e.root);
        let t = cfg.tunnel("ovpn_out2").unwrap();
        assert!(keep_mtu(&e, &cfg, &t));
        assert_eq!(
            mtu_set(&e).last().map(String::as_str),
            Some("/sbin/ip link set dev ovpn_out2 mtu 1400")
        );
        // cleared again: back to the automatic one
        std::fs::write(e.root.path("/sys/class/net/ovpn_out2/mtu"), "1400\n").unwrap();
        write_mtu_config(&e, None);
        let cfg = vpn::Configs::load(&e.root);
        assert!(keep_mtu(&e, &cfg, &t));
        assert_eq!(
            mtu_set(&e).last().map(String::as_str),
            Some("/sbin/ip link set dev ovpn_out2 mtu 1440")
        );
        // as it should be, or no device: nothing
        std::fs::write(e.root.path("/sys/class/net/ovpn_out2/mtu"), "1440\n").unwrap();
        assert!(!keep_mtu(&e, &cfg, &t));
        std::fs::remove_file(e.root.path("/sys/class/net/ovpn_out2/mtu")).unwrap();
        assert!(!keep_mtu(&e, &cfg, &t));
    }
}
