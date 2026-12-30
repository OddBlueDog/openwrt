//! Asking for one name in place of another, octet by octet.

use mfdns_wire::{
    BufferTooSmall, Query, REPLY_MAX, Response, Ttl, write_renamed_query, write_restored_answer,
};

use crate::common::{
    A, AAAA, CD, CNAME, IN, QR, RA, RD, header, name, opt, pointer, query, query_with_opt,
    question, record,
};

const TARGET: &str = "forcesafesearch.google.com";

fn renamed(packet: &[u8]) -> Vec<u8> {
    let query = Query::parse(packet).unwrap();
    let mut buffer = [0xEE_u8; REPLY_MAX];
    let len = write_renamed_query(&query.asked(), &name(TARGET), &mut buffer).unwrap();
    buffer[..len].to_vec()
}

fn restored(packet: &[u8], answer: &[u8]) -> Vec<u8> {
    let query = Query::parse(packet).unwrap();
    let response = Response::parse(answer).unwrap();
    let mut buffer = [0xEE_u8; REPLY_MAX];
    let len = write_restored_answer(
        &query.asked(),
        &name(TARGET),
        &response,
        Ttl::from_secs(60),
        &mut buffer,
    )
    .unwrap();
    buffer[..len].to_vec()
}

/// The resolver's answer for the other name's addresses, with `records` in
/// it.
fn answered(flags: u16, records: &[Vec<u8>]) -> Vec<u8> {
    answered_for(A, flags, records)
}

/// The same for the type `kind`.
fn answered_for(kind: u16, flags: u16, records: &[Vec<u8>]) -> Vec<u8> {
    let count = u16::try_from(records.len()).unwrap();
    let mut wire = header(1, QR | RD | RA | flags, [1, count, 0, 0]);
    wire.extend(question(TARGET, kind, IN));
    for record in records {
        wire.extend_from_slice(record);
    }
    wire
}

/// Where the CNAME's data starts in the answer to a query for
/// `www.google.com`: header, question, then the record's twelve octets.
fn target_at() -> usize {
    12 + question("www.google.com", A, IN).len() + 12
}

#[test]
fn the_query_asks_the_other_name_with_an_opt_record() {
    let expected = [
        header(0x1234, RD, [1, 0, 0, 1]),
        question(TARGET, AAAA, IN),
        opt(0, &[]),
    ]
    .concat();
    assert_eq!(renamed(&query(0x1234, "www.google.com", AAAA)), expected);
}

#[test]
fn the_answer_is_the_askers_question_an_alias_and_the_addresses() {
    let answer = answered(
        0,
        &[
            record(&pointer(12), A, IN, 3600, &[216, 239, 38, 120]),
            record(&pointer(12), A, IN, 30, &[216, 239, 38, 119]),
        ],
    );
    let owner = pointer(target_at());
    let expected = [
        header(7, QR | RD | RA, [1, 3, 0, 0]),
        question("www.google.com", A, IN),
        record(&pointer(12), CNAME, IN, 60, &name(TARGET)),
        record(&owner, A, IN, 60, &[216, 239, 38, 120]),
        record(&owner, A, IN, 30, &[216, 239, 38, 119]),
    ]
    .concat();
    assert_eq!(restored(&query(7, "www.google.com", A), &answer), expected);
}

#[test]
fn only_addresses_of_the_type_asked_are_kept() {
    let answer = answered(
        0,
        &[
            record(&pointer(12), CNAME, IN, 60, &name("edge.example")),
            record(&name("edge.example"), AAAA, IN, 60, &[1; 16]),
            record(&name("edge.example"), A, IN, 60, &[192, 0, 2, 1]),
            // not an address's length
            record(&name("edge.example"), A, IN, 60, &[192, 0, 2]),
        ],
    );
    let expected = [
        header(7, QR | RD | RA, [1, 2, 0, 0]),
        question("www.google.com", A, IN),
        record(&pointer(12), CNAME, IN, 60, &name(TARGET)),
        record(&pointer(target_at()), A, IN, 60, &[192, 0, 2, 1]),
    ]
    .concat();
    assert_eq!(restored(&query(7, "www.google.com", A), &answer), expected);
}

#[test]
fn an_ipv6_address_is_given_back_as_one() {
    let address = [0x20, 0x01, 0x0D, 0xB8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
    let answer = answered_for(
        AAAA,
        0,
        &[
            record(&pointer(12), AAAA, IN, 3600, &address),
            record(&pointer(12), A, IN, 60, &[192, 0, 2, 1]),
            // not an address's length
            record(&pointer(12), AAAA, IN, 60, &address[..15]),
        ],
    );
    let expected = [
        header(7, QR | RD | RA, [1, 2, 0, 0]),
        question("www.google.com", AAAA, IN),
        record(&pointer(12), CNAME, IN, 60, &name(TARGET)),
        record(&pointer(target_at()), AAAA, IN, 60, &address),
    ]
    .concat();
    assert_eq!(
        restored(&query(7, "www.google.com", AAAA), &answer),
        expected
    );
}

#[test]
fn a_name_that_is_not_there_is_an_alias_to_nothing() {
    let answer = answered(3, &[]);
    let expected = [
        header(7, QR | RD | RA | 3, [1, 1, 0, 0]),
        question("www.google.com", A, IN),
        record(&pointer(12), CNAME, IN, 60, &name(TARGET)),
    ]
    .concat();
    assert_eq!(restored(&query(7, "www.google.com", A), &answer), expected);
}

#[test]
fn only_addresses_of_the_internet_class_are_kept() {
    // Chaosnet's class, whose A records are another thing
    let chaos = 3;
    let answer = answered(
        0,
        &[
            record(&pointer(12), A, chaos, 60, &[192, 0, 2, 9]),
            record(&pointer(12), A, IN, 60, &[192, 0, 2, 1]),
        ],
    );
    let expected = [
        header(7, QR | RD | RA, [1, 2, 0, 0]),
        question("www.google.com", A, IN),
        record(&pointer(12), CNAME, IN, 60, &name(TARGET)),
        record(&pointer(target_at()), A, IN, 60, &[192, 0, 2, 1]),
    ]
    .concat();
    assert_eq!(restored(&query(7, "www.google.com", A), &answer), expected);
}

#[test]
fn the_askers_opt_and_checking_bit_come_back_and_the_resolvers_code() {
    let mut asked = query_with_opt(7, "www.google.com", A, 0x8000);
    asked[3] |= u8::try_from(CD).unwrap();
    // SERVFAIL: no records at all
    let answer = answered(2, &[]);
    let expected = [
        header(7, QR | RD | RA | CD | 2, [1, 0, 0, 1]),
        question("www.google.com", A, IN),
        opt(0x8000, &[]),
    ]
    .concat();
    assert_eq!(restored(&asked, &answer), expected);
}

#[test]
fn a_cut_answer_says_so() {
    let answer = answered(0x0200, &[]);
    let got = restored(&query(7, "www.google.com", A), &answer);
    assert_eq!(&got[2..4], (QR | RD | RA | 0x0200).to_be_bytes());
}

#[test]
fn as_many_addresses_as_fit_with_room_for_the_opt_record() {
    let records = vec![record(&pointer(12), A, IN, 60, &[192, 0, 2, 1]); 60];
    let got = restored(
        &query_with_opt(7, "www.google.com", A, 0),
        &answered(0, &records),
    );
    assert!(got.len() <= REPLY_MAX);
    let parsed = Response::parse(&got).unwrap();
    let kept = u16::from_be_bytes([got[6], got[7]]);
    assert!(kept > 20 && kept < 61, "{kept}");
    assert_eq!(parsed.aliases().count(), 1);
    assert_eq!(&got[got.len() - 11..], opt(0, &[]));
}

#[test]
fn the_last_address_fits_exactly_or_is_omitted_whole() {
    let records = [
        record(&pointer(12), A, IN, 60, &[192, 0, 2, 1]),
        record(&pointer(12), A, IN, 60, &[192, 0, 2, 2]),
    ];
    let answer = answered(0, &records);
    for packet in [
        query(7, "www.google.com", A),
        query_with_opt(7, "www.google.com", A, 0x8000),
    ] {
        let both = restored(&packet, &answer);
        let first = restored(&packet, &answered(0, &records[..1]));
        assert_eq!(both.len(), first.len() + 16);
        for (capacity, expected) in [(both.len(), &both), (both.len() - 1, &first)] {
            let mut out = vec![0xEE; capacity];
            let n = write_restored_answer(
                &Query::parse(&packet).unwrap().asked(),
                &name(TARGET),
                &Response::parse(&answer).unwrap(),
                Ttl::from_secs(60),
                &mut out,
            )
            .unwrap();
            assert_eq!(&out[..n], expected);
        }
    }
}

#[test]
fn a_buffer_too_small_is_refused() {
    let packet = query(7, "www.google.com", A);
    let asked = Query::parse(&packet).unwrap();
    let mut buffer = [0_u8; 40];
    assert_eq!(
        write_renamed_query(&asked.asked(), &name(TARGET), &mut buffer),
        Err(BufferTooSmall)
    );
    let answer = answered(0, &[]);
    let response = Response::parse(&answer).unwrap();
    assert_eq!(
        write_restored_answer(
            &asked.asked(),
            &name(TARGET),
            &response,
            Ttl::from_secs(60),
            &mut buffer
        ),
        Err(BufferTooSmall)
    );
}
