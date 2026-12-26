//! GitHub connector (`oberon serve-github`) 的控制通道：`init`、`resolve_project`、`clone`、`push`、`create_mr`、
//! `mirror_remove`。clone 與 push 的流程與 GitLab 共用，只換掉 [`GitHub`]。
//!
//! `mirror_remove` 以外的請求都帶 `jwt` (core 剛簽的，最多 10 分鐘)；以專案 id 操作的另帶 `path`
//! (`owner/repo`)。這裡不保存 JWT 與 token：請求結束即丟棄。

use std::sync::Arc;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::MAX_COMMENT;
use crate::checkout::{resolve_project, scoped_project};
use crate::config::{Allow, Init, KindConfig, Scope, valid_username};
use crate::control::{
    BranchCommitsArgs, Link, MAX_BRANCH_COMMITS, MirrorRemoveArgs, NOT_INITIALIZED, commit_range, commits_view,
};
use crate::git;
use crate::github_app::{self, GitHub};
use crate::gitlab::Project;
use crate::host::RepoHost;
use crate::push::branch_allowed;

/// core 交付的設定；連線中斷時清除
pub(crate) struct Ready {
    cfg: Init,
    api: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Permissions {
    clone: bool,
    push: bool,
    create_mr: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GithubInit {
    app_id: u64,
    /// 只有擁有者 (`groups`) 與 `owner/repo` (`project_paths`)
    scope: Scope,
    allow: Permissions,
    branch_prefix: String,
    #[serde(default)]
    extra_branch_prefixes: Vec<String>,
    #[serde(default)]
    force_push_branches: Vec<String>,
    keep_repo_claude: Vec<String>,
    /// 假的 GitHub 的網址：只有測試的 build 接受
    #[serde(default)]
    test_url: Option<String>,
}

impl GithubInit {
    /// 轉成共用流程的設定。GitLab 才有的能力全部關閉
    fn into_init(self, url: &str, slug: &str, insecure: bool) -> Result<Init, String> {
        if !valid_username(slug) {
            return Err("GitHub returned an invalid App name".into());
        }
        if !self.scope.project_ids.is_empty() || !self.scope.exclude_project_ids.is_empty() {
            return Err("scope: projects must be owner/repo".into());
        }
        let cfg = Init {
            url: url.to_string(),
            token: "unused".into(),
            trigger_users: Vec::new(),
            trusted_users: Vec::new(),
            bot_username: format!("{slug}[bot]"),
            branch_prefix: self.branch_prefix,
            extra_branch_prefixes: self.extra_branch_prefixes,
            scope: self.scope,
            allow: Allow {
                clone: self.allow.clone,
                push: self.allow.push,
                create_mr: self.allow.create_mr,
                ..Allow::default()
            },
            mr: KindConfig::default(),
            issue: KindConfig::default(),
            keep_repo_claude: self.keep_repo_claude,
            poll_secs: crate::config::MIN_POLL_SECS,
            poll: false,
            since: "1970-01-01T00:00:00Z".into(),
            internal_notes: false,
            state_labels: false,
            force_push_branches: self.force_push_branches,
            github: true,
        };
        cfg.validate_with(insecure)?;
        Ok(cfg)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolveArgs {
    /// `owner/repo`
    project: String,
    /// `link` (需要 allow.push)；省略為 clone (需要 allow.clone)；`create_mr` (需要 allow.create_mr)
    #[serde(default)]
    purpose: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreatePrArgs {
    project_id: u64,
    branch: String,
    #[serde(default)]
    target_branch: Option<String>,
    title: String,
    description: String,
    #[serde(default)]
    allow_public: bool,
}

fn parse<T: DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|e| format!("invalid arguments: {e}"))
}

/// 從參數取出一個字串欄位 (其餘的欄位仍由各 op 嚴格檢查)
fn take(args: &mut Value, key: &str) -> Option<String> {
    match args.as_object_mut()?.remove(key)? {
        Value::String(s) => Some(s),
        _ => None,
    }
}

impl Link {
    pub(crate) async fn handle_github(self: &Arc<Self>, op: &str, mut args: Value) -> Result<Value, String> {
        if op == "mirror_remove" {
            let a: MirrorRemoveArgs = parse(args)?;
            let removed = self.mirrors.remove(a.project_id, std::time::SystemTime::now()).await?;
            return Ok(json!({"removed": removed}));
        }
        if !matches!(
            op,
            "init" | "resolve_project" | "clone" | "push" | "branch_commits" | "create_mr"
        ) {
            return Err(format!("unknown op {op:?}"));
        }
        let jwt = take(&mut args, "jwt").ok_or("jwt is required")?;
        let https_only = !self.insecure_for_tests;
        if op == "init" {
            let init: GithubInit = serde_json::from_value(args).map_err(|_| "invalid init arguments".to_string())?;
            let (url, api) = match (&init.test_url, https_only) {
                (None, _) => (github_app::URL.to_string(), github_app::API.to_string()),
                (Some(u), false) => (u.clone(), u.clone()),
                (Some(_), true) => return Err("invalid init arguments".into()),
            };
            let app = GitHub::new(&api, &jwt, https_only)?.app().await?;
            if app.id != init.app_id {
                return Err("the private key belongs to a different GitHub App than github.app_id".into());
            }
            let cfg = init.into_init(&url, &app.slug, self.insecure_for_tests)?;
            *self.github_ready.write().await = Some(Arc::new(Ready { cfg, api }));
            return Ok(json!({"app": app.slug}));
        }
        let r = self.github_ready.read().await.clone().ok_or(NOT_INITIALIZED)?;
        let gl = GitHub::new(&r.api, &jwt, https_only)?;
        if op != "resolve_project" {
            let path = take(&mut args, "path").ok_or("path is required")?;
            let id = args.get("project_id").and_then(Value::as_u64).unwrap_or(0);
            gl.known(id, &path)?;
        }
        match op {
            "resolve_project" => {
                let a: ResolveArgs = parse(args)?;
                let (on, name) = match a.purpose.as_deref() {
                    None => (r.cfg.allow.clone, "clone"),
                    Some("link") => (r.cfg.allow.push, "push"),
                    Some("create_mr") => (r.cfg.allow.create_mr, "create_mr"),
                    Some(_) => return Err("invalid purpose".into()),
                };
                r.cfg.require(on, name)?;
                if !github_app::valid_repo(&a.project) {
                    return Err("project must be github:<owner>/<repo>".into());
                }
                let p = resolve_project(&gl, &r.cfg, &a.project).await?;
                Ok(json!({"project_id": p.id, "path": p.label(), "public": p.public}))
            }
            "clone" => self.clone_repo(&gl, &r.cfg, parse(args)?).await,
            "push" => self.push_branch(&gl, &r.cfg, parse(args)?).await,
            "branch_commits" => {
                let a: BranchCommitsArgs = parse(args)?;
                r.cfg.require(r.cfg.allow.create_mr, "create_mr")?;
                let project: Project = scoped_project(&gl, &r.cfg, a.project_id).await?;
                let target = commit_range(&a, project.default_branch.as_deref())?;
                let (mut messages, total) = gl.branch_commits(a.project_id, &target, &a.branch).await?;
                let old = messages.len().saturating_sub(MAX_BRANCH_COMMITS);
                messages.drain(..old);
                Ok(commits_view(messages, total > MAX_BRANCH_COMMITS))
            }
            _ => create_pr(&gl, &r.cfg, parse(args)?).await,
        }
    }
}

/// `create_mr`：App 已從這個分支開過同一個目標的 PR 時回傳既有的
async fn create_pr(gl: &GitHub, cfg: &Init, a: CreatePrArgs) -> Result<Value, String> {
    cfg.require(cfg.allow.create_mr, "create_mr")?;
    let project: Project = scoped_project(gl, cfg, a.project_id).await?;
    if project.public && !a.allow_public {
        return Err("the repository is public now; call create_mr again to ask the user".into());
    }
    let default = project
        .default_branch
        .clone()
        .ok_or("the repository has no default branch")?;
    let target = a.target_branch.unwrap_or_else(|| default.clone());
    if !git::valid_branch(&target) {
        return Err("invalid target branch".into());
    }
    branch_allowed(&a.branch, &default)?;
    let label = project.label();
    for pr in gl.open_mrs_from(a.project_id, &a.branch).await? {
        // 同一個擁有者的 fork 的同名分支：無關
        if pr.from_elsewhere(a.project_id) {
            continue;
        }
        if !pr.author.username.eq_ignore_ascii_case(&cfg.bot_username) {
            return Err(format!(
                "branch {} already has PR {label}#{} not created by the App",
                a.branch, pr.iid
            ));
        }
        if pr.target_branch == target {
            return Ok(json!({"iid": pr.iid, "web_url": crate::poll::safe_url(&pr.web_url, cfg), "existing": true}));
        }
        // GitHub 允許同一個分支開到不同的目標；與 GitLab 一致，不另開
        return Err(format!(
            "branch {} already has PR {label}#{} into {}",
            a.branch,
            pr.iid,
            crate::clean(&pr.target_branch, 255, true)
        ));
    }
    if gl.branch_tip(a.project_id, &a.branch).await?.is_none() || gl.branch_tip(a.project_id, &target).await?.is_none()
    {
        return Err("source or target branch does not exist".into());
    }
    let title = crate::clean(&a.title, 255, true);
    if title.trim().is_empty() || a.description.len() > MAX_COMMENT {
        return Err("invalid title or description".into());
    }
    let created = gl
        .create_pr(a.project_id, &a.branch, &target, &title, &a.description)
        .await?;
    Ok(json!({"iid": created.iid, "web_url": crate::poll::safe_url(&created.web_url, cfg)}))
}
