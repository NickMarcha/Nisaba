//! Links, tags, tasks and the title found in a parsed file.

use serde::{Deserialize, Serialize};

use crate::frontmatter::Parsed;
use crate::value::PropValue;

/// What [`extract`] found in a file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Extracted {
    pub links: Vec<Link>,
    pub tags: Vec<Tag>,
    pub tasks: Vec<Task>,
    /// Text of the first `# ` heading in the body.
    pub title: Option<String>,
}

/// A wikilink: `[[target]]`, `[[target|alias]]`, `[[target#heading]]` or
/// an embed `![[target]]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    /// The note name or path as written, trimmed.
    pub target: String,
    pub heading: Option<String>,
    pub alias: Option<String>,
    pub embed: bool,
    /// 1-based line in the body. `None` for links in properties.
    pub line: Option<usize>,
    /// The property the link was found in. `None` for links in the body.
    pub prop: Option<String>,
}

/// A tag, without the leading `#`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tag {
    pub name: String,
    /// 1-based line in the body. `None` for tags from the `tags` property.
    pub line: Option<usize>,
}

/// A checklist item: `- [ ] text` or `- [x] text`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    /// 1-based line in the body.
    pub line: usize,
    pub checked: bool,
    pub text: String,
}

/// Find links, tags, tasks and the title.
///
/// Body rules:
/// - Fenced code blocks (```` ``` ```` or `~~~`, at any indentation) and
///   inline code spans are skipped. Indented code blocks are not detected,
///   because list continuation lines look the same.
/// - A tag is `#` at the start of a line or after whitespace, followed by
///   letters, digits, `_`, `-` or `/`, with at least one character that is
///   not a digit. Heading markers are not tags; tags inside heading text are.
/// - Links with an empty target, such as `[[#Heading]]`, are skipped.
/// - The title is the first ATX heading of level 1 (`# Title`). Setext
///   headings (`Title` underlined with `===`) are not detected.
///
/// Properties: wikilinks are collected from every string value, list item
/// and nested YAML value. Tags also come from the `tags` property, as a list
/// or as a string separated by commas or spaces.
pub fn extract(parsed: &Parsed) -> Extracted {
    let mut out = Extracted::default();
    let mut fence: Option<(char, usize)> = None;

    for (i, line) in parsed.body.split('\n').enumerate() {
        let n = i + 1;
        if let Some((ch, len)) = fence {
            if is_fence_close(line, ch, len) {
                fence = None;
            }
            continue;
        }
        if let Some(open) = fence_open(line) {
            fence = Some(open);
            continue;
        }

        let masked = mask_code_spans(line);
        if out.title.is_none() {
            out.title = h1_text(line);
        }
        if let Some(task) = task_item(line, n) {
            out.tasks.push(task);
        }
        let masked = find_links(&masked, Some(n), None, &mut out.links);
        find_tags(&masked, n, &mut out.tags);
    }

    for (key, value) in &parsed.props {
        prop_links(key, value, &mut out.links);
    }
    if let Some(value) = parsed.props.get("tags") {
        prop_tags(value, &mut out.tags);
    }
    out
}

fn leading_spaces(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

fn fence_open(line: &str) -> Option<(char, usize)> {
    let rest = line.trim_start_matches([' ', '\t']);
    let ch = rest.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let len = rest.chars().take_while(|c| *c == ch).count();
    if len < 3 {
        return None;
    }
    // A backtick fence's info string may not contain backticks.
    if ch == '`' && rest[len..].contains('`') {
        return None;
    }
    Some((ch, len))
}

fn is_fence_close(line: &str, ch: char, len: usize) -> bool {
    let rest = line.trim_start_matches([' ', '\t']);
    let run = rest.chars().take_while(|c| *c == ch).count();
    run >= len && rest[run..].trim().is_empty()
}

/// Replace inline code spans (and their backticks) with spaces, keeping byte
/// positions.
fn mask_code_spans(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = bytes.to_vec();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'`' => {
                let start = i;
                while i < bytes.len() && bytes[i] == b'`' {
                    i += 1;
                }
                let n = i - start;
                if let Some(end) = find_backtick_run(bytes, i, n) {
                    out[start..end + n].fill(b' ');
                    i = end + n;
                }
            }
            _ => i += 1,
        }
    }
    // Only whole UTF-8 sequences were replaced, by ASCII spaces.
    String::from_utf8(out).expect("masking keeps UTF-8 valid")
}

fn find_backtick_run(bytes: &[u8], from: usize, n: usize) -> Option<usize> {
    let mut i = from;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            if i - start == n {
                return Some(start);
            }
        } else {
            i += 1;
        }
    }
    None
}

fn h1_text(line: &str) -> Option<String> {
    if leading_spaces(line) > 3 || line.starts_with('\t') {
        return None;
    }
    let rest = line.trim_start_matches(' ').strip_prefix('#')?;
    if !(rest.is_empty() || rest.starts_with([' ', '\t'])) {
        return None;
    }
    let mut text = rest.trim();
    // Optional closing sequence: `# Title ##`.
    let without = text.trim_end_matches('#');
    if without.is_empty() || without.ends_with([' ', '\t']) {
        text = without.trim_end();
    }
    Some(text.to_string())
}

fn task_item(line: &str, n: usize) -> Option<Task> {
    let rest = line.trim_start_matches([' ', '\t']);
    let after_marker = if let Some(r) = rest.strip_prefix(['-', '*', '+']) {
        r
    } else {
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        if digits == 0 || digits > 9 {
            return None;
        }
        rest[digits..].strip_prefix(['.', ')'])?
    };
    if !after_marker.starts_with([' ', '\t']) {
        return None;
    }
    let r = after_marker
        .trim_start_matches([' ', '\t'])
        .strip_prefix('[')?;
    let mut chars = r.chars();
    let checked = match chars.next()? {
        ' ' => false,
        'x' | 'X' => true,
        _ => return None,
    };
    let r = chars.as_str().strip_prefix(']')?;
    if !(r.is_empty() || r.starts_with([' ', '\t'])) {
        return None;
    }
    Some(Task {
        line: n,
        checked,
        text: r.trim().to_string(),
    })
}

/// Find wikilinks in `text` and return it with the links masked, so `#` in
/// `[[note#heading]]` is not read as a tag.
fn find_links(
    text: &str,
    line: Option<usize>,
    prop: Option<&str>,
    links: &mut Vec<Link>,
) -> String {
    let mut masked = text.to_string();
    let mut from = 0;
    while let Some(open) = text[from..].find("[[").map(|i| from + i) {
        let inner_start = open + 2;
        let Some(close) = text[inner_start..].find("]]").map(|i| inner_start + i) else {
            break;
        };
        let inner = &text[inner_start..close];
        if inner.contains("[[") || inner.contains('\n') {
            from = inner_start;
            continue;
        }
        let embed = open > 0 && text.as_bytes()[open - 1] == b'!';
        let (target_part, alias) = match inner.find('|') {
            Some(i) => (&inner[..i], Some(inner[i + 1..].trim().to_string())),
            None => (inner, None),
        };
        // Inside Markdown tables the pipe is escaped: `[[note\|alias]]`.
        let target_part = target_part.strip_suffix('\\').unwrap_or(target_part);
        let (target, heading) = match target_part.find('#') {
            Some(i) => (
                &target_part[..i],
                Some(target_part[i + 1..].trim().to_string()),
            ),
            None => (target_part, None),
        };
        let target = target.trim();
        if !target.is_empty() {
            links.push(Link {
                target: target.to_string(),
                heading,
                alias,
                embed,
                line,
                prop: prop.map(str::to_string),
            });
        }
        masked.replace_range(open..close + 2, &" ".repeat(close + 2 - open));
        from = close + 2;
    }
    masked
}

fn is_tag_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '/')
}

/// Heading markers need no special case: in `## Sub` the first `#` is
/// followed by `#`, which is not a tag character, and the second is not
/// after whitespace.
fn find_tags(line: &str, n: usize, tags: &mut Vec<Tag>) {
    let mut prev: Option<char> = None;
    let mut iter = line.char_indices().peekable();
    while let Some((i, c)) = iter.next() {
        let at_boundary = prev.is_none_or(char::is_whitespace);
        prev = Some(c);
        if c != '#' || !at_boundary {
            continue;
        }
        let rest = &line[i + 1..];
        let len: usize = rest
            .chars()
            .take_while(|c| is_tag_char(*c))
            .map(char::len_utf8)
            .sum();
        let name = &rest[..len];
        if name.is_empty() || name.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        tags.push(Tag {
            name: name.to_string(),
            line: Some(n),
        });
        while iter.peek().is_some_and(|(j, _)| *j <= i + len) {
            prev = iter.next().map(|(_, c)| c);
        }
    }
}

fn prop_links(key: &str, value: &PropValue, links: &mut Vec<Link>) {
    match value {
        PropValue::String(s) | PropValue::Yaml(s) => {
            find_links(s, None, Some(key), links);
        }
        PropValue::List(items) => {
            for item in items {
                prop_links(key, item, links);
            }
        }
        _ => {}
    }
}

fn prop_tags(value: &PropValue, tags: &mut Vec<Tag>) {
    let mut add = |s: &str| {
        let name = s.trim().trim_start_matches('#');
        if !name.is_empty() {
            tags.push(Tag {
                name: name.to_string(),
                line: None,
            });
        }
    };
    match value {
        PropValue::String(s) => s.split([',', ' ']).for_each(&mut add),
        PropValue::List(items) => {
            for item in items {
                match item {
                    PropValue::String(s) => add(s),
                    PropValue::Int(i) => add(&i.to_string()),
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse;

    fn link(target: &str, line: usize) -> Link {
        Link {
            target: target.into(),
            heading: None,
            alias: None,
            embed: false,
            line: Some(line),
            prop: None,
        }
    }

    #[test]
    fn body_wikilinks() {
        let p = parse(
            "See [[Alice]] and [[Bob|Robert]].\n\n![[diagram.png]] [[Notes#Plan]] [[ spaced ]]\n",
        );
        let e = extract(&p);
        assert_eq!(
            e.links,
            vec![
                link("Alice", 1),
                Link {
                    alias: Some("Robert".into()),
                    ..link("Bob", 1)
                },
                Link {
                    embed: true,
                    ..link("diagram.png", 3)
                },
                Link {
                    heading: Some("Plan".into()),
                    ..link("Notes", 3)
                },
                link("spaced", 3),
            ]
        );
    }

    #[test]
    fn links_skip_code_and_empty_targets() {
        let p = parse("`[[NotALink]]` [[#Local heading]]\n```\n[[InFence]]\n```\n[[Real|a\\|b]]\n| [[Table\\|alias]] |\n");
        let e = extract(&p);
        let targets: Vec<_> = e
            .links
            .iter()
            .map(|l| (l.target.as_str(), l.line))
            .collect();
        assert_eq!(targets, vec![("Real", Some(5)), ("Table", Some(6))]);
        assert_eq!(e.links[1].alias.as_deref(), Some("alias"));
    }

    #[test]
    fn property_wikilinks() {
        let p = parse("---\nid: x\nowner: \"[[Theo]]\"\nsponsors:\n  - \"[[G2I]]\"\n  - plain\nmeta:\n  by: \"[[Ana]]\"\n---\n");
        let e = extract(&p);
        let found: Vec<_> = e
            .links
            .iter()
            .map(|l| (l.target.as_str(), l.prop.as_deref(), l.line))
            .collect();
        assert_eq!(
            found,
            vec![
                ("Theo", Some("owner"), None),
                ("G2I", Some("sponsors"), None),
                ("Ana", Some("meta"), None)
            ]
        );
    }

    #[test]
    fn tags() {
        let body = "# Heading #intitle\n#start and #mid-dle, #nested/tag #123 #1a\nurl.com/#frag a#b `#code` [[n#h]]\n## Sub\n```\n#fenced\n```\n\\#escaped #émoji_ok\n";
        let p = parse(body);
        let e = extract(&p);
        let names: Vec<_> = e.tags.iter().map(|t| (t.name.as_str(), t.line)).collect();
        assert_eq!(
            names,
            vec![
                ("intitle", Some(1)),
                ("start", Some(2)),
                ("mid-dle", Some(2)),
                ("nested/tag", Some(2)),
                ("1a", Some(2)),
                ("émoji_ok", Some(8)),
            ]
        );
    }

    #[test]
    fn tags_from_property() {
        let e = extract(&parse(
            "---\ntags:\n  - ai\n  - \"#tooling\"\n---\nBody #inline\n",
        ));
        let names: Vec<_> = e.tags.iter().map(|t| (t.name.as_str(), t.line)).collect();
        assert_eq!(
            names,
            vec![("inline", Some(1)), ("ai", None), ("tooling", None)]
        );
        let e = extract(&parse("---\ntags: a, b c\n---\n"));
        let names: Vec<_> = e.tags.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["a", "b", "c"]);
    }

    #[test]
    fn tasks() {
        let body = "- [ ] open task\n- [x] done task\n  * [X] nested done\n1. [ ] numbered\n- [-] other state\n- [ ]\n-[ ] no space\n```\n- [ ] in code\n```\n- normal item\n";
        let e = extract(&parse(body));
        assert_eq!(
            e.tasks,
            vec![
                Task {
                    line: 1,
                    checked: false,
                    text: "open task".into()
                },
                Task {
                    line: 2,
                    checked: true,
                    text: "done task".into()
                },
                Task {
                    line: 3,
                    checked: true,
                    text: "nested done".into()
                },
                Task {
                    line: 4,
                    checked: false,
                    text: "numbered".into()
                },
                Task {
                    line: 6,
                    checked: false,
                    text: "".into()
                },
            ]
        );
    }

    #[test]
    fn title_is_first_h1() {
        assert_eq!(
            extract(&parse("Intro\n## Sub\n# Real title ##\n# Second\n"))
                .title
                .as_deref(),
            Some("Real title")
        );
        assert_eq!(
            extract(&parse(
                "```\n# not a title\n```\n#notitle\n    # indented code\n"
            ))
            .title,
            None
        );
        assert_eq!(
            extract(&parse("---\nid: x\n---\n# Why I still use Notion\n"))
                .title
                .as_deref(),
            Some("Why I still use Notion")
        );
        assert_eq!(extract(&parse("# C#\n")).title.as_deref(), Some("C#"));
    }

    #[test]
    fn tilde_fence_needs_matching_close() {
        let e = extract(&parse("~~~~\n```\n#notag\n~~~\n#stillnot\n~~~~\n#yes\n"));
        let names: Vec<_> = e.tags.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["yes"]);
    }
}
