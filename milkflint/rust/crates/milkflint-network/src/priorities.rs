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
use std::time::{Duration, Instant};

use milkflint_sys::{
    Cmd, Output, Root, Runner, SystemRunner,
    uci::{Package, Uci},
};
use serde_json::Value;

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

async fn run(op: &str, prog: &str, args: &[&str], input: Option<&str>) -> Result<String> {
    let batch_bytes = input.map(str::len);
    let mut cmd = Cmd::new(prog)
        .args(args.iter().copied())
        .timeout(CMD_TIMEOUT);
    if let Some(data) = input {
        cmd = cmd.stdin(data.as_bytes().to_vec());
    }
    let started = Instant::now();
    let o = SystemRunner.run(cmd).await.map_err(|e| {
        let elapsed_ms = started.elapsed().as_millis();
        let detail = collapse_stderr(&e.to_string());
        if let Some(bytes) = batch_bytes {
            writeln!(
                std::io::stderr(),
                "op={op} prog={prog} elapsed_ms={elapsed_ms} batch_bytes={bytes} spawn_error={detail}"
            )
            .unwrap_or(());
        } else {
            writeln!(
                std::io::stderr(),
                "op={op} prog={prog} elapsed_ms={elapsed_ms} spawn_error={detail}"
            )
            .unwrap_or(());
        }
        "Could not read router state"
    })?;
    let elapsed_ms = started.elapsed().as_millis();
    if !o.success() {
        writeln!(
            std::io::stderr(),
            "{}",
            format_cmd_failure(op, prog, elapsed_ms, &o, batch_bytes)
        )
        .unwrap_or(());
        return Err("Could not apply traffic priorities. Check the system log.");
    }
    // A successful command can still have exceeded the capture limit.
    // Never base a network layout or a counter reading on a partial reply.
    if o.truncated {
        writeln!(
            std::io::stderr(),
            "{}",
            format_cmd_failure(op, prog, elapsed_ms, &o, batch_bytes)
        )
        .unwrap_or(());
        return Err("Incomplete router state");
    }
    String::from_utf8(o.stdout).map_err(|_| "Invalid router state")
}

async fn apply(op: &str, batch: &str) -> Result<()> {
    run(op, NFT, &["-f", "-"], Some(batch)).await.map(drop)
}

fn refresh_bulk(flows: &[(detect::Flow, u64)]) -> Result<()> {
    let started = Instant::now();
    let batch = nft::refresh_batch(flows).map_err(|e| {
        let elapsed_ms = started.elapsed().as_millis();
        let (v4, v6) = flows.iter().fold((0_usize, 0_usize), |(v4, v6), (f, _)| {
            if f.src.is_ipv4() {
                (v4.saturating_add(1), v6)
            } else {
                (v4, v6.saturating_add(1))
            }
        });
        writeln!(
            std::io::stderr(),
            "{}",
            format_refresh_failure(elapsed_ms, v4, v6, 0, &e)
        )
        .unwrap_or(());
        "Could not apply traffic priorities. Check the system log."
    })?;
    if let Err(e) = milkflint_sys::nft::send_batch(&batch.bytes, batch.ack_seq) {
        let elapsed_ms = started.elapsed().as_millis();
        writeln!(
            std::io::stderr(),
            "{}",
            format_refresh_failure(elapsed_ms, batch.v4, batch.v6, batch.bytes.len(), &e)
        )
        .unwrap_or(());
        return Err("Could not apply traffic priorities. Check the system log.");
    }
    Ok(())
}

async fn accounting(root: &Root, software: bool) -> bool {
    root.read_line("/proc/sys/net/netfilter/nf_conntrack_acct")
        .as_deref()
        == Some("1")
        && (!software
            || run(
                "check_flowtable",
                NFT,
                &["list", "flowtable", "inet", "fw4", "ft"],
                None,
            )
            .await
            .is_ok_and(|s| s.lines().any(|l| l.trim() == "counter")))
}

/// A table still there, with a chain hooked on each network's device. None
/// when it's gone.
async fn chains_in_place(family: &str, hooks: &[status::Hook], layout: &Layout) -> Option<bool> {
    let args = ["-t", "list", "table", family, nft::TABLE];
    let table = run("check_table", NFT, &args, None).await.ok()?;
    Some(
        hooks
            .iter()
            .all(|h| status::hooked(&table, *h, layout.lans.keys())),
    )
}

async fn monitor(
    root: &Root,
    layout: &Layout,
    p: &Policy,
    software: bool,
    watch_available: bool,
    mut marks: Marks<'_>,
    generation: &str,
) -> Result<()> {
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
        // Stopping the firewall (`fw4 flush`) deletes every table, this one
        // too, and starting it again reloads nothing here; so does a flush
        // by hand. The kernel also takes one network's hook away with its
        // device (a bridge or VLAN set up again), and the device comes back
        // under the same name, so the plan a reload compares is unchanged.
        // Leaving with an error has the caller put the rules back.
        if seen.elapsed() >= Duration::from_secs(10) {
            let mut there = chains_in_place("inet", &[status::CLASSIFY], layout).await;
            if there == Some(true) && marks.restored == Restored::Router {
                there = chains_in_place("netdev", &[status::LEARN, status::RESTORE], layout).await;
            }
            match there {
                None => return Err("The priority rules were removed. Putting them back."),
                Some(false) => {
                    return Err(
                        "A network's priority rules went with its device. Putting them back.",
                    );
                }
                Some(true) => seen = Instant::now(),
            }
            if marks.restored == Restored::Retrying {
                marks.restored = restored(Some(&restore::render(layout))).await;
                written = false;
            }
        }
        let ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        let watching = p.watch && watch_available;
        if watching {
            watch.sample(ms).await;
        }
        let report = p.watch.then_some(&watch.report);
        let publish = |state, message, hits: &[detect::Hit]| {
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
            checked = accounting(root, software).await.then(Instant::now);
        }
        let read = checked
            .ok_or("Connection or software offload accounting unavailable.")
            .and_then(|_| reader::read(root, layout, p, ms));
        let (hits, message) = match read {
            Err(e) => {
                detector = Detector::default();
                publish(Detection::Unavailable, Some(e), &[]);
                continue; // stop refreshing, let kernel timeouts run
            }
            Ok(samples) => {
                let any = !samples.is_empty();
                let hits = detector.sample(p, ms, samples);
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
        if published || !eligible.is_empty() {
            refresh_bulk(&eligible)?;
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

fn next_generation(previous_generation: &mut Option<String>, recovering: &mut bool) -> String {
    let installed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let generation = format!("{installed:x}-{:x}", std::process::id());
    if *recovering {
        let previous = previous_generation.as_deref().unwrap_or("none");
        writeln!(
            std::io::stdout(),
            "priorities recovered: previous_generation={previous} generation={generation}"
        )
        .unwrap_or(());
        *recovering = false;
    }
    *previous_generation = Some(generation.clone());
    generation
}

async fn clear(root: &Root, reason: Option<&str>) -> Result<()> {
    status::stopped(root, Classifier::Uncertain, None);
    apply("clear", nft::CLEAR).await?;
    status::stopped(root, Classifier::Off, reason);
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

async fn state(op: &str, prog: &str, args: &[&str], problem: &'static str) -> Result<Value> {
    serde_json::from_str(&run(op, prog, args, None).await?).map_err(|_| problem)
}

/// Installs what puts downloads' marks back, unless Smart Queue does it.
///
/// In a transaction of its own: a kernel without egress hooks refuses it,
/// and the classifier must not go with it.
async fn restored(table: Option<&str>) -> Restored {
    let Some(table) = table else {
        return Restored::Queue;
    };
    if apply("install_restore", table).await.is_ok() {
        return Restored::Router;
    }
    Restored::failed(egress_hooks().await)
}

/// Whether this kernel has egress hooks at all. None when nft gave no answer.
///
/// nft words a missing device and a missing hook alike, so its message
/// doesn't tell. A chain on lo, which is always there, does; only checked,
/// it's never installed.
async fn egress_hooks() -> Option<bool> {
    let cmd = Cmd::new(NFT)
        .args(["-c", "-f", "-"])
        .stdin(restore::PROBE.as_bytes().to_vec())
        .timeout(CMD_TIMEOUT);
    let checked = SystemRunner.run(cmd).await.ok()?;
    checked.code.map(|code| code == 0)
}

async fn start(
    root: &Root,
    dry: bool,
    previous_generation: &mut Option<String>,
    recovering: &mut bool,
) -> Result<()> {
    let uci = Uci::new(root.clone());
    let get = |name: &str| {
        uci.load(name)
            .ok()
            .flatten()
            .ok_or("Router settings unavailable")
    };
    let milk = get("milkflint")?;
    let fw = get("firewall")?;
    let reason = off_reason(&milk, &fw);
    if reason.is_some() {
        if !dry {
            clear(root, reason).await?;
        }
        return Ok(());
    }
    let sqm = uci.load("sqm").map_err(|_| "Router settings unavailable")?;
    let dump = state(
        "network_dump",
        "/bin/ubus",
        &["call", "network.interface", "dump"],
        "Missing network status",
    )
    .await?;
    let queue = Queue::read(sqm.as_ref(), &milk, &lan::wans(&dump));
    let kbit = queue.line(&milk)?;
    let mut p = Policy::read(&milk, kbit)?;
    let addresses = state(
        "ip_addr",
        "/sbin/ip",
        &["-j", "addr", "show"],
        "Missing LAN addresses",
    )
    .await?;
    let ways = queue.ways();
    let layout = match Layout::read(&fw, &get("network")?, &dump, &addresses, ways) {
        Ok(l) => l,
        Err(problem) => {
            if !dry {
                clear(root, Some(problem)).await?;
            }
            return Err(problem);
        }
    };
    let put_back = (ways == Ways::Any).then(|| restore::render(&layout));
    let batch = nft::render(&layout, &p);
    let software = fw
        .of_type("defaults")
        .any(|(_, s)| s.get_str("flow_offloading") == Some("1"));
    if dry {
        // Everything a worker starts from: the rules, and in a comment what
        // else it reads once. The init script restarts the worker only when
        // this text changes, so its counters and what it has learned about
        // transfers outlive a save or a network event that changes none of it.
        write!(
            std::io::stdout(),
            "# queue {} rate {kbit} p2p {:?} from {} peers at {} kbit/s downloads {:?} offload {software}\n{batch}{}",
            queue.name(),
            p.p2p,
            p.swarm_peers,
            p.swarm_kbit,
            p.downloads,
            put_back.unwrap_or_default()
        )
        .unwrap_or(());
        return Ok(());
    }
    // A read racing the atomic replacement must never pair new counters
    // with the previous installation. A failed batch can leave it intact.
    status::stopped(root, Classifier::Uncertain, None);
    let watch_available = match apply("install", &batch).await {
        Ok(()) => true,
        Err(_) if p.watch => {
            // Some images lack dynamic set counters. The first transaction
            // was atomic. Retry only without the optional measurement.
            p.watch = false;
            apply("install_no_watch", &nft::render(&layout, &p)).await?;
            p.watch = true;
            false
        }
        Err(e) => return Err(e),
    };
    let marks = Marks {
        queue: queue.name(),
        restored: restored(put_back.as_deref()).await,
        line_kbit: kbit,
        warning: layout.warning,
    };
    let generation = next_generation(previous_generation, recovering);
    monitor(
        root,
        &layout,
        &p,
        software,
        watch_available,
        marks,
        &generation,
    )
    .await
}

/// The procd worker, its read-only preview, and the service's stop action.
pub fn main(args: &[OsString]) -> u8 {
    let Some(cmd @ ("run" | "clear" | "plan")) = args.first().and_then(|s| s.to_str()) else {
        return 2;
    };
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 1;
    };
    let root = Root::system();
    rt.block_on(async {
        if cmd == "clear" {
            return u8::from(clear(&root, Some("Off")).await.is_err());
        }
        let mut previous_generation = None;
        let mut recovering = false;
        loop {
            match start(
                &root,
                cmd == "plan",
                &mut previous_generation,
                &mut recovering,
            )
            .await
            {
                Ok(()) if cmd == "plan" => return 0,
                Ok(()) => std::future::pending::<()>().await,
                Err(e) => {
                    writeln!(std::io::stderr(), "{e}").unwrap_or(());
                    if cmd == "plan" {
                        return 1;
                    }
                    recovering = true;
                    status::stopped(&root, Classifier::Uncertain, Some(e));
                    tokio::time::sleep(Duration::from_secs(15)).await;
                }
            }
        }
    })
}

#[cfg(test)]
mod tests;
