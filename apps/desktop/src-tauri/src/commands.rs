//! The IPC commands, and the state behind them: which vault is open and the
//! server running on it.
//!
//! The window calls these and nothing else (see `capabilities/default.json`):
//! read the state, choose and open a vault, set the remote server, update the
//! app. Notes never pass through IPC; the web client talks to the local
//! server as it would to any server.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Manager, State};
use tokio::sync::Mutex;

use crate::local::{self, Local, StartError, Upstream};
use crate::places::{vault_key, Places, Settings};

pub struct Desktop {
    places: Places,
    extra_origins: Vec<String>,
    inner: Arc<Mutex<Inner>>,
}

#[derive(Default)]
struct Inner {
    settings: Settings,
    /// The vault the window shows, or tried to open.
    vault: Option<String>,
    running: Option<Local>,
    problem: Option<StartError>,
}

/// What the window needs to know, from `desktop_state` and every command
/// that changes it.
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub vault: Option<String>,
    pub server: Option<ServerView>,
    pub problem: Option<ProblemView>,
    pub recent: Vec<RecentView>,
    pub upstream: Option<UpstreamView>,
    pub portable: bool,
    pub version: String,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ServerView {
    pub http: String,
    pub ws: String,
    pub token: String,
    pub workspace: String,
    /// Name for the window's storage (IndexedDB, index): per vault, since
    /// the port changes on every start.
    pub store: String,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProblemView {
    /// `missing` for a folder that cannot be found, `failed` otherwise.
    pub kind: &'static str,
    pub message: String,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RecentView {
    pub path: String,
    pub name: String,
    pub available: bool,
}

/// The remote server and its token, which Settings can show.
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct UpstreamView {
    pub url: String,
    pub has_token: bool,
    pub token: Option<String>,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct UpdateView {
    pub version: String,
    pub current: String,
}

fn folder_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

impl Desktop {
    pub fn new(places: Places, extra_origins: Vec<String>) -> Desktop {
        let settings = places.load_settings();
        Desktop {
            places,
            extra_origins,
            inner: Arc::new(Mutex::new(Inner {
                settings,
                ..Inner::default()
            })),
        }
    }

    /// Open the last vault in the background. Commands wait until it is done.
    pub fn open_last(&self, app: AppHandle) {
        let Ok(mut guard) = self.inner.clone().try_lock_owned() else {
            return;
        };
        let places = self.places.clone();
        let extra = self.extra_origins.clone();
        tauri::async_runtime::spawn(async move {
            if let Some(last) = guard.settings.last().map(str::to_string) {
                open(&places, &extra, &mut guard, last).await;
                set_title(&app, &guard);
            }
        });
    }

    fn view(&self, inner: &Inner) -> View {
        let server = inner.running.as_ref().map(|l| ServerView {
            http: l.http(),
            ws: l.ws(),
            token: l.token.clone(),
            workspace: local::WORKSPACE.into(),
            store: format!(
                "desktop:{}",
                vault_key(inner.vault.as_deref().unwrap_or(""))
            ),
        });
        let upstream = inner
            .vault
            .as_deref()
            .and_then(|v| self.places.load_upstream(v))
            .map(|u| UpstreamView {
                url: u.url,
                has_token: u.token.is_some(),
                token: u.token,
            });
        View {
            vault: inner.vault.clone(),
            server,
            problem: inner.problem.as_ref().map(|p| match p {
                StartError::Missing(path) => ProblemView {
                    kind: "missing",
                    message: format!(
                        "The vault folder {} cannot be found. If it is on a removable drive or a network share, connect it and try again.",
                        path.display()
                    ),
                },
                StartError::Other(e) => ProblemView {
                    kind: "failed",
                    message: format!("The vault could not be opened: {e}"),
                },
            }),
            recent: inner
                .settings
                .recent
                .iter()
                .map(|p| RecentView {
                    path: p.clone(),
                    name: folder_name(p),
                    available: Path::new(p).is_dir(),
                })
                .collect(),
            upstream,
            portable: self.places.portable,
            version: env!("CARGO_PKG_VERSION").into(),
        }
    }

    /// Stop the server, writing out what is pending.
    pub async fn shutdown(&self) {
        let mut inner = self.inner.lock().await;
        if let Some(l) = inner.running.take() {
            l.stop().await;
        }
    }
}

/// Stop the running server, if any, and start one on `vault`.
async fn open(places: &Places, extra: &[String], inner: &mut Inner, vault: String) {
    if let Some(l) = inner.running.take() {
        l.stop().await;
    }
    inner.vault = Some(vault.clone());
    inner.problem = None;
    let opts = local::Options {
        vault: PathBuf::from(&vault),
        data: places.vault_data(&vault),
        upstream: places.load_upstream(&vault),
        extra_origins: extra.to_vec(),
    };
    match local::start(opts).await {
        Ok(l) => {
            tracing::info!(vault = %vault, addr = %l.server.addr, "vault open");
            inner.running = Some(l);
            places.describe_vault(&vault);
            inner.settings.opened(&vault);
            if let Err(e) = places.save_settings(&inner.settings) {
                tracing::warn!(error = %e, "could not save the settings");
            }
        }
        Err(e) => {
            tracing::warn!(vault = %vault, error = %e, "vault not opened");
            inner.problem = Some(e);
        }
    }
}

fn set_title(app: &AppHandle, inner: &Inner) {
    let title = match &inner.vault {
        Some(v) => format!("{} - Nisaba", folder_name(v)),
        None => "Nisaba".into(),
    };
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_title(&title);
    }
}

/// The current state. Waits while a vault is being opened.
#[tauri::command]
pub async fn desktop_state(desktop: State<'_, Desktop>) -> Result<View, String> {
    let inner = desktop.inner.lock().await;
    Ok(desktop.view(&inner))
}

/// The folder picker. None when cancelled.
#[tauri::command]
pub async fn choose_folder(app: AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title("Choose a vault folder")
        .pick_folder(move |f| {
            let _ = tx.send(f);
        });
    let picked = rx.await.map_err(|e| e.to_string())?;
    match picked {
        None => Ok(None),
        Some(p) => {
            let path = p.into_path().map_err(|e| e.to_string())?;
            Ok(Some(path.display().to_string()))
        }
    }
}

/// Open a vault folder, stopping the server on the one open now.
#[tauri::command]
pub async fn open_vault(
    app: AppHandle,
    desktop: State<'_, Desktop>,
    path: String,
) -> Result<View, String> {
    let dir = PathBuf::from(path.trim());
    if !dir.is_dir() {
        return Err(format!("{} is not a folder.", dir.display()));
    }
    let canonical = local::canonical(&dir).map_err(|e| e.to_string())?;
    let mut inner = desktop.inner.lock().await;
    open(
        &desktop.places,
        &desktop.extra_origins,
        &mut inner,
        canonical.display().to_string(),
    )
    .await;
    set_title(&app, &inner);
    Ok(desktop.view(&inner))
}

/// Try the current vault again, for a drive that was connected meanwhile.
#[tauri::command]
pub async fn retry_vault(app: AppHandle, desktop: State<'_, Desktop>) -> Result<View, String> {
    let mut inner = desktop.inner.lock().await;
    let vault = inner
        .vault
        .clone()
        .or_else(|| inner.settings.last().map(str::to_string));
    if let Some(v) = vault {
        open(&desktop.places, &desktop.extra_origins, &mut inner, v).await;
        set_title(&app, &inner);
    }
    Ok(desktop.view(&inner))
}

/// Remove a folder from the recent list. Its data folder is kept.
#[tauri::command]
pub async fn forget_vault(desktop: State<'_, Desktop>, path: String) -> Result<View, String> {
    let mut inner = desktop.inner.lock().await;
    inner.settings.forget(&path);
    desktop.places.save_settings(&inner.settings)?;
    Ok(desktop.view(&inner))
}

/// Set or clear the remote server for the open vault, and restart the local
/// server with it. `token`: None keeps the stored one, an empty string
/// removes it.
#[tauri::command]
pub async fn set_upstream(
    desktop: State<'_, Desktop>,
    url: String,
    token: Option<String>,
) -> Result<View, String> {
    let mut inner = desktop.inner.lock().await;
    let vault = inner.vault.clone().ok_or("No vault is open.")?;
    let upstream = if url.trim().is_empty() {
        None
    } else {
        let url = local::upstream_url(&url)?;
        let old = desktop.places.load_upstream(&vault);
        let token = match token.map(|t| t.trim().to_string()) {
            None => old.and_then(|o| o.token),
            Some(t) if t.is_empty() => None,
            Some(t) => Some(t),
        };
        Some(Upstream { url, token })
    };
    desktop.places.save_upstream(&vault, upstream.as_ref())?;
    open(&desktop.places, &desktop.extra_origins, &mut inner, vault).await;
    Ok(desktop.view(&inner))
}

/// Only the Windows installer build and the AppImage update themselves. The
/// portable zip carries a `.portable` marker; the AUR, deb and rpm packages
/// are updated by the package manager.
fn updater_supported() -> bool {
    if cfg!(debug_assertions) || crate::places::portable_dir().is_some() {
        return false;
    }
    if cfg!(target_os = "windows") {
        return true;
    }
    if cfg!(target_os = "linux") {
        return std::env::var_os("APPIMAGE").is_some();
    }
    false
}

/// A newer release on GitHub, if this build updates itself and there is one.
#[tauri::command]
pub async fn check_update(app: AppHandle) -> Result<Option<UpdateView>, String> {
    use tauri_plugin_updater::UpdaterExt;
    if !updater_supported() {
        return Ok(None);
    }
    let update = app
        .updater()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?;
    Ok(update.map(|u| UpdateView {
        version: u.version,
        current: u.current_version,
    }))
}

/// Download and install the update, stop the server, restart the app.
#[tauri::command]
pub async fn install_update(app: AppHandle, desktop: State<'_, Desktop>) -> Result<(), String> {
    use tauri_plugin_updater::UpdaterExt;
    if !updater_supported() {
        return Err("This copy of Nisaba does not update itself.".into());
    }
    let update = app
        .updater()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?
        .ok_or("There is no update.")?;
    update
        .download_and_install(|_, _| {}, || {})
        .await
        .map_err(|e| e.to_string())?;
    desktop.shutdown().await;
    app.restart();
}
