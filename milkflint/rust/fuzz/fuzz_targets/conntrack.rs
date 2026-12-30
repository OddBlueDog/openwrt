//! A line of the kernel's connection list, which Device control reads each
//! device's use from. Its addresses are the devices' own choice.
#![no_main]

use libfuzzer_sys::fuzz_target;
use milkflint_security::addresses::Addresses;
use milkflint_security::device_control::traffic::{Home, Meter, parse_flow};
use milkflint_sys::netlink::Neighbor;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = core::str::from_utf8(data) else {
        return;
    };
    for line in text.lines() {
        let _ = parse_flow(line);
    }
    // two readings, the second of every connection again
    let mac = [2, 0, 0, 0, 0, 1];
    let sources: Vec<Neighbor> = text
        .lines()
        .filter_map(parse_flow)
        .map(|flow| Neighbor {
            family: 2,
            ifindex: 3,
            state: 2,
            dst: Some(flow.src),
            lladdr: Some(mac.to_vec()),
            confirmed: None,
        })
        .collect();
    let mut addresses = Addresses::default();
    let _ = addresses.learn(&sources, |_| true);
    let home = Home::default();
    let mut meter = Meter::default();
    for elapsed in [0, 30] {
        let lines = text.lines().map(str::to_owned);
        let _ = meter.read(lines, &[mac], &addresses, &home, elapsed);
    }
});
