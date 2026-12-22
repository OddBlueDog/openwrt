use milkflint_sys::{FakeRunner, Output, Root};
use milkflint_ubus::testing::FakeUbusd;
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
        Keeper::new(Env::new(self.root.clone(), runner))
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
    let env = Env::new(b.root.clone(), FakeRunner::new());
    tidy(&env, &b.bus).await;
    assert_eq!(batches(&env), 1);
    assert!(!b.root.exists(STATE_FILE));
}
