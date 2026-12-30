//! The UPS feature's rules, without I/O: which HID devices are UPSes, what
//! their numbers mean, and what a power cut leads to and when.

use std::collections::BTreeSet;
use std::time::Duration;

use milkflint_sys::hidraw::{Device, Kind};
use milkflint_sys::uci::Package;

use super::descriptor::{self, Field, Usage};
use super::wire::Raw;

/// The Power Device page's UPS: the collection everything of a UPS is in.
const UPS: Usage = 0x0084_0004;
/// Its collections of what goes in and what comes out.
const INPUT: Usage = 0x0084_001a;
const OUTPUT: Usage = 0x0084_001c;

/// What a field says, of what's read here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum What {
    Mains,
    Charging,
    Discharging,
    /// One of the flags that each mean the battery is nearly empty.
    Low,
    Replace,
    Overload,
    Charge,
    Runtime,
    Load,
    NominalWatts,
    Volts,
}

/// What a usage of the Power Device page (0x84) or the Battery System page
/// (0x85) says; `None` for one that isn't read.
const fn what(usage: Usage) -> Option<What> {
    Some(match usage {
        0x0085_00d0 => What::Mains,
        0x0085_0044 => What::Charging,
        0x0085_0045 => What::Discharging,
        // below its capacity limit, past its time limit, about to switch off
        0x0085_0042 | 0x0085_0043 | 0x0084_0069 => What::Low,
        0x0085_004b => What::Replace,
        0x0084_0065 => What::Overload,
        0x0085_0066 => What::Charge,
        0x0085_0068 => What::Runtime,
        0x0084_0035 => What::Load,
        0x0084_0044 => What::NominalWatts,
        0x0084_0030 => What::Volts,
        _ => return None,
    })
}

/// UPSes with USB's HID in name only (Megatec's Q1 protocol through a
/// serial chip): they describe no reading, so there's nothing to show but
/// that. As NUT's `nutdrv_qx` lists them.
const NOT_HID_POWER: [(u16, u16); 4] = [
    (0x0665, 0x5161),
    (0x05b8, 0x0000),
    (0x0001, 0x0000),
    (0xffff, 0x0000),
];

/// What a HID device is to this feature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// A UPS that describes its readings: these fields.
    Ups(Vec<Field>),
    /// A UPS that speaks a protocol of its own.
    Unsupported,
}

/// Whether `device` is a UPS; `None` for a keyboard, a drive's button…
pub fn found(device: &Device) -> Option<Found> {
    let fields: Vec<Field> = descriptor::fields(&device.descriptor)
        .into_iter()
        .filter(|f| f.path.contains(&UPS))
        .collect();
    if !fields.is_empty() {
        return Some(Found::Ups(fields));
    }
    NOT_HID_POWER
        .contains(&(device.vendor, device.product))
        .then_some(Found::Unsupported)
}

/// What a UPS says of itself now; `None` for what it doesn't.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reading {
    /// The mains are there.
    pub mains: Option<bool>,
    pub charging: Option<bool>,
    pub discharging: Option<bool>,
    /// The UPS itself calls its battery low, or is about to switch off.
    pub low: bool,
    pub replace: bool,
    pub overload: bool,
    /// Percent.
    pub charge: Option<u8>,
    /// Seconds left on battery.
    pub runtime: Option<u32>,
    /// Percent of what it can carry (over 100 when overloaded).
    pub load: Option<u16>,
    /// What it can carry, in watts.
    pub nominal_watts: Option<u32>,
    /// Tenths of a volt.
    pub input_volts: Option<u32>,
    /// Tenths of a volt.
    pub battery_volts: Option<u32>,
}

impl Reading {
    /// Whether what's plugged in runs from the battery. A self-test
    /// discharges it with the mains there, so the mains decide when the UPS
    /// says how they are.
    pub fn on_battery(&self) -> bool {
        self.mains
            .map_or_else(|| self.discharging == Some(true), |mains| !mains)
    }

    /// Whether it says what it runs from at all: before its flags are read
    /// (it started again, or doesn't answer), nothing is known either way.
    pub const fn knows_power(&self) -> bool {
        self.mains.is_some() || self.discharging.is_some()
    }

    /// What's drawn now, in watts.
    pub fn watts(&self) -> Option<u32> {
        let load = u32::from(self.load?);
        Some(self.nominal_watts?.saturating_mul(load) / 100)
    }

    /// Whether its battery is low by `limits`, or the UPS says so.
    pub fn is_low(&self, limits: &Settings) -> bool {
        // a UPS that hasn't worked out the time left yet says 0
        let runtime = self.runtime.filter(|s| *s > 0);
        self.low
            || self.charge.is_some_and(|c| c <= limits.percent)
            || runtime.is_some_and(|s| s <= u32::from(limits.minutes).saturating_mul(60))
    }

    /// Takes `field`'s number, `raw`, as `what` it says.
    fn take(&mut self, what: What, field: &Field, raw: i64) {
        let on = raw != 0;
        match what {
            What::Mains => self.mains = Some(on),
            What::Charging => self.charging = Some(on),
            What::Discharging => self.discharging = Some(on),
            // several fields together: see `Gauge::take`
            What::Low => {}
            What::Replace => self.replace = on,
            What::Overload => self.overload = on,
            What::Charge => self.charge = u8::try_from(raw).ok().filter(|c| *c <= 100),
            // all ones: not known
            What::Runtime => {
                self.runtime = u32::try_from(raw)
                    .ok()
                    .filter(|_| raw != all_ones(field.bits));
            }
            What::Load => self.load = u16::try_from(raw).ok().filter(|l| *l <= 300),
            What::NominalWatts => {
                self.nominal_watts = scaled(field, raw, 0).filter(|w| (1..=20_000).contains(w));
            }
            What::Volts => self.take_volts(field, raw),
        }
    }

    fn take_volts(&mut self, field: &Field, raw: i64) {
        let volts = scaled(field, raw, 1).filter(|v| *v <= 5000);
        if field.path.contains(&INPUT) {
            self.input_volts = volts;
        } else if !field.path.contains(&OUTPUT) {
            self.battery_volts = volts;
        }
    }
}

const fn all_ones(bits: usize) -> i64 {
    (1i64 << bits).saturating_sub(1)
}

/// `raw` in volts or watts, times ten to the `digits`. The units are the
/// CGS system's, where a volt and a watt are ten million: a UPS that names
/// its unit has that in the exponent.
fn scaled(field: &Field, raw: i64, digits: i32) -> Option<u32> {
    let unit = if field.unit == 0 { 0 } else { 7 };
    let power = field.exponent.saturating_sub(unit).saturating_add(digits);
    let ten = 10i64.checked_pow(power.unsigned_abs())?;
    let value = if power < 0 {
        raw.checked_div(ten)?
    } else {
        raw.checked_mul(ten)?
    };
    u32::try_from(value).ok()
}

/// A number a UPS gives, and what it last was.
#[derive(Debug, Clone)]
struct Channel {
    field: Field,
    /// What it says, when it's something read here.
    what: Option<What>,
    raw: Option<i64>,
}

/// A UPS's numbers and what they last said.
#[derive(Debug, Clone)]
pub struct Gauge {
    channels: Vec<Channel>,
    /// Whether it numbers its reports.
    numbered: bool,
    reading: Reading,
}

impl Gauge {
    pub fn new(fields: Vec<Field>) -> Self {
        Self {
            numbered: fields.iter().any(|f| f.report != 0),
            channels: fields
                .into_iter()
                .map(|field| Channel {
                    what: what(field.usage),
                    field,
                    raw: None,
                })
                .collect(),
            reading: Reading::default(),
        }
    }

    pub const fn reading(&self) -> &Reading {
        &self.reading
    }

    /// The reports to ask for, those with something read here in them, each
    /// with its length.
    pub fn reports(&self, kind: Kind) -> Vec<(u8, usize)> {
        let ids: BTreeSet<u8> = self
            .channels
            .iter()
            .filter(|c| c.what.is_some() && c.field.kind == kind)
            .map(|c| c.field.report)
            .collect();
        let fields = || self.channels.iter().map(|c| &c.field);
        ids.into_iter()
            .map(|id| (id, descriptor::payload_len(fields(), kind, id)))
            .collect()
    }

    /// Takes the numbers from a report that was asked for (its number is
    /// always first).
    pub fn asked(&mut self, kind: Kind, report: &[u8]) {
        if let Some((&id, payload)) = report.split_first() {
            self.take(kind, id, payload);
        }
    }

    /// Takes the numbers from a report the UPS sent by itself: its number
    /// is first only when the UPS numbers them.
    pub fn sent(&mut self, report: &[u8]) {
        if self.numbered {
            self.asked(Kind::Input, report);
        } else {
            self.take(Kind::Input, 0, report);
        }
    }

    fn take(&mut self, kind: Kind, id: u8, payload: &[u8]) {
        for c in &mut self.channels {
            if c.field.kind != kind || c.field.report != id {
                continue;
            }
            let raw = c.field.value(payload);
            c.raw = Some(raw);
            if let Some(what) = c.what {
                self.reading.take(what, &c.field, raw);
            }
        }
        // several flags: one that's clear mustn't hide another that's set
        self.reading.low = self
            .channels
            .iter()
            .any(|c| c.what == Some(What::Low) && c.raw.is_some_and(|raw| raw != 0));
    }

    /// Every number that was read, as it came.
    pub fn raw(&self) -> Vec<Raw> {
        let dotted = |u: Usage| format!("{:x}.{:x}", u >> 16, u & 0xffff);
        self.channels
            .iter()
            .filter_map(|c| {
                let path = c.field.path.iter().chain(std::iter::once(&c.field.usage));
                Some(Raw {
                    usage: path.map(|u| dotted(*u)).collect::<Vec<_>>().join(" "),
                    report: c.field.report,
                    value: c.raw?,
                })
            })
            .collect()
    }
}

/// `milkflint.ups`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// Unmount the USB drives when the battery is low.
    pub unmount: bool,
    /// Write what's only in RAM at a power cut.
    pub flush: bool,
    /// The battery is low from this percentage…
    pub percent: u8,
    /// … or these minutes left.
    pub minutes: u16,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            unmount: true,
            flush: true,
            percent: 15,
            minutes: 3,
        }
    }
}

impl Settings {
    /// The saved ones; the default for one that's missing or out of range.
    pub fn read(milkflint: Option<&Package>) -> Self {
        let get = |option| milkflint?.get_str("ups", option);
        let default = Self::default();
        let number = |option, range: std::ops::RangeInclusive<u16>| {
            get(option)?
                .parse()
                .ok()
                .filter(|n: &u16| range.contains(n))
        };
        Self {
            unmount: get("unmount") != Some("0"),
            flush: get("flush") != Some("0"),
            percent: number("percent", 5..=95)
                .and_then(|n| u8::try_from(n).ok())
                .unwrap_or(default.percent),
            minutes: number("minutes", 1..=120).unwrap_or(default.minutes),
        }
    }
}

/// How often a UPS is looked at, on the mains and on battery.
pub const EVERY_MAINS: Duration = Duration::from_secs(10);
pub const EVERY_BATTERY: Duration = Duration::from_secs(2);
/// A power cut counts once it has lasted this long: a UPS testing itself or
/// a relay's click is over sooner.
pub const CUT_AFTER: Duration = Duration::from_secs(3);
/// So does a low battery (the time left jumps as the load changes).
pub const LOW_AFTER: Duration = Duration::from_secs(3);
/// And the mains being back, before the drives are: they often go again.
pub const BACK_AFTER: Duration = Duration::from_secs(10);

/// What there is to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    PowerCut,
    BatteryLow,
    PowerBack,
}

/// A condition that counts once it has held for a while.
#[derive(Debug, Clone, Copy, Default)]
struct Held {
    since: Option<Duration>,
}

impl Held {
    fn held(&mut self, is: bool, now: Duration, wanted: Duration) -> bool {
        if !is {
            self.since = None;
            return false;
        }
        let since = *self.since.get_or_insert(now);
        now.saturating_sub(since) >= wanted
    }
}

/// How far a power cut has got.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Stage {
    #[default]
    Mains,
    Battery,
    Low,
}

/// Follows the readings: each event once per power cut.
#[derive(Debug, Clone, Default)]
pub struct Watch {
    stage: Stage,
    cut: Held,
    low: Held,
    back: Held,
}

impl Watch {
    /// A watch taken up again: `low` when an earlier one had found the
    /// battery low and the mains weren't back yet.
    pub fn resumed(low: bool) -> Self {
        Self {
            stage: if low { Stage::Low } else { Stage::Mains },
            ..Self::default()
        }
    }

    /// The next reading, at `now` (monotonic). At most one event: a battery
    /// low from the start of a cut follows it at the next reading.
    pub fn step(&mut self, reading: &Reading, now: Duration, settings: &Settings) -> Option<Event> {
        let battery = reading.on_battery();
        let cut = self.cut.held(battery, now, CUT_AFTER);
        let low = self
            .low
            .held(battery && reading.is_low(settings), now, LOW_AFTER);
        let back = self.back.held(!battery, now, BACK_AFTER);
        let (stage, event) = match self.stage {
            Stage::Mains if cut => (Stage::Battery, Event::PowerCut),
            Stage::Battery if low => (Stage::Low, Event::BatteryLow),
            Stage::Battery | Stage::Low if back => (Stage::Mains, Event::PowerBack),
            _ => return None,
        };
        self.stage = stage;
        Some(event)
    }

    /// Whether the battery went low in this power cut.
    pub fn is_low(&self) -> bool {
        self.stage == Stage::Low
    }

    /// When to look again: often while on battery, or while a power cut
    /// isn't over yet.
    pub fn next_look(&self, reading: &Reading) -> Duration {
        if reading.on_battery() || self.stage != Stage::Mains {
            EVERY_BATTERY
        } else {
            EVERY_MAINS
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::arithmetic_side_effects, reason = "tests")]
mod tests {
    use super::*;

    const S: fn(u64) -> Duration = Duration::from_secs;

    fn on_mains() -> Reading {
        Reading {
            mains: Some(true),
            charge: Some(100),
            runtime: Some(1800),
            ..Reading::default()
        }
    }

    fn on_battery(charge: u8, runtime: u32) -> Reading {
        Reading {
            mains: Some(false),
            charge: Some(charge),
            runtime: Some(runtime),
            ..Reading::default()
        }
    }

    /// Each reading at its second, and the events that came of them.
    fn events(watch: &mut Watch, steps: &[(u64, Reading)]) -> Vec<(u64, Event)> {
        let settings = Settings::default();
        steps
            .iter()
            .filter_map(|(at, r)| Some((*at, watch.step(r, S(*at), &settings)?)))
            .collect()
    }

    #[test]
    fn a_power_cut_from_start_to_end() {
        let mut w = Watch::default();
        let got = events(
            &mut w,
            &[
                (0, on_mains()),
                (10, on_battery(100, 1800)),
                (12, on_battery(99, 1700)),
                (14, on_battery(98, 1600)),
                (16, on_battery(97, 1500)),
                (600, on_battery(15, 400)),
                (602, on_battery(15, 390)),
                (604, on_battery(14, 380)),
                (606, on_battery(14, 370)),
                (700, on_mains()),
                (708, on_mains()),
                (710, on_mains()),
                (720, on_mains()),
            ],
        );
        assert_eq!(
            got,
            [
                (14, Event::PowerCut),
                (604, Event::BatteryLow),
                (710, Event::PowerBack),
            ],
            "each once"
        );
    }

    #[test]
    fn a_self_test_or_a_flicker_is_no_power_cut() {
        let mut w = Watch::default();
        // two seconds on battery, twice
        let flicker = [
            (0, on_mains()),
            (10, on_battery(100, 1800)),
            (12, on_battery(100, 1800)),
            (13, on_mains()),
            (14, on_battery(100, 1800)),
            (16, on_battery(100, 1800)),
            (17, on_mains()),
        ];
        assert_eq!(events(&mut w, &flicker), []);
        // the UPS discharges its battery with the mains there: its own test
        let test = Reading {
            discharging: Some(true),
            ..on_mains()
        };
        assert!(!test.on_battery());
        assert_eq!(events(&mut w, &[(20, test.clone()), (90, test)]), []);
    }

    #[test]
    fn mains_that_come_and_go_leave_the_drives_unmounted() {
        let mut w = Watch::default();
        let got = events(
            &mut w,
            &[
                (0, on_battery(10, 100)),
                (3, on_battery(10, 100)),
                (5, on_battery(10, 100)),
                (6, on_mains()),
                (12, on_mains()),
                (13, on_battery(9, 90)),
                (20, on_mains()),
                (29, on_mains()),
                (30, on_mains()),
            ],
        );
        assert_eq!(
            got,
            [
                (3, Event::PowerCut),
                (5, Event::BatteryLow),
                (30, Event::PowerBack)
            ]
        );
    }

    #[test]
    fn taken_up_again_in_a_power_cut() {
        let mut w = Watch::resumed(true);
        assert!(w.is_low());
        assert_eq!(
            events(&mut w, &[(0, on_battery(9, 90)), (60, on_battery(5, 50))]),
            [],
            "the drives are unmounted already"
        );
        assert_eq!(
            events(&mut w, &[(70, on_mains()), (80, on_mains())]),
            [(80, Event::PowerBack)]
        );
        assert!(!Watch::resumed(false).is_low());
    }

    #[test]
    fn low_by_any_of_its_signs() {
        let s = Settings::default();
        assert!(!on_battery(16, 181).is_low(&s));
        assert!(on_battery(15, 181).is_low(&s));
        assert!(on_battery(16, 180).is_low(&s));
        // time left not worked out yet
        assert!(!on_battery(80, 0).is_low(&s));
        let own_word = Reading {
            low: true,
            ..on_battery(80, 900)
        };
        assert!(own_word.is_low(&s));
        // a UPS that says nothing of its battery is never low
        assert!(!Reading::default().is_low(&s));
    }

    #[test]
    fn looked_at_more_often_on_battery() {
        let mut w = Watch::default();
        assert_eq!(w.next_look(&on_mains()), EVERY_MAINS);
        assert_eq!(w.next_look(&on_battery(90, 900)), EVERY_BATTERY);
        let _: Vec<_> = events(
            &mut w,
            &[(0, on_battery(90, 900)), (3, on_battery(90, 900))],
        );
        assert_eq!(
            w.next_look(&on_mains()),
            EVERY_BATTERY,
            "until the mains are back for good"
        );
    }

    #[test]
    fn settings_from_uci() {
        let read = |text: &str| Settings::read(Some(&Package::parse("milkflint", text).unwrap()));
        assert_eq!(Settings::read(None), Settings::default());
        assert_eq!(read("config ups 'ups'\n"), Settings::default());
        assert_eq!(
            read(
                "config ups 'ups'\n\toption unmount '0'\n\toption flush '0'\n\
                 \toption percent '30'\n\toption minutes '10'\n"
            ),
            Settings {
                unmount: false,
                flush: false,
                percent: 30,
                minutes: 10
            }
        );
        // out of range or no number: the default
        for bad in ["0", "4", "96", "300", "-1", "x", ""] {
            assert_eq!(
                read(&format!("config ups 'ups'\n\toption percent '{bad}'\n")).percent,
                15,
                "{bad:?}"
            );
        }
    }

    fn field(usage: Usage, path: &[Usage], bits: usize) -> Field {
        Field {
            kind: Kind::Feature,
            report: 1,
            offset: 0,
            bits,
            usage,
            path: path.to_vec(),
            signed: false,
            exponent: 0,
            unit: 0,
        }
    }

    fn gauge_says(field: Field, payload: &[u8]) -> Reading {
        let mut g = Gauge::new(vec![field]);
        let report: Vec<u8> = std::iter::once(1).chain(payload.iter().copied()).collect();
        g.asked(Kind::Feature, &report);
        g.reading().clone()
    }

    #[test]
    fn volts_and_watts_in_their_units() {
        let volts = |exponent, unit, raw: u16| {
            let f = Field {
                exponent,
                unit,
                ..field(0x0084_0030, &[UPS, INPUT], 16)
            };
            gauge_says(f, &raw.to_le_bytes()).input_volts
        };
        assert_eq!(volts(7, 0x00f0_d121, 230), Some(2300), "whole volts");
        assert_eq!(volts(6, 0x00f0_d121, 2302), Some(2302), "tenths");
        assert_eq!(volts(5, 0x00f0_d121, 23_020), Some(2302), "hundredths");
        assert_eq!(volts(0, 0, 230), Some(2300), "no unit: volts");
        assert_eq!(volts(9, 0x00f0_d121, 230), None, "23,000 V isn't so");
        assert_eq!(volts(127, 0x00f0_d121, 230), None, "nor what overflows");
        let watts = Field {
            exponent: 7,
            unit: 0xd121,
            ..field(0x0084_0044, &[UPS], 16)
        };
        let r = gauge_says(watts, &405u16.to_le_bytes());
        assert_eq!(r.nominal_watts, Some(405));
        assert_eq!(r.watts(), None, "no load, no watts");
        let loaded = Reading {
            load: Some(20),
            ..r
        };
        assert_eq!(loaded.watts(), Some(81));
    }

    #[test]
    fn whose_voltage_it_is() {
        let volts = |within: &[Usage]| {
            let path: Vec<Usage> = std::iter::once(UPS).chain(within.iter().copied()).collect();
            let r = gauge_says(field(0x0084_0030, &path, 8), &[24]);
            (r.input_volts, r.battery_volts)
        };
        assert_eq!(volts(&[INPUT]), (Some(240), None));
        assert_eq!(volts(&[0x0084_0024]), (None, Some(240)), "Power Summary");
        assert_eq!(volts(&[0x0084_0012]), (None, Some(240)), "Battery");
        assert_eq!(volts(&[OUTPUT]), (None, None), "not shown");
    }

    #[test]
    fn what_cant_be_so_isnt_shown() {
        let says =
            |usage, bits, raw: u32| gauge_says(field(usage, &[UPS], bits), &raw.to_le_bytes());
        assert_eq!(says(0x0085_0066, 8, 100).charge, Some(100));
        assert_eq!(says(0x0085_0066, 8, 255).charge, None);
        assert_eq!(says(0x0085_0068, 16, 1234).runtime, Some(1234));
        assert_eq!(says(0x0085_0068, 16, 0xffff).runtime, None, "not known");
        assert_eq!(says(0x0084_0035, 16, 120).load, Some(120), "overloaded");
        assert_eq!(says(0x0084_0035, 16, 5000).load, None);
        assert!(says(0x0084_0065, 1, 1).overload && !says(0x0084_0065, 1, 0).overload);
    }

    #[test]
    fn a_ups_that_doesnt_number_its_reports() {
        let charge = Field {
            kind: Kind::Input,
            report: 0,
            ..field(0x0085_0066, &[UPS], 8)
        };
        let mut g = Gauge::new(vec![charge]);
        g.sent(&[88]);
        assert_eq!(g.reading().charge, Some(88));
        // nothing in it: as it was
        g.asked(Kind::Input, &[]);
        assert_eq!(g.reading().charge, Some(88));
    }

    #[test]
    fn one_flag_clear_doesnt_hide_another_set() {
        let flag = |usage, offset| Field {
            offset,
            ..field(usage, &[UPS], 1)
        };
        let mut g = Gauge::new(vec![flag(0x0085_0042, 0), flag(0x0084_0069, 1)]);
        for (byte, low) in [(0b01, true), (0b10, true), (0b00, false), (0b11, true)] {
            g.asked(Kind::Feature, &[1, byte]);
            assert_eq!(g.reading().low, low, "{byte:02b}");
        }
        assert_eq!(
            g.raw().first(),
            Some(&Raw {
                usage: "84.4 85.42".into(),
                report: 1,
                value: 1
            })
        );
    }

    #[test]
    fn a_ups_among_other_hid_devices() {
        let device = |ids: (u16, u16), descriptor: &[u8]| Device {
            vendor: ids.0,
            product: ids.1,
            descriptor: descriptor.to_vec(),
            ..Device::default()
        };
        // a keyboard's modifier keys
        let keyboard = [
            0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0x05, 0x07, 0x19, 0xe0, 0x29, 0xe7, 0x15, 0x00,
            0x25, 0x01, 0x75, 0x01, 0x95, 0x08, 0x81, 0x02, 0xc0,
        ];
        assert_eq!(found(&device((0x046d, 0xc31c), &keyboard)), None);
        let ups = [
            0x05, 0x84, 0x09, 0x04, 0xa1, 0x01, 0x05, 0x85, 0x09, 0x66, 0x75, 0x08, 0x95, 0x01,
            0xb1, 0x02, 0xc0,
        ];
        assert!(matches!(
            found(&device((0x1234, 1), &ups)),
            Some(Found::Ups(f)) if f.len() == 1
        ));
        assert_eq!(
            found(&device((0x0665, 0x5161), &[])),
            Some(Found::Unsupported)
        );
    }
}
