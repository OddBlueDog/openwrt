//! Local time as the router's C library gives it (musl's `localtime_r`).
//!
//! On OpenWrt musl reads the POSIX TZ string in `/etc/TZ` (a link to
//! `/tmp/TZ`, written from `system.@system[0].timezone`) when the
//! environment has no `TZ`. ucode's `localtime()` and logread's times both
//! come from there, so log lines written here read like theirs.
//!
//! The rules are musl's (`src/time/__tz.c`, `__secs_to_zone`): the DST
//! transitions of the year the UTC time falls in, DST's offset an hour less
//! than standard time's when it isn't given, 02:00 when a rule has no time.
//! A TZ naming a zoneinfo file (`:Europe/London`) isn't read: UTC, as musl
//! without that file.
//!
//! And UTC's calendar, as ucode's `gmtime()` and `timegm()` give it:
//! [`gmtime`], [`timegm`], [`day_name`].

use crate::Root;

/// Where OpenWrt keeps the TZ string.
pub const ETC_TZ: &str = "/etc/TZ";

/// A transition rule: `Jn` (1-365, no leap day), `n` (0-365), `Mm.w.d`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Rule {
    /// `J`, `M`, or 0 for a zero-based day.
    kind: u8,
    /// The day, or the month.
    a: i64,
    /// The week (`M` only).
    b: i64,
    /// The weekday (`M` only).
    c: i64,
    /// Seconds after local midnight.
    at: i64,
}

/// A time zone: a POSIX TZ string, parsed as musl parses it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tz {
    /// Standard time's offset, seconds west of UTC (`__timezone`).
    std_west: i64,
    /// Daylight time's, seconds west of UTC, when there is one.
    dst_west: Option<i64>,
    start: Rule,
    end: Rule,
}

/// A broken-down time: local ([`Tz::local`]) or UTC ([`gmtime`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tm {
    /// The year (2026).
    pub year: i64,
    /// 1 to 12.
    pub mon: u32,
    /// 1 to 31.
    pub mday: u32,
    /// 0 to 23.
    pub hour: u32,
    /// 0 to 59.
    pub min: u32,
    /// 0 to 59.
    pub sec: u32,
    /// 0 (Sunday) to 6.
    pub wday: u32,
    /// 1 to 366 (ucode's `yday`, one more than C's `tm_yday`).
    pub yday: u32,
}

const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

impl Tm {
    /// As `ctime` (and logread) writes it, without the newline: `Sun Nov 29
    /// 18:50:13 2026`, the day padded to two places.
    pub fn ctime(&self) -> String {
        let day = usize::try_from(self.wday)
            .ok()
            .and_then(|d| DAYS.get(d))
            .copied()
            .unwrap_or("???");
        let mon = usize::try_from(self.mon)
            .ok()
            .and_then(|m| m.checked_sub(1))
            .and_then(|m| MONTHS.get(m))
            .copied()
            .unwrap_or("???");
        format!(
            "{day} {mon} {:2} {:02}:{:02}:{:02} {}",
            self.mday, self.hour, self.min, self.sec, self.year
        )
    }
}

/// musl's `getint`: decimal digits.
fn getint(s: &[u8], at: &mut usize) -> i64 {
    let mut x: i64 = 0;
    while let Some(d) = s.get(*at).filter(|b| b.is_ascii_digit()) {
        x = x
            .saturating_mul(10)
            .saturating_add(i64::from(d.saturating_sub(b'0')));
        *at = at.saturating_add(1);
    }
    x
}

/// musl's `getoff`: `[+-]hh[:mm[:ss]]`, in seconds.
fn getoff(s: &[u8], at: &mut usize) -> i64 {
    let mut neg = false;
    match s.get(*at) {
        Some(b'-') => {
            neg = true;
            *at = at.saturating_add(1);
        }
        Some(b'+') => *at = at.saturating_add(1),
        _ => {}
    }
    let mut off = getint(s, at).saturating_mul(3600);
    if s.get(*at) == Some(&b':') {
        *at = at.saturating_add(1);
        off = off.saturating_add(getint(s, at).saturating_mul(60));
        if s.get(*at) == Some(&b':') {
            *at = at.saturating_add(1);
            off = off.saturating_add(getint(s, at));
        }
    }
    if neg { off.saturating_neg() } else { off }
}

/// musl's `getname`: `<...>` or letters; whether there was one.
fn getname(s: &[u8], at: &mut usize) -> bool {
    if s.get(*at) == Some(&b'<') {
        *at = at.saturating_add(1);
        let from = *at;
        while s.get(*at).is_some_and(|&b| b != b'>') {
            *at = at.saturating_add(1);
        }
        let named = *at > from;
        if s.get(*at).is_some() {
            *at = at.saturating_add(1);
        }
        named
    } else {
        let from = *at;
        while s.get(*at).is_some_and(u8::is_ascii_alphabetic) {
            *at = at.saturating_add(1);
        }
        *at > from
    }
}

/// musl's `getrule`.
fn getrule(s: &[u8], at: &mut usize) -> Rule {
    let mut r = Rule::default();
    match s.get(*at) {
        Some(b'M') => {
            r.kind = b'M';
            *at = at.saturating_add(1);
            r.a = getint(s, at);
            if s.get(*at) == Some(&b'.') {
                *at = at.saturating_add(1);
            }
            r.b = getint(s, at);
            if s.get(*at) == Some(&b'.') {
                *at = at.saturating_add(1);
            }
            r.c = getint(s, at);
        }
        Some(b'J') => {
            r.kind = b'J';
            *at = at.saturating_add(1);
            r.a = getint(s, at);
        }
        _ => r.a = getint(s, at),
    }
    if s.get(*at) == Some(&b'/') {
        *at = at.saturating_add(1);
        r.at = getoff(s, at);
    } else {
        r.at = 7200;
    }
    r
}

const fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// Days from 1970-01-01 to `year`-`mon`-`day` (proleptic Gregorian).
const fn days_from_civil(year: i64, mon: i64, day: i64) -> i64 {
    let y = if mon <= 2 {
        year.saturating_sub(1)
    } else {
        year
    };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = if mon > 2 {
        mon.saturating_sub(3)
    } else {
        mon.saturating_add(9)
    };
    let doy = m
        .saturating_mul(153)
        .saturating_add(2)
        .saturating_div(5)
        .saturating_add(day)
        .saturating_sub(1);
    let doe = yoe
        .saturating_mul(365)
        .saturating_add(yoe / 4)
        .saturating_sub(yoe / 100)
        .saturating_add(doy);
    era.saturating_mul(146_097)
        .saturating_add(doe)
        .saturating_sub(719_468)
}

/// Seconds from the epoch to January 1st of `year`.
const fn year_to_secs(year: i64) -> i64 {
    days_from_civil(year, 1, 1).saturating_mul(86_400)
}

const MONTH_DAYS: [i64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];

/// musl's `days_in_month` (`m` 1 to 12).
fn days_in_month(m: i64, leap: bool) -> i64 {
    if m == 2 {
        return if leap { 29 } else { 28 };
    }
    let shift = u32::try_from(m.saturating_sub(1).clamp(0, 11)).unwrap_or(0);
    30_i64.saturating_add(0xad5_i64.checked_shr(shift).unwrap_or(0) & 1)
}

/// musl's `rule_to_secs`: the rule's moment of `year`, in local seconds.
fn rule_to_secs(r: &Rule, year: i64) -> i64 {
    let leap = is_leap(year);
    let mut t = year_to_secs(year);
    if r.kind == b'M' {
        let m = r.a.clamp(1, 12);
        let mi = usize::try_from(m.saturating_sub(1)).unwrap_or(0);
        let mut before = MONTH_DAYS.get(mi).copied().unwrap_or(0);
        if leap && m > 2 {
            before = before.saturating_add(1);
        }
        t = t.saturating_add(before.saturating_mul(86_400));
        let wday = t.saturating_add(345_600).rem_euclid(604_800) / 86_400;
        let mut days = r.c.saturating_sub(wday);
        if days < 0 {
            days = days.saturating_add(7);
        }
        let mut n = r.b;
        if n == 5 && days.saturating_add(28) >= days_in_month(m, leap) {
            n = 4;
        }
        t = t.saturating_add(
            86_400_i64
                .saturating_mul(days.saturating_add(7_i64.saturating_mul(n.saturating_sub(1)))),
        );
    } else {
        let mut x = r.a;
        if r.kind == b'J' && (x < 60 || !leap) {
            x = x.saturating_sub(1);
        }
        t = t.saturating_add(x.saturating_mul(86_400));
    }
    t.saturating_add(r.at)
}

impl Tz {
    /// UTC.
    pub const fn utc() -> Self {
        Self {
            std_west: 0,
            dst_west: None,
            start: Rule {
                kind: 0,
                a: 0,
                b: 0,
                c: 0,
                at: 0,
            },
            end: Rule {
                kind: 0,
                a: 0,
                b: 0,
                c: 0,
                at: 0,
            },
        }
    }

    /// A POSIX TZ string (`GMT0BST,M3.5.0/1,M10.5.0`), as musl reads it;
    /// one naming a file, or none, is UTC.
    pub fn parse(spec: &str) -> Self {
        let s = spec.as_bytes();
        let names_file = s.first() == Some(&b':')
            || s.iter()
                .position(|&b| b == b'/')
                .is_some_and(|slash| !s.get(..slash).unwrap_or_default().contains(&b','));
        if s.is_empty() || names_file {
            return Self::utc();
        }
        let mut at = 0;
        let _ = getname(s, &mut at);
        let std_west = getoff(s, &mut at);
        let dst_west = getname(s, &mut at).then(|| match s.get(at) {
            Some(b) if *b == b'+' || *b == b'-' || b.is_ascii_digit() => getoff(s, &mut at),
            _ => std_west.saturating_sub(3600),
        });
        let mut start = Rule::default();
        let mut end = Rule::default();
        if s.get(at) == Some(&b',') {
            at = at.saturating_add(1);
            start = getrule(s, &mut at);
        }
        if s.get(at) == Some(&b',') {
            at = at.saturating_add(1);
            end = getrule(s, &mut at);
        }
        Self {
            std_west,
            dst_west,
            start,
            end,
        }
    }

    /// The zone the C library would use: `$TZ`, else `/etc/TZ`'s first
    /// line, else UTC.
    pub fn load(root: &Root) -> Self {
        if let Some(tz) = std::env::var_os("TZ") {
            return Self::parse(&tz.to_string_lossy());
        }
        root.read(ETC_TZ)
            .ok()
            .flatten()
            .map_or_else(Self::utc, |text| {
                Self::parse(text.lines().next().unwrap_or_default())
            })
    }

    /// The offset east of UTC at `unix` (seconds).
    pub fn offset(&self, unix: i64) -> i64 {
        let Some(dst_west) = self.dst_west else {
            return self.std_west.saturating_neg();
        };
        let y = gmtime(unix).year;
        let t0 = rule_to_secs(&self.start, y).saturating_add(self.std_west);
        let t1 = rule_to_secs(&self.end, y).saturating_add(dst_west);
        let dst = if t0 < t1 {
            unix >= t0 && unix < t1
        } else {
            !(unix >= t1 && unix < t0)
        };
        if dst {
            dst_west.saturating_neg()
        } else {
            self.std_west.saturating_neg()
        }
    }

    /// `unix` (seconds) as local time (ucode's `localtime()`).
    pub fn local(&self, unix: i64) -> Tm {
        gmtime(unix.saturating_add(self.offset(unix)))
    }
}

/// Seconds since the epoch as a calendar time in UTC (ucode's `gmtime()`).
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "each part is reduced into its small range first"
)]
pub fn gmtime(t: i64) -> Tm {
    let days = t.div_euclid(86_400);
    let secs = t.rem_euclid(86_400);
    let z = days.saturating_add(719_468);
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = doe
        .saturating_sub(doe / 1460)
        .saturating_add(doe / 36_524)
        .saturating_sub(doe / 146_096)
        / 365;
    let doy = doe.saturating_sub(
        yoe.saturating_mul(365)
            .saturating_add(yoe / 4)
            .saturating_sub(yoe / 100),
    );
    let mp = doy.saturating_mul(5).saturating_add(2) / 153;
    let mday = doy
        .saturating_sub(mp.saturating_mul(153).saturating_add(2) / 5)
        .saturating_add(1);
    let mon = if mp < 10 {
        mp.saturating_add(3)
    } else {
        mp.saturating_sub(9)
    };
    let year = yoe
        .saturating_add(era.saturating_mul(400))
        .saturating_add(i64::from(mon <= 2));
    let yday = days
        .saturating_sub(days_from_civil(year, 1, 1))
        .saturating_add(1);
    Tm {
        year,
        mon: mon.clamp(1, 12) as u32,
        mday: mday.clamp(1, 31) as u32,
        hour: (secs / 3600) as u32,
        min: (secs % 3600 / 60) as u32,
        sec: (secs % 60) as u32,
        wday: days.saturating_add(4).rem_euclid(7) as u32,
        yday: yday.clamp(1, 366) as u32,
    }
}

/// ucode's `timegm()` (month 1 to 12): months and days past their ends
/// carry over, as musl's does.
pub const fn timegm(year: i64, mon: i64, mday: i64, hour: i64, min: i64, sec: i64) -> i64 {
    let months = year
        .saturating_mul(12)
        .saturating_add(mon.saturating_sub(1));
    let days = days_from_civil(
        months.div_euclid(12),
        months.rem_euclid(12).saturating_add(1),
        1,
    )
    .saturating_add(mday.saturating_sub(1));
    days.saturating_mul(86_400)
        .saturating_add(hour.saturating_mul(3600))
        .saturating_add(min.saturating_mul(60))
        .saturating_add(sec)
}

/// `YYYY-MM-DD` of the UTC day `t` falls in (`sprintf('%04d-%02d-%02d')`
/// of its `gmtime()`).
pub fn day_name(t: i64) -> String {
    let d = gmtime(t);
    format!("{:04}-{:02}-{:02}", d.year, d.mon, d.mday)
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn at(tz: &str, unix: i64) -> String {
        Tz::parse(tz).local(unix).ctime()
    }

    #[test]
    fn utc_and_fixed_offsets() {
        assert_eq!(at("UTC0", 0), "Thu Jan  1 00:00:00 1970");
        assert_eq!(at("", 1_795_978_213), "Sun Nov 29 18:50:13 2026");
        assert_eq!(at("IST-5:30", 0), "Thu Jan  1 05:30:00 1970");
        assert_eq!(at("<+0330>-3:30", 0), "Thu Jan  1 03:30:00 1970");
        assert_eq!(at("EST5", 0), "Wed Dec 31 19:00:00 1969");
        // a zoneinfo file isn't read
        assert_eq!(
            at(":Europe/London", 1_782_000_000),
            at("UTC0", 1_782_000_000)
        );
    }

    #[test]
    fn uk_summer_time() {
        let uk = "GMT0BST,M3.5.0/1,M10.5.0";
        // as the VM's ucode said: localtime(1782000000).hour == 1 (BST)
        assert_eq!(at(uk, 1_782_000_000), "Sun Jun 21 01:00:00 2026");
        assert_eq!(at(uk, 1_795_978_213), "Sun Nov 29 18:50:13 2026");
        // 2026-03-29 01:00 UTC: BST starts
        assert_eq!(at(uk, 1_774_745_999), "Sun Mar 29 00:59:59 2026");
        assert_eq!(at(uk, 1_774_746_000), "Sun Mar 29 02:00:00 2026");
        // 2026-10-25 01:00 UTC: it ends
        assert_eq!(at(uk, 1_792_889_999), "Sun Oct 25 01:59:59 2026");
        assert_eq!(at(uk, 1_792_890_000), "Sun Oct 25 01:00:00 2026");
    }

    #[test]
    fn southern_and_us_rules() {
        // Sydney: DST from October to April, across the new year
        let syd = "AEST-10AEDT,M10.1.0,M4.1.0/3";
        assert_eq!(at(syd, 1_767_225_600), "Thu Jan  1 11:00:00 2026");
        assert_eq!(at(syd, 1_782_000_000), "Sun Jun 21 10:00:00 2026");
        let ny = "EST5EDT,M3.2.0,M11.1.0";
        assert_eq!(at(ny, 1_782_000_000), "Sat Jun 20 20:00:00 2026");
        assert_eq!(at(ny, 1_795_978_213), "Sun Nov 29 13:50:13 2026");
        // Julian and zero-based days
        assert_eq!(Tz::parse("A0B,J60,J300").offset(1_782_000_000), 3600);
        assert_eq!(Tz::parse("A0B,59,299").offset(1_782_000_000), 3600);
    }

    #[test]
    fn offsets_and_rules_to_the_letter() {
        assert_eq!(at("A+1:02:03", 0), "Wed Dec 31 22:57:57 1969");
        // the last Sunday of February, in a leap year and in another
        let feb = "AAA0BBB,M2.5.0,M10.5.0";
        assert_eq!(at(feb, 1_708_826_400), "Sun Feb 25 03:00:00 2024");
        assert_eq!(at(feb, 1_708_820_000), "Sun Feb 25 00:13:20 2024");
        assert_eq!(at(feb, 1_771_725_600), "Sun Feb 22 03:00:00 2026");
        assert_eq!(at(feb, 1_771_722_000), "Sun Feb 22 01:00:00 2026");
    }

    #[test]
    fn the_routers_own_zone() {
        // `$TZ`, where the tests are run with it, would be the zone
        if std::env::var_os("TZ").is_some() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let noon = |root: &Root| Tz::load(root).local(43_200).hour;
        assert_eq!(noon(&root), 12);
        std::fs::create_dir(root.path("/etc")).unwrap();
        std::fs::write(root.path(ETC_TZ), "IST-5\nUTC0\n").unwrap();
        assert_eq!(noon(&root), 17);
    }

    #[test]
    fn hostile_strings_never_panic() {
        for s in [
            "<",
            "<>",
            "M",
            ",",
            "A0B,M",
            "A0B,M99.99.99",
            "A-99999999999999999999B",
            "9",
            "x/y",
            "A0B,M3.5.0/-99999999999",
            "<abc",
            ":",
        ] {
            let _ = Tz::parse(s).local(i64::MAX);
            let _ = Tz::parse(s).local(i64::MIN);
            let _ = Tz::parse(s).local(0).ctime();
        }
    }

    // ---- from milkflint-collectors' civil.rs (UTC's calendar, and
    // localtime() as devices-seen reads it) ----------------------------------

    #[test]
    fn utc_as_ucode() {
        // ucode: gmtime(1800000000) = { sec 0, min 0, hour 8, mday 15, mon 1,
        // year 2027, yday 15, wday 5 }
        assert_eq!(
            gmtime(1_800_000_000),
            Tm {
                year: 2027,
                mon: 1,
                mday: 15,
                hour: 8,
                min: 0,
                sec: 0,
                wday: 5,
                yday: 15
            }
        );
        assert_eq!(day_name(1_795_974_080), "2026-11-29");
        for t in [0, 1_800_000_000, 951_782_400, 4_102_444_799, -86_401] {
            let d = gmtime(t);
            assert_eq!(
                timegm(
                    d.year,
                    i64::from(d.mon),
                    i64::from(d.mday),
                    i64::from(d.hour),
                    i64::from(d.min),
                    i64::from(d.sec)
                ),
                t
            );
        }
        // past a month's end, as musl's timegm
        assert_eq!(timegm(2026, 13, 1, 0, 0, 0), timegm(2027, 1, 1, 0, 0, 0));
        assert_eq!(timegm(2026, 0, 1, 0, 0, 0), timegm(2025, 12, 1, 0, 0, 0));
        assert_eq!(timegm(2026, 2, 30, 0, 0, 0), timegm(2026, 3, 2, 0, 0, 0));
        assert_eq!(timegm(2026, 1, 1, 99, 0, 0), timegm(2026, 1, 5, 3, 0, 0));
        assert_eq!(day_name(0), "1970-01-01");
        assert_eq!(gmtime(951_782_400).mday, 29); // 2000-02-29
        assert_eq!(gmtime(1_798_675_200).yday, 365); // 2026-12-31
        assert_eq!(gmtime(1_767_139_200).yday, 365); // 2025-12-31
        assert_eq!(gmtime(978_220_800).yday, 366); // 2000-12-31
    }

    #[test]
    fn london_as_musl() {
        let z = Tz::parse("GMT0BST,M3.5.0/1,M10.5.0");
        // the VM: localtime(1785000000) = 18:20 (BST), gmtime 17:20
        assert_eq!(z.local(1_785_000_000).hour, 18);
        assert_eq!(z.local(1_800_000_000).hour, 8);
        // 2026: BST from 29 March 01:00 UTC to 25 October 01:00 UTC
        assert_eq!(z.local(1_774_745_999).hour, 0);
        assert_eq!(z.local(1_774_746_000).hour, 2);
        assert_eq!(z.local(1_792_889_999).hour, 1);
        assert_eq!(z.local(1_792_890_000).hour, 1);
        assert_eq!(z.local(1_792_890_000).min, 0);
    }

    #[test]
    fn other_zones() {
        let ny = Tz::parse("EST5EDT,M3.2.0,M11.1.0");
        assert_eq!(ny.local(1_785_000_000).hour, 13);
        let sydney = Tz::parse("AEST-10AEDT,M10.1.0,M4.1.0/3");
        assert_eq!(sydney.local(1_785_000_000).hour, 3); // winter: +10
        assert_eq!(sydney.local(1_800_000_000).hour, 19); // summer: +11
        let plain = Tz::parse("<+0330>-3:30");
        assert_eq!(plain.local(0).hour, 3);
        assert_eq!(plain.local(0).min, 30);
        assert_eq!(Tz::parse("UTC0"), Tz::utc());
        assert_eq!(Tz::parse(":Europe/London"), Tz::utc());
        assert_eq!(Tz::parse(""), Tz::utc());
        assert!(Tz::parse("XXX0YYY,J60,300").dst_west.is_some());
    }

    #[test]
    fn odd_strings_as_musl() {
        // the VM's ucode (musl), TZ=<zone> localtime(t).hour: rules left out
        // or cut short, and a year's end in summer time
        let hour = |tz: &str, t: i64| Tz::parse(tz).local(t).hour;
        assert_eq!(hour("EST5EDT", 1_767_223_800), 19);
        assert_eq!(hour("EST5EDT", 1_795_978_213), 14);
        assert_eq!(hour("GMT0BST,M3.5.0/1", 1_767_223_800), 0);
        assert_eq!(hour("GMT0BST,M3.5.0/1", 1_782_000_000), 1);
        assert_eq!(hour("AB0CD,M3.5.0,M10.5.0", 1_782_000_000), 1);
        assert_eq!(hour("A0B,J60,J300", 1_774_746_000), 2);
        assert_eq!(hour("XXX-1YYY,0/0,J365/25", 1_767_223_800), 0);
        assert_eq!(hour("EST5EDT,M3.2.0,M11.1.0x", 1_782_000_000), 20);
    }

    proptest! {
        #[test]
        fn never_panics(s in ".{0,40}", t in any::<i64>()) {
            let _ = Tz::parse(&s).local(t);
            let _ = gmtime(t);
            let _ = day_name(t);
        }
    }
}
