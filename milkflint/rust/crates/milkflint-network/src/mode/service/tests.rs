use milkflint_sys::{FakeClock, FakeRunner, Root};
use milkflint_ubus::testing::Served;

use super::*;
use crate::tests::{says, ubus, write};

const NOW: i64 = 1_796_067_142;

const NETWORK: &str = "
config device 'bridge'
	option name 'br-lan'
	option type 'bridge'
	list ports 'lan1'

config interface 'lan'
	option device 'br-lan'
	option proto 'static'
	list ipaddr '192.168.1.1/24'

config interface 'wan'
	option device 'eth1.35'
	option proto 'dhcp'
";
const FIREWALL: &str = "\nconfig defaults 'defaults'\n\toption flow_offloading_bridge '1'\n";

fn router(configs: &[(&str, &str)]) -> (tempfile::TempDir, Env<FakeRunner>) {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::at(dir.path());
    for (name, text) in configs {
        write(&root, &format!("/etc/config/{name}"), text);
    }
    let clock = FakeClock::new(NOW.unsigned_abs());
    (dir, Env(Host::new(root, FakeRunner::new(), clock)))
}

/// netifd's `status` of an interface.
fn interface(name: &str, status: Value) -> Object {
    says(
        Object::new(format!("network.interface.{name}")),
        "status",
        NO_ARGS,
        status,
    )
}

#[tokio::test]
async fn a_routers_status() {
    let (_dir, env) = router(&[("network", NETWORK), ("firewall", FIREWALL)]);
    write(&env.root, "/lib/modules/6.12.1/nf_flow_table_bridge.ko", "");
    let (bus, _kept) = ubus(vec![
        interface(
            "lan",
            json!({
                "up": true, "proto": "static",
                "ipv4-address": [ { "address": "192.168.1.1", "mask": 24 } ],
            }),
        ),
        interface(
            "wan",
            json!({
                "up": 1, "proto": "dhcp",
                "ipv4-address": [ { "address": "100.64.3.4", "mask": 10 } ],
                "route": [
                    { "target": "10.0.0.0", "mask": 8, "nexthop": "100.64.0.9" },
                    { "target": "0.0.0.0", "mask": 0, "nexthop": "100.64.0.1" },
                ],
                "dns-server": [ "9.9.9.9" ],
            }),
        ),
    ])
    .await;
    assert_eq!(
        env.status(&bus).await,
        json!({
            "now": NOW, "mode": "router", "handmade": false,
            "switching": false, "last": null,
            "wan_port": "eth1",
            "lan": {
                "proto": "static", "ipaddr": "192.168.1.1/24", "netmask": null,
                "gateway": null, "dns": [],
            },
            "lan_now": {
                "up": true, "ipaddr": "192.168.1.1", "prefix": 24, "gateway": null, "dns": [],
            },
            "uplink": {
                "up": true, "ipaddr": "100.64.3.4", "prefix": 10,
                "gateway": "100.64.0.1", "dns": [ "9.9.9.9" ],
            },
            "router_address": null,
            "firewall_defaults": "defaults", "bridge_offload": true,
            "bridge_offload_available": true,
            "vlan_networks": [],
        })
    );
}

#[tokio::test]
async fn an_access_points_status() {
    let ap = NETWORK
        .replace("'static'\n\tlist ipaddr '192.168.1.1/24'", "'static'\n\toption ipaddr '192.168.8.2'\n\toption netmask '255.255.255.0'\n\toption gateway '192.168.8.1'\n\toption dns '192.168.8.1 9.9.9.9'");
    let saved = "\nconfig interface 'network_lan'\n\tlist ipaddr '192.168.5.1/24'\n";
    let milkflint = "\nconfig mode 'mode'\n\toption mode 'ap'\n\
                     \nconfig vlan_network 'net1'\n\toption label 'Cameras'\n";
    let (_dir, env) = router(&[("network", &ap), (SAVED, saved), ("milkflint", milkflint)]);
    // a kernel's modules, without the one for faster bridging
    write(&env.root, "/lib/modules/6.12.1/nf_flow_table.ko", "");
    // netifd has no such interfaces (it's restarting)
    let (bus, _kept) = ubus(Vec::new()).await;
    let st = env.status(&bus).await;
    assert_eq!(
        (&st["mode"], &st["handmade"]),
        (&json!("ap"), &json!(false))
    );
    assert_eq!(
        st["router_address"], "192.168.5.1",
        "where the router will be"
    );
    assert_eq!(st["lan"]["ipaddr"], "192.168.8.2");
    assert_eq!(st["lan"]["netmask"], "255.255.255.0");
    assert_eq!(st["lan"]["gateway"], "192.168.8.1");
    assert_eq!(st["lan"]["dns"], json!(["192.168.8.1", "9.9.9.9"]));
    assert_eq!(
        (&st["lan_now"], &st["uplink"]),
        (&Value::Null, &Value::Null)
    );
    assert_eq!(
        (&st["firewall_defaults"], &st["bridge_offload"]),
        (&Value::Null, &json!(false))
    );
    assert_eq!(st["bridge_offload_available"], false);
    assert_eq!(
        st["vlan_networks"],
        json!([ { "id": "net1", "name": "Cameras" } ])
    );

    // set up by hand, on a network with nothing kept
    let dns = ap.replace("option dns '192.168.8.1 9.9.9.9'", "list dns '9.9.9.9'");
    let (_dir2, by_hand) = router(&[("network", &dns)]);
    let st = by_hand.status(&bus).await;
    assert_eq!((&st["mode"], &st["handmade"]), (&json!("ap"), &json!(true)));
    assert_eq!(st["router_address"], "192.168.1.1", "OpenWrt's");
    assert_eq!(st["lan"]["dns"], json!(["9.9.9.9"]));
    // a device written as a list is none
    let list = ap.replace("option device 'br-lan'", "list device 'br-lan'");
    let (_dir3, odd) = router(&[("network", &list)]);
    assert_eq!(odd.status(&bus).await["vlan_networks"], json!([]));
}

#[test]
fn an_access_point_is_told_from_a_router_behind_another() {
    let dhcp_lan = NETWORK.replace("'static'\n\tlist ipaddr '192.168.1.1/24'", "'dhcp'");
    let pool = |options: &str| format!("\nconfig dhcp 'lan'\n\toption interface 'lan'\n{options}");
    for (what, network, dhcp, dnsmasq, mode) in [
        ("a router", NETWORK, pool(""), true, "router"),
        // no gateway on the LAN: whatever it is, not an access point
        (
            "a router without DHCP",
            NETWORK,
            pool("\toption ignore '1'\n"),
            true,
            "router",
        ),
        (
            "a LAN from another router",
            &dhcp_lan,
            pool("\toption ignore '1'\n"),
            true,
            "ap",
        ),
        (
            "its DHCP off",
            &dhcp_lan,
            pool("\toption dhcpv4 'disabled'\n"),
            true,
            "ap",
        ),
        (
            "serving on it",
            &dhcp_lan,
            pool("\toption ignore '0'\n"),
            true,
            "router",
        ),
        (
            "dnsmasq off",
            &dhcp_lan,
            pool("\toption ignore '0'\n"),
            false,
            "ap",
        ),
        (
            "the DHCP page's server",
            &dhcp_lan,
            pool("\toption mf_ap_server '1'\n"),
            true,
            "ap",
        ),
    ] {
        let (_dir, env) = router(&[("network", network), ("dhcp", &dhcp)]);
        if dnsmasq {
            write(&env.root, "/etc/rc.d/S19dnsmasq", "");
        }
        assert_eq!(env.mode(&mut Cursor::new(env.root.clone())), mode, "{what}");
    }
}

#[test]
fn a_switch_is_going_on_while_its_process_lives() {
    let (_dir, env) = router(&[]);
    let switching = |state: &str, extra: Value| {
        let mut s = json!({ "state": state });
        for (k, v) in extra.as_object().unwrap() {
            s[k] = v.clone();
        }
        env.switching(&s)
    };
    write(
        &env.root,
        "/proc/7/cmdline",
        "/usr/libexec/milkflint/mode-switch\0",
    );
    write(&env.root, "/proc/8/cmdline", "/sbin/procd\0");
    assert!(switching("switching", json!({ "pid": 7 })));
    assert!(!switching("done", json!({ "pid": 7 })));
    // gone, another program's now, or no pid at all
    for pid in [json!(9), json!(8), json!(0), json!("7")] {
        assert!(
            !switching("switching", json!({ "pid": pid, "started": NOW })),
            "{pid}"
        );
    }
    // not one yet: it has a moment to start
    assert!(switching("switching", json!({ "started": NOW - 15 })));
    assert!(!switching("switching", json!({ "started": NOW - 16 })));
    assert!(
        !switching("switching", json!({ "started": NOW + 1 })),
        "the clock went back"
    );
    assert!(!switching("switching", json!({})));
}

#[test]
fn what_cannot_be_switched_is_refused() {
    let refused = |configs: &[(&str, &str)], ask: Value, why: &str| {
        let (_dir, env) = router(configs);
        let said = env.switch(&ask);
        assert_eq!(said, json!({ "error": why }), "{ask}");
        assert!(!env.root.exists(REQUEST));
        assert_eq!(env.runner.seen().len(), 0);
    };
    let flint = [("network", NETWORK)];
    refused(&flint, json!({}), "invalid mode");
    refused(&flint, json!({ "mode": "bridge" }), "invalid mode");
    refused(&flint, json!({ "mode": "router" }), "already in that mode");
    refused(&flint, json!({ "mode": "ap" }), "invalid proto");
    refused(
        &flint,
        json!({ "mode": "ap", "proto": "pppoe" }),
        "invalid proto",
    );
    refused(
        &flint,
        json!({ "mode": "ap", "proto": "static", "ipaddr": "192.168.8.2" }),
        "invalid netmask",
    );
    let no_wan = NETWORK.replace("option device 'eth1.35'", "");
    let dhcp = json!({ "mode": "ap", "proto": "dhcp" });
    refused(&[("network", &no_wan)], dhcp.clone(), "no WAN port");
    let vlans = [
        ("network", NETWORK),
        ("milkflint", "\nconfig vlan_network 'net1'\n"),
    ];
    refused(&vlans, dhcp, "VLAN networks are for router mode");
}

#[tokio::test]
async fn the_page_asks_over_ubus() {
    let (_dir, env) = router(&[("network", NETWORK)]);
    let served = Served::new(objects_with(env.clone())).await.unwrap();
    let st = served
        .call("milkflint.mode", "status", json!({}))
        .await
        .unwrap();
    assert_eq!(st["mode"], "router");
    let ask = json!({
        "mode": "ap", "proto": "static", "ipaddr": "192.168.8.2", "netmask": "255.255.255.0",
        "gateway": "192.168.8.1", "dns": [ "9.9.9.9" ], "bridge_offload": true,
    });
    let said = served
        .call("milkflint.mode", "switch", ask.clone())
        .await
        .unwrap();
    assert_eq!(said, json!({ "started": true, "at": NOW, "seconds": 120 }));
    assert_eq!(env.root.read_json(REQUEST).unwrap(), ask);
    assert_eq!(crate::tests::ran(&env.runner), [SWITCHER]);
    let st = served
        .call("milkflint.mode", "status", json!({}))
        .await
        .unwrap();
    assert_eq!(st["switching"], true);
    assert_eq!(
        st["last"],
        json!({ "state": "switching", "target": "ap", "started": NOW })
    );
}

#[test]
fn a_switch_with_no_lock_cannot_replace_the_request() {
    let (_dir, env) = router(&[("network", NETWORK)]);
    env.root.mkdir_all(LOCK);
    let ask = || env.switch(&json!({ "mode": "ap", "proto": "dhcp" }));
    assert_eq!(ask(), json!({ "error": "start" }));
    std::fs::remove_dir(env.root.path(LOCK)).unwrap();
    let _held = FileLock::acquire(&env.root.path(LOCK)).unwrap();
    assert_eq!(ask(), json!({ "error": "busy" }));
    assert!(!env.root.exists(REQUEST) && !env.root.exists(STATE));
    assert_eq!(env.runner.seen(), []);
}

#[test]
fn a_new_request_cannot_replace_the_snapshot_while_the_watchdog_restores_it() {
    let (_dir, env) = router(&[("network", NETWORK)]);
    let path = format!("{}/.complete", model::COPY);
    write(&env.root, &path, "");
    let restoring = FileLock::acquire(&env.root.path(&path)).unwrap();
    write(
        &env.root,
        STATE,
        r#"{"state":"switching","pid":77,"started":1}"#,
    );
    write(&env.root, REQUEST, "first");
    let request = json!({ "mode": "ap", "proto": "dhcp" });
    assert!(env.switching(&env.state()));
    assert_eq!(env.switch(&request), json!({ "error": "busy" }));
    assert_eq!(env.root.read_or_empty(REQUEST), "first");
    assert_eq!(env.runner.seen(), []);
    // A worker records its outcome before it removes the backup. A
    // missing state file also cannot make a live lock safe to ignore.
    for text in [r#"{"state":"done"}"#, r#"{"state":"failed"}"#, ""] {
        write(&env.root, STATE, text);
        assert_eq!(env.switch(&request), json!({ "error": "busy" }), "{text}");
        assert_eq!(env.root.read_or_empty(REQUEST), "first");
        assert_eq!(env.runner.seen(), []);
    }
    // Even an interrupted recovery leaves no permanently stale lock.
    drop(restoring);
    assert_eq!(env.switch(&request)["started"], true);
}

#[test]
fn two_switches_at_the_same_moment_start_one() {
    for _ in 0..50 {
        let (_dir, env) = router(&[("network", NETWORK)]);
        let at_once = std::sync::Barrier::new(2);
        let ask = || {
            let _leader = at_once.wait();
            env.switch(&json!({ "mode": "ap", "proto": "dhcp" }))
        };
        let mut said = std::thread::scope(|s| {
            let both = [s.spawn(ask), s.spawn(ask)];
            both.map(|one| one.join().unwrap())
        });
        said.sort_by_key(|answer| answer["error"].is_string());
        assert_eq!(said[0]["started"], true, "{said:?}");
        assert_eq!(said[1], json!({ "error": "busy" }));
        assert_eq!(crate::tests::ran(&env.runner), [SWITCHER]);
    }
}
