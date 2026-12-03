//! One SQLite file per workspace: the update log, per-doc snapshots, the
//! bookkeeping for conflict copies, the Markdown copy and the vault bridge,
//! and the tokens agents use for `/mcp`.
//!
//! Every row of `updates` is one Loro update for one doc, numbered by a global
//! `seq`. `AUTOINCREMENT` keeps seqs from being reused after compaction
//! deletes the newest rows, since clients use the last seq they saw as a
//! watermark. A doc's state is its snapshot (if any) plus its rows after
//! `upto_seq`.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use loro::{ExportMode, LoroDoc};
use rusqlite::{params, Connection, OptionalExtension};

pub const SCHEMA_VERSION: i64 = 1;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS updates (
    seq         INTEGER PRIMARY KEY AUTOINCREMENT,
    doc_id      TEXT NOT NULL,
    bytes       BLOB NOT NULL,
    peer        TEXT NOT NULL,
    author      TEXT NOT NULL,
    received_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS updates_doc ON updates (doc_id, seq);
CREATE TABLE IF NOT EXISTS snapshots (
    doc_id   TEXT PRIMARY KEY,
    upto_seq INTEGER NOT NULL,
    bytes    BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS diverted (
    doc_id  TEXT NOT NULL,
    peer    TEXT NOT NULL,
    copy_id TEXT NOT NULL,
    PRIMARY KEY (doc_id, peer)
);
CREATE TABLE IF NOT EXISTS md_files (
    doc_id TEXT PRIMARY KEY,
    path   TEXT NOT NULL,
    seq    INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS upstream_dirty (
    doc_id TEXT PRIMARY KEY,
    seq    INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS vault_files (
    doc_id    TEXT PRIMARY KEY,
    path      TEXT NOT NULL,
    hash      TEXT NOT NULL,
    frontiers BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS agent_tokens (
    id           TEXT PRIMARY KEY,
    name         TEXT NOT NULL,
    hash         TEXT NOT NULL UNIQUE,
    access       TEXT NOT NULL,
    folder       TEXT,
    created_at   INTEGER NOT NULL,
    last_used_at INTEGER
);
";

pub type Result<T> = rusqlite::Result<T>;

pub struct Storage {
    conn: Connection,
}

/// What a client that has seen everything up to some seq is missing for one doc.
#[derive(Default)]
pub struct Missing {
    /// The stored snapshot, when compaction folded rows the client lacks into it.
    pub snapshot: Option<Vec<u8>>,
    pub rows: Vec<Vec<u8>>,
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl Storage {
    pub fn open(path: &Path, busy_timeout: Duration) -> Result<Storage> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(busy_timeout)?;
        // WAL so readers (backups, tests) never block the writer. FULL so an
        // acked update survives power loss, not only a process crash.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        conn.execute_batch(SCHEMA)?;
        let version: Option<i64> = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'schema_version'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .and_then(|v| v.parse().ok());
        match version {
            None => {
                conn.execute(
                    "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)",
                    [SCHEMA_VERSION.to_string()],
                )?;
            }
            Some(SCHEMA_VERSION) => {}
            Some(other) => {
                return Err(rusqlite::Error::InvalidParameterName(format!(
                    "workspace.db has schema version {other}, this server knows {SCHEMA_VERSION}"
                )))
            }
        }
        Ok(Storage { conn })
    }

    /// For connections whose writes can be rebuilt, such as `md_files`:
    /// skip the fsync on each commit.
    pub fn relax_durability(&self) -> Result<()> {
        self.conn.pragma_update(None, "synchronous", "NORMAL")
    }

    pub fn begin(&self) -> Result<()> {
        self.conn.execute_batch("BEGIN IMMEDIATE")
    }

    pub fn commit(&self) -> Result<()> {
        self.conn.execute_batch("COMMIT")
    }

    pub fn rollback(&self) {
        let _ = self.conn.execute_batch("ROLLBACK");
    }

    /// Append one update row and return its seq.
    pub fn append(&self, doc_id: &str, bytes: &[u8], peer: &str, author: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO updates (doc_id, bytes, peer, author, received_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![doc_id, bytes, peer, author, now_ms()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Highest seq ever handed out, including rows since compacted away.
    pub fn head_seq(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row(
                "SELECT seq FROM sqlite_sequence WHERE name = 'updates'",
                [],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0))
    }

    /// Rebuild a doc from its snapshot and later rows. Returns an empty doc for an unknown id.
    pub fn load_doc(&self, doc_id: &str) -> Result<LoroDoc> {
        let doc = LoroDoc::new();
        let snapshot: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT bytes FROM snapshots WHERE doc_id = ?1",
                [doc_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(bytes) = snapshot {
            if let Err(e) = doc.import(&bytes) {
                tracing::error!(doc_id, error = %e, "stored snapshot does not import");
            }
        }
        let mut stmt = self
            .conn
            .prepare_cached("SELECT bytes FROM updates WHERE doc_id = ?1 ORDER BY seq")?;
        let rows: Vec<Vec<u8>> = stmt
            .query_map([doc_id], |r| r.get(0))?
            .collect::<Result<_>>()?;
        if !rows.is_empty() {
            if let Err(e) = doc.import_batch(&rows) {
                tracing::error!(doc_id, error = %e, "stored updates do not import");
            }
        }
        Ok(doc)
    }

    /// Everything stored after `seq`, per doc: rows after `seq`, plus the
    /// snapshot for docs that were compacted past `seq`.
    pub fn missing_since(&self, seq: i64) -> Result<BTreeMap<String, Missing>> {
        let mut out: BTreeMap<String, Missing> = BTreeMap::new();
        let mut stmt = self
            .conn
            .prepare("SELECT doc_id, bytes FROM snapshots WHERE upto_seq > ?1")?;
        for row in stmt.query_map([seq], |r| Ok((r.get::<_, String>(0)?, r.get(1)?)))? {
            let (id, bytes) = row?;
            out.entry(id).or_default().snapshot = Some(bytes);
        }
        let mut stmt = self
            .conn
            .prepare("SELECT doc_id, bytes FROM updates WHERE seq > ?1 ORDER BY seq")?;
        for row in stmt.query_map([seq], |r| Ok((r.get::<_, String>(0)?, r.get(1)?)))? {
            let (id, bytes) = row?;
            out.entry(id).or_default().rows.push(bytes);
        }
        Ok(out)
    }

    /// Docs with more than `min_rows` update rows and no row newer than `idle_before` (ms).
    pub fn compaction_candidates(&self, min_rows: usize, idle_before: i64) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT doc_id FROM updates GROUP BY doc_id
             HAVING COUNT(*) > ?1 AND MAX(received_at) <= ?2",
        )?;
        let ids = stmt
            .query_map(params![min_rows as i64, idle_before], |r| r.get(0))?
            .collect::<Result<Vec<String>>>()?;
        Ok(ids)
    }

    /// Fold a doc's rows into its snapshot, in one transaction. Loro snapshots
    /// carry the full history, so nothing is lost. Returns the rows folded.
    pub fn compact(&self, doc_id: &str) -> Result<usize> {
        self.begin()?;
        let result = (|| {
            let upto: Option<i64> = self.conn.query_row(
                "SELECT MAX(seq) FROM updates WHERE doc_id = ?1",
                [doc_id],
                |r| r.get(0),
            )?;
            let Some(upto) = upto else { return Ok(0) };
            let doc = self.load_doc(doc_id)?;
            let bytes = doc
                .export(ExportMode::Snapshot)
                .map_err(|e| rusqlite::Error::InvalidParameterName(e.to_string()))?;
            self.conn.execute(
                "INSERT INTO snapshots (doc_id, upto_seq, bytes) VALUES (?1, ?2, ?3)
                 ON CONFLICT (doc_id) DO UPDATE SET upto_seq = excluded.upto_seq, bytes = excluded.bytes",
                params![doc_id, upto, bytes],
            )?;
            self.conn.execute(
                "DELETE FROM updates WHERE doc_id = ?1 AND seq <= ?2",
                params![doc_id, upto],
            )
        })();
        match result {
            Ok(n) => {
                self.commit()?;
                Ok(n)
            }
            Err(e) => {
                self.rollback();
                Err(e)
            }
        }
    }

    /// Highest stored seq per doc, counting snapshots. For Markdown catch-up after a restart.
    pub fn doc_seqs(&self) -> Result<BTreeMap<String, i64>> {
        let mut out = BTreeMap::new();
        let mut stmt = self.conn.prepare(
            "SELECT doc_id, MAX(s) FROM (
                 SELECT doc_id, MAX(seq) AS s FROM updates GROUP BY doc_id
                 UNION ALL SELECT doc_id, upto_seq FROM snapshots
             ) GROUP BY doc_id",
        )?;
        for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get(1)?)))? {
            let (id, seq) = row?;
            out.insert(id, seq);
        }
        Ok(out)
    }

    pub fn diverted_copy(&self, doc_id: &str, peers: &[String]) -> Result<Option<String>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT copy_id FROM diverted WHERE doc_id = ?1 AND peer = ?2")?;
        for peer in peers {
            if let Some(copy) = stmt
                .query_row(params![doc_id, peer], |r| r.get(0))
                .optional()?
            {
                return Ok(Some(copy));
            }
        }
        Ok(None)
    }

    pub fn has_diversions(&self, doc_id: &str) -> Result<bool> {
        self.conn
            .query_row(
                "SELECT 1 FROM diverted WHERE doc_id = ?1 LIMIT 1",
                [doc_id],
                |_| Ok(()),
            )
            .optional()
            .map(|r| r.is_some())
    }

    pub fn copies_of(&self, doc_id: &str) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT copy_id FROM diverted WHERE doc_id = ?1")?;
        let ids = stmt
            .query_map([doc_id], |r| r.get(0))?
            .collect::<Result<_>>()?;
        Ok(ids)
    }

    pub fn add_diversion(&self, doc_id: &str, peer: &str, copy_id: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO diverted (doc_id, peer, copy_id) VALUES (?1, ?2, ?3)",
            params![doc_id, peer, copy_id],
        )?;
        Ok(())
    }

    /// Where the Markdown copy of each doc was last written, and from which seq.
    pub fn md_files(&self) -> Result<BTreeMap<String, (String, i64)>> {
        let mut out = BTreeMap::new();
        let mut stmt = self
            .conn
            .prepare("SELECT doc_id, path, seq FROM md_files")?;
        for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?)))? {
            let (id, path, seq) = row?;
            out.insert(id, (path, seq));
        }
        Ok(out)
    }

    pub fn set_md_file(&self, doc_id: &str, path: &str, seq: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO md_files (doc_id, path, seq) VALUES (?1, ?2, ?3)
             ON CONFLICT (doc_id) DO UPDATE SET path = excluded.path, seq = excluded.seq",
            params![doc_id, path, seq],
        )?;
        Ok(())
    }

    pub fn remove_md_file(&self, doc_id: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM md_files WHERE doc_id = ?1", [doc_id])?;
        Ok(())
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .optional()
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// What the vault bridge last wrote or imported for each doc:
    /// id -> (path, content hash, encoded frontiers of that version).
    pub fn vault_files(&self) -> Result<BTreeMap<String, VaultFile>> {
        let mut out = BTreeMap::new();
        let mut stmt = self
            .conn
            .prepare("SELECT doc_id, path, hash, frontiers FROM vault_files")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                VaultFile {
                    path: r.get(1)?,
                    hash: r.get(2)?,
                    frontiers: r.get(3)?,
                },
            ))
        })?;
        for row in rows {
            let (id, f) = row?;
            out.insert(id, f);
        }
        Ok(out)
    }

    pub fn set_vault_file(&self, doc_id: &str, f: &VaultFile) -> Result<()> {
        self.conn.execute(
            "INSERT INTO vault_files (doc_id, path, hash, frontiers) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (doc_id) DO UPDATE SET path = excluded.path, hash = excluded.hash,
                 frontiers = excluded.frontiers",
            params![doc_id, f.path, f.hash, f.frontiers],
        )?;
        Ok(())
    }

    pub fn remove_vault_file(&self, doc_id: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM vault_files WHERE doc_id = ?1", [doc_id])?;
        Ok(())
    }

    pub fn clear_vault_files(&self) -> Result<()> {
        self.conn.execute("DELETE FROM vault_files", [])?;
        Ok(())
    }
}

impl Storage {
    /// Upstream sync: `doc_id` changed locally at `seq` and the upstream has
    /// not acked it yet.
    pub fn mark_upstream_dirty(&self, doc_id: &str, seq: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO upstream_dirty (doc_id, seq) VALUES (?1, ?2)
             ON CONFLICT (doc_id) DO UPDATE SET seq = MAX(seq, excluded.seq)",
            params![doc_id, seq],
        )?;
        Ok(())
    }

    /// Mark every stored doc as changed, for a workspace that was never
    /// synced with this upstream.
    pub fn mark_all_upstream_dirty(&self) -> Result<usize> {
        let mut n = 0;
        for (id, seq) in self.doc_seqs()? {
            self.mark_upstream_dirty(&id, seq)?;
            n += 1;
        }
        Ok(n)
    }

    /// The upstream acked `doc_id` as of local `seq`: clear it unless it changed since.
    pub fn clear_upstream_dirty(&self, doc_id: &str, upto: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM upstream_dirty WHERE doc_id = ?1 AND seq <= ?2",
            params![doc_id, upto],
        )?;
        Ok(())
    }

    pub fn upstream_dirty(&self) -> Result<Vec<(String, i64)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT doc_id, seq FROM upstream_dirty ORDER BY doc_id")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_>>()?;
        Ok(rows)
    }

    pub fn upstream_dirty_count(&self) -> Result<usize> {
        self.conn
            .query_row("SELECT COUNT(*) FROM upstream_dirty", [], |r| {
                r.get::<_, i64>(0)
            })
            .map(|n| n as usize)
    }

    /// Remove every stored row and the snapshot of a doc, so it can be
    /// stored again from scratch. Seqs are not reused.
    pub fn drop_doc(&self, doc_id: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM updates WHERE doc_id = ?1", [doc_id])?;
        self.conn
            .execute("DELETE FROM snapshots WHERE doc_id = ?1", [doc_id])?;
        Ok(())
    }
}

impl Storage {
    /// Every agent token, oldest first.
    pub fn agent_tokens(&self) -> Result<Vec<AgentToken>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, hash, access, folder, created_at, last_used_at
             FROM agent_tokens ORDER BY created_at, id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(AgentToken {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    hash: r.get(2)?,
                    access: r.get(3)?,
                    folder: r.get(4)?,
                    created_at: r.get(5)?,
                    last_used_at: r.get(6)?,
                })
            })?
            .collect::<Result<_>>()?;
        Ok(rows)
    }

    pub fn add_agent_token(&self, t: &AgentToken) -> Result<()> {
        self.conn.execute(
            "INSERT INTO agent_tokens (id, name, hash, access, folder, created_at, last_used_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                t.id,
                t.name,
                t.hash,
                t.access,
                t.folder,
                t.created_at,
                t.last_used_at
            ],
        )?;
        Ok(())
    }

    /// False when there was no such token.
    pub fn remove_agent_token(&self, id: &str) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM agent_tokens WHERE id = ?1", [id])?
            > 0)
    }

    pub fn touch_agent_token(&self, id: &str, at: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE agent_tokens SET last_used_at = ?2 WHERE id = ?1",
            params![id, at],
        )?;
        Ok(())
    }
}

/// One row of `agent_tokens`. Only the SHA-256 of the token is stored.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentToken {
    pub id: String,
    pub name: String,
    /// SHA-256 of the token, in lower-case hex.
    pub hash: String,
    /// `read` or `write`.
    pub access: String,
    /// Path prefix ending in `/`, or None for the whole vault.
    pub folder: Option<String>,
    /// Milliseconds since 1970.
    pub created_at: i64,
    pub last_used_at: Option<i64>,
}

/// One row of `vault_files`.
#[derive(Debug, Clone, PartialEq)]
pub struct VaultFile {
    pub path: String,
    pub hash: String,
    pub frontiers: Vec<u8>,
}
