//! Whole switches on a router in a folder: `uci` works on its configs, netifd
//! has the LAN as the last reload left it, and any step can fail or be the
//! last one mode-switch lives to see.

use std::collections::BTreeSet;
use std::io;
use std::sync::{Arc, Mutex};

use milkflint_core::lock;
use milkflint_sys::uci::{self, Package, SAVEDIR};
use milkflint_sys::{FakeClock, Host, Lines, Output, RawLines, Root};
use milkflint_ubus::{ArgType, Call, HandlerError, NO_ARGS, Object, Policy};
use tokio::sync::Notify;

use super::*;
use crate::tests::{ubus, write};

const EVENT: &Policy = &[("type", ArgType::String), ("data", ArgType::Table)];
/// The main router's address, once the LAN is on its network.
const MAIN: &str = "192.168.8.1";

/// How a step goes instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// The program fails, having done nothing.
    Fails,
    /// No exit status at all. For a service this differs from being disabled.
    Missing,
    /// The background launcher succeeds but the child exits immediately.
    NoWatchdog,
    /// mode-switch is killed as the step begins.
    Killed,
}

#[derive(Debug, Default)]
struct World {
    ran: Vec<String>,
    watchdog: Option<FileLock>,
    /// The packages the services were told of.
    told: Vec<String>,
    /// The step (of `ran`) that goes another way.
    fault: Option<(usize, Fault)>,
    /// What `uci batch` does with its first so many lines, before it fails.
    uci_stops_after: Option<usize>,
    /// What else happens as the services next reload.
    at_reload: Option<fn(&Root)>,
    /// There's a main router: it gives addresses and answers a ping.
    main_router: bool,
    /// What `ip neigh` says of it, where it answers no ping.
    neighbour: Option<&'static str>,
    /// The LAN doesn't come up again.
    lan_stays_down: bool,
    /// The LAN, as the last reload left it.
    lan: Value,
    enabled: BTreeSet<String>,
    running: BTreeSet<String>,
    killed: Arc<Notify>,
}

/// The router's programs.
#[derive(Debug, Clone)]
struct Programs {
    root: Root,
    world: Arc<Mutex<World>>,
}

/// The LAN by the network config, as netifd's `status` tells it.
fn netifd(root: &Root, main_router: bool) -> Value {
    let network = uci::load(root, "network").unwrap_or_default();
    let get = |o: &str| network.get("lan", o).cloned();
    let one = |o: &str| as_list(get(o).as_ref()).into_iter().next();
    let proto = one("proto");
    let (address, gateway) = match proto.as_deref() {
        Some("static") => (one("ipaddr"), one("gateway")),
        Some("dhcp") if main_router => (Some("192.168.8.50".to_owned()), Some(MAIN.to_owned())),
        _ => return json!({ "up": false, "proto": proto }),
    };
    // a bridge that nothing makes never comes up
    let device = one("device").unwrap_or_default();
    let bridge = device.split('.').next().unwrap();
    let made = network
        .of_type("device")
        .any(|(_, d)| d.get_str("name") == Some(bridge));
    if bridge.starts_with("br-") && !made {
        return json!({ "up": false, "proto": proto });
    }
    let address = address.unwrap();
    let mut status = json!({
        "up": true, "proto": proto,
        "ipv4-address": [ { "address": address.split('/').next(), "mask": 24 } ],
        "route": [],
    });
    if let Some(g) = gateway {
        status["route"] = json!([ { "target": "0.0.0.0", "mask": 0, "nexthop": g } ]);
    }
    status
}

impl Programs {
    fn effect(&self, line: &str, stdin: &str) -> Output {
        let world = &mut *lock(&self.world);
        let words: Vec<&str> = line.split(' ').collect();
        match words.as_slice() {
            ["/sbin/uci", "batch"] => uci::fake::batch(&self.root, stdin, world.uci_stops_after),
            ["/sbin/start-stop-daemon", "-S", "-b", "-x", WATCHDOG, ..] => {
                let marker = self.root.path(format!("{COPY}/.complete"));
                world.watchdog = Some(FileLock::acquire(&marker).unwrap());
                Output::ok("")
            }
            ["/sbin/reload_config"] => {
                if let Some(happens) = world.at_reload.take() {
                    happens(&self.root);
                }
                world.lan = netifd(&self.root, world.main_router && !world.lan_stays_down);
                if world.lan_stays_down {
                    world.lan["up"] = json!(false);
                }
                Output::ok("")
            }
            ["/bin/ping", .., to]
                if world.main_router && world.neighbour.is_none() && *to == MAIN =>
            {
                Output::ok("")
            }
            ["/sbin/ip", "-4", "neigh", "show", to] if *to == MAIN => {
                Output::ok(world.neighbour.unwrap_or_default())
            }
            ["/bin/ping", ..] => Output::failed(1, ""),
            [init, verb] if init.starts_with("/etc/init.d/") => {
                let name = init.trim_start_matches("/etc/init.d/").to_owned();
                let done = match *verb {
                    "enabled" => world.enabled.contains(&name),
                    "enable" => {
                        let _ = world.enabled.insert(name);
                        true
                    }
                    "disable" => world.enabled.remove(&name),
                    "start" => {
                        let _ = world.running.insert(name);
                        true
                    }
                    _ => world.running.remove(&name),
                };
                if done {
                    Output::ok("")
                } else {
                    Output::failed(1, "")
                }
            }
            _ => Output::ok(""),
        }
    }
}

impl Runner for Programs {
    async fn run(&self, cmd: Cmd) -> io::Result<Output> {
        let line = cmd.display();
        let fault = {
            let mut world = lock(&self.world);
            world.ran.push(line.clone());
            let step = world.ran.len() - 1;
            world.fault.filter(|(at, _)| *at == step).map(|(_, f)| f)
        };
        match fault {
            None => Ok(self.effect(&line, &cmd.stdin_text())),
            Some(Fault::Fails) => Ok(Output::failed(1, "no\n")),
            Some(Fault::Missing) => Err(io::ErrorKind::NotFound.into()),
            Some(Fault::NoWatchdog) => Ok(Output::ok("")),
            Some(Fault::Killed) => {
                lock(&self.world).killed.notify_one();
                std::future::pending().await
            }
        }
    }

    fn lines(&self, _: Cmd) -> io::Result<Lines> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn raw_lines(&self, _: Cmd) -> io::Result<RawLines> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn start(&self, cmd: Cmd) -> io::Result<()> {
        lock(&self.world).ran.push(cmd.display());
        Ok(())
    }
}

/// `/etc/config`, as what reads it now sees it.
type Configs = Vec<Option<Package>>;

struct Router {
    _dir: tempfile::TempDir,
    env: Env<Programs>,
    world: Arc<Mutex<World>>,
}

impl Router {
    /// A Flint 2 as router with these configs, a main router on its WAN port.
    fn new(configs: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        for (name, text) in configs {
            write(&root, &format!("/etc/config/{name}"), text);
        }
        for service in ROUTER_SERVICES {
            write(&root, &format!("/etc/init.d/{service}"), "");
        }
        write(&root, "/etc/rc.d/S19dnsmasq", "");
        let world = Arc::new(Mutex::new(World {
            main_router: true,
            enabled: ROUTER_SERVICES.map(str::to_owned).into(),
            running: ROUTER_SERVICES.map(str::to_owned).into(),
            ..World::default()
        }));
        let programs = Programs {
            root: root.clone(),
            world: Arc::clone(&world),
        };
        let env = Env(Host::new(root, programs, FakeClock::new(1_796_067_142)));
        let router = Self {
            _dir: dir,
            env,
            world,
        };
        router.reload();
        router
    }

    fn world(&self) -> std::sync::MutexGuard<'_, World> {
        lock(&self.world)
    }

    fn reload(&self) {
        let mut world = self.world();
        world.lan = netifd(&self.env.root, world.main_router);
    }

    fn configs(&self) -> Configs {
        CONFIGS.map(|c| self.env.uci(c)).into()
    }

    fn config(&self, name: &str) -> Package {
        self.env.uci(name).unwrap()
    }

    fn state(&self) -> Value {
        self.env.state()
    }

    /// Runs the switch the page would ask for, to its end or to the step it's
    /// killed at; its exit code, `None` when killed.
    async fn switch(&self, request: &Value) -> Option<u8> {
        self.world().ran.clear();
        self.world().told.clear();
        let said = self.env.switch(request);
        assert_eq!(said["started"], true, "{said}");
        self.world().ran.clear();
        self.run().await
    }

    async fn ubus(&self) -> (Bus, impl Sized) {
        let (lan, told) = (Arc::clone(&self.world), Arc::clone(&self.world));
        ubus(vec![
            Object::new("network.interface.lan").method(
                "status",
                NO_ARGS,
                move |_: Call, (): ()| {
                    let status = lock(&lan).lan.clone();
                    async move { Ok::<_, HandlerError>(status) }
                },
            ),
            Object::new("service").method("event", EVENT, move |_: Call, a: Value| {
                let package = a["data"]["package"].as_str().unwrap().to_owned();
                lock(&told).told.push(package);
                async move { Ok::<_, HandlerError>(json!({})) }
            }),
        ])
        .await
    }

    async fn run(&self) -> Option<u8> {
        let (bus, _kept) = self.ubus().await;
        let killed = Arc::clone(&self.world().killed);
        tokio::select! {
            code = run(&self.env, &bus, Duration::from_micros(100)) => Some(code),
            () = killed.notified() => None,
        }
    }

    /// `mode-switch-watchdog`, once mode-switch is gone: what the script does.
    async fn watchdog(&self) {
        let started = |line: &String| line.contains(WATCHDOG);
        let st = self.state();
        if !self.world().ran.iter().any(started)
            || st["state"] != "switching"
            || st["pid"] != std::process::id()
            || !self.env.root.exists(format!("{COPY}/.complete"))
        {
            return;
        }
        for cfg in CONFIGS {
            self.env.root.remove(format!("{SAVEDIR}/{cfg}"));
            let to = format!("/etc/config/{cfg}");
            match self.env.root.read_bytes(format!("{COPY}/{cfg}")).unwrap() {
                Some(text) => write(&self.env.root, &to, text),
                None => self.env.root.remove(to),
            }
        }
        self.reload();
        assert_eq!(stopped_halfway(&self.env).await, 0);
    }

    fn mode(&self) -> &'static str {
        self.env.mode(&mut Cursor::new(self.env.root.clone()))
    }
}

const NETWORK: &str = "
config interface 'loopback'
	option device 'lo'
	option proto 'static'

config globals 'globals'
	option ula_prefix 'fd12:3456::/48'

config device
	option name 'br-lan'
	option type 'bridge'
	list ports 'lan1'
	list ports 'lan2'

config interface 'lan'
	option device 'br-lan'
	option proto 'static'
	list ipaddr '192.168.1.1/24'
	option ip6assign '60'

config interface 'wan'
	option device 'eth1'
	option proto 'pppoe'
	option username 'it''s me'
	option password 'a secret'

config interface 'wan6'
	option device 'eth1'
	option proto 'dhcpv6'
";
const DHCP: &str = "
config dnsmasq
	option domain 'lan'

config dhcp 'lan'
	option interface 'lan'
	option start '100'
	option limit '150'
	option dhcpv4 'server'
	option ra 'server'
";
const FIREWALL: &str = "
config defaults
	option input 'REJECT'

config zone
	option name 'lan'
	list network 'lan'
";
const MILKFLINT: &str = "
config wifi 'wifi'
	option wed '0'
";

fn flint() -> Vec<(&'static str, &'static str)> {
    vec![
        ("network", NETWORK),
        ("dhcp", DHCP),
        ("firewall", FIREWALL),
        ("milkflint", MILKFLINT),
    ]
}

fn to_ap_request() -> Value {
    json!({ "mode": "ap", "proto": "dhcp", "bridge_offload": true })
}

#[tokio::test]
async fn to_access_point_mode_and_back() {
    let r = Router::new(&flint());
    let before = r.configs();
    assert_eq!(r.switch(&to_ap_request()).await, Some(0));

    let st = r.state();
    assert_eq!(st["state"], "done");
    assert_eq!((&st["mode"], &st["from"]), (&json!("ap"), &json!("router")));
    assert_eq!(st["address"], "192.168.8.50");
    assert_eq!((&st["prefix"], &st["gateway"]), (&json!(24), &json!(MAIN)));
    assert!(!r.env.root.exists(COPY), "the copies go once it works");
    let network = r.config("network");
    let bridge = network.of_type("device").next().unwrap().1;
    assert_eq!(as_list(bridge.get("ports")), ["lan1", "lan2", "eth1"]);
    assert_eq!(network.get_str("lan", "proto"), Some("dhcp"));
    assert_eq!(network.get_str("lan", "ip6assign"), None);
    assert_eq!(network.get_str("wan", "proto"), Some("none"));
    assert_eq!(network.get_str("wan6", "proto"), Some("none"));
    assert_eq!(r.config("dhcp").get_str("lan", "ignore"), Some("1"));
    assert_eq!(r.config("dhcp").get_str("lan", "ra"), Some("disabled"));
    assert_eq!(r.mode(), "ap");
    assert_eq!(r.world().told, SERVICE_CONFIGS);

    assert_eq!(r.switch(&json!({ "mode": "router" })).await, Some(0));
    assert_eq!(r.state()["state"], "done");
    assert_eq!(r.state()["address"], "192.168.1.1");
    assert_same_router(&r, &before, "a Flint 2");
    // and again, with the file router mode was kept in there already
    assert_eq!(r.switch(&to_ap_request()).await, Some(0));
    assert_eq!(r.switch(&json!({ "mode": "router" })).await, Some(0));
    assert_same_router(&r, &before, "a second time");
}

/// Router mode as it was `before` access point mode, with nothing of the
/// provider's login left in the file it was kept in.
#[track_caller]
fn assert_same_router(r: &Router, before: &Configs, what: &str) {
    for (name, (was, is)) in CONFIGS.iter().zip(before.iter().zip(&r.configs())) {
        if !matches!(*name, "milkflint" | SAVED) {
            assert_eq!(is, was, "{what}: {name}");
        }
    }
    assert_eq!(r.config(SAVED).sections, Vec::<Section>::new(), "{what}");
    assert_eq!(r.mode(), "router");
}

/// Each step of a switch fails, or is the last one it lives to see: in the
/// end the router `make` gives is in the new mode, or as it was.
async fn each_step_goes_wrong(make: impl Fn() -> Router, request: Value) {
    let clean = make();
    assert_eq!(clean.switch(&request).await, Some(0));
    let steps = clean.world().ran.clone();
    for (at, step) in steps.iter().enumerate() {
        for fault in [Fault::Fails, Fault::Killed] {
            let what = format!("{fault:?} at {at}: {step}");
            let r = make();
            let (before, from) = (r.configs(), r.mode());
            let services = |w: &World| (w.enabled.clone(), w.running.clone());
            let on = services(&r.world());
            r.world().fault = Some((at, fault));
            let code = r.switch(&request).await;
            r.watchdog().await;
            let st = r.state();
            if code == Some(0) || st["state"] == "done" {
                assert_eq!(st["state"], "done", "{what}");
                assert_eq!(r.configs(), clean.configs(), "{what}");
                assert_eq!(services(&r.world()), services(&clean.world()), "{what}");
            } else {
                assert_eq!(r.configs(), before, "{what}: {st}");
                assert_eq!(r.mode(), from, "{what}");
                assert_eq!(services(&r.world()), on, "{what}");
                // killed before it had a watchdog, it had changed nothing
                if r.world().ran.iter().any(|l| l.contains(WATCHDOG)) {
                    assert_eq!(st["state"], "failed", "{what}");
                    assert_eq!(st["mode"], from, "{what}");
                }
            }
            // and the LAN is as the configs have it
            let lan = netifd(&r.env.root, true);
            assert_eq!(r.world().lan, lan, "{what}");
        }
    }
}

#[tokio::test]
async fn a_step_to_access_point_mode_goes_wrong() {
    each_step_goes_wrong(|| Router::new(&flint()), to_ap_request()).await;
}

#[tokio::test]
async fn a_step_back_to_router_mode_goes_wrong() {
    let r = Router::new(&flint());
    assert_eq!(r.switch(&to_ap_request()).await, Some(0));
    let texts: Vec<(&str, String)> = CONFIGS
        .iter()
        .filter_map(|c| Some((*c, r.env.root.read(format!("/etc/config/{c}")).ok()??)))
        .collect();
    let configs: Vec<(&str, &str)> = texts.iter().map(|(c, t)| (*c, t.as_str())).collect();
    each_step_goes_wrong(|| Router::new(&configs), json!({ "mode": "router" })).await;
}

#[tokio::test]
async fn a_step_out_of_an_access_point_set_up_by_hand_goes_wrong() {
    each_step_goes_wrong(handmade, json!({ "mode": "router" })).await;
}

#[tokio::test]
async fn a_change_saved_in_part_does_not_stay_on_top_of_the_configs_put_back() {
    let r = Router::new(&flint());
    let before = r.configs();
    // `uci` runs out of time before its commits: what it read of the change
    // is saved in /tmp/.uci, which every service reads on top of the config
    r.world().uci_stops_after = Some(40);
    assert_eq!(r.switch(&to_ap_request()).await, Some(1));
    assert_eq!(r.state()["error"], "could not save the configs");
    assert_eq!(r.configs(), before);
    assert_eq!(r.env.root.list(SAVEDIR), Vec::<String>::new());
}

#[tokio::test]
async fn a_power_cut_as_it_saves_leaves_no_dhcp_server_on_the_main_routers_network() {
    for lines in 0.. {
        let r = Router::new(&flint());
        r.world().uci_stops_after = Some(lines);
        let saved = to_ap(&r.env, &to_ap_request()).await.is_none();
        // only what's in /etc/config outlives it
        drop(std::fs::remove_dir_all(r.env.root.path(SAVEDIR)));
        let network = r.config("network");
        let bridge = network.of_type("device").next().unwrap().1;
        let joined = as_list(bridge.get("ports")).contains(&"eth1".to_owned());
        let serves = r.config("dhcp").get_str("lan", "ignore") != Some("1");
        assert!(!joined || !serves, "cut after {lines} lines");
        if saved {
            assert!(joined);
            return;
        }
    }
}

#[tokio::test]
async fn copies_that_cannot_go_back_are_kept() {
    let r = Router::new(&flint());
    let before = r.configs();
    r.world().main_router = false;
    r.world().at_reload = Some(|root| {
        // from here on this config can't be written
        root.remove("/etc/config/firewall");
        root.mkdir_all("/etc/config/firewall/in-the-way");
    });
    assert_eq!(r.switch(&to_ap_request()).await, Some(1));
    assert_eq!(r.state()["state"], "failed");
    // every other one is back
    assert_eq!(r.config("network"), before[0].clone().unwrap());
    let kept = r.env.root.read(format!("{COPY}/firewall")).unwrap();
    assert_eq!(kept.as_deref(), Some(FIREWALL), "the only copy left");
    let told = "/usr/bin/logger -t mode-switch couldn't put back firewall: it is in /tmp/milkflint/mode-before";
    let ran = r.world().ran.clone();
    assert!(ran.iter().any(|l| l == told), "{ran:?}");
}

#[tokio::test]
async fn configs_keep_their_permissions() {
    use std::os::unix::fs::PermissionsExt as _;
    let r = Router::new(&flint());
    let file = |c: &str| r.env.root.path(format!("/etc/config/{c}"));
    let mode = |c: &str| std::fs::metadata(file(c)).unwrap().permissions().mode() & 0o777;
    for (cfg, mode) in [("network", 0o600), ("firewall", 0o640)] {
        std::fs::set_permissions(file(cfg), std::fs::Permissions::from_mode(mode)).unwrap();
    }
    r.world().main_router = false;
    r.world().at_reload = Some(|root| root.remove("/etc/config/dhcp"));
    assert_eq!(r.switch(&to_ap_request()).await, Some(1));
    // changed and put back; dhcp from nothing
    assert_eq!(
        ["network", "firewall", "dhcp"].map(mode),
        [0o600, 0o640, 0o600]
    );

    r.world().main_router = true;
    r.world().at_reload = None;
    assert_eq!(r.switch(&to_ap_request()).await, Some(0));
    assert_eq!(mode(SAVED), 0o600);
}

#[tokio::test]
async fn a_config_that_did_not_change_is_not_written_again() {
    use std::os::unix::fs::MetadataExt as _;
    // with no room left on the flash, nothing could be
    let r = Router::new(&flint());
    let file = |c: &str| {
        std::fs::metadata(r.env.root.path(format!("/etc/config/{c}")))
            .unwrap()
            .ino()
    };
    let before = ["network", "firewall"].map(file);
    r.world().uci_stops_after = Some(0);
    assert_eq!(r.switch(&to_ap_request()).await, Some(1));
    assert_eq!(["network", "firewall"].map(file), before);
}

#[tokio::test]
async fn router_modes_settings_have_somewhere_to_go() {
    // left broken by something else: nothing in it counts in router mode
    let mut configs = flint();
    configs.push((SAVED, "config interface 'network_wan\n"));
    let r = Router::new(&configs);
    assert_eq!(r.switch(&to_ap_request()).await, Some(0));
    let saved = r.config(SAVED);
    assert_eq!(saved.get_str("network_wan", "password"), Some("a secret"));

    // nowhere to keep them: no switch, or the login would be gone for good
    let r = Router::new(&flint());
    let before = r.configs();
    r.env
        .root
        .mkdir_all(format!("/etc/config/{SAVED}/in-the-way"));
    assert_eq!(r.switch(&to_ap_request()).await, Some(1));
    assert_eq!(r.configs(), before);
    let why = to_ap(&r.env, &to_ap_request()).await;
    assert_eq!(why, Some("could not keep router mode's settings"));
    assert_eq!(r.configs(), before);
}

#[tokio::test]
async fn a_switch_without_its_watchdog_changes_nothing() {
    for fault in [Fault::Fails, Fault::NoWatchdog] {
        let r = Router::new(&flint());
        let before = r.configs();
        r.world().fault = Some((0, fault));
        assert_eq!(r.switch(&to_ap_request()).await, Some(1), "{fault:?}");
        assert!(r.world().ran[0].contains(WATCHDOG));
        assert_eq!(r.state()["state"], "failed");
        assert_eq!(r.configs(), before);
        assert!(!r.env.root.exists(COPY));
    }
}

#[tokio::test]
async fn the_watchdog_needs_a_pid_before_any_changes_are_made() {
    let r = Router::new(&flint());
    let before = r.configs();
    write(&r.env.root, REQUEST, to_ap_request().to_string());
    r.env.root.mkdir_all(STATE);
    assert_eq!(r.run().await, Some(1));
    assert_eq!(r.world().ran, Vec::<String>::new());
    assert_eq!(r.configs(), before);
}

#[tokio::test]
async fn losing_the_state_file_during_reload_restores_the_configs_and_services() {
    for (r, request) in [
        (Router::new(&flint()), to_ap_request()),
        (handmade(), json!({ "mode": "router" })),
    ] {
        let before = r.configs();
        let services = |w: &World| (w.enabled.clone(), w.running.clone());
        let on = services(&r.world());
        r.world().at_reload = Some(|root| {
            root.remove(STATE);
            root.mkdir_all(STATE);
        });
        assert_eq!(r.switch(&request).await, Some(1));
        assert_eq!(r.configs(), before);
        assert_eq!(services(&r.world()), on);
        assert_eq!(r.world().lan, netifd(&r.env.root, true));
    }
}

#[tokio::test]
async fn unreadable_settings_keep_an_access_point_and_its_saved_login_intact() {
    for cfg in [SAVED, "wireless", "dhcp", "milkflint"] {
        let r = Router::new(&flint());
        assert_eq!(r.switch(&to_ap_request()).await, Some(0));
        let file = format!("/etc/config/{cfg}");
        let previous = r.env.root.read(&file).unwrap();
        let broken = format!(
            "{}config 'unfinished\n",
            previous.as_deref().unwrap_or_default()
        );
        // The file changed between the page's request and the worker reading it.
        write(&r.env.root, REQUEST, r#"{ "mode": "router" }"#);
        write(&r.env.root, &file, &broken);
        let before = r.configs();
        assert_eq!(r.run().await, Some(1), "{cfg}");
        assert_eq!(r.state()["state"], "failed");
        assert_eq!(r.configs(), before, "{cfg}");
        assert_eq!(r.env.root.read(&file).unwrap(), Some(broken));
        if let Some(text) = previous {
            write(&r.env.root, &file, text);
        } else {
            r.env.root.remove(&file);
        }
        assert_eq!(r.switch(&json!({ "mode": "router" })).await, Some(0));
        assert_eq!(
            r.config("network").get_str("wan", "password"),
            Some("a secret")
        );
    }
}

#[tokio::test]
async fn every_kind_of_router_comes_back_as_it_was() {
    let changed = |text: &str, from: &str, to: &str| {
        assert!(text.contains(from), "{from}");
        text.replace(from, to)
    };
    let wan6 = "\nconfig interface 'wan6'\n\toption device 'eth1'\n\toption proto 'dhcpv6'\n";
    let no_wan6 = changed(NETWORK, wan6, "");
    let lan2 = "list ports 'lan2'\n";
    let bridged = changed(NETWORK, lan2, &format!("{lan2}\tlist ports 'eth1'\n"));
    // the VLANs page's LAN: on VLAN 1 of its bridge
    let vlans = changed(
        NETWORK,
        "option device 'br-lan'\n",
        "option device 'br-lan.1'\n",
    ) + "\nconfig bridge-vlan\n\toption device 'br-lan'\n\toption vlan '1'\n\tlist ports 'lan1:u*'\n";
    // LuCI's: an unnamed pool, and a relay to a server elsewhere
    let luci = changed(DHCP, "config dhcp 'lan'", "config dhcp")
        + "\nconfig relay 'mf_lan_relay'\n\toption local_addr '192.168.1.1'\n\toption server_addr '10.0.0.1'\n";
    let no_pool = "\nconfig dnsmasq\n\toption domain 'lan'\n";
    let sqm = "\nconfig queue 'eth1'\n\toption enabled '1'\n\toption interface 'eth1'\n\
               \nconfig queue 'other'\n\toption enabled '1'\n\toption interface 'lan1'\n";
    let upnpd = "\nconfig upnpd 'config'\n\toption enabled '1'\n";
    let wireless = "\nconfig wifi-iface 'home'\n\toption network 'lan'\n\
                    \nconfig wifi-iface 'guest'\n\toption network 'guest'\n\
                    \nconfig wifi-iface 'off'\n\toption network 'iot'\n\toption disabled '1'\n\
                    \nconfig wifi-iface 'old'\n\toption network 'guest'\n\toption disabled 'yes'\n\
                    \nconfig wifi-iface 'media'\n\toption network 'guest'\n\toption disabled '0'\n";
    for (what, configs) in [
        (
            "no wan6",
            vec![("network", no_wan6.as_str()), ("dhcp", DHCP)],
        ),
        // the WAN port already in the bridge
        (
            "bridged",
            vec![("network", bridged.as_str()), ("dhcp", DHCP)],
        ),
        ("no pool", vec![("network", NETWORK), ("dhcp", no_pool)]),
        ("no dhcp config", vec![("network", NETWORK)]),
        ("VLANs", vec![("network", vlans.as_str()), ("dhcp", DHCP)]),
        (
            "LuCI's DHCP",
            vec![("network", NETWORK), ("dhcp", luci.as_str())],
        ),
        (
            "all of it",
            vec![
                ("network", NETWORK),
                ("dhcp", DHCP),
                ("sqm", sqm),
                ("upnpd", upnpd),
                ("wireless", wireless),
            ],
        ),
    ] {
        let mut configs = configs;
        configs.extend([("firewall", FIREWALL), ("milkflint", MILKFLINT)]);
        let r = Router::new(&configs);
        let before = r.configs();
        assert_eq!(
            r.switch(&to_ap_request()).await,
            Some(0),
            "{what}: {}",
            r.state()
        );
        if what == "all of it" {
            let off = |config: &str, section: &str, option: &str| {
                r.config(config).get_str(section, option).map(str::to_owned)
            };
            assert_eq!(off("sqm", "eth1", "enabled").as_deref(), Some("0"));
            assert_eq!(off("sqm", "other", "enabled").as_deref(), Some("1"));
            assert_eq!(off("upnpd", "config", "enabled").as_deref(), Some("0"));
            assert_eq!(off("wireless", "guest", "disabled").as_deref(), Some("1"));
            assert_eq!(off("wireless", "old", "disabled").as_deref(), Some("yes"));
            assert_eq!(off("wireless", "media", "disabled").as_deref(), Some("1"));
            assert_eq!(off("wireless", "home", "disabled"), None);
        }
        assert_eq!(
            r.switch(&json!({ "mode": "router" })).await,
            Some(0),
            "{what}"
        );
        assert_same_router(&r, &before, what);
    }
}

#[tokio::test]
async fn the_internet_port_leaves_the_bridge_whatever_was_edited_meanwhile() {
    let r = Router::new(&flint());
    assert_eq!(r.switch(&to_ap_request()).await, Some(0));
    // the bridge's section has no name of its own: `cfg030f15` says it is the
    // third, and it isn't once one before it is gone
    let text = r.env.root.read("/etc/config/network").unwrap().unwrap();
    let globals = "\nconfig globals 'globals'\n\toption ula_prefix 'fd12:3456::/48'\n";
    assert!(text.contains(globals));
    write(
        &r.env.root,
        "/etc/config/network",
        text.replace(globals, ""),
    );
    assert_eq!(r.switch(&json!({ "mode": "router" })).await, Some(0));
    let network = r.config("network");
    let bridge = network.of_type("device").next().unwrap().1;
    assert_eq!(as_list(bridge.get("ports")), ["lan1", "lan2"]);
}

const FIXED: &str = "192.168.8.20";

fn fixed_request(mode: &str) -> Value {
    json!({
        "mode": mode, "proto": "static", "ipaddr": FIXED, "netmask": "255.255.255.0",
        "gateway": MAIN, "dns": [ MAIN, "9.9.9.9" ],
    })
}

#[tokio::test]
async fn no_main_router_no_access_point() {
    let r = Router::new(&flint());
    let before = r.configs();
    r.world().main_router = false;
    assert_eq!(r.switch(&to_ap_request()).await, Some(1));
    let st = r.state();
    assert_eq!(
        st["error"],
        "no address and gateway from the main router within 120 s"
    );
    assert_eq!(
        (&st["state"], &st["mode"]),
        (&json!("failed"), &json!("router"))
    );
    assert_eq!(r.configs(), before);
    assert_eq!(r.world().lan["up"], true, "and the LAN is up as it was");
    assert!(!r.env.root.exists(COPY));
    // with an address but no answer from the gateway, the same
    for says in [
        "",
        "192.168.8.1 dev br-lan INCOMPLETE",
        "192.168.8.1 dev br-lan lladdr x FAILED",
    ] {
        r.world().main_router = true;
        r.world().neighbour = Some(says);
        assert_eq!(r.switch(&to_ap_request()).await, Some(1), "{says}");
        assert_eq!(r.configs(), before);
    }
}

#[tokio::test]
async fn an_access_point_with_a_fixed_address() {
    let r = Router::new(&flint());
    // a main router that answers no ping still answers ARP
    r.world().neighbour = Some("192.168.8.1 dev br-lan lladdr 00:11:22:33:44:55 REACHABLE");
    assert_eq!(
        r.switch(&fixed_request("ap")).await,
        Some(0),
        "{}",
        r.state()
    );
    assert_eq!(
        (&r.state()["address"], &r.state()["gateway"]),
        (&json!(FIXED), &json!(MAIN))
    );
    let network = r.config("network");
    let lan = network.section("lan").unwrap();
    assert_eq!(as_list(lan.get("dns")), [MAIN, "9.9.9.9"]);
    assert_eq!(network.get_str("lan", "netmask"), Some("255.255.255.0"));

    // edited to take one from the main router, which has gone: as it was
    let before = r.configs();
    r.world().main_router = false;
    let edit = json!({ "mode": "address", "proto": "dhcp" });
    assert_eq!(r.switch(&edit).await, Some(1));
    assert_eq!(
        (&r.state()["mode"], &r.state()["from"]),
        (&json!("ap"), &json!("ap"))
    );
    assert_eq!(r.configs(), before);
    // nor when it can't be saved
    r.world().main_router = true;
    r.world().uci_stops_after = Some(1);
    assert_eq!(r.switch(&edit).await, Some(1));
    assert_eq!(
        r.state()["error"],
        "could not save the access point address"
    );
    assert_eq!(r.configs(), before);
    // and when it's there again
    r.world().uci_stops_after = None;
    r.world().neighbour = None;
    assert_eq!(r.switch(&edit).await, Some(0));
    assert_eq!(r.state()["address"], "192.168.8.50");
    assert_eq!(r.config("network").get_str("lan", "netmask"), None);
    let kept = r.config(SAVED);
    assert_eq!(kept.get_str("network_wan", "password"), Some("a secret"));
}

/// An access point set up by hand, as OpenWrt's guide has it: nothing of
/// router mode kept, and a router's services off.
fn handmade() -> Router {
    let network = "
config device
	option name 'br-lan'
	option type 'bridge'
	list ports 'lan1'
	list ports 'eth1'

config interface 'lan'
	option device 'br-lan'
	option proto 'dhcp'
";
    let dhcp = "\nconfig dhcp 'lan'\n\toption interface 'lan'\n\toption ignore '1'\n";
    let r = Router::new(&[
        ("network", network),
        ("dhcp", dhcp),
        ("milkflint", MILKFLINT),
    ]);
    write(
        &r.env.root,
        "/etc/board.json",
        r#"{ "network": { "wan": { "device": "eth1" } } }"#,
    );
    r.world().enabled.clear();
    r.world().running.clear();
    r
}

#[tokio::test]
async fn a_router_out_of_an_access_point_set_up_by_hand() {
    let r = handmade();
    assert_eq!(r.mode(), "ap");
    assert_eq!(
        r.switch(&json!({ "mode": "router" })).await,
        Some(0),
        "{}",
        r.state()
    );
    let network = r.config("network");
    let bridge = network.of_type("device").next().unwrap().1;
    assert_eq!(
        as_list(bridge.get("ports")),
        ["lan1"],
        "the internet port is out"
    );
    assert_eq!(network.get_str("lan", "proto"), Some("static"));
    assert_eq!(network.get_str("wan", "device"), Some("eth1"));
    assert_eq!(network.get_str("wan", "proto"), Some("dhcp"));
    assert_eq!(network.get_str("wan6", "proto"), Some("dhcpv6"));
    assert_eq!(r.config("dhcp").get_str("lan", "ignore"), None);
    assert_eq!(r.config("dhcp").get_str("lan", "dhcpv4"), Some("server"));
    assert_eq!(r.state()["services_on"], json!(ROUTER_SERVICES));
    assert_eq!(r.world().enabled.len(), 3);
    assert_eq!(r.world().running.len(), 3);
}

#[tokio::test]
async fn the_firewall_starts_before_the_network_changes_and_dns_and_dhcp_after() {
    let r = handmade();
    assert_eq!(r.switch(&json!({ "mode": "router" })).await, Some(0));
    let ran = r.world().ran.clone();
    let first = |line: &str| ran.iter().position(|l| l == line).unwrap();
    let start = |service: &str| first(&format!("/etc/init.d/{service} start"));
    let network = first("/sbin/reload_config");
    assert!(start("firewall") < network, "{ran:?}");
    assert!(network < start("dnsmasq") && network < start("odhcpd"));
    // and again, with the internet port's own network there
    let again = "/etc/init.d/firewall start";
    assert!(ran.iter().rposition(|l| l == again).unwrap() > network);
}

#[tokio::test]
async fn no_router_without_a_loaded_firewall_or_the_services_it_needed_at_boot() {
    let request = json!({ "mode": "router" });
    let clean = handmade();
    assert_eq!(clean.switch(&request).await, Some(0));
    let steps = clean.world().ran.clone();
    let at = |line: &str| steps.iter().position(|l| l == line).unwrap();
    let firewall = "/usr/sbin/nft list chain inet fw4 input";
    assert!(at(firewall) < at("/sbin/reload_config"));
    for (step, fault, why) in [
        (
            "/etc/init.d/firewall enabled",
            Fault::Missing,
            "could not check firewall",
        ),
        (firewall, Fault::Fails, "the firewall did not load"),
        (
            "/etc/init.d/dnsmasq enable",
            Fault::Fails,
            "could not enable dnsmasq",
        ),
        (
            "/etc/init.d/odhcpd start",
            Fault::Fails,
            "could not start odhcpd",
        ),
    ] {
        let r = handmade();
        let before = r.configs();
        r.world().fault = Some((at(step), fault));
        assert_eq!(r.switch(&request).await, Some(1), "{step}");
        assert_eq!(r.state()["error"], why);
        assert_eq!(r.configs(), before);
        assert!(r.world().enabled.is_empty());
        assert!(r.world().running.is_empty());
        assert_eq!(r.mode(), "ap");
    }
}

#[tokio::test]
async fn the_internet_port_leaves_every_vlan_of_an_access_point_set_up_by_hand() {
    let r = handmade();
    let vlans = r
        .env
        .root
        .read("/etc/config/network")
        .unwrap()
        .unwrap()
        .replace("option device 'br-lan'\n", "option device 'br-lan.1'\n")
        + "
config bridge-vlan
	option device 'br-lan'
	option vlan '1'
	list ports 'lan1:u*'
	list ports 'eth1:u*'

config bridge-vlan
	option device 'br-lan'
	option vlan '9'
	list ports 'eth1:t'
";
    write(&r.env.root, "/etc/config/network", vlans);
    r.reload();
    assert_eq!(
        r.switch(&json!({ "mode": "router" })).await,
        Some(0),
        "{}",
        r.state()
    );
    let network = r.config("network");
    assert_eq!(network.get_str("lan", "device"), Some("br-lan.1"));
    // netifd makes a VLAN's ports ports of its bridge, so in any of them the
    // provider's network would be in the LAN
    let ports: Vec<_> = network
        .of_type("bridge-vlan")
        .map(|(_, s)| as_list(s.get("ports")))
        .collect();
    assert_eq!(ports, [vec!["lan1:u*".to_owned()], vec![]]);
}

#[tokio::test]
async fn an_access_point_without_a_bridge_or_a_known_internet_port() {
    // its LAN on a port, no bridge for router mode's: it can't come up
    let r = Router::new(&[(
        "network",
        "\nconfig interface 'lan'\n\toption device 'eth1'\n\toption proto 'dhcp'\n",
    )]);
    let before = r.configs();
    r.env.root.remove("/etc/rc.d/S19dnsmasq");
    assert_eq!(r.mode(), "ap");
    assert_eq!(r.switch(&json!({ "mode": "router" })).await, Some(1));
    assert_eq!(r.configs(), before);

    // nothing says which port is the internet's: the router works, and the
    // Internet page asks for one
    let r = handmade();
    r.env.root.remove("/etc/board.json");
    assert_eq!(r.switch(&json!({ "mode": "router" })).await, Some(0));
    assert_eq!(r.config("network").get_str("wan", "device"), None);
    assert_eq!(r.config("network").get_str("wan", "proto"), Some("dhcp"));
}

#[tokio::test]
async fn what_changed_while_an_access_point_is_put_back_or_left_alone() {
    let gone = |r: &Router, config: &str, section: &str| {
        let at = format!("/etc/config/{config}");
        let mut p = r.config(config);
        let before = p.sections.len();
        p.sections.retain(|s| s.name != section);
        assert_eq!(p.sections.len(), before - 1, "{section}");
        write(&r.env.root, &at, uci::fake::text(&p));
    };
    // removed in LuCI while it was off: router mode needs the first back,
    // and has no use for settings of the others
    let queue = "\nconfig queue 'eth1'\n\toption enabled '1'\n\toption interface 'eth1'\n";
    let guest = "\nconfig wifi-iface 'guest'\n\toption network 'guest'\n";
    let mut configs = flint();
    configs.extend([("sqm", queue), ("wireless", guest)]);
    let r = Router::new(&configs);
    let network = r.config("network");
    assert_eq!(r.switch(&to_ap_request()).await, Some(0));
    gone(&r, "network", "wan");
    gone(&r, "sqm", "eth1");
    gone(&r, "wireless", "guest");
    assert_eq!(r.switch(&json!({ "mode": "router" })).await, Some(0));
    assert_eq!(r.config("network").section("wan"), network.section("wan"));
    assert_eq!(r.config("sqm").sections, Vec::<Section>::new());
    assert_eq!(r.config("wireless").sections, Vec::<Section>::new());

    // a DHCP server switched on for the access point, where router mode
    // had none; and no firewall
    let r = Router::new(&[("network", NETWORK), ("dhcp", ""), ("milkflint", MILKFLINT)]);
    let before = r.configs();
    assert_eq!(r.switch(&to_ap_request()).await, Some(0));
    write(
        &r.env.root,
        "/etc/config/dhcp",
        "\nconfig dhcp 'lan'\n\toption interface 'lan'\n\toption mf_ap_server '1'\n",
    );
    assert_eq!(r.switch(&json!({ "mode": "router" })).await, Some(0));
    assert_same_router(&r, &before, "no DHCP server");
}

#[tokio::test]
async fn a_router_that_does_not_come_up_is_an_access_point_again() {
    let r = handmade();
    let before = r.configs();
    r.world().lan_stays_down = true;
    // no odhcpd on this one: nothing to switch on or off
    r.env.root.remove("/etc/init.d/odhcpd");
    assert_eq!(r.switch(&json!({ "mode": "router" })).await, Some(1));
    assert_eq!(r.state()["error"], "the LAN didn't come up within 45 s");
    assert_eq!(r.state()["mode"], "ap");
    assert_eq!(r.configs(), before);
    // what router mode switched on is off again
    assert_eq!(r.world().enabled, BTreeSet::new());
    assert_eq!(r.world().running, BTreeSet::new());
}

#[tokio::test]
async fn the_lan_works_once_it_is_what_the_config_asks_for() {
    let r = Router::new(&flint());
    let (bus, _kept) = r.ubus().await;
    let sw = Switch {
        env: &r.env,
        bus: &bus,
        st: Map::new(),
        turned: Vec::new(),
    };
    let lan = |proto: &str, address: &str, gateway: &str| {
        json!({
            "up": true, "proto": proto,
            "ipv4-address": [ { "address": address, "mask": 24 } ],
            "route": [ { "target": "0.0.0.0", "mask": 0, "nexthop": gateway } ],
        })
    };
    let up = lan("static", "192.168.1.1", MAIN);
    let mut down = up.clone();
    down["up"] = json!(false);
    let mut no_address = up.clone();
    no_address["ipv4-address"] = json!([]);
    let mut no_gateway = up.clone();
    no_gateway["route"] = json!([]);
    let asked = json!({ "gateway": MAIN });
    for (what, status, target, request, works) in [
        ("up", &up, "router", &Value::Null, true),
        ("up, the main router answers", &up, "ap", &Value::Null, true),
        ("down", &down, "router", &Value::Null, false),
        ("no address yet", &no_address, "router", &Value::Null, false),
        // netifd hasn't read the new config yet
        (
            "still DHCP",
            &lan("dhcp", "192.168.1.1", MAIN),
            "router",
            &Value::Null,
            false,
        ),
        (
            "still another",
            &lan("static", "192.168.8.99", MAIN),
            "router",
            &Value::Null,
            false,
        ),
        ("no gateway", &no_gateway, "ap", &Value::Null, false),
        ("the one asked for", &no_gateway, "ap", &asked, true),
        (
            "a gateway by name",
            &lan("static", "192.168.1.1", "main"),
            "ap",
            &Value::Null,
            false,
        ),
        (
            "one that isn't there",
            &lan("static", "192.168.1.1", "192.168.1.9"),
            "ap",
            &Value::Null,
            false,
        ),
    ] {
        r.world().lan = status.clone();
        let got = sw.works(target, request).await;
        assert_eq!(got.is_some(), works, "{what}");
        if target == "ap" && works {
            assert_eq!(got.unwrap()["gateway"], MAIN, "{what}");
        }
    }
}

#[tokio::test]
async fn nothing_is_switched_without_a_request() {
    let r = Router::new(&flint());
    let before = r.configs();
    for request in ["", "{}", r#"{ "mode": "bridge" }"#] {
        write(&r.env.root, REQUEST, request);
        assert_eq!(r.run().await, Some(1), "{request}");
        assert_eq!(r.state()["error"], "no request");
        assert_eq!(r.world().ran, Vec::<String>::new());
    }
    // nor without a copy of what there is
    write(&r.env.root, REQUEST, r#"{ "mode": "router" }"#);
    r.env.root.mkdir_all("/etc/config/upnpd");
    assert_eq!(r.run().await, Some(1));
    assert_eq!(r.state()["error"], "could not back up configs");
    assert!(!r.env.root.exists(COPY));
    std::fs::remove_dir(r.env.root.path("/etc/config/upnpd")).unwrap();
    assert_eq!(r.configs(), before);
}

#[tokio::test]
async fn no_switch_that_would_carry_nothing() {
    let filtered = NETWORK.to_owned()
        + "\nconfig bridge-vlan\n\toption device 'br-lan'\n\toption vlan '1'\n\tlist ports 'lan1:u*'\n";
    let vlan_network = "\nconfig vlan_network 'net1'\n\toption label 'Cameras'\n";
    let no_bridge = NETWORK.replace("option name 'br-lan'", "option name 'br-other'");
    let list = NETWORK.replace("option device 'br-lan'\n", "list device 'br-lan'\n");
    for (network, milkflint, why) in [
        (
            filtered.as_str(),
            MILKFLINT,
            "the LAN isn't on one of its bridge's VLANs, so the WAN port can't join it",
        ),
        (
            NETWORK,
            vlan_network,
            "VLAN networks are for router mode: remove them first",
        ),
        (no_bridge.as_str(), MILKFLINT, "no WAN port or LAN bridge"),
        (list.as_str(), MILKFLINT, "no WAN port or LAN bridge"),
    ] {
        let r = Router::new(&[
            ("network", network),
            ("dhcp", DHCP),
            ("milkflint", milkflint),
        ]);
        let before = r.configs();
        // the page asks for none of these: a config changed since
        write(&r.env.root, REQUEST, to_ap_request().to_string());
        assert_eq!(r.run().await, Some(1));
        assert_eq!(r.state()["error"], why);
        // all but the empty file for router mode's settings
        let kept = CONFIGS.len() - 1;
        assert_eq!(r.configs()[..kept], before[..kept], "{why}");
    }
}

#[test]
fn the_tool_without_a_request() {
    let args = |a: &[&str]| a.iter().map(OsString::from).collect::<Vec<_>>();
    if std::env::var_os("MILKFLINT_LINUX").is_none() {
        return;
    }
    let state = || Root::system().read_json(STATE).unwrap_or_default();
    assert_eq!(main(&args(&[])), 1);
    assert_eq!(
        (&state()["state"], &state()["error"]),
        (&json!("failed"), &json!("no request"))
    );
    // its watchdog's last step, which asks first whether one was going on
    assert_eq!(main(&args(&["stopped-halfway"])), 0);
    assert_eq!(
        (&state()["state"], &state()["error"]),
        (&json!("failed"), &json!("the switch stopped halfway"))
    );
}
