//! Searching banIP's sets, paging a set's elements (`survey`), banIP's
//! report, the drops the monitor keeps, and banIP's system log lines.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use milkflint_core::fs::FileLock;
use milkflint_sys::{Cmd, Host, Root, Runner};
use milkflint_ubus::Call;
use serde_json::{Map, Value, json};

use super::{
    ALLOWLIST, BLOCKLIST, Banip, Conf, DIR, DROPS, DROPS_OLD, EVENTS, NFT, REPLY, SETS_DIR, fail,
    ok, str_max,
};
use crate::banip::model::drops::{self, Filter};
use crate::banip::model::lists::{self, Kind, Net};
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
async fn dump_sets_into<R: Runner + 'static>(host: &Host<R>, last_run: Value, umask: u32) -> bool {
    if !super::table_loaded(host).await {
        return false;
    }
    let root = &host.root;
    // `mkdir(DIR, 0o755)`, `rm -rf tmp && mkdir -p tmp`
    let make = |path: &Path, mode: u32| {
        let mut b = DirBuilder::new();
        b.mode(mode & !umask).recursive(true).create(path)
    };
    make(&root.path(DIR), 0o755).unwrap_or(());
    // Never block the runtime waiting for a concurrent dump: it needs
    // that same runtime to drain nft's pipe and release the lock.
    let Ok(Some(_sets_lock)) = FileLock::try_acquire(&root.path(format!("{DIR}/sets.lock"))) else {
        return false;
    };
    let tmp = root.path(format!("{SETS_DIR}.new.{}", std::process::id()));
    fs::remove_dir_all(&tmp).unwrap_or(());
    let copied = async {
        make(&tmp, 0o777)?;
        copy_table(host, &tmp, umask).await?;
        let stamp = json!({ "at": host.now(), "run": last_run });
        let mut file = create(&tmp.join(".stamp"), umask)?;
        file.write_all(milkflint_core::ucjson::to_string(&stamp).as_bytes())?;
        let sets = root.path(SETS_DIR);
        fs::remove_dir_all(&sets).unwrap_or(());
        fs::rename(&tmp, &sets)
    };
    let copied = copied.await;
    if copied.is_err() {
        fs::remove_dir_all(&tmp).unwrap_or(());
    }
    copied.is_ok()
}

fn create(path: &Path, umask: u32) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o666 & !umask)
        .open(path)
}

/// nft's listing of banIP's table as a file per set in `dir`; an error when
/// a file can't be written or the listing isn't whole.
async fn copy_table<R: Runner>(host: &Host<R>, dir: &Path, umask: u32) -> io::Result<()> {
    let list = Cmd::new(NFT).args(["list", "table", "inet", "banIP"]);
    let mut lines = host.runner.lines(list)?;
    let mut dump = Dump::new();
    let mut files: HashMap<String, BufWriter<File>> = HashMap::new();
    let mut complete = false;
    while let Some(line) = lines.next().await {
        // nft's table close is unindented. An interrupted dump (including
        // empty stdout) must leave the last complete snapshot in place.
        complete = line == "}";
        let DumpLine::Elements(name, rows, ended) = dump.line(&line) else {
            continue;
        };
        if !is_local(&name) && !rows.is_empty() {
            let file = match files.entry(name.clone()) {
                Entry::Occupied(o) => o.into_mut(),
                Entry::Vacant(v) => {
                    let path = dir.join(format!("{name}.tsv"));
                    v.insert(BufWriter::new(create(&path, umask)?))
                }
            };
            for row in rows {
                writeln!(file, "{row}")?;
            }
        }
        if ended && let Some(mut file) = files.remove(&name) {
            file.flush()?;
        }
    }
    files.values_mut().try_for_each(Write::flush)?;
    complete
        .then_some(())
        .ok_or_else(|| io::ErrorKind::UnexpectedEof.into())
}

/// A copy's lines (none when there is no such file), one at a time: a big
/// list's copy is megabytes.
fn rows(root: &Root, path: &str) -> impl Iterator<Item = String> {
    File::open(root.path(path))
        .into_iter()
        .flat_map(|f| BufReader::new(f).split(b'\n').map_while(Result::ok))
        .map(|line| String::from_utf8_lossy(&line).into_owned())
}

/// A copy's set name, when `file` is `<set>.<fam>.tsv` (not a dot file,
/// as `glob('*')` skips them).
fn tsv_of<'a>(file: &'a str, fam: &str) -> Option<&'a str> {
    let set = file.strip_suffix(".tsv")?;
    let (_, last) = set.rsplit_once('.')?;
    (last == fam && !file.starts_with('.')).then_some(set)
}

/// What a set's row counted, and when it ends; null when it doesn't say.
fn counted(cols: &[&str]) -> (Value, Value) {
    let col = |i: usize| cols.get(i).copied().filter(|s| !s.is_empty());
    (
        col(1).map_or(Value::Null, |s| uc::num(milkflint_core::uc::to_number(s))),
        col(2).map_or(Value::Null, |s| json!(s)),
    )
}

/// One row from a set's TSV (`<element>\t<packets>\t<expires>`).
fn find_row(set: &str, cols: &[&str], copy: bool) -> Value {
    let element = cols.first().copied().unwrap_or_default();
    let (packets, expires) = counted(cols);
    json!({
        "set": set,
        "element": element,
        "packets": packets,
        "expires": expires,
        "copy": copy,
    })
}

impl<R: Runner + 'static> Banip<R> {
    /// Copies banIP's sets (all but the allowlist's and blocklist's) to
    /// [`SETS_DIR`].
    pub async fn dump_sets(&self) -> bool {
        let last_run = uc::field(self.runtime().as_ref(), "last_run");
        dump_sets_into(&self.host, last_run, self.umask).await
    }

    /// Starts [`Self::dump_sets`] in the background (one at a time).
    pub fn dump_sets_bg(&self) {
        let Ok(dumping) = Arc::clone(&self.dumping).try_lock_owned() else {
            return;
        };
        let host = self.host.clone();
        let last_run = uc::field(self.runtime().as_ref(), "last_run");
        let umask = self.umask;
        drop(tokio::spawn(async move {
            let _: bool = dump_sets_into(&host, last_run, umask).await;
            drop(dumping);
        }));
    }

    /// Whether the copy in [`SETS_DIR`] matches banIP's last run.
    pub fn dump_fresh(&self) -> bool {
        let Some(st) = self.read_json(&format!("{SETS_DIR}/.stamp")) else {
            return false;
        };
        uc::field(Some(&st), "run") == uc::field(self.runtime().as_ref(), "last_run")
    }

    /// A live set as TSV. Keep one buffer even when a large feed is refreshed.
    async fn set_listing(&self, set: &str) -> String {
        let Ok(mut lines) = self
            .runner
            .lines(Cmd::new(NFT).args(["list", "set", "inet", "banIP", set]))
        else {
            return String::new();
        };
        let mut dump = Dump::new();
        let mut text = String::new();
        while let Some(line) = lines.next().await {
            // a set listed alone is indented one step more than in the table's listing
            let adjusted = line.strip_prefix("\t\tset ");
            let feed_line = adjusted.map(|r| format!("\tset {r}"));
            let input = feed_line.as_deref().unwrap_or(&line);
            if let DumpLine::Elements(_, got, _) = dump.line(input) {
                for row in got {
                    text.push_str(&row);
                    text.push('\n');
                }
            }
        }
        // The original listing trims empty fields from the final row.
        if !text.is_empty() {
            text.truncate(text.trim_end().len());
            text.push('\n');
        }
        text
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
        let holds = holds(&n);
        // `glob(SETS_DIR/*.<fam>.tsv)`
        for name in self.root.list(SETS_DIR) {
            let Some(set) = tsv_of(&name, fam) else {
                continue;
            };
            for line in rows(&self.root, &format!("{SETS_DIR}/{name}")) {
                let cols: Vec<&str> = line.split('\t').collect();
                if holds(cols.first().copied().unwrap_or_default()) {
                    out.push(find_row(set, &cols, true));
                }
            }
        }
        for list in ["allowlist", "blocklist"] {
            let set = format!("{list}.{fam}");
            for line in self.set_listing(&set).await.lines() {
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

/// Whether a copy's element holds any of `n`: an IPv4 one by numbers, which
/// is quick for the hundreds of thousands there may be.
fn holds(n: &Net) -> impl Fn(&str) -> bool {
    let v4 = <[u8; 4]>::try_from(n.bytes.as_slice()).map(|b| {
        let size = f64::from(32_u32.saturating_sub(n.bits)).exp2();
        let at = f64::from(u32::from_be_bytes(b));
        let from = at - (at % size);
        (from, from + size - 1.0)
    });
    move |element| match v4 {
        Ok((from, to)) => {
            let (a, b) = nftm::v4_span(element);
            from <= b && to >= a
        }
        Err(_) => !element.is_empty() && lists::element_matches(n, element),
    }
}

fn line_info(e: &lists::Entry) -> Value {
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
    let allow = lists::parse_list(&s.root.read_lossy(ALLOWLIST).unwrap_or_default());
    let block = lists::parse_list(&s.root.read_lossy(BLOCKLIST).unwrap_or_default());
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
        let matching = |entries: &[lists::Entry]| -> Vec<Value> {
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
    let text_lines = |entries: &[lists::Entry]| -> Vec<Value> {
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
    let local = format!("{DIR}/survey-{set}.tsv");
    let fresh = a.fresh == Some(true);
    // The table dump has the right list, but its counters stop at dump
    // time. Read the live set for hits or a refresh, then page that result.
    let recent = s.mtime(&local).is_some_and(|m| {
        s.now().saturating_sub(m) <= SURVEY_TTL && s.mtime(&copy).is_none_or(|t| m >= t)
    });
    let cache = if !fresh && recent {
        local
    } else if !fresh && !hits && !is_local(set) && s.root.exists(&copy) && s.dump_fresh() {
        copy
    } else {
        for f in s.root.list(DIR) {
            if f.starts_with("survey-") {
                s.root.remove(format!("{DIR}/{f}"));
            }
        }
        let text = s.set_listing(set).await;
        let _: bool = s.write(&local, &text, 0o644);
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
    for line in rows(&s.root, &cache) {
        if !pager.line(&line) {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        let value = cols.first().copied().unwrap_or_default();
        let (packets, expires) = counted(&cols);
        elements.push(json!({ "value": value, "packets": packets, "expires": expires }));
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
    _call: Call,
    a: wire::ReportArgs,
) -> Value {
    let conf = Conf::load(&s.root, &["banip"]);
    if a.refresh == Some(true) && !s.processing() && s.table_loaded().await {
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
                "elements": uc::num(uc::plus(uc::get(Some(v), "cnt_elements"))),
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
            "allow": uc::num(uc::plus(uc::get(Some(rep), "autoadd_allow"))),
            "block": uc::num(uc::plus(uc::get(Some(rep), "autoadd_block"))),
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
    let old = s.root.read_lossy(DROPS_OLD).unwrap_or_default();
    let now = s.root.read_lossy(DROPS).unwrap_or_default();
    let events = s.root.read_lossy(EVENTS).unwrap_or_default();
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

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::indexing_slicing,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    reason = "tests"
)]
mod tests {
    use milkflint_sys::{FakeClock, FakeRunner, Output};

    use super::super::tests::{NOW, call, dns_server, put, read, router, seen, served};
    use super::super::{REPORT_WATCH, RUNTIME};
    use super::*;

    const TABLE: &str = "/usr/sbin/nft -t list chain inet banIP _reject";
    const SETS: &str = "/usr/sbin/nft -tj list sets table inet banIP";
    const ALL: &str = "/usr/sbin/nft list table inet banIP";
    const INBOUND: &str = "/usr/sbin/nft -t -j list chain inet banIP _inbound";

    fn banip(d: &Path, runner: FakeRunner) -> Banip<FakeRunner> {
        Banip::new(Host::new(Root::at(d), runner, FakeClock::new(NOW)))
    }

    fn sets(names: &[&str]) -> Output {
        let sets: Value = names
            .iter()
            .map(|n| json!({ "set": { "name": n, "table": "banIP" } }))
            .collect();
        Output::ok(json!({ "nftables": sets }).to_string())
    }

    /// A rule of banIP's that drops what is in `set`.
    fn rule(set: &str, packets: u64) -> Output {
        Output::ok(
            json!({ "nftables": [ { "rule": { "handle": 7, "expr": [
                { "match": { "op": "==", "left": { "payload": { "field": "saddr" } }, "right": format!("@{set}") } },
                { "match": { "op": "==", "left": { "payload": { "field": "dport" } }, "right": 22 } },
                { "counter": { "packets": packets } },
                { "drop": null },
            ] } } ] })
            .to_string(),
        )
    }

    /// banIP running with a copy of its sets from its last run.
    fn copied(d: &Path) {
        put(
            d,
            RUNTIME,
            r#"{ "status": "active", "last_run": "one", "element_count": "3" }"#,
        );
        put(d, &format!("{SETS_DIR}/.stamp"), r#"{ "run": "one" }"#);
        put(
            d,
            &format!("{SETS_DIR}/debl.v4.tsv"),
            "192.0.2.0/24\t5\t\n198.51.100.1-198.51.100.9\t0\t1h\n203.0.113.1\t0\t\n",
        );
        put(
            d,
            &format!("{SETS_DIR}/debl.v6.tsv"),
            "2001:db8:1::/48\t0\t\n\n2001:db8:2::1\t0\t\n",
        );
        for no_copy in ["gone.v4.tsv.old", ".hidden.v4.tsv"] {
            put(d, &format!("{SETS_DIR}/{no_copy}"), "192.0.2.0/24\n");
        }
        fs::create_dir(d.join(format!("{}/folder.v4.tsv", &SETS_DIR[1..]))).unwrap();
    }

    async fn found(banip: &Banip<FakeRunner>, addr: &str) -> Vec<String> {
        let hits = banip.find(addr).await;
        hits.iter()
            .map(|h| {
                format!(
                    "{} {}",
                    uc::template(h.get("set")),
                    uc::template(h.get("element"))
                )
            })
            .collect()
    }

    #[tokio::test]
    async fn an_address_or_network_in_the_copy() {
        let dir = router();
        copied(dir.path());
        let banip = banip(dir.path(), FakeRunner::new());
        for (what, elements) in [
            ("192.0.2.7", vec!["debl.v4 192.0.2.0/24"]),
            ("192.0.3.0", vec![]),
            ("198.51.100.9", vec!["debl.v4 198.51.100.1-198.51.100.9"]),
            ("198.51.100.10", vec![]),
            // a network that only touches them
            ("198.51.100.8/29", vec!["debl.v4 198.51.100.1-198.51.100.9"]),
            (
                "0.0.0.0/0",
                vec![
                    "debl.v4 192.0.2.0/24",
                    "debl.v4 198.51.100.1-198.51.100.9",
                    "debl.v4 203.0.113.1",
                ],
            ),
            ("2001:db8:1::7", vec!["debl.v6 2001:db8:1::/48"]),
            ("2001:db8:2::/64", vec!["debl.v6 2001:db8:2::1"]),
            ("2001:db8:3::7", vec![]),
            ("nonsense", vec![]),
        ] {
            assert_eq!(found(&banip, what).await, elements, "{what}");
        }
    }

    /// `cmd` answers with a table of one set of one element.
    fn listing(runner: FakeRunner, cmd: &str, set: &str, element: &str) -> FakeRunner {
        let set = format!("\tset {set} {{");
        let elements = format!("\t\telements = {{ {element} }}");
        runner.stream(cmd, &["table inet banIP {", &set, &elements, "\t}", "}"])
    }

    /// banIP has run since the copy was made: a new one first, or with big
    /// lists in the background, while what there is answers.
    #[tokio::test]
    async fn an_old_copy_is_made_again() {
        for (count, element) in [("3", "192.0.2.7"), ("150 000", "192.0.2.0/24")] {
            let dir = router();
            let d = dir.path();
            copied(d);
            put(
                d,
                RUNTIME,
                &json!({ "status": "active", "last_run": "two", "element_count": count })
                    .to_string(),
            );
            let runner = FakeRunner::new().answer(TABLE, Output::ok(""));
            let banip = banip(d, listing(runner, ALL, "debl.v4", "192.0.2.7"));
            assert!(!banip.dump_fresh());
            assert_eq!(
                found(&banip, "192.0.2.7").await,
                [format!("debl.v4 {element}")]
            );
            while !banip.dump_fresh() {
                tokio::task::yield_now().await;
            }
            assert_eq!(found(&banip, "192.0.2.7").await, ["debl.v4 192.0.2.7"]);
            assert_eq!(
                read(d, &format!("{SETS_DIR}/.stamp")),
                format!(r#"{{ "at": {NOW}, "run": "two" }}"#)
            );
        }
    }

    #[tokio::test]
    async fn one_copy_in_the_background_at_a_time() {
        let dir = router();
        let banip = banip(dir.path(), FakeRunner::new());
        banip.dump_sets_bg();
        banip.dump_sets_bg();
        drop(banip.dumping.lock().await);
        assert_eq!(seen(&banip.runner), [TABLE]);
        banip.dump_sets_bg();
        assert!(banip.dumping.try_lock().is_err(), "and again after it");
    }

    /// Whatever goes wrong as the copy is made, the one there was stays, and
    /// nothing is left beside it.
    #[tokio::test]
    async fn a_copy_that_fails_leaves_the_one_there_was() {
        let loaded = || FakeRunner::new().answer(TABLE, Output::ok(""));
        for (what, runner) in [
            ("no table", FakeRunner::new()),
            ("no nft", loaded()),
            ("nothing listed", loaded().stream(ALL, &[])),
            (
                "a file that can't be made",
                listing(loaded(), ALL, &"x".repeat(255), "198.51.100.1"),
            ),
        ] {
            let dir = router();
            copied(dir.path());
            let banip = banip(dir.path(), runner);
            let before = banip.root.list(SETS_DIR);
            assert!(!banip.dump_sets().await, "{what}");
            assert_eq!(banip.root.list(SETS_DIR), before, "{what}");
            let beside = banip.root.list(DIR);
            assert!(
                !beside.iter().any(|f| f.starts_with("sets.new")),
                "{what}: {beside:?}"
            );
        }
        // another process is making one
        let dir = router();
        copied(dir.path());
        let twice = loaded().answer(TABLE, Output::ok(""));
        let runner = listing(twice, ALL, "debl.v4", "198.51.100.1");
        let banip = banip(dir.path(), runner);
        let lock = FileLock::try_acquire(&banip.root.path(format!("{DIR}/sets.lock"))).unwrap();
        assert!(lock.is_some());
        assert!(!banip.dump_sets().await);
        drop(lock);
        assert!(banip.dump_sets().await);
        assert_eq!(banip.root.list(SETS_DIR), [".stamp", "debl.v4.tsv"]);
    }

    #[tokio::test]
    async fn an_address_searched_for() {
        let dir = router();
        let d = dir.path();
        copied(d);
        put(d, ALLOWLIST, "192.0.0.0/16 # mine\nx.example\n");
        put(d, BLOCKLIST, "192.0.2.7\n198.51.100.1\n");
        let runner = FakeRunner::new()
            .answer(INBOUND, rule("debl.v4", 5))
            .answer(SETS, sets(&["debl.v4", "blocklist.v4", "allowlist.v4"]))
            .stream("/usr/sbin/nft list set inet banIP allowlist.v4", &[]);
        let runner = listing(
            runner,
            "/usr/sbin/nft list set inet banIP blocklist.v4",
            "blocklist.v4",
            "192.0.2.7 timeout 2h expires 1h59m",
        );
        let (_u, _s, client) = served(d, runner).await;
        let r = call(&client, "search", json!({ "query": " 192.0.2.7 " })).await;
        assert_eq!(
            r,
            json!({
                "ok": true, "query": "192.0.2.7", "kind": "v4", "resolved": null,
                "results": [ {
                    "address": "192.0.2.7",
                    "sets": [
                        { "set": "debl.v4", "feed": "debl", "element": "192.0.2.0/24",
                          "packets": null, "expires": null, "inbound": true, "outbound": false,
                          "ports": "22", "verdict": "drop" },
                        { "set": "blocklist.v4", "feed": "blocklist", "element": "192.0.2.7",
                          "packets": null, "expires": "1h59m", "inbound": false, "outbound": false,
                          "ports": null, "verdict": null },
                    ],
                    "allowlist": [ { "line": 1, "value": "192.0.0.0/16", "comment": "mine" } ],
                    "blocklist": [ { "line": 1, "value": "192.0.2.7", "comment": null } ],
                } ],
                "allowlist": [],
                "blocklist": [ { "line": 1, "value": "192.0.2.7", "comment": null } ],
                "loaded": true, "stale": false,
            })
        );
        // its table is gone: the copy is no answer
        let r = call(&client, "search", json!({ "query": "192.0.2.8" })).await;
        assert_eq!(r["results"][0]["sets"], json!([]));
        assert_eq!((&r["loaded"], &r["stale"]), (&json!(false), &json!(false)));
    }

    #[tokio::test]
    async fn a_name_or_a_device_searched_for() {
        let dir = router();
        let d = dir.path();
        copied(d);
        put(
            d,
            ALLOWLIST,
            "# one\nx.example # a name\naa:bb:cc:dd:ee:ff 192.0.2.9\n",
        );
        let mut banip = banip(d, FakeRunner::new().answer(SETS, sets(&["debl.v4"])));
        banip.dns = Some(vec![dns_server(Some([192, 0, 2, 7])).await]);
        let fake = milkflint_ubus::testing::FakeUbusd::start().unwrap();
        let bus = milkflint_ubus::Bus::start_at(fake.path(), super::super::objects_with(banip));
        bus.connected(Duration::from_secs(5)).await.unwrap();
        let r = call(&bus, "search", json!({ "query": "X.example" })).await;
        assert_eq!(r["kind"], "domain");
        assert_eq!(r["resolved"], json!(["192.0.2.7"]));
        assert_eq!(r["results"][0]["sets"][0]["element"], "192.0.2.0/24");
        assert_eq!(
            r["allowlist"],
            json!([{ "line": 2, "value": "x.example", "comment": "a name" }])
        );
        let r = call(&bus, "search", json!({ "query": "AA:BB:CC:DD:EE:FF" })).await;
        assert_eq!((&r["kind"], &r["results"]), (&json!("mac"), &json!([])));
        assert_eq!(r["allowlist"][0]["value"], "aa:bb:cc:dd:ee:ff 192.0.2.9");
        for bad in ["", "# x", "not a name"] {
            let r = call(&bus, "search", json!({ "query": bad })).await;
            assert_eq!(r, json!({ "error": "query" }), "{bad}");
        }
    }

    #[tokio::test]
    async fn a_page_of_a_set() {
        let dir = router();
        let d = dir.path();
        copied(d);
        put(d, &format!("{DIR}/survey-old.v4.tsv"), "x\n");
        let mut runner = FakeRunner::new();
        for _ in 0..6 {
            runner = runner.answer(SETS, sets(&["debl.v4", "allowlist.v4"]));
        }
        let (_u, _s, client) = served(d, runner).await;
        let page = |args: Value| call(&client, "survey", args);
        for (args, why) in [
            (json!({ "set": "no such" }), "set"),
            (json!({ "set": "debl.v4", "offset": -1 }), "range"),
            (json!({ "set": "debl.v4", "limit": 501 }), "range"),
            (json!({ "set": "debl.v4", "filter": "x" }), "filter"),
        ] {
            assert_eq!(page(args.clone()).await, json!({ "error": why }), "{args}");
        }
        // out of the copy
        let r = page(json!({ "set": "debl.v4", "offset": 1, "limit": 1 })).await;
        assert_eq!((&r["total"], &r["matched"]), (&json!(3), &json!(3)));
        assert_eq!(
            r["elements"],
            json!([{ "value": "198.51.100.1-198.51.100.9", "packets": 0, "expires": "1h" }])
        );
        assert!(d.join(format!("{}/survey-old.v4.tsv", &DIR[1..])).exists());
        // the allowlist isn't in it: as loaded now, which can't be read here
        let r = page(json!({ "set": "allowlist.v4" })).await;
        assert_eq!((&r["total"], &r["elements"]), (&json!(0), &json!([])));
        assert!(!d.join(format!("{}/survey-old.v4.tsv", &DIR[1..])).exists());
    }

    #[tokio::test]
    async fn banips_report_with_its_rules_counters() {
        let dir = router();
        let d = dir.path();
        put(
            d,
            "/tmp/banIP-report/ban_report.jsn",
            r#"{ "timestamp": "2026-11-29 18:50:00", "autoadd_allow": "2", "sets": {
                "debl.v4": { "cnt_elements": "12", "inbound": "ON", "outbound": "-", "cnt_inbound": "9",
                             "cnt_outbound": "", "port": "-", "set_elements": ["192.0.2.7"] },
                "old.v4": { "inbound": "-", "cnt_inbound": 0, "cnt_outbound": false, "port": "22" } } }"#,
        );
        let runner = FakeRunner::new()
            .answer(TABLE, Output::ok(""))
            .answer(INBOUND, rule("debl.v4", 5))
            .answer(
                "/usr/sbin/nft -j list counters table inet banIP",
                Output::ok(
                    r#"{ "nftables": [ { "counter": { "name": "cnt_synflood", "packets": 4 } } ] }"#,
                ),
            )
            .answer(INBOUND, rule("new.v4", 1));
        let (_u, _s, client) = served(d, runner.clone()).await;
        let r = call(&client, "report", json!({ "refresh": true })).await;
        let debl = json!({ "elements": 12, "inbound": true, "outbound": false, "in_packets": 5,
                           "out_packets": null, "ports": null, "top": ["192.0.2.7"] });
        let before = json!({ "elements": 0, "inbound": false, "outbound": false, "in_packets": null,
                          "out_packets": null, "ports": "22", "top": [] });
        assert_eq!(r["sets"], json!({ "debl.v4": debl, "old.v4": before }));
        assert_eq!(r["timestamp"], "2026-11-29 18:50:00");
        assert_eq!(r["autoadd"], json!({ "allow": 2, "block": 0 }));
        assert_eq!(r["flood"], json!({ "synflood": 4 }));
        assert_eq!(r["counting"], false);
        assert!(seen(&runner).contains(&"/usr/libexec/milkflint/banip-action report".to_owned()));
        assert_eq!(read(d, REPORT_WATCH), "", "asked for, not watched");

        // a rule since the report, and no count of its own in it
        let r = call(&client, "report", json!({})).await;
        assert_eq!(r["sets"]["debl.v4"]["in_packets"], 9);
        assert_eq!(
            r["sets"]["new.v4"],
            json!({ "elements": null, "inbound": true, "outbound": false, "in_packets": 1,
                    "out_packets": null, "ports": "22", "top": [] })
        );
    }

    #[tokio::test]
    async fn the_drops_asked_for() {
        let dir = router();
        let d = dir.path();
        let row = |t: u32, set: &str, src: &str, port: u16| {
            format!("{t}\tin\t\tdrop\t{set}\teth1\t\t{src}\t10.0.0.1\ttcp\t1\t{port}\t\n")
        };
        put(d, DROPS_OLD, &row(1, "debl.v4", "192.0.2.1", 22));
        put(
            d,
            DROPS,
            &(row(2, "debl.v4", "192.0.2.2", 23) + &row(3, "country.v4", "192.0.2.3", 23)),
        );
        put(d, EVENTS, "2\tblock\t192.0.2.2\tblocklist.v4\tx\n");
        let (_u, _s, client) = served(d, FakeRunner::new()).await;
        let drops = |args: Value| call(&client, "drops", args);
        let times = |r: &Value| -> Vec<i64> {
            let rows = r["rows"].as_array().unwrap();
            rows.iter().map(|r| r["t"].as_i64().unwrap()).collect()
        };
        let r = drops(json!({})).await;
        assert_eq!(times(&r), [3, 2, 1]);
        assert_eq!(r["events"][0]["address"], "192.0.2.2");
        for (filter, rows) in [
            (json!({ "dir": "in", "set": "debl.v4" }), vec![2, 1]),
            (json!({ "dir": "out" }), vec![]),
            (json!({ "address": "192.0.2.3" }), vec![3]),
            (json!({ "port": "23", "proto": "tcp" }), vec![3, 2]),
            (json!({ "proto": "udp" }), vec![]),
            (json!({ "port": null }), vec![3, 2, 1]),
        ] {
            let r = drops(json!({ "filter": filter })).await;
            assert_eq!(times(&r), rows, "{filter}");
        }
        assert_eq!(times(&drops(json!({ "offset": 1, "limit": 1 })).await), [2]);
        for bad in [json!({ "offset": -1 }), json!({ "limit": 0 })] {
            assert_eq!(drops(bad).await, json!({ "error": "range" }));
        }
        assert_eq!(
            drops(json!({ "filter": { "port": 23 } })).await,
            json!({ "error": "filter" })
        );
    }

    #[tokio::test]
    async fn the_end_of_banips_log() {
        const LOG: &str = "/sbin/logread -e banIP-";
        let dir = router();
        let half = "x".repeat(REPLY / 2);
        let runner = FakeRunner::new()
            .stream(LOG, &["one", "", "two", "three"])
            .stream(LOG, &["first", &half, &half]);
        let (_u, _s, client) = served(dir.path(), runner).await;
        let log = |lines: i64| call(&client, "log", json!({ "lines": lines }));
        assert_eq!(
            log(3).await,
            json!({ "ok": true, "lines": ["two", "three"], "truncated": false })
        );
        // more than a reply holds
        assert_eq!(
            log(3).await,
            json!({ "ok": true, "lines": [half], "truncated": true })
        );
        // no log to read
        assert_eq!(
            log(3).await,
            json!({ "ok": true, "lines": [], "truncated": false })
        );
        assert_eq!(log(0).await, json!({ "error": "lines" }));
    }

    /// As nft prints a real set: over many lines, among banIP's own sets.
    #[tokio::test]
    async fn a_copy_of_a_set_of_many_lines() {
        let dir = router();
        let d = dir.path();
        put(d, RUNTIME, r#"{ "status": "active", "last_run": "one" }"#);
        let runner = FakeRunner::new().answer(TABLE, Output::ok("")).stream(
            ALL,
            &[
                "table inet banIP {",
                "\tset allowlist.v4 {",
                "\t\telements = { 192.0.2.1 }",
                "\t}",
                "\tset debl.v4 {",
                "\t\ttype ipv4_addr",
                "\t\telements = { 192.0.2.1, 192.0.2.3 counter packets 2 bytes 9 expires 1h,",
                "\t\t\t     192.0.2.5,",
                "\t\t\t     192.0.2.7 }",
                "\t}",
                "}",
            ],
        );
        let banip = banip(d, runner);
        assert!(banip.dump_sets().await);
        assert_eq!(banip.root.list(SETS_DIR), [".stamp", "debl.v4.tsv"]);
        assert_eq!(
            read(d, &format!("{SETS_DIR}/debl.v4.tsv")),
            "192.0.2.1\t\t\n192.0.2.3\t2\t1h\n192.0.2.5\t\t\n192.0.2.7\t\t\n"
        );
        // a copy that went away meanwhile, and the block list as loaded now
        std::os::unix::fs::symlink("none", d.join(format!("{}/a.v4.tsv", &SETS_DIR[1..]))).unwrap();
        let lone = [
            "\t\tset blocklist.v4 {",
            "\t\t\telements = { 192.0.2.7, 192.0.2.8 }",
            "\t\t}",
        ];
        let runner =
            FakeRunner::new().stream("/usr/sbin/nft list set inet banIP blocklist.v4", &lone);
        let banip = Banip::new(Host::new(Root::at(d), runner, FakeClock::new(NOW)));
        assert_eq!(
            found(&banip, "192.0.2.7").await,
            ["debl.v4 192.0.2.7", "blocklist.v4 192.0.2.7"]
        );
        assert_eq!(found(&banip, "x").await, Vec::<String>::new());
    }
}
