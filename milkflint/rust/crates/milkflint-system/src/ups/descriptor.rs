//! HID report descriptors, as far as reading numbers out of reports needs.
//!
//! A descriptor is a list of small items that build up a state (the usage
//! page, the size of the next fields, their range and unit) and, at each
//! Input or Feature item, lay fields out in a report with it. [`fields`]
//! gives every such field: which report it's in, where its bits are, what it
//! means ([`Usage`]) and what it's part of. The bytes come from whatever is
//! plugged in, so nothing here trusts them: a descriptor that breaks off,
//! or asks for more than [`MAX_FIELDS`], gives the fields read until then.

use milkflint_sys::hidraw::Kind;

/// More fields than any UPS has (the largest seen have about 200).
pub const MAX_FIELDS: usize = 1024;
/// Usages named for one item, and states kept by Push: past what's real.
const MAX_DEPTH: usize = 64;

/// What a field means: its page in the high half, its number on it in the
/// low half (`0x0085_0066`: the Battery System page's Remaining Capacity).
pub type Usage = u32;

/// A number in a report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// Which report it's in.
    pub kind: Kind,
    /// That report's number, 0 when the device doesn't number them.
    pub report: u8,
    /// Its first bit, after the report's number.
    pub offset: usize,
    /// How many bits it has (1 to 32).
    pub bits: usize,
    /// What it means.
    pub usage: Usage,
    /// The collections it's in, the outermost first.
    pub path: Vec<Usage>,
    /// Whether it can be below zero.
    pub signed: bool,
    /// The power of ten its number is multiplied by.
    pub exponent: i32,
    /// The descriptor's code for its unit, 0 for none.
    pub unit: u32,
}

impl Field {
    /// Its number in `payload` (a report without its number). Bytes the
    /// report leaves off its end count as zeros, as the kernel reads one
    /// shorter than announced (APC's Back-UPS sends such).
    pub fn value(&self, payload: &[u8]) -> i64 {
        let raw = (0..self.bits).fold(0i64, |value, bit| {
            let at = self.offset.saturating_add(bit);
            let byte = payload.get(at / 8).copied().unwrap_or(0);
            let set = i64::from(byte >> (at % 8) & 1);
            value | set << bit
        });
        let top = 1i64 << self.bits.saturating_sub(1);
        if self.signed && raw & top != 0 {
            raw.saturating_sub(top.saturating_mul(2))
        } else {
            raw
        }
    }
}

/// How long a report's payload has to be for all of `fields` in it.
pub fn payload_len<'a>(
    fields: impl IntoIterator<Item = &'a Field>,
    kind: Kind,
    report: u8,
) -> usize {
    fields
        .into_iter()
        .filter(|f| f.kind == kind && f.report == report)
        .map(|f| f.offset.saturating_add(f.bits).div_ceil(8))
        .max()
        .unwrap_or(0)
}

/// The items that hold until changed (Push keeps a copy, Pop brings it back).
#[derive(Debug, Clone, Copy, Default)]
struct Globals {
    page: u16,
    signed: bool,
    exponent: i32,
    unit: u32,
    bits: u32,
    count: u32,
    report: u8,
}

/// One item: its kind and tag (the prefix without its size), its data as
/// read without and with a sign, and how many bytes that was.
struct Item {
    tag: u8,
    data: u32,
    signed: i32,
    size: usize,
}

/// The item at the start of `bytes`, and what follows it.
fn item(bytes: &[u8]) -> Option<(Item, &[u8])> {
    let (&prefix, rest) = bytes.split_first()?;
    if prefix == 0xfe {
        // a long item: its size, its tag, its data; none is defined
        let (&size, _) = rest.split_first()?;
        let skipped = Item {
            tag: 0xfc,
            data: 0,
            signed: 0,
            size: 0,
        };
        return Some((skipped, rest.get(usize::from(size).saturating_add(2)..)?));
    }
    let size = match prefix & 3 {
        3 => 4,
        n => usize::from(n),
    };
    let (data, rest) = rest.split_at_checked(size)?;
    let mut le = [0; 4];
    le.iter_mut().zip(data).for_each(|(to, from)| *to = *from);
    let unsigned = u32::from_le_bytes(le);
    let signed = match data {
        [a] => i32::from(i8::from_le_bytes([*a])),
        [a, b] => i32::from(i16::from_le_bytes([*a, *b])),
        _ => i32::from_le_bytes(le),
    };
    Some((
        Item {
            tag: prefix & 0xfc,
            data: unsigned,
            signed,
            size,
        },
        rest,
    ))
}

/// The usages named since the last main item.
#[derive(Debug, Default)]
struct Locals {
    /// Each with whether it named its page itself.
    usages: Vec<(Usage, bool)>,
    min: Option<Usage>,
    /// A Usage Page came after the last usage: it's theirs (the
    /// specification has the last one before the main item count).
    page_after: bool,
}

/// A usage as its item names it: with its page (four bytes), or on `page`.
fn with_page(page: u16, item: &Item) -> (Usage, bool) {
    if item.size == 4 {
        (item.data, true)
    } else {
        (on_page(page, item.data), false)
    }
}

/// The usage numbered `usage`'s low half on `page`.
fn on_page(page: u16, usage: Usage) -> Usage {
    u32::from(page) << 16 | usage & 0xffff
}

impl Locals {
    fn add(&mut self, usage: (Usage, bool)) {
        if self.usages.len() < MAX_DEPTH {
            self.usages.push(usage);
        }
        self.page_after = false;
    }

    fn add_range(&mut self, max: Usage) {
        if let Some(min) = self.min.take() {
            (min..=max)
                .take(MAX_DEPTH)
                .for_each(|u| self.add((u, true)));
        }
    }

    /// The usages for a main item, and none left for the next.
    fn take(&mut self, page: u16) -> Vec<Usage> {
        let after = self.page_after;
        std::mem::take(self)
            .usages
            .into_iter()
            .map(|(u, own)| if after && !own { on_page(page, u) } else { u })
            .collect()
    }
}

/// The fields of `descriptor`'s Input and Feature reports, in its order.
pub fn fields(descriptor: &[u8]) -> Vec<Field> {
    let mut out = Vec::new();
    let mut globals = Globals::default();
    let mut kept: Vec<Globals> = Vec::new();
    let mut locals = Locals::default();
    let mut path: Vec<Usage> = Vec::new();
    // how far each report is laid out, by its kind and number
    let mut ends: std::collections::BTreeMap<(Kind, u8), usize> = std::collections::BTreeMap::new();
    let mut rest = descriptor;
    while let Some((i, next)) = item(rest) {
        rest = next;
        match i.tag {
            // global: usage page, logical minimum, unit exponent, unit,
            // report size, number and count, push, pop
            0x04 => {
                globals.page = u16::try_from(i.data).unwrap_or(0);
                locals.page_after = !locals.usages.is_empty();
            }
            0x14 => globals.signed = i.signed < 0,
            0x54 => globals.exponent = exponent(&i),
            0x64 => globals.unit = i.data,
            0x74 => globals.bits = i.data,
            0x84 => globals.report = u8::try_from(i.data).unwrap_or(0),
            0x94 => globals.count = i.data,
            0xa4 if kept.len() < MAX_DEPTH => kept.push(globals),
            0xb4 => globals = kept.pop().unwrap_or(globals),
            // local: usage, usage minimum, usage maximum
            0x08 => locals.add(with_page(globals.page, &i)),
            0x18 => locals.min = Some(with_page(globals.page, &i).0),
            0x28 => locals.add_range(with_page(globals.page, &i).0),
            // collection, end collection
            0xa0 => {
                let usage = locals.take(globals.page).first().copied().unwrap_or(0);
                if path.len() < MAX_DEPTH {
                    path.push(usage);
                }
            }
            0xc0 => {
                let _: Option<Usage> = path.pop();
                locals = Locals::default();
            }
            0x80 | 0xb0 => {
                let kind = if i.tag == 0x80 {
                    Kind::Input
                } else {
                    Kind::Feature
                };
                let usages = locals.take(globals.page);
                let end = ends.entry((kind, globals.report)).or_default();
                let start = *end;
                let (bits, count) = (to_usize(globals.bits), to_usize(globals.count));
                *end = start.saturating_add(bits.saturating_mul(count));
                // constant: padding; an array: usages by number (keys), not
                // values; and nothing a UPS measures has more than 32 bits
                if i.data & 1 != 0 || i.data & 2 == 0 || !(1..=32).contains(&bits) {
                    continue;
                }
                for n in 0..count.min(MAX_FIELDS.saturating_sub(out.len())) {
                    // fewer usages than fields: the last one goes on
                    let Some(&usage) = usages.get(n).or_else(|| usages.last()) else {
                        break;
                    };
                    out.push(Field {
                        kind,
                        report: globals.report,
                        offset: start.saturating_add(n.saturating_mul(bits)),
                        bits,
                        usage,
                        path: path.clone(),
                        signed: globals.signed,
                        exponent: globals.exponent,
                        unit: globals.unit,
                    });
                }
            }
            // an output report ends the usages named for it too
            0x90 => locals = Locals::default(),
            _ => {}
        }
    }
    out
}

fn to_usize(n: u32) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// A unit's exponent: four bits with a sign (`0x0d`: -3), though some
/// devices write it as a whole signed byte (`0xfd`).
fn exponent(i: &Item) -> i32 {
    match i.data {
        n @ 0..=7 => i32::try_from(n).unwrap_or(0),
        n @ 8..=15 => i32::try_from(n).unwrap_or(0).saturating_sub(16),
        _ => i.signed,
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "tests"
)]
mod tests {
    use super::*;

    /// The Battery System page's flags in report 22 as APC's Back-UPS
    /// declares them: nine bits, and 23 of padding (patch 0155's UPS).
    const APC_STATUS: &[u8] = &[
        0x05, 0x84, 0x09, 0x04, 0xa1, 0x01, 0x05, 0x85, 0x85, 0x16, 0x09, 0x44, 0x09, 0x45, 0x09,
        0xd0, 0x09, 0xd1, 0x09, 0x42, 0x09, 0x43, 0x09, 0x4b, 0x09, 0x46, 0x09, 0x47, 0x15, 0x00,
        0x25, 0x01, 0x75, 0x01, 0x95, 0x09, 0x81, 0x02, 0x95, 0x17, 0x81, 0x03, 0xc0,
    ];

    #[test]
    fn a_back_ups_flags() {
        let f = fields(APC_STATUS);
        assert_eq!(f.len(), 9, "the padding is no field");
        let at = |usage: Usage| f.iter().find(|f| f.usage == usage).unwrap();
        assert_eq!(at(0x0085_0045).offset, 1);
        assert_eq!(at(0x0085_00d0).offset, 2);
        assert_eq!(at(0x0085_0047).offset, 8);
        assert!(f.iter().all(|f| f.report == 0x16
            && f.kind == Kind::Input
            && f.bits == 1
            && f.path == [0x0084_0004]));
        // on the mains: charging off, AC and battery present
        let mains = [0x0c, 0x01];
        assert_eq!(at(0x0085_0045).value(&mains), 0);
        assert_eq!(at(0x0085_00d0).value(&mains), 1);
        assert_eq!(at(0x0085_0047).value(&mains), 1);
        // the same report cut short: what's missing is zero
        assert_eq!(at(0x0085_0047).value(&mains[..1]), 0);
        assert_eq!(payload_len(&f, Kind::Input, 0x16), 2);
        assert_eq!(payload_len(&f, Kind::Feature, 0x16), 0);
    }

    #[test]
    fn collections_units_and_two_reports() {
        let f = fields(&[
            0x05, 0x84, 0x09, 0x04, 0xa1, 0x01, // UPS
            0x09, 0x1a, 0xa1, 0x00, // Input
            0x85, 0x01, 0x75, 0x10, 0x95, 0x01, 0x15, 0x00, //
            0x55, 0x06, 0x67, 0x21, 0xd1, 0xf0, 0x00, // volts, tenths
            0x09, 0x30, 0xb1, 0x02, // Voltage, a feature
            0xc0, 0x09, 0x24, 0xa1, 0x00, // Power Summary
            0x55, 0x00, 0x65, 0x00, 0x75, 0x08, 0x85, 0x02, //
            0x0b, 0x66, 0x00, 0x85, 0x00, // Remaining Capacity, its page with it
            0xb1, 0x02, 0x09, 0x35, 0x81, 0x02, // Percent Load, an input
            0xc0, 0xc0,
        ]);
        assert_eq!(f.len(), 3);
        assert_eq!(f[0].usage, 0x0084_0030);
        assert_eq!(f[0].path, [0x0084_0004, 0x0084_001a]);
        assert_eq!((f[0].exponent, f[0].unit), (6, 0x00f0_d121));
        assert_eq!(f[0].value(&[0xfe, 0x08]), 2302);
        assert_eq!(f[1].usage, 0x0085_0066);
        assert_eq!(f[1].path, [0x0084_0004, 0x0084_0024]);
        assert_eq!((f[1].kind, f[1].report, f[1].offset), (Kind::Feature, 2, 0));
        // each kind of report is laid out by itself
        assert_eq!((f[2].kind, f[2].report, f[2].offset), (Kind::Input, 2, 0));
    }

    #[test]
    fn signs_exponents_ranges_and_push() {
        let f = fields(&[
            0x05, 0x84, 0x15, 0x81, 0x55, 0x0d, 0x75, 0x08, 0x95, 0x03, // -127, 10^-3
            0xa4, // push
            0x19, 0x30, 0x29, 0x31, 0xb1, 0x02, // Voltage to Current, three fields
            0x15, 0x00, 0x55, 0xfe, 0x95, 0x01, 0x09, 0x36, 0xb1, 0x02, //
            0xb4, 0x95, 0x01, 0x09, 0x36, 0xb1, 0x02,
        ]);
        let usages: Vec<Usage> = f.iter().map(|f| f.usage).collect();
        assert_eq!(
            usages,
            [
                0x0084_0030,
                0x0084_0031,
                0x0084_0031,
                0x0084_0036,
                0x0084_0036
            ],
            "the last usage goes on"
        );
        assert_eq!(f[0].value(&[0xff]), -1);
        assert_eq!(f[0].exponent, -3);
        assert_eq!((f[3].exponent, f[3].signed), (-2, false));
        assert_eq!(f[3].value(&[0, 0, 0, 0xff]), 255);
        assert_eq!(
            (f[4].exponent, f[4].signed, f[4].offset),
            (-3, true, 32),
            "pop"
        );
    }

    #[test]
    fn a_page_named_after_its_usages() {
        let f = fields(&[
            0x05, 0x01, 0x09, 0x66, 0x05, 0x85, 0x75, 0x08, 0x95, 0x01, 0xb1, 0x02, //
            0x09, 0x68, 0xb1, 0x02,
        ]);
        assert_eq!(f[0].usage, 0x0085_0066);
        assert_eq!(f[1].usage, 0x0085_0068);
    }

    #[test]
    fn nothing_bad_from_a_bad_descriptor() {
        // every beginning of a good one
        for n in 0..APC_STATUS.len() {
            assert!(fields(&APC_STATUS[..n]).len() <= 9);
        }
        // four thousand million one-bit fields; 64-bit ones; no usage;
        // more ends than collections; a long item, and one that breaks off
        let many = [
            0x05, 0x84, 0x09, 0x30, 0x75, 0x01, 0x97, 0xff, 0xff, 0xff, 0xff, 0xb1, 0x02,
        ];
        assert_eq!(fields(&many).len(), MAX_FIELDS);
        assert_eq!(
            fields(&[0x09, 0x30, 0x75, 0x40, 0x95, 0x01, 0xb1, 0x02]),
            []
        );
        assert_eq!(fields(&[0x75, 0x08, 0x95, 0x01, 0xb1, 0x02]), []);
        assert_eq!(fields(&[0xc0, 0xc0, 0xb4]), []);
        assert_eq!(fields(&[0xfe, 0x02, 0x00, 0x01, 0x02, 0xc0]), []);
        assert_eq!(fields(&[0xfe, 0xff, 0x00]), []);
        assert_eq!(fields(&[0xfe]), []);
        // a usage maximum without its minimum, and more usages and
        // collections than are kept
        let mut deep = vec![0x05, 0x84, 0x29, 0x31];
        deep.extend([0x09, 0x30].repeat(MAX_DEPTH + 1));
        deep.extend([0xa1, 0x00].repeat(MAX_DEPTH + 1));
        deep.extend([0x09, 0x30, 0x75, 0x08, 0x95, 0x01, 0xb1, 0x02]);
        assert_eq!(fields(&deep)[0].path.len(), MAX_DEPTH);
    }

    #[test]
    fn an_output_reports_usages_are_its_own() {
        // a usage named for what's written to the UPS, then a feature's
        let f = fields(&[
            0x05, 0x84, 0x75, 0x08, 0x95, 0x01, 0x09, 0x57, 0x91, 0x02, 0x09, 0x30, 0xb1, 0x02,
        ]);
        assert_eq!((f.len(), f[0].usage, f[0].offset), (1, 0x0084_0030, 0));
    }

    #[test]
    fn whole_words() {
        let mut f = fields(&[
            0x05, 0x84, 0x15, 0x00, 0x09, 0x30, 0x75, 0x20, 0x95, 0x01, 0xb1, 0x02,
        ]);
        assert_eq!(f[0].value(&[0xff; 4]), i64::from(u32::MAX));
        f[0].signed = true;
        assert_eq!(f[0].value(&[0xff; 4]), -1);
        assert_eq!(f[0].value(&[0, 0, 0, 0x80]), i64::from(i32::MIN));
    }
}
