//! `milkflint.logs`' rules: which lines a read gives, how many fit in one
//! ubus reply, the crash reports and the memory errors KFENCE caught.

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

/// `tail -n <n>` of `text`: its last `n` lines (a last line without its
/// newline counts).
pub fn tail(text: &[u8], n: usize) -> &[u8] {
    if n == 0 {
        return &[];
    }
    // the newlines that end lines, from the end; a final newline ends the
    // last line rather than starting another
    let body = text.strip_suffix(b"\n").unwrap_or(text);
    let mut seen = 0_usize;
    for (i, b) in body.iter().enumerate().rev() {
        if *b == b'\n' {
            seen = seen.saturating_add(1);
            if seen == n {
                return text.get(i.saturating_add(1)..).unwrap_or_default();
            }
        }
    }
    text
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

/// How many lines of a kernel log name a KFENCE report (`grep -c`).
pub fn kfence_count(log: &[u8]) -> usize {
    log.split(|b| *b == b'\n')
        .filter(|l| has(l, KFENCE))
        .count()
}

/// Each KFENCE report whole, under a heading.
///
/// The lines the ucode plugin's awk printed (`/BUG: KFENCE: / { print "@@"; p = 200 } p > 0 { print;
/// p-- } p > 0 && /====================$/ { p = 0 }`), the `@@` marks
/// replaced by `heading`, empty lines left out.
pub fn kfence_reports<'a>(
    lines: impl IntoIterator<Item = &'a [u8]>,
    heading: &str,
) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut p = 0_u32;
    for line in lines {
        if has(line, KFENCE) {
            out.push(heading.as_bytes().to_vec());
            p = 200;
        }
        if p > 0 {
            if !line.is_empty() {
                out.push(line.to_vec());
            }
            p = p.saturating_sub(1);
        }
        if p > 0 && line.ends_with(b"====================") {
            p = 0;
        }
    }
    out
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
    fn tail_as_busybox() {
        assert_eq!(tail(b"a\nb\nc\n", 2), b"b\nc\n");
        assert_eq!(tail(b"a\nb\nc", 2), b"b\nc");
        assert_eq!(tail(b"a\nb\n", 5), b"a\nb\n");
        assert_eq!(tail(b"a\n\n\nb\n", 2), b"\nb\n");
        assert_eq!(tail(b"", 3), b"");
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
        assert_eq!(kfence_count(log), 1);
        let body = log.strip_suffix(b"\n").unwrap_or(log);
        let got = kfence_reports(body.split(|b| *b == b'\n'), "@@");
        let got: Vec<String> = got
            .iter()
            .map(|l| String::from_utf8_lossy(l).into_owned())
            .collect();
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
        assert_eq!(
            kfence_enabled(b"enabled: 1\ncurrently allocated: 3\n"),
            Some(true)
        );
        assert_eq!(kfence_enabled(b"x: 1\nenabled: 0\n"), Some(false));
        assert_eq!(kfence_enabled(b"xenabled: 1\n"), None);
        assert_eq!(kfence_enabled(b""), None);
    }

    proptest! {
        #[test]
        fn never_panic(bytes in prop::collection::vec(any::<u8>(), 0..400), n in 0_usize..20) {
            let _ = tail(&bytes, n);
            let _ = kfence_reports(bytes.split(|b| *b == b'\n'), "h");
            let _ = kfence_count(&bytes);
            let _ = kfence_enabled(&bytes);
        }
    }
}
