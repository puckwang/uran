//! 請求的入口：依 docs/web/README.md 的順序檢查，再交給各 API。
//!
//! 檢查順序：request target (origin-form) → Host (421) → `Sec-Fetch-Site` (403) → 路徑 (404) 與 method (405)
//! → 寫入類的 Origin (403) → session (401) → CSRF (403；GET 也要) → Content-Type (415) → body 上限 (413)
//! → 查詢字串與 JSON 解析 (400)。所有回應都經 [`security::apply`] 加上安全 header。
//!
//! CSRF token 只出現在 `POST /api/login` 的回應；其他回應 (含錯誤與頁面) 都不含 token。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use argon2::{Argon2, PasswordVerifier};
use axum::body::{Body, to_bytes};
use axum::http::{HeaderValue, Method, Request, Response, StatusCode, header};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uran_web_proto::admin::{
    AgentFilter, AuditSummary, DashboardArgs, Days, HostQuery, LearnApply, LearnStart, LearnView, LogQuery, LogView,
    LogoutReason, PendingItem, RecordPage, RecordQuery, SUPPRESSED_MAX, SessionLogout, SystemView, TaskDetail,
    TermsView, UsageView, WebSuppressed, WebView,
};
use uran_web_proto::dashboard::{DashboardView, QuotaView};
use uran_web_proto::env_secret_files::{self, FileKeys, SecretFileSet};
use uran_web_proto::env_secrets::{EnvSecretSet, check_name};
use uran_web_proto::lobby;
use uran_web_proto::mcp_servers::{self, McpAdd};
use uran_web_proto::memory as mem;
use uran_web_proto::registry::UpstreamView;
use uran_web_proto::review::{
    ApprovalFull, DraftDelete, DraftIds, DraftList, DraftPublish, KeyWarning, Published, ReplyText, ReplyView,
};
use uran_web_proto::settings::{
    Change, CleanupView, ConfigCancel, ConfigCheck, ConfigSaved, ConfigSet, ConfigView, MigrationView, SecretName,
    SecretSet, SecretValue, SettingKey, SettingValue,
};
use uran_web_proto::usage::{UsageArgs, UsageSessionArgs, UsageSessionView, UsageView as UsageStatsView};
use uran_web_proto::wire::{
    AUDIT_PAGE_SIZES, AccessView, AddTask, AgentView, ApprovalView, AuditEntry, AuditPage, AuditQuery, AuditSource,
    ById, Created, Decide, Empty, HostView, Id, LearnReview, ListArgs, MAX_HOSTS, NetworkAllow, NetworkEntry,
    NetworkPause, NetworkPaused, NetworkRemove, NetworkRemoved, Op, Package, PackageEntry, PackageInfo, PackagesPause,
    PackagesRemove, Query, SecretView, ServerView, StatusView, TaskListArgs, TaskView, VersionView,
};
use uran_web_proto::{Ecosystem, Invalid, Password, TaskBody, TaskTitle, Username, domain, json as pjson, text};

use uran_web_proto::agents::{self as ag, Name};
use uran_web_proto::artifacts;
use uran_web_proto::chats;
use uran_web_proto::flows;
use uran_web_proto::gitlab as gl;
use uran_web_proto::gitlab_view as gv;
use uran_web_proto::ssh;

use crate::artifact;
use crate::checks;
use crate::control::{CallError, Config, Core};
use crate::page::Site;
use crate::random;
use crate::routes::{self, Route};
use crate::security;
use crate::session::{Backoff, Denied, Sessions};
use crate::stream::{self, Full, Hub};

/// body 讀取的時間上限 (慢速傳送)
const BODY_TIMEOUT: Duration = Duration::from_secs(30);
/// 總覽的快取時間
const OVERVIEW_TTL: Duration = Duration::from_secs(5);
/// 總覽中最近的主機稽核筆數
const OVERVIEW_AUDIT: usize = 10;
/// CSP 報告：每分鐘最多轉給 core 的筆數
const CSP_PER_MINUTE: u32 = 10;
/// 轉給前端的 core 錯誤訊息上限 (字元)
const MAX_ERROR: usize = 300;
/// 查看的稽核：同一個 API 與查詢字串在這段時間內只記一次
const VIEW_MERGE: Duration = Duration::from_secs(60);
/// 合併查看用的表的上限 (超過時清空)
const MAX_VIEWS: usize = 512;
/// 同時送往 core 的 WebUI 事件上限 (登入登出與查看各自計算；滿了就計入未送出的數量)
const EVENTS_INFLIGHT: usize = 16;
/// 每分鐘送往 core 的查看上限 (超過的計入未送出的數量)
pub const VIEWS_PER_MINUTE: u32 = 60;
/// 查看的稽核中查詢字串的上限 (bytes)
const MAX_VIEW_QUERY: usize = 512;

pub struct App {
    pub core: Arc<Core>,
    pub site: Site,
    sessions: Mutex<Sessions>,
    backoff: Mutex<Backoff>,
    /// 登入一次只驗證一個 (argon2 很耗資源；也讓退避計數精確)
    login: tokio::sync::Semaphore,
    /// 每台主機的總覽 (`None` 為這一台)
    overviews: Mutex<HashMap<Option<Name>, Arc<OverviewSlot>>>,
    csp: Mutex<(Instant, u32)>,
    /// 最近記過的查看 (`路徑?正規化的查詢字串` → 時間)
    views: Mutex<HashMap<String, Instant>>,
    events: Arc<WebEvents>,
    /// 即時更新的共用抓取
    pub hub: Hub,
}

impl App {
    pub fn new(core: Arc<Core>, site: Site) -> Arc<Self> {
        let app = Arc::new(Self {
            core: core.clone(),
            site,
            sessions: Mutex::new(Sessions::new()),
            backoff: Mutex::new(Backoff::default()),
            login: tokio::sync::Semaphore::new(1),
            overviews: Mutex::default(),
            csp: Mutex::new((Instant::now(), 0)),
            views: Mutex::new(HashMap::new()),
            events: WebEvents::new(core.clone()),
            hub: Hub::default(),
        });
        let weak = Arc::downgrade(&app);
        core.on_late_write(move |host| {
            if let Some(app) = weak.upgrade() {
                app.invalidate_overview(host);
                app.hub.poke(host);
            }
        });
        app
    }

    /// 寫入後總覽要立即反映：清除快取，正在讀的那一次也不存入快取。不等進行中的讀取
    fn invalidate_overview(&self, host: Option<&Name>) {
        let Some(slot) = lock(&self.overviews).get(&host.cloned()).cloned() else {
            return;
        };
        let mut c = lock(&slot.cache);
        c.generation += 1;
        c.data = None;
    }

    fn overview_slot(&self, host: Option<&Name>) -> Arc<OverviewSlot> {
        let mut all = lock(&self.overviews);
        // 移除的主機、網址亂填的名稱：不一直留著
        if all.len() > MAX_HOSTS && !all.contains_key(&host.cloned()) {
            all.retain(|h, _| h.is_none());
        }
        all.entry(host.cloned()).or_default().clone()
    }

    pub fn cookie_name(&self) -> String {
        lock(&self.sessions).cookie_name().to_string()
    }

    /// session 表，套用目前 init 的時間上限
    fn sessions(&self, cfg: &Config) -> std::sync::MutexGuard<'_, Sessions> {
        let mut s = lock(&self.sessions);
        s.set_limits(cfg.limits);
        s
    }
}

/// Mutex 中毒 (另一個執行緒 panic) 時仍取得內容：資料只有 session 表與計數，不會不一致到不安全
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---- 回應 ----

#[derive(Serialize)]
struct ErrorOut<'a> {
    error: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    field: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    key_warning: Option<&'a KeyWarning>,
}

/// 寫入類成功時的 `{}` (core 的結果不轉給前端)
#[derive(Serialize)]
struct EmptyOut {}

/// POST /api/login
#[derive(Serialize)]
struct LoginOut<'a> {
    csrf: &'a str,
}

/// GET /api/session (不含 token)
#[derive(Serialize)]
struct SessionOut<'a> {
    user: &'a str,
}

#[derive(Serialize)]
struct AuditOut {
    entries: Vec<AuditEntry>,
    total: u64,
}

#[derive(Default)]
struct OverviewSlot {
    cache: Mutex<OverviewCache>,
    /// 一次只有一個總覽在讀 core；寫入不等它
    read: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct OverviewCache {
    /// 每次寫入加 1：讀取期間有寫入時，讀到的可能是寫入前的資料，不存
    generation: u64,
    data: Option<(Instant, Overview)>,
    /// 最近一次失敗的完成時間：排隊等它的讀取共用結果，不再各等一次
    failed: Option<(Instant, CallError)>,
}

#[derive(Clone, Serialize)]
pub struct Overview {
    status: StatusView,
    approvals: Vec<ApprovalView>,
    agents: Vec<AgentView>,
    /// 最近的主機稽核
    events: Vec<AuditEntry>,
}

fn json_response<T: Serialize>(status: StatusCode, body: &T) -> Response<Body> {
    let bytes = serde_json::to_vec(body).unwrap_or_else(|_| b"{\"error\":\"internal error\"}".to_vec());
    let mut res = Response::new(Body::from(bytes));
    *res.status_mut() = status;
    res.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    res
}

fn error(status: StatusCode, msg: &str) -> Response<Body> {
    json_response(
        status,
        &ErrorOut {
            error: msg,
            field: None,
            key_warning: None,
        },
    )
}

/// 409：內容含 key 形狀，還沒送出；前端列出位置，使用者確認後帶 `confirm` 重送
fn key_warning(w: &KeyWarning) -> Response<Body> {
    json_response(
        StatusCode::CONFLICT,
        &ErrorOut {
            error: "the text looks like it contains a key; confirm to send it anyway",
            field: None,
            key_warning: Some(w),
        },
    )
}

/// 400；`field` 為空 (結構不符：未知欄位、重複的 key、型別、不是物件) 時不指名欄位
fn invalid(e: Invalid) -> Response<Body> {
    json_response(
        StatusCode::BAD_REQUEST,
        &ErrorOut {
            error: e.reason,
            field: (!e.field.is_empty()).then_some(e.field),
            key_warning: None,
        },
    )
}

/// 整個 body 的結構檢查 (proto 的嚴格解析)；錯誤不屬於任何欄位
fn structure<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, Invalid> {
    pjson::parse(body).map_err(|e| Invalid {
        field: "",
        reason: e.reason,
    })
}

fn ok() -> Response<Body> {
    json_response(StatusCode::OK, &EmptyOut {})
}

/// core 的錯誤訊息：限制長度、控制字元換成可見的 `�`
pub fn core_message(e: &str) -> String {
    let cut: String = e.chars().take(MAX_ERROR).collect();
    text::visible(&cut).replace('\n', " ")
}

/// core 拒絕的訊息；core 比 titania 舊時不認得新的欄位，提示重新執行 uran start
fn rejected_message(e: &str) -> String {
    let msg = core_message(e);
    if e.contains("unknown field") {
        format!("{msg}; if uran was just updated, run uran start")
    } else {
        msg
    }
}

fn core_error(e: CallError) -> Response<Body> {
    match e {
        CallError::NotConnected | CallError::Disconnected => {
            error(StatusCode::SERVICE_UNAVAILABLE, "uran core is not connected")
        }
        CallError::Timeout => error(StatusCode::GATEWAY_TIMEOUT, "uran core did not answer in time"),
        CallError::BadReply => error(
            StatusCode::BAD_GATEWAY,
            "unexpected reply from uran core; if uran was just updated, run uran start",
        ),
        CallError::Rejected(msg) => error(StatusCode::CONFLICT, &rejected_message(&msg)),
    }
}

/// 沒有送到 core 的 WebUI 事件數
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Dropped {
    pub logins: u32,
    pub logouts: u32,
    pub views: u32,
}

/// WebUI 自身的事件 (登入、登出、查看) 交給 core 寫主機稽核：不等回覆 (core 斷線時登入照常，fail open)，
/// 但同時送出的數量有上限 (登入登出與查看各自一組，查看再多也不會擠掉登入登出)。
/// 送不出去的 (core 斷線或拒絕、上限已滿、查看超過每分鐘上限) 計數，之後第一個送達的事件後補一筆 `web.suppressed`
pub struct WebEvents {
    core: Arc<Core>,
    sessions: Arc<tokio::sync::Semaphore>,
    views: Arc<tokio::sync::Semaphore>,
    dropped: Mutex<Dropped>,
    /// 查看的每分鐘計數 (視窗開始, 已送出)
    view_window: Mutex<(Instant, u32)>,
}

impl WebEvents {
    pub fn new(core: Arc<Core>) -> Arc<Self> {
        Arc::new(Self {
            core,
            sessions: Arc::new(tokio::sync::Semaphore::new(EVENTS_INFLIGHT)),
            views: Arc::new(tokio::sync::Semaphore::new(EVENTS_INFLIGHT)),
            dropped: Mutex::new(Dropped::default()),
            view_window: Mutex::new((Instant::now(), 0)),
        })
    }

    /// 目前累積、尚未補記的數量
    pub fn dropped(&self) -> Dropped {
        *lock(&self.dropped)
    }

    fn add(&self, d: Dropped) {
        let mut x = lock(&self.dropped);
        let add = |a: u32, b: u32| a.saturating_add(b).min(SUPPRESSED_MAX);
        x.logins = add(x.logins, d.logins);
        x.logouts = add(x.logouts, d.logouts);
        x.views = add(x.views, d.views);
    }

    fn lost(op: &Op) -> Dropped {
        match op {
            Op::SessionLogin(_) => Dropped {
                logins: 1,
                ..Dropped::default()
            },
            Op::SessionLogout(l) => Dropped {
                logouts: u32::from(l.count),
                ..Dropped::default()
            },
            Op::WebView(_) => Dropped {
                views: 1,
                ..Dropped::default()
            },
            _ => Dropped::default(),
        }
    }

    /// 查看的每分鐘上限
    fn view_allowed(&self) -> bool {
        let mut w = lock(&self.view_window);
        let now = Instant::now();
        if now.duration_since(w.0) >= Duration::from_secs(60) {
            *w = (now, 0);
        }
        if w.1 >= VIEWS_PER_MINUTE {
            return false;
        }
        w.1 += 1;
        true
    }

    pub fn send(self: &Arc<Self>, actor: &Username, op: Op) {
        let lost = Self::lost(&op);
        let view = matches!(op, Op::WebView(_));
        if view && !self.view_allowed() {
            self.add(lost);
            return;
        }
        let permits = if view { &self.views } else { &self.sessions };
        let Ok(permit) = permits.clone().try_acquire_owned() else {
            self.add(lost);
            return;
        };
        let (me, actor) = (self.clone(), actor.clone());
        tokio::spawn(async move {
            let _permit = permit;
            match me.core.call_raw(&actor, op).await {
                Ok(_) => me.flush(&actor).await,
                Err(e) => {
                    eprintln!("titania: a WebUI event was not audited by core: {e:?}");
                    me.add(lost);
                }
            }
        });
    }

    /// 補記未送出的數量 (取出後清空；送不出去時加回)
    async fn flush(&self, actor: &Username) {
        let d = std::mem::take(&mut *lock(&self.dropped));
        let Ok(s) = WebSuppressed::new(d.logins, d.logouts, d.views) else {
            return;
        };
        if let Err(e) = self.core.call_raw(actor, Op::WebSuppressed(s)).await {
            eprintln!("titania: the suppressed WebUI event counts were not audited by core: {e:?}");
            self.add(d);
        }
    }
}

fn notify(app: &App, actor: &Username, op: Op) {
    app.events.send(actor, op);
}

/// 登出稽核：順便清掉的 session (閒置、到期、超過上限、重新登入) 與其他原因
fn notify_logouts(app: &App, actor: &Username, ended: Vec<(LogoutReason, u16)>) {
    for (reason, count) in ended {
        notify(
            app,
            actor,
            Op::SessionLogout(SessionLogout {
                reason,
                count: count.clamp(1, 64),
            }),
        );
    }
}

/// 不需編碼的字元 (RFC 3986 unreserved)
fn unreserved(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"-._~".contains(&b)
}

/// 查詢參數的正規形式：依路由的參數順序、值重新以百分比編碼 (編碼變形、參數順序不同都得到同一個字串)
pub fn canonical_query(keys: &[&'static str], q: &Params) -> String {
    let mut out = String::new();
    for k in keys {
        if !out.is_empty() {
            out.push('&');
        }
        out.push_str(k);
        out.push('=');
        for b in param(q, k).bytes() {
            if unreserved(b) {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

/// 截到 `max` bytes，不切斷 `%XX`
fn cut_query(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let b = s.as_bytes();
    let mut end = max;
    if b[end - 1] == b'%' {
        end -= 1;
    } else if end >= 2 && b[end - 2] == b'%' {
        end -= 2;
    }
    &s[..end]
}

/// 查看：驗證通過、成功回應之後才記；同一個 API 與正規化的參數 1 分鐘內只記一次 (背景輪詢不記)
fn record_view(app: &App, user: &Username, path: &str, route: Route, q: &Params) {
    let canonical = canonical_query(route.query_keys().unwrap_or(&[]), q);
    let key = format!("{path}?{canonical}");
    let now = Instant::now();
    {
        let mut v = lock(&app.views);
        if v.get(&key).is_some_and(|at| now.duration_since(*at) < VIEW_MERGE) {
            return;
        }
        if v.len() >= MAX_VIEWS {
            v.retain(|_, at| now.duration_since(*at) < VIEW_MERGE);
            if v.len() >= MAX_VIEWS {
                v.clear();
            }
        }
        v.insert(key, now);
    }
    if let Ok(view) = WebView::new(path.to_string(), cut_query(&canonical, MAX_VIEW_QUERY).to_string()) {
        notify(app, user, Op::WebView(view));
    }
}

// ---- 入口 ----

pub async fn handle(app: Arc<App>, req: Request<Body>) -> Response<Body> {
    let nonce = random::nonce();
    let cfg = app.core.config();
    // Artifact 的網域：只有固定的檔案，不經過登入、API 與 core
    if let Some(cfg) = cfg.as_deref().filter(|c| artifact::is_for(req.headers(), c.port)) {
        if !checks::origin_form(req.uri()) {
            return error(StatusCode::BAD_REQUEST, "only origin-form request targets are accepted");
        }
        return artifact::respond(cfg, &app.site, req.method(), req.uri().path(), req.uri().query());
    }
    let probing = req.uri() == artifact::PROBE;
    let mut res = dispatch(&app, req, &nonce).await;
    let artifacts = cfg.map_or("'none'".to_string(), |c| artifact::origin(c.port));
    security::apply(res.headers_mut(), &nonce, &artifacts);
    if probing && res.status() == StatusCode::NO_CONTENT {
        artifact::allow_probe(res.headers_mut());
    }
    // 前端以此發現自己是舊版 (16 個 hex，一定是合法的 header 值)
    if let Ok(v) = HeaderValue::from_str(app.site.build_id()) {
        res.headers_mut().insert("x-uran-build", v);
    }
    res
}

/// 通過檢查的 session (複製出來，不持有鎖)
struct Authed {
    id: String,
    user: Username,
}

async fn dispatch(app: &Arc<App>, req: Request<Body>, nonce: &str) -> Response<Body> {
    let Some(cfg) = app.core.config() else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "not ready");
    };
    let (parts, body) = req.into_parts();
    let headers = &parts.headers;
    if !checks::origin_form(&parts.uri) {
        return error(StatusCode::BAD_REQUEST, "only origin-form request targets are accepted");
    }
    if !checks::host(headers, cfg.hostname.as_str(), cfg.port) {
        return error(StatusCode::MISDIRECTED_REQUEST, "misdirected request");
    }
    // 不支援協定升級 (h2c、WebSocket)
    if headers.contains_key(header::UPGRADE) || headers.contains_key("http2-settings") {
        return error(StatusCode::BAD_REQUEST, "protocol upgrades are not supported");
    }
    let path = parts.uri.path();
    // 唯一接受跨站請求的路徑：固定的空回應，不看 cookie (docs/web/artifacts.md「隔離」)
    if parts.uri == artifact::PROBE && parts.method == Method::GET {
        return artifact::probe();
    }
    if !checks::sec_fetch_site(headers, routes::is_api(path)) {
        return error(StatusCode::FORBIDDEN, "cross-site requests are not allowed");
    }
    // 加入的主機：`/api/h/<主機>/…`。之後的檢查 (method、session、CSRF、大小) 與這一台的 API 完全相同
    let Some((host, inner)) = routes::split_host(path) else {
        return error(StatusCode::NOT_FOUND, "not found");
    };
    let Some(base) = routes::route(&inner) else {
        return error(StatusCode::NOT_FOUND, "not found");
    };
    let route = routes::for_method(base, &parts.method);
    if parts.method != route.method() {
        let mut res = error(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
        let allow = match base {
            Route::Tasks
            | Route::Network
            | Route::Packages
            | Route::Config
            | Route::Secrets
            | Route::Upstreams
            | Route::Permissions => "GET, POST",
            r if r.method() == Method::POST => "POST",
            _ => "GET",
        };
        res.headers_mut().insert(header::ALLOW, HeaderValue::from_static(allow));
        return res;
    }
    let post = route.method() == Method::POST;
    if post && !checks::origin(headers, cfg.hostname.as_str(), cfg.port) {
        return error(StatusCode::FORBIDDEN, "origin not allowed");
    }
    // 背景輪詢不延長閒置時間；值不正確時拒絕 (在驗證 session 之前，不延長也不放行)
    let Some(poll) = checks::poll(headers) else {
        return error(StatusCode::BAD_REQUEST, "invalid X-Uran-Poll header");
    };
    let authed = if route.needs_session() {
        // cookie 與 X-Uran-CSRF 兩者都要 (GET 也一樣)；header 必須正好一個，只從 header 讀
        let token = checks::single(headers, "x-uran-csrf");
        let id = app.sessions(&cfg).id_from(headers);
        // 串流不論有沒有帶 X-Uran-Poll 都不延長閒置時間
        match authorize(app, &cfg, id.as_deref(), token, poll || route == Route::Stream) {
            Err(Denied::Login) => return error(StatusCode::UNAUTHORIZED, "login required"),
            Err(Denied::Token) => return error(StatusCode::FORBIDDEN, "invalid CSRF token"),
            Ok(user) => match id {
                Some(id) => Some(Authed { id, user }),
                None => return error(StatusCode::UNAUTHORIZED, "login required"),
            },
        }
    } else {
        None
    };
    if post {
        let ct_ok = if route == Route::CspReport {
            checks::media_type(headers, checks::REPORT_TYPES)
        } else {
            checks::json_content_type(headers)
        };
        if !ct_ok {
            return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported content type");
        }
    }
    let limit = route.body_limit();
    let declared = checks::single(headers, "content-length")
        .and_then(|v| std::str::from_utf8(v).ok())
        .and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|n| n > limit as u64) {
        return error(StatusCode::PAYLOAD_TOO_LARGE, "request body is too large");
    }
    let body = match tokio::time::timeout(BODY_TIMEOUT, to_bytes(body, limit)).await {
        Ok(Ok(b)) => b,
        Ok(Err(_)) => return error(StatusCode::PAYLOAD_TOO_LARGE, "request body is too large"),
        Err(_) => return error(StatusCode::REQUEST_TIMEOUT, "request body timed out"),
    };
    let query = match route.query_keys() {
        Some(keys) => match checks::query(parts.uri.query(), keys) {
            Ok(q) => q,
            Err(e) => return invalid(e),
        },
        None => Default::default(),
    };

    match (route, authed) {
        (Route::Index, _) => {
            let mut res = Response::new(Body::from(app.site.index(nonce)));
            res.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/html; charset=utf-8"),
            );
            res
        }
        (Route::Asset, _) => match app.site.asset(path) {
            Some(a) => {
                let mut res = Response::new(Body::from(a.body.clone()));
                res.headers_mut()
                    .insert(header::CONTENT_TYPE, HeaderValue::from_static(a.content_type));
                res
            }
            None => error(StatusCode::NOT_FOUND, "not found"),
        },
        (Route::Login, _) => login(app, &cfg, headers, &body).await,
        (Route::CspReport, _) => csp_report(app, &cfg, &body).await,
        (Route::Stream, Some(a)) => {
            let token = checks::single(headers, "x-uran-csrf")
                .map(<[u8]>::to_vec)
                .unwrap_or_default();
            open_stream(app, a, token, &body)
        }
        (route, Some(a)) => {
            // 查看的稽核：使用者操作的 GET (確認 session 本身除外)，驗證通過且成功回應之後才記
            let view = route.method() == Method::GET && !poll && route != Route::Session;
            let user = a.user.clone();
            let res = authed_api(app, host.as_ref(), route, a, &body, &query, &cfg).await;
            if view && res.status().is_success() {
                record_view(app, &user, path, route, &query);
            }
            // 寫入成功：即時更新的 topic 立即重取。逾時的可能已完成，也重取一次 (core 晚到的回覆另外再觸發)
            if route.changes_data() && (res.status().is_success() || res.status() == StatusCode::GATEWAY_TIMEOUT) {
                app.hub.poke(host.as_ref());
            }
            res
        }
        (_, None) => error(StatusCode::UNAUTHORIZED, "login required"),
    }
}

/// session 與 CSRF token 的驗證 (`poll` 時不延長閒置時間)。閒置或登入時間到而結束時寫一筆登出稽核
/// (authorize 會刪除 session)
fn authorize(app: &App, cfg: &Config, id: Option<&str>, token: Option<&[u8]>, poll: bool) -> Result<Username, Denied> {
    let mut s = app.sessions(cfg);
    let now = SystemTime::now();
    let ending = s.ending(id, cfg.credentials, now);
    let r = s.authorize(id, token, poll, cfg.credentials, now);
    drop(s);
    if r == Err(Denied::Login)
        && let Some(reason) = ending
    {
        notify(app, &cfg.user, Op::SessionLogout(SessionLogout { reason, count: 1 }));
    }
    r
}

// ---- 即時更新 ----

/// 一個 topic 的資料：以 `web.user` 呼叫同一套 API (不帶 session；可訂閱的 API 都不依 session 而不同)
pub async fn topic_snapshot(app: &App, host: Option<&Name>, route: Route, q: &Params) -> stream::Snapshot {
    /// 一份資料的上限 (清單約 768 KiB 內)
    const MAX_SNAPSHOT: usize = 4 * 1024 * 1024;
    let fail = |status: StatusCode, msg: &str| stream::Snapshot {
        status: status.as_u16(),
        body: serde_json::to_vec(&ErrorOut {
            error: msg,
            field: None,
            key_warning: None,
        })
        .unwrap_or_default()
        .into(),
    };
    let Some(cfg) = app.core.config() else {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "not ready");
    };
    debug_assert!(route.streamable());
    let a = Authed {
        id: String::new(),
        user: cfg.user.clone(),
    };
    let res = authed_api(app, host, route, a, b"", q, &cfg).await;
    let status = res.status();
    match to_bytes(res.into_body(), MAX_SNAPSHOT).await {
        // 事件的 data 只能有一行：body 都由 json_response 產生 (不含換行)，仍再確認
        Ok(b) if !b.contains(&b'\n') && !b.contains(&b'\r') => stream::Snapshot {
            status: status.as_u16(),
            body: b,
        },
        _ => fail(StatusCode::BAD_GATEWAY, "the result is too large"),
    }
}

/// `POST /api/stream`：檢查 topic、佔名額、訂閱，回 `text/event-stream`
fn open_stream(app: &Arc<App>, a: Authed, token: Vec<u8>, body: &[u8]) -> Response<Body> {
    let topics = match stream::parse(body) {
        Ok(t) => t,
        Err(e) => return invalid(e),
    };
    let full = |f: Full| match f {
        Full::Streams => error(StatusCode::SERVICE_UNAVAILABLE, "too many streams"),
        Full::Topics => error(StatusCode::SERVICE_UNAVAILABLE, "too many topics"),
    };
    let permit = match app.hub.stream_slot() {
        Ok(p) => p,
        Err(f) => return full(f),
    };
    let subs = match app.hub.subscribe(app, &topics) {
        Ok(s) => s,
        Err(f) => return full(f),
    };
    let id = a.id;
    let valid = move |app: &App| {
        app.core
            .config()
            .is_some_and(|cfg| authorize(app, &cfg, Some(&id), Some(&token), true).is_ok())
    };
    let body = stream::open(app.clone(), topics, subs, permit, valid);
    let mut res = Response::new(Body::new(body));
    res.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    res
}

/// 沒有參數的 POST：body 為空或 `{}`
fn empty_body(body: &[u8]) -> Result<(), Invalid> {
    if body.is_empty() {
        return Ok(());
    }
    structure::<Empty>(body).map(|_| ())
}

pub type Params = HashMap<&'static str, String>;

fn param<'a>(q: &'a Params, key: &str) -> &'a str {
    q.get(key).map(String::as_str).unwrap_or("")
}

async fn authed_api(
    app: &App,
    host: Option<&Name>,
    route: Route,
    a: Authed,
    body: &[u8],
    q: &Params,
    cfg: &Config,
) -> Response<Body> {
    let core = app.core.on(host);
    let user = &a.user;
    macro_rules! list {
        ($t:ty, $op:expr) => {
            match core.call::<Vec<$t>>(user, $op).await {
                Ok(items) => json_response(StatusCode::OK, &items),
                Err(e) => core_error(e),
            }
        };
    }
    macro_rules! write_op {
        ($op:expr) => {{
            let r = core.call_raw(user, $op).await;
            // 寫入後總覽要立即反映
            app.invalidate_overview(host);
            match r {
                Ok(_) => ok(),
                Err(e) => core_error(e),
            }
        }};
    }
    macro_rules! view {
        ($t:ty, $op:expr) => {
            match core.call::<$t>(user, $op).await {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        };
    }
    macro_rules! try_parse {
        ($e:expr) => {
            match $e {
                Ok(v) => v,
                Err(e) => return invalid(e),
            }
        };
    }
    match route {
        Route::Session => json_response(StatusCode::OK, &SessionOut { user: user.as_str() }),
        Route::Logout => {
            try_parse!(empty_body(body));
            let mut s = lock(&app.sessions);
            s.remove(&a.id);
            notify(
                app,
                user,
                Op::SessionLogout(SessionLogout {
                    reason: LogoutReason::User,
                    count: 1,
                }),
            );
            let mut res = ok();
            if let Ok(v) = HeaderValue::from_str(&s.clear_cookie()) {
                res.headers_mut().insert(header::SET_COOKIE, v);
            }
            // 不送 "cookies"：會清掉整個 localhost 的 cookie (其他本機應用也被登出)；
            // 這個 session 已在伺服器端刪除，cookie 由上面的 Max-Age=0 清除
            res.headers_mut()
                .insert("clear-site-data", HeaderValue::from_static("\"cache\", \"storage\""));
            res
        }
        Route::Overview => overview(app, host, user).await,
        Route::Agents => list!(AgentView, Op::AgentsList(Empty {})),
        Route::Hosts => list!(HostView, Op::HostsList(Empty {})),
        Route::HostServers => list!(ServerView, Op::HostsServers(Empty {})),
        Route::Tasks => {
            let all = try_parse!(status_all(param(q, "status"), "open"));
            let agent = try_parse!(AgentFilter::parse(param(q, "agent")));
            let q = try_parse!(Query::parse(param(q, "q")));
            list!(TaskView, Op::TasksList(TaskListArgs { all, q, agent }))
        }
        Route::Approvals => {
            let all = try_parse!(status_all(param(q, "status"), "pending"));
            list!(ApprovalView, Op::ApprovalsList(ListArgs { all }))
        }
        Route::Notices => list!(uran_web_proto::wire::NoticeView, Op::NoticesList(Empty {})),
        Route::AddTask => {
            let raw: RawTask = try_parse!(structure(body));
            let args = AddTask {
                title: try_parse!(TaskTitle::parse(&raw.title)),
                body: try_parse!(TaskBody::parse(&raw.body)),
            };
            let r = core.call::<Created>(user, Op::TasksAdd(args)).await;
            app.invalidate_overview(host);
            match r {
                Ok(c) => json_response(StatusCode::OK, &c),
                Err(e) => core_error(e),
            }
        }
        Route::CancelTask(id) => {
            try_parse!(empty_body(body));
            write_op!(Op::TasksCancel(ById { id }))
        }
        Route::RequeueTask(id) => {
            try_parse!(empty_body(body));
            write_op!(Op::TasksRequeue(ById { id }))
        }
        Route::ReopenTask(id) => {
            try_parse!(empty_body(body));
            write_op!(Op::TasksReopen(ById { id }))
        }
        Route::Decide(id, approve) => {
            // 拒絕：沒有參數；核准：可帶回覆 (propose_reply) 編輯後的內容 `text`
            let (text, confirm) = if approve && !body.is_empty() {
                let raw: RawDecide = try_parse!(structure(body));
                let text = match raw.text {
                    Some(t) => Some(try_parse!(typed::<ReplyText>(json!(t), "text"))),
                    None => None,
                };
                let confirm = match raw.confirm {
                    Some(c) => Some(try_parse!(typed::<ag::Sha256Hex>(json!(c), "confirm"))),
                    None => None,
                };
                (text, confirm)
            } else {
                try_parse!(empty_body(body));
                (None, None)
            };
            // 核准時直接套用的變更 (套件、轉移、轉送) 的說明：限制長度、換掉隱藏字元後回給畫面
            let r = core
                .call::<uran_web_proto::admin::DecideResult>(
                    user,
                    Op::ApprovalsDecide(Decide {
                        id,
                        approve,
                        text,
                        confirm,
                    }),
                )
                .await;
            // 決定後總覽要立即反映；失敗時也清 (可能已經處理)
            app.invalidate_overview(host);
            match r {
                Ok(uran_web_proto::admin::DecideResult {
                    key_warning: Some(w), ..
                }) => key_warning(&w),
                Ok(mut v) => {
                    v.applied = v.applied.map(|a| core_message(&a));
                    json_response(StatusCode::OK, &v)
                }
                Err(e) => core_error(e),
            }
        }
        Route::Audit => {
            let args = try_parse!(audit_args(q));
            match core.call::<AuditPage>(user, Op::AuditQuery(args)).await {
                Ok(p) => json_response(
                    StatusCode::OK,
                    &AuditOut {
                        entries: p.entries,
                        total: p.total,
                    },
                ),
                Err(e) => core_error(e),
            }
        }
        Route::Network => list!(NetworkEntry, Op::NetworkList(Empty {})),
        Route::NetworkAllow => {
            let raw: RawNetworkAllow = try_parse!(structure(body));
            let args: NetworkAllow = try_parse!(typed(
                json!({"domain": raw.domain, "include_subdomains": raw.include_subdomains}),
                "domain"
            ));
            if let Err(reason) = domain::parse_web_domain(&args.domain, args.include_subdomains) {
                return invalid(Invalid {
                    field: "domain",
                    reason,
                });
            }
            write_op!(Op::NetworkAllow(args))
        }
        Route::NetworkRemove => {
            let raw: RawNetworkRemove = try_parse!(structure(body));
            // 清單上的原樣：只檢查 proto 型別的長度與字元集，不套用 parse_domain
            // (舊版允許、現在被禁止的網域也要能移除)；是否在清單上由 core 確認
            let args: NetworkRemove = try_parse!(typed(json!({"domain": raw.domain}), "domain"));
            let r = core.call::<NetworkRemoved>(user, Op::NetworkRemove(args)).await;
            app.invalidate_overview(host);
            match r {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        Route::NetworkPause => {
            // 批次：清單上的原樣 (同移除)，數量與重複由 proto 檢查；是否在清單上由 core 確認
            let args: NetworkPause = try_parse!(structure(body));
            let r = core.call::<NetworkPaused>(user, Op::NetworkPause(args)).await;
            app.invalidate_overview(host);
            match r {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        Route::Packages => list!(PackageEntry, Op::PackagesList(Empty {})),
        Route::PackagesAllow | Route::PackagesInfo => {
            let raw: RawPackage = try_parse!(structure(body));
            try_parse!(typed::<Ecosystem>(json!(raw.ecosystem), "ecosystem"));
            let args: Package = try_parse!(typed(json!({"ecosystem": raw.ecosystem, "name": raw.name}), "name"));
            if let Err(reason) = domain::parse_package(args.ecosystem, &args.name) {
                return invalid(Invalid { field: "name", reason });
            }
            if route == Route::PackagesInfo {
                return view!(PackageInfo, Op::PackagesInfo(args));
            }
            write_op!(Op::PackagesAllow(args))
        }
        Route::PackagesRemove => {
            // 批次 (只重建一次 portia)：數量、名稱、重複都由 proto 的嚴格解析檢查 (重複的 key 也拒絕)
            let _: RawPackages = try_parse!(structure(body));
            let args: PackagesRemove = try_parse!(structure(body));
            write_op!(Op::PackagesRemove(args))
        }
        Route::PackagesPause => {
            let args: PackagesPause = try_parse!(structure(body));
            write_op!(Op::PackagesPause(args))
        }
        Route::Secrets => list!(SecretView, Op::SecretsStatus(Empty {})),
        Route::SecretsSet => {
            let raw: RawSecret = try_parse!(structure(body));
            let name: SecretName = try_parse!(typed(json!(raw.name), "name"));
            // 值只在這個請求的記憶體中：不記錄、不回傳 (錯誤訊息也不含值)
            let value = try_parse!(SecretValue::parse(&raw.value));
            write_op!(Op::SecretsSet(SecretSet { name, value }))
        }
        Route::SecretsCopy => write_op!(Op::SecretsCopy(try_parse!(structure(body)))),
        Route::Access => match core.call::<AccessView>(user, Op::AccessGet(Empty {})).await {
            Ok(v) => json_response(StatusCode::OK, &v),
            Err(e) => core_error(e),
        },
        Route::Version => match core.call::<VersionView>(user, Op::Version(Empty {})).await {
            Ok(v) => json_response(StatusCode::OK, &v),
            Err(e) => core_error(e),
        },
        Route::Config => match core.call::<ConfigView>(user, Op::ConfigGet(Empty {})).await {
            Ok(v) => json_response(StatusCode::OK, &v),
            Err(e) => core_error(e),
        },
        Route::ConfigSave => {
            let set = try_parse!(config_set(body));
            let r = core.call::<ConfigSaved>(user, Op::ConfigSet(set)).await;
            app.invalidate_overview(host);
            match r {
                Ok(v) => json_response(
                    StatusCode::OK,
                    &ConfigSaved {
                        saved: v.saved,
                        proposed: v.proposed,
                    },
                ),
                Err(e) => core_error(e),
            }
        }
        // 儲存前的檢查：與儲存相同的格式檢查，core 不寫入
        Route::ConfigCheck => view!(ConfigCheck, Op::ConfigCheck(try_parse!(config_set(body)))),
        Route::Terms => view!(TermsView, Op::TermsGet(Empty {})),
        Route::ConfigCancel => {
            let raw: RawKey = try_parse!(structure(body));
            let key = try_parse!(SettingKey::parse(&raw.key));
            write_op!(Op::ConfigCancel(ConfigCancel { key }))
        }
        Route::System => view!(SystemView, Op::SystemStats(Empty {})),
        Route::SystemUpdateClaude => write_op!(Op::SystemUpdateClaude(try_parse!(structure(body)))),
        Route::SystemRestart => write_op!(Op::SystemRestart(try_parse!(structure(body)))),
        Route::SystemRestartStatus => {
            view!(uran_web_proto::admin::RestartView, Op::SystemRestartStatus(Empty {}))
        }
        Route::AgentsUsage => view!(UsageView, Op::AgentsUsage(Empty {})),
        Route::TaskEvents(id) => view!(TaskDetail, Op::TasksDetail(ById { id })),
        Route::TaskDrafts(id) => view!(DraftList, Op::TasksDrafts(ById { id })),
        Route::TaskDraftPublish(id) => {
            // 使用者看過的 draft id (清單的顯示上限內，不重複)：之後才建立的 draft 不會一起送出
            let raw: RawDraftPublish = try_parse!(structure(body));
            let r = core
                .call::<Published>(
                    user,
                    Op::TasksDraftPublish(DraftPublish {
                        id,
                        draft_ids: raw.draft_ids,
                    }),
                )
                .await;
            app.invalidate_overview(host);
            match r {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        Route::TaskDraftDelete(id) => {
            let raw: RawDraftDelete = try_parse!(structure(body));
            write_op!(Op::TasksDraftDelete(DraftDelete {
                id,
                draft_id: raw.draft_id
            }))
        }
        Route::ApprovalReply(id) => view!(ReplyView, Op::ApprovalsReply(ById { id })),
        Route::ApprovalText(id) => view!(ApprovalFull, Op::ApprovalsText(ById { id })),
        Route::Auto => view!(ag::AutoStatusView, Op::AutoStatus(Empty {})),
        Route::AgentDetail => {
            let name = try_parse!(ag::Name::parse(param(q, "name")));
            view!(ag::AgentDetail, Op::AgentsGet(ag::ByName { name }))
        }
        Route::AgentSave => write_op!(Op::AgentsSave(try_parse!(structure(body)))),
        Route::AgentFile => {
            let args: ag::AgentFile = try_parse!(structure(body));
            let r = core.call::<ag::AgentFileSaved>(user, Op::AgentsFile(args)).await;
            app.invalidate_overview(host);
            match r {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        Route::Environments => list!(ag::EnvironmentView, Op::EnvironmentsList(Empty {})),
        Route::EnvironmentSave => write_op!(Op::EnvironmentsSave(try_parse!(structure(body)))),
        Route::EnvironmentDelete => write_op!(Op::EnvironmentsDelete(try_parse!(structure(body)))),
        Route::AgentDelete => write_op!(Op::AgentsDelete(try_parse!(structure(body)))),
        Route::AgentLessonRemove => write_op!(Op::AgentsLessonRemove(try_parse!(structure(body)))),
        Route::AgentMemories => {
            let name = try_parse!(ag::Name::parse(param(q, "name")));
            let q = try_parse!(Query::parse(param(q, "q")));
            view!(mem::MemoryNotes, Op::AgentsMemories(mem::MemoryList { name, q }))
        }
        Route::AgentMemory => {
            let name = try_parse!(ag::Name::parse(param(q, "name")));
            let file = try_parse!(mem::NoteFile::parse(param(q, "file")));
            view!(mem::MemoryText, Op::AgentsMemory(mem::MemoryGet { name, file }))
        }
        Route::AgentMemorySave => view!(mem::MemoryText, Op::AgentsMemorySave(try_parse!(structure(body)))),
        Route::AgentMemoryDelete => write_op!(Op::AgentsMemoryDelete(try_parse!(structure(body)))),
        Route::AgentMemoryBackup => write_op!(Op::AgentsMemoryBackup(try_parse!(structure(body)))),
        Route::EnvironmentRename => write_op!(Op::EnvironmentsRename(try_parse!(structure(body)))),
        Route::AgentRename => write_op!(Op::AgentsRename(try_parse!(structure(body)))),
        Route::TaskMr => {
            let args: ag::TaskMr = try_parse!(structure(body));
            let r = core.call::<Created>(user, Op::TasksMr(args)).await;
            app.invalidate_overview(host);
            match r {
                Ok(c) => json_response(StatusCode::OK, &c),
                Err(e) => core_error(e),
            }
        }
        Route::TaskDispatch => {
            let args: ag::TaskDispatch = try_parse!(structure(body));
            let r = core.call::<ag::Dispatched>(user, Op::TasksDispatch(args)).await;
            app.invalidate_overview(host);
            match r {
                Ok(d) => json_response(StatusCode::OK, &d),
                Err(e) => core_error(e),
            }
        }
        Route::TaskTransfer => write_op!(Op::TasksTransfer(try_parse!(structure(body)))),
        Route::TaskAnswer => write_op!(Op::TasksAnswer(try_parse!(structure(body)))),
        Route::Cleanup => list!(CleanupView, Op::CleanupStatus(Empty {})),
        Route::Mirrors => list!(ag::MirrorView, Op::MirrorsList(Empty {})),
        Route::Claude => view!(ag::ClaudeView, Op::ClaudeGet(Empty {})),
        Route::ClaudeSave => {
            let args: ag::ClaudeSet = try_parse!(structure(body));
            match core.call::<ag::ClaudeSaved>(user, Op::ClaudeSet(args)).await {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        Route::ClaudeAdd => {
            let args: ag::ClaudeAdd = try_parse!(structure(body));
            match core.call::<ag::ClaudeAddPreview>(user, Op::ClaudeAdd(args)).await {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        Route::ClaudeAddConfirm => {
            let args: ag::ClaudeAddConfirm = try_parse!(structure(body));
            match core.call::<ag::ClaudeChanged>(user, Op::ClaudeAddConfirm(args)).await {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        Route::ClaudeRemove => {
            let args: ag::ClaudeRemove = try_parse!(structure(body));
            match core.call::<ag::ClaudeChanged>(user, Op::ClaudeRemove(args)).await {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        Route::ClaudeUpdate => {
            let args: ag::ClaudeRemove = try_parse!(structure(body));
            match core.call::<ag::ClaudeAddPreview>(user, Op::ClaudeUpdate(args)).await {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        Route::MarketAdd => {
            let args: ag::MarketAdd = try_parse!(structure(body));
            match core.call::<ag::ClaudeChanged>(user, Op::MarketAdd(args)).await {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        Route::MarketRemove => {
            let args: ag::MarketName = try_parse!(structure(body));
            match core.call::<ag::ClaudeChanged>(user, Op::MarketRemove(args)).await {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        Route::MarketBrowse => {
            let args: ag::MarketName = try_parse!(structure(body));
            match core.call::<ag::MarketView>(user, Op::MarketBrowse(args)).await {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        Route::SshScan => {
            let args: ssh::SshScan = try_parse!(structure(body));
            match core.call::<ssh::SshScanned>(user, Op::SshScan(args)).await {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        Route::SshAdd => {
            let args: ssh::SshAdd = try_parse!(structure(body));
            match core.call::<ssh::SshAdded>(user, Op::SshAdd(args)).await {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        // 貼上的私鑰只在這個請求的記憶體中：不記錄、不回傳
        Route::SshEdit => {
            let args: ssh::SshEdit = try_parse!(structure(body));
            match core.call::<ssh::SshEdited>(user, Op::SshEdit(args)).await {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        Route::SshRemove => write_op!(Op::SshRemove(try_parse!(structure(body)))),
        Route::SshPause => {
            let args: ssh::SshPause = try_parse!(structure(body));
            match core.call::<ssh::SshPaused>(user, Op::SshPause(args)).await {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        // 值只在這個請求的記憶體中：不記錄、不回傳
        Route::EnvSecretsSet => write_op!(Op::EnvSecretsSet(try_parse!(env_secret_set(body)))),
        Route::EnvSecretsUnset => write_op!(Op::EnvSecretsUnset(try_parse!(structure(body)))),
        Route::EnvSecretsPause => write_op!(Op::EnvSecretsPause(try_parse!(structure(body)))),
        Route::EnvSecretFileSet => write_op!(Op::EnvSecretFilesSet(try_parse!(env_secret_file_set(body)))),
        Route::EnvSecretFileUnset => write_op!(Op::EnvSecretFilesUnset(try_parse!(structure(body)))),
        Route::EnvSecretFilesPause => write_op!(Op::EnvSecretFilesPause(try_parse!(structure(body)))),
        Route::EnvSecretFileInspect => {
            view!(FileKeys, Op::EnvSecretFilesInspect(try_parse!(structure(body))))
        }
        Route::McpAdd => write_op!(Op::McpAdd(try_parse!(mcp_add(body)))),
        Route::McpRemove => write_op!(Op::McpRemove(try_parse!(structure(body)))),
        Route::EnvClaudeSave => {
            let args: ag::EnvClaudeSet = try_parse!(structure(body));
            match core.call::<ag::ClaudeSaved>(user, Op::EnvClaudeSet(args)).await {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        Route::EnvClaudeEdit => write_op!(Op::EnvClaudeEdit(try_parse!(structure(body)))),
        Route::EnvClaudeEditStop => write_op!(Op::EnvClaudeEditStop(try_parse!(structure(body)))),
        Route::EnvClaudeReview => write_op!(Op::EnvClaudeReview(try_parse!(structure(body)))),
        Route::EnvComponentsSave => write_op!(Op::EnvComponentsSet(try_parse!(structure(body)))),
        Route::EnvComponentVersions => {
            let args: ag::ComponentVersions = try_parse!(structure(body));
            match core
                .call::<ag::ComponentList>(user, Op::EnvComponentVersions(args))
                .await
            {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        Route::EnvComponentsCheck => {
            let args: ag::ByName = try_parse!(structure(body));
            match core.call::<ag::ComponentList>(user, Op::EnvComponentsCheck(args)).await {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        Route::SystemApply => {
            let args: Empty = try_parse!(structure(body));
            match core
                .call::<uran_web_proto::admin::ApplyResult>(user, Op::SystemApply(args))
                .await
            {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        Route::Forwards => list!(ag::ForwardView, Op::ForwardList(Empty {})),
        Route::ForwardPorts => list!(ag::ListeningPort, Op::ForwardPorts(Empty {})),
        Route::ForwardStart => write_op!(Op::ForwardStart(try_parse!(structure(body)))),
        Route::ForwardDb => write_op!(Op::ForwardDb(try_parse!(structure(body)))),
        Route::FollowDrop => write_op!(Op::FollowDrop(try_parse!(structure(body)))),
        Route::HostPort => write_op!(Op::HostsPort(try_parse!(structure(body)))),
        Route::HostEgress => write_op!(Op::HostsEgress(try_parse!(structure(body)))),
        Route::HostServerStop => write_op!(Op::HostsServerStop(try_parse!(structure(body)))),
        Route::ForwardStop => write_op!(Op::ForwardStop(try_parse!(structure(body)))),
        Route::AuditSummary => {
            let args: Days = try_parse!(query_args(json!({"days": 1}), &[("days", num(q, "days"))]));
            view!(AuditSummary, Op::AuditSummary(args))
        }
        Route::AuditRecords => {
            let args: RecordQuery = try_parse!(query_args(
                json!({"kind": "tools", "days": 1, "q": "", "agent": "", "outcome": "all", "page": 1, "size": 20}),
                &[
                    ("kind", json!(param(q, "kind"))),
                    ("days", num(q, "days")),
                    ("q", json!(param(q, "q"))),
                    ("agent", json!(param(q, "agent"))),
                    ("outcome", json!(param(q, "outcome"))),
                    ("page", num(q, "page")),
                    ("size", num(q, "size")),
                ]
            ));
            view!(RecordPage, Op::AuditRecords(args))
        }
        Route::AuditHost => {
            let args: HostQuery = try_parse!(query_args(
                json!({"days": 1, "q": "", "category": "all", "origin": "all", "event": "", "page": 1, "size": 20}),
                &[
                    ("days", num(q, "days")),
                    ("q", json!(param(q, "q"))),
                    ("category", json!(param(q, "category"))),
                    ("origin", json!(param(q, "origin"))),
                    ("event", json!(param(q, "event"))),
                    ("page", num(q, "page")),
                    ("size", num(q, "size")),
                ]
            ));
            match core.call::<AuditPage>(user, Op::AuditHost(args)).await {
                Ok(p) => json_response(
                    StatusCode::OK,
                    &AuditOut {
                        entries: p.entries,
                        total: p.total,
                    },
                ),
                Err(e) => core_error(e),
            }
        }
        Route::Pending => list!(PendingItem, Op::PendingList(Empty {})),
        Route::Chats => {
            let all = try_parse!(status_all(param(q, "status"), "open"));
            view!(chats::ChatList, Op::ChatsList(ListArgs { all }))
        }
        Route::ChatsEvents => {
            let args: chats::ChatEvents = try_parse!(optional_args(
                json!({"id": "00000000-0000-4000-8000-000000000000", "after": 0}),
                // `0` 是合法的起點 (decimal 不收前導 0)
                &[
                    ("id", json!(param(q, "id"))),
                    (
                        "after",
                        if param(q, "after") == "0" {
                            json!(0)
                        } else {
                            num(q, "after")
                        }
                    ),
                    ("before", num(q, "before")),
                ]
            ));
            view!(chats::ChatEventsPage, Op::ChatsEvents(args))
        }
        Route::GitLabList => {
            let mut good = json!({"kind": "mr"});
            if param(q, "kind") == "issue" {
                good["kind"] = json!("issue");
            }
            let labels: Vec<&str> = param(q, "labels").split(',').filter(|l| !l.is_empty()).collect();
            let args: gl::GitLabList = try_parse!(optional_args(
                good,
                &[
                    ("kind", json!(param(q, "kind"))),
                    ("state", json!(param(q, "state"))),
                    ("project", num(q, "project")),
                    ("q", json!(param(q, "q"))),
                    ("labels", if labels.is_empty() { json!("") } else { json!(labels) }),
                    ("author", json!(param(q, "author"))),
                    ("assignee", json!(param(q, "assignee"))),
                    ("reviewer", json!(param(q, "reviewer"))),
                    ("milestone", json!(param(q, "milestone"))),
                    ("draft", yes_no(param(q, "draft"))),
                    ("target", json!(param(q, "target"))),
                    ("updated", json!(param(q, "updated"))),
                    ("sort", json!(param(q, "sort"))),
                    ("page", num(q, "page")),
                ]
            ));
            try_parse!(args.check());
            view!(gv::ListView, Op::GitLabList(args))
        }
        Route::GitLabItem => {
            let args: gl::GitLabItem = try_parse!(optional_args(
                json!({"kind": "mr", "project": 1, "iid": 1, "section": "overview"}),
                &[
                    ("kind", json!(param(q, "kind"))),
                    ("project", num(q, "project")),
                    ("iid", num(q, "iid")),
                    ("section", json!(param(q, "section"))),
                    ("page", num(q, "page")),
                    ("q", json!(param(q, "q"))),
                ]
            ));
            try_parse!(args.check());
            match args.section {
                gl::Section::Overview => view!(gv::Overview, Op::GitLabItem(args)),
                gl::Section::Commits => view!(gv::CommitsView, Op::GitLabItem(args)),
                gl::Section::Pipelines => view!(gv::PipelinesView, Op::GitLabItem(args)),
                gl::Section::Changes => view!(gv::ChangesView, Op::GitLabItem(args)),
                gl::Section::Uran => view!(gv::UranView, Op::GitLabItem(args)),
                gl::Section::Labels => view!(gv::LabelsView, Op::GitLabItem(args)),
            }
        }
        Route::GitLabMilestones => {
            let args: gl::GitLabMilestones = try_parse!(optional_args(
                json!({"project": 1}),
                &[("project", num(q, "project")), ("q", json!(param(q, "q")))]
            ));
            view!(gv::MilestonesView, Op::GitLabMilestones(args))
        }
        Route::GitLabMine => {
            let args: gl::GitLabMine =
                try_parse!(query_args(json!({"tab": "review"}), &[("tab", json!(param(q, "tab")))]));
            view!(gv::MineView, Op::GitLabMine(args))
        }
        Route::GitLabWatchList => view!(gv::WatchView, Op::GitLabWatchList(Empty {})),
        Route::GitLabWatch => write_op!(Op::GitLabWatch(try_parse!(structure(body)))),
        Route::GitLabSeen => {
            // 開啟紀錄不影響總覽：不清快取
            match core.call_raw(user, Op::GitLabSeen(try_parse!(structure(body)))).await {
                Ok(_) => ok(),
                Err(e) => core_error(e),
            }
        }
        Route::GitLabUpdate => {
            let args: gl::GitLabUpdate = try_parse!(structure(body));
            let r = core.call::<gv::Updated>(user, Op::GitLabUpdate(args)).await;
            app.invalidate_overview(host);
            match r {
                Ok(gv::Updated {
                    key_warning: Some(w), ..
                }) => key_warning(&w),
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        Route::AgentRemoteChat => {
            let args: ag::RemoteChatRead = try_parse!(query_args(
                json!({"name": "x", "id": "00000000-0000-4000-8000-000000000000"}),
                &[("name", json!(param(q, "name"))), ("id", json!(param(q, "id")))]
            ));
            view!(ag::RemoteLog, Op::AgentsRemoteChat(args))
        }
        Route::ChatsDiff => {
            let args: chats::ChatDiff = try_parse!(query_args(
                json!({"id": "00000000-0000-4000-8000-000000000000", "repo": "x"}),
                &[("id", json!(param(q, "id"))), ("repo", json!(param(q, "repo")))]
            ));
            view!(chats::DiffView, Op::ChatsDiff(args))
        }
        Route::ChatsImage => {
            // `0` 是合法的編號與段 (decimal 不收前導 0)
            let args: chats::ChatImageRead = try_parse!(query_args(
                json!({"id": "00000000-0000-4000-8000-000000000000", "seq": 1, "n": 0, "part": 0}),
                &[
                    ("id", json!(param(q, "id"))),
                    ("seq", num(q, "seq")),
                    ("n", index(q, "n")),
                    ("part", index(q, "part"))
                ]
            ));
            view!(chats::ImagePart, Op::ChatsImage(args))
        }
        Route::ChatsFile => {
            let args: chats::ChatFile = try_parse!(query_args(
                json!({"id": "00000000-0000-4000-8000-000000000000", "path": "x"}),
                &[("id", json!(param(q, "id"))), ("path", json!(param(q, "path")))]
            ));
            view!(chats::FileView, Op::ChatsFile(args))
        }
        Route::ChatsFiles => {
            let args: chats::ChatFiles = try_parse!(structure(body));
            let asked = args.paths.len();
            match core.call::<chats::FilesThere>(user, Op::ChatsFiles(args)).await {
                // 每個路徑一個回答，對不上時不猜是哪一個
                Ok(v) if v.there.len() != asked => core_error(CallError::BadReply),
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        Route::ChatsFileOpen => {
            let args: chats::ChatFileOpen = try_parse!(structure(body));
            view!(chats::FileOpened, Op::ChatsFileOpen(args))
        }
        Route::ChatsJobs => {
            let args: chats::ChatById = try_parse!(query_args(
                json!({"id": "00000000-0000-4000-8000-000000000000"}),
                &[("id", json!(param(q, "id")))]
            ));
            view!(chats::ChatJobs, Op::ChatsJobs(args))
        }
        Route::ChatsJobLog => {
            let args: chats::ChatJobRead = try_parse!(query_args(
                json!({"id": "00000000-0000-4000-8000-000000000000", "name": "x", "lines": 1}),
                &[
                    ("id", json!(param(q, "id"))),
                    ("name", json!(param(q, "name"))),
                    ("lines", num(q, "lines"))
                ]
            ));
            view!(chats::ChatJobLog, Op::ChatsJobLog(args))
        }
        Route::ChatsJobStop => write_op!(Op::ChatsJobStop(try_parse!(structure(body)))),
        Route::ChatsBrowser => {
            let args: chats::BrowserRead = try_parse!(optional_args(
                json!({"id": "00000000-0000-4000-8000-000000000000", "after": 1}),
                &[
                    ("id", json!(param(q, "id"))),
                    ("after", num(q, "after")),
                    ("tab", json!(param(q, "tab"))),
                    ("site", json!(param(q, "site")))
                ]
            ));
            view!(chats::BrowserView, Op::ChatsBrowser(args))
        }
        Route::ChatsArtifacts => {
            let args: artifacts::ArtifactQuery = try_parse!(optional_args(
                json!({}),
                &[("id", json!(param(q, "id"))), ("artifact", json!(param(q, "artifact")))]
            ));
            view!(artifacts::ArtifactList, Op::ChatsArtifacts(args))
        }
        Route::ChatsArtifact => {
            let args: artifacts::ArtifactRead = try_parse!(query_args(
                json!({"id": "00000000-0000-4000-8000-000000000000", "version": 1, "part": 0}),
                &[
                    ("id", json!(param(q, "id"))),
                    ("version", num(q, "version")),
                    ("part", index(q, "part"))
                ]
            ));
            view!(artifacts::ArtifactPart, Op::ChatsArtifact(args))
        }
        Route::ChatsArtifactOpen => {
            let args: artifacts::ArtifactOpen = try_parse!(structure(body));
            view!(artifacts::ArtifactOpened, Op::ChatsArtifactOpen(args))
        }
        Route::ChatsThreads => {
            let args: chats::ChatById = try_parse!(query_args(
                json!({"id": "00000000-0000-4000-8000-000000000000"}),
                &[("id", json!(param(q, "id")))]
            ));
            view!(chats::ThreadList, Op::ChatsThreads(args))
        }
        Route::ChatsStart => {
            let args: chats::ChatStart = try_parse!(structure(body));
            let r = core.call::<chats::ChatStarted>(user, Op::ChatsStart(args)).await;
            app.invalidate_overview(host);
            match r {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        Route::ChatsSend => write_op!(Op::ChatsSend(try_parse!(structure(body)))),
        Route::ChatsBrowserGo => write_op!(Op::ChatsBrowserGo(try_parse!(structure(body)))),
        // 讀取，但要在容器內執行，所以是 POST
        Route::ChatsBrowserElements => {
            let args: artifacts::BrowserElements = try_parse!(structure(body));
            view!(artifacts::ElementList, Op::ChatsBrowserElements(args))
        }
        Route::ChatsBrowserHold => write_op!(Op::ChatsBrowserHold(try_parse!(structure(body)))),
        // 不改變總覽，也不記內容
        Route::ChatsBrowserInput => match core
            .call_raw(user, Op::ChatsBrowserInput(try_parse!(structure(body))))
            .await
        {
            Ok(_) => ok(),
            Err(e) => core_error(e),
        },
        Route::ChatsStop => write_op!(Op::ChatsStop(try_parse!(structure(body)))),
        Route::ChatsResumeNow => write_op!(Op::ChatsResumeNow(try_parse!(structure(body)))),
        Route::ChatsResumeCancel => write_op!(Op::ChatsResumeCancel(try_parse!(structure(body)))),
        Route::ChatsUnsend => write_op!(Op::ChatsUnsend(try_parse!(structure(body)))),
        Route::ChatsClose => write_op!(Op::ChatsClose(try_parse!(structure(body)))),
        Route::ChatsReopen => write_op!(Op::ChatsReopen(try_parse!(structure(body)))),
        Route::ChatsRename => write_op!(Op::ChatsRename(try_parse!(structure(body)))),
        Route::ChatsModel => write_op!(Op::ChatsModel(try_parse!(structure(body)))),
        Route::ChatsUnqueue => write_op!(Op::ChatsUnqueue(try_parse!(structure(body)))),
        Route::ChatsUpload => {
            let args: chats::ChatUpload = try_parse!(structure(body));
            view!(chats::ChatUploaded, Op::ChatsUpload(args))
        }
        Route::ChatsUploadRead => {
            let args: chats::ChatUploadRead = try_parse!(query_args(
                json!({"id": "00000000-0000-4000-8000-000000000000", "part": 0}),
                &[("id", json!(param(q, "id"))), ("part", index(q, "part"))]
            ));
            view!(chats::ImagePart, Op::ChatsUploadRead(args))
        }
        Route::ChatsSendNow => write_op!(Op::ChatsSendNow(try_parse!(structure(body)))),
        Route::ChatsCommands => {
            let args: chats::ChatCommands = try_parse!(query_args(
                json!({"agent": "main"}),
                &[("agent", json!(param(q, "agent")))]
            ));
            view!(chats::SlashCommands, Op::ChatsCommands(args))
        }
        Route::ChatsPermit => write_op!(Op::ChatsPermit(try_parse!(structure(body)))),
        Route::Flows => view!(flows::FlowList, Op::FlowsList(Empty {})),
        Route::FlowsGet => {
            let args: flows::FlowById = try_parse!(query_args(json!({"id": 1}), &[("id", num(q, "id"))]));
            view!(flows::FlowView, Op::FlowsGet(args))
        }
        Route::FlowsRun => {
            let args: flows::FlowById = try_parse!(query_args(json!({"id": 1}), &[("id", num(q, "id"))]));
            view!(flows::RunDetail, Op::FlowsRun(args))
        }
        Route::FlowsSave => {
            let args: flows::FlowSave = try_parse!(structure(body));
            view!(flows::FlowSaved, Op::FlowsSave(args))
        }
        Route::FlowsRemove => write_op!(Op::FlowsRemove(try_parse!(structure(body)))),
        Route::FlowsVersions => {
            let args: flows::FlowById = try_parse!(query_args(json!({"id": 1}), &[("id", num(q, "id"))]));
            list!(flows::FlowVersion, Op::FlowsVersions(args))
        }
        Route::FlowsRestore => {
            let args: flows::FlowRestore = try_parse!(structure(body));
            view!(flows::FlowSaved, Op::FlowsRestore(args))
        }
        Route::FlowsStart => {
            let args: flows::FlowStart = try_parse!(structure(body));
            view!(Created, Op::FlowsStart(args))
        }
        Route::FlowsAct => write_op!(Op::FlowsAct(try_parse!(structure(body)))),
        Route::Lobby => {
            let closed = match param(q, "status") {
                "open" => false,
                "closed" => true,
                _ => {
                    return invalid(Invalid {
                        field: "status",
                        reason: "unknown status",
                    });
                }
            };
            let args = lobby::LobbyList { closed };
            view!(lobby::LobbyTopics, Op::LobbyList(args))
        }
        Route::LobbySend => {
            let args: lobby::LobbySend = try_parse!(structure(body));
            view!(lobby::LobbySent, Op::LobbySend(args))
        }
        Route::LobbyAct => write_op!(Op::LobbyAct(try_parse!(structure(body)))),
        Route::Schedules => list!(uran_web_proto::schedules::ScheduleView, Op::SchedulesList(Empty {})),
        Route::SchedulesSave => write_op!(Op::SchedulesSave(try_parse!(structure(body)))),
        Route::SchedulesAct => write_op!(Op::SchedulesAct(try_parse!(structure(body)))),
        Route::Confirmations => list!(
            uran_web_proto::confirmations::ConfirmationView,
            Op::ConfirmationsList(Empty {})
        ),
        Route::Memories => list!(uran_web_proto::backup::MemoryView, Op::MemoriesList(Empty {})),
        Route::MemoriesDecide => write_op!(Op::MemoriesDecide(try_parse!(structure(body)))),
        Route::Restored => list!(uran_web_proto::backup::RestoredView, Op::RestoredList(Empty {})),
        Route::RestoredDecide => write_op!(Op::RestoredDecide(try_parse!(structure(body)))),
        Route::DbPair => view!(uran_web_proto::db::DbPairView, Op::DbPair(Empty {})),
        Route::DbPairAct => write_op!(Op::DbPairAct(try_parse!(structure(body)))),
        Route::ConfirmationsContext | Route::ReviewsContext => {
            let args = try_parse!(query_args(json!({"id": 1}), &[("id", num(q, "id"))]));
            let op = match route {
                Route::ReviewsContext => Op::ReviewsContext(args),
                _ => Op::ConfirmationsContext(args),
            };
            view!(uran_web_proto::confirmations::MomentView, op)
        }
        Route::ConfirmationsAct => write_op!(Op::ConfirmationsAct(try_parse!(structure(body)))),
        Route::ConfirmationsChange => {
            let op = Op::ConfirmationsChange(try_parse!(structure(body)));
            let r = core
                .call::<uran_web_proto::confirmations::ConfirmChanged>(user, op)
                .await;
            app.invalidate_overview(host);
            match r {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        Route::Reviews => list!(uran_web_proto::reviews::ReviewView, Op::ReviewsList(Empty {})),
        Route::ReviewsDecide => {
            let op = Op::ReviewsDecide(try_parse!(structure(body)));
            let r = core.call::<uran_web_proto::reviews::ReviewDecided>(user, op).await;
            app.invalidate_overview(host);
            match r {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => core_error(e),
            }
        }
        Route::ReviewsSubmit => write_op!(Op::ReviewsSubmit(try_parse!(structure(body)))),
        Route::Upstreams => list!(UpstreamView, Op::UpstreamsList(Empty {})),
        // 憑證只在這個請求的記憶體中：不記錄、不回傳 (錯誤訊息也不含值)
        Route::UpstreamsAdd => write_op!(Op::UpstreamsAdd(try_parse!(structure(body)))),
        Route::UpstreamsRemove => write_op!(Op::UpstreamsRemove(try_parse!(structure(body)))),
        Route::UpstreamsOrder => write_op!(Op::UpstreamsOrder(try_parse!(structure(body)))),
        Route::UpstreamsRedirect => write_op!(Op::UpstreamsRedirect(try_parse!(structure(body)))),
        Route::UpstreamsCredential => write_op!(Op::UpstreamsCredential(try_parse!(structure(body)))),
        Route::Permissions => list!(
            uran_web_proto::permissions::PermissionView,
            Op::PermissionsList(Empty {})
        ),
        Route::PermissionsSet => write_op!(Op::PermissionsSet(try_parse!(structure(body)))),
        Route::ToolScan => list!(uran_web_proto::tool_scan::ScanRule, Op::ToolScanList(Empty {})),
        Route::ToolScanSave => write_op!(Op::ToolScanSave(try_parse!(structure(body)))),
        Route::ToolScanRemove => write_op!(Op::ToolScanRemove(try_parse!(structure(body)))),
        Route::ToolScanRelease => write_op!(Op::ToolScanRelease(try_parse!(structure(body)))),
        Route::ToolScanTry => view!(
            uran_web_proto::tool_scan::ScanTried,
            Op::ToolScanTry(try_parse!(structure(body)))
        ),
        Route::ReposRemove => write_op!(Op::ReposRemove(try_parse!(structure(body)))),
        Route::MirrorsDelete => write_op!(Op::MirrorsDelete(try_parse!(structure(body)))),
        Route::CleanupRun => write_op!(Op::CleanupRun(try_parse!(structure(body)))),
        Route::Migrations => list!(MigrationView, Op::MigrationsList(Empty {})),
        Route::MigrationsApply => write_op!(Op::MigrationsApply(try_parse!(structure(body)))),
        Route::Quota => view!(QuotaView, Op::QuotaGet(Empty {})),
        Route::Dashboard => {
            let args: DashboardArgs = try_parse!(typed(json!({"range": param(q, "range")}), "range"));
            view!(DashboardView, Op::DashboardGet(args))
        }
        Route::Usage => {
            let args: UsageArgs = try_parse!(query_args(
                json!({"range": "5h", "agent": "", "tool": ""}),
                &[
                    ("range", json!(param(q, "range"))),
                    ("agent", json!(param(q, "agent"))),
                    ("tool", json!(param(q, "tool")))
                ]
            ));
            view!(UsageStatsView, Op::UsageGet(args))
        }
        Route::UsageSession => {
            let args: UsageSessionArgs = try_parse!(typed(
                json!({"agent": param(q, "agent"), "session": param(q, "session")}),
                "session"
            ));
            view!(UsageSessionView, Op::UsageSession(args))
        }
        Route::DecoyAck => write_op!(Op::DecoyAck(try_parse!(structure(body)))),
        Route::Logs => {
            let args: LogQuery = try_parse!(query_args(
                json!({"service": "egress", "lines": 100}),
                &[("service", json!(param(q, "service"))), ("lines", num(q, "lines"))]
            ));
            view!(LogView, Op::LogsGet(args))
        }
        Route::Learn => view!(LearnView, Op::LearnStatus(Empty {})),
        Route::LearnStart => {
            let raw: RawMinutes = try_parse!(structure(body));
            let args: LearnStart = try_parse!(typed(json!({"minutes": raw.minutes}), "minutes"));
            write_op!(Op::LearnStart(args))
        }
        Route::LearnStop => {
            try_parse!(empty_body(body));
            write_op!(Op::LearnStop(Empty {}))
        }
        Route::LearnReview => view!(LearnReview, Op::LearnReview(Empty {})),
        Route::LearnApply => {
            let raw: RawPackages = try_parse!(structure(body));
            let _: LearnApply = try_parse!(typed(json!({"packages": raw.packages}), "packages"));
            // `serde_json::Value` 的物件會默默接受重複的 key：以 proto 的嚴格解析為準
            let args: LearnApply = try_parse!(structure(body));
            write_op!(Op::LearnApply(args))
        }
        Route::Sessions => {
            let now = SystemTime::now();
            let wall = now.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
            let ms = |ago: Duration| wall.saturating_sub(ago).as_millis() as u64;
            let list: Vec<SessionItem> = app
                .sessions(cfg)
                .list(&a.id, cfg.credentials, now)
                .into_iter()
                .map(|(current, created, last)| SessionItem {
                    current,
                    created_ms: ms(created),
                    last_ms: ms(last),
                })
                .collect();
            json_response(StatusCode::OK, &list)
        }
        Route::SessionsRevoke => {
            try_parse!(empty_body(body));
            let (n, ended) = {
                let mut s = app.sessions(cfg);
                let n = s.revoke_others(&a.id, cfg.credentials, SystemTime::now());
                (n, s.take_ended())
            };
            // 已結束的 (idle、expired) 另記；沒有其他有效 session 時不記 others (沒有 session 結束)
            notify_logouts(app, user, ended);
            if let Ok(count) = u16::try_from(n.clamp(1, 64))
                && n > 0
            {
                notify(
                    app,
                    user,
                    Op::SessionLogout(SessionLogout {
                        reason: LogoutReason::Others,
                        count,
                    }),
                );
            }
            json_response(StatusCode::OK, &RevokedOut { revoked: n as u64 })
        }
        Route::Login | Route::CspReport | Route::Asset | Route::Index | Route::Stream => {
            error(StatusCode::NOT_FOUND, "not found")
        }
    }
}

/// 從 0 開始的編號：`0` 或 [`num`]
fn index(q: &Params, key: &str) -> serde_json::Value {
    if param(q, key) == "0" { json!(0) } else { num(q, key) }
}

/// 查詢字串的數字：十進位 (無前導 0) 才轉成數字，否則保留原字串 (型別檢查會指出這一欄)
fn num(q: &Params, key: &str) -> serde_json::Value {
    let v = param(q, key);
    checks::decimal(v).map_or_else(|| json!(v), |n| json!(n))
}

/// 查詢字串 → proto 的型別。逐欄放進一組一定合格的值，以指出不合格的欄位；最後整組再解析一次
fn query_args<T: serde::de::DeserializeOwned>(
    good: serde_json::Value,
    actual: &[(&'static str, serde_json::Value)],
) -> Result<T, Invalid> {
    let mut all = good;
    for (k, v) in actual {
        let mut probe = all.clone();
        probe[*k] = v.clone();
        if serde_json::from_value::<T>(probe).is_err() {
            return Err(Invalid {
                field: k,
                reason: "invalid value",
            });
        }
    }
    for (k, v) in actual {
        all[*k] = v.clone();
    }
    serde_json::from_value(all).map_err(|_| Invalid {
        field: "query",
        reason: "invalid combination",
    })
}

/// 選填的查詢參數 → proto 的型別：空的不放；其餘同 [`query_args`]
fn optional_args<T: serde::de::DeserializeOwned>(
    good: serde_json::Value,
    actual: &[(&'static str, serde_json::Value)],
) -> Result<T, Invalid> {
    let given: Vec<(&'static str, serde_json::Value)> =
        actual.iter().filter(|(_, v)| *v != json!("")).cloned().collect();
    // 必填的欄位 (基準值有的) 空著時算缺少
    if let Some((k, _)) = actual.iter().find(|(k, v)| *v == json!("") && good.get(*k).is_some()) {
        return Err(Invalid {
            field: k,
            reason: "missing value",
        });
    }
    query_args(good, &given)
}

/// `true`、`false` → JSON 的布林值；其他原樣留著，由 proto 拒絕
fn yes_no(v: &str) -> serde_json::Value {
    match v {
        "true" => json!(true),
        "false" => json!(false),
        v => json!(v),
    }
}

/// `status=<open|pending>` 或 `all`
fn status_all(v: &str, open: &str) -> Result<bool, Invalid> {
    match v {
        "all" => Ok(true),
        v if v == open => Ok(false),
        _ => Err(Invalid {
            field: "status",
            reason: "unknown status",
        }),
    }
}

fn audit_args(q: &Params) -> Result<AuditQuery, Invalid> {
    let get = |k| param(q, k);
    // 欄位的規則一律由 proto 的型別檢查 (與 core 相同)；逐欄嘗試以回報不合格的欄位名稱
    let num = |field: &'static str| {
        checks::decimal(get(field)).ok_or(Invalid {
            field,
            reason: "must be a positive integer",
        })
    };
    let (days, page, size) = (num("days")?, num("page")?, num("size")?);
    let bad = |field| Invalid {
        field,
        reason: "invalid value",
    };
    serde_json::from_value::<AuditSource>(json!(get("source"))).map_err(|_| bad("source"))?;
    Query::parse(get("q"))?;
    let build = |days: u64, page: u64, size: u64| {
        serde_json::from_value::<AuditQuery>(
            json!({"source": get("source"), "days": days, "q": get("q"), "page": page, "size": size}),
        )
    };
    // 其他欄位用一定合格的值，只看目前這一欄
    let ok_size = u64::from(AUDIT_PAGE_SIZES[0]);
    build(days, 1, ok_size).map_err(|_| bad("days"))?;
    build(days, page, ok_size).map_err(|_| bad("page"))?;
    build(days, page, size).map_err(|_| bad("size"))
}

// ---- 請求 body：先以原始型別檢查結構 (未知欄位、重複的 key、型別)，再逐欄交給 proto 的型別驗證，
//      讓 400 能回報不合格的欄位名稱 (規則本身全部在 proto) ----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLogin {
    user: String,
    password: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDecide {
    #[serde(default)]
    text: Option<serde_json::Value>,
    /// 內容含 key 形狀時的確認
    #[serde(default)]
    confirm: Option<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDraftDelete {
    draft_id: Id,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDraftPublish {
    draft_ids: DraftIds,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTask {
    title: String,
    body: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNetworkAllow {
    domain: String,
    include_subdomains: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNetworkRemove {
    domain: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPackage {
    ecosystem: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSecret {
    name: String,
    value: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMinutes {
    minutes: serde_json::Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPackages {
    packages: Vec<serde_json::Value>,
}

/// GET /api/sessions 的一筆 (不含 session id 與 token)
#[derive(Serialize)]
struct SessionItem {
    current: bool,
    created_ms: u64,
    last_ms: u64,
}

#[derive(Serialize)]
struct RevokedOut {
    revoked: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawKey {
    key: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfigSet {
    changes: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawChange {
    key: String,
    value: serde_json::Value,
}

/// 格式不符時另外檢查名稱，說明系統保留的名稱；接受與否仍以嚴格解析為準。錯誤不含輸入的內容
fn env_secret_set(body: &[u8]) -> Result<EnvSecretSet, Invalid> {
    named(body, check_name)
}

/// 同 [`env_secret_set`]
fn env_secret_file_set(body: &[u8]) -> Result<SecretFileSet, Invalid> {
    named(body, env_secret_files::check_name)
}

fn named<T: serde::de::DeserializeOwned>(
    body: &[u8],
    check: fn(&str) -> Result<(), &'static str>,
) -> Result<T, Invalid> {
    #[derive(Deserialize)]
    struct Named {
        name: String,
    }
    structure(body).map_err(|e| {
        let name = structure::<Named>(body).ok();
        match name.map(|n| check(&n.name)) {
            Some(Err(reason)) => Invalid { field: "name", reason },
            _ => e,
        }
    })
}

/// 格式不符時指出是哪一欄 (名稱、網址) 與原因；接受與否仍以嚴格解析為準。錯誤不含輸入的內容
fn mcp_add(body: &[u8]) -> Result<McpAdd, Invalid> {
    #[derive(Deserialize)]
    struct Fields {
        name: String,
        url: String,
    }
    structure(body).map_err(|e| {
        let Ok(f) = structure::<Fields>(body) else { return e };
        let bad = |field, reason| Invalid { field, reason };
        match (mcp_servers::check_name(&f.name), mcp_servers::parse_url(&f.url)) {
            (Err(why), _) => bad("name", why),
            (_, Err(why)) => bad("url", why),
            _ => e,
        }
    })
}

/// `{"changes":[{"key","value"}]}`：先逐欄交給 proto 找出錯的欄位 (鍵 → `key`、值 → `value`)，
/// 最後整個 body 再以 proto 的 [`ConfigSet`] 嚴格解析一次
fn config_set(body: &[u8]) -> Result<ConfigSet, Invalid> {
    let raw: RawConfigSet = structure(body)?;
    let mut changes = Vec::with_capacity(raw.changes.len());
    for c in raw.changes {
        // 每一筆都必須是物件 (serde 的 struct 也接受陣列)
        if !c.is_object() {
            return Err(Invalid {
                field: "",
                reason: "fields or types do not match",
            });
        }
        let c: RawChange = serde_json::from_value(c).map_err(|_| Invalid {
            field: "",
            reason: "fields or types do not match",
        })?;
        let key = SettingKey::parse(&c.key)?;
        let value: Option<SettingValue> = typed(c.value, "value")?;
        changes.push(Change::new(key, value)?);
    }
    ConfigSet::new(changes)?;
    // 上面只為了指出哪個欄位錯；以 proto 的嚴格解析為準
    // (`serde_json::Value` 的物件會默默接受重複的 key，`Change` 的解析不會)
    structure(body)
}

/// 結構已確認的值交給 proto 的型別；失敗時歸到 `field`
fn typed<T: serde::de::DeserializeOwned>(v: serde_json::Value, field: &'static str) -> Result<T, Invalid> {
    serde_json::from_value(v).map_err(|_| Invalid {
        field,
        reason: "invalid value",
    })
}

async fn login(app: &App, cfg: &Config, headers: &axum::http::HeaderMap, body: &[u8]) -> Response<Body> {
    let raw: RawLogin = match structure(body) {
        Ok(c) => c,
        Err(e) => return invalid(e),
    };
    let (user, password) = match (Username::parse(&raw.user), Password::parse(&raw.password)) {
        (Ok(u), Ok(p)) => (u, p),
        (Err(e), _) | (_, Err(e)) => return invalid(e),
    };
    let name = user.as_str().to_string();
    // 一次只驗證一個；取得後再檢查退避 (同時送出的請求不能繞過計數)
    let Ok(_permit) = app.login.acquire().await else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
    };
    if let Some(wait) = lock(&app.backoff).retry_after(&name, Instant::now()) {
        let mut res = error(
            StatusCode::TOO_MANY_REQUESTS,
            "too many failed attempts; try again later",
        );
        let secs = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
        if let Ok(v) = HeaderValue::from_str(&secs.to_string()) {
            res.headers_mut().insert(header::RETRY_AFTER, v);
        }
        return res;
    }
    // 帳號以常數時間比較；帳號錯誤時仍計算 argon2 (時間不洩漏帳號是否存在)
    let user_ok = checks::ct_eq(name.as_bytes(), cfg.user.as_str().as_bytes());
    let hash = cfg.password_hash.clone();
    let pw_ok = tokio::task::spawn_blocking(move || {
        Argon2::default()
            .verify_password(password.expose().as_bytes(), hash.as_str())
            .is_ok()
    })
    .await
    .unwrap_or(false);
    let now = Instant::now();
    if !(user_ok && pw_ok) {
        let mut b = lock(&app.backoff);
        b.fail(&name, now);
        let failures = u16::try_from(b.failures(&name)).unwrap_or(u16::MAX).clamp(1, 10000);
        drop(b);
        // core 寫主機稽核 (不等回覆：core 斷線時登入流程照常)
        let (core, actor) = (app.core.clone(), cfg.user.clone());
        tokio::spawn(async move {
            let op = Op::LoginFailed(uran_web_proto::wire::LoginFailed { user, failures });
            if let Err(e) = core.call_raw(&actor, op).await {
                eprintln!("titania: login failure was not audited by core: {e:?}");
            }
        });
        return error(StatusCode::UNAUTHORIZED, "incorrect user or password");
    }
    lock(&app.backoff).succeed(&name);
    let mut s = app.sessions(cfg);
    // 換新 session (不沿用請求帶來的 id：防 session fixation)；換掉、清掉的 session 寫登出稽核
    let wall = SystemTime::now();
    if let Some(old) = s.id_from(headers) {
        s.replace(&old, cfg.credentials, wall);
    }
    let (id, csrf) = s.create(cfg.user.clone(), cfg.credentials, wall);
    notify_logouts(app, &cfg.user, s.take_ended());
    notify(app, &cfg.user, Op::SessionLogin(Empty {}));
    let mut res = json_response(StatusCode::OK, &LoginOut { csrf: &csrf });
    if let Ok(v) = HeaderValue::from_str(&s.set_cookie(&id)) {
        res.headers_mut().insert(header::SET_COOKIE, v);
    }
    res
}

async fn overview(app: &App, host: Option<&Name>, user: &Username) -> Response<Body> {
    let slot = app.overview_slot(host);
    let cached = || {
        lock(&slot.cache)
            .data
            .as_ref()
            .filter(|(at, _)| at.elapsed() < OVERVIEW_TTL)
            .map(|(_, v)| json_response(StatusCode::OK, v))
    };
    if let Some(res) = cached() {
        return res;
    }
    let asked = Instant::now();
    let _reading = slot.read.lock().await;
    if let Some(res) = cached() {
        return res;
    }
    let generation = {
        let c = lock(&slot.cache);
        if let Some((at, e)) = &c.failed
            && *at >= asked
        {
            return core_error(e.clone());
        }
        c.generation
    };
    let core = app.core.on(host);
    let audit = AuditQuery {
        source: AuditSource::Host,
        days: 1,
        q: match Query::parse("") {
            Ok(q) => q,
            Err(e) => return invalid(e),
        },
        page: 1,
        // 只取前 OVERVIEW_AUDIT 筆：最小的一頁就夠
        size: AUDIT_PAGE_SIZES[0],
        // 每次查看都記 `web_view`：不排除時總覽只剩查看
        exclude_views: true,
    };
    let (status, approvals, agents, audit) = tokio::join!(
        core.call::<StatusView>(user, Op::Status(Empty {})),
        core.call::<Vec<ApprovalView>>(user, Op::ApprovalsList(ListArgs { all: false })),
        core.call::<Vec<AgentView>>(user, Op::AgentsList(Empty {})),
        core.call::<AuditPage>(user, Op::AuditQuery(audit)),
    );
    let v = match (status, approvals, agents, audit) {
        (Ok(status), Ok(approvals), Ok(agents), Ok(mut audit)) => {
            audit.entries.truncate(OVERVIEW_AUDIT);
            Overview {
                status,
                approvals,
                agents,
                events: audit.entries,
            }
        }
        (Err(e), ..) | (_, Err(e), ..) | (_, _, Err(e), _) | (.., Err(e)) => {
            lock(&slot.cache).failed = Some((Instant::now(), e.clone()));
            return core_error(e);
        }
    };
    let mut c = lock(&slot.cache);
    if c.generation == generation {
        c.data = Some((Instant::now(), v.clone()));
    }
    drop(c);
    json_response(StatusCode::OK, &v)
}

/// Reporting API (`application/reports+json`) 的 body：取出 `csp-violation` 的 `effectiveDirective`
pub fn csp_directives(body: &[u8]) -> Result<Vec<String>, Invalid> {
    let bad = |reason| Invalid { field: "body", reason };
    if std::str::from_utf8(body).is_err() || pjson::depth_exceeds(body, pjson::MAX_DEPTH) {
        return Err(bad("invalid report"));
    }
    let v: serde_json::Value = serde_json::from_slice(body).map_err(|_| bad("invalid report"))?;
    let reports = v.as_array().ok_or(bad("must be an array of reports"))?;
    let mut out: Vec<String> = Vec::new();
    for r in reports {
        if r.get("type").and_then(|t| t.as_str()) != Some("csp-violation") {
            continue;
        }
        let Some(d) = r.pointer("/body/effectiveDirective").and_then(|d| d.as_str()) else {
            continue;
        };
        if d.is_empty() || d.len() > 64 || !d.bytes().all(|b| b.is_ascii_lowercase() || b == b'-') {
            return Err(Invalid {
                field: "effectiveDirective",
                reason: "invalid directive",
            });
        }
        if !out.iter().any(|x| x == d) {
            out.push(d.to_string());
        }
    }
    Ok(out)
}

async fn csp_report(app: &App, cfg: &Config, body: &[u8]) -> Response<Body> {
    let directives = match csp_directives(body) {
        Ok(d) => d,
        Err(e) => return invalid(e),
    };
    for d in directives {
        {
            let mut w = lock(&app.csp);
            let now = Instant::now();
            if now.duration_since(w.0) >= Duration::from_secs(60) {
                *w = (now, 0);
            }
            if w.1 >= CSP_PER_MINUTE {
                return error(StatusCode::TOO_MANY_REQUESTS, "too many reports");
            }
            w.1 += 1;
        }
        // 型別的規則 (proto) 再檢查一次
        let report = match serde_json::from_value(json!({ "directive": d })) {
            Ok(r) => r,
            Err(_) => {
                return invalid(Invalid {
                    field: "effectiveDirective",
                    reason: "invalid directive",
                });
            }
        };
        if let Err(e) = app.core.call_raw(&cfg.user, Op::CspReport(report)).await {
            return core_error(e);
        }
    }
    ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_messages_are_bounded_and_visible() {
        assert_eq!(core_message("not queued"), "not queued");
        assert_eq!(core_message("a\u{1b}[31mb\u{202e}c\nd"), "a\u{FFFD}[31mb\u{FFFD}c d");
        assert_eq!(core_message(&"字".repeat(1000)).chars().count(), MAX_ERROR);
    }

    #[test]
    fn rejected_messages_hint_at_an_old_core() {
        assert_eq!(rejected_message("not queued"), "not queued");
        assert_eq!(
            rejected_message("unknown field `exclude_views`, expected one of `source`"),
            "unknown field `exclude_views`, expected one of `source`; if uran was just updated, run uran start"
        );
        // 提示附在限制長度、換掉隱藏字元之後
        let long = format!("unknown field \u{202e}{}", "x".repeat(1000));
        let m = rejected_message(&long);
        assert!(m.ends_with("; if uran was just updated, run uran start"));
        assert!(!m.contains('\u{202e}'));
    }

    #[test]
    fn csp_reports() {
        let body = br#"[{"type":"csp-violation","age":1,"url":"https://localhost:1781/","user_agent":"x",
            "body":{"effectiveDirective":"script-src-elem","blockedURL":"inline","disposition":"enforce"}},
            {"type":"csp-violation","body":{"effectiveDirective":"script-src-elem"}},
            {"type":"deprecation","body":{"id":"x"}}]"#;
        assert_eq!(csp_directives(body).unwrap(), ["script-src-elem"]);
        assert!(csp_directives(b"[]").unwrap().is_empty());
        for bad in [
            &br#"{"type":"csp-violation"}"#[..],
            br#"[{"type":"csp-violation","body":{"effectiveDirective":"Script-Src"}}]"#,
            br#"[{"type":"csp-violation","body":{"effectiveDirective":"a b"}}]"#,
            br#"[{"type":"csp-violation","body":{"effectiveDirective":""}}]"#,
            br#"[[[[[[[[[[1]]]]]]]]]]"#,
            b"\xff",
            b"not json",
        ] {
            assert!(csp_directives(bad).is_err(), "{}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn audit_arguments() {
        let sized = |s: &str, d: &str, qq: &str, p: &str, z: &str| {
            let q: Params = [("source", s), ("days", d), ("q", qq), ("page", p), ("size", z)]
                .into_iter()
                .map(|(k, v)| (k, v.to_string()))
                .collect();
            audit_args(&q)
        };
        let args = |s: &str, d: &str, qq: &str, p: &str| sized(s, d, qq, p, "50");
        let a = args("tasks", "90", "部署", "1000").unwrap();
        assert_eq!((a.days, a.page, a.q.as_str()), (90, 1000, "部署"));
        assert_eq!(a.source, AuditSource::Tasks);
        assert_eq!(args("egress", "1", "", "1").unwrap_err().field, "source");
        assert_eq!(args("Host", "1", "", "1").unwrap_err().field, "source");
        assert_eq!(args("host", "0", "", "1").unwrap_err().field, "days");
        assert_eq!(args("host", "91", "", "1").unwrap_err().field, "days");
        assert_eq!(args("host", "1", "", "1001").unwrap_err().field, "page");
        assert_eq!(args("host", "01", "", "1").unwrap_err().field, "days");
        assert_eq!(args("host", "1", "a\u{202e}b", "1").unwrap_err().field, "q");
        assert_eq!(args("host", "1", &"a".repeat(101), "1").unwrap_err().field, "q");
        assert!(args("host", "1", &"字".repeat(100), "1").is_ok());
        // 每頁筆數：只接受 20、50、100
        for z in ["20", "50", "100"] {
            assert_eq!(sized("host", "1", "", "2", z).unwrap().size.to_string(), z);
        }
        for z in [
            "0",
            "19",
            "21",
            "49",
            "51",
            "101",
            "1000",
            "050",
            "+50",
            "50.0",
            "5e1",
            "-50",
            " 50",
            "\"50\"",
            "",
            "100000000000000000",
        ] {
            assert_eq!(sized("host", "1", "", "1", z).unwrap_err().field, "size", "{z:?}");
        }
        // 其他欄位不合格時回報那一欄 (不被 size 蓋過)
        assert_eq!(sized("host", "1", "", "1001", "19").unwrap_err().field, "page");
        assert_eq!(sized("host", "0", "", "1", "19").unwrap_err().field, "days");
    }

    /// 繞過：編碼變形、參數順序、大小寫不同的編碼都得到同一個合併 key；值中的 `&`、`=` 不會偽造參數
    #[test]
    fn view_keys_are_canonical() {
        let keys: &[&'static str] = &["kind", "days", "q"];
        let parse = |raw: &str| checks::query(Some(raw), keys).unwrap();
        let a = canonical_query(keys, &parse("kind=tools&days=7&q=ab"));
        for same in [
            "days=7&kind=tools&q=ab",
            "%6Bind=tools&days=7&q=ab",
            "kind=%74ools&days=7&q=%61b",
            "kind=%74ools&days=7&q=%61%62",
            "q=ab&days=7&kind=tools",
        ] {
            assert_eq!(canonical_query(keys, &parse(same)), a, "{same}");
        }
        assert_eq!(a, "kind=tools&days=7&q=ab");
        assert_eq!(
            canonical_query(keys, &parse("kind=tools&days=7&q=a%26days%3D1%20%25")),
            "kind=tools&days=7&q=a%26days%3D1%20%25"
        );
        assert_eq!(
            canonical_query(keys, &parse("kind=tools&days=7&q=%E9%83%A8")),
            "kind=tools&days=7&q=%E9%83%A8"
        );
        // 截斷不切斷 %XX
        assert_eq!(cut_query("ab%E9%83", 4), "ab");
        assert_eq!(cut_query("ab%E9%83", 3), "ab");
        assert_eq!(cut_query("ab%E9%83", 5), "ab%E9");
        assert_eq!(cut_query("abc", 512), "abc");
    }

    #[test]
    fn status_values() {
        assert_eq!(status_all("all", "open"), Ok(true));
        assert_eq!(status_all("open", "open"), Ok(false));
        assert!(status_all("pending", "open").is_err());
        assert!(status_all("OPEN", "open").is_err());
        assert!(status_all("", "open").is_err());
    }
}
