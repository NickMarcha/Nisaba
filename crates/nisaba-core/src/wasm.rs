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
