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
use std::io::Write as _;
use std::time::Duration;

use milkflint_core::fs::FileLock;
use milkflint_core::{uc, ucjson};
use milkflint_sys::uci::Cursor;
use milkflint_sys::{Cmd, Runner};
use serde_json::{Map, Value, json};

use super::{Env, HOOKS, RUN, STALE, name_ok, version_ok};

pub(crate) const LOCK: &str = "/var/run/milkflint/pkg-update.lock";
const LIST: &str = "/etc/apk/repositories.d/milkflint.list";
const WORLD: &str = "/etc/apk/world";
const APK: &str = "/usr/bin/apk";
/// A hook taking longer is stopped (and counts as a false).
const HOOK_S: u64 = 300;

/// The tool's entry point.
pub fn main(args: &[OsString]) -> u8 {
    let arg = |i: usize| {
        args.get(i)
            .map_or_else(String::new, |a| a.to_string_lossy().into_owned())
    };
    let (name, action, want) = (arg(0), arg(1), arg(2));
    let env = Env::system();
    if !name_ok(&name) || !env.root.is_executable(format!("{HOOKS}/{name}")) {
        say_err(&format!("pkg-update: no updates for '{name}'\n"));
        return 2;
    }
    if !matches!(action.as_str(), "check" | "install") || (!want.is_empty() && !version_ok(&want)) {
        say_err("usage: pkg-update <name> check | install [VERSION]\n");
        return 2;
    }
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 1;
    };
    rt.block_on(run(&env, &name, &action, &want))
}

fn say_err(text: &str) {
    std::io::stderr().write_all(text.as_bytes()).unwrap_or(());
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
            (false, false) =>
            {
                #[allow(clippy::float_cmp, reason = "finite version numbers")]
                if x == y {
                    Ordering::Equal
                } else if x < y {
                    Ordering::Less
                } else {
                    Ordering::Greater
                }
            }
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
    fn path(&self) -> String {
        format!("{RUN}/pkg-update-{}.json", self.name)
    }

    fn set(&mut self, k: &str, v: Value) {
        drop(self.status.insert(k.to_owned(), v));
    }

    fn save(&self) {
        drop(std::fs::create_dir_all(self.env.root.path(RUN)));
        let text = ucjson::to_string(&Value::Object(self.status.clone()));
        drop(
            self.env
                .root
                .write_atomic(self.path(), text.as_bytes(), 0o644),
        );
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
        self.env.runner.run(cmd).await.ok()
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
        for line in self.env.root.read_or_empty(LIST).split('\n') {
            let line = uc::trim(line);
            if let Some(rest) = line.strip_prefix("@milkflint")
                && (rest.is_empty() || rest.starts_with([' ', '\t']))
            {
                let url = uc::trim(rest.get(1..).unwrap_or_default());
                return (!url.is_empty()).then(|| url.to_owned());
            }
        }
        None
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
    fn pin_world(&self, ver: Option<&str>) {
        let Some(ver) = ver else {
            return;
        };
        let Ok(Some(raw)) = self.env.root.read(WORLD) else {
            return;
        };
        let name = self.name;
        let mut replaced = false;
        let mut out = Vec::new();
        for line in raw.split('\n') {
            if line.is_empty() {
                continue;
            }
            let ours = line
                .strip_prefix(name)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(['@', '=', '<', '>', '~']));
            if ours {
                if !replaced {
                    out.push(format!("{name}={ver}"));
                    replaced = true;
                }
            } else {
                out.push(line.to_owned());
            }
        }
        if !replaced {
            out.push(format!("{name}={ver}"));
        }
        let text = format!("{}\n", out.join("\n"));
        drop(self.env.root.write_atomic(WORLD, text.as_bytes(), 0o644));
    }

    /// A file of the feed's, saved as `file`.
    async fn download(&self, url: &str, file: &str) -> bool {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return false;
        }
        let path = self.env.root.path(file);
        if let Some(parent) = path.parent() {
            drop(std::fs::create_dir_all(parent));
        }
        drop(std::fs::remove_file(&path));
        let cmd = Cmd::new("/bin/uclient-fetch")
            .args(["-q", "-T", "20", "-O"])
            .arg(&path)
            .arg(url)
            .timeout(Duration::from_secs(300));
        if self.output(cmd).await.is_some_and(|o| o.code == Some(0)) {
            return true;
        }
        drop(std::fs::remove_file(&path));
        false
    }

    /// The versions tested with this release, from the feed's tested.json.
    async fn tested(&self, url: &str) -> Vec<String> {
        let file = format!("{RUN}/pkg-update-tested-{}.json", self.name);
        let text = match url.rfind('/') {
            Some(at) => {
                let tested_url = format!("{}tested.json", url.get(..=at).unwrap_or_default());
                if self.download(&tested_url, &file).await {
                    self.env.root.read(&file).ok().flatten()
                } else {
                    None
                }
            }
            None => None,
        };
        drop(std::fs::remove_file(self.env.root.path(&file)));
        let t: Option<Value> = text.and_then(|t| serde_json::from_str(&t).ok());
        let mut out = Vec::new();
        if let (Some(here), Some(Value::Object(by_version))) =
            (self.release(), t.as_ref().and_then(|t| t.get(self.name)))
        {
            for (v, releases) in by_version {
                if releases
                    .as_array()
                    .is_some_and(|r| r.iter().any(|x| x.as_str() == Some(here.as_str())))
                {
                    out.push(v.clone());
                }
            }
        }
        out
    }

    /// The feed's versions this release may have, newest first; `None`
    /// when the feed can't be read.
    async fn versions(&self) -> Option<Vec<String>> {
        let url = self.feed_url()?;
        let idx = format!("{RUN}/pkg-update-feed-{}.adb", self.name);
        if !self.download(&url, &idx).await {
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
        drop(std::fs::remove_file(self.env.root.path(&idx)));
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
        let ok = self.tested(&url).await;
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
        let (r, out) = match self.output(cmd).await {
            Some(o) => (
                o.code
                    .unwrap_or_else(|| o.signal.map_or(-1, i32::saturating_neg)),
                String::from_utf8_lossy(&o.stdout).into_owned(),
            ),
            None => (-1, String::new()),
        };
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
        self.pin_world(installed.as_deref());
        installed.as_deref() == Some(ver)
    }

    /// The install itself, once the versions are known.
    async fn install(&mut self, vs: &[String], want: &str) {
        let latest = self
            .status
            .get("latest")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let target = if want.is_empty() {
            latest.clone()
        } else {
            Some(want.to_owned())
        };
        let Some(target) = target.filter(|t| vs.contains(t)) else {
            self.set("error", json!("version"));
            return;
        };
        let was = self
            .status
            .get("installed")
            .and_then(Value::as_str)
            .map(str::to_owned);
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
            let from = self
                .status
                .get("installed")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let back_on = from.as_deref() == Some(was.as_str()) || self.apk_add(was).await;
            self.set("back_on", json!(back_on));
            let now = self
                .status
                .get("installed")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let settings = match &now {
                None => true,
                Some(n) => self.hook("settings_ok", n, from.as_deref(), true).await,
            };
            let works = match &now {
                None => true,
                Some(n) => self.hook("after", n, from.as_deref(), true).await,
            };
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
    if !name_ok(name) || (!want.is_empty() && !version_ok(want)) {
        return 2;
    }
    let text = env
        .root
        .read(format!("{RUN}/pkg-update-{name}.json"))
        .ok()
        .flatten();
    let status = match text.and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };
    let mut r = Run { env, name, status };
    #[allow(clippy::cast_precision_loss, reason = "ucode's own double arithmetic")]
    let age = env.now() as f64 - uc::plus(r.status.get("started")).as_f64();
    #[allow(clippy::cast_precision_loss, reason = "a small constant")]
    let stale = STALE as f64;
    if uc::truthy(r.status.get("busy")) && age < stale {
        return 1;
    }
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
        drop(std::fs::create_dir_all(env.root.path(RUN)));
        if let Ok(guard) = FileLock::acquire(&env.root.path(LOCK)) {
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
        // non-numeric parts sort after numeric ones and compare equal to themselves
        assert_eq!(vcmp("1.0a-r1", "1.0a-r1"), Ordering::Equal);
        assert_eq!(vcmp("1.0a-r1", "1.0-r1"), Ordering::Greater);
        assert_eq!(vcmp("1.0-r1", "1.0a-r1"), Ordering::Less);
        assert_eq!(vcmp("1.0a-r1", "1.0b-r1"), Ordering::Less);
    }
}
