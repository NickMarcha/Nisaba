//! The Nisaba desktop app: the web client from `apps/web` in a Tauri window,
//! and the sync server from `crates/nisaba-server` running in this process
//! in vault mode on the folder the user picked.
//!
//! The window is kept thin. It loads the web client from the app's own
//! origin and gets the local server's address and token over IPC; the IPC
//! commands are the ones in [`commands`], for choosing the vault, the remote
//! server and updates. Everything else goes through the server, as it does
//! in a browser.

pub mod commands;
pub mod local;
pub mod places;

use tauri::{Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};
use tracing_subscriber::EnvFilter;

/// Origins of the window's own page. In a debug build the page may come
/// from the web client's dev server instead (`npm run dev:desktop`).
pub const DEV_ORIGIN: &str = "http://localhost:5173";

/// True for pages the window may show: its own. Links to anything else open
/// in the default browser.
fn is_app_url(url: &tauri::Url) -> bool {
    match url.scheme() {
        "tauri" => url.host_str() == Some("localhost"),
        "http" | "https" => {
            url.host_str() == Some("tauri.localhost")
                || (cfg!(debug_assertions) && url.origin().ascii_serialization() == DEV_ORIGIN)
        }
        "about" => url.as_str() == "about:blank",
        _ => false,
    }
}

fn open_outside(url: &tauri::Url) {
    if matches!(url.scheme(), "http" | "https" | "mailto") {
        if let Err(e) = tauri_plugin_opener::open_url(url.as_str(), None::<&str>) {
            tracing::warn!(%url, error = %e, "could not open the link");
        }
    }
}

/// Log to stderr and to `nisaba.log` in the app's data folder, since a
/// release build on Windows has no console. The file starts over once it
/// passes a few megabytes.
fn init_logging(dir: &std::path::Path) {
    use tracing_subscriber::fmt::writer::MakeWriterExt;
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "nisaba_desktop=info,nisaba_server=info".into());
    let path = dir.join("nisaba.log");
    let too_big = std::fs::metadata(&path).is_ok_and(|m| m.len() > 4 << 20);
    let file = std::fs::create_dir_all(dir).and_then(|_| {
        std::fs::OpenOptions::new()
            .create(true)
            .append(!too_big)
            .write(true)
            .truncate(too_big)
            .open(&path)
    });
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false);
    let _ = match file {
        Ok(f) => builder
            .with_writer(std::io::stderr.and(std::sync::Mutex::new(f)))
            .try_init(),
        Err(_) => builder.with_writer(std::io::stderr).try_init(),
    };
}

/// The name of the app's `.desktop` file, `Nisaba.desktop`, which the
/// bundler names after `productName`. The window's Wayland app id and X11
/// class are set to it so the desktop shows the app's icon and name.
#[cfg(target_os = "linux")]
const DESKTOP_FILE_ID: &str = "Nisaba";

/// Settings that must be in place before GTK and WebKitGTK start.
#[cfg(target_os = "linux")]
fn prepare_linux() {
    // Inside the AppImage, WebKitGTK's DMA-BUF renderer fails on NVIDIA's
    // driver ("Failed to create GBM buffer") and the window stays grey. The
    // same binary outside the AppImage works, so the renderer is turned off
    // only there, and only when the user has not set the variable.
    if std::env::var_os("APPIMAGE").is_some()
        && std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none()
    {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
    // GTK takes the Wayland app id and the X11 WM_CLASS from the program
    // name, which is the binary's (nisaba-desktop) unless set. Compositors
    // look up the .desktop file by that name.
    glib::set_prgname(Some(DESKTOP_FILE_ID));
}

pub fn run() {
    #[cfg(target_os = "linux")]
    prepare_linux();

    let app = tauri::Builder::default()
        // Two copies on one vault would run two file bridges on one folder
        // and one database. A second launch brings the first window forward.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            commands::desktop_state,
            commands::choose_folder,
            commands::open_vault,
            commands::retry_vault,
            commands::forget_vault,
            commands::set_upstream,
            commands::check_update,
            commands::install_update,
        ])
        .setup(|app| {
            let places = places::Places::new(app.path().app_data_dir()?);
            init_logging(&places.root);
            tracing::info!(data = %places.root.display(), portable = places.portable, "starting");
            let extra = if cfg!(debug_assertions) {
                vec![DEV_ORIGIN.to_string()]
            } else {
                Vec::new()
            };
            let webview_dir = places.webview.clone();
            app.manage(commands::Desktop::new(places, extra));

            let mut window =
                WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                    .title("Nisaba")
                    .inner_size(1200.0, 800.0)
                    .min_inner_size(640.0, 420.0)
                    .on_navigation(|url| {
                        let ok = is_app_url(url);
                        if !ok {
                            open_outside(url);
                        }
                        ok
                    })
                    // target="_blank" and window.open: never a second app window.
                    .on_new_window(|url, _| {
                        open_outside(&url);
                        tauri::webview::NewWindowResponse::Deny
                    });
            if let Some(dir) = webview_dir {
                window = window.data_directory(dir);
            }
            window.build()?;
            // Start the server on the last vault while the window loads.
            // After the window exists, so the vault's name can go in its
            // title; the page cannot call in before setup returns.
            app.state::<commands::Desktop>()
                .open_last(app.handle().clone());
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building the app");

    app.run(|handle, event| {
        if let RunEvent::Exit = event {
            // Write out pending files and close the database before leaving.
            let desktop = handle.state::<commands::Desktop>();
            tauri::async_runtime::block_on(desktop.shutdown());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_app_itself_loads_in_the_window() {
        let ok = |s: &str| is_app_url(&tauri::Url::parse(s).unwrap());
        assert!(ok("tauri://localhost/index.html"));
        assert!(ok("http://tauri.localhost/#note=abc"));
        assert!(!ok("https://example.com/"));
        assert!(!ok("http://127.0.0.1:8765/"));
        assert!(!ok("http://tauri.localhost.evil.example/"));
        assert!(!ok("file:///etc/passwd"));
    }
}
