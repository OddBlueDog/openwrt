use std::collections::BTreeMap;
use std::io;
use std::net::IpAddr;
use std::sync::Arc;

use milkflint_sys::{FakeClock, FakeRunner, Lines, RawLines, Root};
use serde_json::{Value, json};

use super::*;
use crate::tailscale::local::testing::FakeTailscaled;
use crate::tests::{Answers, ran};
use milkflint_ubus::testing::Served;

const ON: &str = "config tailscale 'tailscale'\n\toption enabled '1'\n\toption share '1'\n\tlist share_net 'lan'\n";
const LINK: &str = "https://login.tailscale.com/a/0123";

/// Holds each program for a while before it answers.
#[derive(Debug, Default)]
struct Slow {
    inner: FakeRunner,
    hold: Duration,
}

impl Runner for Slow {
    async fn run(&self, cmd: Cmd) -> io::Result<Output> {
        sleep(self.hold).await;
        self.inner.run(cmd).await
    }
    fn lines(&self, cmd: Cmd) -> io::Result<Lines> {
        self.inner.lines(cmd)
    }
    fn raw_lines(&self, cmd: Cmd) -> io::Result<RawLines> {
        self.inner.raw_lines(cmd)
    }
    fn start(&self, cmd: Cmd) -> io::Result<()> {
        self.inner.start(cmd)
    }
}

/// `tailscale up` waiting for someone, as it does until the test is over.
fn waiting() -> Slow {
    Slow {
        inner: FakeRunner::new(),
        hold: Duration::from_secs(3600),
    }
}

/// A router with Tailscale in it and these settings.
fn router(milkflint: &str) -> (tempfile::TempDir, Root) {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::at(dir.path());
    std::fs::create_dir_all(root.path("/etc/config")).unwrap();
    std::fs::create_dir_all(root.path("/usr/sbin")).unwrap();
    std::fs::write(root.path(TAILSCALE), "").unwrap();
    std::fs::write(root.path("/etc/config/milkflint"), milkflint).unwrap();
    std::fs::write(
        root.path("/etc/config/network"),
        "config interface 'lan'\n\toption ipaddr '192.168.1.1/24'\n",
    )
    .unwrap();
    (dir, root)
}

/// The page's calls on `root`.
fn on<R: Runner>(root: Root, runner: R) -> Env<R> {
    Env::new(Host::new(root, runner, FakeClock::new(0)))
}

/// An `Env` that doesn't wait long for anything.
fn quick<R: Runner>(root: Root, runner: R) -> Env<R> {
    let mut env = on(root, runner);
    env.pace = Pace {
        start: Duration::from_millis(50),
        link: Duration::from_secs(2),
        replaced: Duration::from_millis(300),
        key: Duration::from_secs(2),
        step: Duration::from_millis(5),
    };
    env
}

fn running() -> String {
    json!({
        "Version": "1.106.4", "BackendState": "Running", "HaveNodeKey": true, "AuthURL": "",
        "Self": { "ID": "nSELF", "DNSName": "home.tail1234.ts.net.", "TailscaleIPs": ["100.64.0.1"],
                  "AllowedIPs": ["100.64.0.1/32"] },
        "CurrentTailnet": { "Name": "sam@example.com", "MagicDNSSuffix": "tail1234.ts.net", "MagicDNSEnabled": true },
        "Peer": { "k": { "ID": "nNAS", "HostName": "nas", "Online": true, "TailscaleIPs": ["100.64.0.2"] } }
    })
    .to_string()
}

fn needs_login(url: &str, have_key: bool) -> String {
    json!({ "BackendState": "NeedsLogin", "AuthURL": url, "HaveNodeKey": have_key }).to_string()
}

// ---- status ----------------------------------------------------------------

#[tokio::test]
async fn turned_off_nothing_is_asked() {
    let (_dir, root) = router("config tailscale 'tailscale'\n\toption enabled '0'\n");
    let fake = FakeTailscaled::listen(&root);
    fake.answer("status", &running());
    let s = on(root, FakeRunner::new()).status().await;
    assert_eq!((s.installed, s.state), (true, State::Off));
    assert_eq!(s.me, None);
    assert!(fake.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn set_up_by_hand_before_the_page_was() {
    let (_dir, root) = router("config mode 'mode'\n");
    let env = on(root.clone(), FakeRunner::new());
    assert!(!env.status().await.by_hand, "it isn't running");
    FakeTailscaled::listen(&root).answer("status", &running());
    let s = env.status().await;
    assert_eq!((s.state, s.by_hand), (State::Off, true));
}

#[tokio::test]
async fn not_in_the_firmware() {
    let (_dir, root) = router(ON);
    std::fs::remove_file(root.path(TAILSCALE)).unwrap();
    let s = on(root, FakeRunner::new()).status().await;
    assert_eq!((s.installed, s.state), (false, State::Off));
}

#[tokio::test]
async fn starting_until_it_answers_then_where_it_stands() {
    let (_dir, root) = router(ON);
    let env = on(root.clone(), FakeRunner::new());
    assert_eq!(env.status().await.state, State::Starting);

    FakeTailscaled::listen(&root).answer("status", &running());
    let s = env.status().await;
    assert_eq!(s.state, State::Running);
    assert_eq!(s.peers_total, 1);
    let me = s.me.unwrap();
    assert_eq!(me.name, "home");
    assert_eq!(me.routes.len(), 1);
    assert!(!me.routes[0].approved, "waiting for the tailnet's admin");
    assert_eq!(s.applied, None, "the keeper hasn't been yet");
}

#[tokio::test]
async fn whether_the_settings_are_in_place() {
    let (_dir, root) = router(ON);
    FakeTailscaled::listen(&root).answer("status", &running());
    let env = on(root.clone(), FakeRunner::new());
    let told = |flags: Vec<String>, error: Option<&str>| {
        let v = serde_json::to_value(Told {
            id: "nSELF".into(),
            flags,
            error: error.map(str::to_owned),
        });
        root.write_json(STATE_FILE, &v.unwrap(), 0o600).unwrap();
    };
    told(env.settings().flags(), None);
    let applied = env.status().await.applied.unwrap();
    assert_eq!((applied.ok, applied.error), (true, None));

    told(vec!["--ssh=true".into()], Some("old settings refused"));
    let applied = env.status().await.applied.unwrap();
    assert_eq!((applied.ok, applied.error), (false, None), "saved since");

    told(env.settings().flags(), Some("no node found"));
    let applied = env.status().await.applied.unwrap();
    assert_eq!(
        (applied.ok, applied.error.as_deref()),
        (false, Some("no node found"))
    );
}

#[tokio::test]
async fn an_exit_node_counts_as_gone_only_once_tailscale_was_told_of_it() {
    let (_dir, root) = router(&format!(
        "{ON}\toption use_exit '1'\n\toption exit_node '100.64.0.9'\n"
    ));
    let fake = FakeTailscaled::listen(&root);
    fake.answer("status", &running());
    let env = on(root.clone(), FakeRunner::new());
    assert_eq!(env.status().await.exit_node, None, "chosen a moment ago");
    let told = Told {
        id: "nSELF".into(),
        flags: env.settings().flags(),
        error: None,
    };
    let v = serde_json::to_value(told).unwrap();
    root.write_json(STATE_FILE, &v, 0o600).unwrap();
    let node = env.status().await.exit_node.unwrap();
    assert_eq!(
        (node.address.as_deref(), node.gone),
        (Some("100.64.0.9"), true)
    );
    fake.answer("status", &running().replace("nSELF", "new-router-id"));
    let status = env.status().await;
    assert!(!status.applied.unwrap().ok);
    assert_eq!(
        status.exit_node, None,
        "the keeper hasn't visited this tailnet"
    );
}

// ---- signing in ------------------------------------------------------------

/// Whoever opens the link decides whose tailnet the router is in.
#[tokio::test]
async fn the_status_says_a_link_is_waiting_but_not_which() {
    let (_dir, root) = router(ON);
    let fake = FakeTailscaled::listen(&root);
    let env = on(root, FakeRunner::new());
    for (url, given) in [(LINK, Some(LINK)), ("", None)] {
        fake.answer("status", &needs_login(url, false));
        let s = env.status().await;
        assert_eq!(s.sign_in, given.is_some());
        assert!(!serde_json::to_string(&s).unwrap().contains(LINK));
        assert_eq!(env.waiting_link().await.auth_url.as_deref(), given);
    }
}

#[tokio::test]
async fn a_link_as_soon_as_there_is_one() {
    let (_dir, root) = router(ON);
    let fake = FakeTailscaled::listen(&root);
    fake.answer("status", &needs_login("", false));
    let env = quick(root, waiting());
    let (reply, ()) = tokio::join!(env.login(LoginArgs::default()), async {
        sleep(Duration::from_millis(100)).await;
        fake.answer("status", &needs_login(LINK, false));
    });
    assert_eq!(reply, LoginReply::open(Some(LINK.into())));
}

/// The link there was may be another control server's by now.
#[tokio::test]
async fn an_earlier_sign_ins_link_is_never_given() {
    const OWN: &str = "https://hs.example.com/register/abc";
    let (_dir, root) = router(&format!(
        "{ON}\toption login_server 'https://hs.example.com'\n"
    ));
    let fake = FakeTailscaled::listen(&root);
    // the new one after a gap; at once; and the same address again, as some
    // control servers have it
    for (before, then) in [
        (LINK, vec!["", OWN]),
        (LINK, vec![OWN]),
        (OWN, vec!["", OWN]),
    ] {
        fake.answer("status", &needs_login(before, false));
        let env = quick(root.clone(), waiting());
        let ready = std::cell::Cell::new(false);
        let (reply, ()) = tokio::join!(
            async {
                let reply = env.login(LoginArgs::default()).await;
                assert!(ready.get(), "not before there's a new one");
                reply
            },
            async {
                for url in then {
                    sleep(Duration::from_millis(100)).await;
                    ready.set(!url.is_empty());
                    fake.answer("status", &needs_login(url, false));
                }
            }
        );
        assert_eq!(reply, LoginReply::open(Some(OWN.into())));
    }
}

#[tokio::test]
async fn a_new_key_while_connected_changes_nothing_else() {
    let (_dir, root) = router(&format!(
        "{ON}\toption use_exit '1'\n\toption exit_node '100.64.0.9'\n"
    ));
    let fake = FakeTailscaled::listen(&root);
    fake.answer("status", &running());
    let mut env = quick(root, FakeRunner::new());
    let renew = || LoginArgs {
        auth_key: None,
        renew: Some(true),
    };
    assert_eq!(
        env.login(renew()).await.error,
        Some("not_running"),
        "it couldn't be asked"
    );

    fake.answer("login-interactive", "");
    let (reply, ()) = tokio::join!(env.login(renew()), async {
        sleep(Duration::from_millis(100)).await;
        fake.answer(
            "status",
            &running().replace("\"AuthURL\":\"\"", &format!("\"AuthURL\":\"{LINK}\"")),
        );
    });
    assert_eq!(reply, LoginReply::open(Some(LINK.into())));
    assert_eq!(ran(&env.runner), Vec::<String>::new());

    env.pace.link = Duration::from_millis(20);
    fake.answer("status", &running());
    assert_eq!(env.login(renew()).await.error, Some("timeout"));
}

/// tailscaled gives the link nobody has opened yet again, unless it's days old.
#[tokio::test]
async fn a_second_renewal_gives_the_link_that_is_good_now() {
    const NEXT: &str = "https://login.tailscale.com/a/4567";
    let (_dir, root) = router(ON);
    let fake = FakeTailscaled::listen(&root);
    fake.answer("login-interactive", "");
    let status =
        |url: &str| running().replace("\"AuthURL\":\"\"", &format!("\"AuthURL\":\"{url}\""));
    // still waiting for someone; too old, so replaced; and used meanwhile,
    // with the next one a while after
    for (then, given) in [
        (vec![], LINK),
        (vec![(50, NEXT)], NEXT),
        (vec![(50, ""), (500, NEXT)], NEXT),
    ] {
        fake.answer("status", &status(LINK));
        let env = quick(root.clone(), FakeRunner::new());
        let args = LoginArgs {
            auth_key: None,
            renew: Some(true),
        };
        let (reply, ()) = tokio::join!(env.login(args), async {
            for (ms, url) in then {
                sleep(Duration::from_millis(ms)).await;
                fake.answer("status", &status(url));
            }
        });
        assert_eq!(reply, LoginReply::open(Some(given.into())));
    }
}

#[tokio::test]
async fn every_setting_goes_along_and_an_expired_key_is_replaced() {
    let (_dir, root) = router(&format!(
        "{ON}\toption login_server 'https://hs.example.com'\n"
    ));
    let fake = FakeTailscaled::listen(&root);
    for (have_key, renew, forced) in [
        (false, None, false),
        (true, None, true),
        (false, Some(true), true),
    ] {
        fake.answer("status", &needs_login("", have_key));
        let env = on(
            root.clone(),
            FakeRunner::new().answer(TAILSCALE, Output::ok("")),
        );
        let reply = env
            .login(LoginArgs {
                auth_key: None,
                renew,
            })
            .await;
        assert_eq!(reply, LoginReply::open(None));
        let up = &ran(&env.runner)[0];
        assert!(up.starts_with("/usr/sbin/tailscale up --reset --hostname="));
        assert!(up.contains(" --advertise-routes=192.168.1.0/24 "));
        assert!(up.contains(" --netfilter-mode=off "));
        assert!(up.contains(" --login-server=https://hs.example.com"));
        assert_eq!(up.contains("--force-reauth"), forced, "{up}");
    }
}

#[tokio::test]
async fn a_key_goes_to_stdin_and_nowhere_else() {
    let (_dir, root) = router(ON);
    FakeTailscaled::listen(&root).answer("status", &needs_login("", false));
    let env = on(
        root,
        FakeRunner::new().answer(
            TAILSCALE,
            Output::failed(1, "backend error: invalid key: tskey-secret not valid\n"),
        ),
    );
    let reply = env
        .login(LoginArgs {
            auth_key: Some(SecretString::new(" tskey-secret\n".into())),
            renew: None,
        })
        .await;
    assert_eq!(reply.error, Some("refused"));
    assert_eq!(
        reply.detail.as_deref(),
        Some("backend error: invalid key: \u{2026} not valid")
    );
    let up = env.runner.seen().remove(0);
    assert!(up.display().contains(" --auth-key=file:/proc/self/fd/0"));
    assert!(!up.display().contains("tskey-secret"));
    assert_eq!(up, up.clone().stdin("tskey-secret"), "without the spaces");
}

#[tokio::test]
async fn a_key_of_nothing_but_spaces_is_none() {
    let (_dir, root) = router(ON);
    FakeTailscaled::listen(&root).answer("status", &needs_login("", false));
    let env = on(root, FakeRunner::new().answer(TAILSCALE, Output::ok("")));
    let args = LoginArgs {
        auth_key: Some(SecretString::new(" \n".into())),
        renew: None,
    };
    assert!(env.login(args).await.ok);
    assert!(!ran(&env.runner)[0].contains("--auth-key"));
}

#[tokio::test]
async fn out_of_time_but_only_waiting_for_someone() {
    let late = "timeout waiting for Tailscale service to enter a Running state";
    let (_dir, root) = router(ON);
    let fake = FakeTailscaled::listen(&root);
    fake.answer("status", &needs_login(LINK, false));
    let env = on(
        root.clone(),
        FakeRunner::new().answer(TAILSCALE, Output::failed(1, late)),
    );
    assert_eq!(env.login(LoginArgs::default()).await.error, Some("timeout"));
    let state = |s: &str| json!({ "BackendState": s, "HaveNodeKey": true }).to_string();
    for (stands, reply) in [
        (state("NeedsMachineAuth"), LoginReply::open(None)),
        (state("Running"), LoginReply::open(None)),
        (
            needs_login(LINK, false),
            LoginReply::open(Some(LINK.into())),
        ),
        (state("Starting"), LoginReply::failed("timeout", None)),
    ] {
        fake.answer("status", &stands);
        let env = on(
            root.clone(),
            FakeRunner::new().answer(TAILSCALE, Output::failed(1, late)),
        );
        let args = LoginArgs {
            auth_key: Some(SecretString::new("tskey-secret".into())),
            renew: None,
        };
        assert_eq!(env.login(args).await, reply, "{stands}");
    }
}

#[tokio::test]
async fn a_tailnet_without_ssh_is_joined_all_the_same() {
    let (_dir, root) = router(&format!("{ON}\toption ssh '1'\n"));
    FakeTailscaled::listen(&root).answer("status", &needs_login("", true));
    let no = "Unable to enable local Tailscale SSH server; not enabled on Tailnet.";
    let runner = FakeRunner::new()
        .answer(TAILSCALE, Output::failed(1, no))
        .answer(TAILSCALE, Output::ok(""));
    let env = on(root, runner);
    assert!(env.login(LoginArgs::default()).await.ok);
    let ran = ran(&env.runner);
    assert_eq!(ran.len(), 2);
    assert!(ran[0].contains(" --ssh=true ") && ran[1].contains(" --ssh=false "));
}

#[tokio::test]
async fn a_control_server_that_cant_be_used_isnt_swapped_for_tailscales() {
    let (_dir, root) = router(&format!("{ON}\toption login_server 'hs.example.com'\n"));
    FakeTailscaled::listen(&root).answer("status", &needs_login("", false));
    let env = on(root, FakeRunner::new());
    assert_eq!(env.login(LoginArgs::default()).await.error, Some("server"));
    assert_eq!(ran(&env.runner), Vec::<String>::new());
}

#[test]
fn a_complaint_never_repeats_the_key() {
    let key = SecretString::new("tskey-secret".into());
    let out = Output::failed(1, "warning\ninvalid key: tskey-secret not valid\n\n");
    assert_eq!(
        complaint(&out, Some(&key)),
        "invalid key: \u{2026} not valid"
    );
    assert_eq!(complaint(&Output::failed(1, ""), None), "it gave no reason");
}

#[tokio::test]
async fn a_sign_in_tried_again_gives_the_link_nobody_opened() {
    #[derive(Debug)]
    struct HangingRunner;
    impl Runner for HangingRunner {
        async fn run(&self, _cmd: Cmd) -> io::Result<Output> {
            sleep(Duration::from_secs(5)).await;
            Ok(Output::failed(1, "timeout"))
        }
        fn start(&self, _cmd: Cmd) -> io::Result<()> {
            Ok(())
        }
        fn lines(&self, _cmd: Cmd) -> io::Result<Lines> {
            Err(io::Error::other("unused"))
        }
        fn raw_lines(&self, _cmd: Cmd) -> io::Result<RawLines> {
            Err(io::Error::other("unused"))
        }
    }
    let (_dir, root) = router(ON);
    let fake = FakeTailscaled::listen(&root);
    fake.answer("status", &needs_login(LINK, false));
    let mut hanging = on(root, HangingRunner);
    hanging.pace.step = Duration::from_millis(5);
    hanging.pace.replaced = Duration::from_millis(25);
    hanging.pace.link = Duration::from_millis(300);
    let reply = hanging.login(LoginArgs::default()).await;
    assert_eq!(reply, LoginReply::open(Some(LINK.into())));
}

/// A Go program's crash as it was seen on a router, under a limit it can't
/// start with: the reason comes first, and addresses last.
const CRASH: &str = "fatal error: failed to reserve page summary memory\n\nruntime stack:\n\
    runtime.throw({0xffa809?, 0x20000000?})\n\truntime/panic.go:1229 +0x38\n\
    runtime.rt0_go()\n\truntime/asm_arm64.s:181 +0xa8 fp=0x7ff37b8ec0 sp=0x7ff37b8e90 pc=0x48e908\n";

#[test]
fn a_crash_is_called_one_and_says_what_of() {
    let out = Output::failed(2, CRASH);
    let said = "it crashed (failed to reserve page summary memory)";
    assert_eq!(complaint(&out, None), said);
    let reply = finished(Some(&out), None);
    assert_eq!(
        (reply.error, reply.detail.as_deref()),
        (Some("crashed"), Some(said))
    );
    let key = SecretString::new("tskey-secret".into());
    let panic = Output::failed(2, "panic: bad key tskey-secret\n\ngoroutine 1 [running]:\n");
    assert_eq!(
        complaint(&panic, Some(&key)),
        "it crashed (bad key \u{2026})"
    );
}

#[tokio::test]
async fn signing_in_that_doesnt_work_says_why() {
    let (_dir, root) = router("config tailscale 'tailscale'\n");
    let env = on(root, FakeRunner::new());
    assert_eq!(env.login(LoginArgs::default()).await.error, Some("off"));

    let refused = finished(Some(&Output::failed(1, "no\n")), None);
    assert_eq!(
        (refused.error, refused.detail.as_deref()),
        (Some("refused"), Some("no"))
    );
    let late = Output::failed(
        1,
        "timeout waiting for Tailscale service to enter a Running state",
    );
    assert_eq!(finished(Some(&late), None).error, Some("timeout"));
    let elsewhere = Output::failed(1, "can't change --login-server without --force-reauth");
    assert_eq!(
        finished(Some(&elsewhere), None),
        LoginReply::failed("other_server", None)
    );
    assert_eq!(finished(None, None).error, Some("not_running"));
}

#[tokio::test]
async fn tailscaled_that_never_answers() {
    let (_dir, root) = router(ON);
    let env = quick(root, FakeRunner::new());
    assert_eq!(
        env.login(LoginArgs::default()).await.error,
        Some("not_running")
    );
}

#[tokio::test]
async fn signing_out() {
    let (_dir, root) = router(ON);
    let env = on(
        root,
        FakeRunner::new().answer("/usr/sbin/tailscale logout", Output::ok("")),
    );
    assert!(env.logout().await.ok);
    // no script left: it couldn't run
    assert!(!env.logout().await.ok);
}

// ---- telling the settings --------------------------------------------------

/// What `tailscale set` was given, call by call.
fn sets(r: &FakeRunner) -> Vec<String> {
    let set = |c: &String| {
        c.strip_prefix("/usr/sbin/tailscale set ")
            .map(str::to_owned)
    };
    ran(r).iter().filter_map(set).collect()
}

/// `tailscale set` in a tailnet, as tailscaled 1.106 takes and refuses it:
/// all of a call's flags or none, checked with the settings it already has.
/// `--exit-node-allow-lan-access` needs no exit node there; only `tailscale
/// up` wants one with it.
#[derive(Debug, Default)]
struct Tailnet {
    has_exit: bool,
    has_ssh: bool,
    prefs: std::sync::Mutex<BTreeMap<String, String>>,
    calls: std::sync::Mutex<Vec<String>>,
}

impl Tailnet {
    fn has(&self, flag: &str, value: &str) -> bool {
        self.prefs
            .lock()
            .unwrap()
            .get(flag)
            .is_some_and(|v| v == value)
    }

    fn run(&self, cmd: &Cmd) -> Output {
        let line = cmd.display();
        let flags = line.strip_prefix("/usr/sbin/tailscale set ").unwrap();
        self.calls.lock().unwrap().push(flags.to_owned());
        let mut new = self.prefs.lock().unwrap().clone();
        for f in flags.split(' ') {
            let (flag, value) = f.split_once('=').unwrap();
            if flag == "--exit-node" && value.parse::<IpAddr>().is_ok() && !self.has_exit {
                return Output::failed(1, format!("no node found in netmap with IP {value}"));
            }
            drop(new.insert(flag.to_owned(), value.to_owned()));
        }
        let is = |flag: &str, value: &str| new.get(flag).is_some_and(|v| v == value);
        let mut errors = Vec::new();
        if is("--ssh", "true") && !self.has_ssh {
            errors.push(NO_SSH);
        }
        if is("--advertise-exit-node", "true") && !is("--exit-node", "") {
            errors.push("Cannot advertise an exit node and use an exit node at the same time.");
        }
        if errors.is_empty() {
            *self.prefs.lock().unwrap() = new;
            return Output::ok("");
        }
        Output::failed(1, errors.join("\n"))
    }
}

const NO_SSH: &str = "Unable to enable local Tailscale SSH server; not enabled on Tailnet.";

#[tokio::test]
async fn what_the_tailnet_doesnt_have_holds_back_nothing_else() {
    let (_dir, root) = router(&format!(
        "{ON}\toption hostname 'attic'\n\toption use_exit '1'\n\toption exit_node '100.64.0.9'\n\toption ssh '1'\n"
    ));
    let gone = "no node found in netmap with IP 100.64.0.9";
    let both = format!("{NO_SSH}; {gone}");
    for (has_exit, has_ssh, said) in [
        (true, true, None),
        (false, true, Some(gone)),
        (true, false, Some(NO_SSH)),
        (false, false, Some(both.as_str())),
    ] {
        // SSH is on already when signing in turned it on, or the tailnet's
        // policy had it then
        for ssh_before in ["false", "true"] {
            let what = format!("exit {has_exit}, SSH {has_ssh}, before {ssh_before}");
            let before = [("--ssh", ssh_before), ("--exit-node", "100.64.0.7")];
            let now = Arc::new(Tailnet {
                has_exit,
                has_ssh,
                prefs: std::sync::Mutex::new(
                    before.map(|(k, v)| (k.to_owned(), v.to_owned())).into(),
                ),
                ..Tailnet::default()
            });
            let tailscale = Arc::clone(&now);
            let runner = Answers::new(move |cmd| Some(tailscale.run(cmd)));
            let env = on(root.clone(), runner);
            assert_eq!(env.tell(&env.settings()).await.as_deref(), said, "{what}");
            assert!(now.has("--hostname", "attic"), "{what}");
            assert!(now.has("--advertise-routes", "192.168.1.0/24"), "{what}");
            // the home network's own way is kept with any exit node, and
            // the old one stays while the new one can't be had
            assert!(now.has("--exit-node-allow-lan-access", "true"), "{what}");
            let node = if has_exit { "100.64.0.9" } else { "100.64.0.7" };
            assert!(now.has("--exit-node", node), "{what}");
            assert_eq!(now.has("--ssh", "true"), has_ssh, "{what}");
            let calls = now.calls.lock().unwrap().len();
            assert_eq!(calls, if said.is_none() { 1 } else { 4 }, "{what}");
        }
    }
}

#[tokio::test]
async fn all_is_well_by_the_time_they_are_told_one_by_one() {
    let (_dir, root) = router(&format!(
        "{ON}\toption use_exit '1'\n\toption exit_node '100.64.0.9'\n\toption ssh '1'\n"
    ));
    let runner = FakeRunner::new()
        .answer(TAILSCALE, Output::failed(1, "starting"))
        .answer(TAILSCALE, Output::ok(""))
        .answer(TAILSCALE, Output::ok(""))
        .answer(TAILSCALE, Output::ok(""));
    let env = on(root, runner);
    assert_eq!(env.tell(&env.settings()).await, None);
    let sets = sets(&env.runner);
    assert_eq!(sets.len(), 4);
    assert!(sets[0].contains("--exit-node=100.64.0.9") && sets[0].contains("--ssh=true"));
    assert_eq!(sets[1], "--ssh=true");
    assert!(!sets[2].contains("--exit-node=") && !sets[2].contains("--ssh="));
    assert_eq!(sets[3], "--exit-node=100.64.0.9");
}

#[tokio::test]
async fn a_refusal_with_nothing_to_tell_apart() {
    let (_dir, root) = router(ON);
    let env = on(
        root,
        FakeRunner::new().answer(TAILSCALE, Output::failed(1, "no")),
    );
    assert_eq!(env.tell(&env.settings()).await.as_deref(), Some("no"));
    assert_eq!(sets(&env.runner).len(), 1);
}

// ---- ping and check --------------------------------------------------------

#[tokio::test]
async fn a_ping_goes_on_while_its_relayed() {
    let (_dir, root) = router(ON);
    let fake = FakeTailscaled::listen(&root);
    fake.answer("status", &running());
    fake.answer(
        "ping",
        &json!({ "LatencySeconds": 0.03, "DERPRegionCode": "lhr" }).to_string(),
    );
    let env = quick(root, FakeRunner::new());
    let args = |a: &str| PingArgs {
        address: Some(a.to_owned()),
    };
    let r = env.ping(&args("100.64.0.2")).await;
    assert_eq!((r.ok, r.via, r.ms), (true, Some(Via::Relay), Some(30.0)));
    let asked = |fake: &FakeTailscaled| {
        fake.asked
            .lock()
            .unwrap()
            .iter()
            .filter(|l| l.starts_with("POST /localapi/v0/ping?ip=100.64.0.2&type=disco"))
            .count()
    };
    assert_eq!(asked(&fake), PINGS);

    fake.asked.lock().unwrap().clear();
    fake.answer(
        "ping",
        &json!({ "LatencySeconds": 0.002, "Endpoint": "198.51.100.4:41641" }).to_string(),
    );
    assert_eq!(env.ping(&args("100.64.0.2")).await.via, Some(Via::Direct));
    assert_eq!(asked(&fake), 1);

    for bad in ["", "nas", "100.64.0.2&type=TSMP"] {
        assert_eq!(env.ping(&args(bad)).await.error, Some("address"), "{bad}");
    }
}

#[tokio::test]
async fn a_check_with_its_relays_named() {
    let (_dir, root) = router(ON);
    FakeTailscaled::listen(&root).answer(
        "derpmap",
        &json!({ "Regions": { "8": { "RegionCode": "lhr", "RegionName": "London" } } }).to_string(),
    );
    let report = json!({ "UDP": true, "RegionLatency": { "8": 9_000_000 } });
    let runner = FakeRunner::new()
        .answer(
            "/usr/sbin/tailscale netcheck --format=json-line",
            Output::ok(report.to_string()),
        )
        .answer(TAILSCALE, Output::ok("not json"));
    let env = on(root, runner);
    let c = env.check().await;
    assert!(c.ok && c.udp);
    assert_eq!(c.relays[0].name, "London");
    assert_eq!(env.check().await, CheckReply::default());
}

// ---- the object ------------------------------------------------------------

#[tokio::test]
async fn the_pages_object() {
    let (_dir, root) = router(ON);
    let fake = FakeTailscaled::listen(&root);
    fake.answer("status", &running());
    let runner = FakeRunner::new()
        .answer("/usr/sbin/tailscale up", Output::ok(""))
        .answer("/usr/sbin/tailscale logout", Output::ok(""));
    let objects = crate::tailscale::objects_with(on(root.clone(), runner));
    let served = Served::new(objects).await.unwrap();
    let call = async |method, args| {
        served
            .call("milkflint.tailscale", method, args)
            .await
            .unwrap()
    };
    let s = call("status", json!({})).await;
    assert_eq!(s["state"], "running");
    assert_eq!(s["me"]["addresses"], json!(["100.64.0.1"]));
    assert_eq!(s["peers"][0]["via"], Value::Null);
    assert_eq!(call("exit_nodes", json!({})).await, json!({ "nodes": [] }));
    let p = call("ping", json!({ "address": "nas" })).await;
    assert_eq!(p["error"], "address");
    assert_eq!(call("login", json!({ "auth_key": "k" })).await["ok"], true);
    assert_eq!(call("logout", json!({})).await["ok"], true);
    assert_eq!(call("check", json!({})).await["ok"], false);
    // the link waits for whoever may open it, while Tailscale is on
    fake.answer("status", &needs_login(LINK, false));
    assert_eq!(call("link", json!({})).await["auth_url"], LINK);
    std::fs::write(root.path("/etc/config/milkflint"), "config mode 'mode'\n").unwrap();
    assert_eq!(call("link", json!({})).await["auth_url"], Value::Null);
}

#[tokio::test]
async fn signing_out_says_what_went_wrong() {
    let (_dir, root) = router(ON);
    let runner = FakeRunner::new()
        .answer(TAILSCALE, Output::ok(""))
        .answer(TAILSCALE, Output::failed(1, "not signed in\n"));
    let env = on(root, runner);
    let reply = |ok, detail: Option<&str>| LogoutReply {
        ok,
        detail: detail.map(str::to_owned),
    };
    assert_eq!(env.logout().await, reply(true, None));
    assert_eq!(env.logout().await, reply(false, Some("not signed in")));
    assert_eq!(env.logout().await, reply(false, None), "it couldn't run");
}

#[tokio::test]
async fn a_ping_that_is_lost() {
    let (_dir, root) = router(ON);
    let env = quick(root.clone(), FakeRunner::new());
    let to = PingArgs {
        address: Some("100.64.0.2".to_owned()),
    };
    assert_eq!(env.ping(&to).await.error, Some("not_running"));
    let fake = FakeTailscaled::listen(&root);
    fake.answer("status", &running());
    let relayed = json!({ "LatencySeconds": 0.03, "DERPRegionCode": "lhr" }).to_string();
    // the first is lost, the third as well: what the second said is known
    fake.answer_each("ping", &["lost", &relayed, "lost"]);
    let reply = env.ping(&to).await;
    assert_eq!((reply.ok, reply.via), (true, Some(Via::Relay)));
    assert_eq!(fake.asked.lock().unwrap().len(), 4);
    fake.answer("ping", "lost");
    assert_eq!(env.ping(&to).await.error, Some("no_answer"));
}

#[tokio::test]
async fn a_new_key_when_tailscaled_has_gone() {
    let (_dir, root) = router(ON);
    let fake = FakeTailscaled::listen(&root);
    fake.answer("status", &running());
    let env = quick(root, FakeRunner::new());
    let renew = LoginArgs {
        auth_key: None,
        renew: Some(true),
    };
    // it refuses the new sign-in
    assert_eq!(env.login(renew).await.error, Some("not_running"));
    // and gone when a sign-in that took too long is looked at
    fake.answer("status", "gone");
    assert_eq!(env.late(None).await.error, Some("not_running"));
}
