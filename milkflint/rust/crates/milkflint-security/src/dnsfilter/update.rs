//! `dnsfilter update <scheduled|retry|now>`: one round of updates (8.3,
//! 8.4, 8.6, 7.6).
//!
//! It runs as root: the lists it is to fetch, whether there is memory to
//! build them (the update is refused with the numbers otherwise, and the
//! index in use stays), the builder in its jail (its own user, no new
//! privileges, only its directory writable, niced, under an address-space
//! limit), what the builder reported, what the round decides, and, when
//! the new index is to take the old one's place, the move into the
//! front's directory (the old one kept as the one before it, until the
//! monitor sees the new one trusted) and the front told its checksum. A
//! front that refuses it gets the old one back. The builder never talks
//! to the front, and nothing of a list's address reaches a log.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::time::Duration;

use mfdns_ctl::{Request, Response};
use milkflint_core::fs::FileLock;
use milkflint_sys::memory::{self, Admission};
use milkflint_sys::uci::Package;
use milkflint_sys::{Root, Runner};
use serde::Serialize;
use serde_json::{Value, json};

use super::env::Env;
use super::model::{
    self, BUILD_DIR, BUILD_USER, BUILT, CATALOG, FRONT_USER, History, INDEX, INDEX_PREVIOUS, JOB,
    JOB_DIR, ListHistory, PROGRAM, RESERVE, Round, UPDATE_LOCK, UPDATE_STATE, Why,
};

/// How long the front may take to validate and map a new index.
const LOAD_WITHIN: Duration = Duration::from_secs(10);
/// A list tried alone has a job but no output index.
const TRIAL_JOB: &str = "/var/run/mfdns-job/trial";
const DRY_RUN: &str = "--dry-run";

#[derive(Clone, Copy, PartialEq, Eq)]
enum BuildMode {
    Publish,
    Trial,
}

/// The longest a build may take.
const BUILD_WITHIN: Duration = Duration::from_mins(30);
/// What runs the builder: under an address-space limit, niced, on the
/// last core where `taskset` is there (8.3: an update must never show up
/// in latency), then in its jail. The limit and the jail's command come as
/// arguments, so nothing is put together as shell text.
const LAUNCH: &str = "ulimit -v \"$1\" && shift && \
    if command -v taskset > /dev/null; then \
    set -- taskset -c \"$(($(grep -c ^processor /proc/cpuinfo) - 1))\" \"$@\"; fi && \
    exec nice -n 19 \"$@\"";

/// How a round ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// The filter is off, another round is running, or the lock stayed
    /// taken for longer than a round waits.
    Skipped,
    /// Not enough memory: needed, available, reserve (kB).
    Refused { needed_kb: i64, left_kb: i64 },
    /// The builder could not run or wrote no index.
    Failed(String),
    /// The round kept the index in use.
    Kept,
    /// The new index is in place; the front took it, or will at its start.
    Swapped(u64),
    /// The front refused the new index (its reason); the old one is back.
    NotTaken(String),
}

impl Ended {
    const fn word(&self) -> &'static str {
        match self {
            Self::Skipped => "skipped",
            Self::Refused { .. } => "refused",
            Self::Failed(_) => "failed",
            Self::Kept => "kept",
            Self::Swapped(_) => "swapped",
            Self::NotTaken(_) => "not-taken",
        }
    }
}

/// The lists' history in the state a round left.
fn history_in(state: Option<&Value>) -> History {
    state
        .and_then(|s| serde_json::from_value(s.get("history")?.clone()).ok())
        .unwrap_or_default()
}

fn write_state<R: Runner>(env: &Env<R>, state: &State) {
    env.root.mkdir_all("/var/run/milkflint");
    let text = serde_json::to_string(state).unwrap_or_default();
    drop(env.root.write_atomic(UPDATE_STATE, text.as_bytes(), 0o644));
}

/// The lists turned on.
fn wanted(root: &Root, milkflint: Option<&Package>) -> Vec<model::Wanted> {
    model::wanted(milkflint, &model::catalog(&root.read_or_empty(CATALOG)))
}

/// What lists are made of, by name.
///
/// How each is read and its addresses, or its text: a digest, as the state
/// file is for everyone to read and an address can hold a key.
pub(super) type Sources = BTreeMap<String, String>;

fn sources(root: &Root, lists: &[model::Wanted]) -> Sources {
    let digest = |list: &model::Wanted| {
        let mut hasher = DefaultHasher::new();
        list.hash(&mut hasher);
        if let model::Source::File(file) = &list.source {
            root.read_bytes(file).ok().flatten().hash(&mut hasher);
        }
        format!("{:016x}", hasher.finish())
    };
    lists.iter().map(|l| (l.name.clone(), digest(l))).collect()
}

/// What a round would be given now; none while the filter is off.
pub(super) fn chosen(root: &Root, milkflint: Option<&Package>) -> Option<Sources> {
    model::enabled(milkflint).then(|| sources(root, &wanted(root, milkflint)))
}

/// What the round that left the state `state` was given.
pub(super) fn given(state: Option<&Value>) -> Sources {
    state
        .and_then(|s| serde_json::from_value(s.get("sources")?.clone()).ok())
        .unwrap_or_default()
}

/// The builder's command: in its jail, as its own user, with only its own
/// directory writable and what fetching needs readable.
fn builder<R: Runner>(
    env: &Env<R>,
    limit_kb: i64,
    protect: &[String],
    job: &str,
    out: &str,
) -> milkflint_sys::Cmd {
    let mut cmd = milkflint_sys::Cmd::new("/bin/sh")
        .args(["-c", LAUNCH, "sh"])
        .arg(limit_kb.to_string())
        .args([
            "/sbin/ujail",
            "-E",
            "-n",
            "mfdns-build",
            "-U",
            BUILD_USER,
            "-G",
            BUILD_USER,
            "-c",
            "-l",
        ]);
    // uclient-fetch's TLS is dlopen()ed, so ujail can't see it (it stages
    // what each staged program and library links to)
    for read in [
        "/etc/ssl/certs/ca-certificates.crt",
        "/bin/uclient-fetch",
        "/lib/libustream-ssl.so",
        "/etc/resolv.conf",
        "/tmp/resolv.conf",
        "/tmp/resolv.conf.d/resolv.conf.auto",
        "/etc/hosts",
        PROGRAM,
        "/etc/milkflint/dnsfilter/lists",
    ] {
        if env.root.exists(read) {
            cmd = cmd.args(["-r", read]);
        }
    }
    cmd = cmd.args([
        "-r", JOB_DIR, "-w", BUILD_DIR, "--", PROGRAM, "build", out, "--lists", job,
    ]);
    for name in protect {
        cmd = cmd.args(["--protect", name]);
    }
    // its deadline and the most of its output kept are `build`'s, which
    // reads its lines as they come
    cmd
}

/// The round's account, for the state file: when it was made, each list's
/// verdict and reason, its rules and lines not understood if it came, and
/// what was left out or taken as it is. A later round that could not be
/// made keeps it, so its time is its own.
fn account(round: &Round, report: &model::Report, at: i64) -> Value {
    let lists: Vec<Value> = round
        .verdicts
        .iter()
        .map(|(name, verdict, reason)| {
            let (rules, not_understood) = report
                .lists
                .iter()
                .find_map(|(n, f)| match f {
                    model::Fetched::Came {
                        rules,
                        not_understood,
                        ..
                    } if n == name => Some((*rules, *not_understood)),
                    _ => None,
                })
                .unzip();
            json!({
                "name": name, "verdict": verdict, "reason": reason,
                "rules": rules, "not_understood": not_understood,
            })
        })
        .collect();
    json!({ "at": at, "lists": lists, "left_out": round.left_out, "accepted": round.accepted })
}

/// Puts the new index in place and tells the front; the old one back if
/// the front refuses it.
async fn swap<R: Runner>(env: &Env<R>, checksum: u64) -> Ended {
    let root = &env.root;
    let had = root.exists(INDEX);
    if had && std::fs::rename(root.path(INDEX), root.path(INDEX_PREVIOUS)).is_err() {
        return Ended::Failed("the index in use could not be kept".to_owned());
    }
    // what was there before, back: with nothing, nothing is left, as the
    // front would trust it at its next start
    let undo = || {
        if had {
            drop(std::fs::rename(root.path(INDEX_PREVIOUS), root.path(INDEX)));
        } else {
            root.remove(INDEX);
        }
    };
    if std::fs::rename(root.path(BUILT), root.path(INDEX)).is_err() {
        undo();
        return Ended::Failed("the new index could not be put in place".to_owned());
    }
    let _: bool = env
        .chown(&format!("{FRONT_USER}:{FRONT_USER}"), INDEX)
        .await;
    match env.ask(&Request::Load { checksum }, LOAD_WITHIN).await {
        Some(Response::Status(status)) if status.index == Some(checksum) => {
            Ended::Swapped(checksum)
        }
        // no front to tell: it maps the new one when it starts
        None => Ended::Swapped(checksum),
        Some(other) => {
            undo();
            Ended::NotTaken(format!("{other:?}"))
        }
    }
}

/// What a round needs in memory, and what there was.
#[derive(Debug, Serialize)]
struct Memory {
    needed_kb: i64,
    #[serde(flatten)]
    admission: Admission,
}

/// What the last round left, for the page and the next round.
#[derive(Debug, Default, Serialize)]
struct State {
    at: i64,
    why: &'static str,
    lists: usize,
    /// What its lists were made of, whatever came of them. The monitor
    /// starts a round once the settings say otherwise.
    sources: Sources,
    memory: Option<Memory>,
    result: &'static str,
    reason: Option<String>,
    /// The index the last round that swapped put in place. A round that
    /// put none in place keeps it, as it is still the one in use: the
    /// monitor deletes the files beside it once the front trusts it.
    index: Option<String>,
    /// The account of the last round that was made: kept by one refused
    /// or failed, so the lists' last results stay on the page.
    round: Option<Value>,
    next_retry: Option<i64>,
    /// The lists of the index in use, in its order (the front's
    /// statistics name a list by its place).
    index_lists: Vec<String>,
    history: History,
}

const fn why_word(why: Why) -> &'static str {
    match why {
        Why::Scheduled => "scheduled",
        Why::Retry => "retry",
        Why::Now => "now",
    }
}

/// The round under way, for the page (`status`'s `updating`): a file
/// written at each stage, and gone when the round ends, whichever way
/// (when this is dropped). It holds the round's pid, so that one that was
/// killed is not taken for one running, and counts and the stage alone.
struct Progress<'e, R: Runner> {
    env: &'e Env<R>,
    since: i64,
    why: &'static str,
    lists: usize,
}

impl<'e, R: Runner> Progress<'e, R> {
    /// A round of `lists` lists has started: fetching the first.
    fn start(env: &'e Env<R>, why: Why, lists: usize) -> Self {
        let progress = Self {
            env,
            since: env.now(),
            why: why_word(why),
            lists,
        };
        progress.fetched(0);
        progress
    }

    fn write(&self, stage: &str, fetched: usize) {
        let text = json!({
            "pid": std::process::id(), "since": self.since, "why": self.why,
            "stage": stage, "fetched": fetched, "lists": self.lists,
        })
        .to_string();
        drop(
            self.env
                .root
                .write_atomic(model::UPDATE_PROGRESS, text.as_bytes(), 0o644),
        );
    }

    /// `fetched` lists are done (read, or failed): once all are, the
    /// builder is making the index.
    fn fetched(&self, fetched: usize) {
        let stage = if fetched < self.lists {
            "fetching"
        } else {
            "building"
        };
        self.write(stage, fetched);
    }

    /// The new index is being put in place and loaded by the front.
    fn loading(&self) {
        self.write("loading", self.lists);
    }
}

impl<R: Runner> Drop for Progress<'_, R> {
    fn drop(&mut self) {
        drop(std::fs::remove_file(
            self.env.root.path(model::UPDATE_PROGRESS),
        ));
    }
}

/// The most of the builder's report kept: it is a line or two a list.
const REPORT_MAX: usize = 256 * 1024;

/// Runs the builder on `lists`: what it printed, and whether it ended well.
///
/// Its lines are read as it writes them, a `list` line as each list is
/// done, so that `progress` can count them. It ended well if it printed
/// its `index` line, the last thing it does before it exits with success;
/// one still running after [`BUILD_WITHIN`] is stopped, its whole jail
/// with it.
async fn build<R: Runner>(
    env: &Env<R>,
    lists: &[model::Wanted],
    needed_kb: i64,
    mode: BuildMode,
    progress: Option<&Progress<'_, R>>,
) -> (model::Report, bool) {
    env.prepare().await;
    let (job, destination) = match mode {
        BuildMode::Publish => {
            // The update lock excludes a live builder. Recover an
            // interrupted write without touching any published index.
            drop(std::fs::remove_file(env.root.path(BUILT)));
            drop(std::fs::remove_file(env.root.path(format!("{BUILT}.tmp"))));
            (JOB, BUILT)
        }
        BuildMode::Trial => (TRIAL_JOB, DRY_RUN),
    };
    if env
        .root
        .write_atomic(job, model::job(lists).as_bytes(), 0o640)
        .is_err()
    {
        return (model::Report::default(), false);
    }
    let _: bool = env.chown(&format!("root:{BUILD_USER}"), job).await;
    let protect = model::protected(env.uci("dhcp").as_ref(), env.uci("system").as_ref());
    let limit = model::builder_limit_kb(needed_kb);
    let mut text = String::new();
    let mut fetched = 0_usize;
    let ended = match env
        .runner
        .lines(builder(env, limit, &protect, job, destination))
    {
        Ok(mut lines) => {
            let read = async {
                while let Some(line) = lines.next().await {
                    if line.starts_with("list ") {
                        fetched = fetched.saturating_add(1);
                        if let Some(progress) = progress {
                            progress.fetched(fetched);
                        }
                    }
                    if text.len().saturating_add(line.len()) < REPORT_MAX {
                        text.push_str(&line);
                        text.push('\n');
                    }
                }
            };
            // dropping the lines stops a builder still running
            tokio::time::timeout(BUILD_WITHIN, read).await.is_ok()
        }
        Err(_) => false,
    };
    drop(std::fs::remove_file(env.root.path(job)));
    let report = model::report(&text);
    let complete = if mode == BuildMode::Trial {
        // ujail writes its own exit message to stdout after the builder's
        // summary. Still require the summary and the single list's result.
        report.lists.len() == lists.len()
            && text
                .lines()
                .rfind(|line| !line.starts_with("jail: "))
                .is_some_and(|line| {
                    line.starts_with("index file=--dry-run ") && line.ends_with(" checksum=none")
                })
    } else {
        report.checksum.is_some()
    };
    let ended_well = ended && complete;
    (report, ended_well)
}

/// The longest a round waits for the updates' lock while no other round
/// holds it.
const LOCK_WAIT: Duration = Duration::from_mins(10);
/// How often it looks again meanwhile.
const LOCK_POLL: Duration = Duration::from_secs(1);

/// Another round of updates is under way: its progress file names a
/// process that is still the update tool, and not this one (a round
/// killed long ago may have left its file, and its pid be ours now).
pub(super) fn round_under_way(root: &Root) -> bool {
    let progress = root.read_json(model::UPDATE_PROGRESS);
    let Some(pid) = model::progress_pid(progress.as_ref()) else {
        return false;
    };
    let cmdline = root.read_or_empty(format!("/proc/{pid}/cmdline"));
    pid != std::process::id() && !model::updating(progress.as_ref(), &cmdline).is_null()
}

/// The updates' lock for a round; `None` when another round holds it, as
/// that one does what this one would.
///
/// A list being tried holds it as long as its fetch and build take (up to
/// minutes), and the monitor for a moment when it tidies: a round that
/// gave up then would not come again until the next scheduled time, so it
/// waits for them, up to [`LOCK_WAIT`]. A round that has just taken the
/// lock may not have written its progress yet: the look after the next
/// wait sees it.
async fn round_lock<R: Runner>(env: &Env<R>) -> Option<FileLock> {
    let path = env.root.path(UPDATE_LOCK);
    let mut waited = Duration::ZERO;
    loop {
        if let Some(lock) = FileLock::try_acquire(&path).ok()? {
            return Some(lock);
        }
        if waited >= LOCK_WAIT || round_under_way(&env.root) {
            return None;
        }
        tokio::time::sleep(LOCK_POLL).await;
        waited = waited.saturating_add(LOCK_POLL);
    }
}

/// One round of updates, started for `why`.
pub async fn round<R: Runner>(env: &Env<R>, why: Why) -> Ended {
    env.root.mkdir_all("/var/run/milkflint");
    let Some(_lock) = round_lock(env).await else {
        return Ended::Skipped;
    };
    // read once it is this round's turn: they may have changed meanwhile
    let milkflint = env.uci("milkflint");
    if !model::enabled(milkflint.as_ref()) {
        return Ended::Skipped;
    }
    let now = env.now();
    let lists = wanted(&env.root, milkflint.as_ref());
    // after the lock, so it goes before the lock is let go, and after the
    // state is written: when the page sees it gone, the state is the new one
    let progress = Progress::start(env, why, lists.len());
    // what the last round left, which this one may keep
    let before = env.root.read_json(UPDATE_STATE);
    let sources = sources(&env.root, &lists);
    let mut history = history_in(before.as_ref());
    // made of something else under the name it had: another list, that is
    // not to be measured by the one before it
    for (name, was) in given(before.as_ref()) {
        if sources.get(&name).is_some_and(|is| *is != was) {
            let _: Option<ListHistory> = history.lists.remove(&name);
        }
    }
    let before = before.unwrap_or(Value::Null);
    let needed_kb = model::needed_kb(&lists, &history);
    let admission = memory::admit(
        &env.root.read_or_empty("/proc/meminfo"),
        needed_kb,
        0,
        RESERVE,
    );
    let mut state = State {
        at: now,
        why: why_word(why),
        lists: lists.len(),
        sources,
        memory: Some(Memory {
            needed_kb,
            admission,
        }),
        history: history.clone(),
        index_lists: before
            .get("index_lists")
            .and_then(|l| serde_json::from_value(l.clone()).ok())
            .unwrap_or_default(),
        ..State::default()
    };
    let ended = if admission.ok {
        let (report, built) =
            build(env, &lists, needed_kb, BuildMode::Publish, Some(&progress)).await;
        let ended = match report.checksum {
            Some(checksum) if built && env.root.exists(BUILT) => {
                let decided = model::decide(&report, &history, why, now, &state.index_lists);
                state.round = Some(account(&decided, &report, now));
                state.next_retry = decided.retry_in.map(|after| now.saturating_add(after));
                for _ in &decided.left_out {
                    env.log("a list is left out of the index after three rounds without it")
                        .await;
                }
                state.history = decided.history;
                if decided.swap {
                    progress.loading();
                    let ended = swap(env, checksum).await;
                    if !matches!(ended, Ended::Swapped(_)) {
                        // not in use: how its lists were is no one's normal
                        state.history = history.clone();
                        model::learn(&mut state.history, &report);
                    }
                    ended
                } else {
                    Ended::Kept
                }
            }
            _ => {
                // what came is counted all the same: a builder that ran
                // past its address-space limit (a list of no known size
                // taken for far fewer rules than it has) gets a limit from
                // the real counts next time, not the same guess again
                model::learn(&mut state.history, &report);
                Ended::Failed("the builder wrote no index".to_owned())
            }
        };
        drop(std::fs::remove_file(env.root.path(BUILT)));
        env.log(&format!(
            "update ({}): {} lists, {} rules: {}",
            state.why,
            lists.len(),
            report.rules,
            ended.word()
        ))
        .await;
        ended
    } else {
        env.log(&format!(
            "update refused: it needs {needed_kb} kB and would leave {} kB, under the {} kB kept free",
            admission.left_kb, admission.reserve_kb
        ))
        .await;
        Ended::Refused {
            needed_kb,
            left_kb: admission.left_kb,
        }
    };
    state.settle(&ended, &before, &lists, why);
    write_state(env, &state);
    ended
}

impl State {
    /// How the round ended, with what it keeps of the last round's state
    /// (`before`) and the retry of one that could not be made.
    fn settle(&mut self, ended: &Ended, before: &Value, lists: &[model::Wanted], why: Why) {
        self.result = ended.word();
        match ended {
            Ended::Swapped(checksum) => {
                self.index = Some(format!("{checksum:016x}"));
                self.index_lists = lists.iter().map(|l| l.name.clone()).collect();
            }
            // the index in use is the one the last swap put in place, and
            // the lists' last results those of the last round made: the
            // page says "not fetched yet" for none of them, and the result
            // says why this one did not run
            Ended::Failed(_) | Ended::NotTaken(_) | Ended::Kept | Ended::Refused { .. } => {
                if let Ended::Failed(reason) | Ended::NotTaken(reason) = ended {
                    self.reason = Some(reason.clone());
                }
                self.index = before
                    .get("index")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                if self.round.is_none() {
                    self.round = before.get("round").filter(|r| r.is_object()).cloned();
                }
            }
            Ended::Skipped => {}
        }
        // one that could not be made is tried again as one that kept the
        // index would be: the router may just have come up offline
        if matches!(
            ended,
            Ended::Failed(_) | Ended::NotTaken(_) | Ended::Refused { .. }
        ) {
            self.next_retry =
                model::retry(&mut self.history, why).map(|after| self.at.saturating_add(after));
        }
    }
}

/// The test of one list before it is added: built alone, as a
/// round would, stopping once the counts are known.
///
/// # Errors
/// Why it could not be tried: `busy` (a round is running), `memory` (not
/// enough of it), `failed` (the builder did not finish its report).
pub async fn trial<R: Runner>(
    env: &Env<R>,
    list: &model::Wanted,
) -> Result<model::Report, &'static str> {
    env.root.mkdir_all("/var/run/milkflint");
    let Ok(Some(_lock)) = FileLock::try_acquire(&env.root.path(UPDATE_LOCK)) else {
        return Err("busy");
    };
    let needed_kb = model::needed_kb(core::slice::from_ref(list), &History::default());
    let admission = memory::admit(
        &env.root.read_or_empty("/proc/meminfo"),
        needed_kb,
        0,
        RESERVE,
    );
    if !admission.ok {
        return Err("memory");
    }
    // a list tried alone is no round: nothing for the page's status
    let (report, built) = build(
        env,
        core::slice::from_ref(list),
        needed_kb,
        BuildMode::Trial,
        None,
    )
    .await;
    if built { Ok(report) } else { Err("failed") }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::panic_in_result_fn,
    clippy::shadow_unrelated,
    reason = "tests"
)]
pub(super) mod tests {
    use mfdns_ctl::Refusal;
    use milkflint_sys::{Cmd, FakeRunner, Host, Root, SystemClock};
    use tokio::io::AsyncWriteExt as _;
    use tokio::net::UnixListener;

    use super::super::service::tests::{request, status};
    use super::*;
    use crate::tests::{Doing, full_flash};

    /// A front that answers one control request with `answer`, after
    /// checking it was asked to load `checksum`.
    async fn front(listener: UnixListener, checksum: u64, answer: Response) {
        let (mut stream, _) = listener.accept().await.unwrap();
        assert_eq!(request(&mut stream).await, Request::Load { checksum });
        stream.write_all(&answer.encode()).await.unwrap();
    }

    /// The front's directory with an index in use and a new one built,
    /// and a front answering `answer` if any.
    async fn swapped(answer: Option<Response>) -> (Ended, String, Option<String>) {
        let dir = tempfile::tempdir().unwrap();
        let env = Env(Host::new(
            Root::at(dir.path()),
            FakeRunner::new(),
            SystemClock,
        ));
        env.root.mkdir_all(model::FRONT_DIR);
        env.root.mkdir_all(BUILD_DIR);
        env.root.write_atomic(INDEX, b"old", 0o600).unwrap();
        env.root.write_atomic(BUILT, b"new", 0o600).unwrap();
        let task = answer.map(|answer| {
            let listener = UnixListener::bind(env.root.path(model::CONTROL)).unwrap();
            tokio::spawn(front(listener, 7, answer))
        });
        let ended = swap(&env, 7).await;
        if let Some(task) = task {
            task.await.unwrap();
        }
        let read = |path| env.root.read(path).unwrap();
        (ended, read(INDEX).unwrap(), read(INDEX_PREVIOUS))
    }

    #[tokio::test]
    async fn a_new_index_the_front_takes_replaces_the_old_which_is_kept() {
        let (ended, index, previous) = swapped(Some(status(7))).await;
        assert_eq!(ended, Ended::Swapped(7));
        assert_eq!((index.as_str(), previous.as_deref()), ("new", Some("old")));
    }

    #[tokio::test]
    async fn a_new_index_the_front_refuses_gives_the_old_one_back() {
        let refused = Response::Refused(Refusal::NotAnIndex);
        let (ended, index, _) = swapped(Some(refused)).await;
        assert_eq!(ended, Ended::NotTaken("Refused(NotAnIndex)".to_owned()));
        assert_eq!(index, "old");
        // a front that answers with another index has not taken it either
        let (ended, index, _) = swapped(Some(status(8))).await;
        assert!(matches!(ended, Ended::NotTaken(_)));
        assert_eq!(index, "old");
    }

    #[test]
    fn the_rounds_account_has_each_lists_rules_and_lines_not_understood() {
        let report = model::Report {
            lists: vec![
                (
                    "a".to_owned(),
                    model::Fetched::Came {
                        lines: 10,
                        rules: 3,
                        not_understood: 7,
                    },
                ),
                ("b".to_owned(), model::Fetched::Failed("network".to_owned())),
            ],
            ..model::Report::default()
        };
        let round = model::decide(&report, &History::default(), Why::Now, 0, &[]);
        let account = account(&round, &report, 1234);
        assert_eq!(account["at"], 1234);
        assert_eq!(
            account["lists"],
            json!([
                { "name": "a", "verdict": "suspect", "reason": "garbled", "rules": 3, "not_understood": 7 },
                { "name": "b", "verdict": "failed", "reason": "network", "rules": null, "not_understood": null },
            ])
        );
        assert_eq!(account["left_out"], json!(["b"]));
    }

    #[tokio::test]
    async fn with_no_front_the_new_index_waits_for_its_start() {
        let (ended, index, previous) = swapped(None).await;
        assert_eq!(ended, Ended::Swapped(7));
        assert_eq!((index.as_str(), previous.as_deref()), ("new", Some("old")));
    }

    /// A pretend router with the filter on, `lists` lists of the user's own
    /// turned on, `available_kb` of memory, and `runner` for its programs.
    pub(in crate::dnsfilter) fn router(
        dir: &tempfile::TempDir,
        lists: usize,
        available_kb: u64,
        runner: FakeRunner,
    ) -> Env<FakeRunner> {
        let env = Env(Host::new(Root::at(dir.path()), runner, SystemClock));
        let mut config = String::from("config dnsfilter 'dnsfilter'\n\toption enabled '1'\n");
        config.extend((0..lists).map(|n| {
            format!("config dnsfilter_list 'l{n}'\n\toption enabled '1'\n\tlist url 'https://l.example/{n}'\n")
        }));
        env.root.mkdir_all("/etc/config");
        env.root
            .write_atomic("/etc/config/milkflint", config.as_bytes(), 0o644)
            .unwrap();
        env.root.mkdir_all("/proc");
        let meminfo = format!("MemTotal: 1000000 kB\nMemAvailable: {available_kb} kB\n");
        env.root
            .write_atomic("/proc/meminfo", meminfo.as_bytes(), 0o644)
            .unwrap();
        env
    }

    /// The progress file, as the page's status reads it.
    fn progress_of(env: &Env<FakeRunner>) -> Option<Value> {
        env.root.read_json(model::UPDATE_PROGRESS)
    }

    #[tokio::test]
    async fn a_rounds_progress_goes_through_its_stages_and_with_the_round() {
        let dir = tempfile::tempdir().unwrap();
        let env = router(&dir, 2, 900_000, FakeRunner::new());
        env.root.mkdir_all("/var/run/milkflint");
        let progress = Progress::start(&env, Why::Retry, 2);
        let read = || progress_of(&env).unwrap();
        let started = read();
        assert_eq!(started["pid"], std::process::id());
        assert_eq!(started["why"], "retry");
        assert!(started["since"].as_i64().unwrap() > 1_700_000_000);
        let stage = |p: &Value| {
            (
                p["stage"].as_str().unwrap().to_owned(),
                p["fetched"].as_u64(),
                p["lists"].as_u64(),
            )
        };
        assert_eq!(stage(&started), ("fetching".to_owned(), Some(0), Some(2)));
        progress.fetched(1);
        assert_eq!(stage(&read()), ("fetching".to_owned(), Some(1), Some(2)));
        progress.fetched(2);
        assert_eq!(stage(&read()), ("building".to_owned(), Some(2), Some(2)));
        progress.loading();
        assert_eq!(stage(&read()), ("loading".to_owned(), Some(2), Some(2)));
        // nothing of a list's name or address in it
        assert!(
            !env.root
                .read_or_empty(model::UPDATE_PROGRESS)
                .contains("l.example")
        );
        drop(progress);
        assert_eq!(progress_of(&env), None);
        // a round of no lists has none to fetch: building at once
        let progress = Progress::start(&env, Why::Now, 0);
        assert_eq!(stage(&read()), ("building".to_owned(), Some(0), Some(0)));
        drop(progress);
    }

    #[tokio::test]
    async fn trial_requires_a_complete_count_report_and_leaves_the_build_directory_alone() {
        let lines = [
            "list name=l0 source=1 lines=4 rules=2 exceptions=1 disabled=0 protected=0 over-limit=0 not-taken=1",
            "index file=--dry-run bytes=0 lists=1 rules=2 entries=3 peak=100 checksum=none",
        ];
        let jailed = [
            "jail: exec-ing /usr/bin/milkflint-dns",
            lines[0],
            lines[1],
            "jail: jail (1234) exited with exit: 0",
        ];
        let incomplete = [lines[0], jailed[3]];
        for (output, complete) in [
            (&lines[..], true),
            (&jailed[..], true),
            (&lines[..1], false),
            (&lines[1..], false),
            (&incomplete[..], false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let env = router(
                &dir,
                1,
                900_000,
                FakeRunner::new().stream("/bin/sh", output),
            );
            let wanted = model::wanted(env.uci("milkflint").as_ref(), &[]);
            env.root.mkdir_all(BUILD_DIR);
            env.root.write_atomic(BUILT, b"untouched", 0o600).unwrap();
            let report = trial(&env, &wanted[0]).await;
            assert_eq!(report.is_ok(), complete, "{output:?}");
            if let Ok(report) = report {
                assert_eq!(
                    (report.entries, report.rules, report.checksum),
                    (3, 2, None)
                );
            }
            assert_eq!(env.root.read_or_empty(BUILT), "untouched");
            assert!(!env.root.exists(TRIAL_JOB));
            assert!(
                env.runner
                    .seen()
                    .iter()
                    .any(|cmd| cmd.display().contains("build --dry-run --lists"))
            );
        }
    }

    #[tokio::test]
    async fn the_builders_lines_are_counted_as_they_come() {
        let lines = [
            "list name=l0 source=1 lines=3 rules=3 exceptions=0 disabled=0 protected=0 over-limit=0 not-taken=0",
            "list name=l1 failed=network",
            "index file=/var/run/mfdns-build/index.new bytes=10 lists=2 rules=3 entries=3 peak=1 checksum=00000000000000aa",
        ];
        let dir = tempfile::tempdir().unwrap();
        let env = router(
            &dir,
            2,
            900_000,
            FakeRunner::new().stream("/bin/sh", &lines),
        );
        env.root.mkdir_all("/var/run/milkflint");
        let wanted = model::wanted(env.uci("milkflint").as_ref(), &[]);
        let progress = Progress::start(&env, Why::Now, 2);
        let (report, built) = build(&env, &wanted, 1000, BuildMode::Publish, Some(&progress)).await;
        assert!(built);
        assert_eq!(report.checksum, Some(0xaa));
        assert_eq!(report.lists.len(), 2);
        // both lists done: the last stage it wrote
        let p = progress_of(&env).unwrap();
        assert_eq!(
            (p["stage"].as_str(), p["fetched"].as_u64()),
            (Some("building"), Some(2))
        );
        drop(progress);
        // no index line: it did not end well, whatever it printed before
        let env = router(
            &dir,
            2,
            900_000,
            FakeRunner::new().stream("/bin/sh", &lines[..2]),
        );
        let (report, built) = build(&env, &wanted, 1000, BuildMode::Publish, None).await;
        assert!(!built && report.checksum.is_none());
        // and no builder at all
        let env = router(&dir, 2, 900_000, FakeRunner::new());
        assert!(!build(&env, &wanted, 1000, BuildMode::Publish, None).await.1);
    }

    #[tokio::test]
    async fn no_progress_is_left_after_a_round_refused_or_failed() {
        // refused: not enough memory for two lists of no known size
        let dir = tempfile::tempdir().unwrap();
        let env = router(&dir, 2, 1000, FakeRunner::new());
        assert!(matches!(round(&env, Why::Now).await, Ended::Refused { .. }));
        assert_eq!(progress_of(&env), None);
        assert_eq!(
            env.root.read_json(UPDATE_STATE).unwrap()["result"],
            "refused"
        );
        // failed: the builder could not start
        let dir = tempfile::tempdir().unwrap();
        let env = router(&dir, 2, 900_000, FakeRunner::new());
        assert!(matches!(
            round(&env, Why::Scheduled).await,
            Ended::Failed(_)
        ));
        assert_eq!(progress_of(&env), None);
        // failed: it read the lists but wrote no index
        let dir = tempfile::tempdir().unwrap();
        let lines = ["list name=l0 failed=network", "list name=l1 failed=network"];
        let env = router(
            &dir,
            2,
            900_000,
            FakeRunner::new().stream("/bin/sh", &lines),
        );
        assert!(matches!(round(&env, Why::Retry).await, Ended::Failed(_)));
        assert_eq!(progress_of(&env), None);
        assert_eq!(
            env.root.read_json(UPDATE_STATE).unwrap()["result"],
            "failed"
        );
    }

    /// The builder's report and its index belong together: one without the
    /// other is no index, and the one in use stays.
    #[tokio::test]
    async fn a_report_without_an_index_or_an_index_without_a_report_changes_nothing() {
        let lines = [
            "list name=l0 source=1 lines=9 rules=9 exceptions=0 disabled=0 protected=0 over-limit=0 not-taken=0",
            "index file=/var/run/mfdns-build/index.new bytes=10 lists=1 rules=9 entries=9 peak=1 checksum=0000000000000007",
        ];
        for (said, writes) in [(&lines[..], false), (&lines[..1], true)] {
            let dir = tempfile::tempdir().unwrap();
            let env = router(&dir, 1, 900_000, FakeRunner::new());
            env.root.mkdir_all("/var/run/milkflint");
            env.root.mkdir_all(model::FRONT_DIR);
            env.root.write_atomic(INDEX, b"old", 0o600).unwrap();
            let built = env.root.path(BUILT);
            let builder = move |_: &Cmd| {
                if writes {
                    std::fs::write(&built, "new").unwrap();
                }
            };
            let env = Env(Host::new(
                env.root.clone(),
                Doing::new(FakeRunner::new().stream("/bin/sh", said)).on("/bin/sh", builder),
                SystemClock,
            ));
            assert_eq!(
                round(&env, Why::Now).await,
                Ended::Failed("the builder wrote no index".to_owned()),
                "writes: {writes}"
            );
            assert_eq!(env.root.read_or_empty(INDEX), "old");
            assert!(!env.root.exists(BUILT) && !env.root.exists(INDEX_PREVIOUS));
        }
    }

    /// What the page's text on a refused update is made of.
    #[tokio::test]
    async fn the_state_says_what_a_round_needed_and_what_there_was() {
        for (available, ok) in [(1000, false), (900_000, true)] {
            let dir = tempfile::tempdir().unwrap();
            let env = router(&dir, 2, available, FakeRunner::new());
            let ended = round(&env, Why::Now).await;
            let memory = env.root.read_json(UPDATE_STATE).unwrap()["memory"].clone();
            let kb = |key: &str| memory[key].as_i64().unwrap();
            assert_eq!(memory["ok"], ok);
            assert_eq!(kb("available_kb"), i64::try_from(available).unwrap());
            assert_eq!(kb("reserve_kb"), 100_000);
            assert!(kb("needed_kb") > 0);
            assert_eq!(kb("left_kb"), kb("available_kb") - kb("needed_kb"));
            if !ok {
                let (needed_kb, left_kb) = (kb("needed_kb"), kb("left_kb"));
                assert_eq!(ended, Ended::Refused { needed_kb, left_kb });
            }
        }
    }

    /// The retry the last round asked for, in seconds after it.
    fn retry_after<R>(env: &Env<R>) -> Option<i64> {
        let state = env.root.read_json(UPDATE_STATE)?;
        let at = state["at"].as_i64()?;
        state["next_retry"]
            .as_i64()
            .map(|due| due.saturating_sub(at))
    }

    /// The front refuses the new index (a write cut short, too little
    /// memory for two): the old one is still in use, so the state says so,
    /// it is tried again, and the new counts are no list's normal.
    #[tokio::test]
    async fn a_round_whose_index_the_front_refuses_leaves_the_state_of_the_one_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let lines = [
            "list name=l0 source=1 lines=9 rules=9 exceptions=0 disabled=0 protected=0 over-limit=0 not-taken=0",
            "index file=/var/run/mfdns-build/index.new bytes=10 lists=1 rules=9 entries=9 peak=1 checksum=0000000000000007",
        ];
        let env = router(&dir, 1, 900_000, FakeRunner::new());
        env.root.mkdir_all("/var/run/milkflint");
        env.root.mkdir_all(model::FRONT_DIR);
        env.root.write_atomic(INDEX, b"old", 0o600).unwrap();
        let mut history = History {
            built: true,
            ..History::default()
        };
        history.lists.entry("l0".to_owned()).or_default().last_good = Some(100);
        history
            .lists
            .entry("l0".to_owned())
            .or_default()
            .failed_rounds = 2;
        let before = json!({
            "index": "00000000000000aa", "index_lists": ["l0"], "history": history,
        });
        env.root
            .write_atomic(UPDATE_STATE, before.to_string().as_bytes(), 0o644)
            .unwrap();
        let built = env.root.path(BUILT);
        let builder = move |_: &Cmd| std::fs::write(&built, "new").unwrap();
        let env = Env(Host::new(
            env.root.clone(),
            Doing::new(FakeRunner::new().stream("/bin/sh", &lines)).on("/bin/sh", builder),
            SystemClock,
        ));
        let listener = UnixListener::bind(env.root.path(model::CONTROL)).unwrap();
        let refused = Response::Refused(Refusal::NotAnIndex);
        let front = tokio::spawn(front(listener, 7, refused));
        let ended = round(&env, Why::Scheduled).await;
        assert!(matches!(ended, Ended::NotTaken(_)), "{ended:?}");
        front.await.unwrap();

        assert_eq!(env.root.read_or_empty(INDEX), "old");
        let state = env.root.read_json(UPDATE_STATE).unwrap();
        assert_eq!(state["result"], "not-taken");
        assert_eq!(state["reason"], "Refused(NotAnIndex)");
        assert_eq!(state["index"], "00000000000000aa");
        assert_eq!(state["index_lists"], json!(["l0"]));
        assert_eq!(retry_after(&env), Some(15 * 60));
        let kept = &state["history"]["lists"]["l0"];
        assert_eq!(
            (&kept["last_good"], &kept["seen"]),
            (&json!(100), &json!(9))
        );
    }

    #[tokio::test]
    async fn a_round_refused_or_failed_is_tried_again() {
        // refused: 15 minutes, an hour, then, with no index built since
        // the start, every half hour
        let dir = tempfile::tempdir().unwrap();
        let env = router(&dir, 2, 1000, FakeRunner::new());
        for (why, after) in [
            (Why::Now, 15 * 60),
            (Why::Retry, 60 * 60),
            (Why::Retry, 30 * 60),
            (Why::Retry, 30 * 60),
        ] {
            assert!(matches!(round(&env, why).await, Ended::Refused { .. }));
            assert_eq!(retry_after(&env), Some(after), "{why:?}");
        }
        // failed: the builder could not start
        let dir = tempfile::tempdir().unwrap();
        let env = router(&dir, 2, 900_000, FakeRunner::new());
        assert!(matches!(
            round(&env, Why::Scheduled).await,
            Ended::Failed(_)
        ));
        assert_eq!(retry_after(&env), Some(15 * 60));
    }

    #[tokio::test]
    async fn a_round_refused_or_failed_keeps_the_last_rounds_account_and_index() {
        let dir = tempfile::tempdir().unwrap();
        let env = router(&dir, 2, 1000, FakeRunner::new());
        env.root.mkdir_all("/var/run/milkflint");
        let last = json!({ "at": 100, "lists": [
            { "name": "l0", "verdict": "good", "reason": null, "rules": 5, "not_understood": 0 },
        ], "left_out": [], "accepted": [] });
        let before = json!({
            "at": 100, "why": "scheduled", "result": "swapped", "index": "00000000000000ab",
            "round": last, "index_lists": ["l0"], "history": History::default(),
        });
        env.root
            .write_atomic(UPDATE_STATE, before.to_string().as_bytes(), 0o644)
            .unwrap();
        let state = || env.root.read_json(UPDATE_STATE).unwrap();
        // refused: not enough memory
        assert!(matches!(round(&env, Why::Now).await, Ended::Refused { .. }));
        let s = state();
        assert_eq!(
            (s["result"].as_str(), s["reason"].as_str()),
            (Some("refused"), None)
        );
        assert_eq!(s["round"], last);
        assert_eq!(s["index"], "00000000000000ab");
        assert_eq!(s["index_lists"], json!(["l0"]));
        assert!(s["at"].as_i64().unwrap() > 100);
        // failed: the builder could not start
        let env = router(&dir, 2, 900_000, FakeRunner::new());
        assert!(matches!(round(&env, Why::Now).await, Ended::Failed(_)));
        let s = state();
        assert_eq!(s["result"], "failed");
        assert_eq!(s["reason"], "the builder wrote no index");
        assert_eq!(s["round"], last);
        assert_eq!(s["index"], "00000000000000ab");
    }

    /// Another process's round of updates is under way.
    pub(in crate::dnsfilter) fn another_round(root: &Root) {
        let tool = b"/usr/libexec/milkflint/dnsfilter\0update\0now\0";
        let progress = json!({ "pid": 4242, "since": 1, "why": "now", "stage": "fetching", "fetched": 0, "lists": 2 });
        root.mkdir_all("/proc/4242");
        root.write_atomic("/proc/4242/cmdline", tool, 0o644)
            .unwrap();
        root.write_atomic(
            model::UPDATE_PROGRESS,
            progress.to_string().as_bytes(),
            0o644,
        )
        .unwrap();
    }

    #[tokio::test]
    async fn a_round_waits_for_a_list_on_trial_but_not_for_another_round() {
        // refused for memory: quick, and it writes its state
        let dir = tempfile::tempdir().unwrap();
        let env = router(&dir, 2, 1000, FakeRunner::new());
        env.root.mkdir_all("/var/run/milkflint");
        let lock = env.root.path(UPDATE_LOCK);
        // a list on trial holds the lock (no round's progress): waited for
        let held = FileLock::try_acquire(&lock).unwrap().unwrap();
        let release = async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            drop(held);
        };
        let (ended, ()) = tokio::join!(round(&env, Why::Scheduled), release);
        assert!(matches!(ended, Ended::Refused { .. }), "{ended:?}");
        assert_eq!(
            env.root.read_json(UPDATE_STATE).unwrap()["why"],
            "scheduled"
        );
        // another round holds it, its progress naming the update tool:
        // skipped at once, its state left alone
        std::fs::remove_file(env.root.path(UPDATE_STATE)).unwrap();
        let held = FileLock::try_acquire(&lock).unwrap().unwrap();
        another_round(&env.root);
        let started = std::time::Instant::now();
        assert_eq!(round(&env, Why::Scheduled).await, Ended::Skipped);
        assert!(started.elapsed() < LOCK_POLL);
        assert!(!env.root.exists(UPDATE_STATE));
        drop(held);
    }

    /// It may wait minutes for a list on trial, and the lists be chosen
    /// anew meanwhile.
    #[tokio::test]
    async fn a_round_takes_the_lists_chosen_when_its_turn_comes() {
        let dir = tempfile::tempdir().unwrap();
        let env = router(&dir, 1, 900_000, FakeRunner::new());
        env.root.mkdir_all("/var/run/milkflint");
        let held = FileLock::try_acquire(&env.root.path(UPDATE_LOCK));
        let held = held.unwrap().unwrap();
        let chosen = async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let _: Env<FakeRunner> = router(&dir, 2, 900_000, FakeRunner::new());
            drop(held);
        };
        let env = with_builder(&env, &[built(&[Some(9), Some(9)])]);
        let (ended, ()) = tokio::join!(round(&env, Why::Now), chosen);
        assert_eq!(ended, Ended::Swapped(7));
        assert_eq!(state_of(&env)["index_lists"], json!(["l0", "l1"]));
    }

    /// Under a name there was before, but much shorter: that is no list
    /// that shrank, and the one before it is not kept for it.
    #[tokio::test]
    async fn a_list_with_another_address_is_judged_as_a_new_one() {
        let dir = tempfile::tempdir().unwrap();
        let env = router(&dir, 1, 900_000, FakeRunner::new());
        let rounds = [1000, 10, 10].map(|rules| built(&[Some(rules)]));
        let tool = with_builder(&env, &rounds);
        assert_eq!(round(&tool, Why::Now).await, Ended::Swapped(7));
        // the same address, and far fewer rules: held back
        assert_eq!(round(&tool, Why::Now).await, Ended::Kept);
        let other = env.root.read_or_empty("/etc/config/milkflint");
        let other = other.replace("l.example/0", "l.example/short");
        env.root
            .write_atomic("/etc/config/milkflint", other.as_bytes(), 0o644)
            .unwrap();
        assert_eq!(round(&tool, Why::Now).await, Ended::Swapped(7));
        assert_eq!(state_of(&tool)["round"]["lists"][0]["verdict"], "good");
    }

    #[tokio::test]
    async fn a_failed_build_still_counts_the_lists_that_came() {
        // the first list read, then the builder stopped before its index
        // (as at its address-space limit)
        let lines = [
            "list name=l0 source=1 lines=3000000 rules=3000000 exceptions=0 disabled=0 protected=0 over-limit=0 not-taken=0",
        ];
        let dir = tempfile::tempdir().unwrap();
        let env = router(
            &dir,
            2,
            900_000,
            FakeRunner::new().stream("/bin/sh", &lines),
        );
        let guessed = model::needed_kb(
            &model::wanted(env.uci("milkflint").as_ref(), &[]),
            &History::default(),
        );
        assert!(matches!(round(&env, Why::Now).await, Ended::Failed(_)));
        let history = history_in(env.root.read_json(UPDATE_STATE).as_ref());
        assert_eq!(history.lists["l0"].seen, Some(3_000_000));
        assert_eq!(history.lists["l0"].last_good, None);
        // the next round reckons with it
        let wanted = model::wanted(env.uci("milkflint").as_ref(), &[]);
        assert!(model::needed_kb(&wanted, &history) > guessed);
    }

    #[tokio::test]
    async fn the_progress_says_loading_through_the_swap_and_goes_with_the_round() {
        let dir = tempfile::tempdir().unwrap();
        let env = router(&dir, 1, 900_000, FakeRunner::new());
        env.root.mkdir_all("/var/run/milkflint");
        env.root.mkdir_all(model::FRONT_DIR);
        env.root.mkdir_all(BUILD_DIR);
        env.root.write_atomic(INDEX, b"old", 0o600).unwrap();
        env.root.write_atomic(BUILT, b"new", 0o600).unwrap();
        let progress = Progress::start(&env, Why::Now, 1);
        progress.loading();
        // with no front to ask: in place, and swapped
        assert_eq!(swap(&env, 7).await, Ended::Swapped(7));
        assert_eq!(progress_of(&env).unwrap()["stage"], "loading");
        drop(progress);
        assert_eq!(progress_of(&env), None);
    }

    /// The builder's lines for the lists `l0`, `l1`…, each with so many
    /// rules or not come, and its index's.
    pub(in crate::dnsfilter) fn built(rules: &[Option<u32>]) -> Vec<String> {
        let list = |(n, rules): (usize, &Option<u32>)| {
            rules.map_or_else(
                || format!("list name=l{n} failed=network"),
                |r| {
                    format!(
                        "list name=l{n} source=1 lines={r} rules={r} exceptions=0 \
                         disabled=0 protected=0 over-limit=0 not-taken=0"
                    )
                },
            )
        };
        let mut lines: Vec<String> = rules.iter().enumerate().map(list).collect();
        lines.push(
            "index file=/var/run/mfdns-build/index.new bytes=3 lists=1 rules=9 entries=9 peak=1 \
             checksum=0000000000000007"
                .to_owned(),
        );
        lines
    }

    /// The router of `env` with a builder that gives `lines` and an index
    /// for each of `rounds`.
    pub(in crate::dnsfilter) fn with_builder(
        env: &Env<FakeRunner>,
        rounds: &[Vec<String>],
    ) -> Env<Doing> {
        let runner = rounds.iter().fold(FakeRunner::new(), |r, lines| {
            let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
            r.stream("/bin/sh", &lines)
        });
        let at = env.root.path(BUILT);
        let builder = move |_: &Cmd| std::fs::write(&at, "new").unwrap();
        Env(Host::new(
            env.root.clone(),
            Doing::new(runner).on("/bin/sh", builder),
            SystemClock,
        ))
    }

    fn state_of<R>(env: &Env<R>) -> Value {
        env.root.read_json(UPDATE_STATE).unwrap()
    }

    /// The first index waits for the front's start; one with a list missing
    /// is kept from it for two rounds, and is used without the list at the
    /// third.
    #[tokio::test]
    async fn a_list_that_stays_away_is_left_out_at_the_third_round() {
        let dir = tempfile::tempdir().unwrap();
        let env = router(&dir, 2, 900_000, FakeRunner::new());
        env.root.mkdir_all(model::FRONT_DIR);
        let missing = || built(&[Some(9), None]);
        let env = with_builder(
            &env,
            &[built(&[Some(9), Some(5)]), missing(), missing(), missing()],
        );
        assert_eq!(round(&env, Why::Now).await, Ended::Swapped(7));
        let first = state_of(&env);
        assert_eq!(
            (&first["result"], &first["index"], &first["index_lists"]),
            (
                &json!("swapped"),
                &json!("0000000000000007"),
                &json!(["l0", "l1"])
            )
        );
        assert_eq!(first["next_retry"], Value::Null);
        assert_eq!(env.root.read_or_empty(INDEX), "new");
        assert!(!env.root.exists(BUILT), "it was moved, not copied");

        env.root.write_atomic(INDEX, b"in use", 0o600).unwrap();
        for _ in 0..2 {
            assert_eq!(round(&env, Why::Scheduled).await, Ended::Kept);
            let kept = state_of(&env);
            assert_eq!(
                (&kept["result"], &kept["index"]),
                (&json!("kept"), &json!("0000000000000007"))
            );
            assert_eq!(retry_after(&env), Some(15 * 60));
            assert_eq!(env.root.read_or_empty(INDEX), "in use");
            assert!(!env.root.exists(BUILT));
        }
        assert_eq!(round(&env, Why::Scheduled).await, Ended::Swapped(7));
        assert_eq!(state_of(&env)["round"]["left_out"], json!(["l1"]));
        assert_eq!(env.root.read_or_empty(INDEX), "new");
        let logged: Vec<String> = env.runner.fake.seen().iter().map(Cmd::display).collect();
        let of = |what: &str| logged.iter().filter(|l| l.contains(what)).count();
        assert_eq!(of("a list is left out of the index after three rounds"), 1);
        assert_eq!(of("update (scheduled): 2 lists"), 3);
    }

    /// Nothing in the index's place can be moved away, or put there.
    #[tokio::test]
    async fn an_index_that_cannot_be_moved_leaves_the_one_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let env = router(&dir, 1, 900_000, FakeRunner::new());
        env.root.mkdir_all(model::FRONT_DIR);
        env.root.write_atomic(INDEX, b"in use", 0o600).unwrap();
        // no new index there: the old one is put back
        let no_new = "the new index could not be put in place";
        assert_eq!(swap(&env, 7).await, Ended::Failed(no_new.to_owned()));
        assert_eq!(env.root.read_or_empty(INDEX), "in use");
        // the same with none in use
        std::fs::remove_file(env.root.path(INDEX)).unwrap();
        assert_eq!(swap(&env, 7).await, Ended::Failed(no_new.to_owned()));
        assert!(!env.root.exists(INDEX));
        // a folder where the one before would go
        env.root.write_atomic(INDEX, b"in use", 0o600).unwrap();
        env.root
            .mkdir_all(format!("{INDEX_PREVIOUS}/in-the-way").as_str());
        assert_eq!(
            swap(&env, 7).await,
            Ended::Failed("the index in use could not be kept".to_owned())
        );
        assert_eq!(env.root.read_or_empty(INDEX), "in use");
    }

    /// The front refuses the first index ever, as one it set aside: it isn't
    /// left in place, where the front would trust it at its next start.
    #[tokio::test]
    async fn a_first_index_the_front_refuses_is_not_left_for_its_start() {
        let dir = tempfile::tempdir().unwrap();
        let env = router(&dir, 1, 900_000, FakeRunner::new());
        env.root.mkdir_all(model::FRONT_DIR);
        env.root.mkdir_all(BUILD_DIR);
        env.root.write_atomic(BUILT, b"new", 0o600).unwrap();
        let listener = UnixListener::bind(env.root.path(model::CONTROL)).unwrap();
        let refused = Response::Refused(Refusal::Quarantined);
        let front = tokio::spawn(front(listener, 7, refused));
        assert!(matches!(swap(&env, 7).await, Ended::NotTaken(_)));
        front.await.unwrap();
        assert!(!env.root.exists(INDEX));
    }

    #[tokio::test]
    async fn a_list_is_not_tried_while_a_round_runs_or_without_the_memory() {
        let dir = tempfile::tempdir().unwrap();
        let env = router(&dir, 1, 1000, FakeRunner::new());
        let list = &model::wanted(env.uci("milkflint").as_ref(), &[])[0];
        assert_eq!(trial(&env, list).await, Err("memory"));
        let held = FileLock::try_acquire(&env.root.path(UPDATE_LOCK))
            .unwrap()
            .unwrap();
        assert_eq!(trial(&env, list).await, Err("busy"));
        drop(held);
        // the job can't be written
        let env = router(&dir, 1, 900_000, FakeRunner::new());
        full_flash(&env.root, TRIAL_JOB);
        assert_eq!(trial(&env, list).await, Err("failed"));
        assert!(
            !env.runner
                .seen()
                .iter()
                .any(|c| c.display().starts_with("/bin/sh"))
        );
    }

    /// What fetching needs is shown to the builder where it is there: a
    /// name that isn't would keep its jail from starting.
    #[tokio::test]
    async fn the_builder_sees_only_what_is_there_and_the_routers_own_names() {
        let dir = tempfile::tempdir().unwrap();
        let env = router(&dir, 1, 900_000, FakeRunner::new());
        env.root.mkdir_all("/etc/ssl/certs");
        env.root
            .write_atomic("/etc/ssl/certs/ca-certificates.crt", b"", 0o644)
            .unwrap();
        let shown = builder(&env, 64, &["router.lan".to_owned()], JOB, BUILT).display();
        assert!(
            shown.contains(" -r /etc/ssl/certs/ca-certificates.crt "),
            "{shown}"
        );
        assert!(!shown.contains("uclient-fetch"), "{shown}");
        assert!(shown.ends_with(" --protect router.lan"), "{shown}");
    }
}
