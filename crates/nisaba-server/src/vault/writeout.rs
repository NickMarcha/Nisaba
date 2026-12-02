//! The write side of the bridge: docs that changed through sync become files.
//!
//! Each write projects the doc, writes it atomically to the manifest path,
//! and records the content hash (so the watcher event it causes is ignored)
//! and the version (as a base for the next external edit).

use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use std::time::Instant;

use super::bridge::{file_id, Bridge, OnDisk};
use super::disk;
use super::paths::{self, key};
use crate::docmodel;
use crate::manifest;

impl Bridge {
    /// Write the docs that are due, or all of them when forced (a flush),
    /// except retries after an I/O error. Waits while updates are unacked, so
    /// the workspace's answers (collision renames, restores) are in first.
    pub fn process_writes(&mut self, force: bool) {
        if self.outstanding > 0 {
            return;
        }
        let now = Instant::now();
        let due: Vec<String> = self
            .writes
            .iter()
            .filter(|(id, t)| **t <= now || force && !self.retry_writes.contains(*id))
            .map(|(id, _)| id.clone())
            .collect();
        for id in due {
            self.writes.remove(&id);
            self.retry_writes.remove(&id);
            self.write_doc(&id);
        }
    }

    /// True when the file at `rel` changed since the bridge last wrote or read it.
    fn unimported(&self, id: &str, rel: &str) -> bool {
        let Some(f) = self.files.get(id) else {
            return false;
        };
        matches!(disk::read(self.root(), rel), Ok(Some(raw)) if disk::hash(&raw) != f.hash)
    }

    /// Make the file for `id` match its doc and its manifest entry.
    pub fn write_doc(&mut self, id: &str) {
        if self.paused.contains_key(id) {
            if self.entries.get(id).is_some_and(|e| !e.deleted) {
                return; // held back by the delete guard: do not write it back yet
            }
            self.unpause(id); // deleted elsewhere too: nothing left to hold
        }
        // Edits on disk that the bridge has not read yet are merged first.
        if let Some(cur) = self.files.get(id).map(|f| f.path.clone()) {
            if self.unimported(id, &cur) {
                self.process_path(&cur);
                if self.unimported(id, &cur) {
                    // Still not imported: broken frontmatter. Leave the user's
                    // file alone; fixing it imports it and writes the merge.
                    return;
                }
            }
        }
        let Some(mut want) = self
            .entries
            .get(id)
            .and_then(|e| e.live_path())
            .map(str::to_string)
        else {
            return self.remove_file(id);
        };
        if let Some(safe) = paths::windows_safe(&want) {
            let msg = format!("rename {want} -> {safe}: reserved name on Windows");
            self.edit_manifest(&msg, |m| {
                manifest::set_path(m, id, &safe);
                manifest::note_renamed(m, id, "reservedName", &want);
            });
            want = safe;
        }
        if !paths::writable(&want) {
            return self.set_status(&want, format!("{id}: this path cannot be written"));
        }
        let doc = self.doc(id);
        if doc.oplog_vv().is_empty() {
            return; // an entry whose doc has not arrived yet
        }
        let content = docmodel::project(&doc);
        let hash = disk::hash(&content);
        let from = self.files.get(id).map(|f| f.path.clone());
        let Some(target) = self.free_target(id, &want, from.as_deref()) else {
            // Another doc's file is there and the manifest has both at this
            // path: a collision the workspace (or its upstream) settles.
            // Write once one of them has moved.
            self.deferred.insert(id.to_string());
            return self.retry_later(id);
        };
        want = target;
        if let Some(from) = from.filter(|f| *f != want) {
            if disk::actual_name(self.root(), &from).is_some() {
                if let Err(e) = disk::rename(self.root(), &from, &want) {
                    tracing::warn!(id, from, to = want, error = %e, "vault: move failed");
                    return self.retry_later(id);
                }
                self.wake_deferred();
            }
            if let Some(mut f) = self.files.get(id).cloned() {
                f.path = want.clone();
                self.set_disk(id, f);
            }
        }
        let same = self.files.get(id).is_some_and(|f| f.hash == hash)
            && matches!(disk::read(self.root(), &want), Ok(Some(raw)) if raw == content);
        if !same {
            if let Err(e) = disk::write_atomic(self.root(), &want, &content) {
                self.set_status(&want, format!("could not write the file: {e}"));
                return self.retry_later(id);
            }
            self.stats.files_written.fetch_add(1, Ordering::Relaxed);
        }
        self.clear_status(&want);
        let frontiers = doc.oplog_frontiers();
        self.rings
            .entry(id.to_string())
            .or_default()
            .push(frontiers.clone(), &content);
        self.set_disk(
            id,
            OnDisk {
                path: want,
                hash,
                frontiers,
            },
        );
    }

    /// Writes that waited for a path to be freed: try them now.
    fn wake_deferred(&mut self) {
        let now = Instant::now();
        for id in std::mem::take(&mut self.deferred) {
            self.retry_writes.remove(&id);
            self.writes.insert(id, now);
        }
    }

    /// `want`, or a free name next to it when another file is already there.
    /// The new name goes into the manifest. None when the file there belongs
    /// to another doc: the write waits until that file has moved.
    fn free_target(&mut self, id: &str, want: &str, from: Option<&str>) -> Option<String> {
        if !self.taken_by_other(id, want, from) {
            return Some(want.to_string());
        }
        // The file belongs to another doc of the workspace. Either the
        // manifest still puts that doc here too (a collision the workspace
        // or its upstream settles), or it is about to move or go to the
        // trash: in both cases wait for it instead of renaming this one.
        if let Some(holder) = self
            .owners
            .get(&key(want))
            .filter(|o| *o != id && self.entries.contains_key(*o))
            .cloned()
        {
            if !self.paused.contains_key(&holder) {
                self.writes.entry(holder).or_insert_with(Instant::now);
            }
            return None;
        }
        let mut taken: BTreeSet<String> = self
            .entries
            .values()
            .filter_map(|e| e.live_path())
            .map(key)
            .collect();
        let name = loop {
            let name = manifest::free_name(want, &taken);
            if !self.taken_by_other(id, &name, from) {
                break name;
            }
            taken.insert(key(&name));
        };
        let msg = format!("rename {want} -> {name}: another file is there");
        self.edit_manifest(&msg, |m| {
            manifest::set_path(m, id, &name);
            manifest::note_renamed(m, id, "collision", want);
        });
        Some(name)
    }

    /// Whether a file other than `id`'s own is at `rel`.
    fn taken_by_other(&self, id: &str, rel: &str, from: Option<&str>) -> bool {
        if disk::actual_name(self.root(), rel).is_none() {
            return false;
        }
        if from.is_some_and(|f| key(f) == key(rel)) {
            return false; // our own file, maybe in another case
        }
        if let Some(owner) = self.owners.get(&key(rel)) {
            return owner != id;
        }
        // An untracked file: ours only if it carries our id. A file whose
        // frontmatter cannot be read is someone else's.
        match disk::read(self.root(), rel) {
            Ok(Some(raw)) => file_id(&nisaba_core::parse(&raw)).as_deref() != Some(id),
            _ => true,
        }
    }

    /// The doc was deleted: move its file to `.trash`. Edits on disk that the
    /// bridge has not imported are imported first, and they undo the delete.
    fn remove_file(&mut self, id: &str) {
        let Some(f) = self.files.get(id).cloned() else {
            return;
        };
        if self.unimported(id, &f.path) {
            self.process_path(&f.path);
            if self.entries.get(id).is_some_and(|e| !e.deleted) {
                return self.write_doc(id);
            }
        }
        if disk::actual_name(self.root(), &f.path).is_some() && self.holds_id(&f.path, id) {
            if let Err(e) = disk::trash(self.root(), &f.path) {
                tracing::warn!(id, path = f.path, error = %e, "vault: could not move to trash");
                return self.retry_later(id);
            }
            tracing::info!(id, path = f.path, "vault: moved to trash");
        }
        self.forget_disk(id);
        self.wake_deferred();
    }
}
