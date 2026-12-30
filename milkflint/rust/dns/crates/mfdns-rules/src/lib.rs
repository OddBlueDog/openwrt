//! One line of a blocklist in, the rules it holds out: every syntax the
//! common lists use.
//!
//! Real lists mix syntaxes, so the syntax is found line by line. A line
//! that is understood becomes one or more [`Rule`]s; one that is not is
//! [`Item::Skipped`] with the reason, so that nothing is dropped silently
//! and a list's report can say what was left out. A bad line never fails
//! a list.
//!
//! What is refused on purpose: anything that would answer a name with an
//! address of the list's choosing (`$dnsrewrite`, a hosts line with any
//! address but the null and loopback ones, zone data), regular
//! expressions, cosmetic rules, rules with a path, and bare addresses.
//!
//! One `$dnsrewrite` is read, as what it means where it is written:
//! `||ads.example^$dnsrewrite=ad-block.dns.adguard.com`, the rewrite the
//! rule's only option, on a block rule, is a plain block of the name.
//! AdGuard's own DNS lists write their blocks so; AdGuard Home answers
//! such a name with AdGuard's blocking page, the filter blocks it as it
//! blocks any other. Every other answer stays refused, as does this one
//! beside another option or on an exception.
//!
//! The crate uses no allocator and no `unsafe`, and does
//! no input or output.

#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

mod name;
#[cfg(test)]
mod tests;

pub use mfdns_types::Types;
use name::{Checked, NameError};
pub use name::{MAX_NAME, Name};

/// The longest line that is read; a longer one is skipped whole.
pub const MAX_LINE: usize = 4096;

/// How much of the tree under its name a rule covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The name and everything under it.
    Subtree,
    /// The name itself and nothing under it.
    Host,
    /// Strict descendants only, at any depth (`*.example.org`).
    Descendants,
}

/// What a rule does with the names it covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Blocks them.
    Block,
    /// An explicit `@@` exception across blocklists.
    Allow,
    /// Excluded by this list alone (an RPZ passthrough, `denyallow`, or
    /// dnsmasq's `server=/…/#`).
    Exclude,
}

/// Whether a rule carries `$important`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weight {
    /// An ordinary rule.
    Normal,
    /// `$important`: a block that stands over ordinary exceptions, or an
    /// exception that stands over `$important` blocks.
    Important,
}

/// One rule out of a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rule<N = Name> {
    /// The name it is on.
    pub name: N,
    /// How far under the name it reaches.
    pub scope: Scope,
    /// Block, allow or exclude.
    pub action: Action,
    /// Ordinary or `$important`.
    pub weight: Weight,
    /// The record types this rule applies to.
    pub types: Types,
}

/// Why a line, or one name on it, is not a rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    /// Longer than [`MAX_LINE`].
    TooLong,
    /// An octet outside ASCII. Internationalised names reach lists in
    /// their `xn--` form.
    NonAscii,
    /// It would answer with an address or a name of the list's choosing:
    /// `$dnsrewrite` (but to AdGuard's blocking page alone, a block), a
    /// hosts line with any other address than the null and loopback ones,
    /// zone data.
    Rewrite,
    /// A regular expression.
    Regex,
    /// A cosmetic rule: it hides part of a page, which DNS cannot do.
    Cosmetic,
    /// A rule with a path or a whole URL: DNS sees only the name.
    Path,
    /// An address where a name should be.
    Address,
    /// A wildcard inside the name.
    InnerWildcard,
    /// A rule on a whole top-level name, in a list that is not marked as a
    /// list of them.
    TopLevel,
    /// Not a host name: a label that is empty, over 63 octets or holds
    /// something else than letters, digits, `-` and `_`, or over 253
    /// octets in all.
    InvalidName,
    /// An unsupported or invalid option.
    Option,
    /// None of the syntaxes.
    Syntax,
}

impl Skip {
    /// Every reason, in the order of [`Skip::index`].
    pub const ALL: [Self; 12] = [
        Self::TooLong,
        Self::NonAscii,
        Self::Rewrite,
        Self::Regex,
        Self::Cosmetic,
        Self::Path,
        Self::Address,
        Self::InnerWildcard,
        Self::TopLevel,
        Self::InvalidName,
        Self::Option,
        Self::Syntax,
    ];

    /// The reason's place in [`Skip::ALL`]: for a counter a reason.
    pub const fn index(self) -> usize {
        match self {
            Self::TooLong => 0,
            Self::NonAscii => 1,
            Self::Rewrite => 2,
            Self::Regex => 3,
            Self::Cosmetic => 4,
            Self::Path => 5,
            Self::Address => 6,
            Self::InnerWildcard => 7,
            Self::TopLevel => 8,
            Self::InvalidName => 9,
            Self::Option => 10,
            Self::Syntax => 11,
        }
    }

    /// A short name for the reason, for a report or a log line.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TooLong => "too-long",
            Self::NonAscii => "non-ascii",
            Self::Rewrite => "rewrite",
            Self::Regex => "regex",
            Self::Cosmetic => "cosmetic",
            Self::Path => "path",
            Self::Address => "address",
            Self::InnerWildcard => "inner-wildcard",
            Self::TopLevel => "top-level",
            Self::InvalidName => "invalid-name",
            Self::Option => "option",
            Self::Syntax => "syntax",
        }
    }
}

/// What one name on a line came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item<N = Name> {
    /// A rule.
    Rule(Rule<N>),
    /// `$badfilter`: the rule that this line switches off in its own list.
    Disable(Rule<N>),
    /// Not a rule, and why.
    Skipped(Skip),
}

/// What a bare name means in a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopLevel {
    /// Rules on whole top-level names are refused.
    Refuse,
    /// The list is one of top-level names: such rules are taken, and
    /// `$denyallow=` is read as the list's own exceptions.
    Allow,
}

/// How one list is to be read, where its lines alone do not say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dialect {
    /// What a bare name on a line covers: that host only, unless the list
    /// declares that its names cover what is under them too.
    pub plain: Scope,
    /// Whether the list may hold rules on whole top-level names.
    pub top_level: TopLevel,
}

/// A byte order mark, which some lists start with.
const BOM: &[u8] = b"\xEF\xBB\xBF";

/// The names every hosts file starts with, whatever address they are
/// given: not rules, and not worth a line in a list's report.
const HOSTS_BOILERPLATE: [&[u8]; 12] = [
    b"localhost",
    b"localhost.localdomain",
    b"local",
    b"broadcasthost",
    b"ip6-localhost",
    b"ip6-loopback",
    b"ip6-localnet",
    b"ip6-mcastprefix",
    b"ip6-allnodes",
    b"ip6-allrouters",
    b"ip6-allhosts",
    b"0.0.0.0",
];

/// The addresses a hosts line blocks with.
const BLOCKING_ADDRESSES: [&[u8]; 4] = [b"0.0.0.0", b"127.0.0.1", b"::", b"::1"];

/// Unbound zone types that answer for the whole zone without asking on.
const UNBOUND_BLOCKING: [&[u8]; 8] = [
    b"always_null",
    b"always_nxdomain",
    b"always_refuse",
    b"always_deny",
    b"refuse",
    b"deny",
    b"static",
    b"redirect",
];

/// Record types that can stand in a response policy zone's line.
const RECORD_TYPES: [&[u8]; 10] = [
    b"cname", b"a", b"aaaa", b"txt", b"soa", b"ns", b"mx", b"dname", b"ptr", b"srv",
];

/// A splitter of a line into the pieces between one kind of separator.
type Pieces<'a> = core::slice::Split<'a, u8, fn(&u8) -> bool>;

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "the signature `slice::split` asks of a predicate"
)]
const fn is_space(octet: &u8) -> bool {
    octet.is_ascii_whitespace()
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "the signature `slice::split` asks of a predicate"
)]
const fn is_slash(octet: &u8) -> bool {
    *octet == b'/'
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "the signature `slice::split` asks of a predicate"
)]
const fn is_pipe(octet: &u8) -> bool {
    *octet == b'|'
}

/// How the names of a line that holds several are each read.
#[derive(Clone, Copy, Debug)]
enum Form {
    /// A hosts line's names: that host only, if the address is a blocking
    /// one. The names end at a `#`.
    Hosts {
        /// True if the line's address is one that blocks.
        blocks: bool,
    },
    /// Names that all become the same rule.
    Same(Scope, Action),
}

/// The rules of one line, in the order they stand on it.
///
/// Nothing for a blank line or a comment; otherwise one [`Item`] for the
/// line, or one for each name on it.
#[derive(Clone, Debug)]
struct Parsed<'a> {
    /// What the line came to, when that is one thing, or its first rule.
    first: Option<Item<Checked<'a>>>,
    /// The names still to be read, and how.
    names: Option<(Pieces<'a>, Form)>,
    top_level: TopLevel,
}

impl<'a> Iterator for Parsed<'a> {
    type Item = Item<Checked<'a>>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(first) = self.first.take() {
            return Some(first);
        }
        let (pieces, form) = self.names.as_mut()?;
        loop {
            let text = pieces.next()?;
            if text.is_empty() {
                continue;
            }
            let (scope, action) = match *form {
                Form::Same(scope, action) => (scope, action),
                Form::Hosts { blocks } => {
                    if text.starts_with(b"#") {
                        self.names = None;
                        return None;
                    }
                    if HOSTS_BOILERPLATE
                        .iter()
                        .any(|known| text.eq_ignore_ascii_case(known))
                    {
                        continue;
                    }
                    if !blocks {
                        return Some(Item::Skipped(Skip::Rewrite));
                    }
                    (Scope::Host, Action::Block)
                }
            };
            return Some(
                match rule(text, scope, action, Weight::Normal, self.top_level) {
                    Ok(rule) => Item::Rule(rule),
                    Err(skip) => Item::Skipped(skip),
                },
            );
        }
    }
}

impl<'a> Parsed<'a> {
    const fn none(dialect: Dialect) -> Self {
        Self {
            first: None,
            names: None,
            top_level: dialect.top_level,
        }
    }

    const fn skipped(skip: Skip, dialect: Dialect) -> Self {
        Self {
            first: Some(Item::Skipped(skip)),
            names: None,
            top_level: dialect.top_level,
        }
    }

    /// A line that is one rule, or is skipped for the reason given.
    fn one(read: Result<Rule<Checked<'a>>, Skip>, dialect: Dialect) -> Self {
        let first = match read {
            Ok(rule) => Item::Rule(rule),
            Err(skip) => Item::Skipped(skip),
        };
        Self {
            first: Some(first),
            names: None,
            top_level: dialect.top_level,
        }
    }

    fn names(pieces: Pieces<'a>, form: Form, dialect: Dialect) -> Self {
        Self {
            first: None,
            names: Some((pieces, form)),
            top_level: dialect.top_level,
        }
    }
}

impl<N> Item<N> {
    /// Change only the name representation, retaining the verdict and modifiers.
    pub fn map_name<M>(self, map: impl FnOnce(N) -> M) -> Item<M> {
        let convert = |rule: Rule<N>| Rule {
            name: map(rule.name),
            scope: rule.scope,
            action: rule.action,
            weight: rule.weight,
            types: rule.types,
        };
        match self {
            Self::Rule(rule) => Item::Rule(convert(rule)),
            Self::Disable(rule) => Item::Disable(convert(rule)),
            Self::Skipped(skip) => Item::Skipped(skip),
        }
    }
}

/// Owned results of a single list line.
#[derive(Clone, Debug)]
pub struct Items<'a>(Parsed<'a>);

impl Iterator for Items<'_> {
    type Item = Item;

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|item| item.map_name(Checked::owned))
    }
}

/// Visit the same items as [`parse_line`], borrowing lowercase names from
/// the line. Other names use only the required prefix of `scratch`.
pub fn parse_line_into(
    line: &[u8],
    dialect: Dialect,
    scratch: &mut [u8; MAX_NAME],
    mut emit: impl FnMut(Item<&[u8]>),
) {
    for item in parse(line, dialect) {
        emit(item.map_name(|name| name.lowered(scratch)));
    }
}

/// Reads one line of a list.
///
/// `line` is the line without its line feed; a carriage return, spaces
/// around it and a byte order mark in front of it are ignored.
pub fn parse_line(line: &[u8], dialect: Dialect) -> Items<'_> {
    Items(parse(line, dialect))
}

fn parse(line: &[u8], dialect: Dialect) -> Parsed<'_> {
    if line.len() > MAX_LINE {
        return Parsed::skipped(Skip::TooLong, dialect);
    }
    let line = line.strip_prefix(BOM).unwrap_or(line).trim_ascii();
    // A valid anchored host cannot contain syntax, comments, whitespace
    // or non-ASCII. On rejection let the general grammar decide the reason.
    if let Some(host) = line
        .strip_prefix(b"||")
        .and_then(|body| body.strip_suffix(b"^"))
        && let Ok(name) = Checked::parse(host)
    {
        if name.top_level && dialect.top_level == TopLevel::Refuse {
            return Parsed::skipped(Skip::TopLevel, dialect);
        }
        return Parsed::one(
            Ok(Rule {
                name,
                scope: Scope::Subtree,
                action: Action::Block,
                weight: Weight::Normal,
                types: Types::ALL,
            }),
            dialect,
        );
    }
    if line.is_empty() || is_comment(line) {
        return Parsed::none(dialect);
    }
    if !line.is_ascii() {
        return Parsed::skipped(Skip::NonAscii, dialect);
    }
    // unbound's and dnsmasq's keywords start with one of three letters:
    // the lines of the other syntaxes are not compared with each
    if line
        .first()
        .is_some_and(|first| matches!(first.to_ascii_lowercase(), b'l' | b'a' | b's'))
    {
        if let Some(rest) = strip_keyword(line, b"local-zone:") {
            return Parsed::one(unbound_zone(rest, dialect), dialect);
        }
        if let Some(rest) = strip_keyword(line, b"local-data:") {
            return Parsed::one(unbound_data(rest, dialect), dialect);
        }
        // what `#` stands for: the null address, or the usual servers
        for (keyword, hash) in [
            (b"address=/".as_slice(), Action::Block),
            (b"local=/", Action::Exclude),
            (b"server=/", Action::Exclude),
        ] {
            if let Some(rest) = strip_keyword(line, keyword) {
                return dnsmasq(rest, hash, dialect);
            }
        }
    }

    let mut tokens: Pieces<'_> = line.split(is_space);
    let first = tokens.next().unwrap_or_default();
    let rest = line
        .get(first.len()..)
        .unwrap_or_default()
        .trim_ascii_start();
    if rest.is_empty() || rest.starts_with(b"#") {
        return single(first, dialect);
    }
    if is_address(first) {
        let blocks = BLOCKING_ADDRESSES.contains(&first);
        return Parsed::names(tokens, Form::Hosts { blocks }, dialect);
    }
    zone_line(first, rest, dialect)
}

/// True for a line that says nothing: a comment in any of the syntaxes,
/// or a section header.
fn is_comment(line: &[u8]) -> bool {
    line.starts_with(b"!")
        || line.starts_with(b"#")
        || line.starts_with(b";")
        || (line.starts_with(b"[") && line.ends_with(b"]"))
        || line.eq_ignore_ascii_case(b"server:")
}

/// What follows `keyword` at the start of `line`, whatever its case.
fn strip_keyword<'a>(line: &'a [u8], keyword: &[u8]) -> Option<&'a [u8]> {
    let (start, rest) = line.split_at_checked(keyword.len())?;
    start.eq_ignore_ascii_case(keyword).then_some(rest)
}

/// True for an IPv4 or IPv6 address as hosts files write them.
fn is_address(text: &[u8]) -> bool {
    // an IPv6 address may name its interface after a `%`
    let address = text
        .split(|octet| *octet == b'%')
        .next()
        .unwrap_or_default();
    let version_six = address.contains(&b':')
        && address
            .iter()
            .all(|octet| octet.is_ascii_hexdigit() || b":.".contains(octet));
    version_six || Checked::parse(text) == Err(NameError::Address)
}

/// A name and what it should become, as a rule or the reason it is none.
fn rule(
    text: &[u8],
    scope: Scope,
    action: Action,
    weight: Weight,
    top_level: TopLevel,
) -> Result<Rule<Checked<'_>>, Skip> {
    let name = Checked::parse(text).map_err(|error| match error {
        NameError::Address => Skip::Address,
        NameError::Invalid if is_address(text) => Skip::Address,
        NameError::Invalid => Skip::InvalidName,
    })?;
    if name.top_level && top_level == TopLevel::Refuse {
        return Err(Skip::TopLevel);
    }
    Ok(Rule {
        name,
        scope,
        action,
        weight,
        types: Types::ALL,
    })
}

/// `text` without one pair of double quotes around it, and without the
/// dot that ends a fully qualified name.
fn unquoted(text: &[u8]) -> &[u8] {
    let bare = text.trim_ascii();
    let inner = bare
        .strip_prefix(b"\"")
        .and_then(|inner| inner.strip_suffix(b"\""))
        .unwrap_or(bare)
        .trim_ascii();
    inner.strip_suffix(b".").unwrap_or(inner)
}

/// The record type of a zone-file line, after the time to live and the
/// class that may stand before it. Empty if the line ends first.
fn record_type<'a>(next: &mut impl FnMut() -> Option<&'a [u8]>) -> &'a [u8] {
    let mut kind = next().unwrap_or_default();
    if !kind.is_empty() && kind.iter().all(u8::is_ascii_digit) {
        kind = next().unwrap_or_default();
    }
    if kind.eq_ignore_ascii_case(b"in") {
        kind = next().unwrap_or_default();
    }
    kind
}

/// Unbound: `local-zone: "example.com." always_null`.
fn unbound_zone(rest: &[u8], dialect: Dialect) -> Result<Rule<Checked<'_>>, Skip> {
    let line = rest.trim_ascii();
    let space = line
        .iter()
        .rposition(u8::is_ascii_whitespace)
        .ok_or(Skip::Syntax)?;
    let (zone, kind) = line.split_at_checked(space).ok_or(Skip::Syntax)?;
    if !UNBOUND_BLOCKING
        .iter()
        .any(|blocking| kind.trim_ascii().eq_ignore_ascii_case(blocking))
    {
        return Err(Skip::Syntax);
    }
    rule(
        unquoted(zone),
        Scope::Subtree,
        Action::Block,
        Weight::Normal,
        dialect.top_level,
    )
}

/// Unbound: `local-data: "example.com. A 0.0.0.0"`.
fn unbound_data(rest: &[u8], dialect: Dialect) -> Result<Rule<Checked<'_>>, Skip> {
    let line = rest.trim_ascii();
    let data = line
        .strip_prefix(b"\"")
        .and_then(|inner| inner.strip_suffix(b"\""))
        .unwrap_or(line);
    let mut tokens: Pieces<'_> = data.split(is_space);
    let mut next = || tokens.by_ref().find(|token| !token.is_empty());
    let owner = next().ok_or(Skip::Syntax)?;
    let kind = record_type(&mut next);
    let address = next().unwrap_or_default();
    let is_address_record = kind.eq_ignore_ascii_case(b"a") || kind.eq_ignore_ascii_case(b"aaaa");
    if !is_address_record || !BLOCKING_ADDRESSES.contains(&address) || next().is_some() {
        return Err(Skip::Rewrite);
    }
    let name = owner.strip_suffix(b".").unwrap_or(owner);
    rule(
        name,
        Scope::Host,
        Action::Block,
        Weight::Normal,
        dialect.top_level,
    )
}

/// dnsmasq: what follows `address=/`, `local=/` or `server=/`: one or
/// more names, each ended by a slash, then the answer, which is `hash` if
/// it is a `#`.
fn dnsmasq(rest: &[u8], hash: Action, dialect: Dialect) -> Parsed<'_> {
    let Some(slash) = rest.iter().rposition(|octet| *octet == b'/') else {
        return Parsed::skipped(Skip::Syntax, dialect);
    };
    let (names, after) = rest.split_at_checked(slash).unwrap_or_default();
    let answer = after.strip_prefix(b"/").unwrap_or(after).trim_ascii();
    let action = if answer == b"#" {
        hash
    } else if answer.is_empty() || BLOCKING_ADDRESSES.contains(&answer) {
        Action::Block
    } else {
        return Parsed::skipped(Skip::Rewrite, dialect);
    };
    if names.is_empty() {
        return Parsed::skipped(Skip::Syntax, dialect);
    }
    Parsed::names(
        names.split(is_slash),
        Form::Same(Scope::Subtree, action),
        dialect,
    )
}

/// A response policy zone's line: `owner [ttl] [class] type data`.
fn zone_line<'a>(owner: &'a [u8], rest: &'a [u8], dialect: Dialect) -> Parsed<'a> {
    // `$TTL`, `$ORIGIN`: directives say nothing about a name
    if owner.starts_with(b"$") {
        return Parsed::none(dialect);
    }
    let mut tokens: Pieces<'_> = rest.split(is_space);
    let mut next = || tokens.by_ref().find(|token| !token.is_empty());
    let kind = record_type(&mut next);
    if !RECORD_TYPES
        .iter()
        .any(|known| kind.eq_ignore_ascii_case(known))
    {
        return Parsed::skipped(Skip::Syntax, dialect);
    }
    // nor do the zone's own records
    if owner == b"@" || kind.eq_ignore_ascii_case(b"soa") || kind.eq_ignore_ascii_case(b"ns") {
        return Parsed::none(dialect);
    }
    if !kind.eq_ignore_ascii_case(b"cname") {
        return Parsed::skipped(Skip::Rewrite, dialect);
    }
    let action = match next().unwrap_or_default() {
        // NXDOMAIN, NODATA and a dropped query all block
        b"." | b"*." => Action::Block,
        target if target.eq_ignore_ascii_case(b"rpz-drop.") => Action::Block,
        target if target.eq_ignore_ascii_case(b"rpz-passthru.") => Action::Exclude,
        _ => return Parsed::skipped(Skip::Rewrite, dialect),
    };
    let name = owner.strip_suffix(b".").unwrap_or(owner);
    // triggers on addresses and name servers, not on the name asked
    let last_label = name
        .rsplit(|octet| *octet == b'.')
        .next()
        .unwrap_or_default();
    if strip_keyword(last_label, b"rpz-").is_some() {
        return Parsed::skipped(Skip::Syntax, dialect);
    }
    let (under, scope) = name
        .strip_prefix(b"*.")
        .map_or((name, Scope::Host), |under| (under, Scope::Descendants));
    Parsed::one(
        rule(under, scope, action, Weight::Normal, dialect.top_level),
        dialect,
    )
}

/// What an adblock rule's options come to.
struct Options<'a> {
    types: Types,
    weight: Weight,
    /// `$badfilter`: the line switches a rule off.
    disables: bool,
    /// The names of `$denyallow=`, between pipes.
    denyallow: Option<&'a [u8]>,
}

/// The name AdGuard's DNS answers a blocked name with: its blocking page.
/// Its DNS lists write a block as a rewrite to it.
const ADGUARD_BLOCKING_PAGE: &[u8] = b"ad-block.dns.adguard.com";

/// Reads the options after a rule's `$`, on a rule that does `action`;
/// `text` is empty for a rule with none.
fn options(text: &[u8], action: Action, dialect: Dialect) -> Result<Options<'_>, Skip> {
    let mut read = Options {
        types: Types::ALL,
        weight: Weight::Normal,
        disables: false,
        denyallow: None,
    };
    if text.is_empty() {
        return Ok(read);
    }
    for option in text.split(|octet| *octet == b',').map(<[u8]>::trim_ascii) {
        if option.is_empty() || option.eq_ignore_ascii_case(b"all") {
            // `$all` is every kind of request: for DNS, nothing to add
        } else if option.eq_ignore_ascii_case(b"important") {
            read.weight = Weight::Important;
        } else if option.eq_ignore_ascii_case(b"badfilter") {
            read.disables = true;
        } else if let Some(value) = strip_keyword(option, b"dnstype=") {
            if read.types != Types::ALL || read.denyallow.is_some() {
                return Err(Skip::Option);
            }
            read.types = Types::parse(value).ok_or(Skip::Option)?;
        } else if let Some(names) = strip_keyword(option, b"denyallow=") {
            if dialect.top_level == TopLevel::Refuse
                || action != Action::Block
                || read.types != Types::ALL
                || read.denyallow.is_some()
                || names.is_empty()
            {
                return Err(Skip::Option);
            }
            read.denyallow = Some(names);
        } else if let Some(value) = strip_keyword(option, b"dnsrewrite") {
            // one answer is taken, as the block it means: AdGuard's
            // blocking page, the rule's only option, on a block rule. Any
            // other answer would be the list's choice
            let to_blocking_page = value
                .strip_prefix(b"=")
                .is_some_and(|target| target.eq_ignore_ascii_case(ADGUARD_BLOCKING_PAGE));
            if !(to_blocking_page && action == Action::Block && option == text.trim_ascii()) {
                return Err(Skip::Rewrite);
            }
        } else {
            return Err(Skip::Option);
        }
    }
    Ok(read)
}

/// True if `needle` stands anywhere in `text`. Only where its first octet
/// is found is the rest compared: most lines hold none of it, and a line
/// is read for every name of every list at each update.
fn contains(text: &[u8], needle: &[u8]) -> bool {
    let Some((first, rest)) = needle.split_first() else {
        return true;
    };
    text.iter().enumerate().any(|(at, octet)| {
        octet == first
            && text
                .get(at.saturating_add(1)..)
                .is_some_and(|after| after.starts_with(rest))
    })
}

/// The markers of a cosmetic rule: each starts with `#`.
const COSMETIC: [&[u8]; 4] = [b"##", b"#@#", b"#?#", b"#$#"];

fn end_anchor(pattern: &[u8]) -> Option<&[u8]> {
    pattern
        .strip_suffix(b"^|")
        .or_else(|| pattern.strip_suffix(b"^"))
        .or_else(|| pattern.strip_suffix(b"|"))
}

/// A single leading bar anchors the start of the host. It needs a closing
/// anchor too, since a prefix alone could match unrelated names. A double
/// bar anchors at a label boundary and also covers subdomains.
fn pattern_scope(pattern: &[u8], plain: Scope) -> (&[u8], Scope) {
    let (name, scope) = if let Some(rest) = pattern.strip_prefix(b"||") {
        (end_anchor(rest).unwrap_or(rest), Scope::Subtree)
    } else if let Some(exact) = pattern.strip_prefix(b"|").and_then(end_anchor) {
        (exact, Scope::Host)
    } else if let Some(under) = pattern.strip_prefix(b"*.") {
        return (end_anchor(under).unwrap_or(under), Scope::Descendants);
    } else {
        return (pattern, plain);
    };
    name.strip_prefix(b"*.")
        .map_or((name, scope), |under| (under, Scope::Descendants))
}

/// A line of one token: an adblock rule, a wildcard or a bare name.
fn single(token: &[u8], dialect: Dialect) -> Parsed<'_> {
    let (action, body) = token
        .strip_prefix(b"@@")
        .map_or((Action::Block, token), |body| (Action::Allow, body));
    // one search for the `#` they all start with, before any marker's
    if body.contains(&b'#') && COSMETIC.iter().any(|marker| contains(body, marker)) {
        return Parsed::skipped(Skip::Cosmetic, dialect);
    }
    if body.starts_with(b"/") && (body.ends_with(b"/") || contains(body, b"/$")) {
        return Parsed::skipped(Skip::Regex, dialect);
    }
    let dollar = body
        .iter()
        .position(|octet| *octet == b'$')
        .unwrap_or(body.len());
    let (pattern, after) = body.split_at_checked(dollar).unwrap_or((body, &[]));
    let read = match options(
        after.strip_prefix(b"$").unwrap_or_default(),
        action,
        dialect,
    ) {
        Ok(read) => read,
        Err(skip) => return Parsed::skipped(skip, dialect),
    };

    let (name, scope) = pattern_scope(pattern, dialect.plain);
    // one pass to see whether any of them is there, then which wins
    let odd = |octet: &u8| matches!(octet, b'/' | b'*' | b'^' | b'|');
    let refused = if !name.iter().any(odd) {
        None
    } else if name.contains(&b'/') {
        Some(Skip::Path)
    } else if name.contains(&b'*') {
        Some(Skip::InnerWildcard)
    } else {
        Some(Skip::Syntax)
    };
    if let Some(skip) = refused {
        return Parsed::skipped(skip, dialect);
    }
    let mut rule = match rule(name, scope, action, read.weight, dialect.top_level) {
        Ok(rule) => rule,
        Err(skip) => return Parsed::skipped(skip, dialect),
    };
    rule.types = read.types;
    if read.disables {
        return Parsed {
            first: Some(Item::Disable(rule)),
            ..Parsed::none(dialect)
        };
    }
    // a list of top-level names says which names under one it leaves alone
    let excepted = read.denyallow.map(|names| -> (Pieces<'_>, Form) {
        (
            names.split(is_pipe),
            Form::Same(Scope::Subtree, Action::Exclude),
        )
    });
    Parsed {
        first: Some(Item::Rule(rule)),
        names: excepted,
        top_level: dialect.top_level,
    }
}
