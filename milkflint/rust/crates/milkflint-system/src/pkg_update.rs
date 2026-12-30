//! Feature "pkg-update": the package updater (`milkflint.packages`) for the
//! packages with an executable hook (`/usr/libexec/milkflint/pkg-update.d/<name>`:
//! AdGuard Home, banIP).
//!
//! The methods start the updater (`/usr/libexec/milkflint/pkg-update`, its
//! own process: [`updater`]) and read the status it writes. Replaces
//! `features/pkg-update/{rpcd.uc, bin/pkg-update}`.

pub mod updater;

use std::future::ready;
use std::io;
use std::ops::Deref;
use std::sync::Arc;
use std::time::Duration;

use milkflint_core::fs::FileLock;
use milkflint_core::uc::truthy;
use milkflint_sys::{Cmd, Host, Root, Runner, SystemRunner};
use milkflint_ubus::{ArgType, Call, HandlerError, Object, Policy};
use serde::Deserialize;
use serde_json::{Map, Value, json};

pub const HOOKS: &str = "/usr/libexec/milkflint/pkg-update.d";
pub const RUN: &str = "/var/run/milkflint";
pub const UPDATER: &str = "/usr/libexec/milkflint/pkg-update";
/// Held while apk installs something: one at a time, whoever asked.
pub(crate) const LOCK: &str = "/var/run/milkflint/pkg-update.lock";

const NAME_POLICY: &Policy = &[("name", ArgType::String)];
const INSTALL_POLICY: &Policy = &[("name", ArgType::String), ("version", ArgType::String)];

/// What the updater says of `name`.
fn status_file(name: &str) -> String {
    format!("{RUN}/pkg-update-{name}.json")
}

/// Held by the updater while it works on `name`. The kernel lets go of it
/// when the updater ends, however it does.
fn running(name: &str) -> String {
    format!("{RUN}/pkg-update-{name}.lock")
}

/// Waits for a lock, without keeping the process from being stopped.
pub(crate) async fn locked(root: &Root, path: &str) -> io::Result<FileLock> {
    loop {
        if let Some(guard) = FileLock::try_acquire(&root.path(path))? {
            return Ok(guard);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// `^[a-z0-9][a-z0-9_-]*$`: a package name that is a file name, never a
/// path.
pub fn name_ok(name: &str) -> bool {
    let mut b = name.bytes();
    b.next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
}

/// `^[0-9][0-9a-z.]*-r[0-9]+$`: a version with its release (`0.107.80-r1`).
pub fn version_ok(v: &str) -> bool {
    let Some((head, tail)) = v.split_once('-') else {
        return false;
    };
    let digits = tail.strip_prefix('r').unwrap_or_default();
    head.bytes().next().is_some_and(|c| c.is_ascii_digit())
        && head
            .bytes()
            .all(|c| c.is_ascii_digit() || c.is_ascii_lowercase() || c == b'.')
        && !digits.is_empty()
        && digits.bytes().all(|c| c.is_ascii_digit())
}

/// The installed version of `name` in apk's database (`''` for none).
pub fn installed(root: &Root, name: &str) -> String {
    milkflint_sys::pkgdb::apk_version(root, name).unwrap_or_default()
}

#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
struct NameArgs {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
struct InstallArgs {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    version: Option<String>,
}

/// What the handlers work on: the router, or a test's.
#[derive(Debug)]
pub struct Env<R = SystemRunner>(Host<R>);

impl Env<SystemRunner> {
    pub fn system() -> Self {
        Self(Host::system())
    }
}

impl<R> Deref for Env<R> {
    type Target = Host<R>;

    fn deref(&self) -> &Host<R> {
        &self.0
    }
}

impl<R: Runner> Env<R> {
    /// A name with an executable hook, and nothing path-like.
    pub fn known(&self, name: Option<&str>) -> Option<String> {
        let name = name?;
        (name.len() <= 64 && name_ok(name) && self.root.is_executable(format!("{HOOKS}/{name}")))
            .then(|| name.to_owned())
    }

    /// The updater's status, one a run left when it died counted as over,
    /// and the installed version from apk's database.
    pub fn status_of(&self, name: &str) -> Value {
        // asked first: a run that ends in between has written its last word
        let running = FileLock::held(&self.root.path(running(name)));
        let parsed = self.root.read_json(status_file(name));
        let mut st = if let Some(Value::Object(m)) = parsed {
            m
        } else {
            let mut m = Map::new();
            drop(m.insert("busy".into(), Value::Bool(false)));
            m
        };
        if truthy(st.get("busy")) && !running {
            drop(st.insert("busy".into(), Value::Bool(false)));
            drop(st.insert("waiting".into(), Value::Bool(false)));
        }
        drop(st.insert("installed".into(), json!(installed(&self.root, name))));
        Value::Object(st)
    }

    /// Starts the updater directly in the background (never via
    /// `start-stop-daemon -x`, which matches `/usr/sbin/milkflintd` across all
    /// symlinked tools).
    fn start(&self, name: &str, action: &str, version: Option<&str>) -> bool {
        let mut cmd = Cmd::new(UPDATER).args([name, action]);
        if let Some(v) = version {
            cmd = cmd.arg(v);
        }
        if let Err(e) = self.runner.start(cmd) {
            tracing::error!("couldn't start pkg-update for {name}: {e}");
            return false;
        }
        true
    }

    fn check(&self, a: &NameArgs) -> Value {
        let Some(name) = self.known(a.name.as_deref()) else {
            return json!({ "error": "name" });
        };
        if truthy(self.status_of(&name).get("busy")) {
            return json!({ "error": "busy" });
        }
        if self.start(&name, "check", None) {
            json!({ "ok": true })
        } else {
            json!({ "error": "start" })
        }
    }

    fn install(&self, a: &InstallArgs) -> Value {
        let Some(name) = self.known(a.name.as_deref()) else {
            return json!({ "error": "name" });
        };
        let v = a.version.as_deref().unwrap_or_default();
        if !v.is_empty() && !version_ok(v) {
            return json!({ "error": "version" });
        }
        if truthy(self.status_of(&name).get("busy")) {
            return json!({ "error": "busy" });
        }
        if self.start(&name, "install", Some(v)) {
            json!({ "ok": true })
        } else {
            json!({ "error": "start" })
        }
    }
}

/// `milkflint.packages` with an injectable environment (for tests).
pub fn objects_with<R: Runner + 'static>(env: Env<R>) -> Vec<Object> {
    let env = Arc::new(env);
    vec![
        Object::new("milkflint.packages")
            .method_on(&env, "status", NAME_POLICY, |e, _: Call, a: NameArgs| {
                let name = e.known(a.name.as_deref());
                ready(Ok::<_, HandlerError>(name.map_or_else(
                    || json!({ "error": "name" }),
                    |n| e.status_of(&n),
                )))
            })
            .method_on(&env, "check", NAME_POLICY, |e, _: Call, a: NameArgs| {
                ready(Ok::<_, HandlerError>(e.check(&a)))
            })
            .method_on(
                &env,
                "install",
                INSTALL_POLICY,
                |e, _: Call, a: InstallArgs| ready(Ok::<_, HandlerError>(e.install(&a))),
            ),
    ]
}

/// `milkflint.packages` against the router.
pub fn objects() -> Vec<Object> {
    objects_with(Env::system())
}

#[cfg(test)]
#[allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::significant_drop_tightening,
    reason = "tests"
)]
mod tests;

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn names_and_versions() {
        assert!(name_ok("adguardhome") && name_ok("mf-test2") && name_ok("0x"));
        assert!(!name_ok("") && !name_ok("-x") && !name_ok("A") && !name_ok("../x"));
        assert!(version_ok("0.107.80-r1") && version_ok("1.0-r1001") && version_ok("2a-r0"));
        for bad in [
            "",
            "1.0",
            "1.0-r",
            "1.0-r1x",
            "v1.0-r1",
            "1-0-r1",
            "1.0-rc1",
            "1.0-r1-r2",
        ] {
            assert!(!version_ok(bad), "{bad}");
        }
    }

    #[test]
    fn installed_versions() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        std::fs::create_dir_all(dir.path().join("lib/apk/db")).unwrap_or_else(|e| panic!("{e}"));
        std::fs::write(
            dir.path().join("lib/apk/db/installed"),
            "P:banip\nA:noarch\nV:1.9.2-r1000\n\nP:adguardhome\nV:0.107.80-r1\n",
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let root = Root::at(dir.path());
        assert_eq!(installed(&root, "banip"), "1.9.2-r1000");
        assert_eq!(installed(&root, "adguardhome"), "0.107.80-r1");
        assert_eq!(installed(&root, "nope"), "");
    }
}
