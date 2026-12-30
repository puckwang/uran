//! WebUI 的 GitLab 頁 (`web_list`、`web_item`、`web_milestones`、`web_mine`、`web_watch`、`web_update`)：使用者本人在 WebUI 的操作，
//! 經 core 驗證後交來。範圍同 agent (扣掉排除)，機密 Issue 一律拒絕，不檢查 `gitlab.allow.*`。
//! 參數在組成 GitLab 網址前逐項檢查，值一律以 [`encode`] 編碼或為數字；回傳只挑固定欄位並清除控制字元。

use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::checkout::scoped_project;
use crate::config::{Init, valid_username};
use crate::gitlab::{GitLab, Kind, encode, valid_discussion_id};
use crate::listing::{List, ListArgs, WebFilters};
use crate::{clean, clean_clipped};

/// 清單每頁筆數 (同 agent 的清單)
pub const PAGE_SIZE: usize = 50;
/// 描述、每則留言、diff 每個檔案的上限 (字元)
pub const MAX_DESCRIPTION: usize = 64 * 1024;
pub const MAX_NOTE: usize = 16 * 1024;
pub const MAX_DIFF: usize = 1024 * 1024;
/// 每頁的討論串留言數上限、commit 與 diff 每頁的筆數、pipeline 數
pub const MAX_NOTES: usize = 200;
/// 一頁的留言或 diff 合計 (放進 JSON 後的位元組)：加上其他欄位仍在控制通道一行的上限 ([`crate::MAX_LINE`]) 之內
pub const MAX_PAGE_TEXT: usize = 600 * 1024;
const COMMITS_PAGE: usize = 50;
const DIFFS_PAGE: usize = 20;
const PIPELINES_PAGE: usize = 20;
const JOBS_PAGE: usize = 100;
/// 專案 label 的上限 (選單用)
pub const MAX_LABELS_SHOWN: usize = 200;
/// 專案 milestone 的上限 (選單用；GitLab 一頁的上限)
pub const MAX_MILESTONES: usize = 100;
/// 追蹤一次查詢的項目數上限
pub const MAX_WATCH: usize = 200;
/// 「提到我」：最近幾天的 To-Do
const MENTION_DAYS: i64 = 30;
/// 錯誤訊息的上限
pub const MAX_ERROR: usize = 500;
/// 頁數上限
const MAX_PAGE: u32 = 50;
/// 清單的一頁都在範圍外時，一次最多往下讀的頁數
const LIST_PAGES: u32 = 5;
/// reviewer、assignee 一次最多加或移除的人數
const MAX_PEOPLE: usize = 10;

fn kind(s: &str) -> Result<Kind, String> {
    match s {
        "mr" => Ok(Kind::Mr),
        "issue" => Ok(Kind::Issue),
        _ => Err("kind must be mr or issue".into()),
    }
}

fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Mr => "mr",
        Kind::Issue => "issue",
    }
}

fn page(p: Option<u32>) -> Result<u32, String> {
    match p {
        None => Ok(1),
        Some(p) if (1..=MAX_PAGE).contains(&p) => Ok(p),
        Some(_) => Err(format!("page must be 1 to {MAX_PAGE}")),
    }
}

fn id_ok(n: u64) -> bool {
    (1..=(1u64 << 53) - 1).contains(&n)
}

fn s(v: &Value, key: &str, max: usize) -> String {
    clean(v.get(key).and_then(Value::as_str).unwrap_or_default(), max, true)
}

fn user(v: Option<&Value>) -> String {
    v.and_then(|u| u.get("username"))
        .and_then(Value::as_str)
        .filter(|u| valid_username(u))
        .unwrap_or_default()
        .to_string()
}

fn users(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|u| user(Some(u)))
                .filter(|u| !u.is_empty())
                .take(20)
                .collect()
        })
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

pub fn sha(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .filter(|s| crate::git::valid_sha(s))
        .map(str::to_string)
}

/// 多行文字：清除控制字元 (保留換行與 tab)，截到 `max` 字元；回傳 (文字, 是否截斷)
fn block(v: Option<&Value>, max: usize) -> (String, bool) {
    clean_clipped(v.and_then(Value::as_str).unwrap_or_default(), max, false)
}

/// [`block`] 會移除其中的字元 (例如組合 emoji 的 ZWJ)：編輯後寫回 GitLab 時就會消失。換行的 `\r` 不算
fn stripped(v: Option<&Value>) -> bool {
    v.and_then(Value::as_str)
        .is_some_and(|t| t.chars().any(|c| c != '\r' && crate::is_unsafe(c)))
}

fn url(v: &Value, key: &str, cfg: &Init) -> String {
    crate::poll::safe_url(v.get(key).and_then(Value::as_str).unwrap_or_default(), cfg)
}

/// `references.full` (`group/project!12`、`group/project#3`) 的專案路徑
pub fn ref_path(v: &Value) -> Option<String> {
    let full = v.get("references")?.get("full")?.as_str()?;
    let cut = full.rfind(['!', '#'])?;
    let path = &full[..cut];
    crate::config::valid_path(path, 2).then(|| path.to_string())
}

/// 清單的一筆 → 固定欄位。範圍外、排除的專案或機密 (欄位缺少也算) 的 Issue 為 `None`
pub fn row(k: Kind, v: &Value, cfg: &Init) -> Option<Value> {
    let project_id = v.get("project_id").and_then(Value::as_u64).filter(|i| *i > 0)?;
    let path = ref_path(v)?;
    if !cfg.scope.contains(project_id, &path) {
        return None;
    }
    if k == Kind::Issue && v.get("confidential").and_then(Value::as_bool) != Some(false) {
        return None;
    }
    let mut out = json!({
        "kind": kind_name(k),
        "project_id": project_id,
        "path": clean(&path, 255, true),
        "iid": v.get("iid").and_then(Value::as_u64).filter(|i| *i > 0)?,
        "title": s(v, "title", 255),
        "state": s(v, "state", 32),
        "author": user(v.get("author")),
        "created_at": s(v, "created_at", 40),
        "updated_at": s(v, "updated_at", 40),
        "labels": labels(v),
        "user_notes_count": v.get("user_notes_count").and_then(Value::as_u64).unwrap_or(0),
        "web_url": url(v, "web_url", cfg),
    });
    if k == Kind::Mr {
        out["draft"] = json!(v.get("draft").and_then(Value::as_bool).unwrap_or(false));
        out["sha"] = json!(sha(v.get("sha")));
    }
    Some(out)
}

// ---------------------------------------------------------------- web_list

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebListArgs {
    pub kind: String,
    #[serde(default)]
    pub project: Option<u64>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub search: Option<String>,
    #[serde(default)]
    pub labels: Option<Vec<String>>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub assignee: Option<String>,
    #[serde(default)]
    pub reviewer: Option<String>,
    #[serde(default)]
    pub milestone: Option<String>,
    #[serde(default)]
    pub draft: Option<bool>,
    #[serde(default)]
    pub target: Option<String>,
    /// 最近多久內更新的：`1d`、`7d`、`30d`、`90d`
    #[serde(default)]
    pub updated: Option<String>,
    #[serde(default)]
    pub sort: Option<String>,
    #[serde(default)]
    pub page: Option<u32>,
}

/// 清單的 API 路徑 (含 `?`)：指定專案時那個專案；範圍只有一個專案或一個群組時那個專案或群組；
/// 否則 bot 看得到的全部 (再以範圍過濾，一頁可能少於 [`PAGE_SIZE`] 筆)
pub fn list_path(k: Kind, project: Option<u64>, cfg: &Init) -> String {
    let what = k.api();
    let sc = &cfg.scope;
    let (ids, paths, groups) = (sc.project_ids.len(), sc.project_paths.len(), sc.groups.len());
    match project {
        Some(id) => format!("/projects/{id}/{what}?"),
        None if (ids, paths, groups) == (1, 0, 0) => format!("/projects/{}/{what}?", sc.project_ids[0]),
        None if (ids, paths, groups) == (0, 1, 0) => format!("/projects/{}/{what}?", encode(&sc.project_paths[0])),
        None if (ids, paths, groups) == (0, 0, 1) => format!("/groups/{}/{what}?", encode(&sc.groups[0])),
        None => format!("/{what}?scope=all&"),
    }
}

pub async fn list(gl: &GitLab, cfg: &Init, a: WebListArgs) -> Result<Value, String> {
    let k = kind(&a.kind)?;
    let page = page(a.page)?;
    let days = match a.updated.as_deref() {
        None => None,
        Some("1d") => Some(1),
        Some("7d") => Some(7),
        Some("30d") => Some(30),
        Some("90d") => Some(90),
        Some(_) => return Err("updated must be 1d, 7d, 30d or 90d".into()),
    };
    let la = ListArgs {
        search: a.search,
        state: a.state,
        labels: a.labels,
        author: a.author,
        reviewer: a.reviewer,
        web: WebFilters {
            assignee: a.assignee,
            milestone: a.milestone,
            draft: a.draft,
            target: a.target,
            updated_after: days.map(|d| crate::time::now_ms() - d * 86_400_000),
            sort: a.sort,
        },
        ..Default::default()
    };
    let q = crate::listing::filters(if k == Kind::Mr { List::Mrs } else { List::Issues }, &la)?;
    if let Some(id) = a.project {
        if !id_ok(id) {
            return Err("invalid project".into());
        }
        scoped_project(gl, cfg, id).await?;
    }
    // 整頁都在範圍外時往下讀到有項目為止 (最多 LIST_PAGES 頁)；`next_page` 為實際讀到的下一頁
    let mut at = page;
    loop {
        let raw = gl
            .web_get(&format!(
                "{}{q}&per_page={PAGE_SIZE}&page={at}",
                list_path(k, a.project, cfg)
            ))
            .await?;
        let raw = raw.as_array().map(Vec::as_slice).unwrap_or_default();
        let next = (raw.len() >= PAGE_SIZE && at < MAX_PAGE).then_some(at + 1);
        let items: Vec<Value> = raw.iter().filter_map(|v| row(k, v, cfg)).collect();
        match next {
            Some(n) if items.is_empty() && n < page + LIST_PAGES => at = n,
            _ => return Ok(json!({"items": items, "page": page, "next_page": next})),
        }
    }
}

// ---------------------------------------------------------------- web_item

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebItemArgs {
    pub kind: String,
    pub project_id: u64,
    pub iid: u64,
    pub section: String,
    #[serde(default)]
    pub page: Option<u32>,
    /// `labels` 的搜尋字 (1..=100 字元，GitLab 比對名稱與說明)
    #[serde(default)]
    pub search: Option<String>,
}

/// MR 或 Issue 本體 (原始 JSON)：專案在範圍內、iid 相同；Issue 不可是機密 (欄位缺少也算)
pub async fn target(gl: &GitLab, cfg: &Init, k: Kind, project: u64, iid: u64) -> Result<Value, String> {
    if !id_ok(project) || !id_ok(iid) {
        return Err("invalid project or iid".into());
    }
    let p = scoped_project(gl, cfg, project).await?;
    let mut v = gl.web_get(&format!("/projects/{project}/{}/{iid}", k.api())).await?;
    if v.get("iid").and_then(Value::as_u64) != Some(iid) {
        return Err(format!("{} was not found", kind_name(k)));
    }
    if k == Kind::Issue && v.get("confidential").and_then(Value::as_bool) != Some(false) {
        return Err("confidential issues are not available".into());
    }
    // 專案的路徑 (範圍檢查用的)：core 再確認一次
    v["uran_path"] = json!(clean(&p.path_with_namespace, 255, true));
    Ok(v)
}

fn milestone(v: &Value) -> Value {
    match v.get("milestone") {
        Some(m) if m.is_object() => json!({
            "id": m.get("id").and_then(Value::as_u64),
            "title": s(m, "title", 255),
        }),
        _ => Value::Null,
    }
}

fn pipeline(v: Option<&Value>, cfg: &Init) -> Value {
    match v {
        Some(p) if p.is_object() => json!({
            "id": p.get("id").and_then(Value::as_u64),
            "status": s(p, "status", 32),
            "sha": sha(p.get("sha")),
            "web_url": url(p, "web_url", cfg),
        }),
        _ => Value::Null,
    }
}

async fn overview(
    gl: &GitLab,
    cfg: &Init,
    k: Kind,
    v: &Value,
    project: u64,
    iid: u64,
    page: u32,
) -> Result<Value, String> {
    let (description, description_truncated) = block(v.get("description"), MAX_DESCRIPTION);
    let mut out = json!({
        "kind": kind_name(k),
        "project_id": project,
        "iid": iid,
        "title": s(v, "title", 255),
        "state": s(v, "state", 32),
        "author": user(v.get("author")),
        "created_at": s(v, "created_at", 40),
        "updated_at": s(v, "updated_at", 40),
        "description": description,
        "description_truncated": description_truncated,
        "description_stripped": stripped(v.get("description")),
        "labels": labels(v),
        "assignees": users(v.get("assignees")),
        "milestone": milestone(v),
        "user_notes_count": v.get("user_notes_count").and_then(Value::as_u64).unwrap_or(0),
        "web_url": url(v, "web_url", cfg),
    });
    match k {
        Kind::Issue => out["due_date"] = json!(s(v, "due_date", 10)),
        Kind::Mr => {
            let approvals = gl
                .web_get(&format!("/projects/{project}/merge_requests/{iid}/approvals"))
                .await?;
            let approved_by: Vec<String> = approvals
                .get("approved_by")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .map(|x| user(x.get("user")))
                        .filter(|u| !u.is_empty())
                        .take(50)
                        .collect()
                })
                .unwrap_or_default();
            for (key, val) in [
                ("draft", json!(v.get("draft").and_then(Value::as_bool).unwrap_or(false))),
                ("source_branch", json!(s(v, "source_branch", 255))),
                ("target_branch", json!(s(v, "target_branch", 255))),
                ("sha", json!(sha(v.get("sha")))),
                ("detailed_merge_status", json!(s(v, "detailed_merge_status", 64))),
                (
                    "has_conflicts",
                    json!(v.get("has_conflicts").and_then(Value::as_bool).unwrap_or(false)),
                ),
                (
                    "blocking_discussions_resolved",
                    json!(
                        v.get("blocking_discussions_resolved")
                            .and_then(Value::as_bool)
                            .unwrap_or(false)
                    ),
                ),
                ("head_pipeline", pipeline(v.get("head_pipeline"), cfg)),
                ("reviewers", json!(users(v.get("reviewers")))),
                (
                    "force_remove_source_branch",
                    json!(
                        v.get("force_remove_source_branch")
                            .and_then(Value::as_bool)
                            .unwrap_or(false)
                    ),
                ),
                (
                    "squash_on_merge",
                    json!(v.get("squash_on_merge").and_then(Value::as_bool).unwrap_or(false)),
                ),
                ("approved_by", json!(approved_by)),
                (
                    "approvals_required",
                    json!(approvals.get("approvals_required").and_then(Value::as_u64).unwrap_or(0)),
                ),
                (
                    "approvals_left",
                    json!(approvals.get("approvals_left").and_then(Value::as_u64).unwrap_or(0)),
                ),
            ] {
                out[key] = val;
            }
        }
    }
    let (discussions, next) = discussions(gl, k, project, iid, page).await?;
    out["discussions"] = json!(discussions);
    out["page"] = json!(page);
    out["next_page"] = json!(next);
    Ok(out)
}

/// 文字放進 JSON 後在 `left` 位元組內的部分 (扣掉用去的)；回傳 (文字, 是否截斷)
fn fit(text: String, left: &mut usize) -> (String, bool) {
    let mut used = 0;
    for (i, c) in text.char_indices() {
        // `block` 之後只有換行、tab、引號與反斜線會跳脫
        let n = if matches!(c, '"' | '\\' | '\n' | '\t') {
            2
        } else {
            c.len_utf8()
        };
        if used + n > *left {
            // 之後的項目不再放 (放得下也一樣)：順序在後面的不會比前面的完整
            *left = 0;
            return (text[..i].to_string(), true);
        }
        used += n;
    }
    *left -= used;
    (text, false)
}

/// 一頁討論串 (每頁 100 串，留言合計最多 [`MAX_NOTES`] 則、[`MAX_PAGE_TEXT`] 位元組，超過的截斷)
async fn discussions(
    gl: &GitLab,
    k: Kind,
    project: u64,
    iid: u64,
    page: u32,
) -> Result<(Vec<Value>, Option<u32>), String> {
    let raw = gl
        .web_get(&format!(
            "/projects/{project}/{}/{iid}/discussions?per_page=100&page={page}",
            k.api()
        ))
        .await?;
    let raw = raw.as_array().cloned().unwrap_or_default();
    let mut left = MAX_NOTES;
    let mut text_left = MAX_PAGE_TEXT;
    let mut out = Vec::new();
    let mut truncated = false;
    for d in &raw {
        let Some(id) = d.get("id").and_then(Value::as_str).filter(|i| valid_discussion_id(i)) else {
            continue;
        };
        let notes: Vec<Value> = d.get("notes").and_then(Value::as_array).cloned().unwrap_or_default();
        if left == 0 && !notes.is_empty() {
            truncated = true;
            break;
        }
        // 放不下的討論串保留最新的留言
        let skip = notes.len().saturating_sub(left);
        truncated |= skip > 0;
        left -= notes.len() - skip;
        let resolvable = notes
            .iter()
            .any(|n| n.get("resolvable").and_then(Value::as_bool) == Some(true));
        let resolved = resolvable
            && notes
                .iter()
                .filter(|n| n.get("resolvable").and_then(Value::as_bool) == Some(true))
                .all(|n| n.get("resolved").and_then(Value::as_bool) == Some(true));
        let notes: Vec<Value> = notes
            .iter()
            .skip(skip)
            .filter_map(|n| {
                let (body, clipped) = block(n.get("body"), MAX_NOTE);
                let (body, cut) = fit(body, &mut text_left);
                let body_truncated = clipped || cut;
                let pos = n.get("position");
                let file = pos
                    .and_then(|p| p.get("new_path").or_else(|| p.get("old_path")))
                    .and_then(Value::as_str)
                    .filter(|p| crate::control::valid_file_path(p));
                let line = pos.and_then(|p| {
                    p.get("new_line")
                        .and_then(Value::as_u64)
                        .or_else(|| p.get("old_line").and_then(Value::as_u64))
                });
                Some(json!({
                    "note_id": n.get("id").and_then(Value::as_u64).filter(|i| *i > 0)?,
                    "author": user(n.get("author")),
                    "created_at": s(n, "created_at", 40),
                    "body": body,
                    "body_truncated": body_truncated,
                    "system": n.get("system").and_then(Value::as_bool).unwrap_or(false),
                    "internal": n.get("internal").and_then(Value::as_bool).unwrap_or(false)
                        || n.get("confidential").and_then(Value::as_bool).unwrap_or(false),
                    "file": file,
                    "line": line.filter(|_| file.is_some()),
                }))
            })
            .collect();
        out.push(json!({"discussion_id": id, "resolvable": resolvable, "resolved": resolved, "notes": notes}));
    }
    // 截斷時前端顯示「在 GitLab 看」；下一頁 (較新的討論) 仍可讀
    let next = (raw.len() >= 100 && page < MAX_PAGE).then_some(page + 1);
    Ok((out, next).map_truncated(truncated))
}

trait Truncated {
    fn map_truncated(self, truncated: bool) -> Self;
}
impl Truncated for (Vec<Value>, Option<u32>) {
    /// 截斷時在最後加一個標記 (`{"truncated": true}`)，前端顯示「在 GitLab 看」
    fn map_truncated(mut self, truncated: bool) -> Self {
        if truncated {
            self.0.push(json!({"truncated": true}));
        }
        self
    }
}

async fn commits(gl: &GitLab, cfg: &Init, project: u64, iid: u64, page: u32) -> Result<Value, String> {
    let raw = gl
        .web_get(&format!(
            "/projects/{project}/merge_requests/{iid}/commits?per_page={COMMITS_PAGE}&page={page}"
        ))
        .await?;
    let raw = raw.as_array().cloned().unwrap_or_default();
    let items: Vec<Value> = raw
        .iter()
        .filter_map(|c| {
            Some(json!({
                "sha": sha(c.get("id"))?,
                "title": s(c, "title", 255),
                "author": s(c, "author_name", 100),
                "created_at": s(c, "created_at", 40),
                "web_url": url(c, "web_url", cfg),
            }))
        })
        .collect();
    let next = (raw.len() >= COMMITS_PAGE && page < MAX_PAGE).then_some(page + 1);
    Ok(json!({"items": items, "page": page, "next_page": next}))
}

/// pipeline 在 `project` 以外的專案 (fork) 執行；沒有 `project_id` 時視為在 `project`
fn elsewhere(p: &Value, project: u64) -> bool {
    p.get("project_id")
        .and_then(Value::as_u64)
        .is_some_and(|id| id != project)
}

/// MR 的 pipeline 與最近一個的 job。讀不到 job 時 (GitLab 的 job 清單另需 Pipeline 權限) 原因寫在 `jobs_error`，pipeline 照列
async fn pipelines(gl: &GitLab, cfg: &Init, project: u64, iid: u64) -> Result<Value, String> {
    let raw = gl
        .web_get(&format!(
            "/projects/{project}/merge_requests/{iid}/pipelines?per_page={PIPELINES_PAGE}"
        ))
        .await?;
    let raw = raw.as_array().cloned().unwrap_or_default();
    let items: Vec<Value> = raw
        .iter()
        .filter_map(|p| {
            Some(json!({
                "id": p.get("id").and_then(Value::as_u64).filter(|i| *i > 0)?,
                "status": s(p, "status", 32),
                "ref": s(p, "ref", 255),
                "sha": sha(p.get("sha")),
                "created_at": s(p, "created_at", 40),
                "web_url": url(p, "web_url", cfg),
                "fork": elsewhere(p, project),
            }))
        })
        .collect();
    // 最近一個 pipeline 的 job，最多 JOBS_PAGE 個；在 fork 執行的屬於來源專案 (不在範圍內)，不讀
    let mut jobs_more = false;
    let mut jobs_error = None;
    let latest = items.first().filter(|p| p["fork"] == false);
    let jobs = match latest.and_then(|p| p["id"].as_u64()) {
        Some(id) => {
            let raw = gl
                .web_get(&format!("/projects/{project}/pipelines/{id}/jobs?per_page={JOBS_PAGE}"))
                .await
                .unwrap_or_else(|e| {
                    jobs_error = Some(clean(&e, MAX_ERROR, true));
                    Value::Null
                });
            jobs_more = raw.as_array().is_some_and(|a| a.len() >= JOBS_PAGE);
            raw.as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|j| {
                            Some(json!({
                                "id": j.get("id").and_then(Value::as_u64).filter(|i| *i > 0)?,
                                "name": s(j, "name", 255),
                                "stage": s(j, "stage", 255),
                                "status": s(j, "status", 32),
                                "duration": j.get("duration").and_then(Value::as_f64),
                                "web_url": url(j, "web_url", cfg),
                            }))
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        }
        None => Vec::new(),
    };
    let mut out = json!({"items": items, "jobs": jobs, "jobs_more": jobs_more});
    if let Some(e) = jobs_error {
        out["jobs_error"] = json!(e);
    }
    Ok(out)
}

async fn changes(gl: &GitLab, project: u64, iid: u64, page: u32) -> Result<Value, String> {
    let raw = gl
        .web_get(&format!(
            "/projects/{project}/merge_requests/{iid}/diffs?per_page={DIFFS_PAGE}&page={page}"
        ))
        .await?;
    let raw = raw.as_array().cloned().unwrap_or_default();
    let mut left = MAX_PAGE_TEXT;
    let items: Vec<Value> = raw
        .iter()
        .map(|d| {
            let (diff, clipped) = block(d.get("diff"), MAX_DIFF);
            let (diff, cut) = fit(diff, &mut left);
            let flag = |k: &str| d.get(k).and_then(Value::as_bool).unwrap_or(false);
            json!({
                "old_path": s(d, "old_path", 1024),
                "new_path": s(d, "new_path", 1024),
                "new_file": flag("new_file"),
                "deleted_file": flag("deleted_file"),
                "renamed_file": flag("renamed_file"),
                "diff": diff,
                "truncated": clipped || cut || flag("too_large"),
                "collapsed": flag("collapsed"),
            })
        })
        .collect();
    let next = (raw.len() >= DIFFS_PAGE && page < MAX_PAGE).then_some(page + 1);
    Ok(json!({"items": items, "page": page, "next_page": next}))
}

/// 選單的搜尋字 → GitLab 的參數 (`&search=…`，沒有時為空)
fn search_query(search: Option<&str>) -> Result<String, String> {
    match search {
        Some(t) if crate::listing::text_ok(t, 100) => Ok(format!("&search={}", encode(t))),
        Some(_) => Err("search must be 1 to 100 characters on one line".into()),
        None => Ok(String::new()),
    }
}

/// 專案 (含上層群組) 的 label，最多 [`MAX_LABELS_SHOWN`] 個；`search` 時只取符合的 (超過上限時前端以搜尋縮小)
async fn project_labels(gl: &GitLab, project: u64, search: Option<&str>) -> Result<Value, String> {
    let q = search_query(search)?;
    let mut raw = Vec::new();
    for page in 1..=2 {
        let v = gl
            .web_get(&format!(
                "/projects/{project}/labels?include_ancestor_groups=true{q}&per_page=100&page={page}"
            ))
            .await?;
        let v = v.as_array().cloned().unwrap_or_default();
        let full = v.len() >= 100;
        raw.extend(v);
        if !full {
            break;
        }
    }
    let more = raw.len() >= MAX_LABELS_SHOWN;
    let items: Vec<Value> = raw
        .iter()
        .filter(|l| {
            l.get("name")
                .and_then(Value::as_str)
                .is_some_and(crate::control::valid_label)
        })
        .take(MAX_LABELS_SHOWN)
        .map(|l| {
            let color = l
                .get("color")
                .and_then(Value::as_str)
                .filter(|c| c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit()))
                .unwrap_or("#888888");
            json!({"name": s(l, "name", 255), "color": color, "description": s(l, "description", 255)})
        })
        .collect();
    Ok(json!({"items": items, "more": more}))
}

pub async fn item(gl: &GitLab, cfg: &Init, a: WebItemArgs) -> Result<Value, String> {
    let k = kind(&a.kind)?;
    let page = page(a.page)?;
    if k == Kind::Issue && a.section != "overview" && a.section != "labels" {
        return Err("issues have only overview and labels".into());
    }
    if a.search.is_some() && a.section != "labels" {
        return Err("search is only for section labels".into());
    }
    let v = target(gl, cfg, k, a.project_id, a.iid).await?;
    // 專案的路徑：core 再以自己的範圍確認一次
    let path = v["uran_path"].clone();
    let mut out = match a.section.as_str() {
        "overview" => overview(gl, cfg, k, &v, a.project_id, a.iid, page).await,
        "commits" => commits(gl, cfg, a.project_id, a.iid, page).await,
        "pipelines" => pipelines(gl, cfg, a.project_id, a.iid).await,
        "changes" => changes(gl, a.project_id, a.iid, page).await,
        "labels" => project_labels(gl, a.project_id, a.search.as_deref()).await,
        _ => Err("section must be overview, commits, pipelines, changes or labels".into()),
    }?;
    out["path"] = json!(path);
    Ok(out)
}

// ---------------------------------------------------------------- web_milestones

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebMilestonesArgs {
    pub project_id: u64,
    /// 搜尋字 (1..=100 字元，GitLab 比對標題與說明)
    #[serde(default)]
    pub search: Option<String>,
}

/// 專案可用的 milestone (含上層群組的，只列進行中的)，最多 [`MAX_MILESTONES`] 個；超過時以 `search` 縮小
async fn milestones(gl: &GitLab, cfg: &Init, a: WebMilestonesArgs) -> Result<Value, String> {
    if !id_ok(a.project_id) {
        return Err("invalid project".into());
    }
    let q = search_query(a.search.as_deref())?;
    let p = scoped_project(gl, cfg, a.project_id).await?;
    let raw = gl
        .web_get(&format!(
            "/projects/{}/milestones?state=active&include_ancestors=true{q}&per_page={MAX_MILESTONES}",
            a.project_id
        ))
        .await?;
    let raw = raw.as_array().map(Vec::as_slice).unwrap_or_default();
    let items: Vec<Value> = raw
        .iter()
        .take(MAX_MILESTONES)
        .filter_map(|m| {
            let id = m.get("id").and_then(Value::as_u64).filter(|i| id_ok(*i))?;
            let title = s(m, "title", 255);
            (!title.is_empty())
                .then(|| json!({"id": id, "title": title, "group": m.get("group_id").is_some_and(Value::is_u64)}))
        })
        .collect();
    Ok(json!({
        "items": items,
        "more": raw.len() >= MAX_MILESTONES,
        "project_id": a.project_id,
        // core 再以自己的範圍確認一次
        "path": clean(&p.path_with_namespace, 255, true),
    }))
}

// ---------------------------------------------------------------- web_mine

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebMineArgs {
    pub tab: String,
}

/// 「我的 GitLab」每種查詢最多讀的頁數
const MINE_PAGES: usize = 5;

fn by_updated(items: &mut [Value]) {
    items.sort_by(|a, b| b["updated_at"].as_str().cmp(&a["updated_at"].as_str()));
}

pub async fn mine(gl: &GitLab, cfg: &Init, a: WebMineArgs, now_ms: i64) -> Result<Value, String> {
    let bot = encode(&cfg.bot_username);
    let get = |k: Kind, q: String| async move {
        // 範圍外的項目濾掉後不足一頁時往下讀
        let mut rows: Vec<Value> = Vec::new();
        for page in 1..=MINE_PAGES {
            let raw = gl
                .web_get(&format!("/{}?{q}&per_page={PAGE_SIZE}&page={page}", k.api()))
                .await?;
            let items = raw.as_array().map(Vec::as_slice).unwrap_or_default();
            rows.extend(items.iter().filter_map(|v| row(k, v, cfg)));
            if items.len() < PAGE_SIZE || rows.len() >= PAGE_SIZE {
                break;
            }
        }
        Ok::<Vec<Value>, String>(rows)
    };
    let mut items = match a.tab.as_str() {
        "review" => {
            get(
                Kind::Mr,
                format!("scope=all&state=opened&reviewer_username={bot}&order_by=updated_at"),
            )
            .await?
        }
        "mine" => get(Kind::Mr, "scope=created_by_me&state=opened&order_by=updated_at".into()).await?,
        "assigned" => {
            let mut v = get(Kind::Mr, "scope=assigned_to_me&state=opened&order_by=updated_at".into()).await?;
            v.extend(
                get(
                    Kind::Issue,
                    "scope=assigned_to_me&state=opened&confidential=false&order_by=updated_at".into(),
                )
                .await?,
            );
            v
        }
        "mention" => mentions(gl, cfg, now_ms).await?,
        _ => return Err("tab must be review, mine, assigned or mention".into()),
    };
    if a.tab != "mention" {
        by_updated(&mut items);
    }
    items.truncate(PAGE_SIZE);
    Ok(json!({"items": items}))
}

/// bot 的 To-Do (pending 與 done) 中被提到的 MR、Issue，最近 [`MENTION_DAYS`] 天，新的在前；同一個項目只列一次
async fn mentions(gl: &GitLab, cfg: &Init, now_ms: i64) -> Result<Vec<Value>, String> {
    let since = now_ms - MENTION_DAYS * 86_400_000;
    let mut todos = Vec::new();
    // 由 GitLab 篩選 action：其他 To-Do (指派、審查請求) 再多也不會擠掉提及；新的在前，讀到 30 天前為止
    for (state, action) in [
        ("pending", "mentioned"),
        ("pending", "directly_addressed"),
        ("done", "mentioned"),
        ("done", "directly_addressed"),
    ] {
        for page in 1..=MINE_PAGES {
            let raw = gl
                .web_get(&format!(
                    "/todos?state={state}&action={action}&per_page=100&page={page}"
                ))
                .await?;
            let items = raw.as_array().cloned().unwrap_or_default();
            let more = items.len() >= 100
                && items
                    .last()
                    .and_then(|t| t.get("created_at"))
                    .and_then(Value::as_str)
                    .and_then(crate::time::parse_rfc3339)
                    .is_some_and(|ms| ms >= since);
            todos.extend(items);
            if !more {
                break;
            }
        }
    }
    todos.sort_by(|a, b| b["created_at"].as_str().cmp(&a["created_at"].as_str()));
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for t in &todos {
        let action = t.get("action_name").and_then(Value::as_str).unwrap_or_default();
        if !matches!(action, "mentioned" | "directly_addressed") {
            continue;
        }
        let created = t.get("created_at").and_then(Value::as_str).unwrap_or_default();
        if crate::time::parse_rfc3339(created).is_none_or(|ms| ms < since) {
            continue;
        }
        let k = match t.get("target_type").and_then(Value::as_str) {
            Some("MergeRequest") => Kind::Mr,
            Some("Issue") => Kind::Issue,
            _ => continue,
        };
        let Some(target) = t.get("target") else { continue };
        let Some(project) = t.get("project") else { continue };
        let Some(pid) = project.get("id").and_then(Value::as_u64) else {
            continue;
        };
        let Some(path) = project.get("path_with_namespace").and_then(Value::as_str) else {
            continue;
        };
        if !cfg.scope.contains(pid, path) {
            continue;
        }
        if k == Kind::Issue && target.get("confidential").and_then(Value::as_bool) != Some(false) {
            continue;
        }
        let Some(iid) = target.get("iid").and_then(Value::as_u64).filter(|i| *i > 0) else {
            continue;
        };
        if !seen.insert((k.as_str(), pid, iid)) {
            continue;
        }
        let mut r = json!({
            "kind": kind_name(k),
            "project_id": pid,
            "path": clean(path, 255, true),
            "iid": iid,
            "title": s(target, "title", 255),
            "state": s(target, "state", 32),
            "author": user(target.get("author")),
            "created_at": s(target, "created_at", 40),
            "updated_at": s(target, "updated_at", 40),
            "labels": labels(target),
            "user_notes_count": target.get("user_notes_count").and_then(Value::as_u64).unwrap_or(0),
            "web_url": url(target, "web_url", cfg),
            "action": action,
            "todo_state": s(t, "state", 16),
            "mentioned_at": clean(created, 40, true),
            "mentioned_by": user(t.get("author")),
        });
        if k == Kind::Mr {
            r["draft"] = json!(target.get("draft").and_then(Value::as_bool).unwrap_or(false));
            r["sha"] = json!(sha(target.get("sha")));
        }
        out.push(r);
    }
    Ok(out)
}

// ---------------------------------------------------------------- web_watch

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchItem {
    pub kind: String,
    pub project_id: u64,
    pub iid: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebWatchArgs {
    pub items: Vec<WatchItem>,
}

/// GitLab 的回應是「不存在」(404)：項目已刪除或 bot 看不到
fn not_found(e: &str) -> bool {
    e.contains("HTTP 404")
}

/// GitLab 的回應是「沒有權限」(403)，例如專案關閉了 Issue
fn forbidden(e: &str) -> bool {
    e.contains("HTTP 403")
}

/// 目前 HEAD 的 pipeline。剛 push 而新的還沒建立時，GitLab 仍給舊 commit 的：不算。
/// merged results pipeline 跑的是合併後的 commit，本來就與 HEAD 不同
fn head_run(mr: &Value, iid: u64) -> Option<&Value> {
    let p = mr.get("head_pipeline").filter(|p| p.is_object())?;
    let merged = p.get("ref").and_then(Value::as_str) == Some(&format!("refs/merge-requests/{iid}/merge"));
    (merged || (p.get("sha").is_some() && p.get("sha") == mr.get("sha"))).then_some(p)
}

/// 追蹤的項目目前的狀態：每個 (專案, 類型) 以清單 (`iids[]`) 一次查最多 100 項，開啟中的 MR 另查 pipeline。
/// 不存在、移出範圍或變成機密的標 `gone`。讀清單或項目回 403、清單回 404 (功能關閉、權限收回) 時不回傳那個專案的
/// 這一類項目，其他專案照常；GitLab 的其他錯誤整個失敗 (都不誤標 gone)
pub async fn watch(gl: &GitLab, cfg: &Init, a: WebWatchArgs) -> Result<Value, String> {
    if a.items.is_empty() || a.items.len() > MAX_WATCH {
        return Err(format!("items must be 1 to {MAX_WATCH}"));
    }
    let mut groups: std::collections::BTreeMap<(u64, &'static str), Vec<u64>> = Default::default();
    for it in &a.items {
        let k = kind(&it.kind)?;
        if !id_ok(it.project_id) || !id_ok(it.iid) {
            return Err("invalid project or iid".into());
        }
        let list = groups.entry((it.project_id, kind_name(k))).or_default();
        if !list.contains(&it.iid) {
            list.push(it.iid);
        }
    }
    let mut out = Vec::new();
    // 專案 id → 範圍內時的路徑
    let mut scoped: std::collections::HashMap<u64, Option<String>> = Default::default();
    'groups: for ((pid, kn), iids) in groups {
        let k = kind(kn)?;
        let path = match scoped.get(&pid) {
            Some(b) => b.clone(),
            None => {
                let b = match gl.project(pid).await {
                    Ok(p) if p.id == pid && cfg.scope.contains(p.id, &p.path_with_namespace) => {
                        Some(clean(&p.path_with_namespace, 255, true))
                    }
                    Ok(_) => None,
                    Err(e) if not_found(&e) => None,
                    Err(e) if forbidden(&e) => {
                        eprintln!("oberon: web_watch: {e}");
                        continue 'groups;
                    }
                    Err(e) => return Err(e),
                };
                scoped.insert(pid, b.clone());
                b
            }
        };
        let mut found: std::collections::HashMap<u64, Value> = Default::default();
        if path.is_some() {
            for chunk in iids.chunks(100) {
                let q: Vec<String> = chunk.iter().map(|i| format!("iids[]={i}")).collect();
                let path = format!("/projects/{pid}/{}?{}&state=all&per_page=100", k.api(), q.join("&"));
                let raw = match gl.web_get(&path).await {
                    Ok(raw) => raw,
                    Err(e) if forbidden(&e) || not_found(&e) => {
                        eprintln!("oberon: web_watch: {e}");
                        continue 'groups;
                    }
                    Err(e) => return Err(e),
                };
                for v in raw.as_array().cloned().unwrap_or_default() {
                    if let Some(i) = v.get("iid").and_then(Value::as_u64)
                        && chunk.contains(&i)
                    {
                        found.insert(i, v);
                    }
                }
            }
        }
        for iid in iids {
            let gone = json!({"kind": kn, "project_id": pid, "iid": iid, "gone": true});
            let Some(v) = found.get(&iid) else {
                out.push(gone);
                continue;
            };
            if k == Kind::Issue && v.get("confidential").and_then(Value::as_bool) != Some(false) {
                out.push(gone);
                continue;
            }
            let state = s(v, "state", 32);
            let mut r = json!({
                "kind": kn, "project_id": pid, "iid": iid, "gone": false,
                "path": path.clone().unwrap_or_default(),
                "title": s(v, "title", 255),
                "state": state,
                "updated_at": s(v, "updated_at", 40),
                "user_notes_count": v.get("user_notes_count").and_then(Value::as_u64).unwrap_or(0),
                "web_url": url(v, "web_url", cfg),
            });
            if k == Kind::Mr {
                r["sha"] = json!(sha(v.get("sha")));
                r["pipeline"] = Value::Null;
                r["pipeline_id"] = Value::Null;
                r["pipeline_finished_at"] = Value::Null;
                if state == "opened" {
                    match gl.web_get(&format!("/projects/{pid}/merge_requests/{iid}")).await {
                        Ok(mr) => {
                            r["sha"] = json!(sha(mr.get("sha")));
                            r["pipeline"] = json!(
                                mr.get("head_pipeline")
                                    .filter(|p| p.is_object())
                                    .map(|p| s(p, "status", 32))
                            );
                            if let Some(p) = head_run(&mr, iid) {
                                r["pipeline_id"] = json!(p.get("id").and_then(Value::as_u64));
                                r["pipeline_finished_at"] = json!(s(p, "finished_at", 40));
                            }
                        }
                        Err(e) if not_found(&e) => r = gone,
                        Err(e) if forbidden(&e) => {
                            eprintln!("oberon: web_watch: {e}");
                            continue;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            out.push(r);
        }
    }
    Ok(json!({"items": out}))
}

// ---------------------------------------------------------------- web_update

/// `web_update` 的操作與參數 (欄位以外的一律拒絕)
#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Comment {
        body: String,
        #[serde(default)]
        discussion_id: Option<String>,
        #[serde(default)]
        internal: bool,
    },
    Resolve {
        discussion_id: String,
        resolved: bool,
    },
    Labels {
        #[serde(default)]
        add: Vec<String>,
        #[serde(default)]
        remove: Vec<String>,
    },
    Reviewers {
        #[serde(default)]
        add: Vec<String>,
        #[serde(default)]
        remove: Vec<String>,
    },
    Assignees {
        #[serde(default)]
        add: Vec<String>,
        #[serde(default)]
        remove: Vec<String>,
    },
    Milestone {
        milestone_id: Option<u64>,
    },
    Edit {
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        description: Option<String>,
        updated_at: String,
    },
    Draft {
        draft: bool,
    },
    Approve {
        sha: String,
    },
    Unapprove {
        sha: String,
    },
    Merge {
        sha: String,
        #[serde(default)]
        squash: bool,
    },
    RetryPipeline {
        pipeline_id: u64,
    },
    State {
        state: String,
    },
    DeleteNote {
        note_id: u64,
    },
    DueDate {
        due_date: Option<String>,
    },
    Confidential {
        confidential: bool,
    },
    CreateMr {
        branch: String,
        title: String,
    },
}

impl Action {
    /// 只有 MR 的操作
    fn mr_only(&self) -> bool {
        matches!(
            self,
            Self::Resolve { .. }
                | Self::Reviewers { .. }
                | Self::Draft { .. }
                | Self::Approve { .. }
                | Self::Unapprove { .. }
                | Self::Merge { .. }
                | Self::RetryPipeline { .. }
        )
    }

    /// 只有 Issue 的操作
    fn issue_only(&self) -> bool {
        matches!(
            self,
            Self::DueDate { .. } | Self::Confidential { .. } | Self::CreateMr { .. }
        )
    }
}

/// `web_update` 的參數：`kind`、`project_id`、`iid` 與 [`Action`] 在同一層
pub struct WebUpdateArgs {
    pub kind: Kind,
    pub project_id: u64,
    pub iid: u64,
    pub action: Action,
}

impl WebUpdateArgs {
    pub fn parse(v: Value) -> Result<Self, String> {
        let Value::Object(mut m) = v else {
            return Err("invalid arguments".into());
        };
        let mut take_u64 = |k: &str| m.remove(k).and_then(|v| v.as_u64()).filter(|n| id_ok(*n));
        let project_id = take_u64("project_id").ok_or("invalid project_id")?;
        let iid = take_u64("iid").ok_or("invalid iid")?;
        let k = match m.remove("kind") {
            Some(Value::String(s)) => kind(&s)?,
            _ => return Err("kind must be mr or issue".into()),
        };
        let action: Action = serde_json::from_value(Value::Object(m)).map_err(|e| format!("invalid arguments: {e}"))?;
        if (k == Kind::Issue && action.mr_only()) || (k == Kind::Mr && action.issue_only()) {
            return Err(format!("this action is not available for {}", kind_name(k)));
        }
        Ok(Self {
            kind: k,
            project_id,
            iid,
            action,
        })
    }
}

/// 多行文字的檢查 (core 已清洗)：1..=上限 bytes (`allow_empty` 時可為空)，沒有換行與 tab 以外的控制字元
fn text_ok(s: &str, allow_empty: bool) -> bool {
    (allow_empty || !s.trim().is_empty()) && s.len() <= crate::MAX_COMMENT && !s.chars().any(crate::is_unsafe)
}

fn people_ok(add: &[String], remove: &[String]) -> Result<(), String> {
    let n = add.len() + remove.len();
    if !(1..=MAX_PEOPLE).contains(&n) || !add.iter().chain(remove).all(|u| valid_username(u)) {
        return Err(format!("add and remove: 1 to {MAX_PEOPLE} GitLab usernames"));
    }
    Ok(())
}

/// 目前的人 (id) 扣掉 `remove`、加上 `add`
async fn people(gl: &GitLab, current: Option<&Value>, add: &[String], remove: &[String]) -> Result<Vec<u64>, String> {
    let mut ids: Vec<u64> = current
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter(|u| {
                    let name = u.get("username").and_then(Value::as_str).unwrap_or_default();
                    !remove.iter().any(|r| r.eq_ignore_ascii_case(name))
                })
                .filter_map(|u| u.get("id").and_then(Value::as_u64))
                .collect()
        })
        .unwrap_or_default();
    for u in add {
        let id = gl.user_id(u).await?;
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// `YYYY-MM-DD`，月與日在範圍內
fn date_ok(d: &str) -> bool {
    let b = d.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let num = |r: std::ops::Range<usize>| {
        d.get(r)
            .filter(|x| x.bytes().all(|c| c.is_ascii_digit()))
            .and_then(|x| x.parse::<u32>().ok())
    };
    match (num(0..4), num(5..7), num(8..10)) {
        (Some(y), Some(m), Some(day)) if (1..=12).contains(&m) && day >= 1 => {
            let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
            let max = match m {
                2 if leap => 29,
                2 => 28,
                4 | 6 | 9 | 11 => 30,
                _ => 31,
            };
            day <= max
        }
        _ => false,
    }
}

/// 標題去掉 Draft 前綴 (`Draft:`、`[Draft]`、`(Draft)`，不分大小寫)
fn undraft(title: &str) -> &str {
    let t = title.trim_start();
    for p in ["draft:", "[draft]", "(draft)"] {
        // `get`：中文等標題的第 `p.len()` 個 byte 可能不是字元邊界
        if t.get(..p.len()).is_some_and(|h| h.eq_ignore_ascii_case(p)) {
            return t[p.len()..].trim_start();
        }
    }
    t
}

fn put_path(k: Kind, project: u64, iid: u64) -> String {
    format!("/projects/{project}/{}/{iid}", k.api())
}

/// 錯誤訊息截到 [`MAX_ERROR`] 字元
fn short(e: String) -> String {
    clean(&e, MAX_ERROR, true)
}

pub async fn update(gl: &GitLab, cfg: &Init, a: WebUpdateArgs) -> Result<Value, String> {
    run_update(gl, cfg, a).await.map_err(short)
}

async fn run_update(gl: &GitLab, cfg: &Init, a: WebUpdateArgs) -> Result<Value, String> {
    let (k, project, iid) = (a.kind, a.project_id, a.iid);
    let v = target(gl, cfg, k, project, iid).await?;
    let mr_sha = || sha(v.get("sha"));
    match a.action {
        Action::Comment {
            body,
            discussion_id,
            internal,
        } => {
            if !text_ok(&body, false) {
                return Err("invalid body".into());
            }
            let id = match discussion_id {
                Some(d) => {
                    if !valid_discussion_id(&d) || internal {
                        return Err("invalid discussion_id (a reply keeps the thread's visibility)".into());
                    }
                    gl.reply_note(k, project, iid, &d, &body).await?
                }
                None => gl.post_note(k, project, iid, &body, internal).await?,
            };
            Ok(json!({"ok": true, "note_id": id}))
        }
        Action::Resolve {
            discussion_id,
            resolved,
        } => {
            gl.resolve_discussion(project, iid, &discussion_id, resolved).await?;
            Ok(json!({"ok": true}))
        }
        Action::Labels { add, remove } => {
            if add.is_empty() && remove.is_empty() {
                return Err("nothing to update".into());
            }
            crate::control::check_labels(&add, &remove)?;
            // GitLab 遇到不存在的 label 會自動建立：只接受已有的
            for l in &add {
                if !gl.label_exists(project, l).await? {
                    return Err(format!("label {:?} does not exist in the project", clean(l, 255, true)));
                }
            }
            let mut body = json!({});
            if !add.is_empty() {
                body["add_labels"] = json!(add.join(","));
            }
            if !remove.is_empty() {
                body["remove_labels"] = json!(remove.join(","));
            }
            gl.web_write(Method::PUT, &put_path(k, project, iid), Some(body))
                .await?;
            Ok(json!({"ok": true}))
        }
        Action::Reviewers { add, remove } => {
            people_ok(&add, &remove)?;
            let ids = people(gl, v.get("reviewers"), &add, &remove).await?;
            gl.set_reviewers(project, iid, &ids).await?;
            Ok(json!({"ok": true}))
        }
        Action::Assignees { add, remove } => {
            people_ok(&add, &remove)?;
            let ids = people(gl, v.get("assignees"), &add, &remove).await?;
            gl.set_assignees(k, project, iid, &ids).await?;
            Ok(json!({"ok": true}))
        }
        Action::Milestone { milestone_id } => {
            if milestone_id.is_some_and(|m| !id_ok(m)) {
                return Err("invalid milestone_id".into());
            }
            // GitLab：0 為移除
            gl.web_write(
                Method::PUT,
                &put_path(k, project, iid),
                Some(json!({"milestone_id": milestone_id.unwrap_or(0)})),
            )
            .await?;
            Ok(json!({"ok": true}))
        }
        Action::Edit {
            title,
            description,
            updated_at,
        } => {
            if title.is_none() && description.is_none() {
                return Err("give title or description".into());
            }
            let mut body = json!({});
            if let Some(t) = &title {
                let c = clean(t, 255, true);
                if c.trim().is_empty() || c != *t {
                    return Err("invalid title".into());
                }
                body["title"] = json!(t);
            }
            if let Some(d) = &description {
                if !text_ok(d, true) {
                    return Err("invalid description".into());
                }
                body["description"] = json!(d);
            }
            // 開啟之後 GitLab 上被改過：衝突 (core 回 409)
            if v.get("updated_at").and_then(Value::as_str) != Some(updated_at.as_str()) {
                return Err("conflict: changed on GitLab since it was opened; reload".into());
            }
            gl.web_write(Method::PUT, &put_path(k, project, iid), Some(body))
                .await?;
            Ok(json!({"ok": true}))
        }
        Action::Draft { draft } => {
            let title = v.get("title").and_then(Value::as_str).unwrap_or_default();
            let bare = undraft(title);
            if bare.is_empty() {
                return Err("the title is empty".into());
            }
            let next = if draft {
                format!("Draft: {bare}")
            } else {
                bare.to_string()
            };
            if next.chars().count() > 255 {
                return Err("the title with \"Draft: \" is longer than 255 characters; shorten the title first".into());
            }
            gl.web_write(Method::PUT, &put_path(k, project, iid), Some(json!({"title": next})))
                .await?;
            Ok(json!({"ok": true}))
        }
        Action::Approve { sha: want } => {
            head_is(mr_sha(), &want)?;
            gl.approval(project, iid, true, Some(&want)).await?;
            Ok(json!({"ok": true}))
        }
        Action::Unapprove { sha: want } => {
            head_is(mr_sha(), &want)?;
            gl.approval(project, iid, false, None).await?;
            Ok(json!({"ok": true}))
        }
        Action::Merge { sha: want, squash } => {
            merge(gl, &v, project, iid, &want, squash).await?;
            Ok(json!({"ok": true}))
        }
        Action::RetryPipeline { pipeline_id } => {
            if !id_ok(pipeline_id) {
                return Err("invalid pipeline_id".into());
            }
            // 只限這個 MR 的 pipeline
            let list = gl
                .web_get(&format!(
                    "/projects/{project}/merge_requests/{iid}/pipelines?per_page=100"
                ))
                .await?;
            let ours = list.as_array().and_then(|a| {
                a.iter()
                    .find(|p| p.get("id").and_then(Value::as_u64) == Some(pipeline_id))
            });
            let Some(ours) = ours else {
                return Err("the pipeline does not belong to this merge request".into());
            };
            if elsewhere(ours, project) {
                return Err("the pipeline runs in the fork; retry it there on GitLab".into());
            }
            gl.web_write(
                Method::POST,
                &format!("/projects/{project}/pipelines/{pipeline_id}/retry"),
                None,
            )
            .await?;
            Ok(json!({"ok": true}))
        }
        Action::State { state } => {
            if !matches!(state.as_str(), "close" | "reopen") {
                return Err("state must be close or reopen".into());
            }
            gl.web_write(
                Method::PUT,
                &put_path(k, project, iid),
                Some(json!({"state_event": state})),
            )
            .await?;
            Ok(json!({"ok": true}))
        }
        Action::DeleteNote { note_id } => {
            if !id_ok(note_id) {
                return Err("invalid note_id".into());
            }
            let path = format!("/projects/{project}/{}/{iid}/notes/{note_id}", k.api());
            let note = gl.web_get(&path).await?;
            let author = note
                .get("author")
                .and_then(|a| a.get("username"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            if note.get("id").and_then(Value::as_u64) != Some(note_id)
                || note.get("system").and_then(Value::as_bool).unwrap_or(true)
                || !author.eq_ignore_ascii_case(&cfg.bot_username)
            {
                return Err("only the bot's own comments can be deleted".into());
            }
            gl.web_write(Method::DELETE, &path, None).await?;
            Ok(json!({"ok": true}))
        }
        Action::DueDate { due_date } => {
            if due_date.as_deref().is_some_and(|d| !date_ok(d)) {
                return Err("due_date must be YYYY-MM-DD".into());
            }
            gl.web_write(
                Method::PUT,
                &put_path(k, project, iid),
                Some(json!({"due_date": due_date})),
            )
            .await?;
            Ok(json!({"ok": true}))
        }
        Action::Confidential { confidential } => {
            // 只能設為機密 (取消機密會公開內容；之後 uran 也不再列出)
            if !confidential {
                return Err("only confidential: true".into());
            }
            gl.web_write(
                Method::PUT,
                &put_path(k, project, iid),
                Some(json!({"confidential": true})),
            )
            .await?;
            Ok(json!({"ok": true}))
        }
        Action::CreateMr { branch, title } => {
            let p = scoped_project(gl, cfg, project).await?;
            let default = p.default_branch.clone().ok_or("project has no default branch")?;
            if !crate::git::valid_branch(&default) {
                return Err("invalid default branch".into());
            }
            // WebUI 建立的分支仍須在 bot 的前綴內 (之後 agent 可以直接推)
            crate::push::branch_allowed(&branch, &default)?;
            if !crate::push::prefixed(cfg, &branch) {
                return Err("branch must start with the bot's branch prefix".into());
            }
            let t = clean(&title, 255, true);
            if t.trim().is_empty() || t != title {
                return Err("invalid title".into());
            }
            if gl.branch_head_opt(project, &branch).await?.is_some() {
                return Err(format!("branch {branch} already exists"));
            }
            gl.web_write(
                Method::POST,
                &format!(
                    "/projects/{project}/repository/branches?branch={}&ref={}",
                    encode(&branch),
                    encode(&default)
                ),
                None,
            )
            .await?;
            // 分支已建立：失敗時不刪 (逾時時 MR 可能其實已建立)，告訴使用者分支還在
            let created = gl
                .create_mr(project, &branch, &default, &t, &format!("Closes #{iid}"), &[])
                .await
                .map_err(|e| format!("branch {branch} was created, but the merge request was not: {e}; create it on GitLab or use another branch name"))?;
            Ok(json!({"ok": true, "iid": created.iid, "web_url": crate::poll::safe_url(&created.web_url, cfg)}))
        }
    }
}

/// 可以合併：開啟中，而且 GitLab 認定可以 (`detailed_merge_status`)
fn mergeable(v: &Value) -> Result<(), String> {
    if v.get("state").and_then(Value::as_str) != Some("opened") {
        return Err("the merge request is not open".into());
    }
    match v
        .get("detailed_merge_status")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "mergeable" => Ok(()),
        status => Err(format!("not mergeable: {}", clean(status, 64, true))),
    }
}

/// 合併 MR (WebUI 與 agent 共用)；`v` 為剛讀到的 MR，`want` 為使用者看到或核准的 HEAD
async fn merge(gl: &GitLab, v: &Value, project: u64, iid: u64, want: &str, squash: bool) -> Result<(), String> {
    head_is(sha(v.get("sha")), want)?;
    mergeable(v)?;
    // sha 綁定：之後有新的 push 時 GitLab 回 409；刪除來源分支照 MR 的設定
    let merged = gl
        .web_write(
            Method::PUT,
            &format!("/projects/{project}/merge_requests/{iid}/merge"),
            Some(json!({"sha": want, "squash": squash})),
        )
        .await;
    let Err(e) = merged else {
        return Ok(());
    };
    // 可能已經 merge，只是回應遺失 (502 後重試得到 405)：重讀確認是這個 HEAD
    if let Ok(now) = gl.web_get(&put_path(Kind::Mr, project, iid)).await
        && now.get("iid").and_then(Value::as_u64) == Some(iid)
        && now.get("state").and_then(Value::as_str) == Some("merged")
        && sha(now.get("sha")).as_deref() == Some(want)
    {
        return Ok(());
    }
    Err(if e.contains("HTTP 409") {
        format!("new commits were pushed; reload ({e})")
    } else {
        e
    })
}

/// 讀 agent 要合併的 MR
async fn merge_target(gl: &GitLab, project: u64, iid: u64) -> Result<Value, String> {
    let v = gl.web_get(&put_path(Kind::Mr, project, iid)).await?;
    if v.get("iid").and_then(Value::as_u64) != Some(iid) {
        return Err("merge request was not found".into());
    }
    Ok(v)
}

/// 計算未解決討論最多讀的頁數 (每頁 100 串)
const MERGE_DISCUSSION_PAGES: u32 = 5;

/// 未解決的討論串數；頁數用完還有時第二個值為 `true` (實際更多)
async fn unresolved(gl: &GitLab, project: u64, iid: u64) -> Result<(usize, bool), String> {
    let mut n = 0;
    for page in 1..=MERGE_DISCUSSION_PAGES {
        let raw = gl
            .web_get(&format!(
                "/projects/{project}/merge_requests/{iid}/discussions?per_page=100&page={page}"
            ))
            .await?;
        let list = raw.as_array().ok_or("invalid discussions")?;
        let is = |x: &Value, k: &str| x.get(k).and_then(Value::as_bool) == Some(true);
        n += list
            .iter()
            .filter(|d| {
                d.get("notes")
                    .and_then(Value::as_array)
                    .is_some_and(|l| l.iter().any(|x| is(x, "resolvable") && !is(x, "resolved")))
            })
            .count();
        if list.len() < 100 {
            return Ok((n, false));
        }
    }
    Ok((n, true))
}

/// agent 要合併的 MR 的現況 (`merge_check`)：不能合併時為錯誤，不必打擾使用者
pub async fn merge_facts(gl: &GitLab, project: u64, iid: u64) -> Result<Value, String> {
    let v = merge_target(gl, project, iid).await?;
    mergeable(&v)?;
    let head = sha(v.get("sha")).ok_or("merge request has no valid sha")?;
    let approvals = gl
        .web_get(&format!("/projects/{project}/merge_requests/{iid}/approvals"))
        .await?;
    let (open, more) = unresolved(gl, project, iid).await?;
    let flag = |k: &str| v.get(k).and_then(Value::as_bool) == Some(true);
    Ok(json!({
        "title": s(&v, "title", 255),
        "source_branch": s(&v, "source_branch", 255),
        "target_branch": s(&v, "target_branch", 255),
        "sha": head,
        // 沒有 pipeline 時為 null
        "pipeline": v.get("head_pipeline").filter(|p| p.is_object()).map(|p| s(p, "status", 32)),
        "unresolved": open,
        "unresolved_more": more,
        "approved": approvals.get("approved_by").and_then(Value::as_array).map_or(0, Vec::len),
        "approvals_left": approvals.get("approvals_left").and_then(Value::as_u64).unwrap_or(0),
        "squash": flag("squash_on_merge"),
        "remove_source_branch": flag("force_remove_source_branch"),
    }))
}

/// agent 的合併：HEAD 與目標分支都要和使用者核准時相同
pub async fn merge_for_agent(
    gl: &GitLab,
    project: u64,
    iid: u64,
    want: &str,
    target: &str,
    squash: bool,
) -> Result<(), String> {
    let v = merge_target(gl, project, iid).await?;
    if target.is_empty() || v.get("target_branch").and_then(Value::as_str) != Some(target) {
        return Err("the target branch changed since the request".into());
    }
    merge(gl, &v, project, iid, want, squash).await
}

/// approve、unapprove、merge 綁定畫面上的 HEAD：格式正確且等於 GitLab 目前的 HEAD
fn head_is(current: Option<String>, want: &str) -> Result<(), String> {
    if !crate::git::valid_sha(want) {
        return Err("sha must be 40 lowercase hex characters".into());
    }
    if current.as_deref() != Some(want) {
        return Err("new commits were pushed; reload".into());
    }
    Ok(())
}

/// 控制通道的分派
pub async fn dispatch(gl: &GitLab, cfg: &Init, op: &str, args: Value) -> Result<Value, String> {
    let parse = |e: serde_json::Error| format!("invalid arguments: {e}");
    match op {
        "web_list" => list(gl, cfg, serde_json::from_value(args).map_err(parse)?).await,
        "web_item" => item(gl, cfg, serde_json::from_value(args).map_err(parse)?).await,
        "web_milestones" => milestones(gl, cfg, serde_json::from_value(args).map_err(parse)?).await,
        "web_mine" => {
            mine(
                gl,
                cfg,
                serde_json::from_value(args).map_err(parse)?,
                crate::time::now_ms(),
            )
            .await
        }
        "web_watch" => watch(gl, cfg, serde_json::from_value(args).map_err(parse)?).await,
        "web_update" => update(gl, cfg, WebUpdateArgs::parse(args)?).await,
        _ => Err("unknown op".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Init {
        serde_json::from_value(json!({
            "url": "https://gitlab.example.com", "token": "t", "trusted_users": [], "bot_username": "bot",
            "branch_prefix": "uran/", "scope": {"project_ids": [7], "project_paths": [], "groups": ["team"],
                "exclude_project_ids": [], "exclude_project_paths": ["team/secret"], "exclude_groups": []},
            "allow": {"review_mr": false, "process_issue": false, "comment": false, "issue_update": false,
                "clone": false, "push": false, "create_mr": false, "approve": false, "mr_update": false},
            "mr": {"allow_untrusted_creators": false, "label": ""},
            "issue": {"allow_untrusted_creators": false, "label": ""},
            "keep_repo_claude": [], "poll_secs": 60, "since": "2026-01-01T00:00:00Z",
            "internal_notes": true, "state_labels": true, "force_push_branches": []
        }))
        .unwrap()
    }

    /// 清單的一筆：範圍外、排除、路徑不合法、機密 (含欄位缺少) 的略過；網址只留設定的 GitLab；文字清除控制字元
    #[test]
    fn rows_keep_scope_and_drop_confidential() {
        let c = cfg();
        let mr = |pid: u64, full: &str| {
            json!({"project_id": pid, "iid": 3, "references": {"full": full}, "title": "t\u{1b}[2J\u{202e}",
                   "author": {"username": "alice"}, "web_url": "https://evil.example/x", "sha": "a".repeat(40)})
        };
        let r = row(Kind::Mr, &mr(8, "team/app!3"), &c).unwrap();
        assert_eq!(
            (r["path"].as_str(), r["title"].as_str(), r["web_url"].as_str()),
            (Some("team/app"), Some("t[2J"), Some(""))
        );
        assert_eq!(r["sha"], "a".repeat(40));
        assert!(row(Kind::Mr, &mr(7, "other/x!3"), &c).is_some(), "project id in scope");
        for bad in [
            mr(9, "team/secret!3"),
            mr(10, "teamx/app!3"),
            mr(8, "team/../x!3"),
            mr(8, "team!3"),
            mr(0, "team/app!3"),
            json!({"project_id": 8, "iid": 3}),
        ] {
            assert!(row(Kind::Mr, &bad, &c).is_none(), "{bad}");
        }
        let issue = |conf: Value| json!({"project_id": 8, "iid": 4, "references": {"full": "team/app#4"}, "confidential": conf});
        assert!(row(Kind::Issue, &issue(json!(false)), &c).is_some());
        assert!(row(Kind::Issue, &issue(json!(true)), &c).is_none());
        assert!(row(Kind::Issue, &issue(Value::Null), &c).is_none());
        assert!(row(Kind::Issue, &issue(json!("false")), &c).is_none());
    }

    /// 清單的路徑：專案、唯一的專案或群組 (編碼)、其他時 bot 看得到的全部
    #[test]
    fn list_paths() {
        let mut c = cfg();
        c.scope.project_ids = vec![7, 8];
        c.scope.project_paths.clear();
        c.scope.groups.clear();
        assert_eq!(list_path(Kind::Mr, Some(7), &c), "/projects/7/merge_requests?");
        assert_eq!(list_path(Kind::Issue, None, &c), "/issues?scope=all&");
        c.scope.project_ids = vec![7];
        assert_eq!(list_path(Kind::Issue, None, &c), "/projects/7/issues?");
        c.scope.project_ids.clear();
        c.scope.project_paths = vec!["team/a b".into()];
        assert_eq!(list_path(Kind::Mr, None, &c), "/projects/team%2Fa%20b/merge_requests?");
        c.scope.project_paths.clear();
        c.scope.groups = vec!["team/sub group".into()];
        assert_eq!(
            list_path(Kind::Mr, None, &c),
            "/groups/team%2Fsub%20group/merge_requests?"
        );
        // 群組與專案都有：全部再過濾
        c.scope.project_ids = vec![7];
        assert_eq!(list_path(Kind::Mr, None, &c), "/merge_requests?scope=all&");
    }

    /// web_update 的參數：未知欄位、型別不符、不屬於這種類型的操作、0 或超過 2^53−1 的 id 一律拒絕
    #[test]
    fn update_args_are_strict() {
        let ok = |v: Value| WebUpdateArgs::parse(v).unwrap();
        let a = ok(
            json!({"kind": "mr", "project_id": 7, "iid": 3, "action": "merge", "sha": "a".repeat(40), "squash": true}),
        );
        assert!(matches!(a.action, Action::Merge { squash: true, .. }));
        ok(json!({"kind": "issue", "project_id": 7, "iid": 3, "action": "milestone", "milestone_id": null}));
        ok(json!({"kind": "issue", "project_id": 7, "iid": 3, "action": "comment", "body": "hi", "internal": true}));
        for bad in [
            json!({"kind": "mr", "project_id": 7, "iid": 3, "action": "merge", "sha": "a".repeat(40), "should_remove_source_branch": true}),
            json!({"kind": "mr", "project_id": 7, "iid": 3, "action": "push"}),
            json!({"kind": "mr", "project_id": 7, "iid": 3, "action": "Merge", "sha": "a".repeat(40)}),
            json!({"kind": "MR", "project_id": 7, "iid": 3, "action": "draft", "draft": true}),
            json!({"kind": "issue", "project_id": 7, "iid": 3, "action": "merge", "sha": "a".repeat(40)}),
            json!({"kind": "issue", "project_id": 7, "iid": 3, "action": "approve", "sha": "a".repeat(40)}),
            json!({"kind": "mr", "project_id": 7, "iid": 3, "action": "confidential", "confidential": true}),
            json!({"kind": "mr", "project_id": 7, "iid": 3, "action": "create_mr", "branch": "uran/x", "title": "t"}),
            json!({"kind": "mr", "project_id": 0, "iid": 3, "action": "draft", "draft": true}),
            json!({"kind": "mr", "project_id": 1u64 << 53, "iid": 3, "action": "draft", "draft": true}),
            json!({"kind": "mr", "project_id": "7", "iid": 3, "action": "draft", "draft": true}),
            json!({"kind": "mr", "project_id": 7, "iid": -3, "action": "draft", "draft": true}),
            json!({"kind": "mr", "project_id": 7, "iid": 3, "action": "draft", "draft": "true"}),
            json!({"kind": "mr", "project_id": 7, "iid": 3, "action": "resolve", "discussion_id": "a"}),
            json!(["mr"]),
        ] {
            assert!(WebUpdateArgs::parse(bad.clone()).is_err(), "{bad}");
        }
    }

    /// HEAD 綁定：格式不合 (大寫、長度、空白) 或與 GitLab 目前的不同都拒絕
    #[test]
    fn heads_are_bound_exactly() {
        let a = "a".repeat(40);
        assert!(head_is(Some(a.clone()), &a).is_ok());
        for (cur, want) in [
            (Some(a.clone()), "A".repeat(40)),
            (Some(a.clone()), "a".repeat(39)),
            (Some(a.clone()), format!("{a} ")),
            (Some("b".repeat(40)), a.clone()),
            (None, a.clone()),
        ] {
            assert!(head_is(cur.clone(), &want).is_err(), "{cur:?} {want}");
        }
    }

    #[test]
    fn dates_and_drafts() {
        for ok in ["2026-12-11", "2024-02-29", "2000-02-29", "2026-01-31"] {
            assert!(date_ok(ok), "{ok}");
        }
        for bad in [
            "2026-2-1",
            "2026-13-01",
            "2026-00-10",
            "2026-04-31",
            "2023-02-29",
            "1900-02-29",
            "2026-12-11T00",
            "２０２６-12-11",
            "+026-12-11",
        ] {
            assert!(!date_ok(bad), "{bad}");
        }
        assert_eq!(undraft("Draft: Fix"), "Fix");
        assert_eq!(undraft("  [DRAFT] Fix"), "Fix");
        assert_eq!(undraft("(draft)Fix"), "Fix");
        assert_eq!(undraft("Drafting the plan"), "Drafting the plan");
        assert_eq!(undraft("Fix"), "Fix");
        // 前綴的長度落在多位元組字元中間、比前綴短
        for t in ["修正登入", "🎉🎉 Fix", "a修正登入", "修", ""] {
            assert_eq!(undraft(t), t);
        }
        assert_eq!(undraft("[Draft] 修正登入"), "修正登入");
    }

    /// 多行文字：空白、太長、bidi 與控制字元拒絕；換行與 tab 可以
    #[test]
    fn texts() {
        assert!(text_ok("a\n\tb", false));
        assert!(text_ok("", true));
        assert!(!text_ok("  \n", false));
        assert!(!text_ok("a\u{202e}b", false));
        assert!(!text_ok("a\u{7}b", false));
        assert!(!text_ok(&"x".repeat(crate::MAX_COMMENT + 1), false));
    }
}
