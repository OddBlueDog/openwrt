//! The storage feature against a fixture tree: a USB drive (sda, with a
//! partition), a SATA disk (sdb), the router's eMMC (mmcblk0) and a virtual
//! disk (vda), as sysfs links them.

use std::os::unix::fs::symlink;
use std::path::Path;

use milkflint_core::SecretString;
use milkflint_sys::{Cmd, FakeRunner, Output, Root};
use milkflint_ubus::Status;
use serde_json::json;

use super::service::{Gate, Mounted, SMBPASSWD_CONF, Storage};
use super::*;

const USB: &str = "/sys/devices/pci0000:00/0000:00:03.0/usb2/2-1/2-1:1.0/host2/target2:0:0/2:0:0:0";
const SATA: &str = "/sys/devices/pci0000:00/0000:00:1f.2/ata1/host0/target0:0:0/0:0:0:0";
const EMMC: &str = "/sys/devices/platform/soc/11230000.mmc/mmc_host/mmc0/mmc0:0001";
const VIRTIO: &str = "/sys/devices/pci0000:00/0000:00:01.0/virtio0";

fn write(root: &Root, path: &str, text: &str) {
    let p = root.path(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn link(root: &Root, from: &str, to: &str) {
    let p = root.path(from);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    symlink(root.path(to), p).unwrap();
}

fn executable(root: &Root, path: &str) {
    use std::os::unix::fs::PermissionsExt;
    write(root, path, "#!/bin/sh\n");
    std::fs::set_permissions(root.path(path), std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A block device at `dev_dir/block/<disk>`, with partitions, linked from /sys/block and /sys/class/block.
fn disk(root: &Root, dev_dir: &str, name: &str, parts: &[&str], sectors: u64) {
    let d = format!("{dev_dir}/block/{name}");
    write(root, &format!("{d}/size"), &format!("{sectors}\n"));
    write(root, &format!("{d}/queue/logical_block_size"), "512\n");
    write(root, &format!("{dev_dir}/vendor"), "QEMU    \n");
    write(root, &format!("{dev_dir}/model"), "QEMU HARDDISK   \n");
    write(root, &format!("{dev_dir}/delete"), "");
    link(root, &format!("{d}/device"), dev_dir);
    link(root, &format!("/sys/block/{name}"), &d);
    link(root, &format!("/sys/class/block/{name}"), &d);
    for p in parts {
        write(root, &format!("{d}/{p}/partition"), "1\n");
        write(
            root,
            &format!("{d}/{p}/size"),
            &format!("{}\n", sectors - 2048),
        );
        link(root, &format!("/sys/class/block/{p}"), &format!("{d}/{p}"));
    }
}

fn fixture() -> (tempfile::TempDir, Root) {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::at(dir.path());
    disk(&root, USB, "sda", &["sda1"], 131_072);
    disk(&root, SATA, "sdb", &["sdb1"], 131_072);
    disk(&root, EMMC, "mmcblk0", &["mmcblk0p7"], 131_072);
    disk(&root, VIRTIO, "vda", &[], 131_072);
    write(
        &root,
        "/proc/mounts",
        "/dev/root /rom squashfs ro,relatime 0 0\n\
         /dev/sda1 /mnt/sda1 exfat rw,noatime 0 0\n\
         /dev/sdb1 /mnt/sdb1 ext4 rw,noatime 0 0\n",
    );
    for d in [
        "/mnt/sda1/Films/2024",
        "/mnt/sda1/Music",
        "/mnt/sda1/.Trash-0",
        "/mnt/sda1/$RECYCLE.BIN",
        "/mnt/sdb1/Secret",
        "/etc/samba",
        "/var/run/milkflint",
    ] {
        std::fs::create_dir_all(root.path(d)).unwrap();
    }
    write(&root, "/mnt/sda1/notes.txt", "x");
    // a link out of the drive, to the router's own files
    link(&root, "/mnt/sda1/escape", "/etc");
    write(
        &root,
        "/etc/passwd",
        "root:x:0:0:root:/root:/bin/ash\nnobody:*:65534:65534:nobody:/var:/bin/false\n",
    );
    write(&root, "/etc/shadow", "root:::0:99999:7:::\n");
    write(
        &root,
        "/etc/config/milkflint",
        "config storage 'storage'\n\toption sharing '1'\n\toption media '0'\n\toption account 'share'\n",
    );
    write(&root, "/proc/sys/kernel/hostname", "flint2\n");
    (dir, root)
}

fn storage(root: &Root, runner: FakeRunner) -> Storage<FakeRunner> {
    Storage {
        root: root.clone(),
        runner,
        gate: Gate::default(),
    }
}

const BLOCK_INFO: &str = "/dev/mmcblk0p7: UUID=\"1\" TYPE=\"squashfs\"\n\
    /dev/sda1: UUID=\"1234-ABCD\" LABEL=\"Photos\" VERSION=\"1.0\" TYPE=\"exfat\"\n\
    /dev/sdb1: UUID=\"x\" TYPE=\"ext4\"\n";

#[tokio::test]
async fn lists_usb_drives_only() {
    let (_dir, root) = fixture();
    let s = storage(
        &root,
        FakeRunner::new().answer("/sbin/block info", Output::ok(BLOCK_INFO)),
    );
    assert_eq!(
        s.disks(),
        ["sda"],
        "not the SATA disk, the eMMC or the virtual disk"
    );
    let d = s.drives().await;
    assert_eq!(d.len(), 1);
    assert_eq!(d[0]["device"], "sda1");
    assert_eq!(d[0]["disk"], "sda");
    assert_eq!(d[0]["name"], "Photos");
    assert_eq!(d[0]["vendor"], "QEMU");
    assert_eq!(d[0]["fs"], "exfat");
    assert_eq!(d[0]["mount"], "/mnt/sda1");
    assert_eq!(d[0]["readonly"], false);
    assert_eq!(d[0]["reason"], json!(null));
    assert_eq!(d[0]["size"], (131_072 - 2048) * 512);
    assert!(
        d[0]["used"].is_u64() && d[0]["free"].is_u64(),
        "statvfs of the mount"
    );
}

#[tokio::test]
async fn says_why_a_drive_is_read_only_or_unreadable() {
    let (_dir, root) = fixture();
    write(
        &root,
        "/proc/mounts",
        "/dev/sda1 /mnt/sda1 ntfs3 ro,noatime 0 0\n",
    );
    let s = storage(
        &root,
        FakeRunner::new().answer("/sbin/block info", Output::ok("/dev/sda1: TYPE=\"ntfs\"\n")),
    );
    let d = s.drives().await;
    assert_eq!(
        (d[0]["readonly"].clone(), d[0]["reason"].clone()),
        (json!(true), json!("windows"))
    );
    assert_eq!(
        d[0]["name"], "QEMU QEMU HARDDISK",
        "no label: the maker and model"
    );
    // a Mac's format, not mounted
    write(&root, "/proc/mounts", "");
    let s = storage(
        &root,
        FakeRunner::new().answer(
            "/sbin/block info",
            Output::ok("/dev/sda1: TYPE=\"hfsplus\"\n"),
        ),
    );
    let d = s.drives().await;
    assert_eq!(
        (d[0]["mount"].clone(), d[0]["reason"].clone()),
        (json!(null), json!("unknown"))
    );
    assert_eq!(d[0]["used"], json!(null));
}

#[tokio::test]
async fn folders_stay_on_the_drive() {
    let (_dir, root) = fixture();
    // a folder whose name a share's path couldn't hold (smb.conf reads it otherwise)
    for odd in [
        "/mnt/sda1/%U",
        "/mnt/sda1/back\\",
        "/mnt/sda1/Films/trailing ",
    ] {
        std::fs::create_dir_all(root.path(odd)).unwrap();
    }
    let s = storage(&root, FakeRunner::new());
    let ok = s.folders("/mnt/sda1").await.unwrap();
    assert_eq!(
        ok,
        json!({ "path": "/mnt/sda1", "folders": ["Films", "Music"] }),
        "not hidden ones, files, links, nor %U or back\\"
    );
    assert_eq!(
        s.folders("/mnt/sda1/Films").await.unwrap()["folders"],
        json!(["2024"])
    );
    for bad in [
        "/mnt/sda1/../../etc",
        "/mnt/sda1/escape",
        "/etc",
        "/etc/shadow",
        "/",
        "/mnt",
        "mnt/sda1",
        "",
        "/mnt/sdb1/Secret",
        "/mnt/sda1/missing",
        "/mnt/sda1/notes.txt",
        "/mnt/sda1/%U",
        "/mnt/sda1/back\\",
    ] {
        let e = s.folders(bad).await.unwrap_err();
        assert_eq!(e.status(), Status::InvalidArgument, "{bad}");
    }
}

#[tokio::test]
async fn the_password_goes_on_stdin_only() {
    let (_dir, root) = fixture();
    executable(&root, "/usr/bin/smbpasswd");
    let runner = FakeRunner::new().answer("/usr/bin/smbpasswd", Output::ok(""));
    let s = storage(&root, runner.clone());
    let pw = SecretString::new("correct horse battery".to_owned());
    assert_eq!(
        s.password(Some(&pw), None).await.unwrap(),
        json!({ "ok": true })
    );
    let seen = runner.seen();
    let expected = Cmd::new("/usr/bin/smbpasswd")
        .args(["-c", SMBPASSWD_CONF, "-s", "-a", "share"])
        .stdin(b"correct horse battery\ncorrect horse battery\n".to_vec())
        .timeout(Duration::from_secs(20));
    assert_eq!(seen[0], expected, "the password on stdin, twice");
    for c in &seen {
        assert!(
            !c.display().contains("horse"),
            "never in an argument: {}",
            c.display()
        );
        assert!(
            !format!("{c:?}").contains("horse"),
            "nor in a log of the command"
        );
    }
    let passwd = root.read_or_empty("/etc/passwd");
    assert!(passwd.contains("share:x:1000:65534:MilkFlint file sharing:/var:/bin/false"));
    assert!(root.read_or_empty("/etc/shadow").contains("share:*:"));
    assert!(
        root.read_or_empty(SMBPASSWD_CONF)
            .contains("passdb backend = smbpasswd")
    );

    // a new name: the old account stays until the settings that name the
    // new one are saved (a save that fails leaves the shares working)
    let runner = FakeRunner::new().answer(
        "/usr/bin/smbpasswd -c /var/run/milkflint/storage-smbpasswd.conf -s -a family",
        Output::ok(""),
    );
    let s = storage(&root, runner.clone());
    assert_eq!(
        s.password(Some(&pw), Some("family")).await.unwrap(),
        json!({ "ok": true })
    );
    let passwd = root.read_or_empty("/etc/passwd");
    assert!(
        passwd.contains("family:x:1001:") && passwd.contains("share:x:1000:"),
        "{passwd}"
    );
    assert!(
        runner.seen().iter().all(|c| !c.display().contains(" -x ")),
        "nothing removed from Samba"
    );
    assert_eq!(
        root.read_or_empty(service::NEW_ACCOUNT),
        "family",
        "the new name, kept by the prune until its settings are saved"
    );

    // the router's own users are never the account
    let s = storage(&root, FakeRunner::new());
    let r = s.password(Some(&pw), Some("root")).await.unwrap();
    assert_eq!(r["ok"], false);
    assert!(
        root.read_or_empty("/etc/passwd")
            .starts_with("root:x:0:0:root:/root:/bin/ash\n")
    );

    // what it refuses before anything runs
    let runner = FakeRunner::new();
    let s = storage(&root, runner.clone());
    for (p, a) in [
        ("short", None),
        ("two\nlines here", None),
        ("long enough", Some("Root")),
        ("long enough", Some("a b")),
    ] {
        let pw = SecretString::new(p.to_owned());
        assert_eq!(
            s.password(Some(&pw), a).await.unwrap_err().status(),
            Status::InvalidArgument
        );
    }
    assert_eq!(
        s.password(None, None).await.unwrap_err().status(),
        Status::InvalidArgument
    );
    assert_eq!(runner.seen(), []);
}

#[tokio::test]
async fn eject_touches_usb_drives_only() {
    let (_dir, root) = fixture();
    let runner = FakeRunner::new();
    let s = storage(&root, runner.clone());
    for bad in [
        Some("mmcblk0"),
        Some("mmcblk0p7"),
        Some("vda"),
        Some("sdb"),
        Some("sdb1"),
        Some("sdc"),
        Some("../sda"),
        Some("/dev/sda"),
        Some(""),
        None,
    ] {
        assert_eq!(
            s.eject(bad).await.unwrap_err().status(),
            Status::InvalidArgument,
            "{bad:?}"
        );
    }
    assert_eq!(runner.seen(), [], "nothing ran");

    // a USB drive the router runs from (extroot): refused
    write(&root, "/proc/mounts", "/dev/sda1 /overlay ext4 rw 0 0\n");
    let r = s.eject(Some("sda1")).await.unwrap();
    assert_eq!(r["ok"], false);
    write(&root, "/proc/mounts", "/dev/sda1 / ext4 rw 0 0\n");
    assert_eq!(s.eject(Some("sda")).await.unwrap()["ok"], false);
    assert!(
        runner
            .seen()
            .iter()
            .all(|c| c.display().starts_with("/usr/bin/logger")),
        "no umount"
    );
    assert_eq!(
        root.read_or_empty(format!("{USB}/delete")),
        "",
        "not removed"
    );
}

/// The fixture with sda1 unmounted: its mount point empty, as the kernel leaves it.
fn emptied(root: &Root) {
    std::fs::remove_dir_all(root.path("/mnt/sda1")).unwrap();
    std::fs::create_dir(root.path("/mnt/sda1")).unwrap();
}

#[tokio::test]
async fn safely_remove() {
    let (_dir, root) = fixture();
    emptied(&root);
    let runner = FakeRunner::new().answer("/bin/umount /mnt/sda1", Output::ok(""));
    let s = storage(&root, runner.clone());
    assert_eq!(s.eject(Some("sda1")).await.unwrap(), json!({ "ok": true }));
    assert_eq!(root.read_or_empty(format!("{USB}/delete")), "1");
    assert!(!root.exists("/mnt/sda1"), "its mount point went");
    assert_eq!(
        root.read_or_empty(format!("{SATA}/delete")),
        "",
        "the other disk left alone"
    );

    // busy, even with Samba and the media server stopped: left where it is
    let (_dir, root) = fixture();
    let runner = FakeRunner::new()
        .answer("/bin/umount /mnt/sda1", Output::failed(1, "busy"))
        .answer("/bin/umount /mnt/sda1", Output::failed(1, "busy"));
    let s = storage(&root, runner);
    let r = s.eject(Some("sda")).await.unwrap();
    assert_eq!(r["ok"], false);
    assert_eq!(root.read_or_empty(format!("{USB}/delete")), "");
}

#[tokio::test]
async fn mounts_by_itself() {
    let (_dir, root) = fixture();
    std::fs::remove_dir_all(root.path("/mnt/sda1")).unwrap();
    write(&root, "/proc/mounts", "");
    // at its file system's UUID, never with device files or setuid
    let runner = FakeRunner::new()
        .answer("/sbin/block info", Output::ok(BLOCK_INFO))
        .answer(
            "/bin/mount -t exfat -o noatime,nosuid,nodev /dev/sda1 /mnt/1234-ABCD",
            Output::ok(""),
        );
    let s = storage(&root, runner.clone());
    assert_eq!(s.mount_add("sda1").await, Mounted::Now);
    assert!(root.exists("/mnt/1234-ABCD"));
    std::fs::remove_dir(root.path("/mnt/1234-ABCD")).unwrap();
    // NTFS that Windows didn't finish with: read-only
    let runner = FakeRunner::new()
        .answer(
            "/sbin/block info",
            Output::ok("/dev/sda1: UUID=\"0123456789ABCDEF\" TYPE=\"ntfs\"\n"),
        )
        .answer(
            "/bin/mount -t ntfs3 -o noatime,nosuid,nodev /dev/sda1 /mnt/0123456789ABCDEF",
            Output::failed(255, "dirty"),
        )
        .answer(
            "/bin/mount -t ntfs3 -o ro,noatime,nosuid,nodev /dev/sda1 /mnt/0123456789ABCDEF",
            Output::ok(""),
        );
    let s = storage(&root, runner.clone());
    assert_eq!(s.mount_add("sda1").await, Mounted::Now);
    std::fs::remove_dir(root.path("/mnt/0123456789ABCDEF")).unwrap();
    // FAT names in UTF-8; a file system without a UUID at its device's name
    let runner = FakeRunner::new()
        .answer("/sbin/block info", Output::ok("/dev/sda1: TYPE=\"vfat\"\n"))
        .answer(
            "/bin/mount -t vfat -o noatime,nosuid,nodev,utf8 /dev/sda1 /mnt/sda1",
            Output::ok(""),
        );
    let s = storage(&root, runner.clone());
    assert_eq!(s.mount_add("sda1").await, Mounted::Now);
    std::fs::remove_dir(root.path("/mnt/sda1")).unwrap();
    // a folder with something in it where its UUID's would be (on the
    // router's own storage): left alone, the device's name used instead
    write(&root, "/mnt/1234-ABCD/kept.txt", "x");
    let runner = FakeRunner::new()
        .answer("/sbin/block info", Output::ok(BLOCK_INFO))
        .answer(
            "/bin/mount -t exfat -o noatime,nosuid,nodev /dev/sda1 /mnt/sda1",
            Output::ok(""),
        );
    let s = storage(&root, runner.clone());
    assert_eq!(s.mount_add("sda1").await, Mounted::Now);
    assert!(root.exists("/mnt/1234-ABCD/kept.txt"));
    std::fs::remove_dir_all(root.path("/mnt/1234-ABCD")).unwrap();
    std::fs::remove_dir(root.path("/mnt/sda1")).unwrap();
    // a mount that fails, and a format it doesn't read: no mount point left behind
    let runner = FakeRunner::new()
        .answer(
            "/sbin/block info",
            Output::ok("/dev/sda1: UUID=\"AB-CD\" TYPE=\"vfat\"\n"),
        )
        .answer("/bin/mount -t vfat", Output::failed(255, "bad"));
    let s = storage(&root, runner.clone());
    assert_eq!(s.mount_add("sda1").await, Mounted::Not);
    assert!(
        !root.exists("/mnt/AB-CD"),
        "nothing left for writes to land on the router's own storage"
    );
    let s = storage(
        &root,
        FakeRunner::new().answer(
            "/sbin/block info",
            Output::ok("/dev/sda1: TYPE=\"hfsplus\"\n"),
        ),
    );
    assert_eq!(s.mount_add("sda1").await, Mounted::Not);
    // never anything but a USB drive, nor a disk that has partitions
    let runner = FakeRunner::new();
    let s = storage(&root, runner.clone());
    for other in ["sdb1", "mmcblk0p7", "vda", "sda", "../sda1"] {
        assert_eq!(s.mount_add(other).await, Mounted::Not, "{other}");
    }
    assert_eq!(runner.seen(), []);
}

#[test]
fn leftover_mount_points_go() {
    let (_dir, root) = fixture();
    // a power cut left empty mount points on the router's own storage
    for d in ["/mnt/OLD-UUID", "/mnt/sdc1"] {
        std::fs::create_dir_all(root.path(d)).unwrap();
    }
    write(&root, "/mnt/someones/file.txt", "kept");
    link(&root, "/mnt/link", "/etc");
    let s = storage(&root, FakeRunner::new());
    s.clean_mnt();
    assert!(!root.exists("/mnt/OLD-UUID") && !root.exists("/mnt/sdc1"));
    assert!(
        root.exists("/mnt/someones/file.txt"),
        "never anything with data in it"
    );
    assert!(root.exists("/mnt/sda1/Films"), "nor a drive mounted there");
    assert!(
        root.path("/mnt/link").symlink_metadata().is_ok(),
        "nor a link"
    );
    assert!(root.exists("/etc/passwd"));
}

#[tokio::test]
async fn accounts_nothing_uses_go_after_the_save() {
    let (_dir, root) = fixture();
    executable(&root, "/usr/bin/smbpasswd");
    let mark = "MilkFlint file sharing:/var:/bin/false";
    write(
        &root,
        "/etc/passwd",
        &format!(
            "root:x:0:0:root:/root:/bin/ash\nshare:x:1000:65534:{mark}\n\
             family:x:1001:65534:{mark}\nkids:x:1002:65534:{mark}\nlast:x:1003:65534:{mark}\n\
             dnsmasq:x:453:453:dnsmasq:/var:/bin/false\n"
        ),
    );
    write(
        &root,
        "/etc/shadow",
        "root:::0:99999:7:::\nshare:*:0:0:99999:7:::\nfamily:*:0:0:99999:7:::\nkids:*:0:0:99999:7:::\nlast:*:0:0:99999:7:::\n",
    );
    // last's password was set just now: the settings naming it are being saved
    write(&root, service::NEW_ACCOUNT, "last");
    // the saved settings: family is the account, kids guards a share
    write(
        &root,
        "/etc/config/milkflint",
        "config storage 'storage'\n\toption sharing '1'\n\toption account 'family'\n",
    );
    write(
        &root,
        "/etc/config/samba4",
        "config samba\n\toption interface 'lan'\n\n\
         config sambashare\n\toption name 'A'\n\toption path '/mnt/sda1'\n\toption users 'kids'\n",
    );
    let runner = FakeRunner::new().answer(
        "/usr/bin/smbpasswd -c /var/run/milkflint/storage-smbpasswd.conf -x share",
        Output::ok(""),
    );
    let s = storage(&root, runner.clone());
    assert_eq!(s.prune_accounts().await, ["share"]);
    let passwd = root.read_or_empty("/etc/passwd");
    for kept in ["root:", "family:", "kids:", "last:", "dnsmasq:"] {
        assert!(passwd.contains(kept), "{kept} kept: {passwd}");
    }
    assert!(!passwd.contains("share:") && !root.read_or_empty("/etc/shadow").contains("share:"));
    assert!(
        runner
            .seen()
            .iter()
            .any(|c| c.display().ends_with("-x share"))
    );
    // nothing more to do the second time
    assert_eq!(s.prune_accounts().await, Vec::<String>::new());
    let mut err = Vec::new();
    assert_eq!(accounts_main(&[OsString::from("nonsense")], &mut err), 2);
}

#[tokio::test]
async fn a_hung_drive_keeps_one_thread_and_answers_at_once() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let gate = Gate::default();
    let ran = Arc::new(AtomicUsize::new(0));
    let r = Arc::clone(&ran);
    let started = std::time::Instant::now();
    // a read that doesn't come back in time
    let first = gate
        .run("/mnt/A", Duration::from_millis(100), move || {
            let _: usize = r.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(800));
        })
        .await;
    assert_eq!(first, None);
    assert!(
        started.elapsed() < Duration::from_millis(600),
        "not waited out"
    );
    // the same drive again while that one still waits: no answer at once, no new thread
    let r = Arc::clone(&ran);
    let second = gate
        .run("/mnt/A", Duration::from_secs(5), move || {
            let _: usize = r.fetch_add(1, Ordering::SeqCst);
        })
        .await;
    assert_eq!(second, None);
    assert!(started.elapsed() < Duration::from_millis(600));
    // another drive is read as usual
    assert_eq!(
        gate.run("/mnt/B", Duration::from_secs(5), || 7).await,
        Some(7)
    );
    // once the first read finished, the drive is read again
    tokio::time::sleep(Duration::from_millis(900)).await;
    let r = Arc::clone(&ran);
    let third = gate
        .run("/mnt/A", Duration::from_secs(5), move || {
            r.fetch_add(1, Ordering::SeqCst)
        })
        .await;
    assert_eq!(third, Some(1));
    assert_eq!(ran.load(Ordering::SeqCst), 2, "the second never ran");
}

#[tokio::test]
async fn the_media_server_reads_a_drive_mounted_while_it_runs() {
    let (_dir, root) = fixture();
    std::fs::remove_dir_all(root.path("/mnt/sda1")).unwrap();
    write(&root, "/proc/mounts", "");
    executable(&root, "/etc/init.d/minidlna");
    write(&root, "/var/run/minidlna/files.db", "db");
    write(
        &root,
        "/etc/config/milkflint",
        "config storage 'storage'\n\toption media '1'\n",
    );
    let runner = FakeRunner::new()
        .answer("/sbin/block info", Output::ok(BLOCK_INFO))
        .answer("/bin/mount -t exfat", Output::ok(""))
        .answer("/etc/init.d/minidlna running", Output::ok(""))
        .answer("/etc/init.d/minidlna running", Output::ok(""))
        .answer("/etc/init.d/minidlna stop", Output::ok(""))
        .answer("/etc/init.d/minidlna start", Output::ok(""));
    let s = storage(&root, runner.clone());
    let done = run_mount(&s, &MountCmd::Add("sda1".into())).await;
    assert_eq!(
        done,
        MountDone {
            ok: true,
            mounted: 1
        }
    );
    s.media_follows().await;
    let seen: Vec<String> = runner.seen().iter().map(Cmd::display).collect();
    assert!(
        seen.contains(&"/etc/init.d/minidlna start".to_owned()),
        "{seen:?}"
    );
    assert!(
        !root.exists("/var/run/minidlna/files.db"),
        "read again from the start"
    );
    // already mounted, or the media server off: nothing
    let again = run_mount(&s, &MountCmd::Add("sda1".into())).await;
    assert_eq!(again.mounted, 0, "{again:?}");
    write(
        &root,
        "/etc/config/milkflint",
        "config storage 'storage'\n\toption media '0'\n",
    );
    let runner = FakeRunner::new();
    let s = storage(&root, runner.clone());
    s.media_follows().await;
    assert_eq!(runner.seen(), []);
}

#[test]
fn tool_arguments() {
    let a = |v: &[&str]| mount_cmd(&v.iter().map(OsString::from).collect::<Vec<_>>());
    assert_eq!(a(&["add", "sda1"]), Some(MountCmd::Add("sda1".into())));
    assert_eq!(a(&["remove", "sdb"]), Some(MountCmd::Remove("sdb".into())));
    assert_eq!(a(&["all"]), Some(MountCmd::All));
    assert_eq!(a(&["unmount"]), Some(MountCmd::Unmount));
    assert_eq!(a(&[]), None);
    assert_eq!(a(&["add"]), None);
    assert_eq!(a(&["format", "sda"]), None);
    let mut err = Vec::new();
    assert_eq!(mount_main(&[OsString::from("nonsense")], &mut err), 2);
    assert!(String::from_utf8(err).unwrap().starts_with("usage: "));
}

#[tokio::test]
async fn the_object_answers() {
    use milkflint_ubus::Bus;
    use milkflint_ubus::testing::FakeUbusd;
    let (_dir, root) = fixture();
    executable(&root, "/usr/bin/smbpasswd");
    let fake = FakeUbusd::start().unwrap();
    let server = Bus::start_at(
        fake.path(),
        objects_with(
            root.clone(),
            FakeRunner::new().answer("/sbin/block info", Output::ok(BLOCK_INFO)),
        ),
    );
    server.connected(Duration::from_secs(5)).await.unwrap();
    let client = Bus::start_at(fake.path(), Vec::new());
    client.connected(Duration::from_secs(5)).await.unwrap();
    let st: Value = client
        .call("milkflint.storage", "status", &json!({}))
        .await
        .unwrap();
    assert_eq!(st["drives"][0]["device"], "sda1");
    assert_eq!(st["sharing"], json!({ "on": true, "running": false }));
    assert_eq!(st["media"], json!({ "on": false, "running": false }));
    assert_eq!(
        st["account"],
        json!({ "password_set": false, "name": "share" })
    );
    assert_eq!(
        st["addresses"],
        json!({ "ipv4": null, "hostname": "flint2" })
    );
    let f: Value = client
        .call(
            "milkflint.storage",
            "folders",
            &json!({ "path": "/mnt/sda1" }),
        )
        .await
        .unwrap();
    assert_eq!(f["folders"], json!(["Films", "Music"]));
    let bad: Result<Value, _> = client
        .call("milkflint.storage", "folders", &json!({ "path": "/etc" }))
        .await;
    assert_eq!(bad, Err(Status::InvalidArgument));
    let off: Value = client
        .call("milkflint.storage", "rescan", &json!({}))
        .await
        .unwrap();
    assert_eq!(off["ok"], false, "the media server is off");
    // nothing formats or erases a drive: no such method, for any device
    for device in ["sda", "mmcblk0"] {
        let none: Result<Value, _> = client
            .call(
                "milkflint.storage",
                "format",
                &json!({ "device": device, "label": "x" }),
            )
            .await;
        assert_eq!(none, Err(Status::MethodNotFound));
    }
    assert!(!root.exists("/dev/sda"), "and nothing written");
    assert!(Path::new(&root.path("/proc/mounts")).exists());
}
