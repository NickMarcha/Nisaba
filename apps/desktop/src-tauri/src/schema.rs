//! Schema loader for user-defined property schemas.
//! Reads vault/schemas/{core,plugin,userdefined}/ with precedence: userdefined > plugin > core.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

const RESERVED_KEYS: &[&str] = &["block_ids", "type", "tags"];

/// Property type for schema-defined fields.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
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

/// Definition of a single property in a schema.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PropertyDef {
    #[serde(rename = "type")]
    pub prop_type: PropertyType,
    #[serde(default)]
    pub options: Option<Vec<String>>,
    #[serde(rename = "target_type", default)]
    pub target_type: Option<String>,
}

/// Schema definition for a block type (e.g. task, topic).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Schema {
    #[serde(rename = "type")]
    pub schema_type: Option<String>,
    pub name: String,
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub properties: HashMap<String, PropertyDef>,
}

fn parse_frontmatter(content: &str) -> Option<serde_yaml::Value> {
    let content = content.trim_start();
    if !content.starts_with("---") {
        return None;
    }
    let rest = &content[3..];
    let end = rest.find("\n---")?;
    let yaml_str = rest[..end].trim();
    serde_yaml::from_str(yaml_str).ok()
}

fn load_schema_from_file(path: &Path) -> Option<Schema> {
    let content = fs::read_to_string(path).ok()?;
    let raw = parse_frontmatter(&content)?;
    let schema: Schema = serde_yaml::from_value(raw).ok()?;
    if schema.schema_type.as_deref() != Some("schema") {
        return None;
    }
    Some(schema)
}

/// Loads all schemas from a vault. Precedence: userdefined > plugin > core.
pub fn load_schemas(vault_path: &Path) -> HashMap<String, Schema> {
    let mut schemas = HashMap::new();

    for subdir in ["core", "plugin", "userdefined"] {
        let dir = vault_path.join("schemas").join(subdir);
        if !dir.is_dir() {
            continue;
        }
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().map_or(true, |e| e != "md") {
                continue;
            }
            if let Some(schema) = load_schema_from_file(&path) {
                schemas.insert(schema.name.clone(), schema);
            }
        }
    }

    schemas
}

/// Ensure vault has schema directories and core schemas. Copies built-in schemas if missing.
pub fn init_vault_schemas(vault_path: &Path) -> Result<(), String> {
    let schemas_dir = vault_path.join("schemas");
    let core_dir = schemas_dir.join("core");
    fs::create_dir_all(&core_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(schemas_dir.join("plugin")).map_err(|e| e.to_string())?;
    fs::create_dir_all(schemas_dir.join("userdefined")).map_err(|e| e.to_string())?;

    let core_schemas = [
        ("task", include_str!("schemas/core/task.md")),
        ("project", include_str!("schemas/core/project.md")),
        ("person", include_str!("schemas/core/person.md")),
        ("topic", include_str!("schemas/core/topic.md")),
    ];

    for (name, content) in core_schemas {
        let path = schemas_dir.join("core").join(format!("{}.md", name));
        if !path.exists() {
            fs::write(&path, content).map_err(|e| e.to_string())?;
        }
    }

    Ok(())
}

/// Check if a frontmatter key is reserved and should not be stored as a property.
pub fn is_reserved_key(key: &str) -> bool {
    RESERVED_KEYS.contains(&key)
}
