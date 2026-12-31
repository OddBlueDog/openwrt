//! The Traffic priorities page's LAN ingress classifier. procd starts one
//! worker when enabled, with a fresh configuration after network or firewall
//! events.
//!
//! It works with or without Smart Queue. Uploads get their mark as they
//! arrive from a local network. What uses it depends on what's on: Smart
//! Queue's CAKE sorts both directions by the marks and puts a download's
//! back itself (queue.rs says when). Otherwise a second table puts it back
//! as the download goes out to its network (restore.rs).
mod detect;
mod lan;
mod nft;
mod policy;
mod queue;
mod reader;
mod restore;
mod status;
mod watch;

pub(crate) use status::counters;
use status::{Classifier, Detection};
use std::ffi::OsString;
use std::fmt::Write as _;
use std::io::Write;
use std::sync::Mutex;
use std::time::Duration;

use milkflint_core::{Failing, lock};
use milkflint_sys::nft::{BatchSender, SystemNft};
use milkflint_sys::uci::{self, Package};
use milkflint_sys::{Cmd, Host, Output, Runner, SystemRunner, block_on};
use serde_json::Value;
use tokio::time::Instant;

use detect::Detector;
use lan::{Layout, Ways};
use policy::{Mode, Policy};
use queue::Queue;
use status::{Marks, Restored};

pub(crate) const STATUS: &str = "/var/run/milkflint/priorities.json";
pub(crate) const NFT: &str = "/usr/sbin/nft";
/// The most connections held at Background at once.
const BULK_MAX: usize = 1024;
/// Subprocess deadline for table installs, clears and state queries.
const CMD_TIMEOUT: Duration = Duration::from_secs(10);
/// Cap on logged stderr text so a verbose failure stays one readable log line.
const MAX_LOG_STDERR: usize = 512;

type Result<T> = std::result::Result<T, &'static str>;

fn collapse_stderr(text: &str) -> String {
    let mut out = String::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if !out.is_empty() {
            out.push_str(" | ");
        }
        for ch in line.chars() {
            if out.len() >= MAX_LOG_STDERR {
                out.push_str("...");
                return out;
            }
            out.push(if ch.is_control() { ' ' } else { ch });
        }
    }
    out
}

fn format_cmd_failure(
    op: &str,
    prog: &str,
    elapsed_ms: u128,
    o: &Output,
    batch_bytes: Option<usize>,
) -> String {
    let mut msg = format!("op={op} prog={prog} elapsed_ms={elapsed_ms}");
    match o.code {
        Some(code) => write!(msg, " code={code}").unwrap_or(()),
        None => msg.push_str(" code=none"),
    }
    match o.signal {
        Some(sig) => write!(msg, " signal={sig}").unwrap_or(()),
        None => msg.push_str(" signal=none"),
    }
    write!(msg, " timed_out={} truncated={}", o.timed_out, o.truncated).unwrap_or(());
    if let Some(bytes) = batch_bytes {
        write!(msg, " batch_bytes={bytes}").unwrap_or(());
    }
    let stderr = collapse_stderr(&o.stderr_text());
    if !stderr.is_empty() {
        write!(msg, " stderr={stderr}").unwrap_or(());
    }
    msg
}

fn format_refresh_failure(
    elapsed_ms: u128,
    v4: usize,
    v6: usize,
    batch_bytes: usize,
    err: &std::io::Error,
) -> String {
    let mut msg =
        format!("op=refresh elapsed_ms={elapsed_ms} v4={v4} v6={v6} batch_bytes={batch_bytes}");
    match err.raw_os_error() {
        Some(errno) => write!(msg, " errno={errno}").unwrap_or(()),
        None => msg.push_str(" errno=none"),
    }
    let detail = collapse_stderr(&err.to_string());
    if !detail.is_empty() {
        write!(msg, " error={detail}").unwrap_or(());
    }
    msg
}

/// A line for the system log, which procd takes from stderr.
fn log(line: &str) {
    writeln!(std::io::stderr(), "{line}").unwrap_or(());
}

/// One that isn't an error, which it takes from stdout.
fn note(line: &str) {
    writeln!(std::io::stdout(), "{line}").unwrap_or(());
}

/// What the worker works on: the router, or a test's.
#[derive(Debug)]
struct Env<R = SystemRunner> {
    host: Host<R>,
    /// Takes the connections held at Background.
    nft: Box<dyn BatchSender>,
    /// Takes the lines for the system log.
    log: fn(&str),
    /// Takes those that aren't errors.
    note: fn(&str),
    /// What was tried and hasn't worked since. Each thing goes by its own
    /// name here: one that works says nothing about another.
    failing: Mutex<Failing<&'static str>>,
}

impl<R> Env<R> {
    fn new(host: Host<R>) -> Self {
        Self {
            host,
            nft: Box::new(SystemNft),
            log,
            note,
            failing: Mutex::default(),
        }
    }

    /// Logs `line`, once however often `what` is tried again: until it fails
    /// another way or has worked. `how` is what doesn't change between tries.
    /// Whether it was logged.
    fn failed(&self, what: &'static str, how: String, line: &str) -> bool {
        let news = lock(&self.failing).news(what, how);
        if news {
            (self.log)(line);
        }
        news
    }

    fn worked(&self, what: &'static str) {
        lock(&self.failing).worked(&what);
    }
}

async fn run<R: Runner>(
    env: &Env<R>,
    op: &'static str,
    prog: &str,
    args: &[&str],
    input: Option<&str>,
) -> Result<String> {
    let batch_bytes = input.map(str::len);
    let mut cmd = Cmd::new(prog)
        .args(args.iter().copied())
        .timeout(CMD_TIMEOUT);
    if let Some(data) = input {
        cmd = cmd.stdin(data.as_bytes().to_vec());
    }
    let started = Instant::now();
    let done = env.host.runner.run(cmd).await;
    let elapsed_ms = started.elapsed().as_millis();
    let o = done.map_err(|e| {
        let detail = collapse_stderr(&e.to_string());
        let batch = batch_bytes.map_or_else(String::new, |n| format!(" batch_bytes={n}"));
        let line =
            format!("op={op} prog={prog} elapsed_ms={elapsed_ms}{batch} spawn_error={detail}");
        let _logged = env.failed(op, detail, &line);
        "Could not read router state"
    })?;
    // A successful command can still have exceeded the capture limit.
    // Never base a network layout or a counter reading on a partial reply.
    if !o.success() || o.truncated {
        let how = format_cmd_failure(op, prog, 0, &o, None);
        let line = format_cmd_failure(op, prog, elapsed_ms, &o, batch_bytes);
        let _logged = env.failed(op, how, &line);
        return Err(if o.success() {
            "Incomplete router state"
        } else {
            "Could not apply traffic priorities. Check the system log."
        });
    }
    env.worked(op);
    // netifd's dump has the provider's text in it, which can be any bytes
    Ok(o.stdout_text())
}

async fn apply<R: Runner>(env: &Env<R>, op: &'static str, batch: &str) -> Result<()> {
    run(env, op, NFT, &["-f", "-"], Some(batch)).await.map(drop)
}

fn refresh_bulk<R>(env: &Env<R>, flows: &[(detect::Flow, u64)]) -> Result<()> {
    let started = Instant::now();
    let (mut v4, mut v6, mut size) = (0, 0, 0);
    let sent = nft::refresh_batch(flows).and_then(|batch| {
        (v4, v6, size) = (batch.v4, batch.v6, batch.bytes.len());
        env.nft.send_batch(&batch.bytes, batch.ack_seq)
    });
    sent.map_err(|e| {
        let elapsed_ms = started.elapsed().as_millis();
        let line = format_refresh_failure(elapsed_ms, v4, v6, size, &e);
        let _logged = env.failed("refresh", e.to_string(), &line);
        "Could not apply traffic priorities. Check the system log."
    })?;
    env.worked("refresh");
    Ok(())
}

async fn accounting<R: Runner>(env: &Env<R>, software: bool) -> bool {
    let on = env
        .host
        .root
        .read_line("/proc/sys/net/netfilter/nf_conntrack_acct");
    let args = ["list", "flowtable", "inet", "fw4", "ft"];
    on.as_deref() == Some("1")
        && (!software
            || run(env, "check_flowtable", NFT, &args, None)
                .await
                .is_ok_and(|s| s.lines().any(|l| l.trim() == "counter")))
}

/// A table still there, with a chain hooked on each network's device. None
/// when it's gone.
async fn chains_in_place<R: Runner>(
    env: &Env<R>,
    op: &'static str,
    family: &str,
    hooks: &[status::Hook],
    layout: &Layout,
) -> Option<bool> {
    let args = ["-t", "list", "table", family, nft::TABLE];
    let table = run(env, op, NFT, &args, None).await.ok()?;
    Some(
        hooks
            .iter()
            .all(|h| status::hooked(&table, *h, layout.lans.keys())),
    )
}

// Stopping the firewall deletes both tables. The kernel can also drop
// one network's hooks when a bridge or VLAN is recreated under the same
// name. A reload sees an unchanged plan, so ask the kernel directly.
async fn check_rules<R: Runner>(env: &Env<R>, layout: &Layout, restored: Restored) -> Result<()> {
    let classify = [status::CLASSIFY];
    let restore = [status::LEARN, status::RESTORE];
    let mut there = chains_in_place(env, "check_table", "inet", &classify, layout).await;
    if there == Some(true) && restored == Restored::Router {
        there = chains_in_place(env, "check_restore", "netdev", &restore, layout).await;
    }
    match there {
        None => Err("The priority rules were removed. Putting them back."),
        Some(false) => Err("A network's priority rules went with its device. Putting them back."),
        Some(true) => Ok(()),
    }
}

/// What ended a watch over the rules.
#[derive(Debug)]
struct Lost {
    why: &'static str,
    /// It was logged, as news.
    logged: bool,
}

/// What came of `what`, which the watch ends with when it failed.
fn still_good<R>(env: &Env<R>, what: &'static str, done: Result<()>) -> Option<Lost> {
    let Err(why) = done else {
        env.worked(what);
        return None;
    };
    let logged = env.failed(what, why.to_owned(), why);
    Some(Lost { why, logged })
}

/// Watches for transfers and alerts, and that the rules stay, until
/// something is wrong with them.
async fn monitor<R: Runner>(
    env: &Env<R>,
    plan: &Plan,
    watch_available: bool,
    mut marks: Marks<'_>,
    generation: &str,
) -> Lost {
    let host = &env.host;
    let Plan {
        layout, policy: p, ..
    } = plan;
    let installed = Classifier::Installed(generation);
    let mut watch = watch::Watch::default();
    watch.report.unavailable = !watch_available;
    let transfers = p.p2p != Mode::Off || p.downloads != Mode::Off;
    let mut detector = Detector::default();
    let mut published = false;
    let start = Instant::now();
    let mut timer = tokio::time::interval(Duration::from_secs(if transfers { 2 } else { 4 }));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut checked = None;
    let mut last_activity = start;
    let mut seen = start;
    let mut written = false;
    loop {
        let _tick = timer.tick().await;
        // Leaving with an error has the caller put the rules back.
        if seen.elapsed() >= Duration::from_secs(10) {
            let there = check_rules(env, layout, marks.restored).await;
            if let Some(lost) = still_good(env, "rules", there) {
                return lost;
            }
            seen = Instant::now();
            if marks.restored == Restored::Retrying {
                marks.restored = restored(env, plan.put_back.as_deref()).await;
                written = false;
            }
        }
        let ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        let watching = p.watch && watch_available;
        if watching {
            watch.sample(env, ms).await;
        }
        let report = p.watch.then_some(&watch.report);
        let publish = |state, message, hits: &[detect::Hit]| {
            let root = &host.root;
            status::publish(installed, state, root, message, Some(marks), hits, report);
        };
        if !transfers {
            // Nothing to report again when neither transfers nor alerts are sampled.
            if watching || !written {
                publish(Detection::Off, None, &[]);
                written = true;
            }
            continue;
        }
        if checked.is_none_or(|t: Instant| t.elapsed() >= Duration::from_secs(10)) {
            checked = accounting(env, plan.software).await.then(Instant::now);
        }
        let counters = || reader::read(&host.root, layout, p, ms);
        let read = checked
            .ok_or("Connection or software offload accounting unavailable.")
            .and_then(|_| counters());
        let (hits, message) = match read {
            Err(e) => {
                detector = Detector::default();
                publish(Detection::Unavailable, Some(e), &[]);
                continue; // stop refreshing, let kernel timeouts run
            }
            Ok(samples) => {
                let any = !samples.is_empty();
                let hits = detector.sample(p, ms, samples, || counters().unwrap_or_default());
                if !any || detector.moved() {
                    last_activity = Instant::now();
                }
                let stale = last_activity.elapsed() >= Duration::from_secs(10);
                (
                    hits,
                    stale.then_some("No fresh connection counters. Waiting for traffic."),
                )
            }
        };
        // The busiest first (as sorted). The whole set is sent again each
        // time, so a host with thousands of peers mustn't make that slow.
        let eligible: Vec<_> = hits
            .iter()
            .filter(|h| h.background)
            .take(BULK_MAX)
            .map(|h| (h.flow, h.remaining_ms))
            .collect();
        if (published || !eligible.is_empty())
            && let Some(lost) = still_good(env, "background", refresh_bulk(env, &eligible))
        {
            return lost;
        }
        published = !eligible.is_empty();
        let state = if message.is_some() {
            Detection::Waiting
        } else {
            Detection::Active
        };
        publish(state, message, &hits);
    }
}

async fn clear<R: Runner>(env: &Env<R>, reason: Option<&str>) -> Result<()> {
    status::stopped(&env.host.root, Classifier::Uncertain, None);
    apply(env, "clear", nft::CLEAR).await?;
    status::stopped(&env.host.root, Classifier::Off, reason);
    Ok(())
}

/// Why nothing is installed, when something else rules it out.
fn off_reason(milk: &Package, fw: &Package) -> Option<&'static str> {
    let safety = crate::speed_limits::model::settings(Some(milk), Some(fw));
    if milk.get_str("priorities", "enabled") != Some("1") {
        Some("Off")
    } else if safety.ap {
        Some("Unavailable in access point mode.")
    } else if safety.hw_offload || safety.wed {
        // The chip forwards an established connection by itself: past the
        // rules, and past what puts a download's mark back. Only a
        // connection's first packets would be marked.
        Some("Hardware offloading sends connections past the priority rules.")
    } else {
        None
    }
}

async fn state<R: Runner>(
    env: &Env<R>,
    op: &'static str,
    prog: &str,
    args: &[&str],
    problem: &'static str,
) -> Result<Value> {
    serde_json::from_str(&run(env, op, prog, args, None).await?).map_err(|_| problem)
}

/// Installs what puts downloads' marks back, unless Smart Queue does it.
///
/// In a transaction of its own: a kernel without egress hooks refuses it,
/// and the classifier must not go with it.
async fn restored<R: Runner>(env: &Env<R>, table: Option<&str>) -> Restored {
    let Some(table) = table else {
        return Restored::Queue;
    };
    if apply(env, "install_restore", table).await.is_ok() {
        return Restored::Router;
    }
    Restored::failed(egress_hooks(&env.host).await)
}

/// Whether this kernel has egress hooks at all. None when nft gave no answer.
///
/// nft words a missing device and a missing hook alike, so its message
/// doesn't tell. A chain on lo, which is always there, does; only checked,
/// it's never installed.
async fn egress_hooks<R: Runner>(host: &Host<R>) -> Option<bool> {
    let cmd = Cmd::new(NFT)
        .args(["-c", "-f", "-"])
        .stdin(restore::PROBE.as_bytes().to_vec())
        .timeout(CMD_TIMEOUT);
    host.run(cmd).await?.code.map(|code| code == 0)
}

/// What a worker installs, and watches by.
#[derive(Debug)]
struct Plan {
    layout: Layout,
    policy: Policy,
    queue: Queue,
    /// What large downloads are measured against, 0 when no speed is known.
    kbit: u64,
    /// Software flow offloading is on.
    software: bool,
    /// What puts downloads' marks back, unless the queue does.
    put_back: Option<String>,
}

/// What the settings and the networks come to.
#[derive(Debug)]
enum Decision {
    Install(Box<Plan>),
    /// Something rules it out: no rules, and nothing to watch.
    Off(&'static str),
    /// The networks can't be told apart as they are: no rules until they can.
    Unclear(&'static str),
}

/// Works out what to do; an error leaves what's installed as it is.
async fn decide<R: Runner>(env: &Env<R>) -> Result<Decision> {
    const UNAVAILABLE: &str = "Router settings unavailable";
    let host = &env.host;
    let get = |name: &str| host.uci(name).ok_or(UNAVAILABLE);
    let milk = get("milkflint")?;
    let fw = get("firewall")?;
    if let Some(reason) = off_reason(&milk, &fw) {
        return Ok(Decision::Off(reason));
    }
    // none is no queue; one that doesn't parse says nothing
    let sqm = uci::Uci::new(host.root.clone())
        .load("sqm")
        .map_err(|_| UNAVAILABLE)?;
    let dump = state(
        env,
        "network_dump",
        "/bin/ubus",
        &["call", "network.interface", "dump"],
        "Missing network status",
    )
    .await?;
    let multi_wan = host.uci("mwan3").is_some_and(|p| {
        p.get_str("globals", "enabled") != Some("0") && p.of_type("interface").next().is_some()
    });
    let queue = Queue::read(sqm.as_ref(), &milk, &lan::wans(&dump), multi_wan);
    let kbit = queue.line(&milk)?;
    let policy = Policy::read(&milk, kbit)?;
    let addresses = state(
        env,
        "ip_addr",
        "/sbin/ip",
        &["-j", "addr", "show"],
        "Missing LAN addresses",
    )
    .await?;
    let ways = queue.ways();
    let layout = match Layout::read(&fw, &get("network")?, &dump, &addresses, ways) {
        Ok(l) => l,
        Err(problem) => return Ok(Decision::Unclear(problem)),
    };
    Ok(Decision::Install(Box::new(Plan {
        put_back: (ways == Ways::Any).then(|| restore::render(&layout)),
        software: fw
            .of_type("defaults")
            .any(|(_, s)| s.get_str("flow_offloading") == Some("1")),
        layout,
        policy,
        queue,
        kbit,
    })))
}

/// Everything a worker starts from: the rules, and in a comment what else it
/// reads once. The init script restarts the worker only when this text
/// changes, so its counters and what it has learned about transfers outlive a
/// save or a network event that changes none of it.
async fn plan<R: Runner>(env: &Env<R>) -> Result<String> {
    let plan = match decide(env).await? {
        Decision::Off(_) => return Ok(String::new()),
        Decision::Unclear(problem) => return Err(problem),
        Decision::Install(plan) => plan,
    };
    let p = &plan.policy;
    Ok(format!(
        "# queue {} rate {} p2p {:?} from {} peers at {} kbit/s downloads {:?} offload {}\n{}{}",
        plan.queue.name(),
        plan.kbit,
        p.p2p,
        p.swarm_peers,
        p.swarm_kbit,
        p.downloads,
        plan.software,
        nft::render(&plan.layout, p),
        plan.put_back.as_deref().unwrap_or_default()
    ))
}

/// Installs the rules: the plan they're from, and whether what the alerts
/// need went in. None when there are none to have.
async fn install<R: Runner>(env: &Env<R>) -> Result<Option<(Box<Plan>, bool)>> {
    let mut plan = match decide(env).await? {
        Decision::Off(reason) => {
            clear(env, Some(reason)).await?;
            return Ok(None);
        }
        Decision::Unclear(problem) => {
            clear(env, Some(problem)).await?;
            return Err(problem);
        }
        Decision::Install(plan) => plan,
    };
    // A read racing the atomic replacement must never pair new counters
    // with the previous installation. A failed batch can leave it intact.
    status::stopped(&env.host.root, Classifier::Uncertain, None);
    let batch = |p: &Plan| nft::render(&p.layout, &p.policy);
    let watch_available = match apply(env, "install", &batch(&plan)).await {
        Ok(()) => true,
        Err(_) if plan.policy.watch => {
            // Some images lack dynamic set counters. The first transaction
            // was atomic. Retry only without the optional measurement.
            plan.policy.watch = false;
            apply(env, "install_no_watch", &batch(&plan)).await?;
            plan.policy.watch = true;
            false
        }
        Err(e) => return Err(e),
    };
    Ok(Some((plan, watch_available)))
}

/// Puts the rules in place and keeps them there; back without an error only
/// when there are none to keep. `previous` is the installation that was
/// lost, until it's logged that there's another.
async fn start<R: Runner>(env: &Env<R>, previous: &mut Option<String>) -> Result<()> {
    let installed = install(env).await.inspect_err(|e| {
        let _logged = env.failed("install_rules", (*e).to_owned(), e);
    })?;
    // Only this has worked now. What ended the last watch can end the next
    // one too, and is logged again only once that has worked.
    env.worked("install_rules");
    let Some((plan, watch_available)) = installed else {
        return Ok(());
    };
    let marks = Marks {
        queue: plan.queue.name(),
        restored: restored(env, plan.put_back.as_deref()).await,
        line_kbit: plan.kbit,
        warning: plan.layout.warning,
    };
    let clock = &env.host.clock;
    let generation = format!("{:x}-{:x}", clock.unix_micros(), std::process::id());
    if let Some(previous) = previous.take() {
        (env.note)(&format!(
            "priorities recovered: previous_generation={previous} generation={generation}"
        ));
    }
    let lost = monitor(env, &plan, watch_available, marks, &generation).await;
    *previous = lost.logged.then_some(generation);
    Err(lost.why)
}

/// The worker: the rules put back whenever something is wrong with them.
async fn work<R: Runner>(env: &Env<R>) -> Result<()> {
    let mut previous = None;
    while let Err(e) = start(env, &mut previous).await {
        status::stopped(&env.host.root, Classifier::Uncertain, Some(e));
        tokio::time::sleep(Duration::from_secs(15)).await;
    }
    std::future::pending().await
}

/// The procd worker, its read-only preview, and the service's stop action.
pub fn main(args: &[OsString]) -> u8 {
    let env = Env::new(Host::system());
    let done = match args.first().and_then(|s| s.to_str()) {
        Some("run") => block_on(work(&env)),
        Some("clear") => block_on(clear(&env, Some("Off"))),
        Some("plan") => block_on(plan(&env))
            .map(|p| p.map(|text| write!(std::io::stdout(), "{text}").unwrap_or(()))),
        _ => return 2,
    };
    exit_code(done)
}

/// The tool's exit code, and why it didn't do what it was asked.
fn exit_code(done: Option<Result<()>>) -> u8 {
    match done {
        Some(Ok(())) => 0,
        Some(Err(e)) => {
            log(e);
            1
        }
        None => 1,
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    reason = "tests"
)]
mod worker_tests;
