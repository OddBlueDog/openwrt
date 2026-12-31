#![allow(
    clippy::indexing_slicing,
    clippy::let_underscore_must_use,
    clippy::panic_in_result_fn,
    clippy::unwrap_used,
    reason = "test fixture assertions"
)]
use super::*;
use crate::priorities::{NFT, STATUS};
use crate::tests::write;
use milkflint_sys::{FakeClock, FakeRunner, Output};
use milkflint_ubus::testing::Served;
use std::fmt::Write as _;

#[tokio::test]
async fn failed_or_malformed_reads_are_distinct_from_no_cake() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    for (out, ok) in [
        (Output::ok("[]"), true),
        (Output::ok(r#"[{"dev":"lo","kind":"noqueue"}]"#), true),
        (Output::ok("garbage"), false),
        (Output::ok("[{}]"), false),
        (
            Output {
                code: Some(1),
                ..Output::ok("[]")
            },
            false,
        ),
        (
            Output {
                truncated: true,
                ..Output::ok("[]")
            },
            false,
        ),
    ] {
        let s = sys_with(
            Root::at(dir.path()),
            FakeRunner::new().answer("/sbin/tc", out),
        );
        let reply = s.sqm_status().await;
        assert_eq!(reply["qdiscs_ok"], ok);
        assert_eq!(reply["qdiscs"], json!([]));
        assert_eq!(s.runner.seen().len(), 1);
    }
    Ok(())
}

#[tokio::test]
async fn independent_worker_counter_and_kernel_evidence() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = Root::at(dir.path());
    for path in [
        "/sys/module/nf_conntrack/parameters",
        "/sys/module/sch_cake/parameters",
        "/var/run/milkflint",
    ] {
        std::fs::create_dir_all(root.path(path))?;
    }
    let flag = "/sys/module/nf_conntrack/parameters/dscp_learn";
    root.write_json(
        STATUS,
        &json!({"generation":"g", "classifier_state":"active","detector_state":"unavailable"}),
        0o600,
    )?;
    root.write_atomic(flag, b"Y\n", 0o600)?;
    root.write_atomic(
        "/sys/module/sch_cake/parameters/dscp_restore",
        b"0\n",
        0o600,
    )?;
    let table = "table inet mf_priorities { counter rule_2 { packets 0 bytes 0 } }";
    let s = sys_with(
        root,
        FakeRunner::new()
            .answer(NFT, Output::ok(table))
            .answer(NFT, Output::ok("table inet mf_priorities { }"))
            .answer(
                NFT,
                Output::ok("table inet mf_priorities { counter bad { packets 9 } }"),
            )
            .answer(
                NFT,
                Output {
                    truncated: true,
                    ..Output::ok(table)
                },
            )
            .answer(
                NFT,
                Output {
                    code: Some(1),
                    ..Output::ok(table)
                },
            ),
    );
    let state = s.priority_status().await;
    assert_eq!(state["counters_ok"], true);
    assert_eq!(state["hits"], json!({"rule_2":0}));
    assert_eq!(state["dscp_learn"], true);
    assert_eq!(state["dscp_restore"], false);
    assert_eq!(state["detector_state"], "unavailable");
    assert_eq!(state["generation"], "g");
    s.root.write_atomic(flag, b"yes please", 0o600)?;
    for ok in [true, false, false, false, false] {
        let reply = s.priority_status().await;
        assert_eq!(reply["counters_ok"], ok);
        assert_eq!(reply["hits"], json!({}));
        assert!(reply["dscp_learn"].is_null());
    }
    assert_eq!(s.runner.seen().len(), 6);
    Ok(())
}

#[test]
fn classifier_replacement_invalidates_a_read_but_a_new_detector_report_does_not() {
    let active = json!({"generation":"a", "classifier_state":"active","total":0});
    assert!(same_installation(
        &active,
        &json!({"generation":"a", "classifier_state":"active","total":13})
    ));
    assert!(!same_installation(
        &active,
        &json!({"generation":"b", "classifier_state":"active"})
    ));
    assert!(!same_installation(
        &active,
        &json!({"generation":null, "classifier_state":"uncertain"})
    ));
    assert!(!same_installation(&active, &json!({})));
    assert!(same_installation(&json!({"total":1}), &json!({"total":2})));
}

#[tokio::test]
async fn missing_status_and_parameters_never_confirm_an_installation() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let s = sys_with(Root::at(dir.path()), FakeRunner::new());
    let reply = s.priority_status().await;
    assert_eq!(reply["classifier_state"], "uncertain");
    assert_eq!(reply["counters_ok"], false);
    for key in ["dscp_learn", "dscp_restore"] {
        assert_eq!(reply.get(key), Some(&Value::Null));
    }
    Ok(())
}

#[derive(Debug)]
struct RacingRunner {
    root: Root,
    next_status: Value,
    output: Output,
}

impl Runner for RacingRunner {
    fn run(&self, _cmd: Cmd) -> impl Future<Output = std::io::Result<Output>> + Send {
        std::future::ready(
            self.root
                .write_json(STATUS, &self.next_status, 0o600)
                .map(|()| self.output.clone()),
        )
    }

    fn lines(&self, _cmd: Cmd) -> std::io::Result<milkflint_sys::Lines> {
        Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "test"))
    }

    fn raw_lines(&self, _cmd: Cmd) -> std::io::Result<milkflint_sys::RawLines> {
        Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "test"))
    }

    fn start(&self, _cmd: Cmd) -> std::io::Result<()> {
        Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "test"))
    }
}

#[tokio::test]
async fn mid_read_classifier_replacement_returns_newer_state_without_stale_counters()
-> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = Root::at(dir.path());
    std::fs::create_dir_all(root.path("/var/run/milkflint"))?;
    root.write_json(
        STATUS,
        &json!({"generation": "g1", "classifier_state": "active"}),
        0o600,
    )?;
    let s = sys_with(
        root.clone(),
        RacingRunner {
            root,
            next_status: json!({"generation": "g2", "classifier_state": "active"}),
            output: Output::ok(
                "table inet mf_priorities { counter rule_0 { packets 42 bytes 8400 } }",
            ),
        },
    );
    let reply = s.priority_status().await;
    assert_eq!(reply["generation"], "g2");
    assert_eq!(reply["classifier_state"], "active");
    assert_eq!(reply["counters_ok"], false);
    assert_eq!(reply["hits"], json!({}));
    assert_eq!(reply["bytes"], json!({}));
    Ok(())
}

/// The frame engine's five interrupts, each on the CPU given for it, and four
/// CPUs.
fn frame_engine(root: &Root, cpus: [&str; 5]) -> std::io::Result<()> {
    let mut text = String::from("           CPU0       CPU1       CPU2       CPU3\n");
    let gics = RING_GIC.iter().chain([&TX_GIC]);
    for ((irq, gic), cpu) in (100_i64..).zip(gics).zip(cpus) {
        let _: std::fmt::Result = writeln!(
            text,
            "{irq}:  7  1  0  0  GICv3 {gic} Level     15100000.ethernet"
        );
        let dir = root.path(format!("/proc/irq/{irq}"));
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("effective_affinity_list"), format!("{cpu}\n"))?;
        std::fs::write(dir.join("smp_affinity_list"), "0-3\n")?;
    }
    std::fs::write(root.path("/proc/interrupts"), text)?;
    std::fs::write(
        root.path("/proc/stat"),
        "cpu 1 0 0 1\ncpu0 1 0 0 1\ncpu1 1 0 0 1\ncpu2 1 0 0 1\ncpu3 1 0 0 1\n",
    )
}

fn napi_thread(root: &Root, id: u32, cpu: u32) -> std::io::Result<()> {
    let pid = id.saturating_add(400);
    let dir = root.path(format!("/proc/{pid}"));
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("comm"), format!("napi/mtk_eth-{id}\n"))?;
    std::fs::write(
        dir.join("stat"),
        format!(
            "{pid} (napi/mtk_eth-{id}) S 2 0 0 0 -1 0 0 0 0 0 3 4 0 0 20 0 1 0 1 0 0{}\n",
            " 0".repeat(20)
        ),
    )?;
    std::fs::write(
        dir.join("status"),
        format!("Name:\tx\nCpus_allowed_list:\t{cpu}\n"),
    )
}

fn sys(root: Root) -> Sys<FakeRunner> {
    sys_with(root, FakeRunner::new())
}

fn sys_with<R>(root: Root, runner: R) -> Sys<R> {
    Sys(Host::new(root, runner, FakeClock::new(NOW)))
}

const NOW: u64 = 1_700_000_000;

#[test]
fn network_work_without_ethernet_threads_is_where_its_interrupts_go() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = Root::at(dir.path());
    frame_engine(&root, ["0", "1", "2", "3", "0"])?;
    let queue = root.path("/sys/class/net/eth1/queues/rx-0");
    std::fs::create_dir_all(&queue)?;
    std::fs::write(queue.join("rps_cpus"), "e\n")?;
    let s = sys(root);
    assert_eq!(
        s.steering(Some("eth1")),
        json!({ "cpus": 4, "napi": [0, 1, 2, 3], "rps": [1, 2, 3] })
    );
    // all of them on one CPU (the RPS layout): listed once
    frame_engine(&s.root, ["0", "0", "0", "0", "0"])?;
    assert_eq!(s.steering(None)["napi"], json!([0]));
    // threads there are count, whatever the interrupts say
    napi_thread(&s.root, 6, 2)?;
    assert_eq!(s.steering(None)["napi"], json!([2]));
    Ok(())
}

#[test]
fn interrupts_cpus_fall_back_to_where_they_may_go() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = Root::at(dir.path());
    // no /proc/interrupts at all
    assert_eq!(ethernet_irq_cpus(&root), Vec::<u32>::new());
    frame_engine(&root, ["1", "1", "1", "1", "1"])?;
    assert_eq!(ethernet_irq_cpus(&root), [1]);
    // a kernel that says nothing effective, or doesn't have the file
    for irq in 100..105 {
        let file = root.path(format!("/proc/irq/{irq}/effective_affinity_list"));
        if irq % 2 == 0 {
            std::fs::write(file, "\n")?;
        } else {
            std::fs::remove_file(file)?;
        }
    }
    assert_eq!(ethernet_irq_cpus(&root), [0, 1, 2, 3]);
    // an Ethernet that isn't the frame engine's rings, and one of its other interrupts
    std::fs::write(
        root.path("/proc/interrupts"),
        "           CPU0       CPU1\n100:  1  1  GICv3 221 Level     mt7915e\n\
         101:  1  1  GICv3 228 Level     15100000.ethernet\n",
    )?;
    assert_eq!(ethernet_irq_cpus(&root), Vec::<u32>::new());
    Ok(())
}

#[tokio::test]
async fn the_pipeline_has_the_rings_with_and_without_threads() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = Root::at(dir.path());
    frame_engine(&root, ["0", "1", "2", "3", "0"])?;
    let s = sys(root);
    let v = s.pipeline().await;
    let rings = v["rings"].as_array().cloned().unwrap_or_default();
    assert_eq!(rings.len(), 4);
    for (n, ring) in rings.iter().enumerate() {
        assert_eq!(ring["irq"]["cpus"], json!([n]));
        assert_eq!(ring["irq"]["count"], 8);
        assert!(ring["thread"].is_null());
    }
    assert_eq!(v["tx"]["irq"]["cpus"], json!([0]));
    assert!(v["tx"]["thread"].is_null());
    assert_eq!(v["eth_threads"], json!([]));
    // threaded: send-done's thread is the lowest id, then the rings' in order
    for id in 5..10 {
        napi_thread(&s.root, id, id.saturating_sub(5) % 4)?;
    }
    let threaded = s.pipeline().await;
    assert_eq!(threaded["tx"]["thread"]["name"], "napi/mtk_eth-5");
    assert_eq!(threaded["rings"][3]["thread"]["name"], "napi/mtk_eth-9");
    assert_eq!(threaded["eth_threads"], json!([]));
    Ok(())
}

#[tokio::test]
async fn session_port_resolves_pppname_and_sqm_status_skips_non_wan_qdiscs() -> std::io::Result<()>
{
    let dir = tempfile::tempdir()?;
    let root = Root::at(dir.path());
    std::fs::create_dir_all(root.path("/etc/config"))?;
    std::fs::write(
        root.path("/etc/config/network"),
        "config interface 'mfwan_lan4'\n\toption proto 'pppoe'\n\toption device 'lan4.35'\n\toption pppname 'pppoe-mf4'\n",
    )?;
    std::fs::create_dir_all(root.path("/sys/class/net/pppoe-mf4"))?;
    std::fs::write(root.path("/sys/class/net/pppoe-mf4/type"), "512\n")?;
    std::fs::create_dir_all(root.path("/sys/class/net/lan4/queues/rx-0"))?;
    std::fs::write(root.path("/sys/class/net/lan4/queues/rx-0/rps_cpus"), "6\n")?;
    std::fs::create_dir_all(root.path("/sys/class/net/lan4.35/lower_lan4"))?;

    let tc_json = json!([
        { "kind": "cake", "dev": "br-net3" },
        { "kind": "cake", "dev": "wg_out" },
        { "kind": "cake", "dev": "ifb4pppoe-mf4" },
        { "kind": "cake", "dev": "pppoe-mf4" }
    ])
    .to_string();
    let s = sys_with(
        root.clone(),
        FakeRunner::new().answer("/sbin/tc -s -j qdisc show", Output::ok(tc_json)),
    );
    assert_eq!(s.session_port(Some("pppoe-mf4")), Some("lan4".to_owned()));
    let sqm = s.sqm_status().await;
    assert_eq!(sqm["qdiscs_ok"], true);
    assert_eq!(sqm["steering"]["rps"], json!([1, 2]));
    Ok(())
}

#[test]
fn a_process_whose_name_is_not_utf8_is_listed_too() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = Root::at(dir.path());
    let stat = b"77 (caf\xe9) S 1 0 0 0 -1 0 0 0 0 0 3 4 0 0 20 0 1 0 900 0 0\n";
    write(&root, "/proc/77/stat", stat);
    write(
        &root,
        "/proc/77/status",
        b"Name:\tcaf\xe9\nUid:\t0\t0\nVmRSS:\t 12 kB\n",
    );
    write(&root, "/etc/passwd", "root:x:0:0::/root:/bin/ash\n");
    let list = &sys(root).processes()["processes"];
    assert_eq!(list[0]["name"], "caf\u{fffd}");
    assert_eq!(
        (&list[0]["user"], &list[0]["rss"]),
        (&json!("root"), &json!(12288))
    );
    Ok(())
}

/// A device's folder, and a link to it.
fn link(root: &Root, from: &str, to: &str) {
    std::fs::create_dir_all(root.path(to)).unwrap();
    let from = root.path(from);
    std::fs::create_dir_all(from.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(root.path(to), from).unwrap();
}

/// A fixture whose folder is where the links in it lead to.
fn fixture() -> (tempfile::TempDir, Root) {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::at(std::fs::canonicalize(dir.path()).unwrap());
    (dir, root)
}

/// A processor zone, a radio, a network port's chip and a sensor of its own.
fn sensors(root: &Root) {
    for (path, text) in [
        ("/sys/class/thermal/thermal_zone0/type", "cpu-thermal\n"),
        ("/sys/class/thermal/thermal_zone0/temp", "45678\n"),
        ("/sys/class/thermal/thermal_zone2/temp", "30000\n"),
        ("/sys/class/thermal/cooling_device0/type", "fan\n"),
        ("/sys/class/hwmon/hwmon0/name", "cpu_thermal\n"),
        ("/sys/class/hwmon/hwmon0/temp1_input", "45678\n"),
        ("/sys/class/hwmon/hwmon1/name", "mt7915_phy0\n"),
        ("/sys/class/hwmon/hwmon1/temp1_input", "1000\n"),
        ("/sys/class/hwmon/hwmon1/temp2_input", "1000\n"),
        ("/sys/class/hwmon/hwmon2/name", "mdio_bus:06\n"),
        ("/sys/class/hwmon/hwmon2/temp1_input", "52000\n"),
        ("/sys/class/hwmon/hwmon2/temp1_label", "PHY\n"),
        ("/sys/class/hwmon/hwmon3/temp1_input", "nothing\n"),
        ("/sys/class/hwmon/hwmon3/temp2_input", "-500\n"),
        ("/sys/class/hwmon/hwmon3/tempx_input", "1\n"),
        ("/sys/class/hwmon/hwmon3/fan1_input", "900\n"),
    ] {
        write(root, path, text);
    }
    let device = |n: u32, to: &str| link(root, &format!("/sys/class/hwmon/hwmon{n}/device"), to);
    device(0, "/sys/devices/virtual/thermal/thermal_zone0");
    device(1, "/sys/devices/platform/18000000.wifi/ieee80211/phy0");
    let phy = "/sys/devices/platform/15100000.ethernet/mdio_bus/mdio-bus/mdio-bus:06";
    device(2, phy);
    write(root, &format!("{phy}/of_node/phandle"), [0, 0, 0, 9]);
    write(root, "/sys/class/net/eth0/of_node/phy-handle", [0, 0, 0, 7]);
    write(root, "/sys/class/net/eth1/of_node/phy-handle", [0, 0, 0, 9]);
}

#[test]
fn every_sensor_once_and_a_radios_from_the_recorder() {
    let (_dir, root) = fixture();
    sensors(&root);
    let readings = |t: Value| {
        let file =
            json!({ "t": t, "temps": { "hwmon1/temp1_input": 61500, "hwmon1/temp2_input": null } });
        write(&root, WIFI_TEMPS, file.to_string());
        Value::Array(sys(root.clone()).temperatures())
    };
    let others = [
        json!({ "name": "cpu-thermal", "celsius": 45.678 }),
        json!({ "name": "thermal_zone2", "celsius": 30.0 }),
        json!({ "name": "mdio_bus:06 PHY", "celsius": 52.0, "wiphy": null, "port": "eth1" }),
        json!({ "name": "hwmon3", "celsius": -0.5, "wiphy": null, "port": null }),
    ];
    let mut with_radio = others.to_vec();
    let radio = json!({ "name": "mt7915_phy0", "celsius": 61.5, "wiphy": "phy0", "port": null });
    with_radio.insert(2, radio);
    assert_eq!(readings(json!(NOW - 180)), json!(with_radio));
    // the recorder stopped: a radio isn't asked itself, as that would wake it
    assert_eq!(readings(json!(NOW - 181)), json!(others));
    std::fs::remove_file(root.path(WIFI_TEMPS)).unwrap();
    assert_eq!(json!(sys(root).temperatures()), json!(others));
}

#[test]
fn a_sensor_that_gives_no_reading_is_left_out() {
    let (_dir, root) = fixture();
    write(
        &root,
        "/sys/class/thermal/thermal_zone0/type",
        "cpu-thermal\n",
    );
    write(&root, "/sys/class/hwmon/hwmon0/name", "port\n");
    // there, but reading it fails
    for sensor in ["thermal/thermal_zone0/temp", "hwmon/hwmon0/temp1_input"] {
        std::fs::create_dir(root.path(format!("/sys/class/{sensor}"))).unwrap();
    }
    assert_eq!(sys(root).temperatures(), Vec::<Value>::new());
}

#[test]
fn a_network_ports_chip_without_a_port_is_still_a_sensor() {
    let (_dir, root) = fixture();
    sensors(&root);
    write(
        &root,
        "/sys/class/net/eth1/of_node/phy-handle",
        [0, 0, 0, 8],
    );
    let row = |list: Vec<Value>| {
        let one = |r: &Value| r["name"] == "mdio_bus:06 PHY";
        list.into_iter().find(one).unwrap()
    };
    assert_eq!(row(sys(root.clone()).temperatures())["port"], Value::Null);
    let phy = "/sys/devices/platform/15100000.ethernet/mdio_bus/mdio-bus/mdio-bus:06";
    std::fs::remove_file(root.path(format!("{phy}/of_node/phandle"))).unwrap();
    assert_eq!(row(sys(root).temperatures())["port"], Value::Null);
}

#[test]
fn a_custom_pppoe_session_name_takes_precedence_over_a_matching_network_name() {
    let (_dir, root) = fixture();
    for dev in ["dsl0", "pppoe-wan", "vpn0"] {
        write(&root, &format!("/sys/class/net/{dev}/type"), "512\n");
    }
    write(
        &root,
        "/etc/config/network",
        "config interface wan\noption proto dhcp\noption device eth1\n\
         config interface off\noption proto pppoe\noption disabled 1\noption pppname dsl0\noption device lan1\n\
         config interface second\noption proto pppoe\noption pppname dsl0\noption device lan2.35\n\
         config interface third\noption proto pppoe\noption pppname pppoe-wan\noption device lan3.40\n\
         config interface vpn\noption proto pptp\noption pppname vpn0\noption device eth1\n",
    );
    let s = sys(root);
    for (session, port) in [("dsl0", "lan2"), ("pppoe-wan", "lan3"), ("vpn0", "vpn0")] {
        assert_eq!(s.session_port(Some(session)).as_deref(), Some(port));
    }
}

#[test]
fn a_sessions_port_is_the_one_at_the_bottom() {
    let (_dir, root) = fixture();
    write(&root, "/sys/class/net/pppoe-wan/type", "512\n");
    write(&root, "/sys/class/net/eth1/type", "1\n");
    let s = sys(root.clone());
    let port = |dev| s.session_port(Some(dev));
    let device = |options: &str| {
        write(
            &root,
            "/etc/config/network",
            format!("config interface 'wan'\n{options}"),
        );
    };
    assert_eq!(s.session_port(None), None);
    assert_eq!(port("eth1").as_deref(), Some("eth1"));
    assert_eq!(port("wwan0").as_deref(), Some("wwan0"));
    // no settings, no device in them, or one that can't be a device's name
    assert_eq!(port("pppoe-wan").as_deref(), Some("pppoe-wan"));
    for options in [
        "",
        "\toption device ''\n",
        "\toption device '../eth1'\n",
        "\tlist device 'a'\n\tlist device 'b'\n",
    ] {
        device(options);
        assert_eq!(
            port("pppoe-wan").as_deref(),
            Some("pppoe-wan"),
            "{options:?}"
        );
    }
    // a VLAN that netifd hasn't made yet, then made
    device("\toption device 'eth1.35'\n");
    assert_eq!(port("pppoe-wan").as_deref(), Some("eth1"));
    link(
        &root,
        "/sys/class/net/eth1.35/lower_eth1",
        "/sys/class/net/eth1",
    );
    assert_eq!(port("pppoe-wan").as_deref(), Some("eth1"));
    // over a bridge of one port it is that port, of two it's the bridge
    device("\tlist device 'br-wan'\n");
    link(
        &root,
        "/sys/class/net/br-wan/lower_eth1",
        "/sys/class/net/eth1",
    );
    assert_eq!(port("pppoe-wan").as_deref(), Some("eth1"));
    link(
        &root,
        "/sys/class/net/br-wan/lower_lan4",
        "/sys/class/net/lan4",
    );
    assert_eq!(port("pppoe-wan").as_deref(), Some("br-wan"));
}

#[tokio::test]
async fn cake_on_a_bridge_alone_is_the_steering_shown() {
    let (_dir, root) = fixture();
    write(&root, "/sys/class/net/br-lan/queues/rx-0/rps_cpus", "2\n");
    write(&root, "/sys/class/net/br-lan/queues/rx-1/rps_cpus", "a\n");
    let rows = json!([
        { "kind": "cake", "dev": "ifb4br-lan" }, { "kind": "cake_mq", "dev": "br-lan" },
        { "kind": "fq_codel", "dev": "eth1" },
    ]);
    let runner = FakeRunner::new().answer("/sbin/tc", Output::ok(rows.to_string()));
    let sqm = sys_with(root, runner).sqm_status().await;
    assert_eq!(sqm["qdiscs"].as_array().unwrap().len(), 2);
    assert_eq!(sqm["steering"]["rps"], json!([1, 3]));
}

#[tokio::test]
async fn the_pipeline_lists_what_each_part_runs_on() {
    let (_dir, root) = fixture();
    frame_engine(&root, ["0", "1", "2", "3", "0"]).unwrap();
    let mut irqs = std::fs::read_to_string(root.path("/proc/interrupts")).unwrap();
    irqs.push_str("200:  1  2  3  4  GICv3 245 Level     mt7915e\n");
    write(&root, "/proc/interrupts", irqs);
    write(&root, "/proc/irq/200/smp_affinity_list", "2-3\n");
    for (pid, comm) in [
        ("500", "mt76-tx phy0"),
        ("501", "napi/phy1-2"),
        ("502", "sh"),
    ] {
        write(&root, &format!("/proc/{pid}/comm"), format!("{comm}\n"));
        write(
            &root,
            &format!("/proc/{pid}/status"),
            "Name:\tx\nCpus_allowed_list:\t3\n",
        );
        write(&root, &format!("/proc/{pid}/schedstat"), "9 8 7\n");
    }
    // eth0 has the frame engine's driver, lan1 is a port of its switch
    link(
        &root,
        "/sys/class/net/eth0/device/driver",
        "/sys/bus/platform/drivers/mtk_soc_eth",
    );
    link(
        &root,
        "/sys/class/net/lan1/lower_eth0",
        "/sys/class/net/eth0",
    );
    for (queue, cpus) in [
        ("eth0/queues/rx-0", "4"),
        ("eth0/queues/rx-1", "8"),
        ("eth0/queues/rx-10", "1"),
        ("eth0/queues/rx-2", "2"),
        ("lan1/queues/rx-0", "6"),
    ] {
        write(
            &root,
            &format!("/sys/class/net/{queue}/rps_cpus"),
            format!("{cpus}\n"),
        );
    }
    for (queue, cpus) in [
        ("ifb4eth1/queues/tx-0", "1"),
        ("ifb4eth1/queues/tx-1", "2"),
        ("ifb0/queues/tx-0", "1"),
    ] {
        write(
            &root,
            &format!("/sys/class/net/{queue}/xps_cpus"),
            format!("{cpus}\n"),
        );
    }
    let table = "table for eth0 with 4 RX ring(s):\n    0:      0     1     2     3\n";
    let rss = |port: &'static str| {
        FakeRunner::new()
            .answer("/usr/libexec/milkflint/ports rss", Output::ok(port))
            .answer("/usr/sbin/ethtool", Output::ok(table))
    };
    let s = sys_with(root.clone(), rss("eth0\n"));
    let v = s.pipeline().await;
    assert_eq!(
        v["rss"],
        json!({ "dev": "eth0", "rings": 4, "table": [1, 1, 1, 1], "hash": null })
    );
    assert_eq!(crate::tests::ran(&s.runner)[1], "/usr/sbin/ethtool -x eth0");
    assert_eq!(
        v["wifi"]["irqs"],
        json!([{ "name": "mt7915e", "irq": 200, "cpus": [2, 3], "count": 10 }])
    );
    let names: Vec<_> = v["wifi"]["threads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].clone())
        .collect();
    assert_eq!(names, ["mt76-tx phy0", "napi/phy1-2"]);
    assert_eq!(v["wifi"]["threads"][0]["wait"], 8);
    // in the queues' order, not their names'
    assert_eq!(
        v["rps"],
        json!([{ "dev": "eth0", "queues": [[2], [3], [1], [0]] }])
    );
    assert_eq!(
        v["xps"],
        json!([{ "dev": "ifb4eth1", "queues": [[0], [1]] }])
    );

    // with dsa_gro the ports' own first queues are part of the first
    write(&root, "/sys/module/mtk_eth/parameters/dsa_gro", "Y\n");
    // the ports tool that says something else than a device: the usual one
    let other = sys_with(root, rss("eth0 -K x\n"));
    let merged = other.pipeline().await;
    assert_eq!(merged["rps"][0]["queues"][0], json!([1, 2]));
    assert_eq!(
        crate::tests::ran(&other.runner)[1],
        "/usr/sbin/ethtool -x eth1"
    );
}

#[test]
fn neighbours_with_an_address_and_a_name() {
    let (_dir, root) = fixture();
    for (dev, index) in [("lo", 1), ("eth1", 2), ("br-lan", 5)] {
        write(
            &root,
            &format!("/sys/class/net/{dev}/ifindex"),
            format!("{index}\n"),
        );
    }
    // the bridge heard ...:07 on a radio's device a moment ago
    write(
        &root,
        "/sys/class/net/br-lan/brif/phy1-ap0/port_no",
        "0x3\n",
    );
    write(&root, "/sys/class/net/phy1-ap0/phy80211/name", "phy1\n");
    let mut entry = [0_u8; 16];
    entry[..7].copy_from_slice(&[2, 0, 0, 0, 0, 7, 3]);
    entry[8..12].copy_from_slice(&100_u32.to_ne_bytes());
    write(&root, "/sys/class/net/br-lan/brforward", entry);
    let row = |ip: [u8; 4], ifindex, state, mac: Option<[u8; 6]>| Neighbor {
        family: netlink::AF_INET,
        ifindex,
        state,
        dst: Some(ip.into()),
        lladdr: mac.map(|m| m.to_vec()),
        confirmed: Some(100_000),
    };
    let table = vec![
        row([192, 168, 1, 7], 5, 4, Some([2, 0, 0, 0, 0, 7])),
        row([192, 168, 1, 8], 5, 4, Some([2, 0, 0, 0, 0, 8])),
        row([10, 0, 0, 1], 2, 2, Some([2, 0, 0, 0, 0, 1])),
        row([127, 0, 0, 1], 1, 2, Some([2, 0, 0, 0, 0, 2])),
        row([192, 168, 1, 9], 5, 0x40, Some([0; 6])),
        row([192, 168, 1, 10], 5, 0x20, None),
        row([192, 168, 1, 11], 77, 2, Some([2, 0, 0, 0, 0, 3])),
        Neighbor {
            dst: None,
            ..row([0; 4], 5, 2, Some([2, 0, 0, 0, 0, 4]))
        },
    ];
    assert_eq!(
        sys(root).neighbors(table),
        json!({ "neighbors": [
            { "ip": "192.168.1.7", "mac": "02:00:00:00:00:07", "dev": "br-lan", "state": 4, "active": true, "answered": 1000, "via_wifi": true },
            { "ip": "192.168.1.8", "mac": "02:00:00:00:00:08", "dev": "br-lan", "state": 4, "active": false, "answered": 1000, "via_wifi": false },
            { "ip": "10.0.0.1", "mac": "02:00:00:00:00:01", "dev": "eth1", "state": 2, "active": true, "answered": 0, "via_wifi": false },
        ] })
    );
}

#[tokio::test]
async fn the_pages_calls() {
    let (_dir, root) = fixture();
    write(
        &root,
        "/proc/stat",
        "cpu  10 0 5 80 5 0 0 0\ncpu0 10 0 5 80 5 0 0 0\n",
    );
    write(&root, "/proc/uptime", "123.45 400.00\n");
    write(
        &root,
        "/proc/meminfo",
        "MemTotal: 1000 kB\nMemAvailable: 400 kB\n",
    );
    write(
        &root,
        "/proc/9/stat",
        "9 (ash) S 1 9 9 0 -1 0 0 0 0 0 1 2 0 0 20 0 1 0 50 0 0\n",
    );
    write(
        &root,
        "/proc/9/status",
        "Name:\tash\nUid:\t7\t7\nVmRSS:\t 4 kB\n",
    );
    write(&root, "/proc/9/cmdline", b"-ash\0\xff\0");
    // one that ended while the list was made
    std::fs::create_dir_all(root.path("/proc/10")).unwrap();
    write(&root, "/proc/sys/net/netfilter/nf_conntrack_count", "321\n");
    write(&root, "/sys/module/sch_cake/parameters/rtt_track", "Y\n");
    write(
        &root,
        "/sys/module/sch_cake/parameters/rtt_stats",
        "conns=4 x=1\n",
    );
    let host = Host::new(root, FakeRunner::new(), FakeClock::new(NOW));
    let served = Served::new(objects(host)).await.unwrap();
    let ask = async |method| served.call("milkflint", method, json!({})).await.unwrap();

    let stats = ask("stats").await;
    assert_eq!(
        stats["cpu"][0],
        json!({ "name": "cpu", "total": 100, "idle": 85, "softirq": 0 })
    );
    assert_eq!(stats["conntrack"]["count"], 321);
    assert_eq!(stats["temperatures"], json!([]));

    let list = ask("processes").await;
    assert_eq!(list["uptime"], 123.45);
    assert_eq!(
        (&list["cpu"], &list["cores"]),
        (&json!({ "total": 100, "idle": 85 }), &json!(1))
    );
    assert_eq!(
        list["processes"],
        json!([{ "pid": 9, "ppid": 1, "name": "ash", "state": "S", "ticks": 3, "threads": 1, "start": 50,
            "kernel": false, "user": "7", "rss": 4096, "cmd": "-ash \u{fffd}" }])
    );
    let rtt = ask("cake_rtt").await;
    assert_eq!(
        (&rtt["track"], &rtt["conns"], &rtt["held"]),
        (&json!(true), &json!(4), &Value::Null)
    );
    assert_eq!(ask("sqm_status").await["qdiscs_ok"], false);
    assert_eq!(ask("priorities").await["classifier_state"], "uncertain");
    let pipeline = ask("pipeline").await;
    assert_eq!(
        (&pipeline["rss"], &pipeline["rings"]),
        (&Value::Null, &json!([]))
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_kernels_own_neighbours() {
    let (_dir, root) = fixture();
    let host = Host::new(root, FakeRunner::new(), FakeClock::new(NOW));
    let served = Served::new(objects(host)).await.unwrap();
    // a fixture without devices names none of them
    let reply = served.call("milkflint", "neighbors", json!({})).await;
    assert_eq!(reply.unwrap(), json!({ "neighbors": [] }));
}
