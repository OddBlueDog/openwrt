//! Feature "device-control": `milkflint.devicecontrol` ubus object, the
//! `device-control` daemon/CLI (`restore`, `ntp`), and the
//! `/cgi-bin/milkflint-device-control` CGI.
//!
//! Replaces `features/device-control/{rpcd.uc, cgi, bin/device-control,
//! bin/device-control.uc}`.

pub mod cgi;
pub mod daemon;
pub mod model;
pub mod service;
pub mod wire;

pub use service::objects;
