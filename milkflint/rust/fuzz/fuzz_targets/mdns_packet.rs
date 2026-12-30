//! What any device on a paired subnet can multicast, through the reflector:
//! two messages in turn (the second may ask for what the first named), across
//! a pair that lets everything through and one with a filter.
#![no_main]

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use libfuzzer_sys::fuzz_target;
use milkflint_network::mdns::model::{COMMON, Filter, Link, MAX_PAYLOAD, PORT};
use milkflint_network::mdns::packet::{kind, parse, write};
use milkflint_network::mdns::reflector::Reflector;
use milkflint_sys::multicast::Interface;

fn interface(n: u8) -> Interface {
    Interface {
        name: format!("br-{n}"),
        index: u32::from(n),
        v4: vec![(Ipv4Addr::new(192, 168, n, 1), 24)],
        v6: Vec::new(),
    }
}

fn link(a: u8, b: u8, filter: Filter) -> Link {
    Link {
        a: format!("br-{a}"),
        b: format!("br-{b}"),
        filter,
    }
}

fn link_local(kind: u16, data: &[u8]) -> bool {
    match kind {
        kind::A => <[u8; 4]>::try_from(data).is_ok_and(|a| Ipv4Addr::from(a).is_link_local()),
        kind::AAAA => {
            <[u8; 16]>::try_from(data).is_ok_and(|a| Ipv6Addr::from(a).is_unicast_link_local())
        }
        _ => false,
    }
}

/// What is sent on reads back, is no longer than mDNS allows, and carries no
/// link-local address.
fn check(sent: &[u8]) {
    assert!(sent.len() <= MAX_PAYLOAD);
    let read = parse(sent).expect("what was written reads back");
    assert!(!read.records.iter().any(|r| link_local(r.kind, r.data.head)));
}

fuzz_target!(|data: &[u8]| {
    // the first message's length, then both
    let Some((len, rest)) = data.split_first_chunk::<2>() else {
        return;
    };
    let (first, second) = rest.split_at(usize::from(u16::from_be_bytes(*len)).min(rest.len()));

    // whatever parses is written back as something that parses the same
    if let Some(read) = parse(first)
        && let Some(written) = write(&read)
    {
        let again = parse(&written).expect("what was written reads back");
        assert_eq!(write(&again), Some(written));
    }

    let only = Filter::Only(COMMON.iter().map(|s| (*s).to_owned()).collect());
    let mut reflector = Reflector::new(&[link(1, 2, only), link(1, 3, Filter::All)]);
    reflector.see(&[interface(1), interface(2), interface(3)]);
    let ports = reflector.interfaces().count();
    let from = |port: usize| {
        // the interfaces are in the order the links name them
        let n = u8::try_from(port + 1).unwrap_or(1);
        SocketAddr::from((Ipv4Addr::new(192, 168, n, 9), PORT))
    };
    // from the second network first, so the first may ask after its hosts
    for (port, message, at) in [(1, first, 0), (0, second, 1)] {
        for out in reflector.take(port, from(port), message, Duration::from_secs(at)) {
            assert!(out.port != port && out.port < ports);
            check(&out.packet);
        }
    }
});
