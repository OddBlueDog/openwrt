//! `Query::parse` and `refusal`.

use mfdns_wire::{Class, NameError, Query, QueryError, Rcode, RecordType, refusal};

use crate::common::{A, AAAA, IN, RD, header, labels, name, opt, pointer, query, question, record};

#[test]
fn a_plain_query() {
    let packet = query(0xBEEF, "www.Example.com", AAAA);
    let parsed = Query::parse(&packet).unwrap();
    assert_eq!(parsed.id(), 0xBEEF);
    assert_eq!(parsed.name().to_string(), "www.Example.com.");
    assert_eq!(parsed.kind(), RecordType::AAAA);
    assert_eq!(parsed.class(), Class::IN);
    assert_eq!(parsed.edns(), None);
    assert_eq!(parsed.packet(), packet);
    assert_eq!(parsed.question(), &packet[12..]);
}

#[test]
fn the_question_ends_where_its_class_ends() {
    let packet = [query(7, "a.b", A), opt(0, &[])].concat();
    let parsed = Query::parse(&packet).unwrap();
    assert_eq!(parsed.question(), question("a.b", A, IN));
    // any type and class are carried as they are
    let odd = [header(7, 0, [1, 0, 0, 0]), question("", 0xFFFE, 0x0102)].concat();
    let carried = Query::parse(&odd).unwrap();
    assert!(carried.name().is_root());
    assert_eq!(
        (carried.kind(), carried.class()),
        (RecordType(0xFFFE), Class(0x0102))
    );
}

#[test]
fn what_is_not_a_query() {
    let good = query(1, "a.example", A);
    let with = |at: usize, value: u8| {
        let mut packet = good.clone();
        packet[at] = value;
        packet
    };
    let too_long = [
        header(1, RD, [1, 0, 0, 0]),
        labels(&vec![vec![b'x'; 63]; 4]),
        vec![0, 0, 1, 0, 1],
    ]
    .concat();
    let cases = [
        (vec![], QueryError::Short),
        (good[..11].to_vec(), QueryError::Short),
        (with(2, 0x81), QueryError::Response),
        // the response bit wins over everything after it
        (with(2, 0xF9), QueryError::Response),
        (with(2, 0x09), QueryError::Opcode(1)),
        (with(2, 0x29), QueryError::Opcode(5)),
        (with(2, 0x79), QueryError::Opcode(15)),
        (with(5, 0), QueryError::Questions(0)),
        (with(5, 2), QueryError::Questions(2)),
        (with(4, 1), QueryError::Questions(257)),
        // a header that promises a question and stops
        (good[..12].to_vec(), QueryError::Truncated),
        (good[..15].to_vec(), QueryError::Truncated),
        // inside the type, and inside the class
        (good[..good.len() - 3].to_vec(), QueryError::Truncated),
        (good[..good.len() - 1].to_vec(), QueryError::Truncated),
        (with(12, 0x40), QueryError::Name(NameError::LabelType)),
        (with(12, 0x80), QueryError::Name(NameError::LabelType)),
        // the first name of a message has nothing to point back at
        (with(12, 0xC0), QueryError::Name(NameError::Pointer)),
        (too_long, QueryError::Name(NameError::TooLong)),
    ];
    for (packet, expected) in cases {
        assert_eq!(
            Query::parse(&packet).unwrap_err(),
            expected,
            "{packet:02x?}"
        );
    }
}

#[test]
fn a_pointer_in_the_question_is_refused_even_at_its_end() {
    // "a" and then a pointer back to that label
    let packet = [
        header(1, RD, [1, 0, 0, 0]),
        b"\x01a".to_vec(),
        pointer(12).to_vec(),
        vec![0, 1, 0, 1],
    ]
    .concat();
    assert_eq!(
        Query::parse(&packet).unwrap_err(),
        QueryError::Name(NameError::Pointer)
    );
}

/// A query for `a.example` followed by `tail`, the header counting
/// `counts` records in the answer, authority and additional sections.
fn with_tail(counts: [u16; 3], tail: &[Vec<u8>]) -> Vec<u8> {
    let [answers, authorities, additionals] = counts;
    [
        header(1, RD, [1, answers, authorities, additionals]),
        question("a.example", A, IN),
        tail.concat(),
    ]
    .concat()
}

#[test]
fn the_opt_record_is_found_in_the_additional_section() {
    let other = || record(&name("b.example"), A, IN, 60, &[192, 0, 2, 1]);
    let found = |packet: &[u8]| {
        Query::parse(packet)
            .unwrap()
            .edns()
            .map(mfdns_wire::Edns::dnssec_ok)
    };

    assert_eq!(found(&with_tail([0, 0, 1], &[opt(0, &[])])), Some(false));
    assert_eq!(
        found(&with_tail([0, 0, 1], &[opt(0x8000, &[])])),
        Some(true)
    );
    // the DO bit is one bit: not the rest of the flags, the version or
    // the extended response code
    assert_eq!(
        found(&with_tail([0, 0, 1], &[opt(0x7FFF, &[])])),
        Some(false)
    );
    assert_eq!(
        found(&with_tail([0, 0, 1], &[opt(0xFFFF_0000, &[])])),
        Some(false)
    );
    assert_eq!(
        found(&with_tail([0, 0, 1], &[opt(0xFFFF_FFFF, &[])])),
        Some(true)
    );
    // options in its data, and other records around it
    assert_eq!(
        found(&with_tail([0, 0, 1], &[opt(0, &[0, 10, 0, 2, 1, 2])])),
        Some(false)
    );
    assert_eq!(
        found(&with_tail([0, 0, 2], &[other(), opt(0x8000, &[])])),
        Some(true)
    );
    assert_eq!(
        found(&with_tail([0, 0, 2], &[opt(0x8000, &[]), other()])),
        Some(true)
    );
    assert_eq!(
        found(&with_tail([1, 1, 1], &[other(), other(), opt(0, &[])])),
        Some(false)
    );
}

#[test]
fn anything_else_after_the_question_means_no_opt_and_still_a_query() {
    let other = || record(&name("b.example"), A, IN, 60, &[192, 0, 2, 1]);
    let named_opt = record(&name("b"), 41, 1232, 0, &[]);
    let pointed_opt = record(&pointer(12), 41, 1232, 0, &[]);
    let cut = |mut packet: Vec<u8>, by: usize| {
        packet.truncate(packet.len() - by);
        packet
    };
    let cases = [
        ("no records", with_tail([0, 0, 0], &[])),
        (
            "no OPT among them",
            with_tail([1, 1, 1], &[other(), other(), other()]),
        ),
        ("OPT as an answer", with_tail([1, 0, 0], &[opt(0, &[])])),
        ("OPT as an authority", with_tail([0, 1, 0], &[opt(0, &[])])),
        (
            "OPT as the last authority",
            with_tail([1, 1, 1], &[other(), opt(0, &[]), other()]),
        ),
        (
            "two OPTs",
            with_tail([0, 0, 2], &[opt(0, &[]), opt(0, &[])]),
        ),
        ("an OPT with an owner", with_tail([0, 0, 1], &[named_opt])),
        (
            "an OPT owned by a pointer",
            with_tail([0, 0, 1], &[pointed_opt]),
        ),
        (
            "an octet after the last record",
            with_tail([0, 0, 1], &[opt(0, &[]), vec![0]]),
        ),
        (
            "a record the header does not count",
            with_tail([0, 0, 0], &[opt(0, &[])]),
        ),
        (
            "a record the header counts and is not there",
            with_tail([0, 0, 2], &[opt(0, &[])]),
        ),
        (
            "an OPT cut in its data",
            cut(with_tail([0, 0, 1], &[opt(0, &[1, 2, 3])]), 1),
        ),
        (
            "an OPT cut in its fixed part",
            cut(with_tail([0, 0, 1], &[opt(0, &[])]), 3),
        ),
        (
            "a bad owner before the OPT",
            with_tail([0, 0, 2], &[vec![0x40], opt(0, &[])]),
        ),
        (
            "every count at its highest",
            with_tail([0xFFFF, 0xFFFF, 0xFFFF], &[opt(0, &[])]),
        ),
    ];
    for (what, packet) in cases {
        let parsed = Query::parse(&packet).unwrap();
        assert_eq!(parsed.edns(), None, "{what}");
        assert_eq!(parsed.name().to_string(), "a.example.", "{what}");
    }
}

#[test]
fn a_refusal_is_the_header_turned_round() {
    // opcode 2, RD, AD and CD set, counts that are not copied
    let packet = [header(0xABCD, 0x1130, [1, 2, 3, 4]), vec![0xFF; 40]].concat();
    assert_eq!(
        refusal(&packet, Rcode::NOTIMP),
        Some([0xAB, 0xCD, 0x91, 0x04, 0, 0, 0, 0, 0, 0, 0, 0])
    );
    assert_eq!(
        refusal(&query(1, "a.example", A), Rcode::FORMERR),
        Some([0, 1, 0x81, 0x01, 0, 0, 0, 0, 0, 0, 0, 0])
    );
    // twelve bytes are enough to answer; RD is copied only when set
    assert_eq!(
        refusal(&header(2, 0, [0; 4]), Rcode::FORMERR),
        Some([0, 2, 0x80, 0x01, 0, 0, 0, 0, 0, 0, 0, 0])
    );
    // only the code's four bits reach the header
    assert_eq!(
        refusal(&header(2, 0, [0; 4]), Rcode(0xF3)),
        Some([0, 2, 0x80, 0x03, 0, 0, 0, 0, 0, 0, 0, 0])
    );
}

#[test]
fn nothing_answers_a_response_or_a_fragment() {
    assert_eq!(refusal(&header(1, 0x8000, [0; 4]), Rcode::FORMERR), None);
    assert_eq!(
        refusal(&header(1, 0x8180, [1, 0, 0, 0]), Rcode::NOTIMP),
        None
    );
    assert_eq!(refusal(&header(1, 0, [0; 4])[..11], Rcode::FORMERR), None);
    assert_eq!(refusal(&[], Rcode::FORMERR), None);
}

#[test]
fn errors_say_what_is_wrong() {
    use core::error::Error;
    let all = [
        QueryError::Short,
        QueryError::Response,
        QueryError::Opcode(2),
        QueryError::Questions(3),
        QueryError::Truncated,
        QueryError::Name(NameError::Pointer),
    ];
    let said: std::collections::BTreeSet<String> = all.iter().map(ToString::to_string).collect();
    assert_eq!(said.len(), all.len(), "each its own sentence");
    assert!(said.contains("opcode 2, not a standard query"));
    assert!(said.contains("3 questions, not one"));
    for error in all {
        let from_a_name = matches!(error, QueryError::Name(_));
        assert_eq!(error.source().is_some(), from_a_name, "{error}");
    }
    let inner = QueryError::Name(NameError::Pointer);
    assert!(inner.to_string().ends_with(&NameError::Pointer.to_string()));
}
