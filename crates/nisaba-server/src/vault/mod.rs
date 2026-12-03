//! Vault mode: the desktop file bridge. Keeps a folder of Markdown files and
//! the workspace's docs in step, in both directions.
//!
//! Threads:
//!
//! - The bridge thread owns a replica of every doc and the manifest, all file
//!   state, and does every read, write, parse and projection. Paths are
//!   handled one at a time on this thread, so two writes to one file never race.
//! - The watcher thread (`notify-debouncer-full`) only sends paths to the
//!   bridge thread, which marks them dirty.
//! - A forwarding thread moves frames from the workspace actor to the bridge.
//!
//! The bridge talks to the workspace actor as a client would, so the actor
//! does no projection or file I/O in vault mode and sync never waits on the
//! disk. `import.rs` has the import side and `writeout.rs` the writes.

mod bridge;
pub mod disk;
pub mod guard;
mod import;
mod merge;
pub mod paths;
mod scan;
mod writeout;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use notify_debouncer_full::notify::RecursiveMode;
use notify_debouncer_full::{new_debouncer, DebounceEventResult};

use crate::storage::Storage;
use crate::workspace::{self, Out};
use bridge::Bridge;

#[derive(Clone, Debug)]
pub struct Options {
    /// The vault folder.
    pub root: PathBuf,
    /// The workspace database, for the bridge's own table.
    pub db: PathBuf,
    pub busy_timeout: Duration,
    /// How long the watcher waits for a burst of events to end.
    pub watch_debounce: Duration,
    /// Extra wait after a watcher event before reading the file.
    pub coalesce: Duration,
    /// Wait this long after a doc changes before writing its file.
    pub write_debounce: Duration,
    /// Wait this long after a file disappears before deleting its doc, for
    /// renames that arrive as a remove and a create.
    pub delete_grace: Duration,
    /// When disk deletes count as a mass delete and are held back.
    pub delete_guard: guard::Limits,
    /// Import a file only once it has not been modified for this long. A
    /// program that writes in place truncates the file first; read in
    /// between, it looks emptied or cut short. A known file that has lost its
    /// id (empty, or cut inside the frontmatter) waits ten times as long.
    pub settle: Duration,
}

/// Counters for tests and logs.
#[derive(Default, Debug)]
pub struct Stats {
    /// Updates the bridge sent to the workspace.
    pub updates_sent: AtomicU64,
    /// Loro ops in those updates (one per character inserted or deleted, one per map write).
    pub ops_sent: AtomicU64,
    /// External edits that changed a doc.
    pub imports: AtomicU64,
    pub files_written: AtomicU64,
    /// Reads put off because the file had just been modified.
    pub reads_put_off: AtomicU64,
}

impl Stats {
    pub fn updates(&self) -> u64 {
        self.updates_sent.load(Ordering::Relaxed)
    }
    pub fn ops(&self) -> u64 {
        self.ops_sent.load(Ordering::Relaxed)
    }
    pub fn written(&self) -> u64 {
        self.files_written.load(Ordering::Relaxed)
    }
    pub fn put_off(&self) -> u64 {
        self.reads_put_off.load(Ordering::Relaxed)
    }
}

/// Files the bridge could not import: path -> why.
pub type Status = Arc<Mutex<BTreeMap<String, String>>>;

/// Deletes held back by the mass-delete guard, as the status route shows them.
#[derive(Default, Debug)]
pub struct PausedView {
    /// When the first of them was held back.
    pub since: Option<String>,
    /// id -> path
    pub files: BTreeMap<String, String>,
}

impl PausedView {
    pub fn add(&mut self, id: &str, path: &str, now: String) {
        if self.files.is_empty() {
            self.since = Some(now);
        }
        self.files.insert(id.to_string(), path.to_string());
    }

    pub fn remove(&mut self, id: &str) {
        self.files.remove(id);
        if self.files.is_empty() {
            self.since = None;
        }
    }

    pub fn json(&self) -> serde_json::Value {
        let mut paths: Vec<&String> = self.files.values().collect();
        paths.sort();
        serde_json::json!({
            "count": self.files.len(),
            "since": self.since,
            "files": paths,
        })
    }
}

pub type Paused = Arc<Mutex<PausedView>>;

/// What to do with deletes the guard held back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DeleteAction {
    /// Apply them: the files were meant to go.
    Confirm,
    /// Write the files back from their docs.
    Restore,
}

enum Ev {
    Frame(Bytes),
    Closed,
    Fs(Vec<PathBuf>),
    /// The watcher lost events: look at everything.
    Rescan,
    Flush(mpsc::Sender<()>),
    Deletes(DeleteAction, mpsc::Sender<usize>),
    Stop,
}

pub struct Handle {
    pub root: PathBuf,
    pub stats: Arc<Stats>,
    pub status: Status,
    pub paused: Paused,
    /// True while the vault folder is gone (an unplugged drive, an unmounted
    /// share). The bridge then reads, writes and deletes nothing.
    pub missing: Arc<AtomicBool>,
    tx: mpsc::Sender<Ev>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Handle {
    /// Handle everything pending now (dirty paths, writes) and wait until the
    /// workspace has acked every update. Retries scheduled for locked files
    /// are not waited for. Blocks.
    pub fn flush(&self) {
        let (tx, rx) = mpsc::channel();
        if self.tx.send(Ev::Flush(tx)).is_ok() {
            let _ = rx.recv();
        }
    }

    /// Write what is pending and stop. Blocks.
    pub fn stop(&self) {
        let _ = self.tx.send(Ev::Stop);
        if let Some(t) = self.thread.lock().unwrap().take() {
            let _ = t.join();
        }
    }

    /// Confirm or restore the deletes the guard held back. Returns how many
    /// files that was, once it is done. Blocks.
    pub fn resolve_deletes(&self, action: DeleteAction) -> Option<usize> {
        let (tx, rx) = mpsc::channel();
        self.tx.send(Ev::Deletes(action, tx)).ok()?;
        rx.recv().ok()
    }

    /// True while the vault folder cannot be found.
    pub fn is_missing(&self) -> bool {
        self.missing.load(Ordering::Relaxed)
    }

    /// `{vault, missing, errors: {path: message}, paused_deletes: {count, since, files}}`
    /// for `GET /api/vault/status`.
    pub fn status_json(&self) -> serde_json::Value {
        serde_json::json!({
            "vault": self.root.display().to_string(),
            "missing": self.is_missing(),
            "errors": *self.status.lock().unwrap(),
            "paused_deletes": self.paused.lock().unwrap().json(),
        })
    }
}

/// Meta key holding the vault folder the bridge state belongs to.
const META_VAULT_DIR: &str = "vault_dir";

/// Attach the vault folder to a running workspace: sync the replica, run the
/// startup scan, start watching. Returns once the folder and the workspace
/// agree. Blocks.
pub fn start(mut opts: Options, ws: Arc<workspace::Handle>) -> Result<Handle, String> {
    opts.root = std::path::absolute(&opts.root).map_err(|e| e.to_string())?;
    let storage = Storage::open(&opts.db, opts.busy_timeout).map_err(|e| e.to_string())?;
    // Rebuilt from the files on the next start if lost, so no fsync per write.
    storage.relax_durability().map_err(|e| e.to_string())?;
    if !opts.root.is_dir() {
        if !storage.vault_files().map_err(|e| e.to_string())?.is_empty() {
            // An unmounted drive must not turn into a delete of every note.
            return Err(format!("vault folder {} is missing", opts.root.display()));
        }
        std::fs::create_dir_all(&opts.root).map_err(|e| e.to_string())?;
    }
    opts.root = disk::canonical_root(&opts.root).map_err(|e| e.to_string())?;
    let root_str = opts.root.display().to_string();
    if storage.meta(META_VAULT_DIR).map_err(|e| e.to_string())? != Some(root_str.clone()) {
        // Another folder (or the first one): nothing in it was written by
        // this workspace, so no missing file may count as deleted.
        storage.clear_vault_files().map_err(|e| e.to_string())?;
        storage
            .set_meta(META_VAULT_DIR, &root_str)
            .map_err(|e| e.to_string())?;
    }
    let rows = storage.vault_files().map_err(|e| e.to_string())?;

    let (tx, rx) = mpsc::channel();
    let (out, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<Out>();
    let fwd = tx.clone();
    std::thread::Builder::new()
        .name("vault-frames".into())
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

    let stats = Arc::new(Stats::default());
    let status: Status = Arc::default();
    let paused: Paused = Arc::default();
    let missing: Arc<AtomicBool> = Arc::default();
    let missing_flag = missing.clone();
    let mut b = Bridge::new(
        opts.clone(),
        ws,
        out,
        storage,
        status.clone(),
        paused.clone(),
        stats.clone(),
    );
    if !b.hello(Vec::new()) {
        return Err("the workspace is not running".into());
    }
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
    let watch_tx = tx.clone();
    let watch_tx_again = tx.clone();
    let thread = std::thread::Builder::new()
        .name("vault-bridge".into())
        .spawn(move || {
            if let Err(e) = wait_for_sync(&mut b, &rx) {
                let _ = ready_tx.send(Err(e));
                return;
            }
            // Watch before scanning, so nothing that changes during the scan is missed.
            let watcher = match watch(&b.opts, watch_tx) {
                Ok(w) => w,
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
            };
            b.startup_scan(rows);
            let watching = Watching {
                watcher: Some(watcher),
                tx: watch_tx_again,
                missing: missing_flag,
            };
            let (done_tx, done_rx) = mpsc::channel();
            std::thread::spawn(move || {
                let ok = done_rx.recv().is_ok();
                let _ = ready_tx.send(if ok {
                    Ok(())
                } else {
                    Err("the vault bridge stopped during the startup scan".into())
                });
            });
            run(b, rx, vec![done_tx], watching);
        })
        .map_err(|e| e.to_string())?;
    match ready_rx.recv() {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(e),
        Err(_) => return Err("the vault bridge stopped during start".into()),
    }
    tracing::info!(vault = %root_str, "vault bridge running");
    Ok(Handle {
        root: opts.root,
        stats,
        status,
        paused,
        missing,
        tx,
        thread: Mutex::new(Some(thread)),
    })
}

fn wait_for_sync(b: &mut Bridge, rx: &mpsc::Receiver<Ev>) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok(Ev::Frame(f)) => {
                if b.on_frame(&f) {
                    return Ok(());
                }
            }
            Ok(Ev::Closed) | Ok(Ev::Stop) => return Err("the workspace closed the bridge".into()),
            Ok(_) => {}
            Err(_) => return Err("no reply from the workspace".into()),
        }
    }
}

type Watcher = notify_debouncer_full::Debouncer<
    notify_debouncer_full::notify::RecommendedWatcher,
    notify_debouncer_full::RecommendedCache,
>;

/// The watcher, and what is needed to start it again after the vault folder
/// was gone: a watch on a removed folder does not come back by itself.
struct Watching {
    watcher: Option<Watcher>,
    tx: mpsc::Sender<Ev>,
    missing: Arc<AtomicBool>,
}

impl Watching {
    /// Whether the vault folder is there. Notices when it goes away and when
    /// it comes back; on return, watches it again and rereads everything.
    fn check(&mut self, b: &mut Bridge) -> bool {
        let present = b.opts.root.is_dir();
        let was_missing = self.missing.load(Ordering::Relaxed);
        if !present && !was_missing {
            tracing::warn!(vault = %b.opts.root.display(), "vault: the folder is gone; nothing is read, written or deleted until it is back");
            self.missing.store(true, Ordering::Relaxed);
            self.watcher = None;
        } else if present && was_missing {
            match watch(&b.opts, self.tx.clone()) {
                Ok(w) => {
                    tracing::info!(vault = %b.opts.root.display(), "vault: the folder is back");
                    self.watcher = Some(w);
                    self.missing.store(false, Ordering::Relaxed);
                    b.mark_all_dirty();
                }
                // Mounted but not readable yet; try again on the next round.
                Err(e) => {
                    tracing::warn!(error = %e, "vault: the folder is back but cannot be watched yet");
                    return false;
                }
            }
        }
        present
    }
}

fn watch(opts: &Options, tx: mpsc::Sender<Ev>) -> Result<Watcher, String> {
    let mut debouncer = new_debouncer(
        opts.watch_debounce,
        None,
        move |result: DebounceEventResult| {
            let ev = match result {
                Ok(events) => {
                    if events.iter().any(|e| e.need_rescan()) {
                        Ev::Rescan
                    } else {
                        Ev::Fs(events.into_iter().flat_map(|e| e.event.paths).collect())
                    }
                }
                Err(errors) => {
                    tracing::warn!(?errors, "vault: watcher error; rescanning");
                    Ev::Rescan
                }
            };
            let _ = tx.send(ev);
        },
    )
    .map_err(|e| format!("could not watch the vault: {e}"))?;
    debouncer
        .watch(&opts.root, RecursiveMode::Recursive)
        .map_err(|e| format!("could not watch the vault: {e}"))?;
    Ok(debouncer)
}

/// The event loop. Replies to `flushes` once nothing is pending.
fn run(
    mut b: Bridge,
    rx: mpsc::Receiver<Ev>,
    mut flushes: Vec<mpsc::Sender<()>>,
    mut watching: Watching,
) {
    let mut stopping = false;
    // Rounds spent on a flush or stop, so a file that cannot be written
    // (retried every round) does not hold it up for ever.
    let mut forced_rounds = 0;
    loop {
        let force = !flushes.is_empty() || stopping;
        let wait = if force && b.outstanding > 0 {
            Duration::from_secs(5) // waiting for acks
        } else if force {
            b.forced_wait()
        } else if watching.missing.load(Ordering::Relaxed) {
            Duration::from_millis(500) // look for the folder twice a second
        } else {
            b.next_due()
                .map(|t| t.saturating_duration_since(Instant::now()))
                .unwrap_or(Duration::from_secs(1))
                .min(Duration::from_secs(1))
        };
        let first = match rx.recv_timeout(wait) {
            Ok(ev) => Some(ev),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if force && b.outstanding > 0 {
                    tracing::warn!(
                        outstanding = b.outstanding,
                        "vault: no ack from the workspace"
                    );
                    b.outstanding = 0;
                }
                None
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        for ev in first
            .into_iter()
            .chain(std::iter::from_fn(|| rx.try_recv().ok()))
        {
            match ev {
                Ev::Frame(f) => {
                    b.on_frame(&f);
                }
                Ev::Fs(paths) => b.mark_dirty(paths),
                Ev::Rescan => b.mark_all_dirty(),
                Ev::Flush(reply) => flushes.push(reply),
                Ev::Deletes(action, reply) => {
                    let n = b.resolve_paused(action);
                    b.record();
                    let _ = reply.send(n);
                }
                Ev::Stop => stopping = true,
                Ev::Closed => {
                    b.record();
                    return;
                }
            }
        }
        let force = !flushes.is_empty() || stopping;
        // A folder that is gone reads as every file deleted, and writing
        // would recreate it on the wrong disk. Wait for it instead; edits
        // from other devices are written once it is back.
        let present = watching.check(&mut b);
        if present {
            b.process_dirty(force);
            b.process_deletes();
            b.process_writes(force);
        }
        b.record();
        forced_rounds = if force { forced_rounds + 1 } else { 0 };
        if !present || b.idle() || forced_rounds > 100 {
            for reply in flushes.drain(..) {
                let _ = reply.send(());
            }
            if stopping {
                break;
            }
        }
    }
    b.record();
    b.leave();
}
