//! What the firewall lets through, as its config has it, and what a newer
//! config doesn't any more.

use std::collections::BTreeSet;
use std::net::IpAddr;

use milkflint_sys::uci::{Package, Section, as_list};
use milkflint_sys::{vpn, zones};
use serde::{Deserialize, Serialize};

/// Default or zone policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) enum Policy {
    Accept,
    Reject,
    Drop,
}

impl Policy {
    fn parse(raw: Option<&str>, fallback: Self) -> Self {
        match raw.map(str::to_ascii_uppercase).as_deref() {
            Some("ACCEPT") => Self::Accept,
            Some("REJECT") => Self::Reject,
            Some("DROP") => Self::Drop,
            _ => fallback,
        }
    }
}

/// Address family filter on a forwarding or rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) enum Family {
    Any,
    Ipv4,
    Ipv6,
}

impl Family {
    /// A section's `family` as fw4's `parse_family` reads it. `None` for
    /// one it doesn't know, or a list: it leaves the whole section out.
    pub(crate) fn of(sec: &Section) -> Option<Self> {
        let Some(value) = sec.get("family") else {
            return Some(Self::Any);
        };
        match value.as_str()? {
            "any" | "all" | "*" => Some(Self::Any),
            // looked at in this order: `inet` is IPv4 to it, and so is `46`
            family if family == "inet" || family.contains('4') => Some(Self::Ipv4),
            family if family.contains('6') => Some(Self::Ipv6),
            _ => None,
        }
    }

    pub(super) const fn matches(self, ip: IpAddr) -> bool {
        match self {
            Self::Any => true,
            Self::Ipv4 => matches!(ip, IpAddr::V4(_)),
            Self::Ipv6 => matches!(ip, IpAddr::V6(_)),
        }
    }

    /// What's left of it without the families `covered` has: one rule for
    /// both may be two now, or one of them.
    fn without(self, covered: impl Fn(Self) -> bool) -> Option<Self> {
        let left = |one: Self| (self == Self::Any || self == one) && !covered(one);
        match (left(Self::Ipv4), left(Self::Ipv6)) {
            (true, true) => Some(Self::Any),
            (true, false) => Some(Self::Ipv4),
            (false, true) => Some(Self::Ipv6),
            (false, false) => None,
        }
    }
}

/// Persisted snapshot of one firewall zone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ZoneSnap {
    pub name: String,
    pub enabled: bool,
    pub forward: Policy,
    pub networks: Vec<String>,
    pub devices: Vec<String>,
    pub subnets: Vec<String>,
    pub masq: bool,
    #[serde(default)]
    pub masq6: bool,
}

/// One enabled inter-zone forwarding.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) struct ForwardPair {
    pub src: String,
    pub dest: String,
    pub family: Family,
}

/// Normalized signature of one enabled unscheduled forward rule.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) struct ForwardRule {
    pub src: String,
    pub dest: String,
    pub family: Family,
    pub proto: Vec<String>,
    pub src_ip: Vec<String>,
    pub dest_ip: Vec<String>,
    pub src_port: Vec<String>,
    pub dest_port: Vec<String>,
    pub src_mac: Vec<String>,
    /// For a rule on a packet's mark (a VPN tunnel's kill switch): the
    /// `MARK` rules that set it, one of which matches too. Conntrack doesn't
    /// show the mark itself.
    #[serde(default)]
    pub marked_by: Vec<Self>,
}

/// Normalized signature of one enabled port forward.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) struct PortForward {
    pub src: String,
    pub proto: Vec<String>,
    pub src_ip: Vec<String>,
    pub src_dport: Vec<String>,
    pub dest_ip: String,
    pub dest_port: Vec<String>,
}

/// A rule that puts devices into a VPN tunnel, by the tunnel's slot.
pub(super) type Way = (u8, ForwardRule);

/// Normalized policy state stored across firewall reloads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct PolicySnapshot {
    pub default_forward: Policy,
    pub zones: Vec<ZoneSnap>,
    pub forwardings: BTreeSet<ForwardPair>,
    pub drop_rules: BTreeSet<ForwardRule>,
    #[serde(default)]
    pub allow_rules: BTreeSet<ForwardRule>,
    #[serde(default)]
    pub port_forwards: BTreeSet<PortForward>,
    pub ways: Vec<Way>,
    #[serde(default)]
    pub fw4_state_mtime_ns: Option<u128>,
}

/// Newly restrictive policy delta between two firewall snapshots.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Restrictions {
    pub blocked_pairs: Vec<ForwardPair>,
    pub drop_rules: Vec<ForwardRule>,
    /// `ACCEPT` rules that are gone, where no forwarding lets the zones' other
    /// traffic through; and those there are now, which may still let it in.
    pub removed_allows: Vec<ForwardRule>,
    pub allows: Vec<ForwardRule>,
    /// Port forwards that are gone, and those there are now.
    pub removed_forwards: Vec<PortForward>,
    pub forwards: Vec<PortForward>,
    /// The tunnels' rules as they were and as they are now, in the config's
    /// order; none when they are the same.
    pub ways: [Vec<Way>; 2],
}

impl Restrictions {
    /// Whether no new restrictions were introduced.
    pub(super) const fn is_empty(&self) -> bool {
        self.blocked_pairs.is_empty()
            && self.drop_rules.is_empty()
            && self.removed_allows.is_empty()
            && self.removed_forwards.is_empty()
            && self.ways[0].is_empty()
            && self.ways[1].is_empty()
    }
}

/// An option's values: fw4 takes several in one option, apart by spaces,
/// for a list.
fn words(sec: &Section, key: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in as_list(sec.get(key)) {
        for word in item.split_whitespace() {
            // `! value` is `!value`
            match out.last_mut() {
                Some(last) if last == "!" => last.push_str(word),
                _ => out.push(word.to_owned()),
            }
        }
    }
    out
}

fn normalized_protos(sec: &Section) -> Vec<String> {
    let raw: Vec<String> = words(sec, "proto")
        .into_iter()
        .flat_map(|p| match p.to_ascii_lowercase().as_str() {
            "tcpudp" => vec!["tcp".to_owned(), "udp".to_owned()],
            other => vec![other.to_owned()],
        })
        .collect();
    if raw.is_empty() {
        return vec!["tcp".to_owned(), "udp".to_owned()];
    }
    if raw
        .iter()
        .any(|p| matches!(p.as_str(), "all" | "any" | "*"))
    {
        return vec!["all".to_owned()];
    }
    let set: BTreeSet<String> = raw.into_iter().collect();
    set.into_iter().collect()
}

fn sorted_list(sec: &Section, key: &str, lowercase: bool) -> Vec<String> {
    let mut items: Vec<String> = words(sec, key)
        .into_iter()
        .map(|s| if lowercase { s.to_ascii_lowercase() } else { s })
        .collect();
    items.sort();
    items.dedup();
    items
}

/// Conditions of a rule that conntrack doesn't show (and the schedules',
/// which change without a reload): whose connections they are isn't known.
const UNSHOWN: &[&str] = &[
    "start_time",
    "stop_time",
    "start_date",
    "stop_date",
    "weekdays",
    "monthdays",
    "limit",
    "helper",
    "dscp",
    "device",
    "icmp_type",
];

fn conntrack_shows(sec: &Section) -> bool {
    UNSHOWN.iter().all(|key| sec.get(key).is_none())
}

/// A forward rule's signature; `None` for the router's own traffic (no
/// source or destination zone), and for a rule fw4 leaves out.
fn forward_rule(sec: &Section) -> Option<ForwardRule> {
    Some(ForwardRule {
        src: sec.get_str("src")?.to_owned(),
        dest: sec.get_str("dest")?.to_owned(),
        family: Family::of(sec)?,
        proto: normalized_protos(sec),
        src_ip: sorted_list(sec, "src_ip", false),
        dest_ip: sorted_list(sec, "dest_ip", false),
        src_port: sorted_list(sec, "src_port", false),
        dest_port: sorted_list(sec, "dest_port", false),
        src_mac: sorted_list(sec, "src_mac", true),
        marked_by: Vec::new(),
    })
}

/// A rule's target. fw4 only counts packets for one without.
fn target_of(sec: &Section) -> String {
    sec.get_str("target")
        .map_or_else(String::new, str::to_ascii_uppercase)
}

/// The enabled `MARK` rules, each with the mark it sets, in the config's
/// order. One with an ipset (the sites that go direct, for a VPN) counts for
/// all its traffic.
fn marking(fw: &Package) -> impl Iterator<Item = (&str, ForwardRule)> {
    fw.of_type("rule")
        .filter(|(_, s)| {
            zones::enabled(s)
                && target_of(s) == "MARK"
                && conntrack_shows(s)
                && s.get("mark").is_none()
        })
        .filter_map(|(_, s)| {
            let mark = s.get_str("set_xmark").or_else(|| s.get_str("set_mark"))?;
            Some((mark, forward_rule(s)?))
        })
}

/// The rules that set `mark`.
fn rules_setting(fw: &Package, mark: &str) -> Vec<ForwardRule> {
    let mut rules: Vec<ForwardRule> = marking(fw)
        .filter(|(sets, _)| sets.eq_ignore_ascii_case(mark))
        .map(|(_, rule)| rule)
        .collect();
    rules.sort();
    rules.dedup();
    rules
}

/// Port forwards: `DNAT` from a zone to one address inside.
fn port_forwards(fw: &Package) -> BTreeSet<PortForward> {
    fw.of_type("redirect")
        .filter(|(_, s)| {
            zones::enabled(s)
                && s.get_str("target")
                    .is_none_or(|t| t.eq_ignore_ascii_case("DNAT"))
                && conntrack_shows(s)
                && ["ipset", "mark", "src_mac"]
                    .iter()
                    .all(|key| s.get(key).is_none())
        })
        .filter_map(|(_, s)| {
            let dest_ip = s.get_str("dest_ip")?;
            let family = Family::of(s)?;
            if dest_ip.parse().is_ok_and(|ip| !family.matches(ip)) {
                // fw4 leaves out one for the other family's connections
                return None;
            }
            let src_dport = sorted_list(s, "src_dport", false);
            let mut dest_port = sorted_list(s, "dest_port", false);
            if dest_port.is_empty() {
                dest_port.clone_from(&src_dport);
            }
            Some(PortForward {
                src: s.get_str("src")?.to_owned(),
                proto: normalized_protos(s),
                src_ip: sorted_list(s, "src_ip", false),
                src_dport,
                dest_ip: dest_ip.to_owned(),
                dest_port,
            })
        })
        .collect()
}

/// Builds a normalized [`PolicySnapshot`] from `/etc/config/firewall`.
pub(super) fn snapshot_from_firewall(
    fw: Option<&Package>,
    fw4_state_mtime_ns: Option<u128>,
) -> PolicySnapshot {
    let none = Package::default();
    let fw = fw.unwrap_or(&none);
    let default_forward = fw
        .of_type("defaults")
        .next()
        .map_or(Policy::Drop, |(_, s)| {
            Policy::parse(s.get_str("forward"), Policy::Drop)
        });

    let zone = |s: &Section| {
        Some(ZoneSnap {
            name: s.get_str("name")?.to_owned(),
            enabled: zones::active_zone(s),
            forward: Policy::parse(s.get_str("forward"), default_forward),
            networks: as_list(s.get("network")),
            devices: as_list(s.get("device")),
            subnets: as_list(s.get("subnet")),
            masq: zones::switch(s, "masq", false) == Some(true),
            masq6: zones::switch(s, "masq6", false) == Some(true),
        })
    };
    let zones = fw.of_type("zone").filter_map(|(_, s)| zone(s)).collect();
    let forwarding = |s: &Section| {
        Some(ForwardPair {
            src: s.get_str("src")?.to_owned(),
            dest: s.get_str("dest")?.to_owned(),
            family: Family::of(s)?,
        })
    };
    let forwardings = fw
        .of_type("forwarding")
        .filter(|(_, s)| zones::enabled(s))
        .filter_map(|(_, s)| forwarding(s))
        .collect();

    let mut drop_rules = BTreeSet::new();
    let mut allow_rules = BTreeSet::new();
    for (_, s) in fw.of_type("rule") {
        // ipset rules: Device Control and banIP manage their own cuts
        if !zones::enabled(s) || !conntrack_shows(s) || s.get("ipset").is_some() {
            continue;
        }
        let rules = match target_of(s).as_str() {
            "DROP" | "REJECT" => &mut drop_rules,
            "ACCEPT" => &mut allow_rules,
            _ => continue,
        };
        let Some(mut rule) = forward_rule(s) else {
            continue;
        };
        if let Some(mark) = s.get_str("mark") {
            rule.marked_by = rules_setting(fw, mark);
            if rule.marked_by.is_empty() {
                continue;
            }
        }
        let _ = rules.insert(rule);
    }

    PolicySnapshot {
        default_forward,
        zones,
        forwardings,
        drop_rules,
        allow_rules,
        port_forwards: port_forwards(fw),
        ways: marking(fw)
            .filter_map(|(mark, rule)| Some((vpn::parse_slot(mark)?, rule)))
            .collect(),
        fw4_state_mtime_ns,
    }
}

/// What has left a zone that is still there, as a zone of its own that is
/// gone: it is under another zone's rules now, or none's.
fn moved_out(prev: &PolicySnapshot, curr: &PolicySnapshot) -> Vec<ZoneSnap> {
    let parts = prev.zones.iter().filter(|z| z.enabled).filter_map(|old| {
        // (a config can have two of one name)
        let same = |z: &&ZoneSnap| z.enabled && z.name == old.name;
        let now: Vec<&ZoneSnap> = curr.zones.iter().filter(same).collect();
        let left = |of: fn(&ZoneSnap) -> &Vec<String>| -> Vec<String> {
            let gone = |x: &&String| !now.iter().any(|z| of(z).contains(x));
            of(old).iter().filter(gone).cloned().collect()
        };
        (!now.is_empty()).then(|| ZoneSnap {
            // no zone has a space in its name
            name: format!("{} before", old.name),
            networks: left(|z| &z.networks),
            devices: left(|z| &z.devices),
            subnets: left(|z| &z.subnets),
            ..old.clone()
        })
    });
    parts
        .filter(|p| !(p.networks.is_empty() && p.devices.is_empty() && p.subnets.is_empty()))
        .collect()
}

/// The zones that let nothing through any more: those turned off or gone,
/// either way, what has left one, and those whose networks no longer reach
/// each other.
fn closed_zones(prev: &PolicySnapshot, curr: &PolicySnapshot) -> Vec<ForwardPair> {
    let pair = |src: &str, dest: &str| ForwardPair {
        src: src.to_owned(),
        dest: dest.to_owned(),
        family: Family::Any,
    };
    let mut out = Vec::new();
    for old in prev.zones.iter().filter(|z| z.enabled) {
        let name = old.name.as_str();
        let mut now = curr.zones.iter().filter(|z| z.enabled && z.name == name);
        let within = |z: &ZoneSnap| z.forward == Policy::Accept;
        if now.clone().next().is_none() {
            out.extend([pair(name, "*"), pair("*", name)]);
        } else if within(old) && !now.any(within) {
            out.push(pair(name, name));
        }
    }
    for part in moved_out(prev, curr) {
        out.extend([pair(&part.name, "*"), pair("*", &part.name)]);
    }
    out
}

/// The zones there are, and those that were: a flow of a zone that's gone
/// is still known by its networks.
pub(super) fn zones_then_and_now(prev: &PolicySnapshot, curr: &PolicySnapshot) -> Vec<ZoneSnap> {
    // A disabled section can still name a network, even one that
    // belongs to a different zone now. Only use the last live copy.
    let gone = |old: &&ZoneSnap| {
        old.enabled && !curr.zones.iter().any(|z| z.enabled && z.name == old.name)
    };
    let mut all: Vec<_> = curr.zones.iter().filter(|z| z.enabled).cloned().collect();
    all.extend(prev.zones.iter().filter(gone).cloned());
    all.extend(moved_out(prev, curr));
    all
}

/// Computes newly restrictive firewall changes between `prev` and `curr`.
pub(super) fn diff_restrictions(prev: &PolicySnapshot, curr: &PolicySnapshot) -> Restrictions {
    let mut out = Restrictions::default();

    // Whether a forwarding lets `family` from `src` to `dest` now.
    let forwards = |src: &str, dest: &str, family: Family| {
        curr.forwardings.iter().any(|f| {
            f.src == src && f.dest == dest && (f.family == Family::Any || f.family == family)
        })
    };
    if curr.default_forward != Policy::Accept {
        let mut restrict = |src: &str, dest: &str, before: Family| {
            if let Some(family) = before.without(|f| forwards(src, dest, f)) {
                out.blocked_pairs.push(ForwardPair {
                    src: src.to_owned(),
                    dest: dest.to_owned(),
                    family,
                });
            }
        };
        if prev.default_forward == Policy::Accept {
            for src in curr.zones.iter().filter(|z| z.enabled) {
                for dest in curr
                    .zones
                    .iter()
                    .filter(|z| z.enabled && z.name != src.name)
                {
                    restrict(&src.name, &dest.name, Family::Any);
                }
            }
        }
        for old in &prev.forwardings {
            restrict(&old.src, &old.dest, old.family);
        }
        out.blocked_pairs.sort_unstable();
        out.blocked_pairs.dedup();
    }
    out.blocked_pairs.extend(closed_zones(prev, curr));

    // Newly added, enabled, or tightened DROP/REJECT forward rules.
    out.drop_rules = curr
        .drop_rules
        .difference(&prev.drop_rules)
        .cloned()
        .collect();

    // What only a removed rule or port forward let through.
    let within = |zone: &str| {
        let mut zones = curr.zones.iter();
        zones.any(|z| z.enabled && z.name == zone && z.forward == Policy::Accept)
    };
    let only_by = |rule: &ForwardRule| {
        if curr.default_forward == Policy::Accept || (rule.src == rule.dest && within(&rule.src)) {
            return None;
        }
        let family = rule
            .family
            .without(|f| forwards(&rule.src, &rule.dest, f))?;
        Some(ForwardRule {
            family,
            ..rule.clone()
        })
    };
    out.removed_allows = prev
        .allow_rules
        .difference(&curr.allow_rules)
        .filter_map(only_by)
        .collect();
    out.allows = curr.allow_rules.iter().cloned().collect();
    out.removed_forwards = prev
        .port_forwards
        .difference(&curr.port_forwards)
        .cloned()
        .collect();
    out.forwards = curr.port_forwards.iter().cloned().collect();
    if prev.ways != curr.ways {
        out.ways = [prev.ways.clone(), curr.ways.clone()];
    }

    out
}
