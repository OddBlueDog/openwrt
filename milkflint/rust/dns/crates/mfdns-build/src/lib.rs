//! The builder of MilkFlint's DNS filter: list lines in, index bytes out.
//!
//! A [`Builder`] is told which lists there are, is fed each one's bytes as
//! they arrive ([`ListReader::feed`]), and writes the index file
//! ([`Builder::finish`]). It parses untrusted input and nothing else: it
//! opens no file and no socket, and the key of the hash is handed to it.
//!
//! An ordinary block takes 8 bytes for its name's hash and how far it
//! reaches. The builder gathers rules in fixed-size chunks and merges
//! them directly into a seekable destination. The only names kept as text
//! are exceptions, `$important` and type-restricted rules, and the entries
//! of allowlists, each list capped.
//!
//! [`Builder::finish`] validates the in-memory result. With
//! [`Builder::finish_to`] the caller validates the completed file
//! before publication, using the same check as the front.
//!
//! The user's own rules are read here too ([`own_rules`]), by the same
//! line parser, into an exact-string table of their own that the front
//! compiles for itself: they never pass through an index.

#![forbid(unsafe_code)]

mod merge;
mod output;
mod own;
#[cfg(test)]
mod tests;

use merge::{CHUNK, DESCENDANTS, HOST, Run, SUBTREE, entry};
use mfdns_index::{
    Domain, ExactError, IndexError, Kind, ListId, ListSet, MAX_LISTS, Record, Scope, SipKey, Walk,
    siphash13,
};
use mfdns_rules::{Action, Item, MAX_LINE, MAX_NAME, Rule, Weight, parse_line_into};
pub use mfdns_rules::{Dialect, Skip, TopLevel, Types};
pub use output::BuiltMeta;
pub use own::{OWN_RULES_MAX, OwnRules, ParsedRules, allow_rule, own_rules, parse_own_rules};

/// The most bucket bits the builder asks for. An entry keeps the top 61
/// bits of its hash, and the 40 stored ones must lie within them.
const MAX_BITS: u8 = 21;

/// What a list is added as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Its explicit exceptions apply across blocklists. Disabling a rule
    /// with `$badfilter` only affects this list.
    Block,
    /// Every name in it is allowed, whichever blocklist has it.
    Allow,
}

/// One list, as the settings name it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListSpec {
    /// The name the index gives it, for "blocked by": 1 to 255 bytes.
    pub name: String,
    /// Blocklist or allowlist.
    pub role: Role,
    /// How its lines are read where they do not say.
    pub dialect: Dialect,
}

/// Caps on what the lists may ask the builder to hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Rules taken from one list.
    pub rules_per_list: usize,
    /// Rules taken from all lists together.
    pub rules_total: usize,
    /// Special rules per list, including exceptions, type restrictions,
    /// priority rules, allowlist entries and `$badfilter` directives.
    pub strings_per_list: usize,
}

impl Limits {
    /// Room for twice the largest selection the filter is sized for, and
    /// no more.
    pub const DEFAULT: Self = Self {
        rules_per_list: 2_000_000,
        rules_total: 4_000_000,
        strings_per_list: 16_384,
    };
}

/// Why an index cannot be built. None of these is a bad line: a line that
/// is not understood is counted in its list's report and passed over.
#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    /// More lists than an index can tell apart.
    #[error("{0} lists: an index tells at most {MAX_LISTS} apart")]
    TooManyLists(usize),
    /// A list's name is empty or over 255 bytes.
    #[error("list {0}: a list's name is 1 to 255 bytes")]
    ListName(usize),
    /// A protected name is not a host name in lower case.
    #[error("{0:?} is not a lower-case host name")]
    Protected(String),
    /// No list has that number.
    #[error("no list numbered {0}")]
    UnknownList(usize),
    /// More combinations of lists than a palette can number.
    #[error("more than 65,536 combinations of lists")]
    Palette,
    /// The index would be larger than its format can describe.
    #[error("the index would be larger than its format can describe")]
    TooLarge,
    /// Reading, seeking or writing the destination failed.
    #[error("writing the index: {0}")]
    Output(#[from] std::io::Error),
    /// The finished file failed the check that every index must pass.
    #[error("the finished index does not validate: {0}")]
    Invalid(#[source] IndexError),
}

/// What reading one list came to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListReport {
    /// Lines read, blank ones and comments included.
    pub lines: u64,
    /// Names the list blocks, each counted once. For an allowlist, the
    /// names it allows.
    pub rules: u64,
    /// A blocklist's own exceptions.
    pub exceptions: u64,
    /// Rules its `$badfilter` lines switched off.
    pub disabled: u64,
    /// Names not taken, by reason: indexed by [`Skip::index`].
    pub skipped: [u64; Skip::ALL.len()],
    /// Rules on a protected name, not taken.
    pub protected: u64,
    /// Rules not taken because a limit was reached.
    pub over_limit: u64,
}

impl ListReport {
    /// Names that were not understood or were refused, whatever the
    /// reason.
    pub fn not_taken(&self) -> u64 {
        self.skipped
            .iter()
            .sum::<u64>()
            .saturating_add(self.protected)
    }
}

/// What a build came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// One report a list, in the lists' order.
    pub lists: Vec<ListReport>,
    /// Names blocked by at least one list.
    pub rules: u64,
    /// Hash entries, including ancestor and exact-table markers.
    pub entries: u32,
    /// Estimated peak working storage for the runs, rows and output
    /// buffers, in bytes. Excludes the destination and allocator overhead.
    pub peak_bytes: usize,
}

/// A finished index and the account of how it was made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Built {
    /// The index file's bytes.
    pub file: Vec<u8>,
    /// What was read and what was left out.
    pub report: Report,
    /// The file's checksum, from its validation: what the front is told
    /// to load.
    pub checksum: u64,
}

/// A name kept as text, with what its list says of it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Row {
    name: Box<[u8]>,
    kind: Kind,
    scope: Scope,
    types: Types,
}

impl Row {
    fn record(&self, lists: ListSet) -> Result<Record<'_>, ExactError> {
        Ok(Record {
            domain: Domain::new(&self.name).map_err(ExactError::Name)?,
            kind: self.kind,
            scope: self.scope,
            types: self.types,
            lists,
        })
    }

    /// The row that keeps `rule` as a record of `kind`.
    fn of(rule: &Rule<&[u8]>, kind: Kind) -> Self {
        Self {
            name: Box::from(rule.name),
            kind,
            types: rule.types,
            scope: match rule.scope {
                mfdns_rules::Scope::Descendants => Scope::Descendants,
                mfdns_rules::Scope::Subtree => Scope::Subtree,
                mfdns_rules::Scope::Host => Scope::Host,
            },
        }
    }
}

/// Builds one index from the lists it is told about.
#[derive(Debug)]
pub struct Builder {
    key: SipKey,
    walk: Walk,
    lists: Vec<ListSpec>,
    protected_tlds: Vec<Box<[u8]>>,
    protected_deep: Vec<Box<[u8]>>,
    limits: Limits,
    runs: Vec<Run>,
    rows: Vec<(Row, ListId)>,
    reports: Vec<ListReport>,
    /// Labels in the deepest rule taken.
    deepest: usize,
    /// Rules taken so far, against [`Limits::rules_total`].
    taken: usize,
    peak_bytes: usize,
}

impl Builder {
    /// A builder for `lists`, in the order the index will number them.
    ///
    /// `key` must be fresh from the system's random source. No list may
    /// block a name at or under one of `protected`: the local domain, the
    /// router's own name, and the names no blocklist has business with.
    ///
    /// # Errors
    ///
    /// [`BuildError::TooManyLists`], [`BuildError::ListName`] or
    /// [`BuildError::Protected`] when what it is given cannot be built
    /// from.
    pub fn new(
        key: SipKey,
        lists: Vec<ListSpec>,
        protected: &[&str],
        limits: Limits,
    ) -> Result<Self, BuildError> {
        if lists.len() > usize::from(MAX_LISTS) {
            return Err(BuildError::TooManyLists(lists.len()));
        }
        if let Some(bad) = lists
            .iter()
            .position(|list| !(1..=255).contains(&list.name.len()))
        {
            return Err(BuildError::ListName(bad));
        }
        let mut names: Vec<Box<[u8]>> = protected
            .iter()
            .map(|name| {
                Domain::new(name.as_bytes())
                    .map(|domain| Box::from(domain.as_bytes()))
                    .map_err(|_| BuildError::Protected((*name).to_owned()))
            })
            .collect::<Result<_, _>>()?;
        names.sort_unstable_by_key(|name| name.len());
        let mut kept: Vec<Box<[u8]>> = Vec::new();
        for name in names {
            if !kept.iter().any(|parent| under(&name, parent)) {
                kept.push(name);
            }
        }
        let (protected_deep, protected_tlds) =
            kept.into_iter().partition(|name| name.contains(&b'.'));
        // one list of top-level names makes every lookup start a label higher
        let top_level = lists
            .iter()
            .any(|list| list.dialect.top_level == TopLevel::Allow);
        Ok(Self {
            key,
            walk: if top_level {
                Walk::FromOneLabel
            } else {
                Walk::FromTwoLabels
            },
            reports: vec![ListReport::default(); lists.len()],
            lists,
            protected_tlds,
            protected_deep,
            limits,
            runs: Vec::new(),
            rows: Vec::new(),
            deepest: 0,
            taken: 0,
            peak_bytes: 0,
        })
    }

    /// Starts reading list `list`. What the reader gathers joins the build
    /// when it is [finished](ListReader::finish); a reader that is dropped
    /// instead, as when a download fails half way, leaves no trace.
    ///
    /// # Errors
    ///
    /// [`BuildError::UnknownList`] if there is no such list.
    pub fn read(&mut self, list: usize) -> Result<ListReader<'_>, BuildError> {
        let id = u8::try_from(list).ok().and_then(ListId::new);
        let (Some(id), Some(spec)) = (id, self.lists.get(list)) else {
            return Err(BuildError::UnknownList(list));
        };
        Ok(ListReader {
            id,
            number: list,
            role: spec.role,
            dialect: spec.dialect,
            builder: self,
            carry: Vec::new(),
            overflowing: false,
            chunk: Vec::new(),
            ancestors: Ancestors::default(),
            runs: Vec::new(),
            rows: Vec::new(),
            switched_off: Vec::new(),
            rows_switched_off: Vec::new(),
            deepest: 0,
            taken: 0,
            report: ListReport::default(),
        })
    }

    /// The report of list `list`, once it has been read.
    pub fn report(&self, list: usize) -> Option<&ListReport> {
        self.reports.get(list)
    }

    /// Bytes held now: the runs and the rows.
    fn held_bytes(&self) -> usize {
        let runs: usize = self.runs.iter().map(Run::heap_bytes).sum();
        let rows: usize = self
            .rows
            .iter()
            .map(|(row, _)| row.name.len().saturating_add(32))
            .sum();
        runs.saturating_add(rows)
    }

    fn note_peak(&mut self, extra: usize) {
        self.peak_bytes = self.peak_bytes.max(self.held_bytes().saturating_add(extra));
    }
}

/// Check the boundary as well as the suffix: "notlan" is not under "lan".
fn under(name: &[u8], parent: &[u8]) -> bool {
    name.strip_suffix(parent)
        .is_some_and(|prefix| prefix.is_empty() || prefix.ends_with(b"."))
}

/// Count distinct typed block names with no ordinary block in any run.
/// Rows are sorted by name. The common case (no typed rules) does no probes.
fn typed_names<'a>(rows: impl Iterator<Item = &'a Row>, key: SipKey, runs: &[Run]) -> usize {
    let mut previous = None;
    rows.filter(|row| {
        if row.types == Types::ALL
            || !matches!(row.kind, Kind::Block | Kind::Important)
            || previous == Some(&row.name)
        {
            return false;
        }
        previous = Some(&row.name);
        let hash = siphash13(key, &row.name);
        !runs.iter().any(|run| run.blocks(hash))
    })
    .count()
}

/// Direct-mapped, per reader. A collision only displaces a cached
/// ancestor: skipping a push always requires a full byte comparison.
#[derive(Debug)]
struct Ancestors {
    slots: [[u8; 65]; 64],
}

impl Default for Ancestors {
    fn default() -> Self {
        Self {
            slots: [[0; 65]; 64],
        }
    }
}

impl Ancestors {
    fn seen(&mut self, name: &[u8]) -> bool {
        let Some(&first) = name.first() else {
            return false;
        };
        let at = (usize::from(first) ^ name.len()) % 64;
        let Some((len, text)) = self
            .slots
            .get_mut(at)
            .and_then(|slot| slot.split_first_mut())
        else {
            return false;
        };
        let Some(text) = text.get_mut(..name.len()) else {
            return false;
        };
        if usize::from(*len) == name.len() && text == name {
            return true;
        }
        *len = u8::try_from(name.len()).unwrap_or(0);
        text.copy_from_slice(name);
        false
    }
}

/// Reads one list into a [`Builder`], from bytes as they arrive.
#[derive(Debug)]
pub struct ListReader<'b> {
    builder: &'b mut Builder,
    id: ListId,
    number: usize,
    role: Role,
    dialect: Dialect,
    /// The start of a line whose end has not arrived yet.
    carry: Vec<u8>,
    /// True while inside a line already longer than any line may be.
    overflowing: bool,
    /// Entries gathered since the last full chunk.
    chunk: Vec<u64>,
    ancestors: Ancestors,
    runs: Vec<Run>,
    rows: Vec<Row>,
    /// Rules that `$badfilter` lines switch off: a name's hash and reach.
    switched_off: Vec<(u64, u64)>,
    rows_switched_off: Vec<Row>,
    deepest: usize,
    taken: usize,
    report: ListReport,
}

impl ListReader<'_> {
    /// Takes the next bytes of the list, in pieces of any size.
    pub fn feed(&mut self, bytes: &[u8]) {
        let mut scratch = [0; MAX_NAME];
        for piece in bytes.split_inclusive(|octet| *octet == b'\n') {
            let Some(end) = piece.strip_suffix(b"\n") else {
                // no end of line yet: keep it, unless it is already too long
                if self.overflowing || self.carry.len().saturating_add(piece.len()) > MAX_LINE {
                    self.overflowing = true;
                    self.carry.clear();
                } else {
                    self.carry.extend_from_slice(piece);
                }
                continue;
            };
            if self.overflowing {
                self.overflowing = false;
                self.too_long();
            } else if self.carry.is_empty() {
                self.parse(end, &mut scratch);
            } else {
                if self.carry.len().saturating_add(end.len()) > MAX_LINE {
                    self.carry.clear();
                    self.too_long();
                    continue;
                }
                let mut whole = core::mem::take(&mut self.carry);
                whole.extend_from_slice(end);
                self.parse(&whole, &mut scratch);
                whole.clear();
                self.carry = whole;
            }
        }
    }

    /// Counts a line that was too long to keep.
    fn too_long(&mut self) {
        self.report.lines = self.report.lines.saturating_add(1);
        self.skip(Skip::TooLong);
    }

    fn skip(&mut self, skip: Skip) {
        if let Some(count) = self.report.skipped.get_mut(skip.index()) {
            *count = count.saturating_add(1);
        }
    }

    /// Reads one line, given without its line feed.
    pub fn line(&mut self, line: &[u8]) {
        self.parse(line, &mut [0; MAX_NAME]);
    }

    fn parse(&mut self, line: &[u8], scratch: &mut [u8; MAX_NAME]) {
        self.report.lines = self.report.lines.saturating_add(1);
        parse_line_into(line, self.dialect, scratch, |item| match item {
            Item::Rule(rule) => self.take(&rule),
            Item::Disable(rule) => self.switch_off(&rule),
            Item::Skipped(skip) => self.skip(skip),
        });
    }

    /// The kind of exact-string row a rule is kept as, if it is kept as
    /// one.
    fn kind(&self, rule: &Rule<&[u8]>) -> Option<Kind> {
        match (self.role, rule.action, rule.weight) {
            (Role::Allow, ..) => Some(Kind::Allow),
            (Role::Block, Action::Exclude, _) => Some(Kind::Exclusion),
            (Role::Block, Action::Block, Weight::Normal) => {
                (rule.types != Types::ALL).then_some(Kind::Block)
            }
            (Role::Block, Action::Block, Weight::Important) => Some(Kind::Important),
            (Role::Block, Action::Allow, Weight::Normal) => Some(Kind::Exception),
            (Role::Block, Action::Allow, Weight::Important) => Some(Kind::ImportantException),
        }
    }

    const fn reach(rule: &Rule<&[u8]>) -> u64 {
        match rule.scope {
            mfdns_rules::Scope::Subtree => SUBTREE,
            mfdns_rules::Scope::Host => HOST,
            mfdns_rules::Scope::Descendants => DESCENDANTS,
        }
    }

    /// True for a rule that blocks, in a list that is a blocklist.
    fn blocks(&self, rule: &Rule<&[u8]>) -> bool {
        self.role == Role::Block && rule.action == Action::Block
    }

    fn take(&mut self, rule: &Rule<&[u8]>) {
        // a rule's name is a host name in lower case, so it is in key form
        let Ok(domain) = Domain::new(rule.name) else {
            return self.skip(Skip::InvalidName);
        };
        if self.blocks(rule) {
            let name = domain.as_bytes();
            let tld = name.rsplit(|&byte| byte == b'.').next().unwrap_or_default();
            if self.builder.protected_tlds.iter().any(|n| &**n == tld)
                || self.builder.protected_deep.iter().any(|n| under(name, n))
            {
                self.report.protected = self.report.protected.saturating_add(1);
                return;
            }
            let limits = self.builder.limits;
            let room_overall = limits.rules_total.saturating_sub(self.builder.taken);
            if self.taken >= limits.rules_per_list.min(room_overall) {
                self.report.over_limit = self.report.over_limit.saturating_add(1);
                return;
            }
            self.taken = self.taken.saturating_add(1);
            // Type-restricted blocks have only a hash marker. Insert
            // important blocks after removing disabled rows so that they
            // cannot be erased by a normal rule's `$badfilter`.
            if rule.types == Types::ALL && rule.weight == Weight::Normal {
                self.entries_of(domain, Self::reach(rule));
                return;
            }
        }
        if let Some(kind) = self.kind(rule) {
            if !self.room_for_row() {
                self.report.over_limit = self.report.over_limit.saturating_add(1);
                return;
            }
            self.rows.push(Row::of(rule, kind));
        }
    }

    /// Gathers the entry of a rule on `domain` and one for each of its
    /// ancestors, down to where a lookup's walk starts.
    fn entries_of(&mut self, domain: Domain<'_>, reach: u64) {
        let key = self.builder.key;
        let above = match self.builder.walk {
            Walk::FromTwoLabels => 1,
            Walk::FromOneLabel => 0,
        };
        let mut depth = above;
        for suffix in domain.suffixes().skip(above) {
            depth = depth.saturating_add(1);
            let whole = suffix == domain;
            if !whole && self.ancestors.seen(suffix.as_bytes()) {
                continue;
            }
            self.push(entry(
                siphash13(key, suffix.as_bytes()),
                if whole { reach } else { 0 },
            ));
        }
        self.deepest = self.deepest.max(depth);
    }

    fn push(&mut self, entry: u64) {
        if self.chunk.capacity() == 0 {
            self.chunk.reserve_exact(CHUNK);
        }
        self.chunk.push(entry);
        if self.chunk.len() >= CHUNK {
            self.seal();
        }
    }

    /// Sets the chunk aside as a sorted run.
    fn seal(&mut self) {
        if !self.chunk.is_empty() {
            self.runs
                .push(Run::seal(self.id, core::mem::take(&mut self.chunk)));
        }
        let mine: usize = self.runs.iter().map(Run::heap_bytes).sum();
        self.builder
            .note_peak(mine.saturating_add(CHUNK.saturating_mul(8)));
    }

    // Disabling rules consume memory too. Include them in the same cap.
    const fn room_for_row(&self) -> bool {
        self.rows
            .len()
            .saturating_add(self.switched_off.len())
            .saturating_add(self.rows_switched_off.len())
            < self.builder.limits.strings_per_list
    }

    /// Disable only matching scope, type selector and priority.
    fn switch_off(&mut self, rule: &Rule<&[u8]>) {
        if !self.room_for_row() {
            self.report.over_limit = self.report.over_limit.saturating_add(1);
            return;
        }
        self.report.disabled = self.report.disabled.saturating_add(1);
        if let Some(kind) = self.kind(rule) {
            self.rows_switched_off.push(Row::of(rule, kind));
        } else {
            let hash = siphash13(self.builder.key, rule.name);
            self.switched_off.push((hash, Self::reach(rule)));
        }
    }

    fn apply_disables(&mut self) {
        if !self.switched_off.is_empty() {
            self.seal();
            for run in &mut self.runs {
                for (hash, reach) in &self.switched_off {
                    run.clear(*hash, *reach);
                }
            }
        }
        self.rows_switched_off.sort_unstable();
        let mut rows = core::mem::take(&mut self.rows);
        rows.retain(|row| self.rows_switched_off.binary_search(row).is_err());
        rows.sort_unstable();
        rows.dedup();
        // All surviving records need a hash marker and a complete path
        // down to it. Only unrestricted important blocks also set reach.
        // Doing this after disables prevents one priority erasing another.
        for row in &rows {
            if let Ok(domain) = Domain::new(&row.name) {
                let reach = if row.kind == Kind::Important && row.types == Types::ALL {
                    match row.scope {
                        Scope::Subtree => SUBTREE,
                        Scope::Host => HOST,
                        Scope::Descendants => DESCENDANTS,
                    }
                } else {
                    0
                };
                self.entries_of(domain, reach);
            }
        }
        self.rows = rows;
    }

    /// Ends the list, keeping the accepted subset and returning its
    /// report. Use [`Self::finish_complete`] for deployed lists.
    pub fn finish(mut self) -> ListReport {
        self.end_input();
        self.commit()
    }

    /// Refuse a truncated list as a unit. A prefix may contain a broad
    /// block while its exception is just beyond the limit. A refused
    /// list consumes no part of the following list's budget.
    pub fn finish_complete(mut self) -> Option<ListReport> {
        self.end_input();
        (self.report.over_limit == 0).then(|| self.commit())
    }

    fn end_input(&mut self) {
        if self.overflowing {
            self.too_long();
        } else if !self.carry.is_empty() {
            // a last line without a line feed
            let last = core::mem::take(&mut self.carry);
            self.line(&last);
        }
    }

    fn commit(mut self) -> ListReport {
        self.apply_disables();
        self.seal();
        let run = if self.runs.len() == 1 {
            self.runs
                .pop()
                .unwrap_or_else(|| Run::seal(self.id, Vec::new()))
        } else {
            // The output is reserved before cross-chunk duplicates are
            // removed and its capacity shrinks to the actual merged size.
            let chunks: usize = self.runs.iter().map(Run::heap_bytes).sum();
            self.builder.note_peak(chunks.saturating_mul(2));
            let merged = Run::merged(self.id, &self.runs);
            self.runs = Vec::new();
            merged
        };
        let typed = typed_names(
            self.rows.iter(),
            self.builder.key,
            core::slice::from_ref(&run),
        );
        let blocked = run.rules().saturating_add(typed);
        let exceptions = self
            .rows
            .iter()
            .filter(|row| {
                matches!(
                    row.kind,
                    Kind::Exception | Kind::ImportantException | Kind::Exclusion
                )
            })
            .count();
        let allowed = self
            .rows
            .iter()
            .filter(|row| row.kind == Kind::Allow)
            .count();
        self.report.rules = u64::try_from(blocked.saturating_add(allowed)).unwrap_or(u64::MAX);
        self.report.exceptions = u64::try_from(exceptions).unwrap_or(u64::MAX);

        let builder = self.builder;
        builder.taken = builder.taken.saturating_add(self.taken);
        builder.deepest = builder.deepest.max(self.deepest);
        if !run.is_empty() {
            builder.runs.push(run);
        }
        builder
            .rows
            .extend(self.rows.into_iter().map(|row| (row, self.id)));
        builder.note_peak(0);
        if let Some(report) = builder.reports.get_mut(self.number) {
            *report = self.report.clone();
        }
        self.report
    }
}
