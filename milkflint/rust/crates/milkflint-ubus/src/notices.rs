//! Notifications from objects (`ubus subscribe`) and ubus events (`ubus
//! listen`), as libubus does them (`libubus-sub.c`, `ubusd_event.c`):
//!
//! - a subscription is a nameless object of ours per target, subscribed to
//!   it (`SUBSCRIBE`); the target's notifications come as calls to it, so
//!   each [`Notice`] knows which object sent it. A target that goes away
//!   (`UNSUBSCRIBE` from ubusd: hostapd restarting) is subscribed to again
//!   when it comes back, from ubusd's `ubus.object.add` event
//! - a listener is a nameless object registered with ubusd's event object
//!   (id 1, `register`, a pattern); events come as calls to it
//!
//! Both are set up again on every new connection.

use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde_json::json;
use tokio::sync::mpsc;
use tracing::{debug, warn};

use crate::bus::{Bus, Conn};
use crate::{Error, from_table_bytes};

/// ubusd's event object.
const EVENT_OBJECT: u32 = 1;
/// The event ubusd sends when an object is added.
const OBJECT_ADD: &str = "ubus.object.add";

/// A notification or an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// The object that sent it (a subscription), or empty (an event).
    pub object: String,
    /// The notification's type, or the event's name.
    pub method: String,
    /// Its data: a blobmsg table's bytes ([`Notice::data`] reads it).
    pub payload: Vec<u8>,
}

impl Notice {
    /// Its data, read as `T`.
    ///
    /// # Errors
    /// Data that isn't a `T`.
    pub fn data<T: DeserializeOwned>(&self) -> Result<T, Error> {
        from_table_bytes(&self.payload)
    }
}

/// Notices as they come; `None` once the bus has stopped.
/// Dropping unregisters the underlying subscription/listener from the bus.
#[derive(Debug)]
pub struct Notices {
    rx: mpsc::UnboundedReceiver<Notice>,
    bus: Bus,
    sink: Arc<Sink>,
}

impl Notices {
    /// The next notice.
    pub async fn recv(&mut self) -> Option<Notice> {
        self.rx.recv().await
    }
}

impl Drop for Notices {
    fn drop(&mut self) {
        // first: what is being set up for them now looks at this
        self.rx.close();
        self.bus.sinks().retain(|s| !Arc::ptr_eq(s, &self.sink));
        if let Some(conn) = self.bus.current() {
            let ids = conn.take_receivers_for(&self.sink);
            if !ids.is_empty()
                && let Ok(handle) = tokio::runtime::Handle::try_current()
            {
                drop(handle.spawn(async move {
                    for id in ids {
                        conn.remove_object_id(id).await;
                    }
                }));
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Objects named this, or starting so (`hostapd.*`).
    Subscribe(String),
    /// Events named this, or starting so (`network.interface*`).
    Listen(String),
    /// ubusd's object-add events, for subscriptions to follow their targets.
    Follow,
}

#[derive(Debug)]
pub(crate) struct Sink {
    pub(crate) kind: Kind,
    tx: Option<mpsc::UnboundedSender<Notice>>,
}

impl Sink {
    /// Its [`Notices`] has been dropped. [`Kind::Follow`] has none.
    fn given_up(&self) -> bool {
        self.tx
            .as_ref()
            .is_some_and(mpsc::UnboundedSender::is_closed)
    }
}

/// One of our nameless objects: what it receives for.
#[derive(Debug, Clone)]
pub(crate) struct Receiver {
    pub(crate) sink: Arc<Sink>,
    /// The subscription's target (its name), or empty for a listener.
    pub(crate) object: String,
}

/// A ubus id as libubus writes it in an argument (`blobmsg_add_u32`): its
/// bits as an `INT32`. Ids are random 32-bit numbers; one past `i32::MAX`
/// would otherwise go as an `INT64`, which ubusd's policies refuse.
pub const fn id_arg(id: u32) -> i32 {
    i32::from_ne_bytes(id.to_ne_bytes())
}

/// A ubus id read back from an argument (an `INT32`'s bits, or a number).
pub fn id_from_arg(n: i64) -> Option<u32> {
    u32::try_from(n).ok().or_else(|| {
        i32::try_from(n)
            .ok()
            .map(|v| u32::from_ne_bytes(v.to_ne_bytes()))
    })
}

fn matches(pattern: &str, name: &str) -> bool {
    pattern
        .strip_suffix('*')
        .map_or(name == pattern, |prefix| name.starts_with(prefix))
}

impl Bus {
    /// Notifications from the objects named `pattern` (or starting so, when
    /// it ends in `*`), now and after they restart.
    pub fn subscribe(&self, pattern: &str) -> Notices {
        self.add_sink(Kind::Subscribe(pattern.to_owned()))
    }

    /// ubus events named `pattern` (or starting so, when it ends in `*`).
    pub fn listen(&self, pattern: &str) -> Notices {
        self.add_sink(Kind::Listen(pattern.to_owned()))
    }

    fn add_sink(&self, kind: Kind) -> Notices {
        let (tx, rx) = mpsc::unbounded_channel();
        let sink = Arc::new(Sink { kind, tx: Some(tx) });
        let follow = matches!(sink.kind, Kind::Subscribe(_));
        {
            let mut sinks = self.sinks();
            if follow && !sinks.iter().any(|s| s.kind == Kind::Follow) {
                sinks.push(Arc::new(Sink {
                    kind: Kind::Follow,
                    tx: None,
                }));
            }
            sinks.push(Arc::clone(&sink));
        }
        if let Some(conn) = self.current() {
            let bus = self.clone();
            let sink_for_task = Arc::clone(&sink);
            drop(tokio::spawn(async move {
                if follow {
                    let follower = bus.sinks().iter().find(|s| s.kind == Kind::Follow).cloned();
                    if let Some(f) = follower {
                        attach(&conn, &f).await;
                    }
                }
                attach(&conn, &sink_for_task).await;
            }));
        }
        Notices {
            rx,
            bus: self.clone(),
            sink,
        }
    }
}

/// Sets every sink up on a new connection.
pub(crate) async fn attach_all(bus: &Bus, conn: &Arc<Conn>) {
    let sinks: Vec<Arc<Sink>> = bus.sinks().clone();
    for sink in &sinks {
        attach(conn, sink).await;
    }
}

async fn attach(conn: &Arc<Conn>, sink: &Arc<Sink>) {
    match &sink.kind {
        Kind::Listen(pattern) => listen(conn, sink, pattern).await,
        Kind::Follow => listen(conn, sink, OBJECT_ADD).await,
        Kind::Subscribe(pattern) => {
            let Ok(found) = conn.lookup(Some(pattern)).await else {
                // none yet: the object-add events bring them
                return;
            };
            for o in found {
                subscribe(conn, sink, &o.path, o.id).await;
            }
        }
    }
}

async fn listen(conn: &Arc<Conn>, sink: &Arc<Sink>, pattern: &str) {
    let _turn = conn.subscribing.lock().await;
    if sink.given_up() || conn.has_receiver(sink) {
        return;
    }
    let Ok(id) = conn
        .add_receiver(Receiver {
            sink: Arc::clone(sink),
            object: String::new(),
        })
        .await
    else {
        warn!("can't listen for {pattern}: no object");
        return;
    };
    if sink.given_up() {
        return conn.drop_receiver(id).await;
    }
    let args = json!({ "object": id_arg(id), "pattern": pattern });
    let data = crate::to_table_bytes(&args).unwrap_or_default();
    if let Err(status) = conn
        .invoke(EVENT_OBJECT, "register", &data, crate::DEFAULT_TIMEOUT)
        .await
    {
        warn!("can't listen for {pattern}: {status}");
        conn.drop_receiver(id).await;
    }
}

async fn subscribe(conn: &Arc<Conn>, sink: &Arc<Sink>, path: &str, target: u32) {
    let _turn = conn.subscribing.lock().await;
    if sink.given_up() || conn.subscribed_to(sink, path) {
        return;
    }
    match conn
        .add_receiver(Receiver {
            sink: Arc::clone(sink),
            object: path.to_owned(),
        })
        .await
    {
        Ok(id) if sink.given_up() => conn.drop_receiver(id).await,
        Ok(id) => match conn.watch(id, target).await {
            Ok(()) => debug!("subscribed to {path}"),
            Err(status) => {
                warn!("can't subscribe to {path}: {status}");
                conn.drop_receiver(id).await;
            }
        },
        Err(status) => warn!("can't subscribe to {path}: {status}"),
    }
}

/// A call to one of our nameless objects: its notice handed on. ubusd's own
/// object-add events subscribe to new targets.
pub(crate) fn deliver(conn: &Arc<Conn>, bus: &Bus, receiver: &Receiver, method: &str, data: &[u8]) {
    if receiver.sink.kind == Kind::Follow {
        #[derive(serde::Deserialize)]
        struct Added {
            id: i64,
            path: String,
        }
        let added = from_table_bytes::<Added>(data).ok();
        let known = added.and_then(|a| Some((id_from_arg(a.id)?, a.path)));
        let Some((target, path)) = known else {
            return;
        };
        let wanting: Vec<Arc<Sink>> = bus
            .sinks()
            .iter()
            .filter(|s| matches!(&s.kind, Kind::Subscribe(p) if matches(p, &path)))
            .cloned()
            .collect();
        if wanting.is_empty() {
            return;
        }
        let conn = Arc::clone(conn);
        drop(tokio::spawn(async move {
            for sink in &wanting {
                subscribe(&conn, sink, &path, target).await;
            }
        }));
        return;
    }
    if let Some(tx) = &receiver.sink.tx {
        let notice = Notice {
            object: receiver.object.clone(),
            method: method.to_owned(),
            payload: data.to_vec(),
        };
        // a dropped Notices: nobody listens any more
        tx.send(notice).unwrap_or(());
    }
}

// FakeUbusd needs Unix-domain sockets, which Miri cannot open.
#[cfg(test)]
#[cfg(not(miri))]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use std::time::Duration;

    use serde_json::{Value, json};

    use super::*;
    use crate::testing::FakeUbusd;
    use crate::{Call, HandlerError, NO_ARGS, Object};

    #[allow(clippy::unused_async, reason = "handlers are async")]
    async fn noop(_: Call, (): ()) -> Result<Value, HandlerError> {
        Ok(json!({}))
    }

    async fn next(n: &mut Notices) -> Option<Notice> {
        tokio::time::timeout(Duration::from_secs(5), n.recv())
            .await
            .ok()
            .flatten()
    }

    #[tokio::test]
    async fn notifications_from_each_target_and_after_it_restarts() {
        let fake = FakeUbusd::start().unwrap();
        let ap0 = Bus::start_at(
            fake.path(),
            vec![Object::new("hostapd.wlan0").method("x", NO_ARGS, noop)],
        );
        ap0.connected(Duration::from_secs(5)).await.unwrap();
        let listener = Bus::start_at(fake.path(), Vec::new());
        listener.connected(Duration::from_secs(5)).await.unwrap();
        let mut n = listener.subscribe("hostapd.*");
        tokio::time::sleep(Duration::from_millis(200)).await;

        ap0.notify("hostapd.wlan0", "beacon-report", &json!({"bssid": "aa"}))
            .await
            .unwrap();
        let got = next(&mut n).await.unwrap();
        assert_eq!(
            (got.object.as_str(), got.method.as_str()),
            ("hostapd.wlan0", "beacon-report")
        );
        assert_eq!(got.data::<Value>().unwrap(), json!({"bssid": "aa"}));

        // a second access point, started later
        let ap1 = Bus::start_at(
            fake.path(),
            vec![Object::new("hostapd.wlan1").method("x", NO_ARGS, noop)],
        );
        ap1.connected(Duration::from_secs(5)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        ap1.notify("hostapd.wlan1", "probe", &json!({}))
            .await
            .unwrap();
        assert_eq!(next(&mut n).await.unwrap().object, "hostapd.wlan1");

        // the first one restarting: followed
        ap0.stop();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let again = Bus::start_at(
            fake.path(),
            vec![Object::new("hostapd.wlan0").method("x", NO_ARGS, noop)],
        );
        again.connected(Duration::from_secs(5)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        again
            .notify("hostapd.wlan0", "after", &json!({}))
            .await
            .unwrap();
        let got = next(&mut n).await.unwrap();
        assert_eq!(
            (got.object.as_str(), got.method.as_str()),
            ("hostapd.wlan0", "after")
        );
    }

    /// At a start, an object added in the same moment is in the answer to
    /// the lookup and in an event of its own.
    #[tokio::test]
    async fn an_object_heard_of_twice_is_subscribed_to_once() {
        let fake = FakeUbusd::start().unwrap();
        let ap = Bus::start_at(
            fake.path(),
            vec![Object::new("hostapd.wlan0").method("x", NO_ARGS, noop)],
        );
        ap.connected(Duration::from_secs(5)).await.unwrap();
        let bus = Bus::start_at(fake.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();
        let conn = bus.current().unwrap();
        let target = conn.lookup(Some("hostapd.wlan0")).await.unwrap()[0].id;
        let (tx, rx) = mpsc::unbounded_channel();
        let kind = Kind::Subscribe("hostapd.*".into());
        let sink = Arc::new(Sink { kind, tx: Some(tx) });
        let once = || subscribe(&conn, &sink, "hostapd.wlan0", target);
        let ((), ()) = tokio::join!(once(), once());
        let mut n = Notices { rx, bus, sink };
        ap.notify("hostapd.wlan0", "probe", &json!({}))
            .await
            .unwrap();
        assert_eq!(next(&mut n).await.unwrap().method, "probe");
        let more = tokio::time::timeout(Duration::from_millis(300), n.recv()).await;
        assert!(more.is_err(), "{more:?}");
    }

    #[tokio::test]
    async fn a_subscription_may_come_before_ubusd_and_what_it_wants() {
        let fake = FakeUbusd::start().unwrap();
        let bus = Bus::start_at(fake.path(), Vec::new());
        let mut n = bus.subscribe("hostapd.*");
        bus.connected(Duration::from_secs(5)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        let object = |name: &str| Object::new(name).method("x", NO_ARGS, noop);
        let ap = Bus::start_at(fake.path(), vec![object("other"), object("hostapd.wlan0")]);
        ap.connected(Duration::from_secs(5)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        ap.notify("other", "unasked", &json!({})).await.unwrap();
        ap.notify("hostapd.wlan0", "probe", &json!({}))
            .await
            .unwrap();
        assert_eq!(next(&mut n).await.unwrap().method, "probe");
    }

    #[tokio::test]
    async fn a_target_that_went_leaves_no_subscription_behind() {
        let fake = FakeUbusd::start().unwrap();
        let bus = Bus::start_at(fake.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();
        let conn = bus.current().unwrap();
        let sink = Arc::new(Sink {
            kind: Kind::Subscribe("hostapd.*".into()),
            tx: None,
        });
        subscribe(&conn, &sink, "hostapd.wlan0", 4).await;
        assert!(!conn.has_receiver(&sink));
        bus.stop();
        while bus.current().is_some() {
            tokio::task::yield_now().await;
        }
        subscribe(&conn, &sink, "hostapd.wlan0", 4).await;
        assert!(!conn.has_receiver(&sink));
    }

    /// Asked for as the connection comes up, it's set up with all the others
    /// and by its own task.
    #[tokio::test]
    async fn events_asked_for_as_the_connection_comes_up_come_once() {
        let fake = FakeUbusd::start().unwrap();
        let bus = Bus::start_at(fake.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();
        let conn = bus.current().unwrap();
        let (tx, rx) = mpsc::unbounded_channel();
        let kind = Kind::Listen("test.*".into());
        let sink = Arc::new(Sink { kind, tx: Some(tx) });
        let ((), ()) = tokio::join!(attach(&conn, &sink), attach(&conn, &sink));
        let mut n = Notices {
            rx,
            bus: bus.clone(),
            sink,
        };
        bus.send_event("test.one", &json!({})).await.unwrap();
        assert_eq!(next(&mut n).await.unwrap().method, "test.one");
        let more = tokio::time::timeout(Duration::from_millis(300), n.recv()).await;
        assert!(more.is_err(), "{more:?}");
    }

    #[tokio::test]
    async fn events_nobody_waits_for_any_more_are_given_up() {
        let fake = FakeUbusd::start().unwrap();
        let bus = Bus::start_at(fake.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();
        let conn = bus.current().unwrap();
        let n = bus.listen("network.interface*");
        let sink = Arc::clone(&n.sink);
        while !conn.has_receiver(&sink) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        drop(n);
        assert!(!conn.has_receiver(&sink));
    }

    /// Given up on while they're being set up, or before: nothing of them
    /// stays with ubusd.
    #[tokio::test]
    async fn notices_given_up_at_once_leave_nothing_behind() {
        let fake = FakeUbusd::start().unwrap();
        let ap = Bus::start_at(
            fake.path(),
            vec![Object::new("hostapd.wlan0").method("x", NO_ARGS, noop)],
        );
        ap.connected(Duration::from_secs(5)).await.unwrap();
        let bus = Bus::start_at(fake.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();
        let conn = bus.current().unwrap();
        let target = conn.lookup(Some("hostapd.wlan0")).await.unwrap()[0].id;
        let set_up = async |sink: &Arc<Sink>| match sink.kind {
            Kind::Subscribe(_) => subscribe(&conn, sink, "hostapd.wlan0", target).await,
            _ => attach(&conn, sink).await,
        };
        for kind in [
            Kind::Listen("test.*".into()),
            Kind::Subscribe("hostapd.*".into()),
        ] {
            for before in [false, true] {
                let (tx, rx) = mpsc::unbounded_channel();
                let sink = Arc::new(Sink {
                    kind: kind.clone(),
                    tx: Some(tx),
                });
                let n = Notices {
                    rx,
                    bus: bus.clone(),
                    sink: Arc::clone(&sink),
                };
                if before {
                    drop(n);
                    set_up(&sink).await;
                } else {
                    // ubusd is asked for the object, then they're dropped
                    let ((), ()) = tokio::join!(set_up(&sink), async { drop(n) });
                }
                assert!(!conn.has_receiver(&sink), "{kind:?} {before}");
                assert_eq!(fake.nameless(), 0, "{kind:?} {before}");
            }
        }
    }

    #[tokio::test]
    async fn an_event_that_names_no_object_subscribes_to_nothing() {
        let fake = FakeUbusd::start().unwrap();
        let bus = Bus::start_at(fake.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();
        let _n = bus.subscribe("*");
        tokio::time::sleep(Duration::from_millis(200)).await;
        let conn = bus.current().unwrap();
        let sink = bus.sinks().iter().find(|s| s.kind == Kind::Follow).cloned();
        let follower = Receiver {
            sink: sink.unwrap(),
            object: String::new(),
        };
        for odd in [json!({}), json!({"id": i64::MAX, "path": "x"})] {
            let data = crate::to_table_bytes(&odd).unwrap();
            deliver(&conn, &bus, &follower, OBJECT_ADD, &data);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        let wanted = bus.sinks().last().cloned().unwrap();
        assert!(!conn.has_receiver(&wanted));
    }

    #[test]
    fn ids_go_as_their_bits() {
        assert_eq!(id_arg(5), 5);
        assert_eq!(
            id_from_arg(i64::from(id_arg(0xf000_0001))),
            Some(0xf000_0001)
        );
        assert_eq!(id_from_arg(0xf000_0001), Some(0xf000_0001));
        assert_eq!(id_from_arg(i64::MIN), None);
    }

    #[tokio::test]
    async fn events_by_pattern() {
        let fake = FakeUbusd::start().unwrap();
        let bus = Bus::start_at(fake.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();
        let mut n = bus.listen("network.interface*");
        tokio::time::sleep(Duration::from_millis(200)).await;
        let sender = Bus::start_at(fake.path(), Vec::new());
        sender.connected(Duration::from_secs(5)).await.unwrap();
        sender
            .send_event(
                "network.interface",
                &json!({"action": "ifup", "interface": "wan"}),
            )
            .await
            .unwrap();
        sender.send_event("other.event", &json!({})).await.unwrap();
        let got = next(&mut n).await.unwrap();
        assert_eq!(got.method, "network.interface");
        assert_eq!(got.data::<Value>().unwrap()["interface"], "wan");
        assert!(
            tokio::time::timeout(Duration::from_millis(300), n.recv())
                .await
                .is_err()
        );
    }
}
