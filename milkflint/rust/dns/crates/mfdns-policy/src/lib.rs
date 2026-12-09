//! What MilkFlint's DNS filter does with a lookup.
//!
//! A [`Policy`] is the settings, the user's own rules and the index of the
//! lists. Given a query it says what to do ([`Policy::decide`]): answer it
//! here, with which answer, or pass it to the resolver; and given the
//! resolver's answer it says whether a CNAME target in it is blocked
//! ([`Policy::screen`]). With each goes the [`Verdict`]: why.
//!
//! The order of precedence:
//!
//! 1. Protocol rules and special names.
//! 2. Paused: pass everything on.
//! 3. The user's allow rules. Nothing overrides them.
//! 4. The user's block rules.
//! 5. A list added as an allowlist allows across all lists.
//! 6. Each list that blocks the name blocks it, unless that same list has
//!    an exception for it; a list's `$important` block stands over its own
//!    exceptions, and its `$important` exception over those.
//! 7. Otherwise pass it on, and run 3 to 6 on each CNAME target of the
//!    answer.
//!
//! Two things here differ from other filters on purpose: the user's allow
//! rule always wins, and a blocklist's exceptions apply to that blocklist
//! alone, so that no list can unblock what another blocks.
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

#[cfg(test)]
mod tests;

use mfdns_index::{Domain, Exact, Index, Kind, ListSet, MAX_DOMAIN};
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
}

/// Whether the resolver's answer is to be looked into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    /// Its CNAME targets go through [`Policy::screen`].
    Aliases,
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

/// What the lists' exact strings say about one name, kind by kind.
#[derive(Clone, Copy, Default)]
struct Said {
    /// The allowlists that have it, and the labels of the first rule
    /// found among them.
    allow: ListSet,
    allow_labels: u8,
    /// The blocklists with an exception for it.
    exception: ListSet,
    /// Those with an `$important` block on it.
    important: ListSet,
    /// Those with an `$important` exception for it.
    important_exception: ListSet,
}

impl Said {
    fn of(table: Exact<'_>, domain: Domain<'_>) -> Self {
        let mut said = Self::default();
        for record in table.matches(domain) {
            match record.kind {
                Kind::Allow => {
                    if said.allow.is_empty() {
                        said.allow_labels = labels(record.domain);
                    }
                    said.allow = said.allow.union(record.lists);
                }
                Kind::Exception => said.exception = said.exception.union(record.lists),
                Kind::Important => said.important = said.important.union(record.lists),
                Kind::ImportantException => {
                    said.important_exception = said.important_exception.union(record.lists);
                }
                // an index's blocks are its hashed entries
                Kind::Block => {}
            }
        }
        said
    }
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

/// The text a name is looked up as: lower case, labels joined by dots.
/// `None` for the root and for a name with no such text.
///
/// It is what the rules are matched on, so it is the form to count and to
/// show a name in: two spellings of one name are one name.
pub fn key_text<'b>(name: &Name, buffer: &'b mut [u8; KEY_TEXT_MAX]) -> Option<&'b [u8]> {
    Domain::from_labels(name.labels(), buffer)
        .ok()
        .map(Domain::as_bytes)
}

const fn forward(verdict: Verdict, screen: Screen) -> Decision {
    Decision {
        verdict,
        action: Action::Forward(screen),
    }
}

impl Policy<'_> {
    /// What to do with `query`.
    pub fn decide(&self, query: &Query<'_>) -> Decision {
        // the rules are about the Internet's names; the other classes
        // carry a few diagnostic queries, which the resolver answers
        if query.class() != Class::IN {
            return forward(Verdict::Unlisted, Screen::Nothing);
        }
        self.examine(query.name(), query.kind())
    }

    /// What to do with a query of type `kind` for `name`, in the Internet
    /// class: [`Policy::decide`] without the packet, which is also what
    /// "Check a name" asks.
    pub fn examine(&self, name: &Name, kind: RecordType) -> Decision {
        let mut buffer = [0_u8; MAX_DOMAIN];
        // the root, and a name with no text form, are in no list
        let domain = Domain::from_labels(name.labels(), &mut buffer).ok();
        if let Some(special) = self.special(domain, kind) {
            let reply = self.special_reply(special, kind);
            return Decision {
                verdict: Verdict::Special(special),
                action: Action::Answer(reply),
            };
        }
        if self.settings.filtering == Filtering::Paused {
            return forward(Verdict::Paused, Screen::Nothing);
        }
        match domain.map_or(Found::Unlisted, |domain| self.find(domain)) {
            Found::Blocked(found) => self.blocked(found, kind),
            Found::Allowed(found) => forward(Verdict::Allowed(found), Screen::Nothing),
            Found::Unlisted => forward(Verdict::Unlisted, Screen::Aliases),
        }
    }

    /// Looks into the resolver's answer to a query that was passed on to
    /// have it screened: `None` to send it to the device as it is, or
    /// what to do instead because one of its CNAME targets is blocked.
    pub fn screen(&self, response: &Response<'_>) -> Option<Decision> {
        if self.settings.filtering == Filtering::Paused || response.class() != Class::IN {
            return None;
        }
        response.aliases().find_map(|target| {
            let mut buffer = [0_u8; MAX_DOMAIN];
            let domain = Domain::from_labels(target.labels(), &mut buffer).ok()?;
            match self.find(domain) {
                Found::Blocked(found) => {
                    let through_alias = Match {
                        through: Through::Alias,
                        ..found
                    };
                    Some(self.blocked(through_alias, response.kind()))
                }
                Found::Allowed(_) | Found::Unlisted => None,
            }
        })
    }

    /// What to do with the resolver's answer when nothing was kept of the
    /// query it answers, as over TCP: what [`Policy::decide`] says of its
    /// question now and, where that says to look into the answer, what
    /// [`Policy::screen`] finds there.
    pub fn review(&self, response: &Response<'_>) -> Decision {
        if response.class() != Class::IN {
            return forward(Verdict::Unlisted, Screen::Nothing);
        }
        let decision = self.examine(response.name(), response.kind());
        match decision.action {
            Action::Forward(Screen::Aliases) => self.screen(response).unwrap_or(decision),
            Action::Forward(Screen::Nothing) | Action::Answer(_) => decision,
        }
    }

    /// A name the rules block: answered so, or only noted.
    fn blocked(&self, found: Match, kind: RecordType) -> Decision {
        match self.settings.mode {
            Mode::Block => Decision {
                verdict: Verdict::Blocked(found),
                action: Action::Answer(self.blocked_reply(kind)),
            },
            Mode::Observe => forward(Verdict::Observed(found), Screen::Nothing),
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
        if domain
            .suffixes()
            .any(|suffix| suffix.as_bytes() == DISCOVERY)
        {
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
        domain.suffixes().any(|suffix| {
            PROTECTED
                .iter()
                .any(|name| name.as_bytes() == suffix.as_bytes())
                || self.settings.protected.contains(&suffix)
        })
    }

    /// Steps 3 to 6 for one name.
    ///
    /// The lists are read lazily: the hashed blocks first, and what the
    /// lists' exact strings say (allowlists, exceptions) once a block is
    /// found. A name that no list blocks is still looked for in the
    /// allowlists: step 5 decides for it too, so its CNAME targets are not
    /// screened (step 7 is for the names steps 3 to 6 leave undecided).
    fn find(&self, domain: Domain<'_>) -> Found {
        let own = |labels| Match {
            cause: Cause::OwnRule,
            labels,
            through: Through::Name,
        };
        let mut own_block = None;
        for record in self.own.matches(domain) {
            match record.kind {
                Kind::Allow => return Found::Allowed(own(labels(record.domain))),
                Kind::Block if own_block.is_none() => own_block = Some(labels(record.domain)),
                // a table of the user's rules holds only those two kinds
                Kind::Block | Kind::Exception | Kind::Important | Kind::ImportantException => {}
            }
        }
        if let Some(labels) = own_block {
            return Found::Blocked(own(labels));
        }
        let Some(index) = self.index.filter(|_| !self.protected(domain)) else {
            return Found::Unlisted;
        };
        let by_lists = |lists, labels| Match {
            cause: Cause::Lists(lists),
            labels,
            through: Through::Name,
        };
        let mut said = None;
        for hit in index.hits(domain) {
            let said = *said.get_or_insert_with(|| Said::of(index.exact(), domain));
            if !said.allow.is_empty() {
                return Found::Allowed(by_lists(said.allow, said.allow_labels));
            }
            // a list's block stands unless it has an exception that its own
            // `$important` does not override, or an `$important` exception
            let standing = hit
                .lists
                .minus(said.exception.minus(said.important))
                .minus(said.important_exception);
            if !standing.is_empty() {
                return Found::Blocked(by_lists(standing, labels(hit.suffix)));
            }
        }
        let said = said.unwrap_or_else(|| Said::of(index.exact(), domain));
        if said.allow.is_empty() {
            Found::Unlisted
        } else {
            Found::Allowed(by_lists(said.allow, said.allow_labels))
        }
    }
}

// used by the unit tests
#[cfg(test)]
use mfdns_build as _;
#[cfg(test)]
use mfdns_rules as _;
#[cfg(test)]
use proptest as _;
