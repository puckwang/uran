//! 自我改善的資料 (`docs/improve.md`)：`incidents` (回合中的狀況) 與 `lessons` (使用者核准的檢討)，是 [`Store`] 的子模組。
//!
//! 只供使用者判斷要改什麼：核准與權限的判斷不可讀這些表。

use rusqlite::{OptionalExtension, params};

use super::Store;
use crate::error::{Error, Result};
use crate::time;

/// 每個 Agent 24 小時內最多記幾筆 (超過的不記)
pub const MAX_INCIDENTS_PER_DAY: i64 = 200;
/// 狀況保留幾天 (`uran improve --days` 的上限)
pub const KEEP_DAYS: i64 = 30;
/// 指紋的長度上限 (bytes)
pub const MAX_FINGERPRINT: usize = 128;

/// 指紋：`來源:種類…`，2 到 4 段，每段是 `[A-Za-z0-9_]` 與 `-`、`.`
pub fn valid_fingerprint(s: &str) -> bool {
    s.len() <= MAX_FINGERPRINT
        && (2..=4).contains(&s.split(':').count())
        && s.split(':').all(|p| {
            !p.is_empty()
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        })
}

/// 一種狀況在期間內的次數
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trouble {
    pub fingerprint: String,
    pub count: u64,
    /// 發生過的 Agent，依名稱
    pub agents: Vec<String>,
}

/// 使用者核准的一則檢討
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lesson {
    pub id: i64,
    pub agent: String,
    pub lesson: String,
    pub reason: String,
}

impl Store {
    /// 記下一次狀況；超過每日上限時不記。同時刪掉過期的
    pub fn incident_add(&self, fingerprint: &str, agent: &str) -> Result<()> {
        if !valid_fingerprint(fingerprint) {
            return Err(Error::new("invalid fingerprint"));
        }
        let now = time::now_ms();
        self.conn
            .execute(
                "DELETE FROM incidents WHERE at_ms < ?1",
                [now - KEEP_DAYS * time::DAY_MS],
            )
            .map_err(|e| self.db(e))?;
        self.conn
            .execute(
                "INSERT INTO incidents (fingerprint, agent, at_ms) SELECT ?1, ?2, ?3
                 WHERE (SELECT COUNT(*) FROM incidents WHERE agent = ?2 AND at_ms >= ?4) < ?5",
                params![fingerprint, agent, now, now - time::DAY_MS, MAX_INCIDENTS_PER_DAY],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 同 [`Store::incident_add`]，寫不進去只記在 daemon 的紀錄：不影響原本的操作
    pub fn incident_logged(&self, fingerprint: &str, agent: &str) {
        if let Err(e) = self.incident_add(fingerprint, agent) {
            let why = crate::sanitize::terminal_safe(&e.0).to_string();
            crate::commands::daemon::log_line(&format!("{} [uran] improve: {why}", time::rfc3339(time::now_ms())));
        }
    }

    /// 核准被拒絕或過期。提問 (`ask`) 的「不同意」是答案；檢討本身被拒絕也不算
    pub(super) fn approval_incident(&self, agent: &str, action: &str, end: &str) {
        use crate::commands::daemon::{ASK_ACTION, LESSON_ACTION};
        if [ASK_ACTION, LESSON_ACTION].contains(&action) {
            return;
        }
        let action: String = action
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .take(64)
            .collect();
        self.incident_logged(&format!("approval:{action}:{end}"), agent);
    }

    /// 最近 `days` 天的狀況，次數多的在前。`agent`：只看這個 Agent
    pub fn troubles(&self, days: i64, agent: Option<&str>) -> Result<Vec<Trouble>> {
        let since = time::now_ms() - days.clamp(1, KEEP_DAYS) * time::DAY_MS;
        let mut stmt = self
            .conn
            .prepare(
                "SELECT fingerprint, COUNT(*) AS n, group_concat(DISTINCT agent) FROM incidents
                 WHERE at_ms >= ?1 AND (?2 IS NULL OR agent = ?2) GROUP BY fingerprint ORDER BY n DESC, fingerprint",
            )
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map(params![since, agent], |r| {
                // Agent 的名稱沒有 `,`
                let mut agents: Vec<String> = r.get::<_, String>(2)?.split(',').map(str::to_string).collect();
                agents.sort();
                Ok(Trouble {
                    fingerprint: r.get(0)?,
                    count: r.get::<_, i64>(1)?.max(0) as u64,
                    agents,
                })
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// 核准的檢討，依 Agent、先核准的在前 (`lessons.md` 的順序)。`agent`：只看這個 Agent
    pub fn lessons(&self, agent: Option<&str>) -> Result<Vec<Lesson>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, agent, lesson, reason FROM lessons WHERE ?1 IS NULL OR agent = ?1 ORDER BY agent, id")
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map([agent], |r| {
                Ok(Lesson {
                    id: r.get(0)?,
                    agent: r.get(1)?,
                    lesson: r.get(2)?,
                    reason: r.get(3)?,
                })
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// 加入一則核准的檢討；已有相同的文字時不變
    pub fn lesson_add(&self, agent: &str, lesson: &str, reason: &str) -> Result<()> {
        self.conn
            .execute(
                "INSERT OR IGNORE INTO lessons (agent, lesson, reason, created_ms) VALUES (?1, ?2, ?3, ?4)",
                params![agent, lesson, reason, time::now_ms()],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 移除這個 Agent 的一則；不存在時拒絕
    pub fn lesson_remove(&self, agent: &str, id: i64) -> Result<()> {
        let n = self
            .conn
            .execute("DELETE FROM lessons WHERE id = ?1 AND agent = ?2", params![id, agent])
            .map_err(|e| self.db(e))?;
        if n == 1 {
            Ok(())
        } else {
            Err(Error::new(format!("lesson {id} does not exist")))
        }
    }

    /// Agent 已刪除：之後同名的新 Agent 不沿用它的檢討
    pub fn lessons_forget(&self, agent: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM lessons WHERE agent = ?1", [agent])
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 內容相同的核准請求最近一次是被拒絕的 (紀錄還在時)
    pub fn approval_denied_before(&self, agent: &str, action: &str, hash: &str) -> Result<bool> {
        self.conn
            .query_row(
                "SELECT status FROM approvals WHERE agent = ?1 AND action = ?2 AND payload_hash = ?3 ORDER BY id DESC LIMIT 1",
                params![agent, action, hash],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map(|s| s.as_deref() == Some("denied"))
            .map_err(|e| self.db(e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let t = tempfile::tempdir().unwrap();
        let h = crate::home::Home::open_at(&t.path().join("u")).unwrap();
        let s = Store::open(&h).unwrap();
        (t, s)
    }

    #[test]
    fn troubles_are_counted_within_the_window() {
        let (_t, s) = store();
        for agent in ["main", "dev", "main"] {
            s.incident_add("tool:Edit:no_match", agent).unwrap();
        }
        s.incident_add("task:failed", "dev").unwrap();
        let seen = |days, agent| -> Vec<(String, u64, String)> {
            s.troubles(days, agent)
                .unwrap()
                .into_iter()
                .map(|t| (t.fingerprint, t.count, t.agents.join("+")))
                .collect()
        };
        let row = |f: &str, n, a: &str| (f.to_string(), n, a.to_string());
        assert_eq!(
            seen(7, None),
            [row("tool:Edit:no_match", 3, "dev+main"), row("task:failed", 1, "dev")]
        );
        assert_eq!(seen(7, Some("main")), [row("tool:Edit:no_match", 2, "main")]);
        s.conn_for_tests()
            .execute("UPDATE incidents SET at_ms = at_ms - ?1", [8 * time::DAY_MS])
            .unwrap();
        assert!(seen(7, None).is_empty());
        assert_eq!(seen(30, None).len(), 2);
    }

    #[test]
    fn incidents_are_checked_and_capped() {
        let (_t, s) = store();
        for bad in ["", "tool", "a:b:c:d:e", "a::b", "a:b c", "a:\u{202e}", "a:b/c", "a:b\n"] {
            assert!(s.incident_add(bad, "main").is_err(), "{bad:?}");
        }
        assert!(s.incident_add(&format!("a:{}", "b".repeat(127)), "main").is_err());
        for _ in 0..MAX_INCIDENTS_PER_DAY + 5 {
            s.incident_add("a:b", "main").unwrap();
        }
        s.incident_add("a:b", "dev").unwrap();
        assert_eq!(s.troubles(7, None).unwrap()[0].count, 201);
    }

    #[test]
    fn lessons_belong_to_one_agent() {
        let (_t, s) = store();
        for (agent, text) in [("main", "a"), ("main", "b"), ("main", "a"), ("dev", "a")] {
            s.lesson_add(agent, text, "r").unwrap();
        }
        let mine = s.lessons(Some("main")).unwrap();
        assert_eq!(mine.iter().map(|l| l.lesson.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert!(
            s.lesson_remove("dev", mine[0].id).is_err(),
            "another agent's lesson stays"
        );
        s.lesson_remove("main", mine[0].id).unwrap();
        assert!(s.lesson_remove("main", mine[0].id).is_err());
        s.lessons_forget("main").unwrap();
        let left = s.lessons(None).unwrap();
        assert_eq!(left.iter().map(|l| l.agent.as_str()).collect::<Vec<_>>(), ["dev"]);
    }

    /// 拒絕、過期的核准與失敗的任務各記一筆；提問的「不同意」、被拒絕的檢討與核准的不記
    #[test]
    fn decisions_and_failed_tasks_are_recorded() {
        use crate::commands::daemon::{ASK_ACTION, LESSON_ACTION};
        let (_t, s) = store();
        for (n, action, allow) in [
            (0, "push", false),
            (1, "push", true),
            (2, ASK_ACTION, false),
            (3, "GitLab comment", false),
            (4, LESSON_ACTION, false),
        ] {
            let id = s.request_approval(0, "dev", action, &format!("h{n}"), "x", "").unwrap();
            s.decide(id, allow).unwrap();
        }
        assert!(s.approval_denied_before("dev", LESSON_ACTION, "h4").unwrap());
        for (agent, action, hash) in [
            ("main", LESSON_ACTION, "h4"),
            ("dev", "push", "h1"),
            ("dev", LESSON_ACTION, "h"),
        ] {
            assert!(!s.approval_denied_before(agent, action, hash).unwrap());
        }
        s.request_approval(0, "dev", "create_mr", "h9", "x", "").unwrap();
        s.conn_for_tests()
            .execute(
                "UPDATE approvals SET created_ms = 0, expires_ms = 1 WHERE status = 'pending'",
                [],
            )
            .unwrap();
        s.approvals(true).unwrap();
        let task = s.add("t", "", "user").unwrap();
        s.claim(task, "dev").unwrap();
        s.complete(task, "dev", crate::tasks::Status::Failed, "x").unwrap();
        let got = s.troubles(7, Some("dev")).unwrap();
        let want = [
            "approval:create_mr:expired",
            "approval:gitlab_comment:denied",
            "approval:push:denied",
            "task:failed",
        ];
        assert_eq!(got.iter().map(|t| t.fingerprint.as_str()).collect::<Vec<_>>(), want);
        assert!(got.iter().all(|t| t.count == 1));
    }
}
