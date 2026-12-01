//! `/cgi-bin/milkflint-device-control`: tells the requesting browser its own
//! IP address and (from the kernel neighbour table) MAC address.
//!
//! `POST`, `Content-Type: application/json` -> `{"ip", "mac"}` or `{"ip"}` or `{}`.

use std::io::Write;
use std::net::IpAddr;

use milkflint_core::cgi;
use milkflint_sys::netlink;
use serde_json::json;

use super::model::is_mac;

/// Strips IPv4-mapped IPv6 prefix (`::ffff:192.168.1.5` -> `192.168.1.5`).
pub fn normalize_remote_addr(raw: &str) -> &str {
    raw.strip_prefix("::ffff:")
        .filter(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
        .unwrap_or(raw)
}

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

/// Pure CGI handler taking environment values and neighbour entries (for tests).
pub fn handle(
    method: &str,
    content_type: &str,
    remote_addr: &str,
    neighbors: &[netlink::Neighbor],
    out: &mut impl Write,
) {
    if method != "POST" {
        cgi::write_reply(
            out,
            "405 Method Not Allowed",
            &json!({ "error": "POST only" }),
            None,
        );
        return;
    }
    if !cgi::is_json_type(content_type) {
        cgi::write_reply(
            out,
            "415 Unsupported Media Type",
            &json!({ "error": "application/json only" }),
            None,
        );
        return;
    }
    let ip = normalize_remote_addr(remote_addr);
    let valid_ip = !ip.is_empty()
        && ip
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.');
    if !valid_ip {
        cgi::write_reply(out, "200 OK", &json!({}), None);
        return;
    }
    let body = mac_for_ip(ip, neighbors).map_or_else(
        || json!({ "ip": ip }),
        |mac| json!({ "ip": ip, "mac": mac }),
    );
    cgi::write_reply(out, "200 OK", &body, None);
}

/// Live CGI entrypoint invoked via `/www/cgi-bin/milkflint-device-control`.
pub fn main(out: &mut impl Write) -> u8 {
    let method = std::env::var("REQUEST_METHOD").unwrap_or_default();
    let content_type = std::env::var("CONTENT_TYPE").unwrap_or_default();
    let remote_addr = std::env::var("REMOTE_ADDR").unwrap_or_default();
    let mut neighs = netlink::neighbors(netlink::AF_INET).unwrap_or_default();
    neighs.extend(netlink::neighbors(netlink::AF_INET6).unwrap_or_default());
    handle(&method, &content_type, &remote_addr, &neighs, out);
    0
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use std::net::{IpAddr, Ipv4Addr};

    use super::*;

    #[test]
    fn enforces_post_and_json_content_type() {
        let mut get_buf = Vec::new();
        handle("GET", "application/json", "192.168.1.5", &[], &mut get_buf);
        assert!(
            String::from_utf8(get_buf)
                .unwrap()
                .starts_with("Status: 405")
        );

        let mut ct_buf = Vec::new();
        handle("POST", "text/plain", "192.168.1.5", &[], &mut ct_buf);
        assert!(
            String::from_utf8(ct_buf)
                .unwrap()
                .starts_with("Status: 415")
        );
    }

    #[test]
    fn returns_normalized_ip_and_mac_from_neighbors() {
        let neighs = vec![netlink::Neighbor {
            family: netlink::AF_INET,
            ifindex: 2,
            state: 2,
            dst: Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50))),
            lladdr: Some(vec![0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01]),
            confirmed: Some(50),
        }];
        let mut buf = Vec::new();
        handle(
            "POST",
            "application/json; charset=utf-8",
            "::ffff:192.168.1.50",
            &neighs,
            &mut buf,
        );
        let text = String::from_utf8(buf).unwrap();
        assert!(text.contains("Status: 200 OK"));
        assert!(text.contains("\"ip\": \"192.168.1.50\""));
        assert!(text.contains("\"mac\": \"aa:bb:cc:dd:ee:01\""));
    }
}
