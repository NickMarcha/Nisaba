//! Where the app keeps its own files, and the settings it keeps there.
//!
//! ```text
//! <app data>/                     %APPDATA%\dev.nisaba, ~/.local/share/dev.nisaba,
//!                                 or data\ next to Nisaba.exe in the portable build
//!   settings.json                 recent vaults
//!   vaults/<key>/                 one per vault folder, keyed by its path
//!     vault.json                  which folder this is, for people looking around
//!     upstream.json               remote server and token (user-only permissions)
//!     main/workspace.db           the server's SQLite file: docs and history
//!   webview/                      portable build only: the window's storage
//! ```
//!
//! Nothing is written into the vault except the notes and `.nisaba/*.md`,
//! which sync as records.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::local::Upstream;

const MAX_RECENT: usize = 10;

#[derive(Clone, Debug)]
pub struct Places {
    pub root: PathBuf,
    /// The webview's data folder, when it is not the platform default.
    pub webview: Option<PathBuf>,
    pub portable: bool,
}

/// The folder next to the executable when it holds the `.portable` marker
/// that the portable zip ships.
pub fn portable_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    dir.join(".portable").exists().then(|| dir.to_path_buf())
}

impl Places {
    /// `app_data` is the platform's data folder for this app.
    pub fn new(app_data: PathBuf) -> Places {
        match portable_dir() {
            Some(dir) => {
                let root = dir.join("data");
                Places {
                    webview: Some(root.join("webview")),
                    root,
                    portable: true,
                }
            }
            None => Places {
                root: app_data,
                webview: None,
                portable: false,
            },
        }
    }

    /// The data folder for a vault, keyed by its path as stored in the
    /// settings. A vault moved to another folder starts a new one: the files
    /// keep their ids, so nothing is lost but local history.
    pub fn vault_data(&self, vault: &str) -> PathBuf {
        self.root.join("vaults").join(vault_key(vault))
    }

    fn settings_file(&self) -> PathBuf {
        self.root.join("settings.json")
    }

    pub fn load_settings(&self) -> Settings {
        read_json(&self.settings_file()).unwrap_or_default()
    }

    pub fn save_settings(&self, s: &Settings) -> Result<(), String> {
        write_json(&self.settings_file(), s, false)
    }

    pub fn load_upstream(&self, vault: &str) -> Option<Upstream> {
        let s: UpstreamFile = read_json(&self.vault_data(vault).join("upstream.json"))?;
        Some(Upstream {
            url: s.url,
            token: s.token,
        })
    }

    /// Store the remote server for a vault, or remove it with None. The file
    /// holds the token, so it is readable by this user only on Linux and
    /// macOS. On Windows the app data folder is already private to the user.
    pub fn save_upstream(&self, vault: &str, upstream: Option<&Upstream>) -> Result<(), String> {
        let dir = self.vault_data(vault);
        let file = dir.join("upstream.json");
        match upstream {
            None => match std::fs::remove_file(&file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            },
            Some(u) => write_json(
                &file,
                &UpstreamFile {
                    url: u.url.clone(),
                    token: u.token.clone(),
                },
                true,
            ),
        }
    }

    /// Note which folder a data folder belongs to.
    pub fn describe_vault(&self, vault: &str) {
        let info = BTreeMap::from([("vault", vault)]);
        let _ = write_json(&self.vault_data(vault).join("vault.json"), &info, false);
    }
}

pub fn vault_key(vault: &str) -> String {
    let hash = Sha256::digest(vault.as_bytes());
    hash[..8].iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Settings {
    /// Vault folders, most recent first. The first is opened on launch.
    #[serde(default)]
    pub recent: Vec<String>,
}

impl Settings {
    pub fn last(&self) -> Option<&str> {
        self.recent.first().map(String::as_str)
    }

    pub fn opened(&mut self, vault: &str) {
        self.recent.retain(|v| v != vault);
        self.recent.insert(0, vault.to_string());
        self.recent.truncate(MAX_RECENT);
    }

    pub fn forget(&mut self, vault: &str) {
        self.recent.retain(|v| v != vault);
    }
}

#[derive(Serialize, Deserialize)]
struct UpstreamFile {
    url: String,
    #[serde(default)]
    token: Option<String>,
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    let text = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str(&text) {
        Ok(v) => Some(v),
        Err(e) => {
            tracing::warn!(file = %path.display(), error = %e, "ignoring a settings file that cannot be read");
            None
        }
    }
}

/// Write to a temporary file and rename it into place. `private` makes the
/// file readable by this user only (Unix).
fn write_json<T: Serialize>(path: &Path, value: &T, private: bool) -> Result<(), String> {
    let dir = path.parent().ok_or("no parent folder")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut f = opts.open(&tmp).map_err(|e| e.to_string())?;
    f.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    f.sync_all().map_err(|e| e.to_string())?;
    drop(f);
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_vaults_are_unique_and_most_recent_first() {
        let mut s = Settings::default();
        s.opened("/a");
        s.opened("/b");
        s.opened("/a");
        assert_eq!(s.recent, ["/a", "/b"]);
        assert_eq!(s.last(), Some("/a"));
        s.forget("/a");
        assert_eq!(s.last(), Some("/b"));
    }

    #[test]
    fn upstream_file_round_trip_and_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let places = Places {
            root: dir.path().to_path_buf(),
            webview: None,
            portable: false,
        };
        let u = Upstream {
            url: "wss://h/sync".into(),
            token: Some("secret".into()),
        };
        places.save_upstream("/v", Some(&u)).unwrap();
        assert_eq!(places.load_upstream("/v"), Some(u));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(places.vault_data("/v").join("upstream.json"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        places.save_upstream("/v", None).unwrap();
        assert_eq!(places.load_upstream("/v"), None);
        assert_ne!(places.vault_data("/v"), places.vault_data("/w"));
    }
}
