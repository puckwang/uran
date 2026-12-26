//! Task List：`~/.uran/state/tasks.db` (SQLite、WAL、0600)。core daemon 與 `uran task` 共用。
//!
//! 狀態轉換只有這幾種，都以單一 `UPDATE … WHERE` 完成 (同時兩個 agent claim 只有一個成功)：
//!
//! | 轉換 | 誰 |
//! |---|---|
//! | (新增) → queued | 使用者 (`uran task add`)、GitLab (oberon 輪詢到的 MR review、Issue；以 `dedup_key` 去重) |
//! | queued → claimed | agent (`claim_task`) |
//! | claimed → done、failed | claim 它的 agent (`complete_task`) |
//! | queued、claimed → cancelled | 使用者 (`uran task cancel`) |
//! | claimed → queued (指定給對方) | claim 它的 agent (`transfer_task`)、使用者 (WebUI 轉移) |
//!
//! 每次轉換寫一筆 `events` 與主機稽核 (`state/audit/`)。
//!
//! v0 沒有 ACL：agent 名稱來自 MCP 請求的 `X-Uran-Agent` header，沒有認證，agent 可以冒用其他名稱。
//! 「只有 claim 它的 agent 能完成」防的是誤操作，不是惡意的 agent。
//!
//! 外部來源 (GitLab) 的任務：建立者不是觸發者或信任的使用者 (`trigger_users`、`trusted_users`) 時標示 `untrusted`；`ext` 記錄對應的 MR 或 Issue
//! (GitLab 操作只用 `ext` 的數字欄位，不用標題或內文)。
//!
//! `approvals`：需要使用者核准的 agent 操作 (改 CI 設定的 push、approve)。agent 請求 → `pending`，
//! 使用者 `uran approval approve|deny` → `approved`／`denied`，agent 以同樣的內容重試時 → `used` (只能用一次)；
//! 請求後 24 小時未處理、或核准後 24 小時未使用 → `expired`。核准綁定請求內容的 hash：內容不同即不適用。
//! 任務取消時、Agent 刪除或改名時，它的等待中與已核准未使用的核准也標為 `expired` (之後不能再核准或使用)。
//!
//! 其他表：`repos` (agent 資料夾內登記的 repo，push 的依據)、
//! `auto_runs` (Auto 的每一次執行)。
//! 任務的轉移 ([`Store::transfer`]) 以單一 `UPDATE … WHERE claimed_by = 持有者` 完成：回到 queued 並指定給對方。

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::json;

use crate::audit::Audit;
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::time;

#[path = "artifacts.rs"]
pub mod artifacts;
#[path = "chats.rs"]
pub mod chats;
#[path = "checklists.rs"]
pub mod checklists;
#[path = "comment_reviews.rs"]
pub mod comment_reviews;
#[path = "confirmations.rs"]
pub mod confirmations;
#[path = "dashboard.rs"]
pub mod dashboard;
#[path = "flow_reviews.rs"]
pub mod flow_reviews;
#[path = "flows.rs"]
pub mod flows;
#[path = "gitlab_watch.rs"]
pub mod gitlab_watch;
#[path = "handoffs.rs"]
pub mod handoffs;
#[path = "host_mail.rs"]
pub mod host_mail;
#[path = "host_requests.rs"]
pub mod host_requests;
#[path = "improve.rs"]
pub mod improve;
#[path = "lobby.rs"]
pub mod lobby;
#[path = "quota_waits.rs"]
pub mod quota_waits;
#[path = "restored.rs"]
pub mod restored;
#[path = "scan_holds.rs"]
pub mod scan_holds;
#[path = "schedules.rs"]
pub mod schedules;
#[path = "server_shares.rs"]
pub mod server_shares;
#[path = "talks.rs"]
pub mod talks;
#[path = "uploads.rs"]
pub mod uploads;
#[path = "usage_stats.rs"]
pub mod usage_stats;

/// Auto 的執行因 core daemon 重啟而中斷、任務送回佇列的事件 ([`Store::requeue_interrupted`])
pub const REQUEUE_INTERRUPTED: &str = "requeue (auto: the core daemon restarted during the run)";
pub const FILE: &str = "state/tasks.db";
/// 核准的有效期：等待中的從請求起算，已核准的從核准的時間起算 (核准後未使用即過期)
pub const APPROVAL_TTL_MS: i64 = 24 * 3600 * 1000;
/// 已結束的核准 (拒絕、過期、用過) 保留的天數：之後刪除 (任務仍在進行中的保留)
pub const APPROVAL_KEEP_DAYS: i64 = 30;
/// 核准仍可使用的條件：不綁任務 (task 0)，或綁定的任務存在且沒有取消 (`approvals` 表的條件，fail closed)
const LIVE_APPROVAL_TASK: &str = "(approvals.task_id = 0 OR EXISTS (SELECT 1 FROM tasks WHERE tasks.id = approvals.task_id AND tasks.status != 'cancelled'))";
/// 任務回合自己再 claim 它的任務 (事件，後接 session)
const CLAIMED_IN_RUN: &str = "claimed in run ";
/// 在對話中 claim (事件，後接對話 id)：每個回合是新的 session，對話才認得出之後是誰在處理
const CLAIMED_IN_CHAT: &str = "claimed in chat ";
/// 改名的 Agent 近期做過的不受信任任務 (actor 為新名稱)：改名後仍算 ([`Store::has_untrusted_work`])
const RENAMED_FROM: &str = "claimant renamed from ";
/// 在 `uran agent` 的 session 中 claim (事件，後接 session)
const CLAIMED_IN_SESSION: &str = "claimed in session ";

/// 目前這次 claim 是誰做的 ([`Store::claimant`])
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Claimant {
    Chat(String),
    Session(String),
}

/// agent 要持有任務才能用的核准 (`approvals` 表的條件)。其他的在任務結束後仍有效：回覆 (`reply`)、套件與轉送由 uran 執行，
/// 提問 (`ask`) 只供查詢
const NEEDS_CLAIM: &str =
    "(action LIKE 'gitlab %' OR action LIKE 'github %' OR action IN ('related mrs', 'read mr', 'transfer'))";
pub const MAX_TITLE: usize = 200;
/// 核准摘要的上限 (字元數)；超過的部分截掉，重要的內容要放在前面
pub const MAX_SUMMARY: usize = 2000;
/// 每個 agent 同時等待中的核准上限：使用者看得完，一個 agent 也不能把別人的擠出清單
pub const MAX_PENDING_PER_AGENT: i64 = uran_web_proto::agents::DEFAULT_PENDING_APPROVALS as i64;
/// 等待中的核准已滿時附在錯誤後：上限由使用者調整 (agent 自己不能改)
pub(crate) fn raise_hint(agent: &str, flag: &str) -> String {
    format!("Only the user can raise it: Agent settings in the WebUI, or `uran agent {agent} {flag} <N> --yes`")
}
/// 核准記下的參數上限 (位元組)
pub const MAX_APPROVAL_ARGS: usize = 64 * 1024;
pub const MAX_BODY: usize = 64 * 1024;
pub const MAX_RESULT: usize = 64 * 1024;
/// 以 `notice <state>` 事件排隊、送到 GitLab 的狀態 (大 MR 的確認結果、使用者取消)
pub const NOTICE_STATES: [&str; 7] = [
    "queued",
    "declined",
    "expired",
    "cancelled",
    "needs-human",
    "reviewing",
    "working",
];
/// `list_tasks` 一次最多回傳的筆數
pub const LIST_LIMIT: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Queued,
    Claimed,
    Done,
    Failed,
    Cancelled,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Queued => "queued",
            Status::Claimed => "claimed",
            Status::Done => "done",
            Status::Failed => "failed",
            Status::Cancelled => "cancelled",
        }
    }

    fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "queued" => Status::Queued,
            "claimed" => Status::Claimed,
            "done" => Status::Done,
            "failed" => Status::Failed,
            "cancelled" => Status::Cancelled,
            other => return Err(Error::new(format!("tasks.db: unknown status {other:?}"))),
        })
    }
}

/// MR／Issue 的任務 (`tasks` 的條件)：由 GitLab 觸發的，與使用者指定而已確認的
const ITEM_TASK: &str =
    "(source = 'gitlab' OR (source = 'user' AND COALESCE(json_extract(ext, '$.web_url'), '') != ''))";

/// 會建立 bot draft note 的任務事件 (`gitlab.mr.comment_draft`)：留言與要求修改
pub const DRAFT_SOURCES: [&str; 2] = ["comment", "review request_changes"];

/// 建立 draft note 的任務事件：`<來源> (draft <id>)`
pub fn draft_created(source: &str, draft_id: u64) -> String {
    format!("{source} (draft {draft_id})")
}

fn parse_draft_id(s: &str) -> Option<u64> {
    // 只接受十進位的正整數 (前導 0、符號、空白都不是)
    (!s.is_empty() && !s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

fn parse_draft_created(event: &str) -> Option<u64> {
    DRAFT_SOURCES.iter().find_map(|src| {
        event
            .strip_prefix(src)?
            .strip_prefix(" (draft ")?
            .strip_suffix(')')
            .and_then(parse_draft_id)
    })
}

/// 以 `prefix` (結尾為 ASCII) 開頭的文字的範圍 `[開始, 結束)`：比對開頭時可用 index (`LIKE`、`substr` 會掃整張表)
fn prefix_bounds(prefix: &str) -> [String; 2] {
    let mut end = prefix.to_string();
    if let Some(c) = end.pop().filter(|c| c.is_ascii() && *c != '\x7f') {
        end.push((c as u8 + 1) as char);
    }
    [prefix.to_string(), end]
}

/// `events`、`tasks` 不刪除：以下查詢都要用到 index (`+id` 不讓排序選用 rowid 而掃整張表)
const DRAFTS_SQL: &str = "SELECT id, task_id, ts_ms, event, actor FROM events
    WHERE event >= ?1 AND event < ?2 OR event >= ?3 AND event < ?4
       OR event >= ?5 AND event < ?6 OR event >= ?7 AND event < ?8 ORDER BY +id";
const BRANCH_HEAD_SQL: &str = "SELECT event FROM events WHERE event >= ?1 AND event < ?2 ORDER BY +id DESC LIMIT 1";
const ITEM_CHAIN_SQL: &str = "SELECT chain FROM tasks
    WHERE dedup_key IS NOT NULL AND dedup_key >= ?1 AND dedup_key < ?2 ORDER BY +id DESC LIMIT 1";
const EVENTS_SINCE_SQL: &str =
    "SELECT ts_ms, task_id, actor, event FROM events WHERE ts_ms >= ?1 ORDER BY ts_ms DESC, id DESC LIMIT ?2";

/// 追蹤中的 bot draft note ([`Store::open_drafts`])
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedDraft {
    pub task_id: i64,
    pub draft_id: u64,
    pub created_ms: i64,
    /// 建立紀錄的事件 id (與 [`Store::last_event_id`] 比較先後)
    pub event_id: i64,
}

/// 外部來源 (GitLab) 的 MR 或 Issue
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct External {
    /// `mr`、`issue` 或 `repo` (agent 以 `clone` 建立，只能 push 與開 MR)
    pub kind: String,
    pub project_id: u64,
    pub iid: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_id: Option<u64>,
    pub author: String,
    pub web_url: String,
    /// `group/project` (oberon 回報)
    #[serde(default)]
    pub path: String,
    /// MR 或 Issue 的建立者
    #[serde(default)]
    pub creator: String,
}

/// 需要使用者核准的操作
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Approval {
    pub id: i64,
    pub task_id: i64,
    pub agent: String,
    pub action: String,
    /// 給使用者看的摘要 (已清除控制字元)
    pub summary: String,
    /// 核准綁定的內部資料 (例如 commit)：重送時由 core 讀回，不由 agent 提供
    pub detail: String,
    pub status: String,
    pub created: String,
    pub expires: String,
    /// 核准者：`user`、`auto` (權限模式)、`agent:<名稱>` (主對話)；未決定時為 None
    pub decided_by: Option<String>,
    /// push 要核准的原因 (以空白分隔)；其他核准為 None
    pub reasons: Option<String>,
    /// 摘要沒有列出要送出的全文 (以 [`Store::approval_body`] 看)
    pub partial: bool,
    /// 請求它的 WebUI 對話 (`uran agent` 的 session 沒有)
    pub chat: Option<String>,
}

/// WebUI 的通知 ([`Store::notice_add`])
#[derive(Debug, Clone)]
pub struct Notice {
    pub id: i64,
    pub created: String,
    pub agent: String,
    /// `action` (權限模式 notify 的核准動作)、`rule` (notify 的規則)、`parent` (主對話的核准)、`grant` (暫時允許)
    pub kind: String,
    pub text: String,
    pub approval_id: Option<i64>,
    pub seen: bool,
    /// 相關核准目前的狀態 (主對話的核准在 30 秒內可取消)
    pub approval_status: Option<String>,
    /// 主對話的核准生效的時間 (epoch ms)；不會自動生效的通知為 None
    pub due_ms: Option<i64>,
    /// Agent 發的通知 ([`AGENT_NOTICE`]) 所屬的對話與它的標題 (對話已刪除時沒有標題)
    pub chat: Option<String>,
    pub chat_title: Option<String>,
    /// 發的時候處理過不受信任的內容
    pub untrusted: bool,
}

/// Agent 以 `notify_user` 發的通知 (`notices.kind`)
pub const AGENT_NOTICE: &str = "agent";

/// 「讓 Agent 修改」結束、等你檢視 (`notices.kind`)。待辦由階段列出 (檢視前一直在)，不在 [`ALERT_NOTICES`]
pub const REVIEW_NOTICE: &str = "claude_review";
/// Agent 以 `tune_self` 改了自己的設定 (`notices.kind`)
pub const TUNED_NOTICE: &str = "tuned";

/// Agent 以 `edit_flow` 改了流程 (`notices.kind`)
pub const FLOW_EDIT_NOTICE: &str = "flow_edit";

/// 要管理者注意、列入待辦的通知：push 的秘密與 key 形狀、批次分派暫停與放棄、
/// 排程等你啟用與被暫停、流程等你或停下來、開始不了的喚醒、Agent 改了自己的設定或流程、等容器的回合、清理的背景工作
pub const ALERT_NOTICES: [&str; 16] = [
    "tool_scan",
    "secret",
    "secret_pushed",
    "secret_allowed",
    "key_shape",
    "dispatch",
    "dispatch_dropped",
    "schedule",
    "flow",
    "wake",
    TUNED_NOTICE,
    FLOW_EDIT_NOTICE,
    "held",
    "background",
    // 跨主機的 Thread 連續互傳、Agent 分享 server 給其他主機
    "peers",
    "server",
];

/// 保留的通知數
pub const MAX_NOTICES: i64 = 500;

/// 一個 session 請求的核准：(id, action, status, decided_ms)
pub type SessionApproval = (i64, String, String, Option<i64>);

/// 結束的任務 ([`Store::ended_tasks`])
pub struct Ended {
    pub task: Task,
    /// 結束時間 (`updated_ms`，epoch 毫秒)
    pub ended_ms: i64,
    /// 最後一次的 Auto 執行
    pub last_run: Option<AutoRun>,
    /// 有對話處理過這個任務
    pub has_chat: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Task {
    pub id: i64,
    pub title: String,
    pub body: String,
    pub source: String,
    pub status: Status,
    pub claimed_by: Option<String>,
    pub created: String,
    pub updated: String,
    pub result: Option<String>,
    /// 標題與內文來自外部 (不可信)
    pub untrusted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ext: Option<External>,
    /// 等待使用者確認 (agent 看不到、不能 claim)
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub held: bool,
    /// 指定的 Agent：只有它能 claim，Auto 只交給它
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    /// 執行它的對話 (Thread 的任務，`docs/web/threads.md`「任務」)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    /// 父任務：開這段 Thread 的對話的任務 (多層 Thread 時)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_task: Option<i64>,
}

impl Task {
    /// 使用者指定的 MR、Issue，還在等 daemon 向 GitLab 取得資訊 (範圍與信任的檢查，[`Store::add_item_request`])
    pub fn is_unresolved_item(&self) -> bool {
        self.source == "user"
            && self
                .ext
                .as_ref()
                .is_some_and(|e| matches!(e.kind.as_str(), "mr" | "issue") && e.web_url.is_empty())
    }
}

/// agent 資料夾內登記的 repo (`repos`)：push 只能推這裡的 repo，推到登記的專案
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Repo {
    pub agent: String,
    /// agent 資料夾內的相對路徑
    pub path: String,
    pub project_id: u64,
    /// 登記時的 `group/project` (顯示用)
    pub project_path: String,
    pub created: String,
}

fn check_repo_project(r: &Repo, project_id: u64) -> Result<()> {
    if r.project_id == project_id {
        Ok(())
    } else {
        Err(Error::new(format!(
            "{} is already registered to another project (project {}); use another path",
            r.path, r.project_id
        )))
    }
}

/// 每個 agent 登記的 repo 上限 (`repos`)
pub const MAX_REPOS: usize = 500;

/// Auto 的一次執行 (`auto_runs`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AutoRun {
    pub run_id: i64,
    pub agent: String,
    pub task_id: i64,
    pub session: String,
    /// 同一個 Agent 的第幾個執行 (1..；舊紀錄為 0)
    pub slot: i64,
    pub started_ms: i64,
    pub ended_ms: Option<i64>,
    pub result: Option<String>,
    /// 使用者開始的 (任務的立即開始)；不送給 WebUI
    #[serde(skip)]
    pub by_user: bool,
}

/// 每個 agent 每分鐘最多的用量紀錄 (超過的丟棄)
pub const MAX_USAGE_PER_MINUTE: usize = 600;
/// USD → 百萬分之一 USD (WebUI 以整數傳遞)
pub fn micro_usd(usd: f64) -> u64 {
    if usd.is_finite() && usd > 0.0 {
        (usd * 1_000_000.0).round() as u64
    } else {
        0
    }
}

/// 一個回合一個 model 的金額上限 (USD)：超過的當作格式錯誤
pub const MAX_TURN_COST: f64 = 10_000.0;
/// 用量保留的天數
pub const USAGE_DAYS: i64 = 30;

/// hook 回報的一筆用量 (miranda 的 `POST /hook`)
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageEvent {
    pub kind: String,
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default)]
    pub skill: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// Bash 的指令或檔案路徑：只用於權限模式 notify 的通知 (不儲存)
    #[serde(default)]
    pub target: Option<String>,
    /// `notify` 比對到的規則：core 只認內嵌的規則
    #[serde(default)]
    pub rule: Option<String>,
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub cache_read_tokens: u64,
    #[serde(default)]
    pub cache_creation_tokens: u64,
    /// 其中 1 小時 TTL 的 cache write (不可大於 `cache_creation_tokens`)
    #[serde(default)]
    pub cache_creation_1h_tokens: u64,
    /// Claude Code 的 session id (`crate::transcript::valid_session_id`)
    #[serde(default)]
    pub claude_session: Option<String>,
}

impl UsageEvent {
    /// 與 miranda 相同的規則 (core 再檢查一次)
    pub fn check(&self) -> Result<()> {
        let name_ok = |s: &Option<String>| {
            s.as_deref().is_none_or(|s| {
                (1..=128).contains(&s.len())
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'@' | b'/' | b'-'))
            })
        };
        let tokens_ok = [
            self.input_tokens,
            self.output_tokens,
            self.cache_read_tokens,
            self.cache_creation_tokens,
            self.cache_creation_1h_tokens,
        ]
        .iter()
        .all(|t| *t <= 1_000_000_000);
        let target_ok = self
            .target
            .as_deref()
            .is_none_or(|t| (1..=1024).contains(&t.len()) && !t.chars().any(char::is_control));
        let shape = match self.kind.as_str() {
            "tool" => self.tool.is_some() && self.model.is_none() && target_ok,
            "redefine" | "notify" => self.tool.is_some() && self.model.is_none() && self.target.is_some() && target_ok,
            "tool_failure" => self.tool.is_some() && self.model.is_none() && self.target.is_none(),
            "turn" => self.tool.is_none() && self.skill.is_none() && self.target.is_none(),
            // 使用者輸入 `/名稱` 用的 skill
            "skill" => self.skill.is_some() && self.tool.is_none() && self.model.is_none() && self.target.is_none(),
            _ => false,
        };
        let rule_ok = self.rule.is_some() == (self.kind == "notify")
            && self
                .rule
                .as_deref()
                .is_none_or(|r| (1..=128).contains(&r.len()) && !r.chars().any(char::is_control));
        let ttl_ok = self.cache_creation_1h_tokens <= self.cache_creation_tokens
            && self
                .claude_session
                .as_deref()
                .is_none_or(crate::transcript::valid_session_id);
        if name_ok(&self.tool)
            && name_ok(&self.skill)
            && name_ok(&self.model)
            && tokens_ok
            && ttl_ok
            && rule_ok
            && shape
        {
            Ok(())
        } else {
            Err(Error::new("invalid usage event"))
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TokenUsage {
    pub model: String,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_creation: u64,
    pub turns: u64,
    /// 金額 (USD)：token × 單價 ([`crate::pricing`])
    pub cost_usd: f64,
}

/// 一個 session 的用量 (看板的卡片)：hook 回報，agent 可以偽造或不送
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionUsage {
    pub tools: u64,
    pub failures: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_creation_tokens: u64,
    /// 金額 (USD)：token × 單價 ([`crate::pricing`])
    pub cost_usd: f64,
    /// 最後一次使用的 tool 與時間
    pub last_tool: Option<(String, i64)>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageSummary {
    /// (tool, 次數, 失敗次數)
    pub tools: Vec<(String, i64, i64)>,
    /// (skill, 次數)
    pub skills: Vec<(String, i64)>,
    pub tokens: Vec<TokenUsage>,
    pub last_ms: Option<i64>,
}

/// agent 寫的一行文字：移除控制、bidi、零寬字元，換行與 tab 改為空白；去頭尾空白後必須 1..=`max` 個字元。
/// 事件中引用的文字：清除控制字元、換行改空白，最多 `max` 字元 (截斷時加 `…`)
pub fn clean_preview(s: &str, max: usize) -> String {
    let flat: String = s
        .chars()
        .filter(|c| !crate::sanitize::is_unsafe(*c) || c.is_whitespace())
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect();
    let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > max {
        format!("{}…", flat.chars().take(max).collect::<String>())
    } else {
        flat
    }
}

pub fn clean_line(s: &str, max: usize, what: &str) -> Result<String> {
    let out: String = s
        .chars()
        .filter(|c| !crate::sanitize::is_unsafe(*c))
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect();
    let out = out.trim();
    if out.is_empty() || out.chars().count() > max {
        return Err(Error::new(format!("{what} must be 1..={max} characters")));
    }
    Ok(out.to_string())
}

/// agent 寫的多行文字：移除控制、bidi、零寬字元 (保留換行與 tab)；去頭尾空白後必須 1..=`max` 個字元。
pub fn clean_text(s: &str, max: usize, what: &str) -> Result<String> {
    let out: String = s.chars().filter(|c| !crate::sanitize::is_unsafe(*c)).collect();
    let out = out.trim();
    if out.is_empty() || out.chars().count() > max {
        return Err(Error::new(format!("{what} must be 1..={max} characters")));
    }
    Ok(out.to_string())
}

/// 資料庫的一列 (狀態仍是字串)
struct RawRow {
    id: i64,
    title: String,
    body: String,
    source: String,
    status: String,
    claimed_by: Option<String>,
    created_ms: i64,
    updated_ms: i64,
    result: Option<String>,
    untrusted: bool,
    ext: Option<String>,
    held: bool,
    assignee: Option<String>,
    chat_id: Option<String>,
    parent_task: Option<i64>,
}

pub struct Store {
    conn: Connection,
    audit: Option<Audit>,
}

/// 預先以 0600 建立 (SQLite 依 umask 建檔)；已存在時檢查擁有者、權限、非 symlink。
fn prepare_file(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => create_private(path),
        Err(e) => Err(Error::io(path.display(), e)),
        Ok(_) => home::check_private(path, false),
    }
}

/// 切換為 WAL。多個程序同時第一次開啟時，切換 journal mode 可能立即回 `SQLITE_BUSY`
/// (不經 busy handler)：在 [`WAL_RETRY`] 內重試，仍失敗才回報錯誤。
const WAL_RETRY: std::time::Duration = std::time::Duration::from_secs(5);

fn set_wal(conn: &Connection) -> rusqlite::Result<()> {
    let start = std::time::Instant::now();
    loop {
        match conn.pragma_update(None, "journal_mode", "WAL") {
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::DatabaseBusy && start.elapsed() < WAL_RETRY =>
            {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            other => return other,
        }
    }
}

/// 以 0600 建立新檔 (不跟隨 symlink)。另一個程序 (daemon、`uran task`) 在檢查後搶先建立時，
/// 改為檢查已存在的檔案：擁有者、權限、非 symlink (在競態期間放入的 symlink 一樣拒絕)。
fn create_private(path: &Path) -> Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    match opts.open(path) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => home::check_private(path, false),
        Err(e) => Err(Error::io(path.display(), e)),
    }
}

/// 省略結果而結束的任務先存的文字：回合正常結束時由 [`Store::fill_result`] 換成最後一則回覆，失敗或被停止時留著
pub const RESULT_OMITTED: &str = "沒有寫結果，請看對話";

impl Store {
    /// 資料目錄的 Task List。
    /// 主機稽核開不了時拒絕 (每次狀態轉換都必須留下稽核，fail closed)。
    pub fn open(home: &Home) -> Result<Self> {
        let audit = Audit::open_host(&home.root)?;
        Self::open_at(&home.path(FILE), Some(audit))
    }

    pub fn open_at(path: &Path, audit: Option<Audit>) -> Result<Self> {
        prepare_file(path)?;
        let ctx = |e: rusqlite::Error| Error::new(format!("{}: {e}", path.display()));
        let conn = Connection::open(path).map_err(ctx)?;
        conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(ctx)?;
        set_wal(&conn).map_err(ctx)?;
        crate::migrations::tasks::run(&conn)?;
        Ok(Self { conn, audit })
    }

    fn db(&self, e: rusqlite::Error) -> Error {
        Error::new(format!("tasks.db: {e}"))
    }

    pub fn event(&self, id: i64, actor: &str, event: &str) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO events (task_id, ts_ms, actor, event) VALUES (?1, ?2, ?3, ?4)",
                params![id, time::now_ms(), actor, event],
            )
            .map_err(|e| self.db(e))?;
        if let Some(a) = &self.audit {
            a.record("task", json!({"task_id": id, "actor": actor, "op": event}));
        }
        Ok(())
    }

    /// 使用者新增任務 (`source` 例如 `user`)。
    pub fn add(&self, title: &str, body: &str, source: &str) -> Result<i64> {
        self.add_for(title, body, source, None)
    }

    /// 新增並指定 Agent：同一個 INSERT (不會在指定前被其他 Agent 領取)
    pub fn add_for(&self, title: &str, body: &str, source: &str, assignee: Option<&str>) -> Result<i64> {
        let title = title.trim();
        if title.is_empty() || title.chars().count() > MAX_TITLE {
            return Err(Error::new(format!("title must be 1..={MAX_TITLE} characters")));
        }
        if body.len() > MAX_BODY {
            return Err(Error::new(format!("body is larger than {MAX_BODY} bytes")));
        }
        let now = time::now_ms();
        self.conn
            .execute(
                "INSERT INTO tasks (title, body, source, status, assignee, created_ms, updated_ms) VALUES (?1, ?2, ?3, 'queued', ?4, ?5, ?5)",
                params![title, body, source, assignee, now],
            )
            .map_err(|e| self.db(e))?;
        let id = self.conn.last_insert_rowid();
        self.event(id, source, "add")?;
        if let Some(a) = assignee {
            self.event(id, source, &format!("assign {a}"))?;
        }
        Ok(id)
    }

    /// 外部來源的任務。`dedup_key` 已存在時不新增，回傳既有的 id 與 `false`。
    pub fn add_external(
        &self,
        title: &str,
        body: &str,
        source: &str,
        dedup_key: &str,
        ext: &External,
        untrusted: bool,
    ) -> Result<(i64, bool)> {
        let title = title.trim();
        if title.is_empty() || title.chars().count() > MAX_TITLE || body.len() > MAX_BODY || dedup_key.is_empty() {
            return Err(Error::new("invalid external task"));
        }
        let ext_json = serde_json::to_string(ext).map_err(|e| Error::new(e.to_string()))?;
        let now = time::now_ms();
        let n = self
            .conn
            .execute(
                "INSERT OR IGNORE INTO tasks (title, body, source, status, created_ms, updated_ms, untrusted, dedup_key, ext)
                 VALUES (?1, ?2, ?3, 'queued', ?4, ?4, ?7, ?5, ?6)",
                params![title, body, source, now, dedup_key, ext_json, untrusted],
            )
            .map_err(|e| self.db(e))?;
        let id: i64 = self
            .conn
            .query_row("SELECT id FROM tasks WHERE dedup_key = ?1", [dedup_key], |r| r.get(0))
            .map_err(|e| self.db(e))?;
        if n == 1 {
            self.event(id, source, "add")?;
        }
        Ok((id, n == 1))
    }

    /// agent 自己建立並直接 claim 的外部任務 (`clone`)：不經過 queued，其他 agent 無法先 claim。
    pub fn add_claimed_external(&self, title: &str, dedup_key: &str, ext: &External, agent: &str) -> Result<i64> {
        let title = title.trim();
        if title.is_empty() || title.chars().count() > MAX_TITLE || dedup_key.is_empty() {
            return Err(Error::new("invalid external task"));
        }
        let ext_json = serde_json::to_string(ext).map_err(|e| Error::new(e.to_string()))?;
        let now = time::now_ms();
        self.conn
            .execute(
                "INSERT INTO tasks (title, body, source, status, claimed_by, created_ms, updated_ms, untrusted, dedup_key, ext)
                 VALUES (?1, '', 'agent', 'claimed', ?2, ?3, ?3, 0, ?4, ?5)",
                params![title, agent, now, dedup_key, ext_json],
            )
            .map_err(|e| self.db(e))?;
        let id = self.conn.last_insert_rowid();
        self.event(id, agent, "add")?;
        self.event(id, agent, "claim")?;
        Ok(id)
    }

    fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawRow> {
        Ok(RawRow {
            id: r.get(0)?,
            title: r.get(1)?,
            body: r.get(2)?,
            source: r.get(3)?,
            status: r.get(4)?,
            claimed_by: r.get(5)?,
            created_ms: r.get(6)?,
            updated_ms: r.get(7)?,
            result: r.get(8)?,
            untrusted: r.get(9)?,
            ext: r.get(10)?,
            held: r.get(11)?,
            assignee: r.get(12)?,
            chat_id: r.get(13)?,
            parent_task: r.get(14)?,
        })
    }

    fn query(&self, sql: &str, args: &[&dyn rusqlite::ToSql]) -> Result<Vec<Task>> {
        Ok(self
            .query_extra(sql, args, |_| Ok(()))?
            .into_iter()
            .map(|(t, ())| t)
            .collect())
    }

    /// [`Store::query`]，另以 `extra` 讀 [`Store::COLUMNS`] 之後的欄位
    fn query_extra<X>(
        &self,
        sql: &str,
        args: &[&dyn rusqlite::ToSql],
        extra: impl Fn(&rusqlite::Row<'_>) -> rusqlite::Result<X>,
    ) -> Result<Vec<(Task, X)>> {
        let mut stmt = self.conn.prepare(sql).map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map(args, |r| Ok((Self::row(r)?, extra(r)?)))
            .map_err(|e| self.db(e))?;
        let mut out = Vec::new();
        for r in rows {
            let (r, x) = r.map_err(|e| self.db(e))?;
            out.push((
                Task {
                    id: r.id,
                    title: r.title,
                    body: r.body,
                    source: r.source,
                    status: Status::parse(&r.status)?,
                    claimed_by: r.claimed_by,
                    created: time::rfc3339(r.created_ms),
                    updated: time::rfc3339(r.updated_ms),
                    result: r.result,
                    untrusted: r.untrusted,
                    held: r.held,
                    assignee: r.assignee,
                    chat_id: r.chat_id,
                    parent_task: r.parent_task,
                    ext: match r.ext {
                        None => None,
                        Some(j) => {
                            Some(serde_json::from_str(&j).map_err(|e| Error::new(format!("tasks.db: ext: {e}")))?)
                        }
                    },
                },
                x,
            ));
        }
        Ok(out)
    }

    const COLUMNS: &'static str = "id, title, body, source, status, claimed_by, created_ms, updated_ms, result, untrusted, ext, held, assignee, chat_id, parent_task";

    /// 使用者看的清單：預設只有未結束的任務。
    pub fn list(&self, all: bool) -> Result<Vec<Task>> {
        let filter = if all {
            ""
        } else {
            "WHERE status IN ('queued','claimed')"
        };
        self.query(
            &format!("SELECT {} FROM tasks {filter} ORDER BY id", Self::COLUMNS),
            &[],
        )
    }

    /// WebUI 的清單：最新的 `limit` 筆 (新的在前)，`all` 為 false 時只有未結束的。
    /// `agent` 只列它處理的，與指派給它、還沒有人處理的 (清單的 Agent 欄)。`title` 篩選標題時先只讀 id 與標題，再讀選中的整筆 (不讀全部任務的內文)
    pub fn recent(
        &self,
        all: bool,
        limit: usize,
        title: Option<&dyn Fn(&str) -> bool>,
        agent: Option<&str>,
    ) -> Result<Vec<Task>> {
        let open = if all { "" } else { "AND status IN ('queued','claimed')" };
        let filter = format!("WHERE (?1 IS NULL OR COALESCE(claimed_by, assignee) = ?1) {open}");
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let Some(keep) = title else {
            return self.query(
                &format!("SELECT {} FROM tasks {filter} ORDER BY id DESC LIMIT ?2", Self::COLUMNS),
                &[&agent, &limit],
            );
        };
        let mut ids = Vec::new();
        {
            let mut st = self
                .conn
                .prepare(&format!("SELECT id, title FROM tasks {filter} ORDER BY id DESC"))
                .map_err(|e| self.db(e))?;
            let mut rows = st.query([agent]).map_err(|e| self.db(e))?;
            while let Some(r) = rows.next().map_err(|e| self.db(e))? {
                let title: String = r.get(1).map_err(|e| self.db(e))?;
                if keep(&title) {
                    ids.push(r.get::<_, i64>(0).map_err(|e| self.db(e))?);
                    if ids.len() as i64 >= limit {
                        break;
                    }
                }
            }
        }
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let marks = vec!["?"; ids.len()].join(",");
        let args: Vec<&dyn rusqlite::ToSql> = ids.iter().map(|i| i as &dyn rusqlite::ToSql).collect();
        self.query(
            &format!(
                "SELECT {} FROM tasks WHERE id IN ({marks}) ORDER BY id DESC",
                Self::COLUMNS
            ),
            &args,
        )
    }

    /// agent 看的清單：自己 claim 的任務 (全部，在前)，接著是 `take` 接受的等待中任務 (最多 [`LIST_LIMIT`] 筆)。
    /// 等待中的任務再多，自己 claim 中的也不會被擠掉
    pub fn list_for(&self, agent: &str, take: impl Fn(&Task) -> bool) -> Result<Vec<Task>> {
        let mut out = self.query(
            &format!(
                "SELECT {} FROM tasks WHERE status = 'claimed' AND claimed_by = ?1 ORDER BY id",
                Self::COLUMNS
            ),
            &[&agent],
        )?;
        let queued = self.query(
            &format!(
                "SELECT {} FROM tasks WHERE status = 'queued' AND held = 0 AND (assignee IS NULL OR assignee = ?1) ORDER BY id",
                Self::COLUMNS
            ),
            &[&agent],
        )?;
        out.extend(queued.into_iter().filter(|t| take(t)).take(LIST_LIMIT));
        Ok(out)
    }

    pub fn get(&self, id: i64) -> Result<Option<Task>> {
        Ok(self
            .query(&format!("SELECT {} FROM tasks WHERE id = ?1", Self::COLUMNS), &[&id])?
            .into_iter()
            .next())
    }

    fn status_of(&self, id: i64) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT status FROM tasks WHERE id = ?1", [id], |r| r.get(0))
            .optional()
            .map_err(|e| self.db(e))
    }

    /// queued → claimed (原子操作：同時兩個 agent claim 只有一個成功)。
    pub fn claim(&self, id: i64, agent: &str) -> Result<Task> {
        self.claim_in(id, agent, None, "", None)
    }

    /// 以核准接手 (核准 id、動作、內容的 hash)
    #[cfg(test)]
    pub fn claim_approved(&self, id: i64, agent: &str, approval: i64, action: &str, hash: &str) -> Result<Task> {
        self.claim_in(id, agent, Some((approval, action, hash)), "", None)
    }

    /// claim、消耗核准與事件在同一個交易內，任一個失敗時都不生效
    /// (不會留下「任務已 claim、agent 卻收到錯誤」的狀態，也不會用掉核准卻沒拿到任務)。
    /// `session`：提出的 session。它是這個任務執行中的任務回合時記下事件，[`Store::run_superseded`] 才知道是同一個回合接著做
    /// `chat`：那個 session 是哪段對話的回合；都記下事件，總覽才知道任務由誰處理 ([`Store::claimant`])
    pub fn claim_in(
        &self,
        id: i64,
        agent: &str,
        approval: Option<(i64, &str, &str)>,
        session: &str,
        chat: Option<&str>,
    ) -> Result<Task> {
        if approval.is_some() {
            self.expire()?;
        }
        self.immediate(|| {
            self.claim_row(id, agent)?;
            if let Some((ap, action, hash)) = approval {
                self.consume_row(ap, id, agent, action, hash)?;
            }
            self.event(id, agent, "claim")?;
            if let Some((ap, ..)) = approval {
                self.event(id, agent, &format!("approval_used {ap}"))?;
            }
            let own: bool = self
                .conn
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM auto_runs
                     WHERE task_id = ?1 AND agent = ?2 AND session = ?3 AND ended_ms IS NULL)",
                    params![id, agent, session],
                    |r| r.get(0),
                )
                .map_err(|e| self.db(e))?;
            if own {
                self.event(id, "uran", &format!("{CLAIMED_IN_RUN}{session}"))?;
            } else {
                self.note_claimant(id, session, chat)?;
            }
            Ok(())
        })?;
        self.get(id)?
            .ok_or_else(|| Error::new(format!("task {id} does not exist")))
    }

    /// 記下接手任務的對話或 session ([`Store::claimant`]；已記下同一個時不重複)。任務回合只處理它自己的任務，
    /// 回合中另外接手的不會有下一個回合：記 session，不記對話
    pub fn note_claimant(&self, id: i64, session: &str, chat: Option<&str>) -> Result<()> {
        let run: bool = self
            .conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM auto_runs WHERE session = ?1 AND ended_ms IS NULL)",
                [session],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))?;
        let (by, event) = match chat.filter(|_| !run) {
            Some(c) => (Claimant::Chat(c.into()), format!("{CLAIMED_IN_CHAT}{c}")),
            None if session.is_empty() => return Ok(()),
            None => (
                Claimant::Session(session.into()),
                format!("{CLAIMED_IN_SESSION}{session}"),
            ),
        };
        if self.claimant(id)?.as_ref() != Some(&by) {
            self.event(id, "uran", &event)?;
        }
        Ok(())
    }

    /// 最近一次 claim 的對話或 session (沒有記下的為 `None`：升級前的紀錄)
    pub fn claimant(&self, id: i64) -> Result<Option<Claimant>> {
        let event: Option<String> = self
            .conn
            .query_row(
                "SELECT event FROM events WHERE task_id = ?1 AND actor = 'uran'
                   AND (event LIKE ?2 || '%' OR event LIKE ?3 || '%')
                   AND id > (SELECT MAX(id) FROM events WHERE task_id = ?1 AND event = 'claim')
                 ORDER BY id DESC LIMIT 1",
                params![id, CLAIMED_IN_CHAT, CLAIMED_IN_SESSION],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| self.db(e))?;
        Ok(event.and_then(|e| {
            e.strip_prefix(CLAIMED_IN_CHAT)
                .map(|c| Claimant::Chat(c.into()))
                .or_else(|| e.strip_prefix(CLAIMED_IN_SESSION).map(|s| Claimant::Session(s.into())))
        }))
    }

    /// 這個 session 或對話是否接手過不受信任的任務 (含已結束、已轉給別人的)
    pub fn session_claimed_untrusted(&self, session: &str, chat: Option<&str>) -> Result<bool> {
        let by_chat = chat.map(|c| format!("{CLAIMED_IN_CHAT}{c}"));
        self.conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM events e JOIN tasks t ON t.id = e.task_id
                 WHERE e.actor = 'uran' AND e.event IN (?1, ?2, ?3) AND t.untrusted != 0)",
                params![
                    format!("{CLAIMED_IN_SESSION}{session}"),
                    format!("{CLAIMED_IN_RUN}{session}"),
                    by_chat
                ],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))
    }

    fn claim_row(&self, id: i64, agent: &str) -> Result<()> {
        let n = self
            .conn
            .execute(
                "UPDATE tasks SET status = 'claimed', claimed_by = ?2, updated_ms = ?3
                 WHERE id = ?1 AND status = 'queued' AND held = 0 AND (assignee IS NULL OR assignee = ?2)",
                params![id, agent, time::now_ms()],
            )
            .map_err(|e| self.db(e))?;
        if n != 1 {
            if let Some(t) = self.get(id)? {
                if t.held {
                    return Err(Error::new(format!("task {id} is waiting for the user's approval")));
                }
                if t.status == Status::Queued && t.assignee.as_deref().is_some_and(|a| a != agent) {
                    return Err(Error::new(format!("task {id} is assigned to another agent")));
                }
            }
            return Err(match self.status_of(id)? {
                None => Error::new(format!("task {id} does not exist")),
                Some(s) => Error::new(format!("task {id} is {s}, not queued")),
            });
        }
        Ok(())
    }

    /// claimed → done / failed：只有 claim 它的 agent 可以完成。要 claim 中才能執行的核准 ([`NEEDS_CLAIM`]) 同時失效：
    /// 使用者之後核准也不會執行
    pub fn complete(&self, id: i64, agent: &str, status: Status, result: &str) -> Result<()> {
        if !matches!(status, Status::Done | Status::Failed) {
            return Err(Error::new("status must be done or failed"));
        }
        if result.len() > MAX_RESULT {
            return Err(Error::new(format!("result is larger than {MAX_RESULT} bytes")));
        }
        let end = || {
            let n = self
                .conn
                .execute(
                    "UPDATE tasks SET status = ?3, result = ?4, updated_ms = ?5 WHERE id = ?1 AND status = 'claimed' AND claimed_by = ?2",
                    params![id, agent, status.as_str(), result, time::now_ms()],
                )
                .map_err(|e| self.db(e))?;
            if n != 1 {
                return Err(Error::new(format!("task {id} is not claimed by {agent}")));
            }
            self.revoke_rows(&format!("task_id = ?1 AND {NEEDS_CLAIM}"), &id)
        };
        // 清理 Thread 時已在交易內 ([`Store::thread_task_end_deleted`])
        let revoked = if self.conn.is_autocommit() {
            self.immediate(end)?
        } else {
            end()?
        };
        self.event(id, agent, status.as_str())?;
        if status == Status::Failed {
            self.incident_logged("task:failed", agent);
        }
        self.revoked_event("uran", revoked)
    }

    /// 這個回合 (`since_ms` 起) 省略結果而結束的任務：補上結果
    pub fn fill_result(&self, id: i64, result: &str, since_ms: i64) -> Result<()> {
        self.conn
            .execute(
                "UPDATE tasks SET result = ?2 WHERE id = ?1 AND status IN ('done', 'failed') AND result = ?4
                 AND updated_ms >= ?3",
                params![id, result, since_ms, RESULT_OMITTED],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// Thread 的任務 (`source = thread`) 時以 `why` 拒絕 (任務不存在時交給呼叫端的檢查)
    fn not_thread_task(&self, id: i64, why: &str) -> Result<()> {
        match self.get(id)? {
            Some(t) if t.source == "thread" => Err(Error::new(format!("task {id} {why}"))),
            _ => Ok(()),
        }
    }

    /// agent 提問 (`ask_human`)：自己 claim 中的任務回到 queued、保留 (held)、指定給自己，並記下問題。
    /// 使用者回答 ([`Store::answer`]) 後放行，同一個 agent 再 claim 時附上問答。每個任務同時只有一個未回答的問題：
    /// 之前沒回答就取消、重新排入的舊問題作廢 (`answered_ms` 有值而沒有 `answer`)，不能再回答
    /// Thread 的任務 (`source = thread`) 拒絕：它跟著 Thread 結束 ([`THREAD_TASK_ASK`])
    pub fn ask(&self, id: i64, agent: &str, question: &str) -> Result<i64> {
        let question = clean_text(question, MAX_QUESTION, "question")?;
        self.immediate(|| {
            self.not_thread_task(id, THREAD_TASK_ASK)?;
            let now = time::now_ms();
            let n = self
                .conn
                .execute(
                    "UPDATE tasks SET status = 'queued', claimed_by = NULL, held = 1, assignee = ?2, updated_ms = ?3
                     WHERE id = ?1 AND status = 'claimed' AND claimed_by = ?2 AND source != 'thread'",
                    params![id, agent, now],
                )
                .map_err(|e| self.db(e))?;
            if n != 1 {
                return Err(Error::new(format!("task {id} is not claimed by {agent}")));
            }
            self.conn
                .execute(
                    "UPDATE questions SET answered_ms = ?2, answered_by = 'uran'
                     WHERE task_id = ?1 AND answer IS NULL AND answered_ms IS NULL",
                    params![id, now],
                )
                .map_err(|e| self.db(e))?;
            self.conn
                .execute(
                    "INSERT INTO questions (task_id, agent, question, asked_ms) VALUES (?1, ?2, ?3, ?4)",
                    params![id, agent, question, now],
                )
                .map_err(|e| self.db(e))?;
            let qid = self.conn.last_insert_rowid();
            self.event(id, agent, &format!("ask_human {qid}"))?;
            Ok(qid)
        })
    }

    /// 任務的問答 (舊到新)
    pub fn questions(&self, task: i64) -> Result<Vec<Question>> {
        self.question_rows("WHERE task_id = ?1 ORDER BY id", &[&task])
    }

    /// 所有問題 (舊到新)
    pub fn all_questions(&self) -> Result<Vec<Question>> {
        self.question_rows("ORDER BY id", &[])
    }

    /// 追蹤中的 bot draft note (`gitlab.mr.comment_draft`)：任務事件記下建立的 draft id ([`draft_created`])，
    /// 之後刪除 (`draft deleted <id>`，WebUI 寫的) 或在 GitLab 上已不存在 (`draft gone <id>`，core 送出時、WebUI 列出時與 daemon 定期對齊時記錄) 就不再追蹤；
    /// 其他寫入者的同名事件不算 (不能藉事件文字隱藏 draft)。
    /// 由舊時間到新時間排列
    pub fn open_drafts(&self) -> Result<Vec<TrackedDraft>> {
        let mut st = self.conn.prepare(DRAFTS_SQL).map_err(|e| self.db(e))?;
        let bounds = DRAFT_SOURCES
            .map(|s| format!("{s} (draft "))
            .into_iter()
            .chain(["draft deleted ".into(), "draft gone ".into()])
            .flat_map(|p| prefix_bounds(&p));
        let rows = st
            .query_map(rusqlite::params_from_iter(bounds), |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })
            .map_err(|e| self.db(e))?;
        let mut open: Vec<TrackedDraft> = Vec::new();
        for row in rows {
            let (event_id, task_id, ts_ms, event, actor) = row.map_err(|e| self.db(e))?;
            if let Some(id) = parse_draft_created(&event) {
                open.retain(|d| d.draft_id != id);
                open.push(TrackedDraft {
                    task_id,
                    draft_id: id,
                    created_ms: ts_ms,
                    event_id,
                });
            } else if let Some(id) = event
                .strip_prefix("draft deleted ")
                .filter(|_| actor.starts_with("web:"))
                .or_else(|| event.strip_prefix("draft gone ").filter(|_| actor == "uran"))
                .and_then(parse_draft_id)
            {
                open.retain(|d| d.draft_id != id);
            }
        }
        Ok(open)
    }

    /// 目前最新的事件 id (沒有事件：0)
    pub fn last_event_id(&self) -> Result<i64> {
        self.conn
            .query_row("SELECT COALESCE(MAX(id), 0) FROM events", [], |r| r.get(0))
            .map_err(|e| self.db(e))
    }

    /// 建立這則 draft note 的任務 (任務事件中有建立的紀錄才知道)
    pub fn draft_owner(&self, draft_id: u64) -> Result<Option<i64>> {
        let events = DRAFT_SOURCES.map(|s| draft_created(s, draft_id));
        self.conn
            .query_row(
                "SELECT task_id FROM events WHERE event IN (?1, ?2) ORDER BY id DESC LIMIT 1",
                params![events[0], events[1]],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| self.db(e))
    }

    /// 等待回答的問題：任務仍保留中 (取消或結束的不列)
    pub fn open_questions(&self) -> Result<Vec<Question>> {
        self.question_rows(
            "WHERE answer IS NULL AND answered_ms IS NULL AND task_id IN (SELECT id FROM tasks WHERE status = 'queued' AND held = 1) ORDER BY id",
            &[],
        )
    }

    fn question_rows(&self, filter: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<Question>> {
        let mut st = self
            .conn
            .prepare(&format!(
                "SELECT id, task_id, agent, question, answer, asked_ms, answered_ms, answered_by FROM questions {filter}"
            ))
            .map_err(|e| self.db(e))?;
        let rows = st
            .query_map(p, |r| {
                Ok(Question {
                    id: r.get(0)?,
                    task_id: r.get(1)?,
                    agent: r.get(2)?,
                    question: r.get(3)?,
                    answer: r.get(4)?,
                    asked: time::rfc3339(r.get(5)?),
                    answered: r.get::<_, Option<i64>>(6)?.map(time::rfc3339),
                    answered_by: r.get(7)?,
                })
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<std::result::Result<_, _>>().map_err(|e| self.db(e))
    }

    /// 使用者回答：只能回答一次；任務仍保留中時放行 (回到等待中，只有提問的 agent 能 claim)
    pub fn answer(&self, qid: i64, text: &str, by: &str) -> Result<i64> {
        let text = clean_text(text, MAX_QUESTION, "answer")?;
        self.immediate(|| {
            let task: i64 = self
                .conn
                .query_row(
                    "SELECT task_id FROM questions WHERE id = ?1 AND answer IS NULL AND answered_ms IS NULL",
                    [qid],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| self.db(e))?
                .ok_or_else(|| Error::new(format!("question {qid} does not exist or is already answered")))?;
            let now = time::now_ms();
            let n = self
                .conn
                .execute(
                    "UPDATE tasks SET held = 0, updated_ms = ?2 WHERE id = ?1 AND status = 'queued' AND held = 1",
                    params![task, now],
                )
                .map_err(|e| self.db(e))?;
            if n != 1 {
                return Err(Error::new(format!("task {task} is no longer waiting for an answer")));
            }
            self.conn
                .execute(
                    "UPDATE questions SET answer = ?2, answered_ms = ?3, answered_by = ?4 WHERE id = ?1",
                    params![qid, text, now, by],
                )
                .map_err(|e| self.db(e))?;
            self.event(task, by, &format!("answer {qid}"))?;
            self.event(task, "uran", "notice queued")?;
            Ok(task)
        })
    }

    /// 使用者取消 (queued 或 claimed)：它等待中與已核准未使用的核准同時失效 (同一個交易)。
    pub fn cancel(&self, id: i64) -> Result<()> {
        let revoked = self.immediate(|| {
            let n = self
                .conn
                .execute(
                    "UPDATE tasks SET status = 'cancelled', updated_ms = ?2 WHERE id = ?1 AND status IN ('queued','claimed')",
                    params![id, time::now_ms()],
                )
                .map_err(|e| self.db(e))?;
            if n != 1 {
                return Err(match self.status_of(id)? {
                    None => Error::new(format!("task {id} does not exist")),
                    Some(s) => Error::new(format!("task {id} is already {s}")),
                });
            }
            self.revoke_rows("task_id = ?1", &id)
        })?;
        self.event(id, "user", "cancel")?;
        self.revoked_event("user", revoked)
    }

    /// 等待中與已核准未使用的核准標為 expired，期限收到現在 (`filter` 是 `approvals` 的條件，參數為 `?1`)；回傳失效的 id。
    /// 已取用的也收期限 (狀態不變)：正在送出的之後確定沒送到時，[`Store::untake_approval`] 不放回
    fn revoke_rows(&self, filter: &str, arg: &dyn rusqlite::ToSql) -> Result<Vec<(i64, i64)>> {
        let mut st = self
            .conn
            .prepare(&format!(
                "UPDATE approvals SET status = CASE status WHEN 'used' THEN 'used' ELSE 'expired' END,
                   expires_ms = MIN(expires_ms, ?2)
                 WHERE status IN ('pending', 'approved', 'used') AND ({filter})
                 RETURNING id, task_id, status = 'expired'"
            ))
            .map_err(|e| self.db(e))?;
        let rows = st
            .query_map(params![arg, time::now_ms()], |r| {
                Ok((r.get(2)?, (r.get(0)?, r.get(1)?)))
            })
            .map_err(|e| self.db(e))?;
        let all: Vec<(bool, (i64, i64))> = rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))?;
        let mut out: Vec<(i64, i64)> = all.into_iter().filter_map(|(gone, r)| gone.then_some(r)).collect();
        out.sort_unstable();
        Ok(out)
    }

    /// 失效的核准各寫一筆事件 (寫在核准綁定的任務)
    fn revoked_event(&self, actor: &str, revoked: Vec<(i64, i64)>) -> Result<()> {
        for (ap, task) in revoked {
            self.event(task, actor, &format!("approval_revoked {ap}"))?;
        }
        Ok(())
    }

    /// Agent 刪除或改名時：它的等待中與已核准未使用的核准、以及轉移給它的核准失效 (名稱不分大小寫比對，fail closed)。
    /// 之後建立的同名 Agent 不能用掉舊 Agent 拿到的核准
    pub fn revoke_agent_approvals(&self, agent: &str, actor: &str) -> Result<usize> {
        let revoked = self.immediate(|| self.revoke_rows(&agent_approvals(), &agent))?;
        let n = revoked.len();
        self.revoked_event(actor, revoked)?;
        Ok(n)
    }

    /// 使用者把失敗或取消的任務送回佇列 (同一個任務)：清掉 claimed_by、assignee、結果與保留；舊的結果留在 events。
    /// GitLab 任務：同一個 MR／Issue 已有其他進行中的任務時拒絕 (新的觸發已建立任務)；之後送 `agent::queued`。
    pub fn requeue(&self, id: i64, actor: &str) -> Result<()> {
        self.requeue_for(id, None, actor)
    }

    /// [`Store::requeue`]，同時指定給 `agent` (同一次寫入，其他 agent 沒有機會先接走)
    pub fn requeue_for(&self, id: i64, agent: Option<&str>, actor: &str) -> Result<()> {
        // Thread 的任務只跟著它的 Thread 重新開啟：回到佇列會由其他回合 claim，脫離 Thread
        if self.get(id)?.is_some_and(|t| t.source == "thread") {
            return Err(Error::new(format!(
                "task {id} belongs to a thread: reopen it in the WebUI (the task's page, or unarchive the thread)"
            )));
        }
        self.requeue_from(id, actor, false, agent)
    }

    /// 重新開啟 (`docs/tasks.md`「重新開啟」)：Thread 的任務 ([`Store::thread_task_reopen`]) 取消封存那段 Thread、
    /// 回到由它 claim；其他任務同 [`Store::requeue`]，另外允許 `done`。回傳取消封存的 Thread
    pub fn reopen(&self, agents: &chats::Agents, id: i64, actor: &str) -> Result<Option<String>> {
        let t = self
            .get(id)?
            .ok_or_else(|| Error::new(format!("task {id} does not exist")))?;
        if t.source == "thread" {
            return self.thread_task_reopen(agents, &t, actor).map(Some);
        }
        self.requeue_from(id, actor, true, None).map(|()| None)
    }

    fn requeue_from(&self, id: i64, actor: &str, done: bool, agent: Option<&str>) -> Result<()> {
        let t = self
            .get(id)?
            .ok_or_else(|| Error::new(format!("task {id} does not exist")))?;
        let ended = matches!(t.status, Status::Failed | Status::Cancelled) || (done && t.status == Status::Done);
        if !ended {
            return Err(Error::new(format!(
                "task {id} is {} (only {} tasks can be queued again)",
                t.status.as_str(),
                if done {
                    "done, failed or cancelled"
                } else {
                    "failed or cancelled"
                }
            )));
        }
        if let Some(e) = t.ext.as_ref().filter(|e| e.kind != "repo")
            && let Some(other) = self.open_external(&e.kind, e.project_id, e.iid)?
            && other != id
        {
            return Err(Error::new(format!(
                "task {other} is already open for the same {}",
                if e.kind == "mr" { "merge request" } else { "issue" }
            )));
        }
        if t.ext.as_ref().is_some_and(|e| e.kind == "repo") {
            return Err(Error::new(
                "repository tasks cannot be queued again (use clone or link_repo)",
            ));
        }
        let previous = t.result.as_deref().map(|r| clean_preview(r, 500)).unwrap_or_default();
        let unresolved = t.is_unresolved_item();
        let n = self
            .conn
            .execute(
                // 尚未解析的 MR、Issue 指定 (取消時 held 已清除)：重新保留，由 daemon 再解析 (範圍與信任的檢查)
                // (指定的 Agent 也保留)。其他任務清掉 assignee：可改由別的 Agent 開始。有給 agent 時指定給它
                "UPDATE tasks SET status = 'queued', claimed_by = NULL, result = NULL, held = ?4, updated_ms = ?3,
                   assignee = COALESCE(?5, CASE WHEN ?4 THEN assignee END)
                 WHERE id = ?1 AND status = ?2",
                params![id, t.status.as_str(), time::now_ms(), unresolved, agent],
            )
            .map_err(|e| self.db(e))?;
        if n != 1 {
            return Err(Error::new(format!("task {id} changed; try again")));
        }
        let was = t.status.as_str();
        let verb = if done { "reopen" } else { "requeue" };
        self.event(
            id,
            actor,
            &if previous.is_empty() {
                format!("{verb} (was {was})")
            } else {
                format!("{verb} (was {was}: {previous})")
            },
        )?;
        if let Some(a) = agent {
            self.event(id, actor, &format!("assign {a}"))?;
        }
        if t.source == "gitlab" {
            self.event(id, "uran", "notice queued")?;
        }
        Ok(())
    }

    /// Auto 的執行因 core daemon 重啟而中斷：任務還是 `agent` claim 中、而且之前沒有因重啟送回佇列過時，送回佇列
    /// (清掉 claimed_by 與結果，記下事件 [`REQUEUE_INTERRUPTED`]；GitLab 任務另送 `agent::queued`)，回傳 `true`。
    /// 第二次中斷不再送回 (重啟一再發生時不無限重跑)，由呼叫端標為 failed
    pub fn requeue_interrupted(&self, id: i64, agent: &str) -> Result<bool> {
        self.immediate(|| {
            let before: i64 = self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM events WHERE task_id = ?1 AND actor = 'uran' AND event = ?2",
                    params![id, REQUEUE_INTERRUPTED],
                    |r| r.get(0),
                )
                .map_err(|e| self.db(e))?;
            if before > 0 {
                return Ok(false);
            }
            let n = self
                .conn
                .execute(
                    "UPDATE tasks SET status = 'queued', claimed_by = NULL, result = NULL, updated_ms = ?3
                     WHERE id = ?1 AND status = 'claimed' AND claimed_by = ?2",
                    params![id, agent, time::now_ms()],
                )
                .map_err(|e| self.db(e))?;
            if n != 1 {
                return Ok(false);
            }
            self.event(id, "uran", REQUEUE_INTERRUPTED)?;
            if self.get(id)?.is_some_and(|t| t.source == "gitlab") {
                self.event(id, "uran", "notice queued")?;
            }
            Ok(true)
        })
    }

    pub fn path(home: &Home) -> PathBuf {
        home.path(FILE)
    }

    /// 保留 (等待使用者確認) 或放行。
    pub fn set_held(&self, id: i64, held: bool) -> Result<()> {
        self.conn
            .execute(
                "UPDATE tasks SET held = ?2, updated_ms = ?3 WHERE id = ?1 AND status = 'queued'",
                params![id, held, time::now_ms()],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// `uran auto` 可以處理的任務：queued、未保留、可信的 GitLab MR／Issue (依 id 排序)。
    pub fn auto_candidates(&self) -> Result<Vec<Task>> {
        Ok(self
            .list(false)?
            .into_iter()
            .filter(|t| {
                t.status == Status::Queued
                    && !t.held
                    && !t.untrusted
                    && t.ext
                        .as_ref()
                        .is_some_and(|e| matches!(e.kind.as_str(), "mr" | "issue"))
            })
            .collect())
    }

    /// `uran auto` 在 `since_ms` 之後啟動的任務數 (每日上限以 24 小時滾動計算)。
    pub fn auto_started_since(&self, since_ms: i64) -> Result<u64> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM events WHERE actor = 'uran' AND event LIKE 'auto start %' AND ts_ms >= ?1",
                [since_ms],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n.max(0) as u64)
            .map_err(|e| self.db(e))
    }

    /// 由這個 agent claim、尚未完成的任務。
    pub fn claimed_by(&self, agent: &str) -> Result<Vec<i64>> {
        Ok(self
            .list(false)?
            .into_iter()
            .filter(|t| t.status == Status::Claimed && t.claimed_by.as_deref() == Some(agent))
            .map(|t| t.id)
            .collect())
    }

    /// WebUI 的任務數字：佇列中、處理中，以及 `since_ms` 之後完成、失敗的數量。
    pub fn counts(&self, since_ms: i64) -> Result<[u64; 4]> {
        self.conn
            .query_row(
                "SELECT
                   COALESCE(SUM(status = 'queued'), 0),
                   COALESCE(SUM(status = 'claimed'), 0),
                   COALESCE(SUM(status = 'done' AND updated_ms >= ?1), 0),
                   COALESCE(SUM(status = 'failed' AND updated_ms >= ?1), 0)
                 FROM tasks",
                [since_ms],
                |r| {
                    let n = |i| r.get::<_, i64>(i).map(|v| v.max(0) as u64);
                    Ok([n(0)?, n(1)?, n(2)?, n(3)?])
                },
            )
            .map_err(|e| self.db(e))
    }

    /// Agent 改名：它的 repo 登記、checklist、提問、用量、Auto 執行紀錄、排隊的批次分派、`tune_self` 的紀錄與
    /// 指定給它的未結束任務跟著改名
    /// (任務各寫一筆事件)；已結束的任務 (claimed_by) 與稽核維持舊名 (歷史)。舊名已核准未使用的核准失效
    /// (之後建立的同名 Agent 不能用掉)。呼叫端先確認沒有 claim 中的任務與待核准
    /// `name` 在 repos 還有資料列 (例如移除的 Agent 留下的)：改名成它時會合併或衝突
    pub fn has_agent_rows(&self, name: &str) -> Result<bool> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM repos WHERE agent = ?1", [name], |r| r.get(0))
            .map_err(|e| self.db(e))?;
        Ok(n > 0)
    }

    pub fn rename_agent(&self, old: &str, new: &str, actor: &str) -> Result<()> {
        let revoked = self.immediate(|| {
            let exec = |sql: &str| self.conn.execute(sql, params![old, new]).map_err(|e| self.db(e));
            exec("UPDATE repos SET agent = ?2 WHERE agent = ?1")?;
            exec("UPDATE questions SET agent = ?2 WHERE agent = ?1")?;
            exec("UPDATE usage SET agent = ?2 WHERE agent = ?1")?;
            exec("UPDATE auto_runs SET agent = ?2 WHERE agent = ?1")?;
            exec("UPDATE checklists SET agent = ?2 WHERE agent = ?1")?;
            exec("UPDATE task_dispatch SET agent = ?2 WHERE agent = ?1")?;
            exec("UPDATE self_tunings SET agent = ?2 WHERE agent = ?1")?;
            exec("UPDATE chat_runs SET agent = ?2 WHERE agent = ?1")?;
            exec("UPDATE schedules SET agent = ?2 WHERE agent = ?1")?;
            exec("UPDATE scan_holds SET agent = ?2 WHERE agent = ?1")?;
            exec("UPDATE flow_reviews SET agent = ?2 WHERE agent = ?1")?;
            exec("UPDATE handoffs SET from_agent = ?2 WHERE from_agent = ?1")?;
            exec("UPDATE handoffs SET to_agent = ?2 WHERE to_agent = ?1")?;
            exec("UPDATE confirmations SET agent = ?2 WHERE agent = ?1")?;
            exec("UPDATE comment_reviews SET agent = ?2 WHERE agent = ?1")?;
            exec("UPDATE confirmations SET origin = ?2 WHERE origin = ?1")?;
            exec("UPDATE incidents SET agent = ?2 WHERE agent = ?1")?;
            exec("UPDATE lessons SET agent = ?2 WHERE agent = ?1")?;
            exec("UPDATE talks SET from_agent = ?2 WHERE from_agent = ?1")?;
            exec("UPDATE talks SET to_agent = ?2 WHERE to_agent = ?1")?;
            let ids: Vec<i64> = {
                let mut q = self
                    .conn
                    .prepare("SELECT id FROM tasks WHERE assignee = ?1 AND status IN ('queued', 'claimed') ORDER BY id")
                    .map_err(|e| self.db(e))?;
                q.query_map([old], |r| r.get(0))
                    .map_err(|e| self.db(e))?
                    .collect::<rusqlite::Result<_>>()
                    .map_err(|e| self.db(e))?
            };
            // 已結束的任務也改 (不寫事件)：之後送回佇列時才有人能接
            exec("UPDATE tasks SET assignee = ?2 WHERE assignee = ?1")?;
            for id in ids {
                self.event(id, actor, &format!("assignee renamed: {old} → {new}"))?;
            }
            self.conn
                .execute(
                    "INSERT INTO events (task_id, ts_ms, actor, event)
                       SELECT t.id, ?3, ?2, ?4 || ?1 FROM tasks t WHERE t.untrusted <> 0 AND t.updated_ms > ?3 - ?5
                         AND EXISTS (SELECT 1 FROM events e WHERE e.task_id = t.id AND e.actor = ?1
                                       AND (e.event = 'claim' OR e.event LIKE ?4 || '%'))",
                    params![old, new, time::now_ms(), RENAMED_FROM, time::DAY_MS],
                )
                .map_err(|e| self.db(e))?;
            self.revoke_rows(&agent_approvals(), &old)
        })?;
        self.revoked_event(actor, revoked)
    }

    /// Agent 已刪除：清掉已結束的任務對它的指定。之後送回佇列時是未指派的，不會沒人能接，也不會由同名的新 Agent 接手
    pub fn clear_ended_assignee(&self, agent: &str) -> Result<()> {
        self.conn
            .execute(
                "UPDATE tasks SET assignee = NULL WHERE assignee = ?1 AND status NOT IN ('queued', 'claimed')",
                [agent],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// `since_ms` 之後的任務事件 (新到舊，最多 `limit` 筆)：(時間, task id, actor, event)。
    pub fn events_since(&self, since_ms: i64, limit: usize) -> Result<Vec<(i64, i64, String, String)>> {
        let mut stmt = self.conn.prepare(EVENTS_SINCE_SQL).map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map(params![since_ms, limit as i64], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    #[cfg(test)]
    pub fn conn_for_tests(&self) -> &Connection {
        &self.conn
    }

    /// 這個 MR／Issue 目前的任務鏈深度：它最新的任務 (沒有時為開出它的任務，`created <kind> <專案>!<iid>`) 的 `chain`。
    /// 人再觸發時新任務的深度為 0，之後 bot 觸發從 0 重新算。
    pub fn item_chain(&self, kind: &str, project_id: u64, iid: u64) -> Result<i64> {
        let prefix = format!("gitlab:{project_id}:{kind}:{iid}:");
        let created = format!("created {kind} {project_id}!{iid}");
        let own: Option<i64> = self
            .conn
            .query_row(ITEM_CHAIN_SQL, prefix_bounds(&prefix), |r| r.get(0))
            .optional()
            .map_err(|e| self.db(e))?;
        if let Some(c) = own {
            return Ok(c);
        }
        self.conn
            .query_row(
                "SELECT COALESCE(MAX(chain), 0) FROM tasks WHERE id IN (SELECT task_id FROM events WHERE event = ?1)",
                [&created],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))
    }

    /// 這個任務開的編號為 `iid` 的 MR (`created mr <專案>!<iid>`) 的專案；在不同專案各開一個時有多個
    pub fn created_mrs(&self, task_id: i64, iid: u64) -> Result<Vec<u64>> {
        let mut stmt = self
            .conn
            .prepare("SELECT event FROM events WHERE task_id = ?1 AND actor = 'uran' AND event LIKE 'created mr %'")
            .map_err(|e| self.db(e))?;
        let rows: Vec<String> = stmt
            .query_map([task_id], |r| r.get(0))
            .map_err(|e| self.db(e))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| self.db(e))?;
        let mut out: Vec<u64> = rows
            .iter()
            .filter_map(|e| {
                let (p, i) = e.strip_prefix("created mr ")?.split_once('!')?;
                (i.parse::<u64>().ok()? == iid).then(|| p.parse::<u64>().ok()).flatten()
            })
            .collect();
        out.sort_unstable();
        out.dedup();
        Ok(out)
    }

    /// 這個 agent 目前 claim 中的任務裡最深的任務鏈 (clone 建立的任務沿用：不能藉新任務把深度歸零)。
    pub fn claimed_chain(&self, agent: &str) -> Result<i64> {
        self.conn
            .query_row(
                "SELECT COALESCE(MAX(chain), 0) FROM tasks WHERE status = 'claimed' AND claimed_by = ?1",
                [agent],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))
    }

    pub fn set_chain(&self, id: i64, chain: i64) -> Result<()> {
        self.conn
            .execute("UPDATE tasks SET chain = ?2 WHERE id = ?1", params![id, chain])
            .map(drop)
            .map_err(|e| self.db(e))
    }

    pub fn chain(&self, id: i64) -> Result<i64> {
        self.conn
            .query_row("SELECT chain FROM tasks WHERE id = ?1", [id], |r| r.get(0))
            .map_err(|e| self.db(e))
    }

    /// 保留中的任務。
    pub fn held_tasks(&self) -> Result<Vec<Task>> {
        self.query(
            &format!(
                "SELECT {} FROM tasks WHERE status = 'queued' AND held = 1 ORDER BY id",
                Self::COLUMNS
            ),
            &[],
        )
    }

    /// 任務最新的一個 `action` 核准 (過期的先標為 expired)。
    pub fn latest_approval(&self, task_id: i64, action: &str) -> Result<Option<Approval>> {
        Ok(self
            .approval_rows("WHERE task_id = ?1 AND action = ?2", &[&task_id, &action])?
            .into_iter()
            .max_by_key(|a| a.id))
    }

    /// 某個動作已核准、還沒用掉的核准 (舊到新)。例如等待 daemon 發出的回覆 (`propose_reply`)
    pub fn approved(&self, action: &str) -> Result<Vec<Approval>> {
        self.approval_rows(
            &format!("WHERE status = 'approved' AND action = ?1 AND {LIVE_APPROVAL_TASK}"),
            &[&action],
        )
    }

    /// 取用已核准的核准 (approved → used)；回傳是否由這次取用 (同時只有一個成功：不會重複執行)
    pub fn take_approval(&self, id: i64) -> Result<bool> {
        self.conn
            .execute(
                &format!("UPDATE approvals SET status = 'used' WHERE id = ?1 AND status = 'approved' AND {LIVE_APPROVAL_TASK}"),
                [id],
            )
            .map(|n| n == 1)
            .map_err(|e| self.db(e))
    }

    /// 已取用 (`used`) 但任務的 events 沒有 `<done_event> <核准 id>` 的核准 (取用後沒有完成就中斷)
    pub fn used_without_event(&self, action: &str, done_event: &str) -> Result<Vec<Approval>> {
        self.approval_rows(
            "WHERE status = 'used' AND action = ?1 AND NOT EXISTS (
               SELECT 1 FROM events e WHERE e.task_id = approvals.task_id AND e.event = ?2 || ' ' || approvals.id)",
            &[&action, &done_event],
        )
    }

    /// 取用後執行失敗：放回 approved (之後重試；有效期不變，過期後不再重試)，回傳是否放回。
    /// 執行期間已撤銷 ([`Store::revoke_rows`]：任務取消、結束、轉移，或 Agent 刪除、改名) 或過期的改為 expired
    pub fn untake_approval(&self, id: i64) -> Result<bool> {
        let row: Option<(bool, i64)> = self
            .conn
            .query_row(
                &format!(
                    "UPDATE approvals SET status = CASE WHEN expires_ms > ?2 AND {LIVE_APPROVAL_TASK} THEN 'approved' ELSE 'expired' END
                     WHERE id = ?1 AND status = 'used' RETURNING status = 'approved', task_id"
                ),
                params![id, time::now_ms()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| self.db(e))?;
        match row {
            Some((true, _)) => Ok(true),
            Some((false, task)) => self.revoked_event("uran", vec![(id, task)]).map(|()| false),
            None => Ok(false),
        }
    }

    /// 取用後確定不能執行 (例如內容與核准的不符)：改為 denied (agent 以 approval_status 得知沒有執行，不再重試)
    pub fn refuse_taken(&self, id: i64) -> Result<()> {
        self.conn
            .execute(
                "UPDATE approvals SET status = 'denied' WHERE id = ?1 AND status = 'used'",
                [id],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 已核准、現在不能套用的放回等待中 (由使用者再決定)，回傳是否放回；有效期不變
    pub fn reopen_approval(&self, id: i64) -> Result<bool> {
        self.conn
            .execute(
                "UPDATE approvals SET status = 'pending', decided_ms = NULL, decided_by = NULL
                 WHERE id = ?1 AND status = 'approved'",
                [id],
            )
            .map(|n| n == 1)
            .map_err(|e| self.db(e))
    }

    /// 核准已用掉 (例如放行了保留的任務)。
    pub fn use_approval(&self, id: i64) -> Result<()> {
        self.conn
            .execute(
                "UPDATE approvals SET status = 'used' WHERE id = ?1 AND status = 'approved'",
                [id],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 結束 (取消) 並寫下原因 (例如使用者拒絕了大 MR)；它等待中與已核准未使用的核准同時失效。
    pub fn close(&self, id: i64, actor: &str, result: &str) -> Result<()> {
        let revoked = self.immediate(|| {
            let n = self
                .conn
                .execute(
                    "UPDATE tasks SET status = 'cancelled', held = 0, result = ?2, updated_ms = ?3 WHERE id = ?1 AND status IN ('queued','claimed')",
                    params![id, result, time::now_ms()],
                )
                .map_err(|e| self.db(e))?;
            if n == 1 {
                self.revoke_rows("task_id = ?1", &id)
            } else {
                Ok(Vec::new())
            }
        })?;
        self.event(id, actor, &format!("close {result}"))?;
        self.revoked_event(actor, revoked)
    }

    /// 已取消、還沒在 GitLab 上標示的任務 (使用者以 `uran task cancel` 取消的)。
    pub fn cancelled_unnotified(&self) -> Result<Vec<Task>> {
        self.query(
            &format!(
                "SELECT {} FROM tasks t WHERE status = 'cancelled' AND source = 'gitlab'
                 AND NOT EXISTS (SELECT 1 FROM events e WHERE e.task_id = t.id AND (e.event IN ('notified cancelled', 'notice cancelled') OR e.event LIKE 'close %')
                   AND e.id > COALESCE((SELECT MAX(r.id) FROM events r WHERE r.task_id = t.id
                         AND (r.event LIKE 'requeue (%' OR r.event LIKE 'reopen (%')), 0))
                 ORDER BY id LIMIT {LIST_LIMIT}",
                Self::COLUMNS
            ),
            &[],
        )
    }

    /// 使用者核准了保留的任務 (大 MR、任務鏈)：用掉核准、放行、寫事件，同一個 transaction
    pub fn release_held(&self, id: i64, approval: i64, action: &str) -> Result<()> {
        self.immediate(|| {
            self.use_approval(approval)?;
            self.set_held(id, false)?;
            self.event(id, "user", &format!("{action} approved"))?;
            self.event(id, "uran", "notice queued")
        })
    }

    /// 任務有等待決定的核准
    pub fn approval_waiting(&self, id: i64) -> Result<bool> {
        self.conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM approvals WHERE task_id = ?1 AND status = 'pending')",
                [id],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))
    }

    /// 進行中的 GitLab 任務：核准被拒絕或逾期，沒有等待中或已核准未使用的，之後還沒有改回處理中的 label。
    /// 提問 (`ask`) 與 `read mr` 核准後一直是 approved (不會用掉)，不算未使用
    pub fn approvals_settled(&self) -> Result<Vec<Task>> {
        self.expire()?;
        self.query(
            &format!(
                "SELECT {} FROM tasks t WHERE status = 'claimed' AND json_extract(ext, '$.kind') IN ('mr', 'issue')
                 AND NOT EXISTS (SELECT 1 FROM approvals a WHERE a.task_id = t.id
                   AND (a.status = 'pending' OR (a.status = 'approved' AND a.action NOT IN ('{}', '{}'))))
                 AND EXISTS (SELECT 1 FROM approvals a WHERE a.task_id = t.id AND a.status IN ('denied', 'expired')
                   AND NOT EXISTS (SELECT 1 FROM events e WHERE e.task_id = t.id AND e.actor = 'uran'
                     AND e.event IN ('notice reviewing', 'notice working')
                     AND e.ts_ms >= CASE a.status WHEN 'expired' THEN a.expires_ms ELSE COALESCE(a.decided_ms, 0) END))
                 ORDER BY id LIMIT {LIST_LIMIT}",
                Self::COLUMNS,
                crate::commands::daemon::ASK_ACTION,
                crate::commands::daemon::READ_MR_ACTION
            ),
            &[],
        )
    }

    /// 等待送到 GitLab 的狀態通知：有 `notice <state>`、之後沒有 `notified <state>` 的 (任務, 狀態, 失敗次數)。
    /// `pending_notices` 由寫入 `events` 的 trigger 維護
    pub fn pending_notices(&self) -> Result<Vec<(Task, String, u32)>> {
        // 只有 uran 自己寫的、固定的狀態 (事件文字不會來自外部)
        let states = NOTICE_STATES
            .iter()
            .map(|s| format!("'{s}'"))
            .collect::<Vec<_>>()
            .join(",");
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT p.task_id, p.state,
                   (SELECT COUNT(*) FROM events f WHERE f.task_id = p.task_id AND f.id > p.event_id
                      AND f.actor = 'uran' AND f.event = 'notify failed ' || p.state)
                 FROM pending_notices p WHERE p.state IN ({states})
                 ORDER BY p.event_id LIMIT {LIST_LIMIT}"
            ))
            .map_err(|e| self.db(e))?;
        let rows: Vec<(i64, String, u32)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|e| self.db(e))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| self.db(e))?;
        let mut out = Vec::new();
        for (id, state, failed) in rows {
            if let Some(t) = self.get(id)? {
                out.push((t, state, failed));
            }
        }
        Ok(out)
    }

    /// 以去重鍵找任務 (同一個觸發再次送來時)。
    pub fn by_dedup_key(&self, key: &str) -> Result<Option<i64>> {
        self.conn
            .query_row("SELECT id FROM tasks WHERE dedup_key = ?1", [key], |r| r.get(0))
            .optional()
            .map_err(|e| self.db(e))
    }

    /// 同一個 MR／Issue 進行中 (queued 或 claimed) 的任務：由 GitLab 觸發的，與使用者指定而已確認的。
    /// 使用者指定而還沒確認的 ([`Task::is_unresolved_item`]) 不算：確認時才檢查，已有其他任務就關閉
    pub fn open_external(&self, kind: &str, project_id: u64, iid: u64) -> Result<Option<i64>> {
        self.conn
            .query_row(
                &format!(
                    "SELECT id FROM tasks WHERE status IN ('queued','claimed') AND {ITEM_TASK}
                     AND json_extract(ext, '$.kind') = ?1 AND json_extract(ext, '$.project_id') = ?2
                     AND json_extract(ext, '$.iid') = ?3 ORDER BY id LIMIT 1"
                ),
                params![kind, project_id as i64, iid as i64],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| self.db(e))
    }

    /// 新的觸發併入進行中的任務：記下事件 (同一個觸發只記一次)，有新的留言時換成觸發的留言。
    /// 這個觸發已經併入過這個任務。
    pub fn has_merged(&self, id: i64, key: &str) -> Result<bool> {
        self.conn
            .query_row(
                "SELECT 1 FROM events WHERE task_id = ?1 AND event = ?2 LIMIT 1",
                params![id, format!("merge {key}")],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map(|r| r.is_some())
            .map_err(|e| self.db(e))
    }

    pub fn merge_trigger(&self, id: i64, key: &str, note_id: Option<u64>) -> Result<bool> {
        let event = format!("merge {key}");
        if self.has_merged(id, key)? {
            return Ok(false);
        }
        if let Some(n) = note_id {
            self.conn
                .execute(
                    "UPDATE tasks SET ext = json_set(ext, '$.note_id', ?2), updated_ms = ?3 WHERE id = ?1",
                    params![id, n as i64, time::now_ms()],
                )
                .map_err(|e| self.db(e))?;
        } else {
            self.conn
                .execute(
                    "UPDATE tasks SET updated_ms = ?2 WHERE id = ?1",
                    params![id, time::now_ms()],
                )
                .map_err(|e| self.db(e))?;
        }
        self.event(id, "gitlab", &event)?;
        Ok(true)
    }

    /// 併入的觸發數 (給 agent 看「有新的留言」)。
    pub fn merged_count(&self, id: i64) -> Result<u64> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM events WHERE task_id = ?1 AND event LIKE 'merge %'",
                [id],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n as u64)
            .map_err(|e| self.db(e))
    }

    /// `agent` 最後一次 `checkout` (或 `fetch_discussion`) 之後才併入的觸發數：agent 還沒看過的新要求。
    /// 這個 agent 沒有 checkout 過時是全部併入的觸發 (接手別人的任務也要先看過)。
    /// 以成功的那次開始時 (`<op> started`，呼叫 oberon 之前寫入) 為準：取得內容的期間才併入的觸發不算看過
    pub fn unseen_triggers(&self, id: i64, agent: &str) -> Result<u64> {
        self.conn
            .query_row(
                "WITH done AS (SELECT MAX(id) AS d FROM events
                    WHERE task_id = ?1 AND actor = ?2 AND event IN ('checkout', 'fetch_discussion'))
                 SELECT COUNT(*) FROM events WHERE task_id = ?1 AND event LIKE 'merge %' AND id > COALESCE(
                    (SELECT MAX(e.id) FROM events e, done WHERE e.task_id = ?1 AND e.actor = ?2
                        AND e.event IN ('checkout started', 'fetch_discussion started') AND e.id < done.d),
                    (SELECT d FROM done), 0)",
                params![id, agent],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n as u64)
            .map_err(|e| self.db(e))
    }

    /// uran 建立的分支最後一次由 uran 推上的 commit (`branch_head <分支> @<專案> <commit>`；任何任務、任何 agent)。
    /// 分支名稱大小寫須相同；沒有紀錄時為 `None`。oberon 只在 GitLab 上的分支現在就是這個 commit 時當成 uran 的分支
    /// (之後有人推過、或刪掉後別人建立同名分支，都算別人的)
    pub fn branch_head(&self, project_id: u64, branch: &str) -> Result<Option<String>> {
        let prefix = format!("branch_head {branch} @{project_id} ");
        let ev: Option<String> = self
            .conn
            .query_row(BRANCH_HEAD_SQL, prefix_bounds(&prefix), |r| r.get(0))
            .optional()
            .map_err(|e| self.db(e))?;
        Ok(ev
            .and_then(|e| e.strip_prefix(&prefix).map(str::to_string))
            .filter(|h| h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit())))
    }

    /// push 過的分支與推到的專案 (`push <branch> @<project>`；舊版的 `push <branch>` 沒有專案)。
    pub fn pushed_project(&self, id: i64, branch: &str) -> Result<Option<Option<u64>>> {
        let mut stmt = self
            .conn
            .prepare("SELECT event FROM events WHERE task_id = ?1 AND event LIKE 'push %' ORDER BY id DESC")
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map([id], |r| r.get::<_, String>(0))
            .map_err(|e| self.db(e))?;
        for r in rows {
            let ev = r.map_err(|e| self.db(e))?;
            let rest = ev.strip_prefix("push ").unwrap_or_default();
            match rest.rsplit_once(" @") {
                Some((b, p)) if b == branch => return Ok(Some(p.parse().ok())),
                None if rest == branch => return Ok(Some(None)),
                _ => {}
            }
        }
        Ok(None)
    }

    /// 登記 agent 資料夾內的 repo (system 建立的與 `link_repo` 的)：屬於 agent，不綁任務。
    /// 同一 (agent, path) 只有一筆 (路徑不分大小寫，APFS)；已登記到同一個專案時沿用，別的專案時拒絕。
    /// 每個 agent 最多 [`MAX_REPOS`] 筆：超過時拒絕新的登記 (使用者以 `uran repo remove` 刪除不用的)。
    pub fn register_repo(&self, agent: &str, path: &str, project_id: u64, project_path: &str) -> Result<Repo> {
        let r = self.immediate(|| {
            if let Some(mut r) = self.repo(agent, path)? {
                // 專案改名或搬移後重新登記：換成新的路徑
                if r.project_id == project_id && r.project_path != project_path {
                    self.conn
                        .execute(
                            "UPDATE repos SET project_path = ?3 WHERE agent = ?1 AND path = ?2",
                            params![r.agent, r.path, project_path],
                        )
                        .map_err(|e| self.db(e))?;
                    r.project_path = project_path.to_string();
                }
                return Ok(r);
            }
            let n: i64 = self
                .conn
                .query_row("SELECT COUNT(*) FROM repos WHERE agent = ?1", [agent], |r| r.get(0))
                .map_err(|e| self.db(e))?;
            if n >= MAX_REPOS as i64 {
                return Err(Error::new(format!(
                    "at most {MAX_REPOS} registered repositories per agent: ask the user to remove unused ones \
                     (uran repo list --agent {agent}, uran repo remove {agent} <path>)"
                )));
            }
            self.conn
                .execute(
                    "INSERT INTO repos (agent, path, project_id, project_path, created_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![agent, path, project_id as i64, project_path, time::now_ms()],
                )
                .map_err(|e| self.db(e))?;
            self.repo(agent, path)?
                .ok_or_else(|| Error::new("tasks.db: repo vanished"))
        })?;
        check_repo_project(&r, project_id)?;
        Ok(r)
    }

    /// 刪除登記 (路徑不分大小寫；不碰 workspace 的檔案)。之後這個路徑不能 push，直到再次登記。
    pub fn remove_repo(&self, agent: &str, path: &str) -> Result<Option<Repo>> {
        let Some(r) = self.repo(agent, path)? else {
            return Ok(None);
        };
        self.conn
            .execute(
                "DELETE FROM repos WHERE agent = ?1 AND path = ?2",
                params![r.agent, r.path],
            )
            .map_err(|e| self.db(e))?;
        if let Some(a) = &self.audit {
            a.record(
                "repo",
                json!({"agent": r.agent, "op": "remove", "path": r.path, "project_id": r.project_id}),
            );
        }
        Ok(Some(r))
    }

    /// 這個 agent 登記的 repo (路徑不分大小寫)。
    pub fn repo(&self, agent: &str, path: &str) -> Result<Option<Repo>> {
        Ok(self
            .repo_rows("WHERE agent = ?1 AND path = ?2 COLLATE NOCASE", &[&agent, &path])?
            .into_iter()
            .next())
    }

    /// 登記的 repo (`agent` 省略時為全部；agent、路徑排序)。
    pub fn repos(&self, agent: Option<&str>) -> Result<Vec<Repo>> {
        match agent {
            Some(a) => self.repo_rows("WHERE agent = ?1", &[&a]),
            None => self.repo_rows("", &[]),
        }
    }

    fn repo_rows(&self, filter: &str, args: &[&dyn rusqlite::ToSql]) -> Result<Vec<Repo>> {
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT agent, path, project_id, project_path, created_ms FROM repos {filter} ORDER BY agent, path"
            ))
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map(args, |r| {
                Ok(Repo {
                    agent: r.get(0)?,
                    path: r.get(1)?,
                    project_id: r.get::<_, i64>(2)? as u64,
                    project_path: r.get(3)?,
                    created: time::rfc3339(r.get(4)?),
                })
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// 以 `BEGIN IMMEDIATE` 執行 (先取得寫入鎖：計數與寫入之間不會被其他連線插入)。
    pub(crate) fn immediate<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        // 已在 transaction 內：併入外層，`f` 失敗時外層也要回傳錯誤 (整個一起取消)
        if !self.conn.is_autocommit() {
            return f();
        }
        self.conn.execute_batch("BEGIN IMMEDIATE;").map_err(|e| self.db(e))?;
        match f() {
            Ok(v) => {
                if let Err(e) = self.conn.execute_batch("COMMIT;") {
                    // 沒取消的話，之後的寫入會併進這個沒完成的 transaction
                    let _ = self.conn.execute_batch("ROLLBACK;");
                    return Err(self.db(e));
                }
                Ok(v)
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK;");
                Err(e)
            }
        }
    }

    /// 核准後直接交給 agent 的 GitLab MR 任務 (`request_related_mrs`)：不經 queued，其他 agent 無法先 claim。
    /// `dedup_key` 已存在時不新增，回傳 `None`。
    pub fn add_claimed_gitlab(
        &self,
        title: &str,
        body: &str,
        dedup_key: &str,
        ext: &External,
        untrusted: bool,
        agent: &str,
    ) -> Result<Option<i64>> {
        let title = title.trim();
        if title.is_empty() || title.chars().count() > MAX_TITLE || body.len() > MAX_BODY || dedup_key.is_empty() {
            return Err(Error::new("invalid external task"));
        }
        let ext_json = serde_json::to_string(ext).map_err(|e| Error::new(e.to_string()))?;
        // 沒有觸發者：由使用者指定的任務延伸出來的
        let source = if ext.author.is_empty() { "user" } else { "gitlab" };
        let now = time::now_ms();
        let n = self
            .conn
            .execute(
                "INSERT OR IGNORE INTO tasks (title, body, source, status, claimed_by, created_ms, updated_ms, untrusted, dedup_key, ext)
                 VALUES (?1, ?2, ?8, 'claimed', ?3, ?4, ?4, ?5, ?6, ?7)",
                params![title, body, agent, now, untrusted, dedup_key, ext_json, source],
            )
            .map_err(|e| self.db(e))?;
        if n != 1 {
            return Ok(None);
        }
        let id = self.conn.last_insert_rowid();
        self.event(id, "gitlab", "add")?;
        self.event(id, agent, "claim")?;
        Ok(Some(id))
    }
    /// 過期的核准標為 expired。
    pub fn expire(&self) -> Result<()> {
        self.expire_at(time::now_ms())
    }

    /// `expires_ms` 當下仍有效，之後 (嚴格大於) 才過期。
    /// 先查有沒有要改的，沒有就不寫：讀核准清單時不必等寫入鎖
    fn expire_at(&self, now_ms: i64) -> Result<()> {
        // 已核准的大 MR 確認不過期：daemon 稍後才處理 (例如當時 oberon 沒連線) 時仍照使用者的決定放行；
        // 已核准的提問 (`ask`) 也不過期：agent 晚點查 approval_status 時仍是「同意」，不會變成「沒有回覆」；
        // 已核准的不受信任任務 (`auto untrusted`) 也不過期：Auto 並行數滿、排隊超過一天時不必再核准一次
        // (核准綁定任務內容與 MR 的 HEAD，內容改變時要重新核准；開始時用掉、任務取消時失效)
        let due = "status IN ('pending', 'approved') AND expires_ms < ?1
             AND (status = 'pending' OR action NOT IN (?2, ?3, ?4))";
        let p = params![
            now_ms,
            crate::commands::oberon::LARGE_MR_ACTION,
            crate::commands::daemon::ASK_ACTION,
            crate::commands::task_run::UNTRUSTED_ACTION
        ];
        let any = |cond: &str, p: &[&dyn rusqlite::ToSql]| -> Result<bool> {
            self.conn
                .query_row(
                    &format!("SELECT EXISTS (SELECT 1 FROM approvals WHERE {cond})"),
                    p,
                    |r| r.get(0),
                )
                .map_err(|e| self.db(e))
        };
        if any(due, p)? {
            // 沒有回答的記一筆狀況；和更新在同一個指令，兩個程序同時檢查也只記一次
            let waited: Vec<(String, String)> = self
                .conn
                .prepare(
                    "UPDATE approvals SET status = 'expired' WHERE status = 'pending' AND expires_ms < ?1
                     RETURNING agent, action",
                )
                .and_then(|mut q| q.query_map([now_ms], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
                .map_err(|e| self.db(e))?;
            self.conn
                .execute(&format!("UPDATE approvals SET status = 'expired' WHERE {due}"), p)
                .map_err(|e| self.db(e))?;
            for (agent, action) in waited {
                self.approval_incident(&agent, &action, "expired");
            }
        }
        // 已結束超過保留天數的刪除 (任務仍在進行中的保留：例如保留中任務的大 MR 確認)；提問核准後不會用掉，也算已結束
        let old = now_ms - APPROVAL_KEEP_DAYS * time::DAY_MS;
        let done = format!(
            "(status IN ('denied', 'expired', 'used') OR (status = 'approved' AND action = '{}'))
             AND COALESCE(decided_ms, created_ms) < ?1 AND expires_ms < ?1
             AND NOT EXISTS (SELECT 1 FROM tasks WHERE tasks.id = approvals.task_id AND tasks.status IN ('queued', 'claimed'))",
            crate::commands::daemon::ASK_ACTION
        );
        if !any(&done, &[&old])? {
            return Ok(());
        }
        self.conn
            .execute(
                &format!("DELETE FROM approval_items WHERE approval_id IN (SELECT id FROM approvals WHERE {done})"),
                [old],
            )
            .map_err(|e| self.db(e))?;
        self.conn
            .execute(&format!("DELETE FROM approvals WHERE {done}"), [old])
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// agent 請求核准；同樣的請求 (任務、agent、操作、內容 hash) 已在等待或已核准時回傳既有的 id。
    /// 每個 agent 最多 [`MAX_PENDING_PER_AGENT`] 筆等待中的 (各自計算；uran 自己的不限)，超過時拒絕；
    /// agent 的請求一律經 [`Store::request_approval_of`] (依 Agent 的設定)。
    /// 提問 (`ask`) 只沿用等待中的：已回答的再問一次是新的提問 (已核准的提問不過期，不可永遠沿用舊的同意)。
    pub fn request_approval(
        &self,
        task_id: i64,
        agent: &str,
        action: &str,
        hash: &str,
        summary: &str,
        detail: &str,
    ) -> Result<i64> {
        self.request_approval_of(task_id, agent, action, hash, summary, detail, "", MAX_PENDING_PER_AGENT)
    }

    /// 同 [`Store::request_approval`]，另記下核准後要送出的全文 `body` (和摘要在同一個 statement 寫入)；
    /// 等待中的上限為 `max` (`agents.<名稱>.pending_approvals`)
    #[allow(clippy::too_many_arguments)]
    pub fn request_approval_of(
        &self,
        task_id: i64,
        agent: &str,
        action: &str,
        hash: &str,
        summary: &str,
        detail: &str,
        body: &str,
        max: i64,
    ) -> Result<i64> {
        self.expire()?;
        if let Some(id) = self
            .conn
            .query_row(
                "SELECT id FROM approvals WHERE task_id = ?1 AND agent = ?2 AND action = ?3 AND payload_hash = ?4
                 AND (status = 'pending' OR (status = 'approved' AND action != ?5)) ORDER BY id DESC LIMIT 1",
                params![task_id, agent, action, hash, crate::commands::daemon::ASK_ACTION],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| self.db(e))?
        {
            return Ok(id);
        }
        let now = time::now_ms();
        // 移除了看不見的字元時標示：摘要不是完整的請求 (主對話不能代核准)
        let hidden = summary.chars().any(crate::sanitize::is_unsafe);
        let summary: String = summary
            .chars()
            .filter(|c| !crate::sanitize::is_unsafe(*c))
            .chain(if hidden { crate::permits::CUT } else { "" }.chars())
            .take(MAX_SUMMARY)
            .collect();
        // 數量與寫入在同一個 statement：平行的請求不會一起超過
        let added = self
            .conn
            .execute(
                "INSERT INTO approvals (task_id, agent, action, payload_hash, summary, detail, status, created_ms, expires_ms, body)
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7, ?8, ?10
                 WHERE ?2 = 'uran' OR (SELECT COUNT(*) FROM approvals WHERE agent = ?2 AND status = 'pending') < ?9",
                params![
                    task_id,
                    agent,
                    action,
                    hash,
                    summary,
                    detail,
                    now,
                    now + APPROVAL_TTL_MS,
                    max,
                    body
                ],
            )
            .map_err(|e| self.db(e))?;
        if added == 0 {
            return Err(Error::new(format!(
                "you already have {max} or more requests waiting for the user's approval, which is your limit; wait for them (approval_status) before asking for more. {}",
                raise_hint(agent, "--pending-approvals")
            )));
        }
        let id = self.conn.last_insert_rowid();
        self.event(task_id, agent, &format!("approval_requested {id} {action}"))?;
        Ok(id)
    }

    /// 核准後要送出的全文；沒有記下 (不是留言或開 MR、舊的核准) 時為 `None`
    pub fn approval_body(&self, id: i64) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT body FROM approvals WHERE id = ?1", [id], |r| {
                r.get::<_, String>(0)
            })
            .optional()
            .map(|b| b.filter(|b| !b.is_empty()))
            .map_err(|e| self.db(e))
    }

    /// agent 等待中的某個動作的核准數，不含內容 hash 相同的 (同樣的請求會沿用既有的 id)
    pub fn pending_approvals(&self, agent: &str, action: &str, except_hash: &str) -> Result<i64> {
        self.expire()?;
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM approvals WHERE agent = ?1 AND action = ?2 AND payload_hash != ?3 AND status = 'pending'",
                params![agent, action, except_hash],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))
    }

    /// agent 等待中的核准總數
    pub fn pending_total(&self, agent: &str) -> Result<i64> {
        self.expire()?;
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM approvals WHERE agent = ?1 AND status = 'pending'",
                [agent],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))
    }

    fn approval_rows(&self, filter: &str, args: &[&dyn rusqlite::ToSql]) -> Result<Vec<Approval>> {
        self.expire()?;
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT id, task_id, agent, action, summary, detail, status, created_ms, expires_ms, decided_by, reasons, \
                 body != '' AND substr(summary, -length(body)) != body, chat FROM approvals {filter} ORDER BY id"
            ))
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map(args, |r| {
                Ok(Approval {
                    id: r.get(0)?,
                    task_id: r.get(1)?,
                    agent: r.get(2)?,
                    action: r.get(3)?,
                    summary: r.get(4)?,
                    detail: r.get(5)?,
                    status: r.get(6)?,
                    created: time::rfc3339(r.get(7)?),
                    expires: time::rfc3339(r.get(8)?),
                    decided_by: r.get(9)?,
                    reasons: r.get(10)?,
                    partial: r.get(11)?,
                    chat: r.get(12)?,
                })
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// 使用者看的核准清單 (預設只有等待中的)。
    pub fn approvals(&self, all: bool) -> Result<Vec<Approval>> {
        if all {
            self.approval_rows("", &[])
        } else {
            self.approval_rows("WHERE status = 'pending'", &[])
        }
    }

    /// 記下請求這個核准的 session (miranda 的 `X-Uran-Session`)：記最後一次提出的 (相同請求沿用同一個核准)，只限同一個 agent。
    /// 終端機再次提出時保留原本的對話：核准卡仍列出它的追認
    pub fn approval_set_session(&self, id: i64, agent: &str, session: &str) -> Result<()> {
        self.conn
            .execute(
                "UPDATE approvals SET session = ?3,
                     chat = COALESCE((SELECT id FROM chats WHERE last_session = ?3 AND ?3 != '' AND agent = ?2), chat)
                 WHERE id = ?1 AND agent = ?2",
                params![id, agent, session],
            )
            .map_err(|e| self.db(e))?;
        Ok(())
    }

    /// 記下建立核准時的 tool (op) 與參數 (不含 `approval_id`)：只記第一次的 (同一個核准的請求內容相同)，只限同一個 agent；
    /// 超過 [`MAX_APPROVAL_ARGS`] 不記 (agent 仍可帶完整參數重試)
    pub fn approval_set_args(&self, id: i64, agent: &str, op: &str, args: &str) -> Result<()> {
        if args.len() > MAX_APPROVAL_ARGS {
            return Ok(());
        }
        self.conn
            .execute(
                "UPDATE approvals SET op = ?3, args = ?4 WHERE id = ?1 AND agent = ?2 AND args IS NULL",
                params![id, agent, op, args],
            )
            .map_err(|e| self.db(e))?;
        Ok(())
    }

    /// 取回核准建立時的參數 (JSON 文字)：只限同一個 agent、同一個 tool，而且核准仍等待中或已核准未使用
    pub fn approval_args(&self, id: i64, agent: &str, op: &str) -> Result<String> {
        self.expire()?;
        let row: Option<(Option<String>, String)> = self
            .conn
            .query_row(
                "SELECT args, status FROM approvals WHERE id = ?1 AND agent = ?2 AND op = ?3",
                params![id, agent, op],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| self.db(e))?;
        match row {
            Some((Some(args), status)) if status == "pending" || status == "approved" => Ok(args),
            Some((_, status)) if status != "pending" && status != "approved" => {
                let used = if status == "used" {
                    ": its request was already sent; to see its result call again with the same arguments and approval_id"
                } else {
                    ""
                };
                Err(Error::new(format!("approval {id} is {status}{used}")))
            }
            _ => Err(Error::new(format!(
                "approval {id} has no saved arguments for {op}: call again with the same arguments and approval_id"
            ))),
        }
    }

    /// push 要核准的原因 (以空白分隔，例如 `ci large`)
    pub fn approval_set_reasons(&self, id: i64, reasons: &str) -> Result<()> {
        self.conn
            .execute("UPDATE approvals SET reasons = ?2 WHERE id = ?1", params![id, reasons])
            .map_err(|e| self.db(e))?;
        Ok(())
    }

    /// 請求這個核准的 session ([`Store::approval_set_session`])
    pub fn approval_session(&self, id: i64) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT session FROM approvals WHERE id = ?1", [id], |r| {
                r.get::<_, Option<String>>(0)
            })
            .optional()
            .map(Option::flatten)
            .map_err(|e| self.db(e))
    }

    /// 這個 session 請求的核准：(id, action, status, decided_ms)，依 id。
    /// 檢討 (`lesson`) 與回顧時提出的流程不列：Agent 不等它，決定後也不接續對話
    pub fn approvals_of_session(&self, agent: &str, session: &str) -> Result<Vec<SessionApproval>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, action, status, decided_ms FROM approvals WHERE agent = ?1 AND session = ?2 AND action != ?3
                 AND id NOT IN (SELECT approval FROM flow_reviews WHERE approval IS NOT NULL) ORDER BY id",
            )
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map(params![agent, session, crate::commands::daemon::LESSON_ACTION], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// 核准決定的時間 (epoch 毫秒)；未決定或不存在時為 `None`
    pub fn approval_decided_ms(&self, id: i64) -> Result<Option<i64>> {
        self.conn
            .query_row("SELECT decided_ms FROM approvals WHERE id = ?1", [id], |r| r.get(0))
            .optional()
            .map(Option::flatten)
            .map_err(|e| self.db(e))
    }

    pub fn approval(&self, id: i64) -> Result<Option<Approval>> {
        Ok(self.approval_rows("WHERE id = ?1", &[&id])?.into_iter().next())
    }

    /// 使用者核准或拒絕 (只限等待中、未過期，且綁定的任務沒有取消)。
    /// 核准後的有效期從核准的時間重新起算 [`APPROVAL_TTL_MS`] (請求後很久才核准，agent 仍有完整的時間使用)
    pub fn decide(&self, id: i64, approve: bool) -> Result<()> {
        self.decide_with_detail(id, approve, None)
    }

    /// 同 [`Store::decide`]，`detail` 為 `Some((讀到的, 新的))` 時在同一個 UPDATE 換掉綁定的內部資料
    /// (例如使用者核准前編輯的回覆)：只有還在等待、且內部資料仍是 `讀到的` 時才生效 (compare-and-swap)。
    /// 等待中的內部資料不會單獨被改寫：CLI 的核准拿到的一定是 agent 的原提案
    pub fn decide_with_detail(&self, id: i64, approve: bool, detail: Option<(&str, &str)>) -> Result<()> {
        self.decide_as(id, approve, detail, "user")
    }

    /// [`Store::decide_with_detail`]，並記下核准者 (`user`、`auto`、`agent:<名稱>`)
    pub fn decide_as(&self, id: i64, approve: bool, detail: Option<(&str, &str)>, by: &str) -> Result<()> {
        self.expire()?;
        let status = if approve { "approved" } else { "denied" };
        let now = time::now_ms();
        let (expect, new) = match detail {
            Some((e, n)) => (Some(e), Some(n)),
            None => (None, None),
        };
        let n = self
            .conn
            .execute(
                &format!(
                    "UPDATE approvals SET status = ?2, decided_ms = ?3,
                     expires_ms = CASE WHEN ?2 = 'approved' THEN ?4 ELSE expires_ms END,
                     detail = COALESCE(?6, detail), decided_by = ?7
                     WHERE id = ?1 AND status = 'pending' AND (?5 IS NULL OR detail = ?5) AND {LIVE_APPROVAL_TASK}"
                ),
                params![id, status, now, now + APPROVAL_TTL_MS, expect, new, by],
            )
            .map_err(|e| self.db(e))?;
        if n != 1 {
            return Err(self.not_pending(id)?);
        }
        let task: i64 = self
            .conn
            .query_row("SELECT task_id FROM approvals WHERE id = ?1", [id], |r| r.get(0))
            .map_err(|e| self.db(e))?;
        if !approve && let Some(a) = self.approval(id)? {
            self.approval_incident(&a.agent, &a.action, "denied");
        }
        self.event(task, by, &format!("approval_{status} {id}"))
    }

    /// 核准不能決定的原因
    fn not_pending(&self, id: i64) -> Result<Error> {
        let Some(a) = self.approval(id)? else {
            return Ok(Error::new(format!(
                "approval {id} does not exist (see uran approval list)"
            )));
        };
        let why = match a.status.as_str() {
            "approved" => "it was already approved and the agent has not used it yet",
            "used" => "it was already approved and used",
            "denied" => "it was already denied",
            "expired" => "it has expired or was withdrawn; the agent has to ask again",
            _ if a.task_id > 0 && self.status_of(a.task_id)?.is_none_or(|s| s == "cancelled") => {
                "its task was cancelled"
            }
            _ => "its content changed; look at it again",
        };
        Ok(Error::new(format!("approval {id} is not pending: {why}")))
    }

    /// WebUI 的通知 (權限模式 notify、主對話的核准)：文字清除控制字元、截斷；保留最近 [`MAX_NOTICES`] 則
    pub fn notice_add(&self, agent: &str, kind: &str, text: &str, approval: Option<i64>) -> Result<i64> {
        self.notice_add_due(agent, kind, text, approval, None)
    }

    /// 同 [`Store::notice_add`]，另記自動生效的時間 (epoch ms)
    pub fn notice_add_due(
        &self,
        agent: &str,
        kind: &str,
        text: &str,
        approval: Option<i64>,
        due_ms: Option<i64>,
    ) -> Result<i64> {
        let text: String = crate::sanitize::terminal_safe(text).chars().take(MAX_SUMMARY).collect();
        self.conn
            .execute(
                "INSERT INTO notices (created_ms, agent, kind, text, approval_id, due_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![time::now_ms(), agent, kind, text, approval, due_ms],
            )
            .map_err(|e| self.db(e))?;
        let id = self.conn.last_insert_rowid();
        // Agent 發的與其他通知各自保留最近的：Agent 發再多也不會擠掉秘密外洩等警告
        self.conn
            .execute(
                "DELETE FROM notices WHERE (kind IN (?1, ?4)) = (?2 IN (?1, ?4)) AND id <= (
                   SELECT id FROM notices WHERE (kind IN (?1, ?4)) = (?2 IN (?1, ?4)) ORDER BY id DESC LIMIT 1 OFFSET ?3)",
                params![AGENT_NOTICE, kind, MAX_NOTICES, FLOW_EDIT_NOTICE],
            )
            .map_err(|e| self.db(e))?;
        Ok(id)
    }

    /// Agent 以 `notify_user` 發的通知 ([`AGENT_NOTICE`])：`text` 已遮蔽與清洗
    pub fn notice_from_agent(&self, agent: &str, text: &str, chat: Option<&str>, untrusted: bool) -> Result<i64> {
        self.immediate(|| {
            let id = self.notice_add(agent, AGENT_NOTICE, text, None)?;
            self.conn
                .execute(
                    "UPDATE notices SET chat_id = ?2, untrusted = ?3 WHERE id = ?1",
                    params![id, chat, untrusted],
                )
                .map_err(|e| self.db(e))?;
            Ok(id)
        })
    }

    /// 所有 Agent 自 `since_ms` 起以 `notify_user` 發的通知數
    pub fn agent_notices_since(&self, since_ms: i64) -> Result<i64> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM notices WHERE kind = ?1 AND created_ms > ?2",
                params![AGENT_NOTICE, since_ms],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))
    }

    /// 在這段對話 (含它先前的任務回合) 或這個 session 接手過不受信任的任務 ([`Store::note_claimant`]；任務完成後仍算)
    pub fn took_untrusted(&self, session: &str, chat: Option<&str>) -> Result<bool> {
        self.claimed_untrusted(
            "SELECT ?1 || ?3 WHERE ?3 <> ''
             UNION ALL SELECT ?2 || ?4 WHERE ?4 IS NOT NULL
             UNION ALL SELECT ?1 || session FROM auto_runs WHERE chat_id = ?4",
            params![CLAIMED_IN_SESSION, CLAIMED_IN_CHAT, session, chat],
        )
    }

    /// `agent` 手上有或 24 小時內做過不受信任的任務，或有處理過不受信任內容 (含在對話中自己接手的任務)、還沒封存的對話
    pub fn has_untrusted_work(&self, agent: &str) -> Result<bool> {
        let direct: bool = self
            .conn
            .query_row(
                // 提問、轉移與送回佇列會清掉 claimed_by：看 claim 的事件
                "SELECT EXISTS (SELECT 1 FROM tasks t WHERE t.untrusted <> 0 AND (
                          (t.status = 'claimed' AND t.claimed_by = ?1)
                          OR (t.updated_ms > ?2 AND EXISTS (SELECT 1 FROM events e WHERE e.task_id = t.id
                                AND e.actor = ?1 AND (e.event = 'claim' OR e.event LIKE ?3 || '%')))))
                     OR EXISTS (SELECT 1 FROM chats WHERE agent = ?1 AND untrusted <> 0 AND state <> 'closed')",
                params![agent, time::now_ms() - time::DAY_MS, RENAMED_FROM],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))?;
        Ok(direct || self.open_chat_took_untrusted(agent)?)
    }

    /// `agent` 還沒封存的對話中，有自己接手過不受信任任務的
    fn open_chat_took_untrusted(&self, agent: &str) -> Result<bool> {
        self.claimed_untrusted(
            "SELECT ?2 || id FROM chats WHERE agent = ?3 AND state <> 'closed'
             UNION ALL SELECT ?1 || r.session FROM auto_runs r JOIN chats c ON c.id = r.chat_id
                       WHERE c.agent = ?3 AND c.state <> 'closed'",
            params![CLAIMED_IN_SESSION, CLAIMED_IN_CHAT, agent],
        )
    }

    /// `agent` 手上有或 24 小時內做過、其中一次不知道在哪裡接手的不受信任任務 (紀錄寫不進去、沒帶 session，或改過名)。
    /// 一次接手的地點：它之後、下一次 claim 之前的紀錄或任務回合
    pub fn has_unplaced_untrusted(&self, agent: &str) -> Result<bool> {
        self.conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM tasks t JOIN events c ON c.task_id = t.id
                   WHERE t.untrusted <> 0 AND t.chat_id IS NULL
                     AND ((t.status = 'claimed' AND t.claimed_by = ?1) OR t.updated_ms > ?2)
                     AND c.actor = ?1 AND (c.event = 'claim' OR c.event LIKE ?3 || '%')
                     AND NOT EXISTS (SELECT 1 FROM auto_runs r WHERE r.task_id = t.id AND r.agent = ?1 AND r.started_ms >= c.ts_ms
                           AND NOT EXISTS (SELECT 1 FROM events n WHERE n.task_id = t.id AND n.event = 'claim'
                                             AND n.id > c.id AND n.ts_ms <= r.started_ms))
                     AND NOT EXISTS (SELECT 1 FROM events e WHERE e.task_id = t.id AND e.actor = 'uran' AND e.id > c.id
                           AND (e.event LIKE ?4 || '%' OR e.event LIKE ?5 || '%' OR e.event LIKE ?6 || '%')
                           AND NOT EXISTS (SELECT 1 FROM events n WHERE n.task_id = t.id AND n.event = 'claim'
                                             AND n.id > c.id AND n.id < e.id)))",
                params![
                    agent,
                    time::now_ms() - time::DAY_MS,
                    RENAMED_FROM,
                    CLAIMED_IN_CHAT,
                    CLAIMED_IN_SESSION,
                    CLAIMED_IN_RUN
                ],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))
    }

    /// `events` (查出事件文字的 SQL) 中有不受信任任務的接手紀錄
    fn claimed_untrusted(&self, events: &str, params: &[&dyn rusqlite::ToSql]) -> Result<bool> {
        self.conn
            .query_row(
                &format!(
                    "SELECT EXISTS (SELECT 1 FROM events e JOIN tasks t ON t.id = e.task_id
                       WHERE e.event IN ({events}) AND e.actor = 'uran' AND t.untrusted <> 0)"
                ),
                params,
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))
    }

    /// `agent` 自 `since_ms` 起某一類、以 `prefix` 開頭的通知的數量
    pub fn notices_starting(&self, agent: &str, kind: &str, prefix: &str, since_ms: i64) -> Result<i64> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM notices WHERE agent = ?1 AND kind = ?2 AND created_ms > ?3 AND substr(text, 1, length(?4)) = ?4",
                params![agent, kind, since_ms, prefix],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))
    }

    /// 同 [`Store::notice_add`]，但同一個 agent、同一類的最新一則還沒看過且內容相同時，以新的取代
    /// (反覆發生的同一件事只留一則；內容不同的照常新增，不蓋掉管理者還沒看到的資訊)
    pub fn notice_replace_unseen(&self, agent: &str, kind: &str, text: &str) -> Result<i64> {
        let text: String = crate::sanitize::terminal_safe(text).chars().take(MAX_SUMMARY).collect();
        self.conn
            .execute(
                "DELETE FROM notices WHERE id = (SELECT MAX(id) FROM notices WHERE agent = ?1 AND kind = ?2) \
                 AND seen = 0 AND text = ?3",
                params![agent, kind, text],
            )
            .map_err(|e| self.db(e))?;
        self.notice_add(agent, kind, &text, None)
    }

    /// 最近的通知 (新的在前)：Agent 發的與其他的各最多 `limit` 則
    pub fn notices(&self, limit: i64) -> Result<Vec<Notice>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT n.id, n.created_ms, n.agent, n.kind, n.text, n.approval_id, n.seen, a.status, n.due_ms,
                        n.chat_id, c.title, n.untrusted
                 FROM notices n LEFT JOIN approvals a ON a.id = n.approval_id
                      LEFT JOIN chats c ON c.id = n.chat_id
                 WHERE n.id IN (SELECT id FROM notices WHERE kind IN (?2, ?3) ORDER BY id DESC LIMIT ?1)
                    OR n.id IN (SELECT id FROM notices WHERE kind NOT IN (?2, ?3) ORDER BY id DESC LIMIT ?1)
                 ORDER BY n.id DESC",
            )
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map(params![limit, AGENT_NOTICE, FLOW_EDIT_NOTICE], |r| {
                Ok(Notice {
                    id: r.get(0)?,
                    created: time::rfc3339(r.get(1)?),
                    agent: r.get(2)?,
                    kind: r.get(3)?,
                    text: r.get(4)?,
                    approval_id: r.get(5)?,
                    seen: r.get::<_, i64>(6)? != 0,
                    approval_status: r.get(7)?,
                    due_ms: r.get(8)?,
                    chat: r.get(9)?,
                    chat_title: r.get(10)?,
                    untrusted: r.get::<_, i64>(11)? != 0,
                })
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<std::result::Result<_, _>>().map_err(|e| self.db(e))
    }

    /// 通知標為已讀 (`id` 以前的全部)
    pub fn notices_seen(&self, upto: i64) -> Result<()> {
        self.conn
            .execute("UPDATE notices SET seen = 1 WHERE id <= ?1", [upto])
            .map_err(|e| self.db(e))?;
        Ok(())
    }

    /// 未讀的通知數
    pub fn notices_unseen(&self) -> Result<i64> {
        self.conn
            .query_row("SELECT COUNT(*) FROM notices WHERE seen = 0", [], |r| r.get(0))
            .map_err(|e| self.db(e))
    }

    /// `since` 之後還沒讀、要管理者注意的通知 ([`ALERT_NOTICES`])：數量與最新一則的時間 (沒有時為 `None`)
    pub fn notices_alert(&self, since: i64) -> Result<Option<(u64, i64)>> {
        self.notices_unread(&ALERT_NOTICES, since)
    }

    /// 同 [`Store::notices_alert`]，指定種類 (固定的常數)
    pub fn notices_unread(&self, kinds: &[&'static str], since: i64) -> Result<Option<(u64, i64)>> {
        let kinds = kinds.iter().map(|k| format!("'{k}'")).collect::<Vec<_>>().join(",");
        self.conn
            .query_row(
                &format!("SELECT COUNT(*), MAX(created_ms) FROM notices WHERE seen = 0 AND created_ms > ?1 AND kind IN ({kinds})"),
                [since],
                |r| Ok(r.get::<_, Option<i64>>(1)?.map(|at| (r.get::<_, i64>(0).unwrap_or(0).max(0) as u64, at))),
            )
            .map_err(|e| self.db(e))
    }

    /// 核准仍可使用 (已核准、未過期、未用過)，且任務、agent、操作、內容 hash 都相同；不改變狀態。
    /// 分項處理的核准 (相關 MR) 先以此確認，全部成功後才 [`Store::consume`]。
    pub fn check_approved(&self, id: i64, task_id: i64, agent: &str, action: &str, hash: &str) -> Result<()> {
        self.expire()?;
        let n: i64 = self
            .conn
            .query_row(
                &format!(
                    "SELECT COUNT(*) FROM approvals WHERE id = ?1 AND status = 'approved' AND task_id = ?2
                     AND agent = ?3 AND action = ?4 AND payload_hash = ?5 AND {LIVE_APPROVAL_TASK}"
                ),
                params![id, task_id, agent, action, hash],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))?;
        if n != 1 {
            return Err(Error::new(format!(
                "approval {id} is not approved for this exact request (check uran approval list, or request again)"
            )));
        }
        Ok(())
    }

    /// 核准綁定的是這個請求 (任務、agent、操作、內容 hash 都相同)；不看狀態
    pub fn approval_matches(&self, id: i64, task_id: i64, agent: &str, action: &str, hash: &str) -> Result<bool> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM approvals WHERE id = ?1 AND task_id = ?2 AND agent = ?3 AND action = ?4 AND payload_hash = ?5",
                params![id, task_id, agent, action, hash],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n == 1)
            .map_err(|e| self.db(e))
    }

    /// 核准的決定 (沒有決定時為建立) 在任務最後一次送回佇列 (`requeue`) 之後 (同一毫秒視為之前：再問一次)
    pub fn decided_after_requeue(&self, id: i64, task_id: i64) -> Result<bool> {
        self.conn
            .query_row(
                "SELECT COALESCE(decided_ms, created_ms) > COALESCE(
                   (SELECT MAX(ts_ms) FROM events WHERE task_id = ?2 AND event LIKE 'requeue (%'), 0)
                 FROM approvals WHERE id = ?1",
                params![id, task_id],
                |r| r.get::<_, bool>(0),
            )
            .optional()
            .map(|b| b.unwrap_or(false))
            .map_err(|e| self.db(e))
    }

    /// 核准中已處理成功的項目與結果 (`approval_items`)。
    pub fn approval_item(&self, id: i64, item: &str) -> Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT result FROM approval_items WHERE approval_id = ?1 AND item = ?2",
                params![id, item],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| self.db(e))
    }

    /// 記下核准中處理成功的項目 (同一項目只記第一次)。只限仍可使用的核准。
    pub fn record_approval_item(&self, id: i64, item: &str, result: &str) -> Result<()> {
        self.conn
            .execute(
                "INSERT OR IGNORE INTO approval_items (approval_id, item, result, created_ms)
                 SELECT ?1, ?2, ?3, ?4 WHERE EXISTS (SELECT 1 FROM approvals WHERE id = ?1 AND status = 'approved')",
                params![id, item, result, time::now_ms()],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 使用者把 queued 的任務指定給 Agent (`None` 取消指定)。
    pub fn assign(&self, id: i64, agent: Option<&str>, actor: &str) -> Result<()> {
        let n = self
            .conn
            .execute(
                "UPDATE tasks SET assignee = ?2, updated_ms = ?3 WHERE id = ?1 AND status = 'queued'",
                params![id, agent, time::now_ms()],
            )
            .map_err(|e| self.db(e))?;
        if n != 1 {
            return Err(match self.status_of(id)? {
                None => Error::new(format!("task {id} does not exist")),
                Some(s) => Error::new(format!("task {id} is {s} (only queued tasks can be assigned)")),
            });
        }
        self.event(id, actor, &format!("assign {}", agent.unwrap_or("-")))
    }

    /// 使用者指定一個 MR 或 Issue (`uran task add --mr|--issue`、WebUI)：先保留 (held)，
    /// core daemon 以 oberon 取得資訊並檢查範圍、狀態與信任後放行 ([`Store::resolve_item_request`])。
    /// `project` 為 id 或 `group/project`；`agent` 省略時由 Auto 的規則挑選。同一個項目已有進行中的任務時拒絕。
    pub fn add_item_request(
        &self,
        kind: &str,
        project: &str,
        iid: u64,
        agent: Option<&str>,
        note: &str,
    ) -> Result<i64> {
        if kind != "mr" && kind != "issue" {
            return Err(Error::new("kind must be mr or issue"));
        }
        let (project_id, path) = match project.parse::<u64>() {
            Ok(n) if n > 0 => (n, String::new()),
            _ if crate::config::valid_gitlab_path(project, 2) => (0, project.to_string()),
            _ => return Err(Error::new("project must be an id or group/project")),
        };
        if iid == 0 || iid > i64::MAX as u64 {
            return Err(Error::new("invalid iid"));
        }
        if note.len() > MAX_BODY {
            return Err(Error::new(format!("body is larger than {MAX_BODY} bytes")));
        }
        if project_id > 0
            && let Some(other) = self.open_external(kind, project_id, iid)?
        {
            return Err(Error::new(format!(
                "task {other} is already open for this {}",
                item_name(kind)
            )));
        }
        let ext = External {
            kind: kind.into(),
            project_id,
            iid,
            note_id: None,
            author: String::new(),
            web_url: String::new(),
            path: path.clone(),
            creator: String::new(),
        };
        let ext_json = serde_json::to_string(&ext).map_err(|e| Error::new(e.to_string()))?;
        let now = time::now_ms();
        let label = if path.is_empty() { project_id.to_string() } else { path };
        let (name, sep) = if kind == "mr" { ("MR", '!') } else { ("Issue", '#') };
        self.conn
            .execute(
                "INSERT INTO tasks (title, body, source, status, created_ms, updated_ms, untrusted, dedup_key, ext, held, assignee)
                 VALUES (?1, ?2, 'user', 'queued', ?3, ?3, 0, ?4, ?5, 1, ?6)",
                params![
                    format!("{name} {label}{sep}{iid}"),
                    note,
                    now,
                    format!("user:{kind}:{label}:{iid}:{now}"),
                    ext_json,
                    agent
                ],
            )
            .map_err(|e| self.db(e))?;
        let id = self.conn.last_insert_rowid();
        self.event(
            id,
            "user",
            &format!("add {kind} request for {}", agent.unwrap_or("auto rules")),
        )?;
        Ok(id)
    }

    /// 等待 daemon 補齊資訊的 MR、Issue 指定 ([`Store::add_item_request`])
    pub fn unresolved_item_requests(&self) -> Result<Vec<Task>> {
        Ok(self
            .list(false)?
            .into_iter()
            .filter(|t| t.held && t.is_unresolved_item())
            .collect())
    }

    /// daemon 取得 MR 的資訊後放行 (`ext` 為 oberon 回報、core 檢查過的；`title` 已清除控制字元)
    pub fn resolve_item_request(&self, id: i64, ext: &External, title: &str, untrusted: bool) -> Result<()> {
        if let Some(other) = self.open_external(&ext.kind, ext.project_id, ext.iid)?
            && other != id
        {
            self.close(
                id,
                "uran",
                &format!("task {other} is already open for this {}", item_name(&ext.kind)),
            )?;
            return Ok(());
        }
        let ext_json = serde_json::to_string(ext).map_err(|e| Error::new(e.to_string()))?;
        self.conn
            .execute(
                "UPDATE tasks SET ext = ?2, title = ?3, untrusted = ?4, held = 0, updated_ms = ?5
                 WHERE id = ?1 AND status = 'queued' AND held = 1",
                params![id, ext_json, title, untrusted, time::now_ms()],
            )
            .map_err(|e| self.db(e))?;
        self.event(id, "uran", &format!("{} request resolved", ext.kind))
    }

    /// 還沒有專案的任務 (Thread 的自訂任務) 綁上 clone 的專案 (`repo`)：claim 中、由 `agent` claim、還沒有 `ext` 時才綁。
    /// 回傳是否綁上
    pub fn bind_project(&self, id: i64, agent: &str, ext: &External) -> Result<bool> {
        let ext_json = serde_json::to_string(ext).map_err(|e| Error::new(e.to_string()))?;
        let n = self
            .conn
            .execute(
                "UPDATE tasks SET ext = ?3, updated_ms = ?4
                 WHERE id = ?1 AND status = 'claimed' AND claimed_by = ?2 AND ext IS NULL",
                params![id, agent, ext_json, time::now_ms()],
            )
            .map_err(|e| self.db(e))?;
        if n == 1 {
            self.event(id, agent, &format!("bind project {}", ext.project_id))?;
        }
        Ok(n == 1)
    }

    /// 持有者把 claim 中的任務轉給 `to` (`transfer_task`；使用者在 WebUI 轉移時 `from` 為目前的持有者)：
    /// 任務回到 queued 並指定給 `to`，由 `to` 的 session 或 Auto 接手 (claim)；`from` 的 Auto session 隨之停止。
    /// 要 claim 中才能執行的核准 ([`NEEDS_CLAIM`]) 同時失效：`from` 不再持有任務，核准了也不會執行
    /// Thread 的任務 (`source = thread`) 拒絕：它跟著 Thread 結束 ([`THREAD_TASK_TRANSFER`])
    pub fn transfer(&self, id: i64, from: &str, to: &str, actor: &str) -> Result<()> {
        if from == to {
            return Err(Error::new("the task is already yours"));
        }
        self.not_thread_task(id, THREAD_TASK_TRANSFER)?;
        let revoked = self.immediate(|| {
            let n = self
                .conn
                .execute(
                    "UPDATE tasks SET status = 'queued', claimed_by = NULL, held = 0, assignee = ?3, updated_ms = ?4
                     WHERE id = ?1 AND status = 'claimed' AND claimed_by = ?2 AND source != 'thread'",
                    params![id, from, to, time::now_ms()],
                )
                .map_err(|e| self.db(e))?;
            if n != 1 {
                return Err(Error::new(format!("task {id} is not claimed by {from}")));
            }
            self.event(id, actor, &format!("transfer {from} -> {to}"))?;
            if self.get(id)?.is_some_and(|t| t.source == "gitlab") {
                self.event(id, "uran", "notice queued")?;
            }
            self.revoke_rows(&format!("task_id = ?1 AND {NEEDS_CLAIM}"), &id)
        })?;
        self.revoked_event("uran", revoked)
    }

    /// Auto 的一次執行開始
    /// 編號取這個 Agent 執行中沒用到的最小正整數 (候選為 1 與每個執行中編號 + 1)，在同一個 INSERT 內算出
    pub fn auto_run_start(&self, agent: &str, task_id: i64, session: &str) -> Result<i64> {
        self.auto_run_start_by(agent, task_id, session, false)
    }

    /// [`Store::auto_run_start`]；`by_user`：使用者開始的 (WebUI 的立即開始)，不佔 Auto 的並行名額
    pub fn auto_run_start_by(&self, agent: &str, task_id: i64, session: &str, by_user: bool) -> Result<i64> {
        self.conn
            .execute(
                "INSERT INTO auto_runs (agent, task_id, session, started_ms, by_user, slot) VALUES (?1, ?2, ?3, ?4, ?5, (
                    SELECT MIN(c.n) FROM (
                        SELECT 1 AS n UNION ALL
                        SELECT slot + 1 FROM auto_runs WHERE agent = ?1 AND ended_ms IS NULL AND slot > 0
                    ) c
                    WHERE NOT EXISTS (
                        SELECT 1 FROM auto_runs o WHERE o.agent = ?1 AND o.ended_ms IS NULL AND o.slot = c.n
                    )
                ))",
                params![agent, task_id, session, time::now_ms(), by_user],
            )
            .map_err(|e| self.db(e))?;
        let id = self.conn.last_insert_rowid();
        self.event(task_id, "uran", &format!("auto start {agent}"))?;
        Ok(id)
    }

    /// 這次執行開始之後，任務又被 claim 過 (取消後重新排入、回答提問後再開始)，而且不是這個回合自己接回去的：
    /// 任務已屬於另一次執行。以事件的順序判斷 (`auto start` 之後的 `claim`)，daemon 重啟後結果相同
    pub fn run_superseded(&self, run: i64) -> Result<bool> {
        self.conn
            .query_row(
                "SELECT EXISTS (
                    SELECT 1 FROM auto_runs r JOIN events c ON c.task_id = r.task_id AND c.event = 'claim'
                    WHERE r.id = ?1
                      AND c.id > (SELECT MIN(s.id) FROM events s WHERE s.task_id = r.task_id AND s.actor = 'uran'
                                    AND s.event LIKE 'auto start %' AND s.ts_ms >= r.started_ms)
                      AND NOT EXISTS (SELECT 1 FROM events m WHERE m.task_id = r.task_id AND m.id > c.id
                                        AND m.actor = 'uran' AND m.event = ?2 || r.session))",
                params![run, CLAIMED_IN_RUN],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))
    }

    /// Auto 的一次執行結束：任務的結果 (done、failed 與原因)
    pub fn auto_run_end(&self, run: i64, result: &str) -> Result<()> {
        self.conn
            .execute(
                "UPDATE auto_runs SET ended_ms = ?2, result = ?3 WHERE id = ?1 AND ended_ms IS NULL",
                params![run, time::now_ms(), clean_preview(result, 1000)],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// Agent 執行中的任務回合數 (`agents.<名稱>.parallel` 的名額；使用者開始的與批次分派開始的都算)
    pub fn runs_open(&self, agent: &str) -> Result<usize> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM auto_runs WHERE agent = ?1 AND ended_ms IS NULL",
                [agent],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n as usize)
            .map_err(|e| self.db(e))
    }

    /// 批次分派：任務排進 Agent 的佇列 (同一個任務只排一次)
    pub fn dispatch_add(&self, task: i64, agent: &str, actor: &str) -> Result<()> {
        self.conn
            .execute(
                "INSERT OR IGNORE INTO task_dispatch (task_id, agent, actor, created_ms) VALUES (?1, ?2, ?3, ?4)",
                params![task, agent, actor, time::now_ms()],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 批次分派的佇列：(任務, Agent, 分派的使用者)，先排的在前
    pub fn dispatch_list(&self) -> Result<Vec<(i64, String, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT task_id, agent, actor FROM task_dispatch ORDER BY id LIMIT 1000")
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// 批次分派：離開佇列 (開始或放棄)
    pub fn dispatch_remove(&self, task: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM task_dispatch WHERE task_id = ?1", [task])
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 最近結束 (`done`、`failed`、`cancelled`) 的任務與結束時間 (`updated_ms`，epoch 毫秒)，新的在前
    pub fn ended_tasks(&self, limit: usize) -> Result<Vec<Ended>> {
        let limit = i64::try_from(limit.min(1000)).unwrap_or(1000);
        let cols: Vec<String> = Self::COLUMNS.split(", ").map(|c| format!("tasks.{c}")).collect();
        // 一次查詢：任務、最後一次的 Auto 執行、有沒有對話
        self.query_extra(
            &format!(
                "SELECT {}, r.id, r.agent, r.task_id, r.session, r.slot, r.started_ms, r.ended_ms, r.result, r.by_user,
                        EXISTS (SELECT 1 FROM chats c WHERE c.task_id = tasks.id)
                 FROM tasks LEFT JOIN auto_runs r ON r.id = (SELECT MAX(id) FROM auto_runs WHERE task_id = tasks.id)
                 WHERE tasks.status IN ('done','failed','cancelled') ORDER BY tasks.updated_ms DESC, tasks.id DESC LIMIT ?1",
                cols.join(", ")
            ),
            &[&limit],
            |r| {
                // COLUMNS 之後的欄位
                let n = Self::COLUMNS.split(", ").count();
                let run = match r.get::<_, Option<i64>>(n)? {
                    None => None,
                    Some(run_id) => Some(AutoRun {
                        run_id,
                        agent: r.get(n + 1)?,
                        task_id: r.get(n + 2)?,
                        session: r.get(n + 3)?,
                        slot: r.get(n + 4)?,
                        started_ms: r.get(n + 5)?,
                        ended_ms: r.get(n + 6)?,
                        result: r.get(n + 7)?,
                        by_user: r.get::<_, i64>(n + 8)? != 0,
                    }),
                };
                Ok((r.get::<_, i64>(7)?, run, r.get::<_, bool>(n + 9)?))
            },
        )
        .map(|v| {
            v.into_iter()
                .map(|(task, (ended_ms, last_run, has_chat))| Ended {
                    task,
                    ended_ms,
                    last_run,
                    has_chat,
                })
                .collect()
        })
    }

    /// `since_ms` 之後以 `done`、`failed` 結束的任務數
    pub fn ended_counts(&self, since_ms: i64) -> Result<(u64, u64)> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FILTER (WHERE status = 'done'), COUNT(*) FILTER (WHERE status = 'failed')
                 FROM tasks WHERE status IN ('done','failed') AND updated_ms >= ?1",
                [since_ms],
                |r| Ok((r.get::<_, i64>(0)?.max(0) as u64, r.get::<_, i64>(1)?.max(0) as u64)),
            )
            .map_err(|e| self.db(e))
    }

    /// Auto 的執行紀錄 (新的在前)；`open` 時只有還沒結束的
    pub fn auto_runs(&self, open: bool, limit: usize) -> Result<Vec<AutoRun>> {
        let filter = if open { "WHERE ended_ms IS NULL" } else { "" };
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT id, agent, task_id, session, slot, started_ms, ended_ms, result, by_user FROM auto_runs {filter}
                 ORDER BY id DESC LIMIT {}",
                limit.min(1000)
            ))
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(AutoRun {
                    run_id: r.get(0)?,
                    agent: r.get(1)?,
                    task_id: r.get(2)?,
                    session: r.get(3)?,
                    slot: r.get(4)?,
                    started_ms: r.get(5)?,
                    ended_ms: r.get(6)?,
                    result: r.get(7)?,
                    by_user: r.get::<_, i64>(8)? != 0,
                })
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// `claude -p` 回合結束時的金額 (`result` 的 `modelUsage`；core 自己解析，不經 hook)。kind `cost`，token 為 0
    pub fn usage_cost(&self, agent: &str, session: &str, model: Option<&str>, cost_usd: f64) -> Result<()> {
        if !cost_usd.is_finite() || !(0.0..=MAX_TURN_COST).contains(&cost_usd) {
            return Err(Error::new("invalid cost"));
        }
        self.conn
            .execute(
                "INSERT INTO usage (ts_ms, agent, session, kind, model, input_tokens, output_tokens, cache_read_tokens,
                    cache_creation_tokens, cost_usd) VALUES (?1, ?2, ?3, 'cost', ?4, 0, 0, 0, 0, ?5)",
                params![time::now_ms(), agent, session, model, cost_usd],
            )
            .map_err(|e| self.db(e))?;
        Ok(())
    }

    /// hook 回報的一筆用量 (格式已由 miranda 與 [`UsageEvent::check`] 檢查)。每個 agent 每分鐘最多
    /// [`MAX_USAGE_PER_MINUTE`] 筆，超過的丟棄 (回傳 `false`)；順便刪除超過 [`USAGE_DAYS`] 天的紀錄
    pub fn usage_add(&self, agent: &str, session: &str, ev: &UsageEvent) -> Result<bool> {
        ev.check()?;
        let now = time::now_ms();
        self.immediate(|| {
            let recent: i64 = self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM usage WHERE agent = ?1 AND ts_ms > ?2 AND kind != 'cost'",
                    params![agent, now - 60_000],
                    |r| r.get(0),
                )
                .map_err(|e| self.db(e))?;
            if recent as usize >= MAX_USAGE_PER_MINUTE {
                return Ok(false);
            }
            self.conn
                .execute("DELETE FROM usage WHERE ts_ms < ?1", [now - USAGE_DAYS * time::DAY_MS])
                .map_err(|e| self.db(e))?;
            self.conn
                .execute(
                    "INSERT INTO usage (ts_ms, agent, session, kind, tool, skill, model, input_tokens, output_tokens,
                        cache_read_tokens, cache_creation_tokens, cache_creation_1h_tokens, claude_session)
                        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                    params![
                        now,
                        agent,
                        session,
                        ev.kind,
                        ev.tool,
                        ev.skill,
                        ev.model,
                        ev.input_tokens as i64,
                        ev.output_tokens as i64,
                        ev.cache_read_tokens as i64,
                        ev.cache_creation_tokens as i64,
                        ev.cache_creation_1h_tokens as i64,
                        ev.claude_session
                    ],
                )
                .map_err(|e| self.db(e))?;
            Ok(true)
        })
    }

    /// `agent` (?1) 自 `since_ms` (?2) 起各 model 的 token 與金額 (`filter` 為附加條件)。金額由 token × 單價
    /// 計算 ([`crate::pricing`])，不加總 `result` 的 `costUSD` (`--resume` 時是累計值)；model 不認得的金額為 0
    fn tokens_by_model(&self, filter: &str, args: &[&dyn rusqlite::ToSql]) -> Result<Vec<TokenUsage>> {
        let mut q = self
            .conn
            .prepare(&format!(
                "SELECT COALESCE(model, ''), SUM(input_tokens), SUM(output_tokens), SUM(cache_read_tokens),
                        SUM(cache_creation_tokens), SUM(cache_creation_1h_tokens), COUNT(*)
                 FROM usage WHERE agent = ?1 AND ts_ms >= ?2 AND kind = 'turn' {filter}
                 GROUP BY COALESCE(model, '') ORDER BY 2 DESC LIMIT 20"
            ))
            .map_err(|e| self.db(e))?;
        let n = |v: i64| v.max(0) as u64;
        q.query_map(args, |r| {
            let model: String = r.get(0)?;
            let t = crate::pricing::Tokens {
                input: n(r.get(1)?),
                output: n(r.get(2)?),
                cache_read: n(r.get(3)?),
                cache_creation: n(r.get(4)?),
                cache_creation_1h: n(r.get(5)?),
            };
            Ok(TokenUsage {
                cost_usd: crate::pricing::cost(&model, &t).unwrap_or(0.0),
                model,
                input: t.input,
                output: t.output,
                cache_read: t.cache_read,
                cache_creation: t.cache_creation,
                turns: n(r.get(6)?),
            })
        })
        .map_err(|e| self.db(e))?
        .collect::<std::result::Result<_, _>>()
        .map_err(|e| self.db(e))
    }

    /// `agent` 的 `session` 自 `since_ms` 起的用量 (session 為空時沒有歸屬，回 `None`)
    pub fn session_usage(&self, agent: &str, session: &str, since_ms: i64) -> Result<Option<SessionUsage>> {
        if session.is_empty() {
            return Ok(None);
        }
        let n = |v: Option<i64>| v.unwrap_or(0).max(0) as u64;
        let (count, tools, failures, input, output, cache_read, cache_creation, _) = self
            .conn
            .query_row(
                "SELECT COUNT(*), SUM(kind IN ('tool', 'tool_failure')), SUM(kind = 'tool_failure'), SUM(input_tokens),
                        SUM(output_tokens), SUM(cache_read_tokens), SUM(cache_creation_tokens), 0.0
                 FROM usage WHERE agent = ?1 AND session = ?2 AND ts_ms >= ?3",
                params![agent, session, since_ms],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, Option<i64>>(1)?,
                        r.get::<_, Option<i64>>(2)?,
                        r.get::<_, Option<i64>>(3)?,
                        r.get::<_, Option<i64>>(4)?,
                        r.get::<_, Option<i64>>(5)?,
                        r.get::<_, Option<i64>>(6)?,
                        r.get::<_, Option<f64>>(7)?,
                    ))
                },
            )
            .map_err(|e| self.db(e))?;
        if count == 0 {
            return Ok(None);
        }
        let last_tool = self
            .conn
            .query_row(
                "SELECT tool, ts_ms FROM usage WHERE agent = ?1 AND session = ?2 AND ts_ms >= ?3 AND tool IS NOT NULL
                 ORDER BY id DESC LIMIT 1",
                params![agent, session, since_ms],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()
            .map_err(|e| self.db(e))?;
        Ok(Some(SessionUsage {
            tools: n(tools),
            failures: n(failures),
            input_tokens: n(input),
            output_tokens: n(output),
            cache_read_tokens: n(cache_read),
            cache_creation_tokens: n(cache_creation),
            cost_usd: self
                .tokens_by_model("AND session = ?3", params![agent, since_ms, session])?
                .iter()
                .map(|t| t.cost_usd)
                .sum(),
            last_tool,
        }))
    }

    /// `agent` 自 `since_ms` 起的用量：tool (次數、失敗)、skill、各 model 的 token、最後一筆的時間
    pub fn usage_summary(&self, agent: &str, since_ms: i64) -> Result<UsageSummary> {
        let mut out = UsageSummary::default();
        let mut q = self
            .conn
            .prepare(
                "SELECT tool, COUNT(*), SUM(kind = 'tool_failure') FROM usage
                 WHERE agent = ?1 AND ts_ms >= ?2 AND tool IS NOT NULL
                 GROUP BY tool ORDER BY COUNT(*) DESC, tool LIMIT 50",
            )
            .map_err(|e| self.db(e))?;
        out.tools = q
            .query_map(params![agent, since_ms], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|e| self.db(e))?
            .collect::<std::result::Result<_, _>>()
            .map_err(|e| self.db(e))?;
        let mut q = self
            .conn
            .prepare(
                "SELECT skill, COUNT(*) FROM usage WHERE agent = ?1 AND ts_ms >= ?2 AND skill IS NOT NULL
                 GROUP BY skill ORDER BY COUNT(*) DESC, skill LIMIT 50",
            )
            .map_err(|e| self.db(e))?;
        out.skills = q
            .query_map(params![agent, since_ms], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| self.db(e))?
            .collect::<std::result::Result<_, _>>()
            .map_err(|e| self.db(e))?;
        out.tokens = self.tokens_by_model("", params![agent, since_ms])?;
        out.last_ms = self
            .conn
            .query_row("SELECT MAX(ts_ms) FROM usage WHERE agent = ?1", [agent], |r| r.get(0))
            .map_err(|e| self.db(e))?;
        Ok(out)
    }

    /// 使用一次核准：必須已核准、未過期，且任務、agent、操作、內容 hash 都相同。
    pub fn consume(&self, id: i64, task_id: i64, agent: &str, action: &str, hash: &str) -> Result<()> {
        self.expire()?;
        self.consume_row(id, task_id, agent, action, hash)?;
        self.event(task_id, agent, &format!("approval_used {id}"))
    }

    fn consume_row(&self, id: i64, task_id: i64, agent: &str, action: &str, hash: &str) -> Result<()> {
        let n = self
            .conn
            .execute(
                &format!(
                    "UPDATE approvals SET status = 'used' WHERE id = ?1 AND status = 'approved' AND task_id = ?2
                     AND agent = ?3 AND action = ?4 AND payload_hash = ?5 AND {LIVE_APPROVAL_TASK}"
                ),
                params![id, task_id, agent, action, hash],
            )
            .map_err(|e| self.db(e))?;
        if n != 1 {
            return Err(Error::new(format!(
                "approval {id} is not approved for this exact request (check uran approval list, or request again)"
            )));
        }
        Ok(())
    }
}

/// agent 的提問與使用者的回答 ([`Store::ask`])
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Question {
    pub id: i64,
    pub task_id: i64,
    pub agent: String,
    pub question: String,
    pub answer: Option<String>,
    pub asked: String,
    pub answered: Option<String>,
    pub answered_by: Option<String>,
}

/// 錯誤訊息用的類型名稱
/// Agent 的核准 (它請求的，或轉移給它的；名稱不分大小寫) 的條件，參數為 `?1`
fn agent_approvals() -> String {
    format!(
        "lower(agent) = lower(?1) OR (action = '{}' AND lower(detail) = lower(?1))",
        crate::commands::daemon::TRANSFER_ACTION
    )
}

fn item_name(kind: &str) -> &'static str {
    if kind == "mr" { "merge request" } else { "issue" }
}

/// 問題與回答的字元數上限
pub const MAX_QUESTION: usize = 4000;

/// Thread 的任務不能轉移 (`transfer_task`、WebUI 的轉移)：它跟著 Thread，Thread 封存時結束
pub const THREAD_TASK_TRANSFER: &str =
    "belongs to a thread and stays with it (it ends when the thread is archived), so it cannot be transferred";
/// Thread 的任務不能 `ask_human`：要問你時以 `report` 回報 `blocked` 給主對話
pub const THREAD_TASK_ASK: &str = "belongs to a thread and stays with it, so ask_human cannot be used; \
     to ask the user, report blocked to the coordinator chat";

#[cfg(test)]
mod tests {

    /// 接手的對話或 session：只看最近一次 claim；任務回合中另外接手的記 session；同一個不重複記
    #[test]
    fn claimant_follows_the_latest_claim() {
        let (_d, s) = store();
        let id = s.add("t", "", "user").unwrap();
        assert_eq!(s.claimant(id).unwrap(), None);
        s.claim_in(id, "dev", None, "s1", Some("c1")).unwrap();
        assert_eq!(s.claimant(id).unwrap(), Some(Claimant::Chat("c1".into())));
        let n = s.last_event_id().unwrap();
        s.note_claimant(id, "s2", Some("c1")).unwrap();
        assert_eq!(s.last_event_id().unwrap(), n);
        s.cancel(id).unwrap();
        s.requeue(id, "web").unwrap();
        // 沒帶 session 的 claim：不沿用上一次的
        s.claim(id, "dev").unwrap();
        assert_eq!(s.claimant(id).unwrap(), None);
        let main = s.add("t", "", "user").unwrap();
        s.claim(main, "dev").unwrap();
        s.auto_run_start("dev", main, "s3").unwrap();
        let extra = s.add("t", "", "user").unwrap();
        s.claim_in(extra, "dev", None, "s3", Some("c3")).unwrap();
        assert_eq!(s.claimant(extra).unwrap(), Some(Claimant::Session("s3".into())));
    }

    #[test]
    fn concurrent_first_open_does_not_fail() {
        // daemon 與 `uran task` 同時第一次開啟：建檔的競態不可讓其中一方失敗
        for _ in 0..20 {
            let tmp = tempfile::tempdir().unwrap();
            let db = tmp.path().join("tasks.db");
            let handles: Vec<_> = (0..4)
                .map(|_| {
                    let db = db.clone();
                    std::thread::spawn(move || Store::open_at(&db, None).map(drop))
                })
                .collect();
            for h in handles {
                h.join().unwrap().unwrap();
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_database_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("tasks.db");
        std::os::unix::fs::symlink(tmp.path().join("elsewhere"), &db).unwrap();
        assert!(Store::open_at(&db, None).is_err());
        assert!(!tmp.path().join("elsewhere").exists(), "the link target is not created");
    }

    /// 檢查 (不存在) 與建立之間被放入 symlink 或別人的檔案：`create_new` 失敗後的檢查必須拒絕
    #[cfg(unix)]
    #[test]
    fn symlink_planted_during_the_creation_race_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("tasks.db");
        std::os::unix::fs::symlink(tmp.path().join("elsewhere"), &db).unwrap();
        assert!(create_private(&db).is_err(), "symlink");
        assert!(!tmp.path().join("elsewhere").exists());
        let loose = tmp.path().join("loose.db");
        std::fs::write(&loose, b"").unwrap();
        std::fs::set_permissions(&loose, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(create_private(&loose).is_err(), "readable by others");
        let ok = tmp.path().join("ok.db");
        create_private(&ok).unwrap();
        create_private(&ok).unwrap();
        assert_eq!(std::fs::metadata(&ok).unwrap().permissions().mode() & 0o777, 0o600);
    }

    use super::*;

    /// 累積的資料很多時常用的查詢仍用 index，不掃整張表
    #[test]
    fn hot_queries_use_indexes() {
        let (_t, s) = store();
        let plan = |sql: &str| -> String {
            let mut st = s.conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let n = st.parameter_count();
            let rows = st
                .query_map(rusqlite::params_from_iter(vec!["1"; n]), |r| r.get::<_, String>(3))
                .unwrap();
            rows.map(|r| r.unwrap()).collect::<Vec<_>>().join("\n")
        };
        for (sql, index) in [
            (DRAFTS_SQL, "events_event"),
            (BRANCH_HEAD_SQL, "events_event"),
            (ITEM_CHAIN_SQL, "tasks_dedup"),
            (EVENTS_SINCE_SQL, "events_ts"),
        ] {
            let p = plan(sql);
            assert!(p.contains(index) && !p.contains("SCAN"), "{sql}: {p}");
        }
    }

    #[test]
    fn prefix_bounds_cover_exactly_the_prefix() {
        assert_eq!(prefix_bounds("draft gone "), ["draft gone ", "draft gone!"]);
        assert_eq!(prefix_bounds("gitlab:7:mr:3:"), ["gitlab:7:mr:3:", "gitlab:7:mr:3;"]);
        let (_t, s) = store();
        let id = s.add("t", "", "user").unwrap();
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        s.event(id, "main", &format!("branch_head feat @7 {a}")).unwrap();
        s.event(id, "main", &format!("branch_head feat @77 {b}")).unwrap();
        s.event(id, "main", &format!("branch_head feat2 @7 {b}")).unwrap();
        assert_eq!(s.branch_head(7, "feat").unwrap(), Some(a));
        s.event(id, "main", &format!("branch_head feat @7 {b}")).unwrap();
        assert_eq!(s.branch_head(7, "feat").unwrap(), Some(b), "the latest one");
    }

    /// 送過的通知不留在待送清單 (每 30 秒查詢的量不隨歷史增加)；別人寫的同名事件不算
    #[test]
    fn sent_notices_leave_the_pending_list() {
        let (_t, s) = store();
        let (id, _) = s.add_external("MR !3", "", "gitlab", "k", &ext(3), false).unwrap();
        let rows = || -> i64 {
            s.conn
                .query_row("SELECT COUNT(*) FROM pending_notices", [], |r| r.get(0))
                .unwrap()
        };
        let pending = || {
            let list = s.pending_notices().unwrap();
            list.into_iter().map(|(_, st, n)| (st, n)).collect::<Vec<_>>()
        };
        s.event(id, "main", "notice working").unwrap();
        assert_eq!((rows(), pending()), (0, vec![]));
        s.event(id, "uran", "notice working").unwrap();
        s.event(id, "uran", "notice reviewing").unwrap();
        s.event(id, "uran", "notify failed working").unwrap();
        s.event(id, "main", "notified working").unwrap();
        assert_eq!(pending(), [("working".to_string(), 1), ("reviewing".to_string(), 0)]);
        s.event(id, "uran", "notified working").unwrap();
        assert_eq!((rows(), pending()), (1, vec![("reviewing".to_string(), 0)]));
        // 之後同狀態的通知重新計算失敗次數
        s.event(id, "uran", "notice working").unwrap();
        assert_eq!(pending(), [("reviewing".to_string(), 0), ("working".to_string(), 0)]);
        s.event(id, "uran", "notified reviewing").unwrap();
        s.event(id, "uran", "notified working").unwrap();
        assert_eq!(rows(), 0);
    }

    /// 讀核准清單不等其他寫入者：沒有過期或要刪除的就不寫
    #[test]
    fn reading_approvals_does_not_need_the_write_lock() {
        let (t, s) = store();
        let id = s.request_approval(0, "main", "comment", "c", "x", "").unwrap();
        let path: String = s.conn.path().unwrap().into();
        // macOS 的暫存目錄 /var 是 /private/var 的 symlink，SQLite 回報的是實際路徑
        assert!(Path::new(&path).starts_with(t.path().canonicalize().unwrap()));
        let other = Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        s.conn.busy_timeout(std::time::Duration::ZERO).unwrap();
        assert_eq!(s.approvals(false).unwrap().len(), 1);
        other.execute_batch("ROLLBACK").unwrap();
        // 有過期的仍會標記
        s.conn.execute("UPDATE approvals SET expires_ms = 1", []).unwrap();
        assert!(s.approvals(false).unwrap().is_empty());
        assert_eq!(status(&s, id), "expired");
    }

    /// draft note 的追蹤：建立後追蹤到刪除或對齊為不存在；同一個 id 以最後的建立為準；格式不對的事件不算
    #[test]
    fn drafts_are_tracked_from_task_events() {
        let (_t, s) = store();
        let a = s.add("a", "", "user").unwrap();
        let b = s.add("b", "", "user").unwrap();
        s.event(a, "main", &draft_created("comment", 11)).unwrap();
        s.event(a, "main", &draft_created("review request_changes", 12))
            .unwrap();
        s.event(b, "main", &draft_created("comment", 13)).unwrap();
        // 不是建立的事件 (舊格式、前導 0、負數、多餘的字)
        for e in [
            "comment (draft)",
            "comment (draft 014)",
            "comment (draft -15)",
            "comment (draft 16) x",
            "comment (draft 1e3)",
        ] {
            s.event(b, "main", e).unwrap();
        }
        let ids = |s: &Store| {
            s.open_drafts()
                .unwrap()
                .iter()
                .map(|d| (d.task_id, d.draft_id))
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&s), [(a, 11), (a, 12), (b, 13)]);
        assert_eq!(s.draft_owner(12).unwrap(), Some(a));
        assert_eq!(s.draft_owner(13).unwrap(), Some(b));
        assert_eq!(s.draft_owner(14).unwrap(), None);
        // 寫入者不對的同名事件不算 (agent 不能藉事件文字隱藏 draft)
        s.event(b, "main", "draft deleted 11").unwrap();
        s.event(b, "main", "draft gone 12").unwrap();
        s.event(b, "web:alice", "draft gone 12").unwrap();
        s.event(b, "uran", "draft deleted 12").unwrap();
        s.event(b, "Web:alice", "draft deleted 12").unwrap();
        assert_eq!(ids(&s), [(a, 11), (a, 12), (b, 13)]);
        // 別的任務的面板刪除或對齊也算 (以 draft id 為準)
        s.event(b, "web:alice", "draft deleted 11").unwrap();
        s.event(b, "uran", "draft gone 13").unwrap();
        s.event(b, "uran", "draft gone 012").unwrap();
        assert_eq!(ids(&s), [(a, 12)]);
    }

    fn store() -> (tempfile::TempDir, Store) {
        let tmp = tempfile::tempdir().unwrap();
        let s = Store::open_at(&tmp.path().join("tasks.db"), None).unwrap();
        (tmp, s)
    }

    /// WebUI 的清單：最新的 N 筆 (新的在前)；篩選標題時先篩再取 N 筆 (舊的任務也找得到)
    #[test]
    fn recent_takes_the_newest_after_filtering() {
        let (_t, s) = store();
        for i in 1..=10 {
            s.add(&format!("{} {i}", if i % 2 == 0 { "MR" } else { "整理" }), "", "user")
                .unwrap();
        }
        s.cancel(9).unwrap();
        let ids = |v: Vec<Task>| v.into_iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(ids(s.recent(true, 3, None, None).unwrap()), [10, 9, 8]);
        assert_eq!(ids(s.recent(false, 3, None, None).unwrap()), [10, 8, 7]);
        assert_eq!(ids(s.recent(true, 100, None, None).unwrap()).len(), 10);
        let mr = |t: &str| t.starts_with("MR");
        assert_eq!(ids(s.recent(true, 2, Some(&mr), None).unwrap()), [10, 8]);
        assert_eq!(ids(s.recent(true, 100, Some(&mr), None).unwrap()), [10, 8, 6, 4, 2]);
        let old = |t: &str| t == "整理 1";
        assert_eq!(ids(s.recent(true, 1, Some(&old), None).unwrap()), [1]);
        let odd = |t: &str| t.starts_with("整理");
        assert_eq!(ids(s.recent(false, 100, Some(&odd), None).unwrap()), [7, 5, 3, 1]);
        assert!(s.recent(true, 5, Some(&|_: &str| false), None).unwrap().is_empty());
        // 內容完整 (與 get 相同)
        let got = s.recent(true, 1, Some(&old), None).unwrap().remove(0);
        assert_eq!(Some(got), s.get(1).unwrap());

        // Agent：處理它的，或還沒有人處理、指派給它的；與標題、狀態一起篩選，舊的也找得到
        let a = s.add_for("MR a", "", "user", Some("dev")).unwrap();
        s.add_for("整理 b", "", "user", Some("other")).unwrap();
        s.claim(1, "dev").unwrap();
        assert_eq!(ids(s.recent(true, 5, None, Some("dev")).unwrap()), [a, 1]);
        assert_eq!(ids(s.recent(true, 1, Some(&odd), Some("dev")).unwrap()), [1]);
        s.cancel(a).unwrap();
        assert_eq!(ids(s.recent(false, 5, None, Some("dev")).unwrap()), [1]);
        assert!(s.recent(true, 5, None, Some("de")).unwrap().is_empty());
    }

    /// 平行數的名額：還在執行的任務回合都算 (使用者開始的也算)；結束的與其他 Agent 的不算
    #[test]
    fn runs_open_counts_unfinished_runs_of_the_agent() {
        let (_t, s) = store();
        let id = s.add("t", "", "user").unwrap();
        let a = s.auto_run_start("dev", id, "a").unwrap();
        s.auto_run_start_by("dev", id, "u", true).unwrap();
        s.auto_run_start("rev", id, "r").unwrap();
        assert_eq!(s.runs_open("dev").unwrap(), 2);
        s.auto_run_end(a, "done").unwrap();
        assert_eq!(s.runs_open("dev").unwrap(), 1);
        assert_eq!(s.runs_open("rev").unwrap(), 1);
        assert_eq!(s.runs_open("none").unwrap(), 0);
    }

    /// 批次分派的佇列：先排的在前，同一個任務只排一次，移除後不再列出
    #[test]
    fn dispatch_queue_keeps_order_and_dedups() {
        let (_t, s) = store();
        s.dispatch_add(3, "dev", "web:u").unwrap();
        s.dispatch_add(1, "dev", "web:u").unwrap();
        s.dispatch_add(3, "rev", "web:x").unwrap();
        let ids: Vec<i64> = s.dispatch_list().unwrap().iter().map(|r| r.0).collect();
        assert_eq!(ids, [3, 1]);
        assert_eq!(s.dispatch_list().unwrap()[0].1, "dev", "the first entry stays");
        s.dispatch_remove(3).unwrap();
        assert_eq!(
            s.dispatch_list().unwrap(),
            [(1, "dev".to_string(), "web:u".to_string())]
        );
    }

    #[test]
    fn auto_run_slots_take_the_lowest_free_number() {
        let (_t, s) = store();
        let id = s.add("t", "", "cli").unwrap();
        let slot = |run: i64| {
            s.auto_runs(false, 1000)
                .unwrap()
                .into_iter()
                .find(|r| r.run_id == run)
                .unwrap()
                .slot
        };
        let a = s.auto_run_start("dev", id, "a").unwrap();
        let b = s.auto_run_start("dev", id, "b").unwrap();
        let c = s.auto_run_start("dev", id, "c").unwrap();
        let r = s.auto_run_start("rev", id, "r").unwrap();
        assert_eq!([slot(a), slot(b), slot(c), slot(r)], [1, 2, 3, 1]);
        // 2 結束：3 不變，新的拿 2
        s.auto_run_end(b, "done: x").unwrap();
        let d = s.auto_run_start("dev", id, "d").unwrap();
        assert_eq!([slot(a), slot(c), slot(d)], [1, 3, 2]);
        // 1 結束：新的拿 1；全部結束後從 1 開始
        s.auto_run_end(a, "failed: x").unwrap();
        let e = s.auto_run_start("dev", id, "e").unwrap();
        assert_eq!(slot(e), 1);
        for run in [c, d, e] {
            s.auto_run_end(run, "done").unwrap();
        }
        // 遷移前的紀錄 (slot 0) 執行中也不佔編號
        s.conn
            .execute(
                "INSERT INTO auto_runs (agent, task_id, session, started_ms) VALUES ('dev', ?1, 'old', 1)",
                [id],
            )
            .unwrap();
        let f = s.auto_run_start("dev", id, "f").unwrap();
        assert_eq!(slot(f), 1);
    }

    /// 一個 session 的用量：只算同一個 agent 與 session，空的 session 與沒有紀錄回 None
    #[test]
    fn session_usage_counts_one_session() {
        let (_t, s) = store();
        let sid = "0123456789abcdef";
        let tool = |t: &str, kind: &str| UsageEvent {
            kind: kind.into(),
            tool: Some(t.into()),
            ..Default::default()
        };
        let turn = UsageEvent {
            kind: "turn".into(),
            input_tokens: 100,
            output_tokens: 20,
            ..Default::default()
        };
        assert_eq!(s.session_usage("main", sid, 0).unwrap(), None);
        s.usage_add("main", sid, &tool("Read", "tool")).unwrap();
        s.usage_add("main", sid, &tool("Bash", "tool_failure")).unwrap();
        s.usage_add("main", sid, &turn).unwrap();
        s.usage_add("main", sid, &turn).unwrap();
        // 其他 session 與其他 agent 不算
        s.usage_add("main", "fedcba9876543210", &tool("Edit", "tool")).unwrap();
        s.usage_add("other", sid, &tool("Edit", "tool")).unwrap();
        let u = s.session_usage("main", sid, 0).unwrap().unwrap();
        assert_eq!((u.tools, u.failures, u.input_tokens, u.output_tokens), (2, 1, 200, 40));
        assert_eq!(u.last_tool.map(|(t, _)| t).as_deref(), Some("Bash"));
        assert_eq!(s.session_usage("main", "", 0).unwrap(), None);
        // 開始之後才算
        assert_eq!(s.session_usage("main", sid, time::now_ms() + 60_000).unwrap(), None);
    }

    /// hook 的用量：彙整 tool (含失敗)、skill、各 model 的 token；格式不對拒絕；每分鐘上限外丟棄
    #[test]
    fn usage_is_summarized_and_bounded() {
        let (_t, s) = store();
        let ev = |kind: &str, tool: Option<&str>, skill: Option<&str>| UsageEvent {
            kind: kind.into(),
            tool: tool.map(Into::into),
            skill: skill.map(Into::into),
            ..Default::default()
        };
        assert!(s.usage_add("main", "", &ev("tool", Some("Bash"), None)).unwrap());
        assert!(s.usage_add("main", "", &ev("tool", Some("Bash"), None)).unwrap());
        assert!(
            s.usage_add("main", "", &ev("tool_failure", Some("Bash"), None))
                .unwrap()
        );
        assert!(
            s.usage_add("main", "", &ev("tool", Some("Skill"), Some("pdf")))
                .unwrap()
        );
        assert!(s.usage_add("main", "", &ev("skill", None, Some("pdf"))).unwrap());
        let turn = UsageEvent {
            kind: "turn".into(),
            model: Some("claude-sonnet-5-5".into()),
            input_tokens: 100,
            output_tokens: 20,
            cache_read_tokens: 5,
            cache_creation_tokens: 1,
            cache_creation_1h_tokens: 1,
            ..Default::default()
        };
        assert!(s.usage_add("main", "0123456789abcdef", &turn).unwrap());
        assert!(s.usage_add("main", "0123456789abcdef", &turn).unwrap());
        assert!(s.usage_add("other", "", &ev("tool", Some("Read"), None)).unwrap());
        // result 的金額 (--resume 時是累計值) 只記錄，不算進金額、回合與 tool
        s.usage_cost("main", "0123456789abcdef", Some("claude-sonnet-5-5"), 0.25)
            .unwrap();
        s.usage_cost("main", "0123456789abcdef", Some("claude-sonnet-5-5"), 0.125)
            .unwrap();
        for bad in [-0.01, f64::NAN, f64::INFINITY, MAX_TURN_COST + 1.0] {
            assert!(s.usage_cost("main", "0123456789abcdef", None, bad).is_err(), "{bad}");
        }
        // 金額 = token × 單價 (sonnet-5-5：input 2、output 10、read 0.1、1h write 4 USD / 百萬)：
        // 200×2 + 40×10 + 10×0.1 + 2×4 = 809 微美元
        let usd = 809e-6;
        let su = s.session_usage("main", "0123456789abcdef", 0).unwrap().unwrap();
        assert_eq!((su.cache_read_tokens, su.cache_creation_tokens), (10, 2));
        assert!((su.cost_usd - usd).abs() < 1e-12, "{}", su.cost_usd);
        assert_eq!(micro_usd(0.375), 375_000);
        let u = s.usage_summary("main", 0).unwrap();
        assert_eq!(u.tools, [("Bash".to_string(), 3, 1), ("Skill".to_string(), 1, 0)]);
        assert_eq!(u.skills, [("pdf".to_string(), 2)]);
        assert_eq!(u.tokens.len(), 1);
        assert!((u.tokens[0].cost_usd - usd).abs() < 1e-12);
        assert_eq!(
            u.tokens[0],
            TokenUsage {
                model: "claude-sonnet-5-5".into(),
                input: 200,
                output: 40,
                cache_read: 10,
                cache_creation: 2,
                turns: 2,
                cost_usd: u.tokens[0].cost_usd,
            }
        );
        assert!(u.last_ms.is_some());
        assert!(s.usage_summary("main", i64::MAX).unwrap().tools.is_empty());
        for bad in [
            ev("tool", None, None),
            ev("skill", None, None),
            ev("skill", None, Some("a b")),
            ev("skill", Some("Skill"), Some("pdf")),
            ev("turn", Some("Bash"), None),
            ev("other", Some("Bash"), None),
            ev("tool", Some("Ba sh"), None),
            ev("tool", Some("x"), Some("a\u{202e}b")),
            // 1 小時的 cache write 不可多於總數
            UsageEvent {
                cache_creation_1h_tokens: 2,
                ..turn.clone()
            },
        ] {
            assert!(s.usage_add("main", "", &bad).is_err(), "{bad:?}");
        }
        for _ in 0..MAX_USAGE_PER_MINUTE {
            s.usage_add("flood", "", &ev("tool", Some("Bash"), None)).unwrap();
        }
        assert!(!s.usage_add("flood", "", &ev("tool", Some("Bash"), None)).unwrap());
    }

    #[test]
    fn lifecycle() {
        let (_t, s) = store();
        let id = s.add("  review MR !3  ", "please look", "user").unwrap();
        let t = s.get(id).unwrap().unwrap();
        assert_eq!(
            (t.title.as_str(), t.status, t.claimed_by.as_deref()),
            ("review MR !3", Status::Queued, None)
        );
        let t = s.claim(id, "main").unwrap();
        assert_eq!(
            (t.status, t.claimed_by.as_deref(), t.body.as_str()),
            (Status::Claimed, Some("main"), "please look")
        );
        s.complete(id, "main", Status::Done, "LGTM").unwrap();
        let t = s.get(id).unwrap().unwrap();
        assert_eq!((t.status, t.result.as_deref()), (Status::Done, Some("LGTM")));
        assert!(s.list(false).unwrap().is_empty());
        assert_eq!(s.list(true).unwrap().len(), 1);
    }

    #[test]
    fn add_for_assigns_in_the_same_insert() {
        let (_t, s) = store();
        let id = s.add_for("t", "", "user", Some("a")).unwrap();
        assert_eq!(s.get(id).unwrap().unwrap().assignee.as_deref(), Some("a"));
        assert!(s.claim(id, "b").is_err(), "other agents cannot claim it");
        s.claim(id, "a").unwrap();
    }

    /// 送回佇列時清掉指定的 Agent (可改由別的 Agent 開始)；還沒解析的 MR 指定保留，解析後仍交給它
    #[test]
    fn requeue_clears_the_assignee() {
        let (_t, s) = store();
        let id = s.add_for("t", "", "user", Some("a")).unwrap();
        s.claim(id, "a").unwrap();
        s.complete(id, "a", Status::Failed, "x").unwrap();
        s.requeue(id, "web").unwrap();
        assert_eq!(s.get(id).unwrap().unwrap().assignee, None);
        s.assign(id, Some("b"), "web").unwrap();
        s.claim(id, "b").unwrap();
        let mr = s.add_item_request("mr", "g/p", 3, Some("a"), "").unwrap();
        s.cancel(mr).unwrap();
        s.requeue(mr, "user").unwrap();
        let t = s.get(mr).unwrap().unwrap();
        assert_eq!((t.held, t.assignee.as_deref()), (true, Some("a")));
    }

    #[test]
    fn transitions_cannot_be_forced() {
        let (_t, s) = store();
        let id = s.add("t", "", "user").unwrap();
        s.claim(id, "a").unwrap();
        // 已被 claim：其他 agent 不能 claim，也不能完成
        assert!(s.claim(id, "b").unwrap_err().0.contains("not queued"));
        assert!(s.complete(id, "b", Status::Done, "x").is_err());
        // claim 的人不能把狀態改成 queued、cancelled
        assert!(s.complete(id, "a", Status::Queued, "x").is_err());
        assert!(s.complete(id, "a", Status::Cancelled, "x").is_err());
        s.complete(id, "a", Status::Failed, "nope").unwrap();
        // 結束後不能再 claim、完成或取消
        assert!(s.claim(id, "a").is_err());
        assert!(s.complete(id, "a", Status::Done, "x").is_err());
        assert!(s.cancel(id).unwrap_err().0.contains("already failed"));
        assert!(s.claim(999, "a").unwrap_err().0.contains("does not exist"));
        assert!(s.cancel(999).is_err());
    }

    #[test]
    fn agents_only_see_queued_and_their_own() {
        let (_t, s) = store();
        let a = s.add("a", "", "user").unwrap();
        let b = s.add("b", "", "user").unwrap();
        let c = s.add("c", "", "user").unwrap();
        s.claim(a, "main").unwrap();
        s.claim(b, "other").unwrap();
        let ids = |agent| {
            s.list_for(agent, |_| true)
                .unwrap()
                .iter()
                .map(|t| t.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids("main"), [a, c]);
        assert_eq!(ids("other"), [b, c]);
        s.cancel(c).unwrap();
        assert_eq!(ids("main"), [a]);
    }

    #[test]
    fn agent_list_is_capped_at_100() {
        let (_t, s) = store();
        let all = |_: &Task| true;
        assert!(s.list_for("main", all).unwrap().is_empty());
        for i in 0..LIST_LIMIT {
            s.add(&format!("t{i}"), "", "user").unwrap();
        }
        assert_eq!(s.list_for("main", all).unwrap().len(), 100);
        let extra = s.add("t100", "", "user").unwrap();
        let list = s.list_for("main", all).unwrap();
        assert_eq!(list.len(), 100, "101 queued tasks still list 100");
        assert!(list.iter().all(|t| t.id != extra), "oldest first: the newest is cut");
        // 其他 agent claim 的任務不列出
        let first = list[0].id;
        s.claim(first, "other").unwrap();
        assert!(s.list_for("main", all).unwrap().iter().all(|t| t.id != first));
        assert_eq!(s.list_for("main", all).unwrap().len(), 100, "the cut task now fits");
        assert!(s.list_for("other", all).unwrap().iter().any(|t| t.id == first));
        // 等待中的任務再多，自己 claim 中的 (id 較大) 也列出，且在前
        s.claim(extra, "main").unwrap();
        s.add("t101", "", "user").unwrap();
        let more = s.add("t102", "", "user").unwrap();
        let list = s.list_for("main", all).unwrap();
        assert_eq!(list[0].id, extra, "own claimed task is not cut by 100 queued ones");
        assert_eq!(list.len(), 1 + LIST_LIMIT);
        assert!(list.iter().all(|t| t.id != more));
        // 篩選在上限之前：篩掉的不佔名額
        let even = |t: &Task| t.id % 2 == 0;
        let list = s.list_for("main", even).unwrap();
        assert!(list.iter().skip(1).all(|t| t.id % 2 == 0));
        assert_eq!(list[0].id, extra, "own claimed tasks are not filtered");
    }

    #[test]
    fn limits() {
        let (_t, s) = store();
        assert!(s.add("", "", "user").is_err());
        assert!(s.add("   ", "", "user").is_err());
        assert!(s.add(&"字".repeat(MAX_TITLE + 1), "", "user").is_err());
        assert!(s.add(&"字".repeat(MAX_TITLE), "", "user").is_ok());
        assert!(s.add("t", &"x".repeat(MAX_BODY + 1), "user").is_err());
        let id = s.add("t", "", "user").unwrap();
        s.claim(id, "a").unwrap();
        assert!(s.complete(id, "a", Status::Done, &"x".repeat(MAX_RESULT + 1)).is_err());
        s.complete(id, "a", Status::Done, &"x".repeat(MAX_RESULT)).unwrap();
        // body 以 bytes 計：64 KiB 剛好可以，多一個 byte 不行；多位元組字元跨越上限也不行
        assert!(s.add("t", &"x".repeat(MAX_BODY), "user").is_ok());
        assert!(
            s.add("t", &format!("{}界", "x".repeat(MAX_BODY - 2)), "user").is_err(),
            "65537 bytes"
        );
        assert!(
            s.add("t", &format!("{}界", "x".repeat(MAX_BODY - 3)), "user").is_ok(),
            "exactly 65536 bytes"
        );
        // 標題以字元計 (200 個「界」= 600 bytes 可以，201 個不行)，前後空白不算
        assert!(s.add(&format!("  {}  ", "界".repeat(MAX_TITLE)), "", "user").is_ok());
        assert!(s.add(&"界".repeat(MAX_TITLE + 1), "", "user").is_err());
        assert!(s.add("a", "", "user").is_ok(), "one character");
        // SQL 中的特殊字元只是資料
        let id = s.add("'); DROP TABLE tasks; --", "", "user").unwrap();
        assert_eq!(s.get(id).unwrap().unwrap().title, "'); DROP TABLE tasks; --");
    }

    fn ext(iid: u64) -> External {
        External {
            kind: "mr".into(),
            project_id: 7,
            iid,
            note_id: None,
            author: "alice".into(),
            web_url: "https://gitlab.example.com/g/p/-/merge_requests/3".into(),
            path: "g/p".into(),
            creator: "alice".into(),
        }
    }

    #[test]
    fn external_tasks_are_deduplicated_and_untrusted() {
        let (_t, s) = store();
        let (a, new) = s
            .add_external("MR !3", "body", "gitlab", "gitlab:7:mr:3:todo:1", &ext(3), true)
            .unwrap();
        assert!(new);
        let (b, new) = s
            .add_external("MR !3 again", "x", "gitlab", "gitlab:7:mr:3:todo:1", &ext(3), true)
            .unwrap();
        assert_eq!((b, new), (a, false), "same To-Do is not added twice");
        let t = s.get(a).unwrap().unwrap();
        assert!(t.untrusted);
        assert_eq!(t.ext, Some(ext(3)));
        assert_eq!(t.title, "MR !3");
        // 使用者的任務不是 untrusted、沒有 ext
        let u = s.add("mine", "", "user").unwrap();
        let t = s.get(u).unwrap().unwrap();
        assert!(!t.untrusted && t.ext.is_none());
        assert!(s.add_external("", "", "gitlab", "k", &ext(1), true).is_err());
        assert!(s.add_external("t", "", "gitlab", "", &ext(1), true).is_err());
    }

    #[test]
    fn failed_and_cancelled_tasks_can_be_queued_again() {
        let (_t, s) = store();
        let id = s.add("t", "", "user").unwrap();
        assert!(
            s.requeue(id, "user")
                .unwrap_err()
                .0
                .contains("only failed or cancelled")
        );
        s.claim(id, "a").unwrap();
        assert!(s.requeue(id, "user").is_err(), "claimed");
        s.complete(id, "a", Status::Failed, "boom\nsecond line\u{1b}[2J")
            .unwrap();
        s.requeue(id, "user").unwrap();
        let t = s.get(id).unwrap().unwrap();
        assert_eq!((t.status, t.claimed_by, t.result), (Status::Queued, None, None));
        // 舊的結果留在事件 (單行、清除控制字元)
        let ev = s.task_events(id, 50).unwrap();
        assert!(
            ev.iter()
                .any(|(_, _, e)| e == "requeue (was failed: boom second line[2J)"),
            "{ev:?}"
        );
        // 再 claim (任何 agent)；done 的不能送回
        s.claim(id, "b").unwrap();
        s.complete(id, "b", Status::Done, "ok").unwrap();
        assert!(s.requeue(id, "user").is_err());
        // 取消的也可以；保留 (held) 一併放行
        let c = s.add("c", "", "user").unwrap();
        s.cancel(c).unwrap();
        s.requeue(c, "web").unwrap();
        assert_eq!(s.get(c).unwrap().unwrap().status, Status::Queued);
        assert!(s.requeue(999, "user").unwrap_err().0.contains("does not exist"));
        // 長的結果截斷
        assert_eq!(clean_preview(&"x".repeat(600), 500).chars().count(), 501);
    }

    #[test]
    fn ask_holds_the_task_until_the_answer() {
        let (_d, s) = store();
        let id = s.add("t", "", "user").unwrap();
        // claim 前不能提問
        assert!(s.ask(id, "a", "q?").is_err());
        s.claim(id, "a").unwrap();
        assert!(s.ask(id, "b", "q?").is_err(), "only the claiming agent");
        assert!(s.ask(id, "a", "  ").is_err(), "empty");
        assert!(s.ask(id, "a", &"x".repeat(MAX_QUESTION + 1)).is_err(), "too long");
        let qid = s.ask(id, "a", "which db?").unwrap();
        let t = s.get(id).unwrap().unwrap();
        assert_eq!(
            (t.status, t.held, t.claimed_by, t.assignee.as_deref()),
            (Status::Queued, true, None, Some("a"))
        );
        // 保留中：誰都不能 claim；大 MR 的處理不放行
        assert!(s.claim(id, "a").is_err());
        assert_eq!(
            s.open_questions().unwrap().iter().map(|q| q.id).collect::<Vec<_>>(),
            [qid]
        );
        assert!(s.answer(qid + 1, "x", "user").is_err(), "no such question");
        assert!(s.answer(qid, "", "user").is_err(), "empty answer");
        assert_eq!(s.answer(qid, "postgres", "user").unwrap(), id);
        assert!(s.answer(qid, "again", "user").is_err(), "only once");
        assert!(s.open_questions().unwrap().is_empty());
        // 只有提問的 agent 能再 claim，問答一併帶回
        assert!(s.claim(id, "b").is_err());
        s.claim(id, "a").unwrap();
        let q = s.questions(id).unwrap();
        assert_eq!(
            (
                q.len(),
                q[0].question.as_str(),
                q[0].answer.as_deref(),
                q[0].answered_by.as_deref()
            ),
            (1, "which db?", Some("postgres"), Some("user"))
        );
        // 取消後不能回答
        let q2 = s.ask(id, "a", "again?").unwrap();
        s.cancel(id).unwrap();
        assert!(s.open_questions().unwrap().is_empty());
        assert!(s.answer(q2, "x", "user").unwrap_err().0.contains("no longer waiting"));
        assert_eq!(s.all_questions().unwrap().len(), 2);
        // 重新排入後再提問：舊的問題作廢，只有新的能回答
        s.requeue(id, "user").unwrap();
        s.claim(id, "a").unwrap();
        let q3 = s.ask(id, "a", "third?").unwrap();
        assert_eq!(
            s.open_questions().unwrap().iter().map(|q| q.id).collect::<Vec<_>>(),
            [q3]
        );
        assert!(s.answer(q2, "x", "user").is_err(), "superseded");
        assert!(s.get(id).unwrap().unwrap().held);
        assert_eq!(s.answer(q3, "y", "user").unwrap(), id);
    }

    /// 使用者指定的 MR 也算進行中：另一個指定與 GitLab 的觸發都找得到它；兩個都還沒確認時先確認的留下
    #[test]
    fn user_requested_items_are_open_for_the_same_mr() {
        let (_d, s) = store();
        let status = |id: i64| s.get(id).unwrap().unwrap().status;
        let resolved = External {
            web_url: "https://gitlab.example.com/g/p/-/merge_requests/3".into(),
            ..ext(3)
        };
        let project = resolved.project_id;
        // 兩個都以路徑指定 (還不知道專案 id)
        let a = s.add_item_request("mr", "g/p", 3, None, "").unwrap();
        // 去重鍵含毫秒
        std::thread::sleep(std::time::Duration::from_millis(2));
        let b = s.add_item_request("mr", "g/p", 3, None, "").unwrap();
        assert_eq!(s.open_external("mr", project, 3).unwrap(), None, "not resolved yet");
        s.resolve_item_request(a, &resolved, "t", false).unwrap();
        s.resolve_item_request(b, &resolved, "t", false).unwrap();
        assert_eq!((status(a), status(b)), (Status::Queued, Status::Cancelled));
        assert_eq!(
            s.open_external("mr", project, 3).unwrap(),
            Some(a),
            "a GitLab trigger is merged"
        );
        assert!(s.add_item_request("mr", &project.to_string(), 3, None, "").is_err());
        // 重新排入的指定再確認一次：一樣關閉
        s.requeue(b, "user").unwrap();
        s.resolve_item_request(b, &resolved, "t", false).unwrap();
        assert_eq!(status(b), Status::Cancelled);
        s.cancel(a).unwrap();
        assert_eq!(s.open_external("mr", project, 3).unwrap(), None);
        // GitLab 的觸發先到，使用者的指定還沒確認 (id 較小)：確認時關閉
        let c = s.add_item_request("mr", &project.to_string(), 3, None, "").unwrap();
        let (d, _) = s.add_external("MR !3", "", "gitlab", "k9", &resolved, false).unwrap();
        s.resolve_item_request(c, &resolved, "t", false).unwrap();
        assert_eq!((status(c), status(d)), (Status::Cancelled, Status::Queued));
    }

    #[test]
    fn issue_requests_and_unassigned_requests() {
        let (_d, s) = store();
        assert!(s.add_item_request("repo", "g/p", 1, None, "").is_err());
        assert!(s.add_item_request("issue", "g/p", 0, None, "").is_err());
        assert!(s.add_item_request("issue", "g/p", u64::MAX, None, "").is_err());
        assert!(s.add_item_request("issue", "../p", 1, None, "").is_err());
        let id = s.add_item_request("issue", "g/p", 4, None, "note").unwrap();
        let t = s.get(id).unwrap().unwrap();
        assert_eq!((t.title.as_str(), t.held, t.assignee), ("Issue g/p#4", true, None));
        assert_eq!(t.ext.as_ref().unwrap().kind, "issue");
        assert!(s.unresolved_item_requests().unwrap().iter().any(|x| x.id == id));
        let ext = External {
            kind: "issue".into(),
            project_id: 7,
            iid: 4,
            note_id: None,
            author: String::new(),
            web_url: "https://gitlab.example/g/p/-/issues/4".into(),
            path: "g/p".into(),
            creator: "u".into(),
        };
        s.resolve_item_request(id, &ext, "GitLab Issue #4: t", false).unwrap();
        let t = s.get(id).unwrap().unwrap();
        assert!(!t.held);
        assert_eq!(t.ext.unwrap().project_id, 7);
        s.add_item_request("mr", "7", 4, Some("a"), "").unwrap();
    }

    /// 繞過：被取消的 MR、Issue 指定 (範圍外、建立者不可信等，尚未解析) 重新排入後仍保留，要再經 daemon 解析
    /// (範圍與信任的檢查)；指定 agent 與不指定 (Auto 的規則) 都一樣
    #[test]
    fn requeued_mr_requests_are_resolved_again() {
        let (_t, s) = store();
        for (kind, agent) in [("mr", Some("main")), ("issue", Some("main")), ("issue", None)] {
            let id = s.add_item_request(kind, "other/secret", 5, agent, "").unwrap();
            s.close(id, "uran", "not usable").unwrap();
            s.requeue(id, "user").unwrap();
            let t = s.get(id).unwrap().unwrap();
            assert!(t.held && t.status == Status::Queued, "{kind}");
            assert!(
                s.unresolved_item_requests().unwrap().iter().any(|x| x.id == id),
                "{kind}"
            );
            assert!(s.claim(id, "main").is_err(), "{kind}: held tasks cannot be claimed");
            s.close(id, "uran", "done with the case").unwrap();
        }
    }

    /// 轉移後 GitLab 的 label 回到等待中；不是 GitLab 的任務沒有 label
    #[test]
    fn transferred_gitlab_tasks_are_marked_queued() {
        let (_t, s) = store();
        let (mr, _) = s.add_external("MR !3", "", "gitlab", "k", &ext(3), false).unwrap();
        let own = s.add("own", "", "user").unwrap();
        for id in [mr, own] {
            s.claim(id, "a").unwrap();
            assert!(s.transfer(id, "b", "c", "b").is_err(), "not the holder");
            s.transfer(id, "a", "b", "a").unwrap();
        }
        let notices = |id: i64| {
            let e = s.task_events(id, 100).unwrap();
            e.iter().filter(|e| e.2 == "notice queued").count()
        };
        assert_eq!((notices(mr), notices(own)), (1, 0));
    }

    #[test]
    fn requeued_gitlab_tasks_are_relabeled_and_not_duplicated() {
        let (_t, s) = store();
        let (a, _) = s.add_external("MR !3", "", "gitlab", "k1", &ext(3), false).unwrap();
        s.cancel(a).unwrap();
        // 取消的通知 (之前已送出)
        s.event(a, "uran", "notice cancelled").unwrap();
        s.event(a, "uran", "notified cancelled").unwrap();
        // 同一個 MR 已有新的任務：拒絕
        let (b, _) = s.add_external("MR !3", "", "gitlab", "k2", &ext(3), false).unwrap();
        assert!(
            s.requeue(a, "user")
                .unwrap_err()
                .0
                .contains(&format!("task {b} is already open"))
        );
        s.cancel(b).unwrap();
        s.requeue(a, "user").unwrap();
        // 送 agent::queued
        assert!(
            s.pending_notices()
                .unwrap()
                .iter()
                .any(|(t, st, _)| t.id == a && st == "queued")
        );
        // 再次取消：雖然之前通知過 cancelled，送回佇列之後的取消要再通知
        s.cancel(a).unwrap();
        assert!(s.cancelled_unnotified().unwrap().iter().any(|t| t.id == a));
        // 標示過之後由 WebUI 重新開啟、再取消：同樣是新的一輪
        let waiting = || s.cancelled_unnotified().unwrap().iter().any(|t| t.id == a);
        s.event(a, "uran", "notified cancelled").unwrap();
        assert!(!waiting());
        s.reopen(&Default::default(), a, "web:u").unwrap();
        s.cancel(a).unwrap();
        assert!(waiting());
        // repo 任務不能送回
        let mut r = ext(9);
        r.kind = "repo".into();
        let id = s.add_claimed_external("repo", "k3", &r, "main").unwrap();
        s.complete(id, "main", Status::Failed, "x").unwrap();
        assert!(s.requeue(id, "user").unwrap_err().0.contains("repository tasks"));
    }

    #[test]
    fn v1_database_is_migrated() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("tasks.db");
        {
            let c = Connection::open(&p).unwrap();
            c.execute_batch(
                "CREATE TABLE tasks (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, body TEXT NOT NULL,
                 source TEXT NOT NULL, status TEXT NOT NULL, claimed_by TEXT, created_ms INTEGER NOT NULL,
                 updated_ms INTEGER NOT NULL, result TEXT);
                 CREATE TABLE events (id INTEGER PRIMARY KEY AUTOINCREMENT, task_id INTEGER NOT NULL, ts_ms INTEGER NOT NULL,
                 actor TEXT NOT NULL, event TEXT NOT NULL);
                 INSERT INTO tasks (title, body, source, status, created_ms, updated_ms) VALUES ('old', '', 'user', 'queued', 1, 1);
                 PRAGMA user_version = 1;",
            )
            .unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let s = Store::open_at(&p, None).unwrap();
        let t = s.get(1).unwrap().unwrap();
        assert_eq!((t.title.as_str(), t.untrusted), ("old", false));
        assert!(s.add_external("x", "", "gitlab", "k1", &ext(1), true).unwrap().1);
    }

    #[test]
    fn approval_args_are_returned_only_to_the_same_agent_and_tool() {
        let (_t, s) = store();
        let id = s.add("t", "", "user").unwrap();
        let a = s.request_approval(id, "main", "gitlab comment", "h1", "c", "").unwrap();
        // 沒有記下參數：要帶完整參數
        assert!(
            s.approval_args(a, "main", "comment")
                .unwrap_err()
                .0
                .contains("same arguments")
        );
        s.approval_set_args(a, "main", "comment", r#"{"id":1,"body":"hi"}"#)
            .unwrap();
        // 只記第一次；別的 agent 不能改
        s.approval_set_args(a, "main", "comment", r#"{"id":1,"body":"evil"}"#)
            .unwrap();
        s.approval_set_args(a, "other", "comment", r#"{"id":1,"body":"evil"}"#)
            .unwrap();
        assert_eq!(
            s.approval_args(a, "main", "comment").unwrap(),
            r#"{"id":1,"body":"hi"}"#
        );
        // 別的 agent (含大小寫不同)、別的 tool、不存在的核准都拿不到
        for (ap, agent, op) in [
            (a, "other", "comment"),
            (a, "MAIN", "comment"),
            (a, "main", "push"),
            (a + 9, "main", "comment"),
        ] {
            assert!(s.approval_args(ap, agent, op).is_err(), "{agent} {op}");
        }
        // 核准後仍可取回；用掉、拒絕後不行
        s.decide(a, true).unwrap();
        assert!(s.approval_args(a, "main", "comment").is_ok());
        s.consume(a, id, "main", "gitlab comment", "h1").unwrap();
        assert!(s.approval_args(a, "main", "comment").unwrap_err().0.contains("used"));
        let b = s.request_approval(id, "main", "gitlab comment", "h2", "c", "").unwrap();
        s.approval_set_args(b, "main", "comment", "{}").unwrap();
        s.decide(b, false).unwrap();
        assert!(s.approval_args(b, "main", "comment").unwrap_err().0.contains("denied"));
        // 太大的不記
        let c = s.request_approval(id, "main", "gitlab comment", "h3", "c", "").unwrap();
        s.approval_set_args(c, "main", "comment", &"x".repeat(MAX_APPROVAL_ARGS + 1))
            .unwrap();
        assert!(s.approval_args(c, "main", "comment").is_err());
    }

    #[test]
    fn approvals_are_single_use_and_bound_to_the_request() {
        let (_t, s) = store();
        let id = s.add("t", "", "user").unwrap();
        let a = s
            .request_approval(id, "main", "push", "h1", "push \u{1b}[2Juran/x", "")
            .unwrap();
        assert_eq!(
            s.request_approval(id, "main", "push", "h1", "again", "").unwrap(),
            a,
            "same request"
        );
        let b = s.request_approval(id, "main", "push", "h2", "other", "").unwrap();
        assert_ne!(a, b);
        assert_eq!(s.approvals(false).unwrap().len(), 2);
        assert!(!s.approval(a).unwrap().unwrap().summary.contains('\u{1b}'));
        // 未核准不能使用
        assert!(s.consume(a, id, "main", "push", "h1").is_err());
        s.decide(a, true).unwrap();
        assert!(s.decide(a, false).is_err(), "already decided");
        // 內容、agent、操作、任務不同都不適用
        for (task, agent, action, hash) in [
            (id, "main", "push", "h2"),
            (id, "other", "push", "h1"),
            (id, "main", "review", "h1"),
            (id + 1, "main", "push", "h1"),
        ] {
            assert!(
                s.consume(a, task, agent, action, hash).is_err(),
                "{agent} {action} {hash}"
            );
        }
        s.consume(a, id, "main", "push", "h1").unwrap();
        assert!(s.consume(a, id, "main", "push", "h1").is_err(), "single use");
        s.decide(b, false).unwrap();
        assert!(s.consume(b, id, "main", "push", "h2").is_err(), "denied");
        assert_eq!(s.approval(b).unwrap().unwrap().status, "denied");
        // 過期
        let c = s.request_approval(id, "main", "push", "h3", "x", "").unwrap();
        s.conn
            .execute("UPDATE approvals SET expires_ms = 0 WHERE id = ?1", [c])
            .unwrap();
        assert!(s.decide(c, true).is_err());
        assert_eq!(s.approval(c).unwrap().unwrap().status, "expired");
        // 有效期限剛好 24 小時；到期的那一毫秒仍有效，下一毫秒過期
        let d = s.request_approval(id, "main", "push", "h4", "x", "").unwrap();
        let (created, expires): (i64, i64) = s
            .conn
            .query_row("SELECT created_ms, expires_ms FROM approvals WHERE id = ?1", [d], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(expires - created, 86_400_000);
        s.expire_at(expires).unwrap();
        assert_eq!(s.approval(d).unwrap().unwrap().status, "pending");
        s.expire_at(expires + 1).unwrap();
        assert_eq!(s.approval(d).unwrap().unwrap().status, "expired");
        // 已核准的大 MR 確認不過期 (daemon 之後才處理時仍放行)；其他已核准的照常過期、待核准的照常過期
        let big = s
            .request_approval(id, "uran", crate::commands::oberon::LARGE_MR_ACTION, "h7", "x", "")
            .unwrap();
        let other = s.request_approval(id, "main", "push", "h8", "x", "").unwrap();
        let waiting = s
            .request_approval(id, "uran", crate::commands::oberon::LARGE_MR_ACTION, "h9", "x", "")
            .unwrap();
        // 已核准的提問 (ask) 也不過期；待核准的提問照常過期，拒絕的維持拒絕
        let ask = crate::commands::daemon::ASK_ACTION;
        let (yes, open, no) = (
            s.request_approval(id, "main", ask, "a1", "x", "").unwrap(),
            s.request_approval(id, "main", ask, "a2", "x", "").unwrap(),
            s.request_approval(id, "main", ask, "a3", "x", "").unwrap(),
        );
        s.decide(big, true).unwrap();
        s.decide(other, true).unwrap();
        s.decide(yes, true).unwrap();
        s.decide(no, false).unwrap();
        s.expire_at(i64::MAX).unwrap();
        let st = |a| s.approval(a).unwrap().unwrap().status;
        assert_eq!(
            (st(big), st(other), st(waiting)),
            ("approved".into(), "expired".into(), "expired".into())
        );
        assert_eq!(
            (st(yes), st(open), st(no)),
            ("approved".into(), "expired".into(), "denied".into())
        );
        // 已核准的不受信任任務 (排隊中超過一天) 也不過期；待核准的照常過期
        let untrusted = crate::commands::task_run::UNTRUSTED_ACTION;
        let (queued, unanswered) = (
            s.request_approval(id, "main", untrusted, "u1", "x", "").unwrap(),
            s.request_approval(id, "main", untrusted, "u2", "x", "").unwrap(),
        );
        s.decide(queued, true).unwrap();
        s.expire_at(i64::MAX).unwrap();
        assert_eq!((st(queued), st(unanswered)), ("approved".into(), "expired".into()));
        // 動作名稱比對位元組完全相等：大小寫或空白不同的不算提問或不受信任任務的核准
        let fake = s.request_approval(id, "main", "Ask", "a4", "x", "").unwrap();
        s.decide(fake, true).unwrap();
        let fake2 = s
            .request_approval(id, "main", "auto  untrusted", "u3", "x", "")
            .unwrap();
        s.decide(fake2, true).unwrap();
        let fake3 = s.request_approval(id, "main", "Auto untrusted", "u4", "x", "").unwrap();
        s.decide(fake3, true).unwrap();
        s.expire_at(i64::MAX).unwrap();
        assert_eq!(st(fake), "expired");
        assert_eq!((st(fake2), st(fake3)), ("expired".into(), "expired".into()));
        // 摘要最多 2000 個字元 (多位元組也以字元計)
        let e = s
            .request_approval(id, "main", "push", "h5", &"界".repeat(2001), "")
            .unwrap();
        assert_eq!(s.approval(e).unwrap().unwrap().summary.chars().count(), 2000);
        let f = s
            .request_approval(id, "main", "push", "h6", &"界".repeat(2000), "")
            .unwrap();
        assert_eq!(s.approval(f).unwrap().unwrap().summary, "界".repeat(2000));
        // push 紀錄：分支與專案 (舊版沒有專案)
        assert_eq!(s.pushed_project(id, "uran/x").unwrap(), None);
        s.event(id, "main", "push uran/x").unwrap();
        assert_eq!(s.pushed_project(id, "uran/x").unwrap(), Some(None));
        s.event(id, "main", "push uran/x @8").unwrap();
        assert_eq!(s.pushed_project(id, "uran/x").unwrap(), Some(Some(8)), "latest wins");
        assert_eq!(s.pushed_project(id, "uran/y").unwrap(), None);
        assert_eq!(s.pushed_project(id, "uran/").unwrap(), None, "prefix only");
    }

    #[cfg(unix)]
    #[test]
    fn file_is_private_and_not_a_symlink() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("tasks.db");
        drop(Store::open_at(&p, None).unwrap());
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        // 權限被放寬
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(Store::open_at(&p, None).is_err());
        // symlink 指向其他檔案
        let link = tmp.path().join("link.db");
        let other = tmp.path().join("other");
        std::fs::write(&other, "").unwrap();
        std::os::unix::fs::symlink(&other, &link).unwrap();
        assert!(Store::open_at(&link, None).is_err());
    }

    #[test]
    fn newer_schema_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("tasks.db");
        drop(Store::open_at(&p, None).unwrap());
        Connection::open(&p)
            .unwrap()
            .pragma_update(None, "user_version", 4)
            .unwrap();
        assert!(Store::open_at(&p, None).err().unwrap().0.contains("unsupported schema"));
    }

    #[test]
    fn auto_picks_only_trusted_queued_gitlab_tasks() {
        let (_t, s) = store();
        let mr = s.add_external("MR", "", "gitlab", "k-mr", &ext(1), false).unwrap().0;
        let issue = s
            .add_external(
                "Issue",
                "",
                "gitlab",
                "k-issue",
                &External {
                    kind: "issue".into(),
                    ..ext(2)
                },
                false,
            )
            .unwrap()
            .0;
        // 不可信的建立者、保留中 (等待確認)、已被 claim、使用者的任務、clone 的 repo 任務：都不挑
        s.add_external("untrusted", "", "gitlab", "k-u", &ext(3), true).unwrap();
        let held = s.add_external("held", "", "gitlab", "k-h", &ext(4), false).unwrap().0;
        s.set_held(held, true).unwrap();
        let claimed = s
            .add_external("claimed", "", "gitlab", "k-c", &ext(5), false)
            .unwrap()
            .0;
        s.claim(claimed, "main").unwrap();
        s.add("user task", "", "user").unwrap();
        s.add_claimed_external(
            "repo",
            "k-r",
            &External {
                kind: "repo".into(),
                ..ext(0)
            },
            "main",
        )
        .unwrap();
        let ids: Vec<i64> = s.auto_candidates().unwrap().iter().map(|t| t.id).collect();
        assert_eq!(ids, [mr, issue]);
        assert_eq!(s.claimed_by("main").unwrap().len(), 2);
        assert_eq!(s.claimed_by("auto-1").unwrap(), Vec::<i64>::new());
    }

    #[test]
    fn auto_daily_count_is_a_rolling_window_of_uran_events() {
        let (_t, s) = store();
        let id = s.add_external("MR", "", "gitlab", "k", &ext(1), false).unwrap().0;
        let now = time::now_ms();
        assert_eq!(s.auto_started_since(now - 86_400_000).unwrap(), 0);
        s.event(id, "uran", "auto start auto-1").unwrap();
        s.event(id, "uran", "auto start auto-2").unwrap();
        // agent 寫的同名事件不算 (只有 core 寫的才算)；其他事件不算
        s.event(id, "auto-1", "auto start auto-1").unwrap();
        s.event(id, "uran", "auto stop").unwrap();
        assert_eq!(s.auto_started_since(now - 86_400_000).unwrap(), 2);
        // 24 小時前的不算 (邊界：剛好在起點算進去)
        s.conn
            .execute(
                "UPDATE events SET ts_ms = ?1 WHERE event = 'auto start auto-1' AND actor = 'uran'",
                [now - 86_400_001],
            )
            .unwrap();
        assert_eq!(s.auto_started_since(now - 86_400_000).unwrap(), 1);
        s.conn
            .execute(
                "UPDATE events SET ts_ms = ?1 WHERE event = 'auto start auto-2'",
                [now - 86_400_000],
            )
            .unwrap();
        assert_eq!(s.auto_started_since(now - 86_400_000).unwrap(), 1);
    }

    /// repos：同一 (agent, 路徑) 一筆，大小寫變形視為同一路徑；同一個專案沿用、別的專案拒絕；agent 之間互不影響
    #[test]
    fn repos_are_per_agent_and_bound_to_one_project() {
        let (_t, s) = store();
        let r = s.register_repo("main", "gitlab/g/p/repo", 7, "g/p").unwrap();
        assert_eq!(
            (r.path.as_str(), r.project_id, r.project_path.as_str()),
            ("gitlab/g/p/repo", 7, "g/p")
        );
        assert_eq!(
            s.register_repo("main", "GITLAB/g/P/repo", 7, "g/p").unwrap().path,
            "gitlab/g/p/repo"
        );
        for p in ["gitlab/g/p/repo", "GitLab/G/P/Repo"] {
            let e = s.register_repo("main", p, 8, "g/q").unwrap_err().to_string();
            assert!(e.contains("another project"), "{e}");
        }
        // 專案改名後重新登記：換成新的路徑；被拒絕的不改，別的 agent 的不動
        assert_eq!(s.repo("main", "gitlab/g/p/repo").unwrap().unwrap().project_path, "g/p");
        let r = s.register_repo("main", "GitLab/g/p/repo", 7, "g/new").unwrap();
        assert_eq!((r.path.as_str(), r.project_path.as_str()), ("gitlab/g/p/repo", "g/new"));
        let r = s.repo("main", "Gitlab/G/p/REPO").unwrap().unwrap();
        assert_eq!((r.project_id, r.project_path.as_str()), (7, "g/new"));
        assert!(s.repo("main", "gitlab/g/p").unwrap().is_none());
        assert!(s.repo("main", "gitlab/g/p/repo/").unwrap().is_none());
        assert!(s.repo("main", "gitlab/g/p/rep%").unwrap().is_none(), "no LIKE patterns");
        assert!(s.repo("other", "gitlab/g/p/repo").unwrap().is_none());
        s.register_repo("other", "gitlab/g/p/repo", 8, "g/q").unwrap();
        assert_eq!(s.repos(Some("main")).unwrap().len(), 1);
        assert_eq!(s.repos(None).unwrap().len(), 2);
        // 刪除登記：大小寫不分、只刪這個 agent 的；之後可以登記到別的專案
        assert_eq!(s.remove_repo("main", "GITLAB/G/P/REPO").unwrap().unwrap().project_id, 7);
        assert!(s.remove_repo("main", "gitlab/g/p/repo").unwrap().is_none());
        assert!(s.repo("other", "gitlab/g/p/repo").unwrap().is_some());
        assert!(
            s.remove_repo("main", "gitlab/g/p/rep%").unwrap().is_none(),
            "no LIKE patterns"
        );
        s.register_repo("main", "gitlab/g/p/repo", 8, "g/q").unwrap();
    }

    /// 每個 agent 最多 MAX_REPOS 筆：超過時拒絕新的 (既有的同一路徑仍沿用)，刪除後可再登記；其他 agent 不受影響
    #[test]
    fn repos_are_capped_per_agent() {
        let (_t, s) = store();
        for i in 0..MAX_REPOS {
            s.register_repo("main", &format!("r/{i}"), 7, "g/p").unwrap();
        }
        let e = s.register_repo("main", "r/new", 7, "g/p").unwrap_err().to_string();
        assert!(e.contains("uran repo remove main"), "{e}");
        assert!(s.repo("main", "r/new").unwrap().is_none());
        assert_eq!(
            s.register_repo("main", "R/0", 7, "g/p").unwrap().path,
            "r/0",
            "existing ones still work"
        );
        s.register_repo("other", "r/new", 7, "g/p").unwrap();
        s.remove_repo("main", "r/1").unwrap().unwrap();
        s.register_repo("main", "r/new", 7, "g/p").unwrap();
        assert_eq!(s.repos(Some("main")).unwrap().len(), MAX_REPOS);
    }

    /// 相關 MR：直接以 claimed 建立 (不經佇列)；同一個 MR 已有開啟中的任務時不重複建立
    #[test]
    fn claimed_gitlab_tasks_skip_the_queue() {
        let (_t, s) = store();
        let ext = External {
            kind: "mr".into(),
            project_id: 7,
            iid: 10,
            note_id: None,
            author: "alice".into(),
            web_url: String::new(),
            path: "g/p".into(),
            creator: "bob".into(),
        };
        let id = s
            .add_claimed_gitlab("MR", "b", "k", &ext, true, "main")
            .unwrap()
            .unwrap();
        let t = s.get(id).unwrap().unwrap();
        assert_eq!(
            (t.status, t.claimed_by.as_deref(), t.source.as_str(), t.untrusted),
            (Status::Claimed, Some("main"), "gitlab", true)
        );
        assert_eq!(s.open_external("mr", 7, 10).unwrap(), Some(id));
        assert!(
            s.add_claimed_gitlab("MR", "b", "k", &ext, false, "other")
                .unwrap()
                .is_none()
        );
        assert!(s.add_claimed_gitlab(" ", "b", "k2", &ext, false, "main").is_err());
    }

    fn status(s: &Store, id: i64) -> String {
        s.approval(id).unwrap().unwrap().status
    }

    /// 任務完成或失敗：要 claim 中才能執行的核准失效 (核准了也不會執行)；uran 執行的 (回覆、套件、轉送)、提問、
    /// 其他任務與不綁任務的不動。失效後不能核准、重新開啟後也不能使用
    #[test]
    fn ending_a_task_revokes_the_approvals_that_need_it() {
        use crate::commands::daemon::{
            ASK_ACTION, FLOW_ACTION, FLOW_EDIT_ACTION, FORWARD_ACTION, LEARN_ACTION, LESSON_ACTION, PACKAGE_ACTION,
            READ_MR_ACTION, RELATED_ACTION, REPLY_ACTION, SETTING_ACTION, TIDY_ACTION, TRANSFER_ACTION,
        };
        let (_t, s) = store();
        for end in [Status::Done, Status::Failed] {
            let (id, other) = (s.add("t", "", "user").unwrap(), s.add("o", "", "user").unwrap());
            s.claim(id, "main").unwrap();
            let ask = |task: i64, action: &str| s.request_approval(task, "main", action, "h", "x", "").unwrap();
            let gone = [
                "gitlab comment",
                "gitlab push",
                "github push",
                RELATED_ACTION,
                READ_MR_ACTION,
                TRANSFER_ACTION,
            ]
            .map(|a| ask(id, a));
            let kept = [
                REPLY_ACTION,
                PACKAGE_ACTION,
                FORWARD_ACTION,
                SETTING_ACTION,
                LEARN_ACTION,
                FLOW_ACTION,
                LESSON_ACTION,
                TIDY_ACTION,
                FLOW_EDIT_ACTION,
                ASK_ACTION,
            ]
            .map(|a| ask(id, a));
            let others = [ask(other, "gitlab comment"), ask(0, "gitlab clone")];
            s.decide(gone[1], true).unwrap();
            // 不是持有的 agent：什麼都不改
            assert!(s.complete(id, "thief", end, "").is_err());
            assert_eq!(status(&s, gone[0]), "pending");
            s.complete(id, "main", end, "").unwrap();
            for ap in gone {
                assert_eq!(status(&s, ap), "expired", "{ap}");
                assert!(s.decide(ap, true).is_err());
            }
            for ap in kept.into_iter().chain(others) {
                assert_eq!(status(&s, ap), "pending", "{ap}");
                s.decide(ap, false).unwrap();
            }
            let events = s.task_events(id, 100).unwrap();
            assert!(events.iter().any(|e| e.2 == format!("approval_revoked {}", gone[0])));
            s.reopen(&Default::default(), id, "user").unwrap();
            s.claim(id, "main").unwrap();
            assert!(s.consume(gone[1], id, "main", "gitlab push", "h").is_err());
            s.cancel(id).unwrap();
        }
    }

    /// 正在送出 (已取用) 時任務結束、取消、轉移或 Agent 刪除，之後確定沒送到：核准不放回，
    /// 重新排入給同一個 agent 也不能用 (繞過)；回覆在任務完成後仍有效，照樣放回；沒有撤銷時放回
    #[test]
    fn approvals_revoked_while_being_sent_are_not_given_back() {
        use crate::commands::daemon::REPLY_ACTION;
        type End = fn(&Store, i64);
        let ends: [(End, &str); 5] = [
            (|s, id| s.complete(id, "main", Status::Failed, "").unwrap(), "approved"),
            (|s, id| s.cancel(id).unwrap(), "expired"),
            (|s, id| s.close(id, "uran", "x").unwrap(), "expired"),
            (|s, id| s.transfer(id, "main", "b", "main").unwrap(), "approved"),
            (
                |s, _| assert_eq!(s.revoke_agent_approvals("MAIN", "user").unwrap(), 0),
                "expired",
            ),
        ];
        for (i, (end, reply_after)) in ends.into_iter().enumerate() {
            let (_t, s) = store();
            let id = s.add("t", "", "user").unwrap();
            s.claim(id, "main").unwrap();
            let sending = |action: &str| {
                let ap = s.request_approval(id, "main", action, "h", "x", "").unwrap();
                s.decide(ap, true).unwrap();
                s.consume(ap, id, "main", action, "h").unwrap();
                ap
            };
            let (back, push, reply) = (sending("gitlab comment"), sending("gitlab push"), sending(REPLY_ACTION));
            assert!(s.untake_approval(back).unwrap(), "{i}: nothing was revoked");
            s.consume(back, id, "main", "gitlab comment", "h").unwrap();
            end(&s, id);
            assert_eq!(status(&s, push), "used", "{i}: history is kept");
            // 任務重新排入、又由同一個 agent claim
            match s.get(id).unwrap().unwrap().status.as_str() {
                "queued" => {
                    s.claim(id, "b").unwrap();
                    s.transfer(id, "b", "main", "b").unwrap();
                    s.claim(id, "main").unwrap();
                }
                "claimed" => {}
                _ => {
                    s.requeue(id, "user").unwrap();
                    s.claim(id, "main").unwrap();
                }
            }
            assert!(!s.untake_approval(push).unwrap(), "{i}");
            assert_eq!(status(&s, push), "expired", "{i}");
            assert!(s.consume(push, id, "main", "gitlab push", "h").is_err(), "{i}");
            let events = s.task_events(id, 100).unwrap();
            assert!(events.iter().any(|e| e.2 == format!("approval_revoked {push}")), "{i}");
            s.untake_approval(reply).unwrap();
            assert_eq!(status(&s, reply), reply_after, "{i}");
            // 已經不是取用中的：不動
            assert!(!s.untake_approval(push).unwrap());
        }
    }

    /// 轉移後原 Agent 要持有任務才能用的核准失效 (不再列在待核准)；套件、回覆等照舊，其他任務的不動
    #[test]
    fn transferring_a_task_revokes_the_approvals_that_need_it() {
        use crate::commands::daemon::{PACKAGE_ACTION, REPLY_ACTION, TRANSFER_ACTION};
        let (_t, s) = store();
        let (id, other) = (s.add("t", "", "user").unwrap(), s.add("o", "", "user").unwrap());
        s.claim(id, "a").unwrap();
        let ask = |task: i64, action: &str| s.request_approval(task, "a", action, "h", "x", "").unwrap();
        let gone = [
            ask(id, "gitlab comment"),
            ask(id, "gitlab push"),
            ask(id, "github push"),
        ];
        let kept = [
            ask(id, PACKAGE_ACTION),
            ask(id, REPLY_ACTION),
            ask(other, "gitlab comment"),
        ];
        s.decide(gone[1], true).unwrap();
        // 不是持有者：不轉移，也不撤銷
        assert!(s.transfer(id, "thief", "b", "thief").is_err());
        assert_eq!(status(&s, gone[0]), "pending");
        // 核准轉移時，套用中的這一筆維持 used
        let by = ask(id, TRANSFER_ACTION);
        s.decide(by, true).unwrap();
        assert!(s.take_approval(by).unwrap());
        s.transfer(id, "a", "b", "user").unwrap();
        assert_eq!(status(&s, by), "used");
        for ap in gone {
            assert_eq!(status(&s, ap), "expired");
            assert!(s.decide(ap, true).is_err());
        }
        for ap in kept {
            assert_eq!(status(&s, ap), "pending");
        }
        s.claim(id, "b").unwrap();
        s.transfer(id, "b", "a", "b").unwrap();
        s.claim(id, "a").unwrap();
        assert!(s.consume(gone[1], id, "a", "gitlab push", "h").is_err(), "back to a");
    }

    /// 任務取消或結束 (close)：等待中與已核准未使用的核准失效 (繞過：取消後核准、取消後使用、送回佇列後使用)
    #[test]
    fn cancelling_a_task_revokes_its_approvals() {
        let (_t, s) = store();
        for close in [false, true] {
            let id = s.add("t", "", "user").unwrap();
            s.claim(id, "main").unwrap();
            let pending = s.request_approval(id, "main", "package", "p", "pkg", "").unwrap();
            let approved = s.request_approval(id, "main", "claim", "c", "claim", "").unwrap();
            s.decide(approved, true).unwrap();
            let used = s.request_approval(id, "main", "read mr", "r", "read", "").unwrap();
            s.decide(used, true).unwrap();
            s.consume(used, id, "main", "read mr", "r").unwrap();
            let free = s.request_approval(0, "main", "comment", "x", "comment", "").unwrap();
            if close {
                s.close(id, "uran", "superseded").unwrap();
            } else {
                s.cancel(id).unwrap();
            }
            assert_eq!(status(&s, pending), "expired");
            assert_eq!(status(&s, approved), "expired");
            assert_eq!(status(&s, used), "used", "history is kept");
            assert_eq!(status(&s, free), "pending", "approvals without a task are not touched");
            assert!(s.decide(pending, true).is_err(), "approve after cancel");
            assert!(
                s.consume(approved, id, "main", "claim", "c").is_err(),
                "use after cancel"
            );
            assert!(s.check_approved(approved, id, "main", "claim", "c").is_err());
            assert!(
                s.approvals(false).unwrap().iter().all(|a| a.task_id != id),
                "not listed"
            );
            assert!(
                s.task_events(id, 100)
                    .unwrap()
                    .iter()
                    .any(|e| e.2 == format!("approval_revoked {pending}"))
            );
            // 送回佇列後也不復活
            s.requeue(id, "user").unwrap();
            assert_eq!(status(&s, approved), "expired");
            assert!(s.consume(approved, id, "main", "claim", "c").is_err());
            s.cancel(id).unwrap();
            s.decide(free, false).unwrap();
        }
        // 舊資料：任務已取消、核准仍是 pending (例如修正前留下的)：不能核准、不能使用
        let id = s.add("t", "", "user").unwrap();
        let ap = s.request_approval(id, "main", "claim", "h", "claim", "").unwrap();
        let ok = s.request_approval(id, "main", "claim", "h2", "claim", "").unwrap();
        s.decide(ok, true).unwrap();
        s.conn_for_tests()
            .execute("UPDATE tasks SET status = 'cancelled' WHERE id = ?1", [id])
            .unwrap();
        assert!(s.decide(ap, true).is_err());
        assert!(s.check_approved(ok, id, "main", "claim", "h2").is_err());
        assert!(s.consume(ok, id, "main", "claim", "h2").is_err());
        // 不存在的任務的核准：一樣拒絕 (fail closed)
        let ghost = s.request_approval(9999, "main", "claim", "g", "claim", "").unwrap();
        assert!(s.decide(ghost, true).is_err());
    }

    /// 核准的有效期從核准時重新起算：第 23 小時才核准，agent 仍有 24 小時
    #[test]
    fn approval_validity_restarts_at_the_decision() {
        let (_t, s) = store();
        let id = s.add("t", "", "user").unwrap();
        let ap = s.request_approval(id, "main", "claim", "h", "claim", "").unwrap();
        let old = time::now_ms() - 23 * 3600 * 1000;
        s.conn_for_tests()
            .execute(
                "UPDATE approvals SET created_ms = ?2, expires_ms = ?3 WHERE id = ?1",
                params![ap, old, old + APPROVAL_TTL_MS],
            )
            .unwrap();
        s.decide(ap, true).unwrap();
        let expires: i64 = s
            .conn_for_tests()
            .query_row("SELECT expires_ms FROM approvals WHERE id = ?1", [ap], |r| r.get(0))
            .unwrap();
        assert!(
            expires >= time::now_ms() + APPROVAL_TTL_MS - 60_000,
            "24 hours from the decision"
        );
        // 2 小時後 (原本的期限已過) 仍可使用
        s.expire_at(time::now_ms() + 2 * 3600 * 1000).unwrap();
        assert_eq!(status(&s, ap), "approved");
        // 核准後 24 小時未使用：過期
        s.expire_at(expires + 1).unwrap();
        assert_eq!(status(&s, ap), "expired");
        // 拒絕不改期限
        let no = s.request_approval(id, "main", "claim", "n", "claim", "").unwrap();
        let before: i64 = s
            .conn_for_tests()
            .query_row("SELECT expires_ms FROM approvals WHERE id = ?1", [no], |r| r.get(0))
            .unwrap();
        s.decide(no, false).unwrap();
        let after: i64 = s
            .conn_for_tests()
            .query_row("SELECT expires_ms FROM approvals WHERE id = ?1", [no], |r| r.get(0))
            .unwrap();
        assert_eq!(before, after);
    }

    /// 結束超過 30 天的核准刪除；進行中任務的、等待中與已核准的保留
    #[test]
    fn finished_approvals_are_pruned() {
        let (_t, s) = store();
        let done = s.add("done", "", "user").unwrap();
        s.claim(done, "main").unwrap();
        let open = s.add("open", "", "user").unwrap();
        let old_ap = s.request_approval(done, "main", "related mrs", "a", "x", "").unwrap();
        s.decide(old_ap, true).unwrap();
        s.record_approval_item(old_ap, "7!1", "ok").unwrap();
        s.consume(old_ap, done, "main", "related mrs", "a").unwrap();
        let kept = s.request_approval(open, "main", "claim", "b", "x", "").unwrap();
        s.decide(kept, false).unwrap();
        let pending = s.request_approval(0, "main", "comment", "c", "x", "").unwrap();
        // 核准的提問一直是 approved：任務結束後也刪除，進行中的保留
        let ask = crate::commands::daemon::ASK_ACTION;
        let [old_ask, live_ask] = [done, open].map(|t| {
            let ap = s.request_approval(t, "main", ask, "q", "x", "").unwrap();
            s.decide(ap, true).unwrap();
            ap
        });
        s.complete(done, "main", Status::Done, "").unwrap();
        let long_ago = time::now_ms() - (APPROVAL_KEEP_DAYS + 1) * time::DAY_MS;
        s.conn_for_tests()
            .execute(
                "UPDATE approvals SET created_ms = ?1, decided_ms = ?1, expires_ms = ?1 + 1",
                [long_ago],
            )
            .unwrap();
        s.expire().unwrap();
        assert!(s.approval(old_ap).unwrap().is_none(), "pruned");
        assert!(s.approval_item(old_ap, "7!1").unwrap().is_none());
        assert_eq!(status(&s, kept), "denied", "the task is still open");
        assert!(s.approval(old_ask).unwrap().is_none(), "an answered question is pruned");
        assert_eq!(status(&s, live_ask), "approved");
        assert!(s.approval(pending).unwrap().is_none(), "expired long ago: pruned");
    }

    /// claim 與消耗核准在同一個交易：核准無效時任務不被 claim；任務已被領取時核准不被用掉
    #[test]
    fn claiming_with_an_approval_is_all_or_nothing() {
        let (_t, s) = store();
        let id = s.add("t", "", "user").unwrap();
        let ap = s.request_approval(id, "main", "claim", "h", "claim", "").unwrap();
        // 還沒核准、hash 不同、別的 agent：都不 claim
        assert!(s.claim_approved(id, "main", ap, "claim", "h").is_err());
        s.decide(ap, true).unwrap();
        assert!(s.claim_approved(id, "main", ap, "claim", "other").is_err());
        assert!(s.claim_approved(id, "other", ap, "claim", "h").is_err());
        let t = s.get(id).unwrap().unwrap();
        assert_eq!((t.status, t.claimed_by), (Status::Queued, None), "not left claimed");
        assert_eq!(status(&s, ap), "approved");
        // 任務已被他人領取：核准留著
        let taken = s.add("t2", "", "user").unwrap();
        let ap2 = s.request_approval(taken, "main", "claim", "h", "claim", "").unwrap();
        s.decide(ap2, true).unwrap();
        s.claim(taken, "other").unwrap();
        assert!(s.claim_approved(taken, "main", ap2, "claim", "h").is_err());
        assert_eq!(status(&s, ap2), "approved");
        // 正常：claim 並用掉
        let t = s.claim_approved(id, "main", ap, "claim", "h").unwrap();
        assert_eq!(t.claimed_by.as_deref(), Some("main"));
        assert_eq!(status(&s, ap), "used");
        let ev: Vec<String> = s.task_events(id, 100).unwrap().into_iter().map(|e| e.2).collect();
        assert!(ev.contains(&"claim".to_string()) && ev.contains(&format!("approval_used {ap}")));
    }

    /// Agent 刪除：它的核准與轉移給它的核准失效；名稱的大小寫變形也算 (繞過：同名重建後使用舊核准)
    #[test]
    fn removed_agents_lose_their_approvals() {
        let (_t, s) = store();
        let id = s.add("t", "", "user").unwrap();
        s.claim(id, "main").unwrap();
        let pending = s
            .request_approval(0, "main", "package", "p", "pkg", "default npm x")
            .unwrap();
        let approved = s.request_approval(id, "main", "read mr", "r", "read", "").unwrap();
        s.decide(approved, true).unwrap();
        let upper = s
            .request_approval(0, "Main", "forward", "f", "fwd", "default 3000")
            .unwrap();
        let to_main = s
            .request_approval(id, "other", "transfer", "t", "transfer", "MAIN")
            .unwrap();
        let others = s
            .request_approval(0, "other", "package", "o", "pkg", "default npm y")
            .unwrap();
        assert_eq!(s.revoke_agent_approvals("main", "cli").unwrap(), 4);
        for ap in [pending, approved, upper, to_main] {
            assert_eq!(status(&s, ap), "expired", "{ap}");
            assert!(s.decide(ap, true).is_err());
        }
        assert_eq!(status(&s, others), "pending");
        // 同名的 Agent 重建：舊的核准用不了
        assert!(s.consume(approved, id, "main", "read mr", "r").is_err());
        assert!(s.check_approved(approved, id, "main", "read mr", "r").is_err());
    }

    /// Agent 改名：提問、用量、Auto 紀錄跟著改名；舊名已核准的核准失效
    #[test]
    fn renaming_moves_history_and_revokes_approvals() {
        let (_t, s) = store();
        let id = s.add("t", "", "user").unwrap();
        s.claim(id, "old").unwrap();
        s.ask(id, "old", "which?").unwrap();
        let ev = UsageEvent {
            kind: "tool".into(),
            tool: Some("Read".into()),
            ..Default::default()
        };
        s.usage_add("old", "", &ev).unwrap();
        s.conn_for_tests()
            .execute(
                "INSERT INTO chat_runs (chat, agent, started_ms) VALUES ('c', 'old', 1)",
                [],
            )
            .unwrap();
        let ended = s.add_for("ended", "", "user", Some("old")).unwrap();
        s.claim(ended, "old").unwrap();
        s.complete(ended, "old", Status::Failed, "x").unwrap();
        let run = s.auto_run_start("old", id, "sess").unwrap();
        s.auto_run_end(run, "done: ok").unwrap();
        let ap = s.request_approval(id, "old", "read mr", "r", "read", "").unwrap();
        s.decide(ap, true).unwrap();
        s.dispatch_add(id, "old", "user").unwrap();
        s.self_tune_add("old", "effort", &"low".into(), &"high".into(), "r", 5)
            .unwrap();
        s.rename_agent("old", "new", "cli").unwrap();
        assert_eq!(s.dispatch_list().unwrap(), [(id, "new".into(), "user".into())]);
        assert_eq!(
            (
                s.self_tunes_since("new", 0).unwrap(),
                s.self_tunes_since("old", 0).unwrap()
            ),
            (1, 0)
        );
        assert_eq!(s.questions(id).unwrap()[0].agent, "new");
        assert_eq!(s.auto_runs(false, 10).unwrap()[0].agent, "new");
        let n: i64 = s
            .conn_for_tests()
            .query_row("SELECT COUNT(*) FROM usage WHERE agent = 'new'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
        let run: String = s
            .conn_for_tests()
            .query_row("SELECT agent FROM chat_runs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(run, "new");
        // 已結束的任務的指定跟著改名，claimed_by 維持舊名；送回佇列後指定給新名稱，同名的新 Agent 不能接
        let t = s.get(ended).unwrap().unwrap();
        assert_eq!(
            (t.claimed_by.as_deref(), t.assignee.as_deref()),
            (Some("old"), Some("new"))
        );
        s.requeue(ended, "user").unwrap();
        s.assign(ended, Some("new"), "user").unwrap();
        assert!(s.claim(ended, "old").is_err());
        s.claim(ended, "new").unwrap();
        // 刪除 Agent：已結束的改為未指派，進行中的不動
        let other = s.add_for("open", "", "user", Some("new")).unwrap();
        s.complete(ended, "new", Status::Done, "x").unwrap();
        s.clear_ended_assignee("new").unwrap();
        let assignee = |id: i64| s.get(id).unwrap().unwrap().assignee;
        assert_eq!((assignee(ended), assignee(other)), (None, Some("new".into())));
        assert_eq!(status(&s, ap), "expired", "a new agent named old cannot use it");
        assert!(s.consume(ap, id, "old", "read mr", "r").is_err());
    }
}

/// WebUI 的唯讀查詢 (任務詳情、auto 的剩餘時間)
impl Store {
    /// 任務最新的 `limit` 筆事件 (舊到新)：(時間 ms, actor, 事件)。事件多的任務截掉的是最舊的
    /// (要查為什麼卡住看的是最近的事件)
    pub fn task_events(&self, task_id: i64, limit: usize) -> Result<Vec<(i64, String, String)>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT ts_ms, actor, event FROM (
                   SELECT id, ts_ms, actor, event FROM events WHERE task_id = ?1 ORDER BY ts_ms DESC, id DESC LIMIT ?2
                 ) ORDER BY ts_ms ASC, id ASC",
            )
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map(params![task_id, limit as i64], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// 任務的事件數
    pub fn task_event_count(&self, task_id: i64) -> Result<u64> {
        self.conn
            .query_row("SELECT COUNT(*) FROM events WHERE task_id = ?1", [task_id], |r| {
                r.get::<_, i64>(0)
            })
            .map(|n| n.max(0) as u64)
            .map_err(|e| self.db(e))
    }

    /// auto 開始這個任務的時間 (`auto start <agent>` 事件，最新的一筆)
    pub fn auto_started_at(&self, task_id: i64, agent: &str) -> Result<Option<i64>> {
        self.conn
            .query_row(
                "SELECT MAX(ts_ms) FROM events WHERE task_id = ?1 AND actor = 'uran' AND event = ?2",
                params![task_id, format!("auto start {agent}")],
                |r| r.get::<_, Option<i64>>(0),
            )
            .map_err(|e| self.db(e))
    }
}

#[cfg(test)]
mod web_query_tests {
    use super::*;

    #[test]
    fn task_events_and_auto_start_times() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Store::open_at(&tmp.path().join("t.db"), None).unwrap();
        let id = s.add("t", "", "user").unwrap();
        s.claim(id, "auto-1").unwrap();
        assert_eq!(s.auto_started_at(id, "auto-1").unwrap(), None);
        s.event(id, "uran", "auto start auto-1").unwrap();
        let ev = s.task_events(id, 100).unwrap();
        assert_eq!(ev.len(), 3, "{ev:?}");
        assert_eq!(ev[2].2, "auto start auto-1");
        assert_eq!(s.auto_started_at(id, "auto-1").unwrap(), Some(ev[2].0));
        // 其他 agent 名稱、其他 actor 不算
        assert_eq!(s.auto_started_at(id, "auto-10").unwrap(), None);
        s.event(id, "main", "auto start auto-2").unwrap();
        assert_eq!(s.auto_started_at(id, "auto-2").unwrap(), None);
        assert!(s.task_events(id + 1, 100).unwrap().is_empty());
        assert_eq!(s.task_event_count(id).unwrap(), 4);
        // 超過上限時留下最新的 (仍是舊到新)
        let last = s.task_events(id, 2).unwrap();
        assert_eq!(
            last.iter().map(|e| e.2.as_str()).collect::<Vec<_>>(),
            ["auto start auto-1", "auto start auto-2"]
        );
    }

    /// 不能決定的核准說明原因；Thread 的任務不能送回佇列時指出在哪裡重新開啟
    #[test]
    fn undecidable_approvals_say_why() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Store::open_at(&tmp.path().join("t.db"), None).unwrap();
        let ask = |task: i64, h: &str| s.request_approval(task, "main", "gitlab comment", h, "x", "").unwrap();
        let why = |id: i64| s.decide(id, true).unwrap_err().0;
        assert!(why(999).contains("does not exist"));
        let a = ask(0, "a");
        s.decide(a, true).unwrap();
        assert!(why(a).contains("has not used it yet"));
        s.use_approval(a).unwrap();
        assert!(why(a).contains("approved and used"));
        let b = ask(0, "b");
        s.decide(b, false).unwrap();
        assert!(why(b).contains("already denied"));
        assert_eq!(s.approval(b).unwrap().unwrap().status, "denied");
        let t = s.add("x", "", "thread").unwrap();
        assert!(s.requeue(t, "user").unwrap_err().0.contains("WebUI"));
    }
}
