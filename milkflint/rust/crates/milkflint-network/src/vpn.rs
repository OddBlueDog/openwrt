//! Feature "vpn" (Remote access and Send through a VPN).
//!
//! The page's object `milkflint.vpn`, the VPN client's tunnel watcher (`vpn-watch`), its DNS
//! forwarder's arguments and table (`vpn-dns`) and its sites that go direct
//! (`vpn-direct`). Replaces `features/vpn/rpcd.uc` and its `bin/`
//! (`vpn-watch`, `vpn-watch.uc`, `vpn-dns.uc`, `vpn-direct.uc`).

pub mod cli;
pub mod direct;
pub mod dns;
pub mod model;
pub mod service;
pub mod watch;
pub mod wire;

use milkflint_ubus::Object;

/// The feature's objects.
pub fn objects() -> Vec<Object> {
    service::objects(service::Env::system())
}
