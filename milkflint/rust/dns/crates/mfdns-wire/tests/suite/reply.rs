//! `Reply::write`: the answers the filter makes itself, octet by octet.

use mfdns_wire::{
    Answer, Authority, BufferTooSmall, ExtendedError, Query, REPLY_MAX, Rcode, Reply, Response, Ttl,
};

use crate::common::{
    A, AAAA, AD, CD, HINFO, IN, QR, RA, RD, SOA, header, labels, opt, pointer, query,
    query_with_opt, question, record,
};

/// What a blocked A query gets: the null address for ten seconds.
const BLOCKED_A: Reply = Reply {
    rcode: Rcode::NOERROR,
    answer: Answer::A([0; 4]),
    authority: Authority::Empty,
    ttl: Ttl::from_secs(10),
    extended_error: Some(ExtendedError::BLOCKED),
};

fn written(reply: &Reply, packet: &[u8]) -> Vec<u8> {
    let query = Query::parse(packet).unwrap();
    let mut buffer = [0xEE_u8; REPLY_MAX];
    let len = reply.write(&query.asked(), &mut buffer).unwrap();
    buffer[..len].to_vec()
}

/// The SOA record of an answer made here, for a reply of `ttl` seconds.
fn soa(ttl: u32) -> Vec<u8> {
    let mut data = [pointer(12).as_slice(), &[0]].concat();
    for number in [1, 3600, 600, 86400, ttl] {
        data.extend_from_slice(&u32::to_be_bytes(number));
    }
    record(&pointer(12), SOA, IN, ttl, &data)
}

#[test]
fn a_blocked_address() {
    let expected = [
        header(0x1234, QR | RD | RA, [1, 1, 0, 0]),
        question("Ads.Example.com", A, IN),
        record(&pointer(12), A, IN, 10, &[0, 0, 0, 0]),
    ]
    .concat();
    assert_eq!(
        written(&BLOCKED_A, &query(0x1234, "Ads.Example.com", A)),
        expected
    );
}

#[test]
fn a_blocked_ipv6_address_with_the_reason() {
    let reply = Reply {
        answer: Answer::Aaaa([0; 16]),
        ..BLOCKED_A
    };
    // RFC 8914: option 15, two octets of data, info code 15 (Blocked)
    let expected = [
        header(7, QR | RD | RA, [1, 1, 0, 1]),
        question("ads.example.com", AAAA, IN),
        record(&pointer(12), AAAA, IN, 10, &[0; 16]),
        opt(0, &[0, 15, 0, 2, 0, 15]),
    ]
    .concat();
    assert_eq!(
        written(&reply, &query_with_opt(7, "ads.example.com", AAAA, 0)),
        expected
    );
}

#[test]
fn the_opt_record_mirrors_the_query() {
    let plain = Reply {
        extended_error: None,
        ..BLOCKED_A
    };
    let answer = record(&pointer(12), A, IN, 10, &[0; 4]);
    let expect = |additionals: u16, tail: Vec<u8>| {
        [
            header(7, QR | RD | RA, [1, 1, 0, additionals]),
            question("a.example", A, IN),
            answer.clone(),
            tail,
        ]
        .concat()
    };
    // DO is copied; nothing else of the query's OPT record is
    let with_do = query_with_opt(7, "a.example", A, 0xFFFF_FFFF);
    assert_eq!(written(&plain, &with_do), expect(1, opt(0x8000, &[])));
    let without_do = query_with_opt(7, "a.example", A, 0xFFFF_7FFF);
    assert_eq!(written(&plain, &without_do), expect(1, opt(0, &[])));
    assert_eq!(
        written(&BLOCKED_A, &with_do),
        expect(1, opt(0x8000, &[0, 15, 0, 2, 0, 15]))
    );
    // no OPT in, none out, and so nowhere to put the reason
    assert_eq!(
        written(&BLOCKED_A, &query(7, "a.example", A)),
        expect(0, vec![])
    );
    let other = Reply {
        extended_error: Some(ExtendedError(0x0102)),
        ..BLOCKED_A
    };
    assert_eq!(
        written(&other, &without_do),
        expect(1, opt(0, &[0, 15, 0, 2, 1, 2]))
    );
}

#[test]
fn an_empty_answer_and_nxdomain_carry_a_soa() {
    let empty = Reply {
        rcode: Rcode::NOERROR,
        answer: Answer::Empty,
        authority: Authority::Soa,
        ttl: Ttl::from_secs(10),
        extended_error: Some(ExtendedError::BLOCKED),
    };
    let asked = query(3, "ads.example.com", 65);
    let expect = |flags: u16, authorities: u16, authority: Vec<u8>| {
        [
            header(3, flags, [1, 0, authorities, 0]),
            question("ads.example.com", 65, IN),
            authority,
        ]
        .concat()
    };
    assert_eq!(written(&empty, &asked), expect(QR | RD | RA, 1, soa(10)));

    let gone = Reply {
        rcode: Rcode::NXDOMAIN,
        ttl: Ttl::from_secs(3600),
        ..empty
    };
    assert_eq!(
        written(&gone, &asked),
        expect(QR | RD | RA | 3, 1, soa(3600))
    );

    // without the SOA there is nothing at all but the question
    let bare = Reply {
        authority: Authority::Empty,
        extended_error: None,
        ..empty
    };
    assert_eq!(written(&bare, &asked), expect(QR | RD | RA, 0, vec![]));
}

#[test]
fn any_gets_the_hinfo_of_rfc8482() {
    let reply = Reply {
        rcode: Rcode::NOERROR,
        answer: Answer::Hinfo,
        authority: Authority::Empty,
        ttl: Ttl::from_secs(3600),
        extended_error: None,
    };
    let expected = [
        header(3, QR | RD | RA, [1, 1, 0, 0]),
        question("example.com", 255, IN),
        record(&pointer(12), HINFO, IN, 3600, b"\x07RFC8482\x00"),
    ]
    .concat();
    assert_eq!(written(&reply, &query(3, "example.com", 255)), expected);
}

#[test]
fn every_section_at_once_is_in_order() {
    let reply = Reply {
        authority: Authority::Soa,
        ..BLOCKED_A
    };
    let expected = [
        header(7, QR | RD | RA, [1, 1, 1, 1]),
        question("a.example", A, IN),
        record(&pointer(12), A, IN, 10, &[0; 4]),
        soa(10),
        opt(0, &[0, 15, 0, 2, 0, 15]),
    ]
    .concat();
    assert_eq!(
        written(&reply, &query_with_opt(7, "a.example", A, 0)),
        expected
    );
}

#[test]
fn the_header_copies_rd_and_cd_and_nothing_else() {
    let asked =
        |flags: u16| [header(1, flags, [1, 0, 0, 0]), question("a.example", A, IN)].concat();
    let flags_of = |flags: u16, rcode: Rcode| {
        let out = written(&Reply { rcode, ..BLOCKED_A }, &asked(flags));
        u16::from_be_bytes([out[2], out[3]])
    };
    assert_eq!(flags_of(0, Rcode::NOERROR), QR | RA);
    assert_eq!(flags_of(RD, Rcode::NOERROR), QR | RA | RD);
    assert_eq!(flags_of(CD, Rcode::NOERROR), QR | RA | CD);
    // AA, TC, Z and AD set in a query are not echoed
    assert_eq!(
        flags_of(0x0400 | 0x0200 | 0x0040 | AD | RD | CD, Rcode::NXDOMAIN),
        QR | RA | RD | CD | 3
    );
    // only the code's four bits reach the header
    assert_eq!(flags_of(0, Rcode(0xF5)), QR | RA | 5);
}

#[test]
fn a_question_for_the_root_is_answered_too() {
    let expected = [
        header(1, QR | RD | RA, [1, 1, 0, 0]),
        question("", A, IN),
        record(&pointer(12), A, IN, 10, &[0; 4]),
    ]
    .concat();
    assert_eq!(written(&BLOCKED_A, &query(1, "", A)), expected);
}

#[test]
fn the_largest_reply_fits_and_a_smaller_buffer_is_refused() {
    // the longest name there is, an OPT record, and each reply's own records
    let longest = [
        labels(&vec![vec![b'x'; 63]; 3]),
        labels(&[vec![b'y'; 61]]),
        vec![0],
    ]
    .concat();
    assert_eq!(longest.len(), 255);
    let packet = [
        header(1, RD, [1, 0, 0, 1]),
        longest,
        vec![0, 1, 0, 1],
        opt(0x8000, &[]),
    ]
    .concat();
    let query = Query::parse(&packet).unwrap();
    let replies = [
        Reply {
            authority: Authority::Soa,
            ..BLOCKED_A
        },
        Reply {
            answer: Answer::Aaaa([0xFF; 16]),
            authority: Authority::Soa,
            ..BLOCKED_A
        },
        Reply {
            answer: Answer::Hinfo,
            authority: Authority::Soa,
            ..BLOCKED_A
        },
        Reply {
            answer: Answer::Empty,
            authority: Authority::Soa,
            ..BLOCKED_A
        },
    ];
    for reply in replies {
        let mut buffer = [0_u8; REPLY_MAX];
        let len = reply.write(&query.asked(), &mut buffer).unwrap();
        assert!(len <= REPLY_MAX - 150, "{len} leaves no room to spare");
        // exactly enough is enough; anything less is refused, not cut
        assert_eq!(reply.write(&query.asked(), &mut buffer[..len]), Ok(len));
        for short in 0..len {
            assert_eq!(
                reply.write(&query.asked(), &mut buffer[..short]),
                Err(BufferTooSmall),
                "{short}"
            );
        }
        // and what was written is a response to the same question
        let parsed = Response::parse(&buffer[..len]).unwrap();
        assert_eq!(parsed.name(), query.name());
        assert_eq!(parsed.question(), query.question());
    }
    assert_ne!(BufferTooSmall.to_string(), "");
}

#[test]
fn a_ttl_is_at_most_31_bits() {
    assert_eq!(Ttl::from_secs(0).as_secs(), 0);
    assert_eq!(Ttl::from_secs(10).as_secs(), 10);
    assert_eq!(Ttl::from_secs(0x7FFF_FFFF), Ttl::MAX);
    assert_eq!(Ttl::from_secs(0x8000_0000), Ttl::MAX);
    assert_eq!(Ttl::from_secs(u32::MAX).as_secs(), 0x7FFF_FFFF);
    assert!(Ttl::from_secs(1) < Ttl::from_secs(2));
}

#[test]
fn the_ttl_is_on_every_record_and_in_the_soa_minimum() {
    let reply = Reply {
        authority: Authority::Soa,
        ttl: Ttl::from_secs(0x0102_0304),
        ..BLOCKED_A
    };
    let expected = [
        header(1, QR | RD | RA, [1, 1, 1, 0]),
        question("a.example", A, IN),
        record(&pointer(12), A, IN, 0x0102_0304, &[0; 4]),
        soa(0x0102_0304),
    ]
    .concat();
    assert_eq!(written(&reply, &query(1, "a.example", A)), expected);
}

#[test]
fn a_reply_can_be_written_once_the_packet_is_gone() {
    // what the front keeps of a query while it waits for the resolver
    let (id, echo, question) = {
        let packet = query_with_opt(0x0102, "Ads.Example.com", A, 0x8000);
        let query = Query::parse(&packet).unwrap();
        (query.id(), query.echo(), query.question().to_vec())
    };
    let asked = mfdns_wire::Asked {
        id,
        echo,
        question: &question,
    };
    let mut buffer = [0_u8; REPLY_MAX];
    let len = BLOCKED_A.write(&asked, &mut buffer).unwrap();
    let direct = written(
        &BLOCKED_A,
        &query_with_opt(0x0102, "Ads.Example.com", A, 0x8000),
    );
    assert_eq!(buffer[..len], direct);
    // and under another ID, only the ID differs
    let other = mfdns_wire::Asked {
        id: 0xBEEF,
        ..asked
    };
    let other_len = BLOCKED_A.write(&other, &mut buffer).unwrap();
    assert_eq!(
        (other_len, &buffer[..2], &buffer[2..len]),
        (len, &[0xBE, 0xEF][..], &direct[2..])
    );
}

#[test]
fn a_reply_in_a_responses_place_repeats_its_rd_and_cd() {
    // a response with RD, CD, RA and AD set, as a resolver sends it
    let packet = [
        header(9, QR | RD | RA | AD | CD, [1, 0, 0, 0]),
        question("a.example", A, IN),
    ]
    .concat();
    let response = Response::parse(&packet).unwrap();
    let asked = mfdns_wire::Asked {
        id: 0x4455,
        echo: response.echo(),
        question: response.question(),
    };
    let mut buffer = [0_u8; REPLY_MAX];
    let len = BLOCKED_A.write(&asked, &mut buffer).unwrap();
    // no OPT record: whether the query had one is not read from a response
    let expected = [
        header(0x4455, QR | RD | RA | CD, [1, 1, 0, 0]),
        question("a.example", A, IN),
        record(&pointer(12), A, IN, 10, &[0; 4]),
    ]
    .concat();
    assert_eq!(buffer[..len], expected);
    let plain = [
        header(9, QR | RA, [1, 0, 0, 0]),
        question("a.example", A, IN),
    ]
    .concat();
    let asked = mfdns_wire::Asked {
        id: 1,
        echo: Response::parse(&plain).unwrap().echo(),
        question: &question("a.example", A, IN),
    };
    let len = BLOCKED_A.write(&asked, &mut buffer).unwrap();
    assert_eq!(buffer[2..4], (QR | RA).to_be_bytes());
    assert_eq!(len, expected.len());
}

#[test]
fn an_id_is_read_and_written_in_place() {
    let mut packet = query(0x1234, "a.example", A);
    assert_eq!(mfdns_wire::id_of(&packet), Some(0x1234));
    mfdns_wire::set_id(&mut packet, 0xA1B2);
    assert_eq!(mfdns_wire::id_of(&packet), Some(0xA1B2));
    assert_eq!(packet[..2], [0xA1, 0xB2]);
    assert_eq!(packet[2..], query(0, "a.example", A)[2..]);
    // nothing to read or to write in less than two octets
    let mut short = [7_u8];
    mfdns_wire::set_id(&mut short, 0xFFFF);
    assert_eq!(
        (short, mfdns_wire::id_of(&short), mfdns_wire::id_of(&[])),
        ([7], None, None)
    );
}
