//! Whole builds: lists in, an index out, validated and looked into, and
//! compared with going through the lists' lines by hand.

#![expect(
    clippy::shadow_unrelated,
    reason = "a test goes through its cases one after another under the same names"
)]

use std::collections::{BTreeMap, BTreeSet};

use mfdns_index::{Domain, Index, Kind, ListId, Scope, SipKey, Walk};
use mfdns_rules::Scope as Reach;
use proptest::prelude::*;

use crate::output::Palette;
use crate::{
    BuildError, Builder, Built, Dialect, Limits, ListReport, ListSpec, Role, Skip, TopLevel,
};

const KEY: SipKey = SipKey::new(0x0123_4567_89AB_CDEF, 0x0F1E_2D3C_4B5A_6978);

/// How most lists are read.
const USUAL: Dialect = Dialect {
    plain: Reach::Host,
    top_level: TopLevel::Refuse,
};

/// A list of top-level names.
const TOP_LEVEL: Dialect = Dialect {
    plain: Reach::Subtree,
    top_level: TopLevel::Allow,
};

fn spec(name: &str, role: Role, dialect: Dialect) -> ListSpec {
    ListSpec {
        name: name.to_owned(),
        role,
        dialect,
    }
}

fn blocklist(name: &str) -> ListSpec {
    spec(name, Role::Block, USUAL)
}

/// Builds `lists`, each fed whole, with `protected` names and `limits`.
fn build_with(lists: &[(ListSpec, &str)], protected: &[&str], limits: Limits) -> Built {
    let specs = lists.iter().map(|(spec, _)| spec.clone()).collect();
    let mut builder = Builder::new(KEY, specs, protected, limits).unwrap();
    for (number, (_, text)) in lists.iter().enumerate() {
        let mut reader = builder.read(number).unwrap();
        reader.feed(text.as_bytes());
        let report = reader.finish();
        assert_eq!(builder.report(number), Some(&report));
    }
    builder.finish().unwrap()
}

fn build(lists: &[(ListSpec, &str)]) -> Built {
    build_with(lists, &[], Limits::DEFAULT)
}

fn domain(name: &str) -> Domain<'_> {
    Domain::new(name.as_bytes()).unwrap()
}

/// The lists' names for a set, in the index's order.
fn names(index: &Index<'_>, lists: mfdns_index::ListSet) -> Vec<String> {
    lists
        .iter()
        .map(|list| index.list_name(list).unwrap().to_owned())
        .collect()
}

/// What blocks `name`: each hit as "suffix: lists".
fn blocked_by(index: &Index<'_>, name: &str) -> Vec<String> {
    index
        .hits(domain(name))
        .map(|hit| format!("{}: {}", hit.suffix, names(index, hit.lists).join(" ")))
        .collect()
}

/// What the exact-string table says of `name`: "name kind reach: lists".
fn said_of(index: &Index<'_>, name: &str) -> Vec<String> {
    index
        .exact()
        .matches(domain(name))
        .map(|record| {
            let lists = names(index, record.lists).join(" ");
            format!(
                "{} {:?} {:?}: {lists}",
                record.domain, record.kind, record.scope
            )
        })
        .collect()
}

fn skipped(report: &ListReport, skip: Skip) -> u64 {
    report.skipped[skip.index()]
}

#[test]
fn three_lists_from_end_to_end() {
    let ads = "! Title: ads\n\
               ||ads.example.com^\n\
               ||Tracker.NET^\n\
               0.0.0.0 host.example.org\n\
               @@||cdn.tracker.net^\n\
               ||bad*.example^\n\
               \n\
               ||ads.example.com^\n";
    let malware = "||tracker.net^\r\n||evil.example^$important\r\n@@||evil.example^\r\n";
    let mine = "good.example.com\n||partner.net^\n# a note\n";
    let built = build(&[
        (blocklist("ads"), ads),
        (blocklist("malware"), malware),
        (spec("mine", Role::Allow, USUAL), mine),
    ]);
    let index = Index::validate(&built.file).unwrap();

    assert_eq!(
        blocked_by(&index, "ads.example.com"),
        ["ads.example.com: ads"]
    );
    assert_eq!(
        blocked_by(&index, "x.y.ads.example.com"),
        ["ads.example.com: ads"]
    );
    assert_eq!(
        blocked_by(&index, "tracker.net"),
        ["tracker.net: ads malware"]
    );
    assert_eq!(
        blocked_by(&index, "cdn.tracker.net"),
        ["tracker.net: ads malware"]
    );
    assert_eq!(
        blocked_by(&index, "host.example.org"),
        ["host.example.org: ads"]
    );
    assert_eq!(
        blocked_by(&index, "www.host.example.org"),
        Vec::<String>::new()
    );
    assert_eq!(
        blocked_by(&index, "evil.example"),
        ["evil.example: malware"]
    );
    // an allowlist blocks nothing, and an ancestor of a rule nothing either
    assert_eq!(blocked_by(&index, "good.example.com"), Vec::<String>::new());
    assert_eq!(blocked_by(&index, "partner.net"), Vec::<String>::new());
    assert_eq!(blocked_by(&index, "example.com"), Vec::<String>::new());

    assert_eq!(
        said_of(&index, "a.cdn.tracker.net"),
        ["cdn.tracker.net Exception Subtree: ads"]
    );
    assert_eq!(
        said_of(&index, "evil.example"),
        [
            "evil.example Exception Subtree: malware",
            "evil.example Important Subtree: malware"
        ]
    );
    assert_eq!(
        said_of(&index, "good.example.com"),
        ["good.example.com Allow Host: mine"]
    );
    assert_eq!(
        said_of(&index, "www.good.example.com"),
        Vec::<String>::new()
    );
    assert_eq!(
        said_of(&index, "www.partner.net"),
        ["partner.net Allow Subtree: mine"]
    );

    let [ads_report, malware_report, mine_report] = built.report.lists.as_slice() else {
        panic!("three reports, one a list");
    };
    assert_eq!(
        (ads_report.lines, ads_report.rules, ads_report.exceptions),
        (8, 3, 1)
    );
    assert_eq!(skipped(ads_report, Skip::InnerWildcard), 1);
    assert_eq!(ads_report.not_taken(), 1);
    assert_eq!(
        (
            malware_report.lines,
            malware_report.rules,
            malware_report.exceptions
        ),
        (3, 2, 1)
    );
    assert_eq!(malware_report.not_taken(), 0);
    assert_eq!(
        (mine_report.lines, mine_report.rules, mine_report.exceptions),
        (3, 2, 0)
    );
    // four blocked names, two ancestors and three exact-only names
    assert_eq!((built.report.rules, built.report.entries), (4, 9));
    assert_eq!(index.header().entries, 9);
    assert_eq!(index.header().rules, 4);
    assert_eq!(index.header().deepest, 3);
    assert_eq!(index.header().walk, Walk::FromTwoLabels);
    assert!(built.report.peak_bytes >= built.file.len());
    // the buffer the file was written into grew to the file's size, to the byte
    assert_eq!(built.file.capacity(), built.file.len());
}

#[test]
fn an_index_of_no_lists_and_of_empty_lists() {
    let built = build(&[]);
    let index = Index::validate(&built.file).unwrap();
    assert_eq!((built.report.rules, built.report.entries), (0, 0));
    assert_eq!(blocked_by(&index, "example.com"), Vec::<String>::new());

    let built = build(&[
        (blocklist("empty"), ""),
        (blocklist("comments"), "! nothing\n\n# here\n"),
    ]);
    let index = Index::validate(&built.file).unwrap();
    assert_eq!(index.header().lists, 2);
    assert_eq!(index.list_name(ListId::new(1).unwrap()), Some("comments"));
    assert_eq!(built.report.lists[0], ListReport::default());
    assert_eq!(
        built.report.lists[1],
        ListReport {
            lines: 3,
            ..ListReport::default()
        }
    );
}

#[test]
fn bytes_arrive_in_pieces_of_any_size() {
    let text = "\u{feff}||one.example^\r\n0.0.0.0 two.example three.example\n\n||four.example^";
    let whole = build(&[(blocklist("list"), text)]);
    assert_eq!(whole.report.lists[0].lines, 4);
    assert_eq!(whole.report.lists[0].rules, 4);
    for size in [1, 2, 3, 7, 16, 1000] {
        let mut builder = Builder::new(KEY, vec![blocklist("list")], &[], Limits::DEFAULT).unwrap();
        let mut reader = builder.read(0).unwrap();
        for piece in text.as_bytes().chunks(size) {
            reader.feed(piece);
        }
        let _: ListReport = reader.finish();
        assert_eq!(builder.finish().unwrap(), whole, "pieces of {size}");
    }
    // line by line is the same as fed whole
    let mut builder = Builder::new(KEY, vec![blocklist("list")], &[], Limits::DEFAULT).unwrap();
    let mut reader = builder.read(0).unwrap();
    for line in text.lines() {
        reader.line(line.as_bytes());
    }
    let _: ListReport = reader.finish();
    assert_eq!(builder.finish().unwrap(), whole);
}

#[test]
fn a_line_too_long_is_passed_over_wherever_it_is_cut() {
    let long = "x".repeat(5000);
    let text = format!("||one.example^\n||{long}.example^\n||two.example^\n||{long}");
    let whole = build(&[(blocklist("list"), &text)]);
    let report = &whole.report.lists[0];
    assert_eq!(
        (report.lines, report.rules, skipped(report, Skip::TooLong)),
        (4, 2, 2)
    );
    for size in [1, 100, 4096, 4097, 6000] {
        let mut builder = Builder::new(KEY, vec![blocklist("list")], &[], Limits::DEFAULT).unwrap();
        let mut reader = builder.read(0).unwrap();
        for piece in text.as_bytes().chunks(size) {
            reader.feed(piece);
        }
        let _: ListReport = reader.finish();
        assert_eq!(builder.finish().unwrap(), whole, "pieces of {size}");
    }
    // exactly the longest line there may be, arriving in pieces, is read
    let widest = format!("||ok.example^ #{}", "x".repeat(4096 - 15));
    assert_eq!(widest.len(), 4096);
    let mut builder = Builder::new(KEY, vec![blocklist("list")], &[], Limits::DEFAULT).unwrap();
    let mut reader = builder.read(0).unwrap();
    for piece in format!("{widest}\n").as_bytes().chunks(1000) {
        reader.feed(piece);
    }
    let report = reader.finish();
    assert_eq!((report.lines, report.rules, report.not_taken()), (1, 1, 0));
    // and so is one that is whole before its line feed arrives
    let mut reader = builder.read(0).unwrap();
    reader.feed(widest.as_bytes());
    reader.feed(b"\n");
    let report = reader.finish();
    assert_eq!((report.lines, report.rules, report.not_taken()), (1, 1, 0));
}

#[test]
fn what_a_reader_holds_does_not_grow_with_a_line_or_a_list() {
    let mut builder = Builder::new(KEY, vec![blocklist("list")], &[], Limits::DEFAULT).unwrap();
    let mut reader = builder.read(0).unwrap();
    // a megabyte with no line feed in it: nothing of it is kept
    for _ in 0..1000 {
        reader.feed(&[b'x'; 1000]);
        assert!(
            reader.carry.capacity() <= 2 * 4096,
            "{} bytes kept",
            reader.carry.capacity()
        );
    }
    reader.feed(b"\n||one.example^\n");
    // entries are gathered a chunk at a time, each of one size
    assert_eq!(reader.chunk.capacity(), crate::merge::CHUNK);
    let report = reader.finish();
    assert_eq!(
        (report.lines, report.rules, skipped(&report, Skip::TooLong)),
        (2, 1, 1)
    );
}

#[test]
fn a_reader_that_is_dropped_leaves_no_trace() {
    let mut builder = Builder::new(
        KEY,
        vec![blocklist("failed"), blocklist("fine")],
        &[],
        Limits::DEFAULT,
    )
    .unwrap();
    let mut reader = builder.read(0).unwrap();
    reader.feed(b"||half.example^\n@@||other.example^\n||cut-off.exam");
    drop(reader);
    let mut reader = builder.read(1).unwrap();
    reader.feed(b"||fine.example^\n");
    let _: ListReport = reader.finish();
    let built = builder.finish().unwrap();
    let index = Index::validate(&built.file).unwrap();
    assert_eq!(blocked_by(&index, "half.example"), Vec::<String>::new());
    assert_eq!(blocked_by(&index, "fine.example"), ["fine.example: fine"]);
    assert!(index.exact().is_empty());
    assert_eq!(built.report.lists[0], ListReport::default());
    assert_eq!(built.report.rules, 1);
    // read again, as after a retry, it is taken whole
    let mut builder = Builder::new(KEY, vec![blocklist("retried")], &[], Limits::DEFAULT).unwrap();
    drop(builder.read(0).unwrap());
    let mut reader = builder.read(0).unwrap();
    reader.feed(b"||half.example^\n");
    assert_eq!(reader.finish().rules, 1);
}

#[test]
fn badfilter_switches_a_rule_off_in_its_own_list_only() {
    let first = "||a.example^\n||b.example^\n||a.example^$badfilter\n\
                 ||c.example^$important\n||c.example^$important,badfilter\n\
                 @@||d.example^\n@@||d.example^$badfilter\n\
                 0.0.0.0 e.example\n||e.example^$badfilter\n\
                 ||never-there.example^$badfilter\n";
    let second = "||a.example^\n||c.example^$important\n@@||d.example^\n";
    let built = build(&[(blocklist("first"), first), (blocklist("second"), second)]);
    let index = Index::validate(&built.file).unwrap();
    assert_eq!(blocked_by(&index, "a.example"), ["a.example: second"]);
    assert_eq!(blocked_by(&index, "b.example"), ["b.example: first"]);
    assert_eq!(blocked_by(&index, "c.example"), ["c.example: second"]);
    assert_eq!(
        said_of(&index, "c.example"),
        ["c.example Important Subtree: second"]
    );
    assert_eq!(
        said_of(&index, "d.example"),
        ["d.example Exception Subtree: second"]
    );
    // a hosts line is another rule than `||e.example^`: it stays
    assert_eq!(blocked_by(&index, "e.example"), ["e.example: first"]);
    assert_eq!(blocked_by(&index, "www.e.example"), Vec::<String>::new());
    let report = &built.report.lists[0];
    assert_eq!(
        (report.rules, report.exceptions, report.disabled),
        (2, 0, 5)
    );
    assert_eq!(built.report.lists[1].disabled, 0);
}

#[test]
fn an_important_exception_and_an_allowlist_line_switched_off() {
    let block = "||a.example^$important\n@@||a.example^$important\n@@||b.example^\n";
    let allow = "a.example\nb.example\nb.example$badfilter\n@@||c.example^\n";
    let built = build(&[
        (blocklist("block"), block),
        (spec("allow", Role::Allow, USUAL), allow),
    ]);
    let index = Index::validate(&built.file).unwrap();
    assert_eq!(
        said_of(&index, "a.example"),
        [
            "a.example Allow Host: allow",
            "a.example Important Subtree: block",
            "a.example ImportantException Subtree: block"
        ]
    );
    // in an allowlist every rule allows, exceptions too, and `$badfilter` takes one out
    assert_eq!(
        said_of(&index, "b.example"),
        ["b.example Exception Subtree: block"]
    );
    assert_eq!(
        said_of(&index, "c.example"),
        ["c.example Allow Subtree: allow"]
    );
    assert_eq!(
        (
            built.report.lists[0].rules,
            built.report.lists[0].exceptions
        ),
        (1, 2)
    );
    assert_eq!(
        (built.report.lists[1].rules, built.report.lists[1].disabled),
        (2, 1)
    );
}

#[test]
fn over_256_combinations_of_lists_take_two_octets_an_entry() {
    // nine lists; name `n` is in the lists whose bit is set in `n`
    let texts: Vec<String> = (0..9)
        .map(|list| {
            let lines: Vec<String> = (1_u32..=300)
                .filter(|number| number & (1 << list) != 0)
                .map(|number| format!("||n{number}.example^\n"))
                .collect();
            lines.concat()
        })
        .collect();
    let lists: Vec<(ListSpec, &str)> = texts
        .iter()
        .enumerate()
        .map(|(number, text)| (blocklist(&format!("l{number}")), text.as_str()))
        .collect();
    let built = build(&lists);
    let index = Index::validate(&built.file).unwrap();
    assert_eq!(index.header().set_width, mfdns_index::format::SetWidth::Two);
    assert_eq!((index.header().palette, built.report.rules), (300, 300));
    for number in [1_u64, 255, 256, 257, 300] {
        let hits: Vec<u64> = index
            .hits(domain(&format!("n{number}.example")))
            .map(|hit| hit.lists.bits())
            .collect();
        assert_eq!(hits, [number], "{number}");
    }
}

/// Two names whose hashes agree on every bit the file keeps are one
/// entry, with the lists of both: a collision can only block.
#[test]
fn keys_that_agree_on_every_stored_bit_are_one_entry() {
    use crate::merge::{HOST, Run, SUBTREE, entry};
    let list = |number: u8| ListId::new(number).unwrap();
    let mut builder = Builder::new(
        KEY,
        vec![blocklist("one"), blocklist("two")],
        &[],
        Limits::DEFAULT,
    )
    .unwrap();
    // three keys in one bucket: the first two differ below the 40 stored bits
    builder.runs.push(Run::seal(
        list(0),
        vec![
            entry(0x0000_0000_0100_0010, SUBTREE),
            entry(0x0000_0000_0200_0000, HOST),
        ],
    ));
    builder.runs.push(Run::seal(
        list(1),
        vec![
            entry(0x0000_0000_0100_0020, HOST),
            entry(0x0000_0000_0100_0030, 0),
        ],
    ));
    builder.deepest = 2;
    let built = builder.finish().unwrap();
    let index = Index::validate(&built.file).unwrap();
    assert_eq!((built.report.entries, built.report.rules), (2, 2));
    assert_eq!(index.header().palette, 2);
    // rests 00 00 00 00 01 and 00 00 00 00 02, sets 0 and 1, then the palette
    let entries_at = 64 + 8;
    assert_eq!(
        built.file[entries_at..entries_at + 11],
        [0, 0, 0, 0, 1, 0, 0, 0, 0, 2, 0x10]
    );
    let palette_at = entries_at + 11;
    let both = [1_u64.to_le_bytes(), 3_u64.to_le_bytes()].concat();
    assert_eq!(built.file[palette_at..palette_at + 16], both);
}

#[test]
fn a_rule_seen_twice_and_in_both_reaches_is_one_name() {
    let text =
        "||a.example^\n||A.example^\n0.0.0.0 a.example\n0.0.0.0 a.example\n0.0.0.0 b.example\n";
    let built = build(&[(blocklist("list"), text)]);
    let index = Index::validate(&built.file).unwrap();
    assert_eq!(built.report.lists[0].rules, 2);
    assert_eq!((built.report.rules, built.report.entries), (2, 2));
    assert_eq!(blocked_by(&index, "www.a.example"), ["a.example: list"]);
    assert_eq!(blocked_by(&index, "www.b.example"), Vec::<String>::new());
}

#[test]
fn no_list_blocks_a_protected_name() {
    let text = "||lan^\n||printer.lan^\n0.0.0.0 router.home.arpa\n||ads.example.com^\n\
                @@||printer.lan^\n||lan.example.com^\n||notlan^\n";
    let lists = [(spec("tlds", Role::Block, TOP_LEVEL), text)];
    let built = build_with(&lists, &["lan", "home.arpa"], Limits::DEFAULT);
    let index = Index::validate(&built.file).unwrap();
    assert_eq!(blocked_by(&index, "printer.lan"), Vec::<String>::new());
    assert_eq!(blocked_by(&index, "lan"), Vec::<String>::new());
    assert_eq!(blocked_by(&index, "router.home.arpa"), Vec::<String>::new());
    assert_eq!(
        blocked_by(&index, "ads.example.com"),
        ["ads.example.com: tlds"]
    );
    // only whole labels make a name protected
    assert_eq!(
        blocked_by(&index, "lan.example.com"),
        ["lan.example.com: tlds"]
    );
    assert_eq!(blocked_by(&index, "x.notlan"), ["notlan: tlds"]);
    let report = &built.report.lists[0];
    assert_eq!(
        (report.protected, report.rules, report.exceptions),
        (3, 3, 1)
    );
    assert_eq!(report.not_taken(), 3);
}

#[test]
fn a_list_of_top_level_names_starts_every_walk_a_label_higher() {
    let tlds = "||zip^$denyallow=fine.zip\n||mov^\n";
    let usual = "||ads.example.com^\n||zip^\n";
    let built = build(&[
        (spec("tlds", Role::Block, TOP_LEVEL), tlds),
        (blocklist("usual"), usual),
    ]);
    let index = Index::validate(&built.file).unwrap();
    assert_eq!(index.header().walk, Walk::FromOneLabel);
    assert_eq!(blocked_by(&index, "anything.zip"), ["zip: tlds"]);
    assert_eq!(blocked_by(&index, "mov"), ["mov: tlds"]);
    assert_eq!(
        said_of(&index, "www.fine.zip"),
        ["fine.zip Exclusion Subtree: tlds"]
    );
    // the other list's rules are found through their top-level names too
    assert_eq!(
        blocked_by(&index, "x.ads.example.com"),
        ["ads.example.com: usual"]
    );
    assert_eq!(blocked_by(&index, "example.com"), Vec::<String>::new());
    assert_eq!(skipped(&built.report.lists[1], Skip::TopLevel), 1);
    // zip, fine.zip, mov, com, example.com, ads.example.com
    assert_eq!((built.report.rules, built.report.entries), (3, 6));

    // a top-level allow must also be reachable from the first probe
    let built = build(&[
        (spec("allowed", Role::Allow, TOP_LEVEL), "zip\n"),
        (blocklist("usual"), usual),
    ]);
    let index = Index::validate(&built.file).unwrap();
    assert_eq!(index.header().walk, Walk::FromOneLabel);
    let mut walk = index.hits(domain("a.zip"));
    assert!(walk.next().is_none() && walk.saw_exact());
    assert_eq!(said_of(&index, "a.zip"), ["zip Allow Subtree: allowed"]);
}

#[test]
fn limits_stop_a_list_from_taking_more() {
    let text = "||a.example^\n||b.example^\n||c.example^\n@@||x.example^\n@@||y.example^\n";
    let lists = [(blocklist("one"), text), (blocklist("two"), text)];

    let limits = Limits {
        rules_per_list: 2,
        ..Limits::DEFAULT
    };
    let built = build_with(&lists, &[], limits);
    assert_eq!(
        (
            built.report.lists[0].rules,
            built.report.lists[0].over_limit
        ),
        (2, 1)
    );
    assert_eq!(
        (
            built.report.lists[1].rules,
            built.report.lists[1].over_limit
        ),
        (2, 1)
    );

    let limits = Limits {
        rules_total: 4,
        ..Limits::DEFAULT
    };
    let built = build_with(&lists, &[], limits);
    assert_eq!(
        (
            built.report.lists[0].rules,
            built.report.lists[0].over_limit
        ),
        (3, 0)
    );
    assert_eq!(
        (
            built.report.lists[1].rules,
            built.report.lists[1].over_limit
        ),
        (1, 2)
    );
    let index = Index::validate(&built.file).unwrap();
    assert_eq!(blocked_by(&index, "a.example"), ["a.example: one two"]);
    assert_eq!(blocked_by(&index, "b.example"), ["b.example: one"]);

    let limits = Limits {
        strings_per_list: 1,
        ..Limits::DEFAULT
    };
    let built = build_with(&lists, &[], limits);
    assert_eq!(
        (
            built.report.lists[0].exceptions,
            built.report.lists[0].over_limit
        ),
        (1, 1)
    );
    let limits = Limits {
        rules_per_list: 0,
        rules_total: 0,
        strings_per_list: 0,
    };
    let built = build_with(&lists, &[], limits);
    assert_eq!(
        (built.report.rules, built.report.lists[1].over_limit),
        (0, 5)
    );
}

#[test]
fn what_cannot_be_built_from() {
    let error = |lists: Vec<ListSpec>, protected: &[&str]| {
        Builder::new(KEY, lists, protected, Limits::DEFAULT)
            .map(|_| ())
            .unwrap_err()
            .to_string()
    };
    let many = |count: usize| {
        (0..count)
            .map(|number| blocklist(&format!("list{number}")))
            .collect()
    };
    assert!(Builder::new(KEY, many(64), &[], Limits::DEFAULT).is_ok());
    assert_eq!(
        error(many(65), &[]),
        "65 lists: an index tells at most 64 apart"
    );
    assert_eq!(
        error(vec![blocklist("ok"), blocklist("")], &[]),
        "list 1: a list's name is 1 to 255 bytes"
    );
    assert_eq!(
        error(vec![blocklist(&"x".repeat(256))], &[]),
        "list 0: a list's name is 1 to 255 bytes"
    );
    assert!(Builder::new(KEY, vec![blocklist(&"x".repeat(255))], &[], Limits::DEFAULT).is_ok());
    assert_eq!(
        error(vec![], &["lan", "Home.arpa"]),
        "\"Home.arpa\" is not a lower-case host name"
    );
    assert_eq!(error(vec![], &[""]), "\"\" is not a lower-case host name");

    let mut builder = Builder::new(KEY, many(2), &[], Limits::DEFAULT).unwrap();
    assert!(builder.read(1).is_ok());
    assert_eq!(
        builder.read(2).unwrap_err().to_string(),
        "no list numbered 2"
    );
    assert_eq!(
        builder.read(64).unwrap_err().to_string(),
        "no list numbered 64"
    );
    assert_eq!(
        builder.read(usize::MAX).unwrap_err().to_string(),
        "no list numbered 18446744073709551615"
    );
    assert_eq!(builder.report(0), Some(&ListReport::default()));
    assert_eq!(builder.report(2), None);
    for error in [BuildError::Palette, BuildError::TooLarge] {
        assert_ne!(error.to_string(), "");
    }
    let invalid = BuildError::Invalid(mfdns_index::IndexError::Checksum);
    assert!(invalid.to_string().ends_with("the checksum does not match"));
}

#[test]
fn a_palette_numbers_each_combination_once_and_has_a_last_number() {
    let mut palette = Palette::default();
    let masks = |bits: u64| mfdns_index::format::Masks {
        descendants: mfdns_index::ListSet::from_bits(bits),
        host: mfdns_index::ListSet::EMPTY,
    };
    assert_eq!(palette.number(masks(7)).unwrap(), 0);
    assert_eq!(palette.number(masks(9)).unwrap(), 1);
    assert_eq!(palette.number(masks(7)).unwrap(), 0);
    assert_eq!(palette.len(), 2);
    for bits in 10..65_544 {
        let _: u16 = palette.number(masks(bits)).unwrap();
    }
    assert_eq!(palette.len(), 65_536);
    assert_eq!(palette.number(masks(9)).unwrap(), 1);
    assert!(matches!(palette.number(masks(1)), Err(BuildError::Palette)));
}

/// A list of 100,000 names: several chunks, sorted apart and merged.
#[test]
fn a_list_of_many_chunks_and_what_it_cost() {
    let line = |number: u32| format!("||h{number}.d{}.example^\n", number % 1000);
    let once: String = (0..100_000).map(line).collect();
    // a third of them again, in another order: nothing new
    let again: String = (0..100_000).rev().step_by(3).map(line).collect();
    let text = once + &again;
    let built = build(&[(blocklist("big"), &text)]);
    let index = Index::validate(&built.file).unwrap();
    assert_eq!(built.report.lists[0].rules, 100_000);
    // each name, and the thousand names they are under
    assert_eq!(
        (built.report.rules, built.report.entries),
        (100_000, 101_000)
    );
    assert_eq!(index.header().bucket_bits, 13);
    // Verify every entry after merging, including its scope and the
    // label boundary. A correct count alone cannot rule out lost names.
    for number in 0..100_000 {
        let host = format!("h{number}.d{}.example", number % 1000);
        let expected = [format!("{host}: big")];
        assert_eq!(blocked_by(&index, &host), expected);
        assert_eq!(blocked_by(&index, &format!("x.{host}")), expected);
        assert!(blocked_by(&index, &format!("x{host}")).is_empty(), "{host}");
    }
    assert_eq!(blocked_by(&index, "h7.d8.example"), Vec::<String>::new());
    assert_eq!(blocked_by(&index, "d7.example"), Vec::<String>::new());

    // the budget: 5.5 B an entry and 4 B a bucket in the
    // file, and at the builder's peak 17 B a rule on top of a fixed part
    // the header, the table's last edge, a palette of two, "big" behind
    // its length, an empty table of exact strings, and the checksum
    let fixed = 64 + 4 + 2 * 16 + 4 + 4 + 8;
    assert_eq!(built.file.len(), 11 * 50_500 + 4 * (1 << 13) + fixed);
    assert!(
        built.report.peak_bytes <= 17 * 100_000 + (1 << 20),
        "{} bytes at the peak",
        built.report.peak_bytes
    );
    // Work space includes the live run, edge table, set numbers and
    // write buffer. The in-memory test sink is accounted separately.
    assert!(built.report.peak_bytes >= 9 * 101_000 + 4 * (1 << 13) + 65_536);
    assert_eq!(built.file.capacity(), built.file.len());
}

/// The same lists and key give the same file, byte for byte: this one's
/// checksum is written down, so that a change to the format or to what a
/// build puts in it does not go unnoticed.
#[test]
fn a_golden_index() {
    let ads =
        "||ads.example.com^\n||tracker.net^\n0.0.0.0 host.example.org\n@@||cdn.tracker.net^\n";
    let malware = "||tracker.net^\n||evil.example^$important\n";
    let built = build(&[(blocklist("ads"), ads), (blocklist("malware"), malware)]);
    let index = Index::validate(&built.file).unwrap();
    assert_eq!(built.file.len(), 284);
    assert_eq!(
        index.checksum(),
        GOLDEN_CHECKSUM,
        "{:#018x}",
        index.checksum()
    );
}

const GOLDEN_CHECKSUM: u64 = 0x6781_f86c_f628_c723;

/// One line of a generated list: a name and the syntax it is written in.
#[derive(Clone, Debug)]
enum Line {
    Subtree(String),
    Host(String),
    Exception(String),
    Important(String),
    Badfilter(String),
}

impl Line {
    fn text(&self) -> String {
        match self {
            Self::Subtree(name) => format!("||{name}^"),
            Self::Host(name) => format!("0.0.0.0 {name}"),
            Self::Exception(name) => format!("@@||{name}^"),
            Self::Important(name) => format!("||{name}^$important"),
            Self::Badfilter(name) => format!("||{name}^$badfilter"),
        }
    }
}

/// Names over a small alphabet, so that lists and lookups share suffixes.
fn any_name() -> impl Strategy<Value = String> {
    proptest::collection::vec("[abc]", 2..5).prop_map(|labels| labels.join("."))
}

fn any_line() -> impl Strategy<Value = Line> {
    prop_oneof![
        6 => any_name().prop_map(Line::Subtree),
        3 => any_name().prop_map(Line::Host),
        2 => any_name().prop_map(Line::Exception),
        2 => any_name().prop_map(Line::Important),
        1 => any_name().prop_map(Line::Badfilter),
    ]
}

fn any_lists() -> impl Strategy<Value = Vec<Vec<Line>>> {
    proptest::collection::vec(proptest::collection::vec(any_line(), 0..25), 1..4)
}

fn text_of(lines: &[Line]) -> String {
    lines.iter().map(|line| line.text() + "\n").collect()
}

fn build_lines(lists: &[Vec<Line>]) -> Built {
    let texts: Vec<String> = lists.iter().map(|lines| text_of(lines)).collect();
    let with_specs: Vec<(ListSpec, &str)> = texts
        .iter()
        .enumerate()
        .map(|(number, text)| (blocklist(&format!("list{number}")), text.as_str()))
        .collect();
    build(&with_specs)
}

/// What the lists say, worked out line by line: for each name and reach,
/// the lists that block it; and for each name and kind, the lists that
/// keep it as text.
#[derive(Debug, Default)]
struct ByHand {
    blocks: BTreeMap<(String, bool), u64>,
    rows: BTreeMap<(String, &'static str), u64>,
}

fn by_hand(lists: &[Vec<Line>]) -> ByHand {
    let mut model = ByHand::default();
    for (number, lines) in lists.iter().enumerate() {
        let bit = 1_u64 << number;
        let off: BTreeSet<&String> = lines
            .iter()
            .filter_map(|line| {
                if let Line::Badfilter(name) = line {
                    Some(name)
                } else {
                    None
                }
            })
            .collect();
        for line in lines {
            match line {
                Line::Subtree(name) if off.contains(name) => {}
                Line::Subtree(name) => {
                    *model.blocks.entry((name.clone(), true)).or_default() |= bit;
                }
                Line::Important(name) => {
                    *model.blocks.entry((name.clone(), true)).or_default() |= bit;
                    *model.rows.entry((name.clone(), "Important")).or_default() |= bit;
                }
                Line::Host(name) => {
                    *model.blocks.entry((name.clone(), false)).or_default() |= bit;
                }
                Line::Exception(name) => {
                    *model.rows.entry((name.clone(), "Exception")).or_default() |= bit;
                }
                Line::Badfilter(_) => {}
            }
        }
    }
    model
}

proptest! {
    /// The model check: on any lists and any name, the index that
    /// is built blocks exactly what the lines say, by exactly those lists.
    #[test]
    fn a_build_agrees_with_reading_the_lists_by_hand(
        lists in any_lists(),
        asked in proptest::collection::vec(any_name(), 1..12),
    ) {
        let built = build_lines(&lists);
        let index = Index::validate(&built.file).unwrap();
        let model = by_hand(&lists);
        for name in &asked {
            let whole = domain(name);
            let found: Vec<(String, u64)> =
                index.hits(whole).map(|hit| (hit.suffix.to_string(), hit.lists.bits())).collect();
            let mut expected = Vec::new();
            for suffix in whole.suffixes() {
                let text = suffix.to_string();
                let mut lists_here = model.blocks.get(&(text.clone(), true)).copied().unwrap_or(0);
                if suffix == whole {
                    lists_here |= model.blocks.get(&(text.clone(), false)).copied().unwrap_or(0);
                }
                if lists_here != 0 {
                    expected.push((text, lists_here));
                }
            }
            prop_assert_eq!(found, expected, "{}", name);
        }
        // every name kept as text, and nothing else
        let table = index.exact();
        let mut rows = BTreeMap::new();
        for record in (0..table.len()).filter_map(|at| table.get(at)) {
            prop_assert_eq!(record.scope, Scope::Subtree);
            let kind = match record.kind {
                Kind::Exception => "Exception",
                Kind::Important => "Important",
                other => panic!("{other:?} from lists that have none"),
            };
            let _: Option<u64> = rows.insert((record.domain.to_string(), kind), record.lists.bits());
        }
        prop_assert_eq!(rows, model.rows);
        // and the counts in the report are the model's
        let blocked: BTreeSet<&String> = model.blocks.keys().map(|(name, _)| name).collect();
        prop_assert_eq!(built.report.rules, u64::try_from(blocked.len()).unwrap());
    }

    /// Permutation and duplicate invariance: the order of a
    /// list's lines, and a line said twice, change nothing in the file.
    #[test]
    fn the_order_of_lines_and_repeats_change_nothing(
        (lists, shuffled) in any_lists().prop_flat_map(|lists| {
            let again: Vec<_> = lists
                .iter()
                .map(|lines| {
                    let mut twice = lines.clone();
                    twice.extend(lines.iter().take(5).cloned());
                    Just(twice).prop_shuffle()
                })
                .collect();
            (Just(lists), again)
        }),
    ) {
        let first = build_lines(&lists);
        let second = build_lines(&shuffled);
        prop_assert_eq!(&first.file, &second.file);
        prop_assert_eq!(first.report.rules, second.report.rules);
        for (one, other) in first.report.lists.iter().zip(&second.report.lists) {
            prop_assert_eq!((one.rules, one.exceptions), (other.rules, other.exceptions));
        }
    }

    /// However the bytes of a list are cut on their way in, the same
    /// index and the same report come out.
    #[test]
    fn where_the_bytes_are_cut_changes_nothing(
        lines in proptest::collection::vec(any_line(), 0..30),
        cuts in proptest::collection::vec(1_usize..40, 0..20),
    ) {
        let text = text_of(&lines);
        let whole = build(&[(blocklist("list0"), &text)]);
        let mut builder = Builder::new(KEY, vec![blocklist("list0")], &[], Limits::DEFAULT).unwrap();
        let mut reader = builder.read(0).unwrap();
        let mut rest = text.as_bytes();
        for cut in cuts {
            let (piece, after) = rest.split_at(cut.min(rest.len()));
            reader.feed(piece);
            rest = after;
        }
        reader.feed(rest);
        let _: ListReport = reader.finish();
        prop_assert_eq!(builder.finish().unwrap(), whole);
    }
}

#[test]
fn wildcard_and_host_rules_remain_independent_across_disables_and_merge_boundaries() {
    // A single hash may carry three different rule scopes. Disabling one
    // must not remove an overlapping rule that was read earlier or later.
    let start = "*.first.example\n||second.example^\nthird.example\n*.fourth.example\n||fifth.example^$important\n";
    let end =
        "first.example\n*.second.example\n*.third.example\n||fourth.example^\n||fifth.example^\n";
    let off = "*.first.example$badfilter\n||second.example^$badfilter\nthird.example$badfilter\n*.fourth.example$badfilter\n||fifth.example^$badfilter\n";
    let pad = "pad.example\n".repeat(crate::merge::CHUNK);
    for text in [
        format!("{start}{pad}{end}{off}"),
        format!("{off}{end}{pad}{start}"),
    ] {
        let built = build(&[(blocklist("rules"), &text)]);
        let index = Index::validate(&built.file).unwrap();
        for (label, parent, child) in [
            ("first", true, false),
            ("second", false, true),
            ("third", false, true),
            ("fourth", true, true),
            ("fifth", true, true),
        ] {
            for (prefix, expected) in [("", parent), ("x.", child), ("a.b.", child)] {
                let name = format!("{prefix}{label}.example");
                assert_eq!(
                    index.hits(domain(&name)).next().is_some(),
                    expected,
                    "{name}"
                );
            }
        }
    }
}

#[test]
fn an_important_rule_reaches_as_far_as_it_says() {
    let text = "||whole.example^$important\n|host.example^$important\n*.below.example^$important\n";
    let built = build(&[(blocklist("rules"), text)]);
    let index = Index::validate(&built.file).unwrap();
    for (label, itself, below) in [
        ("whole", true, true),
        ("host", true, false),
        ("below", false, true),
    ] {
        for (prefix, expected) in [("", itself), ("x.", below)] {
            let name = format!("{prefix}{label}.example");
            assert_eq!(!blocked_by(&index, &name).is_empty(), expected, "{name}");
        }
    }
}

#[test]
fn a_type_restriction_never_becomes_an_unconditional_hash_entry() {
    let rules = "||one.example^$dnstype=A\n||one.example^$dnstype=AAAA\n||one.example^$dnstype=A,badfilter\n||two.example^$dnstype=TXT,important\n";
    let built = build(&[(blocklist("a"), rules), (blocklist("b"), rules)]);
    let index = Index::validate(&built.file).unwrap();
    assert_eq!(built.report.rules, 2);
    assert!(
        built
            .report
            .lists
            .iter()
            .all(|r| r.rules == 2 && r.disabled == 1)
    );
    assert_eq!(index.header().entries, 2);
    assert_eq!(blocked_by(&index, "one.example"), Vec::<String>::new());
    assert_eq!(index.header().rules, 2);
    assert_eq!(index.exact().len(), 2);
    let one = index.exact().get(0).unwrap();
    assert_eq!(one.lists.bits(), 3);
    assert!(one.types.contains(28));
    assert!(!one.types.contains(1));
    let capped = build_with(
        &[(blocklist("a"), rules)],
        &[],
        Limits {
            strings_per_list: 0,
            ..Limits::DEFAULT
        },
    );
    assert_eq!(capped.report.lists[0].over_limit, 4);
    assert_eq!(capped.report.rules, 0);
    assert_eq!(capped.report.entries, 0);
}

#[test]
fn wildcards_and_subtrees_have_the_same_storage_cost() {
    let wildcard = build(&[(blocklist("one"), "*.example.com\n*.extra.example.com\n")]);
    let subtree = build(&[(blocklist("one"), "||example.com^\n||extra.example.com^\n")]);
    assert_eq!(wildcard.file.len(), subtree.file.len());
    assert_eq!(wildcard.report.peak_bytes, subtree.report.peak_bytes);
    assert!(Index::validate(&wildcard.file).unwrap().exact().is_empty());
}

#[test]
fn badfilter_lines_also_obey_the_string_budget() {
    let limits = Limits {
        strings_per_list: 2,
        ..Limits::DEFAULT
    };
    let built = build_with(
        &[(
            blocklist("one"),
            "||one.example^\n||two.example^\n||three.example^\n||one.example^$badfilter\n@@||two.example^$badfilter\n||three.example^$badfilter\n",
        )],
        &[],
        limits,
    );
    let report = &built.report.lists[0];
    assert_eq!(
        (report.disabled, report.over_limit, report.rules),
        (2, 1, 2)
    );
}

#[test]
fn a_limit_on_the_final_unterminated_line_cannot_publish_a_partial_blocklist() {
    let limits = Limits {
        strings_per_list: 1,
        rules_total: 1,
        ..Limits::DEFAULT
    };
    let mut builder = Builder::new(
        KEY,
        vec![blocklist("partial"), blocklist("ok")],
        &[],
        limits,
    )
    .unwrap();
    let mut reader = builder.read(0).unwrap();
    reader.feed(b"||example.org^\n@@||a.example.org^\n@@||b.example.org^");
    assert!(reader.finish_complete().is_none());
    let mut reader = builder.read(1).unwrap();
    reader.feed(b"||ads.example^");
    assert_eq!(reader.finish_complete().unwrap().rules, 1);
    let built = builder.finish().unwrap();
    let index = Index::validate(&built.file).unwrap();
    assert!(index.exact().is_empty());
    assert_eq!(blocked_by(&index, "b.example.org"), Vec::<String>::new());
    assert_eq!(blocked_by(&index, "ads.example"), ["ads.example: ok"]);
}

#[test]
fn streaming_and_counting_agree_with_memory_even_with_disables_and_typed_rows() {
    use std::io::Cursor;
    let make = || {
        let mut builder = Builder::new(
            KEY,
            vec![blocklist("first"), blocklist("second")],
            &["router.lan", "lan", "local.example"],
            Limits::DEFAULT,
        )
        .unwrap();
        for (i,text) in [
            "||Ads.Example^\n@@||special.ads.example^\n||q.example^$dnstype=TXT\n||dead.example^\n||dead.example^$badfilter\n||router.lan^\n",
            "||ads.example^\n@@||special.ads.example^\n||x.local.example^\n||typed.example^$important,dnstype=AAAA\n",
        ].iter().enumerate() {
            let mut reader = builder.read(i).unwrap();
            for piece in text.as_bytes().chunks(3) { reader.feed(piece); }
            assert_eq!(reader.finish_complete().unwrap().protected,1);
        }
        builder
    };
    let memory = make().finish().unwrap();
    let mut out = Cursor::new(Vec::new());
    let meta = make().finish_to(&mut out).unwrap();
    assert_eq!(out.into_inner(), memory.file);
    assert_eq!(
        (meta.bytes, meta.checksum),
        (memory.file.len(), memory.checksum)
    );
    assert_eq!(meta.report, memory.report);
    let trial = make().count_only().unwrap();
    assert_eq!(trial.lists, meta.report.lists);
    assert_eq!(
        (trial.entries, trial.rules),
        (meta.report.entries, meta.report.rules)
    );
    let mut occupied = Cursor::new(vec![1]);
    assert!(matches!(
        make().finish_to(&mut occupied),
        Err(BuildError::Output(_))
    ));
    assert_eq!(occupied.into_inner(), [1]);
}

#[test]
fn exact_markers_survive_hash_collisions_and_never_become_a_string_match() {
    use crate::merge::{HOST, Run, entry};
    let mut builder = Builder::new(KEY, vec![blocklist("one")], &[], Limits::DEFAULT).unwrap();
    let mut list = builder.read(0).unwrap();
    list.line(b"@@||except.example^");
    let _ = list.finish();
    let key = mfdns_index::siphash13(KEY, b"except.example");
    // Same 40 stored bits, different key. Both contributions must survive.
    builder.runs.push(Run::seal(
        ListId::new(0).unwrap(),
        vec![entry(key ^ 8, HOST)],
    ));
    let built = builder.finish().unwrap();
    let index = Index::validate(&built.file).unwrap();
    assert_eq!((built.report.entries, built.report.rules), (1, 1));
    let mut hits = index.hits(domain("except.example"));
    assert!(hits.next().is_some() && hits.saw_exact());
    assert_eq!(index.exact().matches(domain("other.example")).count(), 0);
}

#[test]
fn cached_ancestors_never_hide_a_later_rule_and_are_private_to_the_reader() {
    let mut builder = Builder::new(KEY, vec![blocklist("one")], &[], Limits::DEFAULT).unwrap();
    for _ in 0..2 {
        let mut reader = builder.read(0).unwrap();
        reader.line(b"||first.parent.example^");
        reader.line(b"||second.parent.example^");
        assert_eq!(reader.chunk.len(), 3);
        reader.line(b"||parent.example^");
        assert_eq!(reader.chunk.len(), 4);
        // Abandon both partial downloads.
    }
    let mut reader = builder.read(0).unwrap();
    reader.feed(b"||first.parent.example^\n||second.parent.example^\n||parent.example^\n");
    assert_eq!(reader.finish().rules, 3);
    let built = builder.finish().unwrap();
    let index = Index::validate(&built.file).unwrap();
    assert_eq!(
        blocked_by(&index, "other.parent.example"),
        ["parent.example: one"]
    );
}

#[test]
fn partition_offsets_can_widen_the_combined_palette() {
    // Neither half alone needs two bytes. Marked numbers must carry to
    // the high byte after adding the offset, even with interleaved keys.
    use core::fmt::Write;
    let mut sources = vec![String::new(); 9];
    for mask in 1_u16..=257 {
        for (bit, text) in sources.iter_mut().enumerate() {
            if mask & (1 << bit) != 0 {
                writeln!(text, "||n{mask}.example^").unwrap();
            }
        }
        if mask % 2 == 0 {
            writeln!(sources[0], "@@||n{mask}.example^").unwrap();
        }
    }
    let lists: Vec<_> = sources
        .iter()
        .enumerate()
        .map(|(i, text)| (blocklist(&format!("l{i}")), text.as_str()))
        .collect();
    let built = build(&lists);
    let index = Index::validate(&built.file).unwrap();
    assert_eq!(
        (index.header().palette, index.header().exact_split),
        (257, 129)
    );
    for mask in 1_u64..=257 {
        let name = format!("n{mask}.example");
        let mut hits = index.hits(domain(&name));
        assert_eq!(hits.next().unwrap().lists.bits(), mask);
        assert_eq!(hits.saw_exact(), mask % 2 == 0);
    }
}
