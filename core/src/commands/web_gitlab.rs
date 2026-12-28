//! WebUI 的 GitLab 頁 (`docs/web/gitlab.md`)：`gitlab.list`、`gitlab.item`、`gitlab.milestones`、`gitlab.mine`、`gitlab.watch_list`、
//! `gitlab.update`、`gitlab.watch`、`gitlab.seen`。
//!
//! 一律經 daemon 的 oberon 連線，以 bot 的身分讀寫。core 在 oberon 之外再檢查一次：
//! - 範圍：每一列與詳細的專案 (id 與 oberon 回報的路徑) 要在 `gitlab` 的範圍內，扣掉 `gitlab.exclude`
//! - 內容：所有字串遮蔽秘密、隱藏字元換成 `�`；作者不在信任名單的標 `untrusted`
//! - 寫入：留言與描述照 agent 的規則清洗；已設定的秘密一律拒絕，key 形狀要使用者確認 ([`check_keys`])；`create_mr` 的分支要以 `gitlab.branch_prefix` 開頭；
//!   送出前寫稽核 (`gitlab_web`)，寫不進去就不送
//!
//! 清單與詳細快取 [`CACHE_MS`] (merge 狀態未定的概要較短)，寫入後整個清除。追蹤的輪詢見 [`poll`] (daemon 每 [`POLL_EVERY`] 一次)。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use uran_web_proto::Username;
use uran_web_proto::gitlab::{
    Action, GitLabItem, GitLabList, GitLabMilestones, GitLabMine, GitLabRef, GitLabUpdate, GitLabWatch, Kind, Section,
};

use super::Context;
use super::oberon::Oberon;
use super::web::{Masker, OpResult, approval_view, audit_first, internal, task_view};
use super::web_review::{KeyCheck, check_keys};
use crate::config::GitlabConfig as GitLabConfig;
use crate::sanitize::{self, Policy};
use crate::tasks::Store;
use crate::tasks::gitlab_watch::{Added, Item, news, state_of};

/// 清單與詳細的快取時間
pub const CACHE_MS: u128 = 15_000;
/// GitLab 還在計算能不能 merge 的概要：前端每幾秒重讀，快取要比它短
const PENDING_CACHE_MS: u128 = 2_000;
/// 快取的項目上限 (超過時整個清除)
const CACHE_MAX: usize = 200;
/// 追蹤的輪詢間隔
pub const POLL_EVERY: Duration = Duration::from_secs(120);
/// oberon 的讀寫逾時 (GitLab 的 API 呼叫，merge 也在這之內)
const TIMEOUT: Duration = Duration::from_secs(60);
/// `gitlab.update` 的三次查詢與寫入合計的上限：titania 等寫入類 90 秒，回覆要在這之前 (否則寫入已生效卻顯示逾時，
/// 使用者重送就重複留言)
const UPDATE_WITHIN: Duration = Duration::from_secs(80);
const _: () = assert!(UPDATE_WITHIN.as_secs() < 90);
/// 其中寫入前查詢的上限
const CHECK_WITHIN: Duration = Duration::from_secs(25);

#[derive(Default)]
struct CacheState {
    entries: HashMap<String, (Instant, Value)>,
    /// 每次清除加一：清除之前開始的讀取不放進快取 (結果可能是寫入前的)
    generation: u64,
}

type Cache = Mutex<CacheState>;

/// 清單一列的 uran 任務：編號、狀態、處理中或指定的 Agent
fn task_ref(mask: &Masker, t: &crate::tasks::Task) -> Value {
    let agent = t.claimed_by.as_deref().or(t.assignee.as_deref()).map(|a| mask.field(a));
    json!({"id": t.id, "status": t.status.as_str(), "agent": agent})
}

fn cache() -> &'static Cache {
    static C: std::sync::OnceLock<Cache> = std::sync::OnceLock::new();
    C.get_or_init(Default::default)
}

fn clear_cache() {
    clear(cache());
}

fn clear(cache: &Cache) {
    let mut c = cache.lock().unwrap_or_else(|e| e.into_inner());
    c.entries.clear();
    c.generation += 1;
}

/// oberon 的讀取 (同一個 op 與參數 [`CACHE_MS`] 內用快取)
fn cached_call(link: &Oberon, op: &str, args: Value) -> std::result::Result<Value, String> {
    let key = format!("{op} {args}");
    cached(cache(), key, || link.call(op, args, TIMEOUT).map_err(|e| e.0))
}

/// 一筆結果的快取時間 (清單與分頁沒有 merge 狀態)。job 讀取失敗的不快取：按「重試」要真的重讀
fn cache_ms(v: &Value) -> u128 {
    if v.get("jobs_error").is_some() {
        return 0;
    }
    match v.get("detailed_merge_status").and_then(Value::as_str) {
        Some("checking" | "unchecked" | "preparing") => PENDING_CACHE_MS,
        _ => CACHE_MS,
    }
}

fn cached(
    cache: &Cache,
    key: String,
    read: impl FnOnce() -> std::result::Result<Value, String>,
) -> std::result::Result<Value, String> {
    let generation = {
        let c = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, v)) = c.entries.get(&key)
            && at.elapsed().as_millis() < cache_ms(v)
        {
            return Ok(v.clone());
        }
        c.generation
    };
    let v = read()?;
    let mut c = cache.lock().unwrap_or_else(|e| e.into_inner());
    if c.generation == generation {
        if c.entries.len() >= CACHE_MAX {
            c.entries.clear();
        }
        c.entries.insert(key, (Instant::now(), v.clone()));
    }
    Ok(v)
}

/// 詳細 (概要) 的快取中這個項目的狀態
fn cached_state(it: &Item) -> Option<Value> {
    let c = cache().lock().unwrap_or_else(|e| e.into_inner());
    c.entries
        .iter()
        .filter(|(k, (at, _))| k.starts_with("web_item ") && at.elapsed().as_millis() < CACHE_MS)
        .map(|(_, (_, v))| v)
        .find(|v| row_item(v).as_ref() == Some(it) && v.get("user_notes_count").is_some())
        .map(|v| {
            let mut s = state_of(v);
            // 概要沒有 pipeline：不覆蓋保存的
            if let Some(m) = s.as_object_mut() {
                m.remove("pipeline");
            }
            s
        })
}

/// 啟動時與目前存檔的設定中較嚴格的一方 (同 daemon 處理 agent 的請求)：排除專案、縮小範圍、停用立即生效
fn saved_scope(ctx: &Context) -> GitLabConfig {
    ctx.applied().gitlab.current(&ctx.home)
}

/// GitLab 啟用且 oberon 已連線
pub(super) fn link(ctx: &Context) -> std::result::Result<Arc<Oberon>, String> {
    if !saved_scope(ctx).enabled {
        return Err("GitLab is not enabled (gitlab.enabled)".into());
    }
    super::web_review::link()
}

fn item_of(kind: Kind, project: u64, iid: u64) -> Item {
    Item {
        kind: kind.as_str().into(),
        project_id: project,
        iid,
    }
}

/// oberon 的一列中的項目 (欄位不合時 `None`)
fn row_item(v: &Value) -> Option<Item> {
    let kind = v.get("kind")?.as_str()?;
    if !matches!(kind, "mr" | "issue") {
        return None;
    }
    Some(Item {
        kind: kind.into(),
        project_id: v.get("project_id")?.as_u64().filter(|n| *n > 0)?,
        iid: v.get("iid")?.as_u64().filter(|n| *n > 0)?,
    })
}

/// 範圍內：id 與 oberon 回報的路徑 (路徑缺少也算範圍外)
fn in_scope(cfg: &GitLabConfig, v: &Value) -> bool {
    let id = v.get("project_id").and_then(Value::as_u64).unwrap_or(0);
    let path = v.get("path").and_then(Value::as_str).unwrap_or_default();
    id > 0 && cfg.contains(id, path)
}

/// 所有字串遮蔽秘密、隱藏字元換成 `�` (保留換行與 tab：diff、程式碼)；
/// 有 `author` 的物件另標 `untrusted` (作者不在這個類型的信任名單)
fn clean(v: &mut Value, mask: &Masker, cfg: &GitLabConfig, kind: &str) {
    match v {
        Value::String(s) => *s = mask.editable(s),
        Value::Array(a) => a.iter_mut().for_each(|x| clean(x, mask, cfg, kind)),
        Value::Object(m) => {
            if let Some(author) = m.get("author").and_then(Value::as_str) {
                let trusted = !author.is_empty() && cfg.trusted_for(kind, author);
                m.insert("untrusted".into(), json!(!trusted));
            }
            for (_, x) in m.iter_mut() {
                clean(x, mask, cfg, kind);
            }
        }
        _ => {}
    }
}

/// 清單的列：範圍外的去掉；加上 uran 任務的狀態、是否追蹤、(`seen` 時) 上次開啟後的新動態
fn decorate(
    ctx: &Context,
    store: &Store,
    mask: &Masker,
    user: &str,
    rows: &[Value],
    with_news: bool,
) -> std::result::Result<Vec<Value>, String> {
    let cfg = &saved_scope(ctx);
    let rows: Vec<(Item, Value)> = rows
        .iter()
        .filter(|r| in_scope(cfg, r))
        .filter_map(|r| Some((row_item(r)?, r.clone())))
        .collect();
    let items: Vec<Item> = rows.iter().map(|(i, _)| i.clone()).collect();
    let tasks = store.latest_item_tasks(&items).map_err(internal)?;
    let watched = store.watched(user).map_err(internal)?;
    let seen: HashMap<Item, Value> = if with_news {
        store.seen_states(user, &items).map_err(internal)?.into_iter().collect()
    } else {
        HashMap::new()
    };
    Ok(rows
        .into_iter()
        .map(|(it, mut r)| {
            clean(&mut r, mask, cfg, &it.kind);
            r["task"] = tasks.get(&it).map_or(Value::Null, |t| task_ref(mask, t));
            r["watched"] = json!(watched.contains(&it));
            if with_news {
                r["news"] = seen
                    .get(&it)
                    .and_then(|old| news(old, &state_of(&r), None))
                    .unwrap_or(Value::Null);
            }
            r
        })
        .collect())
}

/// `gitlab.list`
pub(super) fn list(
    ctx: &Context,
    link: &Oberon,
    store: &Store,
    mask: &Masker,
    actor: &Username,
    a: &GitLabList,
) -> OpResult {
    let mut args = json!({"kind": a.kind.as_str()});
    if let Some(s) = a.state {
        args["state"] = serde_json::to_value(s).map_err(|e| e.to_string())?;
    }
    if let Some(p) = a.project {
        args["project"] = json!(p.get());
    }
    if let Some(q) = &a.q {
        args["search"] = json!(q.as_str());
    }
    if let Some(l) = &a.labels {
        args["labels"] = json!(l.iter().map(|l| l.as_str()).collect::<Vec<_>>());
    }
    if let Some(u) = &a.author {
        args["author"] = json!(u.as_str());
    }
    if let Some(u) = &a.assignee {
        args["assignee"] = json!(u.as_str());
    }
    if let Some(u) = &a.reviewer {
        args["reviewer"] = json!(u.as_str());
    }
    if let Some(m) = &a.milestone {
        args["milestone"] = json!(m.as_str());
    }
    if let Some(d) = a.draft {
        args["draft"] = json!(d);
    }
    if let Some(b) = &a.target {
        args["target"] = json!(b.as_str());
    }
    if let Some(u) = a.updated {
        args["updated"] = serde_json::to_value(u).map_err(|e| e.to_string())?;
    }
    if let Some(s) = a.sort {
        args["sort"] = serde_json::to_value(s).map_err(|e| e.to_string())?;
    }
    if let Some(p) = a.page {
        args["page"] = json!(p.get());
    }
    let v = cached_call(link, "web_list", args).map_err(|e| mask.field(&e))?;
    let rows = v.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok(json!({
        "items": decorate(ctx, store, mask, actor.as_str(), &rows, false)?,
        "page": v.get("page").cloned().unwrap_or(json!(1)),
        "next_page": v.get("next_page").cloned().unwrap_or(Value::Null),
    }))
}

/// `gitlab.item`：`uran` 分頁由 core (這個項目的任務、等待中的核准與開它或接手的對話)，其餘經 oberon
pub(super) fn item(ctx: &Context, link: &Oberon, store: &Store, mask: &Masker, a: &GitLabItem) -> OpResult {
    let cfg = &saved_scope(ctx);
    let it = item_of(a.kind, a.project.get(), a.iid.get());
    if a.section == Section::Uran {
        // 範圍以 oberon 的概要確認 (快取)：範圍外的項目不回任務
        let head = cached_call(
            link,
            "web_item",
            json!({"kind": it.kind, "project_id": it.project_id, "iid": it.iid, "section": "overview"}),
        )
        .map_err(|e| mask.field(&e))?;
        if !in_scope(cfg, &head) {
            return Err("the project is not in the gitlab scope".into());
        }
        let tasks = store.item_tasks(&it).map_err(internal)?;
        let ids: Vec<i64> = tasks.iter().map(|t| t.id).collect();
        let mut approvals = store.pending_approvals_of(&ids).map_err(internal)?;
        approvals.retain(|a| !super::with_parent::holds_approval(a.id));
        let chats = if it.kind == "mr" {
            store.mr_chats(&it, &ids).map_err(internal)?
        } else {
            Vec::new()
        };
        return Ok(json!({
            "chats": chats,
            "tasks": tasks.iter().map(|t| task_view(t, None, mask)).collect::<Vec<_>>(),
            "approvals": approvals.iter().map(|a| approval_view(a, mask)).collect::<Vec<_>>(),
        }));
    }
    let mut args = json!({
        "kind": it.kind,
        "project_id": it.project_id,
        "iid": it.iid,
        "section": serde_json::to_value(a.section).map_err(|e| e.to_string())?,
    });
    if let Some(p) = a.page {
        args["page"] = json!(p.get());
    }
    if let Some(q) = &a.q {
        args["search"] = json!(q.as_str());
    }
    let mut v = cached_call(link, "web_item", args).map_err(|e| mask.field(&e))?;
    // 範圍以要求的 id 與 oberon 回報的路徑確認；只有概要帶 project_id (要與要求的相同)
    let path = v.get("path").and_then(Value::as_str).unwrap_or_default();
    let same = a.section != Section::Overview || v.get("project_id").and_then(Value::as_u64) == Some(it.project_id);
    if !same || !cfg.contains(it.project_id, path) {
        return Err("the project is not in the gitlab scope".into());
    }
    clean(&mut v, mask, cfg, &it.kind);
    Ok(v)
}

/// `gitlab.milestones`：專案可用的 milestone。範圍以要求的 id、oberon 回報的 id 與路徑確認
pub(super) fn milestones(ctx: &Context, link: &Oberon, mask: &Masker, a: &GitLabMilestones) -> OpResult {
    let cfg = &saved_scope(ctx);
    let mut args = json!({"project_id": a.project.get()});
    if let Some(q) = &a.q {
        args["search"] = json!(q.as_str());
    }
    let mut v = cached_call(link, "web_milestones", args).map_err(|e| mask.field(&e))?;
    if v.get("project_id").and_then(Value::as_u64) != Some(a.project.get()) || !in_scope(cfg, &v) {
        return Err("the project is not in the gitlab scope".into());
    }
    clean(&mut v, mask, cfg, "");
    Ok(v)
}

/// `gitlab.mine`：列帶上次開啟後的新動態
pub(super) fn mine(
    ctx: &Context,
    link: &Oberon,
    store: &Store,
    mask: &Masker,
    actor: &Username,
    a: &GitLabMine,
) -> OpResult {
    let tab = serde_json::to_value(a.tab).map_err(|e| e.to_string())?;
    let v = cached_call(link, "web_mine", json!({"tab": tab})).map_err(|e| mask.field(&e))?;
    let rows = v.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok(json!({"items": decorate(ctx, store, mask, actor.as_str(), &rows, true)?}))
}

/// `gitlab.watch_list`：追蹤的項目 (有新動態的在前)；GitLab 沒有連線時也回保存的狀態
pub(super) fn watch_list(ctx: &Context, store: &Store, mask: &Masker, actor: &Username) -> OpResult {
    let cfg = &saved_scope(ctx);
    if !cfg.enabled {
        return Err("GitLab is not enabled (gitlab.enabled)".into());
    }
    let list = store.watch_list(actor.as_str()).map_err(internal)?;
    let items: Vec<Item> = list.iter().map(|w| w.item.clone()).collect();
    let tasks = store.latest_item_tasks(&items).map_err(internal)?;
    let out: Vec<Value> = list
        .into_iter()
        // 設定變更後範圍外的不顯示 (下次輪詢時移除)
        .filter(|w| {
            w.state.as_ref().is_none_or(|s| {
                s.get("path").is_none() || cfg.contains(w.item.project_id, s["path"].as_str().unwrap_or_default())
            })
        })
        .map(|w| {
            let mut state = w.state.unwrap_or_else(|| json!({}));
            clean(&mut state, mask, cfg, &w.item.kind);
            json!({
                "kind": w.item.kind,
                "project_id": w.item.project_id,
                "iid": w.item.iid,
                "added_ms": w.added_ms,
                "state": state,
                "news": w.news,
                "news_ms": w.news_ms,
                "task": tasks.get(&w.item).map_or(Value::Null, |t| task_ref(mask, t)),
            })
        })
        .collect();
    Ok(json!({"items": out}))
}

/// 一個項目目前的狀態 (oberon `web_watch`)：不存在、範圍外或機密時 `None`
fn current(
    link: &Oberon,
    cfg: &GitLabConfig,
    it: &Item,
    within: Duration,
) -> std::result::Result<Option<Value>, String> {
    let v = link
        .call(
            "web_watch",
            json!({"items": [{"kind": it.kind, "project_id": it.project_id, "iid": it.iid}]}),
            within,
        )
        .map_err(|e| e.0)?;
    let row = v
        .get("items")
        .and_then(Value::as_array)
        .and_then(|a| a.iter().find(|r| row_item(r).as_ref() == Some(it)))
        .cloned();
    Ok(row.filter(|r| r.get("gone") == Some(&json!(false)) && in_scope(cfg, r)))
}

/// `gitlab.watch`：追蹤 (確認存在且在範圍內，記下目前的狀態)、取消
pub(super) fn watch(
    ctx: &Context,
    link: &Oberon,
    store: &Store,
    mask: &Masker,
    actor: &Username,
    a: &GitLabWatch,
) -> OpResult {
    let it = item_of(a.kind, a.project.get(), a.iid.get());
    let user = actor.as_str();
    if !a.watch {
        audit_first(ctx, "gitlab_web", Some(actor), watch_fields(&it, false))?;
        store.watch_remove(user, &it).map_err(internal)?;
        return Ok(json!({}));
    }
    let state = current(link, &saved_scope(ctx), &it, TIMEOUT)
        .map_err(|e| mask.field(&e))?
        .ok_or("the item does not exist, is not in the gitlab scope or is confidential")?;
    // 滿了的不寫稽核
    if !store.watched(user).map_err(internal)?.contains(&it)
        && store.watch_list(user).map_err(internal)?.len() >= crate::tasks::gitlab_watch::MAX_WATCH
    {
        return Err(full());
    }
    audit_first(ctx, "gitlab_web", Some(actor), watch_fields(&it, true))?;
    match store.watch_add(user, &it, &state_of(&state)).map_err(internal)? {
        Added::Full => Err(full()),
        Added::Added | Added::Already => Ok(json!({})),
    }
}

fn full() -> String {
    format!(
        "you are already watching {} items; remove some first",
        crate::tasks::gitlab_watch::MAX_WATCH
    )
}

fn watch_fields(it: &Item, watch: bool) -> Value {
    json!({"action": "watch", "kind": it.kind, "project_id": it.project_id, "iid": it.iid, "watch": watch})
}

/// `gitlab.seen`：記下開啟 (10 秒內狀態沒變時只記一次)，清除追蹤的新動態；詳細的快取沒有概要時不記
pub(super) fn seen(store: &Store, actor: &Username, a: &GitLabRef) -> OpResult {
    let it = item_of(a.kind, a.project.get(), a.iid.get());
    let user = actor.as_str();
    // 當時的狀態：取自詳細的快取 (不另外查 GitLab)。沒有時不記：清掉新動態卻沒有新基準，下次比對會再算一次
    let Some(state) = cached_state(&it) else {
        return Ok(json!({"recorded": false}));
    };
    let recorded = store.seen_mark(user, &it, Some(&state)).map_err(internal)?;
    Ok(json!({"recorded": recorded}))
}

/// 留言與描述的清洗 (秘密與 key 形狀已由 [`update`] 檢查)：照 agent 的規則清洗 (不加 `gitlab.comment_prefix`、`comment_suffix`)
fn clean_body(ctx: &Context, kind: &str, body: &str, allow_empty: bool) -> std::result::Result<String, String> {
    if body.is_empty() && allow_empty {
        return Ok(String::new());
    }
    // 清洗規則：啟動時與目前存檔的設定中較嚴格的一方 (同 daemon；收緊立即生效)。讀不到時不送出 (fail closed)
    let saved = crate::config::Config::load(&ctx.home).map_err(|_| "cannot read settings.toml".to_string())?;
    let applied = ctx.applied();
    let mut policy = Policy::for_gitlab(&applied.gitlab, kind);
    policy.off = Policy::for_gitlab(&applied.gitlab.stricter(&saved.gitlab), kind).off;
    let out = sanitize::sanitize_comment(body, &policy);
    if !allow_empty && out.trim().is_empty() {
        return Err("the text is empty after cleaning".into());
    }
    Ok(out)
}

/// 操作中使用者寫的文字 (欄位, 內容)：會出現在 GitLab 上的都要列 (新的 [`Action`] 沒有列出就不能編譯)
fn user_texts(a: &Action) -> Vec<(&'static str, &str)> {
    match a {
        Action::Comment { body, .. } => vec![("body", body.as_str())],
        Action::Edit { title, description, .. } => title
            .iter()
            .map(|t| ("title", t.as_str()))
            .chain(description.iter().map(|d| ("description", d.as_str())))
            .collect(),
        Action::CreateMr { branch, title } => vec![("branch", branch.as_str()), ("title", title.as_str())],
        // 專案已有的 label、username、id、commit、日期、開關
        Action::Labels { .. }
        | Action::Resolve { .. }
        | Action::Reviewers { .. }
        | Action::Assignees { .. }
        | Action::Milestone { .. }
        | Action::Draft { .. }
        | Action::Approve { .. }
        | Action::Unapprove { .. }
        | Action::Merge { .. }
        | Action::RetryPipeline { .. }
        | Action::State { .. }
        | Action::DeleteNote { .. }
        | Action::DueDate { .. }
        | Action::Confidential { .. } => Vec::new(),
    }
}

/// `gitlab.update`：core 的檢查 → 稽核 → oberon `web_update`
pub(super) fn update(
    ctx: &Context,
    link: &Oberon,
    store: &Store,
    mask: &Masker,
    actor: &Username,
    a: &GitLabUpdate,
) -> OpResult {
    let cfg = &saved_scope(ctx);
    let kind = a.kind.as_str();
    let it = item_of(a.kind, a.project.get(), a.iid.get());
    let until = Instant::now() + UPDATE_WITHIN;
    let left = || until.saturating_duration_since(Instant::now());
    // core 的範圍檢查 (oberon 回報的路徑)：不存在、範圍外、機密的不送出
    current(link, cfg, &it, CHECK_WITHIN)
        .map_err(|e| mask.field(&e))?
        .ok_or("the item does not exist, is not in the gitlab scope or is confidential")?;
    let mut action = serde_json::to_value(&a.action).map_err(|e| e.to_string())?;
    let mut fields = json!({
        "action": a.action.name(),
        "kind": kind,
        "project_id": a.project.get(),
        "iid": a.iid.get(),
    });
    // 確認綁定送到哪裡與所有參數 (含公開或 internal)；`updated_at` 只防蓋掉別人的修改，重讀後不必再確認
    let mut target = json!([kind, a.project.get(), a.iid.get(), action]);
    if let Some(m) = target[3].as_object_mut() {
        m.remove("updated_at");
    }
    match check_keys(ctx, mask, &user_texts(&a.action), &target, a.confirm.as_ref())? {
        KeyCheck::Ask(w) => return Ok(json!({"ok": false, "key_warning": w})),
        KeyCheck::Send(hits) if !hits.is_empty() => fields["key_shapes_confirmed"] = json!(hits),
        KeyCheck::Send(_) => {}
    }
    match &a.action {
        Action::Comment { body, .. } => {
            let b = clean_body(ctx, kind, body.as_str(), false)?;
            fields["sha256"] = json!(crate::assets::sha256_hex(b.as_bytes()));
            action["body"] = json!(b);
        }
        Action::Edit { description, .. } => {
            if let Some(d) = description {
                let b = clean_body(ctx, kind, d.as_str(), true)?;
                action["description"] = json!(b);
            }
            let content = format!(
                "{}\n{}",
                action["title"].as_str().unwrap_or_default(),
                action["description"].as_str().unwrap_or_default()
            );
            fields["sha256"] = json!(crate::assets::sha256_hex(content.as_bytes()));
        }
        Action::Approve { sha } => fields["sha"] = json!(sha.as_str()),
        Action::Merge { sha, squash } => {
            fields["sha"] = json!(sha.as_str());
            fields["squash"] = json!(squash);
        }
        Action::CreateMr { branch, .. } => {
            let prefix = &cfg.branch_prefix;
            if prefix.is_empty()
                || !branch.as_str().starts_with(prefix.as_str())
                || branch.as_str().len() <= prefix.len()
            {
                return Err(format!("the branch must start with gitlab.branch_prefix ({prefix})"));
            }
        }
        _ => {}
    }
    if a.action.loosening() {
        fields["loosening"] = json!(true);
    }
    audit_first(ctx, "gitlab_web", Some(actor), fields.clone())?;
    action["kind"] = json!(kind);
    action["project_id"] = json!(a.project.get());
    action["iid"] = json!(a.iid.get());
    let res = link.call("web_update", action, left().min(TIMEOUT));
    clear_cache();
    match res {
        Ok(v) => {
            fields["result"] = json!("ok");
            let _ = audit_first(ctx, "gitlab_web", Some(actor), fields);
            // 自己的操作不算新動態：記下操作後的狀態 (清除追蹤的新動態)；只用剩下的時間，來不及就不記
            if let Ok(Some(after)) = current(link, cfg, &it, left()) {
                let _ = store.seen_set(actor.as_str(), &it, &after);
            }
            let mut v = v;
            clean(&mut v, mask, cfg, kind);
            Ok(v)
        }
        Err(e) => {
            let msg: String = mask.field(&e.0).chars().take(500).collect();
            fields["result"] = json!(msg);
            let _ = audit_first(ctx, "gitlab_web", Some(actor), fields);
            Err(msg)
        }
    }
}

/// 追蹤的輪詢 (daemon)：所有使用者追蹤的項目經 oberon `web_watch` 查一次，
/// 累積新動態；已刪除、範圍外或機密的移除。GitLab 的錯誤時整次跳過 (不誤刪)；
/// 某個專案暫時讀不到時 oberon 不回傳它的項目，這裡維持原樣
pub fn poll(store: &Store, cfg: &GitLabConfig, link: &Oberon) -> crate::error::Result<()> {
    let all = store.watch_all()?;
    let mut items: Vec<Item> = all.into_iter().map(|w| w.item).collect();
    items.sort();
    items.dedup();
    for chunk in items.chunks(crate::tasks::gitlab_watch::MAX_WATCH) {
        let arg: Vec<Value> = chunk
            .iter()
            .map(|i| json!({"kind": i.kind, "project_id": i.project_id, "iid": i.iid}))
            .collect();
        let v = link.call("web_watch", json!({"items": arg}), Duration::from_secs(300))?;
        let rows = v.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
        for it in chunk {
            let Some(r) = rows.iter().find(|r| row_item(r).as_ref() == Some(it)) else {
                continue;
            };
            if r.get("gone") == Some(&json!(true)) || !in_scope(cfg, r) {
                store.watch_gone(it)?;
            } else {
                store.watch_update(it, r)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex as StdMutex;

    use super::*;
    use crate::config::{Config, ProjectRef};

    /// 寫入 (清快取) 之前開始的讀取，完成後不放進快取；之後的讀取照常快取
    /// GitLab 還在計算能不能 merge：不沿用 15 秒的快取，重讀才看得到結果
    #[test]
    fn a_pending_merge_status_is_cached_briefly() {
        for s in ["checking", "unchecked", "preparing"] {
            assert_eq!(cache_ms(&json!({"detailed_merge_status": s})), 2_000);
        }
        assert_eq!(cache_ms(&json!({"detailed_merge_status": "mergeable"})), 15_000);
        assert_eq!(cache_ms(&json!({"items": []})), 15_000);
        // 讀不到 job 的結果不快取：「重試」立即重讀
        assert_eq!(cache_ms(&json!({"items": [], "jobs_error": "x"})), 0);
        let c = Cache::default();
        let old = Instant::now()
            .checked_sub(Duration::from_secs(3))
            .expect("uptime over 3 s");
        for (key, status) in [("a", "checking"), ("b", "mergeable")] {
            let v = json!({"detailed_merge_status": status});
            c.lock().unwrap().entries.insert(key.into(), (old, v));
        }
        let read = |k: &str| cached(&c, k.into(), || Ok(json!("new"))).unwrap();
        assert_eq!(read("a"), json!("new"));
        assert_ne!(read("b"), json!("new"));
    }

    #[test]
    fn reads_started_before_a_write_are_not_cached() {
        let c = Cache::default();
        let read = |v: i64, during: &dyn Fn()| {
            cached(&c, "k".into(), || {
                during();
                Ok(json!(v))
            })
            .unwrap()
        };
        let clear = || clear(&c);
        assert_eq!(read(1, &clear), 1, "the caller still gets its result");
        assert_eq!(read(2, &|| ()), 2, "the old result was not kept");
        assert_eq!(read(3, &|| ()), 2, "cached");
        clear();
        assert_eq!(read(4, &|| ()), 4);
    }

    fn ctx() -> (tempfile::TempDir, Context) {
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("uran")).unwrap();
        let mut cfg = Config::default();
        cfg.gitlab.enabled = true;
        cfg.gitlab.url = "https://gitlab.example.com".into();
        cfg.gitlab.groups = vec!["team".into()];
        cfg.gitlab.exclude.projects = vec![ProjectRef::Id(99)];
        cfg.gitlab.trigger_users = vec!["alice".into()];
        cfg.gitlab.bot_username = "uran-bot".into();
        cfg.save(&home).unwrap();
        (tmp, Context::for_test(home, cfg))
    }

    fn actor() -> Username {
        serde_json::from_value(json!("admin")).unwrap()
    }

    fn row(pid: u64, path: &str, iid: u64, author: &str) -> Value {
        json!({"kind": "mr", "project_id": pid, "path": path, "iid": iid, "title": "t", "state": "opened",
               "author": author, "user_notes_count": 2, "sha": "a1", "updated_at": "2026-12-11T00:00:00Z",
               "created_at": "2026-12-10T00:00:00Z", "labels": [], "web_url": "https://gitlab.example.com/x", "draft": false})
    }

    #[test]
    fn rows_outside_the_scope_are_dropped_and_authors_are_marked() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let m = Masker::new(&["topsecretvalue".into()]);
        let mut r = row(1, "team/api", 1, "alice");
        r["title"] = json!("leak topsecretvalue \u{202E}x");
        let rows = vec![
            r,
            row(2, "other/api", 2, "alice"),     // 群組外
            row(99, "team/hidden", 3, "alice"),  // 排除 (id)
            row(3, "TEAM/web", 4, "mallory"),    // 大小寫不同仍在群組內
            row(4, "team/../other", 5, "alice"), // 路徑穿越
            json!({"kind": "epic", "project_id": 1, "path": "team/api", "iid": 9}),
        ];
        let out = decorate(&c, &s, &m, "admin", &rows, false).unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0]["title"], json!("leak [secret] \u{FFFD}x"));
        assert_eq!(out[0]["untrusted"], json!(false));
        assert_eq!(out[1]["untrusted"], json!(true));
        assert_eq!(out[0]["watched"], json!(false));
        assert_eq!(out[0]["task"], Value::Null);
        // titania 嚴格解析的結構
        for r in &out {
            serde_json::from_value::<uran_web_proto::gitlab_view::Row>(r.clone()).unwrap();
        }
    }

    /// 啟動後存檔的收緊立即生效 (繞過)：排除的專案 (路徑大小寫變形) 不列出、讀不到、也不能寫入；停用時整頁關閉；
    /// 啟動後放寬的不生效
    #[test]
    fn saved_tightening_applies_without_restart() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let m = Masker::new(&[]);
        let log: Log = Default::default();
        let link = fake(log.clone(), |op, a| match op {
            "web_watch" => {
                let mut r = row(41, "team/late", a["items"][0]["iid"].as_u64().unwrap(), "alice");
                r["gone"] = json!(false);
                json!({"items": [r]})
            }
            "web_item" => row(41, "team/late", a["iid"].as_u64().unwrap(), "alice"),
            _ => json!({}),
        });
        let rows = [row(41, "team/late", 1, "alice"), row(1, "team/api", 2, "alice")];
        let listed = || decorate(&c, &s, &m, "admin", &rows, false).unwrap().len();
        let get = |iid: u64| {
            let a = serde_json::from_value(json!({"kind": "mr", "project": 41, "iid": iid, "section": "overview"}))
                .unwrap();
            item(&c, &link, &s, &m, &a)
        };
        let comment = || {
            let a = update_of(json!({"kind": "mr", "project": 41, "iid": 1, "action": "comment", "body": "hi"}));
            update(&c, &link, &s, &m, &actor(), &a)
        };
        assert_eq!(listed(), 2);
        get(9001).unwrap();
        comment().unwrap();
        let mut cfg = Config::load(&c.home).unwrap();
        cfg.gitlab.exclude.projects.push(ProjectRef::Path("Team/LATE".into()));
        cfg.gitlab.groups.push("other".into());
        cfg.save(&c.home).unwrap();
        assert_eq!(listed(), 1);
        assert_eq!(
            decorate(&c, &s, &m, "admin", &[row(5, "other/x", 1, "alice")], false)
                .unwrap()
                .len(),
            0,
            "loosening waits for a restart"
        );
        // 快取的內容與沒讀過的都一樣
        assert!(get(9001).unwrap_err().contains("not in the gitlab scope"));
        assert!(get(9002).unwrap_err().contains("not in the gitlab scope"));
        log.lock().unwrap().clear();
        assert!(comment().unwrap_err().contains("not in the gitlab scope"));
        assert!(log.lock().unwrap().iter().all(|(op, _)| op != "web_update"));
        cfg.gitlab.enabled = false;
        cfg.save(&c.home).unwrap();
        assert!(super::link(&c).err().unwrap().contains("not enabled"));
        assert!(watch_list(&c, &s, &m, &actor()).is_err());
    }

    #[test]
    fn mine_shows_news_since_the_last_open() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let m = Masker::new(&[]);
        let it = Item {
            kind: "mr".into(),
            project_id: 1,
            iid: 1,
        };
        s.seen_mark(
            "admin",
            &it,
            Some(&json!({"user_notes_count": 1, "sha": "a0", "state": "opened"})),
        )
        .unwrap();
        let out = decorate(
            &c,
            &s,
            &m,
            "admin",
            &[row(1, "team/api", 1, "alice"), row(1, "team/api", 2, "alice")],
            true,
        )
        .unwrap();
        assert_eq!(out[0]["news"], json!({"notes": 1, "push": true}));
        assert_eq!(out[1]["news"], Value::Null, "沒開過的不標");
    }

    type Log = Arc<StdMutex<Vec<(String, Value)>>>;

    fn fake(log: Log, reply: impl Fn(&str, &Value) -> Value + Send + 'static) -> Arc<Oberon> {
        Oberon::fake(move |op, a| {
            log.lock().unwrap().push((op.to_string(), a.clone()));
            Ok(reply(op, a))
        })
    }

    fn update_of(v: Value) -> GitLabUpdate {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn updates_are_checked_cleaned_and_audited_before_sending() {
        let (_t, c) = ctx();
        let m = Masker::new(&["topsecretvalue".into()]);
        let s = Store::open(&c.home).unwrap();
        let all: Log = Default::default();
        let l = fake(all.clone(), |op, a| match op {
            "web_watch" => {
                let it = &a["items"][0];
                json!({"items": [{"kind": it["kind"], "project_id": it["project_id"], "iid": it["iid"], "gone": false,
                    "path": "team/api", "user_notes_count": 4, "state": "opened"}]})
            }
            _ => json!({"ok": true}),
        });
        // 送出 (web_update) 的呼叫
        let log = || -> Vec<(String, Value)> {
            all.lock()
                .unwrap()
                .iter()
                .filter(|(op, _)| op == "web_update")
                .cloned()
                .collect()
        };
        // 秘密：整則拒絕，不送出
        let e = update(
            &c,
            &l,
            &s,
            &m,
            &actor(),
            &update_of(json!({"kind": "mr", "project": 1, "iid": 2, "action": "comment", "body": "x topsecretvalue"})),
        )
        .unwrap_err();
        assert!(e.contains("secret"), "{e}");
        let e = update(
            &c,
            &l,
            &s,
            &m,
            &actor(),
            &update_of(
                json!({"kind": "mr", "project": 1, "iid": 2, "action": "comment", "body": "dG9wc2VjcmV0dmFsdWU="}),
            ),
        )
        .unwrap_err();
        assert!(e.contains("secret"), "base64: {e}");
        assert!(log().is_empty());
        // quick action 清掉、mention 白名單外的去掉
        update(&c, &l, &s, &m, &actor(), &update_of(json!({"kind": "mr", "project": 1, "iid": 2, "action": "comment", "body": "/merge\nhi @mallory @alice"}))).unwrap();
        let (op, a) = log()[0].clone();
        assert_eq!(op, "web_update");
        let body = a["body"].as_str().unwrap();
        assert!(!body.starts_with('/') && !body.contains("\n/merge"), "{body}");
        assert!(!body.contains("@mallory") && body.contains("@alice"), "{body}");
        assert_eq!(
            (a["kind"].clone(), a["project_id"].clone(), a["iid"].clone()),
            (json!("mr"), json!(1), json!(2))
        );
        // 分支前綴：大小寫、只有前綴、其他前綴都拒絕
        for b in ["URAN/x", "uran/", "feature/x", "x/uran/y"] {
            // proto 或 core 拒絕
            let parsed = serde_json::from_value::<GitLabUpdate>(
                json!({"kind": "issue", "project": 1, "iid": 2, "action": "create_mr", "branch": b, "title": "t"}),
            );
            assert!(
                parsed.is_err() || update(&c, &l, &s, &m, &actor(), &parsed.unwrap()).is_err(),
                "{b}"
            );
        }
        assert_eq!(log().len(), 1);
        update(&c, &l, &s, &m, &actor(), &update_of(json!({"kind": "issue", "project": 1, "iid": 2, "action": "create_mr", "branch": "uran/fix-2", "title": "t"}))).unwrap();
        assert_eq!(log().len(), 2);
        // 稽核：送出前一筆、結果一筆；merge 記 sha、squash 與 loosening
        let sha = "0123456789abcdef0123456789abcdef01234567";
        update(
            &c,
            &l,
            &s,
            &m,
            &actor(),
            &update_of(json!({"kind": "mr", "project": 1, "iid": 2, "action": "merge", "sha": sha, "squash": true})),
        )
        .unwrap();
        let audit = std::fs::read_dir(c.home.path(crate::audit::HOST_DIR))
            .unwrap()
            .flatten()
            .map(|e| std::fs::read_to_string(e.path()).unwrap())
            .collect::<String>();
        let merges: Vec<Value> = audit
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|v| v["event"] == json!("gitlab_web") && v["action"] == json!("merge"))
            .collect();
        assert_eq!(merges.len(), 2, "{audit}");
        assert_eq!(merges[0]["sha"], json!(sha));
        assert_eq!(merges[0]["squash"], json!(true));
        assert_eq!(merges[0]["loosening"], json!(true));
        assert_eq!(merges[1]["result"], json!("ok"));
        assert!(!audit.contains("@alice"), "留言內容不記，只記 SHA-256");
    }

    /// 使用者送出的文字含 key 形狀：先回位置 (不含內容、不送出、不寫稽核)，帶 `confirm` 才送出並記在稽核。
    /// 繞過：確認別的內容、別的項目、改成公開、換欄位都要重新確認；已設定的秘密與讀不到秘密時不能確認
    #[test]
    fn key_shapes_need_a_confirmation_bound_to_the_content() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let m = Masker::new(&["topsecretvalue".into()]);
        let all: Log = Default::default();
        let l = fake(all.clone(), |op, a| match op {
            "web_watch" => {
                let it = &a["items"][0];
                json!({"items": [{"kind": it["kind"], "project_id": it["project_id"], "iid": it["iid"], "gone": false,
                    "path": "team/api", "user_notes_count": 4, "state": "opened"}]})
            }
            _ => json!({"ok": true}),
        });
        let sent = || all.lock().unwrap().iter().filter(|(op, _)| op == "web_update").count();
        let audit = || -> String {
            std::fs::read_dir(c.home.path(crate::audit::HOST_DIR))
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| std::fs::read_to_string(e.path()).unwrap())
                .collect()
        };
        let run = |v: &Value| update(&c, &l, &s, &m, &actor(), &update_of(v.clone()));
        let with = |v: &Value, k: &str, x: Value| {
            let mut v = v.clone();
            v[k] = x;
            v
        };
        let key = concat!("glpat-", "a1B2c3D4e5F6g7H8i9J0");
        let time = "2026-12-01T00:00:00Z";
        let note = json!({"kind": "mr", "project": 1, "iid": 2, "action": "comment", "body": format!("see\n{key}"), "internal": true});
        // 每一種使用者寫的文字都要確認
        for (v, field, line) in [
            (note.clone(), "body", 2),
            (
                with(&with(&note, "discussion_id", json!("ab12")), "internal", json!(false)),
                "body",
                2,
            ),
            (
                json!({"kind": "mr", "project": 1, "iid": 2, "action": "edit", "title": key, "updated_at": time}),
                "title",
                1,
            ),
            (
                json!({"kind": "issue", "project": 1, "iid": 2, "action": "edit", "description": format!("\n\n{key}"), "updated_at": time}),
                "description",
                3,
            ),
            (
                json!({"kind": "issue", "project": 1, "iid": 2, "action": "create_mr", "branch": "uran/x", "title": key}),
                "title",
                1,
            ),
            (
                json!({"kind": "issue", "project": 1, "iid": 2, "action": "create_mr", "branch": format!("uran/{key}"), "title": "t"}),
                "branch",
                1,
            ),
        ] {
            let before = (sent(), audit());
            let r = run(&v).unwrap();
            assert_eq!(r["ok"], false, "{v}");
            let w = &r["key_warning"];
            assert_eq!(w["hits"], json!([{"field": field, "line": line, "kind": "glpat-"}]));
            assert_eq!(w["total"], 1);
            assert!(!r.to_string().contains("a1B2c3"), "the key is not echoed: {r}");
            assert_eq!((sent(), audit()), before, "nothing sent or audited");
            // 確認後送出
            let ok = run(&with(&v, "confirm", w["confirm"].clone())).unwrap();
            assert_eq!(ok["ok"], true, "{ok}");
            assert_eq!(sent(), before.0 + 1);
        }
        let log = audit();
        assert!(
            log.contains(r#""key_shapes_confirmed":[{"#) && !log.contains("a1B2c3"),
            "{log}"
        );
        // 綁定內容與目標：任何一項不同都重新確認
        let ok = run(&note).unwrap()["key_warning"]["confirm"].clone();
        let n = sent();
        for other in [
            with(&note, "body", json!(format!("see\n{key}1"))),
            with(&note, "body", json!(format!("see \n{key}"))),
            with(&note, "internal", json!(false)),
            with(&note, "iid", json!(3)),
            with(&note, "project", json!(2)),
            with(&note, "kind", json!("issue")),
            json!({"kind": "mr", "project": 1, "iid": 2, "action": "edit", "description": note["body"], "updated_at": time}),
        ] {
            let r = run(&with(&other, "confirm", ok.clone())).unwrap();
            assert!(r["key_warning"]["confirm"] != ok && r["ok"] == false, "{other}: {r}");
        }
        assert_eq!(sent(), n);
        // 標題與描述一起送：兩邊的位置都列出；重讀後 updated_at 不同不必再確認
        let both = json!({"kind": "mr", "project": 1, "iid": 2, "action": "edit", "title": key, "description": key, "updated_at": time});
        let w = run(&both).unwrap()["key_warning"].clone();
        assert_eq!(
            (w["hits"][0]["field"].clone(), w["hits"][1]["field"].clone()),
            (json!("title"), json!("description"))
        );
        let later = with(&both, "updated_at", json!("2026-12-02T00:00:00Z"));
        assert_eq!(run(&with(&later, "confirm", w["confirm"].clone())).unwrap()["ok"], true);
        // 位置最多 20 處，總數照實
        let many = with(&note, "body", json!(vec![key; 25].join("\n")));
        let w = run(&many).unwrap()["key_warning"].clone();
        assert_eq!((w["hits"].as_array().unwrap().len(), &w["total"]), (20, &json!(25)));
        // 已設定的秘密 (daemon 啟動後才設定的也算)：先於警告，帶確認也拒絕
        let n = sent();
        let v = with(&note, "body", json!(format!("{key} topsecretvalue")));
        assert!(run(&v).unwrap_err().contains("uran secret"));
        assert!(
            run(&with(&v, "confirm", ok.clone()))
                .unwrap_err()
                .contains("uran secret")
        );
        crate::secrets::set(&c.home, "claude-oauth-token", key).unwrap();
        for v in [note.clone(), with(&note, "confirm", ok.clone())] {
            let e = run(&v).unwrap_err();
            assert!(e.contains("uran secret") && !e.contains("a1B2c3"), "{e}");
        }
        // 有秘密讀不到：不能確定它不是已設定的，拒絕
        crate::secrets::set(&c.home, "claude-oauth-token", "another-secret-value").unwrap();
        assert!(run(&note).is_ok());
        std::fs::write(
            crate::secrets::path(&c.home, "claude-oauth-token").unwrap(),
            [0xff, 0xfe],
        )
        .unwrap();
        for v in [note.clone(), with(&note, "confirm", ok.clone())] {
            assert!(run(&v).unwrap_err().contains("cannot be checked"));
        }
        assert_eq!(sent(), n);
    }

    #[test]
    fn updates_outside_the_scope_are_refused_by_core() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let m = Masker::new(&[]);
        let all: Log = Default::default();
        // oberon 回報的路徑 (oberon 的範圍有誤時 core 也拒絕)
        let l = fake(all.clone(), |op, a| match op {
            "web_watch" => {
                let it = &a["items"][0];
                let pid = it["project_id"].as_u64().unwrap();
                let path = match pid {
                    2 => "TEAM/api",
                    3 => "team/api/",
                    4 => "teamx/api",
                    5 => "other/team/api",
                    7 => "team/../other",
                    99 => "team/hidden",
                    _ => "team/api",
                };
                json!({"items": [{"kind": it["kind"], "project_id": pid, "iid": it["iid"], "gone": pid == 6,
                    "path": path, "user_notes_count": 0, "state": "opened"}]})
            }
            _ => json!({"ok": true}),
        });
        let sent = || all.lock().unwrap().iter().filter(|(op, _)| op == "web_update").count();
        let close =
            |pid: u64| update_of(json!({"kind": "mr", "project": pid, "iid": 1, "action": "state", "state": "close"}));
        for pid in [3, 4, 5, 6, 7, 99] {
            assert!(update(&c, &l, &s, &m, &actor(), &close(pid)).is_err(), "{pid}");
        }
        assert_eq!(sent(), 0);
        // 大小寫不同仍在群組內
        update(&c, &l, &s, &m, &actor(), &close(2)).unwrap();
        assert_eq!(sent(), 1);
    }

    #[test]
    fn own_updates_are_not_news() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let m = Masker::new(&[]);
        let it = Item {
            kind: "mr".into(),
            project_id: 1,
            iid: 1,
        };
        let row = json!({"kind": "mr", "project_id": 1, "iid": 1, "gone": false, "path": "team/api",
            "user_notes_count": 4, "sha": "b", "pipeline": "running", "state": "opened"});
        s.watch_add(
            "admin",
            &it,
            &json!({"user_notes_count": 3, "sha": "b", "pipeline": "running", "state": "opened"}),
        )
        .unwrap();
        let r = row.clone();
        let l = fake(Default::default(), move |op, _| match op {
            "web_watch" => json!({"items": [r.clone()]}),
            _ => json!({"ok": true}),
        });
        update(
            &c,
            &l,
            &s,
            &m,
            &actor(),
            &update_of(json!({"kind": "mr", "project": 1, "iid": 1, "action": "comment", "body": "hi"})),
        )
        .unwrap();
        // 下一次輪詢是同樣的狀態：沒有新動態
        s.watch_update(&it, &row).unwrap();
        assert_eq!(s.watch_list("admin").unwrap()[0].news, None);
    }

    #[test]
    fn sections_are_checked_by_the_requested_id_and_the_reported_path() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let m = Masker::new(&[]);
        // oberon 的 commits 等只回 path，不帶 project_id (專案 id 不與其他測試重複：快取是全域的)
        let l = fake(Default::default(), |_, a| {
            let path = match a["project_id"].as_u64() {
                Some(501) => "team/api",
                Some(502) => "other/api",
                Some(503) => "team/../other",
                _ => "TEAM/api",
            };
            match a["section"].as_str() {
                Some("overview") => json!({"kind": "mr", "project_id": 999, "iid": 1, "path": path}),
                _ => {
                    json!({"items": [{"sha": "a", "title": "t", "author": "alice", "created_at": "x"}], "page": 1, "next_page": null, "path": path})
                }
            }
        });
        let get = |pid: u64, section: &str| {
            let a: GitLabItem =
                serde_json::from_value(json!({"kind": "mr", "project": pid, "iid": 1, "section": section})).unwrap();
            item(&c, &l, &s, &m, &a)
        };
        let v = get(501, "commits").unwrap();
        assert_eq!(v["items"][0]["untrusted"], json!(false));
        assert!(get(504, "pipelines").is_ok(), "大小寫不同的路徑");
        // 範圍外、路徑穿越、排除的 id
        for (pid, section) in [(502, "commits"), (503, "changes"), (99, "labels")] {
            assert!(
                get(pid, section).unwrap_err().contains("not in the gitlab scope"),
                "{pid} {section}"
            );
        }
        // 概要：回報的 project_id 與要求的不同
        assert!(get(501, "overview").unwrap_err().contains("not in the gitlab scope"));
    }

    /// milestone 的選單 (繞過)：範圍外、排除、路徑穿越、回報別的專案都拒絕；標題遮蔽秘密
    #[test]
    fn milestones_outside_the_scope_are_refused() {
        let (_t, c) = ctx();
        let m = Masker::new(&["topsecretvalue".into()]);
        let log: Log = Default::default();
        let l = fake(log.clone(), |_, a| {
            let id = a["project_id"].as_u64().unwrap();
            let (path, reported) = match id {
                602 => ("other/api", id),
                603 => ("team/../other", id),
                604 => ("team/api", 601),
                605 => ("", id),
                _ => ("TEAM/api", id),
            };
            json!({"items": [{"id": 5, "title": "v1 topsecretvalue\u{202E}", "group": true}], "more": false,
                   "project_id": reported, "path": path})
        });
        let get = |id: u64| {
            let a = serde_json::from_value(json!({"project": id, "q": "v1"})).unwrap();
            milestones(&c, &l, &m, &a)
        };
        let v = get(601).unwrap();
        assert_eq!(v["items"][0]["title"], json!("v1 [secret]\u{FFFD}"));
        serde_json::from_value::<uran_web_proto::gitlab_view::MilestonesView>(v).unwrap();
        assert_eq!(
            log.lock().unwrap()[0],
            ("web_milestones".to_string(), json!({"project_id": 601, "search": "v1"}))
        );
        for id in [602, 603, 604, 605, 99] {
            assert!(get(id).unwrap_err().contains("not in the gitlab scope"), "{id}");
        }
    }

    #[test]
    fn opening_before_the_overview_arrives_keeps_the_news() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        // 其他測試不用的項目 (快取是全域的)
        let it = Item {
            kind: "issue".into(),
            project_id: 77,
            iid: 7,
        };
        let a: GitLabRef = serde_json::from_value(json!({"kind": "issue", "project": 77, "iid": 7})).unwrap();
        s.watch_add("admin", &it, &json!({"user_notes_count": 1, "state": "opened"}))
            .unwrap();
        s.watch_update(&it, &json!({"user_notes_count": 2, "state": "opened"}))
            .unwrap();
        // 快取沒有概要：不記、不清新動態
        assert_eq!(seen(&s, &actor(), &a).unwrap(), json!({"recorded": false}));
        assert_eq!(s.watch_list("admin").unwrap()[0].news, Some(json!({"notes": 1})));
        assert!(s.seen_states("admin", std::slice::from_ref(&it)).unwrap().is_empty());
        // 概要回來後：記下並清除
        cache().lock().unwrap().entries.insert(
            "web_item {\"test\":77}".into(),
            (
                Instant::now(),
                json!({"kind": "issue", "project_id": 77, "iid": 7, "path": "team/api", "user_notes_count": 2, "state": "opened"}),
            ),
        );
        assert_eq!(seen(&s, &actor(), &a).unwrap(), json!({"recorded": true}));
        assert_eq!(s.watch_list("admin").unwrap()[0].news, None);
        // 下一次輪詢同樣的狀態：沒有新動態
        s.watch_update(&it, &json!({"user_notes_count": 2, "state": "opened"}))
            .unwrap();
        assert_eq!(s.watch_list("admin").unwrap()[0].news, None);
    }

    #[test]
    fn watching_needs_an_existing_item_in_scope() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let m = Masker::new(&[]);
        let l = fake(Default::default(), |_, a| {
            let it = &a["items"][0];
            match it["iid"].as_u64() {
                Some(1) => {
                    json!({"items": [{"kind": "mr", "project_id": 1, "iid": 1, "gone": false, "path": "team/api", "user_notes_count": 3, "state": "opened"}]})
                }
                Some(2) => json!({"items": [{"kind": "mr", "project_id": 1, "iid": 2, "gone": true}]}),
                // oberon 回報範圍外的路徑：core 再拒絕一次
                _ => json!({"items": [{"kind": "mr", "project_id": 1, "iid": 3, "gone": false, "path": "other/api"}]}),
            }
        });
        let w = |iid: u64, watch: bool| -> GitLabWatch {
            serde_json::from_value(json!({"kind": "mr", "project": 1, "iid": iid, "watch": watch})).unwrap()
        };
        watch(&c, &l, &s, &m, &actor(), &w(1, true)).unwrap();
        assert!(watch(&c, &l, &s, &m, &actor(), &w(2, true)).is_err());
        assert!(watch(&c, &l, &s, &m, &actor(), &w(3, true)).is_err());
        let wl = watch_list(&c, &s, &m, &actor()).unwrap();
        assert_eq!(wl["items"].as_array().unwrap().len(), 1);
        assert_eq!(wl["items"][0]["state"]["user_notes_count"], json!(3));
        serde_json::from_value::<uran_web_proto::gitlab_view::WatchView>(wl.clone()).unwrap();
        watch(&c, &l, &s, &m, &actor(), &w(1, false)).unwrap();
        assert!(
            watch_list(&c, &s, &m, &actor()).unwrap()["items"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn polling_records_news_and_drops_gone_items() {
        let (_t, c) = ctx();
        let s = Store::open(&c.home).unwrap();
        let a = Item {
            kind: "mr".into(),
            project_id: 1,
            iid: 1,
        };
        let b = Item {
            kind: "issue".into(),
            project_id: 1,
            iid: 2,
        };
        let x = Item {
            kind: "mr".into(),
            project_id: 1,
            iid: 3,
        };
        s.watch_add(
            "admin",
            &a,
            &json!({"user_notes_count": 1, "sha": "a0", "state": "opened"}),
        )
        .unwrap();
        s.watch_add("admin", &b, &json!({"user_notes_count": 0, "state": "opened"}))
            .unwrap();
        s.watch_add("admin", &x, &json!({"user_notes_count": 0, "state": "opened"}))
            .unwrap();
        let unread = Item {
            project_id: 2,
            ..x.clone()
        };
        s.watch_add("admin", &unread, &json!({"user_notes_count": 0, "state": "opened"}))
            .unwrap();
        let link = Oberon::fake(|_, _| {
            // 專案 2 讀不到：沒有回傳
            Ok(json!({"items": [
                {"kind": "mr", "project_id": 1, "iid": 1, "gone": false, "path": "team/api", "user_notes_count": 1, "sha": "a1", "pipeline": "failed", "state": "opened"},
                {"kind": "issue", "project_id": 1, "iid": 2, "gone": true},
                {"kind": "mr", "project_id": 1, "iid": 3, "gone": false, "path": "other/api", "user_notes_count": 0, "state": "opened"},
            ]}))
        });
        poll(&s, &c.cfg.gitlab, &link).unwrap();
        let l = s.watch_list("admin").unwrap();
        assert_eq!(l.len(), 2, "gone 與範圍外的移除，讀不到的留著");
        let first = l.iter().find(|w| w.item == a).unwrap();
        assert_eq!(first.news, Some(json!({"push": true, "pipeline": "failed"})));
        assert!(l.iter().any(|w| w.item == unread && w.news.is_none()));
        // GitLab 的錯誤：不動
        let broken = Oberon::fake(|_, _| Err("HTTP 500".into()));
        assert!(poll(&s, &c.cfg.gitlab, &broken).is_err());
        assert_eq!(s.watch_list("admin").unwrap().len(), 2);
    }

    #[test]
    fn gitlab_ops_have_their_own_limits() {
        use super::super::web::OpClass;
        let class = |line: &str| {
            let req = uran_web_proto::wire::Request::parse(line.as_bytes()).unwrap();
            OpClass::of(&req.op)
        };
        let r = r#""kind":"mr","project":1,"iid":2"#;
        assert_eq!(
            class(&format!(
                r#"{{"id":1,"op":"gitlab.update","actor":"admin","args":{{{r},"action":"state","state":"close"}}}}"#
            )),
            OpClass::GitLabWrite
        );
        assert_eq!(
            class(&format!(
                r#"{{"id":1,"op":"gitlab.watch","actor":"admin","args":{{{r},"watch":true}}}}"#
            )),
            OpClass::GitLabWrite
        );
        assert_eq!(
            class(r#"{"id":1,"op":"gitlab.list","actor":"admin","args":{"kind":"issue"}}"#),
            OpClass::GitLabRead
        );
        assert_eq!(
            class(r#"{"id":1,"op":"gitlab.watch_list","actor":"admin","args":{}}"#),
            OpClass::GitLabRead
        );
        assert_eq!(
            class(&format!(
                r#"{{"id":1,"op":"gitlab.seen","actor":"admin","args":{{{r}}}}}"#
            )),
            OpClass::Read
        );
        assert_eq!(OpClass::GitLabWrite.per_minute(), 30);
        assert_eq!(OpClass::GitLabRead.per_minute(), 120);
    }

    #[test]
    fn disabled_gitlab_is_refused() {
        let (_t, mut c) = ctx();
        c.cfg.gitlab.enabled = false;
        let s = Store::open(&c.home).unwrap();
        let m = Masker::new(&[]);
        assert!(watch_list(&c, &s, &m, &actor()).unwrap_err().contains("not enabled"));
        assert!(link(&c).err().unwrap().contains("not enabled"));
    }
}
