//! What any access point nearby can send: a beacon's elements, from the raw
//! bytes to the Nearby networks page's record.
#![no_main]

use libfuzzer_sys::fuzz_target;
use milkflint_sys::nl80211::{Bss, parse_ies};
use milkflint_wireless::scan::model::network;
fuzz_target!(|data: &[u8]| {
    let Some((head, raw)) = data.split_first_chunk::<6>() else {
        return;
    };
    let freqs = [
        2412,
        2437,
        2472,
        2484,
        5180,
        5260,
        5500,
        5745,
        5885,
        5955,
        6115,
        7115,
        u32::from(u16::from_le_bytes([head[1], head[2]])),
    ];
    let bss = Bss {
        bssid: Some([2, 0, 0, 0, 0, head[3]]),
        frequency: Some(freqs[usize::from(head[0]) % freqs.len()]),
        signal_mbm: Some(-i32::from(head[4]) * 100),
        capability: Some(u16::from(head[5])),
        information_elements: parse_ies(raw),
        ..Bss::default()
    };
    let Some(v) = network(&bss, "phy0") else {
        return;
    };
    let mhz = v["mhz"].as_i64().expect("mhz");
    let width = v["width"].as_i64().expect("width");
    let center = v["center"].as_i64().expect("center");
    assert!([20, 40, 80, 160, 320].contains(&width), "width {width}");
    // the network's own 20 MHz channel is inside the span it's said to use
    assert!(
        (center - mhz).abs() <= width / 2,
        "{mhz} MHz outside {center} ± {}: {v}",
        width / 2
    );
});
