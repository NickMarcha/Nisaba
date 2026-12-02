//! Configuration from environment variables.

use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub enum Mode {
    /// One workspace, named by `workspace`.
    Single,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub mode: Mode,
    pub addr: String,
    pub data_dir: PathBuf,
    pub workspace: String,
    /// None means anyone who can reach the server can read and change every note.
    pub token: Option<String>,
    pub web_dir: Option<PathBuf>,
    pub compact_min_rows: usize,
    pub compact_idle: Duration,
    pub doc_idle: Duration,
    pub markdown_debounce: Duration,
    pub maintenance_every: Duration,
    pub busy_timeout: Duration,
    /// Soft limit for all live Loro docs, in bytes. Loro frees caches above it.
    pub loro_memory: Option<u64>,
    pub max_message_bytes: usize,
    /// Vault mode: keep this folder and the workspace in step both ways,
    /// instead of writing the Markdown copy.
    pub vault_dir: Option<PathBuf>,
    /// How long the vault watcher waits for a burst of file events to end.
    pub vault_watch_debounce: Duration,
    /// Wait this long after a vault file disappears before deleting its doc.
    pub vault_delete_grace: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            mode: Mode::Single,
            addr: "0.0.0.0:8765".into(),
            data_dir: PathBuf::from("data"),
            workspace: "main".into(),
            token: None,
            web_dir: None,
            compact_min_rows: 200,
            compact_idle: Duration::from_secs(60),
            doc_idle: Duration::from_secs(600),
            markdown_debounce: Duration::from_millis(500),
            maintenance_every: Duration::from_secs(5),
            busy_timeout: Duration::from_secs(5),
            loro_memory: None,
            max_message_bytes: 256 << 20,
            vault_dir: None,
            vault_watch_debounce: Duration::from_millis(100),
            vault_delete_grace: Duration::from_millis(500),
        }
    }
}

/// Listen address: `NISABA_ADDR`, or the prototype server's `NISABA_SYNC_ADDR`.
pub fn addr_from_env() -> String {
    std::env::var("NISABA_ADDR")
        .or_else(|_| std::env::var("NISABA_SYNC_ADDR"))
        .unwrap_or_else(|_| Config::default().addr)
}

pub fn valid_workspace_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

impl Config {
    pub fn from_env() -> Result<Config, String> {
        let d = Config::default();
        let var = |k: &str| {
            std::env::var(k)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let num = |k: &str, default: u64| -> Result<u64, String> {
            var(k).map_or(Ok(default), |v| {
                v.parse()
                    .map_err(|_| format!("{k} must be a whole number, got {v:?}"))
            })
        };
        let mode = match var("NISABA_MODE").as_deref() {
            None | Some("single") => Mode::Single,
            Some("multi") => return Err("NISABA_MODE=multi is not built yet".into()),
            Some(other) => return Err(format!("NISABA_MODE must be single, got {other:?}")),
        };
        let workspace = var("NISABA_WORKSPACE").unwrap_or(d.workspace);
        if !valid_workspace_name(&workspace) {
            return Err(format!(
                "NISABA_WORKSPACE may only hold letters, digits, - and _, got {workspace:?}"
            ));
        }
        Ok(Config {
            mode,
            addr: addr_from_env(),
            data_dir: var("NISABA_DATA_DIR")
                .map(PathBuf::from)
                .unwrap_or(d.data_dir),
            workspace,
            token: var("NISABA_TOKEN"),
            web_dir: var("NISABA_WEB_DIR").map(PathBuf::from),
            compact_min_rows: num("NISABA_COMPACT_MIN_ROWS", d.compact_min_rows as u64)? as usize,
            compact_idle: Duration::from_secs(num(
                "NISABA_COMPACT_IDLE_SECS",
                d.compact_idle.as_secs(),
            )?),
            doc_idle: Duration::from_secs(num("NISABA_DOC_IDLE_SECS", d.doc_idle.as_secs())?),
            markdown_debounce: Duration::from_millis(num(
                "NISABA_MARKDOWN_DEBOUNCE_MS",
                d.markdown_debounce.as_millis() as u64,
            )?),
            maintenance_every: d.maintenance_every,
            busy_timeout: d.busy_timeout,
            loro_memory: var("NISABA_LORO_MEMORY_MB")
                .map(|v| v.parse::<u64>().map(|mb| mb << 20))
                .transpose()
                .map_err(|_| "NISABA_LORO_MEMORY_MB must be a whole number".to_string())?,
            max_message_bytes: (num("NISABA_MAX_MESSAGE_MB", (d.max_message_bytes >> 20) as u64)?
                as usize)
                << 20,
            vault_dir: var("NISABA_VAULT_DIR").map(PathBuf::from),
            vault_watch_debounce: d.vault_watch_debounce,
            vault_delete_grace: d.vault_delete_grace,
        })
    }
}
