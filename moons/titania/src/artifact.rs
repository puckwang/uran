//! Artifact 專用的網域 `uran-artifact.localhost` (docs/web/artifacts.md「隔離」)。
//!
//! 只有固定的檔案：空白頁、uran 的 script 與 Mermaid。沒有登入、API 與 cookie，也不經過 core；Artifact 的內容由
//! uran 的頁面以 postMessage 傳進來。空白頁有兩種：`/` 可以執行 Artifact 的 script，連線由 `Connection-Allowlist`
//! 擋下；`/static` 給不支援它的瀏覽器，只執行 `/lib/` 的 script。

use axum::body::Body;
use axum::http::header::{ALLOW, CONTENT_TYPE, HeaderName, HeaderValue};
use axum::http::{HeaderMap, Method, Response, StatusCode};
use uran_web_proto::artifacts::ARTIFACT_HOST;

use crate::control::Config;
use crate::page::Site;
use crate::{checks, security};

/// 偵測用：空白頁以它確認 `Connection-Allowlist` 有沒有生效 (兩個網域都有，內容固定為空)
pub const PROBE: &str = "/probe";

/// `https://uran-artifact.localhost:<port>`
pub fn origin(port: u16) -> String {
    format!("https://{ARTIFACT_HOST}:{port}")
}

/// 請求是給 Artifact 的網域
pub fn is_for(headers: &HeaderMap, port: u16) -> bool {
    checks::host(headers, ARTIFACT_HOST, port)
}

fn csp(main: &str, own: &str, script: &str) -> String {
    format!(
        "sandbox allow-scripts allow-downloads allow-modals; default-src 'none'; script-src {script}; \
connect-src {own}{PROBE} {main}{PROBE}; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; \
media-src data: blob:; worker-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors {main}"
    )
}

fn set(headers: &mut HeaderMap, name: &'static str, value: &str) {
    // 組不出合法的值時不留空：整個回應改成擋下全部
    let v = HeaderValue::from_str(value).unwrap_or(HeaderValue::from_static("default-src 'none'"));
    headers.insert(HeaderName::from_static(name), v);
}

/// 別的網域 (sandbox 內為不透明的 origin) 也讀得到：只用在沒有秘密的固定內容
fn readable(headers: &mut HeaderMap) {
    set(headers, "cross-origin-resource-policy", "cross-origin");
    set(headers, "access-control-allow-origin", "*");
}

/// `/probe` 的回應：空的 204
pub fn probe() -> Response<Body> {
    let mut res = Response::new(Body::empty());
    *res.status_mut() = StatusCode::NO_CONTENT;
    res
}

/// uran 的網域的 `/probe`：在 [`security::apply`] 之後呼叫
pub fn allow_probe(headers: &mut HeaderMap) {
    readable(headers);
}

/// 只看方法與完整的路徑 (不解碼、不正規化)；有查詢字串的一律 404
pub fn respond(cfg: &Config, site: &Site, method: &Method, path: &str, query: Option<&str>) -> Response<Body> {
    let (main, own) = (
        format!("https://{}:{}", cfg.hostname.as_str(), cfg.port),
        origin(cfg.port),
    );
    let shell = |script: &str| {
        let mut res = Response::new(Body::from(format!(
            "<!doctype html><meta charset=\"utf-8\"><script src=\"{own}/lib/shell.js\" data-main=\"{main}\"></script>"
        )));
        let h = res.headers_mut();
        set(h, "content-type", "text/html; charset=utf-8");
        set(h, "content-security-policy", &csp(&main, &own, script));
        // 只准連到自己：CSP 擋不住的 WebRTC、DNS 預查與預先連線也擋 (Chrome 152 起)
        set(h, "connection-allowlist", "(response-origin)");
        res
    };
    let mut res = if method != Method::GET {
        let mut res = status(StatusCode::METHOD_NOT_ALLOWED);
        res.headers_mut().insert(ALLOW, HeaderValue::from_static("GET"));
        res
    } else if query.is_some() {
        status(StatusCode::NOT_FOUND)
    } else {
        match path {
            // `data:`：一起收到的 script 以 import map 互相引用；頁面本來就能執行自己的 script，不因此多連到哪裡
            "/" => shell(&format!("'unsafe-inline' data: {own}/lib/")),
            "/static" => shell(&format!("{own}/lib/shell.js {own}/lib/bridge.js")),
            PROBE => probe(),
            _ => match path.strip_prefix("/lib/").and_then(|p| site.artifact_file(p)) {
                Some(a) => {
                    let mut res = Response::new(Body::from(a.body.clone()));
                    res.headers_mut()
                        .insert(CONTENT_TYPE, HeaderValue::from_static(a.content_type));
                    res
                }
                None => status(StatusCode::NOT_FOUND),
            },
        }
    };
    let h = res.headers_mut();
    if !h.contains_key("content-security-policy") {
        set(
            h,
            "content-security-policy",
            "default-src 'none'; frame-ancestors 'none'",
        );
    }
    readable(h);
    for (name, value) in [
        ("cross-origin-embedder-policy", "require-corp"),
        ("origin-agent-cluster", "?1"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("cache-control", "no-store"),
        ("x-dns-prefetch-control", "off"),
        ("permissions-policy", &security::permissions_policy("*")),
    ] {
        set(h, name, value);
    }
    res
}

fn status(s: StatusCode) -> Response<Body> {
    let mut res = Response::new(Body::empty());
    *res.status_mut() = s;
    res
}
