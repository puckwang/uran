//! 交接檔案的資料 (`docs/mcp-tools.md`「交接檔案」)：`handoffs` 表，是 [`Store`] 的子模組。

use rusqlite::params;

use super::Store;
use crate::error::{Error, Result};
use crate::time;

/// 保留多久 (毫秒；7 天)
pub const KEEP_MS: i64 = 7 * time::DAY_MS;
/// 沒寫完的多久後視為中斷 (毫秒)
const STALE_MS: i64 = time::DAY_MS / 24;
/// 還沒到期的交接總共最多多少 (bytes)
pub const MAX_TOTAL: u64 = 500 * 1024 * 1024;
/// 還沒到期的交接最多幾筆
pub const MAX_COUNT: i64 = 1000;
/// 其中同一個 Agent 交出的：一個 Agent 用不完全部，其他的仍可以交接
pub const MAX_TOTAL_EACH: u64 = 100 * 1024 * 1024;
pub const MAX_COUNT_EACH: i64 = 200;
/// `list_handoffs` 最多列幾筆 (新的在前)
const LIST_LIMIT: i64 = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handoff {
    pub id: i64,
    pub from: String,
    pub note: String,
    pub files: Vec<String>,
    pub created_ms: i64,
    pub expires_ms: i64,
}

impl Store {
    /// 登記一筆還沒寫完的交接，回傳 id；超過總量時拒絕，不刪舊的
    pub fn handoff_begin(&self, from: &str, to: &str, note: &str, files: &[String], bytes: u64) -> Result<i64> {
        let names = serde_json::to_string(files).map_err(|e| Error::new(e.to_string()))?;
        self.immediate(|| {
            let now = time::now_ms();
            for (who, area, count, total) in [
                (Some(from), format!("{from}'s share of the handoff area"), MAX_COUNT_EACH, MAX_TOTAL_EACH),
                (None, "the handoff area".to_string(), MAX_COUNT, MAX_TOTAL),
            ] {
                let (n, used): (i64, i64) = self
                    .conn
                    .query_row(
                        "SELECT COUNT(*), COALESCE(SUM(bytes), 0) FROM handoffs
                         WHERE (expires_ms = 0 OR expires_ms > ?1) AND (?2 IS NULL OR from_agent = ?2)",
                        params![now, who],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .map_err(|e| self.db(e))?;
                if n >= count || used.max(0) as u64 + bytes > total {
                    return Err(Error::new(format!(
                        "{area} is full ({n} of {count} handoffs, {} of {} MiB); they are deleted 7 days after they were shared, or within an hour after the user removes the receiver from handoff_to",
                        used / (1024 * 1024),
                        total / (1024 * 1024)
                    )));
                }
            }
            self.conn
                .execute(
                    "INSERT INTO handoffs (from_agent, to_agent, note, files, bytes, created_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![from, to, note, names, bytes as i64, now],
                )
                .map_err(|e| self.db(e))?;
            Ok(self.conn.last_insert_rowid())
        })
    }

    /// 檔案都寫好了：對方從現在起看得到。回傳到期時間；登記已經不在 (寫的時候 Agent 被刪除) 時拒絕
    pub fn handoff_ready(&self, id: i64) -> Result<i64> {
        let until = time::now_ms() + KEEP_MS;
        let n = self
            .conn
            .execute("UPDATE handoffs SET expires_ms = ?2 WHERE id = ?1", params![id, until])
            .map_err(|e| self.db(e))?;
        if n == 0 {
            return Err(Error::new(
                "an agent was deleted while the files were being shared; nothing was shared",
            ));
        }
        Ok(until)
    }

    pub fn handoff_drop(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM handoffs WHERE id = ?1", [id])
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 給 `to` 的、還沒到期的 (新的在前)；`from` 是現在還可以交給它的 Agent
    pub fn handoffs_for(&self, to: &str, from: &[&str]) -> Result<Vec<Handoff>> {
        let from = serde_json::to_string(from).map_err(|e| Error::new(e.to_string()))?;
        let mut q = self
            .conn
            .prepare(
                "SELECT id, from_agent, note, files, created_ms, expires_ms FROM handoffs
                 WHERE to_agent = ?1 AND expires_ms > ?2 AND from_agent IN (SELECT value FROM json_each(?3))
                 ORDER BY id DESC LIMIT ?4",
            )
            .map_err(|e| self.db(e))?;
        q.query_map(params![to, time::now_ms(), from, LIST_LIMIT], |r| {
            Ok(Handoff {
                id: r.get(0)?,
                from: r.get(1)?,
                note: r.get(2)?,
                files: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
                created_ms: r.get(4)?,
                expires_ms: r.get(5)?,
            })
        })
        .map_err(|e| self.db(e))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| self.db(e))
    }

    /// 這個 Agent 正在處理不受信任的任務，或有處理過、還沒封存的對話 (任務找不到時視為不受信任)
    pub fn agent_touched_untrusted(&self, agent: &str) -> Result<bool> {
        if self
            .list(false)?
            .iter()
            .any(|t| t.untrusted && t.claimed_by.as_deref() == Some(agent))
        {
            return Ok(true);
        }
        if self.open_chat_took_untrusted(agent)? {
            return Ok(true);
        }
        self.conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM chats c LEFT JOIN tasks t ON t.id = c.task_id
                 WHERE c.agent = ?1 AND c.state != 'closed'
                   AND (c.untrusted != 0 OR (c.task_id IS NOT NULL AND COALESCE(t.untrusted, 1) != 0)))",
                [agent],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))
    }

    /// 刪除到期、中斷與 `revoked` (交出的, 收到的) 的，回傳還留著的 id (含正在寫的)
    pub fn handoffs_prune(&self, now: i64, revoked: impl Fn(&str, &str) -> bool) -> Result<Vec<i64>> {
        self.conn
            .execute(
                "DELETE FROM handoffs WHERE (expires_ms > 0 AND expires_ms <= ?1) OR (expires_ms = 0 AND created_ms <= ?2)",
                params![now, now - STALE_MS],
            )
            .map_err(|e| self.db(e))?;
        let rows: Vec<(i64, String, String)> = {
            let mut q = self
                .conn
                .prepare("SELECT id, from_agent, to_agent FROM handoffs")
                .map_err(|e| self.db(e))?;
            q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .map_err(|e| self.db(e))?
                .collect::<rusqlite::Result<_>>()
                .map_err(|e| self.db(e))?
        };
        let mut keep = Vec::new();
        for (id, from, to) in rows {
            if revoked(&from, &to) {
                self.handoff_drop(id)?;
            } else {
                keep.push(id);
            }
        }
        Ok(keep)
    }

    /// Agent 已刪除：它交出與收到的都刪除，之後建立的同名 Agent 看不到
    pub fn handoffs_forget(&self, agent: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM handoffs WHERE from_agent = ?1 OR to_agent = ?1", [agent])
            .map(drop)
            .map_err(|e| self.db(e))
    }
}
