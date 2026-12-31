//! The parcel: the chosen packages, downloaded and checked before anything
//! is installed, and brought over the upgrade inside the settings' archive.
//!
//! OpenWrt's package files aren't signed one by one; each feed's index is,
//! and it lists every file's hash. So the parcel is an apk cache: the signed
//! indexes and the files. apk checks each file against the index as it
//! downloads it, and the new firmware's apk checks the index's signature and
//! the files again when it installs them, with no network
//! ([`super::install`]). It all stays in `/tmp`, so a download that stops,
//! or a restart, leaves the router as it was.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use milkflint_sys::{Cmd, Host, Root, Runner};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::added::{valid_name, valid_service};
use super::plan::{self, CACHE, apk};
use super::wire::{Code, File, Later, Problem, Reason, tail};

/// Where the parcel is made up.
pub(super) const CARRY: &str = "/tmp/milkflint-upgrade/carry";
/// Where the new firmware finds it: the settings' archive has it under this
/// path, so it's unpacked straight onto the new firmware's storage.
pub(super) const CARRIED: &str = "/usr/lib/milkflint/carried";
pub(super) const MANIFEST: &str = "manifest.json";
/// The parcels this firmware's first start installs: `PARCEL=` in
/// `/etc/init.d/milkflint-upgrade` says so to the firmware before it.
pub(super) const FORMAT: u32 = 1;
/// The environment variable that has sysupgrade's hook take the parcel.
pub(super) const TAKE: &str = "MILKFLINT_CARRY";

/// apk's own way to name a file in its cache.
#[allow(
    clippy::literal_string_with_formatting_args,
    reason = "apk's format, not Rust's"
)]
const NAMING: &str = "${name}-${version}.${hash:8}.apk";
const MANIFEST_MAX: u64 = 1 << 20;
const SPARE: u64 = 32 << 20;

/// The parcel's list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Parcel {
    pub(super) format: u32,
    /// The version it comes from.
    #[serde(default)]
    pub(super) from: Option<String>,
    /// The packages to install.
    #[serde(default)]
    pub(super) packages: Vec<String>,
    /// The services to leave turned off.
    #[serde(default)]
    pub(super) off: BTreeSet<String>,
    /// The packages that couldn't be brought, to offer again.
    #[serde(default)]
    pub(super) later: Vec<Later>,
}

impl Parcel {
    /// Reads a list that came over an upgrade: names only, and only this format.
    pub(super) fn read(path: &Path) -> io::Result<Self> {
        let mut text = String::new();
        let _ = std::fs::File::open(path)?
            .take(MANIFEST_MAX)
            .read_to_string(&mut text)?;
        let parcel: Self = serde_json::from_str(&text)?;
        if parcel.format != FORMAT
            || !parcel.packages.iter().all(|n| valid_name(n))
            || !parcel.later.iter().all(|l| valid_name(&l.name))
            || !parcel.off.iter().all(|n| valid_service(n))
        {
            return Err(io::Error::other("not a list this firmware knows"));
        }
        Ok(parcel)
    }
}

/// A file's SHA-256, in hex.
pub(super) fn sha256(path: &Path) -> io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0_u8; 128 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        let Some(read) = buffer.get(..n).filter(|b| !b.is_empty()) else {
            break;
        };
        hash.update(read);
    }
    Ok(hash
        .finalize()
        .iter()
        .fold(String::with_capacity(64), |mut s, b| {
            for digit in [b >> 4, b & 15] {
                s.push(char::from_digit(u32::from(digit), 16).unwrap_or('0'));
            }
            s
        }))
}

/// [`sha256`] off this thread; `None` when the file can't be read.
pub(super) async fn sha256_of(path: PathBuf) -> Option<String> {
    let sum = tokio::task::spawn_blocking(move || sha256(&path));
    sum.await.ok().and_then(Result::ok)
}

/// A package's file in the cache, as apk names it there
/// (`<name>-<version>.<hash>.apk`) and whole.
pub(super) fn cached(root: &Root, file: &File) -> Option<PathBuf> {
    let start = format!("{}-{}.", file.name, file.version);
    root.list(CACHE)
        .into_iter()
        .filter(|entry| {
            entry
                .strip_prefix(&start)
                .and_then(|rest| rest.strip_suffix(".apk"))
                .is_some_and(|hash| hash.len() == 8 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        })
        .map(|entry| root.path(CACHE).join(entry))
        .find(|path| {
            std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() == file.size)
        })
}

/// How much of `files` is here.
pub(super) fn received<'a>(root: &Root, files: impl Iterator<Item = &'a File>) -> u64 {
    files
        .filter(|f| cached(root, f).is_some())
        .fold(0, |sum, f| sum.saturating_add(f.size))
}

/// What apk's words mean for the page.
pub(super) fn reason(said: &str, otherwise: Reason) -> Reason {
    let has = |words: &[&str]| words.iter().any(|w| said.contains(w));
    if has(&["No space left"]) {
        Reason::Space
    } else if has(&[
        "integrity error",
        "file format is invalid",
        "UNTRUSTED",
        "BAD signature",
        "BAD archive",
    ]) {
        Reason::Damaged
    } else if has(&["unable to select packages"]) {
        Reason::Conflict
    } else {
        otherwise
    }
}

/// Downloads what `name` needs and isn't here yet. apk checks every file
/// against its feed's signed index and keeps only whole, right ones.
pub(super) async fn fetch<R: Runner>(
    host: &Host<R>,
    name: &str,
    files: &[&File],
) -> Result<(), (Reason, Option<String>)> {
    let missing = || -> Vec<&str> {
        files
            .iter()
            .filter(|f| cached(&host.root, f).is_none())
            .map(|f| f.name.as_str())
            .collect()
    };
    let wanted = missing();
    if wanted.is_empty() {
        return Ok(());
    }
    let run = |cmd: Cmd| async {
        host.runner
            .run(cmd.timeout(Duration::from_mins(20)).merge_stderr())
            .await
            .map_or_else(|e| e.to_string(), |o| o.stdout_text())
    };
    let mut said = run(apk()
        .args(["fetch", "--output", CACHE, "--pkgname-spec", NAMING])
        .args(wanted))
    .await;
    // `fetch` takes a name's newest version. When a pin means another one,
    // apk's own cache download gets exactly what the install will use (and
    // some of the firmware's packages with it: they aren't brought along).
    if !missing().is_empty() && !said.contains("ERROR") {
        said = run(apk().args(["cache", "download", "--add-dependencies", name])).await;
    }
    if missing().is_empty() {
        Ok(())
    } else {
        Err((reason(&said, Reason::Download), tail(&said)))
    }
}

/// Whether `names` install together from the cache alone.
async fn installs<R: Runner>(runner: &R, names: &[String]) -> Result<(), Option<String>> {
    let out = runner
        .run(
            apk()
                .args(["--no-network", "add", "--simulate"])
                .args(names)
                .timeout(Duration::from_mins(1))
                .merge_stderr(),
        )
        .await
        .map_err(|e| Some(e.to_string()))?;
    if out.success() {
        Ok(())
    } else {
        Err(tail(&out.stdout_text()))
    }
}

/// The packages that can't be installed with those before them, with what
/// apk said. Empty when everything goes together.
pub(super) async fn clashes<R: Runner>(
    runner: &R,
    names: &[String],
) -> BTreeMap<String, Option<String>> {
    let mut out = BTreeMap::new();
    if names.is_empty() || installs(runner, names).await.is_ok() {
        return out;
    }
    let mut together: Vec<String> = Vec::new();
    for name in names {
        together.push(name.clone());
        if let Err(said) = installs(runner, &together).await {
            drop(together.pop());
            drop(out.insert(name.clone(), said));
        }
    }
    out
}

fn is_index(name: &str) -> bool {
    name.starts_with("APKINDEX.") && name.ends_with(".tar.gz")
}

/// Whether the feeds' indexes are here: [`pack`] clears away changed ones.
pub(super) fn indexed(root: &Root) -> bool {
    root.list(CACHE).iter().any(|n| is_index(n))
}

/// The SHA-256 of every file the parcel takes, by its name in the cache: the
/// indexes, and `files`. None when one isn't here.
pub(super) fn sums(root: &Root, files: &[&File]) -> Option<BTreeMap<String, String>> {
    let indexes = root
        .list(CACHE)
        .into_iter()
        .filter(|n| is_index(n))
        .map(|n| root.path(CACHE).join(n));
    let packages: Option<Vec<PathBuf>> = files.iter().map(|f| cached(root, f)).collect();
    indexes
        .chain(packages?)
        .map(|path| {
            let name = path.file_name()?.to_str()?.to_owned();
            Some((name, sha256(&path).ok()?))
        })
        .collect()
}

/// Bytes free for the archive: memory, and `/tmp`, which is made of it.
pub(super) const fn fits(archive: u64, sizes: plan::Sizes) -> bool {
    let needs = archive.saturating_add(sizes.settings).saturating_add(SPARE);
    needs <= sizes.available && needs <= sizes.tmp_free
}

/// Makes the parcel up: everything else out of the cache, each file checked
/// once more, the list written. A file that isn't what was downloaded goes,
/// so downloading again gets it, not this one; with an index goes everything
/// checked against it. `installed`: what the packages take once installed.
pub(super) fn pack(
    root: &Root,
    parcel: &Parcel,
    sums: &BTreeMap<String, String>,
    installed: u64,
    sizes: plan::Sizes,
) -> Result<(), Problem> {
    let cache = root.path(CACHE);
    let failed = |e: io::Error| Problem::said(Code::Packages, &e.to_string());
    std::fs::create_dir_all(&cache).map_err(failed)?;
    let mut total = 0_u64;
    for name in root.list(CACHE) {
        if !sums.contains_key(&name) {
            std::fs::remove_file(cache.join(&name)).map_err(failed)?;
        }
    }
    for (name, sum) in sums {
        let path = cache.join(name);
        if !sha256(&path).is_ok_and(|now| now == *sum) {
            for other in root.list(CACHE) {
                if other == *name || is_index(name) {
                    std::fs::remove_file(cache.join(other)).map_err(failed)?;
                }
            }
            return Err(Problem::said(Code::Packages, name));
        }
        total = total.saturating_add(std::fs::metadata(&path).map_or(0, |m| m.len()));
    }
    plan::holds(total, installed, sizes).map_err(Problem::new)?;
    let list = serde_json::to_value(parcel).map_err(|e| failed(e.into()))?;
    root.write_json(format!("{CARRY}/{MANIFEST}"), &list, 0o600)
        .map_err(failed)
}

/// Shows the parcel where the archive takes it from. A mount, not a copy:
/// nothing is written to this firmware's storage.
pub(super) async fn show<R: Runner>(host: &Host<R>) -> Result<(), Problem> {
    let failed = |e: io::Error| Problem::said(Code::Packages, &e.to_string());
    std::fs::create_dir_all(host.root.path(CARRIED)).map_err(failed)?;
    let bind = Cmd::new("/bin/mount")
        .args(["--bind", CARRY, CARRIED])
        .merge_stderr();
    let out = host.runner.run(bind).await.map_err(failed)?;
    if out.success() {
        Ok(())
    } else {
        Err(Problem::said(Code::Packages, &out.stdout_text()))
    }
}

/// Takes [`show`]'s mount away, if it's there.
pub(super) async fn hide<R: Runner>(host: &Host<R>) {
    let mounted = host
        .root
        .read_or_empty("/proc/mounts")
        .lines()
        .any(|l| l.split(' ').nth(1) == Some(CARRIED));
    if mounted && !host.succeeds(Cmd::new("/bin/umount").arg(CARRIED)).await {
        tracing::warn!("couldn't unmount {CARRIED}");
    }
}

#[cfg(test)]
#[allow(
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use super::*;

    #[test]
    fn sums_are_sha256() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x");
        std::fs::write(&path, "abc").unwrap();
        assert_eq!(
            sha256(&path).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(sha256(&dir.path().join("none")).is_err());
    }

    #[test]
    fn only_a_whole_file_of_that_very_version_counts() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let cache = root.path(CACHE);
        std::fs::create_dir_all(&cache).unwrap();
        let file = File {
            name: "app".to_owned(),
            version: "1.0-r1".to_owned(),
            size: 3,
            installed: 9,
        };
        for (name, body) in [
            ("app-1.0-r1.0a1b2c3d.apk", "ab"),
            ("app-1.0-r10.0a1b2c3d.apk", "abc"),
            ("app-1.0-r1.0a1b2c3.apk", "abc"),
            ("app-1.0-r1.0a1b2c3d.apk.tmp", "abc"),
            ("app-extra-1.0-r1.0a1b2c3d.apk", "abc"),
        ] {
            std::fs::write(cache.join(name), body).unwrap();
        }
        std::os::unix::fs::symlink(
            "app-1.0-r10.0a1b2c3d.apk",
            cache.join("app-1.0-r1.ffffffff.apk"),
        )
        .unwrap();
        assert_eq!(cached(&root, &file), None);
        std::fs::write(cache.join("app-1.0-r1.0a1b2c3d.apk"), "abc").unwrap();
        assert!(cached(&root, &file).is_some());
        assert_eq!(received(&root, [&file].into_iter()), 3);
    }

    #[test]
    fn what_apk_says_in_the_pages_words() {
        for (said, means) in [
            ("ERROR: x-1: file integrity error", Reason::Damaged),
            (
                "ERROR: wget: exited with error 2\nERROR: x-1: file format is invalid or inconsistent",
                Reason::Damaged,
            ),
            ("ERROR: x-1: unexpected end of file", Reason::Download),
            ("ERROR: x: UNTRUSTED signature", Reason::Damaged),
            (
                "ERROR: Failed to extract x: No space left on device",
                Reason::Space,
            ),
            (
                "ERROR: unable to select packages:\n x-1: breaks: y",
                Reason::Conflict,
            ),
            (
                "ERROR: x: temporary error (try again later)",
                Reason::Download,
            ),
        ] {
            assert_eq!(reason(said, Reason::Download), means, "{said}");
        }
    }
}
