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
    /// For a server only meant for this machine (the desktop app): refuse
    /// requests whose `Host` is not `127.0.0.1`, `localhost` or `[::1]`,
    /// which stops DNS rebinding, and require the token on every route,
    /// `/healthz` included. Needs `token`.
    pub loopback_only: bool,
    /// Browser origins allowed to call `/sync` and `/api`. Requests that
    /// carry another `Origin` are refused; requests without one (programs
    /// that are not browsers) are not. The listed origins also get CORS
    /// headers, so a page served from elsewhere can use the API.
    /// None turns the check off.
    pub allowed_origins: Option<Vec<String>>,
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
    /// Import a vault file only once it has not changed for this long, so a
    /// file another program is still writing is not read half-written.
    pub vault_settle: Duration,
    /// When files deleted on disk count as a mass delete, which is held back.
    pub vault_delete_guard: crate::vault::guard::Limits,
    /// Upstream sync: replicate the workspace to this server's `/sync`
    /// (`ws://` or `wss://`), as a client of it.
    pub upstream_url: Option<String>,
    pub upstream_token: Option<String>,
    /// First wait before reconnecting to the upstream; doubles up to `upstream_backoff_max`.
    pub upstream_backoff_min: Duration,
    pub upstream_backoff_max: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            mode: Mode::Single,
            addr: "0.0.0.0:8765".into(),
            data_dir: PathBuf::from("data"),
            workspace: "main".into(),
            token: None,
            loopback_only: false,
            allowed_origins: None,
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
            vault_settle: Duration::from_millis(100),
            vault_delete_guard: crate::vault::guard::Limits::default(),
            upstream_url: None,
            upstream_token: None,
            upstream_backoff_min: Duration::from_millis(500),
            upstream_backoff_max: Duration::from_secs(60),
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
            loopback_only: match var("NISABA_LOOPBACK_ONLY").as_deref() {
                None | Some("0") | Some("false") => false,
                Some("1") | Some("true") => true,
                Some(other) => {
                    return Err(format!(
                        "NISABA_LOOPBACK_ONLY must be 1 or 0, got {other:?}"
                    ))
                }
            },
            allowed_origins: var("NISABA_ALLOWED_ORIGINS").map(|v| {
                v.split([',', ' '])
                    .map(|o| o.trim().trim_end_matches('/').to_string())
                    .filter(|o| !o.is_empty())
                    .collect()
            }),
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
            vault_settle: d.vault_settle,
            vault_delete_guard: crate::vault::guard::Limits {
                files: num(
                    "NISABA_VAULT_DELETE_GUARD_FILES",
                    d.vault_delete_guard.files as u64,
                )? as usize,
                percent: u32::try_from(num(
                    "NISABA_VAULT_DELETE_GUARD_PERCENT",
                    u64::from(d.vault_delete_guard.percent),
                )?)
                .ok()
                .filter(|p| *p <= 100)
                .ok_or("NISABA_VAULT_DELETE_GUARD_PERCENT must be between 0 and 100")?,
            },
            upstream_url: match var("NISABA_UPSTREAM_URL") {
                Some(u) if u.starts_with("ws://") || u.starts_with("wss://") => Some(u),
                Some(u) => {
                    return Err(format!(
                        "NISABA_UPSTREAM_URL must start with ws:// or wss://, got {u:?}"
                    ))
                }
                None => None,
            },
            upstream_token: var("NISABA_UPSTREAM_TOKEN"),
            upstream_backoff_min: d.upstream_backoff_min,
            upstream_backoff_max: d.upstream_backoff_max,
        })
    }
}
