//! The index SQL run against real SQLite: schema, writes, search, links and
//! view queries.

use nisaba_core::index::sql;
use nisaba_core::query::{BACKLINKS_SQL, OUTLINKS_SQL, SEARCH_SQL};
use nisaba_core::{
    extract, fts_query, index_rows, parse, parse_view, view_sql, SqlParam, SCHEMA_SQL,
};
use rusqlite::{params, params_from_iter, Connection};

fn db() -> Connection {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(SCHEMA_SQL).unwrap();
    // Running it twice is fine.
    c.execute_batch(SCHEMA_SQL).unwrap();
    c
}

fn put(c: &Connection, id: &str, path: &str, md: &str) {
    for s in sql::DELETE_RECORD {
        c.execute(s, [id]).unwrap();
    }
    let parsed = parse(md);
    let rows = index_rows(id, path, &parsed, &extract(&parsed));
    let r = &rows.record;
    c.execute(
        sql::INSERT_RECORD,
        params![r.id, r.path, r.name, r.title, r.body, r.error],
    )
    .unwrap();
    c.execute(sql::INSERT_FTS, params![r.id, r.name, r.title, r.body])
        .unwrap();
    for p in &rows.props {
        c.execute(
            sql::INSERT_PROP,
            params![
                p.record_id,
                p.key,
                p.idx,
                p.is_list,
                p.value_type.as_str(),
                p.value,
                p.value_num
            ],
        )
        .unwrap();
    }
    for l in &rows.links {
        c.execute(
            sql::INSERT_LINK,
            params![
                l.record_id,
                l.target,
                l.heading,
                l.alias,
                l.embed,
                l.line.map(|x| x as i64),
                l.prop_key
            ],
        )
        .unwrap();
    }
    for t in &rows.tags {
        c.execute(
            sql::INSERT_TAG,
            params![t.record_id, t.tag, t.line.map(|x| x as i64)],
        )
        .unwrap();
    }
    for t in &rows.tasks {
        c.execute(
            sql::INSERT_TASK,
            params![t.record_id, t.line as i64, t.checked, t.text],
        )
        .unwrap();
    }
}

fn vault() -> Connection {
    let c = db();
    put(
        &c,
        "t1",
        "topics/Why Notion.md",
        "---\ntype: topic\nstatus: in progress\npriority: 2\nrelease_date: 2026-12-10\nowner: \"[[Theo]]\"\ntags: [ai, tooling]\n---\n# Why I still use Notion\n\nNotion went down while recording. See [[Ana]].\n",
    );
    put(
        &c,
        "t2",
        "topics/Obsidian.md",
        "---\ntype: topic\nstatus: done\npriority: 10\nrelease_date: 2026-11-01\ntags: [tooling]\n---\n# Obsidian bases\n\nLinks to [[topics/Why Notion]] and [[why notion|alias]].\n",
    );
    put(
        &c,
        "t3",
        "topics/Draft.md",
        "---\ntype: topic\nstatus: to stream\n---\nNo heading here, mentions crème brûlée. #idea\n",
    );
    put(
        &c,
        "p1",
        "people/Theo.md",
        "---\ntype: person\n---\n# Theo\n",
    );
    put(
        &c,
        "v1",
        ".nisaba/views/board.md",
        "---\ntype: view\nlayout: kanban\n---\n",
    );
    c
}

fn search(c: &Connection, q: &str) -> Vec<String> {
    let Some(q) = fts_query(q) else {
        return vec![];
    };
    let mut st = c.prepare(SEARCH_SQL).unwrap();
    st.query_map(params![q, 50], |r| r.get::<_, String>(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn full_text_search() {
    let c = vault();
    assert_eq!(search(&c, "recording"), ["t1"]);
    // Prefix, title and file name.
    assert_eq!(search(&c, "obsid"), ["t2"]);
    assert_eq!(search(&c, "draft"), ["t3"]);
    // Every word must match.
    assert_eq!(search(&c, "notion recording"), ["t1"]);
    // Diacritics are folded.
    assert_eq!(search(&c, "creme brulee"), ["t3"]);
    // A title match ranks above a body match.
    assert_eq!(search(&c, "notion")[0], "t1");
    // Snippets mark the match.
    let snippet: String = c
        .query_row(SEARCH_SQL, params![fts_query("recording"), 5], |r| r.get(3))
        .unwrap();
    assert!(snippet.contains("\u{1}recording\u{2}"), "{snippet}");

    // Reindexing replaces, deleting removes.
    put(
        &c,
        "t1",
        "topics/Why Notion.md",
        "# Why I still use Notion\n\nRewritten.\n",
    );
    assert!(search(&c, "recording").is_empty());
    assert_eq!(search(&c, "rewritten"), ["t1"]);
    for s in sql::DELETE_RECORD {
        c.execute(s, ["t1"]).unwrap();
    }
    assert!(search(&c, "rewritten").is_empty());
    let counts: (i64, i64) = c
        .query_row(
            "SELECT (SELECT count(*) FROM records), (SELECT count(*) FROM records_fts)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(counts.0, counts.1);
    let left: i64 = c
        .query_row(
            "SELECT count(*) FROM props WHERE record_id = 't1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, 0);
}

#[test]
fn rename_updates_name() {
    let c = vault();
    for s in sql::RENAME_RECORD {
        c.execute(s, params!["t3", "topics/Ideas.md", "Ideas"])
            .unwrap();
    }
    assert_eq!(search(&c, "ideas"), ["t3"]);
    assert!(search(&c, "draft").is_empty());
}

#[test]
fn backlinks_and_outlinks() {
    let c = vault();
    let back = |id: &str| -> Vec<(String, Option<i64>, Option<String>)> {
        let mut st = c.prepare(BACKLINKS_SQL).unwrap();
        st.query_map([id], |r| Ok((r.get(0)?, r.get(3)?, r.get(4)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    // By path without .md and by file name, ignoring case; one row per record.
    assert_eq!(back("t1"), [("t2".to_string(), Some(3), None)]);
    // From a property.
    assert_eq!(
        back("p1"),
        [("t1".to_string(), None, Some("owner".to_string()))]
    );
    assert!(back("t3").is_empty());

    let mut st = c.prepare(OUTLINKS_SQL).unwrap();
    let out: Vec<(String, Option<String>)> = st
        .query_map(["t1"], |r| Ok((r.get(0)?, r.get(6)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        out,
        [
            ("Ana".to_string(), None),
            ("Theo".to_string(), Some("p1".to_string()))
        ]
    );
}

fn run_view(c: &Connection, md: &str) -> Vec<String> {
    let view = parse_view(&parse(md).props).unwrap();
    assert!(view.errors.is_empty(), "{:?}", view.errors);
    let q = view_sql(&view);
    let mut st = c.prepare(&q.sql).unwrap();
    let params = q.params.iter().map(|p| match p {
        SqlParam::Text(s) => rusqlite::types::Value::Text(s.clone()),
        SqlParam::Num(n) => rusqlite::types::Value::Real(*n),
    });
    st.query_map(params_from_iter(params), |r| r.get::<_, String>(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn views() {
    let c = vault();
    let v = |body: &str| run_view(&c, &format!("---\nnisaba_view: 1\ntype: view\n{body}---\n"));
    // No filters: everything outside .nisaba/, by path.
    assert_eq!(v(""), ["p1", "t3", "t2", "t1"]);
    assert_eq!(v("filter: [type == topic]\n"), ["t3", "t2", "t1"]);
    assert_eq!(v("filter: [type == topic, status != done]\n"), ["t3", "t1"]);
    // Numbers compare as numbers: 10 > 2.
    assert_eq!(v("filter: [priority > 3]\n"), ["t2"]);
    assert_eq!(
        v("filter: [priority >= 2]\nsort: priority desc\n"),
        ["t2", "t1"]
    );
    // Dates compare as text, which is date order.
    assert_eq!(v("filter: [release_date < 2026-12-01]\n"), ["t2"]);
    // A list property matches on any item.
    assert_eq!(v("filter: [tags == ai]\n"), ["t1"]);
    assert_eq!(
        v("filter: [tags contains tool]\nsort: file.name\n"),
        ["t2", "t1"]
    );
    assert_eq!(v("filter: [owner is not empty]\n"), ["t1"]);
    assert_eq!(v("filter: [type == topic, owner is empty]\n"), ["t3", "t2"]);
    assert_eq!(v("filter: [file.folder == people]\n"), ["p1"]);
    assert_eq!(v("filter: [file.name contains notion]\n"), ["t1"]);
    assert_eq!(v("filter: [file.tags == idea]\n"), ["t3"]);
    assert_eq!(v("filter: [file.tags == '#ai']\n"), ["t1"]);
    // Missing sort values go last, whatever the direction.
    assert_eq!(
        v("filter: [type == topic]\nsort: release_date desc\n"),
        ["t1", "t2", "t3"]
    );
    assert_eq!(
        v("filter: [type == topic]\nsort: release_date asc\n"),
        ["t2", "t1", "t3"]
    );
    assert_eq!(
        v("filter: [type == topic]\nsort: status\n"),
        ["t2", "t1", "t3"]
    );
    // Groups: any, not, and nesting.
    assert_eq!(
        v("filter:\n  any: [priority > 3, file.tags == idea]\n"),
        ["t3", "t2"]
    );
    assert_eq!(
        v("filter:\n  all:\n    - type == topic\n    - not: [status == done, owner is not empty]\n"),
        ["t3"]
    );
    assert_eq!(
        v("filter:\n  all:\n    - file.folder != people\n    - any:\n        - tags == ai\n        - priority >= 10\n"),
        ["t2", "t1"]
    );
    // The provisional format still reads.
    assert_eq!(
        run_view(
            &c,
            "---\ntype: view\nfilters: [type == topic, status != done]\norder: file.name, status\nsort: file.name\n---\n"
        ),
        ["t3", "t1"]
    );
}

/// Filters must run their property lookup once, not once per record: a
/// correlated lookup let SQLite scan the (key, value) index for every
/// record, and a 2,000-record view took a third of a second.
#[test]
fn view_filters_are_not_correlated() {
    let c = vault();
    let md = "---\nnisaba_view: 1\ntype: view\nfilter:\n  all:\n    - type == topic\n    - any: [status != done, file.tags == ai]\nsort: [n asc]\n---\n";
    let q = view_sql(&parse_view(&parse(md).props).unwrap());
    let params: Vec<rusqlite::types::Value> = q
        .params
        .iter()
        .map(|p| match p {
            SqlParam::Text(s) => rusqlite::types::Value::Text(s.clone()),
            SqlParam::Num(n) => rusqlite::types::Value::Real(*n),
        })
        .collect();
    let mut st = c.prepare(&format!("EXPLAIN QUERY PLAN {}", q.sql)).unwrap();
    let plan: Vec<String> = st
        .query_map(params_from_iter(params.iter()), |r| r.get(3))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        plan.iter().filter(|l| l.contains("LIST SUBQUERY")).count(),
        3,
        "{plan:#?}"
    );
    assert!(
        !plan
            .iter()
            .any(|l| l.contains("CORRELATED") && l.contains("props_key_value")),
        "{plan:#?}"
    );
}
