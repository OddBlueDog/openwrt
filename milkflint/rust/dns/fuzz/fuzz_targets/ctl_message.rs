//! A control message, as the front and the router's side read them off
//! their socket, and the settings and policy files. Whatever the bytes: decoding
//! returns, and a message it gives is written back as a frame of the
//! allowed size that reads as the same message again.
#![no_main]

use core::fmt::Debug;

use libfuzzer_sys::fuzz_target;
use mfdns_ctl::{Config, CtlError, PREFIX_LEN, Policies, Request, Response, body, frame_len};

/// Checks that `frame` is `message` written out whole, and reads as it.
fn reads_back<T: PartialEq + Debug>(message: &T, frame: &[u8], decode: fn(&[u8]) -> Result<T, CtlError>) {
    let prefix = *frame.first_chunk::<PREFIX_LEN>().expect("a frame starts with its length");
    assert_eq!(frame_len(prefix), Ok(frame.len() - PREFIX_LEN), "{message:?}");
    let after_length = body(frame).expect("a frame as long as it says");
    assert_eq!(decode(after_length).as_ref(), Ok(message));
}

fuzz_target!(|data: &[u8]| {
    if let Ok(request) = Request::decode(data) {
        reads_back(&request, &request.encode(), Request::decode);
    }
    if let Ok(response) = Response::decode(data) {
        reads_back(&response, &response.encode(), Response::decode);
    }
    if let Ok(config) = Config::decode(data) {
        reads_back(&config, &config.encode(), Config::decode);
    }
    if let Ok(policies) = Policies::decode(data) {
        reads_back(&policies, &policies.encode(), Policies::decode);
    }
    // and as a file holds one: the length first, and nothing after
    if let Ok(after_length) = body(data) {
        assert_eq!(after_length.len() + PREFIX_LEN, data.len());
    }
});
