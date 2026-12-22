//! Installing the packages an upgrade brought along, at the new firmware's
//! first start.
//!
//! From the parcel (`carry`) alone, with no network, after
//! everything else has started. It's a process of its own
//! (`/etc/init.d/milkflint-upgrade`), so whatever happens to it, the router
//! is up. What it did is in `RECORD`, written before and after each
//! package, so a power cut in the middle is known: the package it happened
//! at gets one more try, after the others, and then it's given up on.

use std::collections::BTreeSet;
use std::io;
use std::path::Path;
use std::time::Duration;

use milkflint_core::fs::FileLock;
use milkflint_sys::{Cmd, Root, Runner, SystemRunner, pkgdb::APK_INSTALLED};

use super::added::{WORLD, installed, service_scripts, valid_service, world_name};
use super::carry::{CARRIED, MANIFEST, Parcel, reason};
use super::wire::{Carried, Outcome, Reason, Record, tail};
use crate::pkg_update::{RUN, updater::LOCK};

/// How the last upgrade's packages got on. Beside the parcel, not in `/etc`:
/// no backup and no later upgrade takes it along.
pub(super) const RECORD: &str = "/usr/lib/milkflint/upgrade.json";
/// Stands in for a turned-off service's script while its package installs.
pub(super) const STAND_IN: &str = "/usr/libexec/milkflint/service-off";
const APK: &str = "/usr/bin/apk";
/// Starts a package's install is begun at before it's given up.
const TRIES: u32 = 2;
/// Starts that work on a parcel, whatever happens.
const RUNS: u32 = 6;

pub(super) fn record(root: &Root) -> Option<Record> {
    serde_json::from_str(&root.read(RECORD).ok().flatten()?).ok()
}

pub(super) fn save(root: &Root, record: &Record) -> io::Result<()> {
    root.write_json(RECORD, &serde_json::to_value(record)?, 0o600)
}

/// Beside a script while [`STAND_IN`] is in its place, when it isn't the
/// package's: the user's own version of it, kept over the upgrade.
const ASIDE: &str = "milkflint-aside";

/// Whether the stand-in is in `script`'s place.
pub(super) fn held(script: &Path) -> bool {
    std::fs::read_link(script).is_ok_and(|to| to == Path::new(STAND_IN))
}

/// A turned-off service whose package isn't installed yet gets a stand-in
/// that does nothing. apk leaves a link in `/etc/init.d` alone and puts the
/// package's own script beside it (`.apk-new`), so what the package's setup
/// turns on and starts is the stand-in: the service never runs.
pub(super) fn hold(root: &Root, off: &BTreeSet<String>) {
    let database = root.read_or_empty(APK_INSTALLED);
    let owned = service_scripts(&database);
    for name in off.iter().filter(|n| valid_service(n)) {
        if owned.contains(name.as_str()) {
            continue;
        }
        let script = root.path(format!("/etc/init.d/{name}"));
        if held(&script) {
            continue;
        }
        let aside = root.path(format!("/etc/init.d/{name}.{ASIDE}"));
        let placed = match std::fs::rename(&script, aside) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => std::os::unix::fs::symlink(STAND_IN, &script),
        };
        if let Err(e) = placed {
            tracing::warn!("couldn't hold {name} back: {e}");
        }
    }
}

/// The scripts themselves in place of the stand-ins, turned off. Whatever
/// was cut off, the next start does this first (its init script looks for
/// a stand-in as well as for a parcel).
pub(super) fn release(root: &Root) {
    for name in root.list("/etc/init.d") {
        let script = root.path(format!("/etc/init.d/{name}"));
        if !held(&script) {
            continue;
        }
        let beside = |ending: &str| root.path(format!("/etc/init.d/{name}.{ending}"));
        let own = [beside(ASIDE), beside("apk-new")]
            .into_iter()
            .find(|p| std::fs::symlink_metadata(p).is_ok());
        let done = own.map_or_else(
            || std::fs::remove_file(&script),
            |own| std::fs::rename(own, &script),
        );
        if let Err(e) = done {
            tracing::warn!("couldn't put {name}'s own script back: {e}");
        }
    }
}

/// Takes a request that wasn't met out of apk's world, where it would be
/// tried again with every later install.
async fn withdraw<R: Runner>(root: &Root, runner: &R, name: &str, offline: &[&str]) {
    if root.read_or_empty(WORLD).lines().any(|s| s == name) {
        let cmd = Cmd::new(APK)
            .args(offline)
            .args(["del", name])
            .timeout(Duration::from_mins(1));
        if !runner.run(cmd).await.is_ok_and(|o| o.success()) {
            tracing::warn!("couldn't withdraw the request for {name}");
        }
    }
}

/// apk without the network, over the parcel.
const OFFLINE: &[&str] = &[
    "--no-network",
    "--cache-dir",
    "/usr/lib/milkflint/carried/cache",
];

/// Installs one package, from the parcel or the feeds.
///
/// `Ok`: it's installed (with what went wrong in its setup, if something did).
pub(super) async fn install_one<R: Runner>(
    root: &Root,
    runner: &R,
    name: &str,
    parcel: bool,
) -> Result<Option<Reason>, Reason> {
    let world = root.read(WORLD).ok().flatten().ok_or(Reason::Apk)?;
    let here = || {
        installed(root)
            .map(|db| db.contains_key(name))
            .map_err(|_| Reason::Apk)
    };
    if here()? {
        return Ok(None);
    }
    if world
        .split_ascii_whitespace()
        .any(|s| s != name && world_name(s.trim_start_matches('!')) == name)
    {
        // never in place of a version or an exclusion the user asked for;
        // the bare name is what a power cut left of the last attempt
        return Err(Reason::Conflict);
    }
    let offline = if parcel { OFFLINE } else { &[] };
    let out = runner
        .run(
            Cmd::new(APK)
                .args(offline)
                .args(["--wait", "60", "add", name])
                .timeout(Duration::from_mins(5))
                .merge_stderr(),
        )
        .await;
    let (ok, said) = out.map_or_else(
        |e| (false, e.to_string()),
        |o| (o.success(), o.stdout_text()),
    );
    if here()? {
        return Ok((!ok).then_some(Reason::Setup));
    }
    tracing::warn!(
        "couldn't install {name}: {}",
        tail(&said).unwrap_or_default()
    );
    withdraw(root, runner, name, offline).await;
    let otherwise = if parcel {
        Reason::Apk
    } else {
        Reason::Download
    };
    Err(if said.contains("(no such package)") && !parcel {
        Reason::NotInFeeds
    } else {
        reason(&said, otherwise)
    })
}

/// The parcel goes, its list last: a start that finds the list goes on with
/// this.
fn clear(root: &Root) -> io::Result<()> {
    let dir = root.path(CARRIED);
    let mut names = root.list(CARRIED);
    names.sort_by_key(|name| name == MANIFEST);
    for name in names {
        let path = dir.join(name);
        if path.is_dir() {
            std::fs::remove_dir_all(path)?;
        } else {
            std::fs::remove_file(path)?;
        }
    }
    Ok(())
}

/// A parcel's record before anything is done with it.
fn untouched(parcel: &Parcel) -> Record {
    Record {
        from: parcel.from.clone(),
        packages: parcel
            .packages
            .iter()
            .map(|name| Carried {
                name: name.clone(),
                state: Outcome::Waiting,
                reason: None,
                tries: 0,
            })
            .collect(),
        later: parcel.later.clone(),
        off: parcel.off.clone(),
        ..Record::default()
    }
}

/// How the last upgrade's packages stand: the record, or the parcel it will
/// be about.
pub(super) fn last(root: &Root) -> Option<Record> {
    record(root).or_else(|| {
        Parcel::read(&root.path(format!("{CARRIED}/{MANIFEST}")))
            .ok()
            .map(|p| untouched(&p))
    })
}

/// Whether a parcel is waiting.
pub(super) fn waiting(root: &Root) -> bool {
    root.exists(format!("{CARRIED}/{MANIFEST}"))
}

/// One start's work on the parcel, [`RUNS`] starts at most. Without a record
/// no start could tell what the one before it did, so if that can't be
/// written this one is the last: the parcel goes, which makes room.
///
/// # Errors
/// The record can't be written even then, or the parcel can't be removed.
pub(super) async fn run<R: Runner>(root: &Root, runner: &R) -> io::Result<()> {
    release(root);
    if !waiting(root) {
        return Ok(());
    }
    let parcel = match Parcel::read(&root.path(format!("{CARRIED}/{MANIFEST}"))) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!("the packages of the last upgrade can't be used: {e}");
            return clear(root);
        }
    };
    let mut log = record(root).unwrap_or_else(|| untouched(&parcel));
    if log.finished {
        return clear(root);
    }
    let done = work(root, runner, &parcel, &mut log).await;
    release(root);
    log.finished = true;
    if let Err(e) = done.and_then(|()| save(root, &log)) {
        tracing::error!("can't note how the upgrade's packages get on: {e}");
        for p in &mut log.packages {
            if matches!(p.state, Outcome::Waiting | Outcome::Installing) {
                (p.state, p.reason) = (Outcome::Failed, Some(Reason::Space));
            }
        }
        clear(root)?;
        return save(root, &log);
    }
    clear(root)
}

/// Installs what isn't yet, each noted before and after.
async fn work<R: Runner>(
    root: &Root,
    runner: &R,
    parcel: &Parcel,
    log: &mut Record,
) -> io::Result<()> {
    log.runs = log.runs.saturating_add(1);
    let give_up = log.runs > RUNS;
    for p in &mut log.packages {
        if p.state == Outcome::Installing || (give_up && p.state == Outcome::Waiting) {
            let again = p.tries < TRIES && !give_up;
            p.state = if again {
                Outcome::Waiting
            } else {
                Outcome::Failed
            };
            p.reason = (!again).then_some(Reason::Interrupted);
        }
    }
    save(root, log)?;
    for p in &log.packages {
        if p.reason == Some(Reason::Interrupted) {
            withdraw(root, runner, &p.name, OFFLINE).await;
        }
    }
    // those not tried yet first, so one that stops the router can't keep the
    // others from being installed
    let mut order: Vec<usize> = (0..log.packages.len()).collect();
    order.sort_by_key(|i| log.packages.get(*i).map(|p| p.tries));
    hold(root, &parcel.off);
    for i in order {
        let Some(name) = log
            .packages
            .get_mut(i)
            .filter(|p| p.state == Outcome::Waiting)
            .map(|p| {
                p.state = Outcome::Installing;
                p.tries = p.tries.saturating_add(1);
                p.name.clone()
            })
        else {
            continue;
        };
        save(root, log)?;
        let result = install_one(root, runner, &name, true).await;
        if let Some(p) = log.packages.get_mut(i) {
            (p.state, p.reason) = match result {
                Ok(problem) => (Outcome::Installed, problem),
                Err(reason) => (Outcome::Failed, Some(reason)),
            };
        }
        save(root, log)?;
    }
    Ok(())
}

/// The init script that runs this at the first start.
const SERVICE: &str = "milkflint-upgrade";

/// Turns the first start's install on if someone turned it off: sysupgrade
/// turns off in the new firmware what's off in this one.
pub(super) async fn turn_on<R: Runner>(root: &Root, runner: &R) {
    let on = root
        .list("/etc/rc.d")
        .iter()
        .any(|link| link.starts_with('S') && link.get(3..) == Some(SERVICE));
    if on {
        return;
    }
    let cmd = Cmd::new(format!("/etc/init.d/{SERVICE}")).arg("enable");
    if !runner.run(cmd).await.is_ok_and(|o| o.success()) {
        tracing::warn!("couldn't turn {SERVICE} on");
    }
}

/// Held while the first start's install runs: a lock of its own, so asking
/// about it never gets in another package install's way.
pub(super) const RUNNING: &str = "/var/run/milkflint/upgrade-packages.lock";

/// Whether it's running now.
pub(super) fn running(root: &Root) -> bool {
    FileLock::held(&root.path(RUNNING))
}

/// Waits for a lock, without keeping the process from being stopped.
async fn locked(root: &Root, path: &str) -> io::Result<FileLock> {
    loop {
        if let Some(guard) = FileLock::try_acquire(&root.path(path))? {
            return Ok(guard);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// `/usr/libexec/milkflint/upgrade-packages`: one start's work, once no
/// other package install is running. Gives its exit status.
pub async fn start() -> u8 {
    let root = Root::system();
    let work = async {
        std::fs::create_dir_all(root.path(RUN))?;
        let _running = locked(&root, RUNNING).await?;
        // one apk at a time: the package updater and the Packages page wait
        let _apk = locked(&root, LOCK).await?;
        run(&root, &SystemRunner).await
    };
    match work.await {
        Ok(()) => 0,
        Err(e) => {
            tracing::error!("the upgrade's packages: {e}");
            1
        }
    }
}
