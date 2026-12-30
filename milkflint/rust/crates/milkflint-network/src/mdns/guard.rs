//! What keeps a flood, a loop or a forged source from going further.

use std::collections::VecDeque;
use std::net::IpAddr;
use std::time::Duration;

use milkflint_sys::multicast::Interface;

/// Messages a second one network may send across, and how many at once.
const PER_SECOND: u64 = 50;
const BURST: u64 = 100;
/// A message seen again this soon is an echo. Devices repeat one no sooner
/// than a second apart (RFC 6762, 5.2 and 6), so theirs still pass.
const ECHO_WITHIN: Duration = Duration::from_millis(900);
/// The most messages remembered for one network.
const REMEMBERED: usize = 256;

fn same_prefix(a: u128, b: u128, length: u8, bits: u32) -> bool {
    let host = bits.saturating_sub(u32::from(length));
    (a ^ b).checked_shr(host).unwrap_or(0) == 0
}

/// Whether `source` can be a device on `interface`'s own link: what arrives
/// there claiming any other address is forged or misrouted.
pub fn on_link(source: IpAddr, interface: &Interface) -> bool {
    match source {
        IpAddr::V4(s) => {
            s.is_link_local()
                || interface.v4.iter().any(|(own, length)| {
                    same_prefix(s.to_bits().into(), own.to_bits().into(), *length, 32)
                })
        }
        IpAddr::V6(s) => {
            s.is_unicast_link_local()
                || interface
                    .v6
                    .iter()
                    .any(|(own, length)| same_prefix(s.to_bits(), own.to_bits(), *length, 128))
        }
    }
}

/// The messages one network had lately, by their hash.
#[derive(Debug, Default)]
pub struct Recent(VecDeque<(u64, Duration)>);

impl Recent {
    pub fn has(&mut self, hash: u64, now: Duration) -> bool {
        while self
            .0
            .front()
            .is_some_and(|(_, at)| now.saturating_sub(*at) >= ECHO_WITHIN)
        {
            let _ = self.0.pop_front();
        }
        self.0.iter().any(|(h, _)| *h == hash)
    }

    pub fn note(&mut self, hash: u64, now: Duration) {
        if self.0.len() >= REMEMBERED {
            let _ = self.0.pop_front();
        }
        self.0.push_back((hash, now));
    }
}

/// A token bucket, counted in thousandths of a message.
#[derive(Debug)]
pub struct Rate {
    left: u64,
    at: Duration,
}

impl Default for Rate {
    fn default() -> Self {
        Self {
            left: BURST * 1000,
            at: Duration::ZERO,
        }
    }
}

impl Rate {
    /// Whether one more message may pass now.
    pub fn take(&mut self, now: Duration) -> bool {
        let passed = u64::try_from(now.saturating_sub(self.at).as_millis()).unwrap_or(u64::MAX);
        self.at = now;
        self.left = self
            .left
            .saturating_add(passed.saturating_mul(PER_SECOND))
            .min(BURST * 1000);
        let Some(left) = self.left.checked_sub(1000) else {
            return false;
        };
        self.left = left;
        true
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::arithmetic_side_effects, reason = "tests")]
mod tests {
    use super::*;

    #[test]
    fn only_the_links_own_addresses() {
        let lan = Interface {
            v4: vec![("192.168.1.1".parse().unwrap(), 24)],
            v6: vec![("fd12:3456::1".parse().unwrap(), 64)],
            ..Interface::default()
        };
        for on in ["192.168.1.200", "169.254.9.9", "fe80::2", "fd12:3456::99"] {
            assert!(on_link(on.parse().unwrap(), &lan), "{on}");
        }
        for off in [
            "192.168.2.1",
            "8.8.8.8",
            "0.0.0.0",
            "fd12:3456:0:1::1",
            "2001:db8::1",
            "::1",
        ] {
            assert!(!on_link(off.parse().unwrap(), &lan), "{off}");
        }
        let any = Interface {
            v4: vec![("10.0.0.1".parse().unwrap(), 0)],
            ..Interface::default()
        };
        assert!(on_link("8.8.8.8".parse().unwrap(), &any));
    }

    #[test]
    fn an_echo_is_known_and_a_repeat_a_second_later_is_not() {
        let at = Duration::from_millis;
        let mut recent = Recent::default();
        assert!(!recent.has(1, at(0)));
        recent.note(1, at(0));
        assert!(recent.has(1, at(899)));
        assert!(!recent.has(2, at(899)));
        assert!(!recent.has(1, at(900)));
        for n in 0..1000 {
            recent.note(n, at(1000));
        }
        assert_eq!(recent.0.len(), REMEMBERED);
    }

    #[test]
    fn a_burst_then_so_many_a_second() {
        let mut rate = Rate::default();
        let start = Duration::from_secs(1000);
        let passed = |bucket: &mut Rate, at: Duration| (0..500).filter(|_| bucket.take(at)).count();
        assert_eq!(passed(&mut rate, start), 100);
        assert_eq!(passed(&mut rate, start + Duration::from_secs(1)), 50);
        assert_eq!(passed(&mut rate, start + Duration::from_millis(1020)), 1);
        assert_eq!(passed(&mut rate, start + Duration::from_secs(3600)), 100);
    }
}
