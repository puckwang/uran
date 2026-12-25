//! agent 的清單 tool (`list_projects`、`list_mrs`、`list_issues`、`list_branches`、`list_pipelines`、`list_labels`) 與
//! `issue_info`：只讀、只限範圍內 (扣掉排除)，一次一頁。參數在組成 GitLab 網址前逐項檢查 (固定的值、
//! 帳號與 label 的字元、長度)，值一律以 [`encode`] 編碼；回傳只挑固定欄位並清除控制字元，core 標為不可信。

use serde::Deserialize;
use serde_json::{Value, json};

use crate::clean;
use crate::config::{Init, valid_username};
use crate::gitlab::{GitLab, Kind, Project, encode};

/// 每頁筆數與頁數上限
pub const PAGE_SIZE: u32 = 50;
pub const MAX_PAGE: u32 = 50;
/// 搜尋字串、label 篩選的上限
const MAX_SEARCH: usize = 100;
const MAX_FILTER_LABELS: usize = 10;

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ListArgs {
    /// 數字 id 或 `group/project` (`list_projects` 不用)
    #[serde(default)]
    pub project: Option<String>,
    /// 群組路徑 (含子群組)：只限 `list_mrs`，不可與 `project` 同時使用
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub page: Option<u32>,
    #[serde(default)]
    pub search: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub labels: Option<Vec<String>>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub reviewer: Option<String>,
    #[serde(default)]
    pub assignee: Option<String>,
    #[serde(default, rename = "ref")]
    pub git_ref: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    /// 只有 WebUI 的清單能用：不從 agent 的參數讀 (給了就是不認得的欄位，拒絕)
    #[serde(skip)]
    pub web: WebFilters,
}

/// WebUI 清單另有的篩選與排序 ([`crate::web::list`])
#[derive(Default)]
pub struct WebFilters {
    /// MR 與 Issue 都可以 (agent 的 `assignee` 只限 Issue)
    pub assignee: Option<String>,
    pub milestone: Option<String>,
    /// 只限 MR
    pub draft: Option<bool>,
    /// 目標分支 (只限 MR)
    pub target: Option<String>,
    /// 這個時間 (unix 毫秒) 之後更新的
    pub updated_after: Option<i64>,
    pub sort: Option<String>,
}

/// 排序的值 → GitLab 的參數
const SORTS: [(&str, &str); 4] = [
    ("updated_desc", "order_by=updated_at&sort=desc"),
    ("updated_asc", "order_by=updated_at&sort=asc"),
    ("created_desc", "order_by=created_at&sort=desc"),
    ("created_asc", "order_by=created_at&sort=asc"),
];

/// 清單的種類
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum List {
    Projects,
    Mrs,
    Issues,
    Branches,
    Pipelines,
    Labels,
}

impl List {
    pub fn parse(op: &str) -> Option<Self> {
        Some(match op {
            "list_projects" => Self::Projects,
            "list_mrs" => Self::Mrs,
            "list_issues" => Self::Issues,
            "list_branches" => Self::Branches,
            "list_pipelines" => Self::Pipelines,
            "list_labels" => Self::Labels,
            _ => return None,
        })
    }

    /// 這種清單接受的篩選 (其他的帶了就拒絕，不默默忽略)
    fn allowed(self) -> &'static [&'static str] {
        match self {
            Self::Projects => &["search"],
            Self::Mrs => &["search", "state", "labels", "author", "reviewer"],
            Self::Issues => &["search", "state", "labels", "author", "assignee"],
            Self::Branches | Self::Labels => &["search"],
            Self::Pipelines => &["ref", "status"],
        }
    }

    fn states(self) -> &'static [&'static str] {
        match self {
            Self::Mrs => &["opened", "closed", "merged", "all"],
            Self::Issues => &["opened", "closed", "all"],
            _ => &[],
        }
    }
}

const PIPELINE_STATUS: [&str; 11] = [
    "created",
    "waiting_for_resource",
    "preparing",
    "pending",
    "running",
    "success",
    "failed",
    "canceled",
    "skipped",
    "manual",
    "scheduled",
];

pub fn text_ok(s: &str, max: usize) -> bool {
    (1..=max).contains(&s.chars().count()) && !s.chars().any(|c| c.is_control() || crate::is_unsafe(c))
}

/// git 的分支名稱 (篩選用)：英數與 `._/-`，不以 `-`、`/` 開頭，不含 `..`，1..=255
fn ref_ok(s: &str) -> bool {
    (1..=255).contains(&s.len())
        && !s.starts_with(['-', '/'])
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/'))
}

/// 參數檢查並組成 query (不含 `per_page`、`page`)。每個值都以 [`encode`] 編碼
pub fn query(kind: List, a: &ListArgs) -> Result<String, String> {
    if a.group.is_some() && kind != List::Mrs {
        return Err("group is only for merge requests".into());
    }
    match kind {
        List::Projects if a.project.is_some() => return Err("list_projects takes no project".into()),
        List::Mrs if a.project.is_some() && a.group.is_some() => return Err("give project or group, not both".into()),
        List::Mrs if a.project.is_none() => {
            if a.group.is_none() && a.reviewer.is_none() && a.author.is_none() {
                return Err("give at least one of project, group, reviewer, author".into());
            }
            // 沒有專案時以建立時間排序：翻頁途中 MR 有更新也不會換頁 (updated_at 會)
            return Ok(filters(kind, a)?.replacen("order_by=updated_at", "order_by=created_at&sort=desc", 1));
        }
        List::Projects | List::Mrs => {}
        _ if a.project.is_none() => return Err("give a project (numeric id or group/project)".into()),
        _ => {}
    }
    filters(kind, a)
}

/// [`query`] 的篩選部分 (不檢查 `project`；WebUI 的清單可以不指定專案)
pub fn filters(kind: List, a: &ListArgs) -> Result<String, String> {
    let given = [
        ("search", a.search.is_some()),
        ("state", a.state.is_some()),
        ("labels", a.labels.is_some()),
        ("author", a.author.is_some()),
        ("reviewer", a.reviewer.is_some()),
        ("assignee", a.assignee.is_some()),
        ("ref", a.git_ref.is_some()),
        ("status", a.status.is_some()),
    ];
    if let Some((k, _)) = given.iter().find(|(k, on)| *on && !kind.allowed().contains(k)) {
        return Err(format!("{k} is not a filter of this list"));
    }
    let mut q: Vec<String> = Vec::new();
    match kind {
        // membership 的條件在 [`path`] (群組的清單不需要)
        List::Projects => q.push("simple=true&archived=false&order_by=last_activity_at".into()),
        List::Mrs | List::Issues => q.push(match a.web.sort.as_deref() {
            None => "order_by=updated_at".into(),
            Some(s) => SORTS.iter().find(|(k, _)| *k == s).ok_or("unknown sort")?.1.to_string(),
        }),
        List::Pipelines => q.push("order_by=id".into()),
        List::Branches | List::Labels => {}
    }
    if let Some(s) = &a.search {
        if !text_ok(s, MAX_SEARCH) {
            return Err(format!("search must be 1 to {MAX_SEARCH} characters on one line"));
        }
        q.push(format!("search={}", encode(s)));
    }
    let state = a.state.as_deref().unwrap_or("opened");
    if !kind.states().is_empty() {
        if !kind.states().contains(&state) {
            return Err(format!("state must be one of {}", kind.states().join(", ")));
        }
        q.push(format!("state={state}"));
    }
    if let Some(ls) = &a.labels {
        if ls.is_empty() || ls.len() > MAX_FILTER_LABELS || !ls.iter().all(|l| crate::control::valid_label(l)) {
            return Err(format!("labels must be 1 to {MAX_FILTER_LABELS} label names"));
        }
        let joined: Vec<String> = ls.iter().map(|l| encode(l)).collect();
        q.push(format!("labels={}", joined.join(",")));
    }
    for (key, param, v) in [
        ("author", "author_username", &a.author),
        ("reviewer", "reviewer_username", &a.reviewer),
        ("assignee", "assignee_username", &a.assignee),
        ("assignee", "assignee_username", &a.web.assignee),
    ] {
        if let Some(u) = v {
            if !valid_username(u) {
                return Err(format!("{key} must be a GitLab username"));
            }
            q.push(format!("{param}={}", encode(u)));
        }
    }
    let w = &a.web;
    if kind != List::Mrs && (w.draft.is_some() || w.target.is_some()) {
        return Err("draft and target are only for merge requests".into());
    }
    if let Some(m) = &w.milestone {
        if !text_ok(m, MAX_SEARCH) {
            return Err(format!("milestone must be 1 to {MAX_SEARCH} characters on one line"));
        }
        q.push(format!("milestone={}", encode(m)));
    }
    if let Some(d) = w.draft {
        q.push(format!("wip={}", if d { "yes" } else { "no" }));
    }
    if let Some(b) = &w.target {
        if !crate::git::valid_branch(b) {
            return Err("target must be a branch name".into());
        }
        q.push(format!("target_branch={}", encode(b)));
    }
    if let Some(t) = w.updated_after {
        q.push(format!("updated_after={}", encode(&crate::time::rfc3339(t))));
    }
    if let Some(r) = &a.git_ref {
        if !ref_ok(r) {
            return Err("ref must be a branch name".into());
        }
        q.push(format!("ref={}", encode(r)));
    }
    if let Some(s) = &a.status {
        if !PIPELINE_STATUS.contains(&s.as_str()) {
            return Err(format!("status must be one of {}", PIPELINE_STATUS.join(", ")));
        }
        q.push(format!("status={s}"));
    }
    if kind == List::Issues {
        // 機密 Issue 不列出 (內容可能被 agent 公開)
        q.push("confidential=false".into());
    }
    Ok(q.join("&"))
}

pub fn page(a: &ListArgs) -> Result<u32, String> {
    match a.page {
        None => Ok(1),
        Some(p) if (1..=MAX_PAGE).contains(&p) => Ok(p),
        Some(_) => Err(format!("page must be 1 to {MAX_PAGE}")),
    }
}

fn s(v: &Value, key: &str, max: usize) -> String {
    clean(v.get(key).and_then(Value::as_str).unwrap_or_default(), max, true)
}

fn user(v: &Value) -> String {
    v.get("username")
        .and_then(Value::as_str)
        .filter(|u| valid_username(u))
        .unwrap_or_default()
        .to_string()
}

fn users(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().map(user).filter(|u| !u.is_empty()).take(20).collect())
        .unwrap_or_default()
}

fn labels(v: &Value) -> Vec<String> {
    v.get("labels")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .take(50)
                .map(|l| clean(l, 255, true))
                .collect()
        })
        .unwrap_or_default()
}

/// GitLab 回傳的一筆 → 固定欄位 (網址只留設定的 GitLab 之下的)。`project` 為 `None` 時 (list_projects) 回傳 `None`
/// 表示不在範圍內，略過
pub fn item(kind: List, v: &Value, cfg: &Init) -> Option<Value> {
    let url = |key: &str| crate::poll::safe_url(v.get(key).and_then(Value::as_str).unwrap_or_default(), cfg);
    Some(match kind {
        List::Projects => {
            let id = v.get("id").and_then(Value::as_u64).filter(|i| *i > 0)?;
            let path = v.get("path_with_namespace").and_then(Value::as_str)?;
            if !cfg.scope.contains(id, path) {
                return None;
            }
            json!({"project_id": id, "path": clean(path, 255, true),
                   "default_branch": s(v, "default_branch", 255), "last_activity_at": s(v, "last_activity_at", 40),
                   "web_url": url("web_url")})
        }
        List::Mrs => json!({
            "iid": v.get("iid").and_then(Value::as_u64)?,
            "title": s(v, "title", 255), "state": s(v, "state", 32),
            "draft": v.get("draft").and_then(Value::as_bool).unwrap_or(false),
            "author": v.get("author").map(user).unwrap_or_default(),
            "reviewers": users(v.get("reviewers")), "labels": labels(v),
            "source_branch": s(v, "source_branch", 255), "target_branch": s(v, "target_branch", 255),
            "updated_at": s(v, "updated_at", 40), "web_url": url("web_url"),
        }),
        List::Issues => {
            // 已用 confidential=false 篩選；欄位缺少或為 true 的仍略過 (fail closed)
            if v.get("confidential").and_then(Value::as_bool) != Some(false) {
                return None;
            }
            json!({
                "iid": v.get("iid").and_then(Value::as_u64)?,
                "title": s(v, "title", 255), "state": s(v, "state", 32),
                "author": v.get("author").map(user).unwrap_or_default(),
                "assignees": users(v.get("assignees")), "labels": labels(v),
                "updated_at": s(v, "updated_at", 40), "web_url": url("web_url"),
            })
        }
        List::Branches => json!({
            "name": s(v, "name", 255),
            "commit": v.get("commit").and_then(|c| c.get("id")).and_then(Value::as_str)
                .filter(|c| crate::git::valid_sha(c)).unwrap_or_default(),
            "committed_date": v.get("commit").map(|c| s(c, "committed_date", 40)).unwrap_or_default(),
            "protected": v.get("protected").and_then(Value::as_bool).unwrap_or(true),
            "default": v.get("default").and_then(Value::as_bool).unwrap_or(false),
            "merged": v.get("merged").and_then(Value::as_bool).unwrap_or(false),
        }),
        List::Pipelines => json!({
            "id": v.get("id").and_then(Value::as_u64)?,
            "ref": s(v, "ref", 255),
            "sha": v.get("sha").and_then(Value::as_str).filter(|c| crate::git::valid_sha(c)).unwrap_or_default(),
            "status": s(v, "status", 32), "source": s(v, "source", 32),
            "created_at": s(v, "created_at", 40), "updated_at": s(v, "updated_at", 40),
            "web_url": url("web_url"),
        }),
        // 不能以 tool 加的名稱 (含逗號或控制字元) 不列
        List::Labels => {
            let name = v
                .get("name")
                .and_then(Value::as_str)
                .filter(|n| crate::control::valid_label(n))?;
            json!({"name": name, "description": s(v, "description", 255)})
        }
    })
}

/// 清單的 API 路徑 (含開頭的 `?` 與之後要接的條件)。
/// list_projects：範圍只有一個群組 (沒有個別的專案) 時列那個群組 (含子群組) 的專案，否則列 bot 是成員的專案
/// (結果都再以範圍過濾；整個 GitLab 的清單在大型實例上，範圍內的專案可能在讀取上限之後)
fn path(kind: List, project: Option<&Project>, cfg: &Init) -> String {
    let sc = &cfg.scope;
    match (kind, project) {
        (List::Projects, _) if sc.groups.len() == 1 && sc.project_ids.is_empty() && sc.project_paths.is_empty() => {
            format!("/groups/{}/projects?include_subgroups=true&", encode(&sc.groups[0]))
        }
        (List::Projects, _) => "/projects?membership=true&".into(),
        (_, None) => "/projects?".into(),
        (List::Mrs, Some(p)) => format!("/projects/{}/merge_requests?", p.id),
        (List::Issues, Some(p)) => format!("/projects/{}/issues?", p.id),
        (List::Branches, Some(p)) => format!("/projects/{}/repository/branches?", p.id),
        (List::Pipelines, Some(p)) => format!("/projects/{}/pipelines?", p.id),
        (List::Labels, Some(p)) => format!("/projects/{}/labels?", p.id),
    }
}

/// 跨專案的一筆 MR：同 [`item`]，另有專案、HEAD 與非系統留言數。範圍外、被排除或讀不到專案的為 `None`
fn cross_mr(v: &Value, cfg: &Init) -> Option<Value> {
    let id = v.get("project_id").and_then(Value::as_u64).filter(|i| *i > 0)?;
    let path = crate::web::ref_path(v)?;
    if !cfg.scope.contains(id, &path) {
        return None;
    }
    let mut out = item(List::Mrs, v, cfg)?;
    out["project_id"] = json!(id);
    out["path"] = json!(path);
    out["sha"] = json!(crate::web::sha(v.get("sha")));
    out["user_notes_count"] = json!(v.get("user_notes_count").and_then(Value::as_u64).unwrap_or(0));
    Some(out)
}

/// 群組的 API 路徑：排除的、與範圍沒有交集的群組不查詢，否則能以名稱試出範圍外的群組與它的 MR 筆數
async fn group_path(gl: &GitLab, cfg: &Init, group: &str) -> Result<String, String> {
    // 純數字會被 GitLab 當成群組 id，不是路徑
    if !crate::config::valid_path(group, 1) || group.bytes().all(|b| b.is_ascii_digit()) {
        return Err("group must be a group path, not an id".into());
    }
    if cfg.scope.excluded_group(group) {
        return Err(format!("group {group} is excluded (gitlab.exclude)"));
    }
    if !cfg.scope.overlaps_group(group) && !has_project_by_id(gl, cfg, group).await {
        return Err(format!("group {group} is not in the gitlab scope"));
    }
    Ok(format!("/groups/{}/merge_requests?", encode(group)))
}

/// 以 id 設定的專案有沒有在群組 `group` 底下 (查到一個就停；讀不到的專案略過)
async fn has_project_by_id(gl: &GitLab, cfg: &Init, group: &str) -> bool {
    for id in &cfg.scope.project_ids {
        if let Ok(p) = gl.project(*id).await
            && p.id == *id
            && cfg.scope.contains(p.id, &p.path_with_namespace)
            && crate::config::under(&p.path_with_namespace, group)
        {
            return true;
        }
    }
    false
}

/// 跨專案的 MR (`list_mrs` 沒有 `project`)：查群組或整個範圍，逐筆以範圍過濾。
/// `filtered_out`：這頁被濾掉的筆數；帶 `search`、`labels` 時為 `null`，否則能試出範圍外 MR 的標題、描述與 label。
/// `truncated`：已到頁數上限，後面可能還有
async fn cross_mrs(gl: &GitLab, cfg: &Init, a: &ListArgs, q: &str, page: u32) -> Result<Value, String> {
    let path = match &a.group {
        Some(g) => group_path(gl, cfg, g).await?,
        None => crate::web::list_path(Kind::Mr, None, cfg),
    };
    let raw = gl
        .list_page(&format!("{path}{q}&per_page={PAGE_SIZE}&page={page}"))
        .await?;
    let full = raw.len() >= PAGE_SIZE as usize;
    let items: Vec<Value> = raw.iter().filter_map(|v| cross_mr(v, cfg)).collect();
    let filtered = (a.search.is_none() && a.labels.is_none()).then_some(raw.len() - items.len());
    Ok(json!({
        "items": items,
        "filtered_out": filtered,
        "page": page,
        "next_page": (full && page < MAX_PAGE).then_some(page + 1),
        "truncated": full && page >= MAX_PAGE,
    }))
}

/// 一頁清單：參數檢查 → 範圍內的專案 (list_projects 以外) → GitLab → 固定欄位。
/// `next_page`：GitLab 這頁是滿的 (可能還有下一頁) 時為下一頁的頁碼
pub async fn run(gl: &GitLab, cfg: &Init, kind: List, a: &ListArgs) -> Result<Value, String> {
    let q = query(kind, a)?;
    let page = page(a)?;
    if kind == List::Mrs && a.project.is_none() {
        return cross_mrs(gl, cfg, a, &q, page).await;
    }
    let project = match &a.project {
        Some(p) => Some(crate::checkout::resolve_project(gl, cfg, p).await?),
        None => None,
    };
    let sep = if q.is_empty() { "" } else { "&" };
    let raw = gl
        .list_page(&format!(
            "{}{q}{sep}per_page={PAGE_SIZE}&page={page}",
            path(kind, project.as_ref(), cfg)
        ))
        .await?;
    let full = raw.len() >= PAGE_SIZE as usize;
    let items: Vec<Value> = raw.iter().filter_map(|v| item(kind, v, cfg)).collect();
    let mut out = json!({
        "items": items,
        "page": page,
        "next_page": if full && page < MAX_PAGE { json!(page + 1) } else { Value::Null },
    });
    if let Some(p) = project {
        out["project_id"] = json!(p.id);
        out["path"] = json!(clean(&p.path_with_namespace, 255, true));
    }
    Ok(out)
}

/// `issue_info`：Issue 的標題、狀態、建立者與網址 (使用者以 Issue 建立任務時，core 檢查後放行)。機密 Issue 拒絕
pub async fn issue_info(gl: &GitLab, cfg: &Init, project: &str, iid: u64) -> Result<Value, String> {
    if iid == 0 {
        return Err("invalid iid".into());
    }
    let p = crate::checkout::resolve_project(gl, cfg, project).await?;
    let issue = gl.issue(p.id, iid).await?;
    if issue.iid != iid {
        return Err("issue was not found".into());
    }
    if issue.confidential {
        return Err("confidential issues are not available".into());
    }
    let author = Some(issue.author.username.as_str()).filter(|u| valid_username(u));
    Ok(json!({
        "project_id": p.id,
        "path": clean(&p.path_with_namespace, 255, true),
        "iid": issue.iid,
        "state": clean(&issue.state, 32, true),
        "author": author.unwrap_or_default(),
        "title": clean(&issue.title, 150, true),
        "web_url": crate::poll::safe_url(&issue.web_url, cfg),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: Value) -> ListArgs {
        serde_json::from_value(v).unwrap()
    }

    /// WebUI 才有的篩選不從 agent 的參數讀
    #[test]
    fn web_filters_are_not_agent_arguments() {
        for bad in [
            json!({"project": "g/p", "web": {"sort": "created_asc"}}),
            json!({"project": "g/p", "sort": "created_asc"}),
            json!({"project": "g/p", "milestone": "v1"}),
            json!({"project": "g/p", "target": "main"}),
        ] {
            assert!(serde_json::from_value::<ListArgs>(bad.clone()).is_err(), "{bad}");
        }
    }

    /// 篩選只接受這種清單的欄位、固定的值；所有值都編碼，注入其他 query 參數或路徑都不可能
    #[test]
    fn filters_are_strict_and_encoded() {
        let ok = query(
            List::Mrs,
            &args(json!({"project": "g/p", "search": "a&b=c#d", "labels": ["bug", "a b"], "reviewer": "bot", "state": "all"})),
        )
        .unwrap();
        assert!(ok.contains("search=a%26b%3Dc%23d"), "{ok}");
        assert!(ok.contains("labels=bug,a%20b"), "{ok}");
        assert!(ok.contains("reviewer_username=bot") && ok.contains("state=all"), "{ok}");
        assert_eq!(
            query(List::Issues, &args(json!({"project": "1"}))).unwrap(),
            "order_by=updated_at&state=opened&confidential=false"
        );
        for (kind, bad) in [
            (List::Projects, json!({"project": "g/p"})),
            (List::Mrs, json!({})),
            (List::Mrs, json!({"project": "g/p", "assignee": "a"})),
            (List::Issues, json!({"project": "g/p", "reviewer": "a"})),
            (List::Issues, json!({"project": "g/p", "state": "merged"})),
            (List::Mrs, json!({"project": "g/p", "state": "Opened"})),
            (List::Mrs, json!({"project": "g/p", "author": "a&admin=true"})),
            (List::Mrs, json!({"project": "g/p", "search": ""})),
            (List::Mrs, json!({"project": "g/p", "search": "a\nb"})),
            (List::Mrs, json!({"project": "g/p", "search": "x".repeat(101)})),
            (List::Mrs, json!({"project": "g/p", "labels": []})),
            (List::Mrs, json!({"project": "g/p", "labels": ["a,b"]})),
            (List::Mrs, json!({"project": "g/p", "labels": vec!["l"; 11]})),
            (List::Branches, json!({"project": "g/p", "ref": "main"})),
            (List::Labels, json!({"project": "g/p", "state": "all"})),
            (List::Labels, json!({"search": "bug"})),
            (List::Pipelines, json!({"project": "g/p", "ref": "../x"})),
            (List::Pipelines, json!({"project": "g/p", "ref": "-x"})),
            (List::Pipelines, json!({"project": "g/p", "ref": "a b"})),
            (List::Pipelines, json!({"project": "g/p", "status": "SUCCESS"})),
            (List::Pipelines, json!({"project": "g/p", "search": "x"})),
        ] {
            assert!(query(kind, &args(bad.clone())).is_err(), "{kind:?} {bad}");
        }
        assert!(serde_json::from_value::<ListArgs>(json!({"project": "g/p", "per_page": 100})).is_err());
        for (p, ok) in [
            (None, true),
            (Some(1), true),
            (Some(50), true),
            (Some(0), false),
            (Some(51), false),
        ] {
            assert_eq!(
                page(&ListArgs {
                    page: p,
                    ..Default::default()
                })
                .is_ok(),
                ok,
                "{p:?}"
            );
        }
    }

    /// 跨專案的 MR：四個條件至少一個、project 與 group 擇一、group 只限 MR；排序不受更新影響，帶 project 的不變
    #[test]
    fn cross_project_mrs_need_a_condition() {
        for ok in [
            json!({"reviewer": "bob"}),
            json!({"author": "bob", "state": "merged"}),
            json!({"group": "team"}),
            json!({"group": "team/sub", "reviewer": "bob", "search": "x", "labels": ["bug"]}),
        ] {
            let q = query(List::Mrs, &args(ok.clone())).unwrap();
            assert!(q.starts_with("order_by=created_at&sort=desc&"), "{ok}: {q}");
        }
        assert_eq!(
            query(List::Mrs, &args(json!({"project": "g/p", "reviewer": "bob"}))).unwrap(),
            "order_by=updated_at&state=opened&reviewer_username=bob"
        );
        for (kind, bad, why) in [
            (List::Mrs, json!({}), "at least one of project, group, reviewer, author"),
            (
                List::Mrs,
                json!({"state": "opened", "search": "x", "labels": ["a"]}),
                "at least one of",
            ),
            (List::Mrs, json!({"project": "g/p", "group": "g"}), "not both"),
            (List::Mrs, json!({"reviewer": "bob&scope=all"}), "username"),
            (List::Mrs, json!({"reviewer": ""}), "username"),
            (List::Projects, json!({"group": "g"}), "only for merge requests"),
            (
                List::Issues,
                json!({"group": "g", "author": "bob"}),
                "only for merge requests",
            ),
            (List::Issues, json!({"author": "bob"}), "give a project"),
            (
                List::Pipelines,
                json!({"project": "g/p", "group": "g"}),
                "only for merge requests",
            ),
        ] {
            let e = query(kind, &args(bad.clone())).unwrap_err();
            assert!(e.contains(why), "{kind:?} {bad}: {e}");
        }
    }

    /// 群組：路徑穿越、編碼、id 拒絕；排除的群組 (不分大小寫、含子群組) 與範圍外的群組不查詢
    #[tokio::test]
    async fn groups_outside_the_scope_are_not_queried() {
        let gl = GitLab::new("https://gitlab.example.com", "t").unwrap();
        let mut c = cfg();
        c.scope.project_ids.clear();
        c.scope.project_paths = vec!["solo/app".into()];
        c.scope.groups = vec!["team".into(), "big/part".into()];
        c.scope.exclude_groups = vec!["team/private".into()];
        for (g, want) in [
            ("team", "/groups/team/merge_requests?"),
            ("Team/Sub", "/groups/Team%2FSub/merge_requests?"),
            ("big", "/groups/big/merge_requests?"),
            ("solo", "/groups/solo/merge_requests?"),
        ] {
            assert_eq!(group_path(&gl, &c, g).await.unwrap(), want);
        }
        for (g, why) in [
            ("team/private", "is excluded"),
            ("TEAM/Private/deep", "is excluded"),
            ("teamx", "not in the gitlab scope"),
            ("tea", "not in the gitlab scope"),
            ("solo/app", "not in the gitlab scope"),
            ("other", "not in the gitlab scope"),
            ("12", "not an id"),
            ("", "group path"),
            ("team/../other", "group path"),
            ("team%2Fprivate", "group path"),
            ("team/", "group path"),
            ("team?scope=all", "group path"),
            ("team#", "group path"),
        ] {
            let e = group_path(&gl, &c, g).await.unwrap_err();
            assert!(e.contains(why), "{g}: {e}");
        }
    }

    /// list_projects：範圍只有一個群組時列群組 (含子群組，路徑編碼)；另有個別專案或多個群組時列 bot 是成員的專案
    #[test]
    fn project_lists_use_the_group_when_it_is_the_whole_scope() {
        let mut c = cfg();
        assert_eq!(path(List::Projects, None, &c), "/projects?membership=true&");
        c.scope.project_ids.clear();
        c.scope.groups = vec!["team/sub group".into()];
        assert_eq!(
            path(List::Projects, None, &c),
            "/groups/team%2Fsub%20group/projects?include_subgroups=true&"
        );
        c.scope.groups.push("other".into());
        assert_eq!(path(List::Projects, None, &c), "/projects?membership=true&");
        c.scope.groups.truncate(1);
        c.scope.project_paths = vec!["x/y".into()];
        assert_eq!(path(List::Projects, None, &c), "/projects?membership=true&");
    }

    fn cfg() -> Init {
        let mut c: Init = serde_json::from_value(json!({
            "url": "https://gitlab.example.com", "token": "t", "trusted_users": [], "bot_username": "bot",
            "branch_prefix": "uran/", "scope": {"project_ids": [7], "project_paths": [], "groups": ["team"],
                "exclude_project_ids": [], "exclude_project_paths": ["team/secret"], "exclude_groups": []},
            "allow": {"review_mr": true, "process_issue": true, "comment": true, "issue_update": true,
                "clone": true, "push": true, "create_mr": true, "approve": false, "mr_update": false},
            "mr": {"allow_untrusted_creators": false, "label": ""},
            "issue": {"allow_untrusted_creators": false, "label": ""},
            "keep_repo_claude": [], "poll_secs": 60, "since": "2026-01-01T00:00:00Z",
            "internal_notes": true, "state_labels": true, "force_push_branches": []
        }))
        .unwrap();
        c.scope.project_paths.clear();
        c
    }

    /// 專案清單只留範圍內、未排除的；Issue 沒有 confidential 欄位或為 true 時略過；網址只留設定的 GitLab
    #[test]
    fn items_keep_scope_and_drop_confidential() {
        let c = cfg();
        let p =
            |id: u64, path: &str| json!({"id": id, "path_with_namespace": path, "web_url": "https://evil.example/x"});
        assert!(item(List::Projects, &p(7, "other/x"), &c).is_some());
        assert!(item(List::Projects, &p(8, "team/app"), &c).is_some());
        assert!(item(List::Projects, &p(9, "team/secret"), &c).is_none());
        assert!(item(List::Projects, &p(10, "teamx/app"), &c).is_none());
        assert!(item(List::Projects, &json!({"id": 8}), &c).is_none());
        assert_eq!(item(List::Projects, &p(8, "team/app"), &c).unwrap()["web_url"], "");
        let i =
            |conf: Value| json!({"iid": 1, "title": "t\u{1b}[2J", "confidential": conf, "author": {"username": "a"}});
        assert!(item(List::Issues, &i(json!(false)), &c).is_some());
        assert!(item(List::Issues, &i(json!(true)), &c).is_none());
        assert!(item(List::Issues, &i(Value::Null), &c).is_none());
        assert_eq!(item(List::Issues, &i(json!(false)), &c).unwrap()["title"], "t[2J");
        // 分支：讀不到 protected 時視為受保護
        assert_eq!(
            item(List::Branches, &json!({"name": "x"}), &c).unwrap()["protected"],
            true
        );
        // label：不能以 tool 加的名稱不列，說明清除控制字元
        assert_eq!(
            item(
                List::Labels,
                &json!({"name": "type::bug", "description": "a\u{1b}[2J"}),
                &c
            ),
            Some(json!({"name": "type::bug", "description": "a[2J"}))
        );
        for bad in [json!("a,b"), json!("a\nb"), json!("a\u{202e}b"), json!(""), Value::Null] {
            assert_eq!(item(List::Labels, &json!({"name": bad}), &c), None, "{bad}");
        }
    }
}
