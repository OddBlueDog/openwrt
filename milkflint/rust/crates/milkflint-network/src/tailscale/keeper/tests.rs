use std::sync::{Arc, Mutex};

use milkflint_sys::{FakeClock, FakeRunner, Host, Output, Root};
use milkflint_ubus::testing::FakeUbusd;
use milkflint_ubus::{ArgType, Call, HandlerError, Object, Policy};
use serde_json::json;

use super::*;
use crate::tailscale::local::testing::FakeTailscaled;
use crate::tailscale::service::TAILSCALE;

const DHCP: &str = "config dnsmasq\n\tlist server '9.9.9.9'\n";
const FORWARDED: &str = "config dnsmasq\n\tlist server '9.9.9.9'\n\tlist server '/tail1234.ts.net/100.100.100.100'\n\
     \tlist rebind_domain '/tail1234.ts.net/'\n";

struct Bench {
    _dir: tempfile::TempDir,
    _ubusd: FakeUbusd,
    root: Root,
    bus: Bus,
    tailscaled: FakeTailscaled,
}

async fn bench(options: &str, dhcp: &str) -> Bench {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::at(dir.path());
    std::fs::create_dir_all(root.path("/etc/config")).unwrap();
    std::fs::write(
        root.path("/etc/config/milkflint"),
        format!("config tailscale 'tailscale'\n\toption enabled '1'\n{options}"),
    )
    .unwrap();
    std::fs::write(root.path("/etc/config/dhcp"), dhcp).unwrap();
    let ubusd = FakeUbusd::start().unwrap();
    let bus = Bus::start_at(ubusd.path(), Vec::new());
    bus.connected(Duration::from_secs(5)).await.unwrap();
    Bench {
        tailscaled: FakeTailscaled::listen(&root),
        _dir: dir,
        _ubusd: ubusd,
        root,
        bus,
    }
}

fn env(root: &Root, runner: FakeRunner) -> Env<FakeRunner> {
    Env::new(Host::new(root.clone(), runner, FakeClock::new(0)))
}

impl Bench {
    fn stands(&self, state: &str, id: &str, have_key: bool) {
        self.tailscaled.answer(
            "status",
            &json!({
                "BackendState": state, "HaveNodeKey": have_key, "Self": { "ID": id },
                "CurrentTailnet": { "Name": "t", "MagicDNSSuffix": "tail1234.ts.net", "MagicDNSEnabled": true }
            })
            .to_string(),
        );
    }

    fn keeper(&self, runner: FakeRunner) -> Keeper<FakeRunner> {
        Keeper::new(env(&self.root, runner))
    }
}

fn ran(k: &Keeper<FakeRunner>, prefix: &str) -> usize {
    k.env
        .runner
        .seen()
        .iter()
        .filter(|c| c.display().starts_with(prefix))
        .count()
}

/// What `uci batch` was given.
fn batches(env: &Env<FakeRunner>) -> usize {
    env.runner
        .seen()
        .iter()
        .filter(|c| c.display() == "/sbin/uci batch")
        .count()
}

#[tokio::test]
async fn told_once_when_signed_in_and_again_in_another_tailnet() {
    let b = bench("\toption ssh '1'\n", DHCP).await;
    let mut k = b.keeper(
        FakeRunner::new()
            .answer(TAILSCALE, Output::ok(""))
            .answer(TAILSCALE, Output::ok("")),
    );
    assert_eq!(k.turn(&b.bus).await, SOON, "tailscaled isn't up yet");

    b.stands("NeedsLogin", "", false);
    assert_eq!(k.turn(&b.bus).await, SOON);
    assert_eq!(ran(&k, TAILSCALE), 0, "nobody to tell yet");

    b.stands("Running", "nONE", true);
    assert_eq!(k.turn(&b.bus).await, IDLE);
    assert_eq!(k.turn(&b.bus).await, IDLE);
    assert_eq!(ran(&k, "/usr/sbin/tailscale set --hostname="), 1);
    let told = k.env.told().unwrap();
    assert_eq!(told.flags, k.settings.flags());
    assert_eq!(told.error, None);

    b.stands("Running", "nTWO", true);
    assert_eq!(k.turn(&b.bus).await, IDLE);
    assert_eq!(ran(&k, TAILSCALE), 2);

    // started again by a change to some other page's settings
    let mut k = b.keeper(FakeRunner::new());
    assert_eq!(k.turn(&b.bus).await, IDLE);
    assert_eq!(ran(&k, TAILSCALE), 0);
    // and by one to these
    std::fs::write(
        b.root.path("/etc/config/milkflint"),
        "config tailscale 'tailscale'\n\toption enabled '1'\n",
    )
    .unwrap();
    let mut k = b.keeper(FakeRunner::new().answer(TAILSCALE, Output::ok("")));
    assert_eq!(k.turn(&b.bus).await, IDLE);
    assert_eq!(ran(&k, TAILSCALE), 1);
}

#[tokio::test]
async fn told_nothing_until_its_connected() {
    let b = bench("", DHCP).await;
    let mut k = b.keeper(FakeRunner::new().answer(TAILSCALE, Output::ok("")));
    for state in ["Starting", "NeedsMachineAuth", "Stopped"] {
        b.stands(state, "nONE", true);
        assert_eq!(k.turn(&b.bus).await, SOON, "{state}");
        assert_eq!(ran(&k, TAILSCALE), 0, "{state}");
    }
    b.stands("Running", "nONE", true);
    assert_eq!(k.turn(&b.bus).await, IDLE);
    assert_eq!(ran(&k, TAILSCALE), 1);
}

#[tokio::test]
async fn a_refusal_is_kept_for_the_page_and_logged_once() {
    let b = bench("", DHCP).await;
    let mut k = b.keeper(
        FakeRunner::new()
            .answer(TAILSCALE, Output::failed(1, "no"))
            .answer(TAILSCALE, Output::failed(1, "no"))
            .answer(TAILSCALE, Output::ok("")),
    );
    b.stands("Running", "nONE", true);
    let wait = |k: &Keeper<FakeRunner>| {
        let left = k.again.unwrap() - Instant::now();
        // the test itself takes a moment
        left.as_secs_f64().round()
    };
    assert_eq!(k.turn(&b.bus).await, IDLE);
    assert_eq!(k.env.told().unwrap().error.as_deref(), Some("no"));
    assert_eq!(wait(&k), 60.0);
    assert_eq!(k.turn(&b.bus).await, IDLE);
    assert_eq!(ran(&k, TAILSCALE), 1, "not yet");

    k.again = Some(Instant::now());
    assert_eq!(k.turn(&b.bus).await, IDLE);
    assert_eq!(ran(&k, TAILSCALE), 2);
    assert_eq!(wait(&k), 120.0, "longer each time");
    assert_eq!(ran(&k, "/usr/bin/logger"), 1);

    k.again = Some(Instant::now());
    assert_eq!(k.turn(&b.bus).await, IDLE);
    assert_eq!(k.env.told().unwrap().error, None);
    assert_eq!(k.again, None);
}

#[tokio::test]
async fn names_forwarded_once_the_ending_is_known() {
    let b = bench("\toption names '1'\n", DHCP).await;
    let mut k = b.keeper(FakeRunner::new());
    for (state, have_key) in [("Starting", true), ("NeedsLogin", true)] {
        b.stands(state, "nONE", have_key);
        let _ = k.turn(&b.bus).await;
        assert_eq!(batches(&k.env), 0, "{state}: not yet");
    }
    b.stands("Running", "nONE", true);
    let _ = k.turn(&b.bus).await;
    assert_eq!(batches(&k.env), 1);

    // as uci has it now
    std::fs::write(b.root.path("/etc/config/dhcp"), FORWARDED).unwrap();
    let _ = k.turn(&b.bus).await;
    assert_eq!(batches(&k.env), 1, "in place already");
}

#[tokio::test]
async fn names_stay_through_a_restart_and_go_with_the_tailnet() {
    let b = bench("\toption names '1'\n", FORWARDED).await;
    let mut k = b.keeper(FakeRunner::new());
    for (state, have_key) in [("NoState", false), ("Starting", true), ("NeedsLogin", true)] {
        b.stands(state, "nONE", have_key);
        let _ = k.turn(&b.bus).await;
        assert_eq!(batches(&k.env), 0, "{state}");
    }
    b.stands("NeedsLogin", "", false);
    let _ = k.turn(&b.bus).await;
    assert_eq!(batches(&k.env), 1, "signed out");
}

#[tokio::test]
async fn names_off_takes_the_forward_away() {
    let b = bench("", FORWARDED).await;
    let mut k = b.keeper(FakeRunner::new());
    b.stands("Running", "nONE", true);
    let _ = k.turn(&b.bus).await;
    assert_eq!(batches(&k.env), 1);
}

#[tokio::test]
async fn tidied_when_its_turned_off() {
    let b = bench("\toption names '1'\n", FORWARDED).await;
    b.root
        .write_json(STATE_FILE, &json!({ "flags": [] }), 0o600)
        .unwrap();
    let env = env(&b.root, FakeRunner::new());
    tidy(&env, &b.bus).await;
    assert_eq!(batches(&env), 1);
    assert!(!b.root.exists(STATE_FILE));
}

#[tokio::test]
async fn every_service_hears_of_the_names_or_the_log_does() {
    const EVENT: &Policy = &[("type", ArgType::String), ("data", ArgType::Table)];
    let heard = Arc::new(Mutex::new(Vec::new()));
    let events = Arc::clone(&heard);
    let service = Object::new("service").method("event", EVENT, move |_: Call, v: Value| {
        events.lock().unwrap().push(v);
        async { Ok::<_, HandlerError>(json!({})) }
    });
    let (bus, _kept) = crate::tests::ubus(vec![service]).await;
    let b = bench("", FORWARDED).await;
    let saved = env(
        &b.root,
        FakeRunner::new().answer("/sbin/uci batch", Output::ok("")),
    );
    tidy(&saved, &bus).await;
    let changed = json!({ "type": "config.change", "data": { "package": "dhcp" } });
    assert_eq!(*heard.lock().unwrap(), [changed]);

    // not saved: nobody is told it was
    let full = FakeRunner::new().answer("/sbin/uci batch", Output::failed(1, "no space left"));
    let full = env(&b.root, full);
    tidy(&full, &bus).await;
    assert_eq!(heard.lock().unwrap().len(), 1);
    let log = crate::tests::ran(&full.runner).pop().unwrap();
    let wrong = "/usr/bin/logger -t milkflint-tailscale the tailnet's names couldn't be set up: ";
    assert!(log.starts_with(wrong), "{log}");
}

#[tokio::test]
async fn it_looks_again_until_its_stopped() {
    let b = bench("", DHCP).await;
    b.stands("Running", "nONE", true);
    let mut k = b.keeper(FakeRunner::new().answer(TAILSCALE, Output::ok("")));
    // stopped before the first look is over, which is finished all the same
    k.keep(&b.bus, async {}).await;
    assert_eq!(ran(&k, TAILSCALE), 1);
}

#[tokio::test(start_paused = true)]
async fn it_waits_for_tailscaled_between_its_looks() {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::at(dir.path());
    let bus = Bus::start_at(root.path("/ubus.sock"), Vec::new());
    let mut k = Keeper::new(env(&root, FakeRunner::new()));
    let start = Instant::now();
    k.keep(&bus, tokio::time::sleep(Duration::from_secs(10)))
        .await;
    assert_eq!(start.elapsed(), Duration::from_secs(10));
    assert_eq!(k.env.runner.seen().len(), 0);
}

#[test]
fn the_tools_without_tailscale() {
    if std::env::var_os("MILKFLINT_LINUX").is_none() {
        return;
    }
    let root = Root::system();
    let ran = crate::with_bus(async |bus| run(bus, async {}).await);
    assert!(ran.is_some());
    assert!(!root.exists(STATE_FILE));
    // what a keeper before told goes, whatever became of the rest
    root.mkdir_all("/var/run/milkflint");
    root.write_atomic(STATE_FILE, b"{}", 0o600).unwrap();
    assert_eq!(tidy_main(), 0);
    assert!(!root.exists(STATE_FILE));
}
