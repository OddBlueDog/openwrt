//! UDP multicast on one interface at a time, and the interfaces' addresses.
//!
//! A [`Group`] socket is bound to its group's address and to one device, so
//! what it receives was sent to the group and arrived there, and what it
//! sends leaves there. Neither takes a privilege (Linux 5.7+ for binding to
//! a device), so a reader of packets from the network can run as nobody.

use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use nix::ifaddrs::getifaddrs;
use nix::net::if_::if_nametoindex;
use tokio::net::UdpSocket;

/// A network interface and its addresses, each with its prefix length.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Interface {
    pub name: String,
    pub index: u32,
    pub v4: Vec<(Ipv4Addr, u8)>,
    pub v6: Vec<(Ipv6Addr, u8)>,
}

/// Every interface that has an address, by name.
///
/// # Errors
/// The kernel wouldn't list them.
pub fn interfaces() -> io::Result<Vec<Interface>> {
    let mut all: BTreeMap<String, Interface> = BTreeMap::new();
    for entry in getifaddrs()? {
        let (Some(address), Some(netmask)) = (entry.address, entry.netmask) else {
            continue;
        };
        let v4 = address
            .as_sockaddr_in()
            .zip(netmask.as_sockaddr_in())
            .map(|(a, m)| (a.ip(), prefix(&m.ip().octets())));
        let v6 = address
            .as_sockaddr_in6()
            .zip(netmask.as_sockaddr_in6())
            .map(|(a, m)| (a.ip(), prefix(&m.ip().octets())));
        if v4.is_none() && v6.is_none() {
            continue;
        }
        let interface = all.entry(entry.interface_name).or_default();
        interface.v4.extend(v4);
        interface.v6.extend(v6);
    }
    let named = all.into_iter().map(|(name, interface)| Interface {
        index: if_nametoindex(name.as_str()).unwrap_or(0),
        name,
        ..interface
    });
    Ok(named.collect())
}

fn prefix(mask: &[u8]) -> u8 {
    let ones = mask.iter().map(|o| o.count_ones()).sum::<u32>();
    u8::try_from(ones).unwrap_or(u8::MAX)
}

/// A multicast group on one device.
pub trait Multicast: Send + Sync + 'static {
    /// The next packet sent to the group there, and who sent it. One longer
    /// than `buffer` is cut to fit it.
    fn receive(
        &self,
        buffer: &mut [u8],
    ) -> impl Future<Output = io::Result<(usize, SocketAddr)>> + Send;

    /// Sends `packet` to the group there.
    fn send(&self, packet: &[u8]) -> impl Future<Output = io::Result<()>> + Send;
}

/// The kernel's [`Multicast`].
#[derive(Debug)]
pub struct Group {
    socket: UdpSocket,
    to: SocketAddr,
}

impl Group {
    /// Joins `group` (at `port`) on `interface`, which needs an address of
    /// the group's family. What it sends isn't heard by this router's other
    /// sockets, and goes out with a hop limit of 255, as multicast DNS asks.
    ///
    /// # Errors
    /// No such device or address, or the port is taken for good.
    #[cfg(target_os = "linux")]
    pub fn join(interface: &Interface, group: IpAddr, port: u16) -> io::Result<Self> {
        use nix::sys::socket::{self, AddressFamily, SockFlag, SockType, sockopt};
        use std::ffi::OsString;
        use std::net::{SocketAddrV4, SocketAddrV6};
        use std::os::fd::AsRawFd as _;

        let to = match group {
            IpAddr::V4(g) => SocketAddr::V4(SocketAddrV4::new(g, port)),
            IpAddr::V6(g) => SocketAddr::V6(SocketAddrV6::new(g, port, 0, interface.index)),
        };
        let family = match group {
            IpAddr::V4(_) => AddressFamily::Inet,
            IpAddr::V6(_) => AddressFamily::Inet6,
        };
        let fd = socket::socket(
            family,
            SockType::Datagram,
            SockFlag::SOCK_CLOEXEC | SockFlag::SOCK_NONBLOCK,
            None,
        )?;
        // shared with the router's own responder, if it has one
        socket::setsockopt(&fd, sockopt::ReuseAddr, &true)?;
        socket::setsockopt(&fd, sockopt::ReusePort, &true)?;
        socket::setsockopt(&fd, sockopt::BindToDevice, &OsString::from(&interface.name))?;
        match to {
            SocketAddr::V4(a) => {
                socket::bind(fd.as_raw_fd(), &socket::SockaddrIn::from(a))?;
            }
            SocketAddr::V6(a) => {
                socket::setsockopt(&fd, sockopt::Ipv6V6Only, &true)?;
                socket::setsockopt(&fd, sockopt::Ipv6MulticastHops, &255)?;
                socket::bind(fd.as_raw_fd(), &socket::SockaddrIn6::from(a))?;
            }
        }
        let socket = std::net::UdpSocket::from(fd);
        match group {
            IpAddr::V4(g) => {
                let (own, _) = interface
                    .v4
                    .first()
                    .ok_or(io::ErrorKind::AddrNotAvailable)?;
                socket.join_multicast_v4(&g, own)?;
                socket.set_multicast_loop_v4(false)?;
                socket.set_multicast_ttl_v4(255)?;
            }
            IpAddr::V6(g) => {
                socket.join_multicast_v6(&g, interface.index)?;
                socket.set_multicast_loop_v6(false)?;
            }
        }
        Ok(Self {
            socket: UdpSocket::from_std(socket)?,
            to,
        })
    }

    /// # Errors
    /// Always: binding to a device is Linux's.
    #[cfg(not(target_os = "linux"))]
    pub fn join(_: &Interface, _: IpAddr, _: u16) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

impl Multicast for Group {
    async fn receive(&self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        self.socket.recv_from(buffer).await
    }

    async fn send(&self, packet: &[u8]) -> io::Result<()> {
        self.socket.send_to(packet, self.to).await.map(drop)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use super::*;

    #[test]
    fn netmasks_as_prefix_lengths() {
        assert_eq!(prefix(&[255, 255, 255, 0]), 24);
        assert_eq!(prefix(&[255; 16]), 128);
        assert_eq!(prefix(&[0; 4]), 0);
    }

    #[test]
    fn the_loopback_is_listed_with_its_address() {
        let all = interfaces().unwrap();
        let lo = all
            .iter()
            .find(|i| i.v4.contains(&(Ipv4Addr::LOCALHOST, 8)))
            .unwrap();
        assert!(lo.index > 0);
    }

    /// Between the two ends of `rust/coverage`'s link.
    #[tokio::test]
    #[cfg(target_os = "linux")]
    async fn a_groups_packets_on_one_device() {
        if std::env::var_os("MILKFLINT_LINUX").is_none() {
            return;
        }
        let all = interfaces().unwrap();
        let end = |name| all.iter().find(|i| i.name == name).unwrap();
        for group in ["224.0.0.251", "ff02::fb"] {
            let group = group.parse().unwrap();
            let near = Group::join(end("near"), group, 5353).unwrap();
            let far = Group::join(end("far"), group, 5353).unwrap();
            near.send(b"ask").await.unwrap();
            far.send(b"answer").await.unwrap();
            // each hears the other's first: never its own
            for (member, said) in [(&far, &b"ask"[..]), (&near, b"answer")] {
                let mut buf = [0; 32];
                let heard = member.receive(&mut buf);
                let heard = tokio::time::timeout(std::time::Duration::from_secs(5), heard);
                let (n, _) = heard.await.unwrap().unwrap();
                assert_eq!(buf.get(..n), Some(said), "{group}");
            }
        }
        let lo = end("lo");
        // no address of the family, and no such device
        let bare = Interface {
            name: "lo".to_owned(),
            index: lo.index,
            ..Interface::default()
        };
        let group = IpAddr::from([224, 0, 0, 251]);
        let none = Group::join(&bare, group, 5353).unwrap_err();
        assert_eq!(none.kind(), io::ErrorKind::AddrNotAvailable);
        let gone = Interface {
            name: "none0".to_owned(),
            ..lo.clone()
        };
        assert!(Group::join(&gone, group, 5353).is_err());
    }

    #[test]
    #[cfg(not(target_os = "linux"))]
    fn elsewhere_none_is_joined() {
        let group = IpAddr::from([224, 0, 0, 251]);
        let kind = Group::join(&Interface::default(), group, 5353).map_err(|e| e.kind());
        assert_eq!(kind.map(drop), Err(io::ErrorKind::Unsupported));
    }
}
