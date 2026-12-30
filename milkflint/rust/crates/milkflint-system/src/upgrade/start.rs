//! The image, and the packages, handed to sysupgrade.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use milkflint_core::lock;
use milkflint_sys::{Cmd, Runner};
use tokio::sync::oneshot;

use super::carry::{self, Parcel};
use super::state::State;
use super::wire::{Code, Later, Problem, Reason, Stage, StartArgs, Started};
use super::{ARCHIVE, GONE_BY, IMAGE, Upgrade, added, install, plan, restore};

/// sysupgrade's command for these arguments.
fn sysupgrade(args: &StartArgs) -> Cmd {
    let mut cmd = Cmd::new("/sbin/sysupgrade");
    if args.keep == Some(false) {
        cmd = cmd.arg("-n");
    }
    if args.force == Some(true) {
        cmd = cmd.arg("-F");
    }
    cmd.arg(IMAGE)
}

impl<R: Runner + 'static> Upgrade<R> {
    /// Hands the image to sysupgrade, with the downloaded packages when
    /// `packages` says so. Everything that can stop it is checked first.
    ///
    /// The work is a job of its own, and the answer waits for its first
    /// half: a caller that stops waiting leaves no step half done.
    pub(super) async fn start(self: &Arc<Self>, args: StartArgs) -> Started {
        let (tell, told) = oneshot::channel();
        if let Err(code) = self.hand_over(args, tell) {
            return Started::no(code);
        }
        told.await.unwrap_or(Started::no(Code::Flash))
    }

    fn hand_over(
        self: &Arc<Self>,
        args: StartArgs,
        tell: oneshot::Sender<Started>,
    ) -> Result<(), Code> {
        let keep = args.keep != Some(false);
        let force = args.force == Some(true);
        let brings = args.packages == Some(true);
        let _quiet = self.quiet().ok_or(Code::Busy)?;
        let mut state = lock(&self.state);
        if state.busy() {
            return Err(Code::Busy);
        }
        let image = state
            .image
            .as_ref()
            .filter(|i| self.size(IMAGE) == Some(i.size))
            .ok_or(Code::NoImage)?;
        if !(image.valid || (force && image.forceable)) || (keep && !image.allow_backup) {
            return Err(Code::Image);
        }
        let takes = keep && !force && image.carries;
        if brings && !(takes && state.stage == Stage::Downloaded) {
            return Err(Code::Packages);
        }
        let (before, sums) = if brings {
            (Stage::Downloaded, state.sums.clone())
        } else {
            // the parcel is only a list now: downloads left behind are gone
            Self::give_up(&mut state);
            state.transfer = None;
            state.sums.clear();
            (Stage::Ready, BTreeMap::new())
        };
        // nothing to say to the new firmware: no parcel
        let parcel = takes
            .then(|| self.parcel(&state))
            .filter(|p| !p.packages.is_empty() || !p.later.is_empty());
        state.turn = state.turn.saturating_add(1);
        state.stage = Stage::Starting;
        state.problem = None;
        let (turn, up) = (state.turn, Arc::clone(self));
        state.run(async move {
            let mut cmd = sysupgrade(&args);
            match up.pack(parcel, sums).await {
                Ok(true) => cmd = cmd.env(carry::TAKE, "1"),
                Ok(false) => {}
                Err(problem) => {
                    let code = problem.code;
                    up.with(turn, |s| {
                        s.stage = before;
                        s.problem = Some(problem);
                    });
                    tell.send(Started::no(code)).unwrap_or(());
                    return;
                }
            }
            tell.send(Started::YES).unwrap_or(());
            up.flash(turn, before, cmd).await;
        });
        drop(state);
        Ok(())
    }

    /// Makes the parcel up. Gives whether there's one for sysupgrade to take.
    async fn pack(
        &self,
        parcel: Option<Parcel>,
        sums: BTreeMap<String, String>,
    ) -> Result<bool, Problem> {
        let Some(parcel) = parcel else {
            return Ok(false);
        };
        match self.wrap(&parcel, sums).await {
            Ok(()) => Ok(true),
            // the list of what to offer again isn't worth stopping for
            Err(e) if parcel.packages.is_empty() => {
                tracing::warn!("couldn't bring the package list: {e:?}");
                Ok(false)
            }
            Err(problem) => Err(problem),
        }
    }

    /// What the new firmware hears about the packages: those downloaded
    /// (still in `state` only when they come along), and what can't come.
    fn parcel(&self, state: &State) -> Parcel {
        let chosen = state.transfer.iter().flat_map(|t| &t.packages);
        let packages: Vec<String> = chosen.map(|p| p.name.clone()).collect();
        let couldnt: BTreeMap<String, Option<Reason>> = state.plan.as_ref().map_or_else(
            // the router's own packages couldn't be read: the list goes on
            || restore::left_behind(&self.root),
            |plan| {
                let behind = plan.packages.iter().filter(|p| p.stays_behind());
                behind.map(|p| (p.name.clone(), p.reason)).collect()
            },
        );
        let skipped = state.skipped.iter().map(|(n, r)| (n.clone(), *r));
        Parcel {
            format: carry::FORMAT,
            from: self.now().version,
            later: couldnt
                .into_iter()
                .chain(skipped)
                .filter(|(name, _)| !state.dropped.contains(name))
                .map(|(name, reason)| Later { name, reason })
                .collect(),
            off: added::services_off(&self.root)
                .into_iter()
                .chain(restore::still_off(&self.root))
                .collect(),
            packages,
        }
    }

    async fn wrap(&self, parcel: &Parcel, sums: BTreeMap<String, String>) -> Result<(), Problem> {
        carry::hide(&self.host).await;
        install::turn_on(&self.host).await;
        let sizes = plan::sizes(&self.root, &self.kept().await);
        let (root, list) = (self.root.clone(), parcel.clone());
        tokio::task::spawn_blocking(move || carry::pack(&root, &list, &sums, sizes))
            .await
            .map_err(|e| Problem::said(Code::Packages, &e.to_string()))??;
        carry::show(&self.host).await
    }

    /// sysupgrade itself: it makes the settings' archive, and only then has
    /// the router's programs ended and the image written. Still being here
    /// means it never got that far.
    async fn flash(&self, turn: u64, before: Stage, cmd: Cmd) {
        tokio::time::sleep(self.later).await;
        let out = self
            .runner
            .run(
                cmd.timeout(Duration::from_mins(15))
                    .merge_stderr()
                    .keep_on_drop(),
            )
            .await;
        // OpenWrt can drop the ubus connection after accepting the flash.
        // Even a failed exit then precedes the writer copying the archive.
        // A failure making the archive removes it in sysupgrade itself.
        if out.as_ref().is_ok_and(milkflint_sys::Output::success) || self.root.exists(ARCHIVE) {
            tokio::time::sleep(GONE_BY).await;
            // Still here. Release the memory held by the refused upgrade.
            std::fs::remove_file(self.root.path(ARCHIVE)).unwrap_or(());
        }
        let said = match out {
            Ok(o) => o.stdout_text(),
            Err(e) => e.to_string(),
        };
        tracing::error!("the upgrade didn't start: {said}");
        carry::hide(&self.host).await;
        self.with(turn, |s| {
            s.stage = before;
            s.problem = Some(Problem::said(Code::Flash, &said));
        });
    }
}
