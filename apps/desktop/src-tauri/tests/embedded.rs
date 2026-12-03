//! The server as the app runs it: vault mode on a folder, data in the app
//! data folder, a token made at start, loopback and origin checks. A client
//! connects the way the window does (app origin, token) and syncs a file in
//! both directions; then the app switches to another vault and back.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use loro::{ExportMode, LoroDoc};
use nisaba_desktop::local::{self, Local, Options};
use nisaba_desktop::places::Places;
use nisaba_server::protocol::{self, ClientMsg, ServerMsg, MANIFEST_ID};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

const WAIT: Duration = Duration::from_secs(20);

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn start(places: &Places, vault: &Path) -> Local {
    let vault = local::canonical(vault).unwrap();
    let key = vault.display().to_string();
    local::start(Options {
        vault,
        data: places.vault_data(&key),
        upstream: None,
        extra_origins: Vec::new(),
    })
    .await
    .expect("the server starts")
}

/// Status line of one raw request.
async fn status(local: &Local, path: &str, headers: &[(&str, &str)]) -> u16 {
    let mut tcp = tokio::net::TcpStream::connect(local.server.addr)
        .await
        .unwrap();
    let mut req = format!("GET {path} HTTP/1.1\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    tcp.write_all(req.as_bytes()).await.unwrap();
    let mut buf = [0u8; 64];
    let n = tokio::time::timeout(WAIT, tcp.read(&mut buf))
        .await
        .unwrap()
        .unwrap();
    String::from_utf8_lossy(&buf[..n])[9..12].parse().unwrap()
}

/// Open `/sync` as the window does: the token in the query (browsers cannot
/// set headers on a WebSocket) and the app's origin.
async fn connect(local: &Local, origin: &str) -> Result<Ws, u16> {
    let mut req = format!("{}/sync?token={}", local.ws(), local.token)
        .into_client_request()
        .unwrap();
    req.headers_mut().insert("Origin", origin.parse().unwrap());
    match tokio_tungstenite::connect_async(req).await {
        Ok((ws, _)) => Ok(ws),
        Err(tokio_tungstenite::tungstenite::Error::Http(r)) => Err(r.status().as_u16()),
        Err(e) => panic!("{e}"),
    }
}

async fn send(ws: &mut Ws, msg: &ClientMsg, blobs: &[&[u8]]) {
    ws.send(Message::Binary(protocol::encode(msg, blobs).into()))
        .await
        .unwrap();
}

/// Read messages, importing every doc update, until `done` says stop.
async fn pump(
    ws: &mut Ws,
    docs: &mut BTreeMap<String, LoroDoc>,
    done: impl Fn(&ServerMsg, &BTreeMap<String, LoroDoc>) -> bool,
) {
    let deadline = Instant::now() + WAIT;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let m = tokio::time::timeout(left, ws.next())
            .await
            .expect("a message in time");
        let Some(Ok(Message::Binary(frame))) = m else {
            continue;
        };
        let (msg, blobs) = protocol::decode::<ServerMsg>(&frame).unwrap();
        match &msg {
            ServerMsg::Sync { docs: ids, .. } => {
                for (id, blob) in ids.iter().zip(&blobs) {
                    docs.entry(id.clone()).or_default().import(blob).unwrap();
                }
            }
            ServerMsg::Update { id, .. } => {
                docs.entry(id.clone())
                    .or_default()
                    .import(&blobs[0])
                    .unwrap();
            }
            _ => {}
        }
        if done(&msg, docs) {
            return;
        }
    }
}

fn id_at(docs: &BTreeMap<String, LoroDoc>, path: &str) -> Option<String> {
    let m = docs.get(MANIFEST_ID)?;
    nisaba_server::manifest::entries(m)
        .into_iter()
        .find(|(_, e)| e.live_path() == Some(path))
        .map(|(id, _)| id)
}

async fn eventually(what: &str, cond: impl Fn() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for: {what}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_app_server_checks_callers_and_syncs_the_vault() {
    let app_data = tempfile::tempdir().unwrap();
    let places = Places {
        root: app_data.path().to_path_buf(),
        webview: None,
        portable: false,
    };
    let folders = tempfile::tempdir().unwrap();
    let vault = folders.path().join("Notes");
    std::fs::create_dir_all(&vault).unwrap();
    std::fs::write(vault.join("hello.md"), "# Hello\n\nFrom disk.\n").unwrap();

    let server = start(&places, &vault).await;
    assert_eq!(
        server.server.addr.ip().to_string(),
        "127.0.0.1",
        "loopback only"
    );
    let port = server.server.addr.port();
    let host = format!("127.0.0.1:{port}");
    let bearer = format!("Bearer {}", server.token);

    // Who may call it.
    assert_eq!(
        status(&server, "/healthz", &[("Host", &host)]).await,
        401,
        "no token"
    );
    assert_eq!(
        status(
            &server,
            "/healthz",
            &[("Host", &host), ("Authorization", &bearer)]
        )
        .await,
        200
    );
    let rebound = format!("notes.attacker.example:{port}");
    assert_eq!(
        status(
            &server,
            "/api/vault/status",
            &[("Host", &rebound), ("Authorization", &bearer)]
        )
        .await,
        403,
        "DNS rebinding"
    );
    assert_eq!(
        status(
            &server,
            "/api/vault/status",
            &[
                ("Host", &host),
                ("Authorization", &bearer),
                ("Origin", "https://attacker.example")
            ]
        )
        .await,
        403,
        "another web page"
    );
    assert_eq!(
        connect(&server, "https://attacker.example").await.err(),
        Some(403)
    );
    for origin in local::APP_ORIGINS {
        assert!(connect(&server, origin).await.is_ok(), "{origin}");
    }

    // The file on disk reaches the window.
    let mut ws = connect(&server, "http://tauri.localhost").await.unwrap();
    let mut docs = BTreeMap::new();
    send(
        &mut ws,
        &ClientMsg::Hello {
            workspace: local::WORKSPACE.into(),
            last_seq: 0,
            dirty: vec![],
        },
        &[],
    )
    .await;
    pump(&mut ws, &mut docs, |m, _| {
        matches!(m, ServerMsg::Sync { .. })
    })
    .await;
    let id = id_at(&docs, "hello.md").expect("hello.md is in the manifest");
    assert_eq!(
        docs[&id].get_text("body").to_string(),
        "# Hello\n\nFrom disk.\n"
    );
    let on_disk = std::fs::read_to_string(vault.join("hello.md")).unwrap();
    assert!(
        on_disk.starts_with(&format!("---\nid: {id}\n---\n")),
        "the id was written into the file: {on_disk:?}"
    );

    // An edit in the window reaches the file.
    let doc = &docs[&id];
    let before = doc.oplog_vv();
    let body = doc.get_text("body");
    body.insert(body.len_unicode(), "Typed in the window.\n")
        .unwrap();
    doc.commit();
    let update = doc.export(ExportMode::updates(&before)).unwrap();
    send(
        &mut ws,
        &ClientMsg::Update {
            id: id.clone(),
            reference: Some(1),
        },
        &[&update],
    )
    .await;
    pump(&mut ws, &mut docs, |m, _| {
        matches!(m, ServerMsg::Ack { .. })
    })
    .await;
    let file = vault.join("hello.md");
    eventually("the edit is written to the file", || {
        std::fs::read_to_string(&file)
            .is_ok_and(|t| t.ends_with("From disk.\nTyped in the window.\n"))
    })
    .await;

    // An edit on disk reaches the window.
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(
        &file,
        text.replace("From disk.", "From disk, edited in another editor."),
    )
    .unwrap();
    pump(&mut ws, &mut docs, |_, d| {
        d[&id]
            .get_text("body")
            .to_string()
            .contains("edited in another editor")
    })
    .await;
    drop(ws);

    // The app's data stays out of the vault.
    let key = local::canonical(&vault).unwrap().display().to_string();
    let data = places.vault_data(&key);
    assert!(data.join("main").join("workspace.db").exists());
    assert!(!data.starts_with(&vault));
    let in_vault: Vec<String> = std::fs::read_dir(&vault)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(in_vault, ["hello.md"], "nothing but the note in the vault");

    // Switch to another vault, as the app does: stop, start on the other folder.
    let first_token = server.token.clone();
    server.stop().await;
    let other = folders.path().join("Work");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("plan.md"), "Plan\n").unwrap();
    let second = start(&places, &other).await;
    let other_key = local::canonical(&other).unwrap().display().to_string();
    assert_ne!(
        places.vault_data(&other_key),
        data,
        "each vault has its own data folder"
    );
    let mut ws = connect(&second, "tauri://localhost").await.unwrap();
    let mut docs2 = BTreeMap::new();
    send(
        &mut ws,
        &ClientMsg::Hello {
            workspace: local::WORKSPACE.into(),
            last_seq: 0,
            dirty: vec![],
        },
        &[],
    )
    .await;
    pump(&mut ws, &mut docs2, |m, _| {
        matches!(m, ServerMsg::Sync { .. })
    })
    .await;
    assert!(id_at(&docs2, "plan.md").is_some());
    assert!(
        id_at(&docs2, "hello.md").is_none(),
        "the first vault's notes are not here"
    );
    drop(ws);
    second.stop().await;

    // And back: the first vault's docs and history are still there.
    let again = start(&places, &vault).await;
    assert_ne!(again.token, first_token, "a new token on each start");
    let mut ws = connect(&again, "tauri://localhost").await.unwrap();
    let mut docs3 = BTreeMap::new();
    send(
        &mut ws,
        &ClientMsg::Hello {
            workspace: local::WORKSPACE.into(),
            last_seq: 0,
            dirty: vec![],
        },
        &[],
    )
    .await;
    pump(&mut ws, &mut docs3, |m, _| {
        matches!(m, ServerMsg::Sync { .. })
    })
    .await;
    assert_eq!(
        id_at(&docs3, "hello.md").as_deref(),
        Some(id.as_str()),
        "same id after reopening"
    );
    assert!(docs3[&id]
        .get_text("body")
        .to_string()
        .contains("Typed in the window."));
    drop(ws);
    again.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_vault_folder_is_reported_and_not_created() {
    let app_data = tempfile::tempdir().unwrap();
    let places = Places {
        root: app_data.path().to_path_buf(),
        webview: None,
        portable: false,
    };
    let gone = app_data.path().join("unplugged-drive").join("Notes");
    let key = gone.display().to_string();
    let err = local::start(Options {
        vault: gone.clone(),
        data: places.vault_data(&key),
        upstream: None,
        extra_origins: Vec::new(),
    })
    .await
    .err()
    .expect("does not start");
    assert_eq!(err, local::StartError::Missing(gone.clone()));
    assert!(!gone.exists(), "the folder was not created");
}
