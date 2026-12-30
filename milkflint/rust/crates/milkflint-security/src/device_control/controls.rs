//! What a person or a network is kept from, and when: apps blocked always or
//! at set times, and the overrides of the card that end by themselves.
//!
//! Windows are read on the router's clock, so until the clock is set (no
//! battery keeps it through a power cut) none applies; what is blocked
//! always, and the overrides, do.

use std::cmp::Ordering;

use milkflint_sys::uci::{Package, Section, values};

use super::model::{self, State, Weekdays};
use crate::apps::{Catalog, Kept};

/// The section type of an app rule.
const APPS_RULE: &str = "devctl_apps";
/// How long ahead of a block its apps' answers are kept short.
const SOON_S: i64 = 600;

/// The time of day something applies, on the days its start falls on: the
/// morning after, too, for one that runs past midnight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    /// Seconds of the day.
    pub start: i64,
    pub stop: i64,
    /// Monday first.
    pub days: [bool; 7],
}

impl Window {
    /// From a section's `start_time`, `stop_time` and `weekdays`, read as
    /// the firewall's rules are: `None` without times.
    ///
    /// # Errors
    /// Times or days that can't be read.
    pub fn read(section: &Section) -> Result<Option<Self>, Unreadable> {
        let time = |option| section.get_str(option).map(seconds);
        let (start, stop) = match (time("start_time"), time("stop_time")) {
            (None, None) => return Ok(None),
            (Some(Some(start)), Some(Some(stop))) => (start, stop),
            _ => return Err(Unreadable),
        };
        let days = match model::parse_weekdays(section.get("weekdays")) {
            Weekdays::None => [true; 7],
            Weekdays::Bad => return Err(Unreadable),
            Weekdays::Set { days, invert } => {
                std::array::from_fn(|day| days.contains(&day) != invert)
            }
        };
        Ok(Some(Self { start, stop, days }))
    }

    fn on(&self, day: usize) -> bool {
        self.days.get(day % 7).copied().unwrap_or(false)
    }

    /// Whether it applies on `day` (0 = Monday) at `sec`, and if so whether
    /// it started the day before.
    pub fn at(&self, day: usize, sec: i64) -> Option<Started> {
        let today = |yes: bool| (yes && self.on(day)).then_some(Started::Today);
        match self.start.cmp(&self.stop) {
            Ordering::Less => today(self.start <= sec && sec < self.stop),
            Ordering::Greater => today(sec >= self.start).or_else(|| {
                (sec < self.stop && self.on(day.saturating_add(6))).then_some(Started::Yesterday)
            }),
            Ordering::Equal => today(true),
        }
    }
}

/// A section whose times can't be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unreadable;

/// The day the window now open began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Started {
    Today,
    Yesterday,
}

/// A time as seconds of the day: whole ones, and none before midnight.
fn seconds(text: &str) -> Option<i64> {
    model::parse_seconds(Some(text))
        .and_then(model::whole)
        .filter(|s| *s >= 0)
}

/// Apps blocked for one target, always or in a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppRule<'a> {
    /// `devctl_xxxx` or `net_<network>`.
    pub target: &'a str,
    pub apps: u64,
    pub window: Option<Window>,
}

/// The app rules of `/etc/config/milkflint`. One whose times can't be read
/// is left out, as fw4 leaves out such a rule.
pub fn app_rules<'a>(milkflint: Option<&'a Package>, catalog: &Catalog) -> Vec<AppRule<'a>> {
    milkflint
        .into_iter()
        .flat_map(|m| m.of_type(APPS_RULE))
        .filter_map(|(_, s)| {
            Some(AppRule {
                target: s.get_str("target")?,
                apps: catalog.bits(&values(s.get("app"))),
                window: Window::read(s).ok()?,
            })
        })
        .filter(|rule| rule.apps != 0)
        .collect()
}

/// The local time the rules are read at.
#[derive(Debug, Clone, Copy)]
pub struct Time<'a, F: Fn(i64) -> i64> {
    pub now: i64,
    /// The offset east of UTC at a Unix time.
    pub offset: &'a F,
    /// Whether the clock has been set since the router started.
    pub clock_set: bool,
}

impl<F: Fn(i64) -> i64> Time<'_, F> {
    pub fn local(&self, t: i64) -> model::LocalDay {
        model::local_day(t, (self.offset)(t))
    }
}

/// What one target is kept from, apart from its schedules: what a time
/// limit that ran out takes away.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Spent {
    pub apps: u64,
    /// When it is expected to run out, if it is running.
    pub ends_at: Option<i64>,
}

/// The apps `target` is kept from at `t`: its rules', the card's "block
/// now" and a spent time limit's, less the card's "allow".
fn blocked_at<F: Fn(i64) -> i64>(
    target: &str,
    rules: &[AppRule<'_>],
    state: &State,
    catalog: &Catalog,
    spent: Spent,
    time: &Time<'_, F>,
    t: i64,
) -> u64 {
    let local = time.local(t);
    let scheduled = rules
        .iter()
        .filter(|r| r.target == target)
        .filter(|r| {
            r.window
                .is_none_or(|w| time.clock_set && w.at(local.day, local.sec).is_some())
        })
        .fold(0, |apps, r| apps | r.apps);
    let manual = state
        .block
        .get(target)
        .filter(|o| o.until == 0 || o.until > t)
        .map_or(0, |o| catalog.bits(&o.apps));
    let timed_out = match spent.ends_at {
        Some(at) if t < at => 0,
        _ => spent.apps,
    };
    (scheduled | manual | timed_out) & !allowed_at(target, state, catalog, t)
}

/// The apps the card lets `target` have at `t`.
fn allowed_at(target: &str, state: &State, catalog: &Catalog, t: i64) -> u64 {
    state
        .allow
        .get(target)
        .filter(|o| o.until > t)
        .map_or(0, |o| {
            if o.apps.is_empty() {
                u64::MAX
            } else {
                catalog.bits(&o.apps)
            }
        })
}

/// What `target` is kept from at the time given, and what is about to be
/// added to that. A rule's times are whole minutes, so each minute ahead is
/// looked at, and each override's end.
///
/// `networks` are the apps some network is kept from. What the card lets a
/// person have of them is said too, as only the filter knows which network
/// a device is on; and they are about to be blocked when that ends.
pub fn blocked<F: Fn(i64) -> i64>(
    target: &str,
    rules: &[AppRule<'_>],
    state: &State,
    catalog: &Catalog,
    spent: Spent,
    networks: u64,
    time: &Time<'_, F>,
) -> Kept {
    // a limit that has yet to run out blocks nothing now
    let at = |t| blocked_at(target, rules, state, catalog, spent, time, t);
    let let_have = |t| allowed_at(target, state, catalog, t) & networks;
    let apps = at(time.now);
    let allowed = let_have(time.now);
    let next_minute = time
        .now
        .saturating_sub(time.now.rem_euclid(60))
        .saturating_add(60);
    let mut ahead: Vec<i64> = (0..SOON_S / 60)
        .map(|k| next_minute.saturating_add(k.saturating_mul(60)))
        .chain(state.allow.get(target).map(|o| o.until))
        .chain(spent.ends_at)
        .filter(|&t| t > time.now && t <= time.now.saturating_add(SOON_S))
        .collect();
    ahead.sort_unstable();
    let (soon_at, soon) = ahead
        .into_iter()
        .map(|t| (t, (at(t) & !apps) | (allowed & !let_have(t))))
        .find(|&(_, soon)| soon != 0)
        .unwrap_or_default();
    Kept {
        apps,
        allowed,
        soon,
        soon_at,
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

    const CATALOG: &str = r#"{"apps":[
        {"id":"clips","name":"Clips","category":"video","domains":["clips.example"]},
        {"id":"chat","name":"Chat","category":"social","domains":["chat.example"]}
    ]}"#;

    fn package(text: &str) -> Package {
        Package::parse("milkflint", text).unwrap()
    }

    fn window(start: &str, stop: &str, days: &str) -> Option<Window> {
        let m = package(&format!(
            "config devctl_apps 'r'\n\toption start_time '{start}'\n\
             \toption stop_time '{stop}'\n\toption weekdays '{days}'\n"
        ));
        let section = m.section("r")?;
        Window::read(section).ok().flatten()
    }

    #[test]
    fn a_window_past_midnight_belongs_to_the_day_it_starts() {
        let fri = window("21:00", "07:00", "fri").unwrap();
        assert_eq!(fri.at(4, 21 * HOUR), Some(Started::Today));
        assert_eq!(fri.at(5, 7 * HOUR - 1), Some(Started::Yesterday));
        assert_eq!(fri.at(5, 7 * HOUR), None);
        // not the morning before, nor the next evening
        assert_eq!(fri.at(4, 6 * HOUR), None);
        assert_eq!(fri.at(5, 22 * HOUR), None);
        // Sunday's night ends on Monday
        let sun = window("21:00", "07:00", "sun").unwrap();
        assert_eq!(sun.at(0, HOUR), Some(Started::Yesterday));
        let daytime = window("9:00", "17:30", "mon tue").unwrap();
        assert_eq!(daytime.at(1, 9 * HOUR), Some(Started::Today));
        assert_eq!(daytime.at(1, 17 * HOUR + 1800), None);
        assert_eq!(daytime.at(2, 12 * HOUR), None);
        // no days is every day, the same time twice all of it
        let always = window("00:00", "00:00", "").unwrap();
        assert_eq!(always.at(6, 12 * HOUR), Some(Started::Today));
    }

    #[test]
    fn times_that_cannot_be_read_leave_the_rule_out() {
        for text in [
            "\toption start_time '21:00'\n",
            "\toption start_time '24:00'\n\toption stop_time '07:00'\n",
            "\toption start_time 'late'\n\toption stop_time '07:00'\n",
            "\toption start_time '21:00'\n\toption stop_time '07:00'\n\toption weekdays 'someday'\n",
        ] {
            let m = package(&format!(
                "config devctl_apps 'r'\n\toption target 'devctl_kid1'\n\tlist app 'clips'\n{text}"
            ));
            assert_eq!(app_rules(Some(&m), &Catalog::parse(CATALOG)), [], "{text}");
        }
        // and so does one with no app there is
        let m = package("config devctl_apps 'r'\n\toption target 'net_lan'\n\tlist app 'gone'\n");
        assert_eq!(app_rules(Some(&m), &Catalog::parse(CATALOG)), []);
    }

    const RULES: &str = "config devctl_apps 'a'\n\toption target 'devctl_kid1'\n\tlist app 'chat'\n\
        config devctl_apps 'b'\n\toption target 'devctl_kid1'\n\tlist app 'clips'\n\
        \toption start_time '21:00'\n\toption stop_time '07:00'\n";

    /// [`blocked`] for the kid under [`RULES`] at `now`.
    fn at(now: i64, state: &State, spent: Spent, offset: &dyn Fn(i64) -> i64) -> Kept {
        let m = package(RULES);
        let catalog = Catalog::parse(CATALOG);
        let rules = app_rules(Some(&m), &catalog);
        let time = Time {
            now,
            offset: &offset,
            clock_set: true,
        };
        blocked("devctl_kid1", &rules, state, &catalog, spent, 0, &time)
    }

    fn utc(_: i64) -> i64 {
        0
    }

    fn over(apps: &[&str], until: i64) -> model::Override {
        model::Override {
            apps: apps.iter().map(|&a| a.to_owned()).collect(),
            until,
        }
    }

    const CLIPS: u64 = 1;
    const CHAT: u64 = 2;

    #[test]
    fn what_is_blocked_is_rules_and_the_card_less_what_is_allowed() {
        let noon = MONDAY + 12 * HOUR;
        let mut state = State::default();
        assert_eq!(at(noon, &state, Spent::default(), &utc).apps, CHAT);
        assert_eq!(
            at(MONDAY + 22 * HOUR, &state, Spent::default(), &utc).apps,
            CHAT | CLIPS
        );
        let _ = state
            .block
            .insert("devctl_kid1".to_owned(), over(&["clips"], 0));
        assert_eq!(at(noon, &state, Spent::default(), &utc).apps, CHAT | CLIPS);
        // an override whose time has passed no longer counts
        let _ = state
            .block
            .insert("devctl_kid1".to_owned(), over(&["clips"], noon));
        assert_eq!(at(noon, &state, Spent::default(), &utc).apps, CHAT);
        let _ = state
            .allow
            .insert("devctl_kid1".to_owned(), over(&["chat"], noon + HOUR));
        assert_eq!(at(noon, &state, Spent::default(), &utc).apps, 0);
        let _ = state
            .allow
            .insert("devctl_kid1".to_owned(), over(&[], noon + HOUR));
        let spent = Spent {
            apps: CLIPS,
            ends_at: None,
        };
        assert_eq!(at(noon, &state, spent, &utc).apps, 0);
        // once it is over, the rules and the spent limit are back
        assert_eq!(at(noon + HOUR, &state, spent, &utc).apps, CHAT | CLIPS);
    }

    #[test]
    fn a_window_waits_for_the_clock_and_what_is_always_blocked_does_not() {
        let m = package(RULES);
        let catalog = Catalog::parse(CATALOG);
        let rules = app_rules(Some(&m), &catalog);
        let time = Time {
            now: MONDAY + 22 * HOUR,
            offset: &utc,
            clock_set: false,
        };
        let found = blocked(
            "devctl_kid1",
            &rules,
            &State::default(),
            &catalog,
            Spent::default(),
            0,
            &time,
        );
        assert_eq!(found.apps, CHAT);
    }

    #[test]
    fn what_is_coming_is_known_ten_minutes_ahead() {
        let start = MONDAY + 21 * HOUR;
        let none = State::default();
        let early = at(start - 660, &none, Spent::default(), &utc);
        assert_eq!((early.soon, early.soon_at), (0, 0));
        let near = at(start - 599, &none, Spent::default(), &utc);
        assert_eq!((near.soon, near.soon_at), (CLIPS, start));
        assert_eq!(at(start, &none, Spent::default(), &utc).soon, 0);
        // an allow that ends brings its apps back
        let mut state = State::default();
        let _ = state
            .allow
            .insert("devctl_kid1".to_owned(), over(&[], start - 4000));
        let back = at(start - 4100, &state, Spent::default(), &utc);
        assert_eq!((back.soon, back.soon_at), (CHAT, start - 4000));
        // a limit about to run out
        let spent = Spent {
            apps: CLIPS,
            ends_at: Some(MONDAY + HOUR * 12 + 90),
        };
        let found = at(MONDAY + 12 * HOUR, &none, spent, &utc);
        assert_eq!(
            (found.apps, found.soon, found.soon_at),
            (CHAT, CLIPS, MONDAY + HOUR * 12 + 90)
        );
    }

    #[test]
    fn an_allow_lifts_what_a_network_is_kept_from_until_it_ends() {
        let noon = MONDAY + 12 * HOUR;
        let catalog = Catalog::parse(CATALOG);
        let let_have = |state: &State, networks| {
            let time = Time {
                now: noon,
                offset: &utc,
                clock_set: true,
            };
            blocked(
                "devctl_kid1",
                &[],
                state,
                &catalog,
                Spent::default(),
                networks,
                &time,
            )
        };
        let mut state = State::default();
        assert_eq!(let_have(&state, CLIPS), Kept::default());
        // every app: those of them a network is kept from
        let _ = state
            .allow
            .insert("devctl_kid1".to_owned(), over(&[], noon + HOUR));
        assert_eq!(
            let_have(&state, CLIPS),
            Kept {
                allowed: CLIPS,
                ..Kept::default()
            }
        );
        assert_eq!(let_have(&state, 0), Kept::default());
        // one that no network is kept from says nothing
        let _ = state
            .allow
            .insert("devctl_kid1".to_owned(), over(&["chat"], noon + HOUR));
        assert_eq!(let_have(&state, CLIPS), Kept::default());
        // and when it is about to end, the network's block is about to begin
        let _ = state
            .allow
            .insert("devctl_kid1".to_owned(), over(&["clips"], noon + 90));
        assert_eq!(
            let_have(&state, CLIPS | CHAT),
            Kept {
                apps: 0,
                allowed: CLIPS,
                soon: CLIPS,
                soon_at: noon + 90,
            }
        );
    }

    #[test]
    fn days_are_read_as_the_firewalls_rules_are() {
        let but_sunday = window("09:00", "10:00", "!sun").unwrap();
        assert_eq!(but_sunday.days, [true, true, true, true, true, true, false]);
        let whole_names = window("9", "10:30", "Monday tuesday").unwrap();
        assert_eq!(
            (whole_names.start, whole_names.stop),
            (9 * HOUR, 10 * HOUR + 1800)
        );
        assert_eq!(whole_names.days.iter().filter(|on| **on).count(), 2);
        // nor is there a time before midnight or in half a second
        assert_eq!(window("-1:00", "10:00", ""), None);
        assert_eq!(window("9:00:0.5", "10:00", ""), None);
    }

    #[test]
    fn a_window_in_the_hour_the_clocks_skip_starts_when_they_do() {
        // forward an hour at 01:00: 01:00 to 02:00 is never on the clock
        let change = MONDAY + DAY + HOUR;
        let offset = move |t| if t < change { 0 } else { HOUR };
        let m = package(
            "config devctl_apps 'b'\n\toption target 'devctl_kid1'\n\tlist app 'clips'\n\
             \toption start_time '01:30'\n\toption stop_time '03:00'\n",
        );
        let catalog = Catalog::parse(CATALOG);
        let rules = app_rules(Some(&m), &catalog);
        let found = |now| {
            let time = Time {
                now,
                offset: &offset,
                clock_set: true,
            };
            blocked(
                "devctl_kid1",
                &rules,
                &State::default(),
                &catalog,
                Spent::default(),
                0,
                &time,
            )
        };
        let before = found(change - 300);
        assert_eq!(
            (before.apps, before.soon, before.soon_at),
            (0, CLIPS, change)
        );
        assert_eq!(found(change).apps, CLIPS);
        // 03:00 on the new clock is an hour sooner
        assert_eq!(found(MONDAY + DAY + 2 * HOUR).apps, 0);
    }

    #[test]
    fn a_midnight_is_nothing_to_a_window_across_it() {
        let none = State::default();
        let midnight = MONDAY + DAY;
        for t in [midnight - 1, midnight, midnight + 1] {
            let found = at(t, &none, Spent::default(), &utc);
            assert_eq!((found.apps, found.soon), (CHAT | CLIPS, 0), "{t}");
        }
    }
}
