//! The checks on an image, what's in it, and what it means for the packages.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::sync::Arc;
use std::time::Duration;

use milkflint_core::lock;
use milkflint_sys::{Cmd, Runner};
use serde::Deserialize;

use super::wire::{CheckArgs, Code, Image, Plan, Problem, Reason, Room, Stage, Started};
use super::{IMAGE, UPLOAD, Upgrade, added, carry, image, plan, releases, restore};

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

impl<R: Runner + 'static> Upgrade<R> {
    /// Looks at the image that was uploaded or, without a name for it, again
    /// at the one that's here.
    pub(super) fn check(self: &Arc<Self>, args: CheckArgs) -> Started {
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

    /// The checks, the contents, then the packages: the page shows each as
    /// it's known. `published`: the SHA-256 the image is known to have been
    /// published with.
    pub(super) async fn look(&self, turn: u64, name: String, published: Option<String>) {
        carry::hide(&self.host).await;
        // looked at again, the feeds are read again too
        std::fs::remove_dir_all(self.root.path(carry::CARRY)).unwrap_or(());
        let sha256 = carry::sha256_of(self.root.path(IMAGE)).await;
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
        let kept = self.kept(None).await;
        let own = kept.as_deref().unwrap_or_default();
        let contents = match image::open(&self.host, own).await {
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
        let (plan, problem) = self.plan(&packages, kept, asks).await;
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
        kept: Result<Vec<OsString>, Problem>,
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
        let kept = match kept {
            Ok(kept) => kept,
            // nobody knows what room the settings leave
            Err(problem) => {
                let plan = plan::unknown(&list, included, Room::default(), None);
                return (Some(plan), Some(problem));
            }
        };
        let room = plan::room(plan::sizes(&self.root, &kept));
        let all_included = list.iter().all(|a| included.contains_key(&a.name));
        if !asks || all_included {
            return (Some(plan::unknown(&list, included, room, None)), None);
        }
        match plan::refresh(&self.host).await {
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
}
