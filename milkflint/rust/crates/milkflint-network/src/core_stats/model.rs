//! The core object's readings from the kernel's text, as
//! `files/rpcd.uc` read them, without input or output.

use milkflint_core::names::digits;
use milkflint_core::uc::{self, Num};
use serde_json::{Value, json};

/// The most CPUs a list or mask expands to (the ucode had no bound: a range
/// like `0-4294967295` would have run for ever).
pub const MAX_CPUS: u32 = 1024;
/// The most RSS rings read from `ethtool -x` (likewise unbounded before).
pub const MAX_RINGS: usize = 1024;

/// ucode's `split(trim(s), /[ \t]+/)`.
pub fn fields(line: &str) -> Vec<&str> {
    let t = line.trim();
    if t.is_empty() {
        return vec![""];
    }
    t.split([' ', '\t']).filter(|f| !f.is_empty()).collect()
}

/// `+f[i]` (missing: `+null`, 0) as an integer, NaN as 0.
fn int_of(f: Option<&&str>) -> i64 {
    f.map_or(Num::Int(0), |s| uc::to_number(s))
        .as_i64()
        .unwrap_or(0)
}

fn is_cpu_name(name: &str, with_digit: bool) -> bool {
    name.strip_prefix("cpu").is_some_and(|rest| {
        rest.bytes().all(|b| b.is_ascii_digit()) && (!with_digit || !rest.is_empty())
    })
}

/// Per-CPU jiffies from `/proc/stat`: `{ name, total, idle, softirq }`.
pub fn cpu_times(stat: &str) -> Vec<Value> {
    stat.split('\n')
        .filter_map(|line| {
            let f = fields(line);
            let name = *f.first()?;
            if !is_cpu_name(name, false) {
                return None;
            }
            let total = (1..=8)
                .take_while(|i| *i < f.len())
                .fold(0_i64, |acc, i| acc.saturating_add(int_of(f.get(i))));
            let idle = int_of(f.get(4)).saturating_add(int_of(f.get(5)));
            Some(json!({ "name": name, "total": total, "idle": idle, "softirq": int_of(f.get(7)) }))
        })
        .collect()
}

/// How many `cpuN ` lines `/proc/stat` has.
pub fn cpu_count(stat: &str) -> usize {
    stat.split('\n')
        .filter(|l| {
            l.split_once(' ')
                .is_some_and(|(name, _)| is_cpu_name(name, true))
        })
        .count()
}

/// CPU numbers from a kernel list (`1-3,5`).
pub fn cpu_list(s: &str) -> Vec<u32> {
    let mut out = Vec::new();
    for part in s.trim().split(',') {
        let (lo, hi) = part.split_once('-').unwrap_or((part, part));
        if !digits(lo) || !digits(hi) || part.matches('-').count() > 1 {
            continue;
        }
        let (Ok(lo), Ok(hi)) = (lo.parse::<u32>(), hi.parse::<u32>()) else {
            continue;
        };
        for c in lo..=hi.min(lo.saturating_add(MAX_CPUS)) {
            out.push(c);
        }
    }
    out
}

/// CPU numbers from a hex mask (`e`, `ff,ffffffff`).
pub fn cpu_mask(s: &str) -> Vec<u32> {
    let Some(mut mask) = uc::hex(&s.trim().replace(',', "")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut i = 0_u32;
    while mask > 0 && i < 64 {
        if mask & 1 == 1 {
            out.push(i);
        }
        mask >>= 1;
        i = i.saturating_add(1);
    }
    out
}

/// `Cpus_allowed_list:` from a `/proc/<pid>/status`.
pub fn cpus_allowed(status: &str) -> Vec<u32> {
    let Some(at) = status.find("Cpus_allowed_list:") else {
        return Vec::new();
    };
    let rest = status
        .get(at.saturating_add("Cpus_allowed_list:".len())..)
        .unwrap_or_default();
    let rest = rest.trim_start_matches([' ', '\t']);
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == ',' || c == '-'))
        .unwrap_or(rest.len());
    cpu_list(rest.get(..end).unwrap_or_default())
}

/// A line of `/proc/interrupts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Irq {
    /// The Linux number.
    pub irq: i64,
    /// The controller's number (the GIC's), NaN as `None`.
    pub gic: Option<i64>,
    /// Its name (the last field).
    pub name: String,
    /// Delivered so far, summed over the CPUs.
    pub count: i64,
}

/// The numbered lines of `/proc/interrupts`.
pub fn interrupts(text: &str) -> Vec<Irq> {
    let lines: Vec<&str> = text.split('\n').collect();
    let ncpu = fields(lines.first().copied().unwrap_or_default()).len();
    lines
        .iter()
        .filter_map(|line| {
            let f = fields(line);
            let first = *f.first()?;
            let num = first.strip_suffix(':')?;
            if !digits(num) || f.len() < ncpu.saturating_add(3) {
                return None;
            }
            let count = (1..=ncpu).fold(0_i64, |acc, i| acc.saturating_add(int_of(f.get(i))));
            let gic =
                uc::to_number(f.get(f.len().checked_sub(3)?).copied().unwrap_or_default()).as_i64();
            Some(Irq {
                irq: uc::to_number(num).as_i64().unwrap_or(0),
                gic,
                name: (*f.last()?).to_owned(),
                count,
            })
        })
        .collect()
}

/// The part of `/proc/<pid>/stat` after `"(comm) "` (field 3 onward).
pub fn proc_stat_after_comm(stat: &str) -> &str {
    stat.rfind(')')
        .and_then(|p| stat.get(p.saturating_add(2)..))
        .unwrap_or_default()
}

/// A kernel thread of a network driver, from `/proc/<pid>/{stat,status,schedstat}`.
pub fn net_thread(pid: i64, comm: &str, stat: &str, status: &str, schedstat: &str) -> Value {
    // after "(comm) ", whose name may have spaces: state is field 0, utime 11, stime 12
    let after = proc_stat_after_comm(stat);
    let f: Vec<&str> = after.split(' ').collect();
    let time = int_of(f.get(11)).saturating_add(int_of(f.get(12)));
    // its time on a CPU, its time waiting for one, and how often it ran
    let sched: Vec<Option<u64>> = schedstat
        .split_whitespace()
        .map(|n| n.parse().ok())
        .collect();
    let (wait, runs) = match sched.as_slice() {
        [Some(_), Some(wait), Some(runs), ..] => (Some(*wait), Some(*runs)),
        _ => (None, None),
    };
    json!({
        "name": comm, "pid": pid, "cpus": cpus_allowed(status), "time": time,
        "wait": wait, "runs": runs,
    })
}

/// Whether a thread's name belongs to a Wi-Fi driver (`mt76-tx*` or `napi/phyN-*`).
pub fn is_wifi_thread(comm: &str) -> bool {
    comm.starts_with("mt76-tx")
        || comm.strip_prefix("napi/phy").is_some_and(|r| {
            let digits = r.bytes().take_while(u8::is_ascii_digit).count();
            digits > 0 && r.as_bytes().get(digits) == Some(&b'-')
        })
}

/// Whether a thread's name is one of the network drivers'.
pub fn is_net_thread(comm: &str) -> bool {
    comm.starts_with("napi/mtk_eth-") || is_wifi_thread(comm)
}

/// `ethtool -x`'s RSS table: `{ dev, rings, table, hash }`, `None` without one.
pub fn rss_table(dev: &str, text: &str) -> Option<Value> {
    let rings: usize = text.match_indices("with ").find_map(|(at, k)| {
        let rest = text.get(at.saturating_add(k.len())..)?;
        let n = rest.bytes().take_while(u8::is_ascii_digit).count();
        if n == 0 || !rest.get(n..)?.starts_with(" RX ring") {
            return None;
        }
        rest.get(..n)?.parse().ok()
    })?;
    let mut table = vec![0_u64; rings.min(MAX_RINGS)];
    // "    8:      0     1 …": the first entry's number, then its row
    let rows = text.lines().filter_map(|line| {
        let mut row = line.split_whitespace();
        digits(row.next()?.strip_suffix(':')?).then_some(row)
    });
    for ring in rows.flatten().filter_map(|r| r.parse::<usize>().ok()) {
        if let Some(entries) = table.get_mut(ring) {
            *entries = entries.saturating_add(1);
        }
    }
    let hash = text
        .lines()
        .filter(|l| l.starts_with([' ', '\t']))
        .find_map(|l| l.trim().strip_suffix(": on"));
    Some(json!({ "dev": dev, "rings": rings, "table": table, "hash": hash }))
}

/// A password-like argument: the word after it is hidden.
fn secret_word(arg: &str) -> bool {
    let a = arg.trim_start_matches('-');
    let dashes = arg.len().saturating_sub(a.len());
    dashes <= 2
        && [
            "password", "passwd", "pass", "pwd", "secret", "psk", "key", "token",
        ]
        .iter()
        .any(|w| a.eq_ignore_ascii_case(w))
}

/// `--password=…`: the part up to `=`, when it is one.
fn secret_set(arg: &str) -> Option<&str> {
    let (head, _) = arg.split_once('=')?;
    secret_word(head).then_some(arg.get(..=head.len())?)
}

/// What stands in for a hidden word.
pub const HIDDEN: &str = "********";

/// A process's command line from `/proc/<pid>/cmdline`, its secrets hidden,
/// at most 1024 bytes (cut on a character).
pub fn command_line(raw: &str) -> String {
    let mut hide = false;
    let shown = raw.split('\0').filter(|a| !a.is_empty()).map(|arg| {
        if std::mem::take(&mut hide) {
            return HIDDEN.to_owned();
        }
        hide = secret_word(arg);
        secret_set(arg).map_or_else(|| arg.to_owned(), |head| format!("{head}{HIDDEN}"))
    });
    let mut line = shown.collect::<Vec<_>>().join(" ");
    line.truncate(line.floor_char_boundary(1024));
    line
}

/// The `PF_KTHREAD` flag of a kernel thread.
pub const PF_KTHREAD: i64 = 0x0020_0000;

/// A process from its `stat` (and, for a user process, its `status` and
/// `cmdline`), as the Processes sheet lists it.
pub fn process(
    pid: i64,
    stat: &str,
    status: Option<&str>,
    cmdline: Option<&str>,
    user_of: &dyn Fn(&str) -> String,
) -> Option<Value> {
    let open = stat.find('(')?;
    let close = stat.rfind(')')?;
    if close < open {
        return None;
    }
    let f: Vec<&str> = stat
        .get(close.saturating_add(2)..)
        .unwrap_or_default()
        .split(' ')
        .collect();
    let kernel = int_of(f.get(6)) & PF_KTHREAD != 0;
    let name = stat.get(open.saturating_add(1)..close).unwrap_or_default();
    let (user, rss, cmd) = if kernel {
        ("root".to_owned(), 0_i64, String::new())
    } else {
        let status = status.unwrap_or_default();
        let field = |key: &str| -> Option<String> {
            let at = status.find(&format!("\n{key}:"))?;
            let rest = status
                .get(at.saturating_add(key.len()).saturating_add(2)..)?
                .trim_start_matches([' ', '\t']);
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            (!digits.is_empty()).then_some(digits)
        };
        let user = field("Uid").map_or_else(String::new, |uid| user_of(&uid));
        let rss = field("VmRSS")
            .map_or(0, |kb| uc::to_number(&kb).as_i64().unwrap_or(0))
            .saturating_mul(1024);
        (user, rss, command_line(cmdline.unwrap_or_default()))
    };
    Some(json!({
        "pid": pid, "ppid": int_of(f.get(1)), "name": name, "state": f.first().copied().unwrap_or_default(),
        "ticks": int_of(f.get(11)).saturating_add(int_of(f.get(12))), "threads": int_of(f.get(17)),
        "start": int_of(f.get(19)), "kernel": kernel, "user": user, "rss": rss, "cmd": cmd,
    }))
}

/// `/etc/passwd`: uid → name.
pub fn user_names(passwd: &str) -> std::collections::HashMap<String, String> {
    passwd
        .split('\n')
        .filter_map(|line| {
            let f: Vec<&str> = line.split(':').collect();
            (f.len() > 2).then(|| {
                (
                    f.get(2).copied().unwrap_or_default().to_owned(),
                    f.first().copied().unwrap_or_default().to_owned(),
                )
            })
        })
        .collect()
}

/// A `/proc/meminfo` value in bytes (0 when it isn't there).
pub fn meminfo_bytes(meminfo: &str, key: &str) -> i64 {
    meminfo
        .split('\n')
        .find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix(':')))
        .map_or(0, |r| {
            let r = r.trim_start_matches([' ', '\t']);
            let d: String = r.chars().take_while(char::is_ascii_digit).collect();
            uc::to_number(&d).as_i64().unwrap_or(0)
        })
        .saturating_mul(1024)
}

/// A count from a line of `key=value` words (`rtt_stats`, `rwnd_stats`);
/// `None` without it.
pub fn stat_count(line: &str, key: &str) -> Option<u64> {
    line.split_whitespace()
        .find_map(|w| w.strip_prefix(key)?.strip_prefix('=')?.parse().ok())
}

/// `sch_cake`'s round-trip measurement and the two settings that use it.
///
/// From its module parameters: `read` gives a parameter's text, `None` where
/// the module has no such parameter (or isn't loaded), each then `null`. The
/// counts are read only while what they count is on, as each read scans the
/// module's table: `rtt_stats`' connections measured now while `rtt_track`
/// is, `rwnd_stats`' downloads held in the last second while `rwnd_clamp` is
/// as well.
pub fn cake_rtt(read: impl Fn(&str) -> Option<String>) -> Value {
    let track = read("rtt_track").and_then(|t| match t.trim() {
        "Y" | "1" => Some(true),
        "N" | "0" => Some(false),
        _ => None,
    });
    let number = |p: &str| read(p).and_then(|t| t.trim().parse::<u64>().ok());
    let clamp = number("rwnd_clamp");
    let wan = read("rtt_wan").map(|t| {
        t.split(',')
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    });
    let on = track == Some(true);
    let conns = on
        .then(|| read("rtt_stats").and_then(|s| stat_count(&s, "conns")))
        .flatten();
    let held = (on && clamp.is_some_and(|c| c > 0))
        .then(|| read("rwnd_stats").and_then(|s| stat_count(&s, "conns")))
        .flatten();
    json!({
        "track": track,
        "wan": wan,
        "rwnd_clamp": clamp,
        "conns": conns,
        "held": held,
    })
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

    #[test]
    fn cpu_times_as_the_vm() {
        let stat = "cpu  100 2 30 400 5 0 7 0 0 0\ncpu0 50 1 15 200 2 0 3 0 0 0\nintr 1 2 3\n";
        assert_eq!(
            Value::Array(cpu_times(stat)),
            json!([{"name": "cpu", "total": 544, "idle": 405, "softirq": 7},
                   {"name": "cpu0", "total": 271, "idle": 202, "softirq": 3}])
        );
        assert_eq!(cpu_count(stat), 1);
    }

    #[test]
    fn lists_and_masks() {
        assert_eq!(cpu_list("1-3,5"), vec![1, 2, 3, 5]);
        assert_eq!(cpu_list(" 0\n"), vec![0]);
        assert_eq!(cpu_list("a,2-x,3-1,7"), vec![7]);
        assert_eq!(cpu_list("1-2-3,4294967296,5"), vec![5]);
        assert_eq!(cpu_list("0-4294967295").len(), (MAX_CPUS + 1) as usize);
        assert_eq!(cpu_mask("e"), vec![1, 2, 3]);
        assert_eq!(cpu_mask("00000000,0000000f\n"), vec![0, 1, 2, 3]);
        assert_eq!(cpu_mask("1,00000001"), [0, 32]);
        assert_eq!(cpu_mask("0"), Vec::<u32>::new());
        assert_eq!(cpu_mask(""), Vec::<u32>::new());
        assert_eq!(
            cpus_allowed("Name:\tx\nCpus_allowed_list:\t0-1,3\nMems: 1\n"),
            vec![0, 1, 3]
        );
    }

    #[test]
    fn interrupts_as_proc_lists_them() {
        let t = "           CPU0       CPU1       \n 11:        530        522     GICv3  27 Level     arch_timer\n\
                 141:  10 20 GICv3 221 Level 15100000.ethernet\nIPI0: 1 2 Rescheduling interrupts\n";
        let irqs = interrupts(t);
        assert_eq!(irqs.len(), 2);
        assert_eq!(
            irqs[1],
            Irq {
                irq: 141,
                gic: Some(221),
                name: "15100000.ethernet".into(),
                count: 30
            }
        );
    }

    #[test]
    fn rss_from_ethtool() {
        let t = "RX flow hash indirection table for eth1 with 4 RX ring(s):\n    0:      0     1     2     3     0     1     2     3\n    8:      0     0     0     0\nRSS hash key:\nOperation not supported\nRSS hash function:\n    toeplitz: on\n    xor: off\n";
        assert_eq!(
            rss_table("eth1", t),
            Some(json!({"dev": "eth1", "rings": 4, "table": [6, 2, 2, 2], "hash": "toeplitz"}))
        );
        assert_eq!(rss_table("eth1", "Cannot get RX ring count"), None);
    }

    #[test]
    fn rss_rows_that_are_not_whole_numbers_count_what_is_there() {
        // CRLF, a ring the port doesn't have, a word, and a hash that's off
        let t = "table for eth1 with 2 RX ring(s):\r\n    0:  0 1 7 x 1\r\nx: 0\n:\n\n8:\nkey: 0\n    toeplitz: off\n";
        assert_eq!(
            rss_table("eth1", t),
            Some(json!({"dev": "eth1", "rings": 2, "table": [1, 2], "hash": null}))
        );
        // a number of rings no port has: only so many are kept
        let t = "with 4294967295 RX ring(s):\n 0: 0 0\n";
        let table = rss_table("eth1", t).unwrap();
        assert_eq!(table["table"].as_array().unwrap().len(), MAX_RINGS);
        assert_eq!(table["table"][0], 2);
        assert_eq!(rss_table("eth1", "with some RX ring(s)"), None);
        assert_eq!(rss_table("eth1", "with 4 TX ring(s)"), None);
    }

    #[test]
    fn a_threads_times_need_all_three_numbers() {
        let stat = "31 (mt76-tx phy0) S 2 0 0 0 -1 0 0 0 0 0 3 4 0 0 20 0 1 0 1 0 0";
        let status = "Name:\tx\nCpus_allowed_list:\t0-1\n";
        assert_eq!(
            net_thread(31, "mt76-tx phy0", stat, status, "100 20 3\n"),
            json!({"name": "mt76-tx phy0", "pid": 31, "cpus": [0, 1], "time": 7, "wait": 20, "runs": 3})
        );
        for schedstat in ["", "100 20\n", "100 x 3\n", "x 20 3\n", "100 20 -3\n"] {
            let t = net_thread(31, "mt76-tx phy0", stat, status, schedstat);
            assert_eq!(
                (&t["wait"], &t["runs"]),
                (&Value::Null, &Value::Null),
                "{schedstat:?}"
            );
        }
        // gone between two reads
        assert_eq!(
            net_thread(31, "x", "", "", ""),
            json!({"name": "x", "pid": 31, "cpus": [], "time": 0, "wait": null, "runs": null})
        );
    }

    #[test]
    fn a_long_command_line_ends_on_a_character() {
        let line = command_line(&format!("a{}\0b\0", "\u{e9}".repeat(600)));
        assert_eq!(line, format!("a{}", "\u{e9}".repeat(511)));
        assert_eq!(command_line(""), "");
        assert_eq!(command_line("\0\0sh\0\0-c\0"), "sh -c");
        // a secret's word with nothing after it hides nothing
        assert_eq!(command_line("x\0--token\0"), "x --token");
    }

    #[test]
    fn names_and_memory() {
        let names = user_names("root:x:0:0:root:/root:/bin/ash\n\nbad\nnobody:*:65534:65534\n");
        assert_eq!(names.len(), 2);
        assert_eq!(
            (names["0"].as_str(), names["65534"].as_str()),
            ("root", "nobody")
        );
        let meminfo = "MemTotal:        1024 kB\nMemFree:     x kB\nMemAvailable:\t 512 kB\n";
        assert_eq!(meminfo_bytes(meminfo, "MemTotal"), 1024 * 1024);
        assert_eq!(meminfo_bytes(meminfo, "MemAvailable"), 512 * 1024);
        assert_eq!(meminfo_bytes(meminfo, "MemFree"), 0);
        assert_eq!(meminfo_bytes(meminfo, "Mem"), 0);
    }

    #[test]
    fn secrets_hidden() {
        assert_eq!(
            command_line("pppd\0password\0hunter2\0nodetach\0"),
            "pppd password ******** nodetach"
        );
        assert_eq!(
            command_line("x\0--psk=abc\0-KEY\0v\0key\0"),
            "x --psk=******** -KEY ******** key"
        );
        assert_eq!(command_line("a\0---password\0b\0"), "a ---password b");
    }

    #[test]
    fn processes_from_stat() {
        let stat = "1234 (my (odd) name) S 1 1234 1234 0 -1 4194560 10 0 0 0 7 3 0 0 20 0 2 0 555 1000 100";
        let p = process(
            1234,
            stat,
            Some("Name:\tx\nUid:\t0\t0\t0\t0\nVmRSS:\t   12 kB\n"),
            Some("/bin/x\0-v\0"),
            &|u| if u == "0" { "root".into() } else { u.into() },
        )
        .unwrap();
        assert_eq!(
            p,
            json!({"pid": 1234, "ppid": 1, "name": "my (odd) name", "state": "S", "ticks": 10, "threads": 2, "start": 555, "kernel": false, "user": "root", "rss": 12288, "cmd": "/bin/x -v"})
        );
        let k = "2 (kthreadd) S 0 0 0 0 -1 2129984 0 0 0 0 0 0 0 0 20 0 1 0 1 0 0";
        assert_eq!(
            process(2, k, None, None, &|u| u.into()).unwrap()["kernel"],
            true
        );
        assert_eq!(process(9, "gone", None, None, &|u| u.into()), None);
        assert_eq!(process(9, ") (", None, None, &|u| u.into()), None);
    }

    /// A pretend `sch_cake`: its parameters' texts, and which were read
    fn cake(params: &[(&str, &str)]) -> (Value, Vec<String>) {
        let read = std::cell::RefCell::new(Vec::new());
        let v = cake_rtt(|p| {
            read.borrow_mut().push(p.to_owned());
            params
                .iter()
                .find(|(k, _)| *k == p)
                .map(|(_, t)| (*t).to_owned())
        });
        (v, read.into_inner())
    }

    #[test]
    fn cake_rtt_on_with_both() {
        let (v, _) = cake(&[
            ("rtt_track", "Y\n"),
            ("rtt_wan", "pppoe-wan,eth1.7\n"),
            ("rwnd_clamp", "2\n"),
            (
                "rtt_stats",
                "conns=23 wan=900 lan=850 syn=40 evict=0 full=0 late=1 clash=0 slots=8192\n",
            ),
            ("rwnd_stats", "conns=3 acks=100 rewritten=60 start=4\n"),
        ]);
        assert_eq!(
            v,
            json!({"track": true, "wan": ["pppoe-wan", "eth1.7"], "rwnd_clamp": 2, "conns": 23, "held": 3})
        );
    }

    #[test]
    fn cake_rtt_counts_only_while_on() {
        let (v, read) = cake(&[
            ("rtt_track", "N\n"),
            ("rtt_wan", "\n"),
            ("rwnd_clamp", "0\n"),
            ("rtt_stats", "conns=0\n"),
            ("rwnd_stats", "conns=0\n"),
        ]);
        assert_eq!(
            v,
            json!({"track": false, "wan": [], "rwnd_clamp": 0, "conns": null, "held": null})
        );
        assert!(!read.iter().any(|p| p.ends_with("_stats")), "{read:?}");
        // measuring, the receive-window setting off: its table isn't scanned
        let (v, read) = cake(&[
            ("rtt_track", "Y\n"),
            ("rwnd_clamp", "0\n"),
            ("rtt_stats", "conns=7\n"),
        ]);
        assert_eq!((&v["conns"], &v["held"]), (&json!(7), &Value::Null));
        assert!(!read.iter().any(|p| p == "rwnd_stats"), "{read:?}");
    }

    #[test]
    fn cake_rtt_without_the_parameters() {
        let (v, _) = cake(&[]);
        assert_eq!(
            v,
            json!({"track": null, "wan": null, "rwnd_clamp": null, "conns": null, "held": null})
        );
        // rtt_track alone (no rwnd_clamp in this module)
        let (v, _) = cake(&[("rtt_track", "Y\n"), ("rtt_stats", "junk\n")]);
        assert_eq!(
            v,
            json!({"track": true, "wan": null, "rwnd_clamp": null, "conns": null, "held": null})
        );
        assert_eq!(stat_count("connsx=1 conns=2", "conns"), Some(2));
        assert_eq!(stat_count("conns=-1", "conns"), None);
    }

    proptest! {
        #[test]
        fn parsers_never_panic(s in "\\PC{0,300}") {
            let _ = cpu_times(&s);
            let _ = cpu_list(&s);
            let _ = cpu_mask(&s);
            let _ = interrupts(&s);
            let _ = rss_table("x", &s);
            let _ = command_line(&s);
            let _ = process(1, &s, Some(&s), Some(&s), &|u| u.into());
            let _ = net_thread(1, "x", &s, &s, &s);
            let _ = stat_count(&s, "conns");
            let _ = cake_rtt(|_| Some(s.clone()));
        }
    }
}
