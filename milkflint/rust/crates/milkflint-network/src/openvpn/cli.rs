//! The feature's tools:
//!
//! ```text
//! ovpn-sync                        the settings' files and restarts (from
//!                                  /etc/init.d/milkflint-openvpn)
//! ovpn-sync restart <tunnel> <pid> a tunnel restarted for new credentials,
//!                                  once OpenWrt's init has written them
//! ovpn-event                       a client tunnel's state (from
//!                                  /etc/hotplug.d/openvpn/50-milkflint)
//! ```

use std::ffi::OsString;
use std::time::Duration;

use milkflint_sys::{Runner, block_on};
use milkflint_ubus::Bus;

use super::service::Env;
use super::{event, names, sync};
use crate::with_bus;

/// How long `ovpn-sync restart` waits for the credentials files.
const RESTART_WAIT: Duration = Duration::from_secs(60);

fn texts(args: &[OsString]) -> Vec<String> {
    args.iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

/// `ovpn-sync [restart <tunnel> <pid>]`.
pub fn ovpn_sync_main(args: &[OsString]) -> u8 {
    with_bus(async |bus| ovpn_sync(&Env::system(), bus, args).await).unwrap_or(1)
}

async fn ovpn_sync<R: Runner>(env: &Env<R>, bus: &Bus, args: &[OsString]) -> u8 {
    match texts(args).as_slice() {
        [] => {
            let _ = sync::sync(env, bus).await;
            0
        }
        [cmd, tunnel, pid] if cmd == "restart" && names::is_tunnel(tunnel) => {
            let Ok(pid) = pid.parse::<i64>() else {
                return 2;
            };
            u8::from(!sync::restart(env, bus, tunnel, pid, RESTART_WAIT).await)
        }
        _ => 2,
    }
}

/// `ovpn-event [restore <iface>]`: OpenVPN's environment in, the tunnel's
/// state out; or `restore <iface>` from iface hotplug after `netifd` claims a
/// `proto 'none'` OpenVPN device.
pub fn ovpn_event_main(args: &[OsString]) -> u8 {
    let vars: Vec<(String, String)> = std::env::vars_os()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .collect();
    block_on(ovpn_event(&Env::system(), args, &vars)).unwrap_or(1)
}

async fn ovpn_event<R: Runner>(env: &Env<R>, args: &[OsString], vars: &[(String, String)]) -> u8 {
    match texts(args).as_slice() {
        [] => {
            let _ = event::handle(env, vars).await;
            0
        }
        [cmd, iface]
            if cmd == "restore" && (names::is_tunnel(iface) || names::is_server(iface)) =>
        {
            let _ = event::restore(env, iface).await;
            0
        }
        _ => 2,
    }
}

#[cfg(test)]
#[allow(
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "tests"
)]
mod tests;
