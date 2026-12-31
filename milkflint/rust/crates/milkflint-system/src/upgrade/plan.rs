//! What the new firmware means for each package the user added, asked of apk
//! itself over a pretend root with the new firmware's state
//! ([`super::image::SCRATCH`]): its feeds, its kernel's drivers, its pins and
//! what it already has. The router's own packages aren't touched.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::time::Duration;

use milkflint_sys::{Cmd, Host, Root, Runner};
use serde::Deserialize;

use super::added::{Added, Installed, valid_name};
use super::image::SCRATCH;
use super::wire::{Code, Fate, File, Package, Plan, Reason, Room, Space, tail};

/// The feeds' indexes and the packages downloaded for the new firmware. It's
/// what an upgrade brings along, so it's laid out as apk's own cache.
pub(super) const CACHE: &str = "/tmp/milkflint-upgrade/carry/cache";
const FEEDS: &str = "/etc/apk/repositories.d";

/// Memory left alone whatever is brought along.
const SPARE_MEMORY: u64 = 64 << 20;
/// Storage left free for the new firmware's own use.
const SPARE_STORAGE: u64 = 24 << 20;

/// apk over the new firmware's state.
pub(super) fn apk() -> Cmd {
    Cmd::new("/usr/bin/apk").args([
        "--root",
        SCRATCH,
        "--root-tmpfs=no",
        "--cache-dir",
        CACHE,
        // the indexes just read serve until the upgrade
        "--cache-max-age",
        "1440",
        "--timeout",
        "15",
    ])
}

/// A feed's address on a line of a repositories list (`@tag URL`, `URL`).
fn address(line: &str) -> Option<&str> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    line.split_ascii_whitespace()
        .find(|w| w.contains('/') || w.contains(':'))
}

/// Every feed line of the new firmware goes through `keep`: false takes it out.
fn filter_feeds(root: &Root, keep: impl Fn(&str) -> bool) -> io::Result<usize> {
    let mut left = 0_usize;
    for name in root.list(format!("{SCRATCH}{FEEDS}")) {
        let path = root.path(format!("{SCRATCH}{FEEDS}/{name}"));
        let text = std::fs::read_to_string(&path)?;
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| address(l).is_some_and(&keep))
            .collect();
        left = left.saturating_add(lines.len());
        std::fs::write(&path, format!("{}\n", lines.join("\n")))?;
    }
    Ok(left)
}

/// The addresses `apk update` warned about.
fn unread(output: &str) -> Vec<String> {
    let mut list: Vec<String> = output
        .lines()
        .filter_map(|l| l.trim().strip_prefix("WARNING: "))
        .filter_map(|l| {
            l.split_ascii_whitespace()
                .find(|w| w.starts_with("http://") || w.starts_with("https://"))
        })
        .map(|url| url.trim_end_matches(':').to_owned())
        .collect();
    list.sort();
    list.dedup();
    list
}

/// Reads the new firmware's feeds. Gives those that couldn't be read, which
/// are left out from here on: apk would try them again for every package.
///
/// # Errors
/// None could be read, or they weren't all tried in time.
pub(super) async fn refresh<R: Runner>(host: &Host<R>) -> io::Result<Vec<String>> {
    let root = &host.root;
    std::fs::create_dir_all(root.path(CACHE))?;
    // a feed on this router's own disk won't be there after the upgrade
    let web = filter_feeds(root, |url| {
        url.starts_with("http://") || url.starts_with("https://")
    })?;
    if web == 0 {
        return Err(io::Error::other("the new firmware has no package feeds"));
    }
    let out = host
        .runner
        .run(
            apk()
                .arg("update")
                .timeout(Duration::from_mins(2))
                .merge_stderr(),
        )
        .await?;
    if out.timed_out {
        // it warned about some, and never got to the others
        return Err(io::Error::other("the package feeds took too long"));
    }
    let text = out.stdout_text();
    let failed = unread(&text);
    if !failed.is_empty() {
        let left = filter_feeds(root, |url| !failed.iter().any(|f| f == url))?;
        if left == 0 {
            return Err(io::Error::other("no feed could be read"));
        }
    } else if !out.success() {
        return Err(io::Error::other(
            tail(&text).unwrap_or_else(|| "no answer".to_owned()),
        ));
    }
    Ok(failed)
}

/// A package in apk's answer.
#[derive(Debug, Deserialize)]
struct Answer {
    name: String,
    version: String,
    #[serde(default, rename = "file-size")]
    size: u64,
    #[serde(default, rename = "installed-size")]
    installed: u64,
    #[serde(default)]
    status: Vec<String>,
}

/// Why apk can't put `name` on the new firmware, from what it said.
fn why(name: &str, said: &str, unread: &[String]) -> (Fate, Reason) {
    let missing = |package: &str| {
        said.lines()
            .any(|l| l.trim() == format!("{package} (no such package):"))
    };
    let driver_feed_unread = unread.iter().any(|u| u.contains("/kmods/"));
    if missing(name) {
        return if name.starts_with("kmod-") {
            if driver_feed_unread {
                (Fate::Unknown, Reason::Feed)
            } else {
                (Fate::Unavailable, Reason::Kernel)
            }
        } else if unread.is_empty() {
            (Fate::Unavailable, Reason::NotInFeeds)
        } else {
            (Fate::Unknown, Reason::Feed)
        };
    }
    if said.contains("(no such package):") {
        return if unread.is_empty() {
            (Fate::Unavailable, Reason::Needs)
        } else {
            (Fate::Unknown, Reason::Feed)
        };
    }
    (Fate::Unavailable, Reason::Conflict)
}

/// What installing `name` on the new firmware takes.
async fn solve<R: Runner>(
    runner: &R,
    name: &str,
    unread: &[String],
) -> Result<Vec<Answer>, (Fate, Reason, Option<String>)> {
    let out = runner
        .run(
            apk()
                .args([
                    "query",
                    "--format",
                    "json",
                    "--fields",
                    "name,version,file-size,installed-size,status",
                    "--recursive",
                    "--world",
                    name,
                ])
                .timeout(Duration::from_secs(60))
                .max_stdout(4 << 20),
        )
        .await
        .map_err(|e| (Fate::Unknown, Reason::Apk, Some(e.to_string())))?;
    let said = out.stderr_text();
    let answers: Vec<Answer> = serde_json::from_slice(&out.stdout).unwrap_or_default();
    if answers.is_empty() {
        if out.timed_out || !said.contains("unable to select packages") {
            return Err((Fate::Unknown, Reason::Apk, tail(&said)));
        }
        let (state, reason) = why(name, &said, unread);
        return Err((state, reason, tail(&said)));
    }
    // an answer that names something else than packages is none
    if !answers.iter().all(|a| valid_name(&a.name)) {
        return Err((Fate::Unavailable, Reason::Apk, None));
    }
    Ok(answers)
}

/// The plan for `added`, one package after another.
pub(super) async fn make<R: Runner>(
    runner: &R,
    added: &[Added],
    included: &BTreeMap<String, Installed>,
    unread: Vec<String>,
    room: Room,
) -> Plan {
    let mut plan = Plan {
        unread,
        room,
        ..Plan::default()
    };
    for a in added {
        let mut row = Package {
            name: a.name.clone(),
            now: a.version.clone(),
            next: None,
            state: Fate::Included,
            reason: None,
            detail: None,
            ask: a.ask,
            service_off: a.service_off,
            needs: Vec::new(),
            dropped: false,
        };
        if let Some(p) = included.get(&a.name) {
            row.next = Some(p.version.clone());
            plan.packages.push(row);
            continue;
        }
        match solve(runner, &a.name, &plan.unread).await {
            Err((state, reason, detail)) => {
                row.state = state;
                row.reason = Some(reason);
                row.detail = detail;
            }
            Ok(answers) => {
                row.next = answers
                    .iter()
                    .find(|p| p.name == a.name)
                    .map(|p| p.version.clone());
                for p in answers {
                    // its own packages, or what of them stays as it is
                    if p.status.iter().any(|s| s == "installed") {
                        continue;
                    }
                    let at = plan
                        .files
                        .iter()
                        .position(|f| f.name == p.name && f.version == p.version)
                        .unwrap_or_else(|| {
                            plan.files.push(File {
                                name: p.name,
                                version: p.version,
                                size: p.size,
                                installed: p.installed,
                            });
                            plan.files.len().saturating_sub(1)
                        });
                    row.needs.push(at);
                }
                // nothing to install: the firmware has it under another name
                if !row.needs.is_empty() {
                    row.state = Fate::Ready;
                }
            }
        }
        plan.packages.push(row);
    }
    plan
}

/// The plan when the feeds can't say: they couldn't be read (`reason`), or
/// the new firmware can't take packages along anyway.
pub(super) fn unknown(
    added: &[Added],
    included: &BTreeMap<String, Installed>,
    room: Room,
    reason: Option<Reason>,
) -> Plan {
    let packages = added
        .iter()
        .map(|a| {
            let next = included.get(&a.name).map(|p| p.version.clone());
            Package {
                name: a.name.clone(),
                now: a.version.clone(),
                state: if next.is_some() {
                    Fate::Included
                } else {
                    Fate::Unknown
                },
                reason: reason.filter(|_| next.is_none()),
                next,
                detail: None,
                ask: a.ask,
                service_off: a.service_off,
                needs: Vec::new(),
                dropped: false,
            }
        })
        .collect();
    Plan {
        packages,
        room,
        ..Plan::default()
    }
}

/// A figure of `/proc/meminfo`, in bytes.
fn memory(meminfo: &str, name: &str) -> u64 {
    meminfo
        .lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))
        .and_then(|v| v.split_ascii_whitespace().next()?.parse::<u64>().ok())
        .unwrap_or(0)
        .saturating_mul(1024)
}

/// The sizes [`room`] is worked out from, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Sizes {
    pub(super) available: u64,
    pub(super) total: u64,
    pub(super) tmp_free: u64,
    pub(super) storage: u64,
    pub(super) settings: u64,
}

/// The room for packages. The files are in memory twice when the settings'
/// archive is made (they're in `/tmp`, so is the archive, and a package
/// hardly compresses). The first start unpacks the archive into a `/tmp`
/// that may take half the memory; from there everything goes to the new
/// firmware's storage, which is as big as this one's: an upgrade starts it
/// empty.
pub(super) fn room(s: Sizes) -> Room {
    let left = space(s);
    let now = left.now.checked_div(2).unwrap_or(0);
    Room {
        memory: now.min(left.start),
        storage: left.storage,
    }
}

/// The same for files of the user's own, which are in memory once, in the
/// settings' archive.
pub(super) fn space(s: Sizes) -> Space {
    Space {
        now: s
            .available
            .min(s.tmp_free)
            .saturating_sub(SPARE_MEMORY)
            .saturating_sub(s.settings),
        start: at_start(s).saturating_sub(s.settings),
        storage: stored(s).saturating_sub(s.settings),
    }
}

/// The largest archive the first start can unpack.
fn at_start(s: Sizes) -> u64 {
    s.total
        .checked_div(2)
        .unwrap_or(0)
        .saturating_sub(SPARE_MEMORY)
}

/// What the new firmware's storage has for all that's brought: a new file
/// system keeps up to a fifth of itself for its own use.
fn stored(s: Sizes) -> u64 {
    s.storage
        .saturating_sub(s.storage.checked_div(4).unwrap_or(0))
        .saturating_sub(SPARE_STORAGE)
}

/// Whether everything fits together, asked once it's all here: the settings
/// with the user's own files among them (`s.settings`, as sysupgrade lists
/// them), and packages of `parcel` bytes, already in `/tmp`, that take
/// `installed` more once installed. What only a flash adds (the parcel's
/// list, Network Quality's history, the archive's own headers) comes out of
/// the memory left alone.
pub(super) fn holds(parcel: u64, installed: u64, s: Sizes) -> Result<(), Code> {
    let archive = s.settings.saturating_add(parcel);
    if !super::carry::fits(parcel, s) || archive > at_start(s) {
        return Err(Code::Memory);
    }
    if archive.saturating_add(installed) > stored(s) {
        return Err(Code::Storage);
    }
    Ok(())
}

/// Reads [`Sizes`]. `kept`: the files the settings' archive has.
pub(super) fn sizes(root: &Root, kept: &[OsString]) -> Sizes {
    let info = root.read_or_empty("/proc/meminfo");
    let space = |path: &str| {
        rustix::fs::statvfs(root.path(path)).map_or((0, 0), |v| {
            (
                v.f_blocks.saturating_mul(v.f_frsize),
                v.f_bavail.saturating_mul(v.f_frsize),
            )
        })
    };
    let overlay = space("/overlay").0;
    Sizes {
        available: memory(&info, "MemAvailable"),
        total: memory(&info, "MemTotal"),
        tmp_free: space("/tmp").1,
        storage: if overlay > 0 { overlay } else { space("/").0 },
        settings: kept
            .iter()
            .filter_map(|p| std::fs::symlink_metadata(root.path(p)).ok())
            .fold(0, |sum, m| sum.saturating_add(m.len())),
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
    fn why_a_package_cant_be_had() {
        let kmods = ["https://x/kmods/6.12.1/packages.adb".to_owned()];
        let other = ["https://x/packages/packages.adb".to_owned()];
        let missing = "ERROR: unable to select packages:\n  kmod-x (no such package):\n    required by: world[kmod-x]\n";
        for (name, said, unread, answer) in [
            (
                "kmod-x",
                missing,
                &[][..],
                (Fate::Unavailable, Reason::Kernel),
            ),
            ("kmod-x", missing, &kmods[..], (Fate::Unknown, Reason::Feed)),
            (
                "kmod-x",
                missing,
                &other[..],
                (Fate::Unavailable, Reason::Kernel),
            ),
            ("app", missing, &[][..], (Fate::Unavailable, Reason::Needs)),
            ("app", missing, &kmods[..], (Fate::Unknown, Reason::Feed)),
            (
                "app",
                "  app (no such package):\n",
                &[][..],
                (Fate::Unavailable, Reason::NotInFeeds),
            ),
            (
                "app",
                "  app-1:\n    breaks: world[app=2]\n",
                &[][..],
                (Fate::Unavailable, Reason::Conflict),
            ),
        ] {
            assert_eq!(why(name, said, unread), answer, "{name} {said}");
        }
    }

    #[test]
    fn the_feeds_that_couldnt_be_read() {
        let said = " [https://a/x/packages.adb]\nWARNING: updating and opening https://b/y/packages.adb: HTTP error 404\nWARNING: updating and opening https://b/y/packages.adb: again\nWARNING: something else\n";
        assert_eq!(unread(said), ["https://b/y/packages.adb"]);
        assert_eq!(address("@tag https://b/y"), Some("https://b/y"));
        assert_eq!(address("  # https://b/y"), None);
        assert_eq!(
            address("/www/feed/packages.adb"),
            Some("/www/feed/packages.adb")
        );
    }

    #[test]
    fn room_leaves_the_router_its_own() {
        const MB: u64 = 1 << 20;
        // a Flint 2: 1 GB, most of it free, 7 GB of storage
        let flint = Sizes {
            available: 600 * MB,
            total: 1000 * MB,
            tmp_free: 450 * MB,
            storage: 7000 * MB,
            settings: 2 * MB,
        };
        let r = room(flint);
        assert_eq!(r.memory, 192 * MB);
        assert_eq!(r.storage, (7000 - 1750 - 24 - 2) * MB);
        // /tmp is half the memory at the first start, whatever is free now
        let r = room(Sizes {
            available: 990 * MB,
            tmp_free: 990 * MB,
            total: 400 * MB,
            ..flint
        });
        assert_eq!(r.memory, 134 * MB);
        // nothing known is no room, never too much
        assert_eq!(room(Sizes::default()), Room::default());
        assert_eq!(
            room(Sizes {
                settings: u64::MAX,
                ..flint
            }),
            Room::default()
        );
        assert_eq!(
            memory("MemTotal:  12 kB\nMemAvailable: 9 kB\n", "MemAvailable"),
            9216
        );
        assert_eq!(memory("MemAvailable: x\n", "MemAvailable"), 0);
    }

    /// Each limit by itself, to the byte: the others have plenty.
    #[test]
    fn everything_together_fits_to_the_byte() {
        const MB: u64 = 1 << 20;
        let plenty = Sizes {
            available: 9000 * MB,
            total: 9000 * MB,
            tmp_free: 9000 * MB,
            storage: 9000 * MB,
            settings: 3 * MB,
        };
        let (parcel, installed) = (5 * MB, 11 * MB);
        // the archive, and what's left alone beside it
        let now = (3 + 5 + 32) * MB;
        let start = 2 * (3 + 5 + 64) * MB;
        // three quarters of it, less what's left free, is all that's brought
        let storage = (3 + 5 + 11 + 24) * MB * 4 / 3;
        for (tight, short, code) in [
            (
                Sizes {
                    available: now,
                    ..plenty
                },
                Sizes {
                    available: now - 1,
                    ..plenty
                },
                Code::Memory,
            ),
            (
                Sizes {
                    tmp_free: now,
                    ..plenty
                },
                Sizes {
                    tmp_free: now - 1,
                    ..plenty
                },
                Code::Memory,
            ),
            (
                Sizes {
                    total: start,
                    ..plenty
                },
                Sizes {
                    total: start - 1,
                    ..plenty
                },
                Code::Memory,
            ),
            (
                Sizes { storage, ..plenty },
                Sizes {
                    storage: storage - 1,
                    ..plenty
                },
                Code::Storage,
            ),
        ] {
            assert_eq!(holds(parcel, installed, tight), Ok(()), "{tight:?}");
            assert_eq!(holds(parcel, installed, short), Err(code), "{short:?}");
            // a byte more of anything is too much where there was just enough
            assert_eq!(holds(parcel + 1, installed, tight), Err(code), "{tight:?}");
        }
        // installed bytes count on the storage only
        assert_eq!(holds(0, 5000 * MB, plenty), Ok(()));
        assert_eq!(holds(0, 7000 * MB, plenty), Err(Code::Storage));
        assert_eq!(holds(u64::MAX, u64::MAX, plenty), Err(Code::Memory));
        // what room() lets through fits here too, downloaded by then
        let picked = room(plenty);
        let then = Sizes {
            available: plenty.available - picked.memory,
            tmp_free: plenty.tmp_free - picked.memory,
            ..plenty
        };
        let left = picked.storage.saturating_sub(picked.memory);
        assert_eq!(holds(picked.memory, left, then), Ok(()));
    }
}
