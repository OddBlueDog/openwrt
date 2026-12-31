//! The reflector's sockets: one per network and address family, joined
//! again whenever that network's interface or addresses change.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use milkflint_core::Failing;
use milkflint_sys::Clock;
use milkflint_sys::multicast::{Group, Interface, Multicast, interfaces};
use tokio::sync::mpsc;
use tokio::task::{JoinHandle, JoinSet};
use tracing::{info, warn};

use super::model::{GROUP_V4, GROUP_V6, MAX_PAYLOAD, PORT};
use super::reflector::Reflector;

/// How often the interfaces are read again.
const LOOK_EVERY: Duration = Duration::from_secs(5);
/// How often the rate limit's refusals are written to the log.
const REPORT_EVERY: Duration = Duration::from_secs(60);
/// Messages read and not yet handled: with that many the sockets wait. And
/// those being sent on one network: with that many it gets no more.
const WAITING: usize = 64;

/// The router's network, or a test's.
pub trait Network {
    type Group: Multicast;

    /// # Errors
    /// They can't be listed.
    fn interfaces(&self) -> io::Result<Vec<Interface>>;

    /// # Errors
    /// The group can't be joined there.
    fn join(&self, interface: &Interface, group: IpAddr) -> io::Result<Self::Group>;
}

#[derive(Debug, Clone, Copy)]
pub struct System;

impl Network for System {
    type Group = Group;

    fn interfaces(&self) -> io::Result<Vec<Interface>> {
        interfaces()
    }

    fn join(&self, interface: &Interface, group: IpAddr) -> io::Result<Group> {
        Group::join(interface, group, PORT)
    }
}

/// Which socket: a network's place in the reflector, and whether IPv6.
type Which = (usize, bool);

struct Joined<G> {
    /// The interface as it was joined.
    interface: Interface,
    group: Arc<G>,
    reader: JoinHandle<()>,
    /// Sends go on beside the reading, each network's apart: a slow one
    /// holds up no other.
    sending: JoinSet<()>,
}

impl<G> Drop for Joined<G> {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

struct Message {
    which: Which,
    source: SocketAddr,
    bytes: Vec<u8>,
}

async fn read<G: Multicast>(group: Arc<G>, which: Which, to: mpsc::Sender<Message>) {
    // one byte more than the largest, so a longer one is told apart
    let mut buffer = vec![0; MAX_PAYLOAD.saturating_add(1)];
    // an error ends the reader, and the next look joins again
    while let Ok((length, source)) = group.receive(&mut buffer).await {
        let Some(bytes) = buffer.get(..length).filter(|b| b.len() <= MAX_PAYLOAD) else {
            continue;
        };
        let message = Message {
            which,
            source,
            bytes: bytes.to_vec(),
        };
        if to.send(message).await.is_err() {
            return;
        }
    }
}

/// Joins what isn't joined as the interfaces are now, and leaves the rest.
fn join<N: Network>(
    network: &N,
    reflector: &Reflector,
    joined: &mut HashMap<Which, Joined<N::Group>>,
    failing: &mut Failing<Which>,
    to: &mpsc::Sender<Message>,
) {
    for (port, interface) in reflector.interfaces().enumerate() {
        for v6 in [false, true] {
            let which = (port, v6);
            let wanted = interface.filter(|i| {
                if v6 {
                    !i.v6.is_empty()
                } else {
                    !i.v4.is_empty()
                }
            });
            let current = joined
                .get(&which)
                .filter(|j| !j.reader.is_finished())
                .map(|j| &j.interface);
            if current.is_some() && current == wanted {
                continue;
            }
            drop(joined.remove(&which));
            let Some(here) = wanted else {
                failing.worked(&which);
                continue;
            };
            let group: IpAddr = if v6 { GROUP_V6.into() } else { GROUP_V4.into() };
            match network.join(here, group) {
                Ok(socket) => {
                    let socket = Arc::new(socket);
                    info!("listening on {} for {group}", here.name);
                    failing.worked(&which);
                    drop(joined.insert(
                        which,
                        Joined {
                            interface: here.clone(),
                            reader: tokio::spawn(read(Arc::clone(&socket), which, to.clone())),
                            group: socket,
                            sending: JoinSet::new(),
                        },
                    ));
                }
                Err(e) => {
                    if failing.news(which, e.to_string()) {
                        warn!("{}: couldn't join {group}: {e}", here.name);
                    }
                }
            }
        }
    }
}

/// Reflects between the pairs until `stop`.
pub async fn run<N: Network, C: Clock>(
    mut reflector: Reflector,
    network: N,
    clock: C,
    stop: impl Future<Output = ()>,
) {
    let mut stop = pin!(stop);
    let (to, mut from) = mpsc::channel(WAITING);
    let mut joined: HashMap<Which, Joined<N::Group>> = HashMap::new();
    // what each look tries again
    let (mut unjoined, mut unlisted) = (Failing::new(), Failing::new());
    let mut look = tokio::time::interval(LOOK_EVERY);
    let mut reported = clock.monotonic();
    loop {
        tokio::select! {
            () = &mut stop => return,
            _ = look.tick() => {
                match network.interfaces() {
                    Ok(seen) => {
                        reflector.see(&seen);
                        unlisted.all_worked();
                        join(&network, &reflector, &mut joined, &mut unjoined, &to);
                    }
                    Err(e) => {
                        if unlisted.news((), e.to_string()) {
                            warn!("couldn't list the interfaces: {e}");
                        }
                    }
                }
                if clock.monotonic().saturating_sub(reported) >= REPORT_EVERY {
                    reported = clock.monotonic();
                    for (device, count) in reflector.dropped() {
                        warn!("{device}: dropped {count} messages over the rate limit");
                    }
                }
            }
            Some(message) = from.recv() => {
                let (port, v6) = message.which;
                let now = clock.monotonic();
                for out in reflector.take(port, message.source, &message.bytes, now) {
                    let Some(target) = joined.get_mut(&(out.port, v6)) else { continue };
                    // those that are done make room
                    while target.sending.try_join_next().is_some() {}
                    if target.sending.len() < WAITING {
                        let group = Arc::clone(&target.group);
                        let _abort = target.sending.spawn(async move {
                            // a network just gone: its next look leaves it
                            drop(group.send(&out.packet).await);
                        });
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing, reason = "tests")]
mod tests;
