//! The import side of the bridge: what happens when a file changes on disk.
//! Watcher events mark paths dirty; each dirty path is read once and turned
//! into an import, a new doc, a rename, a copy or a delete.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use loro::VersionVector;
use nisaba_core::{Parsed, PropValue};

use super::bridge::{file_id, vv_ops, Bridge, OnDisk};
use super::paths::{self, key};
use super::{disk, merge};
use crate::manifest;

impl Bridge {
    /// Watcher events: mark paths dirty. A folder event marks every tracked
    /// file in it, and every known file that was in it.
    pub fn mark_dirty(&mut self, abs_paths: Vec<PathBuf>) {
        let due = Instant::now() + self.opts.coalesce;
        for p in abs_paths {
            let Some(rel) = disk::rel(self.root(), &p) else {
                continue;
            };
            let mut found = Vec::new();
            if p.is_dir() {
                found.extend(disk::walk_under(self.root(), &rel));
            }
            let prefix = key(&format!("{rel}/"));
            found.extend(
                self.files
                    .values()
                    .filter(|f| key(&f.path).starts_with(&prefix))
                    .map(|f| f.path.clone()),
            );
            if paths::tracked(&rel) {
                found.push(rel);
            }
            for r in found {
                self.retry_paths.remove(&r);
                self.dirty.insert(r, due);
            }
        }
    }

    /// Everything tracked on disk and every known file: after the watcher
    /// lost events.
    pub fn mark_all_dirty(&mut self) {
        let due = Instant::now();
        let mut all = disk::walk(self.root());
        all.extend(self.files.values().map(|f| f.path.clone()));
        for r in all {
            self.dirty.insert(r, due);
        }
    }

    /// Read the dirty paths that are due, or all of them when forced (a
    /// flush), except retries of locked files, which keep their time.
    pub fn process_dirty(&mut self, force: bool) {
        let now = Instant::now();
        let due: Vec<String> = self
            .dirty
            .iter()
            .filter(|(p, t)| **t <= now || force && !self.retry_paths.contains(*p))
            .map(|(p, _)| p.clone())
            .collect();
        for rel in due {
            self.dirty.remove(&rel);
            self.retry_paths.remove(&rel);
            self.process_path(&rel);
        }
    }

    /// Look at one path and bring the docs in line with it.
    pub fn process_path(&mut self, rel: &str) {
        let rel = disk::actual_name(self.root(), rel).unwrap_or_else(|| rel.to_string());
        if !paths::tracked(&rel) {
            return;
        }
        let raw = match disk::read(self.root(), &rel) {
            Ok(Some(raw)) => raw,
            Ok(None) => return self.file_gone(&rel),
            Err(e) => {
                if e.kind() != std::io::ErrorKind::InvalidData {
                    // Still locked after the retries: try again in a second.
                    self.dirty
                        .insert(rel.clone(), Instant::now() + Duration::from_secs(1));
                    self.retry_paths.insert(rel.clone());
                }
                return self.set_status(&rel, format!("could not read the file: {e}"));
            }
        };
        self.apply_file(&rel, &raw);
    }

    /// A file's content, read from `rel`: import, create, rename or copy.
    pub fn apply_file(&mut self, rel: &str, raw: &str) {
        let hash = disk::hash(raw);
        let owner = self.owners.get(&key(rel)).cloned();
        if let Some(f) = owner.as_ref().and_then(|id| self.files.get(id)) {
            if f.hash == hash && f.path == rel {
                return; // the bridge's own write, or a save that changed nothing
            }
        }
        let parsed = nisaba_core::parse(raw);
        if let Some(err) = &parsed.error {
            return self.set_status(rel, format!("frontmatter could not be read: {err}"));
        }
        self.clear_status(rel);
        match (file_id(&parsed), owner) {
            // The id was removed from a file the bridge knows: it is still that file.
            (None, Some(owner)) => self.import_file(&owner, rel, raw, parsed),
            (None, None) => self.create(rel, raw, parsed, nisaba_core::new_id(), false),
            (Some(fid), owner) => {
                if let Some(other) = owner.filter(|o| *o != fid) {
                    // Another file replaced `other`'s file at this path.
                    self.owners.remove(&key(rel));
                    self.deletes.insert(other, Instant::now());
                }
                self.claim(fid, rel, raw, parsed);
            }
        }
    }

    /// A file that carries the id `fid`.
    fn claim(&mut self, fid: String, rel: &str, raw: &str, parsed: Parsed) {
        if !self.known(&fid) {
            // From git, a backup, or another vault: adopt the id.
            return self.create(rel, raw, parsed, fid, true);
        }
        let home = self
            .files
            .get(&fid)
            .map(|f| f.path.clone())
            .or_else(|| self.entries.get(&fid).and_then(|e| e.path.clone()));
        if let Some(home) = home.filter(|h| h != rel) {
            let case_only = key(&home) == key(rel);
            if !case_only && self.holds_id(&home, &fid) {
                // The original is still there: this is a copy.
                return self.create(rel, raw, parsed, nisaba_core::new_id(), false);
            }
        }
        match self.entries.get(&fid).cloned() {
            None => {
                let msg = format!("add {rel}");
                self.edit_manifest(&msg, |m| manifest::add_file(m, &fid, rel));
            }
            Some(e) => {
                if e.path.as_deref() != Some(rel) {
                    let msg = format!("rename {} -> {rel}", e.path.unwrap_or_default());
                    self.edit_manifest(&msg, |m| {
                        manifest::set_path(m, &fid, rel);
                    });
                }
                if e.deleted {
                    let msg = format!("file reappeared: {rel}");
                    self.edit_manifest(&msg, |m| {
                        manifest::set_deleted(m, &fid, None);
                    });
                }
            }
        }
        if let Some(mut f) = self.files.get(&fid).cloned() {
            f.path = rel.to_string();
            self.set_disk(&fid, f);
        }
        self.deletes.remove(&fid);
        self.import_file(&fid, rel, raw, parsed);
    }

    /// Whether the file at `rel` carries `id`. A file that cannot be parsed
    /// counts as holding it, so a broken file is never taken as deleted.
    pub fn holds_id(&self, rel: &str, id: &str) -> bool {
        let Some(actual) = disk::actual_name(self.root(), rel) else {
            return false;
        };
        match disk::read(self.root(), &actual) {
            Ok(Some(raw)) => {
                let p = nisaba_core::parse(&raw);
                p.error.is_some() || file_id(&p).as_deref() == Some(id)
            }
            Ok(None) => false,
            Err(_) => true,
        }
    }

    /// Create a doc for a file, give the file its id and write it back.
    pub fn create(&mut self, rel: &str, raw: &str, parsed: Parsed, id: String, adopted: bool) {
        let mut props = parsed.props;
        props.insert("id".into(), PropValue::String(id.clone()));
        let doc = merge::seed(&id, &props, &parsed.body, raw);
        self.docs.insert(id.clone(), doc.clone());
        self.send_since(&id, &doc, &VersionVector::new());
        let msg = format!("add {rel}");
        self.edit_manifest(&msg, |m| manifest::add_file(m, &id, rel));
        tracing::info!(id, path = rel, adopted, "vault: new file");
        let frontiers = doc.oplog_frontiers();
        self.rings
            .entry(id.clone())
            .or_default()
            .push(frontiers.clone(), raw);
        self.set_disk(
            &id,
            OnDisk {
                path: rel.to_string(),
                hash: disk::hash(raw),
                frontiers,
            },
        );
        // Write the id (and the normalised layout) into the file.
        self.writes.insert(id, Instant::now());
    }

    /// Import a changed file into the doc `id` as an external edit.
    pub fn import_file(&mut self, id: &str, rel: &str, raw: &str, parsed: Parsed) {
        let mut props = parsed.props;
        props.insert("id".into(), PropValue::String(id.to_string()));
        let doc = self.doc(id);
        let latest = crate::docmodel::project(&doc);
        let current = doc.oplog_frontiers();
        let base = self
            .rings
            .entry(id.to_string())
            .or_default()
            .likely_base(raw, (&current, &latest));
        let vv0 = doc.oplog_vv();
        let msg = format!("external edit: {rel}");
        let done = merge::import(&doc, &base, &props, &parsed.body, &msg);
        if let Some(bytes) = done.update {
            let ops = vv_ops(&vv0, &doc.oplog_vv());
            self.send(id, bytes, ops);
            self.stats.imports.fetch_add(1, Ordering::Relaxed);
            tracing::debug!(id, path = rel, ops, "vault: imported external edit");
        }
        self.rings
            .entry(id.to_string())
            .or_default()
            .push(done.frontiers.clone(), raw);
        self.set_disk(
            id,
            OnDisk {
                path: rel.to_string(),
                hash: disk::hash(raw),
                frontiers: done.frontiers,
            },
        );
        if crate::docmodel::project(&doc) != raw {
            // The merge holds more than the file, or the file is not in the
            // normalised layout: write it back.
            self.writes.insert(id.to_string(), Instant::now());
        }
    }

    /// A tracked path no longer exists. Wait a little before deleting: a
    /// rename shows up as a remove and a create, in either order.
    fn file_gone(&mut self, rel: &str) {
        self.clear_status(rel);
        if let Some(id) = self.owners.get(&key(rel)).cloned() {
            self.deletes
                .insert(id, Instant::now() + self.opts.delete_grace);
        }
    }

    pub fn process_deletes(&mut self) {
        let now = Instant::now();
        let due: Vec<String> = self
            .deletes
            .iter()
            .filter(|(_, t)| **t <= now)
            .map(|(id, _)| id.clone())
            .collect();
        for id in due {
            self.deletes.remove(&id);
            let Some(f) = self.files.get(&id).cloned() else {
                continue;
            };
            if self.holds_id(&f.path, &id) {
                continue; // it came back, or it was moved and claimed
            }
            self.delete_doc(&id, &f);
        }
    }

    /// Record a delete made on disk. The version recorded is the one last on
    /// disk, so edits the user never saw bring the file back.
    pub fn delete_doc(&mut self, id: &str, f: &OnDisk) {
        let doc = self.doc(id);
        let seen = doc
            .frontiers_to_vv(&f.frontiers)
            .unwrap_or_else(|| doc.oplog_vv());
        if self.entries.get(id).is_some_and(|e| !e.deleted) {
            let msg = format!("delete {}", f.path);
            self.edit_manifest(&msg, |m| {
                manifest::set_deleted(m, id, Some(&seen));
            });
            tracing::info!(id, path = f.path, "vault: file deleted on disk");
        }
        self.forget_disk(id);
        self.writes.remove(id);
    }
}
