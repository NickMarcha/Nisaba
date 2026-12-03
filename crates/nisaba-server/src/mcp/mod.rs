//! Agents: an MCP server at `/mcp`, and the scoped tokens that open it.
//!
//! - [`access`]: tokens, hashes, and what a token may see and change
//! - [`replica`]: the workspace client that holds every doc and the index
//! - [`index`]: the in-memory SQLite index over the replica
//! - [`tools`]: the tools and what they do
//!
//! The transport is MCP's Streamable HTTP with JSON answers only: each POST
//! carries one JSON-RPC message and gets one JSON reply (202 with no body
//! for notifications). There is no SSE stream, no session id and no
//! server-to-client notifications; the tools are all an agent needs.

pub mod access;
mod index;
pub mod replica;
mod tools;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use crate::http::{constant_time_eq, AppState};
use crate::storage::{now_ms, AgentToken, Storage};
use crate::workspace;
use access::Access;

/// Protocol versions this server speaks. `initialize` echoes the client's
/// when it is one of these, else offers the first.
pub const PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

/// `last_used_at` is written at most this often per token, so a busy agent
/// does not turn every call into a database write.
const TOUCH_EVERY_MS: i64 = 60_000;

/// Agent tokens and the MCP replica for one workspace.
pub struct Service {
    ws: Arc<workspace::Handle>,
    /// A connection of its own to the workspace database, as the vault
    /// bridge has. Token checks never wait on the actor.
    tokens: Mutex<Storage>,
    replica: tokio::sync::Mutex<Option<Arc<replica::Handle>>>,
}

impl Service {
    pub fn open(
        ws: Arc<workspace::Handle>,
        db: &std::path::Path,
        busy_timeout: Duration,
    ) -> Result<Service, String> {
        let storage = Storage::open(db, busy_timeout).map_err(|e| e.to_string())?;
        Ok(Service {
            ws,
            tokens: Mutex::new(storage),
            replica: tokio::sync::Mutex::new(None),
        })
    }

    /// The running replica, started on first use or again if it stopped.
    async fn replica(&self) -> Result<Arc<replica::Handle>, String> {
        let mut slot = self.replica.lock().await;
        if let Some(r) = slot.as_ref().filter(|r| r.alive()) {
            return Ok(r.clone());
        }
        let ws = self.ws.clone();
        let r = Arc::new(
            tokio::task::spawn_blocking(move || replica::start(ws))
                .await
                .map_err(|e| e.to_string())??,
        );
        *slot = Some(r.clone());
        Ok(r)
    }

    /// Leave the workspace. Blocks; call before the workspace stops.
    pub async fn stop(&self) {
        if let Some(r) = self.replica.lock().await.take() {
            let _ = tokio::task::spawn_blocking(move || r.stop()).await;
        }
    }

    async fn with_tokens<T: Send + 'static>(
        self: &Arc<Self>,
        f: impl FnOnce(&Storage) -> rusqlite::Result<T> + Send + 'static,
    ) -> Result<T, String> {
        let me = self.clone();
        tokio::task::spawn_blocking(move || {
            f(&me.tokens.lock().unwrap()).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// The agent token `given` is, if any. Every stored hash is compared in
    /// constant time, so timing says nothing about which one is close.
    async fn find(self: &Arc<Self>, given: &str) -> Result<Option<Access>, String> {
        let hash = access::hash_token(given);
        let rows = self.with_tokens(|s| s.agent_tokens()).await?;
        let mut found = None;
        for t in rows {
            if constant_time_eq(t.hash.as_bytes(), hash.as_bytes()) {
                found = Some(t);
            }
        }
        let Some(t) = found else { return Ok(None) };
        let now = now_ms();
        if t.last_used_at.is_none_or(|at| now - at >= TOUCH_EVERY_MS) {
            let id = t.id.clone();
            if let Err(e) = self
                .with_tokens(move |s| s.touch_agent_token(&id, now))
                .await
            {
                tracing::warn!(error = e, "mcp: could not record token use");
            }
        }
        Ok(Some(Access::from_row(&t)))
    }
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
}

fn unauthorized(msg: &str) -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Bearer")],
        axum::Json(json!({"error": msg})),
    )
        .into_response()
}

/// Who is calling, from `Authorization: Bearer`. The main token is the
/// owner; anything else must be an agent token. Without a main token the
/// server is open, as `/sync` is, and a call without a token is the owner.
async fn caller(state: &AppState, headers: &HeaderMap) -> Result<Access, Response> {
    let given = bearer(headers);
    match (state.access.token.as_deref(), given) {
        (Some(main), Some(g)) if constant_time_eq(g.as_bytes(), main.as_bytes()) => {
            return Ok(Access::owner())
        }
        (None, None) => return Ok(Access::owner()),
        (Some(_), None) => return Err(unauthorized("missing token")),
        _ => {}
    }
    match state.agents.find(given.unwrap_or("")).await {
        Ok(Some(a)) => Ok(a),
        Ok(None) => Err(unauthorized("wrong or revoked token")),
        Err(e) => {
            tracing::error!(error = e, "mcp: could not read tokens");
            Err((StatusCode::SERVICE_UNAVAILABLE, "could not read tokens").into_response())
        }
    }
}

// ---- /mcp ----------------------------------------------------------------------

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn rpc_result(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

/// GET would open an SSE stream, which this server does not offer.
pub async fn mcp_get() -> Response {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        [(header::ALLOW, "POST")],
        "this MCP server answers POST with JSON and has no event stream",
    )
        .into_response()
}

pub async fn mcp_post(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let who = match caller(&state, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    let msg: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            let err = rpc_error(Value::Null, -32700, &format!("parse error: {e}"));
            return (StatusCode::BAD_REQUEST, axum::Json(err)).into_response();
        }
    };
    if msg.is_array() {
        let err = rpc_error(
            Value::Null,
            -32600,
            "batches are not supported; send one message per request",
        );
        return (StatusCode::BAD_REQUEST, axum::Json(err)).into_response();
    }
    let method = msg.get("method").and_then(Value::as_str);
    let Some(id) = msg.get("id").cloned().filter(|i| !i.is_null()) else {
        // A notification (such as notifications/initialized) or a response
        // to a request this server never sends: accepted, no answer.
        if method.is_some() || msg.get("result").is_some() || msg.get("error").is_some() {
            return StatusCode::ACCEPTED.into_response();
        }
        let err = rpc_error(Value::Null, -32600, "not a JSON-RPC message");
        return (StatusCode::BAD_REQUEST, axum::Json(err)).into_response();
    };
    let Some(method) = method else {
        return axum::Json(rpc_error(id, -32600, "method is missing")).into_response();
    };
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let reply = match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str);
            let version = asked
                .filter(|v| PROTOCOL_VERSIONS.contains(v))
                .unwrap_or(PROTOCOL_VERSIONS[0]);
            rpc_result(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": {"name": "nisaba", "title": "Nisaba", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": instructions(&who),
                }),
            )
        }
        "ping" => rpc_result(id, json!({})),
        "tools/list" => rpc_result(id, json!({"tools": tools::definitions(&who)})),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            if !tools::is_tool(name) {
                rpc_error(id, -32602, &format!("unknown tool {name:?}"))
            } else {
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let result = match state.agents.replica().await {
                    Ok(r) => r.call(who, name, args).await,
                    Err(e) => Err(format!("The note replica could not start: {e}")),
                };
                rpc_result(id, tool_result(name, result))
            }
        }
        other => rpc_error(id, -32601, &format!("method {other:?} is not supported")),
    };
    axum::Json(reply).into_response()
}

fn instructions(who: &Access) -> String {
    format!(
        "Nisaba is a knowledge base of Markdown notes with YAML frontmatter. Each note has a stable id in its frontmatter and a path in the vault. Notes link to each other with [[wikilinks]] by file name. Schemas and saved views live in .nisaba/. Changes you make sync to everyone at once and show in each note's history under the name {:?}. {}",
        who.name,
        who.describe()
    )
}

/// A tool's answer as MCP content. A failed tool is a result with
/// `isError`, so the agent reads the message and can try again.
fn tool_result(tool: &str, r: replica::ToolResult) -> Value {
    match r {
        Ok(v) => {
            // A note reads better as the file than as an escaped JSON string.
            let text = match (tool, v.get("content").and_then(Value::as_str)) {
                ("read_note", Some(md)) => format!(
                    "path: {}\nid: {}\n\n{md}",
                    v["path"].as_str().unwrap_or(""),
                    v["id"].as_str().unwrap_or("")
                ),
                _ => serde_json::to_string_pretty(&v).unwrap_or_default(),
            };
            json!({"content": [{"type": "text", "text": text}], "structuredContent": v, "isError": false})
        }
        Err(msg) => json!({"content": [{"type": "text", "text": msg}], "isError": true}),
    }
}

// ---- /api/agent-tokens -----------------------------------------------------------

fn token_json(t: &AgentToken) -> Value {
    json!({
        "id": t.id,
        "name": t.name,
        "access": t.access,
        "folder": t.folder,
        "created_at": t.created_at,
        "last_used_at": t.last_used_at,
    })
}

fn bad_request(msg: &str) -> Response {
    (StatusCode::BAD_REQUEST, axum::Json(json!({"error": msg}))).into_response()
}

fn server_error(e: String) -> Response {
    tracing::error!(error = e, "agent tokens");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        axum::Json(json!({"error": e})),
    )
        .into_response()
}

pub async fn list_tokens(State(state): State<Arc<AppState>>) -> Response {
    match state.agents.with_tokens(|s| s.agent_tokens()).await {
        Ok(rows) => axum::Json(json!({
            "tokens": rows.iter().map(token_json).collect::<Vec<_>>(),
        }))
        .into_response(),
        Err(e) => server_error(e),
    }
}

#[derive(serde::Deserialize)]
pub struct NewToken {
    name: String,
    access: String,
    #[serde(default)]
    folder: Option<String>,
}

/// Create a token. The answer is the only time the token itself is shown.
pub async fn create_token(
    State(state): State<Arc<AppState>>,
    body: Result<axum::Json<NewToken>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(axum::Json(req)) = body else {
        return bad_request(
            "send {\"name\": ..., \"access\": \"read\" or \"write\", \"folder\": optional}",
        );
    };
    let name = req.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
        return bad_request("the name must be 1 to 64 characters");
    }
    if req.access != "read" && req.access != "write" {
        return bad_request("access must be \"read\" or \"write\"");
    }
    let folder = match access::normalise_folder(req.folder.as_deref().unwrap_or("")) {
        Ok(f) => f,
        Err(e) => return bad_request(&e),
    };
    let token = match access::new_token() {
        Ok(t) => t,
        Err(e) => return server_error(e),
    };
    let row = AgentToken {
        id: nisaba_core::new_id(),
        name,
        hash: access::hash_token(&token),
        access: req.access,
        folder,
        created_at: now_ms(),
        last_used_at: None,
    };
    let stored = row.clone();
    match state
        .agents
        .with_tokens(move |s| s.add_agent_token(&stored))
        .await
    {
        Ok(()) => {
            let mut v = token_json(&row);
            v["token"] = Value::String(token);
            (StatusCode::CREATED, axum::Json(v)).into_response()
        }
        Err(e) => server_error(e),
    }
}

pub async fn revoke_token(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    match state
        .agents
        .with_tokens(move |s| s.remove_agent_token(&id))
        .await
    {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => (StatusCode::NOT_FOUND, "no such token").into_response(),
        Err(e) => server_error(e),
    }
}
