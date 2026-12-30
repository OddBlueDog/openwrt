//! The stored runs: listed, read a page at a time, and the oldest removed.

use milkflint_sys::{Root, Runner};
use serde_json::{Map, Value, json};

use super::{Ctx, template};
use crate::model::{self, KEEP_BYTES, KEEP_RUNS, PAGE_BYTES, REPORT_BYTES, RUNS, error};
use crate::{os, uv};

/// Up to [`PAGE_BYTES`] of a file from byte `from` (nothing when it can't
/// be read there).
fn read_page(path: &std::path::Path, from: u64) -> Vec<u8> {
    use std::io::{Seek as _, SeekFrom};
    std::fs::File::open(path)
        .and_then(|mut f| f.seek(SeekFrom::Start(from)).map(|_| f))
        .map_or_else(
            |_| Vec::new(),
            |mut f| milkflint_core::cgi::read_body(&mut f, PAGE_BYTES),
        )
}

/// Enough for the last full report and one interrupted write. Only the
/// bench appends here, and it hasn't started serving requests yet.
fn report_tail(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    if !path.symlink_metadata()?.is_file() {
        return Ok(Vec::new());
    }
    let mut file = std::fs::File::options().read(true).write(true).open(path)?;
    let size = file.metadata()?.len();
    let limit = u64::try_from(2 * REPORT_BYTES).unwrap_or(u64::MAX);
    let mut bytes = vec![0; usize::try_from(size.min(limit)).unwrap_or(0)];
    let _ = file.seek(SeekFrom::Start(size.saturating_sub(limit)))?;
    file.read_exact(&mut bytes)?;
    // A retry would otherwise be glued to a fragment, losing both.
    // Never truncate after an incomplete read or outside a single report.
    if let Some(partial) = bytes.rsplit(|b| *b == b'\n').next()
        && (1..REPORT_BYTES).contains(&partial.len())
        && let Ok(n) = u64::try_from(partial.len())
        && file.metadata()?.len() == size
    {
        file.set_len(size.saturating_sub(n))?;
    }
    Ok(bytes)
}

/// Reports reach the run's files before their sequence numbers reach the
/// bench snapshot. Recover each member's last complete report.
pub(super) fn recover_reports(root: &Root, bench: &mut Map<String, Value>) {
    let Some(run) = bench.get_mut("run").and_then(Value::as_object_mut) else {
        return;
    };
    let Some(id) = run
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| model::valid_run_id(id))
    else {
        return;
    };
    let dir = format!("{RUNS}/{id}");
    for file in root.list(&dir) {
        let Some(member) = file
            .strip_prefix("m-")
            .and_then(|s| s.strip_suffix(".jsonl"))
            .filter(|m| model::valid_member_id(m))
        else {
            continue;
        };
        let Ok(bytes) = report_tail(&root.path(format!("{dir}/{file}"))) else {
            continue;
        };
        let last = bytes.rsplit(|b| *b == b'\n').skip(1).find_map(|line| {
            let row = serde_json::from_slice::<Value>(line).ok()?;
            if row.get("m")?.as_str()? != member {
                return None;
            }
            row.get("seq")?.as_i64().filter(|seq| *seq >= 0)
        });
        if let Some(last) = last
            && let Some(sent) = uv::obj_mut(run, "seq")
            && sent
                .get(member)
                .and_then(uv::int_of)
                .is_none_or(|saved| last > saved)
        {
            uv::set(sent, member, json!(last));
        }
    }
}

impl<R: Runner> Ctx<'_, R> {
    fn dir_bytes(&self, dir: &str) -> u64 {
        self.root()
            .list(dir)
            .iter()
            .map(|f| os::size(self.root(), &format!("{dir}/{f}")))
            .fold(0_u64, u64::saturating_add)
    }

    pub(super) fn remove_run(&self, id: &str) {
        drop(std::fs::remove_dir_all(
            self.root().path(format!("{RUNS}/{id}")),
        ));
    }

    /// The stored runs, newest first: `(id, meta, end, bytes)`.
    pub(super) fn stored_runs(&self) -> Vec<(String, Value, Value, u64)> {
        let mut out = Vec::new();
        for id in self.root().list(RUNS) {
            if !model::valid_run_id(&id) {
                continue;
            }
            let meta = os::load_json(self.root(), &format!("{RUNS}/{id}/meta.json"));
            if uv::truthy(&meta) {
                let end = os::load_json(self.root(), &format!("{RUNS}/{id}/end.json"));
                let bytes = self.dir_bytes(&format!("{RUNS}/{id}"));
                out.push((id, meta, end, bytes));
            }
        }
        milkflint_core::uc_sort::sort_by(&mut out, |a, b| {
            // the router's time: the date can be set back between two runs,
            // and none is from before the last boot
            let d = uv::num(uv::get(&b.1, "created")) - uv::num(uv::get(&a.1, "created"));
            d.partial_cmp(&0.0).unwrap_or(std::cmp::Ordering::Equal)
        });
        out
    }

    pub(super) fn summaries(&self, runs: &[(String, Value, Value, u64)]) -> Value {
        let current = uv::get(self.bget("run"), "id");
        Value::Array(
            runs.iter()
                .map(|(id, meta, end, bytes)| {
                    model::run_summary(id, meta, end, *bytes, uv::is(current, id))
                })
                .collect(),
        )
    }

    /// Keeps the newest runs that fit, never `keep`'s files. One without
    /// its `meta.json` (there was no room for it) goes too: it's in no list.
    pub(super) fn prune(&self, keep: &str) {
        let runs = self.stored_runs();
        for id in self.root().list(RUNS) {
            let listed = id == keep || runs.iter().any(|r| r.0 == id);
            if !listed && model::valid_run_id(&id) {
                self.remove_run(&id);
            }
        }
        let mut total: u64 = 0;
        let mut n: usize = 0;
        for (id, _, _, bytes) in runs {
            total = total.saturating_add(bytes);
            if id != keep {
                n = n.saturating_add(1);
                if n > KEEP_RUNS || total > KEEP_BYTES {
                    self.remove_run(&id);
                }
            }
        }
    }

    /// The stored run `id` names, if there's one.
    pub(super) fn stored<'a>(&self, id: &'a Value) -> Option<&'a str> {
        id.as_str()
            .filter(|id| model::valid_run_id(id) && self.root().exists(format!("{RUNS}/{id}")))
    }

    /// `run_get`'s answer: a part of a stored run from a byte of it.
    pub(super) fn run_part(&self, args: &Value) -> Value {
        let Some(id) = self.stored(uv::get(args, "run")) else {
            return error("no such run");
        };
        let part = uv::get(args, "part");
        let from = match uv::get(args, "from") {
            Value::Null => Some(0),
            from => uv::int_of(from).and_then(|f| u64::try_from(f).ok()),
        };
        let Some(from) = from else {
            return error("invalid cursor");
        };
        if uv::is(part, "meta") {
            let t = self.now();
            let meta = os::load_json(self.root(), &format!("{RUNS}/{id}/meta.json"));
            let end = os::load_json(self.root(), &format!("{RUNS}/{id}/end.json"));
            let r = self.bget("run");
            let state = if uv::is(uv::get(r, "id"), id) {
                model::run_state(r, t).map_or(Value::Null, Value::from)
            } else {
                json!("done")
            };
            return json!({ "meta": meta, "end": end, "state": state, "now": uv::double(t) });
        }
        if !model::valid_part(part) {
            return error("invalid part");
        }
        let path = self
            .root()
            .path(format!("{RUNS}/{id}/{}.jsonl", template(part)));
        model::page(&read_page(&path, from), from)
    }
}
