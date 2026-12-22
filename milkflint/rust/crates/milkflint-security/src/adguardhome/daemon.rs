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

use std::fmt::Write as _;
use std::future::Future;
use std::os::unix::fs::MetadataExt as _;
use std::time::Duration;

use indexmap::IndexMap;
use milkflint_core::uc;
use milkflint_core::ucjson;
use milkflint_sys::{Runner, SystemRunner, vpn};
use milkflint_ubus::Bus;
use serde_json::{Map, Value, json};
use tokio::signal::unix::{SignalKind, signal};

use super::api::{self, Alive};
use super::model::{
    self, AGH_INIT, CONFIG, DEVCTL_PREFIX, PAUSE, QUERYLOG_DIR, ROUTER_CLIENT, STATE, TABLE,
    VPN_PORT, WEB_PORT,
};
use super::service::{Env, RUN, time_of};
use super::yaml::{self, Repl};
use crate::redirect;

/// How often it checks.
const TICK: Duration = Duration::from_millis(500);
/// The state file at least this often (else when it changes).
const SAVE_EVERY_S: i64 = 5;
/// The zones read again this often.
const ZONES_EVERY_S: i64 = 30;
/// Started again this long after it stopped.
const RETRY_S: i64 = 300;
/// ... while devices' lookups fail.
const BLOCK_RETRY_S: i64 = 30;
/// The VPN tunnels' clients kept up this often.
const VPN_EVERY_S: i64 = 10;
/// Its RAM query log's size checked this often.
const QUERYLOG_EVERY_S: i64 = 30;
/// One mebibyte in bytes.
const MIB: u64 = 1 << 20;
/// Its API's replies at most: a hung AdGuard Home mustn't hold up the checks.
const API_S: u64 = 2;
/// Where the table goes for `nft -f`.
const NFT_FILE: &str = "/var/run/milkflint/adguardhome.nft";

/// The monitor's state between its ticks.
#[derive(Debug)]
pub struct Monitor<R: Runner = SystemRunner> {
    env: Env<R>,
    state: Map<String, Value>,
    vpn_at: i64,
    vpn_uid: Option<String>,
    redirect_on: bool,
    rules_dirty: bool,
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
        let vpn_uid =
            model::passwd_uid(&env.read("/etc/passwd").unwrap_or_default(), vpn::VPN_USER);
        let answered = uc::prop(Some(&env.read_state()), "answered")
            .is_some_and(|a| model::loose_eq(a, &Value::Bool(true)));
        drop(state.insert("answered".to_owned(), Value::Bool(answered)));
        let fall_back = model::falls_back(env.uci("milkflint").as_ref());
        Self {
            env,
            state,
            vpn_at: 0,
            vpn_uid,
            redirect_on: false,
            rules_dirty: false,
            zones_at: 0,
            querylog_at: 0,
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
            self.rules_dirty = true;
        }
        drop(self.state.insert(key.to_owned(), v));
    }

    fn save(&mut self) {
        let now = self.env.now();
        let mut probe = self.state.clone();
        drop(probe.insert("checked".to_owned(), Value::Null));
        let text = ucjson::to_string(&Value::Object(probe));
        let checked = self
            .state
            .get("checked")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        if self.saved.as_deref() == Some(text.as_str())
            && now.saturating_sub(checked) < SAVE_EVERY_S
        {
            return;
        }
        self.env.mkdir(RUN, 0o755);
        self.set("checked", json!(now));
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
        self.env.mkdir(RUN, 0o755);
        if !self.env.write_atomic(NFT_FILE, text, 0o644) {
            return false;
        }
        let path = self.env.root.path(NFT_FILE);
        let path = path.to_string_lossy();
        self.env.exec("/usr/sbin/nft", &["-f", &path]).await == Some(0)
    }

    async fn redirect(&mut self, on: bool) {
        if on {
            // Most 500 ms health checks have no new inputs. Only sort and
            // merge client intervals when something relevant has changed.
            if self.redirect_on && !self.rules_dirty {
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
                self.redirect_on = true;
                self.last_rules = Some(r);
            }
            self.rules_dirty = false;
        } else if self.redirect_on || self.last_rules.is_none() {
            // An already absent table is success. On a real failure, the
            // next tick must retry even if the desired state changes again.
            let removed = self
                .env
                .exec("/usr/sbin/nft", &["destroy", "table", "inet", TABLE])
                .await;
            self.redirect_on = false;
            self.last_rules = (removed == Some(0)).then(String::new);
        }
    }

    async fn check_redirect(&mut self) {
        if self.redirect_on
            && let Some(tables) = redirect::tables(&*self.env.runner).await
            && !redirect::has_table(&tables, TABLE)
        {
            // A firewall flush can remove the redirect without changing
            // any zones or VPN clients. Reinstall it on this same tick.
            self.redirect_on = false;
            self.last_rules = Some(String::new());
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
        let text = env.read(CONFIG);
        let tree = text.as_deref().and_then(yaml::parse);
        let have = yaml::value(tree.as_ref(), "http.address");
        let want = env.web_address();
        if !uc::truthy(&have) || have.as_str() == Some(want.as_str()) {
            return;
        }
        // only MilkFlint's own setting, at an address the router no longer has
        let Some((ip, port)) = have.as_str().and_then(|h| h.split_once(':')) else {
            return;
        };
        let ip_ok = !ip.is_empty() && ip.bytes().all(|b| b.is_ascii_digit() || b == b'.');
        let port_ok = !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit());
        if !ip_ok || !port_ok || uc::to_number(port).as_i64() != Some(i64::from(WEB_PORT)) {
            return;
        }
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
        let latest = env.read(CONFIG).or(text);
        if let Some(fixed) = latest
            .as_deref()
            .and_then(|t| yaml::set(t, "http.address", &Repl::Raw(want.clone())))
        {
            let _ = env.write_atomic(CONFIG, &fixed, 0o600);
        }
        env.run("/bin/chown", &["adguardhome:adguardhome", CONFIG])
            .await;
        env.run(AGH_INIT, &["start"]).await;
    }

    // ---- the devices sent through the VPN, and Device control's SafeSearch ----

    /// `ip neigh show`, dnsmasq's leases and the fixed addresses, for
    /// [`model::addresses_of`].
    async fn addresses_of(&self, macs: &[String], neigh: &mut Option<String>) -> Vec<String> {
        if neigh.is_none() {
            *neigh = Some(
                self.env
                    .cmd("/sbin/ip", &["neigh", "show"])
                    .await
                    .unwrap_or_default(),
            );
        }
        let leases = self.env.read("/tmp/dhcp.leases").unwrap_or_default();
        model::addresses_of(
            macs,
            &leases,
            self.env.uci("dhcp").as_ref(),
            neigh.as_deref().unwrap_or_default(),
        )
    }

    async fn forwarder_up(bus: &Bus, service: &str, inst: &str) -> bool {
        let svc: Option<Value> = bus
            .call("service", "list", &json!({ "name": service }))
            .await
            .ok();
        model::instance_running(svc.as_ref(), service, inst)
    }

    /// What the VPN client page sends through each tunnel, as AdGuard Home
    /// needs it: `{ <tunnel>: { state, mark, port, source, ids, skip } }`,
    /// in priority order, for the tunnels that are on with devices.
    ///
    /// `state`: `automatic` (its devices use its normal upstreams: no
    /// forwarder of its own, and not the one the VPN dnsproxy serves, or
    /// the DNS page on the provider's servers), `direct` (down without a
    /// kill switch), `tunnel`, or `forwarder` (its upstream isn't running
    /// yet).
    async fn vpn_wanted(&self, bus: &Bus) -> Map<String, Value> {
        let env = &self.env;
        let cfg = vpn::Configs::load(&env.root);
        let served = model::served(&cfg).map(|t| t.name);
        let upstreams_on =
            model::vpn_upstreams_on(cfg.milkflint.as_ref(), env.uci("dnsproxy").as_ref());
        let firewall = cfg.firewall.as_ref();
        let mut ifaces = None;
        let mut neigh = None;
        let mut out = Map::new();
        for t in cfg.tunnels() {
            let Some(d) = model::vpn_devices(&cfg, &t) else {
                continue;
            };
            let own = cfg.vpn_dns_servers(&t).is_some();
            let dnsproxy = upstreams_on && served.as_deref() == Some(t.name.as_str());
            if !own && !dnsproxy {
                let w = json!({ "state": "automatic", "mark": t.mark_hex() });
                drop(out.insert(t.name, w));
                continue;
            }
            let (port, ready) = if own {
                let inst = format!("dns_{}", t.name);
                (
                    t.dns_port(),
                    Self::forwarder_up(bus, "milkflint-vpn", &inst).await,
                )
            } else {
                (
                    VPN_PORT,
                    Self::forwarder_up(bus, "milkflint-adguardhome", "vpn").await,
                )
            };
            if ifaces.is_none() {
                ifaces = Some(Env::<R>::interfaces(bus).await);
            }
            let ifaces_now = ifaces.clone().unwrap_or_default();
            let mut ids: Vec<String> = Vec::new();
            let mut skip: Vec<String> = Vec::new();
            match d.home {
                Some("all") => ids.extend(model::zone_subnets(firewall, Some("lan"), &ifaces_now)),
                Some("only") => ids.extend(self.addresses_of(&d.macs, &mut neigh).await),
                _ => {}
            }
            if !d.skip.is_empty() {
                skip = self.addresses_of(&d.skip, &mut neigh).await;
            }
            for g in &d.guests {
                ids.extend(model::zone_subnets(firewall, g.as_deref(), &ifaces_now));
            }
            let state = env.read(&t.state_file());
            let st = if model::tunnel_direct(&cfg, &t, state.as_deref()) {
                "direct"
            } else if ready {
                "tunnel"
            } else {
                "forwarder"
            };
            let w = json!({
                "state": st,
                "mark": t.mark_hex(),
                "port": port,
                "source": if own { "vpn" } else { "router" },
                "ids": model::uniq(&ids),
                "skip": model::uniq(&skip),
            });
            drop(out.insert(t.name, w));
        }
        out
    }

    /// `{ id: client name }` of the clients made in its web interface.
    fn theirs(list: &[Value]) -> IndexMap<String, Value> {
        let mut theirs = IndexMap::new();
        for cl in list {
            let name = uc::prop(Some(cl), "name");
            if model::own_client(name) {
                continue;
            }
            let ids: Vec<String> = match uc::prop(Some(cl), "ids") {
                Some(Value::Array(a)) => a.iter().map(|v| uc::template(Some(v))).collect(),
                Some(Value::Object(o)) => o.keys().cloned().collect(),
                _ => Vec::new(),
            };
            for id in ids {
                drop(theirs.insert(id, name.cloned().unwrap_or(Value::Null)));
            }
        }
        theirs
    }

    fn clients_of(have: &Value) -> Vec<Value> {
        uc::prop(Some(have), "clients")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    fn named<'a>(list: &'a [Value], name: &str) -> Option<&'a Value> {
        list.iter()
            .find(|cl| uc::prop(Some(cl), "name").is_some_and(|n| model::loose_eq(n, &s(name))))
    }

    fn tunnelled(w: &Value) -> bool {
        matches!(
            uc::prop(Some(w), "state").and_then(Value::as_str),
            Some("tunnel" | "forwarder" | "direct")
        )
    }

    /// A new client's settings: the global ones, `safe_search` and whether
    /// it's left out of the log and the figures as given.
    fn new_client(
        name: &str,
        ids: &Value,
        upstreams: &Value,
        safe_search: &Value,
        ignore: bool,
    ) -> Value {
        json!({
            "name": name, "ids": ids, "upstreams": upstreams, "tags": [],
            "use_global_settings": true, "use_global_blocked_services": true,
            "filtering_enabled": true, "parental_enabled": false, "safebrowsing_enabled": false,
            "safe_search": safe_search,
            "ignore_querylog": ignore, "ignore_statistics": ignore,
            "upstreams_cache_enabled": false, "upstreams_cache_size": 0
        })
    }

    fn with(cur: &Value, entries: &[(&str, Value)]) -> Value {
        let mut o = cur.as_object().cloned().unwrap_or_default();
        for (k, v) in entries {
            drop(o.insert((*k).to_owned(), v.clone()));
        }
        Value::Object(o)
    }

    async fn api(&self, method: &str, path: &str, body: Option<&Value>) -> Option<Value> {
        self.env.api(method, path, body, API_S).await
    }

    /// An entry's list of addresses (`ids`, `skip`) as text.
    fn strings(w: &Value, key: &str) -> Vec<String> {
        uc::prop(Some(w), key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|v| uc::template(Some(v)))
            .collect()
    }

    /// The clients Device control's people should have (their devices'
    /// addresses but those a VPN tunnel's client or a client of its own web
    /// interface has, which go in `skipped`).
    async fn devctl_wanted(
        &self,
        people: &[model::Person],
        vpn: &Map<String, Value>,
        theirs: &IndexMap<String, Value>,
    ) -> (IndexMap<String, Vec<String>>, Map<String, Value>) {
        let vpn: Vec<String> = vpn
            .values()
            .filter(|w| Self::tunnelled(w))
            .flat_map(|w| Self::strings(w, "ids"))
            .collect();
        let through_vpn = |a: &str| {
            vpn.iter().any(|c| c == a)
                || vpn.iter().any(|c| model::in_subnet4(a, c))
                // the VPN takes whole IPv6 ranges too
                || (a.contains(':') && vpn.iter().any(|c| c.contains(':')))
        };
        let mut neigh = None;
        let mut wanted: IndexMap<String, Vec<String>> = IndexMap::new();
        let mut skipped = Map::new();
        for p in people {
            // the name a person goes by in it, made unique by their id
            let mut name = format!("{DEVCTL_PREFIX}{}", p.name);
            if wanted.contains_key(&name) {
                // writing to a String can't fail
                write!(name, " ({})", uc::substr(&p.id, 7, None)).unwrap_or(());
            }
            let mut ids = Vec::new();
            for a in self.addresses_of(&p.macs, &mut neigh).await {
                if through_vpn(&a) || theirs.get(&a).is_some_and(uc::truthy) {
                    if let Value::Array(l) =
                        skipped.entry(p.id.clone()).or_insert_with(|| json!([]))
                    {
                        l.push(Value::String(a));
                    }
                } else {
                    ids.push(a);
                }
            }
            drop(wanted.insert(name, ids));
        }
        (wanted, skipped)
    }

    /// Every search engine its own `SafeSearch` setting has, on.
    async fn engines(&self) -> Map<String, Value> {
        let global = match self.api("GET", "/control/safesearch/status", None).await {
            Some(Value::Object(g)) => g,
            _ => json!({ "enabled": true, "youtube": true })
                .as_object()
                .cloned()
                .unwrap_or_default(),
        };
        global
            .iter()
            .filter(|(_, v)| v.is_boolean())
            .map(|(k, _)| (k.clone(), Value::Bool(true)))
            .collect()
    }

    /// Device control's people with `SafeSearch` on, each a client with
    /// their devices' addresses and `SafeSearch` on.
    async fn devctl_clients(
        &self,
        vpn: &Map<String, Value>,
        list: &[Value],
        theirs: &IndexMap<String, Value>,
    ) -> (Value, bool) {
        let people = model::people(self.env.uci("milkflint").as_ref());
        let (wanted, skipped) = self.devctl_wanted(&people, vpn, theirs).await;
        let mut changed = false;
        for cl in list {
            let name = uc::prop(Some(cl), "name");
            let text = name.and_then(Value::as_str);
            if text.is_some_and(|n| n.starts_with(DEVCTL_PREFIX) && !wanted.contains_key(n)) {
                let body = json!({ "name": name });
                drop(
                    self.api("POST", "/control/clients/delete", Some(&body))
                        .await,
                );
                changed = true;
            }
        }
        let mut engines: Option<Map<String, Value>> = None;
        for (name, ids) in &wanted {
            let cur = Self::named(list, name);
            if ids.is_empty() {
                if cur.is_some() {
                    let body = json!({ "name": name });
                    drop(
                        self.api("POST", "/control/clients/delete", Some(&body))
                            .await,
                    );
                    changed = true;
                }
                continue;
            }
            let ids_v = json!(ids);
            if let Some(c) = cur
                && model::sorted_json(uc::prop(Some(c), "ids")) == model::sorted_json(Some(&ids_v))
                && uc::prop(uc::prop(Some(c), "safe_search"), "enabled")
                    .is_some_and(|e| model::loose_eq(e, &Value::Bool(true)))
            {
                continue;
            }
            if engines.is_none() {
                engines = Some(self.engines().await);
            }
            let eng = engines.clone().unwrap_or_default();
            if let Some(c) = cur {
                let mut ss = uc::prop(Some(c), "safe_search")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                ss.extend(eng);
                let data = Self::with(c, &[("ids", ids_v), ("safe_search", Value::Object(ss))]);
                let body = json!({ "name": name, "data": data });
                drop(
                    self.api("POST", "/control/clients/update", Some(&body))
                        .await,
                );
            } else {
                let data = Self::new_client(name, &ids_v, &json!([]), &Value::Object(eng), false);
                drop(self.api("POST", "/control/clients/add", Some(&data)).await);
            }
            changed = true;
        }
        (
            json!({ "people": people.len(), "skipped": skipped }),
            changed,
        )
    }

    /// One of the VPN tunnels' clients as it should be: added, changed
    /// (only its addresses and upstreams) or removed.
    async fn put(&self, list: &[Value], name: &str, ids: Vec<String>, upstreams: Value) {
        let cur = Self::named(list, name);
        if ids.is_empty() {
            if cur.is_some() {
                drop(
                    self.api(
                        "POST",
                        "/control/clients/delete",
                        Some(&json!({ "name": name })),
                    )
                    .await,
                );
            }
            return;
        }
        let ids_v = json!(ids);
        if let Some(c) = cur
            && model::sorted_json(uc::prop(Some(c), "ids")) == model::sorted_json(Some(&ids_v))
            && ucjson::to_string(
                uc::prop(Some(c), "upstreams")
                    .filter(|v| !v.is_null())
                    .unwrap_or(&json!([])),
            ) == ucjson::to_string(&upstreams)
        {
            return;
        }
        if let Some(c) = cur {
            let data = Self::with(c, &[("ids", ids_v), ("upstreams", upstreams)]);
            let body = json!({ "name": name, "data": data });
            drop(
                self.api("POST", "/control/clients/update", Some(&body))
                    .await,
            );
        } else {
            let data = Self::new_client(
                name,
                &ids_v,
                &upstreams,
                &json!({ "enabled": false }),
                false,
            );
            drop(self.api("POST", "/control/clients/add", Some(&data)).await);
        }
    }

    /// The VPN tunnels' clients as `vpn` needs them, one a tunnel and one
    /// for the devices they leave out; each entry gets its `conflicts` (the
    /// addresses another client has already). `false` if its API didn't
    /// answer.
    ///
    /// AdGuard Home refuses an address two clients have, so a tunnel
    /// earlier in the priority order keeps one another claims too, and a
    /// client lets go of what it no longer has before any takes it.
    async fn vpn_clients(&self, vpn: &mut Map<String, Value>, cached: Option<&Value>) -> bool {
        let fetched;
        let have = if let Some(h) = cached {
            h
        } else {
            let Some(h @ Value::Object(_)) = self.api("GET", "/control/clients", None).await else {
                return false;
            };
            fetched = h;
            &fetched
        };
        let list = Self::clients_of(have);
        let theirs = Self::theirs(&list);
        let dhcp = self.env.uci("dhcp");
        let domain = model::uci_value(dhcp.as_ref().and_then(|d| d.get("@dnsmasq[0]", "domain")));
        let domain = if domain.is_null() {
            "lan".to_owned()
        } else {
            uc::template(Some(&domain))
        };
        let mut direct = vpn::direct_domains(dhcp.as_ref(), None);
        direct.extend(vpn::tailnet_endings(dhcp.as_ref()));
        let plan = model::vpn_plan(vpn, &theirs, &domain, &direct);
        // the clients of tunnels no longer there
        for cl in &list {
            if let Some(n) = uc::prop(Some(cl), "name").and_then(Value::as_str)
                && model::is_vpn_client(n)
                && !plan.iter().any(|(p, _, _)| p == n)
            {
                let body = json!({ "name": n });
                drop(
                    self.api("POST", "/control/clients/delete", Some(&body))
                        .await,
                );
            }
        }
        // first what each lets go of, then the rest
        let mut shrunk = false;
        // who has which addresses, as the lets-go go
        let mut held: Vec<(String, Vec<String>)> = list
            .iter()
            .map(|o| {
                let n = uc::prop(Some(o), "name").and_then(Value::as_str);
                (n.unwrap_or_default().to_owned(), Self::strings(o, "ids"))
            })
            .collect();
        for (name, ids, _) in &plan {
            let Some(c) = Self::named(&list, name) else {
                continue;
            };
            let cur = Self::strings(c, "ids");
            let keep: Vec<String> = cur.iter().filter(|a| ids.contains(a)).cloned().collect();
            if ids.is_empty() || keep.len() < cur.len() {
                // none of what it has stays (two clients swapping
                // addresses): what it wants that no other client has, so it
                // lets go and keeps its settings; with none, it goes, and
                // comes back below
                let keep: Vec<String> = if keep.is_empty() {
                    ids.iter()
                        .filter(|a| !held.iter().any(|(n, l)| n != name && l.contains(a)))
                        .cloned()
                        .collect()
                } else {
                    keep
                };
                if let Some(h) = held.iter_mut().find(|(n, _)| n == name) {
                    h.1.clone_from(&keep);
                }
                let up = uc::prop(Some(c), "upstreams")
                    .filter(|v| !v.is_null())
                    .cloned()
                    .unwrap_or_else(|| json!([]));
                self.put(&list, name, keep, up).await;
                shrunk = true;
            }
        }
        let list = if shrunk {
            match self.api("GET", "/control/clients", None).await {
                Some(h @ Value::Object(_)) => Self::clients_of(&h),
                _ => list,
            }
        } else {
            list
        };
        for (name, ids, upstreams) in plan {
            self.put(&list, &name, ids, upstreams).await;
        }
        // the router's own checks (Network Quality's probe, Test Bench) left
        // out of its figures and query log, which are about the devices
        let theirs_has = |a: &str| theirs.get(a).is_some_and(uc::truthy);
        if Self::named(&list, ROUTER_CLIENT).is_none()
            && !theirs_has("127.0.0.1")
            && !theirs_has("::1")
        {
            let data = Self::new_client(
                ROUTER_CLIENT,
                &json!(["127.0.0.1", "::1"]),
                &json!([]),
                &json!({ "enabled": false }),
                true,
            );
            drop(self.api("POST", "/control/clients/add", Some(&data)).await);
        }
        true
    }

    async fn vpn_sync(&mut self, bus: &Bus) {
        let mut vpn = self.vpn_wanted(bus).await;
        // Device control's clients first: they let go of what the VPN's take
        let mut cached = None;
        if let Some(have @ Value::Object(_)) = self.api("GET", "/control/clients", None).await {
            let list = Self::clients_of(&have);
            let theirs = Self::theirs(&list);
            let (devctl, changed) = self.devctl_clients(&vpn, &list, &theirs).await;
            self.set("devctl", devctl);
            if !changed {
                cached = Some(have);
            }
        }
        if self.vpn_clients(&mut vpn, cached.as_ref()).await {
            self.set("vpn", Value::Object(vpn));
            self.vpn_at = self.env.now();
        }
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
        self.querylog_at = self.env.now();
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
            .read(CONFIG)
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
        self.zones_at = 0;
        self.vpn_at = 0;
        self.querylog_at = 0;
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
        let now = self.env.now();
        if now.saturating_sub(self.zones_at) >= ZONES_EVERY_S {
            let (home, intercept) = model::zone_devices(
                self.env.uci("firewall").as_ref(),
                &Env::<R>::interfaces(bus).await,
            );
            self.set("home", json!(home));
            self.set("intercept", json!(intercept));
            self.fall_back = model::falls_back(self.env.uci("milkflint").as_ref());
            self.check_redirect().await;
            self.zones_at = self.env.now();
        }
        // the page is changing its settings (it's stopped meanwhile); a
        // pause written since the last tick counts even if it's over (every
        // write is a new file: a new inode)
        let pause_until = time_of(&self.env.read(PAUSE).unwrap_or_else(|| "0".to_owned()));
        let ino = self.pause_inode();
        let fresh = ino.is_some() && ino != self.pause_ino;
        self.pause_ino = ino;
        #[allow(
            clippy::cast_precision_loss,
            reason = "ucode compares times as doubles"
        )]
        let now_f = self.env.now() as f64;
        if pause_until > now_f || fresh {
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
            let every = if forwarder { 1 } else { VPN_EVERY_S };
            if self.env.now().saturating_sub(self.vpn_at) >= every {
                self.vpn_sync(bus).await;
            }
            self.redirect(true).await;
            if self.env.now().saturating_sub(self.querylog_at) >= QUERYLOG_EVERY_S {
                self.trim_querylog().await;
            }
        } else {
            let up = self.running(bus).await;
            let since = self.state.get("since").and_then(Value::as_i64).unwrap_or(0);
            if self.get_str("state") == Some("starting")
                && up
                && self.env.now().saturating_sub(since) < 120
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
                    let t = self.env.now();
                    let at = *self.stopped_at.get_or_insert(t);
                    if t.saturating_sub(at) >= if block { BLOCK_RETRY_S } else { RETRY_S } {
                        self.env.log("starting AdGuard Home again").await;
                        let n = self
                            .state
                            .get("restarts")
                            .and_then(Value::as_i64)
                            .unwrap_or(0);
                        self.set("restarts", json!(n.saturating_add(1)));
                        self.stopped_at = Some(t);
                        self.env.run(AGH_INIT, &["start"]).await;
                    }
                }
            }
        }
        self.save();
    }

    /// Stopped (SIGTERM): the redirect gone, the state saying so.
    pub async fn stop(&mut self) {
        self.redirect(false).await;
        self.set_state("fallback", "monitor stopped").await;
        self.save();
    }
}

/// Runs the monitor until `stop`.
pub async fn run(bus: &Bus, stop: impl Future<Output = ()>) {
    // SIGHUP first: its default would end the process
    let mut hup = signal(SignalKind::hangup()).ok();
    let mut m = Monitor::new(Env::system());
    m.start().await;
    let mut stop = std::pin::pin!(stop);
    loop {
        m.tick(bus).await;
        tokio::select! {
            () = &mut stop => break,
            Some(()) = async { match hup.as_mut() { Some(h) => h.recv().await, None => None } } => {
                m.reread().await;
            }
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
    use std::sync::Arc;
    use std::time::Duration;

    use milkflint_sys::{Cmd, FakeRunner, Output};
    use milkflint_ubus::testing::FakeUbusd;
    use tokio::net::UdpSocket;

    use super::super::service::tests::{env, fake_web, router, system_objects};
    use super::*;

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
        assert!(m.redirect_on && !m.rules_dirty);
        assert_eq!(runner.seen().len(), 3);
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

    /// A pretend web interface keeping its clients, which refuses an
    /// address another client has, as AdGuard Home does.
    async fn clients_web(start: Vec<Value>) -> (String, Arc<std::sync::Mutex<Vec<Value>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let clients = Arc::new(std::sync::Mutex::new(start));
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
                let ok = "HTTP/1.0 200 OK\r\n\r\n".to_owned();
                let refused = "HTTP/1.0 400 Bad Request\r\n\r\nclash".to_owned();
                let reply = {
                    let mut list = kept.lock().unwrap();
                    let clash = |list: &[Value], me: &str, ids: &Value| {
                        list.iter().any(|o| {
                            o["name"] != json!(me)
                                && ids
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .any(|i| o["ids"].as_array().is_some_and(|l| l.contains(i)))
                        })
                    };
                    if req.starts_with("POST /control/login") {
                        "HTTP/1.0 200 OK\r\nSet-Cookie: agh_session=00ff00ff00ff00ff00ff00ff00ff00ff; Path=/\r\n\r\n".to_owned()
                    } else if req.starts_with("GET /control/clients") {
                        format!("HTTP/1.0 200 OK\r\n\r\n{}", json!({ "clients": *list }))
                    } else if req.starts_with("POST /control/clients/add") {
                        let name = body["name"].as_str().unwrap_or_default();
                        if clash(&list, name, &body["ids"]) {
                            refused
                        } else {
                            list.push(body);
                            ok
                        }
                    } else if req.starts_with("POST /control/clients/update") {
                        let name = body["name"].as_str().unwrap_or_default().to_owned();
                        if clash(&list, &name, &body["data"]["ids"]) {
                            refused
                        } else {
                            for o in list.iter_mut() {
                                if o["name"] == json!(name) {
                                    *o = body["data"].clone();
                                }
                            }
                            ok
                        }
                    } else if req.starts_with("POST /control/clients/delete") {
                        list.retain(|o| o["name"] != body["name"]);
                        ok
                    } else {
                        ok
                    }
                };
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
        let client = |name: &str, ip: &str| json!({ "name": name, "ids": [ip], "upstreams": [], "safe_search": { "enabled": true } });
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
        assert!(m.vpn_clients(&mut vpn, None).await);
        let list = clients.lock().unwrap().clone();
        let ids = |name: &str| {
            list.iter()
                .find(|o| o["name"] == json!(name))
                .map(|o| o["ids"].clone())
        };
        assert_eq!(ids(&one), Some(json!(["192.168.1.20"])));
        assert_eq!(ids(&two), Some(json!(["192.168.1.10"])));
        // the one that could let go in place kept its settings
        let kept = list.iter().find(|o| o["name"] == json!(two)).unwrap();
        assert_eq!(kept["safe_search"], json!({ "enabled": true }));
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
        assert!(m.vpn_clients(&mut vpn, None).await);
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
    async fn querylog_web(
        root: std::path::PathBuf,
    ) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let cleared = Arc::new(std::sync::Mutex::new(Vec::new()));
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
}
