//! GitLab REST API (v4) 的最小集合：路徑只用數字 id 組成，不跟隨 redirect。
//!
//! 錯誤訊息只含 method、路徑與 HTTP 狀態，不含 token (token 只在 header)。

use std::time::Duration;

use reqwest::{Client, Method, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

const TIMEOUT: Duration = Duration::from_secs(30);
const PER_PAGE: usize = 100;
/// 分頁上限：超過時只取前面的頁 (To-Do 會在處理後標為 done，下次輪詢再取)
const MAX_PAGES: usize = 5;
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

#[derive(Debug, Clone, Deserialize)]
pub struct TodoTarget {
    pub iid: u64,
    #[serde(default)]
    pub title: String,
}

#[derive(Debug, Clone, Deserialize)]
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
    pub target_type: String,
    pub target: TodoTarget,
    pub project: TodoProject,
    pub created_at: String,
    #[serde(default)]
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
}

/// MR 的一個版本 (每次 push 一個)
#[derive(Debug, Clone, Deserialize)]
pub struct MrVersion {
    pub id: u64,
    pub head_commit_sha: String,
    #[serde(default)]
    pub base_commit_sha: String,
    #[serde(default)]
    pub created_at: String,
}

/// `repository/compare` 的結果
#[derive(Debug, Clone, Deserialize)]
pub struct Compare {
    #[serde(default)]
    pub diffs: Vec<FileDiff>,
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
    #[serde(default)]
    pub test_suites: Vec<TestSuite>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TestSuite {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub total_count: u64,
    #[serde(default)]
    pub failed_count: u64,
    #[serde(default)]
    pub error_count: u64,
    #[serde(default)]
    pub test_cases: Vec<TestCase>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TestCase {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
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
    pub base_sha: String,
    pub head_sha: String,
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
    /// 來源分支所在的專案 (fork 的 MR 與目標專案不同)；沒有時為 0
    #[serde(default)]
    pub source_project_id: u64,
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

/// 程式碼行上的位置 (`old_side`：舊版的行號，例如被刪除的行)
pub struct LineRef<'a> {
    pub path: &'a str,
    pub line: u64,
    pub old_side: bool,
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
        })
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    async fn send(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, String> {
        let mut req = self
            .http
            .request(method.clone(), format!("{}{path}", self.api))
            .header("PRIVATE-TOKEN", &self.token);
        if let Some(b) = body {
            req = req.json(&b);
        }
        // reqwest 的錯誤含網址 (只有 host 與路徑)；不輸出 token
        let started = std::time::Instant::now();
        let resp = req.send().await.map_err(|e| {
            log_call(&method, path, 0, started);
            format!("{method} {path}: {}", e.without_url())
        })?;
        let status = resp.status();
        log_call(&method, path, status.as_u16(), started);
        if !status.is_success() {
            // redirect 不跟隨：3xx 一律視為錯誤
            return Err(format!("{method} {path}: HTTP {}", status.as_u16()));
        }
        if status == StatusCode::NO_CONTENT {
            return Ok(Value::Null);
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| format!("{method} {path}: {}", e.without_url()))?;
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes).map_err(|e| format!("{method} {path}: invalid JSON: {e}"))
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, String> {
        let v = self.send(Method::GET, path, None).await?;
        serde_json::from_value(v).map_err(|e| format!("GET {path}: {e}"))
    }

    async fn get_pages<T: DeserializeOwned>(&self, path: &str) -> Result<Vec<T>, String> {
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

    /// 一頁清單 (agent 的 list_* tool)：`path` 已含檢查並編碼過的 query、`per_page` 與 `page`；回傳原始物件，
    /// 由 [`crate::listing::item`] 挑欄位
    pub async fn list_page(&self, path: &str) -> Result<Vec<Value>, String> {
        self.get(path).await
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

    /// MR 的 reviewer 整組換成 `ids` (空的表示全部移除)。
    pub async fn set_reviewers(&self, project: u64, iid: u64, ids: &[u64]) -> Result<(), String> {
        self.send(
            Method::PUT,
            &format!("/projects/{project}/merge_requests/{iid}"),
            Some(json!({"reviewer_ids": ids})),
        )
        .await
        .map(drop)
    }

    /// bot 未完成的 To-Do。
    pub async fn todos(&self) -> Result<Vec<Todo>, String> {
        self.get_pages("/todos?state=pending").await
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

    /// 所有討論串 (含程式碼行上的討論)，舊到新。
    pub async fn discussions(&self, kind: Kind, project: u64, iid: u64) -> Result<Vec<Discussion>, String> {
        self.get_pages(&format!("/projects/{project}/{}/{iid}/discussions", kind.api()))
            .await
    }

    /// MR 的檔案差異 (`/diffs`，GitLab 15.7 以上)，最多 [`MAX_PAGES`] 頁
    pub async fn mr_diffs(&self, project: u64, iid: u64) -> Result<Vec<FileDiff>, String> {
        self.get_pages(&format!("/projects/{project}/merge_requests/{iid}/diffs"))
            .await
    }

    pub async fn mr_commits(&self, project: u64, iid: u64) -> Result<Vec<Commit>, String> {
        self.get_pages(&format!("/projects/{project}/merge_requests/{iid}/commits"))
            .await
    }

    /// 專案的所有 label 名稱。
    pub async fn labels(&self, project: u64) -> Result<Vec<String>, String> {
        let v: Vec<Label> = self.get_pages(&format!("/projects/{project}/labels")).await?;
        Ok(v.into_iter().map(|l| l.name).collect())
    }

    /// 以 `branch` 為來源分支、尚未關閉的 MR。
    pub async fn open_mrs_from(&self, project: u64, branch: &str) -> Result<Vec<MrRef>, String> {
        self.get_pages(&format!(
            "/projects/{project}/merge_requests?state=opened&source_branch={}",
            encode(branch)
        ))
        .await
    }

    /// 程式碼行上的留言 (MR 的 diff 討論)。
    pub async fn post_diff_note(
        &self,
        project: u64,
        iid: u64,
        body: &str,
        refs: &DiffRefs,
        at: &LineRef<'_>,
        internal: bool,
    ) -> Result<u64, String> {
        let mut position = json!({
            "position_type": "text",
            "base_sha": refs.base_sha,
            "start_sha": refs.start_sha,
            "head_sha": refs.head_sha,
            "new_path": at.path,
            "old_path": at.path,
        });
        position[if at.old_side { "old_line" } else { "new_line" }] = json!(at.line);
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
            .ok_or_else(|| "POST discussion: no note id in response".to_string())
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
    }

    /// MR 的 draft note (審查中的留言，送出前只有 bot 看得到)；回傳 draft note 的 id。
    pub async fn draft_note(&self, project: u64, iid: u64, body: &str) -> Result<u64, String> {
        let v = self
            .send(
                Method::POST,
                &format!("/projects/{project}/merge_requests/{iid}/draft_notes"),
                Some(json!({"note": body})),
            )
            .await?;
        v.get("id")
            .and_then(Value::as_u64)
            .ok_or_else(|| "POST draft_notes: no id in response".to_string())
    }

    /// bot 在這個 MR 的 draft note (只有自己的看得到) 的 id。超過分頁上限時錯誤 (清不完不送出)。
    pub async fn draft_notes(&self, project: u64, iid: u64) -> Result<Vec<u64>, String> {
        let path = format!("/projects/{project}/merge_requests/{iid}/draft_notes");
        let items: Vec<Value> = self.get_pages(&path).await?;
        if !listing_complete(items.len()) {
            return Err(format!("GET {path}: too many draft notes"));
        }
        items
            .iter()
            .map(|d| {
                d.get("id")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| format!("GET {path}: no id"))
            })
            .collect()
    }

    /// 送出 bot 在這個 MR 的所有 draft note，並以 `reviewer_state` 把 bot 的 reviewer 狀態設為 Reviewed
    /// (沒帶這個欄位時 GitLab 只送出留言，不改狀態)。bot 不是 reviewer 時 GitLab 會忽略這個欄位。
    /// 呼叫前先清掉先前留下的 draft ([`GitLab::draft_notes`]、[`GitLab::delete_draft`])，只送出這次建立的。
    pub async fn bulk_publish(&self, project: u64, iid: u64) -> Result<(), String> {
        self.send(
            Method::POST,
            &format!("/projects/{project}/merge_requests/{iid}/draft_notes/bulk_publish"),
            Some(json!({"reviewer_state": "reviewed"})),
        )
        .await
        .map(drop)
    }

    /// 刪除 draft note (送出前清除殘留的、送出失敗時清除這次的：重試不會重複送出)。
    pub async fn delete_draft(&self, project: u64, iid: u64, draft: u64) -> Result<(), String> {
        self.send(
            Method::DELETE,
            &format!("/projects/{project}/merge_requests/{iid}/draft_notes/{draft}"),
            None,
        )
        .await
        .map(drop)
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
        serde_json::from_value(v).map_err(|e| format!("POST merge_requests: {e}"))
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
            .ok_or_else(|| "POST note: no id in response".to_string())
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

    /// commit `sha` 底下 `path` 的所有項目 (遞迴)，最多 [`MAX_ITEMS`] 筆；`path` 不存在時為空
    pub async fn tree(&self, project: u64, sha: &str, path: &str) -> Result<Vec<TreeEntry>, String> {
        if !crate::git::valid_sha(sha) {
            return Err("invalid commit".into());
        }
        let mut q = format!("/projects/{project}/repository/tree?ref={sha}&recursive=true");
        if !path.is_empty() {
            q.push_str(&format!("&path={}", encode(path)));
        }
        match self.get_pages(&q).await {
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
        let started = std::time::Instant::now();
        let resp = self
            .http
            .head(format!("{}{api_path}", self.api))
            .header("PRIVATE-TOKEN", &self.token)
            .send()
            .await
            .map_err(|e| {
                log_call(&Method::HEAD, &api_path, 0, started);
                format!("HEAD {api_path}: {}", e.without_url())
            })?;
        let status = resp.status();
        log_call(&Method::HEAD, &api_path, status.as_u16(), started);
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(format!("HEAD {api_path}: HTTP {}", status.as_u16()));
        }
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
        let started = std::time::Instant::now();
        let mut resp = self
            .http
            .get(format!("{}{path}", self.api))
            .header("PRIVATE-TOKEN", &self.token)
            .send()
            .await
            .map_err(|e| {
                log_call(&Method::GET, &path, 0, started);
                format!("GET {path}: {}", e.without_url())
            })?;
        log_call(&Method::GET, &path, resp.status().as_u16(), started);
        if !resp.status().is_success() {
            return Err(format!("GET {path}: HTTP {}", resp.status().as_u16()));
        }
        let mut out = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| format!("GET {path}: {}", e.without_url()))?
        {
            if out.len() + chunk.len() > max {
                return Err(format!("a file is larger than {} KiB", max / 1024));
            }
            out.extend_from_slice(&chunk);
        }
        Ok(out)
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
            .ok_or_else(|| "POST reply: no id in response".to_string())
    }
}
#[cfg(test)]
mod bounds {
    use super::*;

    #[test]
    fn paging_stops_and_marks_truncation_exactly() {
        assert_eq!((PER_PAGE, MAX_PAGES, MAX_ITEMS), (100, 5, 500));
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
