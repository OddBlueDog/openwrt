//! The DNS log's lookups, timed.
//!
//! dnsmasq's `log-queries=extra` lines timed from the device's question to
//! dnsmasq's answer (logd's millisecond times), each slow, failed or
//! unanswered one a line, and a summary every minute.

use std::collections::HashMap;

use super::fmt::{add, took};
use super::lines::{failed_answer, lookup, query_type};

/// A lookup over this is slow.
pub const SLOW_MS: i64 = 500;
/// Devices ask again after a second or two and give up within about ten.
pub const LOST_MS: i64 = 10_000;

/// A question waiting for its answer.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Pending {
    /// When it was first a key (ucode's objects keep a key's place).
    seq: u64,
    ms: i64,
    name: Vec<u8>,
    qtype: Vec<u8>,
    client: Vec<u8>,
}

impl Pending {
    /// The same device asking the same.
    fn same(&self, other: &Self) -> bool {
        self.client == other.client && self.name == other.name && self.qtype == other.qtype
    }
}

/// Since the last summary.
#[derive(Debug, Clone, Default)]
struct Counts {
    asked: u64,
    local: u64,
    times: Vec<i64>,
    slow: u64,
    failed: u64,
    lost: u64,
}

/// A line for the DNS log: its level and text.
pub type Line = (&'static str, Vec<u8>);

/// The DNS log's state.
#[derive(Debug, Default)]
pub struct Dns {
    pending: HashMap<Vec<u8>, Pending>,
    next_seq: u64,
    /// Address: the device's name, from the DHCP leases.
    hosts: HashMap<Vec<u8>, Vec<u8>>,
    counts: Counts,
    since: i64,
}

/// `<a><b>...` as one byte string.
fn cat(parts: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(parts.iter().map(|p| p.len()).sum());
    for p in parts {
        out.extend_from_slice(p);
    }
    out
}

impl Dns {
    /// Starts counting at `now` (epoch s).
    pub fn new(now: i64) -> Self {
        Self {
            since: now,
            ..Self::default()
        }
    }

    /// The device names, from `/tmp/dhcp.leases`.
    pub fn read_hosts(&mut self, leases: &[u8]) {
        self.hosts.clear();
        for line in leases.split(|b| *b == b'\n') {
            let f: Vec<&[u8]> = line.split(|b| *b == b' ').collect();
            if let (Some(ip), Some(name)) = (f.get(2), f.get(3))
                && *name != b"*"
            {
                drop(self.hosts.insert(ip.to_vec(), name.to_vec()));
            }
        }
    }

    /// "the router", "laptop 192.168.1.5", "192.168.1.6".
    fn who(&self, ip: &[u8]) -> Vec<u8> {
        if ip == b"127.0.0.1" || ip == b"::1" {
            return b"the router".to_vec();
        }
        self.hosts
            .get(ip)
            .filter(|n| !n.is_empty())
            .map_or_else(|| ip.to_vec(), |name| cat(&[name, b" ", ip]))
    }

    /// A line dnsmasq wrote (`msg`, at `ms`): whether it is one of its
    /// lookup lines (they stay out of the system log), and the DNS log's
    /// lines it makes. Timed only when `live` (not the RAM buffer's past).
    pub fn line(&mut self, ms: i64, msg: &[u8], live: bool, out: &mut Vec<Line>) -> bool {
        let Some(m) = lookup(msg) else {
            return false;
        };
        if !live {
            return true;
        }
        if let Some(asked_for) = query_type(m.what) {
            self.counts.asked = self.counts.asked.saturating_add(1);
            // ucode's object keeps the key where it was
            let existing = self.pending.get(m.id).map(|old| old.seq);
            let seq = existing.unwrap_or_else(|| {
                self.next_seq = self.next_seq.saturating_add(1);
                self.next_seq
            });
            drop(self.pending.insert(
                m.id.to_vec(),
                Pending {
                    seq,
                    ms,
                    name: m.name.to_vec(),
                    qtype: asked_for.to_vec(),
                    client: m.client.to_vec(),
                },
            ));
            return true;
        }
        if m.word != Some(b"is") {
            return true;
        }
        let Some(p) = self.pending.remove(m.id) else {
            return true;
        };
        // the device asking the same again gets a new number: the wait is
        // from its first ask
        let mut first = p.ms;
        let mut times: u64 = 1;
        self.pending.retain(|_, o| {
            if o.same(&p) {
                first = first.min(o.ms);
                times = times.saturating_add(1);
                false
            } else {
                true
            }
        });
        // (nothing, where the clock was set back meanwhile)
        let took_ms = ms.saturating_sub(first).max(0);
        let asked = if times > 1 {
            format!(" (asked {times} times)").into_bytes()
        } else {
            Vec::new()
        };
        let more = m.more.unwrap_or_default();
        let who = self.who(&p.client);
        // dnsmasq couldn't ask its servers ("config error is REFUSED (EDE:
        // network error)"), or they failed
        if failed_answer(more) {
            self.counts.failed = self.counts.failed.saturating_add(1);
            out.push((
                "warn",
                cat(&[
                    b"failed: ",
                    &p.name,
                    b" (",
                    &p.qtype,
                    b") for ",
                    &who,
                    b" after ",
                    took(took_ms).as_bytes(),
                    &asked,
                    b": ",
                    more,
                ]),
            ));
            return true;
        }
        if m.what != b"reply" {
            self.counts.local = self.counts.local.saturating_add(1);
            return true;
        }
        self.counts.times.push(took_ms);
        if took_ms > SLOW_MS {
            self.counts.slow = self.counts.slow.saturating_add(1);
            out.push((
                "warn",
                cat(&[
                    b"slow: ",
                    &p.name,
                    b" (",
                    &p.qtype,
                    b") for ",
                    &who,
                    b": ",
                    took(took_ms).as_bytes(),
                    &asked,
                    b", answer ",
                    more,
                ]),
            ));
        }
        true
    }

    /// Each sample (`now`, epoch s): the questions given up on, and once a
    /// minute the summary. Returns whether it was a minute (the leases are
    /// read again then).
    pub fn tick(&mut self, now: i64, out: &mut Vec<Line>) -> bool {
        let now_ms = now.saturating_mul(1000);
        // in the order ucode's object had them
        let mut gone: Vec<Pending> = Vec::new();
        self.pending.retain(|_, p| {
            let waited = now_ms.saturating_sub(p.ms);
            if waited >= LOST_MS {
                gone.push(p.clone());
            }
            // (nor one from a time still to come: the clock was set back)
            (-LOST_MS..LOST_MS).contains(&waited)
        });
        gone.sort_by_key(|p| p.seq);
        // a device asking again gets a new number: one line for them all
        let mut lost: Vec<(Pending, u64)> = Vec::new();
        for p in gone {
            match lost.iter_mut().find(|(first, _)| first.same(&p)) {
                Some((_, times)) => *times = times.saturating_add(1),
                None => lost.push((p, 1)),
            }
        }
        for (p, times) in lost {
            self.counts.lost = self.counts.lost.saturating_add(1);
            let mut text = cat(&[
                format!("not answered within {} s: ", LOST_MS / 1000).as_bytes(),
                &p.name,
                b" (",
                &p.qtype,
                b") for ",
                &self.who(&p.client),
            ]);
            if times > 1 {
                text.extend_from_slice(format!(" (asked {times} times)").as_bytes());
            }
            out.push(("warn", text));
        }
        if now < self.since {
            self.since = now;
        }
        let secs = now.saturating_sub(self.since);
        if secs < 60 {
            return false;
        }
        let d = &mut self.counts;
        if d.asked > 0 {
            d.times.sort_unstable();
            let n = d.times.len();
            let mut text = format!(
                "{} lookups in {secs} s: {} answered by the router",
                d.asked, d.local
            );
            if let (Some(mid), Some(last)) = (d.times.get(n / 2), d.times.last()) {
                add(
                    &mut text,
                    format_args!(
                        ", {n} from the internet (typically {}, slowest {})",
                        took(*mid),
                        took(*last)
                    ),
                );
            }
            for (k, what) in [
                (d.slow, "slow"),
                (d.failed, "failed"),
                (d.lost, "not answered"),
            ] {
                if k > 0 {
                    add(&mut text, format_args!(", {k} {what}"));
                }
            }
            let level = if d.slow > 0 || d.failed > 0 || d.lost > 0 {
                "warn"
            } else {
                "info"
            };
            out.push((level, text.into_bytes()));
        }
        self.counts = Counts::default();
        self.since = now;
        true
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

    fn texts(out: &[Line]) -> Vec<String> {
        out.iter()
            .map(|(l, t)| format!("{l} {}", String::from_utf8_lossy(t)))
            .collect()
    }

    /// Lines dnsmasq wrote, and the DNS log's lines from them.
    fn lookups() -> (Dns, Vec<Line>) {
        let mut d = Dns::new(1000);
        d.read_hosts(b"1795 aa:bb 192.168.1.5 laptop *\n1795 cc:dd 192.168.1.6 * *\n");
        let mut out = Vec::new();
        let base = 1_000_000;
        assert!(d.line(
            base,
            b"1 192.168.1.5/5000 query[A] a.com from 192.168.1.5",
            true,
            &mut out
        ));
        assert!(d.line(
            base + 1,
            b"1 192.168.1.5/5000 forwarded a.com to 127.0.0.1#5453",
            true,
            &mut out
        ));
        assert!(d.line(
            base + 730,
            b"1 192.168.1.5/5000 reply a.com is 1.2.3.4",
            true,
            &mut out
        ));
        assert!(d.line(
            base,
            b"2 192.168.1.6/5000 query[AAAA] b.com from 192.168.1.6",
            true,
            &mut out
        ));
        assert!(d.line(
            base + 2,
            b"2 192.168.1.6/5000 cached b.com is ::1",
            true,
            &mut out
        ));
        assert!(d.line(
            base,
            b"3 127.0.0.1/5000 query[A] c.com from 127.0.0.1",
            true,
            &mut out
        ));
        assert!(d.line(
            base + 1500,
            b"3 127.0.0.1/5000 config c.com is REFUSED (EDE: network error)",
            true,
            &mut out
        ));
        // asked twice, answered once: timed from the first ask
        assert!(d.line(
            base,
            b"4 192.168.1.5/5000 query[A] d.com from 192.168.1.5",
            true,
            &mut out
        ));
        assert!(d.line(
            base + 900,
            b"5 192.168.1.5/5001 query[A] d.com from 192.168.1.5",
            true,
            &mut out
        ));
        assert!(d.line(
            base + 1200,
            b"5 192.168.1.5/5001 reply d.com is 1.1.1.1",
            true,
            &mut out
        ));
        // never answered
        assert!(d.line(
            base,
            b"6 10.0.0.9/5000 query[A] e.com from 10.0.0.9",
            true,
            &mut out
        ));
        assert!(d.line(
            base + 10,
            b"7 10.0.0.9/5001 query[A] e.com from 10.0.0.9",
            true,
            &mut out
        ));
        assert!(!d.line(base, b"started, version 2.91", true, &mut out));
        assert!(d.line(
            base,
            b"8 10.0.0.9/5000 query[A] old.com from 10.0.0.9",
            false,
            &mut out
        ));
        assert_eq!(
            texts(&out),
            [
                "warn slow: a.com (A) for laptop 192.168.1.5: 730 ms, answer 1.2.3.4",
                "warn failed: c.com (A) for the router after 1.50 s: REFUSED (EDE: network error)",
                "warn slow: d.com (A) for laptop 192.168.1.5: 1.20 s (asked 2 times), answer 1.1.1.1",
            ]
        );
        (d, out)
    }

    #[test]
    fn slow_failed_local_and_lost() {
        let (mut d, mut out) = lookups();
        out.clear();
        assert!(!d.tick(1005, &mut out));
        assert_eq!(texts(&out), Vec::<String>::new());
        assert!(d.tick(1060, &mut out));
        assert_eq!(
            texts(&out),
            [
                "warn not answered within 10 s: e.com (A) for 10.0.0.9 (asked 2 times)",
                "warn 7 lookups in 60 s: 1 answered by the router, 2 from the internet (typically 1.20 s, slowest 1.20 s), 2 slow, 1 failed, 1 not answered",
            ]
        );
        out.clear();
        assert!(!d.tick(1070, &mut out));
        assert_eq!(out, Vec::<Line>::new());
    }

    #[test]
    fn answered_under_another_number_is_not_lost() {
        let mut d = Dns::new(0);
        let mut out = Vec::new();
        assert!(d.line(5_000, b"1 a/1 query[A] x from a", true, &mut out));
        assert!(d.line(5_100, b"2 a/2 query[A] x from a", true, &mut out));
        // the first number's answer: both settled (the second was removed)
        assert!(d.line(5_200, b"1 a/1 reply x is 1.2.3.4", true, &mut out));
        let _ = d.tick(100, &mut out);
        assert!(out.iter().all(|(_, t)| !t.starts_with(b"not answered")));
    }

    #[test]
    fn an_answer_settles_only_its_own_question() {
        let mut d = Dns::new(0);
        let mut out = Vec::new();
        assert!(d.line(5_000, b"1 a/1 query[A] x from a", true, &mut out));
        assert!(d.line(5_000, b"2 b/1 query[A] x from b", true, &mut out));
        // one whose question came before this started
        assert!(d.line(5_100, b"9 c/1 reply y is 1.2.3.4", true, &mut out));
        assert!(d.line(5_200, b"1 a/1 reply x is 1.2.3.4", true, &mut out));
        assert_eq!(out, Vec::<Line>::new());
        assert!(!d.tick(20, &mut out));
        assert_eq!(texts(&out), ["warn not answered within 10 s: x (A) for b"]);
    }

    #[test]
    fn questions_from_before_the_clock_was_set_back() {
        let mut d = Dns::new(5000);
        let mut out = Vec::new();
        assert!(d.line(5_000_000, b"1 a/1 query[A] x from a", true, &mut out));
        assert!(d.line(5_000_000, b"2 b/1 query[A] y from b", true, &mut out));
        // an hour back: how long one took can't be told, and the other isn't
        // waited for until the clock has caught up
        assert!(d.line(1_400_000, b"1 a/1 reply x is 1.2.3.4", true, &mut out));
        assert!(!d.tick(1400, &mut out));
        assert!(d.tick(5020, &mut out));
        assert_eq!(
            texts(&out),
            [
                "info 2 lookups in 3620 s: 0 answered by the router, 1 from the internet (typically 0 ms, slowest 0 ms)"
            ]
        );
    }

    #[test]
    fn a_question_after_the_clock_was_set_back_can_be_lost() {
        let mut d = Dns::new(5000);
        let mut out = Vec::new();
        assert!(d.line(5_000_000, b"1 a/1 query[A] x from a", true, &mut out));
        assert!(d.line(5_000_020, b"1 a/1 reply x is 1.2.3.4", true, &mut out));
        // an hour back: that answer isn't this question's
        assert!(d.line(1_400_000, b"2 a/2 query[A] x from a", true, &mut out));
        assert!(!d.tick(1410, &mut out));
        assert_eq!(texts(&out), ["warn not answered within 10 s: x (A) for a"]);
    }
}
