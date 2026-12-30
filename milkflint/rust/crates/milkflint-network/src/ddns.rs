//! Feature "ddns": `milkflint.ddns`, the live state of OpenWrt's
//! ddns-scripts services.
//!
//! The services' state is read from `/var/run/ddns`; `/etc/init.d/ddns` is
//! kept stopped and disabled when no entry is on; an update can be forced,
//! and a service's log read. Replaces `features/ddns/rpcd.uc`.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use milkflint_core::names::digits;
use milkflint_core::{uc, ucjson};
use milkflint_sys::uci::{self, Package, UciValue};
use milkflint_sys::{Cmd, Host, Root, Runner};
use milkflint_ubus::{ArgType, Bus, HandlerError, NO_ARGS, Object, Policy};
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
    let read = |path: String| root.read_lossy(path);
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

/// UCI's true, as ddns-scripts' own service reads it.
fn on(v: Option<&str>) -> bool {
    matches!(v, Some("1" | "true" | "yes" | "on" | "enabled"))
}

#[derive(Debug)]
struct Ddns<R>(Host<R>);

impl<R> std::ops::Deref for Ddns<R> {
    type Target = Host<R>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// The services procd has a program running for.
async fn procd_running(bus: &Bus) -> HashSet<String> {
    let ask = json!({ "name": "ddns" });
    let res: Value = bus.call("service", "list", &ask).await.unwrap_or_default();
    let instances = res.pointer("/ddns/instances").and_then(Value::as_object);
    instances
        .into_iter()
        .flatten()
        .filter(|(_, instance)| instance.get("running") == Some(&Value::Bool(true)))
        .map(|(name, _)| name.clone())
        .collect()
}

impl<R: Runner> Ddns<R> {
    fn installed(&self) -> bool {
        self.root.is_executable(UPDATER) && self.root.is_executable(INIT)
    }

    fn uptime(&self) -> i64 {
        let line = self.root.read_line("/proc/uptime").unwrap_or_default();
        uc::to_number(line.split(' ').next().unwrap_or_default())
            .as_i64()
            .unwrap_or(0)
    }

    async fn status(&self, bus: &Bus) -> Value {
        if !self.installed() {
            return json!({ "installed": false, "now": self.now(), "running": false, "services": {}, "available_services": [] });
        }
        let ddns = self.uci("ddns");
        let dirs = Dirs::of(ddns.as_ref());
        let procd = procd_running(bus).await;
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
            drop(self.run(cmd).await);
        }
    }

    /// Keeps `/etc/init.d/ddns` enabled and running only when at least one
    /// service is on; stopped and disabled when none are. With a config
    /// that can't be read there may be some, so it's left as it is.
    async fn sync(&self) -> Result<Value, HandlerError> {
        if !self.root.is_executable(INIT) {
            return Ok(json!({ "installed": false, "enabled_count": 0, "active": false }));
        }
        if let Some(e) = uci::unreadable(&self.root, &["ddns"]) {
            return Err(HandlerError::unknown(e.to_string()));
        }
        let count = self.uci("ddns").map_or(0, |p| {
            p.of_type("service")
                .filter(|(_, s)| on(s.get_str("enabled")))
                .count()
        });
        if count > 0 {
            self.init(&["enable", "restart"]).await;
        } else {
            self.init(&["stop", "disable"]).await;
        }
        Ok(json!({ "installed": true, "enabled_count": count, "active": count > 0 }))
    }

    fn service(&self, name: &str) -> Option<Package> {
        let ddns = self.uci("ddns")?;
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
        if !on(ddns.get_str(name, "enabled")) {
            return json!({ "ok": false, "error": "Turn this hostname on first." });
        }
        if !self.root.is_executable(INIT) {
            return json!({ "ok": false, "error": "ddns-scripts is not installed" });
        }
        let dirs = Dirs::of(Some(&ddns));
        for ext in ["update", "err"] {
            self.root.remove(format!("{}/{name}.{ext}", dirs.rundir));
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
        // it has the provider's answers in it, in whatever encoding
        let raw = self
            .root
            .read_lossy(format!("{}/{name}.log", dirs.logdir))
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
pub fn objects_with<R: Runner + 'static>(host: Host<R>) -> Vec<Object> {
    let ddns = Arc::new(Ddns(host));
    let slow = Duration::from_secs(150);
    vec![
        Object::new("milkflint.ddns")
            .method_on(&ddns, "status", NO_ARGS, |d, call, ()| async move {
                Ok::<_, HandlerError>(d.status(call.bus()).await)
            })
            .method_on_with_timeout(&ddns, "sync", NO_ARGS, slow, |d, _, ()| async move {
                d.sync().await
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
    objects_with(Host::system())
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
    use crate::tests::{ran, says, ubus, write};
    use milkflint_sys::{FakeClock, FakeRunner};
    use milkflint_ubus::testing::Served;
    use std::fmt::Write as _;

    const NAME: &Policy = &[("name", ArgType::String)];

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

    /// The object, on this router.
    async fn served(root: &Root, runner: &FakeRunner) -> Served {
        let objects = objects_with(Host::new(
            root.clone(),
            runner.clone(),
            FakeClock::new(10_000),
        ));
        Served::new(objects).await.unwrap()
    }

    #[tokio::test]
    async fn a_providers_answer_that_is_not_utf8_is_shown_all_the_same() {
        let (_dir, root) = root_with(&[("/etc/config/ddns", "config service 'home'\n")]);
        let log = b" 120000 info : answer: d\xe9j\xe0 vu\n 120001 ERROR : no \xe9change\n";
        write(&root, "/var/log/ddns/home.log", log);
        let d = served(&root, &FakeRunner::new()).await;
        let args = json!({ "section": "home" });
        let log = d.call("milkflint.ddns", "log", args).await.unwrap();
        assert_eq!(log["lines"][1], " 120001 ERROR : no \u{fffd}change");
        let at = Now {
            now: 10_000,
            uptime: 1000,
        };
        let home = service_status(&root, "home", &Dirs::of(None), &HashSet::new(), at);
        assert_eq!(home["last_error"], "no \u{fffd}change");
    }

    const SERVICES: &str = "config ddns 'global'\n\toption ddns_rundir '/tmp/run'\n\
                            \toption ddns_logdir '/tmp/log'\n\
                            config service 'home'\n\toption enabled '1'\n\
                            config service 'off'\n\toption enabled '0'\n\
                            config other 'thing'\n\toption enabled '1'\n";

    /// A router with ddns-scripts, and these settings.
    fn installed(config: &str) -> (tempfile::TempDir, Root) {
        use std::os::unix::fs::PermissionsExt;
        let (dir, root) = root_with(&[
            ("/etc/config/ddns", config),
            (UPDATER, "#!/bin/sh\n"),
            (INIT, "#!/bin/sh\n"),
            ("/proc/uptime", "1000.5 2000.0\n"),
        ]);
        for program in [UPDATER, INIT] {
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(root.path(program), mode).unwrap();
        }
        (dir, root)
    }

    #[tokio::test]
    async fn the_page_sees_each_service() {
        let (_dir, root) = installed(SERVICES);
        write(&root, "/tmp/run/off.update", "400\n");
        write(&root, "/usr/share/ddns/list", "duckdns.org\n");
        // a saved change can name what the file can't: no file is looked for
        write(&root, "/tmp/.uci/ddns", "ddns.a-b='service'\n");
        let procd = json!({ "ddns": { "instances": {
            "home": { "running": true }, "off": { "running": false }, "odd": {} } } });
        let service = says(Object::new("service"), "list", NAME, procd);
        let (bus, _kept) = ubus(vec![service]).await;
        let d = Ddns(Host::new(root, FakeRunner::new(), FakeClock::new(10_000)));
        let none = json!({ "registered_ip": null, "last_update": null, "last_error": null });
        let row = |running: bool, last_update: Value| {
            let mut row = none.clone();
            row["running"] = json!(running);
            row["last_update"] = last_update;
            row
        };
        assert_eq!(
            d.status(&bus).await,
            json!({
                "installed": true, "now": 10_000, "running": true,
                "services": { "home": row(true, Value::Null), "off": row(false, json!(9400)) },
                "available_services": ["duckdns.org"],
            })
        );
    }

    #[tokio::test]
    async fn without_ddns_scripts_nothing_is_run() {
        let (_dir, root) = root_with(&[("/etc/config/ddns", SERVICES)]);
        let runner = FakeRunner::new();
        let d = served(&root, &runner).await;
        let ask = async |method, args| d.call("milkflint.ddns", method, args).await.unwrap();
        let status = ask("status", json!({})).await;
        assert_eq!(
            (&status["installed"], &status["services"]),
            (&json!(false), &json!({}))
        );
        assert_eq!(
            ask("sync", json!({})).await,
            json!({ "installed": false, "enabled_count": 0, "active": false })
        );
        let no = |error: &str| json!({ "ok": false, "error": error });
        let home = json!({ "section": "home" });
        assert_eq!(
            ask("update", home).await,
            no("ddns-scripts is not installed")
        );
        assert_eq!(ran(&runner), Vec::<String>::new());
    }

    #[tokio::test]
    async fn the_service_runs_while_a_hostname_is_on() {
        let (_dir, root) = installed(SERVICES);
        let runner = FakeRunner::new();
        let d = served(&root, &runner).await;
        let ask = async || d.call("milkflint.ddns", "sync", json!({})).await.unwrap();
        let on = json!({ "installed": true, "enabled_count": 1, "active": true });
        assert_eq!(ask().await, on);
        write(&root, "/etc/config/ddns", "config service 'home'\n");
        let off = json!({ "installed": true, "enabled_count": 0, "active": false });
        assert_eq!(ask().await, off);
        std::fs::remove_file(root.path("/etc/config/ddns")).unwrap();
        assert_eq!(ask().await, off);
        let init = |action: &str| format!("{INIT} {action}");
        assert_eq!(
            ran(&runner),
            ["enable", "restart", "stop", "disable", "stop", "disable"].map(init)
        );
    }

    #[tokio::test]
    async fn the_service_is_left_alone_while_its_config_cannot_be_read() {
        let (_dir, root) = installed(&format!("{SERVICES}config service 'unfinished\n"));
        let runner = FakeRunner::new();
        let d = served(&root, &runner).await;
        let said = d.call("milkflint.ddns", "sync", json!({})).await;
        assert!(said.is_err(), "{said:?}");
        assert_eq!(ran(&runner), Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_hostname_is_on_as_its_service_reads_it() {
        for (value, runs) in [("enabled", true), ("on", true), ("disabled", false)] {
            let config = format!("config service 'home'\n\toption enabled '{value}'\n");
            let (_dir, root) = installed(&config);
            let d = served(&root, &FakeRunner::new()).await;
            let said = d.call("milkflint.ddns", "sync", json!({})).await.unwrap();
            assert_eq!(said["active"], runs, "{value}");
        }
    }

    #[tokio::test]
    async fn an_update_now_forgets_the_last_one() {
        let (_dir, root) = installed(SERVICES);
        for file in ["home.update", "home.err", "home.ip", "off.update"] {
            write(&root, &format!("/tmp/run/{file}"), "1\n");
        }
        let runner = FakeRunner::new();
        let d = served(&root, &runner).await;
        let ask = async |args| d.call("milkflint.ddns", "update", args).await.unwrap();
        let unknown = json!({ "ok": false, "error": "Unknown DDNS service" });
        for section in [
            json!({}),
            json!({ "section": "none" }),
            json!({ "section": "thing" }),
            json!({ "section": "../home" }),
        ] {
            assert_eq!(ask(section).await, unknown);
        }
        let off = json!({ "ok": false, "error": "Turn this hostname on first." });
        assert_eq!(ask(json!({ "section": "off" })).await, off);
        assert_eq!(ran(&runner).len(), 0);
        assert_eq!(
            ask(json!({ "section": "home" })).await,
            json!({ "ok": true })
        );
        assert_eq!(root.list("/tmp/run"), ["home.ip", "off.update"]);
        assert_eq!(
            ran(&runner),
            [format!("{INIT} enable"), format!("{INIT} restart")]
        );
    }

    #[tokio::test]
    async fn the_end_of_a_log() {
        let (_dir, root) = installed(SERVICES);
        let mut text = String::new();
        for n in 0..130 {
            write!(text, "line {n}  \n\n").unwrap();
        }
        write(&root, "/tmp/log/home.log", text);
        let d = served(&root, &FakeRunner::new()).await;
        let log = async |section: &str| {
            let args = json!({ "section": section });
            d.call("milkflint.ddns", "log", args).await.unwrap()["lines"].clone()
        };
        let lines = log("home").await;
        let lines = lines.as_array().unwrap();
        assert_eq!(lines.len(), 120);
        assert_eq!(
            (&lines[0], &lines[119]),
            (&json!("line 10"), &json!("line 129"))
        );
        assert_eq!(log("off").await, json!([]));
        assert_eq!(log("../home").await, json!([]));
    }
}
