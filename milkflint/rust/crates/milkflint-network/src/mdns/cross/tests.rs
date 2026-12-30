//! Each rule of what crosses a pair.

use super::*;
use crate::mdns::model::Link;
use crate::mdns::packet::tests::{a, aaaa, lines, other, ptr, query, response, srv, txt};
use crate::mdns::packet::{parse, write};

/// Nothing crossed.
const NONE: [String; 0] = [];

fn common() -> Filter {
    Link::from_arg("a,b,common").unwrap().filter
}

/// Both ends of one pair, as the end a message comes from sees them.
#[derive(Default)]
struct Pair {
    here: Hosts,
    there: Hosts,
}

impl Pair {
    fn at(&mut self, filter: &Filter, packet: &[u8], now: u64) -> Vec<String> {
        let mut ends = Ends {
            here: &mut self.here,
            there: &self.there,
        };
        cross(
            &parse(packet).unwrap(),
            filter,
            &mut ends,
            Duration::from_secs(now),
        )
        .map_or_else(Vec::new, |p| lines(&write(&p).unwrap()))
    }

    /// The other end's turn.
    fn turn(&mut self) {
        std::mem::swap(&mut self.here, &mut self.there);
    }
}

fn cast() -> Vec<u8> {
    response(
        &[ptr("_googlecast._tcp.local", "TV._googlecast._tcp.local")],
        &[
            srv("TV._googlecast._tcp.local", "tv.local"),
            txt("TV._googlecast._tcp.local", "fn=TV"),
            a("tv.local", [192, 168, 20, 7]),
            aaaa("tv.local", "fd00::7"),
            aaaa("tv.local", "fe80::7"),
            a("tv.local", [169, 254, 3, 4]),
        ],
    )
}

#[test]
fn an_allowed_service_crosses_with_what_reaches_it() {
    let crossed = Pair::default().at(&common(), &cast(), 0);
    assert_eq!(crossed.len(), 5, "{crossed:#?}");
    assert!(crossed[0].contains("_googlecast._tcp.local. 12"));
    assert!(crossed[1].contains("33 tv.local."));
    assert!(crossed[3].contains("[192, 168, 20, 7]"));
}

#[test]
fn link_local_addresses_never_cross() {
    for filter in [Filter::All, common()] {
        let crossed = Pair::default().at(&filter, &cast(), 0).join("\n");
        assert!(crossed.contains("192, 168, 20, 7"));
        assert!(!crossed.contains("169, 254"), "{crossed}");
        assert!(!crossed.contains("[254, 128"), "{crossed}");
    }
    // nothing but them: nothing to send
    let only = response(
        &[aaaa("tv.local", "fe80::7"), a("tv.local", [169, 254, 0, 1])],
        &[],
    );
    assert_eq!(Pair::default().at(&Filter::All, &only, 0), NONE);
}

#[test]
fn nothing_else_crosses_with_a_list() {
    let ssh = response(
        &[
            ptr("_ssh._tcp.local", "nas._ssh._tcp.local"),
            srv("nas._ssh._tcp.local", "nas.local"),
            txt("nas._ssh._tcp.local", "x"),
            a("nas.local", [192, 168, 20, 9]),
            // not under an allowed service, whatever it looks like
            ptr("9.20.168.192.in-addr.arpa", "nas.local"),
            txt("_ipp._tcp.example", "x"),
            other("TV._googlecast._tcp.local", 47, &[0]),
            other("TV._googlecast._tcp.local", 41, &[]),
        ],
        &[],
    );
    assert_eq!(Pair::default().at(&common(), &ssh, 0), NONE);
    assert_eq!(Pair::default().at(&Filter::All, &ssh, 0).len(), 8);
}

#[test]
fn the_list_of_services_names_allowed_ones_only() {
    let services = response(
        &[
            ptr("_services._dns-sd._udp.local", "_ssh._tcp.local"),
            ptr("_services._dns-sd._udp.local", "_IPP._tcp.local"),
        ],
        &[],
    );
    let crossed = Pair::default().at(&common(), &services, 0);
    assert_eq!(crossed.len(), 1);
    assert!(crossed[0].contains("_IPP"));
}

#[test]
fn questions_cross_for_allowed_services_and_never_ask_for_unicast() {
    let asked = query(
        &[
            ("_AirPlay._tcp.local", kind::PTR),
            ("_services._dns-sd._udp.local", kind::PTR),
            ("_CC1AD845._sub._googlecast._tcp.local", kind::PTR),
            ("_ssh._tcp.local", kind::PTR),
            ("laptop.local", kind::A),
        ],
        &[],
    );
    let crossed = Pair::default().at(&common(), &asked, 0);
    assert_eq!(crossed.len(), 3, "{crossed:#?}");
    assert!(crossed.iter().all(|l| l.ends_with(" 1")), "{crossed:#?}");
    let all = Pair::default().at(&Filter::All, &asked, 0);
    assert_eq!(all.len(), 5);
    assert!(all.iter().all(|l| l.ends_with(" 1")));
    // nothing asked may cross: nor do the answers it knows
    let known = query(
        &[("_ssh._tcp.local", kind::PTR)],
        &[ptr("_ipp._tcp.local", "p._ipp._tcp.local")],
    );
    assert_eq!(Pair::default().at(&common(), &known, 0), NONE);
    // more of an earlier question's known answers, with no question
    let more = query(&[], &[ptr("_ipp._tcp.local", "p._ipp._tcp.local")]);
    assert_eq!(Pair::default().at(&common(), &more, 0).len(), 1);
}

#[test]
fn a_services_host_stays_known_for_a_while() {
    let mut pair = Pair::default();
    let filter = common();
    let ask = query(&[("TV.local", kind::A), ("tv.local", kind::TXT)], &[]);
    let address = response(&[a("tv.local", [192, 168, 20, 7])], &[]);
    // before the service is heard of, neither crosses
    assert_eq!(pair.at(&filter, &address, 0), NONE);
    let _ = pair.at(&filter, &cast(), 10);
    assert_eq!(pair.at(&filter, &address, 20).len(), 1);
    // the other end asks for it by name, addresses only
    pair.turn();
    assert_eq!(pair.at(&filter, &ask, 20).len(), 1);
    // ... and its own host of that name isn't thereby let across
    assert_eq!(pair.at(&filter, &address, 20), NONE);
    assert_eq!(pair.at(&filter, &ask, 10 + 75 * 60), NONE);
}

#[test]
fn only_the_owner_teaches_a_host() {
    // a query that "knows" a service on some host doesn't make that host of
    // the asker's end known
    let mut pair = Pair::default();
    let claim = query(
        &[("_ipp._tcp.local", kind::PTR)],
        &[srv("p._ipp._tcp.local", "victim.local")],
    );
    let _ = pair.at(&common(), &claim, 0);
    let address = response(&[a("victim.local", [192, 168, 1, 2])], &[]);
    assert_eq!(pair.at(&common(), &address, 1), NONE);
}

#[test]
fn hosts_are_bounded_and_the_old_make_room() {
    let mut hosts = Hosts::default();
    let name = |n: usize| Name::from_text(format!("h{n}.local").as_bytes()).unwrap();
    for n in 0..MOST_HOSTS + 10 {
        hosts.learn(&name(n), Duration::ZERO);
    }
    assert_eq!(hosts.0.len(), MOST_HOSTS);
    assert!(!hosts.knows(&name(MOST_HOSTS + 1), Duration::ZERO));
    hosts.learn(&name(MOST_HOSTS + 1), KNOWN_FOR);
    assert!(hosts.knows(&name(MOST_HOSTS + 1), KNOWN_FOR));
    assert_eq!(hosts.0.len(), 1);
}
