//! Time limits: how long a person has, how much is used, and what goes when
//! it is spent.
//!
//! A limit is for a day, or for a window of it, counted from the day the
//! window starts. What is used is kept per period; a new one begins only
//! when the date moves on, so a clock put back a day gives no fresh
//! allowance. All of it waits for the clock to be set.

use milkflint_sys::uci::{Package, values};
use serde::{Deserialize, Serialize};

use super::controls::{Started, Time, Window};
use super::model;
use crate::apps::Catalog;

/// The section type of a time limit.
const BUDGET: &str = "devctl_budget";
/// How often use is counted, in seconds.
///
/// Well under the 30 after which nlbwmon, which keeps the data usage, sets
/// every connection's count back to nothing: read as seldom as that, a
/// steady stream can show the same count each time, as an idle one does.
pub const TICK_S: i64 = 20;
/// The most a day's limit can be.
const MINUTES_MAX: i64 = 24 * 60;

/// What goes when the time is spent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Then {
    /// The internet.
    Internet,
    /// These apps.
    Apps(u64),
}

/// How time is counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Count {
    /// While the devices are in use.
    Active,
    /// While a session the parent started runs.
    Session,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Budget {
    /// The person's section.
    pub target: String,
    /// Seconds, Monday to Friday; none is no limit.
    pub weekday: Option<i64>,
    /// Saturday and Sunday.
    pub weekend: Option<i64>,
    pub window: Option<Window>,
    pub then: Then,
    pub count: Count,
}

/// The limits of `/etc/config/milkflint`, the first of each target's. One
/// that can't be read is left out.
pub fn budgets(milkflint: Option<&Package>, catalog: &Catalog) -> Vec<Budget> {
    let mut found: Vec<Budget> = Vec::new();
    for (_, s) in milkflint.into_iter().flat_map(|m| m.of_type(BUDGET)) {
        let minutes = |option| {
            s.get_str(option).map_or(Ok(None), |text| {
                text.parse::<i64>()
                    .ok()
                    .filter(|m| (0..=MINUTES_MAX).contains(m))
                    .map(|m| Some(m.saturating_mul(60)))
                    .ok_or(())
            })
        };
        let (Some(target), Ok(weekday), Ok(weekend), Ok(window)) = (
            s.get_str("target"),
            minutes("weekday_mins"),
            minutes("weekend_mins"),
            Window::read(s),
        ) else {
            continue;
        };
        let then = if s.get_str("then") == Some("apps") {
            Then::Apps(catalog.bits(&values(s.get("app"))))
        } else {
            Then::Internet
        };
        let nothing = (weekday.is_none() && weekend.is_none()) || then == Then::Apps(0);
        if nothing || found.iter().any(|b| b.target == target) {
            continue;
        }
        found.push(Budget {
            target: target.to_owned(),
            weekday,
            weekend,
            window,
            then,
            count: if s.get_str("count") == Some("session") {
                Count::Session
            } else {
                Count::Active
            },
        });
    }
    found
}

/// The stretch a limit is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Period {
    /// The local date it started on, `YYYY-MM-DD`.
    pub day: String,
    /// The date after that.
    pub day_after: String,
    pub limit: i64,
    /// When it is over.
    pub ends: i64,
}

/// Convert a local deadline within the next day to Unix time. The current
/// offset selects the first occurrence of a repeated hour. If the clocks
/// skip over the deadline, the window closes at the jump itself.
fn local_deadline<F: Fn(i64) -> i64>(time: &Time<'_, F>, off: i64, left: i64) -> i64 {
    let mut end = time.now.saturating_add(left);
    let later = (time.offset)(end);
    if off == later {
        return end;
    }
    let adjusted = end.saturating_add(off.saturating_sub(later));
    if (time.offset)(adjusted) == later {
        return adjusted;
    }
    // Only a stop inside a skipped hour needs to find the transition.
    let mut start = adjusted.max(time.now);
    while end.saturating_sub(start) > 1 {
        let mid = start.midpoint(end);
        if (time.offset)(mid) == off {
            start = mid;
        } else {
            end = mid;
        }
    }
    end
}

impl Budget {
    /// The period now; none outside the window, on a day without a limit,
    /// and while the clock isn't set.
    pub fn period<F: Fn(i64) -> i64>(&self, time: &Time<'_, F>) -> Option<Period> {
        if !time.clock_set {
            return None;
        }
        let now = time.now;
        let off = (time.offset)(now);
        let local = model::local_day(now, off);
        let started = match self.window {
            None => Started::Today,
            Some(window) => window.at(local.day, local.sec)?,
        };
        // the day it started, and that day's last second for one before
        let (weekday, back) = match started {
            Started::Today => (local.day, 0),
            Started::Yesterday => (local.day.saturating_add(6) % 7, local.sec.saturating_add(1)),
        };
        let limit = if weekday >= 5 {
            self.weekend
        } else {
            self.weekday
        }?;
        let left = match self.window {
            Some(window) if window.start != window.stop => {
                window.stop.saturating_sub(local.sec).rem_euclid(86_400)
            }
            _ => 86_400_i64.saturating_sub(local.sec),
        };
        let date_offset = off.saturating_sub(back);
        Some(Period {
            day: model::date_of(now, date_offset),
            day_after: model::date_of(now.saturating_add(86_400), date_offset),
            limit,
            ends: local_deadline(time, off, left),
        })
    }
}

/// What has been used of a period's limit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    /// The period's day.
    pub day: String,
    /// Seconds.
    pub used: i64,
    /// Seconds the parent added.
    pub bonus: i64,
    /// When the running session ends; 0 for none.
    pub session: i64,
    /// Up to when the running session has been counted; 0 for none (or one
    /// from before this was kept).
    pub session_at: i64,
}

impl Usage {
    /// Starts `period` afresh if it is a later one. What is kept from more
    /// than a day after it was counted by a clock that was wrong, and would
    /// be kept until that day comes: it goes too.
    pub fn roll(&mut self, period: &Period) {
        let (later, far_ahead) = (self.day < period.day, self.day > period.day_after);
        if later || far_ahead {
            *self = Self {
                day: period.day.clone(),
                ..Self::default()
            };
        }
    }

    /// Forgets what was used of `period`, a running session apart.
    pub fn reset(&mut self, period: &Period) {
        *self = Self {
            day: period.day.clone(),
            session: self.session,
            session_at: self.session_at,
            ..Self::default()
        };
    }

    /// Counts a running session up to `now`, to its end and no further, and
    /// forgets one that is over.
    pub fn settle(&mut self, now: i64, limit: i64) {
        if self.session > 0 {
            let until = now.min(self.session);
            self.count(until.saturating_sub(self.session_at).max(0), limit);
            self.session_at = until;
        }
        if self.session <= now {
            (self.session, self.session_at) = (0, 0);
        }
    }

    /// Adds `seconds` to a `limit`: all of them time gained, also where
    /// more was used than the limit is now.
    pub fn give(&mut self, seconds: i64, limit: i64) {
        self.bonus = self
            .bonus
            .max(self.used.saturating_sub(limit))
            .saturating_add(seconds);
    }

    pub fn left(&self, limit: i64) -> i64 {
        limit
            .saturating_add(self.bonus)
            .saturating_sub(self.used)
            .max(0)
    }

    /// Counts `seconds` of use, to the `limit` and no further, so that time
    /// added is time gained. What was used of a longer one stays used.
    pub fn count(&mut self, seconds: i64, limit: i64) {
        let most = limit.saturating_add(self.bonus);
        self.used = self.used.saturating_add(seconds).min(most).max(self.used);
    }
}

/// Where a limit stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Standing {
    pub limit: i64,
    pub used: i64,
    pub left: i64,
    /// Whether what it takes away is taken now.
    pub blocks: bool,
    /// When it is expected to be, if time is running.
    pub ends_at: Option<i64>,
    /// When the period is over.
    pub period_ends: i64,
    /// Whether time is counted by sessions.
    pub sessions: bool,
    /// Whether what goes is the internet, not apps.
    pub internet: bool,
}

/// [`Standing`] of `usage` in `period`. `active` says whether the devices
/// are in use, and `uncounted` how many seconds ago use was last counted.
pub fn standing(
    budget: &Budget,
    period: &Period,
    usage: &Usage,
    active: bool,
    uncounted: i64,
    now: i64,
) -> Standing {
    let left = usage.left(period.limit);
    let session = usage.session > now;
    let blocks = left == 0 || (budget.count == Count::Session && !session);
    let running = match budget.count {
        Count::Active => active,
        Count::Session => session,
    };
    let ends_at = (!blocks && running).then(|| match budget.count {
        Count::Active => {
            let spent = now.saturating_sub(uncounted).saturating_add(left);
            // to the tick, so that it doesn't move with every one
            spent
                .saturating_sub(spent.rem_euclid(TICK_S))
                .max(now.saturating_add(1))
        }
        Count::Session => {
            let counted = if usage.session_at > 0 {
                usage.session_at
            } else {
                now
            };
            counted
                .saturating_add(left)
                .min(usage.session)
                .max(now.saturating_add(1))
        }
    });
    Standing {
        limit: period.limit,
        used: usage.used,
        left,
        blocks,
        // A reset first means there is no impending block for DNS to prepare for.
        ends_at: ends_at.filter(|&at| at < period.ends),
        period_ends: period.ends,
        sessions: budget.count == Count::Session,
        internet: budget.then == Then::Internet,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use super::*;

    /// Monday 2026-01-05 00:00 UTC.
    const MONDAY: i64 = 1_767_571_200;
    const HOUR: i64 = 3600;
    const DAY: i64 = 24 * HOUR;

    fn budget(options: &str) -> Budget {
        let m = Package::parse(
            "milkflint",
            &format!("config devctl_budget 'b'\n\toption target 'devctl_kid1'\n{options}"),
        )
        .unwrap();
        budgets(Some(&m), &Catalog::default()).pop().unwrap()
    }

    fn utc(_: i64) -> i64 {
        0
    }

    fn time(now: i64) -> Time<'static, fn(i64) -> i64> {
        const UTC: fn(i64) -> i64 = utc;
        Time {
            now,
            offset: &UTC,
            clock_set: true,
        }
    }

    #[test]
    fn a_limit_that_cannot_be_read_or_takes_nothing_is_left_out() {
        for options in [
            "",
            "\toption weekday_mins '-1'\n",
            "\toption weekday_mins '1441'\n",
            "\toption weekday_mins '60'\n\toption then 'apps'\n",
            "\toption weekday_mins '60'\n\toption start_time '9'\n",
        ] {
            let m = Package::parse(
                "milkflint",
                &format!("config devctl_budget 'b'\n\toption target 'devctl_kid1'\n{options}"),
            )
            .unwrap();
            assert_eq!(budgets(Some(&m), &Catalog::default()), [], "{options}");
        }
    }

    #[test]
    fn a_day_has_its_limit_and_a_weekend_another_or_none() {
        let both = budget("\toption weekday_mins '60'\n\toption weekend_mins '120'\n");
        let monday = both.period(&time(MONDAY + HOUR)).unwrap();
        assert_eq!(
            (monday.day.as_str(), monday.limit, monday.ends),
            ("2026-01-05", 3600, MONDAY + DAY)
        );
        assert_eq!(both.period(&time(MONDAY + 5 * DAY)).unwrap().limit, 7200);
        let weekdays = budget("\toption weekday_mins '60'\n");
        assert_eq!(weekdays.period(&time(MONDAY + 6 * DAY)), None);
    }

    #[test]
    fn a_window_past_midnight_is_one_period_of_the_day_it_started() {
        let night = budget(
            "\toption weekday_mins '30'\n\toption start_time '20:00'\n\toption stop_time '01:00'\n",
        );
        assert_eq!(night.period(&time(MONDAY + 19 * HOUR)), None);
        let evening = night.period(&time(MONDAY + 20 * HOUR)).unwrap();
        let after = night.period(&time(MONDAY + DAY + 1800)).unwrap();
        assert_eq!(evening.day, "2026-01-05");
        assert_eq!(after.day, "2026-01-05");
        assert_eq!(
            (evening.ends, after.ends),
            (MONDAY + DAY + HOUR, MONDAY + DAY + HOUR)
        );
        // Friday's night keeps Friday's limit on Saturday morning
        assert_eq!(
            night.period(&time(MONDAY + 5 * DAY + 1800)).unwrap().limit,
            1800
        );
    }

    #[test]
    fn the_local_midnight_can_be_23_or_25_hours_away() {
        let daily = budget("\toption weekend_mins '30'\n");
        let sunday = MONDAY + 6 * DAY;
        for (before, after) in [(0, HOUR), (HOUR, 0)] {
            let offset = |t| if t < sunday + HOUR { before } else { after };
            let at = |now| {
                daily
                    .period(&Time {
                        now,
                        offset: &offset,
                        clock_set: true,
                    })
                    .unwrap()
            };
            let start = at(sunday - before);
            let end = sunday + DAY - after;
            assert_eq!(start.ends, end);
            assert_eq!(at(end - 1), start);
            let mut usage = Usage::default();
            usage.roll(&start);
            usage.used = 600;
            usage.roll(&at(sunday + HOUR));
            assert_eq!(usage.used, 600);
        }
    }

    #[test]
    fn a_skipped_stop_closes_at_the_jump_and_a_repeated_stop_uses_the_next_occurrence() {
        let night = budget(
            "\toption weekend_mins '30'\n\toption start_time '21:00'\n\toption stop_time '01:30'\n",
        );
        let sunday = MONDAY + 6 * DAY;
        let change = sunday + HOUR;
        let spring = |t| if t < change { 0 } else { HOUR };
        let autumn = |t| if t < change { HOUR } else { 0 };
        let before = night
            .period(&Time {
                now: sunday - HOUR,
                offset: &spring,
                clock_set: true,
            })
            .unwrap();
        assert_eq!(before.ends, change);
        assert_eq!(
            night.period(&Time {
                now: change,
                offset: &spring,
                clock_set: true
            }),
            None
        );
        let in_autumn = |now| {
            night
                .period(&Time {
                    now,
                    offset: &autumn,
                    clock_set: true,
                })
                .unwrap()
        };
        let first = in_autumn(sunday);
        let next = in_autumn(change);
        assert_eq!(first.day, next.day);
        assert_eq!((first.ends, next.ends), (sunday + 1800, change + 1800));
    }

    #[test]
    fn nothing_is_limited_until_the_clock_is_set() {
        let b = budget("\toption weekday_mins '60'\n");
        let unset = Time {
            clock_set: false,
            ..time(MONDAY)
        };
        assert_eq!(b.period(&unset), None);
    }

    /// The period `b` is in at `now`, for a [`Usage`] of it.
    fn standing_at(b: &Budget, usage: &mut Usage, active: bool, now: i64) -> Standing {
        let period = b.period(&time(now)).unwrap();
        usage.roll(&period);
        standing(b, &period, usage, active, 0, now)
    }

    #[test]
    fn only_a_later_day_starts_afresh() {
        let b = budget("\toption weekday_mins '60'\n\toption weekend_mins '60'\n");
        let on = |day: i64| b.period(&time(MONDAY + day * DAY + HOUR)).unwrap();
        let mut usage = Usage::default();
        usage.roll(&on(1));
        usage.used = 600;
        usage.bonus = 60;
        usage.roll(&on(1));
        // a clock put back a day
        usage.roll(&on(0));
        assert_eq!((usage.day.as_str(), usage.used), ("2026-01-06", 600));
        usage.roll(&on(2));
        assert_eq!(
            usage,
            Usage {
                day: "2026-01-07".to_owned(),
                ..Usage::default()
            }
        );
    }

    #[test]
    fn a_day_a_wrong_clock_counted_is_not_waited_for() {
        let b = budget("\toption weekday_mins '60'\n\toption weekend_mins '60'\n");
        let on = |day: i64| b.period(&time(MONDAY + day * DAY + HOUR)).unwrap();
        let mut usage = Usage::default();
        // set a year ahead once
        usage.roll(&on(365));
        usage.used = 3600;
        usage.roll(&on(0));
        assert_eq!((usage.day.as_str(), usage.used), ("2026-01-05", 0));
        // a month's last day has a day after it as well
        usage.roll(&on(26 + 1));
        usage.used = 600;
        usage.roll(&on(26));
        assert_eq!((usage.day.as_str(), usage.used), ("2026-02-01", 600));
        // a reset is for today, also where the day kept is tomorrow's
        usage.session = 5;
        usage.reset(&on(26));
        assert_eq!(
            usage,
            Usage {
                day: "2026-01-31".to_owned(),
                session: 5,
                ..Usage::default()
            }
        );
        usage.used = 600;
        usage.roll(&on(27));
        assert_eq!(usage.used, 0);
    }

    #[test]
    fn a_limit_runs_out_and_time_added_is_time_gained() {
        let b = budget("\toption weekday_mins '2'\n");
        let now = MONDAY + HOUR;
        let mut usage = Usage::default();
        let at_start = standing_at(&b, &mut usage, true, now);
        assert_eq!((at_start.left, at_start.blocks), (120, false));
        assert_eq!(at_start.ends_at, Some(now + 120));
        // what goes on past the end is not counted
        usage.count(150, 120);
        let spent = standing_at(&b, &mut usage, true, now + 120);
        assert_eq!((spent.used, spent.left, spent.blocks), (120, 0, true));
        assert_eq!(spent.ends_at, None);
        usage.give(900, 120);
        let added = standing_at(&b, &mut usage, false, now + 120);
        assert_eq!(
            (added.left, added.blocks, added.ends_at),
            (900, false, None)
        );
    }

    #[test]
    fn a_limit_lowered_and_put_back_gives_no_time_back() {
        let mut usage = Usage::default();
        let (long, short) = (7200, 1800);
        usage.count(6000, long);
        // a look while it is lower, with use going on
        usage.count(30, short);
        assert_eq!((usage.used, usage.left(short)), (6000, 0));
        assert_eq!(usage.left(long), 1200);
        // time added to the lower one is still time gained
        usage.give(900, short);
        assert_eq!(usage.left(short), 900);
        usage.give(900, short);
        assert_eq!(usage.left(short), 1800);
    }

    #[test]
    fn when_it_runs_out_stays_put_while_it_runs() {
        let b = budget("\toption weekday_mins '5'\n");
        let mut usage = Usage::default();
        let first = standing_at(&b, &mut usage, true, MONDAY + 100);
        usage.count(30, 300);
        let next = standing_at(&b, &mut usage, true, MONDAY + 130);
        assert_eq!(first.ends_at, next.ends_at);
        // a look in between, with 20 seconds not counted yet
        let period = b.period(&time(MONDAY + 150)).unwrap();
        let between = standing(&b, &period, &usage, true, 20, MONDAY + 150);
        assert_eq!(between.ends_at, next.ends_at);
        // and never in the past
        usage.used = 290;
        let late = standing(&b, &period, &usage, true, 20, MONDAY + 151);
        assert_eq!((late.blocks, late.ends_at), (false, Some(MONDAY + 152)));
    }

    #[test]
    fn nothing_is_had_without_a_session() {
        let b = budget("\toption weekday_mins '10'\n\toption count 'session'\n");
        let now = MONDAY + HOUR;
        let mut usage = Usage::default();
        assert!(standing_at(&b, &mut usage, true, now).blocks);
        usage.session = now + 60;
        let running = standing_at(&b, &mut usage, false, now);
        assert_eq!((running.blocks, running.ends_at), (false, Some(now + 60)));
        assert!(standing_at(&b, &mut usage, true, now + 90).blocks);
    }
}
