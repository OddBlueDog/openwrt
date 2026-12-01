//! Text through the JSON reader every state file goes through (ucode's
//! `json()`: json-c's lenient tokener). It must not panic or hang; and what
//! parses must print as JSON that parses, printing the same again.
#![no_main]

use libfuzzer_sys::fuzz_target;
use milkflint_core::ucjson;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let Ok(value) = ucjson::parse(text) else {
        return;
    };
    let printed = ucjson::to_string(&value);
    let again = ucjson::parse(&printed).expect("printed JSON parses");
    assert_eq!(
        printed,
        ucjson::to_string(&again),
        "print(parse(print(v))) != print(v)"
    );
});
