//! What `milkflint.upgrade` is asked and what it answers.

use std::collections::BTreeSet;

use milkflint_ubus::{ArgType, Policy};
use serde::{Deserialize, Serialize};

pub(super) const CHECK: &Policy = &[("name", ArgType::String)];
pub(super) const FETCH: &Policy = &[("version", ArgType::String)];
pub(super) const NAMES: &Policy = &[("names", ArgType::Array)];
pub(super) const START: &Policy = &[
    ("keep", ArgType::Bool),
    ("force", ArgType::Bool),
    ("packages", ArgType::Bool),
    ("files", ArgType::Array),
    ("image", ArgType::String),
    ("names", ArgType::Array),
];

/// `check`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct CheckArgs {
    /// The uploaded file's name, shown back on the page; left out, the image
    /// already there is looked at again.
    #[serde(default)]
    pub(super) name: Option<String>,
}

/// `fetch`'s arguments.
#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct FetchArgs {
    /// One of the versions the last `releases` gave.
    pub(super) version: String,
}

/// `download`'s, `restore_packages`', `forget`'s and `remember`'s arguments.
#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct NamesArgs {
    /// The packages chosen, always by name (never "all").
    pub(super) names: BTreeSet<String>,
}

/// `start`'s arguments.
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct StartArgs {
    /// `false`: don't keep the settings (`-n`).
    #[serde(default)]
    pub(super) keep: Option<bool>,
    /// `true`: install although the checks failed (`-F`).
    #[serde(default)]
    pub(super) force: Option<bool>,
    /// `true`: take the downloaded packages along.
    #[serde(default)]
    pub(super) packages: Option<bool>,
    /// The user's own files to keep, each as `files` described it.
    #[serde(default)]
    pub(super) files: Vec<Pick>,
    /// The image that was reviewed, by its SHA-256: another one isn't
    /// installed in its place.
    #[serde(default)]
    pub(super) image: Option<String>,
    /// The packages that were reviewed: downloaded ones that differ don't
    /// come along in their place.
    #[serde(default)]
    pub(super) names: Option<BTreeSet<String>>,
}

/// One of the user's own files, as it was when it was chosen. Any file an
/// upgrade leaves behind may be, shown among the first 300 or not; one that
/// is something else by now isn't what was chosen.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct Pick {
    /// Where it is.
    pub(super) path: String,
    /// What it was.
    pub(super) kind: Kind,
    /// Where it led, for a link.
    #[serde(default)]
    pub(super) target: Option<String>,
}

/// Whether something was started, and why not.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct Started {
    /// It's under way.
    pub(super) started: bool,
    /// Why it isn't.
    pub(super) error: Option<Code>,
}

impl Started {
    pub(super) const YES: Self = Self {
        started: true,
        error: None,
    };

    pub(super) const fn no(code: Code) -> Self {
        Self {
            started: false,
            error: Some(code),
        }
    }
}

/// Something is gone, now or already.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct Done {
    /// It is.
    pub(super) done: bool,
}

/// What went wrong, for the page to put in words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) enum Code {
    /// An upgrade, a download or a package install is already running.
    Busy,
    /// The image isn't on the router (any more).
    NoImage,
    /// The image can't be used that way (it failed its checks).
    Image,
    /// None of the packages asked for is one that can be.
    Missing,
    /// apk's database couldn't be read.
    Database,
    /// Another package install holds the lock.
    Lock,
    /// The package feeds couldn't be read.
    Feed,
    /// GitHub couldn't be reached.
    Offline,
    /// GitHub answered with something else than its releases.
    Answer,
    /// GitHub has answered too often for this address.
    Limit,
    /// No published release has a file for this router.
    NoRelease,
    /// The download stopped before its end.
    Cut,
    /// The file isn't the one published (its SHA-256 differs).
    Checksum,
    /// The release has no signature, or none by MilkFlint for this file.
    Signature,
    /// Not enough room in the router's memory.
    Memory,
    /// Not enough room on the router's storage.
    Storage,
    /// A downloaded package is missing or changed.
    Packages,
    /// The files chosen couldn't be put on the list of what's kept.
    Files,
    /// What was reviewed isn't what's there now: the image, the packages or
    /// one of the files.
    Changed,
    /// sysupgrade couldn't say what it keeps.
    Listing,
    /// sysupgrade stopped before writing anything.
    Flash,
    /// It did, and the list of what's kept couldn't be put back as it was.
    Unrestored,
}

/// A failure and what the program that failed said.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct Problem {
    /// What went wrong.
    pub(super) code: Code,
    /// What the program that failed said, when it said something.
    pub(super) detail: Option<String>,
}

impl Problem {
    pub(super) const fn new(code: Code) -> Self {
        Self { code, detail: None }
    }

    /// With the end of what a program said.
    pub(super) fn said(code: Code, text: &str) -> Self {
        Self {
            code,
            detail: tail(text),
        }
    }
}

/// The end of a program's output, enough to tell what stopped it.
pub(super) fn tail(text: &str) -> Option<String> {
    let text = text.trim();
    let from = text.len().saturating_sub(900);
    let from = (from..text.len()).find(|i| text.is_char_boundary(*i))?;
    text.get(from..).map(str::to_owned)
}

/// How far the page has got.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) enum Stage {
    /// No image here.
    #[default]
    Empty,
    /// A release is being downloaded.
    Fetching,
    /// The image is being looked at.
    Checking,
    /// Its report is ready.
    Ready,
    /// The chosen packages are being downloaded.
    Downloading,
    /// They're all here, checked.
    Downloaded,
    /// sysupgrade has it.
    Starting,
}

/// A firmware: what a router runs, or an image holds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct Firmware {
    /// `MilkFlint`, `OpenWrt`.
    pub(super) distribution: Option<String>,
    /// `1.0.0b9`.
    pub(super) version: Option<String>,
    /// `r33513-2781973f34`.
    pub(super) revision: Option<String>,
    /// Its kernel (`6.12.121`).
    pub(super) kernel: Option<String>,
}

/// Which of two firmwares is the later one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) enum Direction {
    Newer,
    Same,
    Older,
    /// Their versions don't compare.
    #[default]
    Unknown,
}

/// The image on the router.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[allow(clippy::struct_excessive_bools, reason = "the reply's flags, one each")]
pub(super) struct Image {
    /// The file's name.
    pub(super) name: String,
    /// Bytes.
    pub(super) size: u64,
    /// Its SHA-256, in hex.
    pub(super) sha256: String,
    /// It came from MilkFlint's releases: the SHA-256 there is signed, and its own.
    pub(super) published: bool,
    /// The router's checks passed.
    pub(super) valid: bool,
    /// It may be installed although they didn't.
    pub(super) forceable: bool,
    /// It can keep settings.
    pub(super) allow_backup: bool,
    /// The checks that failed, by name.
    pub(super) failed: Vec<String>,
    /// What sysupgrade said about it.
    pub(super) output: String,
    /// What it holds; none when it couldn't be looked into.
    pub(super) firmware: Option<Firmware>,
    /// Against what runs now.
    pub(super) direction: Direction,
    /// Its first start can install packages brought along.
    pub(super) carries: bool,
}

/// Where a package the user added stands with the new firmware.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) enum Fate {
    /// It's part of the new firmware.
    Included,
    /// It can be downloaded.
    Ready,
    /// None of the new firmware's feeds has it, or it doesn't fit beside it.
    Unavailable,
    /// Its feed couldn't be read, so nobody knows.
    Unknown,
}

/// Why a package can't be had, or didn't install.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) enum Reason {
    /// No feed of the new firmware has it.
    NotInFeeds,
    /// A driver without a build for the new firmware's kernel.
    Kernel,
    /// Something it needs isn't in any feed.
    Needs,
    /// It doesn't go with the versions in the firmware.
    Conflict,
    /// The feeds couldn't be read.
    Feed,
    /// The download failed.
    Download,
    /// Its file isn't the one the signed feed lists.
    Damaged,
    /// The router ran out of room.
    Space,
    /// The router restarted while it was being installed, twice.
    Interrupted,
    /// It's installed, but its own setup reported an error.
    Setup,
    /// apk failed for another reason.
    Apk,
}

/// Why a package isn't brought along without asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) enum Ask {
    /// It was asked for from one feed (`name@feed`).
    Feed,
    /// One version was asked for (`name=1.2`).
    Version,
    /// It was installed from a file.
    File,
    /// The router restarted twice while an earlier upgrade installed it.
    Interrupted,
}

/// A package the user added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct Package {
    /// Its name.
    pub(super) name: String,
    /// The version installed now; none: an earlier upgrade couldn't bring it.
    pub(super) now: Option<String>,
    /// The version the new firmware has or gets.
    pub(super) next: Option<String>,
    /// Where it stands.
    pub(super) state: Fate,
    /// Why it isn't available.
    pub(super) reason: Option<Reason>,
    /// What apk said about it.
    pub(super) detail: Option<String>,
    /// Why it's asked about first.
    pub(super) ask: Option<Ask>,
    /// It has a service, turned off now.
    pub(super) service_off: bool,
    /// The files it takes, as places in [`Plan::files`] (itself among them).
    pub(super) needs: Vec<usize>,
    /// The user doesn't want it back: the new firmware won't offer it.
    pub(super) dropped: bool,
}

impl Package {
    /// It can't come along, as far as anyone knows.
    pub(super) const fn stays_behind(&self) -> bool {
        matches!(self.state, Fate::Unavailable | Fate::Unknown)
    }
}

/// A package file to download.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct File {
    /// The package in it.
    pub(super) name: String,
    /// Its version.
    pub(super) version: String,
    /// Bytes to download.
    pub(super) size: u64,
    /// Bytes once installed.
    pub(super) installed: u64,
}

/// The room there is for packages.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct Room {
    /// Bytes of package files the router's memory can take over the restart.
    pub(super) memory: u64,
    /// Bytes the new firmware's storage has for them, files and installed.
    pub(super) storage: u64,
}

/// What happens to the packages the user added.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct Plan {
    /// Each of them, by name.
    pub(super) packages: Vec<Package>,
    /// The files they take between them.
    pub(super) files: Vec<File>,
    /// Feeds that couldn't be read, by address.
    pub(super) unread: Vec<String>,
    /// The room there is.
    pub(super) room: Room,
}

/// How far a package's download has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) enum Load {
    Waiting,
    Loading,
    Done,
    Failed,
}

/// A chosen package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct Chosen {
    /// Its name.
    pub(super) name: String,
    /// How far it has got.
    pub(super) state: Load,
    /// Why it failed.
    pub(super) reason: Option<Reason>,
    /// What apk said.
    pub(super) detail: Option<String>,
}

/// A download: the release, or the chosen packages.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct Transfer {
    /// The release's version, while one is downloaded.
    pub(super) version: Option<String>,
    /// Bytes here.
    pub(super) received: u64,
    /// Bytes in all.
    pub(super) total: u64,
    /// The packages chosen.
    pub(super) packages: Vec<Chosen>,
}

/// How a package got on at the first start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) enum Outcome {
    Waiting,
    Installing,
    Installed,
    Failed,
}

/// A package brought over the last upgrade.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct Carried {
    /// Its name.
    pub(super) name: String,
    /// How it got on.
    pub(super) state: Outcome,
    /// Why it isn't installed, or what went wrong setting it up.
    #[serde(default)]
    pub(super) reason: Option<Reason>,
    /// How often its install was started.
    #[serde(default)]
    pub(super) tries: u32,
}

/// A package the last upgrade couldn't bring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct Later {
    /// Its name.
    pub(super) name: String,
    /// Why not.
    #[serde(default)]
    pub(super) reason: Option<Reason>,
}

/// How the last upgrade's packages got on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct Record {
    /// The version upgraded from.
    #[serde(default)]
    pub(super) from: Option<String>,
    /// It's over: nothing more happens by itself.
    #[serde(default)]
    pub(super) finished: bool,
    /// The user has seen how it went.
    #[serde(default)]
    pub(super) seen: bool,
    /// The starts that worked on it.
    #[serde(default)]
    pub(super) runs: u32,
    /// The packages brought along.
    #[serde(default)]
    pub(super) packages: Vec<Carried>,
    /// Those that couldn't be.
    #[serde(default)]
    pub(super) later: Vec<Later>,
    /// The services of theirs that stay turned off.
    #[serde(default)]
    pub(super) off: BTreeSet<String>,
}

/// Everything the page draws.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct Status {
    /// How far it has got.
    pub(super) stage: Stage,
    /// What runs now.
    pub(super) now: Firmware,
    /// The image on the router.
    pub(super) image: Option<Image>,
    /// The packages the user added, once an image has been looked into.
    pub(super) plan: Option<Plan>,
    /// The download under way, or how the last one ended.
    pub(super) transfer: Option<Transfer>,
    /// What stopped the last step.
    pub(super) problem: Option<Problem>,
    /// How the last upgrade's packages got on.
    pub(super) last: Option<Record>,
    /// They're being installed right now.
    pub(super) installing: bool,
    /// The user's own try at those that aren't, from the feeds.
    pub(super) retry: Progress,
}

/// A package whose version differs between two firmwares.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct Change {
    /// Its name.
    pub(super) name: String,
    /// The version in the firmware running now; none when it's new.
    pub(super) now: Option<String>,
    /// The version in the image; none when it's gone.
    pub(super) next: Option<String>,
}

/// What the image's own packages change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct Changes {
    /// By name.
    pub(super) packages: Vec<Change>,
}

/// What one of the user's own files is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) enum Kind {
    File,
    /// With everything in it, now and later.
    Folder,
    /// The link alone, not what it leads to.
    Link,
    /// A service that's kept already, whose links in `/etc/rc.d` aren't:
    /// without them it doesn't start by itself.
    Service,
}

/// Why one of them can't come along.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) enum Cant {
    /// sysupgrade's list can't have its name, or that of a file in it.
    Name,
    /// A disk is mounted in it, which would come along whole.
    Disk,
    /// It has thousands of files: `files` and `size` are what was counted
    /// before the router stopped.
    Many,
    /// It's bigger than there's room for.
    Size,
}

/// A file of the user's own that an upgrade leaves behind, or a folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct Own {
    /// Where it is.
    pub(super) path: String,
    /// What it is.
    pub(super) kind: Kind,
    /// Where it leads, for a link.
    pub(super) target: Option<String>,
    /// The files in it (1 for a file, and a service's links).
    pub(super) files: u32,
    /// Their bytes.
    pub(super) size: u64,
    /// A line of a crontab names it.
    pub(super) scheduled: bool,
    /// The new firmware has a file of that name, or of one in it: the
    /// user's would take its place.
    pub(super) replaces: bool,
    /// Why it can't come along; none when it can.
    pub(super) cant: Option<Cant>,
}

/// The room there is for the user's own files, in bytes. Packages take of it
/// too: twice their files of `now` while they aren't downloaded, once after,
/// their files of `start`, and those and what's in them of `storage`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct Space {
    /// In memory, while the settings' archive is made.
    pub(super) now: u64,
    /// In memory at the new firmware's first start.
    pub(super) start: u64,
    /// On the new firmware's storage.
    pub(super) storage: u64,
}

impl Space {
    /// What files alone can take.
    pub(super) fn least(self) -> u64 {
        self.now.min(self.start).min(self.storage)
    }
}

/// The user's own files that an upgrade leaves behind.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct Behind {
    /// The router could tell which they are, all of them.
    pub(super) known: bool,
    /// Why it couldn't.
    pub(super) problem: Option<Problem>,
    /// Those a crontab names first, then by name.
    pub(super) files: Vec<Own>,
    /// How many more there are.
    pub(super) more: u32,
    /// The room there is for them.
    pub(super) room: Space,
}

/// One of MilkFlint's published releases.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct Release {
    /// `1.0.0b9`.
    pub(super) version: String,
    /// When it was published (RFC 3339).
    pub(super) published: String,
    /// GitHub marks it a pre-release.
    pub(super) prerelease: bool,
    /// Its file's bytes.
    pub(super) size: u64,
    /// Its release notes' page.
    pub(super) notes: String,
    /// Against what runs now.
    pub(super) direction: Direction,
}

/// What `releases` found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct Releases {
    /// The newest one with a file for this router.
    pub(super) newest: Option<Release>,
    /// Why there's none.
    pub(super) problem: Option<Problem>,
}

/// A package of the Packages page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct Row {
    /// Its name.
    pub(super) name: String,
    /// The version installed; none: it's missing.
    pub(super) version: Option<String>,
    /// Why an upgrade couldn't bring it.
    pub(super) reason: Option<Reason>,
}

/// A reinstall started on the Packages page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct Progress {
    /// It's running.
    pub(super) busy: bool,
    /// The package being installed.
    pub(super) current: Option<String>,
    /// What stopped it.
    pub(super) error: Option<Code>,
    /// The packages that didn't install.
    pub(super) failed: BTreeSet<String>,
}

/// The Packages page's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub(super) struct PackageStatus {
    /// What the user added could be told from what came with the firmware.
    pub(super) known: bool,
    /// The packages the user added.
    pub(super) added: Vec<Row>,
    /// Those an upgrade left behind.
    pub(super) missing: Vec<Row>,
    /// They're from the list LuCI (`sysupgrade -k`) saved, dependencies and all.
    pub(super) luci: bool,
    /// The last upgrade's packages are being installed right now.
    pub(super) installing: bool,
    /// The reinstall under way.
    pub(super) progress: Progress,
    /// apk's database couldn't be read.
    pub(super) error: Option<Code>,
}
