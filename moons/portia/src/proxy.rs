//! 共通轉發流程：路由 → Adapter 解析 → 白名單決策 → 上游請求 → 網址改寫或串流 → 稽核。

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::net::{IpAddr, SocketAddr};
use std::ops::{Deref, DerefMut};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::header::{
    ACCEPT, ACCEPT_ENCODING, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE, ETAG, HOST,
    IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED, LOCATION, USER_AGENT,
};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, request::Parts};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use bytes::Bytes;
use futures_util::Stream;
use sha2::{Digest, Sha256};
use url::Url;

use crate::adapters::{Adapter, Ecosystem, Hosts, Kind, Target, decode, npm::Npm, nuget, nuget::Nuget, pypi::Pypi};
use crate::audit::{Audit, Event};
use crate::config::{Config, EcoConfig};
use crate::conn::Peer;
use crate::policy::{Decision, Mode, Policy};
use crate::slots::{Slot, Slots};
use crate::upstream::{Fail, Has, Res, Upstream, client};

/// 上游連線逾時
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// 上游兩次讀取之間的最長等待；不設總逾時，以免大檔下載被切斷
pub(crate) const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// metadata 需整份讀入改寫，設上限防止記憶體耗盡
const MAX_METADATA_BYTES: usize = 64 * 1024 * 1024;
/// 讀完一份 metadata 的期限 (同 npm 預設的 fetch-timeout)：上游一直慢慢送也不會無限期佔住名額
const METADATA_DEADLINE: Duration = Duration::from_secs(300);

/// 轉發給上游的請求 header
pub(crate) static FORWARD_REQUEST: [axum::http::HeaderName; 4] = [ACCEPT, USER_AGENT, IF_NONE_MATCH, IF_MODIFIED_SINCE];
/// 多個上游時允許的 npm 索引請求 (`/npm/` 之後的原始路徑，逐字元比對)：
/// 安裝 (npm、pnpm、yarn) 只會 GET packument 與 tarball；audit 是 POST (本來就拒絕)；
/// `-/ping` 給 `npm ping`、`npm doctor` 檢查連線，不需要憑證。
/// `-/whoami`、`-/npm/v1/user`、`-/npm/v1/tokens`、`-/v1/search` 等會洩漏帳號或私有套件清單，不允許。
pub(crate) const ORDERED_INDEX_ALLOW: [&str; 1] = ["-/ping"];
/// 回給客戶端的上游 header
static FORWARD_RESPONSE: [axum::http::HeaderName; 5] =
    [CONTENT_TYPE, CACHE_CONTROL, ETAG, LAST_MODIFIED, CONTENT_DISPOSITION];

/// npm 公有 registry 的主機 ([`AppState::registry_host`])
const PUBLIC_NPM_HOST: &str = "registry.npmjs.org";

struct Entry {
    adapter: Box<dyn Adapter>,
    hosts: Hosts,
    policy: Policy,
    /// 依來源 IP 的白名單 (`[[clients]]`)：(名稱, IP, 白名單)
    clients: Vec<(String, Vec<IpAddr>, Policy)>,
    /// (上游前綴, `/{eco}/` 之後的路徑)，長的在前
    rewrites: Vec<(String, String)>,
    /// 多個上游 (依序查詢)；空的時候走單一 `upstream` 與 `hosts` 的流程
    upstreams: Vec<Upstream>,
    /// metadata 的內容不改寫 (npm 的 `restore_tarball_urls`)；redirect 仍改寫
    keep_body_urls: bool,
}

/// 多個上游時的路由：資源根之下的相對路徑與它代表的套件。
struct Route {
    res: Res,
    /// 資源根之下的路徑 (原始未解碼)
    tail: String,
    target: Target,
    is_index: bool,
    /// 查詢「哪個上游有這個套件」用的 metadata 路徑；無法辨識套件時為 `None`
    probe: Option<(Res, String)>,
    /// 這個請求本身就是 `probe` (它的 404 即代表該上游沒有這個套件)
    is_probe: bool,
}

pub struct AppState {
    entries: Vec<Entry>,
    client: reqwest::Client,
    audit: Audit,
    /// 不解壓的 client (套件檔)
    raw: reqwest::Client,
    metadata_slots: Slots,
    public_url: Option<String>,
    trust_forwarded: bool,
    registry_hosts: bool,
}

/// 連線是 HTTPS (Portia 自己結束 TLS 的 listener 才加上；[`AppState::registry_host`])
#[derive(Debug, Clone, Copy)]
pub struct OverTls;

/// 請求送到哪裡：`/{eco}/` 之後 (或 registry 主機的路徑) 的部分
struct Entered<'a, 'p> {
    entry: &'a Entry,
    rest: &'p str,
    /// `Host` 是這個上游的主機
    pinned: Option<&'a Upstream>,
}

/// 回應內的上游網址怎麼改寫
struct Urls {
    /// 客戶端使用的網址前綴；redirect 必須落在它之下
    public: String,
    /// (上游前綴, 改寫後)
    rules: Vec<(String, String)>,
    /// metadata 的內容不改寫 (redirect 仍改寫)
    keep_body: bool,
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

        let mut entries = Vec::new();
        for (eco, c) in [
            (Ecosystem::Npm, &cfg.npm),
            (Ecosystem::Nuget, &cfg.nuget),
            (Ecosystem::Pypi, &cfg.pypi),
        ] {
            if c.enabled {
                let mut entry = Entry::new(eco, c, cfg.learn.until_unix)?;
                entry.clients = cfg
                    .clients
                    .iter()
                    .map(|cl| {
                        let allow = cl
                            .allow(eco.as_str())
                            .iter()
                            .map(|p| entry.adapter.normalize(p))
                            .collect();
                        let policy = Policy::new(c.mode, allow).with_learn_until(cfg.learn.until_unix);
                        (cl.name.clone(), cl.ips.clone(), policy)
                    })
                    .collect();
                entries.push(entry);
            }
        }

        Ok(Self {
            entries,
            client: client(None, true)?,
            raw: client(None, false)?,
            audit,
            metadata_slots: Slots::default(),
            public_url: cfg
                .server
                .public_url
                .as_deref()
                .map(|u| u.trim_end_matches('/').to_string()),
            trust_forwarded: cfg.server.trust_forwarded,
            registry_hosts: cfg.server.registry_hosts,
        })
    }

    fn entry(&self, eco: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.adapter.ecosystem().as_str() == eco)
    }

    /// `Host` 是 registry 的主機 (`server.registry_hosts`) 時，請求對應的上游與路徑；不是時為 `None`。
    ///
    /// - 私有上游：同一個主機有多個時取路徑最長的
    /// - `registry.npmjs.org`：視為 `/npm/`，照設定的順序查詢。專案的 `.npmrc` (不可信) 把私有套件的 scope 指到公有
    ///   registry 時，不會因此略過排在前面的私有上游 (dependency confusion)
    fn registry_host<'p>(&self, parts: &'p Parts) -> Option<Result<Entered<'_, 'p>, (StatusCode, &'static str)>> {
        if !self.registry_hosts {
            return None;
        }
        let mut hosts = parts.headers.get_all(HOST).iter();
        let (Some(host), None) = (hosts.next(), hosts.next()) else {
            return None;
        };
        let host: axum::http::uri::Authority = host.to_str().ok()?.parse().ok()?;
        let (host, port) = (host.host(), host.port_u16());
        let tls = parts.extensions.get::<OverTls>().is_some();
        let entry = self.entry(Ecosystem::Npm.as_str())?;
        let path = parts.uri.path();
        if host.eq_ignore_ascii_case(PUBLIC_NPM_HOST) && port.is_none_or(|p| p == 443) {
            return Some(Ok(Entered {
                entry,
                rest: path.strip_prefix('/').unwrap_or(path),
                pinned: None,
            }));
        }
        let mut on_host = entry.upstreams.iter().filter(|u| u.is_host(tls, host, port)).peekable();
        on_host.peek()?;
        let found = on_host
            .filter_map(|u| u.under_root(path).map(|rest| (u, rest)))
            .min_by_key(|(_, rest)| rest.len());
        Some(match found {
            Some((up, rest)) => Ok(Entered {
                entry,
                rest,
                pinned: Some(up),
            }),
            None => Err((StatusCode::NOT_FOUND, "registry-path-not-configured")),
        })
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

    /// 上游的網址改寫成 Portia 的 `/{eco}/`；`rewrites` 為 (上游前綴, `/{eco}/` 之後的路徑)，長的在前
    fn urls(&self, entry: &Entry, parts: &Parts, rewrites: Vec<(String, String)>, keep_body: bool) -> Urls {
        let eco = entry.adapter.ecosystem().as_str();
        let public = format!("{}/{eco}/", self.public_base(&parts.headers));
        let rules = rewrites
            .into_iter()
            .map(|(from, to)| (from, format!("{public}{to}")))
            .collect();
        Urls {
            public,
            rules,
            keep_body,
        }
    }

    /// 以請求的基本資訊建立稽核紀錄。
    fn event(&self, parts: &Parts) -> Pending {
        let user_agent = parts
            .headers
            .get(USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let path = parts.uri.path_and_query().map_or("/", |p| p.as_str());
        let event = Event::new(
            request_id(),
            self.client_ip(parts),
            user_agent,
            parts.method.as_str(),
            path,
        );
        Pending {
            event: Some(event),
            audit: self.audit.clone(),
        }
    }

    /// 可能要整份讀入的請求 (套件檔與 HEAD 以外) 的名額。送出上游請求之前取得：排隊時不佔上游的連線，
    /// 也不會讓已收到 header 的回應閒置到逾時。
    async fn metadata_slot(&self, parts: &Parts, kind: Kind, url: &Url) -> Result<Option<Slot>, &'static str> {
        if kind == Kind::Download || parts.method == Method::HEAD {
            return Ok(None);
        }
        let client = Self::peer_ip(parts).map_or_else(|| "unknown".to_string(), |ip| ip.to_canonical().to_string());
        let slot = self.metadata_slots.acquire(&client, url.authority()).await;
        if slot.is_none() {
            tracing::warn!(%url, "too many metadata requests are waiting");
        }
        slot.map(Some).ok_or("metadata-busy")
    }

    /// TCP 連線的來源位址 (不看 header)
    fn peer_ip(parts: &Parts) -> Option<IpAddr> {
        parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0)
            .or_else(|| parts.extensions.get::<ConnectInfo<Peer>>().map(|c| c.0.addr))
            .map(|a| a.ip())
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
        Self::peer_ip(parts)
            .map(|ip| ip.to_string())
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
        let policy =
            Policy::new(c.mode, c.allow.iter().map(|p| adapter.normalize(p)).collect()).with_learn_until(learn_until);
        if !c.upstreams.is_empty() {
            // 沒有 `~/{host}/` 轉發：所有請求都落在各上游自己的資源根之下
            let upstreams: Vec<Upstream> = c
                .upstreams
                .iter()
                .map(|u| Upstream::new(eco, u))
                .collect::<Result<_, _>>()?;
            return Ok(Self {
                adapter,
                hosts: Hosts::default(),
                policy,
                clients: Vec::new(),
                rewrites: Vec::new(),
                upstreams,
                keep_body_urls: c.restore_tarball_urls,
            });
        }
        let hosts = Hosts::parse(&c.hosts.clone().unwrap_or_else(|| adapter.default_hosts()))?;
        let mut rewrites = adapter.rewrites();
        rewrites.extend(hosts.rewrites());
        rewrites.sort_by_key(|(from, _)| std::cmp::Reverse(from.len()));
        Ok(Self {
            adapter,
            hosts,
            policy,
            clients: Vec::new(),
            rewrites,
            upstreams: Vec::new(),
            keep_body_urls: c.restore_tarball_urls,
        })
    }

    /// 來源 IP 對應的白名單：符合 `[[clients]]` 時用它的白名單並記下名稱，否則用生態系的 `allow`。
    /// 只看 TCP 連線的來源位址 (不看 `X-Forwarded-For`)，客戶端無法以 header 冒用別的 client。
    fn policy_for(&self, peer: Option<IpAddr>, ev: &mut Event) -> &Policy {
        let found = peer.and_then(|ip| {
            let ip = ip.to_canonical();
            self.clients
                .iter()
                .find(|(_, ips, _)| ips.iter().any(|i| i.to_canonical() == ip))
        });
        match found {
            Some((name, _, policy)) => {
                ev.client_name = Some(name.clone());
                policy
            }
            None => &self.policy,
        }
    }

    /// 多個上游時，`/{eco}/` 之後的路徑 → 路由。路徑段含 `.`、`..`、`\` (含編碼形式) 或不認得時回 `None`。
    fn route(&self, rest: &str) -> Option<Route> {
        if rest
            .split('/')
            .map(decode)
            .any(|s| s == "." || s == ".." || s.contains('\\'))
        {
            return None;
        }
        match self.adapter.ecosystem() {
            Ecosystem::Npm => {
                // 只用來辨識套件 (路徑結構與上游無關)，不會對這個網址發請求
                let url = self.adapter.upstream_url(rest)?;
                let target = self.adapter.classify(&url);
                let is_probe = target.kind == Kind::Metadata
                    && target.version.is_none()
                    && target.package.as_deref() == Some(decode(rest).as_str());
                Some(Route {
                    res: Res::Root,
                    tail: rest.to_string(),
                    is_index: target.package.is_none() && self.adapter.is_index(&url),
                    probe: target.package.as_ref().map(|p| (Res::Root, p.replace('/', "%2f"))),
                    is_probe,
                    target,
                })
            }
            Ecosystem::Nuget => {
                let (res, tail) = match rest.strip_prefix(nuget::FLAT_ROUTE) {
                    Some(tail) => (Res::Flat, tail),
                    None => (Res::Registration, rest.strip_prefix(nuget::REGISTRATION_ROUTE)?),
                };
                let target = Nuget::new(None).ok()?.classify_tail(res == Res::Flat, tail);
                let probe = target.package.as_ref().map(|id| format!("{id}/index.json"));
                Some(Route {
                    res,
                    tail: tail.to_string(),
                    is_index: false,
                    is_probe: res == Res::Flat && probe.as_deref() == Some(tail),
                    probe: probe.map(|p| (Res::Flat, p)),
                    target,
                })
            }
            Ecosystem::Pypi => None,
        }
    }
}

/// 建立路由：`/healthz` 與 `/{eco}/...` 的 proxy。
pub fn app(state: AppState) -> Router {
    let mut router = Router::new()
        .route("/healthz", get(healthz))
        .route("/{eco}/{*rest}", any(proxy));
    // registry 主機的網址沒有 `/{eco}/`
    if state.registry_hosts {
        router = router.fallback(any(proxy));
    }
    router.with_state(Arc::new(state))
}

/// 稽核紀錄無法完整寫入時回 503，交給容器平台處理。
async fn healthz(State(st): State<Arc<AppState>>) -> (StatusCode, &'static str) {
    if st.audit.is_healthy() {
        (StatusCode::OK, "ok")
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, "audit-degraded")
    }
}

/// 轉發流程：准入 → 請求上游 → 回應。每條路徑 (含中途斷線) 都會留下一筆稽核紀錄。
async fn proxy(State(st): State<Arc<AppState>>, req: Request) -> Response {
    let (parts, _) = req.into_parts();
    let _busy = parts.extensions.get::<ConnectInfo<Peer>>().map(|c| c.0.begin());
    let mut ev = st.event(&parts);
    let Entered { entry, rest, pinned } = match enter(&st, &parts, &mut ev) {
        Ok(entered) => entered,
        Err((status, reason)) => return deny(ev, status, reason),
    };
    if !entry.upstreams.is_empty() {
        return proxy_ordered(&st, entry, pinned, &parts, rest, ev).await;
    }
    let url = match admit(entry, rest, &parts, &mut ev) {
        Ok(url) => url,
        Err((status, reason)) => return deny(ev, status, reason),
    };

    let slot = match st.metadata_slot(&parts, ev.kind, &url).await {
        Ok(slot) => slot,
        Err(reason) => return finish(ev, StatusCode::SERVICE_UNAVAILABLE, reason),
    };
    let mut req = if ev.kind == Kind::Download {
        // 上游把 .tgz 標成 `Content-Encoding: gzip` 時也不解壓：內容必須與上游的檔案相同
        st.raw
            .request(parts.method.clone(), url.clone())
            .header(ACCEPT_ENCODING, "identity")
    } else {
        st.client.request(parts.method.clone(), url.clone())
    };
    for name in &FORWARD_REQUEST {
        if let Some(v) = parts.headers.get(name) {
            req = req.header(name, v.clone());
        }
    }
    match req.send().await {
        Ok(resp) => {
            let urls = st.urls(entry, &parts, entry.rewrites.clone(), entry.keep_body_urls);
            respond(entry, urls, &parts, &url, resp, slot, ev).await
        }
        Err(e) => {
            tracing::warn!(%url, "upstream request failed: {e}");
            finish(ev, StatusCode::BAD_GATEWAY, "upstream-unreachable")
        }
    }
}

/// 多個上游：依序查詢，第一個有該套件的上游為準 (以套件為單位，不是以單一檔案)。
///
/// - 只有「上游對套件的 metadata 回 404」才往下一個；401、403、5xx、redirect、逾時、連線失敗一律以 502 結束，
///   否則私有 registry 故障時，同名的公有套件會頂替它 (dependency confusion)。
/// - 例外：設 `public_redirect = "next"` 的上游，metadata redirect 到公有 registry 的同名套件時同 404
///   ([`Upstream::defers`])。不跟隨 redirect，下一個上游照設定的順序；60 秒內確認過有這個套件的上游不適用。
///   略過的上游記在稽核的 `deferred_upstreams`。
/// - 套件檔與其他 metadata 只向擁有該套件的上游請求：先以 metadata 查出擁有者，再請求。
/// - 無法辨識套件的請求不分 `mode` 一律拒絕；索引 (npm 的 `-/` API) 只允許 [`ORDERED_INDEX_ALLOW`]，
///   只問第一個上游且不附憑證。
/// - 客戶端的 query 不轉送；上游回 5xx 時回 502，不轉送它的 body。
/// - `pinned`：客戶端用的是這個上游自己的網址，回應內的網址不改寫。排在它前面的私有上游有這個套件時仍以前面的為準：
///   專案的 `.npmrc` (不可信) 不能把私有套件改由後面的上游 (可能是公有 registry 的鏡像) 提供 (dependency confusion)
async fn proxy_ordered(
    st: &AppState,
    entry: &Entry,
    pinned: Option<&Upstream>,
    parts: &Parts,
    rest: &str,
    mut ev: Pending,
) -> Response {
    let eco = entry.adapter.ecosystem();
    if eco == Ecosystem::Nuget && rest == nuget::INDEX_ROUTE {
        return service_index(st, parts, ev);
    }
    let Some(route) = entry.route(rest) else {
        return deny(ev, StatusCode::NOT_FOUND, "no-upstream-route");
    };
    ev.kind = route.target.kind;
    // 索引請求不經白名單：只放行固定的最小集合，以原始路徑比對 (編碼與大小寫變形都不相等)
    if route.is_index && !ORDERED_INDEX_ALLOW.contains(&rest) {
        return deny(ev, StatusCode::FORBIDDEN, "index-not-allowed");
    }
    let package = route.target.package.as_deref().map(|p| entry.adapter.normalize(p));
    let (decision, reason) = entry.policy_for(AppState::peer_ip(parts), &mut ev).decide(
        package.as_deref(),
        route.is_index,
        crate::policy::now_unix(),
    );
    ev.package = package;
    ev.version = route.target.version.clone();
    ev.reason = reason;
    if decision == Decision::Deny || (route.probe.is_none() && !route.is_index) {
        return deny(ev, StatusCode::FORBIDDEN, reason);
    }

    let fail = |mut ev: Pending, f: Fail| {
        ev.upstream_status = f.status;
        finish(ev, StatusCode::BAD_GATEWAY, f.reason)
    };
    // 索引請求沒有 probe：只問第一個上游
    let is_pinned = |up: &Upstream| pinned.is_some_and(|p| std::ptr::eq(p, up));
    let candidates: Vec<&Upstream> = match (pinned, &route.probe) {
        (Some(up), Some(_)) => entry
            .upstreams
            .iter()
            .take_while(|u| !is_pinned(u))
            .filter(|u| !u.is_public_npm())
            .chain([up])
            .collect(),
        (Some(up), None) => vec![up],
        (None, Some(_)) => entry.upstreams.iter().collect(),
        (None, None) => entry.upstreams.iter().take(1).collect(),
    };
    for (i, up) in candidates.iter().copied().enumerate() {
        let last = i + 1 == candidates.len();
        ev.upstream_name = Some(up.name.clone());
        if let Some((res, tail)) = &route.probe
            && !route.is_probe
            && candidates.len() > 1
        {
            match up.has(*res, tail, ev.package.as_deref().unwrap_or_default()).await {
                Ok(Has::Yes) => {}
                Ok(Has::No) => continue,
                Ok(Has::Deferred) => {
                    ev.deferred_upstreams.push(up.name.clone());
                    continue;
                }
                Err(f) => return fail(ev, f),
            }
        }
        // 不轉送客戶端的 query：安裝用不到，也不讓客戶端以 query 改變對私有上游的請求
        let url = match up.url(route.res, &route.tail).await {
            Ok(url) => url,
            Err(f) => return fail(ev, f),
        };
        ev.upstream = Some(url.to_string());
        let built = if route.is_index {
            up.request_anonymous(parts.method.clone(), &url, &parts.headers, false)
        } else {
            up.request(parts.method.clone(), &url, &parts.headers, ev.kind == Kind::Download)
        };
        let slot = match st.metadata_slot(parts, ev.kind, &url).await {
            Ok(slot) => slot,
            Err(reason) => return finish(ev, StatusCode::SERVICE_UNAVAILABLE, reason),
        };
        let sent = match built {
            Ok(req) => req.send().await,
            Err(f) => return fail(ev, f),
        };
        let resp = match sent {
            Ok(resp) => resp,
            Err(e) => {
                tracing::warn!(upstream = %up.name, "upstream request failed: {}", e.without_url());
                return finish(ev, StatusCode::BAD_GATEWAY, "upstream-unreachable");
            }
        };
        let status = resp.status();
        if status == StatusCode::NOT_FOUND && route.is_probe && !last {
            continue;
        }
        if route.is_probe
            && let Some((_, tail)) = &route.probe
        {
            // 304：客戶端的快取仍有效，也是這個上游有這個套件
            if status.is_success() || status == StatusCode::NOT_MODIFIED {
                up.record_owned(tail);
            } else if !up.owns(tail) && up.defers(&url, &resp, ev.package.as_deref().unwrap_or_default()) {
                ev.deferred_upstreams.push(up.name.clone());
                continue;
            }
        }
        // 不把上游的驗證失敗 (與它的 body) 轉給客戶端
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            ev.upstream_status = Some(status.as_u16());
            return finish(ev, StatusCode::BAD_GATEWAY, "upstream-auth-failed");
        }
        // 上游的錯誤內容 (可能含內部資訊) 不轉給客戶端
        if status.is_server_error() {
            ev.upstream_status = Some(status.as_u16());
            return finish(ev, StatusCode::BAD_GATEWAY, "upstream-error");
        }
        let urls = if is_pinned(up) {
            // 客戶端用的就是上游的網址：不改寫，redirect 仍不可離開它的根
            let root = up.root_url().to_string();
            Urls {
                rules: Vec::new(),
                public: root,
                keep_body: true,
            }
        } else {
            let mut rewrites = up.rewrites().await;
            rewrites.sort_by_key(|(from, _)| std::cmp::Reverse(from.len()));
            st.urls(entry, parts, rewrites, entry.keep_body_urls && up.is_public_npm())
        };
        return respond(entry, urls, parts, &url, resp, slot, ev).await;
    }
    // 沒有任何上游有這個套件
    ev.upstream = None;
    ev.upstream_name = None;
    finish(ev, StatusCode::NOT_FOUND, "package-not-found")
}

/// 多個上游時 Portia 自己的 NuGet service index：只提供 restore 需要的 flat container 與 registration，
/// 兩者都指回 Portia，由 [`proxy_ordered`] 依序查詢各上游。
fn service_index(st: &AppState, parts: &Parts, mut ev: Pending) -> Response {
    let public = format!("{}/nuget/", st.public_base(&parts.headers));
    let registration = format!("{public}{}", nuget::REGISTRATION_ROUTE);
    let mut resources = vec![serde_json::json!({
        "@id": format!("{public}{}", nuget::FLAT_ROUTE),
        "@type": "PackageBaseAddress/3.0.0",
    })];
    for ty in [
        "RegistrationsBaseUrl",
        "RegistrationsBaseUrl/3.4.0",
        "RegistrationsBaseUrl/3.6.0",
    ] {
        resources.push(serde_json::json!({ "@id": registration, "@type": ty }));
    }
    let body = serde_json::json!({ "version": "3.0.0", "resources": resources }).to_string();
    ev.reason = "not-package-scoped";
    ev.status = StatusCode::OK.as_u16();
    ev.bytes = body.len() as u64;
    ev.sha256 = Some(format!("{:x}", Sha256::digest(&body)));
    ev.complete = true;
    ev.emit();
    let body = if parts.method == Method::HEAD {
        Body::empty()
    } else {
        Body::from(body)
    };
    build(
        Response::builder()
            .status(StatusCode::OK)
            .header(CONTENT_TYPE, "application/json"),
        body,
    )
}

/// 選 adapter、檢查 method 與稽核狀態；回傳 adapter 與 `/{eco}/` 之後的路徑。
fn enter<'a, 'p>(
    st: &'a AppState,
    parts: &'p Parts,
    ev: &mut Event,
) -> Result<Entered<'a, 'p>, (StatusCode, &'static str)> {
    let entered = match st.registry_host(parts) {
        Some(found) => found?,
        None => {
            // 用原始未解碼的路徑，保留 npm scoped 套件的 %2f
            let path = parts.uri.path().trim_start_matches('/');
            let (eco, rest) = path.split_once('/').unwrap_or((path, ""));
            let entry = st.entry(eco).ok_or((StatusCode::NOT_FOUND, "unknown-ecosystem"))?;
            Entered {
                entry,
                rest,
                pinned: None,
            }
        }
    };
    let entry = entered.entry;
    ev.ecosystem = Some(entry.adapter.ecosystem().as_str());

    if parts.method != Method::GET && parts.method != Method::HEAD {
        return Err((StatusCode::METHOD_NOT_ALLOWED, "method-not-allowed"));
    }
    // enforce 模式須保證每次下載都有紀錄；稽核失效時拒絕 (fail closed)
    if entry.policy.mode() == Mode::Enforce && !st.audit.is_healthy() {
        return Err((StatusCode::SERVICE_UNAVAILABLE, "audit-unavailable"));
    }
    Ok(entered)
}

/// 解析上游網址、辨識套件並比對白名單；拒絕時回傳狀態碼與原因。
fn admit(entry: &Entry, rest: &str, parts: &Parts, ev: &mut Event) -> Result<Url, (StatusCode, &'static str)> {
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
    let (decision, reason) =
        entry
            .policy_for(AppState::peer_ip(parts), ev)
            .decide(package.as_deref(), is_index, crate::policy::now_unix());
    ev.kind = target.kind;
    ev.package = package;
    ev.version = target.version;
    ev.upstream = Some(url.to_string());
    ev.reason = reason;
    match decision {
        Decision::Allow => Ok(url),
        Decision::Deny => Err((StatusCode::FORBIDDEN, reason)),
    }
}

/// 轉送上游回應：改寫 redirect 與 metadata 內的網址，套件檔則串流並計算 hash。
/// `slot`：[`AppState::metadata_slot`] 取得的名額。
async fn respond(
    entry: &Entry,
    urls: Urls,
    parts: &Parts,
    url: &Url,
    resp: reqwest::Response,
    slot: Option<Slot>,
    mut ev: Pending,
) -> Response {
    let status = resp.status();
    ev.upstream_status = Some(status.as_u16());
    ev.status = status.as_u16();

    let Urls {
        public,
        rules,
        keep_body,
    } = urls;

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
            None => return finish(ev, StatusCode::BAD_GATEWAY, "redirect-outside-proxy"),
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
        ev.emit();
        return build(out, Body::empty());
    }

    if textual {
        let buf = match read_limited(resp, MAX_METADATA_BYTES, METADATA_DEADLINE).await {
            Ok(b) => b,
            Err(reason) => {
                tracing::warn!(%url, "upstream metadata rejected: {reason}");
                return finish(ev, StatusCode::BAD_GATEWAY, reason);
            }
        };
        let body = match std::str::from_utf8(&buf) {
            // 不改寫：網址留在預設的上游 (registry.npmjs.org)，npm 以 replace-registry-host 換回 Portia
            Ok(_) if keep_body => Bytes::from(buf),
            Ok(s) => Bytes::from(rewrite(s, &rules)),
            // 無法改寫，內含的上游網址會讓客戶端直連；enforce 模式下拒絕
            Err(_) if entry.policy.mode() == Mode::Enforce => {
                return finish(ev, StatusCode::BAD_GATEWAY, "metadata-not-utf8");
            }
            Err(_) => Bytes::from(buf),
        };
        // 內容已改寫，上游的 validator 不再適用
        headers.remove(ETAG);
        headers.remove(LAST_MODIFIED);
        ev.bytes = body.len() as u64;
        ev.sha256 = Some(format!("{:x}", Sha256::digest(&body)));
        ev.complete = true;
        ev.emit();
        // 名額跟著內容：送完或斷線、內容真的釋放時才歸還
        return build(out, Body::from(Bytes::from_owner(Held { body, _slot: slot })));
    }

    // 直接串流，不佔記憶體
    drop(slot);
    let stream = Tracked {
        expected: resp.content_length(),
        inner: Box::pin(resp.bytes_stream()),
        hasher: Sha256::new(),
        bytes: 0,
        event: Some(ev),
    };
    build(out, Body::from_stream(stream))
}

/// 還在送出的 metadata 與它佔用的名額
struct Held {
    body: Bytes,
    _slot: Option<Slot>,
}

impl AsRef<[u8]> for Held {
    fn as_ref(&self) -> &[u8] {
        &self.body
    }
}

/// 讀取上游 body，超過 `max` 位元組或 `deadline` 即放棄。
pub(crate) async fn read_limited(
    resp: reqwest::Response,
    max: usize,
    deadline: Duration,
) -> Result<Vec<u8>, &'static str> {
    tokio::time::timeout(deadline, read_all(resp, max))
        .await
        .unwrap_or(Err("metadata-timeout"))
}

async fn read_all(mut resp: reqwest::Response, max: usize) -> Result<Vec<u8>, &'static str> {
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

fn rewrite(text: &str, rules: &[(String, String)]) -> String {
    let mut out = text.to_string();
    for (from, to) in rules {
        if out.contains(from.as_str()) {
            out = out.replace(from.as_str(), to);
        }
    }
    out
}

fn build(builder: axum::http::response::Builder, body: Body) -> Response {
    builder
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// 還沒寫入的稽核紀錄。handler 在客戶端斷線時會被丟掉 (等上游回應、讀 metadata 期間)：
/// 請求可能已送到上游，沒有 [`Pending::emit`] 就 drop 時仍留下一筆 `client-disconnected`。
struct Pending {
    event: Option<Event>,
    audit: Audit,
}

impl Pending {
    fn emit(mut self) {
        if let Some(event) = self.event.take() {
            self.audit.emit(event);
        }
    }
}

impl Deref for Pending {
    type Target = Event;

    fn deref(&self) -> &Event {
        self.event.as_ref().expect("event is present until emit")
    }
}

impl DerefMut for Pending {
    fn deref_mut(&mut self) -> &mut Event {
        self.event.as_mut().expect("event is present until emit")
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(mut event) = self.event.take() {
            // 沒有回應送到客戶端
            event.status = 0;
            event.reason = "client-disconnected";
            event.complete = false;
            self.audit.emit(event);
        }
    }
}

/// 被拒絕的請求
fn deny(mut ev: Pending, status: StatusCode, reason: &'static str) -> Response {
    ev.decision = Decision::Deny;
    finish(ev, status, reason)
}

/// 以錯誤結束並記錄
fn finish(mut ev: Pending, status: StatusCode, reason: &'static str) -> Response {
    let body = serde_json::json!({ "error": reason, "package": ev.package }).to_string();
    ev.status = status.as_u16();
    ev.reason = reason;
    ev.complete = true;
    ev.emit();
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
    event: Option<Pending>,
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
            ev.emit();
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

    fn ordered(eco: Ecosystem, url: &str) -> Entry {
        let text = format!("[[{}.upstreams]]\nname = \"corp\"\nurl = \"{url}\"", eco.as_str());
        let cfg = Config::parse(&text).unwrap();
        let c = if eco == Ecosystem::Npm { &cfg.npm } else { &cfg.nuget };
        Entry::new(eco, c, None).unwrap()
    }

    /// 繞過：HTTP client 會先正規化的路徑 (`%2e%2e`、`.`、`\`) 直接檢查路由；不認得或無法辨識套件的都不會有 probe。
    #[test]
    fn ordered_routes_reject_dot_segments_and_unknown_structures() {
        let npm = ordered(Ecosystem::Npm, "https://nexus.corp/repository/npm/");
        for rest in [
            "%2e%2e/secret",
            "%2E%2e/secret",
            "../secret",
            "./left-pad",
            "a/%2e/b",
            "a%5cb",
            "a\\b",
        ] {
            assert!(npm.route(rest).is_none(), "{rest}");
        }
        for rest in [
            "..%2fsecret",
            "left-pad%2f..",
            "@scope",
            "",
            "-/..%2fx",
            "left-pad/-/evil-1.0.0.tgz",
        ] {
            let r = npm.route(rest);
            assert!(
                r.is_none_or(|r| r.probe.is_none() && (!r.is_index || rest.is_empty())),
                "{rest}"
            );
        }
        let r = npm.route("@types%2fnode").unwrap();
        assert_eq!(r.probe, Some((Res::Root, "@types%2fnode".into())));
        assert!(r.is_probe);
        let r = npm.route("@types/node/-/node-1.0.0.tgz").unwrap();
        assert_eq!(r.probe, Some((Res::Root, "@types%2fnode".into())));
        assert!(!r.is_probe);
        assert!(npm.route("-/ping").unwrap().is_index);

        let nuget = ordered(Ecosystem::Nuget, "https://nexus.corp/repository/nuget/index.json");
        for rest in [
            "v3/flat/%2e%2e/x/index.json",
            "v3/flat/a/../b/index.json",
            "v3/other/a/index.json",
            "~/h/x",
        ] {
            assert!(nuget.route(rest).is_none(), "{rest}");
        }
        for rest in [
            "v3/flat/",
            "v3/flat/a/1.0.0/b.1.0.0.nupkg",
            "v3/flat/a%2fb/index.json",
            "v3/registration/a/x.exe",
        ] {
            assert!(nuget.route(rest).unwrap().probe.is_none(), "{rest}");
        }
        // ID 不分大小寫：以小寫查擁有者
        let r = nuget.route("v3/flat/Corp.Lib/1.0.0/corp.lib.1.0.0.nupkg").unwrap();
        assert_eq!(r.probe, Some((Res::Flat, "corp.lib/index.json".into())));
        assert_eq!(r.target.kind, Kind::Download);
        assert!(nuget.route("v3/flat/corp.lib/index.json").unwrap().is_probe);
        assert!(!nuget.route("v3/registration/corp.lib/index.json").unwrap().is_probe);
    }

    /// 上游每隔一下送一點：每次讀取都沒有逾時，總期限到了仍放棄
    #[tokio::test]
    async fn trickled_metadata_hits_the_deadline() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", l.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let _ = s.read(&mut [0u8; 4096]).await;
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000000\r\n\r\n").await;
            while s.write_all(b"x").await.is_ok() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });
        let resp = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(url)
            .send()
            .await
            .unwrap();
        let read = read_limited(resp, MAX_METADATA_BYTES, Duration::from_millis(300));
        let r = tokio::time::timeout(Duration::from_secs(5), read)
            .await
            .expect("no deadline");
        assert_eq!(r, Err("metadata-timeout"));
    }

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
}
