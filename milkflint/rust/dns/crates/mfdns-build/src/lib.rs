//! The builder of MilkFlint's DNS filter: list lines in, index bytes out.
//!
//! A [`Builder`] is told which lists there are, is fed each one's bytes as
//! they arrive ([`ListReader::feed`]), and writes the index file
//! ([`Builder::finish`]). It parses untrusted input and nothing else: it
//! opens no file and no socket, and the key of the hash is handed to it.
//!
//! What it holds is known before it starts. A rule is kept as 8 bytes (its
//! name's hash and how far it reaches), never as text; rules are gathered
//! a chunk at a time, so nothing gathered is ever copied to grow; and the
//! file is written straight into one buffer. The only names kept as text
//! are the few that must be matched as strings: exceptions, `$important`
//! rules and the entries of allowlists, each list capped.
//!
//! The file that comes out is validated before it is returned, with the
//! same check the front runs before it will use one.
//!
//! The user's own rules are read here too ([`own_rules`]), by the same
//! line parser, into an exact-string table of their own that the front
//! compiles for itself: they never pass through an index.

#![forbid(unsafe_code)]

mod merge;
mod own;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use merge::{CHUNK, HOST, Merge, Run, SUBTREE, entry};
use mfdns_index::format::{
    CHECKSUM_LEN, HEADER_LEN, Header, MASKS_LEN, Masks, SetWidth, bucket_bits, checksum, place,
};
use mfdns_index::{
    Domain, Exact, ExactError, Index, IndexError, Kind, ListId, ListSet, MAX_LISTS, Record, Scope,
    SipKey, Walk, siphash13,
};
use mfdns_rules::{Action, Item, MAX_LINE, Rule, Weight, parse_line};
pub use mfdns_rules::{Dialect, Skip, TopLevel};
pub use own::{OWN_RULES_MAX, OwnRules, own_rules};

/// The most bucket bits the builder asks for. An entry keeps the top 62
/// bits of its hash, and the 40 stored ones must lie within them.
const MAX_BITS: u8 = 22;

/// What a list is added as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Its rules block; its exceptions and `$badfilter` lines apply to
    /// itself alone.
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
    /// Names kept as text for one list: its exceptions and `$important`
    /// rules, or, for an allowlist, its entries.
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
    /// Entries in the index: those names and their ancestors.
    pub entries: u32,
    /// The most memory the builder held at once, in bytes: its own
    /// accounting of what it allocated.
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
}

impl Row {
    /// The row that keeps `rule` as a record of `kind`.
    fn of(rule: &Rule, kind: Kind) -> Self {
        Self {
            name: Box::from(rule.name.as_bytes()),
            kind,
            scope: match rule.scope {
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
    protected: Vec<Box<[u8]>>,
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
        let protected = protected
            .iter()
            .map(|name| {
                Domain::new(name.as_bytes())
                    .map(|domain| Box::from(domain.as_bytes()))
                    .map_err(|_| BuildError::Protected((*name).to_owned()))
            })
            .collect::<Result<_, _>>()?;
        // one list of top-level names makes every lookup start a label higher
        let top_level = lists
            .iter()
            .any(|list| list.role == Role::Block && list.dialect.top_level == TopLevel::Allow);
        Ok(Self {
            key,
            walk: if top_level {
                Walk::FromOneLabel
            } else {
                Walk::FromTwoLabels
            },
            reports: vec![ListReport::default(); lists.len()],
            lists,
            protected,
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

    /// Merges every run into the file's bucket table and stored hash
    /// bits, which it appends to `file` after the header's place.
    fn write_entries(&mut self, file: &mut Vec<u8>) -> Result<Entries, BuildError> {
        // each key once: what decides how many buckets there are
        let distinct = Merge::new(&self.runs).count();
        let bits = bucket_bits(u32::try_from(distinct).map_err(|_| BuildError::TooLarge)?);
        let bits = bits.min(MAX_BITS);
        let buckets = 1_usize
            .checked_shl(u32::from(bits))
            .ok_or(BuildError::TooLarge)?;
        // each bucket's entries are counted here, then summed into its end
        let mut edges = vec![0_u32; buckets.saturating_add(1)];
        let table = edges.len().saturating_mul(4);
        file.reserve_exact(table.saturating_add(distinct.saturating_mul(6)));
        file.resize(HEADER_LEN.saturating_add(table), 0);

        let mut written = Entries {
            bits,
            sets: Vec::with_capacity(distinct),
            palette: Palette::default(),
            rules: 0,
        };
        let mut flush = |slot: (u32, [u8; 5]), masks: Masks| -> Result<(), BuildError> {
            let (bucket, rest) = slot;
            let after = usize::try_from(bucket).map_or(usize::MAX, |at| at.saturating_add(1));
            let edge = edges.get_mut(after).ok_or(BuildError::TooLarge)?;
            *edge = edge.saturating_add(1);
            file.extend_from_slice(&rest);
            written.sets.push(written.palette.number(masks)?);
            written.rules = written
                .rules
                .saturating_add(u64::from(masks != Masks::default()));
            Ok(())
        };
        // two keys can agree on every bit the file keeps: they are one entry
        let mut pending: Option<((u32, [u8; 5]), Masks)> = None;
        for (key, masks) in Merge::new(&self.runs) {
            let slot = place(key, bits);
            if let Some((held, both)) = &mut pending
                && *held == slot
            {
                both.subtree = both.subtree.union(masks.subtree);
                both.host = both.host.union(masks.host);
            } else if let Some((held, both)) = pending.replace((slot, masks)) {
                flush(held, both)?;
            }
        }
        if let Some((held, both)) = pending {
            flush(held, both)?;
        }

        let mut end = 0_u32;
        let (table_out, _) = file
            .get_mut(HEADER_LEN..)
            .unwrap_or_default()
            .as_chunks_mut::<4>();
        for (edge, out) in edges.iter().zip(table_out) {
            end = end.saturating_add(*edge);
            *out = end.to_le_bytes();
        }
        let working = file
            .capacity()
            .saturating_add(written.sets.capacity().saturating_mul(2))
            .saturating_add(edges.capacity().saturating_mul(4));
        self.note_peak(working);
        Ok(written)
    }

    /// Merges everything read into one index file.
    ///
    /// # Errors
    ///
    /// [`BuildError::Palette`] or [`BuildError::TooLarge`] if the lists
    /// ask for more than the format holds; [`BuildError::Invalid`] if the
    /// file written does not pass its own validation, which would be a
    /// fault in the builder.
    pub fn finish(mut self) -> Result<Built, BuildError> {
        let too_large = |_| BuildError::TooLarge;
        let mut file = vec![0_u8; HEADER_LEN];
        let Entries {
            bits,
            sets,
            palette,
            rules,
        } = self.write_entries(&mut file)?;
        // the entries are in the file: the runs have done their work
        self.runs = Vec::new();

        let entries = u32::try_from(sets.len()).map_err(too_large)?;
        let set_width = SetWidth::for_palette(palette.len()).ok_or(BuildError::Palette)?;
        // what is still to come, so that the buffer grows once and to the byte
        let lists_len: usize = self
            .lists
            .iter()
            .map(|list| list.name.len().saturating_add(1))
            .sum();
        let tail = sets
            .len()
            .saturating_mul(set_width.octets())
            .saturating_add(palette.members.len().saturating_mul(MASKS_LEN))
            .saturating_add(lists_len)
            .saturating_add(self.rows_len())
            .saturating_add(CHECKSUM_LEN);
        file.reserve_exact(tail);
        for set in &sets {
            match set_width {
                SetWidth::One => file.push(u8::try_from(*set).unwrap_or(u8::MAX)),
                SetWidth::Two => file.extend_from_slice(&set.to_le_bytes()),
            }
        }
        drop(sets);
        for masks in &palette.members {
            file.extend_from_slice(&masks.encode());
        }
        let lists_start = file.len();
        for list in &self.lists {
            file.push(u8::try_from(list.name.len()).unwrap_or(u8::MAX));
            file.extend_from_slice(list.name.as_bytes());
        }
        let exact_start = file.len();
        self.write_rows(&mut file)?;

        let header = Header {
            walk: self.walk,
            set_width,
            bucket_bits: bits,
            deepest: u8::try_from(self.deepest).map_err(too_large)?,
            lists: u8::try_from(self.lists.len()).map_err(too_large)?,
            entries,
            palette: palette.len(),
            lists_len: u32::try_from(exact_start.saturating_sub(lists_start)).map_err(too_large)?,
            exact_len: u32::try_from(file.len().saturating_sub(exact_start)).map_err(too_large)?,
            key: self.key,
        };
        if let Some(start) = file.get_mut(..HEADER_LEN) {
            start.copy_from_slice(&header.encode());
        }
        let sum = checksum(self.key, &file);
        file.extend_from_slice(&sum);
        self.note_peak(file.capacity());

        let checksum = Index::validate(&file)
            .map_err(BuildError::Invalid)?
            .checksum();
        let report = Report {
            lists: self.reports,
            rules,
            entries,
            peak_bytes: self.peak_bytes,
        };
        Ok(Built {
            file,
            report,
            checksum,
        })
    }

    /// An upper bound on the length of the table [`Builder::write_rows`]
    /// writes: a count, and for each row an end, a tag, a list set and
    /// its name.
    fn rows_len(&self) -> usize {
        let names: usize = self.rows.iter().map(|(row, _)| row.name.len()).sum();
        self.rows
            .len()
            .saturating_mul(4 + 1 + 8)
            .saturating_add(names)
            .saturating_add(4)
    }

    /// Writes the names kept as text as the file's exact-string table.
    fn write_rows(&mut self, file: &mut Vec<u8>) -> Result<(), BuildError> {
        self.rows.sort();
        let rows = self
            .rows
            .iter()
            .map(|(row, list)| (row, ListSet::only(*list)));
        write_exact(rows, file).map_err(|error| BuildError::Invalid(IndexError::Exact(error)))
    }
}

/// Appends `rows`, sorted, to `file` as an exact-string table: one record
/// for each name, kind and reach, with every list that says so.
fn write_exact<'r>(
    rows: impl ExactSizeIterator<Item = (&'r Row, ListSet)>,
    file: &mut Vec<u8>,
) -> Result<(), ExactError> {
    let mut records: Vec<Record<'_>> = Vec::with_capacity(rows.len());
    for (row, lists) in rows {
        match records.last_mut() {
            Some(last)
                if last.domain.as_bytes() == &*row.name
                    && last.kind == row.kind
                    && last.scope == row.scope =>
            {
                last.lists = last.lists.union(lists);
            }
            _ => {
                // every row's name was a `Domain` when it was taken
                let Ok(domain) = Domain::new(&row.name) else {
                    continue;
                };
                records.push(Record {
                    domain,
                    kind: row.kind,
                    scope: row.scope,
                    lists,
                });
            }
        }
    }
    let start = file.len();
    file.resize(start.saturating_add(Exact::encoded_len(&records)), 0);
    let out = file.get_mut(start..).unwrap_or_default();
    Exact::encode(&records, out).map(|_| ())
}

/// What merging the runs into the file gives the rest of the build.
struct Entries {
    /// The bucket bits chosen.
    bits: u8,
    /// Each entry's number in the palette.
    sets: Vec<u16>,
    palette: Palette,
    /// Names blocked by at least one list.
    rules: u64,
}

/// The palette as it grows: each combination of lists once, numbered in
/// the order it is first met.
#[derive(Default)]
struct Palette {
    members: Vec<Masks>,
    numbers: BTreeMap<Masks, u16>,
}

impl Palette {
    fn len(&self) -> u32 {
        u32::try_from(self.members.len()).unwrap_or(u32::MAX)
    }

    /// The number of `masks`, which joins the palette if it is new.
    fn number(&mut self, masks: Masks) -> Result<u16, BuildError> {
        if let Some(number) = self.numbers.get(&masks) {
            return Ok(*number);
        }
        let number = u16::try_from(self.members.len()).map_err(|_| BuildError::Palette)?;
        self.members.push(masks);
        let _: Option<u16> = self.numbers.insert(masks, number);
        Ok(number)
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
                self.line(end);
            } else {
                let mut whole = core::mem::take(&mut self.carry);
                whole.extend_from_slice(end);
                self.line(&whole);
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
        self.report.lines = self.report.lines.saturating_add(1);
        for item in parse_line(line, self.dialect) {
            match item {
                Item::Rule(rule) => self.take(&rule),
                Item::Disable(rule) => self.switch_off(&rule),
                Item::Skipped(skip) => self.skip(skip),
            }
        }
    }

    /// The kind of exact-string row a rule is kept as, if it is kept as
    /// one.
    const fn kind(&self, rule: &Rule) -> Option<Kind> {
        match (self.role, rule.action, rule.weight) {
            (Role::Allow, ..) => Some(Kind::Allow),
            (Role::Block, Action::Block, Weight::Normal) => None,
            (Role::Block, Action::Block, Weight::Important) => Some(Kind::Important),
            (Role::Block, Action::Allow, Weight::Normal) => Some(Kind::Exception),
            (Role::Block, Action::Allow, Weight::Important) => Some(Kind::ImportantException),
        }
    }

    const fn reach(rule: &Rule) -> u64 {
        match rule.scope {
            mfdns_rules::Scope::Subtree => SUBTREE,
            mfdns_rules::Scope::Host => HOST,
        }
    }

    /// True for a rule that blocks, in a list that is a blocklist.
    fn blocks(&self, rule: &Rule) -> bool {
        self.role == Role::Block && rule.action == Action::Block
    }

    fn take(&mut self, rule: &Rule) {
        // a rule's name is a host name in lower case, so it is in key form
        let Ok(domain) = Domain::new(rule.name.as_bytes()) else {
            return self.skip(Skip::InvalidName);
        };
        if self.blocks(rule) {
            let protected = &self.builder.protected;
            if domain
                .suffixes()
                .any(|suffix| protected.iter().any(|name| **name == *suffix.as_bytes()))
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
            self.entries_of(domain, Self::reach(rule));
        }
        if let Some(kind) = self.kind(rule) {
            if self.rows.len() >= self.builder.limits.strings_per_list {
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

    /// A `$badfilter` line: the rule it names is switched off in this
    /// list, with or without `$important`.
    fn switch_off(&mut self, rule: &Rule) {
        self.report.disabled = self.report.disabled.saturating_add(1);
        if self.blocks(rule) {
            let hash = siphash13(self.builder.key, rule.name.as_bytes());
            self.switched_off.push((hash, Self::reach(rule)));
            self.rows_switched_off.push(Row::of(rule, Kind::Important));
        } else {
            let kinds: &[Kind] = match self.role {
                Role::Allow => &[Kind::Allow],
                Role::Block => &[Kind::Exception, Kind::ImportantException],
            };
            for kind in kinds {
                self.rows_switched_off.push(Row::of(rule, *kind));
            }
        }
    }

    /// Ends the list: what was read joins the build, and the list's report
    /// is returned.
    pub fn finish(mut self) -> ListReport {
        if self.overflowing {
            self.too_long();
        } else if !self.carry.is_empty() {
            // a last line without a line feed
            let last = core::mem::take(&mut self.carry);
            self.line(&last);
        }
        self.seal();
        let mut run = Run::merged(self.id, &self.runs);
        let chunks: usize = self.runs.iter().map(Run::heap_bytes).sum();
        self.builder
            .note_peak(chunks.saturating_add(run.heap_bytes()));
        self.runs = Vec::new();
        for (hash, reach) in &self.switched_off {
            run.clear(*hash, *reach);
        }
        let off = core::mem::take(&mut self.rows_switched_off);
        self.rows.retain(|row| !off.contains(row));
        self.rows.sort();
        self.rows.dedup();

        let blocked = run.rules();
        let exceptions = self
            .rows
            .iter()
            .filter(|row| matches!(row.kind, Kind::Exception | Kind::ImportantException))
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
