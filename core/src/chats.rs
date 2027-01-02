//! WebUI 的對話 (`docs/web/chats.md`)：`chats` 表與事件檔 `state/chats/<id>.jsonl` (滿了換下為 `<id>.<最後的序號>.jsonl`)。
//!
//! - 是 [`Store`] 的子模組 (共用連線與交易)
//! - 事件檔每行一個 [`ChatEvent`]，存入前已遮蔽秘密、換掉看不見的字元、截斷；只由 daemon 附加
//! - claude 的 stream-json 輸出由 [`parse_line`] 轉成事件 (只取文字、tool 呼叫與結果、回合結束)

use std::io::{BufRead, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};
use serde_json::Value;
use uran_web_proto::chats::{ChatEvent, ReplyTo};

use super::host_mail::FarPeer;
use super::{Status, Store};
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::time;

/// 事件檔的資料夾 (`~/.uran/state/chats/`)
pub const DIR: &str = "chats";
/// 單一事件檔的上限：到達後的下一次寫入換新的檔案 ([`make_room`])
pub const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
/// 每段對話的事件檔合計上限：換檔時超過就刪除最舊的檔案 (對話可以一直接著用)
pub const MAX_CHAT_BYTES: u64 = 256 * 1024 * 1024;
/// 所有事件檔合計的上限：超過時刪除最舊的已結束對話
pub const MAX_TOTAL_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// 已結束的對話保留天數，也是沒有活動多久後結束
pub const KEEP_DAYS: i64 = 30;
/// 未結束的對話上限
pub const MAX_OPEN: usize = 200;
/// 單一事件的文字上限 (bytes)
pub const MAX_FIELD: usize = 64 * 1024;
/// 標題的上限 (字元)
pub const MAX_TITLE: usize = 200;
/// 對話清單一次最多的段數
pub const MAX_LIST: usize = 1000;

/// 對話的狀態 (`docs/web/chats.md`「狀態」)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Running,
    Waiting,
    /// 回合中以 `report` 回報 `review_ready`，回合正常結束 (`docs/web/threads.md`「狀態」)
    Review,
    Idle,
    Failed,
    Closed,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Running => "running",
            State::Waiting => "waiting",
            State::Review => "review",
            State::Idle => "idle",
            State::Failed => "failed",
            State::Closed => "closed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "running" => State::Running,
            "waiting" => State::Waiting,
            "review" => State::Review,
            "idle" => State::Idle,
            "failed" => State::Failed,
            "closed" => State::Closed,
            _ => return None,
        })
    }

    /// 回合進行中 (送出、改名、刪除、`uran stop` 都要等它結束)
    pub fn active(self) -> bool {
        matches!(self, State::Running | State::Waiting)
    }

    /// 回合已結束、對話還開著：可以送出下一句、結束 (`idle`、`review`、`failed`)
    pub fn resting(self) -> bool {
        matches!(self, State::Idle | State::Review | State::Failed)
    }
}

/// 狀態轉移
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    /// 開始、送出下一句、Auto 交付任務
    StartTurn,
    /// 有權限詢問
    Ask,
    /// 權限詢問有了回答 (含逾時視為拒絕)
    Answered,
    /// 回合正常結束，或被使用者停止
    TurnDone,
    /// 回合正常結束，回合中回報了 `review_ready`
    TurnReview,
    /// 回合逾時、claude 以非 0 結束、daemon 重啟時還在執行
    TurnFailed,
    /// 封存：使用者封存、Agent 被刪除或改名、30 天沒有活動
    Close,
    /// 取消封存 (使用者)
    Reopen,
}

/// 狀態表 (`docs/web/chats.md`)：不允許的轉移為 `None`
pub fn next(from: State, t: Transition) -> Option<State> {
    use State::*;
    use Transition::*;
    match (from, t) {
        (Idle | Review | Failed, StartTurn) => Some(Running),
        (Running, Ask) => Some(Waiting),
        (Waiting, Answered) => Some(Running),
        (Running | Waiting, TurnDone) => Some(Idle),
        (Running | Waiting, TurnReview) => Some(Review),
        (Running | Waiting, TurnFailed) => Some(Failed),
        (Idle | Review | Failed, Close) => Some(Closed),
        (Closed, Reopen) => Some(Idle),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chat {
    pub id: String,
    pub agent: String,
    pub environment: String,
    /// `web`、`auto`
    pub origin: String,
    pub state: State,
    pub task_id: Option<i64>,
    pub title: String,
    pub turn: i64,
    /// claude 的 session 已建立 (有回合讀到 [`is_init`] 的行)：之後的回合用 `--resume`，之前用 `--session-id`
    pub session_started: bool,
    pub seq: i64,
    pub bytes: i64,
    pub created_ms: i64,
    pub updated_ms: i64,
    /// 曾經處理過不受信任的任務 (或任務已不存在)：之後的回合與任務一律當不受信任，一旦設定就不清除
    pub untrusted: bool,
    /// Thread 的主對話 (`docs/web/threads.md`)
    pub parent: Option<String>,
    /// 最後一次 `report`
    pub report: Option<Report>,
    /// 這個回合回報了 `review_ready`：回合正常結束時進入 `review` (開始下一個回合時清除)
    pub review_pending: bool,
    /// agent 的計畫 ([`Plan`] 的 JSON)
    pub plan: Option<String>,
    /// 最近一個回合實際使用的模型 ([`init_model`])
    pub model: Option<String>,
    /// 這段對話指定的 model (`spawn_thread`、WebUI)：之後的每個回合都用它 (省略時用 Agent 的設定)
    pub turn_model: Option<String>,
    /// 這段對話指定的 effort (同上)
    pub turn_effort: Option<String>,
    /// 上一次帶給 claude 的 `--model`；None 為還沒帶過
    pub passed_model: Option<String>,
    /// Thread 的層數：主對話與一般對話為 0，主對話開的 Thread 為 1 (`docs/web/threads.md`「層數」)
    pub depth: i64,
    /// 有還沒回答的選擇題 (`AskUserQuestion`)：之後沒有使用者訊息，也沒有排入的
    pub asked: bool,
}

/// Thread 以 `report` 回報的內容
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// `review_ready`、`blocked`、`note`
    pub status: String,
    pub summary: String,
    pub ms: i64,
}

/// 標題的來源 ([`Store::chat_set_title`])
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleBy {
    /// agent 以 `set_title` 命名
    Agent,
    /// 使用者在 WebUI 改名
    User,
}

impl TitleBy {
    pub fn as_str(self) -> &'static str {
        match self {
            TitleBy::Agent => "agent",
            TitleBy::User => "user",
        }
    }
}

/// `set_title` 的上限 (字元)
pub const MAX_AGENT_TITLE: usize = 60;

/// `report` 的狀態
pub const REPORT_STATUSES: &[&str] = &["review_ready", "blocked", "note"];
/// `report` 摘要的上限 (字元)
pub const MAX_REPORT: usize = 4000;
/// 設定的 Agent：Thread 的上限取自最上層主對話的 Agent ([`Conduct`])
pub type Agents = std::collections::BTreeMap<String, crate::agents::AgentEntry>;

/// 新的 Thread ([`Store::thread_spawn`])
#[derive(Default)]
pub struct NewThread<'a> {
    pub id: &'a str,
    pub agent: &'a str,
    pub environment: &'a str,
    /// 主對話 (開它的那段對話) 的 id
    pub parent: &'a str,
    pub title: &'a str,
    /// 每個回合的 model、effort (省略時用 Agent 的設定)
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    /// 層數 (主對話開的為 1)
    pub depth: i64,
    /// 這段 Thread 的任務：與 Thread 同一個 transaction 建立，由 Thread 的 Agent claim
    pub task: Option<ThreadTask<'a>>,
}

/// Thread 的任務 (`docs/web/threads.md`「任務」)：來源 `thread`
#[derive(Default)]
pub struct ThreadTask<'a> {
    pub title: &'a str,
    pub body: &'a str,
    /// MR、Issue (oberon 讀到、core 檢查過的)；自訂任務為 None
    pub ext: Option<&'a super::External>,
    pub untrusted: bool,
    /// 開它的對話是 Thread 時，那段 Thread 的任務
    pub parent_task: Option<i64>,
}

/// 往上找最上層主對話的上限 (層數最多 3，多留一些；超過視為資料損壞，拒絕)
const MAX_TREE_WALK: usize = 8;

/// 排入還沒開始的 Thread 回合 (`chat_queue`)：`turn` 為排入時 Thread 的回合數 (之後變了表示已開始過)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedTurn {
    pub id: i64,
    pub thread: String,
    pub parent: String,
    /// 附上的使用者原文 ([`quoted`])
    pub quote: Option<String>,
    pub text: String,
    pub from: String,
    pub turn: i64,
}
/// 一段 Thread 每小時最多送出幾則訊息給其他 Thread
pub const MAX_PEER_PER_HOUR: usize = 30;
/// 一段 Thread 最多累積幾則還沒送達的訊息 (滿了就拒絕新的，不丟舊的)
pub const MAX_PENDING_PEERS: usize = 50;

/// 其他 Thread 送來、還沒送達的訊息
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub id: i64,
    pub from: String,
    pub text: String,
    /// 其他主機的 Thread 寫的
    pub far: Option<FarPeer>,
}

/// 每段主對話累積的通知
pub const MAX_PENDING_WAKES: usize = 50;

use crate::agents::Conduct;

const COLS: &str = "id, agent, environment, origin, state, task_id, title, turn, seq, bytes, created_ms, updated_ms, \
                    session_started, untrusted, parent, report_status, report_summary, report_ms, review_pending, plan, model, \
                    turn_model, turn_effort, depth, passed_model, \
                    asked AND NOT EXISTS (SELECT 1 FROM chat_inbox i WHERE i.chat = chats.id AND i.sender IS NULL)";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Chat> {
    let state: String = r.get(4)?;
    Ok(Chat {
        id: r.get(0)?,
        agent: r.get(1)?,
        environment: r.get(2)?,
        origin: r.get(3)?,
        // 不認得的狀態視為已結束 (fail closed：不能再送出)
        state: State::parse(&state).unwrap_or(State::Closed),
        task_id: r.get(5)?,
        title: r.get(6)?,
        turn: r.get(7)?,
        seq: r.get(8)?,
        bytes: r.get(9)?,
        created_ms: r.get(10)?,
        updated_ms: r.get(11)?,
        session_started: r.get::<_, i64>(12)? != 0,
        untrusted: r.get::<_, i64>(13)? != 0,
        parent: r.get(14)?,
        report: match (
            r.get::<_, Option<String>>(15)?,
            r.get::<_, Option<String>>(16)?,
            r.get::<_, Option<i64>>(17)?,
        ) {
            (Some(status), Some(summary), Some(ms)) => Some(Report { status, summary, ms }),
            _ => None,
        },
        review_pending: r.get::<_, i64>(18)? != 0,
        plan: r.get(19)?,
        model: r.get(20)?,
        turn_model: r.get(21)?,
        turn_effort: r.get(22)?,
        passed_model: r.get(24)?,
        depth: r.get(23)?,
        asked: r.get::<_, i64>(25)? != 0,
    })
}

/// 新對話的標題：第一句或任務標題的第一行，最多 [`MAX_TITLE`] 個字元
pub fn title_of(s: &str) -> String {
    let line = s.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    super::clean_preview(line, MAX_TITLE)
}

impl Store {
    /// 新對話 (狀態 `idle`，由呼叫端接著開始第一個回合)。來源為 `web` 時，未結束的 `web` 對話達 [`MAX_OPEN`] 就拒絕
    /// (Auto 的對話不受限：每次執行一段，由清理在 [`KEEP_DAYS`] 天後關閉)
    pub fn chat_create(
        &self,
        id: &str,
        agent: &str,
        environment: &str,
        origin: &str,
        task_id: Option<i64>,
        title: &str,
    ) -> Result<Chat> {
        self.immediate(|| {
            if origin == "web" && self.chats_open_web()? >= MAX_OPEN {
                return Err(Error::new(format!(
                    "there are already {MAX_OPEN} open chats; close some first"
                )));
            }
            let now = time::now_ms();
            self.conn
                .execute(
                    // 任務不存在或不受信任時，對話一開始就是不受信任
                    "INSERT INTO chats (id, agent, environment, origin, state, task_id, title, created_ms, updated_ms, untrusted)
                     VALUES (?1, ?2, ?3, ?4, 'idle', ?5, ?6, ?7, ?7, ?5 IS NOT NULL AND NOT EXISTS (
                         SELECT 1 FROM tasks WHERE id = ?5 AND untrusted = 0))",
                    params![id, agent, environment, origin, task_id, title_of(title), now],
                )
                .map_err(|e| self.db(e))?;
            Ok(())
        })?;
        self.chat(id)?.ok_or_else(|| Error::new("chat was not created"))
    }

    /// 這個回合的 session (`URAN_SESSION`)：核准後自動接續時以它找出請求核准的回合
    pub fn chat_set_session(&self, id: &str, session: &str) -> Result<()> {
        self.conn
            .execute("UPDATE chats SET last_session = ?2 WHERE id = ?1", params![id, session])
            .map_err(|e| self.db(e))?;
        Ok(())
    }

    /// 使用者停止了回合：清除 session，之後才決定的核准不自動接續
    pub fn chat_clear_session(&self, id: &str) -> Result<()> {
        self.conn
            .execute("UPDATE chats SET last_session = NULL WHERE id = ?1", params![id])
            .map_err(|e| self.db(e))?;
        Ok(())
    }

    /// 回合已結束 (`idle`、`failed`)、記有最後一個回合 session 的對話：(對話, session, 已接續過的最大核准編號)
    pub fn chats_after_turn(&self) -> Result<Vec<(Chat, String, i64)>> {
        self.sessions_where("state IN ('idle','review','failed')")
    }

    fn sessions_where(&self, cond: &str) -> Result<Vec<(Chat, String, i64)>> {
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT {COLS}, last_session, notified_approval FROM chats
                 WHERE {cond} AND last_session IS NOT NULL"
            ))
            .map_err(|e| self.db(e))?;
        // COLS 之後的兩欄
        let n = COLS.split(',').count();
        let rows = stmt
            .query_map([], |r| Ok((row(r)?, r.get(n)?, r.get(n + 1)?)))
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// 記有回合 session 的對話，不論狀態 (含執行中、等你回答)：內容同 [`Store::chats_after_turn`]
    pub fn chats_with_session(&self) -> Result<Vec<(Chat, String, i64)>> {
        self.sessions_where("TRUE")
    }

    /// 最後一個回合的 session 與已接續過的最大核准編號；使用者停止了那個回合 (或還沒有回合) 時為 None
    pub fn chat_last_session(&self, id: &str) -> Result<Option<(String, i64)>> {
        self.conn
            .query_row(
                "SELECT last_session, notified_approval FROM chats WHERE id = ?1 AND last_session IS NOT NULL",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| self.db(e))
    }

    /// 記下已接續到哪個核准 (只往上，`notified_approval` 不會變小)：回傳是否由這次更新 (同時只有一個接續)
    pub fn chat_notified(&self, id: &str, approval: i64) -> Result<bool> {
        let n = self
            .conn
            .execute(
                "UPDATE chats SET notified_approval = ?2 WHERE id = ?1 AND notified_approval < ?2",
                params![id, approval],
            )
            .map_err(|e| self.db(e))?;
        Ok(n == 1)
    }

    /// 來源為 `web` 的未結束對話數 ([`MAX_OPEN`] 的對象)
    pub fn chats_open_web(&self) -> Result<usize> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM chats WHERE state != 'closed' AND origin = 'web'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n.max(0) as usize)
            .map_err(|e| self.db(e))
    }

    /// claude 的 session 已建立
    pub fn chat_session_started(&self, id: &str) -> Result<()> {
        self.conn
            .execute("UPDATE chats SET session_started = 1 WHERE id = ?1", [id])
            .map(drop)
            .map_err(|e| self.db(e))
    }

    pub fn chat(&self, id: &str) -> Result<Option<Chat>> {
        self.conn
            .query_row(&format!("SELECT {COLS} FROM chats WHERE id = ?1"), [id], row)
            .optional()
            .map_err(|e| self.db(e))
    }

    /// 固定條件的查詢 (`cond` 只由這個檔案傳入常數)
    fn chats_where(&self, cond: &'static str) -> Result<Vec<Chat>> {
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT {COLS} FROM chats WHERE {cond}"))
            .map_err(|e| self.db(e))?;
        let rows = stmt.query_map([], row).map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// 對話清單，最近有活動的在前；`all` 含 `closed`。最多 [`MAX_LIST`] 段
    pub fn chats(&self, all: bool, limit: usize) -> Result<Vec<Chat>> {
        Ok(self.chats_page(all, limit)?.0)
    }

    /// [`Store::chats`]，第二個值是還有更多 (超過 `limit` 段)
    pub fn chats_page(&self, all: bool, limit: usize) -> Result<(Vec<Chat>, bool)> {
        let limit = limit.min(MAX_LIST);
        // 全部：未封存的在前 (封存的多時也不會擠掉很久沒有活動的未封存對話)；大廳的不擠掉其他未封存的 (側欄不列它們)
        let filter = if all { "" } else { "AND state != 'closed'" };
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT {COLS} FROM chats WHERE origin != 'host' {filter} ORDER BY CASE WHEN state = 'closed' THEN 2 WHEN origin = 'lobby' THEN 1 ELSE 0 END, updated_ms DESC, id LIMIT {}",
                limit + 1
            ))
            .map_err(|e| self.db(e))?;
        let rows = stmt.query_map([], row).map_err(|e| self.db(e))?;
        let mut list: Vec<Chat> = rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))?;
        let more = list.len() > limit;
        list.truncate(limit);
        list.sort_by_key(|c| (c.state == State::Closed, std::cmp::Reverse(c.updated_ms)));
        Ok((list, more))
    }

    /// 狀態轉移：目前的狀態不允許時拒絕 (同一個交易內讀取再寫入)。`StartTurn` 時回合數加一
    pub fn chat_transition(&self, id: &str, t: Transition) -> Result<Chat> {
        self.immediate(|| self.transition_row(id, t))?;
        self.chat(id)?.ok_or_else(|| Error::new("no such chat"))
    }

    /// 開始回合 ([`Transition::StartTurn`])。`queued` 為主對話排入的那一句；其他的在有排入時拒絕
    /// (先開始會讓排入的那句以為已經開始過)。檢查與轉移在同一個 transaction
    pub fn chat_start_turn(&self, id: &str, queued: bool) -> Result<Chat> {
        self.immediate(|| {
            if !queued && self.thread_is_queued(id)? {
                return Err(Error::new(
                    "a message from the coordinator chat is starting; try again after that turn",
                ));
            }
            // 開始前被取消 (停止、封存)：同一個 transaction 檢查，取消後不會再開始
            if queued && !self.thread_is_queued(id)? {
                return Err(Error::new("the queued message was cancelled"));
            }
            self.transition_row(id, Transition::StartTurn)
        })?;
        self.chat(id)?.ok_or_else(|| Error::new("no such chat"))
    }

    /// [`Store::chat_transition`] 的檢查與轉移 (在呼叫端的 transaction 內)
    fn transition_row(&self, id: &str, t: Transition) -> Result<()> {
        let c = self.chat(id)?.ok_or_else(|| Error::new("no such chat"))?;
        let to = next(c.state, t)
            .ok_or_else(|| Error::new(format!("the chat is {}; it cannot {}", c.state.as_str(), describe(t))))?;
        let start = t == Transition::StartTurn;
        if start && c.origin == "host" {
            return Err(Error::new("this chat runs on another host"));
        }
        let turn = c.turn + i64::from(start);
        self.conn
            .execute(
                "UPDATE chats SET state = ?2, turn = ?3, updated_ms = ?4,
                     review_pending = CASE WHEN ?5 THEN 0 ELSE review_pending END WHERE id = ?1",
                params![id, to.as_str(), turn, time::now_ms(), start],
            )
            .map_err(|e| self.db(e))?;
        if t == Transition::TurnFailed {
            self.confirm_turn_failed(id, turn)?;
        }
        self.chat_run_mark(&c, t)
    }

    /// 回合的執行時間 (`chat_runs`)：`StartTurn` 開一段 (先結束沒有結束的)，回合結束時結束
    fn chat_run_mark(&self, c: &Chat, t: Transition) -> Result<()> {
        let now = time::now_ms();
        let end = matches!(
            t,
            Transition::StartTurn | Transition::TurnDone | Transition::TurnReview | Transition::TurnFailed
        );
        if end {
            self.conn
                .execute(
                    "UPDATE chat_runs SET ended_ms = MAX(?2, started_ms) WHERE chat = ?1 AND ended_ms IS NULL",
                    params![c.id, now],
                )
                .map_err(|e| self.db(e))?;
        }
        if t == Transition::StartTurn {
            // 留 USAGE_DAYS 天 (同用量)
            self.conn
                .execute(
                    "DELETE FROM chat_runs WHERE ended_ms < ?1",
                    [now - crate::tasks::USAGE_DAYS * time::DAY_MS],
                )
                .map_err(|e| self.db(e))?;
            self.conn
                .execute(
                    "INSERT INTO chat_runs (chat, agent, started_ms) VALUES (?1, ?2, ?3)",
                    params![c.id, c.agent, now],
                )
                .map_err(|e| self.db(e))?;
        }
        Ok(())
    }

    /// 取消封存 (`closed` → `idle`)：Agent 被刪除或改名過 (`orphaned`)、WebUI 未封存的對話達 [`MAX_OPEN`]、
    /// Thread 的主對話已封存或未封存的 Thread 達 `max_threads` 時拒絕 (檢查與轉移在同一個 transaction)
    pub fn chat_reopen(&self, agents: &Agents, id: &str) -> Result<Chat> {
        self.immediate(|| self.chat_reopen_row(agents, id))?;
        self.chat(id)?.ok_or_else(|| Error::new("no such chat"))
    }

    /// 能不能取消封存；不能時回原因
    pub fn chat_reopen_check(&self, agents: &Agents, id: &str) -> Result<()> {
        let c = self.chat(id)?.ok_or_else(|| Error::new("no such chat"))?;
        if c.state != State::Closed {
            return Err(Error::new(format!(
                "the chat is {}; it is not archived",
                c.state.as_str()
            )));
        }
        let orphaned: bool = self
            .conn
            .query_row("SELECT orphaned != 0 FROM chats WHERE id = ?1", params![id], |r| {
                r.get(0)
            })
            .map_err(|e| self.db(e))?;
        if orphaned {
            return Err(Error::new(
                "its agent was deleted or renamed after it started; it cannot be unarchived",
            ));
        }
        if c.origin == "web" && self.chats_open_web()? >= MAX_OPEN {
            return Err(Error::new(format!(
                "there are already {MAX_OPEN} open chats; archive some first"
            )));
        }
        if let Some(p) = &c.parent
            && self.chat(p)?.is_none_or(|p| p.state == State::Closed)
        {
            return Err(Error::new("its coordinator is archived; unarchive it first"));
        }
        if let Some(p) = &c.parent {
            let max = self.conduct(agents, p)?.max_threads;
            if self.thread_counts(p)?.0 >= max.into() {
                return Err(Error::new(format!(
                    "its coordinator already has {max} open threads; archive some first"
                )));
            }
        }
        Ok(())
    }

    /// [`Store::chat_reopen`] 的檢查與轉移 (在呼叫端的 transaction 內)
    fn chat_reopen_row(&self, agents: &Agents, id: &str) -> Result<()> {
        self.chat_reopen_check(agents, id)?;
        // 使用者要留著的：排程不再自動封存它
        self.user_spoke(id)?;
        self.conn
            .execute(
                "UPDATE chats SET state = 'idle', closed_from = NULL, updated_ms = ?2 WHERE id = ?1 AND state = 'closed'",
                params![id, time::now_ms()],
            )
            .map_err(|e| self.db(e))?;
        Ok(())
    }

    /// 回合處理的任務 (立即開始時)。任務不存在或不受信任時設定 `untrusted` (已設定的不清除：換成受信任的任務也一樣)
    pub fn chat_set_task(&self, id: &str, task_id: i64) -> Result<()> {
        self.conn
            .execute(
                "UPDATE chats SET task_id = ?2, untrusted = (untrusted != 0 OR NOT EXISTS (
                     SELECT 1 FROM tasks WHERE id = ?2 AND untrusted = 0))
                 WHERE id = ?1",
                params![id, task_id],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 事件檔附加後的序號與大小 (含換下來的)
    pub fn chat_appended(&self, id: &str, seq: i64, bytes: i64) -> Result<()> {
        self.conn
            .execute(
                "UPDATE chats SET seq = ?2, bytes = ?3, updated_ms = ?4 WHERE id = ?1",
                params![id, seq, bytes, time::now_ms()],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 對話紀錄多了選擇題 (`true`) 或下一句 (`false`)
    pub fn chat_asked(&self, id: &str, asked: bool) -> Result<()> {
        self.conn
            .execute(
                "UPDATE chats SET asked = ?2 WHERE id = ?1 AND asked != ?2",
                params![id, asked],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 把 `updated_ms` 改回 `ms` (之後沒有別的更新時)：配額續跑放棄或取消的通知不算對話的活動，
    /// 核准的接續仍以回合結束的時間判斷 (`web_chats::continue_after_approvals`)
    pub fn chat_restore_updated(&self, id: &str, ms: i64, after: i64) -> Result<()> {
        self.conn
            .execute(
                "UPDATE chats SET updated_ms = ?2 WHERE id = ?1 AND updated_ms >= ?3",
                params![id, ms, after],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 換下來的事件檔少了 (負數) 或多了 `delta` bytes (不算活動，`updated_ms` 不變)。只加減，不改成實際的大小：
    /// 紀錄落後檔案時 (還原過 tasks.db) 仍要看得出不同，下次附加才會接在檔案的最後一個序號之後
    pub fn chat_add_bytes(&self, id: &str, delta: i64) -> Result<()> {
        self.conn
            .execute(
                "UPDATE chats SET bytes = MAX(bytes + ?2, 0) WHERE id = ?1",
                params![id, delta],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 所有對話的 id，與它們的事件檔合計大小
    pub fn chats_size(&self) -> Result<(Vec<String>, u64)> {
        let list = self.chats_where("1 = 1")?;
        let bytes = list.iter().map(|c| c.bytes.max(0) as u64).sum();
        Ok((list.into_iter().map(|c| c.id).collect(), bytes))
    }

    /// 這個 Agent 有回合在執行
    pub fn agent_running(&self, agent: &str) -> Result<bool> {
        self.conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM chats WHERE agent = ?1 AND state IN ('running', 'waiting'))",
                [agent],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))
    }

    /// daemon 重啟：上一個 daemon 留下的回合 (`running`、`waiting`) 改為 `failed`，回傳這些對話
    pub fn chats_interrupted(&self) -> Result<Vec<Chat>> {
        let list: Vec<Chat> = self.chats_where("state IN ('running', 'waiting')")?;
        for c in &list {
            self.chat_transition(&c.id, Transition::TurnFailed)?;
        }
        self.confirm_interrupted()?;
        Ok(list)
    }

    /// 主對話已封存 (daemon 封存的：Agent 被刪除或改名、太久沒有活動)：回合已結束的 Thread 一併封存，
    /// 丟棄主對話累積的通知與排入的回合 (同使用者封存主對話)
    fn close_orphan_threads(&self) -> Result<()> {
        let closed = "SELECT id FROM chats WHERE state = 'closed'";
        // 下層的 Thread 也一樣 (每一輪往下一層)
        for _ in 0..MAX_TREE_WALK {
            let n = self
                .conn
                .execute(
                    &format!(
                        "UPDATE chats SET state = 'closed', updated_ms = ?1 WHERE state IN ('idle', 'review', 'failed') AND parent IN ({closed})"
                    ),
                    [time::now_ms()],
                )
                .map_err(|e| self.db(e))?;
            if n == 0 {
                break;
            }
        }
        for sql in [
            format!("DELETE FROM chat_wakes WHERE delivered_ms IS NULL AND chat IN ({closed}) AND ?1 IS NOT NULL"),
            format!("DELETE FROM chat_queue WHERE parent IN ({closed}) AND ?1 IS NOT NULL"),
        ] {
            self.conn.execute(&sql, [time::now_ms()]).map_err(|e| self.db(e))?;
        }
        Ok(())
    }

    /// Agent 被刪除或改名：它的對話 (回合已結束的) 改為 `closed`；所有對話 (含已封存與回合進行中的) 標上 `orphaned`，
    /// 之後不能取消封存 (同名的新 Agent 不會接手舊對話)。回傳改為 `closed` 的數量
    pub fn chats_close_agent(&self, agent: &str) -> Result<usize> {
        self.immediate(|| {
            let n = self
                .conn
                .execute(
                    "UPDATE chats SET state = 'closed', updated_ms = ?2 WHERE agent = ?1 AND state IN ('idle', 'review', 'failed')",
                    params![agent, time::now_ms()],
                )
                .map_err(|e| self.db(e))?;
            self.conn
                .execute("UPDATE chats SET orphaned = 1 WHERE agent = ?1", params![agent])
                .map_err(|e| self.db(e))?;
            self.close_orphan_threads()?;
            Ok(n)
        })
    }

    /// Auto 的執行記下它的對話
    pub fn auto_run_chat(&self, run: i64, chat: &str) -> Result<()> {
        self.conn
            .execute("UPDATE auto_runs SET chat_id = ?2 WHERE id = ?1", params![run, chat])
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// Environment 改名：它的對話跟著改 (接續的回合在新名稱的 Environment 執行；agent home 是共用的，claude 的對話歷史還在)
    pub fn chats_rename_environment(&self, old: &str, new: &str) -> Result<usize> {
        self.conn
            .execute(
                "UPDATE chats SET environment = ?2 WHERE environment = ?1",
                params![old, new],
            )
            .map_err(|e| self.db(e))
    }

    /// 清理 (`docs/web/chats.md`「設定與資料」)：
    /// 1. 沒有活動 [`KEEP_DAYS`] 天的 `idle`、`failed` 改為 `closed` (最後活動改為現在：從結束起再保留 [`KEEP_DAYS`] 天)；
    ///    還在盯 MR 的不算 (一直沒有變動是正常的)
    /// 2. 刪除 `closed` 滿 [`KEEP_DAYS`] 天的
    /// 3. 合計超過 `max_total` 時依最後活動由舊到新刪除 `closed` 的；仍超過時再刪除 `idle`、`failed` 的 (回合進行中的不刪)
    ///
    /// 刪除的對話，Auto 執行紀錄的 `chat_id` 一併清除；Thread 還沒結束的任務依封存的規則結束。回傳刪除的 id (呼叫端刪除事件檔)
    pub fn chats_prune(&self, now_ms: i64, max_total: u64) -> Result<Vec<String>> {
        let cutoff = now_ms - KEEP_DAYS * 86_400_000;
        self.immediate(|| {
            self.conn
                .execute(
                    "UPDATE chats SET state = 'closed', updated_ms = ?2 WHERE state IN ('idle', 'review', 'failed') AND updated_ms < ?1
                         AND id NOT IN (SELECT chat FROM schedules WHERE kind = 'watch' AND state = 'active' AND chat IS NOT NULL)",
                    params![cutoff, now_ms],
                )
                .map_err(|e| self.db(e))?;
            self.close_orphan_threads()?;
            let total: i64 = self
                .conn
                .query_row("SELECT COALESCE(SUM(bytes), 0) FROM chats", [], |r| r.get(0))
                .map_err(|e| self.db(e))?;
            let mut total = total.max(0) as u64;
            let mut gone = Vec::new();
            // 由舊到新，不設筆數上限 (最舊的要最先刪)；已結束的先刪
            let closed = self.chats_where("state = 'closed' ORDER BY updated_ms, id")?;
            let open = self.chats_where("state IN ('idle', 'review', 'failed') ORDER BY updated_ms, id")?;
            for c in closed {
                if c.updated_ms < cutoff || total > max_total {
                    total = total.saturating_sub(c.bytes.max(0) as u64);
                    gone.push(c.id);
                }
            }
            for c in open {
                if total <= max_total {
                    break;
                }
                total = total.saturating_sub(c.bytes.max(0) as u64);
                gone.push(c.id);
            }
            for id in &gone {
                self.thread_task_end_deleted(id)?;
                self.confirm_keep_title(id)?;
                self.conn
                    .execute("DELETE FROM chats WHERE id = ?1", [id])
                    .map_err(|e| self.db(e))?;
                self.conn
                    .execute("UPDATE auto_runs SET chat_id = NULL WHERE chat_id = ?1", [id])
                    .map_err(|e| self.db(e))?;
                self.scan_release(id)?;
                self.conn
                    .execute("DELETE FROM chat_wakes WHERE chat = ?1", [id])
                    .map_err(|e| self.db(e))?;
                self.conn
                    .execute("DELETE FROM chat_peers WHERE chat = ?1 OR from_chat = ?1", [id])
                    .map_err(|e| self.db(e))?;
                self.conn
                    .execute("DELETE FROM chat_queue WHERE thread = ?1 OR parent = ?1", [id])
                    .map_err(|e| self.db(e))?;
                self.conn
                    .execute("DELETE FROM chat_inbox WHERE chat = ?1", [id])
                    .map_err(|e| self.db(e))?;
                self.talk_reset(id)?;
                self.conn
                    .execute("DELETE FROM host_chats WHERE chat = ?1", [id])
                    .map_err(|e| self.db(e))?;
                self.conn
                    .execute("DELETE FROM chat_said WHERE chat = ?1", [id])
                    .map_err(|e| self.db(e))?;
            }
            self.confirm_prune(now_ms)?;
            self.review_prune(now_ms)?;
            // 送達過的通知只用來算每小時的喚醒數：保留一天
            self.conn
                .execute(
                    "DELETE FROM chat_wakes WHERE delivered_ms IS NOT NULL AND delivered_ms < ?1",
                    [now_ms - 86_400_000],
                )
                .map_err(|e| self.db(e))?;
            self.conn
                .execute(
                    "DELETE FROM chat_peers WHERE delivered_ms IS NOT NULL AND ABS(delivered_ms) < ?1",
                    [now_ms - 86_400_000],
                )
                .map_err(|e| self.db(e))?;
            Ok(gone)
        })
    }
}

/// Thread 與喚醒 (`docs/web/threads.md`)
impl Store {
    /// 對話所屬的樹的 [`Conduct`]：最上層主對話的 Agent 的設定；Agent 已不在設定時為預設
    pub fn conduct(&self, agents: &Agents, chat: &str) -> Result<Conduct> {
        let root = self.chat_root(chat)?;
        Ok(self.agent_of(agents, &root)?.map(|a| a.conduct).unwrap_or_default())
    }

    /// `active` 段 Thread 進行中 (含排入的) 達 `max_active` 時拒絕
    fn active_limit(&self, agents: &Agents, parent: &str, active: usize) -> Result<()> {
        let max = self.conduct(agents, parent)?.max_active;
        if active >= max.into() {
            return Err(Error::new(format!(
                "{max} threads of this chat are running (conduct.max_active); wait for one to end"
            )));
        }
        Ok(())
    }

    /// `parent` 還能多一段進行中的 Thread：主對話與整棵樹都未達上限
    pub fn turn_limits(&self, agents: &Agents, parent: &str) -> Result<()> {
        let active = self.thread_counts(parent)?.1 + self.thread_queued(parent)?;
        self.active_limit(agents, parent, active)?;
        self.tree_limit(agents, parent)
    }

    /// 主對話還能開 Thread：未結束的 Thread 達 `max_threads`、回合進行中 (含 `queued` 段排入還沒開始的) 達
    /// `max_active`、WebUI 未結束的對話達 [`MAX_OPEN`] 時拒絕
    pub fn thread_limits(&self, agents: &Agents, parent: &str, queued: usize) -> Result<()> {
        let (open, active) = self.thread_counts(parent)?;
        let queued = queued + self.thread_queued(parent)?;
        let max = self.conduct(agents, parent)?.max_threads;
        if open >= max.into() {
            return Err(Error::new(format!(
                "this chat already has {max} open threads (conduct.max_threads); close some first"
            )));
        }
        self.active_limit(agents, parent, active + queued)?;
        if self.chats_open_web()? >= MAX_OPEN {
            return Err(Error::new(format!(
                "there are already {MAX_OPEN} open chats; close some first"
            )));
        }
        Ok(())
    }

    /// 新的 Thread (狀態 `idle`，由呼叫端開始第一個回合)；上限見 [`Store::thread_limits`]
    #[cfg(test)]
    pub fn thread_create(
        &self,
        id: &str,
        agent: &str,
        environment: &str,
        parent: &str,
        title: &str,
        queued: usize,
    ) -> Result<Chat> {
        self.immediate(|| {
            self.thread_limits(&Agents::new(), parent, queued)?;
            let now = time::now_ms();
            self.conn
                .execute(
                    "INSERT INTO chats (id, agent, environment, origin, state, title, created_ms, updated_ms, parent)
                     VALUES (?1, ?2, ?3, 'web', 'idle', ?4, ?5, ?5, ?6)",
                    params![id, agent, environment, title_of(title), now, parent],
                )
                .map_err(|e| self.db(e))?;
            Ok(())
        })?;
        self.chat(id)?.ok_or_else(|| Error::new("chat was not created"))
    }

    /// 主對話未結束的 Thread 數與回合進行中的 Thread 數
    pub fn thread_counts(&self, parent: &str) -> Result<(usize, usize)> {
        self.conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(state IN ('running', 'waiting')), 0)
                 FROM chats WHERE parent = ?1 AND state != 'closed'",
                [parent],
                |r| Ok((r.get::<_, i64>(0)?.max(0) as usize, r.get::<_, i64>(1)?.max(0) as usize)),
            )
            .map_err(|e| self.db(e))
    }

    /// 每段主對話開過的 Thread 數 (含已結束的)
    pub fn thread_totals(&self) -> Result<std::collections::HashMap<String, u32>> {
        let mut stmt = self
            .conn
            .prepare("SELECT parent, COUNT(*) FROM chats WHERE parent IS NOT NULL GROUP BY parent")
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?.clamp(0, i64::from(u32::MAX)) as u32,
                ))
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// 主對話的所有 Thread (含已結束的)，最近有活動的在前
    pub fn threads(&self, parent: &str) -> Result<Vec<Chat>> {
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT {COLS} FROM chats WHERE parent = ?1 ORDER BY updated_ms DESC, id"
            ))
            .map_err(|e| self.db(e))?;
        let rows = stmt.query_map([parent], row).map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// agent 的計畫 ([`Plan`] 的 JSON；不更新 `updated_ms`：不是對話的活動)
    pub fn chat_set_plan(&self, id: &str, plan: &str) -> Result<()> {
        self.conn
            .execute("UPDATE chats SET plan = ?2 WHERE id = ?1", params![id, plan])
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 記下回合實際使用的模型 (不更新 `updated_ms`)。`chosen` 是回合開始時對話指定的模型：
    /// 開始之後已改成別的就不記，畫面留著接下來要用的
    pub fn chat_set_model(&self, id: &str, model: &str, chosen: Option<&str>) -> Result<()> {
        self.conn
            .execute(
                "UPDATE chats SET model = ?2 WHERE id = ?1 AND turn_model IS ?3",
                params![id, model, chosen],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 記下帶給 claude 的 `--model` (不更新 `updated_ms`)
    pub fn chat_set_passed_model(&self, id: &str, model: &str) -> Result<()> {
        self.conn
            .execute("UPDATE chats SET passed_model = ?2 WHERE id = ?1", params![id, model])
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 改之後的回合用的模型、effort：`None` 不變，`Some(None)` 為 Agent 的設定 (不更新 `updated_ms`)。
    /// 改模型時清掉上一個回合實際使用的，畫面才會顯示接下來要用的
    pub fn chat_set_turn(&self, id: &str, model: Option<Option<&str>>, effort: Option<Option<&str>>) -> Result<()> {
        self.immediate(|| {
            if let Some(m) = model {
                self.conn
                    .execute(
                        "UPDATE chats SET turn_model = ?2, model = NULL WHERE id = ?1 AND turn_model IS NOT ?2",
                        params![id, m],
                    )
                    .map_err(|e| self.db(e))?;
            }
            if let Some(e) = effort {
                self.conn
                    .execute("UPDATE chats SET turn_effort = ?2 WHERE id = ?1", params![id, e])
                    .map_err(|e| self.db(e))?;
            }
            Ok(())
        })
    }

    /// 改標題 (不更新 `updated_ms`)。`by` 為 `user` 時一律套用；`agent` 時使用者改過的不覆蓋。
    /// 回傳是否套用 (對話不存在時為錯誤)
    pub fn chat_set_title(&self, id: &str, title: &str, by: TitleBy) -> Result<bool> {
        let by = by.as_str();
        let n = self
            .conn
            .execute(
                "UPDATE chats SET title = ?2, title_by = ?3 WHERE id = ?1 AND (?3 = 'user' OR title_by <> 'user')",
                params![id, title, by],
            )
            .map_err(|e| self.db(e))?;
        if n > 0 {
            return Ok(true);
        }
        match self.chat(id)? {
            Some(_) => Ok(false),
            None => Err(Error::new(format!("chat {id} does not exist"))),
        }
    }

    /// Thread 的回報：`review_ready` 時這個回合正常結束後進入 `review`；之後又回報 `blocked` 時不進入
    pub fn chat_report(&self, id: &str, status: &str, summary: &str) -> Result<()> {
        self.conn
            .execute(
                "UPDATE chats SET report_status = ?2, report_summary = ?3, report_ms = ?4,
                     review_pending = CASE ?2 WHEN 'review_ready' THEN 1 WHEN 'blocked' THEN 0 ELSE review_pending END,
                     updated_ms = ?4
                 WHERE id = ?1",
                params![id, status, summary, time::now_ms()],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 結束主對話：回合已結束的 Thread 一併結束 (回合進行中的留著)，下層的 Thread 也一樣 (遞迴：只往下結束已結束的那層的
    /// Thread)。回傳結束的 Thread 數
    pub fn threads_close(&self, parent: &str) -> Result<usize> {
        let mut total = 0;
        let mut level = vec![parent.to_string()];
        for _ in 0..MAX_TREE_WALK {
            let mut next = Vec::new();
            for p in &level {
                let mut st = self
                    .conn
                    .prepare(
                        "UPDATE chats SET state = 'closed', updated_ms = ?2
                         WHERE parent = ?1 AND state IN ('idle', 'review', 'failed') RETURNING id",
                    )
                    .map_err(|e| self.db(e))?;
                let ids = st
                    .query_map(params![p, time::now_ms()], |r| r.get::<_, String>(0))
                    .map_err(|e| self.db(e))?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(|e| self.db(e))?;
                next.extend(ids);
            }
            if next.is_empty() {
                break;
            }
            total += next.len();
            level = next;
        }
        Ok(total)
    }

    /// 這個回合 (`since_ms` 起) 省略摘要的 `report`：補上摘要
    pub fn chat_report_fill(&self, id: &str, summary: &str, since_ms: i64) -> Result<()> {
        self.conn
            .execute(
                "UPDATE chats SET report_summary = ?2 WHERE id = ?1 AND report_summary = '' AND report_ms >= ?3",
                params![id, summary, since_ms],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 開新的 Thread 並排入第一個回合，有 `task` 時一併建立任務並由 Thread 的 Agent claim
    /// (同一個 transaction：上限見 [`Store::thread_limits`] 與 [`Store::tree_limit`]，排入的算進行中；
    /// 任何一步失敗時都不留下)
    pub fn thread_spawn<'a>(
        &self,
        agents: &Agents,
        t: &NewThread,
        said: impl Into<Relay<'a>>,
        from: &str,
    ) -> Result<Chat> {
        let said = said.into();
        let task = self.immediate(|| {
            self.thread_limits(agents, t.parent, 0)?;
            self.tree_limit(agents, t.parent)?;
            let now = time::now_ms();
            let task = match &t.task {
                Some(k) => Some(self.thread_task_insert(t, k, now)?),
                None => None,
            };
            self.conn
                .execute(
                    "INSERT INTO chats (id, agent, environment, origin, state, title, created_ms, updated_ms, parent,
                         task_id, untrusted, turn_model, turn_effort, depth)
                     VALUES (?1, ?2, ?3, 'web', 'idle', ?4, ?5, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                    params![
                        t.id,
                        t.agent,
                        t.environment,
                        title_of(t.title),
                        now,
                        t.parent,
                        task,
                        t.task.as_ref().is_some_and(|k| k.untrusted),
                        t.model,
                        t.effort,
                        t.depth
                    ],
                )
                .map_err(|e| self.db(e))?;
            self.queue_insert(t.id, t.parent, said, from, 0)?;
            Ok(task)
        })?;
        if let Some(id) = task {
            self.event(id, from, &format!("add thread {}", t.id))?;
            self.event(id, from, &format!("assign {}", t.agent))?;
            self.event(id, t.agent, "claim")?;
        }
        self.chat(t.id)?.ok_or_else(|| Error::new("chat was not created"))
    }

    /// Thread 的任務 (在 [`Store::thread_spawn`] 的 transaction 內)：`claimed`、指定給 Thread 的 Agent、記下 Thread。
    /// MR、Issue 已有進行中的 GitLab 任務時拒絕 (同「由既有的 MR 或 Issue 建立任務」)
    fn thread_task_insert(&self, t: &NewThread, k: &ThreadTask, now: i64) -> Result<i64> {
        let title = k.title.trim();
        if title.is_empty() || title.chars().count() > super::MAX_TITLE || k.body.len() > super::MAX_BODY {
            return Err(Error::new("invalid thread task"));
        }
        if let Some(e) = k.ext
            && let Some(other) = self.open_external(&e.kind, e.project_id, e.iid)?
        {
            return Err(Error::new(format!(
                "task {other} is already open for this {}",
                if e.kind == "mr" { "merge request" } else { "issue" }
            )));
        }
        let ext = match k.ext {
            Some(e) => Some(serde_json::to_string(e).map_err(|e| Error::new(e.to_string()))?),
            None => None,
        };
        self.conn
            .execute(
                "INSERT INTO tasks (title, body, source, status, claimed_by, assignee, created_ms, updated_ms, untrusted,
                     dedup_key, ext, chat_id, parent_task)
                 VALUES (?1, ?2, 'thread', 'claimed', ?3, ?3, ?4, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    title,
                    k.body,
                    t.agent,
                    now,
                    k.untrusted,
                    format!("thread:{}", t.id),
                    ext,
                    t.id,
                    k.parent_task
                ],
            )
            .map_err(|e| self.db(e))?;
        Ok(self.conn.last_insert_rowid())
    }

    /// 封存的 Thread 還沒結束的任務：依封存前的狀態結束 (`idle`、`review` 為 done，`failed` 為 failed)，寫任務事件與稽核。
    /// 所有封存的路徑 (你、主對話的 `close_thread`、連帶封存、daemon 的清理) 之後呼叫；回傳結束的任務。
    /// 只結束由那段 Thread 的 Agent claim 中的 (防禦：Thread 的任務不能轉移或 `ask_human`，不會由別的 Agent 持有)
    pub fn thread_tasks_end(&self) -> Result<Vec<(i64, Status)>> {
        let mut st = self
            .conn
            .prepare(
                "SELECT t.id, t.claimed_by, c.closed_from FROM tasks t JOIN chats c ON c.id = t.chat_id
                 WHERE t.source = 'thread' AND t.status = 'claimed' AND c.state = 'closed' AND t.claimed_by = c.agent",
            )
            .map_err(|e| self.db(e))?;
        let rows: Vec<(i64, Option<String>, Option<String>)> = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|e| self.db(e))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| self.db(e))?;
        let mut out = Vec::new();
        for (id, by, from) in rows {
            let Some(by) = by else { continue };
            let (status, why) = match from.as_deref() {
                Some("failed") => (Status::Failed, "the thread was archived after it failed"),
                _ => (Status::Done, "the thread was archived"),
            };
            // 同時被結束 (complete_task) 的略過
            if self.complete(id, &by, status, why).is_ok() {
                out.push((id, status));
            }
        }
        Ok(out)
    }

    /// 刪除 Thread 之前 ([`Store::chats_prune`] 的 transaction 內)：它還沒結束的任務依封存的規則結束
    /// (`idle`、`review` 為 done，`failed` 為 failed；已封存的依封存前的狀態)，寫任務事件與稽核。
    /// 只結束由那段 Thread 的 Agent claim 中的 (同 [`Store::thread_tasks_end`])
    fn thread_task_end_deleted(&self, chat: &str) -> Result<()> {
        let row: Option<(i64, String, Option<String>)> = self
            .conn
            .query_row(
                "SELECT t.id, t.claimed_by, CASE WHEN c.state = 'closed' THEN c.closed_from ELSE c.state END
                 FROM tasks t JOIN chats c ON c.id = t.chat_id
                 WHERE c.id = ?1 AND t.source = 'thread' AND t.status = 'claimed' AND t.claimed_by = c.agent",
                [chat],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| self.db(e))?;
        let Some((id, by, from)) = row else { return Ok(()) };
        let status = if from.as_deref() == Some("failed") {
            Status::Failed
        } else {
            Status::Done
        };
        self.complete(id, &by, status, "the thread was deleted by cleanup")
    }

    /// 任務被取消、Thread 的回合還在進行中：(Thread, 任務)。daemon 停止這些回合
    pub fn thread_tasks_cancelled_running(&self) -> Result<Vec<(String, i64)>> {
        let mut st = self
            .conn
            .prepare(
                "SELECT c.id, t.id FROM tasks t JOIN chats c ON c.id = t.chat_id
                 WHERE t.source = 'thread' AND t.status = 'cancelled' AND c.state IN ('running', 'waiting')",
            )
            .map_err(|e| self.db(e))?;
        let rows = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| self.db(e))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| self.db(e))?;
        Ok(rows)
    }

    /// 同一個 MR、Issue 已有其他未結束的任務，這個任務不能重新開啟
    pub fn reopen_conflict(&self, t: &super::Task) -> Result<Option<String>> {
        let Some(e) = t.ext.as_ref().filter(|e| e.kind == "mr" || e.kind == "issue") else {
            return Ok(None);
        };
        Ok(self.open_external(&e.kind, e.project_id, e.iid)?.map(|other| {
            format!(
                "task {other} is already open for the same {}",
                if e.kind == "mr" { "merge request" } else { "issue" }
            )
        }))
    }

    /// Thread 的任務重新開啟：Thread 已封存時取消封存 (回到 `idle`，同 [`Store::chat_reopen`] 的檢查：主對話已封存、
    /// Agent 被刪除或改名、上限時拒絕)，任務回到 `claimed` (由那段 Thread 的 Agent)。同一個 transaction。回傳 Thread
    pub fn thread_task_reopen(&self, agents: &Agents, t: &super::Task, actor: &str) -> Result<String> {
        let id = t.id;
        let chat = t
            .chat_id
            .clone()
            .ok_or_else(|| Error::new(format!("task {id} has no thread")))?;
        let was = t.status;
        self.immediate(|| {
            let task = self
                .get(id)?
                .ok_or_else(|| Error::new(format!("task {id} does not exist")))?;
            if !matches!(task.status, Status::Done | Status::Failed | Status::Cancelled) {
                return Err(Error::new(format!(
                    "task {id} is {} (only done, failed or cancelled tasks can be reopened)",
                    task.status.as_str()
                )));
            }
            let c = self
                .chat(&chat)?
                .ok_or_else(|| Error::new(format!("the thread of task {id} no longer exists")))?;
            if c.state == State::Closed {
                self.chat_reopen_row(agents, &chat)
                    .map_err(|e| Error::new(format!("the thread of task {id} cannot be unarchived: {}", e.0)))?;
            }
            if let Some(why) = self.reopen_conflict(&task)? {
                return Err(Error::new(why));
            }
            let n = self
                .conn
                .execute(
                    "UPDATE tasks SET status = 'claimed', claimed_by = ?2, result = NULL, held = 0, updated_ms = ?3
                     WHERE id = ?1 AND status = ?4",
                    params![id, c.agent, time::now_ms(), task.status.as_str()],
                )
                .map_err(|e| self.db(e))?;
            if n != 1 {
                return Err(Error::new(format!("task {id} changed; try again")));
            }
            Ok(())
        })?;
        self.event(id, actor, &format!("reopen (was {}) thread {chat}", was.as_str()))?;
        Ok(chat)
    }

    /// 這段對話以 `claim_task` 接過不受信任的任務：`chats.untrusted` 不會因此設定，但它讀過外部人寫的內容
    pub fn chat_claimed_untrusted(&self, chat: &str) -> Result<bool> {
        self.conn
            .query_row(
                // 任務回合中另外接的記的是 session ([`Store::note_claimant`])
                "SELECT EXISTS (SELECT 1 FROM events e JOIN tasks t ON t.id = e.task_id
                 WHERE e.actor = 'uran' AND t.untrusted AND (e.event = ?1 || ?3
                     OR e.event IN (SELECT ?2 || session FROM auto_runs WHERE chat_id = ?3)))",
                [super::CLAIMED_IN_CHAT, super::CLAIMED_IN_SESSION, chat],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))
    }

    /// 對話曾經不受信任，或目前的任務不受信任 (找不到時視為不受信任)
    pub fn chat_untrusted(&self, c: &Chat) -> Result<bool> {
        if c.untrusted {
            return Ok(true);
        }
        match c.task_id {
            Some(id) => Ok(self.get(id)?.is_none_or(|t| t.untrusted)),
            None => Ok(false),
        }
    }

    /// 這段對話或它上面的主對話 (交代的內容由它寫) 的上下文有不受信任的內容；主對話已刪除時視為有
    pub fn chat_tainted(&self, chat: &str) -> Result<bool> {
        let mut at = Some(chat.to_string());
        for _ in 0..MAX_TREE_WALK {
            let Some(id) = at else { return Ok(false) };
            let Some(c) = self.chat(&id)? else { return Ok(true) };
            if self.chat_untrusted(&c)? || self.chat_claimed_untrusted(&id)? {
                return Ok(true);
            }
            at = c.parent;
        }
        Ok(true)
    }

    /// 最上層的主對話 (沿 `parent` 往上；找不到或超過 [`MAX_TREE_WALK`] 層時拒絕)
    pub fn chat_root(&self, id: &str) -> Result<Chat> {
        let mut c = self.chat(id)?.ok_or_else(|| Error::new("no such chat"))?;
        for _ in 0..MAX_TREE_WALK {
            match c.parent.clone() {
                None => return Ok(c),
                Some(p) => {
                    c = self
                        .chat(&p)?
                        .ok_or_else(|| Error::new("the coordinator chat no longer exists"))?
                }
            }
        }
        Err(Error::new("the thread tree is too deep"))
    }

    /// 整棵樹進行中 (`running`、`waiting`，含排入還沒開始的) 的 Thread 數 (不含最上層的主對話)
    pub fn tree_active(&self, root: &str) -> Result<usize> {
        self.conn
            .query_row(
                "WITH RECURSIVE tree(id, n) AS (
                     SELECT id, 0 FROM chats WHERE parent = ?1
                     UNION ALL SELECT c.id, tree.n + 1 FROM chats c JOIN tree ON c.parent = tree.id WHERE tree.n < 8)
                 SELECT COUNT(DISTINCT c.id) FROM chats c JOIN tree ON c.id = tree.id
                 WHERE c.state IN ('running', 'waiting') OR EXISTS (SELECT 1 FROM chat_queue q WHERE q.thread = c.id)",
                [root],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n.max(0) as usize)
            .map_err(|e| self.db(e))
    }

    /// 整棵樹進行中的 Thread 達 `max_tree` 時拒絕 (`parent` 是要開 Thread 或送下一句的那段對話)
    pub fn tree_limit(&self, agents: &Agents, parent: &str) -> Result<()> {
        let root = self.chat_root(parent)?;
        let max = self.conduct(agents, parent)?.max_tree;
        if self.tree_active(&root.id)? >= max.into() {
            return Err(Error::new(format!(
                "{max} threads are running in this thread tree (conduct.max_tree); wait for one to end"
            )));
        }
        Ok(())
    }

    /// 排入 Thread 的下一句：回合已結束、沒有排入中的回合，且主對話進行中 (含排入) 的 Thread 未達上限 (同一個 transaction)
    pub fn thread_enqueue<'a>(
        &self,
        agents: &Agents,
        thread: &str,
        said: impl Into<Relay<'a>>,
        from: &str,
    ) -> Result<()> {
        let said = said.into();
        self.immediate(|| {
            let t = self.chat(thread)?.ok_or_else(|| Error::new("no such thread"))?;
            let parent = t.parent.clone().ok_or_else(|| Error::new("not a thread"))?;
            let queued = self.thread_is_queued(thread)?;
            if !t.state.resting() || queued {
                return Err(Error::new(format!(
                    "thread {thread} is {}; wait for its turn to end",
                    if queued { "starting" } else { t.state.as_str() }
                )));
            }
            self.turn_limits(agents, &parent)?;
            self.queue_insert(thread, &parent, said, from, t.turn)
        })
    }

    fn queue_insert(&self, thread: &str, parent: &str, said: Relay, from: &str, turn: i64) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO chat_queue (thread, parent, text, from_agent, turn, created_ms, quote)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![thread, parent, said.text, from, turn, time::now_ms(), said.quote],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 主對話排入還沒開始的 Thread 回合數
    pub fn thread_queued(&self, parent: &str) -> Result<usize> {
        self.conn
            .query_row("SELECT COUNT(*) FROM chat_queue WHERE parent = ?1", [parent], |r| {
                r.get::<_, i64>(0)
            })
            .map(|n| n.max(0) as usize)
            .map_err(|e| self.db(e))
    }

    /// Thread 有排入還沒開始的回合
    pub fn thread_is_queued(&self, thread: &str) -> Result<bool> {
        self.conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM chat_queue WHERE thread = ?1)",
                [thread],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))
    }

    /// 主對話在回合進行中送的、沒趕上的訊息 (`late`) 改排成下一個回合。同一個 transaction：
    /// 已被取消的 ([`Store::thread_cancel_queued`]) 不會再排入，失敗時全部留著
    pub fn thread_enqueue_late(&self, agents: &Agents, thread: &str, late: &[&Queued], from: &str) -> Result<()> {
        self.immediate(|| {
            for m in late {
                if !self.inbox_remove(thread, m.id)? {
                    return Err(Error::new("the message was already sent or cancelled"));
                }
            }
            let join = |parts: Vec<&str>| parts.join("\n\n");
            let text = join(late.iter().map(|m| m.text.as_str()).filter(|t| !t.is_empty()).collect());
            let quote = join(late.iter().filter_map(|m| m.quote.as_deref()).collect());
            let said = Relay {
                quote: (!quote.is_empty()).then_some(quote.as_str()),
                text: &text,
            };
            self.thread_enqueue(agents, thread, said, from)
        })
    }

    /// 取消主對話排入的回合與還沒送達的訊息 (`stop_thread`)；你排入的留著。回傳有沒有取消到還沒開始的回合、
    /// 有沒有取消到訊息，與當時的對話：已經開始的回合 (開始後才刪除) 不算
    pub fn thread_cancel_queued(&self, thread: &str) -> Result<(bool, bool, Chat)> {
        self.immediate(|| {
            let c = self.chat(thread)?.ok_or_else(|| Error::new("no such thread"))?;
            let n = self
                .conn
                .execute(
                    "DELETE FROM chat_queue WHERE thread = ?1 AND turn = ?2",
                    params![thread, c.turn],
                )
                .map_err(|e| self.db(e))?;
            let told = self
                .conn
                .execute(
                    "DELETE FROM chat_inbox WHERE chat = ?1 AND sender IS NOT NULL",
                    [thread],
                )
                .map_err(|e| self.db(e))?;
            Ok((n > 0, told > 0, c))
        })
    }

    /// 排入的回合 (先到的在前)
    pub fn thread_queue(&self) -> Result<Vec<QueuedTurn>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, thread, parent, text, from_agent, turn, quote FROM chat_queue ORDER BY id")
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(QueuedTurn {
                    id: r.get(0)?,
                    thread: r.get(1)?,
                    parent: r.get(2)?,
                    text: r.get(3)?,
                    from: r.get(4)?,
                    turn: r.get(5)?,
                    quote: r.get(6)?,
                })
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<std::result::Result<_, _>>().map_err(|e| self.db(e))
    }

    /// 排入的回合已處理 (開始了或不會開始)
    pub fn thread_dequeue(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM chat_queue WHERE id = ?1", [id])
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 加入給主對話的通知：累積超過 [`MAX_PENDING_WAKES`] 時丟棄最舊的
    pub fn wake_add(&self, chat: &str, text: &str) -> Result<()> {
        self.wake_add_shown(chat, text, None)
    }

    /// 同 [`Store::wake_add`]，另存給使用者看的形式 (`thread:<id>:<狀態>`)
    pub fn wake_add_shown(&self, chat: &str, text: &str, shown: Option<&str>) -> Result<()> {
        self.note_add(chat, text, shown, false)
    }

    /// `quiet`：不為它喚醒對話，附在下一個回合
    pub fn note_add(&self, chat: &str, text: &str, shown: Option<&str>, quiet: bool) -> Result<()> {
        self.immediate(|| {
            self.conn
                .execute(
                    "INSERT INTO chat_wakes (chat, text, created_ms, shown, quiet) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![chat, text, time::now_ms(), shown, quiet],
                )
                .map_err(|e| self.db(e))?;
            self.conn
                .execute(
                    &format!(
                        "DELETE FROM chat_wakes WHERE chat = ?1 AND delivered_ms IS NULL AND id NOT IN (
                             SELECT id FROM chat_wakes WHERE chat = ?1 AND delivered_ms IS NULL
                             ORDER BY id DESC LIMIT {MAX_PENDING_WAKES})"
                    ),
                    [chat],
                )
                .map_err(|e| self.db(e))?;
            Ok(())
        })
    }

    /// 還沒送達的通知 (先到的在前)：(id, 文字)
    pub fn wakes_pending(&self, chat: &str) -> Result<Vec<(i64, String)>> {
        Ok(self
            .wakes_pending_shown(chat)?
            .into_iter()
            .map(|(i, t, _)| (i, t))
            .collect())
    }

    /// 還沒送達的通知 (先到的在前)：(id, 文字, 給使用者看的形式)
    pub fn wakes_pending_shown(&self, chat: &str) -> Result<Vec<(i64, String, Option<String>)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, text, shown FROM chat_wakes WHERE chat = ?1 AND delivered_ms IS NULL ORDER BY id")
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map([chat], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// 最近送達的通知 (新的在前)
    pub fn wakes_recent(&self, chat: &str) -> Result<Vec<(i64, String, Option<String>)>> {
        let mut st = self
            .conn
            .prepare(
                "SELECT id, text, shown FROM chat_wakes WHERE chat = ?1 AND delivered_ms IS NOT NULL
                 ORDER BY id DESC LIMIT 100",
            )
            .map_err(|e| self.db(e))?;
        let rows = st
            .query_map([chat], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// 有通知還沒送達、要喚醒的對話 (只有 `quiet` 的不算；其他主機的主對話由 [`Store::host_wake_send`] 送)
    pub fn wake_chats(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT DISTINCT chat FROM chat_wakes WHERE delivered_ms IS NULL AND quiet = 0
                 AND chat NOT IN (SELECT id FROM chats WHERE origin = 'host') ORDER BY chat",
            )
            .map_err(|e| self.db(e))?;
        let rows = stmt.query_map([], |r| r.get(0)).map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// 通知送達 (同一個回合的通知記同一個時間)；`wake` 為喚醒回合 (計入每小時的上限)，你送出的下一句附上的不計入
    pub fn wakes_delivered(&self, chat: &str, ids: &[i64], wake: bool) -> Result<()> {
        // 不計入上限的記為負值 (仍在保留一天的清理範圍內：負值一定小於門檻)
        let ms = if wake { time::now_ms() } else { -time::now_ms() };
        for id in ids {
            self.conn
                .execute(
                    "UPDATE chat_wakes SET delivered_ms = ?3 WHERE id = ?1 AND chat = ?2 AND delivered_ms IS NULL",
                    params![id, chat, ms],
                )
                .map_err(|e| self.db(e))?;
        }
        Ok(())
    }

    /// 最近一小時的喚醒回合數
    pub fn wakes_last_hour(&self, chat: &str, now_ms: i64) -> Result<usize> {
        self.conn
            .query_row(
                "SELECT COUNT(DISTINCT delivered_ms) FROM chat_wakes WHERE chat = ?1 AND delivered_ms > ?2",
                params![chat, now_ms - 3_600_000],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n.max(0) as usize)
            .map_err(|e| self.db(e))
    }

    /// 丟棄還沒送達的通知 (主對話已結束)
    pub fn wakes_drop(&self, chat: &str) -> Result<()> {
        self.conn
            .execute(
                "DELETE FROM chat_wakes WHERE chat = ?1 AND delivered_ms IS NULL",
                [chat],
            )
            .map_err(|e| self.db(e))?;
        // 主對話封存：它排入還沒開始的 Thread 回合也不開始
        self.conn
            .execute("DELETE FROM chat_queue WHERE parent = ?1", [chat])
            .map(drop)
            .map_err(|e| self.db(e))
    }
}

fn describe(t: Transition) -> &'static str {
    match t {
        Transition::StartTurn => "start a turn",
        Transition::Ask => "ask for permission",
        Transition::Answered => "take an answer",
        Transition::TurnDone | Transition::TurnReview | Transition::TurnFailed => "end a turn",
        Transition::Close => "be archived",
        Transition::Reopen => "be unarchived",
    }
}

// ---------------------------------------------------------------- 事件檔

/// 事件檔的路徑 (資料夾不跟隨 symlink，權限 0700)
pub fn event_path(home: &Home, id: &str) -> Result<PathBuf> {
    // id 已由呼叫端驗證為 UUID；這裡再擋一次路徑字元
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        return Err(Error::new("invalid chat id"));
    }
    let dir = home::create_dirs_nofollow(&home.root, &Path::new(home::STATE).join(DIR))?;
    Ok(dir.join(format!("{id}.jsonl")))
}

/// `uran chat stop` 的停止要求 (`<id>.stop`，同目錄)：CLI 建立，daemon 每秒檢查後刪除
pub fn stop_path(home: &Home, id: &str) -> Result<PathBuf> {
    let p = event_path(home, id)?;
    Ok(p.with_extension("stop"))
}

/// 附加事件 (每個一行)：檔案不存在時以 0600 建立；是 symlink 或不是一般檔案時拒絕。寫完以附加後的大小呼叫 `commit`
/// (記下序號與大小)；寫入或 `commit` 失敗時截回原本的長度，不留下殘缺或序號會重複的行。回傳附加後的大小
pub fn append(path: &Path, events: &[ChatEvent], commit: impl FnOnce(u64) -> Result<()>) -> Result<u64> {
    if events.is_empty() {
        return Ok(std::fs::symlink_metadata(path).map(|m| m.len()).unwrap_or(0));
    }
    if std::fs::symlink_metadata(path).is_err() {
        home::write_new_private(path, b"")?;
    }
    let mut f = home::open_append_nofollow(path)?;
    let io = |e| Error::io(path.display(), e);
    let len = f.metadata().map_err(io)?.len();
    let mut buf = Vec::new();
    // 上次寫到一半就結束 (檔尾沒有換行)：另起一行，不接在殘缺的行上
    if len > 0 {
        let mut last = [0];
        let mut r = home::open_nofollow(path)?;
        r.seek(SeekFrom::Start(len - 1)).map_err(io)?;
        r.read_exact(&mut last).map_err(io)?;
        if last != *b"\n" {
            buf.push(b'\n');
        }
    }
    for e in events {
        serde_json::to_writer(&mut buf, e).map_err(|e| Error::new(e.to_string()))?;
        buf.push(b'\n');
    }
    let size = len + buf.len() as u64;
    let res = f.write_all(&buf).map_err(io).and_then(|()| commit(size));
    if let Err(e) = res {
        let _ = f.set_len(len);
        return Err(e);
    }
    Ok(size)
}

/// 事件行開頭的序號 (`{"seq":N,`，由 [`append`] 以 struct 序列化，`seq` 一定在最前面)；其他格式回 `None` (改為整行解析)
fn line_seq(line: &str) -> Option<u64> {
    let rest = line.strip_prefix("{\"seq\":")?;
    let end = rest.find(',')?;
    let digits = &rest[..end];
    if digits.is_empty() || digits.len() > 20 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// `pos` 之後 (含) 第一個完整的行：(行首的位置, 開頭的序號)。`pos` 為 0 時是第一行；檔尾為 `None`。
/// 序號讀不到 (格式不符) 時序號為 `None`
fn line_at<R: BufRead + Seek>(r: &mut R, pos: u64) -> std::io::Result<Option<(u64, Option<u64>)>> {
    let start = if pos == 0 {
        r.seek(SeekFrom::Start(0))?;
        0
    } else {
        // 從 pos - 1 跳到下一個換行之後 (pos 剛好是行首時不跳過那一行)
        r.seek(SeekFrom::Start(pos - 1))?;
        let mut skip = Vec::new();
        let n = r.read_until(b'\n', &mut skip)?;
        if n == 0 || skip.last() != Some(&b'\n') {
            return Ok(None);
        }
        pos - 1 + n as u64
    };
    // 序號在行首的 `{"seq":N,` 內 (最多 30 bytes)
    let mut head = Vec::new();
    let n = r.by_ref().take(32).read_until(b',', &mut head)?;
    if n == 0 {
        return Ok(None);
    }
    Ok(Some((start, std::str::from_utf8(&head).ok().and_then(line_seq))))
}

/// 第一個序號大於 `after` 的行首 (二分搜尋：事件檔的序號依行遞增)。有讀不到序號的行時回 0 (改為從頭讀)
fn seek_after<R: BufRead + Seek>(r: &mut R, len: u64, after: u64) -> std::io::Result<u64> {
    if after == 0 {
        return Ok(0);
    }
    let (mut lo, mut hi) = (0u64, len);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        match line_at(r, mid)? {
            None => hi = mid,
            Some((_, None)) => return Ok(0),
            Some((_, Some(seq))) if seq > after => hi = mid,
            Some(_) => lo = mid + 1,
        }
    }
    Ok(match line_at(r, lo)? {
        Some((start, _)) => start,
        None => len,
    })
}

/// 換下來的事件檔 (`<id>.<最後的序號>.jsonl`) 的最後一個序號；其他檔名為 `None`
fn rotated_seq(name: &str, id: &str) -> Option<u64> {
    let n = name
        .strip_prefix(id)?
        .strip_prefix('.')?
        .strip_suffix(".jsonl")
        .filter(|n| !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit()))?;
    n.parse().ok()
}

/// 事件檔 (含換下來的) 屬於哪段對話；不是事件檔時為 `None`
pub fn file_chat(name: &str) -> Option<&str> {
    let id = name.strip_suffix(".jsonl")?;
    let owner = id.split_once('.').map_or(id, |(owner, _)| owner);
    (id == owner || rotated_seq(name, owner).is_some()).then_some(owner)
}

/// 換下來的事件檔，由舊到新：(最後一個序號, 路徑)。`path` 為目前的事件檔 ([`event_path`])
pub fn rotated(path: &Path) -> Result<Vec<(u64, PathBuf)>> {
    let (Some(dir), Some(id)) = (path.parent(), path.file_stem().and_then(|s| s.to_str())) else {
        return Ok(Vec::new());
    };
    let io = |e| Error::io(dir.display(), e);
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(io)? {
        let entry = entry.map_err(io)?;
        if let Some(seq) = entry.file_name().to_str().and_then(|n| rotated_seq(n, id)) {
            out.push((seq, entry.path()));
        }
    }
    out.sort();
    Ok(out)
}

/// 檔案大小 (不跟隨 symlink)；不存在時為 0
fn len_of(path: &Path) -> u64 {
    std::fs::symlink_metadata(path).map_or(0, |m| m.len())
}

/// 這段對話所有事件檔的大小：(換下來的合計, 目前的)
pub fn sizes(path: &Path) -> Result<(u64, u64)> {
    Ok((rotated(path)?.iter().map(|(_, p)| len_of(p)).sum(), len_of(path)))
}

/// 附加之前：目前的檔案到達 `max_file` 時換下來 (`seq` 是它的最後一個序號)，換下來的合計加上一個新檔案超過 `max_chat`
/// 時由最舊的開始刪除。回傳換下來的合計大小
pub fn make_room(path: &Path, seq: u64, max_file: u64, max_chat: u64) -> Result<u64> {
    let (mut old, now) = sizes(path)?;
    if now < max_file || seq == 0 {
        return Ok(old);
    }
    let to = path.with_extension(format!("{seq}.jsonl"));
    if std::fs::symlink_metadata(&to).is_ok() {
        return Err(Error::new(format!("{}: already exists", to.display())));
    }
    std::fs::rename(path, &to).map_err(|e| Error::io(path.display(), e))?;
    old += now;
    for (_, p) in rotated(path)? {
        if old + max_file <= max_chat {
            break;
        }
        let len = len_of(&p);
        std::fs::remove_file(&p).map_err(|e| Error::io(p.display(), e))?;
        old -= len.min(old);
    }
    Ok(old)
}

/// 只留下序號到 `seq` 的事件。換下來的檔案裡有超過的，截斷後改回目前的檔案 (它的名稱是最後一個序號)
pub fn trim(path: &Path, seq: u64) -> Result<()> {
    let io = |e| Error::io(path.display(), e);
    for (last, p) in rotated(path)? {
        if last <= seq {
            continue;
        }
        // 後面的都比這個新：這個成為目前的檔案，其他的刪除
        if std::fs::symlink_metadata(path).is_ok() {
            std::fs::remove_file(path).map_err(io)?;
        }
        for (_, newer) in rotated(path)?.into_iter().filter(|(l, _)| *l > last) {
            std::fs::remove_file(&newer).map_err(io)?;
        }
        std::fs::rename(&p, path).map_err(io)?;
        break;
    }
    let Some(f) = open_existing(path)? else {
        return Ok(());
    };
    let mut r = std::io::BufReader::new(f);
    let mut line = Vec::new();
    let mut keep = 0u64;
    loop {
        line.clear();
        let n = r.read_until(b'\n', &mut line).map_err(io)?;
        let head = line.split(|b| *b == b',').next().unwrap_or_default();
        let ok = std::str::from_utf8(head)
            .ok()
            .and_then(|h| line_seq(&format!("{h},")))
            .is_some_and(|s| s <= seq);
        // 沒有換行結尾的是寫到一半的
        if n == 0 || !ok || line.last() != Some(&b'\n') {
            break;
        }
        keep += n as u64;
    }
    let f = home::open_append_nofollow(path)?;
    f.set_len(keep).and_then(|()| f.sync_all()).map_err(io)
}

/// 開啟事件檔；不存在 (還沒有事件、剛換下來或剛刪除) 時為 `None`
fn open_existing(path: &Path) -> Result<Option<std::fs::File>> {
    let mut tries = 0;
    loop {
        match home::open_nofollow(path) {
            Ok(f) => return Ok(Some(f)),
            Err(_) if std::fs::symlink_metadata(path).is_err() => return Ok(None),
            // 檢查與開啟之間剛好換檔：同一個路徑已是新的檔案，再開一次
            Err(_) if tries < 3 && std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) => tries += 1,
            Err(e) => return Err(e),
        }
    }
}

/// 有 `after` 之後事件的檔案，由舊到新。先開目前的檔案再列出換下來的：中間剛好換檔時，開著的就是換下來的那一個，
/// 只會重複 (讀取時依序號略過)，不會少一段
fn files_after(path: &Path, after: u64) -> Result<Vec<std::fs::File>> {
    let mut current = open_existing(path)?;
    if let Some(f) = &mut current {
        // 常見的情況 (串流讀最新的事件)：目前的檔案就接得上，不必列目錄
        let first = line_at(&mut std::io::BufReader::new(&mut *f), 0).map_err(|e| Error::io(path.display(), e))?;
        if matches!(first, Some((_, Some(seq))) if seq <= after.saturating_add(1)) {
            return Ok(current.into_iter().collect());
        }
    }
    let mut out = Vec::new();
    for (last, p) in rotated(path)? {
        if last > after {
            out.extend(open_existing(&p)?);
        }
    }
    out.extend(current);
    Ok(out)
}

/// 使用者在這段對話打的字，由舊到新；每則最多 `each` 字、合計約 `total` 字。不含主對話與其他 Agent 寫的 (`from`)。
/// 最多讀 `max_bytes`
pub fn said_by_user(path: &Path, each: usize, total: usize, max_bytes: u64) -> Result<Vec<String>> {
    let (mut out, mut chars, mut left) = (Vec::new(), 0, max_bytes);
    for mut f in files_after(path, 0)? {
        // `files_after` 讀過開頭
        f.rewind().map_err(|e| Error::io(path.display(), e))?;
        let mut r = std::io::BufReader::new(f.take(left));
        let mut line = Vec::new();
        while chars < total {
            line.clear();
            let n = r
                .read_until(b'\n', &mut line)
                .map_err(|e| Error::io(path.display(), e))?;
            if n == 0 {
                break;
            }
            left = left.saturating_sub(n as u64);
            // 先以字串篩選：大多是 tool 的結果
            if !line.windows(KIND_USER.len()).take(200).any(|w| w == KIND_USER) {
                continue;
            }
            let Ok(ev) = serde_json::from_slice::<ChatEvent>(&line) else {
                continue;
            };
            let text = ev.text.as_deref().unwrap_or_default().trim();
            if ev.kind != "user" || ev.from.is_some() || text.is_empty() {
                continue;
            }
            let mut t: String = text.chars().take(each).collect();
            if t.len() < text.len() {
                t.push('…');
            }
            chars += t.chars().count();
            out.push(t);
        }
    }
    Ok(out)
}

/// 事件開頭附近的 `kind` (`seq`、`ts_ms`、`turn` 之後)
const KIND_USER: &[u8] = br#""kind":"user""#;

/// 保留著的第一個事件的序號 (較舊的檔案可能已刪除)
pub fn first_seq(path: &Path) -> Result<Option<u64>> {
    let Some(f) = files_after(path, 0)?.into_iter().next() else {
        return Ok(None);
    };
    let first = line_at(&mut std::io::BufReader::new(f), 0).map_err(|e| Error::io(path.display(), e))?;
    Ok(first.and_then(|(_, seq)| seq))
}

/// 檔案中最後一個事件的序號。不看資料庫記的：還原過較舊的 tasks.db 時落後檔案
fn last_seq(path: &Path) -> Result<Option<u64>> {
    if let Some(f) = open_existing(path)? {
        let io = |e| Error::io(path.display(), e);
        let mut end = f.metadata().map_err(io)?.len();
        let mut r = std::io::BufReader::new(f);
        // 二分搜尋最後一個行首；讀不到序號時再往前一行
        while end > 0 {
            let (mut lo, mut hi) = (0, end);
            while hi - lo > 1 {
                let mid = lo + (hi - lo) / 2;
                match line_at(&mut r, mid).map_err(io)? {
                    Some((start, _)) if start < end => lo = mid,
                    _ => hi = mid,
                }
            }
            match line_at(&mut r, lo).map_err(io)? {
                Some((_, Some(seq))) => return Ok(Some(seq)),
                Some((start, None)) => end = start,
                None => break,
            }
        }
    }
    Ok(rotated(path)?.last().map(|(seq, _)| *seq))
}

/// `after` 之後、`before` 之前最新的事件 (往前翻頁；`before` 可以超過最後一個)，由舊到新；上限同 [`read_page`]，第二個值是前面還有更多
pub fn read_before(
    path: &Path,
    after: u64,
    before: u64,
    limit: usize,
    max_bytes: usize,
) -> Result<(Vec<ChatEvent>, bool)> {
    let floor = after.max(first_seq(path)?.unwrap_or(1).saturating_sub(1));
    let mut end = before.min(last_seq(path)?.unwrap_or(0).saturating_add(1));
    loop {
        // 序號連續：往前 `limit` 個序號就是一頁；整段都沒有事件時再往前找
        let from = floor.max(end.saturating_sub(limit as u64 + 1));
        let (mut events, _) = read_page(path, from, limit, usize::MAX)?;
        events.retain(|e| e.seq < end);
        if events.is_empty() && from > floor {
            end = from + 1;
            continue;
        }
        let mut used = 0usize;
        let mut keep = 0;
        for e in events.iter().rev() {
            used += serde_json::to_vec(e).map_err(|e| Error::new(e.to_string()))?.len() + 1;
            if used > max_bytes && keep > 0 {
                break;
            }
            keep += 1;
        }
        let cut = events.len() - keep;
        events.drain(..cut);
        return Ok((events, cut > 0 || from > floor));
    }
}

/// `after` 之後的事件，最多 `limit` 個；第二個值是還有更多。檔案不存在時為空。
/// 先以二分搜尋找到 `after` 之後的位置 (不從檔頭掃描；串流每有新事件就重讀)
pub fn read_after(path: &Path, after: u64, limit: usize) -> Result<(Vec<ChatEvent>, bool)> {
    read_page(path, after, limit, usize::MAX)
}

/// 同 [`read_after`]，另限制合計大小：一行就是事件序列化後的 JSON，合計不超過 `max_bytes`。
/// 至少給一個事件 (單一事件超過時也給，否則永遠讀不到後面的)
pub fn read_page(path: &Path, after: u64, limit: usize, max_bytes: usize) -> Result<(Vec<ChatEvent>, bool)> {
    let io = |e| Error::io(path.display(), e);
    let mut out: Vec<ChatEvent> = Vec::new();
    let mut used = 0usize;
    for f in files_after(path, after)? {
        // 前面的檔案讀到哪裡，這個檔案就從哪裡接著
        let after = out.last().map_or(after, |e| e.seq);
        let len = f.metadata().map_err(io)?.len();
        let mut r = std::io::BufReader::new(f);
        let start = seek_after(&mut r, len, after).map_err(io)?;
        r.seek(SeekFrom::Start(start)).map_err(io)?;
        for line in r.lines() {
            let line = line.map_err(io)?;
            // 已讀過的行只看開頭的序號，不解析整行
            if line_seq(&line).is_some_and(|seq| seq <= after) {
                continue;
            }
            // 格式不符的行略過 (只有 daemon 寫入，不應發生)
            let Ok(ev) = serde_json::from_str::<ChatEvent>(&line) else {
                continue;
            };
            if ev.seq <= after {
                continue;
            }
            used = used.saturating_add(line.len() + 1);
            if out.len() == limit || (used > max_bytes && !out.is_empty()) {
                return Ok((out, true));
            }
            out.push(ev);
        }
    }
    Ok((out, false))
}

// ---------------------------------------------------------------- claude 的輸出

/// 存入前的處理：遮蔽秘密 (`mask`)，看不見的字元換成 `�` (保留換行與 tab)，截到 [`MAX_FIELD`] bytes
pub fn clean(s: &str, mask: &dyn Fn(&str) -> String) -> (String, bool) {
    let masked = mask(s);
    let mut out: String = masked
        .chars()
        .map(|c| {
            if !matches!(c, '\n' | '\t') && uran_web_proto::text::is_hidden(c) {
                '\u{FFFD}'
            } else {
                c
            }
        })
        .collect();
    if out.len() <= MAX_FIELD {
        return (out, false);
    }
    let mut cut = MAX_FIELD;
    while !out.is_char_boundary(cut) {
        cut -= 1;
    }
    out.truncate(cut);
    (out, true)
}

/// `result` 事件的金額：`modelUsage` 每個 model 的 `costUSD`；沒有時為 `total_cost_usd` (model 不明)。
/// 不是 `result`、金額不合理 (負數、非有限值、超過上限) 或 model 名稱不合規則的略過
pub fn result_costs(line: &str) -> Vec<(Option<String>, f64)> {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    if v.get("type").and_then(Value::as_str) != Some("result") {
        return Vec::new();
    }
    let ok = |c: f64| c.is_finite() && (0.0..=crate::tasks::MAX_TURN_COST).contains(&c);
    let model_ok = |m: &str| {
        (1..=128).contains(&m.len())
            && m.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'@' | b'/' | b'-' | b'[' | b']')
            })
    };
    if let Some(models) = v.get("modelUsage").and_then(Value::as_object)
        && !models.is_empty()
    {
        return models
            .iter()
            .filter(|(m, _)| model_ok(m))
            .filter_map(|(m, u)| {
                u.get("costUSD")
                    .and_then(Value::as_f64)
                    .filter(|c| ok(*c))
                    .map(|c| (Some(m.clone()), c))
            })
            .collect();
    }
    v.get("total_cost_usd")
        .and_then(Value::as_f64)
        .filter(|c| ok(*c))
        .map(|c| vec![(None, c)])
        .unwrap_or_default()
}

/// tool 呼叫的 id：只當成比對用的代號，格式不同的不記
fn tool_id(id: Option<&Value>) -> Option<String> {
    id.and_then(Value::as_str)
        .filter(|s| {
            (1..=200).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
        .map(str::to_string)
}

/// 一個 tool 呼叫：id、開它的 subagent 的呼叫、名稱、原始的輸入
pub type ToolCall = (String, Option<String>, String, Value);

/// 一行 stream-json 中開始的 tool 呼叫與已有結果的呼叫 id。只給 core 自己比對用 (輸入沒有遮蔽)
pub fn tool_calls(line: &str) -> (Vec<ToolCall>, Vec<String>) {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return Default::default();
    };
    let kind = v.get("type").and_then(Value::as_str);
    let parent = v.get("parent_tool_use_id").and_then(Value::as_str).map(str::to_string);
    let (mut started, mut ended) = (Vec::new(), Vec::new());
    let content = v.pointer("/message/content").and_then(Value::as_array);
    for c in content.into_iter().flatten() {
        match (kind, c.get("type").and_then(Value::as_str)) {
            (Some("assistant"), Some("tool_use")) => {
                if let (Some(id), Some(name)) = (tool_id(c.get("id")), c.get("name").and_then(Value::as_str)) {
                    let input = c.get("input").cloned().unwrap_or(Value::Null);
                    started.push((id, parent.clone(), name.to_string(), input));
                }
            }
            (Some("user"), Some("tool_result")) => ended.extend(tool_id(c.get("tool_use_id"))),
            _ => {}
        }
    }
    (started, ended)
}

/// 建議的回答最多幾個、每個最多幾個字元
pub const MAX_REPLIES: usize = 3;
pub const MAX_REPLY_CHARS: usize = 200;

/// 拿掉回覆最後的 `<replies>` 區塊 (`core/src/commands/chat.rs` 的 `REPLIES_PROMPT`)：每行一個建議的回答。
/// 標籤要各自成行、在最後面；沒有可用的建議時照原文 (不會悄悄少掉內容)。以 `/` 開頭的會變成指令，不收
fn split_replies(text: &str) -> (String, Vec<String>) {
    let same = || (text.to_string(), Vec::new());
    let Some(body) = text.trim_end().strip_suffix("</replies>") else {
        return same();
    };
    let Some(at) = body.rfind("<replies>") else {
        return same();
    };
    let (head, inner) = (&body[..at], &body[at + "<replies>".len()..]);
    if !(head.is_empty() || head.ends_with('\n')) || !inner.starts_with('\n') || !inner.ends_with('\n') {
        return same();
    }
    let mut replies: Vec<String> = Vec::new();
    for line in inner.lines() {
        let line = line.trim();
        let line = line.strip_prefix("- ").unwrap_or(line).trim();
        if !line.is_empty()
            && !line.starts_with('/')
            && line.chars().count() <= MAX_REPLY_CHARS
            && !replies.iter().any(|r| r == line)
        {
            replies.push(line.to_string());
        }
    }
    if replies.is_empty() {
        return same();
    }
    replies.truncate(MAX_REPLIES);
    (head.trim_end().to_string(), replies)
}

/// 回覆開頭的 `<reply-to>` 最多幾個字元 (Agent 只要寫開頭幾個字)
const MAX_OPENING: usize = 300;

/// 拿掉回覆開頭的 `<reply-to>…</reply-to>` (`core/src/commands/chat.rs` 的 `REPLY_PROMPT`)：Agent 在回哪一則，
/// 內容是那則的開頭。標籤要在最前面、自成一行；格式不符時照原文
fn split_reply_to(text: &str) -> (Option<&str>, &str) {
    let split = || {
        let (line, rest) = match text.trim_start().split_once('\n') {
            Some(x) => x,
            None => (text.trim(), ""),
        };
        let opening = line
            .trim_end()
            .strip_prefix("<reply-to>")?
            .strip_suffix("</reply-to>")?
            .trim();
        let ok = !opening.is_empty() && !opening.contains("</reply-to>") && opening.chars().count() <= MAX_OPENING;
        ok.then(|| (opening, rest.trim_start_matches('\n')))
    };
    split().map_or((None, text), |(opening, rest)| (Some(opening), rest))
}

/// 一行 stream-json → 0 個以上的事件 (`seq`、`ts_ms`、`turn` 由呼叫端填)。
/// 只取 `assistant` 的文字與 tool 呼叫、`user` 的 tool 結果與 `result`；思考內容與其他型別丟棄。格式不符時為 `None`。
/// subagent 的訊息 (帶 `parent_tool_use_id`) 只取 tool 呼叫與結果：它的文字不是 Agent 對使用者的回覆
pub fn parse_line(line: &str, mask: &dyn Fn(&str) -> String) -> Option<Vec<ChatEvent>> {
    let v: Value = serde_json::from_str(line).ok()?;
    let ev = |kind: &str| event(kind, None);
    let subagent = v.get("parent_tool_use_id").is_some_and(|p| !p.is_null());
    let content = || {
        v.get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let mut out = Vec::new();
    match v.get("type").and_then(Value::as_str) {
        Some("assistant") => {
            for c in content() {
                match c.get("type").and_then(Value::as_str) {
                    Some("text") if subagent => {}
                    Some("text") => {
                        let (text, cut) = clean(c.get("text").and_then(Value::as_str).unwrap_or(""), mask);
                        let (text, replies) = split_replies(&text);
                        let (opening, text) = split_reply_to(&text);
                        if !text.trim().is_empty() || !replies.is_empty() {
                            out.push(ChatEvent {
                                text: Some(text.to_string()),
                                truncated: cut,
                                replies,
                                // 還不知道是哪一則：由 `commands/chat_reply.rs` 找
                                reply: opening.map(|o| ReplyTo {
                                    seq: 0,
                                    text: o.to_string(),
                                }),
                                ..ev("text")
                            });
                        }
                    }
                    Some("tool_use") => {
                        let (tool, _) = clean(c.get("name").and_then(Value::as_str).unwrap_or("?"), mask);
                        let raw = c.get("input").cloned().unwrap_or(Value::Null);
                        let (input, cut) = clean(&serde_json::to_string_pretty(&raw).unwrap_or_default(), mask);
                        out.push(ChatEvent {
                            tool: Some(tool.chars().take(200).collect()),
                            input: Some(input),
                            tool_use_id: tool_id(c.get("id")),
                            truncated: cut,
                            ..ev("tool_use")
                        });
                    }
                    _ => {}
                }
            }
        }
        Some("user") => {
            for c in content() {
                if c.get("type").and_then(Value::as_str) != Some("tool_result") {
                    continue;
                }
                let text = match c.get("content") {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Array(parts)) => parts
                        .iter()
                        .filter_map(|p| match p.get("type").and_then(Value::as_str) {
                            Some("text") => p.get("text").and_then(Value::as_str).map(str::to_string),
                            Some(other) => Some(format!("[{other}]")),
                            None => None,
                        })
                        .collect::<Vec<_>>()
                        .join("\n"),
                    _ => String::new(),
                };
                let (text, cut) = clean(&text, mask);
                out.push(ChatEvent {
                    text: Some(text),
                    tool_use_id: tool_id(c.get("tool_use_id")),
                    error: c.get("is_error").and_then(Value::as_bool).unwrap_or(false),
                    truncated: cut,
                    ..ev("tool_result")
                });
            }
        }
        Some("result") => {
            let (text, cut) = clean(v.get("result").and_then(Value::as_str).unwrap_or(""), mask);
            let (text, _) = split_replies(&text);
            let (_, text) = split_reply_to(&text);
            let failed = v.get("is_error").and_then(Value::as_bool).unwrap_or(false)
                || v.get("subtype").and_then(Value::as_str).is_some_and(|s| s != "success");
            out.push(ChatEvent {
                text: Some(text.to_string()),
                error: failed,
                duration_ms: v.get("duration_ms").and_then(Value::as_u64),
                input_tokens: v.pointer("/usage/input_tokens").and_then(Value::as_u64),
                output_tokens: v.pointer("/usage/output_tokens").and_then(Value::as_u64),
                truncated: cut,
                ..ev("turn_end")
            });
        }
        Some(_) => {}
        None => return None,
    }
    Some(out)
}

// ---------------------------------------------------------------- 計畫 (Task 工具)

/// agent 以 Claude Code 的 Task 工具列出的計畫：`TodoWrite` 整份取代；`TaskCreate` 新增一項 (編號取自結果的
/// `#N`)，`TaskUpdate` 依編號改狀態或文字 (`deleted` 移除)。文字遮蔽秘密、換掉看不見的字元、截到
/// [`MAX_PLAN_TEXT`] 個字元，最多 [`MAX_PLAN_STEPS`] 項；只供顯示
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Plan {
    pub steps: Vec<PlanItem>,
    /// 還沒有結果的 `TaskCreate` (tool_use id → 項目的位置)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pending: Vec<(String, usize)>,
    /// 已提醒過 Agent 更新 ([`Plan::remind`])；計畫有變動時清除
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    reminded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PlanItem {
    /// `TaskCreate` 的編號 (`TodoWrite` 的項目沒有)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub text: String,
    /// `pending`、`in_progress`、`completed`
    pub status: String,
}

use uran_web_proto::chats::{MAX_PLAN_STEPS, MAX_PLAN_TEXT};

fn plan_status(s: Option<&str>) -> String {
    match s {
        Some(s @ ("in_progress" | "completed")) => s.into(),
        _ => "pending".into(),
    }
}

impl Plan {
    pub fn parse(json: Option<&str>) -> Plan {
        json.and_then(|j| serde_json::from_str(j).ok()).unwrap_or_default()
    }

    fn text(v: Option<&Value>, mask: &dyn Fn(&str) -> String) -> Option<String> {
        let s = v?.as_str()?;
        let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
        let (t, _) = clean(&one, mask);
        let t: String = t.chars().take(MAX_PLAN_TEXT).collect();
        (!t.is_empty()).then_some(t)
    }

    /// claude 輸出的一行：有改變計畫時回 true
    pub fn feed(&mut self, line: &str, mask: &dyn Fn(&str) -> String) -> bool {
        // 先以字串篩選 (每行都會呼叫)
        let creates = !self.pending.is_empty() && line.contains("tool_result");
        if !creates
            && !["TodoWrite", "TaskCreate", "TaskUpdate"]
                .iter()
                .any(|n| line.contains(n))
        {
            return false;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return false;
        };
        // subagent (Task／Agent tool) 的輸出帶 parent_tool_use_id：它自己的待辦，不是這段對話的計畫
        if v.get("parent_tool_use_id").is_some_and(|p| !p.is_null()) {
            return false;
        }
        let content = v
            .pointer("/message/content")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let before = self.clone();
        for c in &content {
            match c.get("type").and_then(Value::as_str) {
                Some("tool_use") if v.get("type").and_then(Value::as_str) == Some("assistant") => {
                    let input = c.get("input").cloned().unwrap_or(Value::Null);
                    match c.get("name").and_then(Value::as_str) {
                        Some("TodoWrite") => {
                            let Some(todos) = input.get("todos").and_then(Value::as_array) else {
                                continue;
                            };
                            self.pending.clear();
                            self.steps = todos
                                .iter()
                                .filter_map(|t| {
                                    Some(PlanItem {
                                        id: None,
                                        text: Self::text(t.get("content"), mask)?,
                                        status: plan_status(t.get("status").and_then(Value::as_str)),
                                    })
                                })
                                .take(MAX_PLAN_STEPS)
                                .collect();
                        }
                        Some("TaskCreate") => {
                            let Some(text) = Self::text(input.get("subject"), mask) else {
                                continue;
                            };
                            // TodoWrite 的清單與 Task 不混用：改用 Task 時重新開始
                            if self.steps.iter().any(|s| s.id.is_none()) && self.pending.is_empty() {
                                self.steps.retain(|s| s.id.is_some());
                            }
                            if self.steps.len() >= MAX_PLAN_STEPS {
                                continue;
                            }
                            let use_id = c.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                            self.steps.push(PlanItem {
                                id: None,
                                text,
                                status: "pending".into(),
                            });
                            if !use_id.is_empty() {
                                self.pending.push((use_id, self.steps.len() - 1));
                            }
                        }
                        Some("TaskUpdate") => {
                            let id = match input.get("taskId") {
                                Some(Value::String(s)) => s.trim_start_matches('#').to_string(),
                                Some(Value::Number(n)) => n.to_string(),
                                _ => continue,
                            };
                            let Some(i) = self.steps.iter().position(|s| s.id.as_deref() == Some(id.as_str())) else {
                                continue;
                            };
                            match input.get("status").and_then(Value::as_str) {
                                Some("deleted") => {
                                    self.steps.remove(i);
                                    for p in &mut self.pending {
                                        if p.1 > i {
                                            p.1 -= 1;
                                        }
                                    }
                                    continue;
                                }
                                Some(s) => self.steps[i].status = plan_status(Some(s)),
                                None => {}
                            }
                            if let Some(t) = Self::text(input.get("subject"), mask) {
                                self.steps[i].text = t;
                            }
                        }
                        _ => {}
                    }
                }
                Some("tool_result") => {
                    let use_id = c.get("tool_use_id").and_then(Value::as_str).unwrap_or("");
                    let Some(k) = self.pending.iter().position(|p| p.0 == use_id) else {
                        continue;
                    };
                    let (_, i) = self.pending.remove(k);
                    let text = match c.get("content") {
                        Some(Value::String(s)) => s.clone(),
                        Some(Value::Array(parts)) => parts
                            .iter()
                            .filter_map(|p| p.get("text").and_then(Value::as_str))
                            .collect::<Vec<_>>()
                            .join(" "),
                        _ => String::new(),
                    };
                    let failed = c.get("is_error").and_then(Value::as_bool).unwrap_or(false);
                    // 結果的 `#N` 為編號；建立失敗或看不出編號時移除 (之後的 TaskUpdate 對不上)
                    let id = text
                        .split('#')
                        .nth(1)
                        .map(|t| t.chars().take_while(char::is_ascii_digit).collect::<String>());
                    match id.filter(|n| !n.is_empty() && !failed) {
                        Some(n) if i < self.steps.len() => self.steps[i].id = Some(n),
                        _ if i < self.steps.len() => {
                            self.steps.remove(i);
                            for p in &mut self.pending {
                                if p.1 > i {
                                    p.1 -= 1;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        let changed = *self != before;
        self.reminded &= !changed;
        changed
    }

    /// 上一回合留下沒標完成的步驟時，請 agent 更新的一句 (接在下一則訊息後面)；計畫沒有再變動時只提醒一次。
    /// 只帶編號與數量，不帶步驟的文字：那是 agent 寫的，不能變成 `[uran]` 說的話
    pub fn remind(&mut self) -> Option<String> {
        let open: Vec<&PlanItem> = self.steps.iter().filter(|s| s.status != "completed").collect();
        if self.reminded || open.is_empty() {
            return None;
        }
        let ids: Vec<String> = open
            .iter()
            .filter_map(|s| s.id.as_ref().map(|i| format!("#{i}")))
            .collect();
        let which = if ids.is_empty() {
            String::new()
        } else {
            format!(" ({})", ids.join("、"))
        };
        let text = format!(
            "\n\n[uran] 你列的步驟還有 {} 項沒標完成{which}。已做完或不做的，用建立它的 tool 更新；還沒做的不用改，也不用回覆這句。",
            open.len()
        );
        self.reminded = true;
        Some(text)
    }

    /// WebUI 的顯示 (沒有項目時為 `None`)
    /// `steps` 為 false 時只帶進度 (清單用)
    pub fn view(&self, steps: bool) -> Option<uran_web_proto::chats::PlanView> {
        (!self.steps.is_empty()).then(|| uran_web_proto::chats::PlanView {
            done: self.steps.iter().filter(|s| s.status == "completed").count() as u32,
            total: self.steps.len() as u32,
            current: self
                .steps
                .iter()
                .find(|s| s.status == "in_progress")
                .map(|s| s.text.clone()),
            steps: if steps {
                self.steps
                    .iter()
                    .map(|s| uran_web_proto::chats::PlanStep {
                        text: s.text.clone(),
                        status: s.status.clone(),
                    })
                    .collect()
            } else {
                Vec::new()
            },
        })
    }
}

/// claude 建立 session 時的第一行 (`{"type":"system","subtype":"init",…}`)：有這行之後的回合才用 `--resume`
/// init 行的 `model` (1..=128 個 `[A-Za-z0-9._:@/\[\]-]`)
pub fn init_model(line: &str) -> Option<String> {
    let v: Value = serde_json::from_str(line).ok()?;
    let m = v.get("model")?.as_str()?;
    ((1..=128).contains(&m.len()) && m.bytes().all(|b| b.is_ascii_alphanumeric() || b"._:@/[]-".contains(&b)))
        .then(|| m.to_string())
}

/// init 列出的 Skill 名稱 (含專案、plugin 與內建的)；格式不符的略過
pub fn init_skills(line: &str) -> Option<Vec<String>> {
    let v: Value = serde_json::from_str(line).ok()?;
    let list = v.get("skills")?.as_array()?;
    let names = list.iter().filter_map(Value::as_str).filter(|n| n.len() <= 128);
    Some(names.take(MAX_AGENT_SKILLS).map(str::to_string).collect())
}

/// 每個 Agent 最多記幾個 Skill 名稱
const MAX_AGENT_SKILLS: usize = 300;

pub fn is_init(line: &str) -> bool {
    // 先以字串篩選 (每行都會呼叫，大部分不是 system)
    if !line.contains("\"init\"") {
        return false;
    }
    serde_json::from_str::<Value>(line).is_ok_and(|v| {
        v.get("type").and_then(Value::as_str) == Some("system")
            && v.get("subtype").and_then(Value::as_str) == Some("init")
    })
}

/// 一個事件 (使用者的文字、權限詢問與回答、daemon 寫的回合結束)
pub fn event(kind: &str, text: Option<String>) -> ChatEvent {
    ChatEvent {
        seq: 0,
        ts_ms: 0,
        turn: 0,
        kind: kind.to_string(),
        from: None,
        text,
        tool: None,
        input: None,
        tool_use_id: None,
        request_id: None,
        error: false,
        allow: None,
        duration_ms: None,
        input_tokens: None,
        output_tokens: None,
        truncated: false,
        images: Vec::new(),
        replies: Vec::new(),
        reply: None,
    }
}

/// 同一棵樹的 Thread 互傳的訊息 (`docs/web/threads.md`「互傳訊息」)
impl Store {
    /// 整棵樹的 Thread (含已封存的，不含 `root`)，最近有活動的在前
    pub fn tree(&self, root: &str) -> Result<Vec<Chat>> {
        let mut out = Vec::new();
        let mut level = vec![root.to_string()];
        for _ in 0..MAX_TREE_WALK {
            let mut next = Vec::new();
            for p in &level {
                next.extend(self.threads(p)?);
            }
            level = next.iter().map(|c| c.id.clone()).collect();
            if level.is_empty() {
                break;
            }
            out.extend(next);
        }
        out.sort_by_key(|c| std::cmp::Reverse(c.updated_ms));
        Ok(out)
    }

    /// 排入一則訊息：送出的 Thread 這個小時未達 [`MAX_PEER_PER_HOUR`]、對方累積未達 [`MAX_PENDING_PEERS`]
    pub fn peer_add(&self, from: &str, to: &str, text: &str) -> Result<()> {
        self.peer_put(from, None, to, text)
    }

    /// 同 [`Self::peer_add`]，由其他主機的 Thread 寫的
    pub fn peer_add_far(&self, from: &FarPeer, to: &str, text: &str) -> Result<()> {
        let far = serde_json::to_string(from).map_err(|e| Error::new(e.to_string()))?;
        self.peer_put(&from.id, Some(&far), to, text)
    }

    fn peer_put(&self, from: &str, far: Option<&str>, to: &str, text: &str) -> Result<()> {
        self.immediate(|| {
            let now = time::now_ms();
            let count = |sql: &str, id: &str, since: i64| -> Result<usize> {
                self.conn
                    .query_row(sql, params![id, since], |r| r.get::<_, i64>(0))
                    .map(|n| n.max(0) as usize)
                    .map_err(|e| self.db(e))
            };
            let sent = count(
                "SELECT COUNT(*) FROM chat_peers WHERE from_chat = ?1 AND created_ms > ?2",
                from,
                now - 3_600_000,
            )?;
            if sent >= MAX_PEER_PER_HOUR {
                return Err(Error::new(format!(
                    "at most {MAX_PEER_PER_HOUR} messages to other threads per hour; report to your coordinator instead"
                )));
            }
            let waiting = count(
                "SELECT COUNT(*) FROM chat_peers WHERE chat = ?1 AND delivered_ms IS NULL AND created_ms > ?2",
                to,
                0,
            )?;
            if waiting >= MAX_PENDING_PEERS {
                return Err(Error::new(format!(
                    "that thread already has {MAX_PENDING_PEERS} unread messages; try again later"
                )));
            }
            self.conn
                .execute(
                    "INSERT INTO chat_peers (chat, from_chat, text, created_ms, far) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![to, from, text, now, far],
                )
                .map(drop)
                .map_err(|e| self.db(e))
        })
    }

    /// 還沒送達的訊息 (先到的在前)
    pub fn peers_pending(&self, chat: &str) -> Result<Vec<Peer>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, from_chat, text, far FROM chat_peers WHERE chat = ?1 AND delivered_ms IS NULL ORDER BY id",
            )
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map([chat], |r| {
                Ok(Peer {
                    id: r.get(0)?,
                    from: r.get(1)?,
                    text: r.get(2)?,
                    far: r
                        .get::<_, Option<String>>(3)?
                        .and_then(|f| serde_json::from_str(&f).ok()),
                })
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// 有訊息還沒送達的 Thread
    pub fn peer_chats(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT chat FROM chat_peers WHERE delivered_ms IS NULL ORDER BY chat")
            .map_err(|e| self.db(e))?;
        let rows = stmt.query_map([], |r| r.get(0)).map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// 訊息送達；`wake` 為專為訊息開的回合 (計入每小時的喚醒上限)
    pub fn peers_delivered(&self, chat: &str, ids: &[i64], wake: bool) -> Result<()> {
        let ms = if wake { time::now_ms() } else { -time::now_ms() };
        for id in ids {
            self.conn
                .execute(
                    "UPDATE chat_peers SET delivered_ms = ?3 WHERE id = ?1 AND chat = ?2 AND delivered_ms IS NULL",
                    params![id, chat, ms],
                )
                .map_err(|e| self.db(e))?;
        }
        Ok(())
    }

    /// 最近一小時專為訊息開的回合數
    pub fn peer_wakes_last_hour(&self, chat: &str, now_ms: i64) -> Result<usize> {
        self.conn
            .query_row(
                "SELECT COUNT(DISTINCT delivered_ms) FROM chat_peers WHERE chat = ?1 AND delivered_ms > ?2",
                params![chat, now_ms - 3_600_000],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n.max(0) as usize)
            .map_err(|e| self.db(e))
    }

    /// 丟棄還沒送達的訊息 (Thread 已封存)：標為送達而不刪除，仍計入送出的配額
    pub fn peers_drop(&self, chat: &str) -> Result<()> {
        self.conn
            .execute(
                "UPDATE chat_peers SET delivered_ms = ?2 WHERE chat = ?1 AND delivered_ms IS NULL",
                params![chat, -time::now_ms()],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }
}

/// 回合進行中排入的訊息，每段對話最多幾則 (使用者與主對話分開計)
pub const MAX_INBOX: usize = 5;

/// 回合進行中排入的訊息 (`chat_inbox`)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Queued {
    pub id: i64,
    pub chat: String,
    /// 主對話附上的使用者原文 ([`quoted`])
    pub quote: Option<String>,
    pub text: String,
    /// 主對話以 `message_thread` 排入時為它的 Agent；使用者的為 `None`
    pub sender: Option<String>,
    pub created_ms: i64,
}

/// 主對話給 Thread 的一句：附上的使用者原文 ([`quoted`]) 與主對話自己寫的文字，至少有一個。
/// 兩者分開存：主對話寫的文字不能冒充使用者說的
#[derive(Debug, Clone, Copy)]
pub struct Relay<'a> {
    pub quote: Option<&'a str>,
    pub text: &'a str,
}

impl<'a> From<&'a str> for Relay<'a> {
    fn from(text: &'a str) -> Self {
        Relay { quote: None, text }
    }
}

impl<'a> From<&'a String> for Relay<'a> {
    fn from(text: &'a String) -> Self {
        text.as_str().into()
    }
}

impl Relay<'_> {
    /// 給使用者看的：原文在前
    pub fn shown(&self) -> String {
        match (self.quote, self.text) {
            (None, t) => t.to_string(),
            (Some(q), "") => q.to_string(),
            (Some(q), t) => format!("{q}\n\n{t}"),
        }
    }
}

impl Queued {
    pub fn relay(&self) -> Relay<'_> {
        Relay {
            quote: self.quote.as_deref(),
            text: &self.text,
        }
    }
}

impl QueuedTurn {
    pub fn relay(&self) -> Relay<'_> {
        Relay {
            quote: self.quote.as_deref(),
            text: &self.text,
        }
    }
}

/// 每一行標 `> `：引用的內容不能假裝成其他部分
pub fn quoted(s: &str) -> String {
    marked("> ", s)
}

/// 每一行以 `mark` 開頭
pub fn marked(mark: &str, s: &str) -> String {
    s.lines().map(|l| format!("{mark}{l}")).collect::<Vec<_>>().join("\n")
}

/// 每段對話留著幾則使用者說的話，給 `quote` 用
pub const MAX_SAID: i64 = 50;

impl Store {
    /// 記下使用者在這段對話說的話 (`text` 已清理)；`inbox`：排入時的 id
    pub fn said_add(&self, chat: &str, text: &str, inbox: Option<i64>) -> Result<i64> {
        self.immediate(|| {
            self.talk_reset(chat)?;
            self.conn
                .execute(
                    "INSERT INTO chat_said (chat, text, inbox) VALUES (?1, ?2, ?3)",
                    params![chat, text, inbox],
                )
                .map_err(|e| self.db(e))?;
            let id = self.conn.last_insert_rowid();
            self.conn
                .execute(
                    "DELETE FROM chat_said WHERE chat = ?1 AND id NOT IN (
                         SELECT id FROM chat_said WHERE chat = ?1 ORDER BY id DESC LIMIT ?2)",
                    params![chat, MAX_SAID],
                )
                .map_err(|e| self.db(e))?;
            Ok(id)
        })
    }

    /// 沒有送出的一則不能引用
    pub fn said_remove(&self, chat: &str, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM chat_said WHERE chat = ?1 AND id = ?2", params![chat, id])
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 使用者在這段對話說的、以 `opening` 開頭的最近一則 (空白不分)：(id, 原文)
    pub fn said_find(&self, chat: &str, opening: &str) -> Result<Option<(i64, String)>> {
        let flat = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let want = flat(opening);
        if want.is_empty() {
            return Ok(None);
        }
        let mut stmt = self
            .conn
            .prepare("SELECT id, text FROM chat_said WHERE chat = ?1 ORDER BY id DESC")
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map([chat], |r| Ok((r.get(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| self.db(e))?;
        for row in rows {
            let (id, text) = row.map_err(|e| self.db(e))?;
            if flat(&text).starts_with(&want) {
                return Ok(Some((id, text)));
            }
        }
        Ok(None)
    }

    /// 排入的一則不送了 (取消、停止)：也不能再引用
    pub fn inbox_cancel(&self, chat: &str, id: i64) -> Result<bool> {
        let gone = self.inbox_remove(chat, id)?;
        if gone {
            self.said_forget(chat, id)?;
        }
        Ok(gone)
    }

    /// 排入時 id 是 `inbox` 的一則沒有送出：不能引用
    pub fn said_forget(&self, chat: &str, inbox: i64) -> Result<()> {
        self.conn
            .execute(
                "DELETE FROM chat_said WHERE chat = ?1 AND inbox = ?2",
                params![chat, inbox],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 排入一則訊息 (Agent 做完目前這一步時交給它，來不及時回合結束後自動開始)；最多 [`MAX_INBOX`] 則。
    /// `sender`：主對話的 Agent，使用者的為 `None`
    pub fn inbox_add<'a>(&self, chat: &str, said: impl Into<Relay<'a>>, sender: Option<&str>) -> Result<i64> {
        let said = said.into();
        self.immediate(|| {
            let mine = |m: &&Queued| m.sender.is_some() == sender.is_some();
            if self.inbox(chat)?.iter().filter(mine).count() >= MAX_INBOX {
                return Err(Error::new(format!(
                    "{MAX_INBOX} messages are already waiting for this turn to end"
                )));
            }
            self.conn
                .execute(
                    "INSERT INTO chat_inbox (chat, text, created_ms, sender, quote) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![chat, said.text, time::now_ms(), sender, said.quote],
                )
                .map_err(|e| self.db(e))?;
            let id = self.conn.last_insert_rowid();
            // id 會重複使用：之前用這個 id 的那則已經送達
            self.conn
                .execute("UPDATE chat_said SET inbox = NULL WHERE inbox = ?1", [id])
                .map_err(|e| self.db(e))?;
            Ok(id)
        })
    }

    fn inbox_rows(&self, sql: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<Queued>> {
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT id, chat, text, created_ms, sender, quote FROM chat_inbox {sql} ORDER BY id"
            ))
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map(p, |r| {
                Ok(Queued {
                    id: r.get(0)?,
                    chat: r.get(1)?,
                    text: r.get(2)?,
                    created_ms: r.get(3)?,
                    sender: r.get(4)?,
                    quote: r.get(5)?,
                })
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<std::result::Result<_, _>>().map_err(|e| self.db(e))
    }

    /// Agent 上一個回合回報的 Skill 名稱 (對話的 `/` 選單)
    pub fn agent_skills(&self, agent: &str) -> Result<Vec<String>> {
        use rusqlite::OptionalExtension;
        let json: Option<String> = self
            .conn
            .query_row("SELECT skills FROM agent_skills WHERE agent = ?1", [agent], |r| {
                r.get(0)
            })
            .optional()
            .map_err(|e| self.db(e))?;
        Ok(json.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default())
    }

    pub fn set_agent_skills(&self, agent: &str, skills: &[String]) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO agent_skills (agent, skills) VALUES (?1, ?2)
                    ON CONFLICT (agent) DO UPDATE SET skills = excluded.skills",
                params![agent, serde_json::to_string(skills).unwrap_or_default()],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 這段對話排入的訊息 (先到的在前)
    pub fn inbox(&self, chat: &str) -> Result<Vec<Queued>> {
        self.inbox_rows("WHERE chat = ?1", &[&chat])
    }

    /// 所有排入的訊息 (先到的在前)
    pub fn inbox_all(&self) -> Result<Vec<Queued>> {
        self.inbox_rows("", &[])
    }

    /// 刪除排入的訊息 (只限這段對話的)；回傳是否有刪除
    pub fn inbox_remove(&self, chat: &str, id: i64) -> Result<bool> {
        self.conn
            .execute("DELETE FROM chat_inbox WHERE id = ?1 AND chat = ?2", params![id, chat])
            .map(|n| n > 0)
            .map_err(|e| self.db(e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open_at(&dir.path().join("tasks.db"), None).unwrap();
        (dir, s)
    }

    fn lead(set: impl Fn(&mut Conduct)) -> Agents {
        let mut a = crate::agents::AgentEntry::default();
        set(&mut a.conduct);
        Agents::from([("lead".to_string(), a)])
    }

    /// 上限取自最上層主對話的 Agent；調低只擋新的，不動進行中的
    #[test]
    fn thread_limits_follow_the_top_agent() {
        let (_d, s) = store();
        s.chat_create(A, "lead", "default", "web", None, "x").unwrap();
        let spawn = |agents: &Agents, n: u32, parent: &str| {
            let id = uuid(n);
            let t = NewThread {
                id: &id,
                agent: "dev",
                environment: "default",
                parent,
                title: "t",
                depth: 1,
                ..Default::default()
            };
            s.thread_spawn(agents, &t, "x", "lead").map(drop).map_err(|e| e.0)
        };
        let wide = lead(|c| (c.max_threads, c.max_active, c.max_tree) = (30, 6, 7));
        for n in 0..6 {
            spawn(&wide, n, A).unwrap();
        }
        assert!(
            spawn(&wide, 6, A)
                .unwrap_err()
                .contains("6 threads of this chat are running")
        );
        // 下層：用最上層的設定 (不是 dev 的)
        let mut both = wide.clone();
        let mut dev = crate::agents::AgentEntry::default();
        dev.conduct.max_tree = 32;
        both.insert("dev".into(), dev);
        spawn(&both, 7, &uuid(0)).unwrap();
        assert!(
            spawn(&both, 8, &uuid(0))
                .unwrap_err()
                .contains("7 threads are running in this thread tree")
        );
        // 調低：進行中的不變，新的與下一句都擋下
        let tight = lead(|c| (c.max_threads, c.max_active) = (3, 1));
        assert!(spawn(&tight, 9, A).unwrap_err().contains("already has 3 open"));
        assert_eq!(s.threads(A).unwrap().len(), 6);
        s.thread_dequeue(s.thread_queue().unwrap()[0].id).unwrap();
        assert!(s.thread_enqueue(&tight, &uuid(0), "x", "lead").is_err());
        s.thread_enqueue(&wide, &uuid(0), "x", "lead").unwrap();
    }

    /// 訊息的配額：每段 Thread 每小時送出、每段累積未讀；滿了拒絕新的，不丟舊的
    #[test]
    fn peer_messages_are_capped() {
        let (_d, s) = store();
        for n in 0..MAX_PEER_PER_HOUR {
            s.peer_add(&uuid(1), &uuid(3), &n.to_string()).unwrap();
        }
        assert!(s.peer_add(&uuid(1), &uuid(4), "x").unwrap_err().0.contains("per hour"));
        for n in MAX_PEER_PER_HOUR..MAX_PENDING_PEERS {
            s.peer_add(&uuid(2), &uuid(3), &n.to_string()).unwrap();
        }
        assert!(s.peer_add(&uuid(2), &uuid(3), "x").unwrap_err().0.contains("unread"));
        let all = s.peers_pending(&uuid(3)).unwrap();
        assert_eq!((all.len(), all[0].text.as_str()), (MAX_PENDING_PEERS, "0"));
        // 別的 Thread 不能把它標為送達
        s.peers_delivered(&uuid(4), &[all[0].id], true).unwrap();
        assert_eq!(s.peers_pending(&uuid(3)).unwrap().len(), MAX_PENDING_PEERS);
        s.peers_delivered(&uuid(3), &[all[0].id, all[1].id], true).unwrap();
        let now = time::now_ms();
        assert_eq!(s.peer_wakes_last_hour(&uuid(3), now).unwrap(), 1);
        assert_eq!(s.peer_wakes_last_hour(&uuid(3), now + 3_600_001).unwrap(), 0);
        s.peers_drop(&uuid(3)).unwrap();
        assert!(s.peer_chats().unwrap().is_empty());
    }

    #[test]
    fn chat_keeps_the_last_turn_model() {
        let (_d, s) = store();
        s.chat_create(A, "main", "default", "web", None, "x").unwrap();
        assert_eq!(s.chat(A).unwrap().unwrap().model, None);
        let before = s.chat(A).unwrap().unwrap().updated_ms;
        s.chat_set_model(A, "claude-sonnet-5-5", None).unwrap();
        s.chat_set_model(A, "claude-opus-5-5", None).unwrap();
        let c = s.chat(A).unwrap().unwrap();
        assert_eq!(c.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(c.updated_ms, before);
        // 改模型：清掉實際使用的；只改 effort 或選同一個模型時留著
        let row = |s: &Store| {
            let c = s.chat(A).unwrap().unwrap();
            (c.model, c.turn_model, c.turn_effort)
        };
        let v = |x: &str| Some(x.to_string());
        s.chat_set_turn(A, None, Some(Some("high"))).unwrap();
        assert_eq!(row(&s), (v("claude-opus-5-5"), None, v("high")));
        s.chat_set_turn(A, Some(Some("sonnet")), None).unwrap();
        assert_eq!(row(&s), (None, v("sonnet"), v("high")));
        // 開始時還沒指定的回合晚到的回報：不蓋掉剛選的
        s.chat_set_model(A, "claude-opus-5-5", None).unwrap();
        assert_eq!(row(&s).0, None);
        s.chat_set_model(A, "claude-sonnet-5-5", Some("sonnet")).unwrap();
        s.chat_set_turn(A, Some(Some("sonnet")), Some(None)).unwrap();
        assert_eq!(row(&s), (v("claude-sonnet-5-5"), v("sonnet"), None));
        s.chat_set_turn(A, Some(None), None).unwrap();
        assert_eq!(row(&s), (None, None, None));
        assert_eq!(s.chat(A).unwrap().unwrap().updated_ms, before);
    }

    #[test]
    fn turns_record_their_run_time() {
        let (_d, s) = store();
        s.chat_create(A, "main", "default", "web", None, "x").unwrap();
        let runs = |s: &Store| -> Vec<(String, bool)> {
            let mut q = s
                .conn
                .prepare("SELECT agent, ended_ms IS NOT NULL FROM chat_runs ORDER BY id")
                .unwrap();
            q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        s.chat_transition(A, Transition::StartTurn).unwrap();
        s.chat_transition(A, Transition::Ask).unwrap();
        assert_eq!(runs(&s), [("main".to_string(), false)]);
        s.chat_transition(A, Transition::Answered).unwrap();
        s.chat_transition(A, Transition::TurnDone).unwrap();
        assert_eq!(runs(&s), [("main".to_string(), true)]);
        // 失敗也結束；被拒絕的轉移不留紀錄
        s.chat_transition(A, Transition::StartTurn).unwrap();
        assert!(s.chat_transition(A, Transition::Answered).is_err());
        s.chat_transition(A, Transition::TurnFailed).unwrap();
        assert_eq!(runs(&s), [("main".to_string(), true), ("main".to_string(), true)]);
    }

    const A: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";

    fn uuid(n: u32) -> String {
        format!("00000000-0000-4000-8000-{n:012}")
    }

    /// review：回報 review_ready 的回合正常結束時進入；可以送出下一句、結束；StartTurn 清除 review_pending
    #[test]
    fn review_is_a_resting_state() {
        assert_eq!(next(State::Running, Transition::TurnReview), Some(State::Review));
        assert_eq!(next(State::Waiting, Transition::TurnReview), Some(State::Review));
        assert_eq!(next(State::Review, Transition::StartTurn), Some(State::Running));
        assert_eq!(next(State::Review, Transition::Close), Some(State::Closed));
        for t in [
            Transition::Ask,
            Transition::Answered,
            Transition::TurnDone,
            Transition::TurnFailed,
            Transition::TurnReview,
        ] {
            assert_eq!(next(State::Review, t), None, "{t:?}");
        }
        assert_eq!(next(State::Idle, Transition::TurnReview), None);
        assert!(State::Review.resting() && !State::Review.active());
        assert_eq!(State::parse("review"), Some(State::Review));
        let (_d, s) = store();
        s.chat_create(A, "main", "default", "web", None, "x").unwrap();
        s.chat_transition(A, Transition::StartTurn).unwrap();
        s.chat_report(A, "note", "progress").unwrap();
        assert!(!s.chat(A).unwrap().unwrap().review_pending, "only review_ready");
        s.chat_report(A, "review_ready", "done").unwrap();
        let c = s.chat(A).unwrap().unwrap();
        assert!(c.review_pending);
        assert_eq!(
            c.report.map(|r| (r.status, r.summary)),
            Some(("review_ready".into(), "done".into()))
        );
        // 之後的 note 不影響，blocked 取消待審查
        for (status, pending) in [("note", true), ("blocked", false), ("review_ready", true)] {
            s.chat_report(A, status, "x").unwrap();
            assert_eq!(s.chat(A).unwrap().unwrap().review_pending, pending, "{status}");
        }
        s.chat_transition(A, Transition::TurnReview).unwrap();
        let c = s.chat_transition(A, Transition::StartTurn).unwrap();
        assert!(!c.review_pending && c.state == State::Running);
    }

    /// 封存可以取消：只有 `closed` 回到 `idle`；未封存的 Thread 已達上限時拒絕
    #[test]
    fn archived_chats_can_be_reopened() {
        let (_d, s) = store();
        s.chat_create(A, "lead", "default", "web", None, "lead").unwrap();
        assert!(s.chat_reopen(&Agents::new(), A).is_err(), "idle is not archived");
        s.chat_transition(A, Transition::Close).unwrap();
        let c = s.chat_reopen(&Agents::new(), A).unwrap();
        assert_eq!(c.state, State::Idle);
        assert_eq!(next(State::Running, Transition::Reopen), None);
        // Thread：主對話已有 20 段未封存的 Thread
        for i in 0..20 {
            s.thread_create(&uuid(i), "dev", "default", A, "t", 0).unwrap();
        }
        s.chat_transition(&uuid(0), Transition::Close).unwrap();
        s.thread_create(&uuid(20), "dev", "default", A, "t", 0).unwrap();
        assert!(s.chat_reopen(&Agents::new(), &uuid(0)).is_err(), "20 open threads");
        s.chat_transition(&uuid(1), Transition::Close).unwrap();
        assert_eq!(s.chat_reopen(&Agents::new(), &uuid(0)).unwrap().state, State::Idle);
        // 主對話已封存：它的 Thread 不能取消封存
        s.chat_transition(&uuid(2), Transition::Close).unwrap();
        s.chat_transition(A, Transition::Close).unwrap();
        assert!(s.chat_reopen(&Agents::new(), &uuid(2)).is_err(), "coordinator archived");
        s.chat_reopen(&Agents::new(), A).unwrap();
        s.chat_reopen(&Agents::new(), &uuid(2)).unwrap();
        // Agent 被刪除或改名過 (已封存與回合進行中的也標上)：同名的新 Agent 不接手
        let b = uuid(50);
        let c = uuid(51);
        s.chat_create(&b, "old", "default", "web", None, "b").unwrap();
        s.chat_create(&c, "old", "default", "web", None, "c").unwrap();
        s.chat_transition(&b, Transition::Close).unwrap();
        s.chat_transition(&c, Transition::StartTurn).unwrap();
        assert_eq!(s.chats_close_agent("old").unwrap(), 0);
        assert!(
            s.chat_reopen(&Agents::new(), &b).is_err(),
            "archived before the agent was deleted"
        );
        s.chat_transition(&c, Transition::TurnDone).unwrap();
        s.chat_transition(&c, Transition::Close).unwrap();
        assert!(
            s.chat_reopen(&Agents::new(), &c).is_err(),
            "running when the agent was deleted"
        );
    }

    /// 排入的回合存在資料庫：開始前算進行中、同一段 Thread 不重複排入；主對話封存時丟棄
    #[test]
    fn queued_turns_persist_and_count_as_running() {
        let (_d, s) = store();
        s.chat_create(A, "lead", "default", "web", None, "lead").unwrap();
        let nt = |i: u32| (uuid(i), i);
        for i in 0..4 {
            let (id, _) = nt(i);
            let t = NewThread {
                id: &id,
                agent: "dev",
                environment: "default",
                parent: A,
                title: "t",
                ..Default::default()
            };
            s.thread_spawn(&Agents::new(), &t, "do it", "lead").unwrap();
        }
        assert_eq!(s.thread_queued(A).unwrap(), 4);
        let (id, _) = nt(4);
        let t = NewThread {
            id: &id,
            agent: "dev",
            environment: "default",
            parent: A,
            title: "t",
            ..Default::default()
        };
        assert!(
            s.thread_spawn(&Agents::new(), &t, "x", "lead").is_err(),
            "4 queued count as running"
        );
        assert!(s.chat(&id).unwrap().is_none(), "refused spawn leaves no chat");
        // 重新開啟資料庫 (daemon 重啟) 後還在
        let q = s.thread_queue().unwrap();
        assert_eq!(q.len(), 4);
        assert_eq!(
            (q[0].thread.as_str(), q[0].text.as_str(), q[0].from.as_str(), q[0].turn),
            (uuid(0).as_str(), "do it", "lead", 0)
        );
        // 已排入的 Thread 不能再排入
        assert!(s.thread_enqueue(&Agents::new(), &uuid(0), "again", "lead").is_err());
        s.thread_dequeue(q[0].id).unwrap();
        assert!(!s.thread_is_queued(&uuid(0)).unwrap());
        // 3 段排入 + 1 段可再排入；第 5 段拒絕
        s.thread_enqueue(&Agents::new(), &uuid(0), "again", "lead").unwrap();
        assert!(s.thread_is_queued(&uuid(0)).unwrap());
        s.thread_dequeue(s.thread_queue().unwrap().last().unwrap().id).unwrap();
        s.chat_transition(&uuid(0), Transition::StartTurn).unwrap();
        assert!(
            s.thread_enqueue(&Agents::new(), &uuid(0), "busy", "lead").is_err(),
            "running"
        );
        // 主對話封存：排入的回合丟棄
        s.wakes_drop(A).unwrap();
        assert_eq!(s.thread_queued(A).unwrap(), 0);
    }

    /// Thread 與它的任務 (自訂)：同一個 transaction 建立，任務由 Thread 的 Agent claim、記下 Thread 與父任務
    fn spawn_with_task(s: &Store, id: &str, parent: &str, depth: i64, parent_task: Option<i64>) -> Chat {
        let t = NewThread {
            id,
            agent: "dev",
            environment: "default",
            parent,
            title: "fix it",
            model: Some("opus"),
            effort: Some("high"),
            depth,
            task: Some(ThreadTask {
                title: "fix it",
                body: "fix the login timeout",
                parent_task,
                ..Default::default()
            }),
        };
        s.thread_spawn(&Agents::new(), &t, "fix the login timeout", "lead")
            .unwrap()
    }

    #[test]
    fn threads_carry_their_task_model_effort_and_depth() {
        let (_d, s) = store();
        s.chat_create(A, "lead", "default", "web", None, "lead").unwrap();
        let c = spawn_with_task(&s, &uuid(1), A, 1, None);
        let task = s.get(c.task_id.unwrap()).unwrap().unwrap();
        assert_eq!(
            (
                task.source.as_str(),
                task.status,
                task.claimed_by.as_deref(),
                task.assignee.as_deref(),
                task.chat_id.as_deref(),
                task.parent_task
            ),
            (
                "thread",
                Status::Claimed,
                Some("dev"),
                Some("dev"),
                Some(uuid(1).as_str()),
                None
            )
        );
        assert_eq!(
            (c.turn_model.as_deref(), c.turn_effort.as_deref(), c.depth, c.untrusted),
            (Some("opus"), Some("high"), 1, false)
        );
        // 第 2 層：父任務是開它的 Thread 的任務
        let d = spawn_with_task(&s, &uuid(2), &uuid(1), 2, c.task_id);
        assert_eq!(s.get(d.task_id.unwrap()).unwrap().unwrap().parent_task, c.task_id);
        assert_eq!(s.chat_root(&uuid(2)).unwrap().id, A);
    }

    /// 不受信任的 MR：任務與 Thread 都標為不受信任；同一個 MR 已有進行中的 GitLab 任務時整個不建立 (沒有任務的 Thread 不留下)
    #[test]
    fn thread_tasks_follow_the_gitlab_item_rules() {
        let (_d, s) = store();
        s.chat_create(A, "lead", "default", "web", None, "lead").unwrap();
        let ext = super::super::External {
            kind: "mr".into(),
            project_id: 7,
            iid: 3,
            note_id: None,
            author: String::new(),
            web_url: "-".into(),
            path: "g/p".into(),
            creator: "mallory".into(),
        };
        fn new<'a>(id: &'a str, ext: &'a super::super::External) -> NewThread<'a> {
            NewThread {
                id,
                agent: "dev",
                environment: "default",
                parent: A,
                title: "review",
                depth: 1,
                task: Some(ThreadTask {
                    title: "GitLab MR !3: x",
                    body: "review it",
                    ext: Some(ext),
                    untrusted: true,
                    ..Default::default()
                }),
                ..Default::default()
            }
        }
        let c = s
            .thread_spawn(&Agents::new(), &new(&uuid(1), &ext), "review it", "lead")
            .unwrap();
        let t = s.get(c.task_id.unwrap()).unwrap().unwrap();
        assert!(t.untrusted && c.untrusted);
        assert_eq!(t.ext.as_ref().map(|e| e.iid), Some(3));
        let mut gl = ext.clone();
        gl.author = "alice".into();
        let (other, _) = s.add_external("MR", "", "gitlab", "k1", &gl, false).unwrap();
        let err = s
            .thread_spawn(&Agents::new(), &new(&uuid(2), &ext), "again", "lead")
            .unwrap_err();
        assert!(err.0.contains(&format!("task {other}")), "{}", err.0);
        assert!(s.chat(&uuid(2)).unwrap().is_none(), "no thread without its task");
        assert_eq!(s.thread_queued(A).unwrap(), 1);
    }

    /// 整棵樹同時進行中 (含排入) 最多 8 段，以最上層主對話計 (每段主對話 4 段的上限照舊)
    #[test]
    fn a_thread_tree_runs_at_most_eight_threads() {
        let (_d, s) = store();
        s.chat_create(A, "lead", "default", "web", None, "lead").unwrap();
        for i in 1..=4 {
            spawn_with_task(&s, &uuid(i), A, 1, None);
        }
        for i in 11..=14 {
            spawn_with_task(&s, &uuid(i), &uuid(1), 2, None);
        }
        assert_eq!(s.tree_active(A).unwrap(), 8);
        let t = NewThread {
            id: &uuid(21),
            agent: "dev",
            environment: "default",
            parent: &uuid(2),
            title: "t",
            depth: 2,
            ..Default::default()
        };
        let err = s.thread_spawn(&Agents::new(), &t, "x", "dev").unwrap_err();
        assert!(err.0.contains("8 threads"), "{}", err.0);
        // 第 1 層的一段開始後結束：空出一段
        s.thread_dequeue(s.thread_queue().unwrap()[0].id).unwrap();
        assert_eq!(s.tree_active(A).unwrap(), 7);
        s.thread_spawn(&Agents::new(), &t, "x", "dev").unwrap();
    }

    /// 封存：還沒結束的任務依封存前的狀態結束 (閒置、待審查 done，失敗 failed)；回合已結束的下層 Thread 一併封存 (遞迴)；
    /// 已結束的任務不再改
    #[test]
    fn archiving_threads_ends_their_tasks() {
        let (_d, s) = store();
        s.chat_create(A, "lead", "default", "web", None, "lead").unwrap();
        let ids: Vec<String> = (1..=4).map(uuid).collect();
        let a = spawn_with_task(&s, &ids[0], A, 1, None);
        let b = spawn_with_task(&s, &ids[1], A, 1, None);
        let c = spawn_with_task(&s, &ids[2], &ids[0], 2, a.task_id);
        let d = spawn_with_task(&s, &ids[3], A, 1, None);
        for id in &ids {
            s.chat_transition(id, Transition::StartTurn).unwrap();
        }
        s.chat_transition(&ids[0], Transition::TurnReview).unwrap();
        s.chat_transition(&ids[1], Transition::TurnFailed).unwrap();
        s.chat_transition(&ids[2], Transition::TurnDone).unwrap();
        // d：Agent 已以 complete_task 結束
        s.complete(d.task_id.unwrap(), "dev", Status::Failed, "gave up")
            .unwrap();
        s.chat_transition(&ids[3], Transition::TurnDone).unwrap();
        s.chat_transition(A, Transition::Close).unwrap();
        assert_eq!(s.threads_close(A).unwrap(), 4, "a, b, d and a's thread c");
        let ended = s.thread_tasks_end().unwrap();
        let status = |c: &Chat| s.get(c.task_id.unwrap()).unwrap().unwrap().status;
        assert_eq!(
            [status(&a), status(&b), status(&c), status(&d)],
            [Status::Done, Status::Failed, Status::Done, Status::Failed]
        );
        assert_eq!(ended.len(), 3);
        assert!(s.thread_tasks_end().unwrap().is_empty(), "only once");
    }

    /// Thread 的任務跟著 Thread：不能轉移 (transfer_task、WebUI) 或 ask_human，拒絕時任務不變；
    /// 封存時只結束由那段 Thread 的 Agent claim 中的 (防禦：被別的 Agent 持有時不動)
    #[test]
    fn thread_tasks_stay_with_their_thread() {
        let (_d, s) = store();
        s.chat_create(A, "lead", "default", "web", None, "lead").unwrap();
        let a = spawn_with_task(&s, &uuid(1), A, 1, None);
        let task = a.task_id.unwrap();
        let err = s.transfer(task, "dev", "web", "dev").unwrap_err();
        assert!(
            err.0.contains("belongs to a thread") && err.0.contains("cannot be transferred"),
            "{}",
            err.0
        );
        // WebUI 的轉移 (actor 為使用者) 也一樣
        assert!(s.transfer(task, "dev", "web", "web:u").is_err());
        let err = s.ask(task, "dev", "which branch?").unwrap_err();
        assert!(err.0.contains("report blocked to the coordinator chat"), "{}", err.0);
        let t = s.get(task).unwrap().unwrap();
        assert_eq!(
            (t.status, t.claimed_by.as_deref(), t.held),
            (Status::Claimed, Some("dev"), false)
        );
        assert!(s.questions(task).unwrap().is_empty());
        // 其他任務照常可以
        let other = s.add("x", "", "user").unwrap();
        s.claim(other, "dev").unwrap();
        s.ask(other, "dev", "which branch?").unwrap();
        // 被別的 Agent 持有的 (舊資料或競態)：封存時不動
        s.conn
            .execute("UPDATE tasks SET claimed_by = 'web' WHERE id = ?1", [task])
            .unwrap();
        s.chat_transition(&uuid(1), Transition::Close).unwrap();
        assert!(s.thread_tasks_end().unwrap().is_empty());
        let t = s.get(task).unwrap().unwrap();
        assert_eq!((t.status, t.claimed_by.as_deref()), (Status::Claimed, Some("web")));
    }

    /// 重新開啟：Thread 的任務取消封存那段 Thread (回到閒置)、回到由它 claim；主對話已封存時拒絕且什麼都不改；
    /// 其他任務回到佇列 (done 也可以)；還沒結束的拒絕
    #[test]
    fn reopening_a_thread_task_unarchives_its_thread() {
        let (_d, s) = store();
        s.chat_create(A, "lead", "default", "web", None, "lead").unwrap();
        let a = spawn_with_task(&s, &uuid(1), A, 1, None);
        let task = a.task_id.unwrap();
        assert!(s.reopen(&Agents::new(), task, "web:u").is_err(), "still claimed");
        s.thread_dequeue(s.thread_queue().unwrap()[0].id).unwrap();
        s.chat_transition(&uuid(1), Transition::Close).unwrap();
        s.thread_tasks_end().unwrap();
        assert_eq!(s.get(task).unwrap().unwrap().status, Status::Done);
        assert!(s.requeue(task, "web").unwrap_err().0.contains("belongs to a thread"));
        assert_eq!(
            s.reopen(&Agents::new(), task, "web:u").unwrap().as_deref(),
            Some(uuid(1).as_str())
        );
        let (t, c) = (s.get(task).unwrap().unwrap(), s.chat(&uuid(1)).unwrap().unwrap());
        assert_eq!(
            (t.status, t.claimed_by.as_deref(), c.state),
            (Status::Claimed, Some("dev"), State::Idle)
        );
        // 再封存一次也照樣結束任務 (封存前的狀態重新記錄)
        s.chat_transition(&uuid(1), Transition::Close).unwrap();
        s.thread_tasks_end().unwrap();
        assert_eq!(s.get(task).unwrap().unwrap().status, Status::Done);
        // 主對話已封存：拒絕，任務與 Thread 都不變
        s.chat_transition(A, Transition::Close).unwrap();
        let err = s.reopen(&Agents::new(), task, "web:u").unwrap_err();
        assert!(err.0.contains("coordinator is archived"), "{}", err.0);
        assert_eq!(s.get(task).unwrap().unwrap().status, Status::Done);
        assert_eq!(s.chat(&uuid(1)).unwrap().unwrap().state, State::Closed);
        // Agent 被刪除或改名後的 Thread：不能取消封存
        s.chat_reopen(&Agents::new(), A).unwrap();
        s.chats_close_agent("dev").unwrap();
        assert!(s.reopen(&Agents::new(), task, "web:u").is_err());
        // 其他任務：done 也回到佇列
        let other = s.add("x", "", "user").unwrap();
        s.claim(other, "dev").unwrap();
        s.complete(other, "dev", Status::Done, "ok").unwrap();
        assert!(
            s.requeue(other, "web").is_err(),
            "requeue is only for failed or cancelled"
        );
        assert_eq!(s.reopen(&Agents::new(), other, "web:u").unwrap(), None);
        assert_eq!(s.get(other).unwrap().unwrap().status, Status::Queued);
    }

    /// 任務被取消、Thread 的回合還在進行中：列出來 (daemon 停止它)
    #[test]
    fn cancelled_thread_tasks_stop_their_turn() {
        let (_d, s) = store();
        s.chat_create(A, "lead", "default", "web", None, "lead").unwrap();
        let a = spawn_with_task(&s, &uuid(1), A, 1, None);
        s.chat_transition(&uuid(1), Transition::StartTurn).unwrap();
        assert!(s.thread_tasks_cancelled_running().unwrap().is_empty());
        s.cancel(a.task_id.unwrap()).unwrap();
        assert_eq!(
            s.thread_tasks_cancelled_running().unwrap(),
            [(uuid(1), a.task_id.unwrap())]
        );
        s.chat_transition(&uuid(1), Transition::TurnFailed).unwrap();
        assert!(s.thread_tasks_cancelled_running().unwrap().is_empty());
    }

    /// daemon 封存主對話 (Agent 被刪除)：回合已結束的 Thread 一併封存，排入的回合與通知丟棄
    #[test]
    fn deleted_coordinators_take_their_threads() {
        let (_d, s) = store();
        s.chat_create(A, "lead", "default", "web", None, "lead").unwrap();
        let (a, b) = (uuid(1), uuid(2));
        for id in [&a, &b] {
            let t = NewThread {
                id,
                agent: "dev",
                environment: "default",
                parent: A,
                title: "t",
                ..Default::default()
            };
            s.thread_spawn(&Agents::new(), &t, "x", "lead").unwrap();
        }
        s.chat_transition(&b, Transition::StartTurn).unwrap();
        s.wake_add(A, "note").unwrap();
        s.chats_close_agent("lead").unwrap();
        assert_eq!(s.chat(&a).unwrap().unwrap().state, State::Closed);
        assert_eq!(
            s.chat(&b).unwrap().unwrap().state,
            State::Running,
            "running threads stay"
        );
        assert_eq!(s.thread_queued(A).unwrap(), 0);
        assert!(s.wakes_pending(A).unwrap().is_empty());
    }

    /// 每段主對話未結束的 Thread 20 段、回合進行中的 4 段；結束主對話時回合已結束的 Thread 一併結束
    #[test]
    fn threads_are_limited_per_coordinator() {
        let (_d, s) = store();
        s.chat_create(A, "lead", "default", "web", None, "lead").unwrap();
        for i in 0..4 {
            s.thread_create(&uuid(i), "dev", "default", A, "t", 0).unwrap();
            s.chat_transition(&uuid(i), Transition::StartTurn).unwrap();
        }
        assert_eq!(s.thread_counts(A).unwrap(), (4, 4));
        assert!(
            s.thread_create(&uuid(10), "dev", "default", A, "t", 0).is_err(),
            "4 running"
        );
        s.chat_transition(&uuid(0), Transition::TurnDone).unwrap();
        // 排入還沒開始的回合也算進行中
        assert!(s.thread_limits(&Agents::new(), A, 0).is_ok());
        assert!(s.thread_limits(&Agents::new(), A, 1).is_err(), "3 running + 1 queued");
        assert!(s.thread_create(&uuid(9), "dev", "default", A, "t", 1).is_err());
        for i in 10..26 {
            s.thread_create(&uuid(i), "dev", "default", A, "t", 0).unwrap();
        }
        assert_eq!(s.thread_counts(A).unwrap(), (20, 3));
        assert!(
            s.thread_create(&uuid(30), "dev", "default", A, "t", 0).is_err(),
            "20 open"
        );
        // 別的主對話不受影響
        let b = uuid(99);
        s.chat_create(&b, "lead", "default", "web", None, "b").unwrap();
        s.thread_create(&uuid(31), "dev", "default", &b, "t", 0).unwrap();
        assert_eq!(s.threads(A).unwrap().len(), 20);
        assert!(s.threads(A).unwrap().iter().all(|t| t.parent.as_deref() == Some(A)));
        // 回合已結束的 (17 段) 一併結束，進行中的 3 段留著
        assert_eq!(s.threads_close(A).unwrap(), 17);
        assert_eq!(s.thread_counts(A).unwrap(), (3, 3));
        assert_eq!(s.chat(&uuid(31)).unwrap().unwrap().state, State::Idle);
    }

    /// 通知：先到的在前、最多累積 50 則 (丟最舊的)；送達後不再列出；每小時的喚醒以回合計 (你送出的下一句附上的不算)
    #[test]
    fn wakes_queue_and_count_per_hour() {
        let (_d, s) = store();
        for i in 0..55 {
            s.wake_add(A, &format!("n{i}")).unwrap();
        }
        let p = s.wakes_pending(A).unwrap();
        assert_eq!(p.len(), MAX_PENDING_WAKES);
        assert_eq!((p[0].1.as_str(), p[49].1.as_str()), ("n5", "n54"));
        assert_eq!(s.wake_chats().unwrap(), [A]);
        let now = time::now_ms();
        s.wakes_delivered(A, &[p[0].0, p[1].0], true).unwrap();
        s.wakes_delivered(A, &[p[2].0], false).unwrap();
        assert_eq!(s.wakes_pending(A).unwrap().len(), 47);
        assert_eq!(
            s.wakes_last_hour(A, now).unwrap(),
            1,
            "one wake turn; the user's message does not count"
        );
        assert_eq!(s.wakes_last_hour(A, now + 3_600_001).unwrap(), 0);
        // 別的對話的 id 不能送達這個對話的通知
        let other = s.wakes_pending(A).unwrap()[0].0;
        s.wakes_delivered("x", &[other], true).unwrap();
        assert_eq!(s.wakes_pending(A).unwrap().len(), 47);
        s.wakes_drop(A).unwrap();
        assert!(s.wakes_pending(A).unwrap().is_empty() && s.wake_chats().unwrap().is_empty());
    }

    #[test]
    fn state_table() {
        use State::*;
        use Transition::*;
        let all = [Running, Waiting, Idle, Failed, Closed];
        let ts = [StartTurn, Ask, Answered, TurnDone, TurnFailed, Close];
        let want = |s: State, t: Transition| match (s, t) {
            (Idle, StartTurn) | (Failed, StartTurn) => Some(Running),
            (Running, Ask) => Some(Waiting),
            (Waiting, Answered) => Some(Running),
            (Running, TurnDone) | (Waiting, TurnDone) => Some(Idle),
            (Running, TurnFailed) | (Waiting, TurnFailed) => Some(Failed),
            (Idle, Close) | (Failed, Close) => Some(Closed),
            _ => None,
        };
        for s in all {
            for t in ts {
                assert_eq!(next(s, t), want(s, t), "{s:?} {t:?}");
            }
        }
        // closed 不能再做任何事；running 不能再開始 (回合進行中送出要先停止)
        assert!(ts.iter().all(|t| next(Closed, *t).is_none()));
        assert_eq!(next(Running, StartTurn), None);
        assert_eq!(next(Waiting, Ask), None, "one question at a time");
    }

    #[test]
    fn title_set_by_agent_does_not_override_user() {
        let (_d, s) = store();
        s.chat_create(A, "main", "default", "web", None, "第一句").unwrap();
        assert!(s.chat_set_title(A, "匯出 CSV", TitleBy::Agent).unwrap());
        assert_eq!(s.chat(A).unwrap().unwrap().title, "匯出 CSV");
        // agent 可以再改 (只要使用者沒改過)
        assert!(s.chat_set_title(A, "匯出 CSV 與測試", TitleBy::Agent).unwrap());
        assert!(s.chat_set_title(A, "我的標題", TitleBy::User).unwrap());
        assert!(!s.chat_set_title(A, "agent 的標題", TitleBy::Agent).unwrap());
        assert_eq!(s.chat(A).unwrap().unwrap().title, "我的標題");
        // 使用者可以再改
        assert!(s.chat_set_title(A, "再改", TitleBy::User).unwrap());
        assert_eq!(s.chat(A).unwrap().unwrap().title, "再改");
        assert!(
            s.chat_set_title("00000000-0000-0000-0000-000000000000", "x", TitleBy::User)
                .is_err()
        );
    }

    #[test]
    fn store_round_trip() {
        let (_d, s) = store();
        let c = s
            .chat_create(
                A,
                "main",
                "default",
                "web",
                None,
                "\n  在 team/app 加上匯出 CSV\n第二行",
            )
            .unwrap();
        assert_eq!(c.state, State::Idle);
        assert_eq!(c.title, "在 team/app 加上匯出 CSV");
        assert!(
            s.chat_create(A, "main", "default", "web", None, "x").is_err(),
            "duplicate id"
        );
        let c = s.chat_transition(A, Transition::StartTurn).unwrap();
        assert_eq!((c.state, c.turn), (State::Running, 1));
        assert!(s.chat_transition(A, Transition::StartTurn).is_err());
        assert!(
            s.chat_transition(A, Transition::Close).is_err(),
            "cannot close a running chat"
        );
        assert!(s.chat(A).unwrap().unwrap().state.active());
        let c = s.chat_transition(A, Transition::TurnDone).unwrap();
        assert_eq!(c.state, State::Idle);
        let c = s.chat_transition(A, Transition::StartTurn).unwrap();
        assert_eq!(c.turn, 2);
        assert_eq!(s.chats_interrupted().unwrap().len(), 1);
        assert_eq!(s.chat(A).unwrap().unwrap().state, State::Failed);
        assert_eq!(s.chats_close_agent("main").unwrap(), 1);
        assert_eq!(s.chat(A).unwrap().unwrap().state, State::Closed);
        assert!(s.chats(false, 10).unwrap().is_empty());
        assert_eq!(s.chats(true, 10).unwrap().len(), 1);
    }

    #[test]
    fn open_chats_are_capped() {
        let (_d, s) = store();
        for i in 0..MAX_OPEN {
            s.chat_create(
                &format!("00000000-0000-4000-8000-{i:012}"),
                "main",
                "default",
                "web",
                None,
                "x",
            )
            .unwrap();
        }
        assert!(s.chat_create(A, "main", "default", "web", None, "x").is_err());
        // Auto 的對話不受限，也不算進 web 的上限
        s.chat_create(A, "main", "default", "auto", Some(1), "x").unwrap();
        assert_eq!(s.chats_open_web().unwrap(), MAX_OPEN);
    }

    #[test]
    fn auto_chats_do_not_block_web_chats() {
        let (_d, s) = store();
        for i in 0..=MAX_OPEN {
            s.chat_create(
                &format!("00000000-0000-4000-8000-{i:012}"),
                "main",
                "default",
                "auto",
                Some(1),
                "x",
            )
            .unwrap();
        }
        s.chat_create(A, "main", "default", "web", None, "x").unwrap();
        assert_eq!(s.chats_open_web().unwrap(), 1);
    }

    /// 超過 1000 段時，最舊的已結束對話也會被清理
    #[test]
    fn prune_reaches_past_the_newest_thousand() {
        let (_d, s) = store();
        let day = 86_400_000;
        let now = 100 * day;
        for i in 0..1100 {
            s.chat_create(
                &format!("00000000-0000-4000-8000-{i:012}"),
                "main",
                "default",
                "auto",
                Some(1),
                "x",
            )
            .unwrap();
        }
        // 最舊的 100 段 31 天前結束，其餘 1 天前
        s.conn
            .execute(
                "UPDATE chats SET state = 'closed', updated_ms = CASE WHEN id < '00000000-0000-4000-8000-000000000100' THEN ?1 ELSE ?2 END",
                params![now - 31 * day, now - day],
            )
            .unwrap();
        let gone = s.chats_prune(now, u64::MAX).unwrap();
        assert_eq!(gone.len(), 100);
        assert_eq!(gone[0], "00000000-0000-4000-8000-000000000000");
        assert_eq!(s.chats(true, 1000).unwrap().len(), 1000);
    }

    #[test]
    fn prune_order() {
        let (_d, s) = store();
        let day = 86_400_000;
        let now = 100 * day;
        let ids = [
            "00000000-0000-4000-8000-000000000001",
            "00000000-0000-4000-8000-000000000002",
            "00000000-0000-4000-8000-000000000003",
            "00000000-0000-4000-8000-000000000004",
        ];
        for id in ids {
            s.chat_create(id, "main", "default", "web", None, "x").unwrap();
        }
        let set = |id: &str, state: &str, updated: i64, bytes: i64| {
            s.conn
                .execute(
                    "UPDATE chats SET state = ?2, updated_ms = ?3, bytes = ?4 WHERE id = ?1",
                    params![id, state, updated, bytes],
                )
                .unwrap();
        };
        // 1：closed 31 天前 → 刪；2：idle 31 天沒活動 → closed (最後活動改為現在，再保留 30 天)；
        // 3：closed 1 天前，超過合計上限 → 刪；4：running (未結束) → 不刪
        // 合計 10 + 10 + 100 + 1000 = 1120；刪 1 後 1110 > 1050，再刪 3 後 1010 ≤ 1050，2 留下
        set(ids[0], "closed", now - 31 * day, 10);
        set(ids[1], "idle", now - 31 * day, 10);
        set(ids[2], "closed", now - day, 100);
        set(ids[3], "running", now - 40 * day, 1000);
        let gone = s.chats_prune(now, 1050).unwrap();
        assert_eq!(gone, [ids[0], ids[2]]);
        let closed = s.chat(ids[1]).unwrap().unwrap();
        assert_eq!((closed.state, closed.updated_ms), (State::Closed, now));
        assert_eq!(s.chat(ids[3]).unwrap().unwrap().state, State::Running);
        // 關閉後 29 天還在，30 天又 1 毫秒後刪除 (沒有活動 30 天關閉、關閉 30 天刪除：共 60 天)
        assert!(s.chats_prune(now + 29 * day, u64::MAX).unwrap().is_empty());
        assert_eq!(s.chats_prune(now + 30 * day + 1, u64::MAX).unwrap(), [ids[1]]);
        // 合計在上限內的已結束對話不刪
        let (_d, s) = store();
        s.chat_create(ids[0], "main", "default", "web", None, "x").unwrap();
        s.conn
            .execute(
                "UPDATE chats SET state = 'closed', updated_ms = ?1, bytes = 10",
                [now - day],
            )
            .unwrap();
        assert!(s.chats_prune(now, 1000).unwrap().is_empty());
    }

    /// 刪除有任務的 Thread (合計超過上限、30 天清理)：還沒結束的任務依封存規則結束 (待審查、閒置為 done，
    /// 失敗為 failed，已封存的依封存前的狀態)，事件記 "the thread was deleted by cleanup"；之後 Agent 不再持有任務
    #[test]
    fn pruned_threads_end_their_tasks() {
        let (_d, s) = store();
        let day = 86_400_000;
        let now = 100 * day;
        s.chat_create(A, "lead", "default", "web", None, "lead").unwrap();
        let ids: Vec<String> = (1..=4).map(uuid).collect();
        let th: Vec<Chat> = ids.iter().map(|id| spawn_with_task(&s, id, A, 1, None)).collect();
        for id in &ids {
            s.chat_transition(id, Transition::StartTurn).unwrap();
        }
        s.chat_transition(&ids[0], Transition::TurnReview).unwrap();
        s.chat_transition(&ids[1], Transition::TurnFailed).unwrap();
        s.chat_transition(&ids[2], Transition::TurnDone).unwrap();
        s.chat_transition(&ids[3], Transition::TurnFailed).unwrap();
        // 4：已封存 (封存前為失敗)，tick 還沒結束它的任務
        s.chat_transition(&ids[3], Transition::Close).unwrap();
        let set = |id: &str, updated: i64, bytes: i64| {
            s.conn
                .execute(
                    "UPDATE chats SET updated_ms = ?2, bytes = ?3 WHERE id = ?1",
                    params![id, updated, bytes],
                )
                .unwrap();
        };
        // 主對話留著 (最新)；4 已封存 31 天 → 刪；1、2、3 超過合計上限 → 依序刪
        set(A, now, 10);
        set(&ids[0], now - 3 * day, 100);
        set(&ids[1], now - 2 * day, 100);
        set(&ids[2], now - day, 100);
        set(&ids[3], now - 31 * day, 100);
        let gone = s.chats_prune(now, 10).unwrap();
        assert_eq!(gone, [ids[3].clone(), ids[0].clone(), ids[1].clone(), ids[2].clone()]);
        let task = |c: &Chat| s.get(c.task_id.unwrap()).unwrap().unwrap();
        assert_eq!(
            th.iter().map(|c| task(c).status).collect::<Vec<_>>(),
            [Status::Done, Status::Failed, Status::Done, Status::Failed]
        );
        for c in &th {
            let t = task(c);
            assert_eq!(t.result.as_deref(), Some("the thread was deleted by cleanup"));
            assert!(
                s.task_events(t.id, 50)
                    .unwrap()
                    .iter()
                    .any(|e| e.2 == t.status.as_str())
            );
        }
        assert!(s.claimed_by("dev").unwrap().is_empty(), "dev can be renamed or deleted");
        // 主對話 (沒有任務) 照常留下
        assert!(s.chat(A).unwrap().is_some());
    }

    /// 合計超過上限、已結束的刪完仍超過時：依最後活動由舊到新刪除 idle、failed (回合進行中的不刪)；
    /// 刪除的對話，Auto 執行紀錄的 chat_id 清除
    #[test]
    fn prune_over_total_reaches_open_chats_and_clears_auto_runs() {
        let (_d, s) = store();
        let day = 86_400_000;
        let now = 100 * day;
        let ids = [
            "00000000-0000-4000-8000-000000000001",
            "00000000-0000-4000-8000-000000000002",
            "00000000-0000-4000-8000-000000000003",
            "00000000-0000-4000-8000-000000000004",
        ];
        for (i, (state, updated, bytes)) in [
            ("closed", now - day, 300),
            ("idle", now - 3 * day, 400),
            ("failed", now - 2 * day, 500),
            ("waiting", now - 9 * day, 600),
        ]
        .into_iter()
        .enumerate()
        {
            s.chat_create(ids[i], "main", "default", "auto", Some(1), "x").unwrap();
            s.conn
                .execute(
                    "UPDATE chats SET state = ?2, updated_ms = ?3, bytes = ?4 WHERE id = ?1",
                    params![ids[i], state, updated, bytes],
                )
                .unwrap();
        }
        let t = s.add("t", "", "user").unwrap();
        let run = s.auto_run_start("main", t, "0123456789abcdef").unwrap();
        s.auto_run_chat(run, ids[1]).unwrap();
        // 合計 1800，上限 1000：刪 closed (1500)、最舊的 idle (1100)、再下一個 failed (600 ≤ 1000)；waiting 不刪
        let gone = s.chats_prune(now, 1000).unwrap();
        assert_eq!(gone, [ids[0], ids[1], ids[2]]);
        assert_eq!(s.chat(ids[3]).unwrap().unwrap().state, State::Waiting);
        let chat_id: Option<String> = s
            .conn
            .query_row("SELECT chat_id FROM auto_runs WHERE id = ?1", [run], |r| r.get(0))
            .unwrap();
        assert_eq!(chat_id, None);
        // 在上限內：不再刪
        assert!(s.chats_prune(now, 1000).unwrap().is_empty());
    }

    fn numbered(seqs: std::ops::RangeInclusive<u64>) -> Vec<ChatEvent> {
        seqs.map(|seq| ChatEvent {
            seq,
            ..event("text", Some("x".repeat(100)))
        })
        .collect()
    }

    /// 分成幾個檔案的對話：每個起點、每種頁大小都接得起來，不重複也不少
    #[test]
    fn events_read_across_rotated_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ab-1.jsonl");
        for r in [1..=9, 10..=10, 11..=25] {
            let last = *r.end();
            append(&path, &numbered(r), ok).unwrap();
            make_room(&path, last, 1, u64::MAX).unwrap();
        }
        assert!(!path.exists());
        // 剛換檔、還沒有新的檔案
        assert_eq!(read_after(&path, 0, 99).unwrap().0.len(), 25);
        append(&path, &numbered(26..=30), ok).unwrap();
        // 別段對話與格式不符的檔名不算
        for other in [
            "ab-12.3.jsonl",
            "ab-1.x.jsonl",
            "ab-1.07.jsonl",
            "ab-1.+7.jsonl",
            "ab-1..jsonl",
            "ab-1.5.jsonl.bak",
        ] {
            append(&dir.path().join(other), &numbered(900..=901), ok).unwrap();
        }
        assert_eq!(
            rotated(&path).unwrap().iter().map(|r| r.0).collect::<Vec<_>>(),
            [9, 10, 25]
        );
        let seqs = |e: &[ChatEvent]| e.iter().map(|e| e.seq).collect::<Vec<_>>();
        for limit in [1, 2, 7, 30, 99] {
            for at in 0..=31u64 {
                let (got, more) = read_after(&path, at, limit).unwrap();
                let end = (at + limit as u64).min(30);
                assert_eq!(
                    (seqs(&got), more),
                    ((at + 1..=end).collect(), end < 30),
                    "after {at} limit {limit}"
                );
                let (got, more) = read_before(&path, 0, at + 1, limit, usize::MAX).unwrap();
                let last = at.min(30);
                let from = (last + 1).saturating_sub(limit as u64).max(1);
                if from <= last {
                    assert_eq!(
                        (seqs(&got), more),
                        ((from..=last).collect(), from > 1),
                        "before {} limit {limit}",
                        at + 1
                    );
                }
            }
        }
        // `after` 以前的不給，也不算「還有更多」
        let (got, more) = read_before(&path, 8, 12, 99, usize::MAX).unwrap();
        assert_eq!((seqs(&got), more), (vec![9, 10, 11], false));
        // 大小上限：留最新的，至少一筆
        let one = serde_json::to_vec(&numbered(30..=30)[0]).unwrap().len() + 1;
        let (got, more) = read_before(&path, 0, 31, 99, one * 2).unwrap();
        assert_eq!((seqs(&got), more), (vec![29, 30], true));
        let (got, more) = read_before(&path, 0, 31, 99, 1).unwrap();
        assert_eq!((seqs(&got), more), (vec![30], true));
    }

    #[test]
    fn the_last_seq_comes_from_the_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ab.jsonl");
        assert_eq!(last_seq(&path).unwrap(), None);
        assert_eq!(read_before(&path, 0, u64::MAX, 9, usize::MAX).unwrap(), (vec![], false));
        for n in 1..=40 {
            append(&path, &numbered(n..=n), ok).unwrap();
            assert_eq!(last_seq(&path).unwrap(), Some(n));
        }
        // 讀不到序號的行：看前一行
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        std::io::Write::write_all(&mut f, b"not json\n{\"seq\":").unwrap();
        assert_eq!(last_seq(&path).unwrap(), Some(40));
        // 剛換檔：看換下來的檔名
        make_room(&path, 40, 1, u64::MAX).unwrap();
        assert_eq!(last_seq(&path).unwrap(), Some(40));
        let (got, more) = read_before(&path, 0, u64::MAX, 2, usize::MAX).unwrap();
        assert_eq!(
            (got.iter().map(|e| e.seq).collect::<Vec<_>>(), more),
            (vec![39, 40], true)
        );
    }

    /// 換下來的檔案是 symlink 時拒絕，不讀到別處；已有同名檔案時不覆蓋
    #[test]
    fn rotated_files_are_not_followed_or_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ab.jsonl");
        append(&path, &numbered(6..=9), ok).unwrap();
        let secret = dir.path().join("secret");
        append(&secret, &numbered(1..=5), ok).unwrap();
        std::os::unix::fs::symlink(&secret, dir.path().join("ab.5.jsonl")).unwrap();
        assert!(read_after(&path, 0, 99).is_err());
        assert_eq!(read_after(&path, 5, 99).unwrap().0.len(), 4);
        let taken = dir.path().join("ab.9.jsonl");
        std::fs::write(&taken, b"keep").unwrap();
        assert!(make_room(&path, 9, 1, u64::MAX).is_err());
        assert_eq!(std::fs::read(&taken).unwrap(), b"keep");
        assert!(path.exists());
    }

    #[test]
    fn event_files_belong_to_their_chat() {
        assert_eq!(file_chat("ab-1.jsonl"), Some("ab-1"));
        assert_eq!(file_chat("ab-1.25.jsonl"), Some("ab-1"));
        for other in ["ab-1.x.jsonl", "ab-1.images", "ab-1.1.2.jsonl", "ab-1.stop", "x"] {
            assert_eq!(file_chat(other), None, "{other}");
        }
    }

    /// 清單的上限：超過時標示還有更多；上限本身最多 MAX_LIST
    #[test]
    fn chat_list_reports_more() {
        let (_d, s) = store();
        for i in 0..3 {
            s.chat_create(
                &format!("00000000-0000-4000-8000-{i:012}"),
                "main",
                "default",
                "web",
                None,
                "x",
            )
            .unwrap();
        }
        let (list, more) = s.chats_page(true, 2).unwrap();
        assert_eq!((list.len(), more), (2, true));
        let (list, more) = s.chats_page(true, 3).unwrap();
        assert_eq!((list.len(), more), (3, false));
        assert_eq!(s.chats_page(true, usize::MAX).unwrap().0.len(), 3);
        // 全部：未封存的在前 (最近封存的不會擠掉很久沒有活動的未封存對話)
        let old = "00000000-0000-4000-8000-000000000000";
        s.conn
            .execute("UPDATE chats SET updated_ms = 1 WHERE id = ?1", [old])
            .unwrap();
        for i in 1..3 {
            s.conn
                .execute(
                    "UPDATE chats SET state = 'closed', updated_ms = ?2 WHERE id = ?1",
                    params![format!("00000000-0000-4000-8000-{i:012}"), 1_000_000 + i],
                )
                .unwrap();
        }
        let (list, more) = s.chats_page(true, 1).unwrap();
        assert_eq!((list[0].id.as_str(), more), (old, true));
        // 大廳的不擠掉其他未封存的，列出時依時間
        let lobby = "00000000-0000-4000-8000-000000000009";
        s.chat_create(lobby, "main", "default", "lobby", None, "x").unwrap();
        assert_eq!(s.chats_page(true, 1).unwrap().0[0].id, old);
        let ids: Vec<String> = s.chats_page(false, 2).unwrap().0.into_iter().map(|c| c.id).collect();
        assert_eq!(ids, [lobby, old]);
    }

    #[test]
    fn environment_rename_moves_chats() {
        let (_d, s) = store();
        s.chat_create(A, "main", "web", "web", None, "x").unwrap();
        s.chat_create(
            "00000000-0000-4000-8000-000000000001",
            "other",
            "webx",
            "web",
            None,
            "x",
        )
        .unwrap();
        assert_eq!(s.chats_rename_environment("web", "api").unwrap(), 1);
        assert_eq!(s.chat(A).unwrap().unwrap().environment, "api");
        assert_eq!(
            s.chat("00000000-0000-4000-8000-000000000001")
                .unwrap()
                .unwrap()
                .environment,
            "webx",
            "exact names only"
        );
    }

    #[test]
    fn init_line_marks_the_session() {
        assert!(is_init(r#"{"type":"system","subtype":"init","session_id":"x"}"#));
        for not in [
            r#"{"type":"result","subtype":"success","is_error":true,"result":"Invalid API key"}"#,
            r#"{"type":"system","subtype":"api_retry","note":"init"}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"\"init\""}]},"subtype":"init"}"#,
            r#"{"type":"system","subtype":"init""#,
            "",
        ] {
            assert!(!is_init(not), "{not}");
        }
    }

    /// `append` 的 `commit`：不做事
    fn ok(_: u64) -> Result<()> {
        Ok(())
    }

    /// 二分搜尋：任何 after 都與從頭掃描的結果相同 (含檔尾、超過最後一筆、行長不一)
    #[test]
    fn read_after_seeks_like_a_full_scan() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.jsonl");
        let evs: Vec<ChatEvent> = (1..=40)
            .map(|i| ChatEvent {
                seq: i,
                ..event("text", Some("y".repeat((i as usize * 37) % 300)))
            })
            .collect();
        append(&path, &evs, ok).unwrap();
        let len = std::fs::metadata(&path).unwrap().len();
        let mut r = std::io::BufReader::new(std::fs::File::open(&path).unwrap());
        // 第 n 行的行首
        let text = std::fs::read_to_string(&path).unwrap();
        let mut starts = vec![0u64];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                starts.push(i as u64 + 1);
            }
        }
        for after in 0..=45u64 {
            let want = if after == 0 {
                0
            } else {
                starts[(after as usize).min(40)]
            };
            assert_eq!(seek_after(&mut r, len, after).unwrap(), want, "after {after}");
            let (got, more) = read_after(&path, after, 5).unwrap();
            let want: Vec<u64> = (after + 1..=40).take(5).collect();
            assert_eq!(got.iter().map(|e| e.seq).collect::<Vec<_>>(), want, "after {after}");
            assert_eq!(more, after + 5 < 40);
        }
        // 格式不符的行：改為從頭讀，結果仍正確
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        std::io::Write::write_all(&mut f, b"garbage\n").unwrap();
        append(
            &path,
            &[ChatEvent {
                seq: 41,
                ..event("text", Some("z".into()))
            }],
            ok,
        )
        .unwrap();
        let (got, _) = read_after(&path, 39, 10).unwrap();
        assert_eq!(got.iter().map(|e| e.seq).collect::<Vec<_>>(), [40, 41]);
    }

    /// 合計大小的上限：剛好等於時放得下，多 1 byte 就留到下一頁；單一事件超過時仍給一個
    #[test]
    fn read_page_stops_at_the_byte_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.jsonl");
        let evs: Vec<ChatEvent> = (1..=5)
            .map(|i| ChatEvent {
                seq: i,
                ..event("text", Some("\n".repeat(100)))
            })
            .collect();
        append(&path, &evs, ok).unwrap();
        // 每行長度相同 (含換行)
        let line = std::fs::metadata(&path).unwrap().len() as usize / 5;
        let page = |after, limit, max| {
            let (got, more) = read_page(&path, after, limit, max).unwrap();
            (got.iter().map(|e| e.seq).collect::<Vec<_>>(), more)
        };
        assert_eq!(page(0, 10, line * 2), (vec![1, 2], true));
        assert_eq!(page(0, 10, line * 2 - 1), (vec![1], true));
        assert_eq!(page(0, 1, line * 2), (vec![1], true));
        assert_eq!(page(3, 10, line * 2), (vec![4, 5], false));
        assert_eq!(page(0, 10, 0), (vec![1], true));
        assert_eq!(page(4, 10, 0), (vec![5], false));
    }

    #[test]
    fn line_seq_reads_only_the_leading_number() {
        let line = serde_json::to_string(&ChatEvent {
            seq: 42,
            ..event("text", Some("{\"seq\":1,".into()))
        })
        .unwrap();
        assert_eq!(line_seq(&line), Some(42));
        for bad in [
            "",
            "{\"seq\":,",
            "{\"seq\":-1,",
            "{\"seq\":1e3,",
            "{\"seq\": 1,",
            "{\"ts_ms\":1,\"seq\":2,",
            "{\"seq\":99999999999999999999999,",
            "{\"seq\":12",
        ] {
            assert_eq!(line_seq(bad), None, "{bad}");
        }
    }

    #[test]
    fn event_file_append_and_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.jsonl");
        assert_eq!(read_after(&path, 0, 10).unwrap(), (vec![], false));
        let evs: Vec<ChatEvent> = (1..=5)
            .map(|i| ChatEvent {
                seq: i,
                ..event("text", Some(format!("e{i}")))
            })
            .collect();
        append(&path, &evs[..2], ok).unwrap();
        let size = append(&path, &evs[2..], ok).unwrap();
        assert_eq!(size, std::fs::metadata(&path).unwrap().len());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let (got, more) = read_after(&path, 1, 2).unwrap();
        assert_eq!(got.iter().map(|e| e.seq).collect::<Vec<_>>(), [2, 3]);
        assert!(more);
        let (got, more) = read_after(&path, 3, 10).unwrap();
        assert_eq!(got.iter().map(|e| e.seq).collect::<Vec<_>>(), [4, 5]);
        assert!(!more);
        // symlink：寫入與讀取都拒絕
        let link = dir.path().join("link.jsonl");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(append(&link, &evs[..1], ok).is_err());
        assert!(read_after(&link, 0, 10).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 5);
    }

    /// 失敗的附加截回原本的長度 (之後的序號不重複)；檔尾有殘缺的行時另起一行，後面的事件讀得到
    #[test]
    fn failed_appends_leave_no_partial_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.jsonl");
        let ev = |seq: u64| ChatEvent {
            seq,
            ..event("text", Some(format!("e{seq}")))
        };
        let seqs = || -> Vec<u64> { read_after(&path, 0, 10).unwrap().0.iter().map(|e| e.seq).collect() };
        append(&path, &[ev(1)], ok).unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(append(&path, &[ev(2)], |_| Err(Error::new("db is locked"))).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        append(&path, &[ev(2)], ok).unwrap();
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        std::io::Write::write_all(&mut f, b"{\"seq\":3,\"ts").unwrap();
        let size = append(&path, &[ev(3), ev(4)], ok).unwrap();
        assert_eq!(size, std::fs::metadata(&path).unwrap().len());
        assert_eq!(seqs(), [1, 2, 3, 4]);
    }

    #[test]
    fn event_path_rejects_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::open_at(&dir.path().join("u")).unwrap();
        assert!(event_path(&home, "../x").is_err());
        assert!(event_path(&home, "a/b").is_err());
        assert!(event_path(&home, "").is_err());
        assert!(
            event_path(&home, A)
                .unwrap()
                .ends_with(format!("state/chats/{A}.jsonl"))
        );
    }

    fn no_mask(s: &str) -> String {
        s.replace("sekrit-token-123", "[secret]")
    }

    fn use_line(name: &str, id: &str, input: &str) -> String {
        format!(
            r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"{id}","name":"{name}","input":{input}}}]}}}}"#
        )
    }

    fn result_line(id: &str, text: &str, error: bool) -> String {
        format!(
            r#"{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"{id}","content":"{text}","is_error":{error}}}]}}}}"#
        )
    }

    fn steps(p: &Plan) -> Vec<(Option<&str>, &str, &str)> {
        p.steps
            .iter()
            .map(|s| (s.id.as_deref(), s.text.as_str(), s.status.as_str()))
            .collect()
    }

    #[test]
    fn plan_follows_todo_write() {
        let mut p = Plan::default();
        assert!(!p.feed(
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"hi"}]}}"#,
            &no_mask
        ));
        let first = use_line(
            "TodoWrite",
            "t1",
            r#"{"todos":[{"content":"read  the\ncode","status":"completed","activeForm":"x"},{"content":"fix sekrit-token-123","status":"in_progress"},{"content":"test","status":"weird"},{"status":"pending"}]}"#,
        );
        assert!(p.feed(&first, &no_mask));
        // 空白合併成一個、秘密遮蔽、不認得的狀態為 pending、沒有文字的項目略過
        assert_eq!(
            steps(&p),
            [
                (None, "read the code", "completed"),
                (None, "fix [secret]", "in_progress"),
                (None, "test", "pending")
            ]
        );
        assert!(!p.feed(&first, &no_mask), "same list is no change");
        // 整份取代
        assert!(p.feed(
            &use_line(
                "TodoWrite",
                "t2",
                r#"{"todos":[{"content":"only","status":"completed"}]}"#
            ),
            &no_mask
        ));
        assert_eq!(steps(&p), [(None, "only", "completed")]);
        // 看不見的字元換掉、截斷、項目數上限
        let long = "a".repeat(MAX_PLAN_TEXT + 50);
        let many: Vec<String> = (0..MAX_PLAN_STEPS + 5)
            .map(|i| format!(r#"{{"content":"s{i}\u202e{long}","status":"pending"}}"#))
            .collect();
        p.feed(
            &use_line("TodoWrite", "t3", &format!(r#"{{"todos":[{}]}}"#, many.join(","))),
            &no_mask,
        );
        assert_eq!(p.steps.len(), MAX_PLAN_STEPS);
        assert_eq!(p.steps[0].text.chars().count(), MAX_PLAN_TEXT);
        assert!(p.steps[0].text.starts_with("s0\u{FFFD}a"));
        // 輸入不是清單時不變
        assert!(!p.feed(&use_line("TodoWrite", "t4", r#"{"todos":"nope"}"#), &no_mask));
    }

    #[test]
    fn plan_follows_task_create_and_update() {
        let mut p = Plan::parse(Some(r#"{"steps":[{"text":"old todo","status":"pending"}]}"#));
        assert!(p.feed(
            &use_line("TaskCreate", "c1", r#"{"subject":"plan","description":"d"}"#),
            &no_mask
        ));
        assert!(p.feed(&use_line("TaskCreate", "c2", r#"{"subject":"build"}"#), &no_mask));
        // TodoWrite 的清單被 Task 取代；編號取自結果
        assert_eq!(steps(&p), [(None, "plan", "pending"), (None, "build", "pending")]);
        assert!(p.feed(
            &result_line("c1", "Task #1 created successfully: plan", false),
            &no_mask
        ));
        assert!(p.feed(
            &result_line("c2", "Task #2 created successfully: build", false),
            &no_mask
        ));
        assert_eq!(
            steps(&p),
            [(Some("1"), "plan", "pending"), (Some("2"), "build", "pending")]
        );
        // 建立失敗：移除
        p.feed(&use_line("TaskCreate", "c3", r#"{"subject":"bad"}"#), &no_mask);
        assert!(p.feed(&result_line("c3", "error", true), &no_mask));
        assert_eq!(p.steps.len(), 2);
        // 更新狀態與文字；編號可帶 #；對不上的不變
        assert!(p.feed(
            &use_line("TaskUpdate", "u1", r##"{"taskId":"#1","status":"completed"}"##),
            &no_mask
        ));
        assert!(p.feed(
            &use_line(
                "TaskUpdate",
                "u2",
                r#"{"taskId":"2","status":"in_progress","subject":"build it"}"#
            ),
            &no_mask
        ));
        assert!(!p.feed(
            &use_line("TaskUpdate", "u3", r#"{"taskId":"9","status":"completed"}"#),
            &no_mask
        ));
        assert_eq!(
            steps(&p),
            [(Some("1"), "plan", "completed"), (Some("2"), "build it", "in_progress")]
        );
        // 跨回合：存成 JSON 再讀回 (還沒有結果的 TaskCreate 也保留)
        p.feed(&use_line("TaskCreate", "c4", r#"{"subject":"ship"}"#), &no_mask);
        let mut back = Plan::parse(Some(&serde_json::to_string(&p).unwrap()));
        assert!(back.feed(&result_line("c4", "Task #3 created", false), &no_mask));
        assert!(back.feed(
            &use_line("TaskUpdate", "u4", r#"{"taskId":"1","status":"deleted"}"#),
            &no_mask
        ));
        assert_eq!(
            steps(&back),
            [(Some("2"), "build it", "in_progress"), (Some("3"), "ship", "pending")]
        );
        let v = back.view(true).unwrap();
        assert_eq!((v.done, v.total, v.current.as_deref()), (0, 2, Some("build it")));
        assert_eq!(v.steps.len(), 2);
        assert_eq!(v.steps[1].text, "ship");
        // 清單只帶進度
        let brief = back.view(false).unwrap();
        assert_eq!((brief.done, brief.total, brief.steps.len()), (0, 2, 0));
        // 提醒：沒標完成的編號；沒有變動時只提醒一次 (跨回合)，有變動後再提醒；全部完成後不提醒
        let said = back.remind().unwrap();
        assert!(
            said.starts_with("\n\n[uran] ") && said.contains("2 項沒標完成 (#2、#3)"),
            "{said}"
        );
        assert!(
            !said.contains("build it") && !said.contains("ship"),
            "the agent's own text is not repeated"
        );
        let mut told = Plan::parse(Some(&serde_json::to_string(&back).unwrap()));
        assert_eq!(told.remind(), None);
        assert!(!told.feed(
            &use_line("TaskUpdate", "r1", r#"{"taskId":"9","status":"completed"}"#),
            &no_mask
        ));
        assert_eq!(told.remind(), None, "nothing changed");
        for (id, left) in [("2", Some("1 項沒標完成 (#3)")), ("3", None)] {
            let line = format!(r#"{{"taskId":"{id}","status":"completed"}}"#);
            assert!(told.feed(&use_line("TaskUpdate", "r2", &line), &no_mask));
            let said = told.remind();
            assert_eq!(said.is_some(), left.is_some());
            assert!(left.is_none_or(|l| said.unwrap().contains(l)));
        }
        // 壞掉的 JSON 當成沒有計畫
        assert_eq!(Plan::parse(Some("{")).view(true), None);
        // 使用者的訊息 (type user) 裡的 tool_use 不算
        let fake = r#"{"type":"user","message":{"content":[{"type":"tool_use","id":"x","name":"TaskCreate","input":{"subject":"injected"}}]}}"#;
        assert!(!back.feed(fake, &no_mask));
        // subagent 的 TodoWrite 不取代這段對話的計畫
        let sub = r#"{"type":"assistant","parent_tool_use_id":"toolu_9","message":{"content":[{"type":"tool_use","id":"s1","name":"TodoWrite","input":{"todos":[{"content":"sub","status":"pending"}]}}]}}"#;
        assert!(!back.feed(sub, &no_mask));
        let main = r#"{"type":"assistant","parent_tool_use_id":null,"message":{"content":[{"type":"tool_use","id":"s2","name":"TaskUpdate","input":{"taskId":"3","status":"completed"}}]}}"#;
        assert!(back.feed(main, &no_mask));
        // 50 項的 TodoWrite 之後仍可改用 TaskCreate (先清掉 TodoWrite 的清單)
        let mut full = Plan::default();
        let many: Vec<String> = (0..MAX_PLAN_STEPS)
            .map(|i| format!(r#"{{"content":"t{i}","status":"pending"}}"#))
            .collect();
        full.feed(
            &use_line("TodoWrite", "w", &format!(r#"{{"todos":[{}]}}"#, many.join(","))),
            &no_mask,
        );
        assert!(full.feed(&use_line("TaskCreate", "n1", r#"{"subject":"fresh"}"#), &no_mask));
        assert_eq!(steps(&full), [(None, "fresh", "pending")]);
    }

    #[test]
    fn the_reply_target_is_taken_out_of_the_reply() {
        let ok = split_reply_to;
        assert_eq!(ok("<reply-to>修登入</reply-to>\n\n好了"), (Some("修登入"), "好了"));
        assert_eq!(ok("\n<reply-to> a </reply-to> \nb\nc"), (Some("a"), "b\nc"));
        assert_eq!(ok("<reply-to>a</reply-to>"), (Some("a"), ""));
        let long = format!("<reply-to>{}</reply-to>\nx", "字".repeat(MAX_OPENING + 1));
        for same in [
            "plain",
            "<reply-to></reply-to>\nx",
            "<reply-to>a</reply-to> x",
            "<reply-to>a\nb</reply-to>\nx",
            "<reply-to>a</reply-to><reply-to>b</reply-to>\nx",
            "x\n<reply-to>a</reply-to>",
            "```\n<reply-to>a</reply-to>\n```",
            long.as_str(),
        ] {
            assert_eq!(ok(same), (None, same), "{same:?}");
        }
        // 秘密先遮蔽；回合的結果也移除
        let mask = |s: &str| s.replace("sekrit-token-123", "[secret]");
        let said = "<reply-to>use sekrit-token-123</reply-to>\ndone\n<replies>\nok\n</replies>";
        let line = serde_json::json!({"type": "assistant", "message": {"content": [{"type": "text", "text": said}]}});
        let e = &parse_line(&line.to_string(), &mask).unwrap()[0];
        assert_eq!(
            (
                e.text.as_deref(),
                e.reply.as_ref().map(|r| r.text.as_str()),
                e.replies.len()
            ),
            (Some("done"), Some("use [secret]"), 1)
        );
        let line = serde_json::json!({"type": "result", "subtype": "success", "result": said});
        assert_eq!(
            parse_line(&line.to_string(), &mask).unwrap()[0].text.as_deref(),
            Some("done")
        );
    }

    #[test]
    fn suggested_replies_are_taken_out_of_the_reply() {
        let ok = |s: &str| split_replies(s);
        let v = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            ok("要合併嗎？\n\n<replies>\n合併\n- 先不要\n</replies>\n"),
            ("要合併嗎？".into(), v(&["合併", "先不要"]))
        );
        assert_eq!(ok("<replies>\nyes\n</replies>"), (String::new(), v(&["yes"])));
        // 最多三個；重複、空白行、會變成指令的不收
        assert_eq!(
            ok("a\n<replies>\n\none\none\n/clear\n- /compact\ntwo\nthree\nfour\n</replies>").1,
            ["one", "two", "three"]
        );
        // 不是在最後、沒有成行、沒有結尾、沒有可用的建議：照原文
        for same in [
            "plain",
            "<replies>\nx\n</replies>\nmore",
            "use `<replies>\nx\n</replies>",
            "a\n<replies>x</replies>",
            "a\n<replies>\nx",
            "a\n</replies>",
            "a\n<replies>\n</replies>",
            "a\n<replies>\n/clear\n</replies>",
            "```\n<replies>\nx\n</replies>\n```",
        ] {
            assert_eq!(ok(same), (same.to_string(), vec![]), "{same:?}");
        }
        let long = format!("a\n<replies>\n{}\n</replies>", "字".repeat(MAX_REPLY_CHARS + 1));
        assert_eq!(ok(&long).0, long);
        // 秘密與看不見的字元和其他文字一樣處理；回合的結果也移除區塊
        let mask = |s: &str| s.replace("sekrit-token-123", "[secret]");
        let line = |kind: &str| match kind {
            "result" => {
                serde_json::json!({"type": "result", "subtype": "success", "result": "ok?\n<replies>\nx\n</replies>"})
            }
            _ => serde_json::json!({"type": "assistant", "message": {"content": [
                {"type": "text", "text": "ok?\n<replies>\nuse sekrit-token-123\na\u{202e}b\n</replies>"}]}}),
        };
        let e = &parse_line(&line("text").to_string(), &mask).unwrap()[0];
        assert_eq!(e.text.as_deref(), Some("ok?"));
        assert_eq!(e.replies, ["use [secret]", "a\u{FFFD}b"]);
        let e = &parse_line(&line("result").to_string(), &mask).unwrap()[0];
        assert_eq!((e.text.as_deref(), e.replies.len()), (Some("ok?"), 0));
    }

    #[test]
    fn parses_stream_json() {
        // Claude Code 2.1.341 的實際輸出 (簡化)
        let lines = [
            r#"{"type":"system","subtype":"init","session_id":"x"}"#,
            r#"{"type":"stream_event","event":{}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"secret plan"},{"type":"text","text":"I'll run it. sekrit-token-123"},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"echo probe-one"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"probe-one","is_error":false}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","content":[{"type":"text","text":"denied by probe"},{"type":"image"}],"is_error":true}]}}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"duration_ms":4120,"result":"done","usage":{"input_tokens":1200,"output_tokens":340}}"#,
            r#"{"type":"result","subtype":"error_max_turns","is_error":false,"result":""}"#,
        ];
        let evs: Vec<ChatEvent> = lines.iter().flat_map(|l| parse_line(l, &no_mask).unwrap()).collect();
        let kinds: Vec<&str> = evs.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(
            kinds,
            ["text", "tool_use", "tool_result", "tool_result", "turn_end", "turn_end"]
        );
        assert_eq!(evs[0].text.as_deref(), Some("I'll run it. [secret]"));
        assert!(
            !evs.iter()
                .any(|e| e.text.as_deref().is_some_and(|t| t.contains("secret plan")))
        );
        assert_eq!(evs[1].tool.as_deref(), Some("Bash"));
        assert!(evs[1].input.as_deref().unwrap().contains("echo probe-one"));
        assert_eq!(evs[3].text.as_deref(), Some("denied by probe\n[image]"));
        assert!(evs[3].error);
        assert_eq!(evs[4].duration_ms, Some(4120));
        assert_eq!((evs[4].input_tokens, evs[4].output_tokens), (Some(1200), Some(340)));
        assert_eq!(evs[5].input_tokens, None);
        assert!(!evs[4].error);
        assert!(evs[5].error, "non-success subtype");
        assert!(parse_line("not json", &no_mask).is_none());
        assert!(parse_line(r#"{"no":"type"}"#, &no_mask).is_none());
    }

    /// subagent (`parent_tool_use_id`，Claude Code 2.1 的 stream-json) 的文字不當成回覆；它的 tool 呼叫與結果
    /// 帶 id，主對話的 Task 還沒完成時不會接錯
    #[test]
    fn subagent_text_is_not_a_reply_and_results_keep_their_call() {
        let lines = [
            r#"{"type":"assistant","parent_tool_use_id":null,"message":{"content":[{"type":"tool_use","id":"toolu_task","name":"Task","input":{"description":"d"}}]}}"#,
            r#"{"type":"assistant","parent_tool_use_id":"toolu_task","message":{"content":[{"type":"text","text":"internal note"},{"type":"tool_use","id":"toolu_bash","name":"Bash","input":{"command":"ls"}}]}}"#,
            r#"{"type":"user","parent_tool_use_id":"toolu_task","message":{"content":[{"type":"text","text":"prompt"},{"type":"tool_result","tool_use_id":"toolu_bash","content":"a.txt"}]}}"#,
            r#"{"type":"user","parent_tool_use_id":null,"message":{"content":[{"type":"tool_result","tool_use_id":"toolu_task","content":"done"}]}}"#,
            r#"{"type":"assistant","parent_tool_use_id":null,"message":{"content":[{"type":"text","text":"reply"}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"a b\u001b","content":"x"}]}}"#,
        ];
        let evs: Vec<ChatEvent> = lines.iter().flat_map(|l| parse_line(l, &no_mask).unwrap()).collect();
        let got: Vec<(&str, Option<&str>, Option<&str>)> = evs
            .iter()
            .map(|e| (e.kind.as_str(), e.tool_use_id.as_deref(), e.text.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                ("tool_use", Some("toolu_task"), None),
                ("tool_use", Some("toolu_bash"), None),
                ("tool_result", Some("toolu_bash"), Some("a.txt")),
                ("tool_result", Some("toolu_task"), Some("done")),
                ("text", None, Some("reply")),
                ("tool_result", None, Some("x")),
            ]
        );
    }

    #[test]
    fn result_costs_are_per_model() {
        let line = r#"{"type":"result","total_cost_usd":0.5,"modelUsage":{"claude-opus-5-5":{"inputTokens":1,"costUSD":0.375},"claude-haiku-5-5":{"costUSD":0.125},"bad model":{"costUSD":1}}}"#;
        let mut c = result_costs(line);
        c.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            c,
            [
                (Some("claude-haiku-5-5".into()), 0.125),
                (Some("claude-opus-5-5".into()), 0.375)
            ]
        );
        assert_eq!(
            result_costs(r#"{"type":"result","total_cost_usd":0.25}"#),
            [(None, 0.25)]
        );
        for bad in [
            r#"{"type":"result","total_cost_usd":-1}"#,
            r#"{"type":"result","total_cost_usd":1e9}"#,
            r#"{"type":"result","total_cost_usd":"0.1"}"#,
            r#"{"type":"assistant","total_cost_usd":0.1}"#,
            "not json",
        ] {
            assert!(result_costs(bad).is_empty(), "{bad}");
        }
    }

    #[test]
    fn clean_masks_hides_and_truncates() {
        let (s, cut) = clean("a\u{202e}b\u{200b}c\n\td\r", &no_mask);
        assert_eq!(s, "a\u{FFFD}b\u{FFFD}c\n\td\u{FFFD}");
        assert!(!cut);
        let (s, cut) = clean(&"é".repeat(MAX_FIELD), &no_mask);
        assert!(cut);
        assert!(s.len() <= MAX_FIELD);
    }
}
