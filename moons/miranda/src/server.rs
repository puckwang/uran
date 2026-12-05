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
/// Session id (`uran agent` 與 Auto 各自產生)：沒有時為空字串 (用於列出 session 與用量統計)
pub const SESSION_HEADER: &str = "x-uran-session";

pub fn router(relay: Arc<Relay>) -> Router {
    Router::new()
        .route("/mcp", post(mcp_post).get(not_allowed).delete(not_allowed))
        .route("/hook", post(hook_post))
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

/// 共通檢查：不接受瀏覽器 (Origin)、Content-Type 為 JSON、X-Uran-Agent 恰好一個且合法、X-Uran-Session 最多一個
fn identity(headers: &HeaderMap) -> Result<(&str, &str), (StatusCode, &'static str)> {
    // 瀏覽器送來的請求 (DNS rebinding 等) 一律拒絕；Claude Code 不送 Origin
    if headers.contains_key(header::ORIGIN) {
        return Err((StatusCode::FORBIDDEN, "origin not allowed"));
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
        return Err((
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "content-type must be application/json",
        ));
    }
    let mut agents = headers.get_all(AGENT_HEADER).iter();
    let agent = match (agents.next(), agents.next()) {
        (Some(v), None) => v.to_str().ok().filter(|a| valid_agent(a)),
        _ => None,
    };
    let Some(agent) = agent else {
        return Err((StatusCode::BAD_REQUEST, "missing or invalid X-Uran-Agent"));
    };
    // 最多一個；有值時必須是 16 個小寫 hex (未展開的 `${URAN_SESSION}` 等一律拒絕)
    let mut sessions = headers.get_all(SESSION_HEADER).iter();
    let session = match (sessions.next(), sessions.next()) {
        (None, _) => Some(""),
        (Some(v), None) => v.to_str().ok().filter(|s| s.is_empty() || mcp::valid_session(s)),
        _ => None,
    };
    let Some(session) = session else {
        return Err((StatusCode::BAD_REQUEST, "invalid X-Uran-Session"));
    };
    Ok((agent, session))
}

/// Claude Code 的 hook (`/opt/uran/hooks/report`) 回報的用量：tool、skill、token。格式不對回 400；
/// core 斷線時丟棄 (不影響 agent)
async fn hook_post(State(relay): State<Arc<Relay>>, headers: HeaderMap, body: Bytes) -> Response {
    let (agent, session) = match identity(&headers) {
        Ok(id) => id,
        Err((status, msg)) => return plain(status, msg),
    };
    let Ok(ev) = serde_json::from_slice::<crate::hook::HookEvent>(&body) else {
        return plain(StatusCode::BAD_REQUEST, "invalid hook event");
    };
    if !ev.valid() {
        return plain(StatusCode::BAD_REQUEST, "invalid hook event");
    }
    let args = serde_json::to_value(&ev).unwrap_or_default();
    match relay.call("hook_event", agent, session, args).await {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(_) => plain(StatusCode::SERVICE_UNAVAILABLE, "uran core is not reachable"),
    }
}

async fn mcp_post(State(relay): State<Arc<Relay>>, headers: HeaderMap, body: Bytes) -> Response {
    let (agent, session) = match identity(&headers) {
        Ok(id) => id,
        Err((status, msg)) => return plain(status, msg),
    };
    match mcp::handle(&body, agent, session, &relay).await {
        None => StatusCode::ACCEPTED.into_response(),
        Some(v) => ([(header::CONTENT_TYPE, "application/json")], v.to_string()).into_response(),
    }
}
