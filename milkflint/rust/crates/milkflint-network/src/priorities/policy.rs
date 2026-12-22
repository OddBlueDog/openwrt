//! One policy for the packet rules and the sampler's protected connections.
use std::net::IpAddr;

use milkflint_sys::uci::Package;
use serde::Deserialize;

use super::detect::Flow;

// Checked against their published lists 2026-12-12, and again before each
// release: Microsoft 365 worldwide, Teams Optimize ID 11; Zoom Meetings UDP
// 3478, 3479 and 8801-8810, which have identical lists.
pub(super) const TEAMS: &str = "52.112.0.0/14\n52.122.0.0/15\n2603:1063::/38";
pub(super) const ZOOM: &str = include_str!("zoom.txt");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Off,
    Observe,
    Background,
}

impl Mode {
    fn parse(s: Option<&str>) -> Result<Self, &'static str> {
        match s {
            Some("off") => Ok(Self::Off),
            Some("observe") => Ok(Self::Observe),
            Some("background") | None => Ok(Self::Background),
            _ => Err("Unknown detector setting"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Priority {
    Normal,
    Background,
    Voice,
    Gaming,
    Video,
}

impl Priority {
    pub(super) const fn dscp(self) -> u8 {
        match self {
            Self::Normal => 0,
            Self::Background => 1,
            Self::Voice => 46,
            Self::Gaming => 32,
            Self::Video => 34,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Protocol {
    Any,
    Tcp,
    Udp,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Network(pub(super) IpAddr, u8);

impl Network {
    pub(super) fn parse(text: &str) -> Option<Self> {
        let (address, mask) = text.split_once('/')?;
        let ip = address.parse::<IpAddr>().ok()?;
        if !mask.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let bits = mask.parse::<u8>().ok()?;
        (bits <= if ip.is_ipv4() { 32 } else { 128 }).then_some(Self(ip, bits))
    }

    pub(super) fn contains(self, ip: IpAddr) -> bool {
        match (self.0, ip) {
            (IpAddr::V4(a), IpAddr::V4(b)) => {
                (a.to_bits() ^ b.to_bits()).leading_zeros() >= u32::from(self.1)
            }
            (IpAddr::V6(a), IpAddr::V6(b)) => {
                (a.to_bits() ^ b.to_bits()).leading_zeros() >= u32::from(self.1)
            }
            _ => false,
        }
    }

    pub(super) fn cidr(self) -> String {
        let n = u32::from(self.1);
        let base = match self.0 {
            IpAddr::V4(a) => IpAddr::V4(std::net::Ipv4Addr::from_bits(
                a.to_bits() & u32::MAX.checked_shl(32_u32.saturating_sub(n)).unwrap_or(0),
            )),
            IpAddr::V6(a) => IpAddr::V6(std::net::Ipv6Addr::from_bits(
                a.to_bits()
                    & u128::MAX
                        .checked_shl(128_u32.saturating_sub(n))
                        .unwrap_or(0),
            )),
        };
        format!("{base}/{n}")
    }
}

pub(super) fn mac(s: &str) -> bool {
    s.len() == 17
        && s.split(':')
            .all(|b| b.len() == 2 && b.bytes().all(|c| c.is_ascii_hexdigit()))
}

// Parse once when loading the policy. The nft rules and the connection
// sampler must agree on the exact same set of client addresses and ports.
#[derive(Debug, Deserialize)]
#[serde(try_from = "String")]
pub(super) enum Source {
    Any,
    Mac(String),
    Ip(IpAddr),
    Subnet(Network),
}

impl TryFrom<String> for Source {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value == "any" {
            Ok(Self::Any)
        } else if mac(&value) {
            Ok(Self::Mac(value))
        } else if let Ok(ip) = value.parse() {
            Ok(Self::Ip(ip))
        } else {
            Network::parse(&value)
                .map(Self::Subnet)
                .ok_or("Invalid source")
        }
    }
}

impl Source {
    pub(super) const fn address(&self) -> Option<IpAddr> {
        match self {
            Self::Ip(ip) | Self::Subnet(Network(ip, _)) => Some(*ip),
            Self::Any | Self::Mac(_) => None,
        }
    }

    fn matches(&self, src: IpAddr, ether: Option<&str>) -> bool {
        match self {
            Self::Any => true,
            Self::Ip(ip) => *ip == src,
            Self::Subnet(net) => net.contains(src),
            // Keep a possible manual exception out of automatic detection
            // until the neighbour's MAC is known.
            Self::Mac(mac) => ether.is_none_or(|m| m.eq_ignore_ascii_case(mac)),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(try_from = "String")]
pub(super) struct Ports(Option<(u16, u16)>);

impl TryFrom<String> for Ports {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.is_empty() {
            return Ok(Self::default());
        }
        let port = |s: &str| {
            if s.len() > 5 || !s.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            s.parse::<u16>().ok().filter(|p| *p > 0)
        };
        let (a, b) = value.split_once('-').unwrap_or((&value, &value));
        port(a)
            .zip(port(b))
            .filter(|(lo, hi)| lo <= hi)
            .map(|pair| Self(Some(pair)))
            .ok_or("Invalid port range")
    }
}

impl Ports {
    pub(super) const fn empty(self) -> bool {
        self.0.is_none()
    }

    fn matches(self, port: u16) -> bool {
        self.0.is_none_or(|(lo, hi)| (lo..=hi).contains(&port))
    }
}

impl std::fmt::Display for Ports {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            None => Ok(()),
            Some((lo, hi)) if lo == hi => write!(f, "{lo}"),
            Some((lo, hi)) => write!(f, "{lo}-{hi}"),
        }
    }
}

fn destination<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Network>, D::Error> {
    let text = String::deserialize(d)?;
    if text.is_empty() {
        return Ok(None);
    }
    Network::parse(&text)
        .map(Some)
        .ok_or_else(|| serde::de::Error::custom("Invalid destination subnet"))
}

// Only omission is a wildcard. Reject null so a bad filter cannot silently broaden a rule.
fn marking<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u8>, D::Error> {
    u8::deserialize(d).map(Some)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rule {
    // Display metadata only. Never interpolate a user label into nft syntax.
    #[serde(default)]
    name: String,
    pub(super) enabled: bool,
    pub(super) device: Source,
    pub(super) priority: Priority,
    pub(super) protocol: Protocol,
    #[serde(deserialize_with = "destination")]
    pub(super) subnet: Option<Network>,
    #[serde(default, rename = "sourcePorts")]
    pub(super) source_ports: Ports,
    // None matches every original marking. DSCP zero is a real filter.
    #[serde(default, rename = "matchDscp", deserialize_with = "marking")]
    pub(super) match_dscp: Option<u8>,
    pub(super) ports: Ports,
    #[serde(default)]
    pub(super) preset: bool,
    #[serde(default)]
    pub(super) ports6: Ports,
}

impl Rule {
    fn valid(&self) -> bool {
        if self.name.encode_utf16().count() > 64 || self.name.chars().any(char::is_control) {
            return false;
        }
        if let (Some(src), Some(dst)) = (self.device.address(), self.subnet)
            && src.is_ipv4() != dst.0.is_ipv4()
        {
            return false;
        }
        let promote = !matches!(self.priority, Priority::Normal | Priority::Background);
        if self.preset && self.priority != Priority::Gaming
            || self
                .match_dscp
                .is_some_and(|d| d > 63 || (self.preset && d != 0))
            || self.priority == Priority::Gaming && self.protocol != Protocol::Udp
            || promote
                && (self.protocol == Protocol::Any
                    || (self.ports.empty() && self.source_ports.empty()))
        {
            return false;
        }
        !promote
            || [self.source_ports, self.ports, self.ports6]
                .iter()
                .all(|p| p.0 != Some((1, 65535)))
    }

    pub(super) const fn ports(&self, v6: bool) -> Ports {
        if v6 && !self.ports6.empty() {
            self.ports6
        } else {
            self.ports
        }
    }

    fn protects(&self, f: Flow, ether: Option<&str>) -> bool {
        self.enabled
            // The sampler cannot see packet DSCP. Only CS0 can reach the
            // automatic demotion step. Marked overrides win in nft itself.
            && self.match_dscp.unwrap_or(0) == 0
            && self.device.matches(f.src, ether)
            && (self.protocol == Protocol::Any || (self.protocol == Protocol::Udp) == f.udp)
            && self.subnet.is_none_or(|n| n.contains(f.dst))
            && self.source_ports.matches(f.sport)
            && self.ports(f.src.is_ipv6()).matches(f.dport)
    }
}

#[derive(Debug)]
pub(super) struct Trust {
    pub(super) default: bool,
    pub(super) exceptions: Vec<Source>,
}

impl Trust {
    pub(super) const fn active(&self) -> bool {
        !self.default || !self.exceptions.is_empty()
    }
}

/// What makes one device's connections from one local port a swarm, unless
/// `milkflint.priorities` says otherwise (`p2p_min_peers`, `p2p_min_kbit`): this
/// many remote addresses, moving this much between them one way.
pub(super) const SWARM_PEERS: u64 = 10;
pub(super) const SWARM_KBIT: u64 = 2000;

/// A whole number of an option, within its limits; `usual` when it isn't set.
fn whole(text: Option<&str>, usual: u64, limits: std::ops::RangeInclusive<u64>) -> Option<u64> {
    let Some(text) = text else {
        return Some(usual);
    };
    if text.is_empty() || text.len() > 7 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|n| limits.contains(n))
}

#[derive(Debug)]
pub(super) struct Policy {
    pub(super) automatic: bool,
    pub(super) trust: Trust,
    pub(super) watch: bool,
    pub(super) rules: Vec<Rule>,
    pub(super) p2p: Mode,
    pub(super) downloads: Mode,
    pub(super) kbit: u64,
    pub(super) swarm_peers: usize,
    pub(super) swarm_kbit: u64,
}

impl Policy {
    pub(super) fn read(milk: &Package, kbit: u64) -> Result<Self, &'static str> {
        // Only absent options inherit defaults. A list in place of a scalar
        // must not silently enable a switch or discard trust exceptions.
        let get = |key| {
            milk.get("priorities", key)
                .map(|v| v.as_str().ok_or("Expected a single priority option value"))
                .transpose()
        };
        // Existing configurations have only the service switch and run both.
        let enabled = |key| match get(key)? {
            Some("0") => Ok(false),
            Some("1") | None => Ok(true),
            _ => Err("Unknown priority switch"),
        };
        let automatic = enabled("automatic")?;
        let custom = enabled("custom")?;
        if !automatic && !custom {
            return Err("Both priority switches are off");
        }
        let raw = if custom {
            get("rules")?.unwrap_or("[]")
        } else {
            "[]"
        };
        if raw.len() > 16384 {
            return Err("Priority rules too long");
        }
        let rules: Vec<Rule> = serde_json::from_str(raw).map_err(|_| "Invalid priority rules")?;
        if rules.len() > 64 || !rules.iter().all(Rule::valid) {
            return Err("Check the devices, services and port ranges in priority rules");
        }
        let devices = get("trust_exceptions")?.unwrap_or("[]");
        if devices.len() > 4096 {
            return Err("Device trust list too long");
        }
        let exceptions: Vec<Source> =
            serde_json::from_str(devices).map_err(|_| "Invalid device trust list")?;
        if exceptions.len() > 64
            || exceptions
                .iter()
                .any(|s| !matches!(s, Source::Ip(_) | Source::Mac(_)))
        {
            return Err("Choose up to 64 individual IP or MAC addresses for device trust");
        }
        // A paused detector's saved options cannot affect custom rules.
        let detector = |key| if automatic { get(key) } else { Ok(None) };
        let swarm = "Check the peers and the pace that make a swarm (p2p_min_peers, p2p_min_kbit)";
        let swarm_peers = whole(detector("p2p_min_peers")?, SWARM_PEERS, 3..=100)
            .and_then(|n| usize::try_from(n).ok())
            .ok_or(swarm)?;
        let swarm_kbit =
            whole(detector("p2p_min_kbit")?, SWARM_KBIT, 100..=1_000_000).ok_or(swarm)?;
        let downloads = if automatic {
            Mode::parse(get("downloads")?)?
        } else {
            Mode::Off
        };
        Ok(Self {
            rules,
            automatic,
            swarm_peers,
            swarm_kbit,
            trust: Trust {
                default: enabled("trust_devices")?,
                exceptions,
            },
            watch: enabled("watch_priority")?,
            p2p: if automatic {
                Mode::parse(get("p2p")?)?
            } else {
                Mode::Off
            },
            // Large is a share of the line, so without its speed there are none.
            downloads: if kbit == 0 { Mode::Off } else { downloads },
            kbit,
        })
    }

    pub(super) fn protected(&self, f: Flow, ether: Option<&str>) -> bool {
        if self.rules.iter().any(|r| r.protects(f, ether)) {
            return true;
        }
        if !self.automatic || !f.udp {
            return false;
        }
        let member = |list: &str| {
            list.lines()
                .filter_map(Network::parse)
                .any(|n| n.contains(f.dst))
        };
        (matches!(f.dport, 3478..=3481) && (50000..=50039).contains(&f.sport) && member(TEAMS))
            || (matches!(f.dport,3478..=3479 | 8801..=8810) && member(ZOOM))
    }
}
