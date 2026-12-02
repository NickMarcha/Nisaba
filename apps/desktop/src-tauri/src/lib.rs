mod commands;
mod indexer;
mod schema;
mod vault_guard;
mod watcher;

use std::sync::{Arc, Mutex};
use std::sync::mpsc;
use tracing_subscriber::EnvFilter;

pub struct VaultWatcherState {
    pub stop_tx: Arc<Mutex<Option<mpsc::Sender<()>>>>,
}

/// Whether this copy can update itself. Only the Windows installer build and the
/// AppImage can: the AUR/deb/rpm packages are updated by the package manager, and
/// the portable Windows zip ships a `.portable` marker next to the exe.
#[tauri::command]
fn updater_supported() -> bool {
    if cfg!(debug_assertions) {
        return false;
    }
    if cfg!(target_os = "windows") {
        let portable = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join(".portable").exists()))
            .unwrap_or(false);
        return !portable;
    }
    if cfg!(target_os = "linux") {
        return std::env::var_os("APPIMAGE").is_some();
    }
    false
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "nisaba_desktop=info".into()),
        )
        .with_target(true)
        .init();

    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .manage(vault_guard::VaultRoot::default())
        .manage(VaultWatcherState {
            stop_tx: Arc::new(Mutex::new(None)),
        })
        .invoke_handler(tauri::generate_handler![
            commands::open_vault,
            commands::list_vault_files,
            commands::read_file,
            commands::write_file,
            commands::rename_file,
            commands::index_vault,
            commands::query_blocks,
            commands::query_links,
            commands::query_files,
            commands::watch_vault,
            commands::load_schemas,
            commands::load_view_config,
            commands::save_view_config,
            commands::update_block_property,
            commands::log_from_frontend,
            updater_supported,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
