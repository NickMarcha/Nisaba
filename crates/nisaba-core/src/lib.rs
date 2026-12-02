//! Shared core of Nisaba: plain functions over Markdown text.
//!
//! - [`parse`] splits a file into frontmatter properties and body.
//! - [`project`] writes properties and body back as a file, in one
//!   normalised style.
//! - [`line_diff`] and [`text_edits`] describe the change between two texts
//!   line by line, for importing external edits into a text CRDT.
//! - [`extract`] finds wikilinks, tags, tasks and the title.
//! - [`index_rows`] turns a record into rows for the SQLite index described
//!   by [`SCHEMA_SQL`].
//! - [`new_id`] makes record ids.
//!
//! The crate has no CRDT types, no I/O and no async. It builds natively and
//! for `wasm32-unknown-unknown`; the `wasm` feature adds JavaScript bindings.

mod diff;
mod extract;
mod frontmatter;
mod id;
mod index;
mod value;

#[cfg(feature = "wasm")]
pub mod wasm;

pub use diff::{
    apply_line_diff, line_diff, split_lines, text_edits, LineEdit, OffsetUnit, TextEdit,
};
pub use extract::{extract, Extracted, Link, Tag, Task};
pub use frontmatter::{normalize_newlines, parse, project, ParseError, Parsed};
pub use id::{new_id, new_id_from, ID_LEN};
pub use index::{
    index_rows, IndexRows, LinkRow, PropRow, RecordRow, TagRow, TaskRow, ValueType, SCHEMA_SQL,
};
pub use value::{PropValue, Props, YAML_KEY};
