//! JavaScript bindings, built with the `wasm` feature.
//!
//! Values cross the boundary as plain objects (via serde-wasm-bindgen), with
//! the same field names as the Rust structs (`start_line`, `record_id`).
//! Properties are a plain object, so keys that look like integers come first
//! in JavaScript's iteration order; `project` sorts keys anyway.

use serde::Serialize;
use wasm_bindgen::prelude::*;

use crate::diff::OffsetUnit;
use crate::{Extracted, LineEdit, Parsed, Props};

fn to_js<T: Serialize>(value: &T) -> Result<JsValue, JsError> {
    let serializer = serde_wasm_bindgen::Serializer::json_compatible();
    value
        .serialize(&serializer)
        .map_err(|e| JsError::new(&e.to_string()))
}

fn from_js<T: serde::de::DeserializeOwned>(value: JsValue) -> Result<T, JsError> {
    serde_wasm_bindgen::from_value(value).map_err(|e| JsError::new(&e.to_string()))
}

/// `{props, body, error}`.
#[wasm_bindgen]
pub fn parse(markdown: &str) -> Result<JsValue, JsError> {
    to_js(&crate::parse(markdown))
}

#[wasm_bindgen]
pub fn project(props: JsValue, body: &str) -> Result<String, JsError> {
    let props: Props = from_js(props)?;
    Ok(crate::project(&props, body))
}

/// `[{start_line, delete_lines, insert}]`.
#[wasm_bindgen(js_name = lineDiff)]
pub fn line_diff(old: &str, new: &str) -> Result<JsValue, JsError> {
    to_js(&crate::line_diff(old, new))
}

#[wasm_bindgen(js_name = applyLineDiff)]
pub fn apply_line_diff(old: &str, edits: JsValue) -> Result<String, JsError> {
    let edits: Vec<LineEdit> = from_js(edits)?;
    Ok(crate::apply_line_diff(old, &edits))
}

/// `[{pos, delete, insert}]` in UTF-16 code units, the unit of
/// `LoroText.splice` in loro-crdt's JavaScript API.
#[wasm_bindgen(js_name = textEdits)]
pub fn text_edits(old: &str, new: &str) -> Result<JsValue, JsError> {
    to_js(&crate::text_edits(old, new, OffsetUnit::Utf16))
}

/// Takes the object returned by `parse`.
#[wasm_bindgen]
pub fn extract(parsed: JsValue) -> Result<JsValue, JsError> {
    let parsed: Parsed = from_js(parsed)?;
    to_js(&crate::extract(&parsed))
}

#[wasm_bindgen(js_name = indexRows)]
pub fn index_rows(
    id: &str,
    path: &str,
    parsed: JsValue,
    extracted: JsValue,
) -> Result<JsValue, JsError> {
    let parsed: Parsed = from_js(parsed)?;
    let extracted: Extracted = from_js(extracted)?;
    to_js(&crate::index_rows(id, path, &parsed, &extracted))
}

#[wasm_bindgen(js_name = newId)]
pub fn new_id() -> String {
    crate::new_id()
}

#[wasm_bindgen(js_name = schemaSql)]
pub fn schema_sql() -> String {
    crate::SCHEMA_SQL.to_string()
}

#[wasm_bindgen(js_name = schemaVersion)]
pub fn schema_version() -> u32 {
    crate::SCHEMA_VERSION
}

/// The statements of `index::sql`, as `{deleteRecord: [..], insertRecord, ...}`.
#[wasm_bindgen(js_name = indexSql)]
pub fn index_sql() -> Result<JsValue, JsError> {
    use crate::index::sql;
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Statements {
        delete_record: &'static [&'static str],
        insert_record: &'static str,
        insert_fts: &'static str,
        insert_prop: &'static str,
        insert_link: &'static str,
        insert_tag: &'static str,
        insert_task: &'static str,
        rename_record: &'static [&'static str],
        search: &'static str,
        backlinks: &'static str,
        outlinks: &'static str,
    }
    to_js(&Statements {
        delete_record: sql::DELETE_RECORD,
        insert_record: sql::INSERT_RECORD,
        insert_fts: sql::INSERT_FTS,
        insert_prop: sql::INSERT_PROP,
        insert_link: sql::INSERT_LINK,
        insert_tag: sql::INSERT_TAG,
        insert_task: sql::INSERT_TASK,
        rename_record: sql::RENAME_RECORD,
        search: crate::query::SEARCH_SQL,
        backlinks: crate::query::BACKLINKS_SQL,
        outlinks: crate::query::OUTLINKS_SQL,
    })
}

/// Index rows for a record held as properties and body (a document rather
/// than a file): extracts links, tags, tasks and the title, then builds the
/// rows. Same result as `indexRows(id, path, parse(project(props, body)))`.
#[wasm_bindgen(js_name = recordRows)]
pub fn record_rows(id: &str, path: &str, props: JsValue, body: &str) -> Result<JsValue, JsError> {
    let parsed = Parsed {
        props: from_js(props)?,
        body: body.to_string(),
        error: None,
    };
    let extracted = crate::extract(&parsed);
    to_js(&crate::index_rows(id, path, &parsed, &extracted))
}

/// `null`, or the FTS5 query for what someone typed.
#[wasm_bindgen(js_name = ftsQuery)]
pub fn fts_query(input: &str) -> Option<String> {
    crate::fts_query(input)
}

/// `null` unless the properties are a schema (`type: schema`).
#[wasm_bindgen(js_name = parseSchema)]
pub fn parse_schema(props: JsValue) -> Result<JsValue, JsError> {
    let props: Props = from_js(props)?;
    to_js(&crate::parse_schema(&props))
}

/// `null` unless the properties are a view (`type: view`).
#[wasm_bindgen(js_name = parseView)]
pub fn parse_view(props: JsValue) -> Result<JsValue, JsError> {
    let props: Props = from_js(props)?;
    to_js(&crate::parse_view(&props))
}

/// `{sql, params}` for a view object as returned by `parseView`.
#[wasm_bindgen(js_name = viewSql)]
pub fn view_sql(view: JsValue) -> Result<JsValue, JsError> {
    let view: crate::View = from_js(view)?;
    to_js(&crate::view_sql(&view))
}

/// One filter as `{property, op, value}`, or an error with the reason.
#[wasm_bindgen(js_name = parseFilter)]
pub fn parse_filter(text: &str) -> Result<JsValue, JsError> {
    match crate::parse_filter(text) {
        Ok(f) => to_js(&f),
        Err(e) => Err(JsError::new(&e)),
    }
}

/// `{remove, place: [{value, pos}]}`: the edits that make a list property
/// `want`, given its entries that are on, as `[{value, pos}]`.
#[wasm_bindgen(js_name = planList)]
pub fn plan_list(current: JsValue, want: JsValue) -> Result<JsValue, JsError> {
    let current: Vec<crate::ListEntry> = from_js(current)?;
    let want: Vec<String> = from_js(want)?;
    to_js(&crate::plan_list(&current, &want))
}

/// The frontmatter of a view file in format version 1, from a view object
/// as returned by `parseView`. Nested values are `{$yaml}` in the normalised
/// style, so writing them to a document and reading the file back match.
#[wasm_bindgen(js_name = viewProps)]
pub fn view_props(view: JsValue) -> Result<JsValue, JsError> {
    let view: crate::View = from_js(view)?;
    to_js(&crate::view_props(&view))
}

/// Keys of the provisional view format to remove when a view is saved.
#[wasm_bindgen(js_name = oldViewKeys)]
pub fn old_view_keys() -> Vec<String> {
    crate::OLD_VIEW_KEYS.iter().map(|s| s.to_string()).collect()
}
