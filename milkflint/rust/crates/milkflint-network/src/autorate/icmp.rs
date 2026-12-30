//! The probes' packets: ICMP echo (RFC 792 types 8 and 0) and timestamp
//! (13 and 14). Pure; what comes in is anybody's bytes.

use std::net::Ipv4Addr;

use milkflint_sys::icmp::checksum;

const ECHO_REPLY: u8 = 0;
const ECHO: u8 = 8;
const TIMESTAMP: u8 = 13;
const TIMESTAMP_REPLY: u8 = 14;

/// What kind of probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Echo,
    Timestamp,
}

/// The times a timestamp reply carries, in milliseconds since midnight UT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Times {
    pub originate: u32,
    pub receive: u32,
    pub transmit: u32,
}

/// A reply to a probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reply {
    pub source: Ipv4Addr,
    pub id: u16,
    pub seq: u16,
    /// `None` for an echo reply.
    pub times: Option<Times>,
}

/// A probe: an ICMP message without its IP header. `originate` goes in a
/// timestamp request (milliseconds since midnight UT).
pub fn request(kind: Kind, id: u16, seq: u16, originate: u32) -> Vec<u8> {
    let mut rest = [id.to_be_bytes(), seq.to_be_bytes()].concat();
    let code = match kind {
        Kind::Echo => ECHO,
        Kind::Timestamp => {
            rest.extend_from_slice(&originate.to_be_bytes());
            rest.extend_from_slice(&[0; 8]);
            TIMESTAMP
        }
    };
    // the checksum's own two bytes count as zero
    let sum = checksum(&[&[code, 0], rest.as_slice()].concat());
    [&[code, 0], sum.to_be_bytes().as_slice(), &rest].concat()
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..)?.first_chunk().map(|x| u16::from_be_bytes(*x))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..)?.first_chunk().map(|x| u32::from_be_bytes(*x))
}

/// Reads what a raw ICMP socket gives: an IPv4 packet, header and all.
/// `None` for anything but an intact echo or timestamp reply.
pub fn reply(packet: &[u8]) -> Option<Reply> {
    let first = *packet.first()?;
    let header = usize::from(first & 0x0F).checked_mul(4)?;
    let total = usize::from(u16_at(packet, 2)?);
    if first >> 4 != 4 || header < 20 || packet.get(9) != Some(&1) {
        return None;
    }
    let source = Ipv4Addr::from(*packet.get(12..)?.first_chunk::<4>()?);
    let icmp = packet.get(header..total)?;
    // a message with its checksum in it sums to all ones
    if icmp.len() < 8 || checksum(icmp) != 0 || icmp.get(1) != Some(&0) {
        return None;
    }
    let times = match *icmp.first()? {
        ECHO_REPLY => None,
        TIMESTAMP_REPLY => Some(Times {
            originate: u32_at(icmp, 8)?,
            receive: u32_at(icmp, 12)?,
            transmit: u32_at(icmp, 16)?,
        }),
        _ => return None,
    };
    Some(Reply {
        source,
        id: u16_at(icmp, 4)?,
        seq: u16_at(icmp, 6)?,
        times,
    })
}

/// An incoming packet as a reflector's reply would be: an IPv4 header and the
/// message, checksummed.
#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]
pub(super) fn packet(source: Ipv4Addr, kind: u8, id: u16, seq: u16, times: &[u32]) -> Vec<u8> {
    let mut message = vec![kind, 0, 0, 0];
    message.extend(id.to_be_bytes());
    message.extend(seq.to_be_bytes());
    message.extend(times.iter().flat_map(|t| t.to_be_bytes()));
    let sum = checksum(&message).to_be_bytes();
    message[2..4].copy_from_slice(&sum);
    let mut packet = vec![0x45, 0];
    packet.extend(u16::try_from(20 + message.len()).unwrap().to_be_bytes());
    packet.extend([0, 0, 0, 0, 64, 1, 0, 0]);
    packet.extend(source.octets());
    packet.extend([10, 0, 0, 2]);
    packet.extend(message);
    packet
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_byte_for_byte() {
        assert_eq!(
            request(Kind::Echo, 0x1234, 1, 99),
            [8, 0, 0xE5, 0xCA, 0x12, 0x34, 0, 1]
        );
        assert_eq!(
            request(Kind::Timestamp, 0x1234, 2, 0x0102_0304),
            [
                13, 0, 0xDC, 0xC3, 0x12, 0x34, 0, 2, 1, 2, 3, 4, 0, 0, 0, 0, 0, 0, 0, 0
            ]
        );
        // an odd length is summed with a zero byte
        assert_eq!(checksum(&[1, 2, 3]), !0x0402);
    }

    #[test]
    fn reads_replies() {
        let from = Ipv4Addr::new(9, 9, 9, 9);
        let echo = packet(from, ECHO_REPLY, 7, 8, &[]);
        let want = Reply {
            source: from,
            id: 7,
            seq: 8,
            times: None,
        };
        assert_eq!(reply(&echo), Some(want));
        // what a link pads a short frame with is left out
        let mut padded = echo;
        padded.extend([0xAA; 6]);
        assert_eq!(reply(&padded), Some(want));
        let stamped = packet(from, TIMESTAMP_REPLY, 7, 8, &[1, 2, 3]);
        let times = Times {
            originate: 1,
            receive: 2,
            transmit: 3,
        };
        assert_eq!(
            reply(&stamped),
            Some(Reply {
                times: Some(times),
                ..want
            })
        );
    }

    #[test]
    fn refuses_what_isnt_an_intact_reply() {
        let from = Ipv4Addr::new(9, 9, 9, 9);
        let good = packet(from, ECHO_REPLY, 7, 8, &[]);
        let broken = |at: usize, value: u8| {
            let mut p = good.clone();
            p[at] = value;
            p
        };
        // IPv6, a short header, another protocol, a bad checksum
        for bad in [
            broken(0, 0x65),
            broken(0, 0x44),
            broken(9, 17),
            broken(25, 1),
        ] {
            assert_eq!(reply(&bad), None, "{bad:?}");
        }
        // a request (our own, looped back), an error, a timestamp reply cut short
        for kind in [ECHO, TIMESTAMP, 3, TIMESTAMP_REPLY] {
            assert_eq!(reply(&packet(from, kind, 7, 8, &[])), None, "{kind}");
        }
        for end in 0..good.len() {
            assert_eq!(reply(&good[..end]), None, "{end}");
        }
    }

    proptest::proptest! {
        #[test]
        fn any_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..96)) {
            let _ = reply(&bytes);
        }
    }
}
