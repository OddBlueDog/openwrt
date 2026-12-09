//! The system calls the front makes for a lookup allocate nothing.
//!
//! `mfdns-front/tests/no_alloc.rs` shows that the front's state machine
//! does not allocate for any lookup. This shows the same of what is
//! around it on Linux: waiting in the readiness loop, reading a device's
//! datagram with its packet information and answering it from the
//! address it arrived on (both families), passing a lookup to the
//! resolver and reading its answer, TCP in both directions, and looking
//! for a stop signal. `nix`'s `sendmsg` allocates a control buffer on
//! every call, which is why answers go out through `sendmmsg`: this is
//! the test that holds that choice.
//!
//! A program of its own, because the allocator is the whole program's.

#![cfg(test)]
#![cfg(target_os = "linux")]
#![expect(
    unsafe_code,
    reason = "an allocator can only be written with it: this one counts and hands on to the system's"
)]

#[path = "support/counting.rs"]
mod counting;

use core::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use core::time::Duration;
use std::io::{Read, Write};
use std::net::{TcpStream, UdpSocket};

use counting::allocations;
use mfdns_sys::net::{self, Datagrams};
use mfdns_sys::ready::{Events, Interest, Ready};
use mfdns_sys::signals::Signals;
use {getrandom as _, nix as _, thiserror as _};

/// A device on one family's loopback, talking to the front's socket.
struct Device {
    device: UdpSocket,
    front: Datagrams,
}

impl Device {
    fn new(loopback: SocketAddr) -> Self {
        let front = Datagrams::bind(loopback).unwrap();
        let device = UdpSocket::bind(loopback).unwrap();
        device.connect(front.local_addr().unwrap()).unwrap();
        Self { device, front }
    }

    /// A query in and its answer out, from the address it arrived on.
    fn round(&mut self, ready: &Ready, events: &mut Events, buffer: &mut [u8]) {
        assert_eq!(self.device.send(b"query").unwrap(), 5);
        ready.wait(events, Some(Duration::from_secs(5))).unwrap();
        let arrival = self.front.receive(buffer).unwrap().unwrap();
        self.front
            .send(b"answer", arrival.from, arrival.to, arrival.interface)
            .unwrap();
        assert_eq!(self.device.recv(buffer).unwrap(), 6);
    }
}

#[test]
fn the_counter_counts() {
    let before = allocations();
    let boxed = Box::new(7_u8);
    assert_eq!(allocations(), before.saturating_add(1));
    drop(boxed);
}

#[test]
fn a_lookups_system_calls_allocate_nothing() {
    // everything is opened, and the buffer made, before the count starts
    let ready = Ready::new().unwrap();
    let mut events = Events::default();
    let mut buffer = vec![0; 65_535];
    let mut four = Device::new(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)));
    let mut six = Device::new(SocketAddr::from((Ipv6Addr::LOCALHOST, 0)));
    ready.watch(&four.front, Interest::Read, 4).unwrap();
    ready.watch(&six.front, Interest::Read, 6).unwrap();

    let resolver = UdpSocket::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
    let leg = net::resolver(resolver.local_addr().unwrap().port()).unwrap();
    ready.watch(&leg, Interest::Read, 53).unwrap();

    let listener = net::listen(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
    let mut device_end = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut front_end, _) = loop {
        if let Some(accepted) = net::accept(&listener, 65_536).unwrap() {
            break accepted;
        }
    };
    ready.watch(&front_end, Interest::Read, 7).unwrap();
    let signals = Signals::stopping().unwrap();

    let mut round = || {
        four.round(&ready, &mut events, &mut buffer);
        six.round(&ready, &mut events, &mut buffer);
        // to the resolver and back
        assert_eq!(leg.send(b"lookup").unwrap(), 6);
        let (len, front) = resolver.recv_from(&mut buffer).unwrap();
        assert_eq!(resolver.send_to(&buffer[..len], front).unwrap(), 6);
        ready
            .wait(&mut events, Some(Duration::from_secs(5)))
            .unwrap();
        assert_eq!(leg.recv(&mut buffer).unwrap(), 6);
        // TCP, a message each way
        device_end.write_all(b"\x00\x05query").unwrap();
        ready
            .wait(&mut events, Some(Duration::from_secs(5)))
            .unwrap();
        assert_eq!(front_end.read(&mut buffer).unwrap(), 7);
        assert_eq!(front_end.write(b"\x00\x06answer").unwrap(), 8);
        device_end.read_exact(&mut buffer[..8]).unwrap();
        assert!(!signals.stop_asked().unwrap());
    };
    // the first round may meet what the system sets up once
    round();
    let before = allocations();
    for _ in 0..200 {
        round();
    }
    assert_eq!(
        allocations().saturating_sub(before),
        0,
        "allocations in 200 rounds of a lookup's system calls"
    );
}
