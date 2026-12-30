//! Feature "airtime": the airtime fairness service and its object.
//!
//! `airtime` (procd service `milkflint-airtime`) and `milkflint.airtime`
//! for the Wi-Fi page. Replaces `features/airtime/bin/airtime`,
//! `airtime-policy.uc`, `airtime-read.uc` and `rpcd.uc`.
//!
//! Once a second it looks at every Wi-Fi device's link and, on the bands
//! whose policy is on (`milkflint.wifi.airtime_<band>` "1"; off on a new
//! install), gives a device with a poor link a smaller share of the air
//! ([`policy`] says how, [`service`] what it sets). With every band off it
//! idles and measures nothing, the page open or not.
//!
//! ```text
//! airtime              the service (procd runs it)
//! airtime once FILE    a test: the passes in FILE, nothing set on the
//!                      router, the last state printed (as the ucode did)
//! ```

pub mod driver;
pub mod num;
pub mod once;
pub mod pass;
pub mod policy;
pub mod read;
pub mod service;
pub mod wire;

use std::ffi::OsString;
use std::future::Future;
use std::io::Write;

use milkflint_sys::{Host, Root};
use milkflint_ubus::{Bus, Object};

/// The feature's object.
pub fn objects() -> Vec<Object> {
    service::objects_with(Host::system())
}

/// The service, until `stop`.
pub async fn run(bus: &Bus, stop: impl Future<Output = ()>) {
    let host = Host::system();
    let mut drv = driver::System::new(host.root.clone());
    service::run(&host, bus, &mut drv, stop).await;
}

/// `airtime once FILE`; `None` for any other arguments (the service).
pub fn once_main(args: &[OsString], out: &mut impl Write, err: &mut impl Write) -> Option<u8> {
    let (first, rest) = args.split_first()?;
    if first != "once" {
        return None;
    }
    let mut drv = driver::System::new(Root::system());
    let state = rest.first().map_or_else(
        || Err("once: no file given".to_owned()),
        |file| once::once(&file.to_string_lossy(), &mut drv),
    );
    Some(match state {
        Ok(text) => {
            out.write_all(text.as_bytes()).unwrap_or(());
            0
        }
        Err(e) => {
            writeln!(err, "airtime: {e}").unwrap_or(());
            254
        }
    })
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects, reason = "tests")]
mod tests;
