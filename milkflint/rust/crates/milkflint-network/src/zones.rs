//! The firewall zones, as the connections reader and the devices-seen
//! recorder read them (`features/connections/bin/zones.uc` was the ucode
//! one).

use std::collections::HashSet;

use milkflint_sys::uci::{Package, UciValue};

/// The networks of the inside zones.
///
/// Every zone that doesn't masquerade (`masq` not `'1'`: LAN, guests,
/// Remote access) and isn't disabled (`enabled` not `'0'`). A zone's
/// `network` is a list, or one string of names split at single spaces.
pub fn inside_networks(firewall: Option<&Package>) -> HashSet<String> {
    let mut nets = HashSet::new();
    let Some(fw) = firewall else {
        return nets;
    };
    for (_, z) in fw.of_type("zone") {
        if z.get_str("masq") == Some("1") || z.get_str("enabled") == Some("0") {
            continue;
        }
        let names: Vec<&str> = match z.get("network") {
            Some(UciValue::List(l)) => l.iter().map(String::as_str).collect(),
            Some(UciValue::Single(s)) => s.split(' ').collect(),
            None => Vec::new(),
        };
        nets.extend(
            names
                .into_iter()
                .filter(|n| !n.is_empty())
                .map(str::to_owned),
        );
    }
    nets
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use super::*;

    #[test]
    fn inside_zones() {
        let fw = Package::parse(
            "firewall",
            "config zone\n\toption name 'lan'\n\tlist network 'lan'\n\tlist network 'lan6'\n\
             config zone\n\toption name 'wan'\n\toption masq '1'\n\toption network 'wan wan6'\n\
             config zone\n\toption name 'guest'\n\toption network 'guest  iot'\n\
             config zone\n\toption name 'off'\n\toption enabled '0'\n\toption network 'off'\n",
        )
        .unwrap();
        let mut got: Vec<String> = inside_networks(Some(&fw)).into_iter().collect();
        got.sort();
        assert_eq!(got, ["guest", "iot", "lan", "lan6"]);
        assert!(inside_networks(None).is_empty());
    }
}
