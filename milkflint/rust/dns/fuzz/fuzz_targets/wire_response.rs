//! An answer from the resolver behind the filter, as the front reads it
//! off its socket. Whatever the bytes: no panic, no hang, and every CNAME
//! target handed out is a name in its own right.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mfdns_wire::{MAX_NAME, Name, Query, Response};

fuzz_target!(|data: &[u8]| {
    let Ok(response) = Response::parse(data) else {
        return;
    };
    assert!(Query::parse(data).is_err(), "a response read as a query");
    assert!(response.question().len() >= 5);
    let answers = usize::from(u16::from_be_bytes([data[6], data[7]]));
    let mut seen = 0_usize;
    for target in response.aliases() {
        assert!(target.as_wire().len() <= MAX_NAME);
        // uncompressed, it reads back as the same name, to its last octet
        let (again, end) = Name::read(target.as_wire(), 0).expect("a name's own wire form");
        assert_eq!(again.as_wire(), target.as_wire());
        assert_eq!(end, target.as_wire().len());
        seen += 1;
    }
    assert!(seen <= answers, "more CNAMEs than answer records");
});
