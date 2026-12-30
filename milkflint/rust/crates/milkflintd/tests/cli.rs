//! The program itself, as the init scripts, hotplug and the VM tests start
//! it: by a tool's link or by name, its exit code and what it prints.
//!
//! A tool that works on the system it runs on is only started in the
//! container of `rust/coverage` ([`on_linux`]).

#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use milkflint_ubus::testing::FakeUbusd;
use milkflint_ubus::{Bus, Status};
use serde_json::{Value, json};

const PROGRAM: &str = env!("CARGO_BIN_EXE_milkflintd");
const USAGE: &str = "usage: milkflintd serve <feature> | features | version | <tool> [args]\n";

fn on_linux() -> bool {
    std::env::var_os("MILKFLINT_LINUX").is_some()
}

/// Runs `program` with `input` on stdin, to its end.
fn run_as(program: impl AsRef<Path>, args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(program.as_ref())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // one that doesn't read it may have ended already
    let _ = child.stdin.take().unwrap().write_all(input);
    child.wait_with_output().unwrap()
}

/// Its exit code, stdout and stderr.
fn run(args: &[&str]) -> (i32, String, String) {
    said(&run_as(PROGRAM, args, b""))
}

fn said(done: &Output) -> (i32, String, String) {
    (
        done.status.code().unwrap_or(-1),
        String::from_utf8(done.stdout.clone()).unwrap(),
        String::from_utf8(done.stderr.clone()).unwrap(),
    )
}

fn printed(args: &[&str]) -> String {
    let (code, out, err) = run(args);
    assert_eq!((code, err.as_str()), (0, ""), "{args:?}");
    out
}

fn json_printed(args: &[&str]) -> Value {
    serde_json::from_str(&printed(args)).unwrap()
}

#[test]
fn what_it_doesnt_know_gets_the_usage() {
    for args in [
        &[][..],
        &["nope"],
        &["serve"],
        &["features", "x"],
        &["pkg-hook"],
        &["dev-nope"],
        &["dev-log-lines", "x"],
    ] {
        assert_eq!(run(args), (2, String::new(), USAGE.into()), "{args:?}");
    }
    let nope = "nope: error: no such feature (milkflintd features lists them)\n";
    assert_eq!(run(&["serve", "nope"]), (2, String::new(), nope.into()));
    assert_eq!(run(&["pkg-hook", "nope"]).0, 2);
}

#[test]
fn it_says_its_version_and_what_it_serves() {
    let version = format!("milkflintd {}\n", env!("CARGO_PKG_VERSION"));
    assert_eq!(printed(&["version"]), version);
    let features = printed(&["features"]);
    assert!(features.lines().count() > 30);
    assert!(features.lines().any(|f| f == "wifi"), "{features}");
    assert!(!features.contains("selftest"), "only by hand");
}

/// The links milkflint-daemon installs.
#[test]
fn a_link_runs_its_tool_or_its_package_hook() {
    let dir = tempfile::tempdir().unwrap();
    let hooks = dir.path().join("pkg-update.d");
    std::fs::create_dir(&hooks).unwrap();
    let link = |to: &Path| std::os::unix::fs::symlink(PROGRAM, to).unwrap();
    let (rtprio, hook, unknown) = (
        dir.path().join("rtprio"),
        hooks.join("banip"),
        hooks.join("other"),
    );
    for path in [&rtprio, &hook, &unknown] {
        link(path);
    }
    let usage = "usage: rtprio PID [fifo|rr PRIO | other]\n";
    let direct = said(&run_as(&rtprio, &[], b""));
    assert_eq!(direct, (2, String::new(), usage.into()));
    assert_eq!(run(&["rtprio"]), direct, "the same by name");
    let hooked = said(&run_as(&hook, &["nope"], b""));
    assert_eq!(hooked, (2, String::new(), String::new()));
    assert_eq!(run(&["pkg-hook", "banip", "nope"]), hooked);
    assert_eq!(said(&run_as(&unknown, &[], b"")).2, USAGE);
}

#[test]
fn log_lines_are_read_one_by_one() {
    let read = |input: &[u8]| {
        let (code, out, _) = said(&run_as(PROGRAM, &["dev-log-lines"], input));
        assert_eq!(code, 0);
        out.lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(read(b""), Vec::<Value>::new());
    let line = b"7 192.0.2.5/99 query[A] a.example from 192.0.2.5";
    let two = read(&[line, &b"\nSERVFAIL caf\xe9\n"[..]].concat());
    assert_eq!(two.len(), 2, "the end of the last line starts no third");
    assert_eq!(two[0]["lookup"]["name"], "a.example");
    assert_eq!(two[1]["failed_answer"], true);
    assert_eq!(read(line), two[..1]);
}

#[test]
fn a_pretend_radios_networks_are_read() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("bss.json");
    let file = file.to_str().unwrap();
    // element 0 is the name: "Good" and "Own"
    std::fs::write(
        file,
        json!([
            {"frequency": 5180, "bssid": "aa:00:00:00:00:01", "signal_mbm": -5500, "capability": 1,
             "information_elements": [{"type": 0, "data": "R29vZA=="}, {"type": 300, "data": ""}]},
            {"frequency": 5180, "bssid": "02:00:00:00:EE:00", "signal_mbm": -100, "capability": 1,
             "information_elements": [{"type": 0, "data": "T3du"}]},
        ])
        .to_string(),
    )
    .unwrap();
    let seen = json_printed(&["dev-wifi-scan-fixture", file, "02:00:00:00:EE:00"]);
    let networks = seen["networks"].as_array().unwrap();
    assert_eq!(networks.len(), 1, "the router's own is left out: {seen}");
    assert_eq!(networks[0]["ssid"], "Good");
    assert_eq!(networks[0]["channel"], 36);
    assert_eq!(run(&["dev-wifi-scan-fixture"]).0, 2);
    assert_eq!(run(&["dev-wifi-scan-fixture", "/no/such/file"]).0, 1);
}

#[test]
fn a_yaml_files_values_are_read_and_set() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("AdGuardHome.yaml");
    let file = path.to_str().unwrap();
    let text = "http:\n  address: 0.0.0.0:3000\nusers:\n  - name: a\nschema_version: 29\n";
    std::fs::write(&path, text).unwrap();
    let get = |key: &str| json_printed(&["dev-agh-yaml", "get", file, key]);
    assert_eq!(get("http.address"), "0.0.0.0:3000");
    assert_eq!(get("users"), json!([{"name": "a"}]));
    for (key, to) in [("users", "[]"), ("schema_version", "99")] {
        assert_eq!(printed(&["dev-agh-yaml", "set", file, key, to]), "");
    }
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "http:\n  address: 0.0.0.0:3000\nusers: []\nschema_version: 99\n"
    );
    assert_eq!(run(&["dev-agh-yaml", "set", file, "no.such", "1"]).0, 1);
    assert_eq!(run(&["dev-agh-yaml", "set", "/no/such", "a", "1"]).0, 1);
    assert_eq!(run(&["dev-agh-yaml", "get", "/no/such", "a"]).0, 1);
    assert_eq!(run(&["dev-agh-yaml", "get", file]).0, 2);
}

/// One question answered as a DNS server would: `name` is at 192.0.2.7.
fn dns_server() -> (String, std::thread::JoinHandle<()>) {
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = socket.local_addr().unwrap().port();
    let answering = std::thread::spawn(move || {
        // one question for its IPv4 address, one for its IPv6
        for _ in 0..2 {
            let mut asked = [0; 512];
            let (n, from) = socket.recv_from(&mut asked).unwrap();
            let question = &asked[12..n];
            let ipv4 = question.ends_with(&[0, 1, 0, 1]);
            let mut reply = asked[..2].to_vec();
            reply.extend([0x81, 0x80, 0, 1, 0, u8::from(ipv4), 0, 0, 0, 0]);
            reply.extend(question);
            if ipv4 {
                reply.extend([0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 192, 0, 2, 7]);
            }
            let _: usize = socket.send_to(&reply, from).unwrap();
        }
    });
    (format!("127.0.0.1#{port}"), answering)
}

#[test]
fn a_names_address_comes_from_the_server_given() {
    let (server, answering) = dns_server();
    assert_eq!(printed(&["dev-dns-a", "a.example", &server]), "192.0.2.7\n");
    answering.join().unwrap();
    // nobody answers there any more
    assert_eq!(printed(&["dev-dns-a", "a.example", &server]), "\n");
    let (code, _, err) = run(&["dev-dns-a", "a.example", "router"]);
    assert_eq!(code, 2);
    assert!(err.starts_with("usage: milkflintd dev-dns-a"), "{err}");
}

#[cfg(feature = "schema")]
#[test]
fn the_uis_schema_has_every_feature() {
    let manifest = json_printed(&["dev-schema"]);
    let of: Vec<&str> = manifest["objects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["feature"].as_str().unwrap())
        .collect();
    for feature in printed(&["features"]).lines().chain(["autorate", "ups"]) {
        assert!(of.contains(&feature), "{feature}");
    }
}

/// Each tool with arguments that leave it nothing to do, on a system without
/// OpenWrt: it ends by itself, with this code and these words.
#[test]
fn every_tool_ends_on_a_bare_system() {
    if !on_linux() {
        return;
    }
    let post_only = "Status: 405 Method Not Allowed";
    let tools: &[(&[&str], i32, &str)] = &[
        (&["bcrypt"], 2, "bcrypt: a password of 1 to 72 bytes"),
        (&["airtime", "once"], 254, "airtime: once: no file given"),
        (&["wifi-scan"], 0, ""),
        (&["devices-seen"], 0, ""),
        (&["device-control", "ntp"], 0, ""),
        (&["milkflint-device-control"], 0, post_only),
        (&["milkflint-adguardhome"], 0, post_only),
        (&["milkflint-test-bench"], 0, post_only),
        (&["usage-history", "--once"], 0, ""),
        (&["radar-scan"], 1, ""),
        (&["radar-scan-watchdog-end"], 1, ""),
        (&["mode-switch"], 1, ""),
        (&["pkg-update", "x"], 2, "pkg-update: no updates for 'x'"),
        (&["pkg-hook", "adguardhome"], 2, ""),
        (&["vpn-dns"], 2, "usage: vpn-dns"),
        (&["vpn-direct"], 0, ""),
        (&["vpn-watch", "wanted"], 1, ""),
        (&["priorities"], 2, ""),
        (&["speed-limits"], 0, ""),
        (&["storage-mount"], 2, "usage: storage-mount"),
        (&["storage-accounts"], 2, "usage: storage-accounts"),
        (&["ovpn-sync", "x"], 2, ""),
        (&["ovpn-event"], 0, ""),
        (&["tailscale-keeper", "tidy"], 0, ""),
        (&["mdns-reflector", "plan"], 1, ""),
        (&["mdns-reflector"], 2, "usage: mdns-reflector"),
        (&["usb-internet"], 2, "usage: usb-internet"),
        (&["ups-monitor", "present"], 1, ""),
        (&["autorate", "wanted"], 1, ""),
        (&["adguardhome-monitor", "vpn-args"], 0, ""),
        (&["dnsfilter"], 2, "usage: dnsfilter"),
        (&["banip-sync"], 0, ""),
        (&["banip-install"], 2, ""),
        (&["firewall-cut"], 0, ""),
        (&["bench-sessions"], 0, ""),
        (&["bench-runner"], 1, ""),
        (&["bench-prober"], 1, ""),
        (&["bench-dns"], 1, ""),
        (&["bench-watchdog"], 1, ""),
        (&["dev-vpn-nope"], 2, ""),
        (
            &["dev-conntrack-addresses-of", "02:00:5e:10:00:77"],
            0,
            "\n",
        ),
        (&["dev-conntrack-cut", "192.0.2.77"], 0, "0\n"),
        (&["dev-agh-api", "GET", "/control/status"], 0, "null\n"),
        (&["dev-agh-api", "POST", "/x", "{}"], 0, "null\n"),
        (&["dev-agh-check", "/no/such/file"], 1, ""),
    ];
    for (args, code, words) in tools {
        let (ended, out, err) = run(args);
        assert_eq!(ended, *code, "{args:?}: {out}{err}");
        let all = format!("{out}{err}");
        assert!(all.contains(words), "{args:?}: {all}");
        assert_eq!(words.is_empty(), all.is_empty(), "{args:?}: {all}");
    }
    the_firewalls_inside_networks_are_listed();
}

/// Not beside the tools above: they'd read its settings.
fn the_firewalls_inside_networks_are_listed() {
    std::fs::create_dir_all("/etc/config").unwrap();
    let zone = |name: &str, subnet: &str| {
        format!(
            "config zone\n\toption name '{name}'\n\tlist network '{name}'\n\tlist subnet '{subnet}'\n\n"
        )
    };
    let text = zone("lan", "192.0.2.0/24") + &zone("iot", "198.51.100.0/24");
    std::fs::write("/etc/config/firewall", text).unwrap();
    assert_eq!(printed(&["dev-zones-inside"]), "iot\nlan\n");
    std::fs::write("/etc/config/firewall", "config zone 'lan\n").unwrap();
    assert_eq!(run(&["dev-zones-inside"]).0, 1, "not to be read");
    std::fs::remove_file("/etc/config/firewall").unwrap();
    assert_eq!(printed(&["dev-zones-inside"]), "");
}

/// AdGuard Home isn't there to look at the file: the check says so.
#[test]
fn settings_that_cant_be_checked_arent_called_good() {
    if !on_linux() {
        return;
    }
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), "schema_version: 29\n").unwrap();
    let said = json_printed(&["dev-agh-check", file.path().to_str().unwrap()]);
    assert_eq!(
        said,
        json!({"ok": false, "changed": false, "why": ["exit -1"]})
    );
}

/// A daemon, ended with the test.
struct Daemon(Child);

impl Daemon {
    fn start(args: &[&str], env: &[(&str, &str)]) -> Self {
        let child = Command::new(PROGRAM)
            .args(args)
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Self(child)
    }

    fn signal(&self, name: &str) {
        let pid = self.0.id().to_string();
        let sent = Command::new("kill").args([name, &pid]).status().unwrap();
        assert!(sent.success());
    }

    /// Waits until it has taken SIGTERM over (Linux says so), or has ended.
    fn ready(&mut self) {
        const SIGTERM: u64 = 1 << 14;
        let status = format!("/proc/{}/status", self.0.id());
        let until = Instant::now() + Duration::from_secs(20);
        while self.0.try_wait().unwrap().is_none() {
            let text = std::fs::read_to_string(&status).unwrap_or_default();
            let caught = text.lines().find_map(|l| l.strip_prefix("SigCgt:"));
            let mask = caught.and_then(|m| u64::from_str_radix(m.trim(), 16).ok());
            if mask.is_some_and(|m| m & SIGTERM != 0) {
                return;
            }
            assert!(Instant::now() < until, "it never took SIGTERM over");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Its exit code and what it printed.
    fn ended(mut self) -> (i32, String, String) {
        let code = self.0.wait().unwrap().code().unwrap_or(-1);
        let (mut out, mut err) = (String::new(), String::new());
        let _: usize = self
            .0
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
        let _: usize = self
            .0
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut err)
            .unwrap();
        (code, out, err)
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// procd stops a service with SIGTERM and kills it 5 seconds later: each
/// ends by itself before that, and says so.
#[tokio::test(flavor = "multi_thread")]
async fn every_daemon_ends_when_procd_says_so() {
    if !on_linux() {
        return;
    }
    // with nothing on it: their calls are answered at once
    let ubusd = FakeUbusd::start().unwrap();
    let env = [("MILKFLINT_UBUS_SOCKET", ubusd.path().to_str().unwrap())];
    for args in [
        &["sensor-history"][..],
        &["adguardhome-monitor"],
        &["dnsfilter-monitor"],
        &["airtime"],
        &["device-control"],
        &["netquality"],
        &["usage-history"],
        &["vpn-watch"],
        &["tailscale-keeper"],
        &["ups-monitor"],
        &["autorate"],
        &["serve", "language"],
    ] {
        let mut daemon = Daemon::start(args, &env);
        daemon.ready();
        daemon.signal("-TERM");
        let told = Instant::now();
        let (code, out, err) = daemon.ended();
        let took = told.elapsed();
        assert!(took < Duration::from_secs(5), "{args:?}: {took:?}");
        assert_eq!(code, 0, "{args:?}: {out}{err}");
        let name = args.last().unwrap();
        assert!(out.ends_with(&format!("{name}: stopped\n")), "{out}");
    }
}

/// Those that follow the log end when it does (here there's none), for
/// procd to start them again; the others have nothing to do.
#[tokio::test(flavor = "multi_thread")]
async fn a_daemon_without_its_source_or_work_ends() {
    if !on_linux() {
        return;
    }
    let ubusd = FakeUbusd::start().unwrap();
    let env = [("MILKFLINT_UBUS_SOCKET", ubusd.path().to_str().unwrap())];
    for (args, code) in [
        (&["banip-monitor"][..], 1),
        (&["logs-keeper", "wifi=1"], 1),
        (&["radar-log"], 0),
        (&["upgrade-packages"], 0),
        (&["mdns-reflector", "run"], 2),
        (&["vpn-watch", "run", "not a tunnel"], 2),
    ] {
        let (ended, out, err) = Daemon::start(args, &env).ended();
        assert_eq!(ended, code, "{args:?}: {out}{err}");
    }
}

/// The test object's methods, on the process that serves them: what a
/// caller sees of a handler that panics, is late or says too much, of
/// SIGHUP, and of the end.
#[tokio::test]
async fn a_served_feature_answers_until_its_stopped() {
    let ubusd = FakeUbusd::start().unwrap();
    let socket = ubusd.path().to_str().unwrap();
    let env = [
        ("MILKFLINT_UBUS_SOCKET", socket),
        ("MILKFLINT_OBJECT_SUFFIX", "-rs"),
        ("MILKFLINT_LOG", "debug"),
    ];
    let served = Daemon::start(&["serve", "selftest"], &env);
    let bus = Bus::start_at(ubusd.path(), Vec::new());
    let call = async |method: &str, args: Value| {
        bus.call::<_, Value>("milkflint.selftest-rs", method, &args)
            .await
    };
    while call("sleep", json!({"ms": 1})).await.is_err() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let echo = call("echo", json!({"n": 5, "ubus_rpc_session": "s"})).await;
    let expected = json!({"args": {"n": 5}, "session": "s", "method": "echo"});
    assert_eq!(echo, Ok(expected));
    assert_eq!(call("panic", json!({})).await, Err(Status::UnknownError));
    let late = call("sleep", json!({"ms": 5000})).await;
    assert_eq!(late, Err(Status::Timeout));
    let too_big = call("big", json!({"bytes": 2_000_000})).await;
    assert_eq!(too_big, Err(Status::NoMemory));
    let big = call("big", json!({})).await.unwrap();
    assert_eq!(big["text"].as_str().map(str::len), Some(1024));

    let list = json!({"object": "milkflint.selftest-rs", "method": "list"});
    let listed = call("call", list).await.unwrap();
    assert_eq!(listed["objects"][0]["path"], "milkflint.selftest-rs");
    let nobody = json!({"object": "nobody", "method": "x", "args": {}});
    assert_eq!(call("call", nobody).await, Err(Status::NotFound));

    let subscribing = call("subscribe", json!({"pattern": "milkflint.*", "ms": 1500}));
    let listening = call("listen", json!({"pattern": "test.*", "ms": 1500}));
    let telling = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        bus.send_event("test.event", &json!({"a": 1}))
            .await
            .unwrap();
        call("notify", json!({"method": "hello", "data": {"b": 2}})).await
    };
    let (noticed, heard, told) = tokio::join!(subscribing, listening, telling);
    assert_eq!(told, Ok(json!({"sent": "hello"})));
    assert_eq!(
        noticed.unwrap()["notices"],
        json!([{"object": "milkflint.selftest-rs", "method": "hello", "data": {"b": 2}}])
    );
    assert_eq!(
        heard.unwrap()["notices"],
        json!([{"object": "", "method": "test.event", "data": {"a": 1}}])
    );

    served.signal("-HUP");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(call("echo", json!({})).await.is_ok(), "SIGHUP ends nothing");
    served.signal("-TERM");
    let (code, out, err) = served.ended();
    assert_eq!(code, 0);
    assert!(
        out.contains("selftest: serving milkflint.selftest-rs\n"),
        "{out}"
    );
    assert!(
        out.contains("selftest: reload asked: nothing to reload\n"),
        "{out}"
    );
    assert!(out.ends_with("selftest: stopped\n"), "{out}");
    assert!(err.contains("selftest: error: "), "too big a reply: {err}");
    assert!(err.contains("selftest: warning: "), "the panic: {err}");
}
