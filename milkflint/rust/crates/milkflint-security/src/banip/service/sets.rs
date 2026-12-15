//! Searching banIP's sets, paging a set's elements (`survey`), banIP's
//! report, the drops the monitor keeps, and banIP's system log lines.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use milkflint_core::fs::FileLock;
use milkflint_sys::{Clock, Cmd, Root, Runner};
use milkflint_ubus::Call;
use serde_json::{Map, Value, json};

use super::{
    ALLOWLIST, BLOCKLIST, Banip, Conf, DIR, DROPS, DROPS_OLD, EVENTS, NFT, REPLY, SETS_DIR, fail,
    ok, str_max,
};
use crate::banip::model::drops::{self, Filter};
use crate::banip::model::lists::{self, Entry, Kind};
use crate::banip::model::nft::{self as nftm, Dump, DumpLine, Survey};
use crate::banip::model::uc;
use crate::banip::wire;

const SURVEY_TTL: i64 = 120;
const LOGREAD: &str = "/sbin/logread";

/// Whether a set is the allowlist's or the blocklist's.
pub(super) fn is_local(set: &str) -> bool {
    set.starts_with("allowlist.") || set.starts_with("blocklist.")
}

/// Copies banIP's sets (all but the allowlist's and blocklist's) into
/// `SETS_DIR`, with `.stamp` recording the run they came from.
async fn dump_sets_into<R: Runner>(
    root: &Root,
    runner: &R,
    clock: &dyn Clock,
    last_run: Value,
    umask: u32,
) -> bool {
    let loaded = runner
        .run(
            Cmd::new(NFT)
                .args(["-t", "list", "chain", "inet", "banIP", "_reject"])
                .timeout(Duration::from_secs(60)),
        )
        .await
        .is_ok_and(|o| o.success());
    if !loaded {
        return false;
    }
    // `mkdir(DIR, 0o755)`, `rm -rf tmp && mkdir -p tmp`
    let dir_mode = |mode: u32| {
        let mut b = DirBuilder::new();
        let _: &mut DirBuilder = b.mode(mode & !umask);
        b
    };
    dir_mode(0o755)
        .recursive(true)
        .create(root.path(DIR))
        .unwrap_or(());
    // Never block the runtime waiting for a concurrent dump: it needs
    // that same runtime to drain nft's pipe and release the lock.
    let Ok(Some(_sets_lock)) = FileLock::try_acquire(&root.path(format!("{DIR}/sets.lock"))) else {
        return false;
    };
    let tmp = format!("{SETS_DIR}.new.{}", std::process::id());
    let tmp_path = root.path(&tmp);
    fs::remove_dir_all(&tmp_path).unwrap_or(());
    if dir_mode(0o777).recursive(true).create(&tmp_path).is_err() {
        return false;
    }
    let Ok(mut lines) = runner.lines(Cmd::new(NFT).args(["list", "table", "inet", "banIP"])) else {
        fs::remove_dir_all(&tmp_path).unwrap_or(());
        return false;
    };
    let mut dump = Dump::new();
    let mut files: HashMap<String, BufWriter<File>> = HashMap::new();
    let mut write_err = false;
    let mut complete = false;
    while let Some(line) = lines.next().await {
        // nft's table close is unindented. An interrupted dump (including
        // empty stdout) must leave the last complete snapshot in place.
        complete = line == "}";
        if let DumpLine::Elements(name, rows, ended) = dump.line(&line) {
            if !is_local(&name) && !rows.is_empty() {
                let entry = match files.entry(name.clone()) {
                    std::collections::hash_map::Entry::Occupied(o) => Some(o.into_mut()),
                    std::collections::hash_map::Entry::Vacant(v) => {
                        let path = root.path(format!("{tmp}/{name}.tsv"));
                        OpenOptions::new()
                            .write(true)
                            .create(true)
                            .truncate(true)
                            .mode(0o666 & !umask)
                            .open(path)
                            .ok()
                            .map(|f| v.insert(BufWriter::new(f)))
                    }
                };
                if let Some(w) = entry {
                    for row in rows {
                        if w.write_all(row.as_bytes()).is_err() || w.write_all(b"\n").is_err() {
                            write_err = true;
                        }
                    }
                } else {
                    write_err = true;
                }
            }
            if ended
                && let Some(mut w) = files.remove(&name)
                && w.flush().is_err()
            {
                write_err = true;
            }
        }
    }
    for (_, mut w) in files {
        if w.flush().is_err() {
            write_err = true;
        }
    }
    if write_err || !complete {
        fs::remove_dir_all(&tmp_path).unwrap_or(());
        return false;
    }
    let now = i64::try_from(clock.unix_secs()).unwrap_or(i64::MAX);
    let stamp = milkflint_core::ucjson::to_string(&json!({ "at": now, "run": last_run }));
    if root
        .write_atomic(format!("{tmp}/.stamp"), stamp.as_bytes(), 0o666 & !umask)
        .is_err()
    {
        fs::remove_dir_all(&tmp_path).unwrap_or(());
        return false;
    }
    let sets_path = root.path(SETS_DIR);
    fs::remove_dir_all(&sets_path).unwrap_or(());
    if fs::rename(&tmp_path, &sets_path).is_err() {
        fs::remove_dir_all(&tmp_path).unwrap_or(());
        return false;
    }
    true
}

/// A copy's set name, when `file` is `<set>.<fam>.tsv` (not a dot file,
/// as `glob('*')` skips them).
fn tsv_of<'a>(file: &'a str, fam: &str) -> Option<&'a str> {
    let set = file.strip_suffix(".tsv")?;
    let (_, last) = set.rsplit_once('.')?;
    (last == fam && !file.starts_with('.')).then_some(set)
}

/// One row from a set's TSV (`<element>\t<packets>\t<expires>`).
fn find_row(set: &str, cols: &[&str], copy: bool) -> Value {
    let element = cols.first().copied().unwrap_or_default();
    let packets = cols
        .get(1)
        .copied()
        .filter(|s| !s.is_empty())
        .map_or(Value::Null, |s| uc::num(milkflint_core::uc::to_number(s)));
    let expires = cols
        .get(2)
        .copied()
        .filter(|s| !s.is_empty())
        .map_or(Value::Null, |s| json!(s));
    json!({
        "set": set,
        "element": element,
        "packets": packets,
        "expires": expires,
        "copy": copy,
    })
}

/// Resets an atomic guard on drop.
struct FlagGuard(Arc<AtomicBool>);

impl Drop for FlagGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl<R: Runner + 'static> Banip<R> {
    /// Copies banIP's sets (all but the allowlist's and blocklist's) to
    /// [`SETS_DIR`].
    pub async fn dump_sets(&self) -> bool {
        let last_run = uc::field(self.runtime().as_ref(), "last_run");
        dump_sets_into(
            &self.root,
            &*self.runner,
            &*self.clock,
            last_run,
            self.umask,
        )
        .await
    }

    /// Starts [`Self::dump_sets`] in the background (one at a time).
    pub fn dump_sets_bg(&self) {
        if self
            .dumping
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let guard = FlagGuard(Arc::clone(&self.dumping));
        let root = self.root.clone();
        let runner = Arc::clone(&self.runner);
        let clock = Arc::clone(&self.clock);
        let last_run = uc::field(self.runtime().as_ref(), "last_run");
        let umask = self.umask;
        drop(tokio::spawn(async move {
            let _guard = guard;
            let _: bool = dump_sets_into(&root, &*runner, &*clock, last_run, umask).await;
        }));
    }

    /// Whether the copy in [`SETS_DIR`] matches banIP's last run.
    pub fn dump_fresh(&self) -> bool {
        let Some(st) = self.read_json(&format!("{SETS_DIR}/.stamp")) else {
            return false;
        };
        uc::field(Some(&st), "run") == uc::field(self.runtime().as_ref(), "last_run")
    }

    /// `<element>\t<packets>\t<expires>` lines of one set as loaded now.
    pub async fn set_lines(&self, set: &str) -> Vec<String> {
        if !nftm::set_name_ok(set) {
            return Vec::new();
        }
        let Ok(mut lines) = self
            .runner
            .lines(Cmd::new(NFT).args(["list", "set", "inet", "banIP", set]))
        else {
            return Vec::new();
        };
        let mut dump = Dump::new();
        let mut rows = Vec::new();
        while let Some(line) = lines.next().await {
            // a set listed alone is indented one step more than in the table's listing
            let adjusted = line.strip_prefix("\t\tset ");
            let feed_line = adjusted.map(|r| format!("\tset {r}"));
            let input = feed_line.as_deref().unwrap_or(&line);
            if let DumpLine::Elements(_, got, _) = dump.line(input) {
                rows.extend(got);
            }
        }
        // `cmd()`'s output, trimmed whole (the last line's empty fields
        // too), split, without the empty lines
        uc::trim(&rows.join("\n"))
            .split('\n')
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// Where an address (or a network) is in banIP's sets: its own sets
    /// from the copy in [`SETS_DIR`], the allowlist's and blocklist's as
    /// loaded now.
    pub async fn find(&self, addr: &str) -> Vec<Value> {
        let Some(n) = lists::cidr(addr) else {
            return Vec::new();
        };
        if !self.dump_fresh()
            && uc::get(self.runtime().as_ref(), "status").and_then(Value::as_str) == Some("active")
        {
            if self.big() {
                self.dump_sets_bg();
            } else {
                let _: bool = self.dump_sets().await;
            }
        }
        let mut out = Vec::new();
        let fam = if n.fam == 4 { "v4" } else { "v6" };
        if n.fam == 4 {
            let b = |i: usize| n.bytes.get(i).copied().unwrap_or(0);
            let lo = f64::from(u32::from_be_bytes([b(0), b(1), b(2), b(3)]));
            let size = f64::from(32_u32.saturating_sub(n.bits)).exp2();
            let qlo = lo - (lo % size);
            let qhi = qlo + size - 1.0;
            for name in self.root.list(SETS_DIR) {
                // `glob(SETS_DIR/*.v4.tsv)`
                let Some(set) = tsv_of(&name, "v4") else {
                    continue;
                };
                let Ok(file) = File::open(self.root.path(format!("{SETS_DIR}/{name}"))) else {
                    continue;
                };
                for line in BufReader::new(file).lines().map_while(Result::ok) {
                    let cols: Vec<&str> = line.split('\t').collect();
                    let first = cols.first().copied().unwrap_or_default();
                    let (a, b_hi) = nftm::v4_span(first);
                    if qlo <= b_hi && qhi >= a {
                        out.push(find_row(set, &cols, true));
                    }
                }
            }
        } else {
            for name in self.root.list(SETS_DIR) {
                let Some(set) = tsv_of(&name, "v6") else {
                    continue;
                };
                let Ok(file) = File::open(self.root.path(format!("{SETS_DIR}/{name}"))) else {
                    continue;
                };
                for line in BufReader::new(file).lines().map_while(Result::ok) {
                    let cols: Vec<&str> = line.split('\t').collect();
                    let first = cols.first().copied().unwrap_or_default();
                    if !first.is_empty() && lists::element_matches(&n, first) {
                        out.push(find_row(set, &cols, true));
                    }
                }
            }
        }
        for list in ["allowlist", "blocklist"] {
            let set = format!("{list}.{fam}");
            for line in self.set_lines(&set).await {
                let cols: Vec<&str> = line.split('\t').collect();
                let first = cols.first().copied().unwrap_or_default();
                if lists::element_matches(&n, first) {
                    out.push(find_row(&set, &cols, false));
                }
            }
        }
        out
    }
}

fn line_info(e: &Entry) -> Value {
    json!({ "line": e.line, "value": e.value, "comment": e.comment })
}

pub(super) async fn search<R: Runner + 'static>(
    s: Arc<Banip<R>>,
    _call: Call,
    args: wire::SearchArgs,
) -> Value {
    let Some(given) = str_max(args.query.as_deref(), 253).filter(|q| !q.is_empty()) else {
        return fail("query", json!({}));
    };
    let query = uc::trim(given).to_ascii_lowercase();
    let parsed = lists::parse_entry(&query);
    let (mut addrs, names) = if lists::cidr(&query).is_some() {
        (vec![query.clone()], None)
    } else if parsed.kind == Kind::Domain {
        let resolved = s.resolve(std::slice::from_ref(&query)).await;
        let list = resolved.get(&query).cloned().unwrap_or_default();
        (list.clone(), Some(list))
    } else if parsed.kind == Kind::Mac {
        (Vec::new(), None)
    } else {
        return fail("query", json!({}));
    };
    addrs.truncate(16);
    s.touch_report_watch();
    let rules = s.set_rules().await;
    let all = s.sets().await;
    let allow = lists::parse_list(&s.read(ALLOWLIST).unwrap_or_default());
    let block = lists::parse_list(&s.read(BLOCKLIST).unwrap_or_default());
    let loaded: HashSet<&str> = all.iter().map(|(n, _)| n.as_str()).collect();
    let mut results = Vec::new();
    for addr in &addrs {
        let net = lists::cidr(addr);
        let mut found = Vec::new();
        for hit in s.find(addr).await {
            let set_name = hit.get("set").and_then(Value::as_str).unwrap_or_default();
            if !loaded.contains(set_name) {
                continue;
            }
            let rule = rules.get(set_name);
            let feed = set_name.split('.').next().unwrap_or_default();
            let packets = if uc::truthy(hit.get("copy")) {
                Value::Null
            } else {
                uc::field(Some(&hit), "packets")
            };
            found.push(json!({
                "set": set_name,
                "feed": feed,
                "element": uc::field(Some(&hit), "element"),
                "packets": packets,
                "expires": uc::field(Some(&hit), "expires"),
                "inbound": uc::or(uc::get(rule, "in"), json!(false)),
                "outbound": uc::or(uc::get(rule, "out"), json!(false)),
                "ports": uc::or(uc::get(rule, "ports"), Value::Null),
                "verdict": uc::or(uc::get(rule, "verdict"), Value::Null),
            }));
        }
        let matching = |entries: &[Entry]| -> Vec<Value> {
            entries
                .iter()
                .filter(|x| {
                    matches!(x.kind, Kind::V4 | Kind::V6)
                        && lists::overlaps(
                            x.value.as_deref().and_then(lists::cidr).as_ref(),
                            net.as_ref(),
                        )
                })
                .map(line_info)
                .collect()
        };
        results.push(json!({
            "address": addr,
            "sets": found,
            "allowlist": matching(&allow),
            "blocklist": matching(&block),
        }));
    }
    let text_lines = |entries: &[Entry]| -> Vec<Value> {
        entries
            .iter()
            .filter(|x| {
                x.value.as_deref() == Some(query.as_str())
                    || (x.kind == Kind::Mac && x.mac.as_deref() == Some(query.as_str()))
            })
            .map(line_info)
            .collect()
    };
    ok(json!({
        "query": query,
        "kind": parsed.kind.name(),
        "resolved": names,
        "results": results,
        "allowlist": text_lines(&allow),
        "blocklist": text_lines(&block),
        "loaded": !all.is_empty(),
        "stale": !all.is_empty() && !s.dump_fresh(),
    }))
}

/// `^[0-9A-Fa-f.:/ -]*$`.
fn filter_ok(q: &str) -> bool {
    q.len() <= 64
        && uc::c_str(q)
            .bytes()
            .all(|c| c.is_ascii_hexdigit() || matches!(c, b'.' | b':' | b'/' | b' ' | b'-'))
}

pub(super) async fn survey<R: Runner + 'static>(
    s: Arc<Banip<R>>,
    _call: Call,
    a: wire::SurveyArgs,
) -> Value {
    let Some(set) = str_max(a.set.as_deref(), 64).filter(|n| nftm::set_name_ok(n)) else {
        return fail("set", json!({}));
    };
    if !s.sets().await.iter().any(|(n, _)| n == set) {
        return fail("no_set", json!({}));
    }
    let offset = a.offset.unwrap_or(0);
    let limit = a.limit.unwrap_or(100);
    if !(0..=100_000_000).contains(&offset) || !(1..=500).contains(&limit) {
        return fail("range", json!({}));
    }
    let q = a.filter.as_deref().unwrap_or("");
    if !filter_ok(q) {
        return fail("filter", json!({}));
    }
    let hits = a.hits == Some(true);
    s.touch_report_watch();
    let copy = format!("{SETS_DIR}/{set}.tsv");
    let cache = if !is_local(set) && s.root.exists(&copy) && s.dump_fresh() {
        copy
    } else {
        let local = format!("{DIR}/survey-{set}.tsv");
        let stale = s
            .mtime(&local)
            .is_none_or(|m| s.now().saturating_sub(m) > SURVEY_TTL);
        if stale || a.fresh == Some(true) {
            for f in s.root.list(DIR) {
                if f.starts_with("survey-") {
                    s.unlink(&format!("{DIR}/{f}"));
                }
            }
            let lines = s.set_lines(set).await;
            let text = if lines.is_empty() {
                String::new()
            } else {
                let mut t = lines.join("\n");
                t.push('\n');
                t
            };
            let _: bool = s.write(&local, &text, 0o644);
        }
        local
    };
    let mut pager = Survey {
        q: uc::trim(q),
        hits,
        offset: u64::try_from(offset).unwrap_or(0),
        limit: u64::try_from(limit).unwrap_or(0),
        total: 0,
        matched: 0,
    };
    let mut elements = Vec::new();
    if let Ok(file) = File::open(s.root.path(&cache)) {
        for raw in BufReader::new(file).split(b'\n').map_while(Result::ok) {
            let line = String::from_utf8_lossy(&raw);
            if pager.line(&line) {
                let cols: Vec<&str> = line.split('\t').collect();
                let first = cols.first().copied().unwrap_or_default();
                if !first.is_empty() {
                    let packets = cols
                        .get(1)
                        .copied()
                        .filter(|x| !x.is_empty())
                        .map_or(Value::Null, |x| uc::num(milkflint_core::uc::to_number(x)));
                    let expires = cols
                        .get(2)
                        .copied()
                        .filter(|x| !x.is_empty())
                        .map_or(Value::Null, |x| json!(x));
                    elements
                        .push(json!({ "value": first, "packets": packets, "expires": expires }));
                }
            }
        }
    }
    ok(json!({
        "set": set,
        "total": pager.total,
        "matched": pager.matched,
        "offset": offset,
        "elements": elements,
        "listed": s.mtime(&cache),
    }))
}

/// `live.k ?? ((v.cnt_k != '') ? +v.cnt_k : null)`.
fn report_packets(live: Option<&Value>, live_key: &str, v: &Value, cnt_key: &str) -> Value {
    if let Some(p) = uc::get(live, live_key).filter(|p| !p.is_null()) {
        return p.clone();
    }
    // `x != ''`: ucode's loose equality (an empty string, 0 and false are
    // all equal to it; null isn't)
    match uc::get(Some(v), cnt_key) {
        Some(Value::String(s)) if s.is_empty() => Value::Null,
        Some(Value::Bool(false)) => Value::Null,
        Some(Value::Number(n)) if n.as_f64() == Some(0.0) => Value::Null,
        other => uc::num(uc::plus(other)),
    }
}

pub(super) async fn report<R: Runner + 'static>(
    s: Arc<Banip<R>>,
    call: Call,
    a: wire::ReportArgs,
) -> Value {
    let conf = Conf::load(&s.root, &["banip"]);
    if a.refresh == Some(true) && Banip::<R>::service_running(call.bus()).await && !s.processing() {
        s.background("report");
    } else if a.refresh != Some(true) {
        s.touch_report_watch();
    }
    let r = s.read_report(&conf);
    let rules = s.set_rules().await;
    let mut sets = Map::new();
    for (name, v) in r
        .as_ref()
        .and_then(|x| x.get("sets"))
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let live = rules.get(name);
        let ports = match uc::get(Some(v), "port") {
            Some(Value::String(p)) if p == "-" => Value::Null,
            other => other.cloned().unwrap_or(Value::Null),
        };
        drop(sets.insert(
            name.clone(),
            json!({
                "elements": uc::num(uc::plus(Some(&uc::or(uc::get(Some(v), "cnt_elements"), json!(0))))),
                "inbound": uc::get(Some(v), "inbound").and_then(Value::as_str) == Some("ON"),
                "outbound": uc::get(Some(v), "outbound").and_then(Value::as_str) == Some("ON"),
                "in_packets": report_packets(live, "in_packets", v, "cnt_inbound"),
                "out_packets": report_packets(live, "out_packets", v, "cnt_outbound"),
                "ports": ports,
                "top": uc::or(uc::get(Some(v), "set_elements"), json!([])),
            }),
        ));
    }
    for (name, live) in &rules {
        if !sets.contains_key(name) {
            drop(sets.insert(
                name.clone(),
                json!({
                    "elements": null,
                    "inbound": uc::field(Some(live), "in"),
                    "outbound": uc::field(Some(live), "out"),
                    "in_packets": uc::field(Some(live), "in_packets"),
                    "out_packets": uc::field(Some(live), "out_packets"),
                    "ports": uc::field(Some(live), "ports"),
                    "top": [],
                }),
            ));
        }
    }
    let counters = s
        .cmd(Banip::<R>::nft(&[
            "-j", "list", "counters", "table", "inet", "banIP",
        ]))
        .await;
    let flood = nftm::flood(&counters).map_or(Value::Null, Value::Object);
    let autoadd = r.as_ref().map_or(Value::Null, |rep| {
        json!({
            "allow": uc::num(uc::plus(Some(&uc::or(uc::get(Some(rep), "autoadd_allow"), json!(0))))),
            "block": uc::num(uc::plus(Some(&uc::or(uc::get(Some(rep), "autoadd_block"), json!(0))))),
        })
    });
    ok(json!({
        "timestamp": uc::field(r.as_ref(), "timestamp"),
        "generated": s.mtime(&Banip::<R>::report_file(&conf)),
        "autoadd": autoadd,
        "sets": sets,
        "flood": flood,
        "counting": conf.text("banip", "global", "ban_nftcount").as_deref() == Some("1"),
    }))
}

pub(super) async fn drops<R: Runner + 'static>(
    s: Arc<Banip<R>>,
    _call: Call,
    a: wire::DropsArgs,
) -> Value {
    let offset = a.offset.unwrap_or(0);
    let limit = a.limit.unwrap_or(50);
    if !(0..=1_000_000).contains(&offset) || !(1..=500).contains(&limit) {
        return fail("range", json!({}));
    }
    let f_map = a.filter.unwrap_or_default();
    let mut filter = Filter::default();
    for k in ["dir", "set", "address", "port", "proto"] {
        if let Some(v) = f_map.get(k).filter(|v| !v.is_null()) {
            let Some(text) = v.as_str().filter(|x| x.len() <= 64) else {
                return fail("filter", json!({}));
            };
            let slot = match k {
                "dir" => &mut filter.dir,
                "set" => &mut filter.set,
                "address" => &mut filter.address,
                "port" => &mut filter.port,
                _ => &mut filter.proto,
            };
            *slot = Some(text.to_owned());
        }
    }
    let old = s.read(DROPS_OLD).unwrap_or_default();
    let now = s.read(DROPS).unwrap_or_default();
    let events = s.read(EVENTS).unwrap_or_default();
    drops::drops(
        &old,
        &now,
        &events,
        &filter,
        usize::try_from(offset).unwrap_or(0),
        usize::try_from(limit).unwrap_or(0),
    )
}

pub(super) async fn log<R: Runner + 'static>(
    s: Arc<Banip<R>>,
    _call: Call,
    a: wire::LogArgs,
) -> Value {
    let n = a.lines.unwrap_or(200);
    if !(1..=2000).contains(&n) {
        return fail("lines", json!({}));
    }
    let cap = usize::try_from(n).unwrap_or(200);
    let mut tail: VecDeque<String> = VecDeque::with_capacity(cap);
    if let Ok(mut stream) = s.runner.lines(Cmd::new(LOGREAD).args(["-e", "banIP-"])) {
        let collect = async {
            while let Some(line) = stream.next().await {
                if tail.len() == cap {
                    let _: Option<String> = tail.pop_front();
                }
                tail.push_back(line);
            }
        };
        tokio::time::timeout(Duration::from_secs(10), collect)
            .await
            .unwrap_or(());
    }
    // `cmd()`'s output, trimmed whole
    let joined = tail.into_iter().collect::<Vec<_>>().join("\n");
    let lines: Vec<&str> = uc::trim(&joined).split('\n').collect();
    let mut size: usize = 0;
    let mut from = lines.len();
    while from > 0 {
        let idx = from.saturating_sub(1);
        let len = lines.get(idx).map_or(0, |l| l.len());
        if size.saturating_add(len) >= REPLY {
            break;
        }
        size = size.saturating_add(len).saturating_add(1);
        from = idx;
    }
    let kept: Vec<&str> = lines
        .get(from..)
        .unwrap_or_default()
        .iter()
        .copied()
        .filter(|l| !l.is_empty())
        .collect();
    ok(json!({ "lines": kept, "truncated": from > 0 }))
}
