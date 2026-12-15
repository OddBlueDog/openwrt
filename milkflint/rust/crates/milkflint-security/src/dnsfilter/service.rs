//! What the DNS filter's tools and monitor do to the system: its files,
//! the front's settings, the schedule in root's crontab, and the control
//! socket.

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use mfdns_ctl::{Request, Response};
use milkflint_sys::uci::{Batch, Package, Uci};
use milkflint_sys::vpn::{Configs, forwarders};
use milkflint_sys::{Clock, Cmd, Root, Runner, SystemClock, SystemRunner, netlink};
use milkflint_ubus::{Bus, Call, HandlerError, NO_ARGS, Object};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::UnixStream;

use super::devices::{self, Devices};
use super::model::{
    self, BUILD_DIR, BUILD_USER, CRON, FRONT_DIR, FRONT_USER, JOB_DIR, SETTINGS, SETTINGS_DIR,
    TunnelPort,
};
use super::wire::{
    ALLOW_POLICY, AllowArgs, CHECK_POLICY, CheckArgs, IMPORT_POLICY, ImportArgs, ON_POLICY, OnArgs,
    PAUSE_POLICY, PauseArgs, RECENT_POLICY, REMOVE_POLICY, RULES_POLICY, RecentArgs, RemoveArgs,
    RulesArgs, TOP_POLICY, TopArgs,
};

/// How long a slow method (a restart, a list fetched and built) may take.
const SLOW: Duration = Duration::from_secs(120);

/// The front's program name, as `/proc/<pid>/comm` has it.
const FRONT_COMM: &str = "milkflint-dns";

/// Root's crontab.
const CRONTAB: &str = "/etc/crontabs/root";
const CRON_INIT: &str = "/etc/init.d/cron";

/// Where the filter's tools and monitor reach the system.
#[derive(Debug)]
pub struct Env<R: Runner = SystemRunner> {
    pub root: Root,
    pub runner: Arc<R>,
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
    /// Seconds since 1970.
    pub fn now(&self) -> i64 {
        i64::try_from(self.clock.unix_secs()).unwrap_or(i64::MAX)
    }

    /// A UCI package.
    pub fn uci(&self, package: &str) -> Option<Package> {
        Uci::new(self.root.clone()).load(package).ok().flatten()
    }

    /// Runs `cmd`: its exit code, `None` if it could not run or a signal
    /// ended it.
    pub async fn run(&self, cmd: Cmd) -> Option<i32> {
        self.runner.run(cmd).await.ok().and_then(|out| out.code)
    }

    /// A line in the system log, as `logger -t dnsfilter` writes it:
    /// counts and states, never a name, an address or a list's address.
    pub async fn log(&self, line: &str) {
        let cmd = Cmd::new("/usr/bin/logger")
            .args(["-t", "dnsfilter", line])
            .timeout(Duration::from_secs(10));
        drop(self.runner.run(cmd).await);
    }

    /// Makes `dir` (and those above it).
    pub fn mkdir(&self, dir: &str) {
        drop(std::fs::create_dir_all(self.root.path(dir)));
    }

    /// Gives `path` to `owner` (`user:group`): a link itself, never what
    /// it points to.
    pub async fn chown(&self, owner: &str, path: &str) -> bool {
        let path = self.root.path(path);
        let cmd = Cmd::new("/bin/chown")
            .arg("-h")
            .arg(owner)
            .arg(path)
            .timeout(Duration::from_secs(10));
        self.run(cmd).await == Some(0)
    }

    /// Sets `path`'s mode.
    pub fn chmod(&self, path: &str, mode: u32) {
        use std::os::unix::fs::PermissionsExt as _;
        drop(std::fs::set_permissions(
            self.root.path(path),
            std::fs::Permissions::from_mode(mode),
        ));
    }

    /// The directories the roles work in, each its own user's alone, and
    /// the ones the front reads, root's.
    pub async fn prepare(&self) {
        for (dir, user, mode) in [
            (FRONT_DIR, FRONT_USER, 0o750),
            (BUILD_DIR, BUILD_USER, 0o700),
        ] {
            self.mkdir(dir);
            let _: bool = self.chown(&format!("{user}:{user}"), dir).await;
            self.chmod(dir, mode);
        }
        self.mkdir("/var/run/milkflint");
        self.mkdir(SETTINGS_DIR);
        self.chmod(SETTINGS_DIR, 0o755);
        // the job: root's, read by the builder's group alone
        self.mkdir(JOB_DIR);
        let _: bool = self.chown(&format!("root:{BUILD_USER}"), JOB_DIR).await;
        self.chmod(JOB_DIR, 0o750);
        self.mkdir("/etc/milkflint/dnsfilter");
    }

    /// The VPN tunnels whose DNS forwarder runs, as the VPN service
    /// chooses them (its settings and its watchers' state files), with
    /// their front ports.
    pub fn tunnels(&self) -> Vec<TunnelPort> {
        let cfg = Configs::load(&self.root);
        let running = forwarders(&cfg, |t| self.root.read(t.state_file()).ok().flatten());
        let tunnels: Vec<_> = running.into_iter().map(|(t, _)| t).collect();
        model::tunnel_ports(&tunnels)
    }

    /// Writes the front's settings from UCI, and gives their ports in a
    /// word: the monitor starts the front again when it changes, as the
    /// front opens its ports only at its start.
    pub fn write_settings(&self, tunnels: &[TunnelPort]) -> String {
        let config = model::front_config(
            self.uci("milkflint").as_ref(),
            self.uci("dhcp").as_ref(),
            self.uci("system").as_ref(),
            tunnels,
        );
        self.mkdir(SETTINGS_DIR);
        drop(self.root.write_atomic(SETTINGS, &config.encode(), 0o644));
        model::ports_word(&config)
    }

    /// The schedule's block in root's crontab, as the settings want it:
    /// none while the filter is off (`on` false: not wanted, as in an
    /// access point) or the schedule is `never`.
    pub async fn sync_schedule(&self, on: bool) {
        let milkflint = self.uci("milkflint");
        let m = milkflint.as_ref();
        let spec = (on && model::enabled(m))
            .then(|| {
                let get = |o: &str| m.and_then(|p| p.get_str("dnsfilter", o));
                let schedule = get("schedule").unwrap_or("daily");
                milkflint_sys::schedule::cron_spec(Some(schedule), get("time"), get("day"))
            })
            .flatten();
        let line = spec.map(|s| format!("{s} /usr/libexec/milkflint/dnsfilter update scheduled"));
        let old = self.root.read_or_empty(CRONTAB);
        let text = CRON.crontab(&old, line.as_deref());
        if text == old {
            return;
        }
        self.mkdir("/etc/crontabs");
        drop(self.root.write_atomic(CRONTAB, text.as_bytes(), 0o600));
        let _: Option<i32> = self.run(Cmd::new(CRON_INIT).arg("enable")).await;
        let _: Option<i32> = self.run(Cmd::new(CRON_INIT).arg("restart")).await;
    }

    /// The front's process, from its procd instance's pid: the jail's
    /// child when it runs in one, else the instance itself.
    pub fn front_process(&self, instance: u32) -> Option<u32> {
        let comm = |pid: u32| self.root.read_line(format!("/proc/{pid}/comm"));
        if comm(instance).as_deref() == Some(FRONT_COMM) {
            return Some(instance);
        }
        self.root.list("/proc").into_iter().find_map(|entry| {
            let pid: u32 = entry.parse().ok()?;
            let stat = self.root.read_line(format!("/proc/{pid}/stat"))?;
            (model::stat_parent(&stat) == Some(instance)
                && comm(pid).as_deref() == Some(FRONT_COMM))
            .then_some(pid)
        })
    }

    /// Asks the front `request` over its control socket, within
    /// `within`: `None` if it is not there or does not answer in time.
    pub async fn ask(&self, request: &Request, within: Duration) -> Option<Response> {
        let path = self.root.path(model::CONTROL);
        let exchange = async {
            let mut stream = UnixStream::connect(path).await.ok()?;
            stream.write_all(&request.encode()).await.ok()?;
            let mut prefix = [0_u8; mfdns_ctl::PREFIX_LEN];
            let _: usize = stream.read_exact(&mut prefix).await.ok()?;
            let len = mfdns_ctl::frame_len(prefix).ok()?;
            let mut body = vec![0_u8; len];
            let _: usize = stream.read_exact(&mut body).await.ok()?;
            Response::decode(&body).ok()
        };
        tokio::time::timeout(within, exchange).await.ok().flatten()
    }
}

/// The newest `n` of the last lookups, newest first, and how many the front
/// keeps, from `page`: the front's `Recent`, rows oldest first from a skip, a
/// page at a time, and whether more follow.
///
/// The front doesn't say how many it keeps. The end is looked for where it
/// is with all `full` kept, going back twice as far each time nothing is
/// there: a busy router's front keeps them all, and one page answers. Then
/// only the pages that hold the newest `n` are asked for.
async fn newest<T, F, Fut>(n: usize, full: usize, mut page: F) -> Option<(Vec<T>, usize)>
where
    F: FnMut(usize) -> Fut,
    Fut: Future<Output = Option<(Vec<T>, bool)>>,
{
    let mut from = full.saturating_sub(n);
    let mut back = n.max(1);
    // the rows from `from` to the end
    let mut tail = loop {
        let (mut rows, mut more) = page(from).await?;
        if rows.is_empty() && from > 0 {
            from = from.saturating_sub(back);
            back = back.saturating_mul(2);
            continue;
        }
        // more kept past this page: read on to the end
        while more {
            let (next, then) = page(from.saturating_add(rows.len())).await?;
            if next.is_empty() {
                break;
            }
            rows.extend(next);
            more = then;
        }
        break rows;
    };
    let end = from.saturating_add(tail.len());
    let start = end.saturating_sub(n);
    if start >= from {
        drop(tail.drain(..start.saturating_sub(from)));
    } else {
        // the newest `n` begin before `from`: the pages from `start` up to it
        let mut head: Vec<T> = Vec::new();
        while start.saturating_add(head.len()) < from {
            let (rows, _) = page(start.saturating_add(head.len())).await?;
            if rows.is_empty() {
                break;
            }
            let want = from.saturating_sub(start).saturating_sub(head.len());
            head.extend(rows.into_iter().take(want));
        }
        head.append(&mut tail);
        tail = head;
    }
    tail.reverse();
    Some((tail, end))
}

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
    /// Firmware data, scoped to this instance and its filesystem root.
    catalog: std::sync::OnceLock<(Value, Vec<model::Entry>)>,
    /// The front's process as last found, with its procd instance's pid:
    /// confirmed by two reads at the next status, rather than found again
    /// by reading every process's in /proc.
    front: std::sync::Mutex<Option<(u32, u32)>>,
    /// The kernel's neighbour table, both families (a test's own).
    neighbours: fn() -> Vec<netlink::Neighbor>,
}

/// The kernel's neighbour table, IPv4's and IPv6's.
fn neighbours() -> Vec<netlink::Neighbor> {
    let mut all = netlink::neighbors(netlink::AF_INET).unwrap_or_default();
    all.extend(netlink::neighbors(netlink::AF_INET6).unwrap_or_default());
    all
}

impl<R: Runner + 'static> Plugin<R> {
    /// The methods on `env`.
    pub fn new(env: Env<R>) -> Self {
        Self {
            env,
            changing: tokio::sync::Mutex::new(()),
            catalog: std::sync::OnceLock::new(),
            front: std::sync::Mutex::new(None),
            neighbours,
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
            .and_then(|u| u.remove("history"))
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
            "memory": {
                "lists": lists.len(), "unknown": unknown, "needed_kb": needed_kb,
                "available_kb": admission.available_kb, "reserve_kb": admission.reserve_kb,
                "ok": admission.ok,
            },
            "using": self.using(procd.as_ref()),
        })
    }

    /// `enable`: on or off; on is refused while AdGuard Home is on, in an
    /// access point, or without the filter's program.
    pub async fn enable(&self, args: OnArgs) -> Value {
        let _change = self.changing.lock().await;
        let env = &self.env;
        let on = args.on == Some(true);
        if on {
            if !env.root.exists(model::PROGRAM) {
                return refused("not_installed");
            }
            if crate::adguardhome::model::enabled(env.uci("adguardhome").as_ref()) {
                return refused("adguardhome_on");
            }
            if env
                .uci("milkflint")
                .as_ref()
                .and_then(|p| p.get_str("mode", "mode"))
                == Some("ap")
            {
                return refused("access_point");
            }
        }
        let mut b = Batch::new();
        let _ = b
            .section("milkflint", "dnsfilter", "dnsfilter")
            .set(
                "milkflint",
                "dnsfilter",
                "enabled",
                if on { "1" } else { "0" },
            )
            .commit("milkflint");
        drop(b.apply(self.env.runner.as_ref()).await);
        if on {
            let _: Option<i32> = env.run(Cmd::new(INIT).arg("enable")).await;
            let _: Option<i32> = env
                .run(
                    Cmd::new(INIT)
                        .arg("restart")
                        .timeout(Duration::from_secs(60)),
                )
                .await;
        } else {
            let _: Option<i32> = env
                .run(Cmd::new(INIT).arg("stop").timeout(Duration::from_secs(60)))
                .await;
            let _: Option<i32> = env.run(Cmd::new(INIT).arg("disable")).await;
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
                    let urls: Vec<String> = milkflint_sys::uci::values(s.get("url"))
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
        match self
            .ask(&Request::Explain {
                name: name.clone().into_bytes(),
                kind,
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
            }),
            _ => refused("not_running"),
        }
    }

    /// `hours`: the last day's counters, an hour each, and its counts of
    /// each five minutes (`five_minutes`: now, how long each lasts, and
    /// every one since the front started; absent if the front gives none).
    pub async fn hours(&self) -> Value {
        let names = self.index_lists();
        let Some(Response::Hours { now_secs, hours }) = self.ask(&Request::Hours).await else {
            return refused("not_running");
        };
        let hours: Vec<Value> = hours
            .iter()
            .map(|h| {
                let by_list: Vec<Value> = h
                    .by_list
                    .iter()
                    .map(|(n, count)| json!({ "list": names.get(usize::from(*n)), "count": count }))
                    .collect();
                json!({
                    "number": h.number, "asked": h.asked, "blocked": h.blocked,
                    "forwarded": h.forwarded, "failed": h.failed, "took": h.took,
                    "by_list": by_list,
                })
            })
            .collect();
        let five_minutes = match self.ask(&Request::FiveMinutes).await {
            Some(Response::FiveMinutes {
                now_secs: at,
                secs,
                first,
                counts,
            }) => {
                let slots: Vec<Value> = counts
                    .iter()
                    .enumerate()
                    .map(|(n, counted)| {
                        let number = first.saturating_add(u64::try_from(n).unwrap_or(u64::MAX));
                        json!({ "number": number, "asked": counted.asked, "blocked": counted.blocked })
                    })
                    .collect();
                Some(json!({ "now": at, "secs": secs, "slots": slots }))
            }
            _ => None,
        };
        let mut answer = json!({
            "now": now_secs, "hours": hours,
            "bounds_us": mfdns_stats::TOOK_BOUNDS_MICROS,
        });
        if let (Some(five), Some(fields)) = (five_minutes, answer.as_object_mut()) {
            drop(fields.insert("five_minutes".to_owned(), five));
        }
        answer
    }

    /// The devices behind the addresses that ask, as the router knows them
    /// now: the neighbour table, the DHCP leases (dnsmasq's, odhcpd's) and
    /// the names given on All devices. One read of each, however many rows.
    fn devices(&self) -> Devices {
        let dhcp = self.env.uci("dhcp");
        let odhcpd = dhcp
            .as_ref()
            .and_then(|p| p.of_type("odhcpd").next())
            .and_then(|(_, s)| s.get_str("leasefile"))
            .filter(|f| f.starts_with('/'))
            .unwrap_or(ODHCPD_LEASES)
            .to_owned();
        Devices::new(
            &(self.neighbours)(),
            &self.env.root.read_or_empty(LEASES),
            &self.env.root.read_or_empty(odhcpd),
            dhcp.as_ref(),
        )
    }

    /// `top`: the busiest blocked or allowed names, or devices: a device's
    /// addresses (IPv4 and IPv6) added up as one row, under its name, its
    /// key the address it goes by (`devices`), with its MAC and the
    /// addresses it asked from.
    pub async fn top(&self, args: TopArgs) -> Value {
        let Some(list) = model::top_list(args.list.as_deref()) else {
            return refused("list");
        };
        let Some(Response::Top(entries)) = self.ask(&Request::Top(list)).await else {
            return refused("not_running");
        };
        if list == mfdns_ctl::TopList::Devices {
            let counted = entries.iter().filter_map(|e| {
                let octets: [u8; 16] = e.key.as_slice().try_into().ok()?;
                Some((devices::address(octets), e.count, e.over, e.extra))
            });
            return json!({ "rows": self.devices().busiest(counted) });
        }
        // a name comes once for each half of the day: added up
        let mut sums: BTreeMap<String, (u32, u32, u32)> = BTreeMap::new();
        for e in &entries {
            let sum = sums
                .entry(String::from_utf8_lossy(&e.key).into_owned())
                .or_default();
            *sum = (
                sum.0.saturating_add(e.count),
                sum.1.saturating_add(e.over),
                sum.2.saturating_add(e.extra),
            );
        }
        let mut rows: Vec<Value> = sums
            .into_iter()
            .map(|(key, (count, over, extra))| {
                json!({ "key": key, "name": null, "count": count, "over": over, "blocked": extra })
            })
            .collect();
        rows.sort_by_key(|r| core::cmp::Reverse(r["count"].as_u64().unwrap_or(0)));
        json!({ "rows": rows })
    }

    /// `recent`: the `newest` of the last lookups (1 to all the front
    /// keeps), newest first, each device by its name (else the address it
    /// goes by: `devices`); how many it keeps, and whether there are more
    /// than these.
    pub async fn recent(&self, args: RecentArgs) -> Value {
        let Some(wanted) = args
            .newest
            .and_then(|w| usize::try_from(w).ok())
            .filter(|w| (1..=mfdns_stats::RECENT).contains(w))
        else {
            return refused("newest");
        };
        let page = |skip: usize| async move {
            let skip = u32::try_from(skip).unwrap_or(u32::MAX);
            match self.ask(&Request::Recent { skip }).await {
                Some(Response::Recent { rows, more }) => Some((rows, more == mfdns_ctl::Flag::On)),
                _ => None,
            }
        };
        let Some((rows, kept)) = newest(wanted, mfdns_stats::RECENT, page).await else {
            return refused("not_running");
        };
        // the front's clock, which the rows' times count on: the page needs
        // it to place them, and asking for it here spares it a read of the
        // hours
        let now = match self.ask(&Request::Ping).await {
            Some(Response::Status(status)) => Some(status.uptime_secs),
            _ => None,
        };
        let who = self.devices();
        let lists = self.index_lists();
        let more = kept > rows.len();
        let rows: Vec<Value> = rows
            .iter()
            .map(|r| {
                let mut by = Vec::new();
                let mut bits = r.lists;
                while bits != 0 {
                    if let Some(name) =
                        lists.get(usize::try_from(bits.trailing_zeros()).unwrap_or(64))
                    {
                        by.push(name);
                    }
                    bits &= bits.wrapping_sub(1);
                }
                json!({
                    "at": r.at_secs, "device": who.label(devices::address(r.device)),
                    "name": String::from_utf8_lossy(&r.name), "type": r.kind,
                    "outcome": format!("{:?}", r.outcome).to_lowercase(),
                    "lists": by, "took_us": r.took_micros,
                })
            })
            .collect();
        let mut answer = json!({ "rows": rows, "kept": kept, "more": more });
        if let (Some(now), Some(fields)) = (now, answer.as_object_mut()) {
            drop(fields.insert("now".to_owned(), json!(now)));
        }
        answer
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
        self.env.mkdir("/etc/milkflint/dnsfilter");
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
        let _change = self.changing.lock().await;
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
        if args.save == Some(true) {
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
            .delete("milkflint", id, Some("url"))
            .delete("milkflint", id, Some("file"));
        if let Some(u) = url {
            let _ = b.add_list("milkflint", id, "url", u);
            drop(std::fs::remove_file(env.root.path(&file)));
        }
        if let Some(t) = text {
            env.mkdir(OWN_LISTS);
            if env.root.write_atomic(&file, t.as_bytes(), 0o644).is_err() {
                return refused("not_saved");
            }
            let _ = b.set("milkflint", id, "file", &file);
        }
        let _ = b.commit("milkflint");
        drop(b.apply(env.runner.as_ref()).await);
        let _: Option<i32> = env.run(Cmd::new(INIT).arg("reload")).await;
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
        let _ = b.delete("milkflint", &id, None).commit("milkflint");
        drop(b.apply(env.runner.as_ref()).await);
        drop(std::fs::remove_file(
            env.root.path(format!("{OWN_LISTS}/{id}")),
        ));
        let _: Option<i32> = env.run(Cmd::new(INIT).arg("reload")).await;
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
mod tests {
    use milkflint_sys::FakeRunner;

    use super::*;

    /// The methods on a pretend router: the filter's program there, the
    /// configs given.
    fn plugin(dir: &tempfile::TempDir, configs: &[(&str, &str)]) -> Plugin<FakeRunner> {
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path("/etc/config")).unwrap();
        std::fs::create_dir_all(root.path("/usr/bin")).unwrap();
        std::fs::write(root.path(model::PROGRAM), "").unwrap();
        for (name, text) in configs {
            std::fs::write(root.path(format!("/etc/config/{name}")), text).unwrap();
        }
        Plugin::new(Env {
            root,
            runner: Arc::new(FakeRunner::new()),
            clock: Arc::new(SystemClock),
        })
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
        let on = || OnArgs { on: Some(true) };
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
        };
        assert_eq!(p.check(check("a b", None)).await, refused("name"));
        assert_eq!(
            p.check(check("ads.example.com", Some("x"))).await,
            refused("type")
        );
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
        assert_eq!(
            p.rules_set(RulesArgs {
                text: Some("x\0".to_owned())
            })
            .await,
            refused("text")
        );
        assert_eq!(p.rules()["check"]["rules"], 2);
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
        p.env.mkdir("/etc/milkflint/dnsfilter");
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
        };
        let status = Response::Status(mfdns_ctl::Status {
            uptime_secs: 652,
            index: None,
            entries: 0,
            lists: 0,
            asked: 1,
            blocked: 1,
            paused_secs: 0,
            in_flight: 0,
            quarantined: None,
            dropped: mfdns_ctl::Dropped::default(),
        });
        let recent = |rows: Vec<mfdns_ctl::Row>| Response::Recent {
            rows,
            more: mfdns_ctl::Flag::Off,
        };
        // the newest 50 of what all 2,000 would be: one row, kept at 0
        let task = front(
            &p,
            vec![
                (Request::Recent { skip: 1950 }, Some(recent(vec![]))),
                (Request::Recent { skip: 1900 }, Some(recent(vec![]))),
                (Request::Recent { skip: 1800 }, Some(recent(vec![]))),
                (Request::Recent { skip: 1600 }, Some(recent(vec![]))),
                (Request::Recent { skip: 1200 }, Some(recent(vec![]))),
                (Request::Recent { skip: 400 }, Some(recent(vec![]))),
                (Request::Recent { skip: 0 }, Some(recent(vec![row]))),
                (Request::Ping, Some(status)),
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
            &p,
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

    /// A front at the plugin's control socket that answers each of
    /// `answers` in turn: the request it must be, and its answer, or none
    /// (the connection closed, as a front that doesn't read it does).
    fn front(
        p: &Plugin<FakeRunner>,
        answers: Vec<(Request, Option<Response>)>,
    ) -> tokio::task::JoinHandle<()> {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        std::fs::create_dir_all(p.env.root.path(FRONT_DIR)).unwrap();
        let listener = tokio::net::UnixListener::bind(p.env.root.path(model::CONTROL)).unwrap();
        tokio::spawn(async move {
            for (asked, answer) in answers {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut prefix = [0_u8; mfdns_ctl::PREFIX_LEN];
                let _: usize = stream.read_exact(&mut prefix).await.unwrap();
                let mut body = vec![0_u8; mfdns_ctl::frame_len(prefix).unwrap()];
                let _: usize = stream.read_exact(&mut body).await.unwrap();
                assert_eq!(Request::decode(&body).unwrap(), asked);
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
            &p,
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
            &p,
            vec![(Request::Hours, Some(hours)), (Request::FiveMinutes, None)],
        );
        let answer = p.hours().await;
        task.await.unwrap();
        assert_eq!(answer["hours"].as_array().map(Vec::len), Some(1));
        assert!(answer.get("five_minutes").is_none(), "{answer}");
    }

    #[test]
    fn a_round_under_way_is_reported_while_its_pid_is_the_update_tool() {
        let dir = tempfile::tempdir().unwrap();
        let p = plugin(&dir, &[]);
        let write = |path: &str, text: &str| {
            let at = p.env.root.path(path);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, text).unwrap();
        };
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
        let write = |path: &str, text: &str| {
            let at = p.env.root.path(path);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, text).unwrap();
        };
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
}
