//! Nisaba sync server: Loro documents over WebSocket, one SQLite file per
//! workspace, and a Markdown copy of every workspace kept on disk.
//!
//! Modules:
//! - [`protocol`]: wire format
//! - [`storage`]: SQLite update log, snapshots, compaction
//! - [`workspace`]: the actor that owns a workspace's live docs
//! - [`manifest`]: the vault manifest and its rules
//! - [`markdown`]: the Markdown copy writer
//! - [`vault`]: vault mode, the two-way file bridge
//! - [`docmodel`]: doc layout and Markdown projection
//! - [`http`]: routes, auth and the WebSocket connection loop

pub mod config;
pub mod docmodel;
pub mod http;
pub mod manifest;
pub mod markdown;
pub mod protocol;
pub mod storage;
pub mod vault;
pub mod workspace;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

pub use config::{Config, Mode};

/// A server listening on a port. Stop it with [`RunningServer::shutdown`].
pub struct RunningServer {
    pub addr: SocketAddr,
    workspaces: Vec<Arc<workspace::Handle>>,
    vault: Option<Arc<vault::Handle>>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    serve: tokio::task::JoinHandle<()>,
}

impl RunningServer {
    /// Open the workspace, bind and start serving.
    pub async fn start(config: Config) -> Result<RunningServer, String> {
        if let Some(bytes) = config.loro_memory {
            loro::set_global_memory_budget(
                loro::GlobalMemoryBudget::new().with_watermarks(bytes, bytes / 10 * 8),
            );
        }
        let settings = workspace::Settings {
            name: config.workspace.clone(),
            dir: config.data_dir.join(&config.workspace),
            compact_min_rows: config.compact_min_rows,
            compact_idle: config.compact_idle,
            doc_idle: config.doc_idle,
            markdown_debounce: config.markdown_debounce,
            markdown_copy: config.vault_dir.is_none(),
            busy_timeout: config.busy_timeout,
            maintenance_every: config.maintenance_every,
        };
        let handle = Arc::new(
            tokio::task::spawn_blocking(move || workspace::start(settings))
                .await
                .map_err(|e| e.to_string())??,
        );
        let vault = match &config.vault_dir {
            None => None,
            Some(dir) => {
                let opts = vault::Options {
                    root: dir.clone(),
                    db: workspace::db_path(&config.data_dir.join(&config.workspace)),
                    busy_timeout: config.busy_timeout,
                    watch_debounce: config.vault_watch_debounce,
                    coalesce: Duration::from_millis(10),
                    write_debounce: config.markdown_debounce,
                    delete_grace: config.vault_delete_grace,
                };
                let ws = handle.clone();
                let started = tokio::task::spawn_blocking(move || vault::start(opts, ws))
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r);
                match started {
                    Ok(v) => Some(Arc::new(v)),
                    Err(e) => {
                        let h = handle.clone();
                        let _ = tokio::task::spawn_blocking(move || h.stop()).await;
                        return Err(format!("vault: {e}"));
                    }
                }
            }
        };
        let mut map = HashMap::new();
        map.insert(handle.name.clone(), handle.clone());
        let app = http::router(
            http::Registry { workspaces: map },
            config.token.clone(),
            config.max_message_bytes,
            config.web_dir.as_deref(),
            vault.clone(),
        );
        let listener = match tokio::net::TcpListener::bind(&config.addr).await {
            Ok(l) => l,
            Err(e) => {
                let h = handle.clone();
                let v = vault.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    if let Some(v) = v {
                        v.stop();
                    }
                    h.stop()
                })
                .await;
                return Err(format!("could not listen on {}: {e}", config.addr));
            }
        };
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let serve = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = stopped.await;
                })
                .await;
        });
        tracing::info!(%addr, workspace = %config.workspace, "listening");
        Ok(RunningServer {
            addr,
            workspaces: vec![handle],
            vault,
            stop: Some(stop),
            serve,
        })
    }

    /// Write out pending Markdown and wait until it is on disk.
    pub async fn flush_markdown(&self) {
        for ws in &self.workspaces {
            let (tx, rx) = std::sync::mpsc::channel();
            if ws.send(workspace::Cmd::FlushMarkdown(tx)) {
                let _ = tokio::task::spawn_blocking(move || rx.recv()).await;
            }
        }
    }

    /// The vault bridge, in vault mode.
    pub fn vault(&self) -> Option<&vault::Handle> {
        self.vault.as_deref()
    }

    /// In vault mode: handle every pending file change and doc write now, and
    /// wait until the workspace has stored what the bridge sent.
    pub async fn flush_vault(&self) {
        if let Some(v) = self.vault.clone() {
            let _ = tokio::task::spawn_blocking(move || v.flush()).await;
        }
    }

    /// Stop the vault bridge, then the workspaces (which closes every socket
    /// and the database), then the listener.
    pub async fn shutdown(mut self) {
        if let Some(v) = self.vault.take() {
            let _ = tokio::task::spawn_blocking(move || v.stop()).await;
        }
        for ws in std::mem::take(&mut self.workspaces) {
            let _ = tokio::task::spawn_blocking(move || ws.stop()).await;
        }
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if tokio::time::timeout(Duration::from_secs(5), &mut self.serve)
            .await
            .is_err()
        {
            self.serve.abort();
        }
    }
}
