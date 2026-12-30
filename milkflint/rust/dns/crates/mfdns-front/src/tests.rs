//! The front against a scripted clock and network: every packet it is
//! handed and every packet it sends is in the test's hands, so loss,
//! reordering, duplicates, timeouts and floods are a few lines each.

#![expect(
    clippy::shadow_unrelated,
    reason = "a test goes through its cases one after another under the same names"
)]
#![expect(
    clippy::arithmetic_side_effects,
    reason = "the tests add up times and counts they made up themselves"
)]

mod profiles;
mod support;

use core::net::{Ipv4Addr, Ipv6Addr};
use core::time::Duration;
use std::format;
use std::string::String;
use std::vec::Vec;

use mfdns_ctl as ctl;
use mfdns_index::Index;
use mfdns_policy::{HEALTH_NAME, Mode, Policy, TEST_NAME};
use mfdns_stats::{Keep, Levels, Outcome, Top};
use proptest::prelude::*;
use support::{A, ALL, World, answer, framed, id_and_rest, peer, query, secs, wire_name};

use crate::{
    ANSWER_WAIT, Delivery, Dropped, Effects, Front, IN_FLIGHT, IN_FLIGHT_PER_DEVICE, Input, Peer,
    TCP_ANSWER_MAX, TCP_CONNECTIONS, TCP_FIRST_QUERY, TCP_IDLE, TCP_PER_DEVICE, TCP_QUERY_MAX,
    from_the_router,
};

const AAAA: u16 = 28;

/// Everything the front asked to have done, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Sent {
    ToDevice(u8, Peer, Vec<u8>),
    ToResolver(u8, Vec<u8>),
    TcpToDevice(u8, Vec<u8>),
    TcpToResolver(u8, Vec<u8>),
    TcpClose(u8),
}

/// A network that records what it is asked to send and takes it all,
/// unless `refusing`: then it records nothing and refuses everything.
#[derive(Default)]
struct Net {
    sent: Vec<Sent>,
    refusing: bool,
}

impl Net {
    fn take(&mut self, sent: Sent) -> Delivery {
        if self.refusing {
            return Delivery::Refused;
        }
        self.sent.push(sent);
        Delivery::Taken
    }
}

impl Effects for Net {
    fn to_device(&mut self, listener: u8, peer: &Peer, packet: &[u8]) -> Delivery {
        self.take(Sent::ToDevice(listener, *peer, packet.to_vec()))
    }

    fn to_resolver(&mut self, listener: u8, packet: &[u8]) -> Delivery {
        self.take(Sent::ToResolver(listener, packet.to_vec()))
    }

    fn tcp_to_device(&mut self, connection: u8, bytes: &[u8]) -> Delivery {
        if self.refusing {
            return Delivery::Refused;
        }
        // pieces written one after another are one stream
        if let Some(Sent::TcpToDevice(last, stream)) = self.sent.last_mut()
            && *last == connection
        {
            stream.extend_from_slice(bytes);
        } else {
            self.sent
                .push(Sent::TcpToDevice(connection, bytes.to_vec()));
        }
        Delivery::Taken
    }

    fn tcp_to_resolver(&mut self, connection: u8, bytes: &[u8]) -> Delivery {
        self.take(Sent::TcpToResolver(connection, bytes.to_vec()))
    }

    fn tcp_close(&mut self, connection: u8) {
        self.sent.push(Sent::TcpClose(connection));
    }
}

fn millis(milliseconds: u64) -> Duration {
    Duration::from_millis(milliseconds)
}

/// A front and its network, at a time of the test's choosing.
struct Sim {
    front: Front,
    net: Net,
    world: World,
}

impl Sim {
    fn new() -> Self {
        Self {
            front: Front::new(ALL, 99),
            net: Net::default(),
            world: World::new(),
        }
    }

    fn handle(&mut self, at: Duration, input: Input<'_>) -> Vec<Sent> {
        let policy = self.world.policy();
        self.front.handle(at, input, &policy, &mut self.net);
        core::mem::take(&mut self.net.sent)
    }

    /// A query from device `from` on listener 0.
    fn ask(&mut self, at: Duration, from: u8, id: u16, name: &str, kind: u16) -> Vec<Sent> {
        let mut packet = query(id, name, kind);
        self.handle(
            at,
            Input::Query {
                listener: 0,
                from: peer(from),
                packet: &mut packet,
            },
        )
    }

    /// A datagram from the resolver behind listener 0.
    fn reply(&mut self, at: Duration, mut packet: Vec<u8>) -> Vec<Sent> {
        self.handle(
            at,
            Input::Answer {
                listener: 0,
                packet: &mut packet,
            },
        )
    }

    /// Asks, and returns the ID the query was passed on under.
    fn forwarded(&mut self, at: Duration, from: u8, id: u16, name: &str) -> u16 {
        let sent = self.ask(at, from, id, name, A);
        let [Sent::ToResolver(0, packet)] = sent.as_slice() else {
            panic!("{name} was not passed on: {sent:?}");
        };
        // the same packet under another ID
        assert_eq!(packet[2..], query(id, name, A)[2..]);
        id_and_rest(packet).0
    }

    fn control(&mut self, at: Duration, request: &ctl::Request) -> Option<ctl::Response> {
        let policy = self.world.policy();
        self.front.control(at, request, &policy)
    }

    fn recent(&self) -> Vec<(String, Outcome)> {
        self.front
            .stats()
            .recent()
            .map(|row| (String::from_utf8(row.name.to_vec()).unwrap(), row.outcome))
            .collect()
    }
}

/// What a blocked A query for `name` under `id` gets back.
fn blocked_a(id: u16, name: &str) -> Vec<u8> {
    let mut packet = [&id.to_be_bytes()[..], &[0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 1]].concat();
    packet.extend(wire_name(name));
    packet.extend([0, 1, 0, 1]);
    packet.extend([0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 0, 10, 0, 4, 0, 0, 0, 0]);
    // an OPT record with the reason: the query had one
    packet.extend([0, 0, 41, 0x04, 0xD0, 0, 0, 0, 0, 0, 6, 0, 15, 0, 2, 0, 15]);
    packet
}

#[test]
fn binary_labels_are_echoed_verbatim_but_only_escaped_text_reaches_statistics() {
    let mut sim = Sim::new();
    let mut packet = query(7, "xxxxxxxx.tracker.net", A);
    let mut expected = blocked_a(7, "xxxxxxxx.tracker.net");
    for bytes in [&mut packet, &mut expected] {
        bytes[13..21].copy_from_slice(b"A.\0\n<@\xff\\");
    }
    let sent = sim.handle(
        secs(10),
        Input::Query {
            listener: 0,
            from: peer(10),
            packet: &mut packet,
        },
    );
    assert_eq!(sent, [Sent::ToDevice(0, peer(10), expected)]);
    let text = br"a\046\000\010\060\064\255\092.tracker.net";
    let Some(ctl::Response::Recent { rows, .. }) =
        sim.control(secs(70), &ctl::Request::Recent { skip: 0 })
    else {
        panic!("recent lookup");
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name.as_slice(), text);
    let Some(ctl::Response::Top(entries)) =
        sim.control(secs(70), &ctl::Request::Top(ctl::TopList::BlockedNames))
    else {
        panic!("top blocked names");
    };
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].key.as_slice(), text);
}

#[test]
fn a_blocked_name_is_answered_at_once_and_goes_nowhere_else() {
    let mut sim = Sim::new();
    let sent = sim.ask(secs(1), 10, 0xBEEF, "X.Ads.Example.com", A);
    // to the device that asked, from the listener and address it asked on
    assert_eq!(
        sent,
        [Sent::ToDevice(
            0,
            peer(10),
            blocked_a(0xBEEF, "X.Ads.Example.com")
        )]
    );
    assert_eq!(sim.front.in_flight(), 0);
    assert_eq!(sim.front.next_deadline(), None);
    assert_eq!(
        sim.recent(),
        [("x.ads.example.com".into(), Outcome::Blocked)]
    );
    assert_eq!(sim.front.stats().totals().blocked, 1);
    // the user's own rule blocks as a list's does
    let sent = sim.ask(secs(2), 10, 7, "mine.example", A);
    assert_eq!(
        sent,
        [Sent::ToDevice(0, peer(10), blocked_a(7, "mine.example"))]
    );
    assert_eq!(sim.front.dropped(), Dropped::default());
}

#[test]
fn anything_else_goes_to_the_resolver_and_its_answer_back() {
    let mut sim = Sim::new();
    let upstream = sim.forwarded(secs(1), 10, 0x1111, "Example.org");
    assert_ne!(upstream, 0x1111);
    assert_eq!(sim.front.in_flight(), 1);
    assert_eq!(sim.front.next_deadline(), Some(secs(1) + ANSWER_WAIT));
    // the statistics hear of a lookup when it is over
    assert_eq!(sim.recent(), []);

    let sent = sim.reply(millis(1030), answer(upstream, "Example.org", A, &[]));
    assert_eq!(
        sent,
        [Sent::ToDevice(
            0,
            peer(10),
            answer(0x1111, "Example.org", A, &[])
        )]
    );
    assert_eq!(sim.front.in_flight(), 0);
    assert_eq!(sim.front.next_deadline(), None);
    let rows: Vec<_> = sim.front.stats().recent().collect();
    assert_eq!(
        (rows[0].name, rows[0].outcome),
        (b"example.org".as_slice(), Outcome::Forwarded)
    );
    // the time of day is kept to the second
    assert_eq!((rows[0].took, rows[0].at), (millis(30), secs(1)));
    assert_eq!(rows[0].device, peer(10).device);
}

#[test]
fn a_blocked_cname_target_turns_the_answer_into_a_block() {
    let mut sim = Sim::new();
    let upstream = sim.forwarded(secs(1), 10, 0x2222, "Shop.Example.org");
    let cloaked = answer(
        upstream,
        "shop.example.org",
        A,
        &["cdn.example.net", "x.tracker.net"],
    );
    let sent = sim.reply(secs(2), cloaked);
    // the answer a blocked name gets, for the question as the device sent it
    assert_eq!(
        sent,
        [Sent::ToDevice(
            0,
            peer(10),
            blocked_a(0x2222, "Shop.Example.org")
        )]
    );
    let rows: Vec<_> = sim.front.stats().recent().collect();
    assert_eq!((rows[0].outcome, rows[0].lists), (Outcome::Blocked, 0b11));
    assert_eq!(sim.front.in_flight(), 0);

    // targets that no list has change nothing
    let upstream = sim.forwarded(secs(3), 10, 0x2223, "shop.example.org");
    let harmless = answer(upstream, "shop.example.org", A, &["cdn.example.net"]);
    let sent = sim.reply(secs(4), harmless);
    assert_eq!(
        sent,
        [Sent::ToDevice(
            0,
            peer(10),
            answer(0x2223, "shop.example.org", A, &["cdn.example.net"])
        )]
    );
}

#[test]
fn an_answer_that_never_comes_frees_its_slot_at_the_deadline() {
    let mut sim = Sim::new();
    let upstream = sim.forwarded(secs(10), 10, 1, "slow.example");
    assert_eq!(sim.handle(secs(14), Input::Tick), []);
    assert_eq!(sim.front.in_flight(), 1);
    assert_eq!(sim.handle(secs(15), Input::Tick), []);
    assert_eq!(sim.front.in_flight(), 0);
    assert_eq!(sim.front.next_deadline(), None);
    assert_eq!(sim.recent(), [("slow.example".into(), Outcome::Failed)]);
    // the answer, when it does come, answers nothing
    assert_eq!(
        sim.reply(secs(16), answer(upstream, "slow.example", A, &[])),
        []
    );
    assert_eq!(sim.front.dropped().stray_answers, 1);

    // a deadline passes without a tick of its own: any event sees to it
    let _: u16 = sim.forwarded(secs(20), 10, 2, "slow.example");
    let _: u16 = sim.forwarded(secs(22), 10, 3, "slower.example");
    assert_eq!(sim.front.next_deadline(), Some(secs(25)));
    let _: Vec<Sent> = sim.ask(secs(26), 11, 4, "ads.example.com", A);
    assert_eq!(sim.front.in_flight(), 1);
    assert_eq!(sim.front.next_deadline(), Some(secs(27)));
    // and the clock jumping far ahead empties the table
    assert_eq!(sim.handle(secs(100_000), Input::Tick), []);
    assert_eq!(
        (sim.front.in_flight(), sim.front.next_deadline()),
        (0, None)
    );
}

#[test]
fn a_clock_that_steps_back_loses_nothing() {
    // the clock handed in only goes forward on a router, but nothing here
    // depends on that: a lookup taken at an earlier time than the one
    // before it is still answered, and still given up on in the end
    let mut sim = Sim::new();
    let late = sim.forwarded(secs(100), 10, 1, "one.example");
    let early = sim.forwarded(secs(50), 10, 2, "two.example");
    let sent = sim.reply(secs(40), answer(late, "one.example", A, &[]));
    assert_eq!(sent.len(), 1);
    // answered before it was asked, by this clock: it took no time
    let rows: Vec<_> = sim.front.stats().recent().collect();
    assert_eq!(rows[0].took, Duration::ZERO);
    assert_eq!(sim.handle(secs(54), Input::Tick), []);
    assert_eq!(sim.front.in_flight(), 1);
    assert_eq!(sim.handle(secs(55), Input::Tick), []);
    assert_eq!(sim.front.in_flight(), 0);
    assert_eq!(
        sim.reply(secs(56), answer(early, "two.example", A, &[])),
        []
    );
}

#[test]
fn answers_out_of_order_twice_or_to_another_question() {
    let mut sim = Sim::new();
    let first = sim.forwarded(secs(1), 10, 0xAAAA, "one.example");
    let second = sim.forwarded(secs(1), 11, 0xBBBB, "two.example");
    let third = sim.forwarded(secs(1), 10, 0xAAAA, "three.example");
    assert_eq!(
        [first, second, third]
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        3
    );

    // the last one first: each goes to the device and under the ID it came from
    let sent = sim.reply(secs(2), answer(third, "three.example", A, &[]));
    assert_eq!(
        sent,
        [Sent::ToDevice(
            0,
            peer(10),
            answer(0xAAAA, "three.example", A, &[])
        )]
    );
    let sent = sim.reply(secs(2), answer(second, "two.example", A, &[]));
    assert_eq!(
        sent,
        [Sent::ToDevice(
            0,
            peer(11),
            answer(0xBBBB, "two.example", A, &[])
        )]
    );

    // the same answer again, an answer to another question under a waiting
    // ID, one for another type, one from another listener's resolver, and
    // bytes that are no answer: all dropped, and the lookup waits on
    assert_eq!(
        sim.reply(secs(2), answer(third, "three.example", A, &[])),
        []
    );
    assert_eq!(
        sim.reply(secs(2), answer(first, "other.example", A, &[])),
        []
    );
    assert_eq!(
        sim.reply(secs(2), answer(first, "one.example", AAAA, &[])),
        []
    );
    let mut elsewhere = answer(first, "one.example", A, &[]);
    assert_eq!(
        sim.handle(
            secs(2),
            Input::Answer {
                listener: 1,
                packet: &mut elsewhere
            }
        ),
        []
    );
    assert_eq!(sim.reply(secs(2), query(first, "one.example", A)), []);
    assert_eq!(sim.reply(secs(2), std::vec![0xFF]), []);
    assert_eq!(sim.reply(secs(2), std::vec![]), []);
    assert_eq!(sim.front.dropped().stray_answers, 7);
    assert_eq!(sim.front.in_flight(), 1);

    // the resolver may answer in another case than it was asked in
    let sent = sim.reply(secs(3), answer(first, "ONE.example", A, &[]));
    assert_eq!(
        sent,
        [Sent::ToDevice(
            0,
            peer(10),
            answer(0xAAAA, "ONE.example", A, &[])
        )]
    );
    assert_eq!(sim.front.in_flight(), 0);
}

#[test]
fn a_slot_used_again_does_not_take_the_answer_meant_for_its_last_lookup() {
    let mut sim = Sim::new();
    let old = sim.forwarded(secs(1), 10, 1, "old.example");
    let _: Vec<Sent> = sim.handle(secs(10), Input::Tick);
    let new = sim.forwarded(secs(11), 10, 2, "old.example");
    // the same slot, another generation
    assert_eq!(old & 0x03FF, new & 0x03FF);
    assert_ne!(old, new);
    assert_eq!(sim.reply(secs(12), answer(old, "old.example", A, &[])), []);
    assert_eq!(
        sim.reply(secs(12), answer(new, "old.example", A, &[]))
            .len(),
        1
    );
}

#[test]
#[cfg_attr(
    miri,
    ignore = "thousands of lookups recorded: minutes under an interpreter, and the same code as the tests beside it"
)]
fn one_device_cannot_take_every_slot() {
    let mut sim = Sim::new();
    for number in 0..IN_FLIGHT_PER_DEVICE {
        let _: u16 = sim.forwarded(secs(1), 10, u16::try_from(number).unwrap(), "slow.example");
    }
    // the 65th of one device is dropped, a blocked name is still answered,
    // and another device is served as before
    assert_eq!(sim.ask(secs(1), 10, 999, "slow.example", A), []);
    assert_eq!(sim.front.dropped().over_a_cap, 1);
    assert_eq!(sim.ask(secs(1), 10, 1000, "ads.example.com", A).len(), 1);
    let _: u16 = sim.forwarded(secs(1), 11, 1, "slow.example");
    assert_eq!(sim.front.in_flight(), IN_FLIGHT_PER_DEVICE + 1);

    // sixteen devices at their cap fill the table: then nobody is passed on
    for device in 12..26 {
        for number in 0..IN_FLIGHT_PER_DEVICE {
            let _: u16 = sim.forwarded(
                secs(1),
                device,
                u16::try_from(number).unwrap(),
                "slow.example",
            );
        }
    }
    for number in 1..IN_FLIGHT_PER_DEVICE {
        let _: u16 = sim.forwarded(
            secs(1),
            11,
            1 + u16::try_from(number).unwrap(),
            "slow.example",
        );
    }
    assert_eq!(sim.front.in_flight(), IN_FLIGHT);
    assert_eq!(sim.ask(secs(1), 200, 1, "slow.example", A), []);
    assert_eq!(sim.front.dropped().over_a_cap, 2);
    assert_eq!(sim.ask(secs(1), 200, 2, "tracker.net", A).len(), 1);
    // at the deadline every slot comes back
    let _: Vec<Sent> = sim.handle(secs(1) + ANSWER_WAIT, Input::Tick);
    assert_eq!(sim.front.in_flight(), 0);
    let _: u16 = sim.forwarded(secs(7), 200, 3, "slow.example");
    assert_eq!(
        sim.front.stats().totals().asked,
        2 + u64::try_from(IN_FLIGHT).unwrap()
    );
}

#[test]
fn what_is_no_query_gets_a_header_at_most() {
    let mut sim = Sim::new();
    let mut send = |packet: &mut [u8]| {
        sim.handle(
            secs(1),
            Input::Query {
                listener: 3,
                from: peer(10),
                packet,
            },
        )
    };
    // a fragment, and a response: nothing
    assert_eq!(send(&mut [0x12, 0x34, 0x01]), []);
    assert_eq!(send(&mut answer(9, "example.org", A, &[])), []);
    // another opcode, and two questions: a header that says why
    let mut update = query(0x0102, "example.org", A);
    update[2] = 0x28;
    assert_eq!(
        send(&mut update),
        [Sent::ToDevice(
            3,
            peer(10),
            std::vec![1, 2, 0xA8, 4, 0, 0, 0, 0, 0, 0, 0, 0]
        )]
    );
    let mut two = query(0x0102, "example.org", A);
    two[5] = 2;
    assert_eq!(
        send(&mut two),
        [Sent::ToDevice(
            3,
            peer(10),
            std::vec![1, 2, 0x81, 1, 0, 0, 0, 0, 0, 0, 0, 0]
        )]
    );
    let mut cut = query(0x0102, "example.org", A);
    cut.truncate(20);
    assert_eq!(send(&mut cut).len(), 1);
    assert_eq!(sim.front.dropped().unreadable, 5);
    // none of it is a lookup
    assert_eq!(sim.front.stats().totals().asked, 0);
    assert_eq!(sim.front.in_flight(), 0);
}

#[test]
fn the_monitors_names_are_answered_and_not_counted() {
    let mut sim = Sim::new();
    assert_eq!(sim.ask(secs(1), 10, 1, HEALTH_NAME, A).len(), 1);
    let sent = sim.ask(secs(1), 10, 2, TEST_NAME, A);
    assert_eq!(sent, [Sent::ToDevice(0, peer(10), blocked_a(2, TEST_NAME))]);
    assert_eq!(sim.front.stats().totals().asked, 0);
    assert_eq!(sim.recent(), []);
    // a special name that is a device's own business is counted
    assert_eq!(sim.ask(secs(1), 10, 3, "mask.icloud.com", A).len(), 1);
    assert_eq!(sim.recent(), [("mask.icloud.com".into(), Outcome::Special)]);
}

/// A program on the router itself, asking from the loopback address
/// `device` holds.
const fn on_the_router(device: [u8; 16]) -> Peer {
    Peer {
        device,
        port: 53_000,
        local: device,
        interface: 1,
    }
}

#[test]
fn the_router_is_its_loopback_addresses() {
    // as the shell holds them: IPv4 mapped into IPv6
    let four = |a, b, c, d| Ipv4Addr::new(a, b, c, d).to_ipv6_mapped().octets();
    let six = |text: &str| text.parse::<Ipv6Addr>().unwrap().octets();
    for address in [
        four(127, 0, 0, 1),
        four(127, 0, 0, 0),
        four(127, 1, 2, 3),
        four(127, 255, 255, 255),
        six("::1"),
        six("::ffff:127.0.0.53"),
    ] {
        assert!(from_the_router(&address), "{address:?}");
    }
    for address in [
        four(126, 255, 255, 255),
        four(128, 0, 0, 1),
        four(192, 168, 1, 127),
        four(0, 0, 0, 1),
        six("::"),
        six("::2"),
        six("::1:0:0:1"),
        six("1::1"),
        six("::127.0.0.1"),
        six("::fffe:127.0.0.1"),
        six("fe80::1"),
        six("fd53::1"),
    ] {
        assert!(!from_the_router(&address), "{address:?}");
    }
}

/// Lookups of each kind from the router itself at 10 s, over IPv4 and
/// IPv6, UDP and TCP: answered and filtered as a device's are.
fn ask_from_the_router(sim: &mut Sim) {
    let four = on_the_router(Ipv4Addr::LOCALHOST.to_ipv6_mapped().octets());
    let six = on_the_router(Ipv6Addr::LOCALHOST.octets());
    let ask = |sim: &mut Sim, from: Peer, id: u16, name: &str| {
        let mut packet = query(id, name, A);
        sim.handle(
            secs(10),
            Input::Query {
                listener: 0,
                from,
                packet: &mut packet,
            },
        )
    };
    let passed_on = |sent: &[Sent]| match sent {
        [Sent::ToResolver(0, packet)] => id_and_rest(packet).0,
        other => panic!("not passed on: {other:?}"),
    };

    // a blocked name is blocked for the router as for any device
    for (from, id) in [(four, 1), (six, 2)] {
        assert_eq!(
            ask(sim, from, id, "ads.example.com"),
            [Sent::ToDevice(0, from, blocked_a(id, "ads.example.com"))]
        );
    }
    // the rest is passed on: its answer comes back, or the block a CNAME
    // target turns it into
    let upstream = passed_on(&ask(sim, four, 3, "openwrt.org"));
    assert_eq!(
        sim.reply(millis(10_020), answer(upstream, "openwrt.org", A, &[])),
        [Sent::ToDevice(0, four, answer(3, "openwrt.org", A, &[]))]
    );
    let upstream = passed_on(&ask(sim, six, 4, "shop.example.org"));
    let cloaked = answer(upstream, "shop.example.org", A, &["x.tracker.net"]);
    assert_eq!(
        sim.reply(millis(10_030), cloaked),
        [Sent::ToDevice(0, six, blocked_a(4, "shop.example.org"))]
    );
    // one never answered
    let _: u16 = passed_on(&ask(sim, six, 5, "slow.example"));
    // and over TCP
    let _: Vec<Sent> = sim.handle(
        secs(10),
        Input::TcpOpened {
            connection: 1,
            device: six.device,
            interface: 0,
        },
    );
    assert_eq!(
        sim.handle(
            secs(10),
            Input::TcpFromDevice {
                connection: 1,
                bytes: &framed(&query(6, "tracker.net", A)),
            },
        ),
        [Sent::TcpToDevice(1, framed(&blocked_a(6, "tracker.net")))]
    );
    let _: Vec<Sent> = sim.handle(secs(10), Input::TcpClosed { connection: 1 });
}

#[test]
fn the_routers_own_lookups_are_filtered_and_not_counted() {
    let mut sim = Sim::new();
    ask_from_the_router(&mut sim);
    // a device on the LAN, in the same minutes
    let _: Vec<Sent> = sim.ask(secs(10), 10, 7, "ads.example.com", A);
    let upstream = sim.forwarded(secs(10), 10, 8, "example.org");
    let _: Vec<Sent> = sim.reply(millis(10_040), answer(upstream, "example.org", A, &[]));
    let _: Vec<Sent> = sim.handle(secs(20), Input::Tick);
    assert_eq!(sim.front.in_flight(), 0);

    // the device's two lookups are all that is counted, everywhere
    let Some(ctl::Response::Status(status)) = sim.control(secs(70), &ctl::Request::Ping) else {
        panic!("a ping is answered with the status");
    };
    assert_eq!((status.asked, status.blocked), (2, 1));
    let Some(ctl::Response::Hours { hours, .. }) = sim.control(secs(70), &ctl::Request::Hours)
    else {
        panic!("the hours");
    };
    assert_eq!(
        hours
            .iter()
            .map(|hour| (hour.asked, hour.blocked, hour.forwarded, hour.failed))
            .collect::<Vec<_>>(),
        [(2, 1, 1, 0)]
    );
    assert_eq!(hours[0].by_list, [(0, 1)]);
    let Some(ctl::Response::FiveMinutes { counts, .. }) =
        sim.control(secs(70), &ctl::Request::FiveMinutes)
    else {
        panic!("the five minutes");
    };
    assert_eq!(
        counts,
        [ctl::FiveMinutes {
            asked: 2,
            blocked: 1
        }]
    );
    let top = |sim: &mut Sim, which| match sim.control(secs(70), &ctl::Request::Top(which)) {
        Some(ctl::Response::Top(entries)) => entries
            .into_iter()
            .map(|entry| (entry.key, entry.count))
            .collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        top(&mut sim, ctl::TopList::BlockedNames),
        [(b"ads.example.com".to_vec(), 1)]
    );
    assert_eq!(
        top(&mut sim, ctl::TopList::AllowedNames),
        [(b"example.org".to_vec(), 1)]
    );
    assert_eq!(
        top(&mut sim, ctl::TopList::Devices),
        [(peer(10).device.to_vec(), 2)]
    );
    let Some(ctl::Response::Recent { rows, .. }) =
        sim.control(secs(70), &ctl::Request::Recent { skip: 0 })
    else {
        panic!("the last lookups");
    };
    assert_eq!(
        rows.iter()
            .map(|row| (row.device, row.name.as_slice()))
            .collect::<Vec<_>>(),
        [
            (peer(10).device, b"ads.example.com".as_slice()),
            (peer(10).device, b"example.org".as_slice())
        ]
    );
    // nothing about it was dropped either: it was answered
    assert_eq!(sim.front.dropped(), Dropped::default());
}

#[test]
fn a_pause_passes_everything_on_until_it_ends() {
    let mut sim = Sim::new();
    assert_eq!(
        sim.control(secs(100), &ctl::Request::Pause { seconds: 600 }),
        Some(ctl::Response::Done)
    );
    let upstream = sim.forwarded(secs(101), 10, 1, "ads.example.com");
    // and its answer is not looked into either
    let sent = sim.reply(
        secs(102),
        answer(upstream, "ads.example.com", A, &["tracker.net"]),
    );
    assert_eq!(sent.len(), 1);
    assert_eq!(sim.recent(), [("ads.example.com".into(), Outcome::Paused)]);
    let Some(ctl::Response::Status(status)) = sim.control(millis(102_500), &ctl::Request::Ping)
    else {
        panic!("a ping is answered with the status");
    };
    assert_eq!(status.paused_secs, 598);

    // the pause over, the rules are back without anyone saying so
    assert_eq!(
        sim.ask(secs(700), 10, 2, "ads.example.com", A),
        [Sent::ToDevice(0, peer(10), blocked_a(2, "ads.example.com"))]
    );
    let Some(ctl::Response::Status(status)) = sim.control(secs(701), &ctl::Request::Ping) else {
        panic!("a ping is answered with the status");
    };
    assert_eq!(status.paused_secs, 0);
    // a pause ended by hand
    let _: Option<ctl::Response> = sim.control(secs(800), &ctl::Request::Pause { seconds: 3600 });
    let _: u16 = sim.forwarded(secs(801), 10, 3, "ads.example.com");
    let _: Option<ctl::Response> = sim.control(secs(802), &ctl::Request::Pause { seconds: 0 });
    assert_eq!(sim.ask(secs(803), 10, 4, "ads.example.com", A).len(), 1);
    assert_eq!(sim.front.in_flight(), 1);
}

#[test]
fn observing_notes_what_would_be_blocked_and_blocks_nothing() {
    let mut sim = Sim::new();
    sim.world.mode = Mode::Observe;
    // a name a list has is passed on, and so is its answer
    let upstream = sim.forwarded(secs(1), 10, 1, "ads.example.com");
    let sent = sim.reply(secs(1), answer(upstream, "ads.example.com", A, &[]));
    assert_eq!(
        sent,
        [Sent::ToDevice(
            0,
            peer(10),
            answer(1, "ads.example.com", A, &[])
        )]
    );
    // an answer with a CNAME target a list has goes through as it came
    let upstream = sim.forwarded(secs(2), 10, 2, "shop.example.org");
    let sent = sim.reply(
        secs(2),
        answer(upstream, "shop.example.org", A, &["x.tracker.net"]),
    );
    assert_eq!(
        sent,
        [Sent::ToDevice(
            0,
            peer(10),
            answer(2, "shop.example.org", A, &["x.tracker.net"])
        )]
    );
    // and over TCP, where nothing is kept between a query and its answer
    let device = peer(10).device;
    let _: Vec<Sent> = sim.handle(
        secs(3),
        Input::TcpOpened {
            connection: 0,
            device,
            interface: 0,
        },
    );
    let asked = framed(&query(3, "x.tracker.net", A));
    let sent = sim.handle(
        secs(3),
        Input::TcpFromDevice {
            connection: 0,
            bytes: &asked,
        },
    );
    assert_eq!(sent, [Sent::TcpToResolver(0, asked)]);
    let back = framed(&answer(3, "x.tracker.net", A, &[]));
    let sent = sim.handle(
        secs(3),
        Input::TcpFromResolver {
            connection: 0,
            bytes: &back,
        },
    );
    assert_eq!(sent, [Sent::TcpToDevice(0, back)]);

    // each is counted as what it would have been, with the lists that have it
    let rows: Vec<_> = sim
        .front
        .stats()
        .recent()
        .map(|row| (row.outcome, row.lists))
        .collect();
    assert_eq!(
        rows,
        [
            (Outcome::Observed, 0b01),
            (Outcome::Observed, 0b11),
            (Outcome::Observed, 0b11)
        ]
    );
    assert_eq!(sim.front.stats().totals().blocked, 0);
    let request = ctl::Request::Explain {
        name: b"ads.example.com".to_vec(),
        kind: A,
        whom: ctl::Whom::Everyone,
    };
    let Some(ctl::Response::Explained(explained)) = sim.control(secs(4), &request) else {
        panic!("a name is explained");
    };
    assert_eq!(
        (explained.verdict, explained.action),
        (ctl::Verdict::Observed, ctl::Action::Forward)
    );
    let Some(ctl::Response::Recent { rows, .. }) =
        sim.control(secs(4), &ctl::Request::Recent { skip: 0 })
    else {
        panic!("the last lookups");
    };
    assert_eq!(rows[0].outcome, ctl::Outcome::Observed);
}

#[test]
fn what_the_user_allows_is_passed_on_unchecked() {
    let mut sim = Sim::new();
    // under a name two lists block, and with a blocked name in its answer
    let upstream = sim.forwarded(secs(1), 10, 1, "ok.tracker.net");
    let sent = sim.reply(
        secs(1),
        answer(upstream, "ok.tracker.net", A, &["x.tracker.net"]),
    );
    assert_eq!(
        sent,
        [Sent::ToDevice(
            0,
            peer(10),
            answer(1, "ok.tracker.net", A, &["x.tracker.net"])
        )]
    );
    // over TCP too
    let _: Vec<Sent> = sim.handle(
        secs(2),
        Input::TcpOpened {
            connection: 0,
            device: peer(10).device,
            interface: 0,
        },
    );
    let back = framed(&answer(2, "ok.tracker.net", A, &["x.tracker.net"]));
    let sent = sim.handle(
        secs(2),
        Input::TcpFromResolver {
            connection: 0,
            bytes: &back,
        },
    );
    assert_eq!(sent, [Sent::TcpToDevice(0, back)]);
    assert_eq!(
        sim.recent(),
        [
            ("ok.tracker.net".into(), Outcome::Allowed),
            ("ok.tracker.net".into(), Outcome::Allowed)
        ]
    );

    let request = ctl::Request::Explain {
        name: b"ok.tracker.net".to_vec(),
        kind: A,
        whom: ctl::Whom::Everyone,
    };
    let Some(ctl::Response::Explained(explained)) = sim.control(secs(3), &request) else {
        panic!("a name is explained");
    };
    assert_eq!(
        (
            explained.verdict,
            explained.cause,
            explained.labels,
            explained.action
        ),
        (
            ctl::Verdict::Allowed,
            ctl::Cause::OwnRule,
            3,
            ctl::Action::Forward
        )
    );
    // the rest of what is told of a lookup: one paused, one given up on
    let _: Option<ctl::Response> = sim.control(secs(3), &ctl::Request::Pause { seconds: 1 });
    let _: u16 = sim.forwarded(secs(3), 10, 3, "ads.example.com");
    let back = framed(&answer(4, "ads.example.com", A, &["x.tracker.net"]));
    let sent = sim.handle(
        secs(3),
        Input::TcpFromResolver {
            connection: 0,
            bytes: &back,
        },
    );
    assert_eq!(sent, [Sent::TcpToDevice(0, back)]);
    let _: Vec<Sent> = sim.handle(secs(9), Input::Tick);
    let Some(ctl::Response::Recent { rows, .. }) =
        sim.control(secs(9), &ctl::Request::Recent { skip: 2 })
    else {
        panic!("the last lookups");
    };
    let outcomes: Vec<_> = rows.iter().map(|row| row.outcome).collect();
    assert_eq!(outcomes, [ctl::Outcome::Paused, ctl::Outcome::Failed]);
}

#[test]
fn the_next_deadline_is_the_first_of_any_kind() {
    let mut sim = Sim::new();
    let _: u16 = sim.forwarded(secs(10), 10, 1, "slow.example");
    assert_eq!(sim.front.next_deadline(), Some(secs(10) + ANSWER_WAIT));
    // a connection that has two seconds to say something comes first
    let _: Vec<Sent> = sim.handle(
        secs(11),
        Input::TcpOpened {
            connection: 0,
            device: peer(10).device,
            interface: 0,
        },
    );
    assert_eq!(sim.front.next_deadline(), Some(secs(11) + TCP_FIRST_QUERY));
    // once it has, the lookup does
    let asked = framed(&query(1, "ads.example.com", A));
    let _: Vec<Sent> = sim.handle(
        secs(12),
        Input::TcpFromDevice {
            connection: 0,
            bytes: &asked,
        },
    );
    assert_eq!(sim.front.next_deadline(), Some(secs(10) + ANSWER_WAIT));
    let _: Vec<Sent> = sim.handle(secs(15), Input::Tick);
    assert_eq!(sim.front.next_deadline(), Some(secs(12) + TCP_IDLE));
}

#[test]
fn the_rules_in_force_are_those_of_the_moment() {
    let mut sim = Sim::new();
    let upstream = sim.forwarded(secs(1), 10, 1, "shop.example.org");
    // a new index arrives while the lookup waits: its answer is checked
    // against the new one
    sim.world = World::with("||cdn.example.net^\n", "");
    let sent = sim.reply(
        secs(2),
        answer(upstream, "shop.example.org", A, &["cdn.example.net"]),
    );
    assert_eq!(
        sent,
        [Sent::ToDevice(
            0,
            peer(10),
            blocked_a(1, "shop.example.org")
        )]
    );
    // what the old index blocked is passed on now
    let _: u16 = sim.forwarded(secs(3), 10, 2, "tracker.net");

    // with no index at all, only the user's rules decide
    let world = World::new();
    let policy = Policy {
        index: None,
        ..world.policy()
    };
    let mut front = Front::new(ALL, 1);
    let mut net = Net::default();
    let mut packet = query(5, "tracker.net", A);
    front.handle(
        secs(1),
        Input::Query {
            listener: 0,
            from: peer(10),
            packet: &mut packet,
        },
        &policy,
        &mut net,
    );
    assert!(matches!(net.sent.as_slice(), [Sent::ToResolver(..)]));
    let mut packet = query(6, "mine.example", A);
    front.handle(
        secs(1),
        Input::Query {
            listener: 0,
            from: peer(10),
            packet: &mut packet,
        },
        &policy,
        &mut net,
    );
    assert!(matches!(
        net.sent.as_slice(),
        [Sent::ToResolver(..), Sent::ToDevice(..)]
    ));
}

#[test]
fn each_listener_has_its_own_resolver() {
    let mut sim = Sim::new();
    let mut packet = query(1, "example.org", A);
    let sent = sim.handle(
        secs(1),
        Input::Query {
            listener: 5,
            from: peer(10),
            packet: &mut packet,
        },
    );
    let [Sent::ToResolver(5, passed)] = sent.as_slice() else {
        panic!("{sent:?}")
    };
    let upstream = id_and_rest(passed).0;
    // its answer comes back on the same listener, and leaves from it
    let mut back = answer(upstream, "example.org", A, &[]);
    let sent = sim.handle(
        secs(1),
        Input::Answer {
            listener: 5,
            packet: &mut back,
        },
    );
    assert_eq!(
        sent,
        [Sent::ToDevice(
            5,
            peer(10),
            answer(1, "example.org", A, &[])
        )]
    );
}

#[test]
fn tcp_is_a_relay_with_the_filter_in_the_middle() {
    let mut sim = Sim::new();
    let device = peer(10).device;
    assert_eq!(
        sim.handle(
            secs(1),
            Input::TcpOpened {
                connection: 3,
                device,
                interface: 0,
            }
        ),
        []
    );

    // a blocked name is answered on the spot, however the bytes are cut
    let blocked = framed(&query(1, "ads.example.com", A));
    let (start, end) = blocked.split_at(9);
    assert_eq!(
        sim.handle(
            secs(1),
            Input::TcpFromDevice {
                connection: 3,
                bytes: start
            }
        ),
        []
    );
    let sent = sim.handle(
        secs(1),
        Input::TcpFromDevice {
            connection: 3,
            bytes: end,
        },
    );
    assert_eq!(
        sent,
        [Sent::TcpToDevice(
            3,
            framed(&blocked_a(1, "ads.example.com"))
        )]
    );

    // anything else goes to the resolver as it came, ID and all; two
    // queries in one piece are two messages
    let first = framed(&query(2, "example.org", A));
    let second = framed(&query(3, "shop.example.org", A));
    let both = [first.clone(), second.clone()].concat();
    let sent = sim.handle(
        secs(2),
        Input::TcpFromDevice {
            connection: 3,
            bytes: &both,
        },
    );
    assert_eq!(
        sent,
        [
            Sent::TcpToResolver(3, first),
            Sent::TcpToResolver(3, second)
        ]
    );
    assert_eq!(sim.front.in_flight(), 0);

    // the resolver's answers go back as they came, unless a target is blocked
    let fine = framed(&answer(2, "example.org", A, &[]));
    let cloaked = framed(&answer(3, "shop.example.org", A, &["x.tracker.net"]));
    let byte_by_byte: Vec<Vec<Sent>> = [fine.clone(), cloaked]
        .concat()
        .iter()
        .map(|octet| {
            sim.handle(
                secs(3),
                Input::TcpFromResolver {
                    connection: 3,
                    bytes: &[*octet],
                },
            )
        })
        .filter(|sent| !sent.is_empty())
        .collect();
    let mut plain_block = blocked_a(3, "shop.example.org");
    // made from the answer alone: whether the query had an OPT record is not known
    plain_block.truncate(plain_block.len() - 17);
    plain_block[11] = 0;
    assert_eq!(
        byte_by_byte,
        [
            std::vec![Sent::TcpToDevice(3, fine)],
            std::vec![Sent::TcpToDevice(3, framed(&plain_block))]
        ]
    );
    assert_eq!(
        sim.recent(),
        [
            ("ads.example.com".into(), Outcome::Blocked),
            ("example.org".into(), Outcome::Forwarded),
            ("shop.example.org".into(), Outcome::Blocked),
        ]
    );
    assert_eq!(sim.front.dropped(), Dropped::default());
}

#[test]
fn tcp_connections_that_break_a_rule_are_cut() {
    let device = peer(10).device;
    let cut = |bytes: &[u8], from_resolver: bool| {
        let mut sim = Sim::new();
        let _: Vec<Sent> = sim.handle(
            secs(1),
            Input::TcpOpened {
                connection: 0,
                device,
                interface: 0,
            },
        );
        let input = if from_resolver {
            Input::TcpFromResolver {
                connection: 0,
                bytes,
            }
        } else {
            Input::TcpFromDevice {
                connection: 0,
                bytes,
            }
        };
        let sent = sim.handle(secs(1), input);
        (sent, sim.front.dropped().tcp_cut)
    };
    // a length longer than a query may be, and one shorter than a header
    let too_long = u16::try_from(TCP_QUERY_MAX + 1).unwrap().to_be_bytes();
    assert_eq!(cut(&too_long, false), (std::vec![Sent::TcpClose(0)], 1));
    assert_eq!(cut(&[0, 11], false), (std::vec![Sent::TcpClose(0)], 1));
    // the longest query there may be is read to its end
    let longest = u16::try_from(TCP_QUERY_MAX).unwrap().to_be_bytes();
    assert_eq!(cut(&longest, false), (std::vec![], 0));
    // a response where a query should be, and bytes that are neither
    assert_eq!(
        cut(&framed(&answer(1, "example.org", A, &[])), false),
        (std::vec![Sent::TcpClose(0)], 1)
    );
    assert_eq!(cut(&framed(&[0xFF; 11]), false).0, [Sent::TcpClose(0)]);
    // another opcode gets its header, with a length in front, and the
    // connection stays
    let mut update = query(0x0102, "example.org", A);
    update[2] = 0x28;
    assert_eq!(
        cut(&framed(&update), false),
        (
            std::vec![Sent::TcpToDevice(
                0,
                std::vec![0, 12, 1, 2, 0xA8, 4, 0, 0, 0, 0, 0, 0, 0, 0]
            )],
            0
        )
    );
    // from the resolver: an answer too long to hold, and one that is no answer
    let too_long = u16::try_from(TCP_ANSWER_MAX + 1).unwrap().to_be_bytes();
    assert_eq!(cut(&too_long, true), (std::vec![Sent::TcpClose(0)], 1));
    assert_eq!(
        cut(&framed(&query(1, "example.org", A)), true).0,
        [Sent::TcpClose(0)]
    );

    // bytes for a connection that is not open
    let mut sim = Sim::new();
    assert_eq!(
        sim.handle(
            secs(1),
            Input::TcpFromDevice {
                connection: 9,
                bytes: &[0]
            }
        ),
        [Sent::TcpClose(9)]
    );
    assert_eq!(sim.handle(secs(1), Input::TcpClosed { connection: 9 }), []);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one connection's life after another, each step with its effects"
)]
fn tcp_connections_are_capped_and_timed() {
    let mut sim = Sim::new();
    let device = peer(10).device;
    // four for one device, and no fifth
    for connection in 0..u8::try_from(TCP_PER_DEVICE).unwrap() {
        assert_eq!(
            sim.handle(
                secs(1),
                Input::TcpOpened {
                    connection,
                    device,
                    interface: 0
                }
            ),
            []
        );
    }
    assert_eq!(
        sim.handle(
            secs(1),
            Input::TcpOpened {
                connection: 4,
                device,
                interface: 0,
            }
        ),
        [Sent::TcpClose(4)]
    );
    // a number in use ends what was open under it, and one past the last
    assert_eq!(
        sim.handle(
            secs(1),
            Input::TcpOpened {
                connection: 0,
                device: peer(11).device,
                interface: 0,
            }
        ),
        [Sent::TcpClose(0)]
    );
    let past = u8::try_from(TCP_CONNECTIONS).unwrap();
    assert_eq!(
        sim.handle(
            secs(1),
            Input::TcpOpened {
                connection: past,
                device: peer(11).device,
                interface: 0,
            }
        ),
        [Sent::TcpClose(past)]
    );
    assert_eq!(sim.front.dropped().tcp_cut, 3);
    assert_eq!(
        sim.handle(
            secs(1),
            Input::TcpOpened {
                connection: 0,
                device,
                interface: 0,
            }
        ),
        []
    );
    // one closed makes room for one more
    assert_eq!(sim.handle(secs(1), Input::TcpClosed { connection: 2 }), []);
    assert_eq!(
        sim.handle(
            secs(1),
            Input::TcpOpened {
                connection: 2,
                device,
                interface: 0,
            }
        ),
        []
    );

    // two seconds to send a first query: one that does keeps its connection
    assert_eq!(sim.front.next_deadline(), Some(secs(1) + TCP_FIRST_QUERY));
    let asked = framed(&query(1, "ads.example.com", A));
    assert_eq!(
        sim.handle(
            secs(2),
            Input::TcpFromDevice {
                connection: 1,
                bytes: &asked
            }
        )
        .len(),
        1
    );
    // half a query is not a query
    assert_eq!(
        sim.handle(
            secs(2),
            Input::TcpFromDevice {
                connection: 3,
                bytes: &asked[..5]
            }
        ),
        []
    );
    let closed = sim.handle(secs(3), Input::Tick);
    assert_eq!(
        closed,
        [Sent::TcpClose(0), Sent::TcpClose(2), Sent::TcpClose(3)]
    );
    // and the one that asked is closed ten seconds after its last message
    assert_eq!(sim.front.next_deadline(), Some(secs(2) + TCP_IDLE));
    assert_eq!(sim.handle(secs(11), Input::Tick), []);
    assert_eq!(sim.handle(secs(12), Input::Tick), [Sent::TcpClose(1)]);
    assert_eq!(sim.front.next_deadline(), None);
    assert_eq!(sim.front.dropped().tcp_cut, 7);
}

#[test]
fn what_the_system_will_not_send_is_counted_and_a_tcp_side_not_taking_is_cut() {
    let mut sim = Sim::new();
    sim.net.refusing = true;
    // a blocked name's answer, a refusal's header and a lookup passed on:
    // each datagram the system will not send is counted once
    assert_eq!(sim.ask(secs(1), 10, 1, "ads.example.com", A), []);
    let mut refused = query(2, "example.org", A);
    refused[2] = 0x28;
    let _: Vec<Sent> = sim.handle(
        secs(1),
        Input::Query {
            listener: 0,
            from: peer(10),
            packet: &mut refused,
        },
    );
    assert_eq!(sim.ask(secs(1), 10, 3, "example.org", A), []);
    assert_eq!(sim.front.dropped().unsent, 3);
    // the lookup the resolver did not take waits for its deadline, as one
    // it does not answer, and then it is a failure
    assert_eq!(sim.front.in_flight(), 1);
    let _: Vec<Sent> = sim.handle(secs(1) + ANSWER_WAIT, Input::Tick);
    assert_eq!(sim.front.in_flight(), 0);
    assert_eq!(sim.recent().last().map(|row| row.1), Some(Outcome::Failed));

    // an answer the system will not hand the device
    sim.net.refusing = false;
    let upstream = sim.forwarded(secs(10), 10, 4, "example.org");
    sim.net.refusing = true;
    let _: Vec<Sent> = sim.reply(secs(10), answer(upstream, "example.org", A, &[]));
    assert_eq!(sim.front.dropped().unsent, 4);
    assert_eq!(sim.front.in_flight(), 0);

    // TCP: a side that does not take what is written to it is cut, on
    // the device's side and on the resolver's
    let device = peer(10).device;
    for (name, side) in [("tracker.net", "device"), ("example.org", "resolver")] {
        sim.net.refusing = false;
        let _: Vec<Sent> = sim.handle(
            secs(20),
            Input::TcpOpened {
                connection: 3,
                device,
                interface: 0,
            },
        );
        sim.net.refusing = true;
        let before = sim.front.dropped().tcp_cut;
        let sent = sim.handle(
            secs(20),
            Input::TcpFromDevice {
                connection: 3,
                bytes: &framed(&query(5, name, A)),
            },
        );
        assert_eq!(sent, [Sent::TcpClose(3)], "{side}");
        assert_eq!(sim.front.dropped().tcp_cut, before + 1, "{side}");
    }
    // and an answer from the resolver the device does not take
    sim.net.refusing = false;
    let _: Vec<Sent> = sim.handle(
        secs(30),
        Input::TcpOpened {
            connection: 4,
            device,
            interface: 0,
        },
    );
    sim.net.refusing = true;
    let sent = sim.handle(
        secs(30),
        Input::TcpFromResolver {
            connection: 4,
            bytes: &framed(&answer(5, "example.org", A, &[])),
        },
    );
    assert_eq!(sent, [Sent::TcpClose(4)]);
    // a refusal's header over TCP, not taken
    let _: Vec<Sent> = sim.handle(
        secs(31),
        Input::TcpOpened {
            connection: 5,
            device,
            interface: 0,
        },
    );
    let mut refused = query(6, "example.org", A);
    refused[2] = 0x28;
    let sent = sim.handle(
        secs(31),
        Input::TcpFromDevice {
            connection: 5,
            bytes: &framed(&refused),
        },
    );
    assert_eq!(sent, [Sent::TcpClose(5)]);
    assert_eq!(sim.front.dropped().tcp_cut, 4);

    // the router's side reads it all in the status, with the index set aside
    sim.front.set_quarantined(Some(0xABCD));
    let Some(ctl::Response::Status(status)) = sim.control(secs(40), &ctl::Request::Ping) else {
        panic!("a ping is answered with the status");
    };
    assert_eq!(status.dropped, sim.front.dropped());
    assert_eq!(
        (
            status.dropped.unsent,
            status.dropped.tcp_cut,
            status.dropped.unreadable
        ),
        (4, 4, 2)
    );
    assert_eq!(status.quarantined, Some(0xABCD));
}

#[test]
fn the_five_minutes_the_routers_side_is_told() {
    let mut sim = Sim::new();
    let _: Vec<Sent> = sim.ask(secs(10), 10, 1, "ads.example.com", A);
    let _: Vec<Sent> = sim.ask(secs(10), 11, 2, "tracker.net", AAAA);
    let upstream = sim.forwarded(secs(10), 10, 3, "example.org");
    let _: Vec<Sent> = sim.reply(millis(10_020), answer(upstream, "example.org", A, &[]));
    // every one since the start, the lookups in the first
    let five = |sim: &mut Sim, at| match sim.control(secs(at), &ctl::Request::FiveMinutes) {
        Some(ctl::Response::FiveMinutes {
            now_secs,
            secs: length,
            first,
            counts,
        }) => (now_secs, length, first, counts),
        other => panic!("{other:?}"),
    };
    let counted = |asked, blocked| ctl::FiveMinutes { asked, blocked };
    assert_eq!(five(&mut sim, 70), (70, 300, 0, std::vec![counted(3, 2)]));
    // half an hour on, with nothing asked since: the ones after, empty
    let (_, _, first, counts) = five(&mut sim, 1810);
    assert_eq!(first, 0);
    assert_eq!(counts.len(), 7);
    assert_eq!(counts[0], counted(3, 2));
    assert!(counts[1..].iter().all(|slot| *slot == counted(0, 0)));
}

#[test]
fn what_the_routers_side_is_told() {
    let mut sim = Sim::new();
    let _: Vec<Sent> = sim.ask(secs(10), 10, 1, "ads.example.com", A);
    let _: Vec<Sent> = sim.ask(secs(10), 11, 2, "tracker.net", AAAA);
    let upstream = sim.forwarded(secs(10), 10, 3, "example.org");
    let _: Vec<Sent> = sim.reply(millis(10_020), answer(upstream, "example.org", A, &[]));
    let _: u16 = sim.forwarded(secs(10), 10, 4, "waiting.example");

    let Some(ctl::Response::Status(status)) = sim.control(secs(70), &ctl::Request::Ping) else {
        panic!("a ping is answered with the status");
    };
    let index = Index::validate(&sim.world.index).unwrap();
    assert_eq!(status.uptime_secs, 70);
    assert_eq!(status.index, Some(index.checksum()));
    assert_eq!((status.entries, status.lists), (index.header().rules, 2));
    assert_eq!(
        (
            status.asked,
            status.blocked,
            status.in_flight,
            status.paused_secs
        ),
        (3, 2, 1, 0)
    );

    let Some(ctl::Response::Hours { now_secs, hours }) =
        sim.control(secs(70), &ctl::Request::Hours)
    else {
        panic!("the hours");
    };
    assert_eq!((now_secs, hours.len()), (70, 1));
    assert_eq!(
        (hours[0].asked, hours[0].blocked, hours[0].forwarded),
        (3, 2, 1)
    );
    // tracker.net is in both lists, ads.example.com in the first
    assert_eq!(hours[0].by_list, [(0, 2), (1, 1)]);

    let top = |sim: &mut Sim, which| match sim.control(secs(70), &ctl::Request::Top(which)) {
        Some(ctl::Response::Top(mut entries)) => {
            entries.sort_by(|one, other| one.key.cmp(&other.key));
            entries
        }
        other => panic!("{other:?}"),
    };
    let blocked = top(&mut sim, ctl::TopList::BlockedNames);
    assert_eq!(
        blocked
            .iter()
            .map(|entry| entry.key.as_slice())
            .collect::<Vec<_>>(),
        [b"ads.example.com".as_slice(), b"tracker.net"]
    );
    assert_eq!(
        top(&mut sim, ctl::TopList::AllowedNames)[0].key,
        b"example.org"
    );
    let devices = top(&mut sim, ctl::TopList::Devices);
    assert_eq!(
        (
            devices[0].key.as_slice(),
            devices[0].count,
            devices[0].extra
        ),
        (&peer(10).device[..], 2, 1)
    );

    let Some(ctl::Response::Recent { rows, more }) =
        sim.control(secs(70), &ctl::Request::Recent { skip: 1 })
    else {
        panic!("the last lookups");
    };
    assert_eq!((rows.len(), more), (2, ctl::Flag::Off));
    assert_eq!(
        (rows[0].name.as_slice(), rows[0].kind, rows[0].outcome),
        (b"tracker.net".as_slice(), 28, ctl::Outcome::Blocked)
    );
    assert_eq!(
        (rows[1].outcome, rows[1].took_micros, rows[1].at_secs),
        (ctl::Outcome::Forwarded, 20_000, 10)
    );

    // loading an index and reading the settings are for whoever holds the files
    assert_eq!(
        sim.control(secs(70), &ctl::Request::Load { checksum: 1 }),
        None
    );
    assert_eq!(sim.control(secs(70), &ctl::Request::Reload), None);

    assert_eq!(
        sim.control(secs(70), &ctl::Request::Clear),
        Some(ctl::Response::Done)
    );
    assert_eq!(sim.recent(), []);
    assert_eq!(
        sim.front.stats().top(Top::BlockedNames, secs(70)).count(),
        0
    );
    assert_eq!(sim.front.stats().totals().asked, 3);
}

#[test]
#[cfg_attr(
    miri,
    ignore = "thousands of lookups recorded: minutes under an interpreter, and the same code as the tests beside it"
)]
fn a_page_of_the_last_lookups_and_whether_there_is_more() {
    let mut sim = Sim::new();
    for number in 0..1200_u16 {
        let _: Vec<Sent> = sim.ask(secs(1), 10, number, "ads.example.com", A);
    }
    let page = |sim: &mut Sim, skip| match sim.control(secs(2), &ctl::Request::Recent { skip }) {
        Some(ctl::Response::Recent { rows, more }) => (rows.len(), more),
        other => panic!("{other:?}"),
    };
    assert_eq!(page(&mut sim, 0), (500, ctl::Flag::On));
    assert_eq!(page(&mut sim, 500), (500, ctl::Flag::On));
    assert_eq!(page(&mut sim, 1000), (200, ctl::Flag::Off));
    assert_eq!(page(&mut sim, 700), (500, ctl::Flag::Off));
    assert_eq!(page(&mut sim, 1200), (0, ctl::Flag::Off));
    assert_eq!(page(&mut sim, u32::MAX), (0, ctl::Flag::Off));
}

#[test]
fn check_a_name() {
    let mut sim = Sim::new();
    let explain = |sim: &mut Sim, name: &str, kind| {
        let request = ctl::Request::Explain {
            name: name.as_bytes().to_vec(),
            kind,
            whom: ctl::Whom::Everyone,
        };
        match sim.control(secs(5), &request) {
            Some(ctl::Response::Explained(explained)) => {
                let lists: Vec<String> = explained
                    .lists
                    .iter()
                    .map(|list| String::from_utf8(list.clone()).unwrap())
                    .collect();
                format!(
                    "{:?} {:?} {:?} {} {:?}",
                    explained.verdict, explained.cause, lists, explained.labels, explained.action
                )
            }
            other => format!("{other:?}"),
        }
    };
    assert_eq!(
        explain(&mut sim, "X.Tracker.net.", A),
        "Blocked Lists [\"ads\", \"malware\"] 2 Answer"
    );
    assert_eq!(
        explain(&mut sim, "ads.example.com", AAAA),
        "Blocked Lists [\"ads\"] 3 Answer"
    );
    assert_eq!(
        explain(&mut sim, "www.mine.example", A),
        "Blocked OwnRule [] 2 Answer"
    );
    assert_eq!(
        explain(&mut sim, "example.org", A),
        "Unlisted None [] 0 ForwardAndScreen"
    );
    assert_eq!(
        explain(&mut sim, "mask.icloud.com", A),
        "Special None [] 0 Answer"
    );
    assert_eq!(explain(&mut sim, "a..b", A), "Some(Refused(BadName))");
    // asking changes nothing: no lookup is counted
    assert_eq!(sim.front.stats().totals().asked, 0);
    // while paused, that is what it says
    let _: Option<ctl::Response> = sim.control(secs(5), &ctl::Request::Pause { seconds: 60 });
    assert_eq!(
        explain(&mut sim, "tracker.net", A),
        "Paused None [] 0 Forward"
    );
}

#[test]
#[cfg_attr(
    miri,
    ignore = "thousands of lookups recorded: minutes under an interpreter, and the same code as the tests beside it"
)]
fn what_the_front_holds_is_what_it_started_with() {
    let mut sim = Sim::new();
    let at_start = sim.front.heap_bytes();
    // the budget: 1.5 MB of its own with the statistics on, and
    // most of this is never touched on a quiet network
    assert!(at_start < 1_500_000, "{at_start} bytes");
    for round in 0..3_u64 {
        for number in 0..2000_u16 {
            let name = format!("n{number}.example");
            let device = u8::try_from(number % 200).unwrap();
            let _: Vec<Sent> = sim.ask(secs(round * 10), device, number, &name, A);
        }
        let _: Vec<Sent> = sim.handle(secs(round * 10 + 6), Input::Tick);
    }
    assert_eq!(sim.front.heap_bytes(), at_start);
    assert_eq!(sim.front.in_flight(), 0);
    assert!(format!("{:?}", sim.front).contains("in_flight: 0"));
    // with the statistics off, less
    let mut quiet = Front::new(
        Levels {
            hourly: Keep::Off,
            names: Keep::Off,
            recent: Keep::Off,
        },
        1,
    );
    assert!(quiet.heap_bytes() < at_start);
    quiet.set_levels(ALL);
    assert_eq!(quiet.heap_bytes(), at_start);
}

/// One step of a generated run.
#[derive(Clone, Debug)]
enum Step {
    /// A device asks for one of a few names.
    Ask { device: u8, name: u8 },
    /// The resolver answers the lookup that was passed on `back` steps ago,
    /// rightly or under the wrong name.
    Answer { back: usize, right: bool },
    /// The last datagram the resolver sent arrives a second time.
    Again,
    /// Time passes.
    Wait(u64),
}

fn any_step() -> impl Strategy<Value = Step> {
    prop_oneof![
        5 => (0_u8..4, 0_u8..6).prop_map(|(device, name)| Step::Ask { device, name }),
        4 => (0_usize..6, proptest::bool::weighted(0.9))
            .prop_map(|(back, right)| Step::Answer { back, right }),
        1 => Just(Step::Again),
        2 => (0_u64..3000).prop_map(Step::Wait),
    ]
}

proptest! {
    /// Fuzzed sequences of events: whatever the order of
    /// queries, answers, repeats and waits, every query gets at most one
    /// answer, it goes to the device that asked, nothing is answered that
    /// was not asked, and the tables stay within their bounds.
    #[test]
    fn every_query_gets_at_most_one_answer(steps in proptest::collection::vec(any_step(), 0..120)) {
        const NAMES: [&str; 6] =
            ["ads.example.com", "tracker.net", "example.org", "shop.example.org", "mine.example", "a.b.c"];
        let mut sim = Sim::new();
        let at_start = sim.front.heap_bytes();
        let mut now = Duration::ZERO;
        // every query has an ID of its own here, so an answer names its
        // query: those not answered yet, and who sent them
        let mut open: std::collections::BTreeMap<u16, u8> = std::collections::BTreeMap::new();
        // what was passed on and may still wait: the resolver's ID, and the name
        let mut passed: Vec<(u16, &str)> = Vec::new();
        let mut last_answer: Option<Vec<u8>> = None;
        let mut asked = 0_u16;
        for step in steps {
            let sent = match step {
                Step::Ask { device, name } => {
                    asked += 1;
                    let name = NAMES[usize::from(name)];
                    let _: Option<u8> = open.insert(asked, device);
                    let sent = sim.ask(now, device, asked, name, A);
                    if let [Sent::ToResolver(0, packet)] = sent.as_slice() {
                        passed.push((id_and_rest(packet).0, name));
                    }
                    sent
                }
                Step::Answer { back, right } => {
                    let Some(at) = passed.len().checked_sub(back + 1) else { continue };
                    // a wrong answer leaves the lookup waiting for the right one
                    let (upstream, name) = if right { passed.remove(at) } else { passed[at] };
                    let name = if right { name } else { "wrong.example" };
                    let packet = answer(upstream, name, A, &["x.tracker.net"]);
                    last_answer = Some(packet.clone());
                    sim.reply(now, packet)
                }
                Step::Again => match last_answer.clone() {
                    Some(packet) => {
                        let sent = sim.reply(now, packet);
                        prop_assert_eq!(&sent, &std::vec![], "an answer was taken twice");
                        sent
                    }
                    None => continue,
                },
                Step::Wait(milliseconds) => {
                    now += millis(milliseconds);
                    sim.handle(now, Input::Tick)
                }
            };
            prop_assert!(sent.len() <= 1, "{:?}", sent);
            for one in &sent {
                match one {
                    Sent::ToDevice(0, to, packet) => {
                        let device = open.remove(&id_and_rest(packet).0);
                        prop_assert_eq!(device.map(peer), Some(*to), "answered twice, or the wrong device");
                    }
                    Sent::ToResolver(0, _) => {}
                    other => prop_assert!(false, "{:?} was never asked for", other),
                }
            }
            prop_assert!(sim.front.in_flight() <= passed.len());
            prop_assert_eq!(sim.front.heap_bytes(), at_start);
            // a deadline is ahead for as long as something waits
            prop_assert_eq!(sim.front.next_deadline().is_some(), sim.front.in_flight() > 0);
            if let Some(deadline) = sim.front.next_deadline() {
                prop_assert!(deadline > now && deadline <= now + ANSWER_WAIT);
            }
        }
        // long after the last event, nothing waits and every lookup is accounted for
        let _: Vec<Sent> = sim.handle(now + secs(60), Input::Tick);
        prop_assert_eq!(sim.front.in_flight(), 0);
        let totals = sim.front.stats().totals();
        let dropped = sim.front.dropped();
        prop_assert_eq!(totals.asked + dropped.over_a_cap, u64::from(asked));
    }

    /// Whatever bytes arrive, as a query, as an answer or over TCP, the
    /// front returns, sends a device no more than it was sent for a packet
    /// it could not read, and holds what it held.
    #[test]
    fn any_bytes_from_anywhere(
        packets in proptest::collection::vec((0_u8..5, proptest::collection::vec(any::<u8>(), 0..80)), 0..40),
    ) {
        let mut sim = Sim::new();
        let at_start = sim.front.heap_bytes();
        let _: Vec<Sent> = sim.handle(secs(1), Input::TcpOpened { connection: 0, device: peer(9).device, interface: 0 });
        for (how, mut bytes) in packets {
            let len = bytes.len();
            let sent = match how {
                0 | 1 => {
                    // some of them are real queries with a few octets changed
                    if how == 1 {
                        let mut real = query(7, "ads.example.com", A);
                        for (at, octet) in bytes.iter().enumerate().take(3) {
                            let place = (usize::from(*octet) + at * 7) % real.len();
                            real[place] ^= octet;
                        }
                        bytes = real;
                    }
                    sim.handle(secs(1), Input::Query { listener: 0, from: peer(9), packet: &mut bytes })
                }
                2 => sim.handle(secs(1), Input::Answer { listener: 0, packet: &mut bytes }),
                3 => sim.handle(secs(1), Input::TcpFromDevice { connection: 0, bytes: &bytes }),
                _ => sim.handle(secs(1), Input::TcpFromResolver { connection: 0, bytes: &bytes }),
            };
            if how == 0 {
                for one in &sent {
                    if let Sent::ToDevice(_, _, packet) = one {
                        prop_assert!(packet.len() <= len.max(12) || packet.len() <= 512);
                    }
                }
            }
            prop_assert!(sim.front.in_flight() <= IN_FLIGHT);
            prop_assert_eq!(sim.front.heap_bytes(), at_start);
        }
    }
}
