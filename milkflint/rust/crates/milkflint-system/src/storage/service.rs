//! The storage feature's I/O.
//!
//! The USB drives as sysfs, `/proc/mounts` and `block info` show them;
//! mounting them (the hotplug tool); Safely remove; the sharing account;
//! the media server's rescan. Every block device is checked by name and by
//! its sysfs path (a USB bus) before anything reads, mounts or unmounts it.
//! Nothing here writes to what's on a drive: no formatting or erasing.

use std::collections::{BTreeMap, HashSet};
use std::future::poll_fn;
use std::io::{self, Write as _};
use std::ops::Deref;
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::Duration;

use milkflint_core::SecretString;
use milkflint_core::fs::FileLock;
use milkflint_sys::uci::{self, Uci};
use milkflint_sys::{Cmd, Host, Root, Runner, SystemRunner};
use milkflint_ubus::{Bus, HandlerError, Status, procd};
use serde_json::{Value, json};

use super::model::{self, BlockInfo, Mount};

/// Taken by Safely remove: one at a time, as each may stop Samba for a moment.
pub const LOCK: &str = "/var/run/milkflint/storage.lock";
/// Taken by the hotplug tool while it mounts, so no two pick the same mount
/// point.
pub const MOUNT_LOCK: &str = "/var/run/milkflint/storage-mount.lock";
/// While it's there no drive is mounted, plugged in now or before: the UPS
/// monitor has them unmounted while its battery is low.
pub const HOLD: &str = "/var/run/milkflint/storage-hold";
/// Taken while the sharing account's password is set, and while the
/// accounts no settings use are removed.
pub const ACCOUNTS_LOCK: &str = "/var/run/milkflint/storage-accounts.lock";
/// The account whose password was just set, and the router's uptime then.
///
/// It's kept though no settings name it yet, for a while: the page saves the
/// name right after. (By the uptime, as the clock may be put right meanwhile.)
pub const NEW_ACCOUNT: &str = "/var/run/milkflint/storage-new-account";
/// How long that is.
pub const NEW_ACCOUNT_WAIT: Duration = Duration::from_secs(600);
/// How long a drive gets to answer a read (its folders, its free space).
pub const DRIVE_WAIT: Duration = Duration::from_secs(3);
/// How long mounting waits for another that's under way. Hotplug's events
/// come one after another: a longer wait would hold up all of them.
const MOUNT_WAIT: Duration = Duration::from_secs(10);
/// How long a drive gets to be written out as it's unmounted: a slow stick
/// takes minutes for what the router has in memory for it.
const WRITTEN_OUT: Duration = Duration::from_mins(10);
/// How long Safely remove may take: cut off in the middle, it would leave
/// Samba stopped, and a drive still written to as one that's free to go.
pub const EJECT_WAIT: Duration = Duration::from_mins(15);
/// Samba's password file (`passdb backend = smbpasswd`, its private dir).
pub const SMBPASSWD: &str = "/etc/samba/smbpasswd";
/// smbpasswd's own smb.conf: Samba's files, whether Samba has run or not
/// (its generated smb.conf is in /var, gone after a reboot until it starts).
pub const SMBPASSWD_CONF: &str = "/var/run/milkflint/storage-smbpasswd.conf";
const SMBPASSWD_CONF_TEXT: &str = "[global]\n\
    \tpassdb backend = smbpasswd\n\
    \tsmb passwd file = /etc/samba/smbpasswd\n\
    \tprivate dir = /etc/samba\n\
    \tlock directory = /var/lock\n\
    \tstate directory = /var/lib/samba\n\
    \tcache directory = /var/cache/samba\n\
    \tpid directory = /var/run/samba\n";

/// The feature on its router, with the drives' reads that are under way.
#[derive(Debug)]
pub struct Storage<R = SystemRunner> {
    host: Host<R>,
    pub(super) gate: Gate,
}

impl<R> Deref for Storage<R> {
    type Target = Host<R>;

    fn deref(&self) -> &Host<R> {
        &self.host
    }
}

/// Reads of a drive, off the async runtime, each within a time limit.
///
/// One at a time for each drive. A drive pulled out without Safely remove
/// can leave a read of it waiting for good (a thread can't be taken back
/// from the kernel): this keeps it to one waiting thread for that drive,
/// and every read of it meanwhile gets no answer at once.
#[derive(Debug, Default, Clone)]
pub struct Gate {
    busy: Arc<Mutex<HashSet<String>>>,
}

impl Gate {
    /// `work` on a blocking thread for the drive `key`; `None` when that
    /// drive's last read hasn't finished yet, or this one takes longer
    /// than `limit`.
    pub async fn run<T: Send + 'static>(
        &self,
        key: &str,
        limit: Duration,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Option<T> {
        if !self.busy.lock().ok()?.insert(key.to_owned()) {
            return None;
        }
        let (busy, key) = (Arc::clone(&self.busy), key.to_owned());
        let task = tokio::task::spawn_blocking(move || {
            let out = work();
            if let Ok(mut b) = busy.lock() {
                let _: bool = b.remove(&key);
            }
            out
        });
        tokio::time::timeout(limit, task).await.ok()?.ok()
    }
}

/// What mounting a volume did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mounted {
    /// Mounted now.
    Now,
    /// It was mounted already.
    Already,
    /// Not mounted: not a USB drive's, a format the router doesn't read,
    /// or the mount failed.
    Not,
}

/// Where a path really leads under `root`, links followed.
fn real_under(root: &Root, abs: &str) -> Option<String> {
    let base = std::fs::canonicalize(root.path("/")).ok()?;
    let p = std::fs::canonicalize(root.path(abs)).ok()?;
    let rel = p.strip_prefix(&base).ok()?;
    Some(format!("/{}", rel.to_string_lossy()))
}

/// The folders in `path` when it's on one of the drives mounted at
/// `drives` (links followed); why not when it isn't. Reads the drive: run
/// through [`Gate`].
fn list_folders(root: &Root, path: &str, drives: &[String]) -> Result<Value, &'static str> {
    let real = real_under(root, path).ok_or("path: not found")?;
    if !drives.iter().any(|d| model::under(&real, d)) {
        return Err("path: not on a USB drive");
    }
    let dir = std::fs::read_dir(root.path(&real)).map_err(|_| "path: not a folder")?;
    let mut names: Vec<String> = dir
        .filter_map(Result::ok)
        // the folder itself, not a link to one somewhere else
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| model::listed_folder(n))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.truncate(1000);
    Ok(json!({ "path": real, "folders": names }))
}

/// An action that went through.
pub fn done() -> Value {
    json!({ "ok": true })
}

/// An action that didn't, and why, in words the page shows.
pub fn failed(why: &str) -> Value {
    json!({ "ok": false, "error": why })
}

fn invalid(why: &str) -> HandlerError {
    HandlerError::new(Status::InvalidArgument, why)
}

impl<R: Runner> Storage<R> {
    pub fn new(host: Host<R>) -> Self {
        Self {
            host,
            gate: Gate::default(),
        }
    }

    /// Where a path really leads, links followed, as a path under the root
    /// (for sysfs: a drive's own files go through [`Gate`]).
    pub fn real(&self, abs: &str) -> Option<String> {
        real_under(&self.root, abs)
    }

    /// Whether a block device is on a USB bus.
    pub fn usb(&self, name: &str) -> bool {
        model::parse_dev(name).is_some()
            && self
                .real(&format!("/sys/class/block/{name}"))
                .is_some_and(|p| model::on_usb(&p))
    }

    /// The USB disks, by name.
    pub fn disks(&self) -> Vec<String> {
        self.root
            .list("/sys/block")
            .into_iter()
            .filter(|n| model::parse_dev(n).is_some_and(|d| d.part.is_none()) && self.usb(n))
            .collect()
    }

    /// A disk's partitions.
    fn partitions(&self, disk: &str) -> Vec<String> {
        self.root
            .list(format!("/sys/block/{disk}"))
            .into_iter()
            .filter(|n| model::parse_dev(n).is_some_and(|d| d.disk == disk && d.part.is_some()))
            .filter(|n| self.root.exists(format!("/sys/block/{disk}/{n}/partition")))
            .collect()
    }

    /// What can carry a file system: its partitions, or the disk itself when it has none.
    pub fn volumes(&self, disk: &str) -> Vec<String> {
        let p = self.partitions(disk);
        if p.is_empty() {
            vec![disk.to_owned()]
        } else {
            p
        }
    }

    fn mounts(&self) -> Vec<Mount> {
        self.mounts_now().unwrap_or_default()
    }

    /// What is mounted; `None` when that can't be read.
    fn mounts_now(&self) -> Option<Vec<Mount>> {
        let text = self.root.read_lossy("/proc/mounts")?;
        Some(model::mounts(&text))
    }

    async fn block_infos(&self) -> Vec<(String, BlockInfo)> {
        let cmd = Cmd::new("/sbin/block")
            .arg("info")
            .timeout(Duration::from_secs(20));
        self.run(cmd)
            .await
            .map_or_else(Vec::new, |o| model::block_infos(&o.stdout_text()))
    }

    /// Bytes used and free (for anyone, as `df` says) on a mounted file
    /// system; `None` when it doesn't answer in time (a drive pulled out
    /// without Safely remove can hang), or hasn't answered the last time.
    async fn usage(&self, target: &str) -> Option<(u64, u64)> {
        let path = self.root.path(target);
        let s = self
            .gate
            .run(target, DRIVE_WAIT, move || rustix::fs::statvfs(&path))
            .await?
            .ok()?;
        let used = s
            .f_blocks
            .saturating_sub(s.f_bfree)
            .saturating_mul(s.f_frsize);
        Some((used, s.f_bavail.saturating_mul(s.f_frsize)))
    }

    fn sectors(&self, dev: &str) -> u64 {
        self.root
            .read_line(format!("/sys/class/block/{dev}/size"))
            .and_then(|s| s.parse().ok())
            .unwrap_or(0)
    }

    /// The USB drives' volumes, as `status` lists them.
    pub async fn drives(&self) -> Vec<Value> {
        let disks = self.disks();
        if disks.is_empty() {
            return Vec::new();
        }
        let mounts = self.mounts();
        let infos = self.block_infos().await;
        let mut out = Vec::new();
        for disk in disks {
            let attr = |a: &str| {
                self.root
                    .read_line(format!("/sys/block/{disk}/device/{a}"))
                    .unwrap_or_default()
            };
            let (vendor, model_name) = (attr("vendor"), attr("model"));
            for v in self.volumes(&disk) {
                let info = infos
                    .iter()
                    .find(|(d, _)| *d == v)
                    .map_or_else(BlockInfo::default, |(_, i)| i.clone());
                let dev = format!("/dev/{v}");
                let m = mounts.iter().find(|m| m.device == dev);
                let usage = match m {
                    Some(m) => self.usage(&m.target).await,
                    None => None,
                };
                let readonly = m.is_some_and(Mount::readonly);
                let unreadable = info.fs.as_deref().and_then(model::mount_as).is_none();
                let reason = match m {
                    Some(m) if readonly => Some(model::readonly_reason(&m.fs)),
                    None if unreadable => Some("unknown"),
                    _ => None,
                };
                out.push(json!({
                    "device": v,
                    "disk": disk,
                    "name": model::drive_name(info.label.as_deref(), &vendor, &model_name),
                    "label": info.label,
                    "vendor": vendor,
                    "model": model_name,
                    "size": self.sectors(&v).saturating_mul(512),
                    "used": usage.map(|u| u.0),
                    "free": usage.map(|u| u.1),
                    "fs": info.fs,
                    "mount": m.map(|m| m.target.clone()),
                    "readonly": readonly,
                    "reason": reason,
                }));
            }
        }
        out
    }

    fn setting(&self, package: &str, section: &str, option: &str) -> Option<String> {
        let saved = self.uci(package)?;
        saved.get_str(section, option).map(str::to_owned)
    }

    /// The sharing account's saved name.
    fn account(&self) -> String {
        self.setting("milkflint", "storage", "account")
            .filter(|a| model::account_ok(a))
            .unwrap_or_else(|| "share".to_owned())
    }

    /// `status`.
    pub async fn status(&self, bus: &Bus) -> Value {
        let on = |o: &str| self.setting("milkflint", "storage", o).as_deref() == Some("1");
        let account = self.account();
        let lan: Option<Value> = bus
            .call("network.interface.lan", "status", &json!({}))
            .await
            .ok();
        let ipv4 = lan
            .as_ref()
            .and_then(|l| l.get("ipv4-address")?.get(0)?.get("address")?.as_str())
            .map(str::to_owned);
        json!({
            "drives": self.drives().await,
            "sharing": { "on": on("sharing"), "running": procd::running(bus, "samba4").await },
            "media": { "on": on("media"), "running": procd::running(bus, "minidlna").await },
            "account": {
                "password_set": model::password_set(&self.root.read_or_empty(SMBPASSWD), &account),
                "name": account,
            },
            "addresses": {
                "ipv4": ipv4,
                "hostname": self.root.read_line("/proc/sys/kernel/hostname").unwrap_or_default(),
            },
        })
    }

    /// Mount points of USB drives under /mnt.
    fn usb_mounts(&self) -> Vec<Mount> {
        self.mounts()
            .into_iter()
            .filter(|m| {
                m.target.starts_with("/mnt/")
                    && m.device.strip_prefix("/dev/").is_some_and(|d| self.usb(d))
            })
            .collect()
    }

    /// `folders`: the folders in a folder on a mounted USB drive, read off
    /// the async runtime within [`DRIVE_WAIT`].
    ///
    /// # Errors
    /// The path isn't a folder on one (links followed), or one a share
    /// couldn't hold: invalid argument. The drive doesn't answer: timeout.
    pub async fn folders(&self, path: &str) -> Result<Value, HandlerError> {
        if !path.starts_with('/') || !model::samba_safe(path) {
            return Err(invalid("path: a folder on a USB drive"));
        }
        let drives: Vec<String> = self.usb_mounts().into_iter().map(|m| m.target).collect();
        let (root, owned) = (self.root.clone(), path.to_owned());
        self.gate
            .run(&model::drive_key(path), DRIVE_WAIT, move || {
                list_folders(&root, &owned, &drives)
            })
            .await
            .ok_or_else(|| HandlerError::new(Status::Timeout, "The drive isn’t answering."))?
            .map_err(invalid)
    }

    /// A USB disk named by itself or one of its partitions.
    fn usb_disk(&self, device: Option<&str>) -> Result<String, HandlerError> {
        let dev = device
            .and_then(model::parse_dev)
            .ok_or_else(|| invalid("device: not a USB drive"))?;
        if !self.root.exists(format!("/sys/block/{}", dev.disk)) || !self.usb(&dev.disk) {
            return Err(invalid("device: not a USB drive"));
        }
        Ok(dev.disk)
    }

    /// The lock for the hotplug tool's mounting. `None`: another has been
    /// mounting for so long that it may never end, which must not keep every
    /// other drive from being mounted.
    pub async fn lock_for_mount(&self) -> Option<FileLock> {
        self.lock(MOUNT_LOCK, MOUNT_WAIT).await
    }

    /// The lock on one drive, for as long as it's being mounted or removed.
    async fn lock_drive(&self, disk: &str, wait: Duration) -> Option<FileLock> {
        let path = format!("/var/run/milkflint/storage-drive-{disk}.lock");
        self.lock(&path, wait).await
    }

    async fn lock(&self, path: &str, wait: Duration) -> Option<FileLock> {
        let path = self.root.path(path);
        std::fs::create_dir_all(path.parent()?).ok()?;
        let mut left = wait;
        loop {
            if let Ok(Some(l)) = FileLock::try_acquire(&path) {
                return Some(l);
            }
            if left.is_zero() {
                return None;
            }
            let step = Duration::from_millis(200).min(left);
            tokio::time::sleep(step).await;
            left = left.saturating_sub(step);
        }
    }

    /// A line in the router's log.
    async fn log(&self, text: &str) {
        self.host.log("milkflint-storage", text).await;
    }

    async fn init(&self, service: &str, action: &str) -> bool {
        let path = format!("/etc/init.d/{service}");
        self.root.is_executable(&path)
            && self
                .succeeds(Cmd::new(path).arg(action).timeout(Duration::from_secs(30)))
                .await
    }

    /// Whether it's unmounted now, with everything written to the drive. Its
    /// mount point goes with it, so nothing is written there instead.
    async fn umount(&self, m: &Mount) -> bool {
        let cmd = Cmd::new("/bin/umount").arg(&m.target).timeout(WRITTEN_OUT);
        // one that ran out of time can have got there all the same (its
        // options say nothing: a failing drive turns read-only by itself)
        let is_it = |other: &Mount| other.device == m.device && other.target == m.target;
        let gone = self.succeeds(cmd).await
            || self
                .mounts_now()
                .is_some_and(|mounts| !mounts.iter().any(is_it));
        if gone {
            self.remove_mount_point(m);
        }
        gone
    }

    /// The empty folder a drive was mounted on; something else there stays.
    fn remove_mount_point(&self, m: &Mount) {
        if m.target.starts_with("/mnt/") {
            std::fs::remove_dir(self.root.path(&m.target)).unwrap_or(());
        }
    }

    /// Unmounts every volume of a disk; why it couldn't, when it couldn't.
    async fn unmount_disk(&self, disk: &str) -> Option<&'static str> {
        let devs: Vec<String> = self
            .volumes(disk)
            .into_iter()
            .chain(std::iter::once(disk.to_owned()))
            .map(|v| format!("/dev/{v}"))
            .collect();
        let mounted: Vec<Mount> = self
            .mounts()
            .into_iter()
            .filter(|m| devs.contains(&m.device))
            .collect();
        if mounted.iter().any(|m| model::system_mount(&m.target)) {
            return Some("The router runs from this drive, so it stays.");
        }
        let swaps = self.root.read_or_empty("/proc/swaps");
        if swaps
            .lines()
            .any(|l| devs.iter().any(|d| l.split(' ').next() == Some(d)))
        {
            return Some("The router uses this drive as swap, so it stays.");
        }
        let mut left = Vec::new();
        for m in &mounted {
            if !self.umount(m).await {
                left.push(m);
            }
        }
        if !left.is_empty() {
            // Samba or the media server holding a file open: stopped for a moment
            let mut stopped = Vec::new();
            for s in ["samba4", "minidlna"] {
                if self.init(s, "running").await && self.init(s, "stop").await {
                    stopped.push(s);
                }
            }
            let mut in_use = false;
            for m in left {
                in_use |= !self.umount(m).await;
            }
            for s in stopped {
                let _: bool = self.init(s, "start").await;
            }
            if in_use {
                return Some("The drive is in use: close what’s open on it, then try again.");
            }
        }
        None
    }

    fn write_sys(&self, path: &str, text: &str) -> io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .open(self.root.path(path))?;
        f.write_all(text.as_bytes())
    }

    /// `eject`: every volume unmounted, then the drive removed (powered down).
    ///
    /// # Errors
    /// Not a USB drive: invalid argument.
    pub async fn eject(&self, device: Option<&str>) -> Result<Value, HandlerError> {
        let disk = self.usb_disk(device)?;
        let wait = Duration::from_secs(20);
        let busy = || Ok(failed("The drive is busy: try again in a moment."));
        let Some(_one) = self.lock(LOCK, wait).await else {
            return busy();
        };
        let Some(_drive) = self.lock_drive(&disk, wait).await else {
            return busy();
        };
        if let Some(why) = self.unmount_disk(&disk).await {
            return Ok(failed(why));
        }
        if self
            .write_sys(&format!("/sys/block/{disk}/device/delete"), "1")
            .is_err()
        {
            return Ok(failed(
                "Unmounted, but it couldn’t be powered down: unplug it now.",
            ));
        }
        self.log(&format!("{disk} removed safely")).await;
        Ok(done())
    }

    /// `password`: the sharing account made if it's new, its password set.
    ///
    /// # Errors
    /// A password or name that won't do: invalid argument.
    pub async fn password(
        &self,
        password: Option<&SecretString>,
        account: Option<&str>,
    ) -> Result<Value, HandlerError> {
        let password = password.ok_or_else(|| invalid("password: missing"))?;
        if let Some(why) = model::password_error(password.expose()) {
            return Err(invalid(why));
        }
        let account = account.map_or_else(|| self.account(), str::to_owned);
        if !model::account_ok(&account) {
            return Err(invalid("account: a lower-case user name"));
        }
        if !self.root.is_executable("/usr/bin/smbpasswd") {
            return Ok(failed("File sharing isn’t installed in this firmware."));
        }
        // one at a time with removing the accounts nothing uses (a new
        // name's account is made here before the page saves the name)
        let Some(_lock) = self.accounts_lock().await else {
            return Ok(failed(
                "The router’s accounts are busy: try again in a moment.",
            ));
        };
        if let Err(why) = self.ensure_account(&account).await {
            return Ok(failed(why));
        }
        if !self.smbpasswd_conf() {
            return Ok(failed("Couldn’t prepare Samba’s settings."));
        }
        let set = Cmd::new("/usr/bin/smbpasswd")
            .args(["-c", SMBPASSWD_CONF, "-s", "-a", &account])
            .stdin(model::smbpasswd_input(password.expose()))
            .timeout(Duration::from_secs(20));
        if !self.succeeds(set).await {
            return Ok(failed("Samba didn’t take the password."));
        }
        // an account a new name replaces stays until the settings that
        // name the new one are saved: then the init's prune removes it
        let new = format!("{account}\n{}\n", self.steady());
        self.root
            .write_atomic(NEW_ACCOUNT, new.as_bytes(), 0o600)
            .unwrap_or(());
        Ok(done())
    }

    async fn accounts_lock(&self) -> Option<FileLock> {
        self.lock(ACCOUNTS_LOCK, Duration::from_secs(10)).await
    }

    /// The lock OpenWrt's own `user_add` takes. Waited for without holding
    /// up the rest: a package's script may have it for a while.
    async fn passwd_lock(&self) -> Option<FileLock> {
        self.lock("/var/lock/passwd", Duration::from_secs(5)).await
    }

    /// smbpasswd's own smb.conf, and the folders Samba's files go in.
    fn smbpasswd_conf(&self) -> bool {
        for dir in [
            "/var/run/milkflint",
            "/var/lib/samba",
            "/var/cache/samba",
            "/var/run/samba",
            "/var/lock",
            "/etc/samba",
        ] {
            std::fs::create_dir_all(self.root.path(dir)).unwrap_or(());
        }
        self.root
            .write_atomic(SMBPASSWD_CONF, SMBPASSWD_CONF_TEXT.as_bytes(), 0o644)
            .is_ok()
    }

    /// Removes the accounts this feature made that no settings use any
    /// more (`storage-accounts prune`, from the init on a settings change):
    /// not the sharing account, not one a samba4 share names, and not the
    /// one whose password was set last if that was less than
    /// [`NEW_ACCOUNT_WAIT`] ago. Never an account it didn't make. Returns
    /// the names removed.
    pub async fn prune_accounts(&self) -> Vec<String> {
        let Some(_lock) = self.accounts_lock().await else {
            return Vec::new();
        };
        let uci = Uci::new(self.root.clone());
        // settings that can't be read don't say that nothing uses an account
        let (Ok(Some(_)), Ok(shares)) = (uci.load("milkflint"), uci.load("samba4")) else {
            return Vec::new();
        };
        // samba4's init takes `users` as a list as well
        let users: Vec<String> = shares
            .iter()
            .flat_map(|p| p.of_type("sambashare"))
            .flat_map(|(_, s)| uci::values(s.get("users")))
            .collect();
        let mut keep: Vec<String> = users
            .iter()
            .flat_map(|u| model::share_users(u))
            .map(str::to_owned)
            .collect();
        let new = self.root.read_or_empty(NEW_ACCOUNT);
        if let Some((name, set)) = new.trim_end().split_once('\n')
            && let Ok(set) = set.parse()
            && self.steady().saturating_sub(set) < NEW_ACCOUNT_WAIT.as_secs().cast_signed()
        {
            keep.push(name.to_owned());
        }
        let gone = model::unused_accounts(
            &self.root.read_or_empty("/etc/passwd"),
            &self.account(),
            &keep,
        );
        if gone.is_empty() {
            return gone;
        }
        if self.root.is_executable("/usr/bin/smbpasswd") && self.smbpasswd_conf() {
            for g in &gone {
                let cmd = Cmd::new("/usr/bin/smbpasswd")
                    .args(["-c", SMBPASSWD_CONF, "-x", g])
                    .timeout(Duration::from_secs(20));
                let _: bool = self.succeeds(cmd).await;
            }
        }
        if self.drop_accounts(&gone).await.is_err() {
            return Vec::new();
        }
        self.log(&format!(
            "sharing accounts no longer used, removed: {}",
            gone.join(", ")
        ))
        .await;
        gone
    }

    /// `/etc/passwd` or `/etc/shadow`, to change it: never taken for empty
    /// when it can't be read, as root's own line would go with the rest.
    fn accounts_file(&self, path: &str) -> io::Result<String> {
        self.root
            .read(path)?
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    /// The account in /etc/passwd and /etc/shadow, made if it's new.
    async fn ensure_account(&self, account: &str) -> Result<(), &'static str> {
        let Some(_lock) = self.passwd_lock().await else {
            return Err("The router’s accounts are busy.");
        };
        let failed = |_: io::Error| "Couldn’t add the account.";
        let passwd = self.accounts_file("/etc/passwd").map_err(failed)?;
        match model::account_owner(&passwd, account) {
            Some(false) => {
                return Err("That name is one of the router’s own accounts: choose another.");
            }
            Some(true) => {}
            None => {
                let uid = model::free_uid(&passwd).ok_or("No user id is free.")?;
                let shadow = self.accounts_file("/etc/shadow").map_err(failed)?;
                let (p, s) = model::with_account(&passwd, &shadow, account, uid);
                self.root
                    .write_atomic("/etc/shadow", s.as_bytes(), 0o600)
                    .and_then(|()| self.root.write_atomic("/etc/passwd", p.as_bytes(), 0o644))
                    .map_err(failed)?;
            }
        }
        Ok(())
    }

    async fn drop_accounts(&self, names: &[String]) -> io::Result<()> {
        let Some(_lock) = self.passwd_lock().await else {
            return Err(io::ErrorKind::ResourceBusy.into());
        };
        let passwd = self.accounts_file("/etc/passwd")?;
        let shadow = self.accounts_file("/etc/shadow")?;
        self.root.write_atomic(
            "/etc/shadow",
            model::without_users(&shadow, names).as_bytes(),
            0o600,
        )?;
        self.root.write_atomic(
            "/etc/passwd",
            model::without_users(&passwd, names).as_bytes(),
            0o644,
        )
    }

    /// `rescan`: the media server reads every folder again (its database
    /// deleted, then it starts afresh), only while it's on.
    pub async fn rescan(&self) -> Value {
        if self.setting("milkflint", "storage", "media").as_deref() != Some("1") {
            return failed("The media server is off.");
        }
        let Some(db) = model::minidlna_db(self.setting("minidlna", "config", "db_dir").as_deref())
        else {
            return failed("The media server’s database is somewhere unusual: restart it instead.");
        };
        if !self.init("minidlna", "running").await {
            return failed("The media server isn’t running.");
        }
        let _: bool = self.init("minidlna", "stop").await;
        std::fs::remove_file(self.root.path(&db)).unwrap_or(());
        if self.init("minidlna", "start").await {
            done()
        } else {
            failed("The media server didn’t start again.")
        }
    }

    /// Mounts a USB drive's volume at `/mnt/<UUID>` (the hotplug tool's
    /// `add`): only one in a format the router reads, and not mounted yet.
    /// NTFS that ntfs3 won't mount read-write (Windows didn't finish with
    /// it) mounts read-only. Its mount point is made for it and goes with
    /// it: one that's there already and not empty (or something else's
    /// mount point: a drive with the same UUID) isn't used; the device's
    /// name is then tried. None while they're held unmounted ([`HOLD`]), nor
    /// one of a drive that's being removed safely.
    pub async fn mount_add(&self, name: &str) -> Mounted {
        if self.root.exists(HOLD) {
            return Mounted::Not;
        }
        let Some(dev) = model::parse_dev(name) else {
            return Mounted::Not;
        };
        let Some(_drive) = self.lock_drive(&dev.disk, MOUNT_WAIT).await else {
            return Mounted::Not;
        };
        if !self.usb(name) || (dev.part.is_none() && !self.partitions(&dev.disk).is_empty()) {
            return Mounted::Not;
        }
        let device = format!("/dev/{name}");
        if self.mounts().iter().any(|m| m.device == device) {
            return Mounted::Already;
        }
        let info = self
            .block_infos()
            .await
            .into_iter()
            .find(|(d, _)| d == name)
            .map_or_else(BlockInfo::default, |(_, i)| i);
        let Some((fs, options)) = info.fs.as_deref().and_then(model::mount_as) else {
            return Mounted::Not;
        };
        let mounts = self.mounts();
        let places = [
            model::mount_dir(info.uuid.as_deref(), name),
            format!("{}/{name}", model::MNT),
        ];
        let free = |t: &String| !mounts.iter().any(|m| m.target == *t) && self.free_dir(t);
        let Some(target) = places.into_iter().find(free) else {
            self.log(&format!("{name}: no free mount point")).await;
            return Mounted::Not;
        };
        if std::fs::create_dir_all(self.root.path(&target)).is_err() {
            return Mounted::Not;
        }
        let mount = |opts: String| {
            Cmd::new("/bin/mount")
                .args(["-t", fs, "-o", &opts, &device, &target])
                .timeout(Duration::from_secs(60))
        };
        let said = if self.succeeds(mount(options.to_owned())).await {
            Some(format!("{name} ({fs}) mounted at {target}"))
        } else if fs == "ntfs3" && self.succeeds(mount(format!("ro,{options}"))).await {
            Some(format!(
                "{name} (NTFS) mounted read-only at {target}: Windows didn’t finish with it"
            ))
        } else {
            None
        };
        if let Some(line) = said {
            // pulled out, or all of them unmounted for a low battery, while
            // this one was being mounted: nobody saw it to unmount it
            if self.root.exists(HOLD) || !self.usb(name) {
                self.mount_remove(name).await;
                return Mounted::Not;
            }
            self.log(&line).await;
            return Mounted::Now;
        }
        // the empty mount point, so nothing is ever written to the router's own storage there
        std::fs::remove_dir(self.root.path(&target)).unwrap_or(());
        self.log(&format!("{name} ({fs}) couldn’t be mounted"))
            .await;
        Mounted::Not
    }

    /// The media server reads every drive again when one was mounted while
    /// it runs (it doesn't see a drive mounted on a folder it watches): as
    /// the page's Rescan, nothing when it's off or not running.
    pub async fn media_follows(&self) {
        if self.setting("milkflint", "storage", "media").as_deref() == Some("1")
            && self.init("minidlna", "running").await
        {
            self.log("a drive was mounted: the media server reads the drives again")
                .await;
            let _: Value = self.rescan().await;
        }
    }

    /// Unmounts a volume that went (the hotplug tool's `remove`).
    pub async fn mount_remove(&self, name: &str) {
        if model::parse_dev(name).is_none() {
            return;
        }
        let device = format!("/dev/{name}");
        for m in self.mounts().into_iter().filter(|m| m.device == device) {
            if m.target.starts_with("/mnt/") {
                let _: bool = self
                    .succeeds(Cmd::new("/bin/umount").args(["-l", &m.target]))
                    .await;
                self.remove_mount_point(&m);
            }
        }
    }

    /// Whether a mount point can be made at `target`: nothing there, or an
    /// empty folder (not a link).
    fn free_dir(&self, target: &str) -> bool {
        let path = self.root.path(target);
        match std::fs::symlink_metadata(&path) {
            Err(e) => e.kind() == io::ErrorKind::NotFound,
            Ok(m) => m.is_dir() && std::fs::read_dir(&path).is_ok_and(|mut d| d.next().is_none()),
        }
    }

    /// The empty folders under /mnt that nothing is mounted on: left by a
    /// power cut (the mount points are folders on the router's own
    /// storage). Gone, so a share or media folder whose drive isn't
    /// plugged in finds no folder at all, rather than an empty one where
    /// what's written would land on the router. A folder with something in
    /// it is left alone; an empty one someone made under /mnt by hand goes
    /// too (/mnt is the drives' place).
    pub fn clean_mnt(&self) {
        let targets: Vec<String> = self.mounts().into_iter().map(|m| m.target).collect();
        for n in self.root.list(model::MNT) {
            let t = format!("{}/{n}", model::MNT);
            let path = self.root.path(&t);
            if !targets.contains(&t) && std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
                // only an empty one goes
                std::fs::remove_dir(&path).unwrap_or(());
            }
        }
    }

    /// Every USB drive's volumes mounted (at start: the ones plugged in at
    /// boot); how many were mounted now. If it's `alone` ([`MOUNT_LOCK`]),
    /// the empty leftovers under /mnt are cleared away first: one of them
    /// may be the mount point another has just made.
    pub async fn mount_all(&self, alone: bool) -> usize {
        if alone {
            self.clean_mnt();
        }
        let mut now = 0usize;
        for disk in self.disks() {
            for v in self.volumes(&disk) {
                if self.mount_add(&v).await == Mounted::Now {
                    now = now.saturating_add(1);
                }
            }
        }
        now
    }

    /// Every USB drive unmounted (at shutdown), lazily when one is busy: all
    /// at the same time, as a slow one can take longer than there is.
    pub async fn unmount_all(&self) {
        let mut drives: BTreeMap<String, Vec<Mount>> = BTreeMap::new();
        for m in self.usb_mounts() {
            let dev = m.device.strip_prefix("/dev/").and_then(model::parse_dev);
            if let Some(dev) = dev {
                drives.entry(dev.disk).or_default().push(m);
            }
        }
        let mut drives: Vec<_> = drives
            .into_values()
            .map(|volumes| Box::pin(self.unmount_volumes(volumes)))
            .collect();
        poll_fn(|cx| {
            drives.retain_mut(|drive| drive.as_mut().poll(cx).is_pending());
            if drives.is_empty() {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
        self.clean_mnt();
    }

    /// A drive's volumes unmounted, the last one mounted first: it can be
    /// inside another.
    async fn unmount_volumes(&self, volumes: Vec<Mount>) {
        let mut busy = false;
        for m in volumes.iter().rev() {
            if !self.umount(m).await {
                let _: bool = self
                    .succeeds(Cmd::new("/bin/umount").args(["-l", &m.target]))
                    .await;
                self.remove_mount_point(m);
                busy = true;
            }
        }
        // what has it open keeps it: only this writes it out
        if busy {
            let _: bool = self.succeeds(Cmd::new("/bin/sync")).await;
        }
    }
}
