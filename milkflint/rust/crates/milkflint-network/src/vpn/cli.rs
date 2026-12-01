//! The feature's tools, as `/etc/init.d/milkflint-vpn`, its hotplug script
//! and the watcher's own command line ran the ucode:
//!
//! ```text
//! vpn-dns args         the forwarder's dnsmasq arguments for its mode, one
//!                      a line (none: it doesn't run)
//! vpn-dns nft          its table loaded for its mode, or taken away
//! vpn-dns hotplug      ... only while the forwarder runs with Use VPN's DNS
//! vpn-dns addresses    the addresses a change cuts the connections of
//! vpn-direct           the sites that go direct kept in step
//! vpn-watch probe [s]  one probe through the tunnel, as JSON
//! vpn-watch wanted     exit 0 when the watcher should run, else 1
//! ```
//!
//! `vpn-direct` takes a test's own settings from `VPN_DIRECT_CONF` (a
//! folder whose `etc/config` has the configs), `VPN_DIRECT_LIST`,
//! `VPN_DIRECT_TABLE`, `VPN_DIRECT_DNSMASQ`, `VPN_DIRECT_INIT`,
//! `VPN_DIRECT_FORWARDER` and `VPN_DIRECT_PORT`.

use std::ffi::OsString;
use std::future::Future;
use std::io::Write;

use milkflint_sys::Root;
use milkflint_ubus::Bus;

use super::direct::{self, Options};
use super::dns;
use super::model;
use super::service::{self, Env, PASSWD};
use super::watch::{self, TunnelProbe};

const USAGE_DNS: &str = "usage: vpn-dns args | nft | hotplug | addresses\n";
const USAGE_WATCH: &str = "usage: vpn-watch [probe [server] | wanted]\n";

/// Runs `work` on a small runtime with a ubus connection.
fn with_bus<F, Fut>(work: F) -> Option<u8>
where
    F: FnOnce(Bus) -> Fut,
    Fut: Future<Output = u8>,
{
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    Some(rt.block_on(async move {
        let bus = Bus::start(Vec::new());
        let code = work(bus.clone()).await;
        bus.stop();
        code
    }))
}

fn say(out: &mut impl Write, text: &str) {
    out.write_all(text.as_bytes()).unwrap_or(());
}

/// `vpn-dns`.
pub fn vpn_dns_main(args: &[OsString], out: &mut impl Write, err: &mut impl Write) -> u8 {
    let env = Env::system();
    match args.first().map(|a| a.to_string_lossy()).as_deref() {
        Some("args") => {
            let cfg = env.configs();
            let mode = service::forwarder_mode(&env, &cfg);
            if let Some(a) = dns::dnsmasq_args(&cfg, mode) {
                say(out, &format!("{}\n", a.join("\n")));
            }
            0
        }
        Some("nft") => with_bus(|bus| async move {
            let cfg = env.configs();
            let _ = service::apply_nft(&env, &bus, &cfg, true).await;
            0
        })
        .unwrap_or(1),
        // the addresses whose connections a change cuts, one a line
        // (router-side test)
        Some("addresses") => with_bus(|bus| async move {
            let cfg = env.configs();
            let a = service::vpn_device_addresses(&env, &bus, &cfg).await;
            say(out, &format!("{}\n", a.join("\n")));
            0
        })
        .unwrap_or(1),
        Some("hotplug") => with_bus(|bus| async move {
            let cfg = env.configs();
            if service::forwarder_running(&bus).await && cfg.servers().is_some() {
                let _ = service::apply_nft(&env, &bus, &cfg, true).await;
            }
            0
        })
        .unwrap_or(1),
        _ => {
            say(err, USAGE_DNS);
            2
        }
    }
}

/// `vpn-direct`'s settings: the router's, or a test's from the environment.
fn direct_options() -> Options {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let d = Options::default();
    Options {
        conf: var("VPN_DIRECT_CONF").map(Root::at),
        list: var("VPN_DIRECT_LIST").unwrap_or(d.list),
        table: var("VPN_DIRECT_TABLE").unwrap_or(d.table),
        dnsmasq: var("VPN_DIRECT_DNSMASQ").unwrap_or(d.dnsmasq),
        init: var("VPN_DIRECT_INIT").unwrap_or(d.init),
        forwarder: var("VPN_DIRECT_FORWARDER").unwrap_or(d.forwarder),
        port: var("VPN_DIRECT_PORT")
            .and_then(|p| p.parse().ok())
            .unwrap_or(d.port),
    }
}

/// `vpn-direct`.
pub fn vpn_direct_main() -> u8 {
    let o = direct_options();
    with_bus(|bus| async move {
        let env = Env::system();
        let _ = direct::sync(&env, &bus, &o).await;
        0
    })
    .unwrap_or(1)
}

/// `vpn-watch probe [server]` and `vpn-watch wanted` (the loop itself is a
/// daemon).
pub fn vpn_watch_main(args: &[OsString], out: &mut impl Write, err: &mut impl Write) -> u8 {
    let env = Env::system();
    match args.first().map(|a| a.to_string_lossy()).as_deref() {
        Some("wanted") => u8::from(!env.configs().wanted()),
        Some("probe") => {
            let server = args.get(1).map(|s| s.to_string_lossy().into_owned());
            let Some(text) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .ok()
                .map(|rt| {
                    rt.block_on(async move {
                        let bus = Bus::start(Vec::new());
                        let t = watch::probe_once(&env, &bus, TunnelProbe, server).await;
                        bus.stop();
                        t
                    })
                })
            else {
                return 1;
            };
            say(out, &text);
            0
        }
        _ => {
            say(err, USAGE_WATCH);
            2
        }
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
/// The down tables (kill switch off, on, and on with no interfaces) and the forwarder's
/// table in refuse mode, as the ucode's fixtures made them, written to
/// `<dir>/vpn-watch-{off,on,none,dns}.nft` for `nft -c`.
pub fn dev_tables(dir: &str) -> u8 {
    let s = |v: &[&str]| -> Vec<serde_json::Value> {
        v.iter()
            .map(|d| serde_json::Value::String((*d).to_owned()))
            .collect()
    };
    let tables = [
        (
            "off",
            model::down_ruleset(false, &s(&["br-lan", "br-guest"]), 0),
        ),
        ("on", model::down_ruleset(true, &s(&["br-lan"]), 2)),
        ("none", model::down_ruleset(true, &[], 0)),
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
    let passwd = root.read(PASSWD).ok().flatten().unwrap_or_default();
    if let Some(uid) = dns::vpn_uid(&passwd) {
        let text = dns::ruleset(&uid, &[], &[]);
        if root
            .write_atomic(format!("{dir}/vpn-watch-dns.nft"), text.as_bytes(), 0o644)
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
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 1;
    };
    u8::from(!rt.block_on(watch::plain_probe(server, port, 0x4d46)))
}
