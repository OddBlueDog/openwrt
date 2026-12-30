//! What the user added to the firmware: the packages apk was asked for that
//! the firmware didn't come with, and the services turned off.

use std::collections::{BTreeMap, BTreeSet};
use std::io;

use milkflint_sys::{Root, pkgdb::APK_INSTALLED};

use super::install::held;
use super::wire::Ask;

pub(super) const WORLD: &str = "/etc/apk/world";
/// The list LuCI's upgrade (`sysupgrade -k`) leaves: every package with
/// files on the overlay, dependencies too.
const LUCI: &str = "/etc/backup/installed_packages.txt";

/// A package name as apk has them, and never an option or a file's name.
pub(super) fn valid_name(name: &str) -> bool {
    name.len() <= 128
        && name
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+_.-".contains(&b))
        && !std::path::Path::new(name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("apk"))
}

/// A service's name: a file in `/etc/init.d`, never a path or an option.
pub(super) fn valid_service(name: &str) -> bool {
    name.len() <= 64
        && name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+_.-".contains(&b))
}

/// An installed package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Installed {
    pub(super) version: String,
    pub(super) origin: String,
}

/// apk's database of installed packages, by name.
pub(super) fn parse_database(text: &str) -> BTreeMap<String, Installed> {
    text.split("\n\n")
        .filter_map(|block| {
            let field = |tag| block.lines().find_map(|s| s.strip_prefix(tag));
            Some((
                field("P:")?.to_owned(),
                Installed {
                    version: field("V:")?.to_owned(),
                    origin: field("o:").unwrap_or_default().to_owned(),
                },
            ))
        })
        .collect()
}

/// The database at `path`; one without a package in it is an error.
pub(super) fn database(root: &Root, path: &str) -> io::Result<BTreeMap<String, Installed>> {
    let db = parse_database(&root.read_lossy(path).unwrap_or_default());
    if db.is_empty() {
        return Err(io::Error::other("no apk database"));
    }
    Ok(db)
}

/// The packages installed now.
pub(super) fn installed(root: &Root) -> io::Result<BTreeMap<String, Installed>> {
    database(root, APK_INSTALLED)
}

/// The packages the running firmware came with.
pub(super) fn shipped(root: &Root) -> io::Result<BTreeMap<String, Installed>> {
    database(root, "/rom/lib/apk/db/installed")
}

/// The package a line of apk's world asks for.
pub(super) fn world_name(entry: &str) -> &str {
    entry
        .split(['@', '=', '<', '>', '~'])
        .next()
        .unwrap_or_default()
}

/// What asking for it by name alone would change.
fn ask(entry: &str) -> Option<Ask> {
    if entry.contains("><") {
        Some(Ask::File)
    } else if entry.contains('@') {
        Some(Ask::Feed)
    } else if entry.contains(['=', '<', '>', '~']) {
        Some(Ask::Version)
    } else {
        None
    }
}

/// The services' scripts the installed packages have, in apk's database
/// (`R:` under `F:etc/init.d`).
fn service_scripts(database: &str) -> BTreeSet<&str> {
    let mut there = false;
    let mut names = BTreeSet::new();
    for line in database.lines() {
        if let Some(dir) = line.strip_prefix("F:") {
            there = dir == "etc/init.d";
        } else if let Some(name) = line.strip_prefix("R:").filter(|_| there) {
            let _ = names.insert(name);
        }
    }
    names
}

/// [`service_scripts`] of the packages installed now.
pub(super) fn owned_scripts(root: &Root) -> BTreeSet<String> {
    let database = root.read_lossy(APK_INSTALLED).unwrap_or_default();
    let names = service_scripts(&database);
    names.into_iter().map(str::to_owned).collect()
}

/// The services turned off: they'd start with the router (`START=`) but
/// have no link in `/etc/rc.d`. One whose stand-in is still in its place
/// ([`held`]) is off too. Only those of packages that didn't come with the
/// firmware: sysupgrade keeps the firmware's off itself, and a script of the
/// user's own is theirs to keep.
pub(super) fn services_off(root: &Root) -> BTreeSet<String> {
    let links = root.list("/etc/rc.d");
    owned_scripts(root)
        .iter()
        .map(String::as_str)
        .filter(|name| valid_service(name) && !root.exists(format!("/rom/etc/init.d/{name}")))
        .filter(|name| {
            let script = format!("/etc/init.d/{name}");
            held(&root.path(&script))
                || root
                    .read_or_empty(script)
                    .lines()
                    .any(|l| l.starts_with("START="))
        })
        .filter(|name| {
            !links
                .iter()
                .any(|link| link.starts_with('S') && link.get(3..) == Some(*name))
        })
        .map(str::to_owned)
        .collect()
}

/// A package the user added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Added {
    pub(super) name: String,
    /// None: it isn't installed, an earlier upgrade couldn't bring it.
    pub(super) version: Option<String>,
    pub(super) ask: Option<Ask>,
    pub(super) service_off: bool,
}

/// The installed packages apk was asked for by name that didn't come with
/// the firmware, not even as an earlier version; not their dependencies.
pub(super) fn additions(root: &Root) -> io::Result<Vec<Added>> {
    let here = installed(root)?;
    let shipped = shipped(root)?;
    let world = root
        .read(WORLD)?
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| io::Error::other("missing apk world"))?;
    let off = services_off(root);
    let mut added = BTreeMap::new();
    for entry in world.split_ascii_whitespace() {
        let name = world_name(entry);
        let Some(package) = here.get(name) else {
            continue;
        };
        if !valid_name(name) || shipped.contains_key(name) {
            continue;
        }
        let service_off = root
            .read_or_empty(format!("/lib/apk/packages/{name}.list"))
            .lines()
            .filter_map(|p| p.strip_prefix("/etc/init.d/"))
            .any(|service| off.contains(service));
        drop(added.insert(
            name.to_owned(),
            Added {
                name: name.to_owned(),
                version: Some(package.version.clone()),
                ask: ask(entry),
                service_off,
            },
        ));
    }
    Ok(added.into_values().collect())
}

/// The names on LuCI's list that aren't the firmware's.
pub(super) fn luci_list(root: &Root) -> Vec<String> {
    root.read_or_empty(LUCI)
        .lines()
        .filter_map(|l| l.strip_suffix("\toverlay"))
        .filter(|name| valid_name(name))
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
pub(super) mod fixtures {
    use std::fs;
    use std::io;

    use milkflint_sys::Root;

    pub(in crate::upgrade) fn put(root: &Root, file: &str, text: &str) -> io::Result<()> {
        let path = root.path(file);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(path, text)
    }

    /// A router with a few packages added in every way there is.
    pub(in crate::upgrade) fn router() -> io::Result<(tempfile::TempDir, Root)> {
        let dir = tempfile::tempdir()?;
        let root = Root::at(dir.path());
        put(
            &root,
            "/rom/lib/apk/db/installed",
            "P:base\nV:1\n\nP:pinned\nV:1",
        )?;
        put(
            &root,
            "/lib/apk/db/installed",
            "P:base\nV:1\nF:etc/init.d\nR:shipped-off\n\nP:pinned\nV:2\n\nP:libdep\nV:1\n\nP:app\nV:2\nF:etc/init.d\nR:active\nR:helper\nF:etc/config\nR:notaservice\n\nV:1\nP:kmod-usb-test\n\nP:custom\nV:1\n\nP:local\nV:1\n\nP:special\nV:1\n\nP:stopped\nV:1\nF:etc/init.d\nR:off\nZ:x",
        )?;
        put(
            &root,
            "/etc/apk/world",
            "base\npinned=2\napp\napp\nkmod-usb-test\ncustom@local\nlocal><abc\nspecial=1\nstopped\n!libdep\nmissing\n",
        )?;
        put(&root, "/lib/apk/packages/app.list", "/etc/init.d/active\n")?;
        put(
            &root,
            "/etc/init.d/active",
            "#!/bin/sh /etc/rc.common\nSTART=99\n",
        )?;
        put(&root, "/etc/rc.d/S99active", "")?;
        put(
            &root,
            "/lib/apk/packages/stopped.list",
            "/etc/init.d/off\n/usr/bin/x\n",
        )?;
        put(
            &root,
            "/etc/init.d/off",
            "#!/bin/sh /etc/rc.common\nSTART=80\n",
        )?;
        put(
            &root,
            "/etc/init.d/helper",
            "#!/bin/sh /etc/rc.common\nstart() { :; }\n",
        )?;
        put(&root, "/etc/init.d/notaservice", "START=20\n")?;
        put(&root, "/etc/init.d/users-own", "START=20\n")?;
        put(&root, "/etc/init.d/shipped-off", "START=20\n")?;
        put(&root, "/rom/etc/init.d/shipped-off", "START=20\n")?;
        Ok((dir, root))
    }
}

#[cfg(test)]
#[allow(clippy::panic_in_result_fn, reason = "tests")]
mod tests {
    use super::fixtures::{put, router};
    use super::*;

    #[test]
    fn names_never_become_options_paths_or_files() {
        for good in ["tcpdump", "libstdc++6", "kmod-usb-net", "7zip", "a.b_c"] {
            assert!(valid_name(good), "{good}");
        }
        for bad in [
            "", "--force", "-a", "../x", "a/b", "x.apk", "X.APK", "a b", "a\n", "é", "a;b", "$(x)",
        ] {
            assert!(!valid_name(bad), "{bad:?}");
            assert!(!valid_service(bad) || bad.contains('.'), "{bad:?}");
        }
        assert!(!valid_name(&"a".repeat(129)));
        assert!(!valid_service(&"a".repeat(65)));
    }

    #[test]
    fn only_what_the_user_asked_for_and_the_firmware_lacks() -> io::Result<()> {
        let (_dir, root) = router()?;
        let list: Vec<_> = additions(&root)?
            .into_iter()
            .map(|a| (a.name, a.version, a.ask, a.service_off))
            .collect();
        let row = |name: &str, version: &str, ask, off| {
            (name.to_owned(), Some(version.to_owned()), ask, off)
        };
        assert_eq!(
            list,
            [
                row("app", "2", None, false),
                row("custom", "1", Some(Ask::Feed), false),
                row("kmod-usb-test", "1", None, false),
                row("local", "1", Some(Ask::File), false),
                row("special", "1", Some(Ask::Version), false),
                row("stopped", "1", None, true),
            ]
        );
        Ok(())
    }

    #[test]
    fn a_missing_database_is_never_nothing_added() -> io::Result<()> {
        for gone in [
            "/rom/lib/apk/db/installed",
            "/lib/apk/db/installed",
            "/etc/apk/world",
        ] {
            let (_dir, root) = router()?;
            put(&root, gone, "")?;
            assert!(additions(&root).is_err(), "{gone}");
        }
        Ok(())
    }

    #[test]
    fn services_off_are_only_the_added_ones_that_would_start() -> io::Result<()> {
        let (_dir, root) = router()?;
        assert_eq!(services_off(&root), BTreeSet::from(["off".to_owned()]));
        // nor does a stand-in left in its place turn it on
        std::fs::remove_file(root.path("/etc/init.d/off"))?;
        std::os::unix::fs::symlink(
            super::super::install::STAND_IN,
            root.path("/etc/init.d/off"),
        )?;
        assert_eq!(services_off(&root), BTreeSet::from(["off".to_owned()]));
        Ok(())
    }

    #[test]
    fn lucis_list_gives_overlay_packages_only() -> io::Result<()> {
        let (_dir, root) = router()?;
        assert_eq!(luci_list(&root), Vec::<String>::new());
        put(
            &root,
            LUCI,
            "base\trom\nold\tunknown\napp\toverlay\nusb+dev.1\toverlay\n--force\toverlay\nx.apk\toverlay\n../test\toverlay\n",
        )?;
        assert_eq!(luci_list(&root), ["app", "usb+dev.1"]);
        Ok(())
    }
}
