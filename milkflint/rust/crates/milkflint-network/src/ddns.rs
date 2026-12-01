//! Feature "ddns": `milkflint.ddns`, the live state of OpenWrt's
//! ddns-scripts services.
//!
//! The services' state is read from `/var/run/ddns`; `/etc/init.d/ddns` is
//! kept stopped and disabled when no entry is on; an update can be forced,
//! and a service's log read. Replaces `features/ddns/rpcd.uc`.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use milkflint_core::{uc, ucjson};
use milkflint_sys::uci::{Package, Uci, UciValue};
use milkflint_sys::{Clock, Cmd, Root, Runner, SystemClock, SystemRunner};
use milkflint_ubus::{ArgType, Call, HandlerError, NO_ARGS, Object, Policy};
use serde::Deserialize;
use serde_json::{Map, Value, json};

const UPDATER: &str = "/usr/lib/ddns/dynamic_dns_updater.sh";
const INIT: &str = "/etc/init.d/ddns";
const TERMINATE: &str = " - TERMINATE";

/// `update`'s and `log`'s arguments: `{ section: 'string' }`.
pub const SECTION: &Policy = &[("section", ArgType::String)];

/// `update`'s and `log`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SectionArgs {
    /// The service's section name.
    pub section: Option<String>,
}

/// `/^[A-Za-z0-9_]+$/`.
pub fn valid_section(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// `/^\d+$/`.
fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// The text after `write_log`'s level label (`" HHMMSS ERROR : text"`), or
/// `None` when the line has none of these labels.
pub fn after_label(line: &str, labels: &[&str]) -> Option<String> {
    labels.iter().find_map(|label| {
        let at = line.find(&format!(" {label} : "))?;
        Some(
            uc::trim(&uc::substr(
                line,
                i64::try_from(at.saturating_add(label.len()).saturating_add(4)).ok()?,
                None,
            ))
            .to_owned(),
        )
    })
}

/// The last error in a ddns-scripts log (`write_log` in
/// `dynamic_dns_functions.sh`), or `None` when a later line shows the
/// service working.
///
/// Errors are its EMERG, ALERT, CRIT and ERROR lines, and any line ending
/// `" - TERMINATE"` (the updater exits; most are WARN). Working: "Update
/// successful" / "Forced update successful" or "Rerun IP check" (logged
/// only once the registered address matched).
pub fn last_log_error(log: Option<&str>) -> Option<String> {
    let log = log.filter(|l| !l.is_empty())?;
    for raw in log.split('\n').rev() {
        let line = uc::rtrim(raw);
        if line.is_empty() {
            continue;
        }
        if line.contains("pdate successful") || line.contains("Rerun IP check") {
            return None;
        }
        if line.len() > TERMINATE.len() && line.ends_with(TERMINATE) {
            let text = after_label(
                line,
                &[
                    "EMERG", "ALERT", "CRIT", "ERROR", "WARN", "note", "info", "",
                ],
            )
            .unwrap_or_else(|| uc::trim(line).to_owned());
            let keep = i64::try_from(text.len()).unwrap_or(0).saturating_sub(12);
            return Some(uc::substr(&text, 0, Some(keep)));
        }
        if let Some(err) = after_label(line, &["EMERG", "ALERT", "CRIT", "ERROR"]) {
            return Some(err);
        }
    }
    None
}

/// `c.get(…) || default`: an unset or empty option is the default; a list
/// is written out as ucode writes an array in a string.
fn dir_of(v: Option<&UciValue>, default: &str) -> String {
    match v {
        Some(UciValue::Single(s)) if !s.is_empty() => s.clone(),
        Some(list @ UciValue::List(_)) => ucjson::to_string(&list.to_ucode()),
        _ => default.to_owned(),
    }
}

/// Where ddns-scripts keeps its state and logs.
#[derive(Debug, Clone)]
pub struct Dirs {
    rundir: String,
    logdir: String,
}

impl Dirs {
    /// From the ddns config.
    pub fn of(ddns: Option<&Package>) -> Self {
        let get = |o: &str| ddns.and_then(|p| p.get("global", o));
        Self {
            rundir: dir_of(get("ddns_rundir"), "/var/run/ddns"),
            logdir: dir_of(get("ddns_logdir"), "/var/log/ddns"),
        }
    }
}

/// What the system's clocks say: seconds since 1970, and seconds up.
#[derive(Debug, Clone, Copy)]
pub struct Now {
    /// `time()`.
    pub now: i64,
    /// `/proc/uptime`'s first number, cut to whole seconds (0 when unknown).
    pub uptime: i64,
}

/// One service's state from its files: `{ running, registered_ip,
/// last_update, last_error }`.
pub fn service_status<S: std::hash::BuildHasher>(
    root: &Root,
    name: &str,
    dirs: &Dirs,
    procd_running: &HashSet<String, S>,
    at: Now,
) -> Value {
    let read = |path: String| root.read(path).ok().flatten();
    let trimmed = |path: String| read(path).map_or_else(String::new, |t| uc::trim(&t).to_owned());
    let pid_raw = trimmed(format!("{}/{name}.pid", dirs.rundir));
    let pid = if digits(&pid_raw) {
        uc::to_number(&pid_raw)
    } else {
        uc::Num::Int(0)
    };
    let alive = pid.as_f64() > 0.0
        && pid.to_json().is_some_and(|p| {
            root.read_bytes(format!("/proc/{p}/cmdline"))
                .ok()
                .flatten()
                .is_some()
        });
    let running = procd_running.contains(name) || alive;

    let upd_raw = trimmed(format!("{}/{name}.update", dirs.rundir));
    let mut last_update: Option<i64> = None;
    if digits(&upd_raw) && at.uptime > 0 {
        let upd = uc::to_number(&upd_raw).as_i64().unwrap_or(i64::MAX);
        if upd > 0 && upd <= at.uptime.saturating_add(5) {
            last_update = Some(at.now.saturating_sub(at.uptime.saturating_sub(upd).max(0)));
        }
    }

    let ip_raw = trimmed(format!("{}/{name}.ip", dirs.rundir));
    let err_raw = trimmed(format!("{}/{name}.err", dirs.rundir));
    let mut last_error = err_raw
        .split('\n')
        .map(uc::trim)
        .rfind(|l| !l.is_empty())
        .map(str::to_owned);
    let log = read(format!("{}/{name}.log", dirs.logdir));
    if let Some(e) = last_log_error(log.as_deref()) {
        last_error = Some(e);
    } else if log.is_some() && last_update.is_some() && !err_raw.is_empty() {
        // a clean log after an older stderr file: the later run succeeded
        last_error = None;
    }
    json!({
        "running": running,
        "registered_ip": (!ip_raw.is_empty()).then_some(ip_raw),
        "last_update": last_update,
        "last_error": last_error,
    })
}

/// The providers ddns-scripts knows: its `default/*.json` names, else its
/// `list` file's lines; sorted.
pub fn available_services(root: &Root) -> Vec<String> {
    let mut seen: Vec<String> = root
        .list("/usr/share/ddns/default")
        .into_iter()
        .filter_map(|f| {
            f.strip_suffix(".json")
                .filter(|n| !n.is_empty())
                .map(str::to_owned)
        })
        .collect();
    if seen.is_empty() {
        let raw = root
            .read("/usr/share/ddns/list")
            .ok()
            .flatten()
            .unwrap_or_default();
        seen = raw
            .split('\n')
            .map(uc::trim)
            .filter(|n| !n.is_empty() && !n.starts_with('#'))
            .map(str::to_owned)
            .collect();
    }
    seen.sort();
    seen.dedup();
    seen
}

fn on(v: Option<&str>, words: &[&str]) -> bool {
    v.is_some_and(|v| words.contains(&v))
}

#[derive(Debug)]
struct Ddns<R, C> {
    root: Root,
    runner: R,
    clock: C,
}

impl<R: Runner, C: Clock> Ddns<R, C> {
    fn config(&self) -> Option<Package> {
        Uci::new(self.root.clone()).load("ddns").ok().flatten()
    }

    fn installed(&self) -> bool {
        self.root.is_executable(UPDATER) && self.root.is_executable(INIT)
    }

    fn now(&self) -> i64 {
        i64::try_from(self.clock.unix_secs()).unwrap_or(i64::MAX)
    }

    fn uptime(&self) -> i64 {
        let text = self
            .root
            .read("/proc/uptime")
            .ok()
            .flatten()
            .unwrap_or_default();
        let n = uc::to_number(text.split(' ').next().unwrap_or_default());
        if n.as_f64() > 0.0 {
            n.as_i64().unwrap_or(0)
        } else {
            0
        }
    }

    async fn procd_running(call: &Call) -> HashSet<String> {
        let res: Option<Value> = call
            .bus()
            .call("service", "list", &json!({ "name": "ddns" }))
            .await
            .ok();
        res.as_ref()
            .and_then(|r| r.get("ddns"))
            .and_then(|d| d.get("instances"))
            .and_then(Value::as_object)
            .map_or_else(HashSet::new, |i| {
                i.iter()
                    .filter(|(_, inst)| {
                        inst.get("running")
                            .is_some_and(|r| r.as_bool() == Some(true))
                    })
                    .map(|(name, _)| name.clone())
                    .collect()
            })
    }

    async fn status(&self, call: &Call) -> Value {
        if !self.installed() {
            return json!({ "installed": false, "now": self.now(), "running": false, "services": {}, "available_services": [] });
        }
        let ddns = self.config();
        let dirs = Dirs::of(ddns.as_ref());
        let procd = Self::procd_running(call).await;
        let at = Now {
            now: self.now(),
            uptime: self.uptime(),
        };
        let mut services = Map::new();
        let mut any = false;
        for (_, s) in ddns.iter().flat_map(|p| p.of_type("service")) {
            if !valid_section(&s.name) {
                continue;
            }
            let info = service_status(&self.root, &s.name, &dirs, &procd, at);
            any |= info.get("running").and_then(Value::as_bool) == Some(true);
            let _: Option<Value> = services.insert(s.name.clone(), info);
        }
        json!({
            "installed": true,
            "now": at.now,
            "running": any,
            "services": services,
            "available_services": available_services(&self.root),
        })
    }

    async fn init(&self, actions: &[&str]) {
        for a in actions {
            let cmd = Cmd::new(INIT).arg(*a).timeout(Duration::from_secs(50));
            let _: Option<_> = self.runner.run(cmd).await.ok();
        }
    }

    /// Keeps `/etc/init.d/ddns` enabled and running only when at least one
    /// service is on; stopped and disabled when none are.
    async fn sync(&self) -> Value {
        if !self.root.is_executable(INIT) {
            return json!({ "installed": false, "enabled_count": 0, "active": false });
        }
        let count = self
            .config()
            .iter()
            .flat_map(|p| {
                p.of_type("service")
                    .map(|(_, s)| on(s.get_str("enabled"), &["1", "true", "yes", "on"]))
                    .collect::<Vec<_>>()
            })
            .filter(|e| *e)
            .count();
        if count > 0 {
            self.init(&["enable", "restart"]).await;
        } else {
            self.init(&["stop", "disable"]).await;
        }
        json!({ "installed": true, "enabled_count": count, "active": count > 0 })
    }

    fn service(&self, name: &str) -> Option<Package> {
        let ddns = self.config()?;
        (valid_section(name) && ddns.section(name).is_some_and(|s| s.stype == "service"))
            .then_some(ddns)
    }

    /// An update now: the last-update time cleared and ddns restarted
    /// through procd.
    async fn update(&self, args: &SectionArgs) -> Value {
        let name = args.section.as_deref().unwrap_or_default();
        let Some(ddns) = self.service(name) else {
            return json!({ "ok": false, "error": "Unknown DDNS service" });
        };
        if !on(ddns.get_str(name, "enabled"), &["1", "true", "yes", "on"]) {
            return json!({ "ok": false, "error": "Turn this hostname on first." });
        }
        if !self.root.is_executable(INIT) {
            return json!({ "ok": false, "error": "ddns-scripts is not installed" });
        }
        let dirs = Dirs::of(Some(&ddns));
        for ext in ["update", "err"] {
            // gone already is fine
            std::fs::remove_file(self.root.path(format!("{}/{name}.{ext}", dirs.rundir)))
                .unwrap_or(());
        }
        self.init(&["enable", "restart"]).await;
        json!({ "ok": true })
    }

    /// The last 120 lines of a service's log.
    fn log(&self, args: &SectionArgs) -> Value {
        let name = args.section.as_deref().unwrap_or_default();
        let Some(ddns) = self.service(name) else {
            return json!({ "lines": [] });
        };
        let dirs = Dirs::of(Some(&ddns));
        let raw = self
            .root
            .read(format!("{}/{name}.log", dirs.logdir))
            .ok()
            .flatten()
            .unwrap_or_default();
        let all: Vec<&str> = raw
            .split('\n')
            .map(uc::rtrim)
            .filter(|l| !l.is_empty())
            .collect();
        let start = all.len().saturating_sub(120);
        json!({ "lines": all.get(start..).unwrap_or_default() })
    }
}

/// `milkflint.ddns`.
pub fn objects_with<R: Runner + 'static, C: Clock + 'static>(
    root: Root,
    runner: R,
    clock: C,
) -> Vec<Object> {
    let ddns = Arc::new(Ddns {
        root,
        runner,
        clock,
    });
    let slow = Duration::from_secs(150);
    vec![
        Object::new("milkflint.ddns")
            .method_on(&ddns, "status", NO_ARGS, |d, call, ()| async move {
                Ok::<_, HandlerError>(d.status(&call).await)
            })
            .method_on_with_timeout(&ddns, "sync", NO_ARGS, slow, |d, _, ()| async move {
                Ok::<_, HandlerError>(d.sync().await)
            })
            .method_on_with_timeout(
                &ddns,
                "update",
                SECTION,
                slow,
                |d, _, a: SectionArgs| async move { Ok::<_, HandlerError>(d.update(&a).await) },
            )
            .method_on(&ddns, "log", SECTION, |d, _, a: SectionArgs| async move {
                Ok::<_, HandlerError>(d.log(&a))
            }),
    ]
}

/// The feature's objects, on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Root::system(), SystemRunner, SystemClock)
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

    #[test]
    fn log_errors() {
        let log = |t: &str| last_log_error(Some(t));
        assert_eq!(
            log(" 120000  WARN : Get registered/public IP - TERMINATE\n"),
            Some("Get registered/public IP".to_owned())
        );
        assert_eq!(
            log(
                " 120000 ERROR : cannot connect\n 120010 note : Waiting 600 seconds (Check Interval)\n"
            ),
            Some("cannot connect".to_owned())
        );
        assert_eq!(log(" 1 ERROR : x\n 2 info : Update successful\n"), None);
        assert_eq!(log(" 1 ERROR : x\n 2 info : Rerun IP check\n"), None);
        assert_eq!(log("plain text - TERMINATE"), Some("plain text".to_owned()));
        assert_eq!(
            log("x ERROR : - TERMINATE"),
            Some("- TERMINAT".to_owned()),
            "ucode's negative substr"
        );
        assert_eq!(log("all fine\n"), None);
        assert_eq!(last_log_error(Some("")), None);
        assert_eq!(last_log_error(None), None);
    }

    fn root_with(files: &[(&str, &str)]) -> (tempfile::TempDir, Root) {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        for (path, text) in files {
            let p = root.path(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, text).unwrap();
        }
        (dir, root)
    }

    #[test]
    fn a_service() {
        let (_dir, root) = root_with(&[
            ("/var/run/ddns/home.pid", "1\n"),
            ("/proc/1/cmdline", "x"),
            ("/var/run/ddns/home.update", "900\n"),
            ("/var/run/ddns/home.ip", "203.0.113.5\n"),
            ("/var/run/ddns/home.err", "old\nnewer\n\n"),
            ("/var/log/ddns/home.log", " 1 info : Update successful\n"),
        ]);
        let dirs = Dirs::of(None);
        let at = Now {
            now: 10_000,
            uptime: 1000,
        };
        assert_eq!(
            service_status(&root, "home", &dirs, &HashSet::new(), at),
            json!({ "running": true, "registered_ip": "203.0.113.5", "last_update": 9900, "last_error": null })
        );
        assert_eq!(
            service_status(&root, "other", &dirs, &HashSet::new(), at),
            json!({ "running": false, "registered_ip": null, "last_update": null, "last_error": null })
        );
        let (_dir2, stale) = root_with(&[
            ("/var/run/ddns/a.update", "2000"),
            ("/var/run/ddns/a.err", "boom\n"),
        ]);
        assert_eq!(
            service_status(
                &stale,
                "a",
                &dirs,
                &std::iter::once("a".to_owned()).collect::<HashSet<_>>(),
                at
            ),
            json!({ "running": true, "registered_ip": null, "last_update": null, "last_error": "boom" }),
            "an update time past the uptime is from before a reboot"
        );
    }

    #[test]
    fn providers() {
        let (_dir, root) = root_with(&[
            ("/usr/share/ddns/default/duckdns.org.json", "{}"),
            ("/usr/share/ddns/default/.json", "{}"),
            ("/usr/share/ddns/default/afraid.org-keyauth.json", "{}"),
            ("/usr/share/ddns/default/readme", ""),
            ("/usr/share/ddns/list", "ignored\n"),
        ]);
        assert_eq!(
            available_services(&root),
            ["afraid.org-keyauth", "duckdns.org"]
        );
        let (_dir, root) = root_with(&[("/usr/share/ddns/list", "# comment\nb.org\n  a.org \n\n")]);
        assert_eq!(available_services(&root), ["a.org", "b.org"]);
    }

    #[test]
    fn sections() {
        assert!(valid_section("cfg01a2b3") && valid_section("My_home1"));
        assert!(!valid_section("") && !valid_section("a-b") && !valid_section("a b"));
        let ddns =
            Package::parse("ddns", "config ddns 'global'\n\tlist ddns_rundir '/x'\n").unwrap();
        assert_eq!(Dirs::of(Some(&ddns)).rundir, r#"[ "/x" ]"#);
    }
}
