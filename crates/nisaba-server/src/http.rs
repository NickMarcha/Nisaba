//! HTTP: `/healthz`, and behind the token the `/sync` WebSocket,
//! `/api/vault/status`, `/api/vault/deletes`, `/api/upstream/status` and
//! `/api/agent-tokens`; `/mcp` for agents, which checks tokens itself
//! (see [`crate::mcp`]); the web client's static files.
//!
//! [`Access`] adds the checks for a server that only programs on this
//! machine should reach: the `Host` header (DNS rebinding) and the `Origin`
//! of browser requests (other web pages).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::Router;
use futures_util::{SinkExt, StreamExt};
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;

use crate::protocol::{self, close, code, ClientMsg, DecodeError, ServerMsg};
use crate::workspace::{self, Cmd, Out};

/// The prototype server's policy, plus `'wasm-unsafe-eval'`: the web client
/// runs Loro as WebAssembly, which browsers only compile when the policy
/// allows it. It allows WebAssembly, not `eval`.
pub const CSP: &str =
    "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; \
     img-src 'self' data: blob: https: http:; font-src 'self' data:; \
     connect-src 'self' ws: wss: http: https:; frame-src 'none'; object-src 'none'; \
     base-uri 'self'; form-action 'none'; frame-ancestors 'none'";

const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// Open workspaces by name. Single mode has one entry; multi mode would open
/// them on demand here.
pub struct Registry {
    pub workspaces: HashMap<String, Arc<workspace::Handle>>,
}

/// Who may use the server. See [`crate::Config`] for each field.
#[derive(Clone, Debug, Default)]
pub struct Access {
    pub token: Option<String>,
    pub loopback_only: bool,
    pub allowed_origins: Option<Vec<String>>,
}

pub struct AppState {
    pub registry: Registry,
    pub vault: Option<Arc<crate::vault::Handle>>,
    pub upstream: Option<Arc<crate::upstream::Handle>>,
    pub agents: Arc<crate::mcp::Service>,
    pub access: Access,
    pub max_message_bytes: usize,
    next_conn: AtomicU64,
}

pub fn router(
    registry: Registry,
    access: Access,
    max_message_bytes: usize,
    web_dir: Option<&std::path::Path>,
    vault: Option<Arc<crate::vault::Handle>>,
    upstream: Option<Arc<crate::upstream::Handle>>,
    agents: Arc<crate::mcp::Service>,
) -> Router {
    let loopback_only = access.loopback_only;
    let cors = access.allowed_origins.as_ref().map(|origins| {
        let list: Vec<HeaderValue> = origins
            .iter()
            .filter_map(|o| HeaderValue::from_str(o).ok())
            .collect();
        CorsLayer::new()
            .allow_origin(AllowOrigin::list(list))
            .allow_methods([Method::GET, Method::POST, Method::DELETE])
            .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE])
            .max_age(Duration::from_secs(600))
    });
    let state = Arc::new(AppState {
        registry,
        vault,
        upstream,
        agents,
        access,
        max_message_bytes,
        next_conn: AtomicU64::new(1),
    });
    let mut sync = Router::new()
        .route("/sync", get(sync_ws))
        .route("/api/vault/status", get(vault_status))
        .route("/api/vault/deletes", post(vault_deletes))
        .route("/api/upstream/status", get(upstream_status))
        .route(
            "/api/agent-tokens",
            get(crate::mcp::list_tokens).post(crate::mcp::create_token),
        )
        .route("/api/agent-tokens/{id}", delete(crate::mcp::revoke_token));
    // A local server wants the token everywhere; elsewhere /healthz stays
    // open for Docker's health check.
    let health = Router::new().route("/healthz", get(|| async { "ok" }));
    if loopback_only {
        sync = sync.merge(health.clone());
    }
    let sync = sync
        .route_layer(middleware::from_fn_with_state(state.clone(), require_token))
        .route_layer(middleware::from_fn_with_state(state.clone(), check_origin));
    // Agent tokens work here and nowhere else, so /mcp checks tokens itself.
    // It keeps the Origin check (MCP clients send none) and, under
    // loopback_only, the Host check below.
    let mcp = Router::new()
        .route("/mcp", post(crate::mcp::mcp_post).get(crate::mcp::mcp_get))
        .route_layer(middleware::from_fn_with_state(state.clone(), check_origin));
    let mut sync = sync.merge(mcp);
    // Outside the token check, so a preflight (which carries no token) is answered.
    if let Some(cors) = cors {
        sync = sync.layer(cors);
    }
    let mut app = if loopback_only {
        sync
    } else {
        health.merge(sync)
    };
    if let Some(dir) = web_dir {
        // The page holds no notes, so it is not behind the token.
        let csp = SetResponseHeaderLayer::overriding(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(CSP),
        );
        let files = tower::ServiceBuilder::new()
            .layer(csp)
            .service(ServeDir::new(dir).fallback(ServeFile::new(dir.join("index.html"))));
        app = app.fallback_service(files);
    }
    if loopback_only {
        app = app.layer(middleware::from_fn(check_host));
    }
    app.with_state(state)
}

/// The host name in a `Host` header, without the port.
fn host_name(host: &str) -> &str {
    if let Some(rest) = host.strip_prefix('[') {
        // [::1]:8765
        return rest.split(']').next().unwrap_or("");
    }
    host.rsplit_once(':').map_or(host, |(name, _)| name)
}

/// True for `127.0.0.1`, `localhost` and `::1`, with or without a port.
pub fn is_loopback_host(headers: &HeaderMap) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|h| h.to_str().ok()) else {
        return false;
    };
    let name = host_name(host.trim());
    name == "127.0.0.1" || name.eq_ignore_ascii_case("localhost") || name == "::1"
}

/// With `loopback_only`: a page on another site can point a name it controls
/// at 127.0.0.1 (DNS rebinding) and so reach this server as its own origin.
/// Its requests then carry that name in `Host`.
async fn check_host(req: Request, next: Next) -> Response {
    if is_loopback_host(req.headers()) {
        next.run(req).await
    } else {
        (
            StatusCode::FORBIDDEN,
            "this server only answers to 127.0.0.1 and localhost",
        )
            .into_response()
    }
}

/// With `allowed_origins`: browsers send `Origin` on WebSocket upgrades and
/// cross-origin requests, so a page from another site is refused here even
/// before the token is checked. Requests without `Origin` are not from a
/// web page and only need the token.
async fn check_origin(State(state): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let Some(allowed) = &state.access.allowed_origins else {
        return next.run(req).await;
    };
    match req.headers().get(header::ORIGIN).map(|o| o.to_str()) {
        None => next.run(req).await,
        Some(Ok(origin))
            if allowed
                .iter()
                .any(|a| a.eq_ignore_ascii_case(origin.trim_end_matches('/'))) =>
        {
            next.run(req).await
        }
        Some(_) => (StatusCode::FORBIDDEN, "this origin may not use the server").into_response(),
    }
}

/// Files the vault bridge could not import, and why. 404 outside vault mode.
async fn vault_status(State(state): State<Arc<AppState>>) -> Response {
    match &state.vault {
        Some(v) => axum::Json(v.status_json()).into_response(),
        None => (StatusCode::NOT_FOUND, "vault mode is off").into_response(),
    }
}

/// The upstream link: connected or not, the remote seq, docs waiting to be
/// sent, the last error. 404 without upstream sync.
async fn upstream_status(State(state): State<Arc<AppState>>) -> Response {
    match &state.upstream {
        Some(u) => axum::Json(u.status_json().await).into_response(),
        None => (StatusCode::NOT_FOUND, "upstream sync is off").into_response(),
    }
}

#[derive(serde::Deserialize)]
struct DeletesBody {
    action: String,
}

/// `{"action": "confirm" | "restore"}`: apply the deletes the guard held
/// back, or write those files back from their docs.
async fn vault_deletes(
    State(state): State<Arc<AppState>>,
    body: Result<axum::Json<DeletesBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    use crate::vault::DeleteAction;
    let Some(vault) = state.vault.clone() else {
        return (StatusCode::NOT_FOUND, "vault mode is off").into_response();
    };
    let action = match body.as_ref().map(|b| b.action.as_str()) {
        Ok("confirm") => DeleteAction::Confirm,
        Ok("restore") => DeleteAction::Restore,
        _ => {
            return (
                StatusCode::BAD_REQUEST,
                "send {\"action\": \"confirm\"} or {\"action\": \"restore\"}",
            )
                .into_response()
        }
    };
    let done = tokio::task::spawn_blocking(move || vault.resolve_deletes(action))
        .await
        .ok()
        .flatten();
    match done {
        Some(n) => axum::Json(serde_json::json!({
            "action": if action == DeleteAction::Confirm { "confirm" } else { "restore" },
            "files": n,
        }))
        .into_response(),
        None => (StatusCode::SERVICE_UNAVAILABLE, "the vault bridge stopped").into_response(),
    }
}

/// Constant-time comparison, so response timing does not leak the token.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// `Authorization: Bearer <token>`, or `?token=` since browsers cannot set
/// headers on a WebSocket. Checked before the upgrade.
async fn require_token(State(state): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let Some(expected) = state.access.token.as_deref() else {
        return next.run(req).await;
    };
    let from_header = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::to_string);
    let from_query = || {
        req.uri().query().and_then(|q| {
            q.split('&')
                .find_map(|kv| kv.strip_prefix("token="))
                .map(|t| {
                    urlencoding::decode(t)
                        .map(|c| c.into_owned())
                        .unwrap_or_default()
                })
        })
    };
    match from_header.or_else(from_query) {
        Some(given) if constant_time_eq(given.as_bytes(), expected.as_bytes()) => {
            next.run(req).await
        }
        _ => (StatusCode::UNAUTHORIZED, "missing or wrong token").into_response(),
    }
}

async fn sync_ws(State(state): State<Arc<AppState>>, ws: WebSocketUpgrade) -> Response {
    let max = state.max_message_bytes;
    ws.max_message_size(max)
        .max_frame_size(max)
        .on_upgrade(move |socket| connection(socket, state))
}

/// Why a connection is being closed: an error message, then a close frame.
struct Refusal {
    close: u16,
    code: &'static str,
    msg: String,
}

fn refuse(close: u16, code: &'static str, msg: impl Into<String>) -> Refusal {
    Refusal {
        close,
        code,
        msg: msg.into(),
    }
}

type Incoming = (ClientMsg, Vec<Vec<u8>>);

/// Decode one WebSocket message. Ok(None) for control frames.
fn read(m: Message) -> Result<Option<Incoming>, Refusal> {
    match m {
        Message::Binary(b) => protocol::decode::<ClientMsg>(&b)
            .map(Some)
            .map_err(|e| match e {
                DecodeError::Version(_) => refuse(
                    close::VERSION_MISMATCH,
                    code::VERSION_MISMATCH,
                    e.to_string(),
                ),
                _ => refuse(close::BAD_MESSAGE, code::BAD_MESSAGE, e.to_string()),
            }),
        Message::Text(_) => Err(refuse(
            close::BAD_MESSAGE,
            code::BAD_MESSAGE,
            "text frames are not part of the protocol",
        )),
        _ => Ok(None),
    }
}

/// Turn a message after hello into a command for the workspace.
fn command(conn: u64, (msg, mut blobs): Incoming) -> Result<Cmd, Refusal> {
    let wrong_blobs = || {
        refuse(
            close::BAD_MESSAGE,
            code::BAD_MESSAGE,
            "wrong number of blobs for this message",
        )
    };
    match msg {
        ClientMsg::Update { id, reference } if blobs.len() == 1 => Ok(Cmd::Update {
            conn,
            id,
            reference,
            bytes: blobs.remove(0),
        }),
        ClientMsg::Push { ids } if blobs.len() == ids.len() => Ok(Cmd::Push {
            conn,
            items: ids.into_iter().zip(blobs).collect(),
        }),
        ClientMsg::Eph { id } if blobs.len() == 1 => Ok(Cmd::Eph {
            conn,
            id,
            bytes: blobs.remove(0),
        }),
        ClientMsg::Hello { .. } => Err(refuse(
            close::BAD_MESSAGE,
            code::BAD_MESSAGE,
            "hello was already sent",
        )),
        _ => Err(wrong_blobs()),
    }
}

async fn connection(socket: WebSocket, state: Arc<AppState>) {
    let conn = state.next_conn.fetch_add(1, Ordering::Relaxed);
    let (mut sink, mut stream) = socket.split();
    let (out, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<Out>();

    // Everything the server sends goes through this queue, in order.
    let writer = tokio::spawn(async move {
        while let Some(o) = out_rx.recv().await {
            let msg = match o {
                Out::Frame(bytes) => Message::Binary(bytes),
                Out::Close(code, reason) => {
                    let _ = sink
                        .send(Message::Close(Some(CloseFrame {
                            code,
                            reason: reason.into(),
                        })))
                        .await;
                    break;
                }
            };
            if sink.send(msg).await.is_err() {
                break;
            }
        }
    });

    if let Err(Some(r)) = serve(conn, &state, &mut stream, &out).await {
        let err = ServerMsg::Error {
            code: r.code.into(),
            msg: r.msg.clone(),
            id: None,
            reference: None,
        };
        let _ = out.send(Out::Frame(protocol::encode(&err, &[]).into()));
        let _ = out.send(Out::Close(r.close, r.msg));
    }
    drop(out);
    let _ = writer.await;
}

/// Run one connection: hello, then commands until the socket closes.
/// Err(None) means the client went away without saying anything wrong.
async fn serve(
    conn: u64,
    state: &AppState,
    stream: &mut futures_util::stream::SplitStream<WebSocket>,
    out: &workspace::Outbox,
) -> Result<(), Option<Refusal>> {
    let first = tokio::time::timeout(HELLO_TIMEOUT, async {
        while let Some(Ok(m)) = stream.next().await {
            if let Some(msg) = read(m)? {
                return Ok(Some(msg));
            }
        }
        Ok(None)
    })
    .await;
    let (msg, blobs) = match first {
        Ok(Ok(Some(m))) => m,
        Ok(Err(r)) => return Err(Some(r)),
        Ok(Ok(None)) | Err(_) => return Err(None),
    };
    let ClientMsg::Hello {
        workspace,
        last_seq,
        dirty,
    } = msg
    else {
        return Err(Some(refuse(
            close::BAD_MESSAGE,
            code::BAD_MESSAGE,
            "the first message must be hello",
        )));
    };
    let Some(ws) = state.registry.workspaces.get(&workspace).cloned() else {
        let msg = format!("no workspace named {workspace:?}");
        return Err(Some(refuse(
            close::UNKNOWN_WORKSPACE,
            code::UNKNOWN_WORKSPACE,
            msg,
        )));
    };
    if blobs.len() != dirty.len() {
        return Err(Some(refuse(
            close::BAD_MESSAGE,
            code::BAD_MESSAGE,
            "hello needs one version vector per dirty doc",
        )));
    }
    let not_running = || {
        refuse(
            close::INTERNAL,
            code::BAD_MESSAGE,
            "workspace is not running",
        )
    };
    let dirty = dirty.into_iter().zip(blobs).collect();
    // Per-user identity comes with per-user tokens; for now every client is "token".
    let author = "token".to_string();
    if !ws.send(Cmd::Hello {
        conn,
        out: out.clone(),
        author,
        last_seq,
        dirty,
    }) {
        return Err(Some(not_running()));
    }
    let result = async {
        while let Some(Ok(m)) = stream.next().await {
            let Some(incoming) = read(m)? else { continue };
            if !ws.send(command(conn, incoming)?) {
                return Err(not_running());
            }
        }
        Ok(())
    }
    .await;
    ws.send(Cmd::Leave { conn });
    result.map_err(Some)
}
