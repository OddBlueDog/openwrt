//! The user's own files that an upgrade leaves behind, and the list that
//! brings them along.
//!
//! sysupgrade keeps the packages' settings, what `/lib/upgrade/keep.d` names
//! and what's on `/etc/sysupgrade.conf`, the user's own list. Everything else
//! the user put on the router is gone with the old firmware, without a word:
//! a script in `/bin`, the keys in `/root/.ssh`. The Upgrade page shows those
//! files, and the ones chosen go on that list before sysupgrade reads it.
//!
//! The list only changes once sysupgrade has said, of a copy with the new
//! lines, that it takes exactly what was chosen: every bit of it, and nothing
//! else. A folder on it stays a folder, with what's put in it later, as the
//! list has it for everyone.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::Path;
use std::sync::Arc;

use milkflint_core::lock;
use milkflint_sys::{Root, Runner, pkgdb::APK_INSTALLED};

use super::wire::{Behind, Cant, Code, Kind, Own, Pick, Problem, Space, Stage};
use super::{Upgrade, WORK, crontab, plan};

/// Where the overlay keeps what isn't as the firmware had it.
const OVERLAY: &str = "/overlay/upper";
/// The user's list of what an upgrade keeps.
pub(super) const LIST: &str = "/etc/sysupgrade.conf";
/// The same with the chosen files on it, while sysupgrade is asked about it.
pub(super) const TRIAL: &str = "/tmp/milkflint-upgrade/sysupgrade.conf";
/// The environment variable that has sysupgrade read another list.
pub(super) const OTHER_LIST: &str = "SYSUPGRADE_CONF";
const LINKS: &str = "/etc/rc.d";
/// Which links the packages have made, among other things about them.
const PACKAGES: &str = "/lib/apk/packages";

/// What the router writes for itself, which is nobody's own. The new firmware
/// writes it again, or sysupgrade has what matters of it on its list. Only
/// what was recorded goes with the old firmware: saved logs, data usage and
/// AdGuard Home's statistics, which the page says. (Network Quality's history
/// comes along by its own hook.)
const PASSED_OVER: &[&str] = &[
    LINKS,
    "/dev",
    "/etc/apk/repositories.d/milkflint.list",
    "/etc/apk/world",
    "/etc/backup/installed_packages.txt",
    "/etc/board.json",
    "/etc/group-",
    "/etc/luci-uploads/.placeholder",
    "/etc/milkflint",
    "/etc/nlbwmon",
    "/etc/passwd-",
    "/etc/shadow-",
    LIST,
    "/etc/urandom.seed",
    "/lib/apk",
    "/proc",
    "/root/milkflint-logs",
    "/root/milkflint-netquality",
    "/root/milkflint-usage",
    "/root/milkflint-wifi",
    "/run",
    "/srv/adguardhome",
    "/sys",
    "/tmp",
    "/usr/lib/milkflint",
    "/usr/lib/opkg",
    "/var",
];
/// Folders the firmware hasn't got, but that are a place for things rather
/// than a thing: what's in them is shown one by one.
const SHELVES: &[&str] = &[
    "/home",
    "/opt",
    "/opt/bin",
    "/opt/etc",
    "/srv",
    "/usr/local",
    "/usr/local/bin",
    "/usr/local/etc",
    "/usr/local/sbin",
];
/// Where cron looks for a command given by its name alone.
const PATHS: &[&str] = &["/sbin", "/usr/sbin", "/bin", "/usr/bin"];
/// A folder with more in it than this is something else's data, not a few
/// files to bring along (Docker's, say): it's counted no further.
const MANY: u32 = 2000;
/// The most the overlay may have for the router to look through it: enough
/// for hundreds of packages, and a few megabytes of names at worst.
const ENTRIES: u32 = if cfg!(test) { 8_000 } else { 50_000 };
/// The most the page gets: beyond it only their number. One of those can
/// still be chosen, by whoever knows its path.
const SHOWN: usize = 300;

/// A file or a folder of the user's own.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Found {
    own: Own,
    /// The files it is, or has in it.
    files: Vec<OsString>,
    /// A service's links in `/etc/rc.d`: without them it doesn't start.
    links: Vec<OsString>,
}

/// What an upgrade leaves behind.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Left {
    found: Vec<Found>,
    room: Space,
    /// What it keeps, as sysupgrade lists it.
    kept: Vec<OsString>,
    /// Where something else is mounted: what's under it can't be seen.
    mounts: Vec<OsString>,
}

/// Files that sysupgrade takes once they're on the list, and the list with
/// them on it, which nobody has written yet.
#[derive(Debug)]
pub(super) struct Choice {
    was: Option<Vec<u8>>,
    now: Vec<u8>,
    /// All that's kept then.
    pub(super) kept: Vec<OsString>,
}

/// The user's list as it was, for an upgrade that doesn't happen.
#[derive(Debug)]
pub(super) struct Before {
    was: Option<Vec<u8>>,
    now: Vec<u8>,
}

impl Before {
    /// Puts it back, unless somebody else has changed it since.
    pub(super) fn put_back(self, root: &Root) -> io::Result<()> {
        if root.read_bytes(LIST)?.as_ref() != Some(&self.now) {
            return Ok(());
        }
        self.was.map_or_else(
            || std::fs::remove_file(root.path(LIST)),
            |was| write_list(root, &was),
        )
    }
}

/// The user's list. Only a plain file: another in the place of a link or a
/// device would be something else than it was.
fn read_list(root: &Root) -> io::Result<Option<Vec<u8>>> {
    match std::fs::symlink_metadata(root.path(LIST)) {
        Ok(m) if !m.is_file() => Err(io::Error::other("it isn't a plain file")),
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => root.read_bytes(LIST),
    }
}

/// Writes it, as private as it was and still its owner's.
fn write_list(root: &Root, bytes: &[u8]) -> io::Result<()> {
    let was = std::fs::symlink_metadata(root.path(LIST)).ok();
    let mode = was.as_ref().map_or(0o644, |m| m.permissions().mode());
    root.write_atomic(LIST, bytes, mode & 0o7777)?;
    let Some(was) = was else { return Ok(()) };
    let is = std::fs::symlink_metadata(root.path(LIST))?;
    if (is.uid(), is.gid()) == (was.uid(), was.gid()) {
        return Ok(());
    }
    std::os::unix::fs::chown(root.path(LIST), Some(was.uid()), Some(was.gid()))
}

/// `path` is `folder`, or in it.
fn within(path: &OsStr, folder: &OsStr) -> bool {
    path.as_bytes()
        .strip_prefix(folder.as_bytes())
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(b"/"))
}

/// The folder `path` is in; the root is `""`.
fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// `name` in the folder `dir`, whose root is `""`.
fn join(dir: &OsStr, name: &OsStr) -> OsString {
    OsString::from_vec([dir.as_bytes(), name.as_bytes()].join(&b'/'))
}

/// Where a link at `path` leads, by its text alone.
fn leads(path: &OsStr, target: &Path) -> OsString {
    let target = target.as_os_str().as_bytes();
    let dir = path.as_bytes().rsplitn(2, |b| *b == b'/').nth(1);
    let from = if target.starts_with(b"/") {
        &[][..]
    } else {
        dir.unwrap_or_default()
    };
    let mut parts: Vec<&[u8]> = Vec::new();
    let split = |text| <[u8]>::split(text, |b| *b == b'/');
    for part in split(from).chain(split(target)) {
        match part {
            b"" | b"." => {}
            b".." => drop(parts.pop()),
            _ => parts.push(part),
        }
    }
    let whole: Vec<u8> = parts.iter().flat_map(|p| [b"/", *p].concat()).collect();
    OsString::from_vec(whole)
}

/// The files and the folders apk's database has; none when it isn't one: a
/// package's folder comes before the files in it, and the root's name is "".
pub(super) fn packaged(database: &str) -> Option<(HashSet<String>, HashSet<String>)> {
    let (mut files, mut dirs) = (HashSet::new(), HashSet::new());
    let mut dir: Option<String> = None;
    let mut packages = 0_u32;
    for line in database.lines() {
        if line.starts_with("P:") {
            packages = packages.saturating_add(1);
            dir = None;
        } else if let Some(name) = line.strip_prefix("F:") {
            let path = if name.is_empty() {
                String::new()
            } else {
                format!("/{name}")
            };
            let mut above = path.as_str();
            while !above.is_empty() && dirs.insert(above.to_owned()) {
                above = parent(above);
            }
            dir = Some(path);
        } else if let Some(name) = line.strip_prefix("R:") {
            let _ = files.insert(format!("{}/{name}", dir.as_ref()?));
        }
    }
    (packages > 0).then_some((files, dirs))
}

/// The links the packages have a hand in: `<priority>:<link>:<target>` each,
/// whichever of them has it now.
fn alternatives(root: &Root) -> HashSet<String> {
    root.list(PACKAGES)
        .iter()
        .filter(|n| n.ends_with(".alternatives"))
        .filter_map(|n| root.read_lossy(format!("{PACKAGES}/{n}")))
        .flat_map(|text| {
            text.split_whitespace()
                .filter_map(|a| a.split(':').nth(1).map(str::to_owned))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The folders something else is mounted on, but for the root. The kernel
/// writes a space, a tab, a line's end and a backslash as `\` and three
/// octal digits.
fn mounts(root: &Root) -> io::Result<Vec<OsString>> {
    let text = root
        .read_bytes("/proc/mounts")?
        .ok_or(io::ErrorKind::NotFound)?;
    let unescape = |field: &[u8]| {
        let mut name = Vec::with_capacity(field.len());
        let mut rest = field;
        while let [first, after @ ..] = rest {
            let code = after
                .get(..3)
                .filter(|_| *first == b'\\')
                .and_then(|digits| std::str::from_utf8(digits).ok())
                .and_then(|digits| u8::from_str_radix(digits, 8).ok());
            name.push(code.unwrap_or(*first));
            rest = after
                .get(if code.is_some() { 3 } else { 0 }..)
                .unwrap_or_default();
        }
        OsString::from_vec(name)
    };
    Ok(text
        .split(|b| *b == b'\n')
        .filter_map(|line| line.split(|b| *b == b' ').nth(1))
        .map(unescape)
        .filter(|p| p != "/")
        .collect())
}

/// `path` as a line of the list; none when no line stands for it alone.
///
/// sysupgrade hands the lines to the shell, which splits them at spaces and
/// takes `*` and the like for a pattern. So each of those is written as a
/// pattern that only it fits: `[*]`. Nothing says "a space" in one word, but
/// `[[:blank:]]` is a space or a tab, and a name with a tab in it, or
/// another control character, can't be on the list.
fn line(path: &OsStr, folder: bool) -> Option<String> {
    let mut line = String::new();
    for c in path.to_str()?.chars() {
        match c {
            ' ' => line.push_str("[[:blank:]]"),
            '*' | '?' | '[' => line.extend(['[', c, ']']),
            '\\' => line.push_str("[\\\\]"),
            c if c.is_control() => return None,
            c => line.push(c),
        }
    }
    if folder {
        line.push('/');
    }
    Some(line)
}

/// What the running firmware and its packages have.
struct Theirs {
    files: HashSet<String>,
    dirs: HashSet<String>,
    links: HashSet<String>,
}

/// One look through the overlay.
struct Look<'a> {
    root: &'a Root,
    kept: HashSet<&'a OsStr>,
    theirs: Theirs,
    /// What the new firmware has, when it could be looked into.
    next: Option<&'a HashSet<String>>,
    mounts: Vec<OsString>,
    words: HashSet<String>,
    /// How much was looked at.
    seen: u32,
    found: Vec<Found>,
}

impl Look<'_> {
    /// The names a folder has in the overlay, one after another. A folder
    /// that's gone by now has none; one that can't be read isn't an empty
    /// one, and what's in it would be left behind without a word.
    fn names(&self, dir: &OsStr) -> io::Result<impl Iterator<Item = io::Result<OsString>> + use<>> {
        let at = self.root.path(over(dir));
        let read = match std::fs::read_dir(&at) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            read => Some(read.map_err(|e| about(dir, &e))?),
        };
        let dir = dir.to_owned();
        Ok(read.into_iter().flatten().map(move |entry| {
            entry
                .map(|e| join(&dir, &e.file_name()))
                .map_err(|e| about(&dir, &e))
        }))
    }

    /// What `path` is in the overlay; none when it's gone by now.
    fn is(&mut self, path: &OsStr) -> io::Result<Option<std::fs::Metadata>> {
        self.seen = self.seen.saturating_add(1);
        if self.seen > ENTRIES {
            return Err(io::Error::other(format!("more than {ENTRIES} files")));
        }
        match std::fs::symlink_metadata(self.root.path(over(path))) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(about(path, &e)),
            Ok(m) => Ok(Some(m)),
        }
    }

    fn passes_over(&self, path: &OsStr) -> bool {
        // what's under a mount can't be seen, by sysupgrade either
        self.mounts.iter().any(|m| m == path)
            || path.to_str().is_some_and(|p| {
                PASSED_OVER.contains(&p)
                    || p.ends_with("/__pycache__")
                    || p.ends_with("-opkg")
                    || p.ends_with(".apk-new")
            })
    }

    /// The firmware or a package has it.
    fn has(&self, path: &OsStr) -> bool {
        path.to_str()
            .is_some_and(|p| self.theirs.files.contains(p) || self.theirs.dirs.contains(p))
            || std::fs::symlink_metadata(self.root.path(join(OsStr::new("/rom"), rel(path))))
                .is_ok()
    }

    /// Whether it's the user's, and nothing sysupgrade keeps.
    fn left(&self, path: &OsStr, is: &std::fs::Metadata) -> bool {
        if self.kept.contains(path) || !(is.is_file() || is.is_symlink()) {
            return false;
        }
        // not the links packages make (busybox's stand-ins), nor one to nothing
        !is.is_symlink()
            || (!path.to_str().is_some_and(|p| self.theirs.links.contains(p))
                && self.root.link_target(path).is_some_and(|target| {
                    std::fs::symlink_metadata(self.root.path(leads(path, &target))).is_ok()
                }))
    }

    /// The new firmware has something there.
    fn replaces(&self, path: &OsStr) -> bool {
        self.next
            .zip(path.to_str())
            .is_some_and(|(next, p)| next.contains(p))
    }

    fn folder(&mut self, dir: &OsStr) -> io::Result<()> {
        for path in self.names(dir)? {
            let path = path?;
            if self.passes_over(&path) {
                continue;
            }
            let Some(is) = self.is(&path)? else { continue };
            if is.is_dir() {
                if self.has(&path) || path.to_str().is_some_and(|p| SHELVES.contains(&p)) {
                    self.folder(&path)?;
                } else {
                    self.whole(&path)?;
                }
            } else if !self.has(&path) && self.left(&path, &is) {
                self.one(path, &is);
            }
        }
        Ok(())
    }

    fn one(&mut self, path: OsString, is: &std::fs::Metadata) {
        let text = path.to_string_lossy().into_owned();
        let scheduled = self.words.contains(&text)
            || text
                .rsplit_once('/')
                .is_some_and(|(place, name)| PATHS.contains(&place) && self.words.contains(name));
        let target = self.root.link_target(&path);
        self.found.push(Found {
            own: Own {
                path: text,
                kind: if is.is_symlink() {
                    Kind::Link
                } else {
                    Kind::File
                },
                target: target.map(|t| leads(&path, &t).to_string_lossy().into_owned()),
                files: 1,
                size: is.len(),
                scheduled,
                replaces: self.replaces(&path),
                cant: line(&path, false).is_none().then_some(Cant::Name),
            },
            files: vec![path],
            links: Vec::new(),
        });
    }

    /// A folder of the user's own is one thing, whatever is in it: sysupgrade
    /// takes it all, so all of it counts.
    fn whole(&mut self, folder: &OsStr) -> io::Result<()> {
        let (mut files, mut size, mut seen) = (Vec::new(), 0_u64, 0_u32);
        let (mut theirs, mut replaces, mut named) = (true, false, line(folder, true).is_some());
        // each folder to look in, and whether what it has is nobody's own
        let mut rest = vec![(folder.to_owned(), false)];
        'all: while let Some((dir, passed)) = rest.pop() {
            for path in self.names(&dir)? {
                let path = path?;
                let Some(is) = self.is(&path)? else { continue };
                if self.kept.contains(path.as_os_str()) {
                    continue;
                }
                seen = seen.saturating_add(1);
                if seen > MANY {
                    break 'all;
                }
                let passed = passed || self.passes_over(&path);
                if is.is_dir() {
                    rest.push((path, passed));
                } else if is.is_file() || is.is_symlink() {
                    theirs &= passed || !self.left(&path, &is);
                    replaces |= self.replaces(&path);
                    // the archive's own list has a name to a line
                    named &= !path.as_bytes().contains(&b'\n');
                    size = size.saturating_add(is.len());
                    files.push(path);
                }
            }
        }
        let inside = |path: &OsStr| within(path, folder);
        // nothing in it is the user's, or it's kept as far as anyone can tell
        if theirs && (seen <= MANY || self.kept.iter().any(|k| inside(k))) {
            return Ok(());
        }
        let cant = if !named {
            Some(Cant::Name)
        } else if self.mounts.iter().any(|m| inside(m)) {
            Some(Cant::Disk)
        } else {
            (seen > MANY).then_some(Cant::Many)
        };
        self.found.push(Found {
            own: Own {
                path: folder.to_string_lossy().into_owned(),
                kind: Kind::Folder,
                target: None,
                files: u32::try_from(files.len()).unwrap_or(u32::MAX),
                size,
                scheduled: self.words.iter().any(|w| inside(OsStr::new(w))),
                replaces,
                cant,
            },
            files,
            links: Vec::new(),
        });
        Ok(())
    }

    /// A service of the user's own only starts with its links in
    /// `/etc/rc.d`: they go with it, or by themselves when it's kept already.
    fn services(&mut self) -> io::Result<()> {
        let mut links = self
            .names(OsStr::new(LINKS))?
            .collect::<io::Result<Vec<_>>>()?;
        links.sort();
        for link in links {
            let Some(target) = self.root.link_target(&link) else {
                continue;
            };
            let to = leads(&link, &target);
            if self.kept.contains(link.as_os_str()) || self.has(&to) {
                continue;
            }
            let at = self.found.iter().position(|f| {
                let path = OsStr::new(&f.own.path);
                path == to || (f.own.kind == Kind::Folder && within(&to, path))
            });
            let at = match at {
                Some(at) => at,
                None if self.kept.contains(to.as_os_str()) => {
                    self.found.push(Found {
                        own: Own {
                            path: to.to_string_lossy().into_owned(),
                            kind: Kind::Service,
                            target: None,
                            files: 0,
                            size: 0,
                            scheduled: false,
                            replaces: false,
                            cant: None,
                        },
                        files: Vec::new(),
                        links: Vec::new(),
                    });
                    self.found.len().saturating_sub(1)
                }
                None => continue,
            };
            if let Some(f) = self.found.get_mut(at) {
                if f.own.kind == Kind::Service {
                    f.own.files = f.own.files.saturating_add(1);
                }
                if line(&link, false).is_none() {
                    f.own.cant = Some(Cant::Name);
                }
                f.links.push(link);
            }
        }
        Ok(())
    }
}

/// `path` from the root on, without its first slash.
fn rel(path: &OsStr) -> &OsStr {
    let bytes = path.as_bytes();
    OsStr::from_bytes(bytes.strip_prefix(b"/").unwrap_or(bytes))
}

/// Where the overlay has `path`.
fn over(path: &OsStr) -> OsString {
    join(OsStr::new(OVERLAY), rel(path))
}

/// `e`, with what it's about.
fn about(path: &OsStr, e: &io::Error) -> io::Error {
    io::Error::new(e.kind(), format!("{}: {e}", path.to_string_lossy()))
}

/// The user's files that aren't among `kept`, all of them: when a part of
/// the router can't be read, nobody can tell. `next`: the new firmware's.
fn look(
    root: &Root,
    kept: Vec<OsString>,
    space: Space,
    next: Option<&HashSet<String>>,
) -> io::Result<Left> {
    let database = root
        .read_lossy(APK_INSTALLED)
        .and_then(|text| packaged(&text));
    let Some((files, dirs)) = database else {
        return Err(io::Error::other(format!("{APK_INSTALLED} can't be read")));
    };
    if !root.path(OVERLAY).is_dir() {
        return Err(io::Error::other(format!("no {OVERLAY}")));
    }
    let mounts = mounts(root).map_err(|e| about(OsStr::new("/proc/mounts"), &e))?;
    let mut look = Look {
        root,
        kept: kept.iter().map(OsString::as_os_str).collect(),
        theirs: Theirs {
            files,
            dirs,
            links: alternatives(root),
        },
        next,
        mounts,
        words: crontab::words(root),
        seen: 0,
        found: Vec::new(),
    };
    look.folder(OsStr::new(""))?;
    look.services()?;
    let Look {
        mut found,
        mounts: disks,
        ..
    } = look;
    for f in &mut found {
        if f.own.cant.is_none() && f.own.size > space.least() {
            f.own.cant = Some(Cant::Size);
        }
    }
    // those a job names first, and otherwise by name
    found.sort_by(|a, b| (!a.own.scheduled, &a.own.path).cmp(&(!b.own.scheduled, &b.own.path)));
    Ok(Left {
        found,
        room: space,
        kept,
        mounts: disks,
    })
}

impl Left {
    /// What of it was chosen. What's gone by now, or kept, needs nothing;
    /// anything else that isn't here as it was chosen has to be looked at
    /// again: a folder in the place of a file, a disk mounted over it, or
    /// something an upgrade never left behind.
    fn pick(&self, root: &Root, chosen: &[Pick]) -> Result<Vec<&Found>, Problem> {
        let mut picked: Vec<&Found> = Vec::new();
        for pick in chosen {
            let changed = || Problem::said(Code::Changed, &pick.path);
            let same = |f: &&Found| {
                f.own.path == pick.path && f.own.kind == pick.kind && f.own.target == pick.target
            };
            if let Some(f) = self.found.iter().find(same) {
                match f.own.cant {
                    None if picked.contains(&f) => {}
                    None => picked.push(f),
                    Some(Cant::Size) => return Err(Problem::said(Code::Memory, &pick.path)),
                    Some(Cant::Name) => return Err(Problem::said(Code::Files, &pick.path)),
                    Some(Cant::Disk | Cant::Many) => return Err(changed()),
                }
                continue;
            }
            let path = OsStr::new(&pick.path);
            let plain = pick.path.starts_with('/')
                && !pick
                    .path
                    .split('/')
                    .skip(1)
                    .any(|p| matches!(p, "" | "." | ".."));
            let is = std::fs::symlink_metadata(root.path(path));
            let gone = is
                .as_ref()
                .is_err_and(|e| e.kind() == io::ErrorKind::NotFound);
            let hidden = self.mounts.iter().any(|m| within(path, m));
            let other = self.found.iter().any(|f| *f.own.path == *path);
            let settled = is.is_ok_and(|is| {
                if is.is_dir() {
                    // everything that was in it is
                    pick.kind == Kind::Folder
                        && self.kept.iter().any(|k| within(k, path))
                        && !self
                            .found
                            .iter()
                            .any(|f| within(OsStr::new(&f.own.path), path))
                } else {
                    pick.kind != Kind::Folder && self.kept.iter().any(|k| k == path)
                }
            });
            if !plain || hidden || other || !(gone || settled) {
                return Err(changed());
            }
        }
        Ok(picked)
    }
}

/// The list with `picked` at its end, without the lines it has already.
fn with(was: Option<&[u8]>, picked: &[&Found]) -> Result<Vec<u8>, Problem> {
    let mut now = was.unwrap_or_default().to_vec();
    if now.last().is_some_and(|b| *b != b'\n') {
        now.push(b'\n');
    }
    for f in picked {
        let itself = (f.own.kind != Kind::Service)
            .then(|| (OsStr::new(&f.own.path), f.own.kind == Kind::Folder));
        let links = f.links.iter().map(|l| (l.as_os_str(), false));
        for (path, folder) in itself.into_iter().chain(links) {
            let line = line(path, folder)
                .ok_or_else(|| Problem::said(Code::Files, &path.to_string_lossy()))?;
            if !now.split(|b| *b == b'\n').any(|l| l == line.as_bytes()) {
                now.extend_from_slice(line.as_bytes());
                now.push(b'\n');
            }
        }
    }
    Ok(now)
}

/// What sysupgrade doesn't keep as it was asked to, of the two lists it
/// gave: something chosen or kept before that isn't on the second, or
/// something on it that nobody chose.
fn odd<'a>(
    root: &Root,
    before: &'a [OsString],
    picked: &'a [&Found],
    after: &'a [OsString],
) -> Option<&'a OsStr> {
    let set = |list: &'a [OsString]| list.iter().map(OsString::as_os_str).collect();
    let (then, now): (HashSet<&OsStr>, HashSet<&OsStr>) = (set(before), set(after));
    let chosen: HashSet<&OsStr> = picked
        .iter()
        .flat_map(|f| f.files.iter().chain(&f.links))
        .map(OsString::as_os_str)
        .collect();
    let here = |p: &OsStr| std::fs::symlink_metadata(root.path(p)).is_ok();
    let asked = chosen.union(&then).copied();
    asked
        .filter(|p| !now.contains(p) && here(p))
        .min()
        .or_else(|| {
            after
                .iter()
                .map(OsString::as_os_str)
                .find(|p| !then.contains(p) && !chosen.contains(p) && *p != LIST)
        })
}

impl<R: Runner + 'static> Upgrade<R> {
    /// What an upgrade leaves behind. One look at a time: a caller that
    /// stops waiting doesn't stop it, and the next one waits for it.
    async fn left(&self) -> Result<Left, Problem> {
        let turn = Arc::clone(&self.looking).lock_owned().await;
        let kept = self.kept(None).await?;
        let root = self.root.clone();
        let next = lock(&self.state)
            .contents
            .as_ref()
            .map(|c| Arc::clone(&c.paths));
        tokio::task::spawn_blocking(move || {
            let _turn = turn;
            let space = plan::space(plan::sizes(&root, &kept));
            look(&root, kept, space, next.as_deref())
        })
        .await
        .map_err(io::Error::other)
        .flatten()
        .map_err(|e| Problem::said(Code::Files, &e.to_string()))
    }

    /// `files`: what an upgrade that keeps the settings leaves behind.
    pub(super) async fn files(&self) -> Behind {
        // it's too late to choose, and sysupgrade has enough to do
        let left = if lock(&self.state).stage == Stage::Starting {
            Err(Problem::new(Code::Busy))
        } else {
            self.left().await
        };
        let left = match left {
            Ok(left) => left,
            Err(problem) => {
                return Behind {
                    problem: Some(problem),
                    ..Behind::default()
                };
            }
        };
        let more = left.found.len().saturating_sub(SHOWN);
        Behind {
            known: true,
            problem: None,
            files: left.found.into_iter().take(SHOWN).map(|f| f.own).collect(),
            more: u32::try_from(more).unwrap_or(u32::MAX),
            room: left.room,
        }
    }

    /// Asks sysupgrade what it would keep with the chosen files on the
    /// user's list. Nothing has changed yet, whatever it says.
    pub(super) async fn choose(&self, chosen: &[Pick]) -> Result<Option<Choice>, Problem> {
        if chosen.is_empty() {
            return Ok(None);
        }
        let mut again = true;
        loop {
            let left = self.left().await?;
            let picked = left.pick(&self.root, chosen)?;
            if picked.is_empty() {
                return Ok(None);
            }
            let sum = |sum: u64, f: &&Found| sum.saturating_add(f.own.size);
            if picked.iter().fold(0_u64, sum) > left.room.least() {
                return Err(Problem::new(Code::Memory));
            }
            let unwritten = |e: io::Error| Problem::said(Code::Files, &format!("{LIST}: {e}"));
            let was = read_list(&self.root).map_err(unwritten)?;
            let now = with(was.as_deref(), &picked)?;
            std::fs::create_dir_all(self.root.path(WORK))
                .and_then(|()| self.root.write_atomic(TRIAL, &now, 0o600))
                .map_err(unwritten)?;
            let kept = self.kept(Some(TRIAL)).await;
            self.root.remove(TRIAL);
            let kept = kept?;
            let Some(path) = odd(&self.root, &left.kept, &picked, &kept) else {
                return Ok(Some(Choice { was, now, kept }));
            };
            // a setting may have changed for the first time just then
            if !std::mem::take(&mut again) {
                return Err(Problem::said(Code::Files, &path.to_string_lossy()));
            }
        }
    }

    /// Puts the chosen files on the user's list.
    pub(super) fn keep(&self, choice: Choice) -> Result<Before, Problem> {
        let failed = |e: io::Error| Problem::said(Code::Files, &format!("{LIST}: {e}"));
        if read_list(&self.root).map_err(failed)? != choice.was {
            return Err(Problem::said(Code::Changed, LIST));
        }
        write_list(&self.root, &choice.now).map_err(failed)?;
        let Choice { was, now, .. } = choice;
        Ok(Before { was, now })
    }
}
