use std::fs;
use std::io::Write;
use std::path::Path;
use tauri::{command, AppHandle, Manager};
use walkdir::WalkDir;

use crate::indexer;
use crate::schema;
use crate::watcher;

#[derive(serde::Serialize)]
pub struct IndexedBlock {
    pub id: String,
    pub file_path: String,
    pub block_index: i32,
    pub block_type: Option<String>,
    pub content: String,
    pub properties: Option<String>,
}

#[derive(serde::Serialize)]
pub struct IndexedLink {
    pub source_file: String,
    pub target: String,
    /// Present for frontmatter relations (e.g. "assignee"); null for body wikilinks.
    pub relation_key: Option<String>,
}

/// Append a log line from the frontend. Log file: app_log_dir/nisaba-desktop.log
#[command]
pub fn log_from_frontend(app: AppHandle, line: String) -> Result<(), String> {
    let dir = app.path().app_log_dir().map_err(|e| e.to_string())?;
    let path = dir.join("nisaba-desktop.log");
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| e.to_string())?;
    writeln!(f, "{}", line).map_err(|e| e.to_string())?;
    Ok(())
}

#[command]
pub fn open_vault(
    vault: tauri::State<'_, crate::vault_guard::VaultRoot>,
) -> Result<Option<String>, String> {
    let Some(dir) = rfd::FileDialog::new().pick_folder() else {
        return Ok(None);
    };
    vault.set(&dir)?;
    Ok(Some(dir.to_string_lossy().into_owned()))
}

#[command]
pub fn list_vault_files(
    vault: tauri::State<'_, crate::vault_guard::VaultRoot>,
    vault_path: String,
) -> Result<Vec<String>, String> {
    crate::vault_guard::check(&vault, &vault_path)?;
    let path = Path::new(&vault_path);
    if !path.is_dir() {
        return Err("Path is not a directory".into());
    }
    let mut files = Vec::new();
    for entry in WalkDir::new(path)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        if entry.file_type().is_file() {
            let p = entry.path();
            if p.extension().map_or(false, |e| e == "md") {
                files.push(p.to_string_lossy().into_owned());
            }
        }
    }
    files.sort();
    Ok(files)
}

#[command]
pub fn read_file(
    vault: tauri::State<'_, crate::vault_guard::VaultRoot>,
    path: String,
) -> Result<String, String> {
    crate::vault_guard::check(&vault, &path)?;
    let p = Path::new(&path);
    if !p.is_file() {
        return Err("Path is not a file".into());
    }
    fs::read_to_string(p).map_err(|e| e.to_string())
}

#[command]
pub fn write_file(
    vault: tauri::State<'_, crate::vault_guard::VaultRoot>,
    path: String,
    content: String,
) -> Result<(), String> {
    crate::vault_guard::check(&vault, &path)?;
    let p = Path::new(&path);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(p, content).map_err(|e| e.to_string())
}

#[command]
pub fn rename_file(
    vault: tauri::State<'_, crate::vault_guard::VaultRoot>,
    old_path: String,
    new_path: String,
) -> Result<(), String> {
    crate::vault_guard::check(&vault, &old_path)?;
    crate::vault_guard::check(&vault, &new_path)?;
    let old_p = Path::new(&old_path);
    let new_p = Path::new(&new_path);
    if !old_p.is_file() {
        return Err("Source file does not exist".into());
    }
    if new_p.exists() {
        return Err("Target file already exists".into());
    }
    if let Some(parent) = new_p.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::rename(old_p, new_p).map_err(|e| e.to_string())
}

#[command]
pub fn index_vault(
    vault: tauri::State<'_, crate::vault_guard::VaultRoot>,
    vault_path: String,
) -> Result<(), String> {
    crate::vault_guard::check(&vault, &vault_path)?;
    indexer::index_vault(Path::new(&vault_path)).map(|_| ())
}

#[command]
pub fn load_schemas(
    vault: tauri::State<'_, crate::vault_guard::VaultRoot>,
    vault_path: String,
) -> Result<std::collections::HashMap<String, schema::Schema>, String> {
    crate::vault_guard::check(&vault, &vault_path)?;
    Ok(schema::load_schemas(Path::new(&vault_path)))
}

#[command]
pub fn load_view_config(
    vault: tauri::State<'_, crate::vault_guard::VaultRoot>,
    vault_path: String,
) -> Result<Option<String>, String> {
    crate::vault_guard::check(&vault, &vault_path)?;
    let path = Path::new(&vault_path).join(".nisaba").join("views.json");
    if path.exists() {
        fs::read_to_string(&path)
            .map(Some)
            .map_err(|e| e.to_string())
    } else {
        Ok(None)
    }
}

#[command]
pub fn save_view_config(
    vault: tauri::State<'_, crate::vault_guard::VaultRoot>,
    vault_path: String,
    config_json: String,
) -> Result<(), String> {
    crate::vault_guard::check(&vault, &vault_path)?;
    let nisaba_dir = Path::new(&vault_path).join(".nisaba");
    fs::create_dir_all(&nisaba_dir).map_err(|e| e.to_string())?;
    let path = nisaba_dir.join("views.json");
    fs::write(&path, config_json).map_err(|e| e.to_string())
}

#[command]
pub fn update_block_property(
    vault: tauri::State<'_, crate::vault_guard::VaultRoot>,
    file_path: String,
    key: String,
    value: String,
) -> Result<(), String> {
    crate::vault_guard::check(&vault, &file_path)?;
    let content = fs::read_to_string(&file_path).map_err(|e| e.to_string())?;
    let (fm_str, body) = if content.trim_start().starts_with("---") {
        let rest = &content[content.find("---").unwrap() + 3..];
        let end = rest.find("\n---").ok_or("malformed frontmatter")?;
        let fm_str = rest[..end].trim();
        let body = rest[end + 4..].trim_start();
        (fm_str.to_string(), body.to_string())
    } else {
        return Err("No frontmatter found".into());
    };

    let mut fm: serde_yaml::Value = serde_yaml::from_str(&fm_str).map_err(|e| e.to_string())?;
    let map = fm.as_mapping_mut().ok_or("Frontmatter is not a mapping")?;

    let value_yaml: serde_yaml::Value = if value.starts_with('[') {
        serde_yaml::from_str(&value).map_err(|e| e.to_string())?
    } else if value == "true" || value == "false" {
        serde_yaml::Value::Bool(value == "true")
    } else if value.parse::<i64>().is_ok() {
        serde_yaml::Value::Number(serde_yaml::Number::from(value.parse::<i64>().unwrap()))
    } else if value.parse::<f64>().is_ok() {
        serde_yaml::Value::Number(serde_yaml::Number::from(value.parse::<f64>().unwrap()))
    } else {
        serde_yaml::Value::String(value)
    };

    map.insert(serde_yaml::Value::String(key.clone()), value_yaml);

    let new_fm = serde_yaml::to_string(&fm).map_err(|e| e.to_string())?;
    let full_content = format!("---\n{}---\n{}", new_fm.trim(), body);
    fs::write(&file_path, full_content).map_err(|e| e.to_string())
}

#[command]
pub fn query_blocks(
    vault: tauri::State<'_, crate::vault_guard::VaultRoot>,
    vault_path: String,
    block_type: Option<String>,
) -> Result<Vec<IndexedBlock>, String> {
    crate::vault_guard::check(&vault, &vault_path)?;
    let db_path = Path::new(&vault_path).join("index.db");
    if !db_path.exists() {
        return Ok(Vec::new());
    }
    let conn = rusqlite::Connection::open(&db_path).map_err(|e| e.to_string())?;
    let blocks: Vec<IndexedBlock> = match block_type {
        Some(t) => conn
            .prepare("SELECT id, file_path, block_index, type, content, properties FROM blocks WHERE type = ?1 ORDER BY file_path, block_index")
            .map_err(|e| e.to_string())?
            .query_map(rusqlite::params![t], |row| {
                Ok(IndexedBlock {
                    id: row.get(0)?,
                    file_path: row.get(1)?,
                    block_index: row.get(2)?,
                    block_type: row.get(3)?,
                    content: row.get(4)?,
                    properties: row.get(5)?,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?,
        None => conn
            .prepare("SELECT id, file_path, block_index, type, content, properties FROM blocks ORDER BY file_path, block_index")
            .map_err(|e| e.to_string())?
            .query_map([], |row| {
                Ok(IndexedBlock {
                    id: row.get(0)?,
                    file_path: row.get(1)?,
                    block_index: row.get(2)?,
                    block_type: row.get(3)?,
                    content: row.get(4)?,
                    properties: row.get(5)?,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?,
    };
    Ok(blocks)
}

#[command]
pub fn watch_vault(
    vault: tauri::State<'_, crate::vault_guard::VaultRoot>,
    app: tauri::AppHandle,
    vault_path: String,
    state: tauri::State<'_, crate::VaultWatcherState>,
) -> Result<(), String> {
    crate::vault_guard::check(&vault, &vault_path)?;
    watcher::watch_vault(app, Path::new(&vault_path), state.stop_tx.clone())
}

#[command]
pub fn query_links(
    vault: tauri::State<'_, crate::vault_guard::VaultRoot>,
    vault_path: String,
    source_file: Option<String>,
    target: Option<String>,
) -> Result<Vec<IndexedLink>, String> {
    crate::vault_guard::check(&vault, &vault_path)?;
    let db_path = Path::new(&vault_path).join("index.db");
    if !db_path.exists() {
        return Ok(Vec::new());
    }
    let conn = rusqlite::Connection::open(&db_path).map_err(|e| e.to_string())?;

    let mut links = Vec::new();

    // Body wikilinks
    let link_rows: Vec<IndexedLink> = match (&source_file, &target) {
        (Some(s), None) => conn
            .prepare("SELECT source_file, target FROM links WHERE source_file = ?1")
            .map_err(|e| e.to_string())?
            .query_map(rusqlite::params![s], |row| {
                Ok(IndexedLink {
                    source_file: row.get(0)?,
                    target: row.get(1)?,
                    relation_key: None,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?,
        (None, Some(t)) => conn
            .prepare("SELECT source_file, target FROM links WHERE target = ?1")
            .map_err(|e| e.to_string())?
            .query_map(rusqlite::params![t], |row| {
                Ok(IndexedLink {
                    source_file: row.get(0)?,
                    target: row.get(1)?,
                    relation_key: None,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?,
        (Some(s), Some(t)) => conn
            .prepare("SELECT source_file, target FROM links WHERE source_file = ?1 AND target = ?2")
            .map_err(|e| e.to_string())?
            .query_map(rusqlite::params![s, t], |row| {
                Ok(IndexedLink {
                    source_file: row.get(0)?,
                    target: row.get(1)?,
                    relation_key: None,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?,
        (None, None) => conn
            .prepare("SELECT source_file, target FROM links")
            .map_err(|e| e.to_string())?
            .query_map([], |row| {
                Ok(IndexedLink {
                    source_file: row.get(0)?,
                    target: row.get(1)?,
                    relation_key: None,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?,
    };
    links.extend(link_rows);

    // Frontmatter relations
    let rel_rows: Vec<IndexedLink> = match (&source_file, &target) {
        (Some(s), None) => conn
            .prepare("SELECT source_file, relation_key, target FROM relations WHERE source_file = ?1")
            .map_err(|e| e.to_string())?
            .query_map(rusqlite::params![s], |row| {
                Ok(IndexedLink {
                    source_file: row.get(0)?,
                    target: row.get(2)?,
                    relation_key: row.get(1)?,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?,
        (None, Some(t)) => conn
            .prepare("SELECT source_file, relation_key, target FROM relations WHERE target = ?1")
            .map_err(|e| e.to_string())?
            .query_map(rusqlite::params![t], |row| {
                Ok(IndexedLink {
                    source_file: row.get(0)?,
                    target: row.get(2)?,
                    relation_key: row.get(1)?,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?,
        (Some(s), Some(t)) => conn
            .prepare("SELECT source_file, relation_key, target FROM relations WHERE source_file = ?1 AND target = ?2")
            .map_err(|e| e.to_string())?
            .query_map(rusqlite::params![s, t], |row| {
                Ok(IndexedLink {
                    source_file: row.get(0)?,
                    target: row.get(2)?,
                    relation_key: row.get(1)?,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?,
        (None, None) => conn
            .prepare("SELECT source_file, relation_key, target FROM relations")
            .map_err(|e| e.to_string())?
            .query_map([], |row| {
                Ok(IndexedLink {
                    source_file: row.get(0)?,
                    target: row.get(2)?,
                    relation_key: row.get(1)?,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?,
    };
    links.extend(rel_rows);

    Ok(links)
}

#[command]
pub fn query_files(
    vault: tauri::State<'_, crate::vault_guard::VaultRoot>,
    vault_path: String,
) -> Result<Vec<String>, String> {
    crate::vault_guard::check(&vault, &vault_path)?;
    let db_path = Path::new(&vault_path).join("index.db");
    if !db_path.exists() {
        return Ok(Vec::new());
    }
    let conn = rusqlite::Connection::open(&db_path).map_err(|e| e.to_string())?;
    let paths: Vec<String> = conn
        .prepare("SELECT path FROM files ORDER BY path")
        .map_err(|e| e.to_string())?
        .query_map([], |row| row.get(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(paths)
}
