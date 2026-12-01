//! The watcher's checks on a fixture root: its programs scripted, netifd
//! and procd pretended over ubus, its probe a stand-in, its clock frozen.

use std::sync::{Arc, Mutex};

use milkflint_sys::{Clock, FakeClock, FakeRunner, Output, Root};
use milkflint_ubus::testing::FakeUbusd;
use milkflint_ubus::{ArgType, Call, HandlerError, NO_ARGS, Object, Policy};

use super::*;

const T0: u64 = 1_800_000_000;

/// A probe that answers as told, and keeps what it was asked.
#[derive(Debug, Clone, Default)]
struct Probe {
    answers: bool,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Prober for Probe {
    fn probe(&self, server: &str, _id: u16) -> impl Future<Output = bool> + Send {
        self.asked.lock().unwrap().push(server.to_owned());
        std::future::ready(self.answers)
    }
}

const SIGNAL: &Policy = &[
    ("name", ArgType::String),
    ("instance", ArgType::String),
    ("signal", ArgType::Int32),
];

/// netifd (`wg_out` up, `br-lan`) and procd (the signals it got).
fn system(signals: Arc<Mutex<Vec<String>>>) -> Vec<Object> {
    vec![
        Object::new("network.interface.wg_out").method(
            "status",
            NO_ARGS,
            |_c: Call, (): ()| async move { Ok::<_, HandlerError>(json!({ "up": true })) },
        ),
        Object::new("network.interface").method("dump", NO_ARGS, |_c: Call, (): ()| async move {
            Ok::<_, HandlerError>(
                json!({ "interface": [ { "interface": "lan", "l3_device": "br-lan" } ] }),
            )
        }),
        Object::new("service").method("signal", SIGNAL, move |_c: Call, a: Value| {
            let s = Arc::clone(&signals);
            async move {
                s.lock().unwrap().push(ucjson::to_string(&a));
                Ok::<_, HandlerError>(json!({}))
            }
        }),
    ]
}

struct Bench {
    _dir: tempfile::TempDir,
    _fake: FakeUbusd,
    _sys: Bus,
    root: Root,
    clock: Arc<FakeClock>,
    signals: Arc<Mutex<Vec<String>>>,
    watcher: Watcher<FakeRunner, Probe>,
    probe: Probe,
}

fn write(root: &Root, path: &str, text: &str) {
    let p = root.path(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

async fn bench(runner: FakeRunner, kill: bool, answers: bool) -> Bench {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::at(dir.path());
    let kill = if kill {
        "config rule 'wg_out_kill'\n\toption action 'unreachable'\n"
    } else {
        ""
    };
    write(
        &root,
        "/etc/config/network",
        &format!("config interface 'wg_out'\n\toption proto 'wireguard'\n{kill}"),
    );
    write(
        &root,
        "/etc/config/firewall",
        "config zone\n\toption name 'lan'\n\tlist network 'lan'\nconfig rule 'wg_out_mark_lan'\n\toption src 'lan'\n",
    );
    std::fs::create_dir_all(root.path("/var/run")).unwrap();
    let fake = FakeUbusd::start().unwrap();
    let signals = Arc::new(Mutex::new(Vec::new()));
    let sys = Bus::start_at(fake.path(), system(Arc::clone(&signals)));
    sys.connected(Duration::from_secs(5)).await.unwrap();
    let bus = Bus::start_at(fake.path(), Vec::new());
    bus.connected(Duration::from_secs(5)).await.unwrap();
    let clock = Arc::new(FakeClock::new(T0));
    let same = Arc::clone(&clock);
    let dyn_clock: Arc<dyn Clock> = same;
    let env = Env {
        root: root.clone(),
        runner: Arc::new(runner),
        clock: dyn_clock,
    };
    let probe = Probe {
        answers,
        ..Probe::default()
    };
    Bench {
        _dir: dir,
        _fake: fake,
        _sys: sys,
        root,
        clock,
        signals,
        watcher: Watcher::new(env, bus, probe.clone()),
        probe,
    }
}

/// `wg show wg_out dump` with its handshake `age` seconds before T0 and
/// rx `rx`.
fn dump(age: u64, rx: u64) -> Output {
    Output::ok(format!(
        "cHJpdg==\tcHVi\t51820\toff\ncGVlcg==\t(none)\t203.0.113.5:51820\t0.0.0.0/0\t{}\t{rx}\t20000\t25\n",
        T0 - age
    ))
}

fn logged(r: &FakeRunner) -> Vec<String> {
    r.seen()
        .iter()
        .map(Cmd::display)
        .filter_map(|c| {
            c.strip_prefix("/usr/bin/logger -t milkflint-vpn ")
                .map(str::to_owned)
        })
        .collect()
}

fn failed() -> Output {
    Output::failed(1, "")
}

#[tokio::test]
async fn a_dead_server_goes_down_after_three_failed_probes() {
    let mut r =
        FakeRunner::new().answer("/usr/sbin/nft list table inet milkflint_vpn_down", failed());
    for _ in 0..6 {
        r = r.answer("/usr/bin/wg show wg_out dump", dump(300, 5000));
    }
    let r = r
        .answer(
            "/usr/sbin/nft -f /var/run/milkflint/vpn-down.nft",
            Output::ok(""),
        )
        .answer("/etc/init.d/milkflint-vpn reload", Output::ok(""))
        .answer("/usr/bin/logger", Output::ok(""));
    let mut b = bench(r.clone(), false, false).await;
    b.watcher.refresh();
    b.watcher.resume(b.watcher.env.now()).await;
    assert_eq!(
        b.root.read(STATE_FILE).unwrap().unwrap(),
        r#"{ "up": true, "since": 1800000000, "reason": null, "dns_ok": null }"#
    );
    for i in 0..3 {
        if i > 0 {
            b.clock.advance(Duration::from_secs(10));
        }
        b.watcher.check().await;
        assert_eq!(b.watcher.state().up, i < 2);
    }
    assert_eq!(
        b.probe.asked.lock().unwrap().as_slice(),
        ["1.1.1.1", "9.9.9.9", "1.1.1.1"]
    );
    assert_eq!(
        b.root.read(STATE_FILE).unwrap().unwrap(),
        r#"{ "up": false, "since": 1800000020, "reason": "no-answer", "dns_ok": null }"#
    );
    let table = b.root.read(TABLE_FILE).unwrap().unwrap();
    assert_eq!(table, model::down_ruleset(false, &[json!("br-lan")], 0));
    assert_eq!(
        logged(&r),
        [
            "the VPN tunnel is down (no-answer): its devices go out directly, with this router's DNS; the connections of 0 device addresses cut"
        ]
    );
    assert_eq!(
        b.signals.lock().unwrap().as_slice(),
        [r#"{ "name": "milkflint-adguardhome", "instance": "monitor", "signal": 1 }"#]
    );
    // the order: the table, the reload (the state file in between), the log
    let order: Vec<String> = r
        .seen()
        .iter()
        .map(Cmd::display)
        .filter(|c| !c.contains("wg show"))
        .collect();
    assert_eq!(
        order,
        [
            "/usr/sbin/nft list table inet milkflint_vpn_down",
            "/usr/sbin/nft -f /var/run/milkflint/vpn-down.nft",
            "/etc/init.d/milkflint-vpn reload",
            "/usr/bin/logger -t milkflint-vpn the VPN tunnel is down (no-answer): its devices go out directly, with this router's DNS; the connections of 0 device addresses cut",
        ]
    );
}

#[tokio::test]
async fn a_respawn_with_the_table_there_resumes_down_and_comes_back() {
    let mut r = FakeRunner::new()
        .answer(
            "/usr/sbin/nft list table inet milkflint_vpn_down",
            Output::ok(""),
        )
        .answer(
            "/usr/sbin/nft list chain inet milkflint_vpn_down dstnat",
            Output::ok(""),
        );
    // each check: a sample, then the probe's after-sample with rx grown
    for n in 0..6 {
        r = r.answer("/usr/bin/wg show wg_out dump", dump(10, 5000 + n * 100));
    }
    for _ in 0..3 {
        r = r
            .answer("/usr/sbin/nft -f", Output::ok(""))
            .answer("/usr/sbin/nft list table", Output::ok(""));
    }
    let r = r
        .answer("/etc/init.d/milkflint-vpn reload", failed())
        .answer("/etc/init.d/milkflint-vpn reload", Output::ok(""))
        .answer("/etc/init.d/milkflint-vpn reload", Output::ok(""))
        .answer(
            "/usr/sbin/nft delete table inet milkflint_vpn_down",
            Output::ok(""),
        )
        .answer("/usr/bin/logger", Output::ok(""))
        .answer("/usr/bin/logger", Output::ok(""))
        .answer("/usr/bin/logger", Output::ok(""))
        .answer("/usr/bin/logger", Output::ok(""))
        .answer("/usr/bin/logger", Output::ok(""));
    let mut b = bench(r.clone(), true, false).await;
    b.watcher.refresh();
    b.watcher.resume(b.watcher.env.now()).await;
    assert!(!b.watcher.state().up);
    for i in 0..3 {
        if i > 0 {
            b.clock.advance(Duration::from_secs(10));
        }
        b.watcher.check().await;
    }
    assert!(
        b.watcher.state().up,
        "up after three answered probes (rx grew in each window)"
    );
    assert_eq!(
        logged(&r),
        [
            "the VPN tunnel watcher started while the tunnel was down (since 1800000000): its devices' rules stay until it answers again",
            "couldn't reload milkflint-vpn for the DNS forwarder's mode; trying again every 10 s",
            "milkflint-vpn reloaded at last",
            "the VPN tunnel is up again after 20 s",
        ]
    );
    let displays: Vec<String> = r.seen().iter().map(Cmd::display).collect();
    assert!(
        displays
            .iter()
            .any(|c| c == "/usr/sbin/nft delete table inet milkflint_vpn_down")
    );
    // with the kill switch on all along, nothing is cut
    assert!(!displays.iter().any(|c| c.contains("connections of")));
}

#[tokio::test]
async fn use_vpns_dns_that_doesnt_answer_on_a_working_tunnel() {
    let mut r =
        FakeRunner::new().answer("/usr/sbin/nft list table inet milkflint_vpn_down", failed());
    for n in 0..2 {
        r = r.answer("/usr/bin/wg show wg_out dump", dump(10, 5000 + n * 100));
    }
    let r = r.answer("/usr/bin/logger", Output::ok(""));
    let mut b = bench(r.clone(), false, false).await;
    write(
        &b.root,
        "/etc/config/milkflint",
        "config vpn_client 'vpn_client'\n\toption use_vpn_dns '1'\n\toption dns '10.64.0.1'\n",
    );
    b.watcher.refresh();
    b.watcher.resume(b.watcher.env.now()).await;
    b.watcher.check().await;
    assert_eq!(b.probe.asked.lock().unwrap().as_slice(), ["10.64.0.1"]);
    assert!(b.watcher.state().up);
    assert_eq!(b.watcher.dns_ok(), Some(false));
    assert_eq!(
        logged(&r),
        ["the VPN's DNS (10.64.0.1) isn't answering, though the tunnel is up"]
    );
    assert!(
        b.root
            .read(STATE_FILE)
            .unwrap()
            .unwrap()
            .ends_with(r#""dns_ok": false }"#)
    );
}

#[tokio::test]
async fn a_probe_now() {
    let r = FakeRunner::new()
        .answer("/usr/bin/wg show wg_out dump", dump(10, 5000))
        .answer("/usr/bin/wg show wg_out dump", dump(10, 5100));
    let b = bench(r, false, false).await;
    let text = probe_once(
        &b.watcher.env,
        &b.watcher.bus,
        b.probe.clone(),
        Some("9.9.9.9".to_owned()),
    )
    .await;
    assert_eq!(
        text,
        "{ \"server\": \"9.9.9.9\", \"dns\": false, \"answered\": true, \"ms\": 0 }\n"
    );
    assert!(dns_addr("fd00::1").is_some() && dns_addr("1.1.1.1").is_some());
    assert!(
        dns_addr("garbage").is_none()
            && dns_addr("::ffff:1.2.3.4").is_some()
            && dns_addr("1.1.1.1.1").is_none()
    );
}
