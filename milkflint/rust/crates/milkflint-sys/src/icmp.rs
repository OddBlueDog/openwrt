//! What the features that ping share: ICMP's checksum, and a raw ICMP
//! socket (IPv4) on one interface.

use std::io;
use std::net::UdpSocket;

/// The internet checksum (RFC 1071): the ones' complement of the ones'
/// complement sum. A message with its own checksum in it gives 0.
pub fn checksum(bytes: &[u8]) -> u16 {
    let mut sum = 0_u32;
    for pair in bytes.chunks(2) {
        let high = pair.first().copied().unwrap_or(0);
        let low = pair.get(1).copied().unwrap_or(0);
        sum = sum.wrapping_add(u32::from(u16::from_be_bytes([high, low])));
        // carried in as it goes, so it never overflows
        sum = (sum & 0xFFFF).wrapping_add(sum >> 16);
    }
    !u16::try_from(sum).unwrap_or(u16::MAX)
}

/// A non-blocking raw ICMP socket bound to `device`.
///
/// Its packets leave only through it, and it gives whole IP packets. It's a
/// [`UdpSocket`] for its `send_to` and `recv`, which are the same calls on
/// any datagram socket (the port of an address is ignored).
///
/// # Errors
/// The socket couldn't be made or bound (no such device; needs
/// `CAP_NET_RAW`).
#[cfg(target_os = "linux")]
pub fn open(device: &str) -> io::Result<UdpSocket> {
    use nix::sys::socket::{setsockopt, sockopt};
    use rustix::net::{AddressFamily, SocketFlags, SocketType, ipproto, socket_with};

    let fd = socket_with(
        AddressFamily::INET,
        SocketType::RAW,
        SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
        Some(ipproto::ICMP),
    )?;
    setsockopt(&fd, sockopt::BindToDevice, &device.into())?;
    Ok(UdpSocket::from(fd))
}

/// Linux only: elsewhere an error.
///
/// # Errors
/// Always.
#[cfg(not(target_os = "linux"))]
pub fn open(device: &str) -> io::Result<UdpSocket> {
    let _: &str = device;
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "raw ICMP on one device is Linux's",
    ))
}

#[cfg(test)]
#[allow(clippy::panic_in_result_fn, reason = "tests")]
mod tests {
    use super::*;

    #[test]
    fn checksums() {
        // RFC 1071's own example, then an odd byte at the end
        let example = [0x00, 0x01, 0xf2, 0x03, 0xf4, 0xf5, 0xf6, 0xf7];
        assert_eq!(checksum(&example), !0xddf2);
        assert_eq!(checksum(&[0x12]), !0x1200);
        assert_eq!(checksum(&[]), 0xffff);
        assert_eq!(checksum(&[0xff; 4000]), 0);
        let mut whole = example.to_vec();
        whole.extend_from_slice(&checksum(&example).to_be_bytes());
        assert_eq!(checksum(&whole), 0);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn an_echo_on_the_loopback() -> io::Result<()> {
        let socket = open("lo")?;
        socket.set_nonblocking(false)?;
        socket.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
        let mut ask = [8, 0, 0, 0, 0x12, 0x34, 0, 1];
        [ask[2], ask[3]] = checksum(&ask).to_be_bytes();
        let _: usize = socket.send_to(&ask, "127.0.0.1:0")?;
        // the request itself comes back too, before the kernel's answer
        for kind in [8, 0] {
            let mut buf = [0; 64];
            let n = socket.recv(&mut buf)?;
            let message = buf.get(20..n).unwrap_or_default();
            assert_eq!(message.first(), Some(&kind));
            assert_eq!(message.get(4..), ask.get(4..));
            assert_eq!(checksum(message), 0);
        }
        assert!(open("none0").is_err());
        Ok(())
    }

    #[test]
    #[cfg(not(target_os = "linux"))]
    fn elsewhere_there_is_none() {
        let kind = open("lo").map(drop).map_err(|e| e.kind());
        assert_eq!(kind, Err(io::ErrorKind::Unsupported));
    }
}
