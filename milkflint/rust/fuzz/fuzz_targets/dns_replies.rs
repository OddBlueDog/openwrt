//! A DNS answer, read by the three readers there are of one: they must
//! agree where a name ends, on the rcode, and on how many addresses there are.
#![no_main]

use libfuzzer_sys::fuzz_target;
use milkflint_bench::dnswire;
use milkflint_collectors::network_quality::dns;
use milkflint_sys::resolv;
fuzz_target!(|d: &[u8]| {
    for at in 0..d.len().min(24) {
        if let Some((_, end)) = resolv::read_name(d, at) {
            assert_eq!(
                resolv::skip_name(d, at),
                Some(end),
                "read_name and skip_name end apart at {at}"
            );
        }
    }
    if d.len() < 12 {
        return;
    } // less than a DNS header
    let Some(r) = dns::parse(d) else { return };
    let b = dnswire::parse(d, r.id).expect("the bench's reader takes what Network Quality's does");
    assert_eq!(b.rc, r.rcode, "rcode");
    // Network Quality's reader counts only the internet class's
    assert!(
        b.n >= i64::try_from(r.a.len()).unwrap(),
        "{b:?} vs {:?}",
        r.a
    );
});
