//! 轉送請求：檢查 Host、改寫 header、重複使用到 dev server 的連線、WebSocket。

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use hyper::body::{Body, Bytes, Frame, Incoming, SizeHint};
use hyper::client::conn::http1::{self, SendRequest};
use hyper::header::{
    CONNECTION, FORWARDED, HOST, HeaderMap, HeaderName, HeaderValue, PROXY_AUTHENTICATE, PROXY_AUTHORIZATION, TE,
    TRAILER, TRANSFER_ENCODING, UPGRADE,
};
use hyper::{Method, Request, Response, StatusCode, Version};
use hyper_util::rt::TokioIo;

use crate::control::{Core, Failure, OpenError, Route};
use crate::page;

/// 閒置的連線留多久：要比 Node.js 伺服器的 `keepAliveTimeout` (5 秒) 短，不撞上對方正在關閉
const IDLE: Duration = Duration::from_secs(4);
/// 每個名稱最多留幾條閒置的連線 (瀏覽器對同一個網站最多開 6 條)
const MAX_IDLE: usize = 6;

/// 回應的內容：dev server 的串流，或 umbriel 自己的頁面
pub enum Content {
    Upstream(Incoming),
    Page(Option<Bytes>),
}

impl Body for Content {
    type Data = Bytes;
    type Error = hyper::Error;

    fn poll_frame(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, hyper::Error>>> {
        match self.get_mut() {
            Content::Upstream(b) => Pin::new(b).poll_frame(cx),
            Content::Page(b) => Poll::Ready(b.take().map(|b| Ok(Frame::data(b)))),
        }
    }

    fn is_end_stream(&self) -> bool {
        match self {
            Content::Upstream(b) => b.is_end_stream(),
            Content::Page(b) => b.is_none(),
        }
    }

    fn size_hint(&self) -> SizeHint {
        match self {
            Content::Upstream(b) => b.size_hint(),
            Content::Page(b) => SizeHint::with_exact(b.as_ref().map_or(0, |b| b.len() as u64)),
        }
    }
}

fn own(res: Response<Bytes>) -> Response<Content> {
    res.map(|b| Content::Page(Some(b)))
}

/// 一條到 dev server 的 HTTP 連線
struct Upstream {
    send: SendRequest<Content>,
    failed: Failure,
    /// 用過至少一次
    reused: bool,
}

struct Idle {
    conn: Upstream,
    since: Instant,
}

pub struct Proxy {
    pub core: Arc<Core>,
    /// (名稱, 目的地) → 閒置的連線：名稱改指到別的 port 時不沿用
    idle: Mutex<HashMap<(String, Route), Vec<Idle>>>,
}

impl Proxy {
    pub fn new(core: Arc<Core>) -> Arc<Self> {
        Arc::new(Self {
            core,
            idle: Mutex::default(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<(String, Route), Vec<Idle>>> {
        self.idle.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn take(&self, key: &(String, Route)) -> Option<Upstream> {
        let mut g = self.lock();
        let list = g.get_mut(key)?;
        // 最近用過的先用
        while let Some(i) = list.pop() {
            if i.since.elapsed() < IDLE && i.conn.send.is_ready() {
                return Some(i.conn);
            }
        }
        None
    }

    /// 回應送完、連線可以再用時放回；過了 [`IDLE`] 由下一次放回時或這裡的計時清除
    fn give_back(self: &Arc<Self>, key: (String, Route), mut conn: Upstream) {
        let this = self.clone();
        tokio::spawn(async move {
            if conn.send.ready().await.is_err() {
                return;
            }
            conn.reused = true;
            {
                let mut g = this.lock();
                let list = g.entry(key.clone()).or_default();
                if list.len() < MAX_IDLE {
                    list.push(Idle {
                        conn,
                        since: Instant::now(),
                    });
                }
            }
            tokio::time::sleep(IDLE).await;
            let mut g = this.lock();
            if let Some(list) = g.get_mut(&key) {
                list.retain(|i| i.since.elapsed() < IDLE);
                if list.is_empty() {
                    g.remove(&key);
                }
            }
        });
    }

    async fn connect(&self, name: &str) -> Result<Upstream, OpenError> {
        let opened = self.core.open(name).await?;
        let (send, conn) = http1::handshake(TokioIo::new(opened.stream))
            .await
            .map_err(|_| OpenError::Timeout)?;
        tokio::spawn(conn.with_upgrades());
        Ok(Upstream {
            send,
            failed: opened.failed,
            reused: false,
        })
    }

    pub async fn handle(self: &Arc<Self>, mut req: Request<Incoming>) -> Response<Content> {
        let Some(cfg) = self.core.config() else {
            return own(page::unknown_host());
        };
        // Host 只能有一個；絕對網址的請求 (`GET https://…`) 與 CONNECT 是給一般 proxy 的，不收
        let mut hosts = req.headers().get_all(HOST).iter();
        let (Some(host), None) = (hosts.next().cloned(), hosts.next()) else {
            return own(page::bad_request());
        };
        if req.method() == Method::CONNECT || req.uri().authority().is_some() || req.version() != Version::HTTP_11 {
            return own(page::bad_request());
        }
        let Some((name, route)) = cfg.route(host.as_bytes()) else {
            return own(page::unknown_host());
        };
        let key = (name.to_string(), route.clone());
        let websocket = is_websocket(req.headers());
        let browser = websocket.then(|| hyper::upgrade::on(&mut req));
        clean(req.headers_mut());
        forwarded(req.headers_mut(), &host);
        if websocket {
            upgrade_headers(req.headers_mut());
        }
        match self.send(&key, req).await {
            Ok((mut res, conn)) => {
                *res.version_mut() = Version::HTTP_11;
                let switched = res.status() == StatusCode::SWITCHING_PROTOCOLS;
                clean(res.headers_mut());
                if !switched {
                    self.give_back(key, conn);
                    return res.map(Content::Upstream);
                }
                // 沒有要求升級卻回 101：不是合格的回應
                let Some(browser) = browser else {
                    return own(page::unavailable(
                        route,
                        &OpenError::Failed(crate::control::Reason::Other),
                    ));
                };
                upgrade_headers(res.headers_mut());
                let server = hyper::upgrade::on(&mut res);
                tokio::spawn(async move {
                    // 連線期間留著 conn
                    let _conn = conn;
                    if let (Ok(b), Ok(s)) = tokio::join!(browser, server) {
                        let _ = tokio::io::copy_bidirectional(&mut TokioIo::new(b), &mut TokioIo::new(s)).await;
                    }
                });
                res.map(|_| Content::Page(None))
            }
            Err(e) => own(page::unavailable(route, &e)),
        }
    }

    /// 送出請求。沿用的連線可能剛好被對方關閉：還沒送出的，或沒有內容的 GET、HEAD，換一條新的再送
    async fn send(
        &self,
        key: &(String, Route),
        req: Request<Incoming>,
    ) -> Result<(Response<Incoming>, Upstream), OpenError> {
        let again = (matches!(*req.method(), Method::GET | Method::HEAD) && req.body().is_end_stream()).then(|| {
            let mut r = Request::new(());
            *r.method_mut() = req.method().clone();
            *r.uri_mut() = req.uri().clone();
            *r.headers_mut() = req.headers().clone();
            r
        });
        let mut req = req.map(Content::Upstream);
        loop {
            let mut conn = match self.take(key) {
                Some(c) => c,
                None => self.connect(&key.0).await?,
            };
            let mut e = match conn.send.try_send_request(req).await {
                Ok(res) => return Ok((res, conn)),
                Err(e) => e,
            };
            if !conn.reused {
                return Err(OpenError::Failed(conn.failed.reason().await));
            }
            req = match (e.take_message(), &again) {
                (Some(r), _) => r,
                (None, Some(r)) => r.clone().map(|()| Content::Page(None)),
                (None, None) => return Err(OpenError::Failed(crate::control::Reason::Other)),
            };
        }
    }
}

fn is_websocket(h: &HeaderMap) -> bool {
    tokens(h, &CONNECTION).any(|t| t.eq_ignore_ascii_case("upgrade"))
        && h.get(UPGRADE)
            .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"))
}

fn tokens<'a>(h: &'a HeaderMap, name: &HeaderName) -> impl Iterator<Item = &'a str> {
    h.get_all(name)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
}

/// 移除只給這一段連線的 header (含 `Connection` 列出的)
fn clean(h: &mut HeaderMap) {
    let listed: Vec<HeaderName> = tokens(h, &CONNECTION)
        .filter_map(|t| HeaderName::from_bytes(t.as_bytes()).ok())
        // `Connection: host` 不能拿掉 Host
        .filter(|n| *n != HOST)
        .collect();
    for n in listed {
        h.remove(n);
    }
    for n in [
        CONNECTION,
        UPGRADE,
        TE,
        TRAILER,
        TRANSFER_ENCODING,
        PROXY_AUTHENTICATE,
        PROXY_AUTHORIZATION,
    ] {
        h.remove(n);
    }
    for n in ["keep-alive", "proxy-connection"] {
        h.remove(n);
    }
}

/// 告訴 dev server 外面是 HTTPS；瀏覽器帶來的同名 header 不採用
fn forwarded(h: &mut HeaderMap, host: &HeaderValue) {
    h.remove(FORWARDED);
    let sent: Vec<HeaderName> = h
        .keys()
        .filter(|n| n.as_str().starts_with("x-forwarded-"))
        .cloned()
        .collect();
    for n in sent {
        h.remove(n);
    }
    h.insert("x-forwarded-proto", HeaderValue::from_static("https"));
    h.insert("x-forwarded-host", host.clone());
}

fn upgrade_headers(h: &mut HeaderMap) {
    h.insert(CONNECTION, HeaderValue::from_static("upgrade"));
    h.insert(UPGRADE, HeaderValue::from_static("websocket"));
}
