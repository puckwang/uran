//! core daemon (`uran daemon`，由 `uran start` 在背景啟動，`uran stop`、`uran down` 停止)：管控 Task List。
//!
//! 兩條控制通道，都是 `<engine> exec -i <容器> <程式> control` 的 stdio，一行一個 JSON：
//! - miranda (`moons/miranda/docs/protocol.md`)：agent 的 MCP 請求。miranda 在 agent 連得到的網路上，
//!   所以每個請求都當作不可信資料：嚴格 schema、大小上限、agent 名稱檢查，狀態轉換由 [`Store`] 把關。
//! - oberon (`moons/oberon/docs/protocol.md`，GitLab 啟用時)：GitLab 的新任務、`checkout`、`comment`。見 [`super::oberon`]。
//!
//! 兩條通道各自一個 thread、各自的 SQLite 連線；exec 結束 (容器重啟、引擎重啟) 時以 backoff 重新連線。

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use std::sync::Arc;

use super::oberon::{self, Oberon};
use super::{Context, agent};
use crate::config::GitlabConfig;
use crate::error::{Error, Result};
use crate::lock::{self, Lock};
use crate::sanitize::{self, Policy};
use crate::secrets;
use crate::tasks::{MAX_RESULT, Status, Store, Task};

/// daemon 的 pid 鎖
pub const PID_FILE: &str = "state/daemon.pid";
/// daemon 的 stdout、stderr
pub const LOG_FILE: &str = "state/daemon.log";
pub const MIRANDA: &str = "uran-miranda";
/// 控制通道一行的上限 (與 miranda 相同)
pub const MAX_LINE: usize = 1024 * 1024;
const MAX_BACKOFF: u64 = 30;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    /// 回覆用的 id 在 [`handle_line`] 先取出；這裡只確保它存在且是數字
    #[serde(rename = "id")]
    _id: u64,
    op: String,
    agent: String,
    #[serde(default)]
    args: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListArgs {
    /// `mr`、`issue`、`repo` (clone 建立的) 或 `user`
    #[serde(default)]
    kind: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FetchArgs {
    id: i64,
    /// 另寫不在 trusted_users 的人寫的內容 (`CONTEXT-untrusted.md`)
    #[serde(default)]
    include_untrusted: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClaimArgs {
    id: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CloneArgs {
    /// 數字 id 或 `group/project`
    project: String,
    /// 綁定的任務 (省略時建立一個 clone 任務)
    #[serde(default)]
    id: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseArgs {
    lease: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommentArgs {
    id: i64,
    body: String,
    /// 不回在觸發的 thread，另發一則新留言
    #[serde(default)]
    new_thread: bool,
    /// 程式碼行上的留言 (MR)：檔案路徑、行號、`new` (預設) 或 `old`
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    line: Option<u64>,
    #[serde(default)]
    side: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewArgs {
    id: i64,
    /// `approve`、`unapprove`、`request_changes`
    action: String,
    /// `request_changes` 的說明
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    approval_id: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IssueUpdateArgs {
    id: i64,
    #[serde(default)]
    add_labels: Vec<String>,
    #[serde(default)]
    remove_labels: Vec<String>,
    /// `close` 或 `reopen`
    #[serde(default)]
    state: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkRepoArgs {
    /// agent 資料夾內的 repo (例：`work/my-app`)
    path: String,
    /// 數字 id 或 `group/project`
    project: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MrUpdateArgs {
    id: i64,
    /// 這個任務開的 MR (省略時為 MR 任務本身)
    #[serde(default)]
    mr: Option<u64>,
    #[serde(default)]
    add_reviewers: Vec<String>,
    #[serde(default)]
    remove_reviewers: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PushArgs {
    id: i64,
    /// agent 資料夾內的 repo (`gitlab/<group>/<project>/<n>/repo` 或 `/workspace/<agent>/...`)
    repo: String,
    branch: String,
    #[serde(default)]
    approval_id: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateMrArgs {
    id: i64,
    branch: String,
    #[serde(default)]
    target_branch: Option<String>,
    title: String,
    description: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovalArgs {
    approval_id: i64,
}

/// 處理請求需要的外部狀態：GitLab 設定、oberon 通道、留言的秘密比對清單。
#[derive(Default)]
pub struct Env {
    pub gitlab: GitlabConfig,
    pub oberon: Option<Arc<Oberon>>,
    /// 留言中不可出現的秘密 (bot token、API key 等)
    pub secrets: Vec<String>,
    /// 有設定卻讀不到的秘密 (權限、格式不對)：此時比對清單不完整，留言與 push 一律拒絕 (fail closed)
    pub secrets_error: Option<String>,
    /// 不可出現在給 agent 的錯誤訊息中的主機路徑 (資料目錄、`$HOME`)
    pub host_paths: Vec<String>,
}

impl Env {
    /// 留言與 push 用的秘密清單；有秘密讀不到時拒絕。
    fn secrets(&self) -> Result<&[String]> {
        match &self.secrets_error {
            Some(e) => Err(Error::new(e.clone())),
            None => Ok(&self.secrets),
        }
    }

    /// 給 agent (經 miranda) 的錯誤訊息：含主機路徑時只回通用訊息，完整內容寫進 daemon.log。
    fn agent_error(&self, e: Error) -> String {
        if self
            .host_paths
            .iter()
            .any(|p| !p.is_empty() && e.0.contains(p.as_str()))
        {
            dlog!("request failed: {}", sanitize::terminal_safe(&e.0));
            INTERNAL_ERROR.into()
        } else {
            e.0
        }
    }
}

/// 主機端的內部錯誤 (細節只在 daemon.log)
pub const INTERNAL_ERROR: &str = "internal error in the core daemon; the user can find the details in the daemon log";
/// 有秘密讀不到時給 agent 的訊息 (不含主機路徑)
pub const SECRETS_UNREADABLE: &str = "a configured secret cannot be read on the host, so GitLab comments and pushes are refused; \
     ask the user to fix it (`uran secret set <name>`, then `uran start`)";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CompleteArgs {
    id: i64,
    status: String,
    result: String,
}

/// 讀一行 (不含換行)；EOF 為 `None`；超過 `limit` 為錯誤 (位元組照實回傳，UTF-8 由呼叫端檢查)。
pub fn read_line<R: BufRead>(reader: &mut R, limit: usize) -> std::io::Result<Option<Vec<u8>>> {
    let mut buf = Vec::new();
    let n = reader.by_ref().take(limit as u64 + 1).read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(None);
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
    } else if buf.len() > limit {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "line too long"));
    }
    Ok(Some(buf))
}

fn summary(t: &Task) -> Value {
    json!({"id": t.id, "kind": task_kind(t), "title": t.title, "source": t.source, "untrusted": t.untrusted, "status": t.status, "claimed_by": t.claimed_by, "created": t.created})
}

/// 任務類型：GitLab 的 `mr`、`issue`、clone 的 `repo`，其他為 `user`
fn task_kind(t: &Task) -> &str {
    t.ext.as_ref().map_or("user", |e| e.kind.as_str())
}

/// GitLab 任務的狀態 label (`gitlab.state_labels`)：在背景請 oberon 換成 `agent::<state>`，失敗只寫 log
/// (不影響 agent 的請求)。不是 GitLab 任務或 oberon 未連線時不做。
fn notify_state(store: &Store, env: &Env, id: i64, state: &'static str) {
    if !env.gitlab.enabled || !env.gitlab.state_labels {
        return;
    }
    let Some(link) = env.oberon.clone() else { return };
    let Ok(Some(task)) = store.get(id) else { return };
    let Some(ext) = task.ext.filter(|e| e.kind != "repo") else {
        return;
    };
    std::thread::spawn(move || {
        let args = json!({"kind": ext.kind, "project_id": ext.project_id, "iid": ext.iid, "state": state});
        if let Err(e) = link.call("set_state", args, Duration::from_secs(30)) {
            dlog!(
                "gitlab: could not set the {state} label on task {id}: {}",
                sanitize::terminal_safe(&e.0)
            );
        }
    });
}

/// `uran auto` claim 後：處理中的狀態 (reviewing／working)。
pub(super) fn notify_claimed_state(store: &Store, env: &Env, id: i64) {
    notify_claimed(store, env, id);
}

/// `uran auto` 的 agent 沒有完成任務：needs-human。
pub(super) fn notify_failed_state(store: &Store, env: &Env, id: i64) {
    notify_state(store, env, id, "needs-human");
}

/// 回到處理中的狀態 (reviewing／working)。
fn notify_claimed(store: &Store, env: &Env, id: i64) {
    if let Ok(Some(t)) = store.get(id) {
        notify_state(store, env, id, oberon::state_of(&t));
    }
}

/// 保留中的大 MR (確認結果) 與使用者取消的任務：定期處理，把狀態與通知交給 oberon。
pub fn holds_once(store: &Store, cfg: &GitlabConfig, link: &Oberon) -> Result<()> {
    oberon::process_holds(store, cfg, &|ext, state, reply| {
        let mut args = json!({"kind": ext.kind, "project_id": ext.project_id, "iid": ext.iid, "state": state});
        if let Some(r) = reply {
            args["reply"] = json!(r);
            if let Some(n) = ext.note_id {
                args["reply_to"] = json!(n);
            }
        }
        match link.call("set_state", args, Duration::from_secs(60)) {
            Ok(_) => true,
            Err(e) => {
                dlog!(
                    "gitlab: could not mark {} !{} as {state} (will retry): {}",
                    sanitize::terminal_safe(&ext.path),
                    ext.iid,
                    sanitize::terminal_safe(&e.0)
                );
                false
            }
        }
    })
}

/// 這個 agent claim 中的外部任務 (checkout、comment 只能用在自己的任務上)。
fn own_external(store: &Store, id: i64, agent: &str) -> Result<crate::tasks::External> {
    let t = store
        .get(id)?
        .ok_or_else(|| Error::new(format!("task {id} does not exist")))?;
    if t.status != Status::Claimed || t.claimed_by.as_deref() != Some(agent) {
        return Err(Error::new(format!("task {id} is not claimed by {agent}")));
    }
    t.ext.ok_or_else(|| Error::new(format!("task {id} is not from GitLab")))
}

/// 這個 agent claim 中的 MR 或 Issue 任務 (clone 建立的 `repo` 任務只能 push 與開 MR)。
fn own_item(store: &Store, id: i64, agent: &str) -> Result<crate::tasks::External> {
    let ext = own_external(store, id, agent)?;
    if ext.kind == "repo" {
        return Err(Error::new(format!(
            "task {id} is a clone; only push and create_mr apply to it"
        )));
    }
    Ok(ext)
}

/// 給 oberon 的 slot (資料夾與上次交付的 commit)。
fn slot_json(s: &crate::tasks::Slot) -> Value {
    let mut v = json!({"dir": s.dir()});
    if let Some(h) = s.head.as_deref().filter(|h| valid_sha(h)) {
        v["base"] = json!(h);
    }
    v
}

/// 交付後：記下 commit、回傳權杖；有 bundle 時附上 agent 要執行的指令。
fn delivered(store: &Store, s: &crate::tasks::Slot, out: &mut Value) -> Result<()> {
    if let Some(h) = out.get("head").and_then(Value::as_str).filter(|h| valid_sha(h)) {
        store.set_slot_head(s.id, h)?;
    }
    out["lease"] = json!(s.lease);
    if out.get("bundle").and_then(Value::as_str).is_some() {
        out["update"] = json!(
            "cd into repo, then: git fetch ../update.bundle 'refs/remotes/origin/*:refs/remotes/origin/*' \
             (commit or push your own work first; then check out a branch from origin/target or origin/mr)"
        );
    }
    Ok(())
}

/// 類型對應的開關名稱 (`gitlab.allow.<名稱>`)
fn kind_switch(kind: &str) -> &'static str {
    if kind == "mr" { "review_mr" } else { "process_issue" }
}

/// `clone` 的專案參照：數字 id 或 `group/project` (oberon 另以 GitLab 的回應與範圍再檢查)。
fn valid_project_ref(p: &str) -> bool {
    (1..=255).contains(&p.len())
        && p.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/'))
        && p.split('/').all(|s| !s.is_empty() && s != "." && s != "..")
}

fn oberon_link(env: &Env) -> Result<&Oberon> {
    match &env.oberon {
        Some(o) if env.gitlab.enabled => Ok(o),
        _ => Err(Error::new(
            "GitLab is not enabled (uran config set gitlab.enabled true --yes)",
        )),
    }
}

fn args<T: for<'de> Deserialize<'de>>(v: Value) -> Result<T> {
    // 省略 args 等同空物件
    let v = if v.is_null() { json!({}) } else { v };
    serde_json::from_value(v).map_err(|e| Error::new(format!("invalid arguments: {e}")))
}

fn positive(id: i64) -> Result<i64> {
    if id >= 1 {
        Ok(id)
    } else {
        Err(Error::new("id must be >= 1"))
    }
}

/// 一次最多加或移除的 label 數 (與 oberon 相同)
const MAX_LABELS: usize = 20;
/// label 名稱的字元數上限 (與 miranda、oberon 相同)
const MAX_LABEL_CHARS: usize = 255;

/// issue_update 的 label 檢查：合計最多 [`MAX_LABELS`] 個 (0 個也可以，只改 state)。
fn check_labels(add: &[String], remove: &[String]) -> Result<()> {
    if add.len() + remove.len() > MAX_LABELS || !add.iter().chain(remove).all(|l| valid_label(l)) {
        return Err(Error::new(format!(
            "at most {MAX_LABELS} labels without commas or control characters"
        )));
    }
    Ok(())
}

fn valid_label(l: &str) -> bool {
    (1..=MAX_LABEL_CHARS).contains(&l.chars().count())
        && !l.contains(',')
        && !l.chars().any(|c| crate::sanitize::is_unsafe(c) || c == '\n')
}

/// 程式碼行上的留言的檔案路徑 (與 oberon 相同)。
fn valid_file_path(p: &str) -> bool {
    (1..=1024).contains(&p.len())
        && !p.starts_with('/')
        && !p.split('/').any(|s| s.is_empty() || s == "..")
        && !p
            .chars()
            .any(|c| crate::sanitize::is_unsafe(c) || c == '\n' || c == '\t')
}

/// 分支名稱 (與 oberon 相同的規則)。
pub fn valid_branch(b: &str) -> bool {
    (1..=255).contains(&b.len())
        && b.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b'/'))
        && !b.starts_with(['-', '/', '.'])
        && !b.ends_with(['/', '.'])
        && !b.ends_with(".lock")
        && !b.contains("..")
        && !b.contains("//")
        && !b.contains("/.")
        && !b.contains("/-")
}

/// agent 資料夾內的 repo 相對路徑：接受 `rel` 或 `/workspace/<agent>/rel`；每段為英數與 `._-`，不以 `.` 開頭。
fn agent_repo_rel(agent: &str, repo: &str) -> Result<String> {
    let prefix = format!("/workspace/{agent}/");
    let rel = repo.strip_prefix(&prefix).unwrap_or(repo).trim_end_matches('/');
    let ok = (1..=512).contains(&rel.len())
        && rel.split('/').all(|p| {
            !p.is_empty()
                && !p.starts_with('.')
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        });
    if ok {
        Ok(rel.to_string())
    } else {
        Err(Error::new(format!(
            "repo must be a folder inside /workspace/{agent}/ (for example gitlab/group/project/1/repo)"
        )))
    }
}

/// oberon 解析專案 (`purpose`：`None` 為 clone、`Some("link")` 為 link_repo) 後，core 再檢查一次範圍。
fn resolve_scoped_project(env: &Env, project: &str, purpose: Option<&str>) -> Result<(u64, String)> {
    let mut args = json!({"project": project});
    if let Some(p) = purpose {
        args["purpose"] = json!(p);
    }
    let p = oberon_link(env)?.call("resolve_project", args, oberon::COMMENT_TIMEOUT)?;
    let id = p.get("project_id").and_then(Value::as_u64).filter(|&i| i > 0);
    let path = p.get("path").and_then(Value::as_str).unwrap_or_default();
    match id {
        Some(id) if env.gitlab.contains(id, path) => Ok((id, path.to_string())),
        _ => Err(Error::new("project is not in the gitlab scope")),
    }
}

/// agent 持有的 `repo` 任務 (clone、link_repo 建立的)：任務鏈沿用這個 agent 手上最深的一層。
fn new_repo_task(store: &Store, agent: &str, project_id: u64, path: &str, title: &str, kind: &str) -> Result<i64> {
    let ext = crate::tasks::External {
        kind: "repo".into(),
        project_id,
        iid: 0,
        note_id: None,
        author: agent.into(),
        web_url: String::new(),
        path: path.into(),
        creator: agent.into(),
    };
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let key = format!(
        "{kind}:{agent}:{project_id}:{}:{}",
        crate::time::now_ms(),
        SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let chain = store.claimed_chain(agent)?;
    let id = store.add_claimed_external(title, &key, &ext, agent)?;
    store.set_chain(id, chain)?;
    Ok(id)
}

/// 留言前的檢查與清洗 (秘密整則拒絕；之後清洗並確認長度)。
fn clean_comment(env: &Env, kind: &str, text: &str) -> Result<String> {
    if text.trim().is_empty() || text.len() > sanitize::MAX_BYTES {
        return Err(Error::new(format!("text must be 1..={} bytes", sanitize::MAX_BYTES)));
    }
    // 含已知秘密或 key 形狀的整則拒絕 (不嘗試遮蔽)
    if sanitize::leaks_secret(text, env.secrets()?) {
        return Err(Error::new("refused: it looks like it contains a secret"));
    }
    let policy = Policy {
        // 可以 @ 的人：這個任務類型的信任名單
        mentions: env
            .gitlab
            .trusted_list(kind)
            .iter()
            .map(|a| a.to_ascii_lowercase())
            .collect(),
        gitlab_host: crate::config::gitlab_host(&env.gitlab.url)
            .unwrap_or_default()
            .to_string(),
    };
    check_sanitized_len(sanitize::sanitize_comment(text, &policy))
}

/// 跳脫後可能變長 (`<` → `&lt;` 最多 4 倍)：超過 oberon 的上限時清楚拒絕。
fn check_sanitized_len(body: String) -> Result<String> {
    if body.len() > MAX_SANITIZED_COMMENT {
        return Err(Error::new(
            "too long after sanitizing; shorten it or put code in fenced blocks",
        ));
    }
    Ok(body)
}

pub(super) fn valid_sha(h: &str) -> bool {
    h.len() == 40 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// 請求內容的 hash (核准綁定這個值)。
fn payload_hash(v: &Value) -> String {
    crate::assets::sha256_hex(v.to_string().as_bytes())
}

/// 需要核准時回給 agent 的內容。
fn pending(id: i64) -> Value {
    json!({
        "pending_approval": id,
        "message": format!("needs the user's approval: ask them to run `uran approval approve {id}`, then call this tool again with approval_id = {id} (check with approval_status)")
    })
}

/// Rabin–Karp rolling hash (mod 2^32，base 257)；與 oberon `push::rolling` 相同的定義。
fn rolling(b: &[u8]) -> u32 {
    b.iter().fold(0u32, |h, &x| h.wrapping_mul(257).wrapping_add(x as u32))
}

/// 核准通過後重送：讀回核准時記下的內部資料 (commit)，只限同一任務與 agent。
fn approved_detail(store: &Store, id: i64, task: i64, agent: &str) -> Result<String> {
    store
        .approval(id)?
        .filter(|ap| ap.task_id == task && ap.agent == agent)
        .map(|ap| ap.detail)
        .ok_or_else(|| Error::new("no such approval for this task"))
}

/// 秘密的指紋 (原文、hex、無 padding 的 base64)：oberon 用來掃描 push 的內容，不需要知道秘密本身。
fn secret_digests(secrets: &[String]) -> Vec<Value> {
    let mut out = Vec::new();
    for s in secrets.iter().filter(|s| s.len() >= 8) {
        let hex: String = s.bytes().map(|b| format!("{b:02x}")).collect();
        let b64 = sanitize::base64(s.as_bytes());
        for form in [s.as_str(), hex.as_str(), b64.trim_end_matches('=')] {
            out.push(json!({"len": form.len(), "rk": rolling(form.as_bytes()),
                "sha256": crate::assets::sha256_hex(form.as_bytes())}));
        }
    }
    out
}

fn dispatch(store: &Store, env: &Env, req: Request) -> Result<Value> {
    let agent = agent::parse_name(&req.agent)?;
    match req.op.as_str() {
        "list_tasks" => {
            let a: ListArgs = args(req.args)?;
            if a.kind
                .as_deref()
                .is_some_and(|k| !matches!(k, "mr" | "issue" | "repo" | "user"))
            {
                return Err(Error::new("kind must be mr, issue, repo or user"));
            }
            let mut out = Vec::new();
            for t in store.list_for(agent)? {
                if a.kind.as_deref().is_some_and(|k| k != task_kind(&t)) {
                    continue;
                }
                let mut v = summary(&t);
                let merged = store.merged_count(t.id)?;
                if merged > 0 {
                    // 進行中又有新的留言或觸發：重新 checkout 看最新的 CONTEXT.md
                    v["new_triggers"] = json!(merged);
                }
                out.push(v);
            }
            Ok(Value::Array(out))
        }
        "claim_task" => {
            let a: ClaimArgs = args(req.args)?;
            let id = positive(a.id)?;
            let claimed = store.claim(id, agent)?;
            notify_state(store, env, id, oberon::state_of(&claimed));
            Ok(json!(claimed))
        }
        "complete_task" => {
            let a: CompleteArgs = args(req.args)?;
            let status = match a.status.as_str() {
                "done" => Status::Done,
                "failed" => Status::Failed,
                _ => return Err(Error::new("status must be done or failed")),
            };
            if a.result.len() > MAX_RESULT {
                return Err(Error::new(format!("result is larger than {MAX_RESULT} bytes")));
            }
            let id = positive(a.id)?;
            store.complete(id, agent, status, &a.result)?;
            notify_state(
                store,
                env,
                id,
                if status == Status::Done { "done" } else { "needs-human" },
            );
            Ok(json!({"id": a.id, "status": status}))
        }
        "checkout" | "fetch_discussion" => {
            let a: FetchArgs = args(req.args)?;
            if req.op == "checkout" && a.include_untrusted {
                return Err(Error::new("include_untrusted is only for fetch_discussion"));
            }
            let id = positive(a.id)?;
            let ext = own_item(store, id, agent)?;
            env.gitlab
                .require(env.gitlab.handles(&ext.kind), kind_switch(&ext.kind))?;
            let link = oberon_link(env)?;
            let mut call = json!({"agent": agent, "kind": ext.kind, "project_id": ext.project_id, "iid": ext.iid});
            if req.op == "checkout" {
                if let Some(n) = ext.note_id {
                    call["note_id"] = json!(n);
                }
            } else if a.include_untrusted {
                call["include_untrusted"] = json!(true);
            }
            // MR 的 repo 放在這個任務持有的 slot (Issue 只有 CONTEXT.md，需要程式碼時用 clone)
            let slot = if req.op == "checkout" && ext.kind == "mr" {
                if !crate::config::valid_gitlab_path(&ext.path, 2) {
                    return Err(Error::new("task has no valid project path"));
                }
                let s = store.lease_slot(agent, ext.project_id, &ext.path, id)?;
                call["slot"] = slot_json(&s);
                Some(s)
            } else {
                None
            };
            let mut out = link.call(&req.op, call, oberon::CHECKOUT_TIMEOUT)?;
            if let Some(s) = &slot {
                delivered(store, s, &mut out)?;
            }
            store.event(id, agent, &req.op)?;
            Ok(out)
        }
        "clone" => {
            let a: CloneArgs = args(req.args)?;
            env.gitlab.require(env.gitlab.allow.clone, "clone")?;
            if !valid_project_ref(&a.project) {
                return Err(Error::new("project must be a numeric id or a group/project path"));
            }
            // 綁定的任務：指定時必須是自己 claim 的 GitLab 任務 (MR、Issue 或 clone 建立的)
            let bound = match a.id {
                Some(id) => {
                    let id = positive(id)?;
                    own_external(store, id, agent)?;
                    Some(id)
                }
                None => None,
            };
            let (project_id, path) = resolve_scoped_project(env, &a.project, None)?;
            let (task, created) = match bound {
                Some(id) => (id, false),
                None => (
                    new_repo_task(store, agent, project_id, &path, &format!("clone {path}"), "clone")?,
                    true,
                ),
            };
            let fail = |e: Error| {
                if created {
                    let _ = store.complete(task, agent, Status::Failed, "clone failed");
                }
                e
            };
            let slot = store.lease_slot(agent, project_id, &path, task).map_err(fail)?;
            let mut out = oberon_link(env)
                .and_then(|l| {
                    l.call(
                        "clone",
                        json!({"agent": agent, "project_id": project_id, "slot": slot_json(&slot)}),
                        oberon::CHECKOUT_TIMEOUT,
                    )
                })
                .map_err(fail)?;
            delivered(store, &slot, &mut out)?;
            out["id"] = json!(task);
            store.event(task, agent, &format!("clone {path}"))?;
            Ok(out)
        }
        "release_clone" => {
            let a: ReleaseArgs = args(req.args)?;
            if a.lease.len() != 32 || !a.lease.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Error::new("invalid lease"));
            }
            store.release_lease(agent, &a.lease)?;
            Ok(json!({"released": true}))
        }
        "comment" => {
            let a: CommentArgs = args(req.args)?;
            let ext = own_item(store, positive(a.id)?, agent)?;
            env.gitlab.require(env.gitlab.allow.comment, "comment")?;
            let body = clean_comment(env, &ext.kind, &a.body)?;
            let position = match (a.file, a.line) {
                (None, None) if a.side.is_none() => Value::Null,
                (Some(file), Some(line)) => {
                    if ext.kind != "mr" {
                        return Err(Error::new("line comments are only for merge requests"));
                    }
                    if !valid_file_path(&file) || line == 0 || line > 10_000_000 {
                        return Err(Error::new("invalid file or line"));
                    }
                    let side = a.side.unwrap_or_else(|| "new".into());
                    if side != "new" && side != "old" {
                        return Err(Error::new("side must be new or old"));
                    }
                    json!({"path": file, "line": line, "side": side})
                }
                _ => return Err(Error::new("file and line must be given together")),
            };
            let mut call = json!({"kind": ext.kind, "project_id": ext.project_id, "iid": ext.iid, "body": body});
            if let Some(n) = ext.note_id {
                // 新的 thread 或行上留言：觸發的 thread 是 internal 時 oberon 一律發 internal
                call["context_note"] = json!(n);
            }
            if !position.is_null() {
                call["position"] = position;
            } else if !a.new_thread
                && let Some(n) = ext.note_id
            {
                // 預設回在觸發的 thread (對話)
                call["reply_to"] = json!(n);
            }
            let out = oberon_link(env)?.call("comment", call, oberon::COMMENT_TIMEOUT)?;
            store.event(a.id, agent, "comment")?;
            Ok(out)
        }
        "review" => {
            let a: ReviewArgs = args(req.args)?;
            let ext = own_item(store, positive(a.id)?, agent)?;
            if ext.kind != "mr" {
                return Err(Error::new("review is only for merge requests"));
            }
            let link = oberon_link(env)?;
            match a.action.as_str() {
                "request_changes" => {
                    env.gitlab.require(env.gitlab.allow.comment, "comment")?;
                    let text = a.body.unwrap_or_else(|| "需要修改，詳見其他留言。".into());
                    let body = clean_comment(env, "mr", &format!("**要求修改**\n\n{text}"))?;
                    let out = link.call(
                        "comment",
                        json!({"kind": "mr", "project_id": ext.project_id, "iid": ext.iid, "body": body}),
                        oberon::COMMENT_TIMEOUT,
                    )?;
                    // 撤回 bot 先前的 approve (減少核准是安全的方向，不需核准)
                    if env.gitlab.allow.approve {
                        let _ = link.call(
                            "review",
                            json!({"project_id": ext.project_id, "iid": ext.iid, "action": "unapprove"}),
                            oberon::COMMENT_TIMEOUT,
                        );
                    }
                    store.event(a.id, agent, "review request_changes")?;
                    Ok(out)
                }
                action @ ("approve" | "unapprove") => {
                    env.gitlab.require(env.gitlab.allow.approve, "approve")?;
                    // 核准綁定 MR 目前的 HEAD：之後再有 push，核准不套用到使用者沒看過的 commit
                    let review_hash = |sha: &str| {
                        payload_hash(&json!({"op": "review", "task": a.id, "agent": agent, "action": action,
                            "project": ext.project_id, "iid": ext.iid, "sha": sha}))
                    };
                    let gate = format!("review {action}");
                    // gitlab.approval.approve = "auto"：不經核准，綁定當下的 HEAD
                    let approval_id = if a.approval_id.is_none() && env.gitlab.auto_approves("approve") {
                        None
                    } else {
                        Some(a.approval_id)
                    };
                    let Some(approval_id) = approval_id else {
                        let head = link.call(
                            "mr_head",
                            json!({"project_id": ext.project_id, "iid": ext.iid}),
                            oberon::COMMENT_TIMEOUT,
                        )?;
                        let sha = head
                            .get("sha")
                            .and_then(Value::as_str)
                            .filter(|h| valid_sha(h))
                            .ok_or_else(|| Error::new("oberon: invalid mr_head result"))?
                            .to_string();
                        let out = link.call(
                            "review",
                            json!({"project_id": ext.project_id, "iid": ext.iid, "action": action,
                                "expect_sha": sha}),
                            oberon::COMMENT_TIMEOUT,
                        )?;
                        store.event(a.id, "uran", &format!("auto-approved review {action} {sha}"))?;
                        store.event(a.id, agent, &format!("review {action}"))?;
                        return Ok(out);
                    };
                    match approval_id {
                        None => {
                            let head = link.call(
                                "mr_head",
                                json!({"project_id": ext.project_id, "iid": ext.iid}),
                                oberon::COMMENT_TIMEOUT,
                            )?;
                            let sha = head
                                .get("sha")
                                .and_then(Value::as_str)
                                .filter(|h| valid_sha(h))
                                .ok_or_else(|| Error::new("oberon: invalid mr_head result"))?;
                            let id = store.request_approval(
                                a.id,
                                agent,
                                &gate,
                                &review_hash(sha),
                                &format!("{action} MR !{} ({sha}) in {}", ext.iid, ext.path),
                                sha,
                            )?;
                            notify_state(store, env, a.id, "awaiting-approval");
                            Ok(pending(id))
                        }
                        Some(id) => {
                            let sha = approved_detail(store, id, a.id, agent)?;
                            store.consume(id, a.id, agent, &gate, &review_hash(&sha))?;
                            notify_claimed(store, env, a.id);
                            let out = link.call(
                                "review",
                                json!({"project_id": ext.project_id, "iid": ext.iid, "action": action,
                                    "expect_sha": sha}),
                                oberon::COMMENT_TIMEOUT,
                            )?;
                            store.event(a.id, agent, &format!("review {action}"))?;
                            Ok(out)
                        }
                    }
                }
                _ => Err(Error::new("action must be approve, unapprove or request_changes")),
            }
        }
        "issue_update" => {
            let a: IssueUpdateArgs = args(req.args)?;
            let ext = own_item(store, positive(a.id)?, agent)?;
            env.gitlab.require(env.gitlab.allow.issue_update, "issue_update")?;
            if ext.kind != "issue" {
                return Err(Error::new("issue_update is only for issues"));
            }
            check_labels(&a.add_labels, &a.remove_labels)?;
            if !matches!(a.state.as_deref(), None | Some("close") | Some("reopen")) {
                return Err(Error::new("state must be close or reopen"));
            }
            let mut call = json!({"project_id": ext.project_id, "iid": ext.iid,
                "add_labels": a.add_labels, "remove_labels": a.remove_labels});
            if let Some(st) = &a.state {
                call["state"] = json!(st);
            }
            let out = oberon_link(env)?.call("issue_update", call, oberon::COMMENT_TIMEOUT)?;
            store.event(a.id, agent, "issue_update")?;
            Ok(out)
        }
        "link_repo" => {
            let a: LinkRepoArgs = args(req.args)?;
            env.gitlab.require(env.gitlab.allow.push, "push")?;
            let rel = agent_repo_rel(agent, &a.path)?;
            // clone 的 slot 由 oberon 交付、綁定自己的專案：不能登記成別的專案
            // macOS 的 APFS 不分大小寫：GitLab/ 也是同一個資料夾
            if rel.split('/').next().is_some_and(|f| f.eq_ignore_ascii_case("gitlab")) {
                return Err(Error::new(
                    "path must be outside gitlab/ (clones are already linked to their project)",
                ));
            }
            if !valid_project_ref(&a.project) {
                return Err(Error::new("project must be a numeric id or a group/project path"));
            }
            let (project_id, path) = resolve_scoped_project(env, &a.project, Some("link"))?;
            let task = new_repo_task(
                store,
                agent,
                project_id,
                &path,
                &format!("link {rel} to {path}"),
                "link",
            )?;
            let slot = store.link_slot(agent, project_id, &path, task, &rel)?;
            store.event(task, agent, &format!("link_repo {rel} @{project_id}"))?;
            Ok(
                json!({"id": task, "repo": format!("/workspace/{agent}/{rel}"), "project_id": project_id,
                "project": path, "lease": slot.lease,
                "next": "push a branch with push {id, repo, branch}; then create_mr. An empty project or more than 50 commits / 50 MB needs the user's approval."}),
            )
        }
        "mr_update" => {
            let a: MrUpdateArgs = args(req.args)?;
            let ext = own_external(store, positive(a.id)?, agent)?;
            env.gitlab.require(env.gitlab.allow.mr_update, "mr_update")?;
            // MR 任務本身，或這個任務開的 MR (不能改其他 MR)
            let (project_id, iid) = match a.mr {
                None if ext.kind == "mr" => (ext.project_id, ext.iid),
                None => return Err(Error::new("mr is required (an MR this task created)")),
                Some(iid) if ext.kind == "mr" && iid == ext.iid => (ext.project_id, iid),
                Some(iid) => match store.created_mr(a.id, iid)? {
                    Some(p) => (p, iid),
                    None => return Err(Error::new("mr must be this task's MR or one it created")),
                },
            };
            let n = a.add_reviewers.len() + a.remove_reviewers.len();
            if n == 0 || n > 10 {
                return Err(Error::new("give 1..=10 reviewers to add or remove"));
            }
            // 只能加入這類的信任名單內的人或 bot 自己 (移除是安全的方向：只檢查格式)
            if !a
                .remove_reviewers
                .iter()
                .all(|u| crate::config::valid_gitlab_username(u))
            {
                return Err(Error::new("invalid reviewer name"));
            }
            for u in &a.add_reviewers {
                if !crate::config::valid_gitlab_username(u)
                    || !(env.gitlab.trusted_for("mr", u) || u.eq_ignore_ascii_case(&env.gitlab.bot_username))
                {
                    return Err(Error::new(format!(
                        "{} is not a trusted user or the bot",
                        sanitize::terminal_safe(&u.chars().take(64).collect::<String>())
                    )));
                }
            }
            let out = oberon_link(env)?.call(
                "mr_update",
                json!({"project_id": project_id, "iid": iid,
                    "add_reviewers": a.add_reviewers, "remove_reviewers": a.remove_reviewers}),
                oberon::COMMENT_TIMEOUT,
            )?;
            store.event(a.id, agent, &format!("mr_update {project_id}!{iid}"))?;
            Ok(out)
        }
        "push" => {
            let a: PushArgs = args(req.args)?;
            own_external(store, positive(a.id)?, agent)?;
            env.gitlab.require(env.gitlab.allow.push, "push")?;
            let repo = agent_repo_rel(agent, &a.repo)?;
            let prefix = &env.gitlab.branch_prefix;
            if !a.branch.starts_with(prefix.as_str()) || a.branch.len() <= prefix.len() || !valid_branch(&a.branch) {
                return Err(Error::new(format!(
                    "branch must start with {prefix:?} and be a valid name"
                )));
            }
            let secrets = env.secrets()?;
            // 只能推這個任務持有權杖的 clone；推到該 clone 的專案 (不一定是任務的專案)
            let slot = store
                .slot_for_repo(a.id, &repo)?
                .ok_or_else(|| Error::new("repo must be a clone this task holds (from checkout or clone)"))?;
            let project_id = slot.project_id;
            let link = oberon_link(env)?;
            let call = |allow_ci: bool, expect: Option<&str>| {
                let mut v = json!({"agent": agent, "project_id": project_id,
                    "repo": repo, "branch": a.branch, "secret_digests": secret_digests(secrets),
                    "allow_ci": allow_ci, "allow_large": allow_ci});
                if let Some(h) = expect {
                    v["expect_head"] = json!(h);
                }
                link.call("push", v, oberon::PUSH_TIMEOUT)
            };
            let push_hash = |head: &str| {
                payload_hash(
                    &json!({"op": "push", "task": a.id, "agent": agent, "project": project_id,
                    "repo": repo, "branch": a.branch, "head": head}),
                )
            };
            // 已核准 (改到 CI 設定)：只推核准時的 commit，一次呼叫
            if let Some(id) = a.approval_id {
                let head = approved_detail(store, id, a.id, agent)?;
                store.consume(id, a.id, agent, "push ci", &push_hash(&head))?;
                let out = call(true, Some(&head));
                // 核准已用掉：回到處理中 (成功或失敗都是)
                notify_claimed(store, env, a.id);
                let out = out?;
                store.event(a.id, agent, &format!("push {} @{project_id}", a.branch))?;
                return Ok(out);
            }
            let out = call(false, None)?;
            if out.get("needs_approval").and_then(Value::as_bool) != Some(true) {
                store.event(a.id, agent, &format!("push {} @{project_id}", a.branch))?;
                return Ok(out);
            }
            // 改到 CI 設定：需要使用者核准 (核准綁定這次的 commit)
            let head = out
                .get("head")
                .and_then(Value::as_str)
                .filter(|h| valid_sha(h))
                .ok_or_else(|| Error::new("oberon: invalid push result"))?;
            let strings = |key: &str| -> Vec<String> {
                out.get(key)
                    .and_then(Value::as_array)
                    .map(|v| v.iter().filter_map(Value::as_str).map(String::from).collect())
                    .unwrap_or_default()
            };
            // 原因：ci (改到 CI 設定)、initial (空專案的第一次 push)、large (超過 50 個 commit 或 50 MB)；
            // 舊版 oberon 沒有 reasons：只有 ci
            let mut reasons = strings("reasons");
            if reasons.is_empty() {
                reasons.push("ci".into());
            }
            if !reasons.iter().all(|r| matches!(r.as_str(), "ci" | "initial" | "large")) {
                return Err(Error::new("oberon: invalid push result"));
            }
            let ci_files = strings("ci_files");
            if reasons.iter().any(|r| r == "ci") && ci_files.is_empty() {
                return Err(Error::new("oberon: invalid push result"));
            }
            // gitlab.approval.push_ci = "auto"：只改到 CI 時不經核准 (空專案、超過上限仍要核准)，只推剛檢查過的 commit
            if reasons == ["ci"] && env.gitlab.auto_approves("push_ci") {
                let head = head.to_string();
                let pushed = call(true, Some(&head))?;
                store.event(a.id, "uran", &format!("auto-approved push ci {head}"))?;
                store.event(a.id, agent, &format!("push {} @{project_id}", a.branch))?;
                return Ok(pushed);
            }
            let commits = out.get("commits").and_then(Value::as_u64);
            let mut why = Vec::new();
            if reasons.iter().any(|r| r == "initial") {
                why.push("FIRST PUSH to an empty project (the branch becomes the default branch)".to_string());
            }
            if reasons.iter().any(|r| r == "large") {
                let mb = out.get("bytes").and_then(Value::as_u64).unwrap_or(0) / (1024 * 1024);
                why.push(format!(
                    "LARGE: more than 50 commits or 50 MB (about {mb} MB of new objects)"
                ));
            }
            let prefix = if why.is_empty() {
                String::new()
            } else {
                format!("{}; ", why.join("; "))
            };
            // CI 檔案清單的結尾 (… and N more) 一定放得下：扣掉前綴的長度
            let budget = crate::tasks::MAX_SUMMARY - prefix.chars().count();
            let summary = if ci_files.is_empty() {
                format!(
                    "push {} ({head}) to {}: {} commits",
                    a.branch,
                    sanitize::terminal_safe(&slot.path)
                        .chars()
                        .take(200)
                        .collect::<String>(),
                    commits.map_or("?".into(), |n| n.to_string())
                )
            } else {
                ci_push_summary(
                    budget,
                    &a.branch,
                    head,
                    &slot.path,
                    commits,
                    &ci_files,
                    &strings("ci_primary"),
                )
            };
            let summary = format!("{prefix}{summary}");
            let id = store.request_approval(a.id, agent, "push ci", &push_hash(head), &summary, head)?;
            notify_state(store, env, a.id, "awaiting-approval");
            Ok(pending(id))
        }
        "create_mr" => {
            let a: CreateMrArgs = args(req.args)?;
            let ext = own_external(store, positive(a.id)?, agent)?;
            env.gitlab.require(env.gitlab.allow.create_mr, "create_mr")?;
            // 開在 push 時的專案 (舊版的紀錄沒有專案：任務的專案)
            let project_id = match valid_branch(&a.branch).then(|| store.pushed_project(a.id, &a.branch)) {
                Some(Ok(Some(p))) => p.unwrap_or(ext.project_id),
                Some(Err(e)) => return Err(e),
                _ => {
                    return Err(Error::new(
                        "branch must be one you pushed for this task (use push first)",
                    ));
                }
            };
            if a.target_branch.as_deref().is_some_and(|t| !valid_branch(t)) {
                return Err(Error::new("invalid target_branch"));
            }
            let title: String = a
                .title
                .chars()
                .filter(|c| !crate::sanitize::is_unsafe(*c))
                .map(|c| if c.is_whitespace() { ' ' } else { c })
                .take(200)
                .collect();
            if title.trim().is_empty() || sanitize::leaks_secret(&title, env.secrets()?) {
                return Err(Error::new("invalid title"));
            }
            // 從 Issue 開的 MR：引用 Issue (不自動關閉)；路徑由 oberon 回報且已檢查格式
            let related = if ext.kind == "issue" && crate::config::valid_gitlab_path(&ext.path, 2) {
                format!("\n\nRelated to {}#{}", ext.path, ext.iid)
            } else {
                String::new()
            };
            let description = format!(
                "{}{related}\n\n---\n由 uran agent 產生",
                clean_comment(env, &ext.kind, &a.description)?
            );
            let mut call = json!({"project_id": project_id, "branch": a.branch,
                "title": title.trim(), "description": description});
            if let Some(t) = &a.target_branch {
                call["target_branch"] = json!(t);
            }
            let out = oberon_link(env)?.call("create_mr", call, oberon::COMMENT_TIMEOUT)?;
            store.event(a.id, agent, &format!("create_mr {}", a.branch))?;
            // 任務鏈：之後 bot 觸發這個 MR 的審查時，深度從這個任務接下去
            if let Some(iid) = out.get("iid").and_then(Value::as_u64) {
                store.event(a.id, "uran", &format!("created mr {project_id}!{iid}"))?;
            }
            Ok(out)
        }
        "approval_status" => {
            let a: ApprovalArgs = args(req.args)?;
            let ap = store
                .approval(positive(a.approval_id)?)?
                .filter(|ap| ap.agent == agent)
                .ok_or_else(|| Error::new("no such approval for this agent"))?;
            Ok(json!({"approval_id": ap.id, "status": ap.status, "action": ap.action, "expires": ap.expires}))
        }
        other => Err(Error::new(format!("unknown op {other:?}"))),
    }
}

/// 摘要中每個路徑最多顯示的字元數 (超過時以 `…` 標示)
const SUMMARY_PATH_CHARS: usize = 120;

/// 路徑以 Rust 字串常值的形式加引號 (`"`、`\`、換行、控制與 bidi 字元都會跳脫)：agent 控制檔名，
/// 不能用 `, ` 或換行偽造分隔。過長時截斷並在引號外標 `…`。
fn quote_path(p: &str) -> String {
    let short: String = p.chars().take(SUMMARY_PATH_CHARS).collect();
    let q = format!("{short:?}");
    // 跳脫後可能變長 (每個控制字元最多 10 個字元)：再限制一次
    let mut out: String = q.chars().take(2 * SUMMARY_PATH_CHARS).collect();
    if short.len() < p.len() || out.len() < q.len() {
        out.push('…');
    }
    out
}

/// 改到 CI 設定的 push 的核准摘要 (上限 [`MAX_SUMMARY`] 字元)。agent 控制檔名、數量與排序，所以：
/// - CI 設定本身 (oberon 回報的 `ci_primary`：根設定、自訂設定檔、`local:` 引用) 與根 `.gitlab-ci.yml` 排最前面，
///   其次是 `.gitlab/` 底下，最後是其他 (例如 `*.gitlab-ci.yml`)。
/// - 每個路徑加引號跳脫；放不下的以 `… and N more` 標示真實的總數 (這段一定保留)。
fn ci_push_summary(
    budget: usize,
    branch: &str,
    head: &str,
    path: &str,
    commits: Option<u64>,
    ci_files: &[String],
    primary: &[String],
) -> String {
    // 重複的只算一次；排序依 (類別, primary 中的順序)，同類別保留 oberon 的順序 (stable sort)
    let mut seen = std::collections::HashSet::new();
    let mut files: Vec<&str> = ci_files
        .iter()
        .map(String::as_str)
        .filter(|f| seen.insert(*f))
        .collect();
    // primary 只採用確實在 ci_files 中的 (oberon 回報異常時不會多出檔案)
    let rank = |f: &str| match primary.iter().position(|p| p == f) {
        Some(i) => (0, i),
        None if f == ".gitlab-ci.yml" => (1, 0),
        None if f.starts_with(".gitlab/") => (2, 0),
        None => (3, 0),
    };
    files.sort_by_key(|f| rank(f));
    let n_primary = files.iter().filter(|f| rank(f).0 < 2).count();
    let total = files.len();
    let commits = commits.map_or_else(
        || "? commits".to_string(),
        |n| format!("{n} commit{}", if n == 1 { "" } else { "s" }),
    );
    let project: String = sanitize::terminal_safe(path).chars().take(200).collect();
    let mut out = format!(
        "push {branch} ({head}) to {project}: {commits}, changes {total} CI file{}",
        if total == 1 { "" } else { "s" }
    );
    // 結尾的 "… and N more" 一定放得下
    let reserve = format!("; … and {total} more").chars().count();
    let mut len = out.chars().count();
    let mut shown = 0;
    for (i, f) in files.iter().enumerate() {
        let label = match i {
            0 if n_primary > 0 => "; CI config: ",
            0 => "; ",
            i if i == n_primary => "; other: ",
            _ => ", ",
        };
        let item = format!("{label}{}", quote_path(f));
        let n = item.chars().count();
        let rest_needs = if i + 1 == total { 0 } else { reserve };
        if len + n + rest_needs > budget {
            break;
        }
        out.push_str(&item);
        len += n;
        shown += 1;
    }
    if shown < total {
        out.push_str(&format!("; … and {} more", total - shown));
    }
    out
}

/// 一行請求 → 一行回覆。無法對應到請求 id (非 UTF-8、不是 JSON、沒有數字 id) 時不回覆 (miranda 會逾時)。
pub fn handle_line(store: &Store, env: &Env, line: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(line).ok()?;
    let id = value.get("id")?.as_u64()?;
    let reply = match serde_json::from_value::<Request>(value) {
        Err(_) => Err(Error::new("invalid request")),
        Ok(req) => dispatch(store, env, req),
    };
    Some(
        match reply {
            Ok(result) => json!({"id": id, "ok": true, "result": result}),
            Err(e) => json!({"id": id, "ok": false, "error": env.agent_error(e)}),
        }
        .to_string(),
    )
}

fn write_reply<W: Write>(writer: &std::sync::Mutex<W>, reply: &str) -> Result<()> {
    let mut w = writer
        .lock()
        .map_err(|_| Error::new("control channel: lock poisoned"))?;
    w.write_all(reply.as_bytes())
        .and_then(|()| w.write_all(b"\n"))
        .and_then(|()| w.flush())
        .map_err(|e| Error::io("control channel", e))
}

/// 清洗後的留言上限 (與 oberon 的 `MAX_COMMENT` 相同)
const MAX_SANITIZED_COMMENT: usize = 512 * 1024;
/// 同時進行的慢請求 (checkout、comment) 上限：超過時立即拒絕，避免一個 agent 耗盡 thread 與 SQLite 連線
pub const MAX_SLOW: usize = 4;

/// 需要等 oberon 的請求 (clone 可能數分鐘)：另開 thread 與 SQLite 連線處理，不阻塞其他 agent。
fn is_slow(line: &[u8]) -> bool {
    serde_json::from_slice::<Value>(line)
        .ok()
        .and_then(|v| {
            v.get("op").and_then(Value::as_str).map(|op| {
                matches!(
                    op,
                    "checkout"
                        | "fetch_discussion"
                        | "clone"
                        | "comment"
                        | "review"
                        | "issue_update"
                        | "mr_update"
                        | "link_repo"
                        | "push"
                        | "create_mr"
                )
            })
        })
        .unwrap_or(false)
}

/// 慢請求 (checkout、comment、push…) 的名額：同時最多 [`MAX_SLOW`] 個。
/// 名額在 [`Slot`] drop 時歸還 (處理途中 panic 也會歸還)。
struct Slot<'a>(&'a std::sync::atomic::AtomicUsize);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

fn try_acquire(slow: &std::sync::atomic::AtomicUsize) -> Option<Slot<'_>> {
    use std::sync::atomic::Ordering;
    if slow.fetch_add(1, Ordering::SeqCst) >= MAX_SLOW {
        slow.fetch_sub(1, Ordering::SeqCst);
        return None;
    }
    Some(Slot(slow))
}

/// 處理一條控制連線直到結束；讀到超過上限的行即中斷 (fail closed)。
/// `open` 為慢的請求開新的 [`Store`] (SQLite 連線不能跨 thread 共用)。
pub fn serve<R: Read, W: Write + Send>(
    store: &Store,
    env: &Env,
    open: &(dyn Fn() -> Result<Store> + Sync),
    reader: R,
    writer: W,
) -> Result<()> {
    let writer = std::sync::Mutex::new(writer);
    let slow = std::sync::atomic::AtomicUsize::new(0);
    let mut reader = BufReader::new(reader);
    std::thread::scope(|scope| {
        loop {
            match read_line(&mut reader, MAX_LINE) {
                Ok(None) => return Ok(()),
                Ok(Some(line)) if is_slow(&line) => {
                    let Some(slot) = try_acquire(&slow) else {
                        if let Some(id) = serde_json::from_slice::<Value>(&line)
                            .ok()
                            .and_then(|v| v.get("id")?.as_u64())
                        {
                            let busy = json!({"id": id, "ok": false, "error": "too many checkout/comment requests in progress; retry later"});
                            write_reply(&writer, &busy.to_string())?;
                        }
                        continue;
                    };
                    let writer = &writer;
                    scope.spawn(move || {
                        let _slot = slot;
                        let reply = match open() {
                            Ok(s) => handle_line(&s, env, &line),
                            // Task List 開不了是主機端的問題 (訊息含路徑)：細節只寫進 daemon.log
                            Err(e) => serde_json::from_slice::<Value>(&line)
                                .ok()
                                .and_then(|v| v.get("id")?.as_u64())
                                .map(|id| {
                                    dlog!("task list: {}", sanitize::terminal_safe(&e.0));
                                    json!({"id": id, "ok": false, "error": INTERNAL_ERROR}).to_string()
                                }),
                        };
                        if let Some(r) = reply {
                            let _ = write_reply(writer, &r);
                        }
                    });
                }
                Ok(Some(line)) => {
                    if let Some(reply) = handle_line(store, env, &line) {
                        write_reply(&writer, &reply)?;
                    }
                }
                Err(e) => return Err(Error::io("control channel", e)),
            }
        }
    })
}

pub(super) fn spawn_control(ctx: &Context, container: &str, program: &str) -> Result<std::process::Child> {
    ctx.engine()?
        .cli()
        .args(["exec", "-i", container, program, "control"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map(|mut child| {
            // 衛星的 stderr 寫進 daemon.log 前清除控制字元 (內容可能來自 agent 或 GitLab)
            if let Some(err) = child.stderr.take() {
                std::thread::spawn(move || sanitize::copy_terminal_safe(err, LogWriter::daemon()));
            }
            child
        })
        .map_err(|e| Error::io(format!("exec {container}"), e))
}

fn session(ctx: &Context, store: &Store, env: &Env) -> Result<()> {
    let child = spawn_control(ctx, MIRANDA, "/miranda")?;
    let open = || Store::open(&ctx.home);
    miranda_channel(child, store, env, &open)
}

/// 一條 miranda 控制通道：`child` 是已啟動的 `miranda control` (正式為 `exec -i uran-miranda`；
/// 跨程序測試直接啟動 binary)，它的 stdin/stdout 即控制通道。結束時停止 `child`。
pub fn miranda_channel(
    mut child: std::process::Child,
    store: &Store,
    env: &Env,
    open: &(dyn Fn() -> Result<Store> + Sync),
) -> Result<()> {
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Error::new("miranda control: no stdio"));
    };
    let res = serve(store, env, open, stdout, stdin);
    let _ = child.kill();
    let _ = child.wait();
    res
}

/// oberon 的 `init`：GitLab 設定與 bot token。
pub fn oberon_init(gitlab: &GitlabConfig, token: &str) -> Value {
    let mut v = json!({
        "url": gitlab.url,
        "token": token,
        "trusted_users": gitlab.trusted_users,
        "bot_username": gitlab.bot_username,
        "branch_prefix": gitlab.branch_prefix,
        "poll_secs": gitlab.poll_interval,
        "since": gitlab.since,
        "internal_notes": gitlab.comment_visibility != "public",
        "state_labels": gitlab.state_labels,
    });
    if let (Some(o), Value::Object(extra)) = (v.as_object_mut(), gitlab.to_init()) {
        o.extend(extra);
    }
    v
}

fn oberon_session(ctx: &Context, link: &Oberon, token: &str) -> Result<()> {
    let store = Store::open(&ctx.home)?;
    let child = spawn_control(ctx, oberon::CONTAINER, "/oberon")?;
    oberon_channel(child, link, &store, &ctx.cfg.gitlab, token)
}

/// 一條 oberon 控制通道：`child` 是已啟動的 `oberon control` (正式為 `exec -i uran-oberon`)。
/// 先送 `init` (設定與 token)，之後處理請求的回覆與事件；結束時停止 `child`。
pub fn oberon_channel(
    mut child: std::process::Child,
    link: &Oberon,
    store: &Store,
    cfg: &GitlabConfig,
    token: &str,
) -> Result<()> {
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Error::new("oberon control: no stdio"));
    };
    let res = link.serve(store, cfg, oberon_init(cfg, token), stdout, Box::new(stdin));
    let _ = child.kill();
    let _ = child.wait();
    res
}

/// 重連間隔加倍，上限 [`MAX_BACKOFF`] 秒。
fn next_backoff(cur: u64) -> u64 {
    cur.saturating_mul(2).min(MAX_BACKOFF)
}

/// 控制通道結束時寫進 daemon.log 的一行。錯誤可能含衛星回覆的文字 (例如 oberon 拒絕設定的原因)：清除控制字元。
fn session_log(name: &str, res: &Result<()>) -> String {
    match res {
        Ok(()) => format!("[uran daemon] {name} control channel closed"),
        Err(e) => format!("[uran daemon] {name}: {}", sanitize::terminal_safe(&e.0)),
    }
}

/// 以 backoff 重複執行一條控制通道。
pub(super) fn reconnect_forever(name: &str, mut session: impl FnMut() -> Result<()>) -> ! {
    let mut backoff = 1;
    loop {
        let started = Instant::now();
        log_line(&format!(
            "{} {}",
            crate::time::rfc3339(crate::time::now_ms()),
            session_log(name, &session())
        ));
        // 連線維持了一段時間才重置 backoff (容器不在時不會一直重試)
        if started.elapsed() > Duration::from_secs(10) {
            backoff = 1;
        }
        std::thread::sleep(Duration::from_secs(backoff));
        backoff = next_backoff(backoff);
    }
}

/// GitLab 啟用且 token 已設定時回傳 token。
pub fn gitlab_token(ctx: &Context) -> Result<Option<String>> {
    if !ctx.cfg.gitlab.enabled {
        return Ok(None);
    }
    secrets::get(&ctx.home, "gitlab-bot-token")
}

/// 留言不可含的秘密：所有已設定的秘密 (未設定的略過)。有設定卻讀不到 (權限、格式不對) 的另外列出：
/// 比對清單不完整時，呼叫端拒絕留言與 push (fail closed)。
pub fn known_secrets(home: &crate::home::Home) -> (Vec<String>, Vec<(&'static str, Error)>) {
    let mut found = Vec::new();
    let mut unreadable = Vec::new();
    for s in secrets::SPECS {
        match secrets::get(home, s.name) {
            Ok(Some(v)) => found.push(v),
            Ok(None) => {}
            Err(e) => unreadable.push((s.name, e)),
        }
    }
    (found, unreadable)
}

/// daemon 的秘密清單：讀不到的秘密 (含路徑的細節) 寫進 daemon.log，給 agent 的只有 [`SECRETS_UNREADABLE`]。
fn daemon_secrets(home: &crate::home::Home) -> (Vec<String>, Option<String>) {
    let (found, unreadable) = known_secrets(home);
    for (name, e) in &unreadable {
        // web-password 只能以 `uran web passwd` 設定 (`uran secret set` 拒絕)
        let fix = if *name == super::web::PASSWORD_SECRET {
            "uran web passwd".to_string()
        } else {
            format!("uran secret set {name}")
        };
        dlog!(
            "secret {name} cannot be read ({}); GitLab comments and pushes are refused until it is fixed ({fix})",
            sanitize::terminal_safe(&e.0)
        );
    }
    (found, (!unreadable.is_empty()).then(|| SECRETS_UNREADABLE.to_string()))
}

/// 給 agent 的錯誤訊息中不可出現的主機路徑：資料目錄、`$HOME` 與 workspace (可能不在 `$HOME` 底下)。`/` 不算 (太廣)。
fn host_paths(ctx: &Context) -> Vec<String> {
    [
        Some(ctx.home.root.clone()),
        crate::home::user_home().ok(),
        super::agent::workspace_path(&ctx.cfg).ok(),
    ]
    .into_iter()
    .flatten()
    .map(|p| p.display().to_string())
    .filter(|p| p.len() > 1)
    .collect()
}

/// `uran daemon`：前景執行 (由 [`ensure_running`] 放到背景)。同時只有一個 (pid 鎖)。
pub fn run(ctx: &Context) -> Result<()> {
    // 先開 Task List 再取 pid 鎖：開不了時不會讓 `ensure_running` 誤以為已啟動
    let store = Store::open(&ctx.home)?;
    let _lock = Lock::acquire_at(&ctx.path(PID_FILE), "uran daemon is already running")?;
    log_to(&ctx.path(LOG_FILE))?;
    let token = gitlab_token(ctx)?;
    crate::home::write_atomic(&ctx.path(STAMP_FILE), format!("{}\n", config_stamp(ctx)?).as_bytes())?;
    let link = token.as_ref().map(|_| {
        let link = Arc::new(Oberon::default());
        link.report_to(ctx.path(oberon::POLL_FILE));
        link
    });
    // 上一次 daemon 的輪詢狀態不沿用
    let _ = std::fs::remove_file(ctx.path(oberon::POLL_FILE));
    let (secrets, secrets_error) = daemon_secrets(&ctx.home);
    let env = Env {
        gitlab: ctx.cfg.gitlab.clone(),
        oberon: link.clone(),
        secrets,
        secrets_error,
        host_paths: host_paths(ctx),
    };
    std::thread::scope(|scope| {
        if let (Some(link), Some(token)) = (&link, &token) {
            scope.spawn(move || reconnect_forever("oberon", || oberon_session(ctx, link, token)));
            // 大 MR 的確認結果、使用者取消的任務：每 30 秒處理一次
            scope.spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_secs(30));
                    if !link.connected_now() {
                        continue;
                    }
                    let res = Store::open(&ctx.home).and_then(|s| holds_once(&s, &ctx.cfg.gitlab, link));
                    if let Err(e) = res {
                        dlog!("gitlab: {}", sanitize::terminal_safe(&e.0));
                    }
                }
            });
        } else if ctx.cfg.gitlab.enabled {
            dlog!("gitlab is enabled but gitlab-bot-token is not set (uran secret set gitlab-bot-token)");
        }
        // `uran auto`：期間內自動啟動 headless agent (沒有 GitLab 連線時不啟動)
        let env = &env;
        scope.spawn(move || super::auto::Runner::serve(ctx, env));
        // WebUI：設定不完整時記錄原因後結束 (不監聽)
        scope.spawn(move || super::web::serve_daemon(ctx, &env.secrets));
        reconnect_forever("miranda", || session(ctx, &store, env))
    })
}

/// 這個 pid 確實是 `uran daemon` (pid 檔在當機、重開機後可能殘留，pid 會被其他程序重用)。
fn is_daemon(pid: u32) -> bool {
    let Ok(out) = Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "args="])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return false;
    };
    let args = String::from_utf8_lossy(&out.stdout);
    let mut words = args.split_whitespace();
    let exe = words.next().unwrap_or_default();
    (exe == "uran" || exe.ends_with("/uran")) && words.next() == Some("daemon") && words.next().is_none()
}

/// daemon 的 pid (執行中時)。pid 檔殘留但程序不是 daemon 時視為沒有執行並移除殘留檔。
/// pid 檔剛建立、還沒寫入 pid 時為錯誤 (呼叫端視為啟動中)。
pub fn running(ctx: &Context) -> Result<Option<u32>> {
    let path = ctx.path(PID_FILE);
    match lock::holder(&path)? {
        Some(pid) if is_daemon(pid) => Ok(Some(pid)),
        Some(_) => {
            let _ = std::fs::remove_file(&path);
            Ok(None)
        }
        None => Ok(None),
    }
}

fn open_log(path: &Path) -> Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    if std::fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_file()) {
        return Err(Error::new(format!("{}: must be a regular file", path.display())));
    }
    opts.open(path).map_err(|e| Error::io(path.display(), e))
}

/// daemon.log 超過這個大小就輪替 (只保留一份 `daemon.log.1`)
pub const LOG_MAX_BYTES: u64 = 10 * 1024 * 1024;

/// daemon 寫 log 的檔案 (daemon 執行時設定；其他時候寫到 stderr)。一把鎖內寫入與輪替，不會掉行。
static LOG: LogSlot = std::sync::Mutex::new(None);
/// `uran auto` 的 agent 輸出 ([`super::auto::LOG_FILE`])
static AUTO_LOG: LogSlot = std::sync::Mutex::new(None);

/// daemon 開始寫 [`LOG_FILE`] (之後的 [`log_line`]、[`LogWriter`] 都經過這裡)。
pub fn log_to(path: &Path) -> Result<()> {
    set_log(&LOG, path)
}

/// daemon 開始把 `uran auto` 的 agent 輸出寫到 `path`。
pub fn auto_log_to(path: &Path) -> Result<()> {
    set_log(&AUTO_LOG, path)
}

type LogSlot = std::sync::Mutex<Option<(std::path::PathBuf, std::fs::File)>>;

fn set_log(slot: &LogSlot, path: &Path) -> Result<()> {
    let f = open_log(path)?;
    *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((path.to_path_buf(), f));
    Ok(())
}

fn write_log(buf: &[u8]) -> std::io::Result<()> {
    write_to(&LOG, buf)
}

fn write_to(slot: &LogSlot, buf: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut g = slot.lock().unwrap_or_else(|e| e.into_inner());
    let Some((path, f)) = g.as_mut() else {
        return std::io::stderr().write_all(buf);
    };
    f.write_all(buf)?;
    if f.metadata().is_ok_and(|m| m.len() > LOG_MAX_BYTES)
        && rotate_log(path).is_ok()
        && let Ok(new) = open_log(path)
    {
        *f = new;
    }
    Ok(())
}

/// 一行寫進 daemon.log (整行一次寫入，不與其他 thread 交錯)。
pub fn log_line(line: &str) {
    let _ = write_log(format!("{line}\n").as_bytes());
}

/// 寫進 daemon.log (衛星的 stderr) 或 auto.log (agent 的輸出)。
pub struct LogWriter(&'static LogSlot);

impl LogWriter {
    pub fn daemon() -> Self {
        Self(&LOG)
    }
    pub fn auto() -> Self {
        Self(&AUTO_LOG)
    }
}

impl std::io::Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        write_to(self.0, buf).map(|()| buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// 超過 [`LOG_MAX_BYTES`] 時把 log 改名為 `<log>.1` (取代舊的)。只用 rename：不讀內容、不會掉行；
/// 寫入端要在之後重新開啟。任一個不是一般檔案 (例如 symlink) 時不處理。
pub fn rotate_log(path: &Path) -> Result<bool> {
    let regular = |p: &Path| std::fs::symlink_metadata(p).ok().map(|m| m.file_type().is_file());
    let Some(true) = regular(path) else { return Ok(false) };
    let len = std::fs::symlink_metadata(path)
        .map_err(|e| Error::io(path.display(), e))?
        .len();
    if len <= LOG_MAX_BYTES {
        return Ok(false);
    }
    let old = path.with_extension("log.1");
    if regular(&old) == Some(false) {
        return Err(Error::new(format!("{}: must be a regular file", old.display())));
    }
    std::fs::rename(path, &old).map_err(|e| Error::io(path.display(), e))?;
    Ok(true)
}

/// `uran logs daemon|auto [-f]`：輸出 daemon.log 或 auto.log (清除控制字元)；`-f` 時持續輸出新增的內容 (輪替成新檔或被清空時從頭讀)。
pub fn show_log(path: &Path, follow: bool) -> Result<()> {
    use std::io::{Read, Seek, SeekFrom, Write};
    if std::fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_file()) {
        return Err(Error::new(format!("{}: must be a regular file", path.display())));
    }
    use std::os::unix::fs::MetadataExt;
    let (mut pos, mut ino, mut hinted) = (0u64, None, false);
    loop {
        if let Ok(mut f) = std::fs::File::open(path) {
            let meta = f.metadata().map_err(|e| Error::io(path.display(), e))?;
            let len = meta.len();
            // 輪替 (改名後重建) 或被清空：從新檔案的開頭讀
            if ino != Some(meta.ino()) || len < pos {
                pos = 0;
                ino = Some(meta.ino());
            }
            if len > pos {
                f.seek(SeekFrom::Start(pos)).map_err(|e| Error::io(path.display(), e))?;
                let mut chunk = Vec::new();
                f.take(len - pos)
                    .read_to_end(&mut chunk)
                    .map_err(|e| Error::io(path.display(), e))?;
                // 只輸出到最後一個換行 (半行留到下次，避免多 byte 字元被切開)
                let end = if follow {
                    chunk.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1)
                } else {
                    chunk.len()
                };
                crate::sanitize::copy_terminal_safe(&chunk[..end], std::io::stdout().lock())
                    .map_err(|e| Error::io("stdout", e))?;
                pos += end as u64;
            }
        } else if !hinted {
            println!("(no log yet: {})", path.display());
            hinted = true;
        }
        if !follow {
            return Ok(());
        }
        let _ = std::io::stdout().flush();
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// 沒有在執行就在背景啟動 (自己的 process group，不受終端機的 Ctrl-C 影響)。
pub fn ensure_running(ctx: &Context) -> Result<()> {
    match running(ctx) {
        Ok(Some(_)) => return Ok(()),
        Ok(None) => {}
        // 內容無法解析：呼叫端持有全域鎖，不會有其他 daemon 正在啟動，視為殘留檔
        Err(_) => {
            let _ = std::fs::remove_file(ctx.path(PID_FILE));
        }
    }
    let log_path = ctx.path(LOG_FILE);
    if let Err(e) = rotate_log(&log_path) {
        eprintln!("warning: could not rotate the daemon log: {}", e.0);
    }
    let log = open_log(&log_path)?;
    let exe = std::env::current_exe().map_err(|e| Error::io("current executable", e))?;
    let mut cmd = Command::new(exe);
    cmd.arg("daemon")
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| Error::io(log_path.display(), e))?)
        .stderr(log);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn().map_err(|e| Error::io("start uran daemon", e))?;
    for _ in 0..50 {
        // Err：pid 檔剛建立、尚未寫入 pid
        if matches!(running(ctx), Ok(Some(_))) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(Error::new(format!(
        "uran daemon did not start; see {}",
        log_path.display()
    )))
}

/// daemon 讀入的設定 (GitLab 設定、已設定的秘密、workspace 的位置) 的 hash：daemon 啟動時寫入 [`STAMP_FILE`]。
pub const STAMP_FILE: &str = "state/daemon.stamp";

pub fn config_stamp(ctx: &Context) -> Result<String> {
    let mut buf = toml::to_string(&ctx.cfg.gitlab)
        .map_err(|e| Error::new(e.to_string()))?
        .into_bytes();
    buf.push(0);
    buf.extend_from_slice(super::agent::workspace_path(&ctx.cfg)?.as_os_str().as_encoded_bytes());
    buf.push(0);
    buf.extend_from_slice(
        toml::to_string(&ctx.cfg.web)
            .map_err(|e| Error::new(e.to_string()))?
            .as_bytes(),
    );
    let (found, unreadable) = known_secrets(&ctx.home);
    for s in found {
        buf.push(0);
        buf.extend_from_slice(crate::assets::sha256_hex(s.as_bytes()).as_bytes());
    }
    // 讀不到的秘密也算進去：修好權限後 daemon 會重新啟動並重新讀取
    for (name, _) in unreadable {
        buf.push(1);
        buf.extend_from_slice(name.as_bytes());
    }
    Ok(crate::assets::sha256_hex(&buf))
}

/// 執行中的 daemon 用的設定與現在不同 (或不明) 時停止它，由呼叫端重新啟動。
pub fn restart_if_changed(ctx: &Context) -> Result<()> {
    if running(ctx).ok().flatten().is_none() {
        return Ok(());
    }
    let current = std::fs::read_to_string(ctx.path(STAMP_FILE)).unwrap_or_default();
    if current.trim() == config_stamp(ctx)? {
        return Ok(());
    }
    eprintln!("[uran] restarting the core daemon (GitLab settings, secrets or the workspace changed)");
    stop(ctx)
}

/// `uran stop`、`uran down`：停止 daemon (SIGTERM，最多等 5 秒)。
pub fn stop(ctx: &Context) -> Result<()> {
    // 只對確認是 daemon 的程序送訊號 (pid 可能已被重用)
    let Some(pid) = running(ctx)? else {
        return Ok(());
    };
    let _ = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    for _ in 0..50 {
        if !lock::alive(pid) {
            let _ = std::fs::remove_file(ctx.path(PID_FILE));
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(Error::new(format!("uran daemon (pid {pid}) did not stop")))
}

#[cfg(test)]
mod bounds {
    use super::*;

    #[test]
    fn session_log_neutralizes_satellite_text() {
        let e = Err(Error::new(
            "oberon: oberon refused the configuration: bad\x1b[2J\x1b]0;pwned\x07\u{202E}txt.exe\nfake line",
        ));
        assert_eq!(
            session_log("oberon", &e),
            "[uran daemon] oberon: oberon: oberon refused the configuration: bad?[2J?]0;pwned??txt.exe?fake line"
        );
        assert_eq!(
            session_log("miranda", &Ok(())),
            "[uran daemon] miranda control channel closed"
        );
    }

    #[test]
    fn backoff_doubles_up_to_30_seconds() {
        let mut b = 1;
        let mut seq = vec![b];
        for _ in 0..7 {
            b = next_backoff(b);
            seq.push(b);
        }
        assert_eq!(seq, [1, 2, 4, 8, 16, 30, 30, 30]);
        assert_eq!(next_backoff(15), 30);
        assert_eq!(next_backoff(u64::MAX), 30, "no overflow");
    }

    #[test]
    fn slow_requests_are_capped_at_four() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let slow = AtomicUsize::new(0);
        let mut held: Vec<_> = (0..MAX_SLOW)
            .map(|i| try_acquire(&slow).unwrap_or_else(|| panic!("slot {i}")))
            .collect();
        assert!(try_acquire(&slow).is_none(), "fifth is refused");
        assert_eq!(slow.load(Ordering::SeqCst), MAX_SLOW, "refusal does not leak a slot");
        held.pop();
        assert!(
            try_acquire(&slow).is_some(),
            "a released slot can be reused (and is released again)"
        );
        drop(held);
        assert_eq!(slow.load(Ordering::SeqCst), 0);
        assert_eq!(MAX_SLOW, 4);
        // 處理途中 panic 也會歸還名額
        let r = std::panic::catch_unwind(|| {
            let _s = try_acquire(&slow).unwrap();
            panic!("handler failed");
        });
        assert!(r.is_err());
        assert_eq!(slow.load(Ordering::SeqCst), 0, "slot returned after a panic");
    }

    #[test]
    fn labels_are_capped_at_twenty_in_total() {
        let l = |n: usize| (0..n).map(|i| format!("l{i}")).collect::<Vec<_>>();
        assert!(check_labels(&[], &[]).is_ok(), "state-only update");
        assert!(check_labels(&l(20), &[]).is_ok());
        assert!(check_labels(&l(10), &l(10)).is_ok(), "add + remove = 20");
        assert!(check_labels(&l(21), &[]).is_err());
        assert!(check_labels(&l(11), &l(10)).is_err(), "add + remove = 21");
        // 單一 label 1..=255 個字元 (以字元計，不是 bytes)
        assert!(check_labels(&["".into()], &[]).is_err());
        assert!(check_labels(&["界".repeat(255)], &[]).is_ok(), "255 chars = 765 bytes");
        assert!(check_labels(&["a".repeat(256)], &[]).is_err());
        for bad in ["a,b", "a\nb", "a\u{202E}b", "a\u{0}b"] {
            assert!(check_labels(&[bad.into()], &[]).is_err(), "{bad:?}");
            assert!(check_labels(&[], &[bad.into()]).is_err(), "remove {bad:?}");
        }
    }

    /// 各 crate 各自定義的協定上限必須一致 (crate 之間不共用程式碼)。
    #[test]
    fn protocol_limits_match_the_moons() {
        let read = |rel: &str| {
            let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
            std::fs::read_to_string(&p)
                .unwrap_or_else(|e| panic!("{}: {e} (core is tested inside the repo)", p.display()))
        };
        // 宣告必須是一整行 (前面只能有空白)，註解或字串中的同樣文字不算
        let has = |rel: &str, decl: &str| {
            assert!(
                read(rel).lines().any(|l| l.trim_start() == decl),
                "{rel}: expected a line `{decl}`"
            )
        };
        assert_eq!(
            (MAX_LABELS, MAX_LABEL_CHARS, MAX_LINE, MAX_SANITIZED_COMMENT),
            (20, 255, 1_048_576, 524_288)
        );
        has("../moons/miranda/src/mcp.rs", "const MAX_LABEL_CHARS: usize = 255;");
        has(
            "../moons/oberon/src/control.rs",
            "pub const MAX_LABEL_CHARS: usize = 255;",
        );
        assert_eq!((crate::tasks::MAX_RESULT, crate::sanitize::MAX_BYTES), (65_536, 65_536));
        has("../moons/miranda/src/mcp.rs", "const MAX_LABELS: usize = 20;");
        has("../moons/oberon/src/control.rs", "pub const MAX_LABELS: usize = 20;");
        has(
            "../moons/miranda/src/lib.rs",
            "pub const MAX_LINE: usize = 1024 * 1024;",
        );
        has("../moons/oberon/src/lib.rs", "pub const MAX_LINE: usize = 1024 * 1024;");
        // miranda 收的留言上限 = core 清洗前的上限；core 清洗後的上限 = oberon 收的上限
        has(
            "../moons/miranda/src/lib.rs",
            "pub const MAX_COMMENT: usize = 64 * 1024;",
        );
        has(
            "../moons/miranda/src/lib.rs",
            "pub const MAX_RESULT: usize = 64 * 1024;",
        );
        has(
            "../moons/oberon/src/lib.rs",
            "pub const MAX_COMMENT: usize = 512 * 1024;",
        );
    }

    #[test]
    fn sanitized_comment_is_capped_at_512_kib() {
        let at = "a".repeat(512 * 1024);
        assert_eq!(check_sanitized_len(at.clone()).unwrap().len(), 524_288);
        assert!(check_sanitized_len(format!("{at}a")).is_err());
        assert!(check_sanitized_len(String::new()).is_ok());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn store() -> (tempfile::TempDir, Store) {
        let tmp = tempfile::tempdir().unwrap();
        let s = Store::open_at(&tmp.path().join("tasks.db"), None).unwrap();
        (tmp, s)
    }

    fn reply(s: &Store, line: &str) -> Value {
        serde_json::from_str(&handle_line(s, &Env::default(), line.as_bytes()).unwrap()).unwrap()
    }

    #[test]
    fn requests_round_trip() {
        let (_t, s) = store();
        let id = s.add("review", "body text", "user").unwrap();
        let r = reply(&s, r#"{"id":1,"op":"list_tasks","agent":"main","args":{}}"#);
        assert_eq!(r["ok"], true);
        assert_eq!(r["result"][0]["id"], id);
        assert!(r["result"][0].get("body").is_none(), "list has no body");
        let r = reply(
            &s,
            &format!(r#"{{"id":2,"op":"claim_task","agent":"main","args":{{"id":{id}}}}}"#),
        );
        assert_eq!(
            (r["result"]["status"].as_str(), r["result"]["body"].as_str()),
            (Some("claimed"), Some("body text"))
        );
        let r = reply(
            &s,
            &format!(
                r#"{{"id":3,"op":"complete_task","agent":"main","args":{{"id":{id},"status":"done","result":"ok"}}}}"#
            ),
        );
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(s.get(id).unwrap().unwrap().status, Status::Done);
    }

    #[test]
    fn hostile_requests_are_refused() {
        let (_t, s) = store();
        let id = s.add("t", "", "user").unwrap();
        s.claim(id, "owner").unwrap();
        for bad in [
            // 別人的任務
            format!(
                r#"{{"id":9,"op":"complete_task","agent":"thief","args":{{"id":{id},"status":"done","result":"x"}}}}"#
            ),
            // 重複 claim
            format!(r#"{{"id":9,"op":"claim_task","agent":"thief","args":{{"id":{id}}}}}"#),
            // 不合法的 agent 名稱 (路徑穿越、空白、大寫)
            r#"{"id":9,"op":"list_tasks","agent":"../owner","args":{}}"#.into(),
            r#"{"id":9,"op":"list_tasks","agent":"","args":{}}"#.into(),
            r#"{"id":9,"op":"list_tasks","agent":"Owner","args":{}}"#.into(),
            // 未知的 op 與欄位、型別混淆
            r#"{"id":9,"op":"add_task","agent":"main","args":{}}"#.into(),
            r#"{"id":9,"op":"cancel","agent":"main","args":{}}"#.into(),
            r#"{"id":9,"op":"list_tasks","agent":"main","args":{"all":true}}"#.into(),
            r#"{"id":9,"op":"list_tasks","agent":"main","args":{},"admin":true}"#.into(),
            r#"{"id":9,"op":"claim_task","agent":"main","args":{"id":"1"}}"#.into(),
            r#"{"id":9,"op":"claim_task","agent":"main","args":{"id":0}}"#.into(),
            r#"{"id":9,"op":"claim_task","agent":"main","args":{"id":-5}}"#.into(),
            format!(
                r#"{{"id":9,"op":"complete_task","agent":"owner","args":{{"id":{id},"status":"cancelled","result":"x"}}}}"#
            ),
            format!(
                r#"{{"id":9,"op":"complete_task","agent":"owner","args":{{"id":{id},"status":"queued","result":"x"}}}}"#
            ),
            r#"{"id":9,"op":["list_tasks"],"agent":"main"}"#.into(),
        ] {
            let r = reply(&s, &bad);
            assert_eq!((r["id"].as_u64(), r["ok"].as_bool()), (Some(9), Some(false)), "{bad}");
        }
        assert_eq!(s.get(id).unwrap().unwrap().claimed_by.as_deref(), Some("owner"));
        // 結果過大
        let big = "x".repeat(MAX_RESULT + 1);
        let r = reply(
            &s,
            &format!(
                r#"{{"id":9,"op":"complete_task","agent":"owner","args":{{"id":{id},"status":"done","result":"{big}"}}}}"#
            ),
        );
        assert_eq!(r["ok"], false);
        // 無法對應 id：不回覆
        for junk in [
            &b"not json"[..],
            b"\xff\xfe",
            b"[]",
            br#"{"op":"list_tasks"}"#,
            br#"{"id":"1","op":"list_tasks"}"#,
            br#"{"id":-1}"#,
        ] {
            assert_eq!(
                handle_line(&s, &Env::default(), junk),
                None,
                "{}",
                String::from_utf8_lossy(junk)
            );
        }
    }

    #[test]
    fn gitlab_tools_check_ownership_and_secrets_before_oberon() {
        let (_t, s) = store();
        let ext = crate::tasks::External {
            kind: "mr".into(),
            project_id: 7,
            iid: 3,
            note_id: None,
            author: "alice".into(),
            web_url: String::new(),
            path: "g/p".into(),
            creator: "alice".into(),
        };
        let (gl, _) = s
            .add_external("GitLab MR !3 review: x", "", "gitlab", "k", &ext, false)
            .unwrap();
        let user = s.add("mine", "", "user").unwrap();
        let disabled = Env::default();
        let mut gitlab = crate::config::GitlabConfig {
            enabled: true,
            url: "https://gitlab.example.com".into(),
            trusted_users: vec!["alice".into()],
            bot_username: "uran-bot".into(),
            ..Default::default()
        };
        gitlab.projects = vec![crate::config::ProjectRef::Id(7)];
        let enabled = Env {
            gitlab,
            oberon: Some(Arc::new(Oberon::default())),
            secrets: vec!["glpat-super-secret-token".into()],
            ..Default::default()
        };
        let call = |env: &Env, line: String| -> Value {
            serde_json::from_str(&handle_line(&s, env, line.as_bytes()).unwrap()).unwrap()
        };
        let checkout =
            |id: i64, agent: &str| format!(r#"{{"id":1,"op":"checkout","agent":"{agent}","args":{{"id":{id}}}}}"#);
        let comment = |id: i64, agent: &str, body: &str| {
            json!({"id": 1, "op": "comment", "agent": agent, "args": {"id": id, "body": body}}).to_string()
        };
        let op = |id: i64, agent: &str, op: &str, mut args: Value| {
            args["id"] = json!(id);
            json!({"id": 1, "op": op, "agent": agent, "args": args}).to_string()
        };
        // 尚未 claim
        assert!(
            call(&enabled, checkout(gl, "main"))["error"]
                .as_str()
                .unwrap()
                .contains("not claimed")
        );
        s.claim(gl, "main").unwrap();
        s.lease_slot("main", 7, "g/p", gl).unwrap();
        s.claim(user, "main").unwrap();
        for (env, line, want) in [
            // 別人的任務
            (&enabled, checkout(gl, "thief"), "not claimed by thief"),
            (&enabled, comment(gl, "thief", "hi"), "not claimed by thief"),
            // 不是 GitLab 的任務
            (&enabled, checkout(user, "main"), "not from GitLab"),
            // GitLab 未啟用
            (&disabled, checkout(gl, "main"), "not enabled"),
            // 含秘密 (原文、base64)、key 形狀、空白、過大
            (
                &enabled,
                comment(gl, "main", "token: glpat-super-secret-token"),
                "secret",
            ),
            (
                &enabled,
                comment(gl, "main", "Z2xwYXQtc3VwZXItc2VjcmV0LXRva2Vu"),
                "secret",
            ),
            (
                &enabled,
                comment(gl, "main", "sk-ant-api03-abcdefghijklmnopqrstuvwxyz"),
                "secret",
            ),
            (&enabled, comment(gl, "main", "   "), "1..="),
            (
                &enabled,
                comment(gl, "main", &"x".repeat(sanitize::MAX_BYTES + 1)),
                "1..=",
            ),
            // 通過檢查後才連 oberon (此處未連線)
            (&enabled, comment(gl, "main", "LGTM"), "not connected"),
            (&enabled, checkout(gl, "main"), "not connected"),
            // 行內留言：路徑與行號
            (
                &enabled,
                op(
                    gl,
                    "main",
                    "comment",
                    json!({"body": "x", "file": "../etc/passwd", "line": 1}),
                ),
                "invalid file",
            ),
            (
                &enabled,
                op(gl, "main", "comment", json!({"body": "x", "file": "a.rs"})),
                "together",
            ),
            (
                &enabled,
                op(gl, "main", "comment", json!({"body": "x", "file": "a.rs", "line": 0})),
                "invalid file",
            ),
            (
                &enabled,
                op(
                    gl,
                    "main",
                    "comment",
                    json!({"body": "x", "file": "a.rs", "line": 3, "side": "both"}),
                ),
                "side",
            ),
            (
                &enabled,
                op(gl, "main", "comment", json!({"body": "x", "file": "a.rs", "line": 3})),
                "not connected",
            ),
            // push：分支前綴、repo 路徑
            (
                &enabled,
                op(
                    gl,
                    "main",
                    "push",
                    json!({"repo": "gitlab/7/mr-3/repo", "branch": "main"}),
                ),
                "must start with",
            ),
            (
                &enabled,
                op(
                    gl,
                    "main",
                    "push",
                    json!({"repo": "gitlab/7/mr-3/repo", "branch": "uran/../x"}),
                ),
                "must start with",
            ),
            (
                &enabled,
                op(gl, "main", "push", json!({"repo": "../other/repo", "branch": "uran/x"})),
                "inside /workspace/main",
            ),
            (
                &enabled,
                op(
                    gl,
                    "main",
                    "push",
                    json!({"repo": "/workspace/other/repo", "branch": "uran/x"}),
                ),
                "inside /workspace/main",
            ),
            (
                &enabled,
                op(gl, "main", "push", json!({"repo": "x/.git", "branch": "uran/x"})),
                "inside /workspace/main",
            ),
            (
                &enabled,
                op(
                    gl,
                    "main",
                    "push",
                    json!({"repo": "/workspace/main/gitlab/7/mr-3/repo", "branch": "uran/x", "force": true}),
                ),
                "invalid arguments",
            ),
            (
                &enabled,
                op(
                    gl,
                    "main",
                    "push",
                    json!({"repo": "/workspace/main/gitlab/g/p/1/repo", "branch": "uran/x"}),
                ),
                "not connected",
            ),
            // create_mr：只限這個任務 push 過的分支
            (
                &enabled,
                op(
                    gl,
                    "main",
                    "create_mr",
                    json!({"branch": "uran/x", "title": "t", "description": "d"}),
                ),
                "you pushed",
            ),
            // review：approve 預設關閉；issue_update 只限 issue
            (
                &enabled,
                op(gl, "main", "review", json!({"action": "approve"})),
                "gitlab.allow.approve is off",
            ),
            (
                &enabled,
                op(gl, "main", "review", json!({"action": "merge"})),
                "action must be",
            ),
            (
                &enabled,
                op(gl, "main", "issue_update", json!({"add_labels": ["x"]})),
                "only for issues",
            ),
        ] {
            let r = call(env, line.clone());
            assert_eq!(r["ok"], false, "{line}");
            assert!(r["error"].as_str().unwrap().contains(want), "{line}: {r}");
        }
    }

    /// 假的 oberon：記錄請求；`mr_head` 回傳 `head` 目前的值，`push` 改到 CI 時要求核准。
    fn fake_oberon(head: Arc<Mutex<String>>, calls: Arc<Mutex<Vec<(String, Value)>>>) -> Arc<Oberon> {
        Oberon::fake(move |op, args| {
            calls.lock().unwrap().push((op.to_string(), args.clone()));
            let h = head.lock().unwrap().clone();
            Ok(match op {
                "mr_head" => json!({"sha": h}),
                "push" if args["allow_ci"] == false => {
                    json!({"needs_approval": true, "head": h, "ci_files": [".gitlab-ci.yml"]})
                }
                "push" => json!({"head": args["expect_head"], "branch": args["branch"]}),
                _ => json!({"ok": true}),
            })
        })
    }

    fn gitlab_env(oberon: Arc<Oberon>) -> Env {
        let mut gitlab = crate::config::GitlabConfig {
            enabled: true,
            url: "https://gitlab.example.com".into(),
            trusted_users: vec!["alice".into()],
            bot_username: "uran-bot".into(),
            ..Default::default()
        };
        gitlab.projects = vec![crate::config::ProjectRef::Id(7)];
        gitlab.allow.approve = true;
        Env {
            gitlab,
            oberon: Some(oberon),
            ..Default::default()
        }
    }

    /// clone 與 slot：範圍 (oberon 與 core 各一次)、權杖 (同一個任務沿用、其他任務開新的、結束時歸還)、
    /// push 只能推自己持有的 clone (推到 clone 的專案)、MR／Issue 的 tool 不能用在 clone 任務上、Issue 開的 MR 引用 Issue
    #[test]
    fn clone_slots_leases_and_push() {
        let (_t, s) = store();
        let calls = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        let c2 = calls.clone();
        let mut env = gitlab_env(Oberon::fake(move |op, args| {
            c2.lock().unwrap().push((op.to_string(), args.clone()));
            match (op, args["project"].as_str()) {
                ("resolve_project", Some("g/p" | "7")) => Ok(json!({"project_id": 7, "path": "g/p"})),
                ("resolve_project", Some("g/q")) => Ok(json!({"project_id": 8, "path": "g/q"})),
                ("resolve_project", Some("g/fail")) => Ok(json!({"project_id": 9, "path": "g/fail"})),
                // oberon 回報範圍外的專案 (被攻破或設定不同步)：core 再檢查一次
                ("resolve_project", Some("other/x")) => Ok(json!({"project_id": 99, "path": "other/x"})),
                ("resolve_project", Some("zero/x")) => Ok(json!({"project_id": 0, "path": "g/p"})),
                ("resolve_project", _) => Err("project g/missing was not found".into()),
                ("clone", _) if args["project_id"] == 9 => Err("network down".into()),
                ("clone", _) => {
                    let dir = args["slot"]["dir"].as_str().unwrap();
                    let mut out = json!({"repo": format!("/workspace/main/{dir}/repo"), "head": "b".repeat(40)});
                    if args["slot"].get("base").is_some() {
                        out["bundle"] = json!(format!("/workspace/main/{dir}/update.bundle"));
                    }
                    Ok(out)
                }
                ("push", _) => Ok(json!({"head": "a".repeat(40), "branch": args["branch"]})),
                _ => Ok(json!({"ok": true})),
            }
        }));
        env.gitlab.groups = vec!["g".into()];
        let call = |agent: &str, op: &str, args: Value| -> Value {
            let line = json!({"id": 1, "op": op, "agent": agent, "args": args}).to_string();
            serde_json::from_str(&handle_line(&s, &env, line.as_bytes()).unwrap()).unwrap()
        };
        let err = |v: &Value| v["error"].as_str().unwrap_or_default().to_string();
        let last = || calls.lock().unwrap().last().cloned().unwrap();

        // 參照格式：路徑穿越、空白、URL、未知欄位在 core 就拒絕，不送給 oberon
        for bad in [
            json!({"project": "../g/p"}),
            json!({"project": "g/../p"}),
            json!({"project": ""}),
            json!({"project": "https://evil/g/p"}),
            json!({"project": "g/p "}),
            json!({"project": "g//p"}),
            json!({"project": "a".repeat(256)}),
            json!({"project": "g/p", "slot": 1}),
            json!({"project": 7}),
            json!({"project": "g/p", "id": 0}),
        ] {
            assert!(call("main", "clone", bad.clone())["error"].is_string(), "{bad}");
        }
        assert!(calls.lock().unwrap().is_empty());
        // 範圍外、找不到：不建立任務
        assert!(err(&call("main", "clone", json!({"project": "other/x"}))).contains("not in the gitlab scope"));
        assert!(err(&call("main", "clone", json!({"project": "zero/x"}))).contains("not in the gitlab scope"));
        assert!(err(&call("main", "clone", json!({"project": "g/missing"}))).contains("not found"));
        assert!(s.list(true).unwrap().is_empty());

        // 不帶任務：建立 clone 任務並分配 slot 1
        let out = call("main", "clone", json!({"project": "g/p"}));
        let id = out["result"]["id"].as_i64().unwrap();
        assert_eq!(out["result"]["repo"], "/workspace/main/gitlab/g/p/1/repo");
        assert_eq!(out["result"]["lease"].as_str().map(str::len), Some(32));
        assert_eq!(
            last(),
            (
                "clone".into(),
                json!({"agent": "main", "project_id": 7, "slot": {"dir": "gitlab/g/p/1"}})
            )
        );
        let t = s.get(id).unwrap().unwrap();
        assert_eq!(
            (t.status, t.claimed_by.as_deref(), t.source.as_str()),
            (Status::Claimed, Some("main"), "agent")
        );
        assert_eq!(t.ext.unwrap().kind, "repo");
        // 同一個任務再 clone：同一個 slot，以上次的 commit 為起點 (bundle)
        let again = call("main", "clone", json!({"project": "g/p", "id": id}));
        assert_eq!(again["result"]["repo"], out["result"]["repo"]);
        assert_eq!(again["result"]["lease"], out["result"]["lease"]);
        assert_eq!(last().1["slot"]["base"], "b".repeat(40));
        assert!(
            again["result"]["update"]
                .as_str()
                .unwrap()
                .contains("git fetch ../update.bundle")
        );
        // 另一個任務：slot 1 使用中，開 slot 2
        let other = call("main", "clone", json!({"project": "g/p"}));
        assert_eq!(other["result"]["repo"], "/workspace/main/gitlab/g/p/2/repo");

        // 其他 agent、MR／Issue 的 tool 不能用
        let repo = "gitlab/g/p/1/repo";
        assert!(
            err(&call(
                "other",
                "push",
                json!({"id": id, "repo": repo, "branch": "uran/x"})
            ))
            .contains("not claimed")
        );
        assert!(err(&call("other", "clone", json!({"project": "g/p", "id": id}))).contains("not claimed"));
        for (op, args) in [
            ("checkout", json!({"id": id})),
            ("fetch_discussion", json!({"id": id})),
            ("comment", json!({"id": id, "body": "x"})),
            ("review", json!({"id": id, "action": "request_changes"})),
            ("issue_update", json!({"id": id, "add_labels": [], "remove_labels": []})),
        ] {
            assert!(err(&call("main", op, args)).contains("is a clone"), "{op}");
        }
        // push：只能推這個任務持有的 clone (別的任務的 slot、不存在的、舊版路徑都拒絕)
        for bad in [
            "gitlab/g/p/2/repo",
            "gitlab/g/p/3/repo",
            "gitlab/7/mr-3/repo",
            "gitlab/g/p/1",
        ] {
            assert!(
                err(&call(
                    "main",
                    "push",
                    json!({"id": id, "repo": bad, "branch": "uran/x"})
                ))
                .contains("clone this task holds"),
                "{bad}"
            );
        }
        assert!(
            err(&call("main", "push", json!({"id": id, "repo": repo, "branch": "main"}))).contains("must start with")
        );
        assert!(
            err(&call(
                "main",
                "create_mr",
                json!({"id": id, "branch": "uran/x", "title": "t", "description": "d"})
            ))
            .contains("use push first")
        );
        assert!(call("main", "push", json!({"id": id, "repo": repo, "branch": "uran/x"}))["error"].is_null());
        assert_eq!((last().0.as_str(), last().1["project_id"].as_u64()), ("push", Some(7)));
        let r = call(
            "main",
            "create_mr",
            json!({"id": id, "branch": "uran/x", "title": "t", "description": "d"}),
        );
        assert!(r["error"].is_null(), "{r}");
        assert_eq!(
            (last().0.as_str(), last().1["project_id"].as_u64()),
            ("create_mr", Some(7))
        );

        // Issue 任務：clone 另一個專案 (g/q)，push 推到 g/q，MR 引用 Issue
        let ext = crate::tasks::External {
            kind: "issue".into(),
            project_id: 7,
            iid: 4,
            note_id: None,
            author: "alice".into(),
            web_url: String::new(),
            path: "g/p".into(),
            creator: "alice".into(),
        };
        let (issue, _) = s.add_external("Issue", "", "gitlab", "k-issue", &ext, false).unwrap();
        s.claim(issue, "main").unwrap();
        let q = call("main", "clone", json!({"project": "g/q", "id": issue}));
        assert_eq!(q["result"]["id"], issue);
        assert_eq!(q["result"]["repo"], "/workspace/main/gitlab/g/q/1/repo");
        assert!(
            call(
                "main",
                "push",
                json!({"id": issue, "repo": "gitlab/g/q/1/repo", "branch": "uran/fix"})
            )["error"]
                .is_null()
        );
        assert_eq!(last().1["project_id"].as_u64(), Some(8));
        let r = call(
            "main",
            "create_mr",
            json!({"id": issue, "branch": "uran/fix", "title": "t", "description": "d"}),
        );
        assert!(r["error"].is_null(), "{r}");
        let (op, mr) = last();
        assert_eq!((op.as_str(), mr["project_id"].as_u64()), ("create_mr", Some(8)));
        assert!(mr["description"].as_str().unwrap().contains("Related to g/p#4"), "{mr}");

        // clone 失敗：新建的任務標為 failed 並歸還權杖
        assert!(err(&call("main", "clone", json!({"project": "g/fail"}))).contains("network down"));
        let failed = s.list(true).unwrap().into_iter().max_by_key(|t| t.id).unwrap();
        assert_eq!(failed.status, Status::Failed);

        // 完成任務：歸還；下一個 clone 重用 slot 1
        calls.lock().unwrap().clear();
        assert!(
            call(
                "main",
                "complete_task",
                json!({"id": id, "status": "done", "result": "ok"})
            )["error"]
                .is_null()
        );
        let reuse = call("main", "clone", json!({"project": "g/p"}));
        assert_eq!(reuse["result"]["repo"], "/workspace/main/gitlab/g/p/1/repo");
        assert_ne!(reuse["result"]["lease"], out["result"]["lease"]);
        // release_clone：只有自己的、目前的權杖
        let lease = reuse["result"]["lease"].as_str().unwrap().to_string();
        assert!(err(&call("other", "release_clone", json!({"lease": lease}))).contains("no such lease"));
        assert!(err(&call("main", "release_clone", json!({"lease": "zz"}))).contains("invalid lease"));
        assert!(call("main", "release_clone", json!({"lease": lease}))["error"].is_null());
        assert!(err(&call("main", "release_clone", json!({"lease": lease}))).contains("no such lease"));
        // 完成 clone 任務不寫 GitLab 的狀態 label
        std::thread::sleep(Duration::from_millis(200));
        assert!(!calls.lock().unwrap().iter().any(|c| c.0 == "set_state"));
        // 任務鏈 (繞過)：處理中的任務很深時，clone 建立的新任務沿用它的深度 (不能藉新任務歸零)
        let deep = s.add("deep", "", "user").unwrap();
        s.claim(deep, "chain-agent").unwrap();
        s.set_chain(deep, 3).unwrap();
        let v = call("chain-agent", "clone", json!({"project": "g/p"}));
        assert_eq!(s.chain(v["result"]["id"].as_i64().unwrap()).unwrap(), 3, "{v}");
    }

    /// 對話：checkout 帶觸發的留言；留言預設回在觸發的 thread (new_thread、行上留言除外)；
    /// fetch_discussion 的 include_untrusted；list_tasks 依類型篩選並標示新的觸發
    /// daemon.log：超過上限才輪替 (剛好上限不輪替)；以 rename 移到 .1 (不讀內容)；symlink 一律不處理
    #[test]
    fn daemon_log_rotates_without_following_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("daemon.log");
        let old = tmp.path().join("daemon.log.1");
        assert!(!rotate_log(&log).unwrap(), "missing file");
        std::fs::write(&log, vec![b'a'; LOG_MAX_BYTES as usize]).unwrap();
        assert!(!rotate_log(&log).unwrap(), "exactly at the limit");
        std::fs::write(&old, "older").unwrap();
        std::fs::write(&log, vec![b'a'; LOG_MAX_BYTES as usize + 1]).unwrap();
        assert!(rotate_log(&log).unwrap());
        assert_eq!(
            std::fs::metadata(&old).unwrap().len(),
            LOG_MAX_BYTES + 1,
            "replaces the older copy"
        );
        assert!(!log.exists());
        // symlink 的 log 或 .1：不處理
        let target = tmp.path().join("target");
        std::fs::write(&target, vec![b'x'; LOG_MAX_BYTES as usize + 1]).unwrap();
        let link = tmp.path().join("link.log");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(!rotate_log(&link).unwrap());
        std::fs::write(&log, vec![b'a'; LOG_MAX_BYTES as usize + 1]).unwrap();
        std::fs::remove_file(&old).unwrap();
        std::os::unix::fs::symlink(&target, &old).unwrap();
        assert!(rotate_log(&log).is_err());
        assert_eq!(
            std::fs::metadata(&target).unwrap().len(),
            LOG_MAX_BYTES + 1,
            "target untouched"
        );
        assert_eq!(std::fs::metadata(&log).unwrap().len(), LOG_MAX_BYTES + 1);
    }

    /// daemon 的 logger：寫超過上限時在同一把鎖內輪替並重開，之後的行寫到新檔 (不掉行)
    #[test]
    fn daemon_logger_rotates_in_place() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("daemon.log");
        let slot: LogSlot = std::sync::Mutex::new(None);
        set_log(&slot, &log).unwrap();
        write_to(&slot, format!("{}\n", "a".repeat(LOG_MAX_BYTES as usize)).as_bytes()).unwrap();
        write_to(&slot, b"after rotation\n").unwrap();
        assert_eq!(
            std::fs::metadata(log.with_extension("log.1")).unwrap().len(),
            LOG_MAX_BYTES + 1
        );
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "after rotation\n");
    }

    #[test]
    fn conversation_plumbing() {
        let (_t, s) = store();
        let mr = mr_task(&s);
        let calls = Arc::new(Mutex::new(vec![]));
        let env = gitlab_env(fake_oberon(Arc::new(Mutex::new("a".repeat(40))), calls.clone()));
        let call = |op: &str, args: Value| -> Value {
            let line = json!({"id": 1, "op": op, "agent": "main", "args": args}).to_string();
            serde_json::from_str(&handle_line(&s, &env, line.as_bytes()).unwrap()).unwrap()
        };
        let last = || calls.lock().unwrap().last().cloned().unwrap();
        // mr_task 沒有觸發的留言：不帶 note_id、留言不回 thread
        call("checkout", json!({"id": mr}));
        assert!(last().1.get("note_id").is_none());
        call("comment", json!({"id": mr, "body": "x"}));
        assert!(last().1.get("reply_to").is_none());
        // 有觸發的留言 (@mention)
        s.merge_trigger(mr, "gitlab:7:mr:3:todo:99", Some(55)).unwrap();
        call("checkout", json!({"id": mr}));
        assert_eq!(last().1["note_id"], 55);
        call("comment", json!({"id": mr, "body": "x"}));
        assert_eq!(last().1["reply_to"], 55);
        call("comment", json!({"id": mr, "body": "x", "new_thread": true}));
        assert!(last().1.get("reply_to").is_none(), "new_thread");
        assert_eq!(
            last().1["context_note"],
            55,
            "oberon keeps an internal trigger thread internal"
        );
        call("comment", json!({"id": mr, "body": "x", "file": "a.rs", "line": 3}));
        let (_, line_comment) = last();
        assert!(line_comment.get("reply_to").is_none() && line_comment["position"].is_object());
        assert_eq!(line_comment["context_note"], 55);
        // fetch_discussion
        call("fetch_discussion", json!({"id": mr}));
        assert!(last().1.get("include_untrusted").is_none());
        call("fetch_discussion", json!({"id": mr, "include_untrusted": true}));
        assert_eq!(last().1["include_untrusted"], true);
        assert!(call("checkout", json!({"id": mr, "include_untrusted": true}))["error"].is_string());
        // list_tasks：類型篩選與新的觸發數
        let user = s.add("mine", "", "user").unwrap();
        let ids = |kind: Value| -> Vec<i64> {
            call("list_tasks", kind)["result"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["id"].as_i64().unwrap())
                .collect()
        };
        assert_eq!(ids(json!({})), [mr, user]);
        assert_eq!(ids(json!({"kind": "mr"})), [mr]);
        assert_eq!(ids(json!({"kind": "user"})), [user]);
        assert!(ids(json!({"kind": "issue"})).is_empty());
        assert!(call("list_tasks", json!({"kind": "commit"}))["error"].is_string());
        let listed = call("list_tasks", json!({"kind": "mr"}));
        assert_eq!(listed["result"][0]["new_triggers"], 1);
        assert_eq!(listed["result"][0]["kind"], "mr");
    }

    /// 關閉的能力：core 在送給 oberon 之前就拒絕 (每個開關、每個 tool)
    #[test]
    fn disabled_switches_never_reach_oberon() {
        let (_t, s) = store();
        let mr = mr_task(&s);
        let ext = crate::tasks::External {
            kind: "issue".into(),
            project_id: 7,
            iid: 4,
            note_id: None,
            author: "alice".into(),
            web_url: String::new(),
            path: "g/p".into(),
            creator: "alice".into(),
        };
        let (issue, _) = s.add_external("Issue", "", "gitlab", "k2", &ext, false).unwrap();
        s.claim(issue, "main").unwrap();
        let calls = Arc::new(Mutex::new(vec![]));
        let mut env = gitlab_env(fake_oberon(Arc::new(Mutex::new("a".repeat(40))), calls.clone()));
        env.gitlab.allow = crate::config::AllowConfig {
            review_mr: false,
            process_issue: false,
            comment: false,
            issue_update: false,
            clone: false,
            push: false,
            create_mr: false,
            approve: false,
            mr_update: false,
        };
        let call = |op: &str, args: Value| -> Value {
            let line = json!({"id": 1, "op": op, "agent": "main", "args": args}).to_string();
            serde_json::from_str(&handle_line(&s, &env, line.as_bytes()).unwrap()).unwrap()
        };
        for (op, args, switch) in [
            ("checkout", json!({"id": mr}), "review_mr"),
            ("fetch_discussion", json!({"id": mr}), "review_mr"),
            ("checkout", json!({"id": issue}), "process_issue"),
            ("clone", json!({"project": "g/p"}), "clone"),
            ("comment", json!({"id": mr, "body": "x"}), "comment"),
            ("review", json!({"id": mr, "action": "request_changes"}), "comment"),
            ("review", json!({"id": mr, "action": "approve"}), "approve"),
            (
                "issue_update",
                json!({"id": issue, "add_labels": [], "remove_labels": []}),
                "issue_update",
            ),
            (
                "push",
                json!({"id": mr, "repo": "gitlab/7/mr-3/repo", "branch": "uran/x"}),
                "push",
            ),
            (
                "create_mr",
                json!({"id": mr, "branch": "uran/x", "title": "t", "description": "d"}),
                "create_mr",
            ),
            ("mr_update", json!({"id": mr, "add_reviewers": ["alice"]}), "mr_update"),
        ] {
            let r = call(op, args);
            let err = r["error"].as_str().unwrap_or_default();
            assert!(err.contains(&format!("gitlab.allow.{switch} is off")), "{op}: {r}");
        }
        assert!(calls.lock().unwrap().is_empty(), "{:?}", calls.lock().unwrap());
    }

    fn mr_task(s: &Store) -> i64 {
        let ext = crate::tasks::External {
            kind: "mr".into(),
            project_id: 7,
            iid: 3,
            note_id: None,
            author: "alice".into(),
            web_url: String::new(),
            path: "g/p".into(),
            creator: "alice".into(),
        };
        let (id, _) = s.add_external("MR", "", "gitlab", "k", &ext, false).unwrap();
        s.claim(id, "main").unwrap();
        id
    }

    #[test]
    fn approve_needs_the_users_approval_once() {
        let (_t, s) = store();
        let id = mr_task(&s);
        let sha1 = "a".repeat(40);
        let head = Arc::new(Mutex::new(sha1.clone()));
        let calls = Arc::new(Mutex::new(vec![]));
        let env = gitlab_env(fake_oberon(head.clone(), calls.clone()));
        let call = |line: Value| -> Value {
            serde_json::from_str(&handle_line(&s, &env, line.to_string().as_bytes()).unwrap()).unwrap()
        };
        let review = |extra: Value| {
            let mut args = json!({"id": id, "action": "approve"});
            if let Some(a) = extra.get("approval_id") {
                args["approval_id"] = a.clone();
            }
            json!({"id": 1, "op": "review", "agent": "main", "args": args})
        };
        let r = call(review(json!({})));
        let ap = r["result"]["pending_approval"].as_i64().unwrap();
        assert_eq!(
            call(review(json!({})))["result"]["pending_approval"],
            ap,
            "same request, same approval"
        );
        assert!(
            s.approval(ap).unwrap().unwrap().summary.contains(&sha1),
            "the user sees the commit"
        );
        let status =
            |agent: &str| call(json!({"id": 1, "op": "approval_status", "agent": agent, "args": {"approval_id": ap}}));
        assert_eq!(status("main")["result"]["status"], "pending");
        assert_eq!(status("other")["ok"], false, "other agents cannot see it");
        // 未核准、被別人用都不行
        assert!(
            call(review(json!({"approval_id": ap})))["error"]
                .as_str()
                .unwrap()
                .contains("not approved")
        );
        s.decide(ap, true).unwrap();
        let mut stolen = review(json!({"approval_id": ap}));
        stolen["agent"] = json!("other");
        assert_eq!(call(stolen)["ok"], false);
        // 核准的請求不可拿去做另一個動作
        let mut other = review(json!({"approval_id": ap}));
        other["args"]["action"] = json!("unapprove");
        assert_eq!(call(other)["ok"], false);
        let reviews = || {
            calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(op, _)| op == "review")
                .map(|(_, a)| a.clone())
                .collect::<Vec<_>>()
        };
        assert!(reviews().is_empty(), "nothing reaches GitLab before approval");
        // 使用一次：oberon 收到核准時的 HEAD (不是 agent 提供的)
        assert_eq!(call(review(json!({"approval_id": ap})))["ok"], true);
        assert_eq!(reviews().len(), 1);
        assert_eq!(reviews()[0]["expect_sha"], json!(sha1));
        assert!(
            call(review(json!({"approval_id": ap})))["error"]
                .as_str()
                .unwrap()
                .contains("not approved")
        );
        // MR 有新的 commit：新的核准請求
        *head.lock().unwrap() = "b".repeat(40);
        let ap2 = call(review(json!({})))["result"]["pending_approval"].as_i64().unwrap();
        assert_ne!(ap2, ap);
        // oberon 回傳格式錯誤的 sha：拒絕 (fail closed)
        *head.lock().unwrap() = "../x".into();
        assert_eq!(call(review(json!({})))["ok"], false);
    }

    #[test]
    fn ci_push_is_bound_to_the_approved_commit() {
        let (_t, s) = store();
        let id = mr_task(&s);
        let sha1 = "c".repeat(40);
        let head = Arc::new(Mutex::new(sha1.clone()));
        let calls = Arc::new(Mutex::new(vec![]));
        let env = gitlab_env(fake_oberon(head.clone(), calls.clone()));
        let call = |args: Value| -> Value {
            let line = json!({"id": 1, "op": "push", "agent": "main", "args": args});
            serde_json::from_str(&handle_line(&s, &env, line.to_string().as_bytes()).unwrap()).unwrap()
        };
        let slot = s.lease_slot("main", 7, "g/p", id).unwrap();
        let base = json!({"id": id, "repo": slot.repo_rel(), "branch": "uran/fix"});
        let ap = call(base.clone())["result"]["pending_approval"].as_i64().unwrap();
        assert_eq!(s.pushed_project(id, "uran/fix").unwrap(), None, "not pushed yet");
        s.decide(ap, true).unwrap();
        // agent 之後改了分支：oberon 只會推核准時的 commit (expect_head)，不同就拒絕
        *head.lock().unwrap() = "d".repeat(40);
        let mut with = base.clone();
        with["approval_id"] = json!(ap);
        assert_eq!(call(with.clone())["ok"], true);
        let pushes: Vec<Value> = calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(op, _)| op == "push")
            .map(|(_, a)| a.clone())
            .collect();
        assert_eq!(pushes.len(), 2, "one check, then one push after approval");
        assert_eq!(
            (&pushes[1]["allow_ci"], &pushes[1]["expect_head"]),
            (&json!(true), &json!(sha1))
        );
        assert_eq!(s.pushed_project(id, "uran/fix").unwrap(), Some(Some(7)));
        assert_eq!(call(with)["ok"], false, "single use");
        // 核准綁定分支：拿去推別的分支不行
        let ap2 = call(base.clone())["result"]["pending_approval"].as_i64().unwrap();
        s.decide(ap2, true).unwrap();
        let mut other = json!({"id": id, "repo": "repo", "branch": "uran/other"});
        other["approval_id"] = json!(ap2);
        assert_eq!(call(other)["ok"], false);
    }

    /// gitlab.approval = auto：approve 與改到 CI 的 push 不建立核准、直接執行 (綁定當下的 HEAD／剛檢查過的 commit)，
    /// 寫進 events；預設 (ask) 與其他動作不受影響
    #[test]
    fn auto_approval_skips_the_gate_and_is_recorded() {
        let (_t, s) = store();
        let id = mr_task(&s);
        let sha = "c".repeat(40);
        let head = Arc::new(Mutex::new(sha.clone()));
        let calls = Arc::new(Mutex::new(vec![]));
        let mut env = gitlab_env(fake_oberon(head.clone(), calls.clone()));
        env.gitlab.approval.push_ci = "auto".into();
        env.gitlab.approval.approve = "auto".into();
        let call = |op: &str, args: Value| -> Value {
            let line = json!({"id": 1, "op": op, "agent": "main", "args": args});
            serde_json::from_str(&handle_line(&s, &env, line.to_string().as_bytes()).unwrap()).unwrap()
        };
        let r = call("review", json!({"id": id, "action": "approve"}));
        assert_eq!(r["ok"], true, "{r}");
        assert!(r["result"].get("pending_approval").is_none());
        let reviews: Vec<Value> = calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(op, _)| op == "review")
            .map(|(_, a)| a.clone())
            .collect();
        assert_eq!(reviews.len(), 1);
        assert_eq!(reviews[0]["expect_sha"], json!(sha));
        let slot = s.lease_slot("main", 7, "g/p", id).unwrap();
        let r = call("push", json!({"id": id, "repo": slot.repo_rel(), "branch": "uran/fix"}));
        assert_eq!(r["ok"], true, "{r}");
        let pushes: Vec<Value> = calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(op, _)| op == "push")
            .map(|(_, a)| a.clone())
            .collect();
        assert_eq!(pushes.len(), 2, "check, then push the checked commit");
        assert_eq!(
            (&pushes[1]["allow_ci"], &pushes[1]["expect_head"]),
            (&json!(true), &json!(sha))
        );
        assert!(s.approvals(true).unwrap().is_empty(), "no approval was created");
        let events: Vec<String> = s
            .conn_for_tests()
            .prepare("SELECT event FROM events WHERE task_id = ?1")
            .unwrap()
            .query_map([id], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            events
                .iter()
                .any(|e| e == &format!("auto-approved review approve {sha}")),
            "{events:?}"
        );
        assert!(
            events.iter().any(|e| e == &format!("auto-approved push ci {sha}")),
            "{events:?}"
        );
        // 只有 approve 為 auto：push 仍要核准
        env.gitlab.approval.push_ci = "ask".into();
        let call = |op: &str, args: Value| -> Value {
            let line = json!({"id": 1, "op": op, "agent": "main", "args": args});
            serde_json::from_str(&handle_line(&s, &env, line.to_string().as_bytes()).unwrap()).unwrap()
        };
        let r = call(
            "push",
            json!({"id": id, "repo": slot.repo_rel(), "branch": "uran/fix2"}),
        );
        assert!(r["result"]["pending_approval"].is_i64(), "{r}");
    }

    /// link_repo：登記 agent 資料夾內的 repo (範圍、push 開關、路徑穿越、gitlab/ 底下拒絕)；push 只能推登記的路徑、
    /// 推到登記的專案；任務結束時刪除登記；不影響 clone 的 slot 編號與重用；push 的核准原因 (空專案、超過上限)
    #[test]
    fn link_repo_registers_a_folder_for_push() {
        let (_t, s) = store();
        let calls = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        let c2 = calls.clone();
        let reply = Arc::new(Mutex::new(json!({"head": "a".repeat(40), "branch": "uran/x"})));
        let r2 = reply.clone();
        let mut env = gitlab_env(Oberon::fake(move |op, args| {
            c2.lock().unwrap().push((op.to_string(), args.clone()));
            match (op, args["project"].as_str()) {
                ("resolve_project", Some("g/q")) => Ok(json!({"project_id": 8, "path": "g/q"})),
                ("resolve_project", Some("other/x")) => Ok(json!({"project_id": 99, "path": "other/x"})),
                ("push", _) => Ok(r2.lock().unwrap().clone()),
                _ => Ok(json!({"ok": true})),
            }
        }));
        env.gitlab.groups = vec!["g".into()];
        let call = |env: &Env, op: &str, args: Value| -> Value {
            let line = json!({"id": 1, "op": op, "agent": "main", "args": args}).to_string();
            serde_json::from_str(&handle_line(&s, env, line.as_bytes()).unwrap()).unwrap()
        };
        let err = |v: &Value| v["error"].as_str().unwrap_or_default().to_string();
        for (bad, why) in [
            (json!({"path": "../x", "project": "g/q"}), "inside /workspace/main/"),
            (
                json!({"path": "/workspace/other/app", "project": "g/q"}),
                "inside /workspace/main/",
            ),
            (json!({"path": "a/.git", "project": "g/q"}), "inside /workspace/main/"),
            (
                json!({"path": "gitlab/g/p/1/repo", "project": "g/q"}),
                "outside gitlab/",
            ),
            (
                json!({"path": "GitLab/g/p/1/repo", "project": "g/q"}),
                "outside gitlab/",
            ),
            (json!({"path": "app", "project": "../g"}), "numeric id"),
            (json!({"path": "app", "project": "other/x"}), "not in the gitlab scope"),
            (json!({"path": "app", "project": "g/q", "id": 1}), "unknown field"),
        ] {
            assert!(err(&call(&env, "link_repo", bad.clone())).contains(why), "{bad}");
        }
        let v = call(
            &env,
            "link_repo",
            json!({"path": "/workspace/main/app/", "project": "g/q"}),
        );
        let id = v["result"]["id"].as_i64().unwrap_or_else(|| panic!("{v}"));
        assert_eq!(v["result"]["repo"], "/workspace/main/app");
        let resolve = calls
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|c| c.0 == "resolve_project")
            .cloned()
            .unwrap();
        assert_eq!(
            resolve.1["purpose"], "link",
            "oberon checks allow.push, not allow.clone"
        );
        assert_eq!(s.get(id).unwrap().unwrap().ext.unwrap().kind, "repo");
        // push：只能推登記的路徑，推到登記的專案
        assert!(
            err(&call(
                &env,
                "push",
                json!({"id": id, "repo": "other", "branch": "uran/x"})
            ))
            .contains("clone this task holds")
        );
        assert_eq!(
            call(&env, "push", json!({"id": id, "repo": "app", "branch": "uran/x"}))["ok"],
            true
        );
        let push = calls
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|c| c.0 == "push")
            .cloned()
            .unwrap();
        assert_eq!(
            (push.1["project_id"].clone(), push.1["repo"].clone()),
            (json!(8), json!("app"))
        );
        // 空專案、超過上限：需要核准 (push_ci = auto 也一樣)，摘要寫明原因；核准後帶 allow_large 推送
        env.gitlab.approval.push_ci = "auto".into();
        *reply.lock().unwrap() = json!({"needs_approval": true, "reasons": ["initial", "large"], "head": "b".repeat(40),
            "commits": 120, "bytes": 80 * 1024 * 1024, "ci_files": [], "ci_primary": []});
        let v = call(&env, "push", json!({"id": id, "repo": "app", "branch": "uran/init"}));
        let ap = v["result"]["pending_approval"]
            .as_i64()
            .unwrap_or_else(|| panic!("{v}"));
        let summary = s.approval(ap).unwrap().unwrap().summary;
        assert!(
            summary.starts_with("FIRST PUSH to an empty project") && summary.contains("LARGE"),
            "{summary}"
        );
        s.decide(ap, true).unwrap();
        *reply.lock().unwrap() = json!({"head": "b".repeat(40), "branch": "uran/init"});
        assert_eq!(
            call(
                &env,
                "push",
                json!({"id": id, "repo": "app", "branch": "uran/init", "approval_id": ap})
            )["ok"],
            true
        );
        let push = calls
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|c| c.0 == "push")
            .cloned()
            .unwrap();
        assert_eq!(
            (push.1["allow_large"].clone(), push.1["expect_head"].clone()),
            (json!(true), json!("b".repeat(40)))
        );
        // oberon 回報不明的原因：拒絕 (fail closed)
        *reply.lock().unwrap() = json!({"needs_approval": true, "reasons": ["whatever"], "head": "c".repeat(40)});
        assert!(
            err(&call(
                &env,
                "push",
                json!({"id": id, "repo": "app", "branch": "uran/y"})
            ))
            .contains("invalid push result")
        );
        // 結束時刪除登記；clone 的 slot 編號不受影響
        s.complete(id, "main", Status::Done, "ok").unwrap();
        assert!(s.slot_for_repo(id, "app").unwrap().is_none());
        let t = s.add("t", "", "user").unwrap();
        s.claim(t, "main").unwrap();
        assert_eq!(s.lease_slot("main", 8, "g/q", t).unwrap().n, 1);
    }

    /// mr_update：開關、只能用在 MR 任務本身或這個任務開的 MR、只能指定信任名單內的人或 bot (core 先拒絕)
    #[test]
    fn mr_update_is_limited_to_own_mrs_and_trusted_users() {
        let (_t, s) = store();
        let id = mr_task(&s);
        let calls = Arc::new(Mutex::new(vec![]));
        let mut env = gitlab_env(fake_oberon(Arc::new(Mutex::new("a".repeat(40))), calls.clone()));
        let call = |env: &Env, args: Value| -> Value {
            let line = json!({"id": 1, "op": "mr_update", "agent": "main", "args": args});
            serde_json::from_str(&handle_line(&s, env, line.to_string().as_bytes()).unwrap()).unwrap()
        };
        let err = |v: Value| v["error"].as_str().unwrap_or_default().to_string();
        assert!(err(call(&env, json!({"id": id, "add_reviewers": ["alice"]}))).contains("mr_update is off"));
        env.gitlab.allow.mr_update = true;
        let ok = call(
            &env,
            json!({"id": id, "add_reviewers": ["URAN-BOT"], "remove_reviewers": ["alice"]}),
        );
        assert_eq!(ok["ok"], true, "{ok}");
        let last = calls.lock().unwrap().last().cloned().unwrap();
        assert_eq!(last.0, "mr_update");
        assert_eq!(
            (last.1["project_id"].clone(), last.1["iid"].clone()),
            (json!(7), json!(3))
        );
        for (bad, why) in [
            (json!({"id": id, "add_reviewers": ["mallory"]}), "not a trusted user"),
            (json!({"id": id, "add_reviewers": ["a&b"]}), "not a trusted user"),
            (json!({"id": id}), "1..=10"),
            (json!({"id": id, "add_reviewers": vec!["alice"; 11]}), "1..=10"),
            (
                json!({"id": id, "mr": 99, "add_reviewers": ["alice"]}),
                "one it created",
            ),
            (
                json!({"id": id, "add_reviewers": ["alice"], "project_id": 8}),
                "unknown field",
            ),
            (json!({"id": id, "remove_reviewers": ["a b"]}), "invalid reviewer"),
        ] {
            assert!(err(call(&env, bad.clone())).contains(why), "{bad}");
        }
        // 移除不在名單的人：可以 (安全的方向)
        assert_eq!(
            call(&env, json!({"id": id, "remove_reviewers": ["mallory"]}))["ok"],
            true
        );
        // agent 寫的事件不算 (只看 uran 記錄的 created mr)
        s.event(id, "main", "created mr 8!13").unwrap();
        assert!(err(call(&env, json!({"id": id, "mr": 13, "add_reviewers": ["alice"]}))).contains("one it created"));
        // 這個任務開的 MR：可以；其他 agent 不行
        s.event(id, "uran", "created mr 8!12").unwrap();
        assert_eq!(
            call(&env, json!({"id": id, "mr": 12, "add_reviewers": ["uran-bot"]}))["ok"],
            true
        );
        let last = calls.lock().unwrap().last().cloned().unwrap();
        assert_eq!(
            (last.1["project_id"].clone(), last.1["iid"].clone()),
            (json!(8), json!(12))
        );
        let line = json!({"id": 1, "op": "mr_update", "agent": "other", "args": {"id": id, "mr": 12, "add_reviewers": ["alice"]}});
        let v: Value = serde_json::from_str(&handle_line(&s, &env, line.to_string().as_bytes()).unwrap()).unwrap();
        assert_eq!(v["ok"], false);
    }

    #[test]
    fn secret_digests_cover_plain_hex_and_base64() {
        let d = secret_digests(&["glpat-secret-1".into(), "short".into()]);
        assert_eq!(d.len(), 3, "short secrets are skipped");
        // rolling hash：獨立驗算 "abc" = ((97·257) + 98)·257 + 99 = 6_432_038
        assert_eq!(rolling(b"abc"), 6_432_038);
        assert_eq!(d[0]["rk"], json!(rolling(b"glpat-secret-1")));
        let hashes: Vec<&str> = d.iter().map(|v| v["sha256"].as_str().unwrap()).collect();
        assert!(hashes.contains(&crate::assets::sha256_hex(b"glpat-secret-1").as_str()));
        assert!(hashes.contains(&crate::assets::sha256_hex(b"676c7061742d7365637265742d31").as_str()));
        assert!(hashes.contains(&crate::assets::sha256_hex(b"Z2xwYXQtc2VjcmV0LTE").as_str()));
        assert!(
            !d.iter().any(|v| v.to_string().contains("glpat")),
            "secrets themselves are not sent"
        );
    }

    #[test]
    fn oversized_line_ends_the_channel() {
        let (_t, s) = store();
        let mut input = r#"{"id":1,"op":"list_tasks","agent":"main","args":{}}"#.as_bytes().to_vec();
        input.push(b'\n');
        input.extend(std::iter::repeat_n(b'a', MAX_LINE + 1));
        input.extend(b"\n{\"id\":2,\"op\":\"list_tasks\",\"agent\":\"main\",\"args\":{}}\n");
        let mut out = Vec::new();
        assert!(serve(&s, &Env::default(), &|| unreachable!(), &input[..], &mut out).is_err());
        let text = String::from_utf8(out).unwrap();
        assert_eq!(
            text.lines().count(),
            1,
            "only the request before the oversized line is answered"
        );
    }

    #[test]
    fn only_a_uran_daemon_counts_as_running() {
        // 自己 (測試程序) 不是 `uran daemon`：殘留的 pid 檔指向其他程序時不能當成 daemon
        assert!(!is_daemon(std::process::id()));
        assert!(!is_daemon(4_194_300));
        assert!(!is_daemon(0));
    }

    #[test]
    fn serve_answers_each_line() {
        let (_t, s) = store();
        s.add("t", "", "user").unwrap();
        let input = b"{\"id\":1,\"op\":\"list_tasks\",\"agent\":\"main\"}\ngarbage\n{\"id\":2,\"op\":\"nope\",\"agent\":\"main\"}\n";
        let mut out = Vec::new();
        serve(&s, &Env::default(), &|| unreachable!(), &input[..], &mut out).unwrap();
        let lines: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(
            (lines[0]["id"].as_u64(), lines[0]["ok"].as_bool()),
            (Some(1), Some(true))
        );
        assert_eq!(
            (lines[1]["id"].as_u64(), lines[1]["ok"].as_bool()),
            (Some(2), Some(false))
        );
    }

    fn sv(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn ci_summary_puts_the_ci_config_first() {
        let sha = "e".repeat(40);
        // 25 個排序在前的誘餌 + 最後才出現的根 `.gitlab-ci.yml` (舊版只取前 20 個，根設定會被藏起來)
        let mut files: Vec<String> = (0..25).map(|i| format!("-a{i:02}.gitlab-ci.yml")).collect();
        files.push(".gitlab-ci.yml".into());
        for primary in [sv(&[".gitlab-ci.yml"]), vec![]] {
            let s = ci_push_summary(
                crate::tasks::MAX_SUMMARY,
                "uran/x",
                &sha,
                "g/p",
                Some(3),
                &files,
                &primary,
            );
            assert!(
                s.starts_with(&format!(
                    "push uran/x ({sha}) to g/p: 3 commits, changes 26 CI files; CI config: \".gitlab-ci.yml\"; other: \"-a00.gitlab-ci.yml\", \"-a01.gitlab-ci.yml\""
                )),
                "{s}"
            );
            assert!(s.ends_with("\"-a24.gitlab-ci.yml\""), "all fit: {s}");
            assert_eq!(s.matches(".gitlab-ci.yml\"").count(), 26);
        }
        // 自訂的設定檔 (oberon 的 ci_primary) 排最前；`.gitlab/` 次之；ci_primary 中不在 ci_files 的忽略；重複只算一次
        let files = sv(&["-z.gitlab-ci.yml", ".gitlab/t.yml", "ci/pipeline.yml", ".gitlab/t.yml"]);
        let s = ci_push_summary(
            crate::tasks::MAX_SUMMARY,
            "uran/x",
            &sha,
            "g/p",
            Some(1),
            &files,
            &sv(&["ci/pipeline.yml", "src/main.rs"]),
        );
        assert_eq!(
            s,
            format!(
                "push uran/x ({sha}) to g/p: 1 commit, changes 3 CI files; CI config: \"ci/pipeline.yml\"; other: \".gitlab/t.yml\", \"-z.gitlab-ci.yml\""
            )
        );
        // commits 不明、沒有 CI 設定本身
        let s = ci_push_summary(
            crate::tasks::MAX_SUMMARY,
            "uran/x",
            &sha,
            "g/p",
            None,
            &sv(&[".gitlab/a.yml"]),
            &[],
        );
        assert_eq!(
            s,
            format!("push uran/x ({sha}) to g/p: ? commits, changes 1 CI file; \".gitlab/a.yml\"")
        );
    }

    #[test]
    fn ci_summary_keeps_the_count_within_the_limit() {
        let sha = "f".repeat(40);
        // 30 個 300 字元的誘餌，自訂設定檔夾在中間
        let mut files: Vec<String> = (0..30)
            .map(|i| format!("x/{i:02}{}.gitlab-ci.yml", "a".repeat(282)))
            .collect();
        assert_eq!(files[0].chars().count(), 300);
        files.insert(15, "ci/pipeline.yml".into());
        let s = ci_push_summary(
            crate::tasks::MAX_SUMMARY,
            "uran/x",
            &sha,
            "g/p",
            Some(1),
            &files,
            &sv(&["ci/pipeline.yml"]),
        );
        // 獨立驗算：開頭 92 字元 + "; CI config: " 13 + "\"ci/pipeline.yml\"" 17 = 122；
        // 第一個其他檔 "; other: " 9 + 引號內 120 字元與兩個引號 122 + "…" 1 = 132 → 254；
        // 之後每個 ", " 2 + 123 = 125，保留 "; … and 31 more" 15 字元：254 + 125k + 15 ≤ 2000 → k = 13；
        // 共顯示 1 + 1 + 13 = 15 個，剩 31 - 15 = 16 個；總長 254 + 125·13 + "; … and 16 more" 15 = 1894
        assert!(
            s.starts_with(&format!(
                "push uran/x ({sha}) to g/p: 1 commit, changes 31 CI files; CI config: \"ci/pipeline.yml\"; other: \"x/00aaa"
            )),
            "{s}"
        );
        assert!(s.ends_with("; … and 16 more"), "{s}");
        assert_eq!(s.chars().count(), 1894);
        assert_eq!(s.matches("\"…").count(), 14, "truncated paths are marked");
        // 存進 Task List (2000 字元上限) 後仍完整
        let (_t, store) = store();
        let id = store.add("t", "", "user").unwrap();
        let ap = store.request_approval(id, "main", "push ci", "h", &s, "").unwrap();
        assert_eq!(store.approval(ap).unwrap().unwrap().summary, s);
    }

    #[test]
    fn ci_summary_escapes_fake_separators_and_controls() {
        let sha = "1".repeat(40);
        let files = sv(&[
            "a.gitlab-ci.yml\", \".gitlab-ci.yml",
            "evil, .gitlab-ci.yml",
            "x\n.gitlab-ci.yml",
            ".gitlab/\u{202E}lmy.ic\u{1b}[2J.yml",
            ".gitlab-ci.yml",
        ]);
        let s = ci_push_summary(
            crate::tasks::MAX_SUMMARY,
            "uran/x",
            &sha,
            "g/\u{1b}]0;p\u{7}",
            Some(2),
            &files,
            &sv(&[".gitlab-ci.yml"]),
        );
        assert_eq!(
            s,
            format!(
                "push uran/x ({sha}) to g/?]0;p?: 2 commits, changes 5 CI files; CI config: \".gitlab-ci.yml\"; \
                 other: \".gitlab/\\u{{202e}}lmy.ic\\u{{1b}}[2J.yml\", \"a.gitlab-ci.yml\\\", \\\".gitlab-ci.yml\", \
                 \"evil, .gitlab-ci.yml\", \"x\\n.gitlab-ci.yml\""
            )
        );
        assert!(!s.chars().any(|c| sanitize::is_unsafe(c) || c == '\n'));
        // 跳脫後變長的路徑也有上限
        let ctl = "\u{1b}".repeat(500);
        let s = ci_push_summary(crate::tasks::MAX_SUMMARY, "uran/x", &sha, "g/p", Some(1), &[ctl], &[]);
        assert!(s.chars().count() < 400 && s.ends_with('…'), "{s}");
    }

    #[test]
    fn ci_push_approval_shows_the_root_config() {
        let (_t, s) = store();
        let id = mr_task(&s);
        let sha = "c".repeat(40);
        let mut files: Vec<String> = (0..40).map(|i| format!("-{i:02}.gitlab-ci.yml")).collect();
        files.push(".gitlab-ci.yml".into());
        let h = sha.clone();
        let env = gitlab_env(Oberon::fake(move |_, _| {
            Ok(
                json!({"needs_approval": true, "head": h, "commits": 7, "ci_files": files, "ci_primary": [".gitlab-ci.yml"]}),
            )
        }));
        let repo = s.lease_slot("main", 7, "g/p", id).unwrap().repo_rel();
        let line =
            json!({"id": 1, "op": "push", "agent": "main", "args": {"id": id, "repo": repo, "branch": "uran/fix"}});
        let r: Value = serde_json::from_str(&handle_line(&s, &env, line.to_string().as_bytes()).unwrap()).unwrap();
        let ap = r["result"]["pending_approval"].as_i64().unwrap();
        let summary = s.approval(ap).unwrap().unwrap().summary;
        assert!(
            summary.starts_with(&format!(
                "push uran/fix ({sha}) to g/p: 7 commits, changes 41 CI files; CI config: \".gitlab-ci.yml\"; other: \"-00.gitlab-ci.yml\""
            )),
            "{summary}"
        );
        // `uran approval list` 的一行輸出不會被路徑換行
        assert!(!crate::sanitize::terminal_safe(&summary).contains('\n'));
        // oberon 回報要核准卻沒有 ci_files：拒絕 (fail closed)
        let env = gitlab_env(Oberon::fake(move |_, _| {
            Ok(json!({"needs_approval": true, "head": "c".repeat(40)}))
        }));
        let r: Value = serde_json::from_str(&handle_line(&s, &env, line.to_string().as_bytes()).unwrap()).unwrap();
        assert_eq!(r["ok"], false);
    }

    /// 設定的 workspace (不在 `$HOME` 底下時) 也不可出現在給 agent 的錯誤訊息；改變時 daemon 重新啟動
    #[test]
    fn configured_workspace_is_a_host_path_and_restarts_the_daemon() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = |ws: &str| {
            let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
            let cfg = crate::config::Config::with_workspace(Some(ws));
            super::super::Context::for_test(home, cfg)
        };
        let a = ctx("/Volumes/Work/agents");
        assert!(host_paths(&a).contains(&"/Volumes/Work/agents".to_string()));
        assert_ne!(
            config_stamp(&a).unwrap(),
            config_stamp(&ctx("/Volumes/Other/agents")).unwrap()
        );
        assert!(config_stamp(&ctx("relative")).is_err(), "invalid value fails closed");
    }

    #[test]
    fn replies_to_the_agent_hide_host_paths() {
        let (t, s) = store();
        let id = mr_task(&s);
        let host = t.path().display().to_string();
        let msg = format!("{host}/state/tasks.db: unable to open database file");
        let m = msg.clone();
        let mut env = gitlab_env(Oberon::fake(move |_, _| Err(m.clone())));
        env.host_paths = vec![host.clone()];
        let line = json!({"id": 1, "op": "comment", "agent": "main", "args": {"id": id, "body": "LGTM"}}).to_string();
        let r: Value = serde_json::from_str(&handle_line(&s, &env, line.as_bytes()).unwrap()).unwrap();
        assert_eq!(r["ok"], false);
        assert_eq!(r["error"], INTERNAL_ERROR);
        assert!(!r.to_string().contains(&host));
        // 一般的錯誤照常回給 agent
        let bad = json!({"id": 2, "op": "comment", "agent": "main", "args": {"id": id, "body": " "}}).to_string();
        let r: Value = serde_json::from_str(&handle_line(&s, &env, bad.as_bytes()).unwrap()).unwrap();
        assert!(r["error"].as_str().unwrap().contains("1..="), "{r}");
        // 慢請求另開 Task List 失敗 (訊息含路徑)：通用訊息
        let mut out = Vec::new();
        let open = || -> Result<Store> { Err(Error::new(msg.clone())) };
        serve(&s, &env, &open, line.as_bytes(), &mut out).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert!(out.contains(INTERNAL_ERROR) && !out.contains(&host), "{out}");
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_secrets_refuse_comments_and_pushes() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open_at(&tmp.path().join("u")).unwrap();
        // 未設定：略過 (不是錯誤)
        assert_eq!(known_secrets(&home), (vec![], vec![]));
        crate::secrets::set(&home, "github", "ghp_abcdefghijklmnop").unwrap();
        crate::secrets::set(&home, "anthropic-api-key", "sk-ant-xyz-0123456789").unwrap();
        let (found, bad) = known_secrets(&home);
        assert_eq!((found.len(), bad.len()), (2, 0));
        // 權限被放寬：讀不到 → 列為錯誤，不是略過
        let p = crate::secrets::path(&home, "github").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        let (found, bad) = known_secrets(&home);
        assert_eq!(found, ["sk-ant-xyz-0123456789"]);
        assert_eq!(bad.iter().map(|(n, _)| *n).collect::<Vec<_>>(), ["github"]);
        let (_, err) = daemon_secrets(&home);
        assert_eq!(err.as_deref(), Some(SECRETS_UNREADABLE));
        assert!(!SECRETS_UNREADABLE.contains('/'), "no host path for the agent");

        // daemon：留言、行內留言、push、create_mr 都在連 oberon 前拒絕
        let (_t, s) = store();
        let id = mr_task(&s);
        let calls = Arc::new(Mutex::new(vec![]));
        let c = calls.clone();
        let mut env = gitlab_env(Oberon::fake(move |op, _| {
            c.lock().unwrap().push(op.to_string());
            Ok(json!({"ok": true}))
        }));
        env.secrets_error = err;
        s.event(id, "main", "push uran/x").unwrap();
        for (op, args) in [
            ("comment", json!({"id": id, "body": "LGTM"})),
            ("comment", json!({"id": id, "body": "x", "file": "a.rs", "line": 3})),
            ("push", json!({"id": id, "repo": "repo", "branch": "uran/x"})),
            (
                "create_mr",
                json!({"id": id, "branch": "uran/x", "title": "t", "description": "d"}),
            ),
        ] {
            let line = json!({"id": 1, "op": op, "agent": "main", "args": args}).to_string();
            let r: Value = serde_json::from_str(&handle_line(&s, &env, line.as_bytes()).unwrap()).unwrap();
            assert_eq!(r["error"], SECRETS_UNREADABLE, "{op}: {r}");
        }
        assert!(calls.lock().unwrap().is_empty(), "nothing reaches oberon");
        // 秘密都讀得到時照常
        env.secrets_error = None;
        let line = json!({"id": 1, "op": "comment", "agent": "main", "args": {"id": id, "body": "LGTM"}}).to_string();
        let r: Value = serde_json::from_str(&handle_line(&s, &env, line.as_bytes()).unwrap()).unwrap();
        assert_eq!(r["ok"], true, "{r}");
    }
}
