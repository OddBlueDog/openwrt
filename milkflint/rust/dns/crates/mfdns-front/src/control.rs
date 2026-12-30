//! What the front answers when the router's side asks.

use alloc::vec::Vec;
use core::time::Duration;

use mfdns_ctl as ctl;
use mfdns_policy::{
    Action, Cause, KEY_TEXT_MAX, Policy, Profile, Rewrite, Screen, Verdict, key_text,
};
use mfdns_stats::{Outcome, Top};
use mfdns_wire::{Name, RecordType};

use crate::Front;

/// How many of the last lookups go into one answer.
const PAGE: usize = 500;

const fn outcome(outcome: Outcome) -> ctl::Outcome {
    match outcome {
        Outcome::Special => ctl::Outcome::Special,
        Outcome::Blocked => ctl::Outcome::Blocked,
        Outcome::Observed => ctl::Outcome::Observed,
        Outcome::Allowed => ctl::Outcome::Allowed,
        Outcome::Forwarded => ctl::Outcome::Forwarded,
        Outcome::Paused => ctl::Outcome::Paused,
        Outcome::Failed => ctl::Outcome::Failed,
        Outcome::Rewritten => ctl::Outcome::Rewritten,
        Outcome::App => ctl::Outcome::App,
    }
}

impl Front {
    /// Answers a request from the router's side. `None` for the ones that
    /// are not the front's to answer: loading an index and reading the
    /// settings or the policies again are done by whoever holds the files.
    pub fn control(
        &mut self,
        now: Duration,
        request: &ctl::Request,
        policy: &Policy<'_>,
    ) -> Option<ctl::Response> {
        Some(match request {
            ctl::Request::Load { .. } | ctl::Request::Reload | ctl::Request::ReloadPolicies => {
                return None;
            }
            ctl::Request::Ping => ctl::Response::Status(self.status(now, policy)),
            ctl::Request::Pause { seconds } => {
                let until = now.saturating_add(Duration::from_secs(u64::from(*seconds)));
                self.paused_until = (*seconds > 0).then_some(until);
                ctl::Response::Done
            }
            ctl::Request::Hours => ctl::Response::Hours {
                now_secs: now.as_secs(),
                hours: self.stats.hours(now).map(hour).collect(),
            },
            ctl::Request::FiveMinutes => {
                let counted: Vec<mfdns_stats::FiveMinutes> = self.stats.five_minutes(now).collect();
                ctl::Response::FiveMinutes {
                    now_secs: now.as_secs(),
                    secs: u32::try_from(mfdns_stats::FIVE_MINUTE_SECS).unwrap_or(u32::MAX),
                    first: counted.first().map_or(0, |slot| slot.number),
                    counts: counted
                        .iter()
                        .map(|slot| ctl::FiveMinutes {
                            asked: slot.asked,
                            blocked: slot.blocked,
                        })
                        .collect(),
                }
            }
            ctl::Request::Top(which) => {
                let which = match which {
                    ctl::TopList::BlockedNames => Top::BlockedNames,
                    ctl::TopList::AllowedNames => Top::AllowedNames,
                    ctl::TopList::Devices => Top::Devices,
                };
                let entries = self.stats.top(which, now).map(|entry| ctl::TopEntry {
                    key: entry.key.to_vec(),
                    count: entry.count,
                    over: entry.over,
                    extra: entry.extra,
                });
                ctl::Response::Top(entries.collect())
            }
            ctl::Request::Recent { skip } => {
                let skip = usize::try_from(*skip).unwrap_or(usize::MAX);
                let rows: Vec<ctl::Row> =
                    self.stats.recent().skip(skip).take(PAGE).map(row).collect();
                let left = self.stats.recent().count().saturating_sub(skip);
                let more = if left > PAGE {
                    ctl::Flag::On
                } else {
                    ctl::Flag::Off
                };
                ctl::Response::Recent { rows, more }
            }
            ctl::Request::Clear => {
                self.stats.clear();
                ctl::Response::Done
            }
            ctl::Request::Explain { name, kind, whom } => {
                let Ok(name) = Name::from_text(name) else {
                    return Some(ctl::Response::Refused(ctl::Refusal::BadName));
                };
                let policy = self.in_force(now, policy);
                let profile = match *whom {
                    ctl::Whom::Everyone => policy.profiles.tagged(0),
                    ctl::Whom::Profile(tag) => policy.profiles.tagged(tag),
                    ctl::Whom::Address(address) => policy.profiles.of(&address, 0),
                };
                ctl::Response::Explained(explain(&policy, &name, RecordType(*kind), &profile))
            }
        })
    }

    fn status(&mut self, now: Duration, policy: &Policy<'_>) -> ctl::Status {
        let paused =
            self.in_force(now, policy).settings.filtering == mfdns_policy::Filtering::Paused;
        let left = self.paused_until.filter(|_| paused).map_or(0, |until| {
            // a second that has begun counts: a pause is never shown as over early
            let left = until.saturating_sub(now);
            left.as_secs()
                .saturating_add(u64::from(left.subsec_nanos() > 0))
        });
        let totals = self.stats.totals();
        ctl::Status {
            uptime_secs: now.as_secs(),
            index: policy.index.map(|index| index.checksum()),
            entries: policy.index.map_or(0, |index| index.header().rules),
            lists: policy.index.map_or(0, |index| index.header().lists),
            asked: totals.asked,
            blocked: totals.blocked,
            paused_secs: u32::try_from(left).unwrap_or(u32::MAX),
            in_flight: u16::try_from(self.in_flight()).unwrap_or(u16::MAX),
            quarantined: self.quarantined,
            dropped: self.dropped,
        }
    }
}

fn hour(hour: &mfdns_stats::Hour) -> ctl::Hour {
    let by_list = hour
        .by_list
        .iter()
        .enumerate()
        .filter(|(_, count)| **count > 0)
        .filter_map(|(list, count)| Some((u8::try_from(list).ok()?, *count)))
        .collect();
    ctl::Hour {
        number: hour.number,
        asked: hour.asked,
        blocked: hour.blocked,
        forwarded: hour.forwarded,
        failed: hour.failed,
        took: hour.took,
        by_list,
    }
}

fn row(row: mfdns_stats::Row<'_>) -> ctl::Row {
    ctl::Row {
        at_secs: u32::try_from(row.at.as_secs()).unwrap_or(u32::MAX),
        device: row.device,
        name: row.name.to_vec(),
        kind: row.kind,
        outcome: outcome(row.outcome),
        lists: row.lists,
        took_micros: u32::try_from(row.took.as_micros()).unwrap_or(u32::MAX),
        profile: row.profile,
    }
}

/// What would be done with a lookup of `name`, in the words of the
/// protocol: "Check a name".
fn explain(
    policy: &Policy<'_>,
    name: &Name,
    kind: RecordType,
    profile: &Profile,
) -> ctl::Explained {
    let decision = policy.examine(name, kind, profile);
    let mut instead = Vec::new();
    let (verdict, found) = match decision.verdict {
        Verdict::Special(_) => (ctl::Verdict::Special, None),
        Verdict::Blocked(found) => (ctl::Verdict::Blocked, Some(found)),
        Verdict::Observed(found) => (ctl::Verdict::Observed, Some(found)),
        Verdict::Allowed(found) => (ctl::Verdict::Allowed, Some(found)),
        Verdict::Unlisted => (ctl::Verdict::Unlisted, None),
        Verdict::Paused => (ctl::Verdict::Paused, None),
        Verdict::Rewritten(rewrite) => {
            instead = target_text(rewrite);
            (ctl::Verdict::Rewritten, None)
        }
    };
    let mut apps = 0;
    let (cause, lists) = match found.map(|found| found.cause) {
        None => (ctl::Cause::None, Vec::new()),
        Some(Cause::OwnRule) => (ctl::Cause::OwnRule, Vec::new()),
        Some(Cause::Apps(theirs)) => {
            apps = theirs;
            (ctl::Cause::App, Vec::new())
        }
        Some(Cause::Lists(lists)) => {
            let names = lists
                .iter()
                .filter_map(|list| policy.index.and_then(|index| index.list_name(list)))
                .map(|list_name| list_name.as_bytes().to_vec())
                .collect();
            (ctl::Cause::Lists, names)
        }
    };
    let action = match decision.action {
        Action::Answer(_) => ctl::Action::Answer,
        Action::Forward(Screen::Aliases | Screen::Apps) => ctl::Action::ForwardAndScreen,
        Action::Forward(Screen::Nothing) | Action::Rewrite(_) => ctl::Action::Forward,
    };
    ctl::Explained {
        verdict,
        cause,
        lists,
        labels: found.map_or(0, |found| found.labels),
        action,
        instead,
        apps,
    }
}

/// The name a rewrite asks for, as text.
fn target_text(rewrite: Rewrite) -> Vec<u8> {
    let mut buffer = [0_u8; KEY_TEXT_MAX];
    Name::read(rewrite.target(), 0)
        .ok()
        .and_then(|(name, _)| key_text(&name, &mut buffer).map(<[u8]>::to_vec))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The router's side has a word of its own for each outcome.
    #[test]
    fn every_outcome_keeps_its_name() {
        for said in [
            Outcome::Special,
            Outcome::Blocked,
            Outcome::Observed,
            Outcome::Allowed,
            Outcome::Forwarded,
            Outcome::Paused,
            Outcome::Failed,
            Outcome::Rewritten,
            Outcome::App,
        ] {
            assert_eq!(
                alloc::format!("{said:?}"),
                alloc::format!("{:?}", outcome(said))
            );
        }
    }
}
