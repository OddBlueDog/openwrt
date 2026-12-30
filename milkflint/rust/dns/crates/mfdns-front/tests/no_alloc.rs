//! No lookup allocates.
//!
//! What the front holds is allocated when it starts. This program counts
//! every allocation its own thread makes and fails if any lookup, of any
//! kind the front knows, makes one: answered here, passed on and answered,
//! turned into a block by a CNAME target, never answered, refused, over a
//! cap, or carried over TCP. The crates under the front that a lookup goes
//! through (wire, index, policy) cannot allocate at all: they are built
//! without an allocator.
//!
//! A program of its own, because the allocator is the whole program's.

#![cfg(test)]
#![expect(
    unsafe_code,
    reason = "an allocator can only be written with it: this one counts and hands on to the system's"
)]
#![expect(
    clippy::arithmetic_side_effects,
    reason = "the test adds up times and counts it made up itself"
)]

#[path = "../src/tests/support.rs"]
mod support;

use core::time::Duration;

use mfdns_front::{ANSWER_WAIT, Delivery, Effects, Front, IN_FLIGHT_PER_DEVICE, Input, Peer};
use mfdns_index::ListSet;
use mfdns_policy::{AppDomain, Client, Policy, Profile, Subnet, Switch};
use mfdns_wire::set_id;
use proptest as _;
use support::{A, ALL, World, answer, framed, id_and_rest, peer, query, secs};
use {mfdns_ctl as _, mfdns_stats as _};

// the allocator is shared with mfdns-sys's test of the system calls
#[path = "../../mfdns-sys/tests/support/counting.rs"]
mod counting;

use counting::allocations;

/// A network that keeps nothing but the last packet for the resolver and a
/// count of each kind of thing it was asked to do.
#[derive(Default)]
struct Net {
    to_device: u64,
    to_resolver: u64,
    tcp_to_device: u64,
    tcp_to_resolver: u64,
    tcp_closed: u64,
    /// The ID the last query was passed on under.
    passed_as: u16,
}

impl Effects for Net {
    fn to_device(&mut self, _: u8, _: &Peer, _: &[u8]) -> Delivery {
        self.to_device += 1;
        Delivery::Taken
    }

    fn to_resolver(&mut self, _: u8, packet: &[u8]) -> Delivery {
        self.to_resolver += 1;
        self.passed_as = id_and_rest(packet).0;
        Delivery::Taken
    }

    fn tcp_to_device(&mut self, _: u8, _: &[u8]) -> Delivery {
        self.tcp_to_device += 1;
        Delivery::Taken
    }

    fn tcp_to_resolver(&mut self, _: u8, _: &[u8]) -> Delivery {
        self.tcp_to_resolver += 1;
        Delivery::Taken
    }

    fn tcp_close(&mut self, _: u8) {
        self.tcp_closed += 1;
    }
}

#[test]
fn the_counter_counts() {
    let before = allocations();
    let boxed = Box::new(7_u8);
    assert_eq!(allocations(), before + 1);
    drop(boxed);
}

/// One packet of each kind, made before the count starts and sent again
/// and again under other IDs.
struct Packets {
    blocked: Vec<u8>,
    own: Vec<u8>,
    special: Vec<u8>,
    refused: Vec<u8>,
    plain: Vec<u8>,
    plain_answer: Vec<u8>,
    cloaked: Vec<u8>,
    cloaked_answer: Vec<u8>,
    never: Vec<u8>,
    over_tcp: Vec<u8>,
    back_over_tcp: Vec<u8>,
}

impl Packets {
    fn new() -> Self {
        let blocked = query(1, "x.ads.example.com", A);
        let plain = query(1, "www.example.org", A);
        let plain_answer = answer(1, "www.example.org", A, &["cdn.example.net"]);
        let cloaked_answer = answer(
            1,
            "shop.example.org",
            A,
            &["cdn.example.net", "x.tracker.net"],
        );
        // another opcode than a query's
        let mut refused = plain.clone();
        refused[2] = 0x28;
        Self {
            own: query(1, "www.mine.example", A),
            special: query(1, "mask.icloud.com", A),
            refused,
            cloaked: query(1, "shop.example.org", A),
            never: query(1, "slow.example", A),
            over_tcp: [framed(&blocked), framed(&plain)].concat(),
            back_over_tcp: [framed(&plain_answer), framed(&cloaked_answer)].concat(),
            blocked,
            plain,
            plain_answer,
            cloaked_answer,
        }
    }
}

/// A front with all its statistics on, its rules and its network.
struct Run<'a> {
    front: Front,
    net: Net,
    policy: Policy<'a>,
}

impl Run<'_> {
    /// Hands `bytes` to the front under `id`: as a query from device
    /// `from`, or as an answer from the resolver, whichever it is.
    fn send(&mut self, at: Duration, from: u8, bytes: &[u8], id: u16) {
        let mut buffer = [0_u8; 512];
        let packet = &mut buffer[..bytes.len()];
        packet.copy_from_slice(bytes);
        set_id(packet, id);
        let input = if bytes[2] & 0x80 == 0 {
            Input::Query {
                listener: 0,
                from: peer(from),
                packet,
            }
        } else {
            Input::Answer {
                listener: 0,
                packet,
            }
        };
        self.front.handle(at, input, &self.policy, &mut self.net);
    }

    fn handle(&mut self, at: Duration, input: Input<'_>) {
        self.front.handle(at, input, &self.policy, &mut self.net);
    }

    /// Every kind of lookup once, from one device.
    fn round(&mut self, round: u16, packets: &Packets) {
        let now = secs(u64::from(round) * 7);
        // another device each round: the tables of names and of devices
        // fill, turn over and start again
        let device = u8::try_from(round % 200).unwrap();
        self.send(now, device, &packets.blocked, round);
        self.send(now, device, &packets.own, round);
        self.send(now, device, &packets.special, round);
        self.send(now, device, &packets.refused, round);
        self.send(now, device, &packets.plain, round);
        self.send(now, device, &packets.plain_answer, self.net.passed_as);
        self.send(now, device, &packets.cloaked, round);
        self.send(now, device, &packets.cloaked_answer, self.net.passed_as);
        // an answer to nothing, and one device asking for more than its share
        self.send(now, device, &packets.plain_answer, round);
        for _ in 0..=IN_FLIGHT_PER_DEVICE {
            self.send(now, device, &packets.never, round);
        }
        // over TCP: a blocked name and one passed on, then their answers
        let connection = u8::try_from(round % 32).unwrap();
        self.handle(
            now,
            Input::TcpOpened {
                connection,
                device: peer(device).device,
                interface: 0,
            },
        );
        self.handle(
            now,
            Input::TcpFromDevice {
                connection,
                bytes: &packets.over_tcp,
            },
        );
        self.handle(
            now,
            Input::TcpFromResolver {
                connection,
                bytes: &packets.back_over_tcp,
            },
        );
        if round.is_multiple_of(2) {
            self.handle(now, Input::TcpClosed { connection });
        }
        // the lookups nobody answered are given up on; a connection left
        // open is closed, a few rounds on, for saying nothing more
        self.handle(now + ANSWER_WAIT, Input::Tick);
        assert_eq!(self.front.in_flight(), 0);
    }
}

#[test]
#[cfg_attr(
    miri,
    ignore = "thousands of lookups recorded: minutes under an interpreter, and the same code as the tests beside it"
)]
fn no_lookup_allocates() {
    check_allocations(&World::new());
    // Exercise the exact table on both paths. An A-only wildcard blocks
    // one name. An AAAA-only exception must not unblock the A query.
    let world = World::with(
        "||*.ads.example.com^$dnstype=A\n||tracker.net^\n",
        "@@||ads.example.com^$dnstype=AAAA\n||tracker.net^\n",
    );
    check_allocations(&world);
}

fn check_allocations(world: &World) {
    const ROUNDS: u16 = 3000;
    let mut packets = Packets::new();
    // The UDP lookup now has a literal dot as its first label. Exercise
    // the escaped statistics path as well as the ordinary TCP spelling.
    packets.blocked[13] = b'.';
    let mut run = Run {
        front: Front::new(ALL, 7),
        net: Net::default(),
        policy: world.policy(),
    };

    let before = allocations();
    for round in 0..ROUNDS {
        run.round(round, &packets);
    }
    run.handle(secs(1_000_000), Input::Tick);
    let allocated = allocations() - before;

    // every path was taken, each round
    let Run { front, net, .. } = run;
    let rounds = u64::from(ROUNDS);
    let share = u64::try_from(IN_FLIGHT_PER_DEVICE).unwrap();
    assert_eq!(net.to_device, rounds * 6);
    assert_eq!(net.to_resolver, rounds * (2 + share));
    assert_eq!(
        (net.tcp_to_device, net.tcp_to_resolver),
        (rounds * 3, rounds)
    );
    assert_eq!(net.tcp_closed, rounds / 2);
    let dropped = front.dropped();
    assert_eq!(
        (
            dropped.unreadable,
            dropped.stray_answers,
            dropped.over_a_cap
        ),
        (rounds, rounds, rounds)
    );
    assert_eq!(front.stats().totals().asked, rounds * (5 + share + 3));
    assert_eq!(front.stats().recent().count(), 2000);
    assert_eq!(allocated, 0, "allocations in {ROUNDS} rounds of lookups");
}

/// A device bound by its address (number 1) and every other by a subnet,
/// both to a profile that skips a list and asks for safe results.
fn bound_world() -> World {
    let mut world = World::new();
    let safe = Profile {
        tag: 1,
        skip: ListSet::from_bits(0b01),
        safe_search: Switch::On,
        ..Profile::EVERYONE
    };
    world.profiles = vec![Profile::EVERYONE, safe];
    world.clients = vec![Client {
        address: peer(1).device,
        profile: 1,
    }];
    world.subnets = vec![Subnet {
        address: [0; 16],
        bits: 0,
        interface: 0,
        profile: 1,
    }];
    world
}

#[test]
#[cfg_attr(
    miri,
    ignore = "thousands of lookups recorded: minutes under an interpreter, and the same code as the tests beside it"
)]
fn no_lookup_under_a_profile_allocates() {
    const ROUNDS: u16 = 3000;
    let world = bound_world();
    let search = query(1, "www.google.com", A);
    let found = answer(1, "forcesafesearch.google.com", A, &[]);
    let skipped = query(1, "x.ads.example.com", A);
    let search_tcp = framed(&search);
    let found_tcp = framed(&found);
    let mut run = Run {
        front: Front::new(ALL, 7),
        net: Net::default(),
        policy: world.policy(),
    };

    let before = allocations();
    for round in 0..ROUNDS {
        let now = secs(u64::from(round));
        let device = u8::try_from(round % 200).unwrap();
        run.send(now, device, &search, round);
        run.send(now, device, &found, run.net.passed_as);
        run.send(now, device, &skipped, round);
        let connection = u8::try_from(round % 32).unwrap();
        run.handle(
            now,
            Input::TcpOpened {
                connection,
                device: peer(device).device,
                interface: 0,
            },
        );
        run.handle(
            now,
            Input::TcpFromDevice {
                connection,
                bytes: &search_tcp,
            },
        );
        let mut back = [0_u8; 128];
        let back = &mut back[..found_tcp.len()];
        back.copy_from_slice(&found_tcp);
        set_id(&mut back[2..], 1);
        run.handle(
            now,
            Input::TcpFromResolver {
                connection,
                bytes: back,
            },
        );
        run.handle(now, Input::TcpClosed { connection });
    }
    run.handle(secs(1_000_000), Input::Tick);
    let allocated = allocations() - before;

    let Run { front, net, .. } = run;
    let rounds = u64::from(ROUNDS);
    // the search's answer, restored; the skipped list's name, passed on
    assert_eq!((net.to_device, net.to_resolver), (rounds, rounds * 2));
    assert_eq!((net.tcp_to_device, net.tcp_to_resolver), (rounds, rounds));
    assert_eq!(front.dropped().stray_answers, 0);
    assert_eq!(allocated, 0, "allocations in {ROUNDS} rounds of lookups");
}

#[test]
#[cfg_attr(
    miri,
    ignore = "thousands of lookups recorded: minutes under an interpreter, and the same code as the tests beside it"
)]
fn no_lookup_of_an_app_allocates() {
    const ROUNDS: u16 = 3000;
    const APPS: [AppDomain<'static>; 2] = [
        AppDomain {
            domain: b"social.example",
            apps: 0b01,
        },
        AppDomain {
            domain: b"video.example",
            apps: 0b10,
        },
    ];
    // one app blocked, the other about to be, for the device that asks
    let mut world = World::new();
    world.apps = &APPS;
    world.profiles = vec![
        Profile::EVERYONE,
        Profile {
            tag: 1,
            apps: 0b01,
            soon: 0b10,
            soon_at: secs(100_000),
            ..Profile::EVERYONE
        },
    ];
    world.subnets = vec![Subnet {
        address: [0; 16],
        bits: 0,
        interface: 0,
        profile: 1,
    }];
    let blocked = query(1, "a.social.example", A);
    let soon = query(1, "a.video.example", A);
    let found = answer(1, "a.video.example", A, &["edge.video.example"]);
    let soon_tcp = framed(&soon);
    let found_tcp = framed(&found);
    let mut run = Run {
        front: Front::new(ALL, 7),
        net: Net::default(),
        policy: world.policy(),
    };

    let before = allocations();
    for round in 0..ROUNDS {
        // near enough that every answer's lifetime is cut
        let now = secs(99_500 + u64::from(round) / 20);
        let device = u8::try_from(round % 200).unwrap();
        run.send(now, device, &blocked, round);
        run.send(now, device, &soon, round);
        run.send(now, device, &found, run.net.passed_as);
        let connection = u8::try_from(round % 32).unwrap();
        run.handle(
            now,
            Input::TcpOpened {
                connection,
                device: peer(device).device,
                interface: 0,
            },
        );
        run.handle(
            now,
            Input::TcpFromDevice {
                connection,
                bytes: &soon_tcp,
            },
        );
        run.handle(
            now,
            Input::TcpFromResolver {
                connection,
                bytes: &found_tcp,
            },
        );
        run.handle(now, Input::TcpClosed { connection });
    }
    run.handle(secs(1_000_000), Input::Tick);
    let allocated = allocations() - before;

    let Run { front, net, .. } = run;
    let rounds = u64::from(ROUNDS);
    assert_eq!((net.to_device, net.to_resolver), (rounds * 2, rounds));
    assert_eq!((net.tcp_to_device, net.tcp_to_resolver), (rounds, rounds));
    assert_eq!(front.stats().totals().blocked, rounds);
    assert_eq!(allocated, 0, "allocations in {ROUNDS} rounds of lookups");
}
