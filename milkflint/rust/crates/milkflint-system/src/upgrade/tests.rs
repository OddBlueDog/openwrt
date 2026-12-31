mod files;
#[allow(
    clippy::too_many_lines,
    clippy::single_match_else,
    reason = "a small apk of its own"
)]
pub(super) mod pretend;
mod refusals;

use std::fs;
use std::os::unix::fs::PermissionsExt as _;

use super::added::fixtures::put;
use super::install::{RECORD, release};
use super::wire::{Later, Outcome, Plan, Record};
use super::*;
use pretend::{Pretend, VALID, cache_file, image};

type Up = Arc<Upgrade<Pretend>>;

fn feature(router: &Pretend) -> Up {
    Upgrade::new(router.host(), Duration::ZERO)
}

/// Waits until the feature rests.
async fn settled(up: &Up) -> Status {
    for _ in 0..2000 {
        if !lock(&up.state).busy() {
            return up.status();
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("still {:?}", up.status().stage);
}

/// How often sysupgrade was given an image to install.
fn installs(router: &Pretend) -> usize {
    let seen = router.seen("/sbin/sysupgrade");
    let installs = |l: &&String| l.contains(IMAGE) && !l.contains("--test");
    seen.iter().filter(installs).count()
}

/// Waits until sysupgrade has been given an image for the `nth` time.
async fn begun(router: &Pretend, nth: usize) {
    for _ in 0..2000 {
        if installs(router) >= nth {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("sysupgrade wasn't asked");
}

/// An uploaded file, to look at.
fn uploaded() -> CheckArgs {
    CheckArgs {
        name: Some("new\n.bin".to_owned()),
    }
}

/// Waits until the Packages page's reinstall is over.
async fn restored(up: &Up) {
    for _ in 0..200 {
        if !lock(&up.restore).busy {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("still at it");
}

fn names(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|n| (*n).to_owned()).collect()
}

fn take(packages: bool) -> StartArgs {
    StartArgs {
        packages: Some(packages),
        ..StartArgs::default()
    }
}

/// A router with an uploaded image that has been looked at.
async fn checked() -> (tempfile::TempDir, Pretend, Up) {
    let (dir, router) = Pretend::new();
    router.upload();
    let up = feature(&router);
    assert_eq!(up.check(uploaded()), Started::YES);
    let _ = settled(&up).await;
    (dir, router, up)
}

async fn downloaded(chosen: &[&str]) -> (tempfile::TempDir, Pretend, Up) {
    let (dir, router, up) = checked().await;
    assert_eq!(up.download(&names(chosen)), Started::YES);
    let status = settled(&up).await;
    assert_eq!(status.stage, Stage::Downloaded, "{status:?}");
    (dir, router, up)
}

/// Starts the upgrade and lets sysupgrade get its command.
async fn upgraded(chosen: &[&str]) -> (tempfile::TempDir, Pretend) {
    let (dir, router, up) = downloaded(chosen).await;
    assert_eq!(up.start(take(true)).await, Started::YES);
    begun(&router, 1).await;
    assert_eq!(
        router.seen("/sbin/sysupgrade /tmp"),
        ["/sbin/sysupgrade /tmp/milkflint-upgrade/firmware.bin +packages"]
    );
    router.flashed();
    (dir, router)
}

fn last(router: &Pretend) -> Record {
    install::record(router.root()).unwrap()
}

fn outcomes(record: &Record) -> Vec<(&str, Outcome, Option<Reason>)> {
    record
        .packages
        .iter()
        .map(|p| (p.name.as_str(), p.state, p.reason))
        .collect()
}

fn world(router: &Pretend) -> String {
    router.root().read_or_empty("/etc/apk/world")
}

#[tokio::test]
async fn the_report_says_where_each_package_stands() {
    let (_dir, _router, up) = checked().await;
    let status = up.status();
    let image = status.image.unwrap();
    assert_eq!((image.name.as_str(), image.valid), ("new.bin", true));
    assert_eq!(image.direction, wire::Direction::Newer);
    assert!(image.carries && !image.published);
    let firmware = image.firmware.unwrap();
    assert_eq!(firmware.version.as_deref(), Some("1.0.0b10"));
    assert_eq!(firmware.kernel.as_deref(), Some("6.12.122"));
    assert_eq!(status.now.kernel.as_deref(), Some("6.12.121"));

    let plan = status.plan.unwrap();
    let rows: Vec<_> = plan
        .packages
        .iter()
        .map(|p| (p.name.as_str(), p.next.as_deref(), p.state, p.reason))
        .collect();
    assert_eq!(
        rows,
        [
            ("app", Some("2"), Fate::Ready, None),
            ("gone", None, Fate::Unavailable, Some(Reason::NotInFeeds)),
            (
                "kmod-usb-old",
                None,
                Fate::Unavailable,
                Some(Reason::Kernel)
            ),
            ("nowincluded", Some("3"), Fate::Included, None),
            ("stopped", Some("2"), Fate::Ready, None),
            ("tagged", Some("9"), Fate::Ready, None),
        ]
    );
    let row = |name| plan.packages.iter().find(|p| p.name == name).unwrap();
    assert_eq!(row("tagged").ask, Some(wire::Ask::Feed));
    assert!(row("stopped").service_off && !row("app").service_off);
    // both need applib: it's one file, and what the image has is none
    assert_eq!(plan.files.len(), 4);
    let need = |name| -> BTreeSet<&str> {
        row(name)
            .needs
            .iter()
            .map(|i| plan.files[*i].name.as_str())
            .collect()
    };
    assert_eq!(need("app"), BTreeSet::from(["app", "applib"]));
    assert_eq!(need("stopped"), BTreeSet::from(["applib", "stopped"]));
    // the local feed won't be there after the upgrade
    let feeds = up
        .root
        .read_or_empty("/tmp/milkflint-upgrade/root/etc/apk/repositories.d/distfeeds.list");
    assert!(!feeds.contains("/www/local"), "{feeds}");

    let changes = up.changes();
    let changed: Vec<&str> = changes.packages.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(changed, ["base", "kernel", "nowincluded"]);
}

#[tokio::test]
async fn packages_go_along_and_install_with_no_network() {
    let (_dir, router) = upgraded(&["app", "stopped"]).await;
    // the user's own settings came with the upgrade; nothing else did
    install::run(&router.host()).await.unwrap();
    let record = last(&router);
    assert_eq!(
        outcomes(&record),
        [
            ("app", Outcome::Installed, None),
            ("stopped", Outcome::Installed, None)
        ]
    );
    assert!(record.finished);
    assert_eq!(record.from.as_deref(), Some("1.0.0b9"));
    let later: Vec<_> = record
        .later
        .iter()
        .map(|l| (l.name.as_str(), l.reason))
        .collect();
    assert_eq!(
        later,
        [
            ("gone", Some(Reason::NotInFeeds)),
            ("kmod-usb-old", Some(Reason::Kernel))
        ]
    );
    for add in router
        .seen("/usr/bin/apk")
        .iter()
        .filter(|c| c.contains(" add ") && !c.contains(SIMULATED))
    {
        assert!(add.contains("--no-network"), "{add}");
    }
    assert!(
        router
            .seen("")
            .iter()
            .all(|c| !c.contains("--allow-untrusted")),
        "apk checks what it installs"
    );
    // the service that was off is, with its own script in place
    assert!(!router.root().exists("/started/off"));
    assert!(!router.root().exists("/etc/rc.d/S80off"));
    assert!(
        router
            .root()
            .read_or_empty("/etc/init.d/off")
            .contains("# new")
    );
    // nothing is left for a later start, backup or upgrade
    assert!(router.root().list(carry::CARRIED).is_empty());
    let before = router.seen("").len();
    install::run(&router.host()).await.unwrap();
    assert_eq!(router.seen("").len(), before);
    // and it's shown until it has been seen
    let up = feature(&router);
    assert!(up.status().last.unwrap().finished);
    assert!(up.dismiss().done);
    assert!(up.status().last.unwrap().seen);
}

const SIMULATED: &str = "--simulate";

#[tokio::test]
async fn a_failed_download_leaves_everything_as_it_was() {
    let (_dir, router, up) = checked().await;
    let before = (
        world(&router),
        router.installed(),
        router.root().list("/etc"),
    );
    router.break_download("stopped", true);
    assert_eq!(up.download(&names(&["app", "stopped"])), Started::YES);
    let status = settled(&up).await;
    assert_eq!(status.stage, Stage::Ready);
    let transfer = status.transfer.unwrap();
    let loads: Vec<_> = transfer
        .packages
        .iter()
        .map(|p| (p.name.as_str(), p.state, p.reason))
        .collect();
    assert_eq!(
        loads,
        [
            ("app", Load::Done, None),
            ("stopped", Load::Failed, Some(Reason::Download))
        ]
    );
    assert!(
        transfer.packages[1]
            .detail
            .as_ref()
            .unwrap()
            .contains("network error")
    );
    assert_eq!((transfer.received, transfer.total), (1500, 1700));
    assert_eq!(up.start(take(true)).await, Started::no(Code::Packages));
    assert_eq!(
        before,
        (
            world(&router),
            router.installed(),
            router.root().list("/etc")
        )
    );
    assert!(router.seen("/sbin/sysupgrade /tmp").is_empty());

    // again: only what's missing is fetched
    router.break_download("stopped", false);
    let fetches = router.seen("/usr/bin/apk").len();
    assert_eq!(up.download(&names(&["app", "stopped"])), Started::YES);
    assert_eq!(settled(&up).await.stage, Stage::Downloaded);
    let again: Vec<String> = router.seen("/usr/bin/apk")[fetches..]
        .iter()
        .filter(|c| c.contains(" fetch "))
        .cloned()
        .collect();
    assert_eq!(again.len(), 1, "{again:?}");
    assert!(again[0].ends_with(".apk stopped"), "{again:?}");
}

#[tokio::test]
async fn a_download_that_cant_be_checked_says_so() {
    let (_dir, router, up) = checked().await;
    router.vanishes("app-");
    assert_eq!(up.download(&names(&["app"])), Started::YES);
    let status = settled(&up).await;
    assert_eq!(status.stage, Stage::Ready);
    assert_eq!(status.problem.unwrap().code, Code::Packages);
    assert_eq!(up.start(take(true)).await, Started::no(Code::Packages));
}

#[tokio::test]
async fn a_package_that_failed_can_be_left_out() {
    let (_dir, router, up) = checked().await;
    router.break_download("stopped", true);
    assert_eq!(up.download(&names(&["app", "stopped"])), Started::YES);
    let _ = settled(&up).await;
    assert_eq!(up.download(&names(&["app"])), Started::YES);
    assert_eq!(settled(&up).await.stage, Stage::Downloaded);
    assert_eq!(up.start(take(true)).await, Started::YES);
    router.flashed();
    install::run(&router.host()).await.unwrap();
    assert_eq!(
        router.installed(),
        ["app", "applib", "base", "kernel", "nowincluded"]
    );
    // it isn't forgotten: the Packages page has it, with why
    let left = feature(&router).package_status().missing;
    let stopped = left.iter().find(|r| r.name == "stopped").unwrap();
    assert_eq!(stopped.reason, Some(Reason::Download));
}

#[tokio::test]
async fn nothing_else_is_installed_while_the_first_start_is_at_it() {
    let (_dir, router) = upgraded(&["app"]).await;
    let up = feature(&router);
    assert!(!up.package_status().installing);
    // one that's at it: the record isn't finished, and it holds its lock
    let record = Record {
        packages: vec![wire::Carried {
            name: "app".to_owned(),
            state: Outcome::Installing,
            reason: None,
            tries: 1,
        }],
        ..Record::default()
    };
    install::save(router.root(), &record).unwrap();
    put(router.root(), install::RUNNING, "").unwrap();
    let guard = milkflint_core::fs::FileLock::try_acquire(&router.root().path(install::RUNNING));
    let guard = guard.unwrap().unwrap();
    let apk = router.seen("/usr/bin/apk").len();
    let status = up.package_status();
    assert!(status.installing, "{status:?}");
    router.upload();
    assert_eq!(up.check(uploaded()), Started::no(Code::Busy));
    assert_eq!(up.fetch(&wanted()), Started::no(Code::Busy));
    assert_eq!(up.download(&names(&["app"])), Started::no(Code::Busy));
    assert_eq!(
        up.start(StartArgs::default()).await,
        Started::no(Code::Busy)
    );
    assert!(!up.dismiss().done && !up.forget(&names(&["app"])).done);
    assert_eq!(
        up.restore_packages(&names(&["app"])),
        Started::no(Code::Busy)
    );
    assert_eq!(router.seen("/usr/bin/apk").len(), apk);
    drop(guard);
    assert!(!up.package_status().installing);
    // nor while the Packages page installs one
    lock(&up.restore).busy = true;
    assert_eq!(up.check(uploaded()), Started::no(Code::Busy));
    lock(&up.restore).busy = false;
    // a parcel nothing is installing any more doesn't stop the next upgrade,
    // which takes what's in it along
    assert_eq!(up.check(uploaded()), Started::YES);
    let plan = settled(&up).await.plan.unwrap();
    let app = plan.packages.iter().find(|p| p.name == "app").unwrap();
    assert_eq!((app.now.as_deref(), app.state), (None, Fate::Ready));
}

#[tokio::test]
async fn the_file_counts_not_what_apk_said() {
    let (_dir, _router, up) = checked().await;
    // a pretend feed's file that's shorter than its index says
    {
        let mut state = lock(&up.state);
        let plan = state.plan.as_mut().unwrap();
        let file = plan.files.iter_mut().find(|f| f.name == "app").unwrap();
        file.size += 1;
    }
    assert_eq!(up.download(&names(&["app"])), Started::YES);
    let status = settled(&up).await;
    assert_eq!(status.stage, Stage::Ready);
    assert_eq!(status.transfer.unwrap().packages[0].state, Load::Failed);
}

#[tokio::test]
async fn a_file_changed_after_its_download_stops_the_upgrade() {
    for damage in ["changed", "gone", "index"] {
        let (_dir, router, up) = downloaded(&["app"]).await;
        let file = cache_file(
            router.root(),
            if damage == "index" {
                "APKINDEX"
            } else {
                "app-2"
            },
        )
        .unwrap();
        if damage == "gone" {
            fs::remove_file(file).unwrap();
        } else {
            let mut bytes = fs::read(&file).unwrap();
            bytes[0] ^= 1;
            fs::write(file, bytes).unwrap();
        }
        assert_eq!(up.start(take(true)).await, Started::no(Code::Packages));
        let status = up.status();
        assert_eq!(status.problem.unwrap().code, Code::Packages, "{damage}");
        assert_eq!(status.stage, Stage::Downloaded);
        assert!(router.seen("/sbin/sysupgrade /tmp").is_empty());
        assert!(
            !router.root().exists("/proc/mounts")
                || !router
                    .root()
                    .read_or_empty("/proc/mounts")
                    .contains(carry::CARRIED)
        );
    }
}

#[tokio::test]
async fn only_packages_in_the_report_can_be_downloaded() {
    let (_dir, router, up) = checked().await;
    let fetches = router.seen("/usr/bin/apk").len();
    for bad in [
        "gone",
        "nowincluded",
        "base",
        "--root",
        "../app",
        "app;reboot",
        "",
    ] {
        assert_eq!(
            up.download(&names(&["app", bad])),
            Started::no(Code::Missing),
            "{bad}"
        );
    }
    assert_eq!(up.download(&names(&[])), Started::no(Code::Missing));
    assert_eq!(router.seen("/usr/bin/apk").len(), fetches);
}

#[tokio::test]
async fn a_choice_that_doesnt_fit_is_refused_before_it_is_downloaded() {
    for (memory, storage, says) in [
        (1499, 1 << 30, Some(Code::Memory)),
        (1500, 7499, Some(Code::Storage)),
        (1500, 7500, None),
    ] {
        let (_dir, _router, up) = checked().await;
        lock(&up.state).plan.as_mut().unwrap().room = wire::Room { memory, storage };
        assert_eq!(
            up.download(&names(&["app"])),
            says.map_or(Started::YES, Started::no)
        );
    }
}

#[tokio::test]
async fn a_router_short_of_memory_at_the_end_stops_before_the_flash() {
    let (_dir, router, up) = downloaded(&["app"]).await;
    put(
        router.root(),
        "/proc/meminfo",
        "MemTotal: 1000000 kB\nMemAvailable: 9000 kB\n",
    )
    .unwrap();
    assert_eq!(up.start(take(true)).await, Started::no(Code::Memory));
    assert!(router.seen("/sbin/sysupgrade /tmp").is_empty());
    assert!(router.seen("/bin/mount --bind").is_empty());
}

#[tokio::test]
async fn erasing_or_forcing_takes_no_packages() {
    for args in [
        StartArgs {
            keep: Some(false),
            ..StartArgs::default()
        },
        StartArgs {
            force: Some(true),
            ..StartArgs::default()
        },
    ] {
        let (_dir, router, up) = downloaded(&["app"]).await;
        let with = StartArgs {
            packages: Some(true),
            keep: args.keep,
            force: args.force,
            ..StartArgs::default()
        };
        assert_eq!(up.start(with).await, Started::no(Code::Packages));
        let option = if args.force.is_some() { "-F" } else { "-n" };
        assert_eq!(up.start(args).await, Started::YES);
        begun(&router, 1).await;
        assert_eq!(
            router.seen("/sbin/sysupgrade").last().unwrap(),
            &format!("/sbin/sysupgrade {option} {IMAGE}")
        );
        assert!(
            !router
                .root()
                .exists(format!("{}/{}", carry::CARRY, carry::MANIFEST))
        );
        router.flashed();
        install::run(&router.host()).await.unwrap();
        assert!(!router.root().exists(RECORD));
    }
}

#[tokio::test]
async fn what_couldnt_come_is_offered_again_although_nothing_was_downloaded() {
    let (_dir, router, up) = checked().await;
    assert_eq!(up.start(StartArgs::default()).await, Started::YES);
    begun(&router, 1).await;
    router.flashed();
    install::run(&router.host()).await.unwrap();
    let record = last(&router);
    assert!(record.finished && record.packages.is_empty());
    let up = feature(&router);
    let missing: Vec<String> = up
        .package_status()
        .missing
        .into_iter()
        .map(|r| r.name)
        .collect();
    // not app or stopped: leaving them was a choice
    assert_eq!(missing, ["gone", "kmod-usb-old"]);
}

#[tokio::test]
async fn an_image_that_fails_its_checks_needs_the_forced_install() {
    let (_dir, router) = Pretend::new();
    router.upload();
    router.validation(&VALID.replace("\"valid\":true", "\"valid\":false"));
    let up = feature(&router);
    let _ = up.check(uploaded());
    assert!(!settled(&up).await.image.unwrap().valid);
    // no packages go with it, so its feeds aren't asked about any
    assert!(router.seen("/usr/bin/apk").is_empty());
    assert_eq!(
        up.start(StartArgs::default()).await,
        Started::no(Code::Image)
    );
    let forced = StartArgs {
        force: Some(true),
        ..StartArgs::default()
    };
    assert_eq!(up.start(forced).await, Started::YES);

    // one that can't be forced isn't, and one that can't keep settings doesn't
    for (answer, args) in [
        (
            r#"{"tests":{"fwtool_device_match":false},"valid":false,"forceable":false}"#,
            StartArgs {
                force: Some(true),
                ..StartArgs::default()
            },
        ),
        (
            r#"{"valid":true,"forceable":true,"allow_backup":false}"#,
            StartArgs::default(),
        ),
        ("nonsense", StartArgs::default()),
    ] {
        let (_dir, router) = Pretend::new();
        router.upload();
        router.validation(answer);
        let up = feature(&router);
        let _ = up.check(uploaded());
        let _ = settled(&up).await;
        assert_eq!(up.start(args).await, Started::no(Code::Image), "{answer}");
        assert!(router.seen("/sbin/sysupgrade -F").is_empty());
    }
}

#[tokio::test]
async fn an_image_that_cant_be_read_can_still_be_installed() {
    let (_dir, router) = Pretend::new();
    router.upload_file(b"something else entirely");
    let up = feature(&router);
    let _ = up.check(uploaded());
    let status = settled(&up).await;
    let image = status.image.unwrap();
    assert!(image.valid && !image.carries && image.firmware.is_none());
    let plan = status.plan.unwrap();
    assert!(plan.packages.iter().all(|p| p.state == Fate::Unknown));
    assert_eq!(up.download(&names(&["app"])), Started::no(Code::Missing));
    assert_eq!(up.start(StartArgs::default()).await, Started::YES);
    begun(&router, 1).await;
    assert_eq!(
        router.seen("/sbin/sysupgrade /tmp"),
        ["/sbin/sysupgrade /tmp/milkflint-upgrade/firmware.bin"]
    );
}

#[tokio::test]
async fn a_feed_that_is_down_is_unknown_not_missing() {
    // the kernel's drivers' feed alone: nobody knows about the driver, and
    // the others can still be had
    let (_dir, router) = Pretend::new();
    router.upload();
    router.update_says(
        "WARNING: updating and opening https://feeds.example/kmods/6.12.122/packages.adb: HTTP error 404\n1 unavailable, 0 stale; 2 distinct packages available\n",
    );
    let up = feature(&router);
    let _ = up.check(uploaded());
    let status = settled(&up).await;
    let plan = status.plan.unwrap();
    assert_eq!(
        plan.unread,
        ["https://feeds.example/kmods/6.12.122/packages.adb"]
    );
    let state = |name| plan.packages.iter().find(|p| p.name == name).unwrap();
    assert_eq!(state("app").state, Fate::Ready);
    assert_eq!(
        (state("kmod-usb-old").state, state("kmod-usb-old").reason),
        (Fate::Unknown, Some(Reason::Feed))
    );
    assert_eq!(state("gone").state, Fate::Unknown);

    // all of them: said so, and the upgrade is still possible
    router.update_says(
        "WARNING: updating and opening https://feeds.example/kmods/6.12.122/packages.adb: timed out\nWARNING: updating and opening https://feeds.example/base/packages.adb: timed out\n",
    );
    let _ = up.check(CheckArgs::default());
    let status = settled(&up).await;
    assert_eq!(status.problem.unwrap().code, Code::Feed);
    let plan = status.plan.unwrap();
    assert!(
        plan.packages
            .iter()
            .all(|p| p.state == Fate::Unknown || p.name == "nowincluded")
    );
    assert_eq!(up.start(StartArgs::default()).await, Started::YES);
}

#[tokio::test]
async fn one_thing_at_a_time_and_a_download_can_be_stopped() {
    let (_dir, router, up) = checked().await;
    router.hang("app", true);
    assert_eq!(up.download(&names(&["app"])), Started::YES);
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(up.status().stage, Stage::Downloading);
    assert_eq!(up.check(CheckArgs::default()), Started::no(Code::Busy));
    assert_eq!(up.download(&names(&["app"])), Started::no(Code::Busy));
    assert_eq!(up.start(take(true)).await, Started::no(Code::Busy));
    assert_eq!(
        up.restore_packages(&names(&["gone"])),
        Started::no(Code::Missing)
    );
    assert!(up.cancel().await.done);
    let status = up.status();
    assert_eq!((status.stage, status.transfer), (Stage::Ready, None));
    router.hang("app", false);
    assert_eq!(up.download(&names(&["app"])), Started::YES);
    assert_eq!(settled(&up).await.stage, Stage::Downloaded);
}

#[tokio::test]
async fn discarding_leaves_nothing() {
    let (_dir, router, up) = downloaded(&["app"]).await;
    router.upload();
    assert!(up.discard().await.done);
    let status = up.status();
    assert_eq!(status.stage, Stage::Empty);
    assert!(!router.root().exists(UPLOAD));
    assert!(status.image.is_none() && status.plan.is_none() && status.transfer.is_none());
    assert!(!router.root().exists(IMAGE) && !router.root().exists(WORK));
    assert_eq!(up.start(take(true)).await, Started::no(Code::NoImage));
    assert_eq!(up.check(CheckArgs::default()), Started::no(Code::NoImage));
}

#[tokio::test]
async fn an_upgrade_that_stops_early_says_so_and_can_be_tried_again() {
    let (_dir, router, up) = downloaded(&["app"]).await;
    router.upgrade_ends(milkflint_sys::Output {
        stdout: b"tar: write error: No space left on device\n".to_vec(),
        ..milkflint_sys::Output::failed(1, "")
    });
    assert_eq!(up.start(take(true)).await, Started::YES);
    assert_eq!(up.status().stage, Stage::Starting);
    assert!(!up.discard().await.done, "not while sysupgrade has it");
    let status = settled(&up).await;
    assert_eq!(status.stage, Stage::Downloaded);
    let problem = status.problem.unwrap();
    assert_eq!(problem.code, Code::Flash);
    assert!(problem.detail.unwrap().contains("No space left"));
    // The parcel isn't left where a backup would find it.
    assert_eq!(router.root().read_or_empty("/proc/mounts"), "");
    assert_eq!(up.start(take(true)).await, Started::YES);
}

#[tokio::test]
async fn losing_the_sysupgrade_reply_does_not_erase_settings_during_the_flash() {
    let (_dir, router, up) = downloaded(&["app"]).await;
    // The archive is ready. The ubus client may exit before OpenWrt has
    // stopped milkflintd, while the writer still needs the settings.
    put(router.root(), ARCHIVE, "settings and packages").unwrap();
    router.upgrade_ends(milkflint_sys::Output::failed(246, "Connection failed"));
    tokio::time::pause();
    assert_eq!(up.start(take(true)).await, Started::YES);
    begun(&router, 1).await;
    tokio::time::advance(Duration::from_secs(10)).await;
    assert_eq!(
        router.root().read_or_empty(ARCHIVE),
        "settings and packages"
    );
    assert_eq!(up.status().stage, Stage::Starting);
    // If the router is still running much later the upgrade was refused.
    tokio::time::advance(GONE_BY).await;
    assert_eq!(settled(&up).await.problem.unwrap().code, Code::Flash);
    assert!(!router.root().exists(ARCHIVE));
}

#[tokio::test]
async fn power_cuts_during_the_first_start() {
    let (_dir, router) = upgraded(&["app", "stopped", "tagged"]).await;
    router.hang("app", true);
    let cut = |router: &Pretend| {
        let router = router.clone();
        async move {
            tokio::time::timeout(Duration::from_millis(150), install::run(&router.host()))
                .await
                .unwrap_err()
        }
    };
    let _ = cut(&router).await;
    let record = last(&router);
    assert_eq!(record.packages[0].state, Outcome::Installing);
    assert!(!record.finished && world(&router).contains("\napp\n"));
    // the next start: the others first, then once more this one
    let _ = cut(&router).await;
    let record = last(&router);
    assert_eq!(
        outcomes(&record),
        [
            ("app", Outcome::Installing, None),
            ("stopped", Outcome::Installed, None),
            ("tagged", Outcome::Installed, None),
        ]
    );
    // the one after gives it up: a package that stops the router can't loop
    let adds = router.seen("/usr/bin/apk").len();
    install::run(&router.host()).await.unwrap();
    let record = last(&router);
    assert_eq!(
        outcomes(&record)[0],
        ("app", Outcome::Failed, Some(Reason::Interrupted))
    );
    assert!(record.finished);
    assert!(
        router.seen("/usr/bin/apk")[adds..]
            .iter()
            .all(|c| !c.contains(" add "))
    );
    assert!(router.root().list(carry::CARRIED).is_empty());
    // its request is gone too, the others' aren't, and no stand-in is left
    let asked = world(&router);
    let asked: Vec<&str> = asked.lines().collect();
    assert!(!asked.contains(&"app"), "{asked:?}");
    assert!(asked.contains(&"stopped") && asked.contains(&"tagged"));
    assert!(!router.root().exists("/started/off"));
}

#[tokio::test]
async fn an_install_cut_once_is_finished_at_the_next_start() {
    let (_dir, router) = upgraded(&["app"]).await;
    router.hang("app", true);
    let host = router.host();
    let cut = tokio::time::timeout(Duration::from_millis(150), install::run(&host));
    assert!(cut.await.is_err());
    router.hang("app", false);
    install::run(&router.host()).await.unwrap();
    assert_eq!(
        outcomes(&last(&router)),
        [("app", Outcome::Installed, None)]
    );
    assert_eq!(last(&router).runs, 2);
}

#[tokio::test]
async fn starts_that_never_get_anywhere_end() {
    let gone = (Outcome::Failed, Some(Reason::Interrupted));
    // the sixth start still installs; one after it doesn't, even a package
    // that was only tried once
    for (runs, state, end) in [
        (5, Outcome::Waiting, (Outcome::Installed, None)),
        (5, Outcome::Installing, (Outcome::Installed, None)),
        (6, Outcome::Waiting, gone),
        (6, Outcome::Installing, gone),
        // what an earlier one installed stays so
        (6, Outcome::Installed, (Outcome::Installed, None)),
    ] {
        let (_dir, router) = upgraded(&["app"]).await;
        let mut record = install::last(router.root()).unwrap();
        record.runs = runs;
        record.packages[0].state = state;
        record.packages[0].tries = u32::from(state == Outcome::Installing);
        install::save(router.root(), &record).unwrap();
        install::run(&router.host()).await.unwrap();
        assert_eq!(
            outcomes(&last(&router)),
            [("app", end.0, end.1)],
            "{runs} {state:?}"
        );
        assert!(router.root().list(carry::CARRIED).is_empty());
    }
}

#[tokio::test]
async fn a_damaged_package_fails_alone_and_can_be_had_from_the_feeds() {
    let (_dir, router) = upgraded(&["app", "tagged"]).await;
    let file = cache_file(router.root(), "app-2").unwrap();
    fs::write(file, "not it").unwrap();
    install::run(&router.host()).await.unwrap();
    assert_eq!(
        outcomes(&last(&router)),
        [
            ("app", Outcome::Failed, Some(Reason::Damaged)),
            ("tagged", Outcome::Installed, None)
        ]
    );
    // not in the world, where every later install would try it again
    assert!(!world(&router).lines().any(|l| l == "app"));
    assert!(world(&router).lines().any(|l| l == "tagged"));

    let up = feature(&router);
    let missing = up.package_status().missing;
    assert_eq!(missing[0].name, "app");
    assert_eq!(missing[0].reason, Some(Reason::Damaged));
    assert_eq!(up.restore_packages(&names(&["app"])), Started::YES);
    restored(&up).await;
    assert_eq!(lock(&up.restore).error, None);
    assert_eq!(
        outcomes(&last(&router))[0],
        ("app", Outcome::Installed, None)
    );
    assert!(!up.package_status().missing.iter().any(|r| r.name == "app"));
}

#[tokio::test]
async fn only_names_on_a_list_are_reinstalled() {
    let (_dir, router) = Pretend::new();
    let up = feature(&router);
    put(
        router.root(),
        "/etc/backup/installed_packages.txt",
        "base\trom\nlucis\toverlay\napp\toverlay\n--force\toverlay\n",
    )
    .unwrap();
    let status = up.package_status();
    assert!(status.luci && status.known);
    let missing: Vec<&str> = status.missing.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(missing, ["lucis"]);
    for bad in [
        &["other"][..],
        &["lucis", "other"],
        &["--force"],
        &["app"],
        &[],
    ] {
        assert_eq!(up.restore_packages(&names(bad)), Started::no(Code::Missing));
    }
    assert!(router.seen("/usr/bin/apk").is_empty());
    // it isn't in the feeds: said so, and not left in apk's world
    assert_eq!(up.restore_packages(&names(&["lucis"])), Started::YES);
    restored(&up).await;
    let progress = up.package_status().progress;
    assert_eq!(progress.failed, names(&["lucis"]));
    assert_eq!(progress.error, None, "the feeds could be read");
    assert!(!world(&router).contains("lucis"));
}

#[tokio::test]
async fn a_parcel_with_a_list_of_something_else_is_thrown_away() {
    for list in [
        r#"{"format":2,"packages":["app"]}"#,
        r#"{"format":1,"packages":["--allow-untrusted"]}"#,
        r#"{"format":1,"packages":["../app"]}"#,
        r#"{"format":1,"packages":[],"later":[{"name":"-x"}]}"#,
        r#"{"format":1,"packages":["app"],"off":["../../etc/passwd"]}"#,
        r#"{"format":1,"packages":"app"}"#,
        "",
        "{",
    ] {
        let (_dir, router) = Pretend::new();
        put(
            router.root(),
            "/usr/lib/milkflint/carried/manifest.json",
            list,
        )
        .unwrap();
        put(router.root(), "/usr/lib/milkflint/carried/cache/x.apk", "x").unwrap();
        install::run(&router.host()).await.unwrap();
        assert!(router.seen("").is_empty(), "{list}");
        assert!(router.root().list(carry::CARRIED).is_empty(), "{list}");
        assert!(!router.root().exists(RECORD));
    }
}

#[tokio::test]
async fn a_script_of_the_users_own_is_never_lost() {
    let (_dir, router) = Pretend::new();
    let root = router.root();
    fs::remove_file(root.path("/etc/init.d/off")).unwrap();
    let database = "P:base\nV:1\nF:etc/init.d\nR:shipped\n";
    put(root, "/lib/apk/db/installed", database).unwrap();
    put(root, "/etc/init.d/off", "START=80\n# edited\n").unwrap();
    put(root, "/etc/init.d/shipped", "START=1\n").unwrap();
    let off = names(&["off", "shipped", "../x", "new"]);
    install::hold(root, &off);
    install::hold(root, &off);
    assert!(root.link_target("/etc/init.d/off").is_some());
    assert!(root.link_target("/etc/init.d/shipped").is_none());
    release(root);
    release(root);
    assert_eq!(
        root.read_or_empty("/etc/init.d/off"),
        "START=80\n# edited\n"
    );
    assert_eq!(root.list("/etc/init.d"), ["off", "shipped"]);
}

#[tokio::test]
async fn a_users_script_comes_back_when_its_stand_in_never_got_there() {
    // a full storage or a power cut, between the script put aside and the
    // stand-in made; the package's own script may have come in the meantime
    for package_script in [None, Some("START=80\n# shipped\n")] {
        let (_dir, router) = Pretend::new();
        let root = router.root();
        put(
            root,
            "/etc/init.d/off.milkflint-aside",
            "START=80\n# edited\n",
        )
        .unwrap();
        fs::remove_file(root.path("/etc/init.d/off")).unwrap();
        if let Some(text) = package_script {
            put(root, "/etc/init.d/off", text).unwrap();
        }
        release(root);
        assert_eq!(
            root.read_or_empty("/etc/init.d/off"),
            "START=80\n# edited\n",
            "{package_script:?}"
        );
        assert_eq!(root.list("/etc/init.d"), ["off"]);
    }
}

const FILE: &str = "milkflint-1.0.0b10-r33600-feedbeef00-mediatek-filogic-glinet_gl-mt6000-squashfs-sysupgrade.bin";

/// GitHub with one release, whose image is `body` and whose published sum
/// is of `real`.
fn published(router: &Pretend, body: &[u8], real: &[u8], digest: Option<&[u8]>) {
    let sum = |bytes: &[u8]| {
        let path = router.root().path("/sum");
        fs::write(&path, bytes).unwrap();
        carry::sha256(&path).unwrap()
    };
    let base = "https://github.com/OddBlueDog/openwrt/releases/download/milkflint-1.0.0b10";
    let list = serde_json::json!([{
        "tag_name": "milkflint-1.0.0b10", "draft": false, "prerelease": true,
        "published_at": "2026-12-20T10:00:00Z",
        "assets": [
            { "name": FILE, "size": real.len(), "browser_download_url": format!("{base}/{FILE}"),
              "digest": digest.map(|d| format!("sha256:{}", sum(d))) },
            { "name": format!("{FILE}.sha256"), "size": 99,
              "browser_download_url": format!("{base}/{FILE}.sha256") },
            { "name": format!("{FILE}.sha256.sig"), "size": 151,
              "browser_download_url": format!("{base}/{FILE}.sha256.sig") },
        ],
    }]);
    router.publish(releases::API, &serde_json::to_vec(&list).unwrap());
    router.publish(&format!("{base}/{FILE}"), body);
    sign(router, &format!("{} *{FILE}\n", sum(real)), "milkflint");
}

/// The release's `.sha256` file is `text`, signed by `key`.
fn sign(router: &Pretend, text: &str, key: &str) {
    let base = "https://github.com/OddBlueDog/openwrt/releases/download/milkflint-1.0.0b10";
    router.publish(&format!("{base}/{FILE}.sha256"), text.as_bytes());
    router.publish(
        &format!("{base}/{FILE}.sha256.sig"),
        format!("{key} {text}").as_bytes(),
    );
}

fn wanted() -> FetchArgs {
    FetchArgs {
        version: "1.0.0b10".to_owned(),
    }
}

#[tokio::test]
async fn a_release_is_downloaded_checked_and_looked_at() {
    let (_dir, router) = Pretend::new();
    let real = image();
    published(&router, &real, &real, Some(&real));
    let up = feature(&router);
    assert_eq!(up.fetch(&wanted()), Started::no(Code::NoRelease));
    assert!(
        router.seen("/bin/uclient-fetch").is_empty(),
        "only when asked"
    );
    let newest = up.releases().await.newest.unwrap();
    assert_eq!(
        (newest.version.as_str(), newest.direction),
        ("1.0.0b10", wire::Direction::Newer)
    );
    assert!(newest.prerelease);
    assert_eq!(up.fetch(&wanted()), Started::YES);
    let status = settled(&up).await;
    let image = status.image.unwrap();
    assert!(image.published && image.valid && image.carries, "{image:?}");
    assert_eq!(image.name, FILE);
    assert_eq!(
        router.seen("/usr/bin/usign"),
        [format!(
            "/usr/bin/usign -V -q -m {SUM} -x {SIGNATURE} -P {RELEASE_KEYS}"
        )]
    );
    // looked at again, it's still the published file; another one isn't
    let _ = up.check(CheckArgs::default());
    assert!(settled(&up).await.image.unwrap().published);
    assert_eq!(router.root().read_or_empty("/proc/mounts"), "");
    fs::write(router.root().path(IMAGE), "changed").unwrap();
    let _ = up.check(CheckArgs::default());
    assert!(!settled(&up).await.image.unwrap().published);
}

#[tokio::test]
async fn a_release_that_isnt_the_published_file_is_never_kept() {
    let real = image();
    let mut changed = real.clone();
    changed[600] ^= 1;
    let cut = &real[..1000];
    for (body, digest, says) in [
        (changed.as_slice(), Some(real.as_slice()), Code::Checksum),
        (cut, Some(real.as_slice()), Code::Cut),
        (real.as_slice(), Some(changed.as_slice()), Code::Checksum),
        (changed.as_slice(), None, Code::Checksum),
        (b"", None, Code::Offline),
    ] {
        let (_dir, router) = Pretend::new();
        published(&router, body, &real, digest);
        let up = feature(&router);
        let _ = up.releases().await;
        assert_eq!(up.fetch(&wanted()), Started::YES);
        let status = settled(&up).await;
        assert_eq!(status.stage, Stage::Empty);
        assert_eq!(status.problem.unwrap().code, says);
        assert!(status.image.is_none());
        assert!(!router.root().exists(IMAGE) && !router.root().exists(PART));
    }
}

#[tokio::test]
async fn a_release_milkflint_didnt_sign_isnt_downloaded() {
    let real = image();
    let sum = |name: &str| format!("{} *{name}\n", "ab".repeat(32));
    let refused = async |change: &dyn Fn(&Pretend)| {
        let (_dir, router) = Pretend::new();
        published(&router, &real, &real, None);
        change(&router);
        let up = feature(&router);
        let _ = up.releases().await;
        assert_eq!(up.fetch(&wanted()), Started::YES);
        let status = settled(&up).await;
        assert_eq!((status.stage, status.image.is_none()), (Stage::Empty, true));
        let seen = router.seen("/bin/uclient-fetch");
        assert!(!seen.iter().any(|l| l.contains(PART)), "{seen:?}");
        assert!(!router.root().exists(SUM) && !router.root().exists(SIGNATURE));
        status.problem.unwrap().code
    };
    // by another key; an older release's under this one's name
    assert_eq!(
        refused(&|r| sign(r, &sum(FILE), "somebody")).await,
        Code::Signature
    );
    assert_eq!(
        refused(&|r| sign(r, &sum(&FILE.replace("b10", "b9")), "milkflint")).await,
        Code::Signature
    );
    // none in the list
    let unsigned = |r: &Pretend| {
        let list = r.published(releases::API).replace(".sig", ".other");
        r.publish(releases::API, list.as_bytes());
    };
    assert_eq!(refused(&unsigned).await, Code::Signature);
}

#[tokio::test]
async fn looking_for_a_release_says_what_went_wrong() {
    let (_dir, router) = Pretend::new();
    let up = feature(&router);
    let code = |r: Releases| r.problem.unwrap().code;
    assert_eq!(code(up.releases().await), Code::Offline);
    router.publish(releases::API, b"<html>sign in to the hotel Wi-Fi</html>");
    assert_eq!(code(up.releases().await), Code::Answer);
    router.publish(releases::API, b"[]");
    assert_eq!(code(up.releases().await), Code::NoRelease);
}

/// The next upgrade of a router that has been through one, looked at.
async fn next_upgrade(router: &Pretend) -> (Up, Plan) {
    router.upload();
    let up = feature(router);
    assert_eq!(up.check(uploaded()), Started::YES);
    let plan = settled(&up).await.plan.unwrap();
    (up, plan)
}

/// Upgrades with `chosen` along, up to the end of the first start's install.
async fn finish(router: &Pretend, up: &Up, chosen: &[&str]) {
    let before = installs(router);
    if chosen.is_empty() {
        assert_eq!(up.start(StartArgs::default()).await, Started::YES);
    } else {
        assert_eq!(up.download(&names(chosen)), Started::YES);
        assert_eq!(settled(up).await.stage, Stage::Downloaded);
        assert_eq!(up.start(take(true)).await, Started::YES);
    }
    begun(router, before + 1).await;
    router.flashed();
    install::run(&router.host()).await.unwrap();
}

fn missing(router: &Pretend) -> Vec<String> {
    let status = feature(router).package_status();
    status.missing.into_iter().map(|r| r.name).collect()
}

#[tokio::test]
async fn what_an_upgrade_couldnt_bring_comes_with_a_later_one() {
    let (_dir, router, up) = checked().await;
    finish(&router, &up, &["app"]).await;
    assert_eq!(missing(&router), ["gone", "kmod-usb-old"]);

    // the driver has a build again
    router.feed_gets("kmod-usb-old", &[]);
    let (up, plan) = next_upgrade(&router).await;
    let rows: Vec<_> = plan
        .packages
        .iter()
        .map(|p| (p.name.as_str(), p.now.as_deref(), p.state, p.ask))
        .collect();
    assert_eq!(
        rows,
        [
            ("app", Some("2"), Fate::Ready, None),
            ("gone", None, Fate::Unavailable, None),
            ("kmod-usb-old", None, Fate::Ready, None),
        ]
    );
    finish(&router, &up, &["app", "kmod-usb-old"]).await;
    assert!(router.installed().contains(&"kmod-usb-old".to_owned()));
    assert_eq!(missing(&router), ["gone"]);

    // until someone takes it off the list
    let up = feature(&router);
    assert!(up.forget(&names(&["gone", "app"])).done);
    assert!(missing(&router).is_empty());
    assert_eq!(outcomes(&last(&router)).len(), 2, "what's here stays");
    let (_up, plan) = next_upgrade(&router).await;
    assert!(plan.packages.iter().all(|p| p.now.is_some()));
}

/// The rows that can't come along: the name, the version here, whether it
/// was dropped.
fn behind(status: &Status) -> Vec<(&str, Option<&str>, bool)> {
    let plan = status.plan.as_ref().unwrap();
    let rows = plan.packages.iter().filter(|p| p.stays_behind());
    rows.map(|p| (p.name.as_str(), p.now.as_deref(), p.dropped))
        .collect()
}

#[tokio::test]
async fn a_name_taken_off_the_list_is_off_the_upgrade_being_looked_at_too() {
    let (_dir, router, up) = checked().await;
    finish(&router, &up, &["app"]).await;
    let (up, _) = next_upgrade(&router).await;
    assert_eq!(
        behind(&up.status()),
        [("gone", None, false), ("kmod-usb-old", None, false)]
    );
    assert!(up.forget(&names(&["gone"])).done);
    assert_eq!(behind(&up.status()), [("kmod-usb-old", None, false)]);
    finish(&router, &up, &["app"]).await;
    assert_eq!(missing(&router), ["kmod-usb-old"]);
}

#[tokio::test]
async fn a_name_taken_off_the_list_while_the_feeds_are_asked_isnt_in_the_plan() {
    let (_dir, router, up) = checked().await;
    finish(&router, &up, &["app"]).await;
    router.upload();
    let up = feature(&router);
    router.hold_up("/usr/bin/apk", true);
    assert_eq!(up.check(uploaded()), Started::YES);
    // it has read the list by the time it asks the feeds
    for _ in 0..200 {
        if !router.seen("/usr/bin/apk").is_empty() && up.status().image.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(up.status().stage, Stage::Checking);
    assert!(up.forget(&names(&["gone"])).done);
    router.hold_up("/usr/bin/apk", false);
    assert_eq!(behind(&settled(&up).await), [("kmod-usb-old", None, false)]);
}

#[tokio::test]
async fn a_package_that_is_here_can_be_left_for_good() {
    // the first upgrade ever: there's no list to take it off yet
    let (_dir, router, up) = checked().await;
    let both = |gone| {
        [
            ("gone", Some("1"), gone),
            ("kmod-usb-old", Some("1"), false),
        ]
    };
    assert_eq!(behind(&up.status()), both(false));
    // one that can come along is no part of this
    assert!(up.forget(&names(&["gone", "app"])).done);
    let status = up.status();
    assert_eq!(behind(&status), both(true));
    let rows = status.plan.unwrap().packages;
    assert_eq!(rows.iter().filter(|p| p.dropped).count(), 1);
    // it's taken back, and said again; another look at the image forgets nothing
    assert!(up.remember(&names(&["gone"])).done);
    assert_eq!(behind(&up.status()), both(false));
    let idle = feature(&router);
    assert!(!idle.forget(&names(&["gone"])).done, "there's nothing yet");
    assert!(up.forget(&names(&["gone"])).done);
    assert_eq!(up.check(CheckArgs::default()), Started::YES);
    assert_eq!(behind(&settled(&up).await), both(true));
    assert!(
        router.installed().contains(&"gone".to_owned()),
        "until then"
    );

    finish(&router, &up, &["app"]).await;
    assert_eq!(missing(&router), ["kmod-usb-old"]);
}

#[tokio::test]
async fn a_dropped_package_that_can_come_along_after_all_is_a_choice_again() {
    let (_dir, router, up) = checked().await;
    assert!(up.forget(&names(&["gone"])).done);
    router.feed_gets("gone", &[]);
    assert_eq!(up.check(CheckArgs::default()), Started::YES);
    let plan = settled(&up).await.plan.unwrap();
    let gone = plan.packages.iter().find(|p| p.name == "gone").unwrap();
    assert_eq!((gone.state, gone.dropped), (Fate::Ready, false));
}

#[tokio::test]
async fn forgetting_a_package_that_was_downloaded_leaves_the_others_to_download() {
    let (_dir, router, up) = checked().await;
    finish(&router, &up, &["app"]).await;
    router.feed_gets("kmod-usb-old", &[]);
    let (up, _) = next_upgrade(&router).await;
    let driver = names(&["kmod-usb-old"]);

    // not while it's on its way; another one is no trouble
    router.hang("kmod-usb-old", true);
    assert_eq!(up.download(&names(&["app", "kmod-usb-old"])), Started::YES);
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(!up.forget(&driver).done);
    assert!(up.forget(&names(&["gone"])).done);
    assert_eq!(missing(&router), ["kmod-usb-old"]);
    assert!(up.cancel().await.done);
    router.hang("kmod-usb-old", false);

    assert_eq!(up.download(&names(&["app", "kmod-usb-old"])), Started::YES);
    assert_eq!(settled(&up).await.stage, Stage::Downloaded);
    assert!(up.forget(&driver).done);
    let status = up.status();
    assert_eq!(status.stage, Stage::Ready);
    let left: Vec<_> = status.transfer.unwrap().packages;
    assert_eq!(left.len(), 1);
    assert_eq!((left[0].name.as_str(), left[0].state), ("app", Load::Done));
    assert_eq!(up.start(take(true)).await, Started::no(Code::Packages));
    finish(&router, &up, &["app"]).await;
    assert!(missing(&router).is_empty());
    assert!(!router.installed().contains(&"kmod-usb-old".to_owned()));
}

#[tokio::test]
async fn a_failed_package_that_was_left_out_can_be_forgotten() {
    let (_dir, router, up) = checked().await;
    finish(&router, &up, &["app"]).await;
    router.feed_gets("kmod-usb-old", &[]);
    router.break_download("kmod-usb-old", true);
    let (up, _) = next_upgrade(&router).await;
    assert_eq!(up.download(&names(&["app", "kmod-usb-old"])), Started::YES);
    assert_eq!(settled(&up).await.stage, Stage::Ready);
    assert_eq!(up.download(&names(&["app"])), Started::YES);
    let _ = settled(&up).await;
    assert!(up.forget(&names(&["kmod-usb-old"])).done);
    assert_eq!(up.status().stage, Stage::Downloaded, "app is still here");
    let before = installs(&router);
    assert_eq!(up.start(take(true)).await, Started::YES);
    begun(&router, before + 1).await;
    router.flashed();
    install::run(&router.host()).await.unwrap();
    assert_eq!(missing(&router), ["gone"]);
}

/// One that's installed now, and that the feed has but couldn't deliver.
#[tokio::test]
async fn an_installed_package_that_failed_to_download_can_be_forgotten() {
    for then in ["left out", "only failed", "chosen again"] {
        let (_dir, router, up) = checked().await;
        router.break_download("stopped", true);
        assert_eq!(up.download(&names(&["app", "stopped"])), Started::YES);
        assert_eq!(settled(&up).await.stage, Stage::Ready);
        let along: &[&str] = if then == "only failed" { &[] } else { &["app"] };
        if then == "left out" {
            assert_eq!(up.download(&names(along)), Started::YES);
            let _ = settled(&up).await;
        }
        assert!(up.forget(&names(&["stopped"])).done);
        if then == "chosen again" {
            assert_eq!(up.download(&names(&["app", "stopped"])), Started::YES);
            assert_eq!(settled(&up).await.stage, Stage::Ready);
        }
        finish(&router, &up, along).await;
        let back = missing(&router).contains(&"stopped".to_owned());
        assert_eq!(back, then == "chosen again", "{then}");
    }
}

#[tokio::test]
async fn nothing_is_forgotten_once_sysupgrade_has_the_list() {
    let (_dir, router, up) = downloaded(&["app"]).await;
    router.hold_up("/sbin/sysupgrade /tmp", true);
    assert_eq!(up.start(take(true)).await, Started::YES);
    let gone = names(&["gone"]);
    assert!(!up.forget(&gone).done && !up.remember(&gone).done);
    assert_eq!(up.status().stage, Stage::Starting);
}

#[tokio::test]
async fn an_upgrade_that_has_begun_cant_be_called_back() {
    let (_dir, router, up) = downloaded(&["app"]).await;
    router.hold_up("/sbin/sysupgrade /tmp", true);
    assert_eq!(up.start(take(true)).await, Started::YES);
    assert!(!up.cancel().await.done);
    assert_eq!(up.status().stage, Stage::Starting);
}

#[tokio::test]
async fn the_list_goes_on_although_the_packages_here_cant_be_read() {
    let (_dir, router, up) = checked().await;
    finish(&router, &up, &["app"]).await;
    router.upload();
    let up = feature(&router);
    let shipped = router.root().path("/rom/lib/apk/db/installed");
    let database = fs::read(&shipped).unwrap();
    fs::remove_file(&shipped).unwrap();
    assert_eq!(up.check(uploaded()), Started::YES);
    let status = settled(&up).await;
    assert!(status.plan.is_none());
    assert_eq!(status.problem.unwrap().code, Code::Database);
    fs::write(&shipped, database).unwrap();
    finish(&router, &up, &[]).await;
    assert_eq!(missing(&router), ["gone", "kmod-usb-old"]);
}

#[tokio::test]
async fn a_service_that_was_off_stays_off_however_long_its_package_was_gone() {
    let (_dir, router) = Pretend::new();
    router.feed_loses("stopped");
    let (up, _) = next_upgrade(&router).await;
    finish(&router, &up, &["app"]).await;
    let (up, _) = next_upgrade(&router).await;
    finish(&router, &up, &["app"]).await;
    router.feed_gets("stopped", &[]);
    let (up, _) = next_upgrade(&router).await;
    finish(&router, &up, &["stopped"]).await;
    assert!(router.installed().contains(&"stopped".to_owned()));
    assert!(!router.root().exists("/started/off"));
    assert!(!router.root().exists("/etc/rc.d/S80off"));
}

#[tokio::test]
async fn one_installed_again_from_the_packages_page_keeps_its_service_off() {
    let (_dir, router) = Pretend::new();
    router.feed_loses("stopped");
    let (up, _) = next_upgrade(&router).await;
    finish(&router, &up, &[]).await;
    router.feed_gets("stopped", &[]);
    router.hang("stopped", true);
    let up = feature(&router);
    let cut = tokio::time::timeout(
        Duration::from_millis(50),
        up.restore(vec!["stopped".to_owned()]),
    );
    assert!(cut.await.is_err());
    // the next start puts the service's place right
    let script = router.root().path("/etc/init.d/off");
    assert!(install::held(&script));
    install::run(&router.host()).await.unwrap();
    assert!(!install::held(&script));

    router.hang("stopped", false);
    let up = feature(&router);
    assert_eq!(up.restore_packages(&names(&["stopped"])), Started::YES);
    restored(&up).await;
    assert!(router.installed().contains(&"stopped".to_owned()));
    assert!(!router.root().exists("/started/off") && !install::held(&script));
}

#[tokio::test]
async fn a_package_that_stopped_the_router_is_asked_about() {
    let (_dir, router, up) = checked().await;
    finish(&router, &up, &["app"]).await;
    let mut record = last(&router);
    record.later = vec![Later {
        name: "stopped".to_owned(),
        reason: Some(Reason::Interrupted),
    }];
    install::save(router.root(), &record).unwrap();
    let (_up, plan) = next_upgrade(&router).await;
    let row = plan.packages.iter().find(|p| p.name == "stopped").unwrap();
    assert_eq!(row.ask, Some(wire::Ask::Interrupted));
}

#[tokio::test]
async fn a_caller_that_stops_waiting_leaves_nothing_half_done() {
    for damaged in [false, true] {
        let (_dir, router, up) = downloaded(&["app"]).await;
        if damaged {
            fs::write(cache_file(router.root(), "app-2").unwrap(), "x").unwrap();
        }
        router.hold_up("/sbin/sysupgrade -l", true);
        let call = tokio::time::timeout(Duration::from_millis(30), up.start(take(true)));
        assert!(call.await.is_err());
        assert_eq!(up.status().stage, Stage::Starting);
        router.hold_up("/sbin/sysupgrade -l", false);
        if damaged {
            let status = settled(&up).await;
            assert_eq!(status.stage, Stage::Downloaded);
            assert_eq!(status.problem.unwrap().code, Code::Packages);
            assert_eq!(installs(&router), 0);
        } else {
            begun(&router, 1).await;
        }
    }
}

/// LuCI's flash page, or another browser, uploads to the same place.
#[tokio::test]
async fn an_upload_after_the_check_doesnt_change_what_is_installed() {
    let (_dir, router, up) = checked().await;
    router.upload_file(&vec![7; image().len()]);
    assert_eq!(up.start(StartArgs::default()).await, Started::YES);
    assert_eq!(fs::read(router.root().path(IMAGE)).unwrap(), image());
    let mode = fs::metadata(router.root().path(WORK)).unwrap();
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&mode.permissions()) & 0o777,
        0o700
    );

    let (_dir, router, up) = checked().await;
    fs::remove_file(router.root().path(IMAGE)).unwrap();
    assert_eq!(
        up.start(StartArgs::default()).await,
        Started::no(Code::NoImage)
    );
}

#[tokio::test]
async fn an_upload_during_a_discard_isnt_lost() {
    let (_dir, router, up) = checked().await;
    // a check cut off while it had the image mounted
    let mounted = format!("x {} x ro 0 0\n", image::MOUNT);
    put(router.root(), "/proc/mounts", &mounted).unwrap();
    router.hold_up("/bin/umount", true);
    let discard = tokio::spawn({
        let up = Arc::clone(&up);
        async move { up.discard().await }
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    router.upload();
    assert_eq!(up.check(uploaded()), Started::YES);
    router.hold_up("/bin/umount", false);
    assert!(discard.await.unwrap().done);
    assert_eq!(settled(&up).await.stage, Stage::Ready);
    assert!(router.root().exists(IMAGE));
    assert_eq!(router.root().read_or_empty("/proc/mounts"), "");
}

#[tokio::test]
async fn feeds_that_take_too_long_say_nothing_about_a_package() {
    let (_dir, router) = Pretend::new();
    router.slow_feeds();
    router.upload();
    let up = feature(&router);
    assert_eq!(up.check(uploaded()), Started::YES);
    let status = settled(&up).await;
    assert_eq!(status.problem.unwrap().code, Code::Feed);
    let driver = |p: &&wire::Package| p.name == "kmod-usb-old";
    let plan = status.plan.unwrap();
    let row = plan.packages.iter().find(driver).unwrap();
    assert_eq!((row.state, row.reason), (Fate::Unknown, Some(Reason::Feed)));
}

#[tokio::test]
async fn packages_left_behind_can_still_come_when_the_upgrade_stops_early() {
    let (_dir, router, up) = downloaded(&["app"]).await;
    router.upgrade_ends(milkflint_sys::Output::failed(1, ""));
    assert_eq!(up.start(take(false)).await, Started::YES);
    let status = settled(&up).await;
    assert_eq!((status.stage, status.transfer), (Stage::Ready, None));
    assert_eq!(status.problem.unwrap().code, Code::Flash);
    assert_eq!(up.start(take(true)).await, Started::no(Code::Packages));
    assert_eq!(up.download(&names(&["app"])), Started::YES);
    assert_eq!(settled(&up).await.stage, Stage::Downloaded);
    assert_eq!(up.start(take(true)).await, Started::YES);
}

#[tokio::test]
async fn packages_that_dont_go_together_are_said_before_the_upgrade() {
    let (_dir, router, up) = checked().await;
    router.clash(["app", "tagged"]);
    assert_eq!(up.download(&names(&["app", "tagged"])), Started::YES);
    let status = settled(&up).await;
    assert_eq!(status.stage, Stage::Ready);
    let of = |name| {
        let transfer = status.transfer.as_ref().unwrap();
        let p = transfer.packages.iter().find(|p| p.name == name).unwrap();
        (p.state, p.reason)
    };
    assert_eq!(of("app"), (Load::Done, None));
    assert_eq!(of("tagged"), (Load::Failed, Some(Reason::Conflict)));
}

#[tokio::test]
async fn an_answer_that_names_no_package_is_none() {
    let (_dir, router) = Pretend::new();
    router.feed_loses("tagged");
    router.feed_gets("-not-a-name", &[]);
    router.feed_gets("gone", &["-not-a-name"]);
    let (up, plan) = next_upgrade(&router).await;
    let row = plan.packages.iter().find(|p| p.name == "gone").unwrap();
    assert_eq!(row.state, Fate::Unavailable);
    assert_eq!(up.download(&names(&["gone"])), Started::no(Code::Missing));
}

#[tokio::test]
async fn apk_is_asked_with_the_routers_own_feeds_and_the_new_pins() {
    let (_dir, router) = Pretend::new();
    let own = "/etc/apk/repositories.d/customfeeds.list";
    put(router.root(), own, "https://own.example/packages.adb\n").unwrap();
    router.keeps(format!("/etc/config/app\n{own}\n/etc/apk/world\n").as_bytes());
    let (_up, _) = next_upgrade(&router).await;
    let state = |path: &str| {
        router
            .root()
            .read_or_empty(format!("{}{path}", image::SCRATCH))
    };
    assert_eq!(state(own), "https://own.example/packages.adb\n");
    assert_eq!(state("/etc/apk/world"), "base=2\nkernel\n");
    assert_eq!(state("/etc/config/app"), "");
}

#[tokio::test]
async fn the_first_starts_install_is_turned_on() {
    let (_dir, router, up) = downloaded(&["app"]).await;
    assert_eq!(up.start(take(true)).await, Started::YES);
    let on = "/etc/init.d/milkflint-upgrade";
    assert!(router.seen(on).is_empty(), "it is already");
    let (_dir, router, up) = downloaded(&["app"]).await;
    fs::remove_file(router.root().path("/etc/rc.d/S99milkflint-upgrade")).unwrap();
    for other in ["S50other", "K10milkflint-upgrade"] {
        put(router.root(), &format!("/etc/rc.d/{other}"), "").unwrap();
    }
    assert_eq!(up.start(take(true)).await, Started::YES);
    assert_eq!(router.seen(on), [format!("{on} enable")]);
}

#[tokio::test]
async fn a_record_that_cant_be_written_ends_it() {
    let (_dir, router) = upgraded(&["app"]).await;
    // a folder in its place: no file can be written there
    fs::create_dir_all(router.root().path(RECORD).join("x")).unwrap();
    assert!(install::run(&router.host()).await.is_err());
    assert!(router.root().list(carry::CARRIED).is_empty());
    assert!(!router.installed().contains(&"app".to_owned()));

    // a start cut off while it cleared up: the next one does the rest
    let (_dir, router) = upgraded(&["app"]).await;
    let mut record = install::last(router.root()).unwrap();
    record.finished = true;
    install::save(router.root(), &record).unwrap();
    install::run(&router.host()).await.unwrap();
    assert!(router.root().list(carry::CARRIED).is_empty());
}

#[tokio::test]
async fn the_parcels_list_goes_last() {
    let (_dir, router) = upgraded(&["app"]).await;
    let cache = router.root().path(carry::CARRIED).join("cache");
    let allow = |mode| fs::set_permissions(&cache, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o500);
    // no permission stops root, which the tests are in a container
    if install::run(&router.host()).await.is_err() {
        assert!(
            install::waiting(router.root()),
            "the next start does the rest"
        );
        allow(0o700);
        install::run(&router.host()).await.unwrap();
    }
    assert!(router.root().list(carry::CARRIED).is_empty());
}

#[tokio::test]
async fn a_release_too_big_for_the_memory_isnt_downloaded() {
    let (_dir, router) = Pretend::new();
    let real = image();
    published(&router, &real, &real, Some(&real));
    let up = feature(&router);
    let _ = up.releases().await;
    let little = "MemTotal: 1000000 kB\nMemAvailable: 9000 kB\n";
    put(router.root(), "/proc/meminfo", little).unwrap();
    let asked = router.seen("/bin/uclient-fetch").len();
    assert_eq!(up.fetch(&wanted()), Started::YES);
    let status = settled(&up).await;
    assert_eq!(status.problem.unwrap().code, Code::Memory);
    assert_eq!(router.seen("/bin/uclient-fetch").len(), asked);
}

/// A check cut off while it had the image mounted.
#[tokio::test]
async fn a_release_can_be_had_whatever_was_left_mounted() {
    let (_dir, router) = Pretend::new();
    let real = image();
    published(&router, &real, &real, Some(&real));
    let up = feature(&router);
    let _ = up.releases().await;
    let mounted = format!("x {} x ro 0 0\n", image::MOUNT);
    put(router.root(), "/proc/mounts", &mounted).unwrap();
    let _ = up.fetch(&wanted());
    assert_eq!(settled(&up).await.stage, Stage::Ready);
    let seen = router.seen("/bin");
    assert_eq!(seen[1], format!("/bin/umount {}", image::MOUNT), "{seen:?}");
}

#[tokio::test]
async fn only_what_was_chosen_last_goes_along() {
    let (_dir, router, up) = downloaded(&["app", "tagged"]).await;
    assert_eq!(up.download(&names(&["app"])), Started::YES);
    assert_eq!(settled(&up).await.stage, Stage::Downloaded);
    assert_eq!(up.start(take(true)).await, Started::YES);
    let parcel = router.root().list(plan::CACHE);
    let starts: Vec<_> = parcel.iter().filter_map(|n| n.split('.').next()).collect();
    assert_eq!(starts, ["APKINDEX", "app-2", "applib-2"]);
}

#[tokio::test]
async fn a_pinned_package_comes_in_the_version_it_is_pinned_at() {
    let (_dir, router, up) = checked().await;
    router.pin("tagged");
    assert_eq!(up.download(&names(&["tagged"])), Started::YES);
    assert_eq!(settled(&up).await.stage, Stage::Downloaded);
    assert_eq!(up.start(take(true)).await, Started::YES);
    assert!(cache_file(router.root(), "tagged-9.").is_some());
    // the newest, which came first, isn't brought
    assert!(cache_file(router.root(), "tagged-99.").is_none());
}

#[tokio::test]
async fn downloading_again_replaces_what_was_changed_on_the_router() {
    for damaged in ["app-2.", "APKINDEX."] {
        let (_dir, router, up) = downloaded(&["app"]).await;
        let find = || {
            let here = router.root().list(plan::CACHE);
            let name = here.iter().find(|n| n.starts_with(damaged)).unwrap();
            router.root().path(plan::CACHE).join(name)
        };
        let whole = fs::read(find()).unwrap();
        let mut other = whole.clone();
        other[0] ^= 1;
        fs::write(find(), other).unwrap();
        assert_eq!(up.start(take(true)).await, Started::no(Code::Packages));
        assert_eq!(up.status().stage, Stage::Downloaded);
        assert_eq!(up.download(&names(&["app"])), Started::YES);
        assert_eq!(settled(&up).await.stage, Stage::Downloaded);
        assert_eq!(fs::read(find()).unwrap(), whole, "{damaged}");
        assert_eq!(up.start(take(true)).await, Started::YES);
    }
}
