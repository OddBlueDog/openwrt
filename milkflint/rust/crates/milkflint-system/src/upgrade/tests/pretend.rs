//! A router to test with: small stand-ins for apk, mount, sysupgrade and
//! uclient-fetch over a folder, which do what the real ones do to the files
//! this feature reads. The real ones are tested in a VM.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use milkflint_core::lock;
use milkflint_sys::{Cmd, FakeRunner, Host, Lines, Output, RawLines, Root, Runner, SystemClock};

use super::super::files::{LIST, OTHER_LIST, TRIAL};
use super::added::fixtures::put;
use super::image::{MOUNT, SCRATCH};
use super::plan::CACHE;

/// A package in the pretend feeds.
#[derive(Debug, Clone)]
struct Listed {
    version: &'static str,
    size: usize,
    installed: u64,
    needs: &'static [&'static str],
    /// The service it has.
    service: Option<&'static str>,
}

/// Something that happens to the router.
pub(super) type Happening = fn(&Root);

#[derive(Debug, Default)]
struct World {
    feed: BTreeMap<&'static str, Listed>,
    /// Packages whose download fails, and those whose program stops for good
    /// in the middle: a power cut.
    broken: BTreeSet<&'static str>,
    hangs: BTreeSet<&'static str>,
    /// What `apk update` says; it fails when it says something.
    update: String,
    /// What's on the web, by address.
    web: BTreeMap<String, Vec<u8>>,
    /// What the router's check of an image answers.
    validation: String,
    /// `apk update` never ends within its time.
    slow: bool,
    /// What sysupgrade ends with.
    upgrade: Option<Output>,
    /// Commands that do nothing until they're let go.
    held: BTreeSet<&'static str>,
    /// Packages the feeds have lost.
    lost: BTreeMap<&'static str, Listed>,
    /// Two packages that don't install together.
    clash: Option<[&'static str; 2]>,
    /// A package whose file is gone once it has been downloaded.
    vanishes: Option<&'static str>,
    /// A package pinned at a version that isn't its newest.
    pinned: Option<&'static str>,
    /// The files the settings' archive takes.
    kept: Vec<u8>,
    /// What commands with this text in them end with instead.
    refused: Vec<(&'static str, Result<Output, io::ErrorKind>)>,
    /// What happens to the router while commands with this text in them run.
    meanwhile: Vec<(&'static str, Happening)>,
    seen: Vec<String>,
}

/// The stand-ins, over `root`.
#[derive(Debug, Clone)]
pub(super) struct Pretend {
    root: Root,
    world: Arc<Mutex<World>>,
}

pub(super) const VALID: &str =
    r#"{"tests":{"fwtool_signature":true},"valid":true,"forceable":true,"allow_backup":true}"#;
/// Whether the shell's pattern fits all of `name`.
fn fits(pattern: &str, name: &str) -> bool {
    let blank = "[[:blank:]]";
    let mut chars = name.chars();
    let Some(first) = pattern.chars().next() else {
        return name.is_empty();
    };
    let after = |n: usize| pattern.get(n..).unwrap();
    if first == '*' {
        return (0..=name.len())
            .filter_map(|i| name.get(i..))
            .any(|rest| fits(after(1), rest));
    }
    let Some(c) = chars.next() else { return false };
    let (one, used) = if pattern.starts_with(blank) {
        (c == ' ' || c == '\t', blank.len())
    } else if let Some((set, _)) = pattern
        .strip_prefix('[')
        .and_then(|p| p.split_once(']'))
        .filter(|(set, _)| !set.is_empty())
    {
        let set_has = set.replace("\\\\", "\\").contains(c);
        (set_has, set.len().saturating_add(2))
    } else if first == '\\' && pattern.contains(['*', '?', '[']) {
        let escaped = pattern.chars().nth(1).unwrap();
        (c == escaped, escaped.len_utf8().saturating_add(1))
    } else {
        (first == '?' || c == first, first.len_utf8())
    };
    one && fits(after(used), chars.as_str())
}

/// What the firmware image in the tests has.
const NEW: &[(&str, &str)] = &[
    (
        "lib/apk/db/installed",
        "P:base\nV:2\nF:usr/bin\nR:newtool\n\nP:kernel\nV:6.12.122~abc-r1\n\nP:nowincluded\nV:3\n",
    ),
    ("etc/apk/arch", "aarch64\n"),
    ("etc/apk/world", "base\nkernel\n"),
    ("etc/apk/keys/feed.pem", "key"),
    (
        "etc/apk/repositories.d/distfeeds.list",
        "https://feeds.example/base/packages.adb\nhttps://feeds.example/kmods/6.12.122/packages.adb\n/www/local/packages.adb\n",
    ),
    (
        "etc/openwrt_release",
        "DISTRIB_ID='MilkFlint'\nDISTRIB_RELEASE='1.0.0b10'\nDISTRIB_REVISION='r33600-feedbeef00'\n",
    ),
    (
        "etc/init.d/milkflint-upgrade",
        "#!/bin/sh /etc/rc.common\nSTART=99\nPARCEL=1\n",
    ),
    (
        "etc/uci-defaults/91-milkflint-apk-pins",
        "#!/bin/sh\norigins='\n'\nnames='\nbase\n'\n",
    ),
];

impl Pretend {
    /// A router on MilkFlint 1.0.0b9 with these packages added: `app`
    /// (needs `applib`), `stopped` (its service `off` turned off), `gone`
    /// (in no feed), `nowincluded` (part of the new firmware), `kmod-usb-old`
    /// (a driver the new kernel has no build of) and `tagged@local`.
    pub(super) fn new() -> (tempfile::TempDir, Self) {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let file = |path: &str, text: &str| put(&root, path, text).unwrap();
        let shipped = "P:base\nV:1\n\nP:kernel\nV:6.12.121~abc-r1\n";
        file("/rom/lib/apk/db/installed", shipped);
        file(
            "/lib/apk/db/installed",
            &format!(
                "{shipped}\nP:app\nV:1\n\nP:applib\nV:1\n\nP:stopped\nV:1\nF:etc/init.d\nR:off\n\nP:gone\nV:1\n\nP:nowincluded\nV:2\n\nP:kmod-usb-old\nV:1\n\nP:tagged\nV:1\n"
            ),
        );
        file("/lib/apk/packages/stopped.list", "/etc/init.d/off\n");
        file("/etc/init.d/off", "START=80\n");
        file(
            "/etc/apk/world",
            "base\nkernel\napp\nstopped\ngone\nnowincluded\nkmod-usb-old\ntagged@local\n",
        );
        file(
            "/etc/openwrt_release",
            "DISTRIB_ID='MilkFlint'\nDISTRIB_RELEASE='1.0.0b9'\nDISTRIB_REVISION='r33513-2781973f34'\n",
        );
        file("/tmp/sysinfo/board_name", "glinet,gl-mt6000\n");
        file("/etc/config/app", "config app 'mine'\n");
        file(
            "/proc/meminfo",
            "MemTotal: 1000000 kB\nMemAvailable: 800000 kB\n",
        );
        file("/overlay/x", "");
        file("/proc/mounts", "");
        file("/etc/rc.d/S99milkflint-upgrade", "");
        let listed = |version, size, needs, service| Listed {
            version,
            size,
            installed: 3000,
            needs,
            service,
        };
        let world = World {
            feed: BTreeMap::from([
                ("app", listed("2", 1000, &["applib"], None)),
                ("applib", listed("2", 500, &[], None)),
                ("stopped", listed("2", 200, &["applib"], Some("off"))),
                ("tagged", listed("9", 100, &[], None)),
            ]),
            validation: VALID.to_owned(),
            kept: b"/etc/config/app\n".to_vec(),
            ..World::default()
        };
        let world = Arc::new(Mutex::new(world));
        (dir, Self { root, world })
    }

    pub(super) const fn root(&self) -> &Root {
        &self.root
    }

    pub(super) fn host(&self) -> Host<Self> {
        Host::new(self.root.clone(), self.clone(), SystemClock)
    }

    /// An uploaded image: a sysupgrade tar with a squashfs's first bytes.
    pub(super) fn upload(&self) {
        self.upload_file(&image());
    }

    pub(super) fn upload_file(&self, bytes: &[u8]) {
        fs::create_dir_all(self.root.path("/tmp")).unwrap();
        fs::write(self.root.path(super::UPLOAD), bytes).unwrap();
    }

    /// Whether commands that start with `prefix` wait.
    pub(super) fn hold_up(&self, prefix: &'static str, held: bool) {
        let mut world = lock(&self.world);
        if held {
            let _ = world.held.insert(prefix);
        } else {
            let _ = world.held.remove(prefix);
        }
    }

    /// The feeds get a package they lacked, or lost.
    pub(super) fn feed_gets(&self, name: &'static str, needs: &'static [&'static str]) {
        let mut world = lock(&self.world);
        let listed = world.lost.remove(name).unwrap_or(Listed {
            version: "3",
            size: 100,
            installed: 300,
            needs,
            service: None,
        });
        let _ = world.feed.insert(name, listed);
    }

    pub(super) fn feed_loses(&self, name: &'static str) {
        let mut world = lock(&self.world);
        let listed = world.feed.remove(name).unwrap();
        let _ = world.lost.insert(name, listed);
    }

    pub(super) fn clash(&self, names: [&'static str; 2]) {
        lock(&self.world).clash = Some(names);
    }

    pub(super) fn vanishes(&self, name: &'static str) {
        lock(&self.world).vanishes = Some(name);
    }

    pub(super) fn pin(&self, name: &'static str) {
        lock(&self.world).pinned = Some(name);
    }

    pub(super) fn keeps(&self, files: &[u8]) {
        files.clone_into(&mut lock(&self.world).kept);
    }

    pub(super) fn slow_feeds(&self) {
        lock(&self.world).slow = true;
    }

    pub(super) fn break_download(&self, name: &'static str, broken: bool) {
        let mut world = lock(&self.world);
        if broken {
            let _ = world.broken.insert(name);
        } else {
            let _ = world.broken.remove(name);
        }
    }

    pub(super) fn hang(&self, name: &'static str, hangs: bool) {
        let mut world = lock(&self.world);
        if hangs {
            let _ = world.hangs.insert(name);
        } else {
            let _ = world.hangs.remove(name);
        }
    }

    pub(super) fn update_says(&self, text: &str) {
        text.clone_into(&mut lock(&self.world).update);
    }

    pub(super) fn validation(&self, text: &str) {
        text.clone_into(&mut lock(&self.world).validation);
    }

    /// Commands with `text` in them end like this from now on.
    pub(super) fn refuse(&self, text: &'static str, end: Result<Output, io::ErrorKind>) {
        lock(&self.world).refused.push((text, end));
    }

    /// They all end as they should again.
    pub(super) fn relent(&self) {
        lock(&self.world).refused.clear();
    }

    /// `what` happens to the router while a command with `text` in it runs.
    pub(super) fn meanwhile(&self, text: &'static str, what: Happening) {
        lock(&self.world).meanwhile.push((text, what));
    }

    pub(super) fn upgrade_ends(&self, output: Output) {
        lock(&self.world).upgrade = Some(output);
    }

    /// What `url` answers.
    pub(super) fn published(&self, url: &str) -> String {
        String::from_utf8(lock(&self.world).web[url].clone()).unwrap()
    }

    pub(super) fn publish(&self, url: &str, body: &[u8]) {
        drop(
            lock(&self.world)
                .web
                .insert(url.to_owned(), body.to_owned()),
        );
    }

    /// The commands run so far, those starting with `prefix`.
    pub(super) fn seen(&self, prefix: &str) -> Vec<String> {
        lock(&self.world)
            .seen
            .iter()
            .filter(|c| c.starts_with(prefix))
            .cloned()
            .collect()
    }

    /// The router after the upgrade: the new firmware, with what the
    /// archive had.
    pub(super) fn flashed(&self) {
        let parcel = self.root.path(super::carry::CARRY);
        let to = self.root.path(super::carry::CARRIED);
        fs::remove_dir_all(&to).unwrap_or(());
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        if parcel.join(super::carry::MANIFEST).exists() {
            fs::rename(&parcel, &to).unwrap();
        } else {
            fs::create_dir_all(&to).unwrap();
        }
        fs::remove_dir_all(self.root.path("/tmp")).unwrap();
        fs::remove_dir_all(self.root.path("/etc/init.d")).unwrap();
        fs::remove_file(self.root.path(super::install::RECORD)).unwrap_or(());
        put(&self.root, "/proc/mounts", "").unwrap();
        for (path, text) in NEW {
            put(&self.root, &format!("/{path}"), text).unwrap();
            put(&self.root, &format!("/rom/{path}"), text).unwrap();
        }
    }

    pub(super) fn installed(&self) -> Vec<String> {
        super::added::installed(&self.root)
            .unwrap()
            .into_keys()
            .collect()
    }

    fn cached(name: &str, listed: &Listed) -> String {
        format!("{name}-{}.0a1b2c3d.apk", listed.version)
    }

    fn body(name: &str, listed: &Listed) -> Vec<u8> {
        name.bytes().cycle().take(listed.size).collect()
    }

    /// `name` and all it needs that `has` lacks.
    fn solve(
        world: &World,
        has: &BTreeSet<String>,
        name: &str,
        out: &mut Vec<String>,
    ) -> Result<(), String> {
        if has.contains(name) || out.iter().any(|n| n == name) {
            return Ok(());
        }
        let Some(listed) = world.feed.get(name) else {
            return Err(format!(
                "ERROR: unable to select packages:\n  {name} (no such package):\n    required by: world[{name}]\n"
            ));
        };
        out.push(name.to_owned());
        for need in listed.needs {
            Self::solve(world, has, need, out)?;
        }
        Ok(())
    }

    fn apk(&self, world: &World, line: &str) -> Output {
        let words: Vec<&str> = line.split(' ').collect();
        let scratch = line.contains(&format!("--root {SCRATCH}"));
        let base = if scratch { SCRATCH } else { "" };
        let at = |path: &str| self.root.path(format!("{base}{path}"));
        let database = fs::read_to_string(at("/lib/apk/db/installed")).unwrap_or_default();
        let has: BTreeSet<String> = super::added::parse_database(&database)
            .into_keys()
            .collect();
        let verb = |v: &str| words.iter().position(|w| *w == v);
        let index = self.root.path(format!("{CACHE}/APKINDEX.01020304.tar.gz"));
        if verb("fetch").is_some() && !index.exists() {
            // it reads no feed by itself
            return Output {
                stdout: b"ERROR: Not continuing due to stale/unavailable repositories.".to_vec(),
                ..Output::failed(1, "")
            };
        }
        if verb("update").is_some() {
            if scratch {
                fs::write(index, "signed index").unwrap();
            }
            if world.slow {
                return Output {
                    stdout: b"WARNING: updating and opening https://feeds.example/base/packages.adb: timed out\n".to_vec(),
                    timed_out: true,
                    ..Output::failed(1, "")
                };
            }
            return if world.update.is_empty() {
                Output::ok("OK\n")
            } else {
                Output {
                    stdout: world.update.clone().into_bytes(),
                    ..Output::failed(1, "")
                }
            };
        }
        let mut wanted = Vec::new();
        if verb("query").is_some() {
            return match Self::solve(world, &has, words.last().unwrap(), &mut wanted) {
                Err(said) => Output {
                    stdout: b"[ ]".to_vec(),
                    stderr: said.into_bytes(),
                    ..Output::ok("")
                },
                Ok(()) => {
                    let mut list: Vec<serde_json::Value> = wanted
                        .iter()
                        .map(|n| {
                            let p = world.feed.get(n.as_str()).unwrap();
                            serde_json::json!({ "name": n, "version": p.version,
                                "file-size": p.size, "installed-size": p.installed })
                        })
                        .collect();
                    list.push(serde_json::json!({ "name": "base", "version": "2",
                        "file-size": 7, "installed-size": 9, "status": ["installed"] }));
                    Output::ok(serde_json::to_vec(&list).unwrap())
                }
            };
        }
        if let Some(i) = verb("fetch") {
            // --output DIR --pkgname-spec SPEC names…
            let mut said = String::new();
            for name in words.get(i.saturating_add(5)..).unwrap() {
                let listed = world.feed.get(name).unwrap();
                if world.broken.contains(name) {
                    said = format!("ERROR: {name}-{}: network error\n", listed.version);
                } else if world.pinned == Some(name) {
                    let newest = format!("{CACHE}/{name}-99.0a1b2c3d.apk");
                    put(&self.root, &newest, "the newest").unwrap();
                } else {
                    let to = self.root.path(CACHE).join(Self::cached(name, listed));
                    fs::write(to, Self::body(name, listed)).unwrap();
                }
            }
            return if said.is_empty() {
                Output::ok("OK\n")
            } else {
                Output {
                    stdout: said.into_bytes(),
                    ..Output::failed(1, "")
                }
            };
        }
        if line.contains(" cache download --add-dependencies ") {
            let name = words.last().unwrap();
            let listed = world.feed.get(name).unwrap();
            let to = self.root.path(CACHE).join(Self::cached(name, listed));
            fs::write(to, Self::body(name, listed)).unwrap();
            return Output::ok("OK\n");
        }
        if verb("del").is_some() {
            let name = words.last().unwrap();
            let path = at("/etc/apk/world");
            let kept: Vec<String> = fs::read_to_string(&path)
                .unwrap()
                .lines()
                .filter(|l| l != name)
                .map(str::to_owned)
                .collect();
            fs::write(path, kept.join("\n")).unwrap();
            return Output::ok("");
        }
        let Some(i) = verb("add") else {
            return Output::failed(1, "no such command");
        };
        let names: Vec<&str> = words
            .get(i.saturating_add(1)..)
            .unwrap()
            .iter()
            .filter(|w| !w.starts_with("--"))
            .copied()
            .collect();
        for name in &names {
            if let Err(said) = Self::solve(world, &has, name, &mut wanted) {
                return Output {
                    stdout: said.into_bytes(),
                    ..Output::failed(1, "")
                };
            }
        }
        if world
            .clash
            .is_some_and(|two| two.iter().all(|n| names.contains(n)))
        {
            return Output {
                stdout: b"ERROR: unable to select packages:\n  conflicts\n".to_vec(),
                ..Output::failed(1, "")
            };
        }
        if line.contains("--simulate") {
            if let Some(file) = world.vanishes.and_then(|n| cache_file(&self.root, n)) {
                fs::remove_file(file).unwrap();
            }
            return Output::ok("OK\n");
        }
        // as apk does: asked for first, kept even when it fails
        let asked = at("/etc/apk/world");
        let mut entries = fs::read_to_string(&asked).unwrap();
        for name in &names {
            if !entries.lines().any(|l| l == *name) {
                entries = format!("{}\n{name}\n", entries.trim_end());
            }
        }
        fs::write(asked, entries).unwrap();
        if let Some(i) = verb("--cache-dir") {
            let cache = self.root.path(words.get(i.saturating_add(1)).unwrap());
            for name in &wanted {
                let listed = world.feed.get(name.as_str()).unwrap();
                let file = fs::read(cache.join(Self::cached(name, listed)));
                if !file.is_ok_and(|b| b == Self::body(name, listed)) {
                    return Output {
                        stdout: format!("ERROR: {name}-{}: file integrity error\n", listed.version)
                            .into_bytes(),
                        ..Output::failed(1, "")
                    };
                }
            }
        }
        let mut database = database;
        for name in &wanted {
            let listed = world.feed.get(name.as_str()).unwrap();
            database = format!(
                "{}\n\nP:{name}\nV:{}\n",
                database.trim_end(),
                listed.version
            );
            if let Some(service) = listed.service {
                database = format!("{database}F:etc/init.d\nR:{service}\n");
                self.set_up(service);
            }
        }
        fs::write(at("/lib/apk/db/installed"), database).unwrap();
        Output::ok("OK\n")
    }

    /// A package's own setup: its script in place (beside what isn't
    /// its), turned on and started by whatever is in place.
    fn set_up(&self, service: &str) {
        let script = self.root.path(format!("/etc/init.d/{service}"));
        let theirs = "START=80\n# new\n";
        if fs::symlink_metadata(&script).is_ok() {
            fs::write(
                self.root.path(format!("/etc/init.d/{service}.apk-new")),
                theirs,
            )
            .unwrap();
        } else {
            fs::write(&script, theirs).unwrap();
        }
        if fs::symlink_metadata(&script).is_ok_and(|m| m.is_file()) {
            put(&self.root, &format!("/etc/rc.d/S80{service}"), "").unwrap();
            put(&self.root, &format!("/started/{service}"), "").unwrap();
        }
    }

    /// The files `list` names, as sysupgrade finds them: the shell splits
    /// the lines at spaces and tabs, fits each word as a pattern to what's
    /// there (one that fits nothing is a name itself), and `find` takes every
    /// file and link under each. A name with a line's end in it is two lines.
    fn on_the_list(&self, list: &str) -> String {
        let text = self.root.read_bytes(list).unwrap().unwrap_or_default();
        let text = String::from_utf8(text).unwrap();
        let mut files = BTreeSet::new();
        for word in text
            .lines()
            .filter(|l| !l.starts_with('#'))
            .flat_map(|l| l.split([' ', '\t']))
            .filter(|w| !w.is_empty())
        {
            let folder = word.ends_with('/');
            let mut found = vec![String::new()];
            for part in word.split('/').filter(|p| !p.is_empty()) {
                found = found
                    .iter()
                    .flat_map(|dir| {
                        let names = self.root.list(format!("/{dir}"));
                        names
                            .into_iter()
                            .filter(|n| fits(part, n))
                            .map(move |n| format!("{dir}/{n}"))
                    })
                    .collect();
            }
            if found.is_empty() {
                found.push(word.trim_end_matches('/').to_owned());
            }
            let is_dir = |p: &String| self.root.path(p).is_dir();
            found.retain(|p| !folder || is_dir(p));
            while let Some(path) = found.pop() {
                let Ok(is) = fs::symlink_metadata(self.root.path(&path)) else {
                    continue;
                };
                if is.is_dir() {
                    let names = self.root.list(&path);
                    found.extend(names.iter().map(|n| format!("{path}/{n}")));
                } else {
                    let _ = files.insert(path);
                }
            }
        }
        files.iter().flat_map(|f| [f, "\n"]).collect()
    }

    /// `other_list`: sysupgrade was told to read the one with the chosen
    /// files on it.
    fn answer(&self, line: &str, other_list: bool) -> Output {
        let world = lock(&self.world);
        // the mounts now, without `path`'s, and with one there if it's new
        let mounts = |path: &str, new: bool| {
            let before = self.root.read_or_empty("/proc/mounts");
            let line = format!("x {path} x ro 0 0");
            let mut lines: Vec<&str> = before
                .lines()
                .filter(|l| l.split(' ').nth(1) != Some(path))
                .collect();
            if new {
                lines.push(&line);
            }
            put(&self.root, "/proc/mounts", &lines.join("\n")).unwrap();
        };
        let program = line.split(' ').next().unwrap_or_default();
        match program {
            "/usr/bin/apk" => self.apk(&world, line),
            "/bin/mount" if line.contains("--bind") => {
                mounts(super::carry::CARRIED, true);
                Output::ok("")
            }
            "/bin/mount" => {
                for (path, text) in NEW {
                    put(&self.root, &format!("{MOUNT}/{path}"), text).unwrap();
                }
                mounts(MOUNT, true);
                Output::ok("")
            }
            "/bin/umount" => {
                if line.ends_with(MOUNT) {
                    fs::remove_dir_all(self.root.path(MOUNT)).unwrap_or(());
                }
                mounts(line.rsplit(' ').next().unwrap(), false);
                Output::ok("")
            }
            "/usr/libexec/validate_firmware_image" => Output::ok(world.validation.clone()),
            "/sbin/sysupgrade" if line.ends_with(" -l") => {
                let list = if other_list { TRIAL } else { LIST };
                let own = self.on_the_list(list);
                Output::ok([world.kept.as_slice(), own.as_bytes()].concat())
            }
            "/sbin/sysupgrade" if line.contains("--test") => Output::ok("Image OK\n"),
            "/sbin/sysupgrade" => {
                if let Some(output) = &world.upgrade {
                    return output.clone();
                }
                put(&self.root, super::ARCHIVE, "the settings").unwrap();
                Output::ok("Commencing upgrade\n")
            }
            "/etc/init.d/milkflint-upgrade" => {
                put(&self.root, "/etc/rc.d/S99milkflint-upgrade", "").unwrap();
                Output::ok("")
            }
            "/bin/uclient-fetch" => {
                let words: Vec<&str> = line.split(' ').collect();
                let (to, url) = (words.get(4).unwrap(), words.get(5).unwrap());
                match world.web.get(*url) {
                    None => Output::failed(4, "Failed to allocate uclient context\n"),
                    Some(body) if *to == "-" => Output::ok(body.clone()),
                    Some(body) => {
                        fs::write(self.root.path(to), body).unwrap();
                        Output::ok("")
                    }
                }
            }
            // a pretend signature is the text itself, after the key's name
            "/usr/bin/usign" => {
                let words: Vec<&str> = line.split(' ').collect();
                let (text, sig) = (words.get(4).unwrap(), words.get(6).unwrap());
                let signed = format!("milkflint {}", self.root.read_or_empty(text));
                if self.root.read_or_empty(sig) == signed {
                    Output::ok("")
                } else {
                    Output::failed(1, "")
                }
            }
            _ => Output::failed(127, format!("not here: {line}\n")),
        }
    }
}

impl Runner for Pretend {
    async fn run(&self, cmd: Cmd) -> io::Result<Output> {
        let line = cmd.display();
        let env = format!("{cmd:?}");
        // told that there's a parcel to take, or to read another list
        let with = |name: &str, says| if env.contains(name) { says } else { "" };
        let trial = with(OTHER_LIST, " +trial");
        let whole = format!("{line}{}{trial}", with(super::carry::TAKE, " +packages"));
        let hangs = {
            let mut world = lock(&self.world);
            world.seen.push(whole.clone());
            let step = line.contains(" fetch ") || line.contains(" add ");
            step && !line.contains("--simulate")
                && line
                    .split(' ')
                    .any(|word| world.hangs.iter().any(|h| *h == word))
        };
        while lock(&self.world).held.iter().any(|h| whole.starts_with(h)) {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        if hangs {
            // it had begun: apk notes the request first
            if line.contains(" add ") {
                let path = self.root.path("/etc/apk/world");
                let name = line.rsplit(' ').next().unwrap_or_default();
                let entries = fs::read_to_string(&path)?;
                fs::write(path, format!("{}\n{name}\n", entries.trim_end()))?;
            }
            std::future::pending::<()>().await;
        }
        let (refused, happens) = {
            let world = lock(&self.world);
            let refused = world.refused.iter().find(|(text, _)| whole.contains(text));
            let happens = world
                .meanwhile
                .iter()
                .find(|(text, _)| whole.contains(text));
            (refused.cloned(), happens.copied())
        };
        let end = refused.map_or_else(
            || Ok(self.answer(&line, !trial.is_empty())),
            |(_, end)| end.map_err(io::Error::from),
        );
        if let Some((_, what)) = happens {
            what(&self.root);
        }
        end
    }

    fn lines(&self, cmd: Cmd) -> io::Result<Lines> {
        FakeRunner::new().lines(cmd)
    }

    fn raw_lines(&self, cmd: Cmd) -> io::Result<RawLines> {
        FakeRunner::new().raw_lines(cmd)
    }

    fn start(&self, cmd: Cmd) -> io::Result<()> {
        FakeRunner::new().start(cmd)
    }
}

/// A tar member's header and its content, filled up to whole sectors.
pub(in crate::upgrade) fn member(name: &str, content: &[u8]) -> Vec<u8> {
    let mut header = vec![0_u8; 512];
    let mut field = |at: usize, text: &str| {
        header
            .get_mut(at..at.saturating_add(text.len()))
            .unwrap()
            .copy_from_slice(text.as_bytes());
    };
    field(0, name);
    field(124, &format!("{:011o}", content.len()));
    field(257, "ustar");
    header.extend_from_slice(content);
    header.resize(header.len().next_multiple_of(512), 0);
    header
}

/// The Flint 2's image, with no more of a squashfs than its first bytes.
pub(in crate::upgrade) fn image() -> Vec<u8> {
    [
        member("sysupgrade-glinet_gl-mt6000/", b""),
        member("sysupgrade-glinet_gl-mt6000/CONTROL", b"BOARD=x\n"),
        member("sysupgrade-glinet_gl-mt6000/kernel", &[7; 700]),
        member("sysupgrade-glinet_gl-mt6000/root", b"hsqs and so on"),
    ]
    .concat()
}

/// A file of a parcel or of the cache.
pub(super) fn cache_file(root: &Root, start: &str) -> Option<PathBuf> {
    [CACHE.to_owned(), format!("{}/cache", super::carry::CARRIED)]
        .iter()
        .find_map(|dir| {
            root.list(dir)
                .into_iter()
                .find(|n| n.starts_with(start))
                .map(|n| root.path(dir).join(n))
        })
}
