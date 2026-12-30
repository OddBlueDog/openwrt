//! Feature "adguardhome": its page's ubus object, its monitor and its CGI.
//!
//! The `milkflint.adguardhome` ubus object (its page and the Dashboard), the `adguardhome-monitor` daemon (the DNS
//! redirect to it while it answers) and the `/cgi-bin/milkflint-adguardhome`
//! CGI (signing in to its web interface with MilkFlint's router login).
//!
//! Replaces `features/adguardhome/{rpcd.uc, cgi, bin/*}` including the
//! package updater's hook (`pkg-update.d/adguardhome`).

pub mod api;
pub mod cgi;
pub mod daemon;
pub mod model;
pub mod pkg_hook;
pub mod service;
pub mod vpn_args;
pub mod wire;
pub mod yaml;

pub use service::objects;

// The monitor, the page and the package hook can all remove the redirect.
async fn release_dns(root: &milkflint_sys::Root) {
    use crate::redirect::{Previous, handover};
    let port = model::DNS_PORT;
    handover(root, Previous::Filter(port..=port)).await;
}
