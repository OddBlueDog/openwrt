//! Feature "storage": USB drives, file sharing and the media server (the
//! USB storage page).
//!
//! `milkflint.storage` lists the USB drives (each volume's name, format,
//! size, use, mount and whether it's read-only and why) and the two
//! services' state, lists a drive's folders for the page's folder picker,
//! sets the sharing account's password, and does Safely remove and the
//! media server's rescan. Nothing here formats or erases a drive: a drive
//! in a format the router can't read is formatted on a computer. The page
//! writes its settings to UCI; the
//! feature's init (`/etc/init.d/milkflint-storage`) has Samba, wsdd2 and
//! minidlna follow them.
//!
//! `storage-mount`, run by the feature's hotplug script and its init,
//! mounts USB drives at `/mnt/<UUID>` as they're plugged in. It replaces
//! block-mount's `anon_mount`, which mounts any unknown block device (the
//! router's own eMMC partitions too), and mounts NTFS that the kernel's
//! ntfs3 won't take read-write read-only instead of not at all. When it
//! mounts a drive while the media server runs, the media server reads the
//! drives again (it doesn't see a drive mounted on a folder it watches).
//! `storage-accounts prune`, run by the init on a settings change, removes
//! the sharing accounts no settings use any more.
//!
//! ```text
//! storage-mount add <device>      mount a USB drive's volume (hotplug)
//! storage-mount remove <device>   unmount one that went (hotplug)
//! storage-mount all               mount every USB drive not mounted yet
//! storage-mount unmount           unmount every USB drive (shutdown)
//! storage-accounts prune          remove the sharing accounts nothing uses
//! ```

pub mod model;
pub mod service;
pub mod wire;

use std::ffi::OsString;
use std::sync::Arc;
use std::time::Duration;

use milkflint_sys::{Host, Runner, block_on};
use milkflint_ubus::{HandlerError, NO_ARGS, Object};
use serde_json::Value;

use service::{EJECT_WAIT, Mounted, Storage};
use wire::{EJECT_POLICY, EjectArgs, FOLDERS_POLICY, FoldersArgs, PASSWORD_POLICY, PasswordArgs};

/// `milkflint.storage`, on `host`.
fn objects_with<R: Runner + 'static>(host: Host<R>) -> Vec<Object> {
    let s = Arc::new(Storage::new(host));
    let long = Duration::from_secs(90);
    vec![
        Object::new("milkflint.storage")
            .method_on(&s, "status", NO_ARGS, |s, call, (): ()| async move {
                Ok::<Value, HandlerError>(s.status(call.bus()).await)
            })
            .method_on(
                &s,
                "folders",
                FOLDERS_POLICY,
                |s, _, a: FoldersArgs| async move {
                    s.folders(a.path.as_deref().unwrap_or_default()).await
                },
            )
            .method_on(
                &s,
                "password",
                PASSWORD_POLICY,
                |s, _, a: PasswordArgs| async move {
                    s.password(a.password.as_ref(), a.account.as_deref()).await
                },
            )
            .method_on_with_timeout(
                &s,
                "eject",
                EJECT_POLICY,
                EJECT_WAIT,
                |s, _, a: EjectArgs| async move { s.eject(a.device.as_deref()).await },
            )
            .method_on_with_timeout(&s, "rescan", NO_ARGS, long, |s, _, (): ()| async move {
                Ok::<Value, HandlerError>(s.rescan().await)
            }),
    ]
}

/// The feature's objects, on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Host::system())
}

/// What `storage-mount` was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
enum MountCmd {
    Add(String),
    Remove(String),
    All,
    Unmount,
}

/// `storage-mount`'s arguments; `None` for anything else.
fn mount_cmd(args: &[OsString]) -> Option<MountCmd> {
    let a: Vec<String> = args
        .iter()
        .map(|x| x.to_string_lossy().into_owned())
        .collect();
    match a.as_slice() {
        [c, d] if c == "add" => Some(MountCmd::Add(d.clone())),
        [c, d] if c == "remove" => Some(MountCmd::Remove(d.clone())),
        [c] if c == "all" => Some(MountCmd::All),
        [c] if c == "unmount" => Some(MountCmd::Unmount),
        _ => None,
    }
}

/// Runs one `storage-mount` command; whether it went through.
async fn mount<R: Runner>(s: &Storage<R>, cmd: &MountCmd) -> bool {
    let lock = match cmd {
        MountCmd::Add(_) | MountCmd::All => s.lock_for_mount().await,
        MountCmd::Remove(_) | MountCmd::Unmount => None,
    };
    let (ok, mounted) = match cmd {
        MountCmd::Add(d) => {
            let m = s.mount_add(d).await;
            (m != Mounted::Not, m == Mounted::Now)
        }
        MountCmd::Remove(d) => {
            s.mount_remove(d).await;
            (true, false)
        }
        MountCmd::All => (true, s.mount_all(lock.is_some()).await > 0),
        MountCmd::Unmount => {
            s.unmount_all().await;
            (true, false)
        }
    };
    drop(lock);
    if mounted {
        s.media_follows().await;
    }
    ok
}

/// The tool: exit 0 when done (a device it doesn't mount is done too), 1
/// when a mount failed, 2 for a wrong argument.
pub fn mount_main(args: &[OsString], err: &mut impl std::io::Write) -> u8 {
    let Some(cmd) = mount_cmd(args) else {
        err.write_all(b"usage: storage-mount add|remove <device> | all | unmount\n")
            .unwrap_or(());
        return 2;
    };
    let s = Storage::new(Host::system());
    u8::from(block_on(mount(&s, &cmd)) != Some(true))
}

/// `storage-accounts prune`: exit 0 when done, 2 for a wrong argument.
pub fn accounts_main(args: &[OsString], err: &mut impl std::io::Write) -> u8 {
    if args.len() != 1 || args.first().is_none_or(|a| a != "prune") {
        err.write_all(b"usage: storage-accounts prune\n")
            .unwrap_or(());
        return 2;
    }
    let s = Storage::new(Host::system());
    u8::from(block_on(s.prune_accounts()).is_none())
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::too_many_lines,
    reason = "tests"
)]
mod tests;
