//! Who is filtered how, as values.
//!
//! Device control's people can have filtering of their own for their
//! devices, and a network for everyone on it; either can be kept from apps,
//! as Device control's service says at the moment. This turns those choices,
//! the lists and what the router knows of who has which address into the
//! policies the front reads.

use std::collections::{BTreeSet, HashMap};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use indexmap::IndexMap;
use mfdns_ctl::{
    APP_DOMAINS_MAX, AppDomain, Client, Flag, PROFILE_LISTS_MAX, PROFILES_MAX, Policies, Profile,
    Restrict, SUBNETS_MAX, Subnet,
};
use milkflint_core::names::{format_mac, parse_mac};
use milkflint_sys::netlink::Neighbor;
use milkflint_sys::uci::{Package, Section, values};
use serde_json::Value;

use super::model::{Entry, Wanted};
use crate::addresses::Addresses;
use crate::apps::{Catalog, Kept, KeptFile};

/// The catalog's group of the lists no one goes without.
const SECURITY: &str = "security";

/// What a person has chosen to have filtered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Filtering {
    /// What everyone gets.
    #[default]
    Everyone,
    /// Malware and phishing lists only, of the ones everyone gets.
    SecurityOnly,
    /// Nothing.
    Off,
}

/// The section type of a choice for everyone on a network.
const NETWORK: &str = "dnsfilter_network";

/// A Device control person, or a network, with a choice of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    /// Its section (`devctl_xxxx`, `net_<network>`).
    pub id: String,
    /// A person's devices; a network has none.
    pub macs: Vec<[u8; 6]>,
    /// The network (logical interface) a network's choice is for.
    pub network: Option<String>,
    pub filtering: Filtering,
    pub safe_search: bool,
    pub youtube: Restrict,
    /// Lists it has on top of everyone's.
    pub lists: Vec<String>,
    /// The apps it is kept from. `soon_at` is on the system's monotonic
    /// clock, as the front reads it.
    pub apps: Kept,
}

impl Group {
    /// A section's choice, for no one yet.
    fn chosen(section: &Section) -> Self {
        Self {
            id: section.name.clone(),
            macs: Vec::new(),
            network: None,
            filtering: match section.get_str("dns_mode") {
                Some("security") => Filtering::SecurityOnly,
                Some("off") => Filtering::Off,
                _ => Filtering::Everyone,
            },
            safe_search: section.get_str("safesearch") == Some("1"),
            youtube: match section.get_str("youtube") {
                Some("moderate") => Restrict::Moderate,
                Some("strict") => Restrict::Strict,
                _ => Restrict::Off,
            },
            lists: values(section.get("dns_list")),
            apps: Kept::default(),
        }
    }

    /// Whether its filtering is a choice, not what everyone gets: then it
    /// is instead of its network's.
    fn chose_filtering(&self) -> bool {
        self.filtering != Filtering::Everyone
            || self.safe_search
            || self.youtube != Restrict::Off
            || !self.lists.is_empty()
    }

    /// Whether it differs from what everyone gets, and is anyone's.
    fn applies(&self) -> bool {
        (self.chose_filtering() || self.apps.is_some())
            && !(self.macs.is_empty() && self.network.is_none())
    }

    /// What a device of both is given: the stricter of each choice.
    fn and(mut self, other: &Self) -> Self {
        self.filtering = match (self.filtering, other.filtering) {
            (Filtering::Everyone, _) | (_, Filtering::Everyone) => Filtering::Everyone,
            (Filtering::SecurityOnly, _) | (_, Filtering::SecurityOnly) => Filtering::SecurityOnly,
            (Filtering::Off, Filtering::Off) => Filtering::Off,
        };
        self.safe_search |= other.safe_search;
        self.youtube = match (self.youtube, other.youtube) {
            (Restrict::Strict, _) | (_, Restrict::Strict) => Restrict::Strict,
            (Restrict::Moderate, _) | (_, Restrict::Moderate) => Restrict::Moderate,
            (Restrict::Off, Restrict::Off) => Restrict::Off,
        };
        for list in &other.lists {
            if !self.lists.contains(list) {
                self.lists.push(list.clone());
            }
        }
        let (mine, theirs) = (self.apps, other.apps);
        let apps = mine.apps | theirs.apps;
        self.apps = Kept {
            apps,
            allowed: mine.allowed & theirs.allowed,
            soon: (mine.soon | theirs.soon) & !apps,
            // the earlier of the two that are coming
            soon_at: [mine, theirs]
                .iter()
                .filter(|k| k.soon != 0)
                .map(|k| k.soon_at)
                .min()
                .unwrap_or(0),
        };
        self
    }
}

/// The number a group's lookups are counted under: the same in the monitor,
/// which gives it to the front, and in the pages' answers, which read it
/// back. Never 0, which is everyone else.
pub fn tag(id: &str) -> u32 {
    // FNV-1a
    let hash = id.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    hash.max(1)
}

/// Whether `name` is a person's section, as the page makes them.
pub fn is_person(name: &str) -> bool {
    name.strip_prefix("devctl_").is_some_and(|id| {
        id.len() == 4
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    })
}

/// Whether `name` is a network's section, as the page makes them.
pub fn is_network(name: &str) -> bool {
    name.strip_prefix("net_").is_some_and(|id| {
        !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    })
}

/// The people and networks whose filtering differs from everyone's, `kept`
/// saying which apps each is kept from.
///
/// A device that is two people's (only a config written by hand has one)
/// comes first, on its own, with the stricter of their choices.
pub fn groups(milkflint: Option<&Package>, kept: &KeptFile) -> Vec<Group> {
    let sections = |kind: &'static str| {
        milkflint
            .into_iter()
            .flat_map(move |m| m.of_type(kind))
            .map(|(_, s)| s)
    };
    let chosen = |section: &Section| Group {
        apps: kept.get(&section.name).copied().unwrap_or_default(),
        ..Group::chosen(section)
    };
    let people: Vec<Group> = sections("person")
        .filter(|s| is_person(&s.name))
        .map(|s| Group {
            macs: values(s.get("device"))
                .iter()
                .filter_map(|m| parse_mac(m))
                .collect(),
            ..chosen(s)
        })
        .collect();
    let mut networks: Vec<Group> = sections(NETWORK)
        .filter(|s| is_network(&s.name))
        .map(|s| Group {
            network: s.get_str("network").map(str::to_owned),
            ..chosen(s)
        })
        .collect();
    // a network kept from apps and nothing else needs no section of its
    // own: its name says which it is
    for (id, apps) in kept {
        if is_network(id) && !networks.iter().any(|g| g.id == *id) {
            networks.push(Group {
                id: id.clone(),
                macs: Vec::new(),
                network: id.strip_prefix("net_").map(str::to_owned),
                filtering: Filtering::Everyone,
                safe_search: false,
                youtube: Restrict::Off,
                lists: Vec::new(),
                apps: *apps,
            });
        }
    }

    // who each device is
    let mut owners: IndexMap<[u8; 6], Vec<&Group>> = IndexMap::new();
    for person in &people {
        for mac in &person.macs {
            let theirs = owners.entry(*mac).or_default();
            if theirs.last().is_none_or(|last| last.id != person.id) {
                theirs.push(person);
            }
        }
    }
    let mut found: Vec<Group> = owners
        .into_iter()
        .filter(|(_, theirs)| theirs.len() > 1 && theirs.iter().any(|g| g.applies()))
        .filter_map(|(mac, theirs)| {
            let (first, others) = theirs.split_first()?;
            let id = theirs
                .iter()
                .map(|g| g.id.as_str())
                .collect::<Vec<_>>()
                .join("+");
            let alone = Group {
                id,
                macs: vec![mac],
                ..(*first).clone()
            };
            Some(others.iter().copied().fold(alone, Group::and))
        })
        .collect();
    found.extend(people.into_iter().chain(networks).filter(Group::applies));
    found
}

/// There is room for this many groups with choices of their own.
pub const GROUPS_MAX: usize = PROFILES_MAX - 1;

/// The sections whose choices there is no room for.
pub fn unapplied(groups: &[Group]) -> Vec<&str> {
    groups
        .iter()
        .skip(GROUPS_MAX)
        .map(|g| g.id.as_str())
        .collect()
}

/// The choices, and which lists are whose.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    groups: Vec<Group>,
    /// The lists turned on for everyone.
    everyone: BTreeSet<String>,
    /// The block lists a group with [`Filtering::SecurityOnly`] goes
    /// without.
    ads: BTreeSet<String>,
    /// The domains of the apps someone is kept from.
    apps: Vec<(String, u64)>,
}

impl Plan {
    /// From the people's choices, the lists an update fetches and the
    /// catalog, which says which are security's.
    pub fn new(
        groups: Vec<Group>,
        wanted: &[Wanted],
        everyone: BTreeSet<String>,
        catalog: &[Entry],
    ) -> Self {
        let security = |name: &str| catalog.iter().any(|e| e.id == name && e.group == SECURITY);
        let ads = wanted
            .iter()
            .filter(|l| !l.allow && !security(&l.name))
            .map(|l| l.name.clone())
            .collect();
        Self {
            groups,
            everyone,
            ads,
            apps: Vec::new(),
        }
    }

    /// With the domains of the apps the groups are kept from.
    #[must_use]
    pub fn with_apps(mut self, catalog: &Catalog) -> Self {
        let wanted = self
            .groups
            .iter()
            .take(GROUPS_MAX)
            .fold(0, |bits, g| bits | g.apps.apps | g.apps.soon);
        self.apps = catalog
            .domains(wanted)
            .into_iter()
            .map(|(domain, apps)| (domain.to_owned(), apps))
            .take(APP_DOMAINS_MAX)
            .collect();
        self
    }

    /// [`unapplied`] of its groups.
    pub fn unapplied(&self) -> Vec<&str> {
        unapplied(&self.groups)
    }

    /// Whether `mac` is a group's.
    pub fn has(&self, mac: [u8; 6]) -> bool {
        self.groups.iter().any(|g| g.macs.contains(&mac))
    }

    /// Whether any choice goes by a device's address, so that the neighbour
    /// table has to be followed.
    pub fn follows(&self) -> bool {
        self.groups.iter().any(|g| !g.macs.is_empty())
    }

    /// The policies: everyone's first, then each group's, bound to the
    /// addresses `known` for its devices or to its network's in `networks`.
    ///
    /// A device in a group is on a network too, and is bound to both: the
    /// front puts the two together, so that no pair of them needs a place.
    ///
    /// `indexed` are the lists of the index in use: one that is no longer
    /// anyone's, or a group's alone, is kept from everyone else.
    ///
    /// There is room for [`GROUPS_MAX`] groups; the rest get what everyone
    /// gets ([`Self::unapplied`]).
    pub fn policies(&self, known: &Addresses, networks: &Networks, indexed: &[String]) -> Policies {
        let groups = self
            .groups
            .get(..self.groups.len().min(GROUPS_MAX))
            .unwrap_or_default();
        let not_everyones: BTreeSet<&String> = indexed
            .iter()
            .chain(groups.iter().flat_map(|g| &g.lists))
            .filter(|name| !self.everyone.contains(*name))
            .collect();
        if groups.is_empty() && not_everyones.is_empty() {
            return Policies::default();
        }

        let mut names: Vec<&String> = not_everyones.iter().copied().collect();
        for name in &self.ads {
            if !not_everyones.contains(name) {
                names.push(name);
            }
        }
        names.truncate(PROFILE_LISTS_MAX);
        let skip = |goes_without: &dyn Fn(&String) -> bool| {
            names
                .iter()
                .enumerate()
                .filter(|(_, name)| goes_without(name))
                .fold(0_u64, |bits, (at, _)| {
                    bits | u32::try_from(at)
                        .ok()
                        .and_then(|at| 1_u64.checked_shl(at))
                        .unwrap_or(0)
                })
        };

        let mut profiles = vec![Profile {
            tag: 0,
            own_filtering: Flag::On,
            skip: skip(&|name| not_everyones.contains(name)),
            blocking: Flag::On,
            safe_search: Flag::Off,
            youtube: Restrict::Off,
            apps: 0,
            allowed: 0,
            soon: 0,
            soon_at: 0,
        }];
        profiles.extend(groups.iter().map(|group| Profile {
            tag: tag(&group.id),
            own_filtering: flag(group.chose_filtering()),
            skip: skip(&|name| {
                !group.lists.contains(name)
                    && (not_everyones.contains(name)
                        || (group.filtering == Filtering::SecurityOnly && self.ads.contains(name)))
            }),
            blocking: flag(group.filtering != Filtering::Off),
            safe_search: flag(group.safe_search),
            youtube: group.youtube,
            apps: group.apps.apps,
            allowed: group.apps.allowed,
            soon: group.apps.soon,
            soon_at: u64::try_from(group.apps.soon_at).unwrap_or(0),
        }));

        // a group's place among the profiles, after everyone's
        let places = || groups.iter().zip(1_u8..);
        let mut clients: Vec<Client> = known
            .iter()
            .filter_map(|(address, mac)| {
                let (_, profile) = places().find(|(g, _)| g.macs.contains(&mac))?;
                Some(Client {
                    address: octets(address),
                    profile,
                })
            })
            .collect();
        // in an order of their own: the same addresses are the same
        // policies, whichever was seen last
        clients.sort_unstable_by_key(|client| client.address);
        let subnets = places()
            .flat_map(|(group, profile)| {
                group
                    .network
                    .iter()
                    .flat_map(|name| networks.0.get(name).into_iter().flatten())
                    .map(move |prefix| Subnet {
                        address: prefix.address,
                        bits: prefix.bits,
                        interface: prefix.interface,
                        profile,
                    })
            })
            .take(SUBNETS_MAX)
            .collect();
        Policies {
            lists: names.iter().map(|n| n.as_bytes().to_vec()).collect(),
            profiles,
            clients,
            subnets,
            apps: self
                .apps
                .iter()
                .map(|(domain, apps)| AppDomain {
                    domain: domain.as_bytes().to_vec(),
                    apps: *apps,
                })
                .collect(),
        }
    }
}

const fn flag(on: bool) -> Flag {
    if on { Flag::On } else { Flag::Off }
}

/// An address as the front has it: IPv4 mapped into IPv6.
const fn octets(address: IpAddr) -> [u8; 16] {
    match address {
        IpAddr::V4(a) => a.to_ipv6_mapped().octets(),
        IpAddr::V6(a) => a.octets(),
    }
}

/// An address `who` (a MAC) has among `neighbours`, IPv4 first.
pub fn address_of(who: &str, neighbours: &[Neighbor]) -> Option<[u8; 16]> {
    let who = format_mac(&parse_mac(who)?);
    neighbours
        .iter()
        .filter(|n| n.listed_by_ip_neigh() && n.lladdr_text().as_deref() == Some(&who))
        .filter_map(|n| n.dst)
        .min()
        .map(octets)
}

/// A part of a network.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Prefix {
    address: [u8; 16],
    bits: u8,
    /// The device's index for link-local addresses, else 0 (any).
    interface: u32,
}

/// Each logical interface's parts of the network.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Networks(HashMap<String, Vec<Prefix>>);

impl Networks {
    /// From `network.interface dump`'s interfaces, with `index` giving a
    /// device's.
    pub fn new(interfaces: &[Value], index: impl Fn(&str) -> Option<u32>) -> Self {
        let mut all = HashMap::new();
        for interface in interfaces {
            let Some(name) = interface.get("interface").and_then(Value::as_str) else {
                continue;
            };
            let mut prefixes = Vec::new();
            for field in ["ipv4-address", "ipv6-address", "ipv6-prefix-assignment"] {
                let entries = interface.get(field).and_then(Value::as_array);
                for entry in entries.into_iter().flatten() {
                    let address = entry.get("address").and_then(Value::as_str);
                    let mask = entry
                        .get("mask")
                        .and_then(Value::as_u64)
                        .and_then(|m| u8::try_from(m).ok());
                    let prefix = address.zip(mask).and_then(|(address, mask)| {
                        let (address, bits) = match address.parse().ok()? {
                            IpAddr::V4(a) => (octets(a.into()), mask.checked_add(96)?),
                            IpAddr::V6(a) => (a.octets(), mask),
                        };
                        (bits <= 128).then_some(Prefix {
                            address,
                            bits,
                            interface: 0,
                        })
                    });
                    prefixes.extend(prefix);
                }
            }
            // devices also ask from their link-local address, which says
            // which network only together with the device it came in on
            if let Some(device) = interface
                .get("l3_device")
                .and_then(Value::as_str)
                .and_then(&index)
                && !prefixes.is_empty()
            {
                prefixes.push(Prefix {
                    address: Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0).octets(),
                    bits: 64,
                    interface: device,
                });
            }
            // nothing is bound by the unspecified address
            prefixes.retain(|p| {
                p.address != Ipv6Addr::UNSPECIFIED.octets()
                    && p.address != octets(Ipv4Addr::UNSPECIFIED.into())
            });
            let _ = all.insert(name.to_owned(), prefixes);
        }
        Self(all)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use std::fmt::Write as _;

    use serde_json::json;

    use super::*;
    use crate::dnsfilter::model;

    const KID: [u8; 6] = [2, 0, 0, 0, 0, 1];
    const GUEST: [u8; 6] = [2, 0, 0, 0, 0, 2];

    fn package(text: &str) -> Package {
        Package::parse("milkflint", text).unwrap()
    }

    fn neighbour(address: &str, mac: [u8; 6]) -> Neighbor {
        Neighbor {
            family: 2,
            ifindex: 3,
            state: 4,
            dst: Some(address.parse().unwrap()),
            lladdr: Some(mac.to_vec()),
            confirmed: None,
        }
    }

    const CATALOG: &str = r#"{"lists": [
        {"id": "threats", "role": "block", "group": "security", "urls": ["https://x.test/t"],
         "plain": "host", "tlds": false},
        {"id": "ads", "role": "block", "group": "general", "urls": ["https://x.test/a"],
         "plain": "host", "tlds": false},
        {"id": "gambling", "role": "block", "group": "other", "urls": ["https://x.test/g"],
         "plain": "host", "tlds": false}
    ]}"#;

    fn plan(text: &str) -> Plan {
        let m = package(text);
        let catalog = model::catalog(CATALOG);
        Plan::new(
            groups(Some(&m), &KeptFile::new()),
            &model::wanted(Some(&m), &catalog),
            model::everyones(Some(&m)),
            &catalog,
        )
    }

    const LISTS: &str = "config dnsfilter_list 'threats'\n\toption enabled '1'\n\
        config dnsfilter_list 'ads'\n\toption enabled '1'\n";

    /// Each profile's lists it goes without.
    fn without(policies: &Policies) -> Vec<Vec<String>> {
        policies
            .profiles
            .iter()
            .map(|p| {
                let mut names: Vec<String> = policies
                    .lists
                    .iter()
                    .enumerate()
                    .filter(|(at, _)| p.skip & (1 << at) != 0)
                    .map(|(_, n)| String::from_utf8_lossy(n).into_owned())
                    .collect();
                names.sort();
                names
            })
            .collect()
    }

    #[test]
    fn a_person_without_a_choice_is_not_a_group() {
        let m = package(
            "config person 'devctl_aaaa'\n\tlist device '02:00:00:00:00:01'\n\
             config person 'devctl_bbbb'\n\toption safesearch '1'\n\
             config dnsfilter_network 'net_lan'\n\toption network 'lan'\n\
             config dnsfilter_network 'net_iot'\n\toption safesearch '1'\n\
             config person 'other'\n\toption safesearch '1'\n\tlist device '02:00:00:00:00:01'\n",
        );
        // nothing chosen, no devices or network, not the page's section
        assert_eq!(groups(Some(&m), &KeptFile::new()), []);
        assert_eq!(
            Plan::default().policies(&Addresses::default(), &Networks::default(), &[]),
            Policies::default()
        );
    }

    #[test]
    fn each_choice_goes_without_its_own_lists() {
        let text = format!(
            "{LISTS}\
             config person 'devctl_kid1'\n\tlist device '02:00:00:00:00:01'\n\
             \toption safesearch '1'\n\toption youtube 'strict'\n\tlist dns_list 'gambling'\n\
             config dnsfilter_network 'net_guest'\n\toption network 'guest'\n\
             \toption dns_mode 'security'\n\
             config person 'devctl_off1'\n\tlist device '02:00:00:00:00:03'\n\
             \toption dns_mode 'off'\n"
        );
        let plan = plan(&text);
        assert!(plan.follows());
        let policies = plan.policies(&Addresses::default(), &Networks::default(), &[]);
        assert_eq!(
            without(&policies),
            [
                vec!["gambling"],
                vec![],
                vec!["gambling"],
                vec!["ads", "gambling"]
            ]
        );
        let chosen: Vec<_> = policies
            .profiles
            .iter()
            .map(|p| (p.tag, p.blocking, p.safe_search, p.youtube))
            .collect();
        assert_eq!(
            chosen,
            [
                (0, Flag::On, Flag::Off, Restrict::Off),
                (tag("devctl_kid1"), Flag::On, Flag::On, Restrict::Strict),
                (tag("devctl_off1"), Flag::Off, Flag::Off, Restrict::Off),
                (tag("net_guest"), Flag::On, Flag::Off, Restrict::Off),
            ]
        );
    }

    #[test]
    fn a_list_no_longer_wanted_is_kept_from_everyone_until_the_index_drops_it() {
        let plan = plan(LISTS);
        let indexed = ["threats", "ads", "gambling"].map(str::to_owned);
        let policies = plan.policies(&Addresses::default(), &Networks::default(), &indexed);
        assert_eq!(without(&policies), [vec!["gambling"]]);
        let after = plan.policies(&Addresses::default(), &Networks::default(), &indexed[..2]);
        assert_eq!(after, Policies::default());
    }

    /// What the router knows once the kid's device has been seen.
    fn seen(plan: &Plan, addresses: &[&str]) -> Addresses {
        let mut known = Addresses::default();
        for address in addresses {
            let _ = known.learn(&[neighbour(address, KID)], |mac| plan.has(mac));
        }
        known
    }

    #[test]
    fn a_groups_devices_are_bound_by_every_address_whatever_was_seen_last() {
        let plan = plan(
            "config person 'devctl_kid1'\n\tlist device '02:00:00:00:00:01'\n\
             \toption safesearch '1'\n",
        );
        assert!(plan.has(KID) && !plan.has(GUEST));
        let of =
            |addresses: &[&str]| plan.policies(&seen(&plan, addresses), &Networks::default(), &[]);
        let policies = of(&["192.168.1.10", "2001:db8::1"]);
        let clients: Vec<_> = policies
            .clients
            .iter()
            .map(|c| (super::super::devices::address(c.address), c.profile))
            .collect();
        assert_eq!(
            clients,
            ["192.168.1.10", "2001:db8::1"].map(|a| (a.parse::<IpAddr>().unwrap(), 1))
        );
        // or the front would be told of every packet's neighbour
        assert_eq!(of(&["2001:db8::1", "192.168.1.10"]), policies);
    }

    #[test]
    fn a_network_is_its_prefixes_and_its_link_locals() {
        let dump = [
            json!({
                "interface": "guest", "l3_device": "br-guest",
                "ipv4-address": [{ "address": "192.168.9.1", "mask": 24 }],
                "ipv6-address": [{ "address": "2001:db8:5::1", "mask": 128 }],
                "ipv6-prefix-assignment": [{ "address": "fd00:9::", "mask": 60 }],
            }),
            json!({ "interface": "down", "l3_device": "br-down" }),
        ];
        let networks = Networks::new(&dump, |device| (device == "br-guest").then_some(7));
        let plan = plan(
            "config dnsfilter_network 'net_guest'\n\toption network 'guest'\n\
             \toption safesearch '1'\n\
             config dnsfilter_network 'net_down'\n\toption network 'down'\n\
             \toption safesearch '1'\n\
             config dnsfilter_network 'net_gone'\n\toption network 'gone'\n\
             \toption safesearch '1'\n",
        );
        assert!(!plan.follows());
        let policies = plan.policies(&Addresses::default(), &networks, &[]);
        let subnets: Vec<_> = policies
            .subnets
            .iter()
            .map(|s| (Ipv6Addr::from(s.address).to_string(), s.bits, s.interface))
            .collect();
        assert_eq!(
            subnets,
            [
                ("::ffff:192.168.9.1".to_owned(), 120, 0),
                ("2001:db8:5::1".to_owned(), 128, 0),
                ("fd00:9::".to_owned(), 60, 0),
                ("fe80::".to_owned(), 64, 7),
            ]
        );
    }

    #[test]
    fn a_devices_address_for_a_check_is_its_lowest() {
        let seen = [
            neighbour("2001:db8::1", KID),
            neighbour("192.168.1.10", KID),
            neighbour("192.168.1.2", GUEST),
        ];
        assert_eq!(
            address_of("02:00:00:00:00:01", &seen),
            Some(octets("192.168.1.10".parse().unwrap()))
        );
        assert_eq!(address_of("02:00:00:00:00:09", &seen), None);
        assert_eq!(address_of("devctl_kid1", &seen), None);
    }

    const APPS: &str = r#"{"apps":[
        {"id":"clips","name":"Clips","category":"video","domains":["clips.example","cdn.example"]},
        {"id":"chat","name":"Chat","category":"social","domains":["chat.example"]}
    ]}"#;

    fn kept(entries: &[(&str, u64, u64, i64)]) -> KeptFile {
        entries
            .iter()
            .map(|&(id, apps, soon, soon_at)| {
                let kept = Kept {
                    apps,
                    allowed: 0,
                    soon,
                    soon_at,
                };
                (id.to_owned(), kept)
            })
            .collect()
    }

    fn planned(m: &Package, kept: &KeptFile) -> Plan {
        Plan::new(groups(Some(m), kept), &[], BTreeSet::new(), &[]).with_apps(&Catalog::parse(APPS))
    }

    #[test]
    fn a_person_or_network_kept_from_apps_has_a_profile_with_their_domains() {
        let m = package("config person 'devctl_kid1'\n\tlist device '02:00:00:00:00:01'\n");
        let of = kept(&[("devctl_kid1", 0b01, 0b10, 500), ("net_guest", 0b10, 0, 0)]);
        let policies = planned(&m, &of).policies(&Addresses::default(), &Networks::default(), &[]);
        let profiles: Vec<_> = policies
            .profiles
            .iter()
            .map(|p| (p.tag, p.apps, p.soon, p.soon_at, p.blocking))
            .collect();
        assert_eq!(
            profiles,
            [
                (0, 0, 0, 0, Flag::On),
                (tag("devctl_kid1"), 0b01, 0b10, 500, Flag::On),
                (tag("net_guest"), 0b10, 0, 0, Flag::On),
            ]
        );
        let domains: Vec<(String, u64)> = policies
            .apps
            .iter()
            .map(|a| (String::from_utf8_lossy(&a.domain).into_owned(), a.apps))
            .collect();
        assert_eq!(
            domains,
            [
                ("clips.example", 1),
                ("cdn.example", 1),
                ("chat.example", 2)
            ]
            .map(|(d, a)| (d.to_owned(), a))
        );
        // nothing kept from anyone: no domains, and no profile for it
        assert_eq!(
            planned(&m, &KeptFile::new()).policies(
                &Addresses::default(),
                &Networks::default(),
                &[]
            ),
            Policies::default()
        );
    }

    #[test]
    fn a_groups_filtering_is_said_to_be_its_own_only_when_it_chose_it() {
        let m = package(
            "config person 'devctl_kid1'\n\tlist device '02:00:00:00:00:01'\n\
             config person 'devctl_kid2'\n\tlist device '02:00:00:00:00:02'\n\
             \toption safesearch '1'\n\
             config dnsfilter_network 'net_lan'\n\toption network 'lan'\n\
             \toption dns_mode 'security'\n",
        );
        let mut of = kept(&[
            ("devctl_kid1", 0b01, 0, 0),
            ("devctl_kid2", 0b01, 0, 0),
            ("net_lan", 0b10, 0, 0),
        ]);
        let dump = [json!({
            "interface": "lan", "l3_device": "br-lan",
            "ipv4-address": [{ "address": "192.168.1.1", "mask": 24 }],
        })];
        let networks = Networks::new(&dump, |_| Some(3));
        let plan = planned(&m, &of);
        let policies = plan.policies(&seen(&plan, &["192.168.1.10"]), &networks, &[]);
        let own: Vec<_> = policies
            .profiles
            .iter()
            .map(|p| (p.tag, p.own_filtering, p.apps))
            .collect();
        // each its own apps alone, and no place taken for a pair: the front
        // puts the device's two profiles together
        assert_eq!(
            own,
            [
                (0, Flag::On, 0),
                (tag("devctl_kid1"), Flag::Off, 0b01),
                (tag("devctl_kid2"), Flag::On, 0b01),
                (tag("net_lan"), Flag::On, 0b10),
            ]
        );
        assert_eq!(
            (policies.clients[0].profile, policies.subnets[0].profile),
            (1, 3)
        );
        // let have what its network is kept from, and nothing else: that
        // needs a place too
        let lets = Kept {
            allowed: 0b10,
            ..Kept::default()
        };
        let _ = of.insert("devctl_kid1".to_owned(), lets);
        let theirs = &planned(&m, &of)
            .policies(&Addresses::default(), &networks, &[])
            .profiles[1];
        assert_eq!((theirs.apps, theirs.allowed), (0, 0b10));
    }

    #[test]
    fn a_device_of_two_people_gets_the_stricter_of_each_choice() {
        let m = package(
            "config person 'devctl_aaaa'\n\tlist device '02:00:00:00:00:01'\n\
             \toption dns_mode 'off'\n\toption youtube 'strict'\n\
             config person 'devctl_bbbb'\n\tlist device '02:00:00:00:00:01'\n\
             \tlist device '02:00:00:00:00:02'\n\toption dns_mode 'security'\n\
             \toption safesearch '1'\n\toption youtube 'moderate'\n\tlist dns_list 'gambling'\n",
        );
        let mut of = kept(&[
            ("devctl_aaaa", 0b01, 0b10, 900),
            ("devctl_bbbb", 0, 0b100, 800),
        ]);
        of.get_mut("devctl_aaaa").unwrap().allowed = 0b11_0000;
        of.get_mut("devctl_bbbb").unwrap().allowed = 0b01_0000;
        let found = groups(Some(&m), &of);
        let [both, first, second] = found.as_slice() else {
            panic!("{found:?}");
        };
        assert_eq!(both.macs, [KID]);
        assert_eq!(both.id, "devctl_aaaa+devctl_bbbb");
        assert_eq!(both.filtering, Filtering::SecurityOnly);
        assert!(both.safe_search);
        assert_eq!(both.youtube, Restrict::Strict);
        assert_eq!(both.lists, ["gambling"]);
        assert_eq!(
            (both.apps.apps, both.apps.soon, both.apps.soon_at),
            (0b01, 0b110, 800)
        );
        // let have only what both of them are
        assert_eq!(both.apps.allowed, 0b01_0000);
        assert_eq!((first.macs.len(), second.macs.len()), (1, 2));
        // the shared device is bound to the first of the three, and its
        // synthetic profile tag never shadows devctl_aaaa's own profile tag
        let plan = Plan::new(found, &[], BTreeSet::new(), &[]);
        let known = seen(&plan, &["192.168.1.10"]);
        let policies = plan.policies(&known, &Networks::default(), &[]);
        assert_eq!(policies.clients[0].profile, 1);
        assert_ne!(policies.profiles[1].tag, tag("devctl_aaaa"));
        assert_eq!(policies.profiles[2].tag, tag("devctl_aaaa"));
        assert_eq!(policies.profiles[3].tag, tag("devctl_bbbb"));
    }

    #[test]
    fn what_there_is_no_room_for_is_named() {
        let mut text = String::new();
        for n in 0..GROUPS_MAX + 2 {
            write!(
                text,
                "config person 'devctl_{n:04}'\n\toption safesearch '1'\n\
                 \tlist device '02:00:00:00:{n:02x}:01'\n"
            )
            .unwrap();
        }
        let plan = planned(&package(&text), &KeptFile::new());
        assert_eq!(
            plan.unapplied(),
            [GROUPS_MAX, GROUPS_MAX + 1].map(|n| format!("devctl_{n:04}"))
        );
        let policies = plan.policies(&Addresses::default(), &Networks::default(), &[]);
        assert_eq!(policies.profiles.len(), PROFILES_MAX);
    }

    #[test]
    fn a_tag_is_the_same_for_a_name_and_never_everyones() {
        assert_eq!(tag("devctl_kid1"), tag("devctl_kid1"));
        assert_ne!(tag("devctl_kid1"), tag("devctl_kid2"));
        assert_ne!(tag(""), 0);
    }

    /// Of a choice of two groups a device of both has the stricter,
    /// whichever comes first.
    #[test]
    fn of_two_choices_the_stricter_wins() {
        let m = package("config person 'devctl_kid1'\n");
        let group = Group::chosen(m.section("devctl_kid1").unwrap());
        // the strictest first
        let filterings = [Filtering::Everyone, Filtering::SecurityOnly, Filtering::Off];
        let restricts = [Restrict::Strict, Restrict::Moderate, Restrict::Off];
        let of = |at: usize| Group {
            filtering: filterings[at],
            youtube: restricts[at],
            safe_search: at == 0,
            ..group.clone()
        };
        for (one, other) in (0..3).flat_map(|one| (0..3).map(move |other| (one, other))) {
            assert_eq!(of(one).and(&of(other)), of(one.min(other)), "{one} {other}");
        }
        // the lists of both, each once
        let lists = |names: &[&str]| Group {
            lists: names.iter().map(|n| (*n).to_owned()).collect(),
            ..group.clone()
        };
        assert_eq!(
            lists(&["ads", "threats"]).and(&lists(&["gambling", "ads"])),
            lists(&["ads", "threats", "gambling"])
        );
    }
}
