//! Feature "airtime": the airtime fairness service and its object.
//!
//! `airtime` (procd service `milkflint-airtime`) and `milkflint.airtime`
//! for the Wi-Fi page. Replaces `features/airtime/bin/airtime`,
//! `airtime-policy.uc`, `airtime-read.uc` and `rpcd.uc`.
//!
//! Once a second it looks at every Wi-Fi device's link and, on the bands
//! whose policy is on (`milkflint.wifi.airtime_<band>` "1"; off on a new
//! install), gives a device with a poor link a smaller share of the air
//! ([`model`] says how, [`service`] what it sets). With every band off it
//! idles and measures nothing, the page open or not.
//!
//! ```text
//! airtime              the service (procd runs it)
//! airtime once FILE    a test: the passes in FILE, nothing set on the
//!                      router, the last state printed (as the ucode did)
//! ```

pub mod model;
pub mod service;
pub mod wire;

use std::ffi::OsString;
use std::future::Future;
use std::io::Write;

use milkflint_sys::{Root, SystemClock};
use milkflint_ubus::{Bus, Object};

/// The feature's object.
pub fn objects() -> Vec<Object> {
    service::objects(Root::system(), SystemClock)
}

/// The service, until `stop`.
pub async fn run(bus: &Bus, stop: impl Future<Output = ()>) {
    let root = Root::system();
    let mut drv = service::System::new(root.clone());
    service::run(&root, &SystemClock, bus, &mut drv, stop).await;
}

/// `airtime once FILE`; `None` for any other arguments (the service).
pub fn once_main(args: &[OsString], out: &mut impl Write, err: &mut impl Write) -> Option<u8> {
    let (first, rest) = args.split_first()?;
    if first != "once" {
        return None;
    }
    let Some(file) = rest.first() else {
        err.write_all(b"airtime: once: no file given\n")
            .unwrap_or(());
        return Some(254);
    };
    let mut drv = service::System::new(Root::system());
    Some(match service::once(&file.to_string_lossy(), &mut drv) {
        Ok(text) => {
            out.write_all(text.as_bytes()).unwrap_or(());
            0
        }
        Err(e) => {
            err.write_all(format!("airtime: {e}\n").as_bytes())
                .unwrap_or(());
            254
        }
    })
}

/// `milkflintd dev-airtime-trace FILE ROOT` (`rust/dev/airtime-compare`):
/// the passes in FILE applied with the driver's files under ROOT, every
/// write logged.
pub fn trace_main(file: &str, root: &str, out: &mut impl Write, err: &mut impl Write) -> u8 {
    match service::trace(&Root::at(root), file) {
        Ok(text) => {
            out.write_all(text.as_bytes()).unwrap_or(());
            0
        }
        Err(e) => {
            err.write_all(format!("airtime: {e}\n").as_bytes())
                .unwrap_or(());
            254
        }
    }
}

/// `milkflintd dev-airtime-nl80211 DEV [MAC WEIGHT]` (see
/// [`service::nl80211_report`]).
pub fn nl80211_main(args: &[OsString], out: &mut impl Write, err: &mut impl Write) -> u8 {
    let text: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let set = match text.as_slice() {
        [_] => None,
        [_, mac, weight] => {
            let Ok(w) = weight.parse() else {
                err.write_all(b"airtime: the weight is a number\n")
                    .unwrap_or(());
                return 2;
            };
            Some((mac.as_str(), w))
        }
        _ => {
            err.write_all(b"usage: milkflintd dev-airtime-nl80211 DEV [MAC WEIGHT]\n")
                .unwrap_or(());
            return 2;
        }
    };
    let dev = text.first().map_or("", String::as_str);
    let report = service::nl80211_report(&Root::system(), dev, set);
    out.write_all(report.as_bytes()).unwrap_or(());
    0
}
