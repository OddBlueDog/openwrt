//! A message from ubusd as milkflintd reads it off the socket: the first 12
//! bytes (header and the container's length), then the rest as the
//! message's attributes. Whatever the bytes, it must not panic or hang.
#![no_main]

use libfuzzer_sys::fuzz_target;
use milkflint_ubus::proto::{self, Fields};

fuzz_target!(|data: &[u8]| {
    let Some((start, body)) = data.split_first_chunk::<12>() else {
        return;
    };
    if let Ok((_header, len)) = proto::parse_start(start) {
        // the reader takes exactly `len` more bytes
        let body = body.get(..len).unwrap_or(body);
        let _ = Fields::parse(body);
    }
    // and the attributes alone, whatever the header said
    let _ = Fields::parse(body);
});
