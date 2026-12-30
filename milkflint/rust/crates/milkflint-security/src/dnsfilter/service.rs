//! The DNS filter page's methods (`milkflint.dnsfilter`).

mod lookups;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use mfdns_ctl::{Request, Response, Whom};
use milkflint_core::names::parse_mac;
use milkflint_sys::uci::{Batch, Package, values};
use milkflint_sys::{Cmd, Runner, SystemRunner, netlink};
use milkflint_ubus::{Bus, Call, HandlerError, NO_ARGS, Object};
use serde_json::{Value, json};

use super::env::{Env, FRONT_COMM};
use super::model::{self, BUILD_USER, FRONT_DIR};
use super::policies;
use super::wire::{
    ALLOW_POLICY, AllowArgs, CHECK_POLICY, CheckArgs, IMPORT_POLICY, ImportArgs, ON_POLICY, OnArgs,
    PAUSE_POLICY, PauseArgs, RECENT_POLICY, REMOVE_POLICY, RULES_POLICY, RecentArgs, RemoveArgs,
    RulesArgs, TOP_POLICY, TopArgs,
};
use crate::apps::Catalog;

/// How long a slow method (a restart, a list fetched and built) may take.
const SLOW: Duration = Duration::from_secs(120);

// ---- the page's methods (`milkflint.dnsfilter`) ----------------------------------------

/// The init script.
const INIT: &str = "/etc/init.d/milkflint-dnsfilter";
/// The update tool, as the schedule runs it.
const TOOL: &str = "/usr/libexec/milkflint/dnsfilter";
/// dnsmasq's leases, for the devices' names.
const LEASES: &str = "/tmp/dhcp.leases";
/// odhcpd's leases (`DHCPv6`), where the dhcp config doesn't say.
const ODHCPD_LEASES: &str = "/tmp/odhcpd.leases";
/// Where the user's own lists' text is kept (in backups).
const OWN_LISTS: &str = "/etc/milkflint/dnsfilter/lists";
/// A pasted list being tried.
const TRIAL_TEXT: &str = "/var/run/mfdns-job/trial.txt";
/// How long a control request may take.
const ASK_WITHIN: Duration = Duration::from_secs(2);
/// The longest a pause may be: a day.
const PAUSE_MAX: i64 = 86_400;

/// A refusal, as the page reads it.
fn refused(why: &str) -> Value {
    json!({ "error": why })
}

/// The page's methods, on `env`; one change at a time.
#[derive(Debug)]
pub struct Plugin<R: Runner = SystemRunner> {
    env: Env<R>,
    changing: tokio::sync::Mutex<()>,
    /// One list tried at a time: it takes minutes and changes nothing, so
    /// no change waits for it.
    trying: tokio::sync::Mutex<()>,
    /// Firmware data, scoped to this instance and its filesystem root.
    catalog: std::sync::OnceLock<(Value, Vec<model::Entry>)>,
    /// The front's process as last found, with its procd instance's pid:
    /// confirmed by two reads at the next status, rather than found again
    /// by reading every process's in /proc.
    front: std::sync::Mutex<Option<(u32, u32)>>,
    /// The kernel's neighbour table, both families (a test's own).
    neighbours: fn() -> Vec<netlink::Neighbor>,
}

impl<R: Runner + 'static> Plugin<R> {
    /// The methods on `env`.
    pub fn new(env: Env<R>) -> Self {
        Self {
            env,
            changing: tokio::sync::Mutex::new(()),
            trying: tokio::sync::Mutex::new(()),
            catalog: std::sync::OnceLock::new(),
            front: std::sync::Mutex::new(None),
            neighbours: netlink::all_neighbors,
        }
    }

    fn catalog_data(&self) -> &(Value, Vec<model::Entry>) {
        self.catalog.get_or_init(|| {
            let whole = self
                .env
                .root
                .read_json(model::CATALOG)
                .unwrap_or(Value::Null);
            let entries = whole
                .get("lists")
                .and_then(|lists| serde::Deserialize::deserialize(lists).ok())
                .unwrap_or_default();
            (whole, entries)
        })
    }

    /// The front, asked.
    async fn ask(&self, request: &Request) -> Option<Response> {
        self.env.ask(request, ASK_WITHIN).await
    }

    /// The kind of the `milkflint` section named `name`, if there is one.
    fn section_type(&self, name: &str) -> Option<String> {
        self.env
            .uci("milkflint")
            .and_then(|p| p.section(name).map(|s| s.stype.clone()))
    }

    /// The front's process under procd instance `instance`: the one found
    /// last if it is still that instance's child, else looked for again.
    fn front_process(&self, instance: u32) -> Option<u32> {
        let root = &self.env.root;
        let last = self.front.lock().ok().and_then(|held| *held);
        if let Some((under, pid)) = last
            && under == instance
            && (pid == instance
                || root
                    .read_line(format!("/proc/{pid}/stat"))
                    .and_then(|stat| model::stat_parent(&stat))
                    == Some(instance))
            && root.read_line(format!("/proc/{pid}/comm")).as_deref() == Some(FRONT_COMM)
        {
            return Some(pid);
        }
        let found = self.env.front_process(instance);
        if let Ok(mut held) = self.front.lock() {
            *held = found.map(|pid| (instance, pid));
        }
        found
    }

    /// The lists of the index in use, by their place in it.
    fn index_lists(&self) -> Vec<String> {
        self.env
            .root
            .read_json(model::UPDATE_STATE)
            .and_then(|s| serde_json::from_value(s.get("index_lists")?.clone()).ok())
            .unwrap_or_default()
    }

    /// The memory the filter uses now, in kB: the index in use, the other
    /// files beside it (the one before it, one set aside: in RAM too), and
    /// the front's and the monitor's own memory, the index they map
    /// counted once, as its file. Null while the front isn't running.
    fn using(&self, procd: Option<&Value>) -> Value {
        let env = &self.env;
        let own = |pid: u32| model::own_kb(&env.root.read_or_empty(format!("/proc/{pid}/status")));
        let Some(front) = model::instance_pid(procd, model::SERVICE, model::FRONT_INSTANCE)
            .and_then(|instance| self.front_process(instance))
            .and_then(own)
        else {
            return Value::Null;
        };
        let monitor = model::instance_pid(procd, model::SERVICE, model::MONITOR_INSTANCE)
            .and_then(own)
            .unwrap_or(0);
        let (mut index, mut kept) = (0_u64, 0_u64);
        for name in env.root.list(FRONT_DIR) {
            let path = format!("{FRONT_DIR}/{name}");
            match std::fs::symlink_metadata(env.root.path(&path)) {
                Ok(m) if m.is_file() && path == model::INDEX => index = m.len(),
                Ok(m) if m.is_file() => kept = kept.saturating_add(m.len()),
                _ => {}
            }
        }
        json!({
            "index_kb": index.div_ceil(1024),
            "kept_kb": kept.div_ceil(1024),
            "programs_kb": front.saturating_add(monitor),
        })
    }

    /// What the round of updates under way is doing, from its progress
    /// file; null when none is. The file is read, never the updates' lock:
    /// a round that found the lock held by a status read would be skipped.
    fn updating(&self) -> Value {
        let root = &self.env.root;
        let progress = root.read_json(model::UPDATE_PROGRESS);
        let cmdline = model::progress_pid(progress.as_ref()).map_or_else(String::new, |pid| {
            root.read_or_empty(format!("/proc/{pid}/cmdline"))
        });
        model::updating(progress.as_ref(), &cmdline)
    }

    /// `status`: what the filter is doing, its last update and the one
    /// under way, the memory the lists turned on would take and the memory
    /// it uses now.
    pub async fn status(&self, bus: &Bus) -> Value {
        let env = &self.env;
        let milkflint = env.uci("milkflint");
        let m = milkflint.as_ref();
        let get = |o: &str| m.and_then(|p| p.get_str("dnsfilter", o)).map(str::to_owned);
        let front = match self.ask(&Request::Ping).await {
            Some(Response::Status(s)) => json!({
                "uptime": s.uptime_secs, "index": s.index.map(|c| format!("{c:016x}")),
                "entries": s.entries, "lists": s.lists, "asked": s.asked, "blocked": s.blocked,
                "paused": s.paused_secs, "quarantined": s.quarantined.map(|c| format!("{c:016x}")),
            }),
            _ => Value::Null,
        };
        let lists = model::wanted(m, &self.catalog_data().1);
        let mut update = env
            .root
            .read_json(model::UPDATE_STATE)
            .unwrap_or(Value::Null);
        let history: model::History = update
            .as_object_mut()
            .and_then(|u| {
                // the monitor's
                let _: Option<Value> = u.remove("sources");
                u.remove("history")
            })
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default();
        let needed_kb = model::needed_kb(&lists, &history);
        let unknown = lists
            .iter()
            .filter(|l| {
                l.rules.is_none()
                    && history
                        .lists
                        .get(&l.name)
                        .is_none_or(|h| h.last_good.is_none() && h.seen.is_none())
            })
            .count();
        let admission = milkflint_sys::memory::admit(
            &env.root.read_or_empty("/proc/meminfo"),
            needed_kb,
            0,
            model::RESERVE,
        );
        let procd: Option<Value> = bus
            .call("service", "list", &json!({ "name": model::SERVICE }))
            .await
            .ok();
        json!({
            "installed": env.root.exists(model::PROGRAM),
            "enabled": model::enabled(m),
            "mode": get("mode").unwrap_or_else(|| "block".to_owned()),
            "fallback": get("fallback").unwrap_or_else(|| "open".to_owned()),
            "state": env.root.read_json(model::STATE).unwrap_or(Value::Null),
            "front": front,
            "update": update,
            "updating": self.updating(),
            "adguardhome": crate::adguardhome::model::enabled(env.uci("adguardhome").as_ref()),
            "access_point": m.and_then(|p| p.get_str("mode", "mode")) == Some("ap"),
            // choices there is no room for: the page names them
            "unapplied": policies::unapplied(&env.groups()),
            "memory": {
                "lists": lists.len(), "unknown": unknown, "needed_kb": needed_kb,
                "available_kb": admission.available_kb, "reserve_kb": admission.reserve_kb,
                "ok": admission.ok,
            },
            "using": self.using(procd.as_ref()),
        })
    }

    /// The sections of the lists turned on, when they are the ones a first
    /// boot turns on and no others: nobody chose them. None, else.
    fn lists_nobody_chose(&self, milkflint: Option<&Package>) -> Vec<String> {
        let on: Vec<(&str, String)> = milkflint
            .into_iter()
            .flat_map(|p| p.of_type("dnsfilter_list"))
            .filter(|(_, s)| s.get_str("enabled") == Some("1"))
            .map(|(_, s)| (s.get_str("id").unwrap_or(&s.name), s.name.clone()))
            .collect();
        let first_boot = self.catalog_data().0.get("first_boot");
        let theirs: BTreeSet<&str> = first_boot
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        if on.iter().map(|(id, _)| *id).collect::<BTreeSet<_>>() == theirs {
            on.into_iter().map(|(_, section)| section).collect()
        } else {
            Vec::new()
        }
    }

    /// `enable`: on or off; on is refused while AdGuard Home is on, in an
    /// access point, or without the filter's program. Turned on from off for
    /// `rules_only`, the lists nobody chose are turned off.
    pub async fn enable(&self, args: OnArgs) -> Value {
        let _change = self.changing.lock().await;
        let env = &self.env;
        let on = args.on == Some(true);
        let milkflint = env.uci("milkflint");
        if on {
            if !env.root.exists(model::PROGRAM) {
                return refused("not_installed");
            }
            if crate::adguardhome::model::enabled(env.uci("adguardhome").as_ref()) {
                return refused("adguardhome_on");
            }
            if milkflint.as_ref().and_then(|p| p.get_str("mode", "mode")) == Some("ap") {
                return refused("access_point");
            }
        }
        let mut b = Batch::new();
        let _ = b.section("milkflint", "dnsfilter", "dnsfilter").set(
            "milkflint",
            "dnsfilter",
            "enabled",
            if on { "1" } else { "0" },
        );
        if on && args.rules_only == Some(true) && !model::enabled(milkflint.as_ref()) {
            for list in self.lists_nobody_chose(milkflint.as_ref()) {
                let _ = b.set("milkflint", &list, "enabled", "0");
            }
        }
        let _ = b.commit("milkflint");
        if b.apply(self.env.runner.as_ref()).await.is_err() {
            return refused("not_saved");
        }
        if on {
            drop(env.run(Cmd::new(INIT).arg("enable")).await);
            let restart = Cmd::new(INIT).arg("restart");
            drop(env.run(restart.timeout(Duration::from_secs(60))).await);
        } else {
            let stop = Cmd::new(INIT).arg("stop");
            drop(env.run(stop.timeout(Duration::from_secs(60))).await);
            drop(env.run(Cmd::new(INIT).arg("disable")).await);
            env.sync_schedule(false).await;
        }
        json!({ "ok": true })
    }

    /// `catalog`: the lists to choose from, each with what its last update
    /// made of it; and the user's own, their addresses shown by host.
    pub fn catalog(&self) -> Value {
        let env = &self.env;
        let (whole, entries) = self.catalog_data();
        let update = env
            .root
            .read_json(model::UPDATE_STATE)
            .unwrap_or(Value::Null);
        let last = |id: &str| {
            update
                .pointer("/round/lists")
                .and_then(Value::as_array)
                .and_then(|l| {
                    l.iter()
                        .find(|x| x.get("name").and_then(Value::as_str) == Some(id))
                })
                .cloned()
                .unwrap_or(Value::Null)
        };
        let left_out = |id: &str| {
            update
                .pointer(&format!("/history/lists/{id}/left_out_since"))
                .cloned()
        };
        let milkflint = env.uci("milkflint");
        let m = milkflint.as_ref();
        let on: Vec<String> = m
            .into_iter()
            .flat_map(|p| p.of_type("dnsfilter_list"))
            .filter(|(_, s)| s.get_str("enabled") == Some("1"))
            .map(|(_, s)| s.get_str("id").unwrap_or(&s.name).to_owned())
            .collect();
        let lists: Vec<Value> = whole
            .get("lists")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|e| {
                let id = e.get("id").and_then(Value::as_str).unwrap_or_default();
                let mut e = e.clone();
                if let Some(o) = e.as_object_mut() {
                    drop(o.remove("urls"));
                    drop(o.insert("on".to_owned(), json!(on.iter().any(|x| x == id))));
                    drop(o.insert("last".to_owned(), last(id)));
                    drop(o.insert(
                        "left_out_since".to_owned(),
                        left_out(id).unwrap_or(Value::Null),
                    ));
                }
                e
            })
            .collect();
        let own: Vec<Value> = m
            .into_iter()
            .flat_map(|p| p.of_type("dnsfilter_list"))
            .filter_map(|(_, s)| {
                let id = s.get_str("id").unwrap_or(&s.name);
                // a list that left the catalog keeps its section, with
                // nothing to fetch: it is no list of the user's, and does
                // nothing (`wanted` passes it over)
                let source = s.get("url").is_some() || s.get_str("file").is_some();
                (source && !entries.iter().any(|e| e.id == id)).then(|| {
                    let urls: Vec<String> = values(s.get("url"))
                        .iter()
                        .map(|u| model::masked(u))
                        .collect();
                    json!({
                        "id": id, "urls": urls, "pasted": s.get_str("file").is_some(),
                        "role": s.get_str("role").unwrap_or("block"),
                        "plain": s.get_str("plain").unwrap_or("host"),
                        "tlds": s.get_str("tlds") == Some("1"),
                        "on": s.get_str("enabled") == Some("1"),
                        "last": last(id),
                        "left_out_since": left_out(id).unwrap_or(Value::Null),
                    })
                })
            })
            .collect();
        json!({
            "lists": lists,
            "own": own,
        })
    }

    /// `update`: a round now, left to run.
    pub fn update(&self) -> Value {
        if !model::enabled(self.env.uci("milkflint").as_ref()) {
            return refused("off");
        }
        match self
            .env
            .runner
            .start(Cmd::new(TOOL).args(["update", "now"]))
        {
            Ok(()) => json!({ "ok": true }),
            Err(_) => refused("not_started"),
        }
    }

    /// `pause`: everything passed on for a while (0 ends it).
    pub async fn pause(&self, args: PauseArgs) -> Value {
        let Some(seconds) = args.seconds.filter(|s| (0..=PAUSE_MAX).contains(s)) else {
            return refused("seconds");
        };
        let seconds = u32::try_from(seconds).unwrap_or(0);
        match self.ask(&Request::Pause { seconds }).await {
            Some(Response::Done | Response::Status(_)) => json!({ "ok": true }),
            _ => refused("not_running"),
        }
    }

    /// `check`: what the filter does with a lookup of a name, and why.
    pub async fn check(&self, args: CheckArgs) -> Value {
        let Some(name) = args.name.as_deref().and_then(model::page_name) else {
            return refused("name");
        };
        let Some(kind) = model::record_type(args.kind.as_deref()) else {
            return refused("type");
        };
        let Some(whom) = self.whom(args.who.as_deref()) else {
            return refused("who");
        };
        match self
            .ask(&Request::Explain {
                name: name.clone().into_bytes(),
                kind,
                whom,
            })
            .await
        {
            Some(Response::Explained(e)) => json!({
                "name": name,
                "verdict": format!("{:?}", e.verdict).to_lowercase(),
                "cause": format!("{:?}", e.cause).to_lowercase(),
                "lists": e.lists.iter().map(|l| String::from_utf8_lossy(l).into_owned()).collect::<Vec<_>>(),
                "labels": e.labels,
                "action": format!("{:?}", e.action).to_lowercase(),
                "instead": String::from_utf8_lossy(&e.instead),
                "apps": Catalog::load(&self.env.root).ids(e.apps),
            }),
            _ => refused("not_running"),
        }
    }

    /// Whom a check is for: everyone else when `who` is absent or empty, a
    /// person (the first of its devices seen) or a network, by its section,
    /// or a device, by its MAC. `None` for anything else.
    fn whom(&self, who: Option<&str>) -> Option<Whom> {
        let Some(who) = who.filter(|w| !w.is_empty()) else {
            return Some(Whom::Everyone);
        };
        if policies::is_network(who) {
            return Some(Whom::Profile(policies::tag(who)));
        }
        let (macs, alone) = if policies::is_person(who) {
            let milkflint = self.env.uci("milkflint");
            let section = milkflint.as_ref().and_then(|p| p.section(who));
            let devices = values(section.and_then(|s| s.get("device")));
            (devices, Whom::Profile(policies::tag(who)))
        } else {
            let mac = parse_mac(who)?;
            let groups = self.env.groups();
            let theirs = groups.iter().find(|g| g.macs.contains(&mac));
            let alone = theirs.map_or(Whom::Everyone, |g| Whom::Profile(policies::tag(&g.id)));
            (vec![who.to_owned()], alone)
        };
        // as a lookup from there is: its network's rules count too. A device
        // not seen is on no network the router knows of
        let neighbours = (self.neighbours)();
        let address = macs
            .iter()
            .find_map(|mac| policies::address_of(mac, &neighbours));
        Some(address.map_or(alone, Whom::Address))
    }

    /// `clear`: the statistics forgotten.
    pub async fn clear(&self) -> Value {
        match self.ask(&Request::Clear).await {
            Some(Response::Done) => json!({ "ok": true }),
            _ => refused("not_running"),
        }
    }

    /// `rules`: the user's own rules, and what the front makes of them.
    pub fn rules(&self) -> Value {
        let text = self.env.root.read_or_empty(model::RULES);
        json!({ "text": text, "check": model::rules_check(&text) })
    }

    /// Writes the user's own rules and has the front read them again.
    async fn write_rules(&self, text: &str, allow: Option<&str>) -> Value {
        let check = match model::rules_to_save(text, allow) {
            Ok(check) => check,
            Err(reason) => return refused(reason),
        };
        self.env.root.mkdir_all("/etc/milkflint/dnsfilter");
        if self
            .env
            .root
            .write_atomic(model::RULES, text.as_bytes(), 0o644)
            .is_err()
        {
            return refused("not_saved");
        }
        let _: Option<Response> = self.ask(&Request::Reload).await;
        json!({ "ok": true, "check": check })
    }

    /// `rules_set`: the user's own rules, whole.
    pub async fn rules_set(&self, args: RulesArgs) -> Value {
        let _change = self.changing.lock().await;
        let Some(text) = args.text else {
            return refused("text");
        };
        self.write_rules(&text, None).await
    }

    /// `allow`: a name, and what is under it, let through (a rule of the
    /// user's own, added unless there).
    pub async fn allow(&self, args: AllowArgs) -> Value {
        let _change = self.changing.lock().await;
        let Some((name, line)) = args.name.as_deref().and_then(mfdns_build::allow_rule) else {
            return refused("name");
        };
        // A failed read is not an empty file. Appending to it must
        // never silently replace the user's existing rules.
        let Ok(existing) = self.env.root.read(model::RULES) else {
            return refused("not_saved");
        };
        let mut text = existing.unwrap_or_default();
        if !text.lines().any(|l| l.trim() == line) {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&line);
            text.push('\n');
        }
        self.write_rules(&text, Some(&name)).await
    }

    /// `import`: a list of the user's own, by its address or its text,
    /// tried alone (what it holds, what would not be taken), and with
    /// `save` kept and turned on.
    pub async fn import(&self, args: ImportArgs) -> Value {
        let save = args.save == Some(true);
        let one = if save { &self.changing } else { &self.trying };
        let _one = one.lock().await;
        let env = &self.env;
        let Some(id) = model::own_id(args.id.as_deref(), &self.catalog_data().1) else {
            return refused("id");
        };
        // a section of that name that is not a list (the DNS page's
        // `dns`, `banip`, …) would be made one, and deleted with it
        if self
            .section_type(&id)
            .is_some_and(|kind| kind != "dnsfilter_list")
        {
            return refused("id");
        }
        let url = match args.url.as_deref().filter(|u| !u.trim().is_empty()) {
            Some(u) => match model::import_url(u) {
                Some(u) => Some(u),
                None => return refused("url"),
            },
            None => None,
        };
        let text = args.text.filter(|t| !t.is_empty());
        if url.is_some() == text.is_some() {
            return refused("source");
        }
        if text
            .as_ref()
            .is_some_and(|t| t.len() > model::IMPORT_TEXT_MAX || t.contains('\0'))
        {
            return refused("text");
        }
        let allow = match args.role.as_deref() {
            None | Some("block") => false,
            Some("allow") => true,
            Some(_) => return refused("role"),
        };
        let subtree = match args.plain.as_deref() {
            None | Some("host") => false,
            Some("subtree") => true,
            Some(_) => return refused("plain"),
        };
        let tlds = args.tlds == Some(true);
        if save {
            return self
                .keep(&id, url.as_deref(), text.as_deref(), (allow, subtree, tlds))
                .await;
        }
        let source = if let Some(u) = url {
            model::Source::Urls(vec![u])
        } else {
            env.prepare().await;
            let t = text.unwrap_or_default();
            if env
                .root
                .write_atomic(TRIAL_TEXT, t.as_bytes(), 0o640)
                .is_err()
            {
                return refused("not_saved");
            }
            let _: bool = env.chown(&format!("root:{BUILD_USER}"), TRIAL_TEXT).await;
            model::Source::File(TRIAL_TEXT.to_owned())
        };
        let list = model::Wanted {
            name: id,
            allow,
            subtree,
            tlds,
            source,
            rules: None,
        };
        let tried = super::update::trial(env, &list).await;
        drop(std::fs::remove_file(env.root.path(TRIAL_TEXT)));
        match tried {
            Ok(report) => {
                let (fetched, skipped) = report
                    .lists
                    .first()
                    .map_or((Value::Null, Value::Null), |(_, f)| match f {
                        model::Fetched::Came { lines, rules, not_understood } => (
                            json!({ "lines": lines, "rules": rules, "not_understood": not_understood }),
                            Value::Null,
                        ),
                        model::Fetched::Failed(why) => (Value::Null, json!(why)),
                    });
                json!({
                    "ok": true, "result": fetched, "failed": skipped,
                    "skipped": report.skipped.iter().map(|(_, why, n)| json!({ "reason": why, "count": n })).collect::<Vec<_>>(),
                    "memory_kb": model::needed_kb(core::slice::from_ref(&list), &model::History::default()),
                })
            }
            Err(why) => refused(why),
        }
    }

    /// A list of the user's own kept, turned on, and the filter told.
    async fn keep(
        &self,
        id: &str,
        url: Option<&str>,
        text: Option<&str>,
        (allow, subtree, tlds): (bool, bool, bool),
    ) -> Value {
        let env = &self.env;
        let file = format!("{OWN_LISTS}/{id}");
        // the text's name until the settings are saved: the list there was
        // keeps its own if they aren't
        let new = format!("{file}.new");
        let saved = env.uci("milkflint");
        let has = |o| saved.as_ref().is_some_and(|p| p.get(id, o).is_some());
        let mut b = Batch::new();
        let _ = b
            .section("milkflint", id, "dnsfilter_list")
            .set("milkflint", id, "id", id)
            .set("milkflint", id, "enabled", "1")
            .set(
                "milkflint",
                id,
                "role",
                if allow { "allow" } else { "block" },
            )
            .set(
                "milkflint",
                id,
                "plain",
                if subtree { "subtree" } else { "host" },
            )
            .set("milkflint", id, "tlds", if tlds { "1" } else { "0" })
            .delete("milkflint", id, Some("url"), has("url"))
            .delete("milkflint", id, Some("file"), has("file"));
        if let Some(u) = url {
            let _ = b.add_list("milkflint", id, "url", u);
        }
        if let Some(t) = text {
            env.root.mkdir_all(OWN_LISTS);
            if env.root.write_atomic(&new, t.as_bytes(), 0o644).is_err() {
                return refused("not_saved");
            }
            let _ = b.set("milkflint", id, "file", &file);
        }
        let _ = b.commit("milkflint");
        let named = || std::fs::rename(env.root.path(&new), env.root.path(&file)).is_ok();
        if b.apply(env.runner.as_ref()).await.is_err() || (text.is_some() && !named()) {
            env.root.remove(&new);
            return refused("not_saved");
        }
        if url.is_some() {
            env.root.remove(&file);
        }
        drop(env.run(Cmd::new(INIT).arg("reload")).await);
        json!({ "ok": true, "id": id })
    }

    /// `remove`: a list of the user's own, and its text.
    pub async fn remove(&self, args: RemoveArgs) -> Value {
        let _change = self.changing.lock().await;
        let env = &self.env;
        let Some(id) = model::own_id(args.id.as_deref(), &self.catalog_data().1) else {
            return refused("id");
        };
        if self.section_type(&id).as_deref() != Some("dnsfilter_list") {
            return refused("id");
        }
        let mut b = Batch::new();
        let _ = b.delete("milkflint", &id, None, true).commit("milkflint");
        if b.apply(env.runner.as_ref()).await.is_err() {
            return refused("not_saved");
        }
        env.root.remove(format!("{OWN_LISTS}/{id}"));
        drop(env.run(Cmd::new(INIT).arg("reload")).await);
        json!({ "ok": true })
    }
}

/// `milkflint.dnsfilter` on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Env::system())
}

/// `milkflint.dnsfilter` on `env`.
pub fn objects_with<R: Runner + 'static>(env: Env<R>) -> Vec<Object> {
    let p = Arc::new(Plugin::new(env));
    vec![
        Object::new("milkflint.dnsfilter")
            .method_on(&p, "status", NO_ARGS, |p, c: Call, (): ()| async move {
                Ok::<_, HandlerError>(p.status(c.bus()).await)
            })
            .method_on(&p, "catalog", NO_ARGS, |p, _c: Call, (): ()| async move {
                Ok::<_, HandlerError>(p.catalog())
            })
            .method_on_with_timeout(&p, "enable", ON_POLICY, SLOW, |p, _c: Call, a: OnArgs| async move {
                Ok::<_, HandlerError>(p.enable(a).await)
            })
            .method_on(&p, "update", NO_ARGS, |p, _c: Call, (): ()| async move {
                Ok::<_, HandlerError>(p.update())
            })
            .method_on(&p, "pause", PAUSE_POLICY, |p, _c: Call, a: PauseArgs| async move {
                Ok::<_, HandlerError>(p.pause(a).await)
            })
            .method_on(&p, "check", CHECK_POLICY, |p, _c: Call, a: CheckArgs| async move {
                Ok::<_, HandlerError>(p.check(a).await)
            })
            .method_on(&p, "hours", NO_ARGS, |p, _c: Call, (): ()| async move {
                Ok::<_, HandlerError>(p.hours().await)
            })
            .method_on(&p, "top", TOP_POLICY, |p, _c: Call, a: TopArgs| async move {
                Ok::<_, HandlerError>(p.top(a).await)
            })
            .method_on(&p, "recent", RECENT_POLICY, |p, _c: Call, a: RecentArgs| async move {
                Ok::<_, HandlerError>(p.recent(a).await)
            })
            .method_on(&p, "clear", NO_ARGS, |p, _c: Call, (): ()| async move {
                Ok::<_, HandlerError>(p.clear().await)
            })
            .method_on(&p, "rules", NO_ARGS, |p, _c: Call, (): ()| async move {
                Ok::<_, HandlerError>(p.rules())
            })
            .method_on(&p, "rules_set", RULES_POLICY, |p, _c: Call, a: RulesArgs| async move {
                Ok::<_, HandlerError>(p.rules_set(a).await)
            })
            .method_on(&p, "allow", ALLOW_POLICY, |p, _c: Call, a: AllowArgs| async move {
                Ok::<_, HandlerError>(p.allow(a).await)
            })
            .method_on_with_timeout(&p, "import", IMPORT_POLICY, SLOW, |p, _c: Call, a: ImportArgs| async move {
                Ok::<_, HandlerError>(p.import(a).await)
            })
            .method_on(&p, "remove", REMOVE_POLICY, |p, _c: Call, a: RemoveArgs| async move {
                Ok::<_, HandlerError>(p.remove(a).await)
            }),
    ]
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::shadow_unrelated,
    reason = "tests"
)]
pub(super) mod tests {
    use milkflint_sys::{FakeClock, FakeRunner, Host, Output, Root, SystemClock};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::UnixStream;

    use super::lookups::newest;
    use super::*;
    use crate::apps::KEPT_PATH;
    use crate::tests::{Doing, full_flash, served};

    /// The methods on a pretend router: the filter's program there, the
    /// configs given.
    fn plugin(dir: &tempfile::TempDir, configs: &[(&str, &str)]) -> Plugin<FakeRunner> {
        plugin_with(dir, configs, FakeRunner::new())
    }

    /// The same, its programs answering as `runner` has them.
    fn plugin_with(
        dir: &tempfile::TempDir,
        configs: &[(&str, &str)],
        runner: FakeRunner,
    ) -> Plugin<FakeRunner> {
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path("/etc/config")).unwrap();
        std::fs::create_dir_all(root.path("/usr/bin")).unwrap();
        std::fs::write(root.path(model::PROGRAM), "").unwrap();
        for (name, text) in configs {
            std::fs::write(root.path(format!("/etc/config/{name}")), text).unwrap();
        }
        Plugin::new(Env(Host::new(root, runner, SystemClock)))
    }

    /// The commands run so far.
    fn ran(p: &Plugin<FakeRunner>) -> Vec<String> {
        p.env.runner.seen().iter().map(Cmd::display).collect()
    }

    /// `text` put where the fake router keeps `path`.
    fn put(p: &Plugin<FakeRunner>, path: &str, text: impl AsRef<[u8]>) {
        write(&p.env.root, path, text);
    }

    fn write(root: &Root, path: &str, text: impl AsRef<[u8]>) {
        let at = root.path(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
    }

    const ON: &str = "config dnsfilter 'dnsfilter'\n\toption enabled '1'\n";

    #[tokio::test]
    async fn the_schedule_is_a_block_of_roots_crontab_while_the_filter_is_on() {
        use crate::crontab::CRONTAB;
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(&dir, &[("milkflint", ON)]);
        let own = b"# d\xe9marrage\n0 5 * * * /root/backup\n";
        put(&p, CRONTAB, own);
        p.env.sync_schedule(true).await;
        let now = std::fs::read(p.env.root.path(CRONTAB)).unwrap();
        assert_eq!(now.get(..own.len()), Some(&own[..]));
        assert!(now.ends_with(b"dnsfilter update scheduled\n# milkflint-dnsfilter end\n"));
        p.env.sync_schedule(false).await;
        assert_eq!(std::fs::read(p.env.root.path(CRONTAB)).unwrap(), own);
    }

    /// A settings change that isn't saved: the page says so, and nothing is
    /// started, stopped or deleted as if it were.
    #[tokio::test]
    async fn a_change_that_is_not_saved_changes_nothing() {
        let own = "config dnsfilter_list 'mine'\n\toption id 'mine'\n\toption enabled '1'\n";
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(&dir, &[("milkflint", &format!("{ON}{own}"))]);
        put(
            &p,
            "/etc/milkflint/dnsfilter/lists/mine",
            "ads.example.com\n",
        );
        for on in [true, false] {
            let args = OnArgs {
                on: Some(on),
                rules_only: None,
            };
            assert_eq!(p.enable(args).await, refused("not_saved"));
        }
        let list = |url: Option<&str>, text: Option<&str>| ImportArgs {
            id: Some("mine".to_owned()),
            url: url.map(str::to_owned),
            text: text.map(str::to_owned),
            role: None,
            plain: None,
            tlds: None,
            save: Some(true),
        };
        let args = list(Some("https://example.com/l.txt"), None);
        assert_eq!(p.import(args).await, refused("not_saved"));
        let args = list(None, Some("other.example.com\n"));
        assert_eq!(p.import(args).await, refused("not_saved"));
        let id = Some("mine".to_owned());
        assert_eq!(p.remove(RemoveArgs { id }).await, refused("not_saved"));
        assert_eq!(
            p.env
                .root
                .read_or_empty("/etc/milkflint/dnsfilter/lists/mine"),
            "ads.example.com\n",
            "its text is still what the settings name"
        );
        assert_eq!(p.env.root.list(OWN_LISTS), ["mine"], "and nothing else");
        let tries = ["/sbin/uci batch", "/sbin/uci revert milkflint"];
        assert_eq!(ran(&p), tries.repeat(5));
    }

    #[tokio::test]
    async fn on_is_refused_while_adguard_home_is_on_or_in_an_access_point() {
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(
            &dir,
            &[(
                "adguardhome",
                "config adguardhome 'config'\n\toption enabled '1'\n",
            )],
        );
        let on = || OnArgs {
            on: Some(true),
            rules_only: Some(true),
        };
        assert_eq!(p.enable(on()).await, json!({ "error": "adguardhome_on" }));
        let p = plugin(
            &dir,
            &[
                (
                    "adguardhome",
                    "config adguardhome 'config'\n\toption enabled '0'\n",
                ),
                ("milkflint", "config mode 'mode'\n\toption mode 'ap'\n"),
            ],
        );
        assert_eq!(p.enable(on()).await, json!({ "error": "access_point" }));
        std::fs::remove_file(p.env.root.path(model::PROGRAM)).unwrap();
        assert_eq!(p.enable(on()).await, json!({ "error": "not_installed" }));
    }

    #[test]
    fn only_a_block_to_come_has_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let clock = FakeClock::new(1_800_000_000);
        clock.advance(Duration::from_secs(50));
        let env = Env(Host::new(Root::at(dir.path()), FakeRunner::new(), clock));
        env.root.mkdir_all("/var/run/milkflint");
        let file = format!(
            r#"{{"devctl_kid1":{{"apps":1,"allowed":2,"soon":0,"soon_at":0}},
                "net_lan":{{"apps":0,"allowed":0,"soon":1,"soon_at":{}}}}}"#,
            env.now() + 300
        );
        env.root
            .write_atomic(KEPT_PATH, file.as_bytes(), 0o644)
            .unwrap();
        let kept = env.kept();
        let kid = kept["devctl_kid1"];
        assert_eq!((kid.apps, kid.allowed, kid.soon_at), (1, 2, 0));
        // on the clock the front reads
        assert_eq!(kept["net_lan"].soon_at, 350);
    }

    /// Turns the filter on, from `before`, with these lists on or off, and
    /// returns which of them that turned off in the same batch.
    async fn turned_off(
        before: &str,
        lists: &[(&'static str, &str)],
        rules_only: Option<bool>,
    ) -> Vec<&'static str> {
        let dir = tempfile::tempdir().unwrap();
        let mut sections = vec![format!(
            "config dnsfilter 'dnsfilter'\n\toption enabled '{before}'\n"
        )];
        sections.extend(lists.iter().map(|(id, enabled)| {
            format!(
                "config dnsfilter_list 'list_{id}'\n\toption id '{id}'\n\
                 \toption enabled '{enabled}'\n"
            )
        }));
        let saves = FakeRunner::new().answer("/sbin/uci batch", Output::ok(""));
        let p = plugin_with(&dir, &[("milkflint", &sections.concat())], saves);
        let catalog = r#"{ "first_boot": ["pro", "threats"], "lists": [] }"#;
        put(&p, model::CATALOG, catalog);
        let args = OnArgs {
            on: Some(true),
            rules_only,
        };
        assert_eq!(p.enable(args).await, json!({ "ok": true }));

        let ran = p.env.runner.seen();
        let mut found = None;
        for off in [&[][..], &["pro", "threats"]] {
            let mut b = Batch::new();
            let _ = b.section("milkflint", "dnsfilter", "dnsfilter").set(
                "milkflint",
                "dnsfilter",
                "enabled",
                "1",
            );
            for id in off {
                let _ = b.set("milkflint", &format!("list_{id}"), "enabled", "0");
            }
            let _ = b.commit("milkflint");
            let runner = FakeRunner::new();
            drop(b.apply(&runner).await);
            if ran.first() == runner.seen().first() {
                found = Some(off.to_vec());
            }
        }
        found.unwrap()
    }

    #[tokio::test]
    async fn on_for_your_own_rules_turns_off_the_lists_nobody_chose() {
        let first_boot = [("pro", "1"), ("threats", "1"), ("extra", "0")];
        assert_eq!(
            turned_off("0", &first_boot, Some(true)).await,
            ["pro", "threats"]
        );
        // a list added to them, or one of them turned off, is a choice; so
        // is turning the filter on for its lists, and having it on already
        let added = [("pro", "1"), ("threats", "1"), ("extra", "1")];
        let fewer = [("pro", "1"), ("threats", "0")];
        for (before, lists, rules_only) in [
            ("0", &added[..], Some(true)),
            ("0", &fewer, Some(true)),
            ("0", &[], Some(true)),
            ("0", &first_boot, Some(false)),
            ("0", &first_boot, None),
            ("1", &first_boot, Some(true)),
        ] {
            assert!(
                turned_off(before, lists, rules_only).await.is_empty(),
                "from {before}: {lists:?}, {rules_only:?}"
            );
        }
    }

    #[tokio::test]
    async fn arguments_out_of_their_range_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(&dir, &[]);
        let pause = |s| PauseArgs { seconds: Some(s) };
        assert_eq!(p.pause(pause(-1)).await, refused("seconds"));
        assert_eq!(p.pause(pause(86_401)).await, refused("seconds"));
        let check = |n: &str, t: Option<&str>| CheckArgs {
            name: Some(n.to_owned()),
            kind: t.map(str::to_owned),
            who: None,
        };
        assert_eq!(p.check(check("a b", None)).await, refused("name"));
        assert_eq!(
            p.check(check("ads.example.com", Some("x"))).await,
            refused("type")
        );
        // whom for, but neither a person nor a device
        let whom = CheckArgs {
            who: Some("someone".to_owned()),
            ..check("ads.example.com", None)
        };
        assert_eq!(p.check(whom).await, refused("who"));
        // a front that isn't there
        assert_eq!(
            p.check(check("ads.example.com", None)).await,
            refused("not_running")
        );
        assert_eq!(p.hours().await, refused("not_running"));
        assert_eq!(
            p.top(TopArgs {
                list: Some("x".to_owned())
            })
            .await,
            refused("list")
        );
        for newest in [None, Some(0), Some(-1), Some(2001), Some(i64::MAX)] {
            assert_eq!(
                p.recent(RecentArgs { newest }).await,
                refused("newest"),
                "{newest:?}"
            );
        }
        // a front that isn't there
        assert_eq!(
            p.recent(RecentArgs { newest: Some(50) }).await,
            refused("not_running")
        );
        let import = |id: &str, url: Option<&str>, text: Option<&str>| ImportArgs {
            id: Some(id.to_owned()),
            url: url.map(str::to_owned),
            text: text.map(str::to_owned),
            ..ImportArgs::default()
        };
        assert_eq!(
            p.import(import("../x", Some("https://x.example/"), None))
                .await,
            refused("id")
        );
        assert_eq!(
            p.import(import("mine", Some("http://x.example/"), None))
                .await,
            refused("url")
        );
        assert_eq!(
            p.import(import("mine", None, None)).await,
            refused("source")
        );
        assert_eq!(
            p.import(import("mine", Some("https://x.example/"), Some("a")))
                .await,
            refused("source")
        );
        let mut role = import("mine", Some("https://x.example/"), None);
        role.role = Some("both".to_owned());
        assert_eq!(p.import(role).await, refused("role"));
        assert_eq!(
            p.remove(RemoveArgs {
                id: Some("mine".to_owned())
            })
            .await,
            refused("id")
        );
        assert_eq!(p.update(), refused("off"));
    }

    #[tokio::test]
    async fn your_own_rules_are_written_and_a_name_let_through_once() {
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(&dir, &[]);
        let r = p
            .rules_set(RulesArgs {
                text: Some("||ads.example.com^\n/regex/\n".to_owned()),
            })
            .await;
        assert_eq!(r["ok"], true);
        assert_eq!(r["check"]["problems"], json!([[2, "regex"]]));
        for _ in 0..2 {
            let a = p
                .allow(AllowArgs {
                    name: Some("Shop.Example.com".to_owned()),
                })
                .await;
            assert_eq!(a["ok"], true);
        }
        assert_eq!(
            p.env.root.read_or_empty(model::RULES),
            "||ads.example.com^\n/regex/\n@@||shop.example.com^\n"
        );
        let before = p.env.root.read_or_empty(model::RULES);
        for name in [
            "$(x)",
            "com",
            "192.0.2.1",
            "shop.example\nother.example",
            "shop.example\r\n@@||other.example^",
            "shop.example^$badfilter",
            "shop.example\0",
            "shop.example\n",
            "shop.example..",
        ] {
            assert_eq!(
                p.allow(AllowArgs {
                    name: Some(name.to_owned())
                })
                .await,
                refused("name"),
                "{name:?}",
            );
            assert_eq!(p.env.root.read_or_empty(model::RULES), before);
        }
        for text in [None, Some("x\0".to_owned())] {
            assert_eq!(p.rules_set(RulesArgs { text }).await, refused("text"));
        }
        assert_eq!(p.rules()["check"]["rules"], 2);
    }

    #[tokio::test]
    async fn rules_that_cannot_be_written_are_not_said_to_be_saved() {
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(&dir, &[]);
        put(&p, model::RULES, "||old.example^\n");
        full_flash(&p.env.root, model::RULES);
        p.env.root.mkdir_all(FRONT_DIR);
        let front = std::os::unix::net::UnixListener::bind(p.env.root.path(model::CONTROL));
        let front = front.unwrap();
        front.set_nonblocking(true).unwrap();
        let text = Some("||new.example^\n".to_owned());
        assert_eq!(p.rules_set(RulesArgs { text }).await, refused("not_saved"));
        let name = Some("shop.example".to_owned());
        assert_eq!(p.allow(AllowArgs { name }).await, refused("not_saved"));
        assert_eq!(p.rules()["text"], "||old.example^\n");
        assert!(front.accept().is_err(), "the front has nothing to read");
    }

    #[tokio::test]
    async fn refused_exceptions_leave_the_previous_rules_intact() {
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(&dir, &[]);
        let allow = || AllowArgs {
            name: Some("Shop.Example".to_owned()),
        };
        let set = |text: &str| RulesArgs {
            text: Some(text.to_owned()),
        };
        for (text, reason) in [
            (
                "@@||shop.example^$badfilter\n@@||shop.example^$dnstype=A".to_owned(),
                "allow_conflict",
            ),
            ("a.b\n".repeat(mfdns_build::OWN_RULES_MAX), "rule_limit"),
            ("!".repeat(model::RULES_TEXT_MAX), "text"),
        ] {
            assert_eq!(p.rules_set(set(&text)).await["ok"], true);
            assert_eq!(p.allow(allow()).await, refused(reason));
            assert_eq!(p.env.root.read_or_empty(model::RULES), text);
        }
        let too_many = "a.b\n".repeat(mfdns_build::OWN_RULES_MAX + 1);
        assert_eq!(p.rules_set(set(&too_many)).await, refused("rule_limit"));
        assert_eq!(
            p.env.root.read_or_empty(model::RULES).len(),
            model::RULES_TEXT_MAX
        );
    }

    #[tokio::test]
    async fn appending_an_exception_cannot_replace_unreadable_rules() {
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(&dir, &[]);
        p.env.root.mkdir_all("/etc/milkflint/dnsfilter");
        let bytes = b"existing.example\n\xff";
        p.env.root.write_atomic(model::RULES, bytes, 0o644).unwrap();
        let result = p
            .allow(AllowArgs {
                name: Some("shop.example".to_owned()),
            })
            .await;
        assert_eq!(result, refused("not_saved"));
        assert_eq!(p.env.root.read_bytes(model::RULES).unwrap().unwrap(), bytes);
    }

    /// The front's pages of `kept` lookups (0, 1, 2… oldest first), 500 a
    /// page, as `newest` asks for them; and the skips it was asked.
    async fn newest_of(n: usize, kept: u32) -> (Vec<u32>, usize, Vec<usize>) {
        let asked = std::sync::Mutex::new(Vec::new());
        let page = |skip: usize| {
            asked.lock().unwrap().push(skip);
            let from = u32::try_from(skip).unwrap();
            let rows: Vec<u32> = (from..kept).take(500).collect();
            let more = kept.saturating_sub(from) > 500;
            async move { Some((rows, more)) }
        };
        let (rows, total) = newest(n, 2000, page).await.unwrap();
        (rows, total, asked.into_inner().unwrap())
    }

    #[tokio::test]
    async fn the_newest_lookups_from_the_pages_that_hold_them() {
        // all kept, as on a busy router: one page, of the newest alone
        let (rows, kept, asked) = newest_of(50, 2000).await;
        assert_eq!(rows, (1950..2000).rev().collect::<Vec<_>>());
        assert_eq!((kept, asked), (2000, vec![1950]));
        // fewer kept (long names): back twice as far each time
        let (rows, kept, asked) = newest_of(50, 1900).await;
        assert_eq!(rows, (1850..1900).rev().collect::<Vec<_>>());
        assert_eq!((kept, asked), (1900, vec![1950, 1900, 1800]));
        // more than a page: the pages from the first wanted to the end
        let (rows, kept, asked) = newest_of(600, 2000).await;
        assert_eq!(rows, (1400..2000).rev().collect::<Vec<_>>());
        assert_eq!((kept, asked), (2000, vec![1400, 1900]));
        // just started: a few kept, all of them
        let (rows, kept, _) = newest_of(50, 30).await;
        assert_eq!((rows, kept), ((0..30).rev().collect(), 30));
        let (rows, kept, _) = newest_of(100, 120).await;
        assert_eq!((rows, kept), ((20..120).rev().collect(), 120));
        // back past where the newest begin, then on to the end
        let (rows, kept, asked) = newest_of(400, 1100).await;
        assert_eq!(rows, (700..1100).rev().collect::<Vec<_>>());
        assert_eq!((kept, asked), (1100, vec![1600, 1200, 400, 900]));
        // the newest begin before the page that found the end: that part asked for too
        let (rows, kept, asked) = newest_of(150, 1960).await;
        assert_eq!(rows, (1810..1960).rev().collect::<Vec<_>>());
        assert_eq!((kept, asked), (1960, vec![1850, 1810]));
        // every one kept
        let (rows, kept, _) = newest_of(2000, 1999).await;
        assert_eq!(
            (rows.len(), rows.first(), rows.last(), kept),
            (1999, Some(&1998), Some(&0), 1999)
        );
        // none
        let (rows, kept, _) = newest_of(50, 0).await;
        assert_eq!((rows, kept), (vec![], 0));
    }

    #[test]
    fn the_catalog_method_sends_the_lists_and_your_own_alone() {
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(&dir, &[]);
        let at = p.env.root.path(model::CATALOG);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        // an older catalog's presets are not passed on: the page has none
        std::fs::write(
            at,
            r#"{ "_": "x", "presets": { "light": ["ads"] }, "first_boot": ["ads"], "lists": [
                { "id": "ads", "name": "Ads", "role": "block", "urls": ["https://a.example/ads.txt"], "plain": "host", "tlds": false }
            ] }"#,
        )
        .unwrap();
        let c = p.catalog();
        // Once loaded, static firmware data stays with the plugin.
        // Another instance must never see this root's cached catalog.
        std::fs::remove_file(p.env.root.path(model::CATALOG)).unwrap();
        assert_eq!(p.catalog(), c);
        assert_eq!(plugin(&dir, &[]).catalog()["lists"], json!([]));
        let keys: Vec<&String> = c.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["lists", "own"]);
        assert_eq!(c["lists"][0]["id"], "ads");
        assert_eq!(c["lists"][0].get("urls"), None);
        // a list that left the catalog keeps its section, with nothing to
        // fetch: not shown as one of the user's
        std::fs::write(
            p.env.root.path("/etc/config/milkflint"),
            "config dnsfilter_list 'list_gone'\n\toption id 'gone-list'\n\toption enabled '1'\n\
             config dnsfilter_list 'mine'\n\toption id 'mine'\n\toption enabled '1'\n\
             \tlist url 'https://k.example/l?key=s'\n",
        )
        .unwrap();
        let own = p.catalog()["own"].clone();
        assert_eq!(own.as_array().map(Vec::len), Some(1), "{own}");
        assert_eq!(own[0]["id"], "mine");
    }

    #[tokio::test]
    async fn a_list_of_your_own_cannot_take_another_sections_name() {
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(
            &dir,
            &[("milkflint", "config dns 'dns'\n\toption server 'quad9'\n")],
        );
        let import = |id: &str| ImportArgs {
            id: Some(id.to_owned()),
            url: Some("https://x.example/l.txt".to_owned()),
            save: Some(true),
            ..ImportArgs::default()
        };
        // the DNS page's section is not made a list (and so deleted with it)
        assert_eq!(p.import(import("dns")).await, refused("id"));
        assert_eq!(p.import(import("list_hagezi_pro")).await, refused("id"));
        assert!(
            p.env
                .root
                .read_or_empty("/etc/config/milkflint")
                .contains("option server 'quad9'")
        );
        assert_eq!(
            p.remove(RemoveArgs {
                id: Some("dns".to_owned())
            })
            .await,
            refused("id")
        );
    }

    #[tokio::test]
    async fn the_last_lookups_come_with_the_fronts_clock() {
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(&dir, &[]);
        let row = mfdns_ctl::Row {
            at_secs: 640,
            device: [0; 16],
            name: b"ads.example.com".to_vec(),
            kind: 1,
            outcome: mfdns_ctl::Outcome::Blocked,
            lists: 0,
            took_micros: 0,
            profile: 0,
        };
        let recent = |rows: Vec<mfdns_ctl::Row>| Response::Recent {
            rows,
            more: mfdns_ctl::Flag::Off,
        };
        // the newest 50 of what all 2,000 would be: one row, kept at 0
        let task = front(
            &p.env.root,
            vec![
                (Request::Recent { skip: 1950 }, Some(recent(vec![]))),
                (Request::Recent { skip: 1900 }, Some(recent(vec![]))),
                (Request::Recent { skip: 1800 }, Some(recent(vec![]))),
                (Request::Recent { skip: 1600 }, Some(recent(vec![]))),
                (Request::Recent { skip: 1200 }, Some(recent(vec![]))),
                (Request::Recent { skip: 400 }, Some(recent(vec![]))),
                (Request::Recent { skip: 0 }, Some(recent(vec![row]))),
                (Request::Ping, Some(status(0xab))),
            ],
        );
        let answer = p.recent(RecentArgs { newest: Some(50) }).await;
        task.await.unwrap();
        assert_eq!(
            (answer["now"].as_u64(), answer["kept"].as_u64()),
            (Some(652), Some(1))
        );
        assert_eq!(answer["rows"][0]["at"], 640);
    }

    /// A laptop and a phone (a private MAC), each at an IPv4 and an IPv6
    /// address, as the neighbour table has them.
    fn household() -> Vec<netlink::Neighbor> {
        let entry = |at: &str, mac: [u8; 6]| {
            let dst: std::net::IpAddr = at.parse().unwrap();
            netlink::Neighbor {
                family: if dst.is_ipv4() {
                    netlink::AF_INET
                } else {
                    netlink::AF_INET6
                },
                ifindex: 4,
                state: 0x02,
                dst: Some(dst),
                lladdr: Some(mac.to_vec()),
                confirmed: None,
            }
        };
        vec![
            entry("192.168.1.20", [0, 0, 0x5e, 0, 0x53, 1]),
            entry("fd12:3456:789a:1::20", [0, 0, 0x5e, 0, 0x53, 1]),
            entry("192.168.1.21", [2, 0, 0, 0, 0, 2]),
            entry("fd12:3456:789a:1::b2", [2, 0, 0, 0, 0, 2]),
        ]
    }

    /// The front's 16 octets for an address.
    fn octets(at: &str) -> [u8; 16] {
        match at.parse::<std::net::IpAddr>().unwrap() {
            std::net::IpAddr::V4(v4) => v4.to_ipv6_mapped().octets(),
            std::net::IpAddr::V6(v6) => v6.octets(),
        }
    }

    #[tokio::test]
    async fn the_busiest_devices_and_the_last_lookups_go_by_the_devices_names() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = plugin(
            &dir,
            &[(
                "dhcp",
                "config host\n\toption name 'work-laptop'\n\toption mac '00:00:5E:00:53:01'\n",
            )],
        );
        p.neighbours = household;
        std::fs::create_dir_all(p.env.root.path("/tmp")).unwrap();
        std::fs::write(
            p.env.root.path(LEASES),
            "1765400000 00:00:5e:00:53:01 192.168.1.20 laptop *\n1765400000 02:00:00:00:00:02 192.168.1.21 * *\n",
        )
        .unwrap();
        let entry = |at: &str, count, extra| mfdns_ctl::TopEntry {
            key: octets(at).to_vec(),
            count,
            over: 0,
            extra,
        };
        let top = Response::Top(vec![
            entry("fd12:3456:789a:1::20", 300, 10),
            entry("192.168.1.20", 48, 2),
            entry("fd12:3456:789a:1::b2", 9, 0),
            entry("192.168.1.21", 7, 1),
            entry("fd12:3456:789a:1::dead", 3, 0),
            // not an address: left out
            mfdns_ctl::TopEntry {
                key: vec![1, 2, 3],
                count: 1,
                over: 0,
                extra: 0,
            },
        ]);
        let row = |at: &str| mfdns_ctl::Row {
            at_secs: 600,
            device: octets(at),
            name: b"example.com".to_vec(),
            kind: 28,
            outcome: mfdns_ctl::Outcome::Forwarded,
            lists: 0,
            took_micros: 0,
            profile: 0,
        };
        let recent = Response::Recent {
            rows: vec![
                row("fd12:3456:789a:1::20"),
                row("fd12:3456:789a:1::b2"),
                row("fd12:3456:789a:1::dead"),
            ],
            more: mfdns_ctl::Flag::Off,
        };
        let task = front(
            &p.env.root,
            vec![
                (Request::Top(mfdns_ctl::TopList::Devices), Some(top)),
                (Request::Recent { skip: 0 }, Some(recent)),
                (Request::Ping, None),
            ],
        );
        let busiest = p
            .top(TopArgs {
                list: Some("devices".to_owned()),
            })
            .await;
        let last = p
            .recent(RecentArgs {
                newest: Some(i64::try_from(mfdns_stats::RECENT).unwrap()),
            })
            .await;
        task.await.unwrap();
        // one row a device, under the name given it on All devices; one
        // with no name by its IPv4 address; an address no device is known
        // by, by itself
        assert_eq!(
            busiest,
            json!({ "rows": [
                { "key": "192.168.1.20", "name": "work-laptop", "mac": "00:00:5e:00:53:01",
                  "addresses": ["192.168.1.20", "fd12:3456:789a:1::20"],
                  "count": 348, "over": 0, "blocked": 12 },
                { "key": "192.168.1.21", "name": null, "mac": "02:00:00:00:00:02",
                  "addresses": ["192.168.1.21", "fd12:3456:789a:1::b2"],
                  "count": 16, "over": 0, "blocked": 1 },
                { "key": "fd12:3456:789a:1::dead", "name": null, "mac": null,
                  "addresses": ["fd12:3456:789a:1::dead"],
                  "count": 3, "over": 0, "blocked": 0 },
            ] })
        );
        let devices: Vec<&str> = last["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["device"].as_str().unwrap())
            .collect();
        assert_eq!(
            devices,
            ["fd12:3456:789a:1::dead", "192.168.1.21", "work-laptop"]
        );
    }

    #[tokio::test]
    async fn a_check_is_made_as_the_person_or_device_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = plugin(
            &dir,
            &[(
                "milkflint",
                "config person 'devctl_kid1'\n\toption safesearch '1'\n\
                 \tlist device '02:00:00:00:00:08'\n\tlist device '02:00:00:00:00:02'\n\
                 config person 'devctl_kid2'\n\tlist device '02:00:00:00:00:07'\n\
                 \toption safesearch '1'\n",
            )],
        );
        p.neighbours = household;
        let explained = Response::Explained(mfdns_ctl::Explained {
            apps: 0,
            verdict: mfdns_ctl::Verdict::Rewritten,
            cause: mfdns_ctl::Cause::None,
            lists: vec![],
            labels: 0,
            action: mfdns_ctl::Action::Forward,
            instead: b"forcesafesearch.google.com".to_vec(),
        });
        let cases = [
            (None, Whom::Everyone),
            (Some(""), Whom::Everyone),
            // a person by the address of the first of their devices seen, for
            // what its network has as well
            (Some("devctl_kid1"), Whom::Address(octets("192.168.1.21"))),
            (Some("net_guest"), Whom::Profile(policies::tag("net_guest"))),
            (
                Some("02:00:00:00:00:02"),
                Whom::Address(octets("192.168.1.21")),
            ),
            // none seen: by their choice alone
            (
                Some("devctl_kid2"),
                Whom::Profile(policies::tag("devctl_kid2")),
            ),
            (
                Some("02:00:00:00:00:07"),
                Whom::Profile(policies::tag("devctl_kid2")),
            ),
            // one in no group
            (
                Some("00:00:5E:00:53:01"),
                Whom::Address(octets("192.168.1.20")),
            ),
            // and one not seen, as everyone else
            (Some("02:00:00:00:00:09"), Whom::Everyone),
        ];
        let asked = |whom| Request::Explain {
            name: b"www.google.com".to_vec(),
            kind: 1,
            whom,
        };
        let task = front(
            &p.env.root,
            cases
                .iter()
                .map(|(_, whom)| (asked(*whom), Some(explained.clone())))
                .collect(),
        );
        for (who, _) in cases {
            let answer = p
                .check(CheckArgs {
                    name: Some("www.google.com".to_owned()),
                    kind: None,
                    who: who.map(str::to_owned),
                })
                .await;
            assert_eq!(answer["verdict"], "rewritten", "{who:?}");
            assert_eq!(answer["instead"], "forcesafesearch.google.com");
        }
        task.await.unwrap();
    }

    #[tokio::test]
    async fn a_lookup_decided_by_a_persons_choice_says_whose() {
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(
            &dir,
            &[(
                "milkflint",
                "config person 'devctl_kid1'\n\toption safesearch '1'\n\
                 \tlist device '02:00:00:00:00:02'\n",
            )],
        );
        let row = |profile| mfdns_ctl::Row {
            at_secs: 600,
            device: [0; 16],
            name: b"www.google.com".to_vec(),
            kind: 1,
            outcome: mfdns_ctl::Outcome::Rewritten,
            lists: 0,
            took_micros: 0,
            profile,
        };
        // oldest first: one of no one's, one of a person since removed
        let rows = vec![row(0), row(7), row(policies::tag("devctl_kid1"))];
        let recent = Response::Recent {
            rows,
            more: mfdns_ctl::Flag::Off,
        };
        let task = front(
            &p.env.root,
            vec![
                (Request::Recent { skip: 0 }, Some(recent)),
                (Request::Ping, None),
            ],
        );
        let answer = p
            .recent(RecentArgs {
                newest: Some(i64::try_from(mfdns_stats::RECENT).unwrap()),
            })
            .await;
        task.abort();
        let groups: Vec<Option<&str>> = answer["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r.get("group").and_then(Value::as_str))
            .collect();
        assert_eq!(groups, [Some("devctl_kid1"), None, None]);
        assert_eq!(answer["rows"][0]["outcome"], "rewritten");
    }

    /// The next request on a connection to a pretend front.
    pub(in crate::dnsfilter) async fn request(stream: &mut UnixStream) -> Request {
        let mut prefix = [0_u8; mfdns_ctl::PREFIX_LEN];
        let _: usize = stream.read_exact(&mut prefix).await.unwrap();
        let mut body = vec![0_u8; mfdns_ctl::frame_len(prefix).unwrap()];
        let _: usize = stream.read_exact(&mut body).await.unwrap();
        Request::decode(&body).unwrap()
    }

    /// What a front with this index in use answers a ping.
    pub(in crate::dnsfilter) fn status(index: u64) -> Response {
        Response::Status(mfdns_ctl::Status {
            uptime_secs: 652,
            index: Some(index),
            entries: 1000,
            lists: 1,
            asked: 20,
            blocked: 5,
            paused_secs: 7,
            in_flight: 0,
            quarantined: Some(0xcd),
            dropped: mfdns_ctl::Dropped::default(),
        })
    }

    /// A front at the plugin's control socket that answers each of
    /// `answers` in turn: the request it must be, and its answer, or none
    /// (the connection closed, as a front that doesn't read it does).
    fn front(
        root: &Root,
        answers: Vec<(Request, Option<Response>)>,
    ) -> tokio::task::JoinHandle<()> {
        std::fs::create_dir_all(root.path(FRONT_DIR)).unwrap();
        let listener = tokio::net::UnixListener::bind(root.path(model::CONTROL)).unwrap();
        tokio::spawn(async move {
            for (asked, answer) in answers {
                let (mut stream, _) = listener.accept().await.unwrap();
                assert_eq!(request(&mut stream).await, asked);
                if let Some(answer) = answer {
                    stream.write_all(&answer.encode()).await.unwrap();
                }
            }
        })
    }

    #[tokio::test]
    async fn the_hours_and_the_five_minutes_of_the_day() {
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(&dir, &[]);
        let hours = Response::Hours {
            now_secs: 650,
            hours: vec![mfdns_ctl::Hour {
                number: 0,
                asked: 3,
                blocked: 1,
                forwarded: 2,
                failed: 0,
                took: [0; mfdns_ctl::TOOK_BUCKETS],
                by_list: vec![],
            }],
        };
        let counted = |asked, blocked| mfdns_ctl::FiveMinutes { asked, blocked };
        let five = Response::FiveMinutes {
            now_secs: 651,
            secs: 300,
            first: 0,
            counts: vec![counted(2, 1), counted(1, 0), counted(0, 0)],
        };
        let task = front(
            &p.env.root,
            vec![
                (Request::Hours, Some(hours.clone())),
                (Request::FiveMinutes, Some(five)),
            ],
        );
        let answer = p.hours().await;
        task.await.unwrap();
        assert_eq!(
            (answer["now"].as_u64(), answer["hours"][0]["asked"].as_u64()),
            (Some(650), Some(3))
        );
        assert_eq!(
            answer["five_minutes"],
            json!({ "now": 651, "secs": 300, "slots": [
                { "number": 0, "asked": 2, "blocked": 1 },
                { "number": 1, "asked": 1, "blocked": 0 },
                { "number": 2, "asked": 0, "blocked": 0 },
            ] })
        );
        // a front that gives the hours but not the five minutes: the hours,
        // as they were, and nothing of the five minutes
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(&dir, &[]);
        let task = front(
            &p.env.root,
            vec![(Request::Hours, Some(hours)), (Request::FiveMinutes, None)],
        );
        let answer = p.hours().await;
        task.await.unwrap();
        assert_eq!(answer["hours"].as_array().map(Vec::len), Some(1));
        assert!(answer.get("five_minutes").is_none(), "{answer}");
    }

    /// A front knows a list and an app by its place only: the page gets
    /// their names, and a place that has none leaves the rest as it is.
    #[tokio::test]
    async fn what_was_blocked_comes_with_the_names_of_the_lists_and_apps() {
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(&dir, &[]);
        put(
            &p,
            model::UPDATE_STATE,
            r#"{"index_lists":["ads","trackers"]}"#,
        );
        put(
            &p,
            crate::apps::CATALOG_PATH,
            r#"{"apps":[
                {"id":"clips","name":"Clips","category":"video","domains":["clips.example"]},
                {"id":"chat","name":"Chat","category":"social","domains":["chat.example"]}
            ]}"#,
        );
        let hours = Response::Hours {
            now_secs: 650,
            hours: vec![mfdns_ctl::Hour {
                number: 0,
                asked: 9,
                blocked: 6,
                forwarded: 3,
                failed: 0,
                took: [0; mfdns_ctl::TOOK_BUCKETS],
                by_list: vec![(1, 4), (0, 1), (7, 1)],
            }],
        };
        let row = |outcome, lists| mfdns_ctl::Row {
            at_secs: 600,
            device: [0; 16],
            name: b"www.example.com".to_vec(),
            kind: 1,
            outcome,
            lists,
            took_micros: 0,
            profile: 0,
        };
        // oldest first: both lists and a place without one, then an app
        let recent = Response::Recent {
            rows: vec![
                row(mfdns_ctl::Outcome::Blocked, 0b1000_0011),
                row(mfdns_ctl::Outcome::App, 0b10),
            ],
            more: mfdns_ctl::Flag::Off,
        };
        let task = front(
            &p.env.root,
            vec![
                (Request::Hours, Some(hours)),
                (Request::FiveMinutes, None),
                (Request::Recent { skip: 0 }, Some(recent)),
                (Request::Ping, Some(status(0xab))),
            ],
        );
        let day = p.hours().await;
        let last = p
            .recent(RecentArgs {
                newest: Some(i64::try_from(mfdns_stats::RECENT).unwrap()),
            })
            .await;
        task.await.unwrap();
        assert_eq!(
            day["hours"][0]["by_list"],
            json!([
                { "list": "trackers", "count": 4 },
                { "list": "ads", "count": 1 },
                { "list": null, "count": 1 },
            ])
        );
        let (app, blocked) = (&last["rows"][0], &last["rows"][1]);
        assert_eq!(app["outcome"], "app");
        assert_eq!(
            (&app["lists"], &app["apps"]),
            (&json!([]), &json!(["chat"]))
        );
        assert_eq!(blocked["lists"], json!(["ads", "trackers"]));
        assert!(blocked.get("apps").is_none(), "{blocked}");
    }

    #[test]
    fn a_round_under_way_is_reported_while_its_pid_is_the_update_tool() {
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(&dir, &[]);
        let write = |path: &str, text: &str| put(&p, path, text);
        // no round
        assert_eq!(p.updating(), Value::Null);
        write(
            model::UPDATE_PROGRESS,
            r#"{"pid":4242,"since":1765300000,"why":"now","stage":"fetching","fetched":3,"lists":9}"#,
        );
        // the round's process is still the update tool: reported, without its pid
        write(
            "/proc/4242/cmdline",
            "/usr/libexec/milkflint/dnsfilter\0update\0now\0",
        );
        assert_eq!(
            p.updating(),
            json!({ "since": 1_765_300_000, "why": "now", "stage": "fetching", "fetched": 3, "lists": 9 })
        );
        // the pid now another program's: a round killed, its file left
        write("/proc/4242/cmdline", "/usr/sbin/dnsmasq\0-k\0");
        assert_eq!(p.updating(), Value::Null);
        // the pid gone
        std::fs::remove_dir_all(p.env.root.path("/proc/4242")).unwrap();
        assert_eq!(p.updating(), Value::Null);
        // a file that is no progress
        write(model::UPDATE_PROGRESS, "not json");
        assert_eq!(p.updating(), Value::Null);
    }

    #[test]
    fn the_memory_in_use_the_index_counted_once() {
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(&dir, &[]);
        let write = |path: &str, text: &str| put(&p, path, text);
        let status = |anon: u32, file: u32| {
            format!(
                "Name:\tx\nVmRSS:\t9184 kB\nRssAnon:\t{anon} kB\nRssFile:\t{file} kB\nRssShmem:\t8192 kB\n"
            )
        };
        // procd's front is the jail (812); the front its child (813)
        write("/proc/812/comm", "ujail\n");
        write("/proc/812/stat", "812 (ujail) S 1 812 812 0 -1\n");
        write("/proc/813/comm", "milkflint-dns\n");
        write("/proc/813/stat", "813 (milkflint-dns) S 812 813 812 0 -1\n");
        write("/proc/813/status", &status(412, 580));
        write("/proc/900/status", &status(2100, 1500));
        write("/proc/meminfo", "MemTotal: 1 kB\n");
        // the index, the one before it, and the control socket's place (not a file)
        write(model::INDEX, &"x".repeat(10 * 1024));
        write(model::INDEX_PREVIOUS, &"x".repeat(3000));
        std::fs::create_dir_all(p.env.root.path(model::CONTROL)).unwrap();
        let procd = |front: bool| {
            json!({ "milkflint-dnsfilter": { "instances": {
                "front": { "running": front, "pid": 812 },
                "monitor": { "running": true, "pid": 900 }
            } } })
        };
        assert_eq!(
            p.using(Some(&procd(true))),
            json!({ "index_kb": 10, "kept_kb": 3, "programs_kb": 412 + 580 + 2100 + 1500 })
        );
        std::fs::remove_file(p.env.root.path(model::INDEX_PREVIOUS)).unwrap();
        assert_eq!(p.using(Some(&procd(true)))["kept_kb"], 0);
        // the front, once found, is not looked for again while it is the
        // jail's child; one that is gone is looked for again
        assert_eq!(*p.front.lock().unwrap(), Some((812, 813)));
        std::fs::remove_dir_all(p.env.root.path("/proc/813")).unwrap();
        write("/proc/820/comm", "milkflint-dns\n");
        write("/proc/820/stat", "820 (milkflint-dns) S 812 820 812 0 -1\n");
        write("/proc/820/status", &status(412, 580));
        assert_eq!(p.using(Some(&procd(true)))["index_kb"], 10);
        assert_eq!(*p.front.lock().unwrap(), Some((812, 820)));
        // the front not running, or procd not answering: nothing to say
        assert_eq!(p.using(Some(&procd(false))), Value::Null);
        assert_eq!(p.using(None), Value::Null);
    }

    /// The front as its jail runs it, and the monitor, as procd lists them.
    fn procd_with_the_front(root: &Root) -> Object {
        for (path, text) in [
            ("/proc/812/comm", "milkflint-dns\n"),
            ("/proc/812/status", "RssAnon:\t400 kB\nRssFile:\t600 kB\n"),
            ("/proc/900/status", "RssAnon:\t20 kB\nRssFile:\t4 kB\n"),
        ] {
            write(root, path, text);
        }
        Object::new("service").method("list", ANY, |_: Call, _: Value| async move {
            Ok::<_, HandlerError>(json!({ "milkflint-dnsfilter": { "instances": {
                "front": { "running": true, "pid": 812 },
                "monitor": { "running": true, "pid": 900 },
            } } }))
        })
    }

    const ANY: &milkflint_ubus::Policy = &[("name", milkflint_ubus::ArgType::String)];

    #[tokio::test]
    async fn the_status_of_a_filter_never_turned_on() {
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(&dir, &[]);
        std::fs::remove_file(p.env.root.path(model::PROGRAM)).unwrap();
        let (_u, _s, bus) = served(Vec::new()).await;
        assert_eq!(
            p.status(&bus).await,
            json!({
                "installed": false, "enabled": false, "mode": "block", "fallback": "open",
                "state": null, "front": null, "update": null, "updating": null,
                "adguardhome": false, "access_point": false, "unapplied": [],
                "memory": {
                    "lists": 0, "unknown": 0, "needed_kb": 4096,
                    "available_kb": 0, "reserve_kb": 24_576, "ok": false,
                },
                "using": null,
            })
        );
    }

    #[tokio::test]
    async fn the_status_of_a_filter_at_work() {
        let dir = tempfile::tempdir().unwrap();
        let lists = "config dnsfilter_list 'came'\n\toption enabled '1'\n\tlist url 'https://a.example/l'\n\
                     config dnsfilter_list 'new'\n\toption enabled '1'\n\tlist url 'https://b.example/l'\n\
                     config mode 'mode'\n\toption mode 'ap'\n";
        let on = "config dnsfilter 'dnsfilter'\n\toption enabled '1'\n\toption mode 'log'\n\toption fallback 'closed'\n";
        let p = plugin(
            &dir,
            &[
                ("milkflint", &format!("{on}{lists}")),
                (
                    "adguardhome",
                    "config adguardhome 'config'\n\toption enabled '1'\n",
                ),
            ],
        );
        put(&p, model::STATE, r#"{"redirect":true}"#);
        let mut history = model::History::default();
        history
            .lists
            .entry("came".to_owned())
            .or_default()
            .last_good = Some(1000);
        let update = json!({ "result": "swapped", "history": history, "sources": { "a": "1" } });
        put(&p, model::UPDATE_STATE, update.to_string());
        put(
            &p,
            "/proc/meminfo",
            "MemTotal: 1000000 kB\nMemAvailable: 900000 kB\n",
        );
        put(&p, model::INDEX, "x".repeat(2048));
        let (_u, _s, bus) = served(vec![procd_with_the_front(&p.env.root)]).await;
        let task = front(&p.env.root, vec![(Request::Ping, Some(status(0xab)))]);
        let answer = p.status(&bus).await;
        task.await.unwrap();
        assert_eq!(
            answer,
            json!({
                "installed": true, "enabled": true, "mode": "log", "fallback": "closed",
                "state": { "redirect": true },
                "front": {
                    "uptime": 652, "index": "00000000000000ab", "entries": 1000, "lists": 1,
                    "asked": 20, "blocked": 5, "paused": 7, "quarantined": "00000000000000cd",
                },
                // the page has no use for each list's history
                "update": { "result": "swapped" },
                "updating": null, "adguardhome": true, "access_point": true, "unapplied": [],
                // 4 MB, 1,000 rules and a guess of 100,000, 17 octets each
                "memory": {
                    "lists": 2, "unknown": 1, "needed_kb": 5773,
                    "available_kb": 900_000, "reserve_kb": 100_000, "ok": true,
                },
                "using": { "index_kb": 2, "kept_kb": 0, "programs_kb": 1024 },
            })
        );
    }

    #[tokio::test]
    async fn turned_off_it_stops_and_its_schedule_goes() {
        let dir = tempfile::tempdir().unwrap();
        let runner = FakeRunner::new().answer("/sbin/uci batch", Output::ok(""));
        let p = plugin_with(&dir, &[("milkflint", ON)], runner);
        p.env.sync_schedule(true).await;
        assert!(
            p.env
                .root
                .read_or_empty(crate::crontab::CRONTAB)
                .contains("update")
        );
        let before = ran(&p).len();
        let off = OnArgs::default();
        assert_eq!(p.enable(off).await, json!({ "ok": true }));
        assert_eq!(p.env.root.read_or_empty(crate::crontab::CRONTAB), "");
        let ran = ran(&p);
        assert_eq!(
            ran.get(before..before + 3).unwrap(),
            [
                "/sbin/uci batch",
                "/etc/init.d/milkflint-dnsfilter stop",
                "/etc/init.d/milkflint-dnsfilter disable",
            ]
        );
    }

    #[tokio::test]
    async fn an_update_asked_for_runs_on_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(&dir, &[("milkflint", ON)]);
        assert_eq!(p.update(), json!({ "ok": true }));
        assert_eq!(ran(&p), ["/usr/libexec/milkflint/dnsfilter update now"]);
        let none = FakeRunner::new().fail_start(std::io::ErrorKind::NotFound);
        let p = plugin_with(&dir, &[("milkflint", ON)], none);
        assert_eq!(p.update(), refused("not_started"));
    }

    #[tokio::test]
    async fn a_pause_and_forgetting_are_the_fronts_to_say() {
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(&dir, &[]);
        let pause = || PauseArgs { seconds: Some(600) };
        // no front there
        assert_eq!(p.pause(pause()).await, refused("not_running"));
        assert_eq!(p.clear().await, refused("not_running"));
        let task = front(
            &p.env.root,
            vec![
                (Request::Pause { seconds: 600 }, Some(Response::Done)),
                (Request::Clear, Some(Response::Done)),
                (
                    Request::Clear,
                    Some(Response::Refused(mfdns_ctl::Refusal::NotAnIndex)),
                ),
            ],
        );
        assert_eq!(p.pause(pause()).await, json!({ "ok": true }));
        assert_eq!(p.clear().await, json!({ "ok": true }));
        assert_eq!(p.clear().await, refused("not_running"));
        task.await.unwrap();
    }

    #[tokio::test]
    async fn a_name_counted_in_both_halves_of_the_day_is_one_row() {
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(&dir, &[]);
        let entry = |key: &str, count, over| mfdns_ctl::TopEntry {
            key: key.as_bytes().to_vec(),
            count,
            over,
            extra: 0,
        };
        let top = vec![
            entry("a.example", 3, 1),
            entry("b.example", 5, 0),
            entry("a.example", 4, 1),
        ];
        let asked = |list: &str| TopArgs {
            list: Some(list.to_owned()),
        };
        assert_eq!(p.top(asked("blocked")).await, refused("not_running"));
        let task = front(
            &p.env.root,
            vec![
                (
                    Request::Top(mfdns_ctl::TopList::BlockedNames),
                    Some(Response::Top(top)),
                ),
                (
                    Request::Top(mfdns_ctl::TopList::AllowedNames),
                    Some(Response::Top(vec![])),
                ),
            ],
        );
        assert_eq!(
            p.top(asked("blocked")).await,
            json!({ "rows": [
                { "key": "a.example", "name": null, "count": 7, "over": 2, "blocked": 0 },
                { "key": "b.example", "name": null, "count": 5, "over": 0, "blocked": 0 },
            ] })
        );
        assert_eq!(p.top(asked("allowed")).await, json!({ "rows": [] }));
        task.await.unwrap();
    }

    /// The front forgets its lookups while they are read: what was read
    /// already is the answer.
    #[tokio::test]
    async fn lookups_forgotten_while_they_are_read_end_the_reading() {
        let pages = std::sync::Mutex::new(Vec::new());
        let read = |answers: Vec<Vec<u32>>| {
            *pages.lock().unwrap() = answers;
            newest(2, 4, |_| {
                let next = pages.lock().unwrap().pop().unwrap_or_default();
                async move { Some((next, true)) }
            })
        };
        // at the end, looking for more; then for the rows before it
        assert_eq!(read(vec![vec![], vec![7, 8]]).await, Some((vec![8, 7], 4)));
        assert_eq!(
            read(vec![vec![], vec![], vec![7]]).await,
            Some((vec![7], 3))
        );
    }

    /// The builder's report on the one list it was given to try.
    const TRIED: [&str; 3] = [
        "list name=mine source=1 lines=4 rules=2 exceptions=1 disabled=0 protected=0 over-limit=0 not-taken=1",
        "skipped name=mine reason=regex count=1",
        "index file=--dry-run bytes=0 lists=1 rules=2 entries=3 peak=100 checksum=none",
    ];

    fn mine() -> ImportArgs {
        ImportArgs {
            id: Some("mine".to_owned()),
            ..ImportArgs::default()
        }
    }

    /// Tries `args` with a builder that prints `report`: the answer, the
    /// job it was given, and the pasted text as it could read it then.
    async fn tried(args: ImportArgs, report: &[&str]) -> (Value, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        write(
            &root,
            "/proc/meminfo",
            "MemTotal: 1000000 kB\nMemAvailable: 900000 kB\n",
        );
        let given = Arc::new(std::sync::Mutex::new((String::new(), String::new())));
        let (at, held) = (root.clone(), Arc::clone(&given));
        let runner = Doing::new(FakeRunner::new().stream("/bin/sh", report)).on(
            "/bin/sh",
            move |_: &Cmd| {
                *held.lock().unwrap() = (
                    at.read_or_empty("/var/run/mfdns-job/trial"),
                    at.read_or_empty(TRIAL_TEXT),
                );
            },
        );
        let p = Plugin::new(Env(Host::new(root, runner, SystemClock)));
        let answer = p.import(args).await;
        assert!(!p.env.root.exists(TRIAL_TEXT), "nothing of it is left");
        let (job, text) = given.lock().unwrap().clone();
        (answer, job, text)
    }

    #[tokio::test]
    async fn a_list_is_tried_before_it_is_kept() {
        // by its address, as an allowlist
        let by_url = ImportArgs {
            url: Some("https://x.example/l.txt".to_owned()),
            role: Some("allow".to_owned()),
            plain: Some("subtree".to_owned()),
            tlds: Some(true),
            ..mine()
        };
        let (answer, job, text) = tried(by_url, &TRIED).await;
        assert_eq!(
            (&answer["ok"], &answer["result"], &answer["failed"]),
            (
                &json!(true),
                // its exceptions are rules of it too
                &json!({ "lines": 4, "rules": 3, "not_understood": 1 }),
                &Value::Null
            )
        );
        assert_eq!(
            answer["skipped"],
            json!([{ "reason": "regex", "count": 1 }])
        );
        assert!(answer["memory_kb"].as_i64().unwrap() > 4096);
        assert!(job.contains("https://x.example/l.txt"), "{job}");
        assert_eq!(text, "");
        // pasted: the builder reads it from a file, which goes again
        let pasted = || ImportArgs {
            text: Some("ads.example.com\n".to_owned()),
            ..mine()
        };
        let (answer, job, text) = tried(pasted(), &TRIED).await;
        assert_eq!(answer["ok"], true);
        assert!(job.contains(TRIAL_TEXT), "{job}");
        assert_eq!(text, "ads.example.com\n");
        // it didn't come: why
        let failed = [
            "list name=mine failed=network",
            "index file=--dry-run bytes=0 lists=0 rules=0 entries=0 peak=100 checksum=none",
        ];
        let (answer, _, _) = tried(pasted(), &failed).await;
        assert_eq!(
            (&answer["result"], &answer["failed"]),
            (&Value::Null, &json!("network"))
        );
        // the builder was stopped halfway
        let (answer, _, _) = tried(pasted(), &TRIED[..1]).await;
        assert_eq!(answer, refused("failed"));
    }

    /// A trial takes as long as its list does to come, up to minutes. It
    /// changes nothing, so what does isn't held up by it.
    #[tokio::test]
    async fn the_filter_is_turned_off_while_a_list_is_tried() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let meminfo = "MemTotal: 1000000 kB\nMemAvailable: 900000 kB\n";
        write(&root, "/proc/meminfo", meminfo);
        write(
            &root,
            "/etc/config/milkflint",
            "config dnsfilter 'dnsfilter'\n\toption enabled '1'\n",
        );
        let runner = Doing::new(FakeRunner::new()).saving(&root).quiet("/bin/sh");
        let p = Plugin::new(Env(Host::new(root, runner, SystemClock)));
        let trial = || ImportArgs {
            text: Some("ads.example.com\n".to_owned()),
            ..mine()
        };
        let off = async {
            crate::tests::until(|| p.env.root.exists("/var/run/mfdns-job/trial")).await;
            let off = p.enable(OnArgs::default());
            let within = tokio::time::timeout(Duration::from_secs(5), off);
            assert_eq!(within.await.unwrap(), json!({ "ok": true }));
        };
        tokio::select! {
            answer = p.import(trial()) => panic!("{answer}"),
            () = off => {}
        }
        assert!(!model::enabled(p.env.uci("milkflint").as_ref()));
    }

    #[tokio::test]
    async fn a_pasted_list_that_cannot_be_written_or_read_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(&dir, &[]);
        let pasted = |text: String| ImportArgs {
            text: Some(text),
            ..mine()
        };
        assert_eq!(p.import(pasted("a\0b".to_owned())).await, refused("text"));
        assert_eq!(
            p.import(pasted("a".repeat(model::IMPORT_TEXT_MAX + 1)))
                .await,
            refused("text")
        );
        let mut plain = pasted("a.example\n".to_owned());
        plain.plain = Some("regex".to_owned());
        assert_eq!(p.import(plain).await, refused("plain"));
        // a full flash, tried and kept
        full_flash(&p.env.root, TRIAL_TEXT);
        full_flash(&p.env.root, "/etc/milkflint/dnsfilter/lists/mine.new");
        let text = || pasted("a.example\n".to_owned());
        assert_eq!(p.import(text()).await, refused("not_saved"));
        let kept = ImportArgs {
            save: Some(true),
            ..text()
        };
        assert_eq!(p.import(kept).await, refused("not_saved"));
        assert!(!ran(&p).iter().any(|c| c.contains("uci")), "{:?}", ran(&p));
    }

    /// A new list has no address or text to take away first: `uci` calls
    /// that an error, but the list is saved. Nor has one that was a text an
    /// address, or the other way round.
    #[tokio::test]
    async fn a_new_list_is_kept_as_uci_saves_it() {
        const TEXT: &str = "/etc/milkflint/dnsfilter/lists/mine";
        let address = "https://x.example/l.txt";
        for text_first in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let root = Root::at(dir.path());
            write(&root, "/etc/config/milkflint", ON);
            let programs = Doing::new(FakeRunner::new()).saving(&root);
            let p = Plugin::new(Env(Host::new(root.clone(), programs, SystemClock)));
            for text in [text_first, !text_first, !text_first, text_first] {
                let args = ImportArgs {
                    url: (!text).then(|| address.to_owned()),
                    text: text.then(|| "a.example\n".to_owned()),
                    save: Some(true),
                    ..mine()
                };
                assert_eq!(p.import(args).await, json!({ "ok": true, "id": "mine" }));
                let saved = kept_list(&root);
                let its = |o: &str| values(saved.get(o));
                let (addresses, file) = if text { ("", TEXT) } else { (address, "") };
                assert_eq!(its("url").concat(), addresses);
                assert_eq!(its("file").concat(), file);
                assert_eq!(root.exists(TEXT), text, "its text");
            }
            let id = Some("mine".to_owned());
            assert_eq!(p.remove(RemoveArgs { id }).await, json!({ "ok": true }));
        }
    }

    /// The list `mine` as the settings have it.
    fn kept_list(root: &Root) -> milkflint_sys::uci::Section {
        let saved = milkflint_sys::uci::load(root, "milkflint").unwrap();
        saved.section("mine").unwrap().clone()
    }

    #[tokio::test]
    async fn a_list_kept_and_removed_with_its_text() {
        const TEXT: &str = "/etc/milkflint/dnsfilter/lists/mine";
        let batches = || {
            let saves = FakeRunner::new();
            (0..3).fold(saves, |r, _| r.answer("/sbin/uci batch", Output::ok("")))
        };
        let dir = tempfile::tempdir().unwrap();
        let own = "config dnsfilter_list 'mine'\n\toption id 'mine'\n\toption enabled '1'\n";
        let p = plugin_with(&dir, &[("milkflint", own)], batches());
        let keep = |url: Option<&str>, text: Option<&str>| ImportArgs {
            url: url.map(str::to_owned),
            text: text.map(str::to_owned),
            role: Some("allow".to_owned()),
            plain: Some("subtree".to_owned()),
            tlds: Some(true),
            save: Some(true),
            ..mine()
        };
        let saved = json!({ "ok": true, "id": "mine" });
        assert_eq!(p.import(keep(None, Some("a.example\n"))).await, saved);
        assert_eq!(p.env.root.read_or_empty(TEXT), "a.example\n");
        // by its address now: the text it was is no longer its
        let url = Some("https://x.example/l.txt");
        assert_eq!(p.import(keep(url, None)).await, saved);
        assert!(!p.env.root.exists(TEXT));
        write(&p.env.root, TEXT, "a.example\n");
        let id = Some("mine".to_owned());
        assert_eq!(p.remove(RemoveArgs { id }).await, json!({ "ok": true }));
        assert!(!p.env.root.exists(TEXT));
        let ran: Vec<Cmd> = p.env.runner.seen();
        let lines: Vec<String> = ran.iter().map(Cmd::display).collect();
        let reload = "/etc/init.d/milkflint-dnsfilter reload";
        assert_eq!(
            lines,
            [
                "/sbin/uci batch",
                reload,
                "/sbin/uci batch",
                reload,
                "/sbin/uci batch",
                reload
            ]
        );
        let batch = |n: usize| ran[n].stdin_text();
        for line in [
            "set milkflint.mine=dnsfilter_list",
            "set milkflint.mine.role='allow'",
            "set milkflint.mine.plain='subtree'",
            "set milkflint.mine.tlds='1'",
            "set milkflint.mine.file='/etc/milkflint/dnsfilter/lists/mine'",
        ] {
            assert!(batch(0).contains(line), "{line} in {}", batch(0));
        }
        assert!(batch(2).contains("add_list milkflint.mine.url='https://x.example/l.txt'"));
        assert!(!batch(2).contains("set milkflint.mine.file"));
        assert_eq!(batch(4), "delete milkflint.mine\ncommit milkflint\n");
        let bad = RemoveArgs {
            id: Some("../mine".to_owned()),
        };
        assert_eq!(p.remove(bad).await, refused("id"));
    }

    /// Every method of the page's, as it calls them.
    #[tokio::test]
    async fn the_methods_on_the_bus() {
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(&dir, &[]);
        let (_u, _s, client) = served(objects_with(Env(p.env.0.clone()))).await;
        for (method, args, answer) in [
            ("enable", json!({ "on": true }), refused("not_saved")),
            ("update", json!({}), refused("off")),
            ("pause", json!({ "seconds": 60 }), refused("not_running")),
            ("check", json!({ "name": "a b" }), refused("name")),
            ("hours", json!({}), refused("not_running")),
            ("top", json!({ "list": "x" }), refused("list")),
            ("recent", json!({ "newest": 0 }), refused("newest")),
            ("clear", json!({}), refused("not_running")),
            ("catalog", json!({}), json!({ "lists": [], "own": [] })),
            (
                "rules_set",
                json!({ "text": "||ads.example^\n" }),
                json!({ "ok": true, "check": { "rules": 1, "lines": 1, "problems": [] } }),
            ),
            (
                "allow",
                json!({ "name": "shop.example" }),
                json!({ "ok": true, "check": { "rules": 2, "lines": 2, "problems": [] } }),
            ),
            (
                "rules",
                json!({}),
                json!({
                    "text": "||ads.example^\n@@||shop.example^\n",
                    "check": { "rules": 2, "lines": 2, "problems": [] },
                }),
            ),
            ("import", json!({ "id": "mine" }), refused("source")),
            ("remove", json!({ "id": "mine" }), refused("id")),
        ] {
            let got: Value = client
                .call("milkflint.dnsfilter", method, &args)
                .await
                .unwrap();
            assert_eq!(got, answer, "{method}");
        }
        let answer: Value = client
            .call("milkflint.dnsfilter", "status", &json!({}))
            .await
            .unwrap();
        assert_eq!(answer["installed"], true);
    }
}
