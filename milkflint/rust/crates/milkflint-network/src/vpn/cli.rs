//! The feature's tools, as `/etc/init.d/milkflint-vpn`, its hotplug script
//! and the watchers' own command lines ran the ucode:
//!
//! ```text
//! vpn-dns tunnels              the tunnels whose forwarder runs, one a line
//! vpn-dns args [tunnel]        its forwarder's dnsmasq arguments for its
//!                              mode, one a line (none: it doesn't run;
//!                              wg_out without a tunnel)
//! vpn-dns nft                  the forwarders' table loaded, or taken away
//! vpn-dns hotplug              ... only while a forwarder runs
//! vpn-dns addresses [tunnel]   the addresses a change cuts the connections
//!                              of (every tunnel's without one)
//! vpn-direct                   the sites that go direct kept in step
//! vpn-watch probe [tunnel] [s] one probe through the tunnel (wg_out without
//!                              one), as JSON
//! vpn-watch wanted             the tunnels to watch, one a line (exit 1 for
//!                              none, 3 when one of the settings can't be
//!                              read: there may be more)
//! vpn-watch tidy [all]         the down tables and state files of tunnels
//!                              not watched go
//! ```
//!
//! `vpn-direct` takes a test's own settings from `VPN_DIRECT_CONF` (a
//! folder whose `etc/config` has the configs), `VPN_DIRECT_LIST`,
//! `VPN_DIRECT_TABLE`, `VPN_DIRECT_DNSMASQ`, `VPN_DIRECT_INIT`,
//! `VPN_DIRECT_FORWARDER` and `VPN_DIRECT_PORT`.

use std::ffi::OsString;
use std::io::Write;

use milkflint_sys::vpn::{CONFIGS, IFACE, Kind, Tunnel, is_tunnel_name};
use milkflint_sys::{Root, Runner, block_on, uci};
use milkflint_ubus::Bus;

use super::direct::{self, Options};
use super::dns;
use super::model;
use super::service::{self, Env};
use super::watch::{self, TunnelProbe};
use crate::with_bus;

const USAGE_DNS: &str =
    "usage: vpn-dns tunnels | args [tunnel] | nft | hotplug | addresses [tunnel]\n";
const USAGE_WATCH: &str =
    "usage: vpn-watch run <tunnel> | probe [tunnel] [server] | wanted | tidy [all]\n";

fn say(out: &mut impl Write, text: &str) {
    out.write_all(text.as_bytes()).unwrap_or(());
}

/// The argument at `i` as text, when there is one.
fn arg(args: &[OsString], i: usize) -> Option<String> {
    args.get(i).map(|a| a.to_string_lossy().into_owned())
}

/// The tunnel a command names (`wg_out` when it names none), as its
/// configs have it; `None` for a name that isn't a tunnel's or one they
/// don't have.
fn named_tunnel(cfg: &dns::Configs, name: Option<&str>) -> Option<Tunnel> {
    let name = name.unwrap_or(IFACE);
    if !is_tunnel_name(name) {
        return None;
    }
    cfg.tunnel(name)
}

/// `vpn-dns`.
pub fn vpn_dns_main(args: &[OsString], out: &mut impl Write, err: &mut impl Write) -> u8 {
    with_bus(async |bus| vpn_dns(&Env::system(), bus, args, out, err).await).unwrap_or(1)
}

async fn vpn_dns<R: Runner>(
    env: &Env<R>,
    bus: &Bus,
    args: &[OsString],
    out: &mut impl Write,
    err: &mut impl Write,
) -> u8 {
    let cfg = env.configs();
    match arg(args, 0).as_deref() {
        Some("tunnels") => {
            for (t, _) in service::forwarders(env, &cfg) {
                say(out, &format!("{}\n", t.name));
            }
        }
        Some("args") => {
            let named = named_tunnel(&cfg, arg(args, 1).as_deref());
            let started = named.and_then(|t| {
                let mode = service::forwarder_mode(env, &cfg, &t);
                dns::dnsmasq_args(&cfg, &t, mode)
            });
            if let Some(a) = started {
                say(out, &format!("{}\n", a.join("\n")));
            }
        }
        Some("nft") => {
            let _ = service::apply_nft(env, bus, &cfg, true).await;
        }
        // the addresses whose connections a change cuts, one a line
        // (router-side test)
        Some("addresses") => {
            let named = arg(args, 1).map(|n| named_tunnel(&cfg, Some(&n)));
            // a name that is no tunnel's has none; no name is every tunnel
            if named != Some(None) {
                let t = named.flatten();
                let a = service::vpn_device_addresses(env, bus, &cfg, t.as_ref()).await;
                say(out, &format!("{}\n", a.join("\n")));
            }
        }
        Some("hotplug") => {
            if service::any_forwarder_running(bus).await {
                let _ = service::apply_nft(env, bus, &cfg, true).await;
            }
        }
        _ => {
            say(err, USAGE_DNS);
            return 2;
        }
    }
    0
}

/// `vpn-direct`'s settings: the router's, or a test's from the environment
/// (`var`).
fn direct_options(var: impl Fn(&str) -> Option<String>) -> Options {
    let set = |k: &str| var(k).filter(|v| !v.is_empty());
    let d = Options::default();
    Options {
        conf: set("VPN_DIRECT_CONF").map(Root::at),
        list: set("VPN_DIRECT_LIST").unwrap_or(d.list),
        servers: set("VPN_DIRECT_SERVERS").unwrap_or(d.servers),
        table: set("VPN_DIRECT_TABLE").unwrap_or(d.table),
        dnsmasq: set("VPN_DIRECT_DNSMASQ").unwrap_or(d.dnsmasq),
        init: set("VPN_DIRECT_INIT").unwrap_or(d.init),
        forwarder: set("VPN_DIRECT_FORWARDER").unwrap_or(d.forwarder),
        port: set("VPN_DIRECT_PORT")
            .and_then(|p| p.parse().ok())
            .unwrap_or(d.port),
    }
}

/// `vpn-direct`.
pub fn vpn_direct_main() -> u8 {
    let o = direct_options(|k| std::env::var(k).ok());
    let done = with_bus(async |bus| direct::sync(&Env::system(), bus, &o).await);
    u8::from(done.is_none())
}

/// `vpn-watch probe [tunnel] [server]`, `vpn-watch wanted` and `vpn-watch
/// tidy [all]` (the loop itself, `vpn-watch run <tunnel>`, is a daemon).
pub fn vpn_watch_main(args: &[OsString], out: &mut impl Write, err: &mut impl Write) -> u8 {
    with_bus(async |bus| vpn_watch(&Env::system(), bus, args, out, err).await).unwrap_or(1)
}

async fn vpn_watch<R: Runner>(
    env: &Env<R>,
    bus: &Bus,
    args: &[OsString],
    out: &mut impl Write,
    err: &mut impl Write,
) -> u8 {
    match arg(args, 0).as_deref() {
        Some("wanted") => {
            let unreadable = uci::unreadable(&env.root, &CONFIGS).is_some();
            let wanted = env.configs().wanted_tunnels();
            for t in &wanted {
                say(out, &format!("{}\n", t.name));
            }
            if unreadable {
                3
            } else {
                u8::from(wanted.is_empty())
            }
        }
        Some("tidy") => {
            let all = arg(args, 1).as_deref() == Some("all");
            let _ = watch::tidy(env, all).await;
            0
        }
        Some("probe") => {
            // a tunnel's name first, if given; then the server
            let (name, server) = match arg(args, 1) {
                Some(n) if is_tunnel_name(&n) => (Some(n), arg(args, 2)),
                other => (None, other),
            };
            let Some(tun) = named_tunnel(&env.configs(), name.as_deref()) else {
                say(err, "vpn-watch: no such VPN client tunnel\n");
                return 1;
            };
            say(
                out,
                &watch::probe_once(env, bus, TunnelProbe, tun, server).await,
            );
            0
        }
        _ => {
            say(err, USAGE_WATCH);
            2
        }
    }
}

/// The watcher daemon's tunnel from its arguments: `run <tunnel>`, or
/// none at all (`wg_out`, as the init from before there were several
/// started it); `None` for anything else.
pub fn watch_daemon_tunnel(args: &[OsString]) -> Option<String> {
    match (arg(args, 0).as_deref(), arg(args, 1), args.len()) {
        (None, _, 0) => Some(IFACE.to_owned()),
        (Some("run"), Some(n), 2) if is_tunnel_name(&n) => Some(n),
        _ => None,
    }
}

/// `milkflintd dev-vpn-tables <dir>` and `dev-vpn-probe <server> <port>`.
pub fn dev_main(cmd: &str, args: &[OsString]) -> u8 {
    let a: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    match (cmd, a.as_slice()) {
        ("dev-vpn-tables", [dir]) => dev_tables(dir),
        ("dev-vpn-probe", [server, port]) => dev_probe(server, port),
        _ => 2,
    }
}

/// A dev check (test fixture): the tables for `nft -c`.
///
/// `wg_out`'s down tables (kill switch off, on, and on with no
/// interfaces), a second tunnel's (`ovpn_out2` in slot 3, kill switch on)
/// and the forwarders' table for both, as the ucode's fixtures made them,
/// written to `<dir>/vpn-watch-{off,on,none,two,dns}.nft` for `nft -c`.
pub fn dev_tables(dir: &str) -> u8 {
    let s = |v: &[&str]| -> Vec<serde_json::Value> {
        v.iter()
            .map(|d| serde_json::Value::String((*d).to_owned()))
            .collect()
    };
    let wg = Tunnel::legacy();
    let two = Tunnel {
        name: "ovpn_out2".to_owned(),
        kind: Kind::OpenVpn,
        slot: 3,
    };
    let tables = [
        (
            "off",
            model::down_ruleset(&wg, false, &s(&["br-lan", "br-guest"]), 0),
        ),
        ("on", model::down_ruleset(&wg, true, &s(&["br-lan"]), 2)),
        ("none", model::down_ruleset(&wg, true, &[], 0)),
        ("two", model::down_ruleset(&two, true, &s(&["br-lan"]), 0)),
        ("dns", dns::ruleset(&[wg, two], &s(&["br-lan"]), &[])),
    ];
    let root = Root::system();
    for (name, text) in tables {
        if root
            .write_atomic(
                format!("{dir}/vpn-watch-{name}.nft"),
                text.as_bytes(),
                0o644,
            )
            .is_err()
        {
            return 1;
        }
    }
    0
}

/// A dev check (test fixture): the probe's query sent
/// to `server` `port` plainly (no mark, no device); exit 0 when it's
/// answered as the probe would count it.
pub fn dev_probe(server: &str, port: &str) -> u8 {
    let Ok(port) = port.parse::<u16>() else {
        return 2;
    };
    let answered = block_on(watch::plain_probe(server, port, 0x4d46));
    u8::from(answered != Some(true))
}

#[cfg(test)]
#[allow(
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "tests"
)]
mod tests;
