//! `milkflint.logs`' rules: which lines a read gives, how many fit in one
//! ubus reply, the crash reports and the memory errors KFENCE caught.

use std::collections::VecDeque;

use super::lines::has;

/// The bytes of lines a reply holds at most.
///
/// ubus carries 1 MB at most in a message, and the ubus in OpenWrt 25.12
/// sends a bigger reply anyway (ubusd then drops the connection): a reply
/// keeps the newest lines that fit in this many bytes, each counted with
/// what ubus adds to it (12 bytes at most).
pub const REPLY: usize = 900 * 1024;
/// Lines a read gives unless it asks for 1 to [`MAX_LINES`].
pub const DEFAULT_LINES: usize = 500;
/// The most lines a read gives.
pub const MAX_LINES: i64 = 5000;
/// A KFENCE report: from this line to the next row of `=`s, which ends it.
pub const KFENCE: &[u8] = b"BUG: KFENCE: ";

/// How many lines a read gives: `lines` when it's 1 to 5000, else 500.
pub fn wanted(lines: Option<i64>) -> usize {
    lines
        .filter(|n| (1..=MAX_LINES).contains(n))
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(DEFAULT_LINES)
}

/// The newest lines that fit in one reply, and whether older ones were
/// left out.
pub fn newest(lines: Vec<String>) -> (Vec<String>, bool) {
    let mut from = lines.len();
    let mut size = 0_usize;
    while let Some(prev) = from.checked_sub(1) {
        let len = lines.get(prev).map_or(0, String::len).saturating_add(12);
        if size.saturating_add(len) > REPLY {
            break;
        }
        from = prev;
        size = size.saturating_add(len);
    }
    if from > 0 {
        (lines.into_iter().skip(from).collect(), true)
    } else {
        (lines, false)
    }
}

/// The lines of a program's output or a file, empty ones left out (the
/// ucode plugin's `run()` and `split(readfile(), '\n')` filters).
pub fn nonempty(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    text.split(|b| *b == b'\n').filter(|l| !l.is_empty())
}

/// The last `n` lines of `text` that have anything in them and that `keep`
/// says yes to: only those are copied, however much there is.
pub fn last(text: &[u8], n: usize, keep: impl Fn(&[u8]) -> bool) -> Vec<Vec<u8>> {
    let mut lines: Vec<Vec<u8>> = text
        .rsplit(|b| *b == b'\n')
        .filter(|l| !l.is_empty() && keep(l))
        .take(n)
        .map(<[u8]>::to_vec)
        .collect();
    lines.reverse();
    lines
}

/// The pstore files that are crash reports or consoles
/// (`/^(dmesg|console)-ramoops-[0-9]+$/`), sorted.
pub fn crash_files(names: &[String]) -> Vec<String> {
    let mut out: Vec<String> = names
        .iter()
        .filter(|f| {
            let rest = f
                .strip_prefix("dmesg-ramoops-")
                .or_else(|| f.strip_prefix("console-ramoops-"));
            rest.is_some_and(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()))
        })
        .cloned()
        .collect();
    out.sort();
    out
}

/// A crash file's heading.
pub fn crash_heading(file: &str, recorded: &str) -> String {
    let what = if file.starts_with("dmesg") {
        "the kernel log of a crash"
    } else {
        "the console up to the last restart"
    };
    format!("---- {file}: {what}, recorded {recorded} ----")
}

/// KFENCE's reports in a kernel log, taken from its lines as they go by:
/// a kept log can be 100 MB, and is never in memory whole.
#[derive(Debug, Default)]
pub struct Reports {
    count: usize,
    /// The last `keep` lines of them, each report under `heading`.
    lines: VecDeque<Vec<u8>>,
    keep: usize,
    heading: String,
    /// The most lines the report that's being read still has.
    left: u32,
}

impl Reports {
    /// None yet; their last `keep` lines are kept.
    pub fn new(heading: String, keep: usize) -> Self {
        Self {
            keep,
            heading,
            ..Self::default()
        }
    }

    /// The log's next line. A report goes from the line that names it to
    /// the next row of `=`s, 200 lines at most (as the ucode plugin's awk
    /// had it).
    pub fn line(&mut self, line: &[u8]) {
        if has(line, KFENCE) {
            self.count = self.count.saturating_add(1);
            self.left = 200;
            self.lines.push_back(self.heading.clone().into_bytes());
        }
        if self.left > 0 {
            self.left = if line.ends_with(b"====================") {
                0
            } else {
                self.left.saturating_sub(1)
            };
            self.lines.push_back(line.to_vec());
        }
        while self.lines.len() > self.keep {
            drop(self.lines.pop_front());
        }
    }

    /// How many reports there were.
    pub const fn count(&self) -> usize {
        self.count
    }

    /// The lines kept.
    pub fn into_lines(self) -> VecDeque<Vec<u8>> {
        self.lines
    }
}

/// Whether KFENCE is watching allocations now (its debugfs stats'
/// `enabled:`), from `/(^|\n)enabled: ([01])/`.
pub fn kfence_enabled(stats: &[u8]) -> Option<bool> {
    let candidates = std::iter::once(0)
        .filter(|_| stats.starts_with(b"enabled: "))
        .chain(memchr::memmem::find_iter(stats, b"\nenabled: ").map(|i| i.saturating_add(1)));
    for s in candidates {
        match stats.get(s.saturating_add(9)) {
            Some(b'1') => return Some(true),
            Some(b'0') => return Some(false),
            _ => {}
        }
    }
    None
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
    fn reads_and_their_size() {
        assert_eq!(wanted(None), 500);
        assert_eq!(wanted(Some(0)), 500);
        assert_eq!(wanted(Some(-3)), 500);
        assert_eq!(wanted(Some(5000)), 5000);
        assert_eq!(wanted(Some(5001)), 500);
        assert_eq!(wanted(Some(5_000_000_000)), 500);
        let long: Vec<String> = (0..5000)
            .map(|i| format!("{i:04} {}", "x".repeat(245)))
            .collect();
        let (kept, cut) = newest(long);
        assert!(cut);
        assert!(kept.len() < 5000);
        assert!(kept.last().unwrap().starts_with("4999 "));
        let size: usize = kept.iter().map(|l| l.len() + 12).sum();
        assert!(size <= REPLY);
        let (kept, cut) = newest(vec!["a".into(), "b".into()]);
        assert_eq!((kept, cut), (vec!["a".to_owned(), "b".to_owned()], false));
    }

    #[test]
    fn the_last_lines_that_say_something() {
        let any = |_: &[u8]| true;
        assert_eq!(last(b"a\nb\nc\n", 2, any), [b"b", b"c"]);
        assert_eq!(last(b"a\nb\nc", 2, any), [b"b", b"c"]);
        assert_eq!(last(b"a\nb\n", 5, any), [b"a", b"b"]);
        // neither an empty line nor one left out takes another's place
        assert_eq!(last(b"\na\n\n\nb\n\n", 2, any), [b"a", b"b"]);
        assert_eq!(last(b"a\nb\n\nc\nx\nx\n", 2, |l| l != b"x"), [b"b", b"c"]);
        assert_eq!(last(b"a\n", 0, any), [b""; 0]);
        assert_eq!(last(b"", 3, any), [b""; 0]);
        assert_eq!(
            nonempty(b"\na\n\nb\n").collect::<Vec<_>>(),
            vec![&b"a"[..], b"b"]
        );
    }

    #[test]
    fn crashes_and_kfence() {
        let names = vec![
            "dmesg-ramoops-1".to_owned(),
            "console-ramoops-0".to_owned(),
            "dmesg-ramoops-0".to_owned(),
            "dmesg-ramoops-x".to_owned(),
            "pmsg-ramoops-0".to_owned(),
        ];
        assert_eq!(
            crash_files(&names),
            ["console-ramoops-0", "dmesg-ramoops-0", "dmesg-ramoops-1"]
        );
        let log = b"x\n[ 1.0] ==================================================================\n[ 1.0] BUG: KFENCE: use-after-free read in f+0x10/0x20\n[ 1.0] Use-after-free read at 0x0 (in kfence-#7):\n\n[ 1.0] f+0x10/0x20\n[ 1.0] ==================================================================\n[ 2.0] after\n";
        let reports = |log: &[u8], keep: usize| {
            let mut r = Reports::new("@@".into(), keep);
            nonempty(log).for_each(|l| r.line(l));
            let lines: Vec<String> = r
                .lines
                .iter()
                .map(|l| String::from_utf8_lossy(l).into_owned())
                .collect();
            (r.count(), lines)
        };
        let (count, got) = reports(log, 100);
        assert_eq!(count, 1);
        assert_eq!(
            got,
            [
                "@@",
                "[ 1.0] BUG: KFENCE: use-after-free read in f+0x10/0x20",
                "[ 1.0] Use-after-free read at 0x0 (in kfence-#7):",
                "[ 1.0] f+0x10/0x20",
                "[ 1.0] =================================================================="
            ]
        );
        // only the last lines are kept, or none; every report counts
        assert_eq!(reports(log, 2).1, got[3..]);
        let twice = [log.as_slice(), log].concat();
        assert_eq!(reports(&twice, 0), (2, Vec::new()));
        // one whose end was cut off: 200 lines of it
        let cut = [b"BUG: KFENCE: x\n".as_slice(), &b"y\n".repeat(500)].concat();
        assert_eq!(reports(&cut, 1000).1.len(), 201);
        assert_eq!(
            kfence_enabled(b"enabled: 1\ncurrently allocated: 3\n"),
            Some(true)
        );
        assert_eq!(kfence_enabled(b"x: 1\nenabled: 0\n"), Some(false));
        assert_eq!(kfence_enabled(b"xenabled: 1\n"), None);
        assert_eq!(kfence_enabled(b"enabled: ?\nenabled: 1\n"), Some(true));
        assert_eq!(
            crash_heading("dmesg-ramoops-0", "Monday"),
            "---- dmesg-ramoops-0: the kernel log of a crash, recorded Monday ----"
        );
        assert_eq!(
            crash_heading("console-ramoops-0", "Monday"),
            "---- console-ramoops-0: the console up to the last restart, recorded Monday ----"
        );
        assert_eq!(kfence_enabled(b""), None);
    }

    proptest! {
        #[test]
        fn never_panic(bytes in prop::collection::vec(any::<u8>(), 0..400), n in 0_usize..20) {
            let all: Vec<&[u8]> = nonempty(&bytes).collect();
            let from = all.len().saturating_sub(n);
            prop_assert_eq!(last(&bytes, n, |_| true), &all[from..]);
            let _ = kfence_enabled(&bytes);
        }
    }
}
