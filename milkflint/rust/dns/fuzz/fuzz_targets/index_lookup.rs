//! An index file, as the front is handed one. Whatever the bytes:
//! validation returns,
//! and what it accepts can be looked into without a panic, never walking
//! further than the deepest rule and never naming a list it does not have.
//!
//! Each input is tried twice: as it is, and with its checksum made right
//! again, so that a damaged file gets past the checksum to the checks
//! that stand between a wrong builder and a lookup.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mfdns_index::format::{Header, checksum};
use mfdns_index::{Domain, Index, ListId, ListSet};

/// Names at every depth a walk can start from or go through.
const NAMES: [&[u8]; 7] = [
    b"zip",
    b"tracker.net",
    b"cdn.tracker.net",
    b"x.ads.example.com",
    b"host.example.org",
    b"a.b.c.d.e.f.g.h",
    b"we!rd.\x00\xff.example",
];

fn look_into(file: &[u8]) {
    let Ok(index) = Index::validate(file) else {
        return;
    };
    let header = *index.header();
    let known = ListSet::first(header.lists);
    for name in NAMES {
        let domain = Domain::new(name).expect("a name in key form");
        let mut hits = index.hits(domain);
        let mut found = 0;
        for hit in hits.by_ref() {
            assert!(!hit.lists.is_empty() && hit.lists.is_subset_of(known), "{hit:?}");
            found += 1;
        }
        assert!(found <= domain.suffixes().count(), "more hits than suffixes");
        assert!(hits.probes() <= u32::from(header.deepest), "walked past the deepest rule");
        for record in index.exact().matches(domain) {
            assert!(hits.saw_exact());
            assert!(record.lists.is_subset_of(known), "{record:?}");
        }
    }
    for list in 0..64 {
        let named = index.list_name(ListId::new(list).expect("under 64")).is_some();
        assert_eq!(named, list < header.lists, "list {list}");
    }
}

fuzz_target!(|data: &[u8]| {
    look_into(data);
    let (Ok(header), Some(body)) = (Header::decode(data), data.len().checked_sub(8)) else {
        return;
    };
    let mut sealed = data.to_vec();
    let sum = checksum(header.key, &sealed[..body]);
    sealed[body..].copy_from_slice(&sum);
    look_into(&sealed);
});
