//! `ovpn-sync`: what OpenWrt's openvpn init doesn't keep in step with
//! `/etc/config/openvpn`.
//!
//! Run by `/etc/init.d/milkflint-openvpn` at start
//! and whenever the openvpn or milkflint config changes; one at a time
//! (a lock).
//!
//! - **Who may connect**: each enabled server gets `ccd/<device>`
//!   (`ifconfig-push <ip> <mask>`) for each of its enabled devices
//!   (`config ovpn_device` with `option server`), and nothing else in
//!   `ccd/`: with `ccd-exclusive`, a paused or removed device has no file,
//!   so it can't connect.
//! - **Sending one away**: OpenVPN reads `ccd/` only when a device
//!   connects, so a device that may no longer connect, or whose address
//!   changed, gets the server soft-restarted: SIGUSR1 through procd
//!   (`service signal`). At once when its file changed or went (it may
//!   have connected since the status file, written every 5 s, was last
//!   written); later, when the status file still lists it, once while
//!   that file is older than the restart. Every device reconnects within seconds (keys and
//!   device are kept: `persist-key`, `persist-tun`); the removed one is
//!   refused. The management interface that could drop one device alone
//!   isn't built into OpenWrt's OpenVPN.
//! - **New credentials**: OpenWrt's init writes a client's username and
//!   password to `/var/run/openvpn.<name>.userpass`, but procd restarts
//!   an instance only when its command line or config file changes, and a
//!   new password changes neither. So when a running tunnel's credentials
//!   (their hash, kept in `/var/run/milkflint/ovpn-sync.json`) changed,
//!   `ovpn-sync restart <tunnel> <pid>` is started on its own: it waits
//!   (up to a minute) until the init has written the new values to the
//!   files, then, if the same process is still running (a change to the
//!   command line has procd restart it already), sends it SIGTERM through
//!   procd, which starts it again 5 s later (its `respawn`) with the same
//!   command line, and it reads the new file. Not waiting in the init's
//!   reload keeps procd's queue of reloads moving: the openvpn init's own
//!   reload, which writes the file, may be queued behind this one.
//! - **Clean-up**: a client tunnel's credentials files in `/var/run` once
//!   it's removed, turned off or without that login. A server's device
//!   files no section refers to once they have been unused for 15 minutes
//!   and are that old, so a save that's rolled back finds its own files
//!   again; stored provider files (`/etc/openvpn/milkflint/`) after a day,
//!   as an import can wait in an open sheet a long while before its save.
//! - **MTU**: a client tunnel's MTU set or cleared on the page goes to its
//!   device while it's up (`ovpn-event` gives it one as it connects:
//!   [`event::keep_mtu`]); OpenVPN isn't restarted for it.

use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;
use std::time::Duration;

use milkflint_core::fs::FileLock;
use milkflint_sys::uci::{Package, Section};
use milkflint_sys::{Cmd, Runner, vpn};
use milkflint_ubus::Bus;
use serde_json::{Map, Value, json};
use zeroize::Zeroizing;

use super::names::{self, ETC, RUN_DIR, STORE};
use super::pki::ensure_dir;
use super::service::{self, Env};
use super::{event, status};

/// What `ovpn-sync` keeps between runs.
pub const STATE: &str = "/var/run/milkflint/ovpn-sync.json";
/// One `ovpn-sync` at a time.
pub const LOCK: &str = "/var/run/milkflint/ovpn-sync.lock";
/// How long a file no setting uses is kept (seconds).
pub const GRACE: i64 = 15 * 60;
/// How long a stored provider file no setting uses is kept (seconds): a
/// day, as an import can wait in an open sheet a long while before its
/// save, and other saves run this meanwhile.
pub const STORE_GRACE: i64 = 24 * 60 * 60;
/// SIGUSR1: OpenVPN's soft restart.
const SIGUSR1: i32 = 10;
/// SIGTERM.
const SIGTERM: i32 = 15;

/// What a run did, for the log and tests.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    /// Servers soft-restarted, to send a device away.
    pub kicked: Vec<String>,
    /// Tunnels whose restart was started, for new credentials.
    pub restarts: Vec<String>,
    /// Files removed, unused.
    pub removed: Vec<String>,
    /// Client tunnels given another MTU.
    pub mtu: Vec<String>,
}

/// A device's section is on (`enabled` other than off; on when unset).
fn device_on(s: &Section) -> bool {
    !matches!(
        s.get_str("enabled"),
        Some("0" | "no" | "off" | "false" | "disabled")
    )
}

/// The netmask of a server's `server '<network> <mask>'`.
fn server_mask(cfg: &Package, server: &str) -> Option<Ipv4Addr> {
    let v = cfg.get_str(server, "server")?;
    let mut w = v.split_whitespace();
    let (_net, mask) = (w.next()?, w.next()?);
    mask.parse().ok()
}

/// A server's devices as the settings want them: device → its `ccd` file.
///
/// Empty when the server is off or missing. A device whose `ip`
/// isn't an IPv4 address gets no file (it can't connect); one without an
/// `ip` gets an address from the server's pool.
pub fn wanted_ccd(cfg: &Package, server: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if !service::section_on(cfg, server) {
        return out;
    }
    let mask = server_mask(cfg, server);
    for (_, s) in cfg.of_type("ovpn_device") {
        if s.get_str("server") != Some(server) || !names::is_device(&s.name) || !device_on(s) {
            continue;
        }
        let text = match (s.get_str("ip").filter(|i| !i.is_empty()), mask) {
            (None, _) => "# MilkFlint: an address from the server's pool\n".to_owned(),
            (Some(ip), Some(mask)) => match ip.parse::<Ipv4Addr>() {
                Ok(ip) => format!("ifconfig-push {ip} {mask}\n"),
                Err(_) => continue,
            },
            (Some(_), None) => continue,
        };
        drop(out.insert(s.name.clone(), text));
    }
    out
}

/// The servers to look after: the settings' and the folders already there.
fn servers<R: Runner>(env: &Env<R>, cfg: &Package) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = cfg
        .of_type("openvpn")
        .map(|(_, s)| s.name.clone())
        .filter(|n| names::is_server(n))
        .collect();
    out.extend(
        env.root
            .list(ETC)
            .into_iter()
            .filter(|n| names::is_server(n)),
    );
    out
}

/// A hash of an instance's credentials (`username`, `password`,
/// `cert_password`), and whether it has any.
pub fn credentials(s: &Section) -> (String, bool) {
    let get = |o: &str| s.get_str(o).unwrap_or_default();
    let (u, p, c) = (get("username"), get("password"), get("cert_password"));
    let mut all = Zeroizing::new(String::new());
    for part in [u, p, c] {
        all.push_str(part);
        all.push('\0');
    }
    (
        service::sha256_hex(all.as_bytes()),
        !u.is_empty() || !c.is_empty(),
    )
}

/// Whether OpenWrt's init has written an instance's credentials files as
/// the settings have them now (its `echo` lines).
pub fn credentials_written<R: Runner>(env: &Env<R>, tunnel: &str) -> bool {
    let cfg = env.config("openvpn");
    let Some(s) = cfg.section(tunnel) else {
        return true;
    };
    let get = |o: &str| s.get_str(o).unwrap_or_default();
    let (userpass, pass) = names::credential_files(tunnel);
    let mut ok = true;
    if !get("username").is_empty() {
        let want = Zeroizing::new(format!("{}\n{}\n", get("username"), get("password")));
        ok &= env.read_secret(&userpass).is_some_and(|f| *f == *want);
    }
    if !get("cert_password").is_empty() {
        let want = Zeroizing::new(format!("{}\n", get("cert_password")));
        ok &= env.read_secret(&pass).is_some_and(|f| *f == *want);
    }
    ok
}

/// A file's age in seconds (0 when unknown).
fn age<R: Runner>(env: &Env<R>, path: &str) -> i64 {
    let Ok(t) = std::fs::metadata(env.root.path(path)).and_then(|m| m.modified()) else {
        return 0;
    };
    let mtime = t
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    env.now().saturating_sub(mtime)
}

/// A server's `ccd/` made as the settings want it: (devices whose file
/// changed or went, devices wanted).
async fn write_ccd<R: Runner>(
    env: &Env<R>,
    server: &str,
    wanted: &BTreeMap<String, String>,
) -> BTreeSet<String> {
    let dir = format!("{}/ccd", names::server_dir(server));
    let mut touched = BTreeSet::new();
    for (dev, text) in wanted {
        let path = format!("{dir}/{dev}");
        let old = env.root.read_lossy(&path);
        if old.as_deref() != Some(text.as_str()) {
            if let Err(e) = env.root.write_atomic(&path, text.as_bytes(), 0o644) {
                env.log(&format!(
                    "{server}: couldn't save the settings of {dev} ({e})"
                ))
                .await;
                continue;
            }
            if old.is_some() {
                let _ = touched.insert(dev.clone());
            }
        }
    }
    for f in env.root.list(&dir) {
        let path = format!("{dir}/{f}");
        if !wanted.contains_key(&f)
            && std::fs::symlink_metadata(env.root.path(&path)).is_ok_and(|m| !m.is_dir())
        {
            drop(std::fs::remove_file(env.root.path(&path)));
            let _ = touched.insert(f);
        }
    }
    touched
}

/// The files no setting uses: stored provider files and device files.
fn unused<R: Runner>(env: &Env<R>, cfg: &Package, servers: &BTreeSet<String>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let used: BTreeSet<&str> = cfg
        .of_type("openvpn")
        .filter_map(|(_, s)| s.get_str("config"))
        .filter_map(|c| c.strip_prefix(STORE).and_then(|f| f.strip_prefix('/')))
        .collect();
    for f in env.root.list(STORE) {
        if !used.contains(f.as_str()) {
            let _ = out.insert(format!("{STORE}/{f}"));
        }
    }
    for server in servers {
        let devices: BTreeSet<&str> = cfg
            .of_type("ovpn_device")
            .filter(|(_, s)| s.get_str("server") == Some(server.as_str()))
            .map(|(_, s)| s.name.as_str())
            .collect();
        let dir = format!("{}/devices", names::server_dir(server));
        for f in env.root.list(&dir) {
            let stem = f.rsplit_once('.').map_or(f.as_str(), |(s, _)| s);
            if !devices.contains(stem) {
                let _ = out.insert(format!("{dir}/{f}"));
            }
        }
    }
    out
}

/// Each client tunnel's credentials' hash (for the next run); a running
/// tunnel whose hash changed gets `ovpn-sync restart` started for it.
fn restart_for_credentials<R: Runner>(
    env: &Env<R>,
    cfg: &Package,
    procd: &Map<String, Value>,
    old: &Map<String, Value>,
    report: &mut Report,
) -> Map<String, Value> {
    let mut creds = Map::new();
    for (_, s) in cfg.of_type("openvpn") {
        if !names::is_tunnel(&s.name) {
            continue;
        }
        let (hash, any) = credentials(s);
        let changed = old
            .get(&s.name)
            .and_then(Value::as_str)
            .is_some_and(|h| h != hash);
        let inst = procd.get(&s.name);
        let pid = inst.and_then(|i| i.get("pid")).and_then(Value::as_i64);
        if let (true, true, true, Some(pid)) = (changed, any, service::running(inst), pid) {
            let cmd = Cmd::new(names::SYNC_TOOL).args([
                "restart".to_owned(),
                s.name.clone(),
                pid.to_string(),
            ]);
            if env.runner.start(cmd).is_err() {
                // the old ones stay noted, so the next run starts it
                creds.extend(
                    old.get_key_value(&s.name)
                        .map(|(k, v)| (k.clone(), v.clone())),
                );
                continue;
            }
            report.restarts.push(s.name.clone());
        }
        drop(creds.insert(s.name.clone(), Value::from(hash)));
    }
    creds
}

/// The credentials files OpenWrt's init left for a client tunnel that no
/// longer needs them: removed, turned off, or without that login now.
fn stale_credentials<R: Runner>(env: &Env<R>, cfg: &Package) -> Vec<String> {
    let mut out = Vec::new();
    for f in env.root.list("/var/run") {
        let Some(rest) = f.strip_prefix("openvpn.") else {
            continue;
        };
        let (instance, option) = if let Some(i) = rest.strip_suffix(".userpass") {
            (i, "username")
        } else if let Some(i) = rest.strip_suffix(".pass") {
            (i, "cert_password")
        } else {
            continue;
        };
        if !names::is_tunnel(instance) {
            continue;
        }
        let wanted = service::section_on(cfg, instance)
            && cfg
                .section(instance)
                .and_then(|s| s.get_str(option))
                .is_some_and(|v| !v.is_empty());
        if !wanted {
            out.push(format!("/var/run/{f}"));
        }
    }
    out
}

/// One run of `ovpn-sync` (see the module's notes).
pub async fn sync<R: Runner>(env: &Env<R>, bus: &Bus) -> Report {
    let mut report = Report::default();
    drop(ensure_dir(&env.root, RUN_DIR, 0o755));
    let _lock = FileLock::acquire(&env.root.path(LOCK)).ok();
    // read as empty, it would take every device's file away: the next
    // change runs it again
    let Some(cfg) = env.read_config("openvpn") else {
        env.log("couldn't read /etc/config/openvpn: left everything as it was")
            .await;
        return report;
    };
    let mut state = env.root.read_json(STATE).unwrap_or_else(|| json!({}));
    let now = env.now();
    let procd = service::instances(bus).await;
    let all = servers(env, &cfg);
    let mut kicked_at = state
        .get("kicked")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    kicked_at.retain(|k, _| all.contains(k));

    for server in &all {
        let wanted = wanted_ccd(&cfg, server);
        let dir = names::server_dir(server);
        let on = service::section_on(&cfg, server);
        if on {
            drop(ensure_dir(&env.root, ETC, 0o755));
            drop(ensure_dir(&env.root, &dir, 0o711));
            drop(ensure_dir(&env.root, &format!("{dir}/ccd"), 0o755));
        }
        let touched = write_ccd(env, server, &wanted).await;
        if !on || !service::running(procd.get(server)) {
            continue;
        }
        let text = env
            .root
            .read_lossy(service::status_file(&cfg, server))
            .unwrap_or_default();
        let (clients, updated) = status::server_status(&text);
        let away: Vec<&str> = clients
            .iter()
            .map(|c| c.name.as_str())
            .filter(|cn| !wanted.contains_key(*cn) || touched.contains(*cn))
            .collect();
        // a status file from before the last soft restart still lists the
        // devices sent away then: only a change made now needs another
        let last = kicked_at.get(server).and_then(Value::as_i64);
        let outdated = matches!((last, updated), (Some(k), Some(u)) if u <= k);
        // a device whose file changed or went now may have connected since
        // the status file was written (every 5 s): it isn't listed yet, and
        // ccd-exclusive checks only at connect time, so it goes too
        let changed_now = !touched.is_empty();
        if (changed_now || (!away.is_empty() && !outdated))
            && service::signal(bus, server, SIGUSR1).await
        {
            drop(kicked_at.insert(server.clone(), Value::from(now)));
            let who: Vec<&str> = if away.is_empty() {
                touched.iter().map(String::as_str).collect()
            } else {
                away
            };
            env.log(&format!(
                "{server}: soft restart, so {} reconnect{} with the new settings",
                who.join(", "),
                if who.len() == 1 { "s" } else { "" }
            ))
            .await;
            report.kicked.push(server.clone());
        }
    }

    let old = state
        .get("creds")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let creds = restart_for_credentials(env, &cfg, &procd, &old, &mut report);
    for path in stale_credentials(env, &cfg) {
        if std::fs::remove_file(env.root.path(&path)).is_ok() {
            report.removed.push(path);
        }
    }

    // files no setting uses
    let seen = state
        .get("unused")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut unused_now = Map::new();
    for path in unused(env, &cfg, &all) {
        let first = seen.get(&path).and_then(Value::as_i64).unwrap_or(now);
        let grace = if path.starts_with(STORE) {
            STORE_GRACE
        } else {
            GRACE
        };
        if now.saturating_sub(first) >= grace && age(env, &path) >= grace {
            if std::fs::remove_file(env.root.path(&path)).is_ok() {
                report.removed.push(path);
            }
        } else {
            drop(unused_now.insert(path, Value::from(first)));
        }
    }

    report.mtu = keep_mtus(env);
    state = json!({ "creds": creds, "unused": unused_now, "kicked": kicked_at });
    drop(env.root.write_json(STATE, &state, 0o600));
    report
}

/// An MTU changed on the page, for the OpenVPN client tunnels that are
/// up: those given another.
fn keep_mtus<R: Runner>(env: &Env<R>) -> Vec<String> {
    let cfg = vpn::Configs::load(&env.root);
    cfg.tunnels()
        .into_iter()
        .filter(|t| t.kind == vpn::Kind::OpenVpn && event::keep_mtu(env, &cfg, t))
        .map(|t| t.name)
        .collect()
}

/// `ovpn-sync restart <tunnel> <pid>`: waits until OpenWrt's init has
/// written the tunnel's new credentials (at most `wait`), then has procd
/// restart it if that process still runs. Whether it was restarted.
pub async fn restart<R: Runner>(
    env: &Env<R>,
    bus: &Bus,
    tunnel: &str,
    pid: i64,
    wait: Duration,
) -> bool {
    let step = Duration::from_millis(500);
    let mut waited = Duration::ZERO;
    while waited < wait && !credentials_written(env, tunnel) {
        tokio::time::sleep(step).await;
        waited = waited.saturating_add(step);
    }
    let procd = service::instances(bus).await;
    let inst = procd.get(tunnel);
    let same = inst.and_then(|i| i.get("pid")).and_then(Value::as_i64) == Some(pid);
    if !(service::running(inst) && same) {
        return false;
    }
    let done = service::signal(bus, tunnel, SIGTERM).await;
    if done {
        env.log(&format!("{tunnel}: restarted for its new credentials"))
            .await;
    }
    done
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
