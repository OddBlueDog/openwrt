//! blobmsg as call arguments and replies arrive: decoded into JSON values
//! (as every handler's arguments are). It must not panic; and what decodes
//! must encode back and decode to the same value.
#![no_main]

use libfuzzer_sys::fuzz_target;
use milkflint_ubus::{from_reply_bytes, from_table_bytes, to_table_bytes};
use serde_json::Value;

fuzz_target!(|data: &[u8]| {
    let _ = from_reply_bytes::<Value>(data);
    let Ok(value) = from_table_bytes::<Value>(data) else {
        return;
    };
    let bytes = to_table_bytes(&value).expect("a decoded value encodes");
    let again = from_table_bytes::<Value>(&bytes).expect("its encoding decodes");
    assert_eq!(value, again, "decode(encode(v)) != v");
});
