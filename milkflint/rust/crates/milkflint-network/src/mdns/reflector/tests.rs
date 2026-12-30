//! Pairs, sources, loops and floods, with no sockets.

use super::*;
use crate::mdns::packet::kind;
use crate::mdns::packet::tests::{ptr, query, response};

const LAN: usize = 0;
const NET1: usize = 1;
const NET2: usize = 2;

fn interface(name: &str, third: u8) -> Interface {
    Interface {
        name: name.to_owned(),
        index: u32::from(third) + 1,
        v4: vec![([192, 168, third, 1].into(), 24)],
        v6: vec![(format!("fe80::{third}:1").parse().unwrap(), 64)],
    }
}

/// br-lan paired with br-net1 and br-net2, and a guest network nobody paired.
fn reflector() -> Reflector {
    let links = ["br-lan,br-net1,common", "br-lan,br-net2,all"].map(|a| Link::from_arg(a).unwrap());
    let mut r = Reflector::new(&links);
    r.see(&[
        interface("br-lan", 1),
        interface("br-net1", 20),
        interface("br-net2", 30),
        interface("br-guest", 9),
    ]);
    r
}

fn from(text: &str) -> SocketAddr {
    SocketAddr::new(text.parse().unwrap(), PORT)
}

fn announce(service: &str) -> Vec<u8> {
    let name = format!("{service}.local");
    response(&[ptr(&name, &format!("x.{name}"))], &[])
}

fn ports(sends: &[Outgoing]) -> Vec<usize> {
    sends.iter().map(|s| s.port).collect()
}

const T0: Duration = Duration::from_secs(100);

#[test]
fn only_between_the_two_ends_of_a_pair() {
    let mut r = reflector();
    let cast = announce("_googlecast._tcp");
    assert_eq!(ports(&r.take(NET1, from("192.168.20.9"), &cast, T0)), [LAN]);
    let ask = query(&[("_googlecast._tcp.local", kind::PTR)], &[]);
    assert_eq!(
        ports(&r.take(LAN, from("192.168.1.9"), &ask, T0)),
        [NET1, NET2]
    );
    // never on to the other subnet the main network is paired with
    let printer = announce("_ipp._tcp");
    assert_eq!(
        ports(&r.take(NET2, from("192.168.30.9"), &printer, T0)),
        [LAN]
    );
    // no end of a pair: nothing to do with it
    assert_eq!(r.take(3, from("192.168.9.9"), &cast, T0), []);
}

#[test]
fn each_pair_keeps_to_its_own_services() {
    let mut r = reflector();
    let ssh = query(&[("_ssh._tcp.local", kind::PTR)], &[]);
    assert_eq!(ports(&r.take(LAN, from("192.168.1.9"), &ssh, T0)), [NET2]);
}

#[test]
fn a_source_that_isnt_a_device_there_is_ignored() {
    let mut r = reflector();
    let cast = announce("_googlecast._tcp");
    for source in [
        // another subnet's address, the router's own (here and elsewhere)
        from("192.168.1.9"),
        from("192.168.20.1"),
        from("192.168.1.1"),
        from("fe80::1:1"),
        // not from the mDNS port
        SocketAddr::from(([192, 168, 20, 9], 40000)),
    ] {
        assert_eq!(r.take(NET1, source, &cast, T0), [], "{source}");
    }
    assert_eq!(ports(&r.take(NET1, from("fe80::9"), &cast, T0)), [LAN]);
}

#[test]
fn the_same_message_crosses_over_ipv4_and_ipv6() {
    let mut r = reflector();
    let cast = announce("_googlecast._tcp");
    let v4 = r.take(NET1, from("192.168.20.9"), &cast, T0);
    let v6 = r.take(NET1, from("fe80::9"), &cast, T0);
    assert_eq!((ports(&v4), ports(&v6)), (vec![LAN], vec![LAN]));
    // each of them back again is an echo
    for source in ["192.168.1.3", "fe80::3"] {
        assert_eq!(r.take(LAN, from(source), &v4[0].packet, T0), []);
    }
}

#[test]
fn an_echo_goes_nowhere() {
    let mut r = reflector();
    let cast = announce("_googlecast._tcp");
    let sent = r.take(NET1, from("192.168.20.9"), &cast, T0);
    // the same again at once: from the device, and reflected back by another
    // reflector on the network it was sent to
    assert_eq!(r.take(NET1, from("192.168.20.9"), &cast, T0), []);
    assert_eq!(r.take(LAN, from("192.168.1.3"), &sent[0].packet, T0), []);
    // the router's own, come back by a cable between two networks
    assert_eq!(r.take(NET2, from("192.168.1.1"), &sent[0].packet, T0), []);
    // a second later it's the device saying it again
    let later = T0 + Duration::from_secs(1);
    assert_eq!(
        ports(&r.take(NET1, from("192.168.20.9"), &cast, later)),
        [LAN]
    );
}

#[test]
fn a_flood_is_cut_off_for_its_network_alone_and_counted() {
    let mut r = reflector();
    let flood = |reflector: &mut Reflector, n: usize| {
        let message = announce(&format!("_s{n}._tcp"));
        reflector
            .take(NET2, from("192.168.30.9"), &message, T0)
            .len()
    };
    let passed: usize = (0..150).map(|n| flood(&mut r, n)).sum();
    assert_eq!(passed, 100);
    assert_eq!(r.dropped(), [("br-net2".to_owned(), 50)]);
    assert_eq!(r.dropped(), []);
    let cast = announce("_googlecast._tcp");
    assert_eq!(ports(&r.take(NET1, from("192.168.20.9"), &cast, T0)), [LAN]);
}

#[test]
fn a_new_address_takes_over_the_old_one() {
    let mut r = reflector();
    let cast = announce("_googlecast._tcp");
    assert_eq!(
        ports(&r.take(LAN, from("192.168.1.9"), &cast, T0)),
        [NET1, NET2]
    );
    r.see(&[interface("br-lan", 3), interface("br-net1", 20)]);
    let later = T0 + Duration::from_secs(5);
    assert_eq!(r.take(LAN, from("192.168.1.9"), &cast, later), []);
    assert_eq!(
        ports(&r.take(LAN, from("192.168.3.9"), &cast, later)),
        [NET1, NET2]
    );
    let present: Vec<bool> = r.interfaces().map(|i| i.is_some()).collect();
    assert_eq!(present, [true, true, false]);
}

#[test]
fn a_hostile_message_sends_nothing() {
    let mut r = reflector();
    let loops = [0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0xc0, 12, 0, 12, 0, 1];
    for bad in [&loops[..], &[], &[0; 11], &[0xff; 9000]] {
        assert_eq!(r.take(NET1, from("192.168.20.9"), bad, T0), []);
    }
}
