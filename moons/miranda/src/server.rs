//! HTTP：`POST /mcp` (agent)、`POST /hook` (Claude Code 的 hook)、`POST /hook/quota` (statusLine)、`POST /hook/inbox` (等著的訊息)、`POST /hook/mask` (比對暫停中的 secret)、`POST /hook/scan` (呼叫工具前的掃描)、`POST /hook/results` (工具結果的掃描) 與 `GET /healthz` (compose healthcheck)。

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{ConnectInfo, DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Router};

use crate::conn::{Busy, Peer};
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
        .route("/hook/quota", post(quota_post))
        .route("/hook/inbox", post(inbox_post))
        .route("/hook/mask", post(mask_post))
        .route("/hook/scan", post(scan_post))
        .route("/hook/results", post(results_post))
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

/// 請求 (含 body) 已收完：處理期間 (等核准最長 10 分鐘) 連線不算閒置
fn begin(peer: Option<&Extension<ConnectInfo<Peer>>>) -> Option<Busy> {
    peer.map(|Extension(ConnectInfo(p))| p.begin())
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
async fn hook_post(
    State(relay): State<Arc<Relay>>,
    peer: Option<Extension<ConnectInfo<Peer>>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let _busy = begin(peer.as_ref());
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

/// statusLine (`/opt/uran/hooks/statusline`) 回報的訂閱配額。格式不對回 400；core 斷線時 503
async fn quota_post(
    State(relay): State<Arc<Relay>>,
    peer: Option<Extension<ConnectInfo<Peer>>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let _busy = begin(peer.as_ref());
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

/// tool 做完時的 hook (`/opt/uran/hooks/inbox`)：這段對話等著的訊息 `{"text": …}`，沒有時為 null。body 固定為 `{}`；
/// 帶上來源 IP，core 只回給那個回合所在的容器。core 斷線或拒絕時 503 (訊息留著)
async fn inbox_post(
    State(relay): State<Arc<Relay>>,
    peer: Option<Extension<ConnectInfo<Peer>>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let _busy = begin(peer.as_ref());
    let (agent, session) = match identity(&headers) {
        Ok(id) => id,
        Err((status, msg)) => return plain(status, msg),
    };
    if &body[..] != b"{}" || session.is_empty() {
        return plain(StatusCode::BAD_REQUEST, "invalid inbox request");
    }
    let source = peer.map(|Extension(ConnectInfo(p))| p.addr.ip());
    let wait = std::time::Duration::from_secs(2);
    let args = serde_json::json!({});
    match relay.call_from("chat_inbox", agent, session, args, wait, source).await {
        Ok(v) => {
            axum::Json(serde_json::json!({"text": v.get("text").and_then(serde_json::Value::as_str)})).into_response()
        }
        Err(_) => plain(StatusCode::SERVICE_UNAVAILABLE, "uran core is not reachable"),
    }
}

/// `/hook/mask` 一次最多幾段文字 (同 mask-secrets.py 的 `TEXTS`)
const MASK_TEXTS: usize = 1000;

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct MaskRequest {
    texts: Vec<String>,
}

/// tool 的結果中暫停的 secret (`/opt/uran/hooks/mask-secrets.py`)：回 `{"spans": [[[頭, 尾, 名稱], …], …]}`，與 `texts` 一一對應。
/// 帶上來源 IP：core 只比對那個容器所屬 Environment 的。core 斷線或拒絕時 503
async fn mask_post(
    State(relay): State<Arc<Relay>>,
    peer: Option<Extension<ConnectInfo<Peer>>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let _busy = begin(peer.as_ref());
    let (agent, session) = match identity(&headers) {
        Ok(id) => id,
        Err((status, msg)) => return plain(status, msg),
    };
    let args = serde_json::from_slice::<MaskRequest>(&body)
        .ok()
        .filter(|r| !r.texts.is_empty() && r.texts.len() <= MASK_TEXTS)
        .and_then(|r| serde_json::to_value(r).ok());
    let Some(args) = args else {
        return plain(StatusCode::BAD_REQUEST, "invalid mask request");
    };
    let source = peer.map(|Extension(ConnectInfo(p))| p.addr.ip());
    let wait = std::time::Duration::from_secs(2);
    match relay.call_from("mask_paused", agent, session, args, wait, source).await {
        Ok(v) => axum::Json(serde_json::json!({"spans": v.get("spans")})).into_response(),
        Err(_) => plain(StatusCode::SERVICE_UNAVAILABLE, "uran core is not reachable"),
    }
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct ScanPart {
    tool: String,
    name: String,
    text: String,
    line: u64,
    column: u64,
    derived: bool,
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct ScanRequest {
    tool: String,
    tool_use_id: String,
    parts: Vec<ScanPart>,
    /// hook 自己決定要詢問的原因 (沒有 `parts`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    why: Option<String>,
}

/// 工具要送出的內容 (`/opt/uran/hooks/scan-tools.py`)：回 `{"action": …, "message": …}`。core 斷線或拒絕時 503，由 hook 擋下
async fn scan_post(
    State(relay): State<Arc<Relay>>,
    peer: Option<Extension<ConnectInfo<Peer>>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let _busy = begin(peer.as_ref());
    let (agent, session) = match identity(&headers) {
        Ok(id) => id,
        Err((status, msg)) => return plain(status, msg),
    };
    let args = serde_json::from_slice::<ScanRequest>(&body)
        .ok()
        .filter(|r| r.parts.is_empty() == r.why.is_some())
        .and_then(|r| serde_json::to_value(r).ok());
    let Some(args) = args else {
        return plain(StatusCode::BAD_REQUEST, "invalid scan request");
    };
    let source = peer.map(|Extension(ConnectInfo(p))| p.addr.ip());
    let wait = std::time::Duration::from_secs(3);
    match relay.call_from("tool_scan", agent, session, args, wait, source).await {
        // 沒有 `action` 的不當成放行
        Ok(v) if v.get("action").is_some() => {
            axum::Json(serde_json::json!({"action": v["action"], "message": v.get("message")})).into_response()
        }
        _ => plain(StatusCode::SERVICE_UNAVAILABLE, "uran core is not reachable"),
    }
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct ResultPart {
    name: String,
    text: String,
    line: u64,
    column: u64,
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct ResultRequest {
    tool: String,
    at: String,
    call: String,
    replaceable: bool,
    parts: Vec<ResultPart>,
}

/// 工具的結果 (`/opt/uran/hooks/mask-secrets.py`)：回 `{"action": …, "message": …, "spans": …}`。core 斷線或拒絕時 503，由 hook 決定
async fn results_post(
    State(relay): State<Arc<Relay>>,
    peer: Option<Extension<ConnectInfo<Peer>>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let _busy = begin(peer.as_ref());
    let (agent, session) = match identity(&headers) {
        Ok(id) => id,
        Err((status, msg)) => return plain(status, msg),
    };
    let args = serde_json::from_slice::<ResultRequest>(&body)
        .ok()
        .and_then(|r| serde_json::to_value(r).ok());
    let Some(args) = args else {
        return plain(StatusCode::BAD_REQUEST, "invalid scan request");
    };
    let source = peer.map(|Extension(ConnectInfo(p))| p.addr.ip());
    let wait = std::time::Duration::from_secs(3);
    match relay
        .call_from("scan_results", agent, session, args, wait, source)
        .await
    {
        Ok(v) if v.get("action").is_some() && v.get("spans").is_some() => {
            axum::Json(serde_json::json!({"action": v["action"], "message": v.get("message"), "spans": v["spans"]}))
                .into_response()
        }
        _ => plain(StatusCode::SERVICE_UNAVAILABLE, "uran core is not reachable"),
    }
}

async fn mcp_post(
    State(relay): State<Arc<Relay>>,
    peer: Option<Extension<ConnectInfo<Peer>>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let _busy = begin(peer.as_ref());
    let (agent, session) = match identity(&headers) {
        Ok(id) => id,
        Err((status, msg)) => return plain(status, msg),
    };
    let source = peer.map(|Extension(ConnectInfo(p))| p.addr.ip());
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
