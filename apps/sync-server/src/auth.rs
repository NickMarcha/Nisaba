//! Shared-token auth for the prototype server.
//!
//! Set NISABA_TOKEN to require it on /api and /sync. Clients send it as
//! `Authorization: Bearer <token>`, or as `?token=<token>` for WebSockets,
//! since browsers can't set headers on those. Without NISABA_TOKEN the server
//! is open to anyone who can reach it.

use axum::{
    extract::{Request, State},
    http::{header::AUTHORIZATION, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use std::sync::Arc;

pub type Token = Option<Arc<String>>;

pub fn token_from_env() -> Token {
    std::env::var("NISABA_TOKEN")
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .map(Arc::new)
}

pub async fn require_token(State(token): State<Token>, req: Request, next: Next) -> Response {
    let Some(expected) = token else {
        return next.run(req).await;
    };
    let from_header = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::to_string);
    let from_query = || {
        req.uri().query().and_then(|q| {
            q.split('&')
                .find_map(|kv| kv.strip_prefix("token="))
                .map(|t| urlencoding::decode(t).map(|c| c.into_owned()).unwrap_or_default())
        })
    };
    match from_header.or_else(from_query) {
        Some(given) if constant_time_eq(given.as_bytes(), expected.as_bytes()) => next.run(req).await,
        _ => StatusCode::UNAUTHORIZED.into_response(),
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::constant_time_eq;

    #[test]
    fn compares_tokens() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
    }
}
