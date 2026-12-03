//! The app's local server without the window, for the web client's
//! end-to-end tests (`npm run test:desktop`): the same configuration and data
//! layout as the app, plus one more allowed origin for the page the tests
//! load from their own static server.
//!
//!   cargo run --example serve -- <vault folder> <app data folder> <page origin>
//!
//! Prints one JSON line with the address and the token, then serves until
//! stdin closes.

use nisaba_desktop::local::{self, Options};
use nisaba_desktop::places::Places;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [vault, data, origin] = args.as_slice() else {
        eprintln!("usage: serve <vault folder> <app data folder> <page origin>");
        std::process::exit(2);
    };
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let places = Places {
        root: data.into(),
        webview: None,
        portable: false,
    };
    let vault = local::canonical(std::path::Path::new(vault)).expect("the vault folder exists");
    let key = vault.display().to_string();
    let server = local::start(Options {
        vault,
        data: places.vault_data(&key),
        upstream: None,
        extra_origins: vec![origin.clone()],
    })
    .await
    .unwrap_or_else(|e| {
        eprintln!("serve: {e}");
        std::process::exit(1);
    });
    println!(
        "{}",
        serde_json::json!({ "http": server.http(), "ws": server.ws(), "token": server.token })
    );
    // Serve until the test closes stdin (or goes away).
    tokio::task::spawn_blocking(|| {
        let mut sink = String::new();
        while std::io::stdin().read_line(&mut sink).is_ok_and(|n| n > 0) {}
    })
    .await
    .ok();
    server.stop().await;
}
