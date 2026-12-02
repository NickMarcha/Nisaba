//! The bridge's state and its link to the workspace. What happens when a
//! file changes on disk is in `import.rs`, writes are in `writeout.rs`.
//!
//! The bridge is a client of the workspace actor like any WebSocket client,
//! with its own replica of every doc. It receives the same frames, and its
//! edits go through `Cmd::Update`, so the actor's rules (edits beat deletes,
//! collisions, conflict copies) apply to them unchanged.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use loro::{CommitOptions, ExportMode, Frontiers, LoroDoc, VersionVector};
use nisaba_core::{Parsed, PropValue};

use super::merge::{self, Ring};
use super::paths::key;
use super::{Options, Paused, Stats, Status};
use crate::manifest::{self, Entries};
use crate::protocol::{self, ServerMsg, MANIFEST_ID};
use crate::storage::{Storage, VaultFile};
use crate::workspace::{self, Cmd, Outbox};

/// Connection id of the bridge inside the actor. HTTP connections count up from 1.
pub const CONN: u64 = u64::MAX - 1;
/// Author of the bridge's updates in the update log.
pub const AUTHOR: &str = "vault";

/// What the bridge last wrote to a doc's file, or imported from it.
#[derive(Clone, Debug)]
pub struct OnDisk {
    pub path: String,
    /// [`disk::hash`] of the content.
    pub hash: String,
    /// The doc version that content was projected from or imported as.
    pub frontiers: Frontiers,
}

pub struct Bridge {
    pub opts: Options,
    ws: Arc<workspace::Handle>,
    out: Outbox,
    next_ref: u64,
    /// Updates sent and not yet acked.
    pub outstanding: usize,
    last_seq: i64,
    pub docs: HashMap<String, LoroDoc>,
    pub manifest: LoroDoc,
    pub entries: Entries,
    /// id -> its file
    pub files: HashMap<String, OnDisk>,
    /// path key -> id whose file is there
    pub owners: HashMap<String, String>,
    pub rings: HashMap<String, Ring>,
    /// Paths to look at, and when.
    pub dirty: BTreeMap<String, Instant>,
    /// Docs whose file should be written, and when.
    pub writes: BTreeMap<String, Instant>,
    /// Docs whose file disappeared: delete them at this time unless the file comes back.
    pub deletes: BTreeMap<String, Instant>,
    /// Docs whose file disappeared as part of a mass delete: held back until
    /// confirmed or restored. The doc stays live and its file is not written.
    pub paused: BTreeMap<String, OnDisk>,
    /// When the bridge applied its recent deletes, for the guard's window.
    pub recent_deletes: VecDeque<Instant>,
    /// Docs whose write waits for the workspace to settle a path collision.
    pub deferred: HashSet<String>,
    /// Paths whose read was put off because the file was still changing,
    /// with when that first happened.
    pub settling: HashMap<String, Instant>,
    /// Entries in `dirty` and `writes` that are retries after an I/O error.
    /// A flush does not force them.
    pub retry_paths: HashSet<String>,
    pub retry_writes: HashSet<String>,
    unrecorded: HashMap<String, Option<VaultFile>>,
    storage: Storage,
    pub status: Status,
    pub paused_view: Paused,
    pub stats: Arc<Stats>,
}

/// The `id` in a file's frontmatter, if it is a usable one.
pub fn file_id(parsed: &Parsed) -> Option<String> {
    match parsed.props.get("id") {
        Some(PropValue::String(s))
            if !s.is_empty()
                && s.len() <= 128
                && !s.starts_with('_')
                && !s.chars().any(char::is_control) =>
        {
            Some(s.clone())
        }
        _ => None,
    }
}

pub(super) fn vv_ops(before: &VersionVector, after: &VersionVector) -> u64 {
    after
        .iter()
        .map(|(p, c)| (*c - before.get(p).copied().unwrap_or(0)).max(0) as u64)
        .sum()
}

impl Bridge {
    pub fn new(
        opts: Options,
        ws: Arc<workspace::Handle>,
        out: Outbox,
        storage: Storage,
        status: Status,
        paused_view: Paused,
        stats: Arc<Stats>,
    ) -> Bridge {
        Bridge {
            opts,
            ws,
            out,
            next_ref: 1,
            outstanding: 0,
            last_seq: 0,
            docs: HashMap::new(),
            manifest: LoroDoc::new(),
            entries: Entries::new(),
            files: HashMap::new(),
            owners: HashMap::new(),
            rings: HashMap::new(),
            dirty: BTreeMap::new(),
            writes: BTreeMap::new(),
            deletes: BTreeMap::new(),
            paused: BTreeMap::new(),
            recent_deletes: VecDeque::new(),
            deferred: HashSet::new(),
            retry_paths: HashSet::new(),
            retry_writes: HashSet::new(),
            settling: HashMap::new(),
            unrecorded: HashMap::new(),
            storage,
            status,
            paused_view,
            stats,
        }
    }

    pub fn root(&self) -> &std::path::Path {
        &self.opts.root
    }

    // ---- link to the workspace -------------------------------------------

    pub fn hello(&self, dirty: Vec<(String, Vec<u8>)>) -> bool {
        self.ws.send(Cmd::Hello {
            conn: CONN,
            out: self.out.clone(),
            author: AUTHOR.into(),
            last_seq: self.last_seq,
            dirty,
        })
    }

    pub fn leave(&self) {
        self.ws.send(Cmd::Leave { conn: CONN });
    }

    pub fn doc(&mut self, id: &str) -> LoroDoc {
        if id == MANIFEST_ID {
            return self.manifest.clone();
        }
        self.docs.entry(id.to_string()).or_default().clone()
    }

    fn has_doc(&self, id: &str) -> bool {
        self.docs.get(id).is_some_and(|d| !d.oplog_vv().is_empty())
    }

    /// True when the workspace already has this id (an entry or a doc).
    pub fn known(&self, id: &str) -> bool {
        self.entries.contains_key(id) || self.has_doc(id)
    }

    pub(super) fn send(&mut self, id: &str, bytes: Vec<u8>, ops: u64) {
        let reference = self.next_ref;
        self.next_ref += 1;
        if self.ws.send(Cmd::Update {
            conn: CONN,
            id: id.to_string(),
            reference: Some(reference),
            bytes,
        }) {
            self.outstanding += 1;
            self.stats.updates_sent.fetch_add(1, Ordering::Relaxed);
            self.stats.ops_sent.fetch_add(ops, Ordering::Relaxed);
        }
    }

    /// Send what changed in `doc` since `vv0`.
    pub(super) fn send_since(&mut self, id: &str, doc: &LoroDoc, vv0: &VersionVector) {
        let after = doc.oplog_vv();
        if after == *vv0 {
            return;
        }
        if let Ok(bytes) = doc.export(ExportMode::updates(vv0)) {
            self.send(id, bytes, vv_ops(vv0, &after));
        }
    }

    /// Change the manifest, commit with `msg` and send the change.
    pub fn edit_manifest(&mut self, msg: &str, f: impl FnOnce(&LoroDoc)) {
        let m = self.manifest.clone();
        let vv0 = m.oplog_vv();
        f(&m);
        m.commit_with(
            CommitOptions::new()
                .commit_msg(msg)
                .origin(merge::ORIGIN)
                .timestamp(crate::storage::now_ms() / 1000),
        );
        self.send_since(MANIFEST_ID, &m, &vv0);
        self.entries = manifest::entries(&m);
    }

    /// Handle one frame from the actor. Returns true for the `sync` reply.
    pub fn on_frame(&mut self, frame: &[u8]) -> bool {
        let Ok((msg, blobs)) = protocol::decode::<ServerMsg>(frame) else {
            tracing::warn!("vault: undecodable frame from the workspace");
            return false;
        };
        match msg {
            ServerMsg::Sync { seq, docs, .. } => {
                let before = self.entries.clone();
                let mut changed = Vec::new();
                for (id, blob) in docs.iter().zip(&blobs) {
                    if self.import_remote(id, blob) {
                        changed.push(id.clone());
                    }
                }
                self.last_seq = self.last_seq.max(seq);
                self.after_remote(&before, changed);
                return true;
            }
            ServerMsg::Update { id, seq } => {
                let before = self.entries.clone();
                self.last_seq = self.last_seq.max(seq);
                if self.import_remote(&id, &blobs[0]) {
                    self.after_remote(&before, vec![id]);
                }
            }
            ServerMsg::Ack { id, seq, copy, .. } => {
                self.outstanding = self.outstanding.saturating_sub(1);
                if let Some(s) = seq {
                    self.last_seq = self.last_seq.max(s);
                }
                if let Some(copy) = copy {
                    // Another device created this id first with other
                    // content. The server kept theirs and stored ours as
                    // `copy`: fetch both again and write them out.
                    tracing::warn!(id, copy, "vault: our version became a conflict copy");
                    self.refetch(&id);
                }
            }
            ServerMsg::Error {
                code,
                msg,
                id,
                reference,
            } => {
                // Without `ref` it is not a reply: the workspace replaced a
                // doc (taking its upstream's version) and asks for a refetch.
                if reference.is_some() {
                    self.outstanding = self.outstanding.saturating_sub(1);
                }
                tracing::warn!(code, msg, ?id, "vault: update refused");
                if let Some(id) = id.filter(|_| code == protocol::code::CONFLICT_COPY) {
                    self.refetch(&id);
                }
            }
            _ => {}
        }
        false
    }

    fn import_remote(&mut self, id: &str, blob: &[u8]) -> bool {
        let doc = self.doc(id);
        let before = doc.oplog_vv();
        if let Err(e) = doc.import(blob) {
            tracing::warn!(id, error = %e, "vault: update from the workspace did not import");
        }
        doc.oplog_vv() != before
    }

    /// Schedule writes for docs that changed remotely. Nothing is written
    /// before the startup scan, which decides what to do with every file.
    fn after_remote(&mut self, before: &Entries, changed: Vec<String>) {
        let due = Instant::now() + self.opts.write_debounce;
        for id in changed {
            if id == MANIFEST_ID {
                let now = manifest::entries(&self.manifest);
                for c in manifest::changed_ids(before, &now) {
                    self.retry_writes.remove(&c);
                    self.writes.insert(c, due);
                }
                self.entries = now;
            } else {
                self.retry_writes.remove(&id);
                self.writes.insert(id, due);
            }
        }
    }

    /// Drop the replica of `id` and ask the workspace for it again.
    fn refetch(&mut self, id: &str) {
        self.docs.remove(id);
        self.rings.remove(id);
        if let Some(f) = self.files.get_mut(id) {
            // The base for the next import is whatever we get back.
            f.frontiers = Frontiers::default();
        }
        self.hello(vec![(id.to_string(), VersionVector::new().encode())]);
    }

    // ---- bookkeeping -------------------------------------------------------

    pub fn set_disk(&mut self, id: &str, d: OnDisk) {
        // The file is on disk again (written back, or put back by the user).
        self.unpause(id);
        if let Some(old) = self.files.get(id) {
            if self.owners.get(&key(&old.path)).map(String::as_str) == Some(id) {
                self.owners.remove(&key(&old.path));
            }
        }
        self.owners.insert(key(&d.path), id.to_string());
        self.unrecorded.insert(
            id.to_string(),
            Some(VaultFile {
                path: d.path.clone(),
                hash: d.hash.clone(),
                frontiers: d.frontiers.encode(),
            }),
        );
        self.files.insert(id.to_string(), d);
    }

    pub fn forget_disk(&mut self, id: &str) {
        if let Some(old) = self.files.remove(id) {
            if self.owners.get(&key(&old.path)).map(String::as_str) == Some(id) {
                self.owners.remove(&key(&old.path));
            }
            self.unrecorded.insert(id.to_string(), None);
        }
        self.rings.remove(id);
        self.deletes.remove(id);
        self.unpause(id);
    }

    /// Hold back the delete of `id`, whose file is gone.
    pub fn pause(&mut self, id: &str, f: OnDisk) {
        self.deletes.remove(id);
        self.writes.remove(id);
        self.paused_view
            .lock()
            .unwrap()
            .add(id, &f.path, crate::manifest::iso_now());
        self.paused.insert(id.to_string(), f);
    }

    pub fn unpause(&mut self, id: &str) {
        if self.paused.remove(id).is_some() {
            self.paused_view.lock().unwrap().remove(id);
        }
    }

    /// Save what changed in `files` since the last call, in one transaction.
    pub fn record(&mut self) {
        if self.unrecorded.is_empty() {
            return;
        }
        let result = (|| {
            self.storage.begin()?;
            for (id, row) in &self.unrecorded {
                match row {
                    Some(f) => self.storage.set_vault_file(id, f)?,
                    None => self.storage.remove_vault_file(id)?,
                }
            }
            self.storage.commit()
        })();
        match result {
            Ok(()) => self.unrecorded.clear(),
            Err(e) => {
                self.storage.rollback();
                tracing::warn!(error = %e, "vault: could not record file state; retrying");
            }
        }
    }

    pub fn set_status(&self, rel: &str, error: String) {
        tracing::warn!(path = rel, error, "vault: file not imported");
        self.status.lock().unwrap().insert(rel.to_string(), error);
    }

    pub fn clear_status(&self, rel: &str) {
        self.status.lock().unwrap().remove(rel);
    }

    /// The next time something is due, for the event loop's timeout.
    pub fn next_due(&self) -> Option<Instant> {
        let writes = if self.outstanding == 0 {
            self.writes.values().min().copied()
        } else {
            None
        };
        [
            self.dirty.values().min().copied(),
            writes,
            self.deletes.values().min().copied(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// How long a flush waits before the next round: none while something
    /// can be forced, else until the first file that is still settling is due.
    pub fn forced_wait(&self) -> Duration {
        let forceable = self
            .dirty
            .keys()
            .any(|p| !self.retry_paths.contains(p) && !self.settling.contains_key(p))
            || self.writes.keys().any(|id| !self.retry_writes.contains(id));
        if forceable {
            return Duration::ZERO;
        }
        self.dirty
            .iter()
            .filter(|(p, _)| self.settling.contains_key(*p))
            .map(|(_, t)| t.saturating_duration_since(Instant::now()))
            .min()
            .unwrap_or(Duration::ZERO)
    }

    /// True when nothing but retries is waiting: for flushes.
    pub fn idle(&self) -> bool {
        self.outstanding == 0
            && self.dirty.keys().all(|p| self.retry_paths.contains(p))
            && self.writes.keys().all(|id| self.retry_writes.contains(id))
    }

    /// Try a write again in a second, after an I/O error.
    pub fn retry_later(&mut self, id: &str) {
        self.writes
            .insert(id.to_string(), Instant::now() + Duration::from_secs(1));
        self.retry_writes.insert(id.to_string());
    }
}
