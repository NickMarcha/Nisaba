//! `parse` and `project`: Markdown text to properties and body, and back.

use saphyr::{LoadableYamlNode, ScalarOwned, YamlOwned};
use serde::{Deserialize, Serialize};

use crate::value::{PropValue, Props};

/// A Markdown file split into frontmatter properties and body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Parsed {
    pub props: Props,
    /// Everything after the closing `---` line, with LF line endings.
    pub body: String,
    /// Set when the file has a frontmatter block that could not be read.
    /// `props` is then empty and `body` is the whole file, so nothing is lost.
    /// Hosts should show the error and not apply this result to an existing
    /// document, since that would delete its properties.
    #[serde(default)]
    pub error: Option<ParseError>,
}

/// Why a frontmatter block could not be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParseError {
    pub message: String,
    /// 1-based line in the file, when known.
    pub line: Option<usize>,
    /// 1-based column, when known.
    pub column: Option<usize>,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.line, self.column) {
            (Some(l), Some(c)) => write!(f, "line {l}, column {c}: {}", self.message),
            (Some(l), None) => write!(f, "line {l}: {}", self.message),
            _ => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for ParseError {}

impl ParseError {
    fn msg(message: impl Into<String>) -> Self {
        ParseError {
            message: message.into(),
            line: None,
            column: None,
        }
    }
}

/// Replace CRLF with LF. Lone CR characters are left alone.
pub fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n")
}

/// Split normalised text into `(frontmatter YAML, body)`.
///
/// Frontmatter is present when the text starts with a `---` line and a later
/// line is exactly `---`. The YAML is everything between the two, and the body
/// starts after the closing line's newline.
fn split(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix("---\n")?;
    let mut pos = 0;
    loop {
        let end = rest[pos..].find('\n').map(|i| pos + i);
        let line = &rest[pos..end.unwrap_or(rest.len())];
        if line == "---" {
            let body = end.map_or("", |e| &rest[e + 1..]);
            return Some((&rest[..pos], body));
        }
        pos = end? + 1;
    }
}

/// Parse a Markdown file.
///
/// CRLF becomes LF and a leading byte order mark is dropped before anything
/// else. See [`Parsed`] for what happens with frontmatter that is not valid.
pub fn parse(markdown: &str) -> Parsed {
    let mut text = normalize_newlines(markdown);
    if text.starts_with('\u{feff}') {
        text.drain(..'\u{feff}'.len_utf8());
    }
    let Some((yaml, body)) = split(&text) else {
        return Parsed {
            props: Props::new(),
            body: text,
            error: None,
        };
    };
    match yaml_to_props(yaml) {
        Ok(props) => Parsed {
            props,
            body: body.to_string(),
            error: None,
        },
        Err(mut error) => {
            // YAML line 1 is file line 2, after the opening `---`.
            error.line = error.line.map(|l| l + 1);
            Parsed {
                props: Props::new(),
                body: text,
                error: Some(error),
            }
        }
    }
}

/// Write properties and body as a Markdown file.
///
/// The output is deterministic: `id` first, then the other keys sorted by
/// byte order, block-style lists, strings quoted only when needed, LF line
/// endings. With no properties there is no frontmatter block, except in one
/// case: if the body itself starts with valid frontmatter, an empty
/// `---\n---\n` block is written first so the body survives the round trip.
/// A body that starts with something shaped like frontmatter but not valid
/// YAML is written as is; it reads back with the same body and `error` set.
pub fn project(props: &Props, body: &str) -> String {
    if props.is_empty() {
        if body_needs_guard(body) {
            return format!("---\n---\n{body}");
        }
        return body.to_string();
    }
    let mut keys: Vec<&String> = props.keys().collect();
    keys.sort_by(|a, b| match (a.as_str(), b.as_str()) {
        ("id", "id") => std::cmp::Ordering::Equal,
        ("id", _) => std::cmp::Ordering::Less,
        (_, "id") => std::cmp::Ordering::Greater,
        _ => a.cmp(b),
    });
    let entries: Vec<(String, Node)> = keys
        .into_iter()
        .map(|k| (k.clone(), Node::from_prop(&props[k])))
        .collect();
    let mut out = String::from("---\n");
    for line in map_lines(&entries) {
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str("---\n");
    out.push_str(body);
    out
}

fn body_needs_guard(body: &str) -> bool {
    if body.starts_with('\u{feff}') {
        return true;
    }
    let text = normalize_newlines(body);
    split(&text).is_some_and(|(yaml, _)| yaml_to_props(yaml).is_ok())
}

// ---------------------------------------------------------------------------
// YAML to properties

/// Internal tree used both for reading YAML and for writing it, so that the
/// two directions share one set of rules.
#[derive(Debug, Clone, PartialEq)]
enum Node {
    /// Only scalar `PropValue` variants.
    Scalar(PropValue),
    Seq(Vec<Node>),
    Map(Vec<(String, Node)>),
}

impl Node {
    fn has_map(&self) -> bool {
        match self {
            Node::Scalar(_) => false,
            Node::Seq(items) => items.iter().any(Node::has_map),
            Node::Map(_) => true,
        }
    }

    /// Convert to a property value. Anything containing a map becomes
    /// [`PropValue::Yaml`].
    fn into_prop(self) -> PropValue {
        if self.has_map() {
            return PropValue::Yaml(yaml_text(&self));
        }
        match self {
            Node::Scalar(v) => v,
            Node::Seq(items) => PropValue::List(items.into_iter().map(Node::into_prop).collect()),
            Node::Map(_) => unreachable!("handled by has_map"),
        }
    }

    fn from_prop(value: &PropValue) -> Node {
        match value {
            PropValue::List(items) => Node::Seq(items.iter().map(Node::from_prop).collect()),
            PropValue::Yaml(text) => match load_one(text) {
                Ok(Some(yaml)) => {
                    yaml_to_node(yaml).unwrap_or_else(|_| Node::Scalar(value_as_string(text)))
                }
                _ => Node::Scalar(value_as_string(text)),
            },
            scalar => Node::Scalar(scalar.clone()),
        }
    }
}

fn value_as_string(text: &str) -> PropValue {
    PropValue::String(text.to_string())
}

/// Load YAML text that should hold at most one document.
fn load_one(yaml: &str) -> Result<Option<YamlOwned>, ParseError> {
    let docs = YamlOwned::load_from_str(yaml).map_err(|e| ParseError {
        message: e.info().to_string(),
        line: Some(e.marker().line()),
        column: Some(e.marker().col() + 1),
    })?;
    let mut docs = docs.into_iter();
    let first = docs.next();
    if docs.next().is_some() {
        return Err(ParseError::msg(
            "frontmatter holds more than one YAML document",
        ));
    }
    Ok(first)
}

/// The entries of a YAML mapping, such as the text of a [`PropValue::Yaml`],
/// each converted the way frontmatter values are (nested maps become
/// [`PropValue::Yaml`] again). `None` when the text is not a mapping.
pub(crate) fn yaml_map_entries(yaml: &str) -> Option<Vec<(String, PropValue)>> {
    match yaml_to_node(load_one(yaml).ok()??).ok()? {
        Node::Map(entries) => Some(
            entries
                .into_iter()
                .map(|(k, node)| (k, node.into_prop()))
                .collect(),
        ),
        _ => None,
    }
}

/// The items of a YAML sequence, such as the text of a [`PropValue::Yaml`]
/// holding a list of maps, converted the same way. `None` when the text is
/// not a sequence.
pub(crate) fn yaml_seq_items(yaml: &str) -> Option<Vec<PropValue>> {
    match yaml_to_node(load_one(yaml).ok()??).ok()? {
        Node::Seq(items) => Some(items.into_iter().map(Node::into_prop).collect()),
        _ => None,
    }
}

/// A mapping as the text of a [`PropValue::Yaml`], in the normalised style
/// that `parse` gives for the same mapping in a file.
pub(crate) fn map_yaml_text(entries: &[(String, PropValue)]) -> String {
    let node = Node::Map(
        entries
            .iter()
            .map(|(k, v)| (k.clone(), Node::from_prop(v)))
            .collect(),
    );
    yaml_text(&node)
}

fn yaml_to_props(yaml: &str) -> Result<Props, ParseError> {
    let Some(doc) = load_one(yaml)? else {
        return Ok(Props::new());
    };
    match yaml_to_node(doc)? {
        Node::Scalar(PropValue::Null) => Ok(Props::new()),
        Node::Map(entries) => {
            let mut props = Props::with_capacity(entries.len());
            for (key, node) in entries {
                if props.contains_key(&key) {
                    return Err(ParseError::msg(format!("duplicate key {key:?}")));
                }
                props.insert(key, node.into_prop());
            }
            Ok(props)
        }
        _ => Err(ParseError::msg(
            "frontmatter is not a mapping of keys to values",
        )),
    }
}

fn yaml_to_node(yaml: YamlOwned) -> Result<Node, ParseError> {
    Ok(match yaml {
        YamlOwned::Value(scalar) => Node::Scalar(scalar_to_prop(scalar)),
        YamlOwned::Representation(text, _, _) => Node::Scalar(PropValue::String(text)),
        YamlOwned::Tagged(_, inner) => yaml_to_node(*inner)?,
        YamlOwned::Sequence(items) => Node::Seq(
            items
                .into_iter()
                .map(yaml_to_node)
                .collect::<Result<_, _>>()?,
        ),
        YamlOwned::Mapping(map) => {
            let mut entries: Vec<(String, Node)> = Vec::with_capacity(map.len());
            for (k, v) in map {
                let key = key_to_string(k)?;
                if entries.iter().any(|(existing, _)| *existing == key) {
                    return Err(ParseError::msg(format!("duplicate key {key:?}")));
                }
                entries.push((key, yaml_to_node(v)?));
            }
            Node::Map(entries)
        }
        YamlOwned::Alias(_) => return Err(ParseError::msg("unresolved YAML alias")),
        YamlOwned::BadValue => return Err(ParseError::msg("value does not match its YAML tag")),
    })
}

fn scalar_to_prop(scalar: ScalarOwned) -> PropValue {
    match scalar {
        ScalarOwned::Null => PropValue::Null,
        ScalarOwned::Boolean(b) => PropValue::Bool(b),
        ScalarOwned::Integer(i) => PropValue::Int(i),
        ScalarOwned::FloatingPoint(f) => PropValue::Float(f.into_inner()),
        ScalarOwned::String(s) => PropValue::String(s),
    }
}

/// Keys are always strings in the data model. `2024: x` gives the key `"2024"`.
fn key_to_string(key: YamlOwned) -> Result<String, ParseError> {
    match yaml_to_node(key)? {
        Node::Scalar(v) => Ok(match v {
            PropValue::String(s) => s,
            PropValue::Int(i) => i.to_string(),
            PropValue::Float(f) => float_text(f),
            PropValue::Bool(b) => b.to_string(),
            PropValue::Null => "null".to_string(),
            PropValue::List(_) | PropValue::Yaml(_) => unreachable!("scalar node"),
        }),
        _ => Err(ParseError::msg(
            "mapping keys must be plain values, not lists or maps",
        )),
    }
}

// ---------------------------------------------------------------------------
// Writing YAML

/// Text for a [`PropValue::Yaml`]: block YAML for a collection, `{}` for an
/// empty map.
fn yaml_text(node: &Node) -> String {
    match node {
        Node::Map(entries) if entries.is_empty() => "{}".to_string(),
        Node::Seq(items) if items.is_empty() => "[]".to_string(),
        Node::Scalar(v) => scalar_text(v),
        Node::Seq(items) => seq_lines(items).join("\n"),
        Node::Map(entries) => map_lines(entries).join("\n"),
    }
}

/// Any value as YAML text in the normalised style.
pub(crate) fn value_yaml_text(value: &PropValue) -> String {
    yaml_text(&Node::from_prop(value))
}

const INDENT: &str = "  ";

fn map_lines(entries: &[(String, Node)]) -> Vec<String> {
    let mut out = Vec::new();
    for (key, value) in entries {
        let key = quote_if_needed(key);
        match value {
            Node::Scalar(PropValue::Null) => out.push(format!("{key}:")),
            Node::Scalar(v) => out.push(format!("{key}: {}", scalar_text(v))),
            Node::Seq(items) if items.is_empty() => out.push(format!("{key}: []")),
            Node::Map(entries) if entries.is_empty() => out.push(format!("{key}: {{}}")),
            Node::Seq(items) => {
                out.push(format!("{key}:"));
                out.extend(seq_lines(items).into_iter().map(|l| format!("{INDENT}{l}")));
            }
            Node::Map(entries) => {
                out.push(format!("{key}:"));
                out.extend(
                    map_lines(entries)
                        .into_iter()
                        .map(|l| format!("{INDENT}{l}")),
                );
            }
        }
    }
    out
}

fn seq_lines(items: &[Node]) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        let inner = match item {
            Node::Scalar(v) => {
                out.push(format!("- {}", scalar_text(v)));
                continue;
            }
            Node::Seq(items) if items.is_empty() => {
                out.push("- []".to_string());
                continue;
            }
            Node::Map(entries) if entries.is_empty() => {
                out.push("- {}".to_string());
                continue;
            }
            Node::Seq(items) => seq_lines(items),
            Node::Map(entries) => map_lines(entries),
        };
        for (i, line) in inner.into_iter().enumerate() {
            let prefix = if i == 0 { "- " } else { INDENT };
            out.push(format!("{prefix}{line}"));
        }
    }
    out
}

fn scalar_text(value: &PropValue) -> String {
    match value {
        PropValue::String(s) => quote_if_needed(s),
        PropValue::Int(i) => i.to_string(),
        PropValue::Float(f) => float_text(*f),
        PropValue::Bool(b) => b.to_string(),
        PropValue::Null => "null".to_string(),
        // Only reached for hand-built values; `Node::from_prop` handles these.
        PropValue::List(_) | PropValue::Yaml(_) => yaml_text(&Node::from_prop(value)),
    }
}

/// Shortest text that reads back as the same `f64`, always with a `.` or an
/// exponent so it is not read as an integer.
fn float_text(f: f64) -> String {
    if f.is_nan() {
        ".nan".to_string()
    } else if f.is_infinite() {
        if f > 0.0 { ".inf" } else { "-.inf" }.to_string()
    } else {
        // `{:?}` gives `1.0`, `0.1`, `1e-7`, `1e300`.
        format!("{f:?}")
    }
}

/// Write a string as a plain scalar if that reads back as the same string in
/// YAML 1.2 and would not be read as something else by a YAML 1.1 reader.
/// Otherwise write it double-quoted.
pub(crate) fn quote_if_needed(s: &str) -> String {
    if plain_is_safe(s) {
        s.to_string()
    } else {
        double_quoted(s)
    }
}

fn plain_is_safe(s: &str) -> bool {
    let Some(first) = s.chars().next() else {
        return false;
    };
    let last = s.chars().next_back().unwrap_or(first);
    if first.is_whitespace() || last.is_whitespace() || s.chars().any(needs_escape) {
        return false;
    }
    // Indicator characters that start flow collections, anchors, tags,
    // comments, block scalars, quotes and directives.
    if "[]{},#&*!|>'\"%@`".contains(first) {
        return false;
    }
    let mut chars = s.chars();
    if let (Some(c), next) = (chars.next(), chars.next()) {
        if "-?:".contains(c) && next.is_none_or(|n| n == ' ') {
            return false;
        }
    }
    if s.starts_with("---") || s.starts_with("...") || s == "<<" || s == "=" {
        return false;
    }
    if s.contains(": ") || s.contains(" #") || s.ends_with(':') {
        return false;
    }
    if is_yaml11_special(s) || looks_numeric(s) {
        return false;
    }
    // Last check: ask the parser.
    matches!(
        YamlOwned::load_from_str(s).as_deref(),
        Ok([YamlOwned::Value(ScalarOwned::String(v))]) if v == s
    )
}

/// Booleans and nulls in YAML 1.1 and 1.2. Obsidian and many tools read
/// `yes`, `no`, `on` and `off` as booleans, so they are quoted too.
fn is_yaml11_special(s: &str) -> bool {
    matches!(
        s,
        "~" | "null"
            | "Null"
            | "NULL"
            | "y"
            | "Y"
            | "yes"
            | "Yes"
            | "YES"
            | "n"
            | "N"
            | "no"
            | "No"
            | "NO"
            | "true"
            | "True"
            | "TRUE"
            | "false"
            | "False"
            | "FALSE"
            | "on"
            | "On"
            | "ON"
            | "off"
            | "Off"
            | "OFF"
    )
}

/// Anything a YAML 1.1 or 1.2 reader might take as a number: decimal, hex,
/// octal, binary, underscores, sexagesimal (`12:30`), floats, `.inf`, `.nan`.
/// Dates such as `2026-12-10` are not numbers and stay plain.
fn looks_numeric(s: &str) -> bool {
    let t = s.strip_prefix(['+', '-']).unwrap_or(s);
    if t.is_empty() {
        return false;
    }
    let lower = t.to_ascii_lowercase();
    if lower == ".inf" || lower == ".nan" {
        return true;
    }
    for prefix in ["0x", "0o", "0b"] {
        if let Some(digits) = lower.strip_prefix(prefix) {
            return !digits.is_empty() && digits.chars().all(|c| c.is_ascii_hexdigit() || c == '_');
        }
    }
    let (mantissa, exponent) = match lower.find('e') {
        Some(i) => (&lower[..i], Some(&lower[i + 1..])),
        None => (lower.as_str(), None),
    };
    let mantissa_ok = mantissa.chars().any(|c| c.is_ascii_digit())
        && mantissa
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '_' | '.' | ':'));
    let exponent_ok = exponent.is_none_or(|e| {
        let e = e.strip_prefix(['+', '-']).unwrap_or(e);
        !e.is_empty() && e.chars().all(|c| c.is_ascii_digit())
    });
    mantissa_ok && exponent_ok
}

/// Characters that must be escaped inside double quotes: anything outside the
/// YAML printable set, line and paragraph separators, NEL and the BOM.
fn needs_escape(c: char) -> bool {
    let printable = matches!(c,
        '\u{20}'..='\u{7e}'
        | '\u{a0}'..='\u{d7ff}'
        | '\u{e000}'..='\u{fffd}'
        | '\u{10000}'..='\u{10ffff}');
    !printable || matches!(c, '\u{2028}' | '\u{2029}' | '\u{feff}')
}

fn double_quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            c if needs_escape(c) => {
                let n = c as u32;
                if n <= 0xff {
                    out.push_str(&format!("\\x{n:02x}"));
                } else if n <= 0xffff {
                    out.push_str(&format!("\\u{n:04x}"));
                } else {
                    out.push_str(&format!("\\U{n:08x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(pairs: &[(&str, PropValue)]) -> Props {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    fn s(v: &str) -> PropValue {
        PropValue::String(v.to_string())
    }

    #[test]
    fn no_frontmatter() {
        let p = parse("# Title\n\nText\n");
        assert!(p.props.is_empty());
        assert_eq!(p.body, "# Title\n\nText\n");
        assert_eq!(p.error, None);
    }

    #[test]
    fn simple_frontmatter() {
        let p = parse("---\nid: abc\ntitle: Hello\n---\nBody\n");
        assert_eq!(p.props, props(&[("id", s("abc")), ("title", s("Hello"))]));
        assert_eq!(p.body, "Body\n");
    }

    #[test]
    fn crlf_is_normalised() {
        let p = parse("---\r\nid: abc\r\ntags:\r\n  - a\r\n---\r\nLine 1\r\nLine 2\r\n");
        assert_eq!(p.props["id"], s("abc"));
        assert_eq!(p.props["tags"], PropValue::List(vec![s("a")]));
        assert_eq!(p.body, "Line 1\nLine 2\n");
    }

    #[test]
    fn lone_cr_is_kept() {
        assert_eq!(parse("a\rb\r\n").body, "a\rb\n");
    }

    #[test]
    fn bom_is_dropped() {
        let p = parse("\u{feff}---\nid: x\n---\nBody");
        assert_eq!(p.props["id"], s("x"));
        assert_eq!(p.body, "Body");
    }

    #[test]
    fn closing_line_without_newline() {
        let p = parse("---\nid: x\n---");
        assert_eq!(p.props["id"], s("x"));
        assert_eq!(p.body, "");
    }

    #[test]
    fn empty_frontmatter_block() {
        let p = parse("---\n---\nBody\n");
        assert!(p.props.is_empty());
        assert_eq!(p.body, "Body\n");
        assert_eq!(p.error, None);
        let p = parse("---\n\n---\nBody\n");
        assert!(p.props.is_empty());
        assert_eq!(p.body, "Body\n");
    }

    #[test]
    fn unclosed_frontmatter_is_body() {
        let text = "---\nid: x\nno closing line\n";
        let p = parse(text);
        assert!(p.props.is_empty());
        assert_eq!(p.body, text);
        assert_eq!(p.error, None);
    }

    #[test]
    fn closing_line_must_be_exact() {
        let p = parse("---\na: 1\n----\nb: 2\n---\nBody");
        // `----` is not a closing line, so the YAML continues to the real one.
        // Here that makes the YAML invalid.
        assert!(p.error.is_some());
        let p = parse("---\na: 1\n--- \n");
        assert!(p.props.is_empty());
        assert_eq!(p.body, "---\na: 1\n--- \n");
    }

    #[test]
    fn scalar_types() {
        let p = parse(
            "---\nint: 42\nneg: -7\nfloat: 1.5\nexp: 1e3\nyes_bool: true\nnothing: null\nempty:\n\
             date: 2026-12-10\ntime: 2026-12-10T09:00:00Z\nquoted_num: \"42\"\nhex: 0x1F\ninf: .inf\n---\n",
        );
        assert_eq!(p.error, None);
        assert_eq!(p.props["int"], PropValue::Int(42));
        assert_eq!(p.props["neg"], PropValue::Int(-7));
        assert_eq!(p.props["float"], PropValue::Float(1.5));
        assert_eq!(p.props["exp"], PropValue::Float(1000.0));
        assert_eq!(p.props["yes_bool"], PropValue::Bool(true));
        assert_eq!(p.props["nothing"], PropValue::Null);
        assert_eq!(p.props["empty"], PropValue::Null);
        assert_eq!(p.props["date"], s("2026-12-10"));
        assert_eq!(p.props["time"], s("2026-12-10T09:00:00Z"));
        assert_eq!(p.props["quoted_num"], s("42"));
        assert_eq!(p.props["hex"], PropValue::Int(31));
        assert_eq!(p.props["inf"], PropValue::Float(f64::INFINITY));
    }

    #[test]
    fn yaml11_words_are_strings_when_read() {
        // YAML 1.2 reads these as strings; they are quoted on the way out.
        let p = parse("---\na: yes\nb: off\n---\n");
        assert_eq!(p.props["a"], s("yes"));
        assert_eq!(project(&p.props, ""), "---\na: \"yes\"\nb: \"off\"\n---\n");
    }

    #[test]
    fn lists_flow_and_block() {
        let p = parse(
            "---\ntags: [ai, tooling]\nnums:\n  - 1\n  - 2.5\nnested:\n  - [a, b]\n  - []\n---\n",
        );
        assert_eq!(
            p.props["tags"],
            PropValue::List(vec![s("ai"), s("tooling")])
        );
        assert_eq!(
            p.props["nums"],
            PropValue::List(vec![PropValue::Int(1), PropValue::Float(2.5)])
        );
        assert_eq!(
            p.props["nested"],
            PropValue::List(vec![
                PropValue::List(vec![s("a"), s("b")]),
                PropValue::List(vec![])
            ])
        );
        assert_eq!(
            project(&p.props, ""),
            "---\nnested:\n  - - a\n    - b\n  - []\nnums:\n  - 1\n  - 2.5\ntags:\n  - ai\n  - tooling\n---\n"
        );
    }

    #[test]
    fn nested_maps_are_kept_as_yaml_text() {
        let text = "---\nid: x\nauthor:\n  name: Ana\n  links: [\"[[Ana]]\", b]\nitems:\n  - a: 1\n    b: {}\n  - plain\nempty: {}\n---\n";
        let p = parse(text);
        assert_eq!(p.error, None);
        assert_eq!(
            p.props["author"],
            PropValue::Yaml("name: Ana\nlinks:\n  - \"[[Ana]]\"\n  - b".to_string())
        );
        assert_eq!(
            p.props["items"],
            PropValue::Yaml("- a: 1\n  b: {}\n- plain".to_string())
        );
        assert_eq!(p.props["empty"], PropValue::Yaml("{}".to_string()));
        let out = project(&p.props, &p.body);
        assert_eq!(
            out,
            "---\nid: x\nauthor:\n  name: Ana\n  links:\n    - \"[[Ana]]\"\n    - b\nempty: {}\nitems:\n  - a: 1\n    b: {}\n  - plain\n---\n"
        );
        let again = parse(&out);
        assert_eq!(again.props, p.props);
        assert_eq!(project(&again.props, &again.body), out);
    }

    #[test]
    fn invalid_yaml_keeps_the_file() {
        let text = "---\ntitle: [unclosed\nstatus: done\n---\nBody\n";
        let p = parse(text);
        assert!(p.props.is_empty());
        assert_eq!(p.body, text);
        let err = p.error.expect("error");
        assert!(err.line.is_some());
        // Echo: projecting the result gives the same bytes back.
        assert_eq!(project(&p.props, &p.body), text);
    }

    #[test]
    fn invalid_yaml_with_crlf_returns_normalised_text() {
        let p = parse("---\r\na: [\r\n---\r\nB\r\n");
        assert!(p.error.is_some());
        assert_eq!(p.body, "---\na: [\n---\nB\n");
    }

    #[test]
    fn non_mapping_frontmatter_is_an_error() {
        for text in ["---\n- a\n- b\n---\nx", "---\njust a string\n---\nx"] {
            let p = parse(text);
            assert!(p.error.is_some(), "{text}");
            assert_eq!(p.body, text);
        }
    }

    #[test]
    fn duplicate_keys_are_an_error() {
        let p = parse("---\na: 1\na: 2\n---\n");
        assert!(p.error.is_some());
        let p = parse("---\n1: a\n\"1\": b\n---\n");
        assert!(p.error.is_some());
    }

    #[test]
    fn alias_bomb_is_an_error_not_a_hang() {
        let mut yaml = String::from("a0: &a0 [x, x, x, x, x, x, x, x, x, x]\n");
        for i in 1..12 {
            let refs = vec![format!("*a{}", i - 1); 10].join(", ");
            yaml.push_str(&format!("a{i}: &a{i} [{refs}]\n"));
        }
        let p = parse(&format!("---\n{yaml}---\n"));
        assert!(p.error.is_some());
    }

    #[test]
    fn aliases_and_tags_resolve() {
        let p = parse("---\nbase: &b hello\ncopy: *b\nstr: !!str 123\ncustom: !thing value\n---\n");
        assert_eq!(p.error, None);
        assert_eq!(p.props["copy"], s("hello"));
        assert_eq!(p.props["str"], s("123"));
        assert_eq!(p.props["custom"], s("value"));
    }

    #[test]
    fn non_string_keys_become_strings() {
        let p = parse("---\n2024: year\ntrue: yes\n---\n");
        assert_eq!(p.props["2024"], s("year"));
        assert_eq!(p.props["true"], s("yes"));
        assert_eq!(
            project(&p.props, ""),
            "---\n\"2024\": year\n\"true\": \"yes\"\n---\n"
        );
    }

    #[test]
    fn comments_are_dropped() {
        let p = parse("---\n# a comment\nid: x # trailing\n---\n");
        assert_eq!(p.props, props(&[("id", s("x"))]));
        assert_eq!(project(&p.props, ""), "---\nid: x\n---\n");
    }

    #[test]
    fn project_orders_id_first_then_sorted() {
        let p = props(&[
            ("zeta", s("z")),
            ("Alpha", s("a")),
            ("id", s("01")),
            ("beta", s("b")),
        ]);
        assert_eq!(
            project(&p, "Body\n"),
            "---\nid: \"01\"\nAlpha: a\nbeta: b\nzeta: z\n---\nBody\n"
        );
    }

    #[test]
    fn project_without_props_has_no_block() {
        assert_eq!(project(&Props::new(), "Just text\n"), "Just text\n");
        assert_eq!(project(&Props::new(), ""), "");
    }

    #[test]
    fn project_guards_body_that_looks_like_frontmatter() {
        let body = "---\na: 1\n---\nrest";
        let out = project(&Props::new(), body);
        assert_eq!(out, "---\n---\n---\na: 1\n---\nrest");
        let p = parse(&out);
        assert!(p.props.is_empty());
        assert_eq!(p.body, body);
        // With properties no guard is needed: the first closing line wins.
        let props = props(&[("id", s("x"))]);
        let out = project(&props, body);
        let p = parse(&out);
        assert_eq!(p.body, body);
    }

    #[test]
    fn quoting_edge_cases() {
        let cases: &[(&str, &str)] = &[
            ("[[Alice]]", "\"[[Alice]]\""),
            ("See [[Alice]]", "See [[Alice]]"),
            ("yes", "\"yes\""),
            ("No", "\"No\""),
            ("on", "\"on\""),
            ("OFF", "\"OFF\""),
            ("null", "\"null\""),
            ("~", "\"~\""),
            ("true", "\"true\""),
            ("42", "\"42\""),
            ("-3.5", "\"-3.5\""),
            ("1e5", "\"1e5\""),
            ("0x1F", "\"0x1F\""),
            ("1_000", "\"1_000\""),
            ("12:30", "\"12:30\""),
            (".inf", "\".inf\""),
            (".NaN", "\".NaN\""),
            ("2026-12-10", "2026-12-10"),
            ("2026-12-10T09:00:00Z", "2026-12-10T09:00:00Z"),
            ("- item", "\"- item\""),
            ("-", "\"-\""),
            ("-dash", "-dash"),
            ("key: value", "\"key: value\""),
            ("ends with:", "\"ends with:\""),
            ("a:b", "a:b"),
            ("#tag", "\"#tag\""),
            ("not # comment", "\"not # comment\""),
            ("C#", "C#"),
            ("&anchor", "\"&anchor\""),
            ("*alias", "\"*alias\""),
            ("!tag", "\"!tag\""),
            ("|", "\"|\""),
            (">", "\">\""),
            ("'single'", "\"'single'\""),
            ("\"double\"", "\"\\\"double\\\"\""),
            ("{a}", "\"{a}\""),
            ("@user", "\"@user\""),
            ("`code`", "\"`code`\""),
            ("%x", "\"%x\""),
            ("? q", "\"? q\""),
            ("---", "\"---\""),
            ("...", "\"...\""),
            ("", "\"\""),
            (" leading", "\" leading\""),
            ("trailing ", "\"trailing \""),
            ("two\nlines", "\"two\\nlines\""),
            ("tab\there", "\"tab\\there\""),
            ("back\\slash", "back\\slash"),
            ("bell\u{7}", "\"bell\\x07\""),
            ("sep\u{2028}", "\"sep\\u2028\""),
            ("in progress", "in progress"),
            ("Øyvind ✓", "Øyvind ✓"),
            ("<<", "\"<<\""),
        ];
        for (input, expected) in cases {
            assert_eq!(&quote_if_needed(input), expected, "quoting {input:?}");
            let p = props(&[("k", s(input))]);
            let out = project(&p, "");
            let back = parse(&out);
            assert_eq!(back.error, None, "{out}");
            assert_eq!(back.props, p, "round trip of {input:?} via {out:?}");
        }
    }

    #[test]
    fn number_and_bool_output() {
        let p = props(&[
            ("a", PropValue::Int(-5)),
            ("b", PropValue::Float(1.0)),
            ("c", PropValue::Float(0.1)),
            ("d", PropValue::Float(1e-7)),
            ("e", PropValue::Float(f64::NEG_INFINITY)),
            ("f", PropValue::Bool(false)),
            ("g", PropValue::Null),
            ("h", PropValue::List(vec![])),
            (
                "i",
                PropValue::List(vec![PropValue::Null, PropValue::Bool(true)]),
            ),
        ]);
        let out = project(&p, "");
        assert_eq!(
            out,
            "---\na: -5\nb: 1.0\nc: 0.1\nd: 1e-7\ne: -.inf\nf: false\ng:\nh: []\ni:\n  - null\n  - true\n---\n"
        );
        assert_eq!(parse(&out).props, p);
    }

    #[test]
    fn nan_round_trips_as_nan() {
        let p = props(&[("x", PropValue::Float(f64::NAN))]);
        let out = project(&p, "");
        assert_eq!(out, "---\nx: .nan\n---\n");
        assert!(matches!(parse(&out).props["x"], PropValue::Float(f) if f.is_nan()));
    }

    #[test]
    fn hand_built_yaml_value_is_reformatted() {
        let p = props(&[("m", PropValue::Yaml("{b: 2, a: [x]}".to_string()))]);
        assert_eq!(project(&p, ""), "---\nm:\n  b: 2\n  a:\n    - x\n---\n");
        // Text that is not YAML is written as a string rather than breaking the file.
        let p = props(&[("m", PropValue::Yaml("[broken".to_string()))]);
        assert_eq!(project(&p, ""), "---\nm: \"[broken\"\n---\n");
    }
}
