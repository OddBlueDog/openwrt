//! Who is filtered how, as the policy file says it, turned into the
//! tables the policy picks from.
//!
//! The file names lists; the policy knows them by their place in the index
//! it is serving. So the profiles are made again for each index, and the
//! tables of who is bound to which, and of the apps' domains, once a file.

use core::time::Duration;
use std::path::Path;

use mfdns_ctl::{MAX_FRAME, PREFIX_LEN, Policies, Restrict as Wire};
use mfdns_index::{Index, ListId, ListSet};
use mfdns_policy::{AppDomain, Client, Profile, Restrict, Subnet};

use super::{Unusable, switch};
use crate::run::Failure;

/// The policy file, checked and sorted for the policy's searches.
#[derive(Debug, Default)]
pub(crate) struct Bound {
    policies: Policies,
    clients: Vec<Client>,
    subnets: Vec<Subnet>,
}

impl Bound {
    /// Reads the policy file at `path`. No file is no profiles.
    pub(crate) fn read(path: &Path) -> Result<Self, Failure> {
        let limit = u64::try_from(PREFIX_LEN.saturating_add(MAX_FRAME)).unwrap_or(u64::MAX);
        let bytes = match mfdns_sys::file::read(path, limit) {
            Ok(bytes) => bytes,
            Err(mfdns_sys::Error::File { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                return Ok(Self::default());
            }
            Err(error) => return Err(Failure::System(error)),
        };
        Self::from_file(&bytes).map_err(Failure::Front)
    }

    /// Checks the bytes of a policy file.
    pub(crate) fn from_file(bytes: &[u8]) -> Result<Self, Unusable> {
        let policies = mfdns_ctl::body(bytes)
            .and_then(Policies::decode)
            .map_err(Unusable::Policies)?;
        let mut clients: Vec<Client> = policies
            .clients
            .iter()
            .map(|client| Client {
                address: client.address,
                profile: client.profile,
            })
            .collect();
        // an address bound twice goes by its first binding
        clients.sort_by_key(|client| client.address);
        clients.dedup_by_key(|client| client.address);
        let mut subnets: Vec<Subnet> = policies
            .subnets
            .iter()
            .map(|subnet| Subnet {
                address: subnet.address,
                bits: subnet.bits,
                interface: subnet.interface,
                profile: subnet.profile,
            })
            .collect();
        // the longest prefix first: the first that holds an address is it
        subnets.sort_by_key(|subnet| core::cmp::Reverse(subnet.bits));
        let mut policies = policies;
        // for the policy's search: a domain given twice is both's
        policies.apps.sort_by(|a, b| a.domain.cmp(&b.domain));
        policies.apps.dedup_by(|later, kept| {
            let same = later.domain == kept.domain;
            if same {
                kept.apps |= later.apps;
            }
            same
        });
        Ok(Self {
            policies,
            clients,
            subnets,
        })
    }

    /// The devices bound by address, sorted.
    pub(crate) fn clients(&self) -> &[Client] {
        &self.clients
    }

    /// The subnets bound, the longest prefix first.
    pub(crate) fn subnets(&self) -> &[Subnet] {
        &self.subnets
    }

    /// The apps' domains, sorted.
    pub(crate) fn apps(&self) -> Vec<AppDomain<'_>> {
        self.policies
            .apps
            .iter()
            .map(|app| AppDomain {
                domain: &app.domain,
                apps: app.apps,
            })
            .collect()
    }

    /// The profiles under `index`: the lists each skips, by their places
    /// there. `on_clock` says when a time of the system's monotonic clock
    /// is for the front.
    pub(crate) fn profiles(
        &self,
        index: Option<Index<'_>>,
        on_clock: impl Fn(u64) -> Duration,
    ) -> Vec<Profile> {
        // each of the file's lists, where this index has it
        let places: Vec<ListSet> = self
            .policies
            .lists
            .iter()
            .map(|named| place(index, named))
            .collect();
        self.policies
            .profiles
            .iter()
            .map(|profile| Profile {
                tag: profile.tag,
                own_filtering: switch(profile.own_filtering),
                skip: places
                    .iter()
                    .zip(0_u8..)
                    .filter(|(_, bit)| {
                        profile.skip.checked_shr(u32::from(*bit)).unwrap_or(0) & 1 == 1
                    })
                    .fold(ListSet::EMPTY, |skip, (list, _)| skip.union(*list)),
                blocking: switch(profile.blocking),
                safe_search: switch(profile.safe_search),
                youtube: match profile.youtube {
                    Wire::Off => Restrict::Off,
                    Wire::Moderate => Restrict::Moderate,
                    Wire::Strict => Restrict::Strict,
                },
                apps: profile.apps,
                allowed: profile.allowed,
                soon: profile.soon,
                soon_at: on_clock(profile.soon_at),
            })
            .collect()
    }
}

/// The set of the list `index` calls `named`; empty if it has none.
fn place(index: Option<Index<'_>>, named: &[u8]) -> ListSet {
    let Some(index) = index else {
        return ListSet::EMPTY;
    };
    (0..index.header().lists)
        .filter_map(ListId::new)
        .find(|list| {
            index
                .list_name(*list)
                .is_some_and(|name| name.as_bytes() == named)
        })
        .map_or(ListSet::EMPTY, ListSet::only)
}

#[cfg(test)]
mod tests {
    use mfdns_build::{Builder, Dialect, Limits, ListSpec, Role, TopLevel};
    use mfdns_ctl::{self as ctl, Flag};
    use mfdns_index::SipKey;
    use mfdns_policy::Switch;

    use super::*;

    fn address(last: u8) -> [u8; 16] {
        let mut address = [0; 16];
        address[15] = last;
        address
    }

    fn profile(tag: u32, skip: u64) -> ctl::Profile {
        ctl::Profile {
            tag,
            own_filtering: Flag::On,
            skip,
            blocking: Flag::On,
            safe_search: Flag::Off,
            youtube: Wire::Off,
            apps: 0,
            allowed: 0,
            soon: 0,
            soon_at: 0,
        }
    }

    fn on_clock(seconds: u64) -> Duration {
        Duration::from_secs(seconds.saturating_sub(100))
    }

    fn index() -> Vec<u8> {
        let specs = ["ads", "security"]
            .map(|name| ListSpec {
                name: name.to_owned(),
                role: Role::Block,
                dialect: Dialect {
                    plain: mfdns_rules::Scope::Host,
                    top_level: TopLevel::Refuse,
                },
            })
            .to_vec();
        let mut builder = Builder::new(SipKey::new(1, 2), specs, &[], Limits::DEFAULT).unwrap();
        for number in 0..2 {
            let mut reader = builder.read(number).unwrap();
            reader.feed(format!("||list{number}.example^\n").as_bytes());
            let _: mfdns_build::ListReport = reader.finish();
        }
        builder.finish().unwrap().file
    }

    #[test]
    fn the_skipped_lists_follow_the_index() {
        let bytes = index();
        let index = Index::validate(&bytes).unwrap();
        let file = Policies {
            lists: vec![b"gone".to_vec(), b"security".to_vec(), b"ads".to_vec()],
            profiles: vec![
                profile(0, 0),
                profile(1, 0b100),
                profile(2, 0b011),
                ctl::Profile {
                    blocking: Flag::Off,
                    safe_search: Flag::On,
                    youtube: Wire::Strict,
                    ..profile(3, 0b111)
                },
            ],
            ..Policies::default()
        };
        let bound = Bound::from_file(&file.encode()).unwrap();
        let skips: Vec<u64> = bound
            .profiles(Some(index), on_clock)
            .iter()
            .map(|profile| profile.skip.bits())
            .collect();
        assert_eq!(skips, [0, 0b01, 0b10, 0b11]);
        let last = bound.profiles(Some(index), on_clock)[3];
        assert_eq!(
            (last.tag, last.blocking, last.safe_search, last.youtube),
            (3, Switch::Off, Switch::On, Restrict::Strict)
        );
        // no index: nothing to skip yet
        assert!(
            bound
                .profiles(None, on_clock)
                .iter()
                .all(|p| p.skip.is_empty())
        );
    }

    #[test]
    fn bindings_are_sorted_for_the_searches() {
        let client = |last, profile| ctl::Client {
            address: address(last),
            profile,
        };
        let subnet = |bits, profile| ctl::Subnet {
            address: address(0),
            bits,
            interface: 0,
            profile,
        };
        let file = Policies {
            profiles: vec![profile(0, 0), profile(1, 0), profile(2, 0)],
            clients: vec![client(9, 1), client(3, 2), client(9, 2)],
            subnets: vec![subnet(64, 1), subnet(120, 2), subnet(96, 1)],
            ..Policies::default()
        };
        let bound = Bound::from_file(&file.encode()).unwrap();
        assert_eq!(
            bound
                .clients()
                .iter()
                .map(|c| (c.address[15], c.profile))
                .collect::<Vec<_>>(),
            [(3, 2), (9, 1)]
        );
        assert_eq!(
            bound.subnets().iter().map(|s| s.bits).collect::<Vec<_>>(),
            [120, 96, 64]
        );
    }

    #[test]
    fn apps_are_sorted_shared_and_timed() {
        let app = |domain: &[u8], apps| ctl::AppDomain {
            domain: domain.to_vec(),
            apps,
        };
        let file = Policies {
            profiles: vec![ctl::Profile {
                apps: 0b01,
                soon: 0b10,
                soon_at: 700,
                ..profile(0, 0)
            }],
            apps: vec![
                app(b"video.example", 0b01),
                app(b"cdn.example", 0b01),
                app(b"video.example", 0b10),
            ],
            ..Policies::default()
        };
        let bound = Bound::from_file(&file.encode()).unwrap();
        let apps: Vec<(&[u8], u64)> = bound.apps().iter().map(|a| (a.domain, a.apps)).collect();
        assert_eq!(
            apps,
            [(&b"cdn.example"[..], 0b01), (&b"video.example"[..], 0b11)]
        );
        let kept = bound.profiles(None, on_clock)[0];
        assert_eq!(
            (kept.apps, kept.soon, kept.soon_at),
            (0b01, 0b10, Duration::from_secs(600))
        );
    }

    #[test]
    fn no_file_is_no_profiles_and_a_bad_one_is_refused() {
        let missing = std::env::temp_dir().join("milkflint-dns-no-such-policies");
        let none = Bound::read(&missing).unwrap();
        assert!(none.profiles(None, on_clock).is_empty() && none.clients().is_empty());
        assert!(matches!(
            Bound::from_file(b"not policies"),
            Err(Unusable::Policies(_))
        ));
        assert!(matches!(
            Bound::read(&std::env::temp_dir()),
            Err(Failure::System(_))
        ));
    }
}
