//! Keeps file commands inside the vault the user picked.
//!
//! The vault root is set only by `open_vault`, which shows the native folder
//! picker. Every command that takes a path checks it against that root, so a
//! script running in the webview (for example from a malicious synced note)
//! cannot read or write files elsewhere on the machine.

use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

#[derive(Default)]
pub struct VaultRoot(pub Mutex<Option<PathBuf>>);

impl VaultRoot {
    pub fn set(&self, root: &Path) -> Result<(), String> {
        let canonical = root.canonicalize().map_err(|e| e.to_string())?;
        *self.0.lock().map_err(|_| "vault lock poisoned")? = Some(canonical);
        Ok(())
    }
}

/// Ok if `path` is the vault root or inside it. The path does not need to exist yet.
pub fn check(root: &tauri::State<'_, VaultRoot>, path: &str) -> Result<(), String> {
    let guard = root.0.lock().map_err(|_| "vault lock poisoned")?;
    let Some(root) = guard.as_ref() else {
        return Err("No vault is open".into());
    };
    let resolved = resolve(Path::new(path))?;
    if resolved.starts_with(root) {
        Ok(())
    } else {
        Err(format!("Path is outside the open vault: {path}"))
    }
}

/// Canonicalize the longest existing prefix and append the rest, refusing `..`
/// in the part that does not exist yet.
fn resolve(path: &Path) -> Result<PathBuf, String> {
    let mut existing = path.to_path_buf();
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        let name = existing
            .file_name()
            .ok_or_else(|| format!("Invalid path: {}", path.display()))?
            .to_os_string();
        rest.push(name);
        if !existing.pop() {
            return Err(format!("Invalid path: {}", path.display()));
        }
    }
    let mut out = existing.canonicalize().map_err(|e| e.to_string())?;
    for part in rest.into_iter().rev() {
        if Path::new(&part)
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        {
            return Err("Path may not contain ..".into());
        }
        out.push(part);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::resolve;

    #[test]
    fn resolves_new_files_under_existing_dirs() {
        let dir = std::env::temp_dir();
        let p = resolve(&dir.join("nisaba-guard-test").join("new.md")).unwrap();
        assert!(p.starts_with(dir.canonicalize().unwrap()));
    }

    #[test]
    fn parent_dirs_in_existing_part_are_canonicalized() {
        let dir = std::env::temp_dir();
        let sneaky = dir.join("..").join(dir.file_name().unwrap()).join("x.md");
        let p = resolve(&sneaky).unwrap();
        assert!(p.starts_with(dir.canonicalize().unwrap()));
    }
}
