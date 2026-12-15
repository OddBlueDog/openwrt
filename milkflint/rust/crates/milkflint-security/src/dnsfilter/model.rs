//! The DNS filter's router side, as values.
//!
//! The front's settings from UCI, the redirect's table, the lists an
//! update fetches, what it may cost in memory, what its builder reported,
//! and what a round of updates decides.
//!
//! Nothing here reads a file or runs a program: `update` and `daemon` do,
//! and hand what they read to these functions.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use mfdns_ctl::{BlockedWith, Config, Flag, Listener, Mode};
use milkflint_sys::memory::Reserve;
use milkflint_sys::schedule::Block;
use milkflint_sys::uci::{Package, values};
use serde::{Deserialize, Serialize};

use crate::redirect::nft_set;

/// The front's own directory: the index, its marker and the ones beside
/// it, and the control socket. Only the front's user writes to it.
pub const FRONT_DIR: &str = "/var/run/mfdns";
/// The index the front uses.
pub const INDEX: &str = "/var/run/mfdns/index";
/// The index before it, kept for the front to fall back on while the new
/// one is on trial; the monitor deletes it once that one is trusted.
pub const INDEX_PREVIOUS: &str = "/var/run/mfdns/index.previous";
/// The front's marker of an index on trial.
pub const INDEX_LOADING: &str = "/var/run/mfdns/index.loading";
/// An index the front set aside, for a person to look at; the monitor
/// deletes it once a later index is trusted.
pub const INDEX_QUARANTINED: &str = "/var/run/mfdns/index.quarantined";
/// The control socket.
pub const CONTROL: &str = "/var/run/mfdns/control";
/// The builder's directory: its job, and the index it writes.
pub const BUILD_DIR: &str = "/var/run/mfdns-build";
/// The job's directory: root's; the builder's group reads it.
pub const JOB_DIR: &str = "/var/run/mfdns-job";
/// The job: the lists, a line each (their addresses can hold keys).
pub const JOB: &str = "/var/run/mfdns-job/job";
/// The index the builder writes.
pub const BUILT: &str = "/var/run/mfdns-build/index.new";
/// The directory of the front's settings, root's: the jail mounts the
/// directory, so a settings file replaced whole is seen.
pub const SETTINGS_DIR: &str = "/var/run/mfdns-settings";
/// The front's settings, as the control protocol's settings message.
pub const SETTINGS: &str = "/var/run/mfdns-settings/settings";
/// The user's own rules (in backups), written by the page; their
/// directory is mounted in the jail for the same reason.
pub const RULES: &str = "/etc/milkflint/dnsfilter/rules";
/// The monitor's state, for the page, Home and the DNS path check.
pub const STATE: &str = "/var/run/milkflint/dnsfilter.json";
/// The updates' state: each list's history, the last round, the retry.
pub const UPDATE_STATE: &str = "/var/run/milkflint/dnsfilter-update.json";
/// One round of updates at a time: held through the whole round, the
/// swap and the front's answer to it included.
pub const UPDATE_LOCK: &str = "/var/run/milkflint/dnsfilter-update.lock";
/// The round under way: its pid, start, why, stage and counts, while it
/// runs.
pub const UPDATE_PROGRESS: &str = "/var/run/milkflint/dnsfilter-updating.json";
/// The catalog of lists.
pub const CATALOG: &str = "/usr/share/milkflint/dnsfilter-lists.json";
/// The program of every role.
pub const PROGRAM: &str = "/usr/bin/milkflint-dns";
/// The users the roles run as.
pub const FRONT_USER: &str = "mfdns";
/// The builder's.
pub const BUILD_USER: &str = "mfdns-build";
/// The redirect's table.
pub const TABLE: &str = "milkflint_dnsfilter";
/// AdGuard Home's: while it is there, the filter leaves the redirect to it.
pub const AGH_TABLE: &str = "milkflint_adguardhome";
/// The port lookups are redirected to.
pub const FRONT_PORT: u16 = 5470;
/// dnsmasq's port when its settings name none.
const DNSMASQ_PORT: u16 = 53;
/// The time to live of answers made here, when none is set.
const TTL: u32 = 10;
/// The longest one may be set to.
const TTL_MAX: u32 = 3600;

/// The filter's block of root's crontab.
pub const CRON: Block = Block {
    begin: "# milkflint-dnsfilter begin (managed by the web interface)",
    end: "# milkflint-dnsfilter end",
};

/// What stays free while an update runs: a tenth of memory, 24 MB at
/// least (8.6: banIP's rule, re-tuned so a 128 MB device can still take
/// a small list, `hagezi-light`).
pub const RESERVE: Reserve = Reserve {
    percent: 10,
    floor_kb: 24 * 1024,
};

/// `milkflint.dnsfilter.<option>`.
fn option<'a>(milkflint: Option<&'a Package>, name: &str) -> Option<&'a str> {
    milkflint.and_then(|m| m.get_str("dnsfilter", name))
}

/// A switch that is on unless it says `0`.
fn on_unless_off(milkflint: Option<&Package>, name: &str) -> Flag {
    if option(milkflint, name) == Some("0") {
        Flag::Off
    } else {
        Flag::On
    }
}

/// Whether the filter is turned on.
pub fn enabled(milkflint: Option<&Package>) -> bool {
    option(milkflint, "enabled") == Some("1")
}

/// Whether, when the front stops answering, lookups are to fail rather
/// than go to dnsmasq unfiltered ("If it stops working: block until it is
/// back").
pub fn blocks_when_down(milkflint: Option<&Package>) -> bool {
    option(milkflint, "fallback") == Some("block")
}

/// A name as the filter's settings may hold it: letters, digits, `-` and
/// `_` in labels of 1 to 63, 253 in all, lower case.
fn host_name(name: &str) -> Option<String> {
    let name = name.trim().trim_end_matches('.').to_ascii_lowercase();
    let ok = (1..=253).contains(&name.len())
        && name.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        });
    ok.then_some(name)
}

/// The names no list may block, beside the filter's own: the local domain
/// and the router's own name in it.
pub fn protected(dhcp: Option<&Package>, system: Option<&Package>) -> Vec<String> {
    let domain = dhcp
        .and_then(|d| d.get_str("@dnsmasq[0]", "domain"))
        .and_then(host_name)
        .unwrap_or_else(|| "lan".to_owned());
    let mut names = vec![domain.clone()];
    if let Some(host) = system
        .and_then(|s| s.get_str("@system[0]", "hostname"))
        .and_then(|h| host_name(&format!("{h}.{domain}")))
        .filter(|name| !names.contains(name))
    {
        names.push(host);
    }
    names
}

/// The front's settings from UCI.
pub fn front_config(
    milkflint: Option<&Package>,
    dhcp: Option<&Package>,
    system: Option<&Package>,
    tunnels: &[TunnelPort],
) -> Config {
    let ttl = option(milkflint, "ttl")
        .and_then(|t| t.trim().parse::<u32>().ok())
        .filter(|t| *t <= TTL_MAX)
        .unwrap_or(TTL);
    let upstream = dhcp
        .and_then(|d| d.get_str("@dnsmasq[0]", "port"))
        .and_then(|p| p.trim().parse::<u16>().ok())
        .unwrap_or(DNSMASQ_PORT);
    Config {
        mode: if option(milkflint, "mode") == Some("observe") {
            Mode::Observe
        } else {
            Mode::Block
        },
        blocked_with: if option(milkflint, "answer") == Some("nxdomain") {
            BlockedWith::NxDomain
        } else {
            BlockedWith::NullAddress
        },
        ttl,
        keep_browsers: on_unless_off(milkflint, "canary_firefox"),
        private_relay_off: on_unless_off(milkflint, "canary_relay"),
        hourly: on_unless_off(milkflint, "stats"),
        names: on_unless_off(milkflint, "stats_names"),
        recent: if option(milkflint, "recent") == Some("1") {
            Flag::On
        } else {
            Flag::Off
        },
        protected: protected(dhcp, system)
            .into_iter()
            .map(String::into_bytes)
            .collect(),
        listeners: core::iter::once(Listener {
            port: FRONT_PORT,
            upstream,
        })
        .chain(tunnels.iter().map(|t| Listener {
            port: t.port,
            upstream: t.upstream,
        }))
        .collect(),
    }
}

/// The front's ports and where each passes lookups on, as one word.
///
/// The front is started again when it changes, as it opens its ports at a
/// start alone; every other setting is read again without a restart.
pub fn ports_word(config: &Config) -> String {
    config
        .listeners
        .iter()
        .map(|l| format!("{}:{}", l.port, l.upstream))
        .collect::<Vec<_>>()
        .join(",")
}

/// A VPN tunnel whose DNS forwarder runs (the VPN service's choice,
/// [`milkflint_sys::vpn::forwarders`]): its devices' lookups get a front
/// port of their own, which passes them on to that forwarder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TunnelPort {
    /// The tunnel (`wg_out`, `ovpn_out2`, ...).
    pub name: String,
    /// The match on its mark.
    pub mark: String,
    /// The front's port for it: 5470 and its slot (5471-5485).
    pub port: u16,
    /// Its forwarder's port (5455-5469).
    pub upstream: u16,
}

/// The front ports of the tunnels whose forwarder runs; a slot past the
/// fifteenth has none, and its devices' lookups take the front's own port.
pub fn tunnel_ports(tunnels: &[milkflint_sys::vpn::Tunnel]) -> Vec<TunnelPort> {
    tunnels
        .iter()
        .filter(|t| (1..=15).contains(&t.slot))
        .map(|t| TunnelPort {
            name: t.name.clone(),
            mark: t.mark_match(),
            port: FRONT_PORT.saturating_add(u16::from(t.slot)),
            upstream: t.dns_port(),
        })
        .collect()
}

/// The redirect's table for `nft -f`.
///
/// Lookups from the inside zones to the router, and the ones the DNS
/// page's intercept catches, go to the front. A device sent through a VPN
/// whose DNS forwarder runs (its packets carry the tunnel's mark) has
/// them sent to its tunnel's own front port, which passes them on to that
/// forwarder, as the VPN's own table would have; the kill
/// switch's tables, earlier in the hook, still win.
pub fn ruleset(home: &[String], intercept: &[String], tunnels: &[TunnelPort]) -> String {
    let port = FRONT_PORT;
    let home = nft_set("home", "ifname", home, false);
    let intercept = nft_set("intercept", "ifname", intercept, false);
    let mut rules = String::new();
    for t in tunnels {
        let (mark, to, name) = (&t.mark, t.port, &t.name);
        // writing to a String can't fail
        write!(
            rules,
            "\t\t{mark} meta l4proto {{ tcp, udp }} th dport 53 iifname @home fib daddr type local counter redirect to :{to} comment \"MilkFlint: {name}'s devices' lookups go through the DNS filter to its VPN DNS\"\n\
             \t\t{mark} meta l4proto {{ tcp, udp }} th dport 53 iifname @intercept counter redirect to :{to} comment \"MilkFlint: caught lookups from {name}'s devices go through the DNS filter to its VPN DNS\"\n"
        )
        .unwrap_or(());
    }
    format!(
        "table inet {TABLE}\ndelete table inet {TABLE}\ntable inet {TABLE} {{\n\
         {home}{intercept}\
         \tchain dstnat {{\n\
         \t\ttype nat hook prerouting priority dstnat - 5; policy accept;\n\
         {rules}\
         \t\tmeta l4proto {{ tcp, udp }} th dport 53 iifname @home fib daddr type local counter redirect to :{port} comment \"MilkFlint: lookups to the router go through the DNS filter\"\n\
         \t\tmeta l4proto {{ tcp, udp }} th dport 53 iifname @intercept counter redirect to :{port} comment \"MilkFlint: the DNS page's caught lookups go through the DNS filter\"\n\
         \t}}\n}}\n"
    )
}

// ---- the lists --------------------------------------------------------------------

/// A list as the catalog has it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Entry {
    /// Its id, which is its name in the index.
    pub id: String,
    /// `block`, or `allow` for an allowlist.
    pub role: String,
    /// Where it is fetched from, the first first.
    pub urls: Vec<String>,
    /// What a bare name in it covers: `host` or `subtree`.
    pub plain: String,
    /// Whether it may hold rules on whole top-level names.
    pub tlds: bool,
    /// Its rules when the catalog was made, if counted.
    #[serde(default)]
    pub rules: Option<u64>,
}

#[derive(Deserialize)]
struct CatalogFile {
    lists: Vec<Entry>,
}

/// The catalog's lists, from its file's text.
pub fn catalog(text: &str) -> Vec<Entry> {
    serde_json::from_str::<CatalogFile>(text).map_or_else(|_| Vec::new(), |c| c.lists)
}

/// Where a wanted list's bytes come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// Addresses, tried in turn.
    Urls(Vec<String>),
    /// A file on the router (a list pasted or uploaded).
    File(String),
}

/// A list an update is to fetch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    /// Its name in the index.
    pub name: String,
    /// An allowlist, not a blocklist.
    pub allow: bool,
    /// A bare name covers what is under it.
    pub subtree: bool,
    /// Rules on whole top-level names are taken.
    pub tlds: bool,
    pub source: Source,
    /// How many rules it had, as far as is known.
    pub rules: Option<u64>,
}

/// A list's name: what the index and the job may hold.
fn list_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
}

/// An address the builder may fetch: `https://`, nothing that would cut
/// the job's line (white space, `|`).
fn fetchable(url: &str) -> bool {
    url.len() > "https://".len()
        && url.starts_with("https://")
        && !url
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control() || b == b'|')
}

/// The lists turned on: a `dnsfilter_list` section each, `enabled '1'`.
///
/// Its `id` (a section's name cannot hold the `-` of the catalog's ids)
/// is a catalog entry's, or names one of the user's own, with its
/// addresses or file. At most 32; what is not usable
/// is left out.
pub fn wanted(milkflint: Option<&Package>, catalog: &[Entry]) -> Vec<Wanted> {
    let Some(m) = milkflint else {
        return Vec::new();
    };
    let mut lists = Vec::new();
    for (_, s) in m.of_type("dnsfilter_list") {
        let id = s.get_str("id").unwrap_or(&s.name);
        if s.get_str("enabled") != Some("1")
            || !list_name(id)
            || lists.iter().any(|l: &Wanted| l.name == id)
        {
            continue;
        }
        let item = if let Some(entry) = catalog.iter().find(|e| e.id == id) {
            let urls: Vec<String> = entry
                .urls
                .iter()
                .filter(|u| fetchable(u))
                .cloned()
                .collect();
            if urls.is_empty() {
                continue;
            }
            Wanted {
                name: entry.id.clone(),
                allow: entry.role == "allow",
                subtree: entry.plain == "subtree",
                tlds: entry.tlds,
                source: Source::Urls(urls),
                rules: entry.rules,
            }
        } else {
            let urls: Vec<String> = values(s.get("url"))
                .into_iter()
                .filter(|u| fetchable(u))
                .collect();
            let file = s
                .get_str("file")
                .filter(|f| f.starts_with("/etc/milkflint/dnsfilter/lists/") && !f.contains(".."));
            let source = match (urls.is_empty(), file) {
                (false, _) => Source::Urls(urls),
                (true, Some(f)) => Source::File(f.to_owned()),
                (true, None) => continue,
            };
            Wanted {
                name: id.to_owned(),
                allow: s.get_str("role") == Some("allow"),
                subtree: s.get_str("plain") == Some("subtree"),
                tlds: s.get_str("tlds") == Some("1"),
                source,
                rules: None,
            }
        };
        if lists.len() < 32 {
            lists.push(item);
        }
    }
    lists
}

/// The builder's job: a list a line, as `milkflint-dns build --lists`
/// reads them.
pub fn job(lists: &[Wanted]) -> String {
    let mut lines = Vec::with_capacity(lists.len());
    for l in lists {
        let mut how = String::from(if l.allow { "allow" } else { "block" });
        if l.subtree {
            how.push_str(",subtree");
        }
        if l.tlds {
            how.push_str(",tlds");
        }
        let source = match &l.source {
            Source::Urls(urls) => urls.join("|"),
            Source::File(file) => file.clone(),
        };
        lines.push(format!("{how}:{}={source}\n", l.name));
    }
    lines.concat()
}

/// Rules assumed for a list whose count is not known.
const UNKNOWN_RULES: u64 = 100_000;

/// What an update of `lists` needs, in kB: 10 bytes a rule collected, 7 a
/// rule in the new file, and 4 MB.
///
/// A list's count is the larger of its last good fetch's and its last
/// fetch's that came, else the catalog's, else a guess.
pub fn needed_kb(lists: &[Wanted], history: &History) -> i64 {
    let rules: u64 = lists
        .iter()
        .map(|l| {
            history
                .lists
                .get(&l.name)
                .and_then(|h| h.last_good.max(h.seen))
                .or(l.rules)
                .unwrap_or(UNKNOWN_RULES)
        })
        .fold(0, u64::saturating_add);
    let bytes = rules.saturating_mul(17).saturating_add(4 * 1024 * 1024);
    i64::try_from(bytes.div_ceil(1024)).unwrap_or(i64::MAX)
}

/// The address-space limit the builder runs under, in kB: what it needs,
/// twice over, so a wrong estimate ends in a failed update, never in the
/// kernel killing something else.
pub fn builder_limit_kb(needed_kb: i64) -> i64 {
    needed_kb.saturating_mul(2).max(64 * 1024)
}

// ---- what the builder reported ------------------------------------------------------

/// What came of one list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetched {
    /// It came: how many lines, rules, and lines not understood.
    Came {
        lines: u64,
        rules: u64,
        not_understood: u64,
    },
    /// None of its sources gave it; why, in a word.
    Failed(String),
}

/// The builder's report, read from what it printed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Each list, by name.
    pub lists: Vec<(String, Fetched)>,
    /// The index's checksum, if it wrote one.
    pub checksum: Option<u64>,
    /// Its entries and rules.
    pub entries: u64,
    pub rules: u64,
    /// Lines not taken, by list and reason: how many.
    pub skipped: Vec<(String, String, u64)>,
}

/// `key=value` of a report line.
fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split(' ')
        .find_map(|pair| pair.strip_prefix(key)?.strip_prefix('='))
}

fn number(line: &str, key: &str) -> u64 {
    field(line, key).and_then(|v| v.parse().ok()).unwrap_or(0)
}

/// Reads `milkflint-dns build`'s output.
pub fn report(text: &str) -> Report {
    let mut r = Report::default();
    for line in text.lines() {
        if line.starts_with("list ") {
            let Some(name) = field(line, "name") else {
                continue;
            };
            let fetched = field(line, "failed").map_or_else(
                || Fetched::Came {
                    lines: number(line, "lines"),
                    // An exception-only subscription can override a
                    // different blocklist. It is active, even with no blocks.
                    rules: number(line, "rules").saturating_add(number(line, "exceptions")),
                    // what was refused for being protected was understood
                    not_understood: number(line, "not-taken")
                        .saturating_sub(number(line, "protected")),
                },
                |why| Fetched::Failed(why.to_owned()),
            );
            r.lists.push((name.to_owned(), fetched));
        } else if line.starts_with("skipped ") {
            if let (Some(name), Some(reason)) = (field(line, "name"), field(line, "reason")) {
                r.skipped
                    .push((name.to_owned(), reason.to_owned(), number(line, "count")));
            }
        } else if line.starts_with("index ") {
            r.checksum = field(line, "checksum").and_then(|c| u64::from_str_radix(c, 16).ok());
            r.entries = number(line, "entries");
            r.rules = number(line, "rules");
        }
    }
    r
}

// ---- a round of updates -----------------------------------------------------------

/// What started an update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The schedule.
    Scheduled,
    /// The monitor's retry after a round that kept the index, failed or
    /// was refused.
    Retry,
    /// "Update now".
    Now,
}

/// One list's history across rounds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListHistory {
    /// Rules at its last good fetch.
    pub last_good: Option<u64>,
    /// Scheduled rounds in a row it failed or was suspect in.
    pub failed_rounds: u32,
    /// Since when the index is built without it, if it is.
    pub left_out_since: Option<i64>,
    /// More than a fifth of its lines were not understood at its last good
    /// (or accepted) fetch: that is its normal, and only a list that was
    /// clean is suspect for it. Missing from a history written before it
    /// was kept: not garbled.
    #[serde(default)]
    pub garbled: bool,
    /// Rules at its last fetch that came, whatever the round made of it
    /// (one whose builder then failed included): what the memory an
    /// update needs is reckoned from, beside its last good count. Missing
    /// from a history written before it was kept: none.
    #[serde(default)]
    pub seen: Option<u64>,
}

/// Notes the rules of each list that came in `report` as its last seen
/// count, so that the next round's memory and the builder's limit are
/// reckoned from the lists' real sizes, not a guess.
pub fn learn(history: &mut History, report: &Report) {
    for (name, fetched) in &report.lists {
        if let Fetched::Came { rules, .. } = fetched {
            history.lists.entry(name.clone()).or_default().seen = Some(*rules);
        }
    }
}

/// The lists' history, and the retries since the last scheduled round.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct History {
    pub lists: BTreeMap<String, ListHistory>,
    /// Retries made since the round that kept the index.
    pub retries: u32,
    /// An index has been built since the router started.
    pub built: bool,
}

/// A list's verdict this round.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    /// It came and looks as it should.
    Good,
    /// It came with fewer than half the rules of its last good fetch, or
    /// more than a fifth of its lines not understood where its last good
    /// fetch had not.
    Suspect,
    /// It did not come, or came with no rules.
    Failed,
}

/// What a round decides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Round {
    /// Each list's verdict, and its reason if it failed or is suspect
    /// (`shrank`, `garbled`).
    pub verdicts: Vec<(String, Verdict, Option<String>)>,
    /// The new index takes the old one's place.
    pub swap: bool,
    /// When to try again, in seconds, if the index was kept.
    pub retry_in: Option<i64>,
    /// Lists the index is now built without.
    pub left_out: Vec<String>,
    /// Suspect lists taken as they are now, after three rounds.
    pub accepted: Vec<String>,
    /// The history after it.
    pub history: History,
}

/// Rounds in a row a list may fail before the index is built without it.
const ROUNDS: u32 = 3;
/// The first retry, then the second (then the next scheduled round).
const RETRIES: [i64; 2] = [15 * 60, 60 * 60];
/// The retries after those while no index has been built since the router
/// started: one that came up offline would otherwise filter nothing until
/// the next scheduled round, up to a day later.
const STEADY_RETRY: i64 = 30 * 60;

/// When to try again after a round that put no index in place (kept the
/// one in use, failed or was refused), in seconds; the retries made since
/// the last scheduled round or "Update now" counted in `history`.
pub fn retry(history: &mut History, why: Why) -> Option<i64> {
    let next = if why == Why::Retry {
        history.retries
    } else {
        0
    };
    history.retries = next.saturating_add(1);
    RETRIES
        .get(usize::try_from(next).unwrap_or(usize::MAX))
        .copied()
        .or_else(|| (!history.built).then_some(STEADY_RETRY))
}

/// Whether more than a fifth of what came was not understood.
const fn garbled(fetched: &Fetched) -> bool {
    matches!(fetched, Fetched::Came { rules, not_understood, .. }
        if not_understood.saturating_mul(5) > rules.saturating_add(*not_understood))
}

/// A list's verdict, from what came and its history: its last good count,
/// and whether being garbled is its normal.
fn verdict(fetched: &Fetched, before: Option<&ListHistory>) -> (Verdict, Option<String>) {
    match fetched {
        Fetched::Failed(why) => (Verdict::Failed, Some(why.clone())),
        Fetched::Came { rules: 0, .. } => (Verdict::Failed, Some("no-rules".to_owned())),
        Fetched::Came { rules, .. } => {
            let shrank = before
                .and_then(|h| h.last_good)
                .is_some_and(|good| rules.saturating_mul(2) < good);
            // worse than the list is known to be, not merely as it is
            let worse = garbled(fetched) && !before.is_some_and(|h| h.garbled);
            // the page words the two apart
            if shrank {
                (Verdict::Suspect, Some("shrank".to_owned()))
            } else if worse {
                (Verdict::Suspect, Some("garbled".to_owned()))
            } else {
                (Verdict::Good, None)
            }
        }
    }
}

/// What a round of updates decides.
///
/// Protection never shrinks silently, so only a list that has been in a
/// built index (one with a last good fetch) can keep the old index in
/// place: if one of those failed or is suspect, the old index stays whole
/// and the update is tried again after 15 minutes, then an hour, then at
/// the next scheduled time ([`retry`]). After three scheduled rounds with
/// the same lists failing, the index is built without them (they are left
/// out, and flagged), and a list that is still suspect then is taken as its
/// new normal. That normal is remembered: a list with more than a fifth
/// of its lines not understood at its last good or accepted fetch is not
/// suspect for being so again, only for becoming so after being clean.
///
/// A list that has never been good loses nothing that is there now by
/// being left out, so it is judged as on a first build and holds nothing
/// back: used if it came with rules, garbled or not; if it failed, the
/// index is built without it at once (left out, flagged with its reason)
/// and later rounds try it again. On the very first build since the
/// router started, whatever arrived is used, if anything did.
///
/// A round where nothing came builds an index of nothing, and that never
/// takes the place of one that works (every list failing at once is the
/// router's connection far more often than the lists): it is put in place
/// only to take out lists of the index in use (`in_index`) that are no
/// longer turned on, or when none is turned on at all, so that a list
/// turned off stops blocking even when the others could not be fetched.
pub fn decide(report: &Report, before: &History, why: Why, now: i64, in_index: &[String]) -> Round {
    let mut history = before.clone();
    learn(&mut history, report);
    let verdicts: Vec<(String, Verdict, Option<String>)> = report
        .lists
        .iter()
        .map(|(name, fetched)| {
            let (v, reason) = verdict(fetched, history.lists.get(name));
            (name.clone(), v, reason)
        })
        .collect();
    let fetched_of = |name: &str| report.lists.iter().find(|(n, _)| n == name).map(|(_, f)| f);
    // the rules of a fetch taken, and whether it was garbled: its normal
    let normal_of = |name: &str| match fetched_of(name) {
        Some(fetched @ Fetched::Came { rules, .. }) => (Some(*rules), garbled(fetched)),
        _ => (None, false),
    };
    if why == Why::Scheduled {
        for (name, v, _) in &verdicts {
            let h = history.lists.entry(name.clone()).or_default();
            h.failed_rounds = if *v == Verdict::Good {
                0
            } else {
                h.failed_rounds.saturating_add(1)
            };
        }
    }
    // a list that has been in a built index and isn't good now keeps the
    // old one, until it has failed three scheduled rounds
    let held_back = verdicts.iter().any(|(name, v, _)| {
        *v != Verdict::Good
            && history
                .lists
                .get(name)
                .is_some_and(|h| h.last_good.is_some() && h.failed_rounds < ROUNDS)
    });
    let any_came = verdicts.iter().any(|(_, v, _)| *v != Verdict::Failed);
    let turned_off = in_index
        .iter()
        .any(|name| !verdicts.iter().any(|(n, _, _)| n == name));
    let swap = !held_back && (any_came || turned_off || verdicts.is_empty());
    let mut left_out = Vec::new();
    let mut accepted = Vec::new();
    if swap {
        for (name, v, _) in &verdicts {
            let h = history.lists.entry(name.clone()).or_default();
            match v {
                Verdict::Good => {
                    (h.last_good, h.garbled) = normal_of(name);
                    // in the index again: three more rounds without it
                    // before it is left out, whatever started this one
                    h.failed_rounds = 0;
                    h.left_out_since = None;
                }
                Verdict::Suspect => {
                    // taken as its new normal; one never good is just used
                    if h.last_good.is_some() {
                        accepted.push(name.clone());
                    }
                    (h.last_good, h.garbled) = normal_of(name);
                    h.failed_rounds = 0;
                    h.left_out_since = None;
                }
                Verdict::Failed => {
                    let _: &mut i64 = h.left_out_since.get_or_insert(now);
                    left_out.push(name.clone());
                }
            }
        }
        history.built = true;
        history.retries = 0;
    }
    // what the history keeps: the lists of this round
    history
        .lists
        .retain(|name, _| verdicts.iter().any(|(n, _, _)| n == name));
    let retry_in = if swap { None } else { retry(&mut history, why) };
    Round {
        verdicts,
        swap,
        retry_in,
        left_out,
        accepted,
        history,
    }
}

/// The pid in a round's progress file ([`UPDATE_PROGRESS`]).
pub fn progress_pid(progress: Option<&serde_json::Value>) -> Option<u32> {
    progress?
        .get("pid")?
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
}

/// What the round under way is doing, for `status`.
///
/// Its progress file without the pid, while that pid is still the update
/// tool (`cmdline`, its `/proc/<pid>/cmdline`: `…/dnsfilter update <why>`);
/// null with no file, or for a round that was killed and left its file
/// behind.
pub fn updating(progress: Option<&serde_json::Value>, cmdline: &str) -> serde_json::Value {
    let mut args = cmdline.split('\0');
    let tool = args
        .next()
        .is_some_and(|program| program.rsplit('/').next() == Some("dnsfilter"))
        && args.next() == Some("update");
    match progress {
        Some(p) if tool && progress_pid(progress).is_some() => {
            let field = |key: &str| p.get(key).cloned().unwrap_or(serde_json::Value::Null);
            serde_json::json!({
                "since": field("since"), "why": field("why"), "stage": field("stage"),
                "fetched": field("fetched"), "lists": field("lists"),
            })
        }
        _ => serde_json::Value::Null,
    }
}

// ---- the page's arguments and answers ------------------------------------------------

/// A name the page asks about or lets through: a host name, lower case.
pub fn page_name(name: &str) -> Option<String> {
    let text = name.trim_matches(' ');
    if text.trim() != text || text.ends_with("..") {
        return None;
    }
    host_name(text)
}

/// The names supported by `$dnstype` or a wire type number. Defaults to A.
pub fn record_type(kind: Option<&str>) -> Option<u16> {
    let name = kind.map(str::trim).filter(|k| !k.is_empty()).unwrap_or("A");
    mfdns_build::Types::wire_code(name.as_bytes())
        .or_else(|| name.parse::<u16>().ok().filter(|n| *n > 0))
}

/// A top list by its word.
pub fn top_list(word: Option<&str>) -> Option<mfdns_ctl::TopList> {
    match word? {
        "blocked" => Some(mfdns_ctl::TopList::BlockedNames),
        "allowed" => Some(mfdns_ctl::TopList::AllowedNames),
        "devices" => Some(mfdns_ctl::TopList::Devices),
        _ => None,
    }
}

/// The id of a list of the user's own.
///
/// What a UCI section's name may be (`a-z`, `0-9`, `_`, 1 to 32), none of
/// the catalog's ids, and not `list_…`, the names of the catalog lists'
/// own sections. A section of another kind with the same name is refused
/// where the list is kept.
pub fn own_id(id: Option<&str>, catalog: &[Entry]) -> Option<String> {
    let id = id?.trim();
    let ok = (1..=32).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        && id != "dnsfilter"
        && !id.starts_with("list_")
        && !catalog.iter().any(|e| e.id == id);
    ok.then(|| id.to_owned())
}

/// A list's address as the page shows it: its host alone, since an
/// address can hold a key.
pub fn masked(url: &str) -> String {
    let rest = url.strip_prefix("https://").unwrap_or(url);
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = host.rsplit('@').next().unwrap_or_default();
    format!("https://{host}/…")
}

/// Whether an address may be fetched (`https://`, one line).
pub fn import_url(url: &str) -> Option<String> {
    let url = url.trim();
    fetchable(url).then(|| url.to_owned())
}

/// The longest list kept from a paste or an upload.
pub const IMPORT_TEXT_MAX: usize = 2 * 1024 * 1024;
/// The longest text of the user's own rules.
pub const RULES_TEXT_MAX: usize = 512 * 1024;

/// What the user's own rules came to: rules taken, lines, and the lines
/// not taken (their number, from 1, and why), the first few.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RulesCheck {
    pub rules: u64,
    pub lines: u64,
    pub problems: Vec<(u64, &'static str)>,
}

/// The most lines named as not taken.
const PROBLEMS_SHOWN: usize = 20;

/// Use the same parser and limits for saved rules and the page's preview.
/// Show at most one diagnostic per line, including multi-host lines.
fn inspect_rules(text: &str) -> (RulesCheck, mfdns_build::ParsedRules) {
    let mut problems = Vec::new();
    let parsed = mfdns_build::parse_own_rules(text.as_bytes(), |line, reason| {
        if problems.len() < PROBLEMS_SHOWN && problems.last().is_none_or(|&(n, _)| n != line) {
            problems.push((line, reason));
        }
    });
    let check = RulesCheck {
        rules: parsed.report().rules,
        lines: parsed.report().lines,
        problems,
    };
    (check, parsed)
}

/// The rules already on disk, including any lines the front skipped.
pub fn rules_check(text: &str) -> RulesCheck {
    inspect_rules(text).0
}

/// Reject an incomplete replacement before writing anything. An allow
/// action must also survive any existing `$badfilter` directives.
///
/// # Errors
///
/// Returns the page's error code for invalid text, a rule limit or a
/// disabled exception.
pub fn rules_to_save(text: &str, allow: Option<&str>) -> Result<RulesCheck, &'static str> {
    if text.len() > RULES_TEXT_MAX || text.contains('\0') {
        return Err("text");
    }
    let (check, parsed) = inspect_rules(text);
    if parsed.report().over_limit != 0 {
        return Err("rule_limit");
    }
    if allow.is_some_and(|name| !parsed.allows_subtree(name)) {
        return Err("allow_conflict");
    }
    Ok(check)
}

// ---- the monitor ------------------------------------------------------------------

/// The filter's procd service.
pub const SERVICE: &str = "milkflint-dnsfilter";
/// Its instance that answers the devices' lookups.
pub const FRONT_INSTANCE: &str = "front";
/// Its instance that watches the front.
pub const MONITOR_INSTANCE: &str = "monitor";

/// The pid of the instance `name` of `service`, from procd's `service
/// list` answer, while it runs.
pub fn instance_pid(reply: Option<&serde_json::Value>, service: &str, name: &str) -> Option<u32> {
    let instance = reply?.get(service)?.get("instances")?.get(name)?;
    if instance.get("running").and_then(serde_json::Value::as_bool) != Some(true) {
        return None;
    }
    instance
        .get("pid")
        .and_then(serde_json::Value::as_u64)
        .and_then(|pid| u32::try_from(pid).ok())
}

/// The second field after a `/proc/<pid>/stat` line's command (its
/// parent's pid), the command being in brackets that may hold anything.
pub fn stat_parent(stat: &str) -> Option<u32> {
    let after = stat.get(stat.rfind(')')?.saturating_add(1)..)?;
    after.split_ascii_whitespace().nth(1)?.parse().ok()
}

/// A process's own memory in kB, from its `/proc/<pid>/status`.
///
/// `RssAnon` and `RssFile`, without `RssShmem`, so the index the front
/// maps (a file in RAM) is counted once, as that file. `None` without
/// both (a process gone, a kernel thread, not a status text).
pub fn own_kb(status: &str) -> Option<u64> {
    let field = |name: &str| -> Option<u64> {
        let value = status
            .lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))?;
        value.trim().strip_suffix("kB")?.trim_end().parse().ok()
    };
    field("RssAnon")?.checked_add(field("RssFile")?)
}

/// Whether the files beside the index in use (the one before it, one set
/// aside) can be deleted: nothing will read them again.
///
/// The front reads the one before only at a start that finds the marker
/// naming the index in place, and the marker is written only when the
/// front is told to load an index (by a round alone) or at such a start.
/// So it takes: the updates' lock (`locked`), no round being under way;
/// no marker (`marked`), no index on trial; and the front serving the
/// index the last round put in place (`updated`, the update state's
/// `index`): not still the one before it, with a load the round gave up
/// waiting for yet to come, nor one it fell back to, which is not a newer
/// index trusted. A round that put no index in place, or no round at
/// all, deletes nothing.
pub fn beside_unneeded(
    locked: bool,
    marked: bool,
    serving: Option<u64>,
    updated: Option<&str>,
) -> bool {
    let updated = updated.and_then(|index| u64::from_str_radix(index, 16).ok());
    locked && !marked && serving.is_some() && serving == updated
}

/// Front exits within [`LOOP_WINDOW_S`] that make a crash loop.
pub const LOOP_EXITS: usize = 3;
/// The window, in seconds.
pub const LOOP_WINDOW_S: i64 = 60;

/// Notes a front exit at `now` among `exits` (oldest first): true when it
/// makes a crash loop, the redirect then staying off.
pub fn crash_loop(exits: &mut Vec<i64>, now: i64) -> bool {
    exits.push(now);
    exits.retain(|at| now.saturating_sub(*at) < LOOP_WINDOW_S);
    exits.len() >= LOOP_EXITS
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::shadow_unrelated,
    clippy::indexing_slicing,
    reason = "tests"
)]
mod tests {
    use super::*;

    fn pkg(name: &str, text: &str) -> Package {
        Package::parse(name, text).unwrap()
    }

    #[test]
    fn the_fronts_settings_from_uci() {
        let m = pkg(
            "milkflint",
            "config dnsfilter 'dnsfilter'\n\toption mode 'observe'\n\toption answer 'nxdomain'\n\toption ttl '60'\n\toption canary_firefox '0'\n\toption stats_names '0'\n\toption recent '1'\n",
        );
        let dhcp = pkg(
            "dhcp",
            "config dnsmasq\n\toption domain 'Home.Example'\n\toption port '5353'\n",
        );
        let system = pkg("system", "config system\n\toption hostname 'Flint'\n");
        let c = front_config(Some(&m), Some(&dhcp), Some(&system), &[]);
        assert_eq!(
            (c.mode, c.blocked_with, c.ttl),
            (Mode::Observe, BlockedWith::NxDomain, 60)
        );
        assert_eq!(
            (
                c.keep_browsers,
                c.private_relay_off,
                c.hourly,
                c.names,
                c.recent
            ),
            (Flag::Off, Flag::On, Flag::On, Flag::Off, Flag::On)
        );
        assert_eq!(
            c.protected,
            [b"home.example".to_vec(), b"flint.home.example".to_vec()]
        );
        assert_eq!(
            c.listeners,
            [Listener {
                port: 5470,
                upstream: 5353
            }]
        );
        assert_eq!(ports_word(&c), "5470:5353");
        // nothing set: the defaults
        let c = front_config(None, None, None, &[]);
        assert_eq!(
            (c.mode, c.blocked_with, c.ttl),
            (Mode::Block, BlockedWith::NullAddress, 10)
        );
        assert_eq!(
            (
                c.keep_browsers,
                c.private_relay_off,
                c.hourly,
                c.names,
                c.recent
            ),
            (Flag::On, Flag::On, Flag::On, Flag::On, Flag::Off)
        );
        assert_eq!(c.protected, [b"lan".to_vec()]);
        assert_eq!(ports_word(&c), "5470:53");
        // what is out of range or no name is left at its default
        let m = pkg(
            "milkflint",
            "config dnsfilter 'dnsfilter'\n\toption ttl '3601'\n",
        );
        let system = pkg("system", "config system\n\toption hostname 'a b'\n");
        let c = front_config(Some(&m), None, Some(&system), &[]);
        assert_eq!((c.ttl, c.protected.len()), (10, 1));
        assert!(!enabled(Some(&m)) && !blocks_when_down(Some(&m)));
        let m = pkg(
            "milkflint",
            "config dnsfilter 'dnsfilter'\n\toption enabled '1'\n\toption fallback 'block'\n",
        );
        assert!(enabled(Some(&m)) && blocks_when_down(Some(&m)));
    }

    #[test]
    fn the_redirect_table() {
        let r = ruleset(&["br-lan".to_owned()], &["br-guest".to_owned()], &[]);
        assert!(r.starts_with("table inet milkflint_dnsfilter\ndelete table inet milkflint_dnsfilter\ntable inet milkflint_dnsfilter {\n\tset home {\n\t\ttype ifname\n\t\telements = { \"br-lan\" }\n\t}\n"));
        assert!(!r.contains("meta mark"), "no tunnel, no rule of a mark");
        assert!(
            r.contains("th dport 53 iifname @home fib daddr type local counter redirect to :5470")
        );
        assert!(r.contains("th dport 53 iifname @intercept counter redirect to :5470"));
        assert!(r.ends_with("\t}\n}\n"));
    }

    /// The configs of a router with two WireGuard tunnels, each with its
    /// devices: `wg_out` (slot 1) and `wg_out2` (slot 3).
    fn two_tunnels(meta: &str) -> milkflint_sys::vpn::Configs {
        milkflint_sys::vpn::Configs {
            network: Some(pkg(
                "network",
                "config interface 'wg_out'\n\toption proto 'wireguard'\nconfig interface 'wg_out2'\n\toption proto 'wireguard'\nconfig rule 'wg_out2_via'\n\toption mark '0x30000000/0xf0000000'\n",
            )),
            firewall: Some(pkg(
                "firewall",
                "config rule 'wg_out_mark_lan'\n\toption src 'lan'\n\toption target 'MARK'\nconfig rule 'wg_out2_mark_lan'\n\toption src 'lan'\n\toption target 'MARK'\n",
            )),
            milkflint: Some(pkg("milkflint", meta)),
            ..milkflint_sys::vpn::Configs::default()
        }
    }

    #[test]
    fn each_tunnel_whose_forwarder_runs_gets_a_front_port_and_a_rule() {
        // "Use VPN's DNS" on for wg_out alone: its forwarder alone runs
        let cfg = two_tunnels(
            "config vpn_client 'vpn_client'\n\toption use_vpn_dns '1'\n\tlist dns '10.66.0.1'\nconfig tunnel 'wg_out2'\n\toption use_vpn_dns '0'\n",
        );
        let running: Vec<_> = milkflint_sys::vpn::forwarders(&cfg, |_| None)
            .into_iter()
            .map(|(t, _)| t)
            .collect();
        let ports = tunnel_ports(&running);
        assert_eq!(
            ports,
            [TunnelPort {
                name: "wg_out".to_owned(),
                mark: "meta mark & 0xf0000000 == 0x10000000".to_owned(),
                port: 5471,
                upstream: 5455,
            }]
        );
        let c = front_config(None, None, None, &ports);
        assert_eq!(ports_word(&c), "5470:53,5471:5455");
        let r = ruleset(&["br-lan".to_owned()], &[], &ports);
        let mark = r
            .find("meta mark & 0xf0000000 == 0x10000000 meta l4proto { tcp, udp } th dport 53 iifname @home fib daddr type local counter redirect to :5471")
            .unwrap();
        assert!(r.contains("== 0x10000000 meta l4proto { tcp, udp } th dport 53 iifname @intercept counter redirect to :5471"));
        // before the rule every other device takes
        assert!(mark < r.find("redirect to :5470").unwrap());
        // the other tunnel's devices: the router's own DNS, through 5470
        assert!(!r.contains("0x30000000"));
        // down with its kill switch on, wg_out2 runs a refusing forwarder:
        // its devices get a port too (slot 3: 5473, forwarder 5457)
        let mut cfg = cfg;
        cfg.network = Some(pkg(
            "network",
            "config interface 'wg_out'\n\toption proto 'wireguard'\nconfig interface 'wg_out2'\n\toption proto 'wireguard'\nconfig rule 'wg_out2_via'\n\toption mark '0x30000000/0xf0000000'\nconfig rule 'wg_out2_kill'\n\toption mark '0x30000000/0xf0000000'\n",
        ));
        let running: Vec<_> = milkflint_sys::vpn::forwarders(&cfg, |t| {
            (t.name == "wg_out2").then(|| "{\"up\": false}".to_owned())
        })
        .into_iter()
        .map(|(t, _)| t)
        .collect();
        let ports = tunnel_ports(&running);
        assert_eq!(
            ports
                .iter()
                .map(|t| (t.port, t.upstream))
                .collect::<Vec<_>>(),
            [(5471, 5455), (5473, 5457)]
        );
    }

    const CATALOG_TEXT: &str = r#"{ "_": "x", "first_boot": ["ads"], "lists": [
        { "id": "ads", "name": "Ads", "role": "block", "urls": ["https://a.example/ads.txt", "https://b.example/ads.txt", "http://plain.example/x"], "plain": "host", "tlds": false, "rules": 2000 },
        { "id": "tlds", "name": "TLDs", "role": "block", "urls": ["https://a.example/tlds.txt"], "plain": "subtree", "tlds": true, "rules": null },
        { "id": "dead", "name": "Dead", "role": "block", "urls": ["http://plain.example/x"], "plain": "host", "tlds": false }
    ] }"#;

    #[test]
    fn the_lists_turned_on_and_the_job() {
        let cat = catalog(CATALOG_TEXT);
        assert_eq!(cat.len(), 3);
        let m = pkg(
            "milkflint",
            "config dnsfilter_list\n\toption id 'ads'\n\toption enabled '1'\nconfig dnsfilter_list 'tlds'\n\toption enabled '1'\nconfig dnsfilter_list 'off'\n\toption enabled '0'\n\tlist url 'https://x.example/'\nconfig dnsfilter_list 'dead'\n\toption enabled '1'\nconfig dnsfilter_list\n\toption id 'left-the-catalog'\n\toption enabled '1'\nconfig dnsfilter_list 'mine'\n\toption enabled '1'\n\toption role 'allow'\n\tlist url 'https://k.example/l?key=s3cret'\n\tlist url 'https://bad example/'\nconfig dnsfilter_list 'pasted'\n\toption enabled '1'\n\toption plain 'subtree'\n\toption file '/etc/milkflint/dnsfilter/lists/pasted'\nconfig dnsfilter_list 'escape'\n\toption enabled '1'\n\toption file '/etc/milkflint/dnsfilter/lists/../../shadow'\nconfig dnsfilter_list\n\toption id 'bad name!'\n\toption enabled '1'\n\tlist url 'https://y.example/'\nconfig dnsfilter_list\n\toption id 'ads'\n\toption enabled '1'\n",
        );
        let w = wanted(Some(&m), &cat);
        let names: Vec<&str> = w.iter().map(|l| l.name.as_str()).collect();
        // one with nothing to fetch is left out: "dead", and a catalog list
        // still switched on whose entry has left the catalog
        assert_eq!(names, ["ads", "tlds", "mine", "pasted"]);
        assert_eq!(
            job(&w),
            "block:ads=https://a.example/ads.txt|https://b.example/ads.txt\n\
             block,subtree,tlds:tlds=https://a.example/tlds.txt\n\
             allow:mine=https://k.example/l?key=s3cret\n\
             block,subtree:pasted=/etc/milkflint/dnsfilter/lists/pasted\n"
        );
        // what it costs: the catalog's count, a guess for the rest
        let need = needed_kb(&w, &History::default());
        assert_eq!(
            need,
            ((2000 + 3 * 100_000) * 17 + 4 * 1024 * 1024 + 1023) / 1024
        );
        let mut h = History::default();
        let _: Option<ListHistory> = h.lists.insert(
            "mine".to_owned(),
            ListHistory {
                last_good: Some(10),
                ..ListHistory::default()
            },
        );
        assert!(needed_kb(&w, &h) < need);
        assert_eq!(builder_limit_kb(1000), 64 * 1024);
        assert_eq!(builder_limit_kb(100_000), 200_000);
        assert_eq!(catalog("not json"), []);
        assert_eq!(wanted(None, &cat), []);
    }

    const PRINTED: &str = "list name=ads source=2 lines=10 rules=8 exceptions=0 disabled=0 protected=2 over-limit=0 not-taken=3\n\
         skipped name=ads reason=regex count=1\n\
         list name=dead failed=network\n\
         index file=/var/run/mfdns-build/index.new bytes=100 lists=2 rules=8 entries=9 peak=5000 checksum=00000000000000ff\n";

    #[test]
    fn the_builders_report() {
        let r = report(PRINTED);
        assert_eq!(
            r.lists,
            [
                (
                    "ads".to_owned(),
                    Fetched::Came {
                        lines: 10,
                        rules: 8,
                        not_understood: 1
                    }
                ),
                ("dead".to_owned(), Fetched::Failed("network".to_owned())),
            ]
        );
        assert_eq!((r.checksum, r.entries, r.rules), (Some(255), 9, 8));
        assert_eq!(r.skipped, [("ads".to_owned(), "regex".to_owned(), 1)]);
        assert_eq!(report(""), Report::default());
    }

    #[test]
    fn exception_only_lists_are_active_and_truncated_lists_are_failed() {
        let result = report(
            "list name=exceptions lines=1 rules=0 exceptions=1\nlist name=partial failed=rule-limit\n",
        );
        assert_eq!(verdict(&result.lists[0].1, None), (Verdict::Good, None));
        assert_eq!(
            verdict(&result.lists[1].1, None),
            (Verdict::Failed, Some("rule-limit".to_owned()))
        );
    }

    fn came(rules: u64) -> Fetched {
        Fetched::Came {
            lines: rules,
            rules,
            not_understood: 0,
        }
    }

    fn report_of(lists: &[(&str, Fetched)]) -> Report {
        Report {
            lists: lists
                .iter()
                .map(|(n, f)| ((*n).to_owned(), f.clone()))
                .collect(),
            checksum: Some(1),
            entries: 1,
            rules: 1,
            skipped: Vec::new(),
        }
    }

    #[test]
    fn the_first_build_takes_what_arrived() {
        let r = report_of(&[("a", came(100)), ("b", Fetched::Failed("html".to_owned()))]);
        let round = decide(&r, &History::default(), Why::Scheduled, 1000, &[]);
        assert!(round.swap && round.retry_in.is_none());
        assert_eq!(round.left_out, ["b"]);
        assert!(round.history.built);
        assert_eq!(round.history.lists["a"].last_good, Some(100));
        assert_eq!(round.history.lists["b"].left_out_since, Some(1000));
        assert_eq!(
            round.verdicts[1],
            ("b".to_owned(), Verdict::Failed, Some("html".to_owned()))
        );
        // nothing arrived: offline yet; no index of nothing, a retry
        let r = report_of(&[("a", Fetched::Failed("network".to_owned()))]);
        let round = decide(&r, &History::default(), Why::Now, 1000, &[]);
        assert!(!round.swap && !round.history.built);
        assert_eq!(round.retry_in, Some(15 * 60));
    }

    #[test]
    fn all_good_swaps_and_a_failure_keeps_the_index_and_retries() {
        let first = decide(
            &report_of(&[("a", came(100)), ("b", came(50))]),
            &History::default(),
            Why::Scheduled,
            0,
            &[],
        )
        .history;
        // all good
        let round = decide(
            &report_of(&[("a", came(120)), ("b", came(50))]),
            &first,
            Why::Scheduled,
            10,
            &[],
        );
        assert!(round.swap);
        assert_eq!(round.history.lists["a"].last_good, Some(120));
        // one shrank by more than half: suspect; one gone: failed
        let r = report_of(&[
            ("a", came(49)),
            ("b", Fetched::Failed("network".to_owned())),
        ]);
        let round = decide(&r, &first, Why::Scheduled, 20, &[]);
        assert!(!round.swap);
        assert_eq!(
            round.verdicts[0],
            ("a".to_owned(), Verdict::Suspect, Some("shrank".to_owned()))
        );
        assert_eq!(round.retry_in, Some(15 * 60));
        assert_eq!(round.history.lists["a"].failed_rounds, 1);
        assert_eq!(round.history.lists["a"].last_good, Some(100), "kept");
        // retried: an hour, then the next scheduled round; retries count no rounds
        let retry = decide(&r, &round.history, Why::Retry, 30, &[]);
        assert_eq!((retry.swap, retry.retry_in), (false, Some(3600)));
        assert_eq!(retry.history.lists["a"].failed_rounds, 1);
        let again = decide(&r, &retry.history, Why::Retry, 40, &[]);
        assert_eq!((again.swap, again.retry_in), (false, None));
        // a retry that finds all well swaps
        let good = decide(
            &report_of(&[("a", came(100)), ("b", came(50))]),
            &retry.history,
            Why::Retry,
            50,
            &[],
        );
        assert!(good.swap);
        assert_eq!(good.history.retries, 0);
        // more than a fifth not understood is suspect too
        let garbled = Fetched::Came {
            lines: 10,
            rules: 3,
            not_understood: 1,
        };
        assert_eq!(
            verdict(&garbled, None),
            (Verdict::Suspect, Some("garbled".to_owned()))
        );
        // shrunk and garbled: shrunk, which keeps the last good one
        let good_at = |rules| ListHistory {
            last_good: Some(rules),
            ..ListHistory::default()
        };
        assert_eq!(
            verdict(&garbled, Some(&good_at(100))).1,
            Some("shrank".to_owned())
        );
        assert_eq!(
            verdict(&came(0), Some(&good_at(5))),
            (Verdict::Failed, Some("no-rules".to_owned()))
        );
    }

    /// The Norwegian anti-malware list as it came on 2026-12-09: 321 rules,
    /// 178 lines not understood (a third, most of them bare addresses).
    fn a_third_not_understood() -> Fetched {
        Fetched::Came {
            lines: 528,
            rules: 321,
            not_understood: 178,
        }
    }

    #[test]
    fn a_list_garbled_from_the_start_is_judged_by_its_own_normal() {
        let r = |nor: Fetched| report_of(&[("a", came(100)), ("b", came(50)), ("nor", nor)]);
        // new: used at once, its normal remembered
        let d = decide(&r(a_third_not_understood()), &two_good(), Why::Now, 10, &[]);
        assert!(d.swap && d.retry_in.is_none());
        assert_eq!(d.verdicts[2].1, Verdict::Suspect);
        assert_eq!(d.accepted, Vec::<String>::new());
        assert!(d.history.lists["nor"].garbled);
        // every round after it with the same share, of each kind: good,
        // nothing held back, nothing to accept
        let mut h = d.history;
        for (now, why) in [
            (20, Why::Scheduled),
            (30, Why::Scheduled),
            (40, Why::Scheduled),
            (50, Why::Scheduled),
            (60, Why::Now),
            (70, Why::Retry),
        ] {
            let d = decide(&r(a_third_not_understood()), &h, why, now, &[]);
            assert_eq!(
                d.verdicts[2],
                ("nor".to_owned(), Verdict::Good, None),
                "{why:?}"
            );
            assert!(d.swap && d.retry_in.is_none(), "{why:?}");
            assert_eq!(d.accepted, Vec::<String>::new());
            assert_eq!(d.history.lists["nor"].failed_rounds, 0);
            h = d.history;
        }
        // clean for a round, then a third not understood again: worse than
        // it is known to be, so suspect, and the index kept
        let clean = Fetched::Came {
            lines: 500,
            rules: 480,
            not_understood: 20,
        };
        let d = decide(&r(clean), &h, Why::Scheduled, 80, &[]);
        assert!(d.swap && !d.history.lists["nor"].garbled);
        let d = decide(
            &r(a_third_not_understood()),
            &d.history,
            Why::Scheduled,
            90,
            &[],
        );
        assert_eq!(
            d.verdicts[2],
            (
                "nor".to_owned(),
                Verdict::Suspect,
                Some("garbled".to_owned())
            )
        );
        assert!(!d.swap);
    }

    #[test]
    fn a_clean_list_turning_garbled_is_suspect_then_its_new_normal() {
        let mostly_not = Fetched::Came {
            lines: 500,
            rules: 100,
            not_understood: 400,
        };
        let r = report_of(&[("a", mostly_not), ("b", came(50))]);
        let mut h = two_good();
        for now in 1..=2 {
            let d = decide(&r, &h, Why::Scheduled, now, &[]);
            assert_eq!(d.verdicts[0].2, Some("garbled".to_owned()));
            assert!(!d.swap);
            h = d.history;
        }
        // the third scheduled round: taken as it is, and remembered so
        let d = decide(&r, &h, Why::Scheduled, 3, &[]);
        assert!(d.swap);
        assert_eq!(d.accepted, ["a"]);
        assert!(d.history.lists["a"].garbled);
        // the round after: good, not suspect again
        let d = decide(&r, &d.history, Why::Scheduled, 4, &[]);
        assert_eq!(d.verdicts[0], ("a".to_owned(), Verdict::Good, None));
        assert!(d.swap && d.accepted.is_empty());
    }

    #[test]
    fn a_history_written_before_the_normal_was_kept_reads_as_clean() {
        let old: History = serde_json::from_value(serde_json::json!({
            "lists": { "a": { "last_good": 100, "failed_rounds": 0, "left_out_since": null } },
            "retries": 0,
            "built": true,
        }))
        .unwrap();
        assert!(!old.lists["a"].garbled);
        let mostly_not = Fetched::Came {
            lines: 500,
            rules: 100,
            not_understood: 400,
        };
        let d = decide(&report_of(&[("a", mostly_not)]), &old, Why::Now, 10, &[]);
        assert_eq!(d.verdicts[0].2, Some("garbled".to_owned()));
        assert!(!d.swap);
        // and what it writes now has the field, which an older reader skips
        let written = serde_json::to_value(&d.history).unwrap();
        assert_eq!(written["lists"]["a"]["garbled"], false);
    }

    #[test]
    fn after_three_scheduled_rounds_a_list_is_left_out_and_a_suspect_taken() {
        let mut h = decide(
            &report_of(&[("a", came(100)), ("b", came(100)), ("c", came(100))]),
            &History::default(),
            Why::Scheduled,
            0,
            &[],
        )
        .history;
        let r = report_of(&[
            ("a", came(100)),
            ("b", Fetched::Failed("network".to_owned())),
            ("c", came(10)),
        ]);
        for round in 1..=2 {
            let d = decide(&r, &h, Why::Scheduled, round, &[]);
            assert!(!d.swap, "round {round}");
            h = d.history;
            // an "Update now" between them counts no round
            h = decide(&r, &h, Why::Now, round, &[]).history;
        }
        let d = decide(&r, &h, Why::Scheduled, 3, &[]);
        assert!(d.swap);
        assert_eq!(d.left_out, ["b"]);
        assert_eq!(d.accepted, ["c"]);
        assert_eq!(d.history.lists["b"].left_out_since, Some(3));
        assert_eq!(d.history.lists["c"].last_good, Some(10));
        // the next round: b still gone, c now normal: kept out, swapped
        let d = decide(&r, &d.history, Why::Scheduled, 4, &[]);
        assert!(d.swap);
        assert_eq!(d.history.lists["b"].left_out_since, Some(3));
        // b back: no longer left out
        let d = decide(
            &report_of(&[("a", came(100)), ("b", came(90)), ("c", came(10))]),
            &d.history,
            Why::Scheduled,
            5,
            &[],
        );
        assert!(d.swap && d.left_out.is_empty());
        assert_eq!(d.history.lists["b"].left_out_since, None);
        // a list no longer turned on is forgotten
        let d = decide(
            &report_of(&[("a", came(100))]),
            &d.history,
            Why::Scheduled,
            6,
            &[],
        );
        assert_eq!(d.history.lists.keys().collect::<Vec<_>>(), ["a"]);
    }

    /// The history after a first build of lists `a` and `b`.
    fn two_good() -> History {
        decide(
            &report_of(&[("a", came(100)), ("b", came(50))]),
            &History::default(),
            Why::Scheduled,
            0,
            &[],
        )
        .history
    }

    #[test]
    fn a_list_never_good_holds_no_round_back() {
        // the owner's six: two in the index, three new and good, one new
        // whose every line was not understood
        let nothing = Fetched::Came {
            lines: 1008,
            rules: 0,
            not_understood: 1008,
        };
        let r = report_of(&[
            ("a", came(100)),
            ("b", came(50)),
            ("c", came(10)),
            ("d", came(20)),
            ("e", came(30)),
            ("f", nothing),
        ]);
        for why in [Why::Now, Why::Retry, Why::Scheduled] {
            let d = decide(&r, &two_good(), why, 10, &[]);
            assert!(d.swap, "{why:?}");
            assert_eq!(d.retry_in, None);
            assert_eq!(d.left_out, ["f"]);
            assert_eq!(d.accepted, Vec::<String>::new());
            assert_eq!(
                d.verdicts[5],
                ("f".to_owned(), Verdict::Failed, Some("no-rules".to_owned()))
            );
            let good: Vec<_> = d
                .history
                .lists
                .iter()
                .filter(|(_, h)| h.last_good.is_some())
                .map(|(name, _)| name.as_str())
                .collect();
            assert_eq!(good, ["a", "b", "c", "d", "e"]);
            assert_eq!(d.history.lists["f"].left_out_since, Some(10));
            assert_eq!(d.history.lists["f"].last_good, None);
        }
        // tried again by the next round: still nothing, still left out
        // since then; come good, no longer
        let d = decide(&r, &two_good(), Why::Now, 10, &[]);
        let again = decide(&r, &d.history, Why::Scheduled, 20, &[]);
        assert!(again.swap && again.left_out == ["f"]);
        assert_eq!(again.history.lists["f"].left_out_since, Some(10));
        let back = report_of(&[("a", came(100)), ("b", came(50)), ("f", came(5))]);
        let back = decide(&back, &again.history, Why::Scheduled, 30, &[]);
        assert!(back.swap && back.left_out.is_empty());
        assert_eq!(back.history.lists["f"].left_out_since, None);
        assert_eq!(back.history.lists["f"].last_good, Some(5));
    }

    #[test]
    fn a_list_once_good_still_keeps_the_index_beside_a_new_one_failing() {
        let r = report_of(&[
            ("a", Fetched::Failed("network".to_owned())),
            ("b", came(50)),
            ("g", Fetched::Failed("html".to_owned())),
        ]);
        let d = decide(&r, &two_good(), Why::Scheduled, 10, &[]);
        assert!(!d.swap);
        assert_eq!(d.retry_in, Some(15 * 60));
        assert_eq!(d.left_out, Vec::<String>::new());
        assert_eq!(d.history.lists["a"].last_good, Some(100), "kept");
        // a once good list that shrank keeps it too
        let r = report_of(&[("a", came(10)), ("b", came(50)), ("g", came(5))]);
        assert!(!decide(&r, &two_good(), Why::Now, 10, &[]).swap);
        // a new list that failed alone, no index in use: no index of
        // nothing, a retry
        let r = report_of(&[("g", Fetched::Failed("network".to_owned()))]);
        let d = decide(&r, &two_good(), Why::Now, 10, &[]);
        assert_eq!((d.swap, d.retry_in), (false, Some(15 * 60)));
    }

    #[test]
    fn lists_turned_off_stop_blocking_even_when_nothing_came() {
        let in_index = ["a".to_owned(), "b".to_owned()];
        // a and b turned off, g turned on and not fetched: the index of
        // nothing takes out a and b, and g is left out until a later round
        let r = report_of(&[("g", Fetched::Failed("network".to_owned()))]);
        let d = decide(&r, &two_good(), Why::Now, 10, &in_index);
        assert!(d.swap && d.retry_in.is_none());
        assert_eq!(d.left_out, ["g"]);
        // every list turned off: a round of none, swapped in
        let d = decide(&report_of(&[]), &two_good(), Why::Now, 10, &in_index);
        assert!(d.swap && d.history.lists.is_empty());
        // and with no index in use either: nothing to wait for
        assert!(decide(&report_of(&[]), &History::default(), Why::Now, 10, &[]).swap);
        // b still on but once good and failing: it still keeps the index
        let r = report_of(&[("b", Fetched::Failed("network".to_owned()))]);
        let d = decide(&r, &two_good(), Why::Now, 10, &in_index);
        assert!(!d.swap);
    }

    #[test]
    fn every_list_failing_for_three_rounds_never_swaps_in_an_index_of_nothing() {
        let in_index = ["a".to_owned(), "b".to_owned()];
        let r = report_of(&[
            ("a", Fetched::Failed("network".to_owned())),
            ("b", Fetched::Failed("network".to_owned())),
        ]);
        let mut h = two_good();
        for now in 1..=5 {
            let d = decide(&r, &h, Why::Scheduled, now, &in_index);
            assert!(!d.swap, "round {now}");
            assert_eq!(d.left_out, Vec::<String>::new());
            assert_eq!(d.retry_in, Some(15 * 60));
            h = d.history;
        }
        assert_eq!(h.lists["a"].failed_rounds, 5);
        assert_eq!(h.lists["a"].last_good, Some(100), "kept");
        // one back: used, the other left out at once (worn out)
        let r = report_of(&[
            ("a", came(100)),
            ("b", Fetched::Failed("network".to_owned())),
        ]);
        let d = decide(&r, &h, Why::Retry, 6, &in_index);
        assert!(d.swap);
        assert_eq!(d.left_out, ["b"]);
    }

    #[test]
    fn the_memory_needed_is_reckoned_from_every_list_that_came() {
        let big = Wanted {
            name: "big".to_owned(),
            allow: false,
            subtree: false,
            tlds: false,
            source: Source::Urls(vec!["https://l.example/big".to_owned()]),
            rules: None,
        };
        let w = [big];
        let kb = |rules: u64| i64::try_from((rules * 17 + 4 * 1024 * 1024).div_ceil(1024)).unwrap();
        assert_eq!(needed_kb(&w, &History::default()), kb(UNKNOWN_RULES));
        // a round whose builder then failed: what came is noted all the same
        let mut h = History::default();
        let r = report_of(&[
            ("big", came(2_000_000)),
            ("gone", Fetched::Failed("network".to_owned())),
        ]);
        learn(&mut h, &r);
        assert_eq!(h.lists["big"].seen, Some(2_000_000));
        assert_eq!(h.lists["big"].last_good, None, "never good for it");
        assert!(!h.lists.contains_key("gone"));
        assert_eq!(needed_kb(&w, &h), kb(2_000_000));
        // the larger of it and the last good count
        h.lists.get_mut("big").unwrap().last_good = Some(3_000_000);
        assert_eq!(needed_kb(&w, &h), kb(3_000_000));
        // a round that keeps the index notes it too
        let d = decide(
            &report_of(&[("a", came(10)), ("b", came(50))]),
            &two_good(),
            Why::Now,
            1,
            &[],
        );
        assert!(!d.swap);
        assert_eq!(
            (d.history.lists["a"].seen, d.history.lists["a"].last_good),
            (Some(10), Some(100))
        );
    }

    #[test]
    fn with_no_index_built_since_the_start_the_retries_go_on() {
        // the round at the start, offline: 15 minutes, an hour, then every
        // half hour until something comes
        let r = report_of(&[("a", Fetched::Failed("network".to_owned()))]);
        let mut h = History::default();
        let mut waits = Vec::new();
        for (now, why) in [
            (0, Why::Now),
            (1, Why::Retry),
            (2, Why::Retry),
            (3, Why::Retry),
            (4, Why::Retry),
        ] {
            let d = decide(&r, &h, why, now, &[]);
            waits.push(d.retry_in);
            h = d.history;
        }
        assert_eq!(
            waits,
            [Some(900), Some(3600), Some(1800), Some(1800), Some(1800)]
        );
        // a scheduled round starts them again from the first
        assert_eq!(retry(&mut h, Why::Scheduled), Some(900));
        // with an index built: the next scheduled round after the second
        let mut h = two_good();
        assert_eq!(retry(&mut h, Why::Now), Some(900));
        assert_eq!(retry(&mut h, Why::Retry), Some(3600));
        assert_eq!(retry(&mut h, Why::Retry), None);
    }

    #[test]
    fn a_list_good_in_any_round_that_swaps_starts_its_count_again() {
        let r = report_of(&[
            ("a", Fetched::Failed("network".to_owned())),
            ("b", came(50)),
        ]);
        let mut h = two_good();
        for now in 1..=2 {
            h = decide(&r, &h, Why::Scheduled, now, &[]).history;
        }
        assert_eq!(h.lists["a"].failed_rounds, 2);
        // good again at an "Update now" that swaps
        let good = report_of(&[("a", came(100)), ("b", came(50))]);
        let d = decide(&good, &h, Why::Now, 3, &[]);
        assert!(d.swap);
        assert_eq!(d.history.lists["a"].failed_rounds, 0);
        // so one failed scheduled round later it still keeps the index
        let d = decide(&r, &d.history, Why::Scheduled, 4, &[]);
        assert!(!d.swap && d.left_out.is_empty());
    }

    #[test]
    fn a_new_garbled_list_is_used_as_on_a_first_build() {
        let garbled = Fetched::Came {
            lines: 10,
            rules: 3,
            not_understood: 7,
        };
        let r = report_of(&[("a", came(100)), ("b", came(50)), ("h", garbled)]);
        let d = decide(&r, &two_good(), Why::Now, 10, &[]);
        assert!(d.swap && d.left_out.is_empty());
        assert_eq!(d.verdicts[2].1, Verdict::Suspect);
        // used, not taken as a new normal after three rounds
        assert_eq!(d.accepted, Vec::<String>::new());
        assert_eq!(d.history.lists["h"].last_good, Some(3));
        // once in the index, it keeps it like any other
        let r = report_of(&[
            ("a", came(100)),
            ("b", came(50)),
            ("h", Fetched::Failed("network".to_owned())),
        ]);
        assert!(!decide(&r, &d.history, Why::Now, 20, &[]).swap);
    }

    #[test]
    fn three_exits_in_a_minute_are_a_crash_loop() {
        let mut exits = Vec::new();
        assert!(!crash_loop(&mut exits, 0));
        assert!(!crash_loop(&mut exits, 30));
        assert!(crash_loop(&mut exits, 59));
        let mut exits = Vec::new();
        assert!(!crash_loop(&mut exits, 0));
        assert!(!crash_loop(&mut exits, 30));
        assert!(!crash_loop(&mut exits, 60), "the first is a minute old");
    }

    #[test]
    fn the_front_from_procd_and_proc() {
        let reply = serde_json::json!({ "milkflint-dnsfilter": { "instances": {
            "front": { "running": true, "pid": 812 },
            "monitor": { "running": false }
        } } });
        assert_eq!(
            instance_pid(Some(&reply), "milkflint-dnsfilter", "front"),
            Some(812)
        );
        assert_eq!(
            instance_pid(Some(&reply), "milkflint-dnsfilter", "monitor"),
            None
        );
        assert_eq!(instance_pid(None, "milkflint-dnsfilter", "front"), None);
        assert_eq!(
            stat_parent("901 (milkflint-dns) S 812 901 901 0 -1"),
            Some(812)
        );
        assert_eq!(stat_parent("902 (a) b) S 7 1"), Some(7));
        assert_eq!(stat_parent("garbage"), None);
    }

    #[test]
    fn a_round_under_way_while_its_pid_runs_the_update_tool() {
        let progress = serde_json::json!({
            "pid": 7, "since": 100, "why": "scheduled", "stage": "building", "fetched": 2, "lists": 2,
        });
        let shown = serde_json::json!({
            "since": 100, "why": "scheduled", "stage": "building", "fetched": 2, "lists": 2,
        });
        assert_eq!(progress_pid(Some(&progress)), Some(7));
        for tool in [
            "/usr/libexec/milkflint/dnsfilter\0update\0scheduled\0",
            "dnsfilter\0update\0retry",
        ] {
            assert_eq!(updating(Some(&progress), tool), shown, "{tool:?}");
        }
        // another of the tool's commands, another program, no process
        for other in [
            "/usr/libexec/milkflint/dnsfilter\0prepare\0",
            "/usr/libexec/milkflint/dnsfilter-monitor\0",
            "/bin/sh\0-c\0dnsfilter update now",
            "",
        ] {
            assert_eq!(
                updating(Some(&progress), other),
                serde_json::Value::Null,
                "{other:?}"
            );
        }
        // no file, or one without a pid
        let tool = "/usr/libexec/milkflint/dnsfilter\0update\0now\0";
        assert_eq!(updating(None, tool), serde_json::Value::Null);
        let no_pid = serde_json::json!({ "stage": "fetching" });
        assert_eq!(progress_pid(Some(&no_pid)), None);
        assert_eq!(updating(Some(&no_pid), tool), serde_json::Value::Null);
    }

    #[test]
    fn a_process_own_memory_without_the_index_it_maps() {
        // the front in its jail, as 6.12 writes it: 9 MB resident, nearly all the mapped index
        let front = "Name:\tmilkflint-dns\nUmask:\t0022\nState:\tS (sleeping)\nTgid:\t4242\n\
            Ngid:\t0\nPid:\t4242\nPPid:\t4240\nTracerPid:\t0\nUid:\t855\t855\t855\t855\n\
            Gid:\t855\t855\t855\t855\nFDSize:\t64\nGroups:\t855 \nNStgid:\t4242\t2\n\
            NSpid:\t4242\t2\nKthread:\t0\nVmPeak:\t   20480 kB\nVmSize:\t   19876 kB\n\
            VmLck:\t       0 kB\nVmPin:\t       0 kB\nVmHWM:\t    9216 kB\nVmRSS:\t    9184 kB\n\
            RssAnon:\t     412 kB\nRssFile:\t     580 kB\nRssShmem:\t    8192 kB\n\
            VmData:\t    1024 kB\nVmStk:\t     132 kB\nThreads:\t1\nNoNewPrivs:\t1\n";
        assert_eq!(own_kb(front), Some(992));
        // a field missing (a kernel thread has none of them)
        assert_eq!(
            own_kb("Name:\tx\nRssAnon:\t412 kB\nRssShmem:\t8192 kB\n"),
            None
        );
        assert_eq!(own_kb("Name:\tkworker/0:1\nKthread:\t1\n"), None);
        // a name that only starts like one, and garbage
        assert_eq!(
            own_kb("RssAnonX:\t1 kB\nRssAnon:\t2 kB\nRssFile:\t3 kB\n"),
            Some(5)
        );
        assert_eq!(own_kb("RssAnon:\tlots kB\nRssFile:\t3 kB\n"), None);
        assert_eq!(own_kb("RssAnon:\t2\nRssFile:\t3 kB\n"), None);
        assert_eq!(own_kb(""), None);
        assert_eq!(own_kb("\u{0}\u{ff}garbage:::"), None);
    }

    #[test]
    fn the_files_beside_the_index_go_once_the_last_rounds_index_is_trusted() {
        let last = Some("00000000000000ab");
        // all four hold
        assert!(beside_unneeded(true, false, Some(0xab), last));
        // a round under way holds the lock
        assert!(!beside_unneeded(false, false, Some(0xab), last));
        // an index on trial
        assert!(!beside_unneeded(true, true, Some(0xab), last));
        // the front serving the one before (a load still to come), one it
        // fell back to, or none
        assert!(!beside_unneeded(true, false, Some(0xcd), last));
        assert!(!beside_unneeded(true, false, None, last));
        // a last round that put no index in place, or no round at all
        assert!(!beside_unneeded(true, false, Some(0xab), None));
        assert!(!beside_unneeded(true, false, None, None));
        // the state's index as the update tool writes it, or garbled
        assert!(beside_unneeded(true, false, Some(0xab), Some("ab")));
        assert!(!beside_unneeded(true, false, Some(0xab), Some("0xab")));
        assert!(!beside_unneeded(true, false, Some(0xab), Some("")));
        assert!(!beside_unneeded(
            true,
            false,
            Some(0xab),
            Some("not an index")
        ));
    }

    #[test]
    fn the_shipped_catalog_names_the_lists_a_new_router_has_on() {
        const SHIPPED: &str = include_str!(
            "../../../../../../package/milkflint/milkflint-ui/files/features/dnsfilter/lists.json"
        );
        let ids: Vec<String> = catalog(SHIPPED).into_iter().map(|e| e.id).collect();
        assert!(ids.len() > 1, "the catalog reads");
        let whole: serde_json::Value = serde_json::from_str(SHIPPED).unwrap();
        // what the first boot (uci-defaults) turns on: lists of the catalog
        let first: Vec<&str> = whole["first_boot"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(serde_json::Value::as_str)
            .collect();
        assert_ne!(first, Vec::<&str>::new());
        assert!(
            first.iter().all(|id| ids.iter().any(|x| x == id)),
            "{first:?}"
        );
        assert!(
            whole.get("presets").is_none(),
            "no presets: nothing reads them"
        );
    }

    #[test]
    fn the_pages_arguments() {
        assert_eq!(
            page_name(" Ads.Example.COM. ").as_deref(),
            Some("ads.example.com")
        );
        assert_eq!(page_name("a b"), None);
        assert_eq!(page_name("$(reboot)"), None);
        assert_eq!(record_type(None), Some(1));
        assert_eq!(record_type(Some("AAAA")), Some(28));
        assert_eq!(record_type(Some("65")), Some(65));
        assert_eq!(record_type(Some(" https ")), Some(65));
        assert_eq!(record_type(Some("Mx")), Some(15));
        assert_eq!(record_type(Some("A|AAAA")), None);
        assert_eq!(record_type(Some("0")), None);
        assert_eq!(record_type(Some("mx; reboot")), None);
        assert_eq!(top_list(Some("devices")), Some(mfdns_ctl::TopList::Devices));
        assert_eq!(top_list(Some("all")), None);
        let cat = catalog(CATALOG_TEXT);
        assert_eq!(own_id(Some("my_list2"), &cat).as_deref(), Some("my_list2"));
        for bad in [
            "ads",
            "dnsfilter",
            "list_hagezi_pro",
            "My",
            "a-b",
            "",
            "../x",
            &"x".repeat(33),
        ] {
            assert_eq!(own_id(Some(bad), &cat), None, "{bad}");
        }
        assert_eq!(
            masked("https://u:p@k.example/l?key=s3cret"),
            "https://k.example/…"
        );
        assert_eq!(import_url("http://x.example/"), None);
        assert_eq!(
            import_url(" https://x.example/l "),
            Some("https://x.example/l".to_owned())
        );
        assert_eq!(page_name("shop.example.."), None);
        assert_eq!(page_name("shop.example\n"), None);
        assert_eq!(page_name("a.example\nother.example"), None);
    }

    #[test]
    fn your_own_rules_say_which_lines_they_do_not_take() {
        let c = rules_check(
            "! mine\n||ads.example.com^\n@@||shop.example.com^\ncom\n/regex/\nplain.example.org\n",
        );
        assert_eq!(c.lines, 6);
        assert_eq!(c.rules, 3);
        assert_eq!(
            c.problems.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
            [4, 5]
        );
        assert_eq!(c.problems[1].1, "regex");
        assert_eq!(rules_check("").problems, []);
    }

    #[test]
    fn rules_preview_observes_the_whole_files_limits_and_counts_each_line_once() {
        let mut text = String::from("0.0.0.0 a b ok.example\r\n");
        text.push_str(&"a.b\n".repeat(mfdns_build::OWN_RULES_MAX - 1));
        text.push_str("@@||ok.example^");
        let check = rules_check(&text);
        assert_eq!(check.rules, 2);
        assert_eq!(check.problems, [(1, "top-level"), (10_001, "rule-limit")]);
        assert_eq!(rules_to_save(&text, None), Err("rule_limit"));
        assert_eq!(
            rules_check(&"/bad/\n".repeat(100)).problems.len(),
            PROBLEMS_SHOWN
        );
    }

    #[test]
    fn the_schedules_line() {
        let block = CRON.crontab(
            "",
            Some("27 3 * * * /usr/libexec/milkflint/dnsfilter update scheduled"),
        );
        assert!(block.starts_with("# milkflint-dnsfilter begin"));
    }
}
