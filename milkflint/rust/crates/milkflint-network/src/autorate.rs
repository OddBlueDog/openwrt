//! Feature "autorate": Smart Queue at a varying speed, for a line whose
//! capacity changes (cellular, satellite, a busy cable segment).
//!
//! Its daemon, `autorate`, measures the delay to a few reflectors while the
//! line carries traffic, and moves CAKE's speed between the queue's minimum
//! and maximum so that the queue stays in CAKE rather than further out. It
//! changes that one attribute over rtnetlink: every other setting of the
//! queue stays, and nothing queued is dropped. When it stops, the queue is
//! at the typical speed again, which is what sqm starts it at.
//!
//! It serves `milkflint.autorate` itself, and runs only while a queue of
//! sqm's is on with `option autorate '1'`: the feature's init asks
//! `autorate wanted`.
//!
//! ```text
//! autorate wanted   exit 0 when a queue's speed is to be varied
//! autorate          the daemon (procd's instance)
//! ```

pub mod config;
pub mod icmp;
pub mod model;
pub mod probe;
pub mod service;
pub mod wire;

use std::collections::{HashMap, HashSet};
use std::io;
use std::net::{Ipv4Addr, UdpSocket};
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use milkflint_core::{Failing, lock};
use milkflint_sys::{Clock, Root, SystemClock, icmp as sockets, uci};
use milkflint_ubus::{Bus, Call, HandlerError, NO_ARGS, Object};
use tokio::sync::mpsc;
use tracing::warn;

use probe::Now;
use service::{Engine, Netlink, REFRESH, Shaper, TICK};
use wire::Status;

/// `milkflint.autorate`, answering with what the daemon saw last.
pub fn objects_with(shared: &Arc<Mutex<Status>>) -> Vec<Object> {
    vec![Object::new("milkflint.autorate").method_on(
        shared,
        "status",
        NO_ARGS,
        move |s, _: Call, (): ()| {
            let status = lock(&s).clone();
            async move { Ok::<Status, HandlerError>(status) }
        },
    )]
}

/// The feature's objects, for the schema: on the router they're the
/// daemon's own.
pub fn objects() -> Vec<Object> {
    objects_with(&Arc::default())
}

/// `autorate wanted`: exit 0 when there's a queue to vary, 1 when not.
pub fn wanted_main() -> u8 {
    wanted(&Root::system())
}

fn wanted(root: &Root) -> u8 {
    u8::from(uci::load(root, "sqm").is_none_or(|sqm| config::lines(&sqm).is_empty()))
}

fn now(clock: &dyn Clock) -> Now {
    Now {
        mono: clock.monotonic(),
        day_ms: u32::try_from(clock.unix_millis() % 86_400_000).unwrap_or(0),
    }
}

/// What a socket received, and when.
struct Packet {
    device: String,
    bytes: Vec<u8>,
    at: Now,
}

/// A line's probe socket, read by a task of its own so that each answer is
/// timed as it comes.
struct Socket {
    ifindex: u32,
    raw: Arc<tokio::net::UdpSocket>,
    reader: tokio::task::JoinHandle<()>,
}

impl Socket {
    fn new(
        opened: UdpSocket,
        device: &str,
        ifindex: u32,
        clock: Arc<dyn Clock>,
        into: mpsc::Sender<Packet>,
    ) -> io::Result<Self> {
        let raw = Arc::new(tokio::net::UdpSocket::from_std(opened)?);
        let (reads, device) = (Arc::clone(&raw), device.to_owned());
        let reader = tokio::spawn(async move {
            // a reply is under 100 bytes; anything longer is not one
            let mut buf = [0_u8; 128];
            loop {
                match reads.recv(&mut buf).await {
                    Ok(n) => {
                        let packet = Packet {
                            device: device.clone(),
                            bytes: buf.get(..n).unwrap_or_default().to_vec(),
                            at: now(clock.as_ref()),
                        };
                        // full: the daemon is behind, and a late sample is no use
                        if into.try_send(packet).is_err() && into.is_closed() {
                            return;
                        }
                    }
                    Err(_) => tokio::time::sleep(Duration::from_secs(1)).await,
                }
            }
        });
        Ok(Self {
            ifindex,
            raw,
            reader,
        })
    }

    /// Sends a probe, in a tick at most: with a device that takes nothing any
    /// more the daemon would stand still, and not even stop when told to.
    async fn send(&self, to: Ipv4Addr, packet: &[u8]) {
        // no route yet, or the link just went: the next turn tries again
        drop(tokio::time::timeout(TICK, self.raw.send_to(packet, (to, 0))).await);
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

/// The daemon, until `stop`.
pub async fn run(stop: impl Future<Output = ()> + Send) {
    let shared = Arc::default();
    let bus = Bus::start(objects_with(&shared));
    let engine = Engine::new(Root::system(), Netlink);
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    vary(engine, &clock, &shared, sockets::open, stop).await;
    bus.stop();
}

/// Varies the lines' speeds until `stop`, probing through the sockets `open`
/// gives for a device; `shared` is what it saw last.
async fn vary<S: Shaper>(
    mut engine: Engine<S>,
    clock: &Arc<dyn Clock>,
    shared: &Mutex<Status>,
    open: impl Fn(&str) -> io::Result<UdpSocket>,
    stop: impl Future<Output = ()>,
) {
    let (into, mut packets) = mpsc::channel(64);
    let mut sockets: HashMap<String, Socket> = HashMap::new();
    // devices a socket couldn't be opened on: tried again at the next look
    let mut refused: HashSet<String> = HashSet::new();
    // by the device's index too: a new one may be made under an old name
    let mut failing: Failing<(String, u32)> = Failing::new();
    let mut refresh = Duration::ZERO;
    let mut stop = pin!(stop);
    'run: loop {
        let at = now(clock.as_ref());
        if at.mono >= refresh || engine.stale() {
            refresh = at.mono.saturating_add(REFRESH);
            engine.refresh(at);
            refused.clear();
            let there = |device: &str, ifindex| engine.devices().any(|d| d == (device, ifindex));
            sockets.retain(|device, s| there(device, s.ifindex));
            failing.retain(|(device, ifindex)| there(device, *ifindex));
        }
        for probe in engine.step(at) {
            if !sockets.contains_key(&probe.device) && !refused.contains(&probe.device) {
                match open(&probe.device).and_then(|s| {
                    let clock = Arc::clone(clock);
                    Socket::new(s, &probe.device, probe.ifindex, clock, into.clone())
                }) {
                    Ok(s) => {
                        failing.worked(&(probe.device.clone(), probe.ifindex));
                        drop(sockets.insert(probe.device.clone(), s));
                    }
                    Err(e) => {
                        if failing.news((probe.device.clone(), probe.ifindex), e.to_string()) {
                            warn!("{}: no socket to probe with: {e}", probe.device);
                        }
                        let _ = refused.insert(probe.device.clone());
                    }
                }
            }
            if let Some(socket) = sockets.get(&probe.device) {
                socket.send(probe.to, &probe.packet).await;
            }
        }
        *lock(shared) = engine.status(at.mono);
        let wait = if engine.awake() { TICK } else { REFRESH };
        let mut tick = pin!(tokio::time::sleep(wait));
        loop {
            tokio::select! {
                () = &mut stop => break 'run,
                () = &mut tick => break,
                Some(p) = packets.recv() => engine.received(&p.device, &p.bytes, p.at),
            }
        }
    }
    engine.restore();
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "tests"
)]
mod tests;
