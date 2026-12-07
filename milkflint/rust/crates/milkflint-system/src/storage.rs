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

use milkflint_sys::{Root, Runner, SystemRunner};
use milkflint_ubus::{Call, HandlerError, NO_ARGS, Object};
use serde_json::Value;

use service::{Gate, Mounted, Storage};
use wire::{EJECT_POLICY, EjectArgs, FOLDERS_POLICY, FoldersArgs, PASSWORD_POLICY, PasswordArgs};

/// `milkflint.storage`, reading and writing under `root`.
pub fn objects_with<R: Runner + 'static>(root: Root, runner: R) -> Vec<Object> {
    let shared = Arc::new(Storage {
        root,
        runner,
        gate: Gate::default(),
    });
    let (st, fo, pw, ej, re) = (
        Arc::clone(&shared),
        Arc::clone(&shared),
        Arc::clone(&shared),
        Arc::clone(&shared),
        shared,
    );
    vec![
        Object::new("milkflint.storage")
            .method("status", NO_ARGS, move |call: Call, (): ()| {
                let s = Arc::clone(&st);
                async move { Ok::<Value, HandlerError>(s.status(call.bus()).await) }
            })
            .method("folders", FOLDERS_POLICY, move |_: Call, a: FoldersArgs| {
                let s = Arc::clone(&fo);
                async move { s.folders(a.path.as_deref().unwrap_or_default()).await }
            })
            .method(
                "password",
                PASSWORD_POLICY,
                move |_: Call, a: PasswordArgs| {
                    let s = Arc::clone(&pw);
                    async move { s.password(a.password.as_ref(), a.account.as_deref()).await }
                },
            )
            .method_with_timeout(
                "eject",
                EJECT_POLICY,
                Duration::from_secs(90),
                move |_: Call, a: EjectArgs| {
                    let s = Arc::clone(&ej);
                    async move { s.eject(a.device.as_deref()).await }
                },
            )
            .method_with_timeout(
                "rescan",
                NO_ARGS,
                Duration::from_secs(90),
                move |_: Call, (): ()| {
                    let s = Arc::clone(&re);
                    async move { Ok::<Value, HandlerError>(s.rescan().await) }
                },
            ),
    ]
}

/// The feature's objects, on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Root::system(), SystemRunner)
}

/// What `storage-mount` was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MountCmd {
    Add(String),
    Remove(String),
    All,
    Unmount,
}

/// `storage-mount`'s arguments; `None` for anything else.
pub fn mount_cmd(args: &[OsString]) -> Option<MountCmd> {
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

/// What a `storage-mount` command did: whether it went through, and how
/// many volumes it mounted now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MountDone {
    pub ok: bool,
    pub mounted: usize,
}

/// Runs one `storage-mount` command.
pub async fn run_mount<R: Runner>(s: &Storage<R>, cmd: &MountCmd) -> MountDone {
    match cmd {
        MountCmd::Add(d) => {
            let m = s.mount_add(d).await;
            MountDone {
                ok: m != Mounted::Not,
                mounted: usize::from(m == Mounted::Now),
            }
        }
        MountCmd::Remove(d) => {
            s.mount_remove(d).await;
            MountDone {
                ok: true,
                mounted: 0,
            }
        }
        MountCmd::All => MountDone {
            ok: true,
            mounted: s.mount_all().await,
        },
        MountCmd::Unmount => {
            s.unmount_all().await;
            MountDone {
                ok: true,
                mounted: 0,
            }
        }
    }
}

/// The tool: exit 0 when done (a device it doesn't mount is done too), 1
/// when a mount failed, 2 for a wrong argument.
pub fn mount_main(args: &[OsString], err: &mut impl std::io::Write) -> u8 {
    let Some(cmd) = mount_cmd(args) else {
        err.write_all(b"usage: storage-mount add|remove <device> | all | unmount\n")
            .unwrap_or(());
        return 2;
    };
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 1;
    };
    let s = system();
    let ok = rt.block_on(async {
        // one at a time with Safely remove
        let lock = match &cmd {
            MountCmd::Add(_) | MountCmd::All => s.lock_for_mount().await,
            _ => None,
        };
        let done = run_mount(&s, &cmd).await;
        drop(lock);
        if done.mounted > 0 {
            s.media_follows().await;
        }
        done.ok
    });
    u8::from(!ok)
}

fn system() -> Storage<SystemRunner> {
    Storage {
        root: Root::system(),
        runner: SystemRunner,
        gate: Gate::default(),
    }
}

/// `storage-accounts prune`: exit 0 when done, 2 for a wrong argument.
pub fn accounts_main(args: &[OsString], err: &mut impl std::io::Write) -> u8 {
    if args.len() != 1 || args.first().is_none_or(|a| a != "prune") {
        err.write_all(b"usage: storage-accounts prune\n")
            .unwrap_or(());
        return 2;
    }
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 1;
    };
    let s = system();
    let _: Vec<String> = rt.block_on(s.prune_accounts());
    0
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
