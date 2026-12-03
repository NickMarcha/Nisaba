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
use super::{disk, guard, merge, DeleteAction};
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
            .filter(|(p, t)| {
                **t <= now
                    || force && !self.retry_paths.contains(*p) && !self.settling.contains_key(*p)
            })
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
            Ok(None) => {
                self.settling.remove(&rel);
                return self.file_gone(&rel);
            }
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
        if self.still_changing(&rel, &raw) {
            return;
        }
        self.settling.remove(&rel);
        self.apply_file(&rel, &raw);
    }

    /// True, and the path is looked at again later, when the file was
    /// modified too recently to be sure the writer is done. A program that
    /// writes in place truncates the file and then writes it; read in
    /// between, it is empty or cut short, and importing that would delete
    /// what the rest of the file holds. A known file that has lost its id
    /// (empty, or cut inside the frontmatter) waits ten times as long. A
    /// file that keeps changing is imported as it is after a while.
    fn still_changing(&mut self, rel: &str, raw: &str) -> bool {
        let owner = self.owners.get(&key(rel)).cloned();
        if let Some(f) = owner.as_ref().and_then(|id| self.files.get(id)) {
            if f.path == rel && f.hash == disk::hash(raw) {
                return false; // the bridge's own write, or no change
            }
        }
        let lost_id = owner.is_some() && {
            let p = nisaba_core::parse(raw);
            p.error.is_none() && file_id(&p).is_none()
        };
        let need = if lost_id {
            self.opts.settle * 10
        } else {
            self.opts.settle
        };
        let Some(age) = disk::age(self.root(), rel) else {
            return false;
        };
        if need.is_zero() || age >= need {
            return false;
        }
        let first = *self
            .settling
            .entry(rel.to_string())
            .or_insert_with(Instant::now);
        if first.elapsed() > need * 4 + Duration::from_secs(2) {
            return false;
        }
        self.dirty
            .insert(rel.to_string(), Instant::now() + (need - age));
        self.stats.reads_put_off.fetch_add(1, Ordering::Relaxed);
        tracing::debug!(
            path = rel,
            ?age,
            "vault: file still changing; reading it later"
        );
        true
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
            .push_import(done.frontiers.clone(), raw);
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
            if !self.paused.contains_key(&id) {
                self.deletes
                    .insert(id, Instant::now() + self.opts.delete_grace);
            }
        }
    }

    /// Apply the deletes that are due, unless the guard holds them back.
    /// Every file whose delete is waiting counts towards one batch, since a
    /// folder emptied at once reaches the bridge as a burst of events.
    pub fn process_deletes(&mut self) {
        let now = Instant::now();
        if !self.deletes.values().any(|t| *t <= now) {
            return;
        }
        let mut gone = Vec::new();
        for (id, t) in self.deletes.clone() {
            let Some(f) = self.files.get(&id).cloned() else {
                self.deletes.remove(&id);
                continue;
            };
            if self.holds_id(&f.path, &id) {
                if t <= now {
                    self.deletes.remove(&id); // it came back, or it was moved and claimed
                }
                continue;
            }
            gone.push((id, f, t <= now));
        }
        while self
            .recent_deletes
            .front()
            .is_some_and(|t| t.elapsed() > guard::WINDOW)
        {
            self.recent_deletes.pop_front();
        }
        let recent = self.recent_deletes.len();
        let verdict = guard::decide(
            gone.len(),
            recent,
            self.files.len() + recent,
            !self.paused.is_empty(),
            self.opts.delete_guard,
        );
        if verdict == guard::Verdict::Pause {
            tracing::warn!(
                files = gone.len(),
                tracked = self.files.len(),
                "vault: many files disappeared at once; holding the deletes back until confirmed or restored"
            );
            for (id, f, _) in gone {
                self.pause(&id, f);
            }
            return;
        }
        if !self.opts.root.is_dir() {
            return; // the folder went away during this round; see Watching::check
        }
        let due: Vec<(String, OnDisk)> = gone
            .into_iter()
            .filter(|(_, _, due)| *due)
            .map(|(id, f, _)| (id, f))
            .collect();
        for (id, _) in &due {
            self.deletes.remove(id);
            self.recent_deletes.push_back(now);
        }
        self.delete_docs(&due);
    }

    /// Confirm or restore the deletes the guard held back.
    pub fn resolve_paused(&mut self, action: DeleteAction) -> usize {
        let held = std::mem::take(&mut self.paused);
        let n = held.len();
        {
            let mut view = self.paused_view.lock().unwrap();
            view.files.clear();
            view.since = None;
        }
        match action {
            DeleteAction::Confirm => {
                let all: Vec<(String, OnDisk)> = held.into_iter().collect();
                self.delete_docs(&all);
                tracing::info!(files = n, "vault: held-back deletes confirmed");
            }
            DeleteAction::Restore => {
                for id in held.keys() {
                    self.write_doc(id);
                }
                tracing::info!(
                    files = n,
                    "vault: held-back deletes undone, files written back"
                );
            }
        }
        n
    }

    /// Record deletes made on disk, as one manifest change. The version
    /// recorded for each is the one last on disk, so edits the user never
    /// saw bring the file back.
    pub fn delete_docs(&mut self, gone: &[(String, OnDisk)]) {
        let mut marks = Vec::new();
        for (id, f) in gone {
            if self.entries.get(id).is_some_and(|e| !e.deleted) {
                let doc = self.doc(id);
                let seen = doc
                    .frontiers_to_vv(&f.frontiers)
                    .unwrap_or_else(|| doc.oplog_vv());
                marks.push((id.clone(), seen));
                tracing::info!(id, path = f.path, "vault: file deleted on disk");
            }
        }
        if !marks.is_empty() {
            let msg = match gone {
                [(_, f)] => format!("delete {}", f.path),
                _ => format!("delete {} files", marks.len()),
            };
            self.edit_manifest(&msg, |m| {
                for (id, seen) in &marks {
                    manifest::set_deleted(m, id, Some(seen));
                }
            });
        }
        for (id, _) in gone {
            self.forget_disk(id);
            self.writes.remove(id);
        }
    }
}
