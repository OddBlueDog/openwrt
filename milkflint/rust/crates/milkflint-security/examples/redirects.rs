//! Print the two DNS redirect tables for an offline `nft -c -f` check.
#![allow(
    unused_crate_dependencies,
    reason = "only the two ruleset builders are needed"
)]

use std::io::{self, Write as _};

use milkflint_security::{adguardhome, dnsfilter};
use serde_json::json;

fn main() -> io::Result<()> {
    let home = ["br-lan".to_owned()];
    let caught = ["br-guest".to_owned()];
    let vpn = json!({"wg_out": {
        "state": "tunnel", "mark": "0x10000000", "source": "router",
        "ids": ["192.0.2.1", "192.0.2.2", "192.0.2.2/31", "2001:db8::1", "2001:db8::/64"]
    }});
    let mut out = io::stdout().lock();
    out.write_all(adguardhome::model::ruleset(&home, &caught, Some(&vpn), Some("854")).as_bytes())?;
    let ports = dnsfilter::model::tunnel_ports(&[milkflint_sys::vpn::Tunnel::legacy()]);
    out.write_all(dnsfilter::model::ruleset(&home, &caught, &ports).as_bytes())
}
