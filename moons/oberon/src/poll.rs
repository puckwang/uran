//! 從 bot 的 To-Do 挑出要交給 core 的任務。
//!
//! 條件 (全部符合才交出；其餘留在 GitLab 不處理)：
//!
//! | 條件 | 說明 |
//! |---|---|
//! | 類型 | MR：被指定為 reviewer、被 @；Issue：被指派、被 @ (`mode = "mention"`；`off` 不處理) |
//! | 專案 | 在該類型的範圍內 (專案 id、路徑或群組) |
//! | 觸發者 | 在 `trigger_users` 內 (`trusted_users` 不算)，且在該專案是 Developer 以上 |
//! | 建立者 | 在 `trigger_users` 或 `trusted_users` 內；`allow_untrusted_creators` 時不限 (任務標為 untrusted) |
//! | 時間 | 晚於啟用時間 (`since`) |
//! | 機密 | Issue 不是機密的 (clone 讀不到機密 Issue) |

use std::collections::{HashMap, HashSet, VecDeque};

use serde::Serialize;

use crate::config::Init;
use crate::gitlab::{DEVELOPER, GitLab, Kind, Todo, encode};
use crate::{clean, time};

/// 交給 core 的新任務 (欄位都是有界、已清除控制字元的資料)。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NewTask {
    pub source: &'static str,
    pub kind: &'static str,
    pub project_id: u64,
    /// `group/project` (core 據此再檢查一次範圍)
    pub path: String,
    pub iid: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note_id: Option<u64>,
    pub todo_id: u64,
    /// 觸發者
    pub author: String,
    /// MR 或 Issue 的建立者
    pub creator: String,
    pub title: String,
    pub web_url: String,
    /// label 觸發：加 label 的事件 id (To-Do 觸發時 `todo_id` 有值、這裡為空)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label_event: Option<u64>,
    /// label 觸發的 MR：審查的 commit (同一個 commit 只產生一個任務)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    /// MR：變更的檔案數 (GitLab 的 `changes_count`，例如 `"12"`、`"1000+"`；core 依設定判斷是否太大)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changes: Option<String>,
    /// MR：目前的 HEAD (大 MR 的確認綁定這個 commit)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mr_sha: Option<String>,
}

/// MR 或 Issue 的建立者；MR 另有變更的檔案數與 HEAD。
pub struct Target {
    pub creator: String,
    pub changes: Option<String>,
    pub sha: Option<String>,
    /// 機密的 Issue (欄位缺少時視為機密)
    pub confidential: bool,
}

/// To-Do 是否值得處理 (不需要 API 的條件)。觸發者權限與建立者另外查。
/// To-Do 沒有成為任務的原因 (回報給 core 寫進 daemon.log；只有代碼，不含 GitLab 的文字)。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// 不是會處理的類型 (MR：指定 reviewer、@；Issue：指派、@)
    Action,
    /// 該類型的任務已關閉 (`gitlab.allow.review_mr`、`process_issue`)
    Disabled,
    /// 這種 To-Do 觸發已關閉 (`gitlab.<mr|issue>.triggers`)
    TriggerOff,
    /// 專案不在範圍內
    Scope,
    /// 觸發者不在 `trigger_users`
    UntrustedTrigger,
    /// 早於 `since` (或時間格式不明)
    BeforeSince,
    /// 觸發者在專案不是 Developer 以上 (或 token 讀不到成員)
    Role,
    /// 建立者不是觸發者或信任的使用者 (且不允許不受信任的建立者)
    UntrustedCreator,
    /// label 觸發：MR 是草稿 (轉為 ready 後才處理)
    Draft,
    /// label 觸發：帶有 `skip-ai`
    Excluded,
    /// 機密的 Issue
    Confidential,
    /// label 觸發：超過每小時的任務上限 (下一輪再處理)
    RateLimited,
    /// label 觸發：label 紀錄太多、讀不完整，無法確認是誰加的 (fail closed)
    TooManyEvents,
}

impl Reason {
    /// 依目前設定確定不會成為任務的原因：To-Do 標為 done (否則永遠留在待處理清單，累積超過讀取上限後
    /// 較新的 To-Do 讀不到)。設定改變不追溯舊的 To-Do。
    /// 角色、機密 (GitLab 上的狀態可能改變、token 可能暫時讀不到) 與早於啟用時間 (啟用前的 To-Do 不動) 不標
    pub fn dismissed(self) -> bool {
        matches!(
            self,
            Reason::Action
                | Reason::Disabled
                | Reason::TriggerOff
                | Reason::Scope
                | Reason::UntrustedTrigger
                | Reason::UntrustedCreator
        )
    }
}

pub fn candidate(todo: &Todo, cfg: &Init) -> Result<Kind, Reason> {
    let kind = match (todo.target_type.as_str(), todo.action_name.as_str()) {
        ("MergeRequest", "review_requested" | "mentioned" | "directly_addressed") => Kind::Mr,
        ("Issue", "assigned" | "mentioned" | "directly_addressed") => Kind::Issue,
        _ => return Err(Reason::Action),
    };
    if !cfg.handles(kind) {
        return Err(Reason::Disabled);
    }
    if !cfg.kind(kind).trigger_on(&todo.action_name) {
        return Err(Reason::TriggerOff);
    }
    if !cfg.scope.contains(todo.project.id, &todo.project.path_with_namespace) || todo.target.iid == 0 {
        return Err(Reason::Scope);
    }
    // 只有觸發者 (trusted_users 不算)；bot 自己 (例如 bot 帳號與使用者是同一個) 也依名單判斷：在名單內才算
    if !cfg.can_trigger(kind, &todo.author.username) {
        return Err(Reason::UntrustedTrigger);
    }
    match time::parse_rfc3339(&todo.created_at) {
        Some(ms) if ms >= cfg.since_ms() => Ok(kind),
        _ => Err(Reason::BeforeSince),
    }
}

/// `target_url` 的 `#note_123`：被 @ 的留言 id。
pub fn note_id(url: &str) -> Option<u64> {
    let frag = url.rsplit_once("#note_")?.1;
    (!frag.is_empty() && frag.len() <= 20 && frag.bytes().all(|b| b.is_ascii_digit()))
        .then(|| frag.parse().ok())
        .flatten()
}

/// 網址只保留在設定的 GitLab 之下的 (其他一律空白)。
pub(crate) fn safe_url(url: &str, cfg: &Init) -> String {
    let prefix = format!("{}/", cfg.url);
    if url.starts_with(&prefix) && url.len() <= 2048 && !url.chars().any(|c| c.is_whitespace() || crate::is_unsafe(c)) {
        url.to_string()
    } else {
        String::new()
    }
}

pub fn new_task(todo: &Todo, kind: Kind, target: &Target, cfg: &Init) -> NewTask {
    let creator = target.creator.as_str();
    NewTask {
        source: "gitlab",
        kind: kind.as_str(),
        project_id: todo.project.id,
        path: clean(&todo.project.path_with_namespace, 255, true),
        iid: todo.target.iid,
        note_id: note_id(&todo.target_url),
        todo_id: todo.id,
        author: clean(&todo.author.username, 255, true),
        creator: clean(creator, 255, true),
        title: clean(&todo.target.title, 150, true),
        web_url: safe_url(&todo.target_url, cfg),
        label_event: None,
        head_sha: None,
        changes: target.changes.clone(),
        mr_sha: target.sha.clone(),
    }
}

/// MR 或 Issue 的建立者 (username)；MR 另回傳變更的檔案數與 HEAD。
pub async fn target(gl: &GitLab, kind: Kind, project: u64, iid: u64) -> Result<Target, String> {
    Ok(match kind {
        Kind::Mr => {
            let mr = gl.merge_request(project, iid).await?;
            Target {
                creator: mr.author.username,
                changes: mr.changes_count.map(|c| clean(&c, 16, true)),
                sha: mr.sha.filter(|s| crate::git::valid_sha(s)),
                confidential: false,
            }
        }
        Kind::Issue => {
            let issue = gl.issue(project, iid).await?;
            Target {
                creator: issue.author.username,
                changes: None,
                sha: None,
                confidential: issue.confidential,
            }
        }
    })
}

/// 建立者是觸發者或信任的使用者，或該類型允許不受信任的建立者。
pub fn creator_allowed(cfg: &Init, kind: Kind, creator: &str) -> bool {
    cfg.trusted(kind, creator) || cfg.kind(kind).allow_untrusted_creators
}

/// 略過的 To-Do (給 core 的 daemon.log；欄位都已檢查或清除控制字元)。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Skipped {
    pub todo_id: u64,
    pub reason: Reason,
    /// `mr`、`issue` 或 `other`
    pub kind: &'static str,
    pub project: String,
    pub iid: u64,
    /// 觸發者
    pub user: String,
}

/// 一次輪詢的結果：新任務、略過的 To-Do (每個只回報一次)、待處理的 To-Do 總數。
#[derive(Debug, Default)]
pub struct Outcome {
    pub tasks: Vec<NewTask>,
    pub skipped: Vec<Skipped>,
    pub todos: usize,
    /// 確定不會成為任務的 To-Do (見 [`Reason::dismissed`])：標為 done，不再佔待處理清單的頁數
    pub dismiss: Vec<u64>,
}

/// 跨輪詢的狀態；收到新的 `init` (新 token 或設定) 時以 [`Memory::renewed`] 重設。
#[derive(Debug, Default)]
pub struct Memory {
    /// 經 API 確認不符合 (角色、建立者) 的 To-Do，不再重查
    rejected: HashSet<u64>,
    /// 已回報過略過原因的 To-Do
    reported: HashSet<u64>,
    /// label 觸發：同上 (以 `<kind>/<project>/<iid>/<commit 或事件>` 為鍵)
    label_rejected: HashSet<String>,
    label_reported: HashSet<String>,
    /// label 觸發：已交給 core 的任務
    delivered: HashSet<String>,
    /// `delivered` 中 core 依設定略過的 (設定可能已改：重新 `init` 後再交一次)
    declined: HashSet<String>,
    /// label 觸發：MR 的 commit 第一次看到的時間 (穩定 [`SETTLE_MS`] 後才審)
    first_seen: HashMap<String, i64>,
    /// label 觸發：上次查過 label 事件的結果，項目沒有變動 (`updated_at` 相同) 時不重查。
    /// 鍵為 `<kind>/<project>/<iid>[/<commit>]`
    judged: HashMap<String, Judged>,
    /// label 觸發：最近一小時交出的任務時間
    recent: VecDeque<i64>,
    /// 專案 id → 路徑 (只在一輪 label 觸發內有效)
    paths: HashMap<u64, String>,
}

#[derive(Debug)]
struct Judged {
    updated_at: String,
    /// 只因每小時的額度用完而略過：額度恢復後要再查
    limited: bool,
}

/// label 觸發的 MR：最新的 commit 至少穩定這麼久才審 (連續 push 時不重複審查)
pub const SETTLE_MS: i64 = 10 * 60 * 1000;
/// label 觸發：每小時最多交出的任務數
pub const LABEL_TASKS_PER_HOUR: usize = 20;
const HOUR_MS: i64 = 60 * 60 * 1000;

/// 上限：記憶與每次回報的略過筆數
const MAX_MEMORY: usize = 10_000;
pub const MAX_SKIPPED_REPORT: usize = 100;

fn skipped(todo: &Todo, reason: Reason) -> Skipped {
    let kind = match todo.target_type.as_str() {
        "MergeRequest" => "mr",
        "Issue" => "issue",
        _ => "other",
    };
    Skipped {
        todo_id: todo.id,
        reason,
        kind,
        project: clean(&todo.project.path_with_namespace, 255, true),
        iid: todo.target.iid,
        user: clean(&todo.author.username, 255, true),
    }
}

/// 略過的原因每個 To-Do 只回報一次。
fn report(reported: &mut HashSet<u64>, out: &mut Outcome, todo: &Todo, reason: Reason) {
    if reported.insert(todo.id) && out.skipped.len() < MAX_SKIPPED_REPORT {
        out.skipped.push(skipped(todo, reason));
    }
}

/// 一次輪詢：符合條件的新任務；不符合的 To-Do 留在 GitLab，原因只回報一次。
pub async fn poll_once(gl: &GitLab, cfg: &Init, mem: &mut Memory) -> Result<Outcome, String> {
    mem.trim();
    let todos = gl.todos().await?;
    let mut out = Outcome {
        todos: todos.len(),
        ..Default::default()
    };
    for todo in &todos {
        if mem.rejected.contains(&todo.id) {
            continue;
        }
        let kind = match candidate(todo, cfg) {
            Ok(k) => k,
            Err(r) => {
                report(&mut mem.reported, &mut out, todo, r);
                if r.dismissed() {
                    out.dismiss.push(todo.id);
                }
                continue;
            }
        };
        // 一個專案查不到 (403、5xx) 不影響其他 To-Do；下次輪詢再試
        let checked = async {
            let level = gl.access_level(todo.project.id, todo.author.id).await?;
            if !level.is_some_and(|l| l >= DEVELOPER) {
                return Ok(Err(Reason::Role));
            }
            let target = target(gl, kind, todo.project.id, todo.target.iid).await?;
            // 機密 Issue：agent 的 clone 讀不到，任務必定失敗 (與 label 觸發相同)
            Ok::<_, String>(if target.confidential {
                Err(Reason::Confidential)
            } else if creator_allowed(cfg, kind, &target.creator) {
                Ok(target)
            } else {
                Err(Reason::UntrustedCreator)
            })
        };
        match checked.await {
            Ok(Ok(target)) => out.tasks.push(new_task(todo, kind, &target, cfg)),
            Ok(Err(r)) => {
                mem.rejected.insert(todo.id);
                report(&mut mem.reported, &mut out, todo, r);
                if r.dismissed() {
                    out.dismiss.push(todo.id);
                }
            }
            Err(e) => eprintln!("oberon: To-Do {}: {e}", todo.id),
        }
    }
    Ok(out)
}

/// label 觸發的任務與它的鍵 (core 確認後以 [`Memory::delivered`] 記住)。
pub struct LabelTask {
    pub task: NewTask,
    pub key: String,
}

/// label 觸發的一輪：範圍內開啟中、帶有觸發 label 的 MR 與 Issue。
/// 觸發者為最後一次加上這個 label 的人 (須在 trigger_users、Developer 以上，且晚於 `since`)；
/// MR 依 commit、Issue 依加 label 的事件只產生一個任務。
pub async fn poll_labels(
    gl: &GitLab,
    cfg: &Init,
    mem: &mut Memory,
    now_ms: i64,
) -> Result<(Vec<LabelTask>, Vec<Skipped>), String> {
    let mut tasks: Vec<LabelTask> = Vec::new();
    let mut skipped = Vec::new();
    while mem.recent.front().is_some_and(|t| now_ms - t >= HOUR_MS) {
        mem.recent.pop_front();
    }
    // 專案路徑每輪重新查詢：改名或移到排除的群組後，範圍依新的路徑判斷
    mem.paths.clear();
    for kind in [Kind::Mr, Kind::Issue] {
        let label = &cfg.kind(kind).label;
        if !cfg.handles(kind) || label.is_empty() {
            continue;
        }
        let scope = &cfg.scope;
        let mut targets: Vec<String> = scope.groups.iter().map(|g| format!("groups/{}", encode(g))).collect();
        targets.extend(scope.project_ids.iter().map(|id| format!("projects/{id}")));
        targets.extend(scope.project_paths.iter().map(|p| format!("projects/{}", encode(p))));
        let mut seen = HashSet::new();
        for target in targets {
            // 一個群組或專案查不到 (403、5xx) 不影響其他範圍；下次輪詢再試
            let items = match gl.labeled(kind, &target, label).await {
                Ok(items) => items,
                Err(e) => {
                    eprintln!("oberon: label poll {target}: {e}");
                    continue;
                }
            };
            for it in items {
                if !seen.insert((it.project_id, it.iid)) {
                    continue;
                }
                // 這一輪已交出的也算進每小時上限
                match label_candidate(gl, cfg, mem, kind, &it, now_ms, tasks.len()).await {
                    Ok(Some(t)) => tasks.push(t),
                    Ok(None) => {}
                    Err((key, reason)) => {
                        if mem.label_reported.insert(key) && skipped.len() < MAX_SKIPPED_REPORT {
                            skipped.push(labeled_skip(kind, &it, mem, reason));
                        }
                    }
                }
            }
        }
    }
    Ok((tasks, skipped))
}

fn labeled_skip(kind: Kind, it: &crate::gitlab::Labeled, mem: &Memory, reason: Reason) -> Skipped {
    Skipped {
        todo_id: 0,
        reason,
        kind: kind.as_str(),
        project: clean(
            mem.paths.get(&it.project_id).map(String::as_str).unwrap_or(""),
            255,
            true,
        ),
        iid: it.iid,
        user: String::new(),
    }
}

/// 一個帶 label 的 MR 或 Issue：`Ok(Some)` 交給 core、`Ok(None)` 不處理也不回報 (等待中、已交出)、
/// `Err((鍵, 原因))` 略過並回報 (每個鍵一次)。
async fn label_candidate(
    gl: &GitLab,
    cfg: &Init,
    mem: &mut Memory,
    kind: Kind,
    it: &crate::gitlab::Labeled,
    now_ms: i64,
    issued: usize,
) -> Result<Option<LabelTask>, (String, Reason)> {
    let label = &cfg.kind(kind).label;
    let base = format!("{}/{}/{}", kind.as_str(), it.project_id, it.iid);
    if it.iid == 0 || !it.labels.iter().any(|l| l.eq_ignore_ascii_case(label)) {
        return Ok(None);
    }
    let path = match mem.paths.get(&it.project_id) {
        Some(p) => p.clone(),
        None => match gl.project(it.project_id).await {
            Ok(p) => {
                mem.paths.insert(it.project_id, p.path_with_namespace.clone());
                p.path_with_namespace
            }
            Err(e) => {
                eprintln!("oberon: {base}: {e}");
                return Ok(None);
            }
        },
    };
    if !cfg.scope.contains(it.project_id, &path) {
        return Err((base, Reason::Scope));
    }
    if it
        .labels
        .iter()
        .any(|l| l.eq_ignore_ascii_case(crate::config::SKIP_LABEL))
    {
        return Err((format!("{base}/skip"), Reason::Excluded));
    }
    if kind == Kind::Mr && it.draft {
        return Err((format!("{base}/draft"), Reason::Draft));
    }
    if kind == Kind::Issue && it.confidential {
        return Err((base, Reason::Confidential));
    }
    let sha = match kind {
        Kind::Mr => match it.sha.as_deref().filter(|s| crate::git::valid_sha(s)) {
            Some(s) => Some(s.to_string()),
            None => return Ok(None),
        },
        Kind::Issue => None,
    };
    // MR：最新的 commit 穩定一段時間才審
    if let Some(sha) = &sha {
        let first = *mem.first_seen.entry(format!("{base}/{sha}")).or_insert(now_ms);
        if now_ms - first < SETTLE_MS {
            return Ok(None);
        }
    }
    // MR 的鍵只看 commit：處理過的不必再查 label 事件
    let mr_key = sha.as_ref().map(|sha| format!("{base}/{sha}"));
    let known = |mem: &Memory, key: &str| mem.delivered.contains(key) || mem.label_rejected.contains(key);
    if mr_key.as_deref().is_some_and(|k| known(mem, k)) {
        return Ok(None);
    }
    // 上次查過、之後沒有變動 (加或移除 label 都會更新 `updated_at`)：結果相同，不重查
    let full = mem.recent_tasks() + issued >= LABEL_TASKS_PER_HOUR;
    let item_key = mr_key.clone().unwrap_or_else(|| base.clone());
    if !it.updated_at.is_empty()
        && mem
            .judged
            .get(&item_key)
            .is_some_and(|j| j.updated_at == it.updated_at && (!j.limited || full))
    {
        return Ok(None);
    }
    let judge = |mem: &mut Memory, limited: bool| {
        let updated_at = it.updated_at.clone();
        mem.judged.insert(item_key.clone(), Judged { updated_at, limited });
    };
    let events = match gl.label_events(kind, it.project_id, it.iid).await {
        Ok(e) => e,
        Err(e) => {
            eprintln!("oberon: {base}: {e}");
            return Ok(None);
        }
    };
    // 紀錄不完整時無法確認最新的事件是誰做的 (較新的會在後面被截掉)：不處理
    if !crate::gitlab::listing_complete(events.len()) {
        judge(mem, false);
        return Err((format!("{base}/events"), Reason::TooManyEvents));
    }
    // 這個 label 最新的事件 (加或移除) 必須是「加上」：移除後就不再算觸發
    let Some(ev) = events
        .iter()
        .filter(|e| e.label.as_ref().is_some_and(|l| l.name.eq_ignore_ascii_case(label)))
        .max_by_key(|e| e.id)
        .filter(|e| e.action == "add")
    else {
        return Ok(None);
    };
    let key = mr_key.unwrap_or_else(|| format!("{base}/ev{}", ev.id));
    if known(mem, &key) {
        judge(mem, false);
        return Ok(None);
    }
    let Some(user) = ev.user.clone() else {
        return Ok(None);
    };
    if !cfg.can_trigger(kind, &user.username) {
        judge(mem, false);
        return Err((key, Reason::UntrustedTrigger));
    }
    if !time::parse_rfc3339(&ev.created_at).is_some_and(|ms| ms >= cfg.since_ms()) {
        judge(mem, false);
        return Err((key, Reason::BeforeSince));
    }
    // 額度用完：不再查角色與變更數
    if full {
        judge(mem, true);
        return Err((format!("{key}/rate"), Reason::RateLimited));
    }
    let level = match gl.access_level(it.project_id, user.id).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("oberon: {base}: {e}");
            return Ok(None);
        }
    };
    if !level.is_some_and(|l| l >= DEVELOPER) {
        mem.label_rejected.insert(key.clone());
        return Err((key, Reason::Role));
    }
    if !creator_allowed(cfg, kind, &it.author.username) {
        mem.label_rejected.insert(key.clone());
        return Err((key, Reason::UntrustedCreator));
    }
    // MR 的大小由 core 依設定判斷 (gitlab.mr.max_changed_files、large_mr)
    let changes = if kind == Kind::Mr {
        match gl.merge_request(it.project_id, it.iid).await {
            Ok(d) => d.changes_count.map(|c| clean(&c, 16, true)),
            Err(e) => {
                eprintln!("oberon: {base}: {e}");
                return Ok(None);
            }
        }
    } else {
        None
    };
    Ok(Some(LabelTask {
        task: NewTask {
            source: "gitlab",
            kind: kind.as_str(),
            project_id: it.project_id,
            path: clean(&path, 255, true),
            iid: it.iid,
            note_id: None,
            todo_id: 0,
            author: clean(&user.username, 255, true),
            creator: clean(&it.author.username, 255, true),
            title: clean(&it.title, 150, true),
            web_url: safe_url(&it.web_url, cfg),
            label_event: Some(ev.id),
            mr_sha: sha.clone(),
            head_sha: sha,
            changes,
        },
        key,
    }))
}

impl Memory {
    /// 超過上限的集合各自清空。每小時的任務數 (`recent`，一小時後自動移除) 不清，否則上限會被繞過；
    /// 等待穩定的 commit (`first_seen`) 先移除已交出或已拒絕的，仍超過才清空 (否則已等過的要重新等)。
    fn trim(&mut self) {
        if self.first_seen.len() > MAX_MEMORY {
            let (delivered, rejected) = (&self.delivered, &self.label_rejected);
            self.first_seen
                .retain(|k, _| !delivered.contains(k) && !rejected.contains(k));
        }
        if self.first_seen.len() > MAX_MEMORY {
            self.first_seen.clear();
        }
        if self.judged.len() > MAX_MEMORY {
            self.judged.clear();
        }
        for set in [&mut self.rejected, &mut self.reported] {
            if set.len() > MAX_MEMORY {
                set.clear();
            }
        }
        for set in [
            &mut self.label_rejected,
            &mut self.label_reported,
            &mut self.delivered,
            &mut self.declined,
        ] {
            if set.len() > MAX_MEMORY {
                set.clear();
            }
        }
    }

    /// 收到新的 `init` 之後的記憶。同一個 GitLab 保留：
    /// - 已成為任務的 label 項目與每小時的額度：否則舊項目重新交給 core (都是已存在的任務) 會用完額度，
    ///   剛加上 label 的要等一小時
    /// - commit 第一次看到的時間：與設定無關，否則等待穩定的 MR 要從頭等
    pub fn renewed(self, same_gitlab: bool) -> Self {
        if !same_gitlab {
            return Self::default();
        }
        let Self {
            mut delivered,
            declined,
            recent,
            first_seen,
            ..
        } = self;
        delivered.retain(|k| !declined.contains(k));
        Self {
            delivered,
            recent,
            first_seen,
            ..Self::default()
        }
    }

    /// 最近一小時內計入額度的任務數
    pub fn recent_tasks(&self) -> usize {
        self.recent.len()
    }

    /// label 觸發的任務已交給 core；`skipped`：core 依設定略過，沒有成為任務。
    /// `new_at`：新任務的時間 (計入每小時的額度)，core 之前就有的為 `None`
    pub fn delivered(&mut self, key: String, skipped: bool, new_at: Option<i64>) {
        if skipped {
            self.declined.insert(key.clone());
        }
        self.delivered.insert(key);
        self.recent.extend(new_at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::tests::sample;
    use crate::gitlab::{TodoProject, TodoTarget, User};

    #[test]
    fn since_is_inclusive_to_the_millisecond() {
        let cfg = sample(); // since = 2026-11-01T00:00:00Z
        let at = |t: &str| candidate(&todo("Issue", "assigned", 7, "alice", t), &cfg);
        assert_eq!(at("2026-11-01T00:00:00Z"), Ok(Kind::Issue), "exactly since");
        assert_eq!(at("2026-11-01T00:00:00.000Z"), Ok(Kind::Issue));
        assert_eq!(at("2026-10-31T23:59:59.999Z"), Err(Reason::BeforeSince), "1 ms before");
        assert_eq!(at("2026-11-01T00:00:00.001Z"), Ok(Kind::Issue));
        assert_eq!(
            at("2026-11-01T08:00:00+08:00"),
            Ok(Kind::Issue),
            "same instant, other offset"
        );
        assert_eq!(at("2026-11-01T07:59:59+08:00"), Err(Reason::BeforeSince));
        assert_eq!(at("not a time"), Err(Reason::BeforeSince), "fail closed");
        assert_eq!(at(""), Err(Reason::BeforeSince));
    }

    fn todo(target: &str, action: &str, project: u64, author: &str, created: &str) -> Todo {
        Todo {
            id: 1,
            action_name: action.into(),
            author: User {
                id: 5,
                username: author.into(),
            },
            target_type: target.into(),
            target: TodoTarget {
                iid: 3,
                title: "fix\u{1b}[2J bug\n".into(),
            },
            project: TodoProject {
                id: project,
                path_with_namespace: if project == 7 { "g/p".into() } else { "other/p".into() },
            },
            created_at: created.into(),
            target_url: "https://gitlab.example.com/g/p/-/merge_requests/3#note_99".into(),
        }
    }

    /// 各觸發各自開關：關掉的 To-Do 為 trigger_off；@ 含 directly_addressed；名稱變形不算開啟
    #[test]
    fn triggers_can_be_turned_off_one_by_one() {
        let t = "2026-11-02T00:00:00Z";
        let mut cfg = sample();
        cfg.mr.triggers = vec!["mention".into()];
        cfg.issue.triggers = vec![];
        assert_eq!(
            candidate(&todo("MergeRequest", "review_requested", 7, "alice", t), &cfg),
            Err(Reason::TriggerOff)
        );
        assert_eq!(
            candidate(&todo("MergeRequest", "mentioned", 7, "alice", t), &cfg),
            Ok(Kind::Mr)
        );
        assert_eq!(
            candidate(&todo("MergeRequest", "directly_addressed", 7, "alice", t), &cfg),
            Ok(Kind::Mr)
        );
        for a in ["assigned", "mentioned", "directly_addressed"] {
            assert_eq!(
                candidate(&todo("Issue", a, 7, "alice", t), &cfg),
                Err(Reason::TriggerOff)
            );
        }
        cfg.mr.triggers = vec!["reviewer".into()];
        assert_eq!(
            candidate(&todo("MergeRequest", "review_requested", 7, "alice", t), &cfg),
            Ok(Kind::Mr)
        );
        assert_eq!(
            candidate(&todo("MergeRequest", "mentioned", 7, "alice", t), &cfg),
            Err(Reason::TriggerOff)
        );
        // 名稱變形、未知名稱在 init 驗證時拒絕
        for bad in ["Reviewer", "mention ", "review_requested", "label"] {
            cfg.mr.triggers = vec![bad.into()];
            assert!(cfg.validate().is_err(), "{bad}");
        }
        cfg.mr.triggers = vec!["mention".into(); 4];
        assert!(cfg.validate().is_err());
    }

    /// 依設定確定不處理的 To-Do 標為 done；GitLab 上可能改變的 (角色、機密)、啟用前的、暫時的 (限流) 不標
    #[test]
    fn only_definitive_reasons_dismiss_the_todo() {
        use Reason::*;
        for r in [Action, Disabled, TriggerOff, Scope, UntrustedTrigger, UntrustedCreator] {
            assert!(r.dismissed(), "{r:?}");
        }
        for r in [
            BeforeSince,
            Role,
            Draft,
            Excluded,
            Confidential,
            RateLimited,
            TooManyEvents,
        ] {
            assert!(!r.dismissed(), "{r:?}");
        }
    }

    #[test]
    fn only_whitelisted_recent_reviews_and_issues() {
        let cfg = sample();
        let t = "2026-11-02T00:00:00Z";
        assert_eq!(
            candidate(&todo("MergeRequest", "review_requested", 7, "alice", t), &cfg),
            Ok(Kind::Mr)
        );
        assert_eq!(
            candidate(&todo("MergeRequest", "mentioned", 7, "Alice", t), &cfg),
            Ok(Kind::Mr)
        );
        assert_eq!(
            candidate(&todo("Issue", "assigned", 7, "alice", t), &cfg),
            Ok(Kind::Issue)
        );
        for (target, action, project, author, created, reason) in [
            ("MergeRequest", "approval_required", 7, "alice", t, Reason::Action),
            ("Commit", "mentioned", 7, "alice", t, Reason::Action),
            ("MergeRequest", "review_requested", 8, "alice", t, Reason::Scope),
            (
                "MergeRequest",
                "review_requested",
                7,
                "mallory",
                t,
                Reason::UntrustedTrigger,
            ),
            (
                "MergeRequest",
                "review_requested",
                7,
                "uran-bot",
                t,
                Reason::UntrustedTrigger,
            ),
            (
                "MergeRequest",
                "review_requested",
                7,
                "URAN-BOT",
                t,
                Reason::UntrustedTrigger,
            ),
            (
                "MergeRequest",
                "review_requested",
                7,
                "alice",
                "2026-10-31T23:59:59Z",
                Reason::BeforeSince,
            ),
            (
                "MergeRequest",
                "review_requested",
                7,
                "alice",
                "garbage",
                Reason::BeforeSince,
            ),
        ] {
            assert_eq!(
                candidate(&todo(target, action, project, author, created), &cfg),
                Err(reason),
                "{target} {action} {project} {author} {created}"
            );
        }
    }

    /// bot 帳號自己觸發：在 (這一類的) 信任名單內才算；類型自己的名單取代全域的
    #[test]
    fn bot_and_per_kind_trust() {
        let mut cfg = sample();
        let t = "2026-11-02T00:00:00Z";
        let bot = cfg.bot_username.clone();
        assert_eq!(
            candidate(&todo("MergeRequest", "review_requested", 7, &bot, t), &cfg),
            Err(Reason::UntrustedTrigger)
        );
        cfg.mr.trigger_users = Some(vec![bot.clone(), "alice".into()]);
        assert_eq!(
            candidate(&todo("MergeRequest", "review_requested", 7, &bot, t), &cfg),
            Ok(Kind::Mr)
        );
        // Issue 沒有自己的名單：用全域的 (沒有 bot)
        assert_eq!(
            candidate(&todo("Issue", "assigned", 7, &bot, t), &cfg),
            Err(Reason::UntrustedTrigger)
        );
        cfg.issue.trigger_users = Some(vec!["mallory".into()]);
        assert_eq!(
            candidate(&todo("Issue", "assigned", 7, "mallory", t), &cfg),
            Ok(Kind::Issue)
        );
        assert_eq!(
            candidate(&todo("Issue", "assigned", 7, "alice", t), &cfg),
            Err(Reason::UntrustedTrigger)
        );
        assert!(creator_allowed(&cfg, Kind::Issue, "mallory") && !creator_allowed(&cfg, Kind::Issue, "alice"));
    }

    /// 信任的使用者 (內容可信) 不能觸發：@bot、directly_addressed、reviewer、指派都不成為任務；
    /// 只差 ASCII 大小寫的觸發者仍是同一人，外觀相近的字元不是；類型的名單為空時這一類沒有人
    #[test]
    fn only_triggers_can_trigger() {
        let mut cfg = sample();
        let t = "2026-11-02T00:00:00Z";
        cfg.trusted_users = vec!["carol".into()];
        for (target, action) in [
            ("MergeRequest", "mentioned"),
            ("MergeRequest", "directly_addressed"),
            ("MergeRequest", "review_requested"),
            ("Issue", "assigned"),
            ("Issue", "mentioned"),
        ] {
            assert_eq!(
                candidate(&todo(target, action, 7, "carol", t), &cfg),
                Err(Reason::UntrustedTrigger),
                "{target} {action}"
            );
            assert!(
                candidate(&todo(target, action, 7, "ALICE", t), &cfg).is_ok(),
                "{target} {action}"
            );
            for fake in ["\u{0430}lice", "alice ", "a1ice", "alice\u{200b}"] {
                assert_eq!(
                    candidate(&todo(target, action, 7, fake, t), &cfg),
                    Err(Reason::UntrustedTrigger),
                    "{fake:?}"
                );
            }
        }
        assert!(creator_allowed(&cfg, Kind::Mr, "CAROL"), "trusted content");
        cfg.mr.trigger_users = Some(vec![]);
        assert_eq!(
            candidate(&todo("MergeRequest", "mentioned", 7, "alice", t), &cfg),
            Err(Reason::UntrustedTrigger)
        );
        assert!(candidate(&todo("Issue", "mentioned", 7, "alice", t), &cfg).is_ok());
    }

    #[test]
    fn task_fields_are_bounded_and_clean() {
        let cfg = sample();
        let mut t = todo("MergeRequest", "mentioned", 7, "alice", "2026-11-02T00:00:00Z");
        let bob = Target {
            creator: "bob".into(),
            changes: Some("12".into()),
            sha: Some("a".repeat(40)),
            confidential: false,
        };
        let n = new_task(&t, Kind::Mr, &bob, &cfg);
        assert_eq!(
            (n.changes.as_deref(), n.mr_sha.as_deref()),
            (Some("12"), Some("a".repeat(40).as_str()))
        );
        assert_eq!((n.path.as_str(), n.creator.as_str()), ("g/p", "bob"));
        assert_eq!(n.title, "fix[2J bug ");
        assert_eq!(n.note_id, Some(99));
        assert!(n.web_url.starts_with("https://gitlab.example.com/"));
        t.target_url = "https://evil.example/phish".into();
        assert_eq!(new_task(&t, Kind::Mr, &bob, &cfg).web_url, "");
        t.target.title = "x".repeat(1000);
        assert_eq!(new_task(&t, Kind::Mr, &bob, &cfg).title.len(), 150);
    }

    #[test]
    fn scope_and_creators() {
        let mut cfg = sample();
        let t = "2026-11-02T00:00:00Z";
        // 群組範圍：路徑在 team 底下
        let mut td = todo("MergeRequest", "mentioned", 99, "alice", t);
        td.project.path_with_namespace = "team/app".into();
        assert_eq!(candidate(&td, &cfg), Ok(Kind::Mr));
        // 範圍外
        let mut td = todo("Issue", "mentioned", 99, "alice", t);
        td.project.path_with_namespace = "teamx/app".into();
        assert_eq!(candidate(&td, &cfg), Err(Reason::Scope));
        cfg.allow.process_issue = false;
        assert_eq!(
            candidate(&todo("Issue", "assigned", 7, "alice", t), &cfg),
            Err(Reason::Disabled),
            "off"
        );
        // 建立者
        assert!(creator_allowed(&cfg, Kind::Mr, "Alice"));
        assert!(!creator_allowed(&cfg, Kind::Mr, "mallory"));
        cfg.mr.allow_untrusted_creators = true;
        assert!(creator_allowed(&cfg, Kind::Mr, "mallory"));
        assert!(!creator_allowed(&cfg, Kind::Issue, "mallory"));
    }

    /// 一個集合超過上限只清它自己：每小時上限的計數與等待中的 commit 保留
    #[test]
    fn memory_trim_keeps_rate_limit_and_waiting_commits() {
        let mut m = Memory::default();
        m.rejected.extend(0..=MAX_MEMORY as u64);
        m.reported.insert(1);
        for i in 0..LABEL_TASKS_PER_HOUR {
            m.delivered(format!("mr/7/{i}/{}", "a".repeat(40)), false, Some(1000));
        }
        m.first_seen.insert("mr/7/1/b".into(), 5);
        m.trim();
        assert!(m.rejected.is_empty(), "over the limit");
        assert_eq!(m.reported.len(), 1);
        assert_eq!(m.recent.len(), LABEL_TASKS_PER_HOUR, "rate limit is kept");
        assert_eq!(m.delivered.len(), LABEL_TASKS_PER_HOUR);
        assert_eq!(m.first_seen.get("mr/7/1/b"), Some(&5));
        // first_seen 超過：先移除已交出的
        for i in 0..MAX_MEMORY {
            m.first_seen.insert(format!("mr/7/{i}/{}", "a".repeat(40)), 1);
        }
        m.trim();
        assert_eq!(m.first_seen.len(), MAX_MEMORY - LABEL_TASKS_PER_HOUR + 1);
        assert_eq!(m.first_seen.get("mr/7/1/b"), Some(&5), "still waiting");
        // 仍超過：清空
        for i in 0..=MAX_MEMORY {
            m.first_seen.insert(format!("x/{i}"), 1);
        }
        m.trim();
        assert!(m.first_seen.is_empty());
        assert_eq!(m.recent.len(), LABEL_TASKS_PER_HOUR);
    }

    /// 重新 init：同一個 GitLab 保留已成為任務的 label 項目與額度，core 略過的與其他判斷重來；換了 GitLab 全部重來
    #[test]
    fn renewed_memory_keeps_delivered_labels() {
        let fill = || {
            let mut m = Memory::default();
            m.rejected.insert(1);
            m.label_rejected.insert("r".into());
            m.first_seen.insert("mr/7/1/a".into(), 5);
            m.judged.insert(
                "mr/7/1/a".into(),
                Judged {
                    updated_at: "t".into(),
                    limited: false,
                },
            );
            m.delivered("task".into(), false, Some(1000));
            m.delivered("skipped".into(), true, Some(2000));
            m
        };
        let m = fill().renewed(true);
        assert_eq!(m.delivered, HashSet::from(["task".to_string()]));
        assert_eq!(m.recent, [1000, 2000], "the hourly limit is not reset");
        assert_eq!(m.first_seen.get("mr/7/1/a"), Some(&5), "the settling time goes on");
        assert!(m.rejected.is_empty() && m.label_rejected.is_empty() && m.declined.is_empty());
        assert!(m.judged.is_empty(), "the settings may have changed");
        let m = fill().renewed(false);
        assert!(m.delivered.is_empty() && m.recent.is_empty() && m.first_seen.is_empty());
    }

    #[test]
    fn note_ids() {
        assert_eq!(note_id("https://g/x#note_12"), Some(12));
        for bad in [
            "https://g/x",
            "https://g/x#note_",
            "https://g/x#note_1a",
            "https://g/x#note_-1",
            "https://g/x#note_99999999999999999999999",
        ] {
            assert_eq!(note_id(bad), None, "{bad}");
        }
    }
}
