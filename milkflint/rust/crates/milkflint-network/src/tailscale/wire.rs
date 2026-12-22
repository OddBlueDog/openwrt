//! `milkflint.tailscale`'s calls: their arguments and replies.

use milkflint_core::SecretString;
use milkflint_ubus::{ArgType, Policy};
use serde::{Deserialize, Serialize};

/// `login`: `{ auth_key?, renew? }`.
pub const LOGIN: &Policy = &[("auth_key", ArgType::String), ("renew", ArgType::Bool)];

/// `ping`: `{ address }`.
pub const PING: &Policy = &[("address", ArgType::String)];

/// `login`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LoginArgs {
    /// A key made in the admin console, instead of a link to open.
    #[serde(default)]
    pub auth_key: Option<SecretString>,
    /// Sign in again although the router is signed in, or a new link in
    /// place of the one there is.
    #[serde(default)]
    pub renew: Option<bool>,
}

/// `ping`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PingArgs {
    /// A device's tailnet address.
    pub address: Option<String>,
}

/// Where the router stands with its tailnet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Turned off, or the router is an access point.
    Off,
    /// Turned on; Tailscale is starting or connecting.
    Starting,
    /// It has to be signed in (again).
    NeedsLogin,
    /// Signed in; an admin of the tailnet has to let it in.
    NeedsApproval,
    /// Signed in, and disconnected by `tailscale down`.
    Stopped,
    /// Connected.
    Running,
}

/// A range the router shares.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SharedRange {
    /// `192.168.1.0/24`.
    pub range: String,
    /// The tailnet lets devices use it.
    pub approved: bool,
}

/// This router in the tailnet.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Me {
    /// Its name (`home-router`).
    pub name: String,
    /// Its whole name (`home-router.tail1234.ts.net`), when names are on.
    pub dns_name: Option<String>,
    /// Its tailnet addresses, IPv4 first.
    pub addresses: Vec<String>,
    /// Whose it is.
    pub owner: Option<String>,
    /// Its tags.
    pub tags: Vec<String>,
    /// When it has to be signed in again (RFC 3339); none: never.
    pub key_expiry: Option<String>,
    /// That time has passed.
    pub expired: bool,
    /// The relay it's nearest to (`lhr`).
    pub relay: Option<String>,
    /// The ranges it's set to share.
    pub routes: Vec<SharedRange>,
    /// The tailnet lets devices use it as an exit node.
    pub exit_approved: bool,
}

/// The tailnet.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Tailnet {
    /// What it's called (`someone@example.com`).
    pub name: String,
    /// What its devices' names end in (`tail1234.ts.net`).
    pub suffix: Option<String>,
    /// Its devices are found by name (`MagicDNS`).
    pub names: bool,
}

/// How packets reach a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Via {
    /// Straight to it.
    Direct,
    /// Through another device of the tailnet.
    PeerRelay,
    /// Through one of the control server's relays.
    Relay,
}

/// Another device of the tailnet.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[allow(
    clippy::struct_excessive_bools,
    reason = "facts of a device, each on its own"
)]
pub struct Peer {
    /// Its stable id.
    pub id: String,
    /// Its name (`nas`).
    pub name: String,
    /// Its whole name (`nas.tail1234.ts.net`).
    pub dns_name: Option<String>,
    /// Its tailnet addresses, IPv4 first.
    pub addresses: Vec<String>,
    /// `linux`, `iOS` …
    pub os: String,
    /// Whose it is.
    pub owner: Option<String>,
    /// Its tags.
    pub tags: Vec<String>,
    /// It's connected to the tailnet.
    pub online: bool,
    /// Packets went to it in the last couple of minutes.
    pub active: bool,
    /// How they went; none while it isn't active.
    pub via: Option<Via>,
    /// Its address and port when direct, the relay's name when relayed.
    pub through: Option<String>,
    /// Bytes from it since Tailscale started.
    pub rx: u64,
    /// Bytes to it since Tailscale started.
    pub tx: u64,
    /// When it was last connected (RFC 3339), while it's away.
    pub last_seen: Option<String>,
    /// Its key has expired: it has to sign in again.
    pub expired: bool,
    /// It's another tailnet's, shared with this one.
    pub shared_in: bool,
    /// It can be used as an exit node.
    pub exit_option: bool,
    /// The networks reached through it.
    pub routes: Vec<String>,
}

/// The exit node in use.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ExitInUse {
    /// Its name; none when the tailnet doesn't have it.
    pub name: Option<String>,
    /// Its tailnet address.
    pub address: Option<String>,
    /// It's connected.
    pub online: bool,
    /// It has left the tailnet, or is no exit node any more: nothing gets
    /// out through it until another is chosen.
    pub gone: bool,
}

/// A problem Tailscale reports.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Problem {
    /// `routes_off`: devices share networks this router doesn't use. None
    /// for any other: the page shows its text.
    pub code: Option<&'static str>,
    /// In Tailscale's words.
    pub text: String,
}

/// Whether Tailscale has the settings as the page saved them.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Applied {
    /// It has them all.
    pub ok: bool,
    /// What it refused, in its words.
    pub error: Option<String>,
}

/// `status`'s reply.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Status {
    /// Tailscale is in this firmware.
    pub installed: bool,
    /// Where the router stands.
    pub state: State,
    /// Tailscale runs although the page never turned it on: it was set up
    /// by hand.
    pub by_hand: bool,
    /// Tailscale's version (`1.106.4`).
    pub version: Option<String>,
    /// A page to sign the router in on is waiting: `link` has its address,
    /// which only someone who may change settings is given.
    pub sign_in: bool,
    /// This router, once signed in.
    pub me: Option<Me>,
    /// Its tailnet, once signed in.
    pub tailnet: Option<Tailnet>,
    /// The exit node in use.
    pub exit_node: Option<ExitInUse>,
    /// The other devices, those online first.
    pub peers: Vec<Peer>,
    /// How many there are (the list is capped).
    pub peers_total: usize,
    /// What Tailscale says is wrong.
    pub problems: Vec<Problem>,
    /// Whether the settings are in place; none before the first time.
    pub applied: Option<Applied>,
}

/// `link`'s reply.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LinkReply {
    /// The page to open to sign the router in, while one is waiting.
    pub auth_url: Option<String>,
}

/// An exit node there is to choose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ExitNode {
    /// Its tailnet address.
    pub address: String,
    /// Its name.
    pub name: String,
    /// It's connected.
    pub online: bool,
    /// Where it is, for a VPN provider's.
    pub country: Option<String>,
    /// The city there.
    pub city: Option<String>,
}

/// `exit_nodes`' reply.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ExitNodes {
    /// The tailnet's own, then a VPN provider's by country and city.
    pub nodes: Vec<ExitNode>,
}

/// `login`'s reply.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LoginReply {
    /// It's under way: signed in, or waiting for `auth_url` to be opened.
    pub ok: bool,
    /// The page to open.
    pub auth_url: Option<String>,
    /// `off`, `server` (the control server's address can't be used),
    /// `not_running`, `timeout`, `other_server` (signed in to another one
    /// than the page has), or `crashed` or `refused` (`detail` says why).
    pub error: Option<&'static str>,
    /// In Tailscale's words.
    pub detail: Option<String>,
}

/// `logout`'s reply.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LogoutReply {
    /// The router has left the tailnet.
    pub ok: bool,
    /// In Tailscale's words.
    pub detail: Option<String>,
}

/// `ping`'s reply.
#[derive(Debug, PartialEq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PingReply {
    /// It answered.
    pub ok: bool,
    /// How long the last answer took, in milliseconds.
    pub ms: Option<f64>,
    /// How it came.
    pub via: Option<Via>,
    /// Its address and port when direct, the relay's name when relayed.
    pub through: Option<String>,
    /// `address`, `not_running`, `no_answer`, or `refused` (`detail`).
    pub error: Option<&'static str>,
    /// In Tailscale's words.
    pub detail: Option<String>,
}

/// A relay, and how far it is.
#[derive(Debug, PartialEq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RelayDistance {
    /// `lhr`.
    pub code: String,
    /// `London`.
    pub name: String,
    /// There and back, in milliseconds.
    pub ms: f64,
}

/// `check`'s reply: what the internet connection lets Tailscale do.
#[derive(Debug, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CheckReply {
    /// It could be checked.
    pub ok: bool,
    /// UDP gets out: without it, everything is relayed.
    pub udp: bool,
    /// The IPv4 address the internet sees, with its port.
    pub ipv4: Option<String>,
    /// The IPv6 one.
    pub ipv6: Option<String>,
    /// The provider gives each destination a port of its own, so some
    /// devices can only be reached through a relay; none: not known.
    pub hard_nat: Option<bool>,
    /// The nearest relays, nearest first.
    pub relays: Vec<RelayDistance>,
}
