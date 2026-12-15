//! `vpn-watch`: a VPN client tunnel's watcher (`bin/vpn-watch`).
//!
//! Run as procd instance `watch_<tunnel>` of `/etc/init.d/milkflint-vpn`
//! (`vpn-watch run <tunnel>`) while that tunnel is on with devices marked
//! for it: one each, so two tunnels never wait on each other. Every
//! [`INTERVAL`] it:
//!
//! 1. samples the tunnel (`wg show <tunnel> dump`, or an OpenVPN device's
//!    byte counters in `/sys/class/net/<tunnel>/statistics`) and netifd's up
//!    flag for it;
//! 2. judges, and when suspect or down sends one probe through the tunnel
//!    (a DNS query, `SO_MARK` with the tunnel's mark + `SO_BINDTODEVICE
//!    <tunnel>`) and samples again after it, for the probe's window; a
//!    working tunnel's own DNS is also asked every [`DNS_CHECK`], for
//!    `dns_ok` only;
//! 3. steps the state, and writes its state file
//!    (`/var/run/milkflint/vpn-tunnel-<tunnel>.json`) whenever what it says
//!    differs from the file;
//! 4. on a change, in this order, so no lookup ever reaches the router's
//!    own DNS on the way: going down (or the kill switch changed while
//!    down) loads table `inet milkflint_vpn_down_<tunnel>`; the state file;
//!    milkflint-vpn reloaded so the forwarder's mode follows (a failed
//!    reload is tried again at the next check); back up, only now the
//!    table goes; AdGuard Home's monitor told (SIGHUP); the tunnel's
//!    devices' connections cut as ruled, and one line logged.
//!
//! While down it keeps the table in step with the inside interfaces and the
//! kill switch, and loads it again when it's gone. It fails closed: at start
//! it resumes down when the state file says down or the table is there (a
//! respawn), rebuilding the table in one nft transaction. `wg_out`'s
//! watcher takes over the single tunnel's state file and table from before
//! there were several (`vpn-tunnel.json`, `inet milkflint_vpn_down`) the
//! same way, and removes them once its own table stands in for them. Only
//! the init script (`vpn-watch tidy`) removes a table and state file of a
//! tunnel no longer watched.
//!
//! A SIGTERM ends it at once, as the ucode's default SIGTERM did; what it
//! started (a reload, nft) finishes on its own.
//!
//! ```text
//! vpn-watch run <tunnel>              the loop
//! vpn-watch probe [tunnel] [server]   one probe now, printed as JSON
//! vpn-watch wanted                    the tunnels to watch, one a line
//! vpn-watch tidy [all]                the unwatched tunnels' tables go
//! ```

use std::future::Future;
use std::net::SocketAddr;
use std::os::unix::fs::MetadataExt as _;
use std::time::Duration;

use milkflint_core::{inet, ucjson};
use milkflint_sys::vpn;
use milkflint_sys::{Cmd, Runner, udp};
use milkflint_ubus::Bus;
use serde_json::{Value, json};

use super::dns::Configs;
use super::model::{
    self, DNS_CHECK, IFACE, INTERVAL, Kind, LEGACY_DOWN_TABLE, LEGACY_STATE_FILE, PROBE_TIMEOUT,
    Plan, Sample, Side, State, TableAction, Tunnel, loose_true,
};
use super::service::{self, Env, INIT, RUN_DIR, WG};

/// The configs whose change makes it read them again.
const CONFIGS: [&str; 5] = ["network", "firewall", "milkflint", "dhcp", "openvpn"];
/// milkflint-vpn's reload, at most.
const RELOAD_TIMEOUT: Duration = Duration::from_secs(60);

/// Where a tunnel's down table goes for diagnostics.
pub fn table_file(name: &str) -> String {
    format!("{RUN_DIR}/vpn-down-{name}.nft")
}

/// Sends a probe: whether `server` answered query `id` within
/// [`PROBE_TIMEOUT`], asked through `tun`.
pub trait Prober: Send + Sync {
    /// One probe.
    fn probe(&self, tun: &Tunnel, server: &str, id: u16) -> impl Future<Output = bool> + Send;
}

/// The probe through the tunnel: marked for the tunnel's routing rules and
/// bound to its device, so with the device gone it fails and is never
/// answered over the WAN.
#[derive(Debug, Clone, Copy, Default)]
pub struct TunnelProbe;

/// `server`'s DNS port, when it's an address of the family its text
/// chooses (a colon: IPv6).
fn dns_addr(server: &str) -> Option<SocketAddr> {
    match inet::pton(server)? {
        inet::Ip::V6(b) if server.contains(':') => Some(SocketAddr::from((b, 53))),
        inet::Ip::V4(b) if !server.contains(':') => Some(SocketAddr::from((b, 53))),
        inet::Ip::V4(_) | inet::Ip::V6(_) => None,
    }
}

/// Waits up to [`PROBE_TIMEOUT`] for the reply to query `id`.
async fn await_reply(sock: &tokio::net::UdpSocket, id: u16) -> bool {
    let start = tokio::time::Instant::now();
    let end = start
        .checked_add(Duration::from_secs(PROBE_TIMEOUT))
        .unwrap_or(start);
    let mut buf = vec![0_u8; 1500];
    loop {
        let left = end.saturating_duration_since(tokio::time::Instant::now());
        if left.as_millis() == 0 {
            return false;
        }
        match tokio::time::timeout(left, sock.recv(&mut buf)).await {
            Ok(Ok(n)) => {
                if model::probe_reply(buf.get(..n).unwrap_or_default(), id) {
                    return true;
                }
            }
            Ok(Err(_)) | Err(_) => return false,
        }
    }
}

impl Prober for TunnelProbe {
    async fn probe(&self, tun: &Tunnel, server: &str, id: u16) -> bool {
        let Some(to) = dns_addr(server) else {
            return false;
        };
        let Ok(std_sock) = udp::marked(&to, tun.mark(), &tun.name) else {
            return false;
        };
        let Ok(sock) = tokio::net::UdpSocket::from_std(std_sock) else {
            return false;
        };
        if sock.send_to(&model::probe_query(id), to).await.is_err() {
            return false;
        }
        await_reply(&sock, id).await
    }
}

/// A query to `server` port `port` with no mark and no device, as the
/// ui-test checks the probe's packet against a resolver.
pub async fn plain_probe(server: &str, port: u16, id: u16) -> bool {
    let Some(ip) = inet::pton(server) else {
        return false;
    };
    let to = match ip {
        inet::Ip::V4(b) => SocketAddr::from((b, port)),
        inet::Ip::V6(b) => SocketAddr::from((b, port)),
    };
    let bind = if to.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
    let Ok(sock) = tokio::net::UdpSocket::bind(bind).await else {
        return false;
    };
    if sock.send_to(&model::probe_query(id), to).await.is_err() {
        return false;
    }
    await_reply(&sock, id).await
}

/// The watcher: what it knows between its checks.
#[derive(Debug)]
pub struct Watcher<R: Runner, P: Prober> {
    env: Env<R>,
    bus: Bus,
    prober: P,
    // the tunnel watched (its kind and slot as its configs last said)
    tun: Tunnel,
    st: State,
    dns_ok: Option<bool>,
    hist: Vec<Sample>,
    nprobe: u64,
    dns_due: i64,
    next_id: u16,
    // the config, read again when a file in /etc/config changes
    conf_key: Option<String>,
    cfg: Configs,
    ks: bool,
    servers: Option<Vec<String>>,
    // the kill switch at the last check, and the down table it loaded
    last_ks: bool,
    table_text: Option<String>,
    owed: Owed,
    // wg_out's: the single tunnel's table or state file is still there
    legacy: bool,
}

/// A reload of milkflint-vpn still owed (the last one failed or timed
/// out), and whether the failing table load and reload have been logged.
#[derive(Debug, Clone, Copy, Default)]
struct Owed {
    reload: bool,
    load_failing: bool,
    reload_failing: bool,
}

/// `clock(true)[1] & 0xffff`: a probe id to start from.
fn first_id<R: Runner>(env: &Env<R>) -> u16 {
    u16::try_from(env.clock.monotonic().subsec_nanos() & 0xffff).unwrap_or(0)
}

impl<R: Runner, P: Prober> Watcher<R, P> {
    /// A watcher of `tun` that hasn't read anything yet.
    pub fn new(env: Env<R>, bus: Bus, prober: P, tun: Tunnel) -> Self {
        let now = env.now();
        let next_id = first_id(&env);
        Self {
            env,
            bus,
            prober,
            tun,
            st: model::start(now),
            dns_ok: None,
            hist: Vec::new(),
            nprobe: 0,
            dns_due: 0,
            next_id,
            conf_key: None,
            cfg: Configs::default(),
            ks: false,
            servers: None,
            last_ks: false,
            table_text: None,
            owed: Owed::default(),
            legacy: false,
        }
    }

    /// The tunnel it watches.
    pub const fn tunnel(&self) -> &Tunnel {
        &self.tun
    }

    /// Its state now.
    pub const fn state(&self) -> &State {
        &self.st
    }

    /// `dns_ok` now.
    pub const fn dns_ok(&self) -> Option<bool> {
        self.dns_ok
    }

    /// The configs (and an OpenVPN tunnel's runtime file) read again when
    /// one of their files changed; the tunnel's kind and slot follow them
    /// while it's still there.
    pub fn refresh(&mut self) {
        let mut key = String::new();
        let runtime = vpn::runtime_file(&self.tun.name);
        let files = CONFIGS
            .iter()
            .map(|f| format!("/etc/config/{f}"))
            .chain(std::iter::once(runtime));
        for f in files {
            let md = std::fs::metadata(self.env.root.path(f)).ok();
            key.push_str(&md.map_or_else(
                || "null:null:null ".to_owned(),
                |m| format!("{}:{}:{} ", m.ino(), m.mtime(), m.size()),
            ));
        }
        if self.conf_key.as_deref() == Some(key.as_str()) {
            return;
        }
        self.conf_key = Some(key);
        self.cfg = self.env.configs();
        if let Some(t) = self.cfg.tunnel(&self.tun.name) {
            self.tun = t;
        }
        self.ks = self.cfg.killswitch(&self.tun);
        let servers = self.cfg.vpn_dns_servers(&self.tun);
        if servers != self.servers {
            self.dns_ok = None;
            self.dns_due = 0;
        }
        self.servers = servers;
    }

    async fn wg_dump(&self) -> String {
        self.env
            .output(
                Cmd::new(WG)
                    .args(["show", &self.tun.name, "dump"])
                    .keep_on_drop(),
            )
            .await
    }

    async fn iface_up(&self) -> bool {
        let r: Option<Value> = self
            .bus
            .call(
                &format!("network.interface.{}", self.tun.name),
                "status",
                &json!({}),
            )
            .await
            .ok();
        loose_true(r.as_ref().and_then(|r| r.get("up")))
    }

    /// An OpenVPN device's byte counters (rx, tx); `None` without the
    /// device.
    fn dev_counters(&self) -> Option<(i64, i64)> {
        let at = |c: &str| {
            self.env
                .root
                .read_line(format!("/sys/class/net/{}/statistics/{c}", self.tun.name))
                .and_then(|v| v.trim().parse::<i64>().ok())
                .filter(|v| *v >= 0)
        };
        Some((at("rx_bytes")?, at("tx_bytes")?))
    }

    /// The tunnel now, netifd's up flag as given.
    async fn sample_now(&self, iface_up: bool, now: i64) -> Sample {
        match self.tun.kind {
            Kind::WireGuard => {
                let dump = self.wg_dump().await;
                model::sample(&self.tun.name, Some(&dump), iface_up, now)
            }
            Kind::OpenVpn => model::sample_dev(self.dev_counters(), iface_up, now),
        }
    }

    /// A probe and its window: (the DNS replied, the tunnel answered).
    async fn probe_window(&mut self, server: &str, before: &Sample) -> (bool, bool) {
        self.next_id = self.next_id.wrapping_add(1);
        let replied = self.prober.probe(&self.tun, server, self.next_id).await;
        let after = self.sample_now(before.up_if, self.env.now()).await;
        (
            replied,
            model::answered(Some(before), Some(&after), replied),
        )
    }

    /// The state file, whenever what it says differs from the file there.
    fn save(&self) {
        let text = model::state_text(&self.st, self.dns_ok);
        let file = self.tun.state_file();
        if self.env.read(&file).as_deref() == Some(text.as_str()) {
            return;
        }
        self.env.mkdir(RUN_DIR, 0o755);
        drop(self.env.root.write_atomic(&file, text.as_bytes(), 0o644));
    }

    async fn table_for(&self, on: bool) -> String {
        let direct = self.cfg.direct(None);
        let (home, _) = service::zone_devices(&self.bus, &self.cfg).await;
        model::down_ruleset(&self.tun, on, &home, direct.len())
    }

    /// The down table, replacing any loaded one in the same transaction. A
    /// failure is logged once (with nft's own words, on stderr) and tried
    /// again at each check, quietly, until it loads.
    async fn load_table(&mut self, text: &str) {
        let file = table_file(&self.tun.name);
        let table = self.tun.down_table();
        let out = self.env.install_table(&file, text).await;
        if let Some(o) = &out {
            service::pass_output(o, true, !self.owed.load_failing);
        }
        if out.is_some_and(|o| o.success()) {
            self.table_text = Some(text.to_owned());
            if self.owed.load_failing {
                self.env
                    .log(&format!(
                        "the VPN's down table (inet {table}) loaded at last"
                    ))
                    .await;
            }
            self.owed.load_failing = false;
            return;
        }
        self.table_text = None;
        if !self.owed.load_failing {
            self.env
                .log(&format!(
                    "couldn't load the VPN's down table (inet {table}); trying again every {INTERVAL} s"
                ))
                .await;
        }
        self.owed.load_failing = true;
    }

    async fn delete_table(&mut self) {
        let table = self.tun.down_table();
        // Keep an unknown table pending after a failed cleanup. A
        // subsequent down transition must replace it from scratch.
        self.table_text = if self
            .env
            .ok(Env::<R>::nft(["destroy", "table", "inet", &table]))
            .await
        {
            None
        } else {
            Some(String::new())
        };
    }

    async fn table_there(&self) -> bool {
        table_loaded(&self.env, &self.tun.down_table()).await
    }

    /// `wg_out`'s: the single tunnel's down table and state file go, once
    /// its own state stands in for them (up, or its own table loaded).
    async fn retire_legacy(&mut self) {
        if !self.legacy || (!self.st.up && self.table_text.as_deref().is_none_or(str::is_empty)) {
            return;
        }
        if !self
            .env
            .ok(Env::<R>::nft([
                "destroy",
                "table",
                "inet",
                LEGACY_DOWN_TABLE,
            ]))
            .await
        {
            return;
        }
        drop(std::fs::remove_file(self.env.root.path(LEGACY_STATE_FILE)));
        self.legacy = false;
    }

    /// milkflint-vpn reloaded, so the forwarder's mode follows the state
    /// file; one that fails or times out is owed, and tried again at the
    /// next check.
    async fn reload(&mut self) {
        let cmd = Cmd::new(INIT)
            .arg("reload")
            .timeout(RELOAD_TIMEOUT)
            .keep_on_drop();
        let out = self.env.run(cmd).await;
        if let Some(o) = &out {
            service::pass_output(o, true, true);
        }
        self.owed.reload = !out.is_some_and(|o| o.success());
        if self.owed.reload && !self.owed.reload_failing {
            self.env
                .log(&format!(
                    "couldn't reload milkflint-vpn for the DNS forwarder's mode; trying again every {INTERVAL} s"
                ))
                .await;
        } else if !self.owed.reload && self.owed.reload_failing {
            self.env.log("milkflint-vpn reloaded at last").await;
        }
        self.owed.reload_failing = self.owed.reload;
    }

    /// AdGuard Home's monitor reads the state file again at once (its
    /// SIGHUP); nothing if it isn't running.
    async fn tell_agh(&self) {
        let args = json!({ "name": "milkflint-adguardhome", "instance": "monitor", "signal": 1 });
        drop(self.bus.call::<_, Value>("service", "signal", &args).await);
    }

    /// Carries on from the state file, or from the table left by a watcher
    /// that died: down, failing closed. `wg_out`'s also from the single
    /// tunnel's, from before there were several.
    pub async fn resume(&mut self, now: i64) {
        let own_state = self.env.read(&self.tun.state_file());
        let (old_state, old_table) = if self.tun.name == IFACE {
            (
                self.env.read(LEGACY_STATE_FILE),
                table_loaded(&self.env, LEGACY_DOWN_TABLE).await,
            )
        } else {
            (None, false)
        };
        self.legacy = old_state.is_some() || old_table;
        let saved = own_state
            .or(old_state)
            .and_then(|t| ucjson::parse(&t).ok())
            .unwrap_or(Value::Null);
        let own_table = self.table_there().await;
        let has_table = own_table || old_table;
        self.last_ks = self.ks;
        if let Some((st, dns_ok)) = model::resumed(&saved, has_table, now) {
            self.st = st;
            if dns_ok.is_some() {
                self.dns_ok = dns_ok;
            }
            if has_table {
                // the kill switch it was loaded for: the "on" table has the dstnat chain
                let table = if own_table {
                    self.tun.down_table()
                } else {
                    LEGACY_DOWN_TABLE.to_owned()
                };
                self.last_ks = self
                    .env
                    .ok(Env::<R>::nft(["list", "chain", "inet", &table, "dstnat"]))
                    .await;
                // rebuilt at the first check
                self.table_text = Some(String::new());
            }
            // the forwarder's mode, at the first check: the old watcher may
            // have died between the state file and its reload
            self.owed.reload = true;
            let since = milkflint_core::uc::template(Some(&self.st.since));
            let name = &self.tun.name;
            self.env
                .log(&format!(
                    "the VPN tunnel watcher started while {name} was down (since {since}): its devices' rules stay until it answers again"
                ))
                .await;
        } else {
            self.st = model::start(now);
        }
        self.save();
    }

    /// One check.
    pub async fn check(&mut self) {
        let was_dns = self.dns_ok;
        self.refresh();
        let now = self.env.now();
        let up = self.iface_up().await;
        let cur = self.sample_now(up, now).await;
        self.hist.push(cur.clone());
        let suspect = model::judge(&mut self.hist, now);
        let counted = suspect.is_some() || !self.st.up;
        let (mut replied, mut answered, mut server) = (None, false, None);
        if counted || (self.servers.is_some() && now >= self.dns_due) {
            let s = model::probe_server(self.servers.as_deref(), self.nprobe);
            self.nprobe = self.nprobe.wrapping_add(1);
            let (r, a) = self.probe_window(&s, &cur).await;
            answered = a;
            if self.servers.is_some() {
                replied = Some(r);
                self.dns_due = now.saturating_add(DNS_CHECK);
            }
            server = Some(s);
        }
        let was = self.st.clone();
        self.st = model::step(
            &was,
            &model::Event {
                suspect,
                probed: counted,
                answered,
                now,
            },
        );
        self.dns_ok = model::dns_state(
            self.dns_ok,
            self.servers.is_some(),
            replied,
            answered || (suspect.is_none() && self.st.up),
        );
        let a = model::plan(
            Side {
                up: was.up,
                ks: self.last_ks,
            },
            Side {
                up: self.st.up,
                ks: self.ks,
            },
        );
        self.last_ks = self.ks;
        self.act(a, &was, was_dns, server.as_deref(), now).await;
    }

    /// What a check's plan does, in order, and its log lines.
    async fn act(
        &mut self,
        a: Plan,
        was: &State,
        was_dns: Option<bool>,
        server: Option<&str>,
        now: i64,
    ) {
        // going down, or the kill switch changed while down: the new table first
        match a.table {
            Some(t @ (TableAction::On | TableAction::Off)) => {
                let text = self.table_for(t == TableAction::On).await;
                self.load_table(&text).await;
            }
            _ if !self.st.up => {
                // still down: follow the inside interfaces, load it again
                // after a failed load, and put it back when something took
                // it away (a firewall flush, by hand)
                let text = self.table_for(self.ks).await;
                if self.table_text.as_deref() != Some(text.as_str()) {
                    self.load_table(&text).await;
                } else if !self.table_there().await {
                    let table = self.tun.down_table();
                    self.env
                        .log(&format!(
                            "the VPN's down table (inet {table}) was gone while the tunnel is down: loading it again"
                        ))
                        .await;
                    self.load_table(&text).await;
                }
            }
            _ => {}
        }
        self.save();
        if a.reload || self.owed.reload {
            self.reload().await;
        }
        // back up: the table goes only now, with the forwarder back in its
        // normal mode behind its own redirect
        if self.st.up && (a.table == Some(TableAction::Delete) || self.table_text.is_some()) {
            if self.owed.reload {
                self.table_text = Some(String::new());
            } else {
                self.delete_table().await;
            }
        }
        if a.table.is_some() {
            self.tell_agh().await;
        }
        if !self.owed.reload {
            self.retire_legacy().await;
        }
        let cuts = if a.cut {
            let addrs =
                service::vpn_device_addresses(&self.env, &self.bus, &self.cfg, Some(&self.tun))
                    .await;
            let n = milkflint_sys::conntrack::cut(&self.env.root, &addrs);
            format!(
                "; the connections of {n} device address{} cut",
                if n == 1 { "" } else { "es" }
            )
        } else {
            String::new()
        };
        self.log_change(a, was, &cuts, now).await;
        self.log_dns(was_dns, server).await;
    }

    async fn log_change(&self, a: Plan, was: &State, cuts: &str, now: i64) {
        let ks = self.ks;
        let name = &self.tun.name;
        if was.up && !self.st.up {
            let reason = milkflint_core::uc::template(Some(&self.st.reason));
            let how = if ks {
                "kill switch on, its devices stay off the internet and only the direct sites' names answer"
            } else {
                "its devices go out directly, with this router's DNS"
            };
            self.env
                .log(&format!(
                    "the VPN tunnel {name} is down ({reason}): {how}{cuts}"
                ))
                .await;
        } else if !was.up && self.st.up {
            let after = model::seconds_since(now, &was.since);
            self.env
                .log(&format!(
                    "the VPN tunnel {name} is up again after {after} s{cuts}"
                ))
                .await;
        } else if a.table.is_some() {
            let (state, how) = if ks {
                ("on", "its devices are held off the internet")
            } else {
                ("off", "its devices go out directly")
            };
            self.env
                .log(&format!(
                    "the kill switch was turned {state} while the VPN tunnel {name} is down: {how}{cuts}"
                ))
                .await;
        }
    }

    async fn log_dns(&self, was_dns: Option<bool>, server: Option<&str>) {
        let name = &self.tun.name;
        if self.dns_ok == Some(false) && was_dns != Some(false) {
            let server = server.unwrap_or("null");
            self.env
                .log(&format!(
                    "the VPN's DNS ({server}) isn't answering, though {name} is up"
                ))
                .await;
        } else if self.dns_ok == Some(true) && was_dns == Some(false) {
            self.env
                .log(&format!("{name}'s VPN DNS answers again"))
                .await;
        }
    }

    /// Checks every [`INTERVAL`] (from one check's start to the next's, at
    /// least 100 ms apart), for ever.
    async fn forever(&mut self) {
        loop {
            let t0 = self.env.clock.monotonic();
            self.check().await;
            let spent = self.env.clock.monotonic().saturating_sub(t0);
            let wait = Duration::from_secs(INTERVAL.unsigned_abs())
                .saturating_sub(spent)
                .max(Duration::from_millis(100));
            tokio::time::sleep(wait).await;
        }
    }

    /// Reads the configs, resumes, and checks until `stop`.
    pub async fn run(mut self, stop: impl Future<Output = ()>) {
        let work = async {
            self.refresh();
            let now = self.env.now();
            self.resume(now).await;
            self.forever().await;
        };
        tokio::select! {
            () = work => {}
            () = stop => {}
        }
    }
}

/// Whether table `inet <name>` is loaded.
async fn table_loaded<R: Runner>(env: &Env<R>, name: &str) -> bool {
    env.ok(Env::<R>::nft(["-t", "list", "table", "inet", name]))
        .await
}

/// The daemon on the router, for tunnel `name`, until `stop`. A name its
/// configs don't have (yet) is waited for, quietly.
pub async fn run(bus: &Bus, name: &str, stop: impl Future<Output = ()>) {
    let env = Env::system();
    let work = async {
        let tun = loop {
            if let Some(t) = env.configs().tunnel(name) {
                break t;
            }
            tokio::time::sleep(Duration::from_secs(INTERVAL.unsigned_abs())).await;
        };
        Watcher::new(env.clone(), bus.clone(), TunnelProbe, tun)
            .run(std::future::pending())
            .await;
    };
    tokio::select! {
        () = work => {}
        () = stop => {}
    }
}

/// `vpn-watch probe [tunnel] [server]`: one probe through `tun` now.
///
/// Its server: the given one, else the first of its VPN's DNS or 1.1.1.1;
/// with the window's samples, printed as `{ server, dns, answered, ms }`.
pub async fn probe_once<R: Runner, P: Prober>(
    env: &Env<R>,
    bus: &Bus,
    prober: P,
    tun: Tunnel,
    server: Option<String>,
) -> String {
    let server = server
        .unwrap_or_else(|| model::probe_server(env.configs().vpn_dns_servers(&tun).as_deref(), 0));
    let mut w = Watcher::new(env.clone(), bus.clone(), prober, tun);
    let t0 = env.clock.monotonic();
    let up = w.iface_up().await;
    let before = w.sample_now(up, env.now()).await;
    let (replied, answered) = w.probe_window(&server, &before).await;
    let ms = env.clock.monotonic().saturating_sub(t0).as_millis();
    let v = json!({ "server": server, "dns": replied, "answered": answered, "ms": u64::try_from(ms).unwrap_or(u64::MAX) });
    format!("{}\n", ucjson::to_string(&v))
}

/// What `vpn-watch tidy` took away: the tables deleted and the files
/// removed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tidied {
    /// `inet` tables.
    pub tables: Vec<String>,
    /// Files under [`RUN_DIR`].
    pub files: Vec<String>,
    /// Routing tables an OpenVPN tunnel's "no IPv6" route went from.
    pub routes: Vec<u32>,
}

/// `vpn-watch tidy [all]`: the down tables and state files of tunnels not
/// watched go (`all`: every one's).
///
/// So nothing stale stays loaded. The single tunnel's from before there
/// were several go too, unless `wg_out`'s watcher runs to take them over
/// (it removes them itself).
pub async fn tidy<R: Runner>(env: &Env<R>, all: bool) -> Tidied {
    let watched: Vec<String> = if all {
        Vec::new()
    } else {
        env.configs()
            .wanted_tunnels()
            .into_iter()
            .map(|t| t.name)
            .collect()
    };
    let keep_legacy = watched.iter().any(|n| n == IFACE);
    let mut done = Tidied::default();
    let listed = env.output(Env::<R>::nft(["list", "tables"])).await;
    let prefix = format!("{LEGACY_DOWN_TABLE}_");
    for line in listed.split('\n') {
        let Some(name) = line.trim().strip_prefix("table inet ") else {
            continue;
        };
        let stale = name.strip_prefix(&prefix).map_or_else(
            || name == LEGACY_DOWN_TABLE && !keep_legacy,
            |t| vpn::is_tunnel_name(t) && !watched.iter().any(|w| w == t),
        );
        if stale
            && env
                .ok(Env::<R>::nft(["delete", "table", "inet", name]))
                .await
        {
            done.tables.push(name.to_owned());
        }
    }
    for f in env.root.list(RUN_DIR) {
        let tunnel = f
            .strip_prefix("vpn-tunnel-")
            .and_then(|r| r.strip_suffix(".json"))
            .or_else(|| {
                f.strip_prefix("vpn-down-")
                    .and_then(|r| r.strip_suffix(".nft"))
            });
        let stale = tunnel.map_or_else(
            || (f == "vpn-tunnel.json" || f == "vpn-down.nft") && !keep_legacy,
            |t| vpn::is_tunnel_name(t) && !watched.iter().any(|w| w == t),
        );
        if stale && std::fs::remove_file(env.root.path(format!("{RUN_DIR}/{f}"))).is_ok() {
            done.files.push(f);
        }
    }
    // an OpenVPN server's "no IPv6" route (ovpn-event's) left in the table
    // of a slot no OpenVPN tunnel that's on has now: gone before a tunnel
    // given that slot finds its devices' IPv6 turned away
    let cfg = env.configs();
    let kept: Vec<u32> = cfg
        .tunnels()
        .into_iter()
        .filter(|t| t.kind == Kind::OpenVpn && cfg.on(t))
        .map(|t| t.table())
        .collect();
    let listed6 = env
        .output(Cmd::new(IP).args(["-6", "route", "show", "table", "all", "type", "unreachable"]))
        .await;
    for table in vpn::no_ipv6_tables(&listed6) {
        if !kept.contains(&table)
            && env
                .ok(Cmd::new(IP).args(vpn::no_ipv6_route("del", table)))
                .await
        {
            done.routes.push(table);
        }
    }
    done.tables.sort();
    done.files.sort();
    done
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
    clippy::too_many_lines,
    reason = "tests"
)]
mod tests;
