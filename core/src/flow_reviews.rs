//! 從對話學流程的回顧 (`docs/web/flows.md`「從對話學流程」)：`flow_reviews` 表，是 [`Store`] 的子模組。

use rusqlite::params;

use super::Store;
use super::chats::Chat;
use crate::error::{Error, Result};
use crate::time;

/// 一次回顧
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub id: i64,
    pub agent: String,
    /// 沒有開始對話時為空字串
    pub chat: String,
    pub at_ms: i64,
    /// 它提出的流程 (核准的編號)
    pub approval: Option<i64>,
}

const COLS: &str = "id, agent, chat, at_ms, approval";

impl Store {
    fn flow_review_rows(&self, tail: &str, args: impl rusqlite::Params) -> Result<Vec<Review>> {
        let mut q = self
            .conn
            .prepare(&format!("SELECT {COLS} FROM flow_reviews {tail}"))
            .map_err(|e| self.db(e))?;
        let rows = q
            .query_map(args, |r| {
                Ok(Review {
                    id: r.get(0)?,
                    agent: r.get(1)?,
                    chat: r.get(2)?,
                    at_ms: r.get(3)?,
                    approval: r.get(4)?,
                })
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// 記下開始一次回顧；`chat` 為 `None`：沒有可讀的，下次滿間隔再看
    pub fn flow_review_add(&self, agent: &str, chat: Option<&str>) -> Result<i64> {
        self.conn
            .execute(
                "INSERT INTO flow_reviews (agent, chat, at_ms, open) VALUES (?1, ?2, ?3, ?4)",
                params![agent, chat.unwrap_or_default(), time::now_ms(), chat.is_some()],
            )
            .map(|_| self.conn.last_insert_rowid())
            .map_err(|e| self.db(e))
    }

    /// 沒有開始成功：不算，之後再試
    pub fn flow_review_undo(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM flow_reviews WHERE id = ?1", [id])
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 這個 Agent 最近一次
    pub fn flow_review_last(&self, agent: &str) -> Result<Option<Review>> {
        let all = self.flow_review_rows("WHERE agent = ?1 ORDER BY id DESC LIMIT 1", [agent])?;
        Ok(all.into_iter().next())
    }

    /// 還沒封存的
    pub fn flow_reviews_open(&self) -> Result<Vec<Review>> {
        self.flow_review_rows("WHERE open = 1 ORDER BY id", [])
    }

    /// 之後不再由 uran 封存
    pub fn flow_review_close(&self, id: i64) -> Result<()> {
        self.conn
            .execute("UPDATE flow_reviews SET open = 0 WHERE id = ?1", [id])
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 這段對話是哪一次回顧 (你接著說話之後仍然是)
    pub fn flow_review_of_chat(&self, chat: &str) -> Result<Option<Review>> {
        let all = self.flow_review_rows("WHERE chat = ?1 AND chat != '' LIMIT 1", [chat])?;
        Ok(all.into_iter().next())
    }

    /// 記下它提出的流程；已經提出過時拒絕
    pub fn flow_review_proposed(&self, id: i64, approval: i64) -> Result<()> {
        let n = self
            .conn
            .execute(
                "UPDATE flow_reviews SET approval = ?2 WHERE id = ?1 AND (approval IS NULL OR approval = ?2)",
                params![id, approval],
            )
            .map_err(|e| self.db(e))?;
        if n == 1 {
            Ok(())
        } else {
            Err(Error::new("this look back already proposed a flow"))
        }
    }

    /// 使用者在 `since` 之後開始的主對話，新的在前。不含排程、流程、大廳、回顧開的，與一開始就不受信任的
    pub fn chats_led_by_user(&self, agent: &str, since: i64) -> Result<Vec<Chat>> {
        let ids: Vec<String> = {
            let mut q = self
                .conn
                .prepare(
                    "SELECT id FROM chats WHERE agent = ?1 AND origin = 'web' AND parent IS NULL AND schedule IS NULL
                     AND untrusted = 0 AND turn > 0 AND created_ms > ?2
                     AND id NOT IN (SELECT chat FROM flow_reviews) ORDER BY created_ms DESC, id LIMIT 200",
                )
                .map_err(|e| self.db(e))?;
            q.query_map(params![agent, since], |r| r.get(0))
                .map_err(|e| self.db(e))?
                .collect::<rusqlite::Result<_>>()
                .map_err(|e| self.db(e))?
        };
        let mut out = Vec::new();
        for id in ids {
            out.extend(self.chat(&id)?);
        }
        Ok(out)
    }

    /// 你最近拒絕的 `action` 的內容 (`approvals.detail`)，新的在前
    pub fn approvals_denied(&self, agent: &str, action: &str, limit: usize) -> Result<Vec<String>> {
        let mut q = self
            .conn
            .prepare(
                "SELECT detail FROM approvals WHERE agent = ?1 AND action = ?2 AND status = 'denied'
                 ORDER BY id DESC LIMIT ?3",
            )
            .map_err(|e| self.db(e))?;
        let rows = q
            .query_map(params![agent, action, limit as i64], |r| r.get(0))
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }
}
