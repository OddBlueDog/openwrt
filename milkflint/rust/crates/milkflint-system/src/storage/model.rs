//! The storage feature's rules, without I/O.
//!
//! Which block devices are USB drives and may be touched, how their names, mounts and labels read, the
//! mount each format gets, the arguments' checks, and the sharing account's
//! lines in `/etc/passwd`, `/etc/shadow` and Samba's `smbpasswd`.

/// Where drives are mounted, each at `/mnt/<UUID>` (see [`mount_dir`]).
pub const MNT: &str = "/mnt";

/// Every drive's mount options besides its format's own.
///
/// noatime: no write for every read. nosuid and nodev: Samba serves the
/// shares as root (force user = root), so a device file on a crafted drive
/// (ext4 can hold one) must never reach the router's hardware, and setuid
/// marks on a drive must mean nothing. Not noexec: nothing runs from a
/// drive, and it would refuse nothing a share can do.
pub const OPTIONS: &str = "noatime,nosuid,nodev";

/// The account's mark in `/etc/passwd`'s comment field: an account made by
/// this feature, which it may rename away or remove; any other user of that
/// name is the router's own and is never touched.
pub const GECOS: &str = "MilkFlint file sharing";

/// A block device by name: a USB disk is `sd` and one to three letters, a
/// partition adds its number. Anything else (`mmcblk0p5`, `vda`, `loop0`,
/// `dm-0`) is refused before any file is read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dev {
    /// `sda`
    pub disk: String,
    /// `sda1`, or `None` for the disk itself
    pub part: Option<String>,
}

impl Dev {
    /// The name as given: the partition's, or the disk's.
    pub fn name(&self) -> &str {
        self.part.as_deref().unwrap_or(&self.disk)
    }
}

/// `sda`, `sdab`, `sdb1`, `sdc12`; `None` for anything else.
pub fn parse_dev(name: &str) -> Option<Dev> {
    let rest = name.strip_prefix("sd")?;
    let letters = rest.bytes().take_while(u8::is_ascii_lowercase).count();
    if !(1..=3).contains(&letters) {
        return None;
    }
    let (letters_part, digits) = rest.split_at(letters);
    let disk = format!("sd{letters_part}");
    if digits.is_empty() {
        return Some(Dev { disk, part: None });
    }
    let ok =
        digits.len() <= 3 && digits.bytes().all(|b| b.is_ascii_digit()) && !digits.starts_with('0');
    ok.then(|| Dev {
        disk,
        part: Some(name.to_owned()),
    })
}

/// Whether a block device's real sysfs path (`/sys/class/block/<dev>`'s
/// link, followed) goes through a USB bus (`…/usb1/1-1/…`): USB drives
/// only, never the router's own eMMC, a virtual disk or a loop device.
pub fn on_usb(sysfs: &str) -> bool {
    sysfs.starts_with("/sys/devices/")
        && sysfs.split('/').any(|s| {
            s.strip_prefix("usb")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
}

/// One line of `/proc/mounts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    pub device: String,
    pub target: String,
    pub fs: String,
    pub options: String,
}

impl Mount {
    /// Mounted read-only.
    pub fn readonly(&self) -> bool {
        self.options.split(',').any(|o| o == "ro")
    }
}

/// `/proc/mounts`' octal escapes (`\040` for a space) undone.
fn unescape(field: &str) -> String {
    let b = field.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while let Some(&c) = b.get(i) {
        let octal = b
            .get(i.saturating_add(1)..i.saturating_add(4))
            .filter(|d| c == b'\\' && d.iter().all(|x| (b'0'..=b'7').contains(x)));
        if let Some(d) = octal {
            let v = d.iter().fold(0u32, |a, x| {
                a.saturating_mul(8)
                    .saturating_add(u32::from(x.saturating_sub(b'0')))
            });
            out.push(u8::try_from(v).unwrap_or(b'?'));
            i = i.saturating_add(4);
        } else {
            out.push(c);
            i = i.saturating_add(1);
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `/proc/mounts` (or `/proc/self/mounts`).
pub fn mounts(text: &str) -> Vec<Mount> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.split(' ');
            Some(Mount {
                device: unescape(f.next()?),
                target: unescape(f.next()?),
                fs: f.next()?.to_owned(),
                options: f.next()?.to_owned(),
            })
        })
        .collect()
}

/// The mount points the router itself runs from: a drive mounted at one of
/// these (extroot) is never unmounted or removed.
pub fn system_mount(target: &str) -> bool {
    matches!(target, "/" | "/overlay" | "/rom") || target.starts_with("/overlay/")
}

/// What `block info /dev/<dev>` says of a device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlockInfo {
    pub uuid: Option<String>,
    pub label: Option<String>,
    pub fs: Option<String>,
}

/// `block info`'s lines, by device name (`sda1`).
pub fn block_infos(text: &str) -> Vec<(String, BlockInfo)> {
    text.lines()
        .filter_map(|l| {
            let (dev, _) = l.split_once(": ")?;
            Some((dev.strip_prefix("/dev/")?.to_owned(), block_info(l)))
        })
        .collect()
}

/// `block info`'s line for a device: `/dev/sda1: UUID="…" LABEL="…" VERSION="…" TYPE="exfat"`.
pub fn block_info(text: &str) -> BlockInfo {
    let line = text.lines().next().unwrap_or_default();
    let value = |key: &str| -> Option<String> {
        let at = line.find(&format!(" {key}=\""))?;
        let start = at.checked_add(key.len())?.checked_add(3)?;
        let rest = line.get(start..)?;
        // the next key's start, or the line's closing quote
        let end = [
            " UUID=\"",
            " LABEL=\"",
            " VERSION=\"",
            " MOUNT=\"",
            " TYPE=\"",
        ]
        .iter()
        .filter_map(|k| rest.find(k))
        .min()
        .map_or_else(|| rest.rfind('"'), |e| e.checked_sub(1))?;
        let v = rest.get(..end)?;
        (!v.is_empty()).then(|| v.to_owned())
    };
    BlockInfo {
        uuid: value("UUID"),
        label: value("LABEL"),
        fs: value("TYPE"),
    }
}

/// How a format is mounted: the kernel's file system and its options.
///
/// [`OPTIONS`], and UTF-8 names on FAT; `None` when the router doesn't
/// read it. ext2 and ext3 mount with ext4's driver; NTFS with the kernel's
/// ntfs3.
pub fn mount_as(fs: &str) -> Option<(&'static str, &'static str)> {
    match fs {
        "exfat" => Some(("exfat", OPTIONS)),
        "vfat" => Some(("vfat", "noatime,nosuid,nodev,utf8")),
        "ntfs" => Some(("ntfs3", OPTIONS)),
        "ext2" | "ext3" | "ext4" => Some(("ext4", OPTIONS)),
        _ => None,
    }
}

/// Where a volume mounts: `/mnt/<UUID>`.
///
/// Its file system's UUID kept to letters, digits, `-` and `_`, so a share's path always means the same
/// drive whatever name the kernel gives it (two drives on a hub swap
/// `sda` and `sdb` after a replug or a reboot); `/mnt/<device>` when the
/// file system has none.
pub fn mount_dir(uuid: Option<&str>, device: &str) -> String {
    let safe: String = uuid
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(64)
        .collect();
    let name = if safe.is_empty() { device } else { &safe };
    format!("{MNT}/{name}")
}

/// Why a mounted drive is read-only: NTFS that Windows didn't finish with
/// (ntfs3 won't mount it read-write, so it was mounted read-only), or
/// errors (the kernel turned it read-only).
pub fn readonly_reason(fs: &str) -> &'static str {
    if fs == "ntfs3" { "windows" } else { "errors" }
}

/// What the page calls a drive: its label, else its maker and model.
pub fn drive_name(label: Option<&str>, vendor: &str, model: &str) -> String {
    if let Some(l) = label.filter(|l| !l.trim().is_empty()) {
        return l.to_owned();
    }
    let both = format!("{} {}", vendor.trim(), model.trim());
    let both = both.trim();
    if both.is_empty() {
        "USB drive".to_owned()
    } else {
        both.to_owned()
    }
}

/// Why a sharing password won't do, `None` when it's fine. It goes to
/// smbpasswd on its own line, so never a control character.
pub fn password_error(password: &str) -> Option<&'static str> {
    let n = password.chars().count();
    if n < 8 {
        return Some("password: at least 8 characters");
    }
    if n > 128 {
        return Some("password: at most 128 characters");
    }
    // smbpasswd reads each line into 256 bytes, its newline too: a longer
    // one is cut (a different password set, or none)
    if password.len() > 254 {
        return Some("password: too long (fewer characters with accents or other scripts)");
    }
    if password.chars().any(char::is_control) {
        return Some("password: control characters");
    }
    None
}

/// The sharing account's name: a lower-case Unix user name.
pub fn account_ok(name: &str) -> bool {
    let mut b = name.bytes();
    b.next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == b'_')
        && name.len() <= 32
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
}

/// smbpasswd's stdin for `-s -a`: the new password, then again.
pub fn smbpasswd_input(password: &str) -> Vec<u8> {
    format!("{password}\n{password}\n").into_bytes()
}

/// Whether `smbpasswd` (Samba's file) has a usable password for `name`:
/// its line with an NT hash and without the disabled flag.
pub fn password_set(smbpasswd: &str, name: &str) -> bool {
    smbpasswd.lines().any(|l| {
        let f: Vec<&str> = l.split(':').collect();
        f.first() == Some(&name)
            && f.get(3)
                .is_some_and(|h| h.len() == 32 && !h.starts_with('X'))
            && f.get(4).is_some_and(|flags| !flags.contains('D'))
    })
}

/// A passwd line's name and comment.
fn passwd_fields(line: &str) -> Option<(&str, &str)> {
    let f: Vec<&str> = line.split(':').collect();
    Some((*f.first()?, *f.get(4)?))
}

/// The account in `/etc/passwd`: `Some(true)` when this feature made it,
/// `Some(false)` for another user of that name (the router's own), `None`
/// when there's none.
pub fn account_owner(passwd: &str, name: &str) -> Option<bool> {
    passwd
        .lines()
        .filter_map(passwd_fields)
        .find(|(n, _)| *n == name)
        .map(|(_, c)| c == GECOS)
}

/// The first free user id from 1000 (below are the system's own).
pub fn free_uid(passwd: &str) -> Option<u32> {
    let used: std::collections::BTreeSet<u32> = passwd
        .lines()
        .filter_map(|l| l.split(':').nth(2)?.parse().ok())
        .collect();
    (1000..60000).find(|u| !used.contains(u))
}

/// `/etc/passwd` and `/etc/shadow` with the account added (no login: no
/// shell, no password, as OpenWrt's `user_add` makes its users), in
/// `nogroup`. Its home is `/var`, which every router has.
pub fn with_account(passwd: &str, shadow: &str, name: &str, uid: u32) -> (String, String) {
    let line = |text: &str, add: String| {
        let mut t = text.to_owned();
        if !t.is_empty() && !t.ends_with('\n') {
            t.push('\n');
        }
        t.push_str(&add);
        t.push('\n');
        t
    };
    (
        line(
            passwd,
            format!("{name}:x:{uid}:65534:{GECOS}:/var:/bin/false"),
        ),
        line(shadow, format!("{name}:*:0:0:99999:7:::")),
    )
}

/// The accounts this feature made (its mark in the comment field).
pub fn feature_accounts(passwd: &str) -> Vec<String> {
    passwd
        .lines()
        .filter_map(passwd_fields)
        .filter(|(_, c)| *c == GECOS)
        .map(|(n, _)| n.to_owned())
        .collect()
}

/// The accounts a samba4 share's `users` names (`share`, `a b`, `a,b`).
pub fn share_users(users: &str) -> impl Iterator<Item = &str> {
    users
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|u| !u.is_empty())
}

/// The accounts this feature made that nothing uses any more.
///
/// Not the sharing account (`current`), nor one in `keep` (a share names
/// it, or its password was just set and the settings naming it are being
/// saved).
pub fn unused_accounts(passwd: &str, current: &str, keep: &[String]) -> Vec<String> {
    feature_accounts(passwd)
        .into_iter()
        .filter(|a| a != current && !keep.contains(a))
        .collect()
}

/// `text` without the lines of the users in `names` (`name:` at the start).
pub fn without_users(text: &str, names: &[String]) -> String {
    let mut out = String::new();
    for l in text.lines() {
        let n = l.split(':').next().unwrap_or_default();
        if !names.iter().any(|x| x == n) {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

/// Whether a folder's real path (symbolic links followed) is on a mounted
/// drive: `mount` itself or under it.
pub fn under(real: &str, mount: &str) -> bool {
    real == mount
        || real
            .strip_prefix(mount)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Whether a share's path (or a name in it) reads the same in smb.conf.
///
/// The samba4 init writes it there as it is: no `%` (one of
/// Samba's substitutions: `%U` is the name a computer logs in with), no
/// backslash (one at the end carries the line on to the next), nothing
/// Samba trims away at the end, and no control characters (a new line).
pub fn samba_safe(text: &str) -> bool {
    !text.contains(['%', '\\'])
        && !text.ends_with(char::is_whitespace)
        && !text.chars().any(char::is_control)
}

/// Which folders the picker lists: not hidden ones, nor Windows' own, nor
/// one whose name a share's path couldn't hold.
pub fn listed_folder(name: &str) -> bool {
    !name.starts_with('.')
        && !name.starts_with('$')
        && name != "System Volume Information"
        && name != "lost+found"
        && samba_safe(name)
}

/// The drive a path is on, as far as its text says (`/mnt/<UUID>`): what
/// slow reads of it are counted by.
pub fn drive_key(path: &str) -> String {
    path.split('/')
        .filter(|p| !p.is_empty())
        .take(2)
        .fold(String::new(), |k, p| format!("{k}/{p}"))
}

/// minidlna's database, deleted for a full rescan: `<db_dir>/files.db`, when
/// its folder is one of the usual places for it (RAM).
pub fn minidlna_db(db_dir: Option<&str>) -> Option<String> {
    let dir = db_dir.unwrap_or("/var/run/minidlna").trim_end_matches('/');
    let ok = ["/var/run/", "/var/", "/tmp/"]
        .iter()
        .any(|p| dir.starts_with(p))
        && !dir.split('/').any(|s| s == "..");
    ok.then(|| format!("{dir}/files.db"))
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "tests"
)]
mod tests {
    use super::*;

    #[test]
    fn devices_by_name() {
        assert_eq!(
            parse_dev("sda"),
            Some(Dev {
                disk: "sda".into(),
                part: None
            })
        );
        assert_eq!(
            parse_dev("sdab12"),
            Some(Dev {
                disk: "sdab".into(),
                part: Some("sdab12".into())
            })
        );
        for bad in [
            "",
            "sd",
            "sda0",
            "sda1x",
            "sdA",
            "sdabcd",
            "mmcblk0",
            "mmcblk0p5",
            "vda",
            "loop0",
            "dm-0",
            "sda/../mmcblk0",
            "../sda",
            "sda 1",
            "sda1234",
            "sda\n",
        ] {
            assert_eq!(parse_dev(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn usb_paths() {
        assert!(on_usb(
            "/sys/devices/platform/soc/11200000.usb/usb1/1-1/1-1:1.0/host0/target0:0:0/0:0:0:0/block/sda"
        ));
        assert!(on_usb(
            "/sys/devices/pci0000:00/0000:00:03.0/usb3/3-1/3-1:1.0/host2/target2:0:0/2:0:0:0/block/sdb/sdb1"
        ));
        // the router's eMMC, a virtual disk, a SATA disk, a loop device
        assert!(!on_usb(
            "/sys/devices/platform/soc/11230000.mmc/mmc_host/mmc0/mmc0:0001/block/mmcblk0"
        ));
        assert!(!on_usb(
            "/sys/devices/pci0000:00/0000:00:01.0/virtio0/block/vda"
        ));
        assert!(!on_usb(
            "/sys/devices/pci0000:00/0000:00:1f.2/ata1/host0/target0:0:0/0:0:0:0/block/sda"
        ));
        assert!(!on_usb("/sys/devices/virtual/block/loop0"));
        // ".usb" in a controller's name alone isn't a USB bus
        assert!(!on_usb(
            "/sys/devices/platform/soc/11200000.usb/ata1/block/sda"
        ));
        assert!(!on_usb("/tmp/usb1/sda"));
    }

    #[test]
    fn proc_mounts() {
        let m = mounts(
            "/dev/root /rom squashfs ro,relatime 0 0\n\
             overlayfs:/overlay / overlay rw,noatime 0 0\n\
             /dev/sda1 /mnt/sda1 exfat rw,noatime,fmask=0022 0 0\n\
             /dev/sdb1 /mnt/My\\040Drive ntfs3 ro,noatime 0 0\n\
             short line\n",
        );
        assert_eq!(m.len(), 4);
        assert_eq!(m[2].target, "/mnt/sda1");
        assert!(!m[2].readonly());
        assert_eq!(m[3].target, "/mnt/My Drive");
        assert!(m[3].readonly());
        assert!(m[0].readonly());
        assert!(system_mount("/") && system_mount("/overlay") && system_mount("/rom"));
        assert!(!system_mount("/mnt/sda1"));
        assert_eq!(unescape("a\\134b\\0"), "a\\b\\0");
    }

    #[test]
    fn block_info_lines() {
        let i = block_info(
            "/dev/sda1: UUID=\"1234-ABCD\" LABEL=\"My Photos\" VERSION=\"1.0\" TYPE=\"exfat\"\n",
        );
        assert_eq!(
            i,
            BlockInfo {
                uuid: Some("1234-ABCD".into()),
                label: Some("My Photos".into()),
                fs: Some("exfat".into())
            }
        );
        let i =
            block_info("/dev/sdb1: UUID=\"x\" VERSION=\"3.1\" MOUNT=\"/mnt/sdb1\" TYPE=\"ntfs\"");
        assert_eq!(i.label, None);
        assert_eq!(i.fs.as_deref(), Some("ntfs"));
        // a label with a quote in it
        let i = block_info("/dev/sdc: LABEL=\"say \"hi\"\" TYPE=\"vfat\"");
        assert_eq!(i.label.as_deref(), Some("say \"hi\""));
        assert_eq!(block_info(""), BlockInfo::default());
        let all = block_infos(
            "/dev/mmcblk0p7: UUID=\"a\" TYPE=\"squashfs\"\n/dev/sda1: LABEL=\"X\" TYPE=\"exfat\"\nnonsense\n",
        );
        assert_eq!(all.len(), 2);
        assert_eq!(all[1].0, "sda1");
        assert_eq!(all[1].1.label.as_deref(), Some("X"));
        assert_eq!(block_info("garbage TYPE=\""), BlockInfo::default());
    }

    #[test]
    fn mounts_by_format() {
        assert_eq!(mount_as("ntfs"), Some(("ntfs3", "noatime,nosuid,nodev")));
        assert_eq!(mount_as("ext2"), Some(("ext4", "noatime,nosuid,nodev")));
        assert_eq!(mount_as("exfat"), Some(("exfat", "noatime,nosuid,nodev")));
        assert_eq!(
            mount_as("vfat"),
            Some(("vfat", "noatime,nosuid,nodev,utf8"))
        );
        // every format the router mounts: no device files, no setuid
        for fs in ["exfat", "vfat", "ntfs", "ext2", "ext3", "ext4"] {
            let opts: Vec<&str> = mount_as(fs).unwrap().1.split(',').collect();
            assert!(
                opts.contains(&"nosuid") && opts.contains(&"nodev") && !opts.contains(&"noexec"),
                "{fs}"
            );
        }
        assert_eq!(mount_dir(Some("1234-ABCD"), "sda1"), "/mnt/1234-ABCD");
        assert_eq!(
            mount_dir(Some("0b9f4d8e-62c1-4f2a-9e3b-6a1f0c2d7e55"), "sdb1"),
            "/mnt/0b9f4d8e-62c1-4f2a-9e3b-6a1f0c2d7e55"
        );
        // nothing that could leave /mnt or be a hidden or odd name
        assert_eq!(mount_dir(Some("../../etc"), "sda1"), "/mnt/etc");
        assert_eq!(mount_dir(Some("a b/.c\n$"), "sda1"), "/mnt/abc");
        assert_eq!(mount_dir(Some(".."), "sdc1"), "/mnt/sdc1");
        assert_eq!(mount_dir(Some(""), "sdc"), "/mnt/sdc");
        assert_eq!(mount_dir(None, "sdc1"), "/mnt/sdc1");
        assert_eq!(mount_dir(Some(&"F".repeat(100)), "sda1").len(), 5 + 64);
        for none in ["hfsplus", "squashfs", "swap", "btrfs", "", "f2fs"] {
            assert_eq!(mount_as(none), None, "{none}");
        }
        assert_eq!(readonly_reason("ntfs3"), "windows");
        assert_eq!(readonly_reason("exfat"), "errors");
    }

    #[test]
    fn names_and_checks() {
        assert_eq!(drive_name(Some("Photos"), "SanDisk", "Ultra"), "Photos");
        assert_eq!(
            drive_name(Some(" "), " SanDisk ", "Ultra "),
            "SanDisk Ultra"
        );
        assert_eq!(drive_name(None, "", ""), "USB drive");
        assert_eq!(password_error("correct horse"), None);
        assert!(password_error("short").is_some());
        assert!(password_error(&"x".repeat(129)).is_some());
        assert!(password_error("line one\nline two").is_some());
        // smbpasswd's 256-byte line: 128 characters, but over 254 bytes
        assert!(password_error(&"é".repeat(128)).is_some());
        assert_eq!(password_error(&"€".repeat(84)), None);
        assert!(account_ok("share") && account_ok("_x-1") && !account_ok("Share"));
        assert!(
            !account_ok("")
                && !account_ok("1x")
                && !account_ok("a b")
                && !account_ok(&"a".repeat(33))
        );
        assert_eq!(smbpasswd_input("pw word"), b"pw word\npw word\n");
    }

    #[test]
    fn unused_sharing_accounts() {
        let passwd = "root:x:0:0:root:/root:/bin/ash\n\
                      share:x:1000:65534:MilkFlint file sharing:/var:/bin/false\n\
                      family:x:1001:65534:MilkFlint file sharing:/var:/bin/false\n\
                      kids:x:1002:65534:MilkFlint file sharing:/var:/bin/false\n\
                      dnsmasq:x:453:453:dnsmasq:/var:/bin/false\n";
        assert_eq!(
            share_users(" family,kids  x ").collect::<Vec<_>>(),
            ["family", "kids", "x"]
        );
        // family is the account now, kids a share's
        assert_eq!(
            unused_accounts(passwd, "family", &["kids".to_owned()]),
            ["share"],
            "never the router's own (dnsmasq), nor root"
        );
        assert_eq!(unused_accounts(passwd, "family", &[]), ["share", "kids"]);
        assert_eq!(unused_accounts("", "share", &[]), Vec::<String>::new());
    }

    #[test]
    fn samba_passwords() {
        let f = "share:1000:XXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX:0123456789ABCDEF0123456789ABCDEF:[U          ]:LCT-6512AB34:\n\
                 off:1001:XXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX:0123456789ABCDEF0123456789ABCDEF:[DU         ]:LCT-6512AB34:\n\
                 none:1002:XXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX:XXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX:[U          ]:LCT-0:\n";
        assert!(password_set(f, "share"));
        assert!(!password_set(f, "off"), "disabled");
        assert!(!password_set(f, "none"), "no password");
        assert!(!password_set(f, "nobody"));
        assert!(!password_set("", "share"));
    }

    #[test]
    fn accounts() {
        let passwd = "root:x:0:0:root:/root:/bin/ash\nnobody:*:65534:65534:nobody:/var:/bin/false\nold:x:1000:65534:MilkFlint file sharing:/var:/bin/false\n";
        let shadow = "root:::0:99999:7:::\nold:*:0:0:99999:7:::\n";
        assert_eq!(account_owner(passwd, "root"), Some(false));
        assert_eq!(account_owner(passwd, "old"), Some(true));
        assert_eq!(account_owner(passwd, "share"), None);
        assert_eq!(free_uid(passwd), Some(1001));
        let (p, s) = with_account(passwd, shadow, "share", 1001);
        assert!(p.ends_with("share:x:1001:65534:MilkFlint file sharing:/var:/bin/false\n"));
        assert!(s.ends_with("old:*:0:0:99999:7:::\nshare:*:0:0:99999:7:::\n"));
        assert_eq!(account_owner(&p, "share"), Some(true));
        assert_eq!(feature_accounts(&p), ["old", "share"]);
        let p2 = without_users(&p, &["old".to_owned()]);
        assert!(!p2.contains("old:") && p2.contains("share:") && p2.contains("root:"));
        // no newline at the end of the file
        let (p, _) = with_account("root:x:0:0:root:/root:/bin/ash", "", "s", 1000);
        assert_eq!(p.lines().count(), 2);
    }

    #[test]
    fn folders() {
        assert!(under("/mnt/sda1", "/mnt/sda1"));
        assert!(under("/mnt/sda1/Films", "/mnt/sda1"));
        assert!(!under("/mnt/sda10", "/mnt/sda1"));
        assert!(!under("/etc", "/mnt/sda1"));
        assert!(listed_folder("Films"));
        for hidden in [
            ".Trash-1000",
            "$RECYCLE.BIN",
            "System Volume Information",
            "lost+found",
            "a\nb",
            // what smb.conf would read otherwise
            "%U",
            "50% off",
            "back\\",
            "ends in a space ",
        ] {
            assert!(!listed_folder(hidden), "{hidden}");
        }
        assert!(listed_folder(" starts with a space") && listed_folder("Fotos 2024 (Ä)"));
        assert!(samba_safe("/mnt/AB12-CD34/Films") && !samba_safe("/mnt/AB12-CD34/%H"));
        assert_eq!(drive_key("/mnt/AB12-CD34/Films/2024"), "/mnt/AB12-CD34");
        assert_eq!(drive_key("/mnt/AB12-CD34"), "/mnt/AB12-CD34");
        assert_eq!(drive_key("/etc"), "/etc");
        assert_eq!(
            minidlna_db(None).as_deref(),
            Some("/var/run/minidlna/files.db")
        );
        assert_eq!(
            minidlna_db(Some("/tmp/dlna/")).as_deref(),
            Some("/tmp/dlna/files.db")
        );
        assert_eq!(minidlna_db(Some("/etc")), None);
        assert_eq!(minidlna_db(Some("/tmp/../etc")), None);
    }
}
