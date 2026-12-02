//! `banip-monitor`: banIP's runs, drops and counters for the page.
//!
//! It follows banIP's log lines (`logread -f -t -l 1000000 -e banIP`), keeps
//! its runs, logged drops and autoblock events in RAM, samples banIP's
//! nftables rule and flood counters every five minutes, copies its loaded
//! sets and refreshes its report after runs, when behind, and at most every
//! half hour while the page is watching.

use std::fs::{self, File, OpenOptions};
use std::future::Future;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt as _;
use std::pin::Pin;
use std::time::Duration;

use milkflint_sys::{Cmd, Root, Runner, SystemClock, SystemRunner};
use serde_json::Value;
use tokio::time::MissedTickBehavior;

use super::{Banip, DIR, DROPS, DROPS_OLD, EVENTS, NFT, STATE};
use crate::banip::model::monitor::{Append, Monitor, STEP};
use crate::banip::model::{nft as nftm, status, uc};

const DROPS_MAX: u64 = 1024 * 1024;
const EVENTS_MAX: u64 = 256 * 1024;
const REPORT_MAX: i64 = 200_000;
const TICK_SECS: u64 = 30;
const LOGREAD: &str = "/sbin/logread";

/// Open file handles for `drops.tsv` and `events.tsv`, rotated at their caps.
#[derive(Default)]
struct Files {
    drops: Option<File>,
    events: Option<File>,
}

impl Files {
    fn append<R: Runner + 'static>(&mut self, banip: &Banip<R>, item: Append) {
        let (is_drops, line) = match item {
            Append::Drop(l) => (true, l),
            Append::Event(l) => (false, l),
        };
        let (path, cap, slot) = if is_drops {
            (DROPS, DROPS_MAX, &mut self.drops)
        } else {
            (EVENTS, EVENTS_MAX, &mut self.events)
        };
        let real = banip.root.path(path);
        if slot.is_none() {
            let opened = OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o644)
                .open(&real)
                .ok();
            *slot = opened;
        }
        let Some(f) = slot.as_mut() else {
            return;
        };
        f.write_all(line.as_bytes()).unwrap_or(());
        f.write_all(b"\n").unwrap_or(());
        f.flush().unwrap_or(());
        if fs::metadata(&real).is_ok_and(|m| m.len() > cap) {
            *slot = None;
            if is_drops {
                fs::rename(&real, banip.root.path(DROPS_OLD)).unwrap_or(());
            } else {
                // the events keep their newer half
                let text = banip.read(path).unwrap_or_default();
                let lines: Vec<&str> = text.split('\n').collect();
                let keep = lines.get(lines.len() / 2..).unwrap_or_default().join("\n");
                let _: bool = banip.write(path, &keep, 0o644);
            }
        }
    }
}

fn save<R: Runner + 'static>(banip: &Banip<R>, mon: &mut Monitor, now: i64) {
    if !mon.due(now) {
        return;
    }
    let _: bool = banip.write(STATE, &mon.text(), 0o644);
    mon.written(now);
}

async fn sample<R: Runner + 'static>(banip: &Banip<R>, mon: &mut Monitor, t: i64) {
    if !banip.table_loaded().await {
        return;
    }
    let inbound = banip
        .cmd(
            Cmd::new(NFT)
                .args(["-t", "-j", "list", "chain", "inet", "banIP", "_inbound"])
                .timeout(Duration::from_secs(60)),
        )
        .await;
    let outbound = banip
        .cmd(
            Cmd::new(NFT)
                .args(["-t", "-j", "list", "chain", "inet", "banIP", "_outbound"])
                .timeout(Duration::from_secs(60)),
        )
        .await;
    let counters = banip
        .cmd(
            Cmd::new(NFT)
                .args(["-j", "list", "counters", "table", "inet", "banIP"])
                .timeout(Duration::from_secs(60)),
        )
        .await;
    let (rules, flood) = nftm::read_counters(&inbound, &outbound, &counters);
    mon.sample(t, &rules, &flood);
}

async fn report<R: Runner + 'static>(banip: &Banip<R>, mon: &mut Monitor, t: i64) {
    mon.reported(None);
    if banip.processing() {
        return;
    }
    let _: bool = banip.dump_sets().await;
    if status::entries(banip.runtime().as_ref()) > REPORT_MAX {
        mon.reported(Some(t));
        return;
    }
    banip.background("report");
    mon.reported(Some(t));
}

async fn step<R: Runner + 'static>(
    banip: &Banip<R>,
    mon: &mut Monitor,
    sampled: &mut i64,
    now: i64,
) {
    mon.advance(now);
    if now.saturating_sub(*sampled) >= STEP {
        sample(banip, mon, now).await;
        *sampled = now;
        mon.set_nft(banip.table_loaded().await);
    }
    let stale = || {
        !banip.dump_fresh()
            && uc::get(banip.runtime().as_ref(), "status").and_then(Value::as_str) == Some("active")
    };
    if mon.report_wanted(now, stale, || banip.report_watched_at()) {
        report(banip, mon, now).await;
    }
    save(banip, mon, now);
}

/// Runs the monitor until `stop` resolves (exit `0`) or `logread` ends
/// (exit `1`, so procd restarts it when `logd` restarts).
pub async fn run_with<R: Runner + 'static>(
    banip: &Banip<R>,
    mut stop: Pin<Box<dyn Future<Output = ()> + Send>>,
    tick_every: Duration,
) -> u8 {
    banip.mkdir(DIR);
    let mut mon = Monitor::start(banip.read_json(STATE), banip.now());
    let Ok(mut lines) = banip
        .runner
        .lines(Cmd::new(LOGREAD).args(["-f", "-t", "-l", "1000000", "-e", "banIP"]))
    else {
        return 1;
    };
    let mut files = Files::default();
    let mut tick = tokio::time::interval(tick_every);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    // first tick after `tick_every`, as the shell's `while sleep 30; do echo TICK`
    let _ = tick.tick().await;
    let mut sampled: i64 = 0;
    let code = loop {
        tokio::select! {
            () = &mut stop => break 0,
            line = lines.next() => {
                let Some(line) = line else {
                    break 1;
                };
                let now = banip.now();
                for item in mon.on_line(&line) {
                    files.append(banip, item);
                }
                step(banip, &mut mon, &mut sampled, now).await;
            }
            _ = tick.tick() => {
                let now = banip.now();
                step(banip, &mut mon, &mut sampled, now).await;
            }
        }
    };
    mon.urgent = true;
    save(banip, &mut mon, banip.now());
    code
}

/// Runs `banip-monitor` on the router until `logread` ends (exit 1) or
/// `stop` resolves (flushing the final state and exiting 0).
pub async fn run_until(stop: Pin<Box<dyn Future<Output = ()> + Send>>) -> u8 {
    let banip = Banip::new(
        Root::system(),
        SystemRunner,
        std::sync::Arc::new(SystemClock),
    );
    run_with(&banip, stop, Duration::from_secs(TICK_SECS)).await
}

/// Runs `banip-monitor` on the router, until `logread` ends (exit 1).
pub async fn run() -> u8 {
    run_until(Box::pin(std::future::pending())).await
}
