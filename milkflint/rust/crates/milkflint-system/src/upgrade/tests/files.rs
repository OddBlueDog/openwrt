//! The user's own files an upgrade leaves behind: which they are, that those
//! chosen come along, and nothing else with them.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::ErrorKind;
use std::os::unix::fs::symlink;

use milkflint_sys::{Output, Root};

use super::super::files::{LIST, TRIAL, packaged};
use super::super::wire::{Behind, Cant, Kind, Own, Pick};
use super::*;

/// The user puts a file on the router.
fn own(router: &Pretend, path: &str, text: &str) {
    put(router.root(), path, text).unwrap();
    put(router.root(), &format!("/overlay/upper{path}"), text).unwrap();
}

/// Or a link.
fn link(router: &Pretend, path: &str, target: &str) {
    for at in [path.to_owned(), format!("/overlay/upper{path}")] {
        let at = router.root().path(at);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        symlink(target, at).unwrap();
    }
}

/// And takes it away again: a file, a link or a folder.
fn gone(router: &Pretend, path: &str) {
    for at in [path.to_owned(), format!("/overlay/upper{path}")] {
        let at = router.root().path(at);
        if fs::symlink_metadata(&at).unwrap().is_dir() {
            fs::remove_dir_all(at).unwrap();
        } else {
            fs::remove_file(at).unwrap();
        }
    }
}

/// The firmware has it.
fn stock(router: &Pretend, path: &str) {
    put(router.root(), &format!("/rom{path}"), "stock").unwrap();
    put(router.root(), path, "stock").unwrap();
}

/// A checked image on a router with the usual folders and a few files of the
/// user's own: a script cron runs, one it doesn't, and SSH keys.
async fn lived_in() -> (tempfile::TempDir, Pretend, Up) {
    let (dir, router, up) = checked().await;
    for path in ["/bin/busybox", "/usr/bin/env", "/etc/passwd", "/root/.x"] {
        stock(&router, path);
    }
    own(&router, "/bin/backup.sh", "#!/bin/sh\n");
    own(&router, "/bin/other.sh", "#!/bin/sh\necho\n");
    own(&router, "/root/.ssh/id_ed25519", "a key");
    own(&router, "/root/.ssh/known_hosts", "hosts");
    own(&router, "/etc/config/app", "config app 'mine'\n");
    own(
        &router,
        "/etc/crontabs/root",
        "# 0 1 * * * /bin/other.sh\n0 4 * * * /bin/backup.sh >/dev/null 2>&1\n",
    );
    router.keeps(b"/etc/config/app\n/etc/crontabs/root\n");
    (dir, router, up)
}

async fn listed(up: &Up) -> Vec<Own> {
    let Behind {
        known,
        problem,
        files,
        more,
        ..
    } = up.files().await;
    assert!(known, "{problem:?}");
    assert_eq!((problem, more), (None, 0));
    files
}

async fn paths(up: &Up) -> Vec<String> {
    listed(up).await.into_iter().map(|f| f.path).collect()
}

async fn found(up: &Up, path: &str) -> Own {
    let files = listed(up).await;
    files.into_iter().find(|f| f.path == path).unwrap()
}

/// Chosen as the page shows them: a folder is written with a slash.
fn keep(files: &[&str]) -> StartArgs {
    let pick = |file: &&str| Pick {
        path: file.trim_end_matches('/').to_owned(),
        kind: if file.ends_with('/') {
            Kind::Folder
        } else {
            Kind::File
        },
        target: None,
    };
    StartArgs {
        files: files.iter().map(pick).collect(),
        ..StartArgs::default()
    }
}

/// All that's shown, as it's shown.
async fn keep_all(up: &Up) -> StartArgs {
    let pick = |f: Own| Pick {
        path: f.path,
        kind: f.kind,
        target: f.target,
    };
    StartArgs {
        files: listed(up).await.into_iter().map(pick).collect(),
        ..StartArgs::default()
    }
}

fn list(router: &Pretend) -> String {
    router.root().read_or_empty(LIST)
}

fn listings(router: &Pretend) -> (usize, usize) {
    let seen = router.seen("/sbin/sysupgrade -l");
    let trials = seen.iter().filter(|l| l.ends_with(" +trial")).count();
    (seen.len() - trials, trials)
}

/// What sysupgrade keeps now.
async fn kept(up: &Up) -> BTreeSet<String> {
    let text = |p: OsString| p.into_string().unwrap();
    up.kept(None).await.unwrap().into_iter().map(text).collect()
}

/// The upgrade is refused with `code`, about `detail`, and the router is as
/// it was.
async fn refused(router: &Pretend, up: &Up, args: StartArgs, code: Code, detail: Option<&str>) {
    let (was, begun) = (router.root().read_bytes(LIST).unwrap(), installs(router));
    let stage = up.status().stage;
    assert_eq!(up.start(args).await, Started::no(code));
    let status = up.status();
    assert_eq!(status.stage, stage);
    let problem = status.problem.unwrap();
    assert_eq!((problem.code, problem.detail.as_deref()), (code, detail));
    assert_eq!(router.root().read_bytes(LIST).unwrap(), was);
    assert!(!router.root().exists(TRIAL));
    assert_eq!(installs(router), begun);
    let mounts = router.root().read_or_empty("/proc/mounts");
    assert!(!mounts.contains(carry::CARRIED), "{mounts}");
}

#[tokio::test]
async fn the_files_an_upgrade_leaves_behind_are_listed() {
    let (_dir, _router, up) = lived_in().await;
    let file = |path: &str, size, scheduled| Own {
        path: path.to_owned(),
        kind: Kind::File,
        target: None,
        files: 1,
        size,
        scheduled,
        replaces: false,
        cant: None,
    };
    let keys = Own {
        kind: Kind::Folder,
        files: 2,
        ..file("/root/.ssh", 10, false)
    };
    assert_eq!(
        listed(&up).await,
        [
            // cron's comes first; the one in a comment isn't used
            file("/bin/backup.sh", 10, true),
            file("/bin/other.sh", 15, false),
            keys,
        ]
    );
}

#[tokio::test]
async fn what_isnt_the_users_own_isnt_listed() {
    let (_dir, router, up) = lived_in().await;
    let before = paths(&up).await;
    // the firmware's, changed
    stock(&router, "/lib/functions.sh");
    own(&router, "/lib/functions.sh", "changed");
    // a package's
    own(&router, "/etc/init.d/off", "START=80\n");
    // the links packages make, and one to nothing
    put(
        router.root(),
        "/lib/apk/packages/vi.alternatives",
        "100:/usr/bin/vim:/usr/libexec/x 200:/usr/bin/vi:/bin/busybox\n",
    )
    .unwrap();
    link(&router, "/usr/bin/vi", "../../bin/busybox");
    link(&router, "/usr/bin/gone", "/usr/libexec/gone");
    // what the router writes for itself
    for path in [
        "/etc/apk/repositories.d/milkflint.list",
        "/etc/apk/world",
        "/etc/backup/installed_packages.txt",
        "/etc/board.json",
        "/etc/group-",
        "/etc/luci-uploads/.placeholder",
        "/etc/milkflint/dnsfilter/state",
        "/etc/nlbwmon/20261201.db.gz",
        "/etc/passwd-",
        "/etc/shadow-",
        "/root/milkflint-logs/system.log",
        "/root/milkflint-netquality/last-hour.json",
        "/root/milkflint-usage/2026123110.jsonl",
        "/root/milkflint-wifi/radar.log",
        "/srv/adguardhome/data/sessions.db",
        "/usr/lib/milkflint/upgrade.json",
        "/usr/lib/opkg/info/app.control",
        "/etc/urandom.seed",
        "/lib/apk/db/lock",
        "/tmp/x",
        "/usr/bin/__pycache__/x.pyc",
        "/etc/config/app-opkg",
        "/etc/config/app.apk-new",
    ] {
        own(&router, path, "x");
    }
    link(&router, "/run", "/var/run");
    link(&router, "/etc/rc.d/S80off", "../init.d/off");
    // hidden under a disk
    put(
        router.root(),
        "/proc/mounts",
        "x /overlay f2fs rw 0 0\noverlay / overlay rw 0 0\n/dev/sda1 /mnt/my\\040disk ext4 rw 0 0\n",
    )
    .unwrap();
    fs::create_dir_all(router.root().path("/rom/mnt")).unwrap();
    own(&router, "/mnt/my disk/film", "x");
    // a folder with nothing in it
    fs::create_dir_all(router.root().path("/overlay/upper/root/empty/er")).unwrap();
    assert_eq!(paths(&up).await, before);
}

/// A folder of the overlay that hides one of the firmware's is a device
/// file, which nothing keeps. (A test can't make one: a socket stands in.)
#[tokio::test]
async fn what_isnt_a_file_isnt_listed() {
    let (_dir, router, up) = lived_in().await;
    let before = paths(&up).await;
    let at = router.root().path("/overlay/upper/bin/s");
    let _socket = std::os::unix::net::UnixListener::bind(at).unwrap();
    assert_eq!(paths(&up).await, before);
}

#[tokio::test]
async fn a_folder_of_ones_own_is_one_thing_and_a_shelf_isnt() {
    let (_dir, router, up) = checked().await;
    stock(&router, "/usr/bin/env");
    own(&router, "/opt/mine/bin/a", "a");
    own(&router, "/opt/mine/b", "b");
    own(&router, "/opt/bin/c", "c");
    own(&router, "/srv/d", "d");
    own(&router, "/data/disk/film", "hidden");
    own(&router, "/data/e", "e");
    link(&router, "/usr/local/bin/f", "/srv/d");
    put(router.root(), "/proc/mounts", "/dev/sda1 /data/disk ext4\n").unwrap();
    let files = listed(&up).await;
    let short: Vec<_> = files
        .iter()
        .map(|f| (f.path.as_str(), f.kind, f.files, f.cant))
        .collect();
    assert_eq!(
        short,
        [
            // a whole disk would come along with it
            ("/data", Kind::Folder, 2, Some(Cant::Disk)),
            ("/opt/bin/c", Kind::File, 1, None),
            ("/opt/mine", Kind::Folder, 2, None),
            ("/srv/d", Kind::File, 1, None),
            ("/usr/local/bin/f", Kind::Link, 1, None),
        ]
    );
    refused(
        &router,
        &up,
        keep(&["/data/"]),
        Code::Changed,
        Some("/data"),
    )
    .await;
}

#[tokio::test]
async fn a_scheduled_job_uses_a_file_however_its_written() {
    let (_dir, router, up) = checked().await;
    stock(&router, "/usr/bin/env");
    stock(&router, "/root/.x");
    for (file, line, used) in [
        ("/root/a.sh", "* * * * * /root/a.sh", true),
        ("/root/a.sh", "* * * * * sh -c '/root/a.sh;true'", true),
        ("/root/a.sh", "* * * * * ~/a.sh", true),
        ("/root/a.sh", "* * * * * \"$HOME/a.sh\" now", true),
        ("/root/my job.sh", "* * * * * '/root/my job.sh'", true),
        ("/root/my job.sh", "* * * * * /root/my\\ job.sh", true),
        ("/usr/bin/a.sh", "* * * * * a.sh>/dev/null", true),
        ("/root/jobs/a.sh", "* * * * * /root/jobs/a.sh", true),
        ("/root/jobs/a.sh", "* * * * * cd /root/jobs && ./a.sh", true),
        ("/root/a.sh", "  # * * * * * /root/a.sh", false),
        ("/root/a.sh", "* * * * * /bin/true # /root/a.sh", false),
        ("/root/a.sh", "* * * * * /root/a.sh.old", false),
        ("/root/a.sh", "* * * * * a.sh", false),
        ("/root/jobs/a.sh", "* * * * * /root/jobs2/a.sh", false),
    ] {
        own(&router, file, "x");
        put(router.root(), "/etc/crontabs/root", line).unwrap();
        let files = listed(&up).await;
        let used_now: Vec<bool> = files.iter().map(|f| f.scheduled).collect();
        assert_eq!(used_now, [used], "{line}");
        fs::remove_dir_all(router.root().path("/overlay/upper")).unwrap();
    }
    // another user's crontab counts as well, with a home of their own
    own(&router, "/root/a.sh", "x");
    put(router.root(), "/etc/crontabs/root", "").unwrap();
    put(
        router.root(),
        "/etc/passwd",
        "ann:x:1:1::/srv/ann:/bin/ash\n",
    )
    .unwrap();
    for (line, used) in [("* * * * * /root/a.sh", true), ("* * * * * ~/a.sh", false)] {
        put(router.root(), "/etc/crontabs/ann", line).unwrap();
        assert_eq!(found(&up, "/root/a.sh").await.scheduled, used, "{line}");
    }
}

#[tokio::test]
async fn the_chosen_files_come_along_and_the_list_keeps_what_it_had() {
    let (_dir, router, up) = lived_in().await;
    // no line's end at its end
    put(router.root(), LIST, "## mine\n/etc/openvpn/").unwrap();
    // chosen twice is once
    let chosen = keep(&["/bin/backup.sh", "/root/.ssh/", "/bin/backup.sh"]);
    assert_eq!(up.start(chosen).await, Started::YES);
    begun(&router, 1).await;
    assert_eq!(
        list(&router),
        "## mine\n/etc/openvpn/\n/bin/backup.sh\n/root/.ssh/\n"
    );
    assert!(!router.root().exists(TRIAL));
}

#[tokio::test]
async fn whats_kept_isnt_on_the_page_the_next_time() {
    let (_dir, router, up) = lived_in().await;
    router.upgrade_ends(Output::failed(1, "no\n"));
    put(router.root(), LIST, "/bin/backup.sh\n/root/.ssh/\n").unwrap();
    assert_eq!(paths(&up).await, ["/bin/other.sh"]);
    // a new file in a folder that's kept is kept
    own(&router, "/root/.ssh/config", "x");
    assert_eq!(paths(&up).await, ["/bin/other.sh"]);
    // chosen in another tab before: nothing to do, and nothing twice
    let start = up.start(keep(&["/bin/backup.sh", "/root/.ssh/"])).await;
    assert_eq!(start, Started::YES);
    begun(&router, 1).await;
    assert_eq!(list(&router), "/bin/backup.sh\n/root/.ssh/\n");
}

#[tokio::test]
async fn packages_and_files_come_along_together() {
    let (_dir, router, up) = downloaded(&["app"]).await;
    own(&router, "/srv/mine", "x");
    let both = StartArgs {
        packages: Some(true),
        ..keep(&["/srv/mine"])
    };
    assert_eq!(up.start(both).await, Started::YES);
    begun(&router, 1).await;
    assert_eq!(list(&router), "/srv/mine\n");
    assert!(
        router
            .seen("/sbin/sysupgrade")
            .last()
            .unwrap()
            .ends_with(" +packages")
    );
}

// ---- services

#[tokio::test]
async fn a_service_comes_along_with_its_links() {
    let (_dir, router, up) = checked().await;
    own(&router, "/etc/init.d/mine", "START=99\n");
    link(&router, "/etc/rc.d/S99mine", "../init.d/mine");
    link(&router, "/etc/rc.d/K10mine", "/etc/init.d/mine");
    // a firmware service's links are the firmware's
    stock(&router, "/etc/init.d/cron");
    link(&router, "/etc/rc.d/S50cron", "../init.d/cron");
    assert_eq!(paths(&up).await, ["/etc/init.d/mine"]);
    assert_eq!(up.start(keep(&["/etc/init.d/mine"])).await, Started::YES);
    begun(&router, 1).await;
    assert_eq!(
        list(&router),
        "/etc/init.d/mine\n/etc/rc.d/K10mine\n/etc/rc.d/S99mine\n"
    );
}

/// Turned on after an upgrade kept it, or with another number since.
#[tokio::test]
async fn a_kept_services_links_come_along_by_themselves() {
    let (_dir, router, up) = checked().await;
    router.upgrade_ends(Output::failed(1, "no\n"));
    own(&router, "/etc/init.d/mine", "START=50\n");
    put(router.root(), LIST, "/etc/init.d/mine\n/etc/rc.d/S99mine\n").unwrap();
    // turned off: that's how it stays
    assert_eq!(paths(&up).await, [""; 0]);
    link(&router, "/etc/rc.d/S50mine", "../init.d/mine");
    link(&router, "/etc/rc.d/K10mine", "../init.d/mine");
    let service = found(&up, "/etc/init.d/mine").await;
    assert_eq!((service.kind, service.files), (Kind::Service, 2));
    let all = keep_all(&up).await;
    assert_eq!(up.start(all.clone()).await, Started::YES);
    begun(&router, 1).await;
    assert_eq!(settled(&up).await.problem.unwrap().code, Code::Flash);
    // only the links were missing
    let seen = router.seen("/sbin/sysupgrade -l +trial");
    assert_eq!(seen.len(), 1);
    assert_eq!(list(&router), "/etc/init.d/mine\n/etc/rc.d/S99mine\n");
    // kept by now: nothing to do
    let links = "/etc/init.d/mine\n/etc/rc.d/S50mine\n/etc/rc.d/K10mine\n";
    put(router.root(), LIST, links).unwrap();
    assert_eq!(paths(&up).await, [""; 0]);
    assert_eq!(up.start(all).await, Started::YES);
    begun(&router, 2).await;
    assert_eq!(list(&router), links);
}

/// Chosen as a whole, but its own links aren't there any more: what's left
/// is another choice.
#[tokio::test]
async fn a_service_kept_meanwhile_without_its_links_is_asked_about_again() {
    let (_dir, router, up) = checked().await;
    own(&router, "/etc/init.d/mine", "START=50\n");
    link(&router, "/etc/rc.d/S50mine", "../init.d/mine");
    let all = keep_all(&up).await;
    put(router.root(), LIST, "/etc/init.d/mine\n").unwrap();
    let service = "/etc/init.d/mine";
    refused(&router, &up, all, Code::Changed, Some(service)).await;
}

// ---- links

#[tokio::test]
async fn a_link_says_where_it_leads_and_goes_alone() {
    let (_dir, router, up) = lived_in().await;
    own(&router, "/srv/key", "a key");
    link(&router, "/opt/key", "../srv/key");
    // the user's own name for one of the firmware's programs
    link(&router, "/usr/bin/ll", "../../bin/busybox");
    for (path, target) in [("/opt/key", "/srv/key"), ("/usr/bin/ll", "/bin/busybox")] {
        let row = found(&up, path).await;
        assert_eq!(
            (row.kind, row.target.as_deref()),
            (Kind::Link, Some(target))
        );
    }
    let picks = keep_all(&up).await.files.into_iter();
    let links = StartArgs {
        files: picks.filter(|p| p.kind == Kind::Link).collect(),
        ..StartArgs::default()
    };
    assert_eq!(up.start(links).await, Started::YES);
    begun(&router, 1).await;
    assert_eq!(list(&router), "/opt/key\n/usr/bin/ll\n");
    assert!(!kept(&up).await.contains("/srv/key"));
}

// ---- names

/// Each name, and others that a looser pattern would fit as well.
#[tokio::test]
async fn a_name_the_shell_would_split_or_fit_to_others_is_kept_alone() {
    for (name, others) in [
        ("a b", &["a-b", "a_b", "a", "b", "aab"][..]),
        ("a*b", &["ab", "axb", "a-*-b"]),
        ("a?b", &["axb", "ab"]),
        ("a[1]", &["a1", "a[", "a[2]"]),
        ("a[!x]", &["ay", "ax"]),
        ("a\\b", &["ab", "a\\\\b"]),
        ("a\\*b", &["a*b", "a\\xb", "axb"]),
        (
            "my [old] script*.sh",
            &["my old script.sh", "my-[old]-script*.sh"],
        ),
        ("#a", &["a"]),
        ("$HOME", &["root"]),
        ("{a,b}", &["a", "b"]),
        ("'a' \"b\"", &["a b"]),
        ("ü é", &["ü-é", "u e"]),
    ] {
        for folder in [false, true] {
            let (_dir, router, up) = checked().await;
            for one in others.iter().chain([&name]) {
                let path = format!("/srv/{one}");
                // a folder with nothing in it yet is one, too
                own(
                    &router,
                    &if folder { format!("{path}/f") } else { path },
                    "x",
                );
            }
            let before = kept(&up).await;
            let chosen = format!("/srv/{name}{}", if folder { "/" } else { "" });
            assert_eq!(up.start(keep(&[&chosen])).await, Started::YES, "{chosen}");
            begun(&router, 1).await;
            let after = kept(&up).await;
            let new: Vec<_> = after.difference(&before).collect();
            let file = if folder { format!("{chosen}f") } else { chosen };
            assert_eq!(new, [&file]);
        }
    }
}

/// A folder of such a name that isn't there yet when the upgrade starts
/// isn't kept by the one after it either.
#[tokio::test]
async fn a_name_made_later_isnt_kept_for_a_likeness() {
    let (_dir, router, up) = checked().await;
    own(&router, "/srv/a b", "x");
    assert_eq!(up.start(keep(&["/srv/a b"])).await, Started::YES);
    begun(&router, 1).await;
    own(&router, "/srv/a-b/film", "x");
    own(&router, "/srv/a/b", "x");
    assert!(
        kept(&up)
            .await
            .iter()
            .all(|p| !p.contains("film") && p != "/srv/a/b")
    );
}

#[tokio::test]
async fn a_name_the_list_cant_have_is_refused_before_anything_changes() {
    for name in ["a\nb", "a\tb", "a\rb", "a\u{7f}b", "\nb", "a\n"] {
        let (_dir, router, up) = lived_in().await;
        let path = format!("/srv/{name}");
        own(&router, &path, "x");
        assert_eq!(found(&up, &path).await.cant, Some(Cant::Name), "{name:?}");
        let (_, trials) = listings(&router);
        let both = keep(&["/bin/backup.sh", &path]);
        // sysupgrade's words are trimmed, and so is this
        refused(&router, &up, both, Code::Files, Some(path.trim())).await;
        assert_eq!(listings(&router).1, trials, "sysupgrade never saw it");
    }
}

#[tokio::test]
async fn a_folder_with_a_name_in_it_that_cant_come_is_refused() {
    let (_dir, router, up) = checked().await;
    own(&router, "/srv/mine/ok", "x");
    // the archive's list has a name to a line; anything else goes
    own(&router, "/srv/mine/tab\there*?", "x");
    assert_eq!(found(&up, "/srv/mine").await.cant, None);
    own(&router, "/srv/mine/deep/a\nb", "x");
    assert_eq!(found(&up, "/srv/mine").await.cant, Some(Cant::Name));
    let chosen = keep(&["/srv/mine/"]);
    refused(&router, &up, chosen, Code::Files, Some("/srv/mine")).await;
}

/// `[[:blank:]]` is a tab as well.
#[tokio::test]
async fn another_file_the_line_would_take_stops_it() {
    let (_dir, router, up) = checked().await;
    own(&router, "/srv/a b", "x");
    own(&router, "/srv/a\tb", "x");
    let chosen = keep(&["/srv/a b"]);
    refused(&router, &up, chosen, Code::Files, Some("/srv/a\tb")).await;
}

#[tokio::test]
async fn a_services_links_have_names_too() {
    let (_dir, router, up) = checked().await;
    own(&router, "/etc/init.d/my *", "START=99\n");
    link(&router, "/etc/rc.d/S99my *", "../init.d/my *");
    own(&router, "/etc/init.d/my-1", "START=99\n");
    link(&router, "/etc/rc.d/S99my-1", "../init.d/my-1");
    assert_eq!(up.start(keep(&["/etc/init.d/my *"])).await, Started::YES);
    begun(&router, 1).await;
    let kept = kept(&up).await;
    assert!(kept.contains("/etc/init.d/my *") && kept.contains("/etc/rc.d/S99my *"));
    assert!(!kept.iter().any(|p| p.contains("my-1")));

    let (_dir, router, up) = checked().await;
    own(&router, "/etc/init.d/mine", "START=99\n");
    link(&router, "/etc/rc.d/S99mine\nx", "../init.d/mine");
    let service = "/etc/init.d/mine";
    assert_eq!(found(&up, service).await.cant, Some(Cant::Name));
    refused(&router, &up, keep(&[service]), Code::Files, Some(service)).await;
}

// ---- folders

/// All that sysupgrade takes of a folder counts, whatever the page would
/// pass over elsewhere.
#[tokio::test]
async fn a_folder_counts_all_that_comes_with_it() {
    let (_dir, router, up) = lived_in().await;
    for path in [
        "a",
        "__pycache__/1.pyc",
        "x-opkg",
        "x.apk-new",
        "deep/er/y",
        "deep/usr/lib/opkg/z",
    ] {
        own(&router, &format!("/srv/mine/{path}"), "12");
    }
    link(&router, "/srv/mine/loop", "loop");
    link(&router, "/srv/mine/nothing", "/no/such");
    link(&router, "/srv/mine/busybox", "/bin/busybox");
    let row = found(&up, "/srv/mine").await;
    assert_eq!((row.files, row.cant), (9, None));
    assert_eq!(row.size, 6 * 2 + "loop/no/such/bin/busybox".len() as u64);
    let before = kept(&up).await;
    assert_eq!(up.start(keep(&["/srv/mine/"])).await, Started::YES);
    begun(&router, 1).await;
    let new = kept(&up).await.difference(&before).count();
    assert_eq!(new, 9);
}

#[tokio::test]
async fn a_folder_with_nothing_of_the_users_isnt_one() {
    let (_dir, router, up) = checked().await;
    stock(&router, "/bin/busybox");
    link(&router, "/usr/share/tools/gone", "/no/such");
    own(&router, "/usr/share/tools/__pycache__/x.pyc", "x");
    fs::create_dir_all(router.root().path("/rom/usr/share")).unwrap();
    assert_eq!(paths(&up).await, [""; 0]);
    own(&router, "/usr/share/tools/a", "x");
    assert_eq!(found(&up, "/usr/share/tools").await.files, 3);
}

#[tokio::test]
async fn a_huge_folder_is_counted_only_so_far() {
    let (_dir, router, up) = checked().await;
    let fill = |folder: &str, n: u32| {
        for i in 0..n {
            put(router.root(), &format!("/overlay/upper{folder}/{i}"), "").unwrap();
        }
    };
    fill("/opt/most", 2000);
    fill("/opt/docker", 2001);
    // folders count: a tree of nothing else is walked no further either
    for i in 0..2001 {
        let at = format!("/overlay/upper/opt/tree/{}/{i}", i % 7);
        fs::create_dir_all(router.root().path(at)).unwrap();
    }
    fill("/opt/tree/0/0", 1);
    let deep = format!("/overlay/upper/opt/deep{}", "/d".repeat(300));
    put(router.root(), &format!("{deep}/f"), "x").unwrap();
    let rows = listed(&up).await;
    let row = |path: &str| {
        let row = rows.iter().find(|r| r.path == path).unwrap();
        (row.files, row.cant)
    };
    assert_eq!(row("/opt/most"), (2000, None));
    assert_eq!(row("/opt/docker"), (2000, Some(Cant::Many)));
    assert_eq!(row("/opt/tree").1, Some(Cant::Many));
    assert_eq!(row("/opt/deep"), (1, None));
    let docker = keep(&["/opt/docker/"]);
    refused(&router, &up, docker, Code::Changed, Some("/opt/docker")).await;
    // one that's kept already isn't left behind, however big
    router.keeps(
        fs::read_dir(router.root().path("/overlay/upper/opt/docker"))
            .unwrap()
            .flat_map(|e| {
                format!("/opt/docker/{}\n", e.unwrap().file_name().display()).into_bytes()
            })
            .collect::<Vec<u8>>()
            .as_slice(),
    );
    assert!(!paths(&up).await.iter().any(|p| p == "/opt/docker"));
}

#[tokio::test]
async fn an_overlay_without_end_isnt_walked_to_it() {
    let (_dir, router, up) = checked().await;
    for i in 0..8001 {
        put(router.root(), &format!("/overlay/upper/srv/{i}"), "").unwrap();
    }
    let Behind { known, problem, .. } = up.files().await;
    assert!(!known);
    let problem = problem.unwrap();
    assert_eq!(problem.code, Code::Files);
    assert_eq!(problem.detail.unwrap(), "more than 8000 files");
}

/// The page shows 300; one more may be chosen by whoever knows it's there.
#[tokio::test]
async fn the_page_gets_300_and_the_number_of_the_rest() {
    let (_dir, router, up) = checked().await;
    for i in 0..300 {
        own(&router, &format!("/srv/{i:03}"), "");
    }
    let Behind { files, more, .. } = up.files().await;
    assert_eq!((files.len(), more), (300, 0));
    own(&router, "/srv/last", "x");
    let Behind { files, more, .. } = up.files().await;
    assert_eq!((files.len(), more), (300, 1));
    assert!(files.iter().all(|f| f.path != "/srv/last"));
    // one that was shown, and isn't any more, is no different
    own(&router, "/srv/!first", "x");
    let chosen = keep(&["/srv/299", "/srv/last"]);
    assert_eq!(up.start(chosen).await, Started::YES);
    begun(&router, 1).await;
    assert_eq!(list(&router), "/srv/299\n/srv/last\n");
}

// ---- what was chosen has changed

#[tokio::test]
async fn a_choice_that_is_something_else_by_now_is_asked_about_again() {
    type Change = fn(&Pretend);
    let changes: [(&str, Change); 7] = [
        ("/srv/file", |r| {
            gone(r, "/srv/file");
            own(r, "/srv/file/a", "x");
        }),
        ("/srv/folder", |r| {
            gone(r, "/srv/folder");
            own(r, "/srv/folder", "x");
        }),
        ("/srv/link", |r| {
            gone(r, "/srv/link");
            link(r, "/srv/link", "/etc/passwd");
        }),
        ("/srv/folder", |r| {
            put(r.root(), "/proc/mounts", "x /srv/folder ext4\n").unwrap();
        }),
        // it isn't in sight any more, but it's still in the overlay
        ("/srv/file", |r| {
            put(r.root(), "/proc/mounts", "x /srv ext4\n").unwrap();
            fs::remove_file(r.root().path("/srv/file")).unwrap();
        }),
        // a package has the folder now, and its files are shown one by one
        ("/srv/folder", |r| {
            let mut database = r.root().read_or_empty("/lib/apk/db/installed");
            database.push_str("\nP:new\nV:1\nF:srv/folder\nR:theirs\n");
            put(r.root(), "/lib/apk/db/installed", &database).unwrap();
        }),
        // a disk in it, not over it
        ("/srv/folder", |r| {
            put(r.root(), "/proc/mounts", "x /srv/folder/disk ext4\n").unwrap();
        }),
    ];
    for (i, (path, change)) in changes.into_iter().enumerate() {
        let (_dir, router, up) = lived_in().await;
        own(&router, "/srv/file", "x");
        own(&router, "/srv/folder/a", "x");
        own(&router, "/srv/folder/disk/b", "x");
        link(&router, "/srv/link", "/bin/busybox");
        // among others that are as they were
        let all = keep_all(&up).await;
        change(&router);
        refused(&router, &up, all, Code::Changed, Some(path)).await;
        assert_eq!(listings(&router).1, 0, "change {i}");
    }
}

#[tokio::test]
async fn only_what_an_upgrade_leaves_behind_can_be_chosen() {
    let (_dir, router, up) = lived_in().await;
    own(&router, "/etc/shadow", "root:x");
    stock(&router, "/etc/shadow");
    for path in [
        "/bin/busybox",
        "/etc/shadow",
        "/bin",
        "/bin/",
        "/",
        "",
        "bin/backup.sh",
        "/bin/../bin/backup.sh",
        "/bin/./backup.sh",
        "//bin/backup.sh",
        "/bin/backup.sh\n/etc/shadow",
        // even where there's nothing
        "/srv/../no/such",
        "no/such",
    ] {
        let mut chosen = keep(&["/bin/backup.sh"]);
        for kind in [Kind::File, Kind::Folder, Kind::Link, Kind::Service] {
            chosen.files.truncate(1);
            chosen.files.push(Pick {
                path: path.to_owned(),
                kind,
                target: None,
            });
            let start = up.start(chosen.clone()).await;
            if path.ends_with("shadow") && path.starts_with("/bin") {
                // a name that isn't there is gone, whatever it is
                assert_eq!(start, Started::YES);
                begun(&router, 1).await;
                assert_eq!(list(&router), "/bin/backup.sh\n");
                return;
            }
            assert_eq!(start, Started::no(Code::Changed), "{path:?} {kind:?}");
            assert_eq!(installs(&router), 0);
            assert!(!router.root().exists(LIST));
        }
    }
}

#[tokio::test]
async fn files_gone_or_kept_by_now_stop_nothing() {
    let (_dir, router, up) = lived_in().await;
    gone(&router, "/bin/other.sh");
    gone(&router, "/root/.ssh");
    let start = up
        .start(keep(&["/bin/other.sh", "/etc/config/app", "/root/.ssh/"]))
        .await;
    assert_eq!(start, Started::YES);
    begun(&router, 1).await;
    assert!(!router.root().exists(LIST));
}

/// Another tab uploaded another image, or chose other packages, while the
/// question was open.
#[tokio::test]
async fn only_what_was_reviewed_is_installed() {
    let (_dir, router, up) = downloaded(&["app"]).await;
    let sha = up.status().image.unwrap().sha256;
    let args = |image: &str, list: &[&str]| StartArgs {
        packages: Some(true),
        image: Some(image.to_owned()),
        names: Some(names(list)),
        ..StartArgs::default()
    };
    for args in [
        args(&"0".repeat(64), &["app"]),
        args("", &["app"]),
        args(&sha, &[]),
        args(&sha, &["stopped"]),
        args(&sha, &["app", "stopped"]),
    ] {
        assert_eq!(up.start(args).await, Started::no(Code::Changed));
        assert_eq!(up.status().stage, Stage::Downloaded);
    }
    // an image is one even when nothing else comes along
    let alone = StartArgs {
        image: Some("0".repeat(64)),
        keep: Some(false),
        ..StartArgs::default()
    };
    assert_eq!(up.start(alone).await, Started::no(Code::Changed));
    assert_eq!(installs(&router), 0);
    assert_eq!(up.start(args(&sha, &["app"])).await, Started::YES);
    begun(&router, 1).await;
}

/// A setting that changed for the first time just then isn't one the files'
/// lines took: it's looked at once more.
#[tokio::test]
async fn a_setting_changed_meanwhile_stops_nothing() {
    let (_dir, router, up) = lived_in().await;
    put(router.root(), "/etc/config/late", "x").unwrap();
    // from the second look on
    router.meanwhile("sysupgrade -l", |root| {
        put(root, LIST, "/etc/config/late\n").unwrap();
    });
    assert_eq!(up.start(keep(&["/bin/backup.sh"])).await, Started::YES);
    begun(&router, 1).await;
    assert_eq!(list(&router), "/etc/config/late\n/bin/backup.sh\n");
    assert_eq!(listings(&router).1, 2);
}

#[tokio::test]
async fn a_name_the_new_firmware_has_is_said() {
    let (_dir, router, up) = checked().await;
    fs::create_dir_all(router.root().path("/rom/usr/bin")).unwrap();
    own(&router, "/usr/bin/newtool", "mine");
    own(&router, "/usr/bin/tool", "mine");
    assert!(found(&up, "/usr/bin/newtool").await.replaces);
    assert!(!found(&up, "/usr/bin/tool").await.replaces);
    // it's the user's choice
    assert_eq!(up.start(keep(&["/usr/bin/newtool"])).await, Started::YES);
    begun(&router, 1).await;
    assert_eq!(list(&router), "/usr/bin/newtool\n");
}

// ---- an upgrade that doesn't happen

#[tokio::test]
async fn an_upgrade_that_doesnt_happen_leaves_the_list_as_it_was() {
    // sysupgrade refuses the image
    let (_dir, router, up) = lived_in().await;
    router.upgrade_ends(Output::failed(1, "no\n"));
    assert_eq!(up.start(keep(&["/bin/backup.sh"])).await, Started::YES);
    begun(&router, 1).await;
    let status = settled(&up).await;
    assert_eq!(status.problem.unwrap().code, Code::Flash);
    assert!(!router.root().exists(LIST));

    // with a list of the user's own, no line's end at its end
    for mode in [0o644, 0o600] {
        let (_dir, router, up) = lived_in().await;
        put(router.root(), LIST, "/etc/openvpn/").unwrap();
        let at = router.root().path(LIST);
        fs::set_permissions(&at, fs::Permissions::from_mode(mode)).unwrap();
        router.upgrade_ends(Output::failed(1, "no\n"));
        router.meanwhile("firmware.bin", |root| {
            let mode = fs::metadata(root.path(LIST)).unwrap().permissions().mode();
            put(root, "/mode", &format!("{:o}", mode & 0o7777)).unwrap();
        });
        assert_eq!(up.start(keep(&["/bin/backup.sh"])).await, Started::YES);
        begun(&router, 1).await;
        let _ = settled(&up).await;
        assert_eq!(list(&router), "/etc/openvpn/");
        let now = fs::metadata(&at).unwrap().permissions().mode() & 0o7777;
        assert_eq!(now, mode);
        // as private while the upgrade was under way
        assert_eq!(router.root().read_or_empty("/mode"), format!("{mode:o}"));
    }

    // the packages can't come along
    let (_dir, router, up) = downloaded(&["app"]).await;
    own(&router, "/srv/mine", "x");
    fs::remove_file(cache_file(router.root(), "app-").unwrap()).unwrap();
    let both = StartArgs {
        packages: Some(true),
        ..keep(&["/srv/mine"])
    };
    assert_eq!(up.start(both).await, Started::no(Code::Packages));
    assert!(!router.root().exists(LIST));
}

#[tokio::test]
async fn the_list_only_changes_once_everything_has_said_yes() {
    let (_dir, router, up) = downloaded(&["app"]).await;
    own(&router, "/srv/mine", "x");
    // sysupgrade is asked, and the parcel shown, before
    for step in ["-l +trial", "--bind"] {
        router.meanwhile(step, |root| assert!(!root.exists(LIST)));
    }
    let both = StartArgs {
        packages: Some(true),
        ..keep(&["/srv/mine"])
    };
    assert_eq!(up.start(both).await, Started::YES);
    begun(&router, 1).await;
    assert_eq!(list(&router), "/srv/mine\n");
    assert_eq!(listings(&router).1, 1);
}

#[tokio::test]
async fn a_list_changed_meanwhile_isnt_put_back() {
    let (_dir, router, up) = lived_in().await;
    router.upgrade_ends(Output::failed(1, "no\n"));
    router.meanwhile("firmware.bin", |root| {
        put(root, LIST, "/etc/theirs\n").unwrap();
    });
    assert_eq!(up.start(keep(&["/bin/backup.sh"])).await, Started::YES);
    begun(&router, 1).await;
    assert_eq!(settled(&up).await.problem.unwrap().code, Code::Flash);
    assert_eq!(list(&router), "/etc/theirs\n");
}

/// Edited while sysupgrade was asked about the other one.
#[tokio::test]
async fn a_list_changed_before_it_is_written_is_nobodys_to_overwrite() {
    let (_dir, router, up) = lived_in().await;
    put(router.root(), LIST, "/etc/mine\n").unwrap();
    router.meanwhile("-l +trial", |root| {
        put(root, LIST, "/etc/theirs\n").unwrap();
    });
    let start = up.start(keep(&["/bin/backup.sh"])).await;
    assert_eq!(start, Started::no(Code::Changed));
    assert_eq!(up.status().problem.unwrap().detail.unwrap(), LIST);
    assert_eq!(list(&router), "/etc/theirs\n");
    assert_eq!(installs(&router), 0);
}

#[tokio::test]
async fn a_list_that_isnt_a_plain_file_is_left_alone() {
    let (_dir, router, up) = lived_in().await;
    put(router.root(), "/etc/mine.conf", "/etc/openvpn/\n").unwrap();
    symlink("mine.conf", router.root().path(LIST)).unwrap();
    let start = up.start(keep(&["/bin/backup.sh"])).await;
    assert_eq!(start, Started::no(Code::Files));
    let problem = up.status().problem.unwrap();
    assert_eq!(
        problem.detail.unwrap(),
        format!("{LIST}: it isn't a plain file")
    );
    assert_eq!(
        router.root().link_target(LIST).unwrap(),
        std::path::Path::new("mine.conf")
    );
    assert_eq!(installs(&router), 0);
    // without files to put on it, it's nobody's business
    assert_eq!(up.start(StartArgs::default()).await, Started::YES);
}

#[tokio::test]
async fn a_list_that_cant_be_put_back_is_said() {
    let (_dir, router, up) = lived_in().await;
    put(router.root(), LIST, "/etc/openvpn/\n").unwrap();
    router.upgrade_ends(Output::failed(1, "no\n"));
    router.meanwhile("firmware.bin", |root| {
        fs::create_dir_all(root.full_marker(LIST)).unwrap();
    });
    assert_eq!(up.start(keep(&["/bin/backup.sh"])).await, Started::YES);
    begun(&router, 1).await;
    let status = settled(&up).await;
    assert_eq!(status.stage, Stage::Ready);
    let problem = status.problem.unwrap();
    assert_eq!(problem.code, Code::Unrestored);
    let detail = problem.detail.unwrap();
    assert!(detail.contains(&format!("{LIST}: ")), "{detail}");
    assert_eq!(list(&router), "/etc/openvpn/\n/bin/backup.sh\n");
}

#[tokio::test]
async fn a_list_that_cant_be_written_stops_the_upgrade() {
    for (full, packages) in [(LIST, false), (TRIAL, false), (LIST, true)] {
        let (_dir, router, up) = downloaded(&["app"]).await;
        own(&router, "/srv/mine", "x");
        fs::create_dir_all(router.root().full_marker(full)).unwrap();
        let args = StartArgs {
            packages: Some(packages),
            ..keep(&["/srv/mine"])
        };
        assert_eq!(up.start(args).await, Started::no(Code::Files));
        let detail = up.status().problem.unwrap().detail.unwrap();
        assert!(detail.starts_with(LIST), "{detail}");
        assert_eq!(installs(&router), 0);
        // nor is there a parcel in sight for anyone else
        let mounts = router.root().read_or_empty("/proc/mounts");
        assert!(!mounts.contains(carry::CARRIED), "{mounts}");
    }
}

#[tokio::test]
async fn erasing_keeps_no_files() {
    let (_dir, router, up) = lived_in().await;
    // and asks sysupgrade nothing it couldn't answer
    router.refuse(" -l", Err(ErrorKind::NotFound));
    let erase = StartArgs {
        keep: Some(false),
        ..keep(&["/bin/backup.sh"])
    };
    assert_eq!(up.start(erase).await, Started::YES);
    begun(&router, 1).await;
    assert!(!router.root().exists(LIST));
}

/// The caller's 60 seconds are over while sysupgrade still answers: one
/// upgrade starts, or none and everything is as it was.
#[tokio::test]
async fn a_caller_that_stops_waiting_gets_one_upgrade_or_none() {
    for (packages, damaged) in [(false, false), (true, false), (true, true)] {
        let (_dir, router, up) = downloaded(&["app"]).await;
        own(&router, "/srv/mine", "x");
        if damaged {
            fs::write(cache_file(router.root(), "app-2").unwrap(), "x").unwrap();
        }
        let args = StartArgs {
            packages: Some(packages),
            ..keep(&["/srv/mine"])
        };
        // the list with the files on it: the second question
        router.hold_up("/sbin/sysupgrade -l +trial", true);
        let call = tokio::time::timeout(Duration::from_millis(100), up.start(args.clone()));
        assert!(call.await.is_err());
        assert_eq!(up.status().stage, Stage::Starting);
        assert!(!router.root().exists(LIST));
        // pressed again, or looked at from another tab
        assert_eq!(up.start(args).await, Started::no(Code::Busy));
        let behind = up.files().await;
        assert_eq!(behind.problem.unwrap().code, Code::Busy);
        router.hold_up("/sbin/sysupgrade -l +trial", false);
        if damaged {
            let status = settled(&up).await;
            assert_eq!(status.stage, Stage::Downloaded);
            assert_eq!(status.problem.unwrap().code, Code::Packages);
            assert_eq!((installs(&router), list(&router).as_str()), (0, ""));
        } else {
            begun(&router, 1).await;
            assert_eq!(list(&router), "/srv/mine\n");
            assert_eq!(installs(&router), 1);
        }
    }
}

// ---- room

/// `/proc/meminfo` for so many bytes more than what's left alone.
fn memory(router: &Pretend, total: u64, available: u64) {
    let text = format!("MemTotal: {total} kB\nMemAvailable: {available} kB\n");
    put(router.root(), "/proc/meminfo", &text).unwrap();
}

#[tokio::test]
async fn too_much_doesnt_come_along() {
    let (_dir, router, up) = lived_in().await;
    own(&router, "/bin/backup.sh", &"x".repeat(600));
    own(&router, "/bin/other.sh", &"x".repeat(1025));
    gone(&router, "/root/.ssh/known_hosts");
    own(&router, "/root/.ssh/id_ed25519", &"x".repeat(600));
    // a kilobyte more than what's left alone
    memory(&router, 1_000_000, 65537);
    let room = up.files().await.room;
    assert!((700..1024).contains(&room.now), "{room:?}");
    assert!(room.start > 1 << 20 && room.storage > 1 << 20);
    assert_eq!(found(&up, "/bin/backup.sh").await.cant, None);
    assert_eq!(found(&up, "/bin/other.sh").await.cant, Some(Cant::Size));
    let big = keep(&["/bin/other.sh"]);
    refused(&router, &up, big, Code::Memory, Some("/bin/other.sh")).await;
    // each of the last two fits, both don't
    let both = keep(&["/bin/backup.sh", "/root/.ssh/"]);
    refused(&router, &up, both, Code::Memory, None).await;
    assert_eq!(up.start(keep(&["/root/.ssh/"])).await, Started::YES);
}

/// Each fits by itself: together they're more than the first start unpacks.
#[tokio::test]
async fn packages_and_files_share_the_room() {
    let (_dir, router, up) = downloaded(&["app"]).await;
    let both = || StartArgs {
        packages: Some(true),
        ..keep(&["/srv/mine"])
    };
    own(&router, "/srv/mine", &"x".repeat(1024));
    // 64 MB are left alone of half the memory: 2048 bytes, and the settings
    memory(&router, 131_076, 100_000);
    let room = up.files().await.room;
    assert_eq!(room.start, 2048 - "config app 'mine'\n".len() as u64);
    refused(&router, &up, both(), Code::Memory, None).await;
    // what the packages and their feeds' index leave is taken to the byte
    let cache = fs::read_dir(router.root().path(plan::CACHE)).unwrap();
    let parcel: u64 = cache.map(|e| e.unwrap().metadata().unwrap().len()).sum();
    assert!(parcel >= 1500);
    let left = usize::try_from(room.start - parcel).unwrap();
    own(&router, "/srv/mine", &"x".repeat(left + 1));
    refused(&router, &up, both(), Code::Memory, None).await;
    own(&router, "/srv/mine", &"x".repeat(left));
    assert_eq!(up.start(both()).await, Started::YES);
    begun(&router, 1).await;
    assert_eq!(list(&router), "/srv/mine\n");
}

/// It was small enough when it was looked at.
#[tokio::test]
async fn a_file_that_grows_is_measured_once_more() {
    let (_dir, router, up) = lived_in().await;
    memory(&router, 131_076, 100_000);
    router.meanwhile("-l +trial", |root| {
        put(root, "/bin/backup.sh", &"x".repeat(4096)).unwrap();
    });
    let chosen = keep(&["/bin/backup.sh"]);
    refused(&router, &up, chosen, Code::Memory, None).await;
}

/// One that goes between the two looks is on no list.
#[tokio::test]
async fn a_file_that_goes_meanwhile_leaves_no_line() {
    let (_dir, router, up) = lived_in().await;
    router.meanwhile("sysupgrade -l", |root| {
        for at in ["", "/overlay/upper"] {
            fs::remove_file(root.path(format!("{at}/bin/other.sh"))).unwrap_or(());
        }
    });
    let start = up.start(keep(&["/bin/other.sh", "/bin/backup.sh"])).await;
    assert_eq!(start, Started::YES);
    begun(&router, 1).await;
    assert_eq!(list(&router), "/bin/backup.sh\n");
}

/// The list of packages to offer again isn't worth an upgrade; files are.
#[tokio::test]
async fn a_reminder_without_room_stops_nothing() {
    let (_dir, router, up) = lived_in().await;
    let list_full = format!("{}/manifest.json", carry::CARRY);
    fs::create_dir_all(router.root().full_marker(list_full)).unwrap();
    assert_eq!(up.start(keep(&["/bin/backup.sh"])).await, Started::YES);
    begun(&router, 1).await;
    assert_eq!(list(&router), "/bin/backup.sh\n");
    let last = router.seen("/sbin/sysupgrade").pop().unwrap();
    assert!(!last.contains("+packages"), "{last}");
}

// ---- when nobody can tell

/// Every way sysupgrade's list can come back wrong, wherever it's asked for.
#[tokio::test]
async fn a_listing_that_isnt_whole_is_none() {
    let cut = Output {
        truncated: true,
        ..Output::ok("/etc/config/app\n")
    };
    let slow = Output {
        code: None,
        timed_out: true,
        ..Output::ok("/etc/config/app\n")
    };
    for (end, says) in [
        (Err(ErrorKind::NotFound), "entity not found"),
        (
            Ok(Output::failed(1, "No space left\n")),
            "sysupgrade -l: No space left",
        ),
        (Ok(slow), "sysupgrade -l: no answer"),
        (Ok(cut), "sysupgrade -l: too many files"),
        (Ok(Output::ok("")), "sysupgrade -l: nothing"),
        (Ok(Output::ok("\n")), "sysupgrade -l: nothing"),
    ] {
        // the page
        let (_dir, router, up) = checked().await;
        own(&router, "/srv/mine", "x");
        router.refuse(" -l", end.clone());
        let behind = up.files().await;
        let problem = behind.problem.clone().unwrap();
        assert_eq!((behind.known, behind.files.len()), (false, 0));
        assert_eq!(
            (problem.code, problem.detail.as_deref()),
            (Code::Listing, Some(says))
        );
        // the choice, and the packages by themselves
        refused(
            &router,
            &up,
            keep(&["/srv/mine"]),
            Code::Listing,
            Some(says),
        )
        .await;
        let (_dir, router, up) = downloaded(&["app"]).await;
        router.refuse(" -l", end.clone());
        refused(&router, &up, take(true), Code::Listing, Some(says)).await;
        // the question about the new list
        let (_dir, router, up) = checked().await;
        own(&router, "/srv/mine", "x");
        router.refuse("-l +trial", end.clone());
        refused(
            &router,
            &up,
            keep(&["/srv/mine"]),
            Code::Listing,
            Some(says),
        )
        .await;
        // an image looked at then has no packages to offer: there's no
        // telling what room they have
        router.relent();
        router.refuse(" -l", end);
        assert_eq!(up.check(CheckArgs::default()), Started::YES);
        let status = settled(&up).await;
        assert_eq!(status.problem.unwrap().code, Code::Listing);
        let plan = status.plan.unwrap();
        assert_eq!(plan.room, wire::Room::default());
        assert!(plan.packages.iter().all(|p| p.state != Fate::Ready));
        assert_eq!(up.download(&names(&["app"])), Started::no(Code::Missing));
        // and nothing at all to bring needs no list
        assert_eq!(up.start(StartArgs::default()).await, Started::YES);
        begun(&router, 1).await;
        assert!(!router.root().exists(LIST));
    }
}

/// A name in the old Latin-1 is one file, not any that looks like it.
#[tokio::test]
async fn a_kept_name_that_isnt_text_stays_what_it_is() {
    let (_dir, router, up) = lived_in().await;
    router.keeps(b"/etc/config/app\n/etc/crontabs/root\n/srv/caf\xe9\n/srv/caf\xe8\n");
    // what both would be read as
    own(&router, "/srv/caf\u{fffd}", "x");
    assert_eq!(found(&up, "/srv/caf\u{fffd}").await.cant, None);
    assert_eq!(up.start(keep(&["/srv/caf\u{fffd}"])).await, Started::YES);
    begun(&router, 1).await;
}

/// Linux only: the Mac's file system has no such names.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_name_that_isnt_text_is_shown_and_cant_come() {
    use std::os::unix::ffi::OsStrExt as _;
    let (_dir, router, up) = lived_in().await;
    let latin = |at: &str, name: &[u8]| {
        let at = router.root().path(at);
        fs::create_dir_all(&at).unwrap();
        fs::write(at.join(std::ffi::OsStr::from_bytes(name)), "x").unwrap();
    };
    for at in ["/srv", "/overlay/upper/srv"] {
        latin(at, b"caf\xe9");
        // in a folder it's no trouble: the folder's name is what's written
        latin(&format!("{at}/mine"), b"caf\xe9");
    }
    let row = found(&up, "/srv/caf\u{fffd}").await;
    assert_eq!(row.cant, Some(Cant::Name));
    let chosen = keep(&["/srv/caf\u{fffd}"]);
    refused(&router, &up, chosen, Code::Files, Some("/srv/caf\u{fffd}")).await;
    assert_eq!(found(&up, "/srv/mine").await.cant, None);
    assert_eq!(up.start(keep(&["/srv/mine/"])).await, Started::YES);
}

#[tokio::test]
async fn a_part_that_cant_be_read_isnt_an_empty_one() {
    let (_dir, router, up) = lived_in().await;
    own(&router, "/srv/mine/deep/a", "x");
    let at = router.root().path("/overlay/upper/srv/mine/deep");
    let mode = |m| fs::set_permissions(&at, fs::Permissions::from_mode(m)).unwrap();
    mode(0);
    // root reads everything
    let readable = fs::read_dir(&at).is_ok();
    let behind = up.files().await;
    mode(0o755);
    if !readable {
        assert!(!behind.known);
        let detail = behind.problem.unwrap().detail.unwrap();
        assert!(detail.starts_with("/srv/mine/deep: "), "{detail}");
    }
    assert!(up.files().await.known);
}

#[tokio::test]
async fn without_an_overlay_a_database_or_the_mounts_nobody_can_tell() {
    type Loss = fn(&Root);
    let losses: [(Loss, &str); 6] = [
        (
            |root| fs::remove_dir_all(root.path("/overlay/upper")).unwrap(),
            "no /overlay/upper",
        ),
        (
            |root| root.remove("/lib/apk/db/installed"),
            "/lib/apk/db/installed can't be read",
        ),
        (
            |root| put(root, "/lib/apk/db/installed", "").unwrap(),
            "/lib/apk/db/installed can't be read",
        ),
        (
            |root| put(root, "/lib/apk/db/installed", "nonsense\n").unwrap(),
            "/lib/apk/db/installed can't be read",
        ),
        // cut off in front, so whose file it is is lost
        (
            |root| put(root, "/lib/apk/db/installed", "P:x\nV:1\nR:tool\n").unwrap(),
            "/lib/apk/db/installed can't be read",
        ),
        (|root| root.remove("/proc/mounts"), "/proc/mounts: "),
    ];
    for (loss, says) in losses {
        let (_dir, router, up) = lived_in().await;
        loss(router.root());
        let behind = up.files().await;
        assert!(!behind.known);
        let problem = behind.problem.unwrap();
        assert_eq!(problem.code, Code::Files);
        let detail = problem.detail.unwrap();
        assert!(detail.starts_with(says), "{detail}");
        let chosen = keep(&["/bin/backup.sh"]);
        refused(&router, &up, chosen, Code::Files, Some(&detail)).await;
    }
}

#[tokio::test]
async fn mounts_are_read_as_the_kernel_writes_them() {
    let (_dir, router, up) = checked().await;
    own(&router, "/srv/a b\\c\\040d/disk/film", "x");
    own(&router, "/srv/a b\\c\\040d/note", "x");
    let at = router.root().path("/proc/mounts");
    let disk = b"/dev/sda1 /srv/a\\040b\\134c\\134040d/disk ext4\n";
    for (text, cant) in [
        (disk.to_vec(), Some(Cant::Disk)),
        // a name in Latin-1 on another line hides nothing
        (
            [b"x /mnt/caf\xe9 vfat\n", &disk[..]].concat(),
            Some(Cant::Disk),
        ),
        // read twice, it would be another folder's
        (
            b"/dev/sda1 /srv/a\\040b\\134c\\040d/disk ext4\n".to_vec(),
            None,
        ),
        // a tab, a line's end, and what isn't a code at all
        (
            b"x /srv/a\\011b y\nx /srv/a\\012b y\nx /srv/a\\04 y\nx /srv/\\999 y\nx\n\n".to_vec(),
            None,
        ),
    ] {
        fs::write(&at, text).unwrap();
        assert_eq!(found(&up, "/srv/a b\\c\\040d").await.cant, cant);
    }
}

/// Two tabs open the page at once: the router looks once, then once more.
#[tokio::test]
async fn one_look_at_a_time() {
    let (_dir, router, up) = lived_in().await;
    let before = listings(&router).0;
    router.hold_up("/sbin/sysupgrade -l", true);
    let tabs: Vec<_> = (0..3)
        .map(|_| {
            let up = Arc::clone(&up);
            tokio::spawn(async move { up.files().await })
        })
        .collect();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(listings(&router).0, before + 1);
    router.hold_up("/sbin/sysupgrade -l", false);
    for tab in tabs {
        assert!(tab.await.unwrap().known);
    }
}

#[test]
fn whose_a_file_is_by_apks_database() {
    let (files, dirs) = packaged(
        "P:base\nV:1\nF:\nR:init\nF:etc\nR:passwd\nF:usr/lib/x\nM:0:0:755\nR:y\na:0:0:755\n\nP:none\nV:1\n\nP:other\nF:opt\n",
    )
    .unwrap();
    let sorted = |set: std::collections::HashSet<String>| {
        let set: BTreeSet<String> = set.into_iter().collect();
        set.into_iter().collect::<Vec<_>>()
    };
    assert_eq!(sorted(files), ["/etc/passwd", "/init", "/usr/lib/x/y"]);
    assert_eq!(
        sorted(dirs),
        ["/etc", "/opt", "/usr", "/usr/lib", "/usr/lib/x"]
    );
    // a file in no folder: of this package, or the one before
    for text in [
        "P:a\nR:x\n",
        "P:a\nF:etc\nR:x\n\nP:b\nR:y\n",
        "F:etc\nR:x\n",
        "",
    ] {
        assert!(packaged(text).is_none(), "{text:?}");
    }
}

/// A file of the user's own beside a package's in the root itself.
#[tokio::test]
async fn a_packages_file_in_the_root_isnt_the_users() {
    let (_dir, router, up) = checked().await;
    let mut database = router.root().read_or_empty("/lib/apk/db/installed");
    database.push_str("\nP:rooted\nV:1\nF:\nR:theirs\n");
    put(router.root(), "/lib/apk/db/installed", &database).unwrap();
    own(&router, "/theirs", "x");
    own(&router, "/mine", "x");
    assert_eq!(paths(&up).await, ["/mine"]);
}
