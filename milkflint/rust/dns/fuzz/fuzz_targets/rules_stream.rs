//! A whole list as the builder is fed it: the first octet says how the
//! list is read, whether it comes gzipped through the fetch's limits (as
//! a download does) and in what size of pieces it arrives; the rest is the
//! list. Whatever the bytes: no panic, no hang, the index that comes out
//! passes the check every index must pass, and it is the same index
//! however the bytes were cut on their way in. A gzip stream that fails
//! fails however it is cut, and leaves no trace of the list.
#![no_main]

use core::time::Duration;

use libfuzzer_sys::fuzz_target;
use mfdns_build::{Builder, Dialect, Limits, ListSpec, Role, TopLevel};
use mfdns_fetch::Body;
use mfdns_index::{Index, Kind, SipKey, Types};
use mfdns_rules::Scope;

/// The index of `list` cut into pieces of `piece`, and whether its gzip
/// stream (if `gzip`) failed.
fn build(spec: &ListSpec, list: &[u8], piece: usize, gzip: bool) -> (Vec<u8>, bool) {
    let key = SipKey::new(0x0123_4567_89AB_CDEF, 0x0F1E_2D3C_4B5A_6978);
    let mut builder =
        Builder::new(key, vec![spec.clone()], &["lan", "home.arpa"], Limits::DEFAULT).expect("one list");
    let mut reader = builder.read(0).expect("list 0");
    let failed = if gzip {
        let now = || Duration::ZERO;
        let limits = mfdns_fetch::Limits { ratio: 1000, ..mfdns_fetch::Limits::DEFAULT };
        let mut body = Body::new(limits, &now);
        list.chunks(piece).any(|bytes| body.feed(bytes, &mut |out| reader.feed(out)).is_err())
            || body.finish().is_err()
    } else {
        for bytes in list.chunks(piece) {
            reader.feed(bytes);
        }
        false
    };
    let report = if failed {
        // a download that fails leaves nothing of itself
        drop(reader);
        None
    } else {
        reader.finish_complete()
    };
    let built = builder.finish().expect("any list builds");
    if let Some(report) = report {
        assert_eq!(built.report.lists, [report]);
    } else {
        assert_eq!(built.report.entries, 0);
        assert_eq!(built.report.rules, 0);
    }
    let index = Index::validate(&built.file).expect("what is built validates");
    assert_eq!(index.header().entries, built.report.entries);
    assert_eq!(u64::from(index.header().rules), built.report.rules);
    // Exact-only rules also have markers. A stored hash collision can
    // merge markers but must never make the exact name unreachable.
    let exact = index.exact();
    let typed = (0..exact.len()).filter_map(|i| exact.get(i)).filter(|row| {
        row.types != Types::ALL && matches!(row.kind, Kind::Block | Kind::Important)
    }).count();
    assert!(built.report.rules <= u64::from(built.report.entries) + typed as u64);
    for i in 0..exact.len() {
        let record = exact.get(i).expect("validated record");
        assert!(index.hits(record.domain).may_have_exact());
    }
    if spec.role == Role::Allow {
        assert_eq!(built.report.rules, 0);
    } else {
        assert!(built.report.rules <= built.report.lists[0].rules);
    }
    (built.file, failed)
}

fuzz_target!(|data: &[u8]| {
    let Some((&how, list)) = data.split_first() else {
        return;
    };
    let spec = ListSpec {
        name: "fuzzed".to_owned(),
        role: if how & 4 == 0 { Role::Block } else { Role::Allow },
        dialect: Dialect {
            plain: if how & 1 == 0 { Scope::Host } else { Scope::Subtree },
            top_level: if how & 2 == 0 { TopLevel::Refuse } else { TopLevel::Allow },
        },
    };
    let gzip = how & 0x80 != 0;
    let piece = usize::from((how >> 3) & 0x0F) + 1;
    let whole = build(&spec, list, list.len().max(1), gzip);
    assert_eq!(build(&spec, list, piece, gzip), whole, "cut into pieces of {piece}");
});
