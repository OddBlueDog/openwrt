//! The watcher's checks on a fixture root: its programs scripted, netifd
//! and procd pretended over ubus, its probe a stand-in, its clock frozen.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use milkflint_sys::{Clock, FakeClock, FakeRunner, Host, Output, Root};
use milkflint_ubus::testing::FakeUbusd;
use milkflint_ubus::{ArgType, Call, HandlerError, NO_ARGS, Object, Policy};

use super::*;
use crate::tests::Answers;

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

/// netifd (`wg_out`, up unless a test says otherwise, `br-lan`) and procd
/// (the signals it got).
fn system(signals: Arc<Mutex<Vec<String>>>, connected: Arc<AtomicBool>) -> Vec<Object> {
    vec![
        Object::new("network.interface.wg_out").method(
            "status",
            NO_ARGS,
            move |_c: Call, (): ()| {
                let up = connected.load(Ordering::Relaxed);
                async move { Ok::<_, HandlerError>(json!({ "up": up })) }
            },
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

struct Bench<R: Runner = FakeRunner> {
    _dir: tempfile::TempDir,
    /// Kept: ubus stands while they do.
    ubus: (FakeUbusd, Bus),
    root: Root,
    clock: Arc<FakeClock>,
    signals: Arc<Mutex<Vec<String>>>,
    /// Whether netifd has `wg_out` up.
    connected: Arc<AtomicBool>,
    watcher: Watcher<R, Probe>,
    probe: Probe,
}

fn write(root: &Root, path: &str, text: &str) {
    let p = root.path(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

async fn bench<R: Runner>(runner: R, kill: bool, answers: bool) -> Bench<R> {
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
    let connected = Arc::new(AtomicBool::new(true));
    let objects = system(Arc::clone(&signals), Arc::clone(&connected));
    let sys = Bus::start_at(fake.path(), objects);
    sys.connected(Duration::from_secs(5)).await.unwrap();
    let bus = Bus::start_at(fake.path(), Vec::new());
    bus.connected(Duration::from_secs(5)).await.unwrap();
    let clock = Arc::new(FakeClock::new(T0));
    let same = Arc::clone(&clock);
    let dyn_clock: Arc<dyn Clock> = same;
    let env = Env(Host {
        root: root.clone(),
        runner: Arc::new(runner),
        clock: dyn_clock,
    });
    let probe = Probe {
        answers,
        ..Probe::default()
    };
    Bench {
        _dir: dir,
        ubus: (fake, sys),
        root,
        clock,
        signals,
        connected,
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
async fn without_the_kill_switch_a_failed_reload_keeps_no_device_out_of_the_tunnel() {
    let destroy = "/usr/sbin/nft destroy table inet milkflint_vpn_down_wg_out";
    let reload = "/etc/init.d/milkflint-vpn reload";
    let r = FakeRunner::new()
        .answer(reload, failed())
        .answer(reload, Output::ok(""))
        .answer(destroy, Output::ok(""));
    let mut b = bench(r.clone(), false, true).await;
    let w = &mut b.watcher;
    let was = w.st.clone();
    w.st.up = true;
    let side = |up| Side { up, ks: false };
    for (was_up, reloads) in [(false, 1), (true, 2), (true, 2)] {
        let a = model::plan(side(was_up), side(true));
        w.act(a, &was, None, None, w.env.now()).await;
        let count = |line: &str| r.seen().iter().filter(|c| c.display() == line).count();
        assert_eq!((count(destroy), count(reload)), (1, reloads));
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
            failed(),
        )
        .answer("/usr/bin/wg show wg_out dump", dump(320, 5000))
        .answer("/usr/bin/wg show wg_out dump", dump(320, 5000))
        .answer(
            "/usr/sbin/nft -t list table inet milkflint_vpn_down_wg_out",
            Output::ok(""),
        )
        .answer(
            "/usr/sbin/nft destroy table inet milkflint_vpn_down",
            Output::ok(""),
        );
    b.look().await;
    // one that won't go keeps its state file, and is tried again
    assert!(b.root.read(LEGACY_STATE_FILE).unwrap().is_some());
    b.look().await;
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
async fn tidy_leaves_the_route_of_an_openvpn_tunnel_thats_on() {
    let shown = Output::ok(
        "unreachable default dev lo table 2100 metric 1 pref medium\n\
         unreachable default dev lo table 2102 metric 1 pref medium\n",
    );
    let r = FakeRunner::new()
        .answer("/sbin/ip -6 route show table all type unreachable", shown)
        .answer("/sbin/ip -6 route del", failed());
    let (b, _signals) = openvpn_bench(r.clone(), true).await;
    // the other's couldn't be taken out, and isn't said to be
    assert_eq!(tidy(&b.watcher.env, false).await, Tidied::default());
    assert_eq!(
        ran(&r).last().map(String::as_str),
        Some("/sbin/ip -6 route del unreachable default table 2102 metric 1")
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
    let env = Env(Host {
        runner: Arc::new(r),
        ..b.watcher.env.0.clone()
    });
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
    // with no server given or set, the first public one
    let (env, bus) = (&b.watcher.env, &b.watcher.bus);
    let text = probe_once(env, bus, b.probe.clone(), Tunnel::legacy(), None).await;
    assert!(text.contains(r#""server": "1.1.1.1""#), "{text}");
    assert!(address("fd00::1", 53).is_some() && address("1.1.1.1", 53).is_some());
    assert!(
        address("garbage", 53).is_none()
            && address("::ffff:1.2.3.4", 53).is_some()
            && address("1.1.1.1.1", 53).is_none()
    );
}

// ---- helping a tunnel back (recover.rs) ----------------------------------------

/// A server's key (32 bytes in base64), and another's.
const KEY: &str = "SGVsbG8gd29ybGQgdGhpcyBpcyAzMiBieXRlcyBrZXk=";
const OTHER: &str = "QW5vdGhlciBvbmUgb2YgdGhlIHNhbWUgbGVuZ3RoISE=";

/// `wg_out`'s `show dump` with one peer, `KEY` at `endpoint`: `WireGuard`'s,
/// or `AmneziaWG`'s with its 25 more fields.
fn at_endpoint(endpoint: &str, awg: bool) -> Output {
    let more = if awg { "0\t".repeat(25) } else { String::new() };
    Output::ok(format!(
        "cHJpdg==\tcHVi\t51820\t{more}off\n{KEY}\t(none)\t{endpoint}\t0.0.0.0/0\t1\t5000\t20000\t25\n"
    ))
}

/// `wg_out` with a server by name, of `proto`, and a peer that isn't on the
/// interface.
fn named_server<R: Runner>(b: &mut Bench<R>, proto: &str, host: &str) {
    write(
        &b.root,
        "/etc/config/network",
        &format!(
            "config interface 'wg_out'\n\toption proto '{proto}'\n\
             config wireguard_wg_out 'peer'\n\toption public_key '{KEY}'\n\
             \toption endpoint_host '{host}'\n\toption endpoint_port '443'\n\
             config wireguard_wg_out 'gone'\n\toption public_key '{OTHER}'\n\
             \toption endpoint_host 'gone.example.net'\n"
        ),
    );
    b.watcher.refresh();
}

/// The commands seen, but for the log's.
fn ran(r: &FakeRunner) -> Vec<String> {
    r.seen()
        .iter()
        .map(Cmd::display)
        .filter(|c| !c.starts_with("/usr/bin/logger"))
        .collect()
}

#[tokio::test]
async fn a_server_that_moved_is_looked_up_again_once_a_minute() {
    for (proto, tool) in [("wireguard", "/usr/bin/wg"), ("amneziawg", "/usr/bin/awg")] {
        let awg = proto == "amneziawg";
        let show = format!("{tool} show wg_out dump");
        let set = format!("{tool} set wg_out peer {KEY} endpoint home.example.net:443");
        let r = FakeRunner::new()
            .answer(&show, at_endpoint("203.0.113.5:443", awg))
            .answer(&set, Output::ok(""))
            .answer(&show, at_endpoint("198.51.100.7:443", awg))
            .answer("/usr/bin/logger", Output::ok(""))
            // a minute later: the lookup fails (no internet), and nothing changed
            .answer(&show, at_endpoint("198.51.100.7:443", awg))
            .answer(&set, failed())
            .answer(&show, at_endpoint("198.51.100.7:443", awg));
        let mut b = bench(r.clone(), true, false).await;
        named_server(&mut b, proto, "home.example.net");
        let now = b.watcher.env.now();
        b.watcher.help_back(now).await;
        // the peer the interface doesn't have isn't added to it
        assert_eq!(ran(&r), [show.as_str(), set.as_str(), show.as_str()]);
        // one lookup, not the minutes the tool would try for
        assert!(
            format!("{:?}", r.seen()).contains(r#"("WG_ENDPOINT_RESOLUTION_RETRIES", "0")"#),
            "{:?}",
            r.seen()
        );
        let moved =
            "the VPN tunnel wg_out is still down and its server has a new address: trying that one";
        assert_eq!(logged(&r), [moved]);
        b.watcher.help_back(now + 59).await;
        assert_eq!(ran(&r).len(), 3, "not again within the minute");
        b.watcher.help_back(now + 60).await;
        assert_eq!(ran(&r).len(), 6);
        assert_eq!(logged(&r), [moved], "nothing said when nothing changed");
    }
}

#[tokio::test]
async fn an_ipv6_server_gets_its_brackets_and_a_missing_interface_is_left_alone() {
    let show = "/usr/bin/wg show wg_out dump";
    let r = FakeRunner::new()
        .answer(show, at_endpoint("[2001:db8::5]:443", false))
        .answer("/usr/bin/wg set", Output::ok(""))
        .answer(show, at_endpoint("[2001:db8::5]:443", false))
        .answer(show, failed());
    let mut b = bench(r.clone(), true, false).await;
    named_server(&mut b, "wireguard", "2001:db8::5");
    let now = b.watcher.env.now();
    b.watcher.help_back(now).await;
    let set = format!("/usr/bin/wg set wg_out peer {KEY} endpoint [2001:db8::5]:443");
    assert_eq!(ran(&r), [show, set.as_str(), show]);
    // nor one whose server has no name
    named_server(&mut b, "wireguard", " ");
    b.watcher.help_back(now + 59).await;
    // netifd has the interface down: no peer to set, and it isn't started
    b.watcher.help_back(now + 60).await;
    assert_eq!(ran(&r).len(), 4);
    assert_eq!(logged(&r).len(), 0);
}

#[tokio::test]
async fn a_tunnel_is_only_helped_while_it_is_down_and_silent() {
    // its server answers again: three answered probes bring it up, no help
    let show = "/usr/bin/wg show wg_out dump";
    let list = "/usr/sbin/nft -t list table inet milkflint_vpn_down_wg_out";
    let mut r = no_legacy()
        .answer(list, Output::ok(""))
        .answer(
            "/usr/sbin/nft list chain inet milkflint_vpn_down_wg_out dstnat",
            Output::ok(""),
        )
        .answer("/usr/sbin/nft -f -", Output::ok(""));
    for n in 0..2 {
        r = r
            .answer(show, dump(10, 5000 + n * 100))
            .answer(list, Output::ok(""));
    }
    let r = r.answer(show, dump(10, 5100));
    let mut b = bench(r.clone(), true, false).await;
    named_server(&mut b, "wireguard", "home.example.net");
    b.watcher.resume(b.watcher.env.now()).await;
    assert!(!b.watcher.state().up);
    b.watcher.check().await;
    assert!(!ran(&r).iter().any(|c| c.contains(" set wg_out ")));
}

/// `logread -t`'s lines of `ovpn_out`'s, each at its time.
fn ovpn_log(lines: &[(i64, &str)]) -> Output {
    let line = |(at, msg): &(i64, &str)| {
        format!("Tue Dec 29 09:00:00 2026 [{at}.000] daemon.notice openvpn(ovpn_out)[7]: {msg}")
    };
    Output::ok(lines.iter().map(line).collect::<Vec<_>>().join("\n"))
}

/// A watcher of `ovpn_out`, which procd says is running or not; every
/// other call to netifd or procd fails, so nothing else can be asked.
async fn openvpn_bench(r: FakeRunner, running: bool) -> (Bench, Arc<Mutex<Vec<String>>>) {
    let mut b = bench(r, true, false).await;
    write(
        &b.root,
        "/etc/config/network",
        "config interface 'ovpn_out'\n\toption proto 'none'\n\
         config rule 'ovpn_out_via'\n\toption mark '0x10000000/0xf0000000'\n",
    );
    write(
        &b.root,
        "/etc/config/openvpn",
        "config openvpn 'ovpn_out'\n\toption enabled '1'\n",
    );
    let fake = FakeUbusd::start().unwrap();
    let signals = Arc::new(Mutex::new(Vec::new()));
    let got = Arc::clone(&signals);
    let sys = Bus::start_at(
        fake.path(),
        vec![
            Object::new("service")
                .method("signal", SIGNAL, move |_c: Call, a: Value| {
                    got.lock().unwrap().push(ucjson::to_string(&a));
                    async { Ok::<_, HandlerError>(json!({})) }
                })
                .method(
                    "list",
                    &[("name", ArgType::String)],
                    move |_c: Call, _a: Value| async move {
                        Ok::<_, HandlerError>(json!({
                            "openvpn": { "instances": { "ovpn_out": { "running": running } } }
                        }))
                    },
                ),
        ],
    );
    sys.connected(Duration::from_secs(5)).await.unwrap();
    let bus = Bus::start_at(fake.path(), Vec::new());
    bus.connected(Duration::from_secs(5)).await.unwrap();
    let env = b.watcher.env.clone();
    let tun = env.configs().tunnel("ovpn_out").unwrap();
    b.watcher = Watcher::new(env, bus, Probe::default(), tun);
    b.watcher.refresh();
    b.ubus = (fake, sys);
    (b, signals)
}

/// What procd is asked for a signal to `ovpn_out`.
fn signal_text(n: i32) -> String {
    format!(r#"{{ "name": "openvpn", "instance": "ovpn_out", "signal": {n} }}"#)
}

const LOGS: &str = "/sbin/logread -t -e openvpn";

#[tokio::test]
async fn openvpn_that_thinks_its_connected_connects_again_less_often_each_time() {
    let up = "Initialization Sequence Completed";
    let mut r = FakeRunner::new();
    for _ in 0..6 {
        r = r
            .answer(LOGS, ovpn_log(&[(1_799_990_000, up)]))
            .answer("/usr/bin/logger", Output::ok(""));
    }
    let (mut b, signals) = openvpn_bench(r.clone(), true).await;
    let now = b.watcher.env.now();
    let mut at = Vec::new();
    for m in 0..6 {
        let before = signals.lock().unwrap().len();
        b.watcher.help_back(now + m * 60).await;
        if signals.lock().unwrap().len() > before {
            at.push(m);
        }
    }
    // at once, then 2 minutes later, then 4 (the 7th minute)
    assert_eq!(at, [0, 2]);
    assert_eq!(signals.lock().unwrap()[0], signal_text(10));
    assert_eq!(
        logged(&r)[0],
        "nothing comes back through the VPN tunnel ovpn_out, though OpenVPN has it connected: connecting again"
    );
}

#[tokio::test]
async fn an_openvpn_procd_cannot_signal_is_told_at_the_next_look() {
    let up = ovpn_log(&[(1_799_990_000, "Initialization Sequence Completed")]);
    let r = FakeRunner::new()
        .answer(LOGS, up.clone())
        .answer(LOGS, up)
        .answer("/usr/bin/logger", Output::ok(""));
    let (mut b, signals) = openvpn_bench(r.clone(), true).await;
    let works = b.watcher.bus.clone();
    let running = json!({ "openvpn": { "instances": { "ovpn_out": { "running": true } } } });
    let list = &[("name", ArgType::String)];
    let procd = crate::tests::says(Object::new("service"), "list", list, running);
    let (deaf, _kept) = crate::tests::ubus(vec![procd]).await;
    b.watcher.bus = deaf;
    let now = b.watcher.env.now();
    b.watcher.help_back(now).await;
    assert_eq!(logged(&r).len(), 0, "nothing said that wasn't done");
    b.watcher.bus = works;
    b.watcher.help_back(now + 60).await;
    assert_eq!(*signals.lock().unwrap(), [signal_text(10)]);
}

#[tokio::test]
async fn openvpn_connected_too_long_ago_for_the_log_goes_by_its_state_file() {
    for (up, want) in [(true, 1), (false, 0)] {
        let r = FakeRunner::new()
            .answer(LOGS, Output::ok(""))
            .answer("/usr/bin/logger", Output::ok(""));
        let (mut b, signals) = openvpn_bench(r, true).await;
        write(
            &b.root,
            "/var/run/milkflint/ovpn-ovpn_out.json",
            &format!(r#"{{ "up": {up}, "since": 100 }}"#),
        );
        b.watcher.refresh();
        let now = b.watcher.env.now();
        b.watcher.help_back(now).await;
        assert_eq!(signals.lock().unwrap().len(), want, "up: {up}");
    }
}

#[tokio::test]
async fn openvpn_still_trying_is_left_to_it_until_its_waits_get_long() {
    let drop_line = "SIGUSR1[soft,tls-error] received, process restarting";
    let now = i64::try_from(T0).unwrap();
    for (log, want) in [
        // it noticed the drop, and tries
        (vec![(now - 30, drop_line)], None),
        (
            vec![
                (now - 30, drop_line),
                (now - 30, "Restart pause, 1 second(s)"),
            ],
            None,
        ),
        (
            vec![
                (now - 30, drop_line),
                (now - 30, "Restart pause, 32 second(s)"),
            ],
            None,
        ),
        // connected this moment: the next probes will tell
        (vec![(now - 5, "Initialization Sequence Completed")], None),
        // a long outage: ended (15, SIGTERM) for procd to start it afresh.
        // It ignores SIGHUP and SIGUSR1 while it waits
        (
            vec![
                (now - 30, drop_line),
                (now - 30, "Restart pause, 64 second(s)"),
            ],
            Some(15),
        ),
        // that wait is over, and it's trying
        (
            vec![
                (now - 90, "Restart pause, 64 second(s)"),
                (now - 26, "UDPv4 link remote: [AF_INET]203.0.113.9:1194"),
            ],
            None,
        ),
    ] {
        let r = FakeRunner::new()
            .answer(LOGS, ovpn_log(&log))
            .answer("/usr/bin/logger", Output::ok(""));
        let (mut b, signals) = openvpn_bench(r, true).await;
        b.watcher.help_back(now).await;
        let got = signals.lock().unwrap().clone();
        assert_eq!(
            got,
            want.map(signal_text).into_iter().collect::<Vec<_>>(),
            "{log:?}"
        );
    }
}

#[tokio::test]
async fn an_openvpn_that_ended_or_is_turned_off_is_left_to_procd() {
    let r = FakeRunner::new();
    let (mut b, signals) = openvpn_bench(r.clone(), false).await;
    let now = b.watcher.env.now();
    b.watcher.help_back(now).await;
    write(
        &b.root,
        "/etc/config/openvpn",
        "config openvpn 'ovpn_out'\n\toption enabled '0'\n",
    );
    b.watcher.refresh();
    b.watcher.help_back(now + 60).await;
    assert_eq!(signals.lock().unwrap().len(), 0);
    assert_eq!(ran(&r).len(), 0);
}

/// The router's programs, and what they'd show and change.
#[derive(Debug, Default)]
struct World {
    /// `wg_out`'s down table, as loaded.
    table: Option<String>,
    /// Bytes its peer sent, and when it last shook hands.
    rx: u64,
    shook: u64,
    /// The start of a command that fails.
    fails: Option<&'static str>,
    ran: Vec<String>,
}

impl World {
    fn answer(&mut self, cmd: &Cmd) -> Output {
        let line = cmd.display();
        self.ran.push(line.clone());
        if self.fails.is_some_and(|f| line.starts_with(f)) {
            return failed();
        }
        let own = "table inet milkflint_vpn_down_wg_out";
        let there = |yes: bool| if yes { Output::ok("") } else { failed() };
        match line.as_str() {
            "/usr/bin/wg show wg_out dump" => Output::ok(format!(
                "cHJpdg==\tcHVi\t51820\toff\n{KEY}\t(none)\t203.0.113.5:443\t0.0.0.0/0\t{}\t{}\t20000\t25\n",
                self.shook, self.rx
            )),
            "/usr/sbin/nft -f -" => {
                self.table = Some(cmd.stdin_text());
                Output::ok("")
            }
            "/usr/sbin/nft list chain inet milkflint_vpn_down_wg_out dstnat" => there(
                self.table
                    .as_ref()
                    .is_some_and(|t| t.contains("chain dstnat")),
            ),
            _ if line.ends_with(own) && line.contains(" list ") => there(self.table.is_some()),
            _ if line.ends_with(own) => {
                self.table = None;
                Output::ok("")
            }
            _ if line.starts_with("/usr/sbin/nft") => failed(),
            _ => Output::ok(""),
        }
    }
}

type Shared = Arc<Mutex<World>>;

/// A watcher of `wg_out` with the kill switch on, which has it down.
async fn down() -> (Bench<Answers>, Shared) {
    let world = Arc::new(Mutex::new(World {
        shook: T0 - 300,
        ..World::default()
    }));
    let asked = Arc::clone(&world);
    let programs = Answers::new(move |cmd| Some(asked.lock().unwrap().answer(cmd)));
    let mut b = bench(programs, true, false).await;
    b.watcher.refresh();
    b.watcher.resume(b.watcher.env.now()).await;
    for _ in 0..3 {
        b.look().await;
    }
    assert!(!b.watcher.state().up);
    assert!(world.lock().unwrap().held());
    (b, world)
}

impl World {
    /// The table that keeps the devices off the internet is loaded.
    fn held(&self) -> bool {
        let table = self.table.as_deref().unwrap_or_default();
        table.contains("chain dstnat")
    }

    /// The log's lines since last asked.
    fn logged(&mut self) -> Vec<String> {
        std::mem::take(&mut self.ran)
            .iter()
            .filter_map(|c| c.strip_prefix("/usr/bin/logger -t milkflint-vpn "))
            .map(str::to_owned)
            .collect()
    }
}

impl<R: Runner> Bench<R> {
    /// The next check, ten seconds after the last.
    async fn look(&mut self) {
        self.clock.advance(Duration::from_secs(10));
        self.watcher.check().await;
    }
}

#[tokio::test]
async fn settings_that_cannot_be_read_change_nothing() {
    let (mut b, world) = down().await;
    let read = |f: &str| b.root.read(f).unwrap().unwrap();
    let (network, firewall) = (read("/etc/config/network"), read("/etc/config/firewall"));
    let _ = world.lock().unwrap().logged();
    for (file, good) in [("network", &network), ("firewall", &firewall)] {
        let file = format!("/etc/config/{file}");
        write(&b.root, &file, &format!("{good}config interface 'half\n"));
        b.look().await;
        assert!(world.lock().unwrap().held(), "{file} with a mistake in it");
        b.root.remove(&file);
        b.look().await;
        assert!(world.lock().unwrap().held(), "{file} on its way");
        write(&b.root, &file, good);
        b.look().await;
        assert_eq!(world.lock().unwrap().logged(), Vec::<String>::new());
    }
    // what they say once they can be read is followed
    let without = network.split("config rule").next().unwrap();
    write(&b.root, "/etc/config/network", without);
    b.look().await;
    assert!(!world.lock().unwrap().held());
    write(&b.root, "/etc/config/network", &network);
    b.look().await;
    assert!(world.lock().unwrap().held());
    assert_eq!(
        world.lock().unwrap().logged(),
        [
            "the kill switch was turned off while the VPN tunnel wg_out is down: its devices go out directly; the connections of 0 device addresses cut",
            "the kill switch was turned on while the VPN tunnel wg_out is down: its devices are held off the internet; the connections of 0 device addresses cut",
        ]
    );
}

#[tokio::test]
async fn a_tunnels_dns_and_direct_sites_stand_while_their_config_cannot_be_read() {
    let (mut b, world) = down().await;
    let dns = "config vpn_client 'vpn_client'\n\toption use_vpn_dns '1'\n\tlist dns '10.0.0.1'\n";
    let sites = "config ipset 'wg_out_direct'\n\tlist name 'wg_out_direct4'\n\tlist domain 'shop.example.com'\n";
    write(&b.root, "/etc/config/milkflint", dns);
    write(&b.root, "/etc/config/dhcp", sites);
    write(&b.root, "/etc/config/openvpn", "");
    b.look().await;
    let servers = Some(vec!["10.0.0.1".to_owned()]);
    assert_eq!(b.watcher.servers, servers);
    let table = world.lock().unwrap().table.clone();
    assert!(table.as_ref().unwrap().contains("the 1 direct site"));
    for config in CONFIGS {
        let file = format!("/etc/config/{config}");
        let good = b.root.read(&file).unwrap().unwrap();
        write(&b.root, &file, &format!("{good}config interface 'half\n"));
        b.watcher.dns_ok = Some(true);
        for _ in 0..2 {
            b.look().await;
            let what = format!("{config} with a mistake in it");
            assert_eq!(b.watcher.servers, servers, "{what}");
            assert_eq!(b.watcher.dns_ok(), Some(true), "{what}");
            assert_eq!(world.lock().unwrap().table, table, "{what}");
        }
        write(&b.root, &file, &good);
        b.look().await;
        assert_eq!(b.watcher.servers, servers, "{config} without it");
    }
    // one that can't be read holds up none of the others
    write(&b.root, "/etc/config/openvpn", "config openvpn 'half\n");
    write(&b.root, "/etc/config/dhcp", "");
    b.look().await;
    assert_ne!(world.lock().unwrap().table, table);
    // a router without a file has nothing set in it
    b.root.remove("/etc/config/milkflint");
    b.look().await;
    assert_eq!(b.watcher.servers, None);
}

#[tokio::test]
async fn an_openvpn_tunnel_stays_on_while_its_config_cannot_be_read() {
    let (mut b, _signals) = openvpn_bench(FakeRunner::new(), true).await;
    write(
        &b.root,
        "/etc/config/firewall",
        "config zone\n\toption name 'lan'\n\tlist network 'lan'\nconfig rule 'ovpn_out_mark_lan'\n\toption src 'lan'\n",
    );
    write(
        &b.root,
        "/etc/config/milkflint",
        "config vpn_client 'ovpn_out'\n\toption use_vpn_dns '1'\n",
    );
    let pushed = r#"{"up":true,"dns":["10.8.0.1"]}"#;
    write(&b.root, &vpn::runtime_file("ovpn_out"), pushed);
    b.watcher.refresh();
    let servers = Some(vec!["10.8.0.1".to_owned()]);
    assert_eq!(b.watcher.servers, servers);
    let good = b.root.read("/etc/config/openvpn").unwrap().unwrap();
    write(
        &b.root,
        "/etc/config/openvpn",
        &format!("{good}config openvpn 'half\n"),
    );
    for _ in 0..2 {
        b.watcher.refresh();
        assert!(b.watcher.cfg.on(&b.watcher.tun));
        assert_eq!(b.watcher.servers, servers);
    }
    // turned off, or taken away with the file
    let off = format!("{}\n", good.replace("'1'", "'0'"));
    write(&b.root, "/etc/config/openvpn", &off);
    b.watcher.refresh();
    assert_eq!(b.watcher.servers, None);
    write(&b.root, "/etc/config/openvpn", &good);
    b.watcher.refresh();
    assert_eq!(b.watcher.servers, servers);
    b.root.remove("/etc/config/openvpn");
    b.watcher.refresh();
    assert_eq!(b.watcher.servers, None);
}

#[tokio::test]
async fn settings_mended_by_hand_have_the_service_read_them_again() {
    let (mut b, world) = down().await;
    let reloads = |w: &Shared| {
        let ran = std::mem::take(&mut w.lock().unwrap().ran);
        ran.iter().filter(|c| c.ends_with("vpn reload")).count()
    };
    let _ = reloads(&world);
    for file in CONFIGS.map(|c| format!("/etc/config/{c}")) {
        let good = b.root.read(&file).unwrap().unwrap_or_default();
        write(&b.root, &file, &format!("{good}config interface 'half\n"));
        b.look().await;
        b.look().await;
        assert_eq!(reloads(&world), 0, "{file} with a mistake in it");
        write(&b.root, &file, &good);
        b.look().await;
        b.look().await;
        assert_eq!(reloads(&world), 1, "{file} without it");
    }
}

#[tokio::test]
async fn a_clock_set_back_holds_nothing_up() {
    let (mut b, world) = down().await;
    named_server(&mut b, "wireguard", "home.example.net");
    let looked_up = |w: &Shared| {
        let ran = std::mem::take(&mut w.lock().unwrap().ran);
        ran.iter().filter(|c| c.contains(" set wg_out ")).count()
    };
    b.look().await;
    let _ = looked_up(&world);
    b.clock.set_wall(T0 - 86_400);
    for _ in 0..7 {
        b.look().await;
    }
    assert!(
        looked_up(&world) >= 1,
        "its server's name is looked up again"
    );
}

#[tokio::test]
async fn a_clock_set_back_does_not_leave_an_openvpn_tunnel_silent() {
    let up = "Initialization Sequence Completed";
    let mut r = FakeRunner::new();
    for _ in 0..3 {
        r = r
            .answer(LOGS, ovpn_log(&[(1_799_990_000, up)]))
            .answer("/usr/bin/logger", Output::ok(""));
    }
    let (mut b, signals) = openvpn_bench(r, true).await;
    let now = b.watcher.env.now();
    b.watcher.help_back(now).await;
    assert_eq!(signals.lock().unwrap().len(), 1);
    b.watcher.help_back(now - 86_400).await;
    assert_eq!(signals.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_clock_set_back_does_not_stop_the_dns_checks() {
    let (mut b, world) = down().await;
    let with_dns = b
        .root
        .read("/etc/config/network")
        .unwrap()
        .unwrap()
        .replace(
            "'wireguard'\n",
            "'wireguard'\n\toption addresses '10.0.0.2/32'\n\tlist dns '10.0.0.1'\n",
        );
    write(&b.root, "/etc/config/network", &with_dns);
    write(
        &b.root,
        "/etc/config/milkflint",
        "config vpn_client 'vpn_client'\n\toption use_vpn_dns '1'\n\tlist dns '10.0.0.1'\n",
    );
    for _ in 0..4 {
        world.lock().unwrap().rx += 1000;
        world.lock().unwrap().shook = b.watcher.env.now().unsigned_abs();
        b.watcher.prober.answers = true;
        b.look().await;
    }
    assert!(b.watcher.state().up);
    assert_eq!(b.watcher.dns_ok(), Some(true), "{:?}", b.watcher.servers);
    // its DNS stops, and the clock is a day back
    b.watcher.prober.answers = false;
    b.clock.set_wall(T0 - 86_400);
    for (answers, line) in [
        (
            false,
            "the VPN's DNS (10.0.0.1) isn't answering, though wg_out is up",
        ),
        (true, "wg_out's VPN DNS answers again"),
    ] {
        b.watcher.prober.answers = answers;
        let _ = world.lock().unwrap().logged();
        for _ in 0..40 {
            world.lock().unwrap().rx += 1000;
            world.lock().unwrap().shook = b.watcher.env.now().unsigned_abs();
            b.look().await;
        }
        assert_eq!(b.watcher.dns_ok(), Some(answers));
        assert_eq!(world.lock().unwrap().logged(), [line]);
    }
}

#[tokio::test]
async fn a_watcher_that_starts_while_down_holds_the_devices_without_its_table() {
    let (b, world) = down().await;
    world.lock().unwrap().table = None;
    let state = r#"{ "up": false, "since": 1800000030, "reason": "no-answer", "dns_ok": false }"#;
    write(&b.root, STATE, state);
    let (env, bus) = (b.watcher.env.clone(), b.watcher.bus.clone());
    let mut again = Watcher::new(env, bus, b.probe.clone(), Tunnel::legacy());
    again.refresh();
    again.resume(again.env.now()).await;
    assert!(!again.state().up);
    assert_eq!(again.dns_ok(), Some(false));
    assert_eq!(b.root.read(STATE).unwrap().unwrap(), state);
    again.check().await;
    assert!(!again.state().up);
    assert!(world.lock().unwrap().held());
}

#[tokio::test]
async fn a_tunnel_taken_out_of_the_settings_holds_nothing() {
    let (mut b, world) = down().await;
    write(
        &b.root,
        "/etc/config/network",
        "config interface 'lan'\n\toption device 'br-lan'\n",
    );
    b.look().await;
    // still watched, until the init script ends it, but by no rule of its own
    assert!(!b.watcher.state().up);
    assert!(!world.lock().unwrap().held());
}

#[tokio::test]
async fn a_table_taken_away_while_down_is_loaded_again() {
    let (mut b, world) = down().await;
    let _ = world.lock().unwrap().logged();
    world.lock().unwrap().table = None;
    b.look().await;
    assert!(world.lock().unwrap().held());
    assert_eq!(
        world.lock().unwrap().logged(),
        [
            "the VPN's down table (inet milkflint_vpn_down_wg_out) was gone while the tunnel is down: loading it again"
        ]
    );
    // and one that can't be is told of once, until it can
    world.lock().unwrap().table = None;
    world.lock().unwrap().fails = Some("/usr/sbin/nft -f");
    b.look().await;
    b.look().await;
    world.lock().unwrap().fails = None;
    b.look().await;
    assert!(world.lock().unwrap().held());
    assert_eq!(
        world.lock().unwrap().logged(),
        [
            "the VPN's down table (inet milkflint_vpn_down_wg_out) was gone while the tunnel is down: loading it again",
            "couldn't load the VPN's down table (inet milkflint_vpn_down_wg_out); trying again every 10 s",
            "the VPN's down table (inet milkflint_vpn_down_wg_out) loaded at last",
        ]
    );
}

#[tokio::test]
async fn an_nft_that_cannot_be_started_is_tried_again() {
    let r = FakeRunner::new();
    let mut b = bench(r.clone(), true, false).await;
    b.watcher.load_table("a table").await;
    b.watcher.load_table("a table").await;
    let _ = r.clone().answer("/usr/sbin/nft -f -", Output::ok(""));
    b.watcher.load_table("a table").await;
    assert_eq!(b.watcher.table_text.as_deref(), Some("a table"));
    assert_eq!(
        logged(&r),
        [
            "couldn't load the VPN's down table (inet milkflint_vpn_down_wg_out); trying again every 10 s",
            "the VPN's down table (inet milkflint_vpn_down_wg_out) loaded at last",
        ]
    );
}

#[tokio::test]
async fn the_daemon_watches_its_tunnel_once_the_settings_have_it() {
    let (b, world) = down().await;
    let env = b.watcher.env.clone();
    let _ = world.lock().unwrap().logged();
    // it starts where the last one left off, and looks at once
    let first_look = async {
        while !world
            .lock()
            .unwrap()
            .ran
            .iter()
            .any(|c| c.contains("reload"))
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let daemon = watch(env.clone(), &b.ubus.1, b.probe.clone(), IFACE);
    tokio::select! {
        () = daemon => unreachable!("it watches for ever"),
        () = first_look => {}
    }
    assert!(
        world.lock().unwrap().logged()[0]
            .starts_with("the VPN tunnel watcher started while wg_out was down (since 1800000030)")
    );
    // no such tunnel: it waits, and touches nothing
    let none = watch(env, &b.ubus.1, b.probe.clone(), "wg_out2");
    let waited = tokio::time::timeout(Duration::from_millis(200), none).await;
    assert!(waited.is_err());
    assert_eq!(world.lock().unwrap().ran, Vec::<String>::new());
    run(&b.ubus.1, "wg_out2", std::future::ready(())).await;
}

#[tokio::test]
async fn a_probe_and_what_answers_it() {
    // a DNS server, first with something else to say
    let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let port = server.local_addr().unwrap().port();
    let answering = tokio::spawn(async move {
        let mut buf = [0_u8; 512];
        loop {
            let (n, from) = server.recv_from(&mut buf).await.unwrap();
            assert_eq!(buf[..n], model::probe_query(77));
            let _ = server.send_to(b"hello", from).await.unwrap();
            buf[2] |= 0x80;
            let _ = server.send_to(&buf[..n], from).await.unwrap();
        }
    });
    assert!(plain_probe("127.0.0.1", port, 77).await);
    answering.abort();
    for nobody in ["nowhere", "", "127.0.0.256"] {
        assert!(!plain_probe(nobody, port, 77).await);
    }
    // an IPv6 server, of which there is none here
    assert!(!plain_probe("::1", 9, 77).await);
    // never without its tunnel
    let tun = Tunnel::legacy();
    assert!(!TunnelProbe.probe(&tun, "127.0.0.1", 77).await);
    assert!(!TunnelProbe.probe(&tun, "nowhere", 77).await);
}

#[tokio::test]
async fn a_probe_goes_through_its_tunnel_with_its_mark() {
    if std::env::var_os("MILKFLINT_LINUX").is_none() {
        return;
    }
    // the loopback device stands in for a tunnel, a server on it for the VPN's
    let server = UdpSocket::bind("127.0.0.53:53").await.unwrap();
    let lo = Tunnel {
        name: "lo".to_owned(),
        ..Tunnel::legacy()
    };
    let answering = async {
        let mut buf = [0_u8; 512];
        let (n, from) = server.recv_from(&mut buf).await.unwrap();
        buf[2] |= 0x80;
        server.send_to(&buf[..n], from).await.unwrap()
    };
    let (answered, sent) = tokio::join!(TunnelProbe.probe(&lo, "127.0.0.53", 7), answering);
    assert!(answered && sent > 12);
}

#[tokio::test]
async fn what_went_beside_a_tunnel_until_it_connected_starts_again() {
    // it connects before three checks say it's down
    for kill in [false, true] {
        let mut r = no_legacy().answer(
            "/usr/sbin/nft -t list table inet milkflint_vpn_down_wg_out",
            failed(),
        );
        for i in 0..8 {
            r = r.answer("/usr/bin/wg show wg_out dump", dump(0, 5000 + 100 * i));
        }
        let r = r.answer("/usr/bin/logger", Output::ok(""));
        let mut b = bench(r.clone(), kill, false).await;
        b.connected.store(false, Ordering::Relaxed);
        b.watcher.refresh();
        b.watcher.resume(b.watcher.env.now()).await;
        b.watcher.check().await;
        assert_eq!(logged(&r), Vec::<String>::new());
        b.connected.store(true, Ordering::Relaxed);
        // once: at the first check that finds it connected
        for _ in 0..3 {
            b.clock.advance(Duration::from_secs(10));
            b.watcher.check().await;
            assert!(b.watcher.state().up);
        }
        let cut = "the VPN tunnel wg_out is connected; the connections of 0 device addresses cut";
        // with the kill switch nothing goes beside it
        assert_eq!(logged(&r), if kill { vec![] } else { vec![cut] });
    }
}
