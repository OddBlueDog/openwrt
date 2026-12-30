//! The devices sent through the VPN, and Device control's `SafeSearch`
//! people, as AdGuard Home's clients.

use std::fmt::Write as _;

use indexmap::IndexMap;
use milkflint_core::{uc, ucjson};
use milkflint_sys::{Runner, uci, vpn};
use milkflint_ubus::Bus;
use serde_json::{Map, Value, json};

use super::{Monitor, REFUSED_EVERY_S, s};
use crate::adguardhome::model::{self, DEVCTL_PREFIX, ROUTER_CLIENT, VPN_PORT};
use crate::adguardhome::vpn_args;
use crate::redirect;

/// Device control's clients on the way to what its people need.
#[derive(Debug)]
pub(super) struct People {
    /// The addresses each is to have, by the client's name.
    wanted: IndexMap<String, Vec<String>>,
    /// Those that had to go to free their addresses, by name.
    removed: Vec<String>,
    /// What the page is told.
    pub(super) report: Value,
    /// Whether AdGuard Home was asked to change any.
    pub(super) changed: bool,
}

impl<R: Runner> Monitor<R> {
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
        let leases = self
            .env
            .root
            .read_lossy("/tmp/dhcp.leases")
            .unwrap_or_default();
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
    ///
    /// `None` while netifd doesn't answer: the devices' networks aren't known.
    pub(super) async fn vpn_wanted(&self, bus: &Bus) -> Option<Map<String, Value>> {
        let env = &self.env;
        let cfg = vpn::Configs::load(&env.root);
        let served = model::served(&cfg).map(|t| t.name);
        // whether the DNS page's servers answer through a VPN
        let upstreams_on =
            vpn_args::upstreams(cfg.milkflint.as_ref(), env.uci("dnsproxy").as_ref(), None)
                .is_some();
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
                ifaces = Some(redirect::interfaces(bus).await?);
            }
            let ifaces_now = ifaces.clone().unwrap_or_default();
            let mut ids: Vec<String> = Vec::new();
            let mut skip: Vec<String> = Vec::new();
            match d.home {
                Some("all") => ids.extend(model::zone_subnets(firewall, "lan", &ifaces_now)),
                Some("only") => ids.extend(self.addresses_of(&d.macs, &mut neigh).await),
                _ => {}
            }
            if !d.skip.is_empty() {
                skip = self.addresses_of(&d.skip, &mut neigh).await;
            }
            for g in &d.guests {
                ids.extend(model::zone_subnets(firewall, g, &ifaces_now));
            }
            let state = env.root.read_lossy(t.state_file());
            let st = if model::tunnel_direct(&cfg, &t, state.as_deref()) {
                "direct"
            } else if ready {
                "tunnel"
            } else {
                "forwarder"
            };
            // netifd can recreate WireGuard with another local port.
            // Include it in the state that invalidates the redirect rules.
            let wg_port = if dnsproxy && !own && t.kind == vpn::Kind::WireGuard {
                let tool = if cfg.amneziawg(&t.name) {
                    "/usr/bin/awg"
                } else {
                    "/usr/bin/wg"
                };
                env.cmd(tool, &["show", &t.name, "listen-port"])
                    .await
                    .and_then(|s| s.parse::<u16>().ok())
            } else {
                None
            };
            let w = json!({
                "state": st,
                "mark": t.mark_hex(),
                "port": port,
                "wg_port": wg_port,
                "source": if own { "vpn" } else { "router" },
                "ids": model::uniq(&ids),
                "skip": model::uniq(&skip),
            });
            drop(out.insert(t.name, w));
        }
        Some(out)
    }

    /// `{ id: client name }` of the clients made in its web interface.
    pub(super) fn theirs(list: &[Value]) -> IndexMap<String, Value> {
        list.iter()
            .map(|cl| (cl, uc::prop(Some(cl), "name")))
            .filter(|(_, name)| !model::own_client(*name))
            .flat_map(|(cl, name)| {
                let name = name.cloned().unwrap_or(Value::Null);
                model::strings_of(cl, "ids")
                    .into_iter()
                    .map(move |id| (id, name.clone()))
            })
            .collect()
    }

    /// Its clients, or `None` when its API doesn't answer.
    pub(super) async fn clients(&self) -> Option<Vec<Value>> {
        let have = self.api("GET", "/control/clients", None).await?;
        let clients = have.as_object()?.get("clients").and_then(Value::as_array);
        Some(clients.cloned().unwrap_or_default())
    }

    fn named<'a>(list: &'a [Value], name: &str) -> Option<&'a Value> {
        list.iter()
            .find(|cl| uc::prop(Some(cl), "name").is_some_and(|n| model::loose_eq(n, &s(name))))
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

    /// The clients Device control's people should have (their devices'
    /// addresses but those a VPN tunnel's client or a client of its own web
    /// interface has, which go in `skipped`).
    pub(super) async fn devctl_wanted(
        &self,
        people: &[model::Person],
        vpn: &Map<String, Value>,
        theirs: &IndexMap<String, Value>,
    ) -> (IndexMap<String, Vec<String>>, Map<String, Value>) {
        let vpn: Vec<String> = vpn
            .values()
            .filter(|w| model::tunnelled(w))
            .flat_map(|w| model::strings_of(w, "ids"))
            .collect();
        // a client with an address comes before one with its network: left
        // with a client here, a device in a tunnel's network would look
        // names up past the tunnel
        let through_vpn = |a: &str| vpn.iter().any(|id| model::identifies(id, a));
        let mut neigh = None;
        let mut wanted: IndexMap<String, Vec<String>> = IndexMap::new();
        let mut skipped: IndexMap<String, Vec<String>> = IndexMap::new();
        for p in people {
            // the name a person goes by in it, made unique by their id
            let mut name = format!("{DEVCTL_PREFIX}{}", p.name);
            // A person's chosen name can itself include the suffix.
            while wanted.contains_key(&name) {
                // writing to a String can't fail
                write!(name, " ({})", uc::substr(&p.id, 7, None)).unwrap_or(());
            }
            let mut ids = Vec::new();
            for a in self.addresses_of(&p.macs, &mut neigh).await {
                // One shared device must not make AdGuard Home reject
                // every other device in the second person's client.
                if through_vpn(&a)
                    || theirs.get(&a).is_some_and(uc::truthy)
                    || wanted.values().any(|assigned| assigned.contains(&a))
                {
                    skipped.entry(p.id.clone()).or_default().push(a);
                } else {
                    ids.push(a);
                }
            }
            drop(wanted.insert(name, ids));
        }
        let skipped = skipped.into_iter().map(|(id, l)| (id, json!(l)));
        (wanted, skipped.collect())
    }

    /// Every search engine its own `SafeSearch` setting has, on.
    pub(super) async fn engines(&self) -> Map<String, Value> {
        let global = match self.api("GET", "/control/safesearch/status", None).await {
            Some(Value::Object(g)) => g,
            _ => Map::from_iter(["enabled", "youtube"].map(|k| (k.to_owned(), json!(true)))),
        };
        global
            .iter()
            .filter(|(_, v)| v.is_boolean())
            .map(|(k, _)| (k.clone(), Value::Bool(true)))
            .collect()
    }

    /// Device control's people with `SafeSearch` on, whose clients in
    /// `list` let go of the addresses that another of them or one of the
    /// VPN's is to have. [`Self::devctl_take`] gives them their own.
    ///
    /// AdGuard Home rejects an address still held by another client: with
    /// no address given up before anyone claims it, two devices swapping
    /// leases would fail on every sync.
    pub(super) async fn devctl_let_go(
        &self,
        vpn: &Map<String, Value>,
        list: &[Value],
        theirs: &IndexMap<String, Value>,
    ) -> People {
        let people = model::people(self.env.uci("milkflint").as_ref());
        let (wanted, skipped) = self.devctl_wanted(&people, vpn, theirs).await;
        let vpns: Vec<String> = vpn
            .values()
            .filter(|w| model::tunnelled(w))
            .flat_map(|w| ["ids", "skip"].map(|key| model::strings_of(w, key)))
            .flatten()
            .collect();
        let mut changed = false;
        let mut removed = Vec::new();
        for client in list {
            let Some(name) = uc::prop(Some(client), "name")
                .and_then(Value::as_str)
                .filter(|n| n.starts_with(DEVCTL_PREFIX))
            else {
                continue;
            };
            let Some(ids) = wanted.get(name).filter(|ids| !ids.is_empty()) else {
                drop(self.forget(name).await);
                changed = true;
                continue;
            };
            let mut keep = model::strings_of(client, "ids");
            let before = keep.len();
            keep.retain(|id| {
                ids.contains(id)
                    || !(vpns.contains(id) || wanted.values().any(|other| other.contains(id)))
            });
            if keep.len() == before {
                continue;
            }
            changed = true;
            if keep.is_empty() {
                // An empty client isn't allowed. Keep its settings from
                // the old list for when it is put back.
                if self.forget(name).await.is_some() {
                    removed.push(name.to_owned());
                }
            } else {
                let data = Self::with(client, &[("ids", json!(keep))]);
                let _updated = self.update_client(name, data).await;
            }
        }
        People {
            wanted,
            removed,
            report: json!({ "people": people.len(), "skipped": Value::Object(skipped) }),
            changed,
        }
    }

    /// Device control's `people`, each a client with their devices'
    /// addresses and `SafeSearch` on; `list` as it was before
    /// [`Self::devctl_let_go`].
    pub(super) async fn devctl_take(&self, people: &mut People, list: &[Value]) {
        let mut engines: Option<Map<String, Value>> = None;
        for (name, ids) in people.wanted.iter().filter(|(_, ids)| !ids.is_empty()) {
            let cur = Self::named(list, name);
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
                if people.removed.contains(name) {
                    drop(self.api("POST", "/control/clients/add", Some(&data)).await);
                } else {
                    let _updated = self.update_client(name, data).await;
                }
            } else {
                let data = Self::new_client(name, &ids_v, &json!([]), &Value::Object(eng), false);
                drop(self.api("POST", "/control/clients/add", Some(&data)).await);
            }
            people.changed = true;
        }
    }

    async fn update_client(&self, name: &str, data: Value) -> bool {
        let body = json!({ "name": name, "data": data });
        self.api("POST", "/control/clients/update", Some(&body))
            .await
            .is_some()
    }

    /// A client deleted.
    async fn forget(&self, name: &str) -> Option<Value> {
        let body = json!({ "name": name });
        self.api("POST", "/control/clients/delete", Some(&body))
            .await
    }

    /// One of the VPN tunnels' clients as it should be: added, changed
    /// (only its addresses and upstreams) or removed; `false` when AdGuard
    /// Home didn't take it.
    async fn put(
        &self,
        name: &str,
        ids: Vec<String>,
        upstreams: Value,
        cur: Option<&Value>,
        previous: Option<&Value>,
    ) -> bool {
        if ids.is_empty() {
            return cur.is_none() || self.forget(name).await.is_some();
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
            return true;
        }
        // A swap can leave one client with no addresses, so it had
        // to go. Keep its AdGuard Home settings when adding it back.
        let data = if let Some(c) = cur.or(previous) {
            Self::with(c, &[("ids", ids_v), ("upstreams", upstreams)])
        } else {
            Self::new_client(
                name,
                &ids_v,
                &upstreams,
                &json!({ "enabled": false }),
                false,
            )
        };
        if cur.is_some() {
            self.update_client(name, data).await
        } else {
            self.api("POST", "/control/clients/add", Some(&data))
                .await
                .is_some()
        }
    }

    /// The VPN tunnels' clients as `vpn` needs them, from those it has
    /// (`list`), one a tunnel and one for the devices they leave out; each
    /// entry gets its `conflicts` (the addresses another client has
    /// already). The names of those it didn't take, or `None` if its API
    /// didn't answer.
    ///
    /// AdGuard Home refuses an address two clients have, so a tunnel
    /// earlier in the priority order keeps one another claims too, and a
    /// client lets go of what it no longer has before any takes it.
    pub(super) async fn vpn_clients(
        &self,
        vpn: &mut Map<String, Value>,
        list: Vec<Value>,
    ) -> Option<Vec<String>> {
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
        let mut refused: Vec<String> = Vec::new();
        // the clients of tunnels no longer there
        for cl in &list {
            if let Some(n) = uc::prop(Some(cl), "name").and_then(Value::as_str)
                && model::is_vpn_client(n)
                && !plan.iter().any(|(p, _, _)| p == n)
                && self.forget(n).await.is_none()
            {
                refused.push(n.to_owned());
            }
        }
        // first what each lets go of, then the rest
        let mut shrunk = false;
        // who has which addresses, as the lets-go go
        let mut held: Vec<(String, Vec<String>)> = list
            .iter()
            .map(|o| {
                let n = uc::prop(Some(o), "name").and_then(Value::as_str);
                (
                    n.unwrap_or_default().to_owned(),
                    model::strings_of(o, "ids"),
                )
            })
            .collect();
        for (name, ids, _) in &plan {
            let Some(c) = Self::named(&list, name) else {
                continue;
            };
            let cur = model::strings_of(c, "ids");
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
                if !self.put(name, keep, up, Some(c), None).await {
                    refused.push(name.clone());
                }
                shrunk = true;
            }
        }
        let after = if shrunk {
            Some(self.clients().await?)
        } else {
            None
        };
        for (name, ids, upstreams) in plan {
            let previous = Self::named(&list, &name);
            let cur = after.as_deref().map_or(previous, |l| Self::named(l, &name));
            if !self.put(&name, ids, upstreams, cur, previous).await {
                refused.push(name);
            }
        }
        // the router's own checks (Network Quality's probe, Test Bench) left
        // out of its figures and query log, which are about the devices
        let theirs_has = |a: &str| theirs.get(a).is_some_and(uc::truthy);
        if Self::named(after.as_deref().unwrap_or(&list), ROUTER_CLIENT).is_none()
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
        Some(model::uniq(&refused))
    }

    /// `wanted` as the redirect's table is to have it until AdGuard Home has
    /// taken the clients: a tunnel's guard lets through only the addresses
    /// it already had for the same way out, so no lookup of a device it
    /// doesn't know yet goes out past the tunnel. A tunnel whose devices no
    /// longer look names up through it keeps its guard until then too.
    pub(super) fn vpn_before(&self, wanted: &Map<String, Value>) -> Map<String, Value> {
        let had = self.state.get("vpn").and_then(Value::as_object);
        let tunnelled = |w: &Value| {
            matches!(
                uc::prop(Some(w), "state").and_then(Value::as_str),
                Some("tunnel" | "forwarder")
            )
        };
        wanted
            .iter()
            .map(|(name, want)| {
                let old = had.and_then(|h| h.get(name));
                let mut entry = want.clone();
                if tunnelled(want) {
                    let same = |k| old.and_then(|o| o.get(k)) == want.get(k);
                    let known = old
                        .filter(|o| tunnelled(o) && same("port") && same("source"))
                        .map_or_else(Vec::new, |o| model::strings_of(o, "ids"));
                    let mut ids = model::strings_of(want, "ids");
                    ids.retain(|a| known.contains(a));
                    if let Value::Object(e) = &mut entry {
                        drop(e.insert("ids".to_owned(), json!(ids)));
                    }
                } else if let Some(o) = old {
                    entry = o.clone();
                }
                (name.clone(), entry)
            })
            .collect()
    }

    /// Device control's clients and the VPN tunnels' as they should be, from
    /// those there are (`list`): what the page is told of the first, and
    /// [`Self::vpn_clients`]' answer.
    ///
    /// An address can go from either to the other, or both ways at once:
    /// Device control's let go first, and take theirs once the tunnels'
    /// have let go too.
    pub(super) async fn change_clients(
        &self,
        vpn: &mut Map<String, Value>,
        list: Vec<Value>,
    ) -> (Value, Option<Vec<String>>) {
        let theirs = Self::theirs(&list);
        let mut people = self.devctl_let_go(vpn, &list, &theirs).await;
        let now = if people.changed {
            self.clients().await
        } else {
            Some(list.clone())
        };
        let refused = match now {
            Some(now) => self.vpn_clients(vpn, now).await,
            None => None,
        };
        // whatever became of the tunnels': a client that had to go is owed
        // its place back
        self.devctl_take(&mut people, &list).await;
        (people.report, refused)
    }

    pub(super) async fn vpn_sync(&mut self, bus: &Bus) {
        // configs that can't be read don't say that a tunnel is gone, or a
        // person: AdGuard Home keeps the clients it has
        if uci::unreadable(&self.env.root, &vpn::CONFIGS).is_some() {
            return;
        }
        let Some(mut vpn) = self.vpn_wanted(bus).await else {
            return;
        };
        let before = self.vpn_before(&vpn);
        self.set("vpn", Value::Object(before.clone()));
        if self.redirect_on {
            self.redirect(true).await;
        }
        let Some(list) = self.clients().await else {
            return;
        };
        let (devctl, refused) = self.change_clients(&mut vpn, list).await;
        self.set("devctl", devctl);
        let Some(refused) = refused else {
            return;
        };
        // the others' lookups go on while one tunnel's wait
        for (name, entry) in &mut vpn {
            if refused.contains(&model::vpn_client_name(name))
                && let Some(b) = before.get(name)
            {
                *entry = b.clone();
            }
        }
        self.set("vpn", Value::Object(vpn));
        self.vpn_at = self.env.steady();
        if !refused.is_empty() && self.refused != refused {
            self.env
                .log(&format!(
                    "AdGuard Home didn't take \"{}\": that tunnel's new devices have no DNS until it does; trying again every {REFUSED_EVERY_S} s",
                    refused.join("\", \"")
                ))
                .await;
        }
        self.refused = refused;
    }
}
