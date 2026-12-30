//! What a USB device can say it is, and send: its report descriptor, then a
//! report asked for and one it sends by itself, to the UPS panel's numbers.
#![no_main]

use libfuzzer_sys::fuzz_target;
use milkflint_sys::hidraw::{Device, Kind, MAX_DESCRIPTOR};
use milkflint_system::ups::descriptor::MAX_FIELDS;
use milkflint_system::ups::model::{Found, Gauge, found};

fuzz_target!(|data: &[u8]| {
    // the report's length first, then the report, then the descriptor
    let Some((&len, rest)) = data.split_first() else {
        return;
    };
    let (report, descriptor) = rest.split_at(usize::from(len).min(rest.len()));
    let device = Device {
        descriptor: descriptor[..descriptor.len().min(MAX_DESCRIPTOR)].to_vec(),
        ..Device::default()
    };
    let Some(Found::Ups(fields)) = found(&device) else {
        return;
    };
    assert!(fields.len() <= MAX_FIELDS);
    let mut gauge = Gauge::new(fields);
    let _ = gauge.reports(Kind::Feature);
    gauge.asked(Kind::Feature, report);
    gauge.sent(report);
    let r = gauge.reading();
    assert!(r.charge.is_none_or(|c| c <= 100));
    assert!(r.load.is_none_or(|l| l <= 300));
    let _ = (r.on_battery(), r.watts(), gauge.raw());
});
