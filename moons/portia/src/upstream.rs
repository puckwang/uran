//! 多個上游 (`[[npm.upstreams]]`、`[[nuget.upstreams]]`)：依序查詢、各自的憑證與 CA。
//!
//! | 項目 | 做法 |
//! |---|---|
//! | 請求範圍 | 每個請求的網址都是「該上游的資源根 + 已驗證的相對路徑」，且必須落在 `scope` 之下，否則不送出 |
//! | 憑證 | 只在 [`Upstream::request`] 附加，所以只會送到 `scope` 之下；不跟隨 redirect |
//! | redirect 到公有 registry | `public_redirect = "next"` 的上游視為沒有這個套件 ([`Upstream::defers`])，仍不跟隨 |
//! | NuGet | 讀各上游的 service index，取出 `PackageBaseAddress` 與 `RegistrationsBaseUrl`；不在 `scope` 之下的資源不採用 |

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::http::header::{ACCEPT, LOCATION};
use axum::http::{HeaderMap, Method, StatusCode};
use url::Url;

use crate::adapters::{Ecosystem, base_url, join_under, public_package};
use crate::config::{AuthKind, PublicRedirect, UpstreamConfig, check_upstream_url};

/// service index 的快取時間；上游更換資源網址後最慢 5 分鐘生效
const INDEX_TTL: Duration = Duration::from_secs(300);
/// service index 讀取失敗的快取時間：排隊中的請求共用同一次失敗，不各自再等一次連線逾時
const INDEX_FAIL_TTL: Duration = Duration::from_secs(5);
/// 「這個上游有這個套件」的快取時間 (只記有的；沒有與錯誤每次重查)
const OWNED_TTL: Duration = Duration::from_secs(60);
/// 上面的快取筆數上限
const MAX_OWNED: usize = 10_000;
/// service index 的大小上限
const MAX_INDEX_BYTES: usize = 1024 * 1024;
/// 憑證檔的大小上限
const MAX_CREDENTIAL_BYTES: usize = 4096;
/// 每個上游保留的閒置連線：大量並行的下載結束後不留著等數量的 fd
const MAX_IDLE: usize = 64;
/// `RegistrationsBaseUrl` 的版本，偏好的在前 (含 SemVer 2.0 的優先)
const REGISTRATION_TYPES: [&str; 6] = [
    "RegistrationsBaseUrl/3.6.0",
    "RegistrationsBaseUrl/Versioned",
    "RegistrationsBaseUrl/3.4.0",
    "RegistrationsBaseUrl/3.0.0-rc",
    "RegistrationsBaseUrl/3.0.0-beta",
    "RegistrationsBaseUrl",
];
const FLAT_TYPE: &str = "PackageBaseAddress/3.0.0";

/// 上游之下的資源根。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Res {
    /// npm：registry 根網址
    Root,
    /// NuGet：`PackageBaseAddress` (flat container)
    Flat,
    /// NuGet：`RegistrationsBaseUrl`
    Registration,
}

/// 上游請求失敗：上游的狀態碼 (有回應時) 與稽核的 `reason`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fail {
    pub status: Option<u16>,
    pub reason: &'static str,
}

impl Fail {
    fn new(reason: &'static str) -> Self {
        Self { status: None, reason }
    }
}

/// 上游有沒有某個套件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Has {
    Yes,
    /// 404
    No,
    /// redirect 到公有 registry 的同名套件，且設定為視為沒有
    Deferred,
}

/// 上游的憑證；`Debug` 不輸出內容。
enum Auth {
    None,
    Basic { user: String, password: String },
    Bearer(String),
    ApiKey(String),
}

impl std::fmt::Debug for Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::None => "none",
            Self::Basic { .. } => "basic(redacted)",
            Self::Bearer(_) => "bearer(redacted)",
            Self::ApiKey(_) => "apikey(redacted)",
        })
    }
}

impl Auth {
    /// 讀憑證檔：單行可見 ASCII；讀不到或格式不符時回錯誤 (訊息只含路徑，不含內容)。
    fn load(kind: AuthKind, file: Option<&Path>) -> Result<Self, String> {
        let (kind, file) = match (kind, file) {
            (AuthKind::None, _) => return Ok(Self::None),
            (kind, Some(file)) => (kind, file),
            (_, None) => return Err("auth needs credential_file".into()),
        };
        let at = file.display();
        let raw = std::fs::read(file).map_err(|e| format!("cannot read credential file {at}: {e}"))?;
        let text = std::str::from_utf8(&raw).unwrap_or_default();
        let value = text.strip_suffix('\n').unwrap_or(text);
        let value = value.strip_suffix('\r').unwrap_or(value);
        if value.is_empty() || raw.len() > MAX_CREDENTIAL_BYTES || !value.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(format!("credential file {at}: expected a single line of visible ASCII"));
        }
        match kind {
            AuthKind::Basic => match value.split_once(':') {
                Some((user, password)) if !user.is_empty() => Ok(Self::Basic {
                    user: user.into(),
                    password: password.into(),
                }),
                _ => Err(format!("credential file {at}: expected user:password")),
            },
            AuthKind::Bearer => Ok(Self::Bearer(value.into())),
            _ => Ok(Self::ApiKey(value.into())),
        }
    }
}

/// NuGet service index 中採用的資源 (都在 `scope` 之下，結尾為 `/`)。
#[derive(Debug, Default)]
struct Resources {
    flat: Option<Url>,
    registration: Option<Url>,
}

#[derive(Debug)]
pub struct Upstream {
    pub name: String,
    eco: Ecosystem,
    public_redirect: PublicRedirect,
    /// npm：registry 根網址 (結尾 `/`)；NuGet：service index 網址
    root: Url,
    /// 請求與憑證的範圍：`scheme://host[:port]/path/`
    scope: String,
    auth: Auth,
    client: reqwest::Client,
    /// 不解壓的 client (套件檔)
    raw: reqwest::Client,
    /// NuGet 才有：service index 的快取
    index: Option<tokio::sync::Mutex<IndexCache>>,
    /// 確認過有的套件 (metadata 路徑) 與確認的時間
    owned: Mutex<HashMap<String, Instant>>,
}

/// (讀取完成的時間, 資源或失敗)
type IndexCache = Option<(Instant, Result<Arc<Resources>, Fail>)>;

/// 上游用的 HTTP client：不跟隨 redirect；DNS 解析剔除本機與 metadata 的位址 ([`crate::resolve`])；
/// `ca_file` 有設定時只信任其中的 CA。只用 HTTP/1.1：HTTP/2 的下載共用一條連線與它的 window，
/// 一個不讀內容的客戶端會讓其他 Environment 對同一個上游的下載一起停住。
pub(crate) fn client(ca_file: Option<&Path>, gzip: bool) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .http1_only()
        .pool_max_idle_per_host(MAX_IDLE)
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(Arc::new(crate::resolve::Guarded))
        .connect_timeout(crate::proxy::CONNECT_TIMEOUT)
        .read_timeout(crate::proxy::READ_TIMEOUT)
        .gzip(gzip);
    if let Some(file) = ca_file {
        let at = file.display();
        let pem = std::fs::read(file).map_err(|e| format!("cannot read ca_file {at}: {e}"))?;
        let certs =
            reqwest::Certificate::from_pem_bundle(&pem).map_err(|e| format!("ca_file {at}: not a PEM bundle: {e}"))?;
        if certs.is_empty() {
            return Err(format!("ca_file {at}: no certificate"));
        }
        builder = builder.tls_built_in_root_certs(false);
        for cert in certs {
            builder = builder.add_root_certificate(cert);
        }
    }
    builder.build().map_err(|e| format!("cannot build http client: {e}"))
}

impl Upstream {
    /// 設定已由 `Config::parse` 檢查；這裡讀憑證檔與 CA，讀不到時回錯誤 (拒絕啟動)。
    pub fn new(eco: Ecosystem, c: &UpstreamConfig) -> Result<Self, String> {
        let err = |why: String| format!("{}.upstreams ({}): {why}", eco.as_str(), c.name);
        let url = check_upstream_url(&c.url, c.allow_http).map_err(|why| err(why.into()))?;
        let (root, scope) = match eco {
            Ecosystem::Npm => {
                let root = base_url(url.as_str()).map_err(|_| err("invalid url".into()))?;
                (root.clone(), root.to_string())
            }
            Ecosystem::Nuget => {
                if !url.path().ends_with(".json") {
                    return Err(err("url must be the service index (…/index.json)".into()));
                }
                (url.clone(), nuget_scope(&url))
            }
            Ecosystem::Pypi => return Err(err("not supported".into())),
        };
        Ok(Self {
            name: c.name.clone(),
            eco,
            public_redirect: c.public_redirect,
            root,
            scope,
            auth: Auth::load(c.auth, c.credential_file.as_deref()).map_err(err)?,
            client: client(c.ca_file.as_deref(), true).map_err(err)?,
            raw: client(c.ca_file.as_deref(), false).map_err(err)?,
            index: (eco == Ecosystem::Nuget).then(Default::default),
            owned: Mutex::default(),
        })
    }

    /// 公有的 npm registry
    pub fn is_public_npm(&self) -> bool {
        self.root.as_str() == crate::adapters::npm::DEFAULT_UPSTREAM
    }

    /// 客戶端連的是不是這個 npm 上游的主機：`Host` 的 port 省略時為該 scheme 的預設；以 HTTPS 連線的 (`tls`)
    /// 不會對應到 http 的上游，不把它降成明文
    pub fn is_host(&self, tls: bool, host: &str, port: Option<u16>) -> bool {
        (self.root.scheme() == "https") == tls
            && self.root.host_str().is_some_and(|h| h.eq_ignore_ascii_case(host))
            && port.or(Some(if tls { 443 } else { 80 })) == self.root.port_or_known_default()
    }

    /// npm：這個 registry 的網址，以及原始路徑在它之下的部分 (逐字元比對，編碼變形不算)
    pub fn root_url(&self) -> &str {
        self.root.as_str()
    }

    pub fn under_root<'a>(&self, path: &'a str) -> Option<&'a str> {
        path.strip_prefix(self.root.path())
    }

    /// 資源根 + `tail`；結果必須仍在資源根之下。
    pub async fn url(&self, res: Res, tail: &str) -> Result<Url, Fail> {
        let base = match res {
            Res::Root => self.root.clone(),
            Res::Flat => self.resource(|r| r.flat.clone()).await?,
            Res::Registration => self.resource(|r| r.registration.clone()).await?,
        };
        join_under(&base, tail).ok_or(Fail::new("no-upstream-route"))
    }

    async fn resource(&self, pick: impl Fn(&Resources) -> Option<Url>) -> Result<Url, Fail> {
        pick(&*self.resources().await?).ok_or(Fail::new("upstream-resource-missing"))
    }

    /// 回應內網址改寫規則：(上游前綴, `/{eco}/` 之後的路徑)。只含這個上游自己的資源根。
    pub async fn rewrites(&self) -> Vec<(String, String)> {
        if self.index.is_none() {
            return vec![(self.root.to_string(), String::new())];
        }
        let Ok(r) = self.resources().await else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if let Some(u) = &r.flat {
            out.push((u.to_string(), crate::adapters::nuget::FLAT_ROUTE.to_string()));
        }
        if let Some(u) = &r.registration {
            out.push((u.to_string(), crate::adapters::nuget::REGISTRATION_ROUTE.to_string()));
        }
        out
    }

    /// 建立上游請求並附上這個上游的憑證。網址不在 `scope` 之下時拒絕：憑證不會送到其他位置。
    /// 只轉送 [`crate::proxy::FORWARD_REQUEST`] 列出的 header，客戶端的 `Authorization` 等不會送到上游。
    /// `raw`：套件檔，不解壓 (上游把 .tgz 標成 `Content-Encoding: gzip` 時內容也不變)。
    pub fn request(
        &self,
        method: Method,
        url: &Url,
        headers: &HeaderMap,
        raw: bool,
    ) -> Result<reqwest::RequestBuilder, Fail> {
        let req = self.request_anonymous(method, url, headers, raw)?;
        Ok(match &self.auth {
            Auth::None => req,
            Auth::Basic { user, password } => req.basic_auth(user, Some(password)),
            Auth::Bearer(token) => req.bearer_auth(token),
            Auth::ApiKey(key) => {
                let mut value =
                    reqwest::header::HeaderValue::from_str(key).map_err(|_| Fail::new("invalid-credential"))?;
                value.set_sensitive(true);
                req.header("x-nuget-apikey", value)
            }
        })
    }

    /// 同 [`Upstream::request`] 的範圍與 header 限制，但不附憑證 (給不需要驗證的索引請求，例如 `-/ping`)。
    pub fn request_anonymous(
        &self,
        method: Method,
        url: &Url,
        headers: &HeaderMap,
        raw: bool,
    ) -> Result<reqwest::RequestBuilder, Fail> {
        if !url.as_str().starts_with(&self.scope) || !url.username().is_empty() || url.password().is_some() {
            return Err(Fail::new("outside-upstream-scope"));
        }
        let mut req = if raw {
            self.raw
                .request(method, url.clone())
                .header(axum::http::header::ACCEPT_ENCODING, "identity")
        } else {
            self.client.request(method, url.clone())
        };
        for name in &crate::proxy::FORWARD_REQUEST {
            if let Some(v) = headers.get(name) {
                req = req.header(name, v.clone());
            }
        }
        Ok(req)
    }

    /// 這個上游是否有該套件 (以套件的 metadata 網址查詢)。
    /// 只有 404 與 [`Upstream::defers`] 代表沒有；401、403、5xx、其他 redirect、連線失敗都是錯誤，
    /// 呼叫端不可往下一個上游查。`package`：正規化後的名稱。
    /// 「有」快取 [`OWNED_TTL`]：期間在上游刪除時，套件檔的請求仍只送到這個上游 (不會改由下一個上游頂替)。
    pub async fn has(&self, res: Res, tail: &str, package: &str) -> Result<Has, Fail> {
        if self.owns(tail) {
            return Ok(Has::Yes);
        }
        let url = self.url(res, tail).await?;
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, axum::http::HeaderValue::from_static(PROBE_ACCEPT));
        let resp = self
            .request(Method::GET, &url, &headers, false)?
            .send()
            .await
            .map_err(|e| {
                tracing::warn!(upstream = %self.name, "upstream probe failed: {}", e.without_url());
                Fail::new("upstream-unreachable")
            })?;
        match resp.status() {
            s if s.is_success() => {
                self.record_owned(tail);
                Ok(Has::Yes)
            }
            StatusCode::NOT_FOUND => Ok(Has::No),
            _ if self.defers(&url, &resp, package) => Ok(Has::Deferred),
            s => Err(Fail {
                status: Some(s.as_u16()),
                reason: "upstream-probe-failed",
            }),
        }
    }

    /// 記下這個上游剛確認有這個套件 (`tail`：metadata 路徑)。
    pub fn record_owned(&self, tail: &str) {
        let mut owned = self.owned.lock().unwrap_or_else(PoisonError::into_inner);
        if owned.len() >= MAX_OWNED {
            owned.retain(|_, at| at.elapsed() < OWNED_TTL);
        }
        if owned.len() < MAX_OWNED {
            owned.insert(tail.to_string(), Instant::now());
        }
    }

    /// [`OWNED_TTL`] 內確認過有這個套件 (`tail`：metadata 路徑)。
    pub fn owns(&self, tail: &str) -> bool {
        let owned = self.owned.lock().unwrap_or_else(PoisonError::into_inner);
        owned.get(tail).is_some_and(|at| at.elapsed() < OWNED_TTL)
    }

    /// 套件的 metadata 請求 (`url`) 的回應是 redirect 到公有 registry 的「同一個套件」，
    /// 且這個上游設定為視為沒有。其他目標 (別的 host、別的名稱、套件檔、多個 `Location`) 都不算。
    pub fn defers(&self, url: &Url, resp: &reqwest::Response, package: &str) -> bool {
        if self.public_redirect != PublicRedirect::Next
            || !matches!(resp.status().as_u16(), 301 | 302 | 303 | 307 | 308)
        {
            return false;
        }
        let mut locations = resp.headers().get_all(LOCATION).iter();
        let (Some(location), None) = (locations.next(), locations.next()) else {
            return false;
        };
        location
            .to_str()
            .ok()
            .and_then(|l| url.join(l).ok())
            .and_then(|to| public_package(self.eco, &to))
            .is_some_and(|p| p == package)
    }

    /// service index 中的資源 (快取 [`INDEX_TTL`]，失敗為 [`INDEX_FAIL_TTL`])。
    async fn resources(&self) -> Result<Arc<Resources>, Fail> {
        let Some(cache) = &self.index else {
            return Err(Fail::new("no-upstream-route"));
        };
        let mut slot = cache.lock().await;
        if let Some((at, r)) = &*slot
            && at.elapsed() < if r.is_ok() { INDEX_TTL } else { INDEX_FAIL_TTL }
        {
            return r.clone();
        }
        let r = self.read_index().await;
        *slot = Some((Instant::now(), r.clone()));
        r
    }

    async fn read_index(&self) -> Result<Arc<Resources>, Fail> {
        let resp = self
            .request(Method::GET, &self.root, &HeaderMap::new(), false)?
            .send()
            .await
            .map_err(|e| {
                tracing::warn!(upstream = %self.name, "service index request failed: {}", e.without_url());
                Fail::new("upstream-unreachable")
            })?;
        if resp.status() != StatusCode::OK {
            return Err(Fail {
                status: Some(resp.status().as_u16()),
                reason: "upstream-index-failed",
            });
        }
        let body = crate::proxy::read_limited(resp, MAX_INDEX_BYTES, crate::proxy::READ_TIMEOUT)
            .await
            .map_err(|_| Fail::new("upstream-index-failed"))?;
        let doc: serde_json::Value = serde_json::from_slice(&body).map_err(|_| Fail::new("upstream-index-failed"))?;
        Ok(Arc::new(self.pick_resources(&doc)))
    }

    fn pick_resources(&self, index: &serde_json::Value) -> Resources {
        let list = index
            .get("resources")
            .and_then(|r| r.as_array())
            .map_or(&[][..], Vec::as_slice);
        let find = |ty: &str| {
            list.iter()
                .filter(|r| r.get("@type").and_then(|t| t.as_str()) == Some(ty))
                .filter_map(|r| r.get("@id").and_then(|i| i.as_str()))
                .find_map(|id| self.in_scope(id))
        };
        Resources {
            flat: find(FLAT_TYPE),
            registration: REGISTRATION_TYPES.iter().find_map(|ty| find(ty)),
        }
    }

    /// service index 內的資源網址：必須在 `scope` 之下，且不含 userinfo、query、fragment。
    fn in_scope(&self, id: &str) -> Option<Url> {
        let url = base_url(id).ok()?;
        let plain =
            url.username().is_empty() && url.password().is_none() && url.query().is_none() && url.fragment().is_none();
        (plain && url.as_str().starts_with(&self.scope)).then_some(url)
    }
}

/// 查詢套件是否存在時的 Accept：npm 取精簡版 packument，NuGet 為 JSON。
const PROBE_ACCEPT: &str = "application/vnd.npm.install-v1+json; q=1.0, application/json; q=0.8";

/// NuGet 的範圍：nuget.org 的資源分散在整個主機，允許整個 origin；
/// 其他來源只允許 service index 所在目錄 (同主機的其他 repository 不在範圍內)。
fn nuget_scope(index: &Url) -> String {
    if index.host_str() == Some("api.nuget.org") {
        return format!("{}/", index.origin().ascii_serialization());
    }
    let mut dir = index.clone();
    if let Ok(mut segs) = dir.path_segments_mut() {
        segs.pop().push("");
    }
    dir.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(url: &str) -> UpstreamConfig {
        UpstreamConfig {
            name: "nexus".into(),
            url: url.into(),
            auth: AuthKind::None,
            credential_file: None,
            ca_file: None,
            allow_http: false,
            public_redirect: PublicRedirect::Deny,
        }
    }

    fn temp(name: &str, data: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("portia-upstream-{}-{name}", std::process::id()));
        std::fs::write(&dir, data).unwrap();
        dir
    }

    #[test]
    fn scopes() {
        let npm = Upstream::new(Ecosystem::Npm, &cfg("https://nexus.corp/repository/npm")).unwrap();
        assert_eq!(npm.scope, "https://nexus.corp/repository/npm/");
        let nuget = |u: &str| Upstream::new(Ecosystem::Nuget, &cfg(u)).unwrap().scope;
        assert_eq!(
            nuget("https://nexus.corp/repository/nuget/index.json"),
            "https://nexus.corp/repository/nuget/"
        );
        assert_eq!(nuget("https://nexus.corp/index.json"), "https://nexus.corp/");
        assert_eq!(nuget("https://api.nuget.org/v3/index.json"), "https://api.nuget.org/");
        assert!(Upstream::new(Ecosystem::Nuget, &cfg("https://nexus.corp/repository/nuget/")).is_err());
        assert!(Upstream::new(Ecosystem::Pypi, &cfg("https://nexus.corp/simple/")).is_err());
    }

    /// 繞過：以 HTTPS 連線的不對應到 http 的上游 (反之亦然)；`Host` 省略 port 時依連線的 scheme，相似的主機、其他 port 都不是
    #[test]
    fn registry_hosts_match_the_connection() {
        let up = |url: &str| {
            let mut c = cfg(url);
            c.allow_http = true;
            Upstream::new(Ecosystem::Npm, &c).unwrap()
        };
        let (http, https) = (up("http://nexus.corp/npm/"), up("https://nexus.corp/npm/"));
        for port in [None, Some(80), Some(443)] {
            assert!(!http.is_host(true, "nexus.corp", port), "{port:?}");
            assert!(!https.is_host(false, "nexus.corp", port), "{port:?}");
        }
        assert!(http.is_host(false, "nexus.corp", None) && http.is_host(false, "nexus.corp", Some(80)));
        assert!(https.is_host(true, "Nexus.corp", None) && https.is_host(true, "nexus.corp", Some(443)));
        assert!(!https.is_host(true, "nexus.corp", Some(8443)) && !https.is_host(true, "x.nexus.corp", None));
    }

    /// 繞過：憑證不會附加到範圍外的網址 (其他 host、相似 host、其他 port、其他 scheme、上層路徑、userinfo)。
    #[test]
    fn requests_outside_the_scope_are_refused() {
        let file = temp("scope", b"s3cret-token\n");
        let mut c = cfg("https://nexus.corp/repository/npm/");
        c.auth = AuthKind::Bearer;
        c.credential_file = Some(file.clone());
        let up = Upstream::new(Ecosystem::Npm, &c).unwrap();
        let req = |u: &str| up.request(Method::GET, &Url::parse(u).unwrap(), &HeaderMap::new(), false);
        let ok = req("https://nexus.corp/repository/npm/react").unwrap().build().unwrap();
        assert_eq!(ok.headers()["authorization"], "Bearer s3cret-token");
        for bad in [
            "https://evil.example/repository/npm/react",
            "https://nexus.corp.evil.example/repository/npm/react",
            "https://nexus.corp:8443/repository/npm/react",
            "http://nexus.corp/repository/npm/react",
            "https://nexus.corp/repository/other/react",
            "https://nexus.corp/repository/npm/../other/react",
            "https://nexus.corp/repository/npm",
            "https://nexus.corp/repository/npmx/react",
            "https://NEXUS.corp@evil.example/repository/npm/react",
            "https://u:p@nexus.corp/repository/npm/react",
        ] {
            assert_eq!(
                req(bad).err().map(|f| f.reason),
                Some("outside-upstream-scope"),
                "{bad}"
            );
        }
        // 不附憑證的請求：範圍限制相同，且沒有 Authorization
        let anon = |u: &str| up.request_anonymous(Method::GET, &Url::parse(u).unwrap(), &HeaderMap::new(), true);
        let ping = anon("https://nexus.corp/repository/npm/-/ping")
            .unwrap()
            .build()
            .unwrap();
        assert!(ping.headers().get("authorization").is_none());
        assert_eq!(
            anon("https://evil.example/repository/npm/-/ping")
                .err()
                .map(|f| f.reason),
            Some("outside-upstream-scope")
        );
        // 大小寫變形的 host 由 URL 正規化，仍是同一個 origin
        assert!(req("https://NEXUS.CORP/repository/npm/react").is_ok());
        assert!(
            !format!("{up:?}").contains("s3cret"),
            "Debug must not print credentials"
        );
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn client_headers_are_not_forwarded_and_auth_is_per_kind() {
        let file = temp("kinds", b"alice:p:w\r\n");
        let mut c = cfg("https://nexus.corp/repository/nuget/index.json");
        c.credential_file = Some(file.clone());
        let mut client = HeaderMap::new();
        for (k, v) in [
            ("authorization", "Bearer client-token"),
            ("x-nuget-apikey", "client-key"),
            ("cookie", "session=1"),
            ("proxy-authorization", "Basic eDp5"),
            ("accept", "application/json"),
        ] {
            client.insert(k, v.parse().unwrap());
        }
        let url = Url::parse("https://nexus.corp/repository/nuget/v3/content/a/index.json").unwrap();
        let mut built = |kind| {
            c.auth = kind;
            let up = Upstream::new(Ecosystem::Nuget, &c).unwrap();
            up.request(Method::GET, &url, &client, true).unwrap().build().unwrap()
        };
        let basic = built(AuthKind::Basic);
        // base64("alice:p:w")：密碼可含 `:`，只在第一個 `:` 分割
        assert_eq!(basic.headers()["authorization"], "Basic YWxpY2U6cDp3");
        assert_eq!(basic.headers()["accept"], "application/json");
        for name in ["cookie", "proxy-authorization", "x-nuget-apikey"] {
            assert!(basic.headers().get(name).is_none(), "{name}");
        }
        let key = built(AuthKind::Apikey);
        assert_eq!(key.headers()["x-nuget-apikey"], "alice:p:w");
        assert!(key.headers().get("authorization").is_none());
        let none = built(AuthKind::None);
        assert!(none.headers().get("authorization").is_none());
        assert!(none.headers().get("x-nuget-apikey").is_none());
        std::fs::remove_file(file).unwrap();
    }

    /// 憑證檔讀不到或格式不符時拒絕啟動；錯誤訊息不含內容。
    #[test]
    fn unreadable_or_malformed_credentials_refuse_to_start() {
        let mut c = cfg("https://nexus.corp/repository/npm/");
        c.auth = AuthKind::Bearer;
        c.credential_file = Some("/nonexistent/portia/credential".into());
        let err = Upstream::new(Ecosystem::Npm, &c).unwrap_err();
        assert!(err.contains("cannot read credential file"), "{err}");
        for (i, (kind, data)) in [
            (AuthKind::Bearer, &b""[..]),
            (AuthKind::Bearer, b"\n"),
            (AuthKind::Bearer, b"hunter2 x\n"),
            (AuthKind::Bearer, b"hunter2\nsecond\n"),
            (AuthKind::Bearer, b"hunter2\xff\n"),
            (AuthKind::Basic, b"hunter2\n"),
            (AuthKind::Basic, b":hunter2\n"),
        ]
        .into_iter()
        .enumerate()
        {
            let file = temp(&format!("bad{i}"), data);
            c.auth = kind;
            c.credential_file = Some(file.clone());
            let err = Upstream::new(Ecosystem::Npm, &c).unwrap_err();
            assert!(!err.contains("hunter2"), "{err}");
            std::fs::remove_file(file).unwrap();
        }
        let big = temp("big", &[b'a'; MAX_CREDENTIAL_BYTES + 1]);
        c.auth = AuthKind::Bearer;
        c.credential_file = Some(big.clone());
        assert!(Upstream::new(Ecosystem::Npm, &c).is_err());
        std::fs::remove_file(big).unwrap();
        // CA 檔讀不到或不是 PEM 也拒絕
        let mut c = cfg("https://nexus.corp/repository/npm/");
        c.ca_file = Some("/nonexistent/portia/ca.pem".into());
        assert!(Upstream::new(Ecosystem::Npm, &c).is_err());
        let empty = temp("ca", b"not a certificate\n");
        c.ca_file = Some(empty.clone());
        assert!(Upstream::new(Ecosystem::Npm, &c).is_err());
        std::fs::remove_file(empty).unwrap();
    }

    /// service index 內指向範圍外的資源不採用 (否則憑證或請求會被導到其他位置)。
    #[test]
    fn index_resources_outside_the_scope_are_ignored() {
        let up = Upstream::new(Ecosystem::Nuget, &cfg("https://nexus.corp/repository/nuget/index.json")).unwrap();
        let index = |flat: &str| {
            serde_json::json!({ "resources": [
                { "@id": flat, "@type": "PackageBaseAddress/3.0.0" },
                { "@id": "https://nexus.corp/repository/nuget/v3/registration", "@type": "RegistrationsBaseUrl" },
                { "@id": "https://evil.example/reg/", "@type": "RegistrationsBaseUrl/3.6.0" },
            ]})
        };
        let r = up.pick_resources(&index("https://nexus.corp/repository/nuget/v3/content"));
        assert_eq!(
            r.flat.unwrap().as_str(),
            "https://nexus.corp/repository/nuget/v3/content/"
        );
        assert_eq!(
            r.registration.unwrap().as_str(),
            "https://nexus.corp/repository/nuget/v3/registration/",
            "the out-of-scope 3.6.0 hive is skipped"
        );
        for bad in [
            "https://evil.example/v3/content/",
            "https://nexus.corp/repository/other/v3/content/",
            "https://nexus.corp/repository/nuget/../other/",
            "http://nexus.corp/repository/nuget/v3/content/",
            "https://u:p@nexus.corp/repository/nuget/v3/content/",
            "https://nexus.corp/repository/nuget/v3/content/?x=1",
            "https://nexus.corp/repository/nuget/v3/content/#x",
            "//evil.example/x/",
            "not a url",
        ] {
            assert!(up.pick_resources(&index(bad)).flat.is_none(), "{bad}");
        }
        assert!(up.pick_resources(&serde_json::json!({})).flat.is_none());
    }
}
