//! banIP's update schedule (`milkflint.banip`: schedule, time, day) as a
//! crontab line, the next time it runs, and the marked block of root's
//! crontab it lives in.

use milkflint_core::uc;
use milkflint_sys::Tz;

/// The block's first line.
pub const BEGIN: &str = "# milkflint-banip begin (managed by the web interface)";
/// Its last.
pub const END: &str = "# milkflint-banip end";

/// `HH:MM` (00:00 to 23:59) as hour and minute; 4:00 otherwise.
fn time_of(t: Option<&str>) -> (i64, i64) {
    let t = t.map_or("", super::uc::c_str);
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

/// `cron_spec(schedule, time, day)`: `M H * * D`, `None` when off.
pub fn cron_spec(schedule: Option<&str>, time: Option<&str>, day: Option<&str>) -> Option<String> {
    let (h, mi) = time_of(time);
    let later = |x: i64| h.saturating_add(x).rem_euclid(24);
    match schedule? {
        "6h" => Some(format!(
            "{mi} {},{},{},{} * * *",
            later(0),
            later(6),
            later(12),
            later(18)
        )),
        "12h" => Some(format!("{mi} {h},{} * * *", later(12))),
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
    let hours: Vec<i64> = f
        .get(1)
        .copied()
        .unwrap_or_default()
        .split(',')
        .map(num)
        .collect();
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
            && hours.contains(&hour)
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

/// Root's crontab with the block for `spec` (none: the block taken out),
/// as banip-sync writes it.
pub fn crontab(old: &str, spec: Option<&str>) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut skip = false;
    for l in old.split('\n') {
        if l == BEGIN {
            skip = true;
        } else if l == END {
            skip = false;
        } else if !skip {
            kept.push(l);
        }
    }
    while kept.last() == Some(&"") {
        let _: Option<&str> = kept.pop();
    }
    let line;
    if let Some(s) = spec {
        line = format!("{s} /usr/libexec/milkflint/banip-action reload");
        kept.push(BEGIN);
        kept.push(&line);
        kept.push(END);
    }
    if kept.is_empty() {
        String::new()
    } else {
        let mut text = kept.join("\n");
        text.push('\n');
        text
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
        // summer time: 04:00 BST is 03:00 UTC
        let june = 1_780_000_000;
        let t = next_update(&uk, Some("daily"), Some("04:00"), None, june).unwrap();
        assert_eq!(t % 86400, 3 * 3600);
    }

    #[test]
    fn the_crontab_block() {
        let old = "0 1 * * * x\n# milkflint-banip begin (managed by the web interface)\nold\n# milkflint-banip end\n\n";
        assert_eq!(crontab(old, None), "0 1 * * * x\n");
        assert_eq!(
            crontab(old, Some("5 4 * * *")),
            "0 1 * * * x\n# milkflint-banip begin (managed by the web interface)\n5 4 * * * /usr/libexec/milkflint/banip-action reload\n# milkflint-banip end\n"
        );
        assert_eq!(crontab("", None), "");
        assert_eq!(crontab("\n\n", None), "");
    }

    proptest! {
        #[test]
        fn never_panics(s in "\\PC{0,20}", t in "\\PC{0,8}", d in "\\PC{0,4}", now in 0_i64..4_000_000_000) {
            let tz = Tz::parse("GMT0BST,M3.5.0/1,M10.5.0");
            let _ = next_update(&tz, Some(&s), Some(&t), Some(&d), now);
            let _ = crontab(&s, Some(&t));
        }

        #[test]
        fn the_next_run_is_on_the_schedule(h in 0_i64..24, m in 0_i64..60, now in 1_700_000_000_i64..1_900_000_000) {
            let tz = Tz::parse("CET-1CEST,M3.5.0,M10.5.0/3");
            let time = format!("{h:02}:{m:02}");
            let t = next_update(&tz, Some("daily"), Some(&time), None, now).unwrap();
            let tm = tz.local(t);
            prop_assert!(t > now && t <= now + 2 * 86400);
            prop_assert_eq!((i64::from(tm.hour), i64::from(tm.min)), (h, m));
        }
    }
}
