//! The replica's search index: SQLite in memory with `nisaba_core`'s schema
//! and rows, the same tables the web client keeps in its worker. It is
//! derived from the docs, so it is built again on every start.

use nisaba_core::index::sql;
use nisaba_core::query::{BACKLINKS_SQL, SEARCH_SQL};
use nisaba_core::{extract, fts_query, index_rows, parse, SqlParam, SqlQuery, SCHEMA_SQL};
use rusqlite::{params, params_from_iter, Connection};

pub struct Index {
    db: Connection,
}

/// One row from a search, a view query or backlinks.
#[derive(Debug, Clone)]
pub struct Hit {
    pub id: String,
    pub path: String,
    pub title: Option<String>,
    /// Search: the text around the match. Backlinks: unused.
    pub snippet: Option<String>,
    /// Backlinks: the body line of the first link, or the property holding it.
    pub line: Option<i64>,
    pub prop_key: Option<String>,
}

impl Index {
    pub fn new() -> rusqlite::Result<Index> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(SCHEMA_SQL)?;
        Ok(Index { db })
    }

    pub fn begin(&self) -> rusqlite::Result<()> {
        self.db.execute_batch("BEGIN")
    }

    pub fn commit(&self) -> rusqlite::Result<()> {
        self.db.execute_batch("COMMIT")
    }

    pub fn remove(&self, id: &str) -> rusqlite::Result<()> {
        for s in sql::DELETE_RECORD {
            self.db.prepare_cached(s)?.execute([id])?;
        }
        Ok(())
    }

    /// Index (or index again) one record from its Markdown.
    pub fn put(&self, id: &str, path: &str, markdown: &str) -> rusqlite::Result<()> {
        self.remove(id)?;
        let parsed = parse(markdown);
        let rows = index_rows(id, path, &parsed, &extract(&parsed));
        let r = &rows.record;
        self.db
            .prepare_cached(sql::INSERT_RECORD)?
            .execute(params![r.id, r.path, r.name, r.title, r.body, r.error])?;
        self.db
            .prepare_cached(sql::INSERT_FTS)?
            .execute(params![r.id, r.name, r.title, r.body])?;
        let mut st = self.db.prepare_cached(sql::INSERT_PROP)?;
        for p in &rows.props {
            st.execute(params![
                p.record_id,
                p.key,
                p.idx,
                p.is_list,
                p.value_type.as_str(),
                p.value,
                p.value_num
            ])?;
        }
        let mut st = self.db.prepare_cached(sql::INSERT_LINK)?;
        for l in &rows.links {
            st.execute(params![
                l.record_id,
                l.target,
                l.heading,
                l.alias,
                l.embed,
                l.line.map(|x| x as i64),
                l.prop_key
            ])?;
        }
        let mut st = self.db.prepare_cached(sql::INSERT_TAG)?;
        for t in &rows.tags {
            st.execute(params![t.record_id, t.tag, t.line.map(|x| x as i64)])?;
        }
        let mut st = self.db.prepare_cached(sql::INSERT_TASK)?;
        for t in &rows.tasks {
            st.execute(params![t.record_id, t.line as i64, t.checked, t.text])?;
        }
        Ok(())
    }

    pub fn title(&self, id: &str) -> Option<String> {
        self.db
            .prepare_cached("SELECT title FROM records WHERE id = ?1")
            .and_then(|mut st| st.query_row([id], |r| r.get::<_, Option<String>>(0)))
            .ok()
            .flatten()
    }

    /// Full-text search, best match first, keeping rows `keep` accepts until
    /// there are `limit` of them. Matches in the snippet are marked `**`.
    pub fn search(
        &self,
        input: &str,
        limit: usize,
        keep: impl Fn(&str) -> bool,
    ) -> rusqlite::Result<Option<Vec<Hit>>> {
        let Some(q) = fts_query(input) else {
            return Ok(None);
        };
        let mut st = self.db.prepare_cached(SEARCH_SQL)?;
        // No limit in SQL: rows outside the token's folder are skipped here.
        let mut rows = st.query(params![q, -1])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            if out.len() >= limit {
                break;
            }
            let path: String = r.get(1)?;
            if !keep(&path) {
                continue;
            }
            let snippet: Option<String> = r.get(3)?;
            out.push(Hit {
                id: r.get(0)?,
                path,
                title: r.get(2)?,
                snippet: snippet.map(|s| s.replace(['\u{1}', '\u{2}'], "**")),
                line: None,
                prop_key: None,
            });
        }
        Ok(Some(out))
    }

    pub fn backlinks(&self, id: &str) -> rusqlite::Result<Vec<Hit>> {
        let mut st = self.db.prepare_cached(BACKLINKS_SQL)?;
        let rows = st
            .query_map([id], |r| {
                Ok(Hit {
                    id: r.get(0)?,
                    path: r.get(1)?,
                    title: r.get(2)?,
                    snippet: None,
                    line: r.get(3)?,
                    prop_key: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Run a view query from `nisaba_core::view_sql`. Columns: id, path, name, title.
    pub fn view(&self, q: &SqlQuery) -> rusqlite::Result<Vec<Hit>> {
        let mut st = self.db.prepare(&q.sql)?;
        let params = q.params.iter().map(|p| match p {
            SqlParam::Text(s) => rusqlite::types::Value::Text(s.clone()),
            SqlParam::Num(n) => rusqlite::types::Value::Real(*n),
        });
        let rows = st
            .query_map(params_from_iter(params), |r| {
                Ok(Hit {
                    id: r.get(0)?,
                    path: r.get(1)?,
                    title: r.get(3)?,
                    snippet: None,
                    line: None,
                    prop_key: None,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }
}
