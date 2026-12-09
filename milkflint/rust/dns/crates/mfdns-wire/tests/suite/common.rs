//! A message encoder for the tests, written apart from the code it tests:
//! what the suite expects is spelled out here, octet by octet.

use proptest::prelude::*;

/// Header flag: a response.
pub(crate) const QR: u16 = 0x8000;
/// Header flag: recursion desired.
pub(crate) const RD: u16 = 0x0100;
/// Header flag: recursion available.
pub(crate) const RA: u16 = 0x0080;
/// Header flag: authenticated data.
pub(crate) const AD: u16 = 0x0020;
/// Header flag: checking disabled.
pub(crate) const CD: u16 = 0x0010;

pub(crate) const A: u16 = 1;
pub(crate) const CNAME: u16 = 5;
pub(crate) const SOA: u16 = 6;
pub(crate) const HINFO: u16 = 13;
pub(crate) const AAAA: u16 = 28;
pub(crate) const OPT: u16 = 41;
pub(crate) const IN: u16 = 1;

/// A compression pointer to `offset`.
pub(crate) fn pointer(offset: usize) -> [u8; 2] {
    (0xC000 | u16::try_from(offset).unwrap()).to_be_bytes()
}

/// Labels in wire form, without the root label that ends a name.
pub(crate) fn labels(labels: &[Vec<u8>]) -> Vec<u8> {
    let mut wire = Vec::new();
    for label in labels {
        wire.push(u8::try_from(label.len()).unwrap());
        wire.extend_from_slice(label);
    }
    wire
}

/// A name in wire form, from dotted text.
pub(crate) fn name(text: &str) -> Vec<u8> {
    let split: Vec<Vec<u8>> = text
        .split('.')
        .filter(|label| !label.is_empty())
        .map(|label| label.as_bytes().to_vec())
        .collect();
    [labels(&split), vec![0]].concat()
}

/// The 12-byte header; `counts` are the four sections in order.
pub(crate) fn header(id: u16, flags: u16, counts: [u16; 4]) -> Vec<u8> {
    let mut wire = id.to_be_bytes().to_vec();
    wire.extend_from_slice(&flags.to_be_bytes());
    for count in counts {
        wire.extend_from_slice(&count.to_be_bytes());
    }
    wire
}

/// A question: name, type and class.
pub(crate) fn question(text: &str, kind: u16, class: u16) -> Vec<u8> {
    [
        name(text),
        kind.to_be_bytes().to_vec(),
        class.to_be_bytes().to_vec(),
    ]
    .concat()
}

/// A resource record with `owner` already in wire form.
pub(crate) fn record(owner: &[u8], kind: u16, class: u16, ttl: u32, data: &[u8]) -> Vec<u8> {
    let mut wire = owner.to_vec();
    wire.extend_from_slice(&kind.to_be_bytes());
    wire.extend_from_slice(&class.to_be_bytes());
    wire.extend_from_slice(&ttl.to_be_bytes());
    wire.extend_from_slice(&u16::try_from(data.len()).unwrap().to_be_bytes());
    wire.extend_from_slice(data);
    wire
}

/// An OPT record: the root as owner, a payload size as the class, the
/// extended flags as the time to live.
pub(crate) fn opt(flags: u32, data: &[u8]) -> Vec<u8> {
    record(&[0], OPT, 1232, flags, data)
}

/// A standard query for `text` with recursion desired and no OPT record.
pub(crate) fn query(id: u16, text: &str, kind: u16) -> Vec<u8> {
    [header(id, RD, [1, 0, 0, 0]), question(text, kind, IN)].concat()
}

/// A standard query whose additional section is one OPT record.
pub(crate) fn query_with_opt(id: u16, text: &str, kind: u16, opt_flags: u32) -> Vec<u8> {
    [
        header(id, RD, [1, 0, 0, 1]),
        question(text, kind, IN),
        opt(opt_flags, &[]),
    ]
    .concat()
}

/// One label of any octets, 1 to `longest` of them.
pub(crate) fn any_label(longest: usize) -> impl Strategy<Value = Vec<u8>> {
    proptest::collection::vec(any::<u8>(), 1..=longest)
}

/// The labels of a name that fits 255 octets: any octets at all.
pub(crate) fn any_labels() -> impl Strategy<Value = Vec<Vec<u8>>> {
    proptest::collection::vec(any_label(63), 0..12).prop_map(|mut all| {
        while labels(&all).len() > 254 {
            let _: Option<Vec<u8>> = all.pop();
        }
        all
    })
}

/// The labels of a host name as lists and people write them, mixed case.
pub(crate) fn host_labels() -> impl Strategy<Value = Vec<Vec<u8>>> {
    proptest::collection::vec("[a-zA-Z0-9_-]{1,12}", 1..6)
        .prop_map(|all| all.into_iter().map(String::into_bytes).collect())
}

/// `packet` with up to three octets overwritten and, half of the time, its
/// end cut off: close enough to valid to reach deep into a parser.
pub(crate) fn damaged(packet: Vec<u8>) -> impl Strategy<Value = Vec<u8>> {
    let len = packet.len();
    (
        Just(packet),
        proptest::collection::vec((0..len.max(1), any::<u8>()), 0..=3),
        proptest::option::of(0..=len),
    )
        .prop_map(|(mut packet, writes, cut)| {
            for (at, value) in writes {
                if let Some(octet) = packet.get_mut(at) {
                    *octet = value;
                }
            }
            packet.truncate(cut.unwrap_or(usize::MAX));
            packet
        })
}
