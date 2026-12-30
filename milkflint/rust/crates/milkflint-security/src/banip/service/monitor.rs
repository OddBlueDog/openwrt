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

use milkflint_sys::{Cmd, Host, Runner};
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
        let mut file = slot.take().or_else(|| {
            OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o644)
                .open(&real)
                .ok()
        });
        if let Some(f) = &mut file {
            f.write_all(format!("{line}\n").as_bytes()).unwrap_or(());
        }
        *slot = file;
        if fs::metadata(&real).is_ok_and(|m| m.len() > cap) {
            *slot = None;
            if is_drops {
                fs::rename(&real, banip.root.path(DROPS_OLD)).unwrap_or(());
            } else {
                // the events keep their newer half
                let text = banip.root.read_lossy(path).unwrap_or_default();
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
    mon.sample(t, &rules, flood);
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

async fn step<R: Runner + 'static>(banip: &Banip<R>, mon: &mut Monitor, now: i64) {
    mon.set_back(now);
    mon.advance(now);
    if now.saturating_sub(mon.sampled) >= STEP {
        sample(banip, mon, now).await;
        mon.sampled = now;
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
    let code = loop {
        tokio::select! {
            () = &mut stop => break 0,
            line = lines.next() => {
                let Some(line) = line else {
                    break 1;
                };
                let now = banip.now();
                mon.set_back(now);
                for item in mon.on_line(&line) {
                    files.append(banip, item);
                }
                step(banip, &mut mon, now).await;
            }
            _ = tick.tick() => {
                let now = banip.now();
                step(banip, &mut mon, now).await;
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
    let banip = Banip::new(Host::system());
    run_with(&banip, stop, Duration::from_secs(TICK_SECS)).await
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use std::path::Path;

    use milkflint_sys::{FakeClock, FakeRunner, Output, Root};
    use serde_json::json;

    use super::super::tests::{NOW, put, read, router, seen};
    use super::super::{REPORT_WATCH, RUNTIME, SETS_DIR};
    use super::*;
    use crate::tests::Doing;

    const TABLE: &str = "/usr/sbin/nft -t list chain inet banIP _reject";
    const ALL: &str = "/usr/sbin/nft list table inet banIP";
    const REPORT: &str = "/usr/libexec/milkflint/banip-action report";

    fn banip<R: Runner + 'static>(d: &Path, runner: R) -> Banip<R> {
        Banip::new(Host::new(Root::at(d), runner, FakeClock::new(NOW)))
    }

    fn state(d: &Path) -> Value {
        serde_json::from_str(&read(d, STATE)).unwrap()
    }

    /// Nothing in the log for long: it samples and saves on its own, until
    /// it's stopped.
    #[tokio::test]
    async fn a_quiet_log() {
        let dir = router();
        let d = dir.path();
        let fake = FakeRunner::new()
            .answer(TABLE, Output::ok(""))
            .answer(TABLE, Output::ok(""));
        let quiet = Doing::new(fake.clone()).quiet(LOGREAD);
        let banip = banip(d, quiet);
        let path = banip.root.path(STATE);
        // stopped once it has saved
        let saved = async move {
            while !path.exists() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        };
        let code = run_with(&banip, Box::pin(saved), Duration::from_millis(1)).await;
        assert_eq!(code, 0);
        let state = state(d);
        assert_eq!(
            (&state["nft"], &state["counters"]["at"]),
            (&json!(true), &json!(NOW))
        );
        // sampled once in five minutes, however often it wakes
        assert_eq!(seen(&fake).iter().filter(|c| *c == TABLE).count(), 2);
    }

    #[tokio::test]
    async fn no_log_to_follow() {
        let dir = router();
        let banip = banip(dir.path(), FakeRunner::new());
        let never = Box::pin(std::future::pending());
        assert_eq!(run_with(&banip, never, Duration::from_secs(30)).await, 1);
        assert_eq!(read(dir.path(), STATE), "");
    }

    /// The drops and the events stay within what RAM they may take: the
    /// older drops one file back, of the events the newer half.
    #[test]
    fn full_files_make_room() {
        let dir = router();
        let d = dir.path();
        let banip = banip(d, FakeRunner::new());
        let mut files = Files::default();
        let row = "x".repeat(1023);
        put(d, DROPS, &format!("{row}\n").repeat(1024));
        for line in ["last", "next"] {
            files.append(&banip, Append::Drop(line.to_owned()));
        }
        assert!(read(d, DROPS_OLD).ends_with("x\nlast\n"));
        assert_eq!(read(d, DROPS), "next\n");
        // the file it holds is the one that goes on
        files.append(&banip, Append::Drop("more".to_owned()));
        assert_eq!(read(d, DROPS), "next\nmore\n");

        let old = (0..256)
            .map(|n| format!("{n}{row}\n"))
            .collect::<Vec<_>>()
            .concat();
        put(d, EVENTS, &old);
        for line in ["last", "next"] {
            files.append(&banip, Append::Event(line.to_owned()));
        }
        let kept = read(d, EVENTS);
        assert!(
            kept.starts_with("129x") && kept.ends_with("x\nlast\nnext\n"),
            "{kept:.9}"
        );
    }

    /// A line that can't be written is lost; the next ones aren't.
    #[test]
    fn a_file_that_cannot_be_written() {
        let dir = router();
        let d = dir.path();
        let banip = banip(d, FakeRunner::new());
        let mut files = Files::default();
        files.append(&banip, Append::Drop("lost".to_owned()));
        banip.mkdir(DIR);
        files.append(&banip, Append::Drop("kept".to_owned()));
        assert_eq!(read(d, DROPS), "kept\n");
    }

    /// After a run the page's report is made again: by the copy of the sets
    /// that is behind, not while the next run is under way.
    #[tokio::test]
    async fn a_report_after_a_run() {
        for (status, reports) in [("active", true), ("processing", false)] {
            let dir = router();
            let d = dir.path();
            put(
                d,
                RUNTIME,
                &json!({ "status": status, "last_run": "two" }).to_string(),
            );
            put(d, &format!("{SETS_DIR}/.stamp"), r#"{ "run": "one" }"#);
            put(d, REPORT_WATCH, "1");
            let runner = FakeRunner::new()
                .answer(TABLE, Output::ok(""))
                .answer(TABLE, Output::ok(""))
                .answer(TABLE, Output::ok(""))
                .stream(ALL, &["}"]);
            let banip = banip(d, runner);
            let mut mon = Monitor::start(None, 0);
            let now = banip.now();
            step(&banip, &mut mon, now).await;
            assert_eq!(
                seen(&banip.runner).contains(&REPORT.to_owned()),
                reports,
                "{status}"
            );
            assert_eq!(banip.dump_fresh(), reports, "{status}");
            assert_eq!(state(d)["nft"], true);
        }
    }

    /// The clock set back: what the state has is from a time still to come.
    #[tokio::test]
    async fn a_clock_set_back_does_not_stop_it() {
        let dir = router();
        let d = dir.path();
        let later = NOW + 86_400;
        put(
            d,
            STATE,
            &json!({
                "version": 1, "last_ms": later * 1000,
                "series": { "step": 300, "end": later, "counted": [1], "logged": [2], "flood": [3] },
                "report_at": later,
            })
            .to_string(),
        );
        let drop = format!(
            "Sun Nov 29 20:43:41 2026 [{NOW}.100] kern.warn kernel: banIP/inbound/drop/debl.v4: \
             IN=eth1 OUT= SRC=192.0.2.7 DST=203.0.113.9 PROTO=TCP SPT=1234 DPT=22"
        );
        let banip = banip(d, FakeRunner::new().stream(LOGREAD, &[&drop]));
        let never = Box::pin(std::future::pending());
        assert_eq!(run_with(&banip, never, Duration::from_secs(30)).await, 1);
        assert!(read(d, DROPS).contains("192.0.2.7"));
        let state = state(d);
        assert_eq!(state["series"]["logged"], json!([3]));
        assert_eq!(state["series"]["end"], json!(NOW - NOW % 300));
        assert_eq!(state["report_at"], json!(NOW));
    }

    #[tokio::test]
    async fn set_back_between_two_looks_it_goes_on_from_there() {
        let dir = router();
        let d = dir.path();
        let tables = (0..4).fold(FakeRunner::new(), |r, _| r.answer(TABLE, Output::ok("")));
        let banip = banip(d, tables);
        banip.mkdir(DIR);
        let mut mon = Monitor::start(None, 0);
        let start = banip.now();
        let back = start - 3600;
        for now in [start, back, back + STEP] {
            step(&banip, &mut mon, now).await;
        }
        assert_eq!(state(d)["counters"]["at"], json!(back + STEP));
    }
}
