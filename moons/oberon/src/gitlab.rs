//! GitLab REST API (v4) 的最小集合：路徑只用數字 id 組成，不跟隨 redirect。
//!
//! 錯誤訊息只含 method、路徑與 HTTP 狀態，不含 token (token 只在 header)。

use std::time::Duration;

use reqwest::{Client, Method, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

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
const MAX_JSON_BYTES: usize = 64 * 1024 * 1024;
/// 錯誤訊息的固定前綴：確定沒有改動 GitLab (限流、期限到了還沒送出、連不上 GitLab、讀取失敗)，可以重試。
/// 控制通道以此在回覆加上 `retry: true` (只用於單一寫入的 op，見 `control.rs`)
pub const NOT_SENT: &str = "not sent: ";

/// 錯誤訊息的固定標記：寫入的結果不明。core 以此決定不再送出同樣的請求 (`Replays`)
pub const MAY_HAVE: &str = "may have been applied";

/// 錯誤可能發生在 GitLab 已處理寫入之後 (5xx、逾時、回應讀不到)：不可直接再寫一次。
/// 確定沒處理的是 [`NOT_SENT`]、寫入前的讀取失敗、找不到留言，與 GitLab 拒絕的 4xx
pub fn maybe_applied(e: &str) -> bool {
    let rejected = e.contains(": HTTP 4") && !e.contains(MAY_HAVE);
    !(rejected || e.starts_with(NOT_SENT) || e.starts_with("GET ") || e.ends_with(" was not found"))
}

/// 讀不到回應的 body
#[derive(Debug)]
enum BodyError {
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
async fn read_body(mut resp: reqwest::Response, max: usize) -> Result<Vec<u8>, BodyError> {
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

/// 刪除 draft note 的結果 ([`GitLab::delete_draft`])
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftGone {
    Deleted,
    /// 刪除前就不存在 (例如已送出)
    Missing,
    /// 暫時的錯誤後重試才發現不存在：這次刪除的，或原本就不存在
    Unsure,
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
enum Retry {
    Idempotent,
    RateLimitOnly,
}

/// 可以重試的回應：`None` 不可重試；`Some(Retry-After)` (沒有或不是秒數時為 `None`，用 backoff)。
/// 429 是 GitLab 在處理前拒絕，都可以重試；502、503、504 可能已經處理，只重試冪等的請求
/// (POST、送出 draft 不重試，避免重複留言或建立 MR)。
fn retry_after(mode: Retry, resp: &reqwest::Response) -> Option<Option<Duration>> {
    let status = resp.status().as_u16();
    if !(status == 429 || mode == Retry::Idempotent && matches!(status, 502..=504)) {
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
const PER_PAGE: usize = 100;
/// 分頁上限：超過時只取前面的頁 (To-Do 會在處理後標為 done，下次輪詢再取)
const MAX_PAGES: usize = 5;
/// 找一個討論串 ([`GitLab::find_discussion`]) 最多讀的頁數
const MAX_FIND_PAGES: usize = 100;
/// 尚未交給 core 的 API 呼叫紀錄上限 (core 斷線時丟掉最舊的並計數)
const MAX_PENDING_CALLS: usize = 2000;

/// GitLab API 呼叫的紀錄 (稽核)：method、路徑 (不含 query)、狀態碼 (連線失敗為 0)、耗時。不含 body 與 token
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

fn log_call(method: &Method, path: &str, status: u16, started: std::time::Instant) {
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

/// 檔案樹 ([`Gitlab::tree`]) 的頁數：項目含目錄，取得的檔案上限 (core 的 `uran claude add gitlab:` 為 1024) 加上目錄要放得下
const TREE_PAGES: usize = 30;
/// 檔案樹最多的筆數：達到時可能不完整
pub const MAX_TREE_ITEMS: usize = PER_PAGE * TREE_PAGES;

/// 分頁取得的清單是否完整：達到 [`MAX_ITEMS`] 時可能還有下一頁 (視為不完整)。
pub fn listing_complete(len: usize) -> bool {
    len < MAX_ITEMS
}

/// 收到 `n` 筆後是否還要取下一頁。
fn more_pages(n: usize) -> bool {
    n >= PER_PAGE
}
/// Developer 以上 (GitLab access level 30)
pub const DEVELOPER: u32 = 30;

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct User {
    pub id: u64,
    #[serde(default)]
    pub username: String,
}

/// `null` 視同沒有這個欄位 (`#[serde(default)]` 只處理缺少的欄位)
fn nullable<'de, D: serde::Deserializer<'de>, T: Default + Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    Option::<T>::deserialize(d).map(Option::unwrap_or_default)
}

/// To-Do 的對象；commit 等沒有 `iid` 的為 0
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TodoTarget {
    #[serde(default, deserialize_with = "nullable")]
    pub iid: u64,
    #[serde(default, deserialize_with = "nullable")]
    pub title: String,
}

/// To-Do 的專案；群組層級的 To-Do 沒有專案，id 為 0
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TodoProject {
    pub id: u64,
    #[serde(default)]
    pub path_with_namespace: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Todo {
    pub id: u64,
    pub action_name: String,
    pub author: User,
    #[serde(default, deserialize_with = "nullable")]
    pub target_type: String,
    #[serde(default, deserialize_with = "nullable")]
    pub target: TodoTarget,
    #[serde(default, deserialize_with = "nullable")]
    pub project: TodoProject,
    pub created_at: String,
    #[serde(default, deserialize_with = "nullable")]
    pub target_url: String,
}

/// label 篩選出的 MR 或 Issue (清單 API 的欄位)。
#[derive(Debug, Clone, Deserialize)]
pub struct Labeled {
    pub iid: u64,
    pub project_id: u64,
    #[serde(default)]
    pub title: String,
    pub author: User,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub updated_at: String,
    /// MR：草稿
    #[serde(default)]
    pub draft: bool,
    /// Issue：機密
    #[serde(default)]
    pub confidential: bool,
    /// MR：最新的 commit
    #[serde(default)]
    pub sha: Option<String>,
    #[serde(default)]
    pub web_url: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LabelRef {
    #[serde(default)]
    pub name: String,
}

/// label 的加入或移除紀錄 (誰、什麼時候)。
#[derive(Debug, Clone, Deserialize)]
pub struct LabelEvent {
    pub id: u64,
    #[serde(default)]
    pub user: Option<User>,
    #[serde(default)]
    pub label: Option<LabelRef>,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Project {
    pub id: u64,
    pub http_url_to_repo: String,
    #[serde(default)]
    pub default_branch: Option<String>,
    #[serde(default)]
    pub path_with_namespace: String,
    /// 自訂的 CI 設定檔路徑 (預設 `.gitlab-ci.yml`)
    #[serde(default)]
    pub ci_config_path: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MergeRequest {
    pub iid: u64,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    pub state: String,
    pub author: User,
    pub sha: Option<String>,
    pub source_branch: String,
    pub target_branch: String,
    #[serde(default)]
    pub web_url: String,
    #[serde(default)]
    pub diff_refs: Option<DiffRefs>,
    /// 變更的檔案數 (字串，超過上限時為 `"1000+"` 之類)
    #[serde(default)]
    pub changes_count: Option<String>,
    #[serde(default)]
    pub reviewers: Vec<User>,
    /// 來源分支最新的 pipeline (沒有時為 `None`)
    #[serde(default)]
    pub head_pipeline: Option<PipelineRef>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PipelineRef {
    pub id: u64,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub sha: String,
    /// 覆蓋率 (字串，例如 `"87.5"`)
    #[serde(default)]
    pub coverage: Option<String>,
    /// 執行 pipeline 的專案 (fork 的 MR 可能在來源專案執行)；沒有時為 0
    #[serde(default, deserialize_with = "nullable")]
    pub project_id: u64,
}

impl PipelineRef {
    /// 在 `project` 以外的專案 (fork) 執行：它的 job 與 report 不在 `project`
    pub fn elsewhere(&self, project: u64) -> bool {
        self.project_id != 0 && self.project_id != project
    }
}

/// MR 的一個版本 (每次 push 一個)
#[derive(Debug, Clone, Deserialize)]
pub struct MrVersion {
    pub id: u64,
    pub head_commit_sha: String,
    /// 和目標分支沒有共同祖先時 GitLab 回 `null`
    #[serde(default, deserialize_with = "nullable")]
    pub base_commit_sha: String,
    #[serde(default)]
    pub created_at: String,
}

/// MR 的一個版本的細節 (行上留言綁定 agent 審查的 commit 時用)
#[derive(Debug, Clone, Deserialize)]
pub struct MrVersionDetail {
    pub head_commit_sha: String,
    #[serde(default, deserialize_with = "nullable")]
    pub base_commit_sha: String,
    #[serde(default, deserialize_with = "nullable")]
    pub start_commit_sha: String,
    #[serde(default)]
    pub diffs: Vec<FileDiff>,
}

/// `repository/compare` 的結果
#[derive(Debug, Clone, Deserialize)]
pub struct Compare {
    #[serde(default)]
    pub diffs: Vec<FileDiff>,
    /// GitLab 比對逾時：`diffs` 不完整或是空的
    #[serde(default, deserialize_with = "nullable")]
    pub compare_timeout: bool,
}

/// pipeline 的 test report
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TestReport {
    #[serde(default)]
    pub total_count: u64,
    #[serde(default)]
    pub success_count: u64,
    #[serde(default)]
    pub failed_count: u64,
    #[serde(default)]
    pub skipped_count: u64,
    #[serde(default)]
    pub error_count: u64,
    #[serde(default, deserialize_with = "nullable")]
    pub test_suites: Vec<TestSuite>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TestSuite {
    #[serde(default, deserialize_with = "nullable")]
    pub name: String,
    #[serde(default)]
    pub total_count: u64,
    #[serde(default)]
    pub failed_count: u64,
    #[serde(default)]
    pub error_count: u64,
    #[serde(default, deserialize_with = "nullable")]
    pub test_cases: Vec<TestCase>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TestCase {
    #[serde(default, deserialize_with = "nullable")]
    pub status: String,
    #[serde(default, deserialize_with = "nullable")]
    pub name: String,
    #[serde(default, deserialize_with = "nullable")]
    pub classname: String,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub system_output: Option<String>,
}

/// repo tree 的一個項目 (`recursive=true`：只有 blob、submodule (`commit`) 與目錄)
#[derive(Debug, Clone, Deserialize)]
pub struct TreeEntry {
    #[serde(default)]
    pub id: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub mode: String,
}

/// `repository/files/:path` 的 header
#[derive(Debug, Clone)]
pub struct FileInfo {
    pub blob_id: String,
    pub size: u64,
}

/// 程式碼搜尋的一筆結果
#[derive(Debug, Clone, Deserialize)]
pub struct Blob {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub startline: u64,
    #[serde(default)]
    pub data: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct DiffRefs {
    /// 和目標分支沒有共同祖先時 GitLab 回 `null`
    #[serde(default, deserialize_with = "nullable")]
    pub base_sha: String,
    #[serde(default, deserialize_with = "nullable")]
    pub head_sha: String,
    #[serde(default, deserialize_with = "nullable")]
    pub start_sha: String,
}

/// 討論串 (一般留言也是只有一則的討論串)
#[derive(Debug, Clone, Deserialize)]
pub struct Discussion {
    /// GitLab 的 discussion id (hex)
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub notes: Vec<Note>,
}

/// 讀到的討論串 (舊到新)；`complete` 為否時可能還有較舊的沒有讀到
#[derive(Debug, Clone)]
pub struct Discussions {
    pub items: Vec<Discussion>,
    pub complete: bool,
}

/// 程式碼行上的留言位置
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct Position {
    #[serde(default)]
    pub new_path: Option<String>,
    #[serde(default)]
    pub old_path: Option<String>,
    #[serde(default)]
    pub new_line: Option<u64>,
    #[serde(default)]
    pub old_line: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Commit {
    pub id: String,
    #[serde(default)]
    pub author_email: String,
    #[serde(default)]
    pub message: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Label {
    pub name: String,
}

/// MR 的一個檔案的差異
#[derive(Debug, Clone, Deserialize)]
pub struct FileDiff {
    #[serde(default)]
    pub old_path: String,
    #[serde(default)]
    pub new_path: String,
    #[serde(default)]
    pub diff: String,
    #[serde(default)]
    pub new_file: bool,
    #[serde(default)]
    pub deleted_file: bool,
    #[serde(default)]
    pub renamed_file: bool,
    /// GitLab 沒有給完整的 diff (檔案太大或被收合)：`diff` 是空的或不完整
    #[serde(default)]
    pub too_large: bool,
    #[serde(default)]
    pub collapsed: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MrRef {
    pub iid: u64,
    pub author: User,
    /// 來源分支所在的專案 (fork 的 MR 與目標專案不同)；沒有或為 `null` (fork 已刪除) 時為 0
    #[serde(default, deserialize_with = "nullable")]
    pub source_project_id: u64,
    #[serde(default)]
    pub target_branch: String,
    #[serde(default)]
    pub web_url: String,
}

impl MrRef {
    /// 來源分支明確在 `project` 以外的專案 (fork)：只是同名，與 `project` 的分支無關。
    /// 判斷不出來源 (0) 時不算
    pub fn from_elsewhere(&self, project: u64) -> bool {
        self.source_project_id != 0 && self.source_project_id != project
    }
}

#[derive(Debug, Clone, Deserialize, serde::Serialize, PartialEq, Eq)]
pub struct Created {
    pub iid: u64,
    #[serde(default)]
    pub web_url: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Issue {
    pub iid: u64,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    pub state: String,
    pub author: User,
    #[serde(default)]
    pub web_url: String,
    #[serde(default)]
    pub labels: Vec<String>,
    /// 機密 Issue (沒有這個欄位時視為機密，fail closed)
    #[serde(default = "yes")]
    pub confidential: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
pub struct Note {
    pub id: u64,
    pub body: String,
    pub author: User,
    pub created_at: String,
    #[serde(default)]
    pub system: bool,
    #[serde(default)]
    pub position: Option<Position>,
    /// internal note (新版 GitLab 同時回傳 `internal` 與舊名 `confidential`)
    #[serde(default)]
    pub internal: bool,
    #[serde(default)]
    pub(crate) confidential: bool,
    /// 可解決的留言 (MR 的討論串)；`resolved` 為目前是否已解決
    #[serde(default)]
    pub resolvable: bool,
    #[serde(default)]
    pub resolved: bool,
}

impl Note {
    /// internal note (任一個欄位為 true)
    pub fn is_internal(&self) -> bool {
        self.internal || self.confidential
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
}

#[cfg(test)]
mod note_tests {
    use super::*;

    /// 新版 GitLab 同時回傳 `internal` 與 `confidential`：兩個都能解析，任一為 true 即 internal
    #[test]
    fn internal_and_confidential_both_parse() {
        let base = serde_json::json!({"id": 1, "body": "x", "author": {"id": 1, "username": "a"}, "created_at": "t"});
        for (extra, want) in [
            (serde_json::json!({"internal": true, "confidential": true}), true),
            (serde_json::json!({"internal": false, "confidential": true}), true),
            (serde_json::json!({"confidential": false}), false),
            (serde_json::json!({}), false),
        ] {
            let mut v = base.clone();
            for (k, x) in extra.as_object().unwrap() {
                v[k] = x.clone();
            }
            let n: Note = serde_json::from_value(v).unwrap();
            assert_eq!(n.is_internal(), want, "{extra}");
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
struct Member {
    access_level: u32,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    membership_state: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct Branch {
    commit: BranchCommit,
    /// 受保護的分支 (Developer 權限讀得到；讀不到時視為受保護)
    #[serde(default = "protected_unknown")]
    protected: bool,
}

fn protected_unknown() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
struct BranchCommit {
    id: String,
}

/// 程式碼搜尋一次取得的筆數
pub const SEARCH_RESULTS: usize = 50;

/// GitLab 的 discussion id：1 到 64 個 hex 字元
pub fn valid_discussion_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// 放進 URL 路徑或 query 的字串：英數與 `-_.` 以外一律 percent-encoding。
pub fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// draft note 放的位置
#[derive(Debug, Clone, Copy)]
pub enum DraftAt<'a> {
    /// MR 本身 (新的 thread)
    Mr,
    /// 回在既有的 thread (GitLab 的 discussion id)
    Reply(&'a str),
    /// 程式碼行上
    Line(&'a DiffRefs, &'a LineRef),
}

/// bot 的 draft note (`gitlab.mr.comment_draft`：WebUI 列出、送出、刪除)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftNote {
    pub id: u64,
    pub note: String,
    /// 程式碼行上的 draft：檔案與行號
    pub path: Option<String>,
    pub line: Option<u64>,
    /// 回在既有的 thread
    pub reply: bool,
}

/// 程式碼行上留言的 `position` (留言與 draft note 共用)
fn diff_position(refs: &DiffRefs, at: &LineRef) -> Value {
    let mut position = json!({
        "position_type": "text",
        "base_sha": refs.base_sha,
        "start_sha": refs.start_sha,
        "head_sha": refs.head_sha,
        "new_path": at.new_path,
        "old_path": at.old_path,
    });
    if let Some(l) = at.old_line {
        position["old_line"] = json!(l);
    }
    if let Some(l) = at.new_line {
        position["new_line"] = json!(l);
    }
    position
}

/// 程式碼行上的留言位置 (GitLab 的 `position`)：改名的檔案兩個路徑不同；未變更的行 (context) 兩個行號都要給
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineRef {
    pub old_path: String,
    pub new_path: String,
    pub old_line: Option<u64>,
    pub new_line: Option<u64>,
}

impl LineRef {
    /// agent 指定的 `path` 第 `line` 行 (`old_side`：舊版的行號，例如被刪除的行)，依 MR 的差異 `diffs` 補上
    /// 舊路徑與另一側的行號。找不到檔案或 diff 不完整 (太大、收合) 時只給指定的一側，由 GitLab 判斷
    pub fn resolve(diffs: &[FileDiff], path: &str, line: u64, old_side: bool) -> Self {
        let file = diffs.iter().find(|d| {
            if old_side {
                d.old_path == path
            } else {
                d.new_path == path
            }
        });
        let single = |old_path: &str, new_path: &str| LineRef {
            old_path: old_path.to_string(),
            new_path: new_path.to_string(),
            old_line: old_side.then_some(line),
            new_line: (!old_side).then_some(line),
        };
        let Some(f) = file.filter(|f| !f.old_path.is_empty() && !f.new_path.is_empty()) else {
            return single(path, path);
        };
        if f.too_large || f.collapsed || f.diff.is_empty() {
            return single(&f.old_path, &f.new_path);
        }
        match map_line(&f.diff, line, old_side) {
            Some((old_line, new_line)) => LineRef {
                old_path: f.old_path.clone(),
                new_path: f.new_path.clone(),
                old_line,
                new_line,
            },
            None => single(&f.old_path, &f.new_path),
        }
    }
}

/// `@@ -a[,b] +c[,d] @@` 的 (a, c)
fn hunk_start(line: &str) -> Option<(u64, u64)> {
    let rest = line.strip_prefix("@@ -")?;
    let (old, rest) = rest.split_once(" +")?;
    let (new, _) = rest.split_once(" @@")?;
    let first = |s: &str| s.split(',').next()?.parse::<u64>().ok();
    Some((first(old)?, first(new)?))
}

/// diff (GitLab 的 `diff`，從 `@@` 開始) 中一側第 `line` 行對應的 (舊行號, 新行號)：新增的行只有新、刪除的行只有舊，
/// 未變更的行 (hunk 內的 context 或 hunk 之間) 兩者都有。格式不明時 `None`
fn map_line(diff: &str, line: u64, old_side: bool) -> Option<(Option<u64>, Option<u64>)> {
    // 未變更的行：另一側的行號 = 這一側 + 位移 (`o`、`n` 為同一行在兩側的行號)
    let both = |o: u64, n: u64| -> Option<(Option<u64>, Option<u64>)> {
        let other = if old_side {
            (line + n).checked_sub(o)?
        } else {
            (line + o).checked_sub(n)?
        };
        let pair = if old_side {
            (Some(line), Some(other))
        } else {
            (Some(other), Some(line))
        };
        (other >= 1).then_some(pair)
    };
    let (mut o, mut n) = (1u64, 1u64);
    let mut in_hunk = false;
    for l in diff.lines() {
        if l.starts_with("@@") {
            let (a, c) = hunk_start(l)?;
            // hunk 之間未變更的行 (行號 0 表示空的一側，例如新檔案)
            let (a1, c1) = (a.max(1), c.max(1));
            if old_side && line < a1 || !old_side && line < c1 {
                return both(a1, c1);
            }
            (o, n) = (a1, c1);
            in_hunk = true;
            continue;
        }
        if !in_hunk {
            continue;
        }
        match l.as_bytes().first() {
            Some(b'+') => {
                if !old_side && n == line {
                    return Some((None, Some(line)));
                }
                n += 1;
            }
            Some(b'-') => {
                if old_side && o == line {
                    return Some((Some(line), None));
                }
                o += 1;
            }
            Some(b'\\') => {}
            _ => {
                if (if old_side { o } else { n }) == line {
                    return Some((Some(o), Some(n)));
                }
                o += 1;
                n += 1;
            }
        }
    }
    both(o, n)
}

/// MR 或 Issue
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mr,
    Issue,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "mr" => Some(Kind::Mr),
            "issue" => Some(Kind::Issue),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Mr => "mr",
            Kind::Issue => "issue",
        }
    }

    pub fn api(self) -> &'static str {
        match self {
            Kind::Mr => "merge_requests",
            Kind::Issue => "issues",
        }
    }
}

pub struct GitLab {
    http: Client,
    api: String,
    token: String,
    /// 每次呼叫的期限 [`SEND_BUDGET`] (測試可縮短)；在 [`with_deadline`] 內取較早的
    budget: Duration,
}

/// PUT 的回應中 `<role>s` 與送出的 `ids` 不同時為錯誤：GitLab 不回錯誤，只留下它接受的人
/// (GitLab Free 的 MR 與 Issue 只能有一位、帳號不是專案成員)。回應沒有這個欄位時無法比對，視為成功
fn people_applied(v: &Value, role: &str, ids: &[u64]) -> Result<(), String> {
    let Some(now) = v.get(format!("{role}s")).and_then(Value::as_array) else {
        return Ok(());
    };
    let set: Vec<u64> = now.iter().filter_map(|u| u.get("id")?.as_u64()).collect();
    if set.len() == ids.len() && ids.iter().all(|i| set.contains(i)) {
        return Ok(());
    }
    let names: Vec<String> = now
        .iter()
        .filter_map(|u| u.get("username")?.as_str())
        .map(|u| crate::clean(u, 64, true))
        .collect();
    Err(format!(
        "GitLab did not apply every {role}: it now has {}. GitLab Free allows only one {role}, and each must be a member of the project",
        if names.is_empty() {
            "none".to_string()
        } else {
            names.join(", ")
        }
    ))
}

impl GitLab {
    /// `base` 為已驗證的 `https://host[:port]`。
    pub fn new(base: &str, token: &str) -> Result<Self, String> {
        Self::build(base, token, true)
    }

    /// 測試用 (wiremock 為 http)。
    #[doc(hidden)]
    pub fn new_insecure_for_tests(base: &str, token: &str) -> Result<Self, String> {
        Self::build(base, token, false)
    }

    fn build(base: &str, token: &str, https_only: bool) -> Result<Self, String> {
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .https_only(https_only)
            .timeout(TIMEOUT)
            .build()
            .map_err(|e| format!("http client: {e}"))?;
        Ok(Self {
            http,
            api: format!("{}/api/v4", base.trim_end_matches('/')),
            token: token.to_string(),
            budget: SEND_BUDGET,
        })
    }

    /// 測試用：縮短 [`SEND_BUDGET`] (只能縮短，不能延長)
    #[doc(hidden)]
    pub fn with_send_budget_for_tests(mut self, budget: Duration) -> Self {
        self.budget = budget.min(SEND_BUDGET);
        self
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    async fn send(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, String> {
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
    async fn request(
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
                .header("PRIVATE-TOKEN", &self.token);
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
            let Some(after) = retry_after(mode, &resp) else {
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
                return Err(format!("{sent}{method} {path}: HTTP {}{note}", status.as_u16()));
            };
            let wait = after.unwrap_or(Duration::from_secs(1 << attempt));
            // 429 與讀取的 5xx 沒有改動 GitLab；寫入的 5xx 可能已經處理
            let applied_now = status != StatusCode::TOO_MANY_REQUESTS && !read;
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

    async fn send_with(&self, method: Method, path: &str, body: Option<Value>, mode: Retry) -> Result<Value, String> {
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

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, String> {
        let v = self.send(Method::GET, path, None).await?;
        serde_json::from_value(v).map_err(|e| format!("GET {path}: {e}"))
    }

    async fn get_pages<T: DeserializeOwned>(&self, path: &str) -> Result<Vec<T>, String> {
        self.get_pages_up_to(path, MAX_PAGES).await
    }

    /// 最多 `max_pages` 頁 (筆數達 `max_pages * PER_PAGE` 時可能不完整)
    async fn get_pages_up_to<T: DeserializeOwned>(&self, path: &str, max_pages: usize) -> Result<Vec<T>, String> {
        let sep = if path.contains('?') { '&' } else { '?' };
        let mut out = Vec::new();
        for page in 1..=max_pages {
            let items: Vec<T> = self.get(&format!("{path}{sep}per_page={PER_PAGE}&page={page}")).await?;
            let more = more_pages(items.len());
            out.extend(items);
            if !more {
                break;
            }
        }
        Ok(out)
    }

    /// 一頁清單 (agent 的 list_* tool)：`path` 已含檢查並編碼過的 query、`per_page` 與 `page`；回傳原始物件，
    /// 由 [`crate::listing::item`] 挑欄位
    pub async fn list_page(&self, path: &str) -> Result<Vec<Value>, String> {
        self.get(path).await
    }

    /// WebUI 的讀取 ([`crate::web`])：`path` 已檢查並編碼；回傳原始 JSON，由呼叫端挑欄位
    pub async fn web_get(&self, path: &str) -> Result<Value, String> {
        self.send(Method::GET, path, None).await
    }

    /// WebUI 的寫入 ([`crate::web`])：只有 POST、PUT、DELETE
    pub async fn web_write(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, String> {
        if !matches!(method, Method::POST | Method::PUT | Method::DELETE) {
            return Err("invalid method".into());
        }
        self.send(method, path, body).await
    }

    /// token 的擁有者 (init 時確認等於 `bot_username`)。
    pub async fn current_user(&self) -> Result<User, String> {
        self.get("/user").await
    }

    /// 範圍內 (群組或專案) 開啟中、帶有 `label` 的 MR 或 Issue。`target` 為 `groups/<path>` 或 `projects/<id>`。
    pub async fn labeled(&self, kind: Kind, target: &str, label: &str) -> Result<Vec<Labeled>, String> {
        self.get_pages(&format!(
            "/{target}/{}?state=opened&labels={}",
            kind.api(),
            encode(label)
        ))
        .await
    }

    /// MR 或 Issue 的 label 紀錄 (誰加了哪個 label)。
    pub async fn label_events(&self, kind: Kind, project: u64, iid: u64) -> Result<Vec<LabelEvent>, String> {
        self.get_pages(&format!(
            "/projects/{project}/{}/{iid}/resource_label_events",
            kind.api()
        ))
        .await
    }

    /// MR 或 Issue 加上或移除 label (不存在的 label 由 GitLab 建立)。
    pub async fn set_labels(
        &self,
        kind: Kind,
        project: u64,
        iid: u64,
        add: &[String],
        remove: &[String],
    ) -> Result<(), String> {
        let body = json!({"add_labels": add.join(","), "remove_labels": remove.join(",")});
        self.send(
            Method::PUT,
            &format!("/projects/{project}/{}/{iid}", kind.api()),
            Some(body),
        )
        .await
        .map(drop)
    }

    /// username 完全相同 (不分大小寫) 的使用者 id；找不到為錯誤。
    pub async fn user_id(&self, username: &str) -> Result<u64, String> {
        let users: Vec<User> = self
            .get(&format!("/users?username={}", username.to_ascii_lowercase()))
            .await?;
        users
            .into_iter()
            .find(|u| u.username.eq_ignore_ascii_case(username))
            .map(|u| u.id)
            .ok_or_else(|| format!("user {username} was not found"))
    }

    /// MR 的 reviewer 整組換成 `ids` (空的表示全部移除)；GitLab 沒有照做時為錯誤 ([`people_applied`])。
    pub async fn set_reviewers(&self, project: u64, iid: u64, ids: &[u64]) -> Result<(), String> {
        self.set_people(Kind::Mr, project, iid, "reviewer", ids).await
    }

    /// MR 或 Issue 的 assignee 整組換成 `ids`，同 [`GitLab::set_reviewers`]。
    pub async fn set_assignees(&self, kind: Kind, project: u64, iid: u64, ids: &[u64]) -> Result<(), String> {
        self.set_people(kind, project, iid, "assignee", ids).await
    }

    async fn set_people(&self, kind: Kind, project: u64, iid: u64, role: &str, ids: &[u64]) -> Result<(), String> {
        let body = json!({format!("{role}_ids"): ids});
        let path = format!("/projects/{project}/{}/{iid}", kind.api());
        let v = self.send(Method::PUT, &path, Some(body)).await?;
        people_applied(&v, role, ids)
    }

    /// bot 未完成的 To-Do。逐筆解析：格式不明的一筆只記 log，不影響其他的
    pub async fn todos(&self) -> Result<Vec<Todo>, String> {
        let items: Vec<Value> = self.get_pages("/todos?state=pending").await?;
        Ok(items
            .into_iter()
            .filter_map(|v| {
                let id = v.get("id").and_then(Value::as_u64).unwrap_or(0);
                serde_json::from_value(v)
                    .map_err(|e| eprintln!("oberon: To-Do {id}: {e}"))
                    .ok()
            })
            .collect())
    }

    pub async fn mark_done(&self, todo: u64) -> Result<(), String> {
        self.send(Method::POST, &format!("/todos/{todo}/mark_as_done"), Some(json!({})))
            .await
            .map(drop)
    }

    /// 使用者在專案 (含繼承) 的角色；非成員、停用、未接受邀請為 `None`。
    pub async fn access_level(&self, project: u64, user: u64) -> Result<Option<u32>, String> {
        match self
            .get::<Member>(&format!("/projects/{project}/members/all/{user}"))
            .await
        {
            Ok(m)
                if m.state.as_deref().is_none_or(|s| s == "active")
                    && m.membership_state.as_deref().is_none_or(|s| s == "active") =>
            {
                Ok(Some(m.access_level))
            }
            Ok(_) => Ok(None),
            Err(e) if e.ends_with("HTTP 404") => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub async fn project(&self, id: u64) -> Result<Project, String> {
        self.get(&format!("/projects/{id}")).await
    }

    /// `group/project` 路徑 (呼叫端先以 `valid_path` 檢查)。
    pub async fn project_by_path(&self, path: &str) -> Result<Project, String> {
        self.get(&format!("/projects/{}", encode(path))).await
    }

    pub async fn merge_request(&self, project: u64, iid: u64) -> Result<MergeRequest, String> {
        self.get(&format!("/projects/{project}/merge_requests/{iid}")).await
    }

    pub async fn issue(&self, project: u64, iid: u64) -> Result<Issue, String> {
        self.get(&format!("/projects/{project}/issues/{iid}")).await
    }

    pub async fn notes(&self, kind: Kind, project: u64, iid: u64) -> Result<Vec<Note>, String> {
        // 新到舊取 (分頁上限內保留最新的留言，含觸發的那則)，再反轉為舊到新
        let mut notes: Vec<Note> = self
            .get_pages(&format!(
                "/projects/{project}/{}/{iid}/notes?sort=desc&order_by=created_at",
                kind.api()
            ))
            .await?;
        notes.reverse();
        Ok(notes)
    }

    /// 分支最新的 commit (branch 名稱已驗證，以 percent-encoding 放入路徑)。
    pub async fn branch_head(&self, project: u64, branch: &str) -> Result<String, String> {
        self.get::<Branch>(&format!("/projects/{project}/repository/branches/{}", encode(branch)))
            .await
            .map(|b| b.commit.id)
    }

    /// 分支最新的 commit 與是否受保護 (`GET /repository/branches/:branch` 的 `protected`，Developer 讀得到；
    /// 沒有這個欄位時視為受保護，fail closed)；分支不存在為 `None`。
    pub async fn branch_state_opt(&self, project: u64, branch: &str) -> Result<Option<(String, bool)>, String> {
        match self
            .get::<Branch>(&format!("/projects/{project}/repository/branches/{}", encode(branch)))
            .await
        {
            Ok(b) => Ok(Some((b.commit.id, b.protected))),
            Err(e) if e.ends_with("HTTP 404") => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// 分支、tag 或 commit 指向的 commit (`GET /repository/commits/:ref`)；不存在為 `None`。
    pub async fn ref_commit_opt(&self, project: u64, r: &str) -> Result<Option<String>, String> {
        match self
            .get::<Commit>(&format!("/projects/{project}/repository/commits/{}", encode(r)))
            .await
        {
            Ok(c) => Ok(Some(c.id)),
            Err(e) if e.ends_with("HTTP 404") => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// 分支最新的 commit；分支不存在為 `None`。
    pub async fn branch_head_opt(&self, project: u64, branch: &str) -> Result<Option<String>, String> {
        match self.branch_head(project, branch).await {
            Ok(sha) => Ok(Some(sha)),
            Err(e) if e.ends_with("HTTP 404") => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// 一頁討論串與總頁數 (`X-Total-Pages`；GitLab 沒有給時為 `None`)
    async fn discussions_page(
        &self,
        kind: Kind,
        project: u64,
        iid: u64,
        page: usize,
    ) -> Result<(Vec<Discussion>, Option<usize>), String> {
        let path = format!(
            "/projects/{project}/{}/{iid}/discussions?per_page={PER_PAGE}&page={page}",
            kind.api()
        );
        let resp = self.request(&Method::GET, &path, None, Retry::Idempotent).await?;
        let total = resp
            .headers()
            .get("x-total-pages")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok());
        let bytes = read_body(resp, MAX_JSON_BYTES)
            .await
            .map_err(|e| format!("GET {path}: {e}"))?;
        let items = serde_json::from_slice(&bytes).map_err(|e| format!("GET {path}: invalid JSON: {e}"))?;
        Ok((items, total))
    }

    /// 討論串 (含程式碼行上的討論)，舊到新。這個 API 只能由舊到新分頁：超過 [`MAX_PAGES`] 頁時依總頁數
    /// 改讀最後的幾頁 (保留最新的)
    pub async fn discussions(&self, kind: Kind, project: u64, iid: u64) -> Result<Discussions, String> {
        let (mut items, total) = self.discussions_page(kind, project, iid, 1).await?;
        let mut more = more_pages(items.len());
        let skipped = total.filter(|_| more).map_or(0, |t| t.saturating_sub(MAX_PAGES));
        if skipped > 0 {
            items.clear();
        }
        let mut page = 1 + skipped.max(1);
        while more && page <= skipped + MAX_PAGES {
            let (next, _) = self.discussions_page(kind, project, iid, page).await?;
            more = more_pages(next.len());
            items.extend(next);
            page += 1;
        }
        let complete = skipped == 0 && listing_complete(items.len());
        Ok(Discussions { items, complete })
    }

    /// 符合條件的討論串：先找第一頁，再由最新的一頁往前 (沒有總頁數時由舊到新)，最多 [`MAX_FIND_PAGES`] 頁
    pub async fn find_discussion(
        &self,
        kind: Kind,
        project: u64,
        iid: u64,
        want: impl Fn(&Discussion) -> bool,
    ) -> Result<Option<Discussion>, String> {
        let (items, total) = self.discussions_page(kind, project, iid, 1).await?;
        let mut more = more_pages(items.len());
        if let Some(d) = items.into_iter().find(&want) {
            return Ok(Some(d));
        }
        for n in 2..=total.unwrap_or(MAX_FIND_PAGES).min(MAX_FIND_PAGES) {
            if !more {
                break;
            }
            let page = total.map_or(n, |t| t + 2 - n);
            let (items, _) = self.discussions_page(kind, project, iid, page).await?;
            // 由新到舊時最後一頁本來就可能不滿
            more = total.is_some() || more_pages(items.len());
            if let Some(d) = items.into_iter().find(&want) {
                return Ok(Some(d));
            }
        }
        Ok(None)
    }

    /// MR 的檔案差異 (`/diffs`，GitLab 15.7 以上)，最多 [`MAX_PAGES`] 頁
    pub async fn mr_diffs(&self, project: u64, iid: u64) -> Result<Vec<FileDiff>, String> {
        self.get_pages(&format!("/projects/{project}/merge_requests/{iid}/diffs"))
            .await
    }

    /// MR 的一個版本：diff refs 與當時的檔案差異 (`versions/:id`)
    pub async fn mr_version(&self, project: u64, iid: u64, version: u64) -> Result<MrVersionDetail, String> {
        self.get(&format!("/projects/{project}/merge_requests/{iid}/versions/{version}"))
            .await
    }

    pub async fn mr_commits(&self, project: u64, iid: u64) -> Result<Vec<Commit>, String> {
        self.get_pages(&format!("/projects/{project}/merge_requests/{iid}/commits"))
            .await
    }

    /// 專案 (含上層群組) 有沒有名稱完全相同的 label。以 `search` 查詢 (大群組的 label 常超過分頁上限)；
    /// 搜尋結果達到上限又沒有找到時無法確定，回傳錯誤 (fail closed)
    pub async fn label_exists(&self, project: u64, name: &str) -> Result<bool, String> {
        let path = format!("/projects/{project}/labels?search={}", encode(name));
        let v: Vec<Label> = self.get_pages(&path).await?;
        if v.iter().any(|l| l.name == name) {
            return Ok(true);
        }
        if !listing_complete(v.len()) {
            return Err(format!("GET /projects/{project}/labels: too many labels match"));
        }
        Ok(false)
    }

    /// 以 `branch` 為來源分支、尚未關閉的 MR。
    pub async fn open_mrs_from(&self, project: u64, branch: &str) -> Result<Vec<MrRef>, String> {
        self.get_pages(&format!(
            "/projects/{project}/merge_requests?state=opened&source_branch={}",
            encode(branch)
        ))
        .await
    }

    /// 專案開啟中的 MR 的 iid；超過讀取上限 ([`MAX_ITEMS`]) 時為 `None` (清單可能不完整)
    pub async fn open_mr_iids(&self, project: u64) -> Result<Option<Vec<u64>>, String> {
        #[derive(Deserialize)]
        struct Iid {
            iid: u64,
        }
        let items: Vec<Iid> = self
            .get_pages(&format!("/projects/{project}/merge_requests?state=opened"))
            .await?;
        Ok((items.len() < MAX_ITEMS).then(|| items.into_iter().map(|i| i.iid).collect()))
    }

    /// 程式碼行上的留言 (MR 的 diff 討論)。
    pub async fn post_diff_note(
        &self,
        project: u64,
        iid: u64,
        body: &str,
        refs: &DiffRefs,
        at: &LineRef,
        internal: bool,
    ) -> Result<u64, String> {
        let position = diff_position(refs, at);
        let v = self
            .send(
                Method::POST,
                &format!("/projects/{project}/merge_requests/{iid}/discussions"),
                Some(json!({"body": body, "position": position, "internal": internal})),
            )
            .await?;
        v.get("notes")
            .and_then(|n| n.get(0))
            .and_then(|n| n.get("id"))
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("POST discussion: no note id in response ({MAY_HAVE})"))
    }

    /// `approve` 或 `unapprove` (`sha`：approve 時必須等於 MR 目前的 HEAD)。
    pub async fn approval(&self, project: u64, iid: u64, approve: bool, sha: Option<&str>) -> Result<(), String> {
        let what = if approve { "approve" } else { "unapprove" };
        let body = match sha {
            Some(s) => json!({"sha": s}),
            None => json!({}),
        };
        self.send(
            Method::POST,
            &format!("/projects/{project}/merge_requests/{iid}/{what}"),
            Some(body),
        )
        .await
        .map(drop)
        .map_err(|e| {
            // GitLab 對沒有核准資格也回 401，不代表 token 失效
            if approve && e.ends_with("HTTP 401") {
                format!(
                    "{e} (the bot is not allowed to approve this merge request or has already approved it; \
                     if the token were invalid, other GitLab operations would fail too)"
                )
            } else {
                e
            }
        })
    }

    /// MR 的 draft note (審查中的留言，送出前只有 bot 看得到)；回傳 draft note 的 id。
    pub async fn draft_note(&self, project: u64, iid: u64, body: &str) -> Result<u64, String> {
        self.draft_note_at(project, iid, body, DraftAt::Mr).await
    }

    /// 同 [`GitLab::draft_note`]，可回在既有的 thread 或放在程式碼行上 (`gitlab.mr.comment_draft`)。
    pub async fn draft_note_at(&self, project: u64, iid: u64, body: &str, at: DraftAt<'_>) -> Result<u64, String> {
        let mut req = json!({"note": body});
        match at {
            DraftAt::Mr => {}
            DraftAt::Reply(discussion) => req["in_reply_to_discussion_id"] = json!(discussion),
            DraftAt::Line(refs, line) => req["position"] = diff_position(refs, line),
        }
        let v = self
            .send(
                Method::POST,
                &format!("/projects/{project}/merge_requests/{iid}/draft_notes"),
                Some(req),
            )
            .await?;
        v.get("id")
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("POST draft_notes: no id in response ({MAY_HAVE})"))
    }

    /// bot 在這個 MR 的 draft note (只有自己的看得到) 的 id。超過分頁上限時錯誤 (清不完不送出)。
    pub async fn draft_notes(&self, project: u64, iid: u64) -> Result<Vec<u64>, String> {
        Ok(self.draft_list(project, iid).await?.into_iter().map(|d| d.id).collect())
    }

    /// bot 在這個 MR 的 draft note (id、內容、程式碼行)。超過分頁上限時錯誤 (列不完不顯示一部分)。
    pub async fn draft_list(&self, project: u64, iid: u64) -> Result<Vec<DraftNote>, String> {
        let path = format!("/projects/{project}/merge_requests/{iid}/draft_notes");
        let items: Vec<Value> = self.get_pages(&path).await?;
        if !listing_complete(items.len()) {
            return Err(format!("GET {path}: too many draft notes"));
        }
        items
            .iter()
            .map(|d| {
                let id = d
                    .get("id")
                    .and_then(Value::as_u64)
                    .filter(|i| *i >= 1)
                    .ok_or_else(|| format!("GET {path}: no id"))?;
                let pos = d.get("position").filter(|p| p.is_object());
                let file = pos
                    .and_then(|p| p.get("new_path").or_else(|| p.get("old_path")))
                    .and_then(Value::as_str)
                    .map(|s| s.to_string());
                let line = pos.and_then(|p| {
                    p.get("new_line")
                        .and_then(Value::as_u64)
                        .or_else(|| p.get("old_line").and_then(Value::as_u64))
                });
                Ok(DraftNote {
                    id,
                    note: d.get("note").and_then(Value::as_str).unwrap_or_default().to_string(),
                    path: file,
                    line,
                    reply: d
                        .get("discussion_id")
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.is_empty()),
                })
            })
            .collect()
    }

    /// 送出 bot 在這個 MR 的所有 draft note，並以 `reviewer_state` 把 bot 的 reviewer 狀態設為 Reviewed
    /// (沒帶這個欄位時 GitLab 只送出留言，不改狀態)。bot 不是 reviewer 時 GitLab 會忽略這個欄位。
    /// 只用在 `gitlab.mr.comment_draft` 關閉時的 `reviewed`：呼叫前先清掉先前留下的 draft ([`GitLab::draft_notes`]、
    /// [`GitLab::delete_draft`])。等使用者送出的 draft 可能存在時一律改用 [`GitLab::publish_draft`]
    pub async fn bulk_publish(&self, project: u64, iid: u64) -> Result<(), String> {
        self.send(
            Method::POST,
            &format!("/projects/{project}/merge_requests/{iid}/draft_notes/bulk_publish"),
            Some(json!({"reviewer_state": "reviewed"})),
        )
        .await
        .map(drop)
    }

    /// 只送出一則 draft note (`PUT .../draft_notes/:id/publish`)：不改 reviewer 狀態，不碰同一個 MR 的其他 draft。
    /// 送出會改變狀態 (draft 送出後就不存在)：5xx 可能已經送出，不自動重試 (同 POST)；重試 (429 之後) 得到 404 時也標示可能已送出
    pub async fn publish_draft(&self, project: u64, iid: u64, draft: u64) -> Result<(), String> {
        self.send_with(
            Method::PUT,
            &format!("/projects/{project}/merge_requests/{iid}/draft_notes/{draft}/publish"),
            None,
            Retry::RateLimitOnly,
        )
        .await
        .map(drop)
    }

    /// 刪除 draft note (送出前清除殘留的、送出失敗時清除這次的：重試不會重複送出)。已不存在 (404) 也算完成
    pub async fn delete_draft(&self, project: u64, iid: u64, draft: u64) -> Result<DraftGone, String> {
        let res = self
            .send(
                Method::DELETE,
                &format!("/projects/{project}/merge_requests/{iid}/draft_notes/{draft}"),
                None,
            )
            .await;
        match res {
            Ok(_) => Ok(DraftGone::Deleted),
            Err(e) if e.ends_with("HTTP 404") => Ok(DraftGone::Missing),
            Err(e) if e.contains(": HTTP 404 (after a retry") => Ok(DraftGone::Unsure),
            Err(e) => Err(e),
        }
    }

    pub async fn update_issue(
        &self,
        project: u64,
        iid: u64,
        add: &[String],
        remove: &[String],
        state_event: Option<&str>,
    ) -> Result<(), String> {
        let mut body = json!({});
        if !add.is_empty() {
            body["add_labels"] = json!(add.join(","));
        }
        if !remove.is_empty() {
            body["remove_labels"] = json!(remove.join(","));
        }
        if let Some(e) = state_event {
            body["state_event"] = json!(e);
        }
        self.send(Method::PUT, &format!("/projects/{project}/issues/{iid}"), Some(body))
            .await
            .map(drop)
    }

    pub async fn create_mr(
        &self,
        project: u64,
        source: &str,
        target: &str,
        title: &str,
        description: &str,
        labels: &[String],
    ) -> Result<Created, String> {
        let v = self
            .send(
                Method::POST,
                &format!("/projects/{project}/merge_requests"),
                Some(json!({
                    "source_branch": source,
                    "target_branch": target,
                    "title": title,
                    "description": description,
                    "labels": labels.join(","),
                    "remove_source_branch": false,
                })),
            )
            .await?;
        serde_json::from_value(v).map_err(|e| format!("POST merge_requests: {e} ({MAY_HAVE})"))
    }

    /// 發留言；回傳 note id。
    pub async fn post_note(
        &self,
        kind: Kind,
        project: u64,
        iid: u64,
        body: &str,
        internal: bool,
    ) -> Result<u64, String> {
        let v = self
            .send(
                Method::POST,
                &format!("/projects/{project}/{}/{iid}/notes", kind.api()),
                Some(json!({"body": body, "internal": internal})),
            )
            .await?;
        v.get("id")
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("POST note: no id in response ({MAY_HAVE})"))
    }

    /// MR 的版本 (新到舊)，最多 [`MAX_PAGES`] 頁
    pub async fn mr_versions(&self, project: u64, iid: u64) -> Result<Vec<MrVersion>, String> {
        self.get_pages(&format!("/projects/{project}/merge_requests/{iid}/versions"))
            .await
    }

    /// 兩個 commit 的差異 (`straight=true`：`git diff from to`，不取 merge base)；SHA 已驗證
    pub async fn compare(&self, project: u64, from: &str, to: &str) -> Result<Compare, String> {
        if !crate::git::valid_sha(from) || !crate::git::valid_sha(to) {
            return Err("invalid commit".into());
        }
        self.get(&format!(
            "/projects/{project}/repository/compare?from={from}&to={to}&straight=true"
        ))
        .await
    }

    /// 解決或重新開啟 MR 的討論串
    pub async fn resolve_discussion(
        &self,
        project: u64,
        iid: u64,
        discussion: &str,
        resolved: bool,
    ) -> Result<(), String> {
        if !valid_discussion_id(discussion) {
            return Err("invalid discussion id".into());
        }
        self.send(
            Method::PUT,
            &format!("/projects/{project}/merge_requests/{iid}/discussions/{discussion}?resolved={resolved}"),
            None,
        )
        .await
        .map(|_| ())
    }

    /// pipeline 的 test report (沒有 report 時各數字為 0)
    pub async fn test_report(&self, project: u64, pipeline: u64) -> Result<TestReport, String> {
        self.get(&format!("/projects/{project}/pipelines/{pipeline}/test_report"))
            .await
    }

    /// 專案內搜尋程式碼 (預設分支)，只取第一頁 [`SEARCH_RESULTS`] 筆
    pub async fn search_blobs(&self, project: u64, query: &str) -> Result<Vec<Blob>, String> {
        self.get(&format!(
            "/projects/{project}/search?scope=blobs&search={}&per_page={SEARCH_RESULTS}",
            encode(query)
        ))
        .await
    }

    /// commit `sha` 底下 `path` 的所有項目 (遞迴，含目錄)，最多 [`MAX_TREE_ITEMS`] 筆；`path` 不存在時為空
    pub async fn tree(&self, project: u64, sha: &str, path: &str) -> Result<Vec<TreeEntry>, String> {
        if !crate::git::valid_sha(sha) {
            return Err("invalid commit".into());
        }
        let mut q = format!("/projects/{project}/repository/tree?ref={sha}&recursive=true");
        if !path.is_empty() {
            q.push_str(&format!("&path={}", encode(path)));
        }
        match self.get_pages_up_to(&q, TREE_PAGES).await {
            Err(e) if e.ends_with("HTTP 404") => Ok(Vec::new()),
            r => r,
        }
    }

    /// commit `sha` 的檔案 `path`；不是檔案 (目錄或不存在) 時為 `None`。
    /// 以 HEAD 只讀 header (`X-Gitlab-Blob-Id`、`X-Gitlab-Size`)：GET 會連內容 (base64) 一起回傳
    pub async fn file_info(&self, project: u64, sha: &str, path: &str) -> Result<Option<FileInfo>, String> {
        if !crate::git::valid_sha(sha) {
            return Err("invalid commit".into());
        }
        let api_path = format!("/projects/{project}/repository/files/{}?ref={sha}", encode(path));
        let resp = match self.request(&Method::HEAD, &api_path, None, Retry::Idempotent).await {
            Ok(r) => r,
            Err(e) if e.ends_with("HTTP 404") => return Ok(None),
            Err(e) => return Err(e),
        };
        let header = |name: &str| {
            resp.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        };
        let blob_id = header("x-gitlab-blob-id").unwrap_or_default();
        let size = header("x-gitlab-size")
            .and_then(|v| v.parse::<u64>().ok())
            .ok_or_else(|| format!("HEAD {api_path}: missing X-Gitlab-Size"))?;
        Ok(Some(FileInfo { blob_id, size }))
    }

    /// blob 的內容 (超過 `max` bytes 時錯誤，不讀完)
    pub async fn blob(&self, project: u64, blob: &str, max: usize) -> Result<Vec<u8>, String> {
        if !crate::git::valid_sha(blob) {
            return Err("invalid blob".into());
        }
        let path = format!("/projects/{project}/repository/blobs/{blob}/raw");
        let resp = self.request(&Method::GET, &path, None, Retry::Idempotent).await?;
        read_body(resp, max).await.map_err(|e| match e {
            BodyError::TooLarge(_) => format!("a file is larger than {} KiB", max / 1024),
            e => format!("GET {path}: {e}"),
        })
    }

    /// 回覆在既有的 discussion (thread)；`discussion` 為 GitLab 回傳的 hex id。
    pub async fn reply_note(
        &self,
        kind: Kind,
        project: u64,
        iid: u64,
        discussion: &str,
        body: &str,
    ) -> Result<u64, String> {
        if !valid_discussion_id(discussion) {
            return Err("invalid discussion id".into());
        }
        let v = self
            .send(
                Method::POST,
                &format!(
                    "/projects/{project}/{}/{iid}/discussions/{discussion}/notes",
                    kind.api()
                ),
                Some(json!({"body": body})),
            )
            .await?;
        v.get("id")
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("POST reply: no id in response ({MAY_HAVE})"))
    }
}
#[cfg(test)]
mod bounds {
    use super::*;

    #[test]
    fn paging_stops_and_marks_truncation_exactly() {
        assert_eq!((PER_PAGE, MAX_PAGES, MAX_ITEMS), (100, 5, 500));
        assert_eq!(MAX_TREE_ITEMS, 3000);
        assert!(!more_pages(0));
        assert!(!more_pages(99), "short page is the last");
        assert!(more_pages(100), "full page: there may be more");
        assert!(listing_complete(0));
        assert!(listing_complete(499));
        assert!(!listing_complete(500), "5 full pages: maybe truncated");
        assert!(!listing_complete(501));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str =
        "@@ -3,4 +3,5 @@ fn x\n a\n-b\n+B\n+C\n c\n d\n@@ -20,2 +21,1 @@\n-e\n f\n\\ No newline at end of file\n";

    /// 一側的行號換算成 GitLab 的 position：新增只有 new、刪除只有 old、未變更的行兩者都有 (hunk 內外)
    #[test]
    fn lines_map_to_both_sides_exactly() {
        for (line, want) in [
            (1, (Some(1), Some(1))),
            (3, (Some(3), Some(3))),
            (4, (None, Some(4))),
            (5, (None, Some(5))),
            (6, (Some(5), Some(6))),
            (7, (Some(6), Some(7))),
            (10, (Some(9), Some(10))),
            (21, (Some(21), Some(21))),
            (30, (Some(30), Some(30))),
        ] {
            assert_eq!(map_line(DIFF, line, false), Some(want), "new {line}");
        }
        for (line, want) in [
            (1, (Some(1), Some(1))),
            (4, (Some(4), None)),
            (5, (Some(5), Some(6))),
            (6, (Some(6), Some(7))),
            (9, (Some(9), Some(10))),
            (20, (Some(20), None)),
            (21, (Some(21), Some(21))),
            (25, (Some(25), Some(25))),
        ] {
            assert_eq!(map_line(DIFF, line, true), Some(want), "old {line}");
        }
        // 新檔案、刪除的檔案
        assert_eq!(map_line("@@ -0,0 +1,2 @@\n+a\n+b\n", 2, false), Some((None, Some(2))));
        assert_eq!(map_line("@@ -1,2 +0,0 @@\n-a\n-b\n", 1, true), Some((Some(1), None)));
        // 格式不明、換算後小於 1
        assert_eq!(map_line("@@ garbage @@\n+a\n", 1, false), None);
        assert_eq!(map_line("@@ -1,1 +5,1 @@\n x\n", 1, false), None);
    }

    fn file(old: &str, new: &str, diff: &str, too_large: bool) -> FileDiff {
        serde_json::from_value(json!({"old_path": old, "new_path": new, "diff": diff, "too_large": too_large})).unwrap()
    }

    /// 改名的檔案：old_path 是舊名；找不到檔案或 diff 太大時只給指定的一側
    #[test]
    fn line_refs_use_the_old_path_of_renamed_files() {
        let diffs = [file("a.rs", "a.rs", "", false), file("old.rs", "new.rs", DIFF, false)];
        let r = LineRef::resolve(&diffs, "new.rs", 6, false);
        assert_eq!(
            r,
            LineRef {
                old_path: "old.rs".into(),
                new_path: "new.rs".into(),
                old_line: Some(5),
                new_line: Some(6)
            }
        );
        let r = LineRef::resolve(&diffs, "old.rs", 20, true);
        assert_eq!(
            (r.old_path.as_str(), r.new_path.as_str(), r.old_line, r.new_line),
            ("old.rs", "new.rs", Some(20), None)
        );
        // 舊名只在 old 側比對
        let r = LineRef::resolve(&diffs, "old.rs", 6, false);
        assert_eq!(
            (r.old_path.as_str(), r.new_path.as_str(), r.old_line, r.new_line),
            ("old.rs", "old.rs", None, Some(6))
        );
        let r = LineRef::resolve(&diffs, "a.rs", 2, true);
        assert_eq!((r.old_line, r.new_line), (Some(2), None), "empty diff");
        let big = [file("x", "y", DIFF, true)];
        let r = LineRef::resolve(&big, "y", 6, false);
        assert_eq!(
            (r.old_path.as_str(), r.new_path.as_str(), r.old_line, r.new_line),
            ("x", "y", None, Some(6))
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
