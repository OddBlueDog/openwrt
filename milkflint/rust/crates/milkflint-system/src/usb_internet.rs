//! Feature "usb-internet": a 4G or 5G modem, or a phone sharing its
//! connection, on the USB port.
//!
//! netifd connects them with its own protocols (`qmi`, `mbim`, `dhcp`). This
//! says what's plugged in and how a modem's signal is, holds the SIM's PIN and
//! is the only thing that sends it ([`guard`]), and on a plug event points the
//! interface at the device and starts it. It reads only when asked: nothing
//! here polls.
//!
//! It serves `milkflint.usbinternet`, and as a tool:
//!
//! ```text
//! usb-internet attach   from the hotplug scripts, when something is plugged in
//! ```

pub mod guard;
pub mod model;
pub mod modem;
pub mod netifd;
pub mod service;
pub mod umbim;
pub mod uqmi;
pub mod usb;
pub mod wire;

use std::ffi::OsString;
use std::io::{self, Write};
use std::sync::Arc;
use std::time::Duration;

use milkflint_sys::{Host, Runner, block_on};
use milkflint_ubus::{Call, HandlerError, NO_ARGS, Object, Status as UbusStatus};

use service::Service;
use wire::{CONNECT_POLICY, ConnectArgs, Status};

/// `milkflint.usbinternet`, on `host`.
pub fn objects_with<R: Runner + 'static>(host: Host<R>) -> Vec<Object> {
    let service = Arc::new(Service(host));
    vec![
        Object::new("milkflint.usbinternet")
            // a modem that's slow to answer takes several questions' time
            .method_on_with_timeout(
                &service,
                "status",
                NO_ARGS,
                Duration::from_secs(60),
                |s, _: Call, (): ()| async move { Ok::<Status, HandlerError>(s.status().await) },
            )
            .method_on_with_timeout(
                &service,
                "connect",
                CONNECT_POLICY,
                Duration::from_secs(90),
                |s, _: Call, a: ConnectArgs| async move {
                    s.connect(a.pin, a.confirm == Some(true))
                        .await
                        .map_err(|e| {
                            HandlerError::from(if e.kind() == io::ErrorKind::InvalidInput {
                                UbusStatus::InvalidArgument
                            } else {
                                UbusStatus::UnknownError
                            })
                        })
                },
            ),
    ]
}

/// The feature's objects, on the router.
pub fn objects() -> Vec<Object> {
    objects_with(Host::system())
}

/// `usb-internet attach`: its exit status.
pub fn main(args: &[OsString], err: &mut impl Write) -> u8 {
    if args != ["attach"] {
        err.write_all(b"usage: usb-internet attach\n").unwrap_or(());
        return 2;
    }
    let attached = block_on(Service(Host::system()).attach());
    u8::from(!matches!(attached, Some(Ok(()))))
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::panic_in_result_fn,
    clippy::unused_async_trait_impl,
    clippy::shadow_unrelated,
    clippy::assert_is_empty,
    reason = "tests"
)]
mod tests;
