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
use std::future::Future;
use std::time::Duration;

use milkflint_ubus::Bus;

use super::service::Env;
use super::{event, names, sync};

/// How long `ovpn-sync restart` waits for the credentials files.
const RESTART_WAIT: Duration = Duration::from_secs(60);

/// Runs `work` on a small runtime with a ubus connection.
fn with_bus<F, Fut>(work: F) -> Option<u8>
where
    F: FnOnce(Bus) -> Fut,
    Fut: Future<Output = u8>,
{
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    Some(rt.block_on(async move {
        let bus = Bus::start(Vec::new());
        let code = work(bus.clone()).await;
        bus.stop();
        code
    }))
}

/// `ovpn-sync [restart <tunnel> <pid>]`.
pub fn ovpn_sync_main(args: &[OsString]) -> u8 {
    let a: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let env = Env::system();
    match a.as_slice() {
        [] => with_bus(|bus| async move {
            let _ = sync::sync(&env, &bus).await;
            0
        })
        .unwrap_or(1),
        [cmd, tunnel, pid] if cmd == "restart" && names::is_tunnel(tunnel) => {
            let Ok(pid) = pid.parse::<i64>() else {
                return 2;
            };
            let tunnel = tunnel.clone();
            with_bus(|bus| async move {
                u8::from(!sync::restart(&env, &bus, &tunnel, pid, RESTART_WAIT).await)
            })
            .unwrap_or(1)
        }
        _ => 2,
    }
}

/// `ovpn-event`: OpenVPN's environment in, the tunnel's state out.
pub fn ovpn_event_main() -> u8 {
    let vars: Vec<(String, String)> = std::env::vars_os()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .collect();
    // a runtime only for the background reload's process
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 1;
    };
    let env = Env::system();
    rt.block_on(async move {
        let _ = event::handle(&env, &vars).await;
    });
    0
}
