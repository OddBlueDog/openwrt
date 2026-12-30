//! What the front's tests are made of: lists and the user's rules built
//! into a policy, a device, and the packets that pass between a device,
//! the front and the resolver. Shared by the simulation in `src/tests.rs`
//! and by `tests/no_alloc.rs`, which is a program of its own because it
//! needs an allocator of its own.

use core::time::Duration;
use std::borrow::ToOwned;
use std::vec::Vec;

use mfdns_build::{Builder, Dialect, Limits, ListSpec, Role, TopLevel};
use mfdns_index::{Domain, Exact, Index, Kind, ListSet, Record, Scope, SipKey};
use mfdns_policy::{
    AppDomain, Apps, BlockedWith, Client, Filtering, Mode, Policy, Profile, Profiles, Settings,
    Subnet, Switch,
};
use mfdns_stats::{Keep, Levels};
use mfdns_wire::Ttl;

use super::Peer;

pub(super) const A: u16 = 1;
pub(super) const ALL: Levels = Levels {
    hourly: Keep::On,
    names: Keep::On,
    recent: Keep::On,
};

pub(super) const SETTINGS: Settings<'static> = Settings {
    mode: Mode::Block,
    filtering: Filtering::On,
    blocked_with: BlockedWith::NullAddress,
    ttl: Ttl::from_secs(10),
    keep_browsers: Switch::On,
    private_relay_off: Switch::On,
    protected: &[],
};

/// The lists and the user's rules of a test, and the policy over them.
pub(super) struct World {
    pub(super) index: Vec<u8>,
    pub(super) own: Vec<u8>,
    pub(super) mode: Mode,
    /// How long an answer made here may be cached.
    pub(super) ttl: Ttl,
    /// The profiles and who is bound to each; none until a test adds some.
    pub(super) profiles: Vec<Profile>,
    pub(super) clients: Vec<Client>,
    pub(super) subnets: Vec<Subnet>,
    pub(super) apps: &'static [AppDomain<'static>],
}

impl World {
    /// Two lists: `ads` blocks `ads.example.com` and `tracker.net`,
    /// `malware` blocks `tracker.net` too. The user blocks `mine.example`
    /// and allows `ok.tracker.net`.
    pub(super) fn new() -> Self {
        Self::with("||ads.example.com^\n||tracker.net^\n", "||tracker.net^\n")
    }

    pub(super) fn with(ads: &str, malware: &str) -> Self {
        let dialect = Dialect {
            plain: mfdns_rules::Scope::Host,
            top_level: TopLevel::Refuse,
        };
        let specs = ["ads", "malware"]
            .map(|name| ListSpec {
                name: name.to_owned(),
                role: Role::Block,
                dialect,
            })
            .to_vec();
        let key = SipKey::new(0x0123_4567_89AB_CDEF, 0x0F1E_2D3C_4B5A_6978);
        let mut builder = Builder::new(key, specs, &[], Limits::DEFAULT).unwrap();
        for (number, text) in [ads, malware].into_iter().enumerate() {
            let mut reader = builder.read(number).unwrap();
            reader.feed(text.as_bytes());
            let _: mfdns_build::ListReport = reader.finish();
        }
        let own_rule = |name: &'static [u8], kind| Record {
            types: mfdns_index::Types::ALL,
            domain: Domain::new(name).unwrap(),
            kind,
            scope: Scope::Subtree,
            lists: ListSet::EMPTY,
        };
        let records = [
            own_rule(b"mine.example", Kind::Block),
            own_rule(b"ok.tracker.net", Kind::Allow),
        ];
        let mut own = std::vec![0_u8; Exact::encoded_len(&records)];
        assert_eq!(Exact::encode(&records, &mut own), Ok(own.len()));
        Self {
            index: builder.finish().unwrap().file,
            own,
            mode: Mode::Block,
            ttl: SETTINGS.ttl,
            profiles: Vec::new(),
            clients: Vec::new(),
            subnets: Vec::new(),
            apps: &[],
        }
    }

    pub(super) fn policy(&self) -> Policy<'_> {
        Policy {
            settings: Settings {
                mode: self.mode,
                ttl: self.ttl,
                ..SETTINGS
            },
            own: Exact::validate(&self.own, 0).unwrap(),
            index: Some(Index::validate(&self.index).unwrap()),
            profiles: Profiles {
                list: &self.profiles,
                clients: &self.clients,
                subnets: &self.subnets,
            },
            apps: Apps(self.apps),
        }
    }
}

pub(super) const fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// Device number `last` on the LAN, sending from port 40000 + `last`.
pub(super) fn peer(last: u8) -> Peer {
    let mut device = [0_u8; 16];
    device[10..].copy_from_slice(&[0xFF, 0xFF, 192, 168, 1, last]);
    let mut local = device;
    local[15] = 1;
    Peer {
        device,
        port: 40_000 + u16::from(last),
        local,
        interface: 7,
    }
}

pub(super) fn wire_name(name: &str) -> Vec<u8> {
    let mut wire = Vec::new();
    for label in name.split('.').filter(|label| !label.is_empty()) {
        wire.push(u8::try_from(label.len()).unwrap());
        wire.extend_from_slice(label.as_bytes());
    }
    wire.push(0);
    wire
}

/// A query for `name` under `id`, with recursion desired and an OPT record.
pub(super) fn query(id: u16, name: &str, kind: u16) -> Vec<u8> {
    let mut packet = [&id.to_be_bytes()[..], &[0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 1]].concat();
    packet.extend(wire_name(name));
    packet.extend([kind.to_be_bytes(), [0, 1]].concat());
    packet.extend([0, 0, 41, 0x04, 0xD0, 0, 0, 0, 0, 0, 0]);
    packet
}

/// The resolver's answer to a query for `name` under `id`: a CNAME for
/// each of `aliases`, then one address.
pub(super) fn answer(id: u16, name: &str, kind: u16, aliases: &[&str]) -> Vec<u8> {
    let answers = u8::try_from(aliases.len()).unwrap() + 1;
    let mut packet = [
        &id.to_be_bytes()[..],
        &[0x81, 0x80, 0, 1, 0, answers, 0, 0, 0, 0],
    ]
    .concat();
    packet.extend(wire_name(name));
    packet.extend([kind.to_be_bytes(), [0, 1]].concat());
    for alias in aliases {
        let target = wire_name(alias);
        packet.extend([
            0xC0,
            0x0C,
            0,
            5,
            0,
            1,
            0,
            0,
            0,
            60,
            0,
            u8::try_from(target.len()).unwrap(),
        ]);
        packet.extend(target);
    }
    packet.extend([0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 192, 0, 2, 7]);
    packet
}

/// The ID of a packet, and the rest of it.
pub(super) fn id_and_rest(packet: &[u8]) -> (u16, &[u8]) {
    (u16::from_be_bytes([packet[0], packet[1]]), &packet[2..])
}

/// A message with its length in front, as TCP carries it.
pub(super) fn framed(message: &[u8]) -> Vec<u8> {
    [
        &u16::try_from(message.len()).unwrap().to_be_bytes()[..],
        message,
    ]
    .concat()
}
