//! The recorder against simple models of what it should hold.

#![expect(
    clippy::arithmetic_side_effects,
    reason = "the tests count and add up what they recorded themselves"
)]

use core::time::Duration;
use std::collections::BTreeMap;
use std::format;
use std::string::String;
use std::vec::Vec;

use proptest::prelude::*;

use crate::top::Table;
use crate::{
    CAP_BYTES, DEVICE_SLOTS, Entry, FIVE_MINUTES, Keep, Levels, Lookup, NAME_SLOTS, Outcome,
    RECENT, Stats, Top, Totals,
};

const ALL: Levels = Levels {
    hourly: Keep::On,
    names: Keep::On,
    recent: Keep::On,
};
const NONE: Levels = Levels {
    hourly: Keep::Off,
    names: Keep::Off,
    recent: Keep::Off,
};

const HOUR: u64 = 3600;
const FIVE: u64 = 300;

fn device(last: u8) -> [u8; 16] {
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 192, 168, 1, last]
}

/// A lookup at `secs` seconds, with everything else as usual.
fn lookup(secs: u64, name: &str, outcome: Outcome) -> Lookup<'_> {
    Lookup {
        at: Duration::from_secs(secs),
        device: device(10),
        name: name.as_bytes(),
        kind: 1,
        outcome,
        lists: 0,
        took: Duration::from_micros(300),
        profile: 0,
    }
}

/// A top list at `now`, its two generations added up: key, count, the
/// second count.
fn top(stats: &Stats, which: Top, now_secs: u64) -> BTreeMap<Vec<u8>, (u32, u32)> {
    let mut added = BTreeMap::new();
    for entry in stats.top(which, Duration::from_secs(now_secs)) {
        let line: &mut (u32, u32) = added.entry(entry.key.to_vec()).or_default();
        line.0 += entry.count;
        line.1 += entry.extra;
    }
    added
}

/// The five minutes at `now`: each one's number, lookups and blocks.
fn five(stats: &Stats, now_secs: u64) -> Vec<(u64, u32, u32)> {
    stats
        .five_minutes(Duration::from_secs(now_secs))
        .map(|slot| (slot.number, slot.asked, slot.blocked))
        .collect()
}

fn names(stats: &Stats, which: Top, now_secs: u64) -> Vec<(String, u32)> {
    top(stats, which, now_secs)
        .into_iter()
        .map(|(key, (count, _))| (String::from_utf8(key).unwrap(), count))
        .collect()
}

#[test]
fn off_means_no_memory_and_nothing_kept() {
    let mut stats = Stats::new(NONE, 7);
    assert_eq!(stats.heap_bytes(), 0);
    for second in 0..1000 {
        stats.record(&lookup(second, "ads.example.com", Outcome::Blocked));
        stats.record(&lookup(second, "example.org", Outcome::Forwarded));
    }
    // the two totals stay: they hold no name and no device
    assert_eq!(
        stats.totals(),
        Totals {
            asked: 2000,
            blocked: 1000
        }
    );
    assert_eq!(stats.heap_bytes(), 0);
    assert_eq!(stats.hours(Duration::from_secs(999)).count(), 0);
    assert_eq!(five(&stats, 999), []);
    assert_eq!(
        stats
            .top(Top::BlockedNames, Duration::from_secs(999))
            .count(),
        0
    );
    assert_eq!(stats.top(Top::Devices, Duration::from_secs(999)).count(), 0);
    assert_eq!(stats.recent().count(), 0);
    assert_eq!(stats.levels(), NONE);
    // with nothing kept, there is nothing to forget
    let before = stats.totals();
    stats.clear();
    assert_eq!((stats.totals(), stats.heap_bytes()), (before, 0));
}

#[test]
#[cfg_attr(
    miri,
    ignore = "thousands of lookups recorded: minutes under an interpreter, and the same code as the tests beside it"
)]
fn everything_on_stays_under_the_cap_whatever_is_recorded() {
    let mut stats = Stats::new(ALL, 7);
    let at_start = stats.heap_bytes();
    assert!(at_start <= CAP_BYTES, "{at_start} bytes");
    assert!(
        at_start > CAP_BYTES / 8,
        "{at_start} bytes: is everything there?"
    );
    // a flood of names nobody asked twice, from as many devices, over days
    for number in 0..60_000_u32 {
        let name = format!(
            "{}-{number}.flood.example",
            "x".repeat(usize::try_from(number % 200).unwrap())
        );
        let mut asked = lookup(u64::from(number) * 7, &name, Outcome::Blocked);
        asked.device = [
            number.to_le_bytes()[0],
            number.to_le_bytes()[1],
            number.to_le_bytes()[2],
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            1,
        ];
        asked.lists = u64::MAX;
        stats.record(&asked);
    }
    assert_eq!(
        stats.heap_bytes(),
        at_start,
        "the memory is what it was at the start"
    );
    assert_eq!(stats.totals().asked, 60_000);
    let now = 60_000 * 7;
    assert!(
        stats
            .top(Top::BlockedNames, Duration::from_secs(now))
            .count()
            <= 2 * NAME_SLOTS
    );
    assert!(stats.top(Top::Devices, Duration::from_secs(now)).count() <= 2 * DEVICE_SLOTS);
    assert!(stats.recent().count() <= RECENT);
    assert!(stats.hours(Duration::from_secs(now)).count() <= 24);
    assert_eq!(
        five(&stats, now).len(),
        usize::try_from(FIVE_MINUTES).unwrap()
    );
}

#[test]
fn an_hour_counts_what_became_of_each_lookup() {
    let mut stats = Stats::new(ALL, 7);
    let outcomes = [
        (Outcome::Blocked, 3),
        (Outcome::Observed, 2),
        (Outcome::Allowed, 1),
        (Outcome::Forwarded, 5),
        (Outcome::Paused, 1),
        (Outcome::Failed, 2),
        (Outcome::Special, 1),
    ];
    for (outcome, times) in outcomes {
        for _ in 0..times {
            let mut asked = lookup(100, "name.example", outcome);
            asked.lists = 0b101;
            stats.record(&asked);
        }
    }
    let hours: Vec<_> = stats.hours(Duration::from_secs(200)).collect();
    let [hour] = hours.as_slice() else {
        panic!("one hour, not {}", hours.len())
    };
    assert_eq!(
        (
            hour.number,
            hour.asked,
            hour.blocked,
            hour.forwarded,
            hour.failed
        ),
        (0, 15, 3, 9, 2)
    );
    // every answer but the two that never came is in the first bucket
    assert_eq!(hour.took[0], 13);
    assert_eq!(hour.took.iter().sum::<u32>(), 13);
    // the lists of what was blocked or would have been, and of nothing else
    assert_eq!(
        (
            hour.by_list[0],
            hour.by_list[1],
            hour.by_list[2],
            hour.by_list[63]
        ),
        (5, 0, 5, 0)
    );
    assert_eq!(
        stats.totals(),
        Totals {
            asked: 15,
            blocked: 3
        }
    );
}

#[test]
fn time_to_answer_falls_into_its_bucket() {
    let mut stats = Stats::new(ALL, 7);
    let cases = [
        (0, 0),
        (999, 0),
        (1_000, 1),
        (1_999, 1),
        (2_000, 2),
        (4_999, 2),
        (9_999, 3),
        (19_999, 4),
        (49_999, 5),
        (99_999, 6),
        (199_999, 7),
        (499_999, 8),
        (999_999, 9),
        (1_999_999, 10),
        (2_000_000, 11),
        (60_000_000, 11),
    ];
    let mut expected = [0_u32; 12];
    for (micros, bucket) in cases {
        let mut asked = lookup(5, "name.example", Outcome::Forwarded);
        asked.took = Duration::from_micros(micros);
        stats.record(&asked);
        expected[bucket] += 1;
    }
    let mut slowest = lookup(5, "name.example", Outcome::Forwarded);
    slowest.took = Duration::MAX;
    stats.record(&slowest);
    expected[11] += 1;
    assert_eq!(
        stats.hours(Duration::from_secs(5)).next().unwrap().took,
        expected
    );
}

#[test]
fn a_day_of_hours_and_no_more() {
    let mut stats = Stats::new(ALL, 7);
    // one lookup in hour 0, two in hour 1, ... , but none in hour 5
    for hour in (0..30_u64).filter(|hour| *hour != 5) {
        for _ in 0..=hour {
            stats.record(&lookup(
                hour * HOUR + 10,
                "name.example",
                Outcome::Forwarded,
            ));
        }
    }
    let seen = |now_secs: u64| -> Vec<(u64, u32)> {
        stats
            .hours(Duration::from_secs(now_secs))
            .map(|hour| (hour.number, hour.asked))
            .collect()
    };
    // at hour 29: hours 6 to 29, oldest first; hour 5 had nothing, and
    // the hours before it were written over a day later
    let expected: Vec<(u64, u32)> = (6..30)
        .map(|hour| (hour, u32::try_from(hour).unwrap() + 1))
        .collect();
    assert_eq!(seen(29 * HOUR + 3599), expected);
    // an hour later, with nothing new, the oldest of them is out of the day
    assert_eq!(seen(30 * HOUR).first(), Some(&(7, 8)));
    assert_eq!(seen(30 * HOUR).len(), 23);
    // and two days on there is nothing to show
    assert_eq!(seen(80 * HOUR), []);
}

#[test]
fn five_minutes_from_the_start_each_its_lookups_and_blocks() {
    let mut stats = Stats::new(ALL, 7);
    // nothing asked yet: the first five minutes, with nothing in them
    assert_eq!(five(&stats, 0), [(0, 0, 0)]);
    stats.record(&lookup(10, "ads.example.com", Outcome::Blocked));
    stats.record(&lookup(299, "example.org", Outcome::Forwarded));
    // observed is not blocked, as in the hours and the totals
    stats.record(&lookup(FIVE, "ads.example.com", Outcome::Observed));
    stats.record(&lookup(FIVE + 1, "ads.example.com", Outcome::Blocked));
    assert_eq!(five(&stats, 299), [(0, 2, 1)]);
    // every five minutes since the start, those with nothing included
    assert_eq!(
        five(&stats, 3 * FIVE + 7),
        [(0, 2, 1), (1, 2, 1), (2, 0, 0), (3, 0, 0)]
    );
    // the same counts as the hour they are in
    let hour = stats.hours(Duration::from_secs(3 * FIVE)).next().unwrap();
    assert_eq!((hour.asked, hour.blocked), (4, 2));
}

#[test]
fn a_day_of_five_minutes_and_no_more() {
    let mut stats = Stats::new(ALL, 7);
    // a lookup in each five minutes of the first day and a half
    for number in 0..(FIVE_MINUTES * 3 / 2) {
        stats.record(&lookup(number * FIVE + 1, "name.example", Outcome::Blocked));
    }
    let newest = FIVE_MINUTES * 3 / 2 - 1;
    let full = five(&stats, newest * FIVE);
    assert_eq!(full.len(), usize::try_from(FIVE_MINUTES).unwrap());
    assert_eq!(full.first(), Some(&(newest + 1 - FIVE_MINUTES, 1, 1)));
    assert!(full.iter().all(|(_, asked, _)| *asked == 1));
    // two hours with nothing asked: they read as nothing, and the oldest
    // have gone out of the day
    let later = (newest + 24) * FIVE;
    let idle = five(&stats, later);
    assert_eq!(idle.first().unwrap().0, newest + 24 + 1 - FIVE_MINUTES);
    assert!(idle.iter().rev().take(24).all(|(_, asked, _)| *asked == 0));
    // a lookup after that idle while: the slots it passed hold nothing
    // of a day before
    stats.record(&lookup(later + 1, "name.example", Outcome::Forwarded));
    let seen = five(&stats, later);
    assert_eq!(seen.last(), Some(&(newest + 24, 1, 0)));
    assert!(
        seen.iter()
            .rev()
            .skip(1)
            .take(23)
            .all(|(_, asked, _)| *asked == 0)
    );
    // and two days on, only the one in progress, empty
    let two_days_on = five(&stats, later + 2 * 24 * HOUR);
    assert!(two_days_on.iter().all(|(_, asked, _)| *asked == 0));
}

#[test]
fn times_out_of_order_count_where_they_belong_or_not_at_all() {
    let mut stats = Stats::new(ALL, 7);
    let day = FIVE_MINUTES * FIVE;
    stats.record(&lookup(10, "name.example", Outcome::Blocked));
    stats.record(&lookup(day + 10, "name.example", Outcome::Forwarded));
    // the slot of the first is the second's now: read for a time before
    // the second, it gives nothing of the day after
    assert_eq!(five(&stats, 20), [(0, 0, 0)]);
    // a lookup that comes late but within the day lands in its slot; one
    // from before the day that ends now is not counted
    stats.record(&lookup(day - 10, "name.example", Outcome::Blocked));
    stats.record(&lookup(5, "name.example", Outcome::Blocked));
    let seen = five(&stats, day + 20);
    assert_eq!(seen.last(), Some(&(FIVE_MINUTES, 1, 0)));
    assert_eq!(seen.get(seen.len() - 2), Some(&(FIVE_MINUTES - 1, 1, 1)));
    assert_eq!(seen.iter().map(|(_, asked, _)| asked).sum::<u32>(), 2);
}

#[test]
fn the_busiest_names_and_devices() {
    let mut stats = Stats::new(ALL, 7);
    let asked = [
        ("ads.example.com", Outcome::Blocked, 10, 5),
        ("ads.example.com", Outcome::Blocked, 11, 2),
        ("tracker.net", Outcome::Observed, 10, 1),
        ("example.org", Outcome::Forwarded, 10, 4),
        ("good.example", Outcome::Allowed, 12, 2),
        ("paused.example", Outcome::Paused, 12, 1),
        // neither blocked nor allowed: in no list of names
        ("mask.icloud.com", Outcome::Special, 10, 3),
        ("timeout.example", Outcome::Failed, 11, 1),
    ];
    for (name, outcome, from, times) in asked {
        for _ in 0..times {
            let mut one = lookup(60, name, outcome);
            one.device = device(from);
            stats.record(&one);
        }
    }
    assert_eq!(
        names(&stats, Top::BlockedNames, 60),
        [("ads.example.com".into(), 7), ("tracker.net".into(), 1)]
    );
    assert_eq!(
        names(&stats, Top::AllowedNames, 60),
        [
            ("example.org".into(), 4),
            ("good.example".into(), 2),
            ("paused.example".into(), 1)
        ]
    );
    // every lookup counts for its device, and the blocked ones twice over
    let devices = top(&stats, Top::Devices, 60);
    assert_eq!(devices[&device(10).to_vec()], (13, 6));
    assert_eq!(devices[&device(11).to_vec()], (3, 2));
    assert_eq!(devices[&device(12).to_vec()], (3, 0));
    assert_eq!(devices.len(), 3);
}

#[test]
fn the_top_lists_are_of_about_the_last_day() {
    let half_day = 12 * HOUR;
    let mut stats = Stats::new(ALL, 7);
    stats.record(&lookup(100, "morning.example", Outcome::Blocked));
    stats.record(&lookup(half_day + 100, "evening.example", Outcome::Blocked));
    stats.record(&lookup(half_day + 200, "morning.example", Outcome::Blocked));
    // in the second half day: both generations, the same name added up
    assert_eq!(
        names(&stats, Top::BlockedNames, half_day + 300),
        [("evening.example".into(), 1), ("morning.example".into(), 2)]
    );
    // a half day later, with nothing new: the morning is over a day old
    assert_eq!(
        names(&stats, Top::BlockedNames, 2 * half_day + 5),
        [("evening.example".into(), 1), ("morning.example".into(), 1)]
    );
    // and after another, nothing is under a day old
    assert_eq!(names(&stats, Top::BlockedNames, 3 * half_day + 5), []);

    // a lookup in the third half day retires the first, not the second
    stats.record(&lookup(
        2 * half_day + 10,
        "night.example",
        Outcome::Blocked,
    ));
    assert_eq!(
        names(&stats, Top::BlockedNames, 2 * half_day + 20),
        [
            ("evening.example".into(), 1),
            ("morning.example".into(), 1),
            ("night.example".into(), 1)
        ]
    );
    // one after a long silence retires both
    stats.record(&lookup(9 * half_day, "later.example", Outcome::Blocked));
    assert_eq!(
        names(&stats, Top::BlockedNames, 9 * half_day),
        [("later.example".into(), 1)]
    );
    stats.record(&lookup(
        12 * half_day,
        "much-later.example",
        Outcome::Blocked,
    ));
    assert_eq!(
        names(&stats, Top::BlockedNames, 12 * half_day),
        [("much-later.example".into(), 1)]
    );
}

/// The keys of a table with their counts and the most each can be over.
fn held<const K: usize>(table: &Table<K>) -> BTreeMap<Vec<u8>, (u32, u32)> {
    table
        .iter()
        .map(
            |Entry {
                 key, count, over, ..
             }| (key.to_vec(), (count, over)),
        )
        .collect()
}

#[test]
fn a_full_table_gives_the_slot_of_the_least_counted_key() {
    let mut table = Table::<8>::new(3, 1);
    for key in [b"a", b"a", b"a", b"b", b"b", b"c"] {
        table.add(key, 0);
    }
    assert_eq!(
        held(&table),
        BTreeMap::from([
            (b"a".to_vec(), (3, 0)),
            (b"b".to_vec(), (2, 0)),
            (b"c".to_vec(), (1, 0))
        ])
    );
    // "d" takes the place of "c" and starts from its count: it may be one over
    table.add(b"d", 5);
    assert_eq!(
        held(&table),
        BTreeMap::from([
            (b"a".to_vec(), (3, 0)),
            (b"b".to_vec(), (2, 0)),
            (b"d".to_vec(), (2, 1))
        ])
    );
    assert_eq!(
        table.iter().find(|entry| entry.key == b"d").unwrap().extra,
        5
    );
    // and "c" again takes the place of "b" or "d", from 2
    table.add(b"c", 0);
    assert_eq!(held(&table)[&b"c".to_vec()], (3, 2));
    assert_eq!(table.iter().count(), 3);
    table.clear();
    assert_eq!(table.iter().count(), 0);
    table.add(b"e", 1);
    table.add(b"e", 1);
    assert_eq!(
        table.iter().next().unwrap(),
        Entry {
            key: b"e",
            count: 2,
            over: 0,
            extra: 2
        }
    );
}

#[test]
fn a_key_longer_than_a_slot_keeps_its_end() {
    let mut table = Table::<8>::new(4, 1);
    table.add(b"12345678", 0);
    table.add(b"0123456789", 0);
    table.add(b"x23456789", 0);
    // two long keys with the same end are one key: the end is what tells
    // whose a name is
    table.add(b"", 0);
    assert_eq!(
        held(&table),
        BTreeMap::from([
            (b"".to_vec(), (1, 0)),
            (b"12345678".to_vec(), (1, 0)),
            (b"~3456789".to_vec(), (2, 0)),
        ])
    );
}

#[test]
fn the_last_lookups_one_by_one() {
    let mut stats = Stats::new(ALL, 7);
    let mut asked = lookup(61, "Ads.Example.com", Outcome::Blocked);
    asked.kind = 28;
    asked.lists = 0b110;
    asked.took = Duration::from_micros(250);
    asked.device = device(42);
    stats.record(&asked);
    stats.record(&lookup(62, "example.org", Outcome::Failed));
    let rows: Vec<_> = stats.recent().collect();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].at, Duration::from_secs(61));
    assert_eq!(rows[0].device, device(42));
    assert_eq!(rows[0].name, b"Ads.Example.com");
    assert_eq!(
        (rows[0].kind, rows[0].outcome, rows[0].lists),
        (28, Outcome::Blocked, 0b110)
    );
    assert_eq!(rows[0].took, Duration::from_micros(250));
    assert_eq!(
        (rows[1].name, rows[1].outcome),
        (b"example.org".as_slice(), Outcome::Failed)
    );
}

#[test]
#[cfg_attr(
    miri,
    ignore = "thousands of lookups recorded: minutes under an interpreter, and the same code as the tests beside it"
)]
fn only_the_last_two_thousand_are_kept() {
    let mut stats = Stats::new(ALL, 7);
    for number in 0..5000_u64 {
        stats.record(&lookup(
            number,
            &format!("n{number}.example"),
            Outcome::Forwarded,
        ));
    }
    let rows: Vec<_> = stats.recent().collect();
    assert_eq!(rows.len(), RECENT);
    assert_eq!(rows[0].name, b"n3000.example");
    assert_eq!(rows[RECENT - 1].name, b"n4999.example");
    assert!(rows.windows(2).all(|pair| pair[0].at < pair[1].at));
}

#[test]
#[cfg_attr(
    miri,
    ignore = "thousands of lookups recorded: minutes under an interpreter, and the same code as the tests beside it"
)]
fn long_names_push_the_oldest_out_sooner_and_stay_whole() {
    let mut stats = Stats::new(ALL, 7);
    let long = |number: u64| format!("{number:04}.{}", "y".repeat(245));
    for number in 0..1000 {
        stats.record(&lookup(number, &long(number), Outcome::Forwarded));
    }
    let rows: Vec<_> = stats.recent().collect();
    // 64 KiB of names of 250 octets: some 260 of them, the newest ones
    assert!((200..=262).contains(&rows.len()), "{} rows", rows.len());
    let first = 1000 - u64::try_from(rows.len()).unwrap();
    for (offset, row) in rows.iter().enumerate() {
        assert_eq!(
            row.name,
            long(first + u64::try_from(offset).unwrap()).as_bytes()
        );
    }
    // short names again: the long ones leave as the ring comes round
    for number in 0..3000 {
        stats.record(&lookup(2000 + number, "s.example", Outcome::Forwarded));
    }
    assert_eq!(stats.recent().count(), RECENT);
    assert!(stats.recent().all(|row| row.name == b"s.example"));
    // a name longer than a name can be is cut, not refused
    let endless = "z".repeat(400);
    stats.record(&lookup(9000, &endless, Outcome::Forwarded));
    assert_eq!(
        stats.recent().last().unwrap().name,
        &endless.as_bytes()[..255]
    );
}

#[test]
fn a_kind_turned_off_gives_its_memory_back_and_one_turned_on_starts_empty() {
    let mut stats = Stats::new(ALL, 7);
    stats.record(&lookup(10, "ads.example.com", Outcome::Blocked));
    let all = stats.heap_bytes();

    stats.set_levels(Levels {
        recent: Keep::Off,
        ..ALL
    });
    let without_recent = stats.heap_bytes();
    assert!(without_recent < all);
    assert_eq!(stats.recent().count(), 0);
    // what stayed on kept what it held
    assert_eq!(stats.hours(Duration::from_secs(10)).count(), 1);
    assert_eq!(five(&stats, 10), [(0, 1, 1)]);
    assert_eq!(names(&stats, Top::BlockedNames, 10).len(), 1);

    stats.set_levels(Levels {
        names: Keep::Off,
        hourly: Keep::Off,
        recent: Keep::Off,
    });
    assert_eq!(stats.heap_bytes(), 0);
    assert_eq!(stats.levels(), NONE);
    assert_eq!(five(&stats, 10), []);

    stats.set_levels(ALL);
    assert_eq!(stats.heap_bytes(), all);
    assert_eq!(stats.hours(Duration::from_secs(10)).count(), 0);
    assert_eq!(five(&stats, 10), [(0, 0, 0)]);
    assert_eq!(names(&stats, Top::BlockedNames, 10), []);
    assert_eq!(stats.recent().count(), 0);
    assert_eq!(
        stats.totals(),
        Totals {
            asked: 1,
            blocked: 1
        }
    );
    // the same levels again change nothing
    stats.record(&lookup(20, "ads.example.com", Outcome::Blocked));
    stats.set_levels(ALL);
    assert_eq!(stats.recent().count(), 1);
}

#[test]
fn clear_forgets_all_but_the_totals() {
    let mut stats = Stats::new(ALL, 7);
    for second in 0..50 {
        stats.record(&lookup(second, "ads.example.com", Outcome::Blocked));
    }
    let held_before = stats.heap_bytes();
    stats.clear();
    assert_eq!(stats.hours(Duration::from_secs(50)).count(), 0);
    assert_eq!(five(&stats, 50), [(0, 0, 0)]);
    assert_eq!(
        stats
            .top(Top::BlockedNames, Duration::from_secs(50))
            .count(),
        0
    );
    assert_eq!(stats.top(Top::Devices, Duration::from_secs(50)).count(), 0);
    assert_eq!(stats.recent().count(), 0);
    assert_eq!(
        stats.totals(),
        Totals {
            asked: 50,
            blocked: 50
        }
    );
    assert_eq!(stats.heap_bytes(), held_before);
    // and it records on as before
    stats.record(&lookup(60, "ads.example.com", Outcome::Blocked));
    assert_eq!(stats.recent().count(), 1);
    assert_eq!(five(&stats, 60), [(0, 1, 1)]);
    assert_eq!(
        names(&stats, Top::BlockedNames, 60),
        [("ads.example.com".into(), 1)]
    );
}

#[test]
fn debug_output_names_no_name_and_no_device() {
    let mut stats = Stats::new(ALL, 7);
    stats.record(&lookup(10, "secret.example.com", Outcome::Blocked));
    let shown = format!("{stats:?}");
    assert!(shown.contains("asked: 1"), "{shown}");
    assert!(
        !shown.contains("secret") && !shown.contains("192"),
        "{shown}"
    );
}

fn any_outcome() -> impl Strategy<Value = Outcome> {
    prop_oneof![
        Just(Outcome::Special),
        Just(Outcome::Blocked),
        Just(Outcome::App),
        Just(Outcome::Observed),
        Just(Outcome::Allowed),
        Just(Outcome::Forwarded),
        Just(Outcome::Paused),
        Just(Outcome::Failed),
    ]
}

proptest! {
    /// Whatever is recorded, each key's count is never under the truth,
    /// and never over it by more than the table says; and with no more
    /// keys than slots, every count is exact.
    #[test]
    fn a_table_never_undercounts(
        keys in proptest::collection::vec(0_u8..40, 0..600),
        slots in 1_usize..50,
    ) {
        let mut table = Table::<4>::new(slots, 99);
        let mut truth: BTreeMap<Vec<u8>, u32> = BTreeMap::new();
        for key in &keys {
            table.add(&[*key, 7], 0);
            *truth.entry(std::vec![*key, 7]).or_default() += 1;
        }
        let kept = held(&table);
        prop_assert!(kept.len() <= slots);
        prop_assert_eq!(kept.len(), truth.len().min(slots));
        for (key, (count, over)) in &kept {
            let real = truth[key];
            prop_assert!(*count >= real, "{key:?}: {count} under {real}");
            prop_assert!(count - over <= real, "{key:?}: {count} - {over} over {real}");
            if truth.len() <= slots {
                prop_assert_eq!((*count, *over), (real, 0));
            }
        }
        // whatever makes up more than one in `slots` of the stream is held
        let total = u32::try_from(keys.len()).unwrap();
        for (key, real) in &truth {
            if u64::from(*real) * u64::try_from(slots).unwrap() > u64::from(total) {
                prop_assert!(kept.contains_key(key), "{key:?} with {real} of {total} is missing");
            }
        }
    }

    /// The hours and the last lookups against a list of everything that
    /// was recorded.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "thousands of lookups recorded: minutes under an interpreter, and the same code as the tests beside it"
    )]
    fn the_recorder_agrees_with_a_list_of_everything(
        steps in proptest::collection::vec((0_u64..7000, 0_u8..6, any_outcome(), 0_u64..4, 0_u64..3_000_000), 0..300),
    ) {
        let mut stats = Stats::new(ALL, 3);
        let mut everything = Vec::new();
        let mut now = 0_u64;
        for (wait, name, outcome, lists, took) in steps {
            now += wait;
            let name = format!("n{name}.example");
            let mut asked = lookup(now, &name, outcome);
            asked.lists = lists;
            asked.took = Duration::from_micros(took);
            stats.record(&asked);
            everything.push((now, name, outcome, lists, took));
        }
        // the last lookups: all of them here, in order, each as it was
        let rows: Vec<_> = stats.recent().collect();
        prop_assert_eq!(rows.len(), everything.len());
        for (row, (at, name, outcome, lists, took)) in rows.iter().zip(&everything) {
            prop_assert_eq!(row.at, Duration::from_secs(*at));
            prop_assert_eq!(row.name, name.as_bytes());
            prop_assert_eq!((row.outcome, row.lists), (*outcome, *lists));
            prop_assert_eq!(row.took, Duration::from_micros(*took));
        }
        // the hours of the last day: what a count of the list gives
        let newest = now / HOUR;
        let mut asked_in: BTreeMap<u64, (u32, u32, u32, u32)> = BTreeMap::new();
        for (at, _, outcome, _, _) in &everything {
            let hour = at / HOUR;
            if hour + 24 > newest {
                let counts = asked_in.entry(hour).or_default();
                counts.0 += 1;
                match outcome {
                    Outcome::Blocked | Outcome::App => counts.1 += 1,
                    Outcome::Failed => counts.3 += 1,
                    Outcome::Special => {}
                    Outcome::Observed | Outcome::Allowed | Outcome::Forwarded | Outcome::Paused | Outcome::Rewritten => counts.2 += 1,
                }
            }
        }
        let hours: BTreeMap<u64, (u32, u32, u32, u32)> = stats
            .hours(Duration::from_secs(now))
            .map(|hour| (hour.number, (hour.asked, hour.blocked, hour.forwarded, hour.failed)))
            .collect();
        prop_assert_eq!(hours, asked_in);
        // and the totals
        let blocked = everything.iter().filter(|(_, _, outcome, _, _)| matches!(*outcome, Outcome::Blocked | Outcome::App)).count();
        prop_assert_eq!(stats.totals().asked, u64::try_from(everything.len()).unwrap());
        prop_assert_eq!(stats.totals().blocked, u64::try_from(blocked).unwrap());
    }

    /// The five minutes of the last day against a list of everything
    /// recorded since the last Clear, read when the last lookup came and
    /// again after a while with none.
    #[test]
    fn the_five_minutes_agree_with_a_list_of_everything(
        steps in proptest::collection::vec((0_u64..5000, any_outcome(), 0_u8..25), 0..150),
        idle in 0_u64..200_000,
    ) {
        let mut stats = Stats::new(ALL, 3);
        let mut since_clear: Vec<(u64, Outcome)> = Vec::new();
        let mut now = 0_u64;
        for (wait, outcome, step) in steps {
            now += wait;
            // now and then, Clear
            if step == 0 {
                stats.clear();
                since_clear.clear();
                continue;
            }
            stats.record(&lookup(now, "n.example", outcome));
            since_clear.push((now, outcome));
        }
        for at in [now, now + idle] {
            let newest = at / FIVE;
            let oldest = newest.saturating_sub(FIVE_MINUTES - 1);
            let expected: Vec<(u64, u32, u32)> = (oldest..=newest)
                .map(|number| {
                    let here: Vec<_> = since_clear.iter().filter(|(when, _)| when / FIVE == number).collect();
                    let blocked = here.iter().filter(|(_, outcome)| matches!(*outcome, Outcome::Blocked | Outcome::App)).count();
                    (number, u32::try_from(here.len()).unwrap(), u32::try_from(blocked).unwrap())
                })
                .collect();
            prop_assert_eq!(five(&stats, at), expected, "at {}", at);
        }
    }
}

#[test]
fn recording_needs_names_only_for_top_or_recent_and_counts_distant_bits() {
    let mut stats = Stats::new(NONE, 0);
    for names in [Keep::Off, Keep::On] {
        for recent in [Keep::Off, Keep::On] {
            stats.set_levels(Levels {
                hourly: Keep::On,
                names,
                recent,
            });
            assert_eq!(stats.needs_name(), names == Keep::On || recent == Keep::On);
        }
    }
    let mut request = lookup(1, "a.example", Outcome::Observed);
    request.lists = 1 | (1 << 31) | (1 << 63);
    stats.record(&request);
    let hour = stats.hours(Duration::from_secs(1)).next().unwrap();
    for (n, total) in hour.by_list.iter().enumerate() {
        assert_eq!(*total, u32::from(matches!(n, 0 | 31 | 63)));
    }
}
