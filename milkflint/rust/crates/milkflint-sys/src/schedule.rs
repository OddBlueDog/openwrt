//! A feature's update schedule (`schedule`, `time`, `day` in its UCI
//! section) as a crontab line, the next time it runs, and the marked block
//! of root's crontab it lives in, so the Scheduled tasks page shows it.
//!
//! banIP's and the DNS filter's: one block each, managed by its feature,
//! between a line of its own at each end.

use milkflint_core::uc;

use crate::Tz;

/// `HH:MM` (00:00 to 23:59) as hour and minute; 4:00 otherwise.
fn time_of(t: Option<&str>) -> (i64, i64) {
    let t = t.map_or("", uc::c_str);
    let b = t.as_bytes();
    let ok = b.len() == 5
        && b.get(2) == Some(&b':')
        && matches!(
            (b.first(), b.get(1)),
            (Some(b'0' | b'1'), Some(b'0'..=b'9')) | (Some(b'2'), Some(b'0'..=b'3'))
        )
        && matches!(b.get(3), Some(b'0'..=b'5'))
        && b.get(4).is_some_and(u8::is_ascii_digit);
    if !ok {
        return (4, 0);
    }
    let n = |s: Option<&str>| s.and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
    (n(t.get(..2)), n(t.get(3..)))
}

/// `M H * * D` for a schedule, `None` when it is off or unknown.
///
/// `1h`, `2h`, `3h`, `6h` and `12h` run every so many hours from `time`'s
/// hour, at its minute (every hour: at that minute); `daily` at `time`;
/// `weekly` at `time` on `day` (0 Sunday to 6, Sunday otherwise).
pub fn cron_spec(schedule: Option<&str>, time: Option<&str>, day: Option<&str>) -> Option<String> {
    let (h, mi) = time_of(time);
    let every = |step: i64| -> String {
        let hours: Vec<String> = (0..24_i64.checked_div(step).unwrap_or(1))
            .map(|n| {
                h.saturating_add(n.saturating_mul(step))
                    .rem_euclid(24)
                    .to_string()
            })
            .collect();
        format!("{mi} {} * * *", hours.join(","))
    };
    match schedule? {
        "1h" => Some(format!("{mi} * * * *")),
        "2h" => Some(every(2)),
        "3h" => Some(every(3)),
        "6h" => Some(every(6)),
        "12h" => Some(every(12)),
        "daily" => Some(format!("{mi} {h} * * *")),
        "weekly" => {
            let dow = day
                .and_then(|s| s.trim().parse::<u8>().ok())
                .filter(|&d| d <= 6)
                .unwrap_or(0);
            Some(format!("{mi} {h} * * {dow}"))
        }
        _ => None,
    }
}

/// The next time the schedule runs after `now` (whole minutes, within a
/// week and a day), in the router's local time as cron runs it.
pub fn next_update(
    tz: &Tz,
    schedule: Option<&str>,
    time: Option<&str>,
    day: Option<&str>,
    now: i64,
) -> Option<i64> {
    let spec = cron_spec(schedule, time, day)?;
    let f: Vec<&str> = spec.split(' ').collect();
    let num = |s: &str| s.parse::<i64>().unwrap_or(0);
    let mi = num(f.first().copied().unwrap_or_default());
    let hours: Option<Vec<i64>> = f
        .get(1)
        .copied()
        .filter(|h| *h != "*")
        .map(|h| h.split(',').map(num).collect());
    // `+f[4]`: a day of "3.5" (set by hand) matches no day at all
    let dow = f
        .get(4)
        .copied()
        .filter(|d| *d != "*")
        .map(|d| uc::to_number(d).as_f64());
    let end = now.saturating_add(8 * 86400);
    let mut t = now.saturating_sub(now.rem_euclid(60)).saturating_add(60);
    while t < end {
        let tm = tz.local(t);
        let (min, hour) = (i64::from(tm.min), i64::from(tm.hour));
        if min == mi
            && hours.as_ref().is_none_or(|hs| hs.contains(&hour))
            && dow.is_none_or(|d| (f64::from(tm.wday % 7) - d).abs() < f64::EPSILON)
        {
            return Some(t);
        }
        // to the minute that can match
        if min != mi {
            let ahead = mi
                .saturating_sub(min)
                .saturating_add(60)
                .rem_euclid(60)
                .saturating_sub(1);
            t = t.saturating_add(ahead.saturating_mul(60));
        }
        t = t.saturating_add(60);
    }
    None
}

/// A feature's block of root's crontab: the lines that open and close
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block {
    /// Its first line.
    pub begin: &'static str,
    /// Its last.
    pub end: &'static str,
}

impl Block {
    /// Root's crontab `old` with this block holding `line` (none: the
    /// block taken out), everything else as it was.
    pub fn crontab(&self, old: &str, line: Option<&str>) -> String {
        let lines: Vec<&str> = old.split('\n').collect();
        let mut kept: Vec<&str> = Vec::new();
        let mut rest = lines.as_slice();
        while let Some((l, after)) = rest.split_first() {
            rest = after;
            if *l == self.begin {
                // the end taken out by hand: the block is the one line it
                // holds, and what follows is the user's
                let end = after.iter().position(|next| *next == self.end);
                let block = end.map_or(1, |at| at.saturating_add(1));
                rest = after.get(block..).unwrap_or_default();
            } else if *l != self.end {
                kept.push(l);
            }
        }
        while kept.last() == Some(&"") {
            let _: Option<&str> = kept.pop();
        }
        if let Some(line) = line {
            kept.push(self.begin);
            kept.push(line);
            kept.push(self.end);
        }
        if kept.is_empty() {
            String::new()
        } else {
            let mut text = kept.join("\n");
            text.push('\n');
            text
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    clippy::indexing_slicing,
    reason = "tests"
)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const BLOCK: Block = Block {
        begin: "# milkflint-x begin (managed by the web interface)",
        end: "# milkflint-x end",
    };

    #[test]
    fn specs() {
        assert_eq!(
            cron_spec(Some("daily"), Some("03:27"), None).as_deref(),
            Some("27 3 * * *")
        );
        assert_eq!(
            cron_spec(Some("daily"), Some("24:00"), None).as_deref(),
            Some("0 4 * * *")
        );
        assert_eq!(
            cron_spec(Some("1h"), Some("21:05"), None).as_deref(),
            Some("5 * * * *")
        );
        assert_eq!(
            cron_spec(Some("2h"), Some("01:05"), None).as_deref(),
            Some("5 1,3,5,7,9,11,13,15,17,19,21,23 * * *")
        );
        assert_eq!(
            cron_spec(Some("3h"), Some("22:40"), None).as_deref(),
            Some("40 22,1,4,7,10,13,16,19 * * *")
        );
        assert_eq!(
            cron_spec(Some("6h"), Some("21:05"), None).as_deref(),
            Some("5 21,3,9,15 * * *")
        );
        assert_eq!(
            cron_spec(Some("12h"), Some("13:00"), None).as_deref(),
            Some("0 13,1 * * *")
        );
        assert_eq!(
            cron_spec(Some("weekly"), None, Some("3")).as_deref(),
            Some("0 4 * * 3")
        );
        assert_eq!(
            cron_spec(Some("weekly"), None, Some("9")).as_deref(),
            Some("0 4 * * 0")
        );
        assert_eq!(
            cron_spec(Some("weekly"), None, Some("x")).as_deref(),
            Some("0 4 * * 0")
        );
        assert_eq!(cron_spec(Some("off"), None, None), None);
        assert_eq!(cron_spec(Some("never"), None, None), None);
        assert_eq!(cron_spec(None, None, None), None);
    }

    #[test]
    fn next_runs() {
        let uk = Tz::parse("GMT0BST,M3.5.0/1,M10.5.0");
        // Sun 29 Nov 2026 20:09:42 GMT: daily at 04:00 is Mon 30 Nov 04:00
        let now = 1_795_982_982;
        assert_eq!(
            next_update(&uk, Some("daily"), Some("04:00"), Some("0"), now),
            Some(1_796_011_200)
        );
        // weekly on Sunday: a week less a few hours
        let sunday = next_update(&uk, Some("weekly"), Some("04:00"), Some("0"), now).unwrap();
        assert_eq!(uk.local(sunday).wday, 0);
        assert!(sunday > now + 6 * 86400);
        assert_eq!(next_update(&uk, Some("off"), None, None, now), None);
        // every hour at 20 past: 20:20 the same evening
        let hourly = next_update(&uk, Some("1h"), Some("03:20"), None, now).unwrap();
        assert_eq!(hourly, now - now % 3600 + 20 * 60);
        // summer time: 04:00 BST is 03:00 UTC
        let june = 1_780_000_000;
        let t = next_update(&uk, Some("daily"), Some("04:00"), None, june).unwrap();
        assert_eq!(t % 86400, 3 * 3600);
    }

    #[test]
    fn the_crontab_block() {
        let old = "0 1 * * * x\n# milkflint-x begin (managed by the web interface)\nold\n# milkflint-x end\n\n";
        assert_eq!(BLOCK.crontab(old, None), "0 1 * * * x\n");
        assert_eq!(
            BLOCK.crontab(old, Some("5 4 * * * /usr/libexec/x")),
            "0 1 * * * x\n# milkflint-x begin (managed by the web interface)\n5 4 * * * /usr/libexec/x\n# milkflint-x end\n"
        );
        assert_eq!(BLOCK.crontab("", None), "");
        assert_eq!(BLOCK.crontab("\n\n", None), "");
        // another feature's block is left as it is
        let other = Block {
            begin: "# milkflint-y begin",
            end: "# milkflint-y end",
        };
        let both = other.crontab(&BLOCK.crontab("", Some("1 * * * * x")), Some("2 * * * * y"));
        assert_eq!(
            BLOCK.crontab(&both, None),
            "# milkflint-y begin\n2 * * * * y\n# milkflint-y end\n"
        );
    }

    #[test]
    fn a_block_without_its_end_takes_no_other_line() {
        let old = "# milkflint-x begin (managed by the web interface)\nold\n0 5 * * * backup\n# milkflint-y begin\ny\n# milkflint-y end\n";
        let others = "0 5 * * * backup\n# milkflint-y begin\ny\n# milkflint-y end\n";
        assert_eq!(BLOCK.crontab(old, None), others);
        assert_eq!(
            BLOCK.crontab(old, Some("new")),
            format!("{others}{}\nnew\n{}\n", BLOCK.begin, BLOCK.end)
        );
        // nothing at all after its begin, and an end alone
        assert_eq!(BLOCK.crontab(BLOCK.begin, None), "");
        let end = format!("a\n{}\nb\n", BLOCK.end);
        assert_eq!(BLOCK.crontab(&end, None), "a\nb\n");
    }

    proptest! {
        #[test]
        fn never_panics(s in "\\PC{0,20}", t in "\\PC{0,8}", d in "\\PC{0,4}", now in 0_i64..4_000_000_000) {
            let tz = Tz::parse("GMT0BST,M3.5.0/1,M10.5.0");
            let _ = next_update(&tz, Some(&s), Some(&t), Some(&d), now);
            let _ = BLOCK.crontab(&s, Some(&t));
        }

        #[test]
        fn the_next_run_is_on_the_schedule(
            h in 0_i64..24,
            m in 0_i64..60,
            now in 1_700_000_000_i64..1_900_000_000,
            every in proptest::sample::select(vec!["1h", "2h", "3h", "6h", "12h", "daily"]),
        ) {
            let tz = Tz::parse("CET-1CEST,M3.5.0,M10.5.0/3");
            let time = format!("{h:02}:{m:02}");
            let t = next_update(&tz, Some(every), Some(&time), None, now).unwrap();
            let tm = tz.local(t);
            prop_assert!(t > now && t <= now + 2 * 86400);
            prop_assert_eq!(i64::from(tm.min), m);
            let step = match every { "1h" => 1, "2h" => 2, "3h" => 3, "6h" => 6, "12h" => 12, _ => 24 };
            prop_assert_eq!((i64::from(tm.hour) - h).rem_euclid(step), 0);
        }
    }
}
