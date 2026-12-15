//! The watcher's checks on a fixture root: its programs scripted, netifd
//! and procd pretended over ubus, its probe a stand-in, its clock frozen.

use std::sync::{Arc, Mutex};

use milkflint_sys::{Clock, FakeClock, FakeRunner, Output, Root};
use milkflint_ubus::testing::FakeUbusd;
use milkflint_ubus::{ArgType, Call, HandlerError, NO_ARGS, Object, Policy};

use super::*;

const T0: u64 = 1_800_000_000;
/// `wg_out`'s state file.
const STATE: &str = "/var/run/milkflint/vpn-tunnel-wg_out.json";

/// A probe that answers as told, and keeps what it was asked.
#[derive(Debug, Clone, Default)]
struct Probe {
    answers: bool,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Prober for Probe {
    fn probe(&self, tun: &Tunnel, server: &str, _id: u16) -> impl Future<Output = bool> + Send {
        self.asked.lock().unwrap().push(if tun.name == IFACE {
            server.to_owned()
        } else {
            format!("{server}@{}", tun.name)
        });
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
        watcher: Watcher::new(env, bus, probe.clone(), Tunnel::legacy()),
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

/// The single tunnel's table, from before there were several: not there.
fn no_legacy() -> FakeRunner {
    FakeRunner::new().answer(LEGACY_LIST, failed())
}

/// The check for it (its name is a prefix of `wg_out`'s own table's, so it
/// comes first in a script).
const LEGACY_LIST: &str = "/usr/sbin/nft -t list table inet milkflint_vpn_down";

#[tokio::test]
async fn a_dead_server_goes_down_after_three_failed_probes() {
    let mut r = no_legacy().answer(
        "/usr/sbin/nft -t list table inet milkflint_vpn_down_wg_out",
        failed(),
    );
    for _ in 0..6 {
        r = r.answer("/usr/bin/wg show wg_out dump", dump(300, 5000));
    }
    let r = r
        .answer("/usr/sbin/nft -f -", Output::ok(""))
        .answer("/etc/init.d/milkflint-vpn reload", Output::ok(""))
        .answer("/usr/bin/logger", Output::ok(""));
    let mut b = bench(r.clone(), false, false).await;
    b.watcher.refresh();
    b.watcher.resume(b.watcher.env.now()).await;
    assert_eq!(
        b.root.read(STATE).unwrap().unwrap(),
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
        b.root.read(STATE).unwrap().unwrap(),
        r#"{ "up": false, "since": 1800000020, "reason": "no-answer", "dns_ok": null }"#
    );
    let table = b.root.read(table_file("wg_out")).unwrap().unwrap();
    assert_eq!(
        table,
        model::down_ruleset(&Tunnel::legacy(), false, &[json!("br-lan")], 0)
    );
    assert_eq!(
        logged(&r),
        [
            "the VPN tunnel wg_out is down (no-answer): its devices go out directly, with this router's DNS; the connections of 0 device addresses cut"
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
            LEGACY_LIST,
            "/usr/sbin/nft -t list table inet milkflint_vpn_down_wg_out",
            "/usr/sbin/nft -f -",
            "/etc/init.d/milkflint-vpn reload",
            "/usr/bin/logger -t milkflint-vpn the VPN tunnel wg_out is down (no-answer): its devices go out directly, with this router's DNS; the connections of 0 device addresses cut",
        ]
    );
}

#[tokio::test]
async fn a_respawn_with_the_table_there_resumes_down_and_comes_back() {
    let mut r = no_legacy()
        .answer(
            "/usr/sbin/nft -t list table inet milkflint_vpn_down_wg_out",
            Output::ok(""),
        )
        .answer(
            "/usr/sbin/nft list chain inet milkflint_vpn_down_wg_out dstnat",
            Output::ok(""),
        );
    // each check: a sample, then the probe's after-sample with rx grown
    for n in 0..6 {
        r = r.answer("/usr/bin/wg show wg_out dump", dump(10, 5000 + n * 100));
    }
    for _ in 0..3 {
        r = r
            .answer("/usr/sbin/nft -f", Output::ok(""))
            .answer("/usr/sbin/nft -t list table", Output::ok(""));
    }
    let r = r
        .answer("/etc/init.d/milkflint-vpn reload", failed())
        .answer("/etc/init.d/milkflint-vpn reload", Output::ok(""))
        .answer("/etc/init.d/milkflint-vpn reload", Output::ok(""))
        .answer(
            "/usr/sbin/nft destroy table inet milkflint_vpn_down_wg_out",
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
            "the VPN tunnel watcher started while wg_out was down (since 1800000000): its devices' rules stay until it answers again",
            "couldn't reload milkflint-vpn for the DNS forwarder's mode; trying again every 10 s",
            "milkflint-vpn reloaded at last",
            "the VPN tunnel wg_out is up again after 20 s",
        ]
    );
    let displays: Vec<String> = r.seen().iter().map(Cmd::display).collect();
    assert!(
        displays
            .iter()
            .any(|c| c == "/usr/sbin/nft destroy table inet milkflint_vpn_down_wg_out")
    );
    // with the kill switch on all along, nothing is cut
    assert!(!displays.iter().any(|c| c.contains("connections of")));
}

#[tokio::test]
async fn a_failed_cleanup_is_retried_after_the_forwarder_recovers() {
    let destroy = "/usr/sbin/nft destroy table inet milkflint_vpn_down_wg_out";
    let r = FakeRunner::new()
        .answer("/etc/init.d/milkflint-vpn reload", failed())
        .answer("/etc/init.d/milkflint-vpn reload", Output::ok(""))
        .answer(destroy, failed())
        .answer(destroy, Output::ok(""));
    let mut b = bench(r.clone(), true, true).await;
    let w = &mut b.watcher;
    let was = w.st.clone();
    w.st.up = true;
    let up = Side { up: true, ks: true };
    let steady = model::plan(up, up);
    let back = model::plan(
        Side {
            up: false,
            ks: true,
        },
        up,
    );
    for (a, count) in [(back, 0), (steady, 1), (steady, 2), (steady, 2)] {
        w.act(a, &was, None, None, w.env.now()).await;
        assert_eq!(
            r.seen().iter().filter(|c| c.display() == destroy).count(),
            count
        );
    }
}

#[tokio::test]
async fn use_vpns_dns_that_doesnt_answer_on_a_working_tunnel() {
    let mut r = no_legacy().answer(
        "/usr/sbin/nft -t list table inet milkflint_vpn_down_wg_out",
        failed(),
    );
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
        ["the VPN's DNS (10.64.0.1) isn't answering, though wg_out is up"]
    );
    assert!(
        b.root
            .read(STATE)
            .unwrap()
            .unwrap()
            .ends_with(r#""dns_ok": false }"#)
    );
}

#[tokio::test]
async fn wg_out_takes_over_the_single_tunnels_table() {
    // a router from before there were several: the old watcher left the
    // tunnel down with the kill switch on, its table loaded
    let mut r = FakeRunner::new()
        .answer(LEGACY_LIST, Output::ok(""))
        .answer(
            "/usr/sbin/nft -t list table inet milkflint_vpn_down_wg_out",
            failed(),
        )
        .answer(
            "/usr/sbin/nft list chain inet milkflint_vpn_down dstnat",
            Output::ok(""),
        );
    for _ in 0..2 {
        r = r.answer("/usr/bin/wg show wg_out dump", dump(300, 5000));
    }
    let r = r
        .answer("/usr/sbin/nft -f -", failed())
        .answer("/usr/bin/logger", Output::ok(""))
        .answer("/usr/bin/logger", Output::ok(""))
        .answer("/etc/init.d/milkflint-vpn reload", Output::ok(""));
    let mut b = bench(r.clone(), true, false).await;
    let old = r#"{ "up": false, "since": 1799999000, "reason": "no-answer", "dns_ok": null }"#;
    write(&b.root, LEGACY_STATE_FILE, old);
    b.watcher.refresh();
    b.watcher.resume(b.watcher.env.now()).await;
    assert!(!b.watcher.state().up, "down, as the old state file said");
    assert_eq!(b.root.read(STATE).unwrap().unwrap(), old);
    b.watcher.check().await;
    // its own table didn't load: the old one stays, failing closed
    let seen = |r: &FakeRunner| -> Vec<String> { r.seen().iter().map(Cmd::display).collect() };
    assert!(!seen(&r).iter().any(|c| c.contains("destroy table")));
    assert!(b.root.read(LEGACY_STATE_FILE).unwrap().is_some());
    // ... until it does: then the old one goes, and its state file
    let r2 = r
        .answer("/usr/bin/wg show wg_out dump", dump(310, 5000))
        .answer("/usr/bin/wg show wg_out dump", dump(310, 5000))
        .answer("/usr/sbin/nft -f -", Output::ok(""))
        .answer("/usr/bin/logger", Output::ok(""))
        .answer(
            "/usr/sbin/nft destroy table inet milkflint_vpn_down",
            Output::ok(""),
        );
    b.clock.advance(Duration::from_secs(10));
    b.watcher.check().await;
    assert!(!b.watcher.state().up);
    assert!(
        seen(&r2)
            .iter()
            .any(|c| c == "/usr/sbin/nft destroy table inet milkflint_vpn_down")
    );
    assert!(b.root.read(LEGACY_STATE_FILE).unwrap().is_none());
    let table = b.root.read(table_file("wg_out")).unwrap().unwrap();
    assert!(table.contains("table inet milkflint_vpn_down_wg_out {"));
    assert!(table.contains("redirect to :5455"));
}

#[tokio::test]
async fn an_openvpn_tunnels_watcher() {
    let r = FakeRunner::new()
        .answer(
            "/usr/sbin/nft -t list table inet milkflint_vpn_down_ovpn_out2",
            failed(),
        )
        .answer("/usr/sbin/nft -f -", Output::ok(""))
        .answer("/etc/init.d/milkflint-vpn reload", Output::ok(""))
        .answer("/usr/bin/logger", Output::ok(""));
    let mut b = bench(r.clone(), false, false).await;
    write(
        &b.root,
        "/etc/config/network",
        "config interface 'ovpn_out2'\n\toption proto 'none'\n\
         config rule 'ovpn_out2_via'\n\toption mark '0x20000000/0xf0000000'\n",
    );
    write(
        &b.root,
        "/etc/config/firewall",
        "config zone\n\toption name 'lan'\n\tlist network 'lan'\nconfig rule 'ovpn_out2_mark_lan'\n\toption src 'lan'\n",
    );
    write(
        &b.root,
        "/etc/config/openvpn",
        "config openvpn 'ovpn_out2'\n\toption enabled '1'\n",
    );
    let stats = |rx: u64, tx: u64| {
        write(
            &b.root,
            "/sys/class/net/ovpn_out2/statistics/rx_bytes",
            &format!("{rx}\n"),
        );
        write(
            &b.root,
            "/sys/class/net/ovpn_out2/statistics/tx_bytes",
            &format!("{tx}\n"),
        );
    };
    stats(5000, 20000);
    let tun = b.watcher.env.configs().tunnel("ovpn_out2").unwrap();
    assert_eq!((tun.kind, tun.slot), (Kind::OpenVpn, 2));
    b.watcher = Watcher::new(
        b.watcher.env.clone(),
        b.watcher.bus.clone(),
        b.probe.clone(),
        tun,
    );
    b.watcher.refresh();
    b.watcher.resume(b.watcher.env.now()).await;
    // its interface isn't up in netifd (the bench's netifd knows wg_out
    // only): three failed probes, through it
    for i in 0..3 {
        if i > 0 {
            b.clock.advance(Duration::from_secs(10));
        }
        b.watcher.check().await;
        assert_eq!(b.watcher.state().up, i < 2);
    }
    assert_eq!(b.watcher.state().reason, json!("interface"));
    assert_eq!(
        b.probe.asked.lock().unwrap().as_slice(),
        [
            "1.1.1.1@ovpn_out2",
            "9.9.9.9@ovpn_out2",
            "1.1.1.1@ovpn_out2"
        ]
    );
    let st = b
        .root
        .read("/var/run/milkflint/vpn-tunnel-ovpn_out2.json")
        .unwrap()
        .unwrap();
    assert!(st.contains(r#""up": false"#));
    let table = b.root.read(table_file("ovpn_out2")).unwrap().unwrap();
    assert!(table.contains("table inet milkflint_vpn_down_ovpn_out2 {"));
    assert!(table.contains("0x20000000"));
    assert!(!table.contains("0x10000000"));
    // wg_out's files aren't touched
    assert!(b.root.read(STATE).unwrap().is_none());
    assert_eq!(
        logged(&r),
        [
            "the VPN tunnel ovpn_out2 is down (interface): its devices go out directly, with this router's DNS; the connections of 0 device addresses cut"
        ]
    );
}

#[tokio::test]
async fn tidy_ignores_partial_table_names() {
    let r = FakeRunner::new().answer(
        "/usr/sbin/nft list tables",
        Output {
            timed_out: true,
            ..Output::ok("table inet milkflint_vpn_down_wg_out")
        },
    );
    let b = bench(r.clone(), false, false).await;
    let _done = tidy(&b.watcher.env, true).await;
    assert!(
        !r.seen()
            .iter()
            .any(|c| c.display().contains("delete table"))
    );
}

#[tokio::test]
async fn tidy_takes_away_what_isnt_watched() {
    let r = FakeRunner::new()
        .answer(
            "/usr/sbin/nft list tables",
            Output::ok(
                "table inet fw4\ntable inet milkflint_vpn_down\ntable inet milkflint_vpn_down_wg_out\n\
                 table inet milkflint_vpn_down_ovpn_out2\ntable inet milkflint_vpn_down_custom\ntable inet milkflint_vpn_dns\n",
            ),
        )
        .answer(
            "/usr/sbin/nft delete table inet milkflint_vpn_down_ovpn_out2",
            Output::ok(""),
        )
        // a removed OpenVPN tunnel's "no IPv6" route in slot 2's table;
        // the kernel's own unreachable routes aren't ours
        .answer(
            "/sbin/ip -6 route show table all type unreachable",
            Output::ok(
                "unreachable default dev lo table 2101 proto boot metric 1 pref medium
                 unreachable default dev lo table 254 metric 1 pref medium
                 unreachable fec0::/64 dev lo proto static metric 2147483647 pref medium
",
            ),
        )
        .answer(
            "/sbin/ip -6 route del unreachable default table 2101 metric 1",
            Output::ok(""),
        );
    let b = bench(r.clone(), false, false).await;
    for f in [
        "vpn-tunnel-wg_out.json",
        "vpn-tunnel-ovpn_out2.json",
        "vpn-down-ovpn_out2.nft",
        "vpn-tunnel.json",
        "vpn-direct.list",
    ] {
        write(&b.root, &format!("/var/run/milkflint/{f}"), "x");
    }
    // wg_out is watched (on, with devices): its own and the single
    // tunnel's stay, for its watcher to take over
    let done = tidy(&b.watcher.env, false).await;
    assert_eq!(
        done,
        Tidied {
            tables: vec!["milkflint_vpn_down_ovpn_out2".into()],
            files: vec![
                "vpn-down-ovpn_out2.nft".into(),
                "vpn-tunnel-ovpn_out2.json".into()
            ],
            routes: vec![2101],
        }
    );
    // all: everything of the watchers' goes, nothing else
    let r = FakeRunner::new()
        .answer(
            "/usr/sbin/nft list tables",
            Output::ok("table inet milkflint_vpn_down\ntable inet milkflint_vpn_down_wg_out\ntable inet milkflint_vpn_dns\n"),
        )
        .answer("/usr/sbin/nft delete table inet milkflint_vpn_down", Output::ok(""))
        .answer("/usr/sbin/nft delete table inet milkflint_vpn_down_wg_out", Output::ok(""));
    let env = Env {
        runner: Arc::new(r),
        ..b.watcher.env.clone()
    };
    let done = tidy(&env, true).await;
    assert_eq!(
        done,
        Tidied {
            tables: vec![
                "milkflint_vpn_down".into(),
                "milkflint_vpn_down_wg_out".into()
            ],
            files: vec!["vpn-tunnel-wg_out.json".into(), "vpn-tunnel.json".into()],
            routes: vec![],
        }
    );
    assert!(
        b.root
            .read("/var/run/milkflint/vpn-direct.list")
            .unwrap()
            .is_some()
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
        Tunnel::legacy(),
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
