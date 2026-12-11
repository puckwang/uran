//! WebUI 的對話 (`docs/web/chats.md`)：`chats` 表與事件檔 `state/chats/<id>.jsonl`。
//!
//! - 是 [`Store`] 的子模組 (共用連線與交易)
//! - 事件檔每行一個 [`ChatEvent`]，存入前已遮蔽秘密、換掉看不見的字元、截斷；只由 daemon 附加
//! - claude 的 stream-json 輸出由 [`parse_line`] 轉成事件 (只取文字、tool 呼叫與結果、回合結束)

use std::io::{BufRead, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};
use serde_json::Value;
use uran_web_proto::chats::ChatEvent;

use super::Store;
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::time;

/// 事件檔的資料夾 (`~/.uran/state/chats/`)
pub const DIR: &str = "chats";
/// 每段對話的事件檔上限：超過時不能再送出下一句
pub const MAX_CHAT_BYTES: u64 = 16 * 1024 * 1024;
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
    Idle,
    Failed,
    Closed,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Running => "running",
            State::Waiting => "waiting",
            State::Idle => "idle",
            State::Failed => "failed",
            State::Closed => "closed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "running" => State::Running,
            "waiting" => State::Waiting,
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
    /// 回合逾時、claude 以非 0 結束、daemon 重啟時還在執行
    TurnFailed,
    /// 使用者結束、Agent 被刪除或改名、30 天沒有活動
    Close,
}

/// 狀態表 (`docs/web/chats.md`)：不允許的轉移為 `None`
pub fn next(from: State, t: Transition) -> Option<State> {
    use State::*;
    use Transition::*;
    match (from, t) {
        (Idle | Failed, StartTurn) => Some(Running),
        (Running, Ask) => Some(Waiting),
        (Waiting, Answered) => Some(Running),
        (Running | Waiting, TurnDone) => Some(Idle),
        (Running | Waiting, TurnFailed) => Some(Failed),
        (Idle | Failed, Close) => Some(Closed),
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
}

const COLS: &str = "id, agent, environment, origin, state, task_id, title, turn, seq, bytes, created_ms, updated_ms, \
                    session_started, untrusted";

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
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT {COLS}, last_session, notified_approval FROM chats
                 WHERE state IN ('idle','failed') AND last_session IS NOT NULL"
            ))
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map([], |r| Ok((row(r)?, r.get(14)?, r.get(15)?)))
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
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
        let filter = if all { "" } else { "WHERE state != 'closed'" };
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT {COLS} FROM chats {filter} ORDER BY updated_ms DESC, id LIMIT {}",
                limit + 1
            ))
            .map_err(|e| self.db(e))?;
        let rows = stmt.query_map([], row).map_err(|e| self.db(e))?;
        let mut list: Vec<Chat> = rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))?;
        let more = list.len() > limit;
        list.truncate(limit);
        Ok((list, more))
    }

    /// 狀態轉移：目前的狀態不允許時拒絕 (同一個交易內讀取再寫入)。`StartTurn` 時回合數加一
    pub fn chat_transition(&self, id: &str, t: Transition) -> Result<Chat> {
        self.immediate(|| {
            let c = self.chat(id)?.ok_or_else(|| Error::new("no such chat"))?;
            let to = next(c.state, t)
                .ok_or_else(|| Error::new(format!("the chat is {}; it cannot {}", c.state.as_str(), describe(t))))?;
            let turn = c.turn + i64::from(t == Transition::StartTurn);
            self.conn
                .execute(
                    "UPDATE chats SET state = ?2, turn = ?3, updated_ms = ?4 WHERE id = ?1",
                    params![id, to.as_str(), turn, time::now_ms()],
                )
                .map_err(|e| self.db(e))?;
            Ok(())
        })?;
        self.chat(id)?.ok_or_else(|| Error::new("no such chat"))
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

    /// 事件檔附加後的序號與大小
    pub fn chat_appended(&self, id: &str, seq: i64, bytes: i64) -> Result<()> {
        self.conn
            .execute(
                "UPDATE chats SET seq = ?2, bytes = ?3, updated_ms = ?4 WHERE id = ?1",
                params![id, seq, bytes, time::now_ms()],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// daemon 重啟：上一個 daemon 留下的回合 (`running`、`waiting`) 改為 `failed`，回傳這些對話
    pub fn chats_interrupted(&self) -> Result<Vec<Chat>> {
        let list: Vec<Chat> = self.chats_where("state IN ('running', 'waiting')")?;
        for c in &list {
            self.chat_transition(&c.id, Transition::TurnFailed)?;
        }
        Ok(list)
    }

    /// Agent 被刪除或改名：它的對話 (回合已結束的) 改為 `closed`
    pub fn chats_close_agent(&self, agent: &str) -> Result<usize> {
        self.conn
            .execute(
                "UPDATE chats SET state = 'closed', updated_ms = ?2 WHERE agent = ?1 AND state IN ('idle', 'failed')",
                params![agent, time::now_ms()],
            )
            .map_err(|e| self.db(e))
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
    /// 1. 沒有活動 [`KEEP_DAYS`] 天的 `idle`、`failed` 改為 `closed` (最後活動改為現在：從結束起再保留 [`KEEP_DAYS`] 天)
    /// 2. 刪除 `closed` 滿 [`KEEP_DAYS`] 天的
    /// 3. 合計超過 `max_total` 時依最後活動由舊到新刪除 `closed` 的；仍超過時再刪除 `idle`、`failed` 的 (回合進行中的不刪)
    ///
    /// 刪除的對話，Auto 執行紀錄的 `chat_id` 一併清除。回傳刪除的 id (呼叫端刪除事件檔)
    pub fn chats_prune(&self, now_ms: i64, max_total: u64) -> Result<Vec<String>> {
        let cutoff = now_ms - KEEP_DAYS * 86_400_000;
        self.immediate(|| {
            self.conn
                .execute(
                    "UPDATE chats SET state = 'closed', updated_ms = ?2 WHERE state IN ('idle', 'failed') AND updated_ms < ?1",
                    params![cutoff, now_ms],
                )
                .map_err(|e| self.db(e))?;
            let total: i64 = self
                .conn
                .query_row("SELECT COALESCE(SUM(bytes), 0) FROM chats", [], |r| r.get(0))
                .map_err(|e| self.db(e))?;
            let mut total = total.max(0) as u64;
            let mut gone = Vec::new();
            // 由舊到新，不設筆數上限 (最舊的要最先刪)；已結束的先刪
            let closed = self.chats_where("state = 'closed' ORDER BY updated_ms, id")?;
            let open = self.chats_where("state IN ('idle', 'failed') ORDER BY updated_ms, id")?;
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
                self.conn
                    .execute("DELETE FROM chats WHERE id = ?1", [id])
                    .map_err(|e| self.db(e))?;
                self.conn
                    .execute("UPDATE auto_runs SET chat_id = NULL WHERE chat_id = ?1", [id])
                    .map_err(|e| self.db(e))?;
            }
            Ok(gone)
        })
    }
}

fn describe(t: Transition) -> &'static str {
    match t {
        Transition::StartTurn => "start a turn",
        Transition::Ask => "ask for permission",
        Transition::Answered => "take an answer",
        Transition::TurnDone | Transition::TurnFailed => "end a turn",
        Transition::Close => "be closed",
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

/// 附加事件 (每個一行)：檔案不存在時以 0600 建立；是 symlink 或不是一般檔案時拒絕。回傳附加後的大小
pub fn append(path: &Path, events: &[ChatEvent]) -> Result<u64> {
    if events.is_empty() {
        return Ok(std::fs::symlink_metadata(path).map(|m| m.len()).unwrap_or(0));
    }
    if std::fs::symlink_metadata(path).is_err() {
        home::write_new_private(path, b"")?;
    }
    let mut f = home::open_append_nofollow(path)?;
    let mut buf = Vec::new();
    for e in events {
        serde_json::to_writer(&mut buf, e).map_err(|e| Error::new(e.to_string()))?;
        buf.push(b'\n');
    }
    f.write_all(&buf).map_err(|e| Error::io(path.display(), e))?;
    Ok(f.metadata().map_err(|e| Error::io(path.display(), e))?.len())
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

/// `after` 之後的事件，最多 `limit` 個；第二個值是還有更多。檔案不存在時為空。
/// 先以二分搜尋找到 `after` 之後的位置 (不從檔頭掃描；串流每有新事件就重讀，檔案最大 16 MiB)
pub fn read_after(path: &Path, after: u64, limit: usize) -> Result<(Vec<ChatEvent>, bool)> {
    let f = match home::open_nofollow(path) {
        Ok(f) => f,
        Err(_) if std::fs::symlink_metadata(path).is_err() => return Ok((Vec::new(), false)),
        Err(e) => return Err(e),
    };
    let io = |e| Error::io(path.display(), e);
    let len = f.metadata().map_err(io)?.len();
    let mut r = std::io::BufReader::new(f);
    let start = seek_after(&mut r, len, after).map_err(io)?;
    r.seek(SeekFrom::Start(start)).map_err(io)?;
    let mut out = Vec::new();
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
        if out.len() == limit {
            return Ok((out, true));
        }
        out.push(ev);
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

/// 一行 stream-json → 0 個以上的事件 (`seq`、`ts_ms`、`turn` 由呼叫端填)。
/// 只取 `assistant` 的文字與 tool 呼叫、`user` 的 tool 結果與 `result`；思考內容與其他型別丟棄。格式不符時為 `None`
pub fn parse_line(line: &str, mask: &dyn Fn(&str) -> String) -> Option<Vec<ChatEvent>> {
    let v: Value = serde_json::from_str(line).ok()?;
    let ev = |kind: &str| ChatEvent {
        seq: 0,
        ts_ms: 0,
        turn: 0,
        kind: kind.to_string(),
        text: None,
        tool: None,
        input: None,
        error: false,
        allow: None,
        duration_ms: None,
        input_tokens: None,
        output_tokens: None,
        truncated: false,
    };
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
                    Some("text") => {
                        let (text, cut) = clean(c.get("text").and_then(Value::as_str).unwrap_or(""), mask);
                        if !text.trim().is_empty() {
                            out.push(ChatEvent {
                                text: Some(text),
                                truncated: cut,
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
                    error: c.get("is_error").and_then(Value::as_bool).unwrap_or(false),
                    truncated: cut,
                    ..ev("tool_result")
                });
            }
        }
        Some("result") => {
            let (text, cut) = clean(v.get("result").and_then(Value::as_str).unwrap_or(""), mask);
            let failed = v.get("is_error").and_then(Value::as_bool).unwrap_or(false)
                || v.get("subtype").and_then(Value::as_str).is_some_and(|s| s != "success");
            out.push(ChatEvent {
                text: Some(text),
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

/// claude 建立 session 時的第一行 (`{"type":"system","subtype":"init",…}`)：有這行之後的回合才用 `--resume`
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
        text,
        tool: None,
        input: None,
        error: false,
        allow: None,
        duration_ms: None,
        input_tokens: None,
        output_tokens: None,
        truncated: false,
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

    const A: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";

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
        append(&path, &evs).unwrap();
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
        )
        .unwrap();
        let (got, _) = read_after(&path, 39, 10).unwrap();
        assert_eq!(got.iter().map(|e| e.seq).collect::<Vec<_>>(), [40, 41]);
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
        append(&path, &evs[..2]).unwrap();
        let size = append(&path, &evs[2..]).unwrap();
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
        assert!(append(&link, &evs[..1]).is_err());
        assert!(read_after(&link, 0, 10).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 5);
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
