//! The Packages page: what the user added, and installing from the feeds
//! what an upgrade couldn't bring along. Only names on one of the two lists
//! (the last upgrade's record, LuCI's `sysupgrade -k` list), and only when
//! chosen. A name stays on the record, over later upgrades too, until it's
//! installed, left out of an upgrade that could bring it, or taken off:
//! `forget`, here or while an upgrade is looked at.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::Arc;
use std::time::Duration;

use milkflint_core::{fs::FileLock, lock};
use milkflint_sys::{Cmd, Root, Runner, pkgdb::APK_INSTALLED};

use super::Upgrade;
use super::added::{Added, Installed, additions, installed, luci_list, service_scripts};
use super::install::{hold, install_one, last, record, release, running, save, waiting};
use super::wire::{Ask, Code, Done, Outcome, PackageStatus, Reason, Record, Row, Stage, Started};
use crate::pkg_update::{RUN, updater::LOCK};

/// What the last upgrade left out, with why.
fn left(record: &Record) -> BTreeMap<String, Option<Reason>> {
    record
        .packages
        .iter()
        .filter(|p| p.state != Outcome::Installed)
        .map(|p| (p.name.clone(), p.reason))
        .chain(record.later.iter().map(|l| (l.name.clone(), l.reason)))
        .collect()
}

/// What earlier upgrades couldn't bring and still isn't installed.
fn unmet(root: &Root, here: &BTreeMap<String, Installed>) -> BTreeMap<String, Option<Reason>> {
    let mut list = last(root).as_ref().map_or_default(left);
    list.retain(|name, _| !here.contains_key(name));
    list
}

/// [`unmet`], or all of the list when apk's database can't be read.
pub(super) fn left_behind(root: &Root) -> BTreeMap<String, Option<Reason>> {
    unmet(root, &installed(root).unwrap_or_default())
}

/// The packages for the next upgrade to bring: those `added`, and [`unmet`].
pub(super) fn with_unmet(root: &Root, mut added: Vec<Added>) -> io::Result<Vec<Added>> {
    let missing = unmet(root, &installed(root)?);
    added.extend(missing.into_iter().map(|(name, reason)| Added {
        name,
        version: None,
        ask: (reason == Some(Reason::Interrupted)).then_some(Ask::Interrupted),
        service_off: false,
    }));
    added.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(added)
}

/// The services that were off when their packages went missing: nothing of
/// them is here now to tell it from.
pub(super) fn still_off(root: &Root) -> BTreeSet<String> {
    let Ok(here) = installed(root) else {
        return BTreeSet::new();
    };
    if unmet(root, &here).is_empty() {
        return BTreeSet::new();
    }
    let database = root.read_or_empty(APK_INSTALLED);
    let owned = service_scripts(&database);
    let mut off = last(root).map_or_default(|r| r.off);
    off.retain(|name| !owned.contains(name.as_str()));
    off
}

impl<R: Runner + 'static> Upgrade<R> {
    /// The packages to offer, and whether LuCI's list named them.
    fn missing(
        &self,
        here: &BTreeMap<String, Installed>,
    ) -> (BTreeMap<String, Option<Reason>>, bool) {
        let mut list = unmet(&self.root, here);
        if !list.is_empty() {
            return (list, false);
        }
        list.extend(luci_list(&self.root).into_iter().map(|name| (name, None)));
        list.retain(|name, _| !here.contains_key(name));
        let luci = !list.is_empty();
        (list, luci)
    }

    /// The first start's install is running.
    pub(super) fn installing(&self) -> bool {
        waiting(&self.root) && last(&self.root).is_some_and(|r| !r.finished) && running(&self.root)
    }

    pub(super) fn package_status(&self) -> PackageStatus {
        let Ok(here) = installed(&self.root) else {
            return PackageStatus {
                error: Some(Code::Database),
                ..PackageStatus::default()
            };
        };
        let added = additions(&self.root);
        let (missing, luci) = self.missing(&here);
        PackageStatus {
            known: added.is_ok(),
            added: added
                .unwrap_or_default()
                .into_iter()
                .map(|a| Row {
                    name: a.name,
                    version: a.version,
                    reason: None,
                })
                .collect(),
            missing: missing
                .into_iter()
                .map(|(name, reason)| Row {
                    name,
                    version: None,
                    reason,
                })
                .collect(),
            luci,
            installing: self.installing(),
            progress: lock(&self.restore).clone(),
            error: None,
        }
    }

    /// Installs the chosen names from the feeds, one after another.
    pub(super) fn restore_packages(self: &Arc<Self>, chosen: &BTreeSet<String>) -> Started {
        let mut progress = lock(&self.restore);
        if progress.busy || self.installing() || lock(&self.state).stage == Stage::Starting {
            return Started::no(Code::Busy);
        }
        let Ok(here) = installed(&self.root) else {
            return Started::no(Code::Database);
        };
        let (missing, _) = self.missing(&here);
        if !chosen
            .iter()
            .all(|n| missing.contains_key(n) || here.contains_key(n))
        {
            return Started::no(Code::Missing);
        }
        let names: Vec<String> = chosen
            .iter()
            .filter(|n| !here.contains_key(*n))
            .cloned()
            .collect();
        if names.is_empty() {
            return Started::no(Code::Missing);
        }
        progress.busy = true;
        progress.error = None;
        progress.failed.retain(|n| !chosen.contains(n));
        drop(progress);
        let up = Arc::clone(self);
        drop(tokio::spawn(async move {
            let result = up.restore(names).await;
            let mut finished = lock(&up.restore);
            finished.busy = false;
            finished.current = None;
            finished.error = result.err();
        }));
        Started::YES
    }

    /// One attempt for each. A feed that can't be read makes `apk update`
    /// fail even when the others have everything: that only counts when a
    /// package didn't install.
    pub(super) async fn restore(&self, names: Vec<String>) -> Result<(), Code> {
        std::fs::create_dir_all(self.root.path(RUN)).map_err(|_| Code::Lock)?;
        let _guard = FileLock::try_acquire(&self.root.path(LOCK))
            .map_err(|_| Code::Lock)?
            .ok_or(Code::Lock)?;
        let update = Cmd::new("/usr/bin/apk")
            .args(["update", "--timeout", "10"])
            .timeout(Duration::from_mins(1));
        let refreshed = self.runner.run(update).await.is_ok_and(|o| o.success());
        let off = record(&self.root).map_or_default(|r| r.off);
        release(&self.root);
        hold(&self.root, &off);
        let mut failed = false;
        for name in names {
            lock(&self.restore).current = Some(name.clone());
            let result = install_one(&self.root, &*self.runner, &name, false).await;
            if result.is_err() {
                failed = true;
                let _ = lock(&self.restore).failed.insert(name.clone());
            }
            self.note(&name, result);
        }
        release(&self.root);
        if failed && !refreshed {
            return Err(Code::Feed);
        }
        Ok(())
    }

    /// Keeps the last upgrade's record true.
    fn note(&self, name: &str, result: Result<Option<Reason>, Reason>) {
        let _one = lock(&self.restore);
        let Some(mut log) = record(&self.root) else {
            return;
        };
        let (state, reason) = match result {
            Ok(problem) => (Outcome::Installed, problem),
            Err(reason) => (Outcome::Failed, Some(reason)),
        };
        for p in log.packages.iter_mut().filter(|p| p.name == name) {
            (p.state, p.reason) = (state, reason);
        }
        if state == Outcome::Installed {
            log.later.retain(|l| l.name != name);
        }
        for l in log.later.iter_mut().filter(|l| l.name == name) {
            l.reason = reason;
        }
        if let Err(e) = save(&self.root, &log) {
            tracing::warn!("couldn't note {name}: {e}");
        }
    }

    /// `names` aren't wanted back. What earlier upgrades couldn't bring is
    /// off the list at once; what's installed now stays until the upgrade
    /// being looked at, which then leaves no word of it.
    pub(super) fn forget(&self, names: &BTreeSet<String>) -> Done {
        const NO: Done = Done { done: false };
        let Some(_quiet) = self.quiet() else {
            return NO;
        };
        let mut state = lock(&self.state);
        if state.has_in_hand(names) {
            return NO;
        }
        match record(&self.root) {
            Some(mut log) if log.finished => {
                log.packages
                    .retain(|p| p.state == Outcome::Installed || !names.contains(&p.name));
                log.later.retain(|l| !names.contains(&l.name));
                if save(&self.root, &log).is_err() {
                    return NO;
                }
            }
            // the first start's install has still to make its record
            Some(_) => return NO,
            None if waiting(&self.root) => return NO,
            // no list of this router's, and no image being looked at
            None if state.plan.is_none() && !state.busy() => return NO,
            None => {}
        }
        state.forget(names);
        drop(state);
        Done { done: true }
    }

    /// Takes [`Self::forget`] back for packages that are installed now.
    pub(super) fn remember(&self, names: &BTreeSet<String>) -> Done {
        let mut state = lock(&self.state);
        let done = state.stage != Stage::Starting;
        if done {
            state.dropped.retain(|name| !names.contains(name));
        }
        drop(state);
        Done { done }
    }

    /// The user has seen how the last upgrade went. What it left out stays
    /// on the Packages page.
    pub(super) fn dismiss(&self) -> Done {
        let _one = lock(&self.restore);
        let done = !waiting(&self.root)
            && record(&self.root)
                .filter(|r| r.finished)
                .is_some_and(|r| save(&self.root, &Record { seen: true, ..r }).is_ok());
        Done { done }
    }
}
