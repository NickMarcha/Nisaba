//! Saved views: files with `type: view` that pick, sort and lay out records.
//!
//! ```yaml
//! ---
//! type: view
//! name: Topic board
//! layout: kanban                  # table, kanban or calendar
//! filters:                        # every filter must match
//!   - type == topic
//!   - status != done
//! order: file.name, status, owner # visible properties, in order
//! sort: release_date asc, file.name asc
//! group_by: status                # kanban columns
//! date_property: release_date     # calendar
//! ---
//! ```
//!
//! The fields follow Obsidian Bases (`filters`, `order`, `sort`, `groupBy`,
//! a view's `type`) so that a converter to `.base` files stays simple, but
//! each one is a top-level key that merges on its own. `order` and `sort`
//! are comma-separated text because lists of scalars are sets in Nisaba's
//! data model and would lose their order.
//!
//! A filter is `property op value`. Operators: `==`, `!=`, `>`, `>=`, `<`,
//! `<=`, `contains`, `!contains`, `is empty`, `is not empty`. The value may
//! be quoted. A number is compared as a number, anything else as text, so
//! ISO dates compare in date order. On a list property, `==` matches when
//! any item matches. Besides frontmatter keys, a filter or sort can use
//! `file.name`, `file.path`, `file.folder` and `file.tags`.

use serde::{Deserialize, Serialize};

use crate::value::{PropValue, Props};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    #[default]
    Table,
    Kanban,
    Calendar,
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Filter {
    pub property: String,
    pub op: FilterOp,
    pub value: Option<String>,
}

impl Filter {
    /// The filter as a view file holds it.
    pub fn to_text(&self) -> String {
        match &self.value {
            Some(v) if self.op.takes_value() => {
                format!("{} {} {}", self.property, self.op.symbol(), v)
            }
            _ => format!("{} {}", self.property, self.op.symbol()),
        }
    }
}

/// Read one filter. The error says what is wrong in words.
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SortKey {
    pub property: String,
    pub descending: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct View {
    pub name: Option<String>,
    pub layout: Layout,
    pub filters: Vec<Filter>,
    /// Visible properties in order. Empty means the host picks.
    pub order: Vec<String>,
    pub sort: Vec<SortKey>,
    pub group_by: Option<String>,
    pub date_property: Option<String>,
    /// Parts of the file that could not be used, in words.
    pub errors: Vec<String>,
}

fn text_items(v: &PropValue) -> Vec<String> {
    match v {
        PropValue::String(s) => s
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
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
    match single_text(props, "layout").as_deref() {
        None | Some("table") => {}
        Some("kanban") => view.layout = Layout::Kanban,
        Some("calendar") => view.layout = Layout::Calendar,
        Some(other) => view
            .errors
            .push(format!("unknown layout {other:?}, used table")),
    }
    // A single filter may be written as text rather than a list.
    let filters = match props.get("filters") {
        Some(PropValue::String(s)) => vec![s.clone()],
        Some(PropValue::List(items)) => items
            .iter()
            .filter_map(|x| x.as_str())
            .map(String::from)
            .collect(),
        _ => Vec::new(),
    };
    for f in filters {
        match parse_filter(&f) {
            Ok(f) => view.filters.push(f),
            Err(e) => view.errors.push(e),
        }
    }
    if let Some(v) = props.get("order") {
        view.order = text_items(v);
    }
    if let Some(v) = props.get("sort") {
        for item in text_items(v) {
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
                view.errors.push(format!("sort {item:?} has no property"));
                continue;
            }
            view.sort.push(SortKey {
                property: words.join(" "),
                descending,
            });
        }
    }
    Some(view)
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

/// The query for a view: records outside `.nisaba/` that match every
/// filter, sorted. Columns: id, path, name, title. Records that lack a
/// sort property come last; ties go by path.
pub fn view_sql(view: &View) -> SqlQuery {
    let mut params = Vec::new();
    let mut sql = String::from(
        "SELECT r.id, r.path, r.name, r.title FROM records r WHERE r.path NOT LIKE '.nisaba/%'",
    );
    for f in &view.filters {
        sql.push_str(" AND ");
        sql.push_str(&condition(f, &mut params));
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
    use crate::parse;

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

    #[test]
    fn view_from_file() {
        let md = "---\ntype: view\nname: Board\nlayout: kanban\nfilters:\n  - type == topic\n  - status != done\n  - nonsense\norder: file.name, status , owner\nsort: release_date desc, file.name\ngroup_by: status\n---\n";
        let v = parse_view(&parse(md).props).unwrap();
        assert_eq!(v.name.as_deref(), Some("Board"));
        assert_eq!(v.layout, Layout::Kanban);
        assert_eq!(v.filters.len(), 2);
        assert_eq!(v.errors.len(), 1);
        assert_eq!(v.order, ["file.name", "status", "owner"]);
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
    fn sql_params_line_up() {
        let v = parse_view(
            &parse("---\ntype: view\nfilters: [a == 1, b contains x, file.name != y, file.tags == z]\nsort: a, file.path desc\n---\n")
                .props,
        )
        .unwrap();
        let q = view_sql(&v);
        assert_eq!(q.sql.matches('?').count(), q.params.len());
        assert!(q.sql.contains("r.path COLLATE NOCASE DESC"));
    }
}
