//! A connection to ubusd that keeps itself up: it serves the process's
//! objects (registering them again after ubusd restarts) and makes calls of
//! its own.
//!
//! Each call to a served method runs as a task of its own, with its
//! method's deadline and under a limit on how many run at once. A handler
//! that panics, errors or overruns its deadline costs only that call: its
//! caller gets a status ([`Status::UnknownError`], or [`Status::Timeout`]),
//! the reason goes to the log, and every other call carries on. A reply too
//! big for ubusd is never sent (ubusd would drop the whole connection): the
//! caller gets [`Status::NoMemory`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::net::unix::OwnedReadHalf;
use tokio::sync::{Semaphore, mpsc, oneshot, watch};
use tracing::{debug, error, info, warn};

use crate::blob::{BlobBuf, msg_type};
use crate::notices::{self, Receiver, Sink};
use crate::object::{Call, HandlerError, HandlerFn, Object, Outcome};
use crate::policy::{self, write_signature};
use crate::proto::{self, Fields, Header, attr, msg};
use crate::status::Status;
use crate::{Error, from_reply_bytes, from_table_bytes, to_table_bytes};

/// How many served calls run at once; more wait for a turn (within their
/// own deadline).
pub const MAX_CONCURRENT_CALLS: usize = 16;
/// How long registering, looking up and the like may take.
const CONTROL_TIMEOUT: Duration = Duration::from_secs(5);
/// Reconnecting: the first wait, and the longest.
const BACKOFF_MIN: Duration = Duration::from_millis(200);
const BACKOFF_MAX: Duration = Duration::from_secs(5);
/// How often objects another client still holds are tried again.
const REGISTER_RETRY: Duration = Duration::from_secs(5);
/// Outgoing messages waiting for the socket.
const OUT_QUEUE: usize = 64;

/// An object as ubusd lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectInfo {
    /// Its name.
    pub path: String,
    /// Its id.
    pub id: u32,
    /// Its methods: `{ method: { argument: blobmsg type } }`.
    pub signature: serde_json::Value,
}

/// A handle on the bus; clones share one connection.
#[derive(Debug, Clone)]
pub struct Bus {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    path: PathBuf,
    objects: Vec<Arc<Object>>,
    conn: watch::Sender<Option<Arc<Conn>>>,
    limit: Arc<Semaphore>,
    lookups: Mutex<HashMap<String, u32>>,
    stop: watch::Sender<bool>,
    /// Subscriptions and listeners ([`crate::notices`]).
    sinks: Mutex<Vec<Arc<Sink>>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Bus {
    /// Connects to ubusd's own socket and serves `objects` (none for a
    /// process that only makes calls). The connection is kept up in the
    /// background until [`Self::stop`].
    pub fn start(objects: Vec<Object>) -> Self {
        let path = std::env::var_os("MILKFLINT_UBUS_SOCKET")
            .map_or_else(|| PathBuf::from(proto::SOCKET), PathBuf::from);
        Self::start_at(path, objects)
    }

    /// [`Self::start`] on another socket.
    pub fn start_at(path: impl AsRef<Path>, objects: Vec<Object>) -> Self {
        let (conn, _) = watch::channel(None);
        let (stop, _) = watch::channel(false);
        let inner = Arc::new(Inner {
            path: path.as_ref().to_path_buf(),
            objects: objects.into_iter().map(Arc::new).collect(),
            conn,
            limit: Arc::new(Semaphore::new(MAX_CONCURRENT_CALLS)),
            lookups: Mutex::new(HashMap::new()),
            stop,
            sinks: Mutex::new(Vec::new()),
        });
        let bus = Self { inner };
        drop(tokio::spawn(supervise(bus.clone())));
        bus
    }

    pub(crate) fn sinks(&self) -> MutexGuard<'_, Vec<Arc<Sink>>> {
        lock(&self.inner.sinks)
    }

    /// The connection, if it is up now.
    pub(crate) fn current(&self) -> Option<Arc<Conn>> {
        self.inner.conn.borrow().clone()
    }

    /// Sends a notification from one of the objects this bus serves to its
    /// subscribers (no reply is waited for, as `ubus_notify` with a
    /// negative timeout).
    ///
    /// # Errors
    /// [`Status::NotFound`] when the object isn't served (yet), or the
    /// connection is down.
    pub async fn notify<A: Serialize + Sync + ?Sized>(
        &self,
        object: &str,
        method: &str,
        args: &A,
    ) -> Result<(), Status> {
        let conn = self.conn(CONTROL_TIMEOUT).await?;
        let id = lock(&conn.served)
            .iter()
            .find(|(_, o)| o.name() == object)
            .map(|(id, _)| *id)
            .ok_or(Status::NotFound)?;
        let data = to_table_bytes(args).map_err(|_| Status::InvalidArgument)?;
        let mut body = BlobBuf::new();
        let built = (|| -> Result<(), Error> {
            body.put_u32(attr::OBJID, id)?;
            body.put_string(attr::METHOD, method)?;
            body.put_attr(attr::DATA, &data)?;
            body.put_u8(attr::NO_REPLY, 1)
        })();
        built.map_err(|_| Status::InvalidArgument)?;
        let seq = conn.seq.fetch_add(1, Ordering::Relaxed);
        let frame = proto::encode(
            Header {
                ty: msg::NOTIFY,
                seq,
                peer: id,
            },
            &body,
        )
        .map_err(|_| Status::NoMemory)?;
        conn.out
            .send(frame)
            .await
            .map_err(|_| Status::ConnectionFailed)
    }

    /// Sends a ubus event (`ubus send`).
    ///
    /// # Errors
    /// The call's status.
    pub async fn send_event<A: Serialize + Sync + ?Sized>(
        &self,
        id: &str,
        data: &A,
    ) -> Result<(), Status> {
        let conn = self.conn(CONTROL_TIMEOUT).await?;
        let args = serde_json::json!({ "id": id, "data": data });
        let bytes = to_table_bytes(&args).map_err(|_| Status::InvalidArgument)?;
        conn.invoke(1, "send", &bytes, CONTROL_TIMEOUT)
            .await
            .map(drop)
    }

    /// Ends the connection for good.
    pub fn stop(&self) {
        let _ = self.inner.stop.send_replace(true);
    }

    /// Waits until the connection is up (and the objects registered), or
    /// `timeout` passes.
    ///
    /// # Errors
    /// [`Status::ConnectionFailed`] when it isn't up in time.
    pub async fn connected(&self, timeout: Duration) -> Result<(), Status> {
        self.conn(timeout).await.map(drop)
    }

    async fn conn(&self, timeout: Duration) -> Result<Arc<Conn>, Status> {
        let mut rx = self.inner.conn.subscribe();
        let wait = rx.wait_for(Option::is_some);
        match tokio::time::timeout(timeout, wait).await {
            Ok(Ok(conn)) => conn.clone().ok_or(Status::ConnectionFailed),
            _ => Err(Status::ConnectionFailed),
        }
    }

    /// Calls `method` of `object` with `args` (a struct or map), within
    /// [`crate::DEFAULT_TIMEOUT`].
    ///
    /// # Errors
    /// The call's status, or [`Status::ParseError`] for a reply that isn't
    /// an `R`.
    pub async fn call<A, R>(&self, object: &str, method: &str, args: &A) -> Result<R, Status>
    where
        A: Serialize + Sync + ?Sized,
        R: DeserializeOwned,
    {
        self.call_with_timeout(object, method, args, crate::DEFAULT_TIMEOUT)
            .await
    }

    /// [`Self::call`] with a deadline of its own.
    ///
    /// # Errors
    /// As [`Self::call`].
    pub async fn call_with_timeout<A, R>(
        &self,
        object: &str,
        method: &str,
        args: &A,
        timeout: Duration,
    ) -> Result<R, Status>
    where
        A: Serialize + Sync + ?Sized,
        R: DeserializeOwned,
    {
        let data = to_table_bytes(args).map_err(|_| Status::InvalidArgument)?;
        let work = async {
            let conn = self.conn(timeout).await?;
            let cached = lock(&self.inner.lookups).get(object).copied();
            let id = match cached {
                Some(id) => id,
                None => self.lookup_id(&conn, object).await?,
            };
            match conn.invoke(id, method, &data, timeout).await {
                // gone and back under a new id (its daemon restarted)
                Err(Status::NotFound) if cached.is_some() => {
                    let _ = lock(&self.inner.lookups).remove(object);
                    let fresh = self.lookup_id(&conn, object).await?;
                    if fresh == id {
                        Err(Status::NotFound)
                    } else {
                        conn.invoke(fresh, method, &data, timeout).await
                    }
                }
                other => other,
            }
        };
        let reply = tokio::time::timeout(timeout, work)
            .await
            .map_err(|_| Status::Timeout)??;
        from_reply_bytes(reply.as_deref().unwrap_or_default()).map_err(|e| {
            debug!("{object} {method}: reply unreadable: {e}");
            Status::ParseError
        })
    }

    async fn lookup_id(&self, conn: &Conn, object: &str) -> Result<u32, Status> {
        let found = conn.lookup(Some(object)).await?;
        let id = found
            .iter()
            .find(|o| o.path == object)
            .map(|o| o.id)
            .ok_or(Status::NotFound)?;
        let _ = lock(&self.inner.lookups).insert(object.to_owned(), id);
        Ok(id)
    }

    /// The objects whose names match `pattern` (`ubus list` syntax: a name,
    /// or a prefix ending in `*`), or all of them.
    ///
    /// # Errors
    /// The lookup's status ([`Status::NotFound`] when nothing matches).
    pub async fn list(&self, pattern: Option<&str>) -> Result<Vec<ObjectInfo>, Status> {
        let conn = self.conn(CONTROL_TIMEOUT).await?;
        conn.lookup(pattern).await
    }
}

/// Keeps a connection up and the objects registered on it.
async fn supervise(bus: Bus) {
    let mut stop = bus.inner.stop.subscribe();
    let mut backoff = BACKOFF_MIN;
    let mut quiet_failures = 0_u32;
    while !*stop.borrow() {
        match UnixStream::connect(&bus.inner.path).await {
            Ok(stream) => match Conn::open(stream).await {
                Ok((conn, reader)) => {
                    if quiet_failures > 0 {
                        info!("connected to ubusd again");
                    }
                    quiet_failures = 0;
                    backoff = BACKOFF_MIN;
                    serve(&bus, conn, reader, &mut stop).await;
                }
                Err(e) => warn!("ubusd's greeting: {e}"),
            },
            Err(e) => {
                // ubusd restarting: say so once, not every 200 ms
                if quiet_failures == 0 {
                    warn!("can't reach ubusd at {}: {e}", bus.inner.path.display());
                }
                quiet_failures = quiet_failures.saturating_add(1);
            }
        }
        if *stop.borrow() {
            break;
        }
        let jitter = Duration::from_millis(u64::from(std::process::id() % 97));
        tokio::select! {
            () = tokio::time::sleep(backoff.saturating_add(jitter)) => {}
            _ = stop.changed() => {}
        }
        backoff = backoff.saturating_mul(2).min(BACKOFF_MAX);
    }
    let _ = bus.inner.conn.send_replace(None);
}

/// One connection's life: register, answer, retry what didn't register.
async fn serve(bus: &Bus, conn: Arc<Conn>, reader: Reader, stop: &mut watch::Receiver<bool>) {
    let (done_tx, mut done) = oneshot::channel();
    let reading = Arc::clone(&conn);
    let reader_bus = bus.clone();
    drop(tokio::spawn(async move {
        let result = reading.read_loop(reader, &reader_bus).await;
        drop(done_tx.send(result));
    }));
    lock(&bus.inner.lookups).clear();
    let mut waiting: Vec<Arc<Object>> = bus.inner.objects.clone();
    let mut announced = false;
    loop {
        let mut left = Vec::new();
        for object in waiting {
            match conn.add_object(&object).await {
                Ok(id) => debug!("serving {} (id {id:08x})", object.name()),
                Err(status) => {
                    error!(
                        "can't register {}: {status} (another process holds it?)",
                        object.name()
                    );
                    left.push(object);
                }
            }
        }
        waiting = left;
        if !announced {
            announced = true;
            let _ = bus.inner.conn.send_replace(Some(Arc::clone(&conn)));
            notices::attach_all(bus, &conn).await;
        }
        let wait_retry = async {
            if waiting.is_empty() {
                std::future::pending::<()>().await;
            } else {
                tokio::time::sleep(REGISTER_RETRY).await;
            }
        };
        tokio::select! {
            result = &mut done => {
                if let Ok(Err(e)) = result {
                    warn!("ubus connection lost: {e}");
                } else {
                    warn!("ubus connection closed");
                }
                break;
            }
            _ = stop.changed() => break,
            () = wait_retry => {}
        }
    }
    let _ = bus.inner.conn.send_replace(None);
    conn.close();
}

/// A reply's way back: the call's sequence number, its caller, the object.
#[derive(Debug, Clone, Copy)]
struct ReplyTo {
    seq: u16,
    peer: u32,
    objid: u32,
}

#[derive(Debug)]
enum Incoming {
    Data(Vec<u8>),
    Status(i32),
}

#[derive(Debug)]
struct Pending {
    tx: mpsc::UnboundedSender<Incoming>,
    /// An object being registered: served from the moment its id is known,
    /// before any call to it can be read.
    registering: Option<Registering>,
}

#[derive(Debug, Clone)]
enum Registering {
    Object(Arc<Object>),
    Receiver(Receiver),
}

#[derive(Debug)]
struct Reader {
    stream: OwnedReadHalf,
    writer_gone: oneshot::Receiver<()>,
}

#[derive(Debug)]
pub(crate) struct Conn {
    out: mpsc::Sender<Vec<u8>>,
    /// Set when the connection is given up: its reader and writer stop,
    /// and the socket closes (ubusd then drops the objects it served).
    closing: watch::Sender<bool>,
    seq: AtomicU16,
    pending: Mutex<HashMap<(u16, u32), Pending>>,
    served: Mutex<HashMap<u32, Arc<Object>>>,
    /// Our nameless objects: subscriptions and listeners.
    receivers: Mutex<HashMap<u32, Receiver>>,
}

/// Takes a pending request out of the table when its waiter is done (or
/// dropped: a call given up on leaves nothing behind).
struct PendingGuard<'a> {
    conn: &'a Conn,
    key: (u16, u32),
}

impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        drop(lock(&self.conn.pending).remove(&self.key));
    }
}

impl Conn {
    /// Reads ubusd's greeting and starts the writer.
    async fn open(stream: UnixStream) -> Result<(Arc<Self>, Reader), Error> {
        let (mut rd, mut wr) = stream.into_split();
        let mut start = [0_u8; 12];
        let _: usize = tokio::time::timeout(CONTROL_TIMEOUT, rd.read_exact(&mut start))
            .await
            .map_err(|_| Error::Malformed("no greeting from ubusd"))??;
        let (header, rest) = proto::parse_start(&start)?;
        let mut body = vec![0; rest];
        let _: usize = tokio::time::timeout(CONTROL_TIMEOUT, rd.read_exact(&mut body))
            .await
            .map_err(|_| Error::Malformed("incomplete greeting from ubusd"))??;
        if header.ty != msg::HELLO || header.peer <= 1 {
            return Err(Error::Malformed("not ubusd's greeting"));
        }
        let (out, mut queue) = mpsc::channel::<Vec<u8>>(OUT_QUEUE);
        let (gone_tx, gone_rx) = oneshot::channel();
        let (closing, mut closed) = watch::channel(false);
        drop(tokio::spawn(async move {
            loop {
                let next = tokio::select! {
                    frame = queue.recv() => frame,
                    _ = closed.wait_for(|c| *c) => None,
                };
                let Some(frame) = next else { break };
                if let Err(e) = wr.write_all(&frame).await {
                    warn!("ubus write: {e}");
                    break;
                }
            }
            wr.shutdown().await.unwrap_or(());
            gone_tx.send(()).unwrap_or(());
        }));
        let conn = Self {
            out,
            closing,
            seq: AtomicU16::new(0),
            pending: Mutex::new(HashMap::new()),
            served: Mutex::new(HashMap::new()),
            receivers: Mutex::new(HashMap::new()),
        };
        Ok((
            Arc::new(conn),
            Reader {
                stream: rd,
                writer_gone: gone_rx,
            },
        ))
    }

    fn close(&self) {
        let _ = self.closing.send_replace(true);
        lock(&self.pending).clear();
        lock(&self.served).clear();
        lock(&self.receivers).clear();
    }

    /// Registers a nameless object for a subscription or a listener.
    pub(crate) async fn add_receiver(&self, receiver: Receiver) -> Result<u32, Status> {
        let data = self
            .request(
                msg::ADD_OBJECT,
                0,
                &BlobBuf::new(),
                CONTROL_TIMEOUT,
                Some(Registering::Receiver(receiver)),
            )
            .await?;
        data.iter()
            .find_map(|d| Fields::parse(d).ok().and_then(|f| f.objid))
            .ok_or(Status::NoData)
    }

    /// Unregisters one.
    pub(crate) async fn drop_receiver(&self, id: u32) {
        drop(lock(&self.receivers).remove(&id));
        self.remove_object_id(id).await;
    }

    /// Sends `REMOVE_OBJECT` for an already-detached receiver id.
    pub(crate) async fn remove_object_id(&self, id: u32) {
        let mut body = BlobBuf::new();
        if body.put_u32(attr::OBJID, id).is_ok() {
            drop(
                self.request(msg::REMOVE_OBJECT, 0, &body, CONTROL_TIMEOUT, None)
                    .await,
            );
        }
    }

    /// Removes and returns all receiver ids belonging to `sink`.
    pub(crate) fn take_receivers_for(&self, sink: &Arc<Sink>) -> Vec<u32> {
        let mut receivers = lock(&self.receivers);
        let ids: Vec<u32> = receivers
            .iter()
            .filter(|(_, r)| Arc::ptr_eq(&r.sink, sink))
            .map(|(id, _)| *id)
            .collect();
        for id in &ids {
            drop(receivers.remove(id));
        }
        ids
    }

    /// `SUBSCRIBE`: object `id` (ours) to `target`.
    pub(crate) async fn watch(&self, id: u32, target: u32) -> Result<(), Status> {
        let mut body = BlobBuf::new();
        body.put_u32(attr::OBJID, id)
            .map_err(|_| Status::InvalidArgument)?;
        body.put_u32(attr::TARGET, target)
            .map_err(|_| Status::InvalidArgument)?;
        self.request(msg::SUBSCRIBE, 0, &body, CONTROL_TIMEOUT, None)
            .await
            .map(drop)
    }

    pub(crate) fn has_receiver(&self, sink: &Arc<Sink>) -> bool {
        lock(&self.receivers)
            .values()
            .any(|r| Arc::ptr_eq(&r.sink, sink))
    }

    pub(crate) fn subscribed_to(&self, sink: &Arc<Sink>, path: &str) -> bool {
        lock(&self.receivers)
            .values()
            .any(|r| Arc::ptr_eq(&r.sink, sink) && r.object == path)
    }

    async fn read_loop(self: &Arc<Self>, mut reader: Reader, bus: &Bus) -> Result<(), Error> {
        let mut closed = self.closing.subscribe();
        loop {
            let mut start = [0_u8; 12];
            tokio::select! {
                read = reader.stream.read_exact(&mut start) => { let _: usize = read?; }
                _ = &mut reader.writer_gone => return Err(Error::Malformed("ubus writer stopped")),
                _ = closed.wait_for(|c| *c) => return Ok(()),
            }
            let (header, rest) = proto::parse_start(&start)?;
            let mut body = vec![0; rest];
            tokio::select! {
                read = reader.stream.read_exact(&mut body) => { let _: usize = read?; }
                _ = &mut reader.writer_gone => return Err(Error::Malformed("ubus writer stopped")),
                _ = closed.wait_for(|c| *c) => return Ok(()),
            }
            match header.ty {
                msg::STATUS | msg::DATA => self.deliver(header, body),
                msg::INVOKE => self.dispatch(header, &body, bus),
                // a subscription's target went away: remove synchronously so an
                // immediate object-add event subscribes again cleanly
                msg::UNSUBSCRIBE => {
                    if let Some(id) = Fields::parse(&body).ok().and_then(|f| f.objid) {
                        drop(lock(&self.receivers).remove(&id));
                        let conn = Arc::clone(self);
                        drop(tokio::spawn(async move { conn.remove_object_id(id).await }));
                    }
                }
                _ => {}
            }
        }
    }

    fn deliver(&self, header: Header, body: Vec<u8>) {
        let mut pending = lock(&self.pending);
        let Some(entry) = pending.get(&(header.seq, header.peer)) else {
            return;
        };
        let incoming = if header.ty == msg::STATUS {
            // libubus reads a status without its code as "invalid argument"
            let code = Fields::parse(&body).ok().and_then(|f| f.status);
            Incoming::Status(code.unwrap_or(Status::InvalidArgument.code()))
        } else {
            if let Some(registering) = &entry.registering
                && let Some(id) = Fields::parse(&body).ok().and_then(|f| f.objid)
            {
                match registering {
                    Registering::Object(object) => {
                        drop(lock(&self.served).insert(id, Arc::clone(object)));
                    }
                    Registering::Receiver(r) => drop(lock(&self.receivers).insert(id, r.clone())),
                }
            }
            Incoming::Data(body)
        };
        if entry.tx.send(incoming).is_err() {
            drop(pending.remove(&(header.seq, header.peer)));
        }
    }

    /// A call to one of our objects: checked here, answered in a task.
    fn dispatch(self: &Arc<Self>, header: Header, body: &[u8], bus: &Bus) {
        let Ok(fields) = Fields::parse(body) else {
            return;
        };
        // libubus ignores an invoke without an object id
        let Some(objid) = fields.objid else {
            return;
        };
        let to = ReplyTo {
            seq: header.seq,
            peer: header.peer,
            objid,
        };
        let no_reply = fields.no_reply.unwrap_or(false);
        let receiver = lock(&self.receivers).get(&objid).cloned();
        if let Some(receiver) = receiver {
            let method = String::from_utf8_lossy(fields.method.unwrap_or_default()).into_owned();
            notices::deliver(
                self,
                bus,
                &receiver,
                &method,
                fields.data.unwrap_or_default(),
            );
            // ubusd's own events come from peer 0: nobody to answer
            if !no_reply && header.peer != 0 {
                self.reply_status(to, Status::Ok);
            }
            return;
        }
        let object = lock(&self.served).get(&objid).cloned();
        let found = object.as_ref().map_or(Err(Status::NotFound), |object| {
            let name = fields.method.ok_or(Status::InvalidArgument)?;
            let method = object
                .methods
                .iter()
                .position(|m| m.name.as_bytes() == name)
                .ok_or(Status::MethodNotFound)?;
            let data = fields.data.ok_or(Status::InvalidArgument)?;
            Ok((method, data))
        });
        let (object, method, data) = match (object, found) {
            (Some(object), Ok((method, data))) => (object, method, data),
            (_, Err(status)) => {
                if !no_reply {
                    self.reply_status(to, status);
                }
                return;
            }
            (None, Ok(_)) => return,
        };
        let Some(m) = object.methods.get(method) else {
            return;
        };
        if let Err(status) = policy::check(m.policy, data) {
            debug!("{} {}: arguments refused", object.name(), m.name);
            if !no_reply {
                self.reply_status(to, status);
            }
            return;
        }
        let call = Call {
            object: Arc::clone(&object.name),
            method: Arc::clone(&m.name),
            session: policy::session(data),
            bus: bus.clone(),
        };
        let handler = Arc::clone(&m.handler);
        let timeout = m.timeout;
        let limit = Arc::clone(&bus.inner.limit);
        let data = data.to_vec();
        let conn = Arc::clone(self);
        drop(tokio::spawn(async move {
            let name = format!("{} {}", call.object, call.method);
            let outcome = run_call(handler, call, data, timeout, limit).await;
            if no_reply {
                return;
            }
            match outcome {
                Ok(table) => conn.reply_data(to, &table, &name).await,
                Err(e) => {
                    if matches!(e.status(), Status::InvalidArgument | Status::NotFound) {
                        debug!("{name}: {e}");
                    } else {
                        warn!("{name}: {e}");
                    }
                    conn.send_status(to, e.status()).await;
                }
            }
        }));
    }

    async fn reply_data(&self, to: ReplyTo, table: &[u8], name: &str) {
        match data_message(to, table) {
            Ok(frame) => {
                if self.out.send(frame).await.is_ok() {
                    self.send_status(to, Status::Ok).await;
                }
            }
            Err(e) => {
                error!("{name}: reply not sent: {e}");
                self.send_status(to, Status::NoMemory).await;
            }
        }
    }

    fn status_message(to: ReplyTo, status: Status) -> Option<Vec<u8>> {
        let mut body = BlobBuf::new();
        body.put_u32(
            attr::STATUS,
            u32::from_be_bytes(status.code().to_be_bytes()),
        )
        .ok()?;
        body.put_u32(attr::OBJID, to.objid).ok()?;
        proto::encode(
            Header {
                ty: msg::STATUS,
                seq: to.seq,
                peer: to.peer,
            },
            &body,
        )
        .ok()
    }

    async fn send_status(&self, to: ReplyTo, status: Status) {
        if let Some(frame) = Self::status_message(to, status) {
            drop(self.out.send(frame).await);
        }
    }

    /// From the reader itself: never waits for the writer.
    fn reply_status(&self, to: ReplyTo, status: Status) {
        if let Some(frame) = Self::status_message(to, status)
            && self.out.try_send(frame).is_err()
        {
            warn!("ubus queue full: a status reply was dropped");
        }
    }

    /// Sends a request and collects its data messages until its status.
    async fn request(
        &self,
        ty: u8,
        peer: u32,
        body: &BlobBuf,
        timeout: Duration,
        registering: Option<Registering>,
    ) -> Result<Vec<Vec<u8>>, Status> {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let frame =
            proto::encode(Header { ty, seq, peer }, body).map_err(|_| Status::InvalidArgument)?;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let key = (seq, peer);
        drop(lock(&self.pending).insert(key, Pending { tx, registering }));
        let _guard = PendingGuard { conn: self, key };
        let mut data = Vec::new();
        let exchange = async {
            if self.out.send(frame).await.is_err() {
                return Status::ConnectionFailed;
            }
            while let Some(incoming) = rx.recv().await {
                match incoming {
                    Incoming::Data(reply) => data.push(reply),
                    Incoming::Status(code) => return Status::from_code(code),
                }
            }
            Status::ConnectionFailed
        };
        match tokio::time::timeout(timeout, exchange).await {
            Ok(Status::Ok) => Ok(data),
            Ok(status) => Err(status),
            Err(_) => Err(Status::Timeout),
        }
    }

    async fn add_object(&self, object: &Arc<Object>) -> Result<u32, Status> {
        let mut body = BlobBuf::new();
        let built = (|| -> Result<(), Error> {
            body.put_string(attr::OBJPATH, object.name())?;
            let sig = body.open_attr(attr::SIGNATURE)?;
            for m in &object.methods {
                write_signature(&mut body, &m.name, m.policy)?;
            }
            body.close(sig)
        })();
        built.map_err(|_| Status::InvalidArgument)?;
        let data = self
            .request(
                msg::ADD_OBJECT,
                0,
                &body,
                CONTROL_TIMEOUT,
                Some(Registering::Object(Arc::clone(object))),
            )
            .await?;
        data.iter()
            .find_map(|d| Fields::parse(d).ok().and_then(|f| f.objid))
            .ok_or(Status::NoData)
    }

    pub(crate) async fn lookup(&self, pattern: Option<&str>) -> Result<Vec<ObjectInfo>, Status> {
        let mut body = BlobBuf::new();
        if let Some(pattern) = pattern {
            body.put_string(attr::OBJPATH, pattern)
                .map_err(|_| Status::InvalidArgument)?;
        }
        let data = self
            .request(msg::LOOKUP, 0, &body, CONTROL_TIMEOUT, None)
            .await?;
        Ok(data.iter().filter_map(|d| object_info(d)).collect())
    }

    pub(crate) async fn invoke(
        &self,
        id: u32,
        method: &str,
        args: &[u8],
        timeout: Duration,
    ) -> Result<Option<Vec<u8>>, Status> {
        let mut body = BlobBuf::new();
        let built = (|| -> Result<(), Error> {
            body.put_u32(attr::OBJID, id)?;
            body.put_string(attr::METHOD, method)?;
            body.put_attr(attr::DATA, args)
        })();
        built.map_err(|_| Status::InvalidArgument)?;
        let data = self.request(msg::INVOKE, id, &body, timeout, None).await?;
        Ok(data.iter().find_map(|d| {
            Fields::parse(d)
                .ok()
                .and_then(|f| f.data)
                .map(<[u8]>::to_vec)
        }))
    }
}

/// Runs one handler in a task of its own, within its deadline, holding a
/// turn under the limit.
async fn run_call(
    handler: Arc<HandlerFn>,
    call: Call,
    data: Vec<u8>,
    timeout: Duration,
    limit: Arc<Semaphore>,
) -> Outcome {
    let started = tokio::time::Instant::now();
    let Ok(Ok(permit)) = tokio::time::timeout(timeout, limit.acquire_owned()).await else {
        return Err(HandlerError::new(
            Status::Timeout,
            "no turn within the deadline",
        ));
    };
    let left = timeout.saturating_sub(started.elapsed());
    let mut task = tokio::spawn(async move { handler(call, data).await });
    let outcome = match tokio::time::timeout(left, &mut task).await {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(join)) if join.is_panic() => Err(HandlerError::unknown(
            "the handler panicked (see the log above)",
        )),
        Ok(Err(_)) => Err(HandlerError::unknown("the handler was cancelled")),
        Err(_) => {
            task.abort();
            Err(HandlerError::new(
                Status::Timeout,
                format!("no answer within {timeout:?}"),
            ))
        }
    };
    drop(permit);
    outcome
}

fn data_message(to: ReplyTo, table: &[u8]) -> Result<Vec<u8>, Error> {
    let mut body = BlobBuf::new();
    body.put_u32(attr::OBJID, to.objid)?;
    body.put_attr(attr::DATA, table)?;
    proto::encode(
        Header {
            ty: msg::DATA,
            seq: to.seq,
            peer: to.peer,
        },
        &body,
    )
}

/// A lookup reply's object.
fn object_info(body: &[u8]) -> Option<ObjectInfo> {
    let f = Fields::parse(body).ok()?;
    let path = String::from_utf8_lossy(f.objpath?).into_owned();
    let id = f.objid?;
    let signature = f.signature.map_or(serde_json::Value::Null, signature_json);
    Some(ObjectInfo {
        path,
        id,
        signature,
    })
}

/// A signature's blobmsg tables as JSON: `{ method: { argument: type } }`.
fn signature_json(sig: &[u8]) -> serde_json::Value {
    let mut methods = serde_json::Map::new();
    for attr in crate::blob::Attrs::new(sig).filter_map(Result::ok) {
        let Ok(m) = crate::blob::MsgAttr::parse(attr) else {
            continue;
        };
        if m.ty != msg_type::TABLE {
            continue;
        }
        let args: serde_json::Value = from_table_bytes(m.data).unwrap_or_default();
        drop(methods.insert(String::from_utf8_lossy(m.name).into_owned(), args));
    }
    serde_json::Value::Object(methods)
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use std::time::Instant;

    use serde::Deserialize;
    use serde_json::{Value, json};

    use super::*;
    use crate::testing::FakeUbusd;
    use crate::{ArgType, HandlerError, NO_ARGS, Policy};

    const ECHO: &Policy = &[("text", ArgType::String), ("n", ArgType::Int32)];
    const MS: &Policy = &[("ms", ArgType::Int32)];

    #[derive(Debug, Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    struct Ms {
        ms: u64,
    }

    #[allow(clippy::unused_async, reason = "handlers are async")]
    async fn echo(call: Call, args: Value) -> Result<Value, HandlerError> {
        Ok(json!({ "args": args, "method": call.method() }))
    }

    async fn sleep(_: Call, args: Ms) -> Result<Value, HandlerError> {
        tokio::time::sleep(Duration::from_millis(args.ms)).await;
        Ok(json!({ "slept": args.ms }))
    }

    #[allow(clippy::unused_async, reason = "handlers are async")]
    async fn boom(_: Call, (): ()) -> Result<Value, HandlerError> {
        panic!("on purpose");
    }

    #[allow(clippy::unused_async, reason = "handlers are async")]
    async fn big(_: Call, (): ()) -> Result<Value, HandlerError> {
        Ok(json!({ "text": "x".repeat(MAX_MSG_LEN_FOR_TEST) }))
    }

    const MAX_MSG_LEN_FOR_TEST: usize = proto::MAX_MSG_LEN + 10;

    fn object(name: &str) -> Object {
        Object::new(name)
            .method("echo", ECHO, echo)
            .method_with_timeout("sleep", MS, Duration::from_millis(500), sleep)
            .method("boom", NO_ARGS, boom)
            .method("big", NO_ARGS, big)
    }

    async fn setup() -> (FakeUbusd, Bus, Bus) {
        let fake = FakeUbusd::start().unwrap();
        let server = Bus::start_at(fake.path(), vec![object("test.obj")]);
        server.connected(Duration::from_secs(5)).await.unwrap();
        let client = Bus::start_at(fake.path(), Vec::new());
        client.connected(Duration::from_secs(5)).await.unwrap();
        (fake, server, client)
    }

    #[tokio::test]
    async fn serves_and_calls() {
        let (fake, _server, client) = setup().await;
        assert_eq!(fake.objects(), vec!["test.obj".to_owned()]);
        let reply: Value = client
            .call(
                "test.obj",
                "echo",
                &json!({"text": "hi", "n": 5_000_000_000_i64}),
            )
            .await
            .unwrap();
        assert_eq!(
            reply,
            json!({"args": {"text": "hi", "n": 5_000_000_000_i64}, "method": "echo"})
        );
    }

    #[tokio::test]
    async fn refuses_bad_arguments_and_methods() {
        let (_fake, _server, client) = setup().await;
        let r: Result<Value, _> = client.call("test.obj", "echo", &json!({"nope": 1})).await;
        assert_eq!(r, Err(Status::InvalidArgument));
        let r: Result<Value, _> = client.call("test.obj", "echo", &json!({"n": "five"})).await;
        assert_eq!(r, Err(Status::InvalidArgument));
        let r: Result<Value, _> = client.call("test.obj", "nope", &json!({})).await;
        assert_eq!(r, Err(Status::MethodNotFound));
        let r: Result<Value, _> = client.call("no.such", "echo", &json!({})).await;
        assert_eq!(r, Err(Status::NotFound));
    }

    #[tokio::test]
    async fn a_panic_costs_only_its_call() {
        let (_fake, _server, client) = setup().await;
        let r: Result<Value, _> = client.call("test.obj", "boom", &json!({})).await;
        assert_eq!(r, Err(Status::UnknownError));
        let ok: Value = client
            .call("test.obj", "echo", &json!({"text": "after"}))
            .await
            .unwrap();
        assert_eq!(ok["args"]["text"], "after");
    }

    #[tokio::test]
    async fn a_late_handler_times_out_alone() {
        let (_fake, _server, client) = setup().await;
        let (slow_args, quick_args) = (json!({"ms": 3000}), json!({"text": "quick"}));
        let late = client.call::<_, Value>("test.obj", "sleep", &slow_args);
        let quick = client.call::<_, Value>("test.obj", "echo", &quick_args);
        let (late, quick) = tokio::join!(late, quick);
        assert_eq!(late, Err(Status::Timeout));
        assert!(quick.is_ok());
    }

    #[tokio::test]
    async fn calls_run_side_by_side() {
        let (_fake, _server, client) = setup().await;
        let started = Instant::now();
        let tasks: Vec<_> = (0..8)
            .map(|_| {
                let c = client.clone();
                tokio::spawn(async move {
                    c.call::<_, Value>("test.obj", "sleep", &json!({"ms": 200}))
                        .await
                })
            })
            .collect();
        let mut results = Vec::new();
        for t in tasks {
            results.push(t.await.unwrap());
        }
        assert!(results.iter().all(Result::is_ok), "{results:?}");
        assert!(
            started.elapsed() < Duration::from_millis(1200),
            "{:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn a_reply_too_big_is_refused_and_the_connection_stays() {
        let (_fake, _server, client) = setup().await;
        let r: Result<Value, _> = client.call("test.obj", "big", &json!({})).await;
        assert_eq!(r, Err(Status::NoMemory));
        let ok: Result<Value, _> = client.call("test.obj", "echo", &json!({})).await;
        assert!(ok.is_ok());
    }

    #[tokio::test]
    async fn comes_back_after_ubusd_restarts() {
        let (fake, _server, client) = setup().await;
        let _: Value = client.call("test.obj", "echo", &json!({})).await.unwrap();
        fake.restart().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut back = false;
        while Instant::now() < deadline {
            let r: Result<Value, _> = client
                .call("test.obj", "echo", &json!({"text": "back"}))
                .await;
            if r.is_ok() {
                back = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(back, "never came back");
        assert_eq!(fake.objects(), vec!["test.obj".to_owned()]);
    }

    #[tokio::test]
    async fn finds_an_object_again_after_its_owner_restarts() {
        let (fake, server, client) = setup().await;
        let _: Value = client.call("test.obj", "echo", &json!({})).await.unwrap();
        server.stop();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !fake.objects().is_empty() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let again = Bus::start_at(fake.path(), vec![object("test.obj")]);
        again.connected(Duration::from_secs(5)).await.unwrap();
        // the client's cached id is stale: it looks the object up again
        let r: Value = client
            .call("test.obj", "echo", &json!({"text": "new owner"}))
            .await
            .unwrap();
        assert_eq!(r["args"]["text"], "new owner");
    }

    #[tokio::test]
    async fn a_name_taken_is_retried() {
        let (fake, server, _client) = setup().await;
        let second = Bus::start_at(fake.path(), vec![object("test.obj")]);
        second.connected(Duration::from_secs(5)).await.unwrap();
        server.stop();
        // the second registers it once the first lets go (its retry)
        let deadline = Instant::now() + REGISTER_RETRY + Duration::from_secs(3);
        let mut taken = false;
        while Instant::now() < deadline {
            let r: Result<Value, _> = second.call("test.obj", "echo", &json!({})).await;
            if r.is_ok() {
                taken = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        assert!(taken);
    }

    #[tokio::test]
    async fn lists_objects() {
        let (_fake, _server, client) = setup().await;
        let all = client.list(Some("test.*")).await.unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].path, "test.obj");
        assert_eq!(all[0].signature["echo"], json!({"text": 3, "n": 5}));
        assert_eq!(client.list(Some("nothing.*")).await, Err(Status::NotFound));
    }

    #[tokio::test]
    async fn calls_fail_quickly_without_ubusd() {
        let dir = tempfile::tempdir().unwrap();
        let bus = Bus::start_at(dir.path().join("none.sock"), Vec::new());
        let started = Instant::now();
        let r: Result<Value, _> = bus
            .call_with_timeout("x", "y", &json!({}), Duration::from_millis(300))
            .await;
        assert!(matches!(r, Err(Status::ConnectionFailed | Status::Timeout)));
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
