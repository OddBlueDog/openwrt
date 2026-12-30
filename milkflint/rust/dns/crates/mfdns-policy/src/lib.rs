//! What MilkFlint's DNS filter does with a lookup.
//!
//! A [`Policy`] is the settings, the user's own rules and the index of the
//! lists. Given a query it says what to do ([`Policy::decide`]): answer it
//! here, with which answer, or pass it to the resolver; and given the
//! resolver's answer it says whether a CNAME target in it is blocked
//! ([`Policy::screen`]). With each goes the [`Verdict`]: why. Both are
//! asked for one [`Profile`]: what the asking device is filtered by
//! ([`Profiles::of`]).
//!
//! The order of precedence:
//!
//! 1. Protocol rules and special names.
//! 2. An app the profile is kept from ([`Apps`]): blocked, whatever else
//!    says. A pause, the user's allow rules and observing do not lift it,
//!    nor keep a CNAME target that is an app's from being blocked.
//! 3. Paused: pass everything on.
//! 4. The user's allow rules. No list or block rule overrides them.
//! 5. The user's block rules. Steps 5 to 7 leave out what the profile
//!    does not block by.
//! 6. A list added as an allowlist allows across all lists.
//! 7. Across blocklists, an explicit `@@` exception wins at equal
//!    priority. `$important` beats ordinary rules. Exclusions generated
//!    by `$denyallow`, RPZ passthrough or dnsmasq's `server=/…/#` stay
//!    local to their list, and lift its blocks on the names above them
//!    and its wider ones on the same name.
//! 8. Otherwise pass it on and apply 2 and 4 to 7 to each CNAME target,
//!    using the record type of the alias itself.
//! 9. A name that is not blocked, of a service the profile asks for safe
//!    results, is asked for under that service's other name ([`Rewrite`]).
//!
//! No list can block a protected name ([`PROTECTED`] and the names in
//! [`Settings::protected`]): that is decided here, where the index is
//! used, whatever the index holds.
//!
//! The crate has no allocator and no `unsafe`, and does no input or
//! output: a name and the rules in, a decision out.

#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

mod apps;
mod profile;
mod safe;
#[cfg(test)]
mod tests;

pub use apps::{AppDomain, Apps};
pub use profile::{APPROACH, Client, Profile, Profiles, Restrict, Subnet};
pub use safe::Rewrite;

use core::cmp::Ordering;

use mfdns_index::{Domain, Exact, Index, Kind, ListSet, MAX_DOMAIN, Scope};
use mfdns_wire::{
    Answer, Authority, Class, ExtendedError, Name, Query, QueryError, Rcode, RecordType, Reply,
    Response, Ttl,
};

/// The names no list may block, nor anything under them: the reverse and
/// infrastructure tree, and the names reserved for local use (RFC 6761,
/// RFC 6762). `home.arpa` (RFC 8375) is under the first.
pub const PROTECTED: [&str; 5] = ["arpa", "localhost", "local", "test", "invalid"];

/// The name the monitor asks to see that the front answers. Answered
/// here, with no records.
pub const HEALTH_NAME: &str = "health.dnsfilter.milkflint.invalid";

/// A name that is always blocked: asked through the redirect, it shows
/// that blocking works from end to end.
pub const TEST_NAME: &str = "blocked.dnsfilter.milkflint.invalid";

/// Discovery of designated resolvers (RFC 9462): everything under it is
/// answered here. Passed on, it would let a device move to the provider's
/// own encrypted DNS and past the filter.
const DISCOVERY: &[u8] = b"resolver.arpa";

/// The name browsers ask before switching to DNS over HTTPS of their own.
const BROWSER_CANARY: &[u8] = b"use-application-dns.net";

/// The names iCloud Private Relay asks before it turns itself on.
const PRIVATE_RELAY: [&[u8]; 2] = [b"mask.icloud.com", b"mask-h2.icloud.com"];

/// A setting that is on or off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    /// On.
    On,
    /// Off.
    Off,
}

/// What the filter does with a name the rules block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Answers it as blocked.
    Block,
    /// Passes it on, and only notes that it would have been blocked: a
    /// way to try a list on real traffic without breaking a site.
    Observe,
}

/// Whether the rules are being applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filtering {
    /// They are.
    On,
    /// Paused: everything is passed on, special names apart.
    Paused,
}

/// What a blocked name gets back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockedWith {
    /// The null address for A and AAAA, an empty answer for every other
    /// type.
    NullAddress,
    /// NXDOMAIN, whatever was asked.
    NxDomain,
}

/// The settings a decision depends on.
#[derive(Clone, Copy, Debug)]
pub struct Settings<'a> {
    /// Block, or only observe.
    pub mode: Mode,
    /// On, or paused.
    pub filtering: Filtering,
    /// The answer a blocked name gets.
    pub blocked_with: BlockedWith,
    /// How long an answer made here may be cached. Short, so that an
    /// allow rule takes effect quickly.
    pub ttl: Ttl,
    /// "Keep browsers on the router's DNS": answer the browsers' canary
    /// name so that they do not switch to DNS over HTTPS of their own.
    pub keep_browsers: Switch,
    /// "Turn off iCloud Private Relay on this network": answer its names
    /// the way Apple documents for that.
    pub private_relay_off: Switch,
    /// Names no list may block, beside [`PROTECTED`]: the local domain
    /// and the router's own name.
    pub protected: &'a [Domain<'a>],
}

/// Everything a decision is made from.
#[derive(Clone, Copy, Debug)]
pub struct Policy<'a> {
    /// The settings.
    pub settings: Settings<'a>,
    /// The user's own rules: records of [`Kind::Allow`] and
    /// [`Kind::Block`], with no lists.
    pub own: Exact<'a>,
    /// The index of the lists; `None` until the first one is built.
    pub index: Option<Index<'a>>,
    /// The profiles, and who is bound to each.
    pub profiles: Profiles<'a>,
    /// The domains of the apps a profile is kept from, or soon will be.
    pub apps: Apps<'a>,
}

/// A name or a kind of query that is answered here whatever the rules say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Special {
    /// Under `resolver.arpa`: no records.
    Discovery,
    /// The browsers' canary name, for A and AAAA: NXDOMAIN.
    BrowserCanary,
    /// One of iCloud Private Relay's names: NXDOMAIN.
    PrivateRelay,
    /// A query for ANY: the one stand-in record of RFC 8482.
    Any,
    /// [`HEALTH_NAME`]: no records. Kept out of statistics.
    Health,
    /// [`TEST_NAME`]: the answer a blocked name gets. Kept out of
    /// statistics.
    Test,
}

/// Whose rule decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    /// One of the user's own rules.
    OwnRule,
    /// These lists.
    Lists(ListSet),
    /// The name is these apps', which the profile is kept from.
    Apps(u64),
}

/// Where the rule matched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Through {
    /// On the name that was asked.
    Name,
    /// On a CNAME target in the answer.
    Alias,
}

/// The rule that decided a lookup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Match {
    /// Whose rule it is.
    pub cause: Cause,
    /// How many labels, from the right, of the name it matched the rule
    /// is on: the "matching suffix".
    pub labels: u8,
    /// Whether it matched the name asked or a CNAME target.
    pub through: Through,
}

/// Why a lookup is treated as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Answered here for what it is, not for what the rules say.
    Special(Special),
    /// Blocked.
    Blocked(Match),
    /// Would be blocked, but the filter only observes: passed on.
    Observed(Match),
    /// Allowed by a rule that says so: passed on, its answer unchecked.
    Allowed(Match),
    /// No rule says anything about it: passed on.
    Unlisted,
    /// The filter is paused: passed on.
    Paused,
    /// Asked for under another name, for the profile's safe results.
    Rewritten(Rewrite),
}

/// Whether the resolver's answer is to be looked into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    /// Its CNAME targets may be blocked as a name is, by lists and as an
    /// app's.
    Aliases,
    /// Its CNAME targets may be an app's; no list decides them.
    Apps,
    /// It goes to the device as it comes.
    Nothing,
}

/// What to do with a lookup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Answer it here, with this reply.
    Answer(Reply),
    /// Pass it to the resolver.
    Forward(Screen),
    /// Pass it on asking for the other name, and give the device that
    /// name's answer as its own.
    Rewrite(Rewrite),
}

/// What to do with a lookup, and why.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decision {
    /// Why.
    pub verdict: Verdict,
    /// What to do.
    pub action: Action,
}

/// What the rules come to for one name.
enum Found {
    Unlisted,
    Allowed(Match),
    Blocked(Match),
}

/// Matching lists and the depth of the first rule at this priority.
#[derive(Clone, Copy, Default)]
struct Sources {
    lists: ListSet,
    depth: u8,
}

impl Sources {
    fn add(&mut self, lists: ListSet, domain: Domain<'_>) {
        if self.lists.is_empty() {
            self.depth = labels(domain);
        }
        self.lists = self.lists.union(lists);
    }

    fn found(self) -> Option<Match> {
        (!self.lists.is_empty()).then_some(Match {
            cause: Cause::Lists(self.lists),
            labels: self.depth,
            through: Through::Name,
        })
    }
}

/// The lists whose blocks do not count for a name.
#[derive(Clone, Copy)]
struct Excluded<'a, 'd> {
    /// The lists the profile skips: each is as one that excludes every
    /// name.
    skip: ListSet,
    /// Where the exclusions on the name are, if there are any.
    exclusions: Option<(Exact<'a>, Domain<'d>, RecordType)>,
}

impl Excluded<'_, '_> {
    /// Those for a block on `suffix`, which in the lists of `subtree` is
    /// on that name and everything under it. A list's exclusion lifts its
    /// blocks on the names above it. A block on the same name stands, as
    /// in dnsmasq, unless the exclusion is the narrower of the two: for
    /// the name alone, or for those under it alone. A block closer to the
    /// name asked stands.
    fn at(self, suffix: Domain<'_>, subtree: ListSet) -> ListSet {
        let Some((table, domain, kind)) = self.exclusions else {
            return self.skip;
        };
        table
            .matches(domain)
            .filter(|r| r.kind == Kind::Exclusion && r.types.contains(kind.0))
            .fold(self.skip, |all, r| {
                // both are suffixes of one name: as long is the same
                let lifted = match r.domain.as_bytes().len().cmp(&suffix.as_bytes().len()) {
                    Ordering::Greater => r.lists,
                    Ordering::Equal if r.scope != Scope::Subtree => r.lists.intersection(subtree),
                    Ordering::Equal | Ordering::Less => ListSet::EMPTY,
                };
                all.union(lifted)
            })
    }
}

/// The small exact table holds every exception, and any rule with a
/// priority or a type constraint. Ordinary blocks stay in the hash index.
fn exact_decision<'a, 'd>(
    table: Exact<'a>,
    domain: Domain<'d>,
    kind: RecordType,
    skip: ListSet,
) -> (Option<Found>, Excluded<'a, 'd>) {
    let mut allow = Sources::default();
    let mut exception = Sources::default();
    let mut important = Sources::default();
    let mut important_exception = Sources::default();
    let mut typed_block = Sources::default();
    let mut excluded = Excluded {
        skip,
        exclusions: None,
    };
    let applicable = || table.matches(domain).filter(|r| r.types.contains(kind.0));
    for record in applicable() {
        let lists = record.lists.minus(skip);
        if lists.is_empty() {
            continue;
        }
        let sources = match record.kind {
            Kind::Allow => &mut allow,
            Kind::Exception => &mut exception,
            Kind::Important => &mut important,
            Kind::ImportantException => &mut important_exception,
            Kind::Block => &mut typed_block,
            Kind::Exclusion => {
                excluded.exclusions = Some((table, domain, kind));
                continue;
            }
        };
        sources.add(lists, record.domain);
    }
    let block = |sources: Sources, rule| {
        let mut left = sources;
        // An exclusion can take some of the blocks, the first among them.
        if excluded.exclusions.is_some() && !sources.lists.is_empty() {
            left = Sources::default();
            for record in applicable().filter(|r| r.kind == rule) {
                let subtree = match record.scope {
                    Scope::Subtree => record.lists,
                    Scope::Host | Scope::Descendants => ListSet::EMPTY,
                };
                left.add(
                    record.lists.minus(excluded.at(record.domain, subtree)),
                    record.domain,
                );
            }
        }
        left.found().map(Found::Blocked)
    };
    let verdict = allow
        .found()
        .or_else(|| important_exception.found())
        .map(Found::Allowed)
        .or_else(|| block(important, Kind::Important))
        .or_else(|| exception.found().map(Found::Allowed))
        .or_else(|| block(typed_block, Kind::Block));
    (verdict, excluded)
}

/// The number of labels in `domain`.
fn labels(domain: Domain<'_>) -> u8 {
    // a name of 253 octets has at most 127
    u8::try_from(domain.suffixes().count()).unwrap_or(u8::MAX)
}

/// What to do with a packet that is not a query the filter reads: the
/// response code of a header-only answer ([`mfdns_wire::refusal`]), or
/// `None` to drop it.
///
/// A fragment cannot be answered and a response must not be. Another
/// opcode is not implemented; anything else is a format error.
pub const fn refusal_for(error: QueryError) -> Option<Rcode> {
    match error {
        QueryError::Short | QueryError::Response => None,
        QueryError::Opcode(_) => Some(Rcode::NOTIMP),
        QueryError::Questions(_) | QueryError::Truncated | QueryError::Name(_) => {
            Some(Rcode::FORMERR)
        }
    }
}

/// The longest text [`key_text`] writes.
pub const KEY_TEXT_MAX: usize = MAX_DOMAIN;

/// A statistics key safe to show on one line.
///
/// Only real label boundaries become dots. Escape every octet outside
/// the rule alphabet as `\DDD`,
/// including backslashes, so two different labels cannot look the same.
/// Return `None` for the root or if the full spelling will not fit.
pub fn key_text<'b>(name: &Name, buffer: &'b mut [u8; KEY_TEXT_MAX]) -> Option<&'b [u8]> {
    let mut out = buffer.iter_mut();
    for (position, label) in name.labels().enumerate() {
        if position != 0 {
            *out.next()? = b'.';
        }
        for &byte in label {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_') {
                *out.next()? = byte.to_ascii_lowercase();
            } else {
                *out.next()? = b'\\';
                *out.next()? = b'0'.saturating_add(byte / 100);
                *out.next()? = b'0'.saturating_add(byte / 10 % 10);
                *out.next()? = b'0'.saturating_add(byte % 10);
            }
        }
    }
    let used = KEY_TEXT_MAX.saturating_sub(out.len());
    buffer.get(..used).filter(|text| !text.is_empty())
}

/// No rule can contain a literal dot within a label. Keep such a label
/// opaque using a byte outside the rule alphabet. This retains the depth
/// and every real ancestor, including strict wildcard matches. Never use
/// this key for display or to identify the original name.
fn lookup_domain<'b>(name: &Name, buffer: &'b mut [u8; MAX_DOMAIN]) -> Option<Domain<'b>> {
    Domain::for_lookup(name.labels(), buffer).ok()
}

/// What is left to look for in the answer to a name no list may block: a
/// CNAME target that is one of the apps `profile` is kept from.
const fn for_apps(profile: &Profile) -> Screen {
    if profile.apps == 0 {
        Screen::Nothing
    } else {
        Screen::Apps
    }
}

const fn forward(verdict: Verdict, screen: Screen) -> Decision {
    Decision {
        verdict,
        action: Action::Forward(screen),
    }
}

impl Policy<'_> {
    /// What to do with `query` from a device filtered by `profile`.
    pub fn decide(&self, query: &Query<'_>, profile: &Profile) -> Decision {
        // the rules are about the Internet's names; the other classes
        // carry a few diagnostic queries, which the resolver answers
        if query.class() != Class::IN {
            return forward(Verdict::Unlisted, Screen::Nothing);
        }
        self.examine(query.name(), query.kind(), profile)
    }

    /// What to do with a query of type `kind` for `name`, in the Internet
    /// class: [`Policy::decide`] without the packet, which is also what
    /// "Check a name" asks.
    pub fn examine(&self, name: &Name, kind: RecordType, profile: &Profile) -> Decision {
        let mut buffer = [0_u8; MAX_DOMAIN];
        let domain = lookup_domain(name, &mut buffer);
        if let Some(special) = self.special(domain, kind) {
            let reply = self.special_reply(special, kind);
            return Decision {
                verdict: Verdict::Special(special),
                action: Action::Answer(reply),
            };
        }
        if let Some(found) = domain.and_then(|domain| self.app(domain, profile.apps)) {
            return Decision {
                verdict: Verdict::Blocked(found),
                action: Action::Answer(self.blocked_reply(kind)),
            };
        }
        if self.settings.filtering == Filtering::Paused {
            return forward(Verdict::Paused, for_apps(profile));
        }
        let found = domain.map_or(Found::Unlisted, |domain| self.find(domain, kind, profile));
        if let Found::Blocked(found) = found
            && self.settings.mode == Mode::Block
        {
            return self.blocked(found, kind, profile);
        }
        if let Some(decision) = domain.and_then(|domain| self.rewritten(domain, kind, profile)) {
            return decision;
        }
        match found {
            Found::Blocked(found) => self.blocked(found, kind, profile),
            Found::Allowed(found) => forward(Verdict::Allowed(found), for_apps(profile)),
            Found::Unlisted => forward(Verdict::Unlisted, Screen::Aliases),
        }
    }

    /// The safe results `profile` asks for under `domain`, if it is one of
    /// their names: for addresses, the other name's; no records that would
    /// send a browser round it.
    fn rewritten(
        &self,
        domain: Domain<'_>,
        kind: RecordType,
        profile: &Profile,
    ) -> Option<Decision> {
        let rewrite = Rewrite::of(domain.as_bytes(), profile)?;
        let action = match kind {
            RecordType::A | RecordType::AAAA => Action::Rewrite(rewrite),
            RecordType::SVCB | RecordType::HTTPS => {
                Action::Answer(self.special_reply(Special::Discovery, kind))
            }
            _ => return None,
        };
        Some(Decision {
            verdict: Verdict::Rewritten(rewrite),
            action,
        })
    }

    /// Looks into the resolver's answer to a query that was passed on, for
    /// what `screen` said to: `None` to send it to the device as it is, or
    /// what to do instead because one of its CNAME targets is blocked.
    pub fn screen(
        &self,
        response: &Response<'_>,
        profile: &Profile,
        screen: Screen,
    ) -> Option<Decision> {
        if screen == Screen::Nothing || response.class() != Class::IN {
            return None;
        }
        let through_alias = |found| Match {
            through: Through::Alias,
            ..found
        };
        // the apps first: a list that only observes one target must not
        // keep a later one from being seen
        let app = response.aliases().find_map(|target| {
            let mut buffer = [0_u8; MAX_DOMAIN];
            self.app(lookup_domain(&target, &mut buffer)?, profile.apps)
        });
        if let Some(found) = app {
            return Some(Decision {
                verdict: Verdict::Blocked(through_alias(found)),
                action: Action::Answer(self.blocked_reply(response.kind())),
            });
        }
        if screen == Screen::Apps || self.settings.filtering == Filtering::Paused {
            return None;
        }
        response.aliases().find_map(|target| {
            let mut buffer = [0_u8; MAX_DOMAIN];
            let domain = lookup_domain(&target, &mut buffer)?;
            match self.find(domain, RecordType::CNAME, profile) {
                Found::Blocked(found) => {
                    Some(self.blocked(through_alias(found), response.kind(), profile))
                }
                Found::Allowed(_) | Found::Unlisted => None,
            }
        })
    }

    /// Whether `name` is one of `apps`' names.
    pub fn is_of_apps(&self, name: &Name, apps: u64) -> bool {
        let mut buffer = [0_u8; MAX_DOMAIN];
        apps != 0
            && lookup_domain(name, &mut buffer)
                .is_some_and(|domain| self.app(domain, apps).is_some())
    }

    /// Whether `response`'s name, or a CNAME target in it, is one of
    /// `apps`' names.
    pub fn any_of_apps(&self, response: &Response<'_>, apps: u64) -> bool {
        apps != 0
            && (self.is_of_apps(response.name(), apps)
                || response
                    .aliases()
                    .any(|target| self.is_of_apps(&target, apps)))
    }

    /// The match of `domain` among `apps`, if it is one of their names.
    fn app(&self, domain: Domain<'_>, apps: u64) -> Option<Match> {
        if apps == 0 {
            return None;
        }
        let (of, labels) = self.apps.of(domain);
        (of & apps != 0).then_some(Match {
            cause: Cause::Apps(of & apps),
            labels,
            through: Through::Name,
        })
    }

    /// What to do with the resolver's answer when nothing was kept of the
    /// query it answers, as over TCP: what [`Policy::decide`] says of its
    /// question now and, where that says to look into the answer, what
    /// [`Policy::screen`] finds there.
    pub fn review(&self, response: &Response<'_>, profile: &Profile) -> Decision {
        if response.class() != Class::IN {
            return forward(Verdict::Unlisted, Screen::Nothing);
        }
        let decision = self.examine(response.name(), response.kind(), profile);
        match decision.action {
            Action::Forward(screen) => self.screen(response, profile, screen).unwrap_or(decision),
            Action::Answer(_) | Action::Rewrite(_) => decision,
        }
    }

    /// A name the rules block: answered so, or only noted.
    fn blocked(&self, found: Match, kind: RecordType, profile: &Profile) -> Decision {
        match self.settings.mode {
            Mode::Block => Decision {
                verdict: Verdict::Blocked(found),
                action: Action::Answer(self.blocked_reply(kind)),
            },
            Mode::Observe => forward(Verdict::Observed(found), for_apps(profile)),
        }
    }

    /// Step 1: is this a name, or a kind of query, answered for what it
    /// is?
    fn special(&self, domain: Option<Domain<'_>>, kind: RecordType) -> Option<Special> {
        if kind == RecordType::ANY {
            return Some(Special::Any);
        }
        let domain = domain?;
        let name = domain.as_bytes();
        let address = kind == RecordType::A || kind == RecordType::AAAA;
        if name == DISCOVERY || name.ends_with(b".resolver.arpa") {
            Some(Special::Discovery)
        } else if name == HEALTH_NAME.as_bytes() {
            Some(Special::Health)
        } else if name == TEST_NAME.as_bytes() {
            Some(Special::Test)
        } else if self.settings.keep_browsers == Switch::On && name == BROWSER_CANARY && address {
            Some(Special::BrowserCanary)
        } else if self.settings.private_relay_off == Switch::On && PRIVATE_RELAY.contains(&name) {
            Some(Special::PrivateRelay)
        } else {
            None
        }
    }

    fn special_reply(&self, special: Special, kind: RecordType) -> Reply {
        let empty = Reply {
            rcode: Rcode::NOERROR,
            answer: Answer::Empty,
            authority: Authority::Soa,
            ttl: self.settings.ttl,
            extended_error: None,
        };
        match special {
            Special::Discovery | Special::Health => empty,
            Special::BrowserCanary | Special::PrivateRelay => Reply {
                rcode: Rcode::NXDOMAIN,
                ..empty
            },
            Special::Any => Reply {
                answer: Answer::Hinfo,
                authority: Authority::Empty,
                ..empty
            },
            Special::Test => self.blocked_reply(kind),
        }
    }

    /// The answer a blocked name gets. Never REFUSED or SERVFAIL: a
    /// device answers those by trying another resolver.
    fn blocked_reply(&self, kind: RecordType) -> Reply {
        let empty = Reply {
            rcode: Rcode::NOERROR,
            answer: Answer::Empty,
            authority: Authority::Soa,
            ttl: self.settings.ttl,
            extended_error: Some(ExtendedError::BLOCKED),
        };
        let address = |answer| Reply {
            answer,
            authority: Authority::Empty,
            ..empty
        };
        match self.settings.blocked_with {
            BlockedWith::NxDomain => Reply {
                rcode: Rcode::NXDOMAIN,
                ..empty
            },
            BlockedWith::NullAddress if kind == RecordType::A => address(Answer::A([0; 4])),
            BlockedWith::NullAddress if kind == RecordType::AAAA => address(Answer::Aaaa([0; 16])),
            BlockedWith::NullAddress => empty,
        }
    }

    /// True if no list may block `domain`: it is, or is under, a
    /// protected name.
    fn protected(&self, domain: Domain<'_>) -> bool {
        let name = domain.as_bytes();
        let tld = name.rsplit(|&b| b == b'.').next().unwrap_or_default();
        PROTECTED
            .iter()
            .any(|protected| protected.as_bytes() == tld)
            || self.settings.protected.iter().any(|protected| {
                name.strip_suffix(protected.as_bytes())
                    .is_some_and(|prefix| prefix.is_empty() || prefix.ends_with(b"."))
            })
    }

    /// Steps 3 to 6 for one name.
    fn find(&self, domain: Domain<'_>, kind: RecordType, profile: &Profile) -> Found {
        let own = |labels| Match {
            cause: Cause::OwnRule,
            labels,
            through: Through::Name,
        };
        let mut own_block = None;
        for record in self.own.matches(domain) {
            if !record.types.contains(kind.0) {
                continue;
            }
            match record.kind {
                Kind::Allow => return Found::Allowed(own(labels(record.domain))),
                Kind::Block if own_block.is_none() => own_block = Some(labels(record.domain)),
                // a table of the user's rules holds only those two kinds
                Kind::Block
                | Kind::Exception
                | Kind::Important
                | Kind::ImportantException
                | Kind::Exclusion => {}
            }
        }
        if profile.blocking == Switch::Off {
            return Found::Unlisted;
        }
        if let Some(labels) = own_block {
            return Found::Blocked(own(labels));
        }
        let Some(index) = self.index.as_ref().filter(|_| !self.protected(domain)) else {
            return Found::Unlisted;
        };
        // An exception may be more specific than the first block.
        // Save the cursor after that hit: only an exclusion removing
        // all its lists can require a later ordinary hit.
        let mut hits = index.hits(domain);
        let first = hits.next();
        let excluded = if hits.clone().may_have_exact() {
            let (decision, local) = exact_decision(index.exact(), domain, kind, profile.skip);
            if let Some(found) = decision {
                return found;
            }
            local
        } else {
            Excluded {
                skip: profile.skip,
                exclusions: None,
            }
        };
        for hit in first.into_iter().chain(hits) {
            let lists = hit.lists.minus(excluded.at(hit.suffix, hit.subtree));
            if !lists.is_empty() {
                return Found::Blocked(Match {
                    cause: Cause::Lists(lists),
                    labels: labels(hit.suffix),
                    through: Through::Name,
                });
            }
        }
        Found::Unlisted
    }
}

// used by the unit tests
#[cfg(test)]
use mfdns_build as _;
#[cfg(test)]
use mfdns_rules as _;
#[cfg(test)]
use proptest as _;
