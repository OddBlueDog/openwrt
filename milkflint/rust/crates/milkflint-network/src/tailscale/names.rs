//! The tailnet's names for devices at home.
//!
//! `nas.tail1234.ts.net` is answered by Tailscale on the router itself
//! (100.100.100.100), so dnsmasq is given a forward for the tailnet's ending
//! and told that its answers, private addresses, are meant:
//!
//! ```text
//! list server '/tail1234.ts.net/100.100.100.100'
//! list rebind_domain '/tail1234.ts.net/'
//! ```
//!
//! Plain OpenWrt settings (`LuCI` → DHCP and DNS → Forwards), kept over a
//! restart, so names work at once after one. Only the entries with
//! Tailscale's own address are this feature's; every other is left alone.

use milkflint_sys::uci::{Batch, Package, values};
use milkflint_sys::vpn::{TAILNET_DNS, tailnet_ending};

const PACKAGE: &str = "dhcp";
const DNSMASQ: &str = "@dnsmasq[0]";

/// An ending dnsmasq's config can hold: labels of letters, digits, `-` and
/// `_`, two at least.
fn is_ending(s: &str) -> bool {
    s.len() <= 253
        && s.contains('.')
        && s.split('.').all(|l| {
            !l.is_empty()
                && l.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
}

/// The changes that leave `/etc/config/dhcp` with one forward for `ending`,
/// or with none of this feature's (`None`); no changes when it's so already.
pub fn changes(dhcp: &Package, ending: Option<&str>) -> Option<Batch> {
    let ending = ending.filter(|e| is_ending(e));
    // no dnsmasq: another program answers DNS
    let _ = dhcp.of_type("dnsmasq").next()?;
    let servers = values(dhcp.get(DNSMASQ, "server"));
    let allowed = values(dhcp.get(DNSMASQ, "rebind_domain"));
    let had: Vec<String> = servers
        .iter()
        .filter_map(|s| tailnet_ending(s))
        .map(|d| format!("/{d}/"))
        .collect();

    let mut new_servers: Vec<String> = servers
        .iter()
        .filter(|s| tailnet_ending(s).is_none())
        .cloned()
        .collect();
    let mut new_allowed: Vec<String> = allowed
        .iter()
        .filter(|d| !had.contains(d))
        .cloned()
        .collect();
    if let Some(e) = ending {
        new_servers.push(format!("/{e}/{TAILNET_DNS}"));
        let entry = format!("/{e}/");
        if !new_allowed.contains(&entry) {
            new_allowed.push(entry);
        }
    }

    let mut b = Batch::new();
    for (option, was, now) in [
        ("server", &servers, &new_servers),
        ("rebind_domain", &allowed, &new_allowed),
    ] {
        if was == now {
            continue;
        }
        let _: &mut Batch = b.set_list_as_ucode(PACKAGE, DNSMASQ, option, now, !was.is_empty());
    }
    (!b.is_empty()).then_some(b)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::let_underscore_must_use,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use super::*;

    fn dhcp(options: &str) -> Package {
        Package::parse(
            "dhcp",
            &format!("config dnsmasq\n{options}config dhcp 'lan'\n"),
        )
        .unwrap()
    }

    fn script(options: &str, ending: Option<&str>) -> Option<String> {
        changes(&dhcp(options), ending).map(|b| b.script())
    }

    #[test]
    fn the_tailnets_names_forwarded() {
        let s = script(
            "\tlist server '9.9.9.9'\n\tlist server '/corp.example/10.0.0.1'\n",
            Some("tail1234.ts.net"),
        )
        .unwrap();
        assert!(s.contains("'9.9.9.9'") && s.contains("'/corp.example/10.0.0.1'"));
        assert!(s.contains("'/tail1234.ts.net/100.100.100.100'"));
        assert!(s.contains("rebind_domain") && s.contains("'/tail1234.ts.net/'"));
        assert!(s.contains("commit dhcp"));
    }

    const IN_PLACE: &str = "\tlist server '9.9.9.9'\n\tlist server '/tail1234.ts.net/100.100.100.100'\n\
         \tlist rebind_domain '/plex.direct/'\n\tlist rebind_domain '/tail1234.ts.net/'\n";

    #[test]
    fn nothing_to_do_writes_nothing() {
        assert_eq!(script(IN_PLACE, Some("tail1234.ts.net")), None);
        assert_eq!(script("\tlist server '9.9.9.9'\n", None), None);
        assert_eq!(script("", None), None);
        let none = Package::parse("dhcp", "config dhcp 'lan'\n").unwrap();
        assert!(changes(&none, Some("tail1234.ts.net")).is_none());
    }

    #[test]
    fn answers_that_are_let_through_already_are_not_listed_twice() {
        let options = "\tlist rebind_domain '/tail1.ts.net/'\n";
        let script = script(options, Some("tail1.ts.net")).unwrap();
        assert!(
            script.contains("server='/tail1.ts.net/100.100.100.100'"),
            "{script}"
        );
        assert!(!script.contains("rebind_domain"), "{script}");
    }

    #[test]
    fn another_tailnets_ending_takes_the_olds_place() {
        let s = script(IN_PLACE, Some("tail9.ts.net")).unwrap();
        assert!(!s.contains("tail1234") && s.contains("/tail9.ts.net/100.100.100.100"));
        assert!(s.contains("'/plex.direct/'"), "someone else's stays: {s}");
    }

    #[test]
    fn taken_away_whole() {
        let s = script(IN_PLACE, None).unwrap();
        assert!(!s.contains("tail1234") && s.contains("'9.9.9.9'") && s.contains("/plex.direct/"));
        let s = script(
            "\tlist server '/tail1234.ts.net/100.100.100.100'\n\tlist rebind_domain '/tail1234.ts.net/'\n",
            None,
        )
        .unwrap();
        assert!(s.contains("delete dhcp.@dnsmasq[0].server"));
        assert!(s.contains("delete dhcp.@dnsmasq[0].rebind_domain"));
    }

    #[test]
    fn an_ending_that_isnt_one_is_none() {
        for bad in ["", "net", "a b.c", "a/b.net", "a..net", "x.net'\nset"] {
            assert_eq!(script("", Some(bad)), None, "{bad}");
        }
    }
}
