//! JS interop: a `loro-crdt` client in Node against the Rust server.
//!
//! Ignored by default because it needs Node and the `loro-crdt` package. Run with
//!
//!     cargo test --test js_interop -- --ignored --nocapture
//!
//! `LORO_CRDT` points at the package directory; the default is the copy in
//! `spikes/loro-sync/node_modules` (loro-crdt 1.19.1).

mod common;

use std::path::PathBuf;
use std::process::Stdio;

use common::*;

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn node_client_and_rust_client_see_each_other() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let loro = std::env::var("LORO_CRDT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| manifest_dir.join("../../spikes/loro-sync/node_modules/loro-crdt"));
    assert!(
        loro.join("package.json").exists(),
        "loro-crdt not found at {}",
        loro.display()
    );

    let dir = tempfile::tempdir().unwrap();
    let server = start(config(dir.path())).await;
    let mut rust = Client::new("rust", &url(&server));
    rust.connect().await.unwrap();
    rust.create("shared", "shared.md", "---\nid: shared\n---\nfrom rust.\n")
        .await;

    let node = tokio::process::Command::new("node")
        .arg(manifest_dir.join("tests/interop.mjs"))
        .arg(url(&server))
        .arg(TOKEN)
        .arg(&loro)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("node is installed");

    // Wait for the Node client's edit, then answer it.
    assert!(
        rust.pump_until(|c| c.text("shared").starts_with("from js. "))
            .await
    );
    assert!(
        rust.pump_until(|c| c
            .entries()
            .get("js-note")
            .and_then(|e| e.path.clone())
            .as_deref()
            == Some("js-note.md"))
            .await
    );
    assert_eq!(rust.text("js-note"), "written in node\n");
    rust.edit("shared", |d| {
        let t = d.get_text("body");
        t.insert(t.len_unicode(), "rust again\n").unwrap();
    })
    .await;

    let out = node.wait_with_output().await.unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    println!("node: {stdout}{}", String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success());
    let result: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(result["fromRust"], "from rust.\n");
    assert_eq!(result["rustPath"], "shared.md");
    assert_eq!(result["final"], "from js. from rust.\nrust again\n");
    assert_eq!(result["final"].as_str().unwrap(), rust.text("shared"));

    server.flush_markdown().await;
    let md = md_root(dir.path());
    assert_eq!(
        std::fs::read_to_string(md.join("js-note.md")).unwrap(),
        "---\nid: js-note\n---\nwritten in node\n"
    );
    server.shutdown().await;
}
