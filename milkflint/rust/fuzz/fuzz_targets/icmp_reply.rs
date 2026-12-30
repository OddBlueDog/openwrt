//! What can arrive on the raw ICMP socket Smart Queue's varying speed probes
//! with: any host's packet, taken as a reflector's answer or not.
#![no_main]

use std::net::Ipv4Addr;
use std::time::Duration;

use libfuzzer_sys::fuzz_target;
use milkflint_network::autorate::icmp;
use milkflint_network::autorate::probe::{Now, Prober};

fuzz_target!(|data: &[u8]| {
    let _ = icmp::reply(data);
    // against probes it might answer: the seeds' reflector and identifier
    let mut prober = Prober::new(1, &[Ipv4Addr::new(10, 0, 0, 1)]);
    let now = Now {
        mono: Duration::from_secs(1),
        day_ms: 1_000,
    };
    let _ = prober.next(now);
    if let Some(sample) = prober.accept(data, now) {
        assert_eq!((sample.reflector, sample.rtt_us), (0, 0));
        // answered once only
        assert!(prober.accept(data, now).is_none());
    }
});
