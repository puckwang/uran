//! 送出前先給使用者審查的留言 (`docs/web/reviews.md`)：`comment_reviews` 表，是 [`Store`] 的子模組。

use rusqlite::params;

use super::Store;
use super::confirmations::{list, stored};
use crate::error::{Error, Result};
use crate::time;

/// 每個 Agent 最多幾則還沒處理的
pub const MAX_OPEN: i64 = 200;
/// 使用者不送的，同樣的留言多久內不再存 (毫秒；7 天)
const DROPPED_MS: i64 = 7 * time::DAY_MS;
/// WebUI 列出幾天內處理完的 (毫秒；7 天)、最多幾則
const DONE_MS: i64 = 7 * time::DAY_MS;
const DONE_LISTED: i64 = 100;
/// 處理完的保留多久 (毫秒；30 天)
const KEEP_MS: i64 = 30 * time::DAY_MS;

const COLUMNS: &str = "id, agent, chat, task_id, kind, project_id, path, iid, source, call, body, edited, choice, state, note, created_ms, updated_ms, why, refs";

/// agent 寫給使用者看的，不送到 GitLab
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reason {
    pub why: Option<String>,
    /// 相關的檔案、commit、MR、Issue
    pub refs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentReview {
    pub id: i64,
    pub agent: String,
    pub chat: Option<String>,
    /// 0：`comment_on` (沒有任務)
    pub task_id: i64,
    pub kind: String,
    pub project_id: u64,
    pub path: String,
    pub iid: u64,
    /// `comment`、`request_changes`、`reviewed`、`labels`、`reviewers`
    pub source: String,
    /// 送給 oberon 的位置與討論串 (JSON)
    pub call: String,
    /// agent 的原文；label、reviewer 為變更的 JSON
    pub body: String,
    pub edited: Option<String>,
    /// `send`、`drop`
    pub choice: Option<String>,
    /// `open`、`queued`、`sending`、`sent`、`dropped`
    pub state: String,
    /// 沒送出的原因
    pub note: Option<String>,
    pub created_ms: i64,
    pub updated_ms: i64,
    pub reason: Reason,
}

impl CommentReview {
    /// 要送出的內容
    pub fn text(&self) -> &str {
        self.edited.as_deref().unwrap_or(&self.body)
    }

    /// `group/project!12`、`group/project#3`
    pub fn item(&self) -> String {
        format!("{}{}{}", self.path, if self.kind == "mr" { "!" } else { "#" }, self.iid)
    }
}

pub struct NewReview<'a> {
    pub agent: &'a str,
    pub chat: Option<&'a str>,
    pub task_id: i64,
    pub kind: &'a str,
    pub project_id: u64,
    pub path: &'a str,
    pub iid: u64,
    pub source: &'a str,
    pub call: &'a str,
    pub body: &'a str,
    pub hash: &'a str,
    pub reason: &'a Reason,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Saved {
    New(i64),
    /// 同樣的留言還沒處理
    Same(i64),
    /// 同樣的留言使用者已決定不送
    Dropped(i64),
}

impl Store {
    fn reviews_where(&self, cond: &str, p: impl rusqlite::Params) -> Result<Vec<CommentReview>> {
        let mut q = self
            .conn
            .prepare(&format!("SELECT {COLUMNS} FROM comment_reviews WHERE {cond}"))
            .map_err(|e| self.db(e))?;
        q.query_map(p, |r| {
            Ok(CommentReview {
                id: r.get(0)?,
                agent: r.get(1)?,
                chat: r.get(2)?,
                task_id: r.get(3)?,
                kind: r.get(4)?,
                project_id: r.get::<_, i64>(5)? as u64,
                path: r.get(6)?,
                iid: r.get::<_, i64>(7)? as u64,
                source: r.get(8)?,
                call: r.get(9)?,
                body: r.get(10)?,
                edited: r.get(11)?,
                choice: r.get(12)?,
                state: r.get(13)?,
                note: r.get(14)?,
                created_ms: r.get(15)?,
                updated_ms: r.get(16)?,
                reason: Reason {
                    why: r.get(17)?,
                    refs: list(r.get(18)?),
                },
            })
        })
        .map_err(|e| self.db(e))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| self.db(e))
    }

    fn review_exec(&self, sql: &str, p: impl rusqlite::Params) -> Result<usize> {
        self.conn.execute(sql, p).map_err(|e| self.db(e))
    }

    pub fn review_add(&self, n: &NewReview<'_>) -> Result<Saved> {
        self.immediate(|| {
            let now = time::now_ms();
            let same = self.reviews_where(
                "agent = ?1 AND hash = ?2 AND (state IN ('open', 'queued', 'sending') OR (state = 'dropped' AND updated_ms > ?3))
                 ORDER BY id DESC LIMIT 1",
                params![n.agent, n.hash, now - DROPPED_MS],
            )?;
            if let Some(c) = same.first() {
                return Ok(if c.state == "dropped" { Saved::Dropped(c.id) } else { Saved::Same(c.id) });
            }
            let open: i64 = self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM comment_reviews WHERE agent = ?1 AND state = 'open'",
                    [n.agent],
                    |r| r.get(0),
                )
                .map_err(|e| self.db(e))?;
            if open >= MAX_OPEN {
                return Err(Error::new(format!(
                    "{open} of your comments and changes already wait for the user's review; stop adding more and ask the user to review them"
                )));
            }
            self.review_exec(
                "INSERT INTO comment_reviews (agent, chat, task_id, kind, project_id, path, iid, source, call, body, hash, created_ms, updated_ms, why, refs)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12, ?13, ?14)",
                params![
                    n.agent,
                    n.chat,
                    n.task_id,
                    n.kind,
                    n.project_id as i64,
                    n.path,
                    n.iid as i64,
                    n.source,
                    n.call,
                    n.body,
                    n.hash,
                    now,
                    n.reason.why,
                    stored(&n.reason.refs)?
                ],
            )?;
            Ok(Saved::New(self.conn.last_insert_rowid()))
        })
    }

    pub fn review(&self, id: i64) -> Result<Option<CommentReview>> {
        Ok(self.reviews_where("id = ?1", [id])?.pop())
    }

    /// 還沒處理完的 (含送出中的)，舊的在前
    pub fn reviews_open(&self) -> Result<Vec<CommentReview>> {
        self.reviews_where("state IN ('open', 'queued', 'sending') ORDER BY id", [])
    }

    /// 最近處理完的，新的在前 (對話中顯示結果)
    pub fn reviews_done(&self) -> Result<Vec<CommentReview>> {
        self.reviews_where(
            "state IN ('sent', 'dropped') AND updated_ms > ?1 ORDER BY updated_ms DESC, id DESC LIMIT ?2",
            [time::now_ms() - DONE_MS, DONE_LISTED],
        )
    }

    /// 記下使用者的決定與修改 (只有還沒送出的)，回傳新的版本；`edited` 為 `None` 時用原文
    pub fn review_decide(&self, id: i64, choice: Option<&str>, edited: Option<&str>) -> Result<Option<i64>> {
        let now = time::now_ms();
        self.review_exec(
            "UPDATE comment_reviews SET choice = ?2, edited = ?3, note = NULL, updated_ms = ?4 WHERE id = ?1 AND state = 'open'",
            params![id, choice, edited, now],
        )
        .map(|n| (n == 1).then_some(now))
    }

    /// 送出決定好的：`shown` 為使用者看過的 (id, updated_ms)。任何一則不在、還沒決定或之後改過就整批不動
    pub fn review_submit(&self, shown: &[(i64, i64)]) -> Result<Vec<CommentReview>> {
        self.immediate(|| {
            let mut out = Vec::new();
            for (id, at) in shown {
                let c = self
                    .review(*id)?
                    .filter(|c| c.state == "open" && c.choice.is_some() && c.updated_ms == *at)
                    .ok_or_else(|| Error::new(format!("review {id} changed meanwhile; check it again")))?;
                let next = if c.choice.as_deref() == Some("send") {
                    "queued"
                } else {
                    "dropped"
                };
                self.review_exec(
                    "UPDATE comment_reviews SET state = ?2, note = NULL, updated_ms = ?3 WHERE id = ?1",
                    params![id, next, time::now_ms()],
                )?;
                out.push(c);
            }
            Ok(out)
        })
    }

    /// 等著送出的 (依 id：審查的總結在它的留言之後)
    pub fn reviews_queued(&self) -> Result<Vec<CommentReview>> {
        self.reviews_where("state = 'queued' ORDER BY id", [])
    }

    /// 開始送出 (同時只有一個成功)
    pub fn review_take(&self, id: i64) -> Result<bool> {
        self.review_exec(
            "UPDATE comment_reviews SET state = 'sending', updated_ms = ?2 WHERE id = ?1 AND state = 'queued'",
            params![id, time::now_ms()],
        )
        .map(|n| n == 1)
    }

    /// 送出的結果：`queued` 確定沒送到，稍後再試；`open` 交還使用者並附原因；`sent`
    pub fn review_done(&self, id: i64, state: &str, note: Option<&str>) -> Result<()> {
        self.review_exec(
            "UPDATE comment_reviews SET state = ?2, note = ?3, choice = CASE ?2 WHEN 'open' THEN NULL ELSE choice END, updated_ms = ?4
             WHERE id = ?1 AND state = 'sending'",
            params![id, state, note, time::now_ms()],
        )
        .map(drop)
    }

    /// daemon 啟動時：送到一半的可能已貼出，交還使用者
    pub fn reviews_recover(&self, note: &str) -> Result<usize> {
        self.review_exec(
            "UPDATE comment_reviews SET state = 'open', choice = NULL, note = ?1, updated_ms = ?2 WHERE state = 'sending'",
            params![note, time::now_ms()],
        )
    }

    /// 這段對話中使用者不送的 (含 label、reviewer 只留一部分的)、還沒告訴 agent 的
    pub fn reviews_untold(&self, chat: &str) -> Result<Vec<CommentReview>> {
        self.reviews_where("chat = ?1 AND NOT told AND (state = 'dropped' OR (state = 'sent' AND source IN ('labels', 'reviewers') AND edited IS NOT NULL)) ORDER BY id", [chat])
    }

    /// 附在目前的回合告訴 agent
    pub fn reviews_told(&self, ids: &[i64]) -> Result<()> {
        for id in ids {
            self.review_exec(
                "UPDATE comment_reviews SET told = 1, turn = (SELECT turn FROM chats WHERE id = comment_reviews.chat) WHERE id = ?1",
                [id],
            )?;
        }
        Ok(())
    }

    /// 回合沒有正常結束，agent 可能沒看到：下次再告訴它
    pub(super) fn review_give_back(&self, chat: &str, turn: i64) -> Result<()> {
        self.review_exec(
            "UPDATE comment_reviews SET told = 0 WHERE chat = ?1 AND turn = ?2",
            params![chat, turn],
        )
        .map(drop)
    }

    /// 刪除處理完很久的 ([`Store::chats_prune`] 的 transaction 內)
    pub(super) fn review_prune(&self, now: i64) -> Result<()> {
        self.review_exec(
            "DELETE FROM comment_reviews WHERE state IN ('sent', 'dropped') AND updated_ms < ?1",
            [now - KEEP_MS],
        )
        .map(drop)
    }
}
