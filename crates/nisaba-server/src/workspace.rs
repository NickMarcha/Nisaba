//! The workspace actor: one thread per workspace that owns its SQLite
//! connection, its live Loro docs, the manifest and the list of connected
//! clients.
//!
//! One actor per workspace, not per doc, because the global `seq`, the
//! manifest rules (which read a file's doc and write the manifest) and the
//! `hello` batch all need one consistent view. Commands are handled one at a
//! time, so a client's `hello` reply and its registration for live updates
//! happen at the same seq and nothing slips between them.
//!
//! Each command runs in one SQLite transaction. Replies and broadcasts are
//! queued while it runs and sent only after the commit, so an update is on
//! disk before anyone hears of it. If the commit fails, the docs it touched
//! are dropped from memory and reloaded from disk on next use.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::{mpsc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use loro::{CommitOptions, EncodedBlobMode, ExportMode, LoroDoc, VersionVector, ID};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;

use crate::docmodel;
use crate::manifest::{self, Entries};
use crate::markdown::{self, Job};
use crate::protocol::{close, code, encode, PushAck, ServerMsg, MANIFEST_ID};
use crate::storage::Storage;

/// What the actor sends to one connection.
#[derive(Debug)]
pub enum Out {
    Frame(Bytes),
    Close(u16, String),
}

pub type Outbox = UnboundedSender<Out>;

/// Author of updates that came from the upstream server, in the update log.
pub const UPSTREAM_AUTHOR: &str = "upstream";
/// Meta keys for upstream sync.
const META_UPSTREAM_URL: &str = "upstream_url";
const META_UPSTREAM_SEQ: &str = "upstream_seq";

pub enum Cmd {
    Hello {
        conn: u64,
        out: Outbox,
        author: String,
        last_seq: i64,
        dirty: Vec<(String, Vec<u8>)>,
    },
    Update {
        conn: u64,
        id: String,
        reference: Option<u64>,
        bytes: Vec<u8>,
    },
    Push {
        conn: u64,
        items: Vec<(String, Vec<u8>)>,
    },
    Eph {
        conn: u64,
        id: String,
        bytes: Vec<u8>,
    },
    Leave {
        conn: u64,
    },
    /// Write every pending Markdown change now and reply when it is on disk.
    FlushMarkdown(mpsc::Sender<()>),
    /// From the upstream link (see `crate::upstream`).
    Upstream(UpCmd),
    Shutdown,
}

/// What the upstream link asks of the workspace. Its connection takes part
/// like any client's (author [`UPSTREAM_AUTHOR`]); these commands add what a
/// local server needs to act as a client of another one.
pub enum UpCmd {
    /// Register the link's connection. If the workspace was not synced with
    /// `url` before, every doc is marked as changed and the upstream's seq
    /// starts at 0.
    Attach { conn: u64, out: Outbox, url: String },
    /// For `hello`: the upstream seq last stored, and the docs changed since
    /// the upstream last acked them, with their version vectors.
    Snapshot(oneshot::Sender<UpSnapshot>),
    /// For `push`: each doc exported from the upstream's version vector.
    Export {
        need: Vec<(String, VersionVector)>,
        /// The local head seq at export time, and the updates.
        reply: oneshot::Sender<UpExport>,
    },
    /// Updates from the upstream, applied like a client's `push` in one
    /// transaction, which also stores `seq` as the upstream seq seen.
    /// Replies `pushed` (or `error`) on the link's connection.
    Apply {
        conn: u64,
        items: Vec<(String, Vec<u8>)>,
        seq: i64,
    },
    /// The upstream stored these docs as of these local seqs; `seq` is the
    /// upstream seq seen.
    Acked { done: Vec<(String, i64)>, seq: i64 },
    /// The upstream turned our version of `id` into a conflict copy and kept
    /// another one: replace the stored doc with `bytes` (the upstream's
    /// version), route later updates made on our version to `copy`, and tell
    /// local clients to fetch `id` again.
    Reset {
        conn: u64,
        id: String,
        bytes: Vec<u8>,
        copy: Option<String>,
    },
    /// How many docs wait to be sent upstream.
    Pending(oneshot::Sender<usize>),
}

/// The local head seq at export time, and one update per doc.
pub type UpExport = (i64, Vec<(String, Vec<u8>)>);

pub struct UpSnapshot {
    pub last_seq: i64,
    /// The local head seq: the version vectors are as of this seq.
    pub head: i64,
    pub dirty: Vec<(String, VersionVector)>,
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub name: String,
    pub dir: PathBuf,
    /// Compact a doc once it has more than this many update rows...
    pub compact_min_rows: usize,
    /// ...and none of them is newer than this.
    pub compact_idle: Duration,
    /// Drop a doc from memory when nobody used it for this long.
    pub doc_idle: Duration,
    pub markdown_debounce: Duration,
    /// Keep the write-only Markdown copy in `<dir>/markdown`. Off in vault
    /// mode, where the vault bridge writes the files instead.
    pub markdown_copy: bool,
    pub busy_timeout: Duration,
    /// How often eviction and compaction run.
    pub maintenance_every: Duration,
    /// Upstream sync is on: record which docs change locally, so they can
    /// be sent to the upstream server.
    pub upstream: bool,
}

pub struct Handle {
    pub name: String,
    tx: mpsc::Sender<Cmd>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Handle {
    /// False when the actor has stopped.
    pub fn send(&self, cmd: Cmd) -> bool {
        self.tx.send(cmd).is_ok()
    }

    /// Stop the actor: flush the Markdown copy, close every socket, close the database.
    pub fn stop(&self) {
        let _ = self.tx.send(Cmd::Shutdown);
        if let Some(t) = self.thread.lock().unwrap().take() {
            let _ = t.join();
        }
    }
}

pub fn db_path(dir: &std::path::Path) -> PathBuf {
    dir.join("workspace.db")
}

/// Open (or create) the workspace directory and start its actor.
pub fn start(settings: Settings) -> Result<Handle, String> {
    std::fs::create_dir_all(&settings.dir).map_err(|e| e.to_string())?;
    let db = db_path(&settings.dir);
    let storage = Storage::open(&db, settings.busy_timeout).map_err(|e| e.to_string())?;
    let writer = if settings.markdown_copy {
        std::fs::create_dir_all(settings.dir.join("markdown")).map_err(|e| e.to_string())?;
        Some(
            markdown::Writer::spawn(settings.dir.join("markdown"), &db, settings.busy_timeout)
                .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };
    let manifest = storage.load_doc(MANIFEST_ID).map_err(|e| e.to_string())?;
    manifest.set_record_timestamp(true);
    let entries = manifest::entries(&manifest);
    let mut actor = Actor {
        storage,
        docs: HashMap::new(),
        manifest,
        entries,
        conns: HashMap::new(),
        md_dirty: HashMap::new(),
        writer,
        last_maintenance: Instant::now(),
        upstream_failed: false,
        settings: settings.clone(),
    };
    actor.catch_up_markdown().map_err(|e| e.to_string())?;
    let (tx, rx) = mpsc::channel();
    let thread = std::thread::Builder::new()
        .name(format!("workspace-{}", settings.name))
        .spawn(move || actor.run(rx))
        .map_err(|e| e.to_string())?;
    Ok(Handle {
        name: settings.name,
        tx,
        thread: Mutex::new(Some(thread)),
    })
}

struct Live {
    doc: LoroDoc,
    used: Instant,
}

struct Conn {
    out: Outbox,
    author: String,
}

#[derive(Clone, Copy)]
enum To {
    Others,
    All,
}

/// Replies and broadcasts held back until the transaction commits.
#[derive(Default)]
struct Batch {
    frames: Vec<(To, Vec<u8>)>,
    /// Docs whose stored state changed. Markdown is rewritten for them after
    /// the commit; on rollback they are dropped from memory.
    touched: BTreeSet<String>,
}

impl Batch {
    fn send(&mut self, to: To, msg: &ServerMsg, blobs: &[&[u8]]) {
        self.frames.push((to, encode(msg, blobs)));
    }
}

struct Reject {
    code: &'static str,
    msg: String,
}

fn reject(code: &'static str, msg: impl Into<String>) -> Reject {
    Reject {
        code,
        msg: msg.into(),
    }
}

fn storage_err(e: impl std::fmt::Display) -> Reject {
    reject(code::STORAGE, format!("could not store the update: {e}"))
}

struct Applied {
    seq: Option<i64>,
    copy: Option<String>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && !id.chars().any(|c| c.is_control())
}

/// Import without letting a malformed blob take the actor down.
fn import_guarded(doc: &LoroDoc, bytes: &[u8]) -> Result<loro::ImportStatus, String> {
    match catch_unwind(AssertUnwindSafe(|| doc.import(bytes))) {
        Ok(Ok(status)) => Ok(status),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("the update could not be decoded".to_string()),
    }
}

/// Peers whose first change arrived in this import and depends on nothing:
/// each one is a separate creation of the doc.
fn new_roots(doc: &LoroDoc, before: &VersionVector, after: &VersionVector) -> Vec<String> {
    let mut roots: Vec<String> = after
        .iter()
        .filter(|(peer, _)| before.get(peer).copied().unwrap_or(0) == 0)
        .filter(|(peer, _)| {
            doc.get_change(ID::new(**peer, 0))
                .is_some_and(|c| c.deps.is_empty())
        })
        .map(|(peer, _)| peer.to_string())
        .collect();
    roots.sort();
    roots
}

fn peers_advanced(before: &VersionVector, after: &VersionVector) -> String {
    let mut peers: Vec<String> = after
        .iter()
        .filter(|(p, c)| before.get(p).copied().unwrap_or(0) < **c)
        .map(|(p, _)| p.to_string())
        .collect();
    peers.sort();
    peers.join(",")
}

fn now_secs() -> i64 {
    crate::storage::now_ms() / 1000
}

struct Actor {
    settings: Settings,
    storage: Storage,
    docs: HashMap<String, Live>,
    manifest: LoroDoc,
    entries: Entries,
    conns: HashMap<u64, Conn>,
    /// Doc id -> when its Markdown copy is due (last change + debounce).
    md_dirty: HashMap<String, Instant>,
    /// None in vault mode.
    writer: Option<markdown::Writer>,
    last_maintenance: Instant,
    /// An `UpCmd::Apply` failed in this upstream session, so the upstream
    /// seq must not move past it until the link reconnects.
    upstream_failed: bool,
}

impl Actor {
    fn run(&mut self, rx: mpsc::Receiver<Cmd>) {
        let tick = self
            .settings
            .markdown_debounce
            .clamp(Duration::from_millis(10), Duration::from_millis(250));
        loop {
            match rx.recv_timeout(tick) {
                Ok(Cmd::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Ok(cmd) => self.handle(cmd),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            self.flush_markdown(false);
            if self.last_maintenance.elapsed() >= self.settings.maintenance_every {
                self.last_maintenance = Instant::now();
                self.maintain();
            }
        }
        self.flush_markdown(true);
        if let Some(w) = &self.writer {
            w.flush();
        }
        for conn in self.conns.values() {
            let _ = conn
                .out
                .send(Out::Close(close::RESTART, "server stopping".into()));
        }
        tracing::info!(workspace = %self.settings.name, "workspace stopped");
    }

    fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Hello {
                conn,
                out,
                author,
                last_seq,
                dirty,
            } => self.hello(conn, out, author, last_seq, dirty),
            Cmd::Update {
                conn,
                id,
                reference,
                bytes,
            } => self.update(conn, id, reference, bytes),
            Cmd::Push { conn, items } => self.push(conn, items),
            Cmd::Eph { conn, id, bytes } => {
                let frame = Bytes::from(encode(&ServerMsg::Eph { id }, &[&bytes]));
                for (c, peer) in &self.conns {
                    if *c != conn {
                        let _ = peer.out.send(Out::Frame(frame.clone()));
                    }
                }
            }
            Cmd::Leave { conn } => {
                self.conns.remove(&conn);
            }
            Cmd::FlushMarkdown(done) => {
                self.flush_markdown(true);
                if let Some(w) = &self.writer {
                    w.flush();
                }
                let _ = done.send(());
            }
            Cmd::Upstream(up) => self.upstream(up),
            Cmd::Shutdown => {}
        }
    }

    fn send_to(&self, conn: u64, msg: &ServerMsg, blobs: &[&[u8]]) {
        if let Some(c) = self.conns.get(&conn) {
            let _ = c.out.send(Out::Frame(Bytes::from(encode(msg, blobs))));
        }
    }

    fn author(&self, conn: u64) -> String {
        self.conns
            .get(&conn)
            .map(|c| c.author.clone())
            .unwrap_or_default()
    }

    // ---- hello -----------------------------------------------------------

    fn hello(
        &mut self,
        conn: u64,
        out: Outbox,
        author: String,
        last_seq: i64,
        dirty: Vec<(String, Vec<u8>)>,
    ) {
        let fail = |out: &Outbox, msg: String| {
            let err = ServerMsg::Error {
                code: code::BAD_MESSAGE.into(),
                msg: msg.clone(),
                id: None,
                reference: None,
            };
            let _ = out.send(Out::Frame(Bytes::from(encode(&err, &[]))));
            let _ = out.send(Out::Close(close::BAD_MESSAGE, msg));
        };
        let mut client_vvs = BTreeMap::new();
        for (id, bytes) in dirty {
            if !valid_id(&id) {
                return fail(&out, format!("invalid doc id in dirty: {id:?}"));
            }
            match VersionVector::decode(&bytes) {
                Ok(vv) => client_vvs.insert(id, vv),
                Err(e) => return fail(&out, format!("bad version vector for {id}: {e}")),
            };
        }
        match self.sync_reply(&client_vvs, last_seq) {
            Ok(frame) => {
                let _ = out.send(Out::Frame(Bytes::from(frame)));
                self.conns.insert(conn, Conn { out, author });
            }
            Err(e) => {
                tracing::error!(error = %e, "hello failed");
                let _ = out.send(Out::Close(
                    close::INTERNAL,
                    "could not read the workspace".into(),
                ));
            }
        }
    }

    fn sync_reply(
        &mut self,
        client_vvs: &BTreeMap<String, VersionVector>,
        last_seq: i64,
    ) -> rusqlite::Result<Vec<u8>> {
        let head = self.storage.head_seq()?;
        // A watermark from the future means the client last saw another
        // server or a restored backup: start from scratch.
        let since = if (0..=head).contains(&last_seq) {
            last_seq
        } else {
            0
        };
        let mut docs = Vec::new();
        let mut blobs: Vec<Vec<u8>> = Vec::new();
        for (id, missing) in self.storage.missing_since(since)? {
            if client_vvs.contains_key(&id) {
                continue;
            }
            for blob in missing.snapshot.into_iter().chain(missing.rows) {
                docs.push(id.clone());
                blobs.push(blob);
            }
        }
        let mut need = Vec::new();
        let mut need_blobs = Vec::new();
        for (id, client_vv) in client_vvs {
            let doc = self.live(id)?;
            let server_vv = doc.oplog_vv();
            if !client_vv.includes_vv(&server_vv) {
                if let Ok(bytes) = doc.export(ExportMode::updates(client_vv)) {
                    docs.push(id.clone());
                    blobs.push(bytes);
                }
            }
            if !server_vv.includes_vv(client_vv) {
                need.push(id.clone());
                need_blobs.push(server_vv.encode());
            }
        }
        let all: Vec<&[u8]> = blobs
            .iter()
            .chain(need_blobs.iter())
            .map(Vec::as_slice)
            .collect();
        Ok(encode(
            &ServerMsg::Sync {
                seq: head,
                docs,
                need,
            },
            &all,
        ))
    }

    // ---- updates ---------------------------------------------------------

    fn update(&mut self, conn: u64, id: String, reference: Option<u64>, bytes: Vec<u8>) {
        let author = self.author(conn);
        let result = self.transaction(conn, |actor, batch| {
            actor.apply(&author, &id, &bytes, batch)
        });
        let msg = match result {
            Ok(a) => ServerMsg::Ack {
                id,
                reference,
                seq: a.seq,
                copy: a.copy,
            },
            Err(r) => ServerMsg::Error {
                code: r.code.into(),
                msg: r.msg,
                id: Some(id),
                reference,
            },
        };
        self.send_to(conn, &msg, &[]);
    }

    /// Apply several updates; a failed write aborts all of them.
    fn apply_all(
        &mut self,
        author: &str,
        items: &[(String, Vec<u8>)],
        batch: &mut Batch,
    ) -> Result<Vec<PushAck>, Reject> {
        let mut acks = Vec::with_capacity(items.len());
        for (id, bytes) in items {
            let (seq, copy, error) = match self.apply(author, id, bytes, batch) {
                Ok(a) => (a.seq, a.copy, None),
                // A failed write aborts the whole push; nothing in it is stored.
                Err(r) if r.code == code::STORAGE => return Err(r),
                Err(r) => (None, None, Some(r.msg)),
            };
            acks.push(PushAck {
                id: id.clone(),
                seq,
                copy,
                error,
            });
        }
        Ok(acks)
    }

    fn push(&mut self, conn: u64, items: Vec<(String, Vec<u8>)>) {
        let author = self.author(conn);
        let result = self.transaction(conn, |actor, batch| actor.apply_all(&author, &items, batch));
        self.reply_pushed(conn, result);
    }

    fn reply_pushed(&mut self, conn: u64, result: Result<Vec<PushAck>, Reject>) {
        let msg = match result {
            Ok(acks) => ServerMsg::Pushed {
                seq: self.storage.head_seq().unwrap_or(0),
                acks,
            },
            Err(r) => ServerMsg::Error {
                code: r.code.into(),
                msg: r.msg,
                id: None,
                reference: None,
            },
        };
        self.send_to(conn, &msg, &[]);
    }

    /// Run `f` in one transaction and send what it queued only after the commit.
    fn transaction<R>(
        &mut self,
        conn: u64,
        f: impl FnOnce(&mut Self, &mut Batch) -> Result<R, Reject>,
    ) -> Result<R, Reject> {
        self.storage.begin().map_err(storage_err)?;
        let mut batch = Batch::default();
        let result = f(self, &mut batch);
        let committed = match &result {
            Ok(_) => self.storage.commit().map_err(storage_err),
            Err(_) => Err(reject(code::STORAGE, "rolled back")),
        };
        if let Err(e) = committed {
            self.storage.rollback();
            self.forget(&batch.touched);
            return Err(match result {
                Err(r) => r,
                Ok(_) => e,
            });
        }
        let due = Instant::now() + self.settings.markdown_debounce;
        if self.writer.is_some() {
            for id in &batch.touched {
                if id != MANIFEST_ID {
                    self.md_dirty.insert(id.clone(), due);
                }
            }
        }
        for (to, frame) in batch.frames {
            let frame = Bytes::from(frame);
            for (c, peer) in &self.conns {
                let send = match to {
                    To::Others => *c != conn,
                    To::All => true,
                };
                if send {
                    let _ = peer.out.send(Out::Frame(frame.clone()));
                }
            }
        }
        result
    }

    /// Drop docs from memory so they reload from disk, after a failed write.
    fn forget(&mut self, ids: &BTreeSet<String>) {
        for id in ids {
            self.docs.remove(id);
        }
        if ids.contains(MANIFEST_ID) {
            self.reload_manifest();
        }
    }

    fn reload_manifest(&mut self) {
        match self.storage.load_doc(MANIFEST_ID) {
            Ok(m) => {
                m.set_record_timestamp(true);
                self.manifest = m;
                self.entries = manifest::entries(&self.manifest);
            }
            Err(e) => tracing::error!(error = %e, "could not reload the manifest"),
        }
    }

    /// The in-memory doc for `id`, loaded from disk if needed. The manifest
    /// always comes from its own field, never from the doc cache.
    fn live(&mut self, id: &str) -> rusqlite::Result<&LoroDoc> {
        if id == MANIFEST_ID {
            return Ok(&self.manifest);
        }
        if !self.docs.contains_key(id) {
            let doc = self.storage.load_doc(id)?;
            self.docs.insert(
                id.to_string(),
                Live {
                    doc,
                    used: Instant::now(),
                },
            );
        }
        let live = self.docs.get_mut(id).expect("just inserted");
        live.used = Instant::now();
        Ok(&live.doc)
    }

    /// Check an update's header before touching any doc: a valid checksum and
    /// a mode that carries full history.
    fn check_blob(bytes: &[u8]) -> Result<(), Reject> {
        let meta = catch_unwind(|| LoroDoc::decode_import_blob_meta(bytes, true))
            .map_err(|_| reject(code::BAD_UPDATE, "not a Loro update"))?
            .map_err(|e| reject(code::BAD_UPDATE, format!("not a Loro update: {e}")))?;
        if matches!(meta.mode, EncodedBlobMode::ShallowSnapshot) {
            return Err(reject(
                code::BAD_UPDATE,
                "shallow snapshots drop history and are not accepted",
            ));
        }
        Ok(())
    }

    fn apply(
        &mut self,
        author: &str,
        id: &str,
        bytes: &[u8],
        b: &mut Batch,
    ) -> Result<Applied, Reject> {
        if !valid_id(id) {
            return Err(reject(code::BAD_UPDATE, "invalid doc id"));
        }
        Self::check_blob(bytes)?;
        if id == MANIFEST_ID {
            return self.apply_manifest(author, bytes, b);
        }
        let doc = self.live(id).map_err(storage_err)?;
        let before = doc.oplog_vv();
        let status = import_guarded(doc, bytes);
        let after = doc.oplog_vv();
        let roots = new_roots(doc, &before, &after);
        match status {
            Err(e) => {
                self.docs.remove(id);
                return Err(reject(code::BAD_UPDATE, e));
            }
            Ok(s) if s.pending.is_some() => {
                self.docs.remove(id);
                return self.apply_to_copy(author, id, bytes, b);
            }
            Ok(_) => {}
        }
        if after == before {
            return Ok(Applied {
                seq: None,
                copy: None,
            });
        }
        if !before.is_empty() && !roots.is_empty() {
            self.docs.remove(id);
            if author == UPSTREAM_AUTHOR {
                // The upstream has another creation of a doc we have. It
                // decides which one keeps the id, when our version reaches
                // it; until then neither is merged here.
                return Err(reject(
                    code::CONFLICT_COPY,
                    format!("{id} was created on another device too; waiting for the upstream to decide which version keeps the id"),
                ));
            }
            // A second creation of a doc that already exists: keep the first.
            return self.divert(author, id, bytes, &roots, b);
        }
        let seq = self.store(
            id,
            bytes,
            &peers_advanced(&before, &after),
            author,
            To::Others,
            b,
        )?;
        if let Some(entry) = self.entries.get(id).filter(|e| e.deleted).cloned() {
            let vv0 = self.manifest.oplog_vv();
            if manifest::restore_if_edited(&self.manifest, id, &entry, &after) {
                self.commit_manifest(&vv0, "server: edits beat deletes", b)?;
            }
        }
        Ok(Applied {
            seq: Some(seq),
            copy: None,
        })
    }

    fn store(
        &mut self,
        id: &str,
        bytes: &[u8],
        peers: &str,
        author: &str,
        to: To,
        b: &mut Batch,
    ) -> Result<i64, Reject> {
        let stored = self
            .storage
            .append(id, bytes, peers, author)
            .and_then(|seq| {
                if self.settings.upstream && author != UPSTREAM_AUTHOR {
                    self.storage.mark_upstream_dirty(id, seq)?;
                }
                Ok(seq)
            });
        match stored {
            Ok(seq) => {
                b.touched.insert(id.to_string());
                b.send(
                    to,
                    &ServerMsg::Update {
                        id: id.to_string(),
                        seq,
                    },
                    &[bytes],
                );
                Ok(seq)
            }
            Err(e) => {
                self.docs.remove(id);
                if id == MANIFEST_ID {
                    self.reload_manifest();
                }
                Err(storage_err(e))
            }
        }
    }

    /// An update whose history the doc lacks may build on a conflict copy.
    fn apply_to_copy(
        &mut self,
        author: &str,
        id: &str,
        bytes: &[u8],
        b: &mut Batch,
    ) -> Result<Applied, Reject> {
        let copies = self.storage.copies_of(id).map_err(storage_err)?;
        for copy in copies.iter().cloned() {
            let doc = self.live(&copy).map_err(storage_err)?;
            let before = doc.oplog_vv();
            match import_guarded(doc, bytes) {
                Ok(s) if s.pending.is_none() => {
                    let after = doc.oplog_vv();
                    if after == before {
                        return Ok(Applied {
                            seq: None,
                            copy: Some(copy),
                        });
                    }
                    let seq = self.store(
                        &copy,
                        bytes,
                        &peers_advanced(&before, &after),
                        author,
                        To::All,
                        b,
                    )?;
                    return Ok(Applied {
                        seq: Some(seq),
                        copy: Some(copy),
                    });
                }
                _ => {
                    self.docs.remove(&copy);
                }
            }
        }
        if copies.is_empty() {
            return Err(reject(
                code::MISSING_DEPS,
                "the update depends on changes the server does not have; send a new hello",
            ));
        }
        Err(reject(
            code::CONFLICT_COPY,
            format!("{id} was split into the conflict copies {copies:?}; drop the local replica of {id} and fetch it again"),
        ))
    }

    /// Store a second creation of `id` as a conflict copy with a new id.
    fn divert(
        &mut self,
        author: &str,
        id: &str,
        bytes: &[u8],
        roots: &[String],
        b: &mut Batch,
    ) -> Result<Applied, Reject> {
        if self
            .storage
            .diverted_copy(id, roots)
            .map_err(storage_err)?
            .is_some()
        {
            return self.apply_to_copy(author, id, bytes, b);
        }
        let copy_id = nisaba_core::new_id();
        let doc = LoroDoc::new();
        match import_guarded(&doc, bytes) {
            Ok(s) if s.pending.is_none() => {}
            _ => {
                return Err(reject(
                    code::MISSING_DEPS,
                    "the second creation of this doc depends on changes the server does not have",
                ))
            }
        }
        let peers = peers_advanced(&VersionVector::new(), &doc.oplog_vv());
        let _ = doc.get_map(docmodel::PROPS).insert("id", copy_id.as_str());
        doc.commit_with(
            CommitOptions::new()
                .commit_msg(&format!("conflict copy of {id}"))
                .timestamp(now_secs()),
        );
        let all = doc
            .export(ExportMode::all_updates())
            .map_err(|e| reject(code::BAD_UPDATE, e.to_string()))?;
        self.docs.insert(
            copy_id.clone(),
            Live {
                doc,
                used: Instant::now(),
            },
        );
        let seq = self.store(&copy_id, &all, &peers, author, To::All, b)?;
        for peer in roots {
            self.storage
                .add_diversion(id, peer, &copy_id)
                .map_err(storage_err)?;
        }
        let vv0 = self.manifest.oplog_vv();
        let of_path = self.entries.get(id).and_then(|e| e.path.clone());
        manifest::add_conflict_copy(&self.manifest, &copy_id, id, of_path.as_deref());
        self.commit_manifest(&vv0, "server: conflict copy", b)?;
        tracing::info!(
            id,
            copy_id,
            "second creation of a doc stored as a conflict copy"
        );
        Ok(Applied {
            seq: Some(seq),
            copy: Some(copy_id),
        })
    }

    fn apply_manifest(
        &mut self,
        author: &str,
        bytes: &[u8],
        b: &mut Batch,
    ) -> Result<Applied, Reject> {
        let before_entries = self.entries.clone();
        let before = self.manifest.oplog_vv();
        match import_guarded(&self.manifest, bytes) {
            Ok(s) if s.pending.is_none() => {}
            Ok(_) => {
                self.reload_manifest();
                return Err(reject(
                    code::MISSING_DEPS,
                    "the manifest update depends on changes the server does not have",
                ));
            }
            Err(e) => {
                self.reload_manifest();
                return Err(reject(code::BAD_UPDATE, e));
            }
        }
        let after = self.manifest.oplog_vv();
        if after == before {
            return Ok(Applied {
                seq: None,
                copy: None,
            });
        }
        let seq = self.store(
            MANIFEST_ID,
            bytes,
            &peers_advanced(&before, &after),
            author,
            To::Others,
            b,
        )?;
        let now = manifest::entries(&self.manifest);
        let changed = manifest::changed_ids(&before_entries, &now);
        b.touched.extend(changed.iter().cloned());
        self.entries = now.clone();

        // Rules. Their changes go out as one server commit after the client's update.
        let vv0 = self.manifest.oplog_vv();
        for id in &changed {
            let Some(entry) = now.get(id).filter(|e| e.deleted) else {
                continue;
            };
            let doc_vv = self.live(id).map_err(storage_err)?.oplog_vv();
            manifest::restore_if_edited(&self.manifest, id, entry, &doc_vv);
        }
        // Path collisions in what came from the upstream are the upstream's
        // to settle; the local server takes its decision when it arrives.
        if author != UPSTREAM_AUTHOR {
            let mid = manifest::entries(&self.manifest);
            let mut only = changed;
            only.extend(manifest::changed_ids(&now, &mid));
            manifest::resolve_collisions(&self.manifest, &before_entries, &mid, &only);
        }
        self.commit_manifest(&vv0, "server: manifest rules", b)?;
        Ok(Applied {
            seq: Some(seq),
            copy: None,
        })
    }

    /// Commit the server's own manifest changes made since `vv0`, store them
    /// and send them to everyone. Also resolves collisions they cause.
    fn commit_manifest(
        &mut self,
        vv0: &VersionVector,
        msg: &str,
        b: &mut Batch,
    ) -> Result<(), Reject> {
        let pending = manifest::entries(&self.manifest);
        let only = manifest::changed_ids(&self.entries, &pending);
        manifest::resolve_collisions(&self.manifest, &self.entries, &pending, &only);
        self.manifest
            .commit_with(CommitOptions::new().commit_msg(msg).timestamp(now_secs()));
        let after = self.manifest.oplog_vv();
        if &after == vv0 {
            return Ok(());
        }
        let bytes = self
            .manifest
            .export(ExportMode::updates(vv0))
            .map_err(|e| reject(code::STORAGE, e.to_string()))?;
        self.store(
            MANIFEST_ID,
            &bytes,
            &peers_advanced(vv0, &after),
            "server",
            To::All,
            b,
        )?;
        let now = manifest::entries(&self.manifest);
        b.touched.extend(manifest::changed_ids(&self.entries, &now));
        self.entries = now;
        Ok(())
    }

    // ---- upstream link ----------------------------------------------------

    fn upstream(&mut self, cmd: UpCmd) {
        match cmd {
            UpCmd::Attach { conn, out, url } => {
                self.conns.insert(
                    conn,
                    Conn {
                        out,
                        author: UPSTREAM_AUTHOR.into(),
                    },
                );
                if let Err(e) = self.attach_upstream(&url) {
                    tracing::error!(error = %e, "upstream: could not set up the link");
                }
            }
            UpCmd::Snapshot(reply) => {
                self.upstream_failed = false;
                match self.upstream_snapshot() {
                    Ok(s) => {
                        let _ = reply.send(s);
                    }
                    Err(e) => tracing::error!(error = %e, "upstream: could not read changed docs"),
                }
            }
            UpCmd::Export { need, reply } => {
                let mut items = Vec::with_capacity(need.len());
                for (id, vv) in need {
                    match self.live(&id).map(|d| d.export(ExportMode::updates(&vv))) {
                        Ok(Ok(bytes)) => items.push((id, bytes)),
                        Ok(Err(e)) => tracing::warn!(id, error = %e, "upstream: export failed"),
                        Err(e) => tracing::warn!(id, error = %e, "upstream: could not load doc"),
                    }
                }
                let head = self.storage.head_seq().unwrap_or(0);
                let _ = reply.send((head, items));
            }
            UpCmd::Apply { conn, items, seq } => {
                let result = self.transaction(conn, |actor, batch| {
                    let acks = actor.apply_all(UPSTREAM_AUTHOR, &items, batch)?;
                    actor
                        .storage
                        .set_meta(META_UPSTREAM_SEQ, &seq.to_string())
                        .map_err(storage_err)?;
                    Ok(acks)
                });
                if result.is_err() {
                    self.upstream_failed = true;
                }
                self.reply_pushed(conn, result);
            }
            UpCmd::Acked { done, seq } => {
                let r = (|| {
                    self.storage.begin()?;
                    for (id, upto) in &done {
                        self.storage.clear_upstream_dirty(id, *upto)?;
                    }
                    if !self.upstream_failed {
                        self.storage.set_meta(META_UPSTREAM_SEQ, &seq.to_string())?;
                    }
                    self.storage.commit()
                })();
                if let Err(e) = r {
                    self.storage.rollback();
                    tracing::warn!(error = %e, "upstream: could not record acks");
                }
            }
            UpCmd::Reset {
                conn,
                id,
                bytes,
                copy,
            } => self.upstream_reset(conn, id, bytes, copy),
            UpCmd::Pending(reply) => {
                let _ = reply.send(self.storage.upstream_dirty_count().unwrap_or(0));
            }
        }
    }

    fn attach_upstream(&mut self, url: &str) -> rusqlite::Result<()> {
        if self.storage.meta(META_UPSTREAM_URL)?.as_deref() == Some(url) {
            return Ok(());
        }
        // Never synced with this server: it may lack anything we have.
        self.storage.begin()?;
        let r = (|| {
            self.storage.set_meta(META_UPSTREAM_URL, url)?;
            self.storage.set_meta(META_UPSTREAM_SEQ, "0")?;
            self.storage.mark_all_upstream_dirty()
        })();
        match r {
            Ok(n) => {
                self.storage.commit()?;
                tracing::info!(
                    url,
                    docs = n,
                    "upstream: new upstream, every doc will be offered"
                );
                Ok(())
            }
            Err(e) => {
                self.storage.rollback();
                Err(e)
            }
        }
    }

    fn upstream_snapshot(&mut self) -> rusqlite::Result<UpSnapshot> {
        let last_seq = self
            .storage
            .meta(META_UPSTREAM_SEQ)?
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let head = self.storage.head_seq()?;
        let mut dirty = Vec::new();
        for (id, _) in self.storage.upstream_dirty()? {
            let vv = self.live(&id)?.oplog_vv();
            dirty.push((id, vv));
        }
        Ok(UpSnapshot {
            last_seq,
            head,
            dirty,
        })
    }

    fn upstream_reset(&mut self, conn: u64, id: String, bytes: Vec<u8>, copy: Option<String>) {
        if id == MANIFEST_ID || !valid_id(&id) {
            return;
        }
        let fresh = LoroDoc::new();
        if !matches!(import_guarded(&fresh, &bytes), Ok(s) if s.pending.is_none()) {
            tracing::warn!(
                id,
                "upstream: the upstream's version does not import; not replacing"
            );
            return;
        }
        let old_roots = match self.live(&id) {
            Ok(doc) => new_roots(doc, &VersionVector::new(), &doc.oplog_vv()),
            Err(e) => {
                tracing::warn!(id, error = %e, "upstream: could not load doc");
                return;
            }
        };
        let peers = peers_advanced(&VersionVector::new(), &fresh.oplog_vv());
        let result = self.transaction(conn, |actor, b| {
            let s = &actor.storage;
            s.drop_doc(&id).map_err(storage_err)?;
            s.append(&id, &bytes, &peers, UPSTREAM_AUTHOR)
                .map_err(storage_err)?;
            s.clear_upstream_dirty(&id, i64::MAX).map_err(storage_err)?;
            if let Some(copy) = &copy {
                for peer in &old_roots {
                    s.add_diversion(&id, peer, copy).map_err(storage_err)?;
                }
            }
            b.touched.insert(id.clone());
            b.send(
                To::Others,
                &ServerMsg::Error {
                    code: code::CONFLICT_COPY.into(),
                    msg: format!(
                        "{id} was replaced by the upstream's version; drop the local replica and fetch it again"
                    ),
                    id: Some(id.clone()),
                    reference: None,
                },
                &[],
            );
            Ok(())
        });
        match result {
            Ok(()) => {
                self.docs.insert(
                    id.clone(),
                    Live {
                        doc: fresh,
                        used: Instant::now(),
                    },
                );
                tracing::warn!(
                    id,
                    ?copy,
                    "upstream: replaced our version of a doc with the upstream's"
                );
            }
            Err(r) => tracing::warn!(id, error = r.msg, "upstream: could not replace doc"),
        }
    }

    // ---- background work -------------------------------------------------

    /// After a restart, mark files whose Markdown copy is behind the database.
    fn catch_up_markdown(&mut self) -> rusqlite::Result<()> {
        if self.writer.is_none() {
            return Ok(());
        }
        let written = self.storage.md_files()?;
        let seqs = self.storage.doc_seqs()?;
        let now = Instant::now();
        let mut dirty = BTreeSet::new();
        for (id, e) in &self.entries {
            match (e.live_path(), written.get(id)) {
                (Some(path), Some((p, s)))
                    if p == path && seqs.get(id).copied().unwrap_or(0) <= *s => {}
                (None, None) => {}
                _ => {
                    dirty.insert(id.clone());
                }
            }
        }
        dirty.extend(
            written
                .keys()
                .filter(|id| !self.entries.contains_key(*id))
                .cloned(),
        );
        for id in dirty {
            self.md_dirty.insert(id, now);
        }
        Ok(())
    }

    fn flush_markdown(&mut self, all: bool) {
        let Some(writer) = &self.writer else {
            return;
        };
        let now = Instant::now();
        let due: Vec<String> = self
            .md_dirty
            .iter()
            .filter(|(_, due)| all || **due <= now)
            .map(|(id, _)| id.clone())
            .collect();
        if due.is_empty() {
            return;
        }
        let seq = self.storage.head_seq().unwrap_or(0);
        for id in due {
            self.md_dirty.remove(&id);
            let path = self
                .entries
                .get(&id)
                .and_then(|e| e.live_path())
                .map(str::to_string);
            let Some(path) = path else {
                writer.send(Job::Remove { id });
                continue;
            };
            // Use the live doc if there is one, otherwise load it just for this.
            let content = match self.docs.get(&id) {
                Some(live) => docmodel::project(&live.doc),
                None => match self.storage.load_doc(&id) {
                    Ok(doc) => docmodel::project(&doc),
                    Err(e) => {
                        tracing::warn!(id, error = %e, "markdown copy: could not load doc");
                        continue;
                    }
                },
            };
            writer.send(Job::Put {
                id,
                path,
                content,
                seq,
            });
        }
    }

    fn maintain(&mut self) {
        let idle = self.settings.doc_idle;
        self.docs.retain(|_, live| live.used.elapsed() < idle);
        let idle_before = crate::storage::now_ms() - self.settings.compact_idle.as_millis() as i64;
        match self
            .storage
            .compaction_candidates(self.settings.compact_min_rows, idle_before)
        {
            Ok(ids) => {
                for id in ids {
                    match self.storage.compact(&id) {
                        Ok(n) => tracing::debug!(id, rows = n, "compacted"),
                        Err(e) => tracing::warn!(id, error = %e, "compaction failed"),
                    }
                }
            }
            Err(e) => tracing::warn!(error = %e, "compaction check failed"),
        }
    }
}
