//! Schemas: files with `type: schema` that give a record type's properties
//! a type, for forms and views.
//!
//! ```yaml
//! ---
//! type: schema
//! name: topic
//! version: 1
//! properties:
//!   status:
//!     type: select
//!     options: [to stream, recorded, in progress, done]
//!   release_date:
//!     type: date
//!   owner:
//!     type: relation
//!     target_type: person
//!   notes: text          # short form: just the type
//! ---
//! ```
//!
//! A record uses the schema whose `name` equals its `type` property.

use serde::{Deserialize, Serialize};

use crate::frontmatter::yaml_map_entries;
use crate::value::{PropValue, Props};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PropertyType {
    Text,
    Number,
    Date,
    Select,
    MultiSelect,
    Relation,
    Checkbox,
}

impl PropertyType {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "text" => Self::Text,
            "number" => Self::Number,
            "date" => Self::Date,
            "select" => Self::Select,
            "multi_select" => Self::MultiSelect,
            "relation" => Self::Relation,
            "checkbox" => Self::Checkbox,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PropertyDef {
    pub key: String,
    #[serde(rename = "type")]
    pub kind: PropertyType,
    /// Choices for `select` and `multi_select`, in file order.
    pub options: Vec<String>,
    /// For `relation`: the `type` of the records it points at.
    pub target_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Schema {
    pub name: String,
    pub version: Option<i64>,
    /// In file order.
    pub properties: Vec<PropertyDef>,
    /// Parts of the file that could not be used, in words. The rest of the
    /// schema still applies.
    pub errors: Vec<String>,
}

fn text_of(v: &PropValue) -> Option<String> {
    match v {
        PropValue::String(s) => Some(s.clone()),
        PropValue::Int(i) => Some(i.to_string()),
        PropValue::Float(f) => Some(f.to_string()),
        PropValue::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// Read a schema from a record's properties. `None` unless `type` is
/// `schema` and `name` is set.
pub fn parse_schema(props: &Props) -> Option<Schema> {
    if props.get("type").and_then(PropValue::as_str) != Some("schema") {
        return None;
    }
    let name = props.get("name").and_then(text_of)?.trim().to_string();
    if name.is_empty() {
        return None;
    }
    let mut schema = Schema {
        name,
        version: match props.get("version") {
            Some(PropValue::Int(v)) => Some(*v),
            _ => None,
        },
        properties: Vec::new(),
        errors: Vec::new(),
    };
    let entries = match props.get("properties") {
        None | Some(PropValue::Null) => Vec::new(),
        Some(PropValue::Yaml(text)) => match yaml_map_entries(text) {
            Some(e) => e,
            None => {
                schema.errors.push("properties is not a map".into());
                Vec::new()
            }
        },
        Some(_) => {
            schema
                .errors
                .push("properties must map each property to its type".into());
            Vec::new()
        }
    };
    for (key, value) in entries {
        if key == "id" {
            schema.errors.push("id cannot be given a type".into());
            continue;
        }
        let mut def = PropertyDef {
            key: key.clone(),
            kind: PropertyType::Text,
            options: Vec::new(),
            target_type: None,
        };
        let fields: Vec<(String, PropValue)> = match &value {
            PropValue::String(t) => vec![("type".into(), PropValue::String(t.clone()))],
            PropValue::Yaml(text) => yaml_map_entries(text).unwrap_or_default(),
            _ => Vec::new(),
        };
        let mut typed = false;
        for (field, v) in fields {
            match field.as_str() {
                "type" => {
                    typed = true;
                    match text_of(&v).as_deref().and_then(PropertyType::parse) {
                        Some(t) => def.kind = t,
                        None => schema.errors.push(format!(
                            "{key}: unknown type {:?}, used text",
                            text_of(&v).unwrap_or_default()
                        )),
                    }
                }
                "options" => match v {
                    PropValue::List(items) => {
                        def.options = items.iter().filter_map(text_of).collect();
                    }
                    other => def.options = text_of(&other).into_iter().collect(),
                },
                "target_type" => def.target_type = text_of(&v),
                _ => {}
            }
        }
        if !typed && !matches!(&value, PropValue::String(_)) {
            schema.errors.push(format!("{key}: no type, used text"));
        }
        schema.properties.push(def);
    }
    Some(schema)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse;

    #[test]
    fn topic_schema() {
        let md = "---\ntype: schema\nname: topic\nversion: 1\nproperties:\n  status:\n    type: select\n    options: [to stream, recorded, in progress, done]\n  release_date:\n    type: date\n  owner:\n    type: relation\n    target_type: person\n  done: checkbox\n  weird:\n    type: colour\n---\n";
        let s = parse_schema(&parse(md).props).unwrap();
        assert_eq!(s.name, "topic");
        assert_eq!(s.version, Some(1));
        let keys: Vec<_> = s.properties.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(keys, ["status", "release_date", "owner", "done", "weird"]);
        assert_eq!(s.properties[0].kind, PropertyType::Select);
        assert_eq!(
            s.properties[0].options,
            ["to stream", "recorded", "in progress", "done"]
        );
        assert_eq!(s.properties[1].kind, PropertyType::Date);
        assert_eq!(s.properties[2].target_type.as_deref(), Some("person"));
        assert_eq!(s.properties[3].kind, PropertyType::Checkbox);
        assert_eq!(s.properties[4].kind, PropertyType::Text);
        assert_eq!(s.errors.len(), 1, "{:?}", s.errors);
    }

    #[test]
    fn not_a_schema() {
        assert!(parse_schema(&parse("---\ntype: topic\nname: x\n---\n").props).is_none());
        assert!(parse_schema(&parse("---\ntype: schema\n---\n").props).is_none());
        let s = parse_schema(&parse("---\ntype: schema\nname: x\nproperties: [a]\n---\n").props)
            .unwrap();
        assert!(s.properties.is_empty());
        assert_eq!(s.errors.len(), 1);
    }
}
