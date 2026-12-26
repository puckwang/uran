//! GitHub App 的 REST API：clone、push、開 PR 需要的最小集合。
//!
//! - App 的私鑰只在主機：core 每個請求附上簽好的 JWT (最多 10 分鐘)，這裡用它換 installation token
//! - installation token 只含一個 repo 與這次需要的權限，1 小時失效；只在記憶體，請求結束即丟棄
//! - 不跟隨 redirect：repo 改名或轉移後要重新登記；取得 repo 後以 id 核對，同名的 repo 不能頂替

use std::collections::HashMap;
use std::sync::Mutex;

use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::config::valid_path;
use crate::git;
use crate::gitlab::{Created, MrRef, Project, encode};
use crate::host::{Access, Ci, GITHUB_ID_BASE, RepoHost};
use crate::rest::{Auth, MAY_HAVE, Rest};

pub const URL: &str = "https://github.com";
pub const API: &str = "https://api.github.com";

/// ruleset 中不限制誰能推送的規則：GitHub 自己檢查內容，不當成受保護的分支。其他 (含不認得的) 視為受保護
const CONTENT_RULES: [&str; 14] = [
    "creation",
    "deletion",
    "non_fast_forward",
    "required_linear_history",
    "required_signatures",
    "commit_message_pattern",
    "commit_author_email_pattern",
    "committer_email_pattern",
    "branch_name_pattern",
    "tag_name_pattern",
    "file_path_restriction",
    "file_extension_restriction",
    "max_file_path_length",
    "max_file_size",
];

/// `owner/repo`：恰好兩段
pub fn valid_repo(path: &str) -> bool {
    valid_path(path, 2) && path.split('/').count() == 2
}

/// installation token 的權限
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Scope {
    Read,
    Push,
    PushWorkflows,
    PullRequest,
}

impl Scope {
    fn permissions(self) -> Value {
        match self {
            Scope::Read => json!({"metadata": "read", "contents": "read", "pull_requests": "read"}),
            Scope::Push => json!({"metadata": "read", "contents": "write"}),
            Scope::PushWorkflows => json!({"metadata": "read", "contents": "write", "workflows": "write"}),
            Scope::PullRequest => json!({"metadata": "read", "contents": "read", "pull_requests": "write"}),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct App {
    pub id: u64,
    pub slug: String,
}

#[derive(Deserialize)]
struct Repo {
    id: u64,
    full_name: String,
    clone_url: String,
    #[serde(default)]
    default_branch: Option<String>,
    /// 沒有這個欄位時視為公開
    #[serde(default)]
    private: bool,
}

#[derive(Deserialize)]
struct User {
    login: String,
}

#[derive(Deserialize)]
struct RepoId {
    id: u64,
}

#[derive(Deserialize)]
struct Head {
    #[serde(default)]
    repo: Option<RepoId>,
}

#[derive(Deserialize)]
struct Base {
    #[serde(rename = "ref")]
    branch: String,
}

#[derive(Deserialize)]
struct Pull {
    number: u64,
    #[serde(default)]
    user: Option<User>,
    head: Head,
    base: Base,
    #[serde(default)]
    html_url: String,
}

impl From<Pull> for MrRef {
    fn from(p: Pull) -> Self {
        MrRef {
            iid: p.number,
            author: crate::gitlab::User {
                id: 0,
                // 已刪除的帳號：GitHub 顯示為 ghost
                username: p.user.map_or_else(|| "ghost".into(), |u| u.login),
            },
            source_project_id: p.head.repo.map_or(0, |r| key(r.id)),
            target_branch: p.base.branch,
            web_url: p.html_url,
        }
    }
}

/// GitHub 的 repo id → uran 的專案 id
fn key(id: u64) -> u64 {
    GITHUB_ID_BASE.saturating_add(id)
}

/// 一個控制請求期間的 GitHub：repo 的路徑與 token 只留到請求結束
pub struct GitHub {
    /// 以 App 的 JWT 認證
    app: Rest,
    /// 專案 id → `owner/repo`
    paths: Mutex<HashMap<u64, String>>,
    tokens: Mutex<HashMap<(u64, Scope), String>>,
}

impl GitHub {
    /// `api`：[`API`] (測試為假的 GitHub)
    pub fn new(api: &str, jwt: &str, https_only: bool) -> Result<Self, String> {
        if !valid_token(jwt) {
            return Err("invalid jwt".into());
        }
        Ok(Self {
            app: Rest::new(
                api.trim_end_matches('/').to_string(),
                Auth::GitHub(jwt.to_string()),
                https_only,
            )?,
            paths: Mutex::default(),
            tokens: Mutex::default(),
        })
    }

    /// core 登記的 repo：之後以 `id` 操作時用這個路徑，並以 id 核對
    pub fn known(&self, id: u64, path: &str) -> Result<(), String> {
        if id <= GITHUB_ID_BASE || !valid_repo(path) {
            return Err("invalid project".into());
        }
        lock(&self.paths).insert(id, path.to_string());
        Ok(())
    }

    /// JWT 所屬的 App
    pub async fn app(&self) -> Result<App, String> {
        self.app.get("/app").await
    }

    /// 只含 `path` 這個 repo 的 token。`id`：已知時以 id 指定 (不受改名影響)
    async fn mint(&self, path: &str, id: Option<u64>, scope: Scope) -> Result<String, String> {
        let at = format!("/repos/{path}/installation");
        let installation: RepoId = self.app.get(&at).await.map_err(|e| {
            if e.ends_with("HTTP 404") {
                format!("{path} was not found, or the GitHub App is not installed on it")
            } else if e.contains(": HTTP 301") {
                format!("{path} was renamed or transferred; use its new name")
            } else {
                e
            }
        })?;
        let mut body = json!({"permissions": scope.permissions()});
        match id {
            Some(id) => body["repository_ids"] = json!([id]),
            None => body["repositories"] = json!([path.rsplit('/').next().unwrap_or(path)]),
        }
        #[derive(Deserialize)]
        struct Token {
            token: String,
        }
        let to = format!("/app/installations/{}/access_tokens", installation.id);
        // 重複取得沒有副作用：暫時的錯誤可以重試
        let v = self
            .app
            .send_with(Method::POST, &to, Some(body), crate::rest::Retry::Idempotent)
            .await
            .map_err(|e| {
                // 只是換 token：後面的寫入還沒送出，core 可以重試
                let e = crate::rest::unmarked(&e);
                if e.contains(": HTTP 422") {
                    format!(
                        "the GitHub App lacks a permission this needs ({}): {e}",
                        scope.permissions()
                    )
                } else {
                    e
                }
            })?;
        let t: Token = serde_json::from_value(v).map_err(|_| "GitHub returned no token".to_string())?;
        if !valid_token(&t.token) {
            return Err("GitHub returned an invalid token".into());
        }
        Ok(t.token)
    }

    fn path(&self, id: u64) -> Result<String, String> {
        lock(&self.paths)
            .get(&id)
            .cloned()
            .ok_or_else(|| "unknown repository".to_string())
    }

    async fn token(&self, id: u64, scope: Scope) -> Result<String, String> {
        if let Some(t) = lock(&self.tokens).get(&(id, scope)) {
            return Ok(t.clone());
        }
        let raw = id
            .checked_sub(GITHUB_ID_BASE)
            .filter(|r| *r > 0)
            .ok_or("invalid project")?;
        let t = self.mint(&self.path(id)?, Some(raw), scope).await?;
        lock(&self.tokens).insert((id, scope), t.clone());
        Ok(t)
    }

    /// (`owner/repo`, 以 `scope` 的 token 認證的 API)
    async fn repo(&self, id: u64, scope: Scope) -> Result<(String, Rest), String> {
        let token = self.token(id, scope).await?;
        Ok((self.path(id)?, self.app.with_auth(Auth::GitHub(token))))
    }

    /// `head` 有而 `base` 沒有的 commit 的訊息 (舊到新)，與總數；一次最多 250 個。分支名稱已驗證
    pub async fn branch_commits(&self, project: u64, base: &str, head: &str) -> Result<(Vec<String>, usize), String> {
        #[derive(Deserialize)]
        struct Detail {
            message: String,
        }
        #[derive(Deserialize)]
        struct Item {
            commit: Detail,
        }
        #[derive(Deserialize)]
        struct Compare {
            total_commits: usize,
            commits: Vec<Item>,
        }
        let (path, api) = self.repo(project, Scope::Read).await?;
        let c: Compare = api
            .get(&format!("/repos/{path}/compare/{}...{}", encode(base), encode(head)))
            .await?;
        Ok((
            c.commits.into_iter().map(|i| i.commit.message).collect(),
            c.total_commits,
        ))
    }

    /// 開 PR；`title`、`body` 由 core 清洗過
    pub async fn create_pr(
        &self,
        project: u64,
        head: &str,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<Created, String> {
        let (path, api) = self.repo(project, Scope::PullRequest).await?;
        let v = api
            .send(
                Method::POST,
                &format!("/repos/{path}/pulls"),
                Some(json!({"title": title, "head": head, "base": base, "body": body})),
            )
            .await?;
        let p: Pull = serde_json::from_value(v).map_err(|e| format!("POST pulls: {e} ({MAY_HAVE})"))?;
        Ok(Created {
            iid: p.number,
            web_url: p.html_url,
        })
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn valid_token(t: &str) -> bool {
    (1..=8192).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_graphic())
}

fn project_of(r: Repo) -> Result<Project, String> {
    if r.id == 0 || r.id >= GITHUB_ID_BASE || !valid_repo(&r.full_name) {
        return Err("GitHub returned an invalid repository".into());
    }
    Ok(Project {
        id: key(r.id),
        http_url_to_repo: r.clone_url,
        default_branch: r.default_branch,
        path_with_namespace: r.full_name,
        ci_config_path: None,
        public: !r.private,
    })
}

/// 分支不存在。301 是改名前的分支名稱 (repo 改名在取得 repo 時就已拒絕)
fn missing(e: &str) -> bool {
    e.ends_with("HTTP 404") || e.contains(": HTTP 301")
}

impl RepoHost for GitHub {
    const NAME: &'static str = "GitHub";
    const CI: Ci = Ci::GitHub;

    async fn project(&self, id: u64) -> Result<Project, String> {
        let (path, api) = self.repo(id, Scope::Read).await?;
        let p = project_of(api.get(&format!("/repos/{path}")).await?)?;
        if p.id != id {
            return Err(format!("{path} is now a different repository; clone or link it again"));
        }
        Ok(p)
    }

    async fn project_by_path(&self, path: &str) -> Result<Project, String> {
        if !valid_repo(path) {
            return Err("project must be github:<owner>/<repo>".into());
        }
        let token = self.mint(path, None, Scope::Read).await?;
        let api = self.app.with_auth(Auth::GitHub(token));
        let p = project_of(api.get(&format!("/repos/{path}")).await?)?;
        self.known(p.id, &p.path_with_namespace)?;
        Ok(p)
    }

    async fn open_mrs_from(&self, project: u64, branch: &str) -> Result<Vec<MrRef>, String> {
        let (path, api) = self.repo(project, Scope::Read).await?;
        let owner = path.split('/').next().unwrap_or_default();
        let head = encode(&format!("{owner}:{branch}"));
        let pulls: Vec<Pull> = api
            .get_pages(&format!("/repos/{path}/pulls?state=open&head={head}"))
            .await?;
        Ok(pulls.into_iter().map(MrRef::from).collect())
    }

    /// 受保護：branch protection，或有 ruleset 限制誰能推送 ([`CONTENT_RULES`] 以外的規則)
    async fn branch_state(&self, project: u64, branch: &str) -> Result<Option<(String, bool)>, String> {
        #[derive(Deserialize)]
        struct Commit {
            sha: String,
        }
        #[derive(Deserialize)]
        struct Branch {
            commit: Commit,
            /// 沒有這個欄位時視為受保護
            #[serde(default)]
            protected: Option<bool>,
        }
        #[derive(Deserialize)]
        struct Rule {
            #[serde(rename = "type")]
            kind: String,
        }
        let (path, api) = self.repo(project, Scope::Read).await?;
        let b: Branch = match api.get(&format!("/repos/{path}/branches/{}", encode(branch))).await {
            Ok(b) => b,
            Err(e) if missing(&e) => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut protected = b.protected.unwrap_or(true);
        if !protected {
            let rules: Vec<Rule> = match api
                .get_pages(&format!("/repos/{path}/rules/branches/{}", encode(branch)))
                .await
            {
                Ok(r) => r,
                // 免費方案的私有 repo 沒有 ruleset 這個功能；其他的 403 仍視為錯誤
                Err(e) if e.contains(": HTTP 403 (Upgrade to GitHub ") => Vec::new(),
                Err(e) => return Err(e),
            };
            protected = rules.iter().any(|r| !CONTENT_RULES.contains(&r.kind.as_str()));
        }
        Ok(Some((b.commit.sha, protected)))
    }

    async fn branch_tip(&self, project: u64, branch: &str) -> Result<Option<String>, String> {
        #[derive(Deserialize)]
        struct Object {
            sha: String,
        }
        #[derive(Deserialize)]
        struct Ref {
            object: Object,
        }
        let (path, api) = self.repo(project, Scope::Read).await?;
        match api
            .get::<Ref>(&format!("/repos/{path}/git/ref/heads/{}", encode(branch)))
            .await
        {
            Ok(r) => Ok(Some(r.object.sha)),
            // 409：空的 repo
            Err(e) if missing(&e) || e.contains(": HTTP 409") => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn git_header(&self, project: u64, access: Access) -> Result<String, String> {
        let scope = match access {
            Access::Fetch => Scope::Read,
            Access::Push => Scope::Push,
            Access::PushWorkflows => Scope::PushWorkflows,
        };
        Ok(git::basic_header("x-access-token", &self.token(project, scope).await?))
    }
}
