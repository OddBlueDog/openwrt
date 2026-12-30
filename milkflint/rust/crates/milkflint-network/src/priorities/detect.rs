//! The only clock is the caller's monotonic clock, in milliseconds.
//! No packet capture. Keep at most 16 two-second samples per live tuple.
use std::cell::LazyCell;
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;

use serde::Serialize;

use super::policy::{Mode, Policy};

// Two polls plus a little jitter. Beyond this the counters start afresh.
const MAX_GAP_MS: u64 = 4500;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, PartialOrd, Ord)]
pub(super) struct Flow {
    pub(super) src: IpAddr,
    pub(super) dst: IpAddr,
    pub(super) udp: bool,
    pub(super) sport: u16,
    pub(super) dport: u16,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Sample {
    pub(super) ms: u64,
    pub(super) up: u64,
    pub(super) down: u64,
}

impl Sample {
    const fn difference(self, old: Self) -> Self {
        Self {
            ms: self.ms.saturating_sub(old.ms),
            up: self.up.saturating_sub(old.up),
            down: self.down.saturating_sub(old.down),
        }
    }

    const fn moving(self) -> bool {
        self.down != 0 || self.up != 0
    }

    fn down_bps(self) -> u64 {
        self.down
            .saturating_mul(8000)
            .checked_div(self.ms)
            .unwrap_or(0)
    }

    const fn regular(self) -> bool {
        self.ms >= 1500 && self.ms <= 3000
    }

    /// Mostly one way, as a download and its ACKs are.
    const fn one_way(self) -> bool {
        self.down >= self.up.saturating_mul(4)
    }
}

#[derive(Debug, Default)]
struct Track {
    // This connection's totals at each sample: the kernel's counters with
    // every drain bridged (advance()), so they never decrease.
    points: VecDeque<Sample>,
    // The kernel's own counters at the last sample, to tell a drain by.
    raw_up: u64,
    raw_down: u64,
    last_move: u64,
    // Bytes since a clean baseline, independent of the bounded rate
    // history. A slow transfer may take more than 16 polls to reach 32 MiB.
    download_bytes: u64,
    download_intervals: u8,
    large: bool,
    peer_until: u64,
}

impl Track {
    /// Takes a sample of the kernel's counters. Returns the same moment in
    /// this connection's own totals, and what moved since the sample before.
    fn advance(&mut self, raw: Sample) -> (Sample, Sample) {
        let old = self.points.back().copied();
        let gap = old.map_or(0, |old| raw.ms.saturating_sub(old.ms));
        let (s, delta) = match old {
            Some(old) if (1..=MAX_GAP_MS).contains(&gap) => {
                // An accounting collector reads the counters and zeroes them
                // (nlbwmon, every 30 seconds as shipped). It zeroes both of
                // a connection's together, so what they show now moved since
                // then: less than the whole interval's, by the same part of
                // it each way. The connection is the one it was, so its
                // history and any decision stand. A connection that closed
                // is gone from a sample first (Detector::update()).
                let drained = raw.up < self.raw_up || raw.down < self.raw_down;
                let since = |now: u64, before: u64| {
                    if drained {
                        now
                    } else {
                        now.saturating_sub(before)
                    }
                };
                let delta = Sample {
                    ms: gap,
                    up: since(raw.up, self.raw_up),
                    down: since(raw.down, self.raw_down),
                };
                let s = Sample {
                    ms: raw.ms,
                    up: old.up.saturating_add(delta.up),
                    down: old.down.saturating_add(delta.down),
                };
                (s, delta)
            }
            // The first sample, a clock that went back or a missed scan:
            // nothing earlier can be measured against this one.
            _ => {
                *self = Self::default();
                (raw, Sample::default())
            }
        };
        self.raw_up = raw.up;
        self.raw_down = raw.down;
        if s.ms.saturating_sub(self.last_move) >= 10_000 {
            self.clear_download();
            self.peer_until = 0;
        }
        if delta.ms > 0 {
            self.download_bytes = self.download_bytes.saturating_add(delta.down);
            self.download_intervals = self.download_intervals.saturating_add(1);
        }
        if delta.moving() {
            self.last_move = s.ms;
        }
        if self.points.len() >= 16 {
            let _old = self.points.pop_front();
        }
        self.points.push_back(s);
        (s, delta)
    }

    fn seen_within(&self, now: u64, ms: u64) -> bool {
        self.points
            .back()
            .is_some_and(|last| now.saturating_sub(last.ms) <= ms)
    }

    const fn clear_download(&mut self) {
        self.large = false;
        self.download_bytes = 0;
        self.download_intervals = 0;
    }

    fn window(&self, s: Sample, ms: u64) -> Sample {
        let first = self
            .points
            .iter()
            .rev()
            .find(|p| s.ms.saturating_sub(p.ms) >= ms)
            .or_else(|| self.points.front());
        s.difference(first.copied().unwrap_or(s))
    }
}

// Work in bits/s, not bytes per poll. The clock can jitter, and rounding
// every parallel connection to whole Mbit/s would lose the smaller ones.
#[derive(Default)]
struct Band {
    bps: u64,
    bytes: u64,
    peak: u64,
    count: usize,
}

impl Band {
    fn measured(bps: u64, bytes: u64, line: u64) -> Self {
        // A small unrelated request on the same server must earn its own
        // place in the group. Never let it borrow a big sibling's rate.
        if bytes >= MIB && bps.saturating_mul(100) >= line {
            Self {
                bps,
                bytes,
                peak: bps,
                count: 1,
            }
        } else {
            Self::default()
        }
    }

    // A single dominant socket must qualify on its own. Require at
    // least a fifth of the group's rate from the remaining sockets.
    const fn parallel(&self) -> bool {
        self.count >= 3 && self.peak.saturating_mul(5) <= self.bps.saturating_mul(4)
    }

    fn add(&mut self, other: &Self) {
        self.peak = self.peak.max(other.peak);
        self.bps = self.bps.saturating_add(other.bps);
        self.bytes = self.bytes.saturating_add(other.bytes);
        self.count = self.count.saturating_add(other.count);
    }
}

#[derive(Default)]
struct Windows<T> {
    fast: T,
    steady: T,
}

type Download = Windows<Band>;

impl Download {
    fn add(&mut self, other: &Self) {
        self.fast.add(&other.fast);
        self.steady.add(&other.steady);
    }

    const fn fast_enough(&self, line: u64) -> bool {
        self.fast.bytes >= 32 * MIB && self.fast.bps.saturating_mul(5) >= line.saturating_mul(3)
    }

    const fn steady_enough(&self, line: u64) -> bool {
        self.steady.bps.saturating_mul(4) >= line
    }
}

impl Track {
    // Never combine the peak of one socket with a different socket's
    // trough. Estimate the sustained contribution of each *before* adding.
    fn download(&mut self, s: Sample, delta: Sample, line: u64) -> Download {
        let mut evidence = Download::default();
        let mut history = self
            .points
            .iter()
            .rev()
            .skip(1)
            .take(usize::from(self.download_intervals));
        let (Some(&last), Some(&before)) = (history.next(), history.next()) else {
            return evidence;
        };
        let prev = last.difference(before);
        // Two successive substantial reverse samples indicate a change of
        // use (e.g. a call inside a tunnel). Forget file evidence only.
        let duplex = |d: Sample| d.up >= 16 * 1024 && !d.one_way();
        if duplex(delta) && duplex(prev) {
            self.clear_download();
            return evidence;
        }
        if !delta.one_way() {
            return evidence;
        }

        let strong = |d: Sample| d.regular() && d.down >= d.up.saturating_mul(8);
        if strong(delta) && strong(prev) {
            let floor = delta.down_bps().min(prev.down_bps());
            let bytes = floor.saturating_mul(s.difference(before).ms) / 8000;
            evidence.fast = Band::measured(floor, bytes, line);
        }
        self.large |= evidence.fast_enough(line);
        if self.download_intervals < 4 || self.download_bytes < MIB {
            return evidence;
        }

        // A high mean alone lets one video segment carry a whole window.
        // Discount spikes by capping the mean at twice the second-lowest
        // rate (tolerate one stall) and twice the current rate (still busy).
        let mut low = u64::MAX;
        let mut second = u64::MAX;
        let mut end = s;
        let mut measured = false;
        for (i, &start) in self
            .points
            .iter()
            .rev()
            .skip(1)
            .take(usize::from(self.download_intervals))
            .enumerate()
        {
            let part = end.difference(start);
            end = start;
            let rate = if part.one_way() { part.down_bps() } else { 0 };
            second = second.min(low.max(rate));
            low = low.min(rate);
            let span = s.difference(start);
            if !measured && span.ms >= 10_000 && i >= 3 {
                measured = true;
                if span.one_way() {
                    let bps = span
                        .down_bps()
                        .min(second.min(delta.down_bps()).saturating_mul(2));
                    evidence.steady = Band::measured(bps, span.down, line);
                }
                self.large |= self.download_bytes >= 32 * MIB && evidence.steady_enough(line);
            }
            if measured && (self.large || low.saturating_mul(2) < line) {
                break;
            }
            // A slow line might never deliver 32 MiB between accounting
            // resets. Require half the line in *every* interval instead.
            if span.ms >= 16_000 && span.down >= 4 * MIB && low.saturating_mul(2) >= line {
                self.large = true;
                break;
            }
        }
        evidence
    }
}

#[derive(Debug, Serialize)]
pub(super) struct Hit {
    #[serde(flatten)]
    pub(super) flow: Flow,
    pub(super) p2p: bool,
    pub(super) download: bool,
    pub(super) background: bool,
    pub(super) bytes: u64,
    pub(super) remaining_ms: u64,
}

#[derive(Debug, Default)]
pub(super) struct Detector {
    movement: bool,
    tracks: HashMap<Flow, Track>,
}

#[derive(Default, Clone, Copy)]
struct Pace {
    up: u64,
    down: u64,
}

impl Pace {
    fn of(d: Sample) -> Self {
        Self {
            up: d.up.saturating_mul(8000).checked_div(d.ms).unwrap_or(0),
            down: d.down_bps(),
        }
    }

    fn min(self, other: Self) -> Self {
        Self {
            up: self.up.min(other.up),
            down: self.down.min(other.down),
        }
    }

    const fn doubled(self) -> Self {
        Self {
            up: self.up.saturating_mul(2),
            down: self.down.saturating_mul(2),
        }
    }

    fn enough(self, min_bps: u64) -> bool {
        self.up.max(self.down) >= min_bps
    }
}

#[derive(Default)]
struct Tally {
    count: usize,
    credited: Pace,
}

impl Tally {
    // Count an IP once across all its ports. Increment the total only
    // by the credit still available to that IP. No per-flow rescan.
    fn add(&mut self, peer: &mut Pace, pace: Pace, cap: u64) {
        if peer.up == 0 && peer.down == 0 {
            self.count = self.count.saturating_add(1);
        }
        let credit = |used: &mut u64, total: &mut u64, rate: u64| {
            let extra = rate.min(cap.saturating_sub(*used));
            *used = used.saturating_add(extra);
            *total = total.saturating_add(extra);
        };
        credit(&mut peer.up, &mut self.credited.up, pace.up);
        credit(&mut peer.down, &mut self.credited.down, pace.down);
    }

    fn passes(&self, bar: Bar) -> bool {
        self.count >= bar.peers && self.credited.enough(bar.floor)
    }
}

/// One value for each of a swarm's three tests: the early one, the ordinary
/// one, and the one that holds a swarm already found.
#[derive(Default)]
struct Tests<T> {
    fast: T,
    steady: T,
    hold: T,
}

impl Tests<bool> {
    const fn any(&self) -> bool {
        self.fast || self.steady || self.hold
    }
}

// A swarm moved to Background is squeezed by exactly the traffic it gives
// way to: its pace falls below what it took to be found. Judged again by
// that pace, it would lose its mark after ten seconds, speed up as Normal
// traffic, be found and squeezed again, for as long as the line stays busy.
// So one already found is held at a quarter of the pace, by half the peers.
// A game's lobby that once looked like a swarm falls below that too, and is
// let go: holding by the peers alone would keep it for the whole session.
const HOLD: u64 = 4;

/// What makes a swarm, from the policy: for the ordinary test. The early
/// one asks twice the pace, the holding one a quarter of it.
#[derive(Clone, Copy)]
struct Bar {
    peers: usize,
    /// The group's pace one way, bits/s.
    floor: u64,
    /// The least one connection must move to count: a tenth of an even
    /// share. Keepalives fall under it.
    each: u64,
    /// The most one remote address may add to the group's pace.
    cap: u64,
}

impl Bar {
    fn of(policy: &Policy) -> Self {
        let floor = policy.swarm_kbit.saturating_mul(1000);
        let count = u64::try_from(policy.swarm_peers).unwrap_or(u64::MAX);
        // Require meaningful traffic from at least a third of the
        // requested peers, and always from more than one address.
        let contributors = count.div_ceil(3).max(2);
        Self {
            peers: policy.swarm_peers,
            floor,
            each: floor.div_ceil(count.saturating_mul(10).max(1)),
            cap: floor.div_ceil(contributors),
        }
    }

    const fn early(self) -> Self {
        Self {
            peers: self.peers,
            floor: self.floor.saturating_mul(2),
            each: self.each.saturating_mul(2),
            cap: self.cap.saturating_mul(2),
        }
    }

    fn hold(self) -> Self {
        Self {
            peers: self.peers.div_ceil(2),
            floor: self.floor / HOLD,
            each: (self.each / HOLD).max(1),
            cap: self.cap / HOLD,
        }
    }
}

#[derive(Default)]
struct Swarm {
    remotes: HashMap<IpAddr, Tests<Pace>>,
    tally: Tests<Tally>,
    /// One of its connections is marked now.
    held: bool,
}

impl Swarm {
    fn add(&mut self, dst: IpAddr, rates: &Tests<Pace>, member: &Tests<bool>, bar: Bar) {
        let remote = self.remotes.entry(dst).or_default();
        if member.fast {
            self.tally
                .fast
                .add(&mut remote.fast, rates.fast, bar.early().cap);
        }
        if member.steady {
            self.tally
                .steady
                .add(&mut remote.steady, rates.steady, bar.cap);
        }
        if member.hold {
            self.tally
                .hold
                .add(&mut remote.hold, rates.hold, bar.hold().cap);
        }
    }

    /// Whether a connection that passed these tests on its own belongs to a
    /// group that passes them too.
    fn takes(&self, member: &Tests<bool>, bar: Bar) -> bool {
        (member.fast && self.tally.fast.passes(bar.early()))
            || (member.steady && self.tally.steady.passes(bar))
            || (member.hold && self.held && self.tally.hold.passes(bar.hold()))
    }
}

impl Track {
    /// A connection's pace for each of a swarm's tests. `marked`: it is one
    /// of a swarm's now.
    fn peer_rates(&self, s: Sample, delta: Sample, marked: bool) -> Tests<Pace> {
        let mut rates = Tests::default();
        let Some(&before) = self.points.iter().rev().nth(2) else {
            return rates;
        };
        let pair = s.difference(before);
        let prev = pair.difference(delta);
        let active = |d: Sample| d.up > 0 && d.down > 0 && d.up.saturating_add(d.down) >= 10 * 1024;
        let current = Pace::of(delta);
        if delta.regular() && prev.regular() && active(pair) {
            // The same direction must be busy in both intervals.
            rates.fast = current.min(Pace::of(prev));
        }
        let ten = self.window(s, 10_000);
        if ten.ms >= 10_000 {
            // Test each of the last two polls against the earlier part
            // separately. Averaging the pair admits alternating bursts
            // and keepalives whenever the newest poll is the busy one.
            let earlier = ten.difference(pair);
            let sustained = current.min(Pace::of(prev)).min(Pace::of(earlier));
            let pace = Pace::of(ten).min(sustained.doubled());
            if active(ten) {
                rates.steady = pace;
            }
            // Background can starve one peer's packets for seconds while
            // the device goes on sending to it. Replies make a peer; a
            // marked one need only keep moving to stay with its swarm.
            if marked || active(ten) {
                rates.hold = pace;
            }
        }
        rates
    }
}

impl Flow {
    const fn swarm(self) -> (IpAddr, bool, u16) {
        (self.src, self.udp, self.sport)
    }

    const fn server(self) -> (IpAddr, IpAddr, bool, u16) {
        (self.src, self.dst, self.udp, self.dport)
    }
}

struct Candidate {
    flow: Flow,
    delta: Sample,
    ms: u64,
    peer: Tests<bool>,
    file: Windows<bool>,
}

const MIB: u64 = 1024 * 1024;

impl Detector {
    pub(super) const fn moved(&self) -> bool {
        self.movement
    }

    /// Forgets the connections that have closed. Returns those only missing
    /// from this sample, taken at `ms`.
    fn sweep(
        &mut self,
        ms: u64,
        samples: &mut HashMap<Flow, Sample>,
        read_again: impl FnOnce() -> HashMap<Flow, Sample>,
    ) -> Vec<Flow> {
        // The kernel's table is read in pages, and a connection opening or
        // closing between two of them can hide another from this pass or
        // show it twice (the reader then leaves it out). One missed sample
        // is not a close: the connection keeps its history, its decision
        // and what is left of its lease for the next. A tuple opened again
        // within that sample would take them over; a client does not reuse
        // a port that soon, and a new TCP connection's SYN passes the mark
        // anyway.
        // The same live download can be absent twice. Before dropping a
        // classification, check once more while the gap can still be
        // bridged. One extra pass serves all missing tuples and never
        // replaces a reading we already have. A failed retry adds none.
        let again = LazyCell::new(read_again);
        let mut missed = Vec::new();
        self.tracks.retain(|f, t| {
            if samples.contains_key(f) {
                return true;
            }
            if t.seen_within(ms, 2500) {
                missed.push(*f);
                return true;
            }
            if (t.large || t.peer_until > ms)
                && t.seen_within(ms, MAX_GAP_MS)
                && let Some(counter) = again.get(f)
            {
                let _new = samples.insert(*f, *counter);
                return true;
            }
            false
        });
        missed
    }

    /// For tests: a sample's time is its connections'. An empty one comes
    /// long after the last, so every connection has closed.
    #[cfg(test)]
    pub(super) fn update(&mut self, policy: &Policy, samples: HashMap<Flow, Sample>) -> Vec<Hit> {
        let ms = samples.values().next().map_or(u64::MAX, |s| s.ms);
        self.sample(policy, ms, samples, HashMap::new)
    }

    /// The connections' counters read at `now`.
    pub(super) fn sample(
        &mut self,
        policy: &Policy,
        now: u64,
        mut samples: HashMap<Flow, Sample>,
        read_again: impl FnOnce() -> HashMap<Flow, Sample>,
    ) -> Vec<Hit> {
        self.movement = false;
        let missed = self.sweep(now, &mut samples, read_again);
        let mut peers = HashMap::<_, Swarm>::new();
        let mut downloads = HashMap::<_, Download>::new();
        let line = policy.kbit.saturating_mul(1000);
        let bar = Bar::of(policy);
        let mut active = Vec::new();
        for (flow, raw) in samples {
            let track = self.tracks.entry(flow).or_default();
            let (s, delta) = track.advance(raw);
            self.movement |= delta.moving();
            let marked = policy.p2p != Mode::Off && track.peer_until > s.ms;
            if !delta.moving() && !track.large && !marked {
                continue;
            }
            if marked {
                peers.entry(flow.swarm()).or_default().held = true;
            }
            let mut peer = Tests::default();
            if delta.moving() && policy.p2p != Mode::Off && !(flow.udp && flow.dport == 443) {
                let rates = track.peer_rates(s, delta, marked);
                peer.fast = rates.fast.enough(bar.early().each);
                peer.steady = rates.steady.enough(bar.each);
                peer.hold = rates.hold.enough(bar.hold().each);
                if peer.any() {
                    peers
                        .entry(flow.swarm())
                        .or_default()
                        .add(flow.dst, &rates, &peer, bar);
                }
            }
            if track.large && !delta.one_way() {
                let recent = track.window(s, 30_000);
                if recent.ms >= 10_000 && !recent.one_way() {
                    track.clear_download();
                }
            }
            let mut file = Windows::default();
            if policy.downloads != Mode::Off && delta.moving() {
                let evidence = track.download(s, delta, line);
                file.fast = evidence.fast.count > 0;
                file.steady = evidence.steady.count > 0;
                if file.fast || file.steady {
                    downloads.entry(flow.server()).or_default().add(&evidence);
                }
            }
            active.push(Candidate {
                flow,
                delta,
                ms: s.ms,
                peer,
                file,
            });
        }

        let mut hits = Vec::new();
        for Candidate {
            flow,
            delta,
            ms,
            peer,
            file,
        } in active
        {
            let track = self.tracks.entry(flow).or_default();
            // Only a fresh group decision renews the swarm lease. A lone
            // remaining socket cannot keep itself marked indefinitely.
            if peer.any()
                && peers
                    .get(&flow.swarm())
                    .is_some_and(|g| g.takes(&peer, bar))
            {
                track.peer_until = ms.saturating_add(10_000);
            }
            track.large |= (file.fast || file.steady)
                && downloads.get(&flow.server()).is_some_and(|g| {
                    (file.fast && g.fast.parallel() && g.fast_enough(line))
                        || (file.steady && g.steady.parallel() && g.steady_enough(line))
                });
            if let Some(hit) = track.hit(policy, flow, delta, ms) {
                hits.push(hit);
            }
        }
        for flow in missed {
            let held = self
                .tracks
                .get(&flow)
                .and_then(|track| track.hit(policy, flow, Sample::default(), now));
            hits.extend(held);
        }
        hits.sort_unstable_by_key(|h| (std::cmp::Reverse(h.bytes), h.flow));
        hits
    }
}

impl Track {
    fn hit(&self, policy: &Policy, flow: Flow, delta: Sample, ms: u64) -> Option<Hit> {
        let p2p = self.peer_until > ms && policy.p2p != Mode::Off;
        let download = self.large && policy.downloads != Mode::Off;
        if !p2p && !download {
            return None;
        }
        let file_bg = download && !flow.udp && policy.downloads == Mode::Background;
        let peer_bg = p2p && policy.p2p == Mode::Background;
        // An observed file must not extend an expiring P2P mark, or vice versa.
        let remaining_ms = if file_bg || (download && !peer_bg) {
            10_000_u64.saturating_sub(ms.saturating_sub(self.last_move))
        } else {
            self.peer_until.saturating_sub(ms)
        };
        // An element with no time left would be one that never expires.
        if remaining_ms == 0 {
            return None;
        }
        Some(Hit {
            flow,
            p2p,
            download,
            remaining_ms,
            background: file_bg || peer_bg,
            bytes: delta.up.saturating_add(delta.down),
        })
    }
}
