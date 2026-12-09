//! The sockets around the front, and the loop that waits on them.
//!
//! The front (`mfdns_front::Front`) is a state machine: handed an event,
//! it says what to send. This is what hands it the events and does the
//! sending, on real sockets, one event at a time from one readiness loop.
//!
//! - Each port the front listens on has a UDP socket and a TCP port for
//!   each family, and a connected UDP socket to its own resolver on
//!   loopback. One datagram is read for each time a socket is reported
//!   ready: a blocked name costs three system calls, and no socket can
//!   keep the others waiting.
//! - A device's TCP connection gets one of its own to the resolver,
//!   started at once and not waited for; the device is read only once it
//!   is made. A write that does not go out whole means the other end is
//!   not reading: the connection is cut, with nothing kept to try again.
//!   The front's own timers (two seconds to a first query, ten idle)
//!   bound everything else.
//! - The control socket takes a few connections at once, one request
//!   each: a second to send it, the answer written whole within a short
//!   time, then closed. A stuck client therefore cannot hold up DNS for
//!   long, and none can take every place for long.
//! - SIGTERM and SIGINT are events too, between two of the others.
//!
//! Nothing here allocates once it is open, but a control request's
//! answer, which is not a lookup.

use core::net::{IpAddr, Ipv6Addr, SocketAddr, SocketAddrV6};
use core::time::Duration;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, UdpSocket};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use mfdns_ctl::{PREFIX_LEN, Request, Response, frame_len};
use mfdns_front::{Delivery, Effects, Front, Input, Peer, TCP_ANSWER_MAX, TCP_CONNECTIONS};
use mfdns_policy::Policy;
use mfdns_sys::clock::Clock;
use mfdns_sys::net::{self, Datagrams};
use mfdns_sys::ready::{Events, Interest, Ready};
use mfdns_sys::signals::Signals;

use crate::run::Failure;

/// Control connections open at once.
const ASKERS: usize = 4;

/// The longest request read: "check a name" with the longest name.
const REQUEST_MAX: usize = 512;

/// How long a control connection has to send its whole request.
const ASK_WITHIN: Duration = Duration::from_secs(1);

/// How long its answer may take to be written.
const ANSWER_WITHIN: Duration = Duration::from_millis(200);

/// Room to send on a device's TCP connection, which the kernel doubles:
/// several of the longest answers at once.
const SEND_ROOM: usize = 4 * TCP_ANSWER_MAX;

/// The largest datagram: no UDP datagram can be cut short in a buffer of
/// this size.
const DATAGRAM_MAX: usize = 65_535;

// what a token names: the kind of descriptor, then which one and, for
// those that come and go, which generation of its place
const SIGNALS: u8 = 1;
const CONTROL: u8 = 2;
const ASKER: u8 = 3;
const UDP4: u8 = 4;
const UDP6: u8 = 5;
const RESOLVER: u8 = 6;
const TCP4: u8 = 7;
const TCP6: u8 = 8;
const DEVICE: u8 = 9;
const RESOLVER_TCP: u8 = 10;

fn token(kind: u8, place: usize, generation: u32) -> u64 {
    let [g0, g1, g2, g3] = generation.to_be_bytes();
    let place = u8::try_from(place).unwrap_or(u8::MAX);
    u64::from_be_bytes([kind, place, 0, 0, g0, g1, g2, g3])
}

fn untoken(token: u64) -> (u8, usize, u32) {
    let [kind, place, _, _, g0, g1, g2, g3] = token.to_be_bytes();
    (
        kind,
        usize::from(place),
        u32::from_be_bytes([g0, g1, g2, g3]),
    )
}

/// An address in the form the front keeps one: IPv4 mapped into IPv6.
const fn mapped(address: IpAddr) -> [u8; 16] {
    match address {
        IpAddr::V4(four) => four.to_ipv6_mapped().octets(),
        IpAddr::V6(six) => six.octets(),
    }
}

/// What the loop stopped for.
#[derive(Debug)]
pub(super) enum Next {
    /// The router's side asks for an index to be loaded; its connection
    /// waits in place `asker` for the answer.
    Load {
        /// The checksum the index must have.
        checksum: u64,
        asker: usize,
    },
    /// The router's side asks for the settings and rules to be read again.
    Reload { asker: usize },
    /// SIGTERM or SIGINT.
    Stop,
}

/// One port of the front's.
struct Port {
    four: Datagrams,
    six: Datagrams,
    tcp_four: TcpListener,
    tcp_six: TcpListener,
    /// Connected to the resolver behind this port.
    resolver: UdpSocket,
    /// The resolver's address, for TCP.
    upstream: SocketAddr,
}

/// A device's TCP connection and the one made for it to the resolver.
struct Pair {
    device: TcpStream,
    resolver: TcpStream,
    generation: u32,
    /// False until the connection to the resolver is made.
    made: bool,
}

/// A control connection and the request read off it so far.
struct Asker {
    stream: UnixStream,
    generation: u32,
    /// When it is closed if its request is not whole.
    deadline: Duration,
    held: usize,
    request: [u8; REQUEST_MAX],
}

/// Everything the front talks through, opened at the start and kept to
/// the end.
pub(super) struct Shell {
    clock: Clock,
    ready: Ready,
    signals: Signals,
    ports: Vec<Port>,
    /// One place a connection the front can number.
    pairs: Vec<Option<Pair>>,
    control: UnixListener,
    askers: Vec<Option<Asker>>,
    /// The generation the next connection gets.
    generation: u32,
    /// What each datagram and each piece of a stream is read into.
    buffer: Vec<u8>,
    /// The marker of an index not yet trusted, and the time from which
    /// it is: taken away at the first request after that.
    untrusted: Option<(PathBuf, Duration)>,
}

/// The front's view of the sockets, while it handles one event.
struct Net<'s> {
    ports: &'s mut [Port],
    pairs: &'s mut [Option<Pair>],
}

/// The delivery of a send that went through, or did not.
const fn delivery<T, E>(sent: &Result<T, E>) -> Delivery {
    match sent {
        Ok(_) => Delivery::Taken,
        Err(_) => Delivery::Refused,
    }
}

/// Which end of a TCP connection.
#[derive(Clone, Copy)]
enum End {
    Device,
    Resolver,
}

impl Net<'_> {
    /// Writes `bytes` to one end of `connection`: taken only if written
    /// whole. The front cuts a connection that refuses.
    fn write(&mut self, connection: u8, end: End, bytes: &[u8]) -> Delivery {
        let Some(Some(pair)) = self.pairs.get_mut(usize::from(connection)) else {
            return Delivery::Refused;
        };
        let stream = match end {
            End::Device => &mut pair.device,
            End::Resolver => &mut pair.resolver,
        };
        match stream.write(bytes) {
            Ok(written) if written == bytes.len() => Delivery::Taken,
            Ok(_) | Err(_) => Delivery::Refused,
        }
    }
}

impl Effects for Net<'_> {
    fn to_device(&mut self, listener: u8, peer: &Peer, packet: &[u8]) -> Delivery {
        let Some(port) = self.ports.get_mut(usize::from(listener)) else {
            return Delivery::Refused;
        };
        let device = Ipv6Addr::from(peer.device);
        let local = Ipv6Addr::from(peer.local);
        let sent = if let (Some(device), Some(local)) =
            (device.to_ipv4_mapped(), local.to_ipv4_mapped())
        {
            let to = SocketAddr::from((device, peer.port));
            port.four.send(packet, to, IpAddr::V4(local), 0)
        } else {
            // a link-local device is reached through the interface it
            // asked on
            let scope = if device.is_unicast_link_local() {
                peer.interface
            } else {
                0
            };
            let to = SocketAddr::V6(SocketAddrV6::new(device, peer.port, 0, scope));
            port.six.send(packet, to, IpAddr::V6(local), peer.interface)
        };
        // a device that cannot be answered gets nothing (it asks again),
        // and the front counts it
        delivery(&sent)
    }

    fn to_resolver(&mut self, listener: u8, packet: &[u8]) -> Delivery {
        // a resolver that is down takes nothing: the lookup times out
        self.ports
            .get(usize::from(listener))
            .map_or(Delivery::Refused, |port| {
                delivery(&port.resolver.send(packet))
            })
    }

    fn tcp_to_device(&mut self, connection: u8, bytes: &[u8]) -> Delivery {
        self.write(connection, End::Device, bytes)
    }

    fn tcp_to_resolver(&mut self, connection: u8, bytes: &[u8]) -> Delivery {
        self.write(connection, End::Resolver, bytes)
    }

    fn tcp_close(&mut self, connection: u8) {
        if let Some(place) = self.pairs.get_mut(usize::from(connection)) {
            *place = None;
        }
    }
}

/// Hands `input` to the front, with the sockets to act through.
fn tell(
    ports: &mut [Port],
    pairs: &mut [Option<Pair>],
    front: &mut Front,
    now: Duration,
    input: Input<'_>,
    policy: &Policy<'_>,
) {
    front.handle(now, input, policy, &mut Net { ports, pairs });
}

/// Writes `bytes` whole to `stream` within `limit`, or gives up.
fn write_within(
    stream: &mut UnixStream,
    bytes: &[u8],
    clock: &Clock,
    limit: Duration,
) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    let deadline = clock.now().saturating_add(limit);
    let mut rest = bytes;
    while !rest.is_empty() {
        let left = deadline.saturating_sub(clock.now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        stream.set_write_timeout(Some(left))?;
        let written = stream.write(rest)?;
        rest = rest.get(written..).unwrap_or_default();
    }
    Ok(())
}

impl Shell {
    /// Opens every socket: the ports in `listeners` order, both families
    /// on all addresses, and the control socket at `control`.
    pub(super) fn open(
        clock: Clock,
        signals: Signals,
        listeners: &[mfdns_ctl::Listener],
        control: &Path,
    ) -> Result<Self, Failure> {
        let ready = Ready::new()?;
        ready.watch(&signals, Interest::Read, token(SIGNALS, 0, 0))?;
        let mut ports = Vec::with_capacity(listeners.len());
        for (place, listener) in listeners.iter().enumerate() {
            let four = SocketAddr::from((core::net::Ipv4Addr::UNSPECIFIED, listener.port));
            let six = SocketAddr::from((Ipv6Addr::UNSPECIFIED, listener.port));
            let port = Port {
                four: Datagrams::bind(four)?,
                six: Datagrams::bind(six)?,
                tcp_four: net::listen(four)?,
                tcp_six: net::listen(six)?,
                resolver: net::resolver(listener.upstream)?,
                upstream: SocketAddr::from((core::net::Ipv4Addr::LOCALHOST, listener.upstream)),
            };
            ready.watch(&port.four, Interest::Read, token(UDP4, place, 0))?;
            ready.watch(&port.six, Interest::Read, token(UDP6, place, 0))?;
            ready.watch(&port.tcp_four, Interest::Read, token(TCP4, place, 0))?;
            ready.watch(&port.tcp_six, Interest::Read, token(TCP6, place, 0))?;
            ready.watch(&port.resolver, Interest::Read, token(RESOLVER, place, 0))?;
            ports.push(port);
        }
        let control = net::control(control)?;
        ready.watch(&control, Interest::Read, token(CONTROL, 0, 0))?;
        Ok(Self {
            clock,
            ready,
            signals,
            ports,
            pairs: (0..TCP_CONNECTIONS).map(|_| None).collect(),
            control,
            askers: (0..ASKERS).map(|_| None).collect(),
            generation: 0,
            buffer: vec![0; DATAGRAM_MAX],
            untrusted: None,
        })
    }

    /// The index now in use is trusted `after` this long: its marker at
    /// `marker` goes at the first request from the router's side then.
    pub(super) fn trust_after(&mut self, marker: PathBuf, after: Duration) {
        self.untrusted = Some((marker, self.clock.now().saturating_add(after)));
    }

    /// Takes the marker away if its time has come.
    fn trust(&mut self, now: Duration) {
        if let Some((marker, from)) = self.untrusted.take_if(|(_, from)| *from <= now) {
            // a marker that cannot be removed sets a good index aside at
            // the next start: worth a line in the log, not a stop
            if mfdns_sys::file::remove(&marker).is_err() {
                self.untrusted = Some((marker, from));
            }
        }
    }

    /// The time on the front's clock.
    pub(super) fn now(&self) -> Duration {
        self.clock.now()
    }

    /// Runs the loop with the rules in `policy` until something only the
    /// caller can do is asked for, or the front is to stop.
    pub(super) fn serve(
        &mut self,
        front: &mut Front,
        policy: &Policy<'_>,
    ) -> Result<Next, Failure> {
        let mut events = Events::default();
        loop {
            let asked = self
                .askers
                .iter()
                .flatten()
                .map(|asker| asker.deadline)
                .min();
            let deadline = match (front.next_deadline(), asked) {
                (Some(one), Some(other)) => Some(one.min(other)),
                (one, other) => one.or(other),
            };
            let left = deadline.map(|at| at.saturating_sub(self.clock.now()));
            self.ready.wait(&mut events, left)?;
            let now = self.clock.now();
            for token in events.tokens() {
                if let Some(next) = self.dispatch(token, now, front, policy)? {
                    return Ok(next);
                }
            }
            if front.next_deadline().is_some_and(|at| at <= now) {
                tell(
                    &mut self.ports,
                    &mut self.pairs,
                    front,
                    now,
                    Input::Tick,
                    policy,
                );
            }
            for place in &mut self.askers {
                if place.as_ref().is_some_and(|asker| asker.deadline <= now) {
                    *place = None;
                }
            }
        }
    }

    /// Acts on one descriptor being ready.
    fn dispatch(
        &mut self,
        token: u64,
        now: Duration,
        front: &mut Front,
        policy: &Policy<'_>,
    ) -> Result<Option<Next>, Failure> {
        let (kind, place, generation) = untoken(token);
        match kind {
            SIGNALS if self.signals.stop_asked()? => return Ok(Some(Next::Stop)),
            CONTROL => self.take_asker(now),
            ASKER => return Ok(self.asked(place, generation, now, front, policy)),
            UDP4 | UDP6 => self.query(place, kind, now, front, policy),
            RESOLVER => self.answer(place, now, front, policy),
            TCP4 | TCP6 => self.open_tcp(place, kind, now, front, policy),
            DEVICE => self.device_ready(place, generation, now, front, policy),
            RESOLVER_TCP => self.resolver_ready(place, generation, now, front, policy),
            _ => {}
        }
        Ok(None)
    }

    const fn next_generation(&mut self) -> u32 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    /// A datagram from a device.
    fn query(
        &mut self,
        place: usize,
        kind: u8,
        now: Duration,
        front: &mut Front,
        policy: &Policy<'_>,
    ) {
        let (Some(port), Ok(listener)) = (self.ports.get(place), u8::try_from(place)) else {
            return;
        };
        let socket = if kind == UDP4 { &port.four } else { &port.six };
        // what cannot be read, or arrived without its address, is dropped
        let Ok(Some(arrival)) = socket.receive(&mut self.buffer) else {
            return;
        };
        let from = Peer {
            device: mapped(arrival.from.ip()),
            port: arrival.from.port(),
            local: mapped(arrival.to),
            interface: arrival.interface,
        };
        let Some(packet) = self.buffer.get_mut(..arrival.len) else {
            return;
        };
        let input = Input::Query {
            listener,
            from,
            packet,
        };
        tell(&mut self.ports, &mut self.pairs, front, now, input, policy);
    }

    /// A datagram from a port's resolver.
    fn answer(&mut self, place: usize, now: Duration, front: &mut Front, policy: &Policy<'_>) {
        let (Some(port), Ok(listener)) = (self.ports.get(place), u8::try_from(place)) else {
            return;
        };
        // a resolver that is not there has nothing to read, as has one
        // that has not answered yet
        let Ok(len) = port.resolver.recv(&mut self.buffer) else {
            return;
        };
        let Some(packet) = self.buffer.get_mut(..len) else {
            return;
        };
        let input = Input::Answer { listener, packet };
        tell(&mut self.ports, &mut self.pairs, front, now, input, policy);
    }

    /// A device's TCP connection. One the front cannot take, or that
    /// cannot be relayed, is closed at once: a connection's trouble is
    /// never the loop's.
    fn open_tcp(
        &mut self,
        place: usize,
        kind: u8,
        now: Duration,
        front: &mut Front,
        policy: &Policy<'_>,
    ) {
        let Some(port) = self.ports.get(place) else {
            return;
        };
        let listener = if kind == TCP4 {
            &port.tcp_four
        } else {
            &port.tcp_six
        };
        // a connection that broke before it was taken is none
        let Ok(Some((device, from))) = net::accept(listener, SEND_ROOM) else {
            return;
        };
        // with every place taken, the front would refuse it too
        let Some((slot, connection)) = self
            .pairs
            .iter()
            .position(Option::is_none)
            .and_then(|slot| Some((slot, u8::try_from(slot).ok()?)))
        else {
            return;
        };
        // with no resolver to connect to, there is nothing to relay to
        let Ok(resolver) = net::connect(port.upstream) else {
            return;
        };
        let generation = self.next_generation();
        let watching = token(RESOLVER_TCP, slot, generation);
        if self
            .ready
            .watch(&resolver, Interest::Write, watching)
            .is_err()
        {
            return;
        }
        if let Some(free) = self.pairs.get_mut(slot) {
            *free = Some(Pair {
                device,
                resolver,
                generation,
                made: false,
            });
        }
        let input = Input::TcpOpened {
            connection,
            device: mapped(from.ip()),
        };
        tell(&mut self.ports, &mut self.pairs, front, now, input, policy);
    }

    /// Closes the connection in `place` on both ends, and tells the front.
    fn close(&mut self, place: usize, now: Duration, front: &mut Front, policy: &Policy<'_>) {
        if let Some(pair) = self.pairs.get_mut(place) {
            *pair = None;
        }
        if let Ok(connection) = u8::try_from(place) {
            let input = Input::TcpClosed { connection };
            tell(&mut self.ports, &mut self.pairs, front, now, input, policy);
        }
    }

    /// The resolver's end of a connection: made, or something to read.
    fn resolver_ready(
        &mut self,
        place: usize,
        generation: u32,
        now: Duration,
        front: &mut Front,
        policy: &Policy<'_>,
    ) {
        let ready = &self.ready;
        let Some(pair) = self
            .pairs
            .get_mut(place)
            .and_then(Option::as_mut)
            .filter(|pair| pair.generation == generation)
        else {
            return;
        };
        if !pair.made {
            // made, or failed: once made, both ends are read
            let made = matches!(pair.resolver.take_error(), Ok(None))
                && ready
                    .change(
                        &pair.resolver,
                        Interest::Read,
                        token(RESOLVER_TCP, place, generation),
                    )
                    .is_ok()
                && ready
                    .watch(
                        &pair.device,
                        Interest::Read,
                        token(DEVICE, place, generation),
                    )
                    .is_ok();
            if made {
                pair.made = true;
            } else {
                self.close(place, now, front, policy);
            }
            return;
        }
        match pair.resolver.read(&mut self.buffer) {
            Ok(len) if len > 0 => {
                let (Some(bytes), Ok(connection)) = (self.buffer.get(..len), u8::try_from(place))
                else {
                    return;
                };
                let input = Input::TcpFromResolver { connection, bytes };
                tell(&mut self.ports, &mut self.pairs, front, now, input, policy);
            }
            Err(error)
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
            // the resolver is done, or gone: so is the connection
            Ok(_) | Err(_) => self.close(place, now, front, policy),
        }
    }

    /// The device's end of a connection: something to read.
    fn device_ready(
        &mut self,
        place: usize,
        generation: u32,
        now: Duration,
        front: &mut Front,
        policy: &Policy<'_>,
    ) {
        let ready = &self.ready;
        let Some(pair) = self
            .pairs
            .get_mut(place)
            .and_then(Option::as_mut)
            .filter(|pair| pair.generation == generation)
        else {
            return;
        };
        match pair.device.read(&mut self.buffer) {
            Ok(len) if len > 0 => {
                let (Some(bytes), Ok(connection)) = (self.buffer.get(..len), u8::try_from(place))
                else {
                    return;
                };
                let input = Input::TcpFromDevice { connection, bytes };
                tell(&mut self.ports, &mut self.pairs, front, now, input, policy);
            }
            // the device has sent all it will: the resolver is told, and
            // its answers still go back
            Ok(_) => {
                let _told: std::io::Result<()> = pair.resolver.shutdown(Shutdown::Write);
                let _unwatched: Result<(), _> = ready.unwatch(&pair.device);
            }
            Err(error)
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
            Err(_) => self.close(place, now, front, policy),
        }
    }

    /// A connection on the control socket. With every place taken, or
    /// one that cannot be watched, it is closed at once.
    fn take_asker(&mut self, now: Duration) {
        // a client gone before it was taken is none
        let Ok((stream, _)) = self.control.accept() else {
            return;
        };
        let Some(slot) = self.askers.iter().position(Option::is_none) else {
            return;
        };
        let generation = self.next_generation();
        let watching = token(ASKER, slot, generation);
        if stream.set_nonblocking(true).is_err()
            || self.ready.watch(&stream, Interest::Read, watching).is_err()
        {
            return;
        }
        if let Some(free) = self.askers.get_mut(slot) {
            *free = Some(Asker {
                stream,
                generation,
                deadline: now.saturating_add(ASK_WITHIN),
                held: 0,
                request: [0; REQUEST_MAX],
            });
        }
    }

    /// Something to read on a control connection: once its request is
    /// whole, it is answered, or handed to the caller.
    fn asked(
        &mut self,
        place: usize,
        generation: u32,
        now: Duration,
        front: &mut Front,
        policy: &Policy<'_>,
    ) -> Option<Next> {
        let slot = self.askers.get_mut(place)?;
        let asker = slot
            .as_mut()
            .filter(|asker| asker.generation == generation)?;
        let room = asker.request.get_mut(asker.held..).unwrap_or_default();
        match asker.stream.read(room) {
            Ok(len) if len > 0 => asker.held = asker.held.saturating_add(len),
            Err(error)
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) =>
            {
                return None;
            }
            // gone, or a request longer than any: closed
            Ok(_) | Err(_) => {
                *slot = None;
                return None;
            }
        }
        let length = asker
            .request
            .first_chunk::<PREFIX_LEN>()
            .filter(|_| asker.held >= PREFIX_LEN)
            .map(|prefix| frame_len(*prefix));
        let whole = match length {
            None => return None,
            Some(Ok(length)) => PREFIX_LEN.saturating_add(length),
            Some(Err(_)) => {
                *slot = None;
                return None;
            }
        };
        if whole > REQUEST_MAX {
            *slot = None;
            return None;
        }
        if asker.held < whole {
            return None;
        }
        let request = asker
            .request
            .get(PREFIX_LEN..whole)
            .and_then(|body| Request::decode(body).ok());
        match request {
            Some(Request::Load { checksum }) => Some(Next::Load {
                checksum,
                asker: place,
            }),
            Some(Request::Reload) => Some(Next::Reload { asker: place }),
            Some(request) => {
                // before the answer: once it is read, the mark is gone
                self.trust(now);
                // every request but those two is the front's to answer
                match front.control(now, &request, policy) {
                    Some(response) => self.answer_asker(place, &response),
                    None => *self.askers.get_mut(place)? = None,
                }
                None
            }
            None => {
                *slot = None;
                None
            }
        }
    }

    /// Writes `response` to the control connection in `place`, and closes
    /// it.
    pub(super) fn answer_asker(&mut self, place: usize, response: &Response) {
        if let Some(mut asker) = self.askers.get_mut(place).and_then(Option::take) {
            // a client that does not take its answer in time goes without
            let _written: std::io::Result<()> = write_within(
                &mut asker.stream,
                &response.encode(),
                &self.clock,
                ANSWER_WITHIN,
            );
        }
    }
}
