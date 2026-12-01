//! A small ubusd for tests (feature `testing`).
//!
//! Enough of the real one (ubus `ubusd_proto.c`, `ubusd_event.c`) for
//! [`crate::Bus`] to serve and call through it on a Mac: it greets clients,
//! registers objects (named or not) and looks them up, forwards calls to
//! their owners and the replies back, subscriptions and notifications,
//! events (`register`, `send`, and its own `ubus.object.add`), the
//! `UNSUBSCRIBE` of a target that went away, and can restart (dropping every
//! client and object, as ubusd's restart does).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::blob::BlobBuf;
use crate::proto::{self, Fields, Header, attr, msg};
use crate::status::Status;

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
            msg::PING => ctx.status(Status::Ok),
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

/// A client gone, its objects with it; their subscribers told
/// (`UNSUBSCRIBE`), as ubusd tells them.
fn leave(state: &Mutex<State>, id: u32) {
    let mut s = lock(state);
    drop(s.clients.remove(&id));
    let gone: Vec<u32> = s
        .objects
        .iter()
        .filter(|(_, o)| o.owner == id)
        .map(|(oid, _)| *oid)
        .collect();
    for oid in &gone {
        drop(s.objects.remove(oid));
    }
    let lost: Vec<(u32, u32)> = s
        .subscriptions
        .iter()
        .filter(|(_, t)| gone.contains(t))
        .copied()
        .collect();
    for (sub, target) in &lost {
        if let Some(owner) = s.owner_of(*sub) {
            let mut body = BlobBuf::new();
            body.put_u32(attr::OBJID, *sub).unwrap_or(());
            body.put_u32(attr::TARGET, *target).unwrap_or(());
            owner
                .send(frame(msg::UNSUBSCRIBE, 0, 0, &body))
                .unwrap_or(());
        }
    }
    s.subscriptions
        .retain(|(sub, t)| !gone.contains(t) && !gone.contains(sub));
    s.listeners.retain(|(obj, _)| !gone.contains(obj));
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
        let Some(id) = f.objid else {
            return self.status(Status::InvalidArgument);
        };
        let mut s = lock(self.state);
        let owned = s.objects.get(&id).is_some_and(|o| o.owner == self.id);
        if owned {
            drop(s.objects.remove(&id));
            let lost: Vec<u32> = s
                .subscriptions
                .iter()
                .filter(|(_, t)| *t == id)
                .map(|(sub, _)| *sub)
                .collect();
            for sub in lost {
                if let Some(owner) = s.owner_of(sub) {
                    let mut body = BlobBuf::new();
                    body.put_u32(attr::OBJID, sub).unwrap_or(());
                    body.put_u32(attr::TARGET, id).unwrap_or(());
                    owner
                        .send(frame(msg::UNSUBSCRIBE, 0, 0, &body))
                        .unwrap_or(());
                }
            }
            s.subscriptions.retain(|(sub, t)| *sub != id && *t != id);
            s.listeners.retain(|(obj, _)| *obj != id);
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
        let (Some(objid), Some(method)) = (f.objid, f.method) else {
            return self.status(Status::InvalidArgument);
        };
        if objid == EVENT_OBJECT {
            return self.event_object(&String::from_utf8_lossy(method), f.data.unwrap_or_default());
        }
        let owner = lock(self.state).owner_of(objid);
        let Some(owner) = owner else {
            return self.status(Status::NotFound);
        };
        let mut fwd = BlobBuf::new();
        fwd.put_u32(attr::OBJID, objid).unwrap_or(());
        fwd.put_string(attr::METHOD, &String::from_utf8_lossy(method))
            .unwrap_or(());
        if let Some(data) = f.data {
            fwd.put_attr(attr::DATA, data).unwrap_or(());
        }
        if f.no_reply == Some(true) {
            fwd.put_u8(attr::NO_REPLY, 1).unwrap_or(());
        }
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
        let (Some(sub), Some(target)) = (f.objid, f.target) else {
            return self.status(Status::InvalidArgument);
        };
        let mut s = lock(self.state);
        let ok = s.objects.get(&sub).is_some_and(|o| o.owner == self.id)
            && s.objects.contains_key(&target);
        if ok {
            s.subscriptions.push((sub, target));
        }
        drop(s);
        self.status(if ok { Status::Ok } else { Status::NotFound });
    }

    /// A notification from an object's owner, to its subscribers.
    fn notify(&self, f: &Fields<'_>) {
        let (Some(objid), Some(method)) = (f.objid, f.method) else {
            return self.status(Status::InvalidArgument);
        };
        let no_reply = f.no_reply.unwrap_or(false);
        let s = lock(self.state);
        let subs: Vec<(u32, Option<Outbox>)> = s
            .subscriptions
            .iter()
            .filter(|(_, t)| *t == objid)
            .map(|(sub, _)| (*sub, s.owner_of(*sub)))
            .collect();
        drop(s);
        for (sub, owner) in subs {
            let Some(owner) = owner else { continue };
            let mut fwd = BlobBuf::new();
            fwd.put_u32(attr::OBJID, sub).unwrap_or(());
            fwd.put_string(attr::METHOD, &String::from_utf8_lossy(method))
                .unwrap_or(());
            if let Some(data) = f.data {
                fwd.put_attr(attr::DATA, data).unwrap_or(());
            }
            if no_reply {
                fwd.put_u8(attr::NO_REPLY, 1).unwrap_or(());
            }
            owner
                .send(frame(msg::INVOKE, self.header.seq, self.id, &fwd))
                .unwrap_or(());
        }
        if !no_reply {
            self.status(Status::Ok);
        }
    }

    /// A reply from an object's owner, passed on to its caller with the
    /// object as the peer.
    fn respond(&self, f: &Fields<'_>, body: &[u8]) {
        let Some(objid) = f.objid else { return };
        let caller = lock(self.state).clients.get(&self.header.peer).cloned();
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
