//! The vault manifest and the rules the server enforces on it.
//!
//! The manifest is a Loro doc with the reserved id `_manifest`. Its root map
//! `files` maps each record id to a map:
//!
//! - `path`: where the file lives, relative to the vault, with `/`
//! - `deleted`: true once someone deleted the file
//! - `deletedAtVersion`: the file doc's version vector when it was deleted,
//!   as `{peer: counter}`
//! - `restoredAfterDelete`: set by the server when an edit undid a delete
//! - `collision`: set by the server when it renamed the file to avoid a clash
//! - `conflictOf`: set by the server on a conflict copy, the id it copies
//!
//! Clients create an entry map only for files they create, so that a rename on
//! one device and a delete on another both apply.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use loro::{Container, LoroDoc, LoroMap, LoroValue, ValueOrContainer, VersionVector};

pub const FILES: &str = "files";

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Entry {
    pub path: Option<String>,
    pub deleted: bool,
    /// Raw `deletedAtVersion` value, kept to copy into the restore notice.
    pub deleted_at: Option<LoroValue>,
}

impl Entry {
    pub fn live_path(&self) -> Option<&str> {
        if self.deleted {
            None
        } else {
            self.path.as_deref()
        }
    }
}

pub type Entries = BTreeMap<String, Entry>;

pub fn entries(manifest: &LoroDoc) -> Entries {
    let mut out = Entries::new();
    let LoroValue::Map(files) = manifest.get_map(FILES).get_deep_value() else {
        return out;
    };
    for (id, v) in files.iter() {
        let LoroValue::Map(m) = v else { continue };
        out.insert(
            id.clone(),
            Entry {
                path: match m.get("path") {
                    Some(LoroValue::String(s)) => Some(s.to_string()),
                    _ => None,
                },
                deleted: matches!(m.get("deleted"), Some(LoroValue::Bool(true))),
                deleted_at: m.get("deletedAtVersion").cloned(),
            },
        );
    }
    out
}

/// Ids whose entry differs between two readings of the manifest.
pub fn changed_ids(before: &Entries, after: &Entries) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (id, e) in after {
        if before.get(id) != Some(e) {
            out.insert(id.clone());
        }
    }
    for id in before.keys() {
        if !after.contains_key(id) {
            out.insert(id.clone());
        }
    }
    out
}

fn entry_map(manifest: &LoroDoc, id: &str) -> Option<LoroMap> {
    match manifest.get_map(FILES).get(id) {
        Some(ValueOrContainer::Container(Container::Map(m))) => Some(m),
        _ => None,
    }
}

/// `{peer: counter}` (peer as a decimal string, as `loro-crdt` writes it) to a version vector.
pub fn vv_from_value(v: &LoroValue) -> VersionVector {
    let mut vv = VersionVector::new();
    if let LoroValue::Map(m) = v {
        for (peer, counter) in m.iter() {
            let counter = match counter {
                LoroValue::I64(c) => *c,
                LoroValue::Double(c) => *c as i64,
                _ => continue,
            };
            if let (Ok(peer), Ok(counter)) = (peer.parse::<u64>(), i32::try_from(counter)) {
                vv.insert(peer, counter);
            }
        }
    }
    vv
}

pub fn vv_to_value(vv: &VersionVector) -> LoroValue {
    let m: HashMap<String, LoroValue> = vv
        .iter()
        .map(|(p, c)| (p.to_string(), LoroValue::I64(*c as i64)))
        .collect();
    LoroValue::from(m)
}

/// Edits beat deletes: if the file's doc has ops the deleting device had not
/// seen, undo the delete and record why, so the UI can show a notice.
/// Returns true when the manifest changed (uncommitted).
pub fn restore_if_edited(
    manifest: &LoroDoc,
    id: &str,
    entry: &Entry,
    doc_vv: &VersionVector,
) -> bool {
    if !entry.deleted {
        return false;
    }
    let seen = entry
        .deleted_at
        .as_ref()
        .map(vv_from_value)
        .unwrap_or_default();
    if seen.includes_vv(doc_vv) {
        return false;
    }
    let Some(m) = entry_map(manifest, id) else {
        return false;
    };
    let _ = m.insert("deleted", false);
    let mut notice = HashMap::new();
    notice.insert("at".to_string(), LoroValue::from(iso_now().as_str()));
    notice.insert(
        "reason".to_string(),
        LoroValue::from("edited while the delete was happening"),
    );
    notice.insert(
        "deletedAtVersion".to_string(),
        entry.deleted_at.clone().unwrap_or(LoroValue::Null),
    );
    let _ = m.insert("restoredAfterDelete", LoroValue::from(notice));
    true
}

/// Split `dir/name.ext` into `dir/name` and `.ext`, the way the spike does.
fn split_ext(path: &str) -> (&str, &str) {
    let name_start = path.rfind('/').map_or(0, |i| i + 1);
    match path[name_start..].rfind('.') {
        Some(dot) if dot > 0 => path.split_at(name_start + dot),
        _ => (path, ""),
    }
}

/// `name (2).md`, `name (3).md`, ...: the first name not in `taken` (lower-cased paths).
pub fn free_name(wanted: &str, taken: &BTreeSet<String>) -> String {
    let (stem, ext) = split_ext(wanted);
    (2..)
        .map(|k| format!("{stem} ({k}){ext}"))
        .find(|p| !taken.contains(&p.to_lowercase()))
        .expect("an unbounded range always has a free name")
}

/// Give every live file a path no other live file has (case-insensitive, for
/// Windows and macOS). The file that already held the path keeps it; the
/// others get `name (2).md`, `name (3).md`, ordered by id. The new name is
/// stored in the manifest, so it does not shift when the other file goes away.
///
/// Only paths held by at least one id in `only` are looked at: the ids the
/// change being checked touched. A collision that arrived from an upstream
/// server is left for that server to settle, so every device ends up with
/// its decision.
///
/// Returns the renamed ids (manifest changes are uncommitted).
pub fn resolve_collisions(
    manifest: &LoroDoc,
    before: &Entries,
    now: &Entries,
    only: &BTreeSet<String>,
) -> Vec<String> {
    let mut by_path: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for (id, e) in now {
        if let Some(p) = e.live_path() {
            by_path.entry(p.to_lowercase()).or_default().push(id);
        }
    }
    let mut taken: BTreeSet<String> = by_path.keys().cloned().collect();
    let mut renamed = Vec::new();
    for (lower, ids) in &by_path {
        if ids.len() < 2 || !ids.iter().any(|id| only.contains(*id)) {
            continue;
        }
        let held_before = |id: &&&str| {
            before
                .get(**id)
                .and_then(Entry::live_path)
                .is_some_and(|p| p.to_lowercase() == *lower)
        };
        let keeper = ids.iter().find(held_before).unwrap_or(&ids[0]);
        for id in ids.iter().filter(|id| *id != keeper) {
            let wanted = now[*id].path.clone().unwrap_or_default();
            let name = free_name(&wanted, &taken);
            taken.insert(name.to_lowercase());
            let Some(m) = entry_map(manifest, id) else {
                continue;
            };
            let _ = m.insert("path", name.as_str());
            let mut notice = HashMap::new();
            notice.insert("wanted".to_string(), LoroValue::from(wanted.as_str()));
            notice.insert("at".to_string(), LoroValue::from(iso_now().as_str()));
            let _ = m.insert("collision", LoroValue::from(notice));
            renamed.push(id.to_string());
        }
    }
    renamed
}

/// Add the manifest entry for a conflict copy, next to the original.
pub fn add_conflict_copy(manifest: &LoroDoc, copy_id: &str, of: &str, of_path: Option<&str>) {
    let path = match of_path {
        Some(p) => {
            let (stem, ext) = split_ext(p);
            format!("{stem} (conflict){ext}")
        }
        None => format!("{copy_id}.md"),
    };
    let Ok(m) = manifest
        .get_map(FILES)
        .insert_container(copy_id, LoroMap::new())
    else {
        return;
    };
    let _ = m.insert("path", path.as_str());
    let _ = m.insert("deleted", false);
    let mut notice = HashMap::new();
    notice.insert("of".to_string(), LoroValue::from(of));
    notice.insert("at".to_string(), LoroValue::from(iso_now().as_str()));
    notice.insert(
        "reason".to_string(),
        LoroValue::from("created on two devices with different content"),
    );
    let _ = m.insert("conflictOf", LoroValue::from(notice));
}

/// Add an entry for a file this device created. Uncommitted.
pub fn add_file(manifest: &LoroDoc, id: &str, path: &str) {
    if let Ok(m) = manifest.get_map(FILES).insert_container(id, LoroMap::new()) {
        let _ = m.insert("path", path);
        let _ = m.insert("deleted", false);
    }
}

/// Change a file's path. Uncommitted. False when there is no entry.
pub fn set_path(manifest: &LoroDoc, id: &str, path: &str) -> bool {
    entry_map(manifest, id).is_some_and(|m| m.insert("path", path).is_ok())
}

/// Mark a file deleted, recording the version of its doc this device had
/// seen (`at`), or undelete it (`at` is None). Uncommitted.
pub fn set_deleted(manifest: &LoroDoc, id: &str, at: Option<&VersionVector>) -> bool {
    let Some(m) = entry_map(manifest, id) else {
        return false;
    };
    let _ = m.insert("deleted", at.is_some());
    if let Some(vv) = at {
        let _ = m.insert("deletedAtVersion", vv_to_value(vv));
    }
    true
}

/// Record why a file got another name than the one asked for, as
/// `key: {wanted, at}` (`collision`, or `reservedName` for Windows names).
pub fn note_renamed(manifest: &LoroDoc, id: &str, key: &str, wanted: &str) {
    if let Some(m) = entry_map(manifest, id) {
        let mut notice = HashMap::new();
        notice.insert("wanted".to_string(), LoroValue::from(wanted));
        notice.insert("at".to_string(), LoroValue::from(iso_now().as_str()));
        let _ = m.insert(key, LoroValue::from(notice));
    }
}

/// Current UTC time as `2026-12-02T10:15:30.123Z`.
pub fn iso_now() -> String {
    let ms = crate::storage::now_ms();
    let (secs, millis) = (ms.div_euclid(1000), ms.rem_euclid(1000));
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add(m: &LoroDoc, id: &str, path: &str) {
        let e = m
            .get_map(FILES)
            .insert_container(id, LoroMap::new())
            .unwrap();
        e.insert("path", path).unwrap();
        e.insert("deleted", false).unwrap();
    }

    #[test]
    fn collision_keeps_the_holder_and_stores_the_new_name() {
        let m = LoroDoc::new();
        add(&m, "b", "untitled.md");
        m.commit();
        let before = entries(&m);
        add(&m, "a", "Untitled.md");
        m.commit();
        let now = entries(&m);
        let none = BTreeSet::new();
        assert!(resolve_collisions(&m, &before, &now, &none).is_empty());
        let changed = changed_ids(&before, &now);
        assert_eq!(
            resolve_collisions(&m, &before, &now, &changed),
            vec!["a".to_string()]
        );
        m.commit();
        let after = entries(&m);
        assert_eq!(after["b"].path.as_deref(), Some("untitled.md"));
        assert_eq!(after["a"].path.as_deref(), Some("Untitled (2).md"));
    }

    #[test]
    fn names() {
        assert_eq!(split_ext("dir/a.b/c.md"), ("dir/a.b/c", ".md"));
        assert_eq!(split_ext("dir.x/noext"), ("dir.x/noext", ""));
        assert_eq!(split_ext(".hidden"), (".hidden", ""));
        let taken: BTreeSet<String> = ["a.md", "a (2).md"].iter().map(|s| s.to_string()).collect();
        assert_eq!(free_name("a.md", &taken), "a (3).md");
    }

    #[test]
    fn vv_round_trip() {
        let mut vv = VersionVector::new();
        vv.insert(u64::MAX - 3, 12);
        assert_eq!(vv_from_value(&vv_to_value(&vv)), vv);
    }

    #[test]
    fn iso_format() {
        let s = iso_now();
        assert_eq!(s.len(), 24, "{s}");
        assert!(s.starts_with("20") && s.ends_with('Z'));
    }
}
