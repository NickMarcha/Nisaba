//! The sync server, run inside the app on the open vault.
//!
//! It listens on 127.0.0.1 on a free port, with a token made at each start.
//! Other programs on this machine and web pages in any browser can reach that
//! port, so the server also refuses requests whose `Host` is not a loopback
//! name (DNS rebinding) and browser requests from any origin but the app's.
//! The window gets the address and the token over IPC, never in a URL.

use std::path::{Path, PathBuf};

use nisaba_server::{Config, RunningServer};

/// Where the window's page comes from: `tauri://localhost` on Linux and
/// macOS, `http://tauri.localhost` on Windows (`https://` if the app is ever
/// switched to the https scheme).
pub const APP_ORIGINS: &[&str] = &[
    "tauri://localhost",
    "http://tauri.localhost",
    "https://tauri.localhost",
];

/// The workspace name inside the data folder. One vault is one workspace.
pub const WORKSPACE: &str = "main";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upstream {
    /// `ws://` or `wss://` URL of the remote server's `/sync`.
    pub url: String,
    pub token: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Options {
    /// The vault folder.
    pub vault: PathBuf,
    /// This vault's data folder: the workspace database and history.
    pub data: PathBuf,
    pub upstream: Option<Upstream>,
    /// Origins allowed besides [`APP_ORIGINS`], such as the dev server's page.
    pub extra_origins: Vec<String>,
}

/// A running server for one vault.
pub struct Local {
    pub server: RunningServer,
    pub token: String,
    pub vault: PathBuf,
}

impl Local {
    pub fn http(&self) -> String {
        format!("http://{}", self.server.addr)
    }

    pub fn ws(&self) -> String {
        format!("ws://{}", self.server.addr)
    }

    /// Write out pending files and close the database.
    pub async fn stop(self) {
        self.server.shutdown().await;
    }
}

/// 32 random bytes as hex.
pub fn new_token() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the OS random source works");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The server configuration the app uses.
pub fn config(opts: &Options, token: &str) -> Config {
    let mut origins: Vec<String> = APP_ORIGINS.iter().map(|o| o.to_string()).collect();
    origins.extend(opts.extra_origins.iter().cloned());
    Config {
        addr: "127.0.0.1:0".into(),
        data_dir: opts.data.clone(),
        workspace: WORKSPACE.into(),
        token: Some(token.to_string()),
        loopback_only: true,
        allowed_origins: Some(origins),
        vault_dir: Some(opts.vault.clone()),
        upstream_url: opts.upstream.as_ref().map(|u| u.url.clone()),
        upstream_token: opts.upstream.as_ref().and_then(|u| u.token.clone()),
        ..Config::default()
    }
}

/// Why the server for a vault did not start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartError {
    /// The folder is not there: an unplugged drive, a renamed folder.
    Missing(PathBuf),
    Other(String),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StartError::Missing(p) => write!(f, "The folder {} cannot be found.", p.display()),
            StartError::Other(e) => write!(f, "{e}"),
        }
    }
}

/// Start the server on a vault folder. The folder must exist: the app never
/// creates a vault where one was before, since that is how an unplugged
/// drive looks.
pub async fn start(opts: Options) -> Result<Local, StartError> {
    if !opts.vault.is_dir() {
        return Err(StartError::Missing(opts.vault.clone()));
    }
    std::fs::create_dir_all(&opts.data)
        .map_err(|e| StartError::Other(format!("Cannot create {}: {e}", opts.data.display())))?;
    let token = new_token();
    let server = RunningServer::start(config(&opts, &token))
        .await
        .map_err(StartError::Other)?;
    Ok(Local {
        server,
        token,
        vault: opts.vault,
    })
}

/// What the user typed as the remote server, as the `/sync` WebSocket URL:
/// `https://notes.example.com` becomes `wss://notes.example.com/sync`. A
/// `?workspace=` part is kept.
pub fn upstream_url(input: &str) -> Result<String, String> {
    let input = input.trim();
    let mut url = url::Url::parse(input).map_err(|_| format!("{input:?} is not an address"))?;
    let scheme = match url.scheme() {
        "https" | "wss" => "wss",
        "http" | "ws" => "ws",
        other => return Err(format!("Use an https:// address, not {other}://")),
    };
    url.set_scheme(scheme)
        .map_err(|_| format!("{input:?} is not an address"))?;
    if url.host_str().is_none() {
        return Err(format!("{input:?} has no host name"));
    }
    if url.query_pairs().any(|(k, _)| k == "token") {
        return Err("Put the token in its own field, not in the address".into());
    }
    let path = url.path().trim_end_matches('/').to_string();
    if !path.ends_with("/sync") {
        url.set_path(&format!("{path}/sync"));
    }
    url.set_fragment(None);
    Ok(url.to_string())
}

/// The folder's real path, as the app stores it and keys its data by.
pub fn canonical(path: &Path) -> std::io::Result<PathBuf> {
    nisaba_server::vault::disk::canonical_root(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upstream_urls() {
        assert_eq!(
            upstream_url("https://notes.example.com").unwrap(),
            "wss://notes.example.com/sync"
        );
        assert_eq!(
            upstream_url("https://notes.example.com/").unwrap(),
            "wss://notes.example.com/sync"
        );
        assert_eq!(
            upstream_url("wss://h:4410/sync").unwrap(),
            "wss://h:4410/sync"
        );
        assert_eq!(
            upstream_url("http://192.168.1.5:8765").unwrap(),
            "ws://192.168.1.5:8765/sync"
        );
        assert_eq!(
            upstream_url("https://h/sync?workspace=team").unwrap(),
            "wss://h/sync?workspace=team"
        );
        assert!(upstream_url("notes.example.com").is_err());
        assert!(upstream_url("ftp://h").is_err());
        assert!(upstream_url("https://h/?token=abc").is_err());
    }

    #[test]
    fn tokens_are_long_and_differ() {
        let (a, b) = (new_token(), new_token());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
    }
}
