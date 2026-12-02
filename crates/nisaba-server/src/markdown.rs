//! The Markdown copy: `<workspace>/markdown/<path>` for every live file.
//!
//! The workspace actor decides what each file should contain and where it
//! should be (debounced), and sends that here. This thread only touches the
//! disk, so slow file systems never hold up sync. Files are written to a temp
//! file and renamed into place. A file whose doc was deleted moves to
//! `.trash/<path>`. The server never reads these files back.
//!
//! Where each id was last written is kept in the `md_files` table, so renames
//! and deletes after a restart still find the old file.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use crate::storage::Storage;

pub const TRASH: &str = ".trash";

pub enum Job {
    Put {
        id: String,
        path: String,
        content: String,
        seq: i64,
    },
    Remove {
        id: String,
    },
    /// Reply once every earlier job is done.
    Flush(mpsc::Sender<()>),
}

pub struct Writer {
    tx: mpsc::Sender<Job>,
    thread: Option<JoinHandle<()>>,
}

impl Writer {
    pub fn spawn(root: PathBuf, db: &Path, busy: Duration) -> rusqlite::Result<Writer> {
        let storage = Storage::open(db, busy)?;
        // md_files is rebuilt by the catch-up at start, so it needs no fsync.
        storage.relax_durability()?;
        let files: HashMap<String, String> = storage
            .md_files()?
            .into_iter()
            .map(|(id, (path, _))| (id, path))
            .collect();
        let owners = files
            .iter()
            .map(|(id, p)| (p.to_lowercase(), id.clone()))
            .collect();
        let (tx, rx) = mpsc::channel();
        let mut state = State {
            root,
            storage,
            files,
            owners,
            hashes: HashMap::new(),
            unrecorded: HashMap::new(),
        };
        let thread = std::thread::Builder::new()
            .name("markdown-writer".into())
            .spawn(move || {
                // Take whatever is queued, do the file work, then record the
                // new paths in one short transaction. The write lock is never
                // held during file I/O, so the actor is not kept waiting.
                while let Ok(first) = rx.recv() {
                    let mut done = Vec::new();
                    for job in std::iter::once(first).chain(rx.try_iter()) {
                        match job {
                            Job::Flush(reply) => done.push(reply),
                            job => state.run(job),
                        }
                    }
                    state.record();
                    for reply in done {
                        let _ = reply.send(());
                    }
                }
            })
            .expect("spawn markdown writer");
        Ok(Writer {
            tx,
            thread: Some(thread),
        })
    }

    pub fn send(&self, job: Job) {
        let _ = self.tx.send(job);
    }

    /// Wait until every job sent so far is on disk.
    pub fn flush(&self) {
        let (tx, rx) = mpsc::channel();
        self.send(Job::Flush(tx));
        let _ = rx.recv();
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        // Closing the channel ends the thread after the queued jobs.
        let (tx, _) = mpsc::channel();
        drop(std::mem::replace(&mut self.tx, tx));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct State {
    root: PathBuf,
    storage: Storage,
    /// id -> path last written
    files: HashMap<String, String>,
    /// lower-cased path -> id that owns it on disk
    owners: HashMap<String, String>,
    /// id -> hash of the content last written, to skip identical rewrites
    hashes: HashMap<String, u64>,
    /// `md_files` changes not yet written: id -> Some((path, seq)) or None for removed.
    unrecorded: HashMap<String, Option<(String, i64)>>,
}

/// A manifest path as a path under the Markdown folder, or None if it could
/// escape the folder or land in the trash. Manifest paths come from clients,
/// so they are not trusted.
pub fn safe_path(path: &str) -> Option<PathBuf> {
    if path.is_empty() || path.len() > 1024 {
        return None;
    }
    let mut out = PathBuf::new();
    for (i, part) in path.split('/').enumerate() {
        let bad_char =
            |c: char| c.is_control() || matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|');
        if part.is_empty() || part == "." || part == ".." || part.chars().any(bad_char) {
            return None;
        }
        if i == 0 && part.eq_ignore_ascii_case(TRASH) {
            return None;
        }
        out.push(part);
    }
    if out.components().all(|c| matches!(c, Component::Normal(_))) {
        Some(out)
    } else {
        None
    }
}

fn hash(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

impl State {
    fn run(&mut self, job: Job) {
        match job {
            Job::Put {
                id,
                path,
                content,
                seq,
            } => {
                if let Err(e) = self.put(&id, &path, &content, seq) {
                    tracing::warn!(id, path, error = %e, "markdown copy: write failed");
                }
            }
            Job::Remove { id } => {
                if let Err(e) = self.remove(&id) {
                    tracing::warn!(id, error = %e, "markdown copy: remove failed");
                }
            }
            Job::Flush(done) => {
                let _ = done.send(());
            }
        }
    }

    fn put(&mut self, id: &str, path: &str, content: &str, seq: i64) -> std::io::Result<()> {
        let Some(rel) = safe_path(path) else {
            tracing::warn!(id, path, "markdown copy: unsafe path skipped");
            return Ok(());
        };
        let old = self.files.get(id).cloned();
        let h = hash(content);
        if old.as_deref() == Some(path) && self.hashes.get(id) == Some(&h) {
            return Ok(());
        }
        let target = self.root.join(&rel);
        write_atomic(&target, content.as_bytes())?;
        self.owners.insert(path.to_lowercase(), id.to_string());
        if let Some(old) = old.filter(|o| o != path) {
            // Only remove the old file if no other id has moved onto it.
            if self.owners.get(&old.to_lowercase()).map(String::as_str) == Some(id) {
                self.owners.remove(&old.to_lowercase());
                if let Some(old_rel) = safe_path(&old) {
                    let _ = std::fs::remove_file(self.root.join(&old_rel));
                    self.prune_dirs(&old_rel);
                }
            }
        }
        self.files.insert(id.to_string(), path.to_string());
        self.hashes.insert(id.to_string(), h);
        self.unrecorded
            .insert(id.to_string(), Some((path.to_string(), seq)));
        Ok(())
    }

    fn remove(&mut self, id: &str) -> std::io::Result<()> {
        let Some(old) = self.files.remove(id) else {
            return Ok(());
        };
        self.hashes.remove(id);
        self.unrecorded.insert(id.to_string(), None);
        if self.owners.get(&old.to_lowercase()).map(String::as_str) != Some(id) {
            return Ok(());
        }
        self.owners.remove(&old.to_lowercase());
        let Some(rel) = safe_path(&old) else {
            return Ok(());
        };
        let from = self.root.join(&rel);
        if !from.exists() {
            return Ok(());
        }
        let to = self.root.join(TRASH).join(&rel);
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let _ = std::fs::remove_file(&to);
        std::fs::rename(&from, &to)?;
        self.prune_dirs(&rel);
        Ok(())
    }

    fn record(&mut self) {
        if self.unrecorded.is_empty() {
            return;
        }
        let result = (|| {
            self.storage.begin()?;
            for (id, rec) in &self.unrecorded {
                match rec {
                    Some((path, seq)) => self.storage.set_md_file(id, path, *seq)?,
                    None => self.storage.remove_md_file(id)?,
                }
            }
            self.storage.commit()
        })();
        match result {
            Ok(()) => self.unrecorded.clear(),
            // Kept for the next batch. Lost only if the server stops first,
            // and then the catch-up at start rewrites those files.
            Err(e) => {
                self.storage.rollback();
                tracing::warn!(error = %e, "markdown copy: could not record paths");
            }
        }
    }

    /// Remove directories left empty by a move or delete, up to the root.
    fn prune_dirs(&self, rel: &Path) {
        let mut dir = rel.parent();
        while let Some(d) = dir.filter(|d| !d.as_os_str().is_empty()) {
            if std::fs::remove_dir(self.root.join(d)).is_err() {
                break;
            }
            dir = d.parent();
        }
    }
}

fn write_atomic(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = target.parent().expect("target is under the markdown root");
    std::fs::create_dir_all(dir)?;
    let name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let tmp = dir.join(format!(".{name}.nisaba-tmp"));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, target)
}

#[cfg(test)]
mod tests {
    use super::safe_path;

    #[test]
    fn paths() {
        assert!(safe_path("a.md").is_some());
        assert!(safe_path("notes/sub/a (2).md").is_some());
        for bad in [
            "",
            "/a.md",
            "../a.md",
            "a/../../b.md",
            "a//b.md",
            "C:/x.md",
            "a\\b.md",
            ".trash/a.md",
            "./a.md",
        ] {
            assert!(safe_path(bad).is_none(), "{bad}");
        }
    }
}
