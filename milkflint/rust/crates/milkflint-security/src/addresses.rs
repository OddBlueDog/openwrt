//! Which device has which address, as the neighbour table tells it: for the
//! DNS filter's groups, and for the devices Device control counts the time
//! of.

use std::net::IpAddr;

use indexmap::IndexMap;
use milkflint_sys::netlink::Neighbor;

/// The most addresses remembered: as many as the DNS filter's front takes.
pub const ADDRESSES_MAX: usize = mfdns_ctl::CLIENTS_MAX;

/// The addresses of the devices somebody asks about.
///
/// An address stays a device's until another device is seen with it: the
/// kernel forgets an idle neighbour that may well be back, and a device
/// with temporary IPv6 addresses goes on using the older ones.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Addresses {
    /// The one not seen for longest first: it makes way when full.
    by_address: IndexMap<IpAddr, [u8; 6]>,
}

impl Addresses {
    /// Takes in neighbour entries, for the devices `wanted`. True when an
    /// address changed hands, was added or is no longer a wanted device's.
    pub fn learn(&mut self, neighbours: &[Neighbor], wanted: impl Fn([u8; 6]) -> bool) -> bool {
        let mut changed = false;
        for neighbour in neighbours.iter().filter(|n| n.listed_by_ip_neigh()) {
            let Some(address) = neighbour.dst else {
                continue;
            };
            let Some(mac) = neighbour
                .lladdr
                .as_deref()
                .and_then(|m| <[u8; 6]>::try_from(m).ok())
            else {
                continue;
            };
            // taken out and put back: it is the last seen now
            let before = self.by_address.shift_remove(&address);
            if !wanted(mac) {
                changed |= before.is_some();
                continue;
            }
            changed |= before != Some(mac);
            let _ = self.by_address.insert(address, mac);
            if self.by_address.len() > ADDRESSES_MAX {
                let _ = self.by_address.shift_remove_index(0);
            }
        }
        changed
    }

    /// Forgets the devices no longer `wanted`.
    pub fn retain(&mut self, wanted: impl Fn([u8; 6]) -> bool) {
        self.by_address.retain(|_, mac| wanted(*mac));
    }

    /// Whose `address` is.
    pub fn owner(&self, address: &IpAddr) -> Option<[u8; 6]> {
        self.by_address.get(address).copied()
    }

    /// Every address, with whose it is.
    pub fn iter(&self) -> impl Iterator<Item = (IpAddr, [u8; 6])> {
        self.by_address
            .iter()
            .map(|(address, mac)| (*address, *mac))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use std::net::Ipv6Addr;

    use super::*;

    const KID: [u8; 6] = [2, 0, 0, 0, 0, 1];
    const GUEST: [u8; 6] = [2, 0, 0, 0, 0, 2];

    fn neighbour(address: impl Into<IpAddr>, mac: [u8; 6]) -> Neighbor {
        Neighbor {
            family: 2,
            ifindex: 3,
            state: 4,
            dst: Some(address.into()),
            lladdr: Some(mac.to_vec()),
            confirmed: None,
        }
    }

    fn at(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    fn kids(mac: [u8; 6]) -> bool {
        mac == KID
    }

    #[test]
    fn an_address_stays_a_devices_until_another_has_it() {
        let mut known = Addresses::default();
        let first = [
            neighbour(at("192.168.1.10"), KID),
            neighbour(at("2001:db8::1"), KID),
            neighbour(at("192.168.1.11"), GUEST),
        ];
        assert!(known.learn(&first, kids));
        assert!(!known.learn(&first, kids), "nothing new");
        // a new temporary address: the old one stays its
        assert!(known.learn(&[neighbour(at("2001:db8::2"), KID)], kids));
        assert_eq!(known.iter().count(), 3);
        assert_eq!(known.owner(&at("2001:db8::1")), Some(KID));
        assert_eq!(known.owner(&at("192.168.1.11")), None);
        // the address given to another device
        assert!(known.learn(&[neighbour(at("192.168.1.10"), GUEST)], kids));
        assert_eq!(known.owner(&at("192.168.1.10")), None);
        // an entry without a hardware address says nothing
        let gone = Neighbor {
            lladdr: None,
            ..neighbour(at("2001:db8::1"), KID)
        };
        assert!(!known.learn(&[gone], kids));
        assert_eq!(known.iter().count(), 2);
        // and a device nobody asks about any more is forgotten
        known.retain(|_| false);
        assert_eq!(known, Addresses::default());
    }

    #[test]
    fn the_address_not_seen_for_longest_makes_way_when_full() {
        let mut known = Addresses::default();
        let steady = at("192.168.1.10");
        let temporary = |n: usize| Ipv6Addr::from(u128::try_from(n).unwrap() + (0x2001_0db8 << 96));
        for n in 0..ADDRESSES_MAX {
            assert!(known.learn(&[neighbour(temporary(n), KID)], kids) || n > 0);
            // its IPv4 address is seen all the while
            let _ = known.learn(&[neighbour(steady, KID)], kids);
        }
        assert_eq!(known.iter().count(), ADDRESSES_MAX);
        assert_eq!(known.owner(&steady), Some(KID));
        assert_eq!(known.owner(&temporary(0).into()), None);
        assert_eq!(known.owner(&temporary(1).into()), Some(KID));
    }
}
