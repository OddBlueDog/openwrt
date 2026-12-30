//! The control rules: how fast a line is shaped, from what it carries and
//! how long its probes take. Pure and deterministic: time, traffic and
//! probe answers are all handed in.
//!
//! - Delay: a direction whose traffic meets added delay is cut at once, to
//!   a little under what got through, and then left to show what that did.
//! - Load without delay: it rises gently towards its maximum.
//! - Neither: it drifts back to its typical speed.
//!
//! The speed stays between minimum and maximum throughout. "Added delay" is
//! a probe's time over that reflector's own baseline, and takes several
//! reflectors to believe: one that's slow, or flaps, never lowers a line.

use std::time::Duration;

/// Shortest wait between two cuts of a direction.
const COOLDOWN: Duration = Duration::from_millis(300);
/// No rise, nor drift, for this long after a cut: its effect isn't known yet.
const HOLD_AFTER_CUT: Duration = Duration::from_secs(1);
/// A reflector's answer counts for this long.
const FRESH: Duration = Duration::from_secs(2);
/// With too few reflectors answering for this long, the typical speed.
const SILENT: Duration = Duration::from_secs(5);
/// Quiet this long, probing stops.
const IDLE_AFTER: Duration = Duration::from_secs(30);
/// Most time one step accounts for (the process may have been held up).
const MAX_STEP: Duration = Duration::from_secs(1);
/// Fewest reflectors that can say anything about the line.
pub const QUORUM: usize = 2;

/// A value for each direction of a line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pair<T> {
    pub down: T,
    pub up: T,
}

/// A direction's speeds, kbit/s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    pub min: u32,
    pub typical: u32,
    pub max: u32,
}

impl Bounds {
    /// `None` unless `0 < min <= typical <= max`.
    pub fn new(min: u32, typical: u32, max: u32) -> Option<Self> {
        (min > 0 && min <= typical && typical <= max).then_some(Self { min, typical, max })
    }

    /// Traffic from which the direction counts as in use: a tenth of its
    /// minimum.
    fn in_use(self) -> u32 {
        (self.min / 10).max(1)
    }

    fn clamp(self, kbit: u32) -> u32 {
        kbit.clamp(self.min, self.max)
    }
}

/// One reflector's answer to one probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    /// Which of the line's reflectors.
    pub reflector: usize,
    /// When the probe left, and when its answer came (monotonic).
    pub sent: Duration,
    pub received: Duration,
    /// The round trip, µs.
    pub rtt_us: i64,
    /// Each way, µs, where the reflector gives timestamps. Each includes
    /// the unknown difference between the two clocks, which the baselines
    /// take out again.
    pub one_way_us: Option<Pair<i64>>,
}

/// A reflector's usual times, and how far its latest answer was over them.
#[derive(Debug, Clone, Default)]
struct Reflector {
    base_rtt: Option<i64>,
    base_down: Option<i64>,
    base_up: Option<i64>,
    latest: Option<Latest>,
}

#[derive(Debug, Clone, Copy)]
struct Latest {
    sent: Duration,
    received: Duration,
    added_us: i64,
    added: Pair<i64>,
    /// Each way's was measured, not taken from the round trip.
    one_way: bool,
}

/// Follows `value` with `baseline`, giving how far over it was: down at once,
/// up slowly, and slower still while the line is in use (that delay may be
/// its own queue).
fn added(baseline: &mut Option<i64>, value: i64, loaded: bool) -> i64 {
    let base = baseline.get_or_insert(value);
    let over = value.saturating_sub(*base);
    let share = if over < 0 {
        1
    } else if loaded {
        1024
    } else {
        8
    };
    *base = base.saturating_add(over.checked_div(share).unwrap_or(0));
    over
}

/// A direction's speed and when it was last cut.
#[derive(Debug, Clone, Copy)]
struct Shaped {
    bounds: Bounds,
    kbit: u32,
    cut: Option<Duration>,
}

impl Shaped {
    const fn new(bounds: Bounds) -> Self {
        Self {
            bounds,
            kbit: bounds.typical,
            cut: None,
        }
    }

    fn since_cut(&self, now: Duration) -> Duration {
        self.cut.map_or(Duration::MAX, |at| now.saturating_sub(at))
    }

    /// To a little under what got through, by at least a twentieth and at
    /// most half at a time.
    fn lower(&mut self, achieved: u32, now: Duration) {
        if self.since_cut(now) < COOLDOWN {
            return;
        }
        let floor = self.kbit / 2;
        let ceiling = scaled(self.kbit, 19, 20);
        self.kbit = self
            .bounds
            .clamp(scaled(achieved, 9, 10).clamp(floor, ceiling));
        self.cut = Some(now);
    }

    /// A tenth more in a second.
    fn raise(&mut self, step: Duration) {
        let more = scaled(self.kbit, millis(step), 10_000).max(1);
        self.kbit = self.bounds.clamp(self.kbit.saturating_add(more));
    }

    /// Back towards typical, most of the way in half a minute.
    fn relax(&mut self, step: Duration) {
        let gap = self.kbit.abs_diff(self.bounds.typical);
        let part = scaled(gap, millis(step), 10_000).max(1).min(gap);
        self.kbit = if self.kbit > self.bounds.typical {
            self.kbit.saturating_sub(part)
        } else {
            self.kbit.saturating_add(part)
        };
    }
}

fn millis(d: Duration) -> u32 {
    u32::try_from(d.as_millis()).unwrap_or(u32::MAX)
}

/// `value * num / den`, without overflowing on the way.
fn scaled(value: u32, num: u32, den: u32) -> u32 {
    let v = u64::from(value)
        .saturating_mul(u64::from(num))
        .checked_div(u64::from(den))
        .unwrap_or(0);
    u32::try_from(v).unwrap_or(u32::MAX)
}

/// One line's controller.
#[derive(Debug, Clone)]
pub struct Controller {
    threshold_us: i64,
    reflectors: Vec<Reflector>,
    down: Option<Shaped>,
    up: Option<Shaped>,
    /// Either direction was in use at the last step.
    loaded: bool,
    stepped: Duration,
    /// When enough reflectors were last answering.
    heard: Duration,
    quiet_since: Option<Duration>,
    asleep: bool,
}

impl Controller {
    /// Starts each direction at its typical speed. A direction without
    /// bounds isn't shaped here.
    pub fn new(
        bounds: Pair<Option<Bounds>>,
        threshold: Duration,
        reflectors: usize,
        now: Duration,
    ) -> Self {
        Self {
            threshold_us: i64::try_from(threshold.as_micros()).unwrap_or(i64::MAX),
            reflectors: vec![Reflector::default(); reflectors],
            down: bounds.down.map(Shaped::new),
            up: bounds.up.map(Shaped::new),
            loaded: false,
            stepped: now,
            heard: now,
            quiet_since: None,
            asleep: false,
        }
    }

    /// The speeds to shape at, kbit/s.
    pub fn rates(&self) -> Pair<Option<u32>> {
        Pair {
            down: self.down.map(|d| d.kbit),
            up: self.up.map(|d| d.kbit),
        }
    }

    /// Whether probes are wanted: not while the line is idle.
    pub const fn probing(&self) -> bool {
        !self.asleep
    }

    /// Whether enough reflectors are answering to judge the line.
    pub fn hearing(&self, now: Duration) -> bool {
        self.fresh(now).count() >= QUORUM
    }

    /// The added delay now: the middle one of the reflectors'.
    pub fn delay(&self, now: Duration) -> Option<Duration> {
        let mut all: Vec<i64> = self.fresh(now).map(|l| l.added_us).collect();
        all.sort_unstable();
        all.get(all.len() / 2)
            .map(|us| Duration::from_micros(u64::try_from(*us).unwrap_or(0)))
    }

    /// Takes one answer.
    pub fn sample(&mut self, sample: &Sample) {
        let loaded = self.loaded;
        let Some(r) = self.reflectors.get_mut(sample.reflector) else {
            return;
        };
        // Replies can overtake one another. A late reply to an older probe
        // mustn't replace a newer reading or its post-cut evidence.
        if r.latest.is_some_and(|last| last.sent > sample.sent) {
            return;
        }
        let added_us = added(&mut r.base_rtt, sample.rtt_us, loaded);
        let added_each = sample.one_way_us.map_or(
            Pair {
                down: added_us,
                up: added_us,
            },
            |w| Pair {
                down: added(&mut r.base_down, w.down, loaded),
                up: added(&mut r.base_up, w.up, loaded),
            },
        );
        r.latest = Some(Latest {
            sent: sample.sent,
            received: sample.received,
            added_us,
            added: added_each,
            one_way: sample.one_way_us.is_some(),
        });
    }

    /// Moves the speeds on, `achieved` being the traffic each direction
    /// carried lately (kbit/s).
    pub fn step(&mut self, achieved: Pair<u32>, now: Duration) {
        let step = now.saturating_sub(self.stepped).min(MAX_STEP);
        self.stepped = now;
        let in_use = |s: Option<Shaped>, got: u32| s.is_some_and(|s| got >= s.bounds.in_use());
        let busy = Pair {
            down: in_use(self.down, achieved.down),
            up: in_use(self.up, achieved.up),
        };
        self.loaded = busy.down || busy.up;
        if self.idle(now) {
            return;
        }
        if self.hearing(now) {
            self.heard = now;
        } else {
            if now.saturating_sub(self.heard) >= SILENT {
                self.settle();
            }
            return;
        }
        // judged before either moves: a cut starts its direction afresh
        let delayed = Pair {
            down: self.delayed(self.down, |l| l.added.down, now),
            up: self.delayed(self.up, |l| l.added.up, now),
        };
        // "high": about all the shaper lets through is being used
        let full = |s: Option<Shaped>, got: u32| s.is_some_and(|s| got >= scaled(s.kbit, 3, 4));
        let high = Pair {
            down: full(self.down, achieved.down),
            up: full(self.up, achieved.up),
        };
        // Round trips alone can't say which way the delay is. Both ways
        // give it up then, but for one carrying under a tenth of the other:
        // a download's acknowledgements. (Were that one the queue after
        // all, the other's cuts soon bring the two near enough.)
        let told_apart =
            self.fresh(now).filter(|l| l.one_way).count() > self.fresh(now).count() / 2;
        let minor = Pair {
            down: !told_apart && achieved.down.saturating_mul(10) < achieved.up,
            up: !told_apart && achieved.up.saturating_mul(10) < achieved.down,
        };
        for (shaped, late, used, filled, got) in [
            (
                &mut self.down,
                delayed.down,
                busy.down && !minor.down,
                high.down,
                achieved.down,
            ),
            (
                &mut self.up,
                delayed.up,
                busy.up && !minor.up,
                high.up,
                achieved.up,
            ),
        ] {
            let Some(s) = shaped else { continue };
            // nothing yet from since its last cut: it waits to see
            let Some(late) = late else { continue };
            if late {
                if used {
                    s.lower(got, now);
                }
            } else if s.since_cut(now) >= HOLD_AFTER_CUT {
                if filled {
                    s.raise(step);
                } else {
                    s.relax(step);
                }
            }
        }
    }

    /// Falls asleep after [`IDLE_AFTER`] without traffic, and wakes with it.
    fn idle(&mut self, now: Duration) -> bool {
        if self.loaded {
            if self.asleep {
                self.asleep = false;
                // the reflectors get their time to answer again
                self.heard = now;
            }
            self.quiet_since = None;
        } else if !self.asleep {
            let since = *self.quiet_since.get_or_insert(now);
            if now.saturating_sub(since) >= IDLE_AFTER {
                self.asleep = true;
                self.settle();
                for r in &mut self.reflectors {
                    r.latest = None;
                }
            }
        }
        self.asleep
    }

    /// Puts both directions at their typical speed.
    fn settle(&mut self) {
        for s in [&mut self.down, &mut self.up].into_iter().flatten() {
            s.kbit = s.bounds.typical;
        }
    }

    fn fresh(&self, now: Duration) -> impl Iterator<Item = Latest> {
        self.reflectors
            .iter()
            .filter_map(|r| r.latest)
            .filter(move |l| now.saturating_sub(l.received) <= FRESH)
    }

    /// Whether the reflectors agree that a direction has delay: at least
    /// [`QUORUM`] of them, and half of those answering. Only probes sent
    /// since its last cut count, and until a quorum of them is in it's
    /// `None`. A one-way time also needs the round trip to show it, so a
    /// clock that was set doesn't pass for a queue.
    fn delayed(
        &self,
        shaped: Option<Shaped>,
        way: fn(&Latest) -> i64,
        now: Duration,
    ) -> Option<bool> {
        let shaped = shaped?;
        let (mut over, mut of) = (0_usize, 0_usize);
        for l in self.fresh(now) {
            if shaped.cut.is_some_and(|cut| l.sent <= cut) {
                continue;
            }
            of = of.saturating_add(1);
            if l.added_us > self.threshold_us && way(&l) > self.threshold_us {
                over = over.saturating_add(1);
            }
        }
        (of >= QUORUM).then(|| over >= QUORUM && over.saturating_mul(2) >= of)
    }
}

/// Traffic from a device's byte counters, over 200 ms or more.
#[derive(Debug, Clone, Default)]
pub struct Meter {
    last: Option<(Duration, u64)>,
    kbit: u32,
}

impl Meter {
    const WINDOW: Duration = Duration::from_millis(200);

    /// The kbit/s up to `now`, the counter standing at `bytes`. A counter
    /// that went back (the device was made again) reads as nothing.
    pub fn read(&mut self, bytes: u64, now: Duration) -> u32 {
        let Some((then, before)) = self.last else {
            self.last = Some((now, bytes));
            return 0;
        };
        let passed = now.saturating_sub(then);
        if passed >= Self::WINDOW {
            // bytes * 8 / ms = kbit/s
            let kbit = u128::from(bytes.saturating_sub(before))
                .saturating_mul(8)
                .checked_div(passed.as_millis())
                .unwrap_or(0);
            self.kbit = u32::try_from(kbit).unwrap_or(u32::MAX);
            self.last = Some((now, bytes));
        }
        self.kbit
    }
}
