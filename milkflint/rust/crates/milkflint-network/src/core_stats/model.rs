//! The core object's readings from the kernel's text, as
//! `files/rpcd.uc` read them, without input or output.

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
        let digits = |x: &str| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit());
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
            if num.is_empty()
                || !num.bytes().all(|b| b.is_ascii_digit())
                || f.len() < ncpu.saturating_add(3)
            {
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
    let s: Vec<&str> = schedstat.split(' ').collect();
    let sched_ok = s.len() >= 3
        && s.iter().take(3).enumerate().all(|(i, x)| {
            let x = if i == 2 {
                x.split(|c: char| !c.is_ascii_digit())
                    .next()
                    .unwrap_or_default()
            } else {
                x
            };
            !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit())
        });
    let third = s.get(2).map(|x| {
        x.split(|c: char| !c.is_ascii_digit())
            .next()
            .unwrap_or_default()
    });
    json!({
        "name": comm, "pid": pid, "cpus": cpus_allowed(status), "time": time,
        "wait": if sched_ok { Value::from(int_of(s.get(1))) } else { Value::Null },
        "runs": if sched_ok { Value::from(third.map_or(0, |t| uc::to_number(t).as_i64().unwrap_or(0))) } else { Value::Null },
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
    for line in text.split('\n') {
        let t = line.trim_start_matches([' ', '\t']);
        let Some((idx, row)) = t.split_once(':') else {
            continue;
        };
        if idx.is_empty() || !idx.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let row = row.trim_start_matches([' ', '\t']);
        if row.len() == t.len().saturating_sub(idx.len()).saturating_sub(1)
            || row.is_empty()
            || !row
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b' ' || b == b'\t')
        {
            continue;
        }
        for r in fields(row) {
            if let Some(slot) = r.parse::<usize>().ok().and_then(|r| table.get_mut(r)) {
                *slot = slot.saturating_add(1);
            }
        }
    }
    let hash = text.match_indices('\n').find_map(|(i, _)| {
        let line = text.get(i.saturating_add(1)..)?;
        let ws = line
            .bytes()
            .take_while(|b| *b == b' ' || *b == b'\t')
            .count();
        if ws == 0 {
            return None;
        }
        let name_part = line.get(ws..)?;
        let name: String = name_part
            .chars()
            .take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-')
            .collect();
        (!name.is_empty() && name_part.get(name.len()..)?.starts_with(": on")).then_some(name)
    });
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
    let mut args: Vec<String> = raw
        .split('\0')
        .filter(|a| !a.is_empty())
        .map(str::to_owned)
        .collect();
    let mut i = 0;
    while i < args.len() {
        let next = i.saturating_add(1);
        let set = args.get(i).and_then(|a| secret_set(a).map(str::to_owned));
        if let Some(head) = set {
            if let Some(a) = args.get_mut(i) {
                *a = format!("{head}{HIDDEN}");
            }
        } else if next < args.len() && args.get(i).is_some_and(|a| secret_word(a)) {
            if let Some(a) = args.get_mut(next) {
                HIDDEN.clone_into(a);
            }
            i = next;
        }
        i = i.saturating_add(1);
    }
    let mut line = args.join(" ");
    if line.len() > 1024 {
        let mut end = 1024;
        while !line.is_char_boundary(end) {
            end = end.saturating_sub(1);
        }
        line.truncate(end);
    }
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
        "rtt_interval": number("rtt_interval"),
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
        assert_eq!(cpu_list("a,2-x,7"), vec![7]);
        assert_eq!(cpu_list("0-4294967295").len(), (MAX_CPUS + 1) as usize);
        assert_eq!(cpu_mask("e"), vec![1, 2, 3]);
        assert_eq!(cpu_mask("00000000,0000000f\n"), vec![0, 1, 2, 3]);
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
            ("rtt_interval", "200\n"),
            (
                "rtt_stats",
                "conns=23 wan=900 lan=850 syn=40 evict=0 full=0 late=1 clash=0 slots=8192 iv_short=5\n",
            ),
            ("rwnd_stats", "conns=3 acks=100 rewritten=60 start=4\n"),
        ]);
        assert_eq!(
            v,
            json!({"track": true, "wan": ["pppoe-wan", "eth1.7"], "rwnd_clamp": 2, "rtt_interval": 200, "conns": 23, "held": 3})
        );
    }

    #[test]
    fn cake_rtt_counts_only_while_on() {
        let (v, read) = cake(&[
            ("rtt_track", "N\n"),
            ("rtt_wan", "\n"),
            ("rwnd_clamp", "0\n"),
            ("rtt_interval", "0\n"),
            ("rtt_stats", "conns=0\n"),
            ("rwnd_stats", "conns=0\n"),
        ]);
        assert_eq!(
            v,
            json!({"track": false, "wan": [], "rwnd_clamp": 0, "rtt_interval": 0, "conns": null, "held": null})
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
            json!({"track": null, "wan": null, "rwnd_clamp": null, "rtt_interval": null, "conns": null, "held": null})
        );
        // rtt_track alone (no rwnd_clamp, rtt_interval in this module)
        let (v, _) = cake(&[("rtt_track", "Y\n"), ("rtt_stats", "junk\n")]);
        assert_eq!(
            v,
            json!({"track": true, "wan": null, "rwnd_clamp": null, "rtt_interval": null, "conns": null, "held": null})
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
