//! The sites that go direct: `plan` as the router test suite
//! checked `vpn-direct.uc`'s, and `sync` on stubs (procd's services, the
//! sets, dnsmasq's reload, a DNS server that answers).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use milkflint_sys::{FakeClock, FakeRunner, Output};
use milkflint_ubus::testing::FakeUbusd;
use milkflint_ubus::{ArgType, Call, HandlerError, Object, Policy};

use super::*;

fn v(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

async fn d(was: Option<&[&str]>, now: &[&str], in_use: bool, empty: bool) -> String {
    let was = was.map(v);
    let a = plan(was.as_deref(), &v(now), in_use, || async move { empty }).await;
    format!("{}/{}/{}", a.reload, a.flush, a.hup)
}

#[tokio::test]
async fn the_plan() {
    let full = false;
    let empty = true;
    assert_eq!(
        d(
            Some(&["a.example", "b.example"]),
            &["b.example"],
            true,
            full
        )
        .await,
        "true/true/true"
    );
    assert_eq!(
        d(Some(&["a.example"]), &["b.example"], false, full).await,
        "true/true/true"
    );
    assert_eq!(
        d(Some(&["a.example"]), &[], false, full).await,
        "true/true/true"
    );
    assert_eq!(
        d(
            Some(&["a.example"]),
            &["a.example", "b.example"],
            true,
            full
        )
        .await,
        "false/false/false"
    );
    assert_eq!(
        d(
            Some(&["a.example"]),
            &["a.example", "b.example"],
            true,
            empty
        )
        .await,
        "false/false/true"
    );
    assert_eq!(
        d(None, &["a.example"], false, full).await,
        "false/false/true"
    );
    assert_eq!(d(None, &[], true, empty).await, "false/false/false");
    assert_eq!(
        d(Some(&["a.example"]), &["a.example"], true, empty).await,
        "false/false/true"
    );
    assert_eq!(
        d(Some(&["a.example"]), &["a.example"], false, empty).await,
        "false/false/false"
    );
    assert_eq!(
        d(Some(&["a.example"]), &["a.example"], true, full).await,
        "false/false/false"
    );
    assert_eq!(d(Some(&[]), &[], true, empty).await, "false/false/false");
    // the sets are only listed when it matters
    let asked = Arc::new(Mutex::new(0));
    for (was, now, in_use) in [
        (v(&["a.example"]), v(&["a.example"]), false),
        (v(&["a.example"]), Vec::new(), true),
    ] {
        let n = Arc::clone(&asked);
        let _ = plan(Some(&was), &now, in_use, || async move {
            *n.lock().unwrap() += 1;
            true
        })
        .await;
    }
    assert_eq!(*asked.lock().unwrap(), 0);
}

#[test]
fn a_log_line_names_a_few() {
    assert_eq!(
        named(&v(&["a.example", "b.example"])),
        "a.example, b.example"
    );
    let many: Vec<String> = (0..20).map(|i| format!("s{i}.example")).collect();
    assert_eq!(
        named(&many),
        "s0.example, s1.example, s2.example, s3.example, s4.example, s5.example, s6.example, s7.example and 12 more"
    );
    assert_eq!(named(&many[..8]), many[..8].join(", "));
    assert_eq!(named(&[]), "");
}

#[test]
fn the_copy() {
    let t = copy_text(&v(&["b.example", "c.example"]), &v(&["bad_name!"]));
    assert_eq!(t, "b.example\nc.example\n#bad_name!\n");
    assert_eq!(copy_names(&t), ["b.example", "c.example"]);
    assert_eq!(copy_names(""), Vec::<String>::new());
    assert_eq!(copy_names("#x\n\n"), Vec::<String>::new());
}

const SERVICE_LIST: &Policy = &[("name", ArgType::String)];
const SERVICE_SIGNAL: &Policy = &[
    ("name", ArgType::String),
    ("instance", ArgType::String),
    ("signal", ArgType::Int32),
];

/// procd's `service` object: dnsmasq running (unless `dns_runs` is
/// false), the forwarder's instance `dns` with `pid`; the signals it got.
fn procd(dns_runs: bool, signals: Arc<Mutex<Vec<String>>>) -> Vec<Object> {
    vec![Object::new("service")
        .method("list", SERVICE_LIST, move |_c: Call, a: Value| async move {
            let name = a.get("name").and_then(Value::as_str).unwrap_or_default().to_owned();
            Ok::<_, HandlerError>(match name.as_str() {
                "dnsmasq" if dns_runs => json!({ "dnsmasq": { "instances": { "main": { "running": true } } } }),
                "milkflint-vpn" => {
                    json!({ "milkflint-vpn": { "instances": { "dns": { "running": true, "pid": 123 } } } })
                }
                _ => json!({}),
            })
        })
        .method("signal", SERVICE_SIGNAL, move |_c: Call, a: Value| {
            let signals = Arc::clone(&signals);
            async move {
                let who = format!(
                    "hup-{}",
                    a.get("instance").and_then(Value::as_str).unwrap_or("main")
                );
                signals.lock().unwrap().push(who);
                Ok::<_, HandlerError>(json!({}))
            }
        })]
}

/// A DNS server on 127.0.0.1 that answers any query (its port).
async fn answering_dns() -> u16 {
    let sock = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let port = sock.local_addr().unwrap().port();
    drop(tokio::spawn(async move {
        let mut b = [0_u8; 512];
        while let Ok((n, from)) = sock.recv_from(&mut b).await {
            let mut r = b[..n].to_vec();
            r[2] |= 0x80;
            let _ = sock.send_to(&r, from).await;
        }
    }));
    port
}

struct Bench {
    _dir: tempfile::TempDir,
    _fake: FakeUbusd,
    _procd: Bus,
    bus: Bus,
    env: Env<FakeRunner>,
    signals: Arc<Mutex<Vec<String>>>,
    opts: Options,
}

async fn bench(
    dns_runs: bool,
    dhcp: &str,
    firewall: &str,
    list: Option<&str>,
    runner: FakeRunner,
) -> Bench {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::at(dir.path());
    std::fs::create_dir_all(root.path("/etc/config")).unwrap();
    std::fs::write(
        root.path("/etc/config/network"),
        "config interface 'wg_out'\n\toption proto 'wireguard'\n",
    )
    .unwrap();
    std::fs::write(root.path("/etc/config/firewall"), firewall).unwrap();
    std::fs::write(root.path("/etc/config/dhcp"), dhcp).unwrap();
    // the router's /var/run (the copy's own folder is made as needed)
    std::fs::create_dir_all(root.path("/var/run")).unwrap();
    std::fs::create_dir_all(root.path("/proc/123")).unwrap();
    std::fs::write(
        root.path("/proc/123/status"),
        "Name:\tdnsmasq\nSigCgt:\t0000000000004003\n",
    )
    .unwrap();
    if let Some(l) = list {
        std::fs::create_dir_all(root.path("/var/run/milkflint")).unwrap();
        std::fs::write(root.path(LIST), l).unwrap();
    }
    let fake = FakeUbusd::start().unwrap();
    let signals = Arc::new(Mutex::new(Vec::new()));
    let procd_bus = Bus::start_at(fake.path(), procd(dns_runs, Arc::clone(&signals)));
    procd_bus.connected(Duration::from_secs(5)).await.unwrap();
    let bus = Bus::start_at(fake.path(), Vec::new());
    bus.connected(Duration::from_secs(5)).await.unwrap();
    let env = Env {
        root,
        runner: Arc::new(runner),
        clock: Arc::new(FakeClock::new(1_800_000_000)),
    };
    let opts = Options {
        port: answering_dns().await,
        ..Options::default()
    };
    Bench {
        _dir: dir,
        _fake: fake,
        _procd: procd_bus,
        bus,
        env,
        signals,
        opts,
    }
}

const MARK: &str = "config rule 'wg_out_mark_lan'\n\toption src 'lan'\n";

fn list(names: &[&str]) -> String {
    std::iter::once("config ipset 'wg_out_direct'\n".to_owned())
        .chain(names.iter().map(|n| format!("\tlist domain '{n}'\n")))
        .collect()
}

fn ran(r: &FakeRunner) -> Vec<String> {
    r.seen().iter().map(Cmd::display).collect()
}

#[tokio::test]
async fn a_name_taken_off_reloads_flushes_then_hups() {
    let runner = FakeRunner::new()
        .answer("/etc/init.d/dnsmasq reload", Output::ok(""))
        .answer(
            "/usr/sbin/nft flush set inet fw4 wg_out_direct4",
            Output::ok(""),
        )
        .answer(
            "/usr/sbin/nft flush set inet fw4 wg_out_direct6",
            Output::ok(""),
        )
        .answer("/usr/bin/logger", Output::ok(""));
    let b = bench(
        true,
        &list(&["b.example", "c.example"]),
        MARK,
        Some("a.example\nb.example\n"),
        runner.clone(),
    )
    .await;
    let done = sync(&b.env, &b.bus, &b.opts).await;
    assert_eq!(
        done.plan,
        DirectPlan {
            reload: true,
            flush: true,
            hup: true
        }
    );
    assert_eq!(done.gone, ["a.example"]);
    assert_eq!(
        ran(&runner),
        [
            "/etc/init.d/dnsmasq reload",
            "/usr/sbin/nft flush set inet fw4 wg_out_direct4",
            "/usr/sbin/nft flush set inet fw4 wg_out_direct6",
            "/usr/bin/logger -t milkflint-vpn sites that go direct: a.example taken off the list: both sets emptied, and the DNS caches cleared so the others go back in as they're looked up",
        ]
    );
    assert_eq!(*b.signals.lock().unwrap(), ["hup-main", "hup-dns"]);
    assert_eq!(b.env.read(LIST).unwrap(), "b.example\nc.example\n");
    // the forwarders' file: the list as it is now, a server a line
    assert_eq!(
        b.env.read(DIRECT_SERVERS).unwrap(),
        "server=/b.example/127.0.0.1#53\nserver=/c.example/127.0.0.1#53\n"
    );
}

#[tokio::test]
async fn the_same_list_with_empty_sets_hups_alone() {
    let runner = FakeRunner::new()
        .answer(
            "/usr/sbin/nft list set inet fw4 wg_out_direct4",
            Output::ok("table inet fw4 {\n}\n"),
        )
        .answer(
            "/usr/sbin/nft list set inet fw4 wg_out_direct6",
            Output::ok("table inet fw4 {\n}\n"),
        );
    let b = bench(
        true,
        &list(&["a.example"]),
        MARK,
        Some("a.example\n"),
        runner.clone(),
    )
    .await;
    let done = sync(&b.env, &b.bus, &b.opts).await;
    assert_eq!(
        done.plan,
        DirectPlan {
            reload: false,
            flush: false,
            hup: true
        }
    );
    assert_eq!(ran(&runner).len(), 2);
    assert_eq!(*b.signals.lock().unwrap(), ["hup-main", "hup-dns"]);

    // an address in a set: nothing; the second set isn't even asked
    let runner = FakeRunner::new().answer(
        "/usr/sbin/nft list set inet fw4 wg_out_direct4",
        Output::ok("set wg_out_direct4 {\n\t\telements = { 192.0.2.1 }\n}\n"),
    );
    let b = bench(
        true,
        &list(&["a.example"]),
        MARK,
        Some("a.example\n"),
        runner.clone(),
    )
    .await;
    let done = sync(&b.env, &b.bus, &b.opts).await;
    assert_eq!(done.plan, DirectPlan::default());
    assert_eq!(
        ran(&runner),
        ["/usr/sbin/nft list set inet fw4 wg_out_direct4 "].map(|s| s.trim_end().to_owned())
    );
    assert!(b.signals.lock().unwrap().is_empty());
}

#[tokio::test]
async fn no_copy_yet_hups_and_names_left_out_are_logged_once() {
    let runner = FakeRunner::new().answer("/usr/bin/logger", Output::ok(""));
    let b = bench(
        true,
        &list(&["a.example", "bad_name!", "BAD_name!", "bad_name!"]),
        "",
        None,
        runner.clone(),
    )
    .await;
    let done = sync(&b.env, &b.bus, &b.opts).await;
    assert_eq!(
        done.plan,
        DirectPlan {
            reload: false,
            flush: false,
            hup: true
        }
    );
    assert_eq!(done.skipped, ["bad_name!", "BAD_name!"]);
    assert_eq!(
        ran(&runner),
        [
            "/usr/bin/logger -t milkflint-vpn sites that go direct: not a host name, left out: bad_name!, BAD_name!"
        ]
    );
    assert_eq!(
        b.env.read(LIST).unwrap(),
        "a.example\n#bad_name!\n#BAD_name!\n"
    );
    // again: the copy says the same, nothing logged
    let again = FakeRunner::new();
    let b2 = Bench {
        env: Env {
            runner: Arc::new(again.clone()),
            ..b.env.clone()
        },
        ..b
    };
    let done = sync(&b2.env, &b2.bus, &b2.opts).await;
    assert_eq!(done.plan, DirectPlan::default());
    assert_eq!(ran(&again), Vec::<String>::new());
}

#[tokio::test]
async fn a_dnsmasq_not_running_isnt_reloaded() {
    let runner = FakeRunner::new()
        .answer("/usr/sbin/nft flush set", Output::ok(""))
        .answer("/usr/sbin/nft flush set", Output::ok(""))
        .answer("/usr/bin/logger", Output::ok(""));
    let b = bench(false, "", MARK, Some("a.example\n"), runner.clone()).await;
    std::fs::write(
        b.env.root.path(DIRECT_SERVERS),
        "server=/a.example/127.0.0.1#53\n",
    )
    .unwrap();
    let done = sync(&b.env, &b.bus, &b.opts).await;
    assert_eq!(
        done.plan,
        DirectPlan {
            reload: true,
            flush: true,
            hup: true
        }
    );
    let r = ran(&runner);
    assert!(r.iter().all(|c| !c.contains("dnsmasq reload")));
    assert_eq!(
        *b.signals.lock().unwrap(),
        ["hup-dns"],
        "the forwarder still told"
    );
    assert_eq!(b.env.read(LIST).unwrap(), "");
    assert_eq!(
        b.env.read(DIRECT_SERVERS).unwrap(),
        "",
        "the forwarders' file emptied with the list"
    );
}

#[tokio::test]
async fn the_forwarders_file_holds_a_long_list_and_none_is_made_for_no_list() {
    // no list, no copy: nothing run, nothing written but the empty copy
    let runner = FakeRunner::new();
    let b = bench(true, "", "", None, runner.clone()).await;
    let done = sync(&b.env, &b.bus, &b.opts).await;
    assert_eq!(done.plan, DirectPlan::default());
    assert_eq!(ran(&runner), Vec::<String>::new());
    assert_eq!(b.env.read(DIRECT_SERVERS), None);

    // 500 names, the most the page takes: all in the file, the same list
    // again leaves it as it is
    let names: Vec<String> = (0..500).map(|i| format!("cdn{i}.example")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let copy = copy_text(&names, &[]);
    let b = bench(true, &list(&refs), "", Some(&copy), FakeRunner::new()).await;
    let done = sync(&b.env, &b.bus, &b.opts).await;
    assert_eq!(done.plan, DirectPlan::default());
    let text = b.env.read(DIRECT_SERVERS).unwrap();
    assert_eq!(text.lines().count(), 500);
    assert_eq!(
        text.lines().next(),
        Some("server=/cdn0.example/127.0.0.1#53")
    );
    assert_eq!(
        text.lines().last(),
        Some("server=/cdn499.example/127.0.0.1#53")
    );
    // a write is a new file put in its place: the same one is still there
    let file = || {
        std::os::unix::fs::MetadataExt::ino(
            &std::fs::metadata(b.env.root.path(DIRECT_SERVERS)).unwrap(),
        )
    };
    let made = file();
    let _again = sync(&b.env, &b.bus, &b.opts).await;
    assert_eq!(made, file());
}

#[tokio::test]
async fn a_failed_set_flush_is_retried_on_the_next_reload() {
    let runner = FakeRunner::new()
        .answer("/usr/sbin/nft flush set", Output::ok(""))
        .answer("/usr/sbin/nft flush set", Output::failed(1, "busy"))
        .answer("/usr/sbin/nft flush set", Output::ok(""))
        .answer("/usr/sbin/nft flush set", Output::ok(""));
    let b = bench(false, "", MARK, Some("a.example\n"), runner.clone()).await;
    assert!(sync(&b.env, &b.bus, &b.opts).await.plan.flush);
    assert_eq!(b.env.read(LIST).unwrap(), "a.example\n");
    assert!(sync(&b.env, &b.bus, &b.opts).await.plan.flush);
    assert_eq!(b.env.read(LIST).unwrap(), "");
    assert_eq!(
        ran(&runner)
            .iter()
            .filter(|s| s.contains("nft flush set"))
            .count(),
        4
    );
}
