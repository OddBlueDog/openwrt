//! The tools on a fixture root: what they run and exit with.

use milkflint_sys::{FakeClock, FakeRunner, Host, Root};
use milkflint_ubus::{ArgType, Object, Policy};
use serde_json::json;

use super::*;
use crate::tests::{ran, says, ubus, write};

const NAME: &Policy = &[("name", ArgType::String)];

fn router(runner: &FakeRunner) -> (tempfile::TempDir, Env<FakeRunner>) {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::at(dir.path());
    root.mkdir_all("/etc/config");
    root.mkdir_all("/var/run");
    let env = Env(Host::new(
        root,
        runner.clone(),
        FakeClock::new(1_800_000_000),
    ));
    (dir, env)
}

fn args(list: &[&str]) -> Vec<OsString> {
    list.iter().map(OsString::from).collect()
}

#[tokio::test]
async fn ovpn_sync_by_its_arguments() {
    let runner = FakeRunner::new();
    let (_dir, env) = router(&runner);
    // procd with a tunnel of another pid: started again since, so it has
    // the new credentials already
    let procd = says(
        Object::new("service"),
        "list",
        NAME,
        json!({ "openvpn": { "instances": { "ovpn_out2": { "running": true, "pid": 77 } } } }),
    );
    let (u, _kept) = ubus(vec![procd]).await;
    for bad in [
        &["restart"][..],
        &["restart", "ovpn_out2", "pid"],
        &["restart", "../x", "1"],
        &["stop"],
    ] {
        assert_eq!(ovpn_sync(&env, &u, &args(bad)).await, 2, "{bad:?}");
    }
    assert_eq!(
        ovpn_sync(&env, &u, &args(&["restart", "ovpn_out2", "76"])).await,
        1
    );
    assert_eq!(ovpn_sync(&env, &u, &[]).await, 0);
    assert_eq!(ran(&runner), Vec::<String>::new());
}

#[tokio::test]
async fn ovpn_event_by_its_arguments() {
    let runner = FakeRunner::new();
    let (_dir, env) = router(&runner);
    let up: Vec<(String, String)> = [
        ("ACTION", "up"),
        ("INSTANCE", "ovpn_out2"),
        ("ifconfig_local", "10.8.0.6"),
    ]
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .to_vec();
    assert_eq!(ovpn_event(&env, &[], &up).await, 0);
    let state = env
        .root
        .read_json(names::client_state("ovpn_out2"))
        .unwrap();
    assert_eq!(state["up"], true);
    assert_eq!(state["ipv4"], "10.8.0.6");

    // netifd took the device's address: it's put back
    write(&env.root, "/sys/class/net/ovpn_out2/mtu", "1500\n");
    assert_eq!(
        ovpn_event(&env, &args(&["restore", "ovpn_out2"]), &[]).await,
        0
    );
    let addr = "/sbin/ip addr replace 10.8.0.6/32 dev ovpn_out2".to_owned();
    assert!(ran(&runner).contains(&addr), "{:?}", ran(&runner));
    for bad in [&["restore"][..], &["restore", "eth1"], &["up", "ovpn_out2"]] {
        assert_eq!(ovpn_event(&env, &args(bad), &[]).await, 2, "{bad:?}");
    }
}

#[test]
fn the_tools_themselves() {
    // on the machine the tests run on: only what changes nothing there
    assert_eq!(ovpn_event_main(&args(&["restore", "eth1"])), 2);
    assert_eq!(ovpn_sync_main(&args(&["stop"])), 2);
}
