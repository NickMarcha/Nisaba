//! File operations for the bridge: reads and writes with retries for files
//! another process holds open, atomic writes, moves, the trash, and walking
//! the vault.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::paths::{self, TRASH};

/// Hash of a file's content after line endings are normalised, so a file
/// saved with CRLF hashes the same as the LF version the bridge wrote.
pub fn hash(content: &str) -> String {
    let norm = nisaba_core::normalize_newlines(content);
    let digest = Sha256::digest(norm.as_bytes());
    digest[..16].iter().map(|b| format!("{b:02x}")).collect()
}

/// The folder's real path, so watcher paths match it whatever case or short
/// (8.3) name it was given with. On Windows the `\\?\` prefix is dropped for
/// plain drive paths.
pub fn canonical_root(root: &Path) -> io::Result<PathBuf> {
    let c = std::fs::canonicalize(root)?;
    let s = c.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => Ok(PathBuf::from(rest)),
        _ => Ok(c),
    }
}

pub fn abs(root: &Path, rel: &str) -> PathBuf {
    let mut p = root.to_path_buf();
    p.extend(rel.split('/'));
    p
}

/// `root/a/b.md` as `a/b.md`. None outside the root or for names that are not UTF-8.
pub fn rel(root: &Path, path: &Path) -> Option<String> {
    let rest = path.strip_prefix(root).ok()?;
    let parts: Option<Vec<&str>> = rest.components().map(|c| c.as_os_str().to_str()).collect();
    let parts = parts?;
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Sharing violations and access-denied errors on Windows are usually an
/// antivirus scanner, an indexer or the editor still holding the file.
fn transient(e: &io::Error) -> bool {
    cfg!(windows)
        && (matches!(e.raw_os_error(), Some(32 | 33))
            || e.kind() == io::ErrorKind::PermissionDenied)
}

/// Run `op`, retrying with backoff (10 ms up to 320 ms) while the error looks transient.
fn retry<T>(mut op: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut wait = Duration::from_millis(10);
    for _ in 0..6 {
        match op() {
            Err(e) if transient(&e) => {
                std::thread::sleep(wait);
                wait *= 2;
            }
            other => return other,
        }
    }
    op()
}

/// How long ago the file was last modified. None when that cannot be told,
/// or the time is in the future (a clock that differs, on a network drive).
pub fn age(root: &Path, rel: &str) -> Option<Duration> {
    let modified = std::fs::metadata(abs(root, rel)).ok()?.modified().ok()?;
    std::time::SystemTime::now().duration_since(modified).ok()
}

/// Read a file as text. Ok(None) when it does not exist.
pub fn read(root: &Path, rel: &str) -> io::Result<Option<String>> {
    match retry(|| std::fs::read(abs(root, rel))) {
        Ok(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "the file is not UTF-8")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Write to a temp file in the same folder, then rename it into place, so
/// other programs never see half a file.
pub fn write_atomic(root: &Path, rel: &str, content: &str) -> io::Result<()> {
    let target = abs(root, rel);
    let dir = target.parent().expect("a file in the vault has a parent");
    std::fs::create_dir_all(dir)?;
    let name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let tmp = dir.join(format!(".{name}.nisaba-tmp"));
    retry(|| std::fs::write(&tmp, content.as_bytes()))?;
    retry(|| std::fs::rename(&tmp, &target)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Move a file within the vault, creating folders as needed and removing
/// folders the move left empty. Works for case-only renames.
pub fn rename(root: &Path, from: &str, to: &str) -> io::Result<()> {
    let target = abs(root, to);
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir)?;
    }
    retry(|| std::fs::rename(abs(root, from), &target))?;
    prune_dirs(root, from);
    Ok(())
}

/// Move a file to `.trash/<rel>`, replacing an older file there.
pub fn trash(root: &Path, rel: &str) -> io::Result<()> {
    let to = format!("{TRASH}/{rel}");
    let target = abs(root, &to);
    if target.exists() {
        let _ = std::fs::remove_file(&target);
    }
    rename(root, rel, &to)
}

/// Remove folders left empty by a move, up to the root.
fn prune_dirs(root: &Path, rel: &str) {
    let mut parts: Vec<&str> = rel.split('/').collect();
    parts.pop();
    while !parts.is_empty() {
        if std::fs::remove_dir(abs(root, &parts.join("/"))).is_err() {
            break;
        }
        parts.pop();
    }
}

/// `rel` with the file name spelled as it is on disk. On a case-insensitive
/// file system `note.md` can be opened as `Note.md`; after a case-only rename
/// this tells which spelling is real. None when no such file exists.
pub fn actual_name(root: &Path, rel: &str) -> Option<String> {
    let (dir, name) = rel.rsplit_once('/').unwrap_or(("", rel));
    let entries = std::fs::read_dir(if dir.is_empty() {
        root.to_path_buf()
    } else {
        abs(root, dir)
    })
    .ok()?;
    let mut folded = None;
    for e in entries.flatten() {
        let Ok(n) = e.file_name().into_string() else {
            continue;
        };
        if n == name {
            return Some(rel.to_string());
        }
        if folded.is_none() && paths::key(&n) == paths::key(name) {
            folded = Some(n);
        }
    }
    folded.map(|n| {
        if dir.is_empty() {
            n
        } else {
            format!("{dir}/{n}")
        }
    })
}

/// Every tracked Markdown file under the root, sorted.
pub fn walk(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let path = e.path();
            let Some(r) = rel(root, &path) else { continue };
            let name = r.rsplit('/').next().unwrap_or(&r);
            match e.file_type() {
                Ok(t) if t.is_dir() => {
                    if paths::tracked(&format!("{r}/x.md")) && !name.is_empty() {
                        stack.push(path);
                    }
                }
                Ok(t) if t.is_file() && paths::tracked(&r) => out.push(r),
                _ => {}
            }
        }
    }
    out.sort();
    out
}

/// Tracked files under a folder given as a path relative to the root, for
/// watcher events on a whole folder (a folder moved into the vault).
pub fn walk_under(root: &Path, rel_dir: &str) -> Vec<String> {
    let dir = abs(root, rel_dir);
    if !dir.is_dir() {
        return Vec::new();
    }
    walk(root)
        .into_iter()
        .filter(|r| r.starts_with(&format!("{rel_dir}/")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crlf_hashes_like_lf() {
        assert_eq!(hash("a\r\nb\r\n"), hash("a\nb\n"));
        assert_ne!(hash("a\nb\n"), hash("a\nc\n"));
    }

    #[test]
    fn walk_skips_hidden_and_trash() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for f in [
            "a.md",
            "sub/b.md",
            ".trash/c.md",
            ".git/d.md",
            "sub/.e.md",
            "f.txt",
            ".nisaba/schemas/topic.md",
            ".nisaba/views.json",
            ".nisaba/.cache/g.md",
        ] {
            let p = abs(root, f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        }
        assert_eq!(
            walk(root),
            vec![
                ".nisaba/schemas/topic.md".to_string(),
                "a.md".to_string(),
                "sub/b.md".to_string()
            ]
        );
        assert_eq!(walk_under(root, "sub"), vec!["sub/b.md".to_string()]);
    }

    #[test]
    fn canonical_root_is_a_plain_path() {
        let dir = tempfile::tempdir().unwrap();
        let c = canonical_root(dir.path()).unwrap();
        assert!(c.is_dir());
        assert!(!c.to_string_lossy().starts_with(r"\\?\"), "{c:?}");
    }

    #[test]
    fn actual_name_finds_the_real_case() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("note.md"), "x").unwrap();
        assert_eq!(
            actual_name(dir.path(), "note.md").as_deref(),
            Some("note.md")
        );
        assert_eq!(
            actual_name(dir.path(), "Note.md").as_deref(),
            Some("note.md")
        );
        assert_eq!(actual_name(dir.path(), "other.md"), None);
    }
}
