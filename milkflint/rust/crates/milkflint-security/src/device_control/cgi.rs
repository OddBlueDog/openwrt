//! `/cgi-bin/milkflint-device-control`: tells the requesting browser its own
//! IP address and (from the kernel neighbour table) MAC address.
//!
//! `POST`, `Content-Type: application/json` -> `{"ip", "mac"}` or `{"ip"}` or `{}`.

use std::io::Write;
use std::net::IpAddr;

use milkflint_core::cgi;
use milkflint_sys::netlink;
use serde_json::{Value, json};

use super::model::is_mac;

/// Looks up the lower-case MAC of `ip` in a neighbour dump, as the ucode
/// read `ip neigh show IP`: the first entry it lists with a hardware
/// address decides, and it counts only if it's a MAC.
pub fn mac_for_ip(ip: &str, neighbors: &[netlink::Neighbor]) -> Option<String> {
    let target: IpAddr = ip.parse().ok()?;
    let mac = neighbors
        .iter()
        .filter(|n| n.dst == Some(target) && n.listed_by_ip_neigh())
        .find_map(netlink::Neighbor::lladdr_text)?;
    is_mac(&mac).then_some(mac)
}

/// The status and body for `req`, with the neighbour table.
fn answer(req: &cgi::Request, neighbors: &[netlink::Neighbor]) -> (&'static str, Value) {
    if let Err(refused) = cgi::check_post_json(req.method.as_deref(), req.content_type.as_deref()) {
        return refused;
    }
    let ip = cgi::client_ip(req.remote_addr.as_deref().unwrap_or_default());
    let valid_ip = !ip.is_empty()
        && ip
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.');
    let body = if !valid_ip {
        json!({})
    } else if let Some(mac) = mac_for_ip(ip, neighbors) {
        json!({ "ip": ip, "mac": mac })
    } else {
        json!({ "ip": ip })
    };
    ("200 OK", body)
}

/// Live CGI entrypoint invoked via `/www/cgi-bin/milkflint-device-control`.
pub fn main(out: &mut impl Write) -> u8 {
    let (status, body) = answer(&cgi::Request::from_env(), &netlink::all_neighbors());
    cgi::write_reply(out, status, &body, None);
    0
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;

    fn post(from: &str) -> cgi::Request {
        cgi::Request {
            method: Some("POST".to_owned()),
            content_type: Some("application/json; charset=utf-8".to_owned()),
            remote_addr: Some(from.to_owned()),
            ..cgi::Request::default()
        }
    }

    #[test]
    fn enforces_post_and_json_content_type() {
        let get = cgi::Request {
            method: Some("GET".to_owned()),
            ..post("192.168.1.5")
        };
        assert_eq!(
            answer(&get, &[]),
            ("405 Method Not Allowed", json!({ "error": "POST only" }))
        );
        let text = cgi::Request {
            content_type: Some("text/plain".to_owned()),
            ..post("192.168.1.5")
        };
        assert_eq!(
            answer(&text, &[]),
            (
                "415 Unsupported Media Type",
                json!({ "error": "application/json only" })
            )
        );
    }

    #[test]
    fn returns_normalized_ip_and_mac_from_neighbors() {
        let neighs = [netlink::Neighbor {
            family: netlink::AF_INET,
            ifindex: 2,
            state: 2,
            dst: Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50))),
            lladdr: Some(vec![0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01]),
            confirmed: Some(50),
        }];
        for (from, body) in [
            (
                "::ffff:192.168.1.50",
                json!({ "ip": "192.168.1.50", "mac": "aa:bb:cc:dd:ee:01" }),
            ),
            // not in the table; no address at all; not one
            ("192.168.1.51", json!({ "ip": "192.168.1.51" })),
            ("", json!({})),
            ("192.168.1.50 or so", json!({})),
            // made of an address's characters, but none
            ("dead.beef", json!({ "ip": "dead.beef" })),
        ] {
            assert_eq!(answer(&post(from), &neighs), ("200 OK", body), "{from}");
        }
    }
}
