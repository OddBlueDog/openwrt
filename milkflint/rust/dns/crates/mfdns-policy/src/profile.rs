//! Which of the filter's rules a device gets.
//!
//! A [`Profile`] is what one set of devices is filtered by. [`Profiles`]
//! holds them with the two ways a device is bound to one: by an address of
//! its own, and by being in a subnet. A device bound both ways gets the two
//! put together. A table is borrowed, so picking a profile allocates
//! nothing.

use core::time::Duration;

use mfdns_index::ListSet;

use crate::Switch;

/// `YouTube`'s Restricted Mode, turned on at the resolver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restrict {
    /// As the device has it.
    Off,
    /// Restricted Mode's moderate setting.
    Moderate,
    /// Restricted Mode.
    Strict,
}

/// What one set of devices is filtered by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Profile {
    /// The router's side's name for whom this is, handed back with what
    /// was decided under it; 0 for everyone else.
    pub tag: u32,
    /// Off: the filtering below is nobody's choice, and a device whose
    /// subnet has a profile too is filtered by that one's.
    pub own_filtering: Switch,
    /// The index's lists that do not apply. Said this way round, a list
    /// the profile has not heard of applies.
    pub skip: ListSet,
    /// Off: nothing is blocked, by a list or by the user's own rules.
    pub blocking: Switch,
    /// Search engines are asked for their safe results.
    pub safe_search: Switch,
    /// `YouTube`'s Restricted Mode.
    pub youtube: Restrict,
    /// The apps kept from it now ([`crate::Apps`]).
    pub apps: u64,
    /// The apps it is let have for now, whatever its subnet is kept from.
    pub allowed: u64,
    /// The apps that will be kept from it at `soon_at`: their answers are
    /// not to be remembered past then.
    pub soon: u64,
    /// When, on the clock the front is handed.
    pub soon_at: Duration,
}

/// How long before an app is blocked its answers' lifetimes are cut to
/// what is left.
pub const APPROACH: Duration = Duration::from_secs(600);

/// The least an answer's lifetime is cut to: shorter only makes a device
/// ask again and again.
const SOONEST: u32 = 10;

impl Profile {
    /// The most seconds an answer for one of [`Profile::soon`]'s names may
    /// be remembered at `now`, if the block is near enough to say.
    pub fn lifetime(&self, now: Duration) -> Option<u32> {
        let left = self.soon_at.saturating_sub(now);
        (self.soon != 0 && left <= APPROACH).then(|| {
            u32::try_from(left.as_secs())
                .unwrap_or(u32::MAX)
                .max(SOONEST)
        })
    }

    /// This profile for a device in a subnet with one of its own: kept from
    /// the apps of both, less those it is let have, and filtered by its own
    /// choice where it has one.
    fn within(self, subnet: &Self) -> Self {
        let filtering = match self.own_filtering {
            Switch::On => self,
            Switch::Off => *subnet,
        };
        let apps = self.apps | (subnet.apps & !self.allowed);
        let own = self.soon & !apps;
        let subnets = subnet.soon & !self.allowed & !apps;
        Self {
            tag: self.tag,
            apps,
            allowed: self.allowed,
            soon: own | subnets,
            // the earlier of the two that are coming
            soon_at: match (own, subnets) {
                (_, 0) => self.soon_at,
                (0, _) => subnet.soon_at,
                _ => self.soon_at.min(subnet.soon_at),
            },
            ..filtering
        }
    }

    /// Every list and rule, and nothing rewritten: what a device gets
    /// while there are no profiles.
    pub const EVERYONE: Self = Self {
        tag: 0,
        own_filtering: Switch::On,
        skip: ListSet::EMPTY,
        blocking: Switch::On,
        safe_search: Switch::Off,
        youtube: Restrict::Off,
        apps: 0,
        allowed: 0,
        soon: 0,
        soon_at: Duration::ZERO,
    };
}

/// An address bound to a profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Client {
    /// The device's address, IPv4 mapped into IPv6.
    pub address: [u8; 16],
    /// The profile, by its place in the table.
    pub profile: u8,
}

/// A subnet bound to a profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Subnet {
    /// Its address, IPv4 mapped into IPv6.
    pub address: [u8; 16],
    /// How many bits of the address are the subnet's: an IPv4 subnet's
    /// prefix length and 96.
    pub bits: u8,
    /// The interface a lookup must arrive on, or 0 for any: link-local
    /// addresses are the same on every network.
    pub interface: u32,
    /// The profile, by its place in the table.
    pub profile: u8,
}

impl Subnet {
    /// True if `address`, seen on `interface`, is in this subnet.
    fn holds(&self, address: &[u8; 16], interface: u32) -> bool {
        let mask = u128::MAX
            .checked_shl(128_u32.saturating_sub(u32::from(self.bits)))
            .unwrap_or(0);
        let differing = u128::from_be_bytes(self.address) ^ u128::from_be_bytes(*address);
        differing & mask == 0 && (self.interface == 0 || self.interface == interface)
    }
}

/// The profiles and who is bound to each. With no profile at all, every
/// device gets [`Profile::EVERYONE`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Profiles<'a> {
    /// The profiles; the first is for every device bound to none.
    pub list: &'a [Profile],
    /// Addresses, sorted, each once.
    pub clients: &'a [Client],
    /// Subnets, the longest prefix first.
    pub subnets: &'a [Subnet],
}

impl Profiles<'_> {
    /// The profile of the device at `address` whose lookup arrived on
    /// `interface`: its own and its subnet's together, the one there is of
    /// them, else the first.
    pub fn of(&self, address: &[u8; 16], interface: u32) -> Profile {
        let Some(&first) = self.list.first() else {
            return Profile::EVERYONE;
        };
        let own = self
            .clients
            .binary_search_by(|client| client.address.cmp(address))
            .ok()
            .and_then(|at| self.clients.get(at))
            .and_then(|client| self.list.get(usize::from(client.profile)));
        let subnets = self
            .subnets
            .iter()
            .find(|subnet| subnet.holds(address, interface))
            .and_then(|subnet| self.list.get(usize::from(subnet.profile)));
        match (own, subnets) {
            (Some(own), Some(subnets)) => own.within(subnets),
            (Some(one), None) | (None, Some(one)) => *one,
            (None, None) => first,
        }
    }

    /// The profile called `tag`, or the first if none is.
    pub fn tagged(&self, tag: u32) -> Profile {
        self.list
            .iter()
            .find(|profile| profile.tag == tag)
            .or_else(|| self.list.first())
            .copied()
            .unwrap_or(Profile::EVERYONE)
    }
}
