//! Timings of the DNS filter's blocks on real lists, on the code that
//! ships.
//!
//! ```text
//! cargo run --release -p mfdns-bench -- <list file>...
//! ```
//!
//! Prefix a path with `allow:` for an allowlist. Other files are blocklists.
//! The workload uses names from the lists, with familiar host prefixes on
//! 15% and synthetic misses for the rest. Parsing and building are timed
//! once. The other figures use the best of three passes, in nanoseconds
//! for one operation.
//!
//! The numbers that matter are the router's: build with
//! `--target aarch64-unknown-linux-musl`, copy the binary and a list to
//! the router's `/tmp`, run it under `nice -n 19`, and remove both.
//! Figures from a router of our own stay out of tracked text.

#![forbid(unsafe_code)]

use core::hint::black_box;
use core::time::Duration;
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use mfdns_build::{Builder, Dialect, Limits, ListSpec, Role, TopLevel};
use mfdns_index::{Domain, Exact, Index, MAX_DOMAIN, SipKey};
use mfdns_policy::{
    Action, Apps, BlockedWith, Filtering, Mode, Policy, Profile, Profiles, Settings, Switch,
};
use mfdns_rules::{Item, Scope, parse_line};
use mfdns_stats::{Keep, Levels, Lookup, Outcome, Stats};
use mfdns_sys::clock::Clock;
use mfdns_wire::{Query, REPLY_MAX, Ttl};

/// The largest list file read.
const FILE_LIMIT: u64 = 256 * 1024 * 1024;

/// How many names are asked in a pass.
const QUERIES: usize = 200_000;

/// The most rule names kept to make queries from.
const SAMPLE: usize = 100_000;

/// How every list is read.
const DIALECT: Dialect = Dialect {
    plain: Scope::Host,
    top_level: TopLevel::Refuse,
};

/// What the host names of real traffic have in front of the name a rule
/// is on, with how often, in percent.
const PREFIXES: [(&str, u64); 6] = [
    ("", 20),
    ("www.", 30),
    ("api.", 15),
    ("cdn-7.edge.", 15),
    ("e1234.dscb.", 12),
    ("a.b.c.", 8),
];

/// A small generator of numbers that look random and are the same on
/// every run, so that two runs time the same work.
struct Xorshift(u64);

impl Xorshift {
    const fn next(&mut self) -> u64 {
        self.0 ^= self.0.wrapping_shl(13);
        self.0 ^= self.0.wrapping_shr(7);
        self.0 ^= self.0.wrapping_shl(17);
        self.0
    }

    /// A number under `bound`, which is not zero.
    fn under(&mut self, bound: usize) -> usize {
        let bound = u64::try_from(bound).unwrap_or(u64::MAX).max(1);
        usize::try_from(self.next().checked_rem(bound).unwrap_or(0)).unwrap_or(0)
    }
}

/// Runs `pass` three times and returns the shortest it took, divided by
/// `count`: nanoseconds for one of whatever a pass does `count` of.
fn best(clock: &Clock, count: usize, mut pass: impl FnMut()) -> u128 {
    let mut shortest = Duration::MAX;
    for _ in 0..3 {
        let started = clock.now();
        pass();
        shortest = shortest.min(clock.now().saturating_sub(started));
    }
    shortest
        .as_nanos()
        .checked_div(u128::try_from(count).unwrap_or(1).max(1))
        .unwrap_or(0)
}

/// A query for `name`, as a device sends it: recursion desired, type A,
/// and an OPT record.
fn query(name: &str) -> Vec<u8> {
    let mut packet = vec![0x12, 0x34, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 1];
    for label in name.split('.').filter(|label| !label.is_empty()) {
        packet.push(u8::try_from(label.len()).unwrap_or(0));
        packet.extend_from_slice(label.as_bytes());
    }
    packet.extend_from_slice(&[0, 0, 1, 0, 1]);
    packet.extend_from_slice(&[0, 0, 41, 0x04, 0xD0, 0, 0, 0, 0, 0, 0]);
    packet
}

/// A name no list has, shaped like `rule`: the same labels, with the one
/// before the last made into another.
fn unlisted(rule: &str) -> String {
    let (front, last) = rule.rsplit_once('.').unwrap_or(("", rule));
    let (before, second) = front
        .rsplit_once('.')
        .map_or(("", front), |(before, second)| (before, second));
    // a label holds 63 octets at most
    let second: String = second.chars().take(59).collect();
    let dot = if before.is_empty() { "" } else { "." };
    format!("{before}{dot}zq{second}qz.{last}")
}

/// The names to ask: for each, whether a list has it, and its query.
fn queries(rules: &[String]) -> Vec<(bool, Vec<u8>)> {
    let mut random = Xorshift(0x2545_F491_4F6C_DD1D);
    let mut made = Vec::with_capacity(QUERIES);
    for _ in 0..QUERIES {
        let Some(rule) = rules.get(random.under(rules.len())) else {
            break;
        };
        let mut roll = u64::try_from(random.under(100)).unwrap_or(0);
        let mut prefix = "";
        for (candidate, weight) in PREFIXES {
            prefix = candidate;
            if roll < weight {
                break;
            }
            roll = roll.saturating_sub(weight);
        }
        let listed = random.under(100) < 15;
        let name = if listed {
            format!("{prefix}{rule}")
        } else {
            format!("{prefix}{}", unlisted(rule))
        };
        made.push((listed, query(&name)));
    }
    made
}

/// What reading the lists gave: the index, a sample of the names it has
/// rules on, and what was counted on the way.
struct Lists {
    file: Vec<u8>,
    rules: Vec<String>,
    lines: usize,
    parse_nanos: u128,
    build: Duration,
    peak_bytes: usize,
}

fn read_lists(clock: &Clock, paths: &[String]) -> Result<Lists, String> {
    let specs = paths
        .iter()
        .enumerate()
        .map(|(number, path)| ListSpec {
            name: format!("list{number}"),
            role: if path.starts_with("allow:") {
                Role::Allow
            } else {
                Role::Block
            },
            dialect: DIALECT,
        })
        .collect();
    let key = SipKey::new(0x0123_4567_89AB_CDEF, 0xFEDC_BA98_7654_3210);
    let mut builder =
        Builder::new(key, specs, &[], Limits::DEFAULT).map_err(|error| error.to_string())?;
    let mut rules = Vec::new();
    let mut lines = 0_usize;
    let mut reading = Duration::ZERO;
    let mut building = Duration::ZERO;
    for (number, path) in paths.iter().enumerate() {
        let file = path.strip_prefix("allow:").unwrap_or(path);
        let text = mfdns_sys::file::read(Path::new(file), FILE_LIMIT)
            .map_err(|error| error.to_string())?;
        // reading alone, and a sample of the names to ask about
        let started = clock.now();
        let mut seen = 0_usize;
        for line in text.split(|octet| *octet == b'\n') {
            lines = lines.saturating_add(1);
            for item in parse_line(line, DIALECT) {
                if let Item::Rule(rule) = black_box(item) {
                    seen = seen.saturating_add(1);
                    if seen.is_multiple_of(8) && rules.len() < SAMPLE {
                        rules.push(rule.name.as_str().to_owned());
                    }
                }
            }
        }
        reading = reading.saturating_add(clock.now().saturating_sub(started));
        // and the same bytes through the builder
        let fed = clock.now();
        let mut reader = builder.read(number).map_err(|error| error.to_string())?;
        reader.feed(&text);
        let report = reader
            .finish_complete()
            .ok_or_else(|| format!("{path}: rule limit exceeded"))?;
        lines = lines.max(usize::try_from(report.lines).unwrap_or(lines));
        building = building.saturating_add(clock.now().saturating_sub(fed));
    }
    let merging = clock.now();
    let finished = builder.finish().map_err(|error| error.to_string())?;
    building = building.saturating_add(clock.now().saturating_sub(merging));
    let parse_nanos = reading
        .as_nanos()
        .checked_div(u128::try_from(lines).unwrap_or(1).max(1))
        .unwrap_or(0);
    Ok(Lists {
        file: finished.file,
        rules,
        lines,
        parse_nanos,
        build: building,
        peak_bytes: finished.report.peak_bytes,
    })
}

/// Times the index's walk for the names that are listed, or for those
/// that are not: the time for one, and what the walks came to.
fn time_lookups(
    clock: &Clock,
    index: &Index<'_>,
    asked: &[(bool, Vec<u8>)],
    listed: bool,
) -> (u128, String) {
    let these: Vec<Query<'_>> = asked
        .iter()
        .filter(|(is_listed, _)| *is_listed == listed)
        .filter_map(|(_, packet)| Query::parse(packet).ok())
        .collect();
    let mut probes = 0_u64;
    let mut blocked = 0_usize;
    let nanos = best(clock, these.len(), || {
        probes = 0;
        blocked = 0;
        for query in &these {
            let mut buffer = [0_u8; MAX_DOMAIN];
            let Ok(domain) = Domain::from_labels(query.name().labels(), &mut buffer) else {
                continue;
            };
            let mut hits = index.hits(domain);
            blocked = blocked.saturating_add(usize::from(black_box(hits.next()).is_some()));
            probes = probes.saturating_add(u64::from(hits.probes()));
        }
    });
    let count = u64::try_from(these.len()).unwrap_or(1).max(1);
    let hundredths = probes.saturating_mul(100).checked_div(count).unwrap_or(0);
    let note = format!(
        "  {}.{:02} probes, {blocked} of {} blocked",
        hundredths / 100,
        hundredths % 100,
        these.len()
    );
    (nanos, note)
}

/// Times a decision for every name, and a blocked lookup from the packet
/// that came in to the packet that goes out.
fn time_decisions(
    clock: &Clock,
    policy: &Policy<'_>,
    asked: &[(bool, Vec<u8>)],
) -> (u128, u128, String) {
    let parsed: Vec<Query<'_>> = asked
        .iter()
        .filter_map(|(_, packet)| Query::parse(packet).ok())
        .collect();
    let mut answered = 0_usize;
    let deciding = best(clock, parsed.len(), || {
        answered = 0;
        for query in &parsed {
            let decision = black_box(policy.decide(black_box(query), &Profile::EVERYONE));
            answered =
                answered.saturating_add(usize::from(matches!(decision.action, Action::Answer(_))));
        }
    });

    let blocked: Vec<&Vec<u8>> = asked
        .iter()
        .filter(|(listed, _)| *listed)
        .map(|(_, packet)| packet)
        .collect();
    let mut written = 0_usize;
    let whole = best(clock, blocked.len(), || {
        written = 0;
        for packet in &blocked {
            let Ok(query) = Query::parse(black_box(packet)) else {
                continue;
            };
            if let Action::Answer(reply) = policy.decide(&query, &Profile::EVERYONE).action {
                let mut buffer = [0_u8; REPLY_MAX];
                let wrote = black_box(reply.write(&query.asked(), &mut buffer)).is_ok();
                written = written.saturating_add(usize::from(wrote));
            }
        }
    });
    (
        deciding,
        whole,
        format!("  {written} of {} answered here", blocked.len()),
    )
}

/// A small popular head mixed with a long tail. Precompute the trace so
/// the clock measures recording, including eviction, without formatting.
fn time_stats(clock: &Clock) -> u128 {
    let names: Vec<_> = (0..8192).map(|n| format!("host{n}.example")).collect();
    let mut rng = Xorshift(0x1234_5678);
    let trace: Vec<_> = (0..QUERIES)
        .filter_map(|_| {
            let bound = if rng.under(10) < 4 { 16 } else { names.len() };
            names.get(rng.under(bound))
        })
        .collect();
    let mut stats = Stats::new(
        Levels {
            names: Keep::On,
            recent: Keep::Off,
            hourly: Keep::On,
        },
        42,
    );
    best(clock, trace.len(), || {
        stats.clear();
        for name in &trace {
            stats.record(&Lookup {
                at: Duration::ZERO,
                device: [1; 16],
                name: name.as_bytes(),
                kind: 1,
                outcome: Outcome::Blocked,
                lists: 1 | (1 << 63),
                took: Duration::ZERO,
                profile: 0,
            });
        }
        let _ = black_box(&stats);
    })
}

fn run(paths: &[String], out: &mut dyn Write) -> Result<(), String> {
    let wrote = |error: std::io::Error| error.to_string();
    let clock = Clock::start();
    let lists = read_lists(&clock, paths)?;
    let index = Index::validate(&lists.file).map_err(|error| error.to_string())?;
    let header = *index.header();
    writeln!(
        out,
        "{} lists, {} lines: {} entries in {} buckets, an index of {} bytes; {} bytes at the builder's peak",
        paths.len(),
        lists.lines,
        header.entries,
        1_u64.checked_shl(u32::from(header.bucket_bits)).unwrap_or(0),
        lists.file.len(),
        lists.peak_bytes,
    )
    .map_err(wrote)?;
    let mut line = |what: &str, nanos: u128, note: &str| {
        writeln!(out, "{what:<44} {nanos:>10} ns{note}").map_err(wrote)
    };
    line("read one line of a list", lists.parse_nanos, "")?;
    line(
        "build (read, hash, sort, merge), in all",
        lists.build.as_nanos(),
        "",
    )?;
    let mut valid = 0_usize;
    let validating = best(&clock, 1, || {
        valid = usize::from(black_box(Index::validate(black_box(&lists.file))).is_ok());
    });
    line(
        "validate the index",
        validating,
        if valid == 1 { "" } else { "  (refused!)" },
    )?;

    line(
        "record a lookup (popular and long-tail)",
        time_stats(&clock),
        "",
    )?;
    let asked = queries(&lists.rules);
    if asked.is_empty() {
        return Err("no rules in these lists to make names from".to_owned());
    }
    let mut read = 0_usize;
    let reading = best(&clock, asked.len(), || {
        read = 0;
        for (_, packet) in &asked {
            read = read.saturating_add(usize::from(
                black_box(Query::parse(black_box(packet))).is_ok(),
            ));
        }
    });
    line(
        "read a query",
        reading,
        &format!("  {read} of {} read", asked.len()),
    )?;

    let (unlisted, unlisted_note) = time_lookups(&clock, &index, &asked, false);
    line("look up a name no list has", unlisted, &unlisted_note)?;
    let (listed, listed_note) = time_lookups(&clock, &index, &asked, true);
    line("look up a listed name", listed, &listed_note)?;

    let settings = Settings {
        mode: Mode::Block,
        filtering: Filtering::On,
        blocked_with: BlockedWith::NullAddress,
        ttl: Ttl::from_secs(10),
        keep_browsers: Switch::On,
        private_relay_off: Switch::On,
        protected: &[],
    };
    let policy = Policy {
        settings,
        own: Exact::EMPTY,
        index: Some(index),
        profiles: Profiles::default(),
        apps: Apps::default(),
    };
    let (deciding, whole, whole_note) = time_decisions(&clock, &policy, &asked);
    line("decide (the mix of both)", deciding, "")?;
    line(
        "a blocked lookup, packet in to packet out",
        whole,
        &whole_note,
    )
}

fn main() -> ExitCode {
    let paths: Vec<String> = std::env::args().skip(1).collect();
    let mut errors = std::io::stderr().lock();
    if paths.is_empty() {
        drop(writeln!(
            errors,
            "usage: mfdns-bench [allow:]<list file>..."
        ));
        return ExitCode::from(2);
    }
    match run(&paths, &mut std::io::stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            drop(writeln!(errors, "mfdns-bench: {failure}"));
            ExitCode::FAILURE
        }
    }
}
