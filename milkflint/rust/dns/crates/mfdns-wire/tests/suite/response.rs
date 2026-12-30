//! `Response::parse` and the CNAME targets it yields.

use mfdns_wire::{Class, NameError, Rcode, RecordType, Response, ResponseError, cap_ttls};

use crate::common::{A, CNAME, IN, QR, RA, RD, header, name, pointer, query, question, record};

/// What a resolver sends for `www.example.com`: two CNAMEs and an address,
/// compressed the way real ones are. Returns the packet and the offset of
/// the first CNAME's data.
fn chained() -> (Vec<u8>, usize) {
    let asked = question("www.example.com", A, IN);
    // the first record's owner (2), fixed part (10), then its data
    let first_data = 12 + asked.len() + 12;
    let first = record(&pointer(12), CNAME, IN, 300, &name("cdn.example.net"));
    // "edge" in front of the first CNAME's target
    let second_data = [b"\x04edge".as_slice(), &pointer(first_data)].concat();
    let second = record(&pointer(first_data), CNAME, IN, 60, &second_data);
    let second_data_at = first_data + name("cdn.example.net").len() + 12;
    let address = record(&pointer(second_data_at), A, IN, 60, &[192, 0, 2, 7]);
    let packet = [
        header(0x4242, QR | RD | RA, [1, 3, 0, 0]),
        asked,
        first,
        second,
        address,
    ]
    .concat();
    (packet, first_data)
}

fn aliases(packet: &[u8]) -> Vec<String> {
    Response::parse(packet)
        .unwrap()
        .aliases()
        .map(|name| name.to_string())
        .collect()
}

#[test]
fn a_chain_of_cnames() {
    let (packet, _) = chained();
    let parsed = Response::parse(&packet).unwrap();
    assert_eq!(parsed.id(), 0x4242);
    assert_eq!(parsed.rcode(), Rcode::NOERROR);
    assert!(!parsed.truncated());
    assert_eq!(parsed.name().to_string(), "www.example.com.");
    assert_eq!((parsed.kind(), parsed.class()), (RecordType::A, Class::IN));
    assert_eq!(parsed.question(), question("www.example.com", A, IN));
    assert_eq!(parsed.packet(), packet);
    assert_eq!(
        aliases(&packet),
        ["cdn.example.net.", "edge.cdn.example.net."]
    );
    // the iterator starts again from the first each time it is asked for
    assert_eq!(parsed.aliases().count(), 2);
    assert_eq!(parsed.aliases().count(), 2);
}

#[test]
fn the_header_is_read_bit_by_bit() {
    let asked = question("a.example", A, IN);
    let with_flags = |flags: u16| [header(9, flags, [1, 0, 0, 0]), asked.clone()].concat();
    let parsed = |flags: u16| {
        let packet = with_flags(flags);
        let response = Response::parse(&packet).unwrap();
        (response.rcode(), response.truncated())
    };
    assert_eq!(parsed(QR), (Rcode::NOERROR, false));
    assert_eq!(parsed(QR | 0x0003), (Rcode::NXDOMAIN, false));
    assert_eq!(parsed(QR | 0x000F), (Rcode(15), false));
    assert_eq!(parsed(QR | 0x0200), (Rcode::NOERROR, true));
    // every flag but TC and the code: neither is touched
    assert_eq!(parsed(QR | 0x05F0), (Rcode::NOERROR, false));
    assert_eq!(parsed(!0x7800), (Rcode(15), true));
}

#[test]
fn only_internet_cnames_in_the_answer_section_count() {
    let asked = question("a.example", A, IN);
    let target = name("t.example");
    let answers = [
        // a CNAME in the chaos class, a non-CNAME holding a name, a real one
        record(&pointer(12), CNAME, 3, 60, &target),
        record(&pointer(12), 2, IN, 60, &target),
        record(&pointer(12), CNAME, IN, 60, &name("real.example")),
    ];
    // one in the authority section, and bytes that are no record at all
    let rest = [
        record(&pointer(12), CNAME, IN, 60, &name("authority.example")),
        vec![0xFF; 7],
    ];
    let packet = [
        header(1, QR, [1, 3, 1, 9]),
        asked,
        answers.concat(),
        rest.concat(),
    ]
    .concat();
    assert_eq!(aliases(&packet), ["real.example."]);
}

#[test]
fn a_response_with_no_answers() {
    let packet = [
        header(1, QR | 0x0003, [1, 0, 0, 0]),
        question("gone.example", A, IN),
    ]
    .concat();
    assert_eq!(aliases(&packet), Vec::<String>::new());
    assert_eq!(Response::parse(&packet).unwrap().rcode(), Rcode::NXDOMAIN);
}

#[test]
fn what_is_not_a_response() {
    let (good, first_data) = chained();
    let with = |at: usize, value: u8| {
        let mut packet = good.clone();
        packet[at] = value;
        packet
    };
    let cases = [
        (vec![], ResponseError::Short),
        (good[..11].to_vec(), ResponseError::Short),
        (query(1, "a.example", A), ResponseError::Query),
        (with(2, 0x89), ResponseError::Opcode(1)),
        (with(2, 0xF9), ResponseError::Opcode(15)),
        (with(5, 0), ResponseError::Questions(0)),
        (with(5, 2), ResponseError::Questions(2)),
        (good[..12].to_vec(), ResponseError::Truncated),
        (good[..20].to_vec(), ResponseError::Truncated),
        (with(12, 0x40), ResponseError::Name(NameError::LabelType)),
        (with(12, 0xC0), ResponseError::Name(NameError::Pointer)),
        // the first CNAME's target: a reserved label type, and a pointer
        // at itself
        (
            with(first_data, 0x80),
            ResponseError::Name(NameError::LabelType),
        ),
        (
            with(first_data, 0xC0),
            ResponseError::Name(NameError::Pointer),
        ),
        // the first answer's owner
        (
            with(first_data - 12, 0x40),
            ResponseError::Name(NameError::LabelType),
        ),
    ];
    for (packet, expected) in cases {
        assert_eq!(
            Response::parse(&packet).unwrap_err(),
            expected,
            "{packet:02x?}"
        );
    }
}

#[test]
fn every_cut_inside_the_answers_is_noticed() {
    let (good, _) = chained();
    let answers_at = 12 + question("www.example.com", A, IN).len();
    for len in answers_at..good.len() {
        assert_eq!(
            Response::parse(&good[..len]).unwrap_err(),
            ResponseError::Truncated,
            "{len}"
        );
    }
    assert!(Response::parse(&good).is_ok());
    // the sections after the answers may be cut anywhere
    let more = [good, vec![1, 2, 3]].concat();
    assert_eq!(aliases(&more).len(), 2);
}

#[test]
fn a_cname_whose_data_is_not_exactly_one_name() {
    let asked = question("a.example", A, IN);
    let target = name("t.example");
    let cases = [
        // an octet after the name, the name cut short, and no data at all
        ([target.clone(), vec![0]].concat(), ResponseError::Alias),
        (target[..target.len() - 1].to_vec(), ResponseError::Alias),
        (vec![], ResponseError::Alias),
        // data that ends inside a label reads on into the next record,
        // and still does not end where the data does
        (target[..3].to_vec(), ResponseError::Alias),
    ];
    for (data, expected) in cases {
        let packet = [
            header(1, QR, [1, 2, 0, 0]),
            asked.clone(),
            record(&pointer(12), CNAME, IN, 60, &data),
            record(&pointer(12), A, IN, 60, &[192, 0, 2, 1]),
        ]
        .concat();
        assert_eq!(
            Response::parse(&packet).unwrap_err(),
            expected,
            "{data:02x?}"
        );
    }
    // the last record's data running off the end of the packet
    let packet = [
        header(1, QR, [1, 1, 0, 0]),
        asked,
        record(&pointer(12), CNAME, IN, 60, &target[..3]),
    ]
    .concat();
    assert_eq!(
        Response::parse(&packet).unwrap_err(),
        ResponseError::Truncated
    );
}

#[test]
fn errors_say_what_is_wrong() {
    use core::error::Error;
    let all = [
        ResponseError::Short,
        ResponseError::Query,
        ResponseError::Opcode(4),
        ResponseError::Questions(0),
        ResponseError::Truncated,
        ResponseError::Name(NameError::TooLong),
        ResponseError::Alias,
    ];
    let said: std::collections::BTreeSet<String> = all.iter().map(ToString::to_string).collect();
    assert_eq!(said.len(), all.len(), "each its own sentence");
    assert!(said.contains("opcode 4, not a standard query's answer"));
    assert!(said.contains("0 questions echoed, not one"));
    for error in all {
        let from_a_name = matches!(error, ResponseError::Name(_));
        assert_eq!(error.source().is_some(), from_a_name, "{error}");
    }
    let inner = ResponseError::Name(NameError::TooLong);
    assert!(inner.to_string().ends_with(&NameError::TooLong.to_string()));
}

#[test]
fn answers_are_kept_no_longer_than_said() {
    let mut packet = header(1, QR | RD | RA, [1, 3, 0, 0]);
    packet.extend(question("video.example", A, IN));
    for (kind, ttl, data) in [
        (CNAME, 3600, name("edge.example")),
        (A, 7, vec![192, 0, 2, 1]),
        (A, 601, vec![192, 0, 2, 2]),
    ] {
        packet.extend(record(&pointer(12), kind, IN, ttl, &data));
    }
    let ttls = |packet: &[u8]| -> Vec<u32> {
        let mut at = packet.len();
        let mut found = Vec::new();
        for data in [4, 4, name("edge.example").len()] {
            at -= data + 12;
            found.push(u32::from_be_bytes(
                packet[at + 6..at + 10].try_into().unwrap(),
            ));
        }
        found.reverse();
        found
    };
    assert_eq!(ttls(&packet), [3600, 7, 601]);
    cap_ttls(&mut packet, 600);
    assert_eq!(ttls(&packet), [600, 7, 600]);
    assert!(Response::parse(&packet).is_ok());
    // a query, and a cut packet, are left as they are
    let mut query = query(1, "video.example", A);
    let before = query.clone();
    cap_ttls(&mut query, 1);
    assert_eq!(query, before);
    let mut cut = packet[..packet.len() - 3].to_vec();
    let before = cut.clone();
    cap_ttls(&mut cut, 1);
    assert_eq!(cut, before);
}
