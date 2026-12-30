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
use std::os::unix::fs::DirBuilderExt as _;
use std::path::Path;
use std::time::Duration;

use milkflint_core::uc;
use milkflint_sys::{Cmd, Runner, block_on};

use super::model::{AGH_INIT, BIN, CONFIG, PAUSE, PAUSE_MAX_S, TABLE};
use super::service::{Env, RUN};
use super::yaml;
use crate::pkg_hook::{self, Asked};

/// Where per-version snapshots of `AdGuardHome.yaml` are kept.
pub const SNAPSHOTS: &str = "/etc/milkflint/adguardhome-snapshots";
/// Schema versions a step down from which changes nothing in MilkFlint's
/// settings:
/// - `35` (1.0.0): hosts files off, only for `--no-etc-hosts`, which
///   MilkFlint's init never passes.
pub const SCHEMA_STEP_DOWN: &[(u32, u32)] = &[(35, 34)];

fn snapshot_of(ver: Option<&str>) -> Option<String> {
    pkg_hook::kept_in(SNAPSHOTS, ver).map(|path| format!("{path}.yaml"))
}

/// Writes its settings; when they can't be, `why` says so.
async fn write_config<R: Runner>(env: &Env<R>, text: &str, why: &mut Vec<String>) -> bool {
    if !env.write_atomic(CONFIG, text, 0o600) {
        why.push("its settings could not be written".to_owned());
        return false;
    }
    env.run("/bin/chown", &["adguardhome:adguardhome", CONFIG])
        .await;
    true
}

/// Checks `text` with `AdGuardHome --check-config` in a temporary directory
/// (so AdGuard Home never mutates the live file). Returns `None` if accepted,
/// or the trimmed output / exit status on error.
pub async fn check_config<R: Runner>(env: &Env<R>, text: &str) -> Option<String> {
    let token = Env::<R>::random_token(12);
    let dir_rel = format!("/tmp/milkflint-agh-check.{token}");
    let dir_path = env.root.path(&dir_rel);
    let conf_rel = format!("{dir_rel}/AdGuardHome.yaml");
    let conf_path = env.root.path(&conf_rel);
    let copied = std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir_path)
        .map_err(|_| "no folder for the check")
        .and_then(|()| {
            let copied = env.write_atomic(&conf_rel, text, 0o600);
            copied.ok_or("the settings could not be copied")
        });
    let res = match copied {
        Err(why) => Some(why.to_owned()),
        Ok(()) => refusal(env, &conf_path, &dir_path).await,
    };
    drop(std::fs::remove_dir_all(&dir_path));
    res
}

/// What AdGuard Home says against the settings at `conf`, checked in `dir`:
/// its output, else its exit status.
async fn refusal<R: Runner>(env: &Env<R>, conf: &Path, dir: &Path) -> Option<String> {
    let cmd = Cmd::new(BIN)
        .args(["--check-config", "--no-check-update", "-c"])
        .arg(conf)
        .arg("-w")
        .arg(dir)
        .merge_stderr()
        .timeout(Duration::from_secs(60));
    let Ok(out) = env.runner.run(cmd).await else {
        return Some("exit -1".to_owned());
    };
    if out.code == Some(0) {
        return None;
    }
    let said = uc::trim(&out.stdout_text()).to_owned();
    if !said.is_empty() {
        return Some(said);
    }
    let killed = || out.signal.map_or(-1, i32::saturating_neg);
    Some(format!("exit {}", out.code.unwrap_or_else(killed)))
}

/// Extracts `N` from `"unknown current schema version N"`.
fn unknown_schema(err: &str) -> Option<u32> {
    let rest = err.split("unknown current schema version ").nth(1)?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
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

/// `before`: pauses the redirect and snapshots the current YAML; `false` when
/// that can't be, without which there is no way back.
pub async fn before<R: Runner>(env: &Env<R>, ver: &str, from: Option<&str>) -> bool {
    drop(std::fs::create_dir_all(env.root.path(RUN)));
    let _ = env.write_atomic(
        PAUSE,
        &env.now().saturating_add(PAUSE_MAX_S.into()).to_string(),
        0o644,
    );
    env.run("/usr/sbin/nft", &["delete", "table", "inet", TABLE])
        .await;
    super::release_dns(&env.root).await;
    let cur = from
        .map(str::to_owned)
        .or_else(|| milkflint_sys::pkgdb::apk_version(&env.root, "adguardhome"));
    if let (Some(text), Some(kept)) = (env.root.read_lossy(CONFIG), snapshot_of(cur.as_deref())) {
        drop(std::fs::create_dir_all(env.root.path("/etc/milkflint")));
        env.root.mkdir(SNAPSHOTS, 0o700);
        if !env.write_atomic(&kept, &text, 0o600) {
            // one from an earlier update holds older settings
            env.root.remove(&kept);
            return false;
        }
        let spare = [
            format!("{}.yaml", cur.unwrap_or_default()),
            format!("{ver}.yaml"),
        ];
        for old in pkg_hook::outdated(&env.root, SNAPSHOTS, &[&spare[0], &spare[1]]) {
            env.root.remove(format!("{SNAPSHOTS}/{old}"));
        }
    }
    true
}

/// `settings_ok`: ensures the installed version
/// can read `AdGuardHome.yaml`, restoring its snapshot on rollback or
/// stepping `schema_version` down on a downgrade.
pub async fn settings_ok<R: Runner>(
    env: &Env<R>,
    ver: &str,
    back: bool,
    rollback: bool,
    why: &mut Vec<String>,
) -> bool {
    if (!back && !rollback) || env.root.read_lossy(CONFIG).is_none() {
        return true;
    }
    env.run(AGH_INIT, &["stop"]).await;
    if rollback && let Some(kept) = snapshot_of(Some(ver)).and_then(|p| env.root.read_lossy(&p)) {
        let written = write_config(env, &kept, why).await;
        if written {
            why.push(format!("AdGuard Home {ver}'s own settings put back"));
        }
        return written;
    }
    let Some(text) = env.root.read_lossy(CONFIG) else {
        return true;
    };
    match settings_for_installed(env, text.clone(), why).await {
        Some(fixed) => fixed == text || write_config(env, &fixed, why).await,
        None => false,
    }
}

/// `after`: restarts AdGuard Home if enabled and leaves a 1-second pause
/// trace; `false` when it couldn't be restarted.
pub async fn after<R: Runner>(env: &Env<R>) -> bool {
    let restarted = !env.enabled() || env.exec(AGH_INIT, &["restart"]).await;
    drop(std::fs::create_dir_all(env.root.path(RUN)));
    let _ = env.write_atomic(PAUSE, &env.now().saturating_add(1).to_string(), 0o644);
    restarted
}

/// Runs one hook function against `env`, writing any diagnostic lines to `out`.
pub async fn dispatch<R: Runner>(env: &Env<R>, asked: &Asked, out: &mut impl Write) -> u8 {
    let mut lines = Vec::new();
    let mut ok = true;
    match asked.func.as_str() {
        "before" => {
            ok = before(env, &asked.ver, asked.from.as_deref()).await;
            if !ok {
                lines.push("its settings could not be kept".to_owned());
            }
        }
        "settings_ok" => {
            ok = settings_ok(env, &asked.ver, asked.back, asked.rollback, &mut lines).await;
        }
        // only said: the update is made, and the updater would undo it
        "after" => {
            if !after(env).await {
                lines.push("AdGuard Home could not be started again".to_owned());
            }
        }
        _ => return 2,
    }
    for line in lines {
        drop(writeln!(out, "{line}"));
    }
    u8::from(!ok)
}

/// `/usr/libexec/milkflint/pkg-update.d/adguardhome` (its arguments: [`Asked`]).
pub fn main(args: &[OsString], out: &mut impl Write) -> u8 {
    Asked::new(args).map_or(2, |asked| {
        block_on(dispatch(&Env::system(), &asked, out)).unwrap_or(1)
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
    use std::net::SocketAddr;

    use milkflint_sys::{FakeClock, FakeRunner, Host, Output, Root};

    use super::*;
    use crate::tests::{Doing, full_flash};

    fn test_env(runner: FakeRunner) -> (tempfile::TempDir, Env<FakeRunner>) {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        std::fs::create_dir_all(root.path("/tmp")).unwrap();
        std::fs::create_dir_all(root.path("/etc/adguardhome")).unwrap();
        std::fs::create_dir_all(root.path("/etc/config")).unwrap();
        let env = Env {
            host: Host::new(root, runner, FakeClock::new(1000)),
            web: None,
            dns: SocketAddr::from(([127, 0, 0, 1], 3053)),
        };
        (dir, env)
    }

    #[tokio::test]
    async fn before_snapshots_and_prunes() {
        let (_d, env) = test_env(FakeRunner::new().answer("/usr/sbin/nft", Output::ok("")));
        std::fs::write(env.root.path(CONFIG), "schema_version: 34\n").unwrap();

        assert!(before(&env, "1.0.1-r1", Some("1.0.0-r1")).await);
        assert_eq!(env.root.read_lossy(PAUSE).as_deref(), Some("1300"));
        assert_eq!(
            env.root
                .read_lossy(format!("{SNAPSHOTS}/1.0.0-r1.yaml"))
                .as_deref(),
            Some("schema_version: 34\n")
        );

        // Two more upgrades: oldest non-target snapshot is pruned.
        assert!(before(&env, "1.0.2-r1", Some("1.0.1-r1")).await);
        assert!(before(&env, "1.0.3-r1", Some("1.0.2-r1")).await);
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
        assert!(settings_ok(&env, "1.0.1-r1", false, false, &mut why).await);
        assert_eq!(why, Vec::<String>::new());

        // Downgrade steps 35 -> 34
        assert!(settings_ok(&env, "1.0.0-r1", true, false, &mut why).await);
        assert_eq!(why, ["settings format 35 taken back to 34"]);
        assert_eq!(
            env.root.read_lossy(CONFIG).as_deref(),
            Some("schema_version: 34\n")
        );

        // Unknown schema 99 fails
        std::fs::write(env.root.path(CONFIG), "schema_version: 99\n").unwrap();
        why.clear();
        assert!(!settings_ok(&env, "1.0.0-r1", true, false, &mut why).await);
        assert!(why[0].contains("unknown current schema version 99"));

        // Rollback restores saved snapshot
        env.root.mkdir("/etc/milkflint", 0o755);
        env.root.mkdir(SNAPSHOTS, 0o700);
        assert!(env.write_atomic(
            &format!("{SNAPSHOTS}/1.0.0-r1.yaml"),
            "schema_version: 34\n# kept\n",
            0o600,
        ));
        why.clear();
        assert!(settings_ok(&env, "1.0.0-r1", true, true, &mut why).await);
        assert_eq!(why, ["AdGuard Home 1.0.0-r1's own settings put back"]);
        assert_eq!(
            env.root.read_lossy(CONFIG).as_deref(),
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

    /// The flash is full as the settings go back: the updater is told, so
    /// its log says so instead of "put back" with a version that then can't
    /// read what is there.
    #[tokio::test]
    async fn settings_that_cannot_be_written_are_no() {
        for rollback in [true, false] {
            let (_d, env) = test_env(FakeRunner::new());
            std::fs::write(env.root.path(CONFIG), "schema_version: 35\n").unwrap();
            env.root.mkdir_all(SNAPSHOTS);
            assert!(env.write_atomic(
                &format!("{SNAPSHOTS}/1.0.0-r1.yaml"),
                "schema_version: 34\n",
                0o600,
            ));
            let folder = env.root.path("/etc/adguardhome");
            let full = move |_: &Cmd| {
                // a file where the folder should be: no write can work
                drop(std::fs::remove_dir_all(&folder));
                drop(std::fs::write(&folder, ""));
            };
            let old = Output {
                stdout: b"unknown current schema version 35".to_vec(),
                ..Output::failed(1, "")
            };
            let fake = FakeRunner::new()
                .answer(BIN, old)
                .answer(BIN, Output::ok(""));
            let when = if rollback { "/etc/init.d" } else { BIN };
            let env = Env {
                host: Host::new(
                    env.root.clone(),
                    Doing::new(fake).on(when, full),
                    FakeClock::new(1000),
                ),
                web: None,
                dns: env.dns,
            };
            let mut why = Vec::new();
            assert!(!settings_ok(&env, "1.0.0-r1", true, rollback, &mut why).await);
            assert_eq!(
                why.last().map(String::as_str),
                Some("its settings could not be written")
            );
        }
    }

    #[tokio::test]
    async fn after_restarts_only_when_enabled() {
        let (_d, env) =
            test_env(FakeRunner::new().answer("/etc/init.d/adguardhome", Output::ok("")));
        assert!(after(&env).await);
        assert_eq!(env.runner.seen().len(), 0);
        assert_eq!(env.root.read_lossy(PAUSE).as_deref(), Some("1001"));

        std::fs::write(
            env.root.path("/etc/config/adguardhome"),
            "config adguardhome 'config'\n\toption enabled '1'\n",
        )
        .unwrap();
        assert!(after(&env).await);
        assert_eq!(
            env.runner.seen()[0].display(),
            "/etc/init.d/adguardhome restart"
        );
    }

    /// A full flash: without its settings kept there's no way back, so the
    /// update isn't made, and an old copy from an earlier update isn't
    /// mistaken for them.
    #[tokio::test]
    async fn settings_that_cannot_be_kept_stop_the_update() {
        let (_d, env) = test_env(FakeRunner::new().answer("/usr/bin/AdGuardHome", Output::ok("")));
        let kept = snapshot_of(Some("1.0")).unwrap();
        env.root.mkdir_all(SNAPSHOTS);
        env.root.write_atomic(&kept, b"old: 1\n", 0o600).unwrap();
        env.root.write_atomic(CONFIG, b"new: 1\n", 0o600).unwrap();
        full_flash(&env.root, &kept);
        let ask = |func: &str, ver: &str, from: &str, rollback| Asked {
            func: func.into(),
            ver: ver.into(),
            from: Some(from.into()),
            back: false,
            rollback,
        };
        let mut out = Vec::new();
        let code = dispatch(&env, &ask("before", "1.1", "1.0", false), &mut out).await;
        assert_eq!(code, 1);
        // the updater goes back to 1.0, which is still there
        let code = dispatch(&env, &ask("settings_ok", "1.0", "1.0", true), &mut out).await;
        assert_eq!(code, 0);
        assert_eq!(env.root.read_or_empty(CONFIG), "new: 1\n");
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "its settings could not be kept\n"
        );
    }

    /// What AdGuard Home says against the settings, or why it wasn't asked.
    #[tokio::test]
    async fn a_check_that_fails_says_why() {
        let silent = |code: Option<i32>, signal: Option<i32>| Output {
            code,
            signal,
            ..Output::default()
        };
        for (answer, why) in [
            (Some(Output::ok("fine")), None),
            (Some(silent(Some(3), None)), Some("exit 3")),
            (Some(silent(None, Some(9))), Some("exit -9")),
            (Some(silent(None, None)), Some("exit -1")),
            // it can't be started
            (None, Some("exit -1")),
        ] {
            let runner = answer
                .into_iter()
                .fold(FakeRunner::new(), |r, a| r.answer(BIN, a));
            let (_d, env) = test_env(runner);
            assert_eq!(check_config(&env, "a: 1\n").await.as_deref(), why);
            assert_eq!(env.root.list("/tmp"), Vec::<String>::new());
        }
        let (_d, env) = test_env(FakeRunner::new());
        std::fs::remove_dir(env.root.path("/tmp")).unwrap();
        let why = check_config(&env, "a: 1\n").await;
        assert_eq!(why.as_deref(), Some("no folder for the check"));
        assert_eq!(env.runner.seen().len(), 0);
    }

    /// Settings whose format can't be taken back stay as they are.
    #[tokio::test]
    async fn a_format_that_cannot_be_taken_back_is_left() {
        let refused = || Output {
            stdout: b"unknown current schema version 35".to_vec(),
            ..Output::failed(1, "")
        };
        let same = "settings format 35 taken back to 34";
        // it says the same of every one; the reading stops before its place
        for (text, answers, why) in [
            ("schema_version: 35\n", 8, "too many format steps"),
            ("a: 1\n\t: [\n", 1, "its schema_version could not be set"),
        ] {
            let runner = (0..answers).fold(FakeRunner::new(), |r, _| r.answer(BIN, refused()));
            let (_d, env) = test_env(runner);
            env.root
                .write_atomic(CONFIG, text.as_bytes(), 0o600)
                .unwrap();
            let mut said = Vec::new();
            assert!(!settings_ok(&env, "1.0.0-r1", true, false, &mut said).await);
            assert_eq!(said.pop().as_deref(), Some(why));
            assert_eq!(said, vec![same; answers]);
            assert_eq!(env.root.read_or_empty(CONFIG), text);
        }
    }

    #[tokio::test]
    async fn after_an_update_it_runs_again() {
        let runner = FakeRunner::new()
            .answer(AGH_INIT, Output::ok(""))
            .answer(AGH_INIT, Output::failed(1, ""));
        let (_d, env) = test_env(runner);
        let on = b"config adguardhome 'config'\n\toption enabled '1'\n";
        env.root
            .write_atomic("/etc/config/adguardhome", on, 0o644)
            .unwrap();
        let asked = Asked {
            func: "after".into(),
            ver: "1.0".into(),
            from: None,
            back: false,
            rollback: false,
        };
        let mut out = Vec::new();
        assert_eq!(dispatch(&env, &asked, &mut out).await, 0);
        assert_eq!(out, b"");
        assert_eq!(env.runner.seen().len(), 1);
        // it doesn't: the update is made all the same, and the log says so
        assert_eq!(dispatch(&env, &asked, &mut out).await, 0);
        assert_eq!(out, b"AdGuard Home could not be started again\n");
        // its settings gone as it stopped: nothing to check
        env.root.write_atomic(CONFIG, b"a: 1\n", 0o600).unwrap();
        let gone = env.root.clone();
        let env = Env {
            host: Host::new(
                env.root.clone(),
                Doing::new(FakeRunner::new()).on(AGH_INIT, move |_| gone.remove(CONFIG)),
                FakeClock::new(1000),
            ),
            web: None,
            dns: env.dns,
        };
        assert!(settings_ok(&env, "1.0", true, false, &mut Vec::new()).await);
        assert_eq!(env.runner.fake.seen().len(), 1);
    }
}
