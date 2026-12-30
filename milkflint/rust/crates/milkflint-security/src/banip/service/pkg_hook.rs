//! banIP's package-updater hooks (`/usr/libexec/milkflint/pkg-update.d/banip`).
//!
//! Replaces `features/banip/bin/pkg-update.d/banip.uc`.
//!
//! - `before`: snapshots `/etc/config/banip` and `/etc/banip/*.{json,feeds}`
//!   under `/etc/milkflint/banip-snapshots/<version>/` (keeping the last two
//!   versions plus the target), records whether banIP was on (and not in AP
//!   mode), and on a downgrade checks whether current settings are unchanged
//!   since `/etc/milkflint/banip-installed/`.
//! - `after`: on rollback puts back the run's snapshot; on downgrade restores
//!   the older version's snapshot only when unchanged since install (preserving
//!   `ban_enabled` and `ban_allowflag`). When banIP was on, waits for apk's
//!   own post-upgrade run to finish, drops the allowlist backup so page edits
//!   stick, restarts banIP, waits for it to settle, and verifies its firewall
//!   rules are loaded.

use std::ffi::OsString;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use milkflint_core::names;
use milkflint_sys::uci::{Batch, UciValue};
use milkflint_sys::{Cmd, Host, Root, Runner, block_on};

use super::{Banip, Conf, INIT};
use crate::banip::model::uc;
use crate::pkg_hook::{self, Asked};

/// Per-version settings snapshots.
pub const SNAPSHOTS: &str = "/etc/milkflint/banip-snapshots";
/// Settings as the installed version left them (for downgrade diffing).
pub const INSTALLED: &str = "/etc/milkflint/banip-installed";
/// Whether banIP was running before the install began (`"1"` / `"0"`).
pub const WAS: &str = "/var/run/milkflint/pkg-update-banip.enabled";
/// Whether settings matched `INSTALLED` before a downgrade (`"1"` / `"0"`).
pub const UNCHANGED: &str = "/var/run/milkflint/pkg-update-banip.unchanged";
const LOCK: &str = "/var/run/banIP/banIP.lock";
const PIDFILE: &str = "/var/run/banIP/banIP.pid";
const NOT_WRITTEN: &str = "banIP's settings could not all be written";
const MANAGED_OPTS: [&str; 2] = ["ban_enabled", "ban_allowflag"];

/// Timeouts and poll interval (injectable so unit tests run immediately).
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// Seconds to wait for apk's post-upgrade banIP run.
    pub first_run: u32,
    /// Seconds to wait for our own restart's run.
    pub wait: u32,
    /// Seconds to wait after restart before checking the firewall.
    pub settle: Duration,
    /// Poll interval while waiting for banIP's lock to clear.
    pub poll: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            first_run: 180,
            wait: 60,
            settle: Duration::from_secs(2),
            poll: Duration::from_secs(1),
        }
    }
}

fn dir_for(ver: Option<&str>) -> Option<String> {
    pkg_hook::kept_in(SNAPSHOTS, ver)
}

fn kept_name(path: &str) -> String {
    if path == "/etc/config/banip" {
        "config:banip".to_owned()
    } else {
        format!("banip:{}", path.strip_prefix("/etc/banip/").unwrap_or(path))
    }
}

/// `/etc/config/banip`, `/etc/banip/*.json`, and `/etc/banip/*.feeds`.
fn settings_files(root: &Root) -> Vec<String> {
    let mut out = vec!["/etc/config/banip".to_owned()];
    out.extend(
        root.list("/etc/banip")
            .into_iter()
            .filter(|n| {
                Path::new(n)
                    .extension()
                    .is_some_and(|e| e == "json" || e == "feeds")
            })
            .map(|n| format!("/etc/banip/{n}")),
    );
    out
}

fn copy_atomic(root: &Root, from: &str, to: &str) -> bool {
    let Ok(Some(bytes)) = root.read_bytes(from) else {
        return false;
    };
    root.write_atomic(to, &bytes, 0o600).is_ok()
}

fn remove_dir_contents(root: &Root, dir: &str) {
    for name in root.list(dir) {
        root.remove(format!("{dir}/{name}"));
    }
    drop(std::fs::remove_dir(root.path(dir)));
}

/// Saves current banIP settings in `dir`, whole (made beside it, then
/// renamed) or not at all.
fn save_to(root: &Root, dir: &str, extra: &[(&str, String)]) -> bool {
    let tmp = format!("{dir}.new");
    remove_dir_contents(root, &tmp);
    root.mkdir(&tmp, 0o755);
    let whole = settings_files(root)
        .iter()
        .all(|f| !root.exists(f) || copy_atomic(root, f, &format!("{tmp}/{}", kept_name(f))))
        && extra.iter().all(|(name, text)| {
            root.write_atomic(format!("{tmp}/{name}"), text.as_bytes(), 0o644)
                .is_ok()
        });
    // one from an earlier update holds older settings
    remove_dir_contents(root, dir);
    let saved = whole && std::fs::rename(root.path(&tmp), root.path(dir)).is_ok();
    if !saved {
        remove_dir_contents(root, &tmp);
    }
    saved
}

/// Whether two snapshot directories hold the exact same `:`-named files.
fn same(root: &Root, a: &str, b: &str) -> bool {
    let files = |dir: &str| -> Vec<_> {
        root.list(dir)
            .into_iter()
            .filter(|n| n.contains(':'))
            .map(|n| (root.read_bytes(format!("{dir}/{n}")).ok(), n))
            .collect()
    };
    let of_a = files(a);
    !of_a.is_empty() && of_a == files(b)
}

fn enabled<R: Runner + 'static>(banip: &Banip<R>) -> bool {
    let conf = Conf::load(&banip.root, &["banip", "milkflint"]);
    conf.text("banip", "global", "ban_enabled").as_deref() == Some("1") && conf.mode() != "ap"
}

/// `before(ver, from, back)`; `false` when the settings can't be kept,
/// without which there is no way back.
pub fn before<R: Runner + 'static>(
    banip: &Banip<R>,
    ver: &str,
    from: Option<&str>,
    back: bool,
) -> bool {
    banip.root.mkdir("/var/run/milkflint", 0o755);
    drop(
        banip
            .root
            .write_atomic(WAS, if enabled(banip) { b"1" } else { b"0" }, 0o644),
    );
    banip.root.remove(UNCHANGED);
    let cur = from
        .map(str::to_owned)
        .or_else(|| milkflint_sys::pkgdb::apk_version(&banip.root, "banip"));
    let (Some(dir), Some(cur)) = (dir_for(cur.as_deref()), cur) else {
        return true;
    };
    banip.root.mkdir("/etc/milkflint", 0o755);
    banip.root.mkdir(SNAPSHOTS, 0o755);
    if !save_to(&banip.root, &dir, &[]) {
        return false;
    }
    if back {
        let inst_ver = banip
            .root
            .read(format!("{INSTALLED}/version"))
            .ok()
            .flatten()
            .unwrap_or_default();
        let unchanged = uc::trim(&inst_ver) == cur && same(&banip.root, &dir, INSTALLED);
        drop(
            banip
                .root
                .write_atomic(UNCHANGED, if unchanged { b"1" } else { b"0" }, 0o644),
        );
    }
    for old in pkg_hook::outdated(&banip.root, SNAPSHOTS, &[&cur, ver]) {
        remove_dir_contents(&banip.root, &format!("{SNAPSHOTS}/{old}"));
    }
    true
}

fn restore<R: Runner + 'static>(banip: &Banip<R>, ver: &str, out: &mut Vec<String>) -> bool {
    let Some(dir) = dir_for(Some(ver)).filter(|d| banip.root.exists(d)) else {
        out.push(format!("no settings kept for banIP {ver}"));
        return false;
    };
    let mut whole = true;
    for name in banip.root.list(&dir) {
        let to = if name == "config:banip" {
            "/etc/config/banip".to_owned()
        } else if let Some(rest) = name.strip_prefix("banip:")
            && !name.contains(".milkflint-tmp")
        {
            format!("/etc/banip/{rest}")
        } else {
            continue;
        };
        whole &= copy_atomic(&banip.root, &format!("{dir}/{name}"), &to);
    }
    if !whole {
        out.push(NOT_WRITTEN.to_owned());
    }
    whole
}

async fn restore_keeping<R: Runner + 'static>(
    banip: &Banip<R>,
    ver: &str,
    out: &mut Vec<String>,
) -> bool {
    let conf = Conf::load(&banip.root, &["banip"]);
    let kept: Vec<(&str, Option<UciValue>)> = MANAGED_OPTS
        .iter()
        .map(|&opt| {
            (
                opt,
                conf.pkg("banip")
                    .and_then(|p| p.get("global", opt))
                    .cloned(),
            )
        })
        .collect();
    if !restore(banip, ver, out) {
        return false;
    }
    let back = Conf::load(&banip.root, &["banip"]);
    let mut batch = Batch::new();
    for (opt, val) in kept {
        let present = back
            .pkg("banip")
            .and_then(|p| p.get("global", opt))
            .is_some();
        match val {
            None => {
                let _: &mut Batch = batch.delete("banip", "global", Some(opt), present);
            }
            Some(UciValue::Single(s)) => {
                let _: &mut Batch = batch.set("banip", "global", opt, &s);
            }
            Some(UciValue::List(items)) => {
                let _: &mut Batch =
                    batch.set_list_as_ucode("banip", "global", opt, &items, present);
            }
        }
    }
    let saved = banip.saved(&batch).await;
    if !saved {
        out.push(NOT_WRITTEN.to_owned());
    }
    saved
}

/// Whether banIP has a run under way (`banIP.lock` directory + live `banIP.pid`).
pub fn busy(root: &Root) -> bool {
    if !std::fs::metadata(root.path(LOCK)).is_ok_and(|m| m.is_dir()) {
        return false;
    }
    let pid_text = root.read(PIDFILE).ok().flatten().unwrap_or_default();
    let pid = uc::trim(&pid_text);
    names::digits(pid) && root.exists(format!("/proc/{pid}"))
}

async fn run_ended(root: &Root, max_ticks: u32, poll: Duration) -> bool {
    for _ in 0..max_ticks {
        if !busy(root) {
            return true;
        }
        tokio::time::sleep(poll).await;
    }
    !busy(root)
}

/// `after(ver, from, back, rollback)`.
pub async fn after<R: Runner + 'static>(
    banip: &Banip<R>,
    timing: Timing,
    ver: &str,
    from: Option<&str>,
    back: bool,
    rollback: bool,
    out: &mut Vec<String>,
) -> bool {
    if rollback {
        if from == Some(ver) {
            let _ = restore_keeping(banip, ver, out).await;
        } else {
            let _ = restore(banip, ver, out);
        }
    } else if back {
        let from_disp = from.unwrap_or("");
        let unchanged = banip
            .root
            .read(UNCHANGED)
            .ok()
            .flatten()
            .is_some_and(|t| uc::trim(&t) == "1");
        if !unchanged {
            out.push(format!(
                "banIP's settings kept as they are (changed since {from_disp} was installed, or not known)"
            ));
        } else if restore_keeping(banip, ver, out).await {
            out.push(format!(
                "banIP {ver}'s own settings back, unchanged since {from_disp} was installed"
            ));
        }
    }

    let on = banip
        .root
        .read(WAS)
        .ok()
        .flatten()
        .map_or_else(|| enabled(banip), |w| uc::trim(&w) == "1");
    if on {
        if !run_ended(&banip.root, timing.first_run, timing.poll).await {
            out.push(format!(
                "banIP's own start was still running after {} s",
                timing.first_run
            ));
        }
        let conf = Conf::load(&banip.root, &["banip"]);
        banip.drop_allowlist_backup(&conf);
        if !banip
            .succeeds(
                Cmd::new(INIT)
                    .arg("restart")
                    .timeout(Duration::from_secs(60)),
            )
            .await
        {
            out.push("banIP restart failed".to_owned());
            return false;
        }
        tokio::time::sleep(timing.settle).await;
        // In banIP 2, the loader exits and a log monitor can run on its own.
        if !run_ended(&banip.root, timing.wait, timing.poll).await || !banip.table_loaded().await {
            out.push("banIP did not finish loading firewall rules after its restart".to_owned());
            return false;
        }
    } else if !enabled(banip) {
        // apk's post-install starts banIP too, and since 1.9.2-4 banIP's
        // init no longer refuses that while its start at boot is off: on an
        // access point ban_enabled stays 1, so banIP would run there. Once
        // that run has ended it's stopped again, as banip-sync stops it.
        let _ = run_ended(&banip.root, timing.first_run, timing.poll).await;
        super::sync::sync_service(banip, false).await;
    }
    if !rollback && dir_for(Some(ver)).is_some() {
        banip.root.mkdir("/etc/milkflint", 0o755);
        let version = [("version", format!("{ver}\n"))];
        let _: bool = save_to(&banip.root, INSTALLED, &version);
    }
    true
}

/// Runs one hook function (`before`, `settings_ok`, or `after`).
pub async fn dispatch<R: Runner + 'static>(
    banip: &Banip<R>,
    timing: Timing,
    asked: &Asked,
    out: &mut impl Write,
) -> u8 {
    let (ver, from) = (asked.ver.as_str(), asked.from.as_deref());
    let mut lines = Vec::new();
    let ok = match asked.func.as_str() {
        "before" => {
            let kept = before(banip, ver, from, asked.back);
            if !kept {
                lines.push("banIP's settings could not be kept".to_owned());
            }
            kept
        }
        "settings_ok" => true,
        "after" => {
            after(
                banip,
                timing,
                ver,
                from,
                asked.back,
                asked.rollback,
                &mut lines,
            )
            .await
        }
        _ => return 2,
    };
    for line in lines {
        drop(writeln!(out, "{line}"));
    }
    u8::from(!ok)
}

/// `/usr/libexec/milkflint/pkg-update.d/banip` (its arguments: [`Asked`]).
pub fn main(args: &[OsString], out: &mut impl Write) -> u8 {
    Asked::new(args).map_or(2, |asked| {
        let banip = Banip::new(Host::system());
        block_on(dispatch(&banip, Timing::default(), &asked, out)).unwrap_or(1)
    })
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    reason = "tests"
)]
mod tests {
    use super::*;
    use crate::tests::Doing;
    use milkflint_sys::{FakeClock, FakeRunner, Output};

    fn fast() -> Timing {
        Timing {
            first_run: 2,
            wait: 2,
            settle: Duration::ZERO,
            poll: Duration::from_millis(1),
        }
    }

    fn setup(runner: FakeRunner) -> (tempfile::TempDir, Banip<FakeRunner>) {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path("/etc/config")).unwrap();
        std::fs::create_dir_all(root.path("/etc/banip")).unwrap();
        std::fs::create_dir_all(root.path("/var/run/milkflint")).unwrap();
        let banip = Banip::new(Host::new(root, runner, FakeClock::new(1000)));
        (dir, banip)
    }

    #[test]
    fn before_snapshots_prunes_and_detects_ap_mode() {
        let (_d, banip) = setup(FakeRunner::new());
        std::fs::write(
            banip.root.path("/etc/config/banip"),
            "config banip 'global'\n\toption ban_enabled '1'\n\toption ban_marker 'A'\n",
        )
        .unwrap();
        std::fs::write(banip.root.path("/etc/banip/banip.hook.json"), "{\"a\":1}").unwrap();

        assert!(before(&banip, "0.1-r1006", Some("0.1-r1005"), false));
        assert_eq!(banip.root.read(WAS).unwrap().as_deref(), Some("1"));
        assert_eq!(
            banip
                .root
                .read(format!("{SNAPSHOTS}/0.1-r1005/banip:banip.hook.json"))
                .unwrap()
                .as_deref(),
            Some("{\"a\":1}")
        );

        // AP mode records WAS=0 even if ban_enabled=1
        std::fs::write(
            banip.root.path("/etc/config/milkflint"),
            "config mode 'mode'\n\toption mode 'ap'\n",
        )
        .unwrap();
        assert!(before(&banip, "0.1-r1007", Some("0.1-r1006"), false));
        assert_eq!(banip.root.read(WAS).unwrap().as_deref(), Some("0"));

        // Going back to r1005 keeps r1005 (target), r1007 (current), and newest other (r1006)
        assert!(before(&banip, "0.1-r1005", Some("0.1-r1007"), true));
        let mut names: Vec<String> = std::fs::read_dir(banip.root.path(SNAPSHOTS))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["0.1-r1005", "0.1-r1006", "0.1-r1007"]);
    }

    #[tokio::test]
    async fn after_stops_what_apk_started_on_an_access_point() {
        // banIP on, the router an access point: its start at boot off, but
        // apk's post-install `/etc/init.d/banip start` left it running
        let (_d, banip) = setup(
            FakeRunner::new()
                .answer(&format!("{INIT} running"), Output::ok(""))
                .answer(&format!("{INIT} stop"), Output::ok(""))
                .answer("/usr/sbin/nft delete table inet banIP", Output::ok("")),
        );
        std::fs::write(
            banip.root.path("/etc/config/banip"),
            "config banip 'global'\n\toption ban_enabled '1'\n",
        )
        .unwrap();
        std::fs::write(
            banip.root.path("/etc/config/milkflint"),
            "config mode 'mode'\n\toption mode 'ap'\n",
        )
        .unwrap();
        assert!(before(&banip, "0.1-r1008", Some("0.1-r1007"), false));
        let mut out = Vec::new();
        assert!(
            after(
                &banip,
                fast(),
                "0.1-r1008",
                Some("0.1-r1007"),
                false,
                false,
                &mut out
            )
            .await
        );
        let ran: Vec<String> = banip.runner.seen().iter().map(Cmd::display).collect();
        assert!(ran.contains(&format!("{INIT} stop")), "{ran:?}");
        assert!(
            ran.iter()
                .any(|c| c == "/usr/sbin/nft delete table inet banIP"),
            "{ran:?}"
        );
        assert!(
            !ran.iter().any(|c| c == &format!("{INIT} restart")),
            "{ran:?}"
        );
        assert!(
            !ran.iter().any(|c| c == &format!("{INIT} enable")),
            "{ran:?}"
        );

        // off (ban_enabled 0) and not running: nothing is stopped
        let (_d2, off) = setup(FakeRunner::new());
        std::fs::write(
            off.root.path("/etc/config/banip"),
            "config banip 'global'\n\toption ban_enabled '0'\n",
        )
        .unwrap();
        assert!(before(&off, "0.1-r1008", Some("0.1-r1007"), false));
        assert!(
            after(
                &off,
                fast(),
                "0.1-r1008",
                Some("0.1-r1007"),
                false,
                false,
                &mut out
            )
            .await
        );
        let ran: Vec<String> = off.runner.seen().iter().map(Cmd::display).collect();
        assert!(
            !ran.iter()
                .any(|c| c.ends_with(" stop") || c.ends_with(" restart")),
            "{ran:?}"
        );
    }

    #[tokio::test]
    async fn after_restarts_and_checks_the_firewall() {
        let (_d, banip) = setup(
            FakeRunner::new()
                .answer(&format!("{INIT} restart"), Output::ok(""))
                .answer(
                    "/usr/sbin/nft -t list chain inet banIP _reject",
                    Output::ok(""),
                ),
        );
        std::fs::write(
            banip.root.path("/etc/config/banip"),
            "config banip 'global'\n\toption ban_enabled '1'\n",
        )
        .unwrap();
        std::fs::create_dir_all(banip.root.path("/tmp/banIP-backup")).unwrap();
        std::fs::write(
            banip.root.path("/tmp/banIP-backup/banIP.allowlist.gz"),
            b"x",
        )
        .unwrap();
        std::fs::write(
            banip.root.path("/tmp/banIP-backup/banIP.blocklist.gz"),
            b"keep",
        )
        .unwrap();
        std::fs::write(
            banip
                .root
                .path("/tmp/banIP-backup/banIP.allowlist.remote.gz"),
            b"keep",
        )
        .unwrap();

        assert!(before(&banip, "0.1-r1008", Some("0.1-r1007"), false));
        let mut out = Vec::new();
        assert!(
            after(
                &banip,
                fast(),
                "0.1-r1008",
                Some("0.1-r1007"),
                false,
                false,
                &mut out
            )
            .await
        );
        assert!(!banip.root.exists("/tmp/banIP-backup/banIP.allowlist.gz"));
        assert!(banip.root.exists("/tmp/banIP-backup/banIP.blocklist.gz"));
        assert!(
            banip
                .root
                .exists("/tmp/banIP-backup/banIP.allowlist.remote.gz")
        );
        assert_eq!(
            banip
                .root
                .read(format!("{INSTALLED}/version"))
                .unwrap()
                .as_deref(),
            Some("0.1-r1008\n")
        );
    }

    #[tokio::test]
    async fn after_rejects_a_failed_restart_or_missing_rules() {
        for (runner, reason) in [
            (
                FakeRunner::new().answer("/usr/sbin/nft", Output::ok("")),
                "restart failed",
            ),
            (
                FakeRunner::new().answer(INIT, Output::ok("")),
                "firewall rules",
            ),
        ] {
            let (_d, banip) = setup(runner);
            std::fs::write(banip.root.path(WAS), "1").unwrap();
            let mut out = Vec::new();
            assert!(!after(&banip, fast(), "2.0.1-r1002", None, false, false, &mut out).await);
            assert!(out.iter().any(|line| line.contains(reason)), "{out:?}");
            assert!(!banip.root.exists(INSTALLED));
        }
    }

    fn put<R>(banip: &Banip<R>, path: &str, text: &str) {
        let at = banip.root.path(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
    }

    /// One call as the updater makes it: whether it was fine, and what it said.
    async fn asked<R: Runner + 'static>(banip: &Banip<R>, line: &str) -> (u8, String) {
        let args: Vec<OsString> = line.split(' ').map(OsString::from).collect();
        let mut out = Vec::new();
        let code = dispatch(banip, fast(), &Asked::new(&args).unwrap(), &mut out).await;
        (code, String::from_utf8(out).unwrap())
    }

    const CONFIG: &str = "/etc/config/banip";

    fn marked(on: u8, marker: &str) -> String {
        format!(
            "config banip 'global'\n\toption ban_enabled '{on}'\n\toption ban_marker '{marker}'\n"
        )
    }

    /// A full flash: without its settings kept there's no way back, so the
    /// update isn't made.
    #[tokio::test]
    async fn settings_that_cannot_be_kept_stop_the_update() {
        let (_d, banip) = setup(FakeRunner::new());
        put(&banip, CONFIG, &marked(0, "new"));
        // a file where their folder should be made
        put(&banip, &format!("{SNAPSHOTS}/1.0.new"), "");
        put(
            &banip,
            &format!("{SNAPSHOTS}/1.0/config:banip"),
            &marked(0, "old"),
        );
        let (code, said) = asked(&banip, "before 1.1 1.0 false false").await;
        assert_eq!(
            (code, said.as_str()),
            (1, "banIP's settings could not be kept\n")
        );
        let (code, _) = asked(&banip, "after 1.0 1.0 false true").await;
        assert_eq!(code, 0);
        assert_eq!(banip.root.read_or_empty(CONFIG), marked(0, "new"));
    }

    /// The old version is back, but its settings aren't: said.
    #[tokio::test]
    async fn settings_that_cannot_be_put_back_are_said_to_stay() {
        for path in [CONFIG, "/etc/banip/banip.feeds"] {
            let (_d, banip) = setup(FakeRunner::new());
            put(&banip, CONFIG, &marked(0, "old"));
            put(&banip, "/etc/banip/banip.feeds", "{}");
            let (code, _) = asked(&banip, "before 1.1 1.0 false false").await;
            assert_eq!(code, 0);
            crate::tests::full_flash(&banip.root, path);
            let (code, said) = asked(&banip, "after 1.0 1.1 false true").await;
            assert_eq!(
                (code, said.as_str()),
                (0, "banIP's settings could not all be written\n"),
                "{path}"
            );
        }
    }

    fn seen(banip: &Banip<FakeRunner>) -> Vec<String> {
        banip.runner.seen().iter().map(Cmd::display).collect()
    }

    /// Back to the version before: its settings only while nothing has been
    /// changed since, and banIP on or off, and the open ports, as they are now.
    #[tokio::test]
    async fn an_older_version_gets_its_settings_back_unless_changed_since() {
        let ports = "\tlist ban_allowflag 'tcp'\n\tlist ban_allowflag '22'\n";
        let router = |runner: FakeRunner| {
            let (dir, banip) = setup(runner);
            put(&banip, CONFIG, &marked(1, "one"));
            put(&banip, "/etc/banip/banip.feeds", "{ \"one\": 1 }");
            put(&banip, "/etc/banip/notes.txt", "x");
            (dir, banip)
        };
        for changed in [false, true] {
            let saves = FakeRunner::new().answer("/sbin/uci batch", Output::ok(""));
            let (_d, banip) = router(saves);
            assert_eq!(asked(&banip, "before 2.0 1.0").await, (0, String::new()));
            // 2.0 is on, and has its own settings
            put(&banip, WAS, "0");
            put(&banip, CONFIG, &(marked(0, "two") + ports));
            put(&banip, "/etc/banip/banip.feeds", "{ \"two\": 2 }");
            assert_eq!(asked(&banip, "after 2.0 1.0").await, (0, String::new()));
            if changed {
                put(&banip, "/etc/banip/banip.feeds", "{ \"mine\": 3 }");
            }
            assert_eq!(
                asked(&banip, "before 1.0 2.0 true").await,
                (0, String::new())
            );
            let (code, said) = asked(&banip, "after 1.0 2.0 true").await;
            assert_eq!(code, 0);
            let feeds = banip.root.read_or_empty("/etc/banip/banip.feeds");
            if changed {
                assert_eq!(
                    said,
                    "banIP's settings kept as they are (changed since 2.0 was installed, or not known)\n"
                );
                assert_eq!(feeds, "{ \"mine\": 3 }");
                assert!(!seen(&banip).contains(&"/sbin/uci batch".to_owned()));
                continue;
            }
            assert_eq!(
                said,
                "banIP 1.0's own settings back, unchanged since 2.0 was installed\n"
            );
            assert_eq!(feeds, "{ \"one\": 1 }");
            assert_eq!(banip.root.read_or_empty(CONFIG), marked(1, "one"));
            let batches: String = banip.runner.seen().iter().map(Cmd::stdin_text).collect();
            assert_eq!(
                batches,
                "set banip.global.ban_enabled='0'\n\
                 set banip.global.ban_allowflag='tcp'\n\
                 add_list banip.global.ban_allowflag='22'\ncommit banip\n"
            );
        }
        // one more settings file than it was installed with counts as changed
        let (_d, banip) = router(FakeRunner::new());
        put(&banip, WAS, "0");
        let _ = asked(&banip, "after 2.0 1.0").await;
        put(&banip, "/etc/banip/banip.hook.json", "{}");
        let _ = asked(&banip, "before 1.0 2.0 true").await;
        assert_eq!(banip.root.read_or_empty(UNCHANGED), "0");
    }

    /// Going back, the ports are as they are now: none said while the kept
    /// settings have none either, and those of now instead of the kept ones.
    #[tokio::test]
    async fn the_ports_of_now_go_with_the_settings_put_back() {
        let ports = |all: &[&str]| {
            let lines = all.iter().map(|p| format!("\tlist ban_allowflag '{p}'\n"));
            lines.collect::<Vec<_>>().concat()
        };
        for (kept, now) in [
            (&[][..], &[][..]),
            (&["22"], &[]),
            (&["22"], &["80"]),
            (&["tcp", "22"], &["80"]),
            (&[], &["tcp", "80"]),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let root = Root::at(dir.path());
            let programs = Doing::new(FakeRunner::new()).saving(&root);
            let banip = Banip::new(Host::new(root, programs, FakeClock::new(1000)));
            put(&banip, CONFIG, &(marked(0, "one") + &ports(kept)));
            assert_eq!(asked(&banip, "before 1.0 1.0").await.0, 0);
            put(&banip, CONFIG, &(marked(0, "two") + &ports(now)));
            let back = asked(&banip, "after 1.0 1.0 false true").await;
            assert_eq!(back, (0, String::new()), "{kept:?} {now:?}");
            let conf = Conf::load(&banip.root, &["banip"]);
            assert_eq!(conf.list("banip", "global", "ban_allowflag"), now);
            let marker = conf.text("banip", "global", "ban_marker");
            assert_eq!(marker.as_deref(), Some("one"));
        }
    }

    /// The same version put on again after a failure: its settings from just
    /// before, without the ports it opened since not being saved unnoticed.
    #[tokio::test]
    async fn a_rollback_that_cannot_save_everything_says_so() {
        let (_d, banip) = setup(FakeRunner::new());
        put(&banip, CONFIG, &marked(0, "one"));
        assert_eq!(asked(&banip, "before 1.0 1.0").await.0, 0);
        assert_eq!(
            asked(&banip, "after 1.0 1.0 false true").await,
            (0, "banIP's settings could not all be written\n".to_owned())
        );
        assert!(!banip.root.exists(INSTALLED), "a rollback installs nothing");
        // versions nothing was kept for
        for ver in ["3.0", "a/b"] {
            assert_eq!(
                asked(&banip, &format!("after {ver} 1.0 false true")).await,
                (0, format!("no settings kept for banIP {ver}\n"))
            );
        }
        assert_eq!(asked(&banip, "settings_ok 1.0").await, (0, String::new()));
        assert_eq!(asked(&banip, "other 1.0").await, (2, String::new()));
    }

    /// What was kept of the versions before goes, but for the newest; a
    /// file that's no setting isn't put back.
    #[tokio::test]
    async fn older_versions_settings_make_room() {
        let (_d, banip) = setup(FakeRunner::new());
        put(&banip, CONFIG, &marked(0, "now"));
        for (n, old) in ["0.7", "0.8", "0.9"].into_iter().enumerate() {
            put(
                &banip,
                &format!("{SNAPSHOTS}/{old}/config:banip"),
                &marked(0, old),
            );
            put(&banip, &format!("{SNAPSHOTS}/{old}/version"), old);
            let age = Duration::from_secs(1000 - n as u64);
            let dir = std::fs::File::open(banip.root.path(format!("{SNAPSHOTS}/{old}"))).unwrap();
            dir.set_modified(std::time::SystemTime::now() - age)
                .unwrap();
        }
        assert_eq!(asked(&banip, "before 1.1 1.0").await.0, 0);
        assert_eq!(banip.root.list(SNAPSHOTS), ["0.9", "1.0"]);
        assert_eq!(
            asked(&banip, "after 0.9 1.0 false true").await,
            (0, String::new())
        );
        assert_eq!(banip.root.read_or_empty(CONFIG), marked(0, "0.9"));
        assert_eq!(banip.root.list("/etc/banip"), Vec::<String>::new());
    }

    /// Nothing known of the version that's on: nothing to keep.
    #[tokio::test]
    async fn an_update_from_nowhere() {
        let (_d, banip) = setup(FakeRunner::new());
        for from in ["-", "../x"] {
            assert_eq!(asked(&banip, &format!("before 1.0 {from}")).await.0, 0);
            assert!(!banip.root.exists(SNAPSHOTS));
        }
    }

    /// apk's own start of banIP that doesn't end is said, and waited for only
    /// so long.
    #[tokio::test]
    async fn a_run_that_does_not_end() {
        let (_d, banip) =
            setup(FakeRunner::new().answer(&format!("{INIT} restart"), Output::ok("")));
        put(&banip, WAS, "1");
        put(&banip, "/var/run/banIP/banIP.lock/x", "");
        assert!(!busy(&banip.root), "a lock without a run");
        for not_running in ["", "x", "999"] {
            put(&banip, PIDFILE, not_running);
            assert!(!busy(&banip.root), "{not_running}");
        }
        put(&banip, PIDFILE, "41\n");
        put(&banip, "/proc/41/comm", "sh");
        let (code, said) = asked(&banip, "after 2.0 1.0").await;
        assert_eq!(code, 1);
        assert_eq!(
            said,
            "banIP's own start was still running after 2 s\n\
             banIP did not finish loading firewall rules after its restart\n"
        );
    }
}
