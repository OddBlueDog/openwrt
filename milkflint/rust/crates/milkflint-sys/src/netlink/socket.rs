//! A netlink socket: requests to the kernel, and what it sends.
//!
//! Only [`open`] is Linux's own: the rest is the same calls on any datagram
//! socket, so the tests play the kernel at the other end of a socket pair.

use std::io;
use std::os::fd::OwnedFd;
use std::time::Duration;

use rustix::io::Errno;
use rustix::net::sockopt::{self, Timeout};
use rustix::net::{RecvFlags, SendFlags};

/// Which of the kernel's parts is spoken to.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Protocol {
    /// Links, addresses, neighbours, qdiscs.
    Route,
    /// The families that register by name (nl80211).
    Generic,
    /// `nf_tables` and connection tracking.
    Netfilter,
}

/// How long a reply may take: the kernel answers at once, so this only
/// stops a wedged driver from stopping the caller.
const TIMEOUT: Duration = Duration::from_secs(2);
/// Room for the biggest datagram the kernel sends a dump in (32 KiB).
const BUF: usize = 32 * 1024;

/// A descriptor to the kernel, in its multicast groups `groups` (a bit
/// each, the first 32).
#[cfg(target_os = "linux")]
pub(crate) fn open(protocol: Protocol, groups: u32) -> io::Result<OwnedFd> {
    use rustix::net::{
        AddressFamily, SocketFlags, SocketType, bind, connect, netlink, socket_with,
    };

    let protocol = match protocol {
        Protocol::Route => None,
        Protocol::Generic => Some(netlink::GENERIC),
        Protocol::Netfilter => Some(netlink::NETFILTER),
    };
    let fd = socket_with(
        AddressFamily::NETLINK,
        SocketType::RAW,
        SocketFlags::CLOEXEC,
        protocol,
    )?;
    bind(&fd, &netlink::SocketAddrNetlink::new(0, groups))?;
    // to the kernel (port 0): then no other program can send to it
    connect(&fd, &netlink::SocketAddrNetlink::new(0, 0))?;
    Ok(fd)
}

/// Linux only: elsewhere an error.
#[cfg(not(target_os = "linux"))]
pub(crate) fn open(_: Protocol, _: u32) -> io::Result<OwnedFd> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "netlink is Linux's",
    ))
}

/// Has [`recv`] tell a datagram's whole length.
#[cfg(target_os = "linux")]
const WHOLE: RecvFlags = RecvFlags::TRUNC;
#[cfg(not(target_os = "linux"))]
const WHOLE: RecvFlags = RecvFlags::empty();

/// One datagram waiting on `fd`, cut to `buf`: its bytes there, and how many
/// it had.
pub(crate) fn recv(fd: &OwnedFd, buf: &mut [u8]) -> io::Result<(usize, usize)> {
    loop {
        match rustix::net::recv(fd, &mut *buf, WHOLE) {
            Err(Errno::INTR) => {}
            got => return Ok(got?),
        }
    }
}

/// A socket that waits for the kernel's answers.
#[derive(Debug)]
pub(crate) struct Socket {
    fd: OwnedFd,
    buf: Vec<u8>,
}

impl Socket {
    /// One from [`open`].
    pub(crate) fn new(fd: OwnedFd) -> io::Result<Self> {
        sockopt::set_socket_timeout(&fd, Timeout::Send, Some(TIMEOUT))?;
        let socket = Self {
            fd,
            buf: vec![0; BUF],
        };
        socket.wait_up_to(TIMEOUT)?;
        Ok(socket)
    }

    /// How long [`Socket::recv`] waits from now on (more than nothing).
    pub(crate) fn wait_up_to(&self, time: Duration) -> io::Result<()> {
        Ok(sockopt::set_socket_timeout(
            &self.fd,
            Timeout::Recv,
            Some(time),
        )?)
    }

    /// Sends the kernel one datagram.
    pub(crate) fn send(&self, message: &[u8]) -> io::Result<()> {
        let sent = rustix::net::send(&self.fd, message, SendFlags::empty())?;
        if sent == message.len() {
            Ok(())
        } else {
            Err(io::Error::other("short send"))
        }
    }

    /// The next datagram; `WouldBlock` when none came in time.
    pub(crate) fn recv(&mut self) -> io::Result<&[u8]> {
        let (got, full) = recv(&self.fd, &mut self.buf)?;
        if full > got {
            return Err(io::Error::other("netlink reply truncated"));
        }
        Ok(self.buf.get(..got).unwrap_or_default())
    }
}

/// A socket whose other end the test holds, to be the kernel.
#[cfg(test)]
pub(crate) fn pair() -> io::Result<(OwnedFd, std::os::unix::net::UnixDatagram)> {
    let (ours, kernel) = std::os::unix::net::UnixDatagram::pair()?;
    Ok((ours.into(), kernel))
}

#[cfg(test)]
#[allow(clippy::panic_in_result_fn, reason = "tests")]
mod tests {
    use super::*;

    #[test]
    fn a_datagram_each_way() -> io::Result<()> {
        let (fd, kernel) = pair()?;
        let mut socket = Socket::new(fd)?;
        socket.send(b"ask")?;
        let mut buf = [0; 8];
        assert_eq!(kernel.recv(&mut buf)?, 3);
        let _: usize = kernel.send(b"one")?;
        let _: usize = kernel.send(b"two")?;
        assert_eq!(socket.recv()?, b"one");
        assert_eq!(socket.recv()?, b"two");
        // nothing more: it waits no longer than it was told to
        socket.wait_up_to(Duration::from_millis(5))?;
        let late = socket.recv().map(<[u8]>::len);
        assert_eq!(late.map_err(|e| e.kind()), Err(io::ErrorKind::WouldBlock));
        drop(kernel);
        assert!(socket.send(b"ask").is_err());
        Ok(())
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn one_too_long_to_hold_is_an_error() -> io::Result<()> {
        let (fd, kernel) = pair()?;
        let mut socket = Socket::new(fd)?;
        let _: usize = kernel.send(&vec![1; BUF])?;
        assert_eq!(socket.recv()?.len(), BUF);
        let _: usize = kernel.send(&vec![1; BUF.saturating_add(1)])?;
        let cut = socket.recv().map(<[u8]>::len).map_err(|e| e.to_string());
        assert_eq!(cut, Err("netlink reply truncated".to_owned()));
        Ok(())
    }

    #[test]
    #[cfg(not(target_os = "linux"))]
    fn elsewhere_there_is_none() {
        for protocol in [Protocol::Route, Protocol::Generic, Protocol::Netfilter] {
            let kind = open(protocol, 0).map(drop).map_err(|e| e.kind());
            assert_eq!(kind, Err(io::ErrorKind::Unsupported));
        }
    }
}
