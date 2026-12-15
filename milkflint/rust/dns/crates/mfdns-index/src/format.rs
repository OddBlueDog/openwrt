//! The index file's layout: the one place that knows where each byte goes.
//!
//! ```text
//! header    64 B      magic, version, flags, bucket bits, deepest rule,
//!                     counts and section lengths, the hash key
//! buckets   4 B each  2^k + 1 entry numbers: bucket b holds the entries
//!                     from buckets[b] up to buckets[b + 1]
//! rests     5 B each  the 40 bits of the hash after the k that chose the
//!                     bucket, most significant octet first, ascending
//!                     within a bucket
//! sets      4/8/16 b  palette numbers, even entries in the low nibble
//!                     for palettes of 16 or fewer members
//! palette   16 B each two list sets: those blocking strict descendants,
//!                     and those blocking the host itself. Both can be empty.
//!                     Members from exact_split on also mark exact rules.
//! lists     the lists' names, each behind its length
//! exact     an exact-string table (see `exact`)
//! checksum  8 B       SipHash-1-3, under the file's key, of all before it
//! ```
//!
//! Integers are little-endian but for the rests. Sections follow one
//! another with no gaps, in this order; their offsets are worked out from
//! the header's counts, so there is one way to write a given index and a
//! file of any other length is refused.

use core::ops::Range;

use crate::lists::{ListSet, MAX_LISTS};
use crate::siphash::{SipKey, siphash13};
use crate::{IndexError, Walk};

/// The first eight octets of an index file.
const MAGIC: [u8; 8] = *b"MFDNSIDX";

/// The format's version: any change to the layout is another number.
pub const VERSION: u16 = 3;

/// The header's length.
pub const HEADER_LEN: usize = 64;

/// The stored part of an entry's hash, in octets.
pub const REST_LEN: usize = 5;

/// A palette member's length.
pub const MASKS_LEN: usize = 16;

/// The checksum's length.
pub const CHECKSUM_LEN: usize = 8;

/// The most bits that choose a bucket: with the 40 stored, all 64 of the
/// hash.
pub const MAX_BUCKET_BITS: u8 = 24;

/// The most labels a name can have (255 octets on the wire).
const MAX_LABELS: u8 = 127;

/// Flag: the index holds rules for whole top-level names.
const FLAG_FROM_ONE_LABEL: u16 = 1;
/// Flag: a `sets` entry is two octets.
const FLAG_WIDE_SETS: u16 = 2;
/// Flag: two palette numbers per octet.
const FLAG_HALF_SETS: u16 = 4;

/// How wide an entry of the `sets` section is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetWidth {
    /// Four bits: a palette of at most 16 members.
    Half,
    /// One octet: a palette of at most 256 members.
    One,
    /// Two octets: up to 65,536.
    Two,
}

impl SetWidth {
    /// The narrowest width that can number `palette` members, if any can.
    pub const fn for_palette(palette: u32) -> Option<Self> {
        match palette {
            0..=16 => Some(Self::Half),
            17..=0x100 => Some(Self::One),
            0x101..=0x1_0000 => Some(Self::Two),
            _ => None,
        }
    }

    /// Bytes occupied by the complete section, including any padding.
    pub const fn section_len(self, entries: usize) -> Option<usize> {
        match self {
            Self::Half => Some(entries.div_ceil(2)),
            Self::One => Some(entries),
            Self::Two => entries.checked_mul(2),
        }
    }

    /// The most members a palette numbered at this width can have.
    pub(crate) const fn palette_max(self) -> u32 {
        match self {
            Self::Half => 16,
            Self::One => 0x100,
            Self::Two => 0x1_0000,
        }
    }
}

/// The two list sets of a palette member: what an entry says about its
/// name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Masks {
    /// The lists that block strict descendants.
    pub descendants: ListSet,
    /// The lists that block the host itself. A subtree rule sets both bits.
    pub host: ListSet,
}

impl Masks {
    /// The member's 16 octets.
    pub fn encode(self) -> [u8; MASKS_LEN] {
        let mut out = [0_u8; MASKS_LEN];
        let mut writer = Writer {
            out: &mut out,
            at: 0,
        };
        writer.put(&self.descendants.bits().to_le_bytes());
        writer.put(&self.host.bits().to_le_bytes());
        out
    }

    /// Reads a member back.
    pub(crate) fn decode(bytes: &[u8]) -> Option<Self> {
        let mut reader = Reader { bytes };
        let descendants = ListSet::from_bits(reader.u64()?);
        let host = ListSet::from_bits(reader.u64()?);
        Some(Self { descendants, host })
    }
}

/// Where a hash falls in an index of `bucket_bits` bits: its bucket, and
/// the 40 bits kept to tell it from the bucket's other entries.
pub fn place(hash: u64, bucket_bits: u8) -> (u32, [u8; REST_LEN]) {
    let bits = u32::from(bucket_bits.min(MAX_BUCKET_BITS));
    // the top `bits` bits; none of them when there is one bucket
    let bucket = hash.checked_shr(64_u32.saturating_sub(bits)).unwrap_or(0);
    // the 40 after them: drop the bucket's bits off the top, keep five octets
    let [first, second, third, fourth, fifth, ..] = hash.wrapping_shl(bits).to_be_bytes();
    (
        u32::try_from(bucket).unwrap_or(u32::MAX),
        [first, second, third, fourth, fifth],
    )
}

/// The bucket bits for an index of `entries` entries: as many as keep 8 to
/// 15 entries in a bucket on average, so a bucket is about one cache line.
pub fn bucket_bits(entries: u32) -> u8 {
    // the largest k with entries / 2^k >= 8
    let bits = (entries / 8).checked_ilog2().unwrap_or(0);
    u8::try_from(bits)
        .unwrap_or(MAX_BUCKET_BITS)
        .min(MAX_BUCKET_BITS)
}

/// The checksum that ends a file whose bytes up to there are `body`, under
/// the key in its header.
pub fn checksum(key: SipKey, body: &[u8]) -> [u8; CHECKSUM_LEN] {
    siphash13(key, body).to_le_bytes()
}

/// An index file's header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// Where a lookup's walk starts.
    pub walk: Walk,
    /// How wide an entry of `sets` is.
    pub set_width: SetWidth,
    /// The k of the 2^k buckets: 0 to [`MAX_BUCKET_BITS`].
    pub bucket_bits: u8,
    /// Labels in the deepest rule: a lookup never walks further.
    pub deepest: u8,
    /// How many lists the index names: 0 to 64.
    pub lists: u8,
    /// Hash entries including ancestor markers, one per distinct key.
    pub entries: u32,
    /// Unique names with a block rule, including type-restricted names.
    /// This is a display count and never determines lookup bounds.
    pub rules: u32,
    /// Members of the palette.
    pub palette: u32,
    /// Entries numbered from here on may also name an exact record.
    pub exact_split: u32,
    /// Length of the `lists` section in octets.
    pub lists_len: u32,
    /// Length of the `exact` section in octets.
    pub exact_len: u32,
    /// The key of the hash.
    pub key: SipKey,
}

/// Where each section of a file lies, worked out from its header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    /// The bucket table.
    pub buckets: Range<usize>,
    /// The entries' stored hash bits.
    pub rests: Range<usize>,
    /// The entries' palette numbers.
    pub sets: Range<usize>,
    /// The palette.
    pub palette: Range<usize>,
    /// The lists' names.
    pub lists: Range<usize>,
    /// The exact-string table.
    pub exact: Range<usize>,
    /// The checksum; its end is the file's length.
    pub checksum: Range<usize>,
}

impl Header {
    /// The header's 64 octets.
    pub fn encode(&self) -> [u8; HEADER_LEN] {
        let from_one = if self.walk == Walk::FromOneLabel {
            FLAG_FROM_ONE_LABEL
        } else {
            0
        };
        let width = match self.set_width {
            SetWidth::Half => FLAG_HALF_SETS,
            SetWidth::One => 0,
            SetWidth::Two => FLAG_WIDE_SETS,
        };
        let (k0, k1) = self.key.halves();
        let mut out = [0_u8; HEADER_LEN];
        let mut writer = Writer {
            out: &mut out,
            at: 0,
        };
        writer.put(&MAGIC);
        writer.put(&VERSION.to_le_bytes());
        writer.put(&(from_one | width).to_le_bytes());
        writer.put(&[self.bucket_bits, self.deepest, self.lists, 0]);
        writer.put(&self.entries.to_le_bytes());
        writer.put(&self.palette.to_le_bytes());
        writer.put(&self.lists_len.to_le_bytes());
        writer.put(&self.exact_len.to_le_bytes());
        writer.put(&k0.to_le_bytes());
        writer.put(&k1.to_le_bytes());
        writer.put(&self.rules.to_le_bytes());
        writer.put(&self.exact_split.to_le_bytes());
        // the last eight octets are reserved
        out
    }

    /// Reads a header from the start of `file` and checks every field's
    /// range.
    ///
    /// # Errors
    ///
    /// [`IndexError::Short`], [`IndexError::Magic`],
    /// [`IndexError::Version`] or, for a field out of range or a reserved
    /// bit that is set, [`IndexError::Header`].
    pub fn decode(file: &[u8]) -> Result<Self, IndexError> {
        let short = IndexError::Short;
        // once these 64 octets are known to be there, no read below fails
        let mut reader = Reader {
            bytes: file.get(..HEADER_LEN).ok_or(short)?,
        };
        if reader.take::<8>().ok_or(short)? != MAGIC {
            return Err(IndexError::Magic);
        }
        let version = reader.u16().ok_or(short)?;
        if version != VERSION {
            return Err(IndexError::Version(version));
        }
        let flags = reader.u16().ok_or(short)?;
        let [bucket_bits, deepest, lists, reserved] = reader.take::<4>().ok_or(short)?;
        let header = Self {
            walk: if flags & FLAG_FROM_ONE_LABEL == 0 {
                Walk::FromTwoLabels
            } else {
                Walk::FromOneLabel
            },
            set_width: match flags & (FLAG_HALF_SETS | FLAG_WIDE_SETS) {
                0 => SetWidth::One,
                FLAG_HALF_SETS => SetWidth::Half,
                FLAG_WIDE_SETS => SetWidth::Two,
                _ => return Err(IndexError::Header),
            },
            bucket_bits,
            deepest,
            lists,
            entries: reader.u32().ok_or(short)?,
            palette: reader.u32().ok_or(short)?,
            lists_len: reader.u32().ok_or(short)?,
            exact_len: reader.u32().ok_or(short)?,
            key: SipKey::new(reader.u64().ok_or(short)?, reader.u64().ok_or(short)?),
            rules: reader.u32().ok_or(short)?,
            exact_split: reader.u32().ok_or(short)?,
        };
        let spare = reader.take::<8>().ok_or(short)?;
        let in_range = flags & !(FLAG_FROM_ONE_LABEL | FLAG_WIDE_SETS | FLAG_HALF_SETS) == 0
            && reserved == 0
            && spare == [0; 8]
            && header.exact_split <= header.palette
            && bucket_bits <= MAX_BUCKET_BITS
            && deepest <= MAX_LABELS
            && lists <= MAX_LISTS
            && header.palette <= header.set_width.palette_max();
        if in_range {
            Ok(header)
        } else {
            Err(IndexError::Header)
        }
    }

    /// Where each section of the file this header starts lies. `None` if
    /// the lengths do not fit this machine's addresses.
    pub fn layout(&self) -> Option<Layout> {
        let entries = usize::try_from(self.entries).ok()?;
        let buckets_len = 1_usize
            .checked_shl(u32::from(self.bucket_bits))?
            .checked_add(1)?
            .checked_mul(4)?;
        let mut end = HEADER_LEN;
        let mut section = |len: Option<usize>| {
            let start = end;
            end = start.checked_add(len?)?;
            Some(start..end)
        };
        Some(Layout {
            buckets: section(Some(buckets_len))?,
            rests: section(entries.checked_mul(REST_LEN))?,
            sets: section(self.set_width.section_len(entries))?,
            palette: section(usize::try_from(self.palette).ok()?.checked_mul(MASKS_LEN))?,
            lists: section(usize::try_from(self.lists_len).ok())?,
            exact: section(usize::try_from(self.exact_len).ok())?,
            checksum: section(Some(CHECKSUM_LEN))?,
        })
    }
}

/// Fills a fixed array piece by piece.
struct Writer<'b> {
    out: &'b mut [u8],
    at: usize,
}

impl Writer<'_> {
    /// Appends `bytes`. The callers' pieces add up to at most the array
    /// they fill; anything past its end would be left out.
    fn put(&mut self, bytes: &[u8]) {
        let end = self.at.saturating_add(bytes.len());
        if let Some(to) = self.out.get_mut(self.at..end) {
            to.copy_from_slice(bytes);
        }
        self.at = end;
    }
}

/// Reads little-endian fields off the front of a slice.
pub(crate) struct Reader<'a> {
    pub(crate) bytes: &'a [u8],
}

impl Reader<'_> {
    pub(crate) fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (chunk, rest) = self.bytes.split_first_chunk::<N>()?;
        self.bytes = rest;
        Some(*chunk)
    }

    pub(crate) fn u16(&mut self) -> Option<u16> {
        self.take().map(u16::from_le_bytes)
    }

    pub(crate) fn u32(&mut self) -> Option<u32> {
        self.take().map(u32::from_le_bytes)
    }

    pub(crate) fn u64(&mut self) -> Option<u64> {
        self.take().map(u64::from_le_bytes)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn header() -> Header {
        Header {
            walk: Walk::FromTwoLabels,
            set_width: SetWidth::One,
            bucket_bits: 3,
            deepest: 4,
            lists: 2,
            entries: 100,
            rules: 75,
            palette: 5,
            exact_split: 3,
            lists_len: 11,
            exact_len: 8,
            key: SipKey::new(0x0807_0605_0403_0201, 0x100f_0e0d_0c0b_0a09),
        }
    }

    #[test]
    fn the_header_octet_by_octet() {
        let wide = Header {
            walk: Walk::FromOneLabel,
            set_width: SetWidth::Two,
            ..header()
        };
        let mut expected = [0_u8; HEADER_LEN];
        expected[..8].copy_from_slice(b"MFDNSIDX");
        expected[8..12].copy_from_slice(&[3, 0, 3, 0]);
        expected[12..16].copy_from_slice(&[3, 4, 2, 0]);
        expected[16..20].copy_from_slice(&[100, 0, 0, 0]);
        expected[20..24].copy_from_slice(&[5, 0, 0, 0]);
        expected[24..28].copy_from_slice(&[11, 0, 0, 0]);
        expected[28..32].copy_from_slice(&[8, 0, 0, 0]);
        expected[32..48].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]);
        expected[48..52].copy_from_slice(&75_u32.to_le_bytes());
        expected[52..56].copy_from_slice(&3_u32.to_le_bytes());
        assert_eq!(wide.encode(), expected);
        expected[10] = 0;
        assert_eq!(header().encode(), expected);
    }

    #[test]
    fn a_header_reads_back() {
        for walk in [Walk::FromTwoLabels, Walk::FromOneLabel] {
            for set_width in [SetWidth::Half, SetWidth::One, SetWidth::Two] {
                let written = Header {
                    walk,
                    set_width,
                    ..header()
                };
                assert_eq!(Header::decode(&written.encode()), Ok(written));
            }
        }
        // what follows the header is not its business
        let longer = [header().encode().as_slice(), &[0xFF; 9]].concat();
        assert_eq!(Header::decode(&longer), Ok(header()));
    }

    #[test]
    fn what_is_not_a_header() {
        let good = header().encode();
        let with = |at: usize, value: u8| {
            let mut bytes = good;
            bytes[at] = value;
            bytes
        };
        assert_eq!(Header::decode(&good[..63]), Err(IndexError::Short));
        assert_eq!(Header::decode(&[]), Err(IndexError::Short));
        assert_eq!(Header::decode(&with(0, b'm')), Err(IndexError::Magic));
        assert_eq!(Header::decode(&with(7, b'Y')), Err(IndexError::Magic));
        assert_eq!(Header::decode(&with(8, 1)), Err(IndexError::Version(1)));
        assert_eq!(Header::decode(&with(9, 1)), Err(IndexError::Version(259)));
        // a flag nobody defined, in either octet; a reserved octet; spare room
        for (at, value) in [
            (10, 6),
            (10, 8),
            (10, 0x80),
            (11, 1),
            (15, 1),
            (52, 6),
            (56, 1),
            (63, 0x80),
        ] {
            assert_eq!(
                Header::decode(&with(at, value)),
                Err(IndexError::Header),
                "{at}"
            );
        }
        // one past each field's range, and the last value inside it
        assert_eq!(Header::decode(&with(12, 25)), Err(IndexError::Header));
        assert!(Header::decode(&with(12, 24)).is_ok());
        assert_eq!(Header::decode(&with(13, 128)), Err(IndexError::Header));
        assert!(Header::decode(&with(13, 127)).is_ok());
        assert_eq!(Header::decode(&with(14, 65)), Err(IndexError::Header));
        assert!(Header::decode(&with(14, 64)).is_ok());
    }

    #[test]
    fn the_palette_fits_the_width_of_its_numbers() {
        let with_palette = |set_width, palette| {
            Header {
                set_width,
                palette,
                ..header()
            }
            .encode()
        };
        assert!(Header::decode(&with_palette(SetWidth::One, 256)).is_ok());
        assert_eq!(
            Header::decode(&with_palette(SetWidth::One, 257)),
            Err(IndexError::Header)
        );
        assert!(Header::decode(&with_palette(SetWidth::Two, 65_536)).is_ok());
        assert_eq!(
            Header::decode(&with_palette(SetWidth::Two, 65_537)),
            Err(IndexError::Header)
        );
        for count in [0, 1, 16] {
            assert_eq!(SetWidth::for_palette(count), Some(SetWidth::Half));
        }
        assert_eq!(SetWidth::for_palette(17), Some(SetWidth::One));
        assert_eq!(
            Header::decode(&with_palette(SetWidth::Half, 17)),
            Err(IndexError::Header)
        );
        assert_eq!(SetWidth::for_palette(256), Some(SetWidth::One));
        assert_eq!(SetWidth::for_palette(257), Some(SetWidth::Two));
        assert_eq!(SetWidth::for_palette(65_536), Some(SetWidth::Two));
        assert_eq!(SetWidth::for_palette(65_537), None);
        assert_eq!(SetWidth::Half.section_len(3), Some(2));
        assert_eq!(SetWidth::Half.section_len(4), Some(2));
        assert_eq!(SetWidth::Two.section_len(usize::MAX), None);
    }

    #[test]
    fn sections_follow_one_another() {
        let layout = header().layout().unwrap();
        // 2^3 + 1 bucket numbers, 100 entries of 5 + 1, 5 palette members
        assert_eq!(layout.buckets, 64..100);
        assert_eq!(layout.rests, 100..600);
        assert_eq!(layout.sets, 600..700);
        assert_eq!(layout.palette, 700..780);
        assert_eq!(layout.lists, 780..791);
        assert_eq!(layout.exact, 791..799);
        assert_eq!(layout.checksum, 799..807);
        let wide = Header {
            set_width: SetWidth::Two,
            ..header()
        }
        .layout()
        .unwrap();
        assert_eq!(wide.sets, 600..800);
        assert_eq!(wide.checksum.end, 907);
        let one_bucket = Header {
            bucket_bits: 0,
            ..header()
        }
        .layout()
        .unwrap();
        assert_eq!(one_bucket.buckets, 64..72);
    }

    /// The budget: 6 B an entry and 4 B a bucket,
    /// on top of what does not grow with the rules.
    #[test]
    fn six_octets_an_entry_and_four_a_bucket() {
        let sized = |entries: u32, bucket_bits: u8| {
            Header {
                bucket_bits,
                entries,
                ..header()
            }
            .layout()
            .unwrap()
            .checksum
            .end
        };
        let fixed = sized(0, 0);
        assert_eq!(sized(1000, 0) - fixed, 6 * 1000);
        assert_eq!(sized(1000, 7) - sized(1000, 0), 4 * ((1 << 7) - 1));
        assert_eq!(
            sized(526_000, 16) - fixed,
            6 * 526_000 + 4 * ((1 << 16) - 1)
        );
    }

    #[test]
    fn a_hash_splits_into_a_bucket_and_forty_bits() {
        let hash = 0x0123_4567_89AB_CDEF;
        assert_eq!(place(hash, 0), (0, [0x01, 0x23, 0x45, 0x67, 0x89]));
        assert_eq!(place(hash, 4), (0x0, [0x12, 0x34, 0x56, 0x78, 0x9A]));
        assert_eq!(place(hash, 8), (0x01, [0x23, 0x45, 0x67, 0x89, 0xAB]));
        assert_eq!(place(hash, 16), (0x0123, [0x45, 0x67, 0x89, 0xAB, 0xCD]));
        assert_eq!(place(hash, 24), (0x01_2345, [0x67, 0x89, 0xAB, 0xCD, 0xEF]));
        assert_eq!(place(u64::MAX, 24), (0xFF_FFFF, [0xFF; 5]));
        assert_eq!(place(u64::MAX, 1), (1, [0xFF; 5]));
        // more bits than there can be are taken as the most there can be
        assert_eq!(place(hash, 200), place(hash, 24));
    }

    #[test]
    fn buckets_hold_eight_to_fifteen_entries() {
        assert_eq!(bucket_bits(0), 0);
        assert_eq!(bucket_bits(15), 0);
        assert_eq!(bucket_bits(16), 1);
        assert_eq!(bucket_bits(31), 1);
        assert_eq!(bucket_bits(32), 2);
        // the selections it is sized for: 117k, 526k, 1.13M and 1.53M entries
        assert_eq!(bucket_bits(117_000), 13);
        assert_eq!(bucket_bits(526_000), 16);
        assert_eq!(bucket_bits(1_130_000), 17);
        assert_eq!(bucket_bits(1_530_000), 17);
        assert_eq!(bucket_bits(u32::MAX), 24);
    }

    #[test]
    fn a_palette_member_reads_back() {
        let masks = Masks {
            descendants: ListSet::from_bits(0x0102),
            host: ListSet::from_bits(1 << 63),
        };
        let encoded = masks.encode();
        assert_eq!(encoded, [2, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x80]);
        assert_eq!(Masks::decode(&encoded), Some(masks));
        assert_eq!(Masks::decode(&encoded[..15]), None);
        assert_eq!(Masks::default().encode(), [0; 16]);
    }

    #[test]
    fn a_piece_that_would_overrun_is_left_out() {
        let mut out = [0_u8; 4];
        let mut writer = Writer {
            out: &mut out,
            at: 0,
        };
        writer.put(&[1, 2]);
        writer.put(&[3, 4, 5]);
        writer.put(&[6]);
        assert_eq!(out, [1, 2, 0, 0]);
    }

    #[test]
    fn the_checksum_is_the_keyed_hash_of_what_comes_before() {
        let key = SipKey::new(1, 2);
        assert_eq!(
            checksum(key, b"body"),
            siphash13(key, b"body").to_le_bytes()
        );
        assert_ne!(checksum(key, b"body"), checksum(SipKey::new(1, 3), b"body"));
    }

    proptest! {
        #[test]
        fn entries_fill_buckets_eight_to_fifteen_deep(entries in 16_u32..100_000_000) {
            let bits = bucket_bits(entries);
            let per_bucket = entries >> bits;
            prop_assert!((8..16).contains(&per_bucket), "{entries} in 2^{bits}");
        }

        #[test]
        fn the_bucket_and_the_rest_are_the_top_of_the_hash(hash in any::<u64>(), bits in 0_u8..=24) {
            let (bucket, [first, second, third, fourth, fifth]) = place(hash, bits);
            let stored = u64::from_be_bytes([0, 0, 0, first, second, third, fourth, fifth]);
            // put back together they are the hash's first bits + 40 bits
            let together = (u64::from(bucket) << 40) | stored;
            let unused = u32::from(24_u8.saturating_sub(bits));
            prop_assert_eq!(together, hash.wrapping_shr(unused));
        }
    }
}
