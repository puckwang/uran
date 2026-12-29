//! 從備份還原後先暫停的事 (`docs/backup.md`「還原之後」)。[`Store`] 的子模組。
//!
//! 備份之後可能已經做完的事 (push、留言、排程) 不可以自動再做一次：還沒做完的先移到 `restored`，由使用者逐一決定。

use rusqlite::{OptionalExtension, params};
use serde_json::Value;

use super::chats;
use super::{APPROVAL_TTL_MS, Store};
use crate::error::{Error, Result};
use crate::home::Home;
use crate::time;

/// 暫停的一件事
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub id: i64,
    /// `message`、`thread`、`notice`、`agent`、`quota`、`schedule`、`wake`、`watch`、`flow`、`task`
    pub kind: String,
    /// 排程、流程、任務的編號
    pub target: Option<i64>,
    pub chat: Option<String>,
    pub agent: Option<String>,
    pub label: String,
    /// 移出來的一列：放回去就會繼續
    row: Option<(String, String)>,
}

/// 整列移出來的表：(種類, 表, 條件, agent, 說明)
const MOVED: [(&str, &str, &str, &str, &str); 5] = [
    ("message", "chat_inbox", "1", "NULL", "t.text"),
    ("thread", "chat_queue", "1", "t.from_agent", "t.text"),
    ("notice", "chat_wakes", "t.delivered_ms IS NULL", "NULL", "t.text"),
    ("agent", "chat_peers", "t.delivered_ms IS NULL", "NULL", "t.text"),
    ("quota", "quota_waits", "1", "t.agent", "COALESCE(t.note, '')"),
];

const COLS: &str = "id, kind, ref, chat, agent, label, tbl, row";

impl Store {
    /// 還原後第一次開啟前：暫停還沒做完的事。回傳 (暫停幾件, 等待核准的件數)
    pub fn hold_restored(&self) -> Result<(usize, usize)> {
        let now = time::now_ms();
        self.immediate(|| {
            let run = |sql: &str| self.conn.execute(sql, []).map_err(|e| self.db(e));
            // 大廳：等回應的改為失敗，由使用者按「再試一次」
            run("DELETE FROM chat_inbox WHERE id IN (SELECT inbox FROM lobby_mentions WHERE state = 0)")?;
            run("UPDATE lobby_mentions SET state = 2, inbox = NULL WHERE state = 0")?;
            for (kind, tbl, on, agent, label) in MOVED {
                let cols = self.columns(tbl)?;
                let object: Vec<String> = cols.iter().map(|c| format!("'{c}', t.{c}")).collect();
                let chat = if tbl == "chat_queue" { "t.thread" } else { "t.chat" };
                run(&format!(
                    "INSERT INTO restored (kind, chat, agent, label, tbl, row, created_ms)
                     SELECT '{kind}', {chat}, {agent}, substr({label}, 1, 500), '{tbl}', json_object({}), {now}
                     FROM {tbl} t WHERE {on} ORDER BY t.rowid",
                    object.join(", ")
                ))?;
                run(&format!("DELETE FROM {tbl} AS t WHERE {on}"))?;
            }
            // 立即執行的要求 (`run_now`) 也取消：可能已經執行過
            run(&format!(
                "INSERT INTO restored (kind, ref, chat, agent, label, created_ms)
                 SELECT CASE kind WHEN 'recurring' THEN 'schedule' ELSE kind END, id, chat, agent, title, {now}
                 FROM schedules WHERE state = 'active' OR run_now != 0 ORDER BY id"
            ))?;
            run("UPDATE schedules SET state = CASE state WHEN 'active' THEN 'paused' ELSE state END, run_now = 0")?;
            run(&format!(
                "INSERT INTO restored (kind, ref, chat, agent, label, created_ms)
                 SELECT 'flow', id, chat, agent, name, {now} FROM flow_runs WHERE status IN ('running', 'waiting') ORDER BY id"
            ))?;
            // 執行到一半的任務回合：回到佇列，和還沒開始的一起保留
            run("UPDATE tasks SET status = 'queued', claimed_by = NULL
                 WHERE status = 'claimed' AND id IN (SELECT task_id FROM auto_runs WHERE ended_ms IS NULL)")?;
            run(&format!(
                "UPDATE auto_runs SET ended_ms = {now}, result = 'restored from a backup' WHERE ended_ms IS NULL"
            ))?;
            run(&format!(
                "INSERT INTO restored (kind, ref, agent, label, created_ms)
                 SELECT 'task', id, assignee, title, {now} FROM tasks WHERE status = 'queued' AND held = 0 ORDER BY id"
            ))?;
            run("UPDATE tasks SET held = 1 WHERE status = 'queued'")?;
            // 已核准、還沒使用的也要再核准一次
            let approvals = run(&format!(
                "UPDATE approvals SET status = 'pending', decided_ms = NULL, expires_ms = {}
                 WHERE status IN ('pending', 'approved')",
                now + APPROVAL_TTL_MS
            ))?;
            run("UPDATE comment_reviews SET state = 'open', choice = NULL WHERE state IN ('queued', 'sending')")?;
            run("UPDATE confirmations SET state = 'open', answer = NULL WHERE state = 'sending'")?;
            // 要送到 GitLab、其他主機的：可能已經送過。信箱換新的編號，對方才不會和之前的混在一起
            run("DELETE FROM pending_notices")?;
            run("DELETE FROM host_mail")?;
            run("DELETE FROM host_box")?;
            // 其他主機交來、還沒做的：那台可能已經改做別的，由那邊的 Agent 決定要不要再送
            run("DELETE FROM host_work")?;
            run("DELETE FROM server_shares")?;
            let n: i64 = self
                .conn
                .query_row("SELECT COUNT(*) FROM restored", [], |r| r.get(0))
                .map_err(|e| self.db(e))?;
            Ok((n.max(0) as usize, approvals))
        })
    }

    fn columns(&self, tbl: &str) -> Result<Vec<String>> {
        let mut s = self
            .conn
            .prepare("SELECT name FROM pragma_table_info(?1)")
            .map_err(|e| self.db(e))?;
        let rows = s.query_map([tbl], |r| r.get(0)).map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// 暫停中的，依加入的順序
    pub fn restored(&self) -> Result<Vec<Held>> {
        let mut s = self
            .conn
            .prepare(&format!("SELECT {COLS} FROM restored ORDER BY id"))
            .map_err(|e| self.db(e))?;
        let rows = s.query_map([], held).map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    pub fn restored_get(&self, id: i64) -> Result<Option<Held>> {
        self.conn
            .query_row(&format!("SELECT {COLS} FROM restored WHERE id = ?1"), [id], held)
            .optional()
            .map_err(|e| self.db(e))
    }

    /// 決定好了：從清單移除。`resume` 而且是移出來的一列時放回原本的表
    pub fn restored_done(&self, h: &Held, resume: bool) -> Result<()> {
        self.immediate(|| {
            let n = self
                .conn
                .execute("DELETE FROM restored WHERE id = ?1", [h.id])
                .map_err(|e| self.db(e))?;
            if n == 0 {
                return Err(Error::new("already decided"));
            }
            let Some((tbl, row)) = h.row.as_ref().filter(|_| resume) else {
                return Ok(());
            };
            if !MOVED.iter().any(|m| m.1 == tbl) {
                return Err(Error::new("unknown item"));
            }
            let gone = match &h.chat {
                Some(c) => self.chat(c)?.is_none_or(|c| c.state == chats::State::Closed),
                None => false,
            };
            if gone {
                return Err(Error::new("its chat is archived or deleted; unarchive the chat first"));
            }
            let old: Value = serde_json::from_str(row).map_err(|e| Error::new(e.to_string()))?;
            // 編號可能已經給了新的訊息：一律換新的，記著舊編號的一起改
            let cols: Vec<String> = self.columns(tbl)?.into_iter().filter(|c| c != "id").collect();
            let values: Vec<String> = cols.iter().map(|c| format!("json_extract(?1, '$.{c}')")).collect();
            self.conn
                .execute(
                    &format!(
                        "INSERT OR IGNORE INTO {tbl} ({}) VALUES ({})",
                        cols.join(", "),
                        values.join(", ")
                    ),
                    [row],
                )
                .map_err(|e| self.db(e))?;
            if tbl == "chat_inbox" {
                self.conn
                    .execute(
                        "UPDATE chat_said SET inbox = ?1 WHERE inbox = ?2 AND chat = ?3",
                        params![self.conn.last_insert_rowid(), old["id"].as_i64(), h.chat],
                    )
                    .map_err(|e| self.db(e))?;
            }
            Ok(())
        })
    }

    /// 稍後喚醒：恢復，或刪除
    pub fn wake_restore(&self, id: i64, resume: bool) -> Result<()> {
        if !resume {
            return self.schedule_remove(id).map(drop);
        }
        self.conn
            .execute(
                "UPDATE schedules SET state = 'active' WHERE id = ?1 AND kind = 'wake' AND state = 'paused'",
                [id],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 對話的事件檔截到資料庫記得的序號 (對話在備份資料庫之後才讀，可能多出幾則)，沒有對話的刪除。回傳對話數
    pub fn trim_chats(&self, home: &Home) -> Result<usize> {
        let dir = home.path(crate::home::STATE).join(chats::DIR);
        let mut known = std::collections::BTreeMap::new();
        {
            let mut s = self.conn.prepare("SELECT id, seq FROM chats").map_err(|e| self.db(e))?;
            let rows = s
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
                .map_err(|e| self.db(e))?;
            for r in rows {
                let (id, seq) = r.map_err(|e| self.db(e))?;
                known.insert(id, seq.max(0) as u64);
            }
        }
        for e in std::fs::read_dir(&dir)
            .map_err(|e| Error::io(dir.display(), e))?
            .flatten()
        {
            let name = e.file_name();
            if !name
                .to_str()
                .and_then(chats::file_chat)
                .is_some_and(|id| known.contains_key(id))
            {
                std::fs::remove_file(e.path()).map_err(|e| Error::io(dir.display(), e))?;
            }
        }
        self.immediate(|| {
            for (id, seq) in &known {
                let path = chats::event_path(home, id)?;
                chats::trim(&path, *seq)?;
                let (old, now) = chats::sizes(&path)?;
                self.conn
                    .execute(
                        "UPDATE chats SET bytes = ?2 WHERE id = ?1",
                        params![id, (old + now) as i64],
                    )
                    .map_err(|e| self.db(e))?;
            }
            Ok(())
        })?;
        Ok(known.len())
    }

    /// 只拿來看的一份：沒有回合在執行
    pub fn rest_chats(&self) -> Result<()> {
        self.conn
            .execute(
                "UPDATE chats SET state = 'idle' WHERE state IN ('running', 'waiting')",
                [],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 把 WAL 寫回主檔並改回一般的 journal：之後只剩一個檔案，可以直接搬
    pub fn checkpoint(&self) -> Result<()> {
        self.conn
            .pragma_update(None, "journal_mode", "DELETE")
            .map_err(|e| self.db(e))
    }
}

fn held(r: &rusqlite::Row) -> rusqlite::Result<Held> {
    let (tbl, row): (Option<String>, Option<String>) = (r.get(6)?, r.get(7)?);
    Ok(Held {
        id: r.get(0)?,
        kind: r.get(1)?,
        target: r.get(2)?,
        chat: r.get(3)?,
        agent: r.get(4)?,
        label: r.get(5)?,
        row: tbl.zip(row),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::Status;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open_at(&dir.path().join("tasks.db"), None).unwrap();
        s.conn
            .execute_batch(
                "INSERT INTO chats (id, agent, environment, origin, state, title, turn, seq, bytes, created_ms, updated_ms)
                 VALUES ('c1', 'main', 'default', 'web', 'idle', 't', 1, 1, 0, 1, 1);",
            )
            .unwrap();
        (dir, s)
    }

    /// 沒有任何一件會自動再做一次
    #[test]
    fn nothing_unfinished_runs_by_itself() {
        let (_d, s) = store();
        s.inbox_add("c1", "push it", None).unwrap();
        s.wake_add("c1", "thread done").unwrap();
        let task = s.add("review", "", "user").unwrap();
        s.conn
            .execute_batch(
                "INSERT INTO schedules (kind, agent, chat, title, text, state, due_ms, created_ms, cron)
                   VALUES ('recurring', 'main', NULL, 'daily', 'x', 'active', NULL, 1, '0 9 * * *'), ('wake', 'main', 'c1', 'later', 'x', 'active', 5, 1, NULL),
                          ('recurring', 'main', NULL, 'off', 'x', 'paused', NULL, 1, '0 9 * * *');
                 INSERT INTO flow_runs (flow, name, text, status, state, created_ms, updated_ms)
                   VALUES (1, 'f', '', 'running', '{}', 1, 1), (1, 'g', '', 'done', '{}', 1, 1);
                 INSERT INTO approvals (task_id, agent, action, payload_hash, summary, status, created_ms, decided_ms, expires_ms)
                   SELECT 0, 'main', 'push', 'h', 's', x.column1, n, n, 1
                   FROM (VALUES ('approved'), ('used')) x, (SELECT unixepoch() * 1000 AS n);
                 INSERT INTO tasks (title, body, source, status, claimed_by, created_ms, updated_ms)
                   VALUES ('half', '', 'gitlab', 'claimed', 'main', 1, 1);
                 INSERT INTO auto_runs (agent, task_id, session, started_ms) VALUES ('main', last_insert_rowid(), 's', 1);",
            )
            .unwrap();
        s.mail_put("host:vm", "call", "{}").unwrap();
        s.work_add("key:x", "{}").unwrap();
        let old = s.mail_bag("host:vm").unwrap().from;

        let (paused, approvals) = s.hold_restored().unwrap();
        let kinds: Vec<String> = s.restored().unwrap().into_iter().map(|h| h.kind).collect();
        assert_eq!(kinds, ["message", "notice", "schedule", "wake", "flow", "task", "task"]);
        assert_eq!((paused, approvals), (7, 1));
        assert!(s.inbox_all().unwrap().is_empty() && s.wake_chats().unwrap().is_empty());
        assert!(s.schedules().unwrap().iter().all(|x| !x.active()));
        assert!(s.flow_runs_going().unwrap().is_empty());
        assert!(s.work_next().unwrap().is_empty());
        assert!(s.auto_runs(true, 9).unwrap().is_empty());
        assert!(
            s.list(true)
                .unwrap()
                .iter()
                .all(|t| t.status == Status::Queued && t.held)
        );
        assert!(s.claim(task, "main").is_err());
        let statuses: Vec<String> = (1..=2).map(|i| s.approval(i).unwrap().unwrap().status).collect();
        assert_eq!(statuses, ["pending", "used"]);
        let bag = s.mail_bag("host:vm").unwrap();
        assert!(bag.items.is_empty() && bag.from != old);
    }

    #[test]
    fn a_resumed_message_goes_back_and_a_dropped_one_does_not() {
        let (_d, s) = store();
        let old = s.inbox_add("c1", "one", None).unwrap();
        s.said_add("c1", "one", Some(old)).unwrap();
        s.inbox_add("c1", "two", None).unwrap();
        s.hold_restored().unwrap();
        // 編號已經給了新的訊息
        assert_eq!(s.inbox_add("c1", "new", None).unwrap(), old);
        let l = s.restored().unwrap();
        s.restored_done(&l[0], true).unwrap();
        s.restored_done(&l[1], false).unwrap();
        assert!(s.restored_done(&l[0], true).is_err(), "only once");
        let texts: Vec<String> = s.inbox("c1").unwrap().into_iter().map(|q| q.text).collect();
        assert_eq!(texts, ["new", "one"]);
        assert!(s.restored().unwrap().is_empty());
    }

    #[test]
    fn a_message_of_an_archived_chat_stays() {
        let (_d, s) = store();
        s.inbox_add("c1", "one", None).unwrap();
        s.hold_restored().unwrap();
        s.chat_transition("c1", chats::Transition::Close).unwrap();
        let l = s.restored().unwrap();
        assert!(s.restored_done(&l[0], true).is_err());
        assert_eq!(s.restored().unwrap().len(), 1);
        s.restored_done(&l[0], false).unwrap();
    }
}
