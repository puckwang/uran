//! supervisor 的建議 (`guide`)：被監督 Agent 的 session 下一次 hook (`/opt/uran/hooks/guidance`) 取得，
//! 以 `additionalContext` 交給 claude 後確認送達 (沒確認的下次再給)。只是建議：不改權限、不改任務 (docs/architecture.md)。
//! 指定任務的建議只給處理那個任務的 session (Auto 的 session 記下它的任務)；沒指定的給這個 Agent 的任一 session。
//!
//! 是 [`Store`] 的子模組 (共用連線與交易)。

use rusqlite::params;
use serde::Serialize;

use super::{Store, clean_line};
use crate::error::{Error, Result};
use crate::time;

/// 一則建議的長度上限 (字元)
pub const MAX_TEXT: usize = 2000;
/// 每個被監督 Agent 未取走的建議上限
pub const MAX_PENDING: usize = 20;
/// 保留天數
pub const KEEP_DAYS: i64 = 7;
/// hook 一次取走的上限
const TAKE: usize = 5;

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Guidance {
    pub id: i64,
    pub from: String,
    pub text: String,
    pub created: String,
    /// 指定的任務 (只給處理它的 session)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<i64>,
}

/// `session_task` 的 session 取得的範圍：沒指定任務的，與指定給它的任務的
const VISIBLE: &str = "(task_id IS NULL OR task_id = ?2)";
/// 還會送達的：沒指定任務的，與指定的任務還沒結束的 (結束的任務的建議不佔 [`MAX_PENDING`])
const UNDELIVERED: &str = "to_agent = ?1 AND delivered_ms IS NULL AND (task_id IS NULL OR task_id IN
    (SELECT id FROM tasks WHERE status IN ('queued', 'claimed')))";

impl Store {
    /// 新增建議；回傳 id。未取走的超過 [`MAX_PENDING`] 時拒絕。`task` 只給處理那個任務的 session
    pub fn guidance_add(&self, from: &str, to: &str, text: &str, task: Option<i64>) -> Result<i64> {
        let text = clean_line(text, MAX_TEXT, "text")?;
        let id = self.immediate(|| {
            let cutoff = time::now_ms() - KEEP_DAYS * 86_400_000;
            self.conn
                .execute("DELETE FROM guidance WHERE created_ms < ?1", [cutoff])
                .map_err(|e| self.db(e))?;
            let n: i64 = self
                .conn
                .query_row(&format!("SELECT COUNT(*) FROM guidance WHERE {UNDELIVERED}"), [to], |r| {
                    r.get(0)
                })
                .map_err(|e| self.db(e))?;
            if n >= MAX_PENDING as i64 {
                return Err(Error::new(format!(
                    "{to} already has {MAX_PENDING} undelivered messages: wait until its session picks them up"
                )));
            }
            self.conn
                .execute(
                    "INSERT INTO guidance (from_agent, to_agent, text, created_ms, task_id) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![from, to, text, time::now_ms(), task],
                )
                .map_err(|e| self.db(e))?;
            Ok(self.conn.last_insert_rowid())
        })?;
        if let Some(a) = &self.audit {
            a.record(
                "guidance",
                serde_json::json!({"from": from, "to": to, "id": id, "task_id": task}),
            );
        }
        Ok(id)
    }

    /// `to` 的 session (處理 `session_task` 的；沒有任務為 `None`) 最早的幾則還沒確認送達的建議
    /// (不標記：hook 交給 claude 後再以 [`Store::guidance_ack`] 確認，中途失敗的下次再給，不會遺失)
    pub fn guidance_take(&self, to: &str, session_task: Option<i64>) -> Result<Vec<Guidance>> {
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT id, from_agent, text, created_ms, task_id FROM guidance
                 WHERE to_agent = ?1 AND {VISIBLE} AND delivered_ms IS NULL ORDER BY id LIMIT ?3"
            ))
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map(params![to, session_task, TAKE as i64], |r| {
                Ok(Guidance {
                    id: r.get(0)?,
                    from: r.get(1)?,
                    text: r.get(2)?,
                    created: time::rfc3339(r.get(3)?),
                    task_id: r.get(4)?,
                })
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// 確認送達：只標記這個 session 取得得到的 (給 `to`、沒指定任務或指定 `session_task`)、還沒確認的
    /// (別人的、別的任務的 id 不動)；回傳標記的筆數
    pub fn guidance_ack(&self, to: &str, session_task: Option<i64>, ids: &[i64]) -> Result<usize> {
        if ids.is_empty() || ids.len() > TAKE {
            return Err(Error::new(format!("ids must be 1..={TAKE} guidance ids")));
        }
        self.immediate(|| {
            let now = time::now_ms();
            let mut n = 0;
            for id in ids {
                n += self
                    .conn
                    .execute(
                        &format!(
                            "UPDATE guidance SET delivered_ms = ?4 WHERE to_agent = ?1 AND {VISIBLE} AND id = ?3 AND delivered_ms IS NULL"
                        ),
                        params![to, session_task, id, now],
                    )
                    .map_err(|e| self.db(e))?;
            }
            Ok(n)
        })
    }

    /// `to` 未取走的建議數
    pub fn guidance_pending(&self, to: &str) -> Result<i64> {
        self.conn
            .query_row(
                &format!("SELECT COUNT(*) FROM guidance WHERE {UNDELIVERED}"),
                [to],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guidance_is_delivered_until_acked_in_order_and_capped() {
        let t = tempfile::tempdir().unwrap();
        let s = Store::open_at(&t.path().join("tasks.db"), None).unwrap();
        s.guidance_add("lead", "a", "check the\ntests first", None).unwrap();
        s.guidance_add("lead", "a", "second", None).unwrap();
        s.guidance_add("lead", "b", "for b", None).unwrap();
        assert_eq!(s.guidance_pending("a").unwrap(), 2);
        let got = s.guidance_take("a", None).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(
            (got[0].from.as_str(), got[0].text.as_str()),
            ("lead", "check the tests first")
        );
        // 沒確認前再問一次還是給 (hook 中途失敗不遺失)
        assert_eq!(s.guidance_take("a", None).unwrap().len(), 2);
        let ids: Vec<i64> = got.iter().map(|g| g.id).collect();
        // 別的 agent 不能確認 a 的建議；不存在的 id 不算
        assert_eq!(s.guidance_ack("b", None, &ids).unwrap(), 0);
        assert_eq!(s.guidance_ack("a", None, &[9999]).unwrap(), 0);
        assert_eq!(s.guidance_pending("a").unwrap(), 2);
        assert_eq!(s.guidance_ack("a", None, &ids).unwrap(), 2);
        assert!(s.guidance_take("a", None).unwrap().is_empty(), "delivered once acked");
        assert_eq!(
            s.guidance_ack("a", None, &ids).unwrap(),
            0,
            "acking twice changes nothing"
        );
        assert_eq!(s.guidance_take("b", None).unwrap().len(), 1);
        assert!(s.guidance_ack("a", None, &[]).is_err());
        assert!(s.guidance_ack("a", None, &[1, 2, 3, 4, 5, 6]).is_err());
        // 控制字元清除、空白與過長拒絕
        assert!(s.guidance_add("lead", "a", "  ", None).is_err());
        assert!(s.guidance_add("lead", "a", &"x".repeat(MAX_TEXT + 1), None).is_err());
        s.guidance_add("lead", "a", "a\u{1b}[2Jb\u{202e}c", None).unwrap();
        let g = s.guidance_take("a", None).unwrap();
        assert_eq!(g[0].text, "a[2Jbc");
        s.guidance_ack("a", None, &[g[0].id]).unwrap();
        for i in 0..MAX_PENDING {
            s.guidance_add("lead", "a", &format!("m{i}"), None).unwrap();
        }
        assert!(s.guidance_add("lead", "a", "one more", None).is_err());
        // 一次最多給 TAKE 則
        let first = s.guidance_take("a", None).unwrap();
        assert_eq!(first.len(), TAKE);
        s.guidance_ack("a", None, &first.iter().map(|g| g.id).collect::<Vec<_>>())
            .unwrap();
        assert_eq!(s.guidance_pending("a").unwrap(), (MAX_PENDING - TAKE) as i64);
    }

    /// 指定任務的建議只給處理那個任務的 session：同一個 Agent 的另一個 session (別的任務、互動) 取不到也確認不了；
    /// 沒指定的任一 session 都取得到
    #[test]
    fn task_guidance_goes_only_to_that_tasks_session() {
        let t = tempfile::tempdir().unwrap();
        let s = Store::open_at(&t.path().join("tasks.db"), None).unwrap();
        assert_eq!(s.add("task 1", "", "user").unwrap(), 1);
        s.claim(1, "dev").unwrap();
        let for_a = s.guidance_add("lead", "dev", "about task 1", Some(1)).unwrap();
        let any = s.guidance_add("lead", "dev", "for whoever", None).unwrap();
        let ids = |g: Vec<Guidance>| g.into_iter().map(|g| g.id).collect::<Vec<_>>();
        assert_eq!(ids(s.guidance_take("dev", Some(1)).unwrap()), [for_a, any]);
        assert_eq!(ids(s.guidance_take("dev", Some(2)).unwrap()), [any], "task 2's session");
        assert_eq!(ids(s.guidance_take("dev", None).unwrap()), [any], "interactive session");
        assert_eq!(s.guidance_take("dev", Some(1)).unwrap()[0].task_id, Some(1));
        // 別的任務的 session、沒有任務的 session 都確認不了任務 1 的建議
        assert_eq!(s.guidance_ack("dev", Some(2), &[for_a]).unwrap(), 0);
        assert_eq!(s.guidance_ack("dev", None, &[for_a]).unwrap(), 0);
        assert_eq!(s.guidance_ack("other", Some(1), &[for_a]).unwrap(), 0);
        assert_eq!(s.guidance_pending("dev").unwrap(), 2);
        // 任務 2 的 session 先取走沒指定的
        assert_eq!(s.guidance_ack("dev", Some(2), &[any]).unwrap(), 1);
        assert_eq!(ids(s.guidance_take("dev", Some(1)).unwrap()), [for_a]);
        assert_eq!(s.guidance_ack("dev", Some(1), &[for_a]).unwrap(), 1);
        assert_eq!(s.guidance_pending("dev").unwrap(), 0);
        // 任務結束後沒送達的建議不佔上限 (不會擋住之後的建議)
        for _ in 0..MAX_PENDING {
            s.guidance_add("lead", "dev", "late", Some(1)).unwrap();
        }
        assert!(s.guidance_add("lead", "dev", "full", None).is_err());
        s.complete(1, "dev", super::super::Status::Done, "ok").unwrap();
        assert_eq!(s.guidance_pending("dev").unwrap(), 0);
        assert!(s.guidance_add("lead", "dev", "next", None).is_ok());
    }
}
