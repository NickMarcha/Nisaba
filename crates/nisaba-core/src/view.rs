//! Saved views: files with `type: view` that pick, sort and lay out records.
//!
//! ```yaml
//! ---
//! nisaba_view: 1
//! type: view
//! name: Topic board
//! layout: kanban                  # table, kanban or calendar
//! filter:
//!   all:
//!     - type == topic
//!     - any:
//!         - status != done
//!         - priority >= 3
//! columns:                        # visible properties, in order
//!   - file.name
//!   - status
//!   - owner
//! sort:
//!   - release_date desc
//!   - file.name asc
//! group_by: status                # kanban columns
//! date_property: release_date     # calendar
//! ---
//! ```
//!
//! This is Nisaba's own format. `nisaba_view` is its version. Each setting
//! is a top-level key, so two people changing different settings merge
//! cleanly. `columns` and `sort` are lists, which keep their order in the
//! document. `filter` is a nested value, stored as one value and replaced
//! as a whole when edited.
//!
//! `filter` is a group: `all` (every item matches), `any` (at least one) or
//! `not` (none). Items are conditions or other groups. A single condition
//! may be written as text, and a plain list counts as `all`. An empty group
//! does not filter anything out.
//!
//! A condition is `property op value`. Operators: `==`, `!=`, `>`, `>=`,
//! `<`, `<=`, `contains`, `!contains`, `is empty`, `is not empty`. The value
//! may be quoted. A number is compared as a number, anything else as text,
//! so ISO dates compare in date order. On a list property, `==` matches
//! when any item matches. Besides frontmatter keys, a condition or sort can
//! use `file.name`, `file.path`, `file.folder` and `file.tags`.
//!
//! Files without `nisaba_view` are in the provisional format used before
//! version 1 (`filters` as a list of conditions that must all match,
//! `order` and `sort` as comma-separated text). They are read, and hosts
//! write the whole view in version 1 the next time it is saved
//! ([`view_props`], [`OLD_VIEW_KEYS`]).

use serde::{Deserialize, Serialize};

use crate::frontmatter::{map_yaml_text, yaml_map_entries, yaml_seq_items};
use crate::value::{PropValue, Props};

/// The view format version this library reads and writes.
pub const VIEW_FORMAT: i64 = 1;

/// Keys of the provisional format that version 1 does not use. Hosts remove
/// them when they write a view in version 1.
pub const OLD_VIEW_KEYS: &[&str] = &["filters", "order"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    #[default]
    Table,
    Kanban,
    Calendar,
}

impl Layout {
    fn name(self) -> &'static str {
        match self {
            Layout::Table => "table",
            Layout::Kanban => "kanban",
            Layout::Calendar => "calendar",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterOp {
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
    Contains,
    NotContains,
    Empty,
    NotEmpty,
}

impl FilterOp {
    /// The operator as written in a view file.
    pub fn symbol(self) -> &'static str {
        match self {
            FilterOp::Eq => "==",
            FilterOp::Ne => "!=",
            FilterOp::Gt => ">",
            FilterOp::Ge => ">=",
            FilterOp::Lt => "<",
            FilterOp::Le => "<=",
            FilterOp::Contains => "contains",
            FilterOp::NotContains => "!contains",
            FilterOp::Empty => "is empty",
            FilterOp::NotEmpty => "is not empty",
        }
    }

    fn takes_value(self) -> bool {
        !matches!(self, FilterOp::Empty | FilterOp::NotEmpty)
    }
}

/// Longest first, so `>=` is found before `>`.
const OPS: &[(&str, FilterOp)] = &[
    ("is not empty", FilterOp::NotEmpty),
    ("is empty", FilterOp::Empty),
    ("!contains", FilterOp::NotContains),
    ("contains", FilterOp::Contains),
    ("==", FilterOp::Eq),
    ("!=", FilterOp::Ne),
    (">=", FilterOp::Ge),
    ("<=", FilterOp::Le),
    (">", FilterOp::Gt),
    ("<", FilterOp::Lt),
    ("=", FilterOp::Eq),
];

/// One condition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Filter {
    pub property: String,
    pub op: FilterOp,
    pub value: Option<String>,
}

impl Filter {
    /// The condition as a view file holds it.
    pub fn to_text(&self) -> String {
        match &self.value {
            Some(v) if self.op.takes_value() => {
                format!("{} {} {}", self.property, self.op.symbol(), v)
            }
            _ => format!("{} {}", self.property, self.op.symbol()),
        }
    }
}

/// Read one condition. The error says what is wrong in words.
pub fn parse_filter(text: &str) -> Result<Filter, String> {
    let text = text.trim();
    let end = text
        .find(|c: char| c.is_whitespace() || "=!<>".contains(c))
        .unwrap_or(text.len());
    let property = text[..end].to_string();
    if property.is_empty() {
        return Err(format!("filter {text:?} has no property"));
    }
    let rest = text[end..].trim_start();
    let lower = rest.to_ascii_lowercase();
    let Some(&(sym, op)) = OPS.iter().find(|(sym, _)| lower.starts_with(sym)) else {
        return Err(format!("filter {text:?} has no operator such as == or !="));
    };
    let raw = rest[sym.len()..].trim();
    let value = if op.takes_value() {
        if raw.is_empty() {
            return Err(format!("filter {text:?} has no value"));
        }
        let unquoted = [('"', '"'), ('\'', '\'')]
            .iter()
            .find(|(a, b)| raw.len() >= 2 && raw.starts_with(*a) && raw.ends_with(*b))
            .map(|_| &raw[1..raw.len() - 1])
            .unwrap_or(raw);
        Some(unquoted.to_string())
    } else {
        if !raw.is_empty() {
            return Err(format!("filter {text:?} has text after {sym}"));
        }
        None
    };
    Ok(Filter {
        property,
        op,
        value,
    })
}

/// A view's filter: a condition, or a group of filters.
///
/// Serialised as `{"cond": {property, op, value}}`, `{"all": [...]}`,
/// `{"any": [...]}` or `{"not": [...]}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterNode {
    Cond(Filter),
    /// Every item matches.
    All(Vec<FilterNode>),
    /// At least one item matches.
    Any(Vec<FilterNode>),
    /// No item matches.
    Not(Vec<FilterNode>),
}

impl Default for FilterNode {
    fn default() -> Self {
        FilterNode::All(Vec::new())
    }
}

impl FilterNode {
    /// True for a group with nothing in it, which filters nothing out.
    pub fn is_empty(&self) -> bool {
        match self {
            FilterNode::Cond(_) => false,
            FilterNode::All(v) | FilterNode::Any(v) | FilterNode::Not(v) => v.is_empty(),
        }
    }

    /// The filter as a view file holds it: text for a condition, a nested
    /// value for a group.
    pub fn to_prop(&self) -> PropValue {
        let (key, items) = match self {
            FilterNode::Cond(f) => return PropValue::String(f.to_text()),
            FilterNode::All(v) => ("all", v),
            FilterNode::Any(v) => ("any", v),
            FilterNode::Not(v) => ("not", v),
        };
        let items = PropValue::List(items.iter().map(FilterNode::to_prop).collect());
        PropValue::Yaml(map_yaml_text(&[(key.to_string(), items)]))
    }
}

/// Read a filter from a view file. Parts that cannot be read are left out,
/// with a message in `errors`.
fn read_filter(value: &PropValue, errors: &mut Vec<String>) -> Option<FilterNode> {
    match value {
        PropValue::String(s) => match parse_filter(s) {
            Ok(f) => Some(FilterNode::Cond(f)),
            Err(e) => {
                errors.push(e);
                None
            }
        },
        PropValue::List(items) => Some(FilterNode::All(read_items(items, errors))),
        PropValue::Yaml(text) => {
            if let Some(items) = yaml_seq_items(text) {
                return Some(FilterNode::All(read_items(&items, errors)));
            }
            let Some(entries) = yaml_map_entries(text) else {
                errors.push(format!("filter {text:?} is not a condition or a group"));
                return None;
            };
            let mut groups = Vec::new();
            for (key, v) in entries {
                // A list that holds a group is nested YAML, not a list.
                let seq = match &v {
                    PropValue::Yaml(text) => yaml_seq_items(text),
                    _ => None,
                };
                let items = match &v {
                    PropValue::List(items) => read_items(items, errors),
                    _ if seq.is_some() => read_items(seq.as_deref().unwrap_or_default(), errors),
                    PropValue::Yaml(_) | PropValue::String(_) => {
                        read_filter(&v, errors).into_iter().collect()
                    }
                    PropValue::Null => Vec::new(),
                    _ => {
                        errors.push(format!("filter group {key:?} holds {v:?}"));
                        continue;
                    }
                };
                match key.as_str() {
                    "all" => groups.push(FilterNode::All(items)),
                    "any" => groups.push(FilterNode::Any(items)),
                    "not" => groups.push(FilterNode::Not(items)),
                    other => errors.push(format!(
                        "unknown filter group {other:?}: use all, any or not"
                    )),
                }
            }
            match groups.len() {
                0 => None,
                1 => groups.pop(),
                _ => Some(FilterNode::All(groups)),
            }
        }
        PropValue::Null => None,
        other => {
            errors.push(format!("filter {other:?} is not a condition or a group"));
            None
        }
    }
}

fn read_items(items: &[PropValue], errors: &mut Vec<String>) -> Vec<FilterNode> {
    items
        .iter()
        .filter_map(|x| read_filter(x, errors))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SortKey {
    pub property: String,
    pub descending: bool,
}

impl SortKey {
    /// The sort key as a view file holds it: `property asc` or `property desc`.
    pub fn to_text(&self) -> String {
        let dir = if self.descending { "desc" } else { "asc" };
        format!("{} {dir}", self.property)
    }
}

fn parse_sort(item: &str) -> Result<SortKey, String> {
    let mut words = item.split_whitespace().collect::<Vec<_>>();
    let descending = match words.last().map(|w| w.to_ascii_lowercase()) {
        Some(w) if w == "desc" => {
            words.pop();
            true
        }
        Some(w) if w == "asc" => {
            words.pop();
            false
        }
        _ => false,
    };
    if words.is_empty() {
        return Err(format!("sort {item:?} has no property"));
    }
    Ok(SortKey {
        property: words.join(" "),
        descending,
    })
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct View {
    /// `nisaba_view` from the file; 0 for the provisional format.
    pub version: i64,
    pub name: Option<String>,
    pub layout: Layout,
    pub filter: FilterNode,
    /// Visible properties in order. Empty means the host picks.
    pub columns: Vec<String>,
    pub sort: Vec<SortKey>,
    pub group_by: Option<String>,
    pub date_property: Option<String>,
    /// Parts of the file that could not be used, in words.
    pub errors: Vec<String>,
}

/// Text items of a list, or of one text value. With `commas`, a text value
/// is split at commas, as the provisional format wrote lists.
fn text_items(v: &PropValue, commas: bool) -> Vec<String> {
    match v {
        PropValue::String(s) if commas => s
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect(),
        PropValue::String(s) => Some(s.trim())
            .filter(|s| !s.is_empty())
            .map(String::from)
            .into_iter()
            .collect(),
        PropValue::List(items) => items
            .iter()
            .filter_map(|x| x.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

fn single_text(props: &Props, key: &str) -> Option<String> {
    props
        .get(key)
        .and_then(PropValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// Read a view from a record's properties. `None` unless `type` is `view`.
pub fn parse_view(props: &Props) -> Option<View> {
    if props.get("type").and_then(PropValue::as_str) != Some("view") {
        return None;
    }
    let mut view = View {
        name: single_text(props, "name"),
        group_by: single_text(props, "group_by"),
        date_property: single_text(props, "date_property"),
        ..View::default()
    };
    match props.get("nisaba_view") {
        None => {}
        Some(PropValue::Int(n)) if *n >= 1 => {
            view.version = *n;
            if *n > VIEW_FORMAT {
                view.errors.push(format!(
                    "view format {n} is newer than this app, which reads {VIEW_FORMAT}"
                ));
            }
        }
        Some(other) => {
            view.version = VIEW_FORMAT;
            view.errors
                .push(format!("nisaba_view {other:?} is not a version number"));
        }
    }
    match single_text(props, "layout").as_deref() {
        None | Some("table") => {}
        Some("kanban") => view.layout = Layout::Kanban,
        Some("calendar") => view.layout = Layout::Calendar,
        Some(other) => view
            .errors
            .push(format!("unknown layout {other:?}, used table")),
    }
    let old = view.version == 0;
    let (filter_key, columns_key) = if old {
        ("filters", "order")
    } else {
        ("filter", "columns")
    };
    if let Some(v) = props.get(filter_key) {
        view.filter = match read_filter(v, &mut view.errors) {
            // The provisional format: one condition, or a list that must all match.
            Some(f @ FilterNode::Cond(_)) if old => FilterNode::All(vec![f]),
            Some(f) => f,
            None => FilterNode::default(),
        };
    }
    if let Some(v) = props.get(columns_key) {
        view.columns = text_items(v, old);
    }
    if let Some(v) = props.get("sort") {
        for item in text_items(v, old) {
            match parse_sort(&item) {
                Ok(k) => view.sort.push(k),
                Err(e) => view.errors.push(e),
            }
        }
    }
    Some(view)
}

/// The frontmatter of a view file in format version 1, without `id`. Empty
/// settings are left out. Lists of text are lists, so they keep their order;
/// the filter is one nested value.
pub fn view_props(view: &View) -> Props {
    let mut p = Props::new();
    p.insert("nisaba_view".into(), PropValue::Int(VIEW_FORMAT));
    p.insert("type".into(), "view".into());
    p.insert("layout".into(), view.layout.name().into());
    if let Some(name) = &view.name {
        p.insert("name".into(), name.as_str().into());
    }
    if !view.filter.is_empty() {
        p.insert("filter".into(), view.filter.to_prop());
    }
    if !view.columns.is_empty() {
        p.insert("columns".into(), view.columns.clone().into());
    }
    if !view.sort.is_empty() {
        let sort: Vec<String> = view.sort.iter().map(SortKey::to_text).collect();
        p.insert("sort".into(), sort.into());
    }
    if let Some(g) = &view.group_by {
        p.insert("group_by".into(), g.as_str().into());
    }
    if let Some(d) = &view.date_property {
        p.insert("date_property".into(), d.as_str().into());
    }
    p
}

/// A value to bind to a `?` in [`SqlQuery::sql`], in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SqlParam {
    Text(String),
    Num(f64),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SqlQuery {
    pub sql: String,
    pub params: Vec<SqlParam>,
}

// An uncorrelated `IN` runs the property lookup once, on the (key, value)
// index. A correlated `EXISTS` let SQLite pick that index for every record,
// which made a 2,000-record view take a third of a second.
const PROP_EXISTS: &str = "r.id IN (SELECT p.record_id FROM props p WHERE p.key = ?";

fn number(v: &str) -> Option<f64> {
    v.trim().parse::<f64>().ok().filter(|n| n.is_finite())
}

/// SQL for a `file.*` pseudo-property, or `None` for a frontmatter key.
fn file_column(property: &str) -> Option<&'static str> {
    match property {
        "file.name" => Some("r.name"),
        "file.path" => Some("r.path"),
        "file.folder" => Some("rtrim(rtrim(r.path, replace(r.path, '/', '')), '/')"),
        _ => None,
    }
}

fn condition(f: &Filter, params: &mut Vec<SqlParam>) -> String {
    let value = f.value.clone().unwrap_or_default();
    let num = number(&value);
    let cmp = |op: FilterOp| match op {
        FilterOp::Gt => ">",
        FilterOp::Ge => ">=",
        FilterOp::Lt => "<",
        FilterOp::Le => "<=",
        _ => "=",
    };

    if f.property == "file.tags" {
        let tag = value.trim_start_matches('#').to_string();
        return match f.op {
            FilterOp::Eq | FilterOp::Ne | FilterOp::Contains | FilterOp::NotContains => {
                let neg = matches!(f.op, FilterOp::Ne | FilterOp::NotContains);
                let test = if matches!(f.op, FilterOp::Eq | FilterOp::Ne) {
                    "t.tag = ? COLLATE NOCASE"
                } else {
                    "instr(lower(t.tag), lower(?)) > 0"
                };
                params.push(SqlParam::Text(tag));
                format!(
                    "{}r.id IN (SELECT t.record_id FROM tags t WHERE {test})",
                    if neg { "NOT " } else { "" }
                )
            }
            FilterOp::Empty => "NOT EXISTS (SELECT 1 FROM tags t WHERE t.record_id = r.id)".into(),
            FilterOp::NotEmpty => "EXISTS (SELECT 1 FROM tags t WHERE t.record_id = r.id)".into(),
            _ => "0".into(),
        };
    }

    if let Some(col) = file_column(&f.property) {
        return match f.op {
            FilterOp::Empty => format!("{col} = ''"),
            FilterOp::NotEmpty => format!("{col} != ''"),
            FilterOp::Contains | FilterOp::NotContains => {
                params.push(SqlParam::Text(value));
                format!(
                    "instr(lower({col}), lower(?)) {} 0",
                    if f.op == FilterOp::Contains { ">" } else { "=" }
                )
            }
            FilterOp::Ne => {
                params.push(SqlParam::Text(value));
                format!("{col} != ? COLLATE NOCASE")
            }
            op => {
                params.push(SqlParam::Text(value));
                format!("{col} {} ? COLLATE NOCASE", cmp(op))
            }
        };
    }

    params.push(SqlParam::Text(f.property.clone()));
    match f.op {
        FilterOp::Eq | FilterOp::Ne => {
            let test = match num {
                Some(n) => {
                    params.push(SqlParam::Num(n));
                    params.push(SqlParam::Text(value));
                    "(p.value_num = ? OR p.value = ?)"
                }
                None => {
                    params.push(SqlParam::Text(value));
                    "p.value = ?"
                }
            };
            let neg = if f.op == FilterOp::Ne { "NOT " } else { "" };
            format!("{neg}{PROP_EXISTS} AND {test})")
        }
        FilterOp::Contains | FilterOp::NotContains => {
            params.push(SqlParam::Text(value));
            let neg = if f.op == FilterOp::NotContains {
                "NOT "
            } else {
                ""
            };
            format!("{neg}{PROP_EXISTS} AND instr(lower(p.value), lower(?)) > 0)")
        }
        FilterOp::Empty | FilterOp::NotEmpty => {
            let neg = if f.op == FilterOp::Empty { "NOT " } else { "" };
            format!(
                "{neg}{PROP_EXISTS} AND p.value_type NOT IN ('null', 'empty_list') AND p.value != '')"
            )
        }
        op => match num {
            Some(n) => {
                params.push(SqlParam::Num(n));
                format!("{PROP_EXISTS} AND p.value_num {} ?)", cmp(op))
            }
            None => {
                params.push(SqlParam::Text(value));
                format!(
                    "{PROP_EXISTS} AND p.value_num IS NULL AND p.value {} ?)",
                    cmp(op)
                )
            }
        },
    }
}

/// SQL for a filter tree, with its parameters added in order. An empty
/// group is `1`: it filters nothing out.
fn filter_sql(node: &FilterNode, params: &mut Vec<SqlParam>) -> String {
    let (items, join, not) = match node {
        FilterNode::Cond(f) => return condition(f, params),
        FilterNode::All(v) => (v, " AND ", false),
        FilterNode::Any(v) => (v, " OR ", false),
        FilterNode::Not(v) => (v, " OR ", true),
    };
    if items.is_empty() {
        return "1".into();
    }
    let parts: Vec<String> = items.iter().map(|n| filter_sql(n, params)).collect();
    format!("{}({})", if not { "NOT " } else { "" }, parts.join(join))
}

/// The query for a view: records outside `.nisaba/` that match the filter,
/// sorted. Columns: id, path, name, title. Records that lack a sort
/// property come last; ties go by path.
pub fn view_sql(view: &View) -> SqlQuery {
    let mut params = Vec::new();
    let mut sql = String::from(
        "SELECT r.id, r.path, r.name, r.title FROM records r WHERE r.path NOT LIKE '.nisaba/%'",
    );
    if !view.filter.is_empty() {
        sql.push_str(" AND ");
        sql.push_str(&filter_sql(&view.filter, &mut params));
    }
    sql.push_str(" ORDER BY ");
    for key in &view.sort {
        let dir = if key.descending { "DESC" } else { "ASC" };
        if let Some(col) = file_column(&key.property) {
            sql.push_str(&format!("{col} COLLATE NOCASE {dir}, "));
            continue;
        }
        for (column, collate) in [("value_num", ""), ("value", " COLLATE NOCASE")] {
            params.push(SqlParam::Text(key.property.clone()));
            sql.push_str(&format!(
                "(SELECT p.{column} FROM props p WHERE p.record_id = r.id AND p.key = ? AND p.idx = 0){collate} {dir} NULLS LAST, "
            ));
        }
    }
    sql.push_str("r.path");
    SqlQuery { sql, params }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parse, project};

    fn cond(text: &str) -> FilterNode {
        FilterNode::Cond(parse_filter(text).unwrap())
    }

    #[test]
    fn filters() {
        let f = parse_filter("status != \"in progress\"").unwrap();
        assert_eq!(
            (f.property.as_str(), f.op, f.value.as_deref()),
            ("status", FilterOp::Ne, Some("in progress"))
        );
        assert_eq!(f.to_text(), "status != in progress");
        let f = parse_filter("priority>=2").unwrap();
        assert_eq!((f.op, f.value.as_deref()), (FilterOp::Ge, Some("2")));
        let f = parse_filter("owner is not empty").unwrap();
        assert_eq!((f.op, f.value), (FilterOp::NotEmpty, None));
        let f = parse_filter("file.tags contains ai").unwrap();
        assert_eq!(f.property, "file.tags");
        assert!(parse_filter("== x").is_err());
        assert!(parse_filter("status").is_err());
        assert!(parse_filter("status ==").is_err());
        assert!(parse_filter("status is empty now").is_err());
    }

    const V1: &str = "---\nnisaba_view: 1\ntype: view\nname: Board\nlayout: kanban\nfilter:\n  all:\n    - type == topic\n    - any:\n        - status != done\n        - priority >= 3\n    - not:\n        - owner is empty\ncolumns:\n  - file.name\n  - status\n  - owner\nsort:\n  - release_date desc\n  - file.name asc\ngroup_by: status\n---\n";

    #[test]
    fn view_from_file() {
        let v = parse_view(&parse(V1).props).unwrap();
        assert!(v.errors.is_empty(), "{:?}", v.errors);
        assert_eq!(v.version, 1);
        assert_eq!(v.name.as_deref(), Some("Board"));
        assert_eq!(v.layout, Layout::Kanban);
        assert_eq!(
            v.filter,
            FilterNode::All(vec![
                cond("type == topic"),
                FilterNode::Any(vec![cond("status != done"), cond("priority >= 3")]),
                FilterNode::Not(vec![cond("owner is empty")]),
            ])
        );
        assert_eq!(v.columns, ["file.name", "status", "owner"]);
        assert_eq!(
            v.sort,
            [
                SortKey {
                    property: "release_date".into(),
                    descending: true
                },
                SortKey {
                    property: "file.name".into(),
                    descending: false
                }
            ]
        );
        assert_eq!(v.group_by.as_deref(), Some("status"));
        assert!(parse_view(&parse("---\ntype: note\n---\n").props).is_none());
    }

    #[test]
    fn written_view_reads_back_the_same() {
        let v = parse_view(&parse(V1).props).unwrap();
        let props = view_props(&v);
        let md = project(&props, "");
        // The settings in the order the projection writes them.
        assert_eq!(
            md,
            "---\ncolumns:\n  - file.name\n  - status\n  - owner\nfilter:\n  all:\n    - type == topic\n    - any:\n        - status != done\n        - priority >= 3\n    - not:\n        - owner is empty\ngroup_by: status\nlayout: kanban\nname: Board\nnisaba_view: 1\nsort:\n  - release_date desc\n  - file.name asc\ntype: view\n---\n"
        );
        // Parsing the file gives the same properties, so a host that
        // re-reads it makes no edits, and the same view.
        let back = parse(&md).props;
        assert_eq!(back, props);
        assert_eq!(parse_view(&back).unwrap(), v);
        // Conditions that need quoting survive too.
        let v = View {
            version: 1,
            filter: FilterNode::Any(vec![cond("title == \"a: b\""), cond("x contains #y")]),
            ..View::default()
        };
        let props = view_props(&v);
        let back = parse(&project(&props, "")).props;
        assert_eq!(back, props);
        assert_eq!(parse_view(&back).unwrap().filter, v.filter);
    }

    #[test]
    fn short_forms_and_errors() {
        let v = |body: &str| {
            let p = parse(&format!("---\nnisaba_view: 1\ntype: view\n{body}---\n"));
            assert!(p.error.is_none(), "{body}: {:?}", p.error);
            parse_view(&p.props).unwrap()
        };
        assert_eq!(v("filter: status != done\n").filter, cond("status != done"));
        assert_eq!(
            v("filter: [a == 1, b == 2]\n").filter,
            FilterNode::All(vec![cond("a == 1"), cond("b == 2")])
        );
        assert_eq!(
            v("filter:\n  - a == 1\n  - any: [b == 2, c == 3]\n").filter,
            FilterNode::All(vec![
                cond("a == 1"),
                FilterNode::Any(vec![cond("b == 2"), cond("c == 3")])
            ])
        );
        assert_eq!(v("columns: status\n").columns, ["status"]);
        let bad = v("filter:\n  some: [a == 1]\n  all: [nonsense]\n");
        assert_eq!(bad.errors.len(), 2, "{:?}", bad.errors);
        assert_eq!(bad.filter, FilterNode::All(vec![]));
        let newer = parse_view(&parse("---\nnisaba_view: 2\ntype: view\n---\n").props).unwrap();
        assert_eq!((newer.version, newer.errors.len()), (2, 1));
    }

    #[test]
    fn provisional_format_is_read() {
        let md = "---\ntype: view\nname: Board\nlayout: kanban\nfilters:\n  - type == topic\n  - status != done\n  - nonsense\norder: file.name, status , owner\nsort: release_date desc, file.name\ngroup_by: status\n---\n";
        let v = parse_view(&parse(md).props).unwrap();
        assert_eq!(v.version, 0);
        assert_eq!(
            v.filter,
            FilterNode::All(vec![cond("type == topic"), cond("status != done")])
        );
        assert_eq!(v.errors.len(), 1);
        assert_eq!(v.columns, ["file.name", "status", "owner"]);
        assert_eq!(v.sort.len(), 2);
        assert!(v.sort[0].descending && !v.sort[1].descending);
        let one = parse_view(&parse("---\ntype: view\nfilters: a == 1\n---\n").props).unwrap();
        assert_eq!(one.filter, FilterNode::All(vec![cond("a == 1")]));
        // Saved in version 1: the old keys are gone.
        let props = view_props(&v);
        assert!(OLD_VIEW_KEYS.iter().all(|k| !props.contains_key(*k)));
        assert_eq!(props["nisaba_view"], PropValue::Int(1));
        let again = parse_view(&props).unwrap();
        assert_eq!((again.filter, again.columns), (v.filter, v.columns));
    }

    #[test]
    fn sql_params_line_up() {
        let v = parse_view(
            &parse("---\nnisaba_view: 1\ntype: view\nfilter:\n  any: [a == 1, b contains x, file.name != y]\n  not: [file.tags == z]\nsort: [a, file.path desc]\n---\n")
                .props,
        )
        .unwrap();
        assert!(v.errors.is_empty(), "{:?}", v.errors);
        let q = view_sql(&v);
        assert_eq!(q.sql.matches('?').count(), q.params.len());
        assert!(q.sql.contains(" OR "), "{}", q.sql);
        assert!(q.sql.contains("NOT ("), "{}", q.sql);
        assert!(q.sql.contains("r.path COLLATE NOCASE DESC"));
        // An empty group filters nothing.
        let q = view_sql(&View::default());
        assert!(!q.sql.contains(" AND "), "{}", q.sql);
    }
}
