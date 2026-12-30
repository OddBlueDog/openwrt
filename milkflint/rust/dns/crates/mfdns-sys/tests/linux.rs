//! What `mfdns-sys` has on Linux, against the real system: datagrams and
//! their packet information, the resolver's legs, TCP, the control
//! socket, the readiness loop, signals and the index's mapping.
//!
//! The tests of packet information need more addresses on loopback than
//! 127.0.0.0/8: `dev/linux-run`, the container check.sh runs these in,
//! puts `fd53::1`, `fd53::2`, `fe80::1` and `fe80::2` there. Elsewhere
//! those tests fail and say so.

#![cfg(test)]
#![cfg(target_os = "linux")]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests write the files the mapping reads, and time the loop's waits"
)]
#![expect(
    clippy::shadow_unrelated,
    reason = "a test goes through its cases one after another under the same names"
)]

use core::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6};
use core::time::Duration;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, UdpSocket};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Instant;

use mfdns_sys::mapped::Mapped;
use mfdns_sys::net::{self, Arrival, Datagrams};
use mfdns_sys::ready::{Events, Interest, Ready};
use mfdns_sys::signals::Signals;
use mfdns_sys::{Error, file};
use nix::sys::signal::{Signal, raise};
use {getrandom as _, thiserror as _};

/// The loopback's index, which is what a datagram to one of its addresses
/// arrives on.
const LOOPBACK: u32 = 1;

/// A path of this test's own under the build's temporary directory.
fn scratch(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("mfdns-sys-linux-{name}"))
}

fn v6(text: &str) -> Ipv6Addr {
    text.parse().unwrap()
}

/// A socket bound to `address`, or the reason this test needs the
/// container's addresses.
fn client(address: SocketAddr) -> UdpSocket {
    let socket = UdpSocket::bind(address).unwrap_or_else(|error| {
        panic!(
            "{address}: {error}; these tests run through rust/dns/dev/linux-run, which puts \
             fd53::1, fd53::2, fe80::1 and fe80::2 on loopback"
        )
    });
    socket
        .set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    socket
}

/// Sends from `from` to `to`, where the front's socket on `port` listens,
/// and checks that it says so: the sender, the address asked, the
/// interface. Then answers from that address, which only reaches the
/// sender if it does leave from there: the sender's socket is connected
/// to it.
fn round_trip(socket: &mut Datagrams, from: SocketAddr, to: SocketAddr) {
    let device = client(from);
    device.connect(to).unwrap();
    assert_eq!(device.send(b"query").unwrap(), 5);
    let mut buffer = vec![0; 65_535];
    let arrival = wait_for(socket, &mut buffer);
    assert_eq!(&buffer[..arrival.len], b"query");
    assert_eq!(arrival.from, device.local_addr().unwrap());
    assert_eq!(arrival.to, to.ip());
    assert_eq!(arrival.interface, LOOPBACK);

    socket
        .send(b"answer", arrival.from, arrival.to, arrival.interface)
        .unwrap();
    let mut answer = [0; 16];
    let len = device.recv(&mut answer).unwrap();
    assert_eq!(&answer[..len], b"answer");

    // the check is a real one: from another of the loopback's addresses,
    // the same answer does not get through
    socket
        .send(b"stray", arrival.from, from.ip(), arrival.interface)
        .unwrap();
    let error = device.recv(&mut answer).unwrap_err();
    assert!(
        matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut),
        "{error}"
    );
}

/// The next datagram on `socket`, waited for in the readiness loop.
fn wait_for(socket: &Datagrams, buffer: &mut [u8]) -> Arrival {
    let ready = Ready::new().unwrap();
    ready.watch(socket, Interest::Read, 7).unwrap();
    let mut events = Events::default();
    ready
        .wait(&mut events, Some(Duration::from_secs(5)))
        .unwrap();
    assert_eq!(events.tokens().collect::<Vec<_>>(), [7]);
    socket.receive(buffer).unwrap().unwrap()
}

#[test]
fn an_ipv4_answer_leaves_from_the_address_its_query_was_sent_to() {
    let mut socket = Datagrams::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))).unwrap();
    let port = socket.local_addr().unwrap().port();
    let from = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
    for last in [2, 53] {
        let to = SocketAddr::from((Ipv4Addr::new(127, 0, 0, last), port));
        round_trip(&mut socket, from, to);
    }
}

#[test]
fn an_ipv6_answer_leaves_from_the_address_and_interface_of_its_query() {
    let mut socket = Datagrams::bind(SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0))).unwrap();
    let port = socket.local_addr().unwrap().port();
    let global = |address: &str, port| SocketAddr::V6(SocketAddrV6::new(v6(address), port, 0, 0));
    round_trip(&mut socket, global("fd53::1", 0), global("fd53::2", port));
    round_trip(&mut socket, global("::1", 0), global("fd53::1", port));
    // link-local: the sender's scope is its interface, and the answer goes
    // back out of it
    let link =
        |address: &str, port| SocketAddr::V6(SocketAddrV6::new(v6(address), port, 0, LOOPBACK));
    round_trip(&mut socket, link("fe80::1", 0), link("fe80::2", port));
}

#[test]
fn each_family_has_a_socket_of_its_own_on_one_port() {
    let six = Datagrams::bind(SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0))).unwrap();
    let port = six.local_addr().unwrap().port();
    // the IPv6 socket leaves the port's IPv4 side free
    let four = Datagrams::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port))).unwrap();
    let device = client(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)));
    let to = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    assert_eq!(device.send_to(b"four", to).unwrap(), 4);
    let mut buffer = [0; 64];
    let arrival = wait_for(&four, &mut buffer);
    assert_eq!(&buffer[..arrival.len], b"four");
    assert_eq!(six.receive(&mut buffer).unwrap(), None);
    // and the two families are not mixed in one send
    let mut four = four;
    let error = four
        .send(b"x", arrival.from, IpAddr::V6(Ipv6Addr::LOCALHOST), 0)
        .unwrap_err();
    assert!(matches!(error, Error::Family), "{error}");
}

#[test]
fn nothing_waiting_is_nothing_and_a_datagram_too_long_is_an_error() {
    let socket = Datagrams::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
    let mut buffer = [0; 8];
    assert_eq!(socket.receive(&mut buffer).unwrap(), None);
    let device = client(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)));
    let to = socket.local_addr().unwrap();
    assert_eq!(device.send_to(&[1; 9], to).unwrap(), 9);
    let mut events = Events::default();
    let ready = Ready::new().unwrap();
    ready.watch(&socket, Interest::Read, 1).unwrap();
    ready
        .wait(&mut events, Some(Duration::from_secs(5)))
        .unwrap();
    let error = socket.receive(&mut buffer).unwrap_err();
    assert!(
        error.to_string().contains("longer than the buffer"),
        "{error}"
    );
    // it is gone, and the next one is read
    assert_eq!(device.send_to(&[2; 8], to).unwrap(), 8);
    ready
        .wait(&mut events, Some(Duration::from_secs(5)))
        .unwrap();
    assert_eq!(socket.receive(&mut buffer).unwrap().unwrap().len, 8);
}

#[test]
fn the_resolver_leg_reads_its_resolver_alone_and_a_missing_one_is_refused() {
    let resolver = client(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)));
    let port = resolver.local_addr().unwrap().port();
    let leg = net::resolver(port).unwrap();
    assert_eq!(leg.send(b"lookup").unwrap(), 6);
    let mut buffer = [0; 64];
    let (len, front) = resolver.recv_from(&mut buffer).unwrap();
    assert_eq!(&buffer[..len], b"lookup");
    // another sender's datagram is not read; the resolver's is
    let stranger = client(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)));
    assert_eq!(stranger.send_to(b"forged", front).unwrap(), 6);
    assert_eq!(resolver.send_to(b"answer", front).unwrap(), 6);
    let ready = Ready::new().unwrap();
    ready.watch(&leg, Interest::Read, 2).unwrap();
    let mut events = Events::default();
    ready
        .wait(&mut events, Some(Duration::from_secs(5)))
        .unwrap();
    let len = leg.recv(&mut buffer).unwrap();
    assert_eq!(&buffer[..len], b"answer");
    assert_eq!(
        leg.recv(&mut buffer).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );

    // with nothing on the port, what is sent comes back as a refusal
    drop(resolver);
    assert_eq!(leg.send(b"lookup").unwrap(), 6);
    ready
        .wait(&mut events, Some(Duration::from_secs(5)))
        .unwrap();
    assert_eq!(
        leg.recv(&mut buffer).unwrap_err().kind(),
        ErrorKind::ConnectionRefused
    );
}

#[test]
fn tcp_ports_connections_and_the_room_to_answer() {
    let six = net::listen(SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0))).unwrap();
    let port = six.local_addr().unwrap().port();
    let four = net::listen(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port))).unwrap();
    assert!(net::accept(&four, 65_536).unwrap().is_none());

    let device = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    let ready = Ready::new().unwrap();
    ready.watch(&four, Interest::Read, 4).unwrap();
    ready.watch(&six, Interest::Read, 6).unwrap();
    let mut events = Events::default();
    ready
        .wait(&mut events, Some(Duration::from_secs(5)))
        .unwrap();
    assert_eq!(events.tokens().collect::<Vec<_>>(), [4]);
    let (mut stream, peer) = net::accept(&four, 65_536).unwrap().unwrap();
    assert_eq!(peer, device.local_addr().unwrap());
    // it does not block, and a whole answer of the longest kind fits at once
    let mut buffer = [0; 16];
    assert_eq!(
        stream.read(&mut buffer).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    let room: usize =
        nix::sys::socket::getsockopt(&stream, nix::sys::socket::sockopt::SndBuf).unwrap();
    assert!(room >= 65_536, "{room}");
    let answer = vec![0; 16_386];
    assert_eq!(stream.write(&answer).unwrap(), answer.len());

    // an IPv6 device arrives on the IPv6 port
    let _six_device = TcpStream::connect((Ipv6Addr::LOCALHOST, port)).unwrap();
    ready
        .wait(&mut events, Some(Duration::from_secs(5)))
        .unwrap();
    assert_eq!(events.tokens().collect::<Vec<_>>(), [6]);
}

#[test]
fn a_connection_to_the_resolver_is_not_waited_for() {
    let resolver = net::listen(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
    let address = resolver.local_addr().unwrap();
    let ready = Ready::new().unwrap();
    let mut events = Events::default();

    let leg = net::connect(address).unwrap();
    ready.watch(&leg, Interest::Write, 9).unwrap();
    ready
        .wait(&mut events, Some(Duration::from_secs(5)))
        .unwrap();
    assert_eq!(events.tokens().collect::<Vec<_>>(), [9]);
    assert!(leg.take_error().unwrap().is_none());
    // made: watched for reading from now on
    ready.change(&leg, Interest::Read, 10).unwrap();
    let (mut accepted, _) = net::accept(&resolver, 65_536).unwrap().unwrap();
    accepted.write_all(b"answer").unwrap();
    ready
        .wait(&mut events, Some(Duration::from_secs(5)))
        .unwrap();
    assert_eq!(events.tokens().collect::<Vec<_>>(), [10]);
    ready.unwatch(&leg).unwrap();

    // to a port with nothing on it: refused, which shows when it is ready
    drop(resolver);
    let refused = net::connect(address).unwrap();
    ready.watch(&refused, Interest::Write, 11).unwrap();
    ready
        .wait(&mut events, Some(Duration::from_secs(5)))
        .unwrap();
    assert_eq!(events.tokens().collect::<Vec<_>>(), [11]);
    assert_eq!(
        refused.take_error().unwrap().map(|error| error.kind()),
        Some(ErrorKind::ConnectionRefused)
    );
}

#[test]
fn what_the_system_refuses_says_what_was_being_done() {
    // no route: the container has only itself
    let nowhere = SocketAddr::from(([203, 0, 113, 1], 53));
    let refused = net::connect(nowhere).unwrap_err();
    assert!(
        matches!(&refused, Error::System { source, .. } if source.raw_os_error().is_some()),
        "{refused}"
    );
    let taken = net::listen(SocketAddr::from((Ipv6Addr::LOCALHOST, 0))).unwrap();
    let at = taken.local_addr().unwrap();
    assert!(net::listen(at).is_err());
    // the resolver's leg over IPv6
    let mut made = net::connect(at).unwrap();
    let ready = Ready::new().unwrap();
    ready.watch(&made, Interest::Write, 1).unwrap();
    ready
        .wait(&mut Events::default(), Some(Duration::from_secs(2)))
        .unwrap();
    assert_eq!(made.write(b"x").unwrap(), 1);
}

#[test]
fn a_wait_lasts_until_its_deadline_and_no_longer_than_it_must() {
    let ready = Ready::new().unwrap();
    let mut events = Events::default();
    for wanted in [
        Duration::ZERO,
        Duration::from_micros(1),
        Duration::from_millis(30),
    ] {
        let started = Instant::now();
        ready.wait(&mut events, Some(wanted)).unwrap();
        let waited = started.elapsed();
        assert_eq!(events.tokens().count(), 0);
        // rounded up to the millisecond, so a deadline has always come
        assert!(waited >= wanted, "{waited:?} for {wanted:?}");
        assert!(waited < wanted + Duration::from_secs(1), "{waited:?}");
    }
}

#[test]
fn the_control_socket_replaces_a_stale_one_and_is_for_owner_and_group() {
    // a socket's path is short (108 octets): not under the build's directory
    let path = std::env::temp_dir().join(format!("mfdns-sys-control-{}", std::process::id()));
    std::fs::write(&path, b"left behind").unwrap();
    let listener = net::control(&path).unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o660, "{mode:o}");
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    let _asking = UnixStream::connect(&path).unwrap();
    assert!(listener.accept().is_ok());
}

#[test]
fn a_stop_signal_arrives_as_an_event() {
    // blocked in this thread only, and sent to it alone
    let signals = Signals::stopping().unwrap();
    assert!(!signals.stop_asked().unwrap());
    let ready = Ready::new().unwrap();
    ready.watch(&signals, Interest::Read, 15).unwrap();
    let mut events = Events::default();
    for signal in [Signal::SIGTERM, Signal::SIGINT] {
        raise(signal).unwrap();
        ready
            .wait(&mut events, Some(Duration::from_secs(5)))
            .unwrap();
        assert_eq!(events.tokens().collect::<Vec<_>>(), [15]);
        assert!(signals.stop_asked().unwrap());
        assert!(!signals.stop_asked().unwrap());
    }
}

#[test]
fn the_index_is_the_bytes_of_its_file_as_they_were_when_mapped() {
    let path = scratch("index");
    let first: Vec<u8> = (0..100_000_u32)
        .map(|number| number.to_le_bytes()[0])
        .collect();
    file::write_atomically(&path, &first).unwrap();
    let mapped = Mapped::open(&path, 100_000).unwrap();
    assert_eq!(mapped.bytes(), first);
    // a new index is renamed over the old file: the old mapping keeps the
    // old bytes, and a new one has the new
    file::write_atomically(&path, b"the next index").unwrap();
    assert_eq!(mapped.bytes(), first);
    assert_eq!(Mapped::open(&path, 100).unwrap().bytes(), b"the next index");
    drop(mapped);

    file::write_atomically(&path, b"").unwrap();
    assert_eq!(Mapped::open(&path, 0).unwrap().bytes(), b"");
    file::write_atomically(&path, &[1; 11]).unwrap();
    assert!(matches!(
        Mapped::open(&path, 10),
        Err(Error::TooLarge { limit: 10, .. })
    ));
    let missing = scratch("no-index");
    let error = Mapped::open(&missing, 10).unwrap_err();
    assert!(matches!(error, Error::File { .. }), "{error}");
    assert!(
        error
            .to_string()
            .starts_with(&missing.display().to_string())
    );
}
