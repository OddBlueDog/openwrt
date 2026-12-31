//! What the feature does and says when something else says no: a program that
//! fails or can't be started, a file that's gone or can't be written.

use std::io::ErrorKind;

use milkflint_sys::Output;
use milkflint_ubus::testing::Served;
use serde_json::{Value, json};

use super::pretend::Happening;
use super::*;
use crate::testing::NoWrites;

/// What a test does to its router.
type Change = fn(&Pretend);

fn problem(status: &Status) -> Code {
    status.problem.as_ref().unwrap().code
}

#[tokio::test]
async fn every_method_answers_on_the_bus() {
    let (_dir, router) = Pretend::new();
    let served = Served::new(objects_with(router.host(), Duration::ZERO))
        .await
        .unwrap();
    let no = |code: &str| json!({ "started": false, "error": code });
    for (method, args, reply) in [
        ("changes", json!({}), json!({ "packages": [] })),
        (
            "files",
            json!({}),
            json!({
                "known": false,
                "problem": { "code": "files", "detail": "no /overlay/upper" },
                "files": [],
                "more": 0,
                "room": { "now": 0, "start": 0, "storage": 0 },
            }),
        ),
        ("check", json!({ "name": "x.bin" }), no("no_image")),
        ("fetch", json!({ "version": "1.0.0" }), no("no_release")),
        ("download", json!({ "names": ["app"] }), no("no_image")),
        ("cancel", json!({}), json!({ "done": true })),
        (
            "start",
            json!({
                "keep": true,
                "files": [{ "path": "/bin/x", "kind": "file" }],
                "image": "0a",
                "names": ["app"],
            }),
            no("no_image"),
        ),
        ("discard", json!({}), json!({ "done": true })),
        ("restore_packages", json!({ "names": ["x"] }), no("missing")),
        (
            "forget",
            json!({ "names": ["app"] }),
            json!({ "done": false }),
        ),
        (
            "remember",
            json!({ "names": ["app"] }),
            json!({ "done": true }),
        ),
        ("dismiss", json!({}), json!({ "done": false })),
    ] {
        let said = served.call("milkflint.upgrade", method, args).await;
        assert_eq!(said, Ok(reply), "{method}");
    }
    let ask = |method| served.call("milkflint.upgrade", method, json!({}));
    let status: Value = ask("status").await.unwrap();
    assert_eq!(status["stage"], "empty");
    assert_eq!(status["now"]["version"], "1.0.0b9");
    assert_eq!(ask("releases").await.unwrap()["problem"]["code"], "offline");
    let packages = ask("package_status").await.unwrap();
    assert_eq!(packages["added"][0]["name"], "app");
    // and those are all there are
    let real = objects();
    let names: BTreeSet<&str> = real.iter().flat_map(Object::method_names).collect();
    assert_eq!(names.len(), 15, "{names:?}");
}

#[tokio::test]
async fn an_upload_that_goes_before_its_looked_at_says_so() {
    let (_dir, router) = Pretend::new();
    let up = feature(&router);
    router.upload();
    assert_eq!(up.check(uploaded()), Started::YES);
    fs::remove_file(router.root().path(UPLOAD)).unwrap();
    let status = settled(&up).await;
    assert_eq!(
        (status.stage, problem(&status)),
        (Stage::Empty, Code::NoImage)
    );

    // and nowhere to put it: a file where /tmp should be
    router.upload();
    assert_eq!(up.check(uploaded()), Started::YES);
    fs::remove_dir_all(router.root().path("/tmp")).unwrap();
    fs::write(router.root().path("/tmp"), "").unwrap();
    let status = settled(&up).await;
    assert_eq!(
        (status.stage, problem(&status)),
        (Stage::Empty, Code::Memory)
    );
}

#[tokio::test]
async fn whatever_is_in_the_folders_place_goes() {
    let (_dir, router) = Pretend::new();
    let up = feature(&router);
    // a link somebody made there first would lead the image elsewhere
    router.upload();
    put(router.root(), "/etc/keep/this", "x").unwrap();
    std::os::unix::fs::symlink(router.root().path("/etc/keep"), router.root().path(WORK)).unwrap();
    assert_eq!(up.check(uploaded()), Started::YES);
    assert_eq!(settled(&up).await.stage, Stage::Ready);
    assert!(
        fs::symlink_metadata(router.root().path(WORK))
            .unwrap()
            .is_dir()
    );
    assert_eq!(router.root().list("/etc/keep"), ["this"]);
}

#[tokio::test]
async fn an_image_that_goes_before_its_looked_at_again_says_so() {
    let (_dir, router, up) = checked().await;
    assert_eq!(up.check(CheckArgs::default()), Started::YES);
    fs::remove_file(router.root().path(IMAGE)).unwrap();
    let status = settled(&up).await;
    assert_eq!(
        (status.stage, problem(&status)),
        (Stage::Empty, Code::NoImage)
    );
    assert!(status.image.is_none());
}

#[tokio::test]
async fn github_out_of_reach_or_tired_of_us() {
    for (end, code) in [
        (Err(ErrorKind::NotFound), Code::Offline),
        (Ok(Output::failed(8, "HTTP error 403\n")), Code::Limit),
        (Ok(Output::failed(8, "HTTP error 429\n")), Code::Limit),
        (Ok(Output::failed(8, "HTTP error 500\n")), Code::Offline),
    ] {
        let (_dir, router) = Pretend::new();
        router.refuse(releases::API, end);
        let said = feature(&router).releases().await;
        assert_eq!((said.newest, said.problem.unwrap().code), (None, code));
    }
}

#[tokio::test]
async fn a_release_that_cant_be_had_leaves_nothing() {
    let real = image();
    let refused: [(Change, Code); 4] = [
        // its sum, its signature's check, no usign at all
        (
            |r| r.refuse(".sha256", Ok(Output::failed(4, "Connection failed\n"))),
            Code::Offline,
        ),
        (
            |r| r.refuse(".sha256", Err(ErrorKind::OutOfMemory)),
            Code::Offline,
        ),
        (
            |r| r.refuse("/usr/bin/usign", Err(ErrorKind::NotFound)),
            Code::Signature,
        ),
        // nowhere to write the sum down
        (
            |r| {
                r.meanwhile(".sha256", |root| {
                    fs::remove_dir_all(root.path(WORK)).unwrap_or(());
                });
            },
            Code::Memory,
        ),
    ];
    for (change, code) in refused {
        let (_dir, router) = Pretend::new();
        published(&router, &real, &real, None);
        let up = feature(&router);
        let _ = up.releases().await;
        change(&router);
        assert_eq!(up.fetch(&wanted()), Started::YES);
        let status = settled(&up).await;
        assert_eq!((status.stage, problem(&status)), (Stage::Empty, code));
        assert!(status.transfer.is_none() && !router.root().exists(PART));
    }
}

#[tokio::test]
async fn a_release_on_its_way_shows_how_far_and_can_be_stopped() {
    let (_dir, router) = Pretend::new();
    let real = image();
    published(&router, &real, &real, None);
    let up = feature(&router);
    let _ = up.releases().await;
    router.hold_up("/bin/uclient-fetch", true);
    assert_eq!(up.fetch(&wanted()), Started::YES);
    tokio::task::yield_now().await;
    put(router.root(), PART, "ten bytes!").unwrap();
    let transfer = up.status().transfer.unwrap();
    let total = u64::try_from(real.len()).unwrap();
    assert_eq!((transfer.received, transfer.total), (10, total));
    // one thing at a time
    assert_eq!(up.fetch(&wanted()), Started::no(Code::Busy));
    assert_eq!(up.check(uploaded()), Started::no(Code::Busy));
    assert_eq!(up.cancel().await, Done { done: true });
    let status = up.status();
    assert_eq!((status.stage, status.transfer), (Stage::Empty, None));
    assert!(!router.root().exists(WORK));
}

#[tokio::test]
async fn nothing_starts_while_the_packages_page_installs() {
    let (_dir, router, up) = checked().await;
    lock(&up.restore).busy = true;
    router.upload();
    assert_eq!(up.check(uploaded()), Started::no(Code::Busy));
    assert_eq!(up.fetch(&wanted()), Started::no(Code::Busy));
    assert_eq!(up.download(&names(&["app"])), Started::no(Code::Busy));
    assert_eq!(up.start(take(false)).await, Started::no(Code::Busy));
    assert_eq!(up.forget(&names(&["app"])), Done { done: false });
}

#[tokio::test]
async fn feeds_that_went_away_before_the_download() {
    let (_dir, router, up) = checked().await;
    // `pack` cleared the changed indexes away, and they can't be had again
    fs::remove_dir_all(router.root().path(carry::CARRY)).unwrap();
    router.refuse(" update", Err(ErrorKind::OutOfMemory));
    assert_eq!(up.download(&names(&["app"])), Started::YES);
    let status = settled(&up).await;
    assert_eq!(status.stage, Stage::Ready);
    let app = &status.transfer.unwrap().packages[0];
    assert_eq!(app.state, Load::Failed);
    assert!(app.detail.as_ref().unwrap().contains("Not continuing"));
}

#[tokio::test]
async fn an_upgrade_goes_on_without_the_list_but_not_without_the_packages() {
    // only a list of what couldn't come: not worth stopping for
    let (_dir, router, up) = checked().await;
    router.refuse("/bin/mount --bind", Err(ErrorKind::OutOfMemory));
    assert_eq!(up.start(take(false)).await, Started::YES);
    begun(&router, 1).await;
    assert!(
        router
            .seen("/sbin/sysupgrade")
            .iter()
            .all(|c| !c.contains("+packages"))
    );

    // the packages the user chose are
    for end in [Err(ErrorKind::OutOfMemory), Ok(Output::failed(1, "busy\n"))] {
        let (_dir, router, up) = downloaded(&["app"]).await;
        router.refuse("/bin/mount --bind", end);
        assert_eq!(up.start(take(true)).await, Started::no(Code::Packages));
        let status = settled(&up).await;
        assert_eq!(
            (status.stage, problem(&status)),
            (Stage::Downloaded, Code::Packages)
        );
        assert_eq!(installs(&router), 0);
    }
}

#[tokio::test]
async fn a_sysupgrade_that_cant_be_started_says_why() {
    let (_dir, router, up) = checked().await;
    router.refuse("/sbin/sysupgrade /tmp", Err(ErrorKind::NotFound));
    assert_eq!(up.start(take(false)).await, Started::YES);
    let status = settled(&up).await;
    assert_eq!(
        (status.stage, problem(&status)),
        (Stage::Ready, Code::Flash)
    );
    assert!(status.problem.unwrap().detail.is_some());
}

#[tokio::test]
async fn a_mount_that_wont_go_is_only_a_warning() {
    let (_dir, router) = Pretend::new();
    router.refuse("/bin/umount", Ok(Output::failed(1, "busy\n")));
    router.upload();
    let up = feature(&router);
    assert_eq!(up.check(uploaded()), Started::YES);
    let status = settled(&up).await;
    assert_eq!(status.stage, Stage::Ready);
    assert!(status.image.unwrap().firmware.is_some());
    // nor do the mounts an earlier look, or an earlier upgrade, left
    let left = format!(
        "x {} x ro 0 0\nx {} x ro 0 0\n",
        image::MOUNT,
        carry::CARRIED
    );
    put(router.root(), "/proc/mounts", &left).unwrap();
    let tried = router.seen("/bin/umount").len();
    assert_eq!(up.check(CheckArgs::default()), Started::YES);
    assert_eq!(settled(&up).await.stage, Stage::Ready);
    let again = router.seen("/bin/umount");
    assert!(again[tried..].iter().any(|c| c.ends_with(carry::CARRIED)));
}

#[tokio::test]
async fn an_image_that_wont_open_can_still_be_installed() {
    let refused: [(Change, &str); 3] = [
        (
            |r| r.refuse("squashfs", Ok(Output::failed(255, "bad"))),
            "no mount",
        ),
        (
            |r| r.refuse("squashfs", Err(ErrorKind::NotFound)),
            "no program",
        ),
        (
            |r| {
                r.meanwhile("squashfs", |root| {
                    fs::remove_dir_all(root.path(image::MOUNT)).unwrap();
                    fs::create_dir_all(root.path(image::MOUNT)).unwrap();
                });
            },
            "nothing in it",
        ),
    ];
    for (change, why) in refused {
        let (_dir, router) = Pretend::new();
        change(&router);
        router.upload();
        let up = feature(&router);
        assert_eq!(up.check(uploaded()), Started::YES);
        let status = settled(&up).await;
        let image = status.image.unwrap();
        assert_eq!((image.valid, image.firmware), (true, None), "{why}");
        assert!(!image.carries, "{why}");
        assert_eq!(up.changes(), Changes::default(), "{why}");
        assert_eq!(up.start(take(false)).await, Started::YES, "{why}");
    }
}

/// How the command that writes a disk image's root out ends.
const WRITTEN: &str = "> /tmp/milkflint-upgrade/root.sqfs";

/// A disk image, as the test VM's: its first sectors, its root's
/// superblock, and the root itself come from three commands.
fn disk(router: &Pretend, start: u64, length: u64, written: Happening) {
    let mut disk = vec![0_u8; 34 * 512];
    disk[512..520].copy_from_slice(b"EFI PART");
    disk[1184..1192].copy_from_slice(&start.to_le_bytes());
    let mut superblock = vec![0_u8; 96];
    superblock[..4].copy_from_slice(b"hsqs");
    superblock[40..48].copy_from_slice(&length.to_le_bytes());
    router.upload_file(b"\x1f\x8b\x08 a compressed disk");
    router.refuse("head -c 17408", Ok(Output::ok(disk)));
    router.refuse("head -c 96", Ok(Output::ok(superblock)));
    router.refuse(WRITTEN, Ok(Output::ok("")));
    router.meanwhile(WRITTEN, written);
}

#[tokio::test]
async fn a_disk_images_root_is_written_out_and_mounted() {
    let look = async |start: u64, length: u64, written: Happening, change: Change| {
        let (_dir, router) = Pretend::new();
        disk(&router, start, length, written);
        change(&router);
        let up = feature(&router);
        assert_eq!(up.check(uploaded()), Started::YES);
        let firmware = settled(&up).await.image.unwrap().firmware;
        assert!(!router.root().exists("/tmp/milkflint-upgrade/root.sqfs"));
        (firmware.and_then(|f| f.version), router.seen("/bin/mount"))
    };
    let write: Happening = |root| {
        fs::write(root.path("/tmp/milkflint-upgrade/root.sqfs"), [0; 8192]).unwrap();
    };
    let (version, mounts) = look(33_280, 5000, write, |_| ()).await;
    assert_eq!(version.as_deref(), Some("1.0.0b10"));
    assert_eq!(
        mounts,
        [
            "/bin/mount -t squashfs -o ro,nosuid,nodev,noexec,loop,offset=0 /tmp/milkflint-upgrade/root.sqfs /tmp/milkflint-upgrade/new"
        ]
    );
    // no such partition, no squashfs there, no room for it, cut off
    let nothing = (None, Vec::new());
    assert_eq!(look(0, 5000, write, |_| ()).await, nothing);
    assert_eq!(look(33_280, 0, write, |_| ()).await, nothing);
    let little: Change = |r| {
        put(r.root(), "/proc/meminfo", "MemAvailable: 1000 kB\n").unwrap();
    };
    assert_eq!(look(33_280, 5000, write, little).await, nothing);
    let cut: Happening = |root| {
        fs::write(root.path("/tmp/milkflint-upgrade/root.sqfs"), [0; 100]).unwrap();
    };
    assert_eq!(look(33_280, 5000, cut, |_| ()).await, nothing);
}

#[tokio::test]
async fn feeds_that_say_nothing_useful() {
    // apk can't be asked, never answers, or fails for a reason of its own
    for (text, end, code, reason) in [
        (
            " update",
            Err(ErrorKind::NotFound),
            Some(Code::Feed),
            Reason::Feed,
        ),
        (
            " update",
            Ok(Output::failed(1, "")),
            Some(Code::Feed),
            Reason::Feed,
        ),
        (" query", Err(ErrorKind::NotFound), None, Reason::Apk),
        (
            " query",
            Ok(Output::failed(99, "bad database")),
            None,
            Reason::Apk,
        ),
    ] {
        let (_dir, router) = Pretend::new();
        router.refuse(text, end);
        router.upload();
        let up = feature(&router);
        assert_eq!(up.check(uploaded()), Started::YES);
        let status = settled(&up).await;
        assert_eq!(status.problem.map(|p| p.code), code, "{text}");
        let plan = status.plan.unwrap();
        let app = plan.packages.iter().find(|p| p.name == "app").unwrap();
        assert_eq!(
            (app.state, app.reason),
            (Fate::Unknown, Some(reason)),
            "{text}"
        );
    }
    // a firmware with no feed but its own disk's
    let (_dir, router) = Pretend::new();
    router.meanwhile("squashfs", |root| {
        let list = format!("{}/etc/apk/repositories.d/distfeeds.list", image::MOUNT);
        fs::write(root.path(list), "# none\n/www/local/packages.adb\n").unwrap();
    });
    router.upload();
    let up = feature(&router);
    assert_eq!(up.check(uploaded()), Started::YES);
    assert_eq!(problem(&settled(&up).await), Code::Feed);
    assert!(router.seen("/usr/bin/apk").is_empty());
}

#[tokio::test]
async fn packages_apk_cant_be_asked_about_count_as_clashing() {
    let (_dir, router, up) = checked().await;
    router.refuse("--simulate", Err(ErrorKind::OutOfMemory));
    assert_eq!(up.download(&names(&["app"])), Started::YES);
    let status = settled(&up).await;
    assert_eq!(status.stage, Stage::Ready);
    let app = &status.transfer.unwrap().packages[0];
    assert_eq!(
        (app.state, app.reason),
        (Load::Failed, Some(Reason::Conflict))
    );
    assert!(app.detail.is_some());
}

#[tokio::test]
async fn one_package_at_the_first_start() {
    let (_dir, router) = Pretend::new();
    let root = router.root();
    let host = router.host();
    let install = async |name| install::install_one(&host, name, false).await;
    // here already: apk isn't asked
    assert_eq!(install("app").await, Ok(None));
    assert!(router.seen("").is_empty());
    // the user asked for another version of it, or for it never to be there
    for entry in ["later=1", "!later"] {
        put(root, "/etc/apk/world", &format!("base\n{entry}\n")).unwrap();
        assert_eq!(install("later").await, Err(Reason::Conflict));
    }
    assert!(router.seen("").is_empty());
    // no world at all says nothing about what was asked for
    fs::remove_file(root.path("/etc/apk/world")).unwrap();
    assert_eq!(install("later").await, Err(Reason::Apk));
    // apk can't be started, not even to take the request back, if there is one
    router.refuse("/usr/bin/apk", Err(ErrorKind::NotFound));
    router.feed_gets("later", &[]);
    for (asked, taken_back) in [("base\n", 0), ("base\nlater\n", 1)] {
        put(root, "/etc/apk/world", asked).unwrap();
        assert_eq!(install("later").await, Err(Reason::Download));
        assert_eq!(router.seen("/usr/bin/apk del later").len(), taken_back);
    }
}

#[tokio::test]
async fn a_request_that_cant_be_taken_back_is_only_a_warning() {
    let (_dir, router) = upgraded(&["app"]).await;
    router.feed_loses("app");
    router.refuse(" del ", Ok(Output::failed(1, "")));
    put(router.root(), "/etc/apk/world", "base\nkernel\napp\n").unwrap();
    assert_eq!(install::start_on(&router.host()).await, 0);
    let app = &last(&router).packages[0];
    assert_eq!(app.state, Outcome::Failed);
    assert!(!waiting(&router));
}

fn waiting(router: &Pretend) -> bool {
    install::waiting(router.root())
}

#[tokio::test]
async fn the_first_starts_program_says_how_it_ended() {
    let (_dir, router) = upgraded(&["app"]).await;
    assert_eq!(install::start_on(&router.host()).await, 0);
    assert_eq!(
        outcomes(&last(&router)),
        [("app", Outcome::Installed, None)]
    );
    // a second start has nothing to do
    assert_eq!(install::start_on(&router.host()).await, 0);
    // nowhere for its lock
    let (_dir, router) = upgraded(&["app"]).await;
    fs::remove_dir_all(router.root().path("/var/run")).unwrap_or(());
    put(router.root(), "/var/run", "").unwrap();
    assert_eq!(install::start_on(&router.host()).await, 1);
    assert!(waiting(&router), "the next start tries again");
}

/// Harmless in a container, which has nothing of an upgrade's.
#[tokio::test]
async fn a_router_that_wasnt_upgraded_has_nothing_to_install() {
    if std::env::var_os("MILKFLINT_LINUX").is_some() {
        assert_eq!(install::start().await, 0);
    }
}

#[tokio::test]
async fn a_service_that_cant_be_held_back_keeps_its_script() {
    let (_dir, router) = Pretend::new();
    let root = router.root();
    fs::remove_file(root.path("/etc/init.d/off")).unwrap();
    put(root, "/lib/apk/db/installed", "P:base\nV:1\n").unwrap();
    put(root, "/etc/init.d/off", "START=80\n# edited\n").unwrap();
    // something else has the name its script would be put aside under
    put(root, "/etc/init.d/off.milkflint-aside/x", "").unwrap();
    install::hold(root, &names(&["off"]));
    release(root);
    assert_eq!(
        root.read_or_empty("/etc/init.d/off"),
        "START=80\n# edited\n"
    );
    // nor can what the package brought take the stand-in's place: that stays
    fs::remove_file(root.path("/etc/init.d/off")).unwrap();
    fs::remove_dir_all(root.path("/etc/init.d/off.milkflint-aside")).unwrap();
    install::hold(root, &names(&["off"]));
    put(root, "/etc/init.d/off.apk-new/x", "").unwrap();
    release(root);
    assert!(install::held(&root.path("/etc/init.d/off")));
}

#[tokio::test]
async fn the_first_starts_script_that_wont_be_turned_on_stops_nothing() {
    let (_dir, router) = Pretend::new();
    fs::remove_file(router.root().path("/etc/rc.d/S99milkflint-upgrade")).unwrap();
    router.refuse("/etc/init.d/milkflint-upgrade", Ok(Output::failed(1, "")));
    install::turn_on(&router.host()).await;
    assert_eq!(
        router.seen("/etc/init.d"),
        ["/etc/init.d/milkflint-upgrade enable"]
    );
}

#[tokio::test]
async fn a_database_that_cant_be_read_is_said_not_guessed() {
    let (_dir, router) = Pretend::new();
    put(router.root(), "/lib/apk/db/installed", "").unwrap();
    let up = feature(&router);
    let status = up.package_status();
    assert_eq!(status.error, Some(Code::Database));
    assert!(!status.known && status.added.is_empty() && status.missing.is_empty());
    assert_eq!(
        up.restore_packages(&names(&["app"])),
        Started::no(Code::Database)
    );
    assert!(restore::still_off(router.root()).is_empty());
}

#[tokio::test]
async fn an_odd_byte_in_the_database_hides_no_package() {
    let (_dir, router) = Pretend::new();
    let path = router.root().path("/lib/apk/db/installed");
    let mut database = b"P:odd\nV:1\nT:caf\xe9\n\n".to_vec();
    database.extend(fs::read(&path).unwrap());
    fs::write(path, database).unwrap();
    let status = feature(&router).package_status();
    assert!(status.known, "{status:?}");
    assert_eq!(status.added.len(), 6);
}

/// A router whose last upgrade left `app` out.
async fn without_app() -> (tempfile::TempDir, Pretend, Up) {
    let (dir, router) = upgraded(&["app"]).await;
    fs::write(cache_file(router.root(), "app-2").unwrap(), "not it").unwrap();
    install::run(&router.host()).await.unwrap();
    let up = feature(&router);
    (dir, router, up)
}

#[tokio::test]
async fn the_packages_page_says_why_it_failed_again() {
    let (_dir, router, up) = without_app().await;
    router.feed_loses("app");
    router.update_says("WARNING: https://feeds.example/base/packages.adb: network error\n");
    assert_eq!(up.restore_packages(&names(&["app", "gone"])), Started::YES);
    restored(&up).await;
    let progress = up.package_status().progress;
    assert_eq!(progress.error, Some(Code::Feed));
    assert_eq!(progress.failed, names(&["app", "gone"]));
    // and the record has the newest reason, for either kind; the others keep
    // theirs
    let app = ("app", Outcome::Failed, Some(Reason::NotInFeeds));
    let driver = ("kmod-usb-old", Some(Reason::Kernel));
    let record = last(&router);
    assert_eq!(outcomes(&record), [app]);
    let gone = ("gone", Some(Reason::NotInFeeds));
    assert_eq!(later(&record), [gone, driver]);
    // one that comes after all is off the list, alone
    router.feed_gets("gone", &[]);
    assert_eq!(up.restore_packages(&names(&["gone"])), Started::YES);
    restored(&up).await;
    let record = last(&router);
    assert_eq!(outcomes(&record), [app]);
    assert_eq!(later(&record), [driver]);
    assert_eq!(up.package_status().progress.failed, names(&["app"]));
}

fn later(record: &Record) -> Vec<(&str, Option<Reason>)> {
    let rows = record.later.iter();
    rows.map(|l| (l.name.as_str(), l.reason)).collect()
}

#[tokio::test]
async fn forgetting_a_failed_package_leaves_the_others() {
    let (_dir, router) = upgraded(&["app", "tagged"]).await;
    for file in ["app-2", "tagged-"] {
        fs::write(cache_file(router.root(), file).unwrap(), "not it").unwrap();
    }
    install::run(&router.host()).await.unwrap();
    let up = feature(&router);
    assert_eq!(up.forget(&names(&["app"])), Done { done: true });
    let damaged = ("tagged", Outcome::Failed, Some(Reason::Damaged));
    assert_eq!(outcomes(&last(&router)), [damaged]);
}

#[tokio::test]
async fn nothing_is_forgotten_while_a_parcel_waits() {
    // the first start hasn't got to it, and the next image is there already
    let (_dir, router) = upgraded(&["app"]).await;
    let (up, _) = next_upgrade(&router).await;
    assert_eq!(up.forget(&names(&["gone"])), Done { done: false });
    install::run(&router.host()).await.unwrap();
    assert_eq!(up.forget(&names(&["gone"])), Done { done: true });
}

#[tokio::test]
async fn a_record_that_cant_be_written_changes_nothing() {
    let (_dir, router, up) = without_app().await;
    let before = last(&router);
    let full = NoWrites::to(router.root(), RECORD);
    assert_eq!(up.forget(&names(&["app"])), Done { done: false });
    assert_eq!(up.dismiss(), Done { done: false });
    // a package that installs is installed all the same
    assert_eq!(up.restore_packages(&names(&["app"])), Started::YES);
    restored(&up).await;
    assert_eq!(lock(&up.restore).error, None);
    assert!(router.installed().contains(&"app".to_owned()));
    assert_eq!(last(&router), before);
    drop(full);
    assert_eq!(up.dismiss(), Done { done: true });
}

#[tokio::test]
async fn nothing_is_forgotten_before_the_first_start_is_over() {
    let (_dir, router, up) = without_app().await;
    let mut record = last(&router);
    record.finished = false;
    install::save(router.root(), &record).unwrap();
    assert_eq!(up.forget(&names(&["app"])), Done { done: false });
    assert_eq!(up.dismiss(), Done { done: false });
    assert_eq!(last(&router), record);
}

#[tokio::test]
async fn no_folder_for_the_lock_no_install() {
    let (_dir, router, up) = without_app().await;
    fs::remove_dir_all(router.root().path("/var/run")).unwrap_or(());
    put(router.root(), "/var/run", "").unwrap();
    assert_eq!(up.restore_packages(&names(&["app"])), Started::YES);
    restored(&up).await;
    assert_eq!(lock(&up.restore).error, Some(Code::Lock));
    assert!(!router.installed().contains(&"app".to_owned()));
}
