//! 等待配額重置的對話 (`docs/tasks.md`「配額用完後續跑」)：回合因訂閱配額用完而中斷，或 agent 以
//! `resume_after_reset` 預約時記一筆，到重置時刻由 [`crate::commands::quota_resume`] 以 `--resume` 續跑。
//! 每個對話最多一筆；`resumed` 為已續跑、等待那個回合結果的 (同一筆再被擋時累計次數)。

use rusqlite::{OptionalExtension, params};

use super::Store;
use crate::error::Result;

/// 配額區間
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Window {
    FiveHour,
    SevenDay,
}

impl Window {
    pub fn as_str(self) -> &'static str {
        match self {
            Window::FiveHour => "5h",
            Window::SevenDay => "7d",
        }
    }

    pub fn parse(s: &str) -> Option<Window> {
        match s {
            "5h" => Some(Window::FiveHour),
            "7d" => Some(Window::SevenDay),
            _ => None,
        }
    }

    /// 重置時間最晚可以在多久之後 (秒；同 `quota::Report::check`)
    pub fn max_ahead(self) -> u64 {
        match self {
            Window::FiveHour => 6 * 3600,
            Window::SevenDay => 8 * 86400,
        }
    }
}

/// 等待的來源
pub const SOURCE_LIMIT: &str = "limit";
pub const SOURCE_AGENT: &str = "agent";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wait {
    pub chat: String,
    pub agent: String,
    pub window: Window,
    /// 配額重置的時間 (epoch 秒)
    pub reset_at: u64,
    /// 續跑的時間 (ms)
    pub resume_ms: i64,
    /// 第幾次因配額中斷 (續跑後又被擋時加 1)
    pub attempts: i64,
    /// [`SOURCE_LIMIT`]、[`SOURCE_AGENT`]
    pub source: String,
    /// agent 預約時留下的交接 (已遮蔽)
    pub note: Option<String>,
    pub task_id: Option<i64>,
    /// 已續跑，等待那個回合的結果
    pub resumed: bool,
    pub created_ms: i64,
}

const COLS: &str = "chat, agent, window, reset_at, resume_ms, attempts, source, note, task_id, resumed, created_ms";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Wait> {
    let w: String = r.get(2)?;
    Ok(Wait {
        chat: r.get(0)?,
        agent: r.get(1)?,
        // 資料庫只由這裡寫入：不認得的值當 5 小時 (不會更晚續跑)
        window: Window::parse(&w).unwrap_or(Window::FiveHour),
        reset_at: u64::try_from(r.get::<_, i64>(3)?).unwrap_or(0),
        resume_ms: r.get(4)?,
        attempts: r.get(5)?,
        source: r.get(6)?,
        note: r.get(7)?,
        task_id: r.get(8)?,
        resumed: r.get(9)?,
        created_ms: r.get(10)?,
    })
}

impl Store {
    pub fn quota_wait(&self, chat: &str) -> Result<Option<Wait>> {
        self.conn
            .query_row(&format!("SELECT {COLS} FROM quota_waits WHERE chat = ?1"), [chat], row)
            .optional()
            .map_err(|e| self.db(e))
    }

    /// 寫入或取代一個對話的等待
    pub fn quota_wait_put(&self, w: &Wait) -> Result<()> {
        self.conn
            .execute(
                &format!(
                    "INSERT OR REPLACE INTO quota_waits ({COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"
                ),
                params![
                    w.chat,
                    w.agent,
                    w.window.as_str(),
                    i64::try_from(w.reset_at).unwrap_or(i64::MAX),
                    w.resume_ms,
                    w.attempts,
                    w.source,
                    w.note,
                    w.task_id,
                    w.resumed,
                    w.created_ms
                ],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    pub fn quota_wait_remove(&self, chat: &str) -> Result<bool> {
        self.conn
            .execute("DELETE FROM quota_waits WHERE chat = ?1", [chat])
            .map(|n| n > 0)
            .map_err(|e| self.db(e))
    }

    /// 取消還沒續跑的那一筆 (續跑已開始時不動，回傳 false)
    pub fn quota_wait_cancel(&self, chat: &str) -> Result<bool> {
        self.conn
            .execute("DELETE FROM quota_waits WHERE chat = ?1 AND resumed = 0", [chat])
            .map(|n| n > 0)
            .map_err(|e| self.db(e))
    }

    /// 已續跑、回合開始的：記為 `resumed`，續跑時間改為現在 (之後「一直沒有結果」從這時算)。只改還在等待的那一筆，被取消或取代的不動
    pub fn quota_wait_resumed(&self, chat: &str, resume_ms: i64) -> Result<bool> {
        self.conn
            .execute(
                "UPDATE quota_waits SET resumed = 1, resume_ms = ?3 WHERE chat = ?1 AND resumed = 0 AND resume_ms = ?2",
                params![chat, resume_ms, crate::time::now_ms()],
            )
            .map(|n| n > 0)
            .map_err(|e| self.db(e))
    }

    /// 改續跑的時間 (只改還在等待、時間沒被改過的那一筆)
    pub fn quota_wait_postpone(&self, chat: &str, resume_ms: i64, to_ms: i64) -> Result<bool> {
        self.conn
            .execute(
                "UPDATE quota_waits SET resume_ms = ?3 WHERE chat = ?1 AND resumed = 0 AND resume_ms = ?2",
                params![chat, resume_ms, to_ms],
            )
            .map(|n| n > 0)
            .map_err(|e| self.db(e))
    }

    /// 記為已續跑、卻沒有開始回合 (別的回合先開始了)：改回等待，`to_ms` 再試
    pub fn quota_wait_unresume(&self, chat: &str, to_ms: i64) -> Result<bool> {
        self.conn
            .execute(
                "UPDATE quota_waits SET resumed = 0, resume_ms = ?2 WHERE chat = ?1 AND resumed = 1",
                params![chat, to_ms],
            )
            .map(|n| n > 0)
            .map_err(|e| self.db(e))
    }

    /// 還沒續跑的 (早到期的在前；分派迴圈、總覽與 `usage_report`)
    pub fn quota_waits_pending(&self) -> Result<Vec<Wait>> {
        self.waits("WHERE resumed = 0 AND ?1 = ?1 ORDER BY resume_ms", 0)
    }

    /// 續跑後一直沒有結果的 (daemon 重啟)：續跑時間早於 `before_ms` 的 (由呼叫端收尾)
    pub fn quota_waits_stale(&self, before_ms: i64) -> Result<Vec<Wait>> {
        self.waits("WHERE resumed = 1 AND resume_ms < ?1", before_ms)
    }

    /// 對話已刪除的等待 (由呼叫端收尾：等著接著做的任務標為 failed)
    pub fn quota_waits_orphaned(&self) -> Result<Vec<Wait>> {
        self.waits(
            "WHERE ?1 = ?1 AND NOT EXISTS (SELECT 1 FROM chats c WHERE c.id = quota_waits.chat)",
            0,
        )
    }

    fn waits(&self, filter: &str, arg: i64) -> Result<Vec<Wait>> {
        let mut st = self
            .conn
            .prepare(&format!("SELECT {COLS} FROM quota_waits {filter}"))
            .map_err(|e| self.db(e))?;
        st.query_map([arg], row)
            .and_then(|r| r.collect())
            .map_err(|e| self.db(e))
    }
}
