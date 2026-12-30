//! The firewall's zones and switches as fw4 reads them.

use crate::uci::{Package, Section, as_list};

/// fw4 rejects the whole section when a switch is a list or has an
/// unrecognised value. Only an omitted switch gets its default.
pub fn switch(s: &Section, key: &str, default: bool) -> Option<bool> {
    let Some(value) = s.get(key) else {
        return Some(default);
    };
    match value.as_str()? {
        "1" | "on" | "true" | "yes" => Some(true),
        "0" | "off" | "false" | "no" => Some(false),
        _ => None,
    }
}

/// Zones, rules and redirects are enabled by default.
pub fn enabled(s: &Section) -> bool {
    switch(s, "enabled", true) == Some(true)
}

/// A zone that masquerades in either address family.
pub fn masquerades(zone: &Section) -> bool {
    ["masq", "masq6"]
        .iter()
        .any(|key| switch(zone, key, false) == Some(true))
}

/// A zone name is a mandatory identifier in fw4.
fn identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || matches!(b, b'_' | b'.'))
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'.' | b'-'))
}

/// Whether a zone is on, with a valid name and masquerading switches.
pub fn active_zone(zone: &Section) -> bool {
    enabled(zone)
        && zone.get_str("name").is_some_and(identifier)
        && switch(zone, "masq", false).is_some()
        && switch(zone, "masq6", false).is_some()
}

/// Enabled zones with a name and valid masquerading settings, in config order.
pub fn active(firewall: Option<&Package>) -> impl Iterator<Item = &Section> {
    firewall
        .into_iter()
        .flat_map(|fw| fw.of_type("zone"))
        .map(|(_, z)| z)
        .filter(|z| active_zone(z))
}

/// An enabled redirect made by the DNS page to intercept DNS queries.
pub fn dns_intercept(r: &Section) -> bool {
    let word = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_';
    enabled(r)
        && r.name
            .strip_prefix("milkflint_dns_intercept")
            .is_some_and(|rest| {
                rest.is_empty()
                    || rest
                        .strip_prefix('_')
                        .is_some_and(|s| !s.is_empty() && s.bytes().all(word))
            })
}

/// The networks of the inside zones, each once, in the order met.
///
/// The active zones that don't masquerade (LAN, guests, subnets, Remote
/// access). A zone's networks are a list or one string of names.
pub fn inside_networks(firewall: Option<&Package>) -> Vec<String> {
    let mut nets: Vec<String> = Vec::new();
    for z in active(firewall).filter(|z| !masquerades(z)) {
        for n in as_list(z.get("network")) {
            if !n.is_empty() && !nets.contains(&n) {
                nets.push(n);
            }
        }
    }
    nets
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    reason = "tests"
)]
mod tests {
    use super::*;

    #[test]
    fn the_same_switches_and_network_words_as_fw4() {
        for (yes, no) in [("1", "0"), ("true", "false"), ("yes", "no"), ("on", "off")] {
            let text = format!(
                "config zone\n option name lan\n option enabled {yes}\n option network 'lan\tguest'\n\
                 config zone\n option name wan\n option masq {yes}\n option network uplink\n\
                 config zone\n option name wan6\n option masq6 {yes}\n option network uplink6\n\
                 config zone\n option name old\n option enabled {no}\n option network old\n"
            );
            let fw = Package::parse("firewall", &text).unwrap();
            assert_eq!(inside_networks(Some(&fw)), ["lan", "guest"], "{yes}, {no}");
        }
    }

    #[test]
    fn a_zone_fw4_rejects_cannot_supply_an_inside_or_outside_network() {
        for bad in [
            "option enabled 2",
            "list enabled 1",
            "option masq enabled",
            "option masq6 invalid",
            "list masq no",
            "option name 'two words'",
            "option name '123'",
        ] {
            let text = format!(
                "config zone\n option name home\n option network lan\n\
                 config zone\n option name wan\n option network uplink\n {bad}\n\
                 config zone\n option network unnamed\n"
            );
            let fw = Package::parse("firewall", &text).unwrap();
            assert_eq!(inside_networks(Some(&fw)), ["lan"], "{bad}");
            assert_eq!(active(Some(&fw)).count(), 1);
        }
    }

    #[test]
    fn inside_zones() {
        let fw = Package::parse(
            "firewall",
            "config zone\n\toption name 'lan'\n\tlist network 'lan'\n\tlist network 'lan6'\n\
             config zone\n\toption name 'wan'\n\toption masq '1'\n\toption network 'wan wan6'\n\
             config zone\n\toption name 'guest'\n\toption network 'guest  iot'\n\
             config zone\n\toption name 'again'\n\toption network 'lan'\n\
             config zone\n\toption name 'none'\n\
             config zone\n\toption name 'off'\n\toption enabled '0'\n\toption network 'off'\n",
        )
        .unwrap();
        assert_eq!(inside_networks(Some(&fw)), ["lan", "lan6", "guest", "iot"]);
        assert_eq!(inside_networks(None), Vec::<String>::new());
    }
}
