//! Cases ported from `spikes/loro-offline` and `spikes/loro-sync`.

use nisaba_core::{apply_line_diff, extract, line_diff, parse, project, PropValue};

/// `spikes/loro-offline/scenario.js`: the note two people edit offline.
const INITIAL: &str = "---
id: 01JTOPIC0001
type: topic
status: to stream
owner: \"[[Theo]]\"
tags: [ai, tooling]
---
# Why I still use Notion

Intro paragraph about the pipeline.

## Research

Notion died during filming today.

## Thumbnail ideas

- angry face
- notion logo on fire
";

/// The same note as written back: keys in file order (`id` first), the flow
/// list turned into a block list. The spike's `projectMd` sorted the keys;
/// Nisaba keeps the file's order since December 2026.
const PROJECTED: &str = "---
id: 01JTOPIC0001
type: topic
status: to stream
owner: \"[[Theo]]\"
tags:
  - ai
  - tooling
---
# Why I still use Notion

Intro paragraph about the pipeline.

## Research

Notion died during filming today.

## Thumbnail ideas

- angry face
- notion logo on fire
";

fn echo(text: &str) -> String {
    let p = parse(text);
    assert_eq!(p.error, None, "{text}");
    project(&p.props, &p.body)
}

#[test]
fn create_then_project_matches_spike_output() {
    assert_eq!(echo(INITIAL), PROJECTED);
}

#[test]
fn reimporting_own_projection_is_a_no_op() {
    // scenario.js: "Re-importing our own projected file creates no edits (echo is a no-op)".
    let first = parse(PROJECTED);
    let again = parse(&project(&first.props, &first.body));
    assert_eq!(again.props, first.props);
    assert!(line_diff(&first.body, &again.body).is_empty());
    assert_eq!(project(&again.props, &again.body), PROJECTED);
}

#[test]
fn offline_edit_by_text_replacement() {
    // scenario.js section 2: Ana edits the projected file as text.
    let edited = PROJECTED
        .replace(
            "Intro paragraph about the pipeline.",
            "Intro: how one Notion workspace runs the whole channel.",
        )
        .replace(
            "Notion died during filming today.",
            "Notion went down mid-recording, twice.",
        )
        .replace("status: to stream", "status: in progress")
        .replace(
            "tags:\n  - ai\n  - tooling",
            "tags:\n  - ai\n  - tooling\n  - notion",
        );
    let before = parse(PROJECTED);
    let after = parse(&edited);
    assert_eq!(
        after.props["status"],
        PropValue::String("in progress".into())
    );
    assert_eq!(
        after.props["tags"],
        PropValue::from(vec!["ai", "tooling", "notion"])
    );
    let edits = line_diff(&before.body, &after.body);
    assert_eq!(edits.len(), 2, "two separate paragraphs changed");
    assert_eq!(apply_line_diff(&before.body, &edits), after.body);
    assert_eq!(echo(&edited), edited);
}

#[test]
fn agent_writes_crlf() {
    // scenario.js section 3 and loro-sync C2/C2b: an agent appends a section,
    // edits a line and saves with CRLF. The result is LF again.
    let agent = format!("{PROJECTED}\n## Sponsor slot\n\nG2I read at 2:10.\n")
        .replace("- angry face", "- angry face, red background")
        .replace("type: topic", "type: topic\nstatus2: done")
        .replace('\n', "\r\n");
    let p = parse(&agent);
    assert_eq!(p.error, None);
    assert!(!p.body.contains('\r'));
    assert_eq!(p.props["status2"], PropValue::String("done".into()));
    let out = project(&p.props, &p.body);
    assert!(!out.contains('\r'));
    assert!(out.contains("angry face, red background"));
    let base = parse(PROJECTED);
    let edits = line_diff(&base.body, &p.body);
    assert_eq!(apply_line_diff(&base.body, &edits), p.body);
}

#[test]
fn restoring_one_paragraph_is_a_one_line_edit() {
    // scenario.js section 5: put back an older sentence, keep everything else.
    let current = PROJECTED.replace(
        "Notion died during filming today.",
        "Notion went down mid-recording, twice.",
    );
    let restored = PROJECTED.to_string();
    let a = parse(&current);
    let b = parse(&restored);
    let edits = line_diff(&a.body, &b.body);
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].delete_lines, 1);
    assert_eq!(
        edits[0].insert,
        vec!["Notion died during filming today.\n".to_string()]
    );
}

#[test]
fn bridge_adds_id_to_new_file() {
    // loro-sync setup: a file without an id gets one written into its frontmatter.
    let body = "# Note\n\nLine one.\nLine two.\n";
    let file = format!("---\ntype: note\ntags: [work]\n---\n{body}");
    let mut p = parse(&file);
    assert!(!p.props.contains_key("id"));
    p.props
        .insert("id".into(), PropValue::String("mt3k9c0a1b2c3d4e".into()));
    let out = project(&p.props, &p.body);
    assert_eq!(
        out,
        format!("---\nid: mt3k9c0a1b2c3d4e\ntype: note\ntags:\n  - work\n---\n{body}")
    );
    assert_eq!(
        parse(&out).props["id"],
        PropValue::String("mt3k9c0a1b2c3d4e".into())
    );
}

#[test]
fn files_from_git_clone_are_already_normalised() {
    // loro-sync G: the same bytes on two machines project to the same bytes.
    for text in [
        "---\nid: from-git-0001\ntitle: Cloned\n---\n# Cloned from git\n\nSame bytes on both machines.\n",
        "---\nid: from-git-0002\n---\nVersion A of a file that differs between clones.\n",
        "---\nid: d0042\n---\nbody 42\n",
    ] {
        assert_eq!(echo(text), text);
    }
}

#[test]
fn file_without_frontmatter_is_unchanged() {
    for text in [
        "",
        "\n",
        "Just text",
        "# Title\n\nBody\n",
        "---\nnot closed\n",
        "--- \nx\n---\n",
    ] {
        assert_eq!(echo(text), text);
    }
}

#[test]
fn invalid_frontmatter_is_kept_byte_for_byte() {
    // loro-sync lib.js returns the whole text as the body when YAML.parse throws.
    let text = "---\nid: x\nstatus: [oops\n---\n# Body\n";
    let p = parse(text);
    assert!(p.error.is_some());
    assert!(p.props.is_empty());
    assert_eq!(p.body, text);
    assert_eq!(project(&p.props, &p.body), text);
}

#[test]
fn extract_on_the_spike_note() {
    let e = extract(&parse(PROJECTED));
    assert_eq!(e.title.as_deref(), Some("Why I still use Notion"));
    assert_eq!(e.links.len(), 1);
    assert_eq!(e.links[0].target, "Theo");
    assert_eq!(e.links[0].prop.as_deref(), Some("owner"));
    let tags: Vec<_> = e.tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(tags, vec!["ai", "tooling"]);
}
