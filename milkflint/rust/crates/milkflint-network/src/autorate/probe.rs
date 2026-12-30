//! Which reflector is probed next, and which answer belongs to which probe.
//!
//! A reflector is asked for timestamps, which give each way's delay. One
//! that never answers them is pinged instead, for the round trip.

use std::net::Ipv4Addr;
use std::time::Duration;

use super::icmp::{self, Kind};
use super::model::{Pair, Sample};

/// Probes in the air at once; an older one's answer no longer counts.
const PENDING: usize = 64;
/// Timestamp requests unanswered before a reflector is pinged instead.
const TRIES: u8 = 3;
/// While using echo, try one timestamp per reflector every minute. An
/// outage or a route change needn't cost one-way readings for the whole run.
const RETRY: Duration = Duration::from_secs(60);
const DAY_MS: i64 = 86_400_000;

/// The two clocks a probe needs.
#[derive(Debug, Clone, Copy)]
pub struct Now {
    pub mono: Duration,
    /// Milliseconds since midnight UT.
    pub day_ms: u32,
}

#[derive(Debug, Clone, Copy)]
struct Target {
    address: Ipv4Addr,
    unanswered: u8,
    retry: Duration,
}

#[derive(Debug, Clone, Copy)]
struct Sent {
    seq: u16,
    target: usize,
    kind: Kind,
    at: Now,
}

#[derive(Debug, Clone)]
pub struct Prober {
    id: u16,
    seq: u16,
    turn: usize,
    targets: Vec<Target>,
    pending: Vec<Option<Sent>>,
}

/// `later - earlier` of two times of day, the nearer way round midnight, µs.
fn between(earlier: u32, later: u32) -> i64 {
    let half = DAY_MS / 2;
    i64::from(later)
        .saturating_sub(i64::from(earlier))
        .saturating_add(half)
        .rem_euclid(DAY_MS)
        .saturating_sub(half)
        .saturating_mul(1000)
}

impl Prober {
    /// `id` tells this line's probes from anybody else's.
    pub fn new(id: u16, reflectors: &[Ipv4Addr]) -> Self {
        Self {
            id,
            seq: 0,
            turn: 0,
            targets: reflectors
                .iter()
                .map(|&address| Target {
                    address,
                    unanswered: 0,
                    retry: Duration::ZERO,
                })
                .collect(),
            pending: vec![None; PENDING],
        }
    }

    fn slot(&mut self, seq: u16) -> Option<&mut Option<Sent>> {
        self.pending.get_mut(usize::from(seq) % PENDING)
    }

    /// The next probe, the reflectors taking turns: where to and what.
    pub fn next(&mut self, now: Now) -> Option<(Ipv4Addr, Vec<u8>)> {
        let count = self.targets.len();
        let index = self.turn.checked_rem(count)?;
        self.turn = index.wrapping_add(1);
        let target = self.targets.get_mut(index)?;
        let kind = if target.unanswered < TRIES || now.mono >= target.retry {
            target.unanswered = target.unanswered.saturating_add(1);
            target.retry = now.mono.saturating_add(RETRY);
            Kind::Timestamp
        } else {
            Kind::Echo
        };
        let address = target.address;
        self.seq = self.seq.wrapping_add(1);
        let seq = self.seq;
        *self.slot(seq)? = Some(Sent {
            seq,
            target: index,
            kind,
            at: now,
        });
        Some((address, icmp::request(kind, self.id, seq, now.day_ms)))
    }

    /// The sample an incoming packet makes, if it answers a probe of ours:
    /// our identifier, a sequence number still waiting, from the address
    /// that one went to, in kind. Each probe is answered once.
    pub fn accept(&mut self, packet: &[u8], now: Now) -> Option<Sample> {
        let reply = icmp::reply(packet)?;
        if reply.id != self.id {
            return None;
        }
        let sent = (*self.slot(reply.seq)?)?;
        let target = self.targets.get_mut(sent.target)?;
        let kind = if reply.times.is_some() {
            Kind::Timestamp
        } else {
            Kind::Echo
        };
        let echoed = reply.times.map(|t| t.originate);
        if (sent.seq, sent.kind, target.address) != (reply.seq, kind, reply.source)
            || echoed.is_some_and(|time| time != sent.at.day_ms)
        {
            return None;
        }
        if kind == Kind::Timestamp {
            // The path can change after a successful probe. Fall back to
            // echo if timestamps subsequently stop making it through.
            target.unanswered = 0;
        }
        *self.slot(reply.seq)? = None;
        let rtt = now.mono.saturating_sub(sent.at.mono);
        Some(Sample {
            reflector: sent.target,
            sent: sent.at.mono,
            received: now.mono,
            rtt_us: i64::try_from(rtt.as_micros()).unwrap_or(i64::MAX),
            one_way_us: reply
                .times
                .filter(|t| i64::from(t.receive.max(t.transmit)) < DAY_MS)
                .map(|t| Pair {
                    down: between(t.transmit, now.day_ms),
                    up: between(t.originate, t.receive),
                }),
        })
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]
mod tests {
    use super::super::icmp::packet;
    use super::*;

    const A: Ipv4Addr = Ipv4Addr::new(1, 1, 1, 1);
    const B: Ipv4Addr = Ipv4Addr::new(9, 9, 9, 9);
    const ID: u16 = 500;

    fn at(ms: u64, day_ms: u32) -> Now {
        Now {
            mono: Duration::from_millis(ms),
            day_ms,
        }
    }

    fn seq_of(probe: &[u8]) -> u16 {
        u16::from_be_bytes([probe[6], probe[7]])
    }

    #[test]
    fn a_timestamp_reply_gives_each_way() {
        let mut p = Prober::new(ID, &[A]);
        // sent just before midnight, answered after it
        let (to, probe) = p.next(at(1_000, 86_399_990)).unwrap();
        assert_eq!((to, probe[0]), (A, 13));
        let reply = packet(A, 14, ID, seq_of(&probe), &[86_399_990, 5, 6]);
        let sample = p.accept(&reply, at(1_040, 30)).unwrap();
        assert_eq!(sample.rtt_us, 40_000);
        assert_eq!(
            sample.one_way_us,
            Some(Pair {
                down: 24_000,
                up: 15_000
            })
        );
        // and only once
        assert_eq!(p.accept(&reply, at(1_041, 31)), None);
    }

    #[test]
    fn only_the_reflector_asked_answers_a_probe() {
        let mut p = Prober::new(ID, &[A, B]);
        let (to, probe) = p.next(at(0, 100)).unwrap();
        assert_eq!(to, A);
        let seq = seq_of(&probe);
        let now = at(10, 110);
        for wrong in [
            // another address, identifier, sequence, kind, originate time
            packet(B, 14, ID, seq, &[100, 105, 106]),
            packet(A, 14, ID + 1, seq, &[100, 105, 106]),
            packet(A, 14, ID, seq + 1, &[100, 105, 106]),
            packet(A, 14, ID, seq + 64, &[100, 105, 106]),
            packet(A, 0, ID, seq, &[]),
            packet(A, 14, ID, seq, &[99, 105, 106]),
        ] {
            assert_eq!(p.accept(&wrong, now), None, "{wrong:?}");
        }
        assert!(
            p.accept(&packet(A, 14, ID, seq, &[100, 105, 106]), now)
                .is_some()
        );
    }

    #[test]
    fn a_time_that_isnt_one_leaves_the_round_trip() {
        let mut p = Prober::new(ID, &[A]);
        for invalid in [1 << 31, 86_400_000, 100_000_000] {
            let (_, probe) = p.next(at(0, 100)).unwrap();
            let reply = packet(A, 14, ID, seq_of(&probe), &[100, invalid, 5]);
            let sample = p.accept(&reply, at(20, 120)).unwrap();
            assert_eq!((sample.rtt_us, sample.one_way_us), (20_000, None));
        }
    }

    #[test]
    fn a_change_of_path_can_take_timestamps_away() {
        let mut p = Prober::new(ID, &[A]);
        let (_, probe) = p.next(at(0, 100)).unwrap();
        let reply = packet(A, 14, ID, seq_of(&probe), &[100, 102, 105]);
        assert!(p.accept(&reply, at(10, 110)).is_some());
        for _ in 0..TRIES {
            assert_eq!(p.next(at(30, 130)).unwrap().1[0], 13);
        }
        let (_, echo) = p.next(at(90, 190)).unwrap();
        assert_eq!(echo[0], 8);
        assert!(
            p.accept(&packet(A, 0, ID, seq_of(&echo), &[]), at(110, 210))
                .is_some()
        );
        let (_, retry) = p.next(at(61_000, 300)).unwrap();
        assert_eq!(retry[0], 13);
        assert_eq!(p.next(at(61_010, 310)).unwrap().1[0], 8);
        let answer = packet(A, 14, ID, seq_of(&retry), &[300, 303, 305]);
        assert!(p.accept(&answer, at(61_020, 320)).is_some());
        assert_eq!(p.next(at(61_100, 400)).unwrap().1[0], 13);
    }

    #[test]
    fn a_reflector_without_timestamps_is_pinged() {
        let mut p = Prober::new(ID, &[A, B]);
        // A answers its timestamp requests, B never does
        let kinds: Vec<(Ipv4Addr, u8)> = (0..12_u64)
            .map(|i| {
                let (to, probe) = p.next(at(i, 100)).unwrap();
                if to == A && probe[0] == 13 {
                    let reply = packet(A, 14, ID, seq_of(&probe), &[100, 101, 102]);
                    assert!(p.accept(&reply, at(i, 103)).is_some());
                }
                (to, probe[0])
            })
            .collect();
        assert!(kinds.iter().filter(|k| k.0 == A).all(|k| k.1 == 13));
        let b: Vec<u8> = kinds.iter().filter(|k| k.0 == B).map(|k| k.1).collect();
        assert_eq!(b, [13, 13, 13, 8, 8, 8]);
        // and its echo counts
        let (_, _) = p.next(at(20, 100)).unwrap();
        let (to, probe) = p.next(at(21, 100)).unwrap();
        assert_eq!(to, B);
        let sample = p
            .accept(&packet(B, 0, ID, seq_of(&probe), &[]), at(51, 130))
            .unwrap();
        assert_eq!(
            (sample.reflector, sample.rtt_us, sample.one_way_us),
            (1, 30_000, None)
        );
    }

    #[test]
    fn no_reflectors_no_probes_and_old_ones_are_forgotten() {
        assert_eq!(Prober::new(ID, &[]).next(at(0, 0)), None);
        let mut p = Prober::new(ID, &[A]);
        let (_, first) = p.next(at(0, 100)).unwrap();
        for _ in 0..PENDING {
            drop(p.next(at(0, 100)).unwrap());
        }
        assert_eq!(
            p.accept(&packet(A, 14, ID, seq_of(&first), &[100, 1, 1]), at(1, 101)),
            None
        );
    }
}
