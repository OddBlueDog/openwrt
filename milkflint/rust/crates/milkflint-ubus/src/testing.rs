//! A small ubusd for tests (feature `testing`).
//!
//! Enough of the real one (ubus `ubusd_proto.c`, `ubusd_event.c`) for
//! [`crate::Bus`] to serve and call through it on a Mac: it greets clients,
//! registers objects (named or not) and looks them up, forwards calls to
//! their owners and the replies back, subscriptions and notifications,
//! events (`register`, `send`, and its own `ubus.object.add`), the
//! `UNSUBSCRIBE` of a target that went away, and can restart (dropping every
//! client and object, as ubusd's restart does).

mod logged;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::blob::BlobBuf;
use crate::bus::Bus;
use crate::object::Object;
use crate::proto::{self, Fields, Header, attr, msg};
use crate::status::Status;

pub use logged::Logged;

/// ubusd's event object.
const EVENT_OBJECT: u32 = 1;

/// An object as the fake ubusd keeps it.
#[derive(Debug, Clone)]
struct Registered {
    name: Option<String>,
    owner: u32,
    signature: Vec<u8>,
}

type Outbox = mpsc::UnboundedSender<Vec<u8>>;

#[derive(Debug, Default)]
struct State {
    next_id: u32,
    clients: HashMap<u32, Outbox>,
    objects: HashMap<u32, Registered>,
    /// (subscriber object, target object)
    subscriptions: Vec<(u32, u32)>,
    /// (listener object, pattern)
    listeners: Vec<(u32, String)>,
}

impl State {
    /// Ids past `i32::MAX`, as ubusd's random ones often are: anything that
    /// sends one as a 64-bit number fails here as it would there.
    fn alloc(&mut self) -> u32 {
        self.next_id = self.next_id.wrapping_add(1).max(0xf000_0100);
        self.next_id
    }

    fn by_name(&self, name: &str) -> Option<u32> {
        self.objects
            .iter()
            .find(|(_, o)| o.name.as_deref() == Some(name))
            .map(|(id, _)| *id)
    }

    fn owner_of(&self, id: u32) -> Option<Outbox> {
        self.objects
            .get(&id)
            .and_then(|o| self.clients.get(&o.owner))
            .cloned()
    }

    /// Objects gone; their subscribers told (`UNSUBSCRIBE`), as ubusd tells
    /// them.
    fn forget(&mut self, gone: &[u32]) {
        self.objects.retain(|id, _| !gone.contains(id));
        for (sub, target) in &self.subscriptions {
            if let (true, Some(owner)) = (gone.contains(target), self.owner_of(*sub)) {
                let mut body = BlobBuf::new();
                body.put_u32(attr::OBJID, *sub).unwrap_or(());
                body.put_u32(attr::TARGET, *target).unwrap_or(());
                let told = frame(msg::UNSUBSCRIBE, 0, 0, &body);
                owner.send(told).unwrap_or(());
            }
        }
        self.subscriptions
            .retain(|(sub, t)| !gone.contains(t) && !gone.contains(sub));
        self.listeners.retain(|(obj, _)| !gone.contains(obj));
    }

    /// An event to every listener whose pattern matches, from ubusd (peer 0).
    fn event(&self, id: &str, data: &[u8]) {
        for (obj, pattern) in &self.listeners {
            let hit = pattern
                .strip_suffix('*')
                .map_or(id == pattern, |prefix| id.starts_with(prefix));
            if let (true, Some(owner)) = (hit, self.owner_of(*obj)) {
                let mut body = BlobBuf::new();
                body.put_u32(attr::OBJID, *obj).unwrap_or(());
                body.put_string(attr::METHOD, id).unwrap_or(());
                body.put_attr(attr::DATA, data).unwrap_or(());
                owner.send(frame(msg::INVOKE, 0, 0, &body)).unwrap_or(());
            }
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A ubusd on a socket in a temporary folder.
#[derive(Debug)]
pub struct FakeUbusd {
    path: PathBuf,
    state: Arc<Mutex<State>>,
    tasks: Arc<Mutex<Vec<JoinHandle<()>>>>,
    _dir: tempfile::TempDir,
}

impl FakeUbusd {
    /// Starts one.
    ///
    /// # Errors
    /// No temporary folder, or the socket can't be bound.
    pub fn start() -> std::io::Result<Self> {
        let dir = tempfile::tempdir()?;
        let fake = Self {
            path: dir.path().join("ubus.sock"),
            state: Arc::new(Mutex::new(State::default())),
            tasks: Arc::new(Mutex::new(Vec::new())),
            _dir: dir,
        };
        fake.listen()?;
        Ok(fake)
    }

    /// Its socket, for [`crate::Bus::start_at`].
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The names of the (named) objects registered now.
    pub fn objects(&self) -> Vec<String> {
        let mut names: Vec<String> = lock(&self.state)
            .objects
            .values()
            .filter_map(|o| o.name.clone())
            .collect();
        names.sort();
        names
    }

    /// How many objects without a name (subscriptions and listeners) there
    /// are now.
    #[cfg(test)]
    pub(crate) fn nameless(&self) -> usize {
        let state = lock(&self.state);
        state.objects.values().filter(|o| o.name.is_none()).count()
    }

    /// As ubusd restarting: every client's connection closed, every object
    /// gone, the socket back a moment later.
    ///
    /// # Errors
    /// The socket can't be bound again.
    pub fn restart(&self) -> std::io::Result<()> {
        self.stop_tasks();
        // one lock: the old count read, then the state cleared
        let mut state = lock(&self.state);
        let next_id = state.next_id;
        *state = State {
            next_id,
            ..State::default()
        };
        drop(state);
        drop(std::fs::remove_file(&self.path));
        self.listen()
    }

    fn stop_tasks(&self) {
        let tasks: Vec<JoinHandle<()>> = lock(&self.tasks).drain(..).collect();
        for task in tasks {
            task.abort();
        }
    }

    fn listen(&self) -> std::io::Result<()> {
        let listener = UnixListener::bind(&self.path)?;
        let state = Arc::clone(&self.state);
        let tasks = Arc::clone(&self.tasks);
        let accept = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let task = tokio::spawn(client(stream, Arc::clone(&state)));
                let mut list = lock(&tasks);
                list.retain(|t| !t.is_finished());
                list.push(task);
            }
        });
        lock(&self.tasks).push(accept);
        Ok(())
    }
}

impl Drop for FakeUbusd {
    fn drop(&mut self) {
        self.stop_tasks();
    }
}

/// Objects on a ubusd of their own, and a client to call them with.
#[derive(Debug)]
pub struct Served {
    client: Bus,
    server: Bus,
    _ubusd: FakeUbusd,
}

impl Drop for Served {
    /// A bus goes on by itself: it would look for this ubusd for as long as
    /// the test runs.
    fn drop(&mut self) {
        self.client.stop();
        self.server.stop();
    }
}

impl Served {
    /// Serves `objects`; `None` when they aren't up within a few seconds.
    pub async fn new(objects: Vec<Object>) -> Option<Self> {
        let ubusd = FakeUbusd::start().ok()?;
        let server = Bus::start_at(ubusd.path(), objects);
        let client = Bus::start_at(ubusd.path(), Vec::new());
        for bus in [&server, &client] {
            bus.connected(std::time::Duration::from_secs(5))
                .await
                .ok()?;
        }
        Some(Self {
            client,
            server,
            _ubusd: ubusd,
        })
    }

    /// The reply to a call, as `ubus call` prints it.
    ///
    /// # Errors
    /// The call's status.
    pub async fn call(
        &self,
        object: &str,
        method: &str,
        args: serde_json::Value,
    ) -> Result<serde_json::Value, Status> {
        self.client.call(object, method, &args).await
    }
}

fn frame(ty: u8, seq: u16, peer: u32, body: &BlobBuf) -> Vec<u8> {
    proto::encode(Header { ty, seq, peer }, body).unwrap_or_default()
}

fn status_frame(seq: u16, peer: u32, status: Status) -> Vec<u8> {
    let mut body = BlobBuf::new();
    body.put_u32(
        attr::STATUS,
        u32::from_be_bytes(status.code().to_be_bytes()),
    )
    .unwrap_or(());
    frame(msg::STATUS, seq, peer, &body)
}

async fn client(stream: UnixStream, state: Arc<Mutex<State>>) {
    let (mut rd, mut wr) = stream.into_split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let id = join(&state, tx.clone());
    let writer = tokio::spawn(async move {
        while let Some(f) = rx.recv().await {
            if wr.write_all(&f).await.is_err() {
                break;
            }
        }
    });
    tx.send(frame(msg::HELLO, 0, id, &BlobBuf::new()))
        .unwrap_or(());
    loop {
        let mut start = [0_u8; 12];
        if rd.read_exact(&mut start).await.is_err() {
            break;
        }
        let Ok((header, rest)) = proto::parse_start(&start) else {
            break;
        };
        let mut body = vec![0; rest];
        if rd.read_exact(&mut body).await.is_err() {
            break;
        }
        let fields = Fields::parse(&body).unwrap_or_default();
        let ctx = Ctx {
            state: &state,
            id,
            tx: &tx,
            header,
        };
        match header.ty {
            msg::ADD_OBJECT => ctx.add_object(&fields),
            msg::REMOVE_OBJECT => ctx.remove_object(&fields),
            msg::LOOKUP => ctx.lookup(&fields),
            msg::INVOKE => ctx.invoke(&fields),
            msg::SUBSCRIBE => ctx.subscribe(&fields),
            msg::NOTIFY => ctx.notify(&fields),
            msg::STATUS | msg::DATA => ctx.respond(&fields, &body),
            _ => ctx.status(Status::InvalidCommand),
        }
    }
    leave(&state, id);
    writer.abort();
}

/// A new client: its id.
fn join(state: &Mutex<State>, tx: Outbox) -> u32 {
    let mut s = lock(state);
    let id = s.alloc();
    drop(s.clients.insert(id, tx));
    id
}

/// A client gone, its objects with it.
fn leave(state: &Mutex<State>, id: u32) {
    let mut s = lock(state);
    drop(s.clients.remove(&id));
    let mut gone = Vec::new();
    for (oid, o) in &s.objects {
        if o.owner == id {
            gone.push(*oid);
        }
    }
    s.forget(&gone);
}

/// One message from one client.
struct Ctx<'a> {
    state: &'a Mutex<State>,
    id: u32,
    tx: &'a Outbox,
    header: Header,
}

impl Ctx<'_> {
    fn reply(&self, frame: Vec<u8>) {
        self.tx.send(frame).unwrap_or(());
    }

    fn status(&self, status: Status) {
        self.reply(status_frame(self.header.seq, self.header.peer, status));
    }

    fn add_object(&self, f: &Fields<'_>) {
        let name = f
            .objpath
            .filter(|p| !p.is_empty())
            .map(|p| String::from_utf8_lossy(p).into_owned());
        let mut s = lock(self.state);
        if name.as_deref().is_some_and(|n| s.by_name(n).is_some()) {
            drop(s);
            return self.status(Status::InvalidArgument);
        }
        let id = s.alloc();
        let signature = f.signature.unwrap_or_default().to_vec();
        drop(s.objects.insert(
            id,
            Registered {
                name: name.clone(),
                owner: self.id,
                signature,
            },
        ));
        let mut data = BlobBuf::new();
        data.put_u32(attr::OBJID, id).unwrap_or(());
        if name.is_some() {
            data.put_u32(attr::OBJTYPE, id).unwrap_or(());
        }
        self.reply(frame(msg::DATA, self.header.seq, self.header.peer, &data));
        self.status(Status::Ok);
        if let Some(path) = &name {
            let ev =
                crate::to_table_bytes(&json!({ "id": crate::notices::id_arg(id), "path": path }))
                    .unwrap_or_default();
            s.event("ubus.object.add", &ev);
        }
        drop(s);
    }

    fn remove_object(&self, f: &Fields<'_>) {
        let id = f.objid.unwrap_or(0);
        let mut s = lock(self.state);
        let owned = s.objects.get(&id).is_some_and(|o| o.owner == self.id);
        if owned {
            s.forget(&[id]);
        }
        drop(s);
        if !owned {
            return self.status(Status::NotFound);
        }
        let mut data = BlobBuf::new();
        data.put_u32(attr::OBJID, id).unwrap_or(());
        self.reply(frame(msg::DATA, self.header.seq, self.header.peer, &data));
        self.status(Status::Ok);
    }

    fn lookup(&self, f: &Fields<'_>) {
        let pattern = f.objpath.map(|p| String::from_utf8_lossy(p).into_owned());
        let matches = |name: &str| {
            pattern.as_deref().is_none_or(|p| {
                p.strip_suffix('*')
                    .map_or(name == p, |prefix| name.starts_with(prefix))
            })
        };
        let s = lock(self.state);
        let mut found: Vec<(String, u32, Vec<u8>)> = s
            .objects
            .iter()
            .filter_map(|(id, o)| o.name.clone().map(|n| (n, *id, o.signature.clone())))
            .filter(|(name, _, _)| matches(name))
            .collect();
        drop(s);
        found.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, id, signature) in &found {
            let mut data = BlobBuf::new();
            data.put_string(attr::OBJPATH, name).unwrap_or(());
            data.put_u32(attr::OBJID, *id).unwrap_or(());
            data.put_u32(attr::OBJTYPE, *id).unwrap_or(());
            data.put_attr(attr::SIGNATURE, signature).unwrap_or(());
            self.reply(frame(msg::DATA, self.header.seq, self.header.peer, &data));
        }
        let none = found.is_empty() && pattern.is_some();
        self.status(if none { Status::NotFound } else { Status::Ok });
    }

    fn invoke(&self, f: &Fields<'_>) {
        let objid = f.objid.unwrap_or(0);
        let method = String::from_utf8_lossy(f.method.unwrap_or_default());
        if objid == EVENT_OBJECT {
            return self.event_object(&method, f.data.unwrap_or_default());
        }
        let owner = lock(self.state).owner_of(objid);
        let Some(owner) = owner else {
            return self.status(Status::NotFound);
        };
        let mut fwd = BlobBuf::new();
        fwd.put_u32(attr::OBJID, objid).unwrap_or(());
        fwd.put_string(attr::METHOD, &method).unwrap_or(());
        fwd.put_attr(attr::DATA, f.data.unwrap_or_default())
            .unwrap_or(());
        // the owner sees the caller as the peer, as ubusd forwards
        owner
            .send(frame(msg::INVOKE, self.header.seq, self.id, &fwd))
            .unwrap_or(());
    }

    /// ubusd's own event object: `register` a listener, `send` an event.
    fn event_object(&self, method: &str, data: &[u8]) {
        let args: serde_json::Value = crate::from_table_bytes(data).unwrap_or_default();
        let mut s = lock(self.state);
        let status = match method {
            "register" => {
                // an INT32 (an id's bits), as ubusd's policy takes it
                let obj = args
                    .get("object")
                    .and_then(serde_json::Value::as_i64)
                    .filter(|o| i32::try_from(*o).is_ok())
                    .and_then(crate::notices::id_from_arg);
                let pattern = args.get("pattern").and_then(serde_json::Value::as_str);
                match (obj, pattern) {
                    (Some(obj), Some(p))
                        if s.objects.get(&obj).is_some_and(|o| o.owner == self.id) =>
                    {
                        s.listeners.push((obj, p.to_owned()));
                        Status::Ok
                    }
                    _ => Status::InvalidArgument,
                }
            }
            "send" => args.get("id").and_then(serde_json::Value::as_str).map_or(
                Status::InvalidArgument,
                |id| {
                    let payload = crate::to_table_bytes(args.get("data").unwrap_or(&json!({})))
                        .unwrap_or_default();
                    s.event(id, &payload);
                    Status::Ok
                },
            ),
            _ => Status::InvalidCommand,
        };
        drop(s);
        self.status(status);
    }

    fn subscribe(&self, f: &Fields<'_>) {
        let (sub, target) = (f.objid.unwrap_or(0), f.target.unwrap_or(0));
        let mut s = lock(self.state);
        let ok = s.objects.get(&sub).is_some_and(|o| o.owner == self.id)
            && s.objects.contains_key(&target);
        if ok {
            s.subscriptions.push((sub, target));
        }
        drop(s);
        self.status(if ok { Status::Ok } else { Status::NotFound });
    }

    /// A notification from an object's owner, to its subscribers. Ours never
    /// ask for a reply ([`Bus::notify`]).
    fn notify(&self, f: &Fields<'_>) {
        let objid = f.objid.unwrap_or(0);
        let method = String::from_utf8_lossy(f.method.unwrap_or_default());
        let s = lock(self.state);
        for (sub, target) in &s.subscriptions {
            if let (true, Some(owner)) = (*target == objid, s.owner_of(*sub)) {
                let mut fwd = BlobBuf::new();
                fwd.put_u32(attr::OBJID, *sub).unwrap_or(());
                fwd.put_string(attr::METHOD, &method).unwrap_or(());
                fwd.put_attr(attr::DATA, f.data.unwrap_or_default())
                    .unwrap_or(());
                fwd.put_u8(attr::NO_REPLY, 1).unwrap_or(());
                let told = frame(msg::INVOKE, self.header.seq, self.id, &fwd);
                owner.send(told).unwrap_or(());
            }
        }
    }

    /// A reply from an object's owner, passed on to its caller with the
    /// object as the peer. From anyone else, or for one that's gone: dropped.
    fn respond(&self, f: &Fields<'_>, body: &[u8]) {
        let Some(objid) = f.objid else { return };
        let s = lock(self.state);
        let owned = s.objects.get(&objid).is_some_and(|o| o.owner == self.id);
        let caller = s.clients.get(&self.header.peer).filter(|_| owned).cloned();
        drop(s);
        let Some(caller) = caller else { return };
        let mut out = Vec::with_capacity(body.len().saturating_add(12));
        out.push(0);
        out.push(self.header.ty);
        out.extend_from_slice(&self.header.seq.to_be_bytes());
        out.extend_from_slice(&objid.to_be_bytes());
        let len = u32::try_from(body.len().saturating_add(4)).unwrap_or(u32::MAX);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(body);
        caller.send(out).unwrap_or(());
    }
}

// Miri cannot open Unix-domain sockets.
#[cfg(test)]
#[cfg(not(miri))]
mod tests {
    use std::time::Duration;

    use super::*;

    /// The owner of an object leaves while a call to it waits. ubusd takes
    /// the object away and tells the caller nothing (`ubusd_proto_free_client`),
    /// so only the call's own deadline ends it.
    #[tokio::test]
    async fn a_call_whose_object_goes_has_only_its_deadline() {
        let fake = FakeUbusd::start().unwrap();
        let called = Arc::new(tokio::sync::Notify::new());
        let at_work = Arc::clone(&called);
        let slow = Object::new("slow").method("wait", crate::NO_ARGS, move |_, (): ()| {
            at_work.notify_one();
            std::future::pending::<Result<(), crate::HandlerError>>()
        });
        let server = Bus::start_at(fake.path(), vec![slow]);
        server.connected(Duration::from_secs(5)).await.unwrap();
        let client = Bus::start_at(fake.path(), Vec::new());
        let args = json!({});
        let wait = Duration::from_secs(1);
        let call = client.call_with_timeout::<_, ()>("slow", "wait", &args, wait);
        let ((), done) = tokio::join!(
            async {
                called.notified().await;
                server.stop();
            },
            call
        );
        assert_eq!(done, Err(Status::Timeout));
        assert_eq!(fake.objects(), Vec::<String>::new());
    }

    #[tokio::test]
    async fn served_objects_end_with_the_test_that_had_them() {
        let running = || {
            tokio::runtime::Handle::current()
                .metrics()
                .num_alive_tasks()
        };
        let before = running();
        drop(Served::new(Vec::new()).await.unwrap());
        let ended = async {
            while running() > before {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(5), ended)
            .await
            .unwrap();
    }

    /// What the real one refuses, so a test can't pass here and fail there.
    #[tokio::test]
    async fn it_refuses_what_ubusd_refuses() {
        let fake = FakeUbusd::start().unwrap();
        let bus = Bus::start_at(fake.path(), Vec::new());
        bus.connected(Duration::from_secs(5)).await.unwrap();
        let conn = bus.current().unwrap();
        let to_events = async |method: &str, args: serde_json::Value| {
            let args = crate::to_table_bytes(&args).unwrap();
            let wait = Duration::from_secs(5);
            let done = conn.invoke(EVENT_OBJECT, method, &args, wait).await;
            done.map(drop)
        };
        let not_ours = json!({"object": 77, "pattern": "x"});
        assert_eq!(
            to_events("register", not_ours).await,
            Err(Status::InvalidArgument)
        );
        let nameless = json!({"data": {}});
        assert_eq!(
            to_events("send", nameless).await,
            Err(Status::InvalidArgument)
        );
        assert_eq!(
            to_events("other", json!({})).await,
            Err(Status::InvalidCommand)
        );
        assert_eq!(to_events("send", json!({"id": "x"})).await, Ok(()));
        // an object that isn't there to remove: the caller isn't told
        conn.remove_object_id(77).await;

        let mut stream = UnixStream::connect(fake.path()).await.unwrap();
        let mut hello = [0; 12];
        let _: usize = stream.read_exact(&mut hello).await.unwrap();
        let ping = frame(msg::PING, 1, 0, &BlobBuf::new());
        stream.write_all(&ping).await.unwrap();
        let mut answer = [0; 20];
        let _: usize = stream.read_exact(&mut answer).await.unwrap();
        let fields = Fields::parse(&answer[12..]).unwrap();
        assert_eq!(
            fields.status,
            Some(Status::InvalidCommand.code()),
            "none of our programs sends one"
        );
        // a reply about an object that isn't the sender's goes nowhere
        let mut caller = UnixStream::connect(fake.path()).await.unwrap();
        let _: usize = caller.read_exact(&mut hello).await.unwrap();
        let (greeting, _) = proto::parse_start(&hello).unwrap();
        let mut reply = BlobBuf::new();
        reply.put_u32(attr::STATUS, 0).unwrap();
        reply.put_u32(attr::OBJID, 77).unwrap();
        let reply = frame(msg::STATUS, 1, greeting.peer, &reply);
        stream.write_all(&reply).await.unwrap();
        for client in [&mut stream, &mut caller] {
            client.write_all(&ping).await.unwrap();
            let _: usize = client.read_exact(&mut answer).await.unwrap();
            let next = Fields::parse(&answer[12..]).unwrap();
            assert_eq!(next.status, Some(Status::InvalidCommand.code()));
        }
        // not a message at all: hung up on
        stream.write_all(&[9; 12]).await.unwrap();
        assert_eq!(stream.read(&mut answer).await.unwrap(), 0);
    }
}
