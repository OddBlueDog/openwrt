//! Feature "openvpn" (OpenVPN on Remote access and Send through a VPN).
//!
//! OpenWrt's own `/etc/init.d/openvpn` runs the instances from
//! `/etc/config/openvpn`, which the pages write. This is what OpenWrt
//! doesn't have:
//!
//! - the page's object `milkflint.openvpn`: the instances' state (procd,
//!   kernel offload, the server's connected devices, a client tunnel's
//!   addresses, a problem from the log), the remote access server's
//!   certificates (`server_setup`, `device_new`, `device_files`), and a
//!   provider's file made safe and stored (`client_import`)
//! - `ovpn-sync`, run by `/etc/init.d/milkflint-openvpn`: the server's
//!   per-device files from the settings, a removed device sent away, a
//!   client tunnel restarted for new credentials, files no setting uses
//!   any more removed
//! - `ovpn-event`, run by `/etc/hotplug.d/openvpn/50-milkflint`: a client
//!   tunnel's addresses and DNS servers for the VPN's forwarder

pub mod cli;
pub mod event;
pub mod import;
pub mod names;
pub mod pki;
pub mod service;
pub mod status;
pub mod sync;
pub mod wire;

use milkflint_ubus::Object;

/// The feature's objects.
pub fn objects() -> Vec<Object> {
    service::objects(service::Env::system())
}
