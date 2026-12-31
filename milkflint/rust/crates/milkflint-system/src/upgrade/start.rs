//! The image, the packages and the user's own files, handed to sysupgrade.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::sync::Arc;
use std::time::Duration;

use milkflint_core::lock;
use milkflint_sys::{Cmd, Runner};
use tokio::sync::oneshot;

use super::carry::{self, Parcel};
use super::files::{Before, LIST};
use super::state::State;
use super::wire::{Code, File, Later, Problem, Reason, Stage, StartArgs, Started};
use super::{ARCHIVE, GONE_BY, IMAGE, Upgrade, added, install, plan, restore};

/// A parcel to make up.
struct Load {
    parcel: Parcel,
    /// Each file's SHA-256, by its name in the cache.
    sums: BTreeMap<String, String>,
    /// What its packages take once they're installed.
    installed: u64,
}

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
    /// `packages` says so, and the user's own files named in `files`.
    /// Everything that can stop it is checked first.
    ///
    /// The work is a job of its own, and the answer waits for its first
    /// half: a caller that stops waiting leaves no step half done, and
    /// `status` says how it went.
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
        if args.image.as_ref().is_some_and(|sha| *sha != image.sha256) {
            return Err(Code::Changed);
        }
        if !(image.valid || (force && image.forceable)) || (keep && !image.allow_backup) {
            return Err(Code::Image);
        }
        let takes = keep && !force && image.carries;
        if brings && !(takes && state.stage == Stage::Downloaded) {
            return Err(Code::Packages);
        }
        let here = || state.transfer.iter().flat_map(|t| &t.packages);
        if brings
            && args.names.as_ref().is_some_and(|names| {
                here().count() != names.len() || !here().all(|p| names.contains(&p.name))
            })
        {
            return Err(Code::Changed);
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
            .filter(|p| !p.packages.is_empty() || !p.later.is_empty())
            .map(|p| {
                let files = state.files(p.packages.iter().map(String::as_str));
                let sum = |sum: u64, f: &&File| sum.saturating_add(f.installed);
                let installed = files.iter().fold(0, sum);
                Load {
                    parcel: p,
                    sums,
                    installed,
                }
            });
        state.turn = state.turn.saturating_add(1);
        state.stage = Stage::Starting;
        state.problem = None;
        let (turn, up) = (state.turn, Arc::clone(self));
        state.run(async move {
            let mut cmd = sysupgrade(&args);
            let list = match up.along(keep, &args, parcel).await {
                Ok((list, carries)) => {
                    if carries {
                        cmd = cmd.env(carry::TAKE, "1");
                    }
                    list
                }
                Err(problem) => {
                    let code = problem.code;
                    up.with(turn, |s| {
                        s.stage = before;
                        s.problem = Some(problem);
                    });
                    tell.send(Started::no(code)).unwrap_or(());
                    return;
                }
            };
            tell.send(Started::YES).unwrap_or(());
            up.flash(turn, before, cmd, list).await;
        });
        drop(state);
        Ok(())
    }

    /// Everything that comes along besides the settings. The user's list is
    /// last: until then nothing on the router's storage has changed.
    async fn along(
        &self,
        keep: bool,
        args: &StartArgs,
        load: Option<Load>,
    ) -> Result<(Option<Before>, bool), Problem> {
        let choice = if keep {
            self.choose(&args.files).await?
        } else {
            None
        };
        if let Some(choice) = &choice {
            plan::holds(0, 0, self.sizes(&choice.kept).await?).map_err(Problem::new)?;
        }
        let carries = match load {
            Some(load) => self.pack(load, choice.as_ref().map(|c| &c.kept)).await?,
            None => false,
        };
        let list = choice.map(|c| self.keep(c)).transpose();
        if list.is_err() {
            carry::hide(&self.host).await;
        }
        Ok((list?, carries))
    }

    /// Makes the parcel up. Gives whether there's one for sysupgrade to take.
    async fn pack(&self, load: Load, kept: Option<&Vec<OsString>>) -> Result<bool, Problem> {
        let only_a_list = load.parcel.packages.is_empty();
        match self.wrap(load, kept).await {
            Ok(()) => Ok(true),
            // the list of what to offer again isn't worth stopping for
            Err(e) if only_a_list => {
                tracing::warn!("couldn't bring the package list: {e:?}");
                Ok(false)
            }
            Err(problem) => Err(problem),
        }
    }

    /// The router's sizes, with `kept` in the settings' archive.
    async fn sizes(&self, kept: &[OsString]) -> Result<plan::Sizes, Problem> {
        let (root, kept) = (self.root.clone(), kept.to_vec());
        tokio::task::spawn_blocking(move || plan::sizes(&root, &kept))
            .await
            .map_err(|e| Problem::said(Code::Listing, &e.to_string()))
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

    /// `kept`: what the settings' archive takes, when that's known.
    async fn wrap(&self, load: Load, kept: Option<&Vec<OsString>>) -> Result<(), Problem> {
        carry::hide(&self.host).await;
        install::turn_on(&self.host).await;
        let sizes = match kept {
            Some(kept) => self.sizes(kept).await?,
            None => self.sizes(&self.kept(None).await?).await?,
        };
        let root = self.root.clone();
        let pack = move || carry::pack(&root, &load.parcel, &load.sums, load.installed, sizes);
        tokio::task::spawn_blocking(pack)
            .await
            .map_err(|e| Problem::said(Code::Packages, &e.to_string()))??;
        carry::show(&self.host).await
    }

    /// sysupgrade itself: it makes the settings' archive, and only then has
    /// the router's programs ended and the image written. Still being here
    /// means it never got that far.
    async fn flash(&self, turn: u64, before: Stage, cmd: Cmd, list: Option<Before>) {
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
        let back = list.map_or(Ok(()), |list| list.put_back(&self.root));
        let problem = match back {
            Ok(()) => Problem::said(Code::Flash, &said),
            Err(e) => {
                tracing::error!("couldn't put {LIST} back: {e}");
                Problem::said(Code::Unrestored, &format!("{said}\n{LIST}: {e}"))
            }
        };
        self.with(turn, |s| {
            s.stage = before;
            s.problem = Some(problem);
        });
    }
}
