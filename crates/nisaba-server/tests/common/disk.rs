//! Vault files, changed the way editors, agents, git and sync tools change
//! them. Paths are relative to the vault and use `/`.

use std::path::{Path, PathBuf};

pub fn file(vault: &Path, rel: &str) -> PathBuf {
    vault.join(rel)
}

pub fn read(vault: &Path, rel: &str) -> Option<String> {
    std::fs::read_to_string(vault.join(rel)).ok()
}

/// Write a file in place, creating folders.
pub fn write(vault: &Path, rel: &str, content: &str) {
    let p = vault.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, content).unwrap();
}

/// Write with Windows line endings, as some editors and agents do.
pub fn write_crlf(vault: &Path, rel: &str, content: &str) {
    write(
        vault,
        rel,
        &content.replace("\r\n", "\n").replace('\n', "\r\n"),
    );
}

/// Save like VS Code, vim or Obsidian: a temp file renamed over the original.
pub fn editor_save(vault: &Path, rel: &str, content: &str) {
    let tmp = format!("{rel}.tmp");
    write(vault, &tmp, content);
    std::fs::rename(vault.join(&tmp), vault.join(rel)).unwrap();
}

/// Add text at the end of a file.
pub fn append(vault: &Path, rel: &str, text: &str) {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(vault.join(rel))
        .unwrap();
    f.write_all(text.as_bytes()).unwrap();
}

/// Move a file, creating the target folder. Errors are returned, since the
/// bridge may have moved or trashed the file first.
pub fn rename(vault: &Path, from: &str, to: &str) -> std::io::Result<()> {
    let target = vault.join(to);
    std::fs::create_dir_all(target.parent().unwrap())?;
    std::fs::rename(vault.join(from), target)
}

pub fn copy(vault: &Path, from: &str, to: &str) -> std::io::Result<()> {
    let target = vault.join(to);
    std::fs::create_dir_all(target.parent().unwrap())?;
    std::fs::copy(vault.join(from), target).map(|_| ())
}

pub fn remove(vault: &Path, rel: &str) -> std::io::Result<()> {
    std::fs::remove_file(vault.join(rel))
}

/// The `id` in a file's frontmatter.
pub fn id_in(content: &str) -> Option<String> {
    prop(content, "id")
}

/// A string property from a file's frontmatter.
pub fn prop(content: &str, key: &str) -> Option<String> {
    match nisaba_core::parse(content).props.get(key) {
        Some(nisaba_core::PropValue::String(s)) => Some(s.clone()),
        _ => None,
    }
}

pub fn body_of(content: &str) -> String {
    nisaba_core::parse(content).body
}

/// The id in the file at `rel`, if the file exists and has one.
pub fn file_id(vault: &Path, rel: &str) -> Option<String> {
    read(vault, rel).and_then(|s| id_in(&s))
}

/// File names in a folder, as the file system spells them.
pub fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|it| {
            it.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// `.md` file names in a folder.
pub fn md_names(dir: &Path) -> Vec<String> {
    names(dir)
        .into_iter()
        .filter(|n| n.ends_with(".md"))
        .collect()
}

/// Every Markdown file the bridge tracks, relative and sorted: no `.trash/`,
/// no hidden folders, `.nisaba/` included.
pub fn tracked(vault: &Path) -> Vec<String> {
    nisaba_server::vault::disk::walk(vault)
}

/// The path of the tracked file holding `id`, if there is exactly one.
pub fn find_id(vault: &Path, id: &str) -> Option<String> {
    let mut hits = tracked(vault)
        .into_iter()
        .filter(|rel| file_id(vault, rel).as_deref() == Some(id));
    let first = hits.next()?;
    hits.next().is_none().then_some(first)
}
