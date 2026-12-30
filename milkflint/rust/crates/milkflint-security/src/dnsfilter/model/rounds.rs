//! A round of updates: what the builder reported of the lists it was given,
//! and what follows from it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

// ---- what the builder reported ------------------------------------------------------

/// What came of one list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetched {
    /// It came: how many lines, rules, and lines not understood.
    Came {
        lines: u64,
        rules: u64,
        not_understood: u64,
    },
    /// None of its sources gave it; why, in a word.
    Failed(String),
}

/// The builder's report, read from what it printed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Each list, by name.
    pub lists: Vec<(String, Fetched)>,
    /// The index's checksum, if it wrote one.
    pub checksum: Option<u64>,
    /// Its entries and rules.
    pub entries: u64,
    pub rules: u64,
    /// Lines not taken, by list and reason: how many.
    pub skipped: Vec<(String, String, u64)>,
}

/// `key=value` of a report line.
fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split(' ')
        .find_map(|pair| pair.strip_prefix(key)?.strip_prefix('='))
}

fn number(line: &str, key: &str) -> u64 {
    field(line, key).and_then(|v| v.parse().ok()).unwrap_or(0)
}

/// Reads `milkflint-dns build`'s output.
pub fn report(text: &str) -> Report {
    let mut r = Report::default();
    for line in text.lines() {
        if line.starts_with("list ") {
            let Some(name) = field(line, "name") else {
                continue;
            };
            let fetched = field(line, "failed").map_or_else(
                || Fetched::Came {
                    lines: number(line, "lines"),
                    // An exception-only subscription can override a
                    // different blocklist. It is active, even with no blocks.
                    rules: number(line, "rules").saturating_add(number(line, "exceptions")),
                    // what was refused for being protected was understood
                    not_understood: number(line, "not-taken")
                        .saturating_sub(number(line, "protected")),
                },
                |why| Fetched::Failed(why.to_owned()),
            );
            r.lists.push((name.to_owned(), fetched));
        } else if line.starts_with("skipped ") {
            if let (Some(name), Some(reason)) = (field(line, "name"), field(line, "reason")) {
                r.skipped
                    .push((name.to_owned(), reason.to_owned(), number(line, "count")));
            }
        } else if line.starts_with("index ") {
            r.checksum = field(line, "checksum").and_then(|c| u64::from_str_radix(c, 16).ok());
            r.entries = number(line, "entries");
            r.rules = number(line, "rules");
        }
    }
    r
}

// ---- a round of updates -----------------------------------------------------------

/// What started an update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The schedule.
    Scheduled,
    /// The monitor's retry after a round that kept the index, failed or
    /// was refused.
    Retry,
    /// "Update now".
    Now,
}

/// One list's history across rounds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListHistory {
    /// Rules at its last good fetch.
    pub last_good: Option<u64>,
    /// Scheduled rounds in a row it failed or was suspect in.
    pub failed_rounds: u32,
    /// Since when the index is built without it, if it is.
    pub left_out_since: Option<i64>,
    /// More than a fifth of its lines were not understood at its last good
    /// (or accepted) fetch: that is its normal, and only a list that was
    /// clean is suspect for it. Missing from a history written before it
    /// was kept: not garbled.
    #[serde(default)]
    pub garbled: bool,
    /// Rules at its last fetch that came, whatever the round made of it
    /// (one whose builder then failed included): what the memory an
    /// update needs is reckoned from, beside its last good count. Missing
    /// from a history written before it was kept: none.
    #[serde(default)]
    pub seen: Option<u64>,
}

/// Notes the rules of each list that came in `report` as its last seen
/// count, so that the next round's memory and the builder's limit are
/// reckoned from the lists' real sizes, not a guess.
pub fn learn(history: &mut History, report: &Report) {
    for (name, fetched) in &report.lists {
        if let Fetched::Came { rules, .. } = fetched {
            history.lists.entry(name.clone()).or_default().seen = Some(*rules);
        }
    }
}

/// The lists' history, and the retries since the last scheduled round.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct History {
    pub lists: BTreeMap<String, ListHistory>,
    /// Retries made since the round that kept the index.
    pub retries: u32,
    /// An index has been built since the router started.
    pub built: bool,
}

/// A list's verdict this round.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    /// It came and looks as it should.
    Good,
    /// It came with fewer than half the rules of its last good fetch, or
    /// more than a fifth of its lines not understood where its last good
    /// fetch had not.
    Suspect,
    /// It did not come, or came with no rules.
    Failed,
}

/// What a round decides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Round {
    /// Each list's verdict, and its reason if it failed or is suspect
    /// (`shrank`, `garbled`).
    pub verdicts: Vec<(String, Verdict, Option<String>)>,
    /// The new index takes the old one's place.
    pub swap: bool,
    /// When to try again, in seconds, if the index was kept.
    pub retry_in: Option<i64>,
    /// Lists the index is now built without.
    pub left_out: Vec<String>,
    /// Suspect lists taken as they are now, after three rounds.
    pub accepted: Vec<String>,
    /// The history after it.
    pub history: History,
}

/// Rounds in a row a list may fail before the index is built without it.
const ROUNDS: u32 = 3;
/// The longest wait for a retry.
const LONGEST_RETRY: i64 = 60 * 60;
/// The first retry, then the second (then the next scheduled round).
const RETRIES: [i64; 2] = [15 * 60, LONGEST_RETRY];
/// The retries after those while no index has been built since the router
/// started: one that came up offline would otherwise filter nothing until
/// the next scheduled round, up to a day later.
const STEADY_RETRY: i64 = 30 * 60;

/// When to try again after a round that put no index in place (kept the
/// one in use, failed or was refused), in seconds; the retries made since
/// the last scheduled round or "Update now" counted in `history`.
pub fn retry(history: &mut History, why: Why) -> Option<i64> {
    let next = if why == Why::Retry {
        history.retries
    } else {
        0
    };
    history.retries = next.saturating_add(1);
    RETRIES
        .get(usize::try_from(next).unwrap_or(usize::MAX))
        .copied()
        .or_else(|| (!history.built).then_some(STEADY_RETRY))
}

/// Whether a retry noted for `at` is due. One further off than any is put
/// was noted before the clock was set back: nobody would wait for it.
pub const fn retry_due(at: i64, now: i64) -> bool {
    at <= now || at.saturating_sub(now) > LONGEST_RETRY
}

/// Whether more than a fifth of what came was not understood.
const fn garbled(fetched: &Fetched) -> bool {
    matches!(fetched, Fetched::Came { rules, not_understood, .. }
        if not_understood.saturating_mul(5) > rules.saturating_add(*not_understood))
}

/// A list's verdict, from what came and its history: its last good count,
/// and whether being garbled is its normal.
fn verdict(fetched: &Fetched, before: Option<&ListHistory>) -> (Verdict, Option<String>) {
    match fetched {
        Fetched::Failed(why) => (Verdict::Failed, Some(why.clone())),
        Fetched::Came { rules: 0, .. } => (Verdict::Failed, Some("no-rules".to_owned())),
        Fetched::Came { rules, .. } => {
            let shrank = before
                .and_then(|h| h.last_good)
                .is_some_and(|good| rules.saturating_mul(2) < good);
            // worse than the list is known to be, not merely as it is
            let worse = garbled(fetched) && !before.is_some_and(|h| h.garbled);
            // the page words the two apart
            if shrank {
                (Verdict::Suspect, Some("shrank".to_owned()))
            } else if worse {
                (Verdict::Suspect, Some("garbled".to_owned()))
            } else {
                (Verdict::Good, None)
            }
        }
    }
}

/// What a round of updates decides.
///
/// Protection never shrinks silently, so only a list that has been in a
/// built index (one with a last good fetch) can keep the old index in
/// place: if one of those failed or is suspect, the old index stays whole
/// and the update is tried again after 15 minutes, then an hour, then at
/// the next scheduled time ([`retry`]). After three scheduled rounds with
/// the same lists failing, the index is built without them (they are left
/// out, and flagged), and a list that is still suspect then is taken as its
/// new normal. That normal is remembered: a list with more than a fifth
/// of its lines not understood at its last good or accepted fetch is not
/// suspect for being so again, only for becoming so after being clean.
///
/// A list that has never been good loses nothing that is there now by
/// being left out, so it is judged as on a first build and holds nothing
/// back: used if it came with rules, garbled or not; if it failed, the
/// index is built without it at once (left out, flagged with its reason)
/// and later rounds try it again. On the very first build since the
/// router started, whatever arrived is used, if anything did.
///
/// A round where nothing came builds an index of nothing, and that never
/// takes the place of one that works (every list failing at once is the
/// router's connection far more often than the lists): it is put in place
/// only to take out lists of the index in use (`in_index`) that are no
/// longer turned on, or when none is turned on at all, so that a list
/// turned off stops blocking even when the others could not be fetched.
pub fn decide(report: &Report, before: &History, why: Why, now: i64, in_index: &[String]) -> Round {
    let mut history = before.clone();
    learn(&mut history, report);
    let verdicts: Vec<(String, Verdict, Option<String>)> = report
        .lists
        .iter()
        .map(|(name, fetched)| {
            let (v, reason) = verdict(fetched, history.lists.get(name));
            (name.clone(), v, reason)
        })
        .collect();
    let fetched_of = |name: &str| report.lists.iter().find(|(n, _)| n == name).map(|(_, f)| f);
    // the rules of a fetch taken, and whether it was garbled: its normal
    let normal_of = |name: &str| match fetched_of(name) {
        Some(fetched @ Fetched::Came { rules, .. }) => (Some(*rules), garbled(fetched)),
        _ => (None, false),
    };
    if why == Why::Scheduled {
        for (name, v, _) in &verdicts {
            let h = history.lists.entry(name.clone()).or_default();
            h.failed_rounds = if *v == Verdict::Good {
                0
            } else {
                h.failed_rounds.saturating_add(1)
            };
        }
    }
    // a list that has been in a built index and isn't good now keeps the
    // old one, until it has failed three scheduled rounds
    let held_back = verdicts.iter().any(|(name, v, _)| {
        *v != Verdict::Good
            && history
                .lists
                .get(name)
                .is_some_and(|h| h.last_good.is_some() && h.failed_rounds < ROUNDS)
    });
    let any_came = verdicts.iter().any(|(_, v, _)| *v != Verdict::Failed);
    let turned_off = in_index
        .iter()
        .any(|name| !verdicts.iter().any(|(n, _, _)| n == name));
    let swap = !held_back && (any_came || turned_off || verdicts.is_empty());
    let mut left_out = Vec::new();
    let mut accepted = Vec::new();
    if swap {
        for (name, v, _) in &verdicts {
            let h = history.lists.entry(name.clone()).or_default();
            match v {
                Verdict::Good => {
                    (h.last_good, h.garbled) = normal_of(name);
                    // in the index again: three more rounds without it
                    // before it is left out, whatever started this one
                    h.failed_rounds = 0;
                    h.left_out_since = None;
                }
                Verdict::Suspect => {
                    // taken as its new normal; one never good is just used
                    if h.last_good.is_some() {
                        accepted.push(name.clone());
                    }
                    (h.last_good, h.garbled) = normal_of(name);
                    h.failed_rounds = 0;
                    h.left_out_since = None;
                }
                Verdict::Failed => {
                    let _: &mut i64 = h.left_out_since.get_or_insert(now);
                    left_out.push(name.clone());
                }
            }
        }
        history.built = true;
        history.retries = 0;
    }
    // what the history keeps: the lists of this round
    history
        .lists
        .retain(|name, _| verdicts.iter().any(|(n, _, _)| n == name));
    let retry_in = if swap { None } else { retry(&mut history, why) };
    Round {
        verdicts,
        swap,
        retry_in,
        left_out,
        accepted,
        history,
    }
}

/// The pid in a round's progress file ([`super::UPDATE_PROGRESS`]).
pub fn progress_pid(progress: Option<&serde_json::Value>) -> Option<u32> {
    progress?
        .get("pid")?
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
}

/// What the round under way is doing, for `status`.
///
/// Its progress file without the pid, while that pid is still the update
/// tool (`cmdline`, its `/proc/<pid>/cmdline`: `…/dnsfilter update <why>`);
/// null with no file, or for a round that was killed and left its file
/// behind.
pub fn updating(progress: Option<&serde_json::Value>, cmdline: &str) -> serde_json::Value {
    let mut args = cmdline.split('\0');
    let tool = args
        .next()
        .is_some_and(|program| program.rsplit('/').next() == Some("dnsfilter"))
        && args.next() == Some("update");
    match progress {
        Some(p) if tool && progress_pid(progress).is_some() => {
            let field = |key: &str| p.get(key).cloned().unwrap_or(serde_json::Value::Null);
            serde_json::json!({
                "since": field("since"), "why": field("why"), "stage": field("stage"),
                "fetched": field("fetched"), "lists": field("lists"),
            })
        }
        _ => serde_json::Value::Null,
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::shadow_unrelated, reason = "tests")]
mod tests {
    use super::super::{Source, UNKNOWN_RULES, Wanted, needed_kb};
    use super::*;

    const PRINTED: &str = "list name=ads source=2 lines=10 rules=8 exceptions=0 disabled=0 protected=2 over-limit=0 not-taken=3\n\
         skipped name=ads reason=regex count=1\n\
         list name=dead failed=network\n\
         index file=/var/run/mfdns-build/index.new bytes=100 lists=2 rules=8 entries=9 peak=5000 checksum=00000000000000ff\n";

    #[test]
    fn the_builders_report() {
        let r = report(PRINTED);
        assert_eq!(
            r.lists,
            [
                (
                    "ads".to_owned(),
                    Fetched::Came {
                        lines: 10,
                        rules: 8,
                        not_understood: 1
                    }
                ),
                ("dead".to_owned(), Fetched::Failed("network".to_owned())),
            ]
        );
        assert_eq!((r.checksum, r.entries, r.rules), (Some(255), 9, 8));
        assert_eq!(r.skipped, [("ads".to_owned(), "regex".to_owned(), 1)]);
        assert_eq!(report(""), Report::default());
    }

    #[test]
    fn exception_only_lists_are_active_and_truncated_lists_are_failed() {
        let result = report(
            "list name=exceptions lines=1 rules=0 exceptions=1\nlist name=partial failed=rule-limit\n",
        );
        assert_eq!(verdict(&result.lists[0].1, None), (Verdict::Good, None));
        assert_eq!(
            verdict(&result.lists[1].1, None),
            (Verdict::Failed, Some("rule-limit".to_owned()))
        );
    }

    fn came(rules: u64) -> Fetched {
        Fetched::Came {
            lines: rules,
            rules,
            not_understood: 0,
        }
    }

    fn report_of(lists: &[(&str, Fetched)]) -> Report {
        Report {
            lists: lists
                .iter()
                .map(|(n, f)| ((*n).to_owned(), f.clone()))
                .collect(),
            checksum: Some(1),
            entries: 1,
            rules: 1,
            skipped: Vec::new(),
        }
    }

    #[test]
    fn the_first_build_takes_what_arrived() {
        let r = report_of(&[("a", came(100)), ("b", Fetched::Failed("html".to_owned()))]);
        let round = decide(&r, &History::default(), Why::Scheduled, 1000, &[]);
        assert!(round.swap && round.retry_in.is_none());
        assert_eq!(round.left_out, ["b"]);
        assert!(round.history.built);
        assert_eq!(round.history.lists["a"].last_good, Some(100));
        assert_eq!(round.history.lists["b"].left_out_since, Some(1000));
        assert_eq!(
            round.verdicts[1],
            ("b".to_owned(), Verdict::Failed, Some("html".to_owned()))
        );
        // nothing arrived: offline yet; no index of nothing, a retry
        let r = report_of(&[("a", Fetched::Failed("network".to_owned()))]);
        let round = decide(&r, &History::default(), Why::Now, 1000, &[]);
        assert!(!round.swap && !round.history.built);
        assert_eq!(round.retry_in, Some(15 * 60));
    }

    #[test]
    fn all_good_swaps_and_a_failure_keeps_the_index_and_retries() {
        let first = decide(
            &report_of(&[("a", came(100)), ("b", came(50))]),
            &History::default(),
            Why::Scheduled,
            0,
            &[],
        )
        .history;
        // all good
        let round = decide(
            &report_of(&[("a", came(120)), ("b", came(50))]),
            &first,
            Why::Scheduled,
            10,
            &[],
        );
        assert!(round.swap);
        assert_eq!(round.history.lists["a"].last_good, Some(120));
        // one shrank by more than half: suspect; one gone: failed
        let r = report_of(&[
            ("a", came(49)),
            ("b", Fetched::Failed("network".to_owned())),
        ]);
        let round = decide(&r, &first, Why::Scheduled, 20, &[]);
        assert!(!round.swap);
        assert_eq!(
            round.verdicts[0],
            ("a".to_owned(), Verdict::Suspect, Some("shrank".to_owned()))
        );
        assert_eq!(round.retry_in, Some(15 * 60));
        assert_eq!(round.history.lists["a"].failed_rounds, 1);
        assert_eq!(round.history.lists["a"].last_good, Some(100), "kept");
        // retried: an hour, then the next scheduled round; retries count no rounds
        let retry = decide(&r, &round.history, Why::Retry, 30, &[]);
        assert_eq!((retry.swap, retry.retry_in), (false, Some(3600)));
        assert_eq!(retry.history.lists["a"].failed_rounds, 1);
        let again = decide(&r, &retry.history, Why::Retry, 40, &[]);
        assert_eq!((again.swap, again.retry_in), (false, None));
        // a retry that finds all well swaps
        let good = decide(
            &report_of(&[("a", came(100)), ("b", came(50))]),
            &retry.history,
            Why::Retry,
            50,
            &[],
        );
        assert!(good.swap);
        assert_eq!(good.history.retries, 0);
        // more than a fifth not understood is suspect too
        let garbled = Fetched::Came {
            lines: 10,
            rules: 3,
            not_understood: 1,
        };
        assert_eq!(
            verdict(&garbled, None),
            (Verdict::Suspect, Some("garbled".to_owned()))
        );
        // shrunk and garbled: shrunk, which keeps the last good one
        let good_at = |rules| ListHistory {
            last_good: Some(rules),
            ..ListHistory::default()
        };
        assert_eq!(
            verdict(&garbled, Some(&good_at(100))).1,
            Some("shrank".to_owned())
        );
        assert_eq!(
            verdict(&came(0), Some(&good_at(5))),
            (Verdict::Failed, Some("no-rules".to_owned()))
        );
    }

    /// The Norwegian anti-malware list as it came on 2026-12-09: 321 rules,
    /// 178 lines not understood (a third, most of them bare addresses).
    fn a_third_not_understood() -> Fetched {
        Fetched::Came {
            lines: 528,
            rules: 321,
            not_understood: 178,
        }
    }

    #[test]
    fn a_list_garbled_from_the_start_is_judged_by_its_own_normal() {
        let r = |nor: Fetched| report_of(&[("a", came(100)), ("b", came(50)), ("nor", nor)]);
        // new: used at once, its normal remembered
        let d = decide(&r(a_third_not_understood()), &two_good(), Why::Now, 10, &[]);
        assert!(d.swap && d.retry_in.is_none());
        assert_eq!(d.verdicts[2].1, Verdict::Suspect);
        assert_eq!(d.accepted, Vec::<String>::new());
        assert!(d.history.lists["nor"].garbled);
        // every round after it with the same share, of each kind: good,
        // nothing held back, nothing to accept
        let mut h = d.history;
        for (now, why) in [
            (20, Why::Scheduled),
            (30, Why::Scheduled),
            (40, Why::Scheduled),
            (50, Why::Scheduled),
            (60, Why::Now),
            (70, Why::Retry),
        ] {
            let d = decide(&r(a_third_not_understood()), &h, why, now, &[]);
            assert_eq!(
                d.verdicts[2],
                ("nor".to_owned(), Verdict::Good, None),
                "{why:?}"
            );
            assert!(d.swap && d.retry_in.is_none(), "{why:?}");
            assert_eq!(d.accepted, Vec::<String>::new());
            assert_eq!(d.history.lists["nor"].failed_rounds, 0);
            h = d.history;
        }
        // clean for a round, then a third not understood again: worse than
        // it is known to be, so suspect, and the index kept
        let clean = Fetched::Came {
            lines: 500,
            rules: 480,
            not_understood: 20,
        };
        let d = decide(&r(clean), &h, Why::Scheduled, 80, &[]);
        assert!(d.swap && !d.history.lists["nor"].garbled);
        let d = decide(
            &r(a_third_not_understood()),
            &d.history,
            Why::Scheduled,
            90,
            &[],
        );
        assert_eq!(
            d.verdicts[2],
            (
                "nor".to_owned(),
                Verdict::Suspect,
                Some("garbled".to_owned())
            )
        );
        assert!(!d.swap);
    }

    #[test]
    fn a_clean_list_turning_garbled_is_suspect_then_its_new_normal() {
        let mostly_not = Fetched::Came {
            lines: 500,
            rules: 100,
            not_understood: 400,
        };
        let r = report_of(&[("a", mostly_not), ("b", came(50))]);
        let mut h = two_good();
        for now in 1..=2 {
            let d = decide(&r, &h, Why::Scheduled, now, &[]);
            assert_eq!(d.verdicts[0].2, Some("garbled".to_owned()));
            assert!(!d.swap);
            h = d.history;
        }
        // the third scheduled round: taken as it is, and remembered so
        let d = decide(&r, &h, Why::Scheduled, 3, &[]);
        assert!(d.swap);
        assert_eq!(d.accepted, ["a"]);
        assert!(d.history.lists["a"].garbled);
        // the round after: good, not suspect again
        let d = decide(&r, &d.history, Why::Scheduled, 4, &[]);
        assert_eq!(d.verdicts[0], ("a".to_owned(), Verdict::Good, None));
        assert!(d.swap && d.accepted.is_empty());
    }

    #[test]
    fn a_history_written_before_the_normal_was_kept_reads_as_clean() {
        let old: History = serde_json::from_value(serde_json::json!({
            "lists": { "a": { "last_good": 100, "failed_rounds": 0, "left_out_since": null } },
            "retries": 0,
            "built": true,
        }))
        .unwrap();
        assert!(!old.lists["a"].garbled);
        let mostly_not = Fetched::Came {
            lines: 500,
            rules: 100,
            not_understood: 400,
        };
        let d = decide(&report_of(&[("a", mostly_not)]), &old, Why::Now, 10, &[]);
        assert_eq!(d.verdicts[0].2, Some("garbled".to_owned()));
        assert!(!d.swap);
        // and what it writes now has the field, which an older reader skips
        let written = serde_json::to_value(&d.history).unwrap();
        assert_eq!(written["lists"]["a"]["garbled"], false);
    }

    #[test]
    fn after_three_scheduled_rounds_a_list_is_left_out_and_a_suspect_taken() {
        let mut h = decide(
            &report_of(&[("a", came(100)), ("b", came(100)), ("c", came(100))]),
            &History::default(),
            Why::Scheduled,
            0,
            &[],
        )
        .history;
        let r = report_of(&[
            ("a", came(100)),
            ("b", Fetched::Failed("network".to_owned())),
            ("c", came(10)),
        ]);
        for round in 1..=2 {
            let d = decide(&r, &h, Why::Scheduled, round, &[]);
            assert!(!d.swap, "round {round}");
            h = d.history;
            // an "Update now" between them counts no round
            h = decide(&r, &h, Why::Now, round, &[]).history;
        }
        let d = decide(&r, &h, Why::Scheduled, 3, &[]);
        assert!(d.swap);
        assert_eq!(d.left_out, ["b"]);
        assert_eq!(d.accepted, ["c"]);
        assert_eq!(d.history.lists["b"].left_out_since, Some(3));
        assert_eq!(d.history.lists["c"].last_good, Some(10));
        // the next round: b still gone, c now normal: kept out, swapped
        let d = decide(&r, &d.history, Why::Scheduled, 4, &[]);
        assert!(d.swap);
        assert_eq!(d.history.lists["b"].left_out_since, Some(3));
        // b back: no longer left out
        let d = decide(
            &report_of(&[("a", came(100)), ("b", came(90)), ("c", came(10))]),
            &d.history,
            Why::Scheduled,
            5,
            &[],
        );
        assert!(d.swap && d.left_out.is_empty());
        assert_eq!(d.history.lists["b"].left_out_since, None);
        // a list no longer turned on is forgotten
        let d = decide(
            &report_of(&[("a", came(100))]),
            &d.history,
            Why::Scheduled,
            6,
            &[],
        );
        assert_eq!(d.history.lists.keys().collect::<Vec<_>>(), ["a"]);
    }

    /// The history after a first build of lists `a` and `b`.
    fn two_good() -> History {
        decide(
            &report_of(&[("a", came(100)), ("b", came(50))]),
            &History::default(),
            Why::Scheduled,
            0,
            &[],
        )
        .history
    }

    #[test]
    fn a_list_never_good_holds_no_round_back() {
        // the owner's six: two in the index, three new and good, one new
        // whose every line was not understood
        let nothing = Fetched::Came {
            lines: 1008,
            rules: 0,
            not_understood: 1008,
        };
        let r = report_of(&[
            ("a", came(100)),
            ("b", came(50)),
            ("c", came(10)),
            ("d", came(20)),
            ("e", came(30)),
            ("f", nothing),
        ]);
        for why in [Why::Now, Why::Retry, Why::Scheduled] {
            let d = decide(&r, &two_good(), why, 10, &[]);
            assert!(d.swap, "{why:?}");
            assert_eq!(d.retry_in, None);
            assert_eq!(d.left_out, ["f"]);
            assert_eq!(d.accepted, Vec::<String>::new());
            assert_eq!(
                d.verdicts[5],
                ("f".to_owned(), Verdict::Failed, Some("no-rules".to_owned()))
            );
            let good: Vec<_> = d
                .history
                .lists
                .iter()
                .filter(|(_, h)| h.last_good.is_some())
                .map(|(name, _)| name.as_str())
                .collect();
            assert_eq!(good, ["a", "b", "c", "d", "e"]);
            assert_eq!(d.history.lists["f"].left_out_since, Some(10));
            assert_eq!(d.history.lists["f"].last_good, None);
        }
        // tried again by the next round: still nothing, still left out
        // since then; come good, no longer
        let d = decide(&r, &two_good(), Why::Now, 10, &[]);
        let again = decide(&r, &d.history, Why::Scheduled, 20, &[]);
        assert!(again.swap && again.left_out == ["f"]);
        assert_eq!(again.history.lists["f"].left_out_since, Some(10));
        let back = report_of(&[("a", came(100)), ("b", came(50)), ("f", came(5))]);
        let back = decide(&back, &again.history, Why::Scheduled, 30, &[]);
        assert!(back.swap && back.left_out.is_empty());
        assert_eq!(back.history.lists["f"].left_out_since, None);
        assert_eq!(back.history.lists["f"].last_good, Some(5));
    }

    #[test]
    fn a_list_once_good_still_keeps_the_index_beside_a_new_one_failing() {
        let r = report_of(&[
            ("a", Fetched::Failed("network".to_owned())),
            ("b", came(50)),
            ("g", Fetched::Failed("html".to_owned())),
        ]);
        let d = decide(&r, &two_good(), Why::Scheduled, 10, &[]);
        assert!(!d.swap);
        assert_eq!(d.retry_in, Some(15 * 60));
        assert_eq!(d.left_out, Vec::<String>::new());
        assert_eq!(d.history.lists["a"].last_good, Some(100), "kept");
        // a once good list that shrank keeps it too
        let r = report_of(&[("a", came(10)), ("b", came(50)), ("g", came(5))]);
        assert!(!decide(&r, &two_good(), Why::Now, 10, &[]).swap);
        // a new list that failed alone, no index in use: no index of
        // nothing, a retry
        let r = report_of(&[("g", Fetched::Failed("network".to_owned()))]);
        let d = decide(&r, &two_good(), Why::Now, 10, &[]);
        assert_eq!((d.swap, d.retry_in), (false, Some(15 * 60)));
    }

    #[test]
    fn lists_turned_off_stop_blocking_even_when_nothing_came() {
        let in_index = ["a".to_owned(), "b".to_owned()];
        // a and b turned off, g turned on and not fetched: the index of
        // nothing takes out a and b, and g is left out until a later round
        let r = report_of(&[("g", Fetched::Failed("network".to_owned()))]);
        let d = decide(&r, &two_good(), Why::Now, 10, &in_index);
        assert!(d.swap && d.retry_in.is_none());
        assert_eq!(d.left_out, ["g"]);
        // every list turned off: a round of none, swapped in
        let d = decide(&report_of(&[]), &two_good(), Why::Now, 10, &in_index);
        assert!(d.swap && d.history.lists.is_empty());
        // and with no index in use either: nothing to wait for
        assert!(decide(&report_of(&[]), &History::default(), Why::Now, 10, &[]).swap);
        // b still on but once good and failing: it still keeps the index
        let r = report_of(&[("b", Fetched::Failed("network".to_owned()))]);
        let d = decide(&r, &two_good(), Why::Now, 10, &in_index);
        assert!(!d.swap);
    }

    #[test]
    fn every_list_failing_for_three_rounds_never_swaps_in_an_index_of_nothing() {
        let in_index = ["a".to_owned(), "b".to_owned()];
        let r = report_of(&[
            ("a", Fetched::Failed("network".to_owned())),
            ("b", Fetched::Failed("network".to_owned())),
        ]);
        let mut h = two_good();
        for now in 1..=5 {
            let d = decide(&r, &h, Why::Scheduled, now, &in_index);
            assert!(!d.swap, "round {now}");
            assert_eq!(d.left_out, Vec::<String>::new());
            assert_eq!(d.retry_in, Some(15 * 60));
            h = d.history;
        }
        assert_eq!(h.lists["a"].failed_rounds, 5);
        assert_eq!(h.lists["a"].last_good, Some(100), "kept");
        // one back: used, the other left out at once (worn out)
        let r = report_of(&[
            ("a", came(100)),
            ("b", Fetched::Failed("network".to_owned())),
        ]);
        let d = decide(&r, &h, Why::Retry, 6, &in_index);
        assert!(d.swap);
        assert_eq!(d.left_out, ["b"]);
    }

    #[test]
    fn the_memory_needed_is_reckoned_from_every_list_that_came() {
        let big = Wanted {
            name: "big".to_owned(),
            allow: false,
            subtree: false,
            tlds: false,
            source: Source::Urls(vec!["https://l.example/big".to_owned()]),
            rules: None,
        };
        let w = [big];
        let kb = |rules: u64| i64::try_from((rules * 17 + 4 * 1024 * 1024).div_ceil(1024)).unwrap();
        assert_eq!(needed_kb(&w, &History::default()), kb(UNKNOWN_RULES));
        // a round whose builder then failed: what came is noted all the same
        let mut h = History::default();
        let r = report_of(&[
            ("big", came(2_000_000)),
            ("gone", Fetched::Failed("network".to_owned())),
        ]);
        learn(&mut h, &r);
        assert_eq!(h.lists["big"].seen, Some(2_000_000));
        assert_eq!(h.lists["big"].last_good, None, "never good for it");
        assert!(!h.lists.contains_key("gone"));
        assert_eq!(needed_kb(&w, &h), kb(2_000_000));
        // the larger of it and the last good count
        h.lists.get_mut("big").unwrap().last_good = Some(3_000_000);
        assert_eq!(needed_kb(&w, &h), kb(3_000_000));
        // a round that keeps the index notes it too
        let d = decide(
            &report_of(&[("a", came(10)), ("b", came(50))]),
            &two_good(),
            Why::Now,
            1,
            &[],
        );
        assert!(!d.swap);
        assert_eq!(
            (d.history.lists["a"].seen, d.history.lists["a"].last_good),
            (Some(10), Some(100))
        );
    }

    #[test]
    fn with_no_index_built_since_the_start_the_retries_go_on() {
        // the round at the start, offline: 15 minutes, an hour, then every
        // half hour until something comes
        let r = report_of(&[("a", Fetched::Failed("network".to_owned()))]);
        let mut h = History::default();
        let mut waits = Vec::new();
        for (now, why) in [
            (0, Why::Now),
            (1, Why::Retry),
            (2, Why::Retry),
            (3, Why::Retry),
            (4, Why::Retry),
        ] {
            let d = decide(&r, &h, why, now, &[]);
            waits.push(d.retry_in);
            h = d.history;
        }
        assert_eq!(
            waits,
            [Some(900), Some(3600), Some(1800), Some(1800), Some(1800)]
        );
        // a scheduled round starts them again from the first
        assert_eq!(retry(&mut h, Why::Scheduled), Some(900));
        // with an index built: the next scheduled round after the second
        let mut h = two_good();
        assert_eq!(retry(&mut h, Why::Now), Some(900));
        assert_eq!(retry(&mut h, Why::Retry), Some(3600));
        assert_eq!(retry(&mut h, Why::Retry), None);
    }

    #[test]
    fn a_list_good_in_any_round_that_swaps_starts_its_count_again() {
        let r = report_of(&[
            ("a", Fetched::Failed("network".to_owned())),
            ("b", came(50)),
        ]);
        let mut h = two_good();
        for now in 1..=2 {
            h = decide(&r, &h, Why::Scheduled, now, &[]).history;
        }
        assert_eq!(h.lists["a"].failed_rounds, 2);
        // good again at an "Update now" that swaps
        let good = report_of(&[("a", came(100)), ("b", came(50))]);
        let d = decide(&good, &h, Why::Now, 3, &[]);
        assert!(d.swap);
        assert_eq!(d.history.lists["a"].failed_rounds, 0);
        // so one failed scheduled round later it still keeps the index
        let d = decide(&r, &d.history, Why::Scheduled, 4, &[]);
        assert!(!d.swap && d.left_out.is_empty());
    }

    #[test]
    fn a_new_garbled_list_is_used_as_on_a_first_build() {
        let garbled = Fetched::Came {
            lines: 10,
            rules: 3,
            not_understood: 7,
        };
        let r = report_of(&[("a", came(100)), ("b", came(50)), ("h", garbled)]);
        let d = decide(&r, &two_good(), Why::Now, 10, &[]);
        assert!(d.swap && d.left_out.is_empty());
        assert_eq!(d.verdicts[2].1, Verdict::Suspect);
        // used, not taken as a new normal after three rounds
        assert_eq!(d.accepted, Vec::<String>::new());
        assert_eq!(d.history.lists["h"].last_good, Some(3));
        // once in the index, it keeps it like any other
        let r = report_of(&[
            ("a", came(100)),
            ("b", came(50)),
            ("h", Fetched::Failed("network".to_owned())),
        ]);
        assert!(!decide(&r, &d.history, Why::Now, 20, &[]).swap);
    }

    #[test]
    fn a_round_under_way_while_its_pid_runs_the_update_tool() {
        let progress = serde_json::json!({
            "pid": 7, "since": 100, "why": "scheduled", "stage": "building", "fetched": 2, "lists": 2,
        });
        let shown = serde_json::json!({
            "since": 100, "why": "scheduled", "stage": "building", "fetched": 2, "lists": 2,
        });
        assert_eq!(progress_pid(Some(&progress)), Some(7));
        for tool in [
            "/usr/libexec/milkflint/dnsfilter\0update\0scheduled\0",
            "dnsfilter\0update\0retry",
        ] {
            assert_eq!(updating(Some(&progress), tool), shown, "{tool:?}");
        }
        // another of the tool's commands, another program, no process
        for other in [
            "/usr/libexec/milkflint/dnsfilter\0prepare\0",
            "/usr/libexec/milkflint/dnsfilter-monitor\0",
            "/bin/sh\0-c\0dnsfilter update now",
            "",
        ] {
            assert_eq!(
                updating(Some(&progress), other),
                serde_json::Value::Null,
                "{other:?}"
            );
        }
        // no file, or one without a pid
        let tool = "/usr/libexec/milkflint/dnsfilter\0update\0now\0";
        assert_eq!(updating(None, tool), serde_json::Value::Null);
        let no_pid = serde_json::json!({ "stage": "fetching" });
        assert_eq!(progress_pid(Some(&no_pid)), None);
        assert_eq!(updating(Some(&no_pid), tool), serde_json::Value::Null);
    }
}
