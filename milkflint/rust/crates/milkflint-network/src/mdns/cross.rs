//! What of a message crosses from one end of a pair to the other.

use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use super::model::Filter;
use super::packet::{Name, Packet, RESPONSE, Record, kind};

/// How long a host named by a service stays known: as long as the service's
/// own listing does (RFC 6762, 10).
const KNOWN_FOR: Duration = Duration::from_mins(75);
/// The most hosts remembered for one end of a pair.
const MOST_HOSTS: usize = 256;

/// The hosts one end's allowed services run on. A device asks for their
/// addresses by the host's name alone, long after it heard of the service.
#[derive(Debug, Default)]
pub struct Hosts(HashMap<Vec<u8>, Duration>);

fn key(name: &Name) -> Vec<u8> {
    name.as_wire().to_ascii_lowercase()
}

impl Hosts {
    fn learn(&mut self, name: &Name, now: Duration) {
        if self.0.len() >= MOST_HOSTS {
            self.0.retain(|_, until| *until > now);
        }
        let name = key(name);
        if self.0.len() < MOST_HOSTS || self.0.contains_key(&name) {
            let _ = self.0.insert(name, now.saturating_add(KNOWN_FOR));
        }
    }

    fn knows(&self, name: &Name, now: Duration) -> bool {
        self.0.get(&key(name)).is_some_and(|until| *until > now)
    }
}

/// The service type a name is of: `_ipp._tcp` for `_ipp._tcp.local`, an
/// instance of it, or a subtype.
fn service_of(name: &Name) -> Option<String> {
    let labels: Vec<&[u8]> = name.labels().collect();
    let [.., service, protocol, local] = labels.as_slice() else {
        return None;
    };
    if !local.eq_ignore_ascii_case(b"local") {
        return None;
    }
    let text = [*service, b".", *protocol].concat().to_ascii_lowercase();
    String::from_utf8(text).ok()
}

/// The name under which the service types on a network are listed.
fn lists_services(name: &Name) -> bool {
    let labels = [b"_services".as_slice(), b"_dns-sd", b"_udp", b"local"];
    name.labels().count() == labels.len()
        && name
            .labels()
            .zip(labels)
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
}

/// An address that means nothing on another subnet.
fn link_local(record: &Record<'_>) -> bool {
    match record.kind {
        kind::A => {
            <[u8; 4]>::try_from(record.data.head).is_ok_and(|a| Ipv4Addr::from(a).is_link_local())
        }
        kind::AAAA => <[u8; 16]>::try_from(record.data.head)
            .is_ok_and(|a| Ipv6Addr::from(a).is_unicast_link_local()),
        _ => false,
    }
}

/// The two ends' hosts, as seen from the one a message came from.
#[derive(Debug)]
pub struct Ends<'a> {
    pub here: &'a mut Hosts,
    pub there: &'a Hosts,
}

/// What of `packet` goes across, or `None` for nothing.
///
/// Link-local addresses never do. With a list of services, only what names
/// one of them does: its listing (PTR), its instances' SRV and TXT records,
/// and the addresses of the hosts those run on.
pub fn cross<'a>(
    packet: &Packet<'a>,
    filter: &Filter,
    ends: &mut Ends<'_>,
    now: Duration,
) -> Option<Packet<'a>> {
    let response = packet.flags & RESPONSE != 0;
    let mut out = packet.clone();
    out.records.retain(|r| !link_local(r));
    if let Filter::Only(services) = filter {
        let allowed = |name: &Name| service_of(name).is_some_and(|s| services.contains(&s));
        // hosts named in this very message, and remembered when it's their
        // owner saying so
        let mut named = Hosts::default();
        for r in &packet.records {
            if r.kind == kind::SRV
                && allowed(&r.name)
                && let Some(target) = &r.data.name
            {
                named.learn(target, now);
                if response {
                    ends.here.learn(target, now);
                }
            }
        }
        out.records.retain(|r| match r.kind {
            kind::PTR if lists_services(&r.name) => r.data.name.as_ref().is_some_and(allowed),
            kind::PTR | kind::SRV | kind::TXT => allowed(&r.name),
            kind::A | kind::AAAA => {
                named.knows(&r.name, now)
                    || ends.here.knows(&r.name, now)
                    // an address the asker already has, of a host over there
                    || (!response && ends.there.knows(&r.name, now))
            }
            _ => false,
        });
        out.questions.retain(|q| {
            allowed(&q.name)
                || lists_services(&q.name)
                || (matches!(q.kind, kind::A | kind::AAAA | kind::ANY)
                    && ends.there.knows(&q.name, now))
        });
    }
    // a question whose answer is to come back by unicast would be answered
    // to the router alone: asked for by multicast instead
    for q in &mut out.questions {
        q.class &= 0x7fff;
    }
    let asked_nothing_allowed = !packet.questions.is_empty() && out.questions.is_empty();
    let empty = out.questions.is_empty() && out.records.is_empty();
    (!asked_nothing_allowed && !empty).then_some(out)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "tests"
)]
mod tests;
