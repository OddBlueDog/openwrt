//! Smart Queue's optional LAN ingress classifier. procd starts one worker
//! when enabled, with a fresh configuration after network or firewall events.
mod detect;
mod lan;
mod nft;
mod policy;
mod reader;
mod watch;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Write;
use std::time::{Duration, Instant};

use milkflint_sys::{
    Cmd, Root, Runner, SystemRunner,
    uci::{Package, Uci},
};
use serde_json::{Value, json};

use detect::{Detector, Hit};
use lan::Layout;
use policy::{Mode, Policy};

pub(crate) const STATUS: &str = "/var/run/milkflint/priorities.json";
pub(crate) const NFT: &str = "/usr/sbin/nft";
/// The most connections held at Background at once.
const BULK_MAX: usize = 1024;

type Result<T> = std::result::Result<T, &'static str>;

async fn run(prog: &str, args: &[&str], input: Option<&str>) -> Result<String> {
    let mut cmd = Cmd::new(prog)
        .args(args.iter().copied())
        .timeout(Duration::from_secs(4));
    if let Some(data) = input {
        cmd = cmd.stdin(data.as_bytes().to_vec());
    }
    let o = SystemRunner
        .run(cmd)
        .await
        .map_err(|_| "Could not read router state")?;
    if !o.success() {
        writeln!(std::io::stderr(), "{prog}: {}", o.stderr_text()).unwrap_or(());
        return Err("Could not apply traffic priorities. Check the system log.");
    }
    Ok(o.stdout_text())
}

async fn apply(batch: &str) -> Result<()> {
    run(NFT, &["-f", "-"], Some(batch)).await.map(drop)
}

fn status(
    root: &Root,
    message: Option<&str>,
    warning: Option<&str>,
    hits: &[Hit],
    watch: Option<&watch::Report>,
) {
    let mut devices = BTreeMap::new();
    for hit in hits {
        let d = devices
            .entry(hit.flow.src)
            .or_insert((0_usize, 0_usize, 0_usize, 0_usize, 0_u64));
        d.0 = d.0.saturating_add(1);
        d.1 = d.1.saturating_add(usize::from(hit.p2p));
        d.2 = d.2.saturating_add(usize::from(hit.download));
        d.3 = d.3.saturating_add(usize::from(hit.background));
        d.4 = d.4.saturating_add(hit.bytes);
    }
    let rows: Vec<_> = devices.iter().take(128).map(|(ip,(count,p2p,downloads,background,bytes))|
        json!({"device":ip,"count":count,"p2p":p2p,"downloads":downloads,"background":background,"bytes":bytes})).collect();
    let data = json!({"message":message,"warning":warning,"devices":rows,"total":hits.len(),"more":devices.len().saturating_sub(rows.len()),"watch":watch});
    root.write_json(STATUS, &data, 0o600).unwrap_or(());
}

pub(crate) fn counters(text: &str) -> (BTreeMap<String, u64>, BTreeMap<String, u64>) {
    let mut counts = BTreeMap::new();
    let mut bytes = BTreeMap::new();
    let mut tokens = text.split_ascii_whitespace();
    while let Some(word) = tokens.next() {
        if word == "counter"
            && let (Some(name), Some("{"), Some("packets"), Some(n), Some("bytes"), Some(b)) = (
                tokens.next(),
                tokens.next(),
                tokens.next(),
                tokens.next(),
                tokens.next(),
                tokens.next(),
            )
            && let Ok(packets) = n.parse::<u64>()
            && let Ok(size) = b.parse::<u64>()
        {
            let _old = counts.insert(name.to_owned(), packets);
            let _previous = bytes.insert(name.to_owned(), size);
        }
    }
    (counts, bytes)
}

fn active_rate(sqm: &Package, milk: &Package) -> Result<u64> {
    // A PPPoE change moves the same section from the port to the session.
    let dev = milk.get_str("priorities", "interface");
    let q = milk
        .get_str("priorities", "queue")
        .and_then(|name| sqm.section(name))
        .filter(|q| q.stype == "queue")
        .or_else(|| {
            sqm.of_type("queue")
                .map(|(_, q)| q)
                .find(|q| dev.is_some() && q.get_str("interface") == dev)
        })
        .ok_or("The internet queue has moved. Check Smart Queue.")?;
    if q.get_str("enabled") != Some("1") {
        return Ok(0);
    }
    let iq = q.get_str("iqdisc_opts").unwrap_or_default();
    let eq = q.get_str("eqdisc_opts").unwrap_or_default();
    let diffserv = |s: &str| {
        s.split_ascii_whitespace().rev().find(|k| {
            matches!(
                *k,
                "besteffort" | "precedence" | "diffserv3" | "diffserv4" | "diffserv8"
            )
        }) == Some("diffserv4")
    };
    if q.get_str("script") != Some("layer_cake.qos")
        || q.get_str("qdisc") != Some("cake")
        || !diffserv(iq)
        || !diffserv(eq)
        || q.get_str("squash_ingress") != Some("0")
        || q.get_str("squash_dscp") == Some("0")
        || iq
            .split_ascii_whitespace()
            .rev()
            .find(|k| matches!(*k, "wash" | "nowash"))
            == Some("nowash")
        || milk.get_str("cake", "dscp_restore") != Some("1")
    {
        return Err(
            "A LuCI override conflicts with Diffserv4, download wash or priority restoration.",
        );
    }
    q.get_str("download")
        .and_then(|k| k.parse().ok())
        .filter(|n| (1..=10_000_000).contains(n))
        .ok_or("Check the configured download speed.")
}

async fn accounting(root: &Root, software: bool) -> bool {
    root.read_line("/proc/sys/net/netfilter/nf_conntrack_acct")
        .as_deref()
        == Some("1")
        && (!software
            || run(NFT, &["list", "flowtable", "inet", "fw4", "ft"], None)
                .await
                .is_ok_and(|s| s.lines().any(|l| l.trim() == "counter")))
}

async fn monitor(
    root: &Root,
    layout: &Layout,
    p: &Policy,
    software: bool,
    watch_available: bool,
) -> Result<()> {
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
        // by hand. Leaving with an error has the caller put the rules back.
        if seen.elapsed() >= Duration::from_secs(10) {
            let _table = run(NFT, &["-t", "list", "table", "inet", "mf_priorities"], None)
                .await
                .map_err(|_| "The priority rules were removed. Putting them back.")?;
            seen = Instant::now();
        }
        let ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        let watching = p.watch && watch_available;
        if watching {
            watch.sample(ms).await;
        }
        let report = p.watch.then_some(&watch.report);
        if !transfers {
            // Nothing to report again when neither transfers nor alerts are sampled.
            if watching || !written {
                status(root, None, layout.warning, &[], report);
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
                status(root, Some(e), layout.warning, &[], report);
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
            apply(&nft::refresh(&eligible)).await?;
        }
        published = !eligible.is_empty();
        status(root, message, layout.warning, &hits, report);
    }
}

async fn clear(root: &Root, reason: Option<&str>) -> Result<()> {
    apply(nft::CLEAR).await?;
    status(root, reason, None, &[], None);
    Ok(())
}

async fn start(root: &Root, dry: bool) -> Result<()> {
    let uci = Uci::new(root.clone());
    let get = |name: &str| {
        uci.load(name)
            .ok()
            .flatten()
            .ok_or("Router settings unavailable")
    };
    let milk = get("milkflint")?;
    let fw = get("firewall")?;
    let safety = crate::speed_limits::model::settings(Some(&milk), Some(&fw));
    let reason = if milk.get_str("priorities", "enabled") != Some("1") {
        Some("Off")
    } else if safety.ap {
        Some("Unavailable in access point mode.")
    } else if safety.hw_offload || safety.wed {
        Some("Hardware offloading bypasses Smart Queue.")
    } else {
        None
    };
    if reason.is_some() {
        if !dry {
            clear(root, reason).await?;
        }
        return Ok(());
    }
    let kbit = active_rate(&get("sqm")?, &milk)?;
    if kbit == 0 {
        if !dry {
            clear(root, Some("Smart Queue is off.")).await?;
        }
        return Ok(());
    }
    let mut p = Policy::read(&milk, kbit)?;
    let dump: Value = serde_json::from_str(
        &run("/bin/ubus", &["call", "network.interface", "dump"], None).await?,
    )
    .map_err(|_| "Missing network status")?;
    let addresses: Value =
        serde_json::from_str(&run("/sbin/ip", &["-j", "addr", "show"], None).await?)
            .map_err(|_| "Missing LAN addresses")?;
    let layout = match Layout::read(&fw, &get("network")?, &dump, &addresses) {
        Ok(l) => l,
        Err(problem) => {
            if !dry {
                clear(root, Some(problem)).await?;
            }
            return Err(problem);
        }
    };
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
            "# rate {kbit} p2p {:?} from {} peers at {} kbit/s downloads {:?} offload {software}\n{batch}",
            p.p2p,
            p.swarm_peers,
            p.swarm_kbit,
            p.downloads
        )
        .unwrap_or(());
        return Ok(());
    }
    let watch_available = match apply(&batch).await {
        Ok(()) => true,
        Err(_) if p.watch => {
            // Some images lack dynamic set counters. The first transaction
            // was atomic. Retry only without the optional measurement.
            p.watch = false;
            apply(&nft::render(&layout, &p)).await?;
            p.watch = true;
            false
        }
        Err(e) => return Err(e),
    };
    monitor(root, &layout, &p, software, watch_available).await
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
        loop {
            match start(&root, cmd == "plan").await {
                Ok(()) if cmd == "plan" => return 0,
                Ok(()) => std::future::pending::<()>().await,
                Err(e) => {
                    writeln!(std::io::stderr(), "{e}").unwrap_or(());
                    if cmd == "plan" {
                        return 1;
                    }
                    status(&root, Some(e), None, &[], None);
                    tokio::time::sleep(Duration::from_secs(15)).await;
                }
            }
        }
    })
}

#[cfg(test)]
mod tests;
