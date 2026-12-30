//! AdGuard Home's I/O (files, programs, its API, ubus) shared by the page's
//! methods (`milkflint.adguardhome`), the monitor and the CGI, and the
//! methods themselves.

use std::net::SocketAddr;
use std::ops::Deref;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use milkflint_core::{SecretString, names, uc, ucjson};
use milkflint_sys::uci::Batch;
use milkflint_sys::{Cmd, Host, Runner, SystemRunner};
use milkflint_ubus::{Bus, Call, HandlerError, NO_ARGS, Object, Status};
use serde_json::{Map, Value, json};

use super::api;
use super::model::{
    self, AGH_INIT, API_USER, BIN, CONFIG, COOKIE, DNS_PORT, KEY, LICENSES, MONITOR_INIT, OPEN_DIR,
    OPEN_TTL_S, PAUSE, STATE,
};
use super::wire::{
    CREDENTIALS_POLICY, CredentialsArgs, ON_POLICY, OnArgs, SETUP_POLICY, SetupArgs,
};
use super::yaml;

/// MilkFlint's state folder for it.
pub const RUN: &str = "/var/run/milkflint";
/// The password helper (milkflintd's own `bcrypt`).
pub const BCRYPT: &str = "/usr/libexec/milkflint/bcrypt";
/// The figures, kept this long (the page polls every 5 s, Home every 30).
const STATS_S: i64 = 15;
/// Init scripts wait on procd (and AdGuard Home's own start and stop).
const INIT_TIMEOUT: Duration = Duration::from_secs(60);
/// The methods that stop and start AdGuard Home.
const SLOW: Duration = Duration::from_secs(120);

/// Where its files, programs and network are.
#[derive(Debug)]
pub struct Env<R = SystemRunner> {
    /// Files, programs and time.
    pub host: Host<R>,
    /// Its web interface, when not on the home network's address (tests).
    pub web: Option<String>,
    /// Its DNS port.
    pub dns: SocketAddr,
}

impl<R> Deref for Env<R> {
    type Target = Host<R>;

    fn deref(&self) -> &Host<R> {
        &self.host
    }
}

impl Env<SystemRunner> {
    /// The router's.
    pub fn system() -> Self {
        Self {
            host: Host::system(),
            web: None,
            dns: SocketAddr::from(([127, 0, 0, 1], DNS_PORT)),
        }
    }
}

impl<R: Runner> Env<R> {
    /// `write_atomic(path, data, mode)`.
    pub fn write_atomic(&self, path: &str, data: &str, mode: u32) -> bool {
        self.root.write_atomic(path, data.as_bytes(), mode).is_ok()
    }

    /// Whether a program ran and its exit code was 0.
    pub async fn exec(&self, program: &str, args: &[&str]) -> bool {
        let cmd = Cmd::new(program)
            .args(args.iter().copied())
            .timeout(INIT_TIMEOUT);
        self.succeeds(cmd).await
    }

    /// Runs a program whose exit code isn't looked at.
    pub async fn run(&self, program: &str, args: &[&str]) {
        let _: bool = self.exec(program, args).await;
    }

    /// `cmd(...)`: its stdout, trimmed (`None` if it didn't run).
    pub async fn cmd(&self, program: &str, args: &[&str]) -> Option<String> {
        let cmd = Cmd::new(program)
            .args(args.iter().copied())
            .timeout(INIT_TIMEOUT);
        let out = self.host.run(cmd).await?;
        Some(uc::trim(&out.stdout_text()).to_owned())
    }

    /// `logger -t milkflint-adguardhome msg` (the Logs page copies these).
    pub async fn log(&self, msg: &str) {
        self.host.log("milkflint-adguardhome", msg).await;
    }

    /// The program and its service are there.
    pub fn installed(&self) -> bool {
        self.root.is_executable(BIN) && self.root.is_executable(AGH_INIT)
    }

    /// Its web interface's address (the home network's, port 3000).
    pub fn web_address(&self) -> String {
        model::web_address(self.uci("network").as_ref())
    }

    /// Where its API is asked.
    fn api_address(&self) -> String {
        self.web.clone().unwrap_or_else(|| self.web_address())
    }

    /// The monitor's state (`null` when missing or unreadable).
    pub fn read_state(&self) -> Value {
        self.root.read_json(STATE).unwrap_or(Value::Null)
    }

    /// `uses_router_login()`.
    pub fn uses_router_login(&self) -> bool {
        model::uses_router_login(self.uci("milkflint").as_ref(), self.root.exists(CONFIG))
    }

    /// Whether it's turned on.
    pub fn enabled(&self) -> bool {
        model::enabled(self.uci("adguardhome").as_ref())
    }

    /// `random_token(n)`: `n` random letters and digits.
    pub fn random_token(n: usize) -> String {
        let mut b = zeroize::Zeroizing::new(vec![0_u8; n]);
        getrandom::fill(&mut b).map_or_else(|_| String::new(), |()| model::token_of(&b))
    }

    /// A bcrypt hash of a password (cost 10, computed in-process on a
    /// blocking thread without spawning a helper subprocess).
    pub async fn bcrypt(&self, password: &SecretString) -> Option<String> {
        let bytes = password.expose().as_bytes();
        if bytes.is_empty() || bytes.len() > 72 || bytes.contains(&0) {
            return None;
        }
        let pw = zeroize::Zeroizing::new(bytes.to_vec());
        let hashed = tokio::task::spawn_blocking(move || {
            let mut salt = [0_u8; 16];
            getrandom::fill(&mut salt).ok()?;
            let parts = bcrypt::hash_with_salt(&*pw, 10, salt).ok()?;
            Some(parts.format_for_version(bcrypt::Version::TwoB))
        });
        let hash = hashed.await.ok().flatten();
        hash.filter(|h| model::is_hash(h))
    }

    /// MilkFlint's own account's password, made the first time (`make`).
    pub fn api_key(&self, make: bool) -> Option<SecretString> {
        let mut key = zeroize::Zeroizing::new(
            uc::trim(&self.root.read_lossy(KEY).unwrap_or_default()).to_owned(),
        );
        if key.is_empty() && make {
            let fresh = zeroize::Zeroizing::new(Self::random_token(32));
            self.root.mkdir("/etc/milkflint", 0o755);
            let line = zeroize::Zeroizing::new(format!("{}\n", *fresh));
            if fresh.is_empty() || !self.write_atomic(KEY, &line, 0o600) {
                return None;
            }
            self.root.remove(COOKIE);
            key = fresh;
        }
        (!key.is_empty()).then(|| SecretString::new(std::mem::take(&mut *key)))
    }

    /// A fresh session cookie for MilkFlint's account (`agh_session=…`),
    /// leaving its cached one alone.
    pub async fn open_session(&self, secs: u64) -> Option<String> {
        let key =
            SecretString::new(uc::trim(&self.root.read_lossy(KEY).unwrap_or_default()).to_owned());
        if key.is_empty() {
            return None;
        }
        let body = json!({ "name": API_USER, "password": key.expose() });
        let r = api::http(
            &self.api_address(),
            "POST",
            "/control/login",
            Some(&body),
            None,
            secs,
        )
        .await;
        drop(body);
        let r = r.filter(|r| r.status == 200)?;
        model::set_cookie_session(r.headers.get("set-cookie").map_or("", String::as_str))
    }

    /// Ends one of its web sessions (MilkFlint's sign-out).
    pub async fn logout_session(&self, cookie: &str, secs: u64) -> bool {
        if !model::is_session(cookie) {
            return false;
        }
        api::http(
            &self.api_address(),
            "GET",
            "/control/logout",
            None,
            Some(cookie),
            secs,
        )
        .await
        .is_some()
    }

    async fn login(&self, secs: u64) -> Option<SecretString> {
        let c = SecretString::new(self.open_session(secs).await?);
        self.root.mkdir(RUN, 0o700);
        let _ = self.write_atomic(COOKIE, c.expose(), 0o600);
        Some(c)
    }

    /// A call to its API as MilkFlint's account: the reply's JSON (`true`
    /// for an empty or unreadable 200), or `None`.
    pub async fn api(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        secs: u64,
    ) -> Option<Value> {
        let addr = self.api_address();
        let mut cookie = SecretString::new(
            uc::trim(&self.root.read_lossy(COOKIE).unwrap_or_default()).to_owned(),
        );
        let mut r = None;
        if !cookie.is_empty() {
            r = api::http(&addr, method, path, body, Some(cookie.expose()), secs).await;
            // no reply at all: it's down or hung, not signed out
            let _: &model::Reply = r.as_ref()?;
        }
        if r.as_ref()
            .is_none_or(|r| r.status == 401 || r.status == 403)
        {
            cookie = self.login(secs).await?;
            r = api::http(&addr, method, path, body, Some(cookie.expose()), secs).await;
        }
        let r = r.filter(|r| r.status == 200)?;
        Some(model::body_value(&r.body))
    }

    /// Its web sessions dropped (with it stopped), and MilkFlint's cookie.
    pub fn clear_sessions(&self) {
        let work = model::uci_value(
            self.uci("adguardhome")
                .as_ref()
                .and_then(|p| p.get("config", "work_dir")),
        );
        let work = if work.is_null() {
            String::new()
        } else {
            uc::template(Some(&work))
        };
        let work = if work.is_empty() {
            "/srv/adguardhome".to_owned()
        } else {
            work
        };
        self.root.remove(format!("{work}/data/sessions.db"));
        self.root.remove(COOKIE);
    }

    /// The first `AdGuardHome` in `/proc`, by its name.
    pub fn running_pid(&self) -> Option<i64> {
        self.root
            .list("/proc")
            .into_iter()
            .filter(|p| names::digits(p))
            .find(|p| {
                uc::trim(
                    &self
                        .root
                        .read_lossy(format!("/proc/{p}/comm"))
                        .unwrap_or_default(),
                ) == "AdGuardHome"
            })
            .and_then(|p| uc::to_number(&p).as_i64())
    }

    /// Its memory now.
    pub fn memory_kb(&self, pid: i64) -> Option<Value> {
        model::vm_rss_kb(
            &self
                .root
                .read_lossy(format!("/proc/{pid}/status"))
                .unwrap_or_default(),
        )
    }

    /// The installed package's version.
    pub fn package_version(&self) -> Option<String> {
        model::package_version(
            &self
                .root
                .read_lossy("/lib/apk/db/installed")
                .unwrap_or_default(),
        )
    }

    /// An option of `milkflint.adguardhome`, set and committed (the section
    /// made first when it isn't there); whether it was.
    async fn set_ours(&self, option: &str, on: bool) -> bool {
        let (package, section) = ("milkflint", "adguardhome");
        let mut b = Batch::new();
        if self
            .uci(package)
            .and_then(|p| p.section(section).cloned())
            .is_none()
        {
            let _ = b.section(package, section, "adguardhome");
        }
        let _ = b.set(package, section, option, if on { "1" } else { "0" });
        b.apply(self.runner.as_ref()).await.is_ok()
    }

    async fn start_all(&self) {
        self.run(AGH_INIT, &["enable"]).await;
        self.run(AGH_INIT, &["start"]).await;
        self.run(MONITOR_INIT, &["enable"]).await;
        self.run(MONITOR_INIT, &["restart"]).await;
    }

    /// On (its service and the monitor), or off (the redirect first, so no
    /// lookup waits on it); `false`, and neither, when that isn't saved.
    async fn set_enabled(&self, on: bool) -> bool {
        // `adguardhome.config` is the package's own: never made here
        let there = self
            .uci("adguardhome")
            .is_some_and(|p| p.section("config").is_some());
        if on && !there {
            return false;
        }
        if there {
            let mut b = Batch::new();
            let _ = b.set(
                "adguardhome",
                "config",
                "enabled",
                if on { "1" } else { "0" },
            );
            if b.apply(self.runner.as_ref()).await.is_err() {
                return false;
            }
        }
        if on {
            self.start_all().await;
        } else {
            self.run(MONITOR_INIT, &["stop"]).await;
            self.run(AGH_INIT, &["stop"]).await;
            self.run(AGH_INIT, &["disable"]).await;
        }
        true
    }

    /// While the page changes its settings: the monitor's redirect off, and
    /// a state saying so at once; then (`on` false) a trace of a second the
    /// monitor is sure to see.
    async fn pause(&self, on: bool) {
        self.root.mkdir(RUN, 0o755);
        if on {
            let until = self.now().saturating_add(180);
            let _ = self.write_atomic(PAUSE, &until.to_string(), 0o644);
            self.run("/usr/sbin/nft", &["delete", "table", "inet", model::TABLE])
                .await;
            super::release_dns(&self.root).await;
            let mut st = self.read_state().as_object().cloned().unwrap_or_default();
            let now = self.now();
            for (k, v) in [
                ("state", json!("starting")),
                ("reason", json!("restarting")),
                ("answered", json!(false)),
                ("since", json!(now)),
                ("checked", json!(now)),
            ] {
                drop(st.insert(k.to_owned(), v));
            }
            let _ = self.write_atomic(STATE, &ucjson::to_string(&Value::Object(st)), 0o644);
        } else {
            let _ = self.write_atomic(PAUSE, &self.now().saturating_add(1).to_string(), 0o644);
        }
    }

    /// Its settings written (root and it only).
    async fn save_config(&self, text: &str) -> bool {
        self.root.mkdir("/etc/adguardhome", 0o700);
        if !self.write_atomic(CONFIG, text, 0o600) {
            return false;
        }
        self.run(
            "/bin/chown",
            &["adguardhome:adguardhome", "/etc/adguardhome", CONFIG],
        )
        .await;
        true
    }

    /// Whether procd runs an instance of it.
    pub async fn procd_running(bus: &Bus) -> bool {
        let svc: Option<Value> = bus
            .call("service", "list", &json!({ "name": "adguardhome" }))
            .await
            .ok();
        model::any_running(svc.as_ref(), "adguardhome")
    }
}

/// The answer to a change, by whether it was saved.
fn written(saved: bool) -> Value {
    if saved {
        json!({ "ok": true })
    } else {
        json!({ "error": "write" })
    }
}

/// Its `/control/stats` reply, and when it was read.
#[derive(Debug, Clone)]
struct Figures {
    reply: Map<String, Value>,
    at: i64,
    /// The same by the clock that isn't set.
    read: i64,
}

/// The page's methods' own state: the figures kept, and one change at a
/// time (rpcd ran one call at a time).
#[derive(Debug)]
pub struct Plugin<R: Runner = SystemRunner> {
    env: Env<R>,
    stats: Mutex<Option<Figures>>,
    changing: tokio::sync::Mutex<()>,
}

impl<R: Runner + 'static> Plugin<R> {
    /// The methods on `env`.
    pub fn new(env: Env<R>) -> Self {
        Self {
            env,
            stats: Mutex::new(None),
            changing: tokio::sync::Mutex::new(()),
        }
    }

    /// Its `/control/stats` reply: one for every caller within 15 s.
    async fn stats_reply(&self) -> Option<Figures> {
        let kept = self
            .stats
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let recent = |f: &Figures| self.env.steady().saturating_sub(f.read) < STATS_S;
        if let Some(figures) = kept.filter(recent) {
            return Some(figures);
        }
        let Some(Value::Object(reply)) = self.env.api("GET", "/control/stats", None, 5).await
        else {
            return None;
        };
        let figures = Figures {
            reply,
            at: self.env.now(),
            read: self.env.steady(),
        };
        *self.stats.lock().unwrap_or_else(PoisonError::into_inner) = Some(figures.clone());
        Some(figures)
    }

    /// `status`: its state for its page and the Dashboard.
    pub async fn status(&self, bus: &Bus) -> Value {
        let env = &self.env;
        if !env.installed() {
            return json!({ "installed": false });
        }
        let text = env.root.read_lossy(CONFIG);
        let tree = text
            .as_deref()
            .filter(|t| !t.is_empty())
            .and_then(yaml::parse);
        let users = model::page_users(tree.as_ref());
        let pid = env.running_pid();
        let on = env.enabled();
        let rlogin = env.uses_router_login();
        let monitor = env.read_state();
        let running = Env::<R>::procd_running(bus).await && pid.is_some();
        let st = if on && running {
            self.stats_reply().await.map(|f| model::stats(&f.reply))
        } else {
            None
        };
        let mf = env.uci("milkflint");
        let address = env.web_address();
        let mon = |k: &str| {
            uc::prop(Some(&monitor), k)
                .filter(|v| !v.is_null())
                .cloned()
        };
        let settings: Vec<Value> = if text.as_deref().is_some_and(|t| !t.is_empty()) {
            model::check_settings(tree.as_ref(), &address, rlogin)
                .iter()
                .map(model::Issue::to_json)
                .collect()
        } else {
            Vec::new()
        };
        let networks = model::networks(
            env.uci("firewall").as_ref(),
            &crate::redirect::interfaces(bus).await.unwrap_or_default(),
        );
        let notices = env
            .root
            .exists(format!("/www{LICENSES}THIRD-PARTY-NOTICES.txt"))
            .then(|| format!("{LICENSES}THIRD-PARTY-NOTICES.txt"));
        json!({
            "installed": true,
            "enabled": on,
            "configured": text.is_some(),
            "mode": model::router_mode(mf.as_ref()),
            "running": running,
            "pid": pid,
            "memory_kb": pid.and_then(|p| env.memory_kb(p)),
            "version": env.package_version(),
            "router_login": rlogin,
            "user": users.first().cloned().unwrap_or(Value::Null),
            "url": format!("http://{address}/"),
            "dns_port": DNS_PORT,
            "state": if on { mon("state").unwrap_or_else(|| json!("starting")) } else { json!("off") },
            "reason": mon("reason"),
            "since": mon("since"),
            "checked": mon("checked"),
            "redirect": {
                "home": mon("home").unwrap_or_else(|| json!([])),
                "intercept": mon("intercept").unwrap_or_else(|| json!([])),
            },
            "fallback": model::falls_back(mf.as_ref()),
            "stats": st,
            "settings": settings,
            "networks": networks,
            "licenses": {
                "license": format!("{LICENSES}LICENSE.txt"),
                "notices": notices,
            },
        })
    }

    /// `insights`: what it's seeing, from the reply `status` reads too.
    pub async fn insights(&self) -> Value {
        if !self.env.installed() {
            return json!({ "running": false, "error": "not_installed" });
        }
        if !self.env.enabled() || self.env.running_pid().is_none() {
            return json!({ "running": false });
        }
        self.stats_reply().await.map_or_else(
            || json!({ "running": true, "error": "stats" }),
            |f| model::insights(&f.reply, f.at),
        )
    }

    /// What keeps it from being turned on: in an access point the devices
    /// ask another router, and the DNS filter or it owns their lookups,
    /// not both.
    fn kept_off(&self) -> Option<&'static str> {
        let milkflint = self.env.uci("milkflint");
        if model::router_mode(milkflint.as_ref()) == "ap" {
            Some("access_point")
        } else if crate::dnsfilter::model::enabled(milkflint.as_ref()) {
            Some("dns_filter_on")
        } else {
            None
        }
    }

    /// `setup`: the first settings (router login, or the page's user name
    /// and password, plus MilkFlint's own account), then on. Settings
    /// already there: only on.
    pub async fn setup(&self, args: SetupArgs) -> Value {
        let env = &self.env;
        if !env.installed() {
            return json!({ "error": "not_installed" });
        }
        if let Some(why) = self.kept_off() {
            return json!({ "error": why });
        }
        if env.root.read_lossy(CONFIG).is_none() {
            let use_router = args.router_login == Some(true);
            let (mut user, mut hash) = (None, None);
            if !use_router {
                let password = args.password.as_ref().map(SecretString::expose);
                if let Some(bad) = model::check_password(args.user.as_deref(), password) {
                    return json!({ "error": bad });
                }
                let none = SecretString::default();
                let Some(h) = env.bcrypt(args.password.as_ref().unwrap_or(&none)).await else {
                    return json!({ "error": "hash" });
                };
                user = args.user.clone();
                hash = Some(h);
            }
            let key = env.api_key(true).unwrap_or_default();
            let Some(api_hash) = env.bcrypt(&key).await else {
                return json!({ "error": "hash" });
            };
            let text = model::yaml_config(
                user.as_deref(),
                hash.as_deref(),
                &api_hash,
                &env.web_address(),
            );
            if !self.save_login(&text, None, use_router).await {
                return json!({ "error": "write" });
            }
        }
        written(env.set_enabled(true).await)
    }

    /// `fallback`: what devices' lookups do while it isn't answering.
    pub async fn fallback(&self, args: OnArgs) -> Value {
        let Some(on) = args.on else {
            return json!({ "error": "on" });
        };
        let saved = self.env.set_ours("fallback", on).await;
        if saved {
            self.env.run(MONITOR_INIT, &["reload"]).await;
        }
        written(saved)
    }

    /// `enable`: on or off.
    pub async fn enable(&self, args: OnArgs) -> Value {
        let env = &self.env;
        let on = args.on == Some(true);
        if !env.installed() {
            return json!({ "error": "not_installed" });
        }
        if on && env.root.read_lossy(CONFIG).is_none() {
            return json!({ "error": "not_configured" });
        }
        if on && let Some(why) = self.kept_off() {
            return json!({ "error": why });
        }
        written(env.set_enabled(on).await)
    }

    /// AdGuard Home stopped (the redirect off meanwhile) for a change to
    /// its settings: whether it ran.
    async fn stop_for_change(&self, bus: &Bus) -> bool {
        let env = &self.env;
        env.pause(true).await;
        let was = Env::<R>::procd_running(bus).await;
        env.run(AGH_INIT, &["stop"]).await;
        was
    }

    /// ... and started again after it.
    async fn start_after_change(&self, was: bool) {
        let env = &self.env;
        if was || env.enabled() {
            env.run(AGH_INIT, &["start"]).await;
        }
        env.pause(false).await;
        env.root.remove(COOKIE);
    }

    /// `text` saved as its settings (`before`: those there were), with the
    /// router login switch that goes with their users.
    ///
    /// While the switch is off, the household's account has to be in the
    /// settings: without it nobody could sign in. So the switch is first to
    /// go on and last to go off, wherever the power goes or a write fails.
    async fn save_login(&self, text: &str, before: Option<&str>, router: bool) -> bool {
        let env = &self.env;
        let was = env.uses_router_login();
        if router {
            if !env.set_ours("router_login", true).await {
                return false;
            }
            let saved = env.save_config(text).await;
            if !saved && !was {
                let _ = env.set_ours("router_login", false).await;
            }
            return saved;
        }
        if !env.save_config(text).await {
            return false;
        }
        // (`uci` may have saved it and then run out of time)
        if env.set_ours("router_login", false).await || !env.uses_router_login() {
            return true;
        }
        match before {
            Some(before) => drop(env.save_config(before).await),
            None => env.root.remove(CONFIG),
        }
        false
    }

    /// The users written (with it stopped), the router login switch with
    /// them, and its sessions dropped.
    async fn write_users(
        &self,
        text: String,
        user: Option<&str>,
        hash: Option<&str>,
        api_hash: &str,
    ) -> Value {
        let env = &self.env;
        // read again: it may have written its settings as it stopped
        let now = env.root.read_lossy(CONFIG).unwrap_or(text);
        let Some(updated) = model::set_users(&now, user, hash, api_hash) else {
            return json!({ "error": "write" });
        };
        let saved = self.save_login(&updated, Some(&now), user.is_none()).await;
        if saved {
            env.clear_sessions();
        }
        written(saved)
    }

    /// `credentials`: its user name and password (router login off, every
    /// other account but MilkFlint's own dropped, old sessions with them).
    pub async fn credentials(&self, bus: &Bus, args: CredentialsArgs) -> Value {
        let env = &self.env;
        let password = args.password.as_ref().map(SecretString::expose);
        if let Some(bad) = model::check_password(args.user.as_deref(), password) {
            return json!({ "error": bad });
        }
        let Some(text) = env.root.read_lossy(CONFIG) else {
            return json!({ "error": "not_configured" });
        };
        let none = SecretString::default();
        let hash = env.bcrypt(args.password.as_ref().unwrap_or(&none)).await;
        let key = env.api_key(true).unwrap_or_default();
        let api_hash = env.bcrypt(&key).await;
        let (Some(hash), Some(api_hash)) = (hash, api_hash) else {
            return json!({ "error": "hash" });
        };
        let user = args.user.unwrap_or_default();
        let was = self.stop_for_change(bus).await;
        let r = self
            .write_users(text, Some(&user), Some(&hash), &api_hash)
            .await;
        self.start_after_change(was).await;
        r
    }

    /// `router_login`: MilkFlint's router login on (the separate account
    /// gone, old sessions with it); off goes through `credentials`.
    pub async fn router_login(&self, bus: &Bus, args: OnArgs) -> Value {
        let env = &self.env;
        let Some(on) = args.on else {
            return json!({ "error": "on" });
        };
        if !on {
            return json!({ "error": "password" });
        }
        let Some(text) = env.root.read_lossy(CONFIG) else {
            return json!({ "error": "not_configured" });
        };
        let key = env.api_key(true).unwrap_or_default();
        let Some(api_hash) = env.bcrypt(&key).await else {
            return json!({ "error": "hash" });
        };
        let was = self.stop_for_change(bus).await;
        let r = self.write_users(text, None, None, &api_hash).await;
        self.start_after_change(was).await;
        r
    }

    /// The sign-in tokens' folder kept small: the expired go, and past 16
    /// at once the oldest.
    fn sweep_open(&self) {
        let env = &self.env;
        let now = env.now();
        let mut live: Vec<(String, i64)> = Vec::new();
        for name in env.root.list(OPEN_DIR) {
            let path = format!("{OPEN_DIR}/{name}");
            let meta = std::fs::metadata(env.root.path(&path)).ok();
            let mtime = meta.as_ref().map(std::os::unix::fs::MetadataExt::mtime);
            match (meta, mtime) {
                (Some(m), Some(t))
                    if m.is_file()
                        && now.saturating_sub(t) <= OPEN_TTL_S
                        && t <= now.saturating_add(60) =>
                {
                    live.push((path, t));
                }
                _ => env.root.remove(&path),
            }
        }
        if live.len() >= 16 {
            milkflint_core::uc_sort::sort_by(&mut live, |a, b| a.1.cmp(&b.1));
            for (path, _) in live.iter().take(live.len().saturating_sub(15)) {
                env.root.remove(path);
            }
        }
    }

    /// `open`: a one-time 30 s token for `/cgi-bin/milkflint-adguardhome`,
    /// which hands the browser its session cookie (`HttpOnly`).
    pub async fn open(&self) -> Value {
        let env = &self.env;
        if !env.installed() {
            return json!({ "error": "not_installed" });
        }
        if !env.uses_router_login() {
            return json!({ "error": "router_login_off" });
        }
        if !env.enabled() || env.running_pid().is_none() {
            return json!({ "error": "not_running" });
        }
        let Some(session) = env.open_session(5).await else {
            return json!({ "error": "login" });
        };
        env.root.mkdir(RUN, 0o755);
        env.root.mkdir(OPEN_DIR, 0o700);
        self.sweep_open();
        let token = Env::<R>::random_token(32);
        if token.len() != 32
            || !env.write_atomic(
                &format!("{OPEN_DIR}/{token}"),
                &format!("{session}\n"),
                0o600,
            )
        {
            return json!({ "error": "write" });
        }
        json!({ "ok": true, "token": token })
    }

    /// `repair`: the chain's settings put back, with it stopped meanwhile.
    pub async fn repair(&self, bus: &Bus) -> Value {
        if self.env.root.read_lossy(CONFIG).is_none() {
            return json!({ "error": "not_configured" });
        }
        let was = self.stop_for_change(bus).await;
        let r = self.put_back().await;
        self.start_after_change(was).await;
        r
    }

    /// `repair`'s change, with it stopped.
    async fn put_back(&self) -> Value {
        let env = &self.env;
        let text = env.root.read_lossy(CONFIG).unwrap_or_default();
        let rlogin = env.uses_router_login();
        let address = env.web_address();
        let issues = model::check_settings(yaml::parse(&text).as_ref(), &address, rlogin);
        let api_hash = if issues.iter().any(|f| f.key == "users.api") {
            let key = env.api_key(true).unwrap_or_default();
            env.bcrypt(&key).await
        } else {
            None
        };
        let fixed = model::repair_settings(&text, &issues, api_hash.as_deref());
        if !env.save_config(&fixed).await {
            return json!({ "error": "write" });
        }
        let left: Vec<&str> = model::check_settings(yaml::parse(&fixed).as_ref(), &address, rlogin)
            .iter()
            .filter(|f| f.breaks)
            .map(|f| f.key)
            .collect();
        json!({ "ok": true, "left": left })
    }
}

/// Runs a change to its end even if its caller stops waiting (a deadline):
/// AdGuard Home is never left stopped half-way.
async fn whole<R, F, Fut>(plugin: &Arc<Plugin<R>>, call: Call, f: F) -> Result<Value, HandlerError>
where
    R: Runner + 'static,
    F: FnOnce(Arc<Plugin<R>>, Call) -> Fut + Send + 'static,
    Fut: Future<Output = Value> + Send + 'static,
{
    let p = Arc::clone(plugin);
    let task = tokio::spawn(async move {
        let _turn = p.changing.lock().await;
        f(Arc::clone(&p), call).await
    });
    task.await
        .map_err(|e| HandlerError::new(Status::UnknownError, format!("the change failed: {e}")))
}

/// `milkflint.adguardhome` on `env`.
pub fn objects_with<R: Runner + 'static>(env: Env<R>) -> Vec<Object> {
    let p = Arc::new(Plugin::new(env));
    vec![
        Object::new("milkflint.adguardhome")
            .method_on(&p, "status", NO_ARGS, |p, call: Call, (): ()| async move {
                Ok::<_, HandlerError>(p.status(call.bus()).await)
            })
            .method_on(
                &p,
                "insights",
                NO_ARGS,
                |p, _call: Call, (): ()| async move { Ok::<_, HandlerError>(p.insights().await) },
            )
            .method_on_with_timeout(
                &p,
                "setup",
                SETUP_POLICY,
                SLOW,
                |p, call: Call, a: SetupArgs| async move {
                    whole(&p, call, |p, _call| async move { p.setup(a).await }).await
                },
            )
            .method_on(
                &p,
                "fallback",
                ON_POLICY,
                |p, call: Call, a: OnArgs| async move {
                    whole(&p, call, |p, _call| async move { p.fallback(a).await }).await
                },
            )
            .method_on_with_timeout(
                &p,
                "enable",
                ON_POLICY,
                SLOW,
                |p, call: Call, a: OnArgs| async move {
                    whole(&p, call, |p, _call| async move { p.enable(a).await }).await
                },
            )
            .method_on_with_timeout(
                &p,
                "credentials",
                CREDENTIALS_POLICY,
                SLOW,
                |p, call: Call, a: CredentialsArgs| async move {
                    whole(&p, call, |p, call| async move {
                        p.credentials(call.bus(), a).await
                    })
                    .await
                },
            )
            .method_on_with_timeout(
                &p,
                "router_login",
                ON_POLICY,
                SLOW,
                |p, call: Call, a: OnArgs| async move {
                    whole(&p, call, |p, call| async move {
                        p.router_login(call.bus(), a).await
                    })
                    .await
                },
            )
            .method_on(&p, "open", NO_ARGS, |p, call: Call, (): ()| async move {
                whole(&p, call, |p, _call| async move { p.open().await }).await
            })
            .method_on_with_timeout(
                &p,
                "repair",
                NO_ARGS,
                SLOW,
                |p, call: Call, (): ()| async move {
                    whole(
                        &p,
                        call,
                        |p, call| async move { p.repair(call.bus()).await },
                    )
                    .await
                },
            ),
    ]
}

/// `milkflint.adguardhome` on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Env::system())
}

/// `+text` as ucode reads a time from a file (NaN is never later).
pub fn time_of(text: &str) -> f64 {
    uc::to_number(text).as_f64()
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
pub(crate) mod tests {
    use std::path::Path;

    use milkflint_sys::{FakeClock, FakeRunner, Output, Root, uci};
    use milkflint_ubus::testing::FakeUbusd;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;
    use crate::tests::Doing;

    const SERVICE_LIST: &milkflint_ubus::Policy = &[("name", milkflint_ubus::ArgType::String)];

    /// procd's and netifd's answers, as an AdGuard Home that runs sees them.
    pub(crate) fn system_objects(running: bool) -> Vec<Object> {
        vec![
            Object::new("service").method("list", SERVICE_LIST, move |_c: Call, _a: Value| async move {
                Ok::<_, HandlerError>(json!({ "adguardhome": { "instances": { "instance1": { "running": running } } } }))
            }),
            Object::new("network.interface").method("dump", NO_ARGS, |_c: Call, (): ()| async move {
                Ok::<_, HandlerError>(json!({ "interface": [
                    { "interface": "lan", "up": true, "l3_device": "br-lan",
                      "ipv4-address": [ { "address": "192.168.1.1", "mask": 24 } ],
                      "ipv6-prefix-assignment": [ { "address": "fd00:1::", "mask": 60 } ] },
                    { "interface": "wan", "up": true, "l3_device": "eth1" }
                ] }))
            }),
        ]
    }

    /// A pretend web interface: MilkFlint's account signs in, its figures.
    pub(crate) async fn fake_web(stats: &'static str) -> String {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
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
                    "HTTP/1.0 200 OK\r\nSet-Cookie: agh_session=00ff00ff00ff00ff00ff00ff00ff00ff; Path=/\r\n\r\n".to_owned()
                } else if !req.contains("Cookie: agh_session=00ff00ff00ff00ff00ff00ff00ff00ff") {
                    "HTTP/1.0 401 Unauthorized\r\n\r\n".to_owned()
                } else if req.starts_with("GET /control/stats") {
                    format!("HTTP/1.0 200 OK\r\n\r\n{stats}")
                } else {
                    "HTTP/1.0 200 OK\r\n\r\n".to_owned()
                };
                let _ = c.write_all(reply.as_bytes()).await;
            }
        }));
        addr
    }

    /// A router with it installed (its program, service and settings).
    pub(crate) fn router(dir: &Path, enabled: bool, configured: bool) {
        let w = |p: &str, t: &str| {
            let p = dir.join(p.trim_start_matches('/'));
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, t).unwrap();
        };
        w(
            "/etc/config/adguardhome",
            &format!(
                "config adguardhome 'config'\n\toption enabled '{}'\n",
                u8::from(enabled)
            ),
        );
        w(
            "/etc/config/network",
            "config interface 'lan'\n\toption ipaddr '192.168.1.1/24'\n",
        );
        w(
            "/etc/config/milkflint",
            "config adguardhome 'adguardhome'\n\toption router_login '1'\n",
        );
        w(
            "/etc/config/firewall",
            "config zone\n\toption name 'lan'\n\tlist network 'lan'\n\toption input 'ACCEPT'\nconfig zone\n\toption name 'wan'\n\tlist network 'wan'\n\toption masq '1'\n",
        );
        w(
            "/etc/milkflint/adguardhome.key",
            "Kk0123456789Kk0123456789Kk012345\n",
        );
        w("/proc/77/comm", "AdGuardHome\n");
        w(
            "/proc/77/status",
            "Name:\tAdGuardHome\nVmRSS:\t   4321 kB\n",
        );
        w("/proc/8/comm", "ubusd\n");
        for exe in ["/usr/bin/AdGuardHome", "/etc/init.d/adguardhome"] {
            w(exe, "#!/bin/sh\n");
            let p = dir.join(exe.trim_start_matches('/'));
            std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .unwrap();
        }
        std::fs::create_dir_all(dir.join("var/run/milkflint")).unwrap();
        if configured {
            w(
                CONFIG,
                &model::yaml_config(
                    None,
                    None,
                    "$2b$10$abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.",
                    "192.168.1.1:3000",
                ),
            );
        }
    }

    pub(crate) fn env<R>(dir: &Path, runner: R, web: Option<String>) -> Env<R> {
        Env {
            host: Host::new(Root::at(dir), runner, FakeClock::new(1_800_000_000)),
            web,
            dns: SocketAddr::from(([127, 0, 0, 1], 1)),
        }
    }

    async fn buses(objects: Vec<Object>, running: bool) -> (FakeUbusd, Bus, Bus, Bus) {
        let fake = FakeUbusd::start().unwrap();
        let sys = Bus::start_at(fake.path(), system_objects(running));
        sys.connected(Duration::from_secs(5)).await.unwrap();
        let server = Bus::start_at(fake.path(), objects);
        server.connected(Duration::from_secs(5)).await.unwrap();
        let client = Bus::start_at(fake.path(), Vec::new());
        client.connected(Duration::from_secs(5)).await.unwrap();
        (fake, sys, server, client)
    }

    #[tokio::test]
    async fn status_reads_its_state_and_figures() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let web = fake_web(r#"{"num_dns_queries":9,"num_blocked_filtering":2,"dns_queries":[1,2],"avg_processing_time":0.001}"#).await;
        let (_f, _s, _srv, client) = buses(
            objects_with(env(dir.path(), FakeRunner::new(), Some(web))),
            true,
        )
        .await;
        let st: Value = client
            .call("milkflint.adguardhome", "status", &json!({}))
            .await
            .unwrap();
        assert_eq!(st["running"], json!(true));
        assert_eq!(st["pid"], json!(77));
        assert_eq!(st["memory_kb"], json!(4321));
        assert_eq!(st["router_login"], json!(true));
        assert_eq!(
            st["stats"],
            json!({ "queries": 9, "blocked": 2, "hours": 2, "avg_ms": 1.0 })
        );
        assert_eq!(st["settings"], json!([]));
        assert_eq!(st["state"], json!("starting"));
        assert_eq!(
            st["networks"],
            json!([{ "interface": "lan", "zone": "lan", "ipv4": ["192.168.1.1/24"], "ipv6": ["fd00:1::/60"] }])
        );
        // signed in once, its cookie kept for the next
        assert_eq!(
            std::fs::read_to_string(dir.path().join("var/run/milkflint/adguardhome.cookie"))
                .unwrap(),
            "agh_session=00ff00ff00ff00ff00ff00ff00ff00ff"
        );
        let i: Value = client
            .call("milkflint.adguardhome", "insights", &json!({}))
            .await
            .unwrap();
        assert_eq!(i["running"], json!(true));
        assert_eq!(i["queries"], json!([1, 2]));
        assert_eq!(i["at"], json!(1_800_000_000));
    }

    #[tokio::test]
    async fn not_installed_and_refusals() {
        let dir = tempfile::tempdir().unwrap();
        let (_f, _s, _srv, client) = buses(
            objects_with(env(dir.path(), FakeRunner::new(), None)),
            false,
        )
        .await;
        let st: Value = client
            .call("milkflint.adguardhome", "status", &json!({}))
            .await
            .unwrap();
        assert_eq!(st, json!({ "installed": false }));
        let r: Value = client
            .call(
                "milkflint.adguardhome",
                "setup",
                &json!({ "router_login": true }),
            )
            .await
            .unwrap();
        assert_eq!(r, json!({ "error": "not_installed" }));
        let r: Value = client
            .call(
                "milkflint.adguardhome",
                "router_login",
                &json!({ "on": false }),
            )
            .await
            .unwrap();
        assert_eq!(r, json!({ "error": "password" }));
        let r: Value = client
            .call("milkflint.adguardhome", "fallback", &json!({}))
            .await
            .unwrap();
        assert_eq!(r, json!({ "error": "on" }));
        let r: Value = client
            .call(
                "milkflint.adguardhome",
                "credentials",
                &json!({ "user": "milkflint", "password": "long enough" }),
            )
            .await
            .unwrap();
        assert_eq!(r, json!({ "error": "user" }));
        let bad: Result<Value, Status> = client
            .call("milkflint.adguardhome", "enable", &json!({ "on": "yes" }))
            .await;
        assert_eq!(bad, Err(Status::InvalidArgument));
    }

    #[tokio::test]
    async fn setup_writes_its_first_settings_then_turns_it_on() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), false, false);
        let runner = FakeRunner::new()
            .answer("/bin/chown", Output::ok(""))
            .answer("/sbin/uci batch", Output::ok(""))
            .answer("/sbin/uci batch", Output::ok(""));
        let e = env(dir.path(), runner, None);
        let fake = Arc::clone(&e.runner);
        let p = Plugin::new(e);
        let r = p
            .setup(SetupArgs {
                router_login: Some(true),
                ..SetupArgs::default()
            })
            .await;
        assert_eq!(r, json!({ "ok": true }));
        let conf =
            std::fs::read_to_string(dir.path().join(CONFIG.trim_start_matches('/'))).unwrap();
        assert!(conf.contains(
            "  session_ttl: 1h\nusers:\n  - name: \"milkflint\"\n    password: \"$2b$10$"
        ));
        let seen: Vec<String> = fake.seen().iter().map(Cmd::display).collect();
        assert_eq!(
            seen,
            vec![
                "/sbin/uci batch".to_owned(),
                format!("/bin/chown adguardhome:adguardhome /etc/adguardhome {CONFIG}"),
                "/sbin/uci batch".to_owned(),
                "/etc/init.d/adguardhome enable".to_owned(),
                "/etc/init.d/adguardhome start".to_owned(),
                "/etc/init.d/milkflint-adguardhome enable".to_owned(),
                "/etc/init.d/milkflint-adguardhome restart".to_owned(),
            ]
        );
    }

    /// `uci` can't save (a full flash): the page is told, and nothing is
    /// started, stopped or restarted as if it had.
    #[tokio::test]
    async fn a_change_that_is_not_saved_is_said_and_not_made() {
        let refused = json!({ "error": "write" });
        for configured in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            router(dir.path(), true, configured);
            let e = env(dir.path(), FakeRunner::new(), None);
            let fake = Arc::clone(&e.runner);
            let p = Plugin::new(e);
            let on = |on| OnArgs { on: Some(on) };
            if configured {
                assert_eq!(p.enable(on(false)).await, refused);
                assert_eq!(p.enable(on(true)).await, refused);
                assert_eq!(p.fallback(on(false)).await, refused);
            }
            let first = SetupArgs {
                router_login: Some(true),
                ..SetupArgs::default()
            };
            assert_eq!(p.setup(first).await, refused);
            // the first settings go again, so another try makes them whole
            assert_eq!(p.env.root.exists(CONFIG), configured);
            if !configured {
                let CredentialsArgs { user, password } = login("me", "long enough");
                let own = SetupArgs {
                    user,
                    password,
                    router_login: Some(false),
                };
                assert_eq!(p.setup(own).await, refused);
                assert!(!p.env.root.exists(CONFIG));
            }
            let ran: Vec<String> = fake.seen().iter().map(Cmd::display).collect();
            let of = |p: &str| ran.iter().filter(|c| c.starts_with(p)).count();
            let saves = if configured { 4 } else { 2 };
            assert_eq!((of("/sbin/uci batch"), of("/etc/init.d")), (saves, 0));
        }
    }

    /// Whether the router login opens it, by the settings on the flash.
    fn by_router(root: &Root) -> bool {
        model::uses_router_login(uci::load(root, "milkflint").as_ref(), root.exists(CONFIG))
    }

    /// Whether it asks for a sign-in, and there is one to give: the router's
    /// login, or an account besides MilkFlint's own.
    fn can_sign_in(root: &Root) -> bool {
        let conf = root.read_or_empty(CONFIG);
        let names: Vec<&str> = conf
            .lines()
            .filter_map(|line| line.strip_prefix("  - name: "))
            .collect();
        names.contains(&"\"milkflint\"") && (by_router(root) || names.len() > 1)
    }

    /// Its settings with a login of the household's own.
    fn own_login(dir: &Path) {
        router(dir, true, true);
        let conf = read(dir, CONFIG).replace(
            "users:\n",
            "users:\n  - name: \"me\"\n    password: \"$2b$10$x\"\n",
        );
        put(dir, CONFIG, &conf);
        put(
            dir,
            "/etc/config/milkflint",
            "config adguardhome 'adguardhome'\n\toption router_login '0'\n",
        );
    }

    /// The power can go at any time: what is on the flash whenever a program
    /// is run has a way to sign in.
    #[tokio::test]
    async fn there_is_a_way_to_sign_in_all_through_a_change() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), false, false);
        put(dir.path(), "/etc/config/milkflint", "");
        let root = Root::at(dir.path());
        let looks = root.clone();
        let runner = Doing::new(FakeRunner::new())
            .saving(&root)
            .on("", move |cmd| {
                let ready = !looks.exists(CONFIG) || can_sign_in(&looks);
                assert!(ready, "before {}", cmd.display());
            });
        let (_fake, _system, client) = crate::tests::served(system_objects(true)).await;
        let p = Plugin::new(env(dir.path(), runner, None));
        let done = json!({ "ok": true });
        let first = SetupArgs {
            router_login: Some(true),
            ..SetupArgs::default()
        };
        assert_eq!(p.setup(first).await, done);
        assert!(by_router(&root) && can_sign_in(&root));
        for user in ["me", "you"] {
            let r = p.credentials(&client, login(user, "long enough")).await;
            assert_eq!(r, done);
            assert!(!by_router(&root) && can_sign_in(&root), "{user}");
        }
        assert_eq!(p.router_login(&client, on(true)).await, done);
        assert!(by_router(&root) && can_sign_in(&root));
        assert_eq!(hash_of(&read(dir.path(), CONFIG), "you"), None);
    }

    /// Its users or the switch saying whose they are can't be saved: said,
    /// with the login there was still good and it running again.
    #[tokio::test]
    async fn a_login_switch_that_is_not_saved_is_said() {
        let (_fake, _system, client) = crate::tests::served(system_objects(true)).await;
        for (to_router, users) in [(true, true), (true, false), (false, true), (false, false)] {
            let dir = tempfile::tempdir().unwrap();
            if to_router {
                own_login(dir.path());
            } else {
                router(dir.path(), true, true);
            }
            let sessions = "/srv/adguardhome/data/sessions.db";
            put(dir.path(), sessions, "signed in");
            let root = Root::at(dir.path());
            let fake = FakeRunner::new();
            let mut runner = Doing::new(fake.clone());
            if users {
                crate::tests::full_flash(&root, CONFIG);
                runner = runner.saving(&root);
            }
            let before = read(dir.path(), CONFIG);
            let p = Plugin::new(env(dir.path(), runner, None));
            let r = if to_router {
                p.router_login(&client, on(true)).await
            } else {
                p.credentials(&client, login("me", "long enough")).await
            };
            let case = format!("to the router's: {to_router}, full for the users: {users}");
            assert_eq!(r, json!({ "error": "write" }), "{case}");
            assert_eq!(read(dir.path(), CONFIG), before, "{case}");
            assert_eq!(by_router(&root), !to_router, "{case}");
            assert_eq!(read(dir.path(), sessions), "signed in", "{case}");
            let last = ran(&fake).pop();
            assert_eq!(last.as_deref(), Some("/etc/init.d/adguardhome start"));
        }
    }

    /// `uci` saves the switch and isn't done in time.
    #[tokio::test]
    async fn a_login_switch_saved_too_late_locks_nobody_out() {
        let (_fake, _system, client) = crate::tests::served(system_objects(true)).await;
        for to_router in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            if to_router {
                own_login(dir.path());
            } else {
                router(dir.path(), true, true);
            }
            let root = Root::at(dir.path());
            let saves = root.clone();
            let runner = Doing::new(FakeRunner::new()).on("/sbin/uci batch", move |cmd| {
                let _ = uci::fake::batch(&saves, &cmd.stdin_text(), None);
            });
            let p = Plugin::new(env(dir.path(), runner, None));
            if to_router {
                let _ = p.router_login(&client, on(true)).await;
            } else {
                let _ = p.credentials(&client, login("me", "long enough")).await;
            }
            assert_eq!(by_router(&root), to_router);
            assert!(can_sign_in(&root), "to the router's: {to_router}");
        }
    }

    #[tokio::test]
    async fn open_hands_out_a_token_and_sweeps() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let open = dir.path().join("var/run/milkflint/agh-open");
        std::fs::create_dir_all(&open).unwrap();
        for i in 0..20 {
            std::fs::write(open.join(format!("t{i:02}")), "x").unwrap();
        }
        // one nobody took in time
        let old = std::fs::File::options().write(true).open(open.join("t19"));
        let hour_ago = std::time::SystemTime::now() - Duration::from_secs(3600);
        old.unwrap().set_modified(hour_ago).unwrap();
        let web = fake_web("{}").await;
        let mut e = env(dir.path(), FakeRunner::new(), Some(web));
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        e.host.clock = Arc::new(FakeClock::new(now));
        let p = Plugin::new(e);
        let r = p.open().await;
        let token = r["token"].as_str().unwrap().to_owned();
        assert!(model::is_token(&token));
        assert_eq!(std::fs::read_dir(&open).unwrap().count(), 16);
        assert!(!open.join("t19").exists());
        assert_eq!(
            std::fs::read_to_string(open.join(&token)).unwrap(),
            "agh_session=00ff00ff00ff00ff00ff00ff00ff00ff\n"
        );
    }

    /// What `r` was asked, a line each.
    fn ran(fake: &FakeRunner) -> Vec<String> {
        fake.seen().iter().map(Cmd::display).collect()
    }

    fn put(dir: &Path, path: &str, text: &str) {
        let path = dir.join(path.trim_start_matches('/'));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(dir: &Path, path: &str) -> String {
        std::fs::read_to_string(dir.join(path.trim_start_matches('/'))).unwrap()
    }

    /// The bcrypt hash of `user` in its settings.
    fn hash_of(conf: &str, user: &str) -> Option<String> {
        let of = conf.split_once(&format!("name: \"{user}\"\n    password: \""))?;
        of.1.split('"').next().map(str::to_owned)
    }

    const fn on(on: bool) -> OnArgs {
        OnArgs { on: Some(on) }
    }

    fn login(user: &str, password: &str) -> CredentialsArgs {
        CredentialsArgs {
            user: Some(user.to_owned()),
            password: Some(SecretString::new(password.to_owned())),
        }
    }

    const AP: &str = "config mode 'mode'\n\toption mode 'ap'\n";
    const FILTER_ON: &str = "config dnsfilter 'dnsfilter'\n\toption enabled '1'\n";

    /// Why each of its methods does nothing.
    #[tokio::test]
    async fn what_stops_a_method_is_said() {
        let error = |e: &str| json!({ "error": e });
        let dir = tempfile::tempdir().unwrap();
        let (_fake, _system, client) = crate::tests::served(system_objects(true)).await;
        let p = Plugin::new(env(dir.path(), FakeRunner::new(), None));
        // not there
        assert_eq!(
            p.insights().await,
            json!({ "running": false, "error": "not_installed" })
        );
        assert_eq!(p.enable(on(true)).await, error("not_installed"));
        assert_eq!(p.open().await, error("not_installed"));
        // without settings
        router(dir.path(), false, false);
        assert_eq!(p.enable(on(true)).await, error("not_configured"));
        assert_eq!(p.repair(&client).await, error("not_configured"));
        assert_eq!(
            p.router_login(&client, on(true)).await,
            error("not_configured")
        );
        assert_eq!(
            p.router_login(&client, OnArgs::default()).await,
            error("on")
        );
        assert_eq!(
            p.credentials(&client, login("me", "long enough")).await,
            error("not_configured")
        );
        // the first ones, with a name or password it doesn't take
        let first = |user: &str, password: &str| {
            let CredentialsArgs { user, password } = login(user, password);
            SetupArgs {
                user,
                password,
                router_login: None,
            }
        };
        assert_eq!(p.setup(first("", "long enough")).await, error("user"));
        assert_eq!(p.setup(first("me", "short")).await, error("password"));
        assert_eq!(p.setup(first("me", "not\0hashed")).await, error("hash"));
        // turned off, or not running
        router(dir.path(), false, true);
        assert_eq!(p.insights().await, json!({ "running": false }));
        assert_eq!(p.open().await, error("not_running"));
        router(dir.path(), true, true);
        // it doesn't answer
        assert_eq!(
            p.insights().await,
            json!({ "running": true, "error": "stats" })
        );
        assert_eq!(p.open().await, error("login"));
        // a login of its own: the router's opens nothing
        put(
            dir.path(),
            "/etc/config/milkflint",
            "config adguardhome 'adguardhome'\n\toption router_login '0'\n",
        );
        assert_eq!(p.open().await, error("router_login_off"));
        // an access point, and with the DNS filter on
        put(dir.path(), "/etc/config/milkflint", AP);
        assert_eq!(p.enable(on(true)).await, error("access_point"));
        assert_eq!(p.setup(SetupArgs::default()).await, error("access_point"));
        put(dir.path(), "/etc/config/milkflint", FILTER_ON);
        assert_eq!(p.enable(on(true)).await, error("dns_filter_on"));
        assert_eq!(p.setup(SetupArgs::default()).await, error("dns_filter_on"));
        // the first time too, before any settings are written
        std::fs::remove_file(dir.path().join(&CONFIG[1..])).unwrap();
        let first = SetupArgs {
            router_login: Some(true),
            ..SetupArgs::default()
        };
        assert_eq!(p.setup(first).await, error("dns_filter_on"));
        assert!(!p.env.root.exists(CONFIG));
        assert_eq!(ran(&p.env.runner), Vec::<String>::new());
    }

    /// Without room for MilkFlint's own password there is no account to
    /// sign in with: nothing is changed.
    #[tokio::test]
    async fn without_a_key_nothing_is_changed() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let key = dir.path().join(KEY.trim_start_matches('/'));
        std::fs::remove_file(&key).unwrap();
        std::fs::create_dir(&key).unwrap();
        let (_fake, _system, client) = crate::tests::served(system_objects(true)).await;
        let p = Plugin::new(env(dir.path(), FakeRunner::new(), None));
        let before = read(dir.path(), CONFIG);
        let error = json!({ "error": "hash" });
        assert_eq!(p.router_login(&client, on(true)).await, error);
        assert_eq!(
            p.credentials(&client, login("me", "long enough")).await,
            error
        );
        assert_eq!(read(dir.path(), CONFIG), before);
        p.env.root.remove(CONFIG);
        let router_login = SetupArgs {
            router_login: Some(true),
            ..SetupArgs::default()
        };
        assert_eq!(p.setup(router_login).await, error);
        assert_eq!(ran(&p.env.runner), Vec::<String>::new());
        // nor can it ask anything
        assert_eq!(p.env.open_session(1).await, None);
    }

    /// The first settings with a user name and password: that account and
    /// MilkFlint's own, whose password is made the first time.
    #[tokio::test]
    async fn setup_with_a_login_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), false, false);
        std::fs::remove_file(dir.path().join(KEY.trim_start_matches('/'))).unwrap();
        put(dir.path(), COOKIE, "agh_session=0ld");
        // no section yet for the page's own settings
        put(dir.path(), "/etc/config/milkflint", "");
        let runner = FakeRunner::new()
            .answer("/bin/chown", Output::ok(""))
            .answer("/sbin/uci batch", Output::ok(""))
            .answer("/sbin/uci batch", Output::ok(""));
        let p = Plugin::new(env(dir.path(), runner.clone(), None));
        let CredentialsArgs { user, password } = login("me", "long enough");
        let args = SetupArgs {
            user,
            password,
            router_login: Some(false),
        };
        assert_eq!(p.setup(args).await, json!({ "ok": true }));
        let conf = read(dir.path(), CONFIG);
        let key = read(dir.path(), KEY);
        assert!(model::is_token(key.trim_end()), "{key}");
        for (user, password) in [("me", "long enough"), ("milkflint", key.trim_end())] {
            let hash = hash_of(&conf, user).unwrap();
            assert_eq!(bcrypt::verify(password, &hash).ok(), Some(true), "{user}");
        }
        assert!(!p.env.root.exists(COOKIE), "a cookie of another key's");
        assert_eq!(
            runner.seen()[1].stdin_text(),
            "set milkflint.adguardhome=adguardhome\nset milkflint.adguardhome.router_login='0'\ncommit milkflint\n"
        );
    }

    /// Off: the redirect first, so that no lookup waits on it.
    #[tokio::test]
    async fn on_and_off_in_order() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let batch = "/sbin/uci batch";
        let runner = FakeRunner::new()
            .answer(batch, Output::ok(""))
            .answer(batch, Output::ok(""))
            .answer(batch, Output::ok(""));
        let p = Plugin::new(env(dir.path(), runner.clone(), None));
        assert_eq!(p.enable(on(false)).await, json!({ "ok": true }));
        assert_eq!(p.enable(on(true)).await, json!({ "ok": true }));
        assert_eq!(p.fallback(on(true)).await, json!({ "ok": true }));
        let (agh, monitor) = ("/etc/init.d/adguardhome", MONITOR_INIT);
        assert_eq!(
            ran(&runner),
            [
                batch.to_owned(),
                format!("{monitor} stop"),
                format!("{agh} stop"),
                format!("{agh} disable"),
                batch.to_owned(),
                format!("{agh} enable"),
                format!("{agh} start"),
                format!("{monitor} enable"),
                format!("{monitor} restart"),
                batch.to_owned(),
                format!("{monitor} reload"),
            ]
        );
    }

    /// A new login: with it stopped and lookups past it meanwhile, its old
    /// sessions gone, and it runs again afterwards.
    #[tokio::test]
    async fn a_new_login_replaces_every_other() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        put(
            dir.path(),
            "/etc/config/adguardhome",
            "config adguardhome 'config'\n\toption enabled '1'\n\toption work_dir '/mnt/agh'\n",
        );
        put(dir.path(), "/mnt/agh/data/sessions.db", "old");
        put(dir.path(), "/srv/adguardhome/data/sessions.db", "another's");
        put(dir.path(), COOKIE, "agh_session=0ld");
        put(
            dir.path(),
            STATE,
            "{ \"state\": \"active\", \"restarts\": 3 }",
        );
        let stopping = dir.path().to_path_buf();
        let flushed = "flushed: true\n";
        let fake = FakeRunner::new()
            .answer("/bin/chown", Output::ok(""))
            .answer("/sbin/uci batch", Output::ok(""));
        let runner = Doing::new(fake.clone()).on("/etc/init.d/adguardhome stop", move |_| {
            // the page says so from the start, and it writes its settings
            // as it stops
            let state: Value = serde_json::from_str(&read(&stopping, STATE)).unwrap();
            assert_eq!(state["state"], json!("starting"));
            assert_eq!(state["restarts"], json!(3));
            assert_eq!(read(&stopping, PAUSE), "1800000180");
            let text = read(&stopping, CONFIG);
            put(&stopping, CONFIG, &format!("{text}{flushed}"));
        });
        let (_fake, _system, _server, client) =
            buses(objects_with(env(dir.path(), runner, None)), true).await;
        let r: Value = client
            .call(
                "milkflint.adguardhome",
                "credentials",
                &json!({ "user": "me", "password": "long enough" }),
            )
            .await
            .unwrap();
        assert_eq!(r, json!({ "ok": true }));
        let conf = read(dir.path(), CONFIG);
        assert!(conf.contains(flushed));
        let hash = hash_of(&conf, "me").unwrap();
        assert_eq!(bcrypt::verify("long enough", &hash).ok(), Some(true));
        assert!(!dir.path().join("mnt/agh/data/sessions.db").exists());
        assert!(dir.path().join("srv/adguardhome/data/sessions.db").exists());
        assert!(!dir.path().join(COOKIE.trim_start_matches('/')).exists());
        assert_eq!(read(dir.path(), PAUSE), "1800000001");
        assert_eq!(
            ran(&fake),
            [
                "/usr/sbin/nft delete table inet milkflint_adguardhome".to_owned(),
                "/etc/init.d/adguardhome stop".to_owned(),
                format!("/bin/chown adguardhome:adguardhome /etc/adguardhome {CONFIG}"),
                "/sbin/uci batch".to_owned(),
                "/etc/init.d/adguardhome start".to_owned(),
            ]
        );
    }

    /// Its settings can't be written, or have no place for the users: said,
    /// with the old ones there and it running again.
    #[tokio::test]
    async fn a_login_that_cannot_be_written_leaves_the_old_one() {
        for full in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            router(dir.path(), true, true);
            let (_fake, _system, client) = crate::tests::served(system_objects(false)).await;
            let p = Plugin::new(env(dir.path(), FakeRunner::new(), None));
            if full {
                crate::tests::full_flash(&p.env.root, CONFIG);
            } else {
                // it may have users where the reading stops
                put(
                    dir.path(),
                    CONFIG,
                    "http:\n  address: 192.168.1.1:3000\n\t: [\n",
                );
            }
            let before = read(dir.path(), CONFIG);
            let error = json!({ "error": "write" });
            assert_eq!(p.router_login(&client, on(true)).await, error);
            if full {
                assert_eq!(p.repair(&client).await, error);
            }
            assert_eq!(read(dir.path(), CONFIG), before);
            let last = ran(&p.env.runner).pop();
            assert_eq!(last.as_deref(), Some("/etc/init.d/adguardhome start"));
        }
    }

    /// The settings the chain needs put back, and what is left said.
    #[tokio::test]
    async fn repair_puts_the_chains_settings_back() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let ours = read(dir.path(), CONFIG);
        let broken = ours
            .replace("port: 3053", "port: 53")
            .replace("name: \"milkflint\"", "name: \"me\"");
        assert_ne!(broken, ours);
        put(dir.path(), CONFIG, &broken);
        let runner = FakeRunner::new().answer("/bin/chown", Output::ok(""));
        let (_fake, _system, _server, client) =
            buses(objects_with(env(dir.path(), runner, None)), true).await;
        let call = async |method: &str| -> Value {
            let object = "milkflint.adguardhome";
            client.call(object, method, &json!({})).await.unwrap()
        };
        let keys = |st: &Value| -> Vec<Value> {
            let of = st["settings"].as_array().unwrap();
            of.iter().map(|i| i["key"].clone()).collect()
        };
        let st = call("status").await;
        assert_eq!(keys(&st), ["dns.port", "users.api"]);
        assert_eq!(st["settings"][0]["have"], json!("53"));
        assert_eq!(st["settings"][0]["want"], json!("3053"));
        assert_eq!(st["settings"][0]["breaks"], json!(true));
        assert_eq!(st["user"], json!("me"));
        assert_eq!(call("repair").await, json!({ "ok": true, "left": [] }));
        assert_eq!(keys(&call("status").await), Vec::<Value>::new());
        let hash = hash_of(&read(dir.path(), CONFIG), "milkflint").unwrap();
        let key = "Kk0123456789Kk0123456789Kk012345";
        assert_eq!(bcrypt::verify(key, &hash).ok(), Some(true));
        // a file that isn't settings can't be
        put(dir.path(), CONFIG, "# nothing\n");
        assert_eq!(keys(&call("status").await), ["file"]);
        let left = json!({ "ok": true, "left": ["file"] });
        assert_eq!(call("repair").await, left);
    }

    /// The page asks often, AdGuard Home is asked every 15 seconds.
    #[tokio::test]
    async fn the_figures_are_kept_for_a_while() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let web = fake_web(r#"{"num_dns_queries":9}"#).await;
        let mut e = env(dir.path(), FakeRunner::new(), Some(web));
        let clock = FakeClock::new(1_800_000_000);
        e.host.clock = Arc::new(clock.clone());
        let p = Plugin::new(e);
        let at = async || p.stats_reply().await.map(|f| f.at);
        assert_eq!(at().await, Some(1_800_000_000));
        clock.advance(Duration::from_secs(14));
        assert_eq!(at().await, Some(1_800_000_000));
        clock.advance(Duration::from_secs(1));
        assert_eq!(at().await, Some(1_800_000_015));
        // the clock set back: not kept until it is that late again
        clock.set_wall(1_700_000_000);
        clock.advance(Duration::from_secs(15));
        assert_eq!(at().await, Some(1_700_000_015));
    }

    /// A session of its web interface ended with MilkFlint's sign-out.
    #[tokio::test]
    async fn a_session_is_ended() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let e = env(dir.path(), FakeRunner::new(), Some(fake_web("{}").await));
        let session = "agh_session=00ff00ff00ff00ff00ff00ff00ff00ff";
        assert!(e.logout_session(session, 5).await);
        assert!(!e.logout_session("other=1\r\nX: y", 5).await);
        // its cookie no longer known: signed in again, and asked again
        put(dir.path(), COOKIE, "agh_session=0ld0");
        let stats = e.api("GET", "/control/stats", None, 5).await;
        assert_eq!(stats, Some(json!({})));
        assert_eq!(read(dir.path(), COOKIE), session);
    }

    /// The token's folder can't be written.
    #[tokio::test]
    async fn a_token_that_cannot_be_kept_is_not_handed_out() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        put(dir.path(), OPEN_DIR, "a file");
        let web = fake_web("{}").await;
        let p = Plugin::new(env(dir.path(), FakeRunner::new(), Some(web)));
        assert_eq!(p.open().await, json!({ "error": "write" }));
    }

    /// A change that crashes is an error to its caller, not the end of the
    /// changes after it.
    #[tokio::test]
    async fn a_change_that_crashes_lets_the_next_one_have_its_turn() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        let batch = "/sbin/uci batch";
        let fake = FakeRunner::new()
            .answer(batch, Output::ok(""))
            .answer(batch, Output::ok(""))
            .answer(batch, Output::ok(""));
        let stops = std::sync::atomic::AtomicBool::new(true);
        let runner = Doing::new(fake).on("/etc/init.d/adguardhome stop", move |_| {
            assert!(!stops.swap(false, std::sync::atomic::Ordering::Relaxed));
        });
        let (_fake, _system, _server, client) =
            buses(objects_with(env(dir.path(), runner, None)), true).await;
        let call = async |method: &str, args: Value| -> Result<Value, Status> {
            client.call("milkflint.adguardhome", method, &args).await
        };
        let off = json!({ "on": false });
        let done = Ok(json!({ "ok": true }));
        assert_eq!(call("enable", off.clone()).await, Err(Status::UnknownError));
        assert_eq!(call("enable", off.clone()).await, done);
        assert_eq!(call("fallback", off).await, done);
        let refused = Ok(json!({ "error": "login" }));
        assert_eq!(call("open", json!({})).await, refused);
    }

    #[test]
    fn a_time_in_a_file() {
        assert!((time_of("1800000000\n") - 1_800_000_000.0).abs() < 0.5);
        assert!(time_of("later").is_nan());
    }

    /// Before its first settings the page has what it shows then.
    #[tokio::test]
    async fn status_before_its_first_settings() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), false, false);
        put(
            dir.path(),
            &format!("/www{LICENSES}THIRD-PARTY-NOTICES.txt"),
            "",
        );
        let (_fake, _system, client) = crate::tests::served(system_objects(false)).await;
        let p = Plugin::new(env(dir.path(), FakeRunner::new(), None));
        let st = p.status(&client).await;
        assert_eq!(st["configured"], json!(false));
        assert_eq!(st["state"], json!("off"));
        assert_eq!(st["running"], json!(false));
        assert_eq!(st["stats"], Value::Null);
        assert_eq!(st["settings"], json!([]));
        assert_eq!(
            st["licenses"]["notices"],
            json!(format!("{LICENSES}THIRD-PARTY-NOTICES.txt"))
        );
    }

    /// Turned off and not running, a repair leaves it so.
    #[tokio::test]
    async fn a_repair_starts_nothing_that_was_off() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), false, true);
        let (_fake, _system, client) = crate::tests::served(system_objects(false)).await;
        let p = Plugin::new(env(dir.path(), FakeRunner::new(), None));
        assert_eq!(p.repair(&client).await, json!({ "ok": true, "left": [] }));
        let ran = ran(&p.env.runner);
        assert!(!ran.iter().any(|c| c.ends_with(" start")), "{ran:?}");
    }

    /// The first settings can't be written: said, and none are there.
    #[tokio::test]
    async fn setup_on_a_full_flash_is_said() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), false, false);
        let fake = FakeRunner::new();
        let runner = Doing::new(fake.clone()).saving(&Root::at(dir.path()));
        let p = Plugin::new(env(dir.path(), runner, None));
        crate::tests::full_flash(&p.env.root, CONFIG);
        let router_login = SetupArgs {
            router_login: Some(true),
            ..SetupArgs::default()
        };
        assert_eq!(p.setup(router_login).await, json!({ "error": "write" }));
        assert_eq!(ran(&fake), Vec::<String>::new());
        assert!(!p.env.root.exists(CONFIG));
    }

    /// Without the package's own settings there is no switch to save.
    #[tokio::test]
    async fn a_switch_without_the_packages_settings() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), true, true);
        put(dir.path(), "/etc/config/adguardhome", "");
        let p = Plugin::new(env(dir.path(), FakeRunner::new(), None));
        assert_eq!(p.enable(on(false)).await, json!({ "ok": true }));
        assert_eq!(ran(&p.env.runner).len(), 3, "stopped, and off at a start");
    }

    /// Without its package's settings there's nothing to turn on: started,
    /// it would be off again at the next start, and the page say it's on.
    #[tokio::test]
    async fn without_its_section_it_is_not_said_to_be_on() {
        let dir = tempfile::tempdir().unwrap();
        router(dir.path(), false, true);
        put(dir.path(), "/etc/config/adguardhome", "");
        let fake = FakeRunner::new();
        let p = Plugin::new(env(dir.path(), fake.clone(), None));
        assert_eq!(p.enable(on(true)).await, json!({ "error": "write" }));
        assert_eq!(fake.seen().len(), 0);
        // off all the same
        assert_eq!(p.enable(on(false)).await, json!({ "ok": true }));
        assert_eq!(fake.seen().len(), 3);
    }
}
