//! The front of MilkFlint's DNS filter as a state machine.
//!
//! The front is what devices' lookups are redirected to. It reads each
//! query, answers a blocked name at once, and passes anything else to the
//! resolver behind it under an ID of its own; when the answer comes back
//! it checks the CNAME targets, puts the device's ID back and sends it
//! on. What the rules are for a device is its profile's, found by its
//! address. For safe results it asks the resolver for a service's other
//! name and answers the device as for its own. It keeps no cache, so no
//! profile is given another's answer. An answer for an app that is about
//! to be blocked for the device is given a lifetime no longer than what is
//! left. A lookup from the router itself (a loopback
//! address) is answered and filtered the same, and left out of the
//! statistics.
//!
//! Here it has no socket and no clock. A [`Front`] is handed each event
//! with the time it happened ([`Input`]) and says what to send through an
//! [`Effects`]. That makes every path of it testable with a scripted
//! clock and network: loss, reordering, duplicates, timeouts, a flood.
//!
//! What it holds is allocated when it starts and never grows: 1024 slots
//! for lookups waiting for the resolver (64 a device), 32 TCP connections
//! (4 a device) and the statistics. A lookup allocates nothing. Over a
//! cap, a packet is dropped and counted; one device cannot take every
//! slot.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod control;
mod tcp;
#[cfg(test)]
mod tests;
mod waiting;

use alloc::borrow::Cow;
use core::time::Duration;

pub use mfdns_ctl::Dropped;
use mfdns_policy::{
    Action, Cause, Decision, Filtering, KEY_TEXT_MAX, Policy, Profile, Rewrite, Screen, Settings,
    Special, Verdict, key_text, refusal_for,
};
use mfdns_stats::{Levels, Lookup as Recorded, Outcome, Stats};
use mfdns_wire::{
    Asked, Name, Query, REPLY_MAX, Response, Ttl, cap_ttls, id_of, refusal, set_id,
    write_renamed_query, write_restored_answer,
};
use tcp::Connections;
pub use tcp::{
    TCP_ANSWER_MAX, TCP_CONNECTIONS, TCP_FIRST_QUERY, TCP_IDLE, TCP_PER_DEVICE, TCP_QUERY_MAX,
};
pub use waiting::IN_FLIGHT;
use waiting::{Lookup, Waiting};

/// How many lookups of one device may wait for the resolver at once.
pub const IN_FLIGHT_PER_DEVICE: usize = 64;

/// How long a lookup waits for the resolver's answer before its slot is
/// given up. A device asks again long before that.
pub const ANSWER_WAIT: Duration = Duration::from_secs(5);

/// Who sent a datagram, and what it takes to answer them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Peer {
    /// The device's address, IPv4 mapped into IPv6: what the caps and the
    /// statistics know it by.
    pub device: [u8; 16],
    /// The port it sent from.
    pub port: u16,
    /// The address the query arrived on, which the answer must leave
    /// from for the redirect's way back to hold.
    pub local: [u8; 16],
    /// The interface it arrived on.
    pub interface: u32,
}

/// Something that happened, for the front to act on.
#[derive(Debug)]
pub enum Input<'a> {
    /// A datagram from a device arrived on listener `listener`. The front
    /// may write the packet over (its ID) before passing it on.
    Query {
        /// Which of the front's ports it came in on.
        listener: u8,
        /// Who sent it.
        from: Peer,
        /// The datagram.
        packet: &'a mut [u8],
    },
    /// A datagram from the resolver behind listener `listener` arrived.
    Answer {
        /// The listener whose resolver sent it.
        listener: u8,
        /// The datagram.
        packet: &'a mut [u8],
    },
    /// A device opened TCP connection `connection`.
    TcpOpened {
        /// The connection's number: under [`TCP_CONNECTIONS`], and not in
        /// use.
        connection: u8,
        /// The device's address, IPv4 mapped into IPv6.
        device: [u8; 16],
        /// The interface a link-local device is on, 0 for any other.
        interface: u32,
    },
    /// Bytes arrived from the device on a TCP connection.
    TcpFromDevice {
        /// The connection.
        connection: u8,
        /// What arrived, in whatever pieces the network cut it.
        bytes: &'a [u8],
    },
    /// Bytes arrived from the resolver on a TCP connection's other side.
    TcpFromResolver {
        /// The connection.
        connection: u8,
        /// What arrived.
        bytes: &'a [u8],
    },
    /// A TCP connection ended, from either side.
    TcpClosed {
        /// The connection.
        connection: u8,
    },
    /// Time passed: the deadline [`Front::next_deadline`] gave has come.
    Tick,
}

/// Whether the system took what was to be sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// It did: a datagram sent, or bytes written whole.
    Taken,
    /// It did not. A datagram is counted as unsent; a TCP connection that
    /// does not take what is written to it is not reading, and is cut.
    Refused,
}

/// What the front asks to have done. The shell around it does these on
/// real sockets; a test records them.
pub trait Effects {
    /// Send `packet` to the device `peer` from listener `listener`, out of
    /// the address its query arrived on.
    fn to_device(&mut self, listener: u8, peer: &Peer, packet: &[u8]) -> Delivery;
    /// Send `packet` to the resolver behind listener `listener`.
    fn to_resolver(&mut self, listener: u8, packet: &[u8]) -> Delivery;
    /// Write `bytes` to the device on a TCP connection, whole.
    fn tcp_to_device(&mut self, connection: u8, bytes: &[u8]) -> Delivery;
    /// Write `bytes` to the resolver on a TCP connection's other side,
    /// whole.
    fn tcp_to_resolver(&mut self, connection: u8, bytes: &[u8]) -> Delivery;
    /// Close a TCP connection, both sides.
    fn tcp_close(&mut self, connection: u8);
}

/// A lookup that is over, to be counted.
struct Finished<'a> {
    device: [u8; 16],
    name: &'a Name,
    kind: u16,
    /// The statistics' word for it and the lists behind it; `None` for one
    /// that is not counted.
    outcome: Option<(Outcome, u64)>,
    took: Duration,
    /// Whom it was decided for.
    profile: u32,
}

/// The front: everything it knows between one event and the next.
pub struct Front {
    stats: Stats,
    waiting: Waiting,
    connections: Connections,
    /// Until when everything is passed on, if a pause is running.
    paused_until: Option<Duration>,
    dropped: Dropped,
    /// The index set aside at the start, which the status names.
    quarantined: Option<u64>,
}

impl core::fmt::Debug for Front {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Front")
            .field("stats", &self.stats)
            .field("in_flight", &self.waiting.len())
            .field("dropped", &self.dropped)
            .finish_non_exhaustive()
    }
}

/// The statistics' word for a verdict, and the lists behind it. `None`
/// for the monitor's own two names, which are kept out of them.
fn outcome_of(verdict: Verdict) -> Option<(Outcome, u64)> {
    let lists = |cause| match cause {
        Cause::Lists(lists) => lists.bits(),
        Cause::OwnRule | Cause::Apps(_) => 0,
    };
    match verdict {
        Verdict::Special(Special::Health | Special::Test) => None,
        Verdict::Special(_) => Some((Outcome::Special, 0)),
        Verdict::Blocked(found) => Some(match found.cause {
            // the bits are the apps'
            Cause::Apps(apps) => (Outcome::App, apps),
            cause => (Outcome::Blocked, lists(cause)),
        }),
        Verdict::Observed(found) => Some((Outcome::Observed, lists(found.cause))),
        Verdict::Allowed(found) => Some((Outcome::Allowed, lists(found.cause))),
        Verdict::Unlisted => Some((Outcome::Forwarded, 0)),
        Verdict::Rewritten(_) => Some((Outcome::Rewritten, 0)),
        Verdict::Paused => Some((Outcome::Paused, 0)),
    }
}

/// True if `device` is the router itself: a loopback address, IPv4's
/// 127.0.0.0/8 as the front holds it (mapped into IPv6) or IPv6's `::1`.
const fn from_the_router(device: &[u8; 16]) -> bool {
    matches!(
        device,
        [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 127, ..]
            | [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]
    )
}

/// True if `echoed` is the question `asked`: the same name, letters
/// compared without regard to case, and the same type and class.
fn same_question(echoed: &[u8], asked: &[u8]) -> bool {
    let (Some((echoed_name, echoed_rest)), Some((asked_name, asked_rest))) = (
        echoed.split_last_chunk::<4>(),
        asked.split_last_chunk::<4>(),
    ) else {
        return false;
    };
    echoed_rest == asked_rest && echoed_name.eq_ignore_ascii_case(asked_name)
}

/// True if `response` answers the question `asked`, or, where another name
/// was asked for in its place, that name with its type and class.
fn answers(response: &Response<'_>, asked: &[u8], rewrite: Option<Rewrite>) -> bool {
    let echoed = response.question();
    let Some(rewrite) = rewrite else {
        return same_question(echoed, asked);
    };
    let (Some((name, rest)), Some((_, asked_rest))) = (
        echoed.split_last_chunk::<4>(),
        asked.split_last_chunk::<4>(),
    ) else {
        return false;
    };
    rest == asked_rest && name.eq_ignore_ascii_case(rewrite.target())
}

/// Writes the device's answer out of the resolver's for the name asked in
/// place of its own.
fn restored(
    asked: &Asked<'_>,
    rewrite: Rewrite,
    response: &Response<'_>,
    policy: &Policy<'_>,
    lifetime: Option<u32>,
    buffer: &mut [u8; REPLY_MAX],
) -> Option<usize> {
    let ttl = policy.settings.ttl;
    let ttl = lifetime.map_or(ttl, |most| Ttl::from_secs(ttl.as_secs().min(most)));
    write_restored_answer(asked, rewrite.target(), response, ttl, buffer).ok()
}

/// The most seconds `response` may be remembered at `now`, if it is an
/// app's that is about to be blocked for `profile`. `instead_of` is the
/// name the device asked, where `response` is for another in its place:
/// the block will be decided on that one alone.
fn lifetime(
    policy: &Policy<'_>,
    profile: &Profile,
    response: &Response<'_>,
    instead_of: Option<&Name>,
    now: Duration,
) -> Option<u32> {
    profile.lifetime(now).filter(|_| {
        instead_of.map_or_else(
            || policy.any_of_apps(response, profile.soon),
            |name| policy.is_of_apps(name, profile.soon),
        )
    })
}

/// The name a kept question asks about: its own bytes, then a type and a
/// class.
fn name_of(question: &[u8]) -> Name {
    Name::read(question, 0).map_or(Name::ROOT, |(name, _)| name)
}

impl Front {
    /// A front that keeps the statistics `levels` says, with everything it
    /// will ever hold allocated now. `seed` keys the statistics' tables
    /// and should come from the system's random source.
    pub fn new(levels: Levels, seed: u64) -> Self {
        Self {
            stats: Stats::new(levels, seed),
            waiting: Waiting::new(),
            connections: Connections::new(),
            paused_until: None,
            dropped: Dropped::default(),
            quarantined: None,
        }
    }

    /// The statistics.
    pub const fn stats(&self) -> &Stats {
        &self.stats
    }

    /// Changes which statistics are kept.
    pub fn set_levels(&mut self, levels: Levels) {
        self.stats.set_levels(levels);
    }

    /// What was dropped so far.
    pub const fn dropped(&self) -> Dropped {
        self.dropped
    }

    /// Notes the checksum of an index set aside because the front stopped
    /// while loading it: the status names it, and a load of it is the
    /// caller's to refuse.
    pub const fn set_quarantined(&mut self, checksum: Option<u64>) {
        self.quarantined = checksum;
    }

    /// How many lookups are waiting for the resolver.
    pub const fn in_flight(&self) -> usize {
        self.waiting.len()
    }

    /// Bytes held on the heap: the same from the start to the end.
    pub fn heap_bytes(&self) -> usize {
        self.stats
            .heap_bytes()
            .saturating_add(self.waiting.heap_bytes())
            .saturating_add(self.connections.heap_bytes())
    }

    /// When the front next has something to do if nothing arrives: the
    /// first deadline among the waiting lookups and the TCP connections.
    /// `None` when nothing is pending, and the loop can sleep until a
    /// packet comes.
    pub fn next_deadline(&self) -> Option<Duration> {
        let lookup = self
            .waiting
            .oldest()
            .map(|(_, lookup, _)| lookup.deadline());
        let connection = self.connections.next_deadline();
        match (lookup, connection) {
            (Some(one), Some(other)) => Some(one.min(other)),
            (one, other) => one.or(other),
        }
    }

    /// The policy in force at `now`: the one handed in, or the same with
    /// its rules set aside while a pause runs.
    /// Borrow the ordinary policy, including the index and exact-table
    /// summaries. A paused override is a stack copy with no allocation.
    fn in_force<'a, 'p>(&mut self, now: Duration, policy: &'a Policy<'p>) -> Cow<'a, Policy<'p>> {
        if self.paused_until.is_some_and(|until| now >= until) {
            self.paused_until = None;
        }
        if self.paused_until.is_none() {
            return Cow::Borrowed(policy);
        }
        Cow::Owned(Policy {
            settings: Settings {
                filtering: Filtering::Paused,
                ..policy.settings
            },
            ..*policy
        })
    }

    /// Acts on one event that happened at `now`, with the rules in
    /// `policy`, and says what to send through `effects`.
    pub fn handle(
        &mut self,
        now: Duration,
        input: Input<'_>,
        policy: &Policy<'_>,
        effects: &mut dyn Effects,
    ) {
        let policy = self.in_force(now, policy);
        match input {
            Input::Query {
                listener,
                from,
                packet,
            } => {
                self.query(now, listener, &from, packet, &policy, effects);
            }
            Input::Answer { listener, packet } => {
                self.answer(now, listener, packet, &policy, effects);
            }
            Input::TcpOpened {
                connection,
                device,
                interface,
            } => {
                // refused, the number is closed on both sides: whatever
                // was open under it here is over too
                if !self.connections.open(now, connection, device, interface) {
                    self.cut(connection, effects);
                }
            }
            Input::TcpFromDevice { connection, bytes } => {
                self.tcp_from_device(now, connection, bytes, &policy, effects);
            }
            Input::TcpFromResolver { connection, bytes } => {
                self.tcp_from_resolver(now, connection, bytes, &policy, effects);
            }
            Input::TcpClosed { connection } => self.connections.close(connection),
            Input::Tick => {}
        }
        self.expire(now, &policy, effects);
    }

    /// Counts a datagram the system would not send.
    const fn note(&mut self, delivery: Delivery) {
        if matches!(delivery, Delivery::Refused) {
            self.dropped.unsent = self.dropped.unsent.saturating_add(1);
        }
    }

    /// Records one finished lookup, unless it is one of the monitor's own
    /// or the router asked it: the router's own checks of the path devices
    /// take would crowd the devices out of the figures.
    fn record(stats: &mut Stats, now: Duration, done: &Finished<'_>) {
        let &Finished {
            device,
            name,
            kind,
            outcome,
            took,
            profile,
        } = done;
        let Some((outcome, lists)) = outcome else {
            return;
        };
        if from_the_router(&device) {
            return;
        }
        let mut text;
        // the root, and a name with no text form, are recorded as no name
        let name = if stats.needs_name() {
            text = [0_u8; KEY_TEXT_MAX];
            key_text(name, &mut text).unwrap_or_default()
        } else {
            &[]
        };
        stats.record(&Recorded {
            at: now,
            device,
            name,
            kind,
            outcome,
            lists,
            took,
            profile,
        });
    }

    /// A datagram from a device.
    fn query(
        &mut self,
        now: Duration,
        listener: u8,
        from: &Peer,
        packet: &mut [u8],
        policy: &Policy<'_>,
        effects: &mut dyn Effects,
    ) {
        let parsed = match Query::parse(packet) {
            Ok(parsed) => parsed,
            Err(error) => {
                self.dropped.unreadable = self.dropped.unreadable.saturating_add(1);
                // a header in answer, never more: nothing here amplifies
                if let Some(reply) = refusal_for(error).and_then(|rcode| refusal(packet, rcode)) {
                    let delivery = effects.to_device(listener, from, &reply);
                    self.note(delivery);
                }
                return;
            }
        };
        let profile = policy.profiles.of(&from.device, from.interface);
        let decision = policy.decide(&parsed, &profile);
        let (screen, rewrite) = match decision.action {
            Action::Answer(reply) => {
                let mut buffer = [0_u8; REPLY_MAX];
                if let Ok(len) = reply.write(&parsed.asked(), &mut buffer) {
                    let delivery =
                        effects.to_device(listener, from, buffer.get(..len).unwrap_or_default());
                    self.note(delivery);
                }
                let outcome = outcome_of(decision.verdict);
                Self::record(
                    &mut self.stats,
                    now,
                    &Finished {
                        device: from.device,
                        name: parsed.name(),
                        kind: parsed.kind().0,
                        outcome,
                        took: Duration::ZERO,
                        profile: profile.tag,
                    },
                );
                return;
            }
            Action::Forward(screen) => (screen, None),
            Action::Rewrite(rewrite) => (Screen::Nothing, Some(rewrite)),
        };
        // only a device with as many waiting as its cap can be over it
        let over = self.waiting.len() >= IN_FLIGHT_PER_DEVICE
            && self.waiting.of_device(&from.device) >= IN_FLIGHT_PER_DEVICE;
        let (outcome, lists) = outcome_of(decision.verdict).unwrap_or((Outcome::Forwarded, 0));
        let lookup = Lookup {
            listener,
            peer: *from,
            id: parsed.id(),
            echo: parsed.echo(),
            kind: parsed.kind().0,
            screen,
            rewrite,
            outcome,
            lists,
            started_nanos: u64::try_from(now.as_nanos()).unwrap_or(u64::MAX),
        };
        let Some(id) = (!over)
            .then(|| self.waiting.add(lookup, parsed.question()))
            .flatten()
        else {
            self.dropped.over_a_cap = self.dropped.over_a_cap.saturating_add(1);
            return;
        };
        // one the resolver does not take waits for its deadline, as one it
        // does not answer
        let delivery = if let Some(rewrite) = rewrite {
            let mut buffer = [0_u8; REPLY_MAX];
            let asked = Asked {
                id,
                ..parsed.asked()
            };
            let Ok(len) = write_renamed_query(&asked, rewrite.target(), &mut buffer) else {
                return;
            };
            effects.to_resolver(listener, buffer.get(..len).unwrap_or_default())
        } else {
            set_id(packet, id);
            effects.to_resolver(listener, packet)
        };
        self.note(delivery);
    }

    /// A datagram from the resolver.
    fn answer(
        &mut self,
        now: Duration,
        listener: u8,
        packet: &mut [u8],
        policy: &Policy<'_>,
        effects: &mut dyn Effects,
    ) {
        // matched on the socket it came from, the ID and the question it
        // echoes: anything else is dropped and counted
        let found = id_of(packet)
            .and_then(|id| self.waiting.find(id, listener))
            .and_then(|(index, lookup, question)| {
                let response = Response::parse(packet).ok()?;
                answers(&response, question, lookup.rewrite)
                    .then_some((index, lookup, question, response))
            });
        let Some((index, lookup, question, response)) = found else {
            self.dropped.stray_answers = self.dropped.stray_answers.saturating_add(1);
            return;
        };
        let profile = policy
            .profiles
            .of(&lookup.peer.device, lookup.peer.interface);
        let screened = policy.screen(&response, &profile, lookup.screen);
        let mut outcome = Some((lookup.outcome, lookup.lists));
        let mut blocked = None;
        if let Some(Decision { verdict, action }) = screened {
            outcome = outcome_of(verdict);
            if let Action::Answer(reply) = action {
                blocked = Some(reply);
            }
        }
        // The response borrows the packet. Finish reading the name
        // before restoring the ID without copying the whole Name.
        let took = now.saturating_sub(lookup.started());
        let instead_of = lookup.rewrite.map(|_| name_of(question));
        let name = instead_of.as_ref().unwrap_or_else(|| response.name());
        Self::record(
            &mut self.stats,
            now,
            &Finished {
                device: lookup.peer.device,
                name,
                kind: lookup.kind,
                outcome,
                took,
                profile: profile.tag,
            },
        );
        let asked = Asked {
            id: lookup.id,
            echo: lookup.echo,
            question,
        };
        let lifetime = lifetime(policy, &profile, &response, instead_of.as_ref(), now);
        let mut buffer = [0_u8; REPLY_MAX];
        let written = if let Some(rewrite) = lookup.rewrite {
            Some(restored(
                &asked,
                rewrite,
                &response,
                policy,
                lifetime,
                &mut buffer,
            ))
        } else {
            // a CNAME target is blocked: the device gets the answer a
            // blocked name gets, made for the query as it sent it
            blocked.map(|reply| reply.write(&asked, &mut buffer).ok())
        };
        let delivery = if let Some(len) = written {
            len.map(|len| {
                effects.to_device(
                    listener,
                    &lookup.peer,
                    buffer.get(..len).unwrap_or_default(),
                )
            })
        } else {
            if let Some(most) = lifetime {
                cap_ttls(packet, most);
            }
            set_id(packet, lookup.id);
            Some(effects.to_device(listener, &lookup.peer, packet))
        };
        self.waiting.remove(index);
        if let Some(delivery) = delivery {
            self.note(delivery);
        }
    }

    /// Gives up on what has waited past its deadline.
    fn expire(&mut self, now: Duration, policy: &Policy<'_>, effects: &mut dyn Effects) {
        while let Some((index, lookup, question)) = self.waiting.oldest() {
            if lookup.deadline() > now {
                break;
            }
            let lookup = *lookup;
            let name = name_of(question);
            let profile = policy
                .profiles
                .of(&lookup.peer.device, lookup.peer.interface);
            self.waiting.remove(index);
            let took = now.saturating_sub(lookup.started());
            Self::record(
                &mut self.stats,
                now,
                &Finished {
                    device: lookup.peer.device,
                    name: &name,
                    kind: lookup.kind,
                    outcome: Some((Outcome::Failed, 0)),
                    took,
                    profile: profile.tag,
                },
            );
        }
        for connection in self.connections.expired(now) {
            self.dropped.tcp_cut = self.dropped.tcp_cut.saturating_add(1);
            self.connections.close(connection);
            effects.tcp_close(connection);
        }
    }
}

// what the tests build their indexes with
#[cfg(test)]
use mfdns_build as _;
#[cfg(test)]
use mfdns_index as _;
#[cfg(test)]
use mfdns_rules as _;
#[cfg(test)]
use proptest as _;
