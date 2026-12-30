//! The reflector without its sockets: a message in on one network, the
//! messages to send on others out.

use std::collections::HashSet;
use std::hash::{BuildHasher as _, RandomState};
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use milkflint_sys::multicast::Interface;

use super::cross::{Ends, Hosts, cross};
use super::guard::{Rate, Recent, on_link};
use super::model::{Filter, Link, PORT};
use super::packet;

/// One network a pair has an end on.
#[derive(Debug, Default)]
struct Port {
    device: String,
    /// `None` while the device isn't there or has no address.
    interface: Option<Interface>,
    rate: Rate,
    recent: Recent,
    /// Messages refused by the rate limit, not yet reported.
    dropped: u64,
}

#[derive(Debug)]
struct Pair {
    ends: [usize; 2],
    filter: Filter,
    hosts: [Hosts; 2],
}

/// A message to send on the network at `port`.
#[derive(Debug, PartialEq, Eq)]
pub struct Outgoing {
    pub port: usize,
    pub packet: Vec<u8>,
}

#[derive(Debug)]
pub struct Reflector {
    ports: Vec<Port>,
    pairs: Vec<Pair>,
    /// Every address of the router's: nothing from one is passed on.
    own: HashSet<IpAddr>,
    /// Keyed afresh each start, so no device can forge a collision.
    hasher: RandomState,
}

impl Reflector {
    pub fn new(links: &[Link]) -> Self {
        let mut ports: Vec<Port> = Vec::new();
        let mut port = |device: &str| {
            ports
                .iter()
                .position(|p| p.device == device)
                .unwrap_or_else(|| {
                    ports.push(Port {
                        device: device.to_owned(),
                        ..Port::default()
                    });
                    ports.len().saturating_sub(1)
                })
        };
        let pairs = links
            .iter()
            .map(|l| Pair {
                ends: [port(&l.a), port(&l.b)],
                filter: l.filter.clone(),
                hosts: Default::default(),
            })
            .collect();
        Self {
            ports,
            pairs,
            own: HashSet::new(),
            hasher: RandomState::new(),
        }
    }

    /// The router's interfaces as they are now.
    pub fn see(&mut self, interfaces: &[Interface]) {
        self.own = interfaces
            .iter()
            .flat_map(|i| {
                let v4 = i.v4.iter().map(|(a, _)| IpAddr::V4(*a));
                v4.chain(i.v6.iter().map(|(a, _)| IpAddr::V6(*a)))
            })
            .collect();
        for port in &mut self.ports {
            port.interface = interfaces.iter().find(|i| i.name == port.device).cloned();
        }
    }

    /// Each network's interface now, in the order [`Outgoing::port`] counts.
    pub fn interfaces(&self) -> impl Iterator<Item = Option<&Interface>> {
        self.ports.iter().map(|p| p.interface.as_ref())
    }

    /// A message that arrived at `port`: what to send where.
    pub fn take(
        &mut self,
        port: usize,
        source: SocketAddr,
        message: &[u8],
        now: Duration,
    ) -> Vec<Outgoing> {
        // a device says the same over IPv4 and IPv6, and each crosses on its
        // own: only one that came the same way is an echo
        let v6 = source.is_ipv6();
        let hash = self.hasher.hash_one((v6, message));
        let Some(from) = self.ports.get_mut(port) else {
            return Vec::new();
        };
        let ours = self.own.contains(&source.ip());
        let here = from
            .interface
            .as_ref()
            .is_some_and(|i| on_link(source.ip(), i));
        // from another port than 5353: a one-off question whose answer would
        // have to come back through here, or not multicast DNS at all
        if source.port() != PORT || ours || !here || from.recent.has(hash, now) {
            return Vec::new();
        }
        if !from.rate.take(now) {
            from.dropped = from.dropped.saturating_add(1);
            return Vec::new();
        }
        from.recent.note(hash, now);
        let Some(read) = packet::parse(message) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for pair in &mut self.pairs {
            let [a, b] = pair.ends;
            let [hosts_a, hosts_b] = &mut pair.hosts;
            let (to, mut ends) = if port == a {
                (
                    b,
                    Ends {
                        here: hosts_a,
                        there: hosts_b,
                    },
                )
            } else if port == b {
                (
                    a,
                    Ends {
                        here: hosts_b,
                        there: hosts_a,
                    },
                )
            } else {
                continue;
            };
            let crossed =
                cross(&read, &pair.filter, &mut ends, now).and_then(|p| packet::write(&p));
            let (Some(crossed), Some(target)) = (crossed, self.ports.get_mut(to)) else {
                continue;
            };
            // so it isn't taken for a new one if it comes back
            target
                .recent
                .note(self.hasher.hash_one((v6, crossed.as_slice())), now);
            out.push(Outgoing {
                port: to,
                packet: crossed,
            });
        }
        out
    }

    /// The messages the rate limit refused since last asked, by device.
    pub fn dropped(&mut self) -> Vec<(String, u64)> {
        self.ports
            .iter_mut()
            .filter(|p| p.dropped > 0)
            .map(|p| (p.device.clone(), std::mem::take(&mut p.dropped)))
            .collect()
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "tests"
)]
mod tests;
