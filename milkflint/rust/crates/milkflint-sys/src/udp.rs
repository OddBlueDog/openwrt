//! UDP sockets whose packets can only leave one way.
//!
//! They carry a routing mark (`SO_MARK`, so a policy rule routes them) and
//! are bound to one interface (`SO_BINDTODEVICE`, so with that interface
//! gone they can't leave at all). The VPN watcher's probe goes through the
//! tunnel this way and is never answered over the WAN.

use std::io;
use std::net::{SocketAddr, UdpSocket};

/// A non-blocking UDP socket for `to`'s address family, its packets
/// marked with `mark` and sent only through `device`.
///
/// # Errors
/// The socket couldn't be made or an option set (no such device; the mark
/// needs `CAP_NET_ADMIN`).
#[cfg(target_os = "linux")]
pub fn marked(to: &SocketAddr, mark: u32, device: &str) -> io::Result<UdpSocket> {
    use nix::sys::socket::{self, AddressFamily, SockFlag, SockType, sockopt};
    use std::ffi::OsString;

    let family = match to {
        SocketAddr::V4(_) => AddressFamily::Inet,
        SocketAddr::V6(_) => AddressFamily::Inet6,
    };
    let fd = socket::socket(
        family,
        SockType::Datagram,
        SockFlag::SOCK_CLOEXEC | SockFlag::SOCK_NONBLOCK,
        None,
    )?;
    socket::setsockopt(&fd, sockopt::Mark, &mark)?;
    socket::setsockopt(&fd, sockopt::BindToDevice, &OsString::from(device))?;
    Ok(UdpSocket::from(fd))
}

/// A blocking UDP (IPv4) socket whose packets leave only through `device`.
///
/// Unmarked: dnsmasq's `dhcp_release` makes its socket this way, so a
/// packet it sends to the router's own address on that device is delivered
/// as having arrived on it.
///
/// # Errors
/// The socket couldn't be made or bound (no such device; binding needs
/// `CAP_NET_RAW`).
#[cfg(target_os = "linux")]
pub fn bound_v4(device: &str) -> io::Result<UdpSocket> {
    use nix::sys::socket::{self, AddressFamily, SockFlag, SockType, sockopt};
    use std::ffi::OsString;

    let fd = socket::socket(
        AddressFamily::Inet,
        SockType::Datagram,
        SockFlag::SOCK_CLOEXEC,
        None,
    )?;
    socket::setsockopt(&fd, sockopt::BindToDevice, &OsString::from(device))?;
    Ok(UdpSocket::from(fd))
}

/// Linux only: elsewhere an error.
///
/// # Errors
/// Always.
#[cfg(not(target_os = "linux"))]
pub fn bound_v4(device: &str) -> io::Result<UdpSocket> {
    let _: &str = device;
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "SO_BINDTODEVICE is Linux's",
    ))
}

/// Linux only: elsewhere an error.
///
/// # Errors
/// Always.
#[cfg(not(target_os = "linux"))]
pub fn marked(to: &SocketAddr, mark: u32, device: &str) -> io::Result<UdpSocket> {
    let _: (&SocketAddr, u32, &str) = (to, mark, device);
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "SO_MARK and SO_BINDTODEVICE are Linux's",
    ))
}

#[cfg(test)]
#[allow(clippy::panic_in_result_fn, reason = "tests")]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "linux")]
    fn packets_leave_by_the_device_named() -> io::Result<()> {
        for home in ["127.0.0.1:0", "[::1]:0"] {
            let there = UdpSocket::bind(home)?;
            let to = there.local_addr()?;
            let mut sockets = vec![marked(&to, 0x1000_0000, "lo")?];
            if to.is_ipv4() {
                sockets.push(bound_v4("lo")?);
            }
            for from in sockets {
                let _: usize = from.send_to(b"hi", to)?;
                let mut buf = [0; 8];
                assert_eq!(there.recv(&mut buf)?, 2);
            }
        }
        Ok(())
    }

    #[test]
    fn a_device_that_isnt_there() {
        let to = SocketAddr::from(([127, 0, 0, 1], 9));
        assert!(marked(&to, 1, "none0").is_err() && bound_v4("none0").is_err());
    }
}
