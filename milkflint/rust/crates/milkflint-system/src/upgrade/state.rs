//! What the router knows of an upgrade: its image, its packages and the step
//! under way.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;

use super::image::Contents;
use super::releases::Found;
use super::wire::{File, Image, Load, Plan, Problem, Reason, Stage, Transfer};

#[derive(Debug, Default)]
pub(super) struct State {
    pub stage: Stage,
    pub image: Option<Image>,
    pub contents: Option<Contents>,
    pub plan: Option<Plan>,
    pub transfer: Option<Transfer>,
    pub problem: Option<Problem>,
    /// The packages downloaded, and the SHA-256 of each file they take.
    pub sums: BTreeMap<String, String>,
    /// Packages that failed to download and were then left out.
    pub skipped: BTreeMap<String, Option<Reason>>,
    /// Packages the user doesn't want back (`forget`): the next firmware
    /// doesn't hear of them. It outlives the image, as `found` does.
    pub dropped: BTreeSet<String>,
    /// The newest release, as last looked up.
    pub found: Option<Found>,
    /// Counts the steps: one that was stopped can't write over the next.
    pub turn: u64,
    pub job: Option<tokio::task::AbortHandle>,
}

impl State {
    /// A step is running.
    pub(super) const fn busy(&self) -> bool {
        matches!(
            self.stage,
            Stage::Fetching | Stage::Checking | Stage::Downloading | Stage::Starting
        )
    }

    /// Runs a step on its own.
    pub(super) fn run<F: Future<Output = ()> + Send + 'static>(&mut self, work: F) {
        self.job = Some(tokio::spawn(work).abort_handle());
    }

    /// The plan arrives. What was taken off the list while the feeds were
    /// asked is taken off it too, and what can come along after all is a
    /// choice again.
    pub(super) fn take_in(&mut self, arrived: Option<Plan>) {
        self.plan = arrived;
        let Some(plan) = &mut self.plan else {
            return;
        };
        let dropped = &mut self.dropped;
        plan.packages
            .retain(|p| p.now.is_some() || !dropped.contains(&p.name));
        dropped.retain(|name| {
            plan.packages
                .iter()
                .any(|p| p.name == *name && p.stays_behind())
        });
    }

    /// Whether a step that's running, or sysupgrade, has one of `names`.
    pub(super) fn has_in_hand(&self, names: &BTreeSet<String>) -> bool {
        match self.stage {
            Stage::Starting => true,
            Stage::Downloading => self.chosen(names),
            _ => false,
        }
    }

    /// Whether one of `names` was chosen to download.
    pub(super) fn chosen(&self, names: &BTreeSet<String>) -> bool {
        self.transfer
            .iter()
            .flat_map(|t| &t.packages)
            .any(|p| names.contains(&p.name))
    }

    /// `names` aren't wanted back. Those left behind earlier are gone from
    /// the plan; those installed now stay on it until the upgrade.
    pub(super) fn forget(&mut self, names: &BTreeSet<String>) {
        let Some(plan) = &mut self.plan else {
            // it's on its way, with what was on the list before
            if self.busy() {
                self.dropped.extend(names.iter().cloned());
            }
            return;
        };
        let failed = |name: &str| {
            let mut chosen = self.transfer.iter().flat_map(|t| &t.packages);
            self.skipped.contains_key(name)
                || chosen.any(|p| p.name == name && p.state == Load::Failed)
        };
        let rows = || plan.packages.iter().filter(|p| names.contains(&p.name));
        let kept = rows().filter(|p| p.now.is_some() && (p.stays_behind() || failed(&p.name)));
        self.dropped.extend(kept.map(|p| p.name.clone()));
        let gone: BTreeSet<String> = rows()
            .filter(|p| p.now.is_none())
            .map(|p| p.name.clone())
            .collect();
        // `Plan::files` stays as it is: the other packages count on its order
        plan.packages.retain(|p| !gone.contains(&p.name));
        self.skipped.retain(|name, _| !gone.contains(name));
        if self.chosen(&gone) {
            // the others are still here, but no longer add up to the choice
            self.stage = Stage::Ready;
            self.sums.clear();
            if let Some(t) = &mut self.transfer {
                t.packages.retain(|p| !gone.contains(&p.name));
            }
            self.transfer = self.transfer.take().filter(|t| !t.packages.is_empty());
        }
    }

    /// The files `names` take between them, each once.
    pub(super) fn files<'a>(&self, names: impl Iterator<Item = &'a str>) -> Vec<&File> {
        let Some(plan) = &self.plan else {
            return Vec::new();
        };
        let places: BTreeSet<usize> = names
            .filter_map(|n| plan.packages.iter().find(|p| p.name == n))
            .flat_map(|p| p.needs.iter().copied())
            .collect();
        places
            .into_iter()
            .filter_map(|i| plan.files.get(i))
            .collect()
    }
}
