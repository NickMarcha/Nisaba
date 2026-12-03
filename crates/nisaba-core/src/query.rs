//! Read queries over the index: full-text search and links between records.
//!
//! A wikilink target resolves to a record when it equals, ignoring case, the
//! record's file name (`Why Notion`), its path without `.md`
//! (`topics/Why Notion`) or its full path. When several records match, the
//! one with the shortest path wins, as in Obsidian.

/// Turn what someone typed into an FTS5 query: every word must appear, and
/// the last characters of each word may continue (`"not"*` finds "Notion").
/// Quotes and FTS5 operators in the input are treated as text. `None` when
/// there is nothing to search for.
pub fn fts_query(input: &str) -> Option<String> {
    let terms: Vec<String> = input
        .split_whitespace()
        .map(|w| w.replace('"', ""))
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .map(|w| format!("\"{w}\"*"))
        .collect();
    if terms.is_empty() {
        None
    } else {
        Some(terms.join(" "))
    }
}

/// Full-text search. `?1` is a query from [`fts_query`], `?2` the row limit.
/// Columns: id, path, title, snippet. Matches in the file name and title
/// rank above matches in the body. The snippet marks matches with the
/// characters U+0001 (start) and U+0002 (end), so hosts can highlight them
/// without parsing HTML.
pub const SEARCH_SQL: &str = "\
SELECT r.id, r.path, r.title,
       snippet(records_fts, 3, char(1), char(2), '…', 12) AS snippet
FROM records_fts
JOIN records r ON r.rid = records_fts.rowid
WHERE records_fts MATCH ?1
ORDER BY bm25(records_fts, 0.0, 10.0, 5.0, 1.0), r.path
LIMIT ?2";

/// SQL condition: wikilink target `target` points at record `rec`.
macro_rules! resolves {
    ($target:literal, $rec:literal) => {
        concat!(
            "(",
            $target,
            " = ",
            $rec,
            ".name COLLATE NOCASE OR ",
            $target,
            " = substr(",
            $rec,
            ".path, 1, length(",
            $rec,
            ".path) - 3) COLLATE NOCASE OR ",
            $target,
            " = ",
            $rec,
            ".path COLLATE NOCASE)"
        )
    };
}

/// Records that link to record `?1`. Columns: id, path, title, line (body
/// line of the first link, or null), prop_key (set when the link is in a
/// property). One row per linking record.
pub const BACKLINKS_SQL: &str = concat!(
    "SELECT s.id, s.path, s.title, MIN(l.line) AS line, MIN(l.prop_key) AS prop_key
FROM records t
JOIN links l ON ",
    resolves!("l.target", "t"),
    "
JOIN records s ON s.id = l.record_id
WHERE t.id = ?1 AND s.id != t.id
GROUP BY s.id
ORDER BY s.path"
);

/// Links from record `?1`, in order. Columns: target, heading, alias,
/// embed, line, prop_key, target_id (the record the link resolves to, or
/// null), target_path.
pub const OUTLINKS_SQL: &str = concat!(
    "SELECT l.target, l.heading, l.alias, l.embed, l.line, l.prop_key,
       (SELECT t.id FROM records t WHERE ",
    resolves!("l.target", "t"),
    " ORDER BY length(t.path), t.path LIMIT 1) AS target_id,
       (SELECT t.path FROM records t WHERE ",
    resolves!("l.target", "t"),
    " ORDER BY length(t.path), t.path LIMIT 1) AS target_path
FROM links l
WHERE l.record_id = ?1
ORDER BY l.line IS NULL, l.line, l.prop_key, l.target"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fts_queries() {
        assert_eq!(fts_query("  "), None);
        assert_eq!(fts_query("why not"), Some("\"why\"* \"not\"*".into()));
        assert_eq!(fts_query("a\"b OR"), Some("\"ab\"* \"OR\"*".into()));
        assert_eq!(fts_query("- * ("), None);
        assert_eq!(fts_query("æøå"), Some("\"æøå\"*".into()));
    }
}
