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
//!   stick, restarts banIP, waits for it to settle, and verifies it is running
//!   in procd.

use std::ffi::OsString;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
use std::sync::Arc;
use std::time::Duration;

use milkflint_sys::uci::{Batch, UciValue};
use milkflint_sys::{Cmd, Root, Runner, SystemClock, SystemRunner};
use milkflint_ubus::Bus;
use serde_json::{Value, json};

use super::{Banip, Conf, INIT};
use crate::banip::model::uc;

/// Per-version settings snapshots.
pub const SNAPSHOTS: &str = "/etc/milkflint/banip-snapshots";
/// Settings as the installed version left them (for downgrade diffing).
pub const INSTALLED: &str = "/etc/milkflint/banip-installed";
/// Number of older snapshots to keep (including the one just made).
const KEEP: usize = 2;
/// Whether banIP was running before the install began (`"1"` / `"0"`).
pub const WAS: &str = "/var/run/milkflint/pkg-update-banip.enabled";
/// Whether settings matched `INSTALLED` before a downgrade (`"1"` / `"0"`).
pub const UNCHANGED: &str = "/var/run/milkflint/pkg-update-banip.unchanged";
const LOCK: &str = "/var/run/banIP/banIP.lock";
const PIDFILE: &str = "/var/run/banIP/banIP.pid";
const MANAGED_OPTS: [&str; 2] = ["ban_enabled", "ban_allowflag"];

/// Timeouts and poll interval (injectable so unit tests run immediately).
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// Seconds to wait for apk's post-upgrade banIP run.
    pub first_run: u32,
    /// Seconds to wait for our own restart's run.
    pub wait: u32,
    /// Seconds to wait after restart before checking procd.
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

/// A version's snapshot directory path; rejects anything path-like or with NUL.
pub fn dir_for(ver: Option<&str>) -> Option<String> {
    let ver = ver.filter(|v| !v.is_empty() && !v.contains(['/', '\0']) && !v.contains(".."))?;
    Some(format!("{SNAPSHOTS}/{ver}"))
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
    let mut extra = Vec::new();
    if let Ok(entries) = std::fs::read_dir(root.path("/etc/banip")) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if std::path::Path::new(&name)
                .extension()
                .is_some_and(|e| e == "json" || e == "feeds")
            {
                extra.push(format!("/etc/banip/{name}"));
            }
        }
    }
    extra.sort();
    out.extend(extra);
    out
}

fn copy_atomic(root: &Root, from: &str, to: &str) -> bool {
    let Ok(Some(bytes)) = root.read_bytes(from) else {
        return false;
    };
    root.write_atomic(to, &bytes, 0o600).is_ok()
}

fn mkdir_mode(root: &Root, path: &str, mode: u32) {
    let full = root.path(path);
    drop(std::fs::DirBuilder::new().mode(mode).create(&full));
}

fn remove_dir_contents(root: &Root, dir: &str) {
    let full = root.path(dir);
    if let Ok(entries) = std::fs::read_dir(&full) {
        for entry in entries.flatten() {
            drop(std::fs::remove_file(entry.path()));
        }
    }
    drop(std::fs::remove_dir(&full));
}

/// Saves current banIP settings atomically into `dir` (via `{dir}.new` + rename).
fn save_to(root: &Root, dir: &str, extra: &[(&str, String)]) {
    let tmp = format!("{dir}.new");
    remove_dir_contents(root, &tmp);
    mkdir_mode(root, &tmp, 0o755);
    for f in settings_files(root) {
        let _ = copy_atomic(root, &f, &format!("{tmp}/{}", kept_name(&f)));
    }
    for (name, text) in extra {
        drop(root.write_atomic(format!("{tmp}/{name}"), text.as_bytes(), 0o644));
    }
    remove_dir_contents(root, dir);
    drop(std::fs::rename(root.path(&tmp), root.path(dir)));
}

/// Whether two snapshot directories hold the exact same `:`-named files.
fn same(root: &Root, a: &str, b: &str) -> bool {
    let list = |dir: &str| -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(root.path(dir)) else {
            return Vec::new();
        };
        entries
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.find(':').is_some_and(|i| i > 0))
            .collect()
    };
    let na = list(a);
    let nb = list(b);
    if na.is_empty() || na.len() != nb.len() {
        return false;
    }
    for name in &na {
        let ba = root.read_bytes(format!("{a}/{name}")).ok().flatten();
        let bb = root.read_bytes(format!("{b}/{name}")).ok().flatten();
        if ba != bb {
            return false;
        }
    }
    true
}

/// Prunes the oldest snapshots, keeping `KEEP - 1` others besides `current`
/// and `target`.
fn prune(root: &Root, current: &str, target: &str) {
    let Ok(entries) = std::fs::read_dir(root.path(SNAPSHOTS)) else {
        return;
    };
    let mut found: Vec<(String, i64)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == current || name == target {
            continue;
        }
        if let Ok(meta) = std::fs::metadata(entry.path())
            && meta.is_dir()
        {
            found.push((name, meta.mtime()));
        }
    }
    found.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for (name, _) in found.iter().skip(KEEP.saturating_sub(1)) {
        remove_dir_contents(root, &format!("{SNAPSHOTS}/{name}"));
    }
}

fn enabled<R: Runner + 'static>(banip: &Banip<R>) -> bool {
    let conf = Conf::load(&banip.root, &["banip", "milkflint"]);
    conf.text("banip", "global", "ban_enabled").as_deref() == Some("1") && conf.mode() != "ap"
}

/// `before(ver, from, back)`.
pub fn before<R: Runner + 'static>(
    banip: &Banip<R>,
    ver: &str,
    from: Option<&str>,
    back: bool,
) -> bool {
    mkdir_mode(&banip.root, "/var/run/milkflint", 0o755);
    drop(
        banip
            .root
            .write_atomic(WAS, if enabled(banip) { b"1" } else { b"0" }, 0o644),
    );
    drop(std::fs::remove_file(banip.root.path(UNCHANGED)));
    let cur = from
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| milkflint_sys::pkgdb::apk_version(&banip.root, "banip"));
    let Some(cur) = cur else {
        return true;
    };
    let Some(dir) = dir_for(Some(&cur)) else {
        return true;
    };
    mkdir_mode(&banip.root, "/etc/milkflint", 0o755);
    mkdir_mode(&banip.root, SNAPSHOTS, 0o755);
    save_to(&banip.root, &dir, &[]);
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
    prune(&banip.root, &cur, ver);
    true
}

fn restore<R: Runner + 'static>(banip: &Banip<R>, ver: &str, out: &mut Vec<String>) -> bool {
    let Some(dir) = dir_for(Some(ver)) else {
        out.push(format!("no settings kept for banIP {ver}"));
        return false;
    };
    if !std::fs::metadata(banip.root.path(&dir)).is_ok_and(|m| m.is_dir()) {
        out.push(format!("no settings kept for banIP {ver}"));
        return false;
    }
    if let Ok(entries) = std::fs::read_dir(banip.root.path(&dir)) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.contains(".milkflint-tmp") {
                continue;
            }
            if name == "config:banip" {
                let _ = copy_atomic(&banip.root, &format!("{dir}/{name}"), "/etc/config/banip");
            } else if let Some(rest) = name.strip_prefix("banip:")
                && !rest.is_empty()
                && !rest.contains('/')
            {
                let _ = copy_atomic(
                    &banip.root,
                    &format!("{dir}/{name}"),
                    &format!("/etc/banip/{rest}"),
                );
            }
        }
    }
    true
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
    let mut batch = Batch::new();
    for (opt, val) in kept {
        match val {
            None => {
                let _: &mut Batch = batch.delete("banip", "global", Some(opt));
            }
            Some(UciValue::Single(s)) => {
                let _: &mut Batch = batch.set("banip", "global", opt, &s);
            }
            Some(UciValue::List(items)) => {
                let _: &mut Batch = batch.set_list_as_ucode("banip", "global", opt, &items, false);
            }
        }
    }
    let _: &mut Batch = batch.commit("banip");
    drop(batch.apply(&*banip.runner).await);
    true
}

/// Whether banIP has a run under way (`banIP.lock` directory + live `banIP.pid`).
pub fn busy(root: &Root) -> bool {
    if !std::fs::metadata(root.path(LOCK)).is_ok_and(|m| m.is_dir()) {
        return false;
    }
    let pid_text = root.read(PIDFILE).ok().flatten().unwrap_or_default();
    let pid = uc::trim(&pid_text);
    !pid.is_empty()
        && pid.bytes().all(|b| b.is_ascii_digit())
        && root.exists(format!("/proc/{pid}"))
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

async fn is_running(bus: &Bus) -> bool {
    let Ok(r) = bus
        .call_with_timeout::<_, Value>(
            "service",
            "list",
            &json!({ "name": "banip" }),
            Duration::from_secs(5),
        )
        .await
    else {
        return false;
    };
    r.get("banip")
        .and_then(|b| b.get("instances"))
        .and_then(Value::as_object)
        .is_some_and(|inst| {
            inst.values()
                .any(|i| i.get("running").and_then(Value::as_bool) == Some(true))
        })
}

/// `after(ver, from, back, rollback)`.
#[allow(
    clippy::too_many_arguments,
    reason = "explicit hook inputs and test timing"
)]
pub async fn after<R: Runner + 'static>(
    banip: &Banip<R>,
    bus: &Bus,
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
        let _ = banip
            .succeeds(
                Cmd::new(INIT)
                    .arg("restart")
                    .timeout(Duration::from_secs(60)),
            )
            .await;
        tokio::time::sleep(timing.settle).await;
        let _ = run_ended(&banip.root, timing.wait, timing.poll).await;
        if !is_running(bus).await {
            out.push("banIP isn't running after its restart".to_owned());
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
        mkdir_mode(&banip.root, "/etc/milkflint", 0o755);
        save_to(&banip.root, INSTALLED, &[("version", format!("{ver}\n"))]);
    }
    true
}

fn parse_bool(s: &str) -> bool {
    matches!(s, "true" | "1")
}

/// Runs one hook function (`before`, `settings_ok`, or `after`).
#[allow(
    clippy::too_many_arguments,
    reason = "explicit hook inputs and test timing"
)]
pub async fn dispatch<R: Runner + 'static>(
    banip: &Banip<R>,
    bus: Option<&Bus>,
    timing: Timing,
    func: &str,
    ver: &str,
    from: Option<&str>,
    back: bool,
    rollback: bool,
    out: &mut impl Write,
) -> u8 {
    let mut lines = Vec::new();
    let ok = match func {
        "before" => before(banip, ver, from, back),
        "settings_ok" => true,
        "after" => {
            if let Some(b) = bus {
                after(banip, b, timing, ver, from, back, rollback, &mut lines).await
            } else {
                let b = Bus::start(Vec::new());
                let res = after(banip, &b, timing, ver, from, back, rollback, &mut lines).await;
                b.stop();
                res
            }
        }
        _ => return 2,
    };
    for line in lines {
        drop(writeln!(out, "{line}"));
    }
    u8::from(!ok)
}

/// CLI entry point for `/usr/libexec/milkflint/pkg-update.d/banip`.
///
/// Usage: `banip <before|settings_ok|after> <ver> [from] [back] [rollback]`
pub fn main(args: &[OsString], out: &mut impl Write) -> u8 {
    let arg = |i: usize| {
        args.get(i)
            .map_or_else(String::new, |a| a.to_string_lossy().into_owned())
    };
    let (func, ver, from_s, back_s, roll_s) = (arg(0), arg(1), arg(2), arg(3), arg(4));
    if func.is_empty() || ver.is_empty() {
        return 2;
    }
    let from = (!from_s.is_empty() && from_s != "-").then_some(from_s.as_str());
    let back = parse_bool(&back_s);
    let rollback = parse_bool(&roll_s);
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 1;
    };
    let banip = Banip::new(Root::system(), SystemRunner, Arc::new(SystemClock));
    rt.block_on(dispatch(
        &banip,
        None,
        Timing::default(),
        &func,
        &ver,
        from,
        back,
        rollback,
        out,
    ))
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
    use milkflint_sys::{FakeClock, FakeRunner, Output};
    use milkflint_ubus::testing::FakeUbusd;
    use milkflint_ubus::{ArgType, HandlerError, Object, Policy};

    const SERVICE_LIST: &Policy = &[("name", ArgType::String)];

    use super::*;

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
        let banip = Banip::new(root, runner, Arc::new(FakeClock::new(1000)));
        (dir, banip)
    }

    #[test]
    fn dir_for_rejects_paths() {
        assert_eq!(
            dir_for(Some("1.9.1-r1000")),
            Some(format!("{SNAPSHOTS}/1.9.1-r1000"))
        );
        for bad in [None, Some(""), Some("../evil"), Some("a/b"), Some("x\0y")] {
            assert_eq!(dir_for(bad), None, "{bad:?}");
        }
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
        let fake = FakeUbusd::start().unwrap();
        let client = Bus::start_at(fake.path(), Vec::new());
        client.connected(Duration::from_secs(5)).await.unwrap();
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
                &client,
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
                &client,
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
        client.stop();
    }

    #[tokio::test]
    async fn after_restarts_and_checks_procd_running() {
        let fake = FakeUbusd::start().unwrap();
        let svc = Object::new("service").method("list", SERVICE_LIST, |_c, _a: Value| async {
            Ok::<_, HandlerError>(json!({
                "banip": { "instances": { "instance1": { "running": true } } }
            }))
        });
        let server = Bus::start_at(fake.path(), vec![svc]);
        server.connected(Duration::from_secs(5)).await.unwrap();
        let client = Bus::start_at(fake.path(), Vec::new());
        client.connected(Duration::from_secs(5)).await.unwrap();

        let (_d, banip) = setup(FakeRunner::new().answer(INIT, Output::ok("")));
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
                &client,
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

        // When procd says not running, after() fails.
        server.stop();
        let stopped_svc =
            Object::new("service").method("list", SERVICE_LIST, |_c, _a: Value| async {
                Ok::<_, HandlerError>(json!({ "banip": { "instances": {} } }))
            });
        let fake2 = FakeUbusd::start().unwrap();
        let server2 = Bus::start_at(fake2.path(), vec![stopped_svc]);
        server2.connected(Duration::from_secs(5)).await.unwrap();
        let client2 = Bus::start_at(fake2.path(), Vec::new());
        client2.connected(Duration::from_secs(5)).await.unwrap();
        out.clear();
        assert!(
            !after(
                &banip,
                &client2,
                fast(),
                "0.1-r1009",
                Some("0.1-r1008"),
                false,
                false,
                &mut out
            )
            .await
        );
        assert!(out.iter().any(|l| l.contains("isn't running")));
        client.stop();
        client2.stop();
        server2.stop();
    }
}
