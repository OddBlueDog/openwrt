//! Merging and serializing an index. The large, sorted hash section goes
//! straight to its destination. Only bucket edges and palette numbers
//! must wait until the merge determines their final values.

use std::collections::BTreeMap;
use std::io::{BufWriter, Cursor, Read, Seek, SeekFrom, Write};

use mfdns_index::format::{HEADER_LEN, Header, Masks, REST_LEN, SetWidth, place};
use mfdns_index::{Index, IndexError, ListId, ListSet, Record, SipHasher13, siphash13};

use super::merge::{Merge, entry, sizing};
use super::{BuildError, Builder, Built, Report, Row, typed_names};

const BUFFER: usize = 64 * 1024;

/// The account of a streamed build and the identity of the file written.
#[derive(Debug, PartialEq, Eq)]
pub struct BuiltMeta {
    /// Counts, including the builder's working memory, excluding the sink.
    pub report: Report,
    /// Total file length including the checksum.
    pub bytes: usize,
    /// The trailer written after reading back the completed sections.
    pub checksum: u64,
}

fn count(value: usize) -> Result<u32, BuildError> {
    u32::try_from(value).map_err(|_| BuildError::TooLarge)
}

/// One stored hash. Different keys may agree on every bit kept in the file.
struct Stored {
    slot: (u32, [u8; REST_LEN]),
    masks: Masks,
    exact: bool,
}

impl Builder {
    /// Emit each stored hash once. Match the much smaller sorted sequence
    /// of exact keys alongside the merge, without sacrificing a hash bit
    /// to tag the runs. A collision can only set the exact marker.
    fn visit(
        &self,
        bits: u8,
        exact_keys: &[u64],
        mut emit: impl FnMut(Stored) -> Result<(), BuildError>,
    ) -> Result<(u32, u64), BuildError> {
        let mut marked = exact_keys.iter().copied().peekable();
        let mut pending: Option<Stored> = None;
        let mut entries = 0_u32;
        let mut rules = 0_u64;
        for (key, masks) in Merge::new(&self.runs) {
            let slot = place(key, bits);
            let exact = marked.next_if_eq(&key).is_some();
            if let Some(held) = &mut pending
                && held.slot == slot
            {
                held.masks.descendants = held.masks.descendants.union(masks.descendants);
                held.masks.host = held.masks.host.union(masks.host);
                held.exact |= exact;
                continue;
            }
            if let Some(held) = pending.replace(Stored { slot, masks, exact }) {
                rules = rules.saturating_add(u64::from(held.masks != Masks::default()));
                emit(held)?;
            }
            entries = entries.checked_add(1).ok_or(BuildError::TooLarge)?;
        }
        if let Some(held) = pending {
            rules = rules.saturating_add(u64::from(held.masks != Masks::default()));
            emit(held)?;
        }
        if marked.next().is_some() {
            return Err(BuildError::Invalid(IndexError::Sets));
        }
        Ok((entries, rules))
    }

    fn finish_counts(&mut self, entries: u32, ordinary: u64) -> Report {
        let typed = typed_names(self.rows.iter().map(|(row, _)| row), self.key, &self.runs);
        self.runs = Vec::new();
        Report {
            lists: core::mem::take(&mut self.reports),
            rules: ordinary.saturating_add(u64::try_from(typed).unwrap_or(u64::MAX)),
            entries,
            peak_bytes: self.peak_bytes,
        }
    }

    /// Count the rules and entries without constructing or writing an index.
    ///
    /// # Errors
    /// [`BuildError::TooLarge`] if the entries cannot be numbered.
    pub fn count_only(mut self) -> Result<Report, BuildError> {
        self.rows.sort_unstable();
        let (bits, _) = sizing(&self.runs);
        let (entries, rules) = self.visit(bits, &[], |_| Ok(()))?;
        Ok(self.finish_counts(entries, rules))
    }

    /// Write the index to an empty, readable, seekable destination.
    /// The caller must discard it on failure and validate it before publication.
    ///
    /// # Errors
    /// [`BuildError`] if the index exceeds the format's limits or the
    /// destination fails, including while reading the body for its checksum.
    pub fn finish_to<W: Read + Write + Seek>(
        mut self,
        out: &mut W,
    ) -> Result<BuiltMeta, BuildError> {
        if out.seek(SeekFrom::End(0))? != 0 {
            return Err(BuildError::Output(std::io::ErrorKind::InvalidInput.into()));
        }
        let (bits, capacity) = sizing(&self.runs);
        let buckets = 1_usize
            .checked_shl(u32::from(bits))
            .ok_or(BuildError::TooLarge)?;
        let mut edges = vec![[0_u8; 4]; buckets.saturating_add(1)];
        let data = HEADER_LEN.saturating_add(edges.len().saturating_mul(4));
        let _: u64 = out.seek(SeekFrom::Start(u64::from(count(data)?)))?;
        self.rows.sort_unstable();
        let mut exact: Vec<_> = self
            .rows
            .iter()
            .map(|(row, _)| entry(siphash13(self.key, &row.name), 0))
            .collect();
        exact.sort_unstable();
        exact.dedup();

        let mut writer = BufWriter::with_capacity(BUFFER, &mut *out);
        let mut sets = Sets::new(capacity);
        let mut next = edges.iter_mut().enumerate().peekable();
        let (entries, ordinary) = self.visit(bits, &exact, |stored| {
            let (bucket, rest) = stored.slot;
            let bucket = usize::try_from(bucket).map_err(|_| BuildError::TooLarge)?;
            while let Some((_, edge)) = next.next_if(|(at, _)| *at <= bucket) {
                *edge = count(sets.low.len())?.to_le_bytes();
            }
            writer.write_all(&rest)?;
            sets.push(stored.masks, stored.exact)
        })?;
        for (_, edge) in next {
            *edge = entries.to_le_bytes();
        }
        self.note_peak(
            BUFFER
                .saturating_add(edges.len().saturating_mul(4))
                .saturating_add(sets.heap_bytes())
                .saturating_add(exact.capacity().saturating_mul(8)),
        );
        drop(exact);
        let report = self.finish_counts(entries, ordinary);
        let exact_split = sets.plain.len();
        let palette = exact_split.saturating_add(sets.marked.len());
        let set_width = SetWidth::for_palette(palette).ok_or(BuildError::Palette)?;
        sets.write(&mut writer, set_width)?;
        let mut lists_len = 0_usize;
        for list in &self.lists {
            writer
                .write_all(&[u8::try_from(list.name.len()).map_err(|_| BuildError::TooLarge)?])?;
            writer.write_all(list.name.as_bytes())?;
            lists_len = lists_len.saturating_add(1).saturating_add(list.name.len());
        }
        let exact_len = write_rows(&self.rows, &mut writer)?;
        let header = Header {
            walk: self.walk,
            set_width,
            bucket_bits: bits,
            deepest: u8::try_from(self.deepest).map_err(|_| BuildError::TooLarge)?,
            lists: u8::try_from(self.lists.len()).map_err(|_| BuildError::TooLarge)?,
            entries,
            rules: u32::try_from(report.rules).map_err(|_| BuildError::TooLarge)?,
            palette,
            exact_split,
            lists_len: count(lists_len)?,
            exact_len,
            key: self.key,
        };
        writer.rewind()?;
        writer.write_all(&header.encode())?;
        writer.write_all(edges.as_flattened())?;
        writer.flush()?;
        drop(writer);
        drop(edges);
        let layout = header.layout().ok_or(BuildError::TooLarge)?;
        let checksum = seal(out, &header, layout.checksum.start)?;
        Ok(BuiltMeta {
            report,
            bytes: layout.checksum.end,
            checksum,
        })
    }

    /// Build and validate an in-memory index. Production builds use
    /// [`Self::finish_to`] and validate the completed temporary file.
    ///
    /// # Errors
    /// [`BuildError`] when writing or validating the index fails.
    pub fn finish(self) -> Result<Built, BuildError> {
        let mut out = Cursor::new(Vec::new());
        let meta = self.finish_to(&mut out)?;
        let mut file = out.into_inner();
        file.shrink_to_fit();
        let checksum = Index::validate(&file)
            .map_err(BuildError::Invalid)?
            .checksum();
        Ok(Built {
            file,
            report: meta.report,
            checksum,
        })
    }
}

fn seal(
    out: &mut (impl Read + Write + Seek),
    header: &Header,
    mut remaining: usize,
) -> Result<u64, BuildError> {
    out.rewind()?;
    let mut hash = SipHasher13::new(header.key);
    let mut buffer = vec![0; BUFFER];
    while remaining > 0 {
        let piece = buffer
            .get_mut(..remaining.min(BUFFER))
            .ok_or(BuildError::TooLarge)?;
        out.read_exact(piece)?;
        hash.update(piece);
        remaining = remaining.saturating_sub(piece.len());
    }
    let checksum = hash.finish();
    out.write_all(&checksum.to_le_bytes())?;
    out.flush()?;
    Ok(checksum)
}

/// Iterate equal rows together. The exact format has an offset directory
/// followed by the records. Neither requires a second copy of the table.
fn write_rows(rows: &[(Row, ListId)], out: &mut impl Write) -> Result<u32, BuildError> {
    let groups = || rows.chunk_by(|a, b| a.0 == b.0);
    let n = groups().count();
    out.write_all(&count(n)?.to_le_bytes())?;
    let mut end = 0_usize;
    for group in groups() {
        let (row, _) = group.first().ok_or(BuildError::TooLarge)?;
        end = end.saturating_add(row.record(ListSet::EMPTY)?.encoded_len());
        out.write_all(&count(end)?.to_le_bytes())?;
    }
    let mut bytes = [0; Record::MAX_ENCODED_LEN];
    for group in groups() {
        let (row, _) = group.first().ok_or(BuildError::TooLarge)?;
        let lists = group.iter().fold(ListSet::EMPTY, |set, (_, list)| {
            set.union(ListSet::only(*list))
        });
        let size = row.record(lists)?.encode(&mut bytes)?;
        out.write_all(bytes.get(..size).ok_or(BuildError::TooLarge)?)?;
    }
    count(end.saturating_add(n.saturating_add(1).saturating_mul(4)))
}

impl From<mfdns_index::ExactError> for BuildError {
    fn from(error: mfdns_index::ExactError) -> Self {
        Self::Invalid(IndexError::Exact(error))
    }
}

#[derive(Default)]
pub(super) struct Palette {
    members: Vec<Masks>,
    numbers: BTreeMap<Masks, u16>,
    last: Option<(Masks, u16)>,
    empty: Option<u16>,
}

impl Palette {
    pub(super) fn len(&self) -> u32 {
        u32::try_from(self.members.len()).unwrap_or(u32::MAX)
    }

    pub(super) fn number(&mut self, masks: Masks) -> Result<u16, BuildError> {
        if masks == Masks::default()
            && let Some(number) = self.empty
        {
            return Ok(number);
        }
        if let Some((last, number)) = self.last
            && last == masks
        {
            return Ok(number);
        }
        let known = if self.members.len() <= 16 {
            self.members
                .iter()
                .position(|m| *m == masks)
                .and_then(|i| u16::try_from(i).ok())
        } else {
            self.numbers.get(&masks).copied()
        };
        let number = if let Some(number) = known {
            number
        } else {
            let number = u16::try_from(self.members.len()).map_err(|_| BuildError::Palette)?;
            self.members.push(masks);
            if number == 16 {
                self.numbers
                    .extend(self.members.iter().copied().zip(0_u16..));
            } else if number > 16 {
                let _: Option<u16> = self.numbers.insert(masks, number);
            }
            number
        };
        if masks == Masks::default() {
            self.empty = Some(number);
        }
        self.last = Some((masks, number));
        Ok(number)
    }
}

/// Number the two halves independently. Only the sparse marked positions
/// need adjusting once the size of the first half is known.
struct Sets {
    plain: Palette,
    marked: Palette,
    positions: Vec<u32>,
    low: Vec<u8>,
    high: Vec<u8>,
}

impl Sets {
    fn new(capacity: usize) -> Self {
        Self {
            plain: Palette::default(),
            marked: Palette::default(),
            positions: Vec::new(),
            low: Vec::with_capacity(capacity),
            high: Vec::new(),
        }
    }

    fn push(&mut self, masks: Masks, exact: bool) -> Result<(), BuildError> {
        let set = if exact {
            self.positions.push(count(self.low.len())?);
            self.marked.number(masks)?
        } else {
            self.plain.number(masks)?
        };
        let [lo, hi] = set.to_le_bytes();
        if hi != 0 && self.high.is_empty() {
            self.high = Vec::with_capacity(self.low.capacity());
            self.high.resize(self.low.len(), 0);
        }
        if self.high.capacity() != 0 {
            self.high.push(hi);
        }
        self.low.push(lo);
        Ok(())
    }

    const fn heap_bytes(&self) -> usize {
        self.low
            .capacity()
            .saturating_add(self.high.capacity())
            .saturating_add(self.positions.capacity().saturating_mul(4))
            .saturating_add(
                self.plain
                    .members
                    .capacity()
                    .saturating_add(self.marked.members.capacity())
                    .saturating_mul(size_of::<Masks>()),
            )
    }

    fn write(mut self, out: &mut impl Write, width: SetWidth) -> Result<(), BuildError> {
        if width == SetWidth::Two {
            self.high.resize(self.low.len(), 0);
        }
        for pos in self.positions {
            let at = usize::try_from(pos).map_err(|_| BuildError::TooLarge)?;
            let lo = self.low.get_mut(at).ok_or(BuildError::TooLarge)?;
            let hi = self.high.get(at).copied().unwrap_or(0);
            let number = u32::from(u16::from_le_bytes([*lo, hi])).saturating_add(self.plain.len());
            let [new_lo, new_hi] = u16::try_from(number)
                .map_err(|_| BuildError::Palette)?
                .to_le_bytes();
            *lo = new_lo;
            if let Some(byte) = self.high.get_mut(at) {
                *byte = new_hi;
            }
        }
        match width {
            SetWidth::Half => {
                let (pairs, tail) = self.low.as_chunks::<2>();
                for &[lo, hi] in pairs {
                    out.write_all(&[lo | (hi << 4)])?;
                }
                out.write_all(tail)?;
            }
            SetWidth::One => out.write_all(&self.low)?,
            SetWidth::Two => {
                for pair in self.low.into_iter().zip(self.high) {
                    out.write_all(&<[u8; 2]>::from(pair))?;
                }
            }
        }
        for masks in self.plain.members.into_iter().chain(self.marked.members) {
            out.write_all(&masks.encode())?;
        }
        Ok(())
    }
}
