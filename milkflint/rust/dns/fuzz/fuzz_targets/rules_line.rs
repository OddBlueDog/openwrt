//! One line of a list, as the builder reads it out of a download: the first
//! octet picks how the list is to be read, the rest is the line. Whatever
//! the bytes: no panic, no hang, and every rule that comes out is on a name
//! that is one, lower case, and not a whole top-level name unless the list
//! may hold those.
#![no_main]

use libfuzzer_sys::fuzz_target;
use mfdns_rules::{Dialect, Item, Scope, TopLevel, parse_line};

fuzz_target!(|data: &[u8]| {
    let Some((&how, line)) = data.split_first() else {
        return;
    };
    let dialect = Dialect {
        plain: if how & 1 == 0 { Scope::Host } else { Scope::Subtree },
        top_level: if how & 2 == 0 { TopLevel::Refuse } else { TopLevel::Allow },
    };
    let mut owned = parse_line(line, dialect);
    mfdns_rules::parse_line_into(line,dialect,&mut [0; mfdns_rules::MAX_NAME],|item| {
        let expected = owned.next().expect("same item count").map_name(|name| name.as_bytes().to_vec());
        assert_eq!(item.map_name(<[u8]>::to_vec),expected);
    });
    assert!(owned.next().is_none());
    let mut items = 0_usize;
    for item in parse_line(line, dialect) {
        items += 1;
        let (Item::Rule(rule) | Item::Disable(rule)) = item else {
            continue;
        };
        let name = rule.name.as_bytes();
        assert!(!name.is_empty() && name.len() <= 253, "{}", rule.name);
        for label in name.split(|octet| *octet == b'.') {
            assert!((1..=63).contains(&label.len()), "{}", rule.name);
            let in_alphabet = |octet: &u8| {
                octet.is_ascii_lowercase() || octet.is_ascii_digit() || b"-_".contains(octet)
            };
            assert!(label.iter().all(in_alphabet), "{}", rule.name);
        }
        assert!(
            dialect.top_level == TopLevel::Allow || name.contains(&b'.'),
            "{} is a whole top-level name",
            rule.name
        );
    }
    assert!(items <= line.len(), "more rules than octets");
});
