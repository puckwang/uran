//! HTTP：`POST /mcp` (agent) 與 `GET /healthz` (compose healthcheck)。

use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};

use crate::relay::Relay;
use crate::{MAX_BODY, mcp, valid_agent};

/// 每個 session 的 agent 名稱 (由 `uran agent` 設定)。v0 沒有 ACL：agent 可以偽造，只用來分辨與稽核
pub const AGENT_HEADER: &str = "x-uran-agent";

pub fn router(relay: Arc<Relay>) -> Router {
    Router::new()
        .route("/mcp", post(mcp_post).get(not_allowed).delete(not_allowed))
        .route("/healthz", get(|| async { "ok" }))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(relay)
}

async fn not_allowed() -> StatusCode {
    // 不提供 SSE stream，也沒有 session 可刪
    StatusCode::METHOD_NOT_ALLOWED
}

fn plain(status: StatusCode, msg: &'static str) -> Response {
    (status, msg).into_response()
}

async fn mcp_post(State(relay): State<Arc<Relay>>, headers: HeaderMap, body: Bytes) -> Response {
    // 瀏覽器送來的請求 (DNS rebinding 等) 一律拒絕；Claude Code 不送 Origin
    if headers.contains_key(header::ORIGIN) {
        return plain(StatusCode::FORBIDDEN, "origin not allowed");
    }
    let json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(';')
                .next()
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json"))
        });
    if !json {
        return plain(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "content-type must be application/json",
        );
    }
    let mut agents = headers.get_all(AGENT_HEADER).iter();
    let agent = match (agents.next(), agents.next()) {
        (Some(v), None) => v.to_str().ok().filter(|a| valid_agent(a)),
        _ => None,
    };
    let Some(agent) = agent else {
        return plain(StatusCode::BAD_REQUEST, "missing or invalid X-Uran-Agent");
    };
    match mcp::handle(&body, agent, &relay).await {
        None => StatusCode::ACCEPTED.into_response(),
        Some(v) => ([(header::CONTENT_TYPE, "application/json")], v.to_string()).into_response(),
    }
}
