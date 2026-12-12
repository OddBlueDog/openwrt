//! The only clock is the caller's monotonic clock, in milliseconds.
//! No packet capture. Keep at most 16 two-second samples per live tuple.
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::IpAddr;

use serde::Serialize;

use super::policy::{Mode, Policy};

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

    const fn heavy(self, kbit: u64) -> bool {
        self.ms >= 10_000
            && self.down >= self.up.saturating_mul(4)
            && self.down.saturating_mul(32) >= kbit.saturating_mul(self.ms)
    }

    /// Ten seconds at `kbit` or more, one way.
    const fn busy(self, kbit: u64) -> bool {
        let most = if self.up > self.down {
            self.up
        } else {
            self.down
        };
        self.ms >= 10_000 && most.saturating_mul(8) >= kbit.saturating_mul(self.ms)
    }

    /// Mostly one way, as a download and its ACKs are.
    const fn one_way(self) -> bool {
        self.down >= self.up.saturating_mul(4)
    }
}

// Many peers on one local port is also how a game's lobby looks, at a few
// hundred kbit/s in all. A swarm counts once its connections together move
// the policy's swarm_kbit, one way, over ten seconds: below it there is
// nothing to yield.

#[derive(Debug, Default)]
struct Track {
    points: VecDeque<Sample>,
    last_move: u64,
    large: bool,
    peer: bool,
}

impl Track {
    fn advance(&mut self, s: Sample) -> Sample {
        if let Some(old) = self.points.back()
            && (s.ms <= old.ms
                || s.ms.saturating_sub(old.ms) > 4500
                || s.up < old.up
                || s.down < old.down)
        {
            *self = Self::default();
        }
        let delta = s.difference(self.points.back().copied().unwrap_or(s));
        if s.ms.saturating_sub(self.last_move) >= 10_000 {
            self.large = false;
            self.peer = false;
        }
        if delta.moving() {
            self.last_move = s.ms;
        }
        if self.points.len() >= 16 {
            let _old = self.points.pop_front();
        }
        self.points.push_back(s);
        delta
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

#[derive(Default)]
struct Group {
    count: usize,
    sum: Sample,
}

impl Group {
    fn add(&mut self, window: Sample) {
        self.count = self.count.saturating_add(1);
        self.sum.ms = self.sum.ms.max(window.ms);
        self.sum.up = self.sum.up.saturating_add(window.up);
        self.sum.down = self.sum.down.saturating_add(window.down);
    }
}

const MIB: u64 = 1024 * 1024;

impl Detector {
    pub(super) const fn moved(&self) -> bool {
        self.movement
    }
    pub(super) fn update(&mut self, policy: &Policy, samples: HashMap<Flow, Sample>) -> Vec<Hit> {
        self.movement = false;
        self.tracks.retain(|f, _| samples.contains_key(f));
        let mut peers = HashMap::<_, (HashSet<_>, Group)>::new();
        let mut downloads = HashMap::<_, Group>::new();
        let mut active = Vec::new();
        for (f, s) in samples {
            let track = self.tracks.entry(f).or_default();
            let delta = track.advance(s);
            self.movement |= delta.moving();
            let swarm = (f.src, f.udp, f.sport);
            let server = (f.src, f.dst, f.udp, f.dport);
            let recent = track.window(s, 30_000);
            let ten = track.window(s, 10_000);
            let peer = policy.p2p != Mode::Off
                && !(f.udp && f.dport == 443)
                && recent.up > 0
                && recent.down > 0
                && recent.up.saturating_add(recent.down) >= 10240;
            if peer {
                let (remotes, together) = peers.entry(swarm).or_default();
                let _new = remotes.insert(f.dst);
                together.add(ten);
            }
            // A download stays mostly one way however slow it gets. A
            // connection that turns two-way (a tunnel now carrying a call)
            // is no longer one, whatever it carried earlier.
            if track.large && recent.ms >= 10_000 && !recent.one_way() {
                track.large = false;
            }
            // Keep the unexpired part of an existing decision during
            // a short pause. Never renew it on a static counter.
            if !delta.moving() && !track.large && !track.peer {
                continue;
            }
            let remaining_ms = 10_000_u64.saturating_sub(s.ms.saturating_sub(track.last_move));
            let member = policy.downloads != Mode::Off
                && delta.down > 0
                && s.down >= MIB
                && ten.ms >= 10_000;
            if member {
                downloads.entry(server).or_default().add(ten);
                track.large |= s.down >= 32 * MIB && ten.heavy(policy.kbit);
            }
            active.push((
                f,
                delta,
                peer && delta.moving(),
                member,
                swarm,
                server,
                remaining_ms,
            ));
        }
        let mut hits = Vec::new();
        for (flow, delta, peer, member, swarm, server, remaining_ms) in active {
            let Some(track) = self.tracks.get_mut(&flow) else {
                continue;
            };
            track.peer |= peer
                && peers.get(&swarm).is_some_and(|(remotes, together)| {
                    remotes.len() >= policy.swarm_peers && together.sum.busy(policy.swarm_kbit)
                });
            track.large |= member
                && downloads
                    .get(&server)
                    .is_some_and(|g| g.count >= 3 && g.sum.heavy(policy.kbit));
            let p2p = track.peer && policy.p2p != Mode::Off;
            let download = track.large && policy.downloads != Mode::Off;
            if p2p || download {
                hits.push(Hit {
                    flow,
                    p2p,
                    download,
                    background: p2p && policy.p2p == Mode::Background
                        || download && !flow.udp && policy.downloads == Mode::Background,
                    remaining_ms,
                    bytes: delta.up.saturating_add(delta.down),
                });
            }
        }
        hits.sort_unstable_by_key(|h| (std::cmp::Reverse(h.bytes), h.flow));
        hits
    }
}
