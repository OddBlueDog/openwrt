//! `adguardhome-monitor`: the devices' DNS to AdGuard Home while it answers.
//!
//! Run by `/etc/init.d/milkflint-adguardhome`. While AdGuard Home answers, its nftables table sends the devices' DNS lookups
//! to it. While it starts (it hasn't answered yet) the table is gone and
//! dnsmasq answers them, unfiltered. Once it has answered, a check with no
//! answer either takes the table out too (`milkflint.adguardhome.fallback`
//! '1': the household keeps DNS) or leaves it in (the default): lookups
//! fail until it's back, and nothing gets through unfiltered.
//!
//! Every `TICK` (500 ms) it asks AdGuard Home its health-check name, twice unless
//! nothing listens on its port (as after a crash). It keeps AdGuard Home's
//! clients for the devices sent through each VPN tunnel and for Device control's
//! `SafeSearch` people, starts AdGuard Home again after procd gave up on it,
//! moves its web interface with the router's home address, and keeps its
//! state in `STATE` for the page and the Dashboard:
//!
//! ```text
//! { state: "starting" | "active" | "fallback" | "blocking", since, reason,
//!   checked, home, intercept, restarts, vpn, answered, devctl }
//! ```
//!
//! `vpn` is `{ <tunnel>: { state, mark, port, source, ids, skip, conflicts } }`
//! for the tunnels with devices, in priority order.
//!
//! The same rules, timings, files, commands and log lines as the ucode it
//! replaces (`features/adguardhome/bin/adguardhome-monitor`).

mod clients;

use std::future::Future;
use std::os::unix::fs::MetadataExt as _;
use std::time::Duration;

use milkflint_core::{uc, ucjson};
use milkflint_sys::{Runner, SystemRunner, uci, vpn};
use milkflint_ubus::Bus;
use serde_json::{Map, Value, json};
use tokio::signal::unix::{SignalKind, signal};

use super::api::{self, Alive};
use super::model::{self, AGH_INIT, CONFIG, PAUSE, PAUSE_MAX_S, QUERYLOG_DIR, STATE, TABLE};
use super::service::{Env, RUN, time_of};
use super::yaml::{self, Repl};
use crate::redirect::{self, Previous};

/// How often it checks.
const TICK: Duration = Duration::from_millis(500);
/// The state file at least this often (else when it changes).
const SAVE_EVERY_S: i64 = 5;
/// The zones read again this often.
const ZONES_EVERY_S: i64 = 30;
/// It may take this long to load its lists after a start.
const LOADING_S: i64 = 120;
/// Started again this long after it stopped.
const RETRY_S: i64 = 300;
/// ... while devices' lookups fail.
const BLOCK_RETRY_S: i64 = 30;
/// The VPN tunnels' clients kept up this often.
const VPN_EVERY_S: i64 = 10;
/// ... and this often while it doesn't take one.
const REFUSED_EVERY_S: i64 = 5;
/// Its RAM query log's size checked this often.
const QUERYLOG_EVERY_S: i64 = 30;
/// One mebibyte in bytes.
const MIB: u64 = 1 << 20;
/// Its API's replies at most: a hung AdGuard Home mustn't hold up the checks.
const API_S: u64 = 2;
/// Where the table goes for `nft -f`.
const NFT_FILE: &str = "/var/run/milkflint/adguardhome.nft";

/// Only a change to the redirect's sets can move clients between
/// resolvers. Changing the VPN forwarder's rules leaves the ports alone.
#[derive(Debug, PartialEq, Eq)]
enum Dirty {
    Clean,
    Vpn,
    Zones,
}

/// The monitor's state between its ticks.
#[derive(Debug)]
pub struct Monitor<R: Runner = SystemRunner> {
    env: Env<R>,
    state: Map<String, Value>,
    /// When this state began, and the times below, by the clock that NTP
    /// doesn't set ([`milkflint_sys::Host::steady`]).
    since: i64,
    saved_at: i64,
    vpn_at: i64,
    /// The tunnels' clients it didn't take at the last look.
    refused: Vec<String>,
    vpn_uid: Option<String>,
    redirect_on: bool,
    dirty: Dirty,
    zones_at: i64,
    querylog_at: i64,
    stopped_at: Option<i64>,
    last_rules: Option<String>,
    saved: Option<String>,
    fall_back: bool,
    pause_ino: Option<u64>,
}

fn s(v: &str) -> Value {
    Value::String(v.to_owned())
}

impl<R: Runner> Monitor<R> {
    /// A monitor that has just started (its state's `answered` kept over
    /// its own restarts).
    pub fn new(env: Env<R>) -> Self {
        let now = env.now();
        let mut state = Map::new();
        for (k, v) in [
            ("state", s("starting")),
            ("since", json!(now)),
            ("reason", s("starting")),
            ("checked", json!(0)),
            ("home", json!([])),
            ("intercept", json!([])),
            ("restarts", json!(0)),
            ("vpn", json!({})),
        ] {
            drop(state.insert(k.to_owned(), v));
        }
        let vpn_uid = model::passwd_uid(
            &env.root.read_lossy("/etc/passwd").unwrap_or_default(),
            vpn::VPN_USER,
        );
        let answered = uc::prop(Some(&env.read_state()), "answered")
            .is_some_and(|a| model::loose_eq(a, &Value::Bool(true)));
        drop(state.insert("answered".to_owned(), Value::Bool(answered)));
        let fall_back = model::falls_back(env.uci("milkflint").as_ref());
        let since = env.steady();
        Self {
            env,
            state,
            since,
            saved_at: i64::MIN,
            vpn_at: i64::MIN,
            refused: Vec::new(),
            vpn_uid,
            redirect_on: false,
            dirty: Dirty::Clean,
            zones_at: i64::MIN,
            querylog_at: i64::MIN,
            stopped_at: None,
            last_rules: None,
            saved: None,
            fall_back,
            pause_ino: None,
        }
    }

    /// Its state as it is now.
    pub const fn state(&self) -> &Map<String, Value> {
        &self.state
    }

    fn get_str(&self, key: &str) -> Option<&str> {
        self.state.get(key).and_then(Value::as_str)
    }

    fn set(&mut self, key: &str, v: Value) {
        if matches!(key, "home" | "intercept" | "vpn") && self.state.get(key) != Some(&v) {
            if key != "vpn" {
                self.dirty = Dirty::Zones;
            } else if self.dirty == Dirty::Clean {
                self.dirty = Dirty::Vpn;
            }
        }
        drop(self.state.insert(key.to_owned(), v));
    }

    fn save(&mut self) {
        let now = self.env.steady();
        let mut probe = self.state.clone();
        drop(probe.insert("checked".to_owned(), Value::Null));
        let text = ucjson::to_string(&Value::Object(probe));
        if self.saved.as_deref() == Some(text.as_str())
            && now.saturating_sub(self.saved_at) < SAVE_EVERY_S
        {
            return;
        }
        self.env.root.mkdir(RUN, 0o755);
        self.saved_at = now;
        self.set("checked", json!(self.env.now()));
        let _ = self.env.write_atomic(
            STATE,
            &ucjson::to_string(&Value::Object(self.state.clone())),
            0o644,
        );
        self.saved = Some(text);
    }

    async fn set_state(&mut self, st: &str, reason: &str) {
        if self.get_str("state") == Some(st) && self.get_str("reason") == Some(reason) {
            return;
        }
        self.set("state", s(st));
        self.set("reason", s(reason));
        self.set("since", json!(self.env.now()));
        self.since = self.env.steady();
        match st {
            "fallback" => {
                self.env
                    .log(&format!(
                        "AdGuard Home isn't answering ({reason}): devices get dnsmasq's answers, unfiltered"
                    ))
                    .await;
            }
            "blocking" => {
                self.env
                    .log(&format!(
                        "AdGuard Home isn't answering ({reason}): devices' lookups fail until it does"
                    ))
                    .await;
            }
            "active" => {
                self.env
                    .log("AdGuard Home answers: devices' lookups go to it")
                    .await;
            }
            _ => {}
        }
    }

    /// The table for `nft -f`, as its state wants it.
    fn ruleset(&self) -> String {
        let strings = |k: &str| -> Vec<String> {
            self.state
                .get(k)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|v| uc::template(Some(v)))
                .collect()
        };
        model::ruleset(
            &strings("home"),
            &strings("intercept"),
            self.state.get("vpn"),
            self.vpn_uid.as_deref(),
        )
    }

    async fn nft(&self, text: &str) -> bool {
        self.env.root.mkdir(RUN, 0o755);
        if !self.env.write_atomic(NFT_FILE, text, 0o644) {
            return false;
        }
        let path = self.env.root.path(NFT_FILE);
        let path = path.to_string_lossy();
        self.env.exec("/usr/sbin/nft", &["-f", &path]).await
    }

    async fn redirect(&mut self, on: bool) {
        if on {
            // Most 500 ms health checks have no new inputs. Only sort and
            // merge client intervals when something relevant has changed.
            if self.redirect_on && self.dirty == Dirty::Clean {
                return;
            }
            let r = self.ruleset();
            if !self.redirect_on || self.last_rules.as_deref() != Some(r.as_str()) {
                if !self.nft(&r).await {
                    // A timeout does not tell us whether the table committed.
                    self.last_rules = None;
                    self.redirect_on = false;
                    return;
                }
                if self.last_rules.is_none() || (self.redirect_on && self.dirty == Dirty::Zones) {
                    redirect::handover(
                        &self.env.root,
                        Previous::Both(model::DNS_PORT..=model::DNS_PORT),
                    )
                    .await;
                } else if !self.redirect_on {
                    redirect::handover(&self.env.root, Previous::Dnsmasq).await;
                }
                self.redirect_on = true;
                self.last_rules = Some(r);
            }
            self.dirty = Dirty::Clean;
        } else if self.redirect_on || self.last_rules.is_none() {
            // An already absent table is success. On a real failure, the
            // next tick must retry even if the desired state changes again.
            let removed = self
                .env
                .exec("/usr/sbin/nft", &["destroy", "table", "inet", TABLE])
                .await;
            self.redirect_on = false;
            self.last_rules = removed.then(String::new);
            if removed {
                super::release_dns(&self.env.root).await;
            }
        }
    }

    async fn check_redirect(&mut self) {
        if self.redirect_on
            && let Some(tables) = redirect::tables(&*self.env.runner).await
            && !redirect::has_table(&tables, TABLE)
        {
            // A firewall flush removes the rules but leaves the previous
            // NAT mappings. Reconcile both on this same tick.
            self.redirect_on = false;
            self.last_rules = None;
        }
    }

    async fn running(&self, bus: &Bus) -> bool {
        Env::<R>::procd_running(bus).await
    }

    /// One check: answered at once, else (unless nothing listens on its
    /// port) once more straight away, so one lost packet doesn't count.
    async fn answers(&self) -> bool {
        let id = |t: String| {
            let c = t.bytes().next().unwrap_or(b'x');
            u16::from(c).saturating_mul(256).saturating_add(7)
        };
        match api::dns_alive(self.env.dns, id(Env::<R>::random_token(1)), 700).await {
            Alive::Yes => true,
            Alive::Refused => false,
            Alive::No => {
                api::dns_alive(self.env.dns, id(Env::<R>::random_token(1)), 500).await == Alive::Yes
            }
        }
    }

    /// Its web interface on the home network's address, once that changed.
    pub async fn follow_lan_address(&self) {
        let env = &self.env;
        let text = env.root.read_lossy(CONFIG);
        let tree = text.as_deref().and_then(yaml::parse);
        let have = yaml::value(tree.as_ref(), "http.address");
        let want = env.web_address();
        // only MilkFlint's own setting, at an address the router no longer has
        let Some(ip) = have
            .as_str()
            .filter(|have| *have != want)
            .and_then(model::own_address)
        else {
            return;
        };
        let addrs = env
            .cmd("/sbin/ip", &["-4", "-o", "addr", "show"])
            .await
            .unwrap_or_default();
        if addrs.contains(&format!(" {ip}/")) {
            return;
        }
        env.log(&format!(
            "the router's address changed: AdGuard Home's web interface moves to {want}"
        ))
        .await;
        env.run(AGH_INIT, &["stop"]).await;
        // AdGuard Home may flush its config on stop; re-read before editing.
        let latest = env.root.read_lossy(CONFIG).or(text);
        let fixed = latest.and_then(|t| yaml::set(&t, "http.address", &Repl::Raw(want)));
        if fixed.is_some_and(|f| env.write_atomic(CONFIG, &f, 0o600)) {
            env.run("/bin/chown", &["adguardhome:adguardhome", CONFIG])
                .await;
        }
        env.run(AGH_INIT, &["start"]).await;
    }

    async fn api(&self, method: &str, path: &str, body: Option<&Value>) -> Option<Value> {
        self.env.api(method, path, body, API_S).await
    }

    /// Bytes currently held by AdGuard Home's RAM query log files.
    fn querylog_bytes(&self) -> u64 {
        ["querylog.json", "querylog.json.1"]
            .into_iter()
            .filter_map(|name| {
                std::fs::symlink_metadata(self.env.root.path(format!("{QUERYLOG_DIR}/{name}"))).ok()
            })
            .filter(std::fs::Metadata::is_file)
            .fold(0_u64, |acc, m| acc.saturating_add(m.len()))
    }

    /// Clears AdGuard Home's RAM query log via its API before it hits the
    /// `tmpfs` ceiling, avoiding `ENOSPC` errors when a busy network writes
    /// past the cap.
    async fn trim_querylog(&mut self) {
        self.querylog_at = self.env.steady();
        let Some(max_bytes) = model::querylog_max_bytes(self.env.uci("adguardhome").as_ref())
        else {
            return;
        };
        let used = self.querylog_bytes();
        if used < model::querylog_trim_bytes(max_bytes) {
            return;
        }
        if !self
            .env
            .root
            .read_lossy(CONFIG)
            .as_deref()
            .is_some_and(model::uses_ram_querylog)
        {
            return;
        }
        if self
            .api("POST", "/control/querylog_clear", None)
            .await
            .is_some()
        {
            let used_mb = used.saturating_add(MIB >> 1).checked_div(MIB).unwrap_or(0);
            let max_mb = max_bytes.checked_div(MIB).unwrap_or(0);
            self.env
                .log(&format!(
                    "AdGuard Home's query log reached {used_mb} MiB (cap {max_mb} MiB): cleared to keep /tmp free"
                ))
                .await;
        }
    }

    /// The zones, networks or mode changed (its init's reload, SIGHUP).
    pub async fn reread(&mut self) {
        self.zones_at = i64::MIN;
        self.vpn_at = i64::MIN;
        self.querylog_at = i64::MIN;
        self.follow_lan_address().await;
    }

    /// What it does before its first tick.
    pub async fn start(&mut self) {
        self.redirect(false).await;
        self.follow_lan_address().await;
        self.pause_ino = self.pause_inode();
    }

    fn pause_inode(&self) -> Option<u64> {
        std::fs::metadata(self.env.root.path(PAUSE))
            .ok()
            .map(|m| m.ino())
    }

    /// One tick.
    pub async fn tick(&mut self, bus: &Bus) {
        let now = self.env.steady();
        // netifd not answering (it is being started again), or a config that
        // can't be read, says nothing about the zones: they stay, and it is
        // asked again at the next tick
        if now.saturating_sub(self.zones_at) >= ZONES_EVERY_S
            && uci::unreadable(&self.env.root, &["firewall", "milkflint"]).is_none()
            && let Some(interfaces) = redirect::interfaces(bus).await
        {
            let (home, intercept) =
                redirect::zone_devices(self.env.uci("firewall").as_ref(), &interfaces);
            self.set("home", json!(home));
            self.set("intercept", json!(intercept));
            self.fall_back = model::falls_back(self.env.uci("milkflint").as_ref());
            self.check_redirect().await;
            self.zones_at = now;
        }
        // the page is changing its settings (it's stopped meanwhile); a
        // pause written since the last tick counts even if it's over (every
        // write is a new file: a new inode). One further ahead than any goes
        // is over: the clock was set back since.
        let pause_until = time_of(
            &self
                .env
                .root
                .read_lossy(PAUSE)
                .unwrap_or_else(|| "0".to_owned()),
        );
        let ino = self.pause_inode();
        let fresh = ino.is_some() && ino != self.pause_ino;
        self.pause_ino = ino;
        #[allow(
            clippy::cast_precision_loss,
            reason = "ucode compares times as doubles"
        )]
        let now_f = self.env.now() as f64;
        let left = pause_until - now_f;
        if (left > 0.0 && left <= f64::from(PAUSE_MAX_S)) || fresh {
            // "starting": no warning while it loads its lists again afterwards
            self.set_state("starting", "restarting").await;
            self.redirect(false).await;
            self.stopped_at = None;
            self.set("answered", Value::Bool(false));
        } else if self.answers().await {
            self.stopped_at = None;
            self.set("answered", Value::Bool(true));
            self.set_state("active", "answering").await;
            let forwarder = self
                .state
                .get("vpn")
                .and_then(Value::as_object)
                .is_some_and(|v| {
                    v.values().any(|w| {
                        uc::prop(Some(w), "state").and_then(Value::as_str) == Some("forwarder")
                    })
                });
            let every = if forwarder {
                1
            } else if self.refused.is_empty() {
                VPN_EVERY_S
            } else {
                REFUSED_EVERY_S
            };
            if now.saturating_sub(self.vpn_at) >= every {
                self.vpn_sync(bus).await;
            }
            self.redirect(true).await;
            if now.saturating_sub(self.querylog_at) >= QUERYLOG_EVERY_S {
                self.trim_querylog().await;
            }
        } else {
            let up = self.running(bus).await;
            if self.get_str("state") == Some("starting")
                && up
                && now.saturating_sub(self.since) < LOADING_S
            {
                // still loading its lists: dnsmasq answers meanwhile
                self.redirect(false).await;
            } else {
                let answered = self.state.get("answered").is_some_and(uc::truthy);
                let block = answered && !self.fall_back;
                self.set_state(
                    if block { "blocking" } else { "fallback" },
                    if up { "not answering" } else { "stopped" },
                )
                .await;
                // blocking: lookups go on to its port, refused or unanswered
                self.redirect(block).await;
                if !up {
                    let at = *self.stopped_at.get_or_insert(now);
                    if now.saturating_sub(at) >= if block { BLOCK_RETRY_S } else { RETRY_S } {
                        self.env.log("starting AdGuard Home again").await;
                        let n = self
                            .state
                            .get("restarts")
                            .and_then(Value::as_i64)
                            .unwrap_or(0);
                        self.set("restarts", json!(n.saturating_add(1)));
                        self.stopped_at = Some(now);
                        self.env.run(AGH_INIT, &["start"]).await;
                    }
                }
            }
        }
        self.save();
    }

    /// Stopped (SIGTERM): the redirect gone, the state saying so. Turned off,
    /// or now an access point, there's none: its init has just deleted it.
    pub async fn stop(&mut self) {
        // a tick cut short may have had nft load the table
        self.last_rules = None;
        self.redirect(false).await;
        let wanted =
            self.env.enabled() && model::router_mode(self.env.uci("milkflint").as_ref()) != "ap";
        if wanted {
            self.set_state("fallback", "monitor stopped").await;
            self.save();
        } else {
            self.env.root.remove(STATE);
        }
    }
}

/// Runs the monitor until `stop`.
pub async fn run(bus: &Bus, stop: impl Future<Output = ()>) {
    watch(Monitor::new(Env::system()), bus, stop).await;
}

/// `m` at work: its ticks, and its init's reloads between them.
async fn watch<R: Runner>(mut m: Monitor<R>, bus: &Bus, stop: impl Future<Output = ()>) {
    // SIGHUP first: its default would end the process
    let mut hup = signal(SignalKind::hangup()).ok();
    m.start().await;
    let mut stop = std::pin::pin!(stop);
    loop {
        // a tick waits on ubus, for a minute when it is away; procd kills
        // what hasn't stopped after five seconds, and the redirect would stay
        tokio::select! {
            () = &mut stop => break,
            () = m.tick(bus) => {}
        }
        tokio::select! {
            () = &mut stop => break,
            Some(()) = async { hup.as_mut()?.recv().await } => m.reread().await,
            () = tokio::time::sleep(TICK) => {}
        }
    }
    m.stop().await;
}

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
    use std::net::SocketAddr;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use indexmap::IndexMap;
    use milkflint_sys::{Cmd, FakeClock, FakeRunner, Output};
    use milkflint_ubus::testing::FakeUbusd;
    use milkflint_ubus::{ArgType, Call, HandlerError, NO_ARGS, Object};
    use tokio::net::UdpSocket;

    use super::super::model::ROUTER_CLIENT;
    use super::super::service::tests::{env, fake_web, router, system_objects};
    use super::*;
    use crate::tests::{Doing, served, signal_self, until};

    async fn echo_dns() -> SocketAddr {
        let srv = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = srv.local_addr().unwrap();
        drop(tokio::spawn(async move {
            let mut b = vec![0_u8; 512];
            while let Ok((n, from)) = srv.recv_from(&mut b).await {
                b[2] |= 0x80;
                let _ = srv.send_to(&b[..n], from).await;
            }
        }));
        addr
    }

    #[tokio::test]
    async fn changed_clients_retry_until_applied_without_reloading_equal_intervals() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let load = "/usr/sbin/nft -f";
        let runner = FakeRunner::new()
            .answer(load, Output::ok(""))
            .answer(load, Output::failed(1, "busy"))
            .answer(load, Output::ok(""));
        let mut m = Monitor::new(env(dir.path(), runner.clone(), None));
        m.redirect(true).await;
        let vpn = |ids: Value| json!({"wg_out":{"state":"tunnel","mark":"0x10000000","ids":ids}});
        m.set("vpn", vpn(json!(["192.0.2.0/24"])));
        m.redirect(true).await;
        assert!(!m.redirect_on);
        m.redirect(true).await;
        assert!(m.redirect_on);
        m.set("vpn", vpn(json!(["192.0.2.0/24", "192.0.2.1"])));
        m.redirect(true).await;
        m.redirect(true).await;
        assert!(m.redirect_on && m.dirty == Dirty::Clean);
        assert_eq!(runner.seen().len(), 3);
    }

    #[tokio::test]
    async fn a_tunnels_port_is_asked_of_its_own_tool() {
        for (proto, tool, port) in [
            ("wireguard", "/usr/bin/wg", 42_918),
            ("amneziawg", "/usr/bin/awg", 42_919),
        ] {
            let dir = tempfile::tempdir().unwrap();
            router(dir.path(), true, true);
            let config = |name: &str, text: &str| {
                std::fs::write(dir.path().join("etc/config").join(name), text).unwrap();
            };
            config(
                "network",
                &format!(
                    "config interface 'lan'\n\toption ipaddr '192.168.1.1/24'\n\
                     config interface 'wg_out'\n\toption proto '{proto}'\n"
                ),
            );
            config(
                "firewall",
                "config rule 'wg_out_mark_lan'\n\toption src 'lan'\n\toption dest '*'\n\
                 \toption target 'MARK'\n\toption set_xmark '0x10000000/0xf0000000'\n",
            );
            config("milkflint", "config dns 'dns'\n\toption mode 'encrypted'\n");
            config(
                "dnsproxy",
                "config dnsproxy 'global'\n\toption enabled '1'\n\
                 config dnsproxy 'servers'\n\tlist upstream 'https://dns.example/dns-query'\n",
            );
            let runner = FakeRunner::new().answer(
                &format!("{tool} show wg_out listen-port"),
                Output::ok(format!("{port}\n")),
            );
            let fake = FakeUbusd::start().unwrap();
            let bus = Bus::start_at(fake.path(), system_objects(true));
            bus.connected(Duration::from_secs(5)).await.unwrap();
            let m = Monitor::new(env(dir.path(), runner, None));
            let wanted = m.vpn_wanted(&bus).await.unwrap();
            assert_eq!(wanted["wg_out"]["wg_port"], json!(port), "{proto}");
        }
    }

    #[tokio::test]
    async fn redirect_recovers_only_on_a_complete_listing_and_retries_failed_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let list = "/usr/sbin/nft list tables";
        let load = "/usr/sbin/nft -f";
        let remove = "/usr/sbin/nft destroy";
        let runner = FakeRunner::new()
            .answer(load, Output::ok(""))
            .answer(
                list,
                Output {
                    truncated: true,
                    ..Output::ok("table inet fw4\n")
                },
            )
            .answer(
                list,
                Output {
                    timed_out: true,
                    ..Output::ok("table inet fw4\n")
                },
            )
            .answer(list, Output::ok("table inet milkflint_adguardhome\n"))
            .answer(list, Output::ok("table inet milkflint_adguardhome_old\n"))
            .answer(load, Output::ok(""))
            .answer(remove, Output::failed(1, "busy"))
            .answer(remove, Output::ok(""));
        let mut m = Monitor::new(env(dir.path(), runner.clone(), None));
        m.redirect(true).await;
        for _ in 0..3 {
            m.check_redirect().await;
            assert!(m.redirect_on);
            m.redirect(true).await;
        }
        m.check_redirect().await;
        assert!(!m.redirect_on);
        // A firewall flush only removed the rule. The next transition
        // still has to retire connections to the previous listener.
        assert!(m.last_rules.is_none());
        m.redirect(true).await;
        assert!(m.redirect_on);
        for _ in 0..3 {
            m.redirect(false).await;
        }
        for prefix in [load, remove] {
            assert_eq!(
                runner
                    .seen()
                    .iter()
                    .filter(|c| c.display().starts_with(prefix))
                    .count(),
                2
            );
        }
    }

    #[tokio::test]
    async fn answering_its_redirect_goes_in() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let fake = FakeUbusd::start().unwrap();
        let sys = Bus::start_at(fake.path(), system_objects(true));
        sys.connected(Duration::from_secs(5)).await.unwrap();
        let bus = Bus::start_at(fake.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();
        let runner = FakeRunner::new()
            .answer("/usr/sbin/nft destroy", Output::ok(""))
            .answer("/usr/sbin/nft -f", Output::ok(""))
            .answer("/usr/bin/logger", Output::ok(""))
            .answer("/usr/bin/logger", Output::ok(""));
        let mut e = env(dir.path(), runner, Some(fake_web("{}").await));
        e.dns = echo_dns().await;
        let seen = Arc::clone(&e.runner);
        let mut m = Monitor::new(e);
        m.start().await;
        m.tick(&bus).await;
        assert_eq!(m.state().get("state"), Some(&json!("active")));
        assert_eq!(m.state().get("answered"), Some(&json!(true)));
        assert_eq!(m.state().get("home"), Some(&json!(["br-lan"])));
        let nft =
            std::fs::read_to_string(dir.path().join("var/run/milkflint/adguardhome.nft")).unwrap();
        assert!(nft.contains("\t\telements = { \"br-lan\" }\n"));
        let saved =
            std::fs::read_to_string(dir.path().join(STATE.trim_start_matches('/'))).unwrap();
        assert!(saved.starts_with("{ \"state\": \"active\", \"since\": 1800000000, \"reason\": \"answering\", \"checked\": 1800000000, \"home\": [ \"br-lan\" ]"));
        m.stop().await;
        assert_eq!(m.state().get("state"), Some(&json!("fallback")));
        let ran: Vec<String> = seen.seen().iter().map(Cmd::display).collect();
        assert!(ran.contains(&"/usr/bin/logger -t milkflint-adguardhome AdGuard Home answers: devices' lookups go to it".to_owned()));
        assert!(ran.iter().any(|c| c.starts_with("/usr/sbin/nft -f ")));
        assert_eq!(
            ran.iter()
                .filter(|c| c.starts_with("/usr/sbin/nft destroy"))
                .count(),
            2
        );
    }

    /// `network restart` ends netifd and reloads the monitor at once.
    #[tokio::test]
    async fn the_redirect_and_the_vpn_guards_stay_while_netifd_does_not_answer() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        two_tunnels(dir.path());
        let firewall = dir.path().join("etc/config/firewall");
        let zones = std::fs::read_to_string(&firewall).unwrap();
        let open = "config defaults\n\toption input 'ACCEPT'\n";
        std::fs::write(&firewall, format!("{open}{zones}")).unwrap();
        let load = "/usr/sbin/nft -f";
        let runner = FakeRunner::new()
            .answer(load, Output::ok(""))
            .answer(load, Output::ok(""));
        let mut e = env(
            dir.path(),
            runner.clone(),
            Some(clients_web(Vec::new()).await.0),
        );
        e.dns = echo_dns().await;
        let mut m = Monitor::new(e);
        let fake = FakeUbusd::start().unwrap();
        let sys = Bus::start_at(fake.path(), two_networks());
        sys.connected(Duration::from_secs(5)).await.unwrap();
        let bus = Bus::start_at(fake.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();
        m.tick(&bus).await;
        let before = m.state().clone();
        assert_eq!(before["home"], json!(["br-guest", "br-lan"]));
        assert_eq!(before["vpn"]["wg_out"]["ids"], json!(["192.168.1.0/24"]));
        let loads = runner.seen().len();

        sys.stop();
        let only_procd = two_networks().into_iter().skip(1).collect();
        let restarting = Bus::start_at(fake.path(), only_procd);
        restarting.connected(Duration::from_secs(5)).await.unwrap();
        m.reread().await;
        m.tick(&bus).await;
        assert_eq!(m.state().get("home"), before.get("home"));
        assert_eq!(m.state().get("vpn"), before.get("vpn"));
        let ran: Vec<String> = runner.seen().iter().skip(loads).map(Cmd::display).collect();
        assert!(!ran.iter().any(|c| c.starts_with(load)), "{ran:?}");
    }

    #[tokio::test]
    async fn not_answering_once_it_has_blocks() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        std::fs::write(
            dir.path().join(STATE.trim_start_matches('/')),
            "{\"answered\":1}",
        )
        .unwrap();
        let fake = FakeUbusd::start().unwrap();
        let sys = Bus::start_at(fake.path(), system_objects(false));
        sys.connected(Duration::from_secs(5)).await.unwrap();
        let bus = Bus::start_at(fake.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();
        let runner = FakeRunner::new().answer("/usr/sbin/nft -f", Output::ok(""));
        let mut e = env(dir.path(), runner, None);
        // nothing listens there
        let gone = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        e.dns = gone.local_addr().unwrap();
        drop(gone);
        let mut m = Monitor::new(e);
        m.start().await;
        m.tick(&bus).await;
        assert_eq!(m.state().get("state"), Some(&json!("blocking")));
        assert_eq!(m.state().get("reason"), Some(&json!("stopped")));
        assert!(m.redirect_on);
    }

    /// At a start of the router NTP sets the clock on by months, back when it
    /// was wrong: neither says anything about how long it has been loading.
    #[tokio::test]
    async fn a_clock_step_neither_ends_its_start_nor_stops_the_looks() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let fake = FakeUbusd::start().unwrap();
        let sys = Bus::start_at(fake.path(), system_objects(true));
        sys.connected(Duration::from_secs(5)).await.unwrap();
        let bus = Bus::start_at(fake.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();
        let mut e = env(dir.path(), FakeRunner::new(), None);
        let clock = FakeClock::new(1_800_000_000);
        e.host.clock = Arc::new(clock.clone());
        // nothing answers there
        let silent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        e.dns = silent.local_addr().unwrap();
        let mut m = Monitor::new(e);
        let state = |m: &Monitor<FakeRunner>| m.state()["state"].clone();
        m.tick(&bus).await;
        clock.set_wall(1_830_000_000);
        clock.advance(Duration::from_secs(60));
        m.tick(&bus).await;
        assert_eq!(state(&m), json!("starting"), "a minute of its two");
        clock.advance(Duration::from_secs(60));
        m.tick(&bus).await;
        assert_eq!(state(&m), json!("fallback"));

        // back by a year: a change of the zones is still seen
        clock.set_wall(1_798_000_000);
        std::fs::write(dir.path().join("etc/config/firewall"), "").unwrap();
        clock.advance(Duration::from_secs(30));
        m.tick(&bus).await;
        assert_eq!(m.state()["home"], json!([]));
        let saved: Value = serde_json::from_str(&m.env.root.read_lossy(STATE).unwrap()).unwrap();
        assert_eq!(saved["checked"], json!(1_798_000_030));
    }

    /// A client's address, network or name for itself as AdGuard Home keeps
    /// it: read, not as it was written.
    fn read_id(id: &str) -> String {
        let ip = |a: &str| a.parse::<std::net::IpAddr>().map(|ip| ip.to_string());
        match id.split_once('/') {
            Some((net, bits)) => ip(net).map(|net| format!("{net}/{bits}")),
            None => ip(id),
        }
        .unwrap_or_else(|_| id.to_ascii_lowercase())
    }

    /// Whether AdGuard Home has no place for `client` among the `others`: it
    /// takes none without a name or an address, and none with the name or
    /// an address of another (`validate` and `clashes`, `internal/client`).
    fn no_place<'a>(client: &Value, mut others: impl Iterator<Item = &'a Value>) -> bool {
        let ids = |c: &Value| -> Vec<String> {
            let ids = model::strings_of(c, "ids");
            ids.iter().map(|id| read_id(id)).collect()
        };
        let mine = ids(client);
        client["name"].as_str().is_none_or(str::is_empty)
            || mine.is_empty()
            || others
                .any(|o| o["name"] == client["name"] || ids(o).iter().any(|id| mine.contains(id)))
    }

    /// What AdGuard Home's web interface answers with the clients `list`,
    /// changed as it was asked to. It refuses one it has no place for, and
    /// a change to one it doesn't have.
    fn clients_reply(list: &mut Vec<Value>, req: &str, body: Value) -> String {
        let ok = || "HTTP/1.0 200 OK\r\n\r\n".to_owned();
        let refused = || "HTTP/1.0 400 Bad Request\r\n\r\nno".to_owned();
        let known = list.iter().position(|o| o["name"] == body["name"]);
        if req.starts_with("POST /control/login") {
            "HTTP/1.0 200 OK\r\nSet-Cookie: agh_session=00ff00ff00ff00ff00ff00ff00ff00ff; Path=/\r\n\r\n".to_owned()
        } else if req.starts_with("GET /control/clients") {
            ok() + &json!({ "clients": list }).to_string()
        } else if req.starts_with("GET /control/safesearch/status") {
            ok() + &json!({ "enabled": false, "bing": false, "note": "" }).to_string()
        } else if req.starts_with("POST /control/clients/add") {
            if no_place(&body, list.iter()) {
                return refused();
            }
            list.push(body);
            ok()
        } else if req.starts_with("POST /control/clients/update") {
            let others = list.iter().filter(|o| o["name"] != body["name"]);
            match known {
                Some(at) if !no_place(&body["data"], others) => {
                    list[at] = body["data"].clone();
                    ok()
                }
                _ => refused(),
            }
        } else if req.starts_with("POST /control/clients/delete") {
            known.map_or_else(refused, |at| {
                drop(list.remove(at));
                ok()
            })
        } else {
            ok()
        }
    }

    /// A pretend web interface keeping its clients ([`clients_reply`]).
    async fn clients_web(start: Vec<Value>) -> (String, Arc<Mutex<Vec<Value>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let clients = Arc::new(Mutex::new(start));
        let kept = Arc::clone(&clients);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap().to_string();
        drop(tokio::spawn(async move {
            loop {
                let Ok((mut c, _)) = l.accept().await else {
                    return;
                };
                let mut b = vec![0_u8; 16384];
                let n = c.read(&mut b).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&b[..n]).into_owned();
                let body: Value = req
                    .split_once("\r\n\r\n")
                    .and_then(|(_, b)| serde_json::from_str(b).ok())
                    .unwrap_or(Value::Null);
                let reply = clients_reply(&mut kept.lock().unwrap(), &req, body);
                let _ = c.write_all(reply.as_bytes()).await;
            }
        }));
        (addr, clients)
    }

    #[tokio::test]
    async fn swapped_addresses_change_hands() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let one = model::vpn_client_name("wg_out");
        let two = model::vpn_client_name("wg_out2");
        let client = |name: &str, ip: &str| {
            json!({ "name": name, "ids": [ip], "upstreams": [], "tags": [name],
                "safe_search": { "enabled": true }, "ignore_statistics": true })
        };
        let (web, clients) = clients_web(vec![
            client(&one, "192.168.1.10"),
            client(&two, "192.168.1.20"),
        ])
        .await;
        let m = Monitor::new(env(dir.path(), FakeRunner::new(), Some(web)));
        // the two tunnels' devices swapped in one save
        let mut vpn = Map::new();
        drop(vpn.insert(
            "wg_out".to_owned(),
            json!({ "state": "tunnel", "ids": ["192.168.1.20"] }),
        ));
        drop(vpn.insert(
            "wg_out2".to_owned(),
            json!({ "state": "tunnel", "ids": ["192.168.1.10"], "port": 5456 }),
        ));
        assert_eq!(
            m.vpn_clients(&mut vpn, m.clients().await.unwrap()).await,
            Some(Vec::new())
        );
        let list = clients.lock().unwrap().clone();
        let ids = |name: &str| {
            list.iter()
                .find(|o| o["name"] == json!(name))
                .map(|o| o["ids"].clone())
        };
        assert_eq!(ids(&one), Some(json!(["192.168.1.20"])));
        assert_eq!(ids(&two), Some(json!(["192.168.1.10"])));
        // The first has to be deleted and added back. Both keep the
        // settings made in AdGuard Home, with their own client name.
        for name in [&one, &two] {
            let kept = list.iter().find(|o| o["name"] == json!(name)).unwrap();
            assert_eq!(kept["safe_search"], json!({ "enabled": true }), "{name}");
            assert_eq!(kept["tags"], json!([name]));
            assert_eq!(kept["ignore_statistics"], true);
            assert_ne!(kept["upstreams"], json!([]));
        }
    }

    /// A tunnel's devices ask its DNS, which has never heard of the
    /// tailnet: its names, like a direct site's, come from the router.
    #[tokio::test]
    async fn a_tunnels_devices_find_the_tailnets_names() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        std::fs::write(
            dir.path().join("etc/config/dhcp"),
            "config dnsmasq\n\tlist server '/tail1234.ts.net/100.100.100.100'\n",
        )
        .unwrap();
        let (web, clients) = clients_web(Vec::new()).await;
        let m = Monitor::new(env(dir.path(), FakeRunner::new(), Some(web)));
        let mut vpn = Map::new();
        drop(vpn.insert(
            "wg_out".to_owned(),
            json!({ "state": "tunnel", "ids": ["192.168.1.20"], "port": 5456 }),
        ));
        assert_eq!(
            m.vpn_clients(&mut vpn, m.clients().await.unwrap()).await,
            Some(Vec::new())
        );
        let list = clients.lock().unwrap().clone();
        let name = model::vpn_client_name("wg_out");
        let client = list.iter().find(|o| o["name"] == json!(name)).unwrap();
        assert_eq!(
            client["upstreams"],
            json!([
                "[/lan/]127.0.0.1:53",
                "[/tail1234.ts.net/]127.0.0.1:53",
                "127.0.0.1:5456"
            ])
        );
    }

    /// A pretend web interface that enforces AdGuard Home's `ensureContentType`
    /// check on `POST /control/querylog_clear` and deletes the query log files.
    async fn querylog_web(root: std::path::PathBuf) -> (String, Arc<Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let cleared = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&cleared);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap().to_string();
        drop(tokio::spawn(async move {
            loop {
                let Ok((mut c, _)) = l.accept().await else {
                    return;
                };
                let mut b = vec![0_u8; 8192];
                let n = c.read(&mut b).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&b[..n]).into_owned();
                let reply = if req.starts_with("POST /control/login") {
                    "HTTP/1.0 200 OK\r\nSet-Cookie: agh_session=00ff00ff00ff00ff00ff00ff00ff00ff; Path=/\r\n\r\n"
                } else if !req.contains("Cookie: agh_session=00ff00ff00ff00ff00ff00ff00ff00ff") {
                    "HTTP/1.0 401 Unauthorized\r\n\r\n"
                } else if req.starts_with("POST /control/querylog_clear ") {
                    // Match AdGuard Home's ensureContentType: empty body must NOT carry Content-Type
                    let lower = req.to_ascii_lowercase();
                    if lower.contains("\r\ncontent-type:") {
                        "HTTP/1.0 415 Unsupported Media Type\r\n\r\n"
                    } else {
                        for name in ["querylog.json", "querylog.json.1"] {
                            drop(std::fs::remove_file(
                                root.join(QUERYLOG_DIR.trim_start_matches('/')).join(name),
                            ));
                        }
                        seen.lock().unwrap().push(req);
                        "HTTP/1.0 200 OK\r\n\r\n"
                    }
                } else if req.starts_with("GET /control/clients") {
                    "HTTP/1.0 200 OK\r\n\r\n{\"clients\":[]}"
                } else {
                    "HTTP/1.0 200 OK\r\n\r\n"
                };
                let _ = c.write_all(reply.as_bytes()).await;
            }
        }));
        (addr, cleared)
    }

    #[tokio::test]
    async fn querylog_trimmed_near_cap_and_skipped_when_disabled_or_off_ram() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        // Set a small 1 MiB cap so the test stays fast and light on disk
        std::fs::write(
            dir.path().join("etc/config/adguardhome"),
            "config adguardhome 'config'\n\toption enabled '1'\n\toption querylog_max_mb '1'\n",
        )
        .unwrap();
        let qdir = dir.path().join(QUERYLOG_DIR.trim_start_matches('/'));
        std::fs::create_dir_all(&qdir).unwrap();
        let (web, cleared) = querylog_web(dir.path().to_path_buf()).await;
        let fake = FakeUbusd::start().unwrap();
        let sys = Bus::start_at(fake.path(), system_objects(true));
        sys.connected(Duration::from_secs(5)).await.unwrap();
        let bus = Bus::start_at(fake.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();
        let runner = FakeRunner::new()
            .answer("/usr/sbin/nft destroy", Output::ok(""))
            .answer("/usr/sbin/nft -f", Output::ok(""))
            .answer("/usr/bin/logger", Output::ok(""))
            .answer("/usr/bin/logger", Output::ok(""));
        let mut e = env(dir.path(), runner, Some(web));
        e.dns = echo_dns().await;
        let seen_cmds = Arc::clone(&e.runner);
        let mut m = Monitor::new(e);
        m.start().await;

        // 1. Below 80% of 1 MiB (500 KiB total): no clear
        std::fs::write(qdir.join("querylog.json"), vec![b'x'; 500 * 1024]).unwrap();
        m.tick(&bus).await;
        assert!(cleared.lock().unwrap().is_empty());

        // 2. Across querylog.json + querylog.json.1 >= 80% (900 KiB): clears via API and logs
        std::fs::write(qdir.join("querylog.json.1"), vec![b'x'; 400 * 1024]).unwrap();
        m.reread().await;
        m.tick(&bus).await;
        assert_eq!(cleared.lock().unwrap().len(), 1);
        assert!(!qdir.join("querylog.json").exists());
        assert!(!qdir.join("querylog.json.1").exists());
        let ran: Vec<String> = seen_cmds.seen().iter().map(Cmd::display).collect();
        assert!(ran.iter().any(|c| {
            c == "/usr/bin/logger -t milkflint-adguardhome AdGuard Home's query log reached 1 MiB (cap 1 MiB): cleared to keep /tmp free"
        }));

        // 3. querylog_max_mb '0' disables trimming even above 900 KiB
        std::fs::write(
            dir.path().join("etc/config/adguardhome"),
            "config adguardhome 'config'\n\toption enabled '1'\n\toption querylog_max_mb '0'\n",
        )
        .unwrap();
        std::fs::write(qdir.join("querylog.json"), vec![b'x'; 900 * 1024]).unwrap();
        m.reread().await;
        m.tick(&bus).await;
        assert_eq!(cleared.lock().unwrap().len(), 1);

        // 4. Custom querylog.dir_path outside /tmp/adguardhome is left alone
        std::fs::write(
            dir.path().join("etc/config/adguardhome"),
            "config adguardhome 'config'\n\toption enabled '1'\n\toption querylog_max_mb '1'\n",
        )
        .unwrap();
        let conf_path = dir.path().join(CONFIG.trim_start_matches('/'));
        let moved = std::fs::read_to_string(&conf_path).unwrap().replace(
            "dir_path: /tmp/adguardhome",
            "dir_path: /mnt/usb/adguardhome",
        );
        std::fs::write(&conf_path, moved).unwrap();
        m.reread().await;
        m.tick(&bus).await;
        assert_eq!(cleared.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn stopped_for_good_it_leaves_no_state() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let state_path = dir.path().join(STATE.trim_start_matches('/'));
        std::fs::create_dir_all(state_path.parent().unwrap()).unwrap();
        std::fs::write(&state_path, r#"{"state":"active"}"#).unwrap();

        // Switch to AP mode while monitor is stopping
        std::fs::write(
            dir.path().join("etc/config/milkflint"),
            "config mode 'mode'\n\toption mode 'ap'\n",
        )
        .unwrap();
        let runner = FakeRunner::new().answer("/usr/sbin/nft destroy", Output::ok(""));
        let mut m = Monitor::new(env(dir.path(), runner, None));
        m.stop().await;
        assert!(!state_path.exists(), "an access point");

        // Disabled via UCI while monitor is stopping
        std::fs::write(
            dir.path().join("etc/config/milkflint"),
            "config mode 'mode'\n\toption mode 'router'\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("etc/config/adguardhome"),
            "config adguardhome 'config'\n\toption enabled '0'\n",
        )
        .unwrap();
        std::fs::write(&state_path, r#"{"state":"active"}"#).unwrap();
        let runner = FakeRunner::new().answer("/usr/sbin/nft destroy", Output::ok(""));
        let mut m = Monitor::new(env(dir.path(), runner, None));
        m.stop().await;
        assert!(!state_path.exists(), "turned off");
    }

    /// AdGuard Home's page, which takes every client but those named so.
    async fn picky_web(refuses: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let web = l.local_addr().unwrap().to_string();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&asked);
        drop(tokio::spawn(async move {
            while let Ok((mut c, _)) = l.accept().await {
                let mut b = vec![0_u8; 16384];
                let n = c.read(&mut b).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&b[..n]).into_owned();
                let reply = if req.starts_with("POST /control/login") {
                    "200 OK\r\nSet-Cookie: agh_session=00ff00ff00ff00ff00ff00ff00ff00ff; Path=/\r\n\r\n"
                } else if req.starts_with("GET /control/clients") {
                    "200 OK\r\n\r\n{\"clients\":[]}"
                } else if req.contains(refuses) {
                    "400 Bad Request\r\n\r\nno"
                } else {
                    "200 OK\r\n\r\n"
                };
                log.lock().unwrap().push(req);
                let _ = c.write_all(format!("HTTP/1.0 {reply}").as_bytes()).await;
            }
        }));
        (web, asked)
    }

    /// Two tunnels with their own DNS: `wg_out` for the home network,
    /// `wg_out2` for the guests.
    fn two_tunnels(dir: &std::path::Path) {
        let put = |f: &str, text: &str| std::fs::write(dir.join("etc/config").join(f), text);
        put(
            "network",
            "config interface 'wg_out'\n\toption proto 'wireguard'\n\
             config interface 'wg_out2'\n\toption proto 'wireguard'\n\
             config rule 'wg_out2_via'\n\toption mark '0x20000000/0xf0000000'\n",
        )
        .unwrap();
        put(
            "firewall",
            "config zone\n\toption name 'lan'\n\tlist network 'lan'\n\
             config zone\n\toption name 'guest'\n\tlist network 'guest'\n\
             config rule 'wg_out_mark_lan'\n\toption src 'lan'\n\toption target 'MARK'\n\
             config rule 'wg_out2_mark_guest'\n\toption src 'guest'\n\toption target 'MARK'\n",
        )
        .unwrap();
        put(
            "milkflint",
            "config vpn_client 'vpn_client'\n\toption use_vpn_dns '1'\n\tlist dns '10.64.0.1'\n\
             config vpn_tunnel 'wg_out2'\n\toption use_vpn_dns '1'\n\tlist dns '10.65.0.1'\n",
        )
        .unwrap();
    }

    fn two_networks() -> Vec<Object> {
        networks_with(&["dns_wg_out", "dns_wg_out2"], true)
    }

    /// netifd with the home and the guests' network, procd with AdGuard Home
    /// (`runs`) and the tunnels' `forwarders`.
    fn networks_with(forwarders: &[&str], runs: bool) -> Vec<Object> {
        let on = json!({ "running": true });
        let up = forwarders.iter().map(|f| ((*f).to_owned(), on.clone()));
        let services = json!({
            "milkflint-vpn": { "instances": Map::from_iter(up) },
            "adguardhome": { "instances": { "instance1": { "running": runs } } },
        });
        vec![
            Object::new("network.interface").method(
                "dump",
                NO_ARGS,
                |_c: Call, (): ()| async move {
                    let lan = json!([{ "address": "192.168.1.1", "mask": 24 }]);
                    let guest = json!([{ "address": "192.168.9.1", "mask": 24 }]);
                    Ok::<_, HandlerError>(json!({ "interface": [
                        { "interface": "lan", "up": true, "l3_device": "br-lan", "ipv4-address": lan },
                        { "interface": "guest", "up": true, "l3_device": "br-guest", "ipv4-address": guest },
                    ] }))
                },
            ),
            Object::new("service").method(
                "list",
                &[("name", ArgType::String)],
                move |_c: Call, _a: Value| {
                    let services = services.clone();
                    async move { Ok::<_, HandlerError>(services) }
                },
            ),
        ]
    }

    #[tokio::test]
    async fn a_tunnel_whose_client_is_refused_stays_shut_and_the_other_works() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        two_tunnels(dir.path());
        let (web, asked) = picky_web("VPN wg_out2 (").await;
        let fake = FakeUbusd::start().unwrap();
        let sys = Bus::start_at(fake.path(), two_networks());
        sys.connected(Duration::from_secs(5)).await.unwrap();
        let bus = Bus::start_at(fake.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();

        let runner = FakeRunner::new();
        let mut m = Monitor::new(env(dir.path(), runner.clone(), Some(web)));
        let ids = |m: &Monitor<FakeRunner>, t: &str| m.state()["vpn"][t]["ids"].clone();
        for _ in 0..2 {
            m.vpn_sync(&bus).await;
            assert_eq!(ids(&m, "wg_out"), json!(["192.168.1.0/24"]));
            assert_eq!(m.state()["vpn"]["wg_out2"]["state"], json!("tunnel"));
            assert_eq!(ids(&m, "wg_out2"), json!([]), "its guard knows no device");
            assert_eq!(m.refused, ["Through the VPN wg_out2 (MilkFlint)"]);
        }
        let said = |r: &FakeRunner| {
            let has = |c: &&Cmd| c.display().contains("AdGuard Home didn't take");
            r.seen().iter().filter(has).count()
        };
        assert_eq!(said(&runner), 1, "said once, tried again quietly");
        assert!(
            asked
                .lock()
                .unwrap()
                .iter()
                .any(|r| r.contains("wg_out2 ("))
        );
    }

    #[tokio::test]
    async fn settings_that_cannot_be_read_change_no_redirect_and_no_tunnel() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        two_tunnels(dir.path());
        let config = |name: &str| dir.path().join("etc/config").join(name);
        let read = |name: &str| std::fs::read_to_string(config(name)).unwrap_or_default();
        let zones = read("firewall").replace(
            "option name 'lan'\n",
            "option name 'lan'\n\toption input 'ACCEPT'\n",
        );
        std::fs::write(config("firewall"), zones).unwrap();
        let (web, _asked) = picky_web("nobody").await;
        let (_fake, _system, bus) = served(two_networks()).await;
        let mut m = Monitor::new(env(dir.path(), FakeRunner::new(), Some(web)));
        let mut look = async || {
            m.reread().await;
            m.tick(&bus).await;
            m.vpn_sync(&bus).await;
            ["home", "vpn"].map(|k| m.state()[k].clone())
        };
        let _first = look().await;
        let was = look().await;
        assert_eq!(was[0], json!(["br-lan"]));
        assert_eq!(was[1]["wg_out"]["ids"], json!(["192.168.1.0/24"]));
        assert_eq!(was[1]["wg_out2"]["ids"], json!(["192.168.9.0/24"]));
        for name in ["firewall", "network", "milkflint", "dhcp", "openvpn"] {
            let good = read(name);
            std::fs::write(config(name), format!("{good}config 'half\n")).unwrap();
            assert_eq!(look().await, was, "{name}");
            std::fs::write(config(name), good).unwrap();
        }
    }

    /// ... and AdGuard Home keeps the clients it has: with no tunnel, and
    /// at a monitor's first look, which knows of none yet.
    #[tokio::test]
    async fn settings_that_cannot_be_read_take_no_client_away() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let config = |name: &str| dir.path().join("etc/config").join(name);
        let ann = "config person 'devctl_annx'\n\toption name 'Ann'\n\toption safesearch '1'\n\tlist device '02:00:00:00:00:01'\n";
        let host = "config host\n\toption mac '02:00:00:00:00:01'\n\toption ip '192.168.1.11'\n";
        std::fs::write(config("milkflint"), ann).unwrap();
        std::fs::write(config("dhcp"), host).unwrap();
        let client = |name: &str, id: &str| {
            json!({ "name": name, "ids": [id], "upstreams": [], "tags": ["user_child"],
                "safe_search": { "enabled": true, "bing": true } })
        };
        let start = vec![
            client("Device control: Ann", "192.168.1.11"),
            client(&model::vpn_client_name("wg_out"), "192.168.1.20"),
        ];
        let (web, clients) = clients_web(start.clone()).await;
        let (_fake, _system, bus) = served(two_networks()).await;
        let mut m = Monitor::new(env(dir.path(), FakeRunner::new(), Some(web)));
        for name in vpn::CONFIGS {
            let good = std::fs::read_to_string(config(name)).ok();
            let half = format!("{}config 'half\n", good.clone().unwrap_or_default());
            std::fs::write(config(name), half).unwrap();
            m.vpn_sync(&bus).await;
            assert_eq!(*clients.lock().unwrap(), start, "{name}");
            match good {
                Some(text) => std::fs::write(config(name), text).unwrap(),
                None => std::fs::remove_file(config(name)).unwrap(),
            }
        }
        // read again: the tunnel is gone, and its client
        m.vpn_sync(&bus).await;
        let now = clients.lock().unwrap().clone();
        assert_eq!(now.len(), 2, "hers and the router's own");
        assert_eq!(now[0], start[0]);
    }

    #[tokio::test]
    async fn a_guard_knows_only_what_adguard_home_already_has() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let mut m = Monitor::new(env(dir.path(), FakeRunner::new(), None));
        let tunnel = |ids: Value, port: i64| json!({ "state": "tunnel", "mark": "0x10000000", "port": port, "source": "vpn", "ids": ids });
        m.set(
            "vpn",
            json!({ "wg_out": tunnel(json!(["192.168.1.8"]), 5455) }),
        );
        let before = |m: &Monitor<FakeRunner>, want: Value| {
            let map = Map::from_iter([("wg_out".to_owned(), want)]);
            m.vpn_before(&map)["wg_out"].clone()
        };
        // a device added waits, one taken off is gone at once
        let more = json!(["192.168.1.8", "192.168.1.9"]);
        let held = before(&m, tunnel(more.clone(), 5455));
        assert_eq!(held["ids"], json!(["192.168.1.8"]));
        assert_eq!(before(&m, tunnel(json!([]), 5455))["ids"], json!([]));
        // another way out: none is known for it
        assert_eq!(before(&m, tunnel(more, 5456))["ids"], json!([]));
        // no longer looked up through it: guarded until its client is gone
        let direct = json!({ "state": "direct", "mark": "0x10000000" });
        assert_eq!(before(&m, direct.clone())["state"], json!("tunnel"));
        m.set("vpn", json!({}));
        assert_eq!(before(&m, direct.clone()), direct);
    }

    /// Every look asks ubus, which may not answer (it is stopped before the
    /// monitors, or starting): procd kills a monitor that takes longer than
    /// five seconds to stop, and its redirect would stay with nothing behind.
    #[tokio::test]
    async fn stopped_while_ubus_is_away_it_takes_the_redirect_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let runner = Arc::new(FakeRunner::new());
        let mut e = env(dir.path(), FakeRunner::new(), None);
        e.host.runner = Arc::clone(&runner);
        let bus = Bus::start_at(dir.path().join("no-ubusd"), Vec::new());
        let stop = tokio::time::sleep(Duration::from_millis(50));
        let ended =
            tokio::time::timeout(Duration::from_secs(5), watch(Monitor::new(e), &bus, stop));
        assert_eq!(ended.await, Ok(()));
        let ran: Vec<String> = runner.seen().iter().map(Cmd::display).collect();
        assert_eq!(
            ran.last().map(String::as_str),
            Some("/usr/sbin/nft destroy table inet milkflint_adguardhome")
        );
    }

    /// The home network's address moved from `192.168.1.1` to `10.0.0.1`.
    fn moved(dir: &std::path::Path) {
        std::fs::write(
            dir.join("etc/config/network"),
            "config interface 'lan'\n\toption ipaddr '10.0.0.1/24'\n",
        )
        .unwrap();
    }

    #[tokio::test]
    async fn its_web_interface_follows_the_routers_address() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let conf = dir.path().join(CONFIG.trim_start_matches('/'));
        let at = |address: &str| {
            let text = std::fs::read_to_string(&conf).unwrap();
            text.contains(&format!("address: {address}\n"))
        };
        assert!(at("192.168.1.1:3000"));
        // nothing moved: nothing looked at
        let m = Monitor::new(env(dir.path(), FakeRunner::new(), None));
        m.follow_lan_address().await;
        assert_eq!(m.env.runner.seen().len(), 0);

        // the router still has the address it is at (a second one)
        moved(dir.path());
        let addr = "/sbin/ip -4 -o addr show";
        let still = "3: br-lan    inet 192.168.1.1/24 brd 192.168.1.255 scope global br-lan";
        let runner = FakeRunner::new().answer(addr, Output::ok(still));
        let m = Monitor::new(env(dir.path(), runner, None));
        m.follow_lan_address().await;
        assert_eq!(m.env.runner.seen().len(), 1);
        assert!(at("192.168.1.1:3000"));

        // gone: moved, with what AdGuard Home wrote as it stopped
        let flushed = conf.clone();
        let now = "3: br-lan    inet 10.0.0.1/24 brd 10.0.0.255 scope global br-lan";
        let runner = Doing::new(FakeRunner::new().answer(addr, Output::ok(now))).on(
            "/etc/init.d/adguardhome stop",
            move |_| {
                let text = std::fs::read_to_string(&flushed).unwrap();
                std::fs::write(&flushed, format!("{text}flushed: true\n")).unwrap();
            },
        );
        let m = Monitor::new(env(dir.path(), runner, None));
        m.follow_lan_address().await;
        assert!(at("10.0.0.1:3000"));
        let text = std::fs::read_to_string(&conf).unwrap();
        assert!(text.ends_with("flushed: true\n"));
        let ran: Vec<String> = m.env.runner.fake.seen().iter().map(Cmd::display).collect();
        assert_eq!(
            ran,
            [
                addr.to_owned(),
                "/usr/bin/logger -t milkflint-adguardhome the router's address changed: AdGuard Home's web interface moves to 10.0.0.1:3000".to_owned(),
                "/etc/init.d/adguardhome stop".to_owned(),
                format!("/bin/chown adguardhome:adguardhome {CONFIG}"),
                "/etc/init.d/adguardhome start".to_owned(),
            ]
        );
    }

    /// An address set by hand in its settings isn't MilkFlint's to move.
    #[tokio::test]
    async fn an_address_of_the_owners_stays() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        moved(dir.path());
        let conf = dir.path().join(CONFIG.trim_start_matches('/'));
        let ours = std::fs::read_to_string(&conf).unwrap();
        for theirs in ["192.168.1.1:8080", "'[::]:3000'", "agh.lan:3000", ""] {
            let text = ours.replace("192.168.1.1:3000", theirs);
            std::fs::write(&conf, &text).unwrap();
            let m = Monitor::new(env(dir.path(), FakeRunner::new(), None));
            m.follow_lan_address().await;
            assert_eq!(m.env.runner.seen().len(), 0, "{theirs}");
            assert_eq!(std::fs::read_to_string(&conf).unwrap(), text);
        }
    }

    /// Its init sends SIGHUP when the networks changed.
    #[tokio::test]
    async fn a_reload_is_seen_between_its_looks() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let (_fake, _procd, bus) = served(system_objects(true)).await;
        let m = Monitor::new(env(dir.path(), FakeRunner::new(), None));
        let state = dir.path().join(STATE.trim_start_matches('/'));
        let conf = dir.path().join(CONFIG.trim_start_matches('/'));
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let script = async {
            // its first look is over
            until(|| state.exists()).await;
            moved(dir.path());
            signal_self(milkflint_sys::signal::Signal::Hup);
            until(|| {
                std::fs::read_to_string(&conf).is_ok_and(|t| t.contains("address: 10.0.0.1:3000"))
            })
            .await;
            stop.send(()).unwrap();
        };
        let ends = async {
            stopped.await.unwrap();
        };
        let ((), ()) = tokio::join!(watch(m, &bus, ends), script);
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&state).unwrap()).unwrap();
        assert_eq!(saved["reason"], json!("monitor stopped"));
    }

    /// Device control's clients changed as they are around the VPN's: what
    /// the page is told, and whether any had to be.
    async fn safesearch(m: &Monitor<FakeRunner>, vpn: &Map<String, Value>) -> (Value, bool) {
        let list = m.clients().await.unwrap();
        let theirs = Monitor::<FakeRunner>::theirs(&list);
        let mut people = m.devctl_let_go(vpn, &list, &theirs).await;
        m.devctl_take(&mut people, &list).await;
        (people.report, people.changed)
    }

    /// Device control's people with `SafeSearch` are clients of its own; a
    /// device a tunnel or a client of its web interface has is left to them.
    #[tokio::test]
    async fn people_with_safesearch_are_clients() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let person = |id: &str, name: &str, macs: &[&str]| {
            let macs = macs.join("'\n\tlist device '");
            format!(
                "config person 'devctl_{id}'\n\toption name '{name}'\n\toption safesearch '1'\n\tlist device '{macs}'\n"
            )
        };
        let milkflint = dir.path().join("etc/config/milkflint");
        std::fs::write(
            &milkflint,
            [
                person("aaaa", "Ann", &["02:00:00:00:00:01", "02:00:00:00:00:02"]),
                person("bbbb", "Ann", &["02:00:00:00:00:03"]),
                // A shared tablet mustn't stop Bob's own device being added.
                person("cccc", "Bob", &["02:00:00:00:00:04", "02:00:00:00:00:01"]),
                // away: no address
                person("dddd", "Cat", &["02:00:00:00:00:05"]),
            ]
            .concat(),
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("tmp")).unwrap();
        std::fs::write(
            dir.path().join("tmp/dhcp.leases"),
            "1 02:00:00:00:00:01 192.168.1.11 a *\n1 02:00:00:00:00:02 192.168.1.12 b *\n\
             1 02:00:00:00:00:03 192.168.1.13 c *\n1 02:00:00:00:00:04 192.168.1.14 d *\n",
        )
        .unwrap();
        let had = |name: &str, ids: Value| json!({ "name": name, "ids": ids, "tags": ["t"], "safe_search": { "enabled": true, "bing": false } });
        let (web, clients) = clients_web(vec![
            json!({ "name": "Printer", "ids": ["192.168.1.12"] }),
            had("Device control: Gone", json!(["192.168.1.99"])),
            had("Device control: Cat", json!(["192.168.1.15"])),
            had("Device control: Bob", json!(["192.168.1.40"])),
        ])
        .await;
        // two networks, one of them a tunnel's
        let neigh = "192.168.1.11 dev br-lan lladdr 02:00:00:00:00:01 REACHABLE\n\
                     fd00::11 dev br-lan lladdr 02:00:00:00:00:01 STALE\n\
                     fd00:1::11 dev br-guest lladdr 02:00:00:00:00:01 STALE\n\
                     fd00::13 dev br-lan lladdr 02:00:00:00:00:03 STALE\n\
                     fd00:9::14 dev br-lan lladdr 02:00:00:00:00:04 STALE";
        let runner = FakeRunner::new()
            .answer("/sbin/ip neigh show", Output::ok(neigh))
            .answer("/sbin/ip neigh show", Output::ok(neigh));
        let m = Monitor::new(env(dir.path(), runner, Some(web)));
        let ids = json!(["192.168.1.13", "FD00:0:0::13", "fd00:1::/64"]);
        let tunnel = json!({ "state": "tunnel", "ids": ids });
        let vpn = Map::from_iter([("wg_out".to_owned(), tunnel)]);
        for changed in [true, false] {
            assert_eq!(
                safesearch(&m, &vpn).await,
                (
                    json!({ "people": 4, "skipped": {
                        "devctl_aaaa": ["192.168.1.12", "fd00:1::11"],
                        "devctl_bbbb": ["192.168.1.13", "fd00::13"],
                        "devctl_cccc": ["192.168.1.11", "fd00:1::11", "fd00::11"],
                    } }),
                    changed
                )
            );
        }
        let list = clients.lock().unwrap().clone();
        let names: Vec<&str> = list.iter().filter_map(|c| c["name"].as_str()).collect();
        assert_eq!(
            names,
            ["Printer", "Device control: Bob", "Device control: Ann"]
        );
        // Bob's keeps what was set for him, with every engine on
        assert_eq!(list[1]["ids"], json!(["192.168.1.14", "fd00:9::14"]));
        assert_eq!(list[1]["tags"], json!(["t"]));
        let every = json!({ "enabled": true, "bing": true });
        assert_eq!(list[1]["safe_search"], every);
        assert_eq!(list[2]["ids"], json!(["192.168.1.11", "fd00::11"]));
        assert_eq!(list[2]["safe_search"], every);
    }

    #[tokio::test]
    async fn safesearch_follows_two_devices_that_swap_addresses() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let configs = dir.path().join("etc/config");
        std::fs::write(
            configs.join("milkflint"),
            "config person 'devctl_aaaa'\n option name 'Ann'\n option safesearch '1'\n list device '02:00:00:00:00:01'\n list device '02:00:00:00:00:03'\n\
             config person 'devctl_bbbb'\n option name 'Bob'\n option safesearch '1'\n list device '02:00:00:00:00:02'\n",
        )
        .unwrap();
        std::fs::write(
            configs.join("dhcp"),
            "config host\n option mac '02:00:00:00:00:01'\n option ip '192.168.1.11'\n\
             config host\n option mac '02:00:00:00:00:02'\n option ip '192.168.1.12'\n\
             config host\n option mac '02:00:00:00:00:03'\n option ip '192.168.1.14'\n",
        )
        .unwrap();
        let client = |name: &str, ids: &[&str]| {
            json!({ "name": format!("Device control: {name}"), "ids": ids,
                "safe_search": { "enabled": true, "bing": true }, "tags": [name] })
        };
        let printer = json!({ "name": "Printer", "ids": ["192.168.1.13"] });
        let (web, _) = clients_web(vec![
            client("Ann", &["192.168.1.12", "192.168.1.14"]),
            client("Bob", &["192.168.1.11"]),
            printer.clone(),
        ])
        .await;
        let m = Monitor::new(env(dir.path(), FakeRunner::new(), Some(web)));
        for change in [true, false] {
            assert_eq!(
                safesearch(&m, &Map::new()).await,
                (json!({ "people": 2, "skipped": {} }), change)
            );
            let saved = m.clients().await.unwrap();
            assert_eq!(saved.len(), 3);
            assert!(
                saved.contains(&client("Ann", &["192.168.1.11", "192.168.1.14"])),
                "{saved:?}"
            );
            assert!(
                saved.contains(&client("Bob", &["192.168.1.12"])),
                "{saved:?}"
            );
            assert!(saved.contains(&printer));
        }
    }

    /// Addresses go between a tunnel's client and a person's in one save, in
    /// either direction or both: each is taken by its new one at once, and
    /// no client loses what was set for it in AdGuard Home.
    #[tokio::test]
    async fn addresses_go_between_the_vpns_clients_and_safesearchs() {
        let vpn_one = model::vpn_client_name("wg_out");
        let vpn_two = model::vpn_client_name("wg_out2");
        let ann = "Device control: Ann".to_owned();
        let bob = "Device control: Bob".to_owned();
        // Ann's, Bob's, the first tunnel's and the second's: before, after
        let at = |n: &[u8]| -> Vec<String> { n.iter().map(|n| format!("192.168.1.{n}")).collect() };
        let moves: [[[&[u8]; 4]; 2]; 8] = [
            // two devices trade places
            [[&[10], &[11], &[20], &[21]], [&[20], &[11], &[10], &[21]]],
            // every one does
            [[&[10], &[11], &[20], &[21]], [&[20], &[21], &[10], &[11]]],
            [[&[10], &[11], &[20], &[21]], [&[21], &[20], &[11], &[10]]],
            // each a step on
            [[&[10], &[11], &[20], &[21]], [&[11], &[20], &[21], &[10]]],
            [[&[10], &[11], &[20], &[21]], [&[21], &[10], &[11], &[20]]],
            // one way
            [
                [&[10, 12], &[11], &[20], &[21]],
                [&[10], &[11], &[20, 12], &[21]],
            ],
            [
                [&[10], &[11], &[20, 22], &[21]],
                [&[10, 22], &[11], &[20], &[21]],
            ],
            // the only one either way, for one it hasn't had
            [[&[10], &[11], &[20], &[21]], [&[20], &[11], &[30], &[21]]],
        ];
        for [before, after] in moves {
            let dir = tempfile::tempdir().unwrap();
            router(dir.path(), true, true);
            let (mut people, mut hosts) = (Vec::new(), Vec::new());
            for (name, addresses) in [("Ann", after[0]), ("Bob", after[1])] {
                let id = name.to_ascii_lowercase();
                people.push(format!(
                    "config person 'devctl_{id}x'\n\toption name '{name}'\n\toption safesearch '1'\n"
                ));
                for n in addresses {
                    let mac = format!("02:00:00:00:00:{n:02}");
                    people.push(format!("\tlist device '{mac}'\n"));
                    hosts.push(format!(
                        "config host\n\toption mac '{mac}'\n\toption ip '192.168.1.{n}'\n"
                    ));
                }
            }
            std::fs::write(dir.path().join("etc/config/milkflint"), people.concat()).unwrap();
            std::fs::write(dir.path().join("etc/config/dhcp"), hosts.concat()).unwrap();
            let names = [&ann, &bob, &vpn_one, &vpn_two];
            let start = names.iter().zip(before).map(|(name, ids)| {
                json!({ "name": name, "ids": at(ids), "upstreams": [], "tags": [name],
                    "safe_search": { "enabled": true }, "ignore_statistics": true })
            });
            let (web, clients) = clients_web(start.collect()).await;
            let m = Monitor::new(env(dir.path(), FakeRunner::new(), Some(web)));
            let tunnel =
                |ids: &[u8], port: u16| json!({ "state": "tunnel", "ids": at(ids), "port": port });
            let vpn = Map::from_iter([
                ("wg_out".to_owned(), tunnel(after[2], 5455)),
                ("wg_out2".to_owned(), tunnel(after[3], 5456)),
            ]);
            let mut first = Vec::new();
            for look in 0..2 {
                let list = m.clients().await.unwrap();
                let told = m.change_clients(&mut vpn.clone(), list).await;
                assert_eq!(
                    told,
                    (json!({ "people": 2, "skipped": {} }), Some(Vec::new())),
                    "{before:?} to {after:?}"
                );
                let now = clients.lock().unwrap().clone();
                for (name, ids) in names.iter().zip(after) {
                    let what = format!("{name}: {before:?} to {after:?}");
                    let client = now.iter().find(|c| c["name"] == json!(name)).expect(&what);
                    let mut has = model::strings_of(client, "ids");
                    has.sort();
                    let mut wants = at(ids);
                    wants.sort();
                    assert_eq!(has, wants, "{what}");
                    assert_eq!(client["tags"], json!([name]), "{what}");
                    assert_eq!(client["ignore_statistics"], true, "{what}");
                }
                assert_eq!(now.len(), 5, "and the router's own");
                if look == 0 {
                    first = now;
                } else {
                    assert_eq!(now, first, "nothing is left to change");
                }
            }
        }
    }

    /// Two people of one name are two clients.
    #[tokio::test]
    async fn people_of_one_name_are_told_apart() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let person = |id: &str, mac: &str| model::Person {
            id: format!("devctl_{id}"),
            name: "Ann".to_owned(),
            macs: vec![mac.to_owned()],
        };
        let people = [
            person("aaaa", "02:00:00:00:00:01"),
            person("bbbb", "02:00:00:00:00:03"),
        ];
        let m = Monitor::new(env(dir.path(), FakeRunner::new(), None));
        let (wanted, skipped) = m
            .devctl_wanted(&people, &Map::new(), &IndexMap::new())
            .await;
        assert_eq!(
            wanted.keys().collect::<Vec<_>>(),
            ["Device control: Ann", "Device control: Ann (bbbb)"]
        );
        assert_eq!(skipped, Map::new());
        // The generated suffix can itself be part of someone's name.
        let named = model::Person {
            name: "Ann (bbbb)".to_owned(),
            ..person("cccc", "02:00:00:00:00:02")
        };
        let [first, last] = people;
        let (wanted, _) = m
            .devctl_wanted(&[first, named, last], &Map::new(), &IndexMap::new())
            .await;
        assert_eq!(wanted.len(), 3);
    }

    /// Its own `SafeSearch` setting can't be read: the two every version has.
    #[tokio::test]
    async fn safesearch_without_its_list_of_engines() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let m = Monitor::new(env(
            dir.path(),
            FakeRunner::new(),
            Some(fake_web("{}").await),
        ));
        assert_eq!(
            Value::Object(m.engines().await),
            json!({ "enabled": true, "youtube": true })
        );
    }

    /// What each tunnel's devices ask, by its settings and how it is.
    #[tokio::test]
    async fn each_tunnels_devices_and_whom_they_ask() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        two_tunnels(dir.path());
        let append = |f: &str, text: &str| {
            let path = dir.path().join(f);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let had = std::fs::read_to_string(&path).unwrap_or_default();
            std::fs::write(path, format!("{had}{text}")).unwrap();
        };
        // of the home, one device: with an address, and one it isn't for
        append(
            "etc/config/firewall",
            "\tlist src_mac '02:00:00:00:00:01'\n\
             config rule 'wg_out_mark_lan'\n\tlist src_mac '02:00:00:00:00:01'\n\
             config rule 'wg_out2_mark_guest'\n\toption src 'guest'\n\tlist src_mac '!02:00:00:00:00:02'\n\
             config rule 'wg_out3_mark_lan'\n\toption src 'lan'\n\toption target 'MARK'\n",
        );
        // a third without DNS of its own, and one for no device
        append(
            "etc/config/network",
            "config interface 'wg_out3'\n\toption proto 'wireguard'\n\
             config rule 'wg_out3_via'\n\toption mark '0x30000000/0xf0000000'\n\
             config interface 'wg_out4'\n\toption proto 'wireguard'\n",
        );
        append(
            "tmp/dhcp.leases",
            "1 02:00:00:00:00:01 192.168.1.11 a *\n1 02:00:00:00:00:02 192.168.9.12 b *\n",
        );
        // the guests' is down, without a kill switch
        append(
            vpn::state_file("wg_out2").trim_start_matches('/'),
            "{ \"up\": false }",
        );
        let (_fake, _system, bus) = served(networks_with(&["dns_wg_out2"], true)).await;
        let m = Monitor::new(env(dir.path(), FakeRunner::new(), None));
        let wanted = m.vpn_wanted(&bus).await.unwrap();
        assert_eq!(
            wanted.keys().collect::<Vec<_>>(),
            ["wg_out", "wg_out2", "wg_out3"]
        );
        let first = &wanted["wg_out"];
        assert_eq!(first["state"], json!("forwarder"), "its own isn't up yet");
        assert_eq!(first["ids"], json!(["192.168.1.11"]));
        let guests = &wanted["wg_out2"];
        assert_eq!(guests["state"], json!("direct"));
        assert_eq!(guests["ids"], json!(["192.168.9.0/24"]));
        assert_eq!(guests["skip"], json!(["192.168.9.12"]));
        assert_eq!(guests["source"], json!("vpn"));
        assert_eq!(
            wanted["wg_out3"],
            json!({ "state": "automatic", "mark": "0x30000000" })
        );
    }

    /// AdGuard Home's monitor, a clock and the state it is in.
    struct Look {
        m: Monitor<FakeRunner>,
        clock: FakeClock,
        bus: Bus,
        _served: (FakeUbusd, Bus),
        _dir: tempfile::TempDir,
    }

    impl Look {
        /// A monitor of an AdGuard Home that runs, or doesn't, at `dns`.
        async fn new(dns: Option<SocketAddr>, runs: bool, web: Option<String>) -> Self {
            let dir = tempfile::tempdir().unwrap();
            router(dir.path(), true, true);
            two_tunnels(dir.path());
            let mut e = env(dir.path(), FakeRunner::new(), web);
            let clock = FakeClock::new(1_800_000_000);
            e.host.clock = Arc::new(clock.clone());
            // nothing listens at the one it has without
            e.dns = dns.unwrap_or(e.dns);
            let (fake, server, bus) = served(networks_with(&["dns_wg_out"], runs)).await;
            Self {
                m: Monitor::new(e),
                clock,
                bus,
                _served: (fake, server),
                _dir: dir,
            }
        }

        /// A tick `secs` later: its state and why.
        async fn after(&mut self, secs: u64) -> (String, String) {
            self.clock.advance(Duration::from_secs(secs));
            self.m.tick(&self.bus).await;
            let of = |k| self.m.get_str(k).unwrap().to_owned();
            (of("state"), of("reason"))
        }

        fn ran(&self, what: &str) -> usize {
            let seen = self.m.env.runner.seen();
            seen.iter()
                .filter(|c| c.display().starts_with(what))
                .count()
        }
    }

    fn state(st: &str, reason: &str) -> (String, String) {
        (st.to_owned(), reason.to_owned())
    }

    /// procd gave up on it: started again, sooner while lookups fail.
    #[tokio::test]
    async fn stopped_it_is_started_again() {
        let start = "/etc/init.d/adguardhome start";
        for (answered, st, every) in [(false, "fallback", 300), (true, "blocking", 30)] {
            let mut l = Look::new(None, false, None).await;
            l.m.set("answered", json!(answered));
            let stopped = state(st, "stopped");
            assert_eq!(l.after(0).await, stopped);
            assert_eq!(l.after(every - 1).await, stopped);
            assert_eq!(l.ran(start), 0, "{st}");
            assert_eq!(l.after(1).await, stopped);
            assert_eq!(l.ran(start), 1, "{st}");
            assert_eq!(l.after(every - 1).await, stopped);
            assert_eq!(l.ran(start), 1, "{st}: once a time");
            assert_eq!(l.after(1).await, stopped);
            assert_eq!(l.ran(start), 2, "{st}");
            assert_eq!(l.m.state()["restarts"], json!(2));
        }
    }

    /// The page stops it for a change: no lookup waits on it meanwhile, and
    /// a pause over before the monitor looked is seen too.
    #[tokio::test]
    async fn a_pause_takes_its_redirect_out() {
        let dns = echo_dns().await;
        let mut l = Look::new(Some(dns), true, None).await;
        assert_eq!(l.after(0).await, state("active", "answering"));
        assert_eq!(l.m.state()["answered"], json!(true));
        for until in ["1800000100", "1700000000"] {
            assert!(l.m.env.write_atomic(PAUSE, until, 0o644));
            assert_eq!(l.after(1).await, state("starting", "restarting"), "{until}");
            assert_eq!(l.m.state()["answered"], json!(false));
            assert!(!l.m.redirect_on);
        }
        assert_eq!(l.after(1).await, state("active", "answering"));
    }

    /// The clock set back by a day: a pause that is over isn't one again,
    /// for a day of unfiltered lookups.
    #[tokio::test]
    async fn a_pause_that_is_over_stays_over_when_the_clock_goes_back() {
        let dns = echo_dns().await;
        let mut l = Look::new(Some(dns), true, None).await;
        assert!(l.m.env.write_atomic(PAUSE, "1800000001", 0o644));
        assert_eq!(l.after(0).await, state("starting", "restarting"));
        assert_eq!(l.after(1).await, state("active", "answering"));
        l.clock.set_wall(1_800_000_000 - 86_400);
        assert_eq!(l.after(1).await, state("active", "answering"));
    }

    /// A tunnel's forwarder that isn't up yet is looked at every second.
    #[tokio::test]
    async fn a_tunnel_waiting_for_its_forwarder_is_looked_at_often() {
        let dns = echo_dns().await;
        let (web, _clients) = clients_web(Vec::new()).await;
        let mut l = Look::new(Some(dns), true, Some(web)).await;
        assert_eq!(l.after(0).await, state("active", "answering"));
        assert_eq!(l.m.state()["vpn"]["wg_out2"]["state"], json!("forwarder"));
        let looked = l.m.vpn_at;
        assert_eq!(l.after(1).await, state("active", "answering"));
        assert_eq!(l.m.vpn_at, looked + 1);
    }

    /// The home network's devices go through a tunnel whose client AdGuard
    /// Home doesn't take: asked again in 5 seconds, not 10. The guests go
    /// through none.
    #[tokio::test]
    async fn a_client_it_does_not_take_is_tried_again_soon() {
        let dns = echo_dns().await;
        let (web, _asked) = picky_web("VPN (").await;
        let mut l = Look::new(Some(dns), true, Some(web)).await;
        let firewall = "config zone\n\toption name 'lan'\n\tlist network 'lan'\n\
                        config rule 'wg_out_mark_lan'\n\toption src 'lan'\n\toption target 'MARK'\n";
        assert!(
            l.m.env
                .write_atomic("/etc/config/firewall", firewall, 0o644)
        );
        let on = state("active", "answering");
        assert_eq!(l.after(0).await, on);
        assert_eq!(l.m.refused, ["Through the VPN (MilkFlint)"]);
        assert_eq!(l.m.state()["vpn"].as_object().unwrap().len(), 1);
        let looked = l.m.vpn_at;
        assert_eq!(l.after(4).await, on);
        assert_eq!(l.m.vpn_at, looked);
        assert_eq!(l.after(1).await, on);
        assert_eq!(l.m.vpn_at, looked + 5);
    }

    /// The table can't be written (a full /tmp): lookups aren't said to go
    /// to it, and it is tried again.
    #[tokio::test]
    async fn a_table_that_cannot_be_written_is_no_redirect() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let runner = FakeRunner::new().answer("/usr/sbin/nft -f", Output::ok(""));
        let mut m = Monitor::new(env(dir.path(), runner.clone(), None));
        let file = dir.path().join(NFT_FILE.trim_start_matches('/'));
        std::fs::create_dir_all(&file).unwrap();
        m.redirect(true).await;
        assert!(!m.redirect_on);
        assert_eq!(runner.seen().len(), 0);
        std::fs::remove_dir(&file).unwrap();
        m.redirect(true).await;
        assert!(m.redirect_on);
    }

    /// The client of a tunnel that is gone and one that can't let go of an
    /// address: named while AdGuard Home refuses the change.
    #[tokio::test]
    async fn the_clients_it_does_not_take_are_named() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let gone = model::vpn_client_name("wg_out4");
        let first = model::vpn_client_name("wg_out");
        let had = |name: &str, ids: Value| json!({ "name": name, "ids": ids });
        let list = vec![
            had(&gone, json!(["192.168.1.40"])),
            had(&first, json!(["192.168.1.10", "192.168.1.11"])),
        ];
        let tunnel = json!({ "state": "tunnel", "ids": ["192.168.1.10"], "port": 5455 });
        let vpn = Map::from_iter([("wg_out".to_owned(), tunnel)]);

        let (web, _asked) = picky_web("/control/clients/").await;
        let m = Monitor::new(env(dir.path(), FakeRunner::new(), Some(web)));
        let refused = m.vpn_clients(&mut vpn.clone(), list.clone()).await.unwrap();
        assert_eq!(refused, [gone.clone(), first.clone()], "each once");

        // it takes them: one goes, the other keeps the one address
        let (web, clients) = clients_web(list.clone()).await;
        let m = Monitor::new(env(dir.path(), FakeRunner::new(), Some(web)));
        assert_eq!(
            m.vpn_clients(&mut vpn.clone(), list).await,
            Some(Vec::new())
        );
        let now = clients.lock().unwrap().clone();
        assert_eq!(now.len(), 2, "the tunnel's and the router's own");
        assert_eq!(now[0]["name"], json!(first));
        assert_eq!(now[0]["ids"], json!(["192.168.1.10"]));
        assert_eq!(now[1]["name"], json!(ROUTER_CLIENT));
    }
}
