//! The loop against pretend sockets: what's joined, what's passed on, and
//! what happens when an address changes.

use std::sync::{Mutex, MutexGuard, PoisonError};

use milkflint_sys::FakeClock;
use milkflint_ubus::testing::Logged;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use super::*;
use crate::mdns::model::Link;
use crate::mdns::packet::tests::{ptr, response};

type Packet = (Vec<u8>, SocketAddr);

/// What a test holds of one joined socket.
struct Far {
    device: String,
    address: IpAddr,
    group: IpAddr,
    hear: UnboundedSender<Packet>,
    sent: UnboundedReceiver<Vec<u8>>,
}

struct Pretend {
    heard: tokio::sync::Mutex<UnboundedReceiver<Packet>>,
    sent: UnboundedSender<Vec<u8>>,
    device: String,
    jammed: Jammed,
}

/// The device where nothing sent is done with.
type Jammed = Arc<Mutex<Option<&'static str>>>;

impl Multicast for Pretend {
    async fn receive(&self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        let (packet, source) = self
            .heard
            .lock()
            .await
            .recv()
            .await
            .ok_or(io::ErrorKind::BrokenPipe)?;
        let length = packet.len().min(buffer.len());
        buffer[..length].copy_from_slice(&packet[..length]);
        Ok((length, source))
    }

    fn send(&self, packet: &[u8]) -> impl Future<Output = io::Result<()>> + Send {
        let sent = self.sent.send(packet.to_vec());
        async move {
            while locked(&self.jammed).is_some_and(|d| d == self.device) {
                tokio::time::sleep(LOOK_EVERY).await;
            }
            sent.map_err(|_| io::ErrorKind::BrokenPipe.into())
        }
    }
}

#[derive(Clone, Default)]
struct FakeNetwork {
    /// None: they can't be listed.
    interfaces: Arc<Mutex<Option<Vec<Interface>>>>,
    joins: Arc<Mutex<Vec<Far>>>,
    /// The groups that can't be joined.
    refused: Arc<Mutex<Vec<IpAddr>>>,
    jammed: Jammed,
}

fn locked<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

impl FakeNetwork {
    fn set(&self, interfaces: Vec<Interface>) {
        *locked(&self.interfaces) = Some(interfaces);
    }
}

impl Network for FakeNetwork {
    type Group = Pretend;

    fn interfaces(&self) -> io::Result<Vec<Interface>> {
        let interfaces = locked(&self.interfaces).clone();
        interfaces.ok_or_else(|| io::ErrorKind::OutOfMemory.into())
    }

    fn join(&self, interface: &Interface, group: IpAddr) -> io::Result<Pretend> {
        if interface.v4[0].1 == 0 || locked(&self.refused).contains(&group) {
            return Err(io::ErrorKind::AddrNotAvailable.into());
        }
        let (hear, heard) = unbounded_channel();
        let (sent, far) = unbounded_channel();
        locked(&self.joins).push(Far {
            device: interface.name.clone(),
            address: interface.v4[0].0.into(),
            group,
            hear,
            sent: far,
        });
        Ok(Pretend {
            heard: tokio::sync::Mutex::new(heard),
            sent,
            device: interface.name.clone(),
            jammed: Arc::clone(&self.jammed),
        })
    }
}

fn interface(name: &str, third: u8) -> Interface {
    Interface {
        name: name.to_owned(),
        index: u32::from(third),
        v4: vec![([192, 168, third, 1].into(), 24)],
        v6: Vec::new(),
    }
}

/// The latest join of `device` at `address`.
async fn joined(network: &FakeNetwork, device: &str, address: [u8; 4]) -> Far {
    loop {
        let found = {
            let mut joins = network.joins.lock().unwrap();
            joins
                .iter()
                .position(|j| j.device == device && j.address == IpAddr::from(address))
                .map(|i| joins.remove(i))
        };
        if let Some(far) = found {
            return far;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(start_paused = true)]
async fn passes_messages_on_and_follows_a_new_address() {
    let network = FakeNetwork::default();
    network.set(vec![interface("br-lan", 1), interface("br-net1", 20)]);
    let reflector = Reflector::new(&[Link::from_arg("br-lan,br-net1,all").unwrap()]);
    let service = tokio::spawn(run(
        reflector,
        network.clone(),
        FakeClock::new(0),
        std::future::pending(),
    ));
    let mut lan = joined(&network, "br-lan", [192, 168, 1, 1]).await;
    let net1 = joined(&network, "br-net1", [192, 168, 20, 1]).await;
    // no IPv6 address: only the IPv4 group
    assert_eq!(lan.group, IpAddr::from(GROUP_V4));
    assert!(network.joins.lock().unwrap().is_empty());
    let cast = response(&[ptr("_x._tcp.local", "a._x._tcp.local")], &[]);
    let device = SocketAddr::from(([192, 168, 20, 9], PORT));
    // too long to be a message: not even read
    net1.hear.send((vec![0; MAX_PAYLOAD + 1], device)).unwrap();
    net1.hear.send((cast, device)).unwrap();
    assert!(lan.sent.recv().await.is_some_and(|sent| sent.len() > 12));

    network.set(vec![interface("br-lan", 3), interface("br-net1", 20)]);
    let mut moved = joined(&network, "br-lan", [192, 168, 3, 1]).await;
    // the old socket is closed
    assert_eq!(lan.sent.recv().await, None);
    let other = response(&[ptr("_y._tcp.local", "a._y._tcp.local")], &[]);
    net1.hear.send((other, device)).unwrap();
    assert!(moved.sent.recv().await.is_some());

    // a socket that fails is joined again
    drop(net1);
    drop(joined(&network, "br-net1", [192, 168, 20, 1]).await);
    service.abort();
}

#[tokio::test(start_paused = true)]
async fn goes_on_through_what_fails_and_counts_what_it_drops() {
    let network = FakeNetwork::default();
    let logged = Logged::by(env!("CARGO_CRATE_NAME"));
    let clock = FakeClock::new(0);
    let reflector = Reflector::new(&[Link::from_arg("br-lan,br-net1,all").unwrap()]);
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let service = tokio::spawn(run(reflector, network.clone(), clock.clone(), async {
        drop(stopped.await);
    }));
    // the interfaces can't be listed, then one can't be joined
    tokio::time::sleep(3 * LOOK_EVERY).await;
    let lines = logged.lines();
    assert_eq!(lines.len(), 1, "once, not at each look: {lines:?}");
    assert!(lines[0].starts_with("couldn't list the interfaces: "));
    let mut refuses = interface("br-lan", 1);
    refuses.v4[0].1 = 0;
    network.set(vec![refuses, interface("br-net1", 20)]);
    let mut net1 = joined(&network, "br-net1", [192, 168, 20, 1]).await;
    tokio::time::sleep(3 * LOOK_EVERY).await;
    assert!(network.joins.lock().unwrap().is_empty());
    let told = logged.lines();
    let no_join = |l: &&String| l.starts_with("br-lan: couldn't join ");
    assert_eq!(told.iter().filter(no_join).count(), 1, "{told:?}");
    // what comes in meanwhile has nowhere to go
    let device = SocketAddr::from(([192, 168, 20, 9], PORT));
    let said = |n: usize| response(&[ptr("_x._tcp.local", &format!("a{n}._x._tcp.local"))], &[]);
    net1.hear.send((said(0), device)).unwrap();

    network.set(vec![interface("br-lan", 1), interface("br-net1", 20)]);
    let mut lan = joined(&network, "br-lan", [192, 168, 1, 1]).await;
    // a flood: some of it crosses, the rest is told of a minute later
    for n in 1..200 {
        net1.hear.send((said(n), device)).unwrap();
    }
    tokio::time::sleep(LOOK_EVERY).await;
    clock.advance(REPORT_EVERY);
    tokio::time::sleep(LOOK_EVERY).await;
    let mut crossed = 0;
    while lan.sent.try_recv().is_ok() {
        crossed += 1;
    }
    assert!((1..200).contains(&crossed), "{crossed}");
    assert!(net1.sent.try_recv().is_err(), "nothing goes back");
    stop.send(()).unwrap();
    service.await.unwrap();
    assert!(net1.hear.is_closed(), "its sockets are closed");
}

/// IPv4 and IPv6 fail and leave each by itself: one that works says nothing
/// about the other, and one that left is news when it's back.
#[tokio::test(start_paused = true)]
async fn a_family_that_cannot_be_joined_is_logged_once_until_it_leaves() {
    let (v4, v6) = (IpAddr::from(GROUP_V4), IpAddr::from(GROUP_V6));
    let network = FakeNetwork::default();
    let logged = Logged::by(env!("CARGO_CRATE_NAME"));
    let reflector = Reflector::new(&[Link::from_arg("br-lan,br-net1,all").unwrap()]);
    let service = tokio::spawn(run(
        reflector,
        network.clone(),
        FakeClock::new(0),
        std::future::pending(),
    ));
    let both = Interface {
        v6: vec![("fd00::1".parse().unwrap(), 64)],
        ..interface("br-lan", 1)
    };
    let only_v4 = interface("br-lan", 1);
    let no = |group| format!("br-lan: couldn't join {group}: address not available");
    let yes = |group| format!("listening on br-lan for {group}");
    for (seen, refused, lines) in [
        (vec![both.clone()], vec![v6], vec![yes(v4), no(v6)]),
        (vec![both.clone()], vec![v6], vec![]),
        // IPv6 left, and is back
        (vec![only_v4], vec![v6], vec![yes(v4)]),
        (vec![both.clone()], vec![v6], vec![yes(v4), no(v6)]),
        (vec![both.clone()], vec![], vec![yes(v6)]),
        // the whole network was away, and now neither works
        (vec![], vec![v4, v6], vec![]),
        (vec![both.clone()], vec![v4, v6], vec![no(v4), no(v6)]),
        // one that works doesn't make the other news
        (vec![both.clone()], vec![v4], vec![yes(v6)]),
        (vec![both], vec![v4], vec![]),
    ] {
        *locked(&network.refused) = refused;
        network.set(seen);
        tokio::time::sleep(3 * LOOK_EVERY).await;
        assert_eq!(logged.lines(), lines);
    }
    service.abort();
}

#[tokio::test(start_paused = true)]
async fn a_network_that_takes_nothing_has_so_many_waiting_and_no_more() {
    let network = FakeNetwork::default();
    network.set(vec![
        interface("br-lan", 1),
        interface("br-net1", 20),
        interface("br-net2", 30),
    ]);
    *locked(&network.jammed) = Some("br-lan");
    let links = ["br-lan,br-net1,all", "br-net1,br-net2,all"];
    let reflector = Reflector::new(&links.map(|l| Link::from_arg(l).unwrap()));
    let service = tokio::spawn(run(
        reflector,
        network.clone(),
        FakeClock::new(0),
        std::future::pending(),
    ));
    let mut lan = joined(&network, "br-lan", [192, 168, 1, 1]).await;
    let net1 = joined(&network, "br-net1", [192, 168, 20, 1]).await;
    let mut net2 = joined(&network, "br-net2", [192, 168, 30, 1]).await;
    let device = SocketAddr::from(([192, 168, 20, 9], PORT));
    let said = |n: usize| response(&[ptr("_x._tcp.local", &format!("a{n}._x._tcp.local"))], &[]);
    for n in 0..WAITING + 20 {
        net1.hear.send((said(n), device)).unwrap();
    }
    tokio::time::sleep(LOOK_EVERY).await;
    let given = |far: &mut Far| std::iter::from_fn(|| far.sent.try_recv().ok()).count();
    assert_eq!(given(&mut lan), WAITING);
    // it holds up no other
    assert_eq!(given(&mut net2), WAITING + 20);
    // once it takes them again, so does what comes next
    *locked(&network.jammed) = None;
    tokio::time::sleep(2 * LOOK_EVERY).await;
    net1.hear.send((said(WAITING + 20), device)).unwrap();
    assert!(lan.sent.recv().await.is_some());
    service.abort();
}

#[tokio::test]
async fn a_reader_without_its_service_ends() {
    let (hear, heard) = unbounded_channel();
    let group = Pretend {
        heard: tokio::sync::Mutex::new(heard),
        sent: unbounded_channel().0,
        device: String::new(),
        jammed: Arc::default(),
    };
    hear.send((vec![1], SocketAddr::from(([192, 168, 20, 9], PORT))))
        .unwrap();
    let (to, _) = mpsc::channel(1);
    read(Arc::new(group), (0, false), to).await;
}

#[test]
fn the_routers_own_network() {
    // there's no such device to join on
    let none = Interface {
        index: u32::MAX,
        ..interface("mf-none", 1)
    };
    assert!(System.join(&none, GROUP_V4.into()).is_err());
    let looped = System
        .interfaces()
        .is_ok_and(|all| all.iter().any(|i| i.name == "lo"));
    assert_eq!(looped, cfg!(target_os = "linux"));
}
