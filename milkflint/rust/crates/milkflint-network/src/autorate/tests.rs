//! The control rules against a pretend line, in closed loop: what gets
//! through depends on the speed the controller sets, and what it sets over
//! the line's capacity queues and shows as delay in the probes. No clock is
//! waited for and nothing is random.

use std::time::Duration;

use super::model::{Bounds, Controller, Meter, Pair, Sample};
use super::service::TICK;

const THRESHOLD: Duration = Duration::from_millis(15);
/// Each reflector's own round trip with nothing queued, ms.
const BASE_MS: [u64; 6] = [18, 24, 31, 22, 40, 27];
/// The most the pretend ISP queues, ms.
const DEEPEST: u64 = 600;

const DOWN: Bounds = Bounds {
    min: 20_000,
    typical: 60_000,
    max: 120_000,
};
const UP: Bounds = Bounds {
    min: 5_000,
    typical: 15_000,
    max: 30_000,
};

/// One direction of the line: what it can carry, what's offered to it, and
/// the queue out at the ISP (kbit).
#[derive(Debug, Clone, Copy)]
struct Way {
    capacity: u32,
    offered: u32,
    queued: u64,
}

impl Way {
    const fn new(capacity: u32) -> Self {
        Self {
            capacity,
            offered: 0,
            queued: 0,
        }
    }

    /// Carries one tick at `shaped`, and gives what got through (kbit/s).
    fn carry(&mut self, shaped: u32) -> u32 {
        let tick = u64::try_from(TICK.as_millis()).unwrap();
        let sent = u64::from(self.offered.min(shaped)) * tick / 1000;
        let room = u64::from(self.capacity) * tick / 1000;
        let had = self.queued + sent;
        let through = had.min(room);
        self.queued = (had - through).min(u64::from(self.capacity) * DEEPEST / 1000);
        u32::try_from(through * 1000 / tick).unwrap()
    }

    /// The queue's delay, ms.
    fn delay(self) -> u64 {
        self.queued * 1000 / u64::from(self.capacity.max(1))
    }
}

struct Sim {
    controller: Controller,
    down: Way,
    up: Way,
    now: Duration,
    reflectors: usize,
    /// Probes on their way back.
    coming: Vec<Sample>,
    /// Timestamps as well as the round trip.
    one_way: bool,
    /// How far the reflectors' clocks are from the router's, µs.
    offset_us: i64,
    /// The reflectors that answer, and extra delay on each.
    answers: fn(usize) -> bool,
    extra_ms: fn(usize, Duration) -> u64,
    turn: usize,
    /// Every step's speeds.
    lowest: Pair<u32>,
}

impl Sim {
    fn new(down: u32, up: u32) -> Self {
        Self::with(6, down, up)
    }

    fn with(reflectors: usize, down: u32, up: u32) -> Self {
        let now = Duration::from_secs(1);
        Self {
            controller: Controller::new(
                Pair {
                    down: Some(DOWN),
                    up: Some(UP),
                },
                THRESHOLD,
                reflectors,
                now,
            ),
            down: Way::new(down),
            up: Way::new(up),
            now,
            reflectors,
            coming: Vec::new(),
            one_way: true,
            offset_us: 7_000_000,
            answers: |_| true,
            extra_ms: |_, _| 0,
            turn: 0,
            lowest: Pair {
                down: u32::MAX,
                up: u32::MAX,
            },
        }
    }

    fn offer(&mut self, down: u32, up: u32) {
        self.down.offered = down;
        self.up.offered = up;
    }

    fn rates(&self) -> (u32, u32) {
        let r = self.controller.rates();
        (r.down.unwrap(), r.up.unwrap())
    }

    fn tick(&mut self) {
        self.now += TICK;
        let (down, up) = self.rates();
        let achieved = Pair {
            down: self.down.carry(down),
            up: self.up.carry(up),
        };
        let now = self.now;
        for s in self.coming.iter().filter(|s| s.received <= now) {
            self.controller.sample(s);
        }
        self.coming.retain(|s| s.received > now);
        self.controller.step(achieved, now);
        if self.controller.probing() {
            let i = self.turn % self.reflectors;
            self.turn += 1;
            if (self.answers)(i) {
                let base = BASE_MS[i % BASE_MS.len()];
                // a little jitter, the same every run
                let jitter = (self.turn as u64 * 7) % 5;
                let extra = (self.extra_ms)(i, now);
                let down_us = i64::try_from((base / 2 + self.down.delay()) * 1000).unwrap();
                let up_us =
                    i64::try_from((base / 2 + self.up.delay() + extra + jitter) * 1000).unwrap();
                let rtt_us = down_us + up_us;
                self.coming.push(Sample {
                    reflector: i,
                    sent: now,
                    received: now + Duration::from_micros(u64::try_from(rtt_us).unwrap()),
                    rtt_us,
                    one_way_us: self.one_way.then_some(Pair {
                        down: down_us - self.offset_us,
                        up: up_us + self.offset_us,
                    }),
                });
            }
        }
        let (slow_down, slow_up) = self.rates();
        self.lowest.down = self.lowest.down.min(slow_down);
        self.lowest.up = self.lowest.up.min(slow_up);
    }

    fn run(&mut self, seconds: u64) {
        for _ in 0..seconds * 10 {
            self.tick();
        }
    }

    /// The share of the next `seconds` with more than `ms` of queue, and the
    /// mean download speed set.
    fn watch(&mut self, seconds: u64, ms: u64) -> (u64, u32) {
        let (mut late, mut sum) = (0, 0_u64);
        for _ in 0..seconds * 10 {
            self.tick();
            late += u64::from(self.down.delay() + self.up.delay() > ms);
            sum += u64::from(self.rates().0);
        }
        (
            late * 100 / (seconds * 10),
            u32::try_from(sum / (seconds * 10)).unwrap(),
        )
    }
}

#[test]
fn a_sudden_drop_is_followed_and_so_is_the_recovery() {
    for one_way in [true, false] {
        let mut sim = Sim::new(100_000, 20_000);
        sim.one_way = one_way;
        sim.offer(200_000, 0);
        sim.run(30);
        assert!(
            sim.rates().0 > sim.down.capacity * 85 / 100,
            "{:?}",
            sim.rates()
        );

        sim.down.capacity = 30_000;
        sim.run(3);
        assert!(sim.rates().0 <= 33_000, "{:?}", sim.rates());
        let (late, mean) = sim.watch(60, 50);
        assert!(late < 10, "{late}% of the time over 50 ms");
        assert!(mean > 24_000, "{mean}");

        sim.down.capacity = 100_000;
        sim.run(30);
        assert!(
            sim.rates().0 > sim.down.capacity * 85 / 100,
            "{:?}",
            sim.rates()
        );
    }
}

#[test]
fn a_slow_daily_change_is_tracked() {
    let mut sim = Sim::new(110_000, 20_000);
    sim.offer(200_000, 0);
    sim.run(30);
    let (mut off, mut late) = (0, 0);
    // 110 down to 40 and back over twenty minutes
    let steps = 12_000_u32;
    for i in 0..steps {
        let along = i.min(steps - i);
        sim.down.capacity = 110_000 - along * 70_000 / (steps / 2);
        sim.tick();
        let (rate, _) = sim.rates();
        off += u32::from(rate < sim.down.capacity * 7 / 10 || rate > sim.down.capacity * 115 / 100);
        late += u32::from(sim.down.delay() > 50);
    }
    assert!(off * 100 / steps < 5, "{off} steps far from the line");
    assert!(late * 100 / steps < 5, "{late} steps over 50 ms");
}

#[test]
fn both_directions_saturated_together_each_find_their_own() {
    for one_way in [true, false] {
        let mut sim = Sim::new(50_000, 10_000);
        sim.one_way = one_way;
        sim.offer(200_000, 100_000);
        sim.run(60);
        let (late, _) = sim.watch(60, 60);
        let (down, up) = sim.rates();
        assert!((35_000..=60_000).contains(&down), "{one_way}: {down}");
        assert!((7_000..=12_000).contains(&up), "{one_way}: {up}");
        assert!(late < 15, "{one_way}: {late}%");
    }
}

#[test]
fn round_trips_alone_leave_the_quieter_direction_its_room() {
    let mut sim = Sim::new(100_000, 20_000);
    sim.one_way = false;
    // the upload carries a download's acknowledgements: in use, far from full
    sim.offer(200_000, 2_000);
    sim.run(20);
    sim.down.capacity = 30_000;
    sim.run(20);
    let (_, mean) = sim.watch(30, 50);
    assert!(mean <= 34_000, "{mean}");
    assert_eq!(sim.lowest.up, UP.typical);
}

#[test]
fn round_trips_alone_still_find_a_drop_in_the_upload_of_a_busy_download() {
    let mut sim = Sim::new(100_000, 20_000);
    sim.one_way = false;
    sim.offer(200_000, 100_000);
    sim.run(30);
    sim.up.capacity = 6_000;
    sim.run(20);
    let (late, _) = sim.watch(30, 60);
    assert!(sim.rates().1 <= 8_000, "{:?}", sim.rates());
    assert!(late < 20, "{late}%");
}

#[test]
fn reordered_replies_do_not_turn_a_clear_line_into_a_queue() {
    let mut sim = Sim::with(2, 100_000, 20_000);
    for reflector in 0..2 {
        for (sent, received) in [(1000, 1020), (1300, 1320), (1100, 1500)] {
            sim.controller.sample(&Sample {
                reflector,
                sent: Duration::from_millis(sent),
                received: Duration::from_millis(received),
                rtt_us: i64::try_from((received - sent) * 1000).unwrap(),
                one_way_us: None,
            });
        }
    }
    let now = Duration::from_millis(1500);
    assert_eq!(sim.controller.delay(now), Some(Duration::ZERO));
    sim.controller.step(
        Pair {
            down: 60_000,
            up: 0,
        },
        now,
    );
    assert!(sim.rates().0 >= DOWN.typical);
}

#[test]
fn timestamps_cut_only_the_direction_that_is_delayed() {
    let mut sim = Sim::new(100_000, 20_000);
    sim.offer(40_000, 100_000);
    sim.run(20);
    sim.up.capacity = 6_000;
    sim.run(20);
    assert!(sim.rates().1 <= 7_000, "{:?}", sim.rates());
    assert!(sim.lowest.down >= DOWN.typical, "{}", sim.lowest.down);
}

#[test]
fn one_reflector_that_flaps_never_lowers_the_line() {
    for reflectors in [2, 3, 6] {
        let mut sim = Sim::with(reflectors, 200_000, 50_000);
        sim.offer(200_000, 100_000);
        sim.extra_ms = |i, now| {
            if i == 0 && now.as_millis() / 700 % 2 == 0 {
                400
            } else {
                0
            }
        };
        sim.run(120);
        assert_eq!(
            sim.lowest,
            Pair {
                down: DOWN.typical,
                up: UP.typical
            },
            "{reflectors}"
        );
        assert_eq!(sim.rates(), (DOWN.max, UP.max), "{reflectors}");
    }
}

#[test]
fn with_every_reflector_silent_the_typical_speed_holds() {
    let mut sim = Sim::new(30_000, 8_000);
    sim.offer(200_000, 100_000);
    sim.run(30);
    let lowered = sim.rates();
    assert!(lowered.0 < DOWN.typical);
    sim.answers = |_| false;
    // held for a moment, then the typical speed: never the minimum
    sim.run(3);
    assert!(sim.rates().0 <= lowered.0.max(33_000));
    sim.run(10);
    assert_eq!(sim.rates(), (DOWN.typical, UP.typical));
    assert!(!sim.controller.hearing(sim.now));
    assert_eq!(sim.controller.delay(sim.now), None);
    // and it judges again once they're back
    sim.answers = |_| true;
    sim.run(30);
    assert!(sim.rates().0 < 40_000);
}

#[test]
fn a_single_reflector_left_cannot_move_the_line() {
    let mut sim = Sim::new(30_000, 8_000);
    sim.answers = |i| i == 3;
    sim.offer(200_000, 100_000);
    sim.run(30);
    assert_eq!(sim.rates(), (DOWN.typical, UP.typical));
}

#[test]
fn an_idle_line_stops_probing_and_wakes_with_traffic() {
    let mut sim = Sim::new(100_000, 20_000);
    sim.offer(200_000, 0);
    sim.run(20);
    assert!(sim.rates().0 > DOWN.typical);
    // under a tenth of the minimum
    sim.offer(1_000, 200);
    sim.run(29);
    assert!(sim.controller.probing());
    sim.run(2);
    assert!(!sim.controller.probing());
    assert_eq!(sim.rates(), (DOWN.typical, UP.typical));
    let asked = sim.turn;
    sim.run(3600);
    assert_eq!(sim.turn, asked, "probed while idle");

    sim.offer(200_000, 0);
    sim.run(10);
    assert!(sim.controller.probing());
    assert!(
        sim.lowest.down >= DOWN.typical,
        "cut on waking: {}",
        sim.lowest.down
    );
}

#[test]
fn quiet_traffic_drifts_back_to_typical() {
    let mut sim = Sim::new(100_000, 20_000);
    sim.offer(200_000, 0);
    sim.run(30);
    let high = sim.rates().0;
    // in use, well under the speed
    sim.offer(10_000, 0);
    sim.run(5);
    assert!(sim.rates().0 < high && sim.rates().0 > DOWN.typical);
    sim.run(120);
    assert_eq!(sim.rates().0, DOWN.typical);
}

#[test]
fn a_clock_that_was_set_is_not_a_queue() {
    for offset in [5_000_000, -5_000_000] {
        let mut sim = Sim::new(200_000, 50_000);
        sim.offer(200_000, 100_000);
        sim.run(20);
        sim.offset_us += offset;
        sim.run(60);
        assert_eq!(
            sim.lowest,
            Pair {
                down: DOWN.typical,
                up: UP.typical
            }
        );
    }
}

#[test]
fn the_speed_never_leaves_its_bounds() {
    let mut sim = Sim::new(2_000, 500);
    // the reflectors' usual times are learnt before the line fills
    sim.run(5);
    sim.offer(500_000, 500_000);
    sim.run(60);
    assert_eq!(sim.rates(), (DOWN.min, UP.min));
    assert_eq!(
        sim.lowest,
        Pair {
            down: DOWN.min,
            up: UP.min
        }
    );
    sim.down.capacity = 1_000_000;
    sim.up.capacity = 1_000_000;
    sim.run(120);
    assert_eq!(sim.rates(), (DOWN.max, UP.max));
}

#[test]
fn a_direction_without_bounds_is_left_alone() {
    let mut c = Controller::new(
        Pair {
            down: Some(DOWN),
            up: None,
        },
        THRESHOLD,
        3,
        Duration::ZERO,
    );
    c.step(
        Pair {
            down: 0,
            up: 1_000_000,
        },
        Duration::from_secs(1),
    );
    assert_eq!(
        c.rates(),
        Pair {
            down: Some(DOWN.typical),
            up: None
        }
    );
    // a sample from a reflector it doesn't have is ignored
    c.sample(&Sample {
        reflector: 9,
        sent: Duration::ZERO,
        received: Duration::ZERO,
        rtt_us: 1,
        one_way_us: None,
    });
    assert!(!c.hearing(Duration::ZERO));
}

#[test]
fn two_cuts_are_never_closer_than_the_cooldown() {
    let at = Duration::from_millis;
    let shaped = Pair {
        down: Some(DOWN),
        up: None,
    };
    let answer = |to: &mut Controller, sent: u64, rtt: u64| {
        for reflector in 0..2 {
            to.sample(&Sample {
                reflector,
                sent: at(sent),
                received: at(sent + rtt),
                rtt_us: i64::try_from(rtt * 1000).unwrap(),
                one_way_us: None,
            });
        }
    };
    let full = Pair {
        down: DOWN.typical,
        up: 0,
    };
    let mut c = Controller::new(shaped, THRESHOLD, 2, at(0));
    answer(&mut c, 0, 10);
    c.step(full, at(20));
    let typical = c.rates().down;
    answer(&mut c, 30, 100);
    c.step(full, at(140));
    let once = c.rates().down;
    assert!(once < typical, "{once:?}");
    // answers sent since then, and as late, but too soon to judge the cut by
    answer(&mut c, 150, 100);
    c.step(full, at(260));
    assert_eq!(c.rates().down, once);
    c.step(full, at(440));
    assert!(c.rates().down < once);
}

#[test]
fn bounds_are_only_taken_in_order() {
    assert!(Bounds::new(1, 1, 1).is_some());
    for (min, typical, max) in [(0, 1, 2), (3, 2, 4), (1, 5, 4)] {
        assert_eq!(Bounds::new(min, typical, max), None);
    }
}

#[test]
fn traffic_is_read_over_a_window() {
    let mut m = Meter::default();
    let at = Duration::from_millis;
    assert_eq!(m.read(1_000, at(0)), 0);
    assert_eq!(m.read(5_000, at(100)), 0);
    // 25 000 bytes in 200 ms is 1000 kbit/s
    assert_eq!(m.read(26_000, at(200)), 1_000);
    assert_eq!(m.read(90_000, at(300)), 1_000);
    // a counter that started again
    assert_eq!(m.read(0, at(500)), 0);
}
