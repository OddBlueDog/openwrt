//! Device control's background service and CLI commands (`restore`, `ntp`).

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::time::Duration;

use milkflint_core::uc::{self, Num};
use milkflint_core::ucjson;
use milkflint_sys::uci::Uci;
use milkflint_sys::{Cmd, Runner, SystemRunner, conntrack};
use serde_json::{Value, json};
use tokio::signal::unix::{SignalKind, signal};
use tracing::error;

use super::model::{self, LOADED_PATH, RUN_DIR, TODAY_PATH};
use super::service::Env;

const HOUR: i64 = 3600;

/// A line in the system log as the ucode service wrote it
/// (`logger -t device-control`), so the Logs page finds it as before.
async fn log<R: Runner>(env: &Env<R>, msg: &str) {
    let cmd = Cmd::new("/usr/bin/logger")
        .args(["-t", "device-control", msg])
        .timeout(Duration::from_secs(10));
    drop(env.runner.run(cmd).await);
}

fn write_loaded<R: Runner>(env: &Env<R>, off: i64) {
    env.mkdir(RUN_DIR);
    drop(
        env.root
            .write_atomic(LOADED_PATH, format!("{off}\n").as_bytes(), 0o644),
    );
}

/// fw4 include (`device-control restore`): fills the nftables sets from the
/// persisted state file and records the UTC offset fw4 loaded with.
pub fn restore<R: Runner>(env: &Env<R>) -> bool {
    let Ok(_guard) = env.state_lock() else {
        error!("device-control: could not lock the state for restore");
        return false;
    };
    let now = env.now();
    write_loaded(env, env.offset(now));
    let Some(st) = env.checked_state(now) else {
        error!("device-control: could not read the state for restore");
        return false;
    };
    if st.changed {
        let _ = env.save_state(&st);
    }
    env.fill(&st, now)
}

/// ntpd hotplug (`device-control ntp ACTION STRATUM`).
pub async fn ntp<R: Runner>(env: &Env<R>, action: &str, stratum_raw: Option<&str>) {
    // `+(stratum ?? '16')`: text that isn't a number is NaN, never synced
    let s = uc::to_number(stratum_raw.unwrap_or("16"));
    let synced = action != "unsync" && s.as_f64() > 0.0 && s.as_f64() < 16.0;
    let stratum = match s {
        Num::Int(i) => i.to_string(),
        Num::UInt(u) => u.to_string(),
        Num::Double(f) => ucjson::double(f),
        Num::NaN => ucjson::double(f64::NAN),
    };
    let _ = env.write_clock(&format!(
        "{{ \"synced\": {synced}, \"stratum\": {stratum}, \"at\": {} }}",
        env.now()
    ));
    if action == "step" {
        // The NTP hook runs even on routers without Device control.
        if env.sets_ready().await {
            let _ = restore(env);
        }
        env.signal_service();
    }
}

/// CLI entrypoint for `device-control restore` and `device-control ntp ...`.
pub fn cli_main(args: &[OsString]) -> u8 {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 1;
    };
    let env = Env::system();
    let first = args.first().map(|a| a.to_string_lossy());
    match first.as_deref() {
        Some("restore") => u8::from(!restore(&env)),
        Some("ntp") => {
            let action = args
                .get(1)
                .map_or_default(|a| a.to_string_lossy().into_owned());
            let stratum = args.get(2).map(|a| a.to_string_lossy().into_owned());
            rt.block_on(ntp(&env, &action, stratum.as_deref()));
            0
        }
        _ => 2,
    }
}

struct LoopState {
    was_blocked: BTreeMap<String, bool>,
    today: Option<Value>,
}

async fn note_totals<R: Runner>(env: &Env<R>, state: &mut LoopState, now: i64, off: i64) {
    let day = model::date_of(now, off);
    if state
        .today
        .as_ref()
        .and_then(|v| v.get("day"))
        .and_then(Value::as_str)
        == Some(day.as_str())
    {
        return;
    }
    let Some(t) = env.totals().await else {
        return;
    };
    let l = model::local_day(now, off);
    let mut totals_obj = serde_json::Map::with_capacity(t.len());
    for (mac, vals) in t {
        drop(totals_obj.insert(mac, json!([vals[0], vals[1]])));
    }
    let next = json!({
        "day": day,
        "since": now,
        "midnight": l.midnight,
        "totals": totals_obj,
    });
    let mut text = ucjson::to_string(&next);
    text.push('\n');
    env.mkdir(RUN_DIR);
    drop(env.root.write_atomic(TODAY_PATH, text.as_bytes(), 0o644));
    state.today = Some(next);
}

async fn tick<R: Runner>(env: &Env<R>, state: &mut LoopState) -> Duration {
    let now = env.now();
    let off = env.offset(now);

    // DST transition since fw4 loaded its ruleset (`+loaded != off`: text
    // that isn't a number reloads too)
    if let Ok(Some(loaded_text)) = env.root.read(LOADED_PATH)
        && offset_differs(uc::to_number(&loaded_text), off)
    {
        log(
            env,
            &format!(
                "the time zone's offset is now {off} s: setting the kernel's and reloading the firewall"
            ),
        )
        .await;
        drop(
            env.runner
                .run(
                    Cmd::new("/sbin/hwclock")
                        .args(["-u", "--systz"])
                        .timeout(Duration::from_secs(10)),
                )
                .await,
        );
        write_loaded(env, off);
        // ucode waited as long as it took: a reload cut short could leave
        // the firewall half done
        drop(
            env.runner
                .run(
                    Cmd::new("/sbin/fw4")
                        .args(["-q", "reload"])
                        .timeout(Duration::from_secs(300)),
                )
                .await,
        );
    }

    // A pause may arrive during the reload. Never write an old snapshot
    // over it when pruning an expiry.
    let st = {
        let guard = env.state_lock();
        let current = env.load_state(env.now());
        if current.changed && guard.is_ok() {
            let _ = env.save_state(&current);
        }
        current
    };
    let fw = Uci::new(env.root.clone()).load("firewall").ok().flatten();
    let rules = model::device_rules(fw.as_ref());

    let mut macs = BTreeSet::new();
    for r in &rules {
        for m in &r.macs {
            let _ = macs.insert(m.clone());
        }
    }
    for m in st.paused.keys() {
        let _ = macs.insert(m.clone());
    }
    for m in st.extra.keys() {
        let _ = macs.insert(m.clone());
    }

    let mut now_blocked = BTreeMap::new();
    let mut newly = Vec::new();
    for m in macs {
        let blk = model::is_blocked(&m, &rules, &st, now, off);
        let was = state.was_blocked.get(&m).copied().unwrap_or(false);
        if blk && !was {
            newly.push(m.clone());
        }
        let _ = now_blocked.insert(m, blk);
    }
    state.was_blocked = now_blocked;

    if !newly.is_empty() {
        let addrs = conntrack::addresses_of(&env.root, &newly);
        let n = conntrack::cut(&env.root, &addrs);
        log(
            env,
            &format!(
                "{} device(s) now off the internet: their open connections ended ({n} address(es))",
                newly.len()
            ),
        )
        .await;
    }

    note_totals(env, state, now, off).await;

    let l = model::local_day(now, off);
    let hour = l
        .midnight
        .saturating_add((l.sec / HOUR).saturating_add(1).saturating_mul(HOUR));
    let next = model::next_edge(&rules, &st, now, off).min(model::as_f64(hour));
    wait_for(next, env.now())
}

/// `+loaded != off` in ucode: NaN differs from everything.
#[allow(clippy::float_cmp, reason = "ucode compares the numbers exactly")]
fn offset_differs(loaded: Num, off: i64) -> bool {
    match loaded {
        Num::Int(i) => i != off,
        Num::Double(f) => f != model::as_f64(off),
        Num::UInt(_) | Num::NaN => true,
    }
}

/// `timer.set(max(200, (next - time()) * 1000 + 150))`: at least 200 ms,
/// the milliseconds cut to a whole number as uloop takes them.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "at least 200 and at most a day of milliseconds: next is at most the top of the hour"
)]
fn wait_for(next: f64, now: i64) -> Duration {
    let ms = (next - model::as_f64(now))
        .mul_add(1000.0, 150.0)
        .max(200.0);
    Duration::from_millis(ms as u64)
}

/// Long-running `device-control` service loop; wakes immediately on `SIGHUP`.
pub async fn run() {
    let env: Env<SystemRunner> = Env::system();
    env.mkdir(RUN_DIR);
    // no Device control include yet (nobody set up): fw4 loaded at boot,
    // at the offset now
    if !env.root.exists(LOADED_PATH) {
        write_loaded(&env, env.offset(env.now()));
    }
    let Ok(mut hup) = signal(SignalKind::hangup()) else {
        error!("failed to install SIGHUP handler");
        return;
    };
    let mut state = LoopState {
        was_blocked: BTreeMap::new(),
        today: env.read_json(TODAY_PATH),
    };
    loop {
        let wait = tick(&env, &mut state).await;
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            _ = hup.recv() => {}
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use std::sync::Arc;

    use milkflint_sys::nft::FakeNft;
    use milkflint_sys::{FakeClock, FakeRunner, Root};
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn offsets_and_waits_as_ucode() {
        assert!(!offset_differs(uc::to_number("3600\n"), 3600));
        assert!(offset_differs(uc::to_number("0"), 3600));
        assert!(offset_differs(uc::to_number("x"), 3600));
        assert!(offset_differs(uc::to_number("3600.5"), 3600));
        assert_eq!(wait_for(1000.0, 1000), Duration::from_millis(200));
        assert_eq!(wait_for(1010.5, 1000), Duration::from_millis(10_650));
    }

    #[tokio::test]
    async fn ntp_writes_the_clock_as_ucode() {
        let dir = tempdir().unwrap();
        let env = Env {
            root: Root::at(dir.path()),
            runner: Arc::new(FakeRunner::new()),
            clock: Arc::new(FakeClock::new(1_700_000_000)),
            nft: Arc::new(FakeNft::new()),
        };
        std::fs::create_dir_all(dir.path().join("var/run")).unwrap();
        let clock = || {
            std::fs::read_to_string(
                dir.path()
                    .join("var/run/milkflint/device-control-clock.json"),
            )
            .unwrap()
        };
        ntp(&env, "stratum", Some("2")).await;
        assert_eq!(
            clock(),
            "{ \"synced\": true, \"stratum\": 2, \"at\": 1700000000 }\n"
        );
        ntp(&env, "periodic", Some("abc")).await;
        assert_eq!(
            clock(),
            "{ \"synced\": false, \"stratum\": \"NaN\", \"at\": 1700000000 }\n"
        );
        ntp(&env, "unsync", None).await;
        assert_eq!(
            clock(),
            "{ \"synced\": false, \"stratum\": 16, \"at\": 1700000000 }\n"
        );
    }

    #[test]
    fn restore_fills_sets_via_direct_netlink() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("etc/milkflint")).unwrap();
        std::fs::create_dir_all(dir.path().join("var/run")).unwrap();
        std::fs::write(
            dir.path().join("etc/milkflint/device-control.json"),
            r#"{"paused":{"aa:bb:cc:dd:ee:01":0,"aa:bb:cc:dd:ee:02":1700003600},"extra":{"aa:bb:cc:dd:ee:03":1700001800}}"#,
        )
        .unwrap();
        let runner = FakeRunner::new();
        let nft = FakeNft::new();
        let env = Env {
            root: Root::at(dir.path()),
            runner: Arc::new(runner),
            clock: Arc::new(FakeClock::new(1_700_000_000)),
            nft: Arc::new(nft.clone()),
        };
        assert!(restore(&env));
        let seen = nft.seen();
        assert_eq!(seen.len(), 1);
        assert!(
            seen[0]
                .bytes
                .windows(6)
                .any(|w| w == [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01])
        );
        assert!(
            seen[0]
                .bytes
                .windows(8)
                .any(|w| w == 3_600_000_u64.to_be_bytes())
        );
        assert!(
            seen[0]
                .bytes
                .windows(8)
                .any(|w| w == 1_800_000_u64.to_be_bytes())
        );
        assert_eq!(env.runner.seen(), Vec::<Cmd>::new());
        let _script = nft.answer(Err(std::io::Error::from_raw_os_error(2)));
        assert!(!restore(&env));
    }
}
