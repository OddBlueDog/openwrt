//! Datagram sockets with the kernel's receive time (`SO_TIMESTAMP`).
//!
//! Used for ICMP echo (raw) and UDP probes, non-blocking, waited on with a
//! deadline. A reply's time is the kernel's, so a busy moment in userspace
//! does not add to it.
//!
//! The socket is handed to tokio's reactor as a [`tokio::net::UdpSocket`]
//! (only its readiness is used from it); sending and receiving go through
//! `sendto`/`recvmsg` on its descriptor.

use std::io::{self, IoSliceMut};
use std::net::SocketAddr;
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::time::Duration;

use milkflint_core::uc;
use nix::sys::socket::{
    self, AddressFamily, ControlMessageOwned, MsgFlags, SockFlag, SockProtocol, SockType,
    SockaddrStorage, sockopt,
};
use tokio::io::Interest;
use tokio::net::UdpSocket;

/// A socket whose datagrams come with their receive time.
#[derive(Debug)]
pub struct Stamped(UdpSocket);

/// A datagram and when the kernel received it (wall clock, ms).
pub type Datagram = (Vec<u8>, Option<f64>);

impl Stamped {
    /// ICMP over IPv4, raw (the IP header comes with each reply).
    ///
    /// # Errors
    /// No raw sockets (not root), or no IPv4.
    pub fn icmp() -> io::Result<Self> {
        Self::open(AddressFamily::Inet, SockType::Raw, Some(SockProtocol::Icmp))
    }

    /// UDP over IPv4, or IPv6.
    ///
    /// # Errors
    /// The family isn't there.
    pub fn udp(v6: bool) -> io::Result<Self> {
        let family = if v6 {
            AddressFamily::Inet6
        } else {
            AddressFamily::Inet
        };
        Self::open(family, SockType::Datagram, None)
    }

    fn open(family: AddressFamily, ty: SockType, proto: Option<SockProtocol>) -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        let flags = SockFlag::SOCK_CLOEXEC | SockFlag::SOCK_NONBLOCK;
        #[cfg(not(target_os = "linux"))]
        let flags = SockFlag::empty();

        let fd: OwnedFd = socket::socket(family, ty, flags, proto)?;
        #[cfg(not(target_os = "linux"))]
        rustix::io::fcntl_setfd(&fd, rustix::io::FdFlags::CLOEXEC)?;
        socket::setsockopt(&fd, sockopt::ReceiveTimestamp, &true)?;
        let std_sock = std::net::UdpSocket::from(fd);
        #[cfg(not(target_os = "linux"))]
        std_sock.set_nonblocking(true)?;
        Ok(Self(UdpSocket::from_std(std_sock)?))
    }

    /// Sends `buf` to `to` (port 0 for ICMP); `false` when it couldn't.
    pub fn send_to(&self, buf: &[u8], to: SocketAddr) -> bool {
        let addr = SockaddrStorage::from(to);
        socket::sendto(self.0.as_raw_fd(), buf, &addr, MsgFlags::empty()).is_ok()
    }

    /// The next datagram waiting, written into `buf`: `(bytes, receive_time)`,
    /// or `None` when none is waiting.
    pub fn recv_into(&self, buf: &mut [u8]) -> Option<(usize, Option<f64>)> {
        self.0
            .try_io(Interest::READABLE, || {
                let mut cmsg = nix::cmsg_space!(nix::sys::time::TimeVal);
                let mut iov = [IoSliceMut::new(buf)];
                let msg = socket::recvmsg::<SockaddrStorage>(
                    self.0.as_raw_fd(),
                    &mut iov,
                    Some(&mut cmsg),
                    MsgFlags::empty(),
                )?;
                let mut at = None;
                if let Ok(list) = msg.cmsgs() {
                    for c in list {
                        if let ControlMessageOwned::ScmTimestamp(tv) = c {
                            #[allow(
                                clippy::useless_conversion,
                                reason = "timeval fields are i32 on macOS and i64 on aarch64 Linux"
                            )]
                            let (sec, usec) = (i64::from(tv.tv_sec()), i64::from(tv.tv_usec()));
                            at = Some(wall_ms(sec, usec));
                        }
                    }
                }
                Ok((msg.bytes, at))
            })
            .ok()
    }

    /// The next datagram waiting (up to `max` bytes of it), `None` when
    /// none is.
    pub fn recv(&self, max: usize) -> Option<Datagram> {
        let mut buf = vec![0_u8; max];
        let (n, at) = self.recv_into(&mut buf)?;
        buf.truncate(n);
        Some((buf, at))
    }

    /// Waits until a datagram is there or `timeout` passes.
    pub async fn wait(&self, timeout: Duration) {
        drop(tokio::time::timeout(timeout, self.0.readable()).await);
    }
}

/// `sec * 1000 + usec / 1000.0`, as ucode added them.
const fn wall_ms(sec: i64, usec: i64) -> f64 {
    uc::f64_of(sec.saturating_mul(1000)) + uc::f64_of(usec) / 1000.0
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::float_cmp,
    reason = "tests"
)]
mod tests {
    use super::*;

    #[test]
    fn receive_times() {
        assert_eq!(wall_ms(1_700_000_000, 250_500), 1_700_000_000_250.5);
    }

    #[tokio::test]
    async fn udp_datagrams_come_with_their_time() -> io::Result<()> {
        let a = Stamped::udp(false)?;
        let b = std::net::UdpSocket::bind("127.0.0.1:0")?;
        assert!(a.send_to(b"hi", b.local_addr()?));
        let mut buf = [0_u8; 8];
        let (n, from) = b.recv_from(&mut buf)?;
        assert_eq!(buf.get(..n), Some(&b"hi"[..]));
        let _ = b.send_to(b"back", from)?;
        a.wait(Duration::from_secs(5)).await;
        let (data, at) = a.recv(1500).unwrap_or_default();
        assert_eq!(data, b"back");
        assert!(at.is_some_and(|t| t > 1e12));
        assert!(a.recv(1500).is_none());
        Ok(())
    }

    /// The kernel answers a ping to itself.
    #[tokio::test]
    async fn a_ping_and_its_answer() {
        if std::env::var_os("MILKFLINT_LINUX").is_none() {
            return;
        }
        let ping = Stamped::icmp().unwrap();
        // an echo request, its checksum over the type and the number
        assert!(ping.send_to(&[8, 0, 0xf7, 0xf8, 0, 7, 0, 0], ([127, 0, 0, 1], 0).into()));
        let answered = async {
            loop {
                ping.wait(Duration::from_secs(5)).await;
                let (data, at) = ping.recv(1500).unwrap();
                // the request itself is heard too; the reply's type is 0
                if data.get(20) == Some(&0) {
                    return (data, at);
                }
            }
        };
        let (data, at) = tokio::time::timeout(Duration::from_secs(5), answered)
            .await
            .unwrap();
        assert_eq!(data.get(24..26), Some(&[0, 7][..]));
        assert!(at.is_some());
        let v6 = Stamped::udp(true).unwrap();
        assert!(v6.send_to(b"hi", "[::1]:9".parse().unwrap()));
    }
}
