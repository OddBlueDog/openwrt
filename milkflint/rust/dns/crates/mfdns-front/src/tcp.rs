//! TCP: a relay with the filter in the middle.
//!
//! A device that asks over TCP gets a connection of its own to the
//! resolver. The front reads each query off the device's side: a blocked
//! name is answered there and then, anything else is written to the
//! resolver's side as it came. Each answer off the resolver's side has
//! its CNAME targets checked and is written back to the device. IDs are
//! the device's own throughout, so nothing has to be remembered between a
//! query and its answer.
//!
//! A connection has two seconds to send its first query and is closed
//! after ten with nothing passing; a message longer than the limits,
//! bytes that are not DNS, or a side that does not take what is written
//! to it whole, close it at once. Nothing is held back to be written
//! later.

use alloc::vec;
use alloc::vec::Vec;
use core::time::Duration;

use mfdns_policy::{Action, Policy, refusal_for};
use mfdns_wire::{Asked, Query, REPLY_MAX, Reply, Response, refusal};

use crate::{Delivery, Effects, Front, outcome_of};

/// How many TCP connections may be open at once.
pub const TCP_CONNECTIONS: usize = 32;

/// How many of them may be one device's.
pub const TCP_PER_DEVICE: usize = 4;

/// How long a connection has to send its first whole query.
pub const TCP_FIRST_QUERY: Duration = Duration::from_secs(2);

/// How long a connection may stay with no message passing.
pub const TCP_IDLE: Duration = Duration::from_secs(10);

/// The longest query read over TCP.
pub const TCP_QUERY_MAX: usize = 4096;

/// The longest answer relayed over TCP. Its CNAME targets must be read,
/// so it is held whole; one longer than this ends the connection.
pub const TCP_ANSWER_MAX: usize = 16 * 1024;

/// The two octets a message's length takes in front of it.
const PREFIX: usize = 2;

/// A DNS message is at least its header.
const MESSAGE_MIN: usize = 12;

/// Which way bytes are travelling.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    /// From the device: queries.
    Device,
    /// From the resolver: answers.
    Resolver,
}

/// What became of the bytes fed to a connection.
enum Fed {
    /// A whole message is there, this many octets with its length.
    Message(usize),
    /// More bytes are needed.
    Wait,
    /// Not a message this connection may carry.
    Cut,
}

#[derive(Clone, Copy)]
struct Connection {
    open: bool,
    device: [u8; 16],
    /// When it is closed unless a message passes first.
    deadline: Duration,
    /// Octets of an unfinished message held from each side.
    held_query: usize,
    held_answer: usize,
}

/// The TCP connections, and the room for one unfinished message a side.
pub(crate) struct Connections {
    all: Vec<Connection>,
    /// Each connection's room for a query and for an answer: blocks of
    /// their own, untouched until a connection uses them.
    queries: Vec<u8>,
    answers: Vec<u8>,
    open: usize,
}

impl Connections {
    pub(crate) fn new() -> Self {
        let closed = Connection {
            open: false,
            device: [0; 16],
            deadline: Duration::ZERO,
            held_query: 0,
            held_answer: 0,
        };
        Self {
            all: vec![closed; TCP_CONNECTIONS],
            queries: vec![0; TCP_CONNECTIONS.saturating_mul(PREFIX.saturating_add(TCP_QUERY_MAX))],
            answers: vec![0; TCP_CONNECTIONS.saturating_mul(PREFIX.saturating_add(TCP_ANSWER_MAX))],
            open: 0,
        }
    }

    /// Opens connection `number` for `device`. False if it cannot be:
    /// no such number, already open, or the device has its share.
    pub(crate) fn open(&mut self, now: Duration, number: u8, device: [u8; 16]) -> bool {
        let theirs = self
            .all
            .iter()
            .filter(|held| held.open && held.device == device)
            .count();
        let Some(connection) = self
            .all
            .get_mut(usize::from(number))
            .filter(|held| !held.open)
        else {
            return false;
        };
        if theirs >= TCP_PER_DEVICE {
            return false;
        }
        *connection = Connection {
            open: true,
            device,
            deadline: now.saturating_add(TCP_FIRST_QUERY),
            held_query: 0,
            held_answer: 0,
        };
        self.open = self.open.saturating_add(1);
        true
    }

    pub(crate) fn close(&mut self, number: u8) {
        if let Some(connection) = self
            .all
            .get_mut(usize::from(number))
            .filter(|held| held.open)
        {
            connection.open = false;
            self.open = self.open.saturating_sub(1);
        }
    }

    fn get(&self, number: u8) -> Option<&Connection> {
        self.all.get(usize::from(number)).filter(|held| held.open)
    }

    /// The first deadline among the open connections.
    pub(crate) fn next_deadline(&self) -> Option<Duration> {
        if self.open == 0 {
            return None;
        }
        self.all
            .iter()
            .filter(|held| held.open)
            .map(|held| held.deadline)
            .min()
    }

    /// The connections whose deadline has come.
    pub(crate) fn expired(&self, now: Duration) -> impl Iterator<Item = u8> + use<> {
        let mut due = 0_u32;
        if self.open > 0 {
            for (number, held) in self.all.iter().enumerate() {
                if held.open && held.deadline <= now {
                    due |= 1_u32
                        .checked_shl(u32::try_from(number).unwrap_or(u32::MAX))
                        .unwrap_or(0);
                }
            }
        }
        (0_u8..32).filter(move |number| due.checked_shr(u32::from(*number)).unwrap_or(0) & 1 == 1)
    }

    /// One connection's room in a block of `room` octets a connection.
    fn room(block: &[u8], number: u8, room: usize) -> &[u8] {
        let start = usize::from(number).saturating_mul(room);
        block
            .get(start..start.saturating_add(room))
            .unwrap_or_default()
    }

    /// Moves bytes from the front of `rest` into the connection's room
    /// for `side`, as far as the message being read goes and no further.
    fn feed(&mut self, side: Side, number: u8, rest: &mut &[u8]) -> Fed {
        let (block, longest) = match side {
            Side::Device => (&mut self.queries, TCP_QUERY_MAX),
            Side::Resolver => (&mut self.answers, TCP_ANSWER_MAX),
        };
        let room = PREFIX.saturating_add(longest);
        let start = usize::from(number).saturating_mul(room);
        let Some(connection) = self
            .all
            .get_mut(usize::from(number))
            .filter(|held| held.open)
        else {
            return Fed::Cut;
        };
        let Some(space) = block.get_mut(start..start.saturating_add(room)) else {
            return Fed::Cut;
        };
        let held = match side {
            Side::Device => &mut connection.held_query,
            Side::Resolver => &mut connection.held_answer,
        };
        loop {
            // the length first, then as many octets as it says
            let wanted = match space.first_chunk::<PREFIX>() {
                Some(prefix) if *held >= PREFIX => {
                    let length = usize::from(u16::from_be_bytes(*prefix));
                    if !(MESSAGE_MIN..=longest).contains(&length) {
                        return Fed::Cut;
                    }
                    PREFIX.saturating_add(length)
                }
                _ => PREFIX,
            };
            if *held == wanted && wanted > PREFIX {
                *held = 0;
                return Fed::Message(wanted);
            }
            let take = wanted.saturating_sub(*held).min(rest.len());
            if take == 0 {
                return Fed::Wait;
            }
            let (now, later) = rest.split_at_checked(take).unwrap_or((rest, &[]));
            if let Some(to) = space.get_mut(*held..held.saturating_add(take)) {
                to.copy_from_slice(now);
            }
            *held = held.saturating_add(take);
            *rest = later;
        }
    }

    /// A message passed on connection `number`: it has ten more seconds.
    fn passed(&mut self, now: Duration, number: u8) {
        if let Some(connection) = self.all.get_mut(usize::from(number)) {
            connection.deadline = now.saturating_add(TCP_IDLE);
        }
    }

    pub(crate) const fn heap_bytes(&self) -> usize {
        self.all
            .capacity()
            .saturating_mul(size_of::<Connection>())
            .saturating_add(self.queries.capacity())
            .saturating_add(self.answers.capacity())
    }
}

impl Front {
    /// Ends a connection that broke a rule.
    pub(crate) fn cut(&mut self, connection: u8, effects: &mut dyn Effects) {
        self.dropped.tcp_cut = self.dropped.tcp_cut.saturating_add(1);
        self.connections.close(connection);
        effects.tcp_close(connection);
    }

    /// Bytes from the device on a TCP connection.
    pub(crate) fn tcp_from_device(
        &mut self,
        now: Duration,
        connection: u8,
        bytes: &[u8],
        policy: &Policy<'_>,
        effects: &mut dyn Effects,
    ) {
        let mut rest = bytes;
        loop {
            let len = match self.connections.feed(Side::Device, connection, &mut rest) {
                Fed::Message(len) => len,
                Fed::Wait => return,
                Fed::Cut => return self.cut(connection, effects),
            };
            // the message is read out of the block while the rest of the
            // front is changed: the block is set aside for that long
            let block = core::mem::take(&mut self.connections.queries);
            let room = Connections::room(&block, connection, PREFIX.saturating_add(TCP_QUERY_MAX));
            let kept = room
                .get(..len)
                .is_some_and(|framed| self.tcp_query(now, connection, framed, policy, effects));
            self.connections.queries = block;
            if !kept {
                return self.cut(connection, effects);
            }
            self.connections.passed(now, connection);
        }
    }

    /// One query off a TCP connection, its length in front. False if the
    /// connection is to be closed for it.
    fn tcp_query(
        &mut self,
        now: Duration,
        connection: u8,
        framed: &[u8],
        policy: &Policy<'_>,
        effects: &mut dyn Effects,
    ) -> bool {
        let message = framed.get(PREFIX..).unwrap_or_default();
        let Some(device) = self.connections.get(connection).map(|held| held.device) else {
            return false;
        };
        let parsed = match Query::parse(message) {
            Ok(parsed) => parsed,
            Err(error) => {
                self.dropped.unreadable = self.dropped.unreadable.saturating_add(1);
                let Some(reply) = refusal_for(error).and_then(|rcode| refusal(message, rcode))
                else {
                    return false;
                };
                return effects.tcp_to_device(connection, &[0, 12]) == Delivery::Taken
                    && effects.tcp_to_device(connection, &reply) == Delivery::Taken;
            }
        };
        let decision = policy.decide(&parsed);
        let delivery = match decision.action {
            Action::Answer(reply) => {
                let delivery = answer_framed(&reply, &parsed.asked(), connection, effects);
                let outcome = outcome_of(decision.verdict);
                Self::record(
                    &mut self.stats,
                    now,
                    device,
                    parsed.name(),
                    parsed.kind().0,
                    outcome,
                    Duration::ZERO,
                );
                delivery
            }
            // passed on as it came: recorded when its answer comes back
            Action::Forward(_) => effects.tcp_to_resolver(connection, framed),
        };
        delivery == Delivery::Taken
    }

    /// Bytes from the resolver on a TCP connection's other side.
    pub(crate) fn tcp_from_resolver(
        &mut self,
        now: Duration,
        connection: u8,
        bytes: &[u8],
        policy: &Policy<'_>,
        effects: &mut dyn Effects,
    ) {
        let mut rest = bytes;
        loop {
            let len = match self.connections.feed(Side::Resolver, connection, &mut rest) {
                Fed::Message(len) => len,
                Fed::Wait => return,
                Fed::Cut => return self.cut(connection, effects),
            };
            let block = core::mem::take(&mut self.connections.answers);
            let room = Connections::room(&block, connection, PREFIX.saturating_add(TCP_ANSWER_MAX));
            let kept = room
                .get(..len)
                .is_some_and(|framed| self.tcp_answer(now, connection, framed, policy, effects));
            self.connections.answers = block;
            if !kept {
                return self.cut(connection, effects);
            }
            self.connections.passed(now, connection);
        }
    }

    /// One answer off a TCP connection's resolver side, its length in
    /// front. False if the connection is to be closed for it.
    fn tcp_answer(
        &mut self,
        now: Duration,
        connection: u8,
        framed: &[u8],
        policy: &Policy<'_>,
        effects: &mut dyn Effects,
    ) -> bool {
        let message = framed.get(PREFIX..).unwrap_or_default();
        let Some(device) = self.connections.get(connection).map(|held| held.device) else {
            return false;
        };
        // an answer whose CNAME targets cannot be read is not passed on
        let Ok(response) = Response::parse(message) else {
            self.dropped.stray_answers = self.dropped.stray_answers.saturating_add(1);
            return false;
        };
        // nothing was kept of the query: the rules are asked about the
        // question again, and then about the answer
        let decision = policy.review(&response);
        let delivery = match decision.action {
            Action::Answer(reply) => {
                let asked = Asked {
                    id: response.id(),
                    echo: response.echo(),
                    question: response.question(),
                };
                answer_framed(&reply, &asked, connection, effects)
            }
            Action::Forward(_) => effects.tcp_to_device(connection, framed),
        };
        let outcome = outcome_of(decision.verdict);
        Self::record(
            &mut self.stats,
            now,
            device,
            response.name(),
            response.kind().0,
            outcome,
            Duration::ZERO,
        );
        delivery == Delivery::Taken
    }
}

/// Writes `reply` to the device on `connection`, its length in front. A
/// reply that cannot be made is nothing written, and nothing refused.
fn answer_framed(
    reply: &Reply,
    asked: &Asked<'_>,
    connection: u8,
    effects: &mut dyn Effects,
) -> Delivery {
    let mut buffer = [0_u8; PREFIX + REPLY_MAX];
    let (prefix, body) = buffer.split_at_mut(PREFIX);
    let Ok(len) = reply.write(asked, body) else {
        return Delivery::Taken;
    };
    prefix.copy_from_slice(&u16::try_from(len).unwrap_or(0).to_be_bytes());
    let whole = buffer.get(..PREFIX.saturating_add(len)).unwrap_or_default();
    effects.tcp_to_device(connection, whole)
}
