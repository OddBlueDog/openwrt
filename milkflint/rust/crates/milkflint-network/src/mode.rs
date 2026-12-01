//! Feature "mode": main router or access point.
//!
//! Whether MilkFlint is the main router or an access point on another
//! router's network (`milkflint.mode`), and the switch between the two (`/usr/libexec/milkflint/mode-switch`, its own process, started
//! by the page's `switch`: it cuts the browser off). Replaces
//! `features/mode/{rpcd.uc, bin/mode-switch}`; `bin/mode-switch-watchdog`
//! (shell) stays.

pub mod model;
pub mod service;
pub mod switch;

pub use service::objects;
