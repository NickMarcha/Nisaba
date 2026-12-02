//! Upstream sync: a local server (the desktop's) replicates its workspace to
//! a remote server, as a client of it, over the same protocol as any client.
//!
//! The link has two sides:
//!
//! - Toward the local workspace actor it is one more connection (author
//!   `upstream`). It receives every update stored locally, and what it gets
//!   from the remote goes through the actor's usual path (`UpCmd::Apply`),
//!   so manifest rules, the vault bridge and the Markdown writer see it like
//!   any client's update. The actor never sends a connection its own updates
//!   back, so nothing the remote sent is echoed to it.
//! - Toward the remote it is a WebSocket client: `hello` with the last
//!   remote seq it stored and the docs changed locally since the remote last
//!   acked them, then `push`, then live updates both ways.
//!
//! Which docs changed is recorded by the actor, in the same transaction that
//! stores each local update (`upstream_dirty`), and the remote seq is stored
//! with the remote's updates. A restart, a crash or a lost connection resumes
//! from there. When the remote cannot be reached, local clients and the vault
//! keep working; the link retries with capped, jittered backoff.
//!
//! The remote is the authority for the shared workspace: its decisions on
//! path collisions and duplicate creations are taken over here (see
//! `Actor::apply_manifest` and [`workspace::UpCmd::Reset`]).

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{FutureExt, SinkExt, StreamExt};
use loro::VersionVector;
use tokio::net::TcpStream;
use tokio::sync::mpsc::{self, UnboundedReceiver};
use tokio::sync::oneshot;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{header, HeaderValue};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::protocol::{self, code, ClientMsg, ServerMsg};
use crate::workspace::{self, Cmd, Out, UpCmd};

/// Connection id of the link inside the local actor. HTTP connections count
/// up from 1 and the vault bridge is `u64::MAX - 1`.
pub const CONN: u64 = u64::MAX - 2;

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

#[derive(Clone, Debug)]
pub struct Options {
    /// `ws://` or `wss://` URL of the remote's `/sync`. A `workspace` query
    /// parameter names the remote workspace.
    pub url: String,
    pub token: Option<String>,
    /// The remote workspace to sync with.
    pub workspace: String,
    pub backoff_min: Duration,
    pub backoff_max: Duration,
    /// Send a ping this often; a link that hears nothing for three times as
    /// long is taken as lost.
    pub ping_every: Duration,
    /// Give up on a connection attempt or a `sync` reply after this long.
    pub timeout: Duration,
    pub max_message_bytes: usize,
}

impl Options {
    /// `workspace` defaults to the local workspace's name when the URL has
    /// no `workspace` query parameter.
    pub fn new(url: &str, token: Option<String>, local_workspace: &str) -> Options {
        let workspace = url
            .split_once('?')
            .and_then(|(_, q)| {
                q.split('&')
                    .find_map(|kv| kv.strip_prefix("workspace="))
                    .map(str::to_string)
            })
            .filter(|w| !w.is_empty())
            .unwrap_or_else(|| local_workspace.to_string());
        Options {
            url: url.to_string(),
            token,
            workspace,
            backoff_min: Duration::from_millis(500),
            backoff_max: Duration::from_secs(60),
            ping_every: Duration::from_secs(20),
            timeout: Duration::from_secs(30),
            max_message_bytes: 256 << 20,
        }
    }

    /// The URL without its query, for logs and the status route.
    pub fn display_url(&self) -> &str {
        self.url.split('?').next().unwrap_or(&self.url)
    }
}

/// Traffic over the link, counted at the WebSocket message level.
#[derive(Default, Debug)]
pub struct Stats {
    pub messages_in: AtomicU64,
    pub messages_out: AtomicU64,
    pub bytes_in: AtomicU64,
    pub bytes_out: AtomicU64,
    /// Connections that reached `sync`.
    pub connects: AtomicU64,
}

#[derive(Default, Debug, Clone, Copy, PartialEq)]
pub struct Traffic {
    pub messages_in: u64,
    pub messages_out: u64,
    pub bytes_in: u64,
    pub bytes_out: u64,
}

impl Stats {
    pub fn traffic(&self) -> Traffic {
        Traffic {
            messages_in: self.messages_in.load(Ordering::Relaxed),
            messages_out: self.messages_out.load(Ordering::Relaxed),
            bytes_in: self.bytes_in.load(Ordering::Relaxed),
            bytes_out: self.bytes_out.load(Ordering::Relaxed),
        }
    }
}

impl std::ops::Sub for Traffic {
    type Output = Traffic;
    fn sub(self, o: Traffic) -> Traffic {
        Traffic {
            messages_in: self.messages_in - o.messages_in,
            messages_out: self.messages_out - o.messages_out,
            bytes_in: self.bytes_in - o.bytes_in,
            bytes_out: self.bytes_out - o.bytes_out,
        }
    }
}

/// What `GET /api/upstream/status` shows, besides the pending count.
#[derive(Default, Debug, Clone)]
pub struct State {
    pub connected: bool,
    pub connected_since: Option<String>,
    /// The highest remote seq seen in this or an earlier session.
    pub last_seq: i64,
    pub last_error: Option<(String, String)>,
}

pub struct Handle {
    pub opts: Options,
    pub stats: Arc<Stats>,
    pub state: Arc<Mutex<State>>,
    ws: Arc<workspace::Handle>,
    stop: Mutex<Option<oneshot::Sender<()>>>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl Handle {
    pub fn connected(&self) -> bool {
        self.state.lock().unwrap().connected
    }

    /// Docs changed locally that the remote has not acked.
    pub async fn pending(&self) -> usize {
        let (tx, rx) = oneshot::channel();
        if !self.ws.send(Cmd::Upstream(UpCmd::Pending(tx))) {
            return 0;
        }
        rx.await.unwrap_or(0)
    }

    pub async fn status_json(&self) -> serde_json::Value {
        let pending = self.pending().await;
        let st = self.state.lock().unwrap().clone();
        let t = self.stats.traffic();
        serde_json::json!({
            "url": self.opts.display_url(),
            "workspace": self.opts.workspace,
            "connected": st.connected,
            "connected_since": st.connected_since,
            "last_seq": st.last_seq,
            "pending": pending,
            "last_error": st.last_error.map(|(at, msg)| serde_json::json!({"at": at, "msg": msg})),
            "traffic": {
                "messages_in": t.messages_in,
                "messages_out": t.messages_out,
                "bytes_in": t.bytes_in,
                "bytes_out": t.bytes_out,
                "connects": self.stats.connects.load(Ordering::Relaxed),
            },
        })
    }

    /// Close the link and wait for its task to end.
    pub async fn stop(&self) {
        if let Some(s) = self.stop.lock().unwrap().take() {
            let _ = s.send(());
        }
        let task = self.task.lock().unwrap().take();
        if let Some(t) = task {
            let _ = t.await;
        }
    }
}

/// Register with the local workspace and start the link. Returns at once;
/// the link connects in the background.
pub fn start(opts: Options, ws: Arc<workspace::Handle>) -> Result<Handle, String> {
    let (out, local) = mpsc::unbounded_channel::<Out>();
    if !ws.send(Cmd::Upstream(UpCmd::Attach {
        conn: CONN,
        out,
        url: opts.url.clone(),
    })) {
        return Err("the workspace is not running".into());
    }
    let stats = Arc::new(Stats::default());
    let state = Arc::new(Mutex::new(State::default()));
    let (stop_tx, stop_rx) = oneshot::channel();
    let link = Link {
        opts: opts.clone(),
        ws: ws.clone(),
        local,
        stats: stats.clone(),
        state: state.clone(),
        last_seq: 0,
        push_head: None,
        copies: BTreeMap::new(),
        refetch: BTreeSet::new(),
    };
    let task = tokio::spawn(link.run(stop_rx));
    tracing::info!(
        url = opts.display_url(),
        workspace = opts.workspace,
        "upstream: link started"
    );
    Ok(Handle {
        opts,
        stats,
        state,
        ws,
        stop: Mutex::new(Some(stop_tx)),
        task: Mutex::new(Some(task)),
    })
}

/// Why a session ended.
enum End {
    /// Shutting down.
    Stop,
    /// The connection failed or must be redone; reconnect after a wait.
    Lost(String),
    /// Reconnect at once, to fetch docs listed in `refetch`.
    Again,
}

struct Link {
    opts: Options,
    ws: Arc<workspace::Handle>,
    local: UnboundedReceiver<Out>,
    stats: Arc<Stats>,
    state: Arc<Mutex<State>>,
    /// The remote's seq as far as it is stored locally (or about to be:
    /// commands to the actor run in order).
    last_seq: i64,
    /// Local head seq of the `push` waiting for its `pushed`.
    push_head: Option<i64>,
    /// Doc id -> the conflict copy the remote made of our version of it.
    copies: BTreeMap<String, String>,
    /// Docs to fetch in full from the remote on the next connection and
    /// store in place of ours.
    refetch: BTreeSet<String>,
}

/// A random number, for jitter. `RandomState` is seeded randomly.
fn random() -> u64 {
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
    );
    h.finish()
}

/// Between half and all of `d`, so devices that lost the same server do not
/// all come back at the same moment.
fn jitter(d: Duration) -> Duration {
    let ms = d.as_millis() as u64;
    Duration::from_millis(ms / 2 + random() % (ms / 2 + 1))
}

impl Link {
    async fn run(mut self, mut stop: oneshot::Receiver<()>) {
        let mut backoff = self.opts.backoff_min;
        loop {
            let attempt = tokio::select! {
                _ = &mut stop => return,
                r = self.connect() => r,
            };
            let end = match attempt {
                Ok(sock) => self.session(sock, &mut stop, &mut backoff).await,
                Err(e) => End::Lost(e),
            };
            self.disconnected();
            let wait = match end {
                End::Stop => return,
                End::Again => Duration::ZERO,
                End::Lost(e) => {
                    tracing::info!(error = e, "upstream: not connected; retrying");
                    self.error(format!("connection: {e}"));
                    let w = jitter(backoff);
                    backoff = (backoff * 2).min(self.opts.backoff_max);
                    w
                }
            };
            // Local changes made meanwhile are in `upstream_dirty`; the next
            // hello offers them.
            let deadline = Instant::now() + wait;
            loop {
                tokio::select! {
                    _ = &mut stop => return,
                    _ = tokio::time::sleep_until(deadline) => break,
                    o = self.local.recv() => match o {
                        Some(Out::Frame(f)) => {
                            if let Err(End::Stop) = self.on_local_offline(&f) {
                                return;
                            }
                        }
                        Some(Out::Close(..)) | None => return,
                    },
                }
            }
        }
    }

    fn error(&self, msg: String) {
        let mut st = self.state.lock().unwrap();
        st.last_error = Some((crate::manifest::iso_now(), msg));
    }

    fn disconnected(&self) {
        let mut st = self.state.lock().unwrap();
        st.connected = false;
        st.connected_since = None;
    }

    async fn connect(&self) -> Result<Ws, String> {
        let mut req = self
            .opts
            .url
            .as_str()
            .into_client_request()
            .map_err(|e| e.to_string())?;
        if let Some(t) = &self.opts.token {
            let v = HeaderValue::from_str(&format!("Bearer {t}")).map_err(|e| e.to_string())?;
            req.headers_mut().insert(header::AUTHORIZATION, v);
        }
        let config = WebSocketConfig::default()
            .max_message_size(Some(self.opts.max_message_bytes))
            .max_frame_size(Some(self.opts.max_message_bytes));
        let fut = tokio_tungstenite::connect_async_with_config(req, Some(config), false);
        match tokio::time::timeout(self.opts.timeout, fut).await {
            Ok(Ok((ws, _))) => Ok(ws),
            Ok(Err(e)) => Err(e.to_string()),
            Err(_) => Err("timed out".into()),
        }
    }

    async fn ask<T>(&self, make: impl FnOnce(oneshot::Sender<T>) -> UpCmd) -> Result<T, End> {
        let (tx, rx) = oneshot::channel();
        if !self.ws.send(Cmd::Upstream(make(tx))) {
            return Err(End::Stop);
        }
        rx.await
            .map_err(|_| End::Lost("the local workspace did not answer".into()))
    }

    fn tell(&self, cmd: UpCmd) -> Result<(), End> {
        if self.ws.send(Cmd::Upstream(cmd)) {
            Ok(())
        } else {
            Err(End::Stop)
        }
    }

    async fn send(
        &self,
        sink: &mut futures_util::stream::SplitSink<Ws, Message>,
        msg: &ClientMsg,
        blobs: &[&[u8]],
    ) -> Result<(), End> {
        let frame = protocol::encode(msg, blobs);
        self.stats.messages_out.fetch_add(1, Ordering::Relaxed);
        self.stats
            .bytes_out
            .fetch_add(frame.len() as u64, Ordering::Relaxed);
        sink.send(Message::Binary(frame.into()))
            .await
            .map_err(|e| End::Lost(e.to_string()))
    }

    fn count_in(&self, n: usize) {
        self.stats.messages_in.fetch_add(1, Ordering::Relaxed);
        self.stats.bytes_in.fetch_add(n as u64, Ordering::Relaxed);
    }

    /// A frame from the local actor while the remote is unreachable.
    fn on_local_offline(&mut self, frame: &[u8]) -> Result<(), End> {
        match protocol::decode::<ServerMsg>(frame) {
            // Updates are in `upstream_dirty`; presence is dropped.
            Ok((ServerMsg::Update { .. } | ServerMsg::Eph { .. }, _)) => Ok(()),
            Ok((msg, _)) => self.on_local_reply(msg),
            Err(_) => Ok(()),
        }
    }

    /// Replies from the local actor to `UpCmd::Apply`.
    fn on_local_reply(&mut self, msg: ServerMsg) -> Result<(), End> {
        match msg {
            ServerMsg::Pushed { acks, .. } => {
                for a in acks {
                    if let Some(e) = a.error {
                        tracing::warn!(
                            id = a.id,
                            error = e,
                            "upstream: update not applied locally"
                        );
                        self.error(format!("local: {}: {e}", a.id));
                    }
                }
                Ok(())
            }
            ServerMsg::Error { code, msg, .. } => {
                tracing::warn!(code, msg, "upstream: could not store updates locally");
                self.error(format!("local: {code}: {msg}"));
                // Nothing of that batch was stored, and the seq did not move:
                // fetch it again.
                Err(End::Lost(format!("local {code}")))
            }
            _ => Ok(()),
        }
    }

    async fn session(
        &mut self,
        sock: Ws,
        stop: &mut oneshot::Receiver<()>,
        backoff: &mut Duration,
    ) -> End {
        let (mut sink, mut stream) = sock.split();
        match self.handshake(&mut sink, &mut stream).await {
            Ok(()) => {}
            Err(e) => return e,
        }
        *backoff = self.opts.backoff_min;
        self.stats.connects.fetch_add(1, Ordering::Relaxed);
        {
            let mut st = self.state.lock().unwrap();
            st.connected = true;
            st.connected_since = Some(crate::manifest::iso_now());
            st.last_seq = self.last_seq;
        }
        tracing::info!(
            url = self.opts.display_url(),
            seq = self.last_seq,
            "upstream: connected"
        );
        let mut ping = tokio::time::interval(self.opts.ping_every);
        ping.tick().await;
        let mut heard = Instant::now();
        let result: Result<(), End> = async {
            loop {
                tokio::select! {
                    _ = &mut *stop => {
                        let _ = sink.send(Message::Close(None)).await;
                        return Err(End::Stop);
                    }
                    m = stream.next() => {
                        heard = Instant::now();
                        let mut batch = vec![m];
                        // Take whatever else has arrived, so a burst of
                        // updates is stored in one transaction.
                        while batch.len() < 512 {
                            match stream.next().now_or_never() {
                                Some(m) => batch.push(m),
                                None => break,
                            }
                        }
                        self.on_remote(batch, &mut sink).await?;
                    }
                    o = self.local.recv() => match o {
                        Some(Out::Frame(f)) => self.on_local(&f, &mut sink).await?,
                        Some(Out::Close(..)) | None => return Err(End::Stop),
                    },
                    _ = ping.tick() => {
                        if heard.elapsed() > self.opts.ping_every * 3 {
                            return Err(End::Lost("no reply from the upstream".into()));
                        }
                        sink.send(Message::Ping(Vec::new().into()))
                            .await
                            .map_err(|e| End::Lost(e.to_string()))?;
                    }
                }
            }
        }
        .await;
        match result {
            Ok(()) => End::Lost("closed".into()),
            Err(e) => e,
        }
    }

    async fn handshake(
        &mut self,
        sink: &mut futures_util::stream::SplitSink<Ws, Message>,
        stream: &mut futures_util::stream::SplitStream<Ws>,
    ) -> Result<(), End> {
        // Local updates queued before this point are covered by the
        // snapshot; drop them. Anything after it is sent live.
        while let Ok(o) = self.local.try_recv() {
            match o {
                Out::Frame(f) => self.on_local_offline(&f)?,
                Out::Close(..) => return Err(End::Stop),
            }
        }
        let snap = self.ask(UpCmd::Snapshot).await?;
        self.last_seq = snap.last_seq;
        let mut dirty: BTreeMap<String, VersionVector> = snap.dirty.into_iter().collect();
        for id in &self.refetch {
            // An empty version vector asks for the whole doc.
            dirty.insert(id.clone(), VersionVector::new());
        }
        let ids: Vec<String> = dirty.keys().cloned().collect();
        let vvs: Vec<Vec<u8>> = dirty.values().map(VersionVector::encode).collect();
        let refs: Vec<&[u8]> = vvs.iter().map(Vec::as_slice).collect();
        let hello = ClientMsg::Hello {
            workspace: self.opts.workspace.clone(),
            last_seq: self.last_seq,
            dirty: ids,
        };
        self.send(sink, &hello, &refs).await?;

        let deadline = Instant::now() + self.opts.timeout;
        let (seq, docs, need, blobs) = loop {
            let next = tokio::time::timeout_at(deadline, stream.next())
                .await
                .map_err(|_| End::Lost("no sync reply".into()))?;
            let data = match next {
                Some(Ok(Message::Binary(b))) => b,
                Some(Ok(Message::Close(f))) => {
                    return Err(End::Lost(format!(
                        "closed by the upstream: {}",
                        f.map(|f| f.reason.to_string()).unwrap_or_default()
                    )))
                }
                Some(Ok(_)) => continue,
                Some(Err(e)) => return Err(End::Lost(e.to_string())),
                None => return Err(End::Lost("closed".into())),
            };
            self.count_in(data.len());
            match protocol::decode::<ServerMsg>(&data) {
                Ok((ServerMsg::Sync { seq, docs, need }, blobs)) => break (seq, docs, need, blobs),
                Ok((ServerMsg::Error { code, msg, .. }, _)) => {
                    return Err(End::Lost(format!("{code}: {msg}")))
                }
                Ok(_) => continue,
                Err(e) => return Err(End::Lost(e.to_string())),
            }
        };
        if blobs.len() != docs.len() + need.len() {
            return Err(End::Lost(
                "sync reply with the wrong number of blobs".into(),
            ));
        }

        // What the remote has that we lack. Refetched docs replace ours.
        let mut items = Vec::new();
        let mut fetched: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for (id, blob) in docs.iter().zip(&blobs) {
            if self.refetch.contains(id) {
                fetched.insert(id.clone(), blob.clone());
            } else {
                items.push((id.clone(), blob.clone()));
            }
        }
        self.last_seq = seq;
        self.tell(UpCmd::Apply {
            conn: CONN,
            items,
            seq,
        })?;
        for (id, bytes) in fetched {
            self.refetch.remove(&id);
            let copy = self.copies.remove(&id);
            self.tell(UpCmd::Reset {
                conn: CONN,
                id,
                bytes,
                copy,
            })?;
        }
        self.refetch.clear();

        // Dirty docs the remote already has in full: done.
        let needed: BTreeSet<&String> = need.iter().collect();
        let done: Vec<(String, i64)> = dirty
            .keys()
            .filter(|id| !needed.contains(id))
            .map(|id| (id.clone(), snap.head))
            .collect();
        if !done.is_empty() {
            self.tell(UpCmd::Acked {
                done,
                seq: self.last_seq,
            })?;
        }

        // What we have that the remote lacks.
        if !need.is_empty() {
            let mut want = Vec::with_capacity(need.len());
            for (id, vv) in need.iter().zip(&blobs[docs.len()..]) {
                let vv = VersionVector::decode(vv)
                    .map_err(|e| End::Lost(format!("bad version vector from the upstream: {e}")))?;
                want.push((id.clone(), vv));
            }
            let (head, out) = self
                .ask(|reply| UpCmd::Export { need: want, reply })
                .await?;
            let ids: Vec<String> = out.iter().map(|(id, _)| id.clone()).collect();
            let refs: Vec<&[u8]> = out.iter().map(|(_, b)| b.as_slice()).collect();
            self.push_head = Some(head);
            self.send(sink, &ClientMsg::Push { ids }, &refs).await?;
        }
        Ok(())
    }

    /// Frames from the remote, in order. Updates are collected and stored
    /// together; anything else is handled after the updates before it.
    async fn on_remote(
        &mut self,
        batch: Vec<Option<Result<Message, tokio_tungstenite::tungstenite::Error>>>,
        sink: &mut futures_util::stream::SplitSink<Ws, Message>,
    ) -> Result<(), End> {
        let mut items: Vec<(String, Vec<u8>)> = Vec::new();
        let mut result = Ok(());
        for m in batch {
            let data = match m {
                Some(Ok(Message::Binary(b))) => b,
                Some(Ok(Message::Close(_))) | None => {
                    result = Err(End::Lost("closed by the upstream".into()));
                    break;
                }
                Some(Ok(_)) => continue,
                Some(Err(e)) => {
                    result = Err(End::Lost(e.to_string()));
                    break;
                }
            };
            self.count_in(data.len());
            let Ok((msg, mut blobs)) = protocol::decode::<ServerMsg>(&data) else {
                tracing::warn!("upstream: undecodable frame");
                continue;
            };
            if let ServerMsg::Update { id, seq } = msg {
                if blobs.len() == 1 {
                    items.push((id, blobs.remove(0)));
                    self.last_seq = self.last_seq.max(seq);
                }
                continue;
            }
            self.flush_items(&mut items)?;
            if let Err(e) = self.on_remote_msg(msg, blobs, sink).await {
                result = Err(e);
                break;
            }
        }
        self.flush_items(&mut items)?;
        self.state.lock().unwrap().last_seq = self.last_seq;
        result
    }

    fn flush_items(&mut self, items: &mut Vec<(String, Vec<u8>)>) -> Result<(), End> {
        if items.is_empty() {
            return Ok(());
        }
        self.tell(UpCmd::Apply {
            conn: CONN,
            items: std::mem::take(items),
            seq: self.last_seq,
        })
    }

    async fn on_remote_msg(
        &mut self,
        msg: ServerMsg,
        mut blobs: Vec<Vec<u8>>,
        _sink: &mut futures_util::stream::SplitSink<Ws, Message>,
    ) -> Result<(), End> {
        match msg {
            ServerMsg::Ack {
                id,
                reference,
                seq,
                copy,
            } => {
                if let Some(s) = seq {
                    self.last_seq = self.last_seq.max(s);
                }
                let local_seq = reference.map(|r| r as i64).unwrap_or(0);
                self.tell(UpCmd::Acked {
                    done: vec![(id.clone(), local_seq)],
                    seq: self.last_seq,
                })?;
                if let Some(copy) = copy {
                    return self.became_copy(id, copy);
                }
            }
            ServerMsg::Pushed { seq, acks } => {
                self.last_seq = self.last_seq.max(seq);
                let head = self.push_head.take().unwrap_or(0);
                let mut done = Vec::new();
                let mut copied = Vec::new();
                for a in acks {
                    if let Some(e) = a.error {
                        tracing::warn!(id = a.id, error = e, "upstream: push refused");
                        self.error(format!("push {}: {e}", a.id));
                        continue;
                    }
                    if let Some(copy) = a.copy {
                        copied.push((a.id.clone(), copy));
                    }
                    done.push((a.id, head));
                }
                self.tell(UpCmd::Acked {
                    done,
                    seq: self.last_seq,
                })?;
                for (id, copy) in copied {
                    self.became_copy(id, copy)?;
                }
            }
            ServerMsg::Error {
                code: c,
                msg,
                id,
                reference,
            } => {
                tracing::warn!(code = c, msg, ?id, ?reference, "upstream: update refused");
                self.error(format!("{c}: {msg}"));
                match c.as_str() {
                    // Resend through a new handshake, which offers every
                    // doc still marked as changed.
                    code::MISSING_DEPS | code::STORAGE => {
                        return Err(End::Lost(format!("upstream {c}")))
                    }
                    code::CONFLICT_COPY => {
                        if let Some(id) = id {
                            self.refetch.insert(id);
                            return Err(End::Again);
                        }
                    }
                    // bad_update: the doc stays marked as changed and is
                    // offered again on the next connection, exported anew.
                    _ => {}
                }
            }
            ServerMsg::Eph { id } if blobs.len() == 1 => {
                let _ = self.ws.send(Cmd::Eph {
                    conn: CONN,
                    id,
                    bytes: blobs.remove(0),
                });
            }
            _ => {}
        }
        Ok(())
    }

    /// The remote kept another device's creation of `id` and stored ours as
    /// `copy`. Fetch its version of `id` and store it in place of ours; the
    /// copy arrives as an ordinary new doc.
    fn became_copy(&mut self, id: String, copy: String) -> Result<(), End> {
        tracing::warn!(
            id,
            copy,
            "upstream: our version of a doc became a conflict copy"
        );
        self.error(format!(
            "{id} was created on another device too; ours is now the conflict copy {copy}"
        ));
        self.copies.insert(id.clone(), copy);
        self.refetch.insert(id);
        Err(End::Again)
    }

    /// A frame from the local actor while connected.
    async fn on_local(
        &mut self,
        frame: &[u8],
        sink: &mut futures_util::stream::SplitSink<Ws, Message>,
    ) -> Result<(), End> {
        let Ok((msg, blobs)) = protocol::decode::<ServerMsg>(frame) else {
            return Ok(());
        };
        match msg {
            ServerMsg::Update { id, seq } if blobs.len() == 1 => {
                // The local seq goes out as `ref`; the ack echoes it, which
                // says how far this doc is acked.
                let msg = ClientMsg::Update {
                    id,
                    reference: Some(seq as u64),
                };
                self.send(sink, &msg, &[&blobs[0]]).await
            }
            ServerMsg::Eph { id } if blobs.len() == 1 => {
                self.send(sink, &ClientMsg::Eph { id }, &[&blobs[0]]).await
            }
            other => self.on_local_reply(other),
        }
    }
}
