//! `/usr/libexec/milkflint/pkg-update <name> check | install [VERSION]`:
//! the package updater, as `features/pkg-update/bin/pkg-update` did.
//!
//! MilkFlint's own feed (`@milkflint` in
//! `/etc/apk/repositories.d/milkflint.list`) offers a router only the
//! versions tested with its release (`tested.json` beside the index). An
//! install runs the package's executable hook (`/usr/libexec/milkflint/pkg-update.d/<name>`
//! with `before`, `settings_ok`, `after`) around `apk add`, and puts the
//! version that was there back on when one says no. One install at a time
//! (a lock); the status is `/var/run/milkflint/pkg-update-<name>.json`.

use std::cmp::Ordering;
use std::ffi::OsString;
use std::io::{self, Write};
use std::time::Duration;

use milkflint_core::{uc, ucjson};
use milkflint_sys::uci::Cursor;
use milkflint_sys::{Cmd, Runner, block_on};
use serde_json::{Map, Value, json};
use tokio::time::timeout;

use super::{Env, HOOKS, LOCK, RUN, locked, running, status_file, version_ok};

const LIST: &str = "/etc/apk/repositories.d/milkflint.list";
const WORLD: &str = "/etc/apk/world";
const APK: &str = "/usr/bin/apk";
/// A hook taking longer is stopped (and counts as a false).
const HOOK_S: u64 = 300;

/// How getting a file of the feed's went.
#[derive(Debug, PartialEq, Eq)]
enum Fetched {
    Saved,
    /// The feed answers, and says it has no such file.
    NotThere,
    Failed,
}

/// The tool's entry point.
pub fn main(args: &[OsString]) -> u8 {
    block_on(tool(&Env::system(), args, &mut io::stderr())).unwrap_or(1)
}

/// The tool on `env`: its exit status.
pub async fn tool<R: Runner>(env: &Env<R>, args: &[OsString], err: &mut impl Write) -> u8 {
    let arg = |i: usize| {
        args.get(i)
            .map_or_else(String::new, |a| a.to_string_lossy().into_owned())
    };
    let (name, action, want) = (arg(0), arg(1), arg(2));
    if env.known(Some(&name)).is_none() {
        writeln!(err, "pkg-update: no updates for '{name}'").unwrap_or(());
        return 2;
    }
    if !matches!(action.as_str(), "check" | "install") || (!want.is_empty() && !version_ok(&want)) {
        writeln!(err, "usage: pkg-update <name> check | install [VERSION]").unwrap_or(());
        return 2;
    }
    run(env, &name, &action, &want).await
}

/// `"0.107.80-r1"` against `"0.107.79-r3"`: the first `-r` made a dot,
/// then part by part as numbers (a non-numeric part sorts after numeric ones,
/// and two non-numeric parts compare lexically).
pub fn vcmp(a: &str, b: &str) -> Ordering {
    let parts = |v: &str| -> Vec<String> {
        v.replacen("-r", ".", 1)
            .split('.')
            .map(str::to_owned)
            .collect()
    };
    let (pa, pb) = (parts(a), parts(b));
    for i in 0..pa.len().max(pb.len()) {
        let sa = pa.get(i).map_or("0", String::as_str);
        let sb = pb.get(i).map_or("0", String::as_str);
        if sa == sb {
            continue;
        }
        let (x, y) = (uc::to_number(sa).as_f64(), uc::to_number(sb).as_f64());
        let ord = match (x.is_nan(), y.is_nan()) {
            (true, true) => sa.cmp(sb),
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    Ordering::Equal
}

struct Run<'a, R: Runner> {
    env: &'a Env<R>,
    name: &'a str,
    status: Map<String, Value>,
}

impl<R: Runner> Run<'_, R> {
    fn set(&mut self, k: &str, v: Value) {
        drop(self.status.insert(k.to_owned(), v));
    }

    /// A text of the status.
    fn said(&self, k: &str) -> Option<String> {
        Some(self.status.get(k)?.as_str()?.to_owned())
    }

    fn save(&self) {
        let text = ucjson::to_string(&Value::Object(self.status.clone()));
        let file = status_file(self.name);
        drop(self.env.root.write_atomic(file, text.as_bytes(), 0o644));
    }

    /// To the log, which keeps its last 2000 bytes.
    fn note(&mut self, text: &str) {
        let t = uc::trim(text);
        if t.is_empty() {
            return;
        }
        let prev = match self.status.get("log") {
            None | Some(Value::Null) => String::new(),
            Some(v) => uc::template(Some(v)),
        };
        let joined = uc::trim(&format!("{prev}\n{t}")).to_owned();
        self.set("log", json!(uc::substr(&joined, -2000, None)));
    }

    async fn output(&self, cmd: Cmd) -> Option<milkflint_sys::Output> {
        self.env.run(cmd).await
    }

    /// A command's stdout, trimmed (stderr dropped).
    async fn stdout(&self, cmd: Cmd) -> String {
        self.output(cmd).await.map_or_else(String::new, |o| {
            uc::trim(&String::from_utf8_lossy(&o.stdout)).to_owned()
        })
    }

    /// A command's stdout and stderr together.
    async fn both(&self, cmd: Cmd) -> String {
        self.output(cmd.merge_stderr())
            .await
            .map_or_else(String::new, |o| {
                String::from_utf8_lossy(&o.stdout).into_owned()
            })
    }

    fn feed_url(&self) -> Option<String> {
        let list = self.env.root.read_or_empty(LIST);
        let url = list.lines().find_map(|line| {
            let rest = uc::trim(line).strip_prefix("@milkflint")?;
            Some(uc::trim(rest.strip_prefix([' ', '\t'])?))
        })?;
        (!url.is_empty()).then(|| url.to_owned())
    }

    /// The installed package's version, from apk's database.
    fn package_version(&self) -> Option<String> {
        milkflint_sys::pkgdb::apk_version(&self.env.root, self.name)
    }

    /// This router's release (`DISTRIB_RELEASE`).
    fn release(&self) -> Option<String> {
        self.env
            .root
            .read_or_empty("/etc/openwrt_release")
            .split('\n')
            .find_map(|l| l.strip_prefix("DISTRIB_RELEASE="))
            .map(|v| v.trim_matches(['\'', '"', ' ']).to_owned())
            .filter(|v| !v.is_empty())
    }

    fn pin(&self) -> String {
        format!("{}_pinned", self.name.replace('-', "_"))
    }

    fn pinned(&self) -> Value {
        let mut c = Cursor::new(self.env.root.clone());
        match c.get("milkflint", "pkgupdate", &self.pin()) {
            Some(milkflint_sys::uci::UciValue::Single(p)) if !p.is_empty() => json!(p),
            _ => Value::Null,
        }
    }

    async fn set_pinned(&self, ver: Option<&str>) {
        if !self.env.root.exists("/etc/config/milkflint") {
            drop(std::fs::write(
                self.env.root.path("/etc/config/milkflint"),
                b"",
            ));
        }
        let mut c = Cursor::new(self.env.root.clone());
        if c.section_type("milkflint", "pkgupdate").is_none() {
            if ver.is_none() {
                return;
            }
            let _ = c.set_type("milkflint", "pkgupdate", "pkgupdate");
        }
        let _ = match ver {
            Some(v) => c.set("milkflint", "pkgupdate", &self.pin(), v),
            None => c.delete("milkflint", "pkgupdate", Some(&self.pin())),
        };
        drop(c.commit(&["milkflint"], self.env.runner.as_ref()).await);
    }

    /// `<name>=<ver>` in apk's world, without a repository tag.
    fn pin_world(&self, ver: &str) {
        let Ok(Some(world)) = self.env.root.read(WORLD) else {
            return;
        };
        let ours = |line: &str| {
            line.strip_prefix(self.name)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(['@', '=', '<', '>', '~']))
        };
        let entry = format!("{}={ver}", self.name);
        let mut lines: Vec<&str> = world.lines().filter(|l| !l.is_empty()).collect();
        // where it was, or at the end
        let at = lines.iter().position(|l| ours(l)).unwrap_or(lines.len());
        lines.retain(|l| !ours(l));
        lines.insert(at, &entry);
        let text = format!("{}\n", lines.join("\n"));
        drop(self.env.root.write_atomic(WORLD, text.as_bytes(), 0o644));
    }

    /// A file of the feed's, saved as `file`.
    async fn download(&self, url: &str, file: &str) -> Fetched {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Fetched::Failed;
        }
        let path = self.env.root.path(file);
        self.env.root.remove(file);
        let cmd = Cmd::new("/bin/uclient-fetch")
            .args(["-T", "20", "-O"])
            .arg(&path)
            .arg(url)
            .timeout(Duration::from_secs(300));
        let out = self.output(cmd).await.unwrap_or_default();
        if out.success() {
            return Fetched::Saved;
        }
        self.env.root.remove(file);
        // (its exit status is the same for every answer that isn't the file)
        if out.stderr_text().contains("HTTP error 404") {
            Fetched::NotThere
        } else {
            Fetched::Failed
        }
    }

    /// The versions tested with this release, from the feed's tested.json:
    /// none without one, `None` when what the feed has can't be read.
    async fn tested(&self, url: &str) -> Option<Vec<String>> {
        let file = format!("{RUN}/pkg-update-tested-{}.json", self.name);
        let dir = url.rfind('/').and_then(|at| url.get(..=at));
        let from = format!("{}tested.json", dir.unwrap_or_default());
        let t = match self.download(&from, &file).await {
            Fetched::Saved => self.env.root.read_json(&file).filter(Value::is_object),
            Fetched::NotThere => Some(json!({})),
            Fetched::Failed => None,
        };
        self.env.root.remove(&file);
        let t = t?;
        let mut out = Vec::new();
        if let (Some(here), Some(Value::Object(by_version))) = (self.release(), t.get(self.name)) {
            for (v, releases) in by_version {
                if releases
                    .as_array()
                    .is_some_and(|r| r.iter().any(|x| x.as_str() == Some(here.as_str())))
                {
                    out.push(v.clone());
                }
            }
        }
        Some(out)
    }

    /// The feed's versions this release may have, newest first; `None`
    /// when the feed can't be read.
    async fn versions(&self) -> Option<Vec<String>> {
        let url = self.feed_url()?;
        let idx = format!("{RUN}/pkg-update-feed-{}.adb", self.name);
        if self.download(&url, &idx).await != Fetched::Saved {
            return None;
        }
        let dump = self
            .stdout(
                Cmd::new(APK)
                    .arg("adbdump")
                    .arg(self.env.root.path(&idx))
                    .timeout(Duration::from_secs(60)),
            )
            .await;
        self.env.root.remove(&idx);
        if !dump.contains("packages:") {
            return None;
        }
        let mut vs: Vec<String> = Vec::new();
        let mut pkg: Option<String> = None;
        for line in dump.split('\n') {
            if let Some(n) = line.strip_prefix("  - name: ") {
                pkg = Some(uc::trim(n).to_owned());
                continue;
            }
            if pkg.as_deref() == Some(self.name)
                && let Some(v) = line.strip_prefix("    version: ")
            {
                let v = uc::trim(v);
                if version_ok(v) && !vs.iter().any(|x| x == v) {
                    vs.push(v.to_owned());
                }
            }
        }
        let ok = self.tested(&url).await?;
        let mut out: Vec<String> = vs.into_iter().filter(|v| ok.contains(v)).collect();
        out.sort_by(|a, b| vcmp(b, a));
        Some(out)
    }

    /// One of the package's hooks, invoked directly as an executable
    /// (`<HOOKS>/<name> <func> <ver> <from|-> <back> <rollback>`): false when
    /// it says so (exit 1), fails, or takes too long.
    async fn hook(&mut self, func: &str, ver: &str, from: Option<&str>, rollback: bool) -> bool {
        let back = from.is_some_and(|f| vcmp(ver, f) == Ordering::Less);
        let hook_path = self.env.root.path(format!("{HOOKS}/{}", self.name));
        let cmd = Cmd::new(hook_path)
            .args([
                func,
                ver,
                from.filter(|s| !s.is_empty()).unwrap_or("-"),
                if back { "true" } else { "false" },
                if rollback { "true" } else { "false" },
            ])
            .merge_stderr()
            .timeout(Duration::from_secs(HOOK_S));
        // one that couldn't run has neither a code nor a signal
        let out = self.output(cmd).await.unwrap_or_default();
        let r = out
            .code
            .unwrap_or_else(|| out.signal.map_or(-1, i32::saturating_neg));
        let out = String::from_utf8_lossy(&out.stdout).into_owned();
        self.note(&out);
        if r != 0 {
            let name = self.name;
            self.note(&if r == 1 {
                format!("{name} {ver}: its {func} said no")
            } else {
                format!("{name} {ver}: its {func} ended with {r}")
            });
        }
        r == 0
    }

    /// apk's indexes first, then that version from the feed; true when
    /// it's installed.
    async fn apk_add(&mut self, ver: &str) -> bool {
        let slow = Duration::from_mins(15);
        drop(self.both(Cmd::new(APK).arg("update").timeout(slow)).await);
        let spec = format!("{}@milkflint={ver}", self.name);
        let out = self
            .both(Cmd::new(APK).args(["add", &spec]).timeout(slow))
            .await;
        self.note(&out);
        let installed = self.package_version();
        self.set("installed", json!(installed));
        if let Some(installed) = &installed {
            self.pin_world(installed);
        }
        installed.as_deref() == Some(ver)
    }

    /// The install itself, once the versions are known.
    async fn install(&mut self, vs: &[String], want: &str) {
        let latest = self.said("latest");
        let target = if want.is_empty() {
            latest.clone()
        } else {
            Some(want.to_owned())
        };
        let Some(target) = target.filter(|t| vs.contains(t)) else {
            self.set("error", json!("version"));
            return;
        };
        let was = self.said("installed");
        if !self.hook("before", &target, was.as_deref(), false).await {
            self.set("error", json!("before"));
        } else if !self.apk_add(&target).await {
            self.set("error", json!("install"));
        } else if !self
            .hook("settings_ok", &target, was.as_deref(), false)
            .await
        {
            self.set("error", json!("settings"));
        } else if !self.hook("after", &target, was.as_deref(), false).await {
            self.set("error", json!("after"));
        }
        let failed = self.status.get("error").is_some_and(|e| !e.is_null());
        if failed && let Some(was) = &was {
            let from = self.said("installed");
            let back_on = from.as_deref() == Some(was.as_str()) || self.apk_add(was).await;
            self.set("back_on", json!(back_on));
            let now = self.said("installed");
            // the hooks of whichever version it is now, both of them
            let (mut settings, mut works) = (true, true);
            if let Some(n) = &now {
                settings = self.hook("settings_ok", n, from.as_deref(), true).await;
                works = self.hook("after", n, from.as_deref(), true).await;
            }
            let but = if settings && works {
                ""
            } else {
                ", but its hooks said no"
            };
            self.note(&if back_on {
                format!("{was} is back on{but}")
            } else {
                format!(
                    "{was} didn't go back on: {} stays installed{but}",
                    now.as_deref().unwrap_or("nothing")
                )
            });
        }
        if !failed {
            let keep = (latest.as_deref() != Some(target.as_str())).then_some(target.as_str());
            self.set_pinned(keep).await;
        }
        let pinned = self.pinned();
        self.set("pinned", pinned);
    }
}

/// Runs `check` or `install`; the exit status.
pub async fn run<R: Runner>(env: &Env<R>, name: &str, action: &str, want: &str) -> u8 {
    env.root.mkdir_all(RUN);
    // tried twice: the page has the lock for a moment as it looks whether
    // this runs
    let own = running(name);
    let own = timeout(Duration::from_millis(1500), locked(&env.root, &own));
    let Ok(Ok(_running)) = own.await else {
        return 1;
    };
    let status = match env.root.read_json(status_file(name)) {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };
    let mut r = Run { env, name, status };
    let install = action == "install";
    r.set("busy", json!(true));
    r.set("waiting", json!(install));
    r.set("action", json!(action));
    r.set("started", json!(env.now()));
    r.set("error", Value::Null);
    r.set("ok", Value::Null);
    r.set("back_on", Value::Null);
    if install {
        r.set("log", Value::Null);
    }
    r.save();

    let mut lock = None;
    if install {
        if let Ok(guard) = locked(&env.root, LOCK).await {
            lock = Some(guard);
            r.set("waiting", json!(false));
            r.save();
        } else {
            r.set("error", json!("lock"));
            r.set("ok", json!(false));
            r.set("busy", json!(false));
            r.set("waiting", json!(false));
            r.set("finished", json!(env.now()));
            r.save();
            return 1;
        }
    }

    let vs = r.versions().await;
    r.set("checked", json!(env.now()));
    let installed = r.package_version();
    r.set("installed", json!(installed));
    let pinned = r.pinned();
    r.set("pinned", pinned);
    match &vs {
        None => r.set("error", json!("feed")),
        Some(vs) => {
            r.set("versions", json!(vs));
            r.set("latest", json!(vs.first()));
        }
    }
    if install && let Some(vs) = &vs {
        r.install(vs, want).await;
    }

    let ok = r.status.get("error").is_none_or(Value::is_null);
    r.set("ok", json!(ok));
    r.set("busy", json!(false));
    r.set("waiting", json!(false));
    r.set("finished", json!(env.now()));
    r.save();
    drop(lock);
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_ucode() {
        assert_eq!(vcmp("0.107.80-r1", "0.107.79-r3"), Ordering::Greater);
        assert_eq!(vcmp("1.0-r1001", "1.0-r1001"), Ordering::Equal);
        // the release joins the version: 1.0.2 after 1.0.0.2, r2 before r10
        assert_eq!(vcmp("1.0-r2", "1.0.0-r2"), Ordering::Greater);
        assert_eq!(vcmp("1.0-r2", "1.0-r10"), Ordering::Less);
        assert_eq!(vcmp("1.10-r1", "1.9-r1"), Ordering::Greater);
        assert_eq!(vcmp("1.01-r1", "1.1-r2"), Ordering::Less);
        // non-numeric parts sort after numeric ones and compare equal to themselves
        assert_eq!(vcmp("1.0a-r1", "1.0a-r1"), Ordering::Equal);
        assert_eq!(vcmp("1.0a-r1", "1.0-r1"), Ordering::Greater);
        assert_eq!(vcmp("1.0-r1", "1.0a-r1"), Ordering::Less);
        assert_eq!(vcmp("1.0a-r1", "1.0b-r1"), Ordering::Less);
    }
}
