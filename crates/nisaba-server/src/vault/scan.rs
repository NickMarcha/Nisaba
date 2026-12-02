//! The startup scan: bring the docs in line with whatever happened to the
//! folder while the app was closed, then write out what the folder lacks.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use loro::Frontiers;
use nisaba_core::Parsed;

use super::bridge::{file_id, Bridge, OnDisk};
use super::merge::Ring;
use super::paths::key;
use super::{disk, guard};
use crate::docmodel;
use crate::storage::VaultFile;

struct Found {
    rel: String,
    raw: String,
    parsed: Parsed,
}

impl Bridge {
    /// Load what the bridge knew when it last ran.
    fn restore(&mut self, rows: BTreeMap<String, VaultFile>) {
        for (id, row) in rows {
            let doc = self.doc(&id);
            let frontiers = Frontiers::decode(&row.frontiers)
                .ok()
                .filter(|f| doc.frontiers_to_vv(f).is_some())
                .unwrap_or_else(|| doc.oplog_frontiers());
            if let Ok(old) = doc.fork_at(&frontiers) {
                let mut ring = Ring::default();
                ring.push(frontiers.clone(), &docmodel::project(&old));
                self.rings.insert(id.clone(), ring);
            }
            self.set_disk(
                &id,
                OnDisk {
                    path: row.path,
                    hash: row.hash,
                    frontiers,
                },
            );
        }
    }

    /// Which of several files with the same id keeps it: the one at the
    /// known path, then one that did not change, then the shortest path,
    /// since copies get longer names (`x copy.md`, `x (1).md`).
    fn keeper(&self, id: &str, files: &[&Found]) -> usize {
        let known = self.files.get(id);
        let manifest_path = self.entries.get(id).and_then(|e| e.path.clone());
        let at = |p: Option<&str>| p.and_then(|p| files.iter().position(|f| key(&f.rel) == key(p)));
        at(known.map(|f| f.path.as_str()))
            .or_else(|| at(manifest_path.as_deref()))
            .or_else(|| known.and_then(|k| files.iter().position(|f| disk::hash(&f.raw) == k.hash)))
            .unwrap_or_else(|| {
                (0..files.len())
                    .min_by_key(|&i| (files[i].rel.len(), &files[i].rel))
                    .unwrap_or(0)
            })
    }

    pub fn startup_scan(&mut self, rows: BTreeMap<String, VaultFile>) {
        let before: BTreeSet<String> = rows.keys().cloned().collect();
        self.restore(rows);
        let mut by_id: BTreeMap<String, Vec<Found>> = BTreeMap::new();
        let mut no_id = Vec::new();
        let mut seen = BTreeSet::new();
        for rel in disk::walk(self.root()) {
            let raw = match disk::read(self.root(), &rel) {
                Ok(Some(raw)) => raw,
                Ok(None) => continue,
                Err(e) => {
                    self.set_status(&rel, format!("could not read the file: {e}"));
                    // Unreadable is not deleted.
                    seen.extend(self.owners.get(&key(&rel)).cloned());
                    continue;
                }
            };
            let parsed = nisaba_core::parse(&raw);
            if let Some(err) = &parsed.error {
                self.set_status(&rel, format!("frontmatter could not be read: {err}"));
                seen.extend(self.owners.get(&key(&rel)).cloned());
                continue;
            }
            let found = Found { rel, raw, parsed };
            match file_id(&found.parsed) {
                Some(id) => by_id.entry(id).or_default().push(found),
                None => no_id.push(found),
            }
        }

        for (id, mut group) in by_id {
            let refs: Vec<&Found> = group.iter().collect();
            let k = self.keeper(&id, &refs);
            let keeper = group.remove(k);
            // Copies first, so the keeper's import sees the final set of files.
            for copy in group {
                self.create(
                    &copy.rel,
                    &copy.raw,
                    copy.parsed,
                    nisaba_core::new_id(),
                    false,
                );
            }
            seen.insert(id);
            self.apply_file(&keeper.rel, &keeper.raw);
        }
        for f in no_id {
            // A known file whose id line was removed is still that file.
            let owner = self.owners.get(&key(&f.rel)).cloned();
            if let Some(owner) = owner.filter(|o| !seen.contains(o)) {
                seen.insert(owner);
            }
            self.apply_file(&f.rel, &f.raw);
        }

        // Files the bridge knew before the restart that are gone: deleted
        // while closed. (Moved ones were claimed at their new path above.)
        let gone: Vec<(String, OnDisk)> = before
            .difference(&seen)
            .filter_map(|id| self.files.get(id).map(|f| (id.clone(), f.clone())))
            .collect();
        let verdict = guard::decide(gone.len(), 0, before.len(), false, self.opts.delete_guard);
        if verdict == guard::Verdict::Pause {
            tracing::warn!(
                files = gone.len(),
                tracked = before.len(),
                "vault: many files went missing while the server was stopped; holding the deletes back until confirmed or restored"
            );
            for (id, f) in gone {
                self.pause(&id, f);
            }
        } else {
            self.delete_docs(&gone);
        }

        // Everything live gets checked against its file; unchanged files are
        // not rewritten. Docs created elsewhere while closed are written here.
        let now = Instant::now();
        let live: Vec<String> = self
            .entries
            .iter()
            .filter(|(_, e)| !e.deleted)
            .map(|(id, _)| id.clone())
            .collect();
        for id in live {
            self.writes.entry(id).or_insert(now);
        }
    }
}
