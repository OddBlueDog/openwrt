//! App blocks and time limits, worked out for a moment: who is kept from
//! what, what each limit has left, and which devices are off the internet
//! for having spent theirs.
//!
//! [`evaluate`] is the one place that says, for the service that enforces it
//! and for the page that shows it.

use std::collections::{BTreeMap, HashMap};

use indexmap::IndexMap;
use milkflint_core::names::{format_mac, parse_mac};
use milkflint_sys::Root;
use milkflint_sys::uci::{Package, values};
use serde::{Deserialize, Serialize};

use super::budget::{self, Budget, Count, Then, Usage};
use super::controls::{self, AppRule, Spent, Time};
use super::model::State;
use crate::apps::{Catalog, Kept, KeptFile};
use crate::dnsfilter::policies::is_network;

pub use super::budget::Standing;

/// What has been used, in RAM.
pub const USAGE_PATH: &str = "/var/run/milkflint/device-control-budgets.json";
/// And on flash: written when the service stops and when a limit runs out,
/// so a restart of the router gives no fresh allowance. Not on every count:
/// pulling the power loses what was used since.
pub const KEPT_USAGE_PATH: &str = "/etc/milkflint/device-control-budgets.json";

/// What `/etc/config/milkflint` says.
#[derive(Debug, Default)]
pub struct Config<'a> {
    pub rules: Vec<AppRule<'a>>,
    pub budgets: Vec<Budget>,
    /// Each person's devices.
    pub people: IndexMap<&'a str, Vec<[u8; 6]>>,
}

impl<'a> Config<'a> {
    pub fn read(milkflint: Option<&'a Package>, catalog: &Catalog) -> Self {
        let people = milkflint
            .into_iter()
            .flat_map(|m| m.of_type("person"))
            .map(|(_, s)| {
                let macs = values(s.get("device"))
                    .iter()
                    .filter_map(|m| parse_mac(m))
                    .collect();
                (s.name.as_str(), macs)
            })
            .collect();
        Self {
            rules: controls::app_rules(milkflint, catalog),
            budgets: budget::budgets(milkflint, catalog),
            people,
        }
    }

    fn devices(&self, target: &str) -> &[[u8; 6]] {
        self.people.get(target).map_or(&[], Vec::as_slice)
    }

    /// The devices a limit counts.
    pub fn counted(&self) -> Vec<[u8; 6]> {
        let mut macs: Vec<[u8; 6]> = self
            .budgets
            .iter()
            .flat_map(|b| self.devices(&b.target))
            .copied()
            .collect();
        macs.sort_unstable();
        macs.dedup();
        macs
    }
}

/// What has been used of each limit, and who is off for it: the file the
/// firewall's include reads too.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Book {
    pub usage: BTreeMap<String, Usage>,
    /// Devices off the internet, and when that ends (Unix time).
    pub off: BTreeMap<String, i64>,
}

impl Book {
    /// The router's: what is in RAM, or after a restart what was kept.
    pub fn load(root: &Root) -> Self {
        [USAGE_PATH, KEPT_USAGE_PATH]
            .iter()
            .find_map(|path| {
                let text = root.read(path).ok().flatten()?;
                serde_json::from_str(&text).ok()
            })
            .unwrap_or_default()
    }

    /// Writes it to `path`.
    ///
    /// # Errors
    /// The file can't be written.
    pub fn save(&self, root: &Root, path: &str) -> std::io::Result<()> {
        let mut text = serde_json::to_string(self).map_err(std::io::Error::other)?;
        text.push('\n');
        root.write_atomic(path, text.as_bytes(), 0o600)
    }
}

/// The devices' use, from the last reading of the connections.
#[derive(Debug, Default)]
pub struct Traffic {
    /// Seconds from the reading before to this one; 0 when there was none
    /// now, and nothing is to be counted.
    pub elapsed: i64,
    /// Those to count for each device.
    pub used: HashMap<[u8; 6], i64>,
    /// Devices in use.
    pub active: Vec<[u8; 6]>,
    /// Seconds since the last reading.
    pub uncounted: i64,
}

/// How things stand at one moment.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub apps: IndexMap<String, Kept>,
    pub limits: IndexMap<String, Standing>,
    /// Devices off the internet for a spent limit, and until when.
    pub off: BTreeMap<String, i64>,
}

impl Outcome {
    /// What the DNS filter is told.
    pub fn kept(&self) -> KeptFile {
        self.apps
            .iter()
            .filter(|(_, kept)| kept.is_some())
            .map(|(target, kept)| (target.clone(), *kept))
            .collect()
    }
}

/// [`Outcome`] at `time`, what `traffic` has to count added to what has been
/// used.
pub fn evaluate<F: Fn(i64) -> i64>(
    config: &Config<'_>,
    state: &State,
    book: &mut Book,
    traffic: &Traffic,
    catalog: &Catalog,
    time: &Time<'_, F>,
) -> Outcome {
    let mut out = Outcome::default();
    let mut spent: HashMap<&str, Spent> = HashMap::new();
    for limit in &config.budgets {
        let devices = config.devices(&limit.target);
        let Some(period) = limit.period(time) else {
            continue;
        };
        let usage = book.usage.entry(limit.target.clone()).or_default();
        usage.roll(&period);
        match limit.count {
            // one minute, however many of the devices are in use
            Count::Active => {
                let seconds = devices
                    .iter()
                    .filter_map(|m| traffic.used.get(m))
                    .max()
                    .copied()
                    .unwrap_or(0);
                usage.count(seconds, period.limit);
            }
            Count::Session => {
                if usage.session_at == 0 {
                    // one from before that was kept: since the last look
                    usage.session_at = time.now.saturating_sub(traffic.elapsed);
                }
                usage.settle(time.now, period.limit);
            }
        }
        let active = devices.iter().any(|m| traffic.active.contains(m));
        let standing = budget::standing(limit, &period, usage, active, traffic.uncounted, time.now);
        match limit.then {
            Then::Apps(apps) if standing.blocks || standing.ends_at.is_some() => {
                let taken = Spent {
                    apps,
                    ends_at: standing.ends_at,
                };
                let _ = spent.insert(&limit.target, taken);
            }
            Then::Internet if standing.blocks => {
                for mac in devices.iter().map(|m| format_mac(m)) {
                    if state.extra.get(&mac).is_none_or(|&until| until <= time.now) {
                        let until = out.off.entry(mac).or_default();
                        *until = (*until).max(standing.period_ends);
                    }
                }
            }
            Then::Apps(_) | Then::Internet => {}
        }
        let _ = out.limits.insert(limit.target.clone(), standing);
    }
    book.usage
        .retain(|target, _| config.budgets.iter().any(|b| b.target == *target));
    book.off.clone_from(&out.off);

    // the networks first: what they are kept from is what a person can be
    // let have
    let (networks, people): (Vec<&str>, Vec<&str>) = config
        .rules
        .iter()
        .map(|r| r.target)
        .chain(state.block.keys().map(String::as_str))
        .chain(state.allow.keys().map(String::as_str))
        .chain(spent.keys().copied())
        .partition(|target| is_network(target));
    let mut theirs = 0;
    for target in networks.into_iter().chain(people) {
        if !out.apps.contains_key(target) {
            let taken = spent.get(target).copied().unwrap_or_default();
            let kept =
                controls::blocked(target, &config.rules, state, catalog, taken, theirs, time);
            if is_network(target) {
                theirs |= kept.apps | kept.soon;
            }
            let _ = out.apps.insert(target.to_owned(), kept);
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use super::super::model::Override;
    use super::*;

    /// Monday 2026-01-05 12:00 UTC.
    const NOON: i64 = 1_767_571_200 + 12 * 3600;
    const MIDNIGHT: i64 = NOON + 12 * 3600;
    const PHONE: &str = "02:00:00:00:00:01";
    const TABLET: &str = "02:00:00:00:00:02";

    const CATALOG: &str = r#"{"apps":[
        {"id":"clips","name":"Clips","category":"video","domains":["clips.example"]}
    ]}"#;

    fn package(budgets: &str) -> Package {
        Package::parse(
            "milkflint",
            &format!(
                "config person 'devctl_kid1'\n\tlist device '{PHONE}'\n\tlist device '{TABLET}'\n\
                 config person 'devctl_kid2'\n\tlist device '{TABLET}'\n{budgets}"
            ),
        )
        .unwrap()
    }

    fn limit(target: &str, options: &str) -> String {
        format!("config devctl_budget '{target}_budget'\n\toption target '{target}'\n{options}")
    }

    fn utc(_: i64) -> i64 {
        0
    }

    /// One tick at `now` with these seconds to count for each device named.
    fn look(
        m: &Package,
        state: &State,
        book: &mut Book,
        used: &[(&str, i64)],
        now: i64,
    ) -> Outcome {
        let catalog = Catalog::parse(CATALOG);
        let used: HashMap<[u8; 6], i64> = used
            .iter()
            .map(|&(mac, n)| (parse_mac(mac).unwrap(), n))
            .collect();
        let traffic = Traffic {
            elapsed: 30,
            active: used.keys().copied().collect(),
            used,
            uncounted: 0,
        };
        let time = Time {
            now,
            offset: &utc,
            clock_set: true,
        };
        evaluate(
            &Config::read(Some(m), &catalog),
            state,
            book,
            &traffic,
            &catalog,
            &time,
        )
    }

    #[test]
    fn a_minute_is_counted_once_however_many_devices_are_in_use() {
        let m = package(&limit("devctl_kid1", "\toption weekday_mins '60'\n"));
        let mut book = Book::default();
        let none = State::default();
        let found = look(&m, &none, &mut book, &[(PHONE, 30), (TABLET, 30)], NOON);
        assert_eq!(found.limits["devctl_kid1"].used, 30);
        let then = look(&m, &none, &mut book, &[(TABLET, 30)], NOON + 30);
        assert_eq!(then.limits["devctl_kid1"].used, 60);
        assert!(then.off.is_empty());
    }

    #[test]
    fn a_spent_limit_takes_the_internet_but_not_from_a_device_given_extra_time() {
        let m = package(&limit("devctl_kid1", "\toption weekday_mins '1'\n"));
        let mut book = Book::default();
        let mut state = State::default();
        let found = look(&m, &state, &mut book, &[(PHONE, 60)], NOON);
        assert_eq!(
            found.off,
            BTreeMap::from([(PHONE.to_owned(), MIDNIGHT), (TABLET.to_owned(), MIDNIGHT)])
        );
        assert_eq!(book.off, found.off);
        let _ = state.extra.insert(PHONE.to_owned(), NOON + 600);
        let then = look(&m, &state, &mut book, &[], NOON + 30);
        assert_eq!(then.off.keys().collect::<Vec<_>>(), [TABLET]);
        // and the next day starts again
        let later = look(&m, &state, &mut book, &[], MIDNIGHT);
        assert!(later.off.is_empty());
        assert_eq!(later.limits["devctl_kid1"].used, 0);
    }

    #[test]
    fn a_day_without_a_limit_counts_and_blocks_nothing() {
        let m = package(&limit("devctl_kid1", "\toption weekday_mins '1'\n"));
        let mut book = Book::default();
        let saturday = NOON + 5 * 86_400;
        let none = State::default();
        let found = look(&m, &none, &mut book, &[(PHONE, 60)], saturday);
        assert_eq!((found.limits.len(), found.off.len()), (0, 0));
        assert_eq!(book, Book::default());
    }

    #[test]
    fn a_device_of_two_people_counts_for_both_and_is_off_when_either_is_out() {
        let m = package(&format!(
            "{}{}",
            limit("devctl_kid1", "\toption weekday_mins '60'\n"),
            limit("devctl_kid2", "\toption weekday_mins '1'\n")
        ));
        let mut book = Book::default();
        let found = look(&m, &State::default(), &mut book, &[(TABLET, 60)], NOON);
        assert_eq!(found.limits["devctl_kid1"].used, 60);
        assert_eq!(found.limits["devctl_kid2"].left, 0);
        assert_eq!(found.off.keys().collect::<Vec<_>>(), [TABLET]);
    }

    #[test]
    fn a_limit_on_apps_blocks_them_and_tells_the_filter_before_it_does() {
        let m = package(&limit(
            "devctl_kid1",
            "\toption weekday_mins '5'\n\toption then 'apps'\n\tlist app 'clips'\n",
        ));
        let mut book = Book::default();
        let none = State::default();
        let found = look(&m, &none, &mut book, &[(PHONE, 60)], NOON);
        let kept = found.kept()["devctl_kid1"];
        assert_eq!((kept.apps, kept.soon, kept.soon_at), (0, 1, NOON + 240));
        let then = look(&m, &none, &mut book, &[(PHONE, 240)], NOON + 30);
        assert_eq!(then.kept()["devctl_kid1"].apps, 1);
        assert!(then.off.is_empty());
    }

    #[test]
    fn the_filter_is_not_told_to_shorten_ttls_for_a_limit_that_resets_first() {
        let m = package(&limit(
            "devctl_kid1",
            "\toption weekday_mins '5'\n\toption then 'apps'\n\tlist app 'clips'\n",
        ));
        let now = MIDNIGHT - 60;
        for used in [60, 240] {
            let found = look(
                &m,
                &State::default(),
                &mut Book::default(),
                &[(PHONE, used)],
                now,
            );
            assert!(found.kept().is_empty());
        }
    }

    #[test]
    fn a_session_counts_while_it_runs_whoever_is_in_use() {
        let m = package(&limit(
            "devctl_kid1",
            "\toption weekday_mins '10'\n\toption count 'session'\n",
        ));
        let mut book = Book::default();
        let none = State::default();
        let used = |found: &Outcome| found.limits["devctl_kid1"].used;
        assert_eq!(used(&look(&m, &none, &mut book, &[(PHONE, 30)], NOON)), 0);
        book.usage.get_mut("devctl_kid1").unwrap().session = NOON + 60;
        let running = look(&m, &none, &mut book, &[], NOON + 30);
        assert_eq!(used(&running), 30);
        // its last half too, though it was over by this look
        let over = look(&m, &none, &mut book, &[(PHONE, 30)], NOON + 90);
        assert_eq!(used(&over), 60);

        // one started between two looks is counted from its start, and to its
        // end however late the look after it is
        let mut exact = Book::default();
        let _ = look(&m, &none, &mut exact, &[], NOON);
        let u = exact.usage.get_mut("devctl_kid1").unwrap();
        (u.session_at, u.session) = (NOON + 13, NOON + 58);
        let mid = look(&m, &none, &mut exact, &[(PHONE, 20)], NOON + 20);
        assert_eq!(used(&mid), 7);
        // what the page says when it ends stays put
        assert_eq!(mid.limits["devctl_kid1"].ends_at, Some(NOON + 58));
        let more = look(&m, &none, &mut exact, &[], NOON + 33);
        assert_eq!(more.limits["devctl_kid1"].ends_at, Some(NOON + 58));
        let done = look(&m, &none, &mut exact, &[(PHONE, 20)], NOON + 65);
        assert_eq!(used(&done), 45);
        assert!(done.limits["devctl_kid1"].blocks);
        let after = look(&m, &none, &mut exact, &[(PHONE, 20)], NOON + 85);
        assert_eq!(used(&after), 45);
        assert_eq!(exact.usage["devctl_kid1"].session, 0);
        assert_eq!(exact.usage["devctl_kid1"].session_at, 0);
    }

    #[test]
    fn a_group_is_let_have_its_networks_apps_and_nothing_a_limit_took() {
        let m = package(&format!(
            "{}config devctl_apps 'net_lan_a1'\n\toption target 'net_lan'\n\tlist app 'clips'\n",
            limit("devctl_kid1", "\toption weekday_mins '1'\n")
        ));
        let mut book = Book::default();
        let mut state = State::default();
        let before = look(&m, &state, &mut book, &[], NOON).kept();
        assert_eq!(before.keys().collect::<Vec<_>>(), ["net_lan"]);
        let everything = Override {
            apps: Vec::new(),
            until: NOON + 3600,
        };
        let _ = state.allow.insert("devctl_kid1".to_owned(), everything);
        let kept = look(&m, &state, &mut book, &[], NOON).kept();
        assert_eq!((kept["devctl_kid1"].allowed, kept["net_lan"].apps), (1, 1));
        // and over
        assert_eq!(look(&m, &state, &mut book, &[], NOON + 3600).kept(), before);
    }

    #[test]
    fn a_limit_changed_while_it_runs_keeps_what_was_used() {
        let less = package(&limit("devctl_kid1", "\toption weekday_mins '1'\n"));
        let more = package(&limit("devctl_kid1", "\toption weekday_mins '10'\n"));
        let mut book = Book::default();
        let none = State::default();
        let _ = look(&less, &none, &mut book, &[(PHONE, 60)], NOON);
        let found = look(&more, &none, &mut book, &[], NOON + 30);
        assert_eq!(
            (
                found.limits["devctl_kid1"].used,
                found.limits["devctl_kid1"].left
            ),
            (60, 540)
        );
        assert!(found.off.is_empty());
        // and one removed is forgotten
        let _ = look(&package(""), &none, &mut book, &[], NOON + 60);
        assert_eq!(book, Book::default());
    }

    #[test]
    fn what_was_used_comes_back_from_flash_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("etc/milkflint")).unwrap();
        std::fs::create_dir_all(dir.path().join("var/run/milkflint")).unwrap();
        let root = Root::at(dir.path());
        assert_eq!(Book::load(&root), Book::default());
        let mut kept = Book::default();
        kept.usage.entry("devctl_kid1".to_owned()).or_default().used = 60;
        kept.save(&root, KEPT_USAGE_PATH).unwrap();
        assert_eq!(Book::load(&root), kept);
        // what is in RAM is newer
        let mut now = kept.clone();
        now.usage.entry("devctl_kid1".to_owned()).or_default().used = 90;
        now.save(&root, USAGE_PATH).unwrap();
        assert_eq!(Book::load(&root), now);
    }
}
