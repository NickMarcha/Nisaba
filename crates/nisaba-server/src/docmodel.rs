//! The layout of a file's Loro doc, and the conversion to and from Markdown
//! through `nisaba_core`.
//!
//! - `body`: text, everything after the frontmatter
//! - `props`: map of scalar properties
//! - `set:<key>`: one map per list property, with one entry per value, so
//!   that concurrent adds of different values both survive. An entry is a
//!   mergeable map `{on: bool, pos: string}`: whether the value is in the
//!   list, and its position key (see `nisaba_core::plan_list`). The list is
//!   the entries that are on, by position, then by value. Docs written
//!   before lists kept their order hold `true` or `false` instead; `true`
//!   counts as on with position `""`, so such a list reads sorted, as it
//!   did. An entry is turned into a map only when an edit gives it a
//!   position.
//!
//! `apps/web/src/sync/docmodel.ts` is the same model in TypeScript.

use loro::{LoroDoc, LoroMap, LoroValue, ValueOrContainer};
use nisaba_core::{ListEntry, OffsetUnit, PropValue, Props, YAML_KEY};

pub const BODY: &str = "body";
pub const PROPS: &str = "props";
pub const SET_PREFIX: &str = "set:";
pub const ON: &str = "on";
pub const POS: &str = "pos";

/// The values of a `set:` map that are switched on, in list order.
fn list_entries(set: &loro::LoroMapValue) -> Vec<ListEntry> {
    let mut on: Vec<ListEntry> = set
        .iter()
        .filter_map(|(value, v)| match v {
            LoroValue::Bool(true) => Some(ListEntry::new(value.as_str(), "")),
            LoroValue::Map(m) if matches!(m.get(ON), Some(LoroValue::Bool(true))) => {
                let pos = match m.get(POS) {
                    Some(LoroValue::String(p)) => p.to_string(),
                    _ => String::new(),
                };
                Some(ListEntry::new(value.as_str(), pos))
            }
            _ => None,
        })
        .collect();
    nisaba_core::sort_entries(&mut on);
    on
}

/// Properties as the file shows them: scalars from `props`, lists from the
/// `set:` maps (values switched on, in order).
pub fn read_props(doc: &LoroDoc) -> Props {
    let mut props = Props::new();
    let LoroValue::Map(root) = doc.get_deep_value() else {
        return props;
    };
    if let Some(LoroValue::Map(scalars)) = root.get(PROPS) {
        for (k, v) in scalars.iter() {
            props.insert(k.clone(), to_prop(v));
        }
    }
    for (k, v) in root.iter() {
        let (Some(key), LoroValue::Map(set)) = (k.strip_prefix(SET_PREFIX), v) else {
            continue;
        };
        let on = list_entries(set);
        if on.is_empty() {
            continue;
        }
        props.insert(
            key.to_string(),
            PropValue::List(on.into_iter().map(|e| PropValue::String(e.value)).collect()),
        );
    }
    props
}

/// The Markdown file for a doc, in `nisaba_core::project`'s normalised style.
pub fn project(doc: &LoroDoc) -> String {
    nisaba_core::project(&read_props(doc), &doc.get_text(BODY).to_string())
}

fn to_prop(v: &LoroValue) -> PropValue {
    match v {
        LoroValue::Null => PropValue::Null,
        LoroValue::Bool(b) => PropValue::Bool(*b),
        LoroValue::Double(f) => PropValue::Float(*f),
        LoroValue::I64(i) => PropValue::Int(*i),
        LoroValue::String(s) => PropValue::String(s.to_string()),
        LoroValue::List(l) => PropValue::List(l.iter().map(to_prop).collect()),
        LoroValue::Map(m) => match m.get(YAML_KEY) {
            Some(LoroValue::String(s)) => PropValue::Yaml(s.to_string()),
            _ => PropValue::Null,
        },
        LoroValue::Binary(_) | LoroValue::Container(_) => PropValue::Null,
    }
}

fn to_loro(v: &PropValue) -> LoroValue {
    match v {
        PropValue::String(s) => LoroValue::from(s.as_str()),
        PropValue::Int(i) => LoroValue::I64(*i),
        PropValue::Float(f) => LoroValue::Double(*f),
        PropValue::Bool(b) => LoroValue::Bool(*b),
        PropValue::Null => LoroValue::Null,
        PropValue::List(l) => LoroValue::from(l.iter().map(to_loro).collect::<Vec<_>>()),
        PropValue::Yaml(s) => {
            let mut m = std::collections::HashMap::new();
            m.insert(YAML_KEY.to_string(), LoroValue::from(s.as_str()));
            LoroValue::from(m)
        }
    }
}

fn set_key(v: &PropValue) -> String {
    match v {
        PropValue::String(s) => s.clone(),
        PropValue::Int(i) => i.to_string(),
        PropValue::Float(f) => f.to_string(),
        PropValue::Bool(b) => b.to_string(),
        PropValue::Null => "null".to_string(),
        PropValue::List(_) | PropValue::Yaml(_) => String::new(),
    }
}

/// Apply a whole Markdown file to a doc as minimal edits: the body line by
/// line, properties key by key. Does not commit. Returns false and changes
/// nothing when the frontmatter cannot be read, since applying that would
/// remove every property.
pub fn apply_markdown(doc: &LoroDoc, markdown: &str) -> bool {
    let parsed = nisaba_core::parse(markdown);
    if parsed.error.is_some() {
        return false;
    }
    apply_parsed(doc, &parsed.props, &parsed.body);
    true
}

/// Replace the body text with `new`, line by line: only the lines that
/// differ are deleted and inserted, so concurrent edits to other lines (and
/// to the same lines, as whole lines) survive the merge.
pub fn set_body(doc: &LoroDoc, new: &str) {
    let text = doc.get_text(BODY);
    let old = text.to_string();
    if old == new {
        return;
    }
    // Last edit first, so earlier positions stay valid.
    for e in nisaba_core::text_edits(&old, new, OffsetUnit::Chars)
        .iter()
        .rev()
    {
        let _ = text.splice(e.pos, e.delete, &e.insert);
    }
}

fn set_map(doc: &LoroDoc, key: &str) -> LoroMap {
    doc.get_map(format!("{SET_PREFIX}{key}").as_str())
}

/// The list a `set:` map holds now, as entries in order.
fn current_entries(set: &LoroMap) -> Vec<ListEntry> {
    match set.get_deep_value() {
        LoroValue::Map(m) => list_entries(&m),
        _ => Vec::new(),
    }
}

/// The values of list property `key`, in order.
/// Reads without creating the `set:` map, which would show as an empty
/// root container in this doc only.
pub fn list(doc: &LoroDoc, key: &str) -> Vec<String> {
    match read_props(doc).shift_remove(key) {
        Some(PropValue::List(items)) => items.iter().map(set_key).collect(),
        _ => Vec::new(),
    }
}

/// Switch one value off.
fn switch_off(set: &LoroMap, value: &str) {
    match set.get(value) {
        Some(ValueOrContainer::Container(loro::Container::Map(m))) => {
            if !matches!(
                m.get(ON),
                Some(ValueOrContainer::Value(LoroValue::Bool(false)))
            ) {
                let _ = m.insert(ON, false);
            }
        }
        Some(ValueOrContainer::Value(LoroValue::Bool(false))) => {}
        _ => {
            let _ = set.insert(value, false);
        }
    }
}

/// Switch one value on at a position. An old `true`/`false` entry becomes a
/// mergeable map, which two devices doing the same thing share.
fn place(set: &LoroMap, value: &str, pos: &str) {
    let entry = match set.get(value) {
        Some(ValueOrContainer::Container(loro::Container::Map(m))) => m,
        existing => {
            if existing.is_some() {
                let _ = set.delete(value);
            }
            match set.ensure_mergeable_map(value) {
                Ok(m) => m,
                Err(_) => match set.insert_container(value, LoroMap::new()) {
                    Ok(m) => m,
                    Err(_) => return,
                },
            }
        }
    };
    if !matches!(
        entry.get(ON),
        Some(ValueOrContainer::Value(LoroValue::Bool(true)))
    ) {
        let _ = entry.insert(ON, true);
    }
    let same = matches!(entry.get(POS), Some(ValueOrContainer::Value(LoroValue::String(p))) if p.as_str() == pos);
    if !same {
        let _ = entry.insert(POS, pos);
    }
}

/// Make list property `key` hold `values` in that order, as minimal edits:
/// values not in it are switched off, new and moved values get positions
/// (`nisaba_core::plan_list`). The same list in the same order makes no
/// edits. Does not commit.
pub fn set_list(doc: &LoroDoc, key: &str, values: &[String]) {
    let set = set_map(doc, key);
    let plan = nisaba_core::plan_list(&current_entries(&set), values);
    for v in &plan.remove {
        switch_off(&set, v);
    }
    for e in &plan.place {
        place(&set, &e.value, &e.pos);
    }
}

/// Switch off every value of list property `key`.
fn clear_list(doc: &LoroDoc, key: &str) {
    let set = set_map(doc, key);
    for e in current_entries(&set) {
        switch_off(&set, &e.value);
    }
}

/// Apply parsed properties and body to a doc as minimal edits. Does not commit.
pub fn apply_parsed(doc: &LoroDoc, props: &Props, body: &str) {
    set_body(doc, body);
    let current = read_props(doc);
    let scalars = doc.get_map(PROPS);
    for (k, v) in props {
        match v {
            PropValue::List(items) if items.iter().all(PropValue::is_scalar) => {
                let want: Vec<String> = items.iter().map(set_key).collect();
                set_list(doc, k, &want);
                if scalars.get(k).is_some() {
                    let _ = scalars.delete(k);
                }
            }
            _ => {
                // A list that became a single value: switch its items off,
                // or `read_props` would still show the list.
                if let Some(PropValue::List(_)) = current.get(k) {
                    clear_list(doc, k);
                }
                if current.get(k) != Some(v) {
                    let _ = scalars.insert(k, to_loro(v));
                }
            }
        }
    }
    for (k, v) in &current {
        if props.contains_key(k) {
            continue;
        }
        if scalars.get(k).is_some() {
            let _ = scalars.delete(k);
        } else if let PropValue::List(_) = v {
            clear_list(doc, k);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_round_trip() {
        let md = "---\nid: 01abc\nowner: \"[[Theo]]\"\nstatus: to stream\ntags:\n  - ai\n  - tooling\n---\n# Title\n\nBody.\n";
        let doc = LoroDoc::new();
        assert!(apply_markdown(&doc, md));
        doc.commit();
        assert_eq!(project(&doc), md);
        // Re-applying the projection is a no-op.
        let before = doc.oplog_vv();
        apply_markdown(&doc, &project(&doc));
        doc.commit();
        assert_eq!(doc.oplog_vv(), before);
    }

    #[test]
    fn removing_a_tag_and_a_key() {
        let doc = LoroDoc::new();
        apply_markdown(
            &doc,
            "---\nid: x\nstatus: a\ntags:\n  - a\n  - b\n---\nhi\n",
        );
        apply_markdown(&doc, "---\nid: x\ntags:\n  - b\n---\nhi\n");
        doc.commit();
        assert_eq!(project(&doc), "---\nid: x\ntags:\n  - b\n---\nhi\n");
    }

    #[test]
    fn list_becomes_a_single_value_and_back() {
        let doc = LoroDoc::new();
        apply_markdown(&doc, "---\nid: x\ntags:\n  - a\n---\nhi\n");
        doc.commit();
        apply_markdown(&doc, "---\nid: x\ntags: foo\n---\nhi\n");
        doc.commit();
        assert_eq!(project(&doc), "---\nid: x\ntags: foo\n---\nhi\n");
        apply_markdown(&doc, "---\nid: x\ntags:\n  - b\n---\nhi\n");
        doc.commit();
        assert_eq!(project(&doc), "---\nid: x\ntags:\n  - b\n---\nhi\n");
    }

    #[test]
    fn bad_frontmatter_changes_nothing() {
        let doc = LoroDoc::new();
        apply_markdown(&doc, "---\nid: x\n---\nhi\n");
        doc.commit();
        assert!(!apply_markdown(&doc, "---\nid: [unclosed\n---\nbye\n"));
        assert_eq!(project(&doc), "---\nid: x\n---\nhi\n");
    }

    fn doc_from(md: &str) -> LoroDoc {
        let doc = LoroDoc::new();
        assert!(apply_markdown(&doc, md));
        doc.commit();
        doc
    }

    /// Apply `md` and say whether that made any ops.
    fn edits(doc: &LoroDoc, md: &str) -> bool {
        let before = doc.oplog_vv();
        assert!(apply_markdown(doc, md));
        doc.commit();
        doc.oplog_vv() != before
    }

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// A doc as it was before lists kept their order: `set:` values are bools.
    fn legacy_doc() -> LoroDoc {
        let doc = LoroDoc::new();
        doc.get_map(PROPS).insert("id", "x").unwrap();
        let tags = doc.get_map("set:authors");
        for v in ["Smith", "Adams", "Lee"] {
            tags.insert(v, true).unwrap();
        }
        tags.insert("Gone", false).unwrap();
        doc.get_text(BODY).insert(0, "hi\n").unwrap();
        doc.commit();
        doc
    }

    #[test]
    fn lists_keep_the_order_of_the_file() {
        let md = "---\nid: x\nauthors:\n  - Smith\n  - Adams\n  - Lee\n---\nhi\n";
        let doc = doc_from(md);
        assert_eq!(project(&doc), md);
        assert!(!edits(&doc, md), "re-reading the file made edits");
    }

    #[test]
    fn a_reorder_on_disk_moves_one_value() {
        let doc = doc_from("---\nid: x\nauthors: [a, b, c, d]\n---\n");
        let md = "---\nid: x\nauthors:\n  - a\n  - c\n  - d\n  - b\n---\n";
        let before = doc.oplog_vv();
        assert!(apply_markdown(&doc, md));
        doc.commit();
        let ops: i32 = doc
            .oplog_vv()
            .iter()
            .map(|(p, c)| c - before.get(p).copied().unwrap_or(0))
            .sum();
        assert_eq!(ops, 1, "only b's position changes");
        assert_eq!(project(&doc), md);
        assert!(!edits(&doc, md));
    }

    #[test]
    fn old_docs_read_sorted_and_reimport_without_edits() {
        let doc = legacy_doc();
        let md = "---\nid: x\nauthors:\n  - Adams\n  - Lee\n  - Smith\n---\nhi\n";
        assert_eq!(project(&doc), md);
        assert!(!edits(&doc, md));
        // Adding at the end leaves the old entries as they are.
        assert!(edits(
            &doc,
            "---\nid: x\nauthors: [Adams, Lee, Smith, Zed]\n---\nhi\n"
        ));
        let set = doc.get_map("set:authors");
        assert!(matches!(
            set.get("Adams"),
            Some(ValueOrContainer::Value(LoroValue::Bool(true)))
        ));
        assert_eq!(list(&doc, "authors"), ["Adams", "Lee", "Smith", "Zed"]);
        // A reorder gives them positions.
        let md = "---\nid: x\nauthors:\n  - Smith\n  - Adams\n  - Lee\n  - Zed\n---\nhi\n";
        assert!(edits(&doc, md));
        assert_eq!(project(&doc), md);
        assert!(!edits(&doc, md));
    }

    /// Two peers with a copy of `doc`, each editing, merged both ways.
    fn concurrently(
        doc: &LoroDoc,
        a: impl FnOnce(&LoroDoc),
        b: impl FnOnce(&LoroDoc),
    ) -> (LoroDoc, LoroDoc) {
        let snap = doc.export(loro::ExportMode::Snapshot).unwrap();
        let (x, y) = (LoroDoc::new(), LoroDoc::new());
        x.import(&snap).unwrap();
        y.import(&snap).unwrap();
        a(&x);
        b(&y);
        x.commit();
        y.commit();
        let (ux, uy) = (
            x.export(loro::ExportMode::all_updates()).unwrap(),
            y.export(loro::ExportMode::all_updates()).unwrap(),
        );
        x.import(&uy).unwrap();
        y.import(&ux).unwrap();
        (x, y)
    }

    #[test]
    fn concurrent_inserts_at_one_place_converge() {
        let doc = doc_from("---\nid: x\ntags: [a, c]\n---\n");
        let (x, y) = concurrently(
            &doc,
            |d| set_list(d, "tags", &strings(&["a", "y", "c"])),
            |d| set_list(d, "tags", &strings(&["a", "b", "c"])),
        );
        assert_eq!(list(&x, "tags"), ["a", "b", "y", "c"]);
        assert_eq!(project(&x), project(&y));
        // Putting a value between the two tied ones still works.
        set_list(&x, "tags", &strings(&["a", "b", "new", "y", "c"]));
        x.commit();
        assert_eq!(list(&x, "tags"), ["a", "b", "new", "y", "c"]);
    }

    #[test]
    fn concurrent_upgrade_of_an_old_entry_merges() {
        let doc = legacy_doc();
        let (x, y) = concurrently(
            &doc,
            |d| set_list(d, "authors", &strings(&["Smith", "Adams", "Lee"])),
            |d| set_list(d, "authors", &strings(&["Lee", "Adams", "Smith"])),
        );
        assert_eq!(project(&x), project(&y));
        let mut got = list(&x, "authors");
        got.sort();
        assert_eq!(got, ["Adams", "Lee", "Smith"]);
    }

    #[test]
    fn remove_on_one_side_and_add_on_the_other_both_apply() {
        let doc = doc_from("---\nid: x\ntags: [a, b, c]\n---\n");
        let (x, y) = concurrently(
            &doc,
            |d| set_list(d, "tags", &strings(&["a", "c"])),
            |d| set_list(d, "tags", &strings(&["a", "b", "c", "d"])),
        );
        assert_eq!(list(&x, "tags"), ["a", "c", "d"]);
        assert_eq!(project(&x), project(&y));
        // A move of a value that the other side removed does not bring it back.
        let (x, _) = concurrently(
            &x,
            |d| set_list(d, "tags", &strings(&["d", "a", "c"])),
            |d| set_list(d, "tags", &strings(&["a", "c"])),
        );
        assert_eq!(list(&x, "tags"), ["a", "c"]);
    }
}
