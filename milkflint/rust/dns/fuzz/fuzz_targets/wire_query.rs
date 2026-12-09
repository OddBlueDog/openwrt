//! A packet from a device, as the front reads it off its socket. Whatever
//! the bytes: no panic, no hang, never more bytes out than came in for a
//! packet that could not be read, and every answer the filter can make to a
//! packet it could read is itself a well-formed response to that question.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mfdns_wire::{
    Answer, Authority, ExtendedError, Query, REPLY_MAX, Rcode, Reply, Response, Ttl, refusal,
};

fuzz_target!(|data: &[u8]| {
    if let Some(answer) = refusal(data, Rcode::FORMERR) {
        assert!(answer.len() <= data.len(), "more bytes out than in");
        assert_eq!(answer[..2], data[..2], "another query's ID");
    }
    let Ok(query) = Query::parse(data) else {
        return;
    };
    assert!(Response::parse(data).is_err(), "a query read as a response");
    let mut buffer = [0_u8; REPLY_MAX];
    for answer in [Answer::Empty, Answer::A([0; 4]), Answer::Aaaa([0; 16]), Answer::Hinfo] {
        let reply = Reply {
            rcode: Rcode::NXDOMAIN,
            answer,
            authority: Authority::Soa,
            ttl: Ttl::MAX,
            extended_error: Some(ExtendedError::BLOCKED),
        };
        let len = reply.write(&query.asked(), &mut buffer).expect("REPLY_MAX holds any reply");
        let response = Response::parse(&buffer[..len]).expect("a reply made here is a response");
        assert_eq!(response.id(), query.id());
        assert_eq!(response.question(), query.question());
        assert_eq!(response.rcode(), Rcode::NXDOMAIN);
        assert_eq!(response.aliases().count(), 0);
    }
});
