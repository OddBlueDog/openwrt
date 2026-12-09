//! AdGuard Home's I/O (files, programs, its API, ubus) shared by the page's
//! methods (`milkflint.adguardhome`), the monitor and the CGI, and the
//! methods themselves.

use std::net::SocketAddr;
use std::os::unix::fs::DirBuilderExt as _;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use milkflint_core::uc::{self, Num};
use milkflint_core::{SecretString, ucjson};
use milkflint_sys::uci::{Batch, Package, Uci};
use milkflint_sys::{Clock, Cmd, Root, Runner, SystemClock, SystemRunner};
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
pub struct Env<R: Runner = SystemRunner> {
    /// Files.
    pub root: Root,
    /// Programs.
    pub runner: Arc<R>,
    /// The time.
    pub clock: Arc<dyn Clock>,
    /// Its web interface, when not on the home network's address (tests).
    pub web: Option<String>,
    /// Its DNS port.
    pub dns: SocketAddr,
}

impl<R: Runner> Clone for Env<R> {
    fn clone(&self) -> Self {
        Self {
            root: self.root.clone(),
            runner: Arc::clone(&self.runner),
            clock: Arc::clone(&self.clock),
            web: self.web.clone(),
            dns: self.dns,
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
            web: None,
            dns: SocketAddr::from(([127, 0, 0, 1], DNS_PORT)),
        }
    }
}

impl<R: Runner> Env<R> {
    /// `time()`.
    pub fn now(&self) -> i64 {
        i64::try_from(self.clock.unix_secs()).unwrap_or(i64::MAX)
    }

    /// A config as a fresh cursor reads it.
    pub fn uci(&self, package: &str) -> Option<Package> {
        Uci::new(self.root.clone()).load(package).ok().flatten()
    }

    /// `readfile(path)`: `None` when missing (or not a file).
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

    /// `unlink(path)`.
    pub fn unlink(&self, path: &str) {
        drop(std::fs::remove_file(self.root.path(path)));
    }

    /// `write_atomic(path, data, mode)`.
    pub fn write_atomic(&self, path: &str, data: &str, mode: u32) -> bool {
        self.root.write_atomic(path, data.as_bytes(), mode).is_ok()
    }

    /// `system(...)`: its exit code (`None`: it didn't run, or a signal
    /// ended it).
    pub async fn exec(&self, program: &str, args: &[&str]) -> Option<i32> {
        let cmd = Cmd::new(program)
            .args(args.iter().copied())
            .timeout(INIT_TIMEOUT);
        self.runner.run(cmd).await.ok().and_then(|o| o.code)
    }

    /// `system(...)` whose exit code isn't looked at.
    pub async fn run(&self, program: &str, args: &[&str]) {
        let _ = self.exec(program, args).await;
    }

    /// `cmd(...)`: its stdout, trimmed (`None` if it didn't run).
    pub async fn cmd(&self, program: &str, args: &[&str]) -> Option<String> {
        let cmd = Cmd::new(program)
            .args(args.iter().copied())
            .timeout(INIT_TIMEOUT);
        let out = self.runner.run(cmd).await.ok()?;
        Some(uc::trim(&out.stdout_text()).to_owned())
    }

    /// `logger -t milkflint-adguardhome msg` (the Logs page copies these).
    pub async fn log(&self, msg: &str) {
        self.run("/usr/bin/logger", &["-t", "milkflint-adguardhome", msg])
            .await;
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
        self.read(STATE)
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null)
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
        use std::io::Read as _;
        let mut b = vec![0_u8; n];
        let got = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b));
        if got.is_err() {
            return String::new();
        }
        let t = model::token_of(&b);
        b.fill(0);
        t
    }

    /// A bcrypt hash of a password (cost 10, computed in-process on a
    /// blocking thread without spawning a helper subprocess).
    pub async fn bcrypt(&self, password: &SecretString) -> Option<String> {
        let bytes = password.expose().as_bytes();
        if bytes.is_empty() || bytes.len() > 72 || bytes.contains(&0) {
            return None;
        }
        let pw = zeroize::Zeroizing::new(bytes.to_vec());
        let hash = tokio::task::spawn_blocking(move || {
            let mut salt = [0_u8; 16];
            getrandom::fill(&mut salt).ok()?;
            let parts = bcrypt::hash_with_salt(&*pw, 10, salt).ok()?;
            Some(parts.format_for_version(bcrypt::Version::TwoB))
        })
        .await
        .ok()??;
        model::is_hash(&hash).then_some(hash)
    }

    /// MilkFlint's own account's password, made the first time (`make`).
    pub fn api_key(&self, make: bool) -> Option<SecretString> {
        let mut key =
            zeroize::Zeroizing::new(uc::trim(&self.read(KEY).unwrap_or_default()).to_owned());
        if key.is_empty() && make {
            let fresh = zeroize::Zeroizing::new(Self::random_token(32));
            if fresh.is_empty() {
                return None;
            }
            self.mkdir("/etc/milkflint", 0o755);
            let line = zeroize::Zeroizing::new(format!("{}\n", *fresh));
            if !self.write_atomic(KEY, &line, 0o600) {
                return None;
            }
            self.unlink(COOKIE);
            key = fresh;
        }
        (!key.is_empty()).then(|| SecretString::new(std::mem::take(&mut *key)))
    }

    /// A fresh session cookie for MilkFlint's account (`agh_session=…`),
    /// leaving its cached one alone.
    pub async fn open_session(&self, secs: u64) -> Option<String> {
        let key = SecretString::new(uc::trim(&self.read(KEY).unwrap_or_default()).to_owned());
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
        self.mkdir(RUN, 0o700);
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
        let mut cookie =
            SecretString::new(uc::trim(&self.read(COOKIE).unwrap_or_default()).to_owned());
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
        self.unlink(&format!("{work}/data/sessions.db"));
        self.unlink(COOKIE);
    }

    /// The first `AdGuardHome` in `/proc`, by its name.
    pub fn running_pid(&self) -> Option<i64> {
        self.root
            .list("/proc")
            .into_iter()
            .filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
            .find(|p| {
                uc::trim(&self.read(&format!("/proc/{p}/comm")).unwrap_or_default())
                    == "AdGuardHome"
            })
            .and_then(|p| uc::to_number(&p).as_i64())
    }

    /// Its memory now.
    pub fn memory_kb(&self, pid: i64) -> Option<Value> {
        model::vm_rss_kb(
            &self
                .read(&format!("/proc/{pid}/status"))
                .unwrap_or_default(),
        )
    }

    /// The installed package's version.
    pub fn package_version(&self) -> Option<String> {
        model::package_version(&self.read("/lib/apk/db/installed").unwrap_or_default())
    }

    /// `pkg.section.option`, set and committed (the section made first when
    /// it isn't there).
    async fn uci_set(&self, package: &str, section: &str, stype: &str, option: &str, value: &str) {
        let mut b = Batch::new();
        if self
            .uci(package)
            .and_then(|p| p.section(section).cloned())
            .is_none()
        {
            let _ = b.section(package, section, stype);
        }
        let _ = b.set(package, section, option, value);
        // a refusal (no such config) changes nothing, as ucode's set
        drop(b.apply(self.runner.as_ref()).await);
    }

    /// `milkflint.adguardhome.router_login`.
    async fn set_router_login(&self, on: bool) {
        self.uci_set(
            "milkflint",
            "adguardhome",
            "adguardhome",
            "router_login",
            if on { "1" } else { "0" },
        )
        .await;
    }

    async fn start_all(&self) {
        self.run(AGH_INIT, &["enable"]).await;
        self.run(AGH_INIT, &["start"]).await;
        self.run(MONITOR_INIT, &["enable"]).await;
        self.run(MONITOR_INIT, &["restart"]).await;
    }

    /// On (its service and the monitor), or off (the redirect first, so no
    /// lookup waits on it).
    async fn set_enabled(&self, on: bool) {
        // `adguardhome.config` is the package's own: never made here
        if self
            .uci("adguardhome")
            .is_some_and(|p| p.section("config").is_some())
        {
            let mut b = Batch::new();
            let _ = b.set(
                "adguardhome",
                "config",
                "enabled",
                if on { "1" } else { "0" },
            );
            drop(b.apply(self.runner.as_ref()).await);
        }
        if on {
            self.start_all().await;
        } else {
            self.run(MONITOR_INIT, &["stop"]).await;
            self.run(AGH_INIT, &["stop"]).await;
            self.run(AGH_INIT, &["disable"]).await;
        }
    }

    /// While the page changes its settings: the monitor's redirect off, and
    /// a state saying so at once; then (`on` false) a trace of a second the
    /// monitor is sure to see.
    async fn pause(&self, on: bool) {
        self.mkdir(RUN, 0o755);
        if on {
            let until = self.now().saturating_add(180);
            let _ = self.write_atomic(PAUSE, &until.to_string(), 0o644);
            self.run("/usr/sbin/nft", &["delete", "table", "inet", model::TABLE])
                .await;
            // `{ ...cur, … }`: an object's keys, a list's places (ucode
            // stops at anything else; here it counts as none)
            let mut st = match self.read_state() {
                Value::Object(o) => o,
                Value::Array(a) => a
                    .into_iter()
                    .enumerate()
                    .map(|(i, v)| (i.to_string(), v))
                    .collect(),
                _ => Map::new(),
            };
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
        self.mkdir("/etc/adguardhome", 0o700);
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

    /// netifd's interfaces.
    pub async fn interfaces(bus: &Bus) -> Vec<Value> {
        crate::redirect::interfaces(bus).await
    }
}

/// The page's methods' own state: the figures kept, and one change at a
/// time (rpcd ran one call at a time).
#[derive(Debug)]
pub struct Plugin<R: Runner = SystemRunner> {
    env: Env<R>,
    stats: Mutex<Option<(Map<String, Value>, i64)>>,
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
    async fn stats_reply(&self) -> Option<(Map<String, Value>, i64)> {
        let now = self.env.now();
        if let Some((s, at)) = self
            .stats
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            && now.saturating_sub(*at) < STATS_S
        {
            return Some((s.clone(), *at));
        }
        let Some(Value::Object(s)) = self.env.api("GET", "/control/stats", None, 5).await else {
            return None;
        };
        let at = self.env.now();
        *self.stats.lock().unwrap_or_else(PoisonError::into_inner) = Some((s.clone(), at));
        Some((s, at))
    }

    /// `status`: its state for its page and the Dashboard.
    pub async fn status(&self, bus: &Bus) -> Value {
        let env = &self.env;
        if !env.installed() {
            return json!({ "installed": false });
        }
        let text = env.read(CONFIG);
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
            self.stats_reply().await.map(|(s, _)| model::stats(&s))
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
            &Env::<R>::interfaces(bus).await,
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
        match self.stats_reply().await {
            None => json!({ "running": true, "error": "stats" }),
            Some((s, at)) => {
                let mut out = Map::new();
                drop(out.insert("running".to_owned(), json!(true)));
                if let Value::Object(i) = model::insights(&s, at) {
                    out.extend(i);
                }
                Value::Object(out)
            }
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
        if model::router_mode(env.uci("milkflint").as_ref()) == "ap" {
            return json!({ "error": "access_point" });
        }
        if env.read(CONFIG).is_none() {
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
            if !env.save_config(&text).await {
                return json!({ "error": "write" });
            }
            env.set_router_login(use_router).await;
        }
        env.set_enabled(true).await;
        json!({ "ok": true })
    }

    /// `fallback`: what devices' lookups do while it isn't answering.
    pub async fn fallback(&self, args: OnArgs) -> Value {
        let Some(on) = args.on else {
            return json!({ "error": "on" });
        };
        self.env
            .uci_set(
                "milkflint",
                "adguardhome",
                "adguardhome",
                "fallback",
                if on { "1" } else { "0" },
            )
            .await;
        self.env.run(MONITOR_INIT, &["reload"]).await;
        json!({ "ok": true })
    }

    /// `enable`: on or off.
    pub async fn enable(&self, args: OnArgs) -> Value {
        let env = &self.env;
        let on = args.on == Some(true);
        if !env.installed() {
            return json!({ "error": "not_installed" });
        }
        if on && env.read(CONFIG).is_none() {
            return json!({ "error": "not_configured" });
        }
        if on && model::router_mode(env.uci("milkflint").as_ref()) == "ap" {
            return json!({ "error": "access_point" });
        }
        // one or the other owns the devices' lookups
        if on && crate::dnsfilter::model::enabled(env.uci("milkflint").as_ref()) {
            return json!({ "error": "dns_filter_on" });
        }
        env.set_enabled(on).await;
        json!({ "ok": true })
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
        env.unlink(COOKIE);
    }

    /// The users written (with it stopped), its sessions dropped, the
    /// router login switch as given.
    async fn write_users(
        &self,
        text: String,
        user: Option<&str>,
        hash: Option<&str>,
        api_hash: &str,
    ) -> Value {
        let env = &self.env;
        // read again: it may have written its settings as it stopped
        let now = env.read(CONFIG).unwrap_or(text);
        if !env
            .save_config(&model::set_users(&now, user, hash, api_hash))
            .await
        {
            return json!({ "error": "write" });
        }
        env.clear_sessions();
        env.set_router_login(user.is_none()).await;
        json!({ "ok": true })
    }

    /// `credentials`: its user name and password (router login off, every
    /// other account but MilkFlint's own dropped, old sessions with them).
    pub async fn credentials(&self, bus: &Bus, args: CredentialsArgs) -> Value {
        let env = &self.env;
        let password = args.password.as_ref().map(SecretString::expose);
        if let Some(bad) = model::check_password(args.user.as_deref(), password) {
            return json!({ "error": bad });
        }
        let Some(text) = env.read(CONFIG) else {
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
        let Some(text) = env.read(CONFIG) else {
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
                _ => env.unlink(&path),
            }
        }
        if live.len() >= 16 {
            milkflint_core::uc_sort::sort_by(&mut live, |a, b| a.1.cmp(&b.1));
            for (path, _) in live.iter().take(live.len().saturating_sub(15)) {
                env.unlink(path);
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
        env.mkdir(RUN, 0o755);
        env.mkdir(OPEN_DIR, 0o700);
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
        if self.env.read(CONFIG).is_none() {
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
        let text = env.read(CONFIG).unwrap_or_default();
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
    match uc::to_number(text) {
        Num::NaN => f64::NAN,
        n => n.as_f64(),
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
    reason = "tests"
)]
pub(crate) mod tests {
    use std::path::Path;

    use milkflint_sys::{FakeClock, FakeRunner, Output};
    use milkflint_ubus::testing::FakeUbusd;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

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

    pub(crate) fn env(dir: &Path, runner: FakeRunner, web: Option<String>) -> Env<FakeRunner> {
        Env {
            root: Root::at(dir),
            runner: Arc::new(runner),
            clock: Arc::new(FakeClock::new(1_800_000_000)),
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
                format!("/bin/chown adguardhome:adguardhome /etc/adguardhome {CONFIG}"),
                "/sbin/uci batch".to_owned(),
                "/sbin/uci batch".to_owned(),
                "/etc/init.d/adguardhome enable".to_owned(),
                "/etc/init.d/adguardhome start".to_owned(),
                "/etc/init.d/milkflint-adguardhome enable".to_owned(),
                "/etc/init.d/milkflint-adguardhome restart".to_owned(),
            ]
        );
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
        let web = fake_web("{}").await;
        let mut e = env(dir.path(), FakeRunner::new(), Some(web));
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        e.clock = Arc::new(FakeClock::new(now));
        let p = Plugin::new(e);
        let r = p.open().await;
        let token = r["token"].as_str().unwrap().to_owned();
        assert!(model::is_token(&token));
        assert_eq!(std::fs::read_dir(&open).unwrap().count(), 16);
        assert_eq!(
            std::fs::read_to_string(open.join(&token)).unwrap(),
            "agh_session=00ff00ff00ff00ff00ff00ff00ff00ff\n"
        );
    }
}
