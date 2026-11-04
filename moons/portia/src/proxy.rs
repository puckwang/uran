//! 共通轉發流程：路由 → Adapter 解析 → 白名單決策 → 上游請求 → 網址改寫或串流 → 稽核。

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::header::{
    ACCEPT, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE, ETAG, HOST, IF_MODIFIED_SINCE,
    IF_NONE_MATCH, LAST_MODIFIED, LOCATION, USER_AGENT,
};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, request::Parts};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use bytes::Bytes;
use futures_util::Stream;
use sha2::{Digest, Sha256};
use url::Url;

use crate::adapters::{Adapter, Ecosystem, Hosts, Kind, npm::Npm, nuget::Nuget, pypi::Pypi};
use crate::audit::{Audit, Event};
use crate::config::{Config, EcoConfig};
use crate::policy::{Decision, Mode, Policy};

/// 上游連線逾時
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// 上游兩次讀取之間的最長等待；不設總逾時，以免大檔下載被切斷
const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// metadata 需整份讀入改寫，設上限防止記憶體耗盡
const MAX_METADATA_BYTES: usize = 64 * 1024 * 1024;
/// 同時讀入記憶體的 metadata 數量上限；最壞情況約 32 × 64 MB
const MAX_CONCURRENT_METADATA: usize = 32;

/// 轉發給上游的請求 header
static FORWARD_REQUEST: [axum::http::HeaderName; 4] = [ACCEPT, USER_AGENT, IF_NONE_MATCH, IF_MODIFIED_SINCE];
/// 回給客戶端的上游 header
static FORWARD_RESPONSE: [axum::http::HeaderName; 5] =
    [CONTENT_TYPE, CACHE_CONTROL, ETAG, LAST_MODIFIED, CONTENT_DISPOSITION];

struct Entry {
    adapter: Box<dyn Adapter>,
    hosts: Hosts,
    policy: Policy,
    /// (上游前綴, `/{eco}/` 之後的路徑)，長的在前
    rewrites: Vec<(String, String)>,
}

pub struct AppState {
    entries: Vec<Entry>,
    client: reqwest::Client,
    audit: Audit,
    metadata_slots: tokio::sync::Semaphore,
    public_url: Option<String>,
    trust_forwarded: bool,
}

impl AppState {
    /// 依設定建立各生態系的 adapter 與 HTTP client。設定不合法時回傳錯誤訊息。
    pub fn new(cfg: &Config, audit: Audit) -> Result<Self, String> {
        let enforcing = [&cfg.npm, &cfg.nuget, &cfg.pypi]
            .iter()
            .any(|c| c.enabled && c.mode == Mode::Enforce);
        if cfg.server.public_url.is_none() {
            // 未設定時，改寫網址取自客戶端送來的 Host header，可被偽造
            if enforcing {
                return Err("server.public_url is required when any ecosystem uses mode = \"enforce\"".into());
            }
            tracing::warn!("server.public_url is not set; rewritten URLs follow the client's Host header");
        }

        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(READ_TIMEOUT)
            .build()
            .map_err(|e| format!("cannot build http client: {e}"))?;

        let mut entries = Vec::new();
        for (eco, c) in [
            (Ecosystem::Npm, &cfg.npm),
            (Ecosystem::Nuget, &cfg.nuget),
            (Ecosystem::Pypi, &cfg.pypi),
        ] {
            if c.enabled {
                entries.push(Entry::new(eco, c, cfg.learn.until_unix)?);
            }
        }

        Ok(Self {
            entries,
            client,
            audit,
            metadata_slots: metadata_slots(),
            public_url: cfg
                .server
                .public_url
                .as_deref()
                .map(|u| u.trim_end_matches('/').to_string()),
            trust_forwarded: cfg.server.trust_forwarded,
        })
    }

    fn entry(&self, eco: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.adapter.ecosystem().as_str() == eco)
    }

    /// 客戶端看到的對外網址 (無結尾 `/`)
    fn public_base(&self, headers: &HeaderMap) -> String {
        if let Some(url) = &self.public_url {
            return url.clone();
        }
        let get = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
        let (proto, host) = if self.trust_forwarded {
            (
                get("x-forwarded-proto"),
                get("x-forwarded-host").or_else(|| get(HOST.as_str())),
            )
        } else {
            (None, get(HOST.as_str()))
        };
        format!("{}://{}", proto.unwrap_or("http"), host.unwrap_or("localhost"))
    }

    /// 以請求的基本資訊建立稽核紀錄。
    fn event(&self, parts: &Parts) -> Event {
        let user_agent = parts
            .headers
            .get(USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let path = parts.uri.path_and_query().map_or("/", |p| p.as_str());
        Event::new(
            request_id(),
            self.client_ip(parts),
            user_agent,
            parts.method.as_str(),
            path,
        )
    }

    fn client_ip(&self, parts: &Parts) -> String {
        if self.trust_forwarded
            && let Some(ip) = parts
                .headers
                .get("x-forwarded-for")
                .and_then(|v| v.to_str().ok())
                // 最後一個值才是 reverse proxy 附加的；前面的值客戶端可自行偽造
                .and_then(|v| v.rsplit(',').next())
                .map(str::trim)
                .filter(|ip| !ip.is_empty())
        {
            return ip.to_string();
        }
        parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0)
            .or_else(|| {
                parts
                    .extensions
                    .get::<ConnectInfo<crate::tls::TlsPeer>>()
                    .map(|c| c.0.0)
            })
            .map(|a| a.ip().to_string())
            .unwrap_or_else(|| "unknown".into())
    }
}

impl Entry {
    fn new(eco: Ecosystem, c: &EcoConfig, learn_until: Option<u64>) -> Result<Self, String> {
        let upstream = c.upstream.as_deref();
        let adapter: Box<dyn Adapter> = match eco {
            Ecosystem::Npm => Box::new(Npm::new(upstream)?),
            Ecosystem::Nuget => Box::new(Nuget::new(upstream)?),
            Ecosystem::Pypi => Box::new(Pypi::new(upstream)?),
        };
        let hosts = Hosts::parse(&c.hosts.clone().unwrap_or_else(|| adapter.default_hosts()))?;
        let policy =
            Policy::new(c.mode, c.allow.iter().map(|p| adapter.normalize(p)).collect()).with_learn_until(learn_until);
        let mut rewrites = adapter.rewrites();
        rewrites.extend(hosts.rewrites());
        rewrites.sort_by_key(|(from, _)| std::cmp::Reverse(from.len()));
        Ok(Self {
            adapter,
            hosts,
            policy,
            rewrites,
        })
    }
}

/// 建立路由：`/healthz` 與 `/{eco}/...` 的 proxy。
pub fn app(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/{eco}/{*rest}", any(proxy))
        .with_state(Arc::new(state))
}

/// 稽核紀錄無法完整寫入時回 503，交給容器平台處理。
async fn healthz(State(st): State<Arc<AppState>>) -> (StatusCode, &'static str) {
    if st.audit.is_healthy() {
        (StatusCode::OK, "ok")
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, "audit-degraded")
    }
}

/// 轉發流程：准入 → 請求上游 → 回應。每條路徑都會留下一筆稽核紀錄。
async fn proxy(State(st): State<Arc<AppState>>, req: Request) -> Response {
    let (parts, _) = req.into_parts();
    let mut ev = st.event(&parts);
    let (entry, url) = match admit(&st, &parts, &mut ev) {
        Ok(admitted) => admitted,
        Err((status, reason)) => return deny(&st.audit, ev, status, reason),
    };

    let mut req = st.client.request(parts.method.clone(), url.clone());
    for name in &FORWARD_REQUEST {
        if let Some(v) = parts.headers.get(name) {
            req = req.header(name, v.clone());
        }
    }
    match req.send().await {
        Ok(resp) => respond(&st, entry, &parts, &url, resp, ev).await,
        Err(e) => {
            tracing::warn!(%url, "upstream request failed: {e}");
            finish(&st.audit, ev, StatusCode::BAD_GATEWAY, "upstream-unreachable")
        }
    }
}

/// 選 adapter、解析上游網址、辨識套件並比對白名單；拒絕時回傳狀態碼與原因。
fn admit<'a>(st: &'a AppState, parts: &Parts, ev: &mut Event) -> Result<(&'a Entry, Url), (StatusCode, &'static str)> {
    // 用原始未解碼的路徑，保留 npm scoped 套件的 %2f
    let path = parts.uri.path().trim_start_matches('/');
    let (eco, rest) = path.split_once('/').unwrap_or((path, ""));
    let entry = st.entry(eco).ok_or((StatusCode::NOT_FOUND, "unknown-ecosystem"))?;
    ev.ecosystem = Some(entry.adapter.ecosystem().as_str());

    if parts.method != Method::GET && parts.method != Method::HEAD {
        return Err((StatusCode::METHOD_NOT_ALLOWED, "method-not-allowed"));
    }
    // enforce 模式須保證每次下載都有紀錄；稽核失效時拒絕 (fail closed)
    if entry.policy.mode() == Mode::Enforce && !st.audit.is_healthy() {
        return Err((StatusCode::SERVICE_UNAVAILABLE, "audit-unavailable"));
    }

    let upstream = match rest.strip_prefix("~/") {
        Some(r) => entry.hosts.resolve(r),
        None => entry.adapter.upstream_url(rest),
    };
    let mut url = upstream.ok_or((StatusCode::NOT_FOUND, "no-upstream-route"))?;
    let target = entry.adapter.classify(&url);
    // 套件檔不需要 query；保留 query 可能讓上游回傳不同物件，例如 S3 的 versionId
    if target.kind != Kind::Download {
        url.set_query(parts.uri.query());
    }

    let package = target.package.as_deref().map(|p| entry.adapter.normalize(p));
    let is_index = package.is_none() && entry.adapter.is_index(&url);
    let (decision, reason) = entry
        .policy
        .decide(package.as_deref(), is_index, crate::policy::now_unix());
    ev.kind = target.kind;
    ev.package = package;
    ev.version = target.version;
    ev.upstream = Some(url.to_string());
    ev.reason = reason;
    match decision {
        Decision::Allow => Ok((entry, url)),
        Decision::Deny => Err((StatusCode::FORBIDDEN, reason)),
    }
}

/// 轉送上游回應：改寫 redirect 與 metadata 內的網址，套件檔則串流並計算 hash。
async fn respond(
    st: &AppState,
    entry: &Entry,
    parts: &Parts,
    url: &Url,
    resp: reqwest::Response,
    mut ev: Event,
) -> Response {
    let status = resp.status();
    ev.upstream_status = Some(status.as_u16());
    ev.status = status.as_u16();

    let public = format!(
        "{}/{}/",
        st.public_base(&parts.headers),
        entry.adapter.ecosystem().as_str()
    );
    let rules: Vec<(&str, String)> = entry
        .rewrites
        .iter()
        .map(|(from, to)| (from.as_str(), format!("{public}{to}")))
        .collect();

    let mut out = Response::builder().status(status);
    let headers = out.headers_mut().expect("fresh builder");
    for name in &FORWARD_RESPONSE {
        if let Some(v) = resp.headers().get(name) {
            headers.insert(name.clone(), v.clone());
        }
    }
    if let Some(loc) = resp.headers().get(LOCATION) {
        // redirect 目標必須能改寫回 proxy，否則客戶端會直連上游，繞過白名單與稽核
        let target = loc
            .to_str()
            .ok()
            .and_then(|l| url.join(l).ok())
            .map(|abs| rewrite(abs.as_str(), &rules))
            .filter(|t| t.starts_with(&public))
            .and_then(|t| HeaderValue::from_str(&t).ok());
        match target {
            Some(v) => {
                headers.insert(LOCATION, v);
            }
            None => return finish(&st.audit, ev, StatusCode::BAD_GATEWAY, "redirect-outside-proxy"),
        }
    }

    // 套件檔一律原樣串流，不論上游宣稱的 Content-Type，避免改寫破壞檔案內容
    let textual = ev.kind != Kind::Download
        && resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ["json", "html", "xml"].iter().any(|t| ct.contains(t)));
    // metadata 會被改寫，長度不同，不轉送上游的 Content-Length
    if !textual && let Some(v) = resp.headers().get(CONTENT_LENGTH) {
        headers.insert(CONTENT_LENGTH, v.clone());
    }

    if parts.method == Method::HEAD {
        ev.complete = true;
        st.audit.emit(ev);
        return build(out, Body::empty());
    }

    if textual {
        let _slot = st.metadata_slots.acquire().await;
        let buf = match read_limited(resp, MAX_METADATA_BYTES).await {
            Ok(b) => b,
            Err(reason) => {
                tracing::warn!(%url, "upstream metadata rejected: {reason}");
                return finish(&st.audit, ev, StatusCode::BAD_GATEWAY, reason);
            }
        };
        let body = match std::str::from_utf8(&buf) {
            Ok(s) => Bytes::from(rewrite(s, &rules)),
            // 無法改寫，內含的上游網址會讓客戶端直連；enforce 模式下拒絕
            Err(_) if entry.policy.mode() == Mode::Enforce => {
                return finish(&st.audit, ev, StatusCode::BAD_GATEWAY, "metadata-not-utf8");
            }
            Err(_) => Bytes::from(buf),
        };
        // 內容已改寫，上游的 validator 不再適用
        headers.remove(ETAG);
        headers.remove(LAST_MODIFIED);
        ev.bytes = body.len() as u64;
        ev.sha256 = Some(format!("{:x}", Sha256::digest(&body)));
        ev.complete = true;
        st.audit.emit(ev);
        return build(out, Body::from(body));
    }

    let stream = Tracked {
        expected: resp.content_length(),
        inner: Box::pin(resp.bytes_stream()),
        hasher: Sha256::new(),
        bytes: 0,
        event: Some(ev),
        audit: st.audit.clone(),
    };
    build(out, Body::from_stream(stream))
}

/// 讀取上游 body，超過 `max` 位元組即放棄。
async fn read_limited(mut resp: reqwest::Response, max: usize) -> Result<Vec<u8>, &'static str> {
    if resp.content_length().is_some_and(|n| n > max as u64) {
        return Err("metadata-too-large");
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|_| "upstream-body-error")? {
        if !fits(buf.len(), chunk.len(), max) {
            return Err("metadata-too-large");
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

/// 目前 `have` bytes 再加 `add` bytes 是否仍在上限 `max` (含) 之內。
fn fits(have: usize, add: usize, max: usize) -> bool {
    have.checked_add(add).is_some_and(|n| n <= max)
}

/// 同時處理 metadata (需整份讀進記憶體改寫) 的請求數上限。
fn metadata_slots() -> tokio::sync::Semaphore {
    tokio::sync::Semaphore::new(MAX_CONCURRENT_METADATA)
}

fn rewrite(text: &str, rules: &[(&str, String)]) -> String {
    let mut out = text.to_string();
    for (from, to) in rules {
        if out.contains(from) {
            out = out.replace(from, to);
        }
    }
    out
}

fn build(builder: axum::http::response::Builder, body: Body) -> Response {
    builder
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// 被拒絕的請求
fn deny(audit: &Audit, mut ev: Event, status: StatusCode, reason: &'static str) -> Response {
    ev.decision = Decision::Deny;
    finish(audit, ev, status, reason)
}

/// 以錯誤結束並記錄
fn finish(audit: &Audit, mut ev: Event, status: StatusCode, reason: &'static str) -> Response {
    let body = serde_json::json!({ "error": reason, "package": ev.package }).to_string();
    ev.status = status.as_u16();
    ev.reason = reason;
    ev.complete = true;
    audit.emit(ev);
    (status, [(CONTENT_TYPE, "application/json")], body).into_response()
}

fn request_id() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{:016x}", RandomState::new().hash_one(seq))
}

/// 串流轉送並計算 hash；結束或中斷時送出稽核紀錄。
struct Tracked {
    /// 上游的 Content-Length；全部送出後 hyper 可能不再 poll 到結尾，以此判斷是否完整
    expected: Option<u64>,
    inner: Pin<Box<dyn Stream<Item = reqwest::Result<Bytes>> + Send>>,
    hasher: Sha256,
    bytes: u64,
    event: Option<Event>,
    audit: Audit,
}

impl Tracked {
    fn finish(&mut self, complete: bool) {
        if let Some(mut ev) = self.event.take() {
            ev.bytes = self.bytes;
            ev.complete = complete;
            if complete {
                ev.sha256 = Some(format!("{:x}", std::mem::take(&mut self.hasher).finalize()));
            } else {
                ev.reason = "stream-interrupted";
            }
            self.audit.emit(ev);
        }
    }
}

impl Stream for Tracked {
    type Item = reqwest::Result<Bytes>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        match this.inner.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(chunk))) => {
                this.hasher.update(&chunk);
                this.bytes += chunk.len() as u64;
                Poll::Ready(Some(Ok(chunk)))
            }
            Poll::Ready(Some(Err(e))) => {
                this.finish(false);
                Poll::Ready(Some(Err(e)))
            }
            Poll::Ready(None) => {
                this.finish(true);
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

impl Drop for Tracked {
    fn drop(&mut self) {
        let complete = self.expected == Some(self.bytes);
        self.finish(complete);
    }
}

#[cfg(test)]
mod bounds {
    use super::*;

    #[test]
    fn metadata_size_limit_is_inclusive() {
        assert_eq!(MAX_METADATA_BYTES, 67_108_864);
        assert!(fits(0, 0, MAX_METADATA_BYTES));
        assert!(
            fits(0, MAX_METADATA_BYTES, MAX_METADATA_BYTES),
            "exactly 64 MiB in one chunk"
        );
        assert!(
            fits(MAX_METADATA_BYTES - 1, 1, MAX_METADATA_BYTES),
            "reaching the cap across chunks"
        );
        assert!(!fits(MAX_METADATA_BYTES, 1, MAX_METADATA_BYTES));
        assert!(!fits(0, MAX_METADATA_BYTES + 1, MAX_METADATA_BYTES));
        assert!(!fits(usize::MAX, 1, MAX_METADATA_BYTES), "no overflow");
    }

    #[test]
    fn metadata_concurrency_is_32() {
        let slots = metadata_slots();
        let held: Vec<_> = (0..32)
            .map(|i| slots.try_acquire().unwrap_or_else(|_| panic!("slot {i}")))
            .collect();
        assert!(slots.try_acquire().is_err(), "33rd waits");
        drop(held);
        assert_eq!(slots.available_permits(), MAX_CONCURRENT_METADATA);
    }
}
