//! The tools on a fixture root: what they print, run and exit with.

use milkflint_sys::{FakeClock, FakeRunner, Host, Output};
use milkflint_ubus::{ArgType, NO_ARGS, Object, Policy};
use serde_json::{Value, json};

use super::*;
use crate::tests::{ran, says, ubus, write};

const NAME: &Policy = &[("name", ArgType::String)];

/// `wg_out` for the LAN's devices, asking the VPN's DNS; a second tunnel
/// that nothing uses.
fn router(runner: &FakeRunner) -> (tempfile::TempDir, Env<FakeRunner>) {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::at(dir.path());
    for (path, text) in [
        (
            "/etc/config/network",
            "config interface 'wg_out'\n\toption proto 'wireguard'\n\
             config interface 'ovpn_out2'\n\toption proto 'none'\n",
        ),
        (
            "/etc/config/firewall",
            "config zone\n\toption name 'lan'\n\tlist network 'lan'\n\
             config rule 'wg_out_mark_lan'\n\toption src 'lan'\n\toption enabled '1'\n",
        ),
        (
            "/etc/config/milkflint",
            "config vpn_client 'vpn_client'\n\toption use_vpn_dns '1'\n\toption dns '10.64.0.1'\n",
        ),
        (
            "/etc/passwd",
            "root:x:0:0::/root:/bin/ash\ndnsmasq:x:453:453::/:/bin/false\n",
        ),
    ] {
        write(&root, path, text);
    }
    root.mkdir_all("/var/run");
    let env = Env(Host::new(
        root,
        runner.clone(),
        FakeClock::new(1_800_000_000),
    ));
    (dir, env)
}

/// procd with `wg_out`'s forwarder, and netifd.
fn services(forwarder_runs: bool) -> Vec<Object> {
    vec![
        says(
            Object::new("service"),
            "list",
            NAME,
            json!({ "milkflint-vpn": { "instances": { "dns_wg_out": { "running": forwarder_runs } } } }),
        ),
        says(
            Object::new("network.interface"),
            "dump",
            NO_ARGS,
            json!({ "interface": [ { "interface": "lan", "l3_device": "br-lan" } ] }),
        ),
    ]
}

struct Ran {
    code: u8,
    out: String,
    err: String,
}

type Tool<'a> = (&'a Env<FakeRunner>, &'a Bus, &'a [&'a str]);

async fn dns_tool((env, bus, args): Tool<'_>) -> Ran {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = vpn_dns(env, bus, &args, &mut out, &mut err).await;
    ran_with(code, out, err)
}

async fn watch_tool((env, bus, args): Tool<'_>) -> Ran {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = vpn_watch(env, bus, &args, &mut out, &mut err).await;
    ran_with(code, out, err)
}

fn ran_with(code: u8, out: Vec<u8>, err: Vec<u8>) -> Ran {
    Ran {
        code,
        out: String::from_utf8(out).unwrap(),
        err: String::from_utf8(err).unwrap(),
    }
}

#[tokio::test]
async fn what_the_init_script_asks_of_vpn_dns() {
    let (_dir, env) = router(&FakeRunner::new());
    let (u, _kept) = ubus(Vec::new()).await;
    let r = dns_tool((&env, &u, &["tunnels"])).await;
    assert_eq!((r.code, r.out.as_str()), (0, "wg_out\n"));
    // without a name it's wg_out's
    for args in [&["args"][..], &["args", "wg_out"]] {
        let r = dns_tool((&env, &u, args)).await;
        assert_eq!(r.code, 0);
        assert!(r.out.starts_with("--conf-file=/dev/null\n"));
        assert!(r.out.contains("\n--port=5455\n"));
        assert!(r.out.contains("\n--server=10.64.0.1@wg_out\n"), "{}", r.out);
    }
    // no such tunnel, no tunnel's name, and one without a forwarder: none
    for name in ["ovpn_out3", "../x", "ovpn_out2"] {
        let r = dns_tool((&env, &u, &["args", name])).await;
        assert_eq!((r.code, r.out.as_str()), (0, ""), "{name}");
    }
    let r = dns_tool((&env, &u, &["nope"])).await;
    assert_eq!((r.code, r.err.as_str()), (2, USAGE_DNS));
    assert_eq!(dns_tool((&env, &u, &[])).await.code, 2);
}

#[tokio::test]
async fn the_forwarders_table_from_the_init_and_from_hotplug() {
    let runner = FakeRunner::new()
        .answer("/usr/sbin/nft -f -", Output::ok(""))
        .answer("/usr/sbin/nft -f -", Output::failed(1, "Error: no\n"));
    let (_dir, env) = router(&runner);
    let (idle, _kept_idle) = ubus(services(false)).await;
    let (busy, _kept_busy) = ubus(services(true)).await;
    // nothing listens on the forwarder's port yet: hotplug leaves it
    assert_eq!(dns_tool((&env, &idle, &["hotplug"])).await.code, 0);
    assert_eq!(ran(&runner), Vec::<String>::new());
    assert_eq!(dns_tool((&env, &busy, &["hotplug"])).await.code, 0);
    assert_eq!(ran(&runner), ["/usr/sbin/nft -f -"]);
    let table = env.root.read(dns::NFT_FILE).unwrap().unwrap();
    assert!(table.contains("elements = { \"br-lan\" }"));
    // the init's: whether it runs or not, and a refusal isn't the init's
    assert_eq!(dns_tool((&env, &idle, &["nft"])).await.code, 0);
    assert_eq!(ran(&runner).len(), 2);
}

#[tokio::test]
async fn the_addresses_a_change_cuts() {
    let (_dir, env) = router(&FakeRunner::new());
    write(
        &env.root,
        "/etc/config/firewall",
        "config rule 'wg_out_mark_lan'\n\toption src 'lan'\n\tlist src_mac 'AA:BB:CC:00:00:01'\n",
    );
    write(
        &env.root,
        "/tmp/dhcp.leases",
        "1800000000 aa:bb:cc:00:00:01 192.168.1.50 phone *\n",
    );
    let (u, _kept) = ubus(services(true)).await;
    for args in [&["addresses"][..], &["addresses", "wg_out"]] {
        let r = dns_tool((&env, &u, args)).await;
        assert_eq!((r.code, r.out.as_str()), (0, "192.168.1.50\n"));
    }
    let r = dns_tool((&env, &u, &["addresses", "ovpn_out3"])).await;
    assert_eq!((r.code, r.out.as_str()), (0, ""), "no such tunnel");
}

#[tokio::test]
async fn the_tunnels_to_watch_and_what_is_left_of_the_others() {
    let runner = FakeRunner::new();
    let (_dir, env) = router(&runner);
    let (u, _kept) = ubus(Vec::new()).await;
    let r = watch_tool((&env, &u, &["wanted"])).await;
    assert_eq!((r.code, r.out.as_str()), (0, "wg_out\n"));

    let state = |name: &str| milkflint_sys::vpn::state_file(name);
    write(&env.root, &state("wg_out"), "{}");
    write(&env.root, &state("ovpn_out2"), "{}");
    assert_eq!(watch_tool((&env, &u, &["tidy"])).await.code, 0);
    assert!(env.root.exists(state("wg_out")), "still watched");
    assert!(!env.root.exists(state("ovpn_out2")));
    assert_eq!(watch_tool((&env, &u, &["tidy", "all"])).await.code, 0);
    assert!(!env.root.exists(state("wg_out")));

    // a mistake in one of the settings doesn't say that none is: the tunnel
    // is listed as long as those that make it one can be read
    for (config, listed) in [
        ("network", ""),
        ("firewall", ""),
        ("milkflint", "wg_out\n"),
        ("dhcp", "wg_out\n"),
        ("openvpn", "wg_out\n"),
    ] {
        let path = format!("/etc/config/{config}");
        let text = env.root.read(&path).unwrap().unwrap_or_default();
        write(&env.root, &path, format!("{text}\nconfig 'x"));
        let r = watch_tool((&env, &u, &["wanted"])).await;
        assert_eq!((r.code, r.out.as_str()), (3, listed), "{config}");
        write(&env.root, &path, text);
    }

    // no device uses it any more
    env.root.remove("/etc/config/firewall");
    let r = watch_tool((&env, &u, &["wanted"])).await;
    assert_eq!((r.code, r.out.as_str()), (1, ""));
    let r = watch_tool((&env, &u, &["nope"])).await;
    assert_eq!((r.code, r.err.as_str()), (2, USAGE_WATCH));
}

#[tokio::test]
async fn one_probe_as_json() {
    let runner = FakeRunner::new();
    let (_dir, env) = router(&runner);
    let (u, _kept) = ubus(Vec::new()).await;
    let r = watch_tool((&env, &u, &["probe", "ovpn_out3"])).await;
    assert_eq!(r.code, 1);
    assert_eq!(r.err, "vpn-watch: no such VPN client tunnel\n");
    // no such device here, so nothing answers through it
    for args in [
        &["probe", "wg_out", "192.0.2.1"][..],
        &["probe", "192.0.2.1"],
    ] {
        let r = watch_tool((&env, &u, args)).await;
        assert_eq!(r.code, 0);
        let v: Value = serde_json::from_str(&r.out).unwrap();
        assert_eq!(v["server"], "192.0.2.1");
        assert_eq!(v["answered"], false, "{v}");
    }
}

#[test]
fn the_tools_on_a_router_without_a_vpn() {
    let args = |a: &[&str]| a.iter().map(OsString::from).collect::<Vec<_>>();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    assert_eq!(vpn_dns_main(&args(&["args"]), &mut out, &mut err), 0);
    assert_eq!(vpn_watch_main(&args(&["wanted"]), &mut out, &mut err), 1);
    assert_eq!((out.len(), err.len()), (0, 0));
    if std::env::var_os("MILKFLINT_LINUX").is_some() {
        // it keeps its copy of the list, an empty one here
        assert_eq!(vpn_direct_main(), 0);
        assert!(Root::system().read(direct::LIST).unwrap().is_some());
    }
}

#[test]
fn a_tests_own_settings_for_vpn_direct() {
    assert_eq!(direct_options(|_| None), Options::default());
    assert_eq!(direct_options(|_| Some(String::new())), Options::default());
    let o = direct_options(|k| match k {
        "VPN_DIRECT_CONF" => Some("/tmp/conf".to_owned()),
        "VPN_DIRECT_PORT" => Some("5353".to_owned()),
        _ => None,
    });
    assert_eq!(o.conf, Some(Root::at("/tmp/conf")));
    assert_eq!(o.port, 5353);
    assert_eq!(o.list, Options::default().list);
    let o = direct_options(|k| (k == "VPN_DIRECT_PORT").then(|| "dns".to_owned()));
    assert_eq!(o.port, Options::default().port);
}

#[test]
fn the_tunnel_a_watcher_is_started_for() {
    let of = |args: &[&str]| {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        watch_daemon_tunnel(&args)
    };
    assert_eq!(of(&[]).as_deref(), Some("wg_out"));
    assert_eq!(of(&["run", "ovpn_out2"]).as_deref(), Some("ovpn_out2"));
    for bad in [
        &["run"][..],
        &["run", "eth1"],
        &["run", "wg_out", "x"],
        &["probe"],
    ] {
        assert_eq!(of(bad), None, "{bad:?}");
    }
}

#[test]
fn the_dev_checks_the_vm_tests_use() {
    let args = |a: &[&str]| a.iter().map(OsString::from).collect::<Vec<OsString>>();
    let dir = tempfile::tempdir().unwrap();
    let to = dir.path().to_string_lossy().into_owned();
    assert_eq!(dev_main("dev-vpn-tables", &args(&[&to])), 0);
    let on = std::fs::read_to_string(dir.path().join("vpn-watch-on.nft")).unwrap();
    assert!(on.contains("milkflint_vpn_down_wg_out"), "{on}");
    let two = std::fs::read_to_string(dir.path().join("vpn-watch-dns.nft")).unwrap();
    assert!(two.contains("0x30000000"), "{two}");
    assert_eq!(
        dev_main("dev-vpn-tables", &args(&[&format!("{to}/none")])),
        1
    );
    assert_eq!(dev_main("dev-vpn-tables", &args(&[])), 2);

    // a server that answers any query, and one that doesn't
    let server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port().to_string();
    let answers = std::thread::spawn(move || {
        let mut query = [0_u8; 512];
        let (n, from) = server.recv_from(&mut query).unwrap();
        let mut reply = query[..n].to_vec();
        reply[2] |= 0x80;
        assert_eq!(server.send_to(&reply, from).unwrap(), reply.len());
    });
    assert_eq!(dev_main("dev-vpn-probe", &args(&["127.0.0.1", &port])), 0);
    answers.join().unwrap();
    assert_eq!(dev_main("dev-vpn-probe", &args(&["nowhere", &port])), 1);
    assert_eq!(dev_main("dev-vpn-probe", &args(&["127.0.0.1", "dns"])), 2);
}
