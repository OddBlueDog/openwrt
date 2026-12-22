//! The keeper on fixtures: a fake ubusd with hostapd's objects, `/sys`,
//! `/proc` and debugfs in a folder, scripted programs and stations.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::logs::stations::{Station, StationSource};
use milkflint_sys::{FakeClock, FakeRunner, Output, Root};
use milkflint_ubus::testing::FakeUbusd;
use milkflint_ubus::{ArgType, Bus, Call, HandlerError, NO_ARGS, Object};
use serde_json::{Value, json};

use super::{Args, Env, Keeper, STATE};

const T0: u64 = 1_800_000_000;

#[derive(Debug, Default)]
struct Stations(Mutex<Vec<Station>>);

impl StationSource for Stations {
    fn stations(&self, ifindex: u32) -> std::io::Result<Vec<Station>> {
        assert_eq!(ifindex, 9);
        Ok(self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone())
    }
}

fn station(txp: u64, rxp: u64) -> Station {
    Station {
        mac: "02:00:00:00:02:00".into(),
        signal: Some(-40),
        inactive_time: Some(20),
        tx_packets: Some(txp),
        tx_bytes: Some(txp * 1500),
        tx_retries: Some(0),
        tx_failed: Some(0),
        rx_packets: Some(rxp),
        rx_bytes: Some(rxp * 100),
        tx_bitrate: Some(8667),
        rx_bitrate: Some(1950),
    }
}

fn write(root: &Root, path: &str, text: &str) {
    std::fs::create_dir_all(root.path(path).parent().unwrap()).unwrap();
    std::fs::write(root.path(path), text).unwrap();
}

fn read(root: &Root, path: &str) -> String {
    String::from_utf8_lossy(&root.read_bytes(path).unwrap().unwrap_or_default()).into_owned()
}

/// Lines without their time.
fn bodies(text: &str) -> Vec<String> {
    text.lines()
        .map(|l| l.get(25..).unwrap_or(l).to_owned())
        .collect()
}

type Calls = Arc<Mutex<Vec<(String, Value)>>>;

/// hostapd's object for phy1-ap0: its state, its clients (RM caps 0x01:
/// link measurement), the requests it was asked.
fn hostapd(calls: &Calls, caps: i64) -> Object {
    #[allow(clippy::unused_async, reason = "handlers are async")]
    async fn status(_: Call, (): ()) -> Result<Value, HandlerError> {
        Ok(json!({ "freq": 5180, "channel": 36 }))
    }
    const LM: &[(&str, ArgType)] = &[("addr", ArgType::String)];
    const BEACON: &[(&str, ArgType)] = &[
        ("addr", ArgType::String),
        ("mode", ArgType::Int32),
        ("op_class", ArgType::Int32),
        ("channel", ArgType::Int32),
        ("duration", ArgType::Int32),
        ("bssid", ArgType::String),
    ];
    let (c1, c2) = (Arc::clone(calls), Arc::clone(calls));
    Object::new("hostapd.phy1-ap0")
        .method("get_status", NO_ARGS, status)
        .method("get_clients", NO_ARGS, move |_: Call, (): ()| async move {
            Ok::<_, HandlerError>(
                json!({ "clients": { "02:00:00:00:02:00": { "rrm": [caps, 0, 0, 0, 0] } } }),
            )
        })
        .method("link_measurement_req", LM, move |_: Call, a: Value| {
            let c = Arc::clone(&c1);
            async move {
                c.lock().unwrap().push(("link_measurement_req".into(), a));
                Ok::<_, HandlerError>(json!({}))
            }
        })
        .method("rrm_beacon_req", BEACON, move |_: Call, a: Value| {
            let c = Arc::clone(&c2);
            async move {
                c.lock().unwrap().push(("rrm_beacon_req".into(), a));
                Ok::<_, HandlerError>(json!({}))
            }
        })
}

struct Rig {
    _dir: tempfile::TempDir,
    root: Root,
    clock: FakeClock,
    stations: Arc<Stations>,
    calls: Calls,
    _fake: FakeUbusd,
    ap: Bus,
    bus: Bus,
}

async fn rig(caps: i64) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::at(dir.path());
    write(&root, "/etc/TZ", "UTC0\n");
    write(&root, "/proc/uptime", "3700.5 100.0\n");
    write(&root, "/sys/class/net/phy1-ap0/phy80211/name", "phy1\n");
    write(
        &root,
        "/sys/class/net/phy1-ap0/address",
        "02:00:00:00:01:00\n",
    );
    write(&root, "/sys/class/net/phy1-ap0/ifindex", "9\n");
    write(
        &root,
        "/sys/kernel/debug/ieee80211/phy1/aql_pending",
        "AC     AQL pending\nVO     0 us\ntotal  1200 us\n",
    );
    write(
        &root,
        "/tmp/dhcp.leases",
        "1 02:00:00:00:02:00 192.168.1.110 pixel-8 *\n",
    );
    let calls: Calls = Arc::default();
    let fake = FakeUbusd::start().unwrap();
    let ap = Bus::start_at(fake.path(), vec![hostapd(&calls, caps)]);
    ap.connected(Duration::from_secs(5)).await.unwrap();
    let bus = Bus::start_at(fake.path(), Vec::new());
    bus.connected(Duration::from_secs(5)).await.unwrap();
    Rig {
        _dir: dir,
        root,
        clock: FakeClock::new(T0),
        stations: Arc::default(),
        calls,
        _fake: fake,
        ap,
        bus,
    }
}

fn args(list: &str) -> Args {
    Args::parse(&list.split(' ').map(str::to_owned).collect::<Vec<_>>())
}

async fn keeper(r: &Rig, runner: FakeRunner, a: Args) -> Keeper<FakeClock, FakeRunner> {
    let env = Env {
        root: r.root.clone(),
        clock: r.clock.clone(),
        runner: runner.answer("/usr/libexec/milkflint/ports wan", Output::ok("eth1\n")),
        bus: r.bus.clone(),
        stations: Arc::<Stations>::clone(&r.stations),
        measure: Duration::from_millis(5),
    };
    Keeper::start(env, a).await
}

/// `<ctime> [<epoch>.<ms>] <rest>` at `T0 + off` s.
fn line(off: u64, ms: u32, rest: &str) -> Vec<u8> {
    format!("Mon Jan  1 00:00:00 2029 [{}.{ms:03}] {rest}", T0 + off).into_bytes()
}

#[test]
fn settings_from_the_init_script() {
    let a = args(
        "persist=1 wifi=1 channel=0 mu=1 rrm=x net=1 counters=0 snapshot=1 dns=1 size=1 interval=300 junk WIFI=0",
    );
    assert!(
        a.persist
            && a.wifi
            && !a.channel
            && a.mu
            && a.rrm
            && a.net
            && !a.counters
            && a.snapshot
            && a.dns
    );
    assert_eq!((a.half, a.interval), (512 * 1024, 300));
    // out of range, not numbers: the defaults; the extras need the Wi-Fi log
    let b = args("wifi=0 channel=1 size=0 interval=1x");
    assert!(!b.wifi && !b.channel && !b.mu && !b.sampling());
    assert_eq!((b.half, b.interval), (3 * 512 * 1024, 10));
    assert_eq!(args("interval=2x size=100").interval, 2);
    assert_eq!(args("size=101").half, 3 * 512 * 1024);
}

#[tokio::test]
async fn sorts_the_system_logs_lines() {
    let r = rig(0).await;
    let mut k = keeper(
        &r,
        FakeRunner::new(),
        args("persist=1 wifi=1 counters=1 dns=1 interval=10"),
    )
    .await;
    // the RAM buffer's past, then what happens from now on
    k.on_log_line(&line(
        0,
        0,
        "kern.err kernel: [ 1.0] mt7915e 0000:01:00.0: Message 00000010 (seq 3) timeout",
    ));
    k.on_log_line(b"no stamp at all");
    k.on_log_line(&line(
        1,
        5,
        "kern.warn kernel: [ 2.0] banIP/inp-wan/drp/x: IN=eth1",
    ));
    k.on_log_line(&line(
        1,
        6,
        "daemon.info dnsmasq[1]: 7 192.168.1.110/5 query[A] a.example from 192.168.1.110",
    ));
    k.on_log_line(&line(
        1,
        900,
        "daemon.info dnsmasq[1]: 7 192.168.1.110/5 reply a.example is 1.2.3.4",
    ));
    k.on_log_line(&line(1, 950, "daemon.warn dnsmasq[1]: no servers"));
    k.on_log_line(&line(
        2,
        0,
        "user.notice kernel: eth1: Link is Up - 1Gbps/Full",
    ));
    k.on_log_line(&line(2, 1, "daemon.notice hostapd: phy1-ap0: AP-ENABLED"));
    k.on_log_line(&line(
        2,
        2,
        "kern.err kernel: [ 3.0] ieee80211 phy1: Hardware restart was requested",
    ));
    k.on_log_line(&line(2, 3, "user.info x: \u{e9}t\u{e9}"));
    let mut raw = line(2, 4, "user.info y: ");
    raw.extend_from_slice(b"\xff\xfe");
    k.on_log_line(&raw);
    drop(k);

    let system = read(&r.root, "/root/milkflint-logs/system.log");
    let lines: Vec<&str> = system.lines().collect();
    assert_eq!(
        lines[0],
        "Fri Jan 15 08:00:00 2027 user.notice milkflint-logs: ---- recording started, router up 1h 01m; the lines of this boot still in RAM follow ----"
    );
    assert_eq!(
        lines[1],
        "Mon Jan  1 00:00:00 2029 kern.err kernel: [ 1.0] mt7915e 0000:01:00.0: Message 00000010 (seq 3) timeout"
    );
    assert_eq!(lines[2], "no stamp at all");
    // no banIP drop, no lookup
    assert!(
        !system.contains("banIP/") && !system.contains("query[A]"),
        "{system}"
    );
    assert!(system.contains("no servers") && system.contains("AP-ENABLED"));
    let bytes = r
        .root
        .read_bytes("/root/milkflint-logs/system.log")
        .unwrap()
        .unwrap();
    assert!(
        bytes.windows(3).any(|w| w == b"\xff\xfe\n"),
        "kept byte for byte"
    );

    let dns = bodies(&read(&r.root, "/root/milkflint-logs/dns.log"));
    assert_eq!(
        dns[1],
        "daemon.warn dns: slow: a.example (A) for pixel-8 192.168.1.110: 894 ms, answer 1.2.3.4"
    );
    assert_eq!(dns[2], "daemon.warn dnsmasq[1]: no servers");

    let wifi = bodies(&read(&r.root, "/root/milkflint-logs/wifi.log"));
    // the past's timeout isn't trouble; the live restart line is
    assert!(wifi.iter().any(|l| l == "daemon.warn wifi-stats: the Wi-Fi firmware is in trouble (Hardware restart was requested): no firmware queries from the logs or the dashboard until 120 s after its last such line"), "{wifi:?}");
    assert_eq!(
        read(&r.root, "/tmp/milkflint/wifi-quiet"),
        format!("{}\n", T0 + 120)
    );

    let debug = read(&r.root, "/root/milkflint-logs/debug.log");
    assert!(debug.contains(
        "Mon Jan  1 00:00:00 2029 daemon.warn counters: SYSLOG user.notice kernel: eth1: Link is Up"
    ));
    assert!(debug.contains("counters: SYSLOG daemon.notice hostapd: phy1-ap0: AP-ENABLED"));

    let state: Value = serde_json::from_str(&read(&r.root, STATE)).unwrap();
    assert_eq!(
        state,
        json!({
            "/root/milkflint-logs/system.log": (T0 + 2) * 1000 + 4,
            "/root/milkflint-logs/wifi.log": (T0 + 2) * 1000 + 2,
            "/root/milkflint-logs/debug.log": 0,
            "/root/milkflint-logs/dns.log": (T0 + 1) * 1000 + 950,
        })
    );
}

#[tokio::test]
async fn a_restart_skips_what_it_wrote_and_logs_rotate() {
    let r = rig(0).await;
    let first = [
        line(1, 1, "user.info a: one"),
        line(1, 2, "user.info a: two"),
    ];
    let mut k = keeper(&r, FakeRunner::new(), args("persist=1 wifi=0 size=1")).await;
    for l in &first {
        k.on_log_line(l);
    }
    drop(k);
    r.clock.advance(Duration::from_secs(30));
    let mut k = keeper(&r, FakeRunner::new(), args("persist=1 wifi=0 size=1")).await;
    // the RAM buffer again, then a new line
    for l in &first {
        k.on_log_line(l);
    }
    k.on_log_line(&line(40, 0, "user.info a: three"));
    let text = read(&r.root, "/root/milkflint-logs/system.log");
    assert_eq!(text.matches("user.info a: one").count(), 1);
    assert_eq!(text.matches("recording started").count(), 1);
    assert!(text.contains("user.info a: three"));
    // half of 1 MB: the file moves to .old
    let big = "x".repeat(1000);
    for i in 0..600 {
        k.on_log_line(&line(50, i % 1000, &format!("user.info f: {big}")));
    }
    let old = std::fs::metadata(r.root.path("/root/milkflint-logs/system.log.old"))
        .unwrap()
        .len();
    let cur = std::fs::metadata(r.root.path("/root/milkflint-logs/system.log"))
        .unwrap()
        .len();
    assert!(old <= 512 * 1024 && old > 500 * 1024, "{old}");
    assert!(cur < 100 * 1024 && cur > 0, "{cur}");
}

#[tokio::test]
async fn a_corrupt_state_file_starts_over() {
    let r = rig(0).await;
    write(&r.root, STATE, "[1, 2]");
    let mut k = keeper(&r, FakeRunner::new(), args("persist=1 wifi=0")).await;
    k.on_log_line(&line(1, 1, "user.info a: one"));
    drop(k);
    assert!(read(&r.root, "/root/milkflint-logs/system.log").contains("a: one"));
    let state: Value = serde_json::from_str(&read(&r.root, STATE)).unwrap();
    assert_eq!(
        state,
        json!({ "/root/milkflint-logs/system.log": (T0 + 1) * 1000 + 1 })
    );
}

fn survey(active: u64, busy: u64) -> Output {
    Output::ok(format!(
        "Survey data from phy1-ap0\n\tfrequency:\t\t\t5180 MHz [in use]\n\tnoise:\t\t\t\t-92 dBm\n\tchannel active time:\t\t{active} ms\n\tchannel busy time:\t\t{busy} ms\n\tchannel receive time:\t\t10 ms\n\tchannel transmit time:\t\t20 ms\n"
    ))
}

#[tokio::test]
async fn samples_the_devices_and_asks_how_they_hear_us() {
    let r = rig(1).await;
    *r.stations.0.lock().unwrap() = vec![station(100, 100)];
    write(
        &r.root,
        "/sys/kernel/debug/ieee80211/phy1/netdev:phy1-ap0/stations/02:00:00:00:02:00/aql",
        "Q depth: VO: 0 us VI: 0 us BE: 300 us BK: 0 us\n",
    );
    let runner = FakeRunner::new()
        .answer("/usr/sbin/iw dev phy1-ap0 survey dump", survey(1000, 100))
        .answer(
            "/usr/sbin/ethtool -S phy1-ap0",
            Output::ok("NIC statistics:\n     dl_he_2ru_cnt: 1\n"),
        )
        .answer(
            "/usr/sbin/iw dev phy1-ap0 survey dump",
            survey(11_000, 3100),
        );
    let mut k = keeper(&r, runner, args("wifi=1 interval=10")).await;
    write(
        &r.root,
        "/tmp/milkflint/netquality.json",
        &json!({ "targets": { "gateway": "10.0.2.2" }, "gateway_answers": true,
                 "samples": [ { "t": T0 + 5, "gateway": 0.25, "internet": 8.04, "dns": null } ] })
        .to_string(),
    );
    k.on_log_line(&line(
        1,
        0,
        "daemon.notice hostapd: phy1-ap0: BEACON-RESP-RX 02:00:00:00:02:00 1 04",
    ));
    r.clock.advance(Duration::from_secs(10));
    k.tick().await;
    // traffic on the second sample: a line of its own, and a request
    *r.stations.0.lock().unwrap() = vec![station(400, 300)];
    // its report comes to hostapd's subscribers (the keeper's run() is one)
    let mut notices = r.bus.subscribe("hostapd.*");
    tokio::time::sleep(Duration::from_millis(300)).await;
    r.ap.notify(
        "hostapd.phy1-ap0",
        "link-measurement-report",
        &json!({ "address": "02:00:00:00:02:00", "rcpi": 112, "rsni": 81 }),
    )
    .await
    .unwrap();
    let n = tokio::time::timeout(Duration::from_secs(5), notices.recv())
        .await
        .unwrap()
        .unwrap();
    k.on_notice(&n);
    r.clock.advance(Duration::from_secs(10));
    k.tick().await;
    let wifi = bodies(&read(&r.root, "/tmp/milkflint-logs/wifi.log"));
    let want = [
        "user.notice milkflint-logs: ---- recording started, router up 1h 01m: Wi-Fi events, and devices every 10 s ----",
        "daemon.notice hostapd: phy1-ap0: BEACON-RESP-RX 02:00:00:00:02:00 1 04",
        "daemon.warn wifi-stats: net: gateway 0.2 ms, internet 8.0 ms, dns lost 1/1",
        "daemon.info wifi-stats: phy1-ap0: 5 GHz ch 36, 1 device, queued 1.2 ms",
        "daemon.info wifi-stats: phy1-ap0 02:00:00:00:02:00 pixel-8: -40 dBm, idle 20 ms, 866/195 Mbit/s, queued 300 us, first sample",
        "daemon.info wifi-stats: phy1-ap0 02:00:00:00:02:00 pixel-8: wouldn't give a beacon report (mode 04)",
        "daemon.info wifi-stats: phy1-ap0 02:00:00:00:02:00 pixel-8: -40 dBm, tx 300 pkts 439 KB (0 retries, 0 fail), rx 200 pkts 19 KB, idle 20 ms, 866/195 Mbit/s, queued 300 us",
        "daemon.info wifi-stats: phy1-ap0: channel busy 30% in 10 s: we sent 0%, heard 0%, other energy 30%",
        "daemon.info wifi-stats: phy1-ap0 02:00:00:00:02:00 pixel-8: says it hears us at -54.0 dBm, SNR 30.5 dB (link measurement)",
    ];
    assert_eq!(wifi, want, "{wifi:#?}");
    // asked once, by link measurement (its RM caps' bit 0)
    let calls = r.calls.lock().unwrap().clone();
    assert_eq!(
        calls,
        vec![(
            "link_measurement_req".to_owned(),
            json!({ "addr": "02:00:00:00:02:00" })
        )]
    );
}

#[tokio::test]
async fn a_firmware_in_trouble_is_left_alone() {
    let r = rig(0).await;
    *r.stations.0.lock().unwrap() = vec![station(1, 1)];
    let mut k = keeper(&r, FakeRunner::new(), args("wifi=1 interval=10")).await;
    k.on_log_line(&line(
        1,
        0,
        "kern.err kernel: [ 9.0] mt7915e 0000:01:00.0: L1 SER recovery",
    ));
    k.on_log_line(&line(
        1,
        1,
        "kern.err kernel: [ 9.1] mt7915e 0000:01:00.0: chip full reset",
    ));
    r.clock.advance(Duration::from_secs(10));
    k.tick().await;
    let wifi = read(&r.root, "/tmp/milkflint-logs/wifi.log");
    assert_eq!(wifi.matches("firmware is in trouble (L1 SER)").count(), 1);
    assert!(
        !wifi.contains("firmware is in trouble (chip full reset)"),
        "said once"
    );
    assert!(
        !wifi.contains("pixel-8"),
        "no samples while it's in trouble: {wifi}"
    );
}

/// The rig with `/proc` and the WAN port's files.
async fn proc_rig() -> Rig {
    let r = rig(0).await;
    *r.stations.0.lock().unwrap() = vec![station(100, 100)];
    write(&r.root, "/proc/stat", "cpu0 100 0 100 700 100 0 0 0 0 0\n");
    write(
        &r.root,
        "/proc/net/dev",
        "  eth1: 1000 10 0 0 0 0 0 0 2000 20 0 0 0 0 0 0\n",
    );
    write(&r.root, "/proc/1/comm", "init\n");
    write(&r.root, "/proc/12/comm", "ksoftirqd/0\n");
    write(
        &r.root,
        "/proc/12/stat",
        "12 (ksoftirqd/0) S 2 0 0 0 -1 0 0 0 0 0 10 0 0 0\n",
    );
    write(&r.root, "/proc/meminfo", "MemAvailable:  400000 kB\n");
    write(&r.root, "/sys/class/net/eth1/carrier_changes", "2\n");
    write(&r.root, "/sys/class/net/eth1/queues/tx-0/tx_timeout", "0\n");
    write(
        &r.root,
        "/sys/class/net/eth1/queues/tx-0/byte_queue_limits/inflight",
        "1514\n",
    );
    write(
        &r.root,
        "/sys/class/net/eth1/queues/tx-0/byte_queue_limits/limit",
        "3028\n",
    );
    r
}

#[tokio::test]
async fn counters_and_a_snapshot() {
    let r = proc_rig().await;
    let cake = json!([{ "dev": "eth1", "kind": "cake", "handle": "8001:", "root": true, "bytes": 1000, "packets": 10, "drops": 0, "backlog": 0, "qlen": 0 }]).to_string();
    let cake2 = json!([{ "dev": "eth1", "kind": "cake", "handle": "8001:", "root": true, "bytes": 126_000, "packets": 110, "drops": 1, "backlog": 0, "qlen": 0 }]).to_string();
    let runner = FakeRunner::new()
        .answer("/sbin/tc -s -j qdisc show", Output::ok(cake))
        .answer(
            "/usr/sbin/ethtool eth1",
            Output::ok("Settings for eth1:\n\tSpeed: 1000Mb/s\n\tDuplex: Full\n"),
        )
        .answer("/sbin/tc -s -j qdisc show", Output::ok(cake2))
        .answer("/sbin/tc -s -j qdisc show dev eth1", Output::ok("[]"))
        .answer("/sbin/tc -s -j qdisc show dev ifb4eth1", Output::ok("[]"))
        .answer(
            "/usr/sbin/ethtool -S eth1",
            Output::ok("NIC statistics:\n     tx_errors: 3\n     rx_errors: 0\n"),
        )
        .answer("/bin/dmesg", Output::ok("[ 1.0] a\n[ 2.0] b\n"));
    let mut k = keeper(&r, runner, args("wifi=0 counters=1 snapshot=1 interval=10")).await;
    r.clock.advance(Duration::from_secs(10));
    k.tick().await;
    write(
        &r.root,
        "/proc/stat",
        "cpu0 150 0 150 800 100 10 20 0 0 0\n",
    );
    write(
        &r.root,
        "/proc/12/stat",
        "12 (ksoftirqd/0) S 2 0 0 0 -1 0 0 0 0 0 30 0 0 0\n",
    );
    write(
        &r.root,
        "/proc/net/dev",
        "  eth1: 1000 110 0 0 0 0 0 0 2000 220 0 0 0 0 0 0\n",
    );
    // the internet lost in a round: a snapshot
    write(
        &r.root,
        "/tmp/milkflint/netquality.json",
        &json!({ "samples": [ { "t": T0 + 15, "gateway": 1, "internet": null, "dns": 1 } ] })
            .to_string(),
    );
    r.clock.advance(Duration::from_secs(10));
    k.tick().await;
    let debug = bodies(&read(&r.root, "/tmp/milkflint-logs/debug.log"));
    let has = |s: &str| debug.iter().any(|l| l.contains(s));
    assert!(
        has("res: MemAvailable 390.6 MB; eth1 1000Mb/s Full, carrier changes 2, tx timeouts 0; "),
        "{debug:#?}"
    );
    assert!(has("counters: services: "), "{debug:#?}");
    assert!(
        has("daemon.info counters: cpu: cpu0 57% si 9% irq 4%; threads ksoftirqd/0 2%"),
        "{debug:#?}"
    );
    assert!(
        has(
            "daemon.info counters: cake: enabled on eth1; eth1 8001: 100 kbit/s 10 pkt/s, drops +1, backlog 0 B 0p, mem 0 B of 0 B, delay av 0 us pk 0 us; bql eth1 tx-0 1514 of 3028 B"
        ),
        "{debug:#?}"
    );
    assert!(
        has("daemon.info counters: pkt/s: eth1 rx 10 tx 20"),
        "{debug:#?}"
    );
    assert!(has(
        "daemon.warn counters: net: gateway 1.0 ms, internet lost 1/1, dns 1.0 ms"
    ));
    assert!(has(
        "daemon.warn snapshot: ---- net: gateway 1.0 ms, internet lost 1/1, dns 1.0 ms ----"
    ));
    assert!(has("snapshot: ethtool -S eth1: tx_errors 3"), "{debug:#?}");
    assert!(has(
        "snapshot: bql eth1: tx-0 1514 of 3028 B; tx timeouts 0"
    ));
    assert!(
        has("snapshot: device phy1-ap0 02:00:00:00:02:00 pixel-8: -40 dBm"),
        "{debug:#?}"
    );
    assert!(has("snapshot: dmesg: [ 2.0] b"));
    assert!(has("snapshot: ---- end of snapshot ----"));
}

#[tokio::test]
async fn switching_off_sqm_is_informational() {
    let r = rig(0).await;
    let tc = "/sbin/tc -s -j qdisc show";
    let runner = FakeRunner::new()
        .answer(
            tc,
            Output::ok(r#"[{"kind":"cake","dev":"eth1","root":true,"handle":"1:"}]"#),
        )
        .answer(
            tc,
            Output::ok(r#"[{"kind":"mq","dev":"eth1","root":true,"handle":"0:"}]"#),
        );
    let mut k = keeper(&r, runner, args("wifi=0 counters=1 interval=10")).await;
    for _ in 0..2 {
        r.clock.advance(Duration::from_secs(10));
        k.tick().await;
    }
    let log = read(&r.root, "/tmp/milkflint-logs/debug.log");
    assert!(
        log.contains("daemon.info counters: cake: inactive on all interfaces"),
        "{log}"
    );
    assert!(
        log.contains("daemon.info counters: QDISC eth1: cake 1: -> mq 0:"),
        "{log}"
    );
    assert!(!log.contains("SQM set it up again"), "{log}");
}

#[tokio::test]
async fn cake_status_follows_live_interfaces() {
    let r = rig(0).await;
    let queues = json!([
        {"dev":"eth1","kind":"mq","root":true,"handle":"0:"},
        {"dev":"pppoe-wan","kind":"cake","root":true},
        {"dev":"ifb4pppoe-wan","kind":"cake_mq","root":true},
        {"dev":"ifb4pppoe-wan","kind":"cake","parent":"1:1"},
        {"dev":"ifb4pppoe-wan","kind":"cake","parent":"1:2"},
        {"dev":"br-guest","kind":"cake_mq","root":true}
    ])
    .to_string();
    let tc = "/sbin/tc -s -j qdisc show";
    let runner = FakeRunner::new()
        .answer(tc, Output::ok(queues.clone()))
        .answer(tc, Output::ok(queues))
        // Even a valid empty list is inconclusive when tc didn't finish.
        .answer(
            tc,
            Output {
                code: Some(1),
                ..Output::ok("[]")
            },
        )
        .answer(
            tc,
            Output {
                truncated: true,
                ..Output::ok("[]")
            },
        )
        .answer(tc, Output::ok(r#"[{"kind":"cake"}]"#))
        .answer(
            tc,
            Output::ok(r#"[{"kind":"mq","dev":"eth1","root":true,"handle":"0:"}]"#),
        );
    let mut k = keeper(&r, runner, args("wifi=0 counters=1 interval=10")).await;
    for _ in 0..6 {
        r.clock.advance(Duration::from_secs(10));
        k.tick().await;
    }
    let debug = bodies(&read(&r.root, "/tmp/milkflint-logs/debug.log"));
    let lines: Vec<_> = debug
        .iter()
        .filter_map(|l| l.split_once("daemon.info counters: cake: ").map(|(_, t)| t))
        .collect();
    let unavailable = "status unavailable (couldn't read tc queues)";
    assert_eq!(
        lines,
        [
            "enabled on pppoe-wan, ifb4pppoe-wan, br-guest",
            unavailable,
            unavailable,
            unavailable,
            "inactive on all interfaces",
        ]
    );
    assert!(!debug.iter().any(|l| l.contains("QDISC")), "{debug:#?}");
}

/// A runner whose programs take `delay` (the kernel's network lock held).
#[derive(Debug, Clone)]
struct Slow {
    inner: FakeRunner,
    delay: Duration,
}

impl milkflint_sys::Runner for Slow {
    async fn run(&self, cmd: milkflint_sys::Cmd) -> std::io::Result<Output> {
        if !cmd.display().contains("ports") {
            tokio::time::sleep(self.delay).await;
        }
        self.inner.run(cmd).await
    }

    fn lines(&self, cmd: milkflint_sys::Cmd) -> std::io::Result<milkflint_sys::Lines> {
        self.inner.lines(cmd)
    }

    fn raw_lines(&self, cmd: milkflint_sys::Cmd) -> std::io::Result<milkflint_sys::RawLines> {
        self.inner.raw_lines(cmd)
    }

    fn start(&self, cmd: milkflint_sys::Cmd) -> std::io::Result<()> {
        self.inner.start(cmd)
    }
}

#[tokio::test]
async fn a_stuck_tc_stops_the_next_job_and_is_said_once() {
    let r = rig(0).await;
    let inner = FakeRunner::new().answer("/usr/libexec/milkflint/ports wan", Output::ok("eth1\n"));
    let env = Env {
        root: r.root.clone(),
        clock: r.clock.clone(),
        runner: Slow {
            inner,
            delay: Duration::from_millis(1200),
        },
        bus: r.bus.clone(),
        stations: Arc::<Stations>::clone(&r.stations),
        measure: Duration::from_millis(5),
    };
    let mut k = Keeper::start(env, args("wifi=0 counters=1 interval=10")).await;
    k.tick().await;
    // still running: no new job, no new line
    k.tick().await;
    let debug = read(&r.root, "/tmp/milkflint-logs/debug.log");
    assert_eq!(
        debug
            .matches("RTNL tc and ethtool haven't answered within 2 s")
            .count(),
        1,
        "{debug}"
    );
    tokio::time::sleep(Duration::from_millis(2500)).await;
    // done since: a new job, slow again (not said again)
    k.tick().await;
    let debug = read(&r.root, "/tmp/milkflint-logs/debug.log");
    assert_eq!(debug.matches("haven't answered").count(), 1, "{debug}");
}
