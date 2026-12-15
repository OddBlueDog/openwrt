//! "Let it through" accepts a single name. The editor separately accepts
//! whole files of rules. Exercise both paths without writing any files.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mfdns_build::{OWN_RULES_MAX, allow_rule, own_rules};
use mfdns_index::{Exact, Kind, Scope, Types};

fuzz_target!(|data: &[u8]| {
    let file = own_rules(data).expect("any input can be read as a rules file");
    let table = Exact::validate(&file.table, 0).expect("the front accepts the compiled table");
    assert_eq!(table.len(), usize::try_from(file.report.rules).unwrap());
    assert!(table.len() <= OWN_RULES_MAX);

    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let Some((name, line)) = allow_rule(text) else {
        return;
    };
    let trimmed = text.trim_matches(' ');
    assert!(
        trimmed
            .strip_suffix('.')
            .unwrap_or(trimmed)
            .eq_ignore_ascii_case(&name)
    );
    assert!((1..=253).contains(&name.len()) && name.contains('.'));
    for label in name.split('.') {
        assert!((1..=63).contains(&label.len()));
        assert!(
            label
                .bytes()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'))
        );
    }
    assert!(!name.bytes().all(|b| b.is_ascii_digit() || b == b'.') || name.split('.').count() != 4);
    assert_eq!(line, format!("@@||{name}^"));
    let saved = own_rules(line.as_bytes()).unwrap();
    assert_eq!(saved.report.lines, 1);
    let exact = Exact::validate(&saved.table, 0).unwrap();
    assert_eq!(exact.len(), 1);
    let record = exact.get(0).unwrap();
    assert_eq!(record.domain.as_bytes(), name.as_bytes());
    assert_eq!(record.kind, Kind::Allow);
    assert_eq!(record.scope, Scope::Subtree);
    assert_eq!(record.types, Types::ALL);
    assert!(record.lists.is_empty());
});
