//! CAKE's qdiscs over rtnetlink: a dump of them (`RTM_GETQDISC`), and a
//! change of one's speed alone, as `tc qdisc change … cake bandwidth …`
//! makes it (`struct tcmsg`, `linux/rtnetlink.h`, `linux/pkt_sched.h`).

use std::io;

use super::wire::{F_ACK, F_DUMP, F_REQUEST, attribute, attributes, message, u32_of, u64_of};

pub(super) const RTM_NEWQDISC: u16 = 36;
const RTM_GETQDISC: u16 = 38;
/// `struct tcmsg`: family, 3 pad bytes, ifindex, handle, parent, info.
const TCMSG_LEN: usize = 20;
const TC_H_ROOT: u32 = 0xFFFF_FFFF;
const TCA_KIND: u16 = 1;
const TCA_OPTIONS: u16 = 2;
/// A size table (tc's `stab`).
const TCA_STAB: u16 = 8;
const TCA_CAKE_BASE_RATE64: u16 = 2;
const TCA_CAKE_AUTORATE: u16 = 9;

/// The qdisc's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Cake,
    /// One CAKE over a device's transmit queues.
    CakeMq,
}

impl Kind {
    const fn name(self) -> &'static [u8] {
        match self {
            Self::Cake => b"cake\0",
            Self::CakeMq => b"cake_mq\0",
        }
    }
}

/// A CAKE at the root of a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cake {
    pub ifindex: u32,
    pub handle: u32,
    pub kind: Kind,
    /// Bytes a second; 0 is unlimited.
    pub rate: u64,
    /// CAKE sets its own speed (`autorate-ingress`).
    pub autorate: bool,
    /// It has a size table, which the kernel drops at any change that
    /// doesn't bring it again (`qdisc_change()`), and doesn't give out.
    pub size_table: bool,
}

/// The root CAKE in an `RTM_NEWQDISC` message's body, if it is one.
pub(super) fn parse(body: &[u8]) -> Option<Cake> {
    let (header, attrs) = body.split_at_checked(TCMSG_LEN)?;
    let field = |at: usize| u32_of(header.get(at..)?);
    if field(12)? != TC_H_ROOT {
        return None;
    }
    let mut kind = None;
    let mut options: &[u8] = &[];
    let mut size_table = false;
    for (of, data) in attributes(attrs) {
        match of {
            TCA_KIND => {
                kind = [Kind::Cake, Kind::CakeMq]
                    .into_iter()
                    .find(|k| k.name() == data);
            }
            TCA_OPTIONS => options = data,
            TCA_STAB => size_table = true,
            _ => {}
        }
    }
    let mut cake = Cake {
        ifindex: field(4)?,
        handle: field(8)?,
        kind: kind?,
        rate: 0,
        autorate: false,
        size_table,
    };
    for (of, data) in attributes(options) {
        match of {
            TCA_CAKE_BASE_RATE64 => cake.rate = u64_of(data)?,
            TCA_CAKE_AUTORATE => cake.autorate = u32_of(data)? != 0,
            _ => {}
        }
    }
    Some(cake)
}

/// The dump of every device's qdiscs.
fn dump_request(seq: u32) -> Vec<u8> {
    message(RTM_GETQDISC, F_REQUEST | F_DUMP, seq, &[0; TCMSG_LEN])
}

/// A change of `cake`'s speed alone, to `rate` bytes a second.
///
/// It carries that attribute only, so every other setting stays. No create or replace
/// flag, and the qdisc named by its handle and kind: where another has
/// taken its place, the kernel refuses.
fn rate_request(cake: &Cake, rate: u64, seq: u32) -> Vec<u8> {
    let mut body = vec![0_u8; 4];
    body.extend_from_slice(&cake.ifindex.to_ne_bytes());
    body.extend_from_slice(&cake.handle.to_ne_bytes());
    body.extend_from_slice(&TC_H_ROOT.to_ne_bytes());
    body.extend_from_slice(&0_u32.to_ne_bytes());
    attribute(&mut body, TCA_KIND, cake.kind.name());
    let mut options = Vec::new();
    attribute(&mut options, TCA_CAKE_BASE_RATE64, &rate.to_ne_bytes());
    attribute(&mut body, TCA_OPTIONS, &options);
    message(RTM_NEWQDISC, F_REQUEST | F_ACK, seq, &body)
}

/// Every device's root CAKE.
///
/// # Errors
/// No netlink socket (not Linux), or the kernel's error.
pub fn all() -> io::Result<Vec<Cake>> {
    super::ask(&dump_request(1)).map(|b| b.cakes)
}

/// Changes `cake`'s speed. Needs `CAP_NET_ADMIN`.
///
/// # Errors
/// No netlink socket (not Linux), or the kernel's error: the qdisc is gone,
/// or another one now.
pub fn set_rate(cake: &Cake, rate: u64) -> io::Result<()> {
    super::ask(&rate_request(cake, rate, 1)).map(drop)
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects, reason = "tests")]
mod tests {
    use super::super::Batch;
    use super::*;

    fn read(dump: &[u8]) -> Batch {
        let mut b = Batch::default();
        drop(b.read(dump));
        b
    }

    /// The message written out byte for byte (a little-endian machine, as
    /// both the router and the build machines are).
    #[cfg(target_endian = "little")]
    #[test]
    fn a_change_carries_the_speed_and_nothing_else() {
        let cake = Cake {
            ifindex: 7,
            handle: 0x8001_0000,
            kind: Kind::CakeMq,
            rate: 0,
            autorate: false,
            size_table: false,
        };
        #[rustfmt::skip]
        let want: &[u8] = &[
            // nlmsghdr: 64 bytes, RTM_NEWQDISC, REQUEST | ACK, seq 3, pid 0
            64, 0, 0, 0,  36, 0,  5, 0,  3, 0, 0, 0,  0, 0, 0, 0,
            // tcmsg: family and pad, ifindex, handle, parent root, info
            0, 0, 0, 0,  7, 0, 0, 0,  0, 0, 1, 0x80,  0xFF, 0xFF, 0xFF, 0xFF,  0, 0, 0, 0,
            // TCA_KIND "cake_mq"
            12, 0,  1, 0,  b'c', b'a', b'k', b'e', b'_', b'm', b'q', 0,
            // TCA_OPTIONS { TCA_CAKE_BASE_RATE64 1250000 }
            16, 0,  2, 0,  12, 0,  2, 0,  0xD0, 0x12, 0x13, 0, 0, 0, 0, 0,
        ];
        assert_eq!(rate_request(&cake, 1_250_000, 3), want);
        let plain = rate_request(
            &Cake {
                kind: Kind::Cake,
                ..cake
            },
            1,
            3,
        );
        // "cake" and its NUL, padded to 8
        assert_eq!(
            plain.get(36..48),
            Some(&[9, 0, 1, 0, b'c', b'a', b'k', b'e', 0, 0, 0, 0][..])
        );
    }

    #[cfg(target_endian = "little")]
    #[test]
    fn the_dump_request_is_36_bytes() {
        let mut want = vec![36, 0, 0, 0, 38, 0, 1, 3, 1, 0, 0, 0, 0, 0, 0, 0];
        want.resize(36, 0);
        assert_eq!(dump_request(1), want);
    }

    fn qdisc(ifindex: u32, parent: u32, kind: &[u8], rate: u64, more: &[(u16, &[u8])]) -> Vec<u8> {
        let mut body = vec![0_u8; 4];
        for n in [ifindex, 0x8001_0000, parent, 2] {
            body.extend_from_slice(&n.to_ne_bytes());
        }
        attribute(&mut body, TCA_KIND, kind);
        let mut options = Vec::new();
        attribute(&mut options, TCA_CAKE_BASE_RATE64, &rate.to_ne_bytes());
        attribute(&mut options, TCA_CAKE_AUTORATE, &0_u32.to_ne_bytes());
        attribute(&mut body, TCA_OPTIONS, &options);
        for (of, data) in more {
            attribute(&mut body, *of, data);
        }
        message(RTM_NEWQDISC, 2, 1, &body)
    }

    #[test]
    fn reads_the_root_cakes_of_a_dump() {
        let mut dump = qdisc(3, TC_H_ROOT, b"cake\0", 2_500_000, &[]);
        dump.extend(qdisc(4, TC_H_ROOT, b"fq_codel\0", 1, &[]));
        // a cake_mq's sub-queue
        dump.extend(qdisc(5, 0x8001_0001, b"cake\0", 1, &[]));
        dump.extend(qdisc(5, TC_H_ROOT, b"cake_mq\0", 0, &[(TCA_STAB, &[0; 4])]));
        let cake = Cake {
            ifindex: 3,
            handle: 0x8001_0000,
            kind: Kind::Cake,
            rate: 2_500_000,
            autorate: false,
            size_table: false,
        };
        let mq = Cake {
            ifindex: 5,
            kind: Kind::CakeMq,
            rate: 0,
            size_table: true,
            ..cake
        };
        assert_eq!(read(&dump).cakes, [cake, mq]);
        // cut short anywhere, it never panics
        for end in 0..dump.len() {
            drop(read(dump.get(..end).unwrap_or_default()));
        }
    }
}
