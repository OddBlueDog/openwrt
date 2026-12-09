//! The user's own rules.
//!
//! They are not in the index. The front compiles them itself, from a
//! file root writes, into an exact-string table of their own: so the
//! builder, which reads untrusted lists, has no way to make a name the
//! user allows, and no hash stands between the user and what they wrote.
//!
//! The file is read as a list is, a rule a line, in any of the syntaxes
//! lists use: `||ads.example^` blocks a name and everything under it,
//! `@@||shop.example^` allows them, a bare name is that host alone, and
//! `$badfilter` switches a rule of the file off. Rules on a whole
//! top-level name are refused, as for a list that is not marked as one of
//! them: one stray `com` would otherwise take the whole Internet with it.
//! `$important` changes nothing here, since the user's allow beats the
//! user's block whatever either says.

use mfdns_index::{ExactError, Kind, ListSet};
use mfdns_rules::{Action, Dialect, Item, Scope, TopLevel, parse_line};

use crate::{ListReport, Row, write_exact};

/// The most rules of the user's own the front takes.
pub const OWN_RULES_MAX: usize = 10_000;

/// How the user's own rules are read where a line does not say.
const DIALECT: Dialect = Dialect {
    plain: Scope::Host,
    top_level: TopLevel::Refuse,
};

/// The user's own rules, compiled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnRules {
    /// An exact-string table of [`Kind::Allow`] and [`Kind::Block`]
    /// records naming no list: what `mfdns_policy::Policy::own` reads,
    /// once it has passed `Exact::validate(&table, 0)`.
    pub table: Vec<u8>,
    /// What reading them came to: lines, rules taken (each name, kind and
    /// reach once), lines not understood by reason, rules over
    /// [`OWN_RULES_MAX`], and `$badfilter` lines.
    pub report: ListReport,
}

/// The rule's kind in the table.
const fn kind(action: Action) -> Kind {
    match action {
        Action::Block => Kind::Block,
        Action::Allow => Kind::Allow,
    }
}

/// Compiles the text of the user's rules file.
///
/// # Errors
///
/// [`ExactError`] if the table cannot be written, which the cap on the
/// rules rules out: a fault here, not in the text.
pub fn own_rules(text: &[u8]) -> Result<OwnRules, ExactError> {
    let mut report = ListReport::default();
    let mut rows = Vec::new();
    let mut off = Vec::new();
    for piece in text.split_inclusive(|octet| *octet == b'\n') {
        let line = piece.strip_suffix(b"\n").unwrap_or(piece);
        report.lines = report.lines.saturating_add(1);
        for item in parse_line(line, DIALECT) {
            match item {
                Item::Rule(rule) if rows.len() < OWN_RULES_MAX => {
                    rows.push(Row::of(&rule, kind(rule.action)));
                }
                Item::Rule(_) => report.over_limit = report.over_limit.saturating_add(1),
                Item::Disable(rule) => {
                    report.disabled = report.disabled.saturating_add(1);
                    off.push(Row::of(&rule, kind(rule.action)));
                }
                Item::Skipped(skip) => {
                    if let Some(count) = report.skipped.get_mut(skip.index()) {
                        *count = count.saturating_add(1);
                    }
                }
            }
        }
    }
    off.sort();
    rows.retain(|row| off.binary_search(row).is_err());
    rows.sort();
    rows.dedup();
    report.rules = u64::try_from(rows.len()).unwrap_or(u64::MAX);
    let mut table = Vec::new();
    write_exact(rows.iter().map(|row| (row, ListSet::EMPTY)), &mut table)?;
    Ok(OwnRules { table, report })
}

#[cfg(test)]
mod tests {
    use core::fmt::Write;
    use std::collections::BTreeSet;

    use mfdns_index::{Exact, Scope as Reach};
    use proptest::prelude::*;

    use super::*;
    use crate::Skip;

    /// The table's records as "name kind reach" lines, after checking it
    /// is the table the front will accept.
    fn records(rules: &OwnRules) -> Vec<String> {
        let table = Exact::validate(&rules.table, 0).unwrap();
        (0..table.len())
            .map(|at| {
                let record = table.get(at).unwrap();
                assert!(record.lists.is_empty(), "{record:?}");
                format!("{} {:?} {:?}", record.domain, record.kind, record.scope)
            })
            .collect()
    }

    fn compiled(text: &str) -> (Vec<String>, ListReport) {
        let rules = own_rules(text.as_bytes()).unwrap();
        (records(&rules), rules.report)
    }

    fn skipped(report: &ListReport, skip: Skip) -> u64 {
        report.skipped[skip.index()]
    }

    #[test]
    fn every_way_of_writing_a_rule() {
        let text = "! my rules\n\
                    # a comment\n\
                    \n\
                    ||ads.example^\n\
                    @@||shop.example^\n\
                    host.example\n\
                    @@exact.example\n\
                    *.wild.example\n\
                    0.0.0.0 one.example two.example\n\
                    address=/dnsmasq.example/#\n\
                    ||Upper.EXAMPLE^\n\
                    ||weighty.example^$important\n\
                    ||crlf.example^\r\n\
                    ||last.example^";
        let (records, report) = compiled(text);
        assert_eq!(
            records,
            [
                "ads.example Block Subtree",
                "crlf.example Block Subtree",
                "dnsmasq.example Block Subtree",
                "exact.example Allow Host",
                "host.example Block Host",
                "last.example Block Subtree",
                "one.example Block Host",
                "shop.example Allow Subtree",
                "two.example Block Host",
                "upper.example Block Subtree",
                "weighty.example Block Subtree",
                "wild.example Block Subtree",
            ]
        );
        assert_eq!((report.lines, report.rules), (14, 12));
        assert_eq!(report.not_taken(), 0);
        assert_eq!((report.over_limit, report.disabled), (0, 0));
    }

    #[test]
    fn what_is_not_a_rule_is_counted_and_left_out() {
        let text = "||com^\n\
                    ||ads*.example^\n\
                    /ads[0-9]+/\n\
                    example.com##.banner\n\
                    ||third.example^$third-party\n\
                    192.0.2.1 rewrite.example\n\
                    ||a..b^\n\
                    ||café.example^\n\
                    ||good.example^\n";
        let (records, report) = compiled(text);
        assert_eq!(records, ["good.example Block Subtree"]);
        assert_eq!((report.lines, report.rules), (9, 1));
        for skip in [
            Skip::TopLevel,
            Skip::InnerWildcard,
            Skip::Regex,
            Skip::Cosmetic,
            Skip::Option,
            Skip::Rewrite,
            Skip::InvalidName,
            Skip::NonAscii,
        ] {
            assert_eq!(skipped(&report, skip), 1, "{skip:?}");
        }
        assert_eq!(report.not_taken(), 8);
    }

    #[test]
    fn badfilter_switches_off_the_rule_it_names_and_no_other() {
        let text = "||gone.example^\n\
                    ||gone.example^$badfilter\n\
                    @@||allowed.example^\n\
                    @@||allowed.example^$badfilter\n\
                    ||reach.example^\n\
                    reach.example$badfilter\n\
                    ||kind.example^\n\
                    @@||kind.example^$badfilter\n";
        let (records, report) = compiled(text);
        assert_eq!(
            records,
            ["kind.example Block Subtree", "reach.example Block Subtree"]
        );
        assert_eq!((report.disabled, report.rules), (4, 2));
    }

    #[test]
    fn a_rule_twice_is_one_record_and_each_reach_is_its_own() {
        let (records, report) =
            compiled("||twice.example^\n||twice.example^\ntwice.example\n@@||twice.example^\n");
        assert_eq!(
            records,
            [
                "twice.example Block Subtree",
                "twice.example Block Host",
                "twice.example Allow Subtree",
            ]
        );
        assert_eq!(report.rules, 3);
    }

    #[test]
    fn no_rules_is_an_empty_table() {
        for text in ["", "\n", "! nothing\n"] {
            let rules = own_rules(text.as_bytes()).unwrap();
            assert!(Exact::validate(&rules.table, 0).unwrap().is_empty());
            assert_eq!(rules.report.rules, 0);
        }
        assert_eq!(own_rules(b"").unwrap().report.lines, 0);
    }

    #[test]
    fn ten_thousand_rules_and_no_more() {
        let mut text = String::new();
        for number in 0..=OWN_RULES_MAX {
            writeln!(text, "||n{number}.example^").unwrap();
        }
        let rules = own_rules(text.as_bytes()).unwrap();
        assert_eq!(rules.report.over_limit, 1);
        assert_eq!(rules.report.rules, u64::try_from(OWN_RULES_MAX).unwrap());
        let table = Exact::validate(&rules.table, 0).unwrap();
        assert_eq!(table.len(), OWN_RULES_MAX);
        // the one over the cap is the last line
        let last = format!("n{OWN_RULES_MAX}.example");
        assert!((0..table.len()).all(|at| table.get(at).unwrap().domain.to_string() != last));
    }

    #[derive(Clone, Debug)]
    struct Line {
        allow: bool,
        subtree: bool,
        badfilter: bool,
        name: String,
    }

    impl Line {
        fn text(&self) -> String {
            let at = if self.allow { "@@" } else { "" };
            let (open, close) = if self.subtree { ("||", "^") } else { ("", "") };
            let off = if self.badfilter { "$badfilter" } else { "" };
            format!("{at}{open}{}{close}{off}\n", self.name)
        }
    }

    fn any_line() -> impl Strategy<Value = Line> {
        (
            any::<bool>(),
            any::<bool>(),
            proptest::bool::weighted(0.15),
            proptest::collection::vec("[ab]", 2..4),
        )
            .prop_map(|(allow, subtree, badfilter, labels)| Line {
                allow,
                subtree,
                badfilter,
                name: labels.join("."),
            })
    }

    /// What the lines say, read by hand: each name, kind and reach that a
    /// line takes and no `$badfilter` line switches off.
    fn by_hand(lines: &[Line]) -> Vec<String> {
        let key = |line: &Line| {
            let kind = if line.allow { "Allow" } else { "Block" };
            let reach = if line.subtree {
                Reach::Subtree
            } else {
                Reach::Host
            };
            (line.name.clone(), kind, reach)
        };
        let off: BTreeSet<_> = lines
            .iter()
            .filter(|line| line.badfilter)
            .map(key)
            .collect();
        let kept: BTreeSet<_> = lines
            .iter()
            .filter(|line| !line.badfilter)
            .map(key)
            .filter(|rule| !off.contains(rule))
            .collect();
        // the table's order: name, then kind (blocks first), then reach
        let mut sorted: Vec<_> = kept.into_iter().collect();
        sorted.sort_by(|one, other| {
            (one.0.as_str(), one.1 == "Allow", one.2).cmp(&(
                other.0.as_str(),
                other.1 == "Allow",
                other.2,
            ))
        });
        sorted
            .into_iter()
            .map(|(name, kind, reach)| format!("{name} {kind} {reach:?}"))
            .collect()
    }

    proptest! {
        /// Any rules compile to exactly the table reading them by hand
        /// gives, and their order and repeats change no byte of it.
        #[test]
        fn the_table_is_the_rules_by_hand(
            (lines, shuffled) in proptest::collection::vec(any_line(), 0..40)
                .prop_flat_map(|lines| {
                    let mut twice = lines.clone();
                    twice.extend(lines.iter().take(6).cloned());
                    (Just(lines), Just(twice).prop_shuffle())
                }),
        ) {
            let text: String = lines.iter().map(Line::text).collect();
            let rules = own_rules(text.as_bytes()).unwrap();
            prop_assert_eq!(records(&rules), by_hand(&lines));
            let again: String = shuffled.iter().map(Line::text).collect();
            prop_assert_eq!(own_rules(again.as_bytes()).unwrap().table, rules.table);
        }
    }
}
