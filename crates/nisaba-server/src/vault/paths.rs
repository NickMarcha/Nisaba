//! Which paths in the vault the bridge looks at, and which names it may write.
//!
//! Paths are relative to the vault root and use `/`, as in the manifest.

use crate::markdown::safe_path;

/// Folders the bridge never reads or writes, at any depth. Hidden folders and
/// files (a name starting with `.`) are skipped as well, which also covers the
/// bridge's own temp files. The one exception is [`SHARED_DIR`].
pub const SKIP_DIRS: &[&str] = &[".git", ".obsidian", ".trash"];

/// Schemas and saved views: `.nisaba/` at the vault root. Its `.md` files are
/// records like any other note and sync. Everything else in it (a legacy
/// `views.json`, caches) is ignored. Nothing per-user or per-device belongs
/// here, since the folder syncs; the server keeps its own state in the data
/// folder.
pub const SHARED_DIR: &str = ".nisaba";

/// Where files go when their doc is deleted, relative to the vault root.
pub const TRASH: &str = ".trash";

/// Names Windows refuses for a file or folder, with or without an extension.
const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn hidden_or_skipped(part: &str) -> bool {
    part.starts_with('.')
        || SKIP_DIRS
            .iter()
            .any(|d| d.eq_ignore_ascii_case(part.trim_end_matches(['.', ' '])))
}

/// True for a Markdown file the bridge should track: ends in `.md` and has no
/// hidden or skipped component, except `.nisaba` as the first one.
pub fn tracked(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    rel.len() > 3
        && rel.to_ascii_lowercase().ends_with(".md")
        && parts.iter().enumerate().all(|(i, p)| {
            let shared = i == 0 && parts.len() > 1 && p.eq_ignore_ascii_case(SHARED_DIR);
            !p.is_empty() && (shared || !hidden_or_skipped(p))
        })
}

/// A manifest path the bridge may write: safe (no `..`, no drive letters, no
/// characters Windows forbids) and not in a skipped or hidden folder.
pub fn writable(path: &str) -> bool {
    safe_path(path).is_some() && tracked(path)
}

fn reserved_part(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or(part).trim_end();
    RESERVED.iter().any(|r| r.eq_ignore_ascii_case(stem))
}

/// The name to use on disk when `path` has a component Windows cannot store:
/// a reserved device name (`CON.md` becomes `CON_.md`) or a name ending in a
/// dot or a space (`a.` becomes `a._`). None when the path is fine as it is.
///
/// This applies on every platform, so the name is the same on every device.
pub fn windows_safe(path: &str) -> Option<String> {
    let mut changed = false;
    let parts: Vec<String> = path
        .split('/')
        .map(|part| {
            if reserved_part(part) {
                changed = true;
                let stem_len = part.find('.').unwrap_or(part.len());
                format!("{}_{}", &part[..stem_len], &part[stem_len..])
            } else if part.ends_with(['.', ' ']) {
                changed = true;
                format!("{part}_")
            } else {
                part.to_string()
            }
        })
        .collect();
    changed.then(|| parts.join("/"))
}

/// Case-insensitive key for a path, since Windows and macOS file systems are.
pub fn key(path: &str) -> String {
    path.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracked_paths() {
        assert!(tracked("a.md"));
        assert!(tracked("notes/Sub/A.MD"));
        assert!(tracked(".nisaba/schemas/topic.md"));
        assert!(tracked(".nisaba/views/pipeline.md"));
        assert!(tracked(".nisaba/x.md"));
        for no in [
            ".a.md",
            ".git/x.md",
            "x/.obsidian/y.md",
            ".trash/a.md",
            ".nisaba/views.json",
            ".nisaba/.cache/v.md",
            ".nisaba/views/.v.md.nisaba-tmp",
            ".nisaba.md",
            "sub/.nisaba/v.md",
            "a.txt",
            ".a.md.nisaba-tmp",
            "a.md~",
            "x//a.md",
        ] {
            assert!(!tracked(no), "{no}");
        }
    }

    #[test]
    fn reserved_names() {
        assert_eq!(windows_safe("CON.md").as_deref(), Some("CON_.md"));
        assert_eq!(
            windows_safe("dir/nul.txt.md").as_deref(),
            Some("dir/nul_.txt.md")
        );
        assert_eq!(windows_safe("aux/x.md").as_deref(), Some("aux_/x.md"));
        assert_eq!(windows_safe("com1.md").as_deref(), Some("com1_.md"));
        assert_eq!(windows_safe("a. /b.md").as_deref(), Some("a. _/b.md"));
        assert_eq!(windows_safe("console.md"), None);
        assert_eq!(windows_safe("notes/CONTEXT.md"), None);
        assert_eq!(windows_safe("a.md"), None);
    }

    #[test]
    fn writable_paths() {
        assert!(writable("notes/a (2).md"));
        assert!(!writable("../a.md"));
        assert!(!writable(".git/a.md"));
        assert!(writable(".nisaba/schemas/topic.md"));
        assert!(!writable("a:b.md"));
        assert!(!writable("C:/a.md"));
    }
}
