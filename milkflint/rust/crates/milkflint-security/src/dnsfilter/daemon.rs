//! The DNS filter's monitor (`dnsfilter-monitor`, a procd instance beside
//! the front's): the redirect is in place only while the front answers.
//!
//! It holds a pidfd on the front and takes the redirect away in one `nft`
//! call the moment the front ends; procd starts the front again, and the
//! redirect is back once it answers. It asks the front every 5 s, within
//! a second; one that misses two in a row (the second half a second after
//! the first) is killed, and counts as an end.
//! Three ends within a minute are a crash loop: the redirect stays off
//! until the settings change or the service is started again, and the
//! front's instance is taken from procd meanwhile, so it is not started
//! again every second for nothing (the monitor looks every 5 s). With
//! "block until it is back" the redirect stays while the front is away,
//! except in a crash loop. It yields to AdGuard Home's redirect when that
//! is there. SIGHUP (the init's reload) reads the settings again: the front
//! is started again when its ports change, and told to read the rest
//! again otherwise; it is never sent SIGHUP. At its start it takes the
//! table as perhaps left by one before it that never stopped (killed, or
//! panicked), so the first look loads it afresh or deletes it. Once the
//! index the last round put in place is trusted, it deletes the one
//! before it and any set aside: in RAM, and never read again.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use mfdns_ctl::{Request, Response};
use milkflint_core::fs::FileLock;
use milkflint_sys::signal::{ProcessHandle, Signal};
use milkflint_sys::uci::{CONFDIR, SAVEDIR};
use milkflint_sys::{Cmd, Root, Runner, vpn};
use milkflint_ubus::Bus;
use serde_json::{Value, json};
use tokio::signal::unix::{SignalKind, signal};

use super::model::{self, AGH_TABLE, STATE, TABLE, UPDATE_STATE};
use super::service::Env;

/// How often the front is asked.
const TICK: Duration = Duration::from_secs(5);
/// How often, while it is away.
const AWAY_TICK: Duration = Duration::from_millis(500);
/// How long it may take to answer.
const PING_WITHIN: Duration = Duration::from_secs(1);
/// How long a new front may take to answer for the first time.
const START_WITHIN_S: i64 = 10;
/// How often the zones and the tables present are read again.
const ZONES_EVERY_S: i64 = 60;
/// Safety refresh for tunnels even when all watched files are unchanged.
const TUNNELS_EVERY_S: i64 = 300;
/// The table, for `nft -f`.
const NFT_FILE: &str = "/var/run/milkflint/dnsfilter.nft";
const NFT: &str = "/usr/sbin/nft";
/// The tool that runs a round of updates.
const TOOL: &str = "/usr/libexec/milkflint/dnsfilter";
/// The configs the VPN's tunnels are read from (`vpn::Configs::load`).
const VPN_CONFIGS: [&str; 5] = ["milkflint", "network", "firewall", "dhcp", "openvpn"];

/// What the redirect covers: the home and intercept interfaces, and the
/// tunnels with a front port of their own.
type Redirect = (Vec<String>, Vec<String>, Vec<model::TunnelPort>);

/// A file as it is now: its inode, length and time; `None` if not there.
/// One replaced (UCI's commit, and the VPN's state files, put a new file
/// in place) or written to is another.
type Stamp = Option<(u64, u64, std::time::SystemTime)>;

fn stamp(path: &std::path::Path) -> Stamp {
    use std::os::unix::fs::MetadataExt as _;
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.ino(), meta.len(), meta.modified().ok()?))
}

/// Resolve the ten permanent UCI paths once. Runtime paths can appear
/// and disappear independently as tunnel forwarders start and stop.
#[derive(Debug)]
struct TunnelSources {
    configs: Vec<(std::path::PathBuf, Stamp)>,
    runtime: Vec<(String, Stamp)>,
}

impl TunnelSources {
    fn new(root: &Root) -> Self {
        let configs = VPN_CONFIGS
            .into_iter()
            .flat_map(|name| [CONFDIR, SAVEDIR].map(|dir| (root.path(dir).join(name), None)))
            .collect();
        Self {
            configs,
            runtime: Vec::new(),
        }
    }

    fn changed(&mut self, root: &Root) -> bool {
        let mut changed = false;
        for (path, previous) in &mut self.configs {
            let current = stamp(path);
            changed |= current != *previous;
            *previous = current;
        }
        let runtime: Vec<_> = root
            .list(vpn::RUN_DIR)
            .into_iter()
            .filter(|n| n.starts_with("vpn-tunnel-") || n.starts_with("ovpn-"))
            .map(|name| {
                let seen = stamp(&root.path(vpn::RUN_DIR).join(&name));
                (name, seen)
            })
            .collect();
        if self.runtime != runtime {
            self.runtime = runtime;
            changed = true;
        }
        changed
    }
}

/// State visible to readers. The timestamp belongs to the transition,
/// so a successful write remains current across later identical pings.
#[derive(Debug, PartialEq, Eq)]
struct Published {
    state: &'static str,
    redirect: bool,
    block: bool,
    index: Option<u64>,
    ends: usize,
}

/// The front being watched.
#[derive(Debug)]
struct Watched {
    pid: u32,
    since: i64,
    answered: bool,
    /// It answered before, and missed the last ping: one more and it is
    /// killed.
    missed: bool,
}

/// The redirect's table, as the monitor knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Table {
    /// Not there.
    Gone,
    /// A previously loaded, blocking redirect was flushed. Retry until it
    /// is back, without claiming that a failed install restored it.
    Lost,
    /// Perhaps there, its zones not known: at the monitor's start, as one
    /// before it that was killed or panicked never took it away (procd
    /// starts the monitor again; nothing runs the init's stop), and when
    /// `nft` lists it where it was taken to be gone. The next look loads
    /// it afresh or deletes it, so a front that is down never keeps the
    /// house's lookups.
    Left,
    /// Loaded, with these zones.
    Loaded(Redirect),
}

/// The monitor's state.
#[derive(Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each a fact the redirect depends on"
)]
struct Monitor<R: Runner> {
    env: Env<R>,
    front: Option<Watched>,
    table: Table,
    zones: Redirect,
    zones_at: i64,
    /// The files the tunnels were last read from, as they were then, and
    /// when.
    tunnels_from: TunnelSources,
    tunnels_at: i64,
    yielded: bool,
    block: bool,
    exits: Vec<i64>,
    looping: bool,
    /// The front was stopped on purpose (its ports changed).
    expected: bool,
    ports: String,
    index: Option<u64>,
    /// A build was asked for since the front started.
    asked_build: bool,
    /// The retry last started, by the time it was due.
    retried: Option<i64>,
    update_stamp: Stamp,
    updated_index: Option<String>,
    next_retry: Option<i64>,
    published: Option<Published>,
}

impl<R: Runner> Monitor<R> {
    fn new(env: Env<R>) -> Self {
        let tunnels_from = TunnelSources::new(&env.root);
        Self {
            env,
            front: None,
            table: Table::Left,
            zones: (Vec::new(), Vec::new(), Vec::new()),
            zones_at: i64::MIN,
            tunnels_from,
            tunnels_at: i64::MIN,
            yielded: false,
            block: false,
            exits: Vec::new(),
            looping: false,
            expected: false,
            ports: String::new(),
            index: None,
            asked_build: false,
            retried: None,
            update_stamp: None,
            updated_index: None,
            next_retry: None,
            published: None,
        }
    }

    /// The settings again: the front's file, the schedule, the zones; the
    /// crash-loop guard starts afresh.
    async fn reread(&mut self, bus: &Bus) {
        self.block = model::blocks_when_down(self.env.uci("milkflint").as_ref());
        self.env.sync_schedule(true).await;
        self.zones_at = i64::MIN;
        self.zones(bus).await;
        self.tunnels_at = i64::MIN;
        self.tunnels().await;
        self.exits.clear();
        self.looping = false;
        self.settings(true).await;
        if !self.looping && self.lists_changed() {
            self.start_round("now");
        }
        self.tick(bus).await;
    }

    /// The lists turned on are not the ones the index in use was built
    /// from (chosen on the page since, or none built yet): a round is due
    /// now, not at the next scheduled time. Every list turned off is a
    /// change too: the round takes them out of the index.
    fn lists_changed(&self) -> bool {
        let milkflint = self.env.uci("milkflint");
        if !model::enabled(milkflint.as_ref()) {
            return false;
        }
        let catalog = model::catalog(&self.env.root.read_or_empty(model::CATALOG));
        let mut wanted: Vec<String> = model::wanted(milkflint.as_ref(), &catalog)
            .into_iter()
            .map(|l| l.name)
            .collect();
        let mut built: Vec<String> = self
            .env
            .root
            .read_json(UPDATE_STATE)
            .and_then(|s| serde_json::from_value(s.get("index_lists")?.clone()).ok())
            .unwrap_or_default();
        wanted.sort();
        built.sort();
        wanted != built
    }

    /// The ports of the front running now, as far as is known at the
    /// monitor's start: those of the settings file, which it read at its
    /// start and which is written with other ports only to start it again.
    /// Empty when there is none (the first written is then taken as its).
    fn running_ports(&self) -> String {
        self.env
            .root
            .read_bytes(model::SETTINGS)
            .ok()
            .flatten()
            .and_then(|file| {
                let body = mfdns_ctl::body(&file).ok()?;
                mfdns_ctl::Config::decode(body).ok()
            })
            .map_or_else(String::new, |config| model::ports_word(&config))
    }

    /// The front's settings written again: the front started again when its
    /// ports changed, and else, with `reload`, told to read them again.
    async fn settings(&mut self, reload: bool) {
        let ports = self.env.write_settings(&self.zones.2);
        let changed = !self.ports.is_empty() && ports != self.ports;
        self.ports = ports;
        if changed {
            if let Some(pid) = self.front.as_ref().map(|f| f.pid) {
                self.env
                    .log("the front's ports changed: starting it again")
                    .await;
                self.expected = true;
                if let Ok(handle) = ProcessHandle::open(pid) {
                    drop(handle.signal(Signal::Term));
                }
                // stopping, not hung: its end comes by its pidfd
                let now = self.env.now();
                if let Some(front) = &mut self.front {
                    front.answered = false;
                    front.missed = false;
                    front.since = now;
                }
            }
        } else if reload && self.front.is_some() {
            let _: Option<Response> = self.env.ask(&Request::Reload, PING_WITHIN).await;
        }
    }

    /// Whether the table should be loaded now.
    fn wanted(&self) -> bool {
        let answering = self.front.as_ref().is_some_and(|f| f.answered);
        !self.looping && !self.yielded && (answering || (self.block && self.table != Table::Gone))
    }

    /// Loads, replaces or deletes the table as [`Self::wanted`] says.
    async fn apply(&mut self) {
        if self.wanted() {
            if matches!(&self.table, Table::Loaded(zones) if *zones == self.zones) {
                return;
            }
            let text = model::ruleset(&self.zones.0, &self.zones.1, &self.zones.2);
            self.env.mkdir("/var/run/milkflint");
            // not written (a full /tmp): `nft -f` would load the file
            // left there before, with other zones; tried again next look
            if self
                .env
                .root
                .write_atomic(NFT_FILE, text.as_bytes(), 0o644)
                .is_err()
            {
                return;
            }
            let path = self.env.root.path(NFT_FILE);
            let cmd = Cmd::new(NFT).arg("-f").arg(path);
            if self.env.run(cmd).await == Some(0) {
                self.table = Table::Loaded(self.zones.clone());
            }
        } else if self.table != Table::Gone {
            let cmd = Cmd::new(NFT).args(["destroy", "table", "inet", TABLE]);
            self.table = if self.env.run(cmd).await == Some(0) {
                Table::Gone
            } else {
                Table::Left
            };
        }
    }

    /// The front ended (or was killed): true when that makes a crash loop
    /// it was not in yet, for [`Self::stop_respawning`].
    async fn ended(&mut self) -> bool {
        self.front = None;
        self.index = None;
        // the next one may start with none (its index set aside)
        self.asked_build = false;
        let now = self.env.now();
        let mut looped = false;
        let said = if self.expected {
            self.expected = false;
            None
        } else if model::crash_loop(&mut self.exits, now) {
            looped = !self.looping;
            self.looping = true;
            looped.then_some(
                "the front ended three times in a minute: the redirect stays off, and the front \
                 is not started again until the settings change",
            )
        } else {
            Some("the front ended")
        };
        // in one nft call, before anything else: a log line waits on a
        // program of its own, and lookups wait meanwhile
        self.apply().await;
        if let Some(line) = said {
            self.env.log(line).await;
        }
        self.write_state();
        looped
    }

    /// In a crash loop the redirect stays off until the settings change,
    /// so a front that procd starts again every second (forever, as the
    /// init has it, its own guard being this one) only costs: its start,
    /// its jail, its log lines. Its instance is taken from procd; the
    /// init's next start (a change of settings, or the service started
    /// again) puts it back, and its reload's SIGHUP starts the guard
    /// afresh.
    async fn stop_respawning(&self, bus: &Bus) {
        let instance = json!({ "name": model::SERVICE, "instance": model::FRONT_INSTANCE });
        let _: Option<Value> = bus.call("service", "delete", &instance).await.ok();
    }

    /// How long until the next look: every 5 s while the front answers,
    /// and in a crash loop, where there is no front to wait for; every
    /// half second while one is away, to put the redirect back soon, and
    /// after a missed ping, so that a hung front is still found soon.
    fn next_look(&self) -> Duration {
        if self.looping || self.front.as_ref().is_some_and(|f| f.answered && !f.missed) {
            TICK
        } else {
            AWAY_TICK
        }
    }

    /// The VPN tunnels whose forwarder runs, at every look where a file
    /// they are read from has changed (and every five minutes): a tunnel's
    /// watcher starts or stops its forwarder without a change of settings
    /// (down with the kill switch on), and its devices' lookups follow it
    /// at once. The front is started again when they change its ports.
    async fn tunnels(&mut self) {
        if !self.tunnels_due() {
            return;
        }
        let tunnels = self.env.tunnels();
        if tunnels != self.zones.2 {
            self.zones.2 = tunnels;
            if !self.ports.is_empty() {
                self.settings(false).await;
            }
        }
    }

    /// Whether the tunnels are to be read again: reading them parses five
    /// configs, most of a look's work, though they seldom change. A file
    /// they come from is not as it was at the last read, or five minutes have
    /// passed. Looked at before they are read, so a file that changes
    /// meanwhile has them read again at the next look.
    fn tunnels_due(&mut self) -> bool {
        let now = self.env.now();
        let due = self.tunnels_from.changed(&self.env.root)
            || now.saturating_sub(self.tunnels_at) >= TUNNELS_EVERY_S;
        if due {
            self.tunnels_at = now;
        }
        due
    }

    /// The zones, and whether AdGuard Home's table is there, every minute.
    async fn zones(&mut self, bus: &Bus) {
        let now = self.env.now();
        if now.saturating_sub(self.zones_at) < ZONES_EVERY_S {
            return;
        }
        self.zones_at = now;
        let (home, intercept) = crate::redirect::zone_devices(
            self.env.uci("firewall").as_ref(),
            &crate::redirect::interfaces(bus).await,
        );
        self.zones.0 = home;
        self.zones.1 = intercept;
        let tables = crate::redirect::tables(&*self.env.runner).await;
        if self.seen_tables(tables.as_deref()) {
            self.env
                .log("AdGuard Home's redirect is there: the filter's stays off")
                .await;
        }
    }

    /// What `nft list tables` printed (`None` if it failed): whether
    /// AdGuard Home's table is there, and whether ours is. True when
    /// AdGuard Home's has just come.
    fn seen_tables(&mut self, tables: Option<&str>) -> bool {
        let Some(tables) = tables else {
            return false;
        };
        let yielded = crate::redirect::has_table(tables, AGH_TABLE);
        let came = yielded && !self.yielded;
        self.yielded = yielded;
        if !crate::redirect::has_table(tables, TABLE) {
            // If we were deliberately blocking while the front was
            // away, a firewall flush must not turn fallback on.
            self.table = if self.block && matches!(self.table, Table::Loaded(_) | Table::Lost) {
                Table::Lost
            } else {
                Table::Gone
            };
        } else if self.table == Table::Gone {
            self.table = Table::Left;
        }
        came
    }

    /// One look at the front.
    async fn tick(&mut self, bus: &Bus) {
        self.zones(bus).await;
        self.tunnels().await;
        let now = self.env.now();
        if self.front.is_none() {
            let reply: Option<Value> = bus
                .call("service", "list", &json!({ "name": model::SERVICE }))
                .await
                .ok();
            // its instance taken away for a crash loop, by this monitor or
            // one before it that was started again since: still one
            if !self.looping && front_taken_away(reply.as_ref()) {
                self.looping = true;
            }
            self.front = model::instance_pid(reply.as_ref(), model::SERVICE, model::FRONT_INSTANCE)
                .and_then(|instance| self.env.front_process(instance))
                .map(|pid| Watched {
                    pid,
                    since: now,
                    answered: false,
                    missed: false,
                });
        }
        // the index the front says it serves, if it answers this look
        let mut serving = None;
        if let Some(front) = &mut self.front {
            match self.env.ask(&Request::Ping, PING_WITHIN).await {
                Some(Response::Status(status)) => {
                    front.answered = true;
                    front.missed = false;
                    self.index = status.index;
                    serving = status.index;
                }
                // one missed: the front drops a control connection when
                // its places for them are all taken (the page asking
                // several things at once), so it is asked again soon
                // before it is taken for hung
                _ if front.answered && !front.missed => front.missed = true,
                _ if front.answered || now.saturating_sub(front.since) >= START_WITHIN_S => {
                    // hung: killed, and its end comes by its pidfd
                    self.env.log("the front did not answer: killing it").await;
                    front.answered = false;
                    if let Ok(handle) = ProcessHandle::open(front.pid) {
                        drop(handle.signal(Signal::Kill));
                    }
                }
                _ => {}
            }
        }
        self.tidy(serving).await;
        self.apply().await;
        self.updates(now);
        self.write_state();
    }

    /// The files beside the index in use that nothing will read again (the
    /// one before it, one set aside), deleted once the index the last
    /// round put in place is trusted, by what the front said it
    /// serves at this look's ping.
    ///
    /// Straight after the ping: a load a round gave up waiting for was
    /// sent at least that long before the round let go of the lock, so
    /// before this ping, and the front takes its control connections in
    /// the order they came. A front that started on that index and still
    /// held such a load has marked it by the time it answers, and the
    /// marker is looked for after the answer.
    async fn tidy(&mut self, serving: Option<u64>) {
        let beside = [model::INDEX_PREVIOUS, model::INDEX_QUARANTINED];
        if serving.is_none()
            || !beside.iter().any(|path| self.env.root.exists(path))
            || self.env.root.exists(model::INDEX_LOADING)
        {
            return;
        }
        // Avoid taking the lock when the active index is still the old
        // one. A round that finds it held would skip the entire update.
        self.refresh_update();
        if !model::beside_unneeded(true, false, serving, self.updated_index.as_deref()) {
            return;
        }
        let root = &self.env.root;
        let Ok(Some(lock)) = FileLock::try_acquire(&root.path(model::UPDATE_LOCK)) else {
            return;
        };
        // Recheck the actual file under the lock before deleting anything.
        let updated = root.read_json(UPDATE_STATE);
        let index = updated.as_ref().and_then(|s| s.get("index")?.as_str());
        if !model::beside_unneeded(true, root.exists(model::INDEX_LOADING), serving, index) {
            return;
        }
        // one not there is gone already
        let deleted = beside
            .iter()
            .filter(|path| std::fs::remove_file(root.path(path)).is_ok())
            .count();
        drop(lock);
        if deleted > 0 {
            self.env
                .log("the new index is trusted: the one before it and any set aside are deleted")
                .await;
        }
    }

    /// A build when the front answers without an index (the first since
    /// the router started, or one set aside), and a round's retry when it
    /// is due: each a round of its own, started and left to run.
    fn updates(&mut self, now: i64) {
        let answering = self.front.as_ref().is_some_and(|f| f.answered);
        if answering && self.index.is_none() && !self.asked_build && !self.looping {
            self.asked_build = true;
            self.start_round("now");
        }
        self.refresh_update();
        if let Some(due) = self.next_retry
            && due <= now
            && self.retried != Some(due)
        {
            self.retried = Some(due);
            self.start_round("retry");
        }
    }

    /// A round replaces this file atomically. Keep only the fields
    /// used on each tick, without retaining the history or list reports.
    fn refresh_update(&mut self) {
        let current = stamp(&self.env.root.path(UPDATE_STATE));
        if current == self.update_stamp {
            return;
        }
        let update = current.and_then(|_| self.env.root.read_json(UPDATE_STATE));
        self.next_retry = update.as_ref().and_then(|s| s.get("next_retry")?.as_i64());
        self.updated_index = update
            .as_ref()
            .and_then(|s| s.get("index")?.as_str())
            .map(str::to_owned);
        // Retry failed reads. Never retain stale data after removal.
        self.update_stamp = current.filter(|_| update.is_some());
    }

    fn start_round(&self, why: &str) {
        drop(self.env.runner.start(Cmd::new(TOOL).args(["update", why])));
    }

    /// The state file, for the page, Home and the DNS path check.
    fn write_state(&mut self) {
        let answering = self.front.as_ref().is_some_and(|f| f.answered);
        let state = if self.yielded {
            "yielded"
        } else if self.looping {
            "crash-loop"
        } else if !answering {
            "down"
        } else if self.index.is_none() {
            "starting"
        } else {
            "filtering"
        };
        let published = Published {
            state,
            redirect: !matches!(self.table, Table::Gone | Table::Lost),
            block: self.block,
            index: self.index,
            ends: self.exits.len(),
        };
        if self.published.as_ref() == Some(&published) && self.env.root.exists(STATE) {
            return;
        }
        let value = json!({
            "state": state,
            "redirect": published.redirect,
            "port": model::FRONT_PORT,
            "fallback": if self.block { "block" } else { "open" },
            "index": self.index.map(|c| format!("{c:016x}")),
            "ends": self.exits.len(),
            "at": self.env.now(),
        });
        let text = serde_json::to_string(&value).unwrap_or_default();
        if self
            .env
            .root
            .write_atomic(STATE, text.as_bytes(), 0o644)
            .is_ok()
        {
            self.published = Some(published);
        }
    }

    /// Stopped: the redirect goes with it.
    async fn stop(&mut self) {
        self.front = None;
        self.block = false;
        self.apply().await;
        drop(std::fs::remove_file(self.env.root.path(STATE)));
    }
}

/// procd's `service list` answer has the filter's service with instances,
/// the front's not among them: [`Monitor::stop_respawning`] took it away
/// (the init always starts both together).
fn front_taken_away(reply: Option<&Value>) -> bool {
    reply
        .and_then(|r| r.get(model::SERVICE)?.get("instances")?.as_object())
        .is_some_and(|instances| !instances.contains_key(model::FRONT_INSTANCE))
}

/// Waits for the watched front to end; never, if there is none.
async fn front_end(pid: Option<u32>) {
    match pid.map(ProcessHandle::open) {
        Some(Ok(handle)) => {
            if handle.exited().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
        // gone already
        Some(Err(_)) => {}
        None => std::future::pending::<()>().await,
    }
}

/// The monitor, until `stop`.
pub async fn run(bus: &Bus, stop: impl Future<Output = ()>) {
    // SIGHUP first: its default would end the process
    let mut hup = signal(SignalKind::hangup()).ok();
    let mut m = Monitor::new(Env::system());
    // a front already running (this monitor started again by procd) keeps
    // the ports it opened: a tunnel's that changed meanwhile would be
    // redirected to a port it never opened
    m.ports = m.running_ports();
    m.reread(bus).await;
    let mut stop = std::pin::pin!(stop);
    // the wait for the front's end, made once for each front watched
    let mut watching = None;
    let mut end: Pin<Box<dyn Future<Output = ()> + Send>> = Box::pin(std::future::pending());
    loop {
        let pid = m.front.as_ref().map(|f| f.pid);
        if pid != watching {
            watching = pid;
            end = Box::pin(front_end(pid));
        }
        let wait = m.next_look();
        tokio::select! {
            () = &mut stop => break,
            () = &mut end => {
                watching = None;
                end = Box::pin(std::future::pending());
                if m.ended().await {
                    m.stop_respawning(bus).await;
                }
            }
            Some(()) = async { match hup.as_mut() { Some(h) => h.recv().await, None => None } } => {
                m.reread(bus).await;
            }
            () = tokio::time::sleep(wait) => m.tick(bus).await,
        }
    }
    m.stop().await;
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::shadow_unrelated, reason = "tests")]
mod tests {
    use std::sync::Arc;

    use milkflint_sys::{FakeClock, FakeRunner, Output, SystemClock};
    use milkflint_ubus::testing::FakeUbusd;
    use milkflint_ubus::{ArgType, Call, HandlerError, Object, Policy};

    use super::*;

    /// A monitor on a pretend router with the front's directory holding
    /// the index in use, the one before it and one set aside, and the
    /// last round's index `updated`.
    fn monitor(dir: &tempfile::TempDir, updated: Option<&str>) -> Monitor<FakeRunner> {
        let env = Env {
            root: Root::at(dir.path()),
            runner: Arc::new(FakeRunner::new()),
            clock: Arc::new(SystemClock),
        };
        env.mkdir(model::FRONT_DIR);
        env.mkdir("/var/run/milkflint");
        for path in [
            model::INDEX,
            model::INDEX_PREVIOUS,
            model::INDEX_QUARANTINED,
        ] {
            env.root.write_atomic(path, b"an index", 0o600).unwrap();
        }
        if let Some(index) = updated {
            let state = json!({ "result": "swapped", "index": index }).to_string();
            env.root
                .write_atomic(UPDATE_STATE, state.as_bytes(), 0o644)
                .unwrap();
        }
        Monitor::new(env)
    }

    /// The files beside the index still there, and lines logged.
    fn left(m: &Monitor<FakeRunner>) -> (bool, bool, usize) {
        let logged = m
            .env
            .runner
            .seen()
            .iter()
            .filter(|cmd| cmd.display().contains("the new index is trusted"))
            .count();
        (
            m.env.root.exists(model::INDEX_PREVIOUS),
            m.env.root.exists(model::INDEX_QUARANTINED),
            logged,
        )
    }

    #[tokio::test]
    async fn the_files_beside_the_index_go_once_the_last_rounds_index_is_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = monitor(&dir, Some("00000000000000ab"));
        // on trial: its marker is there
        m.env
            .root
            .write_atomic(model::INDEX_LOADING, b"00000000000000ab\n", 0o600)
            .unwrap();
        m.tidy(Some(0xab)).await;
        assert_eq!(left(&m), (true, true, 0));
        // trusted, but the front did not answer this look
        std::fs::remove_file(m.env.root.path(model::INDEX_LOADING)).unwrap();
        m.tidy(None).await;
        assert_eq!(left(&m), (true, true, 0));
        // a round under way holds the lock
        let held = FileLock::try_acquire(&m.env.root.path(model::UPDATE_LOCK)).unwrap();
        assert!(held.is_some());
        m.tidy(Some(0xab)).await;
        assert_eq!(left(&m), (true, true, 0));
        drop(held);
        // all of it holds: both go, said once, the lock let go at once
        m.tidy(Some(0xab)).await;
        assert_eq!(left(&m), (false, false, 1));
        assert!(m.env.root.exists(model::INDEX));
        assert!(
            FileLock::try_acquire(&m.env.root.path(model::UPDATE_LOCK))
                .unwrap()
                .is_some()
        );
        // nothing beside it: nothing more done, nothing said
        m.tidy(Some(0xab)).await;
        assert_eq!(left(&m), (false, false, 1));
    }

    #[tokio::test]
    async fn the_files_stay_while_the_front_serves_another_than_the_last_rounds() {
        // the one before it, a load the round gave up on still to come; or
        // the one it fell back to after setting the round's aside
        let dir = tempfile::tempdir().unwrap();
        let mut m = monitor(&dir, Some("00000000000000ab"));
        m.tidy(Some(0xcd)).await;
        assert_eq!(left(&m), (true, true, 0));
        // the lock was never tried: its file is not even made
        assert!(!m.env.root.exists(model::UPDATE_LOCK));
        // a last round that put no index in place, or none at all
        let dir = tempfile::tempdir().unwrap();
        let mut m = monitor(&dir, None);
        m.tidy(Some(0xab)).await;
        assert_eq!(left(&m), (true, true, 0));
        let state = json!({ "result": "kept", "index": null }).to_string();
        m.env
            .root
            .write_atomic(UPDATE_STATE, state.as_bytes(), 0o644)
            .unwrap();
        m.tidy(Some(0xab)).await;
        assert_eq!(left(&m), (true, true, 0));
        assert!(!m.env.root.exists(model::UPDATE_LOCK));
    }

    /// A monitor on an empty pretend router, its programs run by `runner`.
    fn bare(dir: &tempfile::TempDir, runner: FakeRunner) -> Monitor<FakeRunner> {
        Monitor::new(Env {
            root: Root::at(dir.path()),
            runner: Arc::new(runner),
            clock: Arc::new(SystemClock),
        })
    }

    /// The commands run that start so.
    fn ran(m: &Monitor<FakeRunner>, start: &str) -> Vec<String> {
        m.env
            .runner
            .seen()
            .iter()
            .map(Cmd::display)
            .filter(|c| c.starts_with(start))
            .collect()
    }

    const DELETE: &str = "/usr/sbin/nft destroy table inet milkflint_dnsfilter";

    #[tokio::test]
    async fn a_table_a_monitor_before_left_goes_while_the_front_is_away() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = bare(
            &dir,
            FakeRunner::new()
                .answer(DELETE, Output::ok(""))
                .answer(DELETE, Output::ok("")),
        );
        // a new monitor, no front answering: the table perhaps left by one
        // that was killed is deleted, once
        m.apply().await;
        assert_eq!(ran(&m, "/usr/sbin/nft"), [DELETE]);
        assert_eq!(m.table, Table::Gone);
        m.apply().await;
        assert_eq!(ran(&m, "/usr/sbin/nft").len(), 1);
        // listed where it was taken to be gone: deleted at the next look
        assert!(!m.seen_tables(Some("table inet fw4\ntable inet milkflint_dnsfilter\n")));
        assert_eq!(m.table, Table::Left);
        m.apply().await;
        assert_eq!(ran(&m, "/usr/sbin/nft"), [DELETE, DELETE]);
        // a listing that failed says nothing; one without it, gone
        m.table = Table::Left;
        assert!(!m.seen_tables(None));
        assert_eq!(m.table, Table::Left);
        assert!(!m.seen_tables(Some("table inet fw4\n")));
        assert_eq!(m.table, Table::Gone);
        // AdGuard Home's table: said when it comes
        assert!(m.seen_tables(Some("table inet milkflint_adguardhome\n")));
        assert!(!m.seen_tables(Some("table inet milkflint_adguardhome\n")));
        assert!(m.yielded);
        assert!(!m.seen_tables(None));
        assert!(m.yielded);
        // with "block until it is back", one perhaps left is loaded afresh
        let dir = tempfile::tempdir().unwrap();
        let runner = FakeRunner::new().answer("/usr/sbin/nft -f", Output::ok(""));
        let mut m = bare(&dir, runner);
        m.block = true;
        m.zones.0 = vec!["br-lan".to_owned()];
        m.apply().await;
        assert_eq!(ran(&m, "/usr/sbin/nft destroy"), Vec::<String>::new());
        assert_eq!(ran(&m, "/usr/sbin/nft -f").len(), 1);
        assert_eq!(m.table, Table::Loaded(m.zones.clone()));
    }

    /// A front answering, as watched (its pid one no process has).
    const fn answering() -> Watched {
        Watched {
            pid: u32::MAX,
            since: 0,
            answered: true,
            missed: false,
        }
    }

    #[tokio::test]
    async fn a_front_that_ends_loses_the_redirect_before_anything_is_logged() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = bare(
            &dir,
            FakeRunner::new()
                .answer(DELETE, Output::failed(1, "busy"))
                .answer(DELETE, Output::ok("")),
        );
        m.table = Table::Loaded(m.zones.clone());
        m.front = Some(answering());
        assert!(!m.ended().await);
        let ran: Vec<String> = m.env.runner.seen().iter().map(Cmd::display).collect();
        assert_eq!(ran.first().map(String::as_str), Some(DELETE));
        assert!(
            ran.get(1)
                .is_some_and(|c| c.starts_with("/usr/bin/logger -t dnsfilter the front ended"))
        );
        assert_eq!(m.table, Table::Left);
        m.apply().await;
        assert_eq!(m.table, Table::Gone);
    }

    #[tokio::test]
    async fn a_flush_during_blocking_restores_the_redirect() {
        let dir = tempfile::tempdir().unwrap();
        let runner = FakeRunner::new()
            .answer("/usr/sbin/nft -f", Output::failed(1, "busy"))
            .answer("/usr/sbin/nft -f", Output::ok(""));
        let mut m = bare(&dir, runner);
        m.block = true;
        m.table = Table::Loaded(m.zones.clone());
        assert!(!m.seen_tables(Some("table inet fw4\n")));
        m.apply().await;
        assert_eq!(m.table, Table::Lost);
        assert!(!m.seen_tables(Some("table inet fw4\n")));
        m.apply().await;
        assert_eq!(m.table, Table::Loaded(m.zones.clone()));
        assert_eq!(ran(&m, "/usr/sbin/nft -f").len(), 2);
    }

    #[tokio::test]
    async fn a_table_not_written_is_not_loaded() {
        let dir = tempfile::tempdir().unwrap();
        let runner = FakeRunner::new().answer("/usr/sbin/nft -f", Output::ok(""));
        let mut m = bare(&dir, runner);
        m.table = Table::Gone;
        m.front = Some(answering());
        // where its directory should be, a file: nothing can be written
        std::fs::create_dir_all(dir.path().join("var/run")).unwrap();
        std::fs::write(dir.path().join("var/run/milkflint"), b"").unwrap();
        m.apply().await;
        assert_eq!(ran(&m, "/usr/sbin/nft"), Vec::<String>::new());
        assert_eq!(m.table, Table::Gone);
        // written: loaded
        std::fs::remove_file(dir.path().join("var/run/milkflint")).unwrap();
        m.apply().await;
        assert_eq!(ran(&m, "/usr/sbin/nft -f").len(), 1);
        assert_eq!(m.table, Table::Loaded(m.zones.clone()));
    }

    #[tokio::test]
    async fn a_new_monitor_compares_the_ports_with_the_running_fronts() {
        let tunnel = model::TunnelPort {
            name: "wg_out".to_owned(),
            mark: "meta mark & 0xf0000000 == 0x10000000".to_owned(),
            port: 5471,
            upstream: 5455,
        };
        let restarted = |m: &Monitor<FakeRunner>| {
            !ran(m, "/usr/bin/logger -t dnsfilter the front's ports changed").is_empty()
        };
        // the front started with no tunnel's port; one has come since
        let dir = tempfile::tempdir().unwrap();
        let mut m = bare(&dir, FakeRunner::new());
        let started = model::front_config(None, None, None, &[]);
        write_bytes(&m, model::SETTINGS, &started.encode());
        m.ports = m.running_ports();
        assert_eq!(m.ports, "5470:53");
        m.front = Some(answering());
        m.zones.2 = vec![tunnel.clone()];
        m.settings(false).await;
        assert!(restarted(&m) && m.expected);
        assert_eq!(m.ports, "5470:53,5471:5455");
        // the same ports: no restart
        let dir = tempfile::tempdir().unwrap();
        let mut m = bare(&dir, FakeRunner::new());
        let started = model::front_config(None, None, None, core::slice::from_ref(&tunnel));
        write_bytes(&m, model::SETTINGS, &started.encode());
        m.ports = m.running_ports();
        m.front = Some(answering());
        m.zones.2 = vec![tunnel];
        m.settings(false).await;
        assert!(!restarted(&m) && !m.expected);
        // no file, or not settings: nothing known
        let dir = tempfile::tempdir().unwrap();
        let m = bare(&dir, FakeRunner::new());
        assert_eq!(m.running_ports(), "");
        write_bytes(&m, model::SETTINGS, b"garbage");
        assert_eq!(m.running_ports(), "");
    }

    /// A pretend procd on a pretend ubusd: `service list` answers `list`,
    /// and `service delete` keeps what it was asked, in `deleted`.
    async fn procd(
        list: Value,
        deleted: &Arc<std::sync::Mutex<Vec<Value>>>,
    ) -> (FakeUbusd, Bus, Bus) {
        const LIST: &Policy = &[("name", ArgType::String)];
        const DELETE: &Policy = &[("name", ArgType::String), ("instance", ArgType::String)];
        let kept = Arc::clone(deleted);
        let fake = FakeUbusd::start().unwrap();
        let service = Object::new("service")
            .method("list", LIST, move |_c: Call, _a: Value| {
                let list = list.clone();
                async move { Ok::<_, HandlerError>(list) }
            })
            .method("delete", DELETE, move |_c: Call, a: Value| {
                let kept = Arc::clone(&kept);
                async move {
                    kept.lock().unwrap().push(a);
                    Ok::<_, HandlerError>(json!({}))
                }
            });
        let system = Bus::start_at(fake.path(), vec![service]);
        system.connected(Duration::from_secs(5)).await.unwrap();
        let bus = Bus::start_at(fake.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();
        (fake, system, bus)
    }

    #[tokio::test]
    async fn a_crash_loop_takes_the_fronts_instance_from_procd_and_looks_less_often() {
        let deleted = Arc::new(std::sync::Mutex::new(Vec::new()));
        let only_monitor = json!({ "milkflint-dnsfilter": { "instances": {
            "monitor": { "running": true, "pid": 7 },
        } } });
        let (_fake, _system, bus) = procd(only_monitor, &deleted).await;
        let dir = tempfile::tempdir().unwrap();
        let mut m = bare(&dir, FakeRunner::new());
        m.front = Some(answering());
        assert_eq!(m.next_look(), TICK);
        m.front = None;
        assert_eq!(m.next_look(), AWAY_TICK);
        // the third end within a minute trips the guard, once
        assert!(!m.ended().await);
        assert!(!m.ended().await);
        assert!(m.ended().await);
        assert!(!m.ended().await);
        assert!(m.looping);
        assert_eq!(m.next_look(), TICK);
        m.stop_respawning(&bus).await;
        assert_eq!(
            *deleted.lock().unwrap(),
            [json!({ "name": "milkflint-dnsfilter", "instance": "front" })]
        );
        // a monitor started again meanwhile: no front's instance, still a
        // crash loop
        let dir = tempfile::tempdir().unwrap();
        let mut m = bare(&dir, FakeRunner::new());
        m.env.mkdir("/var/run/milkflint");
        m.tick(&bus).await;
        assert!(m.looping);
        assert_eq!(m.env.root.read_json(STATE).unwrap()["state"], "crash-loop");
        // both there, as the init starts them: none
        let reply = json!({ "milkflint-dnsfilter": { "instances": {
            "front": { "running": false }, "monitor": { "running": true, "pid": 7 },
        } } });
        assert!(!front_taken_away(Some(&reply)));
        assert!(front_taken_away(Some(
            &json!({ "milkflint-dnsfilter": { "instances": {} } })
        )));
        assert!(!front_taken_away(Some(&json!({}))));
        assert!(!front_taken_away(None));
    }

    /// A front's control socket that answers one ping with its status.
    fn answers_once(m: &Monitor<FakeRunner>) -> tokio::task::JoinHandle<()> {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        m.env.mkdir(model::FRONT_DIR);
        let listener = tokio::net::UnixListener::bind(m.env.root.path(model::CONTROL)).unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut prefix = [0_u8; mfdns_ctl::PREFIX_LEN];
            let _: usize = stream.read_exact(&mut prefix).await.unwrap();
            let mut body = vec![0_u8; mfdns_ctl::frame_len(prefix).unwrap()];
            let _: usize = stream.read_exact(&mut body).await.unwrap();
            assert_eq!(Request::decode(&body).unwrap(), Request::Ping);
            let status = Response::Status(mfdns_ctl::Status {
                uptime_secs: 1,
                index: Some(0xab),
                entries: 1,
                lists: 1,
                asked: 0,
                blocked: 0,
                paused_secs: 0,
                in_flight: 0,
                quarantined: None,
                dropped: mfdns_ctl::Dropped::default(),
            });
            stream.write_all(&status.encode()).await.unwrap();
        })
    }

    #[tokio::test]
    async fn a_front_is_killed_only_after_two_missed_pings_in_a_row() {
        let deleted = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (_fake, _system, bus) = procd(json!({}), &deleted).await;
        let dir = tempfile::tempdir().unwrap();
        let mut m = bare(&dir, FakeRunner::new());
        m.env.mkdir("/var/run/milkflint");
        m.zones_at = m.env.now();
        m.front = Some(answering());
        let killing = |m: &Monitor<FakeRunner>| {
            ran(m, "/usr/bin/logger -t dnsfilter the front did not answer").len()
        };
        let front =
            |m: &Monitor<FakeRunner>| m.front.as_ref().map(|f| (f.answered, f.missed)).unwrap();
        // no answer once: still answering, asked again soon
        m.tick(&bus).await;
        assert_eq!((front(&m), killing(&m)), ((true, true), 0));
        assert_eq!(m.next_look(), AWAY_TICK);
        // it answers then: as before
        let answering = answers_once(&m);
        m.tick(&bus).await;
        answering.await.unwrap();
        assert_eq!((front(&m), killing(&m)), ((true, false), 0));
        assert_eq!(m.next_look(), TICK);
        assert_eq!(m.index, Some(0xab));
        // two in a row: killed
        std::fs::remove_file(m.env.root.path(model::CONTROL)).unwrap();
        m.tick(&bus).await;
        assert_eq!((front(&m), killing(&m)), ((true, true), 0));
        m.tick(&bus).await;
        assert_eq!((front(&m).0, killing(&m)), (false, 1));
    }

    #[tokio::test]
    async fn the_tunnels_are_read_again_only_when_a_file_of_theirs_changes() {
        let dir = tempfile::tempdir().unwrap();
        let clock = FakeClock::new(1_800_000_000);
        let mut m = Monitor::new(Env {
            root: Root::at(dir.path()),
            runner: Arc::new(FakeRunner::new()),
            clock: Arc::new(clock.clone()),
        });
        // wg_out, its devices marked, "Use VPN's DNS" on: its forwarder runs
        write(
            &m,
            "/etc/config/network",
            "config interface 'wg_out'\n\toption proto 'wireguard'\n",
        );
        write(
            &m,
            "/etc/config/firewall",
            "config rule 'wg_out_mark_lan'\n\toption src 'lan'\n\toption target 'MARK'\n",
        );
        write(
            &m,
            "/etc/config/milkflint",
            "config vpn_client 'vpn_client'\n\toption use_vpn_dns '1'\n\tlist dns '10.66.0.1'\n",
        );
        m.tunnels().await;
        assert_eq!(m.zones.2.len(), 1);
        // what a read would put back, taken away: only a read shows here
        let read_again = |m: &mut Monitor<FakeRunner>| {
            let read = !m.zones.2.is_empty();
            m.zones.2.clear();
            read
        };
        assert!(read_again(&mut m));
        // nothing changed: not read
        m.tunnels().await;
        assert!(!read_again(&mut m));
        clock.advance(Duration::from_secs(5));
        m.tunnels().await;
        assert!(!read_again(&mut m));
        // a watcher's state file comes: read
        write(
            &m,
            "/var/run/milkflint/vpn-tunnel-wg_out.json",
            "{\"up\":true}",
        );
        m.tunnels().await;
        assert!(read_again(&mut m));
        // the monitor's own state beside it is none of theirs
        write(&m, STATE, "{}");
        m.tunnels().await;
        assert!(!read_again(&mut m));
        // a config committed, or a change saved and not committed: read
        write(
            &m,
            "/etc/config/network",
            "config interface 'wg_out'\n\toption proto 'wireguard'\n\n",
        );
        m.tunnels().await;
        assert!(read_again(&mut m));
        write(&m, "/tmp/.uci/dhcp", "dhcp.lan.ignore='0'\n");
        m.tunnels().await;
        assert!(read_again(&mut m));
        // A zone refresh no longer forces a tunnel reparse.
        clock.advance(Duration::from_secs(60));
        m.tunnels().await;
        assert!(!read_again(&mut m));
        clock.advance(Duration::from_secs(240));
        m.tunnels().await;
        assert!(read_again(&mut m));
        m.tunnels().await;
        assert!(!read_again(&mut m));
    }

    /// `path` under the monitor's pretend root, written with `bytes`.
    fn write_bytes(m: &Monitor<FakeRunner>, path: &str, bytes: &[u8]) {
        if let Some(dir) = std::path::Path::new(path).parent() {
            std::fs::create_dir_all(m.env.root.path(dir)).unwrap();
        }
        m.env.root.write_atomic(path, bytes, 0o644).unwrap();
    }

    #[test]
    fn unchanged_ticks_do_not_republish_and_missing_state_is_repaired() {
        let dir = tempfile::tempdir().unwrap();
        let clock = FakeClock::new(100);
        let mut m = Monitor::new(Env {
            root: Root::at(dir.path()),
            runner: Arc::new(FakeRunner::new()),
            clock: Arc::new(clock.clone()),
        });
        m.env.mkdir("/var/run/milkflint");
        m.write_state();
        let path = m.env.root.path(STATE);
        let original = stamp(&path);
        assert!(original.is_some());
        clock.advance(TICK);
        m.write_state();
        assert_eq!(stamp(&path), original);
        m.block = true;
        m.write_state();
        let state = m.env.root.read_json(STATE).unwrap();
        assert_eq!(state.get("at"), Some(&json!(105)));
        assert_eq!(state.get("fallback"), Some(&json!("block")));
        std::fs::remove_file(&path).unwrap();
        m.write_state();
        assert!(path.exists());
    }

    #[test]
    fn cached_retry_fires_once_and_tracks_replacements_and_removal() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = bare(&dir, FakeRunner::new());
        write(&m, UPDATE_STATE, r#"{"next_retry":101}"#);
        m.updates(100);
        assert_eq!(m.next_retry, Some(101));
        for now in [101, 102, 103] {
            m.updates(now);
        }
        assert_eq!(m.retried, Some(101));
        assert_eq!(ran(&m, TOOL).len(), 1);
        // A cached field is reused while the file's identity is unchanged.
        m.next_retry = Some(110);
        m.updates(104);
        assert_eq!(m.next_retry, Some(110));
        m.env
            .root
            .write_atomic(UPDATE_STATE, br#"{"next_retry":105}"#, 0o644)
            .unwrap();
        m.updates(104);
        assert_eq!(m.next_retry, Some(105));
        std::fs::remove_file(m.env.root.path(UPDATE_STATE)).unwrap();
        m.updates(105);
        assert_eq!((m.next_retry, m.retried), (None, Some(101)));
    }

    /// `path` under the monitor's pretend root, written.
    fn write(m: &Monitor<FakeRunner>, path: &str, text: &str) {
        write_bytes(m, path, text.as_bytes());
    }

    #[test]
    fn every_list_turned_off_is_a_change_of_lists() {
        let dir = tempfile::tempdir().unwrap();
        let m = monitor(&dir, None);
        let on = "config dnsfilter 'dnsfilter'\n\toption enabled '1'\n";
        let mine = "config dnsfilter_list 'mine'\n\toption enabled '1'\n\tlist url 'https://l.example/1'\n";
        let built = |lists: &[&str]| json!({ "index_lists": lists }).to_string();
        // the index has a list, none is turned on now
        write(&m, "/etc/config/milkflint", on);
        write(&m, UPDATE_STATE, &built(&["mine"]));
        assert!(m.lists_changed());
        // none in it either: nothing to do
        write(&m, UPDATE_STATE, &built(&[]));
        assert!(!m.lists_changed());
        std::fs::remove_file(m.env.root.path(UPDATE_STATE)).unwrap();
        assert!(!m.lists_changed());
        // one turned on and not built yet, then built
        write(&m, "/etc/config/milkflint", &format!("{on}{mine}"));
        assert!(m.lists_changed());
        write(&m, UPDATE_STATE, &built(&["mine"]));
        assert!(!m.lists_changed());
        // the filter off: no round
        write(&m, "/etc/config/milkflint", mine);
        write(&m, UPDATE_STATE, &built(&[]));
        assert!(!m.lists_changed());
    }

    #[tokio::test]
    async fn one_set_aside_alone_goes_too() {
        // set aside with no index before it: a new one built, then trusted
        let dir = tempfile::tempdir().unwrap();
        let mut m = monitor(&dir, Some("00000000000000ab"));
        std::fs::remove_file(m.env.root.path(model::INDEX_PREVIOUS)).unwrap();
        m.tidy(Some(0xab)).await;
        assert_eq!(left(&m), (false, false, 1));
    }
}
