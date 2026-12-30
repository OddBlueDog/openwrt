//! The storage feature against a fixture tree: a USB drive (sda, with a
//! partition), a SATA disk (sdb), the router's eMMC (mmcblk0) and a virtual
//! disk (vda), as sysfs links them.

use std::os::unix::fs::symlink;

use milkflint_core::SecretString;
use milkflint_core::fs::FileLock;
use milkflint_sys::{Cmd, FakeClock, FakeRunner, Lines, Output, RawLines, Root, SystemClock};
use milkflint_ubus::testing::Served;
use milkflint_ubus::{ArgType, Status};
use serde_json::json;

use super::service::{Gate, HOLD, SMBPASSWD_CONF, failed};
use super::*;
use crate::testing::NoWrites;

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

type Act = Box<dyn Fn(&str) + Send + Sync>;

/// A [`FakeRunner`] whose programs also do to the tree what they do to a
/// router, or what happens meanwhile: `act` is given each command's line.
struct Acting(FakeRunner, Act);

impl std::fmt::Debug for Acting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl Runner for Acting {
    async fn run(&self, cmd: Cmd) -> std::io::Result<Output> {
        (self.1)(&cmd.display());
        self.0.run(cmd).await
    }

    fn lines(&self, cmd: Cmd) -> std::io::Result<Lines> {
        self.0.lines(cmd)
    }

    fn raw_lines(&self, cmd: Cmd) -> std::io::Result<RawLines> {
        self.0.raw_lines(cmd)
    }

    fn start(&self, cmd: Cmd) -> std::io::Result<()> {
        self.0.start(cmd)
    }
}

fn acting(
    root: &Root,
    runner: &FakeRunner,
    act: impl Fn(&Root, &str) + Send + Sync + 'static,
) -> Storage<Acting> {
    let at = root.clone();
    let programs = Acting(runner.clone(), Box::new(move |line| act(&at, line)));
    Storage::new(Host::new(root.clone(), programs, SystemClock))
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

fn host(root: &Root, runner: FakeRunner) -> Host<FakeRunner> {
    Host::new(root.clone(), runner, SystemClock)
}

fn storage(root: &Root, runner: FakeRunner) -> Storage<FakeRunner> {
    Storage::new(host(root, runner))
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
    // the file system the tests are on: neither empty nor full
    for bytes in ["used", "free"] {
        assert!(d[0][bytes].as_u64() > Some(1 << 20), "{bytes}: {}", d[0]);
    }
    // one it can read, not mounted: nothing is said against it
    write(&root, "/proc/mounts", "");
    let s = storage(
        &root,
        FakeRunner::new().answer("/sbin/block info", Output::ok(BLOCK_INFO)),
    );
    let d = s.drives().await;
    assert_eq!(
        (&d[0]["mount"], &d[0]["reason"]),
        (&json!(null), &json!(null))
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
        root.read_line(service::NEW_ACCOUNT).as_deref(),
        Some("family"),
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
    let mut tried = runner.seen();
    tried.retain(|c| c.program() == "/bin/mount");
    assert_eq!(tried.len(), 1, "read-only is only for NTFS: {tried:?}");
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

#[tokio::test]
async fn a_mount_point_that_cant_be_made() {
    let (_dir, root) = fixture();
    std::fs::remove_dir_all(root.path("/mnt")).unwrap();
    write(&root, "/mnt", "a file where the folder goes");
    write(&root, "/proc/mounts", "");
    let runner = FakeRunner::new().answer("/sbin/block info", Output::ok(BLOCK_INFO));
    let s = storage(&root, runner.clone());
    assert_eq!(s.mount_add("sda1").await, Mounted::Not);
    let ran: Vec<String> = runner.seen().iter().map(Cmd::display).collect();
    assert!(!ran.iter().any(|c| c.contains("/bin/mount")), "{ran:?}");
}

/// A second USB drive, sdc, with a volume that can be mounted: what
/// `block info` says with it.
fn second_drive(root: &Root) -> String {
    let dev = USB
        .replace("usb2/2-1/2-1", "usb2/2-2/2-2")
        .replace("host2", "host3");
    disk(root, &dev, "sdc", &["sdc1"], 131_072);
    format!("{BLOCK_INFO}/dev/sdc1: UUID=\"5678-EF01\" TYPE=\"vfat\"\n")
}

/// It's written out for minutes first, and is told to power down after
/// that: nothing of it may be mounted meanwhile.
#[tokio::test(start_paused = true)]
async fn mounting_waits_for_safely_remove() {
    let (_dir, root) = fixture();
    emptied(&root);
    let info = second_drive(&root);
    let runner = FakeRunner::new()
        .answer("/sbin/block info", Output::ok(info.clone()))
        .answer("/sbin/block info", Output::ok(info))
        .answer("/bin/mount", Output::ok(""))
        .answer("/bin/mount", Output::ok(""));
    let slow = Hanging(runner.clone(), "/bin/umount /mnt/sda1");
    let s = Storage::new(Host::new(root.clone(), slow, SystemClock));
    let begun = tokio::time::Instant::now();
    let add = |name: &str| MountCmd::Add(name.to_owned());
    let (removed, ()) = tokio::join!(s.eject(Some("sda")), async {
        // the kernel takes it out of its table before writing it out
        write(&root, "/proc/mounts", "");
        assert!(mount(&s, &add("sdc1")).await, "another drive");
        assert_eq!(begun.elapsed(), Duration::ZERO, "at once");
        assert!(!mount(&s, &add("sda1")).await, "not the one that's going");
        assert!(begun.elapsed() < Duration::from_secs(15), "nor for long");
    });
    assert_eq!(removed.unwrap(), service::done());
    let mounted = |runner: &FakeRunner| -> Vec<String> {
        let seen = runner.seen().iter().map(Cmd::display).collect::<Vec<_>>();
        let of = |c: &String| Some(c.strip_prefix("/bin/mount ")?.split(' ').nth(4)?.to_owned());
        seen.iter().filter_map(of).collect()
    };
    assert_eq!(mounted(&runner), ["/dev/sdc1"]);
    // plugged in again
    let runner = FakeRunner::new()
        .answer("/sbin/block info", Output::ok(BLOCK_INFO))
        .answer("/bin/mount", Output::ok(""));
    assert!(mount(&storage(&root, runner.clone()), &add("sda1")).await);
    assert_eq!(mounted(&runner), ["/dev/sda1"]);
}

/// A `mount` that waits for a broken drive can't even be killed.
#[tokio::test(start_paused = true)]
async fn a_mount_that_never_ends_keeps_no_other_drive_out() {
    let (_dir, root) = fixture();
    write(&root, "/proc/mounts", "");
    root.mkdir_all("/mnt/its-mount-point");
    let runner = || {
        FakeRunner::new()
            .answer("/sbin/block info", Output::ok(BLOCK_INFO))
            .answer("/bin/mount", Output::ok(""))
    };
    let other = FileLock::acquire(&root.path(service::MOUNT_LOCK)).unwrap();
    let s = storage(&root, runner());
    let all = tokio::time::timeout(Duration::from_secs(15), mount(&s, &MountCmd::All));
    assert_eq!(all.await, Ok(true));
    assert!(root.exists("/mnt/1234-ABCD"), "mounted");
    assert!(root.exists("/mnt/its-mount-point"), "about to be used");
    drop(other);
    assert!(mount(&storage(&root, runner()), &MountCmd::All).await);
    assert!(!root.exists("/mnt/its-mount-point"), "nobody's");
}

#[tokio::test]
async fn an_account_name_that_cant_be_one_is_the_usual_one() {
    let (_dir, root) = fixture();
    let odd = "config storage 'storage'\n\toption account '../Root'\n";
    write(&root, "/etc/config/milkflint", odd);
    let served = Served::new(objects_with(host(&root, FakeRunner::new())))
        .await
        .unwrap();
    let status = served.call("milkflint.storage", "status", json!({})).await;
    assert_eq!(status.unwrap()["account"]["name"], "share");
}

#[tokio::test]
async fn none_mounted_while_theyre_held() {
    let (_dir, root) = fixture();
    write(&root, "/proc/mounts", "");
    write(&root, HOLD, "");
    let runner = FakeRunner::new();
    let s = storage(&root, runner.clone());
    assert_eq!(s.mount_add("sda1").await, Mounted::Not, "plugged in now");
    assert_eq!(s.mount_all(true).await, 0, "or before");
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
    std::fs::remove_dir(root.path("/mnt/sdb1/Secret")).unwrap();
    let s = storage(&root, FakeRunner::new());
    s.clean_mnt();
    assert!(!root.exists("/mnt/OLD-UUID") && !root.exists("/mnt/sdc1"));
    assert!(
        root.exists("/mnt/someones/file.txt"),
        "never anything with data in it"
    );
    assert!(root.exists("/mnt/sda1/Films"), "nor a drive mounted there");
    assert!(root.exists("/mnt/sdb1"), "nor an empty one");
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
             guests:x:1004:65534:{mark}\naunt:x:1005:65534:{mark}\n\
             dnsmasq:x:453:453:dnsmasq:/var:/bin/false\n"
        ),
    );
    write(
        &root,
        "/etc/shadow",
        "root:::0:99999:7:::\nshare:*:0:0:99999:7:::\nfamily:*:0:0:99999:7:::\nkids:*:0:0:99999:7:::\nlast:*:0:0:99999:7:::\n",
    );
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
         config sambashare\n\toption name 'A'\n\toption path '/mnt/sda1'\n\toption users 'kids'\n\n\
         config sambashare\n\toption name 'B'\n\toption path '/mnt/sdb1'\n\tlist users 'guests'\n\tlist users 'aunt'\n",
    );
    let runner = FakeRunner::new()
        .answer(
            "/usr/bin/smbpasswd -c /var/run/milkflint/storage-smbpasswd.conf -s -a last",
            Output::ok(""),
        )
        .answer(
            "/usr/bin/smbpasswd -c /var/run/milkflint/storage-smbpasswd.conf -x share",
            Output::ok(""),
        );
    let clock = FakeClock::new(1_700_000_000);
    let s = Storage::new(Host::new(root.clone(), runner.clone(), clock.clone()));
    // last's password was set just now: the settings naming it are being
    // saved. NTP puts the clock right meanwhile, one way or the other.
    let pw = SecretString::new("correct horse battery".to_owned());
    let set = s.password(Some(&pw), Some("last")).await;
    assert_eq!(set.unwrap(), service::done());
    clock.set_wall(1_800_000_000);
    assert_eq!(s.prune_accounts().await, ["share"]);
    let passwd = root.read_or_empty("/etc/passwd");
    for kept in [
        "root:", "family:", "kids:", "guests:", "aunt:", "last:", "dnsmasq:",
    ] {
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
    clock.set_wall(1_600_000_000);
    clock.advance(Duration::from_secs(599));
    assert_eq!(s.prune_accounts().await, Vec::<String>::new());
    // last's name was never saved
    clock.advance(Duration::from_secs(1));
    assert_eq!(s.prune_accounts().await, ["last"]);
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
    assert!(mount(&s, &MountCmd::Add("sda1".into())).await);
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
    let before = runner.seen().len();
    write(
        &root,
        "/proc/mounts",
        "/dev/sda1 /mnt/1234-ABCD exfat rw 0 0\n",
    );
    assert!(mount(&s, &MountCmd::Add("sda1".into())).await);
    assert_eq!(runner.seen().len(), before);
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
    let (_dir, root) = fixture();
    executable(&root, "/usr/bin/smbpasswd");
    // what netifd and procd say, with samba4 up and minidlna stopped
    let others = [
        ("network.interface.lan", "status", json!({ "ipv4-address": [{ "address": "192.168.1.1", "mask": 24 }] })),
        ("service", "list", json!({
            "samba4": { "instances": { "smbd": { "running": false }, "nmbd": { "running": true } } },
            "minidlna": { "instances": { "x": { "running": false } } },
        })),
    ]
    .map(|(object, method, reply)| {
        Object::new(object).method(method, &[("name", ArgType::String)], move |_, _: Value| {
            let reply = reply.clone();
            async move { Ok::<Value, HandlerError>(reply) }
        })
    });
    let runner = FakeRunner::new().answer("/sbin/block info", Output::ok(BLOCK_INFO));
    let mut all = objects_with(host(&root, runner));
    all.extend(others);
    let served = Served::new(all).await.unwrap();
    let call = |method, args| served.call("milkflint.storage", method, args);

    let st = call("status", json!({})).await.unwrap();
    assert_eq!(st["drives"][0]["device"], "sda1");
    assert_eq!(st["sharing"], json!({ "on": true, "running": true }));
    assert_eq!(st["media"], json!({ "on": false, "running": false }));
    assert_eq!(
        st["account"],
        json!({ "password_set": false, "name": "share" })
    );
    assert_eq!(
        st["addresses"],
        json!({ "ipv4": "192.168.1.1", "hostname": "flint2" })
    );
    let f = call("folders", json!({ "path": "/mnt/sda1" }))
        .await
        .unwrap();
    assert_eq!(f["folders"], json!(["Films", "Music"]));
    let bad = Err(Status::InvalidArgument);
    assert_eq!(call("folders", json!({ "path": "/etc" })).await, bad);
    assert_eq!(call("folders", json!({})).await, bad);
    assert_eq!(call("password", json!({ "account": "x" })).await, bad);
    assert_eq!(call("eject", json!({ "device": "mmcblk0" })).await, bad);
    let off = call("rescan", json!({})).await.unwrap();
    assert_eq!(off["ok"], false, "the media server is off");
    // nothing formats or erases a drive: no such method, for any device
    let real = objects();
    assert_eq!(real[0].method_names().count(), 5);
    let format = call("format", json!({ "device": "sda", "label": "x" }));
    assert_eq!(format.await, Err(Status::MethodNotFound));
    assert!(!root.exists("/dev/sda"), "and nothing written");
}

/// An account of this feature's own, in `/etc/passwd`.
fn account(name: &str, uid: u32) -> String {
    format!("{name}:x:{uid}:65534:MilkFlint file sharing:/var:/bin/false\n")
}

#[tokio::test]
async fn an_accounts_file_that_cant_be_read_is_never_written() {
    let pw = SecretString::new("correct horse battery".to_owned());
    // a comment in Latin-1, which somebody's own account can have
    let odd = b"root:x:0:0:root:/root:/bin/ash\nrene:x:1005:100:Ren\xe9:/home/rene:/bin/ash\n";
    for file in ["/etc/passwd", "/etc/shadow"] {
        let (_dir, root) = fixture();
        executable(&root, "/usr/bin/smbpasswd");
        std::fs::write(root.path(file), odd).unwrap();
        let other = |f: &str| std::fs::read(root.path(f)).unwrap();
        let before = (other("/etc/passwd"), other("/etc/shadow"));
        let s = storage(&root, FakeRunner::new());
        let said = s.password(Some(&pw), None).await.unwrap();
        let after = (other("/etc/passwd"), other("/etc/shadow"));
        assert_eq!(after, before, "{file}");
        assert_eq!(said, failed("Couldn’t add the account."));

        // nor when an account nothing uses is removed
        if file == "/etc/shadow" {
            write(
                &root,
                "/etc/passwd",
                &format!("root:x:0:0::/:/bin/ash\n{}", account("old", 1000)),
            );
            let before = (other("/etc/passwd"), other("/etc/shadow"));
            assert_eq!(s.prune_accounts().await, Vec::<String>::new());
            assert_eq!((other("/etc/passwd"), other("/etc/shadow")), before);
        }
    }
}

#[tokio::test]
async fn an_account_is_made_only_beside_the_routers_own() {
    let (_dir, root) = fixture();
    executable(&root, "/usr/bin/smbpasswd");
    let pw = SecretString::new("correct horse battery".to_owned());
    root.remove("/etc/shadow");
    let s = storage(&root, FakeRunner::new());
    let said = s.password(Some(&pw), None).await.unwrap();
    assert_eq!(said, failed("Couldn’t add the account."));
    assert!(!root.exists("/etc/shadow"));
}

#[tokio::test]
async fn no_account_goes_when_the_settings_cant_be_read() {
    for (file, text) in [
        (
            "/etc/config/samba4",
            "config sambashare\n\toption users 'kids\n",
        ),
        (
            "/etc/config/milkflint",
            "config storage 'storage'\n\toption account 'kids\n",
        ),
    ] {
        let (_dir, root) = fixture();
        root.mkdir_all("/var/lock");
        write(&root, "/etc/passwd", &account("kids", 1000));
        write(&root, file, text);
        let s = storage(&root, FakeRunner::new());
        assert_eq!(s.prune_accounts().await, Vec::<String>::new(), "{file}");
        assert!(
            root.read_or_empty("/etc/passwd").starts_with("kids:"),
            "{file}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn why_a_password_isnt_set() {
    let pw = SecretString::new("correct horse battery".to_owned());
    let said = async |prepare: fn(&Root) -> Option<NoWrites>, runner: FakeRunner| {
        let (_dir, root) = fixture();
        executable(&root, "/usr/bin/smbpasswd");
        let _held = prepare(&root);
        let reply = storage(&root, runner).password(Some(&pw), None).await;
        reply.unwrap()["error"].as_str().unwrap().to_owned()
    };
    let none = FakeRunner::new;
    let refused = none().answer("/usr/bin/smbpasswd", Output::failed(1, "no"));
    assert_eq!(
        said(|_| None, refused).await,
        "Samba didn’t take the password."
    );
    let gone = said(
        |root| {
            root.remove("/usr/bin/smbpasswd");
            None
        },
        none(),
    );
    assert_eq!(gone.await, "File sharing isn’t installed in this firmware.");
    let full = said(|root| Some(NoWrites::to(root, "/etc/shadow")), none());
    assert_eq!(full.await, "Couldn’t add the account.");
    let full = said(|root| Some(NoWrites::to(root, SMBPASSWD_CONF)), none());
    assert_eq!(full.await, "Couldn’t prepare Samba’s settings.");
    let locked = said(
        |root| {
            // a folder where the lock should be: it can't be taken
            root.mkdir_all(service::ACCOUNTS_LOCK);
            None
        },
        none(),
    );
    assert_eq!(
        locked.await,
        "The router’s accounts are busy: try again in a moment."
    );
    let locked = said(
        |root| {
            root.mkdir_all("/var/lock/passwd");
            None
        },
        none(),
    );
    assert_eq!(locked.await, "The router’s accounts are busy.");
}

#[tokio::test(start_paused = true)]
async fn accounts_stay_while_theyre_in_use_or_cant_be_changed() {
    let (_dir, root) = fixture();
    root.mkdir_all("/var/lock");
    write(&root, "/etc/passwd", &account("old", 1000));
    let runner = FakeRunner::new();
    let s = storage(&root, runner.clone());
    let nobody: [String; 0] = [];
    let lock = FileLock::acquire(&root.path(service::ACCOUNTS_LOCK)).unwrap();
    assert_eq!(s.prune_accounts().await, nobody);
    drop(lock);
    let full = NoWrites::to(&root, "/etc/passwd");
    assert_eq!(s.prune_accounts().await, nobody);
    drop(full);
    assert_eq!(s.prune_accounts().await, ["old"]);
    // Samba isn't installed: there's no password of its own to remove
    let seen = runner.seen();
    assert!(!seen.iter().any(|c| c.program() == "/usr/bin/smbpasswd"));
}

/// A package's script that adds a user holds the accounts' own lock.
#[tokio::test(start_paused = true)]
async fn accounts_another_program_is_changing_are_left_alone() {
    let (_dir, root) = fixture();
    executable(&root, "/usr/bin/smbpasswd");
    let (passwd, shadow) = model::with_account(
        "root:x:0:0:root:/root:/bin/ash\n",
        "root:::0:99999:7:::\n",
        "old",
        1000,
    );
    write(&root, "/etc/passwd", &passwd);
    write(&root, "/etc/shadow", &shadow);
    write(&root, "/etc/config/samba4", "");
    root.mkdir_all("/var/lock");
    let _held = FileLock::acquire(&root.path("/var/lock/passwd")).unwrap();
    let s = storage(&root, FakeRunner::new());
    let pw = SecretString::new("long enough".to_owned());
    assert_eq!(
        s.password(Some(&pw), None).await.unwrap(),
        failed("The router’s accounts are busy.")
    );
    assert_eq!(s.prune_accounts().await, Vec::<String>::new());
    assert_eq!(root.read_or_empty("/etc/passwd"), passwd);
}

#[tokio::test(start_paused = true)]
async fn why_a_drive_stays() {
    let said = async |prepare: fn(&Root), runner: FakeRunner| {
        let (_dir, root) = fixture();
        prepare(&root);
        let s = storage(&root, runner.clone());
        let reply = s.eject(Some("sda")).await.unwrap();
        let seen: Vec<String> = runner.seen().iter().map(Cmd::display).collect();
        (reply["error"].as_str().map(str::to_owned), seen)
    };
    let (why, seen) = said(
        |root| {
            write(
                root,
                "/proc/swaps",
                "Filename Type\n/dev/sda1 partition 1 0 -2\n",
            );
        },
        FakeRunner::new(),
    )
    .await;
    assert_eq!(
        why.as_deref(),
        Some("The router uses this drive as swap, so it stays.")
    );
    assert_eq!(seen, Vec::<String>::new());
    let (why, _) = said(|root| root.mkdir_all(service::LOCK), FakeRunner::new()).await;
    assert_eq!(
        why.as_deref(),
        Some("The drive is busy: try again in a moment.")
    );
    // a volume of it is just being mounted
    let (why, seen) = said(
        |root| root.mkdir_all("/var/run/milkflint/storage-drive-sda.lock"),
        FakeRunner::new(),
    )
    .await;
    assert_eq!(
        why.as_deref(),
        Some("The drive is busy: try again in a moment.")
    );
    assert_eq!(seen, Vec::<String>::new());
    // nothing to power it down with
    let (why, _) = said(
        |root| root.remove(format!("{USB}/delete")),
        FakeRunner::new().answer("/bin/umount", Output::ok("")),
    )
    .await;
    assert_eq!(
        why.as_deref(),
        Some("Unmounted, but it couldn’t be powered down: unplug it now.")
    );
    // Samba had a file open on it: stopped for a moment, and back
    let (why, seen) = said(
        |root| {
            executable(root, "/etc/init.d/samba4");
            executable(root, "/etc/init.d/minidlna");
            // swap somewhere else is no reason to stay
            write(
                root,
                "/proc/swaps",
                "Filename Type\n/dev/zram0 partition 1 0 100\n",
            );
        },
        FakeRunner::new()
            .answer("/bin/umount", Output::failed(1, "busy"))
            .answer("/etc/init.d/samba4 running", Output::ok(""))
            .answer("/etc/init.d/samba4 stop", Output::ok(""))
            .answer("/etc/init.d/minidlna running", Output::failed(1, ""))
            .answer("/bin/umount", Output::ok(""))
            .answer("/etc/init.d/samba4 start", Output::ok("")),
    )
    .await;
    assert_eq!(why, None);
    assert_eq!(
        seen,
        [
            "/bin/umount /mnt/sda1",
            "/etc/init.d/samba4 running",
            "/etc/init.d/samba4 stop",
            "/etc/init.d/minidlna running",
            "/bin/umount /mnt/sda1",
            "/etc/init.d/samba4 start",
            "/usr/bin/logger -t milkflint-storage sda removed safely",
        ]
    );
}

/// Its data took longer to write than the program had, which got there all
/// the same.
#[tokio::test]
async fn a_slow_drive_that_was_unmounted_is_removed() {
    let (_dir, root) = fixture();
    emptied(&root);
    let runner = FakeRunner::new().answer("/bin/umount", Output::failed(1, ""));
    let s = acting(&root, &runner, |root, line| {
        if line.starts_with("/bin/umount") {
            write(root, "/proc/mounts", "");
        }
    });
    assert_eq!(s.eject(Some("sda")).await.unwrap(), service::done());
    let seen: Vec<String> = runner.seen().iter().map(Cmd::display).collect();
    assert_eq!(
        seen,
        [
            "/bin/umount /mnt/sda1",
            "/usr/bin/logger -t milkflint-storage sda removed safely"
        ]
    );
    assert!(!root.exists("/mnt/sda1"));
    assert_eq!(root.read_or_empty(format!("{USB}/delete")), "1");
}

/// Samba would write to the router's own storage in a mount point left
/// behind.
#[tokio::test]
async fn no_mount_point_stays_without_its_drive() {
    let (_dir, root) = fixture();
    emptied(&root);
    write(&root, &format!("{USB}/block/sda/sda2/partition"), "2\n");
    root.mkdir_all("/mnt/two");
    executable(&root, "/etc/init.d/samba4");
    write(
        &root,
        "/proc/mounts",
        "/dev/sda1 /mnt/sda1 exfat rw 0 0\n/dev/sda2 /mnt/two exfat rw 0 0\n",
    );
    let runner = FakeRunner::new()
        .answer("/bin/umount /mnt/sda1", Output::failed(1, "busy"))
        .answer("/bin/umount /mnt/two", Output::failed(1, "busy"))
        .answer("/etc/init.d/samba4 running", Output::ok(""))
        .answer("/etc/init.d/samba4 stop", Output::ok(""))
        .answer("/bin/umount /mnt/sda1", Output::ok(""))
        .answer("/bin/umount /mnt/two", Output::failed(1, "busy"))
        .answer("/etc/init.d/samba4 start", Output::ok(""));
    let s = acting(&root, &runner, |root, line| {
        if line == "/etc/init.d/samba4 start" {
            assert_eq!(root.list("/mnt"), ["sdb1", "two"], "before Samba is back");
        }
    });
    let in_use = "The drive is in use: close what’s open on it, then try again.";
    assert_eq!(s.eject(Some("sda")).await.unwrap(), failed(in_use));
    assert_eq!(root.list("/mnt"), ["sdb1", "two"]);
}

#[tokio::test]
async fn a_drive_that_goes_while_its_mounted_leaves_nothing() {
    let pulled_out: fn(&Root) = |root| root.remove("/sys/class/block/sda1");
    // the UPS's battery is low: all of them were just unmounted
    let held: fn(&Root) = |root| write(root, HOLD, "");
    for what in [pulled_out, held] {
        let (_dir, root) = fixture();
        emptied(&root);
        write(&root, "/proc/mounts", "");
        let runner = FakeRunner::new()
            .answer("/sbin/block info", Output::ok(BLOCK_INFO))
            .answer("/bin/mount", Output::ok(""))
            .answer("/bin/umount", Output::ok(""));
        let s = acting(&root, &runner, move |root, line| {
            if line.starts_with("/bin/mount") {
                what(root);
                write(
                    root,
                    "/proc/mounts",
                    "/dev/sda1 /mnt/1234-ABCD exfat rw 0 0\n",
                );
            }
        });
        assert_eq!(s.mount_add("sda1").await, Mounted::Not);
        let seen: Vec<String> = runner.seen().iter().map(Cmd::display).collect();
        assert_eq!(seen[2..], ["/bin/umount -l /mnt/1234-ABCD"]);
        assert!(!root.exists("/mnt/1234-ABCD"));
    }
}

#[tokio::test]
async fn a_router_with_no_usb_drive_runs_nothing() {
    let (_dir, root) = fixture();
    root.remove("/sys/block/sda");
    let runner = FakeRunner::new();
    let s = storage(&root, runner.clone());
    assert_eq!(s.drives().await, Vec::<Value>::new());
    assert!(mount(&s, &MountCmd::All).await);
    assert_eq!(runner.seen(), []);
}

#[tokio::test]
async fn a_drive_that_doesnt_answer() {
    let (_dir, root) = fixture();
    let s = Arc::new(storage(&root, FakeRunner::new()));
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let hung = Arc::clone(&s);
    let read = async move {
        let key = model::drive_key("/mnt/sda1/Films");
        let work = move || wait.recv();
        hung.gate.run(&key, Duration::from_secs(5), work).await
    };
    let task = tokio::spawn(read);
    tokio::task::yield_now().await;
    let e = s.folders("/mnt/sda1/Films").await.unwrap_err();
    assert_eq!(e.status(), Status::Timeout);
    go.send(()).unwrap();
    assert_eq!(task.await.unwrap(), Some(Ok(())));
    assert!(s.folders("/mnt/sda1/Films").await.is_ok());
}

#[tokio::test]
async fn a_disk_without_partitions_and_places_that_are_taken() {
    let (_dir, root) = fixture();
    write(&root, "/proc/mounts", "");
    root.remove(format!("{USB}/block/sda/sda1/partition"));
    std::fs::remove_dir_all(root.path("/mnt")).unwrap();
    let info = || {
        FakeRunner::new().answer(
            "/sbin/block info",
            Output::ok("/dev/sda: UUID=\"AB-CD\" TYPE=\"exfat\"\n"),
        )
    };
    // the disk itself carries the file system
    let runner = info().answer("/bin/mount -t exfat", Output::ok(""));
    assert!(mount(&storage(&root, runner), &MountCmd::All).await);
    assert_eq!(root.list("/mnt"), ["AB-CD"]);
    // another drive's mounted at the first, empty as it is
    write(&root, "/proc/mounts", "/dev/sdb1 /mnt/AB-CD ext4 rw 0 0\n");
    let at_its_name = "/bin/mount -t exfat -o noatime,nosuid,nodev /dev/sda /mnt/sda";
    let runner = info().answer(at_its_name, Output::ok(""));
    let sda = || MountCmd::Add("sda".into());
    assert!(mount(&storage(&root, runner), &sda()).await);
    write(&root, "/proc/mounts", "");
    std::fs::remove_dir(root.path("/mnt/sda")).unwrap();
    // both its places have something else in them
    write(&root, "/mnt/AB-CD/x", "");
    write(&root, "/mnt/sda", "");
    let runner = info();
    assert!(
        !mount(
            &storage(&root, runner.clone()),
            &MountCmd::Add("sda".into())
        )
        .await
    );
    assert!(
        runner
            .seen()
            .iter()
            .any(|c| c.display().ends_with("sda: no free mount point"))
    );
    // nowhere to make one
    std::fs::remove_dir_all(root.path("/mnt")).unwrap();
    write(&root, "/mnt", "");
    assert!(!mount(&storage(&root, info()), &MountCmd::Add("sda".into())).await);
}

#[tokio::test]
async fn unmounting_what_went_and_everything() {
    let (_dir, root) = fixture();
    emptied(&root);
    // pulled out: whatever still holds it, it goes
    let runner = FakeRunner::new();
    let s = storage(&root, runner.clone());
    for other in ["sdb2", "../sda1"] {
        assert!(mount(&s, &MountCmd::Remove(other.into())).await);
    }
    assert_eq!(runner.seen(), []);
    assert!(mount(&s, &MountCmd::Remove("sda1".into())).await);
    assert_eq!(runner.seen()[0].display(), "/bin/umount -l /mnt/sda1");
    assert!(!root.exists("/mnt/sda1"));
    // at shutdown: lazily when it's busy, and then what's in memory for it
    // still has to be written
    root.mkdir_all("/mnt/sda1");
    let runner = FakeRunner::new();
    assert!(mount(&storage(&root, runner.clone()), &MountCmd::Unmount).await);
    let seen: Vec<String> = runner.seen().iter().map(Cmd::display).collect();
    assert_eq!(
        seen,
        [
            "/bin/umount /mnt/sda1",
            "/bin/umount -l /mnt/sda1",
            "/bin/sync"
        ]
    );
    assert!(!root.exists("/mnt/sda1"));
}

/// A [`FakeRunner`] with a drive that hangs: its `umount` goes on until its
/// time is up.
#[derive(Debug)]
struct Hanging(FakeRunner, &'static str);

impl Runner for Hanging {
    async fn run(&self, cmd: Cmd) -> std::io::Result<Output> {
        let hangs = cmd.display() == self.1;
        let out = self.0.run(cmd).await;
        if hangs {
            tokio::time::sleep(Duration::from_mins(10)).await;
        }
        out
    }

    fn lines(&self, cmd: Cmd) -> std::io::Result<Lines> {
        self.0.lines(cmd)
    }

    fn raw_lines(&self, cmd: Cmd) -> std::io::Result<RawLines> {
        self.0.raw_lines(cmd)
    }

    fn start(&self, cmd: Cmd) -> std::io::Result<()> {
        self.0.start(cmd)
    }
}

/// The UPS's battery lasts for one of them only, so none waits for another.
/// A drive's volumes do: one can be mounted inside another.
#[tokio::test(start_paused = true)]
async fn a_drive_that_hangs_doesnt_keep_the_others_mounted() {
    let (_dir, root) = fixture();
    emptied(&root);
    let second = USB
        .replace("usb2/2-1/2-1", "usb2/2-2/2-2")
        .replace("host2", "host3");
    disk(&root, &second, "sdc", &["sdc1", "sdc2"], 131_072);
    for target in ["/mnt/two", "/mnt/two/in"] {
        root.mkdir_all(target);
    }
    write(
        &root,
        "/proc/mounts",
        "/dev/sda1 /mnt/sda1 exfat rw 0 0\n/dev/sdc1 /mnt/two exfat rw 0 0\n\
         /dev/sdc2 /mnt/two/in exfat rw 0 0\n",
    );
    let runner = FakeRunner::new()
        .answer("/bin/umount /mnt/two", Output::ok(""))
        .answer("/bin/umount /mnt/two", Output::ok(""));
    let hanging = Hanging(runner.clone(), "/bin/umount /mnt/sda1");
    let s = Storage::new(Host::new(root.clone(), hanging, SystemClock));
    // what the UPS's monitor gives the whole of it
    let ended = tokio::time::timeout(Duration::from_secs(120), s.unmount_all()).await;
    assert!(ended.is_err());
    let seen: Vec<String> = runner.seen().iter().map(Cmd::display).collect();
    assert_eq!(
        seen,
        [
            "/bin/umount /mnt/sda1",
            "/bin/umount /mnt/two/in",
            "/bin/umount /mnt/two",
        ]
    );
    assert_eq!(root.list("/mnt"), ["sda1", "sdb1"]);
}

/// A failing drive turns read-only by itself. That is no sign it is
/// unmounted, and neither is a list of mounts that can't be read.
#[tokio::test]
async fn a_drive_still_mounted_isnt_powered_down() {
    let read_only: fn(&Root) = |root| {
        write(
            root,
            "/proc/mounts",
            "/dev/sda1 /mnt/sda1 exfat ro,noatime 0 0\n",
        );
    };
    let unreadable: fn(&Root) = |root| root.remove("/proc/mounts");
    for becomes in [read_only, unreadable] {
        let (_dir, root) = fixture();
        emptied(&root);
        let runner = FakeRunner::new();
        let s = acting(&root, &runner, move |root, line| {
            if line.starts_with("/bin/umount") {
                becomes(root);
            }
        });
        let in_use = "The drive is in use: close what’s open on it, then try again.";
        assert_eq!(s.eject(Some("sda")).await.unwrap(), failed(in_use));
        assert_eq!(root.read_or_empty(format!("{USB}/delete")), "");
        assert!(root.exists("/mnt/sda1"));
    }
}

#[tokio::test]
async fn why_the_media_server_doesnt_read_again() {
    let on = "config storage 'storage'\n\toption media '1'\n";
    let said = async |minidlna: &str, runner: FakeRunner| {
        let (_dir, root) = fixture();
        write(&root, "/etc/config/milkflint", on);
        write(&root, "/etc/config/minidlna", minidlna);
        executable(&root, "/etc/init.d/minidlna");
        storage(&root, runner).rescan().await
    };
    let odd = "config minidlna 'config'\n\toption db_dir '/etc/../x'\n";
    let elsewhere = "The media server’s database is somewhere unusual: restart it instead.";
    assert_eq!(said(odd, FakeRunner::new()).await, failed(elsewhere));
    let stopped = FakeRunner::new().answer("/etc/init.d/minidlna running", Output::failed(1, ""));
    assert_eq!(
        said("", stopped).await,
        failed("The media server isn’t running.")
    );
    let stuck = FakeRunner::new()
        .answer("/etc/init.d/minidlna running", Output::ok(""))
        .answer("/etc/init.d/minidlna stop", Output::ok(""))
        .answer("/etc/init.d/minidlna start", Output::failed(1, ""));
    assert_eq!(
        said("", stuck).await,
        failed("The media server didn’t start again.")
    );
}

/// In a container there's no USB drive, no account of this feature's and no
/// settings: the tools have nothing to do.
#[test]
fn the_tools_on_a_system_without_drives() {
    if std::env::var_os("MILKFLINT_LINUX").is_some() {
        let args = |v: &[&str]| v.iter().map(OsString::from).collect::<Vec<_>>();
        let mut err = Vec::new();
        assert_eq!(mount_main(&args(&["add", "sdz9"]), &mut err), 1);
        assert_eq!(mount_main(&args(&["remove", "sdz9"]), &mut err), 0);
        assert_eq!(accounts_main(&args(&["prune"]), &mut err), 0);
        assert_eq!(err, b"");
    }
}
