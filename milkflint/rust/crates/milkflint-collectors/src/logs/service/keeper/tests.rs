//! The keeper on fixtures: a fake ubusd with hostapd's objects, `/sys`,
//! `/proc` and debugfs in a folder, scripted programs and stations.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::logs::stations::{Station, StationSource};
use milkflint_sys::{FakeClock, FakeRunner, Host, Output, Root};
use milkflint_ubus::testing::FakeUbusd;
use milkflint_ubus::{ArgType, Bus, Call, HandlerError, NO_ARGS, Object, Status};
use serde_json::{Value, json};

use super::{Args, Env, Keeper, STATE};

const T0: u64 = 1_800_000_000;

/// phy1-ap0's devices (ifindex 9), and its VLAN netdev's (10); the kernel
/// knows no other.
#[derive(Debug, Default)]
struct Stations(Mutex<Vec<Station>>, Mutex<Vec<Station>>);

impl StationSource for Stations {
    fn stations(&self, ifindex: u32) -> std::io::Result<Vec<Station>> {
        let list = match ifindex {
            9 => &self.0,
            10 => &self.1,
            _ => return Err(std::io::ErrorKind::NotFound.into()),
        };
        Ok(list.lock().unwrap_or_else(PoisonError::into_inner).clone())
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
    fake: FakeUbusd,
    ap: Bus,
    bus: Bus,
}

/// A bus with these objects, connected.
async fn bus(fake: &FakeUbusd, objects: Vec<Object>) -> Bus {
    let bus = Bus::start_at(fake.path(), objects);
    bus.connected(Duration::from_secs(5)).await.unwrap();
    bus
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
    let ap = bus(&fake, vec![hostapd(&calls, caps)]).await;
    let bus = bus(&fake, Vec::new()).await;
    Rig {
        _dir: dir,
        root,
        clock: FakeClock::new(T0),
        stations: Arc::default(),
        calls,
        fake,
        ap,
        bus,
    }
}

fn args(list: &str) -> Args {
    Args::parse(&list.split(' ').map(str::to_owned).collect::<Vec<_>>())
}

fn env<R>(r: &Rig, runner: R) -> Env<R> {
    Env {
        host: Host::new(r.root.clone(), runner, r.clock.clone()),
        bus: r.bus.clone(),
        stations: Arc::<Stations>::clone(&r.stations),
        measure: Duration::from_millis(5),
    }
}

async fn keeper(r: &Rig, runner: FakeRunner, a: Args) -> Keeper<FakeRunner> {
    let runner = runner.answer("/usr/libexec/milkflint/ports wan", Output::ok("eth1\n"));
    Keeper::start(env(r, runner), a).await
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

/// Where its older half can't be put, a log starts over: it never takes more
/// of the router's storage than its size.
#[tokio::test]
async fn a_log_stays_in_its_size_when_it_cant_be_moved() {
    let r = rig(0).await;
    write(
        &r.root,
        "/root/milkflint-logs/system.log.old/in-the-way",
        "",
    );
    let mut k = keeper(&r, FakeRunner::new(), args("persist=1 wifi=0 size=1")).await;
    let big = "x".repeat(1000);
    for i in 0..600 {
        k.on_log_line(&line(1, i, &format!("user.info f: {big}")));
    }
    let text = read(&r.root, "/root/milkflint-logs/system.log");
    assert!(text.len() < 100 * 1024, "{}", text.len());
    assert_eq!(text.lines().last().map(str::len), Some(1000 + 38));
}

#[tokio::test]
async fn a_line_a_power_cut_left_half_written_stays_apart() {
    let r = rig(0).await;
    let log = "/root/milkflint-logs/system.log";
    write(&r.root, log, "Mon user.info a: one\nMon user.inf");
    drop(keeper(&r, FakeRunner::new(), args("persist=1 wifi=0")).await);
    let text = read(&r.root, log);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3, "{text}");
    assert_eq!(lines[1], "Mon user.inf");
    assert!(lines[2].contains("recording started"), "{text}");
}

#[tokio::test]
async fn a_corrupt_state_file_starts_over() {
    let r = rig(0).await;
    for corrupt in [
        "[1, 2]",
        r#"{ "/root/milkflint-logs/system.log": "1800000099000" }"#,
        r#"{ "/root/milkflint-logs/system.log": 1.5 }"#,
    ] {
        write(&r.root, STATE, corrupt);
        write(&r.root, "/root/milkflint-logs/system.log", "");
        let mut k = keeper(&r, FakeRunner::new(), args("persist=1 wifi=0")).await;
        k.on_log_line(&line(1, 1, "user.info a: one"));
        drop(k);
        let log = read(&r.root, "/root/milkflint-logs/system.log");
        assert!(
            log.contains("a: one") && log.contains("recording started"),
            "{corrupt}: {log}"
        );
        let state: Value = serde_json::from_str(&read(&r.root, STATE)).unwrap();
        assert_eq!(
            state,
            json!({ "/root/milkflint-logs/system.log": (T0 + 1) * 1000 + 1 })
        );
    }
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
async fn a_device_on_an_extra_password_is_sampled_with_its_access_point() {
    let r = rig(0).await;
    write(
        &r.root,
        "/sys/class/net/phy1-ap0-net1/phy80211/name",
        "phy1\n",
    );
    write(&r.root, "/sys/class/net/phy1-ap0-net1/ifindex", "10\n");
    *r.stations.1.lock().unwrap() = vec![station(1, 1)];
    let mut k = keeper(&r, FakeRunner::new(), args("wifi=1 interval=10")).await;
    r.clock.advance(Duration::from_secs(10));
    k.tick().await;
    let wifi = bodies(&read(&r.root, "/tmp/milkflint-logs/wifi.log")).join("\n");
    // one device, under the access point's name
    assert!(wifi.contains("phy1-ap0: 5 GHz ch 36, 1 device"), "{wifi}");
    assert!(
        wifi.contains("phy1-ap0 02:00:00:00:02:00 pixel-8: -40 dBm"),
        "{wifi}"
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

#[tokio::test]
async fn a_clock_set_back_stops_no_log() {
    let r = rig(1).await;
    *r.stations.0.lock().unwrap() = vec![station(1, 1)];
    let restart = "kern.err kernel: ieee80211 phy1: Hardware restart was requested";
    // a run before this one: its last line's time is where this one starts
    write(
        &r.root,
        STATE,
        &json!({ "/root/milkflint-logs/system.log": T0 * 1000 }).to_string(),
    );
    let all = args("persist=1 wifi=1 channel=0 mu=0 counters=1 dns=1 interval=60");
    let mut k = keeper(&r, FakeRunner::new(), all).await;
    k.on_log_line(&line(1, 0, restart));
    let hour = 3600;
    r.clock.set_wall(T0 - hour);
    k.tick().await;
    let at = |ms: u32, rest: &str| {
        format!(
            "Sun Dec 31 23:00:00 2028 [{}.{ms:03}] {rest}",
            T0 - hour + 1
        )
        .into_bytes()
    };
    k.on_log_line(&at(0, "user.info a: an hour back"));
    k.on_log_line(&at(1, "user.notice kernel: eth1: Link is Down"));
    k.on_log_line(&at(
        2,
        "daemon.info dnsmasq[1]: 7 192.168.1.110/5 query[A] a.example from 192.168.1.110",
    ));
    k.on_log_line(&at(
        900,
        "daemon.info dnsmasq[1]: 7 192.168.1.110/5 reply a.example is 1.2.3.4",
    ));
    let system = read(&r.root, "/root/milkflint-logs/system.log");
    assert!(system.contains("a: an hour back"), "{system}");
    let debug = read(&r.root, "/root/milkflint-logs/debug.log");
    assert!(
        debug.contains("SYSLOG user.notice kernel: eth1: Link is Down"),
        "{debug}"
    );
    let dns = read(&r.root, "/root/milkflint-logs/dns.log");
    assert!(dns.contains("slow: a.example"), "{dns}");
    // the firmware's two minutes are two minutes, not an hour and two
    r.clock.advance(Duration::from_secs(121));
    k.tick().await;
    let wifi = read(&r.root, "/root/milkflint-logs/wifi.log");
    assert!(wifi.contains("pixel-8: -40 dBm"), "{wifi}");
}

/// With only the system log kept nothing is sampled, so nothing but its
/// lines tell that the clock was set back.
#[tokio::test]
async fn a_clock_set_back_doesnt_stop_the_system_log_alone() {
    let r = rig(0).await;
    let log = "/root/milkflint-logs/system.log";
    let only = args("persist=1 wifi=0");
    // the run before this one was before the clock went back an hour ...
    write(&r.root, log, "");
    write(
        &r.root,
        STATE,
        &json!({ log: (T0 + 3600) * 1000 }).to_string(),
    );
    let mut k = keeper(&r, FakeRunner::new(), only).await;
    k.on_log_line(&line(1, 5, "user.info a: one"));
    // ... and it goes back another one while this runs
    r.clock.set_wall(T0 - 3600);
    let at = |ms: u32, rest: &str| {
        format!("Sun Dec 31 23:00:00 2028 [{}.{ms:03}] {rest}", T0 - 3600).into_bytes()
    };
    k.on_log_line(&at(0, "user.info a: two"));
    k.on_log_line(&at(700, "user.info a: three"));
    let system = read(&r.root, log);
    let kept: Vec<_> = system
        .lines()
        .filter_map(|l| l.rsplit(' ').next())
        .collect();
    assert_eq!(kept, ["one", "two", "three"]);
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

/// A runner whose programs take `delay` (the kernel's network lock held),
/// and whose logread runs until there's a file `stop`.
#[derive(Debug, Clone)]
struct Slow {
    inner: FakeRunner,
    delay: Arc<Mutex<Duration>>,
    stop: std::path::PathBuf,
}

impl Slow {
    fn by(delay: Duration) -> Self {
        Self {
            inner: FakeRunner::new()
                .answer("/usr/libexec/milkflint/ports wan", Output::ok("eth1\n")),
            delay: Arc::new(Mutex::new(delay)),
            stop: std::path::PathBuf::new(),
        }
    }
}

impl milkflint_sys::Runner for Slow {
    async fn run(&self, cmd: milkflint_sys::Cmd) -> std::io::Result<Output> {
        if !cmd.display().contains("ports") {
            let delay = *self.delay.lock().unwrap();
            tokio::time::sleep(delay).await;
        }
        self.inner.run(cmd).await
    }

    fn lines(&self, cmd: milkflint_sys::Cmd) -> std::io::Result<milkflint_sys::Lines> {
        self.inner.lines(cmd)
    }

    fn raw_lines(&self, _: milkflint_sys::Cmd) -> std::io::Result<milkflint_sys::RawLines> {
        let wait = r#"while [ ! -e "$0" ]; do sleep 0.05; done"#;
        let sh = milkflint_sys::Cmd::new("/bin/sh").args(["-c", wait]);
        milkflint_sys::SystemRunner.raw_lines(sh.arg(self.stop.as_os_str()))
    }

    fn start(&self, cmd: milkflint_sys::Cmd) -> std::io::Result<()> {
        self.inner.start(cmd)
    }
}

#[tokio::test]
async fn a_stuck_tc_stops_the_next_job_and_is_said_once() {
    let r = rig(0).await;
    let slow = Slow::by(Duration::from_millis(1200));
    let mut k = Keeper::start(env(&r, slow), args("wifi=0 counters=1 interval=10")).await;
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

/// For how long, whatever the time servers did to the clock meanwhile.
#[tokio::test]
async fn how_long_tc_was_stuck() {
    let r = rig(0).await;
    let slow = Slow::by(Duration::from_millis(100));
    let mut k = Keeper::start(env(&r, slow.clone()), args("wifi=0 counters=1")).await;
    let job = || vec![("queues".to_owned(), milkflint_sys::Cmd::new("/sbin/tc"))];
    assert_eq!(k.bounded(job(), 1).await, None);
    r.clock.advance(Duration::from_secs(90));
    r.clock.set_wall(T0 - 3600);
    tokio::time::sleep(Duration::from_millis(200)).await;
    *slow.delay.lock().unwrap() = Duration::ZERO;
    assert!(k.bounded(job(), 1000).await.is_some());
    let debug = read(&r.root, DEBUG);
    let again = debug.lines().last().unwrap();
    assert!(
        again.ends_with("tc and ethtool answer again, after 1m 30s"),
        "{debug}"
    );
}

const DEBUG: &str = "/tmp/milkflint-logs/debug.log";
const WIFI: &str = "/tmp/milkflint-logs/wifi.log";

/// The lines a log got since `seen`, without their time.
fn since(root: &Root, log: &str, seen: &mut usize) -> Vec<String> {
    let all = bodies(&read(root, log));
    let new = all.get(*seen..).unwrap_or_default().to_vec();
    *seen = all.len();
    new
}

/// netifd's `status` of wan and wan6 and procd's list, as the test says
/// (`{ "wan": …, "service": { "<name>": … } }`); a `null` isn't answered.
fn daemons(said: &Arc<Mutex<Value>>) -> Vec<Object> {
    const NAME: &[(&str, ArgType)] = &[("name", ArgType::String)];
    fn answered(v: Value) -> Result<Value, HandlerError> {
        if v.is_null() {
            return Err(HandlerError::new(Status::UnknownError, "not now"));
        }
        Ok(v)
    }
    let status = |wan: &'static str| {
        let said = Arc::clone(said);
        Object::new(format!("network.interface.{wan}")).method(
            "status",
            NO_ARGS,
            move |_: Call, (): ()| std::future::ready(answered(said.lock().unwrap()[wan].clone())),
        )
    };
    let procd = Arc::clone(said);
    let list = move |_: Call, a: Value| {
        let name = a["name"].as_str().unwrap_or_default().to_owned();
        let service = procd.lock().unwrap()["service"][&name].clone();
        std::future::ready(answered(service).map(|s| json!({ name: s })))
    };
    vec![
        status("wan"),
        status("wan6"),
        Object::new("service").method("list", NAME, list),
    ]
}

#[tokio::test]
async fn what_changed_since_the_last_minute() {
    let r = proc_rig().await;
    let one = |name: &str, running: bool, pid: u32| json!({ "instances": { name: { "running": running, "pid": pid } } });
    let said = Arc::new(Mutex::new(json!({
        "wan": { "up": true, "uptime": 4000 },
        "service": {
            "network": one("instance1", true, 10),
            "wpad": one("hostapd", true, 20),
            "dnsmasq": one("cfg1", false, 0),
        },
    })));
    let _daemons = bus(&r.fake, daemons(&said)).await;
    let link = |speed: &str| Output::ok(format!("\tSpeed: {speed}\n\tDuplex: Full\n"));
    let runner = FakeRunner::new()
        .answer("/usr/sbin/ethtool eth1", link("1000Mb/s"))
        .answer("/usr/sbin/ethtool eth1", link("100Mb/s"));
    let mut k = keeper(&r, runner, args("wifi=0 counters=1 interval=60")).await;
    let mut seen = 1;
    let mut minute = async || {
        r.clock.advance(Duration::from_secs(60));
        k.tick().await;
        let mut lines = since(&r.root, DEBUG, &mut seen);
        // the load, CAKE and the packets have their own tests
        lines.retain(|l| !["cpu: ", "cake: ", "pkt/s: "].iter().any(|w| l.contains(w)));
        lines
    };
    assert_eq!(
        minute().await,
        [
            "daemon.info counters: res: MemAvailable 390.6 MB; eth1 1000Mb/s Full, carrier changes 2, tx timeouts 0; wan up 1h 06m",
            "daemon.info counters: services: dnsmasq/cfg1 not running, netifd pid 10, hostapd pid 20",
        ]
    );

    write(&r.root, "/sys/class/net/eth1/carrier_changes", "4\n");
    write(&r.root, "/sys/class/net/eth1/queues/tx-0/tx_timeout", "2\n");
    *said.lock().unwrap() = json!({
        "wan": { "up": false },
        "wan6": { "up": true, "uptime": 5 },
        "service": {
            "network": one("instance1", true, 11),
            "wpad": one("hostapd", false, 0),
            "dnsmasq": one("cfg1", true, 30),
            "dnsproxy": one("instance1", true, 40),
        },
    });
    assert_eq!(
        minute().await,
        [
            "daemon.info counters: res: MemAvailable 390.6 MB; eth1 100Mb/s Full, carrier changes 4, tx timeouts 2; wan down, wan6 up 0m 05s",
            "daemon.warn counters: LINK eth1 carrier changes 2 -> 4 (the WAN cable's link went down and up)",
            "daemon.warn counters: LINK eth1 1000Mb/s Full -> 100Mb/s Full",
            "daemon.warn counters: TX TIMEOUT eth1 +2 (the kernel found a transmit queue stuck and reset it)",
            "daemon.warn counters: WAN wan down (was up 1h 06m)",
            "daemon.warn counters: RESTART netifd: pid 10 -> 11",
            "daemon.warn counters: STOPPED hostapd (was pid 20)",
            "daemon.warn counters: RESTART dnsmasq/cfg1: running again, pid 30",
            "daemon.warn counters: RESTART dnsproxy: started, pid 40",
        ]
    );

    write(&r.root, "/sys/class/net/eth1/queues/tx-0/tx_timeout", "?\n");
    *said.lock().unwrap() = json!({
        "wan": { "up": true, "uptime": 7 },
        "wan6": { "up": true, "uptime": 3 },
        "service": {
            "network": one("instance1", true, 11),
            "dnsmasq": one("cfg1", true, 30),
            // procd still knows it, with nothing to run
            "dnsproxy": {},
        },
    });
    assert_eq!(
        minute().await,
        [
            "daemon.info counters: res: MemAvailable 390.6 MB; eth1 ?, carrier changes 4, tx timeouts NaN; wan up 0m 07s, wan6 up 0m 03s",
            "daemon.warn counters: WAN wan up",
            "daemon.warn counters: WAN wan6 connected again, up 0m 03s (was up 0m 05s)",
            "daemon.warn counters: STOPPED dnsproxy: gone (was pid 40)",
        ]
    );

    // neither answers: what they said last still counts
    *said.lock().unwrap() = json!({});
    assert_eq!(
        minute().await,
        [
            "daemon.info counters: res: MemAvailable 390.6 MB; eth1 ?, carrier changes 4, tx timeouts NaN; wan up 0m 07s, wan6 up 0m 03s"
        ]
    );
}

#[tokio::test]
async fn a_device_that_stopped_gets_a_snapshot_once_a_minute() {
    let r = proc_rig().await;
    let queue = |n: u32, file: &str, text: &str| {
        let dir = format!("/sys/class/net/eth1/queues/tx-{n}/byte_queue_limits");
        write(&r.root, &format!("{dir}/{file}"), text);
    };
    queue(10, "inflight", "100\n");
    queue(2, "inflight", "5\n");
    queue(2, "limit", "10\n");
    let dropped = |n: u32| {
        let row = format!("00000010 0000000{n} 00000000 0 0 0 0 0 0 0 0 00000000 00000000\n");
        write(&r.root, "/proc/net/softnet_stat", &row);
        let row = format!("CPU0\n120: {n}00 GICv3 229 Level 15100000.ethernet\n");
        write(&r.root, "/proc/interrupts", &row);
    };
    dropped(1);
    write(
        &r.root,
        "/sys/kernel/debug/ieee80211/phy1/mt76/xmit-queues",
        "     queue | hw-queued |      head |      tail |\n      MAIN |         0 |        12 |        12 |\n",
    );
    let cake = json!([
        { "kind": "cake_mq", "handle": "1:", "root": true },
        { "kind": "cake", "handle": "0:", "parent": "1:1" },
        { "kind": "cake", "handle": "0:", "parent": "1:2" },
    ]);
    let runner = FakeRunner::new().answer(
        "/sbin/tc -s -j qdisc show dev eth1",
        Output::ok(cake.to_string()),
    );
    let all = args("wifi=1 channel=0 mu=0 rrm=0 net=0 counters=1 snapshot=1 interval=10");
    let mut k = keeper(&r, runner, all).await;
    let mut hears_nothing = async |n: u32, rxp: u64| {
        dropped(n);
        *r.stations.0.lock().unwrap() = vec![station(100, rxp)];
        r.clock.advance(Duration::from_secs(10));
        k.tick().await;
        read(&r.root, DEBUG)
            .matches("warn snapshot: ---- NO TX: phy1-ap0 02:00:00:00:02:00 pixel-8 ----")
            .count()
    };
    assert_eq!(hears_nothing(1, 100).await, 0);
    assert_eq!(hears_nothing(4, 200).await, 1);
    let debug = bodies(&read(&r.root, DEBUG));
    for want in [
        "daemon.warn counters: cpu: ; irq/s ethernet 30; threads all under 1%; softnet cpu0 dropped +3",
        "daemon.info snapshot: softnet (since boot): cpu0 0/s, dropped 4, squeezed 0, backlog 0",
        "daemon.info snapshot: tc eth1 cake_mq 1: root, sent 0 B 0 pkts, dropped 0, overlimits 0, requeues 0, backlog 0 B 0p",
        "daemon.info snapshot: tc eth1: 2 more CAKE queues, empty",
        "daemon.info snapshot: bql eth1: tx-0 1514 of 3028 B, tx-2 5 of 10 B, tx-10 100 of ? B; tx timeouts 0",
        "daemon.info snapshot: phy1 xmit-queues, queued (head/tail): MAIN 0 (12/12)",
        "daemon.warn snapshot: device phy1-ap0 02:00:00:00:02:00 pixel-8: -40 dBm, tx 0 pkts 0 B (0 retries, 0 fail), rx 100 pkts 9 KB, NO TX, idle 20 ms, 866/195 Mbit/s",
    ] {
        assert!(debug.iter().any(|l| l == want), "{want}\n{debug:#?}");
    }
    let wifi = read(&r.root, WIFI);
    assert!(
        wifi.contains("a snapshot is in the debug log") && wifi.contains(", NO TX, idle 20 ms"),
        "{wifi}"
    );
    // it goes on: not again within the minute
    for n in 3..8 {
        assert_eq!(hears_nothing(4, n * 100).await, 1, "{n}");
    }
    assert_eq!(hears_nothing(4, 800).await, 2);
}

/// tc held up by the kernel's network lock, no ubusd, and the internet
/// lost: the snapshot says what it can.
#[tokio::test(start_paused = true)]
async fn a_snapshot_with_nothing_answering() {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::at(dir.path());
    write(&root, "/etc/TZ", "UTC0\n");
    let clock = FakeClock::new(T0);
    let slow = Slow::by(Duration::from_millis(1500));
    let env = Env {
        host: Host::new(root.clone(), slow.clone(), clock.clone()),
        bus: Bus::start_at("/none", Vec::new()),
        stations: Arc::<Stations>::default(),
        measure: Duration::from_secs(1),
    };
    let mut k = Keeper::start(env, args("wifi=0 counters=1 snapshot=1 interval=60")).await;
    let lost =
        json!({ "samples": [ { "t": T0 + 5, "gateway": null, "internet": null, "dns": null } ] });
    write(&root, super::NETQUALITY, &lost.to_string());
    clock.advance(Duration::from_secs(60));
    // a runaway program in the second the load is measured over
    let ran = |ticks: u32| {
        let stat = format!("77 (tcpdump) R 1 0 0 0 -1 0 0 0 0 0 {ticks} 0 0 0\n");
        write(&root, "/proc/77/stat", &stat);
    };
    ran(5);
    tokio::join!(k.tick(), async {
        // tc's two seconds, then half of that one
        tokio::time::sleep(Duration::from_millis(2500)).await;
        ran(55);
        clock.advance(Duration::from_secs(1));
    });
    let debug = bodies(&read(&root, DEBUG));
    for want in [
        "daemon.warn counters: RTNL tc and ethtool haven't answered within 2 s: the kernel's network lock may be stuck (no CAKE numbers until they do)",
        "daemon.warn snapshot: ---- net: gateway lost 1/1, internet lost 1/1, dns lost 1/1 ----",
        "daemon.warn snapshot: tc and ethtool didn't answer: the kernel's network lock (rtnl) may be stuck",
        "daemon.info snapshot: busiest (1 s): tcpdump 50%",
        "daemon.info snapshot: bql eth1: nothing in flight; tx timeouts 0",
        "daemon.info snapshot: devices: none",
        "daemon.info snapshot: wan: ; no default route",
        "daemon.info snapshot: ---- end of snapshot ----",
    ] {
        assert!(debug.iter().any(|l| l == want), "{want}\n{debug:#?}");
    }

    // the lock is free again
    tokio::time::sleep(Duration::from_secs(5)).await;
    *slow.delay.lock().unwrap() = Duration::ZERO;
    clock.advance(Duration::from_secs(89));
    k.tick().await;
    let debug = read(&root, DEBUG);
    assert!(
        debug.contains("RTNL tc and ethtool answer again, after 1m 30s"),
        "{debug}"
    );

    // stopped while they're held up: the rest of the job isn't run
    *slow.delay.lock().unwrap() = Duration::from_millis(1500);
    k.tick().await;
    let asked = slow.inner.seen().len();
    drop(k);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(slow.inner.seen().len(), asked);
}

#[tokio::test]
async fn the_radios_once_a_minute() {
    let r = rig(0).await;
    *r.stations.0.lock().unwrap() = vec![station(100, 100)];
    // an access point the kernel says nothing about, two that aren't there
    // any more, and a name that's no interface's
    let bare = |name: &str| Object::new(name);
    let _others = bus(
        &r.fake,
        vec![
            bare("hostapd.phy2-ap0"),
            bare("hostapd.phy3-ap0"),
            bare("hostapd.phy9-ap0"),
            bare("hostapd.a/b"),
        ],
    )
    .await;
    write(&r.root, "/sys/class/net/phy2-ap0/phy80211/name", "phy2\n");
    write(&r.root, "/sys/class/net/phy2-ap0/ifindex", "11\n");
    write(&r.root, "/sys/class/net/phy3-ap0/phy80211/name", "phy3\n");
    let debugfs = "/sys/kernel/debug/ieee80211/phy1";
    write(
        &r.root,
        &format!("{debugfs}/netdev:phy1-ap0/stations/02:00:00:00:02:00/ps"),
        "dozing 1\nsince_ms 2500\ndozes 7\ndozing_ms 900\n",
    );
    write(
        &r.root,
        &format!("{debugfs}/mt76/twt_stats"),
        "  id | flow\n   1 | x\n",
    );
    let mu = |n: u32| Output::ok(format!("NIC statistics:\n     dl_he_2ru_cnt: {n}\n"));
    let iw = "/usr/sbin/iw dev phy1-ap0 survey dump";
    let ethtool = "/usr/sbin/ethtool -S phy1-ap0";
    let runner = FakeRunner::new()
        .answer(iw, survey(1000, 100))
        .answer(ethtool, mu(1))
        .answer(iw, survey(61_000, 6100))
        .answer(ethtool, mu(6));
    let mut k = keeper(&r, runner, args("wifi=1 rrm=0 net=0 interval=60")).await;
    let mut seen = 1;
    let mut minute = async || {
        r.clock.advance(Duration::from_secs(60));
        k.tick().await;
        let mut lines = since(&r.root, WIFI, &mut seen);
        lines.sort();
        lines
    };
    assert_eq!(
        minute().await,
        [
            "daemon.info wifi-stats: phy1-ap0 02:00:00:00:02:00 pixel-8: -40 dBm, idle 20 ms, 866/195 Mbit/s, dozing for 2.5 s, first sample",
            "daemon.info wifi-stats: phy1-ap0: 1 TWT agreement (devices that sleep on a schedule)",
            "daemon.info wifi-stats: phy1-ap0: 5 GHz ch 36, 1 device, queued 1.2 ms",
            "daemon.info wifi-stats: phy2-ap0: 2.4 GHz ch ?, 0 devices",
            "daemon.info wifi-stats: phy3-ap0: 2.4 GHz ch ?, 0 devices",
        ]
    );
    write(
        &r.root,
        &format!("{debugfs}/mt76/twt_stats"),
        "  id | flow\n   1 | x\n   2 | y\n",
    );
    r.stations.0.lock().unwrap().clear();
    assert_eq!(
        minute().await,
        [
            "daemon.info wifi-stats: phy1-ap0 in the last minute: DL OFDMA 5 PPDUs, DL MU-MIMO 0, UL OFDMA 0 (triggered), UL MU-MIMO 0; beamformed 0 PPDUs, 0 feedback reports",
            "daemon.info wifi-stats: phy1-ap0: 2 TWT agreements (devices that sleep on a schedule)",
            "daemon.info wifi-stats: phy1-ap0: 5 GHz ch 36, 0 devices, noise -92 dBm, queued 1.2 ms",
            "daemon.info wifi-stats: phy1-ap0: channel busy 10% in 60 s: we sent 0%, heard 0%, other energy 10%",
            "daemon.info wifi-stats: phy2-ap0: 2.4 GHz ch ?, 0 devices",
            "daemon.info wifi-stats: phy3-ap0: 2.4 GHz ch ?, 0 devices",
        ]
    );
}

#[tokio::test]
async fn a_device_having_a_hard_time_is_asked_once_a_minute() {
    // it answers beacon requests only (its RM caps' bit 6)
    let r = rig(0x40).await;
    let mut k = keeper(
        &r,
        FakeRunner::new(),
        args("wifi=1 channel=0 mu=0 net=0 interval=10"),
    )
    .await;
    for n in 1..=9 {
        let mut s = station(n * 100, n * 100);
        s.tx_failed = Some(n * 6);
        *r.stations.0.lock().unwrap() = vec![s];
        r.clock.advance(Duration::from_secs(10));
        k.tick().await;
    }
    let wifi = read(&r.root, WIFI);
    let asked = "phy1-ap0 02:00:00:00:02:00 pixel-8: asked how it hears us (6 failed)";
    assert_eq!(wifi.matches(asked).count(), 2, "{wifi}");
    let request = json!({
        "addr": "02:00:00:00:02:00", "mode": 2, "op_class": 0,
        "channel": 255, "duration": 0, "bssid": "02:00:00:00:01:00",
    });
    let want = ("rrm_beacon_req".to_owned(), request);
    assert_eq!(*r.calls.lock().unwrap(), [want.clone(), want]);
}

/// Phones come back with another address, and guests don't come back: what's
/// kept of a device goes ten minutes after it was last asked.
#[tokio::test]
async fn devices_that_left_are_forgotten() {
    let r = rig(1).await;
    let mut k = keeper(
        &r,
        FakeRunner::new(),
        args("wifi=1 channel=0 mu=0 net=0 interval=10"),
    )
    .await;
    let kept = |k: &Keeper<FakeRunner>| (k.rrm.asked.len(), k.signals.len(), k.homes.len());
    for n in 1..=2 {
        *r.stations.0.lock().unwrap() = vec![station(n * 100, n * 100)];
        r.clock.advance(Duration::from_secs(10));
        k.tick().await;
    }
    assert_eq!(kept(&k), (1, 1, 1));
    // then another one every ten seconds
    for n in 0..65 {
        if n == 40 {
            // (what it answers may still come)
            assert!(k.homes.contains_key("02:00:00:00:02:00"));
        }
        let mut s = station(1, 1);
        s.mac = format!("02:00:00:00:03:{n:02x}");
        *r.stations.0.lock().unwrap() = vec![s];
        r.clock.advance(Duration::from_secs(10));
        k.tick().await;
    }
    // those of the last minute
    assert_eq!(kept(&k), (0, 1, 1));
}

#[tokio::test]
async fn reports_that_say_little() {
    let r = rig(0).await;
    let mut k = keeper(
        &r,
        FakeRunner::new(),
        args("wifi=1 channel=0 mu=0 net=0 interval=10"),
    )
    .await;
    k.rrm.events = vec![
        json!({ "rcpi": 112 }),
        json!({ "address": "", "rcpi": 112 }),
        json!({ "address": "02:00:00:00:02:99", "rcpi": 112, "rsni": 255 }),
        json!({ "address": "02:00:00:00:02:98" }),
    ];
    // one that has left since it was asked
    let asked = (i64::try_from(T0).unwrap(), "phy2-ap0".to_owned());
    drop(k.rrm.asked.insert("02:00:00:00:02:98".to_owned(), asked));
    k.on_log_line(&line(
        1,
        0,
        "daemon.notice hostapd: phy1-ap0: BEACON-RESP-RX cut off",
    ));
    r.clock.advance(Duration::from_secs(10));
    k.tick().await;
    let wifi = read(&r.root, WIFI);
    let said: Vec<&str> = wifi.lines().filter(|l| l.contains("wifi-stats")).collect();
    assert_eq!(
        bodies(&said.join("\n")),
        [
            "daemon.info wifi-stats: phy1-ap0: 5 GHz ch 36, 0 devices, queued 1.2 ms",
            "daemon.info wifi-stats: ? 02:00:00:00:02:99: says it hears us at -54.0 dBm (link measurement)",
            "daemon.info wifi-stats: phy2-ap0 02:00:00:00:02:98: says it hears us at an unmeasured level (link measurement)",
        ]
    );
}

/// A device's scan table can have a network several times over.
#[tokio::test]
async fn a_beacon_report_that_repeats_is_said_once_a_sample() {
    let r = rig(0).await;
    let mut k = keeper(&r, FakeRunner::new(), args("wifi=1 interval=10")).await;
    let report = |mac: &str, level: &str, last: &str| {
        let zeros = "00".repeat(11);
        format!(
            "daemon.notice hostapd: phy1-ap0: BEACON-RESP-RX {mac} 1 00 \
             5124{zeros}{level}501122334455{last}0000"
        )
    };
    let (one, two) = ("02:00:00:00:02:98", "02:00:00:00:02:99");
    let mut at = 0;
    let mut sample = |k: &mut Keeper<_>, reports: &[String]| {
        for l in reports {
            at += 1;
            k.on_log_line(&line(at, 0, l));
        }
        k.rrm_replies();
    };
    // the same again, then another network, another level, another device
    let same = report(one, "c8", "66");
    let first = [
        same.clone(),
        same.clone(),
        report(one, "c8", "67"),
        report(one, "78", "66"),
        same.clone(),
        report(two, "c8", "66"),
    ];
    sample(&mut k, &first);
    sample(&mut k, &[same]);
    let wifi = read(&r.root, WIFI);
    let said: Vec<_> = wifi.lines().filter(|l| l.contains("wifi-stats")).collect();
    let line = |mac: &str, last: &str, level: &str| {
        format!(
            "daemon.info wifi-stats: phy1-ap0 {mac}: its scan table has 11:22:33:44:55:{last} \
             on ch 36 at {level} dBm, SNR 30.0 dB (beacon report)"
        )
    };
    assert_eq!(
        bodies(&said.join("\n")),
        [
            line(one, "66", "-10.0"),
            line(one, "67", "-10.0"),
            line(one, "66", "-50.0"),
            line(two, "66", "-10.0"),
            line(one, "66", "-10.0"),
        ]
    );
    assert_eq!(wifi.matches("BEACON-RESP-RX").count(), 7, "hostapd's stay");
}

/// So many reports are kept until a sample, and repeats aren't among them:
/// two thousand of one don't lose another device's.
#[tokio::test]
async fn beacon_reports_that_repeat_take_no_others_place() {
    let r = rig(0).await;
    let mut k = keeper(&r, FakeRunner::new(), args("wifi=1 interval=10")).await;
    // the token goes up, and isn't said
    let report = |mac: &str, token: usize, channel: usize| {
        let body = format!(
            "51{:02x}{}c850{channel:012x}0000",
            channel % 256,
            "00".repeat(11)
        );
        format!("daemon.notice hostapd: phy1-ap0: BEACON-RESP-RX {mac} {token} 00 {body}")
    };
    let (one, two) = ("02:00:00:00:02:98", "02:00:00:00:02:99");
    let mut at = 0;
    let mut hear = |k: &mut Keeper<_>, l: &str| {
        at += 1;
        k.on_log_line(&line(at, 0, l));
    };
    for token in 1..=2000 {
        hear(&mut k, &report(one, token, 36));
    }
    hear(&mut k, &report(two, 1, 36));
    k.rrm_replies();
    let said = || {
        let wifi = read(&r.root, WIFI);
        let of = |mac: &str| {
            let who = format!("wifi-stats: phy1-ap0 {mac}: its scan table");
            wifi.lines().filter(|l| l.contains(&who)).count()
        };
        (of(one), of(two))
    };
    assert_eq!(said(), (1, 1));
    // no more than 1,024 that differ
    for network in 0..1100 {
        hear(&mut k, &report(one, 1, network));
    }
    hear(&mut k, &report(two, 1, 36));
    k.rrm_replies();
    assert_eq!(said(), (1025, 1));
}

#[tokio::test]
async fn logs_that_cant_be_written_start_again_when_they_can() {
    let r = rig(0).await;
    let folder = "/root/milkflint-logs";
    // a file where the logs' folder should be, a folder where the state is
    write(&r.root, folder, "");
    std::fs::create_dir_all(r.root.path(STATE)).unwrap();
    let mut k = keeper(&r, FakeRunner::new(), args("persist=1 wifi=0")).await;
    k.on_log_line(&line(1, 0, "user.info a: lost"));
    r.clock.advance(Duration::from_secs(2));
    k.on_log_line(&line(2, 0, "user.info a: lost too"));
    std::fs::remove_file(r.root.path(folder)).unwrap();
    std::fs::create_dir(r.root.path(folder)).unwrap();
    std::fs::remove_dir(r.root.path(STATE)).unwrap();
    k.on_log_line(&line(3, 7, "user.info a: kept"));
    drop(k);
    let log = format!("{folder}/system.log");
    assert_eq!(
        read(&r.root, &log),
        "Mon Jan  1 00:00:00 2029 user.info a: kept\n"
    );
    let state: Value = serde_json::from_str(&read(&r.root, STATE)).unwrap();
    assert_eq!(state, json!({ log: (T0 + 3) * 1000 + 7 }));
}

/// The file that keeps others off the firmware can't be written: the log
/// still says it's in trouble, and stays off it itself.
#[tokio::test]
async fn firmware_trouble_nobody_can_be_told_about() {
    let r = rig(0).await;
    std::fs::create_dir_all(r.root.path(milkflint_sys::wifi_quiet::FILE)).unwrap();
    *r.stations.0.lock().unwrap() = vec![station(1, 1)];
    let mut k = keeper(&r, FakeRunner::new(), args("wifi=1 interval=10")).await;
    k.on_log_line(&line(
        1,
        0,
        "kern.err kernel: mt7915e 0000:01:00.0: chip full reset",
    ));
    r.clock.advance(Duration::from_secs(10));
    k.tick().await;
    let wifi = read(&r.root, WIFI);
    assert!(
        wifi.contains("the Wi-Fi firmware is in trouble (chip full reset)"),
        "{wifi}"
    );
    assert!(!wifi.contains("pixel-8"), "{wifi}");
}

#[tokio::test]
async fn a_gateway_that_never_answers_is_said_in_both_logs() {
    let r = rig(0).await;
    let quiet = json!({ "targets": { "gateway": "10.0.2.2" }, "gateway_answers": false,
        "samples": [ { "t": T0 + 5, "gateway": null, "internet": 3, "dns": 4 } ] });
    write(&r.root, super::NETQUALITY, &quiet.to_string());
    for (settings, logs) in [
        ("wifi=1 net=1 counters=1", [WIFI, DEBUG]),
        ("wifi=1 net=1", [WIFI, WIFI]),
        ("counters=1", [DEBUG, DEBUG]),
    ] {
        drop(std::fs::remove_file(r.root.path(WIFI)));
        drop(std::fs::remove_file(r.root.path(DEBUG)));
        let mut k = keeper(&r, FakeRunner::new(), args(settings)).await;
        k.tick().await;
        for log in logs {
            let text = read(&r.root, log);
            assert!(
                text.contains("net: gateway 10.0.2.2: no ping reply")
                    && text.contains("net: internet 3.0 ms, dns 4.0 ms"),
                "{settings}: {text}"
            );
        }
        let made = [WIFI, DEBUG].iter().filter(|l| r.root.exists(l)).count();
        assert_eq!(made, if logs[0] == logs[1] { 1 } else { 2 });
    }
}

#[tokio::test]
async fn the_old_keepers_programs_are_stopped() {
    let r = rig(0).await;
    write(&r.root, super::RRM_PID, "123 124\nx 125 126");
    write(&r.root, super::RRM_EVENTS, "{}");
    for (pid, comm) in [(123, "ubus\n"), (124, "awk\n"), (125, "sshd\n")] {
        write(&r.root, &format!("/proc/{pid}/comm"), comm);
    }
    let runner = FakeRunner::new();
    drop(keeper(&r, runner.clone(), args("wifi=0")).await);
    let run: Vec<String> = runner
        .seen()
        .iter()
        .map(milkflint_sys::Cmd::display)
        .collect();
    assert_eq!(
        run,
        [
            "/usr/libexec/milkflint/ports wan",
            "/bin/kill 123",
            "/bin/kill 124"
        ]
    );
    assert!(!r.root.exists(super::RRM_PID) && !r.root.exists(super::RRM_EVENTS));
}

/// `runner`'s programs, and no files.
fn nowhere(runner: FakeRunner) -> Host<FakeRunner> {
    Host::new(Root::at("/none"), runner, FakeClock::new(T0))
}

#[tokio::test]
async fn the_wan_port_is_eth1_unless_the_board_says() {
    let said = |out: Output| async {
        let runner = FakeRunner::new().answer("/usr/libexec/milkflint/ports wan", out);
        super::wan_port(&nowhere(runner)).await
    };
    assert_eq!(said(Output::ok(" lan1_2-x\n")).await, "lan1_2-x");
    assert_eq!(said(Output::ok("lan1 lan2\n")).await, "eth1");
    assert_eq!(said(Output::ok("\n")).await, "eth1");
    assert_eq!(super::wan_port(&nowhere(FakeRunner::new())).await, "eth1");
}

#[tokio::test]
async fn runs_until_logread_stops() {
    let r = rig(0).await;
    let list = |a: &str| a.split(' ').map(str::to_owned).collect::<Vec<_>>();
    // no logread at all
    assert_eq!(
        super::run(env(&r, FakeRunner::new()), &list("persist=1")).await,
        1
    );
    let logread = "/sbin/logread -f -t -l 1000000";
    let one = String::from_utf8(line(1, 1, "user.info a: one")).unwrap();
    let two = String::from_utf8(line(1, 2, "user.info a: two")).unwrap();
    let runner = FakeRunner::new().stream(logread, &[&one, &two]);
    assert_eq!(super::run(env(&r, runner), &list("persist=1")).await, 1);
    let log = "/root/milkflint-logs/system.log";
    let system = bodies(&read(&r.root, log));
    assert_eq!(system[1..], ["user.info a: one", "user.info a: two"]);
    let state: Value = serde_json::from_str(&read(&r.root, STATE)).unwrap();
    assert_eq!(state, json!({ log: (T0 + 1) * 1000 + 2 }));
}

/// The loop itself: hostapd's reports as they come, and the samples.
#[tokio::test]
async fn samples_and_listens_while_logread_runs() {
    let r = rig(0).await;
    let runner = Slow {
        stop: r.root.path("/stop"),
        ..Slow::by(Duration::ZERO)
    };
    let list = ["wifi=1", "channel=0", "mu=0", "net=0", "interval=2"].map(str::to_owned);
    let env = env(&r, runner);
    let loop_ = tokio::spawn(async move { super::run(env, &list).await });
    let report = json!({ "address": "02:00:00:00:02:00", "rcpi": 112, "rsni": 255 });
    let heard = "02:00:00:00:02:00 pixel-8: says it hears us at -54.0 dBm (link measurement)";
    for _ in 0..200 {
        r.ap.notify("hostapd.phy1-ap0", "link-measurement-report", &report)
            .await
            .unwrap();
        if read(&r.root, WIFI).contains(heard) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    write(&r.root, "/stop", "");
    assert_eq!(loop_.await.unwrap(), 1);
    let wifi = read(&r.root, WIFI);
    assert!(wifi.contains(heard), "{wifi}");
}
