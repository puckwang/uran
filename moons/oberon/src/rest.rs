//! GitLab 與 GitHub 共用的 REST 呼叫：不跟隨 redirect、總期限、重試、回應的上限與稽核紀錄。
//!
//! 錯誤訊息只含 method、路徑、HTTP 狀態 (GitHub 另有它回的說明)，不含 token (token 只在 header)。

use std::time::Duration;

use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderValue, USER_AGENT};
use reqwest::{Client, Method, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::Value;

/// 一次請求 (含讀取回應) 的上限
const TIMEOUT: Duration = Duration::from_secs(30);
/// 一個寫入 GitLab 的控制請求 (`comment`、`review`、`draft_publish` 等，見 `control.rs`) 的總期限：
/// 其中所有 API 呼叫的請求與重試前的等待合計 (以 [`with_deadline`] 設定，同一個請求的多次呼叫共用)；
/// 不在這種請求內的呼叫各自以此為期限。要小於 core 的留言逾時 (`COMMENT_TIMEOUT`，60 秒)：core 放棄等待時
/// oberon 已不再發出請求，逾時的結果 (可能已送出) 不會在 core 回報失敗之後才被送出或重送
pub const SEND_BUDGET: Duration = Duration::from_secs(45);
/// 可重試的錯誤最多重試幾次，與重試前等待的合計上限
const MAX_RETRIES: u32 = 2;
const MAX_RETRY_WAIT: Duration = Duration::from_secs(5);
/// 一個 JSON 回應的上限：遠大於正常的一頁 (100 筆)，只防止巨大的 test report、diff 用完記憶體
pub(crate) const MAX_JSON_BYTES: usize = 64 * 1024 * 1024;
/// 錯誤回應最多讀幾個位元組
const MAX_ERROR_BYTES: usize = 64 * 1024;
/// 錯誤訊息的固定前綴：確定沒有改動 GitLab (限流、期限到了還沒送出、連不上 GitLab、讀取失敗)，可以重試。
/// 控制通道以此在回覆加上 `retry: true` (只用於單一寫入的 op，見 `control.rs`)
pub const NOT_SENT: &str = "not sent: ";

/// 錯誤訊息的固定標記：寫入的結果不明。core 以此決定不再送出同樣的請求 (`Replays`)
pub const MAY_HAVE: &str = "may have been applied";

/// 確認沒有公開之後，拿掉錯誤中的 [`MAY_HAVE`]
pub(crate) fn unmarked(e: &str) -> String {
    e.replace(&format!(" ({MAY_HAVE})"), "")
        .replace(&format!(": {MAY_HAVE})"), ")")
}

/// 錯誤可能發生在 GitLab 已處理寫入之後 (5xx、逾時、回應讀不到)：不可直接再寫一次。
/// 確定沒處理的是 [`NOT_SENT`]、寫入前的讀取失敗、找不到留言，與 GitLab 拒絕的 4xx
pub fn maybe_applied(e: &str) -> bool {
    let rejected = e.contains(": HTTP 4") && !e.contains(MAY_HAVE);
    !(rejected || e.starts_with(NOT_SENT) || e.starts_with("GET ") || e.ends_with(" was not found"))
}

/// 讀不到回應的 body
#[derive(Debug)]
pub(crate) enum BodyError {
    TooLarge(usize),
    Read(reqwest::Error),
}

impl std::fmt::Display for BodyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge(max) => write!(f, "the response is larger than {} MiB", max / 1024 / 1024),
            Self::Read(e) => e.fmt(f),
        }
    }
}

/// 逐段讀回應，超過 `max` bytes 時錯誤 (先看 Content-Length，不讀完)
pub(crate) async fn read_body(mut resp: reqwest::Response, max: usize) -> Result<Vec<u8>, BodyError> {
    if resp.content_length().is_some_and(|n| n > max as u64) {
        return Err(BodyError::TooLarge(max));
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| BodyError::Read(e.without_url()))? {
        if out.len() + chunk.len() > max {
            return Err(BodyError::TooLarge(max));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

tokio::task_local! {
    /// 這個控制請求的總期限 ([`with_deadline`])
    static DEADLINE: std::time::Instant;
}

/// 在 `budget` 的總期限內執行 `f`：其中所有 API 呼叫共用這個期限 (期限到了就不再發出請求)
pub async fn with_deadline<F: std::future::Future>(budget: Duration, f: F) -> F::Output {
    DEADLINE.scope(std::time::Instant::now() + budget, f).await
}

/// 5xx 的重試：冪等的 method 可以重試；POST 與會改變狀態的 PUT (送出 draft) 可能已經處理，不重試
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Retry {
    Idempotent,
    RateLimitOnly,
}

/// 限流 (在處理前拒絕)：429；GitHub 的 403 有 `Retry-After` 或 `x-ratelimit-remaining: 0` 時也是
fn limited(auth: &Auth, resp: &reqwest::Response) -> bool {
    let h = resp.headers();
    resp.status() == StatusCode::TOO_MANY_REQUESTS
        || matches!(auth, Auth::GitHub(_))
            && resp.status() == StatusCode::FORBIDDEN
            && (h.contains_key(reqwest::header::RETRY_AFTER)
                || h.get("x-ratelimit-remaining").is_some_and(|v| v == "0"))
}

/// 可以重試的回應：`None` 不可重試；`Some(Retry-After)` (沒有或不是秒數時為 `None`，用 backoff)。
/// 429 是 GitLab 在處理前拒絕，都可以重試；502、503、504 可能已經處理，只重試冪等的請求
/// (POST、送出 draft 不重試，避免重複留言或建立 MR)。
fn retry_after(mode: Retry, limited: bool, resp: &reqwest::Response) -> Option<Option<Duration>> {
    let status = resp.status().as_u16();
    if !(limited || mode == Retry::Idempotent && matches!(status, 502..=504)) {
        return None;
    }
    Some(
        resp.headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(|s| Duration::from_secs(s.min(24 * 3600))),
    )
}
pub(crate) const PER_PAGE: usize = 100;
/// 分頁上限：超過時只取前面的頁 (To-Do 會在處理後標為 done，下次輪詢再取)
pub(crate) const MAX_PAGES: usize = 5;
/// 尚未交給 core 的 API 呼叫紀錄上限 (core 斷線時丟掉最舊的並計數)
const MAX_PENDING_CALLS: usize = 2000;

/// API 呼叫的紀錄 (稽核)：method、路徑 (不含 query)、狀態碼 (連線失敗為 0)、耗時。不含 body 與 token
#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub struct ApiCall {
    pub ts_ms: i64,
    pub method: String,
    pub path: String,
    pub status: u16,
    pub ms: u64,
}

static CALLS: std::sync::Mutex<(std::collections::VecDeque<ApiCall>, u64)> =
    std::sync::Mutex::new((std::collections::VecDeque::new(), 0));

pub(crate) fn log_call(method: &Method, path: &str, status: u16, started: std::time::Instant) {
    let path = path.split('?').next().unwrap_or("").chars().take(512).collect();
    let call = ApiCall {
        ts_ms: crate::time::now_ms(),
        method: method.as_str().to_string(),
        path,
        status,
        ms: started.elapsed().as_millis() as u64,
    };
    let mut g = CALLS.lock().unwrap_or_else(|e| e.into_inner());
    if g.0.len() >= MAX_PENDING_CALLS {
        g.0.pop_front();
        g.1 += 1;
    }
    g.0.push_back(call);
}

/// 取出尚未交給 core 的紀錄與期間丟掉的筆數
pub fn take_calls() -> (Vec<ApiCall>, u64) {
    let mut g = CALLS.lock().unwrap_or_else(|e| e.into_inner());
    let calls = g.0.drain(..).collect();
    (calls, std::mem::take(&mut g.1))
}

/// 交給 core 失敗 (斷線) 時放回去 (仍受上限)
pub fn restore_calls(calls: Vec<ApiCall>, dropped: u64) {
    let mut g = CALLS.lock().unwrap_or_else(|e| e.into_inner());
    g.1 += dropped;
    for c in calls.into_iter().rev() {
        if g.0.len() >= MAX_PENDING_CALLS {
            g.1 += 1;
            continue;
        }
        g.0.push_front(c);
    }
}
/// 分頁讀取最多的筆數：達到時可能不完整
pub const MAX_ITEMS: usize = PER_PAGE * MAX_PAGES;

/// 分頁取得的清單是否完整：達到 [`MAX_ITEMS`] 時可能還有下一頁 (視為不完整)。
pub fn listing_complete(len: usize) -> bool {
    len < MAX_ITEMS
}

/// 收到 `n` 筆後是否還要取下一頁。
pub(crate) fn more_pages(n: usize) -> bool {
    n >= PER_PAGE
}

/// 認證的方式
#[derive(Clone)]
pub(crate) enum Auth {
    /// GitLab 的 `PRIVATE-TOKEN`
    PrivateToken(String),
    /// GitHub App 的 JWT 或 installation token
    GitHub(String),
}

/// GitHub REST API 的版本 (`X-GitHub-Api-Version`)
const GITHUB_API_VERSION: &str = "2022-11-28";

impl Auth {
    fn headers(&self) -> Result<HeaderMap, String> {
        let secret = |v: &str| {
            let mut v = HeaderValue::from_str(v).map_err(|_| "invalid token".to_string())?;
            v.set_sensitive(true);
            Ok::<_, String>(v)
        };
        let mut h = HeaderMap::new();
        match self {
            Auth::PrivateToken(t) => {
                h.insert("PRIVATE-TOKEN", secret(t)?);
            }
            Auth::GitHub(t) => {
                h.insert(AUTHORIZATION, secret(&format!("Bearer {t}"))?);
                h.insert(ACCEPT, HeaderValue::from_static("application/vnd.github+json"));
                h.insert("X-GitHub-Api-Version", HeaderValue::from_static(GITHUB_API_VERSION));
                // GitHub 拒絕沒有 User-Agent 的請求；只有程式名稱，不含使用者的資料
                h.insert(USER_AGENT, HeaderValue::from_static("uran"));
            }
        }
        Ok(h)
    }
}

pub struct Rest {
    http: Client,
    api: String,
    auth: Auth,
    /// 每次呼叫的期限 [`SEND_BUDGET`] (測試可縮短)；在 [`with_deadline`] 內取較早的
    budget: Duration,
}

impl Rest {
    /// `api`：已驗證的 API 網址 (不含結尾的 `/`)。`https_only` 只有測試為 `false` (wiremock 為 http)
    pub(crate) fn new(api: String, auth: Auth, https_only: bool) -> Result<Self, String> {
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .https_only(https_only)
            .timeout(TIMEOUT)
            .build()
            .map_err(|e| format!("http client: {e}"))?;
        Ok(Self {
            http,
            api,
            auth,
            budget: SEND_BUDGET,
        })
    }

    /// 同一個連線池與網址，換成另一個憑證
    pub(crate) fn with_auth(&self, auth: Auth) -> Self {
        Self {
            http: self.http.clone(),
            api: self.api.clone(),
            auth,
            budget: self.budget,
        }
    }

    /// 測試用：縮短 [`SEND_BUDGET`] (只能縮短，不能延長)
    #[doc(hidden)]
    pub fn with_send_budget_for_tests(mut self, budget: Duration) -> Self {
        self.budget = budget.min(SEND_BUDGET);
        self
    }

    /// GitHub 拒絕的原因 (回應的 `message` 與 `errors[].message`)；其他為空字串
    async fn reason(&self, resp: reqwest::Response) -> String {
        if !matches!(self.auth, Auth::GitHub(_)) {
            return String::new();
        }
        let Ok(bytes) = read_body(resp, MAX_ERROR_BYTES).await else {
            return String::new();
        };
        let v: Value = serde_json::from_slice(&bytes).unwrap_or_default();
        let errors = v.get("errors").and_then(Value::as_array).into_iter().flatten();
        let text: Vec<&str> = std::iter::once(&v)
            .chain(errors)
            .filter_map(|e| e.get("message")?.as_str())
            .collect();
        if text.is_empty() {
            return String::new();
        }
        format!(" ({})", crate::clean(&text.join("; "), 300, true))
    }

    pub(crate) async fn send(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, String> {
        let mode = if method == Method::POST {
            Retry::RateLimitOnly
        } else {
            Retry::Idempotent
        };
        self.send_with(method, path, body, mode).await
    }

    /// 限流 (429) 與暫時的錯誤 (502、503、504，只限 [`Retry::Idempotent`]) 重試：最多 [`MAX_RETRIES`] 次、
    /// 等待合計不超過 [`MAX_RETRY_WAIT`]，每次請求與等待都在總期限 (`self.budget` 與 [`with_deadline`] 較早的) 之內：
    /// 期限到了就不再發出請求。確定沒有改動 GitLab 的錯誤以 [`NOT_SENT`] 開頭
    pub(crate) async fn request(
        &self,
        method: &Method,
        path: &str,
        body: Option<Value>,
        mode: Retry,
    ) -> Result<reqwest::Response, String> {
        let mut deadline = std::time::Instant::now() + self.budget;
        if let Ok(d) = DEADLINE.try_with(|d| *d) {
            deadline = deadline.min(d);
        }
        let read = matches!(*method, Method::GET | Method::HEAD);
        // 先前的嘗試可能已經改動 GitLab (冪等的寫入在 5xx 後重試)：之後的錯誤不能標示為沒送出
        let mut maybe_applied = false;
        let not_sent = |maybe_applied: bool| if maybe_applied { "" } else { NOT_SENT };
        let mut waited = Duration::ZERO;
        let mut attempt = 0;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return Err(format!(
                    "{}{method} {path}: out of time (retryable)",
                    not_sent(maybe_applied)
                ));
            }
            let mut req = self
                .http
                .request(method.clone(), format!("{}{path}", self.api))
                .timeout(left.min(TIMEOUT))
                .headers(self.auth.headers()?);
            if let Some(b) = &body {
                req = req.json(b);
            }
            // reqwest 的錯誤含網址 (只有 host 與路徑)；不輸出 token
            let started = std::time::Instant::now();
            let resp = req.send().await.map_err(|e| {
                log_call(method, path, 0, started);
                // 連線沒建立 (connection refused、DNS、proxy 拒絕)：請求沒有送出；其他的 (逾時、中斷) 寫入可能已處理
                let (sent, note) = if e.is_connect() || read {
                    (not_sent(maybe_applied), String::new())
                } else {
                    ("", format!(" ({MAY_HAVE})"))
                };
                format!("{sent}{method} {path}: {}{note}", e.without_url())
            })?;
            let status = resp.status();
            log_call(method, path, status.as_u16(), started);
            if status.is_success() {
                return Ok(resp);
            }
            // redirect 不跟隨：3xx 一律視為錯誤
            let limited = limited(&self.auth, &resp);
            let Some(after) = retry_after(mode, limited, &resp) else {
                // 不重試的暫時錯誤 (POST、送出 draft)：可能已經處理 (例如留言已發出)；
                // 重試後的 404：先前的嘗試可能已經處理 (例如 draft 已送出或已刪除而不存在)
                let note = if matches!(status.as_u16(), 502..=504) {
                    " (temporary, not retried: may have been applied)"
                } else if status == StatusCode::NOT_FOUND
                    && (attempt > 0 && mode == Retry::RateLimitOnly || maybe_applied)
                {
                    " (after a retry: may have been applied)"
                } else if !read && status.is_server_error() {
                    " (may have been applied)"
                } else {
                    ""
                };
                let sent = if read && note.is_empty() && !maybe_applied && status.is_server_error() {
                    NOT_SENT
                } else {
                    ""
                };
                // 404 以結尾判斷 (不存在)：不附說明
                let why = if status == StatusCode::NOT_FOUND {
                    String::new()
                } else {
                    self.reason(resp).await
                };
                return Err(format!("{sent}{method} {path}: HTTP {}{note}{why}", status.as_u16()));
            };
            let wait = after.unwrap_or(Duration::from_secs(1 << attempt));
            // 429 與讀取的 5xx 沒有改動 GitLab；寫入的 5xx 可能已經處理
            let applied_now = !limited && !read;
            if attempt >= MAX_RETRIES || waited + wait > MAX_RETRY_WAIT || std::time::Instant::now() + wait >= deadline
            {
                let hint = after
                    .map(|d| format!(", retry after {}s", d.as_secs()))
                    .unwrap_or_default();
                return Err(format!(
                    "{}{method} {path}: HTTP {} (retryable{hint})",
                    not_sent(maybe_applied || applied_now),
                    status.as_u16()
                ));
            }
            maybe_applied |= applied_now;
            tokio::time::sleep(wait).await;
            waited += wait;
            attempt += 1;
        }
    }

    pub(crate) async fn send_with(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        mode: Retry,
    ) -> Result<Value, String> {
        let resp = self.request(&method, path, body, mode).await?;
        if resp.status() == StatusCode::NO_CONTENT {
            return Ok(Value::Null);
        }
        // 寫入已成功，只是讀不到結果
        let note = if matches!(method, Method::GET | Method::HEAD) {
            String::new()
        } else {
            format!(" ({MAY_HAVE})")
        };
        let bytes = read_body(resp, MAX_JSON_BYTES)
            .await
            .map_err(|e| format!("{method} {path}: {e}{note}"))?;
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes).map_err(|e| format!("{method} {path}: invalid JSON: {e}{note}"))
    }

    pub(crate) async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, String> {
        let v = self.send(Method::GET, path, None).await?;
        serde_json::from_value(v).map_err(|e| format!("GET {path}: {e}"))
    }

    pub(crate) async fn get_pages<T: DeserializeOwned>(&self, path: &str) -> Result<Vec<T>, String> {
        let sep = if path.contains('?') { '&' } else { '?' };
        let mut out = Vec::new();
        for page in 1..=MAX_PAGES {
            let items: Vec<T> = self.get(&format!("{path}{sep}per_page={PER_PAGE}&page={page}")).await?;
            let more = more_pages(items.len());
            out.extend(items);
            if !more {
                break;
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod body_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// 只送一次固定回應的伺服器
    async fn serve(response: Vec<u8>) -> reqwest::Response {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", l.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let _ = s.read(&mut [0u8; 4096]).await;
            let _ = s.write_all(&response).await;
        });
        Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(url)
            .send()
            .await
            .unwrap()
    }

    /// 上限 (含)：不論有沒有 Content-Length；宣稱太大的不讀就拒絕
    #[tokio::test]
    async fn responses_have_a_size_limit() {
        let sized = |n: usize| {
            [
                format!("HTTP/1.1 200 OK\r\nContent-Length: {n}\r\n\r\n").into_bytes(),
                vec![b'x'; n],
            ]
            .concat()
        };
        let chunked = |n: usize| {
            let mut v = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
            for _ in 0..n {
                v.extend_from_slice(b"1\r\nx\r\n");
            }
            v.extend_from_slice(b"0\r\n\r\n");
            v
        };
        for ok in [sized(1000), chunked(1000)] {
            assert_eq!(read_body(serve(ok).await, 1000).await.unwrap().len(), 1000);
        }
        let claimed = b"HTTP/1.1 200 OK\r\nContent-Length: 99999999999\r\n\r\n".to_vec();
        for (bad, max) in [(sized(1001), 1000), (chunked(1001), 1000), (claimed, MAX_JSON_BYTES)] {
            assert!(matches!(
                read_body(serve(bad).await, max).await,
                Err(BodyError::TooLarge(_))
            ));
        }
        assert_eq!(
            BodyError::TooLarge(MAX_JSON_BYTES).to_string(),
            "the response is larger than 64 MiB"
        );
    }

    /// API 呼叫的紀錄：不含 query (可能有搜尋字串)；斷線時放回且受上限
    #[test]
    fn api_calls_drop_the_query() {
        let started = std::time::Instant::now();
        log_call(
            &Method::GET,
            "/projects/77/merge_requests?source_branch=x",
            200,
            started,
        );
        let (calls, _) = take_calls();
        let mine: Vec<ApiCall> = calls
            .iter()
            .filter(|c| c.path.starts_with("/projects/77/"))
            .cloned()
            .collect();
        assert_eq!(mine.len(), 1);
        assert_eq!(
            (mine[0].path.as_str(), mine[0].status),
            ("/projects/77/merge_requests", 200)
        );
        restore_calls(calls, 0);
        let (again, _) = take_calls();
        assert!(again.iter().any(|c| c.path == "/projects/77/merge_requests"));
        let flood: Vec<ApiCall> = (0..MAX_PENDING_CALLS + 5).map(|_| mine[0].clone()).collect();
        restore_calls(flood, 0);
        let (kept, dropped) = take_calls();
        assert_eq!(kept.len(), MAX_PENDING_CALLS);
        assert!(dropped >= 5);
    }
}
