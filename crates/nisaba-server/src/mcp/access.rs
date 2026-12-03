//! Agent tokens and what each one may see and change.
//!
//! A token is 32 random bytes from the OS, shown once as 64 hex characters.
//! The database keeps only its SHA-256, so a copy of `workspace.db` gives no
//! working token. The main `NISABA_TOKEN` also works on `/mcp`, as the owner,
//! with write access to the whole vault.

use sha2::{Digest, Sha256};

use crate::storage::AgentToken;
use crate::vault::paths::SHARED_DIR;

/// Name of the main token on `/mcp`, and in the manifest's `peers` map.
pub const OWNER: &str = "owner";

/// Who is calling `/mcp`, and what the token allows.
#[derive(Clone, Debug, PartialEq)]
pub struct Access {
    /// The agent token's id; None for the main token.
    pub token_id: Option<String>,
    pub name: String,
    pub write: bool,
    /// Path prefix ending in `/`. None for the whole vault.
    pub folder: Option<String>,
}

impl Access {
    pub fn owner() -> Access {
        Access {
            token_id: None,
            name: OWNER.into(),
            write: true,
            folder: None,
        }
    }

    pub fn from_row(t: &AgentToken) -> Access {
        Access {
            token_id: Some(t.id.clone()),
            name: t.name.clone(),
            write: t.access == "write",
            folder: t.folder.clone(),
        }
    }

    /// Key for the Loro peer id this caller edits with.
    pub fn key(&self) -> String {
        self.token_id.clone().unwrap_or_else(|| OWNER.into())
    }

    /// True when a note at `path` exists for this caller. A folder limit is a
    /// plain prefix, compared with case, so `projects/` never covers
    /// `.nisaba/` and a token sees schemas and views only when its folder is
    /// `.nisaba/` or it has none.
    pub fn sees(&self, path: &str) -> bool {
        match &self.folder {
            Some(f) => path.starts_with(f.as_str()),
            None => true,
        }
    }

    /// One line for the agent, in `initialize`.
    pub fn describe(&self) -> String {
        let what = if self.write {
            "read and change"
        } else {
            "read"
        };
        match &self.folder {
            Some(f) => format!("This token can {what} notes under {f} only."),
            None => format!("This token can {what} every note in the vault."),
        }
    }
}

/// True for paths in `.nisaba/`, where schemas and saved views live.
pub fn in_shared_dir(path: &str) -> bool {
    path.split('/')
        .next()
        .is_some_and(|p| p.eq_ignore_ascii_case(SHARED_DIR))
        && path.contains('/')
}

/// A new token: 64 hex characters from the OS random source.
pub fn new_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| format!("no random source: {e}"))?;
    Ok(hex(&bytes))
}

/// SHA-256 of a token, in lower-case hex: what the database stores.
pub fn hash_token(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

/// A random Loro peer id for one caller in one server run.
pub fn new_peer() -> u64 {
    let mut bytes = [0u8; 8];
    if getrandom::fill(&mut bytes).is_err() {
        // Not a secret, only needs to differ from other peers.
        bytes = (crate::storage::now_ms() as u64 ^ 0x9e37_79b9_7f4a_7c15).to_le_bytes();
    }
    // Loro reserves u64::MAX; JavaScript reads peers as decimal strings.
    u64::from_le_bytes(bytes) >> 1
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A folder limit as typed: `projects`, `/projects/`, `projects\x` all
/// become `projects/` (`projects/x/`). None for empty input, which means the
/// whole vault.
pub fn normalise_folder(input: &str) -> Result<Option<String>, String> {
    let p = input.trim().replace('\\', "/");
    let p = p.trim_matches('/');
    if p.is_empty() {
        return Ok(None);
    }
    for part in p.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err("The folder has an empty or relative part.".into());
        }
        if part.chars().any(|c| c.is_control()) {
            return Err("The folder name has a control character.".into());
        }
    }
    Ok(Some(format!("{p}/")))
}

/// Clean up a note path given by an agent, or say why it cannot be used.
/// The same rules as the web client's `normalisePath`: `.md` is added,
/// hidden names are refused except `.nisaba/` at the top, and the result
/// must be a path the vault bridge writes.
pub fn normalise_path(input: &str) -> Result<String, String> {
    let mut p = input.trim().replace('\\', "/");
    if p.is_empty() {
        return Err("The path is empty.".into());
    }
    if !p.to_ascii_lowercase().ends_with(".md") {
        p.push_str(".md");
    }
    if p.starts_with('/') {
        return Err("Use a path inside the vault, without a leading /.".into());
    }
    if p.chars()
        .any(|c| c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|'))
    {
        return Err("The path has a character that file systems do not allow.".into());
    }
    let parts: Vec<&str> = p.split('/').collect();
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() || *part == "." || *part == ".." {
            return Err("The path has an empty or relative part.".into());
        }
        let shared = i == 0 && *part == SHARED_DIR && parts.len() > 1;
        if part.starts_with('.') && !shared {
            return Err("Names starting with a dot are hidden and do not sync.".into());
        }
        if part.ends_with([' ', '.']) {
            return Err("Names cannot end with a space or a dot.".into());
        }
    }
    if !crate::vault::paths::writable(&p) {
        return Err(format!("{p} is not a path Nisaba can write."));
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_and_hashes() {
        let t = new_token().unwrap();
        assert_eq!(t.len(), 64);
        assert!(t.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(t, new_token().unwrap());
        assert_eq!(
            hash_token("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn folders() {
        assert_eq!(normalise_folder("  ").unwrap(), None);
        assert_eq!(normalise_folder("/projects").unwrap().unwrap(), "projects/");
        assert_eq!(normalise_folder("a\\b/").unwrap().unwrap(), "a/b/");
        assert!(normalise_folder("a/../b").is_err());
        let a = Access {
            folder: Some("projects/".into()),
            ..Access::owner()
        };
        assert!(a.sees("projects/x.md"));
        assert!(!a.sees("Projects/x.md"));
        assert!(!a.sees(".nisaba/views/v.md"));
        assert!(Access::owner().sees(".nisaba/views/v.md"));
    }

    #[test]
    fn paths() {
        assert_eq!(normalise_path(" a/b ").unwrap(), "a/b.md");
        assert_eq!(
            normalise_path(".nisaba/views/v.md").unwrap(),
            ".nisaba/views/v.md"
        );
        assert!(normalise_path("/a.md").is_err());
        assert!(normalise_path("../a.md").is_err());
        assert!(normalise_path(".git/a.md").is_err());
        assert!(normalise_path("a/.hidden.md").is_err());
        assert!(normalise_path("a:b.md").is_err());
        assert!(normalise_path(".trash/a.md").is_err());
        assert!(in_shared_dir(".nisaba/views/v.md"));
        assert!(!in_shared_dir("notes/.nisaba.md"));
    }
}
