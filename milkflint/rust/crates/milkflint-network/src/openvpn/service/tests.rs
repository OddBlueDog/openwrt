//! `milkflint.openvpn` on a fixture root: procd's `service` object
//! scripted, `openssl` and `openvpn` answered by a fake runner.

use std::os::unix::fs::PermissionsExt as _;
use std::sync::Mutex;
use std::time::Duration;

use milkflint_sys::{FakeClock, FakeRunner, Host, Output, Root};
use milkflint_ubus::testing::FakeUbusd;
use milkflint_ubus::{ArgType, HandlerError, Policy};

use super::*;

const NOW: u64 = 1_800_000_000;

fn write(root: &Root, path: &str, text: &str, mode: u32) {
    let p = root.path(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, text).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn mode(root: &Root, path: &str) -> u32 {
    std::fs::metadata(root.path(path))
        .unwrap()
        .permissions()
        .mode()
        & 0o7777
}

const SERVICE_LIST: &Policy = &[("name", ArgType::String)];
const SERVICE_SIGNAL: &Policy = &[
    ("name", ArgType::String),
    ("instance", ArgType::String),
    ("signal", ArgType::Int32),
];

/// procd's `service`: openvpn's instances as given; the signals it got.
fn procd(instances: Value, signals: Arc<Mutex<Vec<(String, i64)>>>) -> Vec<Object> {
    vec![
        Object::new("service")
            .method("list", SERVICE_LIST, move |_c: Call, a: Value| {
                let instances = instances.clone();
                async move {
                    Ok::<_, HandlerError>(
                        if a.get("name").and_then(Value::as_str) == Some("openvpn") {
                            json!({ "openvpn": { "instances": instances } })
                        } else {
                            json!({})
                        },
                    )
                }
            })
            .method("signal", SERVICE_SIGNAL, move |_c: Call, a: Value| {
                let signals = Arc::clone(&signals);
                async move {
                    let inst = a
                        .get("instance")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let sig = a.get("signal").and_then(Value::as_i64).unwrap_or(0);
                    signals.lock().unwrap().push((inst, sig));
                    Ok::<_, HandlerError>(json!({}))
                }
            }),
    ]
}

struct Setup {
    _dir: tempfile::TempDir,
    _fake: FakeUbusd,
    _server: Bus,
    _procd: Bus,
    root: Root,
    runner: FakeRunner,
    client: Bus,
}

async fn setup(runner: FakeRunner, installed: bool, instances: Value) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::at(dir.path());
    std::fs::create_dir_all(root.path("/etc/config")).unwrap();
    std::fs::create_dir_all(root.path("/var/run")).unwrap();
    if installed {
        write(&root, OPENVPN, "#!/bin/sh\n", 0o755);
        write(&root, OPENSSL, "#!/bin/sh\n", 0o755);
    }
    let env = Env(Host {
        root: root.clone(),
        runner: Arc::new(runner.clone()),
        clock: Arc::new(FakeClock::new(NOW)),
    });
    let fake = FakeUbusd::start().unwrap();
    let procd_bus = Bus::start_at(
        fake.path(),
        procd(instances, Arc::new(Mutex::new(Vec::new()))),
    );
    procd_bus.connected(Duration::from_secs(5)).await.unwrap();
    let server = Bus::start_at(fake.path(), objects(env));
    server.connected(Duration::from_secs(5)).await.unwrap();
    let client = Bus::start_at(fake.path(), Vec::new());
    client.connected(Duration::from_secs(5)).await.unwrap();
    Setup {
        _dir: dir,
        _fake: fake,
        _server: server,
        _procd: procd_bus,
        root,
        runner,
        client,
    }
}

async fn call(s: &Setup, method: &str, args: Value) -> Value {
    s.client
        .call("milkflint.openvpn", method, &args)
        .await
        .unwrap()
}

fn pem(kind: &str, body: &str) -> String {
    format!("-----BEGIN {kind}-----\n{body}\n-----END {kind}-----\n")
}

/// What `openssl` and `openvpn` answer, in the order the server's files
/// are made: the CA's key and certificate, the server's, its tls-crypt-v2
/// key.
fn server_runner() -> FakeRunner {
    FakeRunner::new()
        .answer("/usr/bin/openssl genpkey", Output::ok(pem("PRIVATE KEY", "CAKEY")))
        .answer(
            "/usr/bin/openssl req -new -x509 -config /var/run/milkflint/openvpn-pki.cnf -extensions ca",
            Output::ok(pem("CERTIFICATE", "CACERT")),
        )
        .answer("/usr/bin/openssl genpkey", Output::ok(pem("PRIVATE KEY", "SERVERKEY")))
        .answer(
            "/usr/bin/openssl req -new -x509 -config /var/run/milkflint/openvpn-pki.cnf -extensions server",
            Output::ok(format!("noise\n{}", pem("CERTIFICATE", "SERVERCERT"))),
        )
        .answer(
            "/usr/sbin/openvpn --genkey tls-crypt-v2-server",
            Output::ok(pem("OpenVPN tls-crypt-v2 server key", "TC2S")),
        )
        // a device
        .answer("/usr/bin/openssl genpkey", Output::ok(pem("PRIVATE KEY", "DEVKEY")))
        .answer(
            "/usr/bin/openssl req -new -x509 -config /var/run/milkflint/openvpn-pki.cnf -extensions client",
            Output::ok(pem("CERTIFICATE", "DEVCERT")),
        )
        .answer(
            "/usr/sbin/openvpn --tls-crypt-v2 /etc/openvpn/ovpn_in/tc2-server.key --genkey tls-crypt-v2-client",
            Output::ok(pem("OpenVPN tls-crypt-v2 client key", "TC2C")),
        )
}

#[tokio::test]
async fn without_openvpn() {
    let s = setup(FakeRunner::new(), false, json!({})).await;
    assert_eq!(
        call(&s, "status", json!({})).await,
        json!({ "installed": false, "dco_available": false, "now": NOW, "instances": {} })
    );
    assert_eq!(
        call(&s, "server_setup", json!({ "server": "ovpn_in" })).await,
        json!({ "error": "not-installed" })
    );
    assert_eq!(
        call(
            &s,
            "device_new",
            json!({ "server": "ovpn_in", "device": "ovpn_in_ab" })
        )
        .await,
        json!({ "error": "not-installed" })
    );
    assert_eq!(s.runner.seen().len(), 0);
}

#[tokio::test]
async fn names_are_checked_first() {
    let s = setup(FakeRunner::new(), true, json!({})).await;
    // not a string: ubus refuses the call
    assert!(
        s.client
            .call::<_, Value>("milkflint.openvpn", "server_setup", &json!({ "server": 1 }))
            .await
            .is_err()
    );
    assert_eq!(
        call(&s, "server_setup", json!({})).await,
        json!({ "error": "invalid-name" })
    );
    for server in [
        json!("ovpn_in/../x"),
        json!("../../etc"),
        json!(""),
        json!("wg_in"),
        json!("ovpn_in01"),
    ] {
        assert_eq!(
            call(&s, "server_setup", json!({ "server": server })).await,
            json!({ "error": "invalid-name" }),
            "{server}"
        );
    }
    for device in [
        "../ca",
        "ovpn_in_AB",
        "-rf",
        "a b",
        "",
        "x/y",
        "ovpn_in_ab.key",
    ] {
        for method in ["device_new", "device_files"] {
            assert_eq!(
                call(&s, method, json!({ "server": "ovpn_in", "device": device })).await,
                json!({ "error": "invalid-name" }),
                "{method} {device}"
            );
        }
    }
    for tunnel in ["ovpn_out1", "ovpn_in", "../ovpn_out", "wg_out"] {
        assert_eq!(
            call(
                &s,
                "client_import",
                json!({ "tunnel": tunnel, "config": "remote a\n" })
            )
            .await,
            json!({ "error": "invalid-name" })
        );
    }
    assert_eq!(
        call(&s, "client_import", json!({ "tunnel": "ovpn_out" })).await,
        json!({ "error": "not-text" })
    );
    assert_eq!(s.runner.seen().len(), 0, "nothing ran");
}

#[tokio::test]
async fn the_servers_certificates_and_a_devices() {
    let s = setup(server_runner(), true, json!({})).await;
    // no server yet
    assert_eq!(
        call(
            &s,
            "device_new",
            json!({ "server": "ovpn_in", "device": "ovpn_in_ab12cd34" })
        )
        .await,
        json!({ "error": "no-server" })
    );
    assert_eq!(
        call(&s, "server_setup", json!({ "server": "ovpn_in" })).await,
        json!({ "server_cn": "milkflint-ovpn_in", "created": true })
    );
    let d = "/etc/openvpn/ovpn_in";
    assert_eq!(
        std::fs::read_to_string(s.root.path(format!("{d}/ca.key"))).unwrap(),
        pem("PRIVATE KEY", "CAKEY")
    );
    assert_eq!(
        std::fs::read_to_string(s.root.path(format!("{d}/server.crt"))).unwrap(),
        pem("CERTIFICATE", "SERVERCERT"),
        "only the PEM block"
    );
    for (f, m) in [
        ("", 0o711),
        ("/ca.key", 0o600),
        ("/ca.crt", 0o644),
        ("/server.key", 0o600),
        ("/server.crt", 0o644),
        ("/tc2-server.key", 0o600),
        ("/devices", 0o700),
        ("/ccd", 0o755),
    ] {
        assert_eq!(mode(&s.root, &format!("{d}{f}")), m, "{f}");
    }
    assert_eq!(mode(&s.root, pki::CNF_PATH), 0o600);
    assert_eq!(s.runner.seen().len(), 5);
    // again: nothing made
    assert_eq!(
        call(&s, "server_setup", json!({ "server": "ovpn_in" })).await,
        json!({ "server_cn": "milkflint-ovpn_in", "created": false })
    );
    assert_eq!(s.runner.seen().len(), 5);

    // a device
    assert_eq!(
        call(
            &s,
            "device_files",
            json!({ "server": "ovpn_in", "device": "ovpn_in_ab12cd34" })
        )
        .await,
        json!({ "error": "missing" })
    );
    assert_eq!(
        call(
            &s,
            "device_new",
            json!({ "server": "ovpn_in", "device": "ovpn_in_ab12cd34" })
        )
        .await,
        json!({ "ok": true })
    );
    let seen: Vec<String> = s.runner.seen().iter().map(Cmd::display).collect();
    assert_eq!(
        seen[6],
        "/usr/bin/openssl req -new -x509 -config /var/run/milkflint/openvpn-pki.cnf -extensions client \
         -key /etc/openvpn/ovpn_in/devices/ovpn_in_ab12cd34.key -subj /CN=ovpn_in_ab12cd34 -days 3650 \
         -sha256 -CA /etc/openvpn/ovpn_in/ca.crt -CAkey /etc/openvpn/ovpn_in/ca.key"
    );
    for f in ["key", "crt", "tc2"] {
        assert_eq!(
            mode(&s.root, &format!("{d}/devices/ovpn_in_ab12cd34.{f}")),
            0o600
        );
    }
    assert_eq!(
        call(
            &s,
            "device_files",
            json!({ "server": "ovpn_in", "device": "ovpn_in_ab12cd34" })
        )
        .await,
        json!({
            "ca": pem("CERTIFICATE", "CACERT"), "cert": pem("CERTIFICATE", "DEVCERT"),
            "key": pem("PRIVATE KEY", "DEVKEY"),
            "tls_crypt_v2": pem("OpenVPN tls-crypt-v2 client key", "TC2C"),
            "server_cn": "milkflint-ovpn_in",
        })
    );
    // again: nothing run
    assert_eq!(
        call(
            &s,
            "device_new",
            json!({ "server": "ovpn_in", "device": "ovpn_in_ab12cd34" })
        )
        .await,
        json!({ "ok": true })
    );
    assert_eq!(s.runner.seen().len(), 8);
    // a program that fails, or answers nonsense, leaves no file
    assert_eq!(
        call(
            &s,
            "device_new",
            json!({ "server": "ovpn_in", "device": "ovpn_in_other" })
        )
        .await,
        json!({ "error": "openssl" })
    );
    assert!(!s.root.exists(format!("{d}/devices/ovpn_in_other.key")));
}

#[tokio::test]
async fn nonsense_from_openssl_writes_nothing() {
    let runner = FakeRunner::new()
        .answer("/usr/bin/openssl genpkey", Output::ok("no key here"))
        .answer("/usr/bin/openssl genpkey", Output::failed(1, "boom"));
    let s = setup(runner, true, json!({})).await;
    for _ in 0..2 {
        assert_eq!(
            call(&s, "server_setup", json!({ "server": "ovpn_in2" })).await,
            json!({ "error": "openssl" })
        );
    }
    assert!(!s.root.exists("/etc/openvpn/ovpn_in2/ca.key"));
}

#[tokio::test]
async fn a_providers_file_stored() {
    let s = setup(FakeRunner::new(), true, json!({})).await;
    let config = "client\nremote vpn.example 443 tcp\nup /bin/sh\n<auth-user-pass>\nalice\npw\n</auth-user-pass>\nca ca.crt\n";
    let r = call(
        &s,
        "client_import",
        json!({ "tunnel": "ovpn_out2", "config": config, "files": { "ca.crt": pem("CERTIFICATE", "CA") } }),
    )
    .await;
    let path = r["path"].as_str().unwrap().to_owned();
    assert!(
        path.starts_with("/etc/openvpn/milkflint/ovpn_out2-")
            && std::path::Path::new(&path)
                .extension()
                .is_some_and(|e| e == "conf")
    );
    assert!(names::is_stored_file(path.rsplit('/').next().unwrap()));
    let stored = std::fs::read_to_string(s.root.path(&path)).unwrap();
    assert_eq!(
        path,
        format!(
            "/etc/openvpn/milkflint/ovpn_out2-{}.conf",
            &sha256_hex(stored.as_bytes())[..12]
        )
    );
    assert!(
        stored
            .contains("<ca>\n-----BEGIN CERTIFICATE-----\nCA\n-----END CERTIFICATE-----\n</ca>\n")
    );
    assert!(!stored.contains("alice") && !stored.contains("/bin/sh"));
    assert_eq!(mode(&s.root, &path), 0o600);
    assert_eq!(mode(&s.root, names::STORE), 0o700);
    assert_eq!(
        r,
        json!({
            "path": path, "remotes": [{ "host": "vpn.example", "port": 443, "proto": "tcp" }],
            "auth": true, "username": "alice", "password": "pw", "key_password": false,
            "dropped": ["up"], "notes": [], "compress": false, "dco": true,
        })
    );
    // the same file again: the same name
    let again = call(
        &s,
        "client_import",
        json!({ "tunnel": "ovpn_out2", "config": config, "files": { "ca.crt": pem("CERTIFICATE", "CA") } }),
    )
    .await;
    assert_eq!(again["path"], path);
    // refused: why and where
    assert_eq!(
        call(
            &s,
            "client_import",
            json!({ "tunnel": "ovpn_out", "config": "remote a\nca x/ca.crt\n" })
        )
        .await,
        json!({ "error": "missing-file", "line": 2, "file": "ca.crt" })
    );
    assert_eq!(
        call(
            &s,
            "client_import",
            json!({ "tunnel": "ovpn_out", "config": "client\n" })
        )
        .await,
        json!({ "error": "no-remote" })
    );
    // a file that isn't text in the table: the call is refused
    assert!(
        s.client
            .call::<_, Value>(
                "milkflint.openvpn",
                "client_import",
                &json!({ "tunnel": "ovpn_out", "config": "remote a\n", "files": { "a": { "b": 1 } } }),
            )
            .await
            .map_or(true, |v| v.get("error").is_some())
    );
}

#[tokio::test]
async fn a_providers_file_without_a_login() {
    let s = setup(FakeRunner::new(), true, json!({})).await;
    let args = json!({ "tunnel": "ovpn_out", "config": "client\nremote a\n" });
    let r = call(&s, "client_import", args).await;
    assert_eq!(r["auth"], false);
    assert_eq!((r.get("username"), r.get("password")), (None, None));
}

#[tokio::test]
async fn nowhere_to_keep_the_files() {
    let s = setup(FakeRunner::new(), true, json!({})).await;
    drop(std::fs::remove_dir_all(s.root.path(names::ETC)));
    s.root.mkdir_all("/etc");
    std::fs::write(s.root.path(names::ETC), "a file, not a folder").unwrap();
    for (method, args) in [
        (
            "client_import",
            json!({ "tunnel": "ovpn_out", "config": "client\nremote a\n" }),
        ),
        ("server_setup", json!({ "server": "ovpn_in" })),
    ] {
        assert_eq!(
            call(&s, method, args).await,
            json!({ "error": "write-failed" }),
            "{method}"
        );
    }
    // nothing made that couldn't be kept
    assert_eq!(s.runner.seen().len(), 0);
}

fn net(root: &Root, dev: &str, tun: bool, ovpn: bool, flags: &str) {
    let b = format!("/sys/class/net/{dev}");
    write(root, &format!("{b}/flags"), &format!("{flags}\n"), 0o644);
    write(root, &format!("{b}/statistics/rx_bytes"), "100\n", 0o644);
    write(root, &format!("{b}/statistics/tx_bytes"), "200\n", 0o644);
    // the offload's device as ovpn-event leaves it; a tun one without (none read)
    if ovpn {
        write(root, &format!("{b}/mtu"), "1440\n", 0o644);
    }
    write(
        root,
        &format!("{b}/uevent"),
        if ovpn {
            "DEVTYPE=ovpn\nINTERFACE=x\n"
        } else {
            "INTERFACE=x\n"
        },
        0o644,
    );
    if tun {
        write(root, &format!("{b}/tun_flags"), "0x1001\n", 0o644);
    }
}

const STATUS: &str = "TITLE,OpenVPN 2.7.7\nTIME,2026-12-03 18:25:09,1796322309\n\
HEADER,CLIENT_LIST,Common Name,Real Address,Virtual Address,Virtual IPv6 Address,Bytes Received,Bytes Sent,Connected Since,Connected Since (time_t),Username,Client ID,Peer ID,Data Channel Cipher\n\
CLIENT_LIST,ovpn_in_ab12cd34,udp6:203.0.113.7:41489,10.9.0.10,,3946,3303,2026-12-03 18:25:06,1796322306,UNDEF,0,0,AES-256-GCM\n\
END\n";

#[tokio::test]
async fn status_of_each_instance() {
    let log = "Wed Dec  3 18:25:06 2026 [1799999990.123] daemon.err openvpn(ovpn_out2)[9]: AUTH: Received control message: AUTH_FAILED\n";
    let runner = FakeRunner::new().answer("/sbin/logread -t -e openvpn", Output::ok(log));
    let instances = json!({
        "ovpn_in": { "running": true, "pid": 10, "command": ["/usr/sbin/openvpn", "--syslog", "openvpn(ovpn_in)"] },
        "ovpn_out": { "running": true, "pid": 11,
                      "command": ["/usr/sbin/openvpn", "--config", "x", "--dev-type", "tun", "--dev", "ovpn_out"] },
        "ovpn_out2": { "running": false },
        "bad name!": { "running": true },
    });
    let s = setup(runner, true, instances).await;
    write(&s.root, "/sys/module/ovpn/refcnt", "1\n", 0o644);
    net(&s.root, "ovpn_in", false, true, "0x1091");
    net(&s.root, "ovpn_out", true, false, "0x1090");
    write(
        &s.root,
        "/etc/config/openvpn",
        "config openvpn 'ovpn_in'\n\toption enabled '1'\n\toption status '/var/run/openvpn.ovpn_in.status 5'\n",
        0o644,
    );
    write(&s.root, "/var/run/openvpn.ovpn_in.status", STATUS, 0o644);
    write(
        &s.root,
        "/var/run/milkflint/ovpn-ovpn_out.json",
        r#"{"up":true,"since":5,"ipv4":"10.8.0.6","ipv6":null,"dns":["10.8.0.1"],"remote":"203.0.113.9"}"#,
        0o644,
    );
    let st = call(&s, "status", json!({})).await;
    assert_eq!(
        (st["installed"].clone(), st["dco_available"].clone()),
        (json!(true), json!(true))
    );
    let inst = st["instances"].as_object().unwrap();
    assert_eq!(
        inst.keys().collect::<Vec<_>>(),
        ["ovpn_in", "ovpn_out", "ovpn_out2"]
    );
    assert_eq!(
        st["instances"]["ovpn_in"],
        json!({
            "running": true, "dco": true, "device_up": true, "rx": 100, "tx": 200, "mtu": 1440,
            "client": null, "problem": null,
            "server": { "updated": 1_796_322_309, "clients": [{
                "name": "ovpn_in_ab12cd34", "real": "203.0.113.7:41489", "virtual4": "10.9.0.10",
                "virtual6": null, "rx": 3946, "tx": 3303, "since": 1_796_322_306 }] },
        })
    );
    assert_eq!(
        st["instances"]["ovpn_out"],
        json!({
            "running": true, "dco": false, "device_up": false, "rx": 100, "tx": 200, "mtu": null,
            "server": null, "problem": null,
            "client": { "up": true, "since": 5, "ipv4": "10.8.0.6", "ipv6": null, "dns": ["10.8.0.1"],
                        "remote": "203.0.113.9" },
        })
    );
    assert_eq!(
        st["instances"]["ovpn_out2"],
        json!({
            "running": false, "dco": null, "device_up": false, "rx": null, "tx": null, "mtu": null,
            "server": null, "client": null,
            "problem": { "code": "auth", "line": "AUTH: Received control message: AUTH_FAILED",
                         "at": 1_799_999_990 },
        })
    );
}

// with persist-tun a restart runs no hook: the log tells of the drop, and of
// the connection made again
#[tokio::test]
async fn a_drop_the_hooks_missed() {
    let line = |secs: i64, msg: &str| {
        format!("Thu Dec  3 22:27:34 2026 [{secs}.000] daemon.notice openvpn(ovpn_out)[7]: {msg}\n")
    };
    let state = |log: String| async move {
        let runner = FakeRunner::new().answer("/sbin/logread -t -e openvpn", Output::ok(log));
        let instances =
            json!({ "ovpn_out": { "running": true, "pid": 11, "command": ["/usr/sbin/openvpn"] } });
        let s = setup(runner, true, instances).await;
        write(
            &s.root,
            "/var/run/milkflint/ovpn-ovpn_out.json",
            r#"{"up":true,"since":100,"ipv4":"10.8.0.6","ipv6":null,"dns":[],"remote":"203.0.113.9"}"#,
            0o644,
        );
        let st = call(&s, "status", json!({})).await;
        let c = &st["instances"]["ovpn_out"]["client"];
        (c["up"].clone(), c["since"].clone())
    };
    let up = line(101, "Initialization Sequence Completed");
    assert_eq!(state(up.clone()).await, (json!(true), json!(101)));
    let dropped = up + &line(400, "SIGUSR1[soft,tls-error] received, process restarting");
    assert_eq!(state(dropped.clone()).await, (json!(false), json!(400)));
    let again = dropped + &line(700, "Initialization Sequence Completed");
    assert_eq!(state(again).await, (json!(true), json!(700)));
    // a log older than the file (a drop before this connection) changes nothing
    assert_eq!(
        state(line(
            50,
            "SIGUSR1[soft,ping-restart] received, process restarting"
        ))
        .await,
        (json!(true), json!(100))
    );
}

#[test]
fn status_files_only_where_openvpn_writes_them() {
    let cfg = |status: &str| {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        write(
            &root,
            "/etc/config/openvpn",
            &format!("config openvpn 'ovpn_in'\n\toption status '{status}'\n"),
            0o644,
        );
        let env = Env(Host {
            root,
            runner: Arc::new(FakeRunner::new()),
            clock: Arc::new(FakeClock::new(NOW)),
        });
        status_file(&env.config("openvpn"), "ovpn_in")
    };
    assert_eq!(cfg("/tmp/x.status 5"), "/tmp/x.status");
    assert_eq!(cfg("/etc/shadow 5"), "/var/run/openvpn.ovpn_in.status");
    assert_eq!(
        cfg("/var/run/../../etc/shadow"),
        "/var/run/openvpn.ovpn_in.status"
    );
}

#[tokio::test]
async fn a_stopped_client_does_not_report_up_from_a_stale_state_file() {
    let runner = FakeRunner::new().answer("/sbin/logread -t -e openvpn", Output::ok(""));
    let instances = json!({
        "ovpn_out": { "running": false },
    });
    let s = setup(runner, true, instances).await;
    write(
        &s.root,
        "/var/run/milkflint/ovpn-ovpn_out.json",
        r#"{"up":true,"since":100,"ipv4":"10.8.0.6","ipv6":null,"dns":["10.8.0.1"],"remote":"203.0.113.9"}"#,
        0o644,
    );
    let st = call(&s, "status", json!({})).await;
    let inst = &st["instances"]["ovpn_out"];
    assert_eq!(inst["running"], json!(false));
    assert_eq!(inst["client"]["up"], json!(false));
}
