//! HTTP：`POST /mcp` (agent)、`POST /hook`、`POST /hook/guidance` (Claude Code 的 hook)、`POST /hook/quota` (statusLine) 與 `GET /healthz` (compose healthcheck)。

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{ConnectInfo, DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Router};

use crate::relay::Relay;
use crate::{MAX_BODY, mcp, valid_agent};

/// 每個 session 的 agent 名稱 (由 `uran agent` 設定)。v0 沒有 ACL：agent 可以偽造，只用來分辨與稽核
pub const AGENT_HEADER: &str = "x-uran-agent";
/// Session id (`uran agent` 與 Auto 各自產生)：沒有時為空字串 (用於列出 session 與用量統計)
pub const SESSION_HEADER: &str = "x-uran-session";
/// `json` 時 tool 結果維持 JSON (remote helper、測試)；其他 (Claude Code) 改成精簡文字 ([`crate::compact`])
pub const FORMAT_HEADER: &str = "x-uran-format";

pub fn router(relay: Arc<Relay>) -> Router {
    Router::new()
        .route("/mcp", post(mcp_post).get(not_allowed).delete(not_allowed))
        .route("/hook", post(hook_post))
        .route("/hook/guidance", post(guidance_post))
        .route("/hook/quota", post(quota_post))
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

/// 確認送達的建議 id：1 到 5 個正整數 (與 core 一次給的上限相同)
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct GuidanceAck {
    ack: Vec<u64>,
}

/// hook (`/opt/uran/hooks/guidance`)：body `{}` 取得 supervisor 給這個 agent 的建議；交給 claude 後以
/// `{"ack": [id, …]}` 確認送達 (沒確認的下次再給)。其他 body 回 400；core 斷線時回 503，hook 不輸出任何東西
async fn guidance_post(State(relay): State<Arc<Relay>>, headers: HeaderMap, body: Bytes) -> Response {
    let (agent, session) = match identity(&headers) {
        Ok(id) => id,
        Err((status, msg)) => return plain(status, msg),
    };
    // 直接以 struct 解析 (重複的 key、未知欄位都拒絕)；不是 ack 時必須是空的物件
    let (op, args) = match serde_json::from_slice::<GuidanceAck>(&body) {
        Ok(a) if (1..=5).contains(&a.ack.len()) && a.ack.iter().all(|i| *i > 0 && *i <= i64::MAX as u64) => {
            ("guidance_ack", serde_json::json!({"ids": a.ack}))
        }
        Ok(_) => return plain(StatusCode::BAD_REQUEST, "ack must be 1 to 5 positive ids"),
        Err(_) => {
            let empty = serde_json::from_slice::<serde_json::Value>(&body)
                .ok()
                .and_then(|v| v.as_object().map(|o| o.is_empty()))
                .unwrap_or(false);
            if !empty {
                return plain(StatusCode::BAD_REQUEST, "body must be {} or {\"ack\": [ids]}");
            }
            ("guidance_take", serde_json::json!({}))
        }
    };
    match relay.call(op, agent, session, args).await {
        Ok(v) => ([(header::CONTENT_TYPE, "application/json")], v.to_string()).into_response(),
        Err(_) => plain(StatusCode::SERVICE_UNAVAILABLE, "uran core is not reachable"),
    }
}

/// statusLine (`/opt/uran/hooks/statusline`) 回報的訂閱配額。格式不對回 400；core 斷線時 503
async fn quota_post(State(relay): State<Arc<Relay>>, headers: HeaderMap, body: Bytes) -> Response {
    let (agent, session) = match identity(&headers) {
        Ok(id) => id,
        Err((status, msg)) => return plain(status, msg),
    };
    let Some(q) = serde_json::from_slice::<crate::hook::QuotaReport>(&body)
        .ok()
        .filter(crate::hook::QuotaReport::valid)
    else {
        return plain(StatusCode::BAD_REQUEST, "invalid quota report");
    };
    let args = serde_json::to_value(&q).unwrap_or_default();
    match relay.call("quota_report", agent, session, args).await {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(_) => plain(StatusCode::SERVICE_UNAVAILABLE, "uran core is not reachable"),
    }
}

async fn mcp_post(
    State(relay): State<Arc<Relay>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (agent, session) = match identity(&headers) {
        Ok(id) => id,
        Err((status, msg)) => return plain(status, msg),
    };
    let source = peer.map(|Extension(ConnectInfo(a))| a.ip());
    let json = headers
        .get(FORMAT_HEADER)
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"json"));
    match mcp::handle(&body, agent, session, &relay, source).await {
        None => StatusCode::ACCEPTED.into_response(),
        Some(mut v) => {
            if !json && !mcp::is_permission_body(&body) {
                compact_result(&mut v);
            }
            ([(header::CONTENT_TYPE, "application/json")], v.to_string()).into_response()
        }
    }
}

/// tool 結果 (`result.content[].text`) 是 JSON 物件或陣列時改成精簡文字
fn compact_result(v: &mut serde_json::Value) {
    if let Some(items) = v
        .pointer_mut("/result/content")
        .and_then(serde_json::Value::as_array_mut)
    {
        for item in items {
            if let Some(t) = item.get("text").and_then(serde_json::Value::as_str)
                && let Some(c) = crate::compact::render_text(t)
            {
                item["text"] = serde_json::Value::String(c);
            }
        }
    }
}
