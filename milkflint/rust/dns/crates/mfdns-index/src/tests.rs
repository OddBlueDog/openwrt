//! The index as a whole: files assembled here the slow and obvious way,
//! then validated and looked into, and compared with going through the
//! rules by hand.

#![expect(
    clippy::arithmetic_side_effects,
    reason = "the tests add up offsets into files they assembled themselves"
)]

use std::borrow::ToOwned;
use std::collections::BTreeMap;
use std::string::{String, ToString};
use std::vec::Vec;

use proptest::prelude::*;

use crate::format::{Header, Masks, SetWidth, bucket_bits, checksum, place};
use crate::{
    Domain, DomainError, Exact, ExactError, Index, IndexError, Kind, ListId, ListSet, Record,
    Scope, SipKey, Walk, siphash13,
};

/// What goes into a test's index.
#[derive(Clone, Debug)]
struct Sample {
    walk: Walk,
    lists: Vec<&'static str>,
    /// Name, reach, and the number of the list the rule is in.
    rules: Vec<(String, Scope, u8)>,
    /// Name, kind, reach and list set of each exact-string record.
    exact: Vec<(String, Kind, Scope, u64)>,
    /// The bucket bits, when a test wants other than the format's choice.
    bucket_bits: Option<u8>,
}

const KEY: SipKey = SipKey::new(0x0123_4567_89AB_CDEF, 0x0F1E_2D3C_4B5A_6978);

fn rule(name: &str, scope: Scope, list: u8) -> (String, Scope, u8) {
    (name.to_owned(), scope, list)
}

fn domain(name: &str) -> Domain<'_> {
    Domain::new(name.as_bytes()).unwrap()
}

/// The number of labels at which a walk starts.
const fn first_depth(walk: Walk) -> usize {
    match walk {
        Walk::FromTwoLabels => 2,
        Walk::FromOneLabel => 1,
    }
}

/// The file's sections, each on its own, so that a test can damage one
/// and put the file back together.
#[derive(Clone, Debug)]
struct Parts {
    header: Header,
    buckets: Vec<u32>,
    rests: Vec<[u8; 5]>,
    sets: Vec<u16>,
    palette: Vec<Masks>,
    lists: Vec<u8>,
    exact: Vec<u8>,
}

impl Sample {
    fn exact_bytes(&self) -> Vec<u8> {
        let mut records: Vec<Record<'_>> = self
            .exact
            .iter()
            .map(|(name, kind, scope, set)| Record {
                types: crate::Types::ALL,
                domain: domain(name),
                kind: *kind,
                scope: *scope,
                lists: ListSet::from_bits(*set),
            })
            .collect();
        records.sort();
        let mut exact = std::vec![0_u8; Exact::encoded_len(&records)];
        assert_eq!(Exact::encode(&records, &mut exact), Ok(exact.len()));

        exact
    }
}

impl Parts {
    /// Every rule's entry and a marker for each of its ancestors, placed,
    /// sorted and numbered: the format's own description, step by step.
    fn of(sample: &Sample) -> Self {
        let mut entries: BTreeMap<u64, Masks> = BTreeMap::new();
        let mut deepest = 0;
        for (name, scope, list) in &sample.rules {
            let whole = domain(name);
            let depth = whole.suffixes().count();
            assert!(
                depth >= first_depth(sample.walk),
                "{name} is above where the walk starts"
            );
            deepest = deepest.max(depth);
            for suffix in whole.suffixes().skip(first_depth(sample.walk) - 1) {
                let masks = entries
                    .entry(siphash13(KEY, suffix.as_bytes()))
                    .or_default();
                if suffix == whole {
                    let list = ListSet::only(ListId::new(*list).unwrap());
                    if *scope != Scope::Host {
                        masks.descendants = masks.descendants.union(list);
                    }
                    if *scope != Scope::Descendants {
                        masks.host = masks.host.union(list);
                    }
                }
            }
        }
        for (name, ..) in &sample.exact {
            let whole = domain(name);
            deepest = deepest.max(whole.suffixes().count());
            for suffix in whole.suffixes().skip(first_depth(sample.walk) - 1) {
                let _: &mut Masks = entries
                    .entry(siphash13(KEY, suffix.as_bytes()))
                    .or_default();
            }
        }
        let bits = sample
            .bucket_bits
            .unwrap_or_else(|| bucket_bits(u32::try_from(entries.len()).unwrap()));
        let mut placed: BTreeMap<(u32, [u8; 5]), Masks> = BTreeMap::new();
        for (hash, masks) in entries {
            let slot = placed.entry(place(hash, bits)).or_default();
            slot.descendants = slot.descendants.union(masks.descendants);
            slot.host = slot.host.union(masks.host);
        }
        let mut buckets = std::vec![0_u32; (1 << bits) + 1];
        let mut palette: Vec<Masks> = Vec::new();
        let mut sets = Vec::new();
        for ((bucket, _), masks) in &placed {
            // each bucket's end: a count now, a running total below
            buckets[usize::try_from(*bucket).unwrap() + 1] += 1;
            let known = palette.iter().position(|member| member == masks);
            let number = known.unwrap_or_else(|| {
                palette.push(*masks);
                palette.len() - 1
            });
            sets.push(u16::try_from(number).unwrap());
        }
        for bucket in 1..buckets.len() {
            buckets[bucket] += buckets[bucket - 1];
        }

        let mut lists = Vec::new();
        for name in &sample.lists {
            lists.push(u8::try_from(name.len()).unwrap());
            lists.extend_from_slice(name.as_bytes());
        }
        let exact = sample.exact_bytes();

        let header = Header {
            walk: sample.walk,
            set_width: SetWidth::for_palette(u32::try_from(palette.len()).unwrap()).unwrap(),
            bucket_bits: bits,
            deepest: u8::try_from(deepest).unwrap(),
            lists: u8::try_from(sample.lists.len()).unwrap(),
            entries: u32::try_from(placed.len()).unwrap(),
            rules: u32::try_from(placed.values().filter(|m| **m != Masks::default()).count())
                .unwrap(),
            palette: u32::try_from(palette.len()).unwrap(),
            // A conservative reference implementation can mark every
            // palette member when exact rules are present.
            exact_split: if sample.exact.is_empty() {
                u32::try_from(palette.len()).unwrap()
            } else {
                0
            },
            lists_len: u32::try_from(lists.len()).unwrap(),
            exact_len: u32::try_from(exact.len()).unwrap(),
            key: KEY,
        };
        Self {
            header,
            buckets,
            rests: placed.keys().map(|(_, rest)| *rest).collect(),
            sets,
            palette,
            lists,
            exact,
        }
    }

    /// The file, with the checksum of whatever the parts now hold.
    fn file(&self) -> Vec<u8> {
        let mut file = self.header.encode().to_vec();
        for edge in &self.buckets {
            file.extend_from_slice(&edge.to_le_bytes());
        }
        file.extend(self.rests.iter().flatten());
        for (i, set) in self.sets.iter().enumerate() {
            match self.header.set_width {
                SetWidth::Half if i % 2 == 0 => file.push(u8::try_from(*set).unwrap()),
                SetWidth::Half => *file.last_mut().unwrap() |= u8::try_from(*set).unwrap() << 4,
                SetWidth::One => file.push(u8::try_from(*set).unwrap()),
                SetWidth::Two => file.extend_from_slice(&set.to_le_bytes()),
            }
        }
        for masks in &self.palette {
            file.extend_from_slice(&masks.encode());
        }
        file.extend_from_slice(&self.lists);
        file.extend_from_slice(&self.exact);
        let sum = checksum(self.header.key, &file);
        file.extend_from_slice(&sum);
        file
    }
}

fn assemble(sample: &Sample) -> Vec<u8> {
    Parts::of(sample).file()
}

/// The sample most tests start from: two lists, rules of both reaches at
/// several depths, and one exception.
fn sample() -> Sample {
    Sample {
        walk: Walk::FromTwoLabels,
        lists: std::vec!["first", "second"],
        rules: std::vec![
            rule("ads.example.com", Scope::Subtree, 0),
            rule("tracker.net", Scope::Subtree, 1),
            rule("tracker.net", Scope::Subtree, 0),
            rule("a.b.c.example.org", Scope::Host, 0),
            rule("example.com", Scope::Host, 1),
        ],
        exact: std::vec![(
            "cdn.tracker.net".to_owned(),
            Kind::Exception,
            Scope::Subtree,
            0b10
        )],
        bucket_bits: None,
    }
}

/// What a lookup of `name` gives: each hit as "suffix: lists", and the
/// number of probes the whole walk took.
fn looked_up(index: &Index<'_>, name: &str) -> (Vec<String>, u32) {
    let mut hits = index.hits(domain(name));
    let found = hits
        .by_ref()
        .map(|hit| {
            let lists: Vec<String> = hit
                .lists
                .iter()
                .map(|list| list.get().to_string())
                .collect();
            std::format!("{}: {}", hit.suffix, lists.join(" "))
        })
        .collect();
    (found, hits.probes())
}

#[test]
fn a_small_index_from_end_to_end() {
    let file = assemble(&sample());
    let index = Index::validate(&file).unwrap();
    let none = Vec::<String>::new;

    // a name no list mentions: one probe, however deep it is
    assert_eq!(looked_up(&index, "unlisted.org"), (none(), 1));
    assert_eq!(looked_up(&index, "a.b.c.d.e.f.unlisted.org"), (none(), 1));
    // a single label has no two-label suffix to start from
    assert_eq!(looked_up(&index, "com"), (none(), 0));

    // a subtree rule blocks its name and everything under it
    assert_eq!(
        looked_up(&index, "ads.example.com"),
        (std::vec!["ads.example.com: 0".into()], 2)
    );
    assert_eq!(
        looked_up(&index, "x.y.ads.example.com"),
        (std::vec!["ads.example.com: 0".into()], 3)
    );
    assert_eq!(
        looked_up(&index, "tracker.net"),
        (std::vec!["tracker.net: 0 1".into()], 1)
    );
    assert_eq!(
        looked_up(&index, "cdn.tracker.net"),
        (std::vec!["tracker.net: 0 1".into()], 2)
    );

    // a host rule blocks its name and nothing under it
    assert_eq!(
        looked_up(&index, "example.com"),
        (std::vec!["example.com: 1".into()], 1)
    );
    assert_eq!(looked_up(&index, "www.example.com"), (none(), 2));
    assert_eq!(
        looked_up(&index, "a.b.c.example.org"),
        (std::vec!["a.b.c.example.org: 0".into()], 4)
    );
    // the walk goes no deeper than the deepest rule: five labels here
    assert_eq!(looked_up(&index, "x.a.b.c.example.org"), (none(), 4));
    assert_eq!(looked_up(&index, "z.y.x.a.b.c.example.org"), (none(), 4));
    // an ancestor of a rule is an entry, and blocks nothing itself
    assert_eq!(looked_up(&index, "example.org"), (none(), 1));
    assert_eq!(looked_up(&index, "b.c.example.org"), (none(), 3));
    assert_eq!(looked_up(&index, "other.c.example.org"), (none(), 3));
}

#[test]
fn what_an_index_says_of_itself() {
    let file = assemble(&sample());
    let index = Index::validate(&file).unwrap();
    // example.com, ads.example.com, tracker.net, and example.org with the
    // three names under it down to the rule, plus cdn.tracker.net
    assert_eq!(index.header().entries, 8);
    assert_eq!(index.header().deepest, 5);
    assert_eq!(index.header().lists, 2);
    assert_eq!(index.header().walk, Walk::FromTwoLabels);
    assert_eq!(index.header().bucket_bits, 0);
    assert_eq!(index.list_name(ListId::new(0).unwrap()), Some("first"));
    assert_eq!(index.list_name(ListId::new(1).unwrap()), Some("second"));
    assert_eq!(index.list_name(ListId::new(2).unwrap()), None);
    assert_eq!(index.list_name(ListId::new(63).unwrap()), None);
    let trailer: [u8; 8] = file[file.len() - 8..].try_into().unwrap();
    assert_eq!(index.checksum(), u64::from_le_bytes(trailer));
    assert_eq!(index.checksum(), siphash13(KEY, &file[..file.len() - 8]));

    let exceptions: Vec<Record<'_>> = index.exact().matches(domain("a.cdn.tracker.net")).collect();
    assert_eq!(exceptions.len(), 1);
    assert_eq!(exceptions[0].domain, domain("cdn.tracker.net"));
    assert_eq!(
        (exceptions[0].kind, exceptions[0].lists.bits()),
        (Kind::Exception, 0b10)
    );
}

#[test]
fn an_index_of_no_rules() {
    let empty = Sample {
        rules: Vec::new(),
        exact: Vec::new(),
        lists: Vec::new(),
        ..sample()
    };
    let file = assemble(&empty);
    // a header, one bucket's two edges, an empty table's count, a checksum
    assert_eq!(file.len(), 64 + 8 + 4 + 8);
    let index = Index::validate(&file).unwrap();
    assert_eq!(index.header().entries, 0);
    assert_eq!(looked_up(&index, "example.com"), (Vec::new(), 0));
    assert_eq!(index.list_name(ListId::new(0).unwrap()), None);
    assert!(index.exact().is_empty());
}

#[test]
fn whole_top_level_names_start_the_walk_one_label_higher() {
    let with_tld = Sample {
        walk: Walk::FromOneLabel,
        rules: std::vec![
            rule("zip", Scope::Subtree, 0),
            rule("ads.example.com", Scope::Subtree, 1),
            rule("mov", Scope::Host, 1),
        ],
        ..sample()
    };
    let file = assemble(&with_tld);
    let index = Index::validate(&file).unwrap();
    assert_eq!(index.header().walk, Walk::FromOneLabel);
    assert_eq!(looked_up(&index, "zip"), (std::vec!["zip: 0".into()], 1));
    assert_eq!(
        looked_up(&index, "anything.at.all.zip"),
        (std::vec!["zip: 0".into()], 2)
    );
    assert_eq!(looked_up(&index, "mov"), (std::vec!["mov: 1".into()], 1));
    assert_eq!(looked_up(&index, "a.mov"), (Vec::new(), 2));
    // every lookup pays for the top-level probe: two for an unlisted name
    // under a top-level name that has rules, one under one that has none
    assert_eq!(looked_up(&index, "unlisted.com"), (Vec::new(), 2));
    assert_eq!(looked_up(&index, "unlisted.org"), (Vec::new(), 1));
    assert_eq!(
        looked_up(&index, "ads.example.com"),
        (std::vec!["ads.example.com: 1".into()], 3)
    );
}

#[test]
#[cfg_attr(
    miri,
    ignore = "thousands of validations: minutes under an interpreter"
)]
fn a_palette_of_over_256_members_takes_two_octets_an_entry() {
    // 300 names, each blocked by its own combination of nine lists
    let lists = std::vec!["a", "b", "c", "d", "e", "f", "g", "h", "i"];
    let mut rules = Vec::new();
    for number in 1_u16..=300 {
        for list in 0..9_u8 {
            if number & (1 << list) != 0 {
                rules.push(rule(
                    &std::format!("n{number}.example"),
                    Scope::Subtree,
                    list,
                ));
            }
        }
    }
    let wide = Sample {
        lists,
        rules,
        exact: Vec::new(),
        ..sample()
    };
    let parts = Parts::of(&wide);
    assert_eq!(parts.header.set_width, SetWidth::Two);
    assert_eq!(parts.header.palette, 300);
    let file = parts.file();
    let index = Index::validate(&file).unwrap();
    for number in [1_u16, 2, 255, 256, 257, 300] {
        let hits: Vec<u64> = index
            .hits(domain(&std::format!("n{number}.example")))
            .map(|hit| hit.lists.bits())
            .collect();
        assert_eq!(hits, [u64::from(number)], "{number}");
    }
    // the first 256 of them are the most that one octet can number
    let fewer = wide
        .rules
        .iter()
        .take_while(|(name, ..)| name != "n257.example")
        .cloned()
        .collect();
    let narrow = Parts::of(&Sample {
        rules: fewer,
        ..wide
    });
    assert_eq!(
        (narrow.header.set_width, narrow.header.palette),
        (SetWidth::One, 256)
    );
    let narrow_file = narrow.file();
    let narrow_index = Index::validate(&narrow_file).unwrap();
    let last: Vec<u64> = narrow_index
        .hits(domain("n256.example"))
        .map(|hit| hit.lists.bits())
        .collect();
    assert_eq!(last, [256]);
}

/// The "every-bit-flip" test: no single flipped bit anywhere in
/// the file gets past validation.
#[test]
#[cfg_attr(
    miri,
    ignore = "thousands of validations: minutes under an interpreter"
)]
fn every_flipped_bit_is_noticed() {
    let file = assemble(&sample());
    assert!(Index::validate(&file).is_ok());
    for at in 0..file.len() {
        for bit in 0..8 {
            let mut damaged = file.clone();
            damaged[at] ^= 1 << bit;
            assert!(Index::validate(&damaged).is_err(), "octet {at}, bit {bit}");
        }
    }
}

#[test]
#[cfg_attr(
    miri,
    ignore = "thousands of validations: minutes under an interpreter"
)]
fn a_file_of_the_wrong_length_is_refused() {
    let file = assemble(&sample());
    for len in 0..file.len() {
        let expected = if len < 64 {
            IndexError::Short
        } else {
            IndexError::Length
        };
        assert_eq!(
            Index::validate(&file[..len]).map(|_| ()),
            Err(expected),
            "{len}"
        );
    }
    let longer = [file, std::vec![0]].concat();
    assert_eq!(
        Index::validate(&longer).map(|_| ()),
        Err(IndexError::Length)
    );
}

/// What validation says of the sample after `damage` and a new checksum:
/// the checks that stand between a wrong builder and a lookup.
fn refused(sample: &Sample, damage: impl FnOnce(&mut Parts)) -> Result<(), IndexError> {
    let mut parts = Parts::of(sample);
    damage(&mut parts);
    Index::validate(&parts.file()).map(|_| ())
}

/// The sample in four buckets, its stored bits replaced by 1 to 7: they
/// ascend throughout, so any way of cutting them into buckets is in order
/// and a test can move the edges and the entries one at a time.
fn in_four_buckets() -> Parts {
    let mut parts = Parts::of(&Sample {
        bucket_bits: Some(2),
        exact: Vec::new(),
        ..sample()
    });
    parts.rests = (1_u8..=7).map(|number| [0, 0, 0, 0, number]).collect();
    parts.buckets = std::vec![0, 2, 4, 6, 7];
    parts
}

fn validated(parts: &Parts) -> Result<(), IndexError> {
    Index::validate(&parts.file()).map(|_| ())
}

#[test]
fn a_bucket_table_that_does_not_cover_the_entries_is_refused() {
    let with = |buckets: [u32; 5]| {
        validated(&Parts {
            buckets: buckets.to_vec(),
            ..in_four_buckets()
        })
    };
    assert_eq!(with([0, 2, 4, 6, 7]), Ok(()));
    assert_eq!(with([0, 0, 7, 7, 7]), Ok(()));
    assert_eq!(with([1, 2, 4, 6, 7]), Err(IndexError::Buckets));
    assert_eq!(with([0, 4, 2, 6, 7]), Err(IndexError::Buckets));
    assert_eq!(with([0, 2, 4, 7, 6]), Err(IndexError::Buckets));
    assert_eq!(with([0, 2, 4, 6, 6]), Err(IndexError::Buckets));
    assert_eq!(with([0, 2, 4, 6, 8]), Err(IndexError::Buckets));
    assert_eq!(with([0, 2, 4, u32::MAX, 7]), Err(IndexError::Buckets));
    assert_eq!(with([0, 2, 9, 9, 7]), Err(IndexError::Buckets));
}

#[test]
fn a_bucket_out_of_order_is_refused() {
    let with = |change: fn(&mut Vec<[u8; 5]>)| {
        let mut parts = in_four_buckets();
        change(&mut parts.rests);
        validated(&parts)
    };
    // within the first bucket: swapped, and the same key twice
    assert_eq!(with(|rests| rests.swap(0, 1)), Err(IndexError::Order));
    assert_eq!(with(|rests| rests[1] = rests[0]), Err(IndexError::Order));
    // within the third, in its first octet
    assert_eq!(
        with(|rests| rests[4] = [9, 0, 0, 0, 0]),
        Err(IndexError::Order)
    );
    // across an edge there is no order to keep: each bucket has its own
    assert_eq!(with(|rests| rests.swap(1, 2)), Ok(()));
    assert_eq!(with(|rests| rests[2] = rests[1]), Ok(()));
}

#[test]
fn a_well_sealed_file_with_a_wrong_inside_is_refused() {
    let one_bucket = Sample {
        bucket_bits: Some(0),
        ..sample()
    };
    assert_eq!(refused(&one_bucket, |_| {}), Ok(()));

    // A display count cannot exceed all the possible names combined.
    assert_eq!(
        refused(&one_bucket, |parts| parts.header.rules = u32::MAX),
        Err(IndexError::Header)
    );
    // the header and the sections disagree about how much there is
    assert_eq!(
        refused(&one_bucket, |parts| parts.header.entries += 1),
        Err(IndexError::Length)
    );
    assert_eq!(
        refused(&one_bucket, |parts| parts.header.palette += 1),
        Err(IndexError::Length)
    );
    assert_eq!(
        refused(&one_bucket, |parts| parts.header.bucket_bits = 1),
        Err(IndexError::Length)
    );
    assert_eq!(
        refused(&one_bucket, |parts| parts.header.lists_len -= 1),
        Err(IndexError::Length)
    );

    // an entry outside the palette, and a palette member outside the lists
    let palette = Parts::of(&one_bucket).palette.len();
    assert_eq!(
        refused(&one_bucket, |parts| parts.sets[6] =
            u16::try_from(palette).unwrap()),
        Err(IndexError::Sets)
    );
    assert_eq!(
        refused(&one_bucket, |parts| parts.sets[0] = 255),
        Err(IndexError::Sets)
    );
    assert_eq!(
        refused(&one_bucket, |parts| parts.palette[0].descendants =
            ListSet::from_bits(0b100)),
        Err(IndexError::Palette)
    );
    assert_eq!(
        refused(&one_bucket, |parts| parts.palette[1].host =
            ListSet::from_bits(1 << 63)),
        Err(IndexError::Palette)
    );
    // a list fewer in the header leaves a set and a name too many
    assert_eq!(
        refused(&one_bucket, |parts| parts.header.lists = 1),
        Err(IndexError::Exact(ExactError::Lists))
    );

    // the lists' names: "\x05first\x06second"
    assert_eq!(
        refused(&one_bucket, |parts| parts.lists[0] = 0),
        Err(IndexError::Lists)
    );
    assert_eq!(
        refused(&one_bucket, |parts| parts.lists[0] = 4),
        Err(IndexError::Lists)
    );
    assert_eq!(
        refused(&one_bucket, |parts| parts.lists[0] = 6),
        Err(IndexError::Lists)
    );
    assert_eq!(
        refused(&one_bucket, |parts| parts.lists[6] = 200),
        Err(IndexError::Lists)
    );
    assert_eq!(
        refused(&one_bucket, |parts| parts.lists[1] = 0xFF),
        Err(IndexError::Lists)
    );
    assert_eq!(
        refused(&one_bucket, |parts| {
            parts.lists.push(0);
            parts.header.lists_len += 1;
        }),
        Err(IndexError::Lists)
    );

    // the exact-string table: a capital letter in its one name
    assert_eq!(
        refused(&one_bucket, |parts| parts.exact[4 + 4 + 9] = b'C'),
        Err(IndexError::Exact(ExactError::Name(DomainError::UpperCase)))
    );
}

#[test]
#[cfg_attr(
    miri,
    ignore = "thousands of validations: minutes under an interpreter"
)]
fn a_two_octet_entry_outside_the_palette_is_refused() {
    let lists = std::vec!["a", "b", "c", "d", "e", "f", "g", "h", "i"];
    let mut rules = Vec::new();
    for number in 1_u16..=300 {
        for list in (0..9_u8).filter(|list| number & (1 << list) != 0) {
            rules.push(rule(
                &std::format!("n{number}.example"),
                Scope::Subtree,
                list,
            ));
        }
    }
    let wide = Sample {
        lists,
        rules,
        exact: Vec::new(),
        ..sample()
    };
    assert_eq!(refused(&wide, |parts| parts.sets[7] = 299), Ok(()));
    assert_eq!(
        refused(&wide, |parts| parts.sets[7] = 300),
        Err(IndexError::Sets)
    );
    assert_eq!(
        refused(&wide, |parts| parts.sets[7] = 0xFF00),
        Err(IndexError::Sets)
    );
}

#[test]
fn errors_say_what_is_wrong() {
    use core::error::Error;
    let all = [
        IndexError::Short,
        IndexError::Magic,
        IndexError::Version(9),
        IndexError::Header,
        IndexError::Length,
        IndexError::Checksum,
        IndexError::Buckets,
        IndexError::Order,
        IndexError::Sets,
        IndexError::Palette,
        IndexError::Lists,
        IndexError::Exact(ExactError::Order),
    ];
    let said: std::collections::BTreeSet<String> = all.iter().map(ToString::to_string).collect();
    assert_eq!(said.len(), all.len(), "each its own sentence");
    assert!(said.contains("index format 9, not 3"));
    for error in all {
        assert_eq!(
            error.source().is_some(),
            matches!(error, IndexError::Exact(_)),
            "{error}"
        );
    }
    let inner = IndexError::Exact(ExactError::Order);
    assert!(inner.to_string().ends_with(&ExactError::Order.to_string()));
}

/// Names over a small alphabet, so that generated rules and the names
/// looked up share suffixes often.
fn any_name(labels: core::ops::Range<usize>) -> impl Strategy<Value = String> {
    proptest::collection::vec("[abc]", labels).prop_map(|labels| labels.join("."))
}

fn any_rules(walk: Walk) -> impl Strategy<Value = Vec<(String, Scope, u8)>> {
    let scope = prop_oneof![
        Just(Scope::Subtree),
        Just(Scope::Host),
        Just(Scope::Descendants)
    ];
    proptest::collection::vec((any_name(first_depth(walk)..6), scope, 0_u8..3), 0..40)
}

/// The rules that block `name`, by going through all of them: for each
/// suffix that some rule covers `name` from, the lists that have one, and
/// which lists cover the suffix itself and what is under it.
fn by_hand(rules: &[(String, Scope, u8)], name: Domain<'_>) -> Vec<(String, u64, u64)> {
    let mut hits = Vec::new();
    for suffix in name.suffixes() {
        let mut lists = 0_u64;
        let (mut itself, mut under) = (0_u64, 0_u64);
        for (rule_name, scope, list) in rules {
            let reaches = match scope {
                Scope::Host => suffix == name,
                Scope::Descendants => suffix != name,
                Scope::Subtree => true,
            };
            if rule_name.as_bytes() != suffix.as_bytes() {
                continue;
            }
            if reaches {
                lists |= 1 << list;
            }
            if *scope != Scope::Descendants {
                itself |= 1 << list;
            }
            if *scope != Scope::Host {
                under |= 1 << list;
            }
        }
        if lists != 0 {
            hits.push((suffix.to_string(), lists, itself & under));
        }
    }
    hits
}

proptest! {
    /// Model equivalence: on any rules and any name, the index
    /// finds exactly the rules that going through them by hand finds. It
    /// never misses one.
    #[test]
    fn the_index_agrees_with_going_through_the_rules_by_hand(
        (walk, rules) in prop_oneof![Just(Walk::FromTwoLabels), Just(Walk::FromOneLabel)]
            .prop_flat_map(|walk| (Just(walk), any_rules(walk))),
        bits in proptest::option::of(0_u8..5),
        asked in proptest::collection::vec(any_name(1..7), 1..20),
    ) {
        let sample = Sample {
            walk,
            lists: std::vec!["zero", "one", "two"],
            rules,
            exact: Vec::new(),
            bucket_bits: bits,
        };
        let file = assemble(&sample);
        let index = Index::validate(&file).unwrap();
        let deepest = u32::from(index.header().deepest);
        for name in &asked {
            let name = domain(name);
            let mut hits = index.hits(name);
            let found: Vec<(String, u64, u64)> = hits
                .by_ref()
                .map(|hit| (hit.suffix.to_string(), hit.lists.bits(), hit.subtree.bits()))
                .collect();
            prop_assert_eq!(&found, &by_hand(&sample.rules, name), "{}", name);
            // the budget: never more probes than the deepest rule has labels
            prop_assert!(hits.probes() <= deepest, "{} probes for {}", hits.probes(), name);
            prop_assert!(hits.next().is_none());
        }
    }

    /// The budget: one probe for a name no list mentions.
    #[test]
    fn a_name_under_no_rule_costs_one_probe(
        rules in any_rules(Walk::FromTwoLabels),
        front in any_name(0..5),
    ) {
        let sample = Sample {
            lists: std::vec!["zero", "one", "two"],
            rules,
            exact: Vec::new(),
            ..sample()
        };
        let file = assemble(&sample);
        let index = Index::validate(&file).unwrap();
        // "x" is outside the rules' alphabet: nothing is at or under x.x
        let name = if front.is_empty() { "x.x".to_owned() } else { std::format!("{front}.x.x") };
        let mut hits = index.hits(domain(&name));
        prop_assert_eq!(hits.next(), None);
        prop_assert_eq!(hits.probes(), u32::from(index.header().deepest >= 2));
    }

    /// Whatever the bytes, validation returns; and what it accepts can be
    /// looked into without a panic.
    #[test]
    fn any_bytes_are_an_index_or_an_error(
        damage in proptest::collection::vec((any::<proptest::sample::Index>(), any::<u8>()), 0..4),
        asked in any_name(1..6),
    ) {
        let mut file = assemble(&sample());
        for (at, value) in &damage {
            let at = at.index(file.len() - 8);
            file[at] = *value;
        }
        // seal it again, so that the damage reaches the checks behind the checksum
        let sealed = file.len() - 8;
        let key = Header::decode(&file).map_or(KEY, |header| header.key);
        let sum = checksum(key, &file[..sealed]);
        file[sealed..].copy_from_slice(&sum);
        if let Ok(index) = Index::validate(&file) {
            let hits = index.hits(domain(&asked)).count();
            prop_assert!(hits <= 6);
            prop_assert!(index.exact().matches(domain(&asked)).count() <= index.exact().len());
            for list in 0..64 {
                let named = index.list_name(ListId::new(list).unwrap()).is_some();
                prop_assert_eq!(named, list < index.header().lists);
            }
        }
    }
}

#[test]
fn a_bad_checksum_precedes_structure_and_unreachable_exceptions_are_refused() {
    let mut parts = Parts::of(&sample());
    parts.header.exact_split = parts.header.palette;
    assert_eq!(validated(&parts), Err(IndexError::Sets));
    parts.header.exact_split = 0;
    parts.header.deepest = 2;
    assert_eq!(validated(&parts), Err(IndexError::Sets));
    parts.header.deepest = 5;
    let mut damaged = parts.file();
    let layout = parts.header.layout().unwrap();
    damaged[layout.buckets.start] = 1;
    assert_eq!(Index::validate(&damaged).unwrap_err(), IndexError::Checksum);
    let owner = crate::Validated::new(parts.file()).unwrap();
    let view = owner.view().unwrap();
    assert_eq!(view.checksum(), owner.checksum());
    let mut hit = view.hits(domain("cdn.tracker.net"));
    assert!(!hit.saw_exact());
    // Checking for exceptions before any ordinary hit must also walk
    // the remaining suffixes.
    assert!(hit.clone().may_have_exact());
    assert!(hit.next().is_some() && hit.saw_exact());
    assert!(hit.may_have_exact());
    assert!(!view.hits(domain("unrelated.example")).may_have_exact());
    assert_eq!(view.exact().matches(domain("cdn.tracker.net")).count(), 1);
}

proptest! {
    #[test]
    #[cfg_attr(miri, ignore = "full 65536-member palettes under an interpreter")]
    fn palette_limits_and_odd_padding(
        size in prop::sample::select(std::vec![0_u32,1,16,17,256,257,65_536]),
        n in 1_usize..40,
    ) {
        let mut parts = Parts::of(&Sample {rules:Vec::new(),exact:Vec::new(),..sample()});
        let width = SetWidth::for_palette(size).unwrap();
        parts.header.palette = size;
        parts.header.exact_split = size;
        parts.header.set_width = width;
        parts.palette.resize(usize::try_from(size).unwrap(),Masks::default());
        if size == 0 {
            prop_assert_eq!(validated(&parts),Ok(()));
        }
        let n32 = u32::try_from(n).unwrap();
        parts.header.entries = n32;
        parts.buckets = std::vec![0,n32];
        parts.rests = (0..n).map(|i| [0,0,0,0,u8::try_from(i).unwrap()]).collect();
        parts.sets = std::vec![u16::try_from(size.saturating_sub(1)).unwrap();n];
        if size == 0 {
            prop_assert_eq!(validated(&parts),Err(IndexError::Sets));
        } else {
            prop_assert_eq!(validated(&parts),Ok(()));
        }
        if width == SetWidth::Half && n % 2 == 1 {
            let layout = parts.header.layout().unwrap();
            let mut file = parts.file();
            file[layout.sets.end-1] |= 0x10;
            let sum = checksum(KEY,&file[..layout.checksum.start]);
            file[layout.checksum].copy_from_slice(&sum);
            prop_assert_eq!(Index::validate(&file).unwrap_err(),IndexError::Sets);
        }
    }
}
