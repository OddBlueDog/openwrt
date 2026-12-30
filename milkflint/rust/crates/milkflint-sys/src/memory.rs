//! Memory admission: whether a job that needs so much memory may start,
//! from `/proc/meminfo`, keeping a reserve free for everything else.
//!
//! banIP's (before it loads a selection of lists) and the DNS filter's
//! (before it builds an index): each with a reserve of its own.

use milkflint_core::uc;

/// `/proc/meminfo`'s `MemTotal` and `MemAvailable`, in kB (0 for one
/// that is not there).
pub fn meminfo(text: &str) -> (i64, i64) {
    let kb = |key: &str| -> i64 {
        // the first line "<key>:[ \t]+<digits>"
        for line in uc::c_str(text).split('\n') {
            let Some(rest) = line.strip_prefix(key).and_then(|r| r.strip_prefix(':')) else {
                continue;
            };
            let value = rest.trim_start_matches([' ', '\t']);
            if value.len() == rest.len() {
                continue;
            }
            let digits = value.bytes().take_while(u8::is_ascii_digit).count();
            if digits == 0 {
                continue;
            }
            return uc::to_number(value.get(..digits).unwrap_or_default())
                .as_i64()
                .unwrap_or(0);
        }
        0
    };
    (kb("MemTotal"), kb("MemAvailable"))
}

/// What stays free for everything else: a share of all memory, and no
/// less than a floor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reserve {
    /// Hundredths of `MemTotal`.
    pub percent: i64,
    /// kB at least.
    pub floor_kb: i64,
}

/// A job's admission, in kB.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Admission {
    /// `MemTotal`.
    pub total_kb: i64,
    /// `MemAvailable`.
    pub available_kb: i64,
    /// What must stay free.
    pub reserve_kb: i64,
    /// What the job frees before it starts (what it replaces).
    pub freed_kb: i64,
    /// What would be left while it runs.
    pub left_kb: i64,
    /// Whether that is the reserve at least.
    pub ok: bool,
}

/// Whether a job that needs `needed_kb`, and frees `freed_kb` first, may
/// start with `meminfo_text` as `/proc/meminfo` reads now.
pub fn admit(meminfo_text: &str, needed_kb: i64, freed_kb: i64, reserve: Reserve) -> Admission {
    let (total, available) = meminfo(meminfo_text);
    let share = total
        .saturating_mul(reserve.percent)
        .checked_div(100)
        .unwrap_or(0);
    let reserve_kb = share.max(reserve.floor_kb);
    let left = available.saturating_add(freed_kb).saturating_sub(needed_kb);
    Admission {
        total_kb: total,
        available_kb: available,
        reserve_kb,
        freed_kb,
        left_kb: left,
        ok: left >= reserve_kb,
    }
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

    const DNS: Reserve = Reserve {
        percent: 10,
        floor_kb: 24 * 1024,
    };

    #[test]
    fn meminfo_as_the_kernel_writes_it() {
        let text = "MemTotal:         985404 kB\nMemFree:  1 kB\nMemAvailable:\t777000 kB\n";
        assert_eq!(meminfo(text), (985_404, 777_000));
        // a key with no number, or none at all, is 0; text after a NUL unread
        assert_eq!(meminfo("MemTotal: kB\n"), (0, 0));
        assert_eq!(meminfo("MemTotal:5 kB\nMemTotal: 6 kB\n"), (6, 0));
        assert_eq!(meminfo(""), (0, 0));
        assert_eq!(meminfo("MemTotal:  5 kB\n\0MemAvailable: 4 kB"), (5, 0));
        // only a line that starts with the key
        assert_eq!(meminfo("XMemTotal: 9 kB\nMemTotal: 8 kB"), (8, 0));
    }

    #[test]
    fn a_job_is_admitted_while_the_reserve_stays_free() {
        let router = "MemTotal: 1000000 kB\nMemAvailable: 500000 kB\n";
        let a = admit(router, 300_000, 0, DNS);
        assert_eq!((a.reserve_kb, a.left_kb, a.ok), (100_000, 200_000, true));
        assert!(!admit(router, 400_001, 0, DNS).ok);
        // what the job replaces counts as free
        assert!(admit(router, 400_001, 1, DNS).ok);
        // a small device: the floor, not the share
        let small = "MemTotal: 120000 kB\nMemAvailable: 40000 kB\n";
        let a = admit(small, 10_000, 0, DNS);
        assert_eq!((a.reserve_kb, a.left_kb, a.ok), (24_576, 30_000, true));
        assert!(!admit(small, 20_000, 0, DNS).ok);
        // no meminfo: nothing is admitted that needs anything
        assert!(!admit("", 1, 0, DNS).ok);
    }

    proptest! {
        #[test]
        fn never_panics(s in "\\PC{0,80}", needed in any::<i64>(), freed in any::<i64>()) {
            let _ = meminfo(&s);
            let _ = admit(&s, needed, freed, DNS);
        }
    }
}
