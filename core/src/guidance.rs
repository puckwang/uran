//! supervisor 的建議 (`guide`)：被監督 Agent 的 session 下一次 hook (`/opt/uran/hooks/guidance`) 取得，
//! 以 `additionalContext` 交給 claude 後確認送達 (沒確認的下次再給)。只是建議：不改權限、不改任務 (docs/architecture.md)。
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
}

impl Store {
    /// 新增建議；回傳 id。未取走的超過 [`MAX_PENDING`] 時拒絕
    pub fn guidance_add(&self, from: &str, to: &str, text: &str) -> Result<i64> {
        let text = clean_line(text, MAX_TEXT, "text")?;
        let id = self.immediate(|| {
            let cutoff = time::now_ms() - KEEP_DAYS * 86_400_000;
            self.conn
                .execute("DELETE FROM guidance WHERE created_ms < ?1", [cutoff])
                .map_err(|e| self.db(e))?;
            let n: i64 = self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM guidance WHERE to_agent = ?1 AND delivered_ms IS NULL",
                    [to],
                    |r| r.get(0),
                )
                .map_err(|e| self.db(e))?;
            if n >= MAX_PENDING as i64 {
                return Err(Error::new(format!(
                    "{to} already has {MAX_PENDING} undelivered messages: wait until its session picks them up"
                )));
            }
            self.conn
                .execute(
                    "INSERT INTO guidance (from_agent, to_agent, text, created_ms) VALUES (?1, ?2, ?3, ?4)",
                    params![from, to, text, time::now_ms()],
                )
                .map_err(|e| self.db(e))?;
            Ok(self.conn.last_insert_rowid())
        })?;
        if let Some(a) = &self.audit {
            a.record("guidance", serde_json::json!({"from": from, "to": to, "id": id}));
        }
        Ok(id)
    }

    /// `to` 最早的幾則還沒確認送達的建議 (不標記：hook 交給 claude 後再以 [`Store::guidance_ack`] 確認，
    /// 中途失敗的下次再給，不會遺失)
    pub fn guidance_take(&self, to: &str) -> Result<Vec<Guidance>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, from_agent, text, created_ms FROM guidance
                 WHERE to_agent = ?1 AND delivered_ms IS NULL ORDER BY id LIMIT ?2",
            )
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map(params![to, TAKE as i64], |r| {
                Ok(Guidance {
                    id: r.get(0)?,
                    from: r.get(1)?,
                    text: r.get(2)?,
                    created: time::rfc3339(r.get(3)?),
                })
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// 確認送達：只標記給 `to` 的、還沒確認的 (別人的 id 不動)；回傳標記的筆數
    pub fn guidance_ack(&self, to: &str, ids: &[i64]) -> Result<usize> {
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
                        "UPDATE guidance SET delivered_ms = ?3 WHERE id = ?1 AND to_agent = ?2 AND delivered_ms IS NULL",
                        params![id, to, now],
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
                "SELECT COUNT(*) FROM guidance WHERE to_agent = ?1 AND delivered_ms IS NULL",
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
        s.guidance_add("lead", "a", "check the\ntests first").unwrap();
        s.guidance_add("lead", "a", "second").unwrap();
        s.guidance_add("lead", "b", "for b").unwrap();
        assert_eq!(s.guidance_pending("a").unwrap(), 2);
        let got = s.guidance_take("a").unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(
            (got[0].from.as_str(), got[0].text.as_str()),
            ("lead", "check the tests first")
        );
        // 沒確認前再問一次還是給 (hook 中途失敗不遺失)
        assert_eq!(s.guidance_take("a").unwrap().len(), 2);
        let ids: Vec<i64> = got.iter().map(|g| g.id).collect();
        // 別的 agent 不能確認 a 的建議；不存在的 id 不算
        assert_eq!(s.guidance_ack("b", &ids).unwrap(), 0);
        assert_eq!(s.guidance_ack("a", &[9999]).unwrap(), 0);
        assert_eq!(s.guidance_pending("a").unwrap(), 2);
        assert_eq!(s.guidance_ack("a", &ids).unwrap(), 2);
        assert!(s.guidance_take("a").unwrap().is_empty(), "delivered once acked");
        assert_eq!(s.guidance_ack("a", &ids).unwrap(), 0, "acking twice changes nothing");
        assert_eq!(s.guidance_take("b").unwrap().len(), 1);
        assert!(s.guidance_ack("a", &[]).is_err());
        assert!(s.guidance_ack("a", &[1, 2, 3, 4, 5, 6]).is_err());
        // 控制字元清除、空白與過長拒絕
        assert!(s.guidance_add("lead", "a", "  ").is_err());
        assert!(s.guidance_add("lead", "a", &"x".repeat(MAX_TEXT + 1)).is_err());
        s.guidance_add("lead", "a", "a\u{1b}[2Jb\u{202e}c").unwrap();
        let g = s.guidance_take("a").unwrap();
        assert_eq!(g[0].text, "a[2Jbc");
        s.guidance_ack("a", &[g[0].id]).unwrap();
        for i in 0..MAX_PENDING {
            s.guidance_add("lead", "a", &format!("m{i}")).unwrap();
        }
        assert!(s.guidance_add("lead", "a", "one more").is_err());
        // 一次最多給 TAKE 則
        let first = s.guidance_take("a").unwrap();
        assert_eq!(first.len(), TAKE);
        s.guidance_ack("a", &first.iter().map(|g| g.id).collect::<Vec<_>>())
            .unwrap();
        assert_eq!(s.guidance_pending("a").unwrap(), (MAX_PENDING - TAKE) as i64);
    }
}
