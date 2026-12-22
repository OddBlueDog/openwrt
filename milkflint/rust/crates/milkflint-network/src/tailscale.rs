//! Feature "tailscale" (the Tailscale page): the router in a tailnet.
//!
//! OpenWrt's `tailscale` package runs the daemon; this is what MilkFlint
//! adds to it:
//!
//! - `milkflint.tailscale`, the page's object: where the router stands, the
//!   other devices, signing in with a link or a key, signing out, a ping
//!   and a check of the connection ([`service`]);
//! - `tailscale-keeper`, which keeps Tailscale as the page's settings have
//!   it and the tailnet's names answered at home ([`keeper`]).
//!
//! The settings are `milkflint.tailscale` ([`settings`]). The firewall and
//! routing they need is OpenWrt's own config, written by the page and read
//! by fw4 and netifd: Tailscale's own firewall rules are off, so there is
//! one firewall, the one the Firewall page and `LuCI` show.

pub mod keeper;
pub mod local;
pub mod names;
pub mod report;
pub mod service;
pub mod settings;
pub mod wire;

use std::sync::Arc;
use std::time::Duration;

use milkflint_sys::Runner;
use milkflint_ubus::{Call, HandlerError, NO_ARGS, Object};

use service::Env;

/// `milkflint.tailscale`.
pub fn objects_with<R: Runner + 'static>(env: Env<R>) -> Vec<Object> {
    let env = Arc::new(env);
    vec![
        Object::new("milkflint.tailscale")
            .method_on(&env, "status", NO_ARGS, |s, _: Call, (): ()| async move {
                Ok::<_, HandlerError>(s.status().await)
            })
            .method_on(
                &env,
                "exit_nodes",
                NO_ARGS,
                |s, _: Call, (): ()| async move { Ok::<_, HandlerError>(s.exit_nodes().await) },
            )
            .method_on(&env, "link", NO_ARGS, |s, _: Call, (): ()| async move {
                Ok::<_, HandlerError>(s.waiting_link().await)
            })
            .method_on_with_timeout(
                &env,
                "login",
                wire::LOGIN,
                Duration::from_secs(90),
                |s, _: Call, a| async move { Ok::<_, HandlerError>(s.login(a).await) },
            )
            .method_on_with_timeout(
                &env,
                "logout",
                NO_ARGS,
                Duration::from_secs(30),
                |s, _: Call, (): ()| async move { Ok::<_, HandlerError>(s.logout().await) },
            )
            .method_on_with_timeout(
                &env,
                "ping",
                wire::PING,
                Duration::from_secs(30),
                |s, _: Call, a: wire::PingArgs| async move {
                    Ok::<_, HandlerError>(s.ping(&a).await)
                },
            )
            .method_on_with_timeout(
                &env,
                "check",
                NO_ARGS,
                Duration::from_secs(40),
                |s, _: Call, (): ()| async move { Ok::<_, HandlerError>(s.check().await) },
            ),
    ]
}

/// The feature's objects, on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Env::system())
}
