// Index Markdown docs for blocks and links. Ported from desktop indexer.

use regex::Regex;
use serde::Deserialize;
use serde_json::json;

const RESERVED_KEYS: &[&str] = &["block_ids", "type", "tags"];

fn yaml_value_to_json(v: &serde_yaml::Value) -> Option<serde_json::Value> {
    match v {
        serde_yaml::Value::Null => Some(serde_json::Value::Null),
        serde_yaml::Value::Bool(b) => Some(serde_json::Value::Bool(*b)),
        serde_yaml::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Some(serde_json::json!(i))
            } else if let Some(f) = n.as_f64() {
                Some(serde_json::json!(f))
            } else {
                None
            }
        }
        serde_yaml::Value::String(s) => Some(serde_json::json!(s)),
        serde_yaml::Value::Sequence(seq) => {
            let arr: Vec<serde_json::Value> = seq.iter().filter_map(yaml_value_to_json).collect();
            Some(serde_json::Value::Array(arr))
        }
        serde_yaml::Value::Mapping(_) | serde_yaml::Value::Tagged(_) => None,
    }
}

fn extract_properties(raw_fm: &serde_yaml::Value) -> Option<serde_json::Value> {
    let map = raw_fm.as_mapping()?;
    let mut props = serde_json::Map::new();
    for (k, v) in map {
        let key = k.as_str()?.to_string();
        if RESERVED_KEYS.contains(&key.as_str()) {
            continue;
        }
        if let Some(val) = yaml_value_to_json(v) {
            props.insert(key, val);
        }
    }
    if props.is_empty() {
        None
    } else {
        Some(serde_json::Value::Object(props))
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct IndexedBlock {
    pub id: String,
    pub file_path: String,
    pub block_index: i32,
    pub block_type: Option<String>,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub properties: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct IndexedLink {
    pub source_file: String,
    pub target: String,
    pub relation_key: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct Frontmatter {
    #[serde(rename = "block_ids")]
    block_ids: Option<Vec<String>>,
    #[serde(default)]
    r#type: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    tags: Option<Vec<String>>,
}

fn extract_wikilink_target(s: &str) -> Option<String> {
    let re = Regex::new(r"^\[\[([^\]|]+)(?:\|[^\]]*)?\]\]$").unwrap();
    re.captures(s.trim())
        .map(|c| c.get(1).unwrap().as_str().to_string())
}

fn extract_frontmatter_relations(fm: &serde_yaml::Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let map = match fm.as_mapping() {
        Some(m) => m,
        None => return out,
    };
    for (k, v) in map {
        let key = k.as_str().unwrap_or_default().to_string();
        if key == "block_ids" || key == "type" || key == "tags" {
            continue;
        }
        match v {
            serde_yaml::Value::String(s) => {
                if let Some(target) = extract_wikilink_target(s) {
                    out.push((key, target));
                }
            }
            serde_yaml::Value::Sequence(seq) => {
                for item in seq {
                    if let Some(s) = item.as_str() {
                        if let Some(target) = extract_wikilink_target(s) {
                            out.push((key.clone(), target));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn parse_frontmatter(content: &str) -> (Option<Frontmatter>, Option<serde_yaml::Value>, &str) {
    let content = content.trim_start();
    if !content.starts_with("---") {
        return (None, None, content);
    }
    let rest = &content[3..];
    if let Some(end) = rest.find("\n---") {
        let yaml_str = rest[..end].trim();
        let body = rest[end + 4..].trim_start();
        let fm: Frontmatter = serde_yaml::from_str(yaml_str).unwrap_or_default();
        let raw: serde_yaml::Value =
            serde_yaml::from_str(yaml_str).unwrap_or(serde_yaml::Value::Null);
        return (Some(fm), Some(raw), body);
    }
    (None, None, content)
}

fn extract_wikilinks(content: &str) -> Vec<String> {
    let re = Regex::new(r"\[\[([^\]|]+)(?:\|[^\]]*)?\]\]").unwrap();
    re.captures_iter(content)
        .filter_map(|c| c.get(1))
        .map(|m| m.as_str().to_string())
        .collect::<std::collections::HashSet<_>>()
        .into_iter()
        .collect()
}

fn split_blocks(body: &str) -> Vec<String> {
    body.lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect()
}

/// Index a set of (doc_id, content) pairs. Returns blocks and links.
pub fn index_docs(
    docs: &[(String, String)],
) -> (Vec<IndexedBlock>, Vec<IndexedLink>) {
    let mut blocks = Vec::new();
    let mut links = Vec::new();

    for (path_str, content) in docs {
        let (frontmatter, raw_fm, body) = parse_frontmatter(content);

        if let Some(ref raw) = raw_fm {
            for (key, target) in extract_frontmatter_relations(raw) {
                links.push(IndexedLink {
                    source_file: path_str.clone(),
                    target,
                    relation_key: Some(key),
                });
            }
        }

        let block_ids = frontmatter
            .as_ref()
            .and_then(|f| f.block_ids.as_ref())
            .cloned()
            .unwrap_or_default();
        let block_type = frontmatter
            .as_ref()
            .and_then(|f| f.r#type.as_ref())
            .cloned();

        let properties_json = raw_fm.as_ref().and_then(extract_properties);
        let properties_str = properties_json.as_ref().map(|j| j.to_string());

        let block_contents = split_blocks(body);
        for (i, block_content) in block_contents.iter().enumerate() {
            let id = block_ids
                .get(i)
                .cloned()
                .unwrap_or_else(|| format!("{}:{}", path_str, i));
            blocks.push(IndexedBlock {
                id,
                file_path: path_str.clone(),
                block_index: i as i32,
                block_type: block_type.clone(),
                content: block_content.clone(),
                properties: properties_str.clone(),
            });
        }

        let wikilinks = extract_wikilinks(content);
        for target in wikilinks {
            links.push(IndexedLink {
                source_file: path_str.clone(),
                target,
                relation_key: None,
            });
        }
    }

    (blocks, links)
}

/// Serialize index to JSON for Yjs storage.
pub fn index_to_json(blocks: &[IndexedBlock], links: &[IndexedLink]) -> String {
    let blocks_json: Vec<serde_json::Value> = blocks
        .iter()
        .map(|b| {
            let mut obj = serde_json::Map::new();
            obj.insert("id".into(), json!(b.id));
            obj.insert("file_path".into(), json!(b.file_path));
            obj.insert("block_index".into(), json!(b.block_index));
            obj.insert("block_type".into(), json!(b.block_type));
            obj.insert("content".into(), json!(b.content));
            if let Some(ref p) = b.properties {
                obj.insert("properties".into(), serde_json::Value::String(p.clone()));
            }
            serde_json::Value::Object(obj)
        })
        .collect();
    let links_json: Vec<serde_json::Value> = links
        .iter()
        .map(|l| {
            json!({
                "source_file": l.source_file,
                "target": l.target,
                "relation_key": l.relation_key,
            })
        })
        .collect();
    serde_json::json!({ "blocks": blocks_json, "links": links_json }).to_string()
}
