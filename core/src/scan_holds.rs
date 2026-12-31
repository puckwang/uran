//! 讀到疑似指示的對話 (`docs/security.md`「工具結果的掃描」)：`scan_holds` 表，是 [`Store`] 的子模組。

use rusqlite::{OptionalExtension, params};

use super::Store;
use crate::error::{Error, Result};
use crate::time;

/// 不是對話的 session 沒有人解除：這麼久以後刪掉 (毫秒)
const SESSION_MS: i64 = 7 * time::DAY_MS;

/// 最多往上找幾層主對話
const MAX_ABOVE: usize = 64;

impl Store {
    /// 已經有時保留第一次的原因。回傳是不是新的
    pub fn scan_hold(&self, owner: &str, agent: &str, why: &str) -> Result<bool> {
        let now = time::now_ms();
        self.conn
            .execute(
                "DELETE FROM scan_holds WHERE owner LIKE 'session:%' AND created_ms < ?1",
                [now - SESSION_MS],
            )
            .map_err(|e| self.db(e))?;
        let n = self
            .conn
            .execute(
                "INSERT OR IGNORE INTO scan_holds (owner, agent, why, created_ms) VALUES (?1, ?2, ?3, ?4)",
                params![owner, agent, why, now],
            )
            .map_err(|e| self.db(e))?;
        Ok(n > 0)
    }

    pub fn scan_held(&self, owner: &str) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT why FROM scan_holds WHERE owner = ?1", [owner], |r| r.get(0))
            .optional()
            .map_err(|e| self.db(e))
    }

    /// 這段對話或它上面的主對話的標記 (主對話不能交給 Thread 做)；`true` 是上面的
    pub fn scan_held_from(&self, owner: &str) -> Result<Option<(String, bool)>> {
        let mut at = owner.to_string();
        for above in 0..MAX_ABOVE {
            if let Some(why) = self.scan_held(&at)? {
                return Ok(Some((why, above > 0)));
            }
            match self.chat(&at)?.and_then(|c| c.parent) {
                Some(p) => at = p,
                None => return Ok(None),
            }
        }
        Err(Error::new("too many chats above this one"))
    }

    /// (owner, agent, why)，先標記的在前
    pub fn scan_holds(&self) -> Result<Vec<(String, String, String)>> {
        let mut q = self
            .conn
            .prepare("SELECT owner, agent, why FROM scan_holds ORDER BY created_ms, owner")
            .map_err(|e| self.db(e))?;
        let rows = q
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|e| self.db(e))?;
        rows.collect::<std::result::Result<_, _>>().map_err(|e| self.db(e))
    }

    /// 使用者解除；沒有時為 `false`
    pub fn scan_release(&self, owner: &str) -> Result<bool> {
        let n = self
            .conn
            .execute("DELETE FROM scan_holds WHERE owner = ?1", [owner])
            .map_err(|e| self.db(e))?;
        Ok(n > 0)
    }
}
