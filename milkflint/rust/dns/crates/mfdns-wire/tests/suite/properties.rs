//! Properties over generated messages and over damaged ones: what is
//! written reads back, and nothing a device or a resolver can send makes a
//! parser panic, loop, or hand out more than it was given.

use mfdns_wire::{
    Answer, Authority, ExtendedError, MAX_NAME, Name, Query, REPLY_MAX, Rcode, Reply, Response,
    Ttl, refusal,
};
use proptest::prelude::*;

use crate::common::{
    CNAME, IN, QR, any_labels, damaged, header, host_labels, labels, opt, pointer, record,
};

/// A well-formed query: any name, type, class and flags, sometimes with an
/// OPT record.
fn any_query() -> impl Strategy<Value = Vec<u8>> {
    (
        any::<u16>(),
        0_u16..0x0800,
        any_labels(),
        any::<u16>(),
        any::<u16>(),
        proptest::option::of(any::<u32>()),
    )
        .prop_map(|(id, flags, name, kind, class, edns)| {
            let additional = edns.map_or_else(Vec::new, |extended| opt(extended, &[]));
            [
                header(id, flags, [1, 0, 0, u16::from(edns.is_some())]),
                labels(&name),
                vec![0],
                kind.to_be_bytes().to_vec(),
                class.to_be_bytes().to_vec(),
                additional,
            ]
            .concat()
        })
}

/// A well-formed response with a chain of CNAMEs, each target a new label
/// in front of a pointer to the name before it.
fn any_response() -> impl Strategy<Value = (Vec<u8>, Vec<Vec<Vec<u8>>>)> {
    (
        any::<u16>(),
        host_labels(),
        proptest::collection::vec(host_labels(), 0..4),
    )
        .prop_map(|(id, asked, firsts)| {
            let mut packet = [labels(&asked), vec![0, 0, 1, 0, 1]].concat();
            let mut targets: Vec<Vec<Vec<u8>>> = Vec::new();
            // where the name each new target points back at starts
            let mut previous = 12;
            for first in &firsts {
                let data = [labels(first), pointer(previous).to_vec()].concat();
                let owner = pointer(previous);
                previous = 12 + packet.len() + owner.len() + 10;
                packet.extend(record(&owner, CNAME, IN, 60, &data));
                let earlier = targets.last().unwrap_or(&asked).clone();
                targets.push([first.clone(), earlier].concat());
            }
            let answers = u16::try_from(firsts.len()).unwrap();
            (
                [header(id, QR, [1, answers, 0, 0]), packet].concat(),
                targets,
            )
        })
}

fn any_reply() -> impl Strategy<Value = Reply> {
    let answer = prop_oneof![
        Just(Answer::Empty),
        any::<[u8; 4]>().prop_map(Answer::A),
        any::<[u8; 16]>().prop_map(Answer::Aaaa),
        Just(Answer::Hinfo),
    ];
    let authority = prop_oneof![Just(Authority::Empty), Just(Authority::Soa)];
    (
        0_u8..16,
        answer,
        authority,
        any::<u32>(),
        proptest::option::of(any::<u16>()),
    )
        .prop_map(|(rcode, answer, authority, ttl, error)| Reply {
            rcode: Rcode(rcode),
            answer,
            authority,
            ttl: Ttl::from_secs(ttl),
            extended_error: error.map(ExtendedError),
        })
}

proptest! {
    #[test]
    fn a_name_reads_back_as_it_was_written(name in any_labels(), before in 0_usize..40) {
        let wire = [labels(&name), vec![0]].concat();
        let message = [vec![0xAA; before], wire.clone(), vec![0xBB; 3]].concat();
        let (read, end) = Name::read(&message, before).unwrap();
        prop_assert_eq!(read.as_wire(), wire.as_slice());
        prop_assert_eq!(end, before + wire.len());
        let read_labels: Vec<Vec<u8>> = read.labels().map(<[u8]>::to_vec).collect();
        prop_assert_eq!(&read_labels, &name);
        prop_assert_eq!(read.is_root(), name.is_empty());
        prop_assert_eq!(&read, &read.clone());
    }

    #[test]
    fn a_compressed_name_is_the_same_name(name in any_labels(), split in 0_usize..12) {
        let split = split.min(name.len());
        let (front, back) = name.split_at(split);
        // the tail right after the header, the front later with a pointer
        let message = [
            vec![0; 12],
            labels(back),
            vec![0, 0xFF],
            labels(front),
            pointer(12).to_vec(),
        ]
        .concat();
        let front_at = 12 + labels(back).len() + 2;
        let (read, end) = Name::read(&message, front_at).unwrap();
        prop_assert_eq!(read.as_wire(), [labels(&name), vec![0]].concat());
        prop_assert_eq!(end, message.len());
    }

    #[test]
    fn text_reads_back_as_the_name_it_shows(name in host_labels()) {
        let wire = [labels(&name), vec![0]].concat();
        let (read, _) = Name::read(&wire, 0).unwrap();
        let shown = read.to_string();
        let typed = Name::from_text(shown.as_bytes()).unwrap();
        prop_assert_eq!(typed.as_wire(), wire.as_slice());
        // equal whatever the case, and to nothing with one more label
        let upper = Name::from_text(shown.to_ascii_uppercase().as_bytes()).unwrap();
        let lower = Name::from_text(shown.to_ascii_lowercase().as_bytes()).unwrap();
        prop_assert_eq!(&upper, &lower);
        prop_assert_eq!(&upper, &typed);
        let longer = Name::from_text(format!("x.{shown}").as_bytes()).unwrap();
        prop_assert_ne!(&longer, &typed);
    }

    #[test]
    fn a_query_reads_back_as_it_was_written(packet in any_query()) {
        let query = Query::parse(&packet).unwrap();
        prop_assert_eq!(query.id().to_be_bytes(), [packet[0], packet[1]]);
        let name_len = query.name().as_wire().len();
        prop_assert_eq!(query.name().as_wire(), &packet[12..12 + name_len]);
        prop_assert_eq!(query.question().len(), name_len + 4);
        prop_assert_eq!(query.kind().0.to_be_bytes(), [packet[12 + name_len], packet[13 + name_len]]);
        prop_assert_eq!(query.class().0.to_be_bytes(), [packet[14 + name_len], packet[15 + name_len]]);
        let has_opt = packet.len() > 16 + name_len;
        prop_assert_eq!(query.edns().is_some(), has_opt);
        if let Some(edns) = query.edns() {
            prop_assert_eq!(edns.dnssec_ok(), packet[packet.len() - 4] & 0x80 != 0);
        }
    }

    #[test]
    fn a_reply_answers_the_query_it_was_written_for(packet in any_query(), reply in any_reply()) {
        let query = Query::parse(&packet).unwrap();
        let mut buffer = [0_u8; REPLY_MAX];
        let len = reply.write(&query.asked(), &mut buffer).unwrap();
        let response = Response::parse(&buffer[..len]).unwrap();
        prop_assert_eq!(response.id(), query.id());
        prop_assert_eq!(response.question(), query.question());
        prop_assert_eq!(response.name(), query.name());
        prop_assert_eq!(response.kind(), query.kind());
        prop_assert_eq!(response.class(), query.class());
        prop_assert_eq!(response.rcode(), reply.rcode);
        prop_assert!(!response.truncated());
        prop_assert_eq!(response.aliases().count(), 0);
        // an OPT record out exactly when one came in
        let counts = &buffer[4..12];
        prop_assert_eq!(counts[7], u8::from(query.edns().is_some()));
        // an answer is never a query, so never answered in turn
        prop_assert!(Query::parse(&buffer[..len]).is_err());
        prop_assert_eq!(refusal(&buffer[..len], Rcode::FORMERR), None);
    }

    #[test]
    fn cname_targets_read_back_in_order((packet, targets) in any_response()) {
        let response = Response::parse(&packet).unwrap();
        let read: Vec<Vec<Vec<u8>>> = response
            .aliases()
            .map(|name| name.labels().map(<[u8]>::to_vec).collect())
            .collect();
        prop_assert_eq!(read, targets);
    }

    #[test]
    fn damaged_queries_never_panic(packet in any_query().prop_flat_map(damaged)) {
        if let Ok(query) = Query::parse(&packet) {
            prop_assert!(query.question().len() >= 5);
            prop_assert!(query.name().as_wire().len() <= MAX_NAME);
            let mut buffer = [0_u8; REPLY_MAX];
            let reply = Reply {
                rcode: Rcode::NOERROR,
                answer: Answer::Aaaa([0; 16]),
                authority: Authority::Soa,
                ttl: Ttl::MAX,
                extended_error: Some(ExtendedError::BLOCKED),
            };
            let len = reply.write(&query.asked(), &mut buffer).unwrap();
            prop_assert!(Response::parse(&buffer[..len]).is_ok());
        }
        if let Some(answer) = refusal(&packet, Rcode::FORMERR) {
            prop_assert!(answer.len() <= packet.len());
            prop_assert_eq!(&answer[..2], &packet[..2]);
        }
    }

    #[test]
    fn damaged_responses_never_panic((packet, _) in any_response(), cuts in any::<[u8; 8]>()) {
        let mut packet = packet;
        let len = packet.len();
        // overwrite three octets, then maybe cut
        for pair in cuts[..6].chunks(2) {
            let at = usize::from(pair[0]) % len;
            packet[at] = pair[1];
        }
        if cuts[6] & 1 == 1 {
            packet.truncate(usize::from(cuts[7]) % (len + 1));
        }
        if let Ok(response) = Response::parse(&packet) {
            let answers = usize::from(u16::from_be_bytes([packet[6], packet[7]]));
            let mut seen = 0;
            for name in response.aliases() {
                prop_assert!(name.as_wire().len() <= MAX_NAME);
                seen += 1;
            }
            prop_assert!(seen <= answers);
        }
    }

    #[test]
    fn any_bytes_at_all_never_panic(
        bytes in proptest::collection::vec(any::<u8>(), 0..300),
        start in 0_usize..320,
    ) {
        if let Ok((name, end)) = Name::read(&bytes, start) {
            prop_assert!(end > start && end <= bytes.len());
            prop_assert!(name.labels().count() <= 127);
        }
        if let Ok(name) = Name::from_text(&bytes) {
            prop_assert!(name.as_wire().len() <= MAX_NAME);
        }
        if let Ok(query) = Query::parse(&bytes) {
            prop_assert!(query.question().len() <= bytes.len());
        }
        if let Ok(response) = Response::parse(&bytes) {
            prop_assert!(response.aliases().count() <= bytes.len());
        }
        if let Some(answer) = refusal(&bytes, Rcode::NOTIMP) {
            prop_assert_eq!(answer[3] & 0x0F, 4);
        }
    }
}

proptest! {
    #[test]
    fn validating_a_name_matches_unpacking_even_on_errors(bytes in proptest::collection::vec(any::<u8>(),0..400), start in 0_usize..80) {
        prop_assert_eq!(Name::validate(&bytes,start),Name::read(&bytes,start).map(|(_,end)| end));
    }
}

#[test]
fn aliases_begin_after_non_alias_records_and_validate_the_last_target() {
    let address = record(&pointer(12), 1, IN, 60, &[1, 2, 3, 4]);
    let cname = record(&pointer(12), CNAME, IN, 60, &pointer(12));
    let question = b"\x01a\x00\x00\x01\x00\x01";
    let mut packet = [
        header(7, QR, [1, 4, 0, 0]),
        question.to_vec(),
        address.clone(),
        cname.clone(),
        address,
        cname,
    ]
    .concat();
    let response = Response::parse(&packet).unwrap();
    let aliases: Vec<_> = response.aliases().map(|name| name.to_string()).collect();
    assert_eq!(aliases, ["a.", "a."]);
    *packet.last_mut().unwrap() = 0;
    assert!(Response::parse(&packet).is_err());
}
