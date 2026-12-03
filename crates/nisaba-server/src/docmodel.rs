//! The layout of a file's Loro doc, and the conversion to and from Markdown
//! through `nisaba_core`.
//!
//! - `body`: text, everything after the frontmatter
//! - `props`: map of scalar properties
//! - `set:<key>`: one map per list property, value -> true/false, so that
//!   concurrent adds of different values both survive
//!
//! This matches `spikes/loro-sync/lib.js`, which the browser client follows.

use loro::{LoroDoc, LoroValue};
use nisaba_core::{OffsetUnit, PropValue, Props, YAML_KEY};

pub const BODY: &str = "body";
pub const PROPS: &str = "props";
pub const SET_PREFIX: &str = "set:";

/// Properties as the file shows them: scalars from `props`, lists from the
/// `set:` maps (values switched on, sorted).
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
        let mut on: Vec<String> = set
            .iter()
            .filter(|(_, v)| matches!(v, LoroValue::Bool(true)))
            .map(|(k, _)| k.clone())
            .collect();
        if on.is_empty() {
            continue;
        }
        on.sort();
        props.insert(
            key.to_string(),
            PropValue::List(on.into_iter().map(PropValue::String).collect()),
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

/// Apply parsed properties and body to a doc as minimal edits. Does not commit.
pub fn apply_parsed(doc: &LoroDoc, props: &Props, body: &str) {
    set_body(doc, body);
    let current = read_props(doc);
    let scalars = doc.get_map(PROPS);
    for (k, v) in props {
        match v {
            PropValue::List(items) if items.iter().all(PropValue::is_scalar) => {
                let set = doc.get_map(format!("{SET_PREFIX}{k}").as_str());
                let want: Vec<String> = items.iter().map(set_key).collect();
                for x in &want {
                    if !matches!(
                        set.get(x),
                        Some(loro::ValueOrContainer::Value(LoroValue::Bool(true)))
                    ) {
                        let _ = set.insert(x, true);
                    }
                }
                if let PropValue::List(have) = current.get(k).unwrap_or(&PropValue::Null) {
                    for x in have.iter().map(set_key).filter(|x| !want.contains(x)) {
                        let _ = set.insert(&x, false);
                    }
                }
                if scalars.get(k).is_some() {
                    let _ = scalars.delete(k);
                }
            }
            _ => {
                // A list that became a single value: switch its items off,
                // or `read_props` would still show the list.
                if let Some(PropValue::List(have)) = current.get(k) {
                    let set = doc.get_map(format!("{SET_PREFIX}{k}").as_str());
                    for x in have.iter().map(set_key) {
                        let _ = set.insert(&x, false);
                    }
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
        } else if let PropValue::List(items) = v {
            let set = doc.get_map(format!("{SET_PREFIX}{k}").as_str());
            for x in items.iter().map(set_key) {
                let _ = set.insert(&x, false);
            }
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
}
