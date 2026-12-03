//! Shared core of Nisaba: plain functions over Markdown text.
//!
//! - [`parse`] splits a file into frontmatter properties and body.
//! - [`project`] writes properties and body back as a file, in one
//!   normalised style.
//! - [`line_diff`] and [`text_edits`] describe the change between two texts
//!   line by line, for importing external edits into a text CRDT.
//! - [`extract`] finds wikilinks, tags, tasks and the title.
//! - [`index_rows`] turns a record into rows for the SQLite index described
//!   by [`SCHEMA_SQL`]; [`index::sql`] has the statements to write them.
//! - [`query`] has the read queries: full-text search and links.
//! - [`parse_schema`] reads a schema file, [`parse_view`] a saved view, and
//!   [`view_sql`] turns a view into SQL.
//! - [`plan_list`] works out the edits that put a list property in a given
//!   order, with [`key_between`] for position keys.
//! - [`new_id`] makes record ids.
//!
//! The crate has no CRDT types, no I/O and no async. It builds natively and
//! for `wasm32-unknown-unknown`; the `wasm` feature adds JavaScript bindings.

mod diff;
mod extract;
mod frontmatter;
mod id;
pub mod index;
mod order;
pub mod query;
mod schema;
mod value;
mod view;

#[cfg(feature = "wasm")]
pub mod wasm;

pub use diff::{
    apply_line_diff, line_diff, split_lines, text_edits, LineEdit, OffsetUnit, TextEdit,
};
pub use extract::{extract, Extracted, Link, Tag, Task};
pub use frontmatter::{normalize_newlines, parse, project, ParseError, Parsed};
pub use id::{new_id, new_id_from, ID_LEN};
pub use index::{
    file_name, index_rows, IndexRows, LinkRow, PropRow, RecordRow, TagRow, TaskRow, ValueType,
    SCHEMA_SQL, SCHEMA_VERSION,
};
pub use order::{
    key_between, keys_between, plan_keys, plan_list, sort_entries, sort_keys, ListEntry, ListPlan,
};
pub use query::fts_query;
pub use schema::{parse_schema, PropertyDef, PropertyType, Schema};
pub use value::{PropValue, Props, YAML_KEY};
pub use view::{
    parse_filter, parse_view, view_props, view_sql, Filter, FilterNode, FilterOp, Layout, SortKey,
    SqlParam, SqlQuery, View, OLD_VIEW_KEYS, VIEW_FORMAT,
};
