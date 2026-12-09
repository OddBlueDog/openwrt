//! Sockets: the front's ports, where each datagram says which address it
//! arrived on, its legs to the resolver on loopback, and the control
//! socket.
//!
//! What the standard library cannot open is opened here with `nix`: an
//! IPv6 socket that is IPv6 alone, a connection that is not waited for,
//! datagrams with their packet information. Each is handed on as the
//! standard library's own type wherever one exists, so the front reads
//! and writes through `std`; only datagrams to and from devices go
//! through [`Datagrams`], because their packet information has no `std`
//! form.
//!
//! An answer leaves from the address its query arrived on, as dnsmasq
//! does it: for IPv4 the address alone (the kernel picks the interface by
//! its routes), for IPv6 the address and the interface it came in on,
//! which a link-local device needs. The redirect's way back therefore
//! never depends on the kernel choosing, among the bridge's several
//! addresses, the one the device asked.
//!
//! Nothing here allocates once a socket is open: a datagram is read into
//! the caller's buffer with its packet information on the stack, and
//! sent with `sendmmsg` through headers made when the socket was
//! (`sendmsg` in `nix` allocates its control buffer on every call).

use core::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::io::{IoSlice, IoSliceMut};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::Path;

use nix::errno::Errno;
use nix::libc;
use nix::sys::socket::{
    AddressFamily, Backlog, ControlMessage, ControlMessageOwned, MsgFlags, MultiHeaders, SockFlag,
    SockType, SockaddrIn, SockaddrIn6, SockaddrLike, bind, connect as start_connect,
    listen as start_listening, recvmsg, sendmmsg, setsockopt, socket, sockopt,
};

use crate::{Error, system};

/// Connections a TCP port keeps waiting to be accepted.
const BACKLOG: i32 = 64;

/// What a socket of the front is opened with: it never blocks, and no
/// program the front might start inherits it.
const FLAGS: SockFlag = SockFlag::SOCK_NONBLOCK.union(SockFlag::SOCK_CLOEXEC);

/// Room for one control message of packet information, either family's,
/// aligned as the kernel's headers are.
#[repr(C, align(8))]
struct ControlSpace([u8; 64]);

/// How one family's answers are sent: a header made once, with room for
/// exactly one control message of that family's packet information (a
/// second, empty one the kernel would refuse).
#[derive(Debug)]
enum Headers {
    V4(MultiHeaders<SockaddrIn>),
    V6(MultiHeaders<SockaddrIn6>),
}

/// Datagrams to and from devices, on one port and in one family.
#[derive(Debug)]
pub struct Datagrams {
    socket: UdpSocket,
    headers: Headers,
}

/// How a datagram arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arrival {
    /// Its length, from the start of the buffer it was read into.
    pub len: usize,
    /// Who sent it. A link-local IPv6 sender's scope is its interface.
    pub from: SocketAddr,
    /// The address it was sent to: what its answer must leave from.
    pub to: IpAddr,
    /// The interface it came in on.
    pub interface: u32,
}

impl Datagrams {
    /// Opens a socket for devices' datagrams on `address`. An IPv6 one
    /// takes IPv6 alone: IPv4 has a socket of its own.
    ///
    /// # Errors
    ///
    /// [`Error::System`] if the socket cannot be opened or bound.
    pub fn bind(address: SocketAddr) -> Result<Self, Error> {
        let opening = system("opening a UDP socket for devices");
        let (fd, headers) = match address {
            SocketAddr::V4(v4) => {
                let fd = socket(AddressFamily::Inet, SockType::Datagram, FLAGS, None)
                    .map_err(&opening)?;
                setsockopt(&fd, sockopt::Ipv4PacketInfo, &true).map_err(&opening)?;
                bind(fd.as_raw_fd(), &SockaddrIn::from(v4))
                    .map_err(system("binding a UDP port"))?;
                let space = nix::cmsg_space!(libc::in_pktinfo);
                (fd, Headers::V4(MultiHeaders::preallocate(1, Some(space))))
            }
            SocketAddr::V6(v6) => {
                let fd = socket(AddressFamily::Inet6, SockType::Datagram, FLAGS, None)
                    .map_err(&opening)?;
                setsockopt(&fd, sockopt::Ipv6V6Only, &true).map_err(&opening)?;
                setsockopt(&fd, sockopt::Ipv6RecvPacketInfo, &true).map_err(&opening)?;
                bind(fd.as_raw_fd(), &SockaddrIn6::from(v6))
                    .map_err(system("binding a UDP port"))?;
                let space = nix::cmsg_space!(libc::in6_pktinfo);
                (fd, Headers::V6(MultiHeaders::preallocate(1, Some(space))))
            }
        };
        Ok(Self {
            socket: UdpSocket::from(fd),
            headers,
        })
    }

    /// The address the socket is bound to.
    ///
    /// # Errors
    ///
    /// [`Error::System`] if the system cannot say.
    pub fn local_addr(&self) -> Result<SocketAddr, Error> {
        self.socket
            .local_addr()
            .map_err(system("reading a socket's address"))
    }

    /// Reads one datagram into `buffer`. `None` when none is waiting.
    ///
    /// # Errors
    ///
    /// [`Error::System`] if the read fails, or the datagram was longer
    /// than `buffer`; [`Error::NoPacketInfo`] if it came without the
    /// address it was sent to. The datagram is gone either way.
    pub fn receive(&self, buffer: &mut [u8]) -> Result<Option<Arrival>, Error> {
        let mut space = ControlSpace([0; 64]);
        let mut parts = [IoSliceMut::new(buffer)];
        let fd = self.socket.as_raw_fd();
        let control = Some(space.0.as_mut_slice());
        let read = match self.headers {
            Headers::V4(_) => recvmsg::<SockaddrIn>(fd, &mut parts, control, MsgFlags::empty())
                .map(|message| arrival(&message, message.address.map(SocketAddrV4::from))),
            Headers::V6(_) => recvmsg::<SockaddrIn6>(fd, &mut parts, control, MsgFlags::empty())
                .map(|message| arrival(&message, message.address.map(SocketAddrV6::from))),
        };
        match read {
            Ok(arrived) => arrived.map(Some),
            Err(Errno::EAGAIN | Errno::EINTR) => Ok(None),
            Err(errno) => Err(system("reading a datagram")(errno)),
        }
    }

    /// Sends `packet` to `to`, from the address `from` and, for IPv6, out
    /// of interface `interface`: the [`Arrival`] of the query it answers.
    ///
    /// # Errors
    ///
    /// [`Error::Family`] if `to`, `from` and the socket are not all of one
    /// family; [`Error::System`] if the system does not take the datagram.
    pub fn send(
        &mut self,
        packet: &[u8],
        to: SocketAddr,
        from: IpAddr,
        interface: u32,
    ) -> Result<(), Error> {
        let fd = self.socket.as_raw_fd();
        let parts = [[IoSlice::new(packet)]];
        let sent = match (&mut self.headers, to, from) {
            (Headers::V4(headers), SocketAddr::V4(to), IpAddr::V4(from)) => {
                // as dnsmasq: the source address, and no interface
                let info = libc::in_pktinfo {
                    ipi_ifindex: 0,
                    ipi_spec_dst: libc::in_addr {
                        s_addr: u32::from(from).to_be(),
                    },
                    ipi_addr: libc::in_addr { s_addr: 0 },
                };
                let control = [ControlMessage::Ipv4PacketInfo(&info)];
                let address = [Some(SockaddrIn::from(to))];
                sendmmsg(fd, headers, &parts, address, control, MsgFlags::empty()).map(drop)
            }
            (Headers::V6(headers), SocketAddr::V6(to), IpAddr::V6(from)) => {
                let info = libc::in6_pktinfo {
                    ipi6_addr: libc::in6_addr {
                        s6_addr: from.octets(),
                    },
                    ipi6_ifindex: interface,
                };
                let control = [ControlMessage::Ipv6PacketInfo(&info)];
                let address = [Some(SockaddrIn6::from(to))];
                sendmmsg(fd, headers, &parts, address, control, MsgFlags::empty()).map(drop)
            }
            _ => return Err(Error::Family),
        };
        sent.map_err(system("sending a datagram"))
    }
}

impl AsFd for Datagrams {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.socket.as_fd()
    }
}

/// What a received message came to: its sender, and the address and
/// interface of its packet information.
fn arrival<S: SockaddrLike>(
    message: &nix::sys::socket::RecvMsg<'_, '_, S>,
    from: Option<impl Into<SocketAddr>>,
) -> Result<Arrival, Error> {
    if message.flags.contains(MsgFlags::MSG_TRUNC) {
        return Err(Error::System {
            what: "reading a datagram longer than the buffer",
            source: std::io::Error::from(Errno::EMSGSIZE),
        });
    }
    let from = from.map(Into::into).ok_or(Error::NoPacketInfo)?;
    let mut info = None;
    for control in message
        .cmsgs()
        .map_err(system("reading a datagram's packet information"))?
    {
        info = match control {
            ControlMessageOwned::Ipv4PacketInfo(packet) => Some((
                IpAddr::V4(Ipv4Addr::from(u32::from_be(packet.ipi_spec_dst.s_addr))),
                u32::try_from(packet.ipi_ifindex).unwrap_or(0),
            )),
            ControlMessageOwned::Ipv6PacketInfo(packet) => Some((
                IpAddr::V6(Ipv6Addr::from(packet.ipi6_addr.s6_addr)),
                packet.ipi6_ifindex,
            )),
            _ => info,
        };
    }
    let (to, interface) = info.ok_or(Error::NoPacketInfo)?;
    Ok(Arrival {
        len: message.bytes,
        from,
        to,
        interface,
    })
}

/// A socket of the resolver's on loopback, on `port`: where the front
/// passes on the lookups it does not answer itself. Connected, so only
/// that port's answers are read from it.
///
/// # Errors
///
/// [`Error::System`] if it cannot be opened.
pub fn resolver(port: u16) -> Result<UdpSocket, Error> {
    let opening = system("opening a UDP socket to the resolver");
    let socket = UdpSocket::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).map_err(&opening)?;
    socket
        .connect(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
        .map_err(&opening)?;
    socket.set_nonblocking(true).map_err(&opening)?;
    Ok(socket)
}

/// Opens a TCP port for devices on `address`. An IPv6 one takes IPv6
/// alone.
///
/// # Errors
///
/// [`Error::System`] if it cannot be opened, bound or listened on.
pub fn listen(address: SocketAddr) -> Result<TcpListener, Error> {
    let opening = system("opening a TCP port for devices");
    let fd = stream_socket(address).map_err(&opening)?;
    if address.is_ipv6() {
        setsockopt(&fd, sockopt::Ipv6V6Only, &true).map_err(&opening)?;
    }
    // a restarted front takes its port back at once
    setsockopt(&fd, sockopt::ReuseAddr, &true).map_err(&opening)?;
    let bound = match address {
        SocketAddr::V4(v4) => bind(fd.as_raw_fd(), &SockaddrIn::from(v4)),
        SocketAddr::V6(v6) => bind(fd.as_raw_fd(), &SockaddrIn6::from(v6)),
    };
    bound.map_err(system("binding a TCP port"))?;
    let backlog = Backlog::new(BACKLOG).map_err(&opening)?;
    start_listening(&fd, backlog).map_err(&opening)?;
    Ok(TcpListener::from(fd))
}

/// Takes a device's connection off `listener`, if one is waiting: its
/// stream, which does not block and has room to send `send_room` octets
/// at once, and who it is. `None` when none is.
///
/// # Errors
///
/// [`Error::System`] if the system fails to hand it over.
pub fn accept(
    listener: &TcpListener,
    send_room: usize,
) -> Result<Option<(TcpStream, SocketAddr)>, Error> {
    let (stream, peer) = match listener.accept() {
        Ok(accepted) => accepted,
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock
                    | std::io::ErrorKind::Interrupted
                    | std::io::ErrorKind::ConnectionAborted
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(system("taking a TCP connection")(error)),
    };
    stream
        .set_nonblocking(true)
        .map_err(system("preparing a TCP connection"))?;
    setsockopt(&stream, sockopt::SndBuf, &send_room)
        .map_err(system("preparing a TCP connection"))?;
    Ok(Some((stream, peer)))
}

/// Starts a TCP connection to `address` and returns at once. The stream
/// becomes writable when the connection is made, and then says through
/// [`TcpStream::take_error`] whether it was.
///
/// # Errors
///
/// [`Error::System`] if it cannot even be started.
pub fn connect(address: SocketAddr) -> Result<TcpStream, Error> {
    let opening = system("connecting to the resolver over TCP");
    let fd = stream_socket(address).map_err(&opening)?;
    let started = match address {
        SocketAddr::V4(v4) => start_connect(fd.as_raw_fd(), &SockaddrIn::from(v4)),
        SocketAddr::V6(v6) => start_connect(fd.as_raw_fd(), &SockaddrIn6::from(v6)),
    };
    match started {
        Ok(()) | Err(Errno::EINPROGRESS) => Ok(TcpStream::from(fd)),
        Err(errno) => Err(opening(errno)),
    }
}

fn stream_socket(address: SocketAddr) -> Result<OwnedFd, Errno> {
    let family = if address.is_ipv6() {
        AddressFamily::Inet6
    } else {
        AddressFamily::Inet
    };
    socket(family, SockType::Stream, FLAGS, None)
}

/// Opens the control socket at `path`, readable and writable by its owner
/// and group alone, in place of one a front before left behind.
///
/// # Errors
///
/// [`Error::System`] if it cannot be made.
pub fn control(path: &Path) -> Result<UnixListener, Error> {
    let opening = system("opening the control socket");
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(opening(error)),
        Ok(()) | Err(_) => {}
    }
    let listener = UnixListener::bind(path).map_err(&opening)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o660)).map_err(&opening)?;
    listener.set_nonblocking(true).map_err(&opening)?;
    Ok(listener)
}
