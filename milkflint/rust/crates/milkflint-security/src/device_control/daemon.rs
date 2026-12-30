//! Device control's background service and CLI commands (`restore`, `ntp`).

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs::File;
use std::io::{BufRead as _, BufReader};
use std::time::Duration;

use milkflint_core::uc::{self, Num};
use milkflint_core::ucjson;
use milkflint_sys::netlink::{self, Address, Neighbor};
use milkflint_sys::signal::Signal;
use milkflint_sys::tz::Tz;
use milkflint_sys::{Cmd, Runner, SystemRunner, conntrack, uci};
use serde_json::{Value, json};
use tokio::signal::unix::{SignalKind, signal};
use tracing::error;

use super::budget::TICK_S;
use super::controls::Time;
use super::limits::{self, Book, Config, Traffic};
use super::model::{self, CLOCK_SET_PATH, LOADED_PATH, RUN_DIR, STATE_PATH, State, TODAY_PATH};
use super::service::Env;
use super::traffic::{Home, Meter};
use crate::addresses::Addresses;
use crate::apps::{Catalog, KEPT_PATH, KeptFile};
use crate::firewall_cut::{FW4_WAIT_MAX, fw4_loaded};

const HOUR: i64 = 3600;
/// How long after a reload of the firewall that failed the next is tried.
const RELOAD_AGAIN_S: i64 = 600;
/// How long after waiting in vain for fw4 to load an edited config it is
/// waited for again.
const FW4_AGAIN: Duration = Duration::from_secs(5);
const CONNTRACK: &str = "/proc/net/nf_conntrack";
/// Without this the connections carry no byte counts.
const ACCOUNTING: &str = "/proc/sys/net/netfilter/nf_conntrack_acct";
/// The DNS filter's monitor, to be told of a change to the apps.
const MONITOR_PID: &str = "/var/run/milkflint/dnsfilter-monitor.pid";

/// The tag of its lines in the system log, by which the Logs page finds
/// them.
const TAG: &str = "device-control";

fn write_loaded<R: Runner>(env: &Env<R>, off: i64) {
    env.root.mkdir_all(RUN_DIR);
    drop(
        env.root
            .write_atomic(LOADED_PATH, format!("{off}\n").as_bytes(), 0o644),
    );
}

/// fw4 include (`device-control restore`): records the UTC offset fw4
/// loaded with, and fills the nftables sets from the persisted state file.
pub fn restore<R: Runner>(env: &Env<R>) -> bool {
    write_loaded(env, env.offset(env.now()));
    refill(env)
}

/// Fills the nftables sets from the persisted state file.
fn refill<R: Runner>(env: &Env<R>) -> bool {
    let Ok(_guard) = env.state_lock() else {
        error!("device-control: could not lock the state for restore");
        return false;
    };
    let now = env.now();
    // on its own: the set is there only once someone has a time limit, and
    // who is out of time is in a file of its own
    let off = Book::load(&env.root).off;
    if !off.is_empty() {
        let _ = env.fill_limits(&off, now);
    }
    let Some(st) = env.checked_state(now) else {
        error!("device-control: could not read the state for restore");
        return false;
    };
    if st.changed {
        let _ = env.save_state(&st);
    }
    env.fill(&st, now)
}

/// ntpd hotplug (`device-control ntp ACTION STRATUM`).
pub async fn ntp<R: Runner>(env: &Env<R>, action: &str, stratum_raw: Option<&str>) {
    // `+(stratum ?? '16')`: text that isn't a number is NaN, never synced
    let s = uc::to_number(stratum_raw.unwrap_or("16"));
    let synced = action != "unsync" && s.as_f64() > 0.0 && s.as_f64() < 16.0;
    let stratum = s
        .to_json()
        .map_or_else(|| ucjson::double(f64::NAN), |n| ucjson::to_string(&n));
    let _ = env.write_clock(&format!(
        "{{ \"synced\": {synced}, \"stratum\": {stratum}, \"at\": {} }}",
        env.now()
    ));
    // the first time: the schedules and limits that waited for it start
    let first = synced && !env.root.exists(CLOCK_SET_PATH);
    if first {
        drop(env.root.write_atomic(CLOCK_SET_PATH, b"", 0o644));
    }
    if action == "step" {
        // The NTP hook runs even on routers without Device control. fw4
        // hasn't loaded again: its offset stays, for the service to compare.
        if env.sets_ready().await {
            let _ = refill(env);
        }
    }
    if action == "step" || first {
        env.signal_service();
    }
}

/// CLI entrypoint for `device-control restore` and `device-control ntp ...`.
pub fn cli_main(args: &[OsString]) -> u8 {
    tool(&Env::system(), args)
}

fn tool<R: Runner>(env: &Env<R>, args: &[OsString]) -> u8 {
    let mut args = args.iter().map(|a| a.to_string_lossy());
    match args.next().as_deref() {
        Some("restore") => u8::from(!restore(env)),
        Some("ntp") => {
            let action = args.next().unwrap_or_default();
            let stratum = args.next();
            milkflint_sys::block_on(ntp(env, &action, stratum.as_deref())).map_or(1, |()| 0)
        }
        _ => 2,
    }
}

struct LoopState {
    was_blocked: BTreeMap<String, bool>,
    rules: Vec<model::DeviceRule>,
    /// Pauses, extra time and the card's apps when they could last be read.
    known: Option<State>,
    /// They can't be read now.
    unread: bool,
    today: Option<Value>,
    meter: Meter,
    /// Up to when time has been counted, on the monotonic clock: the last
    /// reading of the connections, less the part of a second it left over.
    read_at: Option<Duration>,
    /// The counted devices' addresses.
    addresses: Addresses,
    /// What the DNS filter was last told.
    told: Option<KeptFile>,
    /// What the set of devices out of time was last filled with.
    filled: Option<BTreeMap<String, i64>>,
    /// Limits that had run out at the last look.
    spent: BTreeSet<String>,
    /// While what has been used can't be saved (a full `/tmp`): the file as
    /// it was, and what belongs in it.
    unsaved: Option<(Book, Book)>,
    /// The firewall didn't reload for a new time offset: when to try again,
    /// on the monotonic clock.
    reload_at: Option<i64>,
    /// How long fw4 may take to load an edited config, at one look.
    fw4_wait: Duration,
    neighbours: fn() -> Vec<Neighbor>,
    /// The router's own addresses.
    own: fn() -> Vec<Address>,
}

impl LoopState {
    fn new(today: Option<Value>, neighbours: fn() -> Vec<Neighbor>) -> Self {
        Self {
            was_blocked: BTreeMap::new(),
            rules: Vec::new(),
            known: None,
            unread: false,
            today,
            meter: Meter::default(),
            read_at: None,
            addresses: Addresses::default(),
            told: None,
            filled: None,
            spent: BTreeSet::new(),
            unsaved: None,
            reload_at: None,
            fw4_wait: FW4_WAIT_MAX,
            neighbours,
            own: netlink::all_addresses,
        }
    }

    /// What has been used, with the `file` as it is now: more than that if
    /// it couldn't be saved, unless the page has changed the file since.
    fn book(&self, file: &Book) -> Book {
        match &self.unsaved {
            Some((was, used)) if was == file => used.clone(),
            _ => file.clone(),
        }
    }

    /// The counted devices' use: what there is to count once a tick has
    /// passed since the last reading, and which of them are in use, as of
    /// that reading, in between. Nothing while nothing has a limit.
    fn traffic<R: Runner>(&mut self, env: &Env<R>, macs: &[[u8; 6]]) -> Traffic {
        if macs.is_empty() {
            self.meter = Meter::default();
            self.addresses = Addresses::default();
            self.read_at = None;
            return Traffic::default();
        }
        let counted = |mac| macs.contains(&mac);
        self.addresses.retain(counted);
        let _: bool = self.addresses.learn(&(self.neighbours)(), counted);

        let now = env.clock.monotonic();
        let first = self.read_at.is_none();
        let read_at = self.read_at.get_or_insert(now);
        let since = now.saturating_sub(*read_at).as_secs();
        let mut traffic = Traffic {
            uncounted: i64::try_from(since).unwrap_or(i64::MAX),
            ..Traffic::default()
        };
        // a change wakes the service between ticks: not another reading
        if first || traffic.uncounted >= TICK_S.saturating_sub(1) {
            *read_at = read_at.saturating_add(Duration::from_secs(since));
            traffic.elapsed = std::mem::take(&mut traffic.uncounted);
            if env.root.read_or_empty(ACCOUNTING).trim() != "1" {
                drop(std::fs::write(env.root.path(ACCOUNTING), "1\n"));
            }
            // a line at a time: a busy router has tens of thousands
            let connections = File::open(env.root.path(CONNTRACK))
                .into_iter()
                .flat_map(|file| BufReader::new(file).lines().map_while(Result::ok));
            traffic.used = self.meter.read(
                connections,
                macs,
                &self.addresses,
                &Home::new(&(self.own)()),
                traffic.elapsed,
            );
        }
        traffic.active = macs
            .iter()
            .copied()
            .filter(|mac| self.meter.active(*mac))
            .collect();
        traffic
    }
}

/// What app blocks and time limits come to now, put into effect: what has
/// been used counted and kept, the DNS filter told, the set of devices out
/// of time filled. Returns it, and when to look again.
fn enforce<R: Runner>(
    env: &Env<R>,
    state: &mut LoopState,
    st: &State,
    now: i64,
) -> (limits::Outcome, Option<i64>) {
    let catalog = Catalog::load(&env.root);
    let package = env.uci("milkflint");
    let config = Config::read(package.as_ref(), &catalog);
    let traffic = state.traffic(env, &config.counted());
    let tz = Tz::load(&env.root);
    let offset = |t| tz.offset(t);
    let time = Time {
        now,
        offset: &offset,
        clock_set: env.clock_set(),
    };

    let (outcome, next_session) = {
        let _guard = env.state_lock();
        let file = Book::load(&env.root);
        let mut book = state.book(&file);
        let outcome = limits::evaluate(&config, st, &mut book, &traffic, &catalog, &time);
        let saved = book == file || book.save(&env.root, limits::USAGE_PATH).is_ok();
        state.unsaved = (!saved).then(|| (file, book.clone()));
        let next_session = book
            .usage
            .values()
            .filter_map(|u| (u.session > now).then_some(u.session))
            .min();
        let spent: BTreeSet<String> = outcome
            .limits
            .iter()
            .filter(|(_, s)| s.left == 0)
            .map(|(target, _)| target.clone())
            .collect();
        if !spent.is_subset(&state.spent) {
            env.root.mkdir_all("/etc/milkflint");
            drop(book.save(&env.root, limits::KEPT_USAGE_PATH));
        }
        state.spent = spent;
        (outcome, next_session)
    };

    let kept = outcome.kept();
    if state.told.as_ref() != Some(&kept)
        && let Ok(text) = serde_json::to_string(&kept)
        && env
            .root
            .write_atomic(KEPT_PATH, text.as_bytes(), 0o644)
            .is_ok()
    {
        // the DNS filter's monitor, to read them again
        env.signal_pid_file(MONITOR_PID, Signal::Usr1);
        state.told = Some(kept);
    }

    // the set is there while there is a limit, or was
    let filled_before = state.filled.as_ref().is_some_and(|f| !f.is_empty());
    if state.filled.as_ref() != Some(&outcome.off)
        && (!config.budgets.is_empty() || filled_before)
        && env.fill_limits(&outcome.off, now)
    {
        state.filled = Some(outcome.off.clone());
    }

    // a schedule's edge is a whole minute, a limit counts by the tick
    let next_minute = now.saturating_sub(now.rem_euclid(60)).saturating_add(60);
    let scheduled = config.rules.iter().any(|r| r.window.is_some())
        || !st.block.is_empty()
        || !st.allow.is_empty();
    let next = [
        (!config.budgets.is_empty())
            .then(|| now.saturating_add(TICK_S.saturating_sub(traffic.uncounted).max(1))),
        next_session,
        scheduled.then_some(next_minute),
    ]
    .into_iter()
    .flatten()
    .min();
    (outcome, next)
}

async fn note_totals<R: Runner>(env: &Env<R>, state: &mut LoopState, now: i64, off: i64) {
    let day = model::date_of(now, off);
    if state
        .today
        .as_ref()
        .and_then(|v| v.get("day"))
        .and_then(Value::as_str)
        == Some(day.as_str())
    {
        return;
    }
    let Some(t) = env.totals().await else {
        return;
    };
    let l = model::local_day(now, off);
    let mut totals_obj = serde_json::Map::with_capacity(t.len());
    for (mac, vals) in t {
        drop(totals_obj.insert(mac, json!([vals[0], vals[1]])));
    }
    let next = json!({
        "day": day,
        "since": now,
        "midnight": l.midnight,
        "totals": totals_obj,
    });
    let mut text = ucjson::to_string(&next);
    text.push('\n');
    env.root.mkdir_all(RUN_DIR);
    drop(env.root.write_atomic(TODAY_PATH, text.as_bytes(), 0o644));
    state.today = Some(next);
}

/// Has fw4 load its rules again when the time zone's offset is no longer
/// the one it loaded them with (DST).
async fn follow_offset<R: Runner>(env: &Env<R>, state: &mut LoopState, off: i64) {
    // `+loaded != off`: text that isn't a number reloads too
    let changed = matches!(env.root.read(LOADED_PATH), Ok(Some(loaded))
        if offset_differs(uc::to_number(&loaded), off));
    if !changed {
        state.reload_at = None;
        return;
    }
    if state.reload_at.is_some_and(|at| env.steady() < at) {
        return;
    }
    // fw4 would take a config that can't be read for an empty one, and let
    // nobody out: rules an hour off until it can be are better
    if uci::unreadable(&env.root, &["firewall"]).is_some() {
        return;
    }
    env.log(
        TAG,
        &format!(
            "the time zone's offset is now {off} s: setting the kernel's and reloading the firewall"
        ),
    )
    .await;
    drop(
        env.run(
            Cmd::new("/sbin/hwclock")
                .args(["-u", "--systz"])
                .timeout(Duration::from_secs(10)),
        )
        .await,
    );
    // ucode waited as long as it took: a reload cut short could leave
    // the firewall half done
    let reload = Cmd::new("/sbin/fw4")
        .args(["-q", "reload"])
        .timeout(Duration::from_secs(300));
    if env.succeeds(reload).await {
        write_loaded(env, off);
        state.reload_at = None;
    } else {
        env.log(
            TAG,
            "the firewall did not reload: trying again in 10 minutes",
        )
        .await;
        state.reload_at = Some(env.steady().saturating_add(RELOAD_AGAIN_S));
    }
}

/// Pauses, extra time and the card's apps as they are now, those that are
/// over taken out of the file.
///
/// A file that can't be read doesn't say that there are none: that would
/// let some devices on and cut others off. What it last said holds, each
/// until its own end, and in the firewall's sets too, which fw4's include
/// can't fill meanwhile. The schedules and limits don't wait for it. The
/// file stays as it is.
async fn overrides<R: Runner>(env: &Env<R>, state: &mut LoopState) -> State {
    let was_unread = state.unread;
    let holds = {
        // A pause may arrive during the reload. Never write an old snapshot
        // over it when pruning an expiry.
        let guard = env.state_lock();
        let now = env.now();
        let read = env.checked_state(now);
        state.unread = read.is_none();
        if let Some(current) = read {
            if current.changed && guard.is_ok() {
                let _ = env.save_state(&current);
            }
            state.known = Some(current);
        } else if let Some(known) = &mut state.known {
            *known = known.at(now);
            if !(known.paused.is_empty() && known.extra.is_empty()) {
                let _ = env.fill(known, now);
            }
        }
        state.known.clone().unwrap_or_default()
    };
    if state.unread && !was_unread {
        env.log(
            TAG,
            &format!("{STATE_PATH} can't be read: what it last said holds until it can"),
        )
        .await;
    }
    holds
}

async fn tick<R: Runner>(env: &Env<R>, state: &mut LoopState) -> Duration {
    let now = env.now();
    let off = env.offset(now);

    follow_offset(env, state, off).await;

    let st = overrides(env, state).await;
    let readable = |package| uci::unreadable(&env.root, &[package]).is_none();
    let saved = state.unsaved.is_none();
    // settings that can't be read don't say that nobody has a limit: what
    // is off stays off and what has been used stays counted until they can
    let next_look = if readable("milkflint") {
        enforce(env, state, &st, now).1
    } else {
        Some(now.saturating_add(TICK_S))
    };
    if saved && state.unsaved.is_some() {
        env.log(
            TAG,
            "the time used can't be saved: it is counted in memory until it can",
        )
        .await;
    }
    // nor that nobody has a schedule: fw4 takes such a config for an empty
    // one, which starts no connection anew but ends none
    let rules = if readable("firewall") {
        model::device_rules(env.uci("firewall").as_ref())
    } else {
        state.rules.clone()
    };
    // Those in the firewall's set: a connection of one it hasn't taken yet
    // would start again as soon as it is cut.
    let over = state.filled.clone().unwrap_or_default();

    let mut macs = BTreeSet::new();
    for r in &rules {
        for m in &r.macs {
            let _ = macs.insert(m.clone());
        }
    }
    for m in st.paused.keys() {
        let _ = macs.insert(m.clone());
    }
    for m in st.extra.keys() {
        let _ = macs.insert(m.clone());
    }
    for m in over.keys() {
        let _ = macs.insert(m.clone());
    }

    let mut now_blocked = BTreeMap::new();
    let mut newly = Vec::new();
    for m in macs {
        let blk = model::is_blocked(&m, &rules, &st, now, off) || over.contains_key(&m);
        let was = state.was_blocked.get(&m).copied().unwrap_or(false);
        if blk && !was {
            newly.push(m.clone());
        }
        let _ = now_blocked.insert(m, blk);
    }
    // procd can wake us before fw4 installs an edited schedule. Cutting then
    // lets the next packet re-establish an offloaded flow, for good: a device
    // only an edited rule blocks waits for it, until the next look if it has
    // to. Ordinary clock edges have their rules in place already.
    let mut loaded = true;
    if rules != state.rules {
        let in_place =
            |m: &String| over.contains_key(m) || model::is_blocked(m, &state.rules, &st, now, off);
        let (ready, waiting): (Vec<_>, Vec<_>) = newly.into_iter().partition(in_place);
        newly = ready;
        loaded = waiting.is_empty() || fw4_loaded(&env.root, state.fw4_wait).await;
        if loaded {
            newly.extend(waiting);
        } else {
            now_blocked.retain(|m, _| !waiting.contains(m));
        }
    }
    state.was_blocked = now_blocked;

    if !newly.is_empty() {
        let live = conntrack::Live::with(&env.root, (state.own)(), (state.neighbours)());
        let n = conntrack::cut(&env.root, &live.to_cut(&env.root, &newly));
        env.log(
            TAG,
            &format!(
                "{} device(s) now off the internet: their open connections ended ({n} address(es))",
                newly.len()
            ),
        )
        .await;
    }

    note_totals(env, state, now, off).await;

    let l = model::local_day(now, off);
    let hour = l
        .midnight
        .saturating_add((l.sec / HOUR).saturating_add(1).saturating_mul(HOUR));
    let next = model::next_edge(&rules, &st, now, off)
        .min(model::as_f64(hour))
        .min(next_look.map_or(f64::INFINITY, model::as_f64))
        .min(if state.unread {
            model::as_f64(now.saturating_add(TICK_S))
        } else {
            f64::INFINITY
        });
    let mut wait = wait_for(next, env.now());
    if loaded {
        state.rules = rules;
    } else {
        wait = wait.min(FW4_AGAIN);
    }
    state.reload_at.map_or(wait, |at| {
        let left = at.saturating_sub(env.steady()).try_into().unwrap_or(0);
        wait.min(Duration::from_secs(left))
    })
}

/// `+loaded != off` in ucode: NaN differs from everything.
#[allow(clippy::float_cmp, reason = "ucode compares the numbers exactly")]
fn offset_differs(loaded: Num, off: i64) -> bool {
    match loaded {
        Num::Int(i) => i != off,
        Num::Double(f) => f != model::as_f64(off),
        Num::UInt(_) | Num::NaN => true,
    }
}

/// `timer.set(max(200, (next - time()) * 1000 + 150))`: at least 200 ms,
/// the milliseconds cut to a whole number as uloop takes them.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "at least 200 and at most a day of milliseconds: next is at most the top of the hour"
)]
fn wait_for(next: f64, now: i64) -> Duration {
    let ms = (next - model::as_f64(now))
        .mul_add(1000.0, 150.0)
        .max(200.0);
    Duration::from_millis(ms as u64)
}

/// Long-running `device-control` service loop; wakes immediately on `SIGHUP`.
/// It ends by being dropped, as milkflintd does with it on SIGTERM.
pub async fn run() {
    let env: Env<SystemRunner> = Env::system();
    let state = LoopState::new(env.root.read_json(TODAY_PATH), netlink::all_neighbors);
    watch(&env, state).await;
}

/// The service at work on `env`.
async fn watch<R: Runner>(env: &Env<R>, state: LoopState) {
    // SIGHUP first: its default would end the process
    let mut hup = signal(SignalKind::hangup()).ok();
    let mut work = AtWork(env, state);
    env.root.mkdir_all(RUN_DIR);
    // no Device control include yet (nobody set up): fw4 loaded at boot,
    // at the offset now
    if !env.root.exists(LOADED_PATH) {
        write_loaded(env, env.offset(env.now()));
    }
    loop {
        let wait = tick(env, &mut work.1).await;
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            Some(()) = async { hup.as_mut()?.recv().await } => {}
        }
    }
}

/// The service's state. When it is dropped, wherever the service is then,
/// what has been used goes on flash, for after a restart.
struct AtWork<'a, R: Runner>(&'a Env<R>, LoopState);

impl<R: Runner> Drop for AtWork<'_, R> {
    fn drop(&mut self) {
        let _guard = self.0.state_lock();
        let root = &self.0.root;
        let book = self.1.book(&Book::load(root));
        if !book.usage.is_empty() {
            root.mkdir_all("/etc/milkflint");
            drop(book.save(root, limits::KEPT_USAGE_PATH));
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use std::net::Ipv6Addr;
    use std::sync::Arc;

    use indexmap::IndexMap;
    use milkflint_sys::nft::FakeNft;
    use milkflint_sys::{FakeClock, FakeRunner, Host, Output, Root};
    use tempfile::tempdir;

    use super::super::model::Override;
    use super::super::wire::{TargetArgs, UntilArgs};
    use super::*;

    #[test]
    fn offsets_and_waits_as_ucode() {
        assert!(!offset_differs(uc::to_number("3600\n"), 3600));
        assert!(offset_differs(uc::to_number("0"), 3600));
        assert!(offset_differs(uc::to_number("x"), 3600));
        assert!(offset_differs(uc::to_number("3600.5"), 3600));
        assert_eq!(wait_for(1000.0, 1000), Duration::from_millis(200));
        assert_eq!(wait_for(1010.5, 1000), Duration::from_millis(10_650));
    }

    #[tokio::test]
    async fn ntp_writes_the_clock_as_ucode() {
        let dir = tempdir().unwrap();
        let env = Env {
            host: Host::new(
                Root::at(dir.path()),
                FakeRunner::new(),
                FakeClock::new(1_700_000_000),
            ),
            nft: Arc::new(FakeNft::new()),
        };
        std::fs::create_dir_all(dir.path().join("var/run")).unwrap();
        let clock = || {
            std::fs::read_to_string(
                dir.path()
                    .join("var/run/milkflint/device-control-clock.json"),
            )
            .unwrap()
        };
        // ntpd has no time yet: schedules and limits wait for it
        for (action, stratum) in [("unsync", "2"), ("periodic", "16"), ("periodic", "0")] {
            ntp(&env, action, Some(stratum)).await;
            assert!(!env.root.exists(CLOCK_SET_PATH), "{action} {stratum}");
        }
        ntp(&env, "stratum", Some("2")).await;
        assert!(env.root.exists(CLOCK_SET_PATH));
        assert_eq!(
            clock(),
            "{ \"synced\": true, \"stratum\": 2, \"at\": 1700000000 }\n"
        );
        ntp(&env, "periodic", Some("abc")).await;
        assert_eq!(
            clock(),
            "{ \"synced\": false, \"stratum\": \"NaN\", \"at\": 1700000000 }\n"
        );
        ntp(&env, "unsync", None).await;
        assert_eq!(
            clock(),
            "{ \"synced\": false, \"stratum\": 16, \"at\": 1700000000 }\n"
        );
    }

    /// The rules' local times were turned to UTC with the offset fw4 loaded
    /// with. A step over a change of it leaves them an hour out until fw4
    /// loads them again.
    #[tokio::test]
    async fn a_clock_set_across_a_time_change_reloads_the_schedules() {
        let (_dir, env, _nft, clock) = router("");
        std::fs::write(env.root.path("/etc/TZ"), "GMT0BST,M3.5.0/1,M10.5.0\n").unwrap();
        // fw4 loaded in January, before the time was known
        assert!(restore(&env));
        assert_eq!(env.root.read_or_empty(LOADED_PATH), "0\n");
        // 2026-07-01 12:00 UTC
        clock.set_wall(1_782_907_200);
        let runner = FakeRunner::new()
            .answer("/usr/sbin/nft -t list set", Output::ok(""))
            .answer("/sbin/fw4 -q reload", Output::ok(""));
        let env = Env {
            host: Host::new(env.root.clone(), runner, clock),
            ..env
        };
        ntp(&env, "step", Some("2")).await;
        assert_eq!(env.root.read_or_empty(LOADED_PATH), "0\n");
        let _ = tick(&env, &mut LoopState::new(None, Vec::new)).await;
        assert_eq!(env.root.read_or_empty(LOADED_PATH), "3600\n");
        let ran: Vec<String> = env.runner.seen().iter().map(Cmd::display).collect();
        assert!(ran.contains(&"/sbin/fw4 -q reload".to_owned()), "{ran:?}");
    }

    /// The offset is the loaded rules' one only once they are loaded.
    #[tokio::test]
    async fn schedules_that_did_not_reload_are_tried_again_later() {
        let (_dir, env, _nft, clock) = router("");
        std::fs::write(env.root.path("/etc/TZ"), "GMT0BST,M3.5.0/1,M10.5.0\n").unwrap();
        write_loaded(&env, 0);
        // 2026-07-01 12:00 UTC
        clock.set_wall(1_782_907_200);
        let reload = "/sbin/fw4 -q reload";
        let runner = FakeRunner::new()
            .answer(reload, Output::failed(1, "no memory"))
            .answer(reload, Output::ok(""));
        let env = Env {
            host: Host::new(env.root.clone(), runner, clock.clone()),
            ..env
        };
        let reloads = || {
            let ran = env.runner.seen();
            ran.iter().filter(|c| c.display() == reload).count()
        };
        let mut state = LoopState::new(None, Vec::new);
        let wait = tick(&env, &mut state).await;
        assert_eq!(env.root.read_or_empty(LOADED_PATH), "0\n");
        assert_eq!((reloads(), wait), (1, Duration::from_secs(600)));
        // woken before then
        clock.advance(Duration::from_secs(599));
        assert!(tick(&env, &mut state).await <= Duration::from_secs(1));
        assert_eq!(reloads(), 1);
        clock.advance(Duration::from_secs(1));
        assert!(tick(&env, &mut state).await > Duration::from_secs(600));
        assert_eq!(env.root.read_or_empty(LOADED_PATH), "3600\n");
        assert_eq!(reloads(), 2);
    }

    /// fw4 takes a config that doesn't parse for an empty one, which lets
    /// nobody through: the rules there are stay until it does.
    #[tokio::test]
    async fn a_firewall_config_that_cannot_be_read_is_not_loaded() {
        let (_dir, env, _nft, clock) = router("");
        std::fs::write(env.root.path("/etc/TZ"), "GMT0BST,M3.5.0/1,M10.5.0\n").unwrap();
        write_loaded(&env, 0);
        // 2026-07-01 12:00 UTC
        clock.set_wall(1_782_907_200);
        let runner = FakeRunner::new().answer("/sbin/fw4 -q reload", Output::ok(""));
        let env = Env {
            host: Host::new(env.root.clone(), runner, clock.clone()),
            ..env
        };
        let mut state = LoopState::new(None, Vec::new);
        for (config, loaded) in [("config 'half\n", "0\n"), ("", "3600\n")] {
            std::fs::write(env.root.path("/etc/config/firewall"), config).unwrap();
            let _ = tick(&env, &mut state).await;
            assert_eq!(env.root.read_or_empty(LOADED_PATH), loaded);
            let ran = env.runner.seen();
            let reloads = ran.iter().filter(|c| c.display().starts_with("/sbin/fw4"));
            assert_eq!(reloads.count(), usize::from(config.is_empty()));
        }
    }

    fn router(config: &str) -> (tempfile::TempDir, Env<FakeRunner>, FakeNft, FakeClock) {
        let dir = tempdir().unwrap();
        for sub in [
            "etc/config",
            "etc/milkflint",
            "var/run/milkflint",
            "proc/net",
            "proc/sys/net/netfilter",
            "usr/share/milkflint",
        ] {
            std::fs::create_dir_all(dir.path().join(sub)).unwrap();
        }
        std::fs::write(dir.path().join("etc/config/milkflint"), config).unwrap();
        std::fs::write(
            dir.path().join("usr/share/milkflint/apps.json"),
            r#"{"apps":[{"id":"clips","name":"Clips","category":"video","domains":["clips.example"]}]}"#,
        )
        .unwrap();
        let nft = FakeNft::new();
        // Monday 2026-01-05 12:00 UTC
        let clock = FakeClock::new(1_767_614_400);
        let env = Env {
            host: Host::new(Root::at(dir.path()), FakeRunner::new(), clock.clone()),
            nft: Arc::new(nft.clone()),
        };
        (dir, env, nft, clock)
    }

    fn phone() -> Vec<Neighbor> {
        vec![Neighbor {
            family: 2,
            ifindex: 3,
            state: 2,
            dst: Some("192.168.1.10".parse().unwrap()),
            lladdr: Some(vec![2, 0, 0, 0, 0, 1]),
            confirmed: None,
        }]
    }

    const LIMITED: &str = "config person 'devctl_kid1'\n\tlist device '02:00:00:00:00:01'\n\
        config devctl_budget 'devctl_kid1_budget'\n\toption target 'devctl_kid1'\n\
        \toption weekday_mins '2'\n";

    #[tokio::test]
    async fn an_active_schedule_cuts_the_device_once_and_again_after_reenable() {
        let (_dir, env, _, _) = router("");
        let mut state = LoopState::new(None, phone);
        let schedule = "config rule 'devctl_kid1_w1'
            option proto 'all'
            option src '*'
            option dest '*'
            option target 'REJECT'
            list src_mac '02:00:00:00:00:01'
            option start_time '11:00:00'
            option stop_time '13:00:00'";
        for (text, expected) in [
            ("", ""),
            (schedule, "192.168.1.10\n"),
            (schedule, ""),
            ("", ""),
            (schedule, "192.168.1.10\n"),
        ] {
            std::fs::write(env.root.path("/etc/config/firewall"), text).unwrap();
            std::fs::write(env.root.path(CONNTRACK), "").unwrap();
            let _ = tick(&env, &mut state).await;
            assert_eq!(env.root.read_or_empty(CONNTRACK), expected);
        }
    }

    /// The kernel has forgotten who had the phone's privacy address. It may
    /// be the phone's, so it goes too; the television's is known to be its
    /// own.
    #[tokio::test]
    async fn a_pause_ends_what_a_forgotten_address_has_open() {
        let (dir, env, _, _) = router("");
        let device = dir.path().join("sys/class/net/br-lan.1");
        std::fs::create_dir_all(&device).unwrap();
        std::fs::write(device.join("ifindex"), "5\n").unwrap();
        std::fs::write(device.join("type"), "1\n").unwrap();
        for (package, text) in [
            (
                "firewall",
                "config zone\n\toption name 'lan'\n\tlist network 'lan'\n",
            ),
            (
                "network",
                "config interface 'lan'\n\toption device 'br-lan.1'\n",
            ),
            (
                "dhcp",
                "config host\n\toption mac '02:00:00:00:00:09'\n\toption ip '192.168.1.9'\n",
            ),
        ] {
            std::fs::write(env.root.path(format!("/etc/config/{package}")), text).unwrap();
        }
        let table = |from: &str| {
            let line = |src| {
                format!("ipv6 10 tcp 6 9 src={src} dst=2001:db8::9 src=2001:db8::9 dst={src}\n")
            };
            std::fs::write(env.root.path(CONNTRACK), line(from)).unwrap();
        };
        let mut state = LoopState::new(None, phone);
        state.own = || {
            let address = |octets: &[u8], prefixlen| Address {
                family: 0,
                prefixlen,
                ifindex: 5,
                address: Some(octets.to_vec()),
                local: None,
            };
            let six = "fd00:1::1".parse::<Ipv6Addr>().unwrap().octets();
            vec![address(&[192, 168, 1, 1], 24), address(&six, 64)]
        };
        let mut paused = State::default();
        let mac = "02:00:00:00:00:01";
        for (from, left) in [
            ("fd00:1::aaaa", "fd00:1::aaaa\n"),
            ("192.168.1.9", "192.168.1.10\n"),
            ("fd00:1::1", "192.168.1.10\n"),
        ] {
            table(from);
            let _ = paused.paused.insert(mac.to_owned(), 0);
            assert!(env.save_state(&paused));
            let _ = tick(&env, &mut state).await;
            // (each address is written over the one before)
            let cut = env.root.read_or_empty(CONNTRACK);
            assert!(cut.starts_with(left), "{from}: {cut}");
            let _ = paused.paused.shift_remove(mac);
            assert!(env.save_state(&paused));
            let _ = tick(&env, &mut state).await;
        }
    }

    /// The phone's one connection, having carried `mib`.
    fn carried(env: &Env<FakeRunner>, mib: u64) {
        let line = format!(
            "ipv4 2 tcp 6 100 ESTABLISHED src=192.168.1.10 dst=203.0.113.9 sport=1 dport=443 \
             bytes={} src=203.0.113.9 dst=198.51.100.2 sport=443 dport=1 bytes=0\n",
            mib << 20
        );
        std::fs::write(env.root.path(CONNTRACK), line).unwrap();
    }

    #[tokio::test]
    async fn use_is_counted_until_the_limit_is_spent_and_kept_through_a_restart() {
        let (_dir, env, nft, clock) = router(LIMITED);
        let mut state = LoopState::new(None, phone);
        for tick_number in 0..5 {
            carried(&env, tick_number);
            let _ = tick(&env, &mut state).await;
            clock.advance(Duration::from_secs(30));
        }
        assert_eq!(env.root.read_or_empty(ACCOUNTING), "1\n");
        let book = Book::load(&env.root);
        assert_eq!(book.usage["devctl_kid1"].used, 120);
        assert_eq!(book.off.keys().collect::<Vec<_>>(), ["02:00:00:00:00:01"]);
        let last = nft.seen().pop().unwrap();
        assert!(last.bytes.windows(6).any(|w| w == [2, 0, 0, 0, 0, 1]));
        // on flash as soon as it ran out: a restart gives nothing back
        std::fs::remove_file(env.root.path(limits::USAGE_PATH)).unwrap();
        assert_eq!(Book::load(&env.root).usage["devctl_kid1"].used, 120);
        // and fw4's include fills the set again
        let before = nft.seen().len();
        assert!(restore(&env));
        assert_eq!(nft.seen().len(), before + 2);
    }

    /// `looks` of the service, half a minute apart, the device in use.
    async fn in_use(env: &Env<FakeRunner>, state: &mut LoopState, clock: &FakeClock, looks: u8) {
        for _ in 0..looks {
            carried(env, env.steady().unsigned_abs());
            let _ = tick(env, state).await;
            clock.advance(Duration::from_secs(30));
        }
    }

    /// Lines logged of use that isn't saved.
    fn unsaved(env: &Env<FakeRunner>) -> usize {
        let ran = env.runner.seen();
        let line = |cmd: &&Cmd| cmd.display().contains("can't be saved");
        ran.iter().filter(line).count()
    }

    #[tokio::test]
    async fn a_limit_runs_out_though_its_use_cannot_be_saved() {
        let (_dir, env, _nft, clock) = router(LIMITED);
        crate::tests::full_flash(&env.root, limits::USAGE_PATH);
        let mut state = LoopState::new(None, phone);
        in_use(&env, &mut state, &clock, 8).await;
        let off = state.filled.unwrap();
        assert_eq!(off.keys().collect::<Vec<_>>(), ["02:00:00:00:00:01"]);
        assert_eq!(unsaved(&env), 1, "said once");
    }

    #[tokio::test]
    async fn settings_that_cannot_be_read_give_no_time_back() {
        let (_dir, env, _nft, clock) = router(LIMITED);
        let mut state = LoopState::new(None, phone);
        in_use(&env, &mut state, &clock, 5).await;
        let used = Book::load(&env.root);
        assert_eq!(used.off.len(), 1);
        for config in [format!("{LIMITED}config 'half\n"), LIMITED.to_owned()] {
            env.root
                .write_atomic("/etc/config/milkflint", config.as_bytes(), 0o644)
                .unwrap();
            let _wait = tick(&env, &mut state).await;
            assert_eq!(Book::load(&env.root), used, "{config}");
            assert_eq!(state.filled.as_ref(), Some(&used.off), "{config}");
        }
    }

    /// What is only in memory at the service's end is on flash then.
    #[tokio::test]
    async fn use_that_was_not_saved_counts_after_a_restart() {
        let (_dir, env, _nft, clock) = router(&LIMITED.replace("'2'", "'600'"));
        crate::tests::full_flash(&env.root, limits::USAGE_PATH);
        let mut work = AtWork(&env, LoopState::new(None, phone));
        in_use(&env, &mut work.1, &clock, 3).await;
        drop(work);
        assert_eq!(Book::load(&env.root).usage["devctl_kid1"].used, 60);
    }

    /// Once there is room again it is saved, unless the page has changed
    /// what is in the file since.
    #[tokio::test]
    async fn use_that_was_not_saved_is_saved_later() {
        for (reset, used) in [(false, 90), (true, 30)] {
            let (_dir, env, _nft, clock) = router(&LIMITED.replace("'2'", "'600'"));
            crate::tests::full_flash(&env.root, limits::USAGE_PATH);
            let mut state = LoopState::new(None, phone);
            in_use(&env, &mut state, &clock, 3).await;
            assert!(!env.root.exists(limits::USAGE_PATH));
            std::fs::remove_dir(env.root.full_marker(limits::USAGE_PATH)).unwrap();
            if reset {
                let target = Some("devctl_kid1".to_owned());
                let env = env.clone();
                assert_eq!(
                    env.reset(TargetArgs { target }).await,
                    json!({ "ok": true })
                );
            }
            in_use(&env, &mut state, &clock, 1).await;
            assert_eq!(Book::load(&env.root).usage["devctl_kid1"].used, used);
        }
    }

    /// What [`limits::evaluate`] was last given to count, and since when it
    /// has not been given any.
    fn given(traffic: &Traffic) -> (i64, i64, usize) {
        (traffic.elapsed, traffic.uncounted, traffic.active.len())
    }

    #[tokio::test]
    async fn a_change_between_two_ticks_is_no_second_reading() {
        let (_dir, env, _nft, clock) = router(LIMITED);
        let mut state = LoopState::new(None, phone);
        let mac = [2, 0, 0, 0, 0, 1];
        let mut after = |ms: u64, mib: u64| {
            clock.advance(Duration::from_millis(ms));
            carried(&env, mib);
            state.traffic(&env, &[mac])
        };
        assert_eq!(given(&after(0, 0)), (0, 0, 0));
        assert_eq!(given(&after(5_000, 1)), (0, 5, 0));
        // the tick, a moment late: the moment is the next one's
        assert_eq!(given(&after(25_600, 1)), (30, 0, 0));
        let started = after(30_600, 2);
        assert_eq!(given(&started), (31, 0, 1));
        assert_eq!(started.used[&mac], 61);
        // in use as of that tick, not idle for not having been looked at
        assert_eq!(given(&after(10_000, 2)), (0, 10, 1));
        // held up: all of it is counted once it is read
        let late = after(49_000, 3);
        assert_eq!((given(&late), late.used[&mac]), ((59, 0, 1), 59));
        // and nothing is remembered once nothing has a limit
        assert_eq!(given(&state.traffic(&env, &[])), (0, 0, 0));
        assert_eq!(state.read_at, None);
    }

    /// Looks as the service does, with a stream that never stops: at the
    /// time each look asks for, or sooner where a change wakes it.
    #[tokio::test]
    async fn changes_that_wake_the_service_lose_no_time() {
        let (_dir, env, _nft, clock) = router(&LIMITED.replace("'2'", "'600'"));
        let mut state = LoopState::new(None, phone);
        let started = env.now();
        for look in 0..40 {
            carried(&env, look * 5);
            let (_, next) = enforce(&env, &mut state, &State::default(), env.now());
            let wait = next.unwrap() - env.now();
            let woken = if look % 2 == 0 { wait.min(25) } else { wait };
            clock.advance(Duration::from_secs(woken.unsigned_abs()));
        }
        let elapsed = env.now() - started;
        let used = Book::load(&env.root).usage["devctl_kid1"].used;
        assert!(elapsed - used <= TICK_S, "{used} of {elapsed}");
    }

    /// A session is started, stopped and over at any moment, not at a tick's.
    #[tokio::test]
    async fn a_session_ends_on_its_second_and_costs_what_it_ran() {
        let (_dir, env, _nft, clock) = router(&LIMITED.replace("'2'", "'10'").replace(
            "option weekday_mins",
            "option count 'session'\n\toption weekday_mins",
        ));
        let mut state = LoopState::new(None, phone);
        let minutes = |minutes| super::super::wire::MinutesArgs {
            target: Some("devctl_kid1".to_owned()),
            minutes: Some(minutes),
        };
        let used = || Book::load(&env.root).usage["devctl_kid1"].used;
        let look = |at: &mut LoopState| enforce(&env, at, &State::default(), env.now());
        let _ = look(&mut state);
        // 7 s after a tick, for a minute
        clock.advance(Duration::from_secs(7));
        assert_eq!(env.session(minutes(1)).await, json!({ "ok": true }));
        let ends = env.now() + 60;
        loop {
            let (outcome, next) = look(&mut state);
            let blocked = outcome.off.contains_key("02:00:00:00:00:01");
            assert_eq!(blocked, env.now() >= ends, "{} s left", ends - env.now());
            if blocked {
                break;
            }
            clock.advance(Duration::from_secs(
                (next.unwrap() - env.now()).unsigned_abs(),
            ));
        }
        assert_eq!((env.now(), used()), (ends, 60));
        // one stopped early costs what it ran, not the whole
        assert_eq!(env.session(minutes(5)).await, json!({ "ok": true }));
        clock.advance(Duration::from_secs(33));
        assert_eq!(env.session(minutes(0)).await, json!({ "ok": true }));
        clock.advance(Duration::from_secs(40));
        let _ = look(&mut state);
        assert_eq!(used(), 93);
    }

    #[tokio::test]
    async fn apps_about_to_go_stay_so_when_a_change_wakes_the_service() {
        let (_dir, env, _nft, clock) = router(
            "config person 'devctl_kid1'\n\tlist device '02:00:00:00:00:01'\n\
             config devctl_budget 'b'\n\toption target 'devctl_kid1'\n\toption then 'apps'\n\
             \tlist app 'clips'\n\toption weekday_mins '4'\n",
        );
        let mut state = LoopState::new(None, phone);
        for look in 0..4 {
            carried(&env, look * 5);
            let _ = tick(&env, &mut state).await;
            clock.advance(Duration::from_secs(if look == 3 { 5 } else { 30 }));
        }
        let before = env.root.read_or_empty(KEPT_PATH);
        assert!(before.contains(r#""soon":1"#), "{before}");
        std::fs::remove_file(env.root.path(KEPT_PATH)).unwrap();
        let _ = tick(&env, &mut state).await;
        assert!(!env.root.exists(KEPT_PATH), "nothing changed");
    }

    /// Without a limit that takes the internet the firewall has no set, and
    /// there is nobody to put in it.
    #[tokio::test]
    async fn a_set_that_went_with_the_last_limit_is_not_asked_for_again() {
        let (_dir, env, nft, clock) = router(LIMITED);
        let mut state = LoopState::new(None, phone);
        for look in 0..5 {
            carried(&env, look);
            let _ = tick(&env, &mut state).await;
            clock.advance(Duration::from_secs(30));
        }
        assert!(state.filled.as_ref().is_some_and(|off| !off.is_empty()));
        std::fs::write(env.root.path("etc/config/milkflint"), "").unwrap();
        let no_set = || {
            let _script = nft
                .clone()
                .answer(Err(std::io::Error::from_raw_os_error(2)));
        };
        no_set();
        let before = nft.seen().len();
        for _ in 0..3 {
            let _ = tick(&env, &mut state).await;
        }
        assert_eq!(nft.seen().len(), before + 1);
        // with somebody to put in it, it should be there
        no_set();
        let gone = BTreeMap::from([("02:00:00:00:00:01".to_owned(), env.now() + 60)]);
        assert!(!env.fill_limits(&gone, env.now()));
    }

    #[tokio::test]
    async fn the_filter_is_told_of_apps_once_and_nothing_is_read_without_a_limit() {
        let (_dir, env, nft, clock) = router(
            "config devctl_apps 'devctl_kid1_a1'\n\toption target 'devctl_kid1'\n\
             \tlist app 'clips'\n",
        );
        let mut state = LoopState::new(None, phone);
        let _ = tick(&env, &mut state).await;
        assert_eq!(
            env.root.read_or_empty(KEPT_PATH),
            r#"{"devctl_kid1":{"apps":1,"allowed":0,"soon":0,"soon_at":0}}"#
        );
        std::fs::remove_file(env.root.path(KEPT_PATH)).unwrap();
        clock.advance(Duration::from_secs(60));
        let _ = tick(&env, &mut state).await;
        assert!(!env.root.exists(KEPT_PATH), "nothing changed");
        assert!(!env.root.exists(ACCOUNTING));
        assert!(!env.root.exists(limits::USAGE_PATH));
        assert_eq!(nft.seen().len(), 0);
    }

    #[test]
    fn restore_fills_sets_via_direct_netlink() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("etc/milkflint")).unwrap();
        std::fs::create_dir_all(dir.path().join("var/run")).unwrap();
        std::fs::write(
            dir.path().join("etc/milkflint/device-control.json"),
            r#"{"paused":{"aa:bb:cc:dd:ee:01":0,"aa:bb:cc:dd:ee:02":1700003600},"extra":{"aa:bb:cc:dd:ee:03":1700001800}}"#,
        )
        .unwrap();
        let runner = FakeRunner::new();
        let nft = FakeNft::new();
        let env = Env {
            host: Host::new(Root::at(dir.path()), runner, FakeClock::new(1_700_000_000)),
            nft: Arc::new(nft.clone()),
        };
        assert!(restore(&env));
        let seen = nft.seen();
        assert_eq!(seen.len(), 1);
        assert!(
            seen[0]
                .bytes
                .windows(6)
                .any(|w| w == [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01])
        );
        assert!(
            seen[0]
                .bytes
                .windows(8)
                .any(|w| w == 3_600_000_u64.to_be_bytes())
        );
        assert!(
            seen[0]
                .bytes
                .windows(8)
                .any(|w| w == 1_800_000_u64.to_be_bytes())
        );
        assert_eq!(env.runner.seen(), Vec::<Cmd>::new());
        let _script = nft.answer(Err(std::io::Error::from_raw_os_error(2)));
        assert!(!restore(&env));
    }

    /// milkflintd drops a daemon at SIGTERM, wherever it is: what has been
    /// used is on flash all the same, and counts after a restart.
    #[tokio::test]
    async fn stopped_anywhere_it_keeps_what_has_been_used() {
        let (_dir, env, _nft, _clock) = router(LIMITED);
        let used = r#"{"usage":{"devctl_kid1":{"day":"2026-01-05","used":60}}}"#;
        std::fs::write(env.root.path(limits::USAGE_PATH), used).unwrap();
        tokio::select! {
            () = watch(&env, LoopState::new(None, phone)) => {}
            () = crate::tests::until(|| env.root.exists(LOADED_PATH)) => {}
        }
        // a restart: only what is on flash is left
        std::fs::remove_file(env.root.path(limits::USAGE_PATH)).unwrap();
        assert_eq!(Book::load(&env.root).usage["devctl_kid1"].used, 60);
    }

    /// A router without Device control's sets has nothing to fill.
    #[tokio::test]
    async fn a_step_without_the_sets_fills_nothing() {
        let (_dir, env, nft, _clock) = router("");
        ntp(&env, "step", Some("2.5")).await;
        assert_eq!(nft.seen().len(), 0);
        let clock = env.root.read_json(model::CLOCK_PATH).unwrap();
        assert_eq!(clock["stratum"], json!(2.5));
    }

    /// `device-control`, as the firewall's include and ntpd's hook run it.
    #[test]
    fn the_tool_restores_and_notes_the_clock() {
        let (_dir, env, nft, _clock) = router("");
        let run = |args: &[&str]| {
            let args: Vec<OsString> = args.iter().map(Into::into).collect();
            tool(&env, &args)
        };
        assert_eq!(run(&["restore"]), 0);
        assert_eq!(nft.seen().len(), 1);
        std::fs::write(env.root.path(STATE_PATH), "{").unwrap();
        assert_eq!(run(&["restore"]), 1);
        assert_eq!(run(&["ntp", "stratum", "3"]), 0);
        let of = |key: &str| env.root.read_json(model::CLOCK_PATH).unwrap()[key].clone();
        assert_eq!((of("synced"), of("stratum")), (json!(true), json!(3)));
        assert_eq!(run(&["ntp"]), 0);
        assert_eq!(of("synced"), json!(false));
        assert_eq!(run(&[]), 2);
        assert_eq!(run(&["other"]), 2);
        // the word the program's exit code comes from is the tool's
        assert_eq!(cli_main(&["other".into()]), 2);
    }

    /// Without its lock the sets are left as they are: what is in the file
    /// may be half of a change.
    #[test]
    fn a_restore_without_the_lock_fills_nothing() {
        let (_dir, env, nft, _clock) = router("");
        env.root.mkdir_all(format!("{RUN_DIR}/device-control.lock"));
        assert!(!restore(&env));
        assert_eq!(nft.seen().len(), 0);
    }

    /// Pauses and extra time that are over go from the file too, at a
    /// restore and at a look.
    #[tokio::test]
    async fn what_is_over_goes_from_the_file() {
        let (_dir, env, _nft, _clock) = router("");
        let path = env.root.path(STATE_PATH);
        let over = r#"{"paused":{"02:00:00:00:00:01":5,"02:00:00:00:00:02":0},"extra":{"02:00:00:00:00:03":5}}"#;
        let left = "{ \"paused\": { \"02:00:00:00:00:02\": 0 }, \"extra\": { } }\n";
        std::fs::write(&path, over).unwrap();
        assert!(restore(&env));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), left);
        std::fs::write(&path, over).unwrap();
        let mut state = LoopState::new(None, phone);
        let _ = tick(&env, &mut state).await;
        assert_eq!(std::fs::read_to_string(&path).unwrap(), left);
        assert_eq!(
            state.was_blocked,
            BTreeMap::from([("02:00:00:00:00:02".to_owned(), true)])
        );
    }

    /// The devices off the internet at the last look.
    fn off(state: &LoopState) -> Vec<&str> {
        let blocked = state.was_blocked.iter().filter(|(_, blocked)| **blocked);
        blocked.map(|(mac, _)| mac.as_str()).collect()
    }

    /// A limit just set, and spent already: its set is there once fw4 has
    /// loaded. A connection cut before that would only start again.
    #[tokio::test]
    async fn a_device_out_of_time_is_cut_once_its_set_has_it() {
        let (_dir, env, nft, clock) = router(&LIMITED.replace("'2'", "'0'"));
        let _script = nft
            .clone()
            .answer(Err(std::io::Error::from_raw_os_error(2)))
            .answer(Err(std::io::Error::from_raw_os_error(2)));
        let mut state = LoopState::new(None, phone);
        for (sets, cut) in [(1, ""), (2, ""), (3, "192.168.1.10\n"), (3, "")] {
            std::fs::write(env.root.path(CONNTRACK), "").unwrap();
            let wait = tick(&env, &mut state).await;
            assert_eq!(env.root.read_or_empty(CONNTRACK), cut, "{sets}");
            assert_eq!(nft.seen().len(), sets);
            assert!(wait <= Duration::from_secs(31));
            clock.advance(Duration::from_secs(30));
        }
    }

    /// The file with the pauses, extra time and the card's apps is broken
    /// by hand, or can't be read for now: what it said holds, each until its
    /// own end, a schedule still starts, and the file is left as it is.
    #[tokio::test]
    async fn overrides_that_cannot_be_read_hold_to_their_end() {
        let [one, tablet, laptop] = [
            "02:00:00:00:00:01",
            "02:00:00:00:00:02",
            "02:00:00:00:00:03",
        ];
        let config = format!(
            "{}config person 'devctl_kid2'\n\tlist device '{tablet}'\n",
            LIMITED.replace("weekday_mins '2'", "weekday_mins '0'")
        );
        for broken in [&b"{"[..], b"[]", br#"{"paused":[]}"#, b"", b"\xff"] {
            let (_dir, env, nft, clock) = router(&config);
            let schedule = format!(
                "config rule 'devctl_kid3_w1'\n\toption proto 'all'\n\toption src '*'\n\
                 \toption dest '*'\n\toption target 'REJECT'\n\tlist src_mac '{laptop}'\n\
                 \toption start_time '12:10:00'\n"
            );
            std::fs::write(env.root.path("/etc/config/firewall"), schedule).unwrap();
            let started = env.now();
            let apps = |until| Override {
                apps: vec!["clips".to_owned()],
                until,
            };
            let said = State {
                paused: IndexMap::from([(tablet.to_owned(), 0)]),
                extra: IndexMap::from([(one.to_owned(), started + 3600)]),
                block: BTreeMap::from([
                    ("devctl_kid1".to_owned(), apps(0)),
                    ("devctl_kid2".to_owned(), apps(started + 1800)),
                ]),
                ..State::default()
            };
            assert!(env.save_state(&said));
            let mut state = LoopState::new(None, phone);
            let _ = tick(&env, &mut state).await;
            let told = env.root.read_or_empty(KEPT_PATH);
            assert!(told.contains("devctl_kid1") && told.contains("devctl_kid2"));
            assert_eq!(off(&state), [tablet], "the phone has extra time");

            let path = env.root.path(STATE_PATH);
            std::fs::write(&path, broken).unwrap();
            std::fs::write(env.root.path(CONNTRACK), "").unwrap();
            for look in 0..3 {
                clock.advance(Duration::from_secs(30));
                let wait = tick(&env, &mut state).await;
                assert!(
                    wait <= Duration::from_secs(31),
                    "{broken:?}: looked at again soon"
                );
                assert_eq!(env.root.read_or_empty(KEPT_PATH), told, "{broken:?} {look}");
                assert_eq!(off(&state), [tablet], "{broken:?} {look}");
                assert_eq!(env.root.read_or_empty(CONNTRACK), "", "{broken:?} {look}");
                // fw4 may have loaded meanwhile, its include with nothing to
                // fill the sets from
                let sets = nft.seen().pop().unwrap().bytes;
                let has = |mac: [u8; 6]| sets.windows(6).any(|w| w == mac);
                assert!(
                    has([2, 0, 0, 0, 0, 2]) && has([2, 0, 0, 0, 0, 1]),
                    "{broken:?}"
                );
            }
            let line = |c: &&Cmd| c.display().contains("can't be read");
            assert_eq!(env.runner.seen().iter().filter(line).count(), 1);

            // what ends by itself does, and a schedule starts
            clock.advance(Duration::from_mins(30));
            let _ = tick(&env, &mut state).await;
            let left = env.root.read_or_empty(KEPT_PATH);
            assert!(left.contains("devctl_kid1") && !left.contains("devctl_kid2"));
            assert_eq!(off(&state), [tablet, laptop], "{broken:?}");
            clock.advance(Duration::from_mins(30));
            let _ = tick(&env, &mut state).await;
            assert_eq!(off(&state), [one, tablet, laptop], "{broken:?}");
            assert_eq!(std::fs::read(&path).unwrap(), broken);

            // read again: what it says now, and no file is none of them
            std::fs::remove_file(&path).unwrap();
            let _ = tick(&env, &mut state).await;
            assert_eq!(off(&state), [one, laptop]);
            assert_eq!(env.root.read_or_empty(KEPT_PATH), "{}");
        }
    }

    /// A service that has just started knows of no pause: the schedules and
    /// limits hold all the same, and the sets are left as they are.
    #[tokio::test]
    async fn overrides_never_read_stop_no_limit() {
        let (_dir, env, nft, clock) = router(LIMITED);
        std::fs::write(env.root.path(STATE_PATH), "{").unwrap();
        let mut state = LoopState::new(None, phone);
        in_use(&env, &mut state, &clock, 5).await;
        assert!(state.was_blocked["02:00:00:00:00:01"]);
        // the firewall loads: who is out of time is in a file of its own
        let before = nft.seen().len();
        assert!(!restore(&env));
        let sets = nft.seen();
        assert_eq!(sets.len(), before + 1);
        let has = |batch: &[u8], what: &[u8]| batch.windows(what.len()).any(|w| w == what);
        assert!(has(&sets[before].bytes, &[2, 0, 0, 0, 0, 1]));
        for batch in &sets {
            assert!(!has(&batch.bytes, model::PAUSED_SET.as_bytes()));
        }
    }

    /// Extra time ends by itself: the next look is at that second, and then
    /// the schedule holds again.
    #[tokio::test]
    async fn extra_time_ends_on_its_second() {
        let (_dir, env, _nft, clock) = router("");
        let schedule = "config rule 'devctl_kid1_w1'\n\toption proto 'all'\n\toption src '*'\n\
            \toption dest '*'\n\toption target 'REJECT'\n\tlist src_mac '02:00:00:00:00:01'\n\
            \toption ipset '!devctl_extra'\n";
        std::fs::write(env.root.path("/etc/config/firewall"), schedule).unwrap();
        let extra = UntilArgs {
            macs: Some(vec![json!("02:00:00:00:00:01")]),
            until: Some(env.now() + 90),
        };
        assert_eq!(env.extra(extra).await, json!({ "ok": true }));
        let mut state = LoopState::new(None, phone);
        let blocked = |s: &LoopState| s.was_blocked["02:00:00:00:00:01"];
        let wait = tick(&env, &mut state).await;
        assert!(!blocked(&state));
        assert_eq!(wait, Duration::from_millis(90_150));
        clock.advance(wait);
        let _ = tick(&env, &mut state).await;
        assert!(blocked(&state));
    }

    /// Each day's figures count from its first look.
    #[tokio::test]
    async fn the_days_counters_are_noted_once() {
        let (_dir, env, _nft, clock) = router("");
        let counted =
            r#"{"columns":["mac","rx_bytes","tx_bytes"],"data":[["02:00:00:00:00:01",7,8]]}"#;
        let nlbw = "/usr/sbin/nlbw";
        let runner = FakeRunner::new()
            .answer(nlbw, Output::ok(counted))
            .answer(nlbw, Output::ok(counted));
        let env = Env {
            host: Host::new(env.root.clone(), runner, clock.clone()),
            ..env
        };
        let mut state = LoopState::new(None, phone);
        for _ in 0..2 {
            let _ = tick(&env, &mut state).await;
        }
        assert_eq!(
            env.root.read_or_empty(TODAY_PATH),
            "{ \"day\": \"2026-01-05\", \"since\": 1767614400, \"midnight\": 1767571200, \"totals\": { \"02:00:00:00:00:01\": [ 7, 8 ] } }\n"
        );
        clock.advance(Duration::from_hours(12));
        let _ = tick(&env, &mut state).await;
        assert!(env.root.read_or_empty(TODAY_PATH).contains("2026-01-06"));
        assert_eq!(env.runner.seen().len(), 2);
    }

    const SCHEDULE: &str = "config rule 'devctl_kid1_w1'\n\toption proto 'all'\n\
        \toption src '*'\n\toption dest '*'\n\toption target 'REJECT'\n\
        \tlist src_mac '02:00:00:00:00:01'\n";

    /// Has it that `path`, made if missing, was written `secs` ago.
    fn written(env: &Env<FakeRunner>, path: &str, secs: u64) {
        let file = File::options()
            .create(true)
            .append(true)
            .open(env.root.path(path))
            .unwrap();
        let at = std::time::SystemTime::now().checked_sub(Duration::from_secs(secs));
        file.set_modified(at.unwrap()).unwrap();
    }

    /// [`SCHEDULE`] saved, with fw4 yet to load it.
    fn schedule_to_load(env: &Env<FakeRunner>) {
        std::fs::write(env.root.path("/etc/config/firewall"), SCHEDULE).unwrap();
        written(env, "/etc/config/firewall", 60);
        written(env, "/var/run/fw4.state", 90);
    }

    /// An edited schedule whose rule fw4 takes long to load. What is cut
    /// before that starts again, so it is cut once the rule is there. A
    /// paused device doesn't wait: its rule and its set are there.
    #[tokio::test]
    async fn a_schedule_fw4_is_slow_to_load_cuts_the_device_in_the_end() {
        let (_dir, env, _nft, _clock) = router("");
        schedule_to_load(&env);
        let paused = "02:00:00:00:00:02";
        let hosts = format!("config host\n\toption mac '{paused}'\n\toption ip '192.168.1.20'\n");
        std::fs::write(env.root.path("/etc/config/dhcp"), hosts).unwrap();
        let said = State {
            paused: IndexMap::from([(paused.to_owned(), 0)]),
            ..State::default()
        };
        assert!(env.save_state(&said));
        let mut state = LoopState::new(None, phone);
        state.fw4_wait = Duration::from_millis(700);
        for (cut, blocked) in [("192.168.1.20\n", &[paused][..]), ("", &[paused])] {
            std::fs::write(env.root.path(CONNTRACK), "").unwrap();
            assert_eq!(tick(&env, &mut state).await, FW4_AGAIN);
            assert_eq!(env.root.read_or_empty(CONNTRACK), cut);
            assert_eq!(off(&state), blocked);
        }
        // loaded at last
        written(&env, "/var/run/fw4.state", 0);
        for cut in ["192.168.1.10\n", ""] {
            std::fs::write(env.root.path(CONNTRACK), "").unwrap();
            assert!(tick(&env, &mut state).await > FW4_AGAIN);
            assert_eq!(env.root.read_or_empty(CONNTRACK), cut);
            assert_eq!(off(&state), ["02:00:00:00:00:01", paused]);
        }
    }

    /// procd kills what takes longer than five seconds to stop, and what has
    /// been used would not be on flash: the wait for fw4 ends with it.
    #[tokio::test]
    async fn stopped_while_it_waits_for_fw4_it_ends_at_once() {
        let (_dir, env, _nft, _clock) = router("");
        schedule_to_load(&env);
        let started = std::time::Instant::now();
        tokio::select! {
            () = watch(&env, LoopState::new(None, phone)) => {}
            () = tokio::time::sleep(Duration::from_millis(200)) => {}
        }
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(env.root.read_or_empty(CONNTRACK), "");
    }

    /// A schedule's start ends what is open though a config is broken by
    /// hand meanwhile, and a device that is off stays so.
    #[tokio::test]
    async fn a_schedule_starts_while_settings_cannot_be_read() {
        for broken in ["milkflint", "firewall"] {
            let (_dir, env, _nft, clock) = router("");
            let config = |name: &str| env.root.path(format!("/etc/config/{name}"));
            let schedule = format!(
                "{SCHEDULE}\toption start_time '12:10:00'\n\toption stop_time '12:20:00'\n"
            );
            std::fs::write(config("firewall"), schedule).unwrap();
            let mut state = LoopState::new(None, phone);
            let _ = tick(&env, &mut state).await;
            assert_eq!(off(&state), <[&str; 0]>::default());
            let good = std::fs::read_to_string(config(broken)).unwrap();
            std::fs::write(config(broken), format!("{good}config 'half\n")).unwrap();
            for (minutes, cut) in [(10, "192.168.1.10\n"), (5, ""), (6, "")] {
                std::fs::write(env.root.path(CONNTRACK), "").unwrap();
                clock.advance(Duration::from_mins(minutes));
                let _ = tick(&env, &mut state).await;
                assert_eq!(env.root.read_or_empty(CONNTRACK), cut, "{broken}");
                assert_eq!(off(&state).len(), usize::from(minutes != 6), "{broken}");
            }
        }
    }

    /// The page's changes end its wait.
    #[tokio::test]
    async fn a_signal_wakes_it() {
        let (_dir, env, _nft, _clock) = router("");
        let path = env.root.path(STATE_PATH);
        // the firewall has loaded with the offset now
        write_loaded(&env, 0);
        tokio::select! {
            () = watch(&env, LoopState::new(None, phone)) => {}
            () = async {
                // its first look ends with the day's counters
                crate::tests::until(|| !env.runner.seen().is_empty()).await;
                // over already: a look takes it out of the file
                std::fs::write(&path, r#"{"paused":{"02:00:00:00:00:01":5}}"#).unwrap();
                crate::tests::signal_self(Signal::Hup);
                crate::tests::until(|| !std::fs::read_to_string(&path).unwrap().contains("02:")).await;
            } => {}
        }
        let ran: Vec<String> = env.runner.seen().iter().map(Cmd::display).collect();
        assert!(ran.iter().all(|c| c.contains("nlbw")), "{ran:?}");
    }
}
