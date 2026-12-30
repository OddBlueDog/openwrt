//! Tailscale's reports as the page's replies: its status, the exit nodes
//! there are, a ping and its connection check.
//!
//! Pure: JSON as Tailscale writes it (`ipnstate.Status`, `ipnstate.PingResult`,
//! `netcheck.Report`) in, [`super::wire`] out. Every field may be missing or
//! null: Go writes an empty list as `null`, and Tailscale calls none of these
//! formats stable.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::settings::ExitNode as Chosen;
use super::wire::{
    CheckReply, ExitInUse, ExitNode, Me, Peer, PingReply, Problem, RelayDistance, SharedRange,
    State, Tailnet, Via,
};

/// The devices a reply lists at most: a page's worth, not a company's.
pub const MAX_PEERS: usize = 500;
/// The relays a connection check lists.
const MAX_RELAYS: usize = 5;
/// What the names of a VPN provider's exit nodes end in: hundreds of them,
/// in every tailnet with that add-on, none anyone's device.
const PROVIDER_SUFFIX: &str = ".mullvad.ts.net";
/// Tailscale's message for `routes_off` (its `healthmsg` package).
const ROUTES_OFF: &str = "Some peers are advertising routes but --accept-routes is false";
/// Go's zero time.
const NEVER: &str = "0001-01-01T00:00:00Z";

/// `ipnstate.Status`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Raw {
    version: Option<String>,
    backend_state: Option<String>,
    have_node_key: Option<bool>,
    #[serde(rename = "AuthURL")]
    auth_url: Option<String>,
    #[serde(rename = "Self")]
    me: Option<RawPeer>,
    health: Option<Vec<String>>,
    current_tailnet: Option<RawTailnet>,
    peer: Option<BTreeMap<String, RawPeer>>,
    user: Option<BTreeMap<String, RawUser>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct RawTailnet {
    name: Option<String>,
    #[serde(rename = "MagicDNSSuffix")]
    suffix: Option<String>,
    #[serde(rename = "MagicDNSEnabled")]
    names: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct RawUser {
    login_name: Option<String>,
    display_name: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct RawLocation {
    country: Option<String>,
    city: Option<String>,
    priority: Option<i64>,
}

/// `ipnstate.PeerStatus`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct RawPeer {
    #[serde(rename = "ID")]
    id: Option<String>,
    host_name: Option<String>,
    #[serde(rename = "DNSName")]
    dns_name: Option<String>,
    #[serde(rename = "OS")]
    os: Option<String>,
    #[serde(rename = "UserID")]
    user_id: Option<i64>,
    #[serde(rename = "AltSharerUserID")]
    sharer_id: Option<i64>,
    #[serde(rename = "TailscaleIPs")]
    addresses: Option<Vec<String>>,
    #[serde(rename = "AllowedIPs")]
    allowed: Option<Vec<String>>,
    tags: Option<Vec<String>>,
    primary_routes: Option<Vec<String>>,
    cur_addr: Option<String>,
    relay: Option<String>,
    peer_relay: Option<String>,
    rx_bytes: Option<i64>,
    tx_bytes: Option<i64>,
    last_seen: Option<String>,
    online: Option<bool>,
    exit_node: Option<bool>,
    exit_node_option: Option<bool>,
    active: Option<bool>,
    sharee_node: Option<bool>,
    expired: Option<bool>,
    key_expiry: Option<String>,
    location: Option<RawLocation>,
}

/// A text that says something.
fn some(v: Option<&String>) -> Option<String> {
    v.filter(|s| !s.is_empty()).cloned()
}

/// A time that is one.
fn time(v: Option<&String>) -> Option<String> {
    some(v).filter(|t| t != NEVER)
}

fn yes(v: Option<bool>) -> bool {
    v == Some(true)
}

/// A name without DNS's last dot.
fn undotted(v: Option<&String>) -> Option<String> {
    some(v.map(|n| n.trim_end_matches('.').to_owned()).as_ref())
}

/// The numbered endings Go adds to a commit (`1.106.4-tdeadbeef-gcafe`),
/// left out.
fn version(v: &str) -> String {
    v.split('-').next().unwrap_or_default().to_owned()
}

/// Tailnet addresses, IPv4 first.
fn addresses(v: Option<&Vec<String>>) -> Vec<String> {
    let mut a = v.cloned().unwrap_or_default();
    a.sort_by_key(|x| x.contains(':'));
    a
}

impl RawPeer {
    /// Its name as the tailnet has it (`nas-1`), else its own host name.
    fn name(&self) -> String {
        undotted(self.dns_name.as_ref())
            .and_then(|n| n.split('.').next().map(str::to_owned))
            .filter(|n| !n.is_empty())
            .or_else(|| some(self.host_name.as_ref()))
            .unwrap_or_default()
    }

    /// One of a VPN provider's exit nodes.
    fn is_providers(&self) -> bool {
        undotted(self.dns_name.as_ref()).is_some_and(|n| n.ends_with(PROVIDER_SUFFIX))
    }

    fn allows(&self, range: &str) -> bool {
        self.allowed
            .as_ref()
            .is_some_and(|a| a.iter().any(|x| x == range))
    }

    /// How packets go to it now, and through what. Nothing while it isn't
    /// active: the last way there may not be the next.
    fn way(&self) -> (Option<Via>, Option<String>) {
        if !yes(self.active) {
            return (None, None);
        }
        way(
            self.cur_addr.as_ref(),
            self.peer_relay.as_ref(),
            self.relay.as_ref(),
        )
    }
}

/// Direct when there's an address, else relayed: by a device of the
/// tailnet, or by one of the control server's relays.
fn way(
    direct: Option<&String>,
    peer_relay: Option<&String>,
    relay: Option<&String>,
) -> (Option<Via>, Option<String>) {
    let ways = [
        (Via::Direct, some(direct)),
        // `ip:port:vni:42`: the address is what says something
        (
            Via::PeerRelay,
            some(peer_relay).map(|a| a.split(":vni:").next().unwrap_or_default().to_owned()),
        ),
        (Via::Relay, some(relay)),
    ];
    ways.into_iter()
        .find_map(|(via, through)| through.map(|t| (Some(via), Some(t))))
        .unwrap_or_default()
}

impl Raw {
    /// Where the router stands, once tailscaled answers.
    pub fn state(&self) -> State {
        match self.backend_state.as_deref() {
            Some("NeedsLogin") => State::NeedsLogin,
            Some("NeedsMachineAuth") => State::NeedsApproval,
            Some("Stopped") => State::Stopped,
            Some("Running") => State::Running,
            // NoState, Starting, and any to come
            _ => State::Starting,
        }
    }

    /// The router has been signed in: it has a place in a tailnet, though
    /// its key may have expired.
    pub fn signed_in(&self) -> bool {
        yes(self.have_node_key)
    }

    /// The page to open to sign in.
    pub fn auth_url(&self) -> Option<String> {
        some(self.auth_url.as_ref()).filter(|u| {
            (u.starts_with("https://") || u.starts_with("http://"))
                && u.bytes().all(|b| b.is_ascii_graphic())
        })
    }

    /// Tailscale's version.
    pub fn version(&self) -> Option<String> {
        some(self.version.as_ref()).map(|v| version(&v))
    }

    /// The router's stable id in its tailnet.
    pub fn id(&self) -> Option<String> {
        some(self.me.as_ref()?.id.as_ref())
    }

    /// The tailnet, once the control server has said which.
    pub fn tailnet(&self) -> Option<Tailnet> {
        let t = self.current_tailnet.as_ref()?;
        Some(Tailnet {
            name: t.name.clone().unwrap_or_default(),
            suffix: undotted(t.suffix.as_ref()),
            names: yes(t.names),
        })
    }

    fn owner(&self, p: &RawPeer) -> Option<String> {
        let id = p.user_id?.to_string();
        let u = self.user.as_ref()?.get(&id)?;
        some(u.display_name.as_ref()).or_else(|| some(u.login_name.as_ref()))
    }

    /// This router, with the ranges it's set to share and whether each is
    /// let through; none until it has a tailnet address.
    pub fn me(&self, shared: &[String]) -> Option<Me> {
        let p = self.me.as_ref()?;
        let addresses = addresses(p.addresses.as_ref());
        if addresses.is_empty() {
            return None;
        }
        let expired = yes(p.expired);
        Some(Me {
            name: p.name(),
            dns_name: undotted(p.dns_name.as_ref()),
            addresses,
            owner: self.owner(p),
            tags: p.tags.clone().unwrap_or_default(),
            key_expiry: time(p.key_expiry.as_ref()),
            expired,
            relay: some(p.relay.as_ref()),
            routes: shared
                .iter()
                .map(|r| SharedRange {
                    range: r.clone(),
                    approved: p.allows(r),
                })
                .collect(),
            exit_approved: yes(p.exit_node_option) || p.allows("0.0.0.0/0"),
        })
    }

    /// The other devices, those online first, then by name; and how many
    /// there are.
    ///
    /// Left out: a VPN provider's exit nodes (unless in use), and devices
    /// that are only there because something was shared with them.
    pub fn peers(&self) -> (Vec<Peer>, usize) {
        let mut out: Vec<Peer> = self
            .peer
            .iter()
            .flat_map(BTreeMap::values)
            .filter(|p| !yes(p.sharee_node) && (!p.is_providers() || yes(p.exit_node)))
            .map(|p| {
                let (via, through) = p.way();
                let online = yes(p.online);
                Peer {
                    id: p.id.clone().unwrap_or_default(),
                    name: p.name(),
                    dns_name: undotted(p.dns_name.as_ref()),
                    addresses: addresses(p.addresses.as_ref()),
                    os: p.os.clone().unwrap_or_default(),
                    owner: self.owner(p),
                    tags: p.tags.clone().unwrap_or_default(),
                    online,
                    active: yes(p.active),
                    via,
                    through,
                    rx: p.rx_bytes.unwrap_or(0).try_into().unwrap_or(0),
                    tx: p.tx_bytes.unwrap_or(0).try_into().unwrap_or(0),
                    last_seen: time(p.last_seen.as_ref()).filter(|_| !online),
                    expired: yes(p.expired),
                    shared_in: p.sharer_id.is_some_and(|i| i != 0),
                    exit_option: yes(p.exit_node_option),
                    routes: p
                        .primary_routes
                        .iter()
                        .flatten()
                        .filter(|r| !r.ends_with("/0"))
                        .cloned()
                        .collect(),
                }
            })
            .collect();
        out.sort_by(|a, b| {
            b.online
                .cmp(&a.online)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.id.cmp(&b.id))
        });
        let total = out.len();
        out.truncate(MAX_PEERS);
        (out, total)
    }

    /// The exit node in use: the device marked as such, or `chosen` (the
    /// one Tailscale has been told to use) when no device is.
    ///
    /// Tailscale stops mentioning an exit node that has left the tailnet,
    /// and goes on holding back all that was to go through it.
    pub fn exit_in_use(&self, chosen: &Chosen) -> Option<ExitInUse> {
        let mut peers = self.peer.iter().flat_map(BTreeMap::values);
        if let Some(p) = peers.find(|p| yes(p.exit_node)) {
            return Some(ExitInUse {
                name: Some(p.name()).filter(|n| !n.is_empty()),
                address: addresses(p.addresses.as_ref()).into_iter().next(),
                online: yes(p.online),
                gone: !yes(p.exit_node_option),
            });
        }
        if *chosen == Chosen::None || self.state() != State::Running {
            return None;
        }
        Some(ExitInUse {
            name: None,
            address: match chosen {
                Chosen::At(a) => Some(a.to_string()),
                Chosen::None | Chosen::Auto => None,
            },
            online: false,
            gone: true,
        })
    }

    /// What Tailscale says is wrong.
    pub fn problems(&self) -> Vec<Problem> {
        self.health
            .iter()
            .flatten()
            .filter(|t| !t.trim().is_empty())
            .map(|t| Problem {
                code: t.contains(ROUTES_OFF).then_some("routes_off"),
                text: t.trim().to_owned(),
            })
            .collect()
    }

    /// The exit nodes there are: the tailnet's own by name, then a VPN
    /// provider's, one a city (its best), by country and city.
    pub fn exit_nodes(&self) -> Vec<ExitNode> {
        let mut own: Vec<ExitNode> = Vec::new();
        let mut cities: BTreeMap<(String, String), (i64, ExitNode)> = BTreeMap::new();
        for p in self.peer.iter().flat_map(BTreeMap::values) {
            if !yes(p.exit_node_option) {
                continue;
            }
            let Some(address) = addresses(p.addresses.as_ref()).into_iter().next() else {
                continue;
            };
            let at = p.location.as_ref();
            let node = ExitNode {
                address,
                name: p.name(),
                online: yes(p.online),
                country: at.and_then(|l| some(l.country.as_ref())),
                city: at.and_then(|l| some(l.city.as_ref())),
            };
            let Some(country) = node.country.clone().filter(|_| p.is_providers()) else {
                own.push(node);
                continue;
            };
            let place = (country, node.city.clone().unwrap_or_default());
            let rank = at.and_then(|l| l.priority).unwrap_or(0);
            match cities.get(&place) {
                // an equal one stays as it was first met: the same each time
                Some((best, _)) if *best >= rank => {}
                _ => drop(cities.insert(place, (rank, node))),
            }
        }
        own.sort_by_key(|n| (n.name.to_lowercase(), n.address.clone()));
        own.extend(cities.into_values().map(|(_, n)| n));
        own
    }
}

/// `ipnstate.PingResult`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct RawPing {
    err: Option<String>,
    latency_seconds: Option<f64>,
    endpoint: Option<String>,
    peer_relay: Option<String>,
    #[serde(rename = "DERPRegionCode")]
    relay: Option<String>,
}

impl RawPing {
    /// As the page shows it.
    pub fn reply(&self) -> PingReply {
        if let Some(e) = some(self.err.as_ref()) {
            return PingReply::failed("refused", Some(e));
        }
        let (via, through) = way(
            self.endpoint.as_ref(),
            self.peer_relay.as_ref(),
            self.relay.as_ref(),
        );
        PingReply {
            ok: true,
            ms: self.latency_seconds.map(|s| tenths(s * 1000.0)),
            via,
            through,
            error: None,
            detail: None,
        }
    }
}

impl PingReply {
    /// One that didn't work, and why.
    pub const fn failed(error: &'static str, detail: Option<String>) -> Self {
        Self {
            ok: false,
            ms: None,
            via: None,
            through: None,
            error: Some(error),
            detail,
        }
    }
}

/// To a tenth: what a page shows of a millisecond.
fn tenths(ms: f64) -> f64 {
    (ms * 10.0).round() / 10.0
}

/// `tailcfg.DERPMap`: the relays' names.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct RawRelays {
    regions: Option<BTreeMap<String, RawRegion>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct RawRegion {
    region_code: Option<String>,
    region_name: Option<String>,
}

/// `netcheck.Report`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct RawCheck {
    #[serde(rename = "UDP")]
    udp: Option<bool>,
    #[serde(rename = "MappingVariesByDestIP")]
    varies: Option<bool>,
    /// Region to nanoseconds.
    #[serde(rename = "RegionLatency")]
    latency: Option<BTreeMap<String, f64>>,
    #[serde(rename = "GlobalV4")]
    v4: Option<String>,
    #[serde(rename = "GlobalV6")]
    v6: Option<String>,
}

impl RawCheck {
    /// As the page shows it, the relays named from `relays`.
    pub fn reply(&self, relays: &RawRelays) -> CheckReply {
        let named = |id: &str| {
            let r = relays.regions.as_ref().and_then(|m| m.get(id));
            let code = r
                .and_then(|r| some(r.region_code.as_ref()))
                .unwrap_or_else(|| id.to_owned());
            let name = r
                .and_then(|r| some(r.region_name.as_ref()))
                .unwrap_or_else(|| code.clone());
            (code, name)
        };
        let mut nearest: Vec<RelayDistance> = self
            .latency
            .iter()
            .flatten()
            .map(|(id, ns)| {
                let (code, name) = named(id);
                RelayDistance {
                    code,
                    name,
                    ms: tenths(ns / 1_000_000.0),
                }
            })
            .collect();
        nearest.sort_by(|a, b| a.ms.total_cmp(&b.ms).then_with(|| a.code.cmp(&b.code)));
        nearest.truncate(MAX_RELAYS);
        CheckReply {
            ok: true,
            udp: yes(self.udp),
            ipv4: some(self.v4.as_ref()),
            ipv6: some(self.v6.as_ref()),
            hard_nat: self.varies,
            relays: nearest,
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::float_cmp,
    reason = "tests"
)]
mod tests {
    use proptest::prelude::*;
    use serde_json::{Value, json};

    use super::*;

    /// A tailnet of one of everything, as `tailscale status --json` has it.
    pub(super) fn tailnet() -> Value {
        json!({
            "Version": "1.106.4-t0123456-gabcdef",
            "TUN": true,
            "BackendState": "Running",
            "HaveNodeKey": true,
            "AuthURL": "",
            "TailscaleIPs": ["100.64.0.1", "fd7a:115c:a1e0::1"],
            "Self": {
                "ID": "nSELF", "HostName": "MilkFlint", "DNSName": "home-router.tail1234.ts.net.",
                "OS": "linux", "UserID": 7,
                "TailscaleIPs": ["fd7a:115c:a1e0::1", "100.64.0.1"],
                "AllowedIPs": ["100.64.0.1/32", "fd7a:115c:a1e0::1/128", "192.168.1.0/24"],
                "Relay": "lhr", "Online": true, "KeyExpiry": "2027-06-01T10:00:00Z"
            },
            "Health": ["Some peers are advertising routes but --accept-routes is false", " ", "UDP is blocked"],
            "MagicDNSSuffix": "tail1234.ts.net",
            "CurrentTailnet": { "Name": "sam@example.com", "MagicDNSSuffix": "tail1234.ts.net", "MagicDNSEnabled": true },
            "Peer": {
                "nodekey:a": {
                    "ID": "nPHONE", "HostName": "localhost", "DNSName": "phone.tail1234.ts.net.", "OS": "iOS", "UserID": 7,
                    "TailscaleIPs": ["100.64.0.2"], "CurAddr": "198.51.100.4:41641", "Relay": "lhr",
                    "RxBytes": 10, "TxBytes": 20, "LastSeen": "0001-01-01T00:00:00Z", "Online": true, "Active": true
                },
                "nodekey:b": {
                    "ID": "nCABIN", "HostName": "cabin", "DNSName": "Cabin.tail1234.ts.net.", "OS": "linux", "UserID": 9,
                    "TailscaleIPs": ["100.64.0.3"], "Tags": ["tag:router"], "PrimaryRoutes": ["192.168.7.0/24", "0.0.0.0/0"],
                    "Relay": "fra", "Online": true, "Active": true, "ExitNodeOption": true
                },
                "nodekey:c": {
                    "ID": "nOLD", "HostName": "old-laptop", "DNSName": "", "OS": "windows", "UserID": 8, "AltSharerUserID": 8,
                    "TailscaleIPs": ["100.64.0.4"], "CurAddr": "203.0.113.9:1", "LastSeen": "2026-12-01T08:00:00Z",
                    "Online": false, "Active": false, "Expired": true, "RxBytes": -1
                },
                "nodekey:d": { "ID": "nSHAREE", "DNSName": "x.other.ts.net.", "ShareeNode": true },
                "nodekey:e": {
                    "ID": "nM1", "DNSName": "se-sto-wg-001.mullvad.ts.net.", "TailscaleIPs": ["100.80.0.1"], "Online": true,
                    "ExitNodeOption": true, "Location": { "Country": "Sweden", "City": "Stockholm", "Priority": 50 }
                },
                "nodekey:f": {
                    "ID": "nM2", "DNSName": "se-sto-wg-002.mullvad.ts.net.", "TailscaleIPs": ["100.80.0.2"], "Online": true,
                    "ExitNodeOption": true, "Location": { "Country": "Sweden", "City": "Stockholm", "Priority": 100 }
                },
                "nodekey:g": {
                    "ID": "nM3", "DNSName": "al-tia-wg-001.mullvad.ts.net.", "TailscaleIPs": ["100.80.0.3"], "Online": true,
                    "ExitNodeOption": true, "Location": { "Country": "Albania", "City": "Tirana" }
                }
            },
            "User": {
                "7": { "ID": 7, "LoginName": "sam@example.com", "DisplayName": "Sam" },
                "8": { "ID": 8, "LoginName": "alex@example.org", "DisplayName": "" }
            }
        })
    }

    fn raw(v: Value) -> Raw {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn the_routers_own_place() {
        let r = raw(tailnet());
        assert_eq!(r.state(), State::Running);
        assert_eq!(r.version().as_deref(), Some("1.106.4"));
        assert_eq!(r.id().as_deref(), Some("nSELF"));
        assert_eq!(r.auth_url(), None);
        let me = r
            .me(&["192.168.1.0/24".into(), "10.4.0.0/24".into()])
            .unwrap();
        assert_eq!(me.name, "home-router", "the tailnet's name for it");
        assert_eq!(me.dns_name.as_deref(), Some("home-router.tail1234.ts.net"));
        assert_eq!(me.addresses, ["100.64.0.1", "fd7a:115c:a1e0::1"]);
        assert_eq!(me.owner.as_deref(), Some("Sam"));
        assert_eq!(me.key_expiry.as_deref(), Some("2027-06-01T10:00:00Z"));
        let approved: Vec<(&str, bool)> = me
            .routes
            .iter()
            .map(|r| (r.range.as_str(), r.approved))
            .collect();
        assert_eq!(approved, [("192.168.1.0/24", true), ("10.4.0.0/24", false)]);
        assert!(!me.exit_approved);
        assert_eq!(
            r.tailnet(),
            Some(Tailnet {
                name: "sam@example.com".into(),
                suffix: Some("tail1234.ts.net".into()),
                names: true
            })
        );
    }

    #[test]
    fn an_exit_node_is_approved_either_way_it_says_so() {
        let mut v = tailnet();
        v["Self"]["ExitNodeOption"] = json!(true);
        assert!(raw(v).me(&[]).unwrap().exit_approved);
        let mut v = tailnet();
        v["Self"]["AllowedIPs"] = json!(["100.64.0.1/32", "0.0.0.0/0", "::/0"]);
        assert!(raw(v).me(&[]).unwrap().exit_approved);
    }

    #[test]
    fn peers_as_people_think_of_them() {
        let (p, total) = raw(tailnet()).peers();
        let names: Vec<&str> = p.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Cabin", "phone", "old-laptop"], "online first");
        assert_eq!(total, 3, "no provider's nodes, no sharees");

        let cabin = &p[0];
        assert_eq!(cabin.via, Some(Via::Relay));
        assert_eq!(cabin.through.as_deref(), Some("fra"));
        assert_eq!(cabin.routes, ["192.168.7.0/24"]);
        assert_eq!(cabin.owner, None, "a user the tailnet doesn't name");
        assert!(cabin.exit_option && !cabin.shared_in);

        let phone = &p[1];
        assert_eq!(phone.via, Some(Via::Direct));
        assert_eq!(phone.through.as_deref(), Some("198.51.100.4:41641"));
        assert_eq!((phone.rx, phone.tx), (10, 20));
        assert_eq!(phone.last_seen, None);

        let old = &p[2];
        assert_eq!((old.via, old.through.as_deref()), (None, None));
        assert_eq!(old.last_seen.as_deref(), Some("2026-12-01T08:00:00Z"));
        assert_eq!(old.owner.as_deref(), Some("alex@example.org"));
        assert!(old.expired && old.shared_in);
        assert_eq!(old.rx, 0);
    }

    #[test]
    fn a_big_tailnet_is_cut_after_the_devices_online() {
        let peers: serde_json::Map<String, Value> = (0..MAX_PEERS + 20)
            .map(|i| {
                (
                    format!("nodekey:{i}"),
                    json!({ "ID": i.to_string(), "HostName": format!("d{i:04}"), "Online": i >= 40 }),
                )
            })
            .collect();
        let (p, total) = raw(json!({ "Peer": peers })).peers();
        assert_eq!((p.len(), total), (MAX_PEERS, MAX_PEERS + 20));
        assert_eq!(p[0].name, "d0040");
    }

    #[test]
    fn devices_of_one_name_stay_in_one_order() {
        let r = raw(json!({ "Peer": {
            "k1": { "ID": "n2", "HostName": "Nas" }, "k2": { "ID": "n1", "HostName": "nas" },
            "k3": { "ID": "n0", "HostName": "tv", "ExitNodeOption": true },
        } }));
        let ids: Vec<String> = r.peers().0.into_iter().map(|p| p.id).collect();
        assert_eq!(ids, ["n1", "n2", "n0"]);
        // one that has no address yet can't be chosen
        assert_eq!(r.exit_nodes().len(), 0);
    }

    #[test]
    fn relayed_by_a_device_of_the_tailnet() {
        let r = raw(json!({ "Peer": { "k": {
            "Active": true, "CurAddr": "", "PeerRelay": "198.51.100.9:7777:vni:12", "Relay": "lhr"
        } } }));
        let (p, _) = r.peers();
        assert_eq!(p[0].via, Some(Via::PeerRelay));
        assert_eq!(p[0].through.as_deref(), Some("198.51.100.9:7777"));
    }

    #[test]
    fn exit_nodes_to_choose() {
        let n = raw(tailnet()).exit_nodes();
        let listed: Vec<(&str, Option<&str>)> = n
            .iter()
            .map(|n| (n.address.as_str(), n.city.as_deref()))
            .collect();
        assert_eq!(
            listed,
            [
                ("100.64.0.3", None),
                ("100.80.0.3", Some("Tirana")),
                ("100.80.0.2", Some("Stockholm")),
            ],
            "the tailnet's own, then the best of each city"
        );
    }

    #[test]
    fn the_exit_node_in_use() {
        let chosen = Chosen::At("100.80.0.2".parse().unwrap());
        let mut v = tailnet();
        v["Peer"]["nodekey:f"]["ExitNode"] = json!(true);
        let r = raw(v.clone());
        let mut used = ExitInUse {
            name: Some("se-sto-wg-002".into()),
            address: Some("100.80.0.2".into()),
            online: true,
            gone: false,
        };
        assert_eq!(r.exit_in_use(&chosen).as_ref(), Some(&used));
        assert_eq!(r.peers().1, 4, "the provider's node in use is listed");
        // still in the tailnet, but it offers to be one no more
        v["Peer"]["nodekey:f"]["ExitNodeOption"] = json!(false);
        used.gone = true;
        assert_eq!(raw(v).exit_in_use(&chosen), Some(used));
    }

    #[test]
    fn an_exit_node_that_left_the_tailnet() {
        // Tailscale's status says nothing of it at all
        let mut v = tailnet();
        let gone = |address: Option<&str>| {
            Some(ExitInUse {
                name: None,
                address: address.map(str::to_owned),
                online: false,
                gone: true,
            })
        };
        let left = Chosen::At("100.64.0.99".parse().unwrap());
        assert_eq!(raw(v.clone()).exit_in_use(&left), gone(Some("100.64.0.99")));
        assert_eq!(raw(v.clone()).exit_in_use(&Chosen::Auto), gone(None));
        assert_eq!(raw(v.clone()).exit_in_use(&Chosen::None), None);
        // before it's connected there's nothing to tell by
        v["BackendState"] = json!("Starting");
        assert_eq!(raw(v).exit_in_use(&left), None);
    }

    #[test]
    fn problems_with_the_known_one_named() {
        assert_eq!(
            raw(tailnet()).problems(),
            [
                Problem {
                    code: Some("routes_off"),
                    text: ROUTES_OFF.into()
                },
                Problem {
                    code: None,
                    text: "UDP is blocked".into()
                },
            ]
        );
    }

    #[test]
    fn before_its_signed_in() {
        let r = raw(json!({
            "BackendState": "NeedsLogin", "AuthURL": "https://login.tailscale.com/a/0123", "TailscaleIPs": null,
            "Self": { "ID": "", "HostName": "MilkFlint", "TailscaleIPs": null }, "Health": null, "Peer": null, "User": null
        }));
        assert_eq!(r.state(), State::NeedsLogin);
        assert!(!r.signed_in());
        assert_eq!(
            r.auth_url().as_deref(),
            Some("https://login.tailscale.com/a/0123")
        );
        assert_eq!((r.me(&[]), r.tailnet(), r.id()), (None, None, None));
        assert_eq!(r.peers(), (vec![], 0));
        assert_eq!(r.problems(), []);
        for (backend, state) in [
            ("NoState", State::Starting),
            ("NeedsMachineAuth", State::NeedsApproval),
            ("Stopped", State::Stopped),
            ("SomethingNew", State::Starting),
        ] {
            assert_eq!(raw(json!({ "BackendState": backend })).state(), state);
        }
    }

    #[test]
    fn only_a_web_page_is_a_page_to_open() {
        for url in ["javascript:alert(1)", "https://a b", "ftp://x"] {
            assert_eq!(raw(json!({ "AuthURL": url })).auth_url(), None, "{url}");
        }
    }

    #[test]
    fn pings() {
        let ping = |v: Value| serde_json::from_value::<RawPing>(v).unwrap().reply();
        let p = ping(
            json!({ "Err": "", "LatencySeconds": 0.012_345, "Endpoint": "198.51.100.4:41641" }),
        );
        assert_eq!((p.ok, p.ms, p.via), (true, Some(12.3), Some(Via::Direct)));
        let p = ping(
            json!({ "LatencySeconds": 0.1, "Endpoint": "", "DERPRegionID": 8, "DERPRegionCode": "lhr" }),
        );
        assert_eq!(
            (p.via, p.through.as_deref()),
            (Some(Via::Relay), Some("lhr"))
        );
        let p = ping(json!({ "Err": "no matching peer" }));
        assert_eq!(
            (p.ok, p.error, p.detail.as_deref()),
            (false, Some("refused"), Some("no matching peer"))
        );
    }

    #[test]
    fn a_connection_check() {
        let c: RawCheck = serde_json::from_value(json!({
            "UDP": true, "IPv4": true, "MappingVariesByDestIP": true, "UPnP": "",
            "PreferredDERP": 8, "RegionLatency": { "8": 9_876_543, "4": 21_000_000, "99": 30_000_000 },
            "GlobalV4": "203.0.113.5:41641", "GlobalV6": ""
        }))
        .unwrap();
        let relays: RawRelays = serde_json::from_value(json!({ "Regions": {
            "4": { "RegionID": 4, "RegionCode": "fra", "RegionName": "Frankfurt" },
            "8": { "RegionID": 8, "RegionCode": "lhr", "RegionName": "London" }
        } }))
        .unwrap();
        let r = c.reply(&relays);
        assert!(r.ok && r.udp);
        assert_eq!(r.hard_nat, Some(true));
        assert_eq!(r.ipv4.as_deref(), Some("203.0.113.5:41641"));
        assert_eq!(r.ipv6, None);
        let near: Vec<(&str, f64)> = r.relays.iter().map(|r| (r.name.as_str(), r.ms)).collect();
        assert_eq!(near, [("London", 9.9), ("Frankfurt", 21.0), ("99", 30.0)]);
    }

    proptest! {
        /// Nothing in a report but its types is counted on.
        #[test]
        fn any_texts_read(name in "\\PC{0,30}", dns in "\\PC{0,30}", v in "\\PC{0,20}") {
            let r = raw(json!({ "Version": v, "BackendState": v, "Self": { "TailscaleIPs": [name], "DNSName": dns },
                "Peer": { "k": { "HostName": name, "DNSName": dns, "Active": true, "PeerRelay": v } } }));
            let _ = (r.version(), r.me(&[]), r.peers(), r.exit_nodes(), r.exit_in_use(&Chosen::Auto), r.state());
        }
    }
}
