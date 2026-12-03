//! The MCP replica: a client of the workspace actor, like the vault bridge
//! and the upstream link, with its own copy of every doc and the manifest
//! and an in-memory index over them.
//!
//! The actor keeps only recently used docs in memory and has no index, so
//! reads come from here. Writes edit the replica's docs and go to the actor
//! as `Cmd::Update`, the same path as any client's edit, so the actor's
//! rules (edits beat deletes, path collisions) apply to them. A tool call
//! that writes is answered once the actor has acked every update it sent:
//! an agent that reads right after its write sees it.
//!
//! One thread owns all of it and handles one tool call at a time. It starts
//! on the first `/mcp` request and syncs the whole workspace first, as the
//! bridge does; calls that arrive meanwhile wait for that.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use axum::body::Bytes;
use loro::{CommitOptions, ExportMode, LoroDoc, LoroValue, VersionVector};
use serde_json::Value;
use tokio::sync::oneshot;

use super::access::Access;
use super::index::Index;
use crate::docmodel;
use crate::manifest::{self, Entries};
use crate::protocol::{self, ServerMsg, MANIFEST_ID};
use crate::workspace::{self, Cmd, Out, Outbox};

/// Connection id of the replica inside the actor. HTTP connections count up
/// from 1; the vault bridge is `u64::MAX - 1`, the upstream link `u64::MAX - 2`.
pub const CONN: u64 = u64::MAX - 3;
/// Author of the replica's updates in the update log. The manifest's
/// `peers` map says which token made each change.
pub const AUTHOR: &str = "mcp";
/// Root map of the manifest that names the people and programs behind peer ids.
pub const PEERS: &str = "peers";

/// How long a tool call may take, the first sync of a large vault included.
const CALL_TIMEOUT: Duration = Duration::from_secs(120);

pub type ToolResult = Result<Value, String>;

/// What a write tool hands back: the refs of the updates it sent, and how
/// to build its answer once they are all acked.
pub struct Done {
    pub refs: Vec<u64>,
    pub finish: Finish,
}

pub type Finish = Box<dyn FnOnce(&mut Replica) -> ToolResult + Send>;

pub enum Outcome {
    Now(ToolResult),
    Later(Done),
}

enum Ev {
    Frame(Bytes),
    Closed,
    Call {
        who: Access,
        tool: String,
        args: Value,
        reply: oneshot::Sender<ToolResult>,
    },
    Stop,
}

struct Pending {
    left: usize,
    errors: Vec<String>,
    reply: oneshot::Sender<ToolResult>,
    finish: Finish,
}

pub struct Handle {
    tx: mpsc::Sender<Ev>,
    alive: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Handle {
    /// False once the workspace closed the replica's connection.
    pub fn alive(&self) -> bool {
        self.alive.load(Ordering::Relaxed)
    }

    pub async fn call(&self, who: Access, tool: &str, args: Value) -> ToolResult {
        let (reply, rx) = oneshot::channel();
        let ev = Ev::Call {
            who,
            tool: tool.to_string(),
            args,
            reply,
        };
        if self.tx.send(ev).is_err() {
            return Err("The server is stopping.".into());
        }
        match tokio::time::timeout(CALL_TIMEOUT, rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err("The server stopped before answering.".into()),
            Err(_) => Err(
                "The server did not answer in time. A change may still be applied; read the note to check."
                    .into(),
            ),
        }
    }

    /// Leave the workspace and end the thread. Blocks.
    pub fn stop(&self) {
        let _ = self.tx.send(Ev::Stop);
        if let Some(t) = self.thread.lock().unwrap().take() {
            let _ = t.join();
        }
    }
}

/// Join the workspace and start the replica's thread.
pub fn start(ws: Arc<workspace::Handle>) -> Result<Handle, String> {
    let (tx, rx) = mpsc::channel();
    let (out, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<Out>();
    let fwd = tx.clone();
    std::thread::Builder::new()
        .name("mcp-frames".into())
        .spawn(move || {
            while let Some(o) = out_rx.blocking_recv() {
                match o {
                    Out::Frame(b) => {
                        if fwd.send(Ev::Frame(b)).is_err() {
                            return;
                        }
                    }
                    Out::Close(..) => break,
                }
            }
            let _ = fwd.send(Ev::Closed);
        })
        .map_err(|e| e.to_string())?;
    let index = Index::new().map_err(|e| format!("index: {e}"))?;
    let mut r = Replica {
        ws,
        out,
        synced: false,
        last_seq: 0,
        next_ref: 1,
        docs: HashMap::new(),
        manifest: LoroDoc::new(),
        entries: Entries::new(),
        index,
        stale: BTreeSet::new(),
        peers: HashMap::new(),
        registered: HashSet::new(),
        writes: HashMap::new(),
        refs: HashMap::new(),
    };
    if !r.hello(Vec::new()) {
        return Err("the workspace is not running".into());
    }
    let alive = Arc::new(AtomicBool::new(true));
    let flag = alive.clone();
    let thread = std::thread::Builder::new()
        .name("mcp-replica".into())
        .spawn(move || {
            run(&mut r, rx);
            flag.store(false, Ordering::Relaxed);
            r.fail_pending("The workspace closed the connection.");
            r.ws.send(Cmd::Leave { conn: CONN });
        })
        .map_err(|e| e.to_string())?;
    tracing::info!("mcp: replica started");
    Ok(Handle {
        tx,
        alive,
        thread: Mutex::new(Some(thread)),
    })
}

fn run(r: &mut Replica, rx: mpsc::Receiver<Ev>) {
    let mut waiting: Vec<(Access, String, Value, oneshot::Sender<ToolResult>)> = Vec::new();
    while let Ok(ev) = rx.recv() {
        match ev {
            Ev::Frame(f) => {
                if r.on_frame(&f) && !waiting.is_empty() {
                    for (who, tool, args, reply) in std::mem::take(&mut waiting) {
                        r.dispatch(&who, &tool, &args, reply);
                    }
                }
            }
            Ev::Call {
                who,
                tool,
                args,
                reply,
            } => {
                if r.synced {
                    r.dispatch(&who, &tool, &args, reply);
                } else {
                    waiting.push((who, tool, args, reply));
                }
            }
            Ev::Closed | Ev::Stop => return,
        }
    }
}

pub struct Replica {
    ws: Arc<workspace::Handle>,
    out: Outbox,
    synced: bool,
    last_seq: i64,
    next_ref: u64,
    pub(super) docs: HashMap<String, LoroDoc>,
    pub(super) manifest: LoroDoc,
    pub(super) entries: Entries,
    index: Index,
    /// Docs whose index rows are out of date.
    stale: BTreeSet<String>,
    /// Access key -> the peer id that caller edits with in this run.
    peers: HashMap<String, u64>,
    /// Peers already in the manifest's `peers` map.
    registered: HashSet<u64>,
    /// Write tool calls waiting for acks, by the ref of their first update.
    writes: HashMap<u64, Pending>,
    /// ref of an update -> the write it belongs to.
    refs: HashMap<u64, u64>,
}

impl Replica {
    fn hello(&self, dirty: Vec<(String, Vec<u8>)>) -> bool {
        self.ws.send(Cmd::Hello {
            conn: CONN,
            out: self.out.clone(),
            author: AUTHOR.into(),
            last_seq: self.last_seq,
            dirty,
        })
    }

    fn dispatch(
        &mut self,
        who: &Access,
        tool: &str,
        args: &Value,
        reply: oneshot::Sender<ToolResult>,
    ) {
        match self.call(who, tool, args) {
            Outcome::Now(result) => {
                let _ = reply.send(result);
            }
            Outcome::Later(done) if done.refs.is_empty() => {
                let _ = reply.send((done.finish)(self));
            }
            Outcome::Later(done) => {
                let key = done.refs[0];
                for r in &done.refs {
                    self.refs.insert(*r, key);
                }
                self.writes.insert(
                    key,
                    Pending {
                        left: done.refs.len(),
                        errors: Vec::new(),
                        reply,
                        finish: done.finish,
                    },
                );
            }
        }
    }

    /// One ack or refusal for `reference`. Answers the call once every
    /// update it sent is settled.
    fn settle(&mut self, reference: u64, error: Option<String>) {
        let Some(key) = self.refs.remove(&reference) else {
            return;
        };
        let Some(w) = self.writes.get_mut(&key) else {
            return;
        };
        if let Some(e) = error {
            w.errors.push(e);
        }
        w.left -= 1;
        if w.left > 0 {
            return;
        }
        let w = self.writes.remove(&key).expect("checked above");
        let result = if w.errors.is_empty() {
            (w.finish)(self)
        } else {
            Err(format!(
                "The server refused the change: {}",
                w.errors.join("; ")
            ))
        };
        let _ = w.reply.send(result);
    }

    fn fail_pending(&mut self, why: &str) {
        self.refs.clear();
        for (_, w) in self.writes.drain() {
            let _ = w.reply.send(Err(why.to_string()));
        }
    }

    // ---- frames from the workspace ---------------------------------------

    /// Handle one frame. Returns true for a `sync` reply.
    fn on_frame(&mut self, frame: &[u8]) -> bool {
        let Ok((msg, blobs)) = protocol::decode::<ServerMsg>(frame) else {
            tracing::warn!("mcp: undecodable frame from the workspace");
            return false;
        };
        match msg {
            ServerMsg::Sync { seq, docs, .. } => {
                for (id, blob) in docs.iter().zip(&blobs) {
                    self.import(id, blob);
                }
                self.last_seq = self.last_seq.max(seq);
                if !self.synced {
                    tracing::info!(docs = self.docs.len(), "mcp: replica synced");
                }
                self.synced = true;
                return true;
            }
            ServerMsg::Update { id, seq } => {
                self.last_seq = self.last_seq.max(seq);
                if let Some(blob) = blobs.first() {
                    self.import(&id, blob);
                }
            }
            ServerMsg::Ack {
                id,
                reference,
                seq,
                copy,
            } => {
                if let Some(s) = seq {
                    self.last_seq = self.last_seq.max(s);
                }
                let error = copy.map(|c| {
                    // Not expected: the replica only creates docs with new ids.
                    self.refetch(&id);
                    format!("{id} was stored as the conflict copy {c}")
                });
                if let Some(r) = reference {
                    self.settle(r, error);
                }
            }
            ServerMsg::Error {
                code,
                msg,
                id,
                reference,
            } => {
                tracing::warn!(code, msg, ?id, "mcp: update refused");
                // The replica's doc now has changes the server does not:
                // fetch it again so later edits build on the server's copy.
                if let Some(id) = &id {
                    if reference.is_some() || code == protocol::code::CONFLICT_COPY {
                        self.refetch(id);
                    }
                }
                if let Some(r) = reference {
                    self.settle(r, Some(msg));
                }
            }
            _ => {}
        }
        false
    }

    fn import(&mut self, id: &str, blob: &[u8]) {
        if id == MANIFEST_ID {
            if let Err(e) = self.manifest.import(blob) {
                tracing::warn!(error = %e, "mcp: manifest update did not import");
            }
            self.reread_manifest();
            return;
        }
        let doc = self.docs.entry(id.to_string()).or_default();
        if let Err(e) = doc.import(blob) {
            tracing::warn!(id, error = %e, "mcp: update did not import");
        }
        self.stale.insert(id.to_string());
    }

    fn reread_manifest(&mut self) {
        let now = manifest::entries(&self.manifest);
        self.stale
            .extend(manifest::changed_ids(&self.entries, &now));
        self.entries = now;
    }

    fn refetch(&mut self, id: &str) {
        if id == MANIFEST_ID {
            self.manifest = LoroDoc::new();
        } else {
            self.docs.remove(id);
        }
        self.stale.insert(id.to_string());
        self.hello(vec![(id.to_string(), VersionVector::new().encode())]);
    }

    // ---- reads -------------------------------------------------------------

    /// Bring the index up to date with the docs. Called before each query.
    pub(super) fn index(&mut self) -> &Index {
        if !self.stale.is_empty() {
            let stale = std::mem::take(&mut self.stale);
            let r = (|| {
                self.index.begin()?;
                for id in &stale {
                    let path = self.entries.get(id).and_then(|e| e.live_path());
                    match (path, self.doc(id)) {
                        (Some(path), Some(doc)) => {
                            self.index.put(id, path, &docmodel::project(doc))?
                        }
                        _ => self.index.remove(id)?,
                    }
                }
                self.index.commit()
            })();
            if let Err(e) = r {
                tracing::error!(error = %e, "mcp: could not update the index");
                let _ = self.index.commit();
                self.stale = stale;
            }
        }
        &self.index
    }

    /// The doc for `id`, if the replica has any of it.
    pub(super) fn doc(&self, id: &str) -> Option<&LoroDoc> {
        self.docs.get(id).filter(|d| !d.oplog_vv().is_empty())
    }

    // ---- writes ------------------------------------------------------------

    /// The peer id `who` edits with in this run. Each token gets its own, so
    /// history can name it.
    pub(super) fn peer_for(&mut self, who: &Access) -> u64 {
        *self
            .peers
            .entry(who.key())
            .or_insert_with(super::access::new_peer)
    }

    /// Record `who`'s peer in the manifest's `peers` map, if this run has not
    /// yet, and send that. Returns the update's ref.
    pub(super) fn register(&mut self, who: &Access, peer: u64) -> Option<u64> {
        if self.registered.contains(&peer) {
            return None;
        }
        let m = self.manifest.clone();
        let vv0 = m.oplog_vv();
        let _ = m.set_peer_id(peer);
        let mut info = HashMap::new();
        info.insert("name".to_string(), LoroValue::from(who.name.as_str()));
        info.insert("client".to_string(), LoroValue::from("agent"));
        info.insert("device".to_string(), LoroValue::from("MCP"));
        info.insert(
            "since".to_string(),
            LoroValue::I64(crate::storage::now_ms()),
        );
        let _ = m
            .get_map(PEERS)
            .insert(&peer.to_string(), LoroValue::from(info));
        commit(&m, "mcp: register peer");
        self.registered.insert(peer);
        self.send_since(MANIFEST_ID, &m, &vv0)
    }

    /// Send what changed in `doc` since `vv0`. Returns the update's ref.
    pub(super) fn send_since(
        &mut self,
        id: &str,
        doc: &LoroDoc,
        vv0: &VersionVector,
    ) -> Option<u64> {
        if doc.oplog_vv() == *vv0 {
            return None;
        }
        if id == MANIFEST_ID {
            self.reread_manifest();
        } else {
            self.stale.insert(id.to_string());
        }
        let bytes = doc.export(ExportMode::updates(vv0)).ok()?;
        let reference = self.next_ref;
        self.next_ref += 1;
        self.ws
            .send(Cmd::Update {
                conn: CONN,
                id: id.to_string(),
                reference: Some(reference),
                bytes,
            })
            .then_some(reference)
    }
}

/// Commit with a message for the history and the time, as the workspace does.
pub(super) fn commit(doc: &LoroDoc, msg: &str) {
    doc.commit_with(
        CommitOptions::new()
            .commit_msg(msg)
            .timestamp(crate::storage::now_ms() / 1000),
    );
}
