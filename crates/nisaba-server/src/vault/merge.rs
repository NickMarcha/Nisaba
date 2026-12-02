//! Turning files into doc changes: deterministic creation, and importing an
//! external edit against the version the editor most likely started from.

use std::collections::{HashMap, VecDeque};

use loro::{CommitOptions, ExportMode, Frontiers, LoroDoc};
use nisaba_core::Props;
use sha2::{Digest, Sha256};

use crate::docmodel;

/// How many written versions the bridge keeps per doc to pick a base from.
pub const RING_LEN: usize = 16;

/// Origin of the bridge's own commits, for local event listeners.
pub const ORIGIN: &str = "vault";

/// A version of a doc that was on disk: its frontiers and its lines.
struct Version {
    frontiers: Frontiers,
    lines: Vec<String>,
    /// For a version read from disk (not written by the bridge): the file
    /// as read, to tell a read that was cut short.
    read: Option<String>,
}

fn lines(content: &str) -> Vec<String> {
    nisaba_core::normalize_newlines(content)
        .split('\n')
        .map(str::to_string)
        .collect()
}

/// Lines `content` shares with `version`, each line of `version` counted once.
fn score(version: &[String], content: &[String]) -> usize {
    let mut pool: HashMap<&str, usize> = HashMap::new();
    for l in version {
        *pool.entry(l).or_default() += 1;
    }
    content
        .iter()
        .filter(|l| match pool.get_mut(l.as_str()) {
            Some(n) if *n > 0 => {
                *n -= 1;
                true
            }
            _ => false,
        })
        .count()
}

/// The last [`RING_LEN`] versions of one doc that the bridge wrote to disk
/// or imported from it, oldest first.
#[derive(Default)]
pub struct Ring(VecDeque<Version>);

impl Ring {
    /// A version the bridge wrote.
    pub fn push(&mut self, frontiers: Frontiers, content: &str) {
        self.add(frontiers, content, None);
    }

    /// A version the bridge read from disk and imported.
    pub fn push_import(&mut self, frontiers: Frontiers, raw: &str) {
        self.add(frontiers, raw, Some(raw.to_string()));
    }

    fn add(&mut self, frontiers: Frontiers, content: &str, read: Option<String>) {
        if let Some(v) = self.0.back_mut().filter(|v| v.frontiers == frontiers) {
            if read.is_some() {
                v.read = read;
            }
            return;
        }
        self.0.push_back(Version {
            frontiers,
            lines: lines(content),
            read,
        });
        if self.0.len() > RING_LEN {
            self.0.pop_front();
        }
    }

    /// The version an external writer most likely started from: the one
    /// sharing the most lines with the new file, newest on a tie. An agent
    /// that read the file, worked, then wrote leaves the lines it did not
    /// touch as it read them, even if the bridge rewrote the file meanwhile.
    ///
    /// `latest` is the doc's current state. It was never on disk, so it is
    /// picked only when it matches strictly better than every version that
    /// was, or when there is none. That covers a crash between writing a
    /// file and recording the write.
    ///
    /// One exception comes first: when the newest version read from disk
    /// (the bridge may have written since) is the start of the new file, that read caught the file
    /// half-written (a program writing in place truncates, then writes). The
    /// import of the short read removed the rest of the file; applying the
    /// new file on top of it puts the rest back. Any other base would leave
    /// those lines deleted, since the new file does not change them.
    pub fn likely_base(&self, content: &str, latest: (&Frontiers, &str)) -> Frontiers {
        // The newest read, past the bridge's own writes since (it writes the
        // short read back in the normalised layout).
        if let Some((v, read)) = self
            .0
            .iter()
            .rev()
            .find_map(|v| v.read.as_ref().map(|r| (v, r)))
        {
            if read.len() < content.len() && content.starts_with(read.as_str()) {
                return v.frontiers.clone();
            }
        }
        let new = lines(content);
        let mut best: Option<(usize, &Frontiers)> = None;
        for v in self.0.iter().rev() {
            let s = score(&v.lines, &new);
            if best.is_none_or(|(b, _)| s > b) {
                best = Some((s, &v.frontiers));
            }
        }
        match best {
            Some((s, f)) if s >= score(&lines(latest.1), &new) => f.clone(),
            _ => latest.0.clone(),
        }
    }
}

/// A fresh random peer id, as `LoroDoc::new` picks one.
pub fn random_peer() -> u64 {
    LoroDoc::new().peer_id()
}

/// Peer id for creating `id` from `content`: the same on every device.
fn seed_peer(id: &str, content: &str) -> u64 {
    let mut h = Sha256::new();
    h.update(id.as_bytes());
    h.update(b"\n");
    h.update(nisaba_core::normalize_newlines(content).as_bytes());
    let d = h.finalize();
    // Below u64::MAX, which Loro reserves.
    u64::from_be_bytes(d[..8].try_into().expect("8 bytes")) >> 1
}

fn now_secs() -> i64 {
    crate::storage::now_ms() / 1000
}

/// Create the doc for a file. Two devices that create a doc for the same id
/// from the same content produce the same change (same peer, timestamp 0,
/// fixed message), which Loro merges into one instead of doubling the body.
/// Later edits use a random peer again.
pub fn seed(id: &str, props: &Props, body: &str, content: &str) -> LoroDoc {
    let doc = LoroDoc::new();
    doc.set_peer_id(seed_peer(id, content))
        .expect("a fresh doc takes any peer id");
    docmodel::apply_parsed(&doc, props, body);
    doc.commit_with(CommitOptions::new().commit_msg("seed").timestamp(0));
    doc.set_peer_id(random_peer())
        .expect("a doc without pending ops takes a new peer id");
    doc
}

/// What an import did.
pub struct Imported {
    /// The update to send, None when the file matched the base.
    pub update: Option<Vec<u8>>,
    /// The version that equals the file.
    pub frontiers: Frontiers,
}

fn commit(doc: &LoroDoc, msg: &str) {
    doc.commit_with(
        CommitOptions::new()
            .commit_msg(msg)
            .origin(ORIGIN)
            .timestamp(now_secs()),
    );
}

/// Apply a file to `doc` as an edit made on top of `base`. When `base` is
/// older than the doc, the edit is made on a fork at `base` and merged, so
/// changes that reached the doc after `base` are kept rather than reverted.
pub fn import(doc: &LoroDoc, base: &Frontiers, props: &Props, body: &str, msg: &str) -> Imported {
    let current = doc.oplog_frontiers();
    let fork = if *base == current {
        None
    } else {
        doc.fork_at(base).ok()
    };
    let Some(fork) = fork else {
        let vv0 = doc.oplog_vv();
        docmodel::apply_parsed(doc, props, body);
        commit(doc, msg);
        let update = (doc.oplog_vv() != vv0)
            .then(|| doc.export(ExportMode::updates(&vv0)).ok())
            .flatten();
        return Imported {
            update,
            frontiers: doc.oplog_frontiers(),
        };
    };
    // Never share a peer with the main doc, which may have ops past `base`.
    let _ = fork.set_peer_id(random_peer());
    let vv0 = fork.oplog_vv();
    docmodel::apply_parsed(&fork, props, body);
    commit(&fork, msg);
    if fork.oplog_vv() == vv0 {
        return Imported {
            update: None,
            frontiers: base.clone(),
        };
    }
    let update = fork.export(ExportMode::updates(&vv0)).ok();
    if let Some(bytes) = &update {
        if let Err(e) = doc.import(bytes) {
            tracing::error!(error = %e, "vault: a fork's own update did not import");
        }
    }
    Imported {
        update,
        frontiers: fork.oplog_frontiers(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(md: &str) -> nisaba_core::Parsed {
        let p = nisaba_core::parse(md);
        assert!(p.error.is_none());
        p
    }

    #[test]
    fn reimporting_the_projection_makes_no_ops() {
        let md = "---\nid: x1\nstatus: draft\ntags:\n  - a\n  - b\n---\n# T\r\n\r\nbody\r\n";
        let p = parsed(md);
        let doc = seed("x1", &p.props, &p.body, md);
        let projected = docmodel::project(&doc);
        let vv = doc.oplog_vv();
        let q = parsed(&projected);
        let r = import(&doc, &doc.oplog_frontiers(), &q.props, &q.body, "x");
        assert!(r.update.is_none());
        assert_eq!(doc.oplog_vv(), vv);
    }

    #[test]
    fn same_file_seeds_the_same_doc() {
        let md = "---\nid: g1\n---\nhello\n";
        let p = parsed(md);
        let a = seed("g1", &p.props, &p.body, md);
        let b = seed("g1", &p.props, &p.body, md);
        a.import(&b.export(ExportMode::all_updates()).unwrap())
            .unwrap();
        assert_eq!(a.get_text("body").to_string(), "hello\n");
    }

    /// A read that caught a file half-written was imported; the full file
    /// that follows must bring back every line the short read removed.
    #[test]
    fn full_file_after_a_short_read_restores_the_rest() {
        let md = "# Notes

line a
line b
line c
";
        let p = parsed(md);
        let doc = seed("m", &p.props, &p.body, md);
        let mut ring = Ring::default();
        ring.push(doc.oplog_frontiers(), &docmodel::project(&doc));
        let full = "# Notes

line a
line b, edited
line c
line d
";
        let short = &full[..full.find("line b").unwrap() + 3];
        for raw in [short, full] {
            let latest = docmodel::project(&doc);
            let base = ring.likely_base(raw, (&doc.oplog_frontiers(), &latest));
            let q = parsed(raw);
            let done = import(&doc, &base, &q.props, &q.body, "external edit");
            ring.push_import(done.frontiers, raw);
        }
        assert_eq!(doc.get_text("body").to_string(), full);
    }

    #[test]
    fn edit_against_an_old_base_keeps_later_typing() {
        let md = "# Meeting notes\n\nline a\n";
        let p = parsed(md);
        let doc = seed("m", &p.props, &p.body, md);
        let mut ring = Ring::default();
        ring.push(doc.oplog_frontiers(), &docmodel::project(&doc));
        // Someone types at the start of line 1 after the file was written.
        doc.get_text("body").insert(0, "TYPED").unwrap();
        doc.commit();
        // An agent writes the old file plus a line.
        let agent = "# Meeting notes\n\nline a\nagent line\n";
        let latest = docmodel::project(&doc);
        let base = ring.likely_base(agent, (&doc.oplog_frontiers(), &latest));
        let q = parsed(agent);
        import(&doc, &base, &q.props, &q.body, "external edit");
        assert_eq!(
            doc.get_text("body").to_string(),
            "TYPED# Meeting notes\n\nline a\nagent line\n"
        );
    }
}
