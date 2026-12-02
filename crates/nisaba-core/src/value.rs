//! Property values: what a frontmatter key can hold.

use std::fmt;

use indexmap::IndexMap;
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Frontmatter properties in the order they appear in the file.
///
/// `parse` keeps file order. `project` writes `id` first and sorts the rest,
/// so order does not matter for equality (`IndexMap` equality ignores order).
pub type Props = IndexMap<String, PropValue>;

/// One property value.
///
/// Dates and times are strings. The schema layer decides later whether
/// `2026-12-10` is a date.
#[derive(Debug, Clone, PartialEq)]
pub enum PropValue {
    String(String),
    /// Integers are kept apart from floats so that `3` is written back as `3`.
    Int(i64),
    Float(f64),
    Bool(bool),
    Null,
    /// A YAML sequence of scalars or of other lists.
    List(Vec<PropValue>),
    /// A value that is or contains a YAML mapping, such as `author: {name: Ana}`.
    ///
    /// Nested maps are outside the data model. They are kept as block YAML
    /// text in the normalised style, so a file that has them is written back
    /// with its data intact. Hosts store the text as an opaque scalar.
    Yaml(String),
}

impl PropValue {
    pub fn is_scalar(&self) -> bool {
        !matches!(self, PropValue::List(_) | PropValue::Yaml(_))
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            PropValue::String(s) => Some(s),
            _ => None,
        }
    }
}

impl From<&str> for PropValue {
    fn from(s: &str) -> Self {
        PropValue::String(s.to_string())
    }
}

impl From<String> for PropValue {
    fn from(s: String) -> Self {
        PropValue::String(s)
    }
}

impl From<i64> for PropValue {
    fn from(n: i64) -> Self {
        PropValue::Int(n)
    }
}

impl From<f64> for PropValue {
    fn from(n: f64) -> Self {
        PropValue::Float(n)
    }
}

impl From<bool> for PropValue {
    fn from(b: bool) -> Self {
        PropValue::Bool(b)
    }
}

impl<T: Into<PropValue>> From<Vec<T>> for PropValue {
    fn from(v: Vec<T>) -> Self {
        PropValue::List(v.into_iter().map(Into::into).collect())
    }
}

/// Largest integer a JavaScript number holds exactly.
const MAX_SAFE_INTEGER: i64 = (1 << 53) - 1;

/// The key used for [`PropValue::Yaml`] in serialised form: `{"$yaml": "..."}`.
pub const YAML_KEY: &str = "$yaml";

// Serialised as plain JSON-like values so that JavaScript hosts get the same
// shape the spikes used: strings, numbers, booleans, null and arrays.
// `Yaml` becomes `{"$yaml": text}`. Integers outside the JavaScript safe range
// are written as floats, because a JS number cannot hold them anyway and
// serde-wasm-bindgen refuses them as integers.
impl Serialize for PropValue {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            PropValue::String(v) => s.serialize_str(v),
            PropValue::Int(v) if (-MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER).contains(v) => {
                s.serialize_i64(*v)
            }
            PropValue::Int(v) => s.serialize_f64(*v as f64),
            PropValue::Float(v) => s.serialize_f64(*v),
            PropValue::Bool(v) => s.serialize_bool(*v),
            PropValue::Null => s.serialize_unit(),
            PropValue::List(items) => {
                let mut seq = s.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            PropValue::Yaml(text) => {
                let mut map = s.serialize_map(Some(1))?;
                map.serialize_entry(YAML_KEY, text)?;
                map.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for PropValue {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(PropValueVisitor)
    }
}

struct PropValueVisitor;

impl<'de> Visitor<'de> for PropValueVisitor {
    type Value = PropValue;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a string, number, boolean, null, array or {\"$yaml\": text}")
    }

    fn visit_bool<E>(self, v: bool) -> Result<PropValue, E> {
        Ok(PropValue::Bool(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<PropValue, E> {
        Ok(PropValue::Int(v))
    }

    fn visit_u64<E>(self, v: u64) -> Result<PropValue, E> {
        Ok(match i64::try_from(v) {
            Ok(i) => PropValue::Int(i),
            Err(_) => PropValue::Float(v as f64),
        })
    }

    fn visit_f64<E>(self, v: f64) -> Result<PropValue, E> {
        Ok(PropValue::Float(v))
    }

    fn visit_str<E>(self, v: &str) -> Result<PropValue, E> {
        Ok(PropValue::String(v.to_string()))
    }

    fn visit_string<E>(self, v: String) -> Result<PropValue, E> {
        Ok(PropValue::String(v))
    }

    fn visit_unit<E>(self) -> Result<PropValue, E> {
        Ok(PropValue::Null)
    }

    fn visit_none<E>(self) -> Result<PropValue, E> {
        Ok(PropValue::Null)
    }

    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<PropValue, D::Error> {
        d.deserialize_any(self)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<PropValue, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element()? {
            items.push(item);
        }
        Ok(PropValue::List(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<PropValue, A::Error> {
        let mut text = None;
        while let Some(key) = map.next_key::<String>()? {
            if key == YAML_KEY && text.is_none() {
                text = Some(map.next_value::<String>()?);
            } else {
                return Err(de::Error::custom(format!(
                    "unexpected key {key:?}: objects are only allowed as {{\"{YAML_KEY}\": text}}"
                )));
            }
        }
        text.map(PropValue::Yaml)
            .ok_or_else(|| de::Error::custom(format!("missing \"{YAML_KEY}\" key")))
    }
}
