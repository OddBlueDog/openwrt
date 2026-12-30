//! Devices with profiles of their own, and names asked for under another.

use std::vec::Vec;

use mfdns_ctl as ctl;
use mfdns_index::ListSet;
use mfdns_policy::{AppDomain, Client, Profile, Restrict, Switch};
use mfdns_stats::Outcome;
use mfdns_wire::{Query, Response, Ttl};

use super::support::{A, answer, framed, id_and_rest, peer, query, secs, wire_name};
use super::{AAAA, Sent, Sim, blocked_a};
use crate::Input;

const HTTPS: u16 = 65;
const SAFE: &str = "forcesafesearch.google.com";

/// The devices bound below: one without the `ads` list, one with safe
/// results.
const NO_ADS: u8 = 1;
const CHILD: u8 = 2;
const OTHER: u8 = 3;

fn sim() -> Sim {
    let mut sim = Sim::new();
    sim.world.profiles = std::vec![
        Profile::EVERYONE,
        Profile {
            tag: 11,
            skip: ListSet::from_bits(0b01),
            ..Profile::EVERYONE
        },
        Profile {
            tag: 22,
            safe_search: Switch::On,
            youtube: Restrict::Strict,
            ..Profile::EVERYONE
        },
    ];
    sim.world.clients = [(NO_ADS, 1), (CHILD, 2)]
        .map(|(device, profile)| Client {
            address: peer(device).device,
            profile,
        })
        .to_vec();
    sim
}

/// What the device gets for a safe search: the question it asked, a CNAME
/// to the other name, and that name's address.
fn restored(id: u16, name: &str) -> Vec<u8> {
    let mut packet = [&id.to_be_bytes()[..], &[0x81, 0x80, 0, 1, 0, 2, 0, 0, 0, 1]].concat();
    packet.extend(wire_name(name));
    packet.extend([0, 1, 0, 1]);
    let target = wire_name(SAFE);
    // the CNAME, for the settings' ten seconds
    packet.extend([0xC0, 0x0C, 0, 5, 0, 1, 0, 0, 0, 10, 0]);
    packet.push(u8::try_from(target.len()).unwrap());
    let at = u8::try_from(packet.len()).unwrap();
    packet.extend(target);
    packet.extend([0xC0, at, 0, 1, 0, 1, 0, 0, 0, 10, 0, 4, 192, 0, 2, 7]);
    packet.extend([0, 0, 41, 0x04, 0xD0, 0, 0, 0, 0, 0, 0]);
    packet
}

/// The question the resolver was asked, as the name it is for.
fn asked_for(sent: &[Sent]) -> (u16, Vec<u8>) {
    let [Sent::ToResolver(0, packet)] = sent else {
        panic!("not passed on: {sent:?}");
    };
    let parsed = Query::parse(packet).unwrap();
    (parsed.id(), parsed.name().as_wire().to_vec())
}

#[test]
fn each_device_is_filtered_by_its_own_lists() {
    let mut sim = sim();
    let sent = sim.ask(secs(1), OTHER, 1, "ads.example.com", A);
    assert_eq!(
        sent,
        [Sent::ToDevice(
            0,
            peer(OTHER),
            blocked_a(1, "ads.example.com")
        )]
    );
    let _: u16 = sim.forwarded(secs(1), NO_ADS, 2, "ads.example.com");
    // the other list still has tracker.net
    let sent = sim.ask(secs(1), NO_ADS, 3, "tracker.net", A);
    assert_eq!(
        sent,
        [Sent::ToDevice(0, peer(NO_ADS), blocked_a(3, "tracker.net"))]
    );
}

#[test]
fn a_cname_target_is_screened_by_the_askers_lists() {
    let mut sim = sim();
    let upstream = sim.forwarded(secs(1), NO_ADS, 1, "shop.example.org");
    let back = answer(upstream, "shop.example.org", A, &["ads.example.com"]);
    let sent = sim.reply(secs(1), back);
    assert_eq!(
        sent,
        [Sent::ToDevice(
            0,
            peer(NO_ADS),
            answer(1, "shop.example.org", A, &["ads.example.com"])
        )]
    );
}

#[test]
fn a_safe_search_is_asked_under_the_other_name_and_answered_as_its_own() {
    let mut sim = sim();
    let sent = sim.ask(secs(1), CHILD, 7, "www.google.com", A);
    let (upstream, name) = asked_for(&sent);
    assert_eq!(name, wire_name(SAFE));
    let sent = sim.reply(secs(2), answer(upstream, SAFE, A, &[]));
    assert_eq!(
        sent,
        [Sent::ToDevice(
            0,
            peer(CHILD),
            restored(7, "www.google.com")
        )]
    );
    let row = sim.front.stats().recent().next().unwrap();
    assert_eq!(
        (row.name, row.outcome, row.profile),
        (b"www.google.com".as_slice(), Outcome::Rewritten, 22)
    );
}

#[test]
fn no_device_gets_another_profiles_answer() {
    let mut sim = sim();
    let safe = sim.ask(secs(1), CHILD, 1, "www.google.com", A);
    let (safe, _) = asked_for(&safe);
    let plain = sim.forwarded(secs(1), OTHER, 1, "www.google.com");
    // an answer under one's ID for the other's name is nobody's
    assert_eq!(
        sim.reply(secs(1), answer(safe, "www.google.com", A, &[])),
        []
    );
    assert_eq!(sim.reply(secs(1), answer(plain, SAFE, A, &[])), []);
    assert_eq!(sim.front.dropped().stray_answers, 2);
    let sent = sim.reply(secs(1), answer(plain, "www.google.com", A, &[]));
    assert_eq!(
        sent,
        [Sent::ToDevice(
            0,
            peer(OTHER),
            answer(1, "www.google.com", A, &[])
        )]
    );
    let sent = sim.reply(secs(1), answer(safe, SAFE, A, &[]));
    assert_eq!(
        sent,
        [Sent::ToDevice(
            0,
            peer(CHILD),
            restored(1, "www.google.com")
        )]
    );
}

#[test]
fn a_search_name_has_no_records_that_would_go_round_the_other_name() {
    let mut sim = sim();
    let sent = sim.ask(secs(1), CHILD, 1, "www.google.com", HTTPS);
    let [Sent::ToDevice(0, _, packet)] = sent.as_slice() else {
        panic!("answered here: {sent:?}");
    };
    // NOERROR, no answer, a SOA
    assert_eq!(&packet[2..12], [0x81, 0x80, 0, 1, 0, 0, 0, 1, 0, 1]);
}

#[test]
fn a_lookup_nobody_answers_is_counted_under_the_name_asked() {
    let mut sim = sim();
    let _: Vec<Sent> = sim.ask(secs(1), CHILD, 1, "www.google.com", AAAA);
    let _: Vec<Sent> = sim.handle(secs(20), Input::Tick);
    let row = sim.front.stats().recent().next().unwrap();
    assert_eq!(
        (row.name, row.outcome, row.profile),
        (b"www.google.com".as_slice(), Outcome::Failed, 22)
    );
}

#[test]
fn a_pause_passes_safe_searches_on_too() {
    let mut sim = sim();
    let _: Option<ctl::Response> = sim.control(secs(1), &ctl::Request::Pause { seconds: 60 });
    let _: u16 = sim.forwarded(secs(2), CHILD, 1, "www.google.com");
}

/// Opens connection 0 for the child and returns what one query on it has
/// the front send.
fn over_tcp(sim: &mut Sim, id: u16, name: &str, kind: u16) -> Vec<Sent> {
    let asked = framed(&query(id, name, kind));
    sim.handle(
        secs(1),
        Input::TcpFromDevice {
            connection: 0,
            bytes: &asked,
        },
    )
}

fn connected() -> Sim {
    let mut sim = sim();
    let _: Vec<Sent> = sim.handle(
        secs(1),
        Input::TcpOpened {
            connection: 0,
            device: peer(CHILD).device,
            interface: 0,
        },
    );
    sim
}

fn from_resolver(sim: &mut Sim, id: u16, name: &str) -> Vec<Sent> {
    let back = framed(&answer(id, name, A, &[]));
    sim.handle(
        secs(1),
        Input::TcpFromResolver {
            connection: 0,
            bytes: &back,
        },
    )
}

#[test]
fn over_tcp_a_safe_search_is_remembered_until_its_answer() {
    let mut sim = connected();
    for (id, name) in [(1, "www.google.com"), (2, "google.de")] {
        let sent = over_tcp(&mut sim, id, name, A);
        let [Sent::TcpToResolver(0, stream)] = sent.as_slice() else {
            panic!("passed on: {sent:?}");
        };
        let parsed = Query::parse(&stream[2..]).unwrap();
        assert_eq!(
            (parsed.id(), parsed.name().as_wire()),
            (id, wire_name(SAFE).as_slice())
        );
    }
    // answered out of order, each as its own question
    for (id, name) in [(2, "google.de"), (1, "www.google.com")] {
        let sent = from_resolver(&mut sim, id, SAFE);
        assert_eq!(sent, [Sent::TcpToDevice(0, framed(&restored(id, name)))]);
    }
    // the same name asked for itself is passed back as it came
    let sent = from_resolver(&mut sim, 1, SAFE);
    assert_eq!(
        sent,
        [Sent::TcpToDevice(0, framed(&answer(1, SAFE, A, &[])))]
    );
    assert!(
        sim.front
            .stats()
            .recent()
            .take(2)
            .all(|row| row.outcome == Outcome::Rewritten && row.profile == 22)
    );
}

#[test]
fn a_connection_with_too_many_safe_searches_waiting_is_cut() {
    let mut sim = connected();
    for id in 0..4 {
        let sent = over_tcp(&mut sim, id, "www.google.com", A);
        assert!(matches!(sent.as_slice(), [Sent::TcpToResolver(..)]), "{id}");
    }
    assert_eq!(
        over_tcp(&mut sim, 4, "www.google.com", A),
        [Sent::TcpClose(0)]
    );
}

#[test]
fn a_name_is_checked_as_a_profile_or_a_device() {
    let mut sim = sim();
    let mut check = |name: &str, whom| {
        let request = ctl::Request::Explain {
            name: name.into(),
            kind: A,
            whom,
        };
        let Some(ctl::Response::Explained(explained)) = sim.control(secs(1), &request) else {
            panic!("{name} is explained");
        };
        (explained.verdict, explained.instead)
    };
    let child = ctl::Whom::Address(peer(CHILD).device);
    for whom in [child, ctl::Whom::Profile(22)] {
        assert_eq!(
            check("www.google.com", whom),
            (ctl::Verdict::Rewritten, SAFE.into())
        );
        assert_eq!(
            check("www.youtube.com", whom),
            (ctl::Verdict::Rewritten, "restrict.youtube.com".into())
        );
    }
    let no_ads = ctl::Whom::Profile(11);
    assert_eq!(check("ads.example.com", no_ads).0, ctl::Verdict::Unlisted);
    for whom in [
        ctl::Whom::Everyone,
        ctl::Whom::Address(peer(OTHER).device),
        ctl::Whom::Profile(99),
    ] {
        assert_eq!(check("ads.example.com", whom).0, ctl::Verdict::Blocked);
        assert_eq!(
            check("www.google.com", whom),
            (ctl::Verdict::Unlisted, Vec::new())
        );
    }
}

#[test]
fn a_lookup_says_whom_it_was_decided_for() {
    let mut sim = sim();
    for device in [NO_ADS, OTHER] {
        let _: Vec<Sent> = sim.ask(secs(1), device, 1, "tracker.net", A);
    }
    let Some(ctl::Response::Recent { rows, .. }) =
        sim.control(secs(2), &ctl::Request::Recent { skip: 0 })
    else {
        panic!("the last lookups");
    };
    let tags: Vec<u32> = rows.iter().map(|row| row.profile).collect();
    assert_eq!(tags, [11, 0]);
    // the answer for a query passed on keeps its ID
    let upstream = sim.forwarded(secs(3), NO_ADS, 9, "example.org");
    let sent = sim.reply(secs(3), answer(upstream, "example.org", A, &[]));
    let [Sent::ToDevice(0, _, packet)] = sent.as_slice() else {
        panic!("answered: {sent:?}");
    };
    assert_eq!(id_and_rest(packet).0, 9);
}

/// One app, `video.example`'s: CHILD is kept from it, and it is about to be
/// taken from OTHER 1000 seconds after the start.
fn with_apps() -> Sim {
    const APPS: [AppDomain<'static>; 1] = [AppDomain {
        domain: b"video.example",
        apps: 0b100,
    }];
    let mut sim = sim();
    sim.world.apps = &APPS;
    sim.world.profiles[2].apps = 0b100;
    sim.world.profiles.push(Profile {
        tag: 33,
        soon: 0b100,
        soon_at: secs(1000),
        ..Profile::EVERYONE
    });
    sim.world.clients.push(Client {
        address: peer(OTHER).device,
        profile: 3,
    });
    sim
}

/// The times to live of an [`answer`]'s records: the CNAME's and the
/// address's.
fn ttls(sent: &[Sent]) -> Vec<u32> {
    let [Sent::ToDevice(_, _, packet)] = sent else {
        panic!("not answered: {sent:?}");
    };
    let response = Response::parse(packet).unwrap();
    let count = usize::from(u16::from_be_bytes([packet[6], packet[7]]));
    let mut at = 12 + response.question().len();
    let mut found = Vec::new();
    for _ in 0..count {
        // a pointer for the owner, then type and class
        found.push(u32::from_be_bytes(
            packet[at + 6..at + 10].try_into().unwrap(),
        ));
        let length = u16::from_be_bytes([packet[at + 10], packet[at + 11]]);
        at += 12 + usize::from(length);
    }
    found
}

#[test]
fn an_app_is_blocked_for_its_device_and_counted_as_one() {
    let mut sim = with_apps();
    let sent = sim.ask(secs(1), CHILD, 4, "cdn.video.example", A);
    assert_eq!(
        sent,
        [Sent::ToDevice(
            0,
            peer(CHILD),
            blocked_a(4, "cdn.video.example")
        )]
    );
    let row = sim.front.stats().recent().next().unwrap();
    assert_eq!(
        (row.outcome, row.lists, row.profile),
        (Outcome::App, 0b100, 22)
    );
    assert_eq!(sim.front.stats().totals().blocked, 1);
    // another device has it
    let _: u16 = sim.forwarded(secs(1), NO_ADS, 2, "video.example");
    // and it is said as such when asked
    let explained = sim.control(
        secs(1),
        &ctl::Request::Explain {
            name: b"video.example".to_vec(),
            kind: A,
            whom: ctl::Whom::Profile(22),
        },
    );
    let Some(ctl::Response::Explained(explained)) = explained else {
        panic!("{explained:?}");
    };
    assert_eq!(
        (explained.verdict, explained.cause, explained.apps),
        (ctl::Verdict::Blocked, ctl::Cause::App, 0b100)
    );
}

#[test]
fn answers_are_cut_short_as_a_block_nears() {
    // far off, near, at the edge and past it
    for (at, expected) in [(1, 60), (950, 50), (997, 10)] {
        let mut sim = with_apps();
        let upstream = sim.forwarded(secs(at), OTHER, 1, "front.example");
        let back = answer(upstream, "front.example", A, &["edge.video.example"]);
        let sent = sim.reply(secs(at), back);
        assert_eq!(ttls(&sent), [expected; 2], "asked at {at}");
        // another name, and another device, keep the resolver's
        let upstream = sim.forwarded(secs(at), OTHER, 2, "other.example");
        let sent = sim.reply(secs(at), answer(upstream, "other.example", A, &[]));
        assert_eq!(ttls(&sent), [60]);
        let upstream = sim.forwarded(secs(at), NO_ADS, 3, "video.example");
        let sent = sim.reply(secs(at), answer(upstream, "video.example", A, &[]));
        assert_eq!(ttls(&sent), [60]);
    }
}

/// A name asked for under its service's other name is an app's, or not, as
/// itself: that is what the block will be decided on.
#[test]
fn a_restricted_name_is_cut_short_for_its_own_app() {
    const APPS: [AppDomain<'static>; 2] = [
        AppDomain {
            domain: b"youtube-nocookie.com",
            apps: 0b01,
        },
        AppDomain {
            domain: b"youtube.com",
            apps: 0b10,
        },
    ];
    const ASKED: &str = "www.youtube-nocookie.com";
    const TARGET: &str = "restrict.youtube.com";
    for (soon, expected) in [(0b01, [30; 2]), (0b10, [200; 2])] {
        let mut sim = with_apps();
        sim.world.apps = &APPS;
        sim.world.ttl = Ttl::from_secs(200);
        sim.world.profiles[3].soon = soon;
        sim.world.profiles[3].youtube = Restrict::Strict;
        let back = |id| {
            let mut packet = answer(id, TARGET, A, &[]);
            // the address may be kept for 255 seconds, not 60
            let ttl = packet.len() - 7;
            packet[ttl] = 0xFF;
            packet
        };

        let sent = sim.ask(secs(970), OTHER, 1, ASKED, A);
        let [Sent::ToResolver(0, packet)] = sent.as_slice() else {
            panic!("passed on: {sent:?}");
        };
        let sent = sim.reply(secs(970), back(id_and_rest(packet).0));
        assert_eq!(ttls(&sent), expected, "over UDP, soon {soon:#b}");

        let [opened, asked, answered] = [
            Input::TcpOpened {
                connection: 0,
                device: peer(OTHER).device,
                interface: 0,
            },
            Input::TcpFromDevice {
                connection: 0,
                bytes: &framed(&query(2, ASKED, A)),
            },
            Input::TcpFromResolver {
                connection: 0,
                bytes: &framed(&back(2)),
            },
        ]
        .map(|input| sim.handle(secs(970), input));
        assert_eq!(opened, []);
        assert!(matches!(asked.as_slice(), [Sent::TcpToResolver(0, _)]));
        let [Sent::TcpToDevice(0, stream)] = answered.as_slice() else {
            panic!("answered: {answered:?}");
        };
        let answered = [Sent::ToDevice(0, peer(OTHER), stream[2..].to_vec())];
        assert_eq!(ttls(&answered), expected, "over TCP, soon {soon:#b}");
    }
}

#[test]
fn over_tcp_too() {
    let mut sim = with_apps();
    let _: Vec<Sent> = sim.handle(
        secs(970),
        Input::TcpOpened {
            connection: 1,
            device: peer(OTHER).device,
            interface: 0,
        },
    );
    let back = framed(&answer(5, "video.example", A, &[]));
    let sent = sim.handle(
        secs(970),
        Input::TcpFromResolver {
            connection: 1,
            bytes: &back,
        },
    );
    let [Sent::TcpToDevice(1, stream)] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    assert_eq!(
        ttls(&[Sent::ToDevice(0, peer(OTHER), stream[2..].to_vec())]),
        [30]
    );
}
