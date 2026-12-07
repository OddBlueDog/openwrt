//! The page's object, `milkflint.openvpn`, and the I/O its tools share.
//!
//! Methods (each `{ error: "<code>" }` when it fails):
//!
//! ```text
//! status {}                       { installed, dco_available, now, instances: { <name>: {
//!                                   running, dco, device_up, server, client, rx, tx, problem } } }
//! server_setup { server }         { server_cn, created }
//! device_new { server, device }   { ok }
//! device_files { server, device } { ca, cert, key, tls_crypt_v2, server_cn }
//! client_import { tunnel, config, files? }
//!                                 { path, remotes, auth, username?, password?, key_password,
//!                                   dropped, notes, compress, dco }
//! ```
//!
//! Names are checked before they reach a path or a program
//! ([`super::names`]); keys travel through pipes and files of mode 0600,
//! never a command line, and are never logged.

use std::sync::Arc;

use milkflint_core::uc;
use milkflint_sys::uci::{Package, Uci};
use milkflint_sys::{Clock, Cmd, Root, Runner, SystemClock, SystemRunner};
use milkflint_ubus::{Bus, Call, HandlerError, NO_ARGS, Object};
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

use super::import;
use super::names::{self, DCO_MODULE, LOGREAD, OPENSSL, OPENVPN};
use super::pki;
use super::status;
use super::wire::{self, DeviceArgs, ImportArgs, ServerArgs};

/// Where the feature's files, programs and time are.
#[derive(Debug)]
pub struct Env<R: Runner = SystemRunner> {
    /// Files.
    pub root: Root,
    /// Programs.
    pub runner: Arc<R>,
    /// The time.
    pub clock: Arc<dyn Clock>,
}

impl<R: Runner> Clone for Env<R> {
    fn clone(&self) -> Self {
        Self {
            root: self.root.clone(),
            runner: Arc::clone(&self.runner),
            clock: Arc::clone(&self.clock),
        }
    }
}

impl Env<SystemRunner> {
    /// The router's.
    pub fn system() -> Self {
        Self {
            root: Root::system(),
            runner: Arc::new(SystemRunner),
            clock: Arc::new(SystemClock),
        }
    }
}

impl<R: Runner> Env<R> {
    /// The time (Unix seconds).
    pub fn now(&self) -> i64 {
        i64::try_from(self.clock.unix_secs()).unwrap_or(i64::MAX)
    }

    /// A file's text (invalid UTF-8 replaced), `None` when missing.
    pub fn read(&self, path: &str) -> Option<String> {
        let b = self.root.read_bytes(path).ok().flatten()?;
        Some(
            String::from_utf8(b)
                .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()),
        )
    }

    /// A file that holds a secret, `None` when missing.
    pub fn read_secret(&self, path: &str) -> Option<Zeroizing<String>> {
        let b = Zeroizing::new(self.root.read_bytes(path).ok().flatten()?);
        std::str::from_utf8(&b)
            .ok()
            .map(|s| Zeroizing::new(s.to_owned()))
    }

    /// `/etc/config/<name>` with its saved changes (empty when missing).
    pub fn config(&self, name: &str) -> Package {
        Uci::new(self.root.clone())
            .load(name)
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    /// A config, empty when there's no file; `None` when it couldn't be
    /// read (a part-written or broken file), which isn't the same as empty.
    pub fn read_config(&self, name: &str) -> Option<Package> {
        Uci::new(self.root.clone())
            .load(name)
            .ok()
            .map(Option::unwrap_or_default)
    }

    /// A program's stdout (empty when it couldn't start).
    pub async fn output(&self, cmd: Cmd) -> String {
        self.runner
            .run(cmd)
            .await
            .map_or_else(|_| String::new(), |o| o.stdout_text())
    }

    /// `logger -t milkflint-openvpn <msg>` (never with a secret in it).
    pub async fn log(&self, msg: &str) {
        let cmd = Cmd::new(names::LOGGER)
            .args(["-t", "milkflint-openvpn", msg])
            .keep_on_drop();
        drop(self.runner.run(cmd).await);
    }
}

/// UCI's true (`config_get_bool`: 1, yes, on, true, enabled).
pub fn uci_true(v: Option<&str>) -> bool {
    matches!(v, Some("1" | "yes" | "on" | "true" | "enabled"))
}

/// An `openvpn` section is on (`enabled` or `enable`, as OpenWrt's init).
pub fn section_on(cfg: &Package, name: &str) -> bool {
    cfg.section(name).is_some_and(|s| {
        s.stype == "openvpn" && (uci_true(s.get_str("enabled")) || uci_true(s.get_str("enable")))
    })
}

/// A server's status file: its `status` option's path (when it's under
/// `/var/run` or `/tmp`), else the one OpenWrt's init gives.
pub fn status_file(cfg: &Package, instance: &str) -> String {
    cfg.get_str(instance, "status")
        .and_then(|s| s.split_whitespace().next())
        .filter(|p| (p.starts_with("/var/run/") || p.starts_with("/tmp/")) && !p.contains("/../"))
        .map_or_else(|| names::default_status_file(instance), str::to_owned)
}

/// OpenVPN's procd instances (`service list`): `{ name: instance }`.
pub async fn instances(bus: &Bus) -> Map<String, Value> {
    let r: Option<Value> = bus
        .call("service", "list", &json!({ "name": "openvpn" }))
        .await
        .ok();
    r.and_then(|r| {
        r.get("openvpn")
            .and_then(|s| s.get("instances"))
            .and_then(Value::as_object)
            .cloned()
    })
    .unwrap_or_default()
}

/// An instance runs (procd's `running`).
pub fn running(inst: Option<&Value>) -> bool {
    uc::truthy(inst.and_then(|i| i.get("running")))
}

/// Sends `signal` to one of OpenVPN's instances through procd.
pub async fn signal(bus: &Bus, instance: &str, signal: i32) -> bool {
    let args = json!({ "name": "openvpn", "instance": instance, "signal": signal });
    bus.call::<_, Value>("service", "signal", &args)
        .await
        .is_ok()
}

/// SHA-256 as hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut s, b| {
            // writing to a String can't fail
            write!(s, "{b:02x}").unwrap_or(());
            s
        })
}

// ---- status ----------------------------------------------------------------

/// The instance's device: its `--dev` (config-file instances), else its
/// name (a server's `dev` is its name).
fn device_of(name: &str, inst: &Value) -> String {
    let cmd: Vec<&str> = inst
        .get("command")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |a| a.iter().filter_map(Value::as_str).collect());
    cmd.windows(2)
        .find(|w| w.first() == Some(&"--dev"))
        .and_then(|w| w.get(1).copied())
        .filter(|d| milkflint_core::names::is_device_name(d))
        .unwrap_or(name)
        .to_owned()
}

/// A device's state: (offload, up, rx, tx, MTU). Offload: the ovpn
/// module's device (`DEVTYPE=ovpn`), or any device that isn't a userspace
/// tun one (only those have `tun_flags`); `None` with no device.
fn device_state<R: Runner>(env: &Env<R>, dev: &str) -> (Value, bool, Value, Value, Value) {
    let base = format!("/sys/class/net/{dev}");
    if !env.root.exists(&base) {
        return (Value::Null, false, Value::Null, Value::Null, Value::Null);
    }
    let ovpn = env
        .read(&format!("{base}/uevent"))
        .is_some_and(|u| u.lines().any(|l| l == "DEVTYPE=ovpn"));
    let dco = ovpn || !env.root.exists(format!("{base}/tun_flags"));
    let up = env
        .root
        .read_line(format!("{base}/flags"))
        .and_then(|f| i64::from_str_radix(f.trim_start_matches("0x"), 16).ok())
        .is_some_and(|f| f & 1 != 0);
    let stat = |s: &str| {
        env.root
            .read_line(format!("{base}/statistics/{s}"))
            .and_then(|v| v.parse::<u64>().ok())
            .map_or(Value::Null, Value::from)
    };
    let mtu = env
        .root
        .read_line(format!("{base}/mtu"))
        .and_then(|v| v.parse::<u64>().ok())
        .map_or(Value::Null, Value::from);
    (
        Value::Bool(dco),
        up,
        stat("rx_bytes"),
        stat("tx_bytes"),
        mtu,
    )
}

/// A client tunnel's state from `ovpn-event`'s file, which OpenVPN's log
/// corrects when it knows better: a drop since the file said up (the file
/// still saying so: see [`status::connection`]), or a connection made again
/// since, from then.
fn client_state<R: Runner>(env: &Env<R>, tunnel: &str, log: &str) -> Value {
    let Some(v) = env.root.read_json(names::client_state(tunnel)) else {
        return Value::Null;
    };
    let f = |k: &str| v.get(k).cloned().unwrap_or(Value::Null);
    let mut up = uc::truthy(v.get("up"));
    let mut since = f("since");
    if up
        && let (Some((now_up, at)), Some(was)) = (status::connection(log, tunnel), since.as_i64())
        && at >= was
    {
        up = now_up;
        since = Value::from(at);
    }
    json!({
        "up": up, "since": since, "ipv4": f("ipv4"), "ipv6": f("ipv6"),
        "dns": v.get("dns").filter(|d| d.is_array()).cloned().unwrap_or_else(|| json!([])),
        "remote": f("remote"),
    })
}

/// `status`: every OpenVPN instance procd knows.
pub async fn status<R: Runner>(env: &Env<R>, bus: &Bus) -> Value {
    let insts = instances(bus).await;
    let cfg = env.config("openvpn");
    let log = if insts.is_empty() {
        String::new()
    } else {
        env.output(Cmd::new(LOGREAD).args(["-t", "-e", "openvpn"]))
            .await
    };
    let mut out = Map::new();
    for (name, inst) in &insts {
        if name.is_empty()
            || name.len() > 64
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            continue;
        }
        let dev = device_of(name, inst);
        let (dco, device_up, rx, tx, mtu) = device_state(env, &dev);
        let server = names::is_server(name).then(|| {
            let (clients, updated) = env
                .read(&status_file(&cfg, name))
                .map_or_else(Default::default, |t| status::server_status(&t));
            let clients: Vec<Value> = clients.iter().map(status::Client::to_json).collect();
            json!({ "clients": clients, "updated": updated })
        });
        let client = if names::is_tunnel(name) {
            client_state(env, name, &log)
        } else {
            Value::Null
        };
        let entry = json!({
            "running": running(Some(inst)), "dco": dco, "device_up": device_up,
            "server": server, "client": client, "rx": rx, "tx": tx, "mtu": mtu,
            "problem": status::problem(&log, name, names::is_server(name)),
        });
        drop(out.insert(name.clone(), entry));
    }
    json!({
        "installed": env.root.is_executable(OPENVPN),
        "dco_available": env.root.exists(DCO_MODULE),
        "now": env.now(),
        "instances": out,
    })
}

// ---- the object ----------------------------------------------------------------

#[derive(Debug)]
struct Obj<R: Runner> {
    env: Env<R>,
    /// One writer of certificates and stored files at a time.
    lock: tokio::sync::Mutex<()>,
}

fn error(code: &str) -> Value {
    json!({ "error": code })
}

/// The tools the certificates need.
fn pki_tools<R: Runner>(env: &Env<R>) -> bool {
    env.root.is_executable(OPENSSL) && env.root.is_executable(OPENVPN)
}

async fn server_setup<R: Runner>(s: Arc<Obj<R>>, a: ServerArgs) -> Result<Value, HandlerError> {
    let Some(server) = a.server.filter(|n| names::is_server(n)) else {
        return Ok(error("invalid-name"));
    };
    if !pki_tools(&s.env) {
        return Ok(error("not-installed"));
    }
    let _guard = s.lock.lock().await;
    Ok(match pki::server_setup(&s.env, &server).await {
        Ok(created) => json!({ "server_cn": names::server_cn(&server), "created": created }),
        Err(e) => error(e.code()),
    })
}

/// A call's server and device, checked.
fn server_device(a: DeviceArgs) -> Option<(String, String)> {
    let server = a.server.filter(|n| names::is_server(n))?;
    let device = a.device.filter(|n| names::is_device(n))?;
    Some((server, device))
}

async fn device_new<R: Runner>(s: Arc<Obj<R>>, a: DeviceArgs) -> Result<Value, HandlerError> {
    let Some((server, device)) = server_device(a) else {
        return Ok(error("invalid-name"));
    };
    if !pki_tools(&s.env) {
        return Ok(error("not-installed"));
    }
    let _guard = s.lock.lock().await;
    Ok(match pki::device_new(&s.env, &server, &device).await {
        Ok(()) => json!({ "ok": true }),
        Err(e) => error(e.code()),
    })
}

fn device_files<R: Runner>(s: &Obj<R>, a: DeviceArgs) -> Value {
    let Some((server, device)) = server_device(a) else {
        return error("invalid-name");
    };
    let [key_path, cert_path, tc2_path] = pki::device_files(&server, &device);
    let ca_path = format!("{}/ca.crt", names::server_dir(&server));
    let read = |p: &str| s.env.read_secret(p);
    match (
        read(&ca_path),
        read(&cert_path),
        read(&key_path),
        read(&tc2_path),
    ) {
        (Some(ca), Some(cert), Some(key), Some(tc2)) => json!({
            "ca": ca.as_str(), "cert": cert.as_str(), "key": key.as_str(),
            "tls_crypt_v2": tc2.as_str(), "server_cn": names::server_cn(&server),
        }),
        _ => error("missing"),
    }
}

async fn client_import<R: Runner>(s: Arc<Obj<R>>, a: ImportArgs) -> Result<Value, HandlerError> {
    let Some(tunnel) = a.tunnel.filter(|n| names::is_tunnel(n)) else {
        return Ok(error("invalid-name"));
    };
    let Some(config) = a.config else {
        return Ok(error("not-text"));
    };
    let files = a.files.unwrap_or_default();
    let imp = match import::sanitise(&tunnel, config.expose(), &files) {
        Ok(i) => i,
        Err(r) => {
            let mut v = Map::new();
            drop(v.insert("error".into(), Value::from(r.code)));
            if let Some(l) = r.line {
                drop(v.insert("line".into(), Value::from(l)));
            }
            if let Some(f) = r.file {
                drop(v.insert("file".into(), Value::from(f)));
            }
            return Ok(Value::Object(v));
        }
    };
    let hash = sha256_hex(imp.text.as_bytes());
    let path = format!(
        "{}/{tunnel}-{}.conf",
        names::STORE,
        hash.get(..12).unwrap_or(&hash)
    );
    {
        let _guard = s.lock.lock().await;
        let root = &s.env.root;
        let stored = pki::ensure_dir(root, names::ETC, 0o755)
            .and_then(|()| pki::ensure_dir(root, names::STORE, 0o700))
            .and_then(|()| root.write_atomic(&path, imp.text.as_bytes(), 0o600));
        if stored.is_err() {
            return Ok(error("write-failed"));
        }
    }
    let mut v = json!({
        "path": path, "remotes": imp.remotes, "auth": imp.auth, "key_password": imp.key_password,
        "dropped": imp.dropped, "notes": imp.notes, "compress": imp.compress, "dco": imp.dco,
    });
    if let Some(m) = v.as_object_mut() {
        if let Some(u) = &imp.username {
            drop(m.insert("username".into(), Value::from(u.expose())));
        }
        if let Some(p) = &imp.password {
            drop(m.insert("password".into(), Value::from(p.expose())));
        }
    }
    Ok(v)
}

/// The object, its files and programs under `env`.
pub fn objects<R: Runner + 'static>(env: Env<R>) -> Vec<Object> {
    let state = Arc::new(Obj {
        env,
        lock: tokio::sync::Mutex::new(()),
    });
    vec![
        Object::new("milkflint.openvpn")
            .method_on(
                &state,
                "status",
                NO_ARGS,
                |s, call: Call, (): ()| async move {
                    Ok::<_, HandlerError>(status(&s.env, call.bus()).await)
                },
            )
            .method_on(&state, "server_setup", wire::SERVER, |s, _: Call, a| {
                server_setup(s, a)
            })
            .method_on(&state, "device_new", wire::DEVICE, |s, _: Call, a| {
                device_new(s, a)
            })
            .method_on(&state, "device_files", wire::DEVICE, |s, _: Call, a| {
                std::future::ready(Ok::<_, HandlerError>(device_files(&s, a)))
            })
            .method_on(&state, "client_import", wire::IMPORT, |s, _: Call, a| {
                client_import(s, a)
            }),
    ]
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
