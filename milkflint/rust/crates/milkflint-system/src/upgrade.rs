//! Feature "upgrade" (`milkflint.upgrade`): a new firmware image, from its
//! arrival to sysupgrade, and the packages the user added, which go along.
//!
//! The router keeps the state, not the page: a page that's reloaded, or
//! loses its connection, asks `Upgrade::status` and is where it was. (A
//! restart, of the router or of this program, forgets it; the next image
//! clears away what's left in `/tmp`.) Each step runs on its own and is one
//! of `Stage`:
//!
//! 1. the image is uploaded (cgi-io) or fetched from MilkFlint's releases
//!    (`releases`), and kept in this program's own folder in `/tmp`;
//! 2. `check` runs OpenWrt's checks on it, reads what's in it (`image`) and
//!    asks apk what it means for each added package (`plan`);
//! 3. `download` gets the chosen ones (`carry`);
//! 4. `start` hands the image, and the packages, to sysupgrade;
//! 5. the new firmware installs them at its first start ([`install`]), and
//!    its page says how it went (`restore` tries again what didn't).
//!
//! Until sysupgrade writes the image nothing on the router's storage has
//! changed: images, indexes and packages are all in `/tmp`.

mod added;
mod carry;
mod image;
pub mod install;
mod plan;
#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::too_many_lines,
    clippy::shadow_unrelated,
    clippy::single_match_else,
    clippy::significant_drop_tightening,
    reason = "tests"
)]
mod pretend;
mod releases;
mod restore;
#[cfg(test)]
#[allow(
    clippy::arithmetic_side_effects,
    clippy::assert_is_empty,
    clippy::shadow_unrelated,
    clippy::similar_names,
    clippy::significant_drop_tightening,
    reason = "tests"
)]
mod tests;
mod wire;

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use milkflint_core::lock;
use milkflint_sys::{Cmd, Root, Runner, SystemRunner};
use milkflint_ubus::{Call, HandlerError, NO_ARGS, Object};
use serde::Deserialize;
use tokio::sync::oneshot;

use carry::Parcel;
use image::Contents;
use releases::Found;
use wire::{
    Change, Changes, CheckArgs, Chosen, Code, Done, Fate, FetchArgs, File, Firmware, Image, Later,
    Load, NamesArgs, Plan, Problem, Progress, Reason, Releases, Stage, StartArgs, Started, Status,
    Transfer,
};

/// Where cgi-io leaves an uploaded image: this page's, and LuCI's.
const UPLOAD: &str = "/tmp/firmware.bin";
/// The image that's looked at, and installed: that very file.
const IMAGE: &str = "/tmp/milkflint-upgrade/firmware.bin";
/// A release while it's downloaded.
const PART: &str = "/tmp/milkflint-upgrade/firmware.part";
/// Everything here is in this folder of root's own.
const WORK: &str = "/tmp/milkflint-upgrade";
/// A release's `.sha256` file and its signature, while they're checked.
const SUM: &str = "/tmp/milkflint-upgrade/release.sha256";
const SIGNATURE: &str = "/tmp/milkflint-upgrade/release.sha256.sig";
/// The public halves of the keys MilkFlint's releases are signed with, each
/// in a file named after it. They're the firmware's, not a setting.
const RELEASE_KEYS: &str = "/usr/share/milkflint/release-keys";
/// sysupgrade's archive of the settings (and the packages), which it leaves
/// when the image is refused after all.
const ARCHIVE: &str = "/tmp/sysupgrade.tgz";
/// How long the reply has to get out before an upgrade starts.
const LATER: Duration = Duration::from_secs(2);
/// sysupgrade ends every program within seconds of accepting an image: this
/// long after, it didn't.
const GONE_BY: Duration = Duration::from_mins(3);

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

/// OpenWrt's own check of an image (`validate_firmware_image`).
#[derive(Debug, Default, Deserialize)]
struct Validation {
    #[serde(default)]
    tests: BTreeMap<String, bool>,
    #[serde(default)]
    valid: bool,
    #[serde(default)]
    forceable: bool,
    #[serde(default)]
    allow_backup: bool,
}

#[derive(Debug, Default)]
struct State {
    stage: Stage,
    image: Option<Image>,
    contents: Option<Contents>,
    plan: Option<Plan>,
    transfer: Option<Transfer>,
    problem: Option<Problem>,
    /// The packages downloaded, and the SHA-256 of each file they take.
    sums: BTreeMap<String, String>,
    /// Packages that failed to download and were then left out.
    skipped: BTreeMap<String, Option<Reason>>,
    /// Packages the user doesn't want back (`forget`): the next firmware
    /// doesn't hear of them. It outlives the image, as `found` does.
    dropped: BTreeSet<String>,
    /// The newest release, as last looked up.
    found: Option<Found>,
    /// Counts the steps: one that was stopped can't write over the next.
    turn: u64,
    job: Option<tokio::task::AbortHandle>,
}

impl State {
    /// A step is running.
    const fn busy(&self) -> bool {
        matches!(
            self.stage,
            Stage::Fetching | Stage::Checking | Stage::Downloading | Stage::Starting
        )
    }

    /// Runs a step on its own.
    fn run<F: Future<Output = ()> + Send + 'static>(&mut self, work: F) {
        self.job = Some(tokio::spawn(work).abort_handle());
    }

    /// The plan arrives. What was taken off the list while the feeds were
    /// asked is taken off it too, and what can come along after all is a
    /// choice again.
    fn take_in(&mut self, arrived: Option<Plan>) {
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
    fn has_in_hand(&self, names: &BTreeSet<String>) -> bool {
        match self.stage {
            Stage::Starting => true,
            Stage::Downloading => self.chosen(names),
            _ => false,
        }
    }

    /// Whether one of `names` was chosen to download.
    fn chosen(&self, names: &BTreeSet<String>) -> bool {
        self.transfer
            .iter()
            .flat_map(|t| &t.packages)
            .any(|p| names.contains(&p.name))
    }

    /// `names` aren't wanted back. Those left behind earlier are gone from
    /// the plan; those installed now stay on it until the upgrade.
    fn forget(&mut self, names: &BTreeSet<String>) {
        let Some(plan) = &mut self.plan else {
            // it's on its way, with what was on the list before
            if self.busy() {
                self.dropped.extend(names.iter().cloned());
            }
            return;
        };
        let rows = || plan.packages.iter().filter(|p| names.contains(&p.name));
        let kept = rows().filter(|p| p.now.is_some() && p.stays_behind());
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
    fn files<'a>(&self, names: impl Iterator<Item = &'a str>) -> Vec<&File> {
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

/// The feature.
#[derive(Debug)]
struct Upgrade<R> {
    root: Root,
    runner: Arc<R>,
    later: Duration,
    now: OnceLock<Firmware>,
    state: Mutex<State>,
    /// The Packages page's reinstall. The last upgrade's record is only
    /// changed while this is held. Locked before `state`, never after.
    restore: Mutex<Progress>,
}

impl<R: Runner + 'static> Upgrade<R> {
    fn new(root: Root, runner: R, later: Duration) -> Arc<Self> {
        Arc::new(Self {
            root,
            runner: Arc::new(runner),
            later,
            now: OnceLock::new(),
            state: Mutex::default(),
            restore: Mutex::default(),
        })
    }

    /// An empty [`WORK`] of root's own, whatever was there.
    async fn workspace(&self) -> io::Result<()> {
        carry::hide(&self.root, &*self.runner).await;
        image::unmount(&self.root, &*self.runner).await;
        let work = self.root.path(WORK);
        if std::fs::symlink_metadata(&work).is_ok_and(|m| !m.is_dir()) {
            std::fs::remove_file(&work)?;
        }
        std::fs::remove_dir_all(&work).or_else(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                Ok(())
            } else {
                Err(e)
            }
        })?;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&work)
    }

    /// Takes the uploaded image in: the next upload arrives at the same place.
    async fn receive(&self) -> Result<(), Problem> {
        let failed = |e: io::Error| Problem::said(Code::Memory, &e.to_string());
        self.workspace().await.map_err(failed)?;
        std::fs::rename(self.root.path(UPLOAD), self.root.path(IMAGE)).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                Problem::new(Code::NoImage)
            } else {
                failed(e)
            }
        })
    }

    /// No packages are being installed, and none will be from the Packages
    /// page while this is held.
    fn quiet(&self) -> Option<MutexGuard<'_, Progress>> {
        let restore = lock(&self.restore);
        (!restore.busy && !self.installing()).then_some(restore)
    }

    fn size(&self, path: &str) -> Option<u64> {
        std::fs::symlink_metadata(self.root.path(path))
            .ok()
            .filter(std::fs::Metadata::is_file)
            .map(|m| m.len())
    }

    /// Changes the state for step `turn`, unless it has been stopped.
    fn with(&self, turn: u64, change: impl FnOnce(&mut State)) {
        let mut state = lock(&self.state);
        if state.turn == turn {
            change(&mut state);
        }
    }

    /// What the running firmware is; it's the same until a restart.
    fn now(&self) -> Firmware {
        self.now
            .get_or_init(|| {
                let shipped = added::shipped(&self.root).unwrap_or_default();
                image::firmware(&self.root.read_or_empty("/etc/openwrt_release"), &shipped)
            })
            .clone()
    }

    /// A command's output, both streams together.
    async fn said(&self, cmd: Cmd) -> String {
        self.runner
            .run(cmd.merge_stderr())
            .await
            .map_or_else(|e| e.to_string(), |o| o.stdout_text())
    }

    /// The files an upgrade that keeps the settings brings along.
    async fn kept(&self) -> Vec<String> {
        let cmd = Cmd::new("/sbin/sysupgrade")
            .arg("-l")
            .timeout(Duration::from_secs(60));
        self.runner
            .run(cmd)
            .await
            .ok()
            .filter(milkflint_sys::Output::success)
            .map_or_default(|o| o.stdout_text().lines().map(str::to_owned).collect())
    }

    fn status(&self) -> Status {
        let (mut status, files, fetching) = {
            let state = lock(&self.state);
            let chosen = state
                .transfer
                .iter()
                .flat_map(|t| t.packages.iter().map(|p| p.name.as_str()));
            let files: Vec<File> = state.files(chosen).into_iter().cloned().collect();
            let mut plan = state.plan.clone();
            for p in plan.iter_mut().flat_map(|p| &mut p.packages) {
                p.dropped = state.dropped.contains(&p.name);
            }
            (
                Status {
                    stage: state.stage,
                    image: state.image.clone(),
                    plan,
                    transfer: state.transfer.clone(),
                    problem: state.problem.clone(),
                    ..Status::default()
                },
                files,
                state.stage == Stage::Fetching,
            )
        };
        if let Some(t) = &mut status.transfer {
            t.received = if fetching {
                self.size(PART).unwrap_or(0).min(t.total)
            } else {
                carry::received(&self.root, files.iter())
            };
        }
        status.now = self.now();
        status.retry = lock(&self.restore).clone();
        // while sysupgrade has the parcel it shows where the next firmware
        // will find it: that's no news of the last upgrade
        if status.stage != Stage::Starting {
            status.last = install::last(&self.root);
            status.installing =
                status.last.as_ref().is_some_and(|r| !r.finished) && install::running(&self.root);
        }
        status
    }

    /// The image's packages against the running firmware's own.
    fn changes(&self) -> Changes {
        let now = added::shipped(&self.root).unwrap_or_default();
        let next = lock(&self.state)
            .contents
            .as_ref()
            .map_or_default(|c| c.packages.clone());
        if now.is_empty() || next.is_empty() {
            return Changes::default();
        }
        let names: BTreeSet<&String> = now.keys().chain(next.keys()).collect();
        let packages = names
            .into_iter()
            .map(|name| Change {
                name: name.clone(),
                now: now.get(name).map(|p| p.version.clone()),
                next: next.get(name).map(|p| p.version.clone()),
            })
            .filter(|c| c.now != c.next)
            .collect();
        Changes { packages }
    }

    /// Looks at the image that was uploaded or, without a name for it, again
    /// at the one that's here.
    fn check(self: &Arc<Self>, args: CheckArgs) -> Started {
        let Some(_quiet) = self.quiet() else {
            return Started::no(Code::Busy);
        };
        let mut state = lock(&self.state);
        if state.busy() {
            return Started::no(Code::Busy);
        }
        let again = args.name.is_none();
        if self.size(if again { IMAGE } else { UPLOAD }).is_none() {
            return Started::no(Code::NoImage);
        }
        let before = again.then(|| state.image.take()).flatten();
        let name = args
            .name
            .or_else(|| before.as_ref().map(|i| i.name.clone()))
            .unwrap_or_default();
        let name: String = name.chars().filter(|c| !c.is_control()).take(200).collect();
        let turn = Self::begin(&mut state, Stage::Checking);
        let up = Arc::clone(self);
        state.run(async move {
            if !again && let Err(problem) = up.receive().await {
                up.with(turn, |s| {
                    s.stage = Stage::Empty;
                    s.problem = Some(problem);
                });
                return;
            }
            let published = before.filter(|i| i.published).map(|i| i.sha256);
            up.look(turn, name, published).await;
        });
        Started::YES
    }

    /// A new step in `stage`, with nothing of the last image left.
    fn begin(old: &mut State, stage: Stage) -> u64 {
        let turn = old.turn.saturating_add(1);
        *old = State {
            stage,
            turn,
            found: old.found.take(),
            dropped: std::mem::take(&mut old.dropped),
            ..State::default()
        };
        turn
    }

    /// The checks, the contents, then the packages: the page shows each as
    /// it's known. `published`: the SHA-256 the image is known to have been
    /// published with.
    async fn look(&self, turn: u64, name: String, published: Option<String>) {
        carry::hide(&self.root, &*self.runner).await;
        // looked at again, the feeds are read again too
        std::fs::remove_dir_all(self.root.path(carry::CARRY)).unwrap_or(());
        let path = self.root.path(IMAGE);
        let sha256 = tokio::task::spawn_blocking(move || carry::sha256(&path))
            .await
            .ok()
            .and_then(Result::ok);
        let (Some(sha256), Some(size)) = (sha256, self.size(IMAGE)) else {
            self.with(turn, |s| {
                s.stage = Stage::Empty;
                s.problem = Some(Problem::new(Code::NoImage));
            });
            return;
        };
        let long = Duration::from_secs(60);
        let validation: Validation = self
            .runner
            .run(
                Cmd::new("/usr/libexec/validate_firmware_image")
                    .arg(IMAGE)
                    .timeout(long),
            )
            .await
            .ok()
            .and_then(|o| serde_json::from_slice(&o.stdout).ok())
            .unwrap_or_default();
        let output = self
            .said(
                Cmd::new("/sbin/sysupgrade")
                    .args(["--test", IMAGE])
                    .timeout(long),
            )
            .await;
        let kept = self.kept().await;
        let contents = match image::open(&self.root, &*self.runner, &kept).await {
            Ok(c) => Some(c),
            Err(e) => {
                tracing::info!("couldn't look into the image: {e}");
                None
            }
        };
        let now = self.now();
        let carries = contents
            .as_ref()
            .is_some_and(|c| c.carries == Some(carry::FORMAT));
        let image = Image {
            name,
            size,
            published: published.as_ref() == Some(&sha256),
            sha256,
            valid: validation.valid,
            forceable: validation.forceable,
            allow_backup: validation.allow_backup,
            failed: validation
                .tests
                .into_iter()
                .filter(|(_, passed)| !passed)
                .map(|(test, _)| test)
                .collect(),
            output: output.trim().to_owned(),
            direction: contents
                .as_ref()
                .map_or_default(|c| releases::direction(&now, &c.firmware)),
            firmware: contents.as_ref().map(|c| c.firmware.clone()),
            carries,
        };
        let packages = contents.as_ref().map_or_default(|c| c.packages.clone());
        // none go along with an image that failed its checks: no need to ask
        let asks = carries && image.valid;
        self.with(turn, |s| {
            s.image = Some(image);
            s.contents = contents;
        });
        let (plan, problem) = self.plan(&packages, &kept, asks).await;
        self.with(turn, |s| {
            s.take_in(plan);
            s.problem = problem;
            s.stage = Stage::Ready;
        });
    }

    /// The added packages against the image's: those installed, and those
    /// earlier upgrades couldn't bring. `asks`: ask the image's feeds.
    async fn plan(
        &self,
        included: &BTreeMap<String, added::Installed>,
        kept: &[String],
        asks: bool,
    ) -> (Option<Plan>, Option<Problem>) {
        let list = match added::additions(&self.root)
            .and_then(|here| restore::with_unmet(&self.root, here))
        {
            Ok(list) => list,
            Err(e) => {
                return (None, Some(Problem::said(Code::Database, &e.to_string())));
            }
        };
        let room = plan::room(plan::sizes(&self.root, kept));
        let all_included = list.iter().all(|a| included.contains_key(&a.name));
        if !asks || all_included {
            return (Some(plan::unknown(&list, included, room, None)), None);
        }
        match plan::refresh(&self.root, &*self.runner).await {
            Ok(unread) => (
                Some(plan::make(&*self.runner, &list, included, unread, room).await),
                None,
            ),
            Err(e) => (
                Some(plan::unknown(&list, included, room, Some(Reason::Feed))),
                Some(Problem::said(Code::Feed, &e.to_string())),
            ),
        }
    }

    /// Asks GitHub for MilkFlint's releases; only ever because the user asked.
    async fn releases(&self) -> Releases {
        let no = |problem| Releases {
            newest: None,
            problem: Some(problem),
        };
        let out = match self
            .runner
            .run(fetch(releases::API, "-").max_stdout(4 << 20))
            .await
        {
            Ok(o) => o,
            Err(e) => return no(Problem::said(Code::Offline, &e.to_string())),
        };
        if !out.success() {
            let said = out.stderr_text();
            let code = if said.contains("HTTP error 403") || said.contains("HTTP error 429") {
                Code::Limit
            } else {
                Code::Offline
            };
            return no(Problem::said(code, &said));
        }
        let board = self
            .root
            .read_line("/tmp/sysinfo/board_name")
            .unwrap_or_default();
        match releases::newest(&out.stdout_text(), &board, &self.now()) {
            Err(()) => no(Problem::new(Code::Answer)),
            Ok(None) => no(Problem::new(Code::NoRelease)),
            Ok(Some(found)) => {
                let newest = Some(found.release.clone());
                lock(&self.state).found = Some(found);
                Releases {
                    newest,
                    problem: None,
                }
            }
        }
    }

    /// Downloads the release [`Self::releases`] found, then looks at it.
    fn fetch(self: &Arc<Self>, args: &FetchArgs) -> Started {
        let Some(_quiet) = self.quiet() else {
            return Started::no(Code::Busy);
        };
        let mut state = lock(&self.state);
        if state.busy() {
            return Started::no(Code::Busy);
        }
        let Some(found) = state
            .found
            .clone()
            .filter(|f| f.release.version == args.version)
        else {
            return Started::no(Code::NoRelease);
        };
        let turn = Self::begin(&mut state, Stage::Fetching);
        state.transfer = Some(Transfer {
            version: Some(found.release.version.clone()),
            total: found.release.size,
            ..Transfer::default()
        });
        let up = Arc::clone(self);
        state.run(async move {
            match up.get(&found).await {
                Ok(sum) => {
                    up.with(turn, |s| {
                        s.stage = Stage::Checking;
                        s.transfer = None;
                    });
                    up.look(turn, found.file, Some(sum)).await;
                }
                Err(problem) => {
                    std::fs::remove_file(up.root.path(PART)).unwrap_or(());
                    up.with(turn, |s| {
                        s.stage = Stage::Empty;
                        s.transfer = None;
                        s.problem = Some(problem);
                    });
                }
            }
        });
        Started::YES
    }

    /// The release's file as [`IMAGE`], once it has the published SHA-256,
    /// which it gives. That sum is in a text file with the image's name, and
    /// MilkFlint's signature of it is checked before anything else: whoever
    /// can change GitHub's page still can't sign. GitHub's own sum, when it
    /// lists one, has to agree.
    async fn get(&self, found: &Found) -> Result<String, Problem> {
        let failed = |e: io::Error| Problem::said(Code::Memory, &e.to_string());
        std::fs::remove_file(self.root.path(UPLOAD)).unwrap_or(());
        self.workspace().await.map_err(failed)?;
        let sizes = plan::sizes(&self.root, &[]);
        if !carry::fits(found.release.size, sizes) {
            return Err(Problem::new(Code::Memory));
        }
        let run = |cmd: Cmd| async {
            match self.runner.run(cmd).await {
                Ok(o) if o.success() => Ok(o),
                Ok(o) => Err(Problem::said(Code::Offline, &o.stderr_text())),
                Err(e) => Err(Problem::said(Code::Offline, &e.to_string())),
            }
        };
        let Some(signature_url) = &found.signature_url else {
            return Err(Problem::new(Code::Signature));
        };
        let small = |url: &str| run(fetch(url, "-").max_stdout(4096));
        let text = small(&found.sum_url).await?.stdout_text();
        let signature = small(signature_url).await?.stdout_text();
        self.signed(&text, &signature).await?;
        // the name has the version in it: an older image can't pass for this one
        let sum = releases::published_sum(&text, &found.file)
            .ok_or_else(|| Problem::new(Code::Signature))?;
        if found.digest.as_ref().is_some_and(|d| *d != sum) {
            return Err(Problem::new(Code::Checksum));
        }
        let end = run(fetch(&found.url, PART).timeout(Duration::from_mins(30))).await;
        let got = self.size(PART).unwrap_or(0);
        if got != found.release.size {
            // a connection that broke off half-way says so better than wget
            return Err(end.err().filter(|_| got == 0).unwrap_or_else(|| {
                Problem::new(if got == 0 { Code::Offline } else { Code::Cut })
            }));
        }
        let path = self.root.path(PART);
        let real = tokio::task::spawn_blocking(move || carry::sha256(&path))
            .await
            .map_err(|e| Problem::said(Code::Cut, &e.to_string()))?
            .map_err(failed)?;
        if real != sum {
            return Err(Problem::new(Code::Checksum));
        }
        std::fs::rename(self.root.path(PART), self.root.path(IMAGE)).map_err(failed)?;
        Ok(sum)
    }

    /// Whether `signature` is one of `text` by a key this firmware has.
    async fn signed(&self, text: &str, signature: &str) -> Result<(), Problem> {
        let (sum, sig) = (self.root.path(SUM), self.root.path(SIGNATURE));
        std::fs::write(&sum, text)
            .and_then(|()| std::fs::write(&sig, signature))
            .map_err(|e| Problem::said(Code::Memory, &e.to_string()))?;
        let verify = Cmd::new("/usr/bin/usign")
            .args(["-V", "-q", "-m", SUM, "-x", SIGNATURE, "-P", RELEASE_KEYS])
            .timeout(Duration::from_secs(10));
        let said = self.runner.run(verify).await;
        for file in [sum, sig] {
            std::fs::remove_file(file).unwrap_or(());
        }
        match said {
            Ok(o) if o.success() => Ok(()),
            Ok(o) => Err(Problem::said(Code::Signature, &o.stderr_text())),
            Err(e) => Err(Problem::said(Code::Signature, &e.to_string())),
        }
    }

    /// Downloads the chosen packages. Chosen again after a failure, what's
    /// already here stays.
    fn download(self: &Arc<Self>, names: &BTreeSet<String>) -> Started {
        let Some(_quiet) = self.quiet() else {
            return Started::no(Code::Busy);
        };
        let mut state = lock(&self.state);
        if state.busy() {
            return Started::no(Code::Busy);
        }
        let Some(plan) = &state.plan else {
            return Started::no(Code::NoImage);
        };
        let ready = |n: &String| {
            plan.packages
                .iter()
                .any(|p| p.name == *n && p.state == Fate::Ready)
        };
        if names.is_empty() || !names.iter().all(ready) {
            return Started::no(Code::Missing);
        }
        let room = plan.room;
        let files = state.files(names.iter().map(String::as_str));
        let sum = |size: fn(&File) -> u64| {
            files
                .iter()
                .fold(0_u64, |all, f| all.saturating_add(size(f)))
        };
        let total = sum(|f| f.size);
        if total > room.memory {
            return Started::no(Code::Memory);
        }
        if sum(|f| f.size.saturating_add(f.installed)) > room.storage {
            return Started::no(Code::Storage);
        }
        state.turn = state.turn.saturating_add(1);
        state.stage = Stage::Downloading;
        state.problem = None;
        state.sums.clear();
        Self::give_up(&mut state);
        state.skipped.retain(|name, _| !names.contains(name));
        state.transfer = Some(Transfer {
            total,
            packages: names
                .iter()
                .map(|name| Chosen {
                    name: name.clone(),
                    state: Load::Waiting,
                    reason: None,
                    detail: None,
                })
                .collect(),
            ..Transfer::default()
        });
        let (turn, up) = (state.turn, Arc::clone(self));
        let names: Vec<String> = names.iter().cloned().collect();
        state.run(async move {
            up.load(turn, &names).await;
        });
        Started::YES
    }

    /// Keeps what a download that's being left failed to get: the new
    /// firmware's Packages page offers it again.
    fn give_up(state: &mut State) {
        let failed: Vec<_> = state
            .transfer
            .iter()
            .flat_map(|t| &t.packages)
            .filter(|p| p.state == Load::Failed)
            .map(|p| (p.name.clone(), p.reason))
            .collect();
        state.skipped.extend(failed);
    }

    async fn load(&self, turn: u64, names: &[String]) {
        let mark = |name: &str, load: Load, why: Option<(Reason, Option<String>)>| {
            self.with(turn, |s| {
                if let Some(p) = s
                    .transfer
                    .iter_mut()
                    .flat_map(|t| t.packages.iter_mut())
                    .find(|p| p.name == name)
                {
                    p.state = load;
                    (p.reason, p.detail) = why.map_or((None, None), |(r, d)| (Some(r), d));
                }
            });
        };
        if !carry::indexed(&self.root)
            && let Err(e) = plan::refresh(&self.root, &*self.runner).await
        {
            // each package then fails, with apk's own words
            tracing::warn!("couldn't read the package feeds again: {e}");
        }
        let mut good = Vec::new();
        for name in names {
            mark(name, Load::Loading, None);
            let files: Vec<File> = lock(&self.state)
                .files(std::iter::once(name.as_str()))
                .into_iter()
                .cloned()
                .collect();
            let files: Vec<&File> = files.iter().collect();
            match carry::fetch(&self.root, &*self.runner, name, &files).await {
                Ok(()) => {
                    mark(name, Load::Done, None);
                    good.push(name.clone());
                }
                Err(why) => mark(name, Load::Failed, Some(why)),
            }
        }
        for (name, said) in carry::clashes(&*self.runner, &good).await {
            mark(&name, Load::Failed, Some((Reason::Conflict, said)));
        }
        let files: Vec<File> = lock(&self.state)
            .files(good.iter().map(String::as_str))
            .into_iter()
            .cloned()
            .collect();
        let sums = {
            let root = self.root.clone();
            tokio::task::spawn_blocking(move || {
                carry::sums(&root, &files.iter().collect::<Vec<_>>())
            })
            .await
            .ok()
            .flatten()
        };
        self.with(turn, |s| {
            let all = s
                .transfer
                .iter()
                .flat_map(|t| &t.packages)
                .all(|p| p.state == Load::Done);
            s.stage = Stage::Ready;
            match sums {
                Some(sums) if all => {
                    s.sums = sums;
                    s.stage = Stage::Downloaded;
                }
                None if all => s.problem = Some(Problem::new(Code::Packages)),
                // each that failed says why
                _ => {}
            }
        });
    }

    /// Stops a download; an image that's being looked at goes with it.
    async fn cancel(&self) -> Done {
        let gone = {
            let mut state = lock(&self.state);
            match state.stage {
                Stage::Downloading => {
                    state.turn = state.turn.saturating_add(1);
                    if let Some(job) = state.job.take() {
                        job.abort();
                    }
                    state.stage = Stage::Ready;
                    Self::give_up(&mut state);
                    state.transfer = None;
                    false
                }
                Stage::Fetching | Stage::Checking => true,
                // sysupgrade can't be called back
                Stage::Starting => return Done { done: false },
                Stage::Empty | Stage::Ready | Stage::Downloaded => false,
            }
        };
        if gone {
            self.discard().await
        } else {
            Done { done: true }
        }
    }

    /// Everything of the image goes: nothing of it was ever installed.
    async fn discard(&self) -> Done {
        let turn = {
            let mut state = lock(&self.state);
            if state.stage == Stage::Starting {
                return Done { done: false };
            }
            if let Some(job) = state.job.take() {
                job.abort();
            }
            // gone already is fine
            std::fs::remove_file(self.root.path(UPLOAD)).unwrap_or(());
            let turn = Self::begin(&mut state, Stage::Empty);
            drop(state);
            turn
        };
        image::unmount(&self.root, &*self.runner).await;
        // the next image may have come meanwhile: then this is its folder
        self.with(turn, |_| {
            std::fs::remove_dir_all(self.root.path(WORK)).unwrap_or(());
        });
        Done { done: true }
    }

    /// Hands the image to sysupgrade, with the downloaded packages when
    /// `packages` says so. Everything that can stop it is checked first.
    ///
    /// The work is a job of its own, and the answer waits for its first
    /// half: a caller that stops waiting leaves no step half done.
    async fn start(self: &Arc<Self>, args: StartArgs) -> Started {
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
        // nothing to say to the new firmware: no parcel
        let parcel = takes
            .then(|| self.parcel(&state, brings))
            .filter(|p| !p.packages.is_empty() || !p.later.is_empty());
        let (before, sums) = if brings {
            (Stage::Downloaded, state.sums.clone())
        } else {
            // the parcel is only a list now: downloads left behind are gone
            Self::give_up(&mut state);
            state.transfer = None;
            state.sums.clear();
            (Stage::Ready, BTreeMap::new())
        };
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

    /// What the new firmware hears about the packages.
    fn parcel(&self, state: &State, brings: bool) -> Parcel {
        let chosen = || state.transfer.iter().flat_map(|t| &t.packages);
        let packages: Vec<String> = chosen()
            .filter(|p| brings && p.state == Load::Done)
            .map(|p| p.name.clone())
            .collect();
        let couldnt: BTreeMap<String, Option<Reason>> = state.plan.as_ref().map_or_else(
            // the router's own packages couldn't be read: the list goes on
            || restore::left_behind(&self.root),
            |plan| {
                let behind = plan.packages.iter().filter(|p| p.stays_behind());
                behind.map(|p| (p.name.clone(), p.reason)).collect()
            },
        );
        let failed = chosen()
            .filter(|p| p.state == Load::Failed)
            .map(|p| (p.name.clone(), p.reason));
        let skipped = state.skipped.iter().map(|(n, r)| (n.clone(), *r));
        Parcel {
            format: carry::FORMAT,
            from: self.now().version,
            later: couldnt
                .into_iter()
                .chain(failed)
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
        carry::hide(&self.root, &*self.runner).await;
        install::turn_on(&self.root, &*self.runner).await;
        let sizes = plan::sizes(&self.root, &self.kept().await);
        let (root, list) = (self.root.clone(), parcel.clone());
        tokio::task::spawn_blocking(move || carry::pack(&root, &list, &sums, sizes))
            .await
            .map_err(|e| Problem::said(Code::Packages, &e.to_string()))??;
        carry::show(&self.root, &*self.runner).await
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
        let said = match out {
            Ok(o) if o.success() => {
                tokio::time::sleep(GONE_BY).await;
                o.stdout_text()
            }
            Ok(o) => o.stdout_text(),
            Err(e) => e.to_string(),
        };
        tracing::error!("the upgrade didn't start: {said}");
        carry::hide(&self.root, &*self.runner).await;
        // it's in memory, and as big as the packages
        std::fs::remove_file(self.root.path(ARCHIVE)).unwrap_or(());
        self.with(turn, |s| {
            s.stage = before;
            s.problem = Some(Problem::said(Code::Flash, &said));
        });
    }
}

/// A download by OpenWrt's own client, which checks the server's certificate.
fn fetch(url: &str, to: &str) -> Cmd {
    Cmd::new("/bin/uclient-fetch")
        .args(["-T", "20", "-O", to, url])
        .timeout(Duration::from_secs(45))
}

/// `milkflint.upgrade`.
fn objects_on<R: Runner + 'static>(root: Root, runner: R, later: Duration) -> Vec<Object> {
    let up = Upgrade::new(root, runner, later);
    let long = Duration::from_secs(60);
    vec![
        Object::new("milkflint.upgrade")
            .method_on(&up, "status", NO_ARGS, |up, _: Call, (): ()| async move {
                Ok::<_, HandlerError>(up.status())
            })
            .method_on(&up, "changes", NO_ARGS, |up, _: Call, (): ()| async move {
                Ok::<_, HandlerError>(up.changes())
            })
            .method_on(
                &up,
                "check",
                wire::CHECK,
                |up, _: Call, a: CheckArgs| async move { Ok::<_, HandlerError>(up.check(a)) },
            )
            .method_on_with_timeout(
                &up,
                "releases",
                NO_ARGS,
                long,
                |up, _: Call, (): ()| async move { Ok::<_, HandlerError>(up.releases().await) },
            )
            .method_on(
                &up,
                "fetch",
                wire::FETCH,
                |up, _: Call, a: FetchArgs| async move { Ok::<_, HandlerError>(up.fetch(&a)) },
            )
            .method_on(
                &up,
                "download",
                wire::NAMES,
                |up, _: Call, a: NamesArgs| async move {
                    Ok::<_, HandlerError>(up.download(&a.names))
                },
            )
            .method_on(&up, "cancel", NO_ARGS, |up, _: Call, (): ()| async move {
                Ok::<_, HandlerError>(up.cancel().await)
            })
            .method_on_with_timeout(
                &up,
                "start",
                wire::START,
                long,
                |up, _: Call, a: StartArgs| async move { Ok::<_, HandlerError>(up.start(a).await) },
            )
            .method_on(&up, "discard", NO_ARGS, |up, _: Call, (): ()| async move {
                Ok::<_, HandlerError>(up.discard().await)
            })
            .method_on(
                &up,
                "package_status",
                NO_ARGS,
                |up, _: Call, (): ()| async move { Ok::<_, HandlerError>(up.package_status()) },
            )
            .method_on(
                &up,
                "restore_packages",
                wire::NAMES,
                |up, _: Call, a: NamesArgs| async move {
                    Ok::<_, HandlerError>(up.restore_packages(&a.names))
                },
            )
            .method_on(
                &up,
                "forget",
                wire::NAMES,
                |up, _: Call, a: NamesArgs| async move {
                    Ok::<_, HandlerError>(up.forget(&a.names))
                },
            )
            .method_on(
                &up,
                "remember",
                wire::NAMES,
                |up, _: Call, a: NamesArgs| async move {
                    Ok::<_, HandlerError>(up.remember(&a.names))
                },
            )
            .method_on(&up, "dismiss", NO_ARGS, |up, _: Call, (): ()| async move {
                Ok::<_, HandlerError>(up.dismiss())
            }),
    ]
}

/// The feature's objects, on the router.
pub fn objects() -> Vec<Object> {
    objects_on(Root::system(), SystemRunner, LATER)
}
