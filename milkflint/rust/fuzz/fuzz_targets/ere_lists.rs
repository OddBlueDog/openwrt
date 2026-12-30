//! banIP's patterns (musl's regular expressions) and lists of addresses.
#![no_main]

use libfuzzer_sys::fuzz_target;
use milkflint_security::banip::model::{ere, lists};
fuzz_target!(|data: &[u8]| {
    let Some((k, d)) = data.split_first() else {
        return;
    };
    let Ok(text) = std::str::from_utf8(d) else {
        return;
    };
    let (a, b) = text.split_once('\n').unwrap_or((text, "a line of the log"));
    if k % 2 == 0 {
        if let Ok(r) = ere::Regex::new(a) {
            assert!(ere::valid(a), "built, but not valid");
            let _ = r.is_match(b);
        }
        return;
    }
    let _ = lists::parse_list(text);
    let (x, y) = (lists::cidr(a), lists::cidr(b));
    assert_eq!(
        lists::overlaps(x.as_ref(), y.as_ref()),
        lists::overlaps(y.as_ref(), x.as_ref()),
        "overlap one way only"
    );
    if let Some(n) = &x {
        assert!(lists::overlaps(Some(n), Some(n)), "doesn't overlap itself");
        let _ = lists::element_matches(n, b);
    }
});
