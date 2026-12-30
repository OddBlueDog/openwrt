//! What's kept after a restart: on the router's storage (its eMMC flash)
//! or only in RAM, where a restart clears it.
//!
//! The Logs page decides, in `milkflint.logs`: `persist` (the logs, the
//! radar log among them: [`radar_log`]), `persist_netquality` (Network Quality's day
//! files) and `persist_seen` (when each device was first and last seen).
//! Data usage follows nlbwmon's own `database_directory` ([`on_storage`]).
//! Each is off unless `'1'`: in RAM, so a router left as it came writes
//! nothing to its flash but the settings saved. A router upgraded from
//! before `persist_netquality` and `persist_seen` keeps those two on its
//! storage, as it always had them: the logs feature's uci-defaults write
//! `'1'` then, and a `logs` section without them (a backup from then,
//! restored) counts as on ([`chosen_since`]); a new install's defaults
//! write `'0'`.
//!
//! Turning one on or off moves what's there to the other place
//! ([`move_files`]), so nothing is lost by the switch itself. While the
//! settings can't be read, each stays where it is.

use std::io;

use crate::Root;
use crate::uci::{Package, Uci};

/// The radar log, kept after a restart with the other logs (the "wifi"
/// feature's radar-log writes it; the Logs page and Networks & radios read
/// it).
pub const RADAR_LOG: &str = "/root/milkflint-wifi/radar.log";
/// The radar log in RAM (the default).
pub const RADAR_LOG_RAM: &str = "/tmp/milkflint-wifi/radar.log";

/// Where the radar log is: on the router's storage while the logs are kept
/// after a restart (`persist`), else in RAM; where it is now while the
/// settings can't be read.
pub fn radar_log(root: &Root) -> &'static str {
    let on = |milkflint: Option<&Package>| {
        let logs = milkflint.and_then(|p| p.section("logs"));
        logs.and_then(|s| s.get_str("persist")) == Some("1")
    };
    if on_or_there(root, on, || root.exists(RADAR_LOG)) {
        RADAR_LOG
    } else {
        RADAR_LOG_RAM
    }
}

/// Whether the router's `milkflint` has a switch `on`. Settings that can't
/// be read don't say that it's off, which would move what is on the storage
/// to RAM, and a restart would lose it: `there`, whether it's on the storage
/// now, decides then.
fn on_or_there(
    root: &Root,
    on: impl FnOnce(Option<&Package>) -> bool,
    there: impl FnOnce() -> bool,
) -> bool {
    let milkflint = Uci::new(root.clone()).load("milkflint");
    milkflint.map_or_else(|_| there(), |p| on(p.as_ref()))
}

/// Whether a switch added after the `logs` section was is on in
/// `milkflint`: `'1'`, or not there at all in a section from before it
/// (what was always kept stays kept); off without the section.
pub fn chosen_in(milkflint: Option<&Package>, option: &str) -> bool {
    let Some(logs) = milkflint.and_then(|p| p.section("logs")) else {
        return false;
    };
    logs.get_str(option).is_none_or(|v| v == "1")
}

/// [`chosen_in`] of the router's `milkflint`: `persist_netquality` and
/// `persist_seen`. While it can't be read, whether what the switch keeps is
/// `there`, on the storage, now.
pub fn chosen_since(root: &Root, option: &str, there: impl FnOnce() -> bool) -> bool {
    on_or_there(root, |milkflint| chosen_in(milkflint, option), there)
}

/// Whether a folder is on the router's storage: anywhere but `/tmp` and
/// `/var` (a link to `/tmp` on OpenWrt), which are in RAM.
pub fn on_storage(dir: &str) -> bool {
    let under = |top: &str| dir == top || dir.strip_prefix(top).is_some_and(|r| r.starts_with('/'));
    !dir.is_empty() && !under("/tmp") && !under("/var")
}

/// Moves the files of the folder `from` into `to`, and removes `from` once
/// empty.
///
/// `to` is made if missing. A file `to` already has gets `from`'s copy in
/// front of its own (the files moved are logs and day files, older lines
/// first), written whole: a new file, so no process may have it open to
/// append to. Between storage and RAM a move is a whole new file and a
/// delete, never half a file. Returns how many files were moved; a missing
/// `from`, or `to` the same folder, moves none.
///
/// # Errors
/// `to` couldn't be made, or a file couldn't be read or written: the
/// files not moved yet stay where they were.
pub fn move_files(root: &Root, from: &str, to: &str) -> io::Result<usize> {
    if root.path(from) == root.path(to) {
        return Ok(0);
    }
    let names: Vec<String> = root
        .list(from)
        .into_iter()
        .filter(|n| root.path(format!("{from}/{n}")).is_file())
        .collect();
    if names.is_empty() {
        drop(std::fs::remove_dir(root.path(from)));
        return Ok(0);
    }
    std::fs::create_dir_all(root.path(to))?;
    for name in &names {
        let src = root.path(format!("{from}/{name}"));
        let dst = root.path(format!("{to}/{name}"));
        match std::fs::read(&dst) {
            Ok(theirs) => {
                let mut both = std::fs::read(&src)?;
                // a line a power cut left half written is one of its own
                if both.last().is_some_and(|b| *b != b'\n') {
                    both.push(b'\n');
                }
                both.extend_from_slice(&theirs);
                milkflint_core::fs::atomic_write(&dst, &both, 0o644)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if std::fs::rename(&src, &dst).is_ok() {
                    continue;
                }
                milkflint_core::fs::atomic_write(&dst, &std::fs::read(&src)?, 0o644)?;
            }
            Err(e) => return Err(e),
        }
        std::fs::remove_file(&src)?;
    }
    drop(std::fs::remove_dir(root.path(from)));
    Ok(names.len())
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use super::*;

    fn root() -> (tempfile::TempDir, Root) {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        (dir, root)
    }

    #[test]
    fn the_logs_switch_is_on_only_as_1() {
        let (_d, root) = root();
        assert_eq!(radar_log(&root), RADAR_LOG_RAM);
        root.mkdir_all("/etc/config");
        for (switch, log) in [
            ("option persist '1'", RADAR_LOG),
            ("option persist '0'", RADAR_LOG_RAM),
            ("option persist 'yes'", RADAR_LOG_RAM),
            // (the two added later are on when they are missing: not this one)
            ("option persist_seen '1'", RADAR_LOG_RAM),
        ] {
            let text = format!("config logs 'logs'\n\t{switch}\n");
            std::fs::write(root.path("/etc/config/milkflint"), text).unwrap();
            assert_eq!(radar_log(&root), log, "{switch}");
        }
    }

    #[test]
    fn a_later_switch_missing_from_an_older_section_is_on() {
        let pkg = |text: &str| Package::parse("milkflint", text).unwrap();
        // a new install's defaults, and a section saved since
        let new =
            pkg("config logs 'logs'\n\toption persist_seen '0'\n\toption persist_netquality '1'\n");
        assert!(!chosen_in(Some(&new), "persist_seen"));
        assert!(chosen_in(Some(&new), "persist_netquality"));
        // a backup from before the switches, restored: kept as it was
        let old = pkg("config logs 'logs'\n\toption persist '0'\n");
        assert!(chosen_in(Some(&old), "persist_seen"));
        // no logs section, or no config: nothing kept
        assert!(!chosen_in(
            Some(&pkg("config netquality 'netquality'\n")),
            "persist_seen"
        ));
        assert!(!chosen_in(None, "persist_seen"));
    }

    #[test]
    fn ram_is_tmp_and_var() {
        for dir in ["/tmp", "/tmp/x", "/var/lib/nlbwmon", "/var", ""] {
            assert!(!on_storage(dir), "{dir}");
        }
        for dir in [
            "/etc/nlbwmon",
            "/root/x",
            "/tmpfoo",
            "/variable",
            "/mnt/usb/nlbwmon",
        ] {
            assert!(on_storage(dir), "{dir}");
        }
    }

    #[test]
    fn files_move_and_meet_older_first() {
        let (_d, root) = root();
        std::fs::create_dir_all(root.path("/root/a")).unwrap();
        std::fs::write(root.path("/root/a/one.jsonl"), "old 1\n").unwrap();
        std::fs::write(root.path("/root/a/two.jsonl"), "old 2\n").unwrap();
        std::fs::create_dir_all(root.path("/root/a/sub")).unwrap();
        std::fs::create_dir_all(root.path("/tmp/b")).unwrap();
        std::fs::write(root.path("/tmp/b/two.jsonl"), "new 2\n").unwrap();
        assert_eq!(move_files(&root, "/root/a", "/tmp/b").unwrap(), 2);
        assert_eq!(root.read("/tmp/b/one.jsonl").unwrap().unwrap(), "old 1\n");
        assert_eq!(
            root.read("/tmp/b/two.jsonl").unwrap().unwrap(),
            "old 2\nnew 2\n"
        );
        // a folder inside isn't moved, so the one it's in stays
        assert_eq!(root.list("/root/a"), ["sub"]);
        std::fs::remove_dir(root.path("/root/a/sub")).unwrap();
        assert_eq!(move_files(&root, "/root/a", "/tmp/b").unwrap(), 0);
        assert!(!root.exists("/root/a"));
    }

    #[test]
    fn a_line_left_half_written_stays_one_of_its_own() {
        let (_d, root) = root();
        for (dir, text) in [("/root/a", "1\n2 ha"), ("/tmp/b", "3\n")] {
            root.mkdir_all(dir);
            std::fs::write(root.path(format!("{dir}/log")), text).unwrap();
        }
        assert_eq!(move_files(&root, "/root/a", "/tmp/b").unwrap(), 1);
        let log = root.read("/tmp/b/log").unwrap();
        assert_eq!(log.as_deref(), Some("1\n2 ha\n3\n"));
    }

    #[test]
    fn a_folder_isnt_moved_into_itself() {
        let (_d, root) = root();
        std::fs::create_dir_all(root.path("/tmp/a")).unwrap();
        std::fs::write(root.path("/tmp/a/one"), "1\n").unwrap();
        assert_eq!(move_files(&root, "/tmp/a", "/tmp/a").unwrap(), 0);
        assert_eq!(root.read("/tmp/a/one").unwrap().as_deref(), Some("1\n"));
    }

    #[test]
    fn a_file_that_cant_be_replaced_stops_the_move() {
        let (_d, root) = root();
        for dir in ["/root/a", "/tmp/b/one"] {
            root.mkdir_all(dir);
        }
        std::fs::write(root.path("/root/a/one"), "1\n").unwrap();
        // a folder is where the file would go
        assert!(move_files(&root, "/root/a", "/tmp/b").is_err());
        assert_eq!(root.read("/root/a/one").unwrap().as_deref(), Some("1\n"));
        // or something is there that can't be read: it isn't replaced
        std::fs::remove_dir(root.path("/tmp/b/one")).unwrap();
        std::os::unix::fs::symlink("one", root.path("/tmp/b/one")).unwrap();
        assert!(move_files(&root, "/root/a", "/tmp/b").is_err());
        assert_eq!(root.read("/root/a/one").unwrap().as_deref(), Some("1\n"));
    }

    #[test]
    fn where_the_radar_log_is() {
        let (_d, root) = root();
        assert_eq!(radar_log(&root), RADAR_LOG_RAM);
        assert!(!chosen_since(&root, "persist_seen", || true));
        root.mkdir_all("/etc/config");
        let config = root.path("/etc/config/milkflint");
        std::fs::write(&config, "config logs 'logs'\n\toption persist '1'\n").unwrap();
        assert_eq!(radar_log(&root), RADAR_LOG);
        assert!(chosen_since(&root, "persist_seen", || false));
        // broken by hand: it says neither, and what is there stays there
        std::fs::write(&config, "config logs 'logs\n").unwrap();
        assert_eq!(radar_log(&root), RADAR_LOG_RAM);
        root.mkdir_all("/root/milkflint-wifi");
        std::fs::write(root.path(RADAR_LOG), "").unwrap();
        assert_eq!(radar_log(&root), RADAR_LOG);
        for there in [true, false] {
            assert_eq!(chosen_since(&root, "persist_seen", || there), there);
        }
    }

    #[test]
    fn nothing_to_move_makes_nothing() {
        let (_d, root) = root();
        assert_eq!(move_files(&root, "/root/none", "/tmp/b").unwrap(), 0);
        assert!(!root.exists("/tmp/b"));
    }

    /// From storage to RAM: a copy and a delete, as a move can't be.
    #[test]
    fn between_two_filesystems() {
        if std::env::var_os("MILKFLINT_LINUX").is_none() {
            return;
        }
        let (dir, ram) = (
            tempfile::tempdir().unwrap(),
            tempfile::tempdir_in("/dev/shm").unwrap(),
        );
        let root = Root::at(dir.path());
        std::fs::create_dir(root.path("/kept")).unwrap();
        std::fs::write(root.path("/kept/a"), "one").unwrap();
        std::os::unix::fs::symlink(ram.path(), root.path("/ram")).unwrap();
        assert_eq!(move_files(&root, "/kept", "/ram").unwrap(), 1);
        assert_eq!(std::fs::read(ram.path().join("a")).unwrap(), b"one");
        assert!(!root.exists("/kept"));
    }
}
