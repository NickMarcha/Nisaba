//! Who may reach the server: the token, and for a server on this machine
//! only (the desktop app) the `Host` check against DNS rebinding and the
//! `Origin` check against other web pages.

mod common;

use common::*;
use nisaba_server::{Config, RunningServer};

/// One raw HTTP/1.1 request, so the test controls every header. Returns the
/// status and the response headers, lower-cased.
async fn request(
    server: &RunningServer,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut tcp = tokio::net::TcpStream::connect(server.addr).await.unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\n");
    if !headers.iter().any(|(k, _)| *k == "Connection") {
        req.push_str("Connection: close\r\n");
    }
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    tcp.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    // An upgrade keeps the socket open: read the head only.
    let mut chunk = [0u8; 4096];
    loop {
        let n = tokio::time::timeout(WAIT, tcp.read(&mut chunk))
            .await
            .expect("a reply")
            .unwrap();
        buf.extend_from_slice(&chunk[..n]);
        if n == 0 || buf.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    let text = String::from_utf8_lossy(&buf).to_string();
    let status = text[9..12].parse().unwrap();
    let head = text
        .split("\r\n\r\n")
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    (status, head)
}

const UPGRADE: [(&str, &str); 4] = [
    ("Upgrade", "websocket"),
    ("Connection", "Upgrade"),
    ("Sec-WebSocket-Version", "13"),
    ("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ=="),
];

fn bearer() -> String {
    format!("Bearer {TOKEN}")
}

/// The desktop app's settings: loopback only, one app origin.
fn local_config(data: &std::path::Path) -> Config {
    Config {
        loopback_only: true,
        allowed_origins: Some(vec![
            "tauri://localhost".into(),
            "http://tauri.localhost".into(),
        ]),
        ..vault_config(data, &data.join("vault"))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn defaults_check_the_token_but_not_host_or_origin() {
    let data = tmp();
    let server = start(config(data.path())).await;
    let auth = bearer();
    // A reverse proxy or a tailnet name puts any host here.
    let (s, _) = request(&server, "GET", "/healthz", &[("Host", "notes.example.com")]).await;
    assert_eq!(s, 200, "/healthz is open without the token");
    let (s, _) = request(
        &server,
        "GET",
        "/api/upstream/status",
        &[("Host", "notes.example.com")],
    )
    .await;
    assert_eq!(s, 401, "the API needs the token");
    let (s, _) = request(
        &server,
        "GET",
        "/api/upstream/status",
        &[
            ("Host", "notes.example.com"),
            ("Authorization", &auth),
            ("Origin", "https://elsewhere.example"),
        ],
    )
    .await;
    assert_eq!(
        s, 404,
        "with the token and no origin check, the route answers (upstream off)"
    );
    let mut upgrade = UPGRADE.to_vec();
    upgrade.push(("Host", "notes.example.com"));
    let (s, _) = request(&server, "GET", &format!("/sync?token={TOKEN}"), &upgrade).await;
    assert_eq!(s, 101);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn loopback_only_refuses_other_hosts_and_wants_the_token_everywhere() {
    let data = tmp();
    let server = start(local_config(data.path())).await;
    let port = server.addr.port();
    let auth = bearer();
    let local = format!("127.0.0.1:{port}");
    let named = format!("localhost:{port}");
    let v6 = format!("[::1]:{port}");
    let rebound = format!("attacker.example:{port}");

    for host in [&local, &named, &v6] {
        let (s, _) = request(
            &server,
            "GET",
            "/api/vault/status",
            &[("Host", host), ("Authorization", &auth)],
        )
        .await;
        assert_eq!(s, 200, "Host {host} is this machine");
    }
    // DNS rebinding: the attacker's name resolves to 127.0.0.1.
    for path in ["/api/vault/status", "/healthz", "/sync", "/anything"] {
        let (s, _) = request(
            &server,
            "GET",
            path,
            &[("Host", &rebound), ("Authorization", &auth)],
        )
        .await;
        assert_eq!(s, 403, "{path} with a foreign Host");
    }
    let (s, _) = request(
        &server,
        "GET",
        "/api/vault/status",
        &[("Authorization", &auth)],
    )
    .await;
    assert_eq!(s, 403, "no Host at all");
    let (s, _) = request(&server, "GET", "/healthz", &[("Host", &local)]).await;
    assert_eq!(s, 401, "/healthz needs the token too");
    let (s, _) = request(
        &server,
        "GET",
        "/healthz",
        &[("Host", &local), ("Authorization", &auth)],
    )
    .await;
    assert_eq!(s, 200);
    let (s, _) = request(&server, "GET", "/sync", &[("Host", &local)]).await;
    assert_eq!(s, 401, "the WebSocket needs the token");
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_app_origin_may_use_sync_and_the_api() {
    let data = tmp();
    let server = start(local_config(data.path())).await;
    let host = format!("127.0.0.1:{}", server.addr.port());
    let auth = bearer();
    let sync = format!("/sync?token={TOKEN}");

    for (origin, want) in [
        (Some("tauri://localhost"), 101),
        (Some("http://tauri.localhost"), 101),
        (None, 101), // not a browser: the token is enough
        (Some("https://evil.example"), 403),
        (Some("http://localhost:1420"), 403), // another local page
        (Some("null"), 403),                  // a sandboxed frame or a file:// page
    ] {
        let mut h = UPGRADE.to_vec();
        h.push(("Host", &host));
        if let Some(o) = origin {
            h.push(("Origin", o));
        }
        let (s, _) = request(&server, "GET", &sync, &h).await;
        assert_eq!(s, want, "WebSocket upgrade from {origin:?}");
    }
    // A foreign page with the right token is still refused.
    let (s, _) = request(
        &server,
        "GET",
        "/api/vault/status",
        &[
            ("Host", &host),
            ("Authorization", &auth),
            ("Origin", "https://evil.example"),
        ],
    )
    .await;
    assert_eq!(s, 403);
    let (s, head) = request(
        &server,
        "GET",
        "/api/vault/status",
        &[
            ("Host", &host),
            ("Authorization", &auth),
            ("Origin", "tauri://localhost"),
        ],
    )
    .await;
    assert_eq!(s, 200);
    assert!(
        head.contains("access-control-allow-origin: tauri://localhost"),
        "{head}"
    );
    let (s, _) = request(
        &server,
        "POST",
        "/api/vault/deletes",
        &[
            ("Host", &host),
            ("Authorization", &auth),
            ("Origin", "https://evil.example"),
            ("Content-Type", "application/json"),
            ("Content-Length", "0"),
        ],
    )
    .await;
    assert_eq!(s, 403, "a foreign page cannot confirm deletes");

    // Preflight for the app's origin: answered without the token.
    let preflight = |origin| {
        [
            ("Host", host.as_str()),
            ("Origin", origin),
            ("Access-Control-Request-Method", "POST"),
            (
                "Access-Control-Request-Headers",
                "authorization, content-type",
            ),
        ]
    };
    let (s, head) = request(
        &server,
        "OPTIONS",
        "/api/vault/deletes",
        &preflight("http://tauri.localhost"),
    )
    .await;
    assert_eq!(s, 200, "{head}");
    assert!(
        head.contains("access-control-allow-origin: http://tauri.localhost"),
        "{head}"
    );
    assert!(head.contains("authorization"), "{head}");
    let (_, head) = request(
        &server,
        "OPTIONS",
        "/api/vault/deletes",
        &preflight("https://evil.example"),
    )
    .await;
    assert!(
        !head.contains("access-control-allow-origin"),
        "no CORS for a foreign page: {head}"
    );
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn loopback_only_without_a_token_does_not_start() {
    let data = tmp();
    let cfg = Config {
        token: None,
        ..local_config(data.path())
    };
    let err = RunningServer::start(cfg).await.err().expect("refused");
    assert!(err.contains("token"), "{err}");
}
