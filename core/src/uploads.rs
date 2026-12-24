//! 使用者在對話中上傳的檔案 (`docs/web/chats.md`「附加檔案」)：`uploads` 表，是 [`Store`] 的子模組。

use rusqlite::{OptionalExtension, Row, params};

use super::Store;
use crate::error::{Error, Result};
use crate::time;

/// 沒有附在對話的保留多久 (毫秒)
pub const KEEP_MS: i64 = time::DAY_MS;
/// 滿了時，多久沒送出的可以先刪 (還在上傳或正要送出的不刪)
const UNSENT_MS: i64 = 10 * 60 * 1000;
/// 全部的上限 (bytes、個數)：滿了先刪已封存對話的，由舊到新
pub const MAX_TOTAL: u64 = 1024 * 1024 * 1024;
pub const MAX_COUNT: i64 = 5000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upload {
    pub id: String,
    pub agent: String,
    pub slot: u32,
    pub name: String,
    pub bytes: u64,
    /// 圖片的類型 (看檔頭)；不是圖片時為空
    pub mime: String,
    pub done: bool,
}

const COLUMNS: &str = "id, agent, slot, name, bytes, mime, done";

fn row(r: &Row) -> rusqlite::Result<Upload> {
    Ok(Upload {
        id: r.get(0)?,
        agent: r.get(1)?,
        slot: r.get(2)?,
        name: r.get(3)?,
        bytes: r.get::<_, i64>(4)?.max(0) as u64,
        mime: r.get(5)?,
        done: r.get(6)?,
    })
}

impl Store {
    /// 登記一個還沒收完的檔案。放不下時先刪已封存對話的 (由舊到新)，回傳刪除的 (呼叫端刪檔)；仍放不下時拒絕
    pub fn upload_begin(&self, u: &Upload, max_total: u64) -> Result<Vec<Upload>> {
        self.immediate(|| {
            let (count, used): (i64, i64) = self
                .conn
                .query_row("SELECT COUNT(*), COALESCE(SUM(bytes), 0) FROM uploads", [], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .map_err(|e| self.db(e))?;
            let (mut count, mut used) = (count, used.max(0) as u64);
            let mut gone = Vec::new();
            let full = |count: i64, used: u64| count >= MAX_COUNT || used + u.bytes > max_total;
            if full(count, used) {
                for old in self.uploads_where(
                    "(chat IS NULL AND created_ms < ?1) OR chat IN (SELECT id FROM chats WHERE state = 'closed')
                     ORDER BY chat IS NOT NULL, created_ms, id",
                    [time::now_ms() - UNSENT_MS],
                )? {
                    if !full(count, used) {
                        break;
                    }
                    (count, used) = (count - 1, used.saturating_sub(old.bytes));
                    gone.push(old);
                }
            }
            if full(count, used) {
                return Err(Error::new(format!(
                    "the upload area is full ({} of {} MiB, {count} files); files are deleted with their chat, so archive chats you no longer need",
                    used / (1024 * 1024),
                    max_total / (1024 * 1024)
                )));
            }
            for old in &gone {
                self.upload_drop(&old.id)?;
            }
            self.conn
                .execute(
                    "INSERT INTO uploads (id, agent, slot, name, bytes, created_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![u.id, u.agent, u.slot, u.name, u.bytes as i64, time::now_ms()],
                )
                .map_err(|e| self.db(e))?;
            Ok(gone)
        })
    }

    pub fn upload(&self, id: &str) -> Result<Option<Upload>> {
        self.conn
            .query_row(&format!("SELECT {COLUMNS} FROM uploads WHERE id = ?1"), [id], row)
            .optional()
            .map_err(|e| self.db(e))
    }

    /// 檔案收完了，可以附在訊息
    pub fn upload_done(&self, id: &str, mime: &str) -> Result<()> {
        self.conn
            .execute("UPDATE uploads SET done = 1, mime = ?2 WHERE id = ?1", [id, mime])
            .map(drop)
            .map_err(|e| self.db(e))
    }

    pub fn upload_drop(&self, id: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM uploads WHERE id = ?1", [id])
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 附在 `chat`：每個都要收完了、屬於這個 Agent 與 Environment，還沒附在別的對話；有一個不符就全部不附
    pub fn uploads_take<'a>(
        &self,
        ids: impl Iterator<Item = &'a str>,
        agent: &str,
        slot: u32,
        chat: &str,
    ) -> Result<Vec<Upload>> {
        self.immediate(|| {
            ids.map(|id| {
                let n = self
                    .conn
                    .execute(
                        "UPDATE uploads SET chat = ?4 WHERE id = ?1 AND agent = ?2 AND slot = ?3 AND done = 1
                         AND (chat IS NULL OR chat = ?4)",
                        params![id, agent, slot, chat],
                    )
                    .map_err(|e| self.db(e))?;
                match self.upload(id)? {
                    Some(u) if n == 1 => Ok(u),
                    _ => Err(Error::new(
                        "an attached file is no longer there or belongs to another chat; attach it again",
                    )),
                }
            })
            .collect()
        })
    }

    /// 沒送出去：可以再附在別的訊息
    pub fn uploads_release(&self, files: &[Upload]) -> Result<()> {
        for u in files {
            self.conn
                .execute("UPDATE uploads SET chat = NULL WHERE id = ?1", [&u.id])
                .map_err(|e| self.db(e))?;
        }
        Ok(())
    }

    /// 刪除滿一天、沒有附在現有對話的；回傳留下的
    pub fn uploads_prune(&self, now_ms: i64) -> Result<Vec<Upload>> {
        self.conn
            .execute(
                "DELETE FROM uploads WHERE created_ms < ?1 AND (chat IS NULL OR chat NOT IN (SELECT id FROM chats))",
                [now_ms - KEEP_MS],
            )
            .map_err(|e| self.db(e))?;
        self.uploads_where("1 = 1", [])
    }

    #[cfg(test)]
    pub fn uploads_age(&self, id: &str, created_ms: i64) {
        let set = "UPDATE uploads SET created_ms = ?2 WHERE id = ?1";
        self.conn.execute(set, params![id, created_ms]).unwrap();
    }

    pub fn uploads_forget_slot(&self, slot: u32) -> Result<()> {
        self.conn
            .execute("DELETE FROM uploads WHERE slot = ?1", [slot])
            .map(drop)
            .map_err(|e| self.db(e))
    }

    fn uploads_where(&self, cond: &str, p: impl rusqlite::Params) -> Result<Vec<Upload>> {
        let mut q = self
            .conn
            .prepare(&format!("SELECT {COLUMNS} FROM uploads WHERE {cond}"))
            .map_err(|e| self.db(e))?;
        q.query_map(p, row)
            .map_err(|e| self.db(e))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| self.db(e))
    }
}
