//! `ovpn-sync` on a fixture root, procd's `service` object scripted.

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use milkflint_sys::{Clock, FakeClock, FakeRunner, Host, Root};
use milkflint_ubus::testing::FakeUbusd;
use milkflint_ubus::{ArgType, Call, HandlerError, Object, Policy, Status};

use super::*;

type Signals = Arc<Mutex<Vec<(String, i64)>>>;

const SERVICE_LIST: &Policy = &[("name", ArgType::String)];
const SERVICE_SIGNAL: &Policy = &[
    ("name", ArgType::String),
    ("instance", ArgType::String),
    ("signal", ArgType::Int32),
];

/// procd's `service`: openvpn's instances as `instances` has them now. One
/// with `gone` ends before a signal reaches it.
fn procd(instances: Arc<Mutex<Value>>, signals: Signals) -> Vec<Object> {
    let signalled = Arc::clone(&instances);
    vec![
        Object::new("service")
            .method("list", SERVICE_LIST, move |_c: Call, a: Value| {
                let instances = instances.lock().unwrap().clone();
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
                let list = signalled.lock().unwrap().clone();
                async move {
                    let inst = a
                        .get("instance")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let sig = a.get("signal").and_then(Value::as_i64).unwrap_or(0);
                    if list[&inst]["gone"] == true {
                        return Err(HandlerError::from(Status::NotFound));
                    }
                    signals.lock().unwrap().push((inst, sig));
                    Ok(json!({}))
                }
            }),
    ]
}

struct Bench {
    _dir: tempfile::TempDir,
    _fake: FakeUbusd,
    _procd: Bus,
    bus: Bus,
    env: Env<FakeRunner>,
    runner: FakeRunner,
    clock: Arc<FakeClock>,
    instances: Arc<Mutex<Value>>,
    signals: Signals,
}

/// The real time: files' ages are the file system's.
fn real_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

async fn bench(config: &str) -> Bench {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::at(dir.path());
    std::fs::create_dir_all(root.path("/etc/config")).unwrap();
    std::fs::create_dir_all(root.path("/var/run")).unwrap();
    std::fs::write(root.path("/etc/config/openvpn"), config).unwrap();
    let fake = FakeUbusd::start().unwrap();
    let instances = Arc::new(Mutex::new(json!({})));
    let signals = Arc::new(Mutex::new(Vec::new()));
    let procd_bus = Bus::start_at(
        fake.path(),
        procd(Arc::clone(&instances), Arc::clone(&signals)),
    );
    procd_bus.connected(Duration::from_secs(5)).await.unwrap();
    let bus = Bus::start_at(fake.path(), Vec::new());
    bus.connected(Duration::from_secs(5)).await.unwrap();
    let runner = FakeRunner::new();
    let clock = Arc::new(FakeClock::new(real_now()));
    let dyn_clock: Arc<dyn Clock> = Arc::<FakeClock>::clone(&clock);
    let env = Env(Host {
        root,
        runner: Arc::new(runner.clone()),
        clock: dyn_clock,
    });
    Bench {
        _dir: dir,
        _fake: fake,
        _procd: procd_bus,
        bus,
        env,
        runner,
        clock,
        instances,
        signals,
    }
}

impl Bench {
    fn write(&self, path: &str, text: &str) {
        let p = self.env.root.path(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn read(&self, path: &str) -> Option<String> {
        std::fs::read_to_string(self.env.root.path(path)).ok()
    }

    fn ccd(&self) -> Vec<String> {
        let mut l = self.env.root.list("/etc/openvpn/ovpn_in/ccd");
        l.sort();
        l
    }

    fn set(&self, section: &str, option: &str, value: &str) {
        let text = self.read("/etc/config/openvpn").unwrap();
        let line = format!("config ovpn_device '{section}'\n");
        let changed = if text.contains(&line) {
            text.replace(&line, &format!("{line}\toption {option} '{value}'\n"))
        } else {
            let line = format!("config openvpn '{section}'\n");
            text.replace(&line, &format!("{line}\toption {option} '{value}'\n"))
        };
        self.write("/etc/config/openvpn", &changed);
    }

    fn signals(&self) -> Vec<(String, i64)> {
        self.signals.lock().unwrap().clone()
    }

    fn started(&self) -> Vec<String> {
        self.runner
            .seen()
            .iter()
            .map(Cmd::display)
            .filter(|c| c.starts_with(names::SYNC_TOOL))
            .collect()
    }
}

const CONFIG: &str = "config openvpn 'ovpn_in'
\toption enabled '1'
\toption server '10.9.0.0 255.255.255.0'
\toption status '/var/run/openvpn.ovpn_in.status 5'

config ovpn_device 'ovpn_in_aa'
\toption server 'ovpn_in'
\toption ip '10.9.0.10'

config ovpn_device 'ovpn_in_bb'
\toption server 'ovpn_in'
\toption ip '10.9.0.11'
\toption enabled '0'

config ovpn_device 'ovpn_in_cc'
\toption server 'ovpn_in'

config ovpn_device 'ovpn_in_dd'
\toption server 'ovpn_in'
\toption ip '10.9.0.300'

config ovpn_device 'ovpn_in_ee'
\toption server 'ovpn_in2'
\toption ip '10.9.0.12'

config ovpn_device 'Bad'
\toption server 'ovpn_in'
\toption ip '10.9.0.13'

config openvpn 'ovpn_out'
\toption enabled '1'
\toption config '/etc/openvpn/milkflint/ovpn_out-0123456789ab.conf'
\toption username 'alice'
\toption password 'pw'
";

fn status(time: u64, cns: &[(&str, &str)]) -> String {
    let mut s = format!(
        "TITLE,OpenVPN 2.7.7\nTIME,x,{time}\nHEADER,CLIENT_LIST,Common Name,Real Address,Virtual Address,\
         Virtual IPv6 Address,Bytes Received,Bytes Sent,Connected Since,Connected Since (time_t),Username\n"
    );
    for (cn, ip) in cns {
        writeln!(
            s,
            "CLIENT_LIST,{cn},udp6:203.0.113.7:4000,{ip},,1,2,x,{time},UNDEF"
        )
        .unwrap();
    }
    s + "END\n"
}

#[test]
fn who_may_connect() {
    let cfg = Package::parse("openvpn", CONFIG).unwrap();
    let w = wanted_ccd(&cfg, "ovpn_in");
    assert_eq!(
        w.into_iter().collect::<Vec<_>>(),
        [
            (
                "ovpn_in_aa".to_owned(),
                "ifconfig-push 10.9.0.10 255.255.255.0\n".to_owned()
            ),
            (
                "ovpn_in_cc".to_owned(),
                "# MilkFlint: an address from the server's pool\n".to_owned()
            ),
        ]
    );
    // no mask to give a device its address with: that one can't connect
    let bare = Package::parse(
        "openvpn",
        &CONFIG.replace("'10.9.0.0 255.255.255.0'", "'10.9.0.0'"),
    )
    .unwrap();
    assert_eq!(
        wanted_ccd(&bare, "ovpn_in").into_keys().collect::<Vec<_>>(),
        ["ovpn_in_cc"]
    );
    // a server that's off, or isn't there: nobody
    assert_eq!(wanted_ccd(&cfg, "ovpn_in2").len(), 0);
    let off = Package::parse(
        "openvpn",
        &CONFIG.replacen("option enabled '1'", "option enabled '0'", 1),
    )
    .unwrap();
    assert_eq!(wanted_ccd(&off, "ovpn_in").len(), 0);
}

#[tokio::test]
async fn a_device_whose_file_cannot_be_written_is_in_the_log() {
    let b = bench(CONFIG).await;
    // a folder where its file goes: as with no room left, it can't be written
    b.write("/etc/openvpn/ovpn_in/ccd/ovpn_in_aa/x", "");
    let _report = sync(&b.env, &b.bus).await;
    assert!(b.read("/etc/openvpn/ovpn_in/ccd/ovpn_in_cc").is_some());
    let ran: Vec<String> = b.runner.seen().iter().map(Cmd::display).collect();
    let said: Vec<&String> = ran.iter().filter(|c| c.contains("logger")).collect();
    let line =
        "/usr/bin/logger -t milkflint-openvpn ovpn_in: couldn't save the settings of ovpn_in_aa (";
    assert!(said.len() == 1 && said[0].starts_with(line), "{said:?}");
}

#[tokio::test]
async fn ccd_files_and_sending_a_device_away() {
    let b = bench(CONFIG).await;
    let now = b.env.now();
    b.write(
        "/etc/openvpn/ovpn_in/ccd/ovpn_in_bb",
        "ifconfig-push 10.9.0.11 255.255.255.0\n",
    );
    b.write("/etc/openvpn/ovpn_in/ccd/stale", "x\n");
    *b.instances.lock().unwrap() = json!({ "ovpn_in": { "running": true, "pid": 10 } });
    // bb, now paused, is connected
    let st = u64::try_from(now).unwrap();
    b.write(
        "/var/run/openvpn.ovpn_in.status",
        &status(
            st,
            &[("ovpn_in_aa", "10.9.0.10"), ("ovpn_in_bb", "10.9.0.11")],
        ),
    );
    let r = sync(&b.env, &b.bus).await;
    assert_eq!(b.ccd(), ["ovpn_in_aa", "ovpn_in_cc"]);
    assert_eq!(
        b.read("/etc/openvpn/ovpn_in/ccd/ovpn_in_aa").unwrap(),
        "ifconfig-push 10.9.0.10 255.255.255.0\n"
    );
    assert_eq!(r.kicked, ["ovpn_in"]);
    assert_eq!(b.signals(), [("ovpn_in".to_owned(), 10)]);
    assert!(b.runner.seen().iter().map(Cmd::display).any(|c| c
        == "/usr/bin/logger -t milkflint-openvpn ovpn_in: soft restart, so ovpn_in_bb reconnects with the new settings"));

    // the status file from before the restart: no second one
    b.clock.advance(Duration::from_secs(2));
    assert_eq!(sync(&b.env, &b.bus).await.kicked.len(), 0);
    // a newer one that still lists it (it got in somehow): again
    b.clock.advance(Duration::from_secs(5));
    b.write(
        "/var/run/openvpn.ovpn_in.status",
        &status(st + 6, &[("ovpn_in_bb", "10.9.0.11")]),
    );
    assert_eq!(sync(&b.env, &b.bus).await.kicked, ["ovpn_in"]);
    // refused by ccd-exclusive: listed without an address, nothing to do
    b.clock.advance(Duration::from_secs(10));
    b.write(
        "/var/run/openvpn.ovpn_in.status",
        &status(st + 20, &[("ovpn_in_aa", "10.9.0.10"), ("ovpn_in_bb", "")]),
    );
    assert_eq!(sync(&b.env, &b.bus).await.kicked.len(), 0);

    // aa's address changes while it's connected: sent away to take it,
    // even with the status file older than the last restart
    b.write(
        "/var/run/openvpn.ovpn_in.status",
        &status(st, &[("ovpn_in_aa", "10.9.0.10")]),
    );
    b.write(
        "/etc/config/openvpn",
        &CONFIG.replace("option ip '10.9.0.10'", "option ip '10.9.0.20'"),
    );
    assert_eq!(sync(&b.env, &b.bus).await.kicked, ["ovpn_in"]);
    assert_eq!(
        b.read("/etc/openvpn/ovpn_in/ccd/ovpn_in_aa").unwrap(),
        "ifconfig-push 10.9.0.20 255.255.255.0\n"
    );
    assert_eq!(b.signals().len(), 3);

    // bb paused moments after it connected, before the status file lists
    // it: its file goes, and the server restarts all the same
    b.clock.advance(Duration::from_secs(10));
    b.write(
        "/etc/openvpn/ovpn_in/ccd/ovpn_in_bb",
        "ifconfig-push 10.9.0.11 255.255.255.0\n",
    );
    b.write(
        "/var/run/openvpn.ovpn_in.status",
        &status(st + 30, &[("ovpn_in_aa", "10.9.0.20")]),
    );
    assert_eq!(sync(&b.env, &b.bus).await.kicked, ["ovpn_in"]);
    assert!(!b.ccd().contains(&"ovpn_in_bb".to_owned()));
    assert_eq!(b.signals().len(), 4);

    // a server procd doesn't run: files only
    *b.instances.lock().unwrap() = json!({});
    b.write("/etc/config/openvpn", CONFIG);
    assert_eq!(sync(&b.env, &b.bus).await.kicked.len(), 0);
    assert_eq!(b.signals().len(), 4);
    // a server turned off: nobody may connect
    b.write(
        "/etc/config/openvpn",
        &CONFIG.replacen("option enabled '1'", "option enabled '0'", 1),
    );
    let _ = sync(&b.env, &b.bus).await;
    assert_eq!(b.ccd().len(), 0);
}

#[tokio::test]
async fn new_credentials_restart_the_tunnel() {
    let b = bench(CONFIG).await;
    *b.instances.lock().unwrap() = json!({ "ovpn_out": { "running": true, "pid": 20 } });
    // the first run only learns them
    assert_eq!(sync(&b.env, &b.bus).await.restarts.len(), 0);
    // the same: nothing
    assert_eq!(sync(&b.env, &b.bus).await.restarts.len(), 0);
    // a new password
    b.write(
        "/etc/config/openvpn",
        &CONFIG.replace("option password 'pw'", "option password 'new'"),
    );
    assert_eq!(sync(&b.env, &b.bus).await.restarts, ["ovpn_out"]);
    assert_eq!(
        b.started(),
        ["/usr/libexec/milkflint/ovpn-sync restart ovpn_out 20"]
    );
    // learnt: not again
    assert_eq!(sync(&b.env, &b.bus).await.restarts.len(), 0);
    // not running: procd starts it with the new file anyway
    *b.instances.lock().unwrap() = json!({ "ovpn_out": { "running": false } });
    b.write(
        "/etc/config/openvpn",
        &CONFIG.replace("option password 'pw'", "option password 'newer'"),
    );
    assert_eq!(sync(&b.env, &b.bus).await.restarts.len(), 0);
    // no username left: OpenWrt's init changes the command line, so procd
    // restarts it itself
    *b.instances.lock().unwrap() = json!({ "ovpn_out": { "running": true, "pid": 21 } });
    b.write(
        "/etc/config/openvpn",
        &CONFIG.replace("\toption username 'alice'\n\toption password 'pw'\n", ""),
    );
    assert_eq!(sync(&b.env, &b.bus).await.restarts.len(), 0);
    // the key's password is a credential too
    b.set("ovpn_out", "cert_password", "k");
    assert_eq!(sync(&b.env, &b.bus).await.restarts, ["ovpn_out"]);
    // never the password itself in the state
    let state = b.read(STATE).unwrap();
    assert!(!state.contains("alice") && !state.contains("\"k\"") && !state.contains("newer"));
}

#[tokio::test]
async fn new_credentials_whose_restart_couldnt_start_are_still_new() {
    let mut b = bench(CONFIG).await;
    *b.instances.lock().unwrap() = json!({ "ovpn_out": { "running": true, "pid": 20 } });
    let _: Report = sync(&b.env, &b.bus).await;
    b.write(
        "/etc/config/openvpn",
        &CONFIG.replace("option password 'pw'", "option password 'new'"),
    );
    b.env.0.runner = Arc::new(FakeRunner::new().fail_start(std::io::ErrorKind::OutOfMemory));
    assert_eq!(sync(&b.env, &b.bus).await.restarts.len(), 0);
    b.env.0.runner = Arc::new(b.runner.clone());
    assert_eq!(sync(&b.env, &b.bus).await.restarts, ["ovpn_out"]);
    assert_eq!(sync(&b.env, &b.bus).await.restarts.len(), 0);
}

#[tokio::test]
async fn the_restart_waits_for_the_files() {
    let b = bench(CONFIG).await;
    *b.instances.lock().unwrap() = json!({ "ovpn_out": { "running": true, "pid": 20 } });
    let (userpass, _) = names::credential_files("ovpn_out");
    // not written yet: gives up waiting, still restarts (procd's file is
    // what it'll read)
    assert!(!credentials_written(&b.env, "ovpn_out"));
    b.write(&userpass, "alice\nold\n");
    assert!(!credentials_written(&b.env, "ovpn_out"));
    b.write(&userpass, "alice\npw\n");
    assert!(credentials_written(&b.env, "ovpn_out"));
    // nothing to wait for
    assert!(credentials_written(&b.env, "ovpn_out2"));
    assert!(restart(&b.env, &b.bus, "ovpn_out", 20, Duration::ZERO).await);
    assert_eq!(b.signals(), [("ovpn_out".to_owned(), 15)]);
    // procd restarted it already (another pid), or it stopped: nothing
    assert!(!restart(&b.env, &b.bus, "ovpn_out", 19, Duration::ZERO).await);
    *b.instances.lock().unwrap() = json!({ "ovpn_out": { "running": false, "pid": 20 } });
    assert!(!restart(&b.env, &b.bus, "ovpn_out", 20, Duration::ZERO).await);
    assert_eq!(b.signals().len(), 1);
    // it waits while the files are old
    *b.instances.lock().unwrap() = json!({ "ovpn_out": { "running": true, "pid": 20 } });
    b.write(&userpass, "alice\nold\n");
    let started = std::time::Instant::now();
    let env = b.env.clone();
    let path = userpass.clone();
    let writer = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(700)).await;
        env.root.write_atomic(&path, b"alice\npw\n", 0o600).unwrap();
    });
    assert!(restart(&b.env, &b.bus, "ovpn_out", 20, Duration::from_secs(10)).await);
    writer.await.unwrap();
    let took = started.elapsed();
    assert!(
        took >= Duration::from_millis(700) && took < Duration::from_secs(5),
        "{took:?}"
    );
}

#[tokio::test]
async fn files_no_setting_uses_go_after_a_while() {
    let b = bench(CONFIG).await;
    let used = "/etc/openvpn/milkflint/ovpn_out-0123456789ab.conf";
    let old = "/etc/openvpn/milkflint/ovpn_out-aaaaaaaaaaaa.conf";
    b.write(used, "x");
    b.write(old, "x");
    for f in [
        "ovpn_in_aa.key",
        "ovpn_in_bb.crt",
        "ovpn_in_gone.key",
        "ovpn_in_gone.crt",
    ] {
        b.write(&format!("/etc/openvpn/ovpn_in/devices/{f}"), "x");
    }
    assert!(
        sync(&b.env, &b.bus).await.removed.is_empty(),
        "noted, not removed"
    );
    b.clock.advance(Duration::from_mins(10));
    assert_eq!(sync(&b.env, &b.bus).await.removed.len(), 0);
    // a rolled-back save uses its file again: it stays
    b.write(
        "/etc/config/openvpn",
        &CONFIG.replace("0123456789ab", "aaaaaaaaaaaa"),
    );
    let _ = sync(&b.env, &b.bus).await;
    b.write("/etc/config/openvpn", CONFIG);
    b.clock.advance(Duration::from_mins(6));
    let mut r = sync(&b.env, &b.bus).await.removed;
    r.sort();
    assert_eq!(
        r,
        [
            "/etc/openvpn/ovpn_in/devices/ovpn_in_gone.crt",
            "/etc/openvpn/ovpn_in/devices/ovpn_in_gone.key",
        ],
        "16 minutes unused: the device's files; the stored file was used 6 minutes ago"
    );
    assert!(b.env.root.exists(used) && b.env.root.exists(old));
    assert!(
        b.env
            .root
            .exists("/etc/openvpn/ovpn_in/devices/ovpn_in_bb.crt"),
        "paused, not removed"
    );
    // a stored provider file: a day from when it was last let go
    b.clock.advance(Duration::from_mins(14));
    assert_eq!(sync(&b.env, &b.bus).await.removed.len(), 0);
    b.clock
        .advance(Duration::from_hours(24) - Duration::from_mins(15));
    assert_eq!(sync(&b.env, &b.bus).await.removed.len(), 0);
    b.clock.advance(Duration::from_secs(60));
    assert_eq!(sync(&b.env, &b.bus).await.removed, [old]);
    assert!(b.env.root.exists(used));
}

#[tokio::test]
async fn a_new_file_isnt_removed_however_long_unused() {
    // first seen long ago (the state's), but the file is new: a save's
    // file written a moment ago keeps its day
    let b = bench(CONFIG).await;
    let new = "/etc/openvpn/milkflint/ovpn_out2-bbbbbbbbbbbb.conf";
    b.write(new, "x");
    let long_ago = b.env.now() - 2 * 24 * 3600;
    b.write(STATE, &json!({ "unused": { new: long_ago } }).to_string());
    assert_eq!(sync(&b.env, &b.bus).await.removed.len(), 0);
    assert!(b.env.root.exists(new));
}

#[tokio::test]
async fn a_config_it_cant_read_changes_nothing() {
    let b = bench(CONFIG).await;
    b.write(
        "/etc/openvpn/ovpn_in/ccd/ovpn_in_aa",
        "ifconfig-push 10.9.0.10 255.255.255.0\n",
    );
    *b.instances.lock().unwrap() = json!({ "ovpn_in": { "running": true, "pid": 10 } });
    // part-written: an open quote
    b.write(
        "/etc/config/openvpn",
        "config openvpn 'ovpn_in\n\toption enabled '1\n",
    );
    let r = sync(&b.env, &b.bus).await;
    assert_eq!(b.ccd(), ["ovpn_in_aa"]);
    assert_eq!(r.kicked, Vec::<String>::new());
    assert_eq!(b.signals().len(), 0);
}

#[tokio::test]
async fn credentials_files_go_once_nothing_needs_them() {
    let b = bench(CONFIG).await;
    b.write("/var/run/openvpn.ovpn_out.userpass", "alice\npw\n");
    b.write("/var/run/openvpn.ovpn_out.pass", "k\n");
    b.write("/var/run/openvpn.ovpn_out2.userpass", "bob\nold\n");
    // someone else's instance: not this page's to tidy
    b.write("/var/run/openvpn.custom.userpass", "x\ny\n");
    let r = sync(&b.env, &b.bus).await;
    // ovpn_out logs in (kept) but has no key password; ovpn_out2 is gone
    assert!(b.read("/var/run/openvpn.ovpn_out.userpass").is_some());
    assert!(b.read("/var/run/openvpn.ovpn_out.pass").is_none());
    assert!(b.read("/var/run/openvpn.ovpn_out2.userpass").is_none());
    assert!(b.read("/var/run/openvpn.custom.userpass").is_some());
    assert_eq!(r.removed.len(), 2);
    // turned off: its login goes too
    b.write(
        "/etc/config/openvpn",
        &CONFIG.replacen(
            "option enabled '1'\n\toption config",
            "option enabled '0'\n\toption config",
            1,
        ),
    );
    let _ = sync(&b.env, &b.bus).await;
    assert!(b.read("/var/run/openvpn.ovpn_out.userpass").is_none());
}

#[tokio::test]
async fn the_keys_password_is_waited_for_too() {
    let b = bench(CONFIG).await;
    let (userpass, pass) = names::credential_files("ovpn_out");
    b.write(&userpass, "alice\npw\n");
    b.set("ovpn_out", "cert_password", "k");
    assert!(!credentials_written(&b.env, "ovpn_out"));
    b.write(&pass, "k\n");
    assert!(credentials_written(&b.env, "ovpn_out"));
    // and is all there is, without a login
    let only = CONFIG.replace("username 'alice'", "cert_password 'k2'");
    b.write("/etc/config/openvpn", &only);
    assert!(!credentials_written(&b.env, "ovpn_out"));
    b.write(&pass, "k2\n");
    assert!(credentials_written(&b.env, "ovpn_out"));
}

#[tokio::test]
async fn an_instance_that_ends_before_its_signal() {
    let b = bench(CONFIG).await;
    b.write("/etc/openvpn/ovpn_in/ccd/ovpn_in_gone", "x\n");
    *b.instances.lock().unwrap() = json!({
        "ovpn_in": { "running": true, "pid": 10, "gone": true },
        "ovpn_out": { "running": true, "pid": 20, "gone": true },
    });
    let (userpass, _) = names::credential_files("ovpn_out");
    b.write(&userpass, "alice\npw\n");
    // nobody was sent away, and nothing says so
    assert_eq!(sync(&b.env, &b.bus).await.kicked.len(), 0);
    assert_eq!(b.ccd(), ["ovpn_in_aa", "ovpn_in_cc"]);
    assert!(!restart(&b.env, &b.bus, "ovpn_out", 20, Duration::ZERO).await);
    assert_eq!(b.runner.seen().len(), 0);
    let state: Value = serde_json::from_str(&b.read(STATE).unwrap()).unwrap();
    assert_eq!(state["kicked"], json!({}));
}

#[tokio::test]
async fn folders_where_files_go_stay() {
    let b = bench(CONFIG).await;
    *b.instances.lock().unwrap() = json!({ "ovpn_in": { "running": true, "pid": 10 } });
    let device = "/etc/openvpn/ovpn_in/ccd/ovpn_in_aa";
    let stored = format!("{STORE}/kept");
    b.env.root.mkdir_all(device);
    b.env.root.mkdir_all(&stored);
    b.env.root.mkdir_all("/var/run/openvpn.ovpn_out2.userpass");
    // the others are written all the same, and nobody is sent away
    let first = sync(&b.env, &b.bus).await;
    assert_eq!(b.ccd(), ["ovpn_in_aa", "ovpn_in_cc"]);
    assert!(b.read("/etc/openvpn/ovpn_in/ccd/ovpn_in_cc").is_some());
    assert_eq!((first.kicked.len(), b.signals().len()), (0, 0));
    assert_eq!(first.removed.len(), 0);
    // no setting uses it, but it can't be removed as a file
    b.clock.advance(Duration::from_hours(72));
    assert_eq!(sync(&b.env, &b.bus).await.removed.len(), 0);
    assert!(b.env.root.exists(&stored));
    assert_eq!(age(&b.env, "/nowhere"), 0);
}

#[tokio::test]
async fn a_tunnel_thats_up_gets_the_mtu_set_on_the_page() {
    let b = bench(CONFIG).await;
    b.write(
        "/etc/config/network",
        "config interface 'ovpn_out'\n\toption proto 'none'\n\
         config rule 'ovpn_out_via'\n\toption mark '0x10000000/0xf0000000'\n",
    );
    b.write(
        "/etc/config/milkflint",
        "config vpn_tunnel 'ovpn_out'\n\toption mtu '1400'\n",
    );
    b.write("/sys/class/net/ovpn_out/mtu", "1500\n");
    assert_eq!(sync(&b.env, &b.bus).await.mtu, ["ovpn_out"]);
    b.write("/sys/class/net/ovpn_out/mtu", "1400\n");
    assert_eq!(sync(&b.env, &b.bus).await.mtu.len(), 0);
    assert_eq!(
        b.runner.seen().iter().map(Cmd::display).collect::<Vec<_>>(),
        ["/sbin/ip link set dev ovpn_out mtu 1400"]
    );
}
