//! What the kernel answers: rtnetlink's and nl80211's messages (stations,
//! surveys, interfaces, scans).
#![no_main]

use libfuzzer_sys::fuzz_target;
use milkflint_sys::{netlink, nl80211 as nl};
fuzz_target!(|data: &[u8]| {
    let Some((k, d)) = data.split_first() else {
        return;
    };
    match k % 4 {
        0 => drop(netlink::Batch::default().read(d)),
        1 => {
            let _ = nl::read_reply(d, 1, &mut |a| {
                let _ = (
                    nl::parse_bss(a),
                    nl::parse_station(a),
                    nl::parse_survey(a),
                    nl::parse_iface_info(a),
                );
            });
        }
        2 => {
            let _ = (
                nl::parse_bss(d),
                nl::parse_station(d),
                nl::parse_survey(d),
                nl::parse_iface_info(d),
            );
        }
        _ => {
            let _ = (nl::scan_event(d), nl::family_id(d), nl::group_id(d, "scan"));
        }
    }
});
