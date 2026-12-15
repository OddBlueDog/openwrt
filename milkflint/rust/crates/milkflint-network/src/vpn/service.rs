//! The page's object (`milkflint.vpn`, from `rpcd.uc`) and the VPN's I/O
//! its tools share: files, programs and ubus, through milkflint-sys.
//!
//! The object: WireGuard's live state, each client tunnel's (its watcher's
//! verdict, its kill switch and forwarder), new keys, the public key of a
//! private one, the UDP ports in use, and whether dnsmasq can fill the
//! sites-that-go-direct sets. Keys only travel through pipes, never on a
//! command line, and the state it returns has no private or preshared
//! keys.

use std::collections::BTreeSet;
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
use std::sync::{Arc, Mutex};

use milkflint_core::{SecretString, inet, uc};
use milkflint_sys::{
    Clock, Cmd, Output, Root, Runner, SystemClock, SystemRunner, conntrack, netlink,
};
use milkflint_ubus::{Bus, Call, HandlerError, NO_ARGS, Object};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::dns::{self, Configs, Mode};
use super::model::{self, IFACE, Tunnel, loose_true};
use super::wire::{self, PubkeyArgs};

/// WireGuard's tool.
pub const WG: &str = "/usr/bin/wg";
/// dnsmasq.
pub const DNSMASQ: &str = "/usr/sbin/dnsmasq";
/// nft.
pub const NFT: &str = "/usr/sbin/nft";
/// The system log's tool.
pub const LOGGER: &str = "/usr/bin/logger";
/// MilkFlint's state folder.
pub const RUN_DIR: &str = "/var/run/milkflint";
/// The VPN's service.
pub const INIT: &str = "/etc/init.d/milkflint-vpn";
/// The accounts.
pub const PASSWD: &str = "/etc/passwd";

/// Where the VPN's files, programs and time are.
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
    /// `time()`.
    pub fn now(&self) -> i64 {
        i64::try_from(self.clock.unix_secs()).unwrap_or(i64::MAX)
    }

    /// `readfile(path)`: `None` when missing.
    pub fn read(&self, path: &str) -> Option<String> {
        let b = self.root.read_bytes(path).ok().flatten()?;
        Some(
            String::from_utf8(b)
                .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()),
        )
    }

    /// `mkdir(path, mode)`: one level, an error (it's there) ignored.
    pub fn mkdir(&self, path: &str, mode: u32) {
        drop(
            std::fs::DirBuilder::new()
                .mode(mode)
                .create(self.root.path(path)),
        );
    }

    /// The four configs, as a fresh cursor reads them.
    pub fn configs(&self) -> Configs {
        Configs::load(&self.root)
    }

    /// Runs a program; `None` when it couldn't start.
    pub async fn run(&self, cmd: Cmd) -> Option<Output> {
        self.runner.run(cmd).await.ok()
    }

    /// A program's exit code is 0.
    pub async fn ok(&self, cmd: Cmd) -> bool {
        self.run(cmd).await.is_some_and(|o| o.success())
    }

    /// A program's stdout (`popen(...).read('all')`; nothing when it
    /// couldn't start).
    pub async fn output(&self, cmd: Cmd) -> String {
        self.run(cmd)
            .await
            .filter(|o| !o.timed_out && !o.truncated)
            .map_or_default(|o| o.stdout_text())
    }

    /// `logger -t milkflint-vpn msg` (the Logs page copies these).
    pub async fn log(&self, msg: &str) {
        let cmd = Cmd::new(LOGGER)
            .args(["-t", "milkflint-vpn", msg])
            .keep_on_drop();
        drop(self.run(cmd).await);
    }

    /// Save a diagnostic copy, but feed nft the exact bytes we rendered.
    /// A simultaneous hotplug, or a full /tmp, must never select old rules.
    pub(super) async fn install_table(&self, path: &str, text: &str) -> Option<Output> {
        self.mkdir(RUN_DIR, 0o755);
        if let Err(e) = self.root.write_atomic(path, text.as_bytes(), 0o600) {
            writeln!(
                std::io::stderr(),
                "could not save the VPN firewall rules: {e}"
            )
            .unwrap_or(());
        }
        self.run(Self::nft(["-f", "-"]).stdin(text.as_bytes()))
            .await
    }

    /// `nft args...`.
    pub fn nft<'a>(args: impl IntoIterator<Item = &'a str>) -> Cmd {
        Cmd::new(NFT).args(args).keep_on_drop()
    }
}

/// Writes what a program wrote to this process's own output, as a child
/// that shared it would have.
pub fn pass_output(out: &Output, stdout: bool, stderr: bool) {
    if stdout {
        std::io::stdout().write_all(&out.stdout).unwrap_or(());
    }
    if stderr {
        std::io::stderr().write_all(&out.stderr).unwrap_or(());
    }
}

// ---- ubus ------------------------------------------------------------------

/// netifd's interfaces (`network.interface dump`), `None` when it doesn't
/// answer.
pub async fn interface_dump(bus: &Bus) -> Option<Value> {
    bus.call("network.interface", "dump", &json!({})).await.ok()
}

/// A procd service's instances (`{}` when none).
pub async fn instances(bus: &Bus, name: &str) -> Value {
    let r: Option<Value> = bus
        .call("service", "list", &json!({ "name": name }))
        .await
        .ok();
    r.and_then(|r| r.get(name).and_then(|s| s.get("instances")).cloned())
        .filter(|i| !i.is_null())
        .unwrap_or_else(|| json!({}))
}

/// A tunnel's forwarder's procd instance.
pub fn forwarder_instance(name: &str) -> String {
    format!("dns_{name}")
}

/// Whether milkflint-vpn's `instances` say tunnel `name`'s forwarder runs.
pub fn forwarder_in(instances: &Value, name: &str) -> bool {
    loose_true(
        instances
            .get(forwarder_instance(name))
            .and_then(|d| d.get("running")),
    )
}

/// Some tunnel's forwarder (milkflint-vpn's instances `dns_<tunnel>`)
/// runs.
pub async fn any_forwarder_running(bus: &Bus) -> bool {
    instances(bus, "milkflint-vpn")
        .await
        .as_object()
        .is_some_and(|o| {
            o.iter()
                .any(|(k, v)| k.starts_with("dns_") && loose_true(v.get("running")))
        })
}

/// `zone_devices`: the inside zones' devices and the intercepted ones.
pub async fn zone_devices(bus: &Bus, cfg: &Configs) -> (Vec<Value>, Vec<Value>) {
    let dump = interface_dump(bus).await;
    let l3 = dns::l3_devices(cfg, dump.as_ref());
    dns::zone_devices(cfg, &l3)
}

/// The neighbours `ip neigh show dev <dev>` lists with a hardware address.
fn neighbours_on(root: &Root, dev: &str) -> Vec<String> {
    if dev.is_empty() || dev.contains('/') {
        return Vec::new();
    }
    let Some(ifindex) = root
        .read_line(format!("/sys/class/net/{dev}/ifindex"))
        .and_then(|i| i.parse::<i32>().ok())
    else {
        return Vec::new();
    };
    let mut all = netlink::neighbors(netlink::AF_INET).unwrap_or_default();
    all.extend(netlink::neighbors(netlink::AF_INET6).unwrap_or_default());
    all.iter()
        .filter(|n| n.ifindex == ifindex && n.listed_by_ip_neigh() && n.lladdr.is_some())
        .filter_map(|n| n.dst)
        .map(|d| {
            let bytes = match d {
                std::net::IpAddr::V4(a) => a.octets().to_vec(),
                std::net::IpAddr::V6(a) => a.octets().to_vec(),
            };
            inet::Ip::from_bytes(&bytes).map_or_else(|| d.to_string(), |ip| inet::ntop(&ip))
        })
        .collect()
}

/// The addresses of devices with these MACs (`conntrack.uc`'s
/// `addresses_of`), written as `ip` writes them.
fn addresses_of(root: &Root, macs: &[String]) -> Vec<String> {
    conntrack::addresses_of(root, macs)
        .iter()
        .map(|a| inet::canonical(a))
        .collect()
}

/// `vpn_device_addresses`: the addresses of the devices using tunnel `t`
/// now (`None`: every tunnel that's wanted), for cutting their
/// connections, sorted.
pub async fn vpn_device_addresses<R: Runner>(
    env: &Env<R>,
    bus: &Bus,
    cfg: &Configs,
    t: Option<&Tunnel>,
) -> Vec<String> {
    let dump = interface_dump(bus).await;
    let l3 = dns::l3_devices(cfg, dump.as_ref());
    let tunnels = t.map_or_else(|| cfg.wanted_tunnels(), |t| vec![t.clone()]);
    let mut out: BTreeSet<String> = BTreeSet::new();
    for tun in &tunnels {
        let m = dns::marked(cfg, &l3, tun);
        for macs in &m.macs {
            out.extend(addresses_of(&env.root, macs));
        }
        for (devs, skip) in &m.zones {
            let not: BTreeSet<String> = addresses_of(&env.root, skip).into_iter().collect();
            for d in devs.iter().filter_map(Value::as_str) {
                out.extend(
                    neighbours_on(&env.root, &d.replace('\'', ""))
                        .into_iter()
                        .filter(|a| !not.contains(a)),
                );
            }
        }
    }
    out.into_iter().collect()
}

/// A tunnel's forwarder's mode, from its watcher's state file.
pub fn forwarder_mode<R: Runner>(env: &Env<R>, cfg: &Configs, t: &Tunnel) -> Mode {
    dns::forwarder_mode(cfg, t, env.read(&t.state_file()).as_deref())
}

/// The tunnels whose forwarder runs, with their modes, when the account
/// the forwarders run as is there (else none can).
pub fn forwarders<R: Runner>(env: &Env<R>, cfg: &Configs) -> Vec<(Tunnel, Mode)> {
    let passwd = env.read(PASSWD).unwrap_or_default();
    if !dns::has_user(&passwd, milkflint_sys::vpn::FORWARDER_USER) {
        return Vec::new();
    }
    dns::forwarders(cfg, |t| env.read(&t.state_file()))
}

/// `clear_nft`: the forwarder's table gone.
pub async fn clear_nft<R: Runner>(env: &Env<R>) {
    drop(
        env.run(Env::<R>::nft(["delete", "table", "inet", dns::TABLE]))
            .await,
    );
}

/// `apply_nft`: the forwarders' table loaded, a redirect for each that
/// runs, or taken away.
///
/// Taken away when no forwarder runs; returns whether `nft` loaded it.
/// nft's own output goes to this process's when `pass` (the init script's
/// and hotplug's calls).
pub async fn apply_nft<R: Runner>(env: &Env<R>, bus: &Bus, cfg: &Configs, pass: bool) -> bool {
    let tunnels: Vec<Tunnel> = forwarders(env, cfg).into_iter().map(|(t, _)| t).collect();
    if tunnels.is_empty() {
        clear_nft(env).await;
        return false;
    }
    let (home, intercept) = zone_devices(bus, cfg).await;
    let text = dns::ruleset(&tunnels, &home, &intercept);
    let out = env.install_table(dns::NFT_FILE, &text).await;
    if pass && let Some(o) = &out {
        pass_output(o, true, true);
    }
    out.is_some_and(|o| o.success())
}

// ---- the object ----------------------------------------------------------------

#[derive(Debug)]
struct Obj<R: Runner> {
    env: Env<R>,
    /// dnsmasq's nftset answer, for the binary it asked (inode, size, time).
    nftset_seen: Mutex<Option<(String, bool)>>,
}

impl<R: Runner> Obj<R> {
    fn installed(&self) -> bool {
        self.env.root.is_executable(WG)
    }

    /// Whether dnsmasq was built with nftset, asked once per binary (only
    /// an answer that has its options in it is kept).
    async fn nftset(&self) -> bool {
        let Ok(md) = std::fs::metadata(self.env.root.path(DNSMASQ)) else {
            return false;
        };
        let key = format!("{}:{}:{}", md.ino(), md.size(), md.mtime());
        let seen = milkflint_core::lock(&self.nftset_seen).clone();
        if let Some((k, v)) = seen
            && k == key
        {
            return v;
        }
        let out = self.env.output(Cmd::new(DNSMASQ).arg("--version")).await;
        let value = out.contains(" nftset");
        if out.contains("Compile time options") {
            *milkflint_core::lock(&self.nftset_seen) = Some((key, value));
        }
        value
    }

    /// `wg genkey` or `wg genpsk`, if it gave a key.
    async fn new_key(&self, cmd: &str) -> Option<SecretString> {
        let out = Zeroizing::new(self.env.output(Cmd::new(WG).arg(cmd)).await);
        let k = uc::trim(&out);
        model::is_key(k).then(|| SecretString::new(k.to_owned()))
    }

    /// A private key's public key (`wg pubkey`, the key on its stdin).
    async fn public_key(&self, private_key: &SecretString) -> Option<String> {
        let mut input = Zeroizing::new(private_key.expose().as_bytes().to_vec());
        input.push(b'\n');
        let out = self
            .env
            .output(
                Cmd::new(WG)
                    .arg("pubkey")
                    .stdin(std::mem::take(&mut *input)),
            )
            .await;
        let k = uc::trim(&out);
        model::is_key(k).then(|| k.to_owned())
    }
}

/// Every client tunnel as the page sees it, `{ <tunnel>: { kind, slot,
/// on, wanted, killswitch, state, forwarder } }`: `state` its watcher's
/// verdict (`null` without one), `forwarder` its DNS forwarder running.
pub fn tunnels_status<R: Runner>(env: &Env<R>, cfg: &Configs, instances: &Value) -> Value {
    let mut out = serde_json::Map::new();
    for t in cfg.tunnels() {
        let state = model::tunnel_state(env.read(&t.state_file()).as_deref());
        let v = json!({
            "kind": t.kind.as_str(),
            "slot": t.slot,
            "on": cfg.on(&t),
            "wanted": cfg.wanted(&t),
            "killswitch": cfg.killswitch(&t),
            "state": state,
            "forwarder": forwarder_in(instances, &t.name),
        });
        drop(out.insert(t.name, v));
    }
    Value::Object(out)
}

async fn status<R: Runner>(s: Arc<Obj<R>>, bus: &Bus) -> Result<Value, HandlerError> {
    let cfg = s.env.configs();
    let inst = instances(bus, "milkflint-vpn").await;
    let tunnels = tunnels_status(&s.env, &cfg, &inst);
    // wg_out's watcher's, for the readers from before there were several
    let tunnel = model::tunnel_state(
        s.env
            .read(&milkflint_sys::vpn::state_file(IFACE))
            .as_deref(),
    );
    let now = s.env.now();
    if !s.installed() {
        return Ok(json!({
            "installed": false, "now": now, "interfaces": [], "tunnel": tunnel, "tunnels": tunnels,
            "nftset": s.nftset().await
        }));
    }
    let dump = Zeroizing::new(
        s.env
            .output(Cmd::new(WG).args(["show", "all", "dump"]))
            .await,
    );
    let interfaces = model::interfaces(&dump);
    Ok(json!({
        "installed": true, "now": now, "interfaces": interfaces, "tunnel": tunnel, "tunnels": tunnels,
        "nftset": s.nftset().await
    }))
}

async fn keys<R: Runner>(s: Arc<Obj<R>>) -> Result<Value, HandlerError> {
    if !s.installed() {
        return Ok(json!({ "error": "not installed" }));
    }
    let private_key = s.new_key("genkey").await;
    let preshared_key = s.new_key("genpsk").await;
    let public = match &private_key {
        Some(k) => s.public_key(k).await,
        None => None,
    };
    match (private_key, public, preshared_key) {
        (Some(private_key), Some(public_key), Some(preshared_key)) => Ok(json!({
            "private_key": private_key.expose(),
            "public_key": public_key,
            "preshared_key": preshared_key.expose(),
        })),
        _ => Ok(json!({ "error": "wg failed" })),
    }
}

async fn pubkey<R: Runner>(s: Arc<Obj<R>>, args: PubkeyArgs) -> Result<Value, HandlerError> {
    let Some(k) = args
        .private_key
        .filter(|k| s.installed() && model::is_key(k.expose()))
    else {
        return Ok(json!({ "public_key": null }));
    };
    Ok(json!({ "public_key": s.public_key(&k).await }))
}

/// `udp_ports` and `tcp_ports`: the ports of `/proc/net/<proto>` and its
/// `6` table that `ports` picks.
fn ports_in_use<R: Runner>(s: &Obj<R>, proto: &str, ports: fn(&[&str]) -> Vec<u16>) -> Value {
    let v4 = s
        .env
        .read(&format!("/proc/net/{proto}"))
        .unwrap_or_default();
    let v6 = s
        .env
        .read(&format!("/proc/net/{proto}6"))
        .unwrap_or_default();
    json!({ "ports": ports(&[&v4, &v6]) })
}

/// The object, its files and programs under `env`.
pub fn objects<R: Runner + 'static>(env: Env<R>) -> Vec<Object> {
    let state = Arc::new(Obj {
        env,
        nftset_seen: Mutex::new(None),
    });
    vec![
        Object::new("milkflint.vpn")
            .method_on(&state, "status", NO_ARGS, |s, c: Call, (): ()| async move {
                status(s, c.bus()).await
            })
            .method_on(&state, "keys", NO_ARGS, |s, _: Call, (): ()| keys(s))
            .method_on(&state, "pubkey", wire::PUBKEY, |s, _: Call, a| pubkey(s, a))
            .method_on(&state, "udp_ports", NO_ARGS, |s, _: Call, (): ()| {
                std::future::ready(Ok::<_, HandlerError>(ports_in_use(
                    &s,
                    "udp",
                    model::udp_ports,
                )))
            })
            .method_on(&state, "tcp_ports", NO_ARGS, |s, _: Call, (): ()| {
                std::future::ready(Ok::<_, HandlerError>(ports_in_use(
                    &s,
                    "tcp",
                    model::tcp_ports,
                )))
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
