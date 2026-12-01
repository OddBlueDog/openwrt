//! AdGuard Home's package-updater hooks (`/usr/libexec/milkflint/pkg-update.d/adguardhome`).
//!
//! Replaces `features/adguardhome/bin/pkg-update.d/adguardhome.uc` and
//! `adguardhome.uc`'s `SCHEMA_STEP_DOWN`, `check_config`, and
//! `settings_for_installed`.
//!
//! - `before`: pauses the monitor's DNS redirect (so dnsmasq answers while
//!   AdGuard Home restarts) and snapshots the current version's YAML under
//!   `/etc/milkflint/adguardhome-snapshots/<version>.yaml` (keeping the last
//!   two versions plus the target).
//! - `settings_ok`: on a downgrade or rollback, restores the snapshot (on
//!   rollback) or checks the config with `AdGuardHome --check-config`,
//!   stepping `schema_version` down through [`SCHEMA_STEP_DOWN`] if needed.
//! - `after`: restarts AdGuard Home if enabled and leaves a 1-second pause
//!   trace so the monitor sees the update.

use std::ffi::OsString;
use std::io::Write;
use std::os::unix::fs::MetadataExt as _;
use std::time::Duration;

use milkflint_core::uc;
use milkflint_sys::{Cmd, Root, Runner};

use super::model::{AGH_INIT, BIN, CONFIG, PAUSE, TABLE};
use super::service::{Env, RUN};
use super::yaml;

/// Where per-version snapshots of `AdGuardHome.yaml` are kept.
pub const SNAPSHOTS: &str = "/etc/milkflint/adguardhome-snapshots";
/// How many older snapshots to keep (including the one just made).
const KEEP: usize = 2;

/// Schema versions a step down from which changes nothing in MilkFlint's
/// settings:
/// - `35` (1.0.0): hosts files off, only for `--no-etc-hosts`, which
///   MilkFlint's init never passes.
pub const SCHEMA_STEP_DOWN: &[(u32, u32)] = &[(35, 34)];

/// A version's snapshot path: rejects anything path-like or containing NUL.
pub fn snapshot_of(ver: Option<&str>) -> Option<String> {
    let ver = ver.filter(|v| !v.is_empty() && !v.contains(['/', '\0']) && !v.contains(".."))?;
    Some(format!("{SNAPSHOTS}/{ver}.yaml"))
}

/// Drops the oldest snapshots, keeping `KEEP - 1` others besides `current`
/// and `target`.
fn prune(root: &Root, current: Option<&str>, target: &str) {
    let cur_file = current.map(|c| format!("{c}.yaml"));
    let tgt_file = format!("{target}.yaml");
    let dir = root.path(SNAPSHOTS);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    let mut found: Vec<(String, i64)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if cur_file.as_deref() == Some(name.as_str()) || name == tgt_file {
            continue;
        }
        if let Ok(meta) = std::fs::metadata(entry.path())
            && meta.is_file()
        {
            found.push((name, meta.mtime()));
        }
    }
    found.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for (name, _) in found.iter().skip(KEEP.saturating_sub(1)) {
        drop(std::fs::remove_file(dir.join(name)));
    }
}

async fn write_config<R: Runner>(env: &Env<R>, text: &str) {
    let _ = env.write_atomic(CONFIG, text, 0o600);
    env.run("/bin/chown", &["adguardhome:adguardhome", CONFIG])
        .await;
}

/// Checks `text` with `AdGuardHome --check-config` in a temporary directory
/// (so AdGuard Home never mutates the live file). Returns `None` if accepted,
/// or the trimmed output / exit status on error.
pub async fn check_config<R: Runner>(env: &Env<R>, text: &str) -> Option<String> {
    let token = Env::<R>::random_token(12);
    let dir_rel = format!("/tmp/milkflint-agh-check.{token}");
    let dir_path = env.root.path(&dir_rel);
    if std::fs::DirBuilder::new()
        .create(&dir_path)
        .and_then(|()| {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&dir_path, std::fs::Permissions::from_mode(0o700))
        })
        .is_err()
    {
        drop(std::fs::remove_dir_all(&dir_path));
        return Some("no folder for the check".to_owned());
    }
    let conf_rel = format!("{dir_rel}/AdGuardHome.yaml");
    let conf_path = env.root.path(&conf_rel);
    let res = if env.write_atomic(&conf_rel, text, 0o600) {
        let cmd = Cmd::new(BIN)
            .args(["--check-config", "--no-check-update", "-c"])
            .arg(&conf_path)
            .arg("-w")
            .arg(&dir_path)
            .merge_stderr()
            .timeout(Duration::from_secs(60));
        match env.runner.run(cmd).await {
            Ok(o) if o.code == Some(0) => None,
            Ok(o) => {
                let msg = uc::trim(&o.stdout_text()).to_owned();
                if msg.is_empty() {
                    let code = o
                        .code
                        .unwrap_or_else(|| o.signal.map_or(-1, i32::saturating_neg));
                    Some(format!("exit {code}"))
                } else {
                    Some(msg)
                }
            }
            Err(_) => Some("exit -1".to_owned()),
        }
    } else {
        Some("the settings could not be copied".to_owned())
    };
    drop(std::fs::remove_dir_all(&dir_path));
    res
}

/// Extracts `N` from `"unknown current schema version N"`.
fn unknown_schema(err: &str) -> Option<u32> {
    let rest = err.split("unknown current schema version ").nth(1)?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse().ok()
}

/// Returns settings accepted by the installed AdGuard Home (stepping down
/// through [`SCHEMA_STEP_DOWN`] if needed), or `None` with diagnostics pushed
/// into `why`.
pub async fn settings_for_installed<R: Runner>(
    env: &Env<R>,
    mut text: String,
    why: &mut Vec<String>,
) -> Option<String> {
    for _ in 0..8_u8 {
        let Some(err) = check_config(env, &text).await else {
            return Some(text);
        };
        let step = unknown_schema(&err).and_then(|from| {
            SCHEMA_STEP_DOWN
                .iter()
                .find(|(f, _)| *f == from)
                .map(|(_, to)| (from, *to))
        });
        let Some((from, to)) = step else {
            why.push(err);
            return None;
        };
        why.push(format!("settings format {from} taken back to {to}"));
        let Some(next) = yaml::set(&text, "schema_version", &yaml::Repl::Raw(to.to_string()))
        else {
            why.push("its schema_version could not be set".to_owned());
            return None;
        };
        text = next;
    }
    why.push("too many format steps".to_owned());
    None
}

/// `before(ver, from, back)`: pauses the redirect and snapshots current YAML.
pub async fn before<R: Runner>(env: &Env<R>, ver: &str, from: Option<&str>, _back: bool) -> bool {
    drop(std::fs::create_dir_all(env.root.path(RUN)));
    let _ = env.write_atomic(PAUSE, &env.now().saturating_add(300).to_string(), 0o644);
    env.run("/usr/sbin/nft", &["delete", "table", "inet", TABLE])
        .await;
    let cur = from
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| milkflint_sys::pkgdb::apk_version(&env.root, "adguardhome"));
    if let (Some(text), Some(kept)) = (env.read(CONFIG), snapshot_of(cur.as_deref())) {
        drop(std::fs::create_dir_all(env.root.path("/etc/milkflint")));
        env.mkdir(SNAPSHOTS, 0o700);
        let _ = env.write_atomic(&kept, &text, 0o600);
        prune(&env.root, cur.as_deref(), ver);
    }
    true
}

/// `settings_ok(ver, from, back, rollback)`: ensures the installed version
/// can read `AdGuardHome.yaml`, restoring its snapshot on rollback or
/// stepping `schema_version` down on a downgrade.
pub async fn settings_ok<R: Runner>(
    env: &Env<R>,
    ver: &str,
    _from: Option<&str>,
    back: bool,
    rollback: bool,
    why: &mut Vec<String>,
) -> bool {
    if (!back && !rollback) || env.read(CONFIG).is_none() {
        return true;
    }
    env.run(AGH_INIT, &["stop"]).await;
    if rollback && let Some(kept) = snapshot_of(Some(ver)).and_then(|p| env.read(&p)) {
        write_config(env, &kept).await;
        why.push(format!("AdGuard Home {ver}'s own settings put back"));
        return true;
    }
    let Some(text) = env.read(CONFIG) else {
        return true;
    };
    let fixed = settings_for_installed(env, text.clone(), why).await;
    if let Some(ref f) = fixed
        && f != &text
    {
        write_config(env, f).await;
    }
    fixed.is_some()
}

/// `after(ver, from, back, rollback)`: restarts AdGuard Home if enabled and
/// leaves a 1-second pause trace.
pub async fn after<R: Runner>(
    env: &Env<R>,
    _ver: &str,
    _from: Option<&str>,
    _back: bool,
    _rollback: bool,
) -> bool {
    if env.enabled() {
        env.run(AGH_INIT, &["restart"]).await;
    }
    drop(std::fs::create_dir_all(env.root.path(RUN)));
    let _ = env.write_atomic(PAUSE, &env.now().saturating_add(1).to_string(), 0o644);
    true
}

fn parse_bool(s: &str) -> bool {
    matches!(s, "true" | "1")
}

/// Runs one hook function against `env`, writing any diagnostic lines to `out`.
pub async fn dispatch<R: Runner>(
    env: &Env<R>,
    func: &str,
    ver: &str,
    from: Option<&str>,
    back: bool,
    rollback: bool,
    out: &mut impl Write,
) -> u8 {
    let mut lines = Vec::new();
    let ok = match func {
        "before" => before(env, ver, from, back).await,
        "settings_ok" => settings_ok(env, ver, from, back, rollback, &mut lines).await,
        "after" => after(env, ver, from, back, rollback).await,
        _ => return 2,
    };
    for line in lines {
        drop(writeln!(out, "{line}"));
    }
    u8::from(!ok)
}

/// CLI entry point for `/usr/libexec/milkflint/pkg-update.d/adguardhome`.
///
/// Usage: `adguardhome <before|settings_ok|after> <ver> [from] [back] [rollback]`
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
    rt.block_on(dispatch(
        &Env::system(),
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
    use std::net::SocketAddr;
    use std::sync::Arc;

    use milkflint_sys::{FakeClock, FakeRunner, Output};

    use super::*;

    fn test_env(runner: FakeRunner) -> (tempfile::TempDir, Env<FakeRunner>) {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path("/tmp")).unwrap();
        std::fs::create_dir_all(root.path("/etc/adguardhome")).unwrap();
        std::fs::create_dir_all(root.path("/etc/config")).unwrap();
        let env = Env {
            root,
            runner: Arc::new(runner),
            clock: Arc::new(FakeClock::new(1000)),
            web: None,
            dns: SocketAddr::from(([127, 0, 0, 1], 3053)),
        };
        (dir, env)
    }

    #[test]
    fn snapshot_rejects_paths() {
        assert_eq!(
            snapshot_of(Some("1.0.0-r1")),
            Some(format!("{SNAPSHOTS}/1.0.0-r1.yaml"))
        );
        for bad in [None, Some(""), Some("../evil"), Some("a/b"), Some("1\0x")] {
            assert_eq!(snapshot_of(bad), None, "{bad:?}");
        }
    }

    #[tokio::test]
    async fn before_snapshots_and_prunes() {
        let (_d, env) = test_env(FakeRunner::new().answer("/usr/sbin/nft", Output::ok("")));
        std::fs::write(env.root.path(CONFIG), "schema_version: 34\n").unwrap();

        assert!(before(&env, "1.0.1-r1", Some("1.0.0-r1"), false).await);
        assert_eq!(env.read(PAUSE).as_deref(), Some("1300"));
        assert_eq!(
            env.read(&format!("{SNAPSHOTS}/1.0.0-r1.yaml")).as_deref(),
            Some("schema_version: 34\n")
        );

        // Two more upgrades: oldest non-target snapshot is pruned.
        assert!(before(&env, "1.0.2-r1", Some("1.0.1-r1"), false).await);
        assert!(before(&env, "1.0.3-r1", Some("1.0.2-r1"), false).await);
        let mut kept: Vec<String> = std::fs::read_dir(env.root.path(SNAPSHOTS))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        kept.sort();
        assert_eq!(kept.len(), 2);
        assert!(kept.contains(&"1.0.2-r1.yaml".to_owned()));
    }

    #[tokio::test]
    async fn settings_ok_steps_down_schema_and_restores_rollback() {
        let runner = FakeRunner::new()
            .answer("/etc/init.d/adguardhome", Output::ok(""))
            .answer(
                BIN,
                Output {
                    code: Some(1),
                    stdout: b"unknown current schema version 35\n".to_vec(),
                    ..Output::default()
                },
            )
            .answer(BIN, Output::ok(""))
            .answer("/bin/chown", Output::ok(""))
            .answer("/etc/init.d/adguardhome", Output::ok(""))
            .answer(
                BIN,
                Output {
                    code: Some(1),
                    stdout: b"unknown current schema version 99\n".to_vec(),
                    ..Output::default()
                },
            )
            .answer("/etc/init.d/adguardhome", Output::ok(""))
            .answer("/bin/chown", Output::ok(""));
        let (_d, env) = test_env(runner);
        std::fs::write(env.root.path(CONFIG), "schema_version: 35\n").unwrap();

        // Not going back, not rollback: no-op
        let mut why = Vec::new();
        assert!(settings_ok(&env, "1.0.1-r1", Some("1.0.0-r1"), false, false, &mut why).await);
        assert_eq!(why, Vec::<String>::new());

        // Downgrade steps 35 -> 34
        assert!(settings_ok(&env, "1.0.0-r1", Some("1.0.1-r1"), true, false, &mut why).await);
        assert_eq!(why, ["settings format 35 taken back to 34"]);
        assert_eq!(env.read(CONFIG).as_deref(), Some("schema_version: 34\n"));

        // Unknown schema 99 fails
        std::fs::write(env.root.path(CONFIG), "schema_version: 99\n").unwrap();
        why.clear();
        assert!(!settings_ok(&env, "1.0.0-r1", Some("2.0.0-r1"), true, false, &mut why).await);
        assert!(why[0].contains("unknown current schema version 99"));

        // Rollback restores saved snapshot
        env.mkdir("/etc/milkflint", 0o755);
        env.mkdir(SNAPSHOTS, 0o700);
        assert!(env.write_atomic(
            &format!("{SNAPSHOTS}/1.0.0-r1.yaml"),
            "schema_version: 34\n# kept\n",
            0o600,
        ));
        why.clear();
        assert!(settings_ok(&env, "1.0.0-r1", Some("2.0.0-r1"), true, true, &mut why).await);
        assert_eq!(why, ["AdGuard Home 1.0.0-r1's own settings put back"]);
        assert_eq!(
            env.read(CONFIG).as_deref(),
            Some("schema_version: 34\n# kept\n")
        );

        // No temp check dirs left behind
        let leftovers: Vec<_> = std::fs::read_dir(env.root.path("/tmp"))
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("milkflint-agh-check.")
            })
            .collect();
        assert!(leftovers.is_empty());
    }

    #[tokio::test]
    async fn after_restarts_only_when_enabled() {
        let (_d, env) =
            test_env(FakeRunner::new().answer("/etc/init.d/adguardhome", Output::ok("")));
        assert!(after(&env, "1.0.0-r1", None, false, false).await);
        assert_eq!(env.runner.seen().len(), 0);
        assert_eq!(env.read(PAUSE).as_deref(), Some("1001"));

        std::fs::write(
            env.root.path("/etc/config/adguardhome"),
            "config adguardhome 'config'\n\toption enabled '1'\n",
        )
        .unwrap();
        assert!(after(&env, "1.0.0-r1", None, false, false).await);
        assert_eq!(
            env.runner.seen()[0].display(),
            "/etc/init.d/adguardhome restart"
        );
    }
}
