//! What's set up: the pairs of networks, and which services cross each.

use std::collections::BTreeSet;
use std::net::{Ipv4Addr, Ipv6Addr};

use milkflint_sys::uci::{Package, Section, values};

/// Multicast DNS's port and groups (RFC 6762).
pub const PORT: u16 = 5353;
pub const GROUP_V4: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
pub const GROUP_V6: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 0xfb);

/// The largest message: 9000 bytes with its IPv6 and UDP headers
/// (RFC 6762, 17).
pub const MAX_PAYLOAD: usize = 9000 - 40 - 8;

/// The "common" services: what finds speakers, TVs, smart-home hubs,
/// printers and scanners. The page names the same.
pub const COMMON: [&str; 14] = [
    // AirPlay
    "_airplay._tcp",
    "_raop._tcp",
    // Chromecast
    "_googlecast._tcp",
    // HomeKit and Matter
    "_hap._tcp",
    "_hap._udp",
    "_matter._tcp",
    "_matterc._udp",
    // printers and their scanners
    "_ipp._tcp",
    "_ipps._tcp",
    "_printer._tcp",
    "_pdl-datastream._tcp",
    "_uscan._tcp",
    // Spotify Connect and Sonos
    "_spotify-connect._tcp",
    "_sonos._tcp",
];

/// Which services cross a pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Filter {
    All,
    /// These, as `_ipp._tcp`, in lower case.
    Only(BTreeSet<String>),
}

impl Filter {
    fn common() -> Self {
        Self::Only(COMMON.iter().map(|&s| s.to_owned()).collect())
    }

    /// Both filters' services.
    fn merge(&mut self, other: Self) {
        match (&mut *self, other) {
            (Self::Only(mine), Self::Only(theirs)) => mine.extend(theirs),
            _ => *self = Self::All,
        }
    }
}

/// `_ipp._tcp` in lower case, from a service type as typed; `None` for
/// anything else.
pub fn service(text: &str) -> Option<String> {
    let text = text.to_ascii_lowercase();
    let (name, protocol) = text.split_once('.')?;
    let label = name.strip_prefix('_')?;
    let plain = !label.is_empty()
        && label.len() <= 62
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    (plain && matches!(protocol, "_tcp" | "_udp")).then_some(text)
}

/// Two devices that discovery passes between.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub a: String,
    pub b: String,
    pub filter: Filter,
}

/// A device name the kernel takes, without what would split a pair's
/// argument.
fn device_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 15
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'@'))
        && !name.starts_with('@')
}

impl Link {
    /// The pair as one word: `br-lan,br-net1,common`, `…,all`, or the
    /// custom list's services in place of the last.
    pub fn to_arg(&self) -> String {
        let services = match &self.filter {
            Filter::All => "all".to_owned(),
            Filter::Only(_) if self.filter == Filter::common() => "common".to_owned(),
            Filter::Only(s) => s.iter().map(String::as_str).collect::<Vec<_>>().join(","),
        };
        format!("{},{},{services}", self.a, self.b)
    }

    /// The pair [`Link::to_arg`] wrote.
    pub fn from_arg(arg: &str) -> Option<Self> {
        let mut parts = arg.splitn(3, ',');
        let (a, b, services) = (parts.next()?, parts.next()?, parts.next()?);
        let filter = match services {
            "all" => Filter::All,
            "common" => Filter::common(),
            list => Filter::Only(list.split(',').map(service).collect::<Option<_>>()?),
        };
        (device_name(a) && device_name(b) && a != b).then(|| Self {
            a: a.to_owned(),
            b: b.to_owned(),
            filter,
        })
    }
}

/// The device a logical network is on, while it's there to serve.
fn device_of<'a>(network: &'a Package, name: &str) -> Option<&'a str> {
    let interface = network.section(name).filter(|s| s.stype == "interface")?;
    if interface.get_str("disabled") == Some("1") {
        return None;
    }
    interface.get_str("device").filter(|d| device_name(d))
}

fn filter_of(link: &Section) -> Filter {
    match link.get_str("services") {
        Some("all") => Filter::All,
        // nothing readable in the list: nothing crosses, never everything
        Some("custom") => Filter::Only(
            values(link.get("service"))
                .iter()
                .filter_map(|s| service(s))
                .collect(),
        ),
        _ => Filter::common(),
    }
}

/// The pairs to serve.
///
/// None while off or in access point mode (the main router owns the subnets
/// then). A pair naming a network that isn't there
/// is left out; two naming the same devices are one, with both's services.
pub fn plan(milkflint: Option<&Package>, network: Option<&Package>) -> Vec<Link> {
    let (Some(milkflint), Some(network)) = (milkflint, network) else {
        return Vec::new();
    };
    let on = milkflint.get_str("mdns", "enabled") == Some("1");
    if !on || milkflint.get_str("mode", "mode") == Some("ap") {
        return Vec::new();
    }
    let mut links: Vec<Link> = Vec::new();
    for (_, section) in milkflint.of_type("mdns_link") {
        let networks = values(section.get("network"));
        let [first, second] = networks.as_slice() else {
            continue;
        };
        let (Some(a), Some(b)) = (device_of(network, first), device_of(network, second)) else {
            continue;
        };
        let filter = filter_of(section);
        if a == b || filter == Filter::Only(BTreeSet::new()) {
            continue;
        }
        let (a, b) = if a < b { (a, b) } else { (b, a) };
        match links.iter_mut().find(|l| l.a == a && l.b == b) {
            Some(link) => link.filter.merge(filter),
            None => links.push(Link {
                a: a.to_owned(),
                b: b.to_owned(),
                filter,
            }),
        }
    }
    links
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use super::*;

    const NETWORK: &str = "
config interface 'lan'
    option device 'br-lan.1'
config interface 'net1'
    option device 'br-net1'
config interface 'net2'
    option device 'br-net2'
config interface 'guest'
    option device 'br-guest'
config interface 'off'
    option device 'br-off'
    option disabled '1'
config interface 'alias'
    option device '@lan'
";

    fn planned(milkflint: &str) -> Vec<String> {
        let m = Package::parse("milkflint", milkflint).unwrap();
        let n = Package::parse("network", NETWORK).unwrap();
        plan(Some(&m), Some(&n)).iter().map(Link::to_arg).collect()
    }

    const ON: &str = "config mdns 'mdns'\n option enabled '1'\n";

    fn link(a: &str, b: &str, rest: &str) -> String {
        format!("config mdns_link\n list network '{a}'\n list network '{b}'\n{rest}")
    }

    #[test]
    fn off_unless_turned_on_and_never_in_access_point_mode() {
        let one = link("lan", "net1", "");
        assert_eq!(planned(&one), [""; 0]);
        assert_eq!(
            planned(&format!("config mdns 'mdns'\n option enabled '0'\n{one}")),
            [""; 0]
        );
        assert_eq!(planned(&format!("{ON}{one}")), ["br-lan.1,br-net1,common"]);
        let ap = format!("{ON}{one}config mode 'mode'\n option mode 'ap'\n");
        assert_eq!(planned(&ap), [""; 0]);
        assert_eq!(plan(None, None), []);
    }

    #[test]
    fn only_what_someone_paired() {
        // the guest network is there, and in no pair
        let text = format!("{ON}{}", link("lan", "net1", ""));
        assert!(!planned(&text).join(" ").contains("guest"));
    }

    #[test]
    fn each_pairs_services() {
        let text = format!(
            "{ON}{}{}",
            link("lan", "net1", " option services 'all'\n"),
            link(
                "net2",
                "lan",
                " option services 'custom'\n list service '_IPP._tcp'\n list service 'nonsense'\n list service '_x._udp'\n"
            ),
        );
        assert_eq!(
            planned(&text),
            ["br-lan.1,br-net1,all", "br-lan.1,br-net2,_ipp._tcp,_x._udp"]
        );
    }

    #[test]
    fn pairs_that_cant_be_served_are_left_out() {
        let text = [
            ON.to_owned(),
            link("lan", "gone", ""),
            link("lan", "off", ""),
            link("lan", "alias", ""),
            link("lan", "lan", ""),
            // a custom list with nothing in it
            link("lan", "net1", " option services 'custom'\n"),
            "config mdns_link\n list network 'lan'\n".to_owned(),
        ]
        .concat();
        assert_eq!(planned(&text), [""; 0]);
    }

    #[test]
    fn a_pair_written_twice_is_one() {
        let custom = " option services 'custom'\n list service '_a._tcp'\n";
        let other = " option services 'custom'\n list service '_b._tcp'\n";
        let text = format!(
            "{ON}{}{}",
            link("lan", "net1", custom),
            link("net1", "lan", other)
        );
        assert_eq!(planned(&text), ["br-lan.1,br-net1,_a._tcp,_b._tcp"]);
        let with_all = format!(
            "{ON}{}{}",
            link("lan", "net1", custom),
            link("lan", "net1", " option services 'all'\n")
        );
        assert_eq!(planned(&with_all), ["br-lan.1,br-net1,all"]);
    }

    #[test]
    fn arguments_read_back() {
        for arg in ["br-lan,br-net1,common", "a,b,all", "a,b,_ipp._tcp,_x._udp"] {
            assert_eq!(Link::from_arg(arg).unwrap().to_arg(), arg);
        }
        for bad in [
            "",
            "a,b",
            "a,a,all",
            "a,b,",
            "a,b,ipp",
            "a b,c,all",
            "@lan,b,all",
            "abcdefghijklmnop,b,all",
        ] {
            assert_eq!(Link::from_arg(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn service_types() {
        assert_eq!(service("_Matter._TCP").unwrap(), "_matter._tcp");
        for bad in [
            "_ipp",
            "ipp._tcp",
            "_._tcp",
            "_a b._tcp",
            "_ipp._sctp",
            "_a._tcp.local",
        ] {
            assert_eq!(service(bad), None, "{bad:?}");
        }
        for s in COMMON {
            assert_eq!(service(s).as_deref(), Some(s));
        }
    }
}
