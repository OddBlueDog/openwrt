//! `vpn-direct`: the VPN client tunnels' sites that go direct (one list for
//! every tunnel), kept in step.
//!
//! From `bin/vpn-direct.uc`. `/etc/init.d/milkflint-vpn` runs it at
//! every start and reload, and its reload triggers include dhcp, where the
//! list lives (`dhcp.wg_out_direct`), so a save on the VPN page, in LuCI or
//! by uci all come here. fw4's sets `wg_out_direct4` and `6` have no
//! timeout, so an address only leaves them by a flush; and the router's
//! DNS puts one in only from an answer it gets, never from its cache.
//!
//! Against the copy of the list it keeps in [`LIST`] ([`plan`]):
//!
//! - a name gone from the list, or the list gone: in this order, so no
//!   lookup puts a removed site's address back: the router's DNS reloaded
//!   and answering again; both sets flushed; SIGHUP to the router's DNS
//!   and to the tunnels' forwarders (their caches go, so the sites still
//!   listed are asked afresh and their addresses go back in the sets);
//! - no copy yet (the first run since boot), or a tunnel in use with both
//!   sets empty: the sets made if fw4 hasn't yet, and the SIGHUP;
//! - a name added needs nothing.
//!
//! Every run also keeps the tunnels' forwarders' servers file
//! ([`DIRECT_SERVERS`]) as the list is: the init script names it as each
//! forwarder's file, so procd starts them again when it changed.
//!
//! The copy is written last, so a run cut short is done again at the next.
//! A signal only goes to a dnsmasq that has its handler: the router's
//! answers on its port first, each forwarder's `SigCgt` says so.

use std::future::Future;
use std::net::SocketAddr;
use std::time::Duration;

use milkflint_core::uc::{self, truthy};
use milkflint_sys::uci::values;
use milkflint_sys::{Cmd, Root, Runner};
use milkflint_ubus::Bus;
use serde_json::{Value, json};

use super::dns::{Configs, DIRECT_SERVERS, direct_servers_text};
use super::service::{self, Env};
use super::watch::asks;

/// The copy of the list.
pub const LIST: &str = "/var/run/milkflint/vpn-direct.list";
/// fw4's sets.
pub const SETS: [&str; 2] = ["wg_out_direct4", "wg_out_direct6"];
/// A CHAOS TXT query for `version.bind`, which dnsmasq answers itself.
const QUERY: &[u8] =
    b"\x4d\x46\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00\x07version\x04bind\x00\x00\x10\x00\x03";

/// What a run does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DirectPlan {
    /// The router's DNS reloaded.
    pub reload: bool,
    /// Both sets flushed.
    pub flush: bool,
    /// SIGHUP to the router's DNS and the forwarders.
    pub hup: bool,
}

/// What a run does, from the copy (`was`: its names, `None` with no copy),
/// the list now, whether a tunnel is in use, and `empty`: whether both
/// sets are empty, asked only when it matters.
pub async fn plan<F, Fut>(
    was: Option<&[String]>,
    now: &[String],
    in_use: bool,
    empty: F,
) -> DirectPlan
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = bool>,
{
    if let Some(w) = was
        && w.iter().any(|d| !now.contains(d))
    {
        return DirectPlan {
            reload: true,
            flush: true,
            hup: true,
        };
    }
    let hup = !now.is_empty() && (was.is_none() || (in_use && empty().await));
    DirectPlan {
        reload: false,
        flush: false,
        hup,
    }
}

/// The copy: the names one a line, then the ones left out as not host
/// names, each after a `#`, so a change to either is logged once.
pub fn copy_text(now: &[String], skipped: &[String]) -> String {
    let mut t = String::new();
    for d in now {
        t.push_str(d);
        t.push('\n');
    }
    for d in skipped {
        t.push('#');
        t.push_str(d);
        t.push('\n');
    }
    t
}

/// The copy's names.
pub fn copy_names(text: &str) -> Vec<String> {
    text.split('\n')
        .filter(|d| !d.is_empty() && !d.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

/// A run's settings: the router's, or a test's own config, copy, table,
/// init script, services and port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// Where the configs are read (`<it>/etc/config`).
    pub conf: Option<Root>,
    /// The copy.
    pub list: String,
    /// The forwarders' servers file.
    pub servers: String,
    /// The sets' table (`family name`).
    pub table: String,
    /// The router's DNS's procd service.
    pub dnsmasq: String,
    /// Its init script.
    pub init: String,
    /// The forwarders' procd service (its instances `dns_<tunnel>`, or
    /// `dns`).
    pub forwarder: String,
    /// The router's DNS's port.
    pub port: u16,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            conf: None,
            list: LIST.to_owned(),
            servers: DIRECT_SERVERS.to_owned(),
            table: "inet fw4".to_owned(),
            dnsmasq: "dnsmasq".to_owned(),
            init: "/etc/init.d/dnsmasq".to_owned(),
            forwarder: "milkflint-vpn".to_owned(),
            port: 53,
        }
    }
}

/// What a run did: its plan, the names gone and the ones left out.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Done {
    /// Its plan.
    pub plan: DirectPlan,
    /// The names taken off the list.
    pub gone: Vec<String>,
    /// The names left out as not host names.
    pub skipped: Vec<String>,
}

/// Whether a set has no element (`nft list set`; one that can't be listed
/// counts as empty).
async fn set_empty<R: Runner>(env: &Env<R>, table: &str, set: &str) -> bool {
    let mut cmd = Cmd::new(service::NFT).args(["list", "set"]);
    cmd = cmd.args(table.split(' ').filter(|w| !w.is_empty()));
    let out = env.output(cmd.arg(set)).await;
    !out.contains("elements = ")
}

/// Empties a set, and whether it's empty now: one that isn't there is (fw4,
/// reloaded since the last site was taken off, makes none).
async fn flushed<R: Runner>(env: &Env<R>, table: &str, set: &str) -> bool {
    let cmd = Cmd::new(service::NFT)
        .args(["flush", "set"])
        .args(table.split_ascii_whitespace())
        .arg(set);
    env.run(cmd)
        .await
        .is_some_and(|o| o.success() || o.stderr_text().contains("No such file or directory"))
}

/// Makes the sets that aren't there yet, as fw4 will: it's reloaded after
/// this service, and an address the router's DNS learns before then would
/// only be in its cache. fw4 keeps a set it finds, but refuses its whole
/// ruleset over one of another kind: only sets as the VPN page saves them.
async fn make_sets<R: Runner>(env: &Env<R>, cfg: &Configs, table: &str) {
    for (set, family, kind) in [
        (SETS[0], "ipv4", "{ type ipv4_addr; }"),
        (SETS[1], "ipv6", "{ type ipv6_addr; }"),
    ] {
        let ours = [("name", set), ("family", family), ("match", "dest_ip")];
        let saved = cfg.firewall.as_ref().and_then(|f| f.section(set));
        if saved.is_some_and(|s| {
            s.options.len() == ours.len() && ours.iter().all(|(o, v)| values(s.get(o)) == [*v])
        }) {
            let cmd = Cmd::new(service::NFT)
                .args(["add", "set"])
                .args(table.split_ascii_whitespace())
                .args([set, kind]);
            drop(env.output(cmd).await);
        }
    }
}

/// Whether a DNS server on `127.0.0.1:port` answers, whatever its rcode,
/// within `tries` x 300 ms.
async fn answers(port: u16, tries: u32) -> bool {
    let to = SocketAddr::from(([127, 0, 0, 1], port));
    for _ in 0..tries {
        let sock = tokio::net::UdpSocket::bind("127.0.0.1:0").await;
        if asks(sock, to, QUERY, Duration::from_millis(300)).await {
            return true;
        }
    }
    false
}

/// Whether the process catches SIGHUP (its handler set: `SigCgt`'s lowest
/// bit), waiting up to 2 s for it.
async fn catches_hup(root: &Root, pid: &Value) -> bool {
    let Some(pid) = pid.as_u64() else {
        return false;
    };
    for _ in 0..20 {
        let status = root.read_or_empty(format!("/proc/{pid}/status"));
        for line in status.split('\n') {
            if line.starts_with("SigCgt:") {
                let t = uc::trim(line);
                let last = t.get(t.len().saturating_sub(1)..).unwrap_or_default();
                if uc::hex(last).is_some_and(|v| v & 1 != 0) {
                    return true;
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

/// The most names a log line gives.
const NAMED: usize = 8;

/// Names for a log line: all of a few, the first of many and how many more.
fn named(names: &[String]) -> String {
    let shown = names.get(..NAMED).unwrap_or(names).join(", ");
    match names.len().saturating_sub(NAMED) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}

/// A file's folder.
fn dir_of(path: &str) -> &str {
    path.rfind('/')
        .map_or("", |i| path.get(..i).unwrap_or_default())
}

// The forwarders read this file on SIGHUP. Avoid creating it for a
// configuration that never had a direct site.
fn write_servers<R: Runner>(env: &Env<R>, o: &Options, names: &[String]) -> bool {
    let servers = direct_servers_text(names);
    if env.root.read_lossy(&o.servers).unwrap_or_default() == servers {
        return true;
    }
    env.root.mkdir(dir_of(&o.servers), 0o755);
    env.root
        .write_atomic(&o.servers, servers.as_bytes(), 0o644)
        .is_ok()
}

/// One run, as the init script makes it.
pub async fn sync<R: Runner>(env: &Env<R>, bus: &Bus, o: &Options) -> Done {
    let cfg = o.conf.as_ref().map_or_else(|| env.configs(), Configs::load);
    let mut skipped: Vec<String> = Vec::new();
    let now = cfg.direct(Some(&mut skipped));
    let raw = env.root.read_lossy(&o.list);
    let was = raw.as_deref().map(copy_names);
    let gone: Vec<String> = was
        .iter()
        .flatten()
        .filter(|d| !now.contains(d))
        .cloned()
        .collect();
    let a = plan(was.as_deref(), &now, cfg.any_wanted(), || async {
        set_empty(env, &o.table, SETS[0]).await && set_empty(env, &o.table, SETS[1]).await
    })
    .await;

    // Finish both flushes even if the DNS reload fails. The saved
    // list must keep the removal pending until all three have succeeded.
    let mut updated = write_servers(env, o, &now);
    let talk = a.reload || a.hup;
    let dns_runs = talk
        && service::instances(bus, &o.dnsmasq)
            .await
            .as_object()
            .is_some_and(|i| !i.is_empty());
    // a dnsmasq not running isn't started: only procd's own reload would have it
    if a.reload && dns_runs {
        let cmd = Cmd::new(&o.init)
            .arg("reload")
            .timeout(Duration::from_secs(30));
        updated &= env.succeeds(cmd).await;
        // procd's reload is done when dnsmasq answers again
        updated &= answers(o.port, 10).await;
    }
    if a.flush {
        for set in SETS {
            updated &= flushed(env, &o.table, set).await;
        }
    }
    if a.hup {
        make_sets(env, &cfg, &o.table).await;
        if dns_runs && answers(o.port, 10).await {
            let args = json!({ "name": o.dnsmasq, "signal": 1 });
            drop(bus.call::<_, Value>("service", "signal", &args).await);
        }
        let all = service::instances(bus, &o.forwarder).await;
        let forwarders = all
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(k, _)| *k == "dns" || k.starts_with("dns_"));
        for (inst, f) in forwarders {
            let (running, pid) = (f.get("running"), f.get("pid"));
            if truthy(running)
                && truthy(pid)
                && let Some(pid) = pid
                && catches_hup(&env.root, pid).await
            {
                let args = json!({ "name": o.forwarder, "instance": inst, "signal": 1 });
                drop(bus.call::<_, Value>("service", "signal", &args).await);
            }
        }
    }

    if !updated {
        env.log(
            "could not finish updating the direct site sets and DNS servers, retrying on reload",
        )
        .await;
        return Done {
            plan: a,
            gone,
            skipped,
        };
    }
    let text = copy_text(&now, &skipped);
    if raw.as_deref() != Some(text.as_str()) {
        if a.flush {
            env.log(&format!(
                "sites that go direct: {} taken off the list: both sets emptied, and the DNS caches cleared so the others go back in as they're looked up",
                named(&gone)
            ))
            .await;
        }
        if !skipped.is_empty() {
            env.log(&format!(
                "sites that go direct: not a host name, left out: {}",
                named(&skipped)
            ))
            .await;
        }
        env.root.mkdir(dir_of(&o.list), 0o755);
        drop(env.root.write_atomic(&o.list, text.as_bytes(), 0o644));
    }
    Done {
        plan: a,
        gone,
        skipped,
    }
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::too_many_lines,
    reason = "tests"
)]
mod tests;
