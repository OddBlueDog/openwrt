//! A config file and its saved changes. A UCI change must preserve a
//! writable value, delete on empty and leave the old value on refusal.
#![no_main]

use libfuzzer_sys::fuzz_target;
use milkflint_sys::uci::{Batch, Package};
fuzz_target!(|data: &[u8]| {
    let Some((k, d)) = data.split_first() else {
        return;
    };
    let Ok(text) = std::str::from_utf8(d) else {
        return;
    };
    if k % 2 == 0 {
        let (conf, delta) = text.split_once('\x01').unwrap_or((text, ""));
        if let Ok(mut p) = Package::parse("t", conf) {
            p.apply_delta(delta);
            for s in &p.sections {
                let _ = s.to_ucode();
            }
        }
        return;
    }
    let mut b = Batch::new();
    b.set("t", "s", "o", text);
    let script = b.script();
    let line = script
        .strip_suffix("commit t\n")
        .expect("one commit")
        .strip_prefix("set ")
        .expect("set");
    let mut p = Package::parse("t", "config x 's'\noption o 'before'\n").expect("plain config");
    p.apply_delta(line);
    // Batch::script shows even the changes that Batch::apply refuses.
    // libuci allows tab, line feed and carriage return among C0 controls.
    let expected = if text.is_empty() {
        None
    } else if text.bytes().any(|b| matches!(b, 0..=8 | 11..=12 | 14..=31)) {
        Some("before")
    } else {
        Some(text)
    };
    assert_eq!(p.get_str("s", "o"), expected);
    assert_eq!(p.section("s").map(|s| s.stype.as_str()), Some("x"));
});
