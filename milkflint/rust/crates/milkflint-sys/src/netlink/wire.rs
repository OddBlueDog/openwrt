//! How netlink's messages and attributes are laid out (`nlmsghdr`, `nlattr`:
//! `linux/netlink.h`), in the machine's byte order: rtnetlink's
//! ([`super`]) and generic netlink's ([`crate::nl80211`]) alike.

/// The kernel's verdict on a request: its error, or 0 for "done".
pub(crate) const NLMSG_ERROR: u16 = 2;
/// The end of a dump.
pub(crate) const NLMSG_DONE: u16 = 3;
pub(crate) const F_REQUEST: u16 = 1;
pub(crate) const F_ACK: u16 = 4;
pub(crate) const F_DUMP_INTR: u16 = 0x10;
pub(crate) const F_DUMP: u16 = 0x300;
/// The size of a message's header.
pub(crate) const HEADER: usize = 16;
/// The type bits of an attribute (without `NLA_F_NESTED` and
/// `NLA_F_NET_BYTEORDER`).
const TYPE_MASK: u16 = 0x3fff;

/// The number `b` starts with.
pub(crate) fn u16_of(b: &[u8]) -> Option<u16> {
    b.first_chunk().copied().map(u16::from_ne_bytes)
}

/// The number `b` starts with.
pub(crate) fn u32_of(b: &[u8]) -> Option<u32> {
    b.first_chunk().copied().map(u32::from_ne_bytes)
}

/// The number `b` starts with.
pub(crate) fn i32_of(b: &[u8]) -> Option<i32> {
    b.first_chunk().copied().map(i32::from_ne_bytes)
}

/// The number `b` starts with.
pub(crate) fn u64_of(b: &[u8]) -> Option<u64> {
    b.first_chunk().copied().map(u64::from_ne_bytes)
}

/// Messages and attributes start at multiples of 4.
const fn padded(n: usize) -> usize {
    n.saturating_add(3) & !3
}

/// The attributes in `rest`: each one's type and data. A malformed one ends
/// them (as libnl's `nla_for_each_attr`).
pub(crate) fn attributes(mut rest: &[u8]) -> impl Iterator<Item = (u16, &[u8])> {
    std::iter::from_fn(move || {
        let len = usize::from(u16_of(rest)?);
        let kind = u16_of(rest.get(2..)?)? & TYPE_MASK;
        let data = rest.get(4..len)?;
        rest = rest.get(padded(len)..).unwrap_or_default();
        Some((kind, data))
    })
}

/// Adds an attribute to a message's body.
pub(crate) fn attribute(body: &mut Vec<u8>, kind: u16, data: &[u8]) {
    let len = data.len().saturating_add(4);
    body.extend_from_slice(&u16::try_from(len).unwrap_or(u16::MAX).to_ne_bytes());
    body.extend_from_slice(&kind.to_ne_bytes());
    body.extend_from_slice(data);
    body.resize(padded(body.len()), 0);
}

/// A message of type `kind`, padded so that another can follow it. It has no
/// sender: the kernel fills it in.
pub(crate) fn message(kind: u16, flags: u16, seq: u32, body: &[u8]) -> Vec<u8> {
    let len = HEADER.saturating_add(body.len());
    let mut m = Vec::with_capacity(padded(len));
    m.extend_from_slice(&u32::try_from(len).unwrap_or(u32::MAX).to_ne_bytes());
    m.extend_from_slice(&kind.to_ne_bytes());
    m.extend_from_slice(&flags.to_ne_bytes());
    m.extend_from_slice(&seq.to_ne_bytes());
    m.extend_from_slice(&0_u32.to_ne_bytes());
    m.extend_from_slice(body);
    m.resize(padded(len), 0);
    m
}

/// A message received.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Message<'a> {
    pub(crate) kind: u16,
    pub(crate) flags: u16,
    /// The request's it answers.
    pub(crate) seq: u32,
    pub(crate) body: &'a [u8],
}

impl Message<'_> {
    /// What an `NLMSG_ERROR` or `NLMSG_DONE` says (a dump's end may carry
    /// its error too).
    ///
    /// # Errors
    /// The kernel's error number.
    pub(crate) fn verdict(&self) -> Result<(), i32> {
        match i32_of(self.body) {
            Some(code) if code < 0 => Err(code.saturating_neg()),
            _ => Ok(()),
        }
    }
}

/// The messages in one datagram. A malformed one ends them: what follows it
/// can't be trusted.
pub(crate) fn messages(mut rest: &[u8]) -> impl Iterator<Item = Message<'_>> {
    std::iter::from_fn(move || {
        let len = usize::try_from(u32_of(rest)?).ok()?;
        let (header, body) = rest.get(..len)?.split_at_checked(HEADER)?;
        rest = rest.get(padded(len)..).unwrap_or_default();
        Some(Message {
            kind: u16_of(header.get(4..)?)?,
            flags: u16_of(header.get(6..)?)?,
            seq: u32_of(header.get(8..)?)?,
            body,
        })
    })
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects, reason = "tests")]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn a_malformed_one_ends_them() {
        let mut body = Vec::new();
        attribute(&mut body, 0x8000 | 5, b"abc");
        attribute(&mut body, 6, b"");
        let whole: Vec<_> = attributes(&body).collect();
        assert_eq!(whole, [(5, &b"abc"[..]), (6, &b""[..])]);
        // a length less than its own header, and one past the end
        for len in [3_u16, 60] {
            let mut bad = body.clone();
            bad.extend_from_slice(&len.to_ne_bytes());
            bad.extend_from_slice(&[1, 0, 9, 9, 9, 9]);
            assert_eq!(attributes(&bad).count(), 2, "{len}");
        }

        // the second starts at a multiple of 4, whatever the first holds
        let mut two = message(7, 0, 1, b"abcde");
        two.extend(message(8, 0, 2, b""));
        let kinds = |buf: &[u8]| messages(buf).map(|m| (m.kind, m.seq)).collect::<Vec<_>>();
        assert_eq!(kinds(&two), [(7, 1), (8, 2)]);
        for len in [15_u32, 1000, u32::MAX] {
            let mut bad = two.clone();
            bad.extend_from_slice(&len.to_ne_bytes());
            bad.extend_from_slice(&[0; 28]);
            assert_eq!(kinds(&bad), [(7, 1), (8, 2)], "{len}");
        }
    }

    #[test]
    fn verdicts() {
        let says = |body: &[u8]| {
            let (kind, seq) = (NLMSG_ERROR, 1);
            Message {
                kind,
                flags: 0,
                seq,
                body,
            }
            .verdict()
        };
        assert_eq!(says(&(-95_i32).to_ne_bytes()), Err(95));
        assert_eq!(says(&i32::MIN.to_ne_bytes()), Err(i32::MAX));
        assert_eq!(says(&[0; 20]), Ok(()));
        assert_eq!(says(&[]), Ok(()));
    }

    proptest! {
        #[test]
        fn what_is_written_reads_back(
            attrs in prop::collection::vec((0_u16..0x4000, prop::collection::vec(any::<u8>(), 0..20)), 0..6),
            (kind, flags, seq) in any::<(u16, u16, u32)>(),
        ) {
            let mut body = Vec::new();
            for (k, data) in &attrs {
                attribute(&mut body, *k, data);
            }
            let sent = message(kind, flags, seq, &body);
            let got: Vec<_> = messages(&sent).collect();
            prop_assert_eq!(&got, &[Message { kind, flags, seq, body: &body }]);
            let read: Vec<_> = attributes(&body).map(|(k, d)| (k, d.to_vec())).collect();
            prop_assert_eq!(read, attrs);
        }

        #[test]
        fn any_bytes_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..256)) {
            prop_assert!(attributes(&bytes).count() <= bytes.len() / 4);
            prop_assert!(messages(&bytes).count() <= bytes.len() / HEADER);
        }
    }
}
