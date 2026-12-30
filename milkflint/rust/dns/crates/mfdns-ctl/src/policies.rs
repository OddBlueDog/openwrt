//! Who is filtered how: the second file the router's side writes for the
//! front, beside its settings.
//!
//! A list is named here, not numbered: the front finds each name's place
//! in whichever index it is serving, so a new index needs no new file.

use alloc::vec::Vec;

use crate::codec::{In, Out};
use crate::{CtlError, Flag, KIND_POLICIES, finish, open, start};

/// The most profiles, the one for everyone else included.
pub const PROFILES_MAX: usize = 32;

/// The most lists the profiles can name between them: one bit each.
pub const PROFILE_LISTS_MAX: usize = 64;

/// The most addresses bound to profiles.
pub const CLIENTS_MAX: usize = 512;

/// The most subnets bound to profiles: each network has a few prefixes.
pub const SUBNETS_MAX: usize = 64;

/// The most app domains: more than every app of a full catalogue has.
pub const APP_DOMAINS_MAX: usize = 2048;

octet_enum! {
    /// `YouTube`'s Restricted Mode.
    Restrict {
        /// As the device has it.
        Off = 0,
        /// Moderate.
        Moderate = 1,
        /// Strict.
        Strict = 2,
    }
}

/// What one set of devices is filtered by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Profile {
    /// The router's side's name for whom this is, which the front hands
    /// back with what it decided under it; 0 for everyone else.
    pub tag: u32,
    /// Off: the filtering below is nobody's choice, and a device whose
    /// subnet has a profile too is filtered by that one's.
    pub own_filtering: Flag,
    /// The lists that do not apply: bit `n` is the `n`th of
    /// [`Policies::lists`]. A list named nowhere applies.
    pub skip: u64,
    /// Off: nothing is blocked.
    pub blocking: Flag,
    /// Ask search engines for safe results.
    pub safe_search: Flag,
    /// `YouTube`'s Restricted Mode.
    pub youtube: Restrict,
    /// The apps kept from it now: bits of [`Policies::apps`].
    pub apps: u64,
    /// The apps it is let have for now, whatever its subnet is kept from.
    pub allowed: u64,
    /// The apps that will be kept from it at `soon_at`.
    pub soon: u64,
    /// When, in seconds of the system's monotonic clock, which the writer
    /// and the front share.
    pub soon_at: u64,
}

/// One domain of the apps somebody is kept from. It covers the names under
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppDomain {
    /// The domain: lower case, no dot at the end.
    pub domain: Vec<u8>,
    /// The apps it belongs to, a bit each: an app's bit is its place in
    /// the router's catalogue.
    pub apps: u64,
}

/// An address bound to a profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Client {
    /// The device's address, IPv4 mapped into IPv6.
    pub address: [u8; 16],
    /// The profile's place in [`Policies::profiles`].
    pub profile: u8,
}

/// A subnet bound to a profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Subnet {
    /// Its address, IPv4 mapped into IPv6.
    pub address: [u8; 16],
    /// Its prefix length in that form: an IPv4 subnet's and 96.
    pub bits: u8,
    /// The interface a lookup must arrive on, or 0 for any.
    pub interface: u32,
    /// The profile's place in [`Policies::profiles`].
    pub profile: u8,
}

/// The profiles and who is bound to each. None at all: everyone is
/// filtered alike.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Policies {
    /// The names of the lists the profiles skip.
    pub lists: Vec<Vec<u8>>,
    /// The profiles; the first is for every device bound to none.
    pub profiles: Vec<Profile>,
    /// Devices bound by address.
    pub clients: Vec<Client>,
    /// Subnets bound.
    pub subnets: Vec<Subnet>,
    /// The domains of the apps the profiles name.
    pub apps: Vec<AppDomain>,
}

/// A list no longer than `most`, as [`In::list`] reads one.
fn bounded<T>(
    input: &mut In<'_>,
    most: usize,
    one: impl FnMut(&mut In<'_>) -> Result<T, CtlError>,
) -> Result<Vec<T>, CtlError> {
    let items = input.list(one)?;
    if items.len() > most {
        return Err(CtlError::Value);
    }
    Ok(items)
}

impl Policies {
    /// The policies as a whole frame, its length in front: the bytes of
    /// the policy file.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = start(KIND_POLICIES);
        list(&mut out, &self.lists, |out, name| out.bytes(name));
        list(&mut out, &self.profiles, |out, profile| {
            out.u32(profile.tag);
            out.u8(profile.own_filtering.code());
            out.u64(profile.skip);
            out.u8(profile.blocking.code());
            out.u8(profile.safe_search.code());
            out.u8(profile.youtube.code());
            out.u64(profile.apps);
            out.u64(profile.allowed);
            out.u64(profile.soon);
            out.u64(profile.soon_at);
        });
        list(&mut out, &self.clients, |out, client| {
            out.0.extend_from_slice(&client.address);
            out.u8(client.profile);
        });
        list(&mut out, &self.subnets, |out, subnet| {
            out.0.extend_from_slice(&subnet.address);
            out.u8(subnet.bits);
            out.u32(subnet.interface);
            out.u8(subnet.profile);
        });
        list(&mut out, &self.apps, |out, app| {
            out.bytes(&app.domain);
            out.u64(app.apps);
        });
        finish(out)
    }

    /// Reads the policies from what follows a frame's length.
    ///
    /// # Errors
    ///
    /// [`CtlError`] says why the bytes are not policies: more of anything
    /// than its cap, a prefix longer than an address, or a binding to a
    /// profile there is not, among the rest.
    pub fn decode(after_length: &[u8]) -> Result<Self, CtlError> {
        let (kind, mut input) = open(after_length)?;
        if kind != KIND_POLICIES {
            return Err(CtlError::Kind(kind));
        }
        let lists = bounded(&mut input, PROFILE_LISTS_MAX, |item| {
            Ok(item.bytes()?.to_vec())
        })?;
        let profiles = bounded(&mut input, PROFILES_MAX, |item| {
            Ok(Profile {
                tag: item.u32()?,
                own_filtering: Flag::from_code(item.u8()?)?,
                skip: item.u64()?,
                blocking: Flag::from_code(item.u8()?)?,
                safe_search: Flag::from_code(item.u8()?)?,
                youtube: Restrict::from_code(item.u8()?)?,
                apps: item.u64()?,
                allowed: item.u64()?,
                soon: item.u64()?,
                soon_at: item.u64()?,
            })
        })?;
        let known = |place: u8| {
            if usize::from(place) < profiles.len() {
                Ok(place)
            } else {
                Err(CtlError::Value)
            }
        };
        let clients = bounded(&mut input, CLIENTS_MAX, |item| {
            Ok(Client {
                address: item.take()?,
                profile: known(item.u8()?)?,
            })
        })?;
        let subnets = bounded(&mut input, SUBNETS_MAX, |item| {
            Ok(Subnet {
                address: item.take()?,
                bits: Some(item.u8()?)
                    .filter(|bits| *bits <= 128)
                    .ok_or(CtlError::Value)?,
                interface: item.u32()?,
                profile: known(item.u8()?)?,
            })
        })?;
        let apps = bounded(&mut input, APP_DOMAINS_MAX, |item| {
            Ok(AppDomain {
                domain: item.bytes()?.to_vec(),
                apps: item.u64()?,
            })
        })?;
        input.end()?;
        Ok(Self {
            lists,
            profiles,
            clients,
            subnets,
            apps,
        })
    }
}

/// Writes a count and that many items, cut to what a count holds.
fn list<T>(out: &mut Out, items: &[T], mut one: impl FnMut(&mut Out, &T)) {
    out.count(items.len());
    for item in items.iter().take(usize::from(u16::MAX)) {
        one(out, item);
    }
}
