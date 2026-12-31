//! What a firmware image holds, read from its own root file system: its
//! version and kernel, the packages in it, and what apk will know once it
//! runs. Nothing in it is ever run.
//!
//! The Flint 2's image is a tar with the root's squashfs as one member. The
//! kernel mounts that straight from the file, read-only, through a loop
//! device (`offset=`), as the router's own root is mounted; what's needed is
//! copied and it's unmounted again. The test VM's image is a whole disk,
//! compressed: there the root's partition is written out first.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use milkflint_sys::{Cmd, Host, Root, Runner};

use super::added::{Installed, parse_database, world_name};
use super::files::packaged;
use super::wire::Firmware;
use super::{IMAGE, carry, plan};

/// Where the image's root is mounted for a moment.
pub(super) const MOUNT: &str = "/tmp/milkflint-upgrade/new";
/// A pretend root with the new firmware's apk state: what `apk --root` is
/// asked about.
pub(super) const SCRATCH: &str = "/tmp/milkflint-upgrade/root";
/// A disk image's root partition, written out.
const PARTITION: &str = "/tmp/milkflint-upgrade/root.sqfs";
/// The first start's installer in the image, and the line that says which
/// parcels it takes (see [`super::carry::FORMAT`]).
const INSTALLER: &str = "etc/init.d/milkflint-upgrade";
/// The script that pins MilkFlint's own packages at the first start.
const PINS: &str = "etc/uci-defaults/91-milkflint-apk-pins";

const SECTOR: u64 = 512;
/// No file copied out of an image is bigger (the package database is 280 KB).
const MAX_FILE: u64 = 8 << 20;
/// Longer than any mount or copy takes.
const TIMEOUT: Duration = Duration::from_mins(2);

/// What was read from an image.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Contents {
    pub(super) firmware: Firmware,
    /// The packages in it.
    pub(super) packages: BTreeMap<String, Installed>,
    /// The parcel format its first start installs, if it does.
    pub(super) carries: Option<u32>,
    /// Every file and folder its packages have.
    pub(super) paths: Arc<HashSet<String>>,
}

/// Where the root's squashfs starts in the image, when it's a sysupgrade
/// tar: its `sysupgrade-<board>/root` member.
fn root_in_tar(file: &mut File) -> io::Result<Option<u64>> {
    let mut at = 0_u64;
    // three members and their folder; anything longer isn't such an image
    for _ in 0..16 {
        let mut header = [0_u8; 512];
        let _ = file.seek(SeekFrom::Start(at))?;
        if file.read_exact(&mut header).is_err() || header.get(257..262) != Some(b"ustar") {
            return Ok(None);
        }
        let text = |range| {
            header
                .get(range)
                .map(|b: &[u8]| String::from_utf8_lossy(b).into_owned())
                .map_or_default(|s| s.trim_matches(['\0', ' ']).to_owned())
        };
        let name = text(0..100);
        let Ok(size) = u64::from_str_radix(&text(124..136), 8) else {
            return Ok(None);
        };
        let data = at.saturating_add(SECTOR);
        if name.starts_with("sysupgrade-") && name.ends_with("/root") {
            return Ok(is_squashfs(file, data)?.then_some(data));
        }
        at = data.saturating_add(size.div_ceil(SECTOR).saturating_mul(SECTOR));
    }
    Ok(None)
}

fn is_squashfs(file: &mut File, at: u64) -> io::Result<bool> {
    let mut magic = [0_u8; 4];
    let _ = file.seek(SeekFrom::Start(at))?;
    Ok(file.read_exact(&mut magic).is_ok() && &magic == b"hsqs")
}

fn le(bytes: &[u8], at: usize) -> Option<u64> {
    let raw = bytes.get(at..at.checked_add(8)?)?;
    Some(u64::from_le_bytes(raw.try_into().ok()?))
}

/// Where the second partition of a GPT disk starts, in bytes, from the
/// disk's first 34 sectors.
fn second_partition(disk: &[u8]) -> Option<u64> {
    (disk.get(512..520)? == b"EFI PART").then_some(())?;
    let start = le(disk, 2 * 512 + 128 + 32)?;
    (34..1 << 32)
        .contains(&start)
        .then(|| start.saturating_mul(SECTOR))
}

/// A squashfs's length, from its superblock, in whole pages: a loop device
/// leaves out what doesn't fill a sector.
fn squashfs_length(superblock: &[u8]) -> Option<u64> {
    (superblock.get(..4)? == b"hsqs").then_some(())?;
    le(superblock, 40)
        .filter(|n| (1..=512 << 20).contains(n))
        .map(|n| n.next_multiple_of(4096))
}

/// A file inside `base`, only if no part of its path is a link: an image's
/// links could lead anywhere on the router.
fn inside(base: &Path, rel: &str) -> Option<PathBuf> {
    let mut at = base.to_path_buf();
    let mut parts = rel.split('/').peekable();
    while let Some(part) = parts.next() {
        at.push(part);
        let kind = std::fs::symlink_metadata(&at).ok()?.file_type();
        if !(if parts.peek().is_some() {
            kind.is_dir()
        } else {
            kind.is_file()
        }) {
            return None;
        }
    }
    Some(at)
}

fn read(base: &Path, rel: &str) -> io::Result<Vec<u8>> {
    let path = inside(base, rel).ok_or_else(|| io::Error::other(format!("no {rel}")))?;
    let mut bytes = Vec::new();
    let n = File::open(path)?.take(MAX_FILE).read_to_end(&mut bytes)?;
    if u64::try_from(n).unwrap_or(MAX_FILE) >= MAX_FILE {
        return Err(io::Error::other(format!("{rel} is too big")));
    }
    Ok(bytes)
}

fn read_text(base: &Path, rel: &str) -> String {
    read(base, rel).map_or_else(
        |_| String::new(),
        |b| String::from_utf8_lossy(&b).into_owned(),
    )
}

/// `NAME='value'` in a shell-style file.
fn setting(text: &str, name: &str) -> Option<String> {
    text.lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix('='))
        .map(|v| v.trim_matches(['\'', '"', ' ']).to_owned())
        .filter(|v| !v.is_empty())
}

/// What a firmware says about itself: its `openwrt_release` and the kernel
/// package's version (`6.12.121~<hash>-r1`).
pub(super) fn firmware(release: &str, packages: &BTreeMap<String, Installed>) -> Firmware {
    Firmware {
        distribution: setting(release, "DISTRIB_ID"),
        version: setting(release, "DISTRIB_RELEASE"),
        revision: setting(release, "DISTRIB_REVISION"),
        kernel: packages
            .get("kernel")
            .and_then(|p| p.version.split(['~', '-']).next())
            .map(str::to_owned),
    }
}

/// The words of `NAME='…'` over several lines, in the pins' script.
fn words<'a>(script: &'a str, name: &str) -> Vec<&'a str> {
    let open = format!("\n{name}='");
    script
        .split_once(&open)
        .and_then(|(_, rest)| rest.split_once('\''))
        .map_or_default(|(list, _)| list.split_ascii_whitespace().collect())
}

/// The image's world as its first start leaves it: MilkFlint's own packages
/// pinned at the version installed (the feature `apk-pins`, whose script
/// says which, in `origins` and `names`).
fn pinned_world(world: &str, packages: &BTreeMap<String, Installed>, script: &str) -> String {
    let (origins, names) = (words(script, "origins"), words(script, "names"));
    let pins: BTreeMap<&str, &str> = packages
        .iter()
        .filter(|(name, p)| names.contains(&name.as_str()) || origins.contains(&p.origin.as_str()))
        .map(|(name, p)| (name.as_str(), p.version.as_str()))
        .collect();
    let entries: Vec<&str> = world.split_ascii_whitespace().collect();
    let asked: Vec<&str> = entries
        .iter()
        .map(|e| world_name(e.trim_start_matches('!')))
        .collect();
    let mut out: Vec<String> = entries
        .iter()
        .map(|e| {
            pins.get(e)
                .map_or_else(|| (*e).to_owned(), |v| format!("{e}={v}"))
        })
        .collect();
    out.extend(
        pins.iter()
            .filter(|(name, _)| !asked.contains(*name))
            .map(|(name, v)| format!("{name}={v}")),
    );
    out.push(String::new());
    out.join("\n")
}

/// The plain files in one of the image's folders.
fn files(base: &Path, dir: &str) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(base.join(dir)) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

/// Reads a mounted image, and makes [`SCRATCH`] what apk's state will be at
/// its first start: the image's own, with the files of `/etc/apk` that this
/// router's settings bring along (`kept`).
fn take(root: &Root, kept: &[String]) -> io::Result<Contents> {
    let (new, scratch) = (root.path(MOUNT), root.path(SCRATCH));
    let database = read_text(&new, "lib/apk/db/installed");
    let packages = parse_database(&database);
    let (mut paths, folders) = packaged(&database).unwrap_or_default();
    paths.extend(folders);
    let contents = Contents {
        firmware: firmware(&read_text(&new, "etc/openwrt_release"), &packages),
        carries: read_text(&new, INSTALLER)
            .lines()
            .find_map(|l| l.strip_prefix("PARCEL="))
            .and_then(|v| v.trim().parse().ok()),
        packages,
        paths: Arc::new(paths),
    };
    if contents.packages.is_empty() {
        return Ok(contents);
    }
    let copy = |rel: &str| -> io::Result<()> {
        let to = scratch.join(rel);
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(to, read(&new, rel)?)
    };
    copy("etc/apk/arch")?;
    copy("lib/apk/db/installed")?;
    for dir in ["lib/apk/db", "etc/apk/keys", "etc/apk/repositories.d"] {
        for name in files(&new, dir) {
            // a lock, a folder or a link isn't state
            if name != "lock" {
                copy(&format!("{dir}/{name}")).unwrap_or(());
            }
        }
    }
    let world = pinned_world(
        &read_text(&new, "etc/apk/world"),
        &contents.packages,
        &read_text(&new, PINS),
    );
    std::fs::write(scratch.join("etc/apk/world"), world)?;
    for path in kept {
        let rel = path.trim_start_matches('/');
        if let Some(bytes) = root.read_bytes(path)? {
            let to = scratch.join(rel);
            if let Some(dir) = to.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(to, bytes)?;
        }
    }
    Ok(contents)
}

/// The kept files that change what apk sees: feeds and keys, not its world
/// (the new firmware's own counts).
pub(super) fn apk_files(kept: &[OsString]) -> Vec<String> {
    kept.iter()
        .filter_map(|p| p.to_str())
        .filter(|p| {
            (p.starts_with("/etc/apk/keys/") || p.starts_with("/etc/apk/repositories.d/"))
                && !p.split('/').any(|part| part == "..")
        })
        .map(str::to_owned)
        .collect()
}

/// Mounts or unmounts; whether it worked.
async fn quiet<R: Runner>(host: &Host<R>, cmd: Cmd) -> bool {
    host.succeeds(cmd.timeout(TIMEOUT)).await
}

/// Lets go of an image still mounted (a check that was stopped half-way):
/// sysupgrade needs the file, and the loop device goes with the mount.
pub(super) async fn unmount<R: Runner>(host: &Host<R>) {
    if host
        .root
        .read_or_empty("/proc/mounts")
        .lines()
        .any(|l| l.split(' ').nth(1) == Some(MOUNT))
        && !quiet(host, Cmd::new("/bin/umount").arg(MOUNT)).await
    {
        tracing::warn!("couldn't unmount the firmware image");
    }
}

/// The root's partition of a compressed disk image, written out. The
/// commands are fixed text: no part of them comes from outside.
async fn partition<R: Runner>(host: &Host<R>) -> io::Result<()> {
    let root = &host.root;
    let shell = |script: String| {
        Cmd::new("/bin/sh")
            .args(["-c".to_owned(), script])
            .timeout(TIMEOUT)
    };
    let unpack = format!("gzip -cd {IMAGE} 2>/dev/null");
    let head = host
        .runner
        .run(shell(format!("{unpack} | head -c 17408")))
        .await?
        .stdout;
    let start =
        second_partition(&head).ok_or_else(|| io::Error::other("no image this router knows"))?;
    let from = start.saturating_add(1);
    let superblock = host
        .runner
        .run(shell(format!("{unpack} | tail -c +{from} | head -c 96")))
        .await?
        .stdout;
    let length =
        squashfs_length(&superblock).ok_or_else(|| io::Error::other("no squashfs in the image"))?;
    if !carry::fits(length, plan::sizes(root, &[])) {
        return Err(io::Error::other("no room to unpack the image's root"));
    }
    let out = host
        .runner
        .run(shell(format!(
            "{unpack} | tail -c +{from} | head -c {length} > {PARTITION}"
        )))
        .await?;
    let written = std::fs::metadata(root.path(PARTITION)).map_or(0, |m| m.len());
    if !out.success() || written != length {
        std::fs::remove_file(root.path(PARTITION)).unwrap_or(());
        return Err(io::Error::other("the image's root couldn't be unpacked"));
    }
    Ok(())
}

/// Looks into the image on the router. `kept`: the files its settings bring
/// along.
///
/// # Errors
/// It isn't an image this can read; it may still be one to install.
pub(super) async fn open<R: Runner>(host: &Host<R>, kept: &[OsString]) -> io::Result<Contents> {
    let root = &host.root;
    unmount(host).await;
    for dir in [MOUNT, SCRATCH] {
        let dir = root.path(dir);
        if dir.exists() {
            std::fs::remove_dir_all(&dir)?;
        }
        std::fs::create_dir_all(&dir)?;
    }
    let at = root_in_tar(&mut File::open(root.path(IMAGE))?)?;
    let (file, offset) = if let Some(at) = at {
        (IMAGE, at)
    } else {
        partition(host).await?;
        (PARTITION, 0)
    };
    let mount = Cmd::new("/bin/mount").args([
        "-t",
        "squashfs",
        "-o",
        &format!("ro,nosuid,nodev,noexec,loop,offset={offset}"),
        file,
        MOUNT,
    ]);
    let result = if quiet(host, mount).await {
        let result = take(root, &apk_files(kept));
        if !quiet(host, Cmd::new("/bin/umount").arg(MOUNT)).await {
            tracing::warn!("couldn't unmount the firmware image");
        }
        result
    } else {
        Err(io::Error::other("the image's root couldn't be mounted"))
    };
    std::fs::remove_file(root.path(PARTITION)).unwrap_or(());
    let contents = result?;
    if contents.firmware == Firmware::default() {
        return Err(io::Error::other("the image doesn't say what it is"));
    }
    Ok(contents)
}

#[cfg(test)]
#[allow(
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use super::super::tests::pretend::{image, member};
    use super::*;

    fn tar(bytes: &[u8]) -> Option<u64> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image");
        std::fs::write(&path, bytes).unwrap();
        root_in_tar(&mut File::open(path).unwrap()).unwrap()
    }

    #[test]
    fn the_root_is_found_in_a_sysupgrade_tar() {
        // three headers, two sectors of CONTROL and kernel… and its own
        let at = tar(&image()).unwrap();
        let bytes = image();
        let at = usize::try_from(at).unwrap();
        assert_eq!(&bytes[at..at + 4], b"hsqs");
        assert_eq!(at % 512, 0);
    }

    #[test]
    fn anything_else_is_no_tar_with_a_root() {
        let control = member("sysupgrade-x/CONTROL", b"BOARD=x");
        let mut endless = member("sysupgrade-x/CONTROL", b"");
        endless[124..135].copy_from_slice(b"77777777777");
        let mut no_size = member("sysupgrade-x/CONTROL", b"");
        no_size[124..135].copy_from_slice(b"99999999999");
        for bytes in [
            Vec::new(),
            b"\x1f\x8b\x08 a gzip".to_vec(),
            vec![0; 4096],
            control.clone(),
            // a root that isn't a squashfs, and one in no board's folder
            [control, member("sysupgrade-x/root", b"UBI#")].concat(),
            member("other/root", b"hsqs"),
            member("sysupgrade-x/root", b""),
            endless,
            image()[..900].to_vec(),
            // a size that's no number, and members without end
            no_size,
            member("sysupgrade-x/CONTROL", b"x").repeat(20),
        ] {
            assert_eq!(tar(&bytes), None);
        }
    }

    #[test]
    fn a_disks_second_partition() {
        let mut disk = vec![0_u8; 34 * 512];
        assert_eq!(second_partition(&disk), None);
        disk[512..520].copy_from_slice(b"EFI PART");
        assert_eq!(second_partition(&disk), None, "no partition there");
        disk[1184..1192].copy_from_slice(&33_280_u64.to_le_bytes());
        assert_eq!(second_partition(&disk), Some(33_280 * 512));
        disk[1184..1192].copy_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(second_partition(&disk), None);
        assert_eq!(second_partition(b"short"), None);

        let mut superblock = vec![0_u8; 96];
        superblock[..4].copy_from_slice(b"hsqs");
        assert_eq!(squashfs_length(&superblock), None);
        superblock[40..48].copy_from_slice(&5_000_u64.to_le_bytes());
        assert_eq!(squashfs_length(&superblock), Some(8_192));
        superblock[40..48].copy_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(squashfs_length(&superblock), None);
    }

    /// A link in an image could point at the router's own files.
    #[test]
    fn links_in_an_image_are_never_followed() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("new");
        std::fs::create_dir_all(base.join("etc")).unwrap();
        std::fs::write(dir.path().join("secret"), "x").unwrap();
        std::fs::write(base.join("etc/own"), "own").unwrap();
        std::os::unix::fs::symlink("../../secret", base.join("etc/file")).unwrap();
        std::os::unix::fs::symlink("../..", base.join("etc/dir")).unwrap();
        assert_eq!(read_text(&base, "etc/own"), "own");
        for rel in ["etc/file", "etc/dir/secret", "etc", "etc/none"] {
            assert!(read(&base, rel).is_err(), "{rel}");
        }
        // nor is anything read that could fill the memory
        let huge = File::create(base.join("etc/huge")).unwrap();
        huge.set_len(MAX_FILE).unwrap();
        assert!(read(&base, "etc/huge").is_err());
        assert_eq!(files(&base, "etc"), ["dir", "file", "huge", "own"]);
        assert_eq!(files(&base, "none"), Vec::<String>::new());
    }

    #[test]
    fn what_a_firmware_says_it_is() {
        let db = parse_database("P:kernel\nV:6.12.121~6d1b2a-r1\n");
        let f = firmware(
            "DISTRIB_ID='MilkFlint'\nDISTRIB_RELEASE=\"1.0.0b9\"\nDISTRIB_REVISION='r33513-2781973f34'\nDISTRIB_X=''\n",
            &db,
        );
        assert_eq!(f.distribution.as_deref(), Some("MilkFlint"));
        assert_eq!(f.version.as_deref(), Some("1.0.0b9"));
        assert_eq!(f.kernel.as_deref(), Some("6.12.121"));
        assert_eq!(firmware("", &BTreeMap::new()), Firmware::default());
    }

    #[test]
    fn the_world_is_pinned_as_the_first_start_does() {
        let db = parse_database(
            "P:dnsmasq-full\nV:2.91-r1\no:dnsmasq\n\nP:hostapd-common\nV:3\no:hostapd\n\nP:banip\nV:1.9.2\no:banip\n\nP:other\nV:1\no:other\n",
        );
        let script = "#!/bin/sh\norigins='\ndnsmasq hostapd\n'\nnames='banip'\n";
        assert_eq!(
            pinned_world("dnsmasq-full\nother\nbanip=1\n", &db, script),
            "dnsmasq-full=2.91-r1\nother\nbanip=1\nhostapd-common=3\n"
        );
        assert_eq!(pinned_world("other\n", &db, ""), "other\n");

        // the real script says it the same way: an earlier firmware reads it so
        let script = include_str!(
            "../../../../../../package/milkflint/milkflint-ui/files/features/apk-pins/uci-defaults"
        );
        let (origins, names) = (words(script, "origins"), words(script, "names"));
        assert!(
            origins.contains(&"feeds/base/network/services/dnsmasq"),
            "{origins:?}"
        );
        assert!(names.contains(&"banip"), "{names:?}");
    }

    #[test]
    fn only_feeds_and_keys_come_from_the_settings() {
        let kept = [
            "/etc/apk/keys/mine.pem",
            "/etc/apk/repositories.d/customfeeds.list",
            "/etc/apk/world",
            "/etc/apk/keys/../../shadow",
            "/etc/config/network",
        ]
        .map(str::to_owned);
        let kept_as_listed: Vec<OsString> = kept.iter().map(Into::into).collect();
        assert_eq!(apk_files(&kept_as_listed), kept[..2]);
    }
}
