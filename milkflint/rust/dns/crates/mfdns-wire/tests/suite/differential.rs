//! Our parser and writer beside a reference DNS crate (`simple-dns`),
//! which shares no code with them: what one writes the other must read
//! the same way, and where both read a damaged packet they must agree.

use mfdns_wire::{
    Answer, Authority, ExtendedError, Name, Query, REPLY_MAX, Rcode, Reply, Response, Ttl,
};
use proptest::prelude::*;
use simple_dns::rdata::{CNAME as TheirCname, RData};
use simple_dns::{
    CLASS, Label, Name as TheirName, OPCODE, Packet, PacketFlag, QCLASS, QTYPE, Question, RCODE,
    ResourceRecord,
};

use crate::common::{any_labels, damaged, header, host_labels, labels, opt};

/// Record types both sides know by name.
const KINDS: [u16; 8] = [1, 2, 5, 16, 28, 33, 65, 255];

fn ours(name: &Name) -> Vec<Vec<u8>> {
    name.labels().map(<[u8]>::to_vec).collect()
}

fn theirs(name: &TheirName<'_>) -> Vec<Vec<u8>> {
    name.as_bytes().map(<[u8]>::to_vec).collect()
}

fn their_name(labels: &[Vec<u8>]) -> TheirName<'static> {
    let labels: Vec<Label<'static>> = labels
        .iter()
        .map(|label| Label::new_unchecked(label.clone()))
        .collect();
    TheirName::new_with_labels(&labels).into_owned()
}

fn lower(labels: &[Vec<u8>]) -> Vec<Vec<u8>> {
    labels
        .iter()
        .map(|label| label.to_ascii_lowercase())
        .collect()
}

/// A well-formed query for a host name, of a type both sides know,
/// sometimes with an OPT record.
fn known_query() -> impl Strategy<Value = Vec<u8>> {
    (
        any::<u16>(),
        0_u16..0x0800,
        host_labels(),
        0..KINDS.len(),
        proptest::option::of(any::<u32>()),
    )
        .prop_map(|(id, flags, name, kind, edns)| {
            let additional = edns.map_or_else(Vec::new, |extended| opt(extended & 0xFFFF, &[]));
            [
                header(id, flags & !0x0040, [1, 0, 0, u16::from(edns.is_some())]),
                labels(&name),
                vec![0],
                KINDS[kind].to_be_bytes().to_vec(),
                vec![0, 1],
                additional,
            ]
            .concat()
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
        0_u8..6,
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
    fn a_query_they_write_is_the_query_we_read(
        id in any::<u16>(),
        name in any_labels(),
        kind in 0..KINDS.len(),
    ) {
        let mut packet = Packet::new_query(id);
        let kind = QTYPE::try_from(KINDS[kind]).unwrap();
        packet.questions.push(Question::new(their_name(&name), kind, QCLASS::CLASS(CLASS::IN), false));
        let bytes = packet.build_bytes_vec().unwrap();

        let query = Query::parse(&bytes).unwrap();
        prop_assert_eq!(query.id(), id);
        prop_assert_eq!(ours(query.name()), name);
        prop_assert_eq!(query.kind().0, u16::from(kind));
        prop_assert_eq!(query.class().0, 1);
        prop_assert_eq!(query.edns(), None);
    }

    #[test]
    fn cnames_they_compress_are_the_cnames_we_read(
        id in any::<u16>(),
        asked in host_labels(),
        targets in proptest::collection::vec(host_labels(), 0..5),
    ) {
        let mut packet = Packet::new_reply(id);
        let kind = QTYPE::try_from(1).unwrap();
        packet.questions.push(Question::new(their_name(&asked), kind, QCLASS::CLASS(CLASS::IN), false));
        let mut owner = asked.clone();
        for target in &targets {
            let alias = RData::CNAME(TheirCname(their_name(target)));
            packet.answers.push(ResourceRecord::new(their_name(&owner), CLASS::IN, 60, alias));
            owner.clone_from(target);
        }
        let bytes = packet.build_bytes_vec_compressed().unwrap();

        let response = Response::parse(&bytes).unwrap();
        prop_assert_eq!(response.id(), id);
        prop_assert_eq!(lower(&ours(response.name())), lower(&asked));
        // their compression points at an earlier name whatever its case
        let read: Vec<Vec<Vec<u8>>> = response.aliases().map(|name| lower(&ours(&name))).collect();
        let written: Vec<Vec<Vec<u8>>> = targets.iter().map(|target| lower(target)).collect();
        prop_assert_eq!(read, written);
    }

    #[test]
    fn a_reply_we_write_is_the_reply_they_read(packet in known_query(), reply in any_reply()) {
        let query = Query::parse(&packet).unwrap();
        let mut buffer = [0_u8; REPLY_MAX];
        let len = reply.write(&query.asked(), &mut buffer).unwrap();

        let read = Packet::parse(&buffer[..len]).unwrap();
        prop_assert_eq!(read.id(), query.id());
        prop_assert!(read.has_flags(PacketFlag::RESPONSE));
        prop_assert!(read.has_flags(PacketFlag::RECURSION_AVAILABLE));
        prop_assert!(!read.has_flags(PacketFlag::TRUNCATION));
        prop_assert_eq!(read.opcode(), OPCODE::StandardQuery);
        prop_assert_eq!(read.rcode(), RCODE::from(u16::from(reply.rcode.0)));
        prop_assert_eq!(read.questions.len(), 1);
        prop_assert_eq!(theirs(&read.questions[0].qname), ours(query.name()));
        prop_assert_eq!(u16::from(read.questions[0].qtype), query.kind().0);

        let ttl = reply.ttl.as_secs();
        match (reply.answer, read.answers.as_slice()) {
            (Answer::Empty, []) => {}
            (Answer::A(address), [record]) => {
                prop_assert_eq!(record.ttl, ttl);
                prop_assert_eq!(theirs(&record.name), ours(query.name()));
                let RData::A(a) = &record.rdata else { panic!("{record:?}") };
                prop_assert_eq!(a.address, u32::from_be_bytes(address));
            }
            (Answer::Aaaa(address), [record]) => {
                prop_assert_eq!(record.ttl, ttl);
                let RData::AAAA(aaaa) = &record.rdata else { panic!("{record:?}") };
                prop_assert_eq!(aaaa.address, u128::from_be_bytes(address));
            }
            (Answer::Hinfo, [record]) => {
                prop_assert_eq!(record.ttl, ttl);
                let RData::HINFO(hinfo) = &record.rdata else { panic!("{record:?}") };
                prop_assert_eq!(hinfo.cpu.to_string(), "RFC8482");
                prop_assert_eq!(hinfo.os.to_string(), "");
            }
            (answer, records) => panic!("{answer:?} read as {records:?}"),
        }
        match (reply.authority, read.name_servers.as_slice()) {
            (Authority::Empty, []) => {}
            (Authority::Soa, [record]) => {
                prop_assert_eq!(record.ttl, ttl);
                prop_assert_eq!(theirs(&record.name), ours(query.name()));
                let RData::SOA(soa) = &record.rdata else { panic!("{record:?}") };
                prop_assert_eq!(theirs(&soa.mname), ours(query.name()));
                prop_assert_eq!(theirs(&soa.rname), Vec::<Vec<u8>>::new());
                prop_assert_eq!(soa.minimum, ttl);
            }
            (authority, records) => panic!("{authority:?} read as {records:?}"),
        }
        prop_assert!(read.additional_records.is_empty());
        match (query.edns(), read.opt()) {
            (None, None) => {}
            (Some(_), Some(opt)) => {
                // not `opt.version`: the reference crate takes it from the
                // octet that holds the DO bit, where RFC 6891, 6.1.3 has it
                // one octet earlier. reply.rs spells the record out instead
                let codes: Vec<(u16, Vec<u8>)> =
                    opt.opt_codes.iter().map(|code| (code.code, code.data.to_vec())).collect();
                let expected: Vec<(u16, Vec<u8>)> = reply
                    .extended_error
                    .map(|error| (15, error.0.to_be_bytes().to_vec()))
                    .into_iter()
                    .collect();
                prop_assert_eq!(codes, expected);
            }
            (asked, answered) => panic!("{asked:?} answered with {answered:?}"),
        }
    }

    #[test]
    fn where_both_read_a_damaged_query_they_agree(packet in known_query().prop_flat_map(damaged)) {
        let (Ok(query), Ok(read)) = (Query::parse(&packet), Packet::parse(&packet)) else {
            return Ok(());
        };
        prop_assert_eq!(read.id(), query.id());
        prop_assert!(!read.has_flags(PacketFlag::RESPONSE));
        prop_assert_eq!(read.opcode(), OPCODE::StandardQuery);
        prop_assert_eq!(read.questions.len(), 1);
        prop_assert_eq!(theirs(&read.questions[0].qname), ours(query.name()));
        prop_assert_eq!(u16::from(read.questions[0].qtype), query.kind().0);
        // they take the class's top bit as multicast DNS's "answer by
        // unicast" flag; here it is part of the class
        prop_assert_eq!(u16::from(read.questions[0].qclass), query.class().0 & 0x7FFF);
        // whenever we report an OPT record, they found one too
        if query.edns().is_some() {
            prop_assert!(read.opt().is_some());
        }
    }
}
