//! `milkflint.banip`'s handlers, and what they share with the monitor and
//! `banip-sync`.
//!
//! banIP's files, its nftables table (through `nft`, never a shell), the
//! router's networks (`network.interface dump`), names looked up through
//! the router's own DNS.

mod feeds;
pub mod install;
mod lists;
pub mod monitor;
pub mod pkg_hook;
mod sets;
mod settings;
pub mod sync;

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use indexmap::IndexMap;
use milkflint_sys::uci::{Package, Uci};
use milkflint_sys::{Clock, Cmd, Output, Root, Runner, SystemClock, SystemRunner, Tz, resolv};
use milkflint_ubus::{Bus, Call, HandlerError, Object};
use serde_json::{Map, Value, json};

use super::model::lists::{self as ml, Entry, Kind};
use super::model::options::Spec;
use super::model::{self, nft as nftm, uc};
use super::wire;

/// banIP's init script.
pub const INIT: &str = "/etc/init.d/banip";
/// Its run's program.
pub const SERVICE: &str = "/usr/bin/banip-service.sh";
/// Its own feed catalogue.
pub const FEEDS: &str = "/etc/banip/banip.feeds";
/// Its custom feed file (its catalogue when not empty).
pub const CUSTOM: &str = "/etc/banip/banip.custom.feeds";
/// Its country file.
pub const COUNTRIES: &str = "/etc/banip/banip.countries";
/// The allowlist.
pub const ALLOWLIST: &str = "/etc/banip/banip.allowlist";
/// The blocklist.
pub const BLOCKLIST: &str = "/etc/banip/banip.blocklist";
/// banIP's runtime file.
pub const RUNTIME: &str = "/var/run/banIP/banIP.runtime.json";
/// The page's own feeds.
pub const OWN_FEEDS: &str = "/etc/milkflint/banip-feeds.json";
/// MilkFlint's files for banIP, in RAM.
pub const DIR: &str = "/tmp/milkflint-banip";
/// The monitor's state.
pub const STATE: &str = "/tmp/milkflint-banip/state.json";
/// The drops it logged.
pub const DROPS: &str = "/tmp/milkflint-banip/drops.tsv";
/// The older drops.
pub const DROPS_OLD: &str = "/tmp/milkflint-banip/drops.old.tsv";
/// Its log monitor's blocks.
pub const EVENTS: &str = "/tmp/milkflint-banip/events.tsv";
/// What blocking mustn't reach, kept ten minutes.
pub const PROTECTED: &str = "/tmp/milkflint-banip/protected.json";
/// Registry records looked up.
pub const LOOKUPS: &str = "/tmp/milkflint-banip/lookups.json";
/// A package install's progress.
pub const INSTALL: &str = "/tmp/milkflint-banip/install.json";
/// The copy of banIP's sets.
pub const SETS_DIR: &str = "/tmp/milkflint-banip/sets";
/// Touched when the page reads the report or sets, so the monitor only
/// refreshes on its half-hour schedule while watched.
pub const REPORT_WATCH: &str = "/tmp/milkflint-banip/report.watch";
/// Where MilkFlint's banIP programs and data are.
pub const LIBEXEC: &str = "/usr/libexec/milkflint";
/// banIP's runs, one at a time.
pub const ACTION: &str = "/usr/libexec/milkflint/banip-action";
/// A package for the page, installed in the background.
pub const INSTALLER: &str = "/usr/libexec/milkflint/banip-install";
/// msmtp's settings.
pub const MSMTPRC: &str = "/etc/msmtprc";
/// apk's database.
pub const APK_DB: &str = "/lib/apk/db/installed";
/// A reply's room.
pub const REPLY: usize = 900 * 1024;
/// banIP's table holds "big" lists past this.
pub const BIG: i64 = 100_000;
/// A list line MilkFlint keeps up itself: `# milkflint: …`.
pub const MANAGED: &str = "milkflint: ";

const NFT: &str = "/usr/sbin/nft";

/// apk's database's banIP facts, read again when it changes.
#[derive(Debug, Clone)]
struct PkgInfo {
    mtime: Option<i64>,
    version: Value,
    source: Value,
}

/// The feature's state: its files, programs, clock, DNS.
#[derive(Debug)]
pub struct Banip<R> {
    pub(crate) root: Root,
    pub(crate) runner: Arc<R>,
    pub(crate) clock: Arc<dyn Clock>,
    /// The nameservers (tests); `None`: `/etc/resolv.conf`'s.
    pub(crate) dns: Option<Vec<SocketAddr>>,
    spec: Mutex<Option<Arc<Spec>>>,
    meta: Mutex<Option<Arc<Value>>>,
    pkg: Mutex<Option<PkgInfo>>,
    pub(crate) dumping: Arc<AtomicBool>,
    pub(crate) mutating: tokio::sync::Mutex<()>,
    /// The file mode bits a new file or folder doesn't get: rpcd's 077 for
    /// the methods (so their files were 0600, their folders 0700), procd's
    /// and the init's 022 for the monitor and banip-sync.
    pub(crate) umask: u32,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    milkflint_core::lock(m)
}

/// `{ ok: true, ... }`.
pub fn ok(extra: Value) -> Value {
    let mut m = Map::new();
    drop(m.insert("ok".into(), json!(true)));
    if let Value::Object(o) = extra {
        m.extend(o);
    }
    Value::Object(m)
}

/// `{ error, ... }`.
pub fn fail(error: &str, extra: Value) -> Value {
    let mut m = Map::new();
    drop(m.insert("error".into(), json!(error)));
    if let Value::Object(o) = extra {
        m.extend(o);
    }
    Value::Object(m)
}

/// `str(v, max)`: a string of at most `max` bytes.
pub fn str_max(v: Option<&str>, max: usize) -> Option<&str> {
    v.filter(|s| s.len() <= max)
}

/// The configs a call reads, loaded once (a ucode cursor's view).
#[derive(Debug, Default)]
pub struct Conf {
    packages: HashMap<String, Option<Package>>,
}

impl Conf {
    /// `names` from `root`.
    pub fn load(root: &Root, names: &[&str]) -> Self {
        let uci = Uci::new(root.clone());
        let packages = names
            .iter()
            .map(|n| ((*n).to_owned(), uci.load(n).ok().flatten()))
            .collect();
        Self { packages }
    }

    /// A package.
    pub fn pkg(&self, name: &str) -> Option<&Package> {
        self.packages.get(name).and_then(Option::as_ref)
    }

    /// `c.get(pkg, sec, opt)` as ucode gives it.
    pub fn get(&self, pkg: &str, sec: &str, opt: &str) -> Value {
        uc::uci_value(self.pkg(pkg).and_then(|p| p.get(sec, opt)))
    }

    /// A single value's text.
    pub fn text(&self, pkg: &str, sec: &str, opt: &str) -> Option<String> {
        self.pkg(pkg)
            .and_then(|p| p.get_str(sec, opt))
            .map(str::to_owned)
    }

    /// `c.get(pkg, sec)`: whether the section is there.
    pub fn has_section(&self, pkg: &str, sec: &str) -> bool {
        self.pkg(pkg).is_some_and(|p| p.section(sec).is_some())
    }

    /// `router_mode(c)`.
    pub fn mode(&self) -> &'static str {
        if self.text("milkflint", "mode", "mode").as_deref() == Some("ap") {
            "ap"
        } else {
            "router"
        }
    }

    /// `as_list(c.get(pkg, sec, opt))`.
    pub fn list(&self, pkg: &str, sec: &str, opt: &str) -> Vec<String> {
        uc::as_list(self.pkg(pkg).and_then(|p| p.get(sec, opt)))
    }
}

/// A command's text output, as the plugin's `cmd()` trimmed it.
fn trimmed(o: &Output) -> String {
    uc::trim(&o.stdout_text()).to_owned()
}

impl<R: Runner + 'static> Banip<R> {
    /// The feature on a root, with a runner and a clock.
    pub fn new(root: Root, runner: R, clock: Arc<dyn Clock>) -> Self {
        Self {
            root,
            runner: Arc::new(runner),
            clock,
            dns: None,
            spec: Mutex::new(None),
            meta: Mutex::new(None),
            pkg: Mutex::new(None),
            dumping: Arc::new(AtomicBool::new(false)),
            mutating: tokio::sync::Mutex::new(()),
            umask: 0o022,
        }
    }

    /// The same, making files as a process of `umask` would.
    #[must_use]
    pub const fn with_umask(mut self, umask: u32) -> Self {
        self.umask = umask;
        self
    }

    /// `time()`.
    pub fn now(&self) -> i64 {
        i64::try_from(self.clock.unix_secs()).unwrap_or(i64::MAX)
    }

    /// The router's time zone (`/etc/TZ`).
    pub fn tz(&self) -> Tz {
        Tz::parse(&self.root.read_or_empty("/etc/TZ"))
    }

    /// A file's text (bytes that aren't UTF-8 replaced), `None` when missing.
    pub fn read(&self, path: &str) -> Option<String> {
        self.root
            .read_bytes(path)
            .ok()
            .flatten()
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    /// `read_json(path)`.
    pub fn read_json(&self, path: &str) -> Option<Value> {
        model::read_json(self.read(path).as_deref())
    }

    /// A file's modification time, seconds.
    pub fn mtime(&self, path: &str) -> Option<i64> {
        let m = std::fs::metadata(self.root.path(path)).ok()?;
        let t = m
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?;
        i64::try_from(t.as_secs()).ok()
    }

    /// `mkdir(path, 0o755)` (there already is fine).
    pub fn mkdir(&self, path: &str) {
        use std::os::unix::fs::DirBuilderExt as _;
        std::fs::DirBuilder::new()
            .mode(0o755 & !self.umask)
            .create(self.root.path(path))
            .unwrap_or(());
    }

    /// `write_atomic(path, text, mode)` (the mode as the umask leaves it):
    /// `false` when it couldn't be.
    pub fn write(&self, path: &str, text: &str, mode: u32) -> bool {
        self.root
            .write_atomic(path, text.as_bytes(), mode & !self.umask)
            .is_ok()
    }

    /// `unlink(path)`.
    pub fn unlink(&self, path: &str) {
        std::fs::remove_file(self.root.path(path)).unwrap_or(());
    }

    /// Records that the page asked for banIP's report or sets now, so
    /// `banip-monitor` knows to keep refreshing on its half-hour schedule.
    pub fn touch_report_watch(&self) {
        self.mkdir(DIR);
        let _: bool = self.write(REPORT_WATCH, &self.now().to_string(), 0o644);
    }

    /// When the page last asked for banIP's report or sets (Unix seconds),
    /// if ever.
    pub fn report_watched_at(&self) -> Option<i64> {
        self.read(REPORT_WATCH)
            .and_then(|s| s.trim().parse::<i64>().ok())
            .or_else(|| self.mtime(REPORT_WATCH))
    }

    /// `installed()`: banIP's run and init are there.
    pub fn installed(&self) -> bool {
        self.root.is_executable(SERVICE) && self.root.is_executable(INIT)
    }

    /// The rules (`banip-options.json`), read once.
    pub fn spec(&self) -> Arc<Spec> {
        let mut cache = lock(&self.spec);
        if let Some(s) = cache.as_ref() {
            return Arc::clone(s);
        }
        let s = Arc::new(Spec::from_text(
            self.read(&format!("{LIBEXEC}/banip-options.json"))
                .as_deref(),
        ));
        *cache = Some(Arc::clone(&s));
        s
    }

    /// The estimates (`banip-meta.json`), read once.
    pub fn meta(&self) -> Arc<Value> {
        let mut cache = lock(&self.meta);
        if let Some(m) = cache.as_ref() {
            return Arc::clone(m);
        }
        let m = Arc::new(
            self.read_json(&format!("{LIBEXEC}/banip-meta.json"))
                .unwrap_or_else(|| json!({ "bytes": {}, "feeds": {}, "countries": {} })),
        );
        *cache = Some(Arc::clone(&m));
        m
    }

    /// banIP's version and source, read again when apk's database changes.
    fn package_info(&self) -> (Value, Value) {
        let mtime = self.mtime(APK_DB);
        let mut cache = lock(&self.pkg);
        if let Some(p) = cache.as_ref().filter(|p| p.mtime == mtime) {
            return (p.version.clone(), p.source.clone());
        }
        let db = self.read(APK_DB).unwrap_or_default();
        let info = PkgInfo {
            mtime,
            version: model::status::package_version(&db).map_or(Value::Null, Value::String),
            source: model::status::package_source(&db).map_or(Value::Null, Value::String),
        };
        let out = (info.version.clone(), info.source.clone());
        *cache = Some(info);
        out
    }

    /// banIP's runtime file.
    pub fn runtime(&self) -> Option<Value> {
        self.read_json(RUNTIME)
    }

    /// `big()`: banIP's table holds more than [`BIG`] entries.
    pub fn big(&self) -> bool {
        model::status::entries(self.runtime().as_ref()) > BIG
    }

    /// `processing()`: a run of banIP's under way.
    pub fn processing(&self) -> bool {
        uc::get(self.runtime().as_ref(), "status").and_then(Value::as_str) == Some("processing")
    }

    /// A program's output (`cmd()`: stdout trimmed, `''` when it can't run).
    pub async fn cmd(&self, c: Cmd) -> String {
        self.runner
            .run(c)
            .await
            .ok()
            .filter(|o| !o.timed_out && !o.truncated)
            .map_or_default(|o| trimmed(&o))
    }

    /// Whether a program ran and exited 0 (`system(…) == 0`).
    pub async fn succeeds(&self, c: Cmd) -> bool {
        self.runner.run(c).await.is_ok_and(|o| o.success())
    }

    /// Starts a program and leaves it running (`system('… &')`).
    pub fn start(&self, c: Cmd) {
        if let Err(e) = self.runner.start(c) {
            tracing::warn!("couldn't start a program: {e}");
        }
    }

    /// Programs one after another, in the background (`( a; b ) &`): in a
    /// shell of their own, which outlives this process as the ucode's did,
    /// so a restart halfway can't leave banIP half on or off. Each word is
    /// quoted for the shell.
    pub fn in_turn(&self, cmds: &[&[&str]]) {
        let quote = |w: &str| format!("'{}'", w.replace('\'', "'\\''"));
        let line = cmds
            .iter()
            .map(|argv| argv.iter().map(|w| quote(w)).collect::<Vec<_>>().join(" "))
            .collect::<Vec<_>>()
            .join("; ");
        self.start(Cmd::new("/bin/sh").args(["-c", &line]));
    }

    /// `banip-action <what>` in the background.
    pub fn background(&self, what: &str) {
        self.start(Cmd::new(ACTION).arg(what));
    }

    /// `nft` with arguments.
    fn nft(args: &[&str]) -> Cmd {
        Cmd::new(NFT)
            .args(args.iter().copied())
            .timeout(Duration::from_secs(60))
    }

    /// `table_loaded()`: banIP's table is there (its `_reject` chain).
    pub async fn table_loaded(&self) -> bool {
        self.succeeds(Self::nft(&[
            "-t", "list", "chain", "inet", "banIP", "_reject",
        ]))
        .await
    }

    /// banIP's sets: `[ (name, type) ]`.
    pub async fn sets(&self) -> Vec<(String, Value)> {
        let text = self
            .cmd(Self::nft(&[
                "-tj", "list", "sets", "table", "inet", "banIP",
            ]))
            .await;
        nftm::sets(&text)
    }

    /// `set_rules()`.
    pub async fn set_rules(&self) -> Map<String, Value> {
        let inbound = self
            .cmd(Self::nft(&[
                "-t", "-j", "list", "chain", "inet", "banIP", "_inbound",
            ]))
            .await;
        let outbound = self
            .cmd(Self::nft(&[
                "-t",
                "-j",
                "list",
                "chain",
                "inet",
                "banIP",
                "_outbound",
            ]))
            .await;
        nftm::set_rules(&inbound, &outbound)
    }

    /// `nft -f` of `lines` (one transaction); `true` when it went through.
    pub async fn nft_batch(&self, lines: &[String]) -> bool {
        if lines.is_empty() {
            return true;
        }
        self.mkdir(DIR);
        let mut text = lines.join("\n");
        text.push('\n');
        self.succeeds(Self::nft(&["-f", "-"]).stdin(text)).await
    }

    /// The same in the background: the whole batch, else line by line.
    pub fn nft_batch_bg(&self, lines: Vec<String>) {
        if lines.is_empty() {
            return;
        }
        let runner = Arc::clone(&self.runner);
        drop(tokio::spawn(async move {
            let mut text = lines.join("\n");
            text.push('\n');
            let whole = runner.run(Self::nft(&["-f", "-"]).stdin(text)).await;
            if !whole.is_ok_and(|o| o.success()) {
                for l in lines {
                    drop(
                        runner
                            .run(Self::nft(&["-f", "-"]).stdin(format!("{l}\n")))
                            .await,
                    );
                }
            }
        }));
    }

    /// One element out of a loaded set: at once, or with big lists in the
    /// background.
    pub async fn remove_element(&self, set: &str, element: &str) -> bool {
        let cmd = format!("destroy element inet banIP {set} {{ {element} }}");
        if self.big() {
            self.nft_batch_bg(vec![cmd]);
            return true;
        }
        self.nft_batch(&[cmd]).await
    }

    /// The backup folder (`ban_backupdir`).
    pub fn backup_dir(conf: &Conf) -> Value {
        match conf.get("banip", "global", "ban_backupdir") {
            Value::Null => json!("/tmp/banIP-backup"),
            v => v,
        }
    }

    /// `drop_backups(c, groups)`: the backups of the lists a change alters.
    pub fn drop_backups(&self, conf: &Conf, groups: &[String]) {
        let Value::String(dir) = Self::backup_dir(conf) else {
            return;
        };
        for n in self.root.list(&dir) {
            if groups.iter().any(|g| n.starts_with(&format!("banIP.{g}."))) {
                self.unlink(&format!("{dir}/{n}"));
            }
        }
    }

    /// `drop_allowlist_backup(c)`: the copy of the whole allowlist that
    /// banIP before 1.9.2-3 keeps (`banIP.allowlist.gz`), which its start and
    /// restart load instead of reading the file. Later banIPs read the file
    /// every time and keep only the downloaded part's copy
    /// (`banIP.allowlist.remote.gz`), which a change to the file leaves be.
    pub fn drop_allowlist_backup(&self, conf: &Conf) {
        if let Value::String(dir) = Self::backup_dir(conf) {
            self.unlink(&format!("{dir}/banIP.allowlist.gz"));
        }
    }

    /// The nameservers to ask.
    fn nameservers(&self) -> Vec<SocketAddr> {
        self.dns
            .clone()
            .unwrap_or_else(|| resolv::nameservers(&self.root.read_or_empty("/etc/resolv.conf")))
    }

    /// `resolve(names)`: each name's addresses (a CNAME's under it).
    pub async fn resolve(&self, names: &[String]) -> HashMap<String, Vec<String>> {
        Self::resolve_at(&self.nameservers(), names).await
    }

    /// The same, at these servers.
    pub async fn resolve_at(
        servers: &[SocketAddr],
        names: &[String],
    ) -> HashMap<String, Vec<String>> {
        let mut out = HashMap::new();
        if names.is_empty() {
            return out;
        }
        let answers = resolv::query(servers, names, Duration::from_millis(2500)).await;
        for n in names {
            let _: Option<Vec<String>> = out.insert(n.clone(), uc::uniq(follow(&answers, n)));
        }
        out
    }

    /// Every address these servers have for the names, each server asked by
    /// itself: one that filters may be the first to answer, and says that
    /// there's no such name.
    pub async fn resolve_at_each(
        servers: &[SocketAddr],
        names: &[String],
    ) -> HashMap<String, Vec<String>> {
        let mut asked = tokio::task::JoinSet::new();
        for s in servers {
            let (server, names) = ([*s], names.to_vec());
            drop(asked.spawn(async move { Self::resolve_at(&server, &names).await }));
        }
        let mut out: HashMap<String, Vec<String>> = HashMap::new();
        while let Some(Ok(found)) = asked.join_next().await {
            for (n, more) in found {
                out.entry(n).or_default().extend(more);
            }
        }
        out
    }

    /// The interfaces' state (`network.interface dump`).
    pub async fn dump(bus: &Bus) -> Vec<Value> {
        let d: Option<Value> = bus.call("network.interface", "dump", &json!({})).await.ok();
        match d.as_ref().and_then(|v| v.get("interface")) {
            Some(Value::Array(a)) => a.clone(),
            _ => Vec::new(),
        }
    }

    /// `service list { name }`'s instances.
    async fn instances(bus: &Bus, name: &str) -> Option<Value> {
        let svc: Option<Value> = bus
            .call("service", "list", &json!({ "name": name }))
            .await
            .ok();
        svc.and_then(|s| s.get(name).and_then(|x| x.get("instances")).cloned())
    }

    /// banIP's procd service has an instance running.
    pub async fn service_running(bus: &Bus) -> bool {
        Self::instances(bus, "banip")
            .await
            .and_then(|i| i.as_object().cloned())
            .is_some_and(|i| i.values().any(|x| uc::truthy(x.get("running"))))
    }

    /// The monitor's instance is running.
    pub async fn monitor_running(bus: &Bus) -> bool {
        Self::instances(bus, "milkflint-banip")
            .await
            .and_then(|i| i.get("monitor").and_then(|m| m.get("running")).cloned())
            == Some(json!(true))
    }

    /// `apply_list(list, before, after)`: the change of a list's entries in
    /// banIP's loaded sets (the file is written by the caller).
    pub async fn apply_list(
        &self,
        list: &str,
        before: &[Entry],
        after: &[Entry],
        allow_pending: bool,
    ) -> Value {
        // Preserve first-seen order and last value without quadratic
        // scans of both lists when syncing a large local blocklist.
        fn keyed(entries: &[Entry]) -> IndexMap<String, &Entry> {
            entries
                .iter()
                .filter(|e| e.kind.is_address())
                .map(|e| (e.key(), e))
                .collect()
        }
        // an older banIP's start and restart would load its own copy of the
        // allowlist instead of the file
        if list == "allowlist" {
            let conf = Conf::load(&self.root, &["banip"]);
            self.drop_allowlist_backup(&conf);
        }
        if !self.table_loaded().await {
            return json!({ "applied": false });
        }
        let was = keyed(before);
        let now = keyed(after);
        let mut names = Vec::new();
        for (k, e) in &was {
            if !now.contains_key(k) && e.kind == Kind::Domain {
                names.push(e.value.clone().unwrap_or_default());
            }
        }
        for (k, e) in &now {
            if !was.contains_key(k) && e.kind == Kind::Domain {
                names.push(e.value.clone().unwrap_or_default());
            }
        }
        let resolved = self.resolve(&uc::uniq(names)).await;
        let lookup = |n: &str| resolved.get(n).cloned().unwrap_or_default();
        let have: Vec<String> = self.sets().await.into_iter().map(|(n, _)| n).collect();
        let mut gone = Vec::new();
        let mut add = Vec::new();
        for (k, e) in &was {
            if !now.contains_key(k) {
                for x in ml::elements_of(list, e, &lookup) {
                    if have.contains(&x.0) {
                        gone.push(x);
                    }
                }
            }
        }
        for (k, e) in &now {
            if !was.contains_key(k) {
                for x in ml::elements_of(list, e, &lookup) {
                    if have.contains(&x.0) {
                        add.push(x);
                    }
                }
            }
        }
        let cmd_of = |verb: &str, x: &(String, String)| {
            format!("{verb} element inet banIP {} {{ {} }}", x.0, x.1)
        };
        if allow_pending && self.big() {
            let mut all: Vec<String> = gone.iter().map(|x| cmd_of("destroy", x)).collect();
            all.extend(add.iter().map(|x| cmd_of("add", x)));
            self.nft_batch_bg(all);
            return json!({ "applied": true, "pending": true, "added": add.len(), "removed": gone.len(), "failed": 0 });
        }
        let (mut removed, mut added, mut failed) = (0_usize, 0_usize, 0_usize);
        let gone_cmds: Vec<String> = gone.iter().map(|x| cmd_of("destroy", x)).collect();
        if self.nft_batch(&gone_cmds).await {
            removed = gone.len();
        } else {
            for c in gone_cmds {
                if self.nft_batch(&[c]).await {
                    removed = removed.saturating_add(1);
                } else {
                    failed = failed.saturating_add(1);
                }
            }
        }
        let add_cmds: Vec<String> = add.iter().map(|x| cmd_of("add", x)).collect();
        if self.nft_batch(&add_cmds).await {
            added = add.len();
        } else {
            for c in add_cmds {
                if self.nft_batch(&[c]).await {
                    added = added.saturating_add(1);
                } else {
                    failed = failed.saturating_add(1);
                }
            }
        }
        json!({ "applied": true, "added": added, "removed": removed, "failed": failed })
    }

    /// `wireguard_ports(c)`: the UDP ports WireGuard listens on.
    pub fn wireguard_ports(network: Option<&Package>) -> Vec<String> {
        let mut out = Vec::new();
        for (_, s) in network.into_iter().flat_map(|p| p.of_type("interface")) {
            let lp = s.get_str("listen_port").unwrap_or_default();
            let digits = (1..=5).contains(&uc::c_str(lp).len())
                && uc::c_str(lp).bytes().all(|c| c.is_ascii_digit());
            let n = milkflint_core::uc::to_number(lp).as_i64().unwrap_or(0);
            if s.get_str("proto") == Some("wireguard")
                && s.get_str("disabled") != Some("1")
                && digits
                && n > 0
                && n < 65536
            {
                out.push(lp.to_owned());
            }
        }
        uc::uniq(out)
    }

    /// `inside_zones(c)`: each network's zone, and whether it's an inside
    /// one (no masquerading).
    pub fn inside_zones(firewall: Option<&Package>) -> HashMap<String, (Value, bool)> {
        let mut zones = HashMap::new();
        for (_, z) in firewall.into_iter().flat_map(|p| p.of_type("zone")) {
            if z.get_str("enabled") == Some("0") {
                continue;
            }
            for n in uc::as_list(z.get("network")) {
                let name = uc::uci_value(z.get("name"));
                let _: Option<(Value, bool)> =
                    zones.insert(n, (name, z.get_str("masq") != Some("1")));
            }
        }
        zones
    }

    /// `inside_networks(c, d)`: the router's inside networks.
    pub fn inside_networks(firewall: Option<&Package>, dump: &[Value]) -> Vec<Value> {
        let zones = Self::inside_zones(firewall);
        let mut out: Vec<Value> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for i in dump {
            let iface = uc::template(i.get("interface"));
            let Some((zone, inside)) = i
                .get("interface")
                .and_then(Value::as_str)
                .and_then(|n| zones.get(n))
            else {
                continue;
            };
            if !inside || !uc::truthy(i.get("up")) {
                continue;
            }
            let mut push = |a: &Value, mask_ok: bool| {
                if !mask_ok {
                    return;
                }
                let addr = a.get("address").and_then(Value::as_str).unwrap_or_default();
                let mask = a.get("mask");
                let bits = uc::plus(mask).as_i64().unwrap_or(0);
                if let Some(net) = ml::network(addr, bits, &uc::template(mask))
                    && seen.insert(net.clone())
                {
                    out.push(json!({ "iface": iface, "zone": zone, "net": net }));
                }
            };
            for key in ["ipv4-address", "ipv6-prefix-assignment"] {
                for a in i.get(key).and_then(Value::as_array).into_iter().flatten() {
                    push(a, true);
                }
            }
            for a in i
                .get("ipv6-address")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                push(a, uc::plus(a.get("mask")).as_f64() < 128.0);
            }
        }
        out
    }
}

/// The most names an alias is followed over.
const MAX_ALIASES: usize = 16;

/// A name's addresses in the answers: an alias's come under the name it
/// points to. Each name is read once. Without the ones a filter gives for a
/// blocked name (`0.0.0.0`), which are no server's.
fn follow(answers: &resolv::Answers, first: &str) -> Vec<String> {
    let mut names = vec![first];
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(name) = names.get(at).copied() {
        at = at.saturating_add(1);
        let Some((_, r)) = answers.iter().find(|(n, _)| n == name) else {
            continue;
        };
        out.extend(
            r.a.iter()
                .chain(&r.aaaa)
                .filter(|a| a.parse().is_ok_and(is_another_host))
                .cloned(),
        );
        for c in &r.cname {
            if names.len() < MAX_ALIASES && !names.contains(&c.as_str()) {
                names.push(c);
            }
        }
    }
    out
}

const fn is_another_host(a: IpAddr) -> bool {
    match a.to_canonical() {
        IpAddr::V4(a) => resolv::is_another_host(a),
        IpAddr::V6(a) => !(a.is_unspecified() || a.is_loopback() || a.is_multicast()),
    }
}

/// A handler on the feature's state.
type Shared<R> = Arc<Banip<R>>;

macro_rules! method {
    ($object:expr, $state:expr, $name:literal, $policy:expr, $args:ty, $f:path) => {
        $object.method_on(
            $state,
            $name,
            $policy,
            |s: Shared<R>, call: Call, a: $args| async move {
                Ok::<Value, HandlerError>($f(s, call, a).await)
            },
        )
    };
}

/// `milkflint.banip` on `state`.
pub fn objects_with<R: Runner + 'static>(state: Banip<R>) -> Vec<Object> {
    let s = Arc::new(state);
    let o = Object::new("milkflint.banip");
    let o = settings_methods(o, &s);
    let o = list_methods(o, &s);
    let o = set_methods(o, &s);
    vec![feed_methods(o, &s)]
}

fn settings_methods<R: Runner + 'static>(o: Object, s: &Shared<R>) -> Object {
    let o = method!(o, s, "status", wire::NONE, (), settings::status);
    let o = method!(o, s, "config", wire::NONE, (), settings::config);
    let o = method!(o, s, "set", wire::SET, wire::SetArgs, settings::set);
    let o = method!(
        o,
        s,
        "enable",
        wire::ENABLE,
        wire::EnableArgs,
        settings::enable
    );
    method!(
        o,
        s,
        "action",
        wire::ACTION,
        wire::ActionArgs,
        settings::action
    )
}

fn list_methods<R: Runner + 'static>(o: Object, s: &Shared<R>) -> Object {
    let o = method!(
        o,
        s,
        "list_get",
        wire::LIST_GET,
        wire::ListGetArgs,
        lists::list_get
    );
    let o = method!(
        o,
        s,
        "list_set",
        wire::LIST_SET,
        wire::ListArgs,
        lists::list_set
    );
    let o = method!(o, s, "entry", wire::ENTRY, wire::EntryArgs, lists::entry);
    let o = method!(
        o,
        s,
        "unblock",
        wire::ADDRESS,
        wire::AddressArgs,
        lists::unblock
    );
    method!(o, s, "allow", wire::ALLOW, wire::AllowArgs, lists::allow)
}

fn set_methods<R: Runner + 'static>(o: Object, s: &Shared<R>) -> Object {
    let o = method!(o, s, "search", wire::SEARCH, wire::SearchArgs, sets::search);
    let o = method!(o, s, "survey", wire::SURVEY, wire::SurveyArgs, sets::survey);
    let o = method!(o, s, "report", wire::REPORT, wire::ReportArgs, sets::report);
    let o = method!(o, s, "drops", wire::DROPS, wire::DropsArgs, sets::drops);
    method!(o, s, "log", wire::LOG, wire::LogArgs, sets::log)
}

fn feed_methods<R: Runner + 'static>(o: Object, s: &Shared<R>) -> Object {
    let o = method!(o, s, "feed", wire::FEED, wire::FeedArgs, feeds::feed);
    let o = method!(
        o,
        s,
        "feed_test",
        wire::FEED_TEST,
        wire::FeedTestArgs,
        feeds::feed_test
    );
    let o = method!(
        o,
        s,
        "lookup",
        wire::ADDRESS,
        wire::AddressArgs,
        feeds::lookup
    );
    let o = method!(
        o,
        s,
        "flush",
        wire::ADDRESS,
        wire::AddressArgs,
        feeds::flush
    );
    let o = method!(
        o,
        s,
        "install",
        wire::INSTALL,
        wire::InstallArgs,
        feeds::install
    );
    let o = method!(o, s, "mail_get", wire::NONE, (), feeds::mail_get);
    let o = method!(
        o,
        s,
        "mail_set",
        wire::MAIL_SET,
        wire::MailArgs,
        feeds::mail_set
    );
    method!(o, s, "mail_test", wire::NONE, (), feeds::mail_test)
}

/// The feature's objects, on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Banip::new(Root::system(), SystemRunner, Arc::new(SystemClock)).with_umask(0o077))
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "tests"
)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;

    use milkflint_sys::{FakeClock, FakeRunner, Output};
    use milkflint_ubus::testing::FakeUbusd;

    use super::*;

    const NOW: u64 = 1_795_990_000;

    fn put(dir: &Path, path: &str, text: &str) {
        let p = dir.join(path.trim_start_matches('/'));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
    }

    fn exe(dir: &Path, path: &str) {
        put(dir, path, "#!/bin/sh\n");
        let p = dir.join(path.trim_start_matches('/'));
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn read(dir: &Path, path: &str) -> String {
        std::fs::read_to_string(dir.join(path.trim_start_matches('/'))).unwrap_or_default()
    }

    /// A router with banIP installed, off, its catalogue and rules there.
    fn router() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        exe(d, SERVICE);
        exe(d, INIT);
        put(
            d,
            "/etc/config/banip",
            "config banip 'global'\n\toption ban_enabled '0'\n",
        );
        put(
            d,
            "/etc/config/milkflint",
            "config mode 'mode'\n\toption mode 'router'\n",
        );
        put(
            d,
            "/proc/meminfo",
            "MemTotal:  493076 kB\nMemAvailable: 384568 kB\n",
        );
        put(d, "/proc/cpuinfo", "processor\t: 0\nprocessor\t: 1\n");
        put(
            d,
            FEEDS,
            "{ \"debl\": { \"url_4\": \"https://a.b/c\", \"rule\": \"feed 1\", \"descr\": \"debl\" } }\n",
        );
        put(d, COUNTRIES, "de\tRIPE\tGermany\nfr\tRIPE\tFrance\n");
        for f in ["banip-options.json", "banip-meta.json"] {
            let src = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../../package/milkflint/milkflint-ui/files/features/banip/bin")
                .join(f);
            put(
                d,
                &format!("{LIBEXEC}/{f}"),
                &std::fs::read_to_string(src).unwrap(),
            );
        }
        std::fs::create_dir_all(d.join("tmp")).unwrap();
        dir
    }

    /// `milkflint.banip` served on a pretend ubusd, and a client of it.
    async fn served(dir: &Path, runner: FakeRunner) -> (FakeUbusd, Bus, Bus) {
        let fake = FakeUbusd::start().unwrap();
        let banip = Banip::new(Root::at(dir), runner, Arc::new(FakeClock::new(NOW)));
        let server = Bus::start_at(fake.path(), objects_with(banip));
        server.connected(Duration::from_secs(5)).await.unwrap();
        let client = Bus::start_at(fake.path(), Vec::new());
        client.connected(Duration::from_secs(5)).await.unwrap();
        (fake, server, client)
    }

    async fn call(client: &Bus, method: &str, args: Value) -> Value {
        client.call("milkflint.banip", method, &args).await.unwrap()
    }

    fn seen(runner: &FakeRunner) -> Vec<String> {
        runner.seen().iter().map(Cmd::display).collect()
    }

    #[tokio::test]
    async fn status_off_and_not_installed() {
        let dir = router();
        let (_u, _s, client) = served(dir.path(), FakeRunner::new()).await;
        let st = call(&client, "status", json!({})).await;
        assert_eq!(st["state"], "off");
        assert_eq!(
            st["schedule"],
            json!({ "schedule": "daily", "time": "04:00", "day": 0, "next": 1_796_011_200 })
        );
        assert_eq!(
            st["memory"],
            json!({ "total_kb": 493_076, "available_kb": 384_568 })
        );
        let keys: Vec<&str> = st.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys.first(), Some(&"installed"));
        assert_eq!(keys.last(), Some(&"now"));
        std::fs::remove_file(dir.path().join(INIT.trim_start_matches('/'))).unwrap();
        assert_eq!(
            call(&client, "status", json!({})).await,
            json!({ "installed": false })
        );
        assert_eq!(
            call(&client, "set", json!({})).await,
            json!({ "error": "not_installed" })
        );
    }

    #[tokio::test]
    async fn lists_written_checked_and_refused() {
        let dir = router();
        let d = dir.path();
        // what blocking mustn't reach, as cached ten minutes
        put(
            d,
            PROTECTED,
            "{ \"until\": 9999999999, \"list\": [ { \"address\": \"192.168.1.0/24\", \"what\": \"inside\", \"name\": \"lan\" } ] }",
        );
        let (_u, _s, client) = served(d, FakeRunner::new()).await;
        let r = call(
            &client,
            "list_set",
            json!({ "list": "allowlist", "text": "# home\n10.9.9.0/24   # mine  \n\n1.2.3.4\n\n" }),
        )
        .await;
        assert_eq!(r, json!({ "ok": true, "applied": false }));
        assert_eq!(
            read(d, ALLOWLIST),
            "# home\n10.9.9.0/24   # mine\n\n1.2.3.4\n"
        );
        let r = call(
            &client,
            "list_set",
            json!({ "list": "allowlist", "text": " 1.2.3.4\n127.0.0.1\n" }),
        )
        .await;
        assert_eq!(r["error"], "invalid");
        assert_eq!(
            r["problems"],
            json!([
                { "line": 1, "reason": "indent", "text": " 1.2.3.4" },
                { "line": 2, "reason": "address", "text": "127.0.0.1" },
            ])
        );
        let r = call(
            &client,
            "entry",
            json!({ "list": "blocklist", "op": "add", "value": "192.168.1.9" }),
        )
        .await;
        assert_eq!(
            r,
            json!({ "error": "lockout", "lockouts": [
            { "entry": "192.168.1.9", "line": null, "what": "inside", "name": "lan", "address": "192.168.1.0/24" },
        ] })
        );
        let r = call(
            &client,
            "entry",
            json!({ "list": "blocklist", "op": "add", "value": "198.51.100.7", "comment": "bad" }),
        )
        .await;
        assert_eq!(r, json!({ "ok": true, "applied": false }));
        assert_eq!(
            read(d, BLOCKLIST),
            format!("198.51.100.7{}# bad\n", " ".repeat(33))
        );
        let r = call(
            &client,
            "entry",
            json!({ "list": "blocklist", "op": "add", "value": "198.51.100.7" }),
        )
        .await;
        assert_eq!(r, json!({ "ok": true, "applied": false, "already": true }));
        let r = call(
            &client,
            "entry",
            json!({ "list": "blocklist", "op": "remove", "value": "198.51.100.7" }),
        )
        .await;
        assert_eq!(r, json!({ "ok": true, "applied": false }));
        assert_eq!(read(d, BLOCKLIST), "");
        let r = call(
            &client,
            "entry",
            json!({ "list": "allowlist", "op": "add", "value": "1.2.3.4", "comment": "a#b" }),
        )
        .await;
        assert_eq!(r, json!({ "error": "value" }));
    }

    /// A pretend DNS server: `a.b.c.d` for every name's A, or no such name.
    /// It takes a moment when it has one, so one that refuses is first.
    async fn dns_server(address: Option<[u8; 4]>) -> SocketAddr {
        let sock = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let at = sock.local_addr().unwrap();
        drop(tokio::spawn(async move {
            let mut buf = [0_u8; 512];
            while let Ok((n, from)) = sock.recv_from(&mut buf).await {
                let mut r = buf[..n].to_vec();
                (r[2], r[3]) = (0x81, 0x80);
                match address {
                    // type A
                    Some(a) if buf[n - 3] == 1 => {
                        tokio::time::sleep(Duration::from_millis(30)).await;
                        r[7] = 1;
                        r.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
                        r.extend_from_slice(&a);
                    }
                    Some(_) => {}
                    None => r[3] |= 3,
                }
                let _ = sock.send_to(&r, from).await;
            }
        }));
        at
    }

    /// A router whose encrypted DNS is on or off, with these bootstrap servers.
    fn encrypted_dns(
        dir: &tempfile::TempDir,
        on: bool,
        bootstrap: &[SocketAddr],
    ) -> Banip<FakeRunner> {
        let list: Vec<String> = bootstrap
            .iter()
            .map(|b| format!("\tlist bootstrap '{b}'\n"))
            .collect();
        let list = list.concat();
        put(
            dir.path(),
            "/etc/config/dnsproxy",
            &format!(
                "config dnsproxy 'global'\n\toption enabled '{}'\n\nconfig dnsproxy 'servers'\n\tlist upstream 'https://dns.example/dns-query'\n{list}",
                u8::from(on)
            ),
        );
        put(
            dir.path(),
            "/etc/config/system",
            "config timeserver 'ntp'\n\tlist server 'ntp.example'\n",
        );
        Banip::new(
            Root::at(dir.path()),
            FakeRunner::new(),
            Arc::new(FakeClock::new(NOW)),
        )
    }

    /// What's protected of the names ending in `example`.
    async fn named(banip: &Banip<FakeRunner>) -> Vec<Value> {
        let fake = FakeUbusd::start().unwrap();
        let bus = Bus::start_at(fake.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();
        banip
            .protected_addresses(&bus)
            .await
            .into_iter()
            .filter(|p| p["name"].as_str().is_some_and(|n| n.contains("example")))
            .collect()
    }

    /// The router's own DNS goes through the first encrypted server, and one
    /// that filters may refuse the other servers' names: they're protected at
    /// the addresses dnsproxy finds them at.
    #[tokio::test]
    async fn an_encrypted_dns_server_is_protected_behind_a_filter() {
        let dns = json!({ "address": "192.0.2.53", "what": "dns", "name": "dns.example" });
        // the filter is a bootstrap server too, and the first to answer: with
        // no such name, or with an address that's no server's
        for blocked in [None, Some([0, 0, 0, 0])] {
            let dir = router();
            let filter = dns_server(blocked).await;
            let good = dns_server(Some([192, 0, 2, 53])).await;
            let mut banip = encrypted_dns(&dir, true, &[filter, good]);
            banip.dns = Some(vec![filter]);
            // not the time server: an ordinary name, for the router's own DNS alone
            assert_eq!(
                named(&banip).await,
                std::slice::from_ref(&dns),
                "{blocked:?}"
            );
        }
        // encrypted DNS is off: its servers' names go to nobody new
        let dir = router();
        let good = dns_server(Some([192, 0, 2, 53])).await;
        let mut banip = encrypted_dns(&dir, false, &[good]);
        banip.dns = Some(vec![dns_server(None).await]);
        assert_eq!(named(&banip).await, Vec::<Value>::new());
    }

    /// The router's own DNS doesn't know the server's name, but it's the
    /// protected one: an entry with it blocks as one with its address does.
    #[tokio::test]
    async fn an_entry_that_names_a_dns_server_is_a_lockout() {
        let dir = router();
        let good = dns_server(Some([192, 0, 2, 53])).await;
        let mut banip = encrypted_dns(&dir, true, &[good]);
        // which gives every blocked name 0.0.0.0
        banip.dns = Some(vec![dns_server(Some([0, 0, 0, 0])).await]);
        let prot = named(&banip).await;
        let entries = ml::parse_list("192.0.2.53\nads.example\ndns.example\n");
        let hits = banip.lockouts(&entries, &prot).await;
        let of: Vec<_> = hits.iter().map(|h| h["entry"].clone()).collect();
        assert_eq!(of, [json!("192.0.2.53"), json!("dns.example")]);
    }

    /// Names that are all each other's aliases, as a reply may have it.
    #[test]
    fn every_alias_is_read_once() {
        let names: Vec<String> = (0..40).map(|i| format!("n{i}.example")).collect();
        let answers: resolv::Answers = names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let record = resolv::Record {
                    a: vec![format!("192.0.2.{i}")],
                    cname: names.clone(),
                    ..Default::default()
                };
                (n.clone(), record)
            })
            .collect();
        let found = follow(&answers, "n0.example");
        assert_eq!(found.len(), MAX_ALIASES);
        assert_eq!(uc::uniq(found.clone()), found);
        assert_eq!(follow(&answers, "other.example"), Vec::<String>::new());
    }

    #[test]
    fn addresses_a_filter_gives_are_no_servers() {
        let record = resolv::Record {
            a: ["0.0.0.0", "127.0.0.1", "192.0.2.1"]
                .map(str::to_owned)
                .to_vec(),
            aaaa: ["::", "::1", "::ffff:0.0.0.0", "2001:db8::1"]
                .map(str::to_owned)
                .to_vec(),
            ..Default::default()
        };
        assert_eq!(
            follow(&vec![("dns.example".to_owned(), record)], "dns.example"),
            ["192.0.2.1", "2001:db8::1"]
        );
    }

    #[tokio::test]
    async fn mail_logins_without_white_space() {
        let dir = router();
        let d = dir.path();
        let (_u, _s, client) = served(d, FakeRunner::new()).await;
        let args = |user: &str| json!({ "host": "smtp.example.org", "port": 587, "tls": "starttls", "user": user, "password": "pw", "from": "me@example.org" });
        for bad in ["my user", "me\nlogfile /tmp/x", "a\"b", "tab\there"] {
            assert_eq!(
                call(&client, "mail_set", args(bad)).await,
                json!({ "error": "user" }),
                "{bad:?}"
            );
        }
        assert_eq!(read(d, MSMTPRC), "");
        assert_eq!(
            call(&client, "mail_set", args("dennis")).await,
            json!({ "ok": true })
        );
        let rc = read(d, MSMTPRC);
        assert!(rc.contains("\nuser dennis\npassword pw\n"), "{rc}");
        let mode = std::fs::metadata(d.join("etc/msmtprc"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let got = call(&client, "mail_get", json!({})).await;
        assert_eq!(
            (
                got["user"].clone(),
                got["tls"].clone(),
                got["password"].clone()
            ),
            (json!("dennis"), json!("starttls"), json!(true))
        );
    }

    #[tokio::test]
    async fn settings_through_uci_batch() {
        let dir = router();
        let runner = FakeRunner::new().answer("/sbin/uci batch", Output::ok(""));
        let (_u, _s, client) = served(dir.path(), runner.clone()).await;
        let r = call(
            &client,
            "set",
            json!({ "options": { "ban_debug": "2", "ban_enabled": "1" } }),
        )
        .await;
        assert_eq!(
            r,
            json!({ "error": "invalid", "problems": [
            { "field": "ban_debug", "reason": "bool" },
            { "field": "ban_enabled", "reason": "not_settable" },
        ] })
        );
        let r = call(
            &client,
            "set",
            json!({ "options": { "ban_debug": "1", "ban_trigger": ["wan"] } }),
        )
        .await;
        assert_eq!(
            r,
            json!({ "ok": true, "action": null, "changed": ["ban_debug", "ban_trigger"], "memory": null })
        );
        let ran = seen(&runner);
        assert!(ran.iter().any(|c| c == "/sbin/uci batch"), "{ran:?}");
        assert!(
            ran.iter()
                .any(|c| c == "/etc/init.d/milkflint-banip reload"),
            "{ran:?}"
        );
        // banIP off: no run started
        assert!(!ran.iter().any(|c| c.starts_with(ACTION)), "{ran:?}");
    }

    #[tokio::test]
    async fn the_sync_process_waits_for_a_large_tables_allowlist_change() {
        let dir = router();
        put(dir.path(), RUNTIME, r#"{"element_count":"150 000"}"#);
        let runner = FakeRunner::new()
            .answer("/usr/sbin/nft -t list chain", Output::ok(""))
            .answer("/usr/sbin/nft -tj list sets", Output::ok(
                r#"{"nftables":[{"set":{"table":"banIP","name":"allowlist.v4","type":"ipv4_addr"}}]}"#))
            .answer("/usr/sbin/nft -f -", Output::ok(""));
        let b = Banip::new(
            Root::at(dir.path()),
            runner.clone(),
            Arc::new(FakeClock::new(NOW)),
        );
        let changes = ml::parse_list("192.0.2.0/24\n192.0.2.0/24\n");
        let reply = b.apply_list("allowlist", &[], &changes, false).await;
        assert_eq!(
            reply,
            json!({"applied": true, "added": 1, "removed": 0, "failed": 0})
        );
        assert!(
            runner.seen().contains(
                &Banip::<FakeRunner>::nft(&["-f", "-"])
                    .stdin("add element inet banIP allowlist.v4 { 192.0.2.0/24 }\n")
            )
        );
    }

    #[tokio::test]
    async fn only_complete_table_dumps_replace_the_cached_copy() {
        let dir = router();
        let name = format!("{SETS_DIR}/feed.v4.tsv");
        put(dir.path(), &name, "old\n");
        let dump = [
            "table inet banIP {",
            "\tset feed.v4 {",
            "\t\telements = { 192.0.2.1 }",
            "\t}",
            "}",
        ];
        let runner = FakeRunner::new()
            .answer("/usr/sbin/nft -t list chain", Output::ok(""))
            .answer("/usr/sbin/nft -t list chain", Output::ok(""))
            .stream("/usr/sbin/nft list table inet banIP", &dump[..4])
            .stream("/usr/sbin/nft list table inet banIP", &dump);
        let b = Banip::new(Root::at(dir.path()), runner, Arc::new(FakeClock::new(NOW)));
        assert!(!b.dump_sets().await);
        assert_eq!(read(dir.path(), &name), "old\n");
        assert!(b.dump_sets().await);
        assert_eq!(read(dir.path(), &name), "192.0.2.1\t\t\n");
    }

    #[tokio::test]
    async fn a_set_paged_from_its_listing() {
        let dir = router();
        let d = dir.path();
        let sets = r#"{"nftables": [{"set": {"family": "inet", "name": "blocklist.v4", "table": "banIP", "type": "ipv4_addr"}}, {"set": {"name": "x", "table": "fw4"}}]}"#;
        let runner = FakeRunner::new()
            .answer(
                "/usr/sbin/nft -tj list sets table inet banIP",
                Output::ok(sets),
            )
            .stream(
                "/usr/sbin/nft list set inet banIP blocklist.v4",
                &[
                    "table inet banIP {",
                    "\tset blocklist.v4 {",
                    "\t\ttype ipv4_addr",
                    "\t\telements = { 192.0.2.7, 198.51.100.0/24 timeout 2h expires 1h59m,",
                    "\t\t\t     203.0.113.9 counter packets 4 bytes 240 }",
                    "\t}",
                    "}",
                ],
            );
        let (_u, _s, client) = served(d, runner).await;
        let r = call(
            &client,
            "survey",
            json!({ "set": "blocklist.v4", "limit": 2, "filter": "." }),
        )
        .await;
        assert_eq!(r["total"], 3);
        assert_eq!(r["matched"], 3);
        assert_eq!(
            r["elements"],
            json!([
                { "value": "192.0.2.7", "packets": null, "expires": null },
                { "value": "198.51.100.0/24", "packets": null, "expires": "1h59m" },
            ])
        );
        // the listing kept as `cmd()` gave it: its last line's empty field trimmed
        assert_eq!(
            read(d, &format!("{DIR}/survey-blocklist.v4.tsv")),
            "192.0.2.7\t\t\n198.51.100.0/24\t\t1h59m\n203.0.113.9\t4\n"
        );
        assert_eq!(
            call(&client, "survey", json!({ "set": "nosuch.v4" })).await,
            json!({ "error": "no_set" })
        );
        assert_eq!(read(d, REPORT_WATCH), NOW.to_string());
    }

    #[tokio::test]
    async fn report_watch_touched_by_page_reads() {
        let dir = router();
        let d = dir.path();
        let (_u, _s, client) = served(d, FakeRunner::new()).await;
        // home-page status and explicit refresh don't arm the monitor's watch
        let _ = call(&client, "status", json!({})).await;
        assert_eq!(read(d, REPORT_WATCH), "");
        let _ = call(&client, "report", json!({ "refresh": true })).await;
        assert_eq!(read(d, REPORT_WATCH), "");
        let _ = call(&client, "report", json!({})).await;
        assert_eq!(read(d, REPORT_WATCH), NOW.to_string());
        std::fs::remove_file(d.join(REPORT_WATCH.trim_start_matches('/'))).unwrap();
        let _ = call(&client, "search", json!({ "query": "" })).await;
        assert_eq!(read(d, REPORT_WATCH), "");
        let _ = call(&client, "search", json!({ "query": "198.51.100.7" })).await;
        assert_eq!(read(d, REPORT_WATCH), NOW.to_string());
    }

    async fn run_monitor_step(d: &Path) -> (Vec<String>, Value) {
        let tick_line =
            format!("Sun Nov 29 18:50:13 2026 [{NOW}.123] user.info banIP-1.9.2[1]: ok");
        let runner = FakeRunner::new()
            .answer(
                "/usr/sbin/nft -t list chain inet banIP _reject",
                Output::ok(""),
            )
            .answer(
                "/usr/sbin/nft -t list chain inet banIP _reject",
                Output::ok(""),
            )
            .answer(
                "/usr/sbin/nft -t list chain inet banIP _reject",
                Output::ok(""),
            )
            .stream("/usr/sbin/nft list table inet banIP", &[])
            .stream("/sbin/logread -f -t -l 1000000 -e banIP", &[&tick_line]);
        let banip = Banip::new(Root::at(d), runner.clone(), Arc::new(FakeClock::new(NOW)));
        let code = monitor::run_with(
            &banip,
            Box::pin(std::future::pending()),
            Duration::from_secs(30),
        )
        .await;
        assert_eq!(code, 1);
        let state: Value = serde_json::from_str(&read(d, STATE)).unwrap();
        (seen(&runner), state)
    }

    #[tokio::test]
    async fn monitor_half_hourly_report_requires_watch_and_caps_entries() {
        let seed = |d: &Path, entries: &str| {
            put(
                d,
                STATE,
                &json!({
                    "version": 1,
                    "report_at": NOW - 1800,
                    "last": { "ok": true },
                })
                .to_string(),
            );
            put(
                d,
                RUNTIME,
                &json!({
                    "status": "active",
                    "element_count": entries,
                    "last_run": "run-1",
                })
                .to_string(),
            );
            put(
                d,
                &format!("{SETS_DIR}/.stamp"),
                &json!({ "at": NOW - 1800, "run": "run-1" }).to_string(),
            );
        };
        let report_cmd = format!("{ACTION} report");

        // 1. Unwatched: half-hourly rebuild is skipped completely.
        let dir = router();
        let d = dir.path();
        seed(d, "1 234");
        let (ran, state) = run_monitor_step(d).await;
        assert!(!ran.iter().any(|c| c == &report_cmd), "{ran:?}");
        assert!(
            !ran.iter()
                .any(|c| c == "/usr/sbin/nft list table inet banIP"),
            "{ran:?}"
        );
        assert_eq!(state["report_at"], NOW - 1800);

        // 2. Watched: runs via banip-action report and advances report_at.
        put(d, REPORT_WATCH, &(NOW - 60).to_string());
        let (ran, state) = run_monitor_step(d).await;
        assert!(ran.iter().any(|c| c == &report_cmd), "{ran:?}");
        assert_eq!(state["report_at"], NOW);

        // 3. Over REPORT_MAX: skips banip-action report AND advances report_at
        // so the monitor does not re-dump sets every 30 s.
        seed(d, "250 000");
        put(d, REPORT_WATCH, &(NOW - 60).to_string());
        let (ran, state) = run_monitor_step(d).await;
        assert!(
            ran.iter()
                .any(|c| c == "/usr/sbin/nft list table inet banIP"),
            "{ran:?}"
        );
        assert!(!ran.iter().any(|c| c == &report_cmd), "{ran:?}");
        assert_eq!(state["report_at"], NOW);
    }

    #[tokio::test]
    async fn the_monitor_follows_the_log() {
        let dir = router();
        let d = dir.path();
        let line = |t: u64, level: &str, tag: &str, msg: &str| {
            format!("Sun Nov 29 18:50:13 2026 [{t}.123] {level} {tag}: {msg}")
        };
        // the series starts at the first line's slot: a line from before it
        // isn't counted (the start's), one in a later slot is
        let lines = [
            line(
                NOW - 300,
                "kern.warn",
                "kernel",
                "banIP/inbound/drop/debl.v4: IN=eth1 SRC=198.51.100.7 DST=10.0.2.15 PROTO=TCP SPT=1 DPT=22",
            ),
            line(
                NOW - 299,
                "user.info",
                "banIP-1.9.2[1]",
                "start banIP processing (restart)",
            ),
            line(
                NOW - 298,
                "user.info",
                "banIP-1.9.2[1]",
                "download for feed 'country.v4/us' failed",
            ),
            line(
                NOW - 600,
                "kern.warn",
                "kernel",
                "banIP/inbound/drop/old.v4: an old line, skipped",
            ),
            line(
                NOW - 10,
                "user.info",
                "banIP-1.9.2[1]",
                "finish banIP processing",
            ),
        ];
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let runner = FakeRunner::new().stream("/sbin/logread -f -t -l 1000000 -e banIP", &refs);
        let banip = Banip::new(Root::at(d), runner, Arc::new(FakeClock::new(NOW)));
        let code = monitor::run_with(
            &banip,
            Box::pin(std::future::pending()),
            Duration::from_secs(30),
        )
        .await;
        assert_eq!(code, 1);
        let state: Value = serde_json::from_str(&read(d, STATE)).unwrap();
        assert_eq!(state["run"], Value::Null);
        assert_eq!(state["last"]["action"], "restart");
        assert_eq!(
            state["last"]["results"],
            json!({ "country.v4": "download" })
        );
        assert_eq!(state["last"]["ok"], true);
        assert_eq!(state["series"]["logged"], json!([1, 0]));
        assert_eq!(
            read(d, DROPS),
            format!(
                "{}\tin\t\tdrop\tdebl.v4\teth1\t\t198.51.100.7\t10.0.2.15\ttcp\t1\t22\t\n",
                NOW - 300
            )
        );
    }
}
