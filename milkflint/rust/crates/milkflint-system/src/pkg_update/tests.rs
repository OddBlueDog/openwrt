//! The updater against a pretend feed: whole runs, from the page's call to
//! the status it reads.

use std::collections::BTreeSet;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use milkflint_core::lock;
use milkflint_sys::{FakeClock, FakeRunner, Lines, Output, RawLines};

use milkflint_ubus::testing::Served;

use super::updater::{run, tool};
use super::*;

const RELEASE: &str = "1.0.0b12";
const START: u64 = 1_800_000_000;

/// The router's programs, as the updater sees them: a feed, apk and hooks.
#[derive(Debug, Default)]
struct World {
    /// The versions the feed has of each package.
    feed: Vec<(&'static str, &'static str)>,
    /// The hooks that say no (`"after 1.1-r1"`).
    refuses: BTreeSet<&'static str>,
    /// Taken out of the feed once a hook has run.
    vanishes: Option<&'static str>,
    /// How long each hook takes.
    hook: Duration,
    /// apk can't reach the feed.
    offline: bool,
    /// How getting tested.json goes, when it isn't there as it should be.
    tested: Option<Tested>,
    /// apk's whole reply to a dump of the index.
    garbled: Option<&'static str>,
    /// A hook that ends another way than by its own word.
    ends: Option<Output>,
    /// apk leaves the package out altogether when it adds this version.
    loses: Option<&'static str>,
    /// What was done, in order: hooks and `apk add`.
    done: Vec<String>,
    /// The changes to the settings.
    saved: Vec<Cmd>,
}

/// What comes of asking for tested.json.
#[derive(Debug, Clone, Copy)]
enum Tested {
    /// uclient-fetch ends with this status and says why.
    Refused(i32, &'static str),
    /// It has this in it.
    Has(&'static str),
}

impl World {
    fn refuse(&mut self, hook: &'static str) {
        let _ = self.refuses.insert(hook);
    }
}

#[derive(Debug, Clone)]
struct Programs {
    root: Root,
    clock: FakeClock,
    world: Arc<Mutex<World>>,
}

impl Programs {
    fn apk(&self, args: &[String]) -> Output {
        let mut world = lock(&self.world);
        match args.first().map(String::as_str) {
            Some("adbdump") if world.garbled.is_some() => {
                Output::ok(world.garbled.unwrap_or_default())
            }
            Some("adbdump") => {
                let mut dump = String::from("#%SCHEMA: 0x78646e69\npackages:\n");
                for (name, version) in &world.feed {
                    dump.push_str("  - name: ");
                    dump.push_str(name);
                    dump.push_str("\n    version: ");
                    dump.push_str(version);
                    dump.push_str("\n    arch: aarch64\n");
                }
                Output::ok(dump)
            }
            Some("add") => {
                let spec = args.last().cloned().unwrap_or_default();
                world.done.push(format!("add {spec}"));
                let (name, version) = spec.split_once("@milkflint=").unwrap();
                if !world.feed.contains(&(name, version)) {
                    return Output::failed(1, "ERROR: unable to select packages");
                }
                if world.loses == Some(version) {
                    self.root.remove("/lib/apk/db/installed");
                    return Output::failed(1, "ERROR: no space left on device");
                }
                self.root
                    .write_atomic(
                        "/lib/apk/db/installed",
                        format!("P:other\nV:9-r9\n\nP:{name}\nV:{version}\n").as_bytes(),
                        0o644,
                    )
                    .unwrap();
                Output::ok(format!("OK: {name} {version}"))
            }
            _ => Output::ok(""),
        }
    }

    async fn hook(&self, args: &[String]) -> Output {
        let step = args.join(" ");
        let (took, no) = {
            let mut world = lock(&self.world);
            world.done.push(step.clone());
            let no = world.refuses.iter().any(|r| step.starts_with(r));
            if let Some(gone) = world.vanishes.filter(|_| step.starts_with("after")) {
                world.feed.retain(|(_, version)| *version != gone);
            }
            (world.hook, no)
        };
        self.clock.advance(took);
        tokio::time::sleep(took).await;
        if !no {
            return Output::ok("");
        }
        let ends = lock(&self.world).ends.clone();
        ends.unwrap_or_else(|| Output::failed(1, ""))
    }
}

impl Runner for Programs {
    async fn run(&self, cmd: Cmd) -> io::Result<Output> {
        let args: Vec<String> = cmd
            .arg_list()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let program = cmd.program().to_string_lossy().into_owned();
        Ok(match program.as_str() {
            "/sbin/uci" => {
                lock(&self.world).saved.push(cmd);
                Output::ok("")
            }
            "/bin/uclient-fetch" => {
                let (offline, tested) = {
                    let world = lock(&self.world);
                    (world.offline, world.tested)
                };
                if offline {
                    return Ok(Output::failed(4, ""));
                }
                let [.., file, url] = args.as_slice() else {
                    return Ok(Output::failed(1, ""));
                };
                let text = match tested.filter(|_| url.ends_with("/tested.json")) {
                    Some(Tested::Refused(code, why)) => return Ok(Output::failed(code, why)),
                    Some(Tested::Has(text)) => text.to_owned(),
                    None => format!(
                        r#"{{"app":{{"1.0-r1":["{RELEASE}"],"1.1-r1":["0.0z","{RELEASE}"],"1.2-r1":["0.0z"]}},
                            "app2":{{"1.0-r1":["{RELEASE}"]}}}}"#
                    ),
                };
                std::fs::write(file, text)?;
                Output::ok("")
            }
            "/usr/bin/apk" => self.apk(&args),
            _ if program.contains(HOOKS) => self.hook(&args).await,
            _ => Output::failed(127, ""),
        })
    }

    fn lines(&self, cmd: Cmd) -> io::Result<Lines> {
        FakeRunner::new().lines(cmd)
    }

    fn raw_lines(&self, cmd: Cmd) -> io::Result<RawLines> {
        FakeRunner::new().raw_lines(cmd)
    }

    fn start(&self, cmd: Cmd) -> io::Result<()> {
        FakeRunner::new().start(cmd)
    }
}

struct Router {
    _dir: tempfile::TempDir,
    env: Env<Programs>,
}

impl Router {
    /// The feed has 1.0, 1.1 and 1.2 of `app`, the last not tested with this
    /// release.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let clock = FakeClock::new(START);
        let programs = Programs {
            root: root.clone(),
            clock: clock.clone(),
            world: Arc::new(Mutex::new(World {
                feed: vec![
                    ("app", "1.0-r1"),
                    ("app2", "1.0-r1"),
                    ("app", "1.2-r1"),
                    ("app", "1.1-r1"),
                ],
                ..World::default()
            })),
        };
        for (path, text) in [
            (
                "/etc/apk/repositories.d/milkflint.list",
                "# ours\n@milkflint https://feed.example/packages.adb\n",
            ),
            ("/etc/apk/world", "other\napp@milkflint=0.9\nbase\n"),
            (
                "/etc/openwrt_release",
                "DISTRIB_ID='x'\nDISTRIB_RELEASE='1.0.0b12'\n",
            ),
            ("/usr/libexec/milkflint/pkg-update.d/app", "#!/bin/sh\n"),
            ("/usr/libexec/milkflint/pkg-update.d/app2", "#!/bin/sh\n"),
        ] {
            let path = root.path(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            if path.starts_with(root.path(HOOKS)) {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        root.mkdir_all("/etc/config");
        root.mkdir_all("/lib/apk/db");
        Self {
            _dir: dir,
            env: Env(Host::new(root, programs, clock)),
        }
    }

    fn with(self, change: impl FnOnce(&mut World)) -> Self {
        change(&mut lock(&self.env.runner.world));
        self
    }

    /// `app` in this version is installed.
    fn having(self, version: &str) -> Self {
        std::fs::write(
            self.env.root.path("/lib/apk/db/installed"),
            format!("P:app\nV:{version}\n"),
        )
        .unwrap();
        self
    }

    async fn install(&self, want: &str) -> u8 {
        run(&self.env, "app", "install", want).await
    }

    /// What was done since the last time it was asked.
    fn done(&self) -> Vec<String> {
        std::mem::take(&mut lock(&self.env.runner.world).done)
    }

    fn status(&self) -> Value {
        self.env.status_of("app")
    }

    fn field(&self, name: &str) -> Value {
        self.status().get(name).cloned().unwrap_or_default()
    }

    /// Its line in apk's world.
    fn world(&self) -> String {
        let world = self.env.root.read_or_empty("/etc/apk/world");
        let ours: Vec<&str> = world.lines().filter(|l| l.starts_with("app")).collect();
        ours.join(",")
    }

    /// The changes to the settings since the last time it was asked.
    fn saved(&self) -> Vec<Cmd> {
        std::mem::take(&mut lock(&self.env.runner.world).saved)
    }
}

fn batch(script: &str) -> Cmd {
    Cmd::new("/sbin/uci")
        .arg("batch")
        .stdin(script)
        .timeout(Duration::from_secs(30))
        .keep_on_drop()
}

#[tokio::test]
async fn a_check_finds_the_versions_tested_with_this_release() {
    let router = Router::new().having("1.0-r1");
    assert_eq!(run(&router.env, "app", "check", "").await, 0);
    let status = router.status();
    assert_eq!(status["versions"], json!(["1.1-r1", "1.0-r1"]));
    assert_eq!(status["latest"], "1.1-r1");
    assert_eq!(status["installed"], "1.0-r1");
    assert_eq!(status["ok"], true);
    assert_eq!(status["busy"], false);
    assert_eq!(router.done(), Vec::<String>::new());
    // nothing of the downloads left in memory
    let left = router.env.root.list(RUN);
    assert!(
        !left
            .iter()
            .any(|f| f.contains("feed") || f.contains("tested")),
        "{left:?}"
    );
}

#[tokio::test]
async fn an_install_and_going_back() {
    let router = Router::new().having("1.0-r1");
    assert_eq!(router.install("").await, 0);
    assert_eq!(
        router.done(),
        [
            "before 1.1-r1 1.0-r1 false false",
            "add app@milkflint=1.1-r1",
            "settings_ok 1.1-r1 1.0-r1 false false",
            "after 1.1-r1 1.0-r1 false false",
        ]
    );
    assert_eq!(router.field("ok"), true);
    assert_eq!(router.field("installed"), "1.1-r1");
    assert_eq!(router.world(), "app=1.1-r1");
    assert_eq!(router.saved(), [], "the newest: nothing to keep back");
    // another look at the feed keeps what the install said
    let log = router.field("log");
    assert!(log.is_string(), "{log}");
    assert_eq!(run(&router.env, "app", "check", "").await, 0);
    assert_eq!(router.field("log"), log);

    assert_eq!(router.install("1.0-r1").await, 0);
    assert_eq!(
        router.done(),
        [
            "before 1.0-r1 1.1-r1 true false",
            "add app@milkflint=1.0-r1",
            "settings_ok 1.0-r1 1.1-r1 true false",
            "after 1.0-r1 1.1-r1 true false",
        ]
    );
    assert_eq!(
        router.saved(),
        [batch(
            "set milkflint.pkgupdate=pkgupdate\nset milkflint.pkgupdate.app_pinned='1.0-r1'\ncommit milkflint\n"
        )],
        "kept back"
    );

    // 1.2 wasn't tested with this release: nothing is touched
    assert_eq!(router.install("1.2-r1").await, 0);
    assert_eq!(router.field("error"), "version");
    assert_eq!(router.done(), Vec::<String>::new());
    assert_eq!(router.world(), "app=1.0-r1");
}

#[tokio::test]
async fn whichever_step_says_no_the_version_that_was_there_is_back() {
    let rollback = [
        "settings_ok 1.0-r1 1.1-r1 true true",
        "after 1.0-r1 1.1-r1 true true",
    ];
    for (no, error, ran) in [
        (
            "before 1.1-r1",
            "before",
            vec![
                "before 1.1-r1 1.0-r1 false false",
                "settings_ok 1.0-r1 1.0-r1 false true",
                "after 1.0-r1 1.0-r1 false true",
            ],
        ),
        (
            "settings_ok 1.1-r1",
            "settings",
            [
                &[
                    "before 1.1-r1 1.0-r1 false false",
                    "add app@milkflint=1.1-r1",
                    "settings_ok 1.1-r1 1.0-r1 false false",
                    "add app@milkflint=1.0-r1",
                ][..],
                &rollback[..],
            ]
            .concat(),
        ),
        (
            "after 1.1-r1",
            "after",
            [
                &[
                    "before 1.1-r1 1.0-r1 false false",
                    "add app@milkflint=1.1-r1",
                    "settings_ok 1.1-r1 1.0-r1 false false",
                    "after 1.1-r1 1.0-r1 false false",
                    "add app@milkflint=1.0-r1",
                ][..],
                &rollback[..],
            ]
            .concat(),
        ),
    ] {
        let router = Router::new().having("1.0-r1").with(|w| w.refuse(no));
        assert_eq!(router.install("").await, 0);
        assert_eq!(router.field("error"), error);
        assert_eq!(router.field("ok"), false, "{no}");
        assert_eq!(router.field("back_on"), true, "{no}");
        assert_eq!(router.field("installed"), "1.0-r1", "{no}");
        assert_eq!(router.done(), ran, "{no}");
        let log = router.field("log");
        assert!(
            log.as_str().unwrap().ends_with("1.0-r1 is back on"),
            "{log}"
        );
    }
}

#[tokio::test]
async fn a_version_the_feed_no_longer_has_cant_go_back_on() {
    let router = Router::new().having("1.0-r1").with(|w| {
        w.vanishes = Some("1.0-r1");
        w.refuse("after 1.1-r1 1.0-r1 false false");
    });
    assert_eq!(router.install("").await, 0);
    assert_eq!(router.field("error"), "after");
    assert_eq!(router.field("back_on"), false);
    assert_eq!(router.field("installed"), "1.1-r1");
    assert_eq!(router.world(), "app=1.1-r1");
    assert_eq!(
        router.done().split_off(4),
        [
            "add app@milkflint=1.0-r1",
            "settings_ok 1.1-r1 1.1-r1 false true",
            "after 1.1-r1 1.1-r1 false true",
        ],
        "the hooks of the version that stays"
    );
    let log = router.field("log");
    assert!(log.as_str().unwrap().contains("1.1-r1 stays installed"));
}

#[tokio::test]
async fn how_a_hook_ended_is_in_the_log() {
    let signal = Output {
        signal: Some(9),
        ..Output::default()
    };
    for (ends, says) in [
        (None, "app 1.1-r1: its before said no"),
        (
            Some(Output::failed(3, "")),
            "app 1.1-r1: its before ended with 3",
        ),
        (Some(signal), "app 1.1-r1: its before ended with -9"),
        // it couldn't be started
        (
            Some(Output::default()),
            "app 1.1-r1: its before ended with -1",
        ),
    ] {
        let router = Router::new().with(|w| {
            w.refuse("before");
            w.ends = ends;
        });
        assert_eq!(router.install("").await, 0);
        assert_eq!(router.field("log"), says);
        assert_eq!(router.field("error"), "before");
    }
}

#[tokio::test]
async fn a_rollback_whose_hooks_refuse_says_so() {
    let router = Router::new().having("1.0-r1").with(|w| {
        w.refuse("after 1.1-r1");
        w.refuse("settings_ok 1.0-r1");
    });
    assert_eq!(router.install("").await, 0);
    assert_eq!(router.field("back_on"), true);
    let log = router.field("log");
    let log = log.as_str().unwrap();
    assert!(
        log.ends_with("1.0-r1 is back on, but its hooks said no"),
        "{log}"
    );
}

#[tokio::test]
async fn an_install_that_leaves_nothing_behind() {
    let router = Router::new().having("1.0-r1").with(|w| {
        w.loses = Some("1.1-r1");
        w.vanishes = Some("1.0-r1");
    });
    // the version that was there goes back on
    assert_eq!(router.install("").await, 0);
    assert_eq!(router.field("error"), "install");
    assert_eq!(router.field("back_on"), true);
    assert_eq!(router.world(), "app=1.0-r1");
    // and when the feed hasn't it any more, nothing is there
    let old = Router::new()
        .having("0.9-r1")
        .with(|w| w.loses = Some("1.1-r1"));
    assert_eq!(old.install("").await, 0);
    assert_eq!(old.field("back_on"), false);
    assert_eq!(old.field("installed"), "");
    let log = old.field("log");
    let log = log.as_str().unwrap();
    assert!(
        log.ends_with("0.9-r1 didn't go back on: nothing stays installed"),
        "{log}"
    );
    let done = old.done();
    assert_eq!(done.last().unwrap(), "add app@milkflint=0.9-r1", "no hooks");
}

#[tokio::test]
async fn a_version_kept_back_is_let_go_by_the_newest() {
    let router = Router::new().having("1.0-r1");
    for (pinned, shown) in [("", Value::Null), ("1.0-r1", json!("1.0-r1"))] {
        let settings = format!("config pkgupdate 'pkgupdate'\n\toption app_pinned '{pinned}'\n");
        router
            .env
            .root
            .write_atomic("/etc/config/milkflint", settings.as_bytes(), 0o644)
            .unwrap();
        assert_eq!(run(&router.env, "app", "check", "").await, 0);
        assert_eq!(router.field("pinned"), shown);
    }
    assert_eq!(router.install("").await, 0);
    assert_eq!(
        router.saved(),
        [batch(
            "delete milkflint.pkgupdate.app_pinned\ncommit milkflint\n"
        )]
    );
}

#[tokio::test]
async fn apks_world_with_the_package_named_twice_not_at_all_or_unreadable() {
    let world = "/etc/apk/world";
    for (before, after) in [
        (&b"a\napp>1\n\napp@milkflint\nb"[..], "a\napp=1.1-r1\nb\n"),
        (b"a\napplet\n", "a\napplet\napp=1.1-r1\n"),
        (b"", "app=1.1-r1\n"),
    ] {
        let router = Router::new();
        let root = &router.env.root;
        root.write_atomic(world, before, 0o644).unwrap();
        assert_eq!(router.install("").await, 0);
        assert_eq!(root.read_or_empty(world), after);
    }
    let router = Router::new();
    let root = &router.env.root;
    root.write_atomic(world, b"caf\xe9\n", 0o644).unwrap();
    assert_eq!(router.install("").await, 0);
    assert_eq!(router.field("ok"), true);
    let kept = root.read_bytes(world).unwrap();
    assert_eq!(kept.as_deref(), Some(&b"caf\xe9\n"[..]));
}

#[tokio::test]
async fn an_index_that_isnt_one_or_lists_a_version_twice() {
    let router = Router::new().with(|w| w.garbled = Some("ERROR: not an adb"));
    assert_eq!(router.install("").await, 0);
    assert_eq!(router.field("error"), "feed");
    let twice = Router::new().with(|w| {
        w.feed.extend([("app", "1.1-r1"), ("app", "not a version")]);
    });
    assert_eq!(run(&twice.env, "app", "check", "").await, 0);
    assert_eq!(twice.field("versions"), json!(["1.1-r1", "1.0-r1"]));
}

#[tokio::test]
async fn an_install_that_cant_take_its_turn() {
    let router = Router::new().having("1.0-r1");
    router.env.root.mkdir_all(LOCK);
    assert_eq!(router.install("").await, 1);
    let status = router.status();
    assert_eq!(
        (&status["error"], &status["ok"], &status["busy"]),
        (&json!("lock"), &json!(false), &json!(false))
    );
    assert_eq!(router.done(), Vec::<String>::new());
}

#[tokio::test]
async fn a_first_install_that_fails_has_nothing_to_go_back_to() {
    let router = Router::new().with(|w| w.refuse("after"));
    assert_eq!(router.install("").await, 0);
    assert_eq!(router.field("error"), "after");
    assert_eq!(router.field("back_on"), Value::Null);
    assert_eq!(
        router.done().last().unwrap(),
        "after 1.1-r1 - false false",
        "no rollback"
    );
}

#[tokio::test]
async fn a_feed_out_of_reach_changes_nothing() {
    let router = Router::new().having("1.0-r1").with(|w| w.offline = true);
    assert_eq!(router.install("").await, 0);
    assert_eq!(router.field("error"), "feed");
    assert_eq!(router.field("busy"), false);
    assert_eq!(router.field("installed"), "1.0-r1");
    assert_eq!(router.done(), Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn two_packages_at_once_go_one_after_the_other() {
    let router = Router::new()
        .having("1.0-r1")
        .with(|w| w.hook = Duration::from_secs(4));
    let second = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        run(&router.env, "app2", "install", "").await
    };
    let look = async {
        tokio::time::sleep(Duration::from_secs(3)).await;
        router.env.status_of("app2")
    };
    let (a, b, waiting) = tokio::join!(router.install(""), second, look);
    assert_eq!((a, b), (0, 0));
    assert_eq!(waiting["busy"], true);
    assert_eq!(waiting["waiting"], true);
    let done = router.done();
    let adds: Vec<&String> = done.iter().filter(|d| d.starts_with("add")).collect();
    assert_eq!(
        adds,
        ["add app@milkflint=1.1-r1", "add app2@milkflint=1.0-r1"]
    );
    let end = done.iter().position(|d| d.starts_with("after 1.1-r1"));
    let next = done.iter().position(|d| d.starts_with("before 1.0-r1"));
    assert!(end < next, "{done:?}");
    assert_eq!(router.env.status_of("app2")["ok"], true);
}

#[tokio::test(start_paused = true)]
async fn a_long_install_is_busy_to_its_end() {
    // a slow line and slow hooks: over ten minutes in all
    let router = Router::new()
        .having("1.0-r1")
        .with(|w| w.hook = Duration::from_secs(290));
    let meanwhile = async {
        tokio::time::sleep(Duration::from_secs(700)).await;
        assert_eq!(router.field("busy"), true, "after 700 s");
        router.install("1.0-r1").await
    };
    let (first, second) = tokio::join!(router.install(""), meanwhile);
    assert_eq!(first, 0);
    assert_eq!(second, 1, "refused while the first runs");
    assert_eq!(router.field("installed"), "1.1-r1");
    assert_eq!(router.done().len(), 4, "the hooks and apk, once");
}

/// The page's look at whether it runs has the lock for a moment.
#[tokio::test(start_paused = true)]
async fn it_starts_though_the_page_is_looking() {
    let router = Router::new().having("1.0-r1");
    router.env.root.mkdir_all(RUN);
    let path = router.env.root.path(running("app"));
    drop(FileLock::try_acquire(&path).unwrap());
    let look = std::fs::File::open(&path).unwrap();
    look.try_lock_shared().unwrap();
    let page = async {
        tokio::time::sleep(Duration::from_millis(1)).await;
        drop(look);
    };
    let (code, ()) = tokio::join!(router.install(""), page);
    assert_eq!((code, router.field("installed")), (0, json!("1.1-r1")));
}

#[tokio::test]
async fn a_run_that_died_is_over_whatever_the_clock_says() {
    let router = Router::new().having("1.0-r1");
    // before NTP set the clock back; just now; long ago
    for started in [START + 86_400, START, 0] {
        router.env.root.mkdir_all(RUN);
        std::fs::write(
            router
                .env
                .root
                .path("/var/run/milkflint/pkg-update-app.json"),
            format!(r#"{{"busy":true,"waiting":true,"started":{started}}}"#),
        )
        .unwrap();
        assert_eq!(router.field("busy"), false, "{started}");
        assert_eq!(router.field("waiting"), false, "{started}");
        assert_eq!(run(&router.env, "app", "check", "").await, 0, "{started}");
    }
}

/// The page's calls, with the programs only noted.
struct Page {
    router: Router,
    runner: FakeRunner,
    served: Served,
}

impl Page {
    async fn on(runner: FakeRunner) -> Self {
        let router = Router::new().having("1.0-r1");
        let env = Env(Host::new(
            router.env.root.clone(),
            runner.clone(),
            FakeClock::new(START),
        ));
        Self {
            router,
            runner,
            served: Served::new(objects_with(env)).await.unwrap(),
        }
    }

    async fn call(&self, method: &str, args: Value) -> Value {
        self.served
            .call("milkflint.packages", method, args)
            .await
            .unwrap()
    }

    fn started(&self) -> Vec<String> {
        self.runner.seen().iter().map(Cmd::display).collect()
    }
}

#[tokio::test]
async fn the_page_starts_the_updater() {
    let page = Page::on(FakeRunner::new()).await;
    assert_eq!(
        page.call("status", json!({ "name": "app" })).await,
        json!({ "busy": false, "installed": "1.0-r1" })
    );
    let ok = json!({ "ok": true });
    assert_eq!(page.call("check", json!({ "name": "app" })).await, ok);
    assert_eq!(page.call("install", json!({ "name": "app" })).await, ok);
    let back = json!({ "name": "app", "version": "1.0-r1" });
    assert_eq!(page.call("install", back).await, ok);
    assert_eq!(
        page.started(),
        [
            format!("{UPDATER} app check"),
            format!("{UPDATER} app install "),
            format!("{UPDATER} app install 1.0-r1"),
        ]
    );
    assert_eq!(objects().len(), 1);
}

#[tokio::test]
async fn what_the_page_is_told_when_nothing_starts() {
    let page = Page::on(FakeRunner::new()).await;
    let none = json!({ "error": "name" });
    for name in [
        json!({}),
        json!({ "name": "nginx" }),
        json!({ "name": "../app" }),
    ] {
        for method in ["status", "check", "install"] {
            assert_eq!(
                page.call(method, name.clone()).await,
                none,
                "{method} {name}"
            );
        }
    }
    let odd = json!({ "name": "app", "version": "1.0; reboot" });
    assert_eq!(
        page.call("install", odd).await,
        json!({ "error": "version" })
    );
    // one is at work on it already
    let root = &page.router.env.root;
    root.mkdir_all(RUN);
    root.write_atomic(status_file("app"), br#"{"busy":true}"#, 0o644)
        .unwrap();
    let at_work = FileLock::try_acquire(&root.path(running("app"))).unwrap();
    for method in ["check", "install"] {
        assert_eq!(
            page.call(method, json!({ "name": "app" })).await,
            json!({ "error": "busy" }),
            "{method}"
        );
    }
    drop(at_work);
    assert_eq!(page.started(), Vec::<String>::new());

    let broken = Page::on(FakeRunner::new().fail_start(io::ErrorKind::NotFound)).await;
    for method in ["check", "install"] {
        assert_eq!(
            broken.call(method, json!({ "name": "app" })).await,
            json!({ "error": "start" }),
            "{method}"
        );
    }
}

/// The tool by hand: its exit status and what it says.
async fn by_hand(router: &Router, args: &[&str]) -> (u8, String) {
    let args: Vec<std::ffi::OsString> = args.iter().map(Into::into).collect();
    let mut err = Vec::new();
    let code = tool(&router.env, &args, &mut err).await;
    (code, String::from_utf8(err).unwrap())
}

#[tokio::test]
async fn the_tools_arguments() {
    let router = Router::new().having("1.0-r1");
    let usage = "usage: pkg-update <name> check | install [VERSION]\n";
    for args in [
        &["app"][..],
        &["app", "remove"],
        &["app", "install", "latest"],
    ] {
        assert_eq!(by_hand(&router, args).await, (2, usage.into()), "{args:?}");
    }
    assert_eq!(
        by_hand(&router, &["nginx", "check"]).await,
        (2, "pkg-update: no updates for 'nginx'\n".into())
    );
    assert_eq!(
        by_hand(&router, &["app", "check"]).await,
        (0, String::new())
    );
    assert_eq!(router.field("latest"), "1.1-r1");
}

/// The real router's, which has no such package here.
#[test]
fn on_a_router_without_the_package() {
    assert_eq!(
        updater::main(&["mf-no-such-package".into(), "check".into()]),
        2
    );
}

#[tokio::test]
async fn a_feed_that_cant_be_used_is_an_error_of_the_feeds() {
    let list = "/etc/apk/repositories.d/milkflint.list";
    for text in [
        "",
        "https://downloads.openwrt.org/packages.adb\n",
        "@milkflintx https://feed.example/packages.adb\n",
        "@milkflint\n",
        "@milkflint   \n",
        "@milkflint /tmp/packages.adb\n",
    ] {
        let router = Router::new().having("1.0-r1");
        router
            .env
            .root
            .write_atomic(list, text.as_bytes(), 0o644)
            .unwrap();
        assert_eq!(router.install("").await, 0);
        assert_eq!(router.field("error"), "feed", "{text:?}");
        assert_eq!(router.done(), Vec::<String>::new(), "{text:?}");
    }
}

/// "No tested update yet" would be wrong: which there are isn't known.
#[tokio::test]
async fn tested_versions_that_cant_be_read_are_an_error_of_the_feeds() {
    let router = Router::new().having("1.0-r1");
    assert_eq!(run(&router.env, "app", "check", "").await, 0);
    for tested in [
        Tested::Refused(8, "HTTP error 503\n"),
        Tested::Refused(4, "Failed to send request: Operation not permitted\n"),
        Tested::Has("{\"app\":{\"1.0-r1\":["),
        Tested::Has("<!doctype html>"),
        Tested::Has("[]"),
    ] {
        lock(&router.env.runner.world).tested = Some(tested);
        for action in ["check", "install"] {
            assert_eq!(run(&router.env, "app", action, "").await, 0);
            let status = router.status();
            assert_eq!(
                (&status["ok"], &status["error"]),
                (&json!(false), &json!("feed")),
                "{action} {tested:?}"
            );
            assert_eq!(status["latest"], "1.1-r1", "as last known: {tested:?}");
        }
    }
    assert_eq!(router.done(), Vec::<String>::new());
    // a feed that has none, or none for this package, offers nothing
    for tested in [
        Tested::Refused(8, "HTTP error 404\n"),
        Tested::Has("{\"other\":{}}"),
    ] {
        lock(&router.env.runner.world).tested = Some(tested);
        assert_eq!(run(&router.env, "app", "check", "").await, 0);
        let status = router.status();
        assert_eq!(
            (&status["ok"], &status["versions"], &status["latest"]),
            (&json!(true), &json!([]), &Value::Null),
            "{tested:?}"
        );
    }
}
