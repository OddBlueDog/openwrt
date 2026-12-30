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
//!
//! It also writes who is filtered how (the policies) for the front, and,
//! while a choice goes by a device's address, follows the neighbour table's
//! changes, so that a device's new address has its profile at once.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use mfdns_ctl::{Request, Response};
use milkflint_core::fs::FileLock;
use milkflint_sys::netlink::{self, Heard, Neighbor, NeighbourEvents};
use milkflint_sys::signal::{ProcessHandle, Signal};
use milkflint_sys::uci::{self, CONFDIR, SAVEDIR};
use milkflint_sys::{Cmd, Root, Runner, vpn};
use milkflint_ubus::Bus;
use serde_json::{Value, json};
use tokio::signal::unix::{SignalKind, signal};

use super::env::Env;
use super::model::{self, AGH_TABLE, STATE, TABLE, UPDATE_STATE};
use super::policies::{self, Networks, Plan};
use super::update::{self, Sources};
use crate::addresses::Addresses;
use crate::apps::Catalog;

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
        let configs = vpn::CONFIGS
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
    /// It has read the policies as they are now.
    told: bool,
    pid: u32,
    /// When it was found, and [`Monitor`]'s other times, by the clock that
    /// NTP doesn't set: [`milkflint_sys::Host::steady`].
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
    /// A loaded redirect was flushed. Old DNS mappings can still be there.
    /// In blocking mode keep trying to put the redirect back.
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
    /// The front's settings are still to be written: they were changed, or
    /// could not be written last time.
    unsaved: bool,
    /// The settings could not be read last time.
    unread: bool,
    yielded: bool,
    block: bool,
    exits: Vec<i64>,
    looping: bool,
    /// The front was stopped on purpose (its ports changed).
    expected: bool,
    ports: String,
    /// They changed while no front was watched: one found at the next look
    /// may have started before that, with the old ones.
    ports_unseen: bool,
    index: Option<u64>,
    /// A build was asked for since the front started.
    asked_build: bool,
    /// What the lists turned on are made of, as the settings were last
    /// read (none while the filter is off), and what those of the last
    /// round were.
    chosen: Option<Sources>,
    given: Sources,
    /// A round was asked for since then: one that says nothing isn't asked
    /// for at every look.
    asked_chosen: bool,
    /// The retry last started, by the time it was due.
    retried: Option<i64>,
    update_stamp: Stamp,
    updated_index: Option<String>,
    next_retry: Option<i64>,
    /// The lists of the index in use, from the last round.
    indexed: Vec<String>,
    published: Option<Published>,
    /// Who is filtered how.
    plan: Plan,
    /// The choices there was no room for, as last logged.
    unapplied: Vec<String>,
    addresses: Addresses,
    networks: Networks,
    neighbours: fn() -> Vec<Neighbor>,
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
            unsaved: false,
            unread: false,
            yielded: false,
            block: false,
            exits: Vec::new(),
            looping: false,
            expected: false,
            ports: String::new(),
            ports_unseen: false,
            index: None,
            asked_build: false,
            chosen: None,
            given: Sources::new(),
            asked_chosen: false,
            retried: None,
            update_stamp: None,
            updated_index: None,
            next_retry: None,
            indexed: Vec::new(),
            published: None,
            plan: Plan::default(),
            unapplied: Vec::new(),
            addresses: Addresses::default(),
            networks: Networks::default(),
            neighbours: netlink::all_neighbors,
        }
    }

    /// Who is filtered how, from the config and what Device control says
    /// of the apps now; and their devices' addresses.
    async fn replan(&mut self) {
        // settings that can't be read don't say that nobody is filtered
        if uci::unreadable(&self.env.root, &["milkflint"]).is_some() {
            return;
        }
        let milkflint = self.env.uci("milkflint");
        let catalog = model::catalog(&self.env.root.read_or_empty(model::CATALOG));
        self.plan = Plan::new(
            policies::groups(milkflint.as_ref(), &self.env.kept()),
            &model::wanted(milkflint.as_ref(), &catalog),
            model::everyones(milkflint.as_ref()),
            &catalog,
        )
        .with_apps(&Catalog::load(&self.env.root));
        self.addresses.retain(|mac| self.plan.has(mac));
        self.scan();
        // apps take a place only while they are blocked: the last may go at
        // any hour, not only with a change of settings
        let unapplied: Vec<String> = self
            .plan
            .unapplied()
            .into_iter()
            .map(str::to_owned)
            .collect();
        if unapplied != self.unapplied && !unapplied.is_empty() {
            let message = format!(
                "no room for the filtering of its own of {}: there is room for {}",
                unapplied.join(", "),
                policies::GROUPS_MAX
            );
            self.env.log(&message).await;
        }
        self.unapplied = unapplied;
    }

    /// The settings again: the front's file, the schedule, the zones; the
    /// crash-loop guard starts afresh.
    async fn reread(&mut self, bus: &Bus) {
        self.read_settings().await;
        self.zones_at = i64::MIN;
        self.zones(bus).await;
        self.unsaved = true;
        self.tunnels().await;
        self.exits.clear();
        self.looping = false;
        self.refresh_update();
        self.publish().await;
        self.tick(bus).await;
    }

    /// What the settings say to the monitor itself. Ones that can't be read
    /// change nothing, and every look tries them again.
    async fn read_settings(&mut self) {
        self.unread = uci::unreadable(&self.env.root, &["milkflint"]).is_some();
        if self.unread {
            return;
        }
        let milkflint = self.env.uci("milkflint");
        self.block = model::blocks_when_down(milkflint.as_ref());
        self.replan().await;
        self.env.sync_schedule(true).await;
        self.chosen = update::chosen(&self.env.root, milkflint.as_ref());
        self.asked_chosen = false;
    }

    /// The groups' devices' addresses, from the whole neighbour table.
    fn scan(&mut self) {
        if self.plan.follows() {
            let neighbours = (self.neighbours)();
            let _: bool = self.addresses.learn(&neighbours, |mac| self.plan.has(mac));
        }
    }

    /// What the neighbour table's socket said: true while it can be listened
    /// to.
    async fn heard(&mut self, heard: std::io::Result<Heard>) -> bool {
        match heard {
            Ok(Heard::Changed(neighbours)) => {
                if self.addresses.learn(&neighbours, |mac| self.plan.has(mac)) {
                    self.publish().await;
                }
                true
            }
            Ok(Heard::Lost) => {
                self.scan();
                self.publish().await;
                true
            }
            Err(_) => false,
        }
    }

    /// The policies' file written again where it is not what it should be
    /// (the choices or the addresses changed, or the file did), and the
    /// front told.
    async fn publish(&mut self) {
        let policies = self
            .plan
            .policies(&self.addresses, &self.networks, &self.indexed)
            .encode();
        let there = self.env.root.read_bytes(model::POLICIES).ok().flatten();
        if there.as_ref() != Some(&policies) {
            self.env.root.mkdir_all(model::SETTINGS_DIR);
            let written = self
                .env
                .root
                .write_atomic(model::POLICIES, &policies, 0o644);
            if let (Ok(()), Some(front)) = (written, &mut self.front) {
                front.told = false;
            }
        }
        self.tell().await;
    }

    /// Has an answering front read the policies, until it has. One that
    /// isn't answering yet reads them at its start, or here once it does.
    async fn tell(&mut self) {
        if let Some(front) = self.front.as_mut().filter(|f| f.answered && !f.told) {
            let told = self.env.ask(&Request::ReloadPolicies, PING_WITHIN).await;
            front.told = told == Some(Response::Done);
        }
    }

    /// The lists turned on are not the ones the last round was given
    /// (chosen on the page since, or made of something else, or none built
    /// yet): a round is due now, not at the next scheduled time. Every list
    /// turned off is a change too: the round takes them out of the index.
    /// What came of that round doesn't count: a list that fails has its
    /// retries.
    fn lists_changed(&self) -> bool {
        self.chosen.as_ref().is_some_and(|now| *now != self.given)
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
    /// ports changed, and else, with `reload`, told to read them again. Not
    /// written, they are tried again at the next look.
    async fn settings(&mut self, reload: bool) {
        let written = self.env.write_settings(&self.zones.2);
        self.unsaved = written.is_none();
        let Some(ports) = written else {
            return;
        };
        let changed = !self.ports.is_empty() && ports != self.ports;
        self.ports = ports;
        if changed {
            self.ports_unseen = self.front.is_none();
            self.start_again().await;
        } else if reload && self.front.is_some() {
            let _: Option<Response> = self.env.ask(&Request::Reload, PING_WITHIN).await;
        }
    }

    /// The front, if one is watched, stopped for procd to start it with the
    /// ports its settings have now.
    async fn start_again(&mut self) {
        if let Some(front) = &mut self.front {
            self.env
                .log("the front's ports changed: starting it again")
                .await;
            self.expected = true;
            send(front.pid, Signal::Term);
            // stopping, not hung: its end comes by its pidfd
            front.answered = false;
            front.missed = false;
            front.since = self.env.steady();
        }
    }

    /// Whether the table should be loaded now.
    fn wanted(&self) -> bool {
        let answering = self.front.as_ref().is_some_and(|f| f.answered);
        !self.looping && !self.yielded && (answering || (self.block && self.table != Table::Gone))
    }

    fn filter_ports() -> std::ops::RangeInclusive<u16> {
        let first = model::FRONT_PORT;
        first..=first.saturating_add(u16::from(vpn::MAX_SLOT))
    }

    /// Loads, replaces or deletes the table as [`Self::wanted`] says.
    async fn apply(&mut self) {
        use crate::redirect::{Previous, handover};

        if self.wanted() {
            if matches!(&self.table, Table::Loaded(zones) if *zones == self.zones) {
                return;
            }
            let text = model::ruleset(&self.zones.0, &self.zones.1, &self.zones.2);
            self.env.root.mkdir_all("/var/run/milkflint");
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
            if self.env.succeeds(cmd).await {
                let old = if self.table == Table::Gone {
                    Previous::Dnsmasq
                } else {
                    Previous::Both(Self::filter_ports())
                };
                handover(&self.env.root, old).await;
                self.table = Table::Loaded(self.zones.clone());
            }
        } else if self.table != Table::Gone {
            let cmd = Cmd::new(NFT).args(["destroy", "table", "inet", TABLE]);
            self.table = if self.env.succeeds(cmd).await {
                handover(&self.env.root, Previous::Filter(Self::filter_ports())).await;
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
        let now = self.env.steady();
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
    /// at once. The front is started again when they change its ports; until
    /// its settings have them, no lookup is sent to those ports.
    async fn tunnels(&mut self) {
        let unsaved = self.unsaved;
        if !self.tunnels_due() && !unsaved {
            return;
        }
        // (one that can't be read doesn't say that there are none)
        let tunnels = if uci::unreadable(&self.env.root, &vpn::CONFIGS).is_some() {
            self.zones.2.clone()
        } else {
            self.env.tunnels()
        };
        if tunnels != self.zones.2 || unsaved {
            let before = core::mem::replace(&mut self.zones.2, tunnels);
            if unsaved || !self.ports.is_empty() {
                self.settings(unsaved).await;
            }
            if self.unsaved {
                self.zones.2 = before;
            }
        }
    }

    /// Whether the tunnels are to be read again: reading them parses five
    /// configs, most of a look's work, though they seldom change. A file
    /// they come from is not as it was at the last read, or five minutes have
    /// passed. Looked at before they are read, so a file that changes
    /// meanwhile has them read again at the next look.
    fn tunnels_due(&mut self) -> bool {
        let now = self.env.steady();
        let due = self.tunnels_from.changed(&self.env.root)
            || now.saturating_sub(self.tunnels_at) >= TUNNELS_EVERY_S;
        if due {
            self.tunnels_at = now;
        }
        due
    }

    /// The zones, and whether AdGuard Home's table is there, every minute.
    async fn zones(&mut self, bus: &Bus) {
        let now = self.env.steady();
        if now.saturating_sub(self.zones_at) < ZONES_EVERY_S {
            return;
        }
        // netifd not answering (it is being started again), or a config that
        // can't be read, says nothing about the zones: they stay, and it is
        // asked again at the next look
        if uci::unreadable(&self.env.root, &["firewall"]).is_none()
            && let Some(interfaces) = crate::redirect::interfaces(bus).await
        {
            self.zones_at = now;
            let (home, intercept) =
                crate::redirect::zone_devices(self.env.uci("firewall").as_ref(), &interfaces);
            self.zones.0 = home;
            self.zones.1 = intercept;
            let devices = netlink::ifnames(&self.env.root);
            self.networks = Networks::new(&interfaces, |name| {
                devices
                    .iter()
                    .find(|(_, device)| *device == name)
                    .and_then(|(index, _)| u32::try_from(*index).ok())
            });
        }
        // and what an event may have missed
        self.scan();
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
            // A flush does not release the clients' existing UDP mappings.
            // Remember the old listener until apply completes the handover.
            self.table = if matches!(self.table, Table::Loaded(_) | Table::Lost) {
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
        if self.unread {
            self.read_settings().await;
        }
        self.zones(bus).await;
        self.tunnels().await;
        let now = self.env.steady();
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
                    told: false,
                });
            // one that isn't there yet will read the settings as they are
            if reply.is_some() && core::mem::take(&mut self.ports_unseen) {
                self.start_again().await;
            }
        }
        // the index the front says it serves, if it answers this look
        let mut serving = None;
        if let Some(front) = &mut self.front {
            match self.env.ask(&Request::Ping, PING_WITHIN).await {
                // one told to stop may answer still: its ports are the old
                // ones
                Some(Response::Status(status)) if !self.expected => {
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
                    send(front.pid, Signal::Kill);
                }
                _ => {}
            }
        }
        self.tidy(serving).await;
        // before the redirect: no lookup is sent to a front that doesn't
        // yet know who is asking
        self.publish().await;
        self.apply().await;
        self.updates(self.env.now());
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
        let unneeded =
            model::beside_unneeded(true, root.exists(model::INDEX_LOADING), serving, index);
        // one not there is gone already
        let deleted = beside
            .iter()
            .filter(|path| unneeded && std::fs::remove_file(root.path(path)).is_ok())
            .count();
        drop(lock);
        if deleted > 0 {
            self.env
                .log("the new index is trusted: the one before it and any set aside are deleted")
                .await;
        }
    }

    /// A build when the front answers without an index (the first since
    /// the router started, or one set aside) or the lists are others than
    /// the last round's, and a round's retry when it is due: each a round
    /// of its own, started and left to run. A round under way has the lists
    /// it began with, and would keep another from running: it is waited
    /// for.
    fn updates(&mut self, now: i64) {
        self.refresh_update();
        let answering = self.front.as_ref().is_some_and(|f| f.answered);
        let unbuilt = answering && self.index.is_none() && !self.asked_build;
        let changed =
            self.lists_changed() && !self.asked_chosen && !update::round_under_way(&self.env.root);
        if !self.looping && (unbuilt || changed) {
            self.asked_build |= unbuilt;
            self.asked_chosen |= changed;
            self.start_round("now");
        } else if let Some(due) = self.next_retry
            && model::retry_due(due, now)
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
        self.indexed = update
            .as_ref()
            .and_then(|s| serde_json::from_value(s.get("index_lists")?.clone()).ok())
            .unwrap_or_default();
        self.given = update::given(update.as_ref());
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
        // a look cut short may have had nft load it
        self.table = Table::Left;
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

/// The next of the neighbour table's changes; never, with nothing listening.
async fn next_heard(events: &mut Option<NeighbourEvents>) -> std::io::Result<Heard> {
    match events {
        Some(events) => events.next().await,
        None => std::future::pending().await,
    }
}

/// Sends the front `signal`; nothing to do where it has ended.
fn send(pid: u32, signal: Signal) {
    drop(ProcessHandle::open(pid).and_then(|front| front.signal(signal)));
}

/// Waits for the watched front to end; never, if there is none.
async fn front_end(pid: Option<u32>) {
    let ended = match pid.map(ProcessHandle::open) {
        Some(Ok(front)) => front.exited().await.is_ok(),
        // one that can't be opened is gone already
        other => other.is_some(),
    };
    if !ended {
        std::future::pending::<()>().await;
    }
}

/// The monitor, until `stop`.
pub async fn run(bus: &Bus, stop: impl Future<Output = ()>) {
    watch(Monitor::new(Env::system()), bus, stop).await;
}

/// `m` at work until `stop`.
async fn watch<R: Runner>(mut m: Monitor<R>, bus: &Bus, stop: impl Future<Output = ()>) {
    // whatever it is doing: a look waits on ubus, for a minute when it is
    // away; procd kills what hasn't stopped after five seconds, and the
    // redirect would stay
    tokio::select! {
        () = stop => {}
        () = work(&mut m, bus) => {}
    }
    m.stop().await;
}

/// The monitor's looks, and what comes between them, for good.
async fn work<R: Runner>(m: &mut Monitor<R>, bus: &Bus) {
    // SIGHUP first: its default would end the process
    let mut hup = signal(SignalKind::hangup()).ok();
    // Device control's service: who is kept from which apps has changed
    let mut apps = signal(SignalKind::user_defined1()).ok();
    // a front already running (this monitor started again by procd) keeps
    // the ports it opened: a tunnel's that changed meanwhile would be
    // redirected to a port it never opened
    m.ports = m.running_ports();
    m.reread(bus).await;
    // the wait for the front's end, made once for each front watched
    let mut watching = None;
    let mut end: Pin<Box<dyn Future<Output = ()> + Send>> = Box::pin(std::future::pending());
    // the neighbour table's changes, listened to only while a choice goes by
    // a device's address
    let mut events = None;
    // the socket failed: not opened again before the next look, so that a
    // failure that stays can't spin the loop
    let mut deaf = false;
    // when the last look was: events between two don't put the next off
    let mut looked = tokio::time::Instant::now();
    loop {
        if deaf || !m.plan.follows() {
            events = None;
        } else if events.is_none() {
            events = NeighbourEvents::open().ok();
            // what changed before anyone listened
            m.scan();
            m.publish().await;
        }
        let pid = m.front.as_ref().map(|f| f.pid);
        if pid != watching {
            watching = pid;
            end = Box::pin(front_end(pid));
        }
        let next = looked.checked_add(m.next_look()).unwrap_or(looked);
        tokio::select! {
            () = &mut end => {
                watching = None;
                end = Box::pin(std::future::pending());
                if m.ended().await {
                    m.stop_respawning(bus).await;
                }
            }
            Some(()) = async { hup.as_mut()?.recv().await } => {
                m.reread(bus).await;
                looked = tokio::time::Instant::now();
            }
            Some(()) = async { apps.as_mut()?.recv().await } => {
                m.replan().await;
                m.publish().await;
            }
            heard = next_heard(&mut events) => deaf = !m.heard(heard).await,
            () = tokio::time::sleep_until(next) => {
                m.tick(bus).await;
                looked = tokio::time::Instant::now();
                deaf = false;
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::shadow_unrelated, reason = "tests")]
mod tests {
    use std::sync::Arc;

    use milkflint_sys::{FakeClock, FakeRunner, Host, Output, SystemClock};
    use milkflint_ubus::testing::FakeUbusd;
    use milkflint_ubus::{ArgType, Call, HandlerError, Object, Policy};
    use tokio::io::AsyncWriteExt as _;
    use tokio::net::UnixListener;

    use super::super::model::Why;
    use super::super::service::tests::{request, status};
    use super::super::update::tests::{another_round, built, router, with_builder};
    use super::super::update::{Ended, round};
    use super::*;
    use crate::tests::{full_flash, served, signal_self, until};

    const KID: &str = "config person 'devctl_kid1'\n\toption safesearch '1'\n\
        \tlist device '02:00:00:00:00:02'\n";

    fn kids_neighbour(address: &str) -> Neighbor {
        Neighbor {
            family: 2,
            ifindex: 3,
            state: 2,
            dst: Some(address.parse().unwrap()),
            lladdr: Some(vec![2, 0, 0, 0, 0, 2]),
            confirmed: None,
        }
    }

    /// The policies as the front would read them.
    fn policies_of(m: &Monitor<FakeRunner>) -> mfdns_ctl::Policies {
        let file = m.env.root.read_bytes(model::POLICIES).unwrap().unwrap();
        mfdns_ctl::Policies::decode(mfdns_ctl::body(&file).unwrap()).unwrap()
    }

    /// A front at the control socket, answering a ping with its status and
    /// every other request with "done"; what it was asked, pings aside,
    /// comes back on the channel.
    fn listening(m: &Monitor<FakeRunner>) -> tokio::sync::mpsc::UnboundedReceiver<Request> {
        let (heard, asked) = tokio::sync::mpsc::unbounded_channel();
        m.env.root.mkdir_all(model::FRONT_DIR);
        let listener = UnixListener::bind(m.env.root.path(model::CONTROL)).unwrap();
        let _task = tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let answer = match request(&mut stream).await {
                    Request::Ping => status(0xab),
                    other => {
                        // no one may be listening any more
                        drop(heard.send(other));
                        Response::Done
                    }
                };
                stream.write_all(&answer.encode()).await.unwrap();
            }
        });
        asked
    }

    #[tokio::test]
    async fn a_devices_new_address_is_in_the_policies_at_once_and_the_front_told_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = monitor(&dir, None);
        let milkflint = uci::Package::parse("milkflint", KID).unwrap();
        m.plan = Plan::new(
            policies::groups(Some(&milkflint), &std::collections::BTreeMap::new()),
            &[],
            std::collections::BTreeSet::new(),
            &[],
        );
        let mut asked = listening(&m);
        m.front = Some(Watched {
            told: false,
            pid: 1,
            since: 0,
            answered: false,
            missed: false,
        });
        m.neighbours = || vec![kids_neighbour("192.168.1.20")];
        m.scan();
        m.publish().await;
        // not answering yet: written for its start, and not asked
        assert_eq!(policies_of(&m).clients.len(), 1);
        assert!(asked.try_recv().is_err());
        m.front.as_mut().unwrap().answered = true;
        m.publish().await;
        assert_eq!(asked.try_recv(), Ok(Request::ReloadPolicies));
        // nothing new: nothing written, nothing asked
        m.publish().await;
        assert!(asked.try_recv().is_err());
        // a temporary address the neighbour table hears of
        let changed = Heard::Changed(vec![kids_neighbour("2001:db8::2")]);
        assert!(m.heard(Ok(changed.clone())).await);
        assert_eq!(policies_of(&m).clients.len(), 2);
        assert_eq!(asked.try_recv(), Ok(Request::ReloadPolicies));
        assert!(m.heard(Ok(changed)).await);
        assert!(asked.try_recv().is_err());
        // events lost: the table read again
        m.neighbours = || vec![kids_neighbour("192.168.1.30")];
        assert!(m.heard(Ok(Heard::Lost)).await);
        assert_eq!(policies_of(&m).clients.len(), 3);
        assert_eq!(asked.try_recv(), Ok(Request::ReloadPolicies));
        // a socket that fails is given up
        assert!(!m.heard(Err(std::io::ErrorKind::Other.into())).await);
    }

    #[tokio::test]
    async fn a_policies_file_damaged_or_gone_is_written_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = monitor(&dir, None);
        m.publish().await;
        let right = policies_of(&m);
        let mut asked = listening(&m);
        m.front = Some(Watched {
            told: true,
            pid: 1,
            since: 0,
            answered: true,
            missed: false,
        });
        m.publish().await;
        assert!(asked.try_recv().is_err());
        let path = m.env.root.path(model::POLICIES);
        std::fs::write(&path, b"cut sh").unwrap();
        m.publish().await;
        assert_eq!(policies_of(&m), right);
        assert_eq!(asked.try_recv(), Ok(Request::ReloadPolicies));
        std::fs::remove_file(&path).unwrap();
        m.publish().await;
        assert_eq!(policies_of(&m), right);
        assert_eq!(asked.try_recv(), Ok(Request::ReloadPolicies));
    }

    #[tokio::test]
    async fn choices_there_is_no_room_for_are_logged_whenever_they_change() {
        const MAX: usize = policies::GROUPS_MAX;
        let dir = tempfile::tempdir().unwrap();
        let mut m = monitor(&dir, None);
        let people: Vec<String> = (0..MAX + 2)
            .map(|n| {
                format!("config person 'devctl_k{n:03}'\n\tlist device '02:00:00:00:01:{n:02}'\n")
            })
            .collect();
        m.env.root.mkdir_all("/etc/config");
        m.env
            .root
            .write_atomic("/etc/config/milkflint", people.concat().as_bytes(), 0o644)
            .unwrap();
        // apps blocked at some hour for this many, with no change of
        // settings; and the lines logged by then
        for (people, lines) in [
            (MAX, 0),
            (MAX + 1, 1),
            (MAX + 1, 1),
            (MAX + 2, 2),
            (1, 2),
            (MAX + 2, 3),
        ] {
            let kept: crate::apps::KeptFile = (0..people)
                .map(|n| {
                    let kept = crate::apps::Kept {
                        apps: 1,
                        ..Default::default()
                    };
                    (format!("devctl_k{n:03}"), kept)
                })
                .collect();
            let file = serde_json::to_vec(&kept).unwrap();
            m.env
                .root
                .write_atomic(crate::apps::KEPT_PATH, &file, 0o644)
                .unwrap();
            m.replan().await;
            let ran = m.env.runner.seen();
            let logged = ran.iter().map(Cmd::display);
            let logged = logged.filter(|line| line.contains("no room for"));
            assert_eq!(logged.count(), lines, "{people}");
        }
        // settings that can't be read take nobody's filtering away
        assert!(m.plan.follows());
        write(&m, "/etc/config/milkflint", "config 'half\n");
        m.replan().await;
        assert!(m.plan.follows());
    }

    #[tokio::test]
    async fn without_a_choice_the_policies_are_empty_and_nothing_is_followed() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = monitor(&dir, None);
        m.neighbours = || vec![kids_neighbour("192.168.1.20")];
        m.scan();
        m.publish().await;
        assert!(!m.plan.follows());
        assert_eq!(policies_of(&m), mfdns_ctl::Policies::default());
    }

    /// A monitor on a pretend router with the front's directory holding
    /// the index in use, the one before it and one set aside, and the
    /// last round's index `updated`.
    fn monitor(dir: &tempfile::TempDir, updated: Option<&str>) -> Monitor<FakeRunner> {
        let env = Env(Host::new(
            Root::at(dir.path()),
            FakeRunner::new(),
            SystemClock,
        ));
        env.root.mkdir_all(model::FRONT_DIR);
        env.root.mkdir_all("/var/run/milkflint");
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
        Monitor::new(Env(Host::new(Root::at(dir.path()), runner, SystemClock)))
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

    /// netifd, answering while `up`.
    fn netifd(up: &Arc<std::sync::atomic::AtomicBool>) -> Object {
        let up = Arc::clone(up);
        Object::new("network.interface").method("dump", &[], move |_c: Call, (): ()| {
            let answers = up.load(std::sync::atomic::Ordering::SeqCst);
            async move {
                if answers {
                    let lan = json!({ "interface": "lan", "up": true, "l3_device": "br-lan" });
                    Ok(json!({ "interface": [lan] }))
                } else {
                    Err(HandlerError::new(
                        milkflint_ubus::Status::NoData,
                        "starting",
                    ))
                }
            }
        })
    }

    /// `network restart` ends netifd and reloads the monitor at once.
    #[tokio::test]
    async fn the_redirect_stays_while_netifd_does_not_answer() {
        let dir = tempfile::tempdir().unwrap();
        let load = "/usr/sbin/nft -f";
        let runner = FakeRunner::new()
            .answer(load, Output::ok(""))
            .answer(load, Output::ok(""));
        let mut m = bare(&dir, runner);
        write(
            &m,
            "/etc/config/firewall",
            "config zone\n\toption name 'lan'\n\tlist network 'lan'\n\toption input 'ACCEPT'\n",
        );
        let up = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (_fake, _system, bus) = served(vec![netifd(&up)]).await;
        m.front = Some(answering());
        m.zones(&bus).await;
        m.apply().await;
        let covered = (vec!["br-lan".to_owned()], Vec::new(), Vec::new());
        assert_eq!(m.table, Table::Loaded(covered.clone()));

        up.store(false, std::sync::atomic::Ordering::SeqCst);
        m.zones_at = i64::MIN;
        m.zones(&bus).await;
        m.apply().await;
        assert_eq!(m.table, Table::Loaded(covered.clone()));
        assert_eq!(ran(&m, load).len(), 1);
        // and it is asked again at the next look, not in a minute
        up.store(true, std::sync::atomic::Ordering::SeqCst);
        m.zones.0.clear();
        m.zones(&bus).await;
        assert_eq!(m.zones, covered);

        // nor does a firewall config that can't be read say anything of them
        write(&m, "/etc/config/firewall", "config 'half\n");
        m.zones_at = i64::MIN;
        m.zones(&bus).await;
        assert_eq!(m.zones, covered);
    }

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
            told: true,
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
    async fn a_flush_at_fallback_still_releases_the_old_listener_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = bare(&dir, FakeRunner::new().answer(DELETE, Output::ok("")));
        m.block = false;
        m.table = Table::Loaded(m.zones.clone());
        for _ in 0..2 {
            assert!(!m.seen_tables(Some("table inet fw4\n")));
            assert_eq!(m.table, Table::Lost);
        }
        m.apply().await;
        m.apply().await;
        assert_eq!(m.table, Table::Gone);
        assert_eq!(ran(&m, "/usr/sbin/nft"), [DELETE]);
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

    /// A monitor that starts beside a front started before a tunnel came:
    /// the tunnel's port isn't open, and its devices' lookups would go
    /// nowhere.
    #[tokio::test]
    async fn a_new_monitor_starts_a_front_with_other_ports_again() {
        const PID: u32 = 99_999_999;
        let deleted = Arc::new(std::sync::Mutex::new(Vec::new()));
        let list = json!({ "milkflint-dnsfilter": { "instances": {
            "front": { "running": true, "pid": PID },
        } } });
        let (_fake, _system, bus) = procd(list, &deleted).await;
        let dir = tempfile::tempdir().unwrap();
        let again = |env: &Env<FakeRunner>| {
            let ran = env.runner.seen();
            let line = "/usr/bin/logger -t dnsfilter the front's ports changed";
            ran.iter().filter(|c| c.display().starts_with(line)).count()
        };
        let m = bare(&dir, FakeRunner::new());
        m.env.root.mkdir_all("/var/run/milkflint");
        write(&m, &format!("/proc/{PID}/comm"), "milkflint-dns\n");
        let started = model::front_config(None, None, None, &[]);
        write_bytes(&m, model::SETTINGS, &started.encode());
        tunnel_comes(&m);
        let _asked = listening(&m);
        let env = Env(m.env.0.clone());
        let looked = || until(|| env.root.exists(STATE));
        at_work(m, &bus, looked()).await;
        assert_eq!(again(&env), 1);
        // the next one finds the ports as they are: left alone
        at_work(Monitor::new(Env(env.0.clone())), &bus, looked()).await;
        assert_eq!(again(&env), 1);
        // no file, or not settings: nothing known
        let dir = tempfile::tempdir().unwrap();
        let m = bare(&dir, FakeRunner::new());
        assert_eq!(m.running_ports(), "");
        write_bytes(&m, model::SETTINGS, b"garbage");
        assert_eq!(m.running_ports(), "");
    }

    /// One told to stop may still answer: no lookup is sent to the ports
    /// it hasn't open.
    #[tokio::test]
    async fn a_front_that_is_stopping_does_not_count_as_answering() {
        let (_fake, _system, bus) = served(Vec::new()).await;
        let dir = tempfile::tempdir().unwrap();
        let mut m = bare(&dir, FakeRunner::new());
        m.env.root.mkdir_all("/var/run/milkflint");
        "5470:53".clone_into(&mut m.ports);
        m.front = Some(answering());
        tunnel_comes(&m);
        let _asked = listening(&m);
        m.tick(&bus).await;
        assert!(m.expected && !m.front.as_ref().unwrap().answered);
        assert_eq!(ran(&m, "/usr/sbin/nft -f"), Vec::<String>::new());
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
        served(vec![service]).await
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
        m.env.root.mkdir_all("/var/run/milkflint");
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
        m.env.root.mkdir_all(model::FRONT_DIR);
        let listener = UnixListener::bind(m.env.root.path(model::CONTROL)).unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            assert_eq!(request(&mut stream).await, Request::Ping);
            stream.write_all(&status(0xab).encode()).await.unwrap();
        })
    }

    #[tokio::test]
    async fn a_front_is_killed_only_after_two_missed_pings_in_a_row() {
        let deleted = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (_fake, _system, bus) = procd(json!({}), &deleted).await;
        let dir = tempfile::tempdir().unwrap();
        let mut m = bare(&dir, FakeRunner::new());
        m.env.root.mkdir_all("/var/run/milkflint");
        m.zones_at = m.env.steady();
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

    /// At a start of the router NTP sets the clock on by months, back when it
    /// was wrong: neither says anything about how long a front has taken.
    #[tokio::test]
    async fn a_clock_step_neither_ends_a_starting_front_nor_stops_the_looks() {
        let deleted = Arc::new(std::sync::Mutex::new(Vec::new()));
        let front = json!({ "milkflint-dnsfilter": { "instances": {
            "front": { "running": true, "pid": 7 },
        } } });
        let (_fake, _system, bus) = procd(front, &deleted).await;
        let dir = tempfile::tempdir().unwrap();
        let clock = FakeClock::new(1_800_000_000);
        let mut m = Monitor::new(Env(Host::new(
            Root::at(dir.path()),
            FakeRunner::new(),
            clock.clone(),
        )));
        m.env.root.mkdir_all("/var/run/milkflint");
        write(&m, "/proc/7/comm", "dnsfilterd\n");
        let kills = |m: &Monitor<FakeRunner>| {
            ran(m, "/usr/bin/logger -t dnsfilter the front did not answer").len()
        };
        m.front = Some(Watched {
            answered: false,
            ..answering()
        });
        m.tick(&bus).await;
        clock.set_wall(1_830_000_000);
        clock.advance(Duration::from_secs(5));
        m.tick(&bus).await;
        assert_eq!(kills(&m), 0, "it started 5 s ago");
        clock.advance(Duration::from_secs(5));
        m.tick(&bus).await;
        assert_eq!(kills(&m), 1, "10 s are enough");

        // back by a year: the looks, and the count of its ends, go on
        clock.set_wall(1_798_000_000);
        assert!(!m.tunnels_due());
        clock.advance(Duration::from_secs(300));
        assert!(m.tunnels_due());
        m.exits.clear();
        assert!(!m.ended().await);
        clock.set_wall(1_700_000_000);
        clock.advance(Duration::from_secs(61));
        assert!(!m.ended().await);
        clock.advance(Duration::from_secs(61));
        assert!(!m.ended().await, "one a minute is no crash loop");
    }

    #[tokio::test]
    async fn the_tunnels_are_read_again_only_when_a_file_of_theirs_changes() {
        let dir = tempfile::tempdir().unwrap();
        let clock = FakeClock::new(1_800_000_000);
        let mut m = Monitor::new(Env(Host::new(
            Root::at(dir.path()),
            FakeRunner::new(),
            clock.clone(),
        )));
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
        let there = m.zones.2.clone();
        // a config that can't be read doesn't say that there are none
        for config in vpn::CONFIGS {
            let path = format!("/etc/config/{config}");
            let good = m.env.root.read_or_empty(&path);
            write(&m, &path, &format!("{good}config 'half\n"));
            m.tunnels().await;
            assert_eq!(m.zones.2, there, "{config}");
            write(&m, &path, &good);
            // mended by hand: read
            m.zones.2.clear();
            m.tunnels().await;
            assert_eq!(m.zones.2, there, "{config}");
        }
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
        let mut m = Monitor::new(Env(Host::new(
            Root::at(dir.path()),
            FakeRunner::new(),
            clock.clone(),
        )));
        m.env.root.mkdir_all("/var/run/milkflint");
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

    /// Without a battery the clock may be set back a long way, to a day on
    /// which the retry is still far off.
    #[test]
    fn a_retry_is_not_put_off_by_a_clock_set_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = bare(&dir, FakeRunner::new());
        write(&m, UPDATE_STATE, r#"{"next_retry":1003600}"#);
        // failed at 1 000 000, for the second time: an hour to wait
        m.updates(1_000_000);
        assert_eq!(ran(&m, TOOL).len(), 0);
        // the clock is set back a day
        for now in 913_600..913_603 {
            m.updates(now);
        }
        assert_eq!(ran(&m, TOOL), [format!("{TOOL} update retry")]);
    }

    /// `path` under the monitor's pretend root, written.
    fn write(m: &Monitor<FakeRunner>, path: &str, text: &str) {
        write_bytes(m, path, text.as_bytes());
    }

    /// A monitor on a pretend router with the filter on and one list, its
    /// front answering, and a round of the update tool made for that list.
    async fn updated(dir: &tempfile::TempDir) -> (FakeUbusd, Bus, Monitor<FakeRunner>) {
        let deleted = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (fake, _system, bus) = procd(json!({}), &deleted).await;
        let env = router(dir, 1, 900_000, FakeRunner::new());
        let mut m = Monitor::new(env);
        m.reread(&bus).await;
        assert_eq!(rounds(&m), 1, "none built yet");
        made(&m, &[Some(9)], Why::Now).await;
        looks(&mut m, &bus).await;
        assert_eq!(rounds(&m), 1);
        (fake, bus, m)
    }

    /// A config that can't be read (one edited by hand and broken) says
    /// nothing: what was chosen goes on, and is followed again once it can.
    #[tokio::test]
    async fn settings_that_cannot_be_read_change_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (_fake, bus, mut m) = updated(&dir).await;
        let on = |options: &str| {
            format!("config dnsfilter 'dnsfilter'\n\toption enabled '1'\n{options}{FIRST}")
        };
        let milkflint = "/etc/config/milkflint";
        let strict = on("\toption fallback 'block'\n\toption mode 'observe'\n");
        let dhcp = "config dnsmasq\n\toption port '5353'\n";
        write(&m, milkflint, &strict);
        write(&m, "/etc/config/dhcp", dhcp);
        m.reread(&bus).await;
        let now = |m: &Monitor<FakeRunner>| {
            let root = &m.env.root;
            let settings = root.read_bytes(model::SETTINGS).unwrap();
            let crontab = root.read_or_empty(crate::crontab::CRONTAB);
            (settings, crontab, m.block, m.chosen.clone())
        };
        let before = now(&m);
        assert!(before.1.contains("update scheduled") && before.2);
        for (path, good) in [(milkflint, strict.as_str()), ("/etc/config/dhcp", dhcp)] {
            write(&m, path, &format!("{good}config 'half\n"));
            m.reread(&bus).await;
            looks(&mut m, &bus).await;
            assert_eq!(now(&m), before, "{path}");
            write(&m, path, good);
        }
        write(&m, milkflint, &format!("{strict}config 'half\n"));
        m.reread(&bus).await;
        // mended, with nothing to say so
        write(&m, milkflint, &on("\toption schedule 'never'\n"));
        m.tick(&bus).await;
        let after = now(&m);
        assert_ne!(after.0, before.0);
        assert_eq!((after.1.as_str(), after.2), ("", false));
    }

    /// The rounds the monitor started for the lists as they are.
    fn rounds(m: &Monitor<FakeRunner>) -> usize {
        ran(m, &format!("{TOOL} update now")).len()
    }

    /// What the update tool does in a round, each list with so many rules
    /// or not come.
    async fn made(m: &Monitor<FakeRunner>, rules: &[Option<u32>], why: Why) {
        let _: Ended = round(&with_builder(&m.env, &[built(rules)]), why).await;
    }

    async fn looks(m: &mut Monitor<FakeRunner>, bus: &Bus) {
        for _ in 0..5 {
            m.tick(bus).await;
        }
    }

    /// The filter on, with `lists` for its lists.
    fn choose(m: &Monitor<FakeRunner>, lists: &[&str]) {
        let on = "config dnsfilter 'dnsfilter'\n\toption enabled '1'\n";
        write(
            m,
            "/etc/config/milkflint",
            &[&[on], lists].concat().concat(),
        );
    }

    /// The list `router` turns on, and another.
    const FIRST: &str =
        "config dnsfilter_list 'l0'\n\toption enabled '1'\n\tlist url 'https://l.example/0'\n";
    const SECOND: &str =
        "config dnsfilter_list 'l1'\n\toption enabled '1'\n\tlist url 'https://l.example/1'\n";

    #[tokio::test]
    async fn a_list_chosen_while_a_round_runs_is_fetched_after_it() {
        let dir = tempfile::tempdir().unwrap();
        let (_fake, bus, mut m) = updated(&dir).await;
        // "Update now", and a second list ticked while that runs
        another_round(&m.env.root);
        choose(&m, &[FIRST, SECOND]);
        m.reread(&bus).await;
        looks(&mut m, &bus).await;
        let before = rounds(&m);
        // it ends, with the one list it began with
        choose(&m, &[FIRST]);
        made(&m, &[Some(9)], Why::Now).await;
        choose(&m, &[FIRST, SECOND]);
        looks(&mut m, &bus).await;
        assert_eq!(rounds(&m), before + 1, "one for the second list");
        made(&m, &[Some(9), Some(9)], Why::Now).await;
        looks(&mut m, &bus).await;
        assert_eq!(rounds(&m), before + 1);
    }

    /// Whatever comes of a round, it is started once for a choice of lists:
    /// the retries and the schedule do the rest.
    #[tokio::test]
    async fn lists_that_fail_start_no_round_after_the_other() {
        let dir = tempfile::tempdir().unwrap();
        let (_fake, bus, mut m) = updated(&dir).await;
        choose(&m, &[FIRST, SECOND]);
        m.reread(&bus).await;
        assert_eq!(rounds(&m), 2);
        for (rules, why) in [
            // the first, in the index, fails: that one is kept, for three
            // scheduled rounds, and then built without it
            ([None, Some(9)], Why::Now),
            ([None, Some(9)], Why::Scheduled),
            ([None, Some(9)], Why::Scheduled),
            ([None, Some(9)], Why::Scheduled),
            // the second too, or both
            ([Some(9), None], Why::Now),
            ([None, None], Why::Scheduled),
        ] {
            made(&m, &rules, why).await;
            looks(&mut m, &bus).await;
            // nor for a reload that changes nothing about them
            m.reread(&bus).await;
            assert_eq!(rounds(&m), 2, "{rules:?}");
        }
        // nor one whose tool ends without a word
        choose(&m, &[FIRST]);
        m.reread(&bus).await;
        looks(&mut m, &bus).await;
        assert_eq!(rounds(&m), 3);
    }

    /// A list kept again under its name: another address, another text,
    /// another way to read it.
    #[tokio::test]
    async fn a_list_made_of_something_else_is_fetched() {
        const TEXT: &str = "/etc/milkflint/dnsfilter/lists/l0";
        let dir = tempfile::tempdir().unwrap();
        let (_fake, bus, mut m) = updated(&dir).await;
        let list = |of: &str| format!("config dnsfilter_list 'l0'\n\toption enabled '1'\n\t{of}\n");
        let pasted = format!("option file '{TEXT}'");
        let address = "list url 'https://l.example/other'";
        let allows = format!("{address}\n\toption role 'allow'");
        let mut before = rounds(&m);
        for (of, text) in [
            (address, None),
            (&allows, None),
            (&pasted, Some("a.example\n")),
            (&pasted, Some("b.example\n")),
            // its text is gone, as after an upgrade that didn't keep it,
            // and pasted again
            (&pasted, None),
            (&pasted, Some("b.example\n")),
        ] {
            m.env.root.remove(TEXT);
            if let Some(text) = text {
                write(&m, TEXT, text);
            }
            choose(&m, &[&list(of)]);
            m.reread(&bus).await;
            assert_eq!(rounds(&m), before + 1, "{of} {text:?}");
            before += 1;
            made(&m, &[Some(9)], Why::Now).await;
            // the same again: nothing to fetch
            m.reread(&bus).await;
            looks(&mut m, &bus).await;
            assert_eq!(rounds(&m), before);
        }
    }

    #[tokio::test]
    async fn every_list_turned_off_is_a_change_of_lists() {
        let dir = tempfile::tempdir().unwrap();
        let (_fake, bus, mut m) = updated(&dir).await;
        choose(&m, &[]);
        m.reread(&bus).await;
        assert_eq!(rounds(&m), 2, "its list is still in the index");
        made(&m, &[], Why::Now).await;
        m.reread(&bus).await;
        assert_eq!(rounds(&m), 2, "none in it, none chosen");
        // no account of a round, and none needed
        std::fs::remove_file(m.env.root.path(UPDATE_STATE)).unwrap();
        m.reread(&bus).await;
        assert_eq!(rounds(&m), 2);
        choose(&m, &[FIRST, SECOND]);
        m.reread(&bus).await;
        assert_eq!(rounds(&m), 3);
        // the filter off: no round
        write(&m, "/etc/config/milkflint", "");
        m.reread(&bus).await;
        assert_eq!(rounds(&m), 3);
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

    #[tokio::test]
    async fn a_tunnel_without_its_own_dns_drops_without_a_restart_of_the_front() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = bare(&dir, FakeRunner::new());
        write(
            &m,
            "/etc/config/network",
            "config interface 'wg_out'\n\toption proto 'wireguard'\n\
             config rule 'wg_out_kill'\n\toption action 'unreachable'\n",
        );
        write(
            &m,
            "/etc/config/firewall",
            "config rule 'wg_out_mark_lan'\n\toption src 'lan'\n\toption target 'MARK'\n",
        );
        write(
            &m,
            "/etc/config/milkflint",
            "config vpn_client 'vpn_client'\n\toption use_vpn_dns '0'\n",
        );
        write(
            &m,
            "/var/run/milkflint/vpn-tunnel-wg_out.json",
            r#"{"up":true}"#,
        );
        m.tunnels().await;
        assert_eq!(m.zones.2, Vec::new());

        // down, its forwarder refuses: the down table sends lookups there itself
        write(
            &m,
            "/var/run/milkflint/vpn-tunnel-wg_out.json",
            r#"{"up":false}"#,
        );
        m.tunnels().await;
        assert_eq!(m.zones.2, Vec::new());
    }

    const LAN_ZONE: &str =
        "config zone\n\toption name 'lan'\n\tlist network 'lan'\n\toption input 'ACCEPT'\n";

    /// `m` watching on `bus` until `script` has ended.
    async fn at_work(m: Monitor<FakeRunner>, bus: &Bus, script: impl Future<Output = ()>) {
        let (over, stop) = tokio::sync::oneshot::channel::<()>();
        let stop = async { drop(stop.await) };
        let script = async {
            script.await;
            drop(over);
        };
        let ((), ()) = tokio::join!(watch(m, bus, stop), script);
    }

    /// The init's reload (SIGHUP) and Device control's word (SIGUSR1).
    #[tokio::test]
    async fn at_work_it_hears_the_settings_and_the_apps_change() {
        let (_fake, _system, bus) = served(Vec::new()).await;
        let dir = tempfile::tempdir().unwrap();
        let mut m = bare(&dir, FakeRunner::new());
        m.env.root.mkdir_all("/var/run/milkflint");
        m.neighbours = || vec![kids_neighbour("192.168.1.20")];
        let on = "config dnsfilter 'dnsfilter'\n\toption enabled '1'\n";
        write(&m, "/etc/config/milkflint", &format!("{on}{KID}"));
        let env = Env(m.env.0.clone());
        let state = |key: &str| {
            env.root
                .read_json(STATE)?
                .get(key)?
                .as_str()
                .map(str::to_owned)
        };
        let policies = || env.root.read_bytes(model::POLICIES).unwrap();
        at_work(m, &bus, async {
            until(|| state("state").is_some()).await;
            assert_eq!(state("state").as_deref(), Some("down"));
            assert_eq!(state("fallback").as_deref(), Some("open"));
            assert!(env.root.exists(model::SETTINGS));
            let crontab = env.root.read_or_empty(crate::crontab::CRONTAB);
            assert!(crontab.contains("update scheduled"), "{crontab}");

            let block = format!("{on}\toption fallback 'block'\n{KID}");
            env.root
                .write_atomic("/etc/config/milkflint", block.as_bytes(), 0o644)
                .unwrap();
            signal_self(Signal::Hup);
            until(|| state("fallback").as_deref() == Some("block")).await;

            let before = policies();
            let kept = r#"{"devctl_kid1":{"apps":1,"allowed":0,"soon":0,"soon_at":0}}"#;
            env.root
                .write_atomic(crate::apps::KEPT_PATH, kept.as_bytes(), 0o644)
                .unwrap();
            signal_self(Signal::Usr1);
            until(|| policies() != before).await;
        })
        .await;
        assert_eq!(state("state"), None, "it leaves no state behind");
        let ran = env.runner.seen();
        assert_eq!(ran.last().map(Cmd::display).as_deref(), Some(DELETE));
    }

    /// A program of the test's own that runs until it is ended.
    fn child() -> std::process::Child {
        std::process::Command::new("/bin/sleep")
            .arg("60")
            .spawn()
            .unwrap()
    }

    /// The signal that ended `child`.
    fn ended_by(child: &mut std::process::Child) -> Option<i32> {
        use std::os::unix::process::ExitStatusExt as _;
        child.wait().unwrap().signal()
    }

    /// A front that ends takes the redirect with it at once, and one that
    /// keeps ending isn't started again.
    #[tokio::test]
    async fn at_work_it_sees_the_front_end() {
        // processes are held by pidfds, which only Linux has
        if !cfg!(target_os = "linux") {
            return;
        }
        let deleted = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut front = child();
        let pid = front.id();
        let list = json!({ "milkflint-dnsfilter": { "instances": {
            "front": { "running": true, "pid": pid },
        } } });
        let (_fake, _system, bus) = procd(list, &deleted).await;
        let dir = tempfile::tempdir().unwrap();
        let load = "/usr/sbin/nft -f";
        let runner = (0..4).fold(FakeRunner::new(), |r, _| {
            r.answer(load, Output::ok(""))
                .answer(DELETE, Output::ok(""))
        });
        let m = bare(&dir, runner);
        m.env.root.mkdir_all("/var/run/milkflint");
        write(&m, &format!("/proc/{pid}/comm"), "milkflint-dns\n");
        let _asked = listening(&m);
        let env = Env(m.env.0.clone());
        let state = |key: &str| env.root.read_json(STATE)?.get(key).cloned();
        at_work(m, &bus, async {
            until(|| state("state") == Some(json!("filtering"))).await;
            assert_eq!(state("redirect"), Some(json!(true)));
            assert_eq!(state("index"), Some(json!("00000000000000ab")));
            front.kill().unwrap();
            // it is found again, and has ended, until that makes a loop
            until(|| state("state") == Some(json!("crash-loop"))).await;
            until(|| !deleted.lock().unwrap().is_empty()).await;
            assert_eq!(state("redirect"), Some(json!(false)));
        })
        .await;
        assert_eq!(deleted.lock().unwrap().len(), 1);
        assert_eq!(ended_by(&mut front), Some(9));
    }

    #[tokio::test]
    async fn a_front_with_other_ports_is_stopped_and_a_hung_one_killed() {
        let (_fake, _system, bus) = served(Vec::new()).await;
        let dir = tempfile::tempdir().unwrap();
        let clock = FakeClock::new(1_800_000_000);
        let mut m = Monitor::new(Env(Host::new(
            Root::at(dir.path()),
            FakeRunner::new(),
            clock.clone(),
        )));
        m.env.root.mkdir_all("/var/run/milkflint");
        let mut front = child();
        let watched = |front: &std::process::Child| Watched {
            pid: front.id(),
            ..answering()
        };
        m.front = Some(watched(&front));
        "5470:53,5471:5455".clone_into(&mut m.ports);
        m.settings(false).await;
        assert_eq!(m.ports, "5470:53");
        assert!(
            m.expected && !m.wanted(),
            "no lookup is sent there meanwhile"
        );
        if cfg!(target_os = "linux") {
            assert_eq!(ended_by(&mut front), Some(15));
        } else {
            front.kill().unwrap();
            assert_eq!(ended_by(&mut front), Some(9));
        }
        // its end was meant: not counted, not said
        assert!(!m.ended().await);
        assert_eq!((m.expected, m.exits.len()), (false, 0));
        assert_eq!(
            ran(&m, "/usr/bin/logger -t dnsfilter the front ended").len(),
            0
        );
        // with none running there is nothing to stop
        "5470:53,5471:5455".clone_into(&mut m.ports);
        m.settings(false).await;
        assert!(!m.expected);

        let mut front = child();
        m.front = Some(Watched {
            answered: false,
            since: m.env.steady(),
            ..watched(&front)
        });
        clock.advance(Duration::from_secs(10));
        m.tick(&bus).await;
        assert_eq!(
            ran(&m, "/usr/bin/logger -t dnsfilter the front did not answer").len(),
            1
        );
        if !cfg!(target_os = "linux") {
            front.kill().unwrap();
        }
        assert_eq!(ended_by(&mut front), Some(9));
    }

    #[tokio::test]
    async fn a_running_front_reads_changed_settings_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = bare(&dir, FakeRunner::new());
        let mut asked = listening(&m);
        m.front = Some(answering());
        m.settings(false).await;
        assert!(asked.try_recv().is_err());
        m.settings(true).await;
        assert_eq!(asked.try_recv(), Ok(Request::Reload));
    }

    /// The first look of a monitor started beside a running front.
    #[tokio::test]
    async fn the_front_is_found_and_its_lookups_wait_until_it_answers() {
        let deleted = Arc::new(std::sync::Mutex::new(Vec::new()));
        let list = json!({ "milkflint-dnsfilter": { "instances": {
            "front": { "running": true, "pid": 812 },
        } } });
        let (_fake, _system, bus) = procd(list, &deleted).await;
        let dir = tempfile::tempdir().unwrap();
        let runner = FakeRunner::new()
            .answer(DELETE, Output::ok(""))
            .answer("/usr/sbin/nft -f", Output::ok(""));
        let mut m = bare(&dir, runner);
        m.env.root.mkdir_all("/var/run/milkflint");
        write(&m, "/proc/812/comm", "milkflint-dns\n");
        m.tick(&bus).await;
        let front = m.front.as_ref().unwrap();
        assert_eq!((front.pid, front.answered, front.told), (812, false, false));
        assert_eq!(ran(&m, "/usr/sbin/nft destroy"), [DELETE]);
        let mut asked = listening(&m);
        m.tick(&bus).await;
        assert_eq!(asked.try_recv(), Ok(Request::ReloadPolicies));
        assert_eq!(ran(&m, "/usr/sbin/nft -f").len(), 1);
        assert_eq!(m.env.root.read_json(STATE).unwrap()["state"], "filtering");
    }

    #[tokio::test]
    async fn the_networks_are_known_by_their_interfaces_and_adguard_home_goes_first() {
        let (_fake, _system, bus) = served(vec![crate::tests::netifd()]).await;
        let dir = tempfile::tempdir().unwrap();
        let clock = FakeClock::new(1_800_000_000);
        let tables = FakeRunner::new().answer(
            "/usr/sbin/nft list tables",
            Output::ok("table inet milkflint_adguardhome\n"),
        );
        let mut m = Monitor::new(Env(Host::new(Root::at(dir.path()), tables, clock.clone())));
        m.env.root.mkdir_all("/var/run/milkflint");
        write(&m, "/etc/config/firewall", LAN_ZONE);
        write(&m, "/sys/class/net/br-lan/ifindex", "7\n");
        m.zones(&bus).await;
        assert_eq!(m.zones.0, ["br-lan"]);
        let known = format!("{:?}", m.networks);
        assert!(known.contains("lan") && known.contains('7'), "{known}");
        m.front = Some(answering());
        assert!(!m.wanted(), "one redirect at a time");
        m.write_state();
        assert_eq!(m.env.root.read_json(STATE).unwrap()["state"], "yielded");
        let said = "/usr/bin/logger -t dnsfilter AdGuard Home's redirect is there";
        assert_eq!(ran(&m, said).len(), 1);
        // not asked again before a minute is over
        m.zones.0.clear();
        clock.advance(Duration::from_secs(59));
        m.zones(&bus).await;
        assert_eq!(m.zones.0.len(), 0);
        clock.advance(Duration::from_secs(1));
        m.zones(&bus).await;
        assert_eq!(m.zones.0, ["br-lan"]);
    }

    /// A tunnel with a DNS of its own put in the config.
    fn tunnel_comes(m: &Monitor<FakeRunner>) {
        for (config, text) in [
            (
                "network",
                "config interface 'wg_out'\n\toption proto 'wireguard'\n",
            ),
            (
                "firewall",
                "config rule 'wg_out_mark_lan'\n\toption src 'lan'\n\toption target 'MARK'\n",
            ),
            (
                "milkflint",
                "config vpn_client 'vpn_client'\n\toption use_vpn_dns '1'\n\tlist dns '10.66.0.1'\n",
            ),
        ] {
            write(m, &format!("/etc/config/{config}"), text);
        }
    }

    /// A VPN tunnel with a DNS of its own comes: the front opens its ports
    /// only at its start.
    #[tokio::test]
    async fn a_tunnel_that_comes_has_the_front_started_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = bare(&dir, FakeRunner::new());
        "5470:53".clone_into(&mut m.ports);
        m.front = Some(answering());
        tunnel_comes(&m);
        m.tunnels().await;
        assert_eq!(m.zones.2.len(), 1);
        assert!(m.expected);
        assert_ne!(m.ports, "5470:53");
        assert_eq!(m.ports, m.running_ports(), "as the settings file has them");
    }

    /// The front's settings can't be written: it isn't started again for a
    /// tunnel whose port they don't have, and no lookup is sent to that port.
    #[tokio::test]
    async fn a_tunnel_waits_until_the_fronts_settings_are_written() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = bare(&dir, FakeRunner::new());
        "5470:53".clone_into(&mut m.ports);
        m.front = Some(answering());
        tunnel_comes(&m);
        full_flash(&m.env.root, model::SETTINGS);
        m.tunnels().await;
        assert_eq!((m.ports.as_str(), m.zones.2.len()), ("5470:53", 0));
        assert!(!m.expected);
        // there is room again: at the next look, though no file has changed
        std::fs::remove_dir(m.env.root.full_marker(model::SETTINGS)).unwrap();
        m.tunnels().await;
        assert_eq!((m.ports.clone(), m.zones.2.len()), (m.running_ports(), 1));
        assert!(m.expected);
    }

    #[tokio::test]
    async fn settings_that_could_not_be_written_are_written_at_the_next_look() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = bare(&dir, FakeRunner::new());
        let mut asked = listening(&m);
        "5470:53".clone_into(&mut m.ports);
        m.front = Some(answering());
        full_flash(&m.env.root, model::SETTINGS);
        m.settings(true).await;
        assert!(asked.try_recv().is_err(), "nothing new to read");
        std::fs::remove_dir(m.env.root.full_marker(model::SETTINGS)).unwrap();
        m.tunnels().await;
        // The listener records the request before replying. If the
        // reload was missed, fail here instead of waiting forever.
        assert_eq!(asked.try_recv(), Ok(Request::Reload));
        assert_eq!(m.running_ports(), "5470:53");
        // once
        m.tunnels().await;
        assert!(asked.try_recv().is_err());
    }

    /// Every look asks ubus, which may not answer (it is stopped before the
    /// monitors, or starting): procd kills a monitor that takes longer than
    /// five seconds to stop, and its redirect would stay with nothing behind.
    #[tokio::test]
    async fn stopped_while_ubus_is_away_it_takes_the_redirect_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let m = bare(&dir, FakeRunner::new());
        let env = Env(m.env.0.clone());
        let bus = Bus::start_at(dir.path().join("no-ubusd"), Vec::new());
        let stop = tokio::time::sleep(Duration::from_millis(50));
        let ended = tokio::time::timeout(Duration::from_secs(5), watch(m, &bus, stop));
        assert_eq!(ended.await, Ok(()));
        let ran: Vec<String> = env.runner.seen().iter().map(Cmd::display).collect();
        assert_eq!(ran.last().map(String::as_str), Some(DELETE));
    }

    /// Cut short while `nft` loaded the table: it may be there.
    #[tokio::test]
    async fn stopped_it_deletes_a_table_it_does_not_know_of() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = bare(&dir, FakeRunner::new());
        m.table = Table::Gone;
        m.stop().await;
        assert_eq!(ran(&m, "/usr/sbin/nft"), [DELETE]);
    }
}
