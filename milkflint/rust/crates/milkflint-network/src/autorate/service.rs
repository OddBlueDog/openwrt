//! The lines as they are on the router: which have a CAKE, what they carry,
//! and the speed each CAKE is set to. Synchronous: the sockets and the
//! timing are the caller's.

use std::fmt::Display;
use std::io;
use std::net::Ipv4Addr;
use std::time::Duration;

use milkflint_core::Failing;
use milkflint_sys::Root;
use milkflint_sys::netlink::cake::{self, Cake};
use milkflint_sys::uci::{Package, Section, Uci};
use tracing::{info, warn};

use super::config::{self, Line};
use super::model::{Controller, Meter, Pair};
use super::probe::{Now, Prober};
use super::wire::{self, State, Status};

/// How often probes go out on a line in use.
pub const TICK: Duration = Duration::from_millis(100);
/// How often the settings and the qdiscs are looked at again; also the pace
/// while every line is idle.
pub const REFRESH: Duration = Duration::from_secs(2);
/// kbit/s to bytes a second.
const BYTES_PER_KBIT: u64 = 125;

/// The kernel's qdiscs.
pub trait Shaper {
    /// Every device's root CAKE.
    ///
    /// # Errors
    /// They can't be listed.
    fn cakes(&mut self) -> io::Result<Vec<Cake>>;

    /// Changes one's speed, bytes a second.
    ///
    /// # Errors
    /// It's gone, or another one now.
    fn set_rate(&mut self, cake: &Cake, rate: u64) -> io::Result<()>;
}

/// Over rtnetlink.
#[derive(Debug, Clone, Copy, Default)]
pub struct Netlink;

impl Shaper for Netlink {
    fn cakes(&mut self) -> io::Result<Vec<Cake>> {
        cake::all()
    }

    fn set_rate(&mut self, cake: &Cake, rate: u64) -> io::Result<()> {
        cake::set_rate(cake, rate)
    }
}

/// A probe to send out through `device`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    pub device: String,
    /// The device's index: another one, and the socket is of no use.
    pub ifindex: u32,
    pub to: Ipv4Addr,
    pub packet: Vec<u8>,
}

/// One direction's CAKE.
#[derive(Debug, Clone, Copy, Default)]
struct Queue {
    cake: Option<Cake>,
    /// The speed it has, kbit/s.
    kbit: u32,
    /// When it last refused another one.
    refused: Option<Duration>,
}

impl Queue {
    fn new(cake: Option<Cake>) -> Self {
        let kbit = cake.map_or(0, |c| kbit_of(c.rate));
        Self {
            cake,
            kbit,
            refused: None,
        }
    }

    fn identity(self) -> Option<(u32, u32, cake::Kind)> {
        self.cake.map(|c| (c.ifindex, c.handle, c.kind))
    }

    /// The queue must still belong to the same qdisc and still be safe to change.
    fn current(self, cakes: &[Cake]) -> Option<Cake> {
        let old = self.cake?;
        cakes.iter().copied().find(|c| {
            (c.ifindex, c.handle, c.kind) == (old.ifindex, old.handle, old.kind)
                && !c.autorate
                && !c.size_table
                && c.rate > 0
        })
    }
}

fn kbit_of(rate: u64) -> u32 {
    rate.checked_div(BYTES_PER_KBIT)
        .and_then(|k| u32::try_from(k).ok())
        .unwrap_or(u32::MAX)
}

#[derive(Debug)]
struct Running {
    config: Line,
    ifindex: u32,
    /// Where its probes go out ([`Engine::probe_target`]).
    probe_device: String,
    probe_ifindex: u32,
    down: Queue,
    up: Queue,
    /// A CAKE of its can't be changed.
    unsupported: bool,
    controller: Controller,
    prober: Prober,
    meters: Pair<Meter>,
    probe_due: Duration,
}

impl Running {
    const fn shaped(&self) -> bool {
        self.down.cake.is_some() || self.up.cake.is_some()
    }

    fn state(&self, now: Duration) -> State {
        if !self.shaped() {
            if self.unsupported {
                State::Unsupported
            } else {
                State::Waiting
            }
        } else if !self.controller.probing() {
            State::Idle
        } else if self.controller.hearing(now) {
            State::Measuring
        } else {
            State::NoReply
        }
    }
}

/// Whether a CAKE's speed is far enough from what's wanted to be worth a
/// change: by a fiftieth, or short of one of the set speeds.
fn worth_setting(has: u32, wanted: u32, marks: [u32; 3]) -> bool {
    has != wanted
        && (u64::from(has.abs_diff(wanted)) * 50 > u64::from(has) || marks.contains(&wanted))
}

#[derive(Debug)]
pub struct Engine<S> {
    root: Root,
    shaper: S,
    lines: Vec<Running>,
    /// A new identifier for each controller, including those sharing a socket.
    probe_id: u16,
    /// A change was refused: look again at once.
    stale: bool,
    /// What can't be read, which each look tries again.
    failing: Failing<&'static str>,
}

impl<S: Shaper> Engine<S> {
    pub const fn new(root: Root, shaper: S) -> Self {
        Self {
            root,
            shaper,
            lines: Vec::new(),
            probe_id: 0,
            stale: false,
            failing: Failing::new(),
        }
    }

    /// What `read` gave; that it couldn't is logged once, until it can.
    fn read<T, E: Display>(&mut self, what: &'static str, read: Result<T, E>) -> Option<T> {
        match read {
            Ok(got) => {
                self.failing.worked(&what);
                Some(got)
            }
            Err(e) => {
                if self.failing.news(what, e.to_string()) {
                    warn!("{what}: {e}");
                }
                None
            }
        }
    }

    fn sqm(&mut self) -> Option<Package> {
        let sqm = Uci::new(self.root.clone()).load("sqm");
        self.read("sqm's settings", sqm)?
    }

    fn ifindex(&self, device: &str) -> Option<u32> {
        self.root
            .read_line(format!("/sys/class/net/{device}/ifindex"))?
            .parse()
            .ok()
    }

    fn counter(&self, device: &str, name: &str) -> Option<u64> {
        self.root
            .read_line(format!("/sys/class/net/{device}/statistics/{name}"))
            .and_then(|n| n.parse().ok())
    }

    fn network(&self) -> io::Result<Option<Package>> {
        Uci::new(self.root.clone()).load("network")
    }

    /// Where the probes go out for the queue on `device`: the connection that
    /// runs over it, when that isn't `device` itself (`PPPoE` on the port or a
    /// VLAN of it, or a tagged line), as the port has no way to the internet.
    fn probe_target(&self, network: Option<&Package>, device: &str, ifindex: u32) -> (String, u32) {
        let itself = || (device.to_owned(), ifindex);
        let Some(net) = network else {
            return itself();
        };
        let vlan = format!("{device}.");
        // the interfaces that are on, over the port or a VLAN of it
        let over: Vec<(&Section, &str)> = net
            .of_type("interface")
            .map(|(_, s)| s)
            .filter(|s| s.get_str("disabled") != Some("1"))
            .filter_map(|s| Some((s, s.get_str("device")?)))
            .filter(|(_, d)| *d == device || d.starts_with(&vlan))
            .collect();
        let is_pppoe = |s: &Section| s.get_str("proto") == Some("pppoe");
        // PPPoE first: an address on the port beside it is the modem's page
        over.iter()
            .filter(|(s, _)| is_pppoe(s))
            .map(|(s, _)| {
                s.get_str("pppname")
                    .map_or_else(|| format!("pppoe-{}", s.name), str::to_owned)
            })
            .chain(
                over.iter()
                    .any(|(s, d)| *d == device && !is_pppoe(s))
                    .then(|| device.to_owned()),
            )
            .chain(over.iter().map(|(_, d)| (*d).to_owned()))
            .find_map(|d| self.ifindex(&d).map(|i| (d, i)))
            .unwrap_or_else(itself)
    }

    pub const fn stale(&self) -> bool {
        self.stale
    }

    /// Where the probes of the lines that may be shaped go out.
    pub fn devices(&self) -> impl Iterator<Item = (&str, u32)> {
        self.lines
            .iter()
            .map(|l| (l.probe_device.as_str(), l.probe_ifindex))
    }

    /// Whether any line is being probed.
    pub fn awake(&self) -> bool {
        self.lines
            .iter()
            .any(|l| l.shaped() && l.controller.probing())
    }

    /// Takes in the settings and the qdiscs as they are now. A line whose
    /// settings, device or qdiscs are new starts afresh at its typical
    /// speeds; a speed something else set is set again at the next step.
    pub fn refresh(&mut self, now: Now) {
        self.stale = false;
        let cakes = self.shaper.cakes();
        let Some(cakes) = self.read("the qdiscs", cakes) else {
            return;
        };
        // unreadable settings say nothing: keep on with what was read
        let (Some(sqm), Ok(network)) = (self.sqm(), self.network()) else {
            return;
        };
        let mut old = std::mem::take(&mut self.lines);
        for config in config::lines(&sqm) {
            if self.lines.iter().any(|l| l.config.device == config.device) {
                continue;
            }
            let ifindex = self.ifindex(&config.device).unwrap_or(0);
            let (probe_device, probe_ifindex) =
                self.probe_target(network.as_ref(), &config.device, ifindex);
            let mut unsupported = false;
            let mut cake_on = |index: Option<u32>, wanted: bool| {
                let found = cakes
                    .iter()
                    .find(|c| wanted && Some(c.ifindex) == index)
                    .copied();
                let usable = found.filter(|c| !c.autorate && !c.size_table && c.rate > 0);
                unsupported |= found.is_some() && usable.is_none();
                usable
            };
            let down = Queue::new(cake_on(
                self.ifindex(&config::ifb(&config.device)),
                config.bounds.down.is_some(),
            ));
            let up = Queue::new(cake_on(
                self.ifindex(&config.device),
                config.bounds.up.is_some(),
            ));
            let same = old.iter().position(|l| {
                l.config == config
                    && l.ifindex == ifindex
                    && l.probe_device == probe_device
                    && l.probe_ifindex == probe_ifindex
                    && l.down.identity() == down.identity()
                    && l.up.identity() == up.identity()
            });
            let line = if let Some(at) = same {
                let mut line = old.swap_remove(at);
                line.down = Queue {
                    refused: line.down.refused,
                    ..down
                };
                line.up = Queue {
                    refused: line.up.refused,
                    ..up
                };
                line.unsupported = unsupported;
                line
            } else {
                if down.cake.is_some() || up.cake.is_some() {
                    info!("{}: shaping at a varying speed", config.device);
                }
                self.probe_id = self.probe_id.wrapping_add(1);
                let pid = u16::try_from(std::process::id() & 0xFFFF).unwrap_or(0);
                Running {
                    controller: Controller::new(
                        Pair {
                            down: config.bounds.down.filter(|_| down.cake.is_some()),
                            up: config.bounds.up.filter(|_| up.cake.is_some()),
                        },
                        config.threshold,
                        config.reflectors.len(),
                        now.mono,
                    ),
                    prober: Prober::new(pid ^ self.probe_id, &config.reflectors),
                    meters: Pair::default(),
                    probe_due: now.mono,
                    ifindex,
                    probe_device,
                    probe_ifindex,
                    down,
                    up,
                    unsupported,
                    config,
                }
            };
            self.lines.push(line);
        }
        // A save can leave just one direction varying. Return the other
        // direction to its configured speed even when its device stays.
        for line in old {
            self.restore_line(&sqm, &line, &cakes);
        }
    }

    /// Moves every line on to `now`: sets the speeds that changed, and gives
    /// the probes due.
    pub fn step(&mut self, now: Now) -> Vec<Probe> {
        let mut probes = Vec::new();
        let lines = std::mem::take(&mut self.lines);
        self.lines = lines
            .into_iter()
            .map(|mut line| {
                if line.shaped() {
                    self.step_line(&mut line, now, &mut probes);
                }
                line
            })
            .collect();
        probes
    }

    fn step_line(&mut self, line: &mut Running, now: Now, probes: &mut Vec<Probe>) {
        let device = &line.config.device;
        // A missed read leaves the last counter in place. Starting at zero
        // would count all the device's traffic at the next successful read.
        let rate = |meter: &mut Meter, counter| {
            self.counter(device, counter)
                .map_or(0, |bytes| meter.read(bytes, now.mono))
        };
        let achieved = Pair {
            down: rate(&mut line.meters.down, "rx_bytes"),
            up: rate(&mut line.meters.up, "tx_bytes"),
        };
        line.controller.step(achieved, now.mono);
        let rates = line.controller.rates();
        for (queue, wanted, bounds) in [
            (&mut line.down, rates.down, line.config.bounds.down),
            (&mut line.up, rates.up, line.config.bounds.up),
        ] {
            let (Some(cake), Some(wanted), Some(b)) = (queue.cake, wanted, bounds) else {
                continue;
            };
            // one that was refused isn't tried at every tick
            let wait = queue
                .refused
                .is_some_and(|at| now.mono.saturating_sub(at) < REFRESH);
            if !wait && worth_setting(queue.kbit, wanted, [b.min, b.typical, b.max]) {
                match self
                    .shaper
                    .set_rate(&cake, u64::from(wanted).saturating_mul(BYTES_PER_KBIT))
                {
                    Ok(()) => {
                        queue.kbit = wanted;
                        queue.refused = None;
                    }
                    Err(e) => {
                        if queue.refused.replace(now.mono).is_none() {
                            info!("{device}: speed not set ({e}), looking again");
                            self.stale = true;
                        }
                    }
                }
            }
        }
        if line.controller.probing() && now.mono >= line.probe_due {
            line.probe_due = now.mono.saturating_add(TICK);
            probes.extend(line.prober.next(now).map(|(to, packet)| Probe {
                device: line.probe_device.clone(),
                ifindex: line.probe_ifindex,
                to,
                packet,
            }));
        }
    }

    /// A packet that came in on `device`'s socket.
    pub fn received(&mut self, device: &str, packet: &[u8], now: Now) {
        for line in self.lines.iter_mut().filter(|l| l.probe_device == device) {
            if let Some(sample) = line.prober.accept(packet, now) {
                line.controller.sample(&sample);
                break;
            }
        }
    }

    pub fn status(&self, now: Duration) -> Status {
        let lines = self
            .lines
            .iter()
            .map(|l| {
                let direction = |queue: Queue, bounds: Option<super::model::Bounds>| {
                    let b = bounds?;
                    queue.cake.map(|_| wire::Direction {
                        shaped: queue.kbit,
                        min: b.min,
                        typical: b.typical,
                        max: b.max,
                    })
                };
                let state = l.state(now);
                wire::Line {
                    device: l.config.device.clone(),
                    state,
                    delay_ms: l
                        .controller
                        .delay(now)
                        .filter(|_| state == State::Measuring)
                        .map(|d| u32::try_from(d.as_millis()).unwrap_or(u32::MAX)),
                    download: direction(l.down, l.config.bounds.down),
                    upload: direction(l.up, l.config.bounds.up),
                }
            })
            .collect();
        Status { lines }
    }

    /// Puts a line's CAKEs back to the speeds its queue is set to now.
    fn restore_line(&mut self, sqm: &Package, line: &Running, cakes: &[Cake]) {
        if !line.shaped() {
            return;
        }
        let set = config::configured(sqm, &line.config.device);
        for (queue, speed) in [(line.down, set.down), (line.up, set.up)] {
            let (Some(cake), Some(kbit)) = (queue.current(cakes), speed) else {
                continue;
            };
            if self
                .lines
                .iter()
                .any(|l| l.down.cake == Some(cake) || l.up.cake == Some(cake))
            {
                continue;
            }
            // refused where sqm has already made it anew, at this speed
            if let Err(e) = self
                .shaper
                .set_rate(&cake, u64::from(kbit).saturating_mul(BYTES_PER_KBIT))
            {
                info!("{}: not put back ({e})", line.config.device);
            }
        }
    }

    /// Every line back to its set speed: for when the daemon stops.
    pub fn restore(&mut self) {
        let Some(sqm) = self.sqm() else {
            return;
        };
        let Ok(cakes) = self.shaper.cakes() else {
            warn!("cannot verify the queues before restoring their speeds");
            return;
        };
        for line in std::mem::take(&mut self.lines) {
            self.restore_line(&sqm, &line, &cakes);
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]
mod tests;
