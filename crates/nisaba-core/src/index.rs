//! Rows for the SQLite index. The crate has no SQLite dependency: hosts run
//! [`SCHEMA_SQL`] and insert these rows with their own driver, using the
//! statements in [`sql`].

use serde::{Deserialize, Serialize};

use crate::extract::Extracted;
use crate::frontmatter::Parsed;
use crate::value::PropValue;

/// Version of [`SCHEMA_SQL`] and of what goes into the rows. Hosts store it
/// (for example in `PRAGMA user_version`) and rebuild the index when it
/// differs, since the index is derived and can always be built again.
pub const SCHEMA_VERSION: u32 = 3;

/// Tables for the index, shared by every host. Safe to run more than once.
///
/// To reindex a record, run [`sql::DELETE_RECORD`] and insert the rows from
/// [`index_rows`] with the `INSERT_*` statements in [`sql`]. Column order
/// matches the field order of the row structs.
///
/// `records_fts` is an FTS5 table over the file name, title and body, for
/// [`crate::query::SEARCH_SQL`]. SQLite must be built with FTS5, which the
/// official WebAssembly build and rusqlite's bundled build are. Its rowid is
/// the record's `rid`, so a record's search row is found without a scan.
pub const SCHEMA_SQL: &str = "\
CREATE TABLE IF NOT EXISTS records (
  rid   INTEGER PRIMARY KEY,
  id    TEXT NOT NULL UNIQUE,
  path  TEXT NOT NULL,
  name  TEXT NOT NULL,
  title TEXT,
  body  TEXT NOT NULL,
  error TEXT
);
CREATE INDEX IF NOT EXISTS records_path ON records(path);
CREATE INDEX IF NOT EXISTS records_name ON records(name COLLATE NOCASE);

CREATE TABLE IF NOT EXISTS props (
  record_id  TEXT NOT NULL REFERENCES records(id) ON DELETE CASCADE,
  key        TEXT NOT NULL,
  idx        INTEGER NOT NULL,
  is_list    INTEGER NOT NULL,
  value_type TEXT NOT NULL,
  value      TEXT,
  value_num  REAL,
  PRIMARY KEY (record_id, key, idx)
);
CREATE INDEX IF NOT EXISTS props_key_value ON props(key, value);
CREATE INDEX IF NOT EXISTS props_key_num ON props(key, value_num);

CREATE TABLE IF NOT EXISTS links (
  record_id TEXT NOT NULL REFERENCES records(id) ON DELETE CASCADE,
  target    TEXT NOT NULL,
  heading   TEXT,
  alias     TEXT,
  embed     INTEGER NOT NULL,
  line      INTEGER,
  prop_key  TEXT
);
CREATE INDEX IF NOT EXISTS links_record ON links(record_id);
CREATE INDEX IF NOT EXISTS links_target ON links(target COLLATE NOCASE);

CREATE TABLE IF NOT EXISTS tags (
  record_id TEXT NOT NULL REFERENCES records(id) ON DELETE CASCADE,
  tag       TEXT NOT NULL,
  line      INTEGER
);
CREATE INDEX IF NOT EXISTS tags_record ON tags(record_id);
CREATE INDEX IF NOT EXISTS tags_tag ON tags(tag);

CREATE TABLE IF NOT EXISTS tasks (
  record_id TEXT NOT NULL REFERENCES records(id) ON DELETE CASCADE,
  line      INTEGER NOT NULL,
  checked   INTEGER NOT NULL,
  text      TEXT NOT NULL,
  PRIMARY KEY (record_id, line)
);

CREATE VIRTUAL TABLE IF NOT EXISTS records_fts USING fts5(
  id UNINDEXED,
  name,
  title,
  body,
  tokenize = 'unicode61 remove_diacritics 2'
);
";

/// Statements for writing rows. Parameters are numbered in the field order
/// of the row structs.
pub mod sql {
    /// Removes every row of one record (`?1` = id) from every table,
    /// including `records_fts`. Run each statement in order.
    pub const DELETE_RECORD: &[&str] = &[
        "DELETE FROM props WHERE record_id = ?1",
        "DELETE FROM links WHERE record_id = ?1",
        "DELETE FROM tags WHERE record_id = ?1",
        "DELETE FROM tasks WHERE record_id = ?1",
        "DELETE FROM records_fts WHERE rowid = (SELECT rid FROM records WHERE id = ?1)",
        "DELETE FROM records WHERE id = ?1",
    ];
    /// `RecordRow`: id, path, name, title, body, error.
    pub const INSERT_RECORD: &str =
        "INSERT INTO records (id, path, name, title, body, error) VALUES (?1, ?2, ?3, ?4, ?5, ?6)";
    /// The same `RecordRow` again: id, name, title, body. Run it after
    /// [`INSERT_RECORD`].
    pub const INSERT_FTS: &str = "INSERT INTO records_fts (rowid, id, name, title, body) VALUES ((SELECT rid FROM records WHERE id = ?1), ?1, ?2, ?3, ?4)";
    /// `PropRow`: record_id, key, idx, is_list, value_type, value, value_num.
    pub const INSERT_PROP: &str = "INSERT INTO props (record_id, key, idx, is_list, value_type, value, value_num) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";
    /// `LinkRow`: record_id, target, heading, alias, embed, line, prop_key.
    pub const INSERT_LINK: &str = "INSERT INTO links (record_id, target, heading, alias, embed, line, prop_key) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";
    /// `TagRow`: record_id, tag, line.
    pub const INSERT_TAG: &str = "INSERT INTO tags (record_id, tag, line) VALUES (?1, ?2, ?3)";
    /// `TaskRow`: record_id, line, checked, text. A line holds at most one
    /// task, so a duplicate is ignored.
    pub const INSERT_TASK: &str =
        "INSERT OR IGNORE INTO tasks (record_id, line, checked, text) VALUES (?1, ?2, ?3, ?4)";
    /// Renames a record (`?1` = id, `?2` = new path, `?3` = new name)
    /// without reindexing it.
    pub const RENAME_RECORD: &[&str] = &[
        "UPDATE records SET path = ?2, name = ?3 WHERE id = ?1",
        "UPDATE records_fts SET name = ?3 WHERE rowid = (SELECT rid FROM records WHERE id = ?1)",
    ];
}

/// The name a wikilink uses for a file: the last path segment without its
/// `.md` extension. `topics/Why Notion.md` gives `Why Notion`.
pub fn file_name(path: &str) -> &str {
    let last = path.rsplit('/').next().unwrap_or(path);
    match last.len().checked_sub(3) {
        Some(n) if last.is_char_boundary(n) && last[n..].eq_ignore_ascii_case(".md") => &last[..n],
        _ => last,
    }
}

/// All index rows for one record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndexRows {
    pub record: RecordRow,
    pub props: Vec<PropRow>,
    pub links: Vec<LinkRow>,
    pub tags: Vec<TagRow>,
    pub tasks: Vec<TaskRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecordRow {
    pub id: String,
    pub path: String,
    /// [`file_name`] of the path, for resolving wikilinks.
    pub name: String,
    pub title: Option<String>,
    pub body: String,
    /// The frontmatter error from `parse`, as text.
    pub error: Option<String>,
}

/// Type of a value in the `props` table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueType {
    String,
    Int,
    Float,
    Bool,
    Null,
    /// Text of a nested YAML value. See [`PropValue::Yaml`].
    Yaml,
    /// A list with no items. The row exists so the key is still listed.
    EmptyList,
}

impl ValueType {
    pub fn as_str(self) -> &'static str {
        match self {
            ValueType::String => "string",
            ValueType::Int => "int",
            ValueType::Float => "float",
            ValueType::Bool => "bool",
            ValueType::Null => "null",
            ValueType::Yaml => "yaml",
            ValueType::EmptyList => "empty_list",
        }
    }
}

/// One property value. A scalar gives one row with `idx` 0. A list gives one
/// row per item, with `idx` its position and `is_list` set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PropRow {
    pub record_id: String,
    pub key: String,
    pub idx: i64,
    pub is_list: bool,
    pub value_type: ValueType,
    /// The value as text: strings as is, numbers in decimal, booleans as
    /// `true`/`false`, YAML as its text. `None` for null and empty lists.
    pub value: Option<String>,
    /// Numbers as `f64` for sorting and ranges. Booleans give 1 and 0.
    pub value_num: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkRow {
    pub record_id: String,
    pub target: String,
    pub heading: Option<String>,
    pub alias: Option<String>,
    pub embed: bool,
    pub line: Option<usize>,
    pub prop_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagRow {
    pub record_id: String,
    pub tag: String,
    pub line: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRow {
    pub record_id: String,
    pub line: usize,
    pub checked: bool,
    pub text: String,
}

/// Build the index rows for one record.
pub fn index_rows(id: &str, path: &str, parsed: &Parsed, extracted: &Extracted) -> IndexRows {
    let rid = || id.to_string();
    let mut props = Vec::new();
    for (key, value) in &parsed.props {
        match value {
            PropValue::List(items) if items.is_empty() => props.push(PropRow {
                record_id: rid(),
                key: key.clone(),
                idx: 0,
                is_list: true,
                value_type: ValueType::EmptyList,
                value: None,
                value_num: None,
            }),
            PropValue::List(items) => {
                for (i, item) in items.iter().enumerate() {
                    props.push(prop_row(id, key, i as i64, true, item));
                }
            }
            v => props.push(prop_row(id, key, 0, false, v)),
        }
    }

    IndexRows {
        record: RecordRow {
            id: rid(),
            path: path.to_string(),
            name: file_name(path).to_string(),
            title: extracted.title.clone(),
            body: parsed.body.clone(),
            error: parsed.error.as_ref().map(ToString::to_string),
        },
        props,
        links: extracted
            .links
            .iter()
            .map(|l| LinkRow {
                record_id: rid(),
                target: l.target.clone(),
                heading: l.heading.clone(),
                alias: l.alias.clone(),
                embed: l.embed,
                line: l.line,
                prop_key: l.prop.clone(),
            })
            .collect(),
        tags: extracted
            .tags
            .iter()
            .map(|t| TagRow {
                record_id: rid(),
                tag: t.name.clone(),
                line: t.line,
            })
            .collect(),
        tasks: extracted
            .tasks
            .iter()
            .map(|t| TaskRow {
                record_id: rid(),
                line: t.line,
                checked: t.checked,
                text: t.text.clone(),
            })
            .collect(),
    }
}

fn prop_row(id: &str, key: &str, idx: i64, is_list: bool, value: &PropValue) -> PropRow {
    let (value_type, text, num) = match value {
        PropValue::String(s) => (ValueType::String, Some(s.clone()), None),
        PropValue::Int(i) => (ValueType::Int, Some(i.to_string()), Some(*i as f64)),
        PropValue::Float(f) => (ValueType::Float, Some(f.to_string()), Some(*f)),
        PropValue::Bool(b) => (
            ValueType::Bool,
            Some(b.to_string()),
            Some(if *b { 1.0 } else { 0.0 }),
        ),
        PropValue::Null => (ValueType::Null, None, None),
        PropValue::Yaml(s) => (ValueType::Yaml, Some(s.clone()), None),
        // A list inside a list: store it as YAML text.
        PropValue::List(_) => (
            ValueType::Yaml,
            Some(crate::frontmatter::value_yaml_text(value)),
            None,
        ),
    };
    PropRow {
        record_id: id.to_string(),
        key: key.to_string(),
        idx,
        is_list,
        value_type,
        value: text,
        value_num: num,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{extract, parse};

    #[test]
    fn rows_for_a_topic() {
        let md = "---\nid: 01JTOPIC0001\ntype: topic\nstatus: in progress\npriority: 2\ndone: false\nowner: \"[[Theo]]\"\ntags:\n  - ai\n  - tooling\nnone:\nempty: []\nmatrix:\n  - [a, b]\n---\n# Why I still use Notion\n\n- [ ] record #video\n- [x] script with [[Ana]]\n";
        let parsed = parse(md);
        let ex = extract(&parsed);
        let rows = index_rows("01JTOPIC0001", "topics/notion.md", &parsed, &ex);

        assert_eq!(rows.record.title.as_deref(), Some("Why I still use Notion"));
        assert_eq!(rows.record.path, "topics/notion.md");
        assert_eq!(rows.record.name, "notion");
        assert_eq!(rows.record.error, None);

        let find = |key: &str| {
            rows.props
                .iter()
                .filter(|r| r.key == key)
                .collect::<Vec<_>>()
        };
        let priority = find("priority");
        assert_eq!(priority[0].value_type, ValueType::Int);
        assert_eq!(priority[0].value.as_deref(), Some("2"));
        assert_eq!(priority[0].value_num, Some(2.0));
        assert_eq!(find("done")[0].value_num, Some(0.0));
        let tags = find("tags");
        assert_eq!(tags.len(), 2);
        assert!(tags.iter().all(|r| r.is_list));
        assert_eq!(
            (tags[1].idx, tags[1].value.as_deref()),
            (1, Some("tooling"))
        );
        assert_eq!(find("none")[0].value_type, ValueType::Null);
        assert_eq!(find("empty")[0].value_type, ValueType::EmptyList);
        let matrix = find("matrix");
        assert_eq!(matrix[0].value_type, ValueType::Yaml);
        assert_eq!(matrix[0].value.as_deref(), Some("- a\n- b"));

        let links: Vec<_> = rows
            .links
            .iter()
            .map(|l| (l.target.as_str(), l.prop_key.as_deref(), l.line))
            .collect();
        assert_eq!(
            links,
            vec![("Ana", None, Some(4)), ("Theo", Some("owner"), None)]
        );
        let tags: Vec<_> = rows.tags.iter().map(|t| (t.tag.as_str(), t.line)).collect();
        assert_eq!(
            tags,
            vec![("video", Some(3)), ("ai", None), ("tooling", None)]
        );
        assert_eq!(rows.tasks.len(), 2);
        assert!(rows.tasks[1].checked);
        assert!(rows.tasks.iter().all(|t| t.record_id == "01JTOPIC0001"));
    }

    #[test]
    fn error_is_recorded() {
        let parsed = parse("---\na: [\n---\nx\n");
        let rows = index_rows("id1", "a.md", &parsed, &extract(&parsed));
        assert!(rows.record.error.is_some());
        assert!(rows.props.is_empty());
    }

    #[test]
    fn schema_mentions_every_table() {
        for table in ["records", "props", "links", "tags", "tasks", "records_fts"] {
            assert!(
                SCHEMA_SQL.contains(&format!("CREATE TABLE IF NOT EXISTS {table} ("))
                    || SCHEMA_SQL.contains(&format!("CREATE VIRTUAL TABLE IF NOT EXISTS {table} ")),
                "{table}"
            );
        }
    }

    #[test]
    fn file_names() {
        assert_eq!(file_name("topics/Why Notion.md"), "Why Notion");
        assert_eq!(file_name("a.MD"), "a");
        assert_eq!(file_name("noext"), "noext");
        assert_eq!(file_name("dir/æø.md"), "æø");
        assert_eq!(file_name("é"), "é");
    }
}
