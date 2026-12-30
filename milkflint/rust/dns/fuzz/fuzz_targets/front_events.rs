//! Sequences of events at the front: queries
//! and answers the harness writes itself (some of its devices have a
//! profile that asks for safe results), packets that are bytes of the
//! fuzzer's own from devices and from the resolver, TCP in any pieces,
//! requests from the router's side, and time passing, in any order. Some
//! of the names are apps', blocked or about to be for the bound devices.
//!
//! The system can refuse what is sent for a while (a full buffer, a
//! resolver that is down). Whatever the sequence: no panic and no hang; a
//! query gets at most one answer, and it goes to the device that sent it;
//! one datagram in sends at most one out; nothing waits past its
//! deadline; and what the front holds stays what it started with.
#![no_main]

#[expect(dead_code, reason = "the simulation's helpers: this target uses most, not all")]
#[path = "../../crates/mfdns-front/src/tests/support.rs"]
mod support;

use core::time::Duration;
use std::collections::BTreeMap;
use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;
use mfdns_ctl as ctl;
use mfdns_front::{Delivery, Effects, Front, IN_FLIGHT, Input, Peer};
use mfdns_policy::{AppDomain, Client, Mode, Policy, Profile, Restrict, Settings, Switch};
use mfdns_wire::Query;
use support::{A, ALL, World, framed, id_and_rest, peer, query, wire_name};

/// What the harness asks for, and what answers to it name as CNAME targets.
const NAMES: [&str; 9] = [
    "ads.example.com",
    "x.tracker.net",
    "ok.tracker.net",
    "www.example.org",
    "mine.example",
    "mask.icloud.com",
    "a.b.c.d.e",
    "www.google.com",
    "www.youtube.com",
];

/// The device whose packets are the fuzzer's bytes. What comes back to
/// it is checked for size only: its IDs are not the harness's to count.
const STRANGER: u8 = 250;

/// How many of the queries passed on are kept to be answered later.
const KEPT: usize = 32;

#[derive(Default)]
struct Net {
    /// The harness's own queries that have had no answer: ID and device.
    open: BTreeMap<u16, u8>,
    /// The last queries passed to the resolver, as they were passed.
    passed: Vec<Vec<u8>>,
    /// The last query written to a resolver over TCP, with its length.
    tcp_passed: Vec<u8>,
    /// Datagrams sent since the last event began.
    datagrams: usize,
    /// While set, the system takes nothing: every send is refused.
    refusing: bool,
}

impl Net {
    const fn delivery(&self) -> Delivery {
        if self.refusing { Delivery::Refused } else { Delivery::Taken }
    }
}

impl Effects for Net {
    fn to_device(&mut self, _: u8, to: &Peer, packet: &[u8]) -> Delivery {
        self.datagrams += 1;
        if *to == peer(STRANGER) {
            assert!(packet.len() <= 4096, "{} octets to a stranger", packet.len());
            return self.delivery();
        }
        let device = self.open.remove(&id_and_rest(packet).0);
        assert_eq!(device.map(peer), Some(*to), "an answer to a query that is not waiting for one");
        self.delivery()
    }

    fn to_resolver(&mut self, _: u8, packet: &[u8]) -> Delivery {
        self.datagrams += 1;
        if self.passed.len() == KEPT {
            drop(self.passed.remove(0));
        }
        self.passed.push(packet.to_vec());
        self.delivery()
    }

    fn tcp_to_device(&mut self, _: u8, bytes: &[u8]) -> Delivery {
        assert!(bytes.len() <= 2 + 16 * 1024, "{} octets in one write", bytes.len());
        self.delivery()
    }

    fn tcp_to_resolver(&mut self, _: u8, bytes: &[u8]) -> Delivery {
        assert!(bytes.len() <= 2 + 4096, "{} octets in one write", bytes.len());
        self.tcp_passed = bytes.to_vec();
        self.delivery()
    }

    fn tcp_close(&mut self, _: u8) {}
}

/// The fuzzer's bytes, taken from the front.
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn u8(&mut self) -> Option<u8> {
        let (first, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(*first)
    }

    /// The next octet's worth of octets, or what is left.
    fn some(&mut self) -> &'a [u8] {
        let wanted = usize::from(self.u8().unwrap_or(0));
        let (taken, rest) = self.0.split_at(wanted.min(self.0.len()));
        self.0 = rest;
        taken
    }
}

/// The resolver's answer to `passed`, a query as the front passed it on:
/// its question under its ID, a CNAME record for each of `aliases`, and
/// whatever `tail` is after them.
fn answer_to(passed: &[u8], aliases: &[&str], tail: &[u8]) -> Option<Vec<u8>> {
    let asked = Query::parse(passed).ok()?;
    let count = u8::try_from(aliases.len()).ok()?;
    let mut packet = [&asked.id().to_be_bytes()[..], &[0x81, 0x80, 0, 1, 0, count, 0, 0, 0, 0]].concat();
    packet.extend_from_slice(asked.question());
    for alias in aliases {
        let target = wire_name(alias);
        packet.extend([0xC0, 0x0C, 0, 5, 0, 1, 0, 0, 0, 60, 0, u8::try_from(target.len()).ok()?]);
        packet.extend(target);
    }
    packet.extend_from_slice(tail);
    Some(packet)
}

/// One app blocked for the bound devices, and one about to be.
const APPS: [AppDomain<'static>; 2] = [
    AppDomain {
        domain: b"google.com",
        apps: 0b01,
    },
    AppDomain {
        domain: b"youtube.com",
        apps: 0b10,
    },
];

/// The lists and the user's rules, built once for every run.
static WORLD: LazyLock<World> = LazyLock::new(|| {
    let mut world = World::new();
    world.profiles = vec![
        Profile::EVERYONE,
        Profile {
            tag: 1,
            safe_search: Switch::On,
            youtube: Restrict::Strict,
            apps: 0b01,
            soon: 0b10,
            soon_at: Duration::from_secs(300),
            ..Profile::EVERYONE
        },
    ];
    // devices 0 and 1, whose addresses sort in this order
    world.clients = [0, 1]
        .map(|device| Client {
            address: peer(device).device,
            profile: 1,
        })
        .to_vec();
    world.apps = &APPS;
    world
});

struct Run {
    front: Front,
    net: Net,
    mode: Mode,
    now: Duration,
    asked: u16,
    held: usize,
}

impl Run {
    fn policy(&self) -> Policy<'static> {
        let policy = WORLD.policy();
        Policy { settings: Settings { mode: self.mode, ..policy.settings }, ..policy }
    }

    fn handle(&mut self, input: Input<'_>) {
        self.net.datagrams = 0;
        self.front.handle(self.now, input, &self.policy(), &mut self.net);
    }

    /// One event, read off `bytes`. `None` when they have run out.
    fn step(&mut self, bytes: &mut Bytes<'_>) -> Option<()> {
        let event = bytes.u8()?;
        match event % 10 {
            // a query of the harness's own, under an ID nothing else has
            0 => {
                let (device, name) = (bytes.u8()? % 6, usize::from(bytes.u8()?) % NAMES.len());
                self.asked = self.asked.checked_add(1)?;
                assert!(self.net.open.insert(self.asked, device).is_none());
                let mut packet = query(self.asked, NAMES[name], A);
                self.handle(Input::Query { listener: 0, from: peer(device), packet: &mut packet });
            }
            // the resolver answers one of the last queries passed on,
            // naming some CNAME targets, with some bytes of the fuzzer's after
            1 | 2 => {
                let (which, targets) = (usize::from(bytes.u8()?), bytes.u8()?);
                let aliases: Vec<&str> = (0..targets % 4)
                    .map(|nth| NAMES[usize::from(targets / 4 + nth) % NAMES.len()])
                    .collect();
                let tail = if event % 10 == 2 { bytes.some() } else { &[] };
                let passed = self.net.passed.get(which % KEPT)?;
                let mut packet = answer_to(passed, &aliases, tail)?;
                self.handle(Input::Answer { listener: 0, packet: &mut packet });
            }
            // bytes of the fuzzer's own, from a device and from the resolver
            3 => {
                let mut packet = bytes.some().to_vec();
                self.handle(Input::Query { listener: 0, from: peer(STRANGER), packet: &mut packet });
            }
            4 => {
                let mut packet = bytes.some().to_vec();
                self.handle(Input::Answer { listener: bytes.u8()? % 2, packet: &mut packet });
            }
            // time passes: milliseconds, or minutes; and the system may
            // start or stop refusing what is sent
            5 => {
                if event / 10 % 4 == 3 {
                    self.net.refusing = !self.net.refusing;
                }
                let amount = u64::from(bytes.u8()?) * 40;
                let step = if event >= 128 { Duration::from_secs(amount) } else { Duration::from_millis(amount) };
                self.now += step;
                self.handle(Input::Tick);
            }
            // TCP: a connection opens, carries a query of the harness's or
            // the fuzzer's bytes either way, and closes
            6 => {
                let (connection, device) = (bytes.u8()? % 34, bytes.u8()? % 6);
                let device = peer(device).device;
                self.handle(Input::TcpOpened { connection, device, interface: 0 });
            }
            7 => {
                let connection = bytes.u8()? % 34;
                let name = usize::from(bytes.u8()?) % NAMES.len();
                let whole = framed(&query(7, NAMES[name], A));
                self.net.tcp_passed.clear();
                self.handle(Input::TcpFromDevice { connection, bytes: &whole });
                let passed = self.net.tcp_passed.get(2..).unwrap_or_else(|| &whole[2..]);
                let back = answer_to(passed, &[NAMES[(name + 1) % NAMES.len()]], &[])?;
                self.handle(Input::TcpFromResolver { connection, bytes: &framed(&back) });
            }
            8 => {
                let connection = bytes.u8()? % 34;
                let raw = bytes.some();
                match event / 10 % 3 {
                    0 => self.handle(Input::TcpFromDevice { connection, bytes: raw }),
                    1 => self.handle(Input::TcpFromResolver { connection, bytes: raw }),
                    _ => self.handle(Input::TcpClosed { connection }),
                }
            }
            // the router's side asks something
            _ => {
                let request = ctl::Request::decode(bytes.some()).ok()?;
                if let Some(response) = self.front.control(self.now, &request, &self.policy()) {
                    let frame = response.encode();
                    assert!(ctl::body(&frame).is_ok(), "an answer longer than a frame may be");
                }
            }
        }
        Some(())
    }

    fn check(&self) {
        assert!(self.net.datagrams <= 1, "{} datagrams for one event", self.net.datagrams);
        assert!(self.front.in_flight() <= IN_FLIGHT);
        assert_eq!(self.front.heap_bytes(), self.held, "the front grew");
        if let Some(deadline) = self.front.next_deadline() {
            assert!(deadline > self.now, "something waits past its deadline");
            assert!(deadline <= self.now + Duration::from_secs(10), "a deadline further off than any wait");
        } else {
            assert_eq!(self.front.in_flight(), 0, "lookups wait and nothing will end it");
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let mut bytes = Bytes(data);
    let mode = if bytes.u8().is_some_and(|first| first % 4 == 3) { Mode::Observe } else { Mode::Block };
    let front = Front::new(ALL, 7);
    let held = front.heap_bytes();
    let mut run = Run { front, net: Net::default(), mode, now: Duration::from_secs(1), asked: 0, held };
    while run.step(&mut bytes).is_some() {
        run.check();
    }
    // long after the last event nothing waits
    run.now += Duration::from_secs(60);
    run.handle(Input::Tick);
    assert_eq!((run.front.in_flight(), run.front.next_deadline()), (0, None));
});
