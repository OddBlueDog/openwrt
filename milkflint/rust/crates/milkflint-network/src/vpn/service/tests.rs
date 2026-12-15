//! `milkflint.vpn` on a fixture root, its programs scripted, and the
//! forwarder's table loaded through them.

use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

use milkflint_sys::{FakeClock, FakeRunner};
use milkflint_ubus::testing::FakeUbusd;

use super::*;

const K1: &str = "MBJ38+ZvIO1PpRML4f7jvfyxhGsxuetUUaJw6no6bEI=";
const P1: &str = "JCydXN6ErKMRDaAhA8AxUiSwO/ZX7f6OzPVO2A8sDX0=";
const PSK: &str = "euGXKq48Z3U4/gwEz/3igOqIN4gQ5OOiU1MnqBhkpvs=";

fn write(root: &Root, path: &str, text: &str, mode: u32) {
    let p = root.path(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, text).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
}

struct Setup {
    _dir: tempfile::TempDir,
    _fake: FakeUbusd,
    _server: Bus,
    root: Root,
    client: Bus,
}

async fn setup(runner: FakeRunner, wg: bool) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::at(dir.path());
    if wg {
        write(&root, WG, "#!/bin/sh\n", 0o755);
    }
    write(&root, DNSMASQ, "#!/bin/sh\n", 0o755);
    let env = Env {
        root: root.clone(),
        runner: Arc::new(runner),
        clock: Arc::new(FakeClock::new(1_800_000_000)),
    };
    let fake = FakeUbusd::start().unwrap();
    let server = Bus::start_at(fake.path(), objects(env));
    server.connected(Duration::from_secs(5)).await.unwrap();
    let client = Bus::start_at(fake.path(), Vec::new());
    client.connected(Duration::from_secs(5)).await.unwrap();
    Setup {
        _dir: dir,
        _fake: fake,
        _server: server,
        root,
        client,
    }
}

async fn call(s: &Setup, method: &str, args: Value) -> Value {
    s.client.call("milkflint.vpn", method, &args).await.unwrap()
}

const VERSION: &str = "Dnsmasq version 2.93\nCompile time options: IPv6 GNU-getopt nftset\n";

#[tokio::test]
async fn status_without_wireguard() {
    let runner = FakeRunner::new().answer("/usr/sbin/dnsmasq --version", Output::ok(VERSION));
    let s = setup(runner, false).await;
    assert_eq!(
        call(&s, "status", json!({})).await,
        json!({ "installed": false, "now": 1_800_000_000, "interfaces": [], "tunnel": null, "tunnels": {}, "nftset": true })
    );
    assert_eq!(
        call(&s, "keys", json!({})).await,
        json!({ "error": "not installed" })
    );
    assert_eq!(
        call(&s, "pubkey", json!({ "private_key": K1 })).await,
        json!({ "public_key": null })
    );
}

#[tokio::test]
async fn status_with_interfaces_and_the_tunnel() {
    let dump = format!(
        "wg_out\tPRIV\t{P1}\t0\toff\nwg_out\tPEER\t(none)\t203.0.113.5:51820\t0.0.0.0/0\t1799999990\t5\t6\t25\n"
    );
    let runner = FakeRunner::new()
        .answer("/usr/bin/wg show all dump", Output::ok(dump.clone()))
        .answer(
            "/usr/sbin/dnsmasq --version",
            Output::ok("Compile time options: no-nftset\n"),
        )
        .answer("/usr/bin/wg show all dump", Output::ok(dump));
    let s = setup(runner.clone(), true).await;
    write(
        &s.root,
        "/etc/config/network",
        "config interface 'wg_out'\n\toption proto 'wireguard'\n\
         config rule 'wg_out_kill'\n\toption action 'unreachable'\n\
         config interface 'ovpn_out3'\n\toption proto 'none'\n\
         config rule 'ovpn_out3_via'\n\toption mark '0x30000000/0xf0000000'\n",
        0o644,
    );
    write(
        &s.root,
        "/etc/config/firewall",
        "config rule 'ovpn_out3_mark_lan'\n\toption src 'lan'\n",
        0o644,
    );
    write(
        &s.root,
        "/etc/config/openvpn",
        "config openvpn 'ovpn_out3'\n\toption enabled '1'\n",
        0o644,
    );
    write(
        &s.root,
        "/var/run/milkflint/vpn-tunnel-wg_out.json",
        r#"{"up":false,"since":7,"reason":"interface","dns_ok":true}"#,
        0o644,
    );
    let want = json!({
        "installed": true, "now": 1_800_000_000,
        "interfaces": [ { "name": "wg_out", "public_key": P1, "listen_port": null, "fwmark": null, "peers": [
            { "public_key": "PEER", "endpoint": "203.0.113.5:51820", "allowed_ips": ["0.0.0.0/0"],
              "latest_handshake": 1_799_999_990, "rx_bytes": 5, "tx_bytes": 6, "keepalive": 25 } ] } ],
        "tunnel": { "up": false, "since": 7, "reason": "interface", "dns_ok": true },
        "tunnels": {
            "wg_out": {
                "kind": "wireguard", "slot": 1, "on": true, "wanted": false, "killswitch": true,
                "state": { "up": false, "since": 7, "reason": "interface", "dns_ok": true },
                "forwarder": false
            },
            "ovpn_out3": {
                "kind": "openvpn", "slot": 3, "on": true, "wanted": true, "killswitch": false,
                "state": null, "forwarder": false
            }
        },
        "nftset": false
    });
    assert_eq!(call(&s, "status", json!({})).await, want);
    // dnsmasq's answer is kept for the same binary: asked once
    assert_eq!(call(&s, "status", json!({})).await, want);
    let asked = runner
        .seen()
        .iter()
        .filter(|c| c.display().contains("--version"))
        .count();
    assert_eq!(asked, 1);
}

#[tokio::test]
async fn keys_and_public_keys() {
    let runner = FakeRunner::new()
        .answer("/usr/bin/wg genkey", Output::ok(format!("  {K1}\n")))
        .answer("/usr/bin/wg genpsk", Output::ok(format!("{PSK}\r\n")))
        .answer("/usr/bin/wg pubkey", Output::ok(format!("{P1}\n")))
        .answer("/usr/bin/wg pubkey", Output::ok(format!("{P1}\n")))
        .answer("/usr/bin/wg genkey", Output::ok("junk\n"))
        .answer("/usr/bin/wg genpsk", Output::ok(format!("{PSK}\n")));
    let s = setup(runner.clone(), true).await;
    assert_eq!(
        call(&s, "keys", json!({})).await,
        json!({ "private_key": K1, "public_key": P1, "preshared_key": PSK })
    );
    assert_eq!(
        call(&s, "pubkey", json!({ "private_key": K1 })).await,
        json!({ "public_key": P1 })
    );
    // never on a command line
    assert!(runner.seen().iter().all(|c| !c.display().contains(K1)));
    for bad in [
        json!({}),
        json!({ "private_key": "" }),
        json!({ "private_key": format!("{K1}\n") }),
        json!({ "private_key": "'; reboot; '" }),
    ] {
        assert_eq!(call(&s, "pubkey", bad).await, json!({ "public_key": null }));
    }
    assert_eq!(
        call(&s, "keys", json!({})).await,
        json!({ "error": "wg failed" })
    );
    assert!(
        s.client
            .call::<_, Value>("milkflint.vpn", "pubkey", &json!({ "private_key": 5 }))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn udp_ports_from_proc() {
    let s = setup(FakeRunner::new(), true).await;
    write(
        &s.root,
        "/proc/net/udp",
        "  sl  local_address\n 0: 00000000:0035 0\n 1: 0100007F:CA6D 0\n",
        0o444,
    );
    write(
        &s.root,
        "/proc/net/udp6",
        "  sl  local_address\n 0: 00000000000000000000000000000000:0035 0\n",
        0o444,
    );
    assert_eq!(
        call(&s, "udp_ports", json!({})).await,
        json!({ "ports": [53, 51821] })
    );
    write(
        &s.root,
        "/proc/net/tcp",
        "  sl  local_address rem_address st\n 0: 00000000:0016 00000000:0000 0A\n 1: 0101A8C0:0050 0201A8C0:D431 01\n",
        0o444,
    );
    assert_eq!(
        call(&s, "tcp_ports", json!({})).await,
        json!({ "ports": [22] })
    );
}

#[tokio::test]
async fn the_forwarders_table_loaded_or_taken_away() {
    let fake = FakeUbusd::start().unwrap();
    let netifd = Bus::start_at(
        fake.path(),
        vec![Object::new("network.interface").method(
            "dump",
            NO_ARGS,
            |_c: Call, (): ()| async move {
                Ok::<_, HandlerError>(
                    json!({ "interface": [ { "interface": "lan", "l3_device": "br-lan" } ] }),
                )
            },
        )],
    );
    netifd.connected(Duration::from_secs(5)).await.unwrap();
    let bus = Bus::start_at(fake.path(), Vec::new());
    bus.connected(Duration::from_secs(5)).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let root = Root::at(dir.path());
    write(
        &root,
        "/etc/config/network",
        "config interface 'wg_out'\n\toption proto 'wireguard'\n",
        0o644,
    );
    write(
        &root,
        "/etc/config/firewall",
        "config zone\n\toption name 'lan'\n\tlist network 'lan'\nconfig rule 'wg_out_mark_lan'\n\toption src 'lan'\n",
        0o644,
    );
    write(
        &root,
        "/etc/config/milkflint",
        "config vpn_client 'vpn_client'\n\toption use_vpn_dns '1'\n\toption dns '10.64.0.1'\n",
        0o600,
    );
    write(&root, PASSWD, "root:x:0:0:root:/root:/bin/ash\n", 0o644);
    std::fs::create_dir_all(root.path("/var/run")).unwrap();
    let runner = FakeRunner::new()
        .answer("/usr/sbin/nft -f -", Output::ok(""))
        .answer(
            "/usr/sbin/nft delete table inet milkflint_vpn_dns",
            Output::ok(""),
        );
    let env = Env {
        root: root.clone(),
        runner: Arc::new(runner.clone()),
        clock: Arc::new(FakeClock::new(1)),
    };
    // no account for the forwarders: none runs, no table
    assert!(!apply_nft(&env, &bus, &env.configs(), false).await);
    write(
        &root,
        PASSWD,
        "root:x:0:0:root:/root:/bin/ash\ndnsmasq:x:453:453:dnsmasq:/var/run/dnsmasq:/bin/false\n",
        0o644,
    );
    assert!(apply_nft(&env, &bus, &env.configs(), false).await);
    let text = env.read(dns::NFT_FILE).unwrap();
    assert!(text.contains("\tset home {\n\t\ttype ifname\n\t\telements = { \"br-lan\" }\n\t}\n"));
    assert!(text.contains(
        "meta mark & 0xf0000000 == 0x10000000 meta l4proto { tcp, udp } th dport 53 iifname @home"
    ));
    assert!(text.contains("redirect to :5455"));
    assert!(!text.contains("skuid"));
    assert!(
        runner
            .seen()
            .contains(&Env::<FakeRunner>::nft(["-f", "-"]).stdin(text.as_bytes()))
    );
    // Use VPN's DNS off: the table goes
    write(&root, "/etc/config/milkflint", "", 0o600);
    assert!(!apply_nft(&env, &bus, &env.configs(), false).await);
    assert_eq!(
        runner.seen().iter().map(Cmd::display).collect::<Vec<_>>(),
        [
            "/usr/sbin/nft delete table inet milkflint_vpn_dns",
            "/usr/sbin/nft -f -",
            "/usr/sbin/nft delete table inet milkflint_vpn_dns"
        ]
    );
}

#[tokio::test]
async fn a_failed_diagnostic_write_never_installs_an_old_rules_file() {
    let dir = tempfile::tempdir().unwrap();
    let runner = FakeRunner::new().answer("/usr/sbin/nft -f -", Output::ok(""));
    let env = Env {
        root: Root::at(dir.path()),
        runner: Arc::new(runner.clone()),
        clock: Arc::new(FakeClock::new(1)),
    };
    std::fs::create_dir_all(env.root.path(dns::NFT_FILE)).unwrap();
    let new = "table inet milkflint_vpn_dns {}\n";
    assert!(
        env.install_table(dns::NFT_FILE, new)
            .await
            .unwrap()
            .success()
    );
    assert_eq!(
        runner.seen(),
        [Env::<FakeRunner>::nft(["-f", "-"]).stdin(new)]
    );
}
