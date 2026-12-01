//! Feature "pkg-update": the package updater (`milkflint.packages`) for the
//! packages with an executable hook (`/usr/libexec/milkflint/pkg-update.d/<name>`:
//! AdGuard Home, banIP).
//!
//! The methods start the updater (`/usr/libexec/milkflint/pkg-update`, its
//! own process: [`updater`]) and read the status it writes. Replaces
//! `features/pkg-update/{rpcd.uc, bin/pkg-update}`.

pub mod updater;

use std::sync::Arc;

use milkflint_core::uc::{self, truthy};
use milkflint_sys::{Clock, Cmd, Root, Runner, SystemClock, SystemRunner};
use milkflint_ubus::{ArgType, Call, HandlerError, Object, Policy};
use serde::Deserialize;
use serde_json::{Map, Value, json};

pub const HOOKS: &str = "/usr/libexec/milkflint/pkg-update.d";
pub const RUN: &str = "/var/run/milkflint";
pub const UPDATER: &str = "/usr/libexec/milkflint/pkg-update";
/// A status left busy this long (seconds) is a run that died.
pub const STALE: i64 = 600;

const NAME_POLICY: &Policy = &[("name", ArgType::String)];
const INSTALL_POLICY: &Policy = &[("name", ArgType::String), ("version", ArgType::String)];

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

/// What the handlers work on (a test's root, runner and clock).
#[derive(Debug)]
pub struct Env<R: Runner = SystemRunner> {
    pub root: Root,
    pub runner: Arc<R>,
    pub clock: Arc<dyn Clock>,
}

impl<R: Runner> Clone for Env<R> {
    fn clone(&self) -> Self {
        Self {
            root: self.root.clone(),
            runner: Arc::clone(&self.runner),
            clock: Arc::clone(&self.clock),
        }
    }
}

impl Env<SystemRunner> {
    pub fn system() -> Self {
        Self {
            root: Root::system(),
            runner: Arc::new(SystemRunner),
            clock: Arc::new(SystemClock),
        }
    }
}

impl<R: Runner> Env<R> {
    pub fn now(&self) -> i64 {
        i64::try_from(self.clock.unix_secs()).unwrap_or(i64::MAX)
    }

    /// A name with an executable hook, and nothing path-like.
    pub fn known(&self, name: Option<&str>) -> Option<String> {
        let name = name?;
        (name.len() <= 64 && name_ok(name) && self.root.is_executable(format!("{HOOKS}/{name}")))
            .then(|| name.to_owned())
    }

    /// The updater's status, a run left busy too long counted as over, and
    /// the installed version from apk's database.
    pub fn status_of(&self, name: &str) -> Value {
        let text = self
            .root
            .read(format!("{RUN}/pkg-update-{name}.json"))
            .ok()
            .flatten();
        let parsed: Option<Value> = text.and_then(|t| serde_json::from_str(&t).ok());
        let mut st = if let Some(Value::Object(m)) = parsed {
            m
        } else {
            let mut m = Map::new();
            drop(m.insert("busy".into(), Value::Bool(false)));
            m
        };
        #[allow(clippy::cast_precision_loss, reason = "ucode's own double arithmetic")]
        let age = self.now() as f64 - uc::plus(st.get("started")).as_f64();
        #[allow(clippy::cast_precision_loss, reason = "a small constant")]
        let stale = STALE as f64;
        if truthy(st.get("busy")) && age >= stale {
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
    let (e1, e2, e3) = (env.clone(), env.clone(), env);
    vec![
        Object::new("milkflint.packages")
            .method("status", NAME_POLICY, move |_c: Call, a: NameArgs| {
                let e = e1.clone();
                std::future::ready(Ok::<_, HandlerError>(
                    e.known(a.name.as_deref())
                        .map_or_else(|| json!({ "error": "name" }), |n| e.status_of(&n)),
                ))
            })
            .method("check", NAME_POLICY, move |_c: Call, a: NameArgs| {
                let e = e2.clone();
                std::future::ready(Ok::<_, HandlerError>(e.check(&a)))
            })
            .method(
                "install",
                INSTALL_POLICY,
                move |_c: Call, a: InstallArgs| {
                    let e = e3.clone();
                    std::future::ready(Ok::<_, HandlerError>(e.install(&a)))
                },
            ),
    ]
}

/// `milkflint.packages` against the router.
pub fn objects() -> Vec<Object> {
    objects_with(Env::system())
}

#[cfg(test)]
mod tests {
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
