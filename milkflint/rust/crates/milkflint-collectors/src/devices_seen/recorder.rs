//! The recorder: `devices-seen <add|update|remove> <mac> [dhcp|neigh]`,
//! run by dnsmasq's DHCP and neighbour events through
//! `/etc/hotplug.d/{dhcp,neigh}`.
//!
//! dnsmasq runs no script on a lease's renewal and reports a neighbour only
//! as it appears or goes, so a device that never leaves would send no
//! events: each run that is due (a new device, one not marked today, or an
//! hour since the last sweep: the stamp file) also marks every device
//! present at that moment as seen: an unexpired lease, a Wi-Fi station on
//! an access point, a neighbour on an inside network that answered lately.
//! Other events handle their own device alone. A neighbour event for a
//! device not recorded yet is taken only if the kernel's table has that MAC
//! on an inside network. A new record starts with the DHCP reservations and
//! what nlbwmon counted this period, "on or before". Until the clock is set
//! (before 2026-01-01) a run does nothing.
//!
//! Exit 0, or 1 when the lock couldn't be had in 5 s; 254 where the ucode
//! recorder threw (an entry of the record that isn't a list).
//!
//! For tests: `SEEN_FILE`, `SEEN_LEASES` (the leases file), `SEEN_STAMP`,
//! `SEEN_NOW` (the clock), `SEEN_NLBW` (a program standing in for nlbw),
//! `SEEN_ONLY=<leases,nl80211,rtnl,dhcp,nlbw>` (the sources used).
//! (`SEEN_LOCK=dir`, the ucode recorder's mkdir lock where ucode's fs had
//! no locks, is gone: the lock is always the kernel's, so a run that dies
//! never leaves it behind.)

use std::ffi::OsString;
use std::io;
use std::time::Duration;

use milkflint_core::fs::FileLock;
use milkflint_core::ucjson;
use milkflint_sys::netlink::{self, AF_INET, AF_INET6, Neighbor};
use milkflint_sys::nl80211::{self, Nl80211};
use milkflint_sys::tz::Tz;
use milkflint_sys::uci::Uci;
use milkflint_sys::{Clock, Cmd, Root, Runner, kept};
use milkflint_ubus::Bus;
use serde_json::{Value, json};
use tokio::sync::OnceCell;

use super::model::{self, CLOCK_FLOOR, Clocks, PRESENT_STATES};
use crate::ucode::Throw;

/// The record, kept after a restart (on the router's storage; a conffile:
/// upgrades and backups keep it).
pub const FILE: &str = "/etc/milkflint/devices-seen.json";
/// The record in RAM (the default): a restart starts it again.
pub const FILE_RAM: &str = "/tmp/milkflint/devices-seen.json";
const LEASES: &str = "/tmp/dhcp.leases";
const STAMP: &str = "/var/run/milkflint/seen.stamp";
const RUN: &str = "/var/run/milkflint";
/// The lock (the ucode recorder's fs lock, so the two never wrote at once).
const LOCK: &str = "/var/run/milkflint/seen.flock";
const NLBW: &str = "/usr/sbin/nlbw";
const LOGGER: &str = "/usr/bin/logger";
/// Tries for the lock, 50 ms apart: 5 s, so a stuck holder can't stall
/// procd's hotplug queue for long.
const LOCK_TRIES: u32 = 100;
/// The exit status of a ucode script that threw.
const THREW: u8 = 254;

/// What the environment sets (tests).
#[derive(Debug, Clone, Default)]
pub struct Env {
    /// `SEEN_FILE`.
    pub file: Option<String>,
    /// `SEEN_LEASES`.
    pub leases: Option<String>,
    /// `SEEN_STAMP`.
    pub stamp: Option<String>,
    /// `SEEN_NOW`.
    pub now: Option<String>,
    /// `SEEN_NLBW`.
    pub nlbw: Option<String>,
    /// `SEEN_ONLY`.
    pub only: Option<String>,
    /// `TZ`.
    pub tz: Option<String>,
}

impl Env {
    /// This process's.
    pub fn from_process() -> Self {
        let var = |k: &str| std::env::var(k).ok();
        Self {
            file: var("SEEN_FILE"),
            leases: var("SEEN_LEASES"),
            stamp: var("SEEN_STAMP"),
            now: var("SEEN_NOW"),
            nlbw: var("SEEN_NLBW"),
            only: var("SEEN_ONLY").filter(|s| !s.is_empty()),
            tz: var("TZ"),
        }
    }

    fn uses(&self, source: &str) -> bool {
        self.only
            .as_deref()
            .is_none_or(|o| o.split(',').any(|s| s == source))
    }
}

/// The kernel's tables (netlink on the router, made up in tests).
pub trait Kernel: Send + Sync + std::fmt::Debug {
    /// The neighbour table.
    ///
    /// # Errors
    /// Netlink's.
    fn neighbours(&self) -> io::Result<Vec<Neighbor>>;
    /// The access points' stations.
    ///
    /// # Errors
    /// Netlink's.
    fn stations(&self) -> io::Result<Vec<String>>;
}

/// The router's.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemKernel;

impl Kernel for SystemKernel {
    /// IPv4's, then IPv6's, each in the kernel's order (as rtnl lists
    /// them).
    fn neighbours(&self) -> io::Result<Vec<Neighbor>> {
        let mut out = netlink::neighbors(AF_INET)?;
        out.extend(netlink::neighbors(AF_INET6)?);
        Ok(out)
    }

    /// Every access point's stations, in the kernel's order (a station
    /// interface's "station" is the network it joined); none without Wi-Fi.
    fn stations(&self) -> io::Result<Vec<String>> {
        Ok(Nl80211::new()
            .ap_stations()?
            .into_iter()
            .filter_map(|s| s.mac.map(nl80211::format_mac))
            .collect())
    }
}

/// The recorder with what it reads from.
#[derive(Debug)]
pub struct Recorder<'a, R, C, K> {
    /// Files.
    pub root: &'a Root,
    /// nlbw and logger.
    pub runner: &'a R,
    /// The system's clock.
    pub clock: &'a C,
    /// Neighbours and stations.
    pub kernel: &'a K,
    /// For `network.interface dump`: connected when first needed (most
    /// events need no ubus), `None` in it when ubusd didn't answer.
    pub bus: &'a OnceCell<Option<Bus>>,
    /// The environment's settings.
    pub env: &'a Env,
}

/// Where the record is: on the router's storage while the Logs page keeps
/// it after a restart (`milkflint.logs.persist_seen`), else in RAM.
pub fn file_for(root: &Root) -> &'static str {
    if kept::chosen_since(root, "persist_seen") {
        FILE
    } else {
        FILE_RAM
    }
}

/// The record as [`file_for`] has it, or the other place's while a
/// switch hasn't moved it yet (no recorder run since).
pub fn read_record(root: &Root) -> Option<Value> {
    let want = file_for(root);
    let other = if want == FILE { FILE_RAM } else { FILE };
    root.read_json(want).or_else(|| root.read_json(other))
}

impl<R: Runner, C: Clock, K: Kernel> Recorder<'_, R, C, K> {
    fn file(&self) -> &str {
        self.env
            .file
            .as_deref()
            .unwrap_or_else(|| file_for(self.root))
    }

    /// The record moved to where it's kept now, if the switch changed:
    /// merged with one already there, then gone from the other place
    /// (one that can't be read stays where it is).
    async fn relocate(&self) {
        if self.env.file.is_some() {
            return;
        }
        let want = file_for(self.root);
        let other = if want == FILE { FILE_RAM } else { FILE };
        if !self.root.exists(other) {
            return;
        }
        let Some(_lock) = self.lock().await else {
            return;
        };
        let Some(theirs) = model::record(self.root.read(other).ok().flatten().as_deref()) else {
            return;
        };
        let merged = match self.read() {
            Some(mine) => model::merge(mine, &theirs),
            None => theirs,
        };
        if let Some(dir) = std::path::Path::new(want).parent() {
            drop(std::fs::create_dir_all(self.root.path(dir)));
        }
        let text = ucjson::to_string(&merged);
        if self.root.write_atomic(want, text.as_bytes(), 0o644).is_ok() {
            drop(std::fs::remove_file(self.root.path(other)));
        }
    }

    fn read(&self) -> Option<Value> {
        model::record(self.root.read(self.file()).ok().flatten().as_deref())
    }

    /// Says what went wrong in the system log, as the ucode recorder did.
    async fn complain(&self, what: &str, detail: &str) {
        let cmd =
            Cmd::new(LOGGER).args(["-t", "milkflint-devices-seen", &format!("{what}: {detail}")]);
        drop(self.runner.run(cmd).await);
    }

    /// The local zone: `TZ`, else OpenWrt's `/etc/TZ`, else UTC.
    fn zone(&self) -> Tz {
        let tz = self.env.tz.clone().unwrap_or_else(|| {
            self.root
                .read_or_empty("/etc/TZ")
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned()
        });
        Tz::parse(&tz)
    }

    /// The devices of the inside networks.
    async fn inside_devices(&self) -> Vec<String> {
        let firewall = Uci::new(self.root.clone()).load("firewall").ok().flatten();
        let nets = milkflint_sys::zones::inside_networks(firewall.as_ref());
        let bus = self
            .bus
            .get_or_init(async || {
                let bus = Bus::start(Vec::new());
                if bus.connected(Duration::from_secs(1)).await.is_ok() {
                    Some(bus)
                } else {
                    bus.stop();
                    None
                }
            })
            .await;
        let dump = match bus {
            Some(bus) => bus
                .call_with_timeout::<_, Value>(
                    "network.interface",
                    "dump",
                    &json!({}),
                    Duration::from_secs(5),
                )
                .await
                .unwrap_or(Value::Null),
            None => Value::Null,
        };
        model::inside_devices(&dump, &nets)
    }

    /// The kernel's neighbours on the inside networks: `(mac, states)`,
    /// the states of a MAC's entries OR-ed, in the order they came.
    async fn inside_neighbours(&self) -> io::Result<Vec<(String, u16)>> {
        let inside = self.inside_devices().await;
        let names = netlink::ifnames(self.root);
        let mut out: Vec<(String, u16)> = Vec::new();
        for n in self.kernel.neighbours()? {
            let (Some(mac), Some(dev)) = (
                n.lladdr_text().as_deref().and_then(model::clean),
                names.get(&n.ifindex),
            ) else {
                continue;
            };
            if !inside.contains(dev) {
                continue;
            }
            match out.iter_mut().find(|(m, _)| *m == mac) {
                Some((_, s)) => *s |= n.state,
                None => out.push((mac, n.state)),
            }
        }
        Ok(out)
    }

    /// Whether an event's MAC is on an inside network now (any state).
    async fn inside_now(&self, mac: &str) -> bool {
        match self.inside_neighbours().await {
            Ok(n) => n.iter().any(|(m, _)| m == mac),
            Err(e) => {
                self.complain("neighbours not read", &e.to_string()).await;
                false
            }
        }
    }

    /// The devices here now.
    async fn present(&self, now: i64) -> Vec<String> {
        let mut out = Vec::new();
        if self.env.uses("leases") {
            let leases = self.env.leases.as_deref().unwrap_or(LEASES);
            for m in model::leases(&self.root.read_or_empty(leases), now) {
                model::add(&mut out, m);
            }
        }
        if self.env.uses("nl80211") {
            match self.kernel.stations() {
                Ok(s) => {
                    for m in s.iter().filter_map(|m| model::clean(m)) {
                        model::add(&mut out, m);
                    }
                }
                Err(e) => {
                    self.complain("Wi-Fi stations not read", &e.to_string())
                        .await;
                }
            }
        }
        if self.env.uses("rtnl") {
            match self.inside_neighbours().await {
                Ok(n) => {
                    for (m, _) in n.into_iter().filter(|(_, s)| s & PRESENT_STATES != 0) {
                        model::add(&mut out, m);
                    }
                }
                Err(e) => self.complain("neighbours not read", &e.to_string()).await,
            }
        }
        out
    }

    /// The devices nlbwmon has counted this period.
    async fn counted(&self) -> Result<Vec<String>, Throw> {
        let program = self.env.nlbw.as_deref().unwrap_or(NLBW);
        let cmd = Cmd::new(program).args(["-c", "json", "-g", "mac"]);
        self.runner
            .run(cmd)
            .await
            .map_or_else(|_| Ok(Vec::new()), |out| model::counted(&out.stdout_text()))
    }

    async fn lock(&self) -> Option<FileLock> {
        drop(std::fs::create_dir_all(self.root.path(RUN)));
        let path = self.root.path(LOCK);
        for _ in 0..LOCK_TRIES {
            match FileLock::try_acquire(&path) {
                Ok(Some(l)) => return Some(l),
                Ok(None) => {}
                Err(_) => return None,
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        None
    }

    /// One run: its exit status.
    pub async fn run(&self, action: Option<&str>, mac: Option<&str>, source: Option<&str>) -> u8 {
        let wall = i64::try_from(self.clock.unix_secs()).unwrap_or(i64::MAX);
        let now = self
            .env
            .now
            .as_deref()
            .and_then(crate::ucode::int_of_text)
            .unwrap_or(wall);
        if now < CLOCK_FLOOR {
            return 0;
        }
        let clocks = Clocks {
            now,
            wall,
            zone: self.zone(),
        };
        self.relocate().await;
        match self.record(&clocks, action, mac, source).await {
            Ok(code) => code,
            Err(Throw) => THREW,
        }
    }

    async fn record(
        &self,
        c: &Clocks,
        action: Option<&str>,
        mac: Option<&str>,
        source: Option<&str>,
    ) -> Result<u8, Throw> {
        let now = c.now;
        let ev = mac.and_then(model::clean);
        let stamp_path = self.env.stamp.as_deref().unwrap_or(STAMP);
        let stamp = self.root.read(stamp_path).ok().flatten();
        let sweep = model::sweep_due(self.read().as_ref(), ev.as_deref(), stamp.as_deref(), c)?;
        let mut here = if sweep {
            self.present(now).await
        } else {
            Vec::new()
        };
        // a new record starts with who is known to exist
        if self.read().is_none() {
            if self.env.uses("dhcp") {
                let dhcp = Uci::new(self.root.clone()).load("dhcp").ok().flatten();
                for m in model::reserved(dhcp.as_ref()) {
                    model::add(&mut here, m);
                }
            }
            if self.env.uses("nlbw") {
                for m in self.counted().await? {
                    model::add(&mut here, m);
                }
            }
        }
        let known = ev.as_ref().is_some_and(|e| {
            self.read()
                .and_then(|r| r.get("devices").and_then(|d| d.get(e)).cloned())
                .is_some_and(|v| !v.is_null())
        });
        let take = match ev
            .as_ref()
            .filter(|_| matches!(action, Some("add" | "update" | "remove")))
        {
            Some(e) => source != Some("neigh") || known || self.inside_now(e).await,
            None => false,
        };
        let Some(_lock) = self.lock().await else {
            return Ok(1);
        };
        let file = self.file();
        let mut changed = false;
        let mut st = if let Some(st) = self.read() {
            st
        } else {
            // a file that exists but can't be read is kept for a look
            if self.root.path(file).metadata().is_ok() {
                let bad = format!("{file}.bad");
                drop(std::fs::rename(self.root.path(file), self.root.path(&bad)));
                self.complain("record unreadable, kept as devices-seen.json.bad", file)
                    .await;
            }
            changed = true;
            model::fresh(&here, now)
        };
        if let Some(e) = ev.filter(|_| take) {
            model::add(&mut here, e);
        }
        changed |= model::update(&mut st, &here, c)?;
        if changed {
            if let Some(dir) = std::path::Path::new(file).parent() {
                drop(std::fs::create_dir_all(self.root.path(dir)));
            }
            let text = ucjson::to_string(&st);
            drop(self.root.write_atomic(file, text.as_bytes(), 0o644));
        }
        if sweep {
            drop(std::fs::write(self.root.path(stamp_path), now.to_string()));
        }
        Ok(0)
    }
}

/// `devices-seen <action> <mac> [source]` on the router.
pub fn main(args: &[OsString]) -> u8 {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 1;
    };
    let arg = |i: usize| args.get(i).map(|a| a.to_string_lossy().into_owned());
    let (action, mac, source) = (arg(0), arg(1), arg(2));
    runtime.block_on(async move {
        let env = Env::from_process();
        let root = Root::system();
        let bus = OnceCell::new();
        let recorder = Recorder {
            root: &root,
            runner: &milkflint_sys::SystemRunner,
            clock: &milkflint_sys::SystemClock,
            kernel: &SystemKernel,
            bus: &bus,
            env: &env,
        };
        let code = recorder
            .run(action.as_deref(), mac.as_deref(), source.as_deref())
            .await;
        if let Some(Some(b)) = bus.get() {
            b.stop();
        }
        code
    })
}

/// The lock's file under `root`.
#[cfg(test)]
fn lock_path(root: &Root) -> std::path::PathBuf {
    root.path(LOCK)
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use super::*;
    use milkflint_sys::{FakeClock, FakeRunner, Output};
    use milkflint_ubus::testing::FakeUbusd;
    use milkflint_ubus::{Call, HandlerError, NO_ARGS, Object};

    const NOW: i64 = 1_800_000_000;
    const A: &str = "02:aa:00:00:00:01";

    #[derive(Debug, Default)]
    struct FakeKernel {
        neigh: Vec<Neighbor>,
        stations: Vec<String>,
    }

    impl Kernel for FakeKernel {
        fn neighbours(&self) -> io::Result<Vec<Neighbor>> {
            Ok(self.neigh.clone())
        }
        fn stations(&self) -> io::Result<Vec<String>> {
            Ok(self.stations.clone())
        }
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        root: Root,
        env: Env,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        for d in [
            "/etc/config",
            "/sys/class/net/br-lan",
            "/sys/class/net/eth1",
            "/tmp",
        ] {
            std::fs::create_dir_all(root.path(d)).unwrap();
        }
        std::fs::write(root.path("/sys/class/net/br-lan/ifindex"), "5\n").unwrap();
        std::fs::write(root.path("/sys/class/net/eth1/ifindex"), "3\n").unwrap();
        std::fs::write(
            root.path("/etc/config/firewall"),
            "config zone\n\toption name 'lan'\n\toption network 'lan'\n\nconfig zone\n\toption name 'wan'\n\toption network 'wan'\n\toption masq '1'\n",
        )
        .unwrap();
        std::fs::write(root.path("/etc/TZ"), "GMT0BST,M3.5.0/1,M10.5.0\n").unwrap();
        std::fs::write(root.path("/tmp/dhcp.leases"), "").unwrap();
        // kept on the storage, where these tests read it
        std::fs::write(
            root.path("/etc/config/milkflint"),
            "config logs 'logs'\n\toption persist_seen '1'\n",
        )
        .unwrap();
        Fixture {
            _dir: dir,
            root,
            env: Env::default(),
        }
    }

    async fn run(f: &Fixture, k: &FakeKernel, bus: Option<&Bus>, now: i64, args: &[&str]) -> u8 {
        let bus = OnceCell::new_with(Some(bus.cloned()));
        let env = Env {
            now: Some(now.to_string()),
            ..f.env.clone()
        };
        let runner = FakeRunner::new()
            .answer(
                "/usr/sbin/nlbw",
                Output::ok(r#"{"columns":["mac"],"data":[["02:dd:00:00:00:21"]]}"#),
            )
            .answer("/usr/bin/logger", Output::ok(""));
        Recorder {
            root: &f.root,
            runner: &runner,
            clock: &FakeClock::new(u64::try_from(now).unwrap()),
            kernel: k,
            bus: &bus,
            env: &env,
        }
        .run(
            args.first().copied(),
            args.get(1).copied(),
            args.get(2).copied(),
        )
        .await
    }

    fn entry(f: &Fixture, mac: &str) -> Option<Value> {
        let text = f.root.read(FILE).unwrap()?;
        serde_json::from_str::<Value>(&text).unwrap()["devices"]
            .get(mac)
            .cloned()
    }

    #[tokio::test]
    async fn records_first_and_last_days() {
        let f = fixture();
        let k = FakeKernel::default();
        assert_eq!(run(&f, &k, None, NOW, &["add", A]).await, 0);
        assert_eq!(entry(&f, A), Some(json!([NOW, NOW])));
        // seeded from nlbwmon, then the event's device
        assert_eq!(
            f.root.read(FILE).unwrap().unwrap(),
            format!(
                "{{ \"since\": {NOW}, \"devices\": {{ \"02:dd:00:00:00:21\": [ {NOW}, {NOW} ], \"{A}\": [ {NOW}, {NOW} ] }} }}"
            )
        );
        let before = f.root.path(FILE).metadata().unwrap().modified().unwrap();
        assert_eq!(run(&f, &k, None, NOW + 60, &["update", A]).await, 0);
        assert_eq!(
            f.root.path(FILE).metadata().unwrap().modified().unwrap(),
            before
        );
        assert_eq!(run(&f, &k, None, NOW + 86_400, &["update", A]).await, 0);
        assert_eq!(entry(&f, A), Some(json!([NOW, NOW + 86_400])));
        // multicast, zero and malformed MACs aren't devices
        for m in [
            "01:00:5e:00:00:fb",
            "00:00:00:00:00:00",
            "zz:aa:00:00:00:09",
        ] {
            assert_eq!(run(&f, &k, None, NOW, &["add", m]).await, 0);
            assert_eq!(entry(&f, m), None);
        }
        // an unset clock records nothing
        std::fs::remove_file(f.root.path(FILE)).unwrap();
        assert_eq!(run(&f, &k, None, 1_767_225_599, &["add", A]).await, 0);
        assert!(f.root.read(FILE).unwrap().is_none());
    }

    #[allow(clippy::unused_async, reason = "handlers are async")]
    async fn dump(_: Call, (): ()) -> Result<Value, HandlerError> {
        Ok(
            json!({"interface": [{"interface": "lan", "l3_device": "br-lan"}, {"interface": "wan", "l3_device": "eth1"}]}),
        )
    }

    #[tokio::test]
    async fn neighbours_count_only_inside() {
        let f = fixture();
        let fake = FakeUbusd::start().unwrap();
        let server = Bus::start_at(
            fake.path(),
            vec![Object::new("network.interface").method("dump", NO_ARGS, dump)],
        );
        server.connected(Duration::from_secs(5)).await.unwrap();
        let bus = Bus::start_at(fake.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();
        let n = |ifindex, state, mac: &str| Neighbor {
            family: AF_INET,
            ifindex,
            state,
            dst: None,
            lladdr: nl80211::parse_mac(mac).map(Vec::from),
            confirmed: None,
        };
        let k = FakeKernel {
            neigh: vec![
                n(5, 0x02, "02:ff:00:00:00:01"),
                n(3, 0x02, "02:ff:00:00:00:02"),
                n(5, 0x04, "02:ff:00:00:00:11"),
            ],
            stations: vec!["02:ee:00:00:00:07".into()],
        };
        let env = Env {
            only: Some("rtnl,nl80211".into()),
            ..Env::default()
        };
        let f = Fixture { env, ..f };
        assert_eq!(run(&f, &k, Some(&bus), NOW, &["add", A]).await, 0);
        assert_eq!(entry(&f, "02:ff:00:00:00:01"), Some(json!([NOW, NOW])));
        assert_eq!(entry(&f, "02:ff:00:00:00:02"), None);
        // stale: not present by itself
        assert_eq!(entry(&f, "02:ff:00:00:00:11"), None);
        assert_eq!(entry(&f, "02:ee:00:00:00:07"), Some(json!([NOW, NOW])));
        // a neighbour event: only for a MAC inside
        assert_eq!(
            run(
                &f,
                &k,
                Some(&bus),
                NOW,
                &["add", "02:ff:00:00:00:02", "neigh"]
            )
            .await,
            0
        );
        assert_eq!(entry(&f, "02:ff:00:00:00:02"), None);
        assert_eq!(
            run(
                &f,
                &k,
                Some(&bus),
                NOW,
                &["add", "02:ff:00:00:00:11", "neigh"]
            )
            .await,
            0
        );
        assert_eq!(entry(&f, "02:ff:00:00:00:11"), Some(json!([NOW, NOW])));
        assert_eq!(
            run(
                &f,
                &k,
                Some(&bus),
                NOW,
                &["add", "02:ff:00:00:00:13", "neigh"]
            )
            .await,
            0
        );
        assert_eq!(entry(&f, "02:ff:00:00:00:13"), None);
        // a DHCP event is taken as it comes
        assert_eq!(
            run(
                &f,
                &k,
                Some(&bus),
                NOW,
                &["add", "02:ff:00:00:00:14", "dhcp"]
            )
            .await,
            0
        );
        assert_eq!(entry(&f, "02:ff:00:00:00:14"), Some(json!([NOW, NOW])));
    }

    #[tokio::test]
    async fn a_record_it_cant_read_is_kept() {
        let f = fixture();
        std::fs::create_dir_all(f.root.path("/etc/milkflint")).unwrap();
        std::fs::write(f.root.path(FILE), "not json {").unwrap();
        let k = FakeKernel::default();
        assert_eq!(run(&f, &k, None, NOW, &["add", A]).await, 0);
        assert_eq!(
            f.root.read(format!("{FILE}.bad")).unwrap().as_deref(),
            Some("not json {")
        );
        assert_eq!(entry(&f, A), Some(json!([NOW, NOW])));
        // an entry that isn't a list: ucode's exception, the record left alone
        std::fs::write(
            f.root.path(FILE),
            format!("{{\"since\":{NOW},\"devices\":{{\"{A}\":\"x\"}}}}"),
        )
        .unwrap();
        assert_eq!(run(&f, &k, None, NOW, &["add", A]).await, 254);
    }

    #[tokio::test]
    async fn in_ram_unless_kept_and_moved_by_the_switch() {
        let f = fixture();
        let k = FakeKernel::default();
        let switch = |on: bool| {
            std::fs::write(
                f.root.path("/etc/config/milkflint"),
                format!(
                    "config logs 'logs'\n\toption persist_seen '{}'\n",
                    u8::from(on)
                ),
            )
            .unwrap();
        };
        // as a router comes: in RAM only
        switch(false);
        assert_eq!(run(&f, &k, None, NOW, &["add", A]).await, 0);
        assert!(f.root.read(FILE_RAM).unwrap().unwrap().contains(A));
        assert!(!f.root.exists(FILE));
        // kept: the next run moves it to the storage, merged with an older record left there
        let b = "02:bb:00:00:00:02";
        std::fs::create_dir_all(f.root.path("/etc/milkflint")).unwrap();
        std::fs::write(
            f.root.path(FILE),
            format!(
                "{{ \"since\": {}, \"devices\": {{ \"{b}\": [ {}, {} ] }} }}",
                NOW - 1000,
                NOW - 1000,
                NOW - 900
            ),
        )
        .unwrap();
        switch(true);
        assert_eq!(read_record(&f.root).unwrap()["since"], json!(NOW - 1000));
        assert_eq!(run(&f, &k, None, NOW + 86_400, &["update", A]).await, 0);
        assert!(!f.root.exists(FILE_RAM));
        assert_eq!(entry(&f, A), Some(json!([NOW, NOW + 86_400])));
        assert_eq!(entry(&f, b), Some(json!([NOW - 1000, NOW - 900])));
        let kept: Value = serde_json::from_str(&f.root.read(FILE).unwrap().unwrap()).unwrap();
        assert_eq!(kept["since"], json!(NOW - 1000));
        // off again: read from the storage until a run moves it to RAM
        switch(false);
        assert!(read_record(&f.root).unwrap()["devices"].get(A).is_some());
        assert_eq!(run(&f, &k, None, NOW + 86_400, &["update", A]).await, 0);
        assert!(!f.root.exists(FILE));
        assert!(f.root.read(FILE_RAM).unwrap().unwrap().contains(b));
    }

    #[tokio::test]
    async fn waits_for_the_lock_then_gives_up() {
        let f = fixture();
        std::fs::create_dir_all(f.root.path(RUN)).unwrap();
        let held = FileLock::acquire(&lock_path(&f.root)).unwrap();
        let k = FakeKernel::default();
        let t0 = std::time::Instant::now();
        assert_eq!(run(&f, &k, None, NOW, &["add", A]).await, 1);
        assert!(t0.elapsed() >= Duration::from_secs(4));
        drop(held);
        assert_eq!(run(&f, &k, None, NOW, &["add", A]).await, 0);
    }
}
