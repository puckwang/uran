//! WebUI 的 GitLab 頁的追蹤 (`gitlab_watch`) 與開啟紀錄 (`gitlab_seen`) (`docs/web/gitlab.md`「追蹤」「設定與資料」)。
//!
//! - 是 [`Store`] 的子模組 (共用連線與交易)
//! - `state_json` 是 oberon `web_watch` 的一列 (`updated_at`、留言數、HEAD、pipeline、狀態)；新動態由 [`news`] 比較前後兩次
//! - 每個 WebUI 使用者各自一份；追蹤上限 [`MAX_WATCH`]，開啟紀錄保存 [`SEEN_KEEP_DAYS`] 天、全部合計 [`MAX_SEEN`] 筆

use std::collections::HashMap;

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use super::{ITEM_TASK, Store};
use crate::error::{Error, Result};
use crate::time;

/// 每個 WebUI 使用者追蹤的上限
pub const MAX_WATCH: usize = 200;
/// 開啟紀錄的保存天數
pub const SEEN_KEEP_DAYS: i64 = 30;
/// 開啟紀錄合計的上限 (超過時刪除最舊的)
pub const MAX_SEEN: usize = 2000;
/// 同一個項目在這段時間內只記一次開啟
pub const SEEN_DEDUP_MS: i64 = 10_000;

/// 任務的項目 (`類型:專案:iid`)
const ITEM_KEY: &str =
    "json_extract(ext, '$.kind') || ':' || json_extract(ext, '$.project_id') || ':' || json_extract(ext, '$.iid')";

/// MR 或 Issue
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Item {
    pub kind: String,
    pub project_id: u64,
    pub iid: u64,
}

/// 追蹤的一項
#[derive(Debug, Clone, PartialEq)]
pub struct Watch {
    pub user: String,
    pub item: Item,
    pub added_ms: i64,
    pub state: Option<Value>,
    pub news: Option<Value>,
    pub news_ms: Option<i64>,
}

/// 加入追蹤的結果
#[derive(Debug, PartialEq, Eq)]
pub enum Added {
    Added,
    Already,
    Full,
}

fn i(v: u64) -> i64 {
    // 呼叫端已檢查 1..=2^53-1
    v.min(i64::MAX as u64) as i64
}

fn parse(s: Option<String>) -> Option<Value> {
    s.and_then(|s| serde_json::from_str(&s).ok())
}

/// 兩次狀態之間的新動態：新留言數、新的 push、pipeline 結果改變、狀態改變；沒有時為 `None`。
/// `prev` 為之前累積、還沒看過的新動態 (留言數相加，其餘以新的為準)
pub fn news(old: &Value, new: &Value, prev: Option<&Value>) -> Option<Value> {
    let mut out = prev.filter(|p| p.is_object()).cloned().unwrap_or_else(|| json!({}));
    let mut changed = false;
    let n = |v: &Value| v.get("user_notes_count").and_then(Value::as_u64).unwrap_or(0);
    if n(new) > n(old) {
        let before = out.get("notes").and_then(Value::as_u64).unwrap_or(0);
        out["notes"] = json!(before + n(new) - n(old));
        changed = true;
    }
    let str_of = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    let (sha_old, sha_new) = (str_of(old, "sha"), str_of(new, "sha"));
    if sha_new.is_some() && sha_old.is_some() && sha_new != sha_old {
        out["push"] = json!(true);
        changed = true;
    }
    // pipeline 的結果改變 (沒有 pipeline 不算)
    if let Some(p) = str_of(new, "pipeline")
        && str_of(old, "pipeline").as_deref() != Some(p.as_str())
    {
        out["pipeline"] = json!(p);
        changed = true;
    }
    if let (Some(a), Some(b)) = (str_of(old, "state"), str_of(new, "state"))
        && a != b
    {
        out["state"] = json!(b);
        changed = true;
    }
    if changed || prev.is_some_and(|p| p.as_object().is_some_and(|o| !o.is_empty())) {
        Some(out)
    } else {
        None
    }
}

/// `a` 的 `updated_at` 早於 `b` 的 (任一個讀不到時為否)
fn older(a: &Value, b: &Value) -> bool {
    let at = |v: &Value| time::parse_rfc3339(v.get("updated_at")?.as_str()?);
    matches!((at(a), at(b)), (Some(a), Some(b)) if a < b)
}

/// `web_watch` 的一列中，作為狀態保存的欄位
pub fn state_of(row: &Value) -> Value {
    let mut out = json!({});
    for k in [
        "path",
        "title",
        "state",
        "updated_at",
        "user_notes_count",
        "sha",
        "pipeline",
        "web_url",
    ] {
        if let Some(v) = row.get(k) {
            out[k] = v.clone();
        }
    }
    out
}

/// 新的狀態有任何欄位與記下的不同 (使用者看到了更新的內容)
fn adds(old: Option<&Value>, new: Option<&Value>) -> bool {
    new.and_then(Value::as_object)
        .is_some_and(|n| n.iter().any(|(k, v)| old.and_then(|o| o.get(k)) != Some(v)))
}

impl Store {
    fn watch_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Watch> {
        Ok(Watch {
            user: r.get(0)?,
            item: Item {
                kind: r.get(1)?,
                project_id: r.get::<_, i64>(2)? as u64,
                iid: r.get::<_, i64>(3)? as u64,
            },
            added_ms: r.get(4)?,
            state: parse(r.get(5)?),
            news: parse(r.get(6)?),
            news_ms: r.get(7)?,
        })
    }

    fn watches(&self, sql: &str, args: &[&dyn rusqlite::ToSql]) -> Result<Vec<Watch>> {
        let mut stmt = self.conn.prepare(sql).map_err(|e| self.db(e))?;
        let rows = stmt.query_map(args, Self::watch_row).map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(|e| self.db(e))
    }

    /// 加入追蹤 (`state` 為目前的狀態)；已追蹤時不變，達 [`MAX_WATCH`] 時不加
    pub fn watch_add(&self, user: &str, item: &Item, state: &Value) -> Result<Added> {
        self.immediate(|| {
            let exists: bool = self
                .conn
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM gitlab_watch WHERE user = ?1 AND kind = ?2 AND project_id = ?3 AND iid = ?4)",
                    params![user, item.kind, i(item.project_id), i(item.iid)],
                    |r| r.get(0),
                )
                .map_err(|e| self.db(e))?;
            if exists {
                return Ok(Added::Already);
            }
            let n: i64 = self
                .conn
                .query_row("SELECT COUNT(*) FROM gitlab_watch WHERE user = ?1", [user], |r| r.get(0))
                .map_err(|e| self.db(e))?;
            if n as usize >= MAX_WATCH {
                return Ok(Added::Full);
            }
            self.conn
                .execute(
                    "INSERT INTO gitlab_watch (user, kind, project_id, iid, added_ms, state_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![user, item.kind, i(item.project_id), i(item.iid), time::now_ms(), state.to_string()],
                )
                .map_err(|e| self.db(e))?;
            Ok(Added::Added)
        })
    }

    /// 取消追蹤；有刪除時為 true
    pub fn watch_remove(&self, user: &str, item: &Item) -> Result<bool> {
        let n = self
            .conn
            .execute(
                "DELETE FROM gitlab_watch WHERE user = ?1 AND kind = ?2 AND project_id = ?3 AND iid = ?4",
                params![user, item.kind, i(item.project_id), i(item.iid)],
            )
            .map_err(|e| self.db(e))?;
        Ok(n > 0)
    }

    /// 這個使用者追蹤的項目：有新動態的在前 (新動態新的在前)，其餘依加入時間新的在前
    pub fn watch_list(&self, user: &str) -> Result<Vec<Watch>> {
        self.watches(
            "SELECT user, kind, project_id, iid, added_ms, state_json, news, news_ms FROM gitlab_watch
             WHERE user = ?1 ORDER BY news IS NULL, news_ms DESC, added_ms DESC",
            &[&user],
        )
    }

    /// 所有使用者追蹤的項目 (daemon 的輪詢)
    pub fn watch_all(&self) -> Result<Vec<Watch>> {
        self.watches(
            "SELECT user, kind, project_id, iid, added_ms, state_json, news, news_ms FROM gitlab_watch ORDER BY user, kind, project_id, iid",
            &[],
        )
    }

    /// 輪詢的結果：與保存的狀態比較，累積新動態並保存新的狀態 (所有追蹤這個項目的使用者)。
    /// 比保存的狀態舊的略過 (等 GitLab 回應期間使用者開啟過項目)，下一輪再比
    pub fn watch_update(&self, item: &Item, row: &Value) -> Result<()> {
        let new = state_of(row);
        self.immediate(|| {
            let list = self.watches(
                "SELECT user, kind, project_id, iid, added_ms, state_json, news, news_ms FROM gitlab_watch
                 WHERE kind = ?1 AND project_id = ?2 AND iid = ?3",
                &[&item.kind, &i(item.project_id), &i(item.iid)],
            )?;
            let now = time::now_ms();
            for w in list {
                if w.state.as_ref().is_some_and(|old| older(&new, old)) {
                    continue;
                }
                let news = w.state.as_ref().and_then(|old| news(old, &new, w.news.as_ref()));
                let news_ms = if news != w.news { Some(now) } else { w.news_ms };
                self.conn
                    .execute(
                        "UPDATE gitlab_watch SET state_json = ?5, news = ?6, news_ms = ?7
                         WHERE user = ?1 AND kind = ?2 AND project_id = ?3 AND iid = ?4",
                        params![
                            w.user,
                            item.kind,
                            i(item.project_id),
                            i(item.iid),
                            new.to_string(),
                            news.map(|n| n.to_string()),
                            news_ms
                        ],
                    )
                    .map_err(|e| self.db(e))?;
            }
            Ok(())
        })
    }

    /// 項目已刪除、移出範圍或變成機密：所有使用者的追蹤與開啟紀錄都刪除
    pub fn watch_gone(&self, item: &Item) -> Result<()> {
        for t in ["gitlab_watch", "gitlab_seen"] {
            self.conn
                .execute(
                    &format!("DELETE FROM {t} WHERE kind = ?1 AND project_id = ?2 AND iid = ?3"),
                    params![item.kind, i(item.project_id), i(item.iid)],
                )
                .map_err(|e| self.db(e))?;
        }
        Ok(())
    }

    /// 記下使用者在 WebUI 開啟了這個項目 (`state` 為當時的狀態)：清除這個使用者追蹤的新動態。
    /// [`SEEN_DEDUP_MS`] 內已記過、狀態也沒變時不記，回 false。之後清掉過期與超過上限的紀錄
    pub fn seen_mark(&self, user: &str, item: &Item, state: Option<&Value>) -> Result<bool> {
        self.seen_record(user, item, state, true)
    }

    /// 使用者在 WebUI 操作了這個項目 (`state` 為操作後的狀態)：同開啟，不去重
    pub fn seen_set(&self, user: &str, item: &Item, state: &Value) -> Result<bool> {
        self.seen_record(user, item, Some(state), false)
    }

    fn seen_record(&self, user: &str, item: &Item, state: Option<&Value>, dedup: bool) -> Result<bool> {
        let now = time::now_ms();
        let recorded = self.immediate(|| {
            let last: Option<(i64, Option<String>)> = self
                .conn
                .query_row(
                    "SELECT seen_ms, state_json FROM gitlab_seen WHERE user = ?1 AND kind = ?2 AND project_id = ?3 AND iid = ?4",
                    params![user, item.kind, i(item.project_id), i(item.iid)],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(|e| self.db(e))?;
            let state = state.map(state_of);
            if dedup
                && let Some((t, old)) = last
                && (now - t).abs() < SEEN_DEDUP_MS
                && !adds(parse(old).as_ref(), state.as_ref())
            {
                return Ok(false);
            }
            self.conn
                .execute(
                    "INSERT INTO gitlab_seen (user, kind, project_id, iid, seen_ms, state_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT (user, kind, project_id, iid) DO UPDATE SET seen_ms = ?5, state_json = (CASE
                         WHEN ?6 IS NULL THEN state_json WHEN state_json IS NULL THEN ?6 ELSE json_patch(state_json, ?6) END)",
                    params![user, item.kind, i(item.project_id), i(item.iid), now, state.as_ref().map(Value::to_string)],
                )
                .map_err(|e| self.db(e))?;
            self.conn
                .execute(
                    // 新的狀態只覆蓋有的欄位 (概要沒有 pipeline：保留輪詢記下的)
                    "UPDATE gitlab_watch SET news = NULL, news_ms = NULL, state_json = (CASE
                         WHEN ?5 IS NULL THEN state_json WHEN state_json IS NULL THEN ?5 ELSE json_patch(state_json, ?5) END)
                     WHERE user = ?1 AND kind = ?2 AND project_id = ?3 AND iid = ?4",
                    params![user, item.kind, i(item.project_id), i(item.iid), state.as_ref().map(Value::to_string)],
                )
                .map_err(|e| self.db(e))?;
            Ok(true)
        })?;
        if recorded {
            self.seen_prune(now)?;
        }
        Ok(recorded)
    }

    fn seen_prune(&self, now: i64) -> Result<()> {
        self.conn
            .execute(
                "DELETE FROM gitlab_seen WHERE seen_ms < ?1",
                [now - SEEN_KEEP_DAYS * time::DAY_MS],
            )
            .map_err(|e| self.db(e))?;
        self.conn
            .execute(
                "DELETE FROM gitlab_seen WHERE rowid NOT IN (SELECT rowid FROM gitlab_seen ORDER BY seen_ms DESC LIMIT ?1)",
                [MAX_SEEN as i64],
            )
            .map_err(|e| self.db(e))?;
        Ok(())
    }

    /// 這個使用者上次開啟各項目時的狀態 (沒開過的不在結果中)
    pub fn seen_states(&self, user: &str, items: &[Item]) -> Result<Vec<(Item, Value)>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT state_json FROM gitlab_seen WHERE user = ?1 AND kind = ?2 AND project_id = ?3 AND iid = ?4",
            )
            .map_err(|e| self.db(e))?;
        let mut out = Vec::new();
        for it in items {
            let s: Option<Option<String>> = stmt
                .query_row(params![user, it.kind, i(it.project_id), i(it.iid)], |r| r.get(0))
                .optional()
                .map_err(|e| self.db(e))?;
            if let Some(v) = parse(s.flatten()) {
                out.push((it.clone(), v));
            }
        }
        Ok(out)
    }

    /// 這個 MR／Issue 的任務，含以它為目標的 Thread，新的在前 (最多 50 個)
    pub fn item_tasks(&self, item: &Item) -> Result<Vec<super::Task>> {
        self.query(
            &format!(
                "SELECT {} FROM tasks WHERE ({ITEM_TASK} OR source = 'thread') AND json_extract(ext, '$.kind') = ?1
                 AND json_extract(ext, '$.project_id') = ?2 AND json_extract(ext, '$.iid') = ?3 ORDER BY id DESC LIMIT 50",
                Self::COLUMNS
            ),
            &[&item.kind, &i(item.project_id), &i(item.iid)],
        )
    }

    /// 各項目最新的任務 (沒有的不在結果中)：和 [`Store::open_external`] 相同，Thread 的不算 (它不佔用這個項目)。
    /// 只掃一次 `tasks`
    pub fn latest_item_tasks(&self, items: &[Item]) -> Result<HashMap<Item, super::Task>> {
        let keys: Vec<String> = items
            .iter()
            .map(|it| format!("{}:{}:{}", it.kind, it.project_id, it.iid))
            .collect();
        let sql = format!(
            "SELECT {} FROM tasks WHERE id IN (
                 SELECT MAX(id) FROM tasks
                 WHERE {ITEM_TASK} AND {ITEM_KEY} IN (SELECT value FROM json_each(?1)) GROUP BY {ITEM_KEY})",
            Self::COLUMNS
        );
        Ok(self
            .query(&sql, &[&serde_json::Value::from(keys).to_string()])?
            .into_iter()
            .filter_map(|t| {
                let e = t.ext.as_ref()?;
                let item = Item {
                    kind: e.kind.clone(),
                    project_id: e.project_id,
                    iid: e.iid,
                };
                Some((item, t))
            })
            .collect())
    }

    /// 開 MR 的是 WebUI 對話的回合時記在任務上：merge 前列出那段對話還沒回答的待確認
    pub fn mr_from_session(&self, task: i64, project: u64, iid: u64, agent: &str, session: &str) -> Result<()> {
        let chat: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM chats WHERE last_session = ?1 AND agent = ?2 AND ?1 != ''",
                [session, agent],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| self.db(e))?;
        match chat {
            Some(c) => self.event(task, "uran", &format!("mr {project}!{iid} from chat {c}")),
            None => Ok(()),
        }
    }

    /// 開這個 MR 的對話 ([`Store::mr_from_session`])，與以 `claim_task` 接手 `tasks` (它的任務) 的對話
    pub fn mr_chats(&self, item: &Item, tasks: &[i64]) -> Result<Vec<String>> {
        // 後面接 UUID (0-9a-f、-)：以範圍查，用得到 events 的索引
        let prefix = format!("mr {}!{} from chat ", item.project_id, item.iid);
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT substr(event, length(?1) + 1) FROM events WHERE event >= ?1 AND event < ?1 || 'g' AND actor = 'uran'")
            .map_err(|e| self.db(e))?;
        let mut chats: Vec<String> = stmt
            .query_map([prefix], |r| r.get(0))
            .map_err(|e| self.db(e))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| self.db(e))?;
        for id in tasks {
            let chat = match self.claimant(*id)? {
                Some(super::Claimant::Chat(c)) => Some(c),
                Some(super::Claimant::Session(s)) => self
                    .conn
                    .query_row("SELECT chat_id FROM auto_runs WHERE session = ?1", [s], |r| {
                        r.get::<_, Option<String>>(0)
                    })
                    .optional()
                    .map_err(|e| self.db(e))?
                    .flatten(),
                None => None,
            };
            if let Some(c) = chat.filter(|c| !chats.contains(c)) {
                chats.push(c);
            }
        }
        Ok(chats)
    }

    /// 這些任務等待中的核准
    pub fn pending_approvals_of(&self, task_ids: &[i64]) -> Result<Vec<super::Approval>> {
        if task_ids.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<String> = task_ids.iter().map(i64::to_string).collect();
        self.approval_rows(
            &format!("WHERE status = 'pending' AND task_id IN ({})", ids.join(",")),
            &[],
        )
    }

    /// 追蹤中與否 (清單的 ☆)
    pub fn watched(&self, user: &str) -> Result<std::collections::HashSet<Item>> {
        Ok(self.watch_list(user)?.into_iter().map(|w| w.item).collect())
    }
}

/// 不合格的類型 (只限 `mr`、`issue`)
pub fn check_kind(kind: &str) -> Result<()> {
    if matches!(kind, "mr" | "issue") {
        Ok(())
    } else {
        Err(Error::new("kind must be mr or issue"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::Store;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open_at(&dir.path().join("tasks.db"), None).unwrap();
        (dir, s)
    }

    fn mr(iid: u64) -> Item {
        Item {
            kind: "mr".into(),
            project_id: 7,
            iid,
        }
    }

    #[test]
    fn news_counts_notes_push_pipeline_and_state() {
        let old = json!({"user_notes_count": 3, "sha": "a", "pipeline": "running", "state": "opened"});
        assert_eq!(news(&old, &old, None), None);
        let new = json!({"user_notes_count": 5, "sha": "b", "pipeline": "failed", "state": "merged"});
        assert_eq!(
            news(&old, &new, None),
            Some(json!({"notes": 2, "push": true, "pipeline": "failed", "state": "merged"}))
        );
        // 累積：留言數相加
        let newer = json!({"user_notes_count": 6, "sha": "b", "pipeline": "failed", "state": "merged"});
        assert_eq!(
            news(&new, &newer, Some(&json!({"notes": 2}))),
            Some(json!({"notes": 3}))
        );
        // 已有未看的新動態、這次沒變化：保留
        assert_eq!(
            news(&newer, &newer, Some(&json!({"push": true}))),
            Some(json!({"push": true}))
        );
        // 留言被刪除 (數量變少) 與 pipeline 消失不算
        let fewer = json!({"user_notes_count": 1, "sha": "a", "pipeline": null, "state": "opened"});
        assert_eq!(news(&old, &fewer, None), None);
    }

    /// 輪詢送出後使用者開啟了項目：較舊的輪詢結果不蓋掉看過的狀態，下一輪也不再算成新動態
    #[test]
    fn a_stale_poll_does_not_bring_back_seen_news() {
        let (_d, s) = store();
        let at = |t: &str, notes: u64| json!({"user_notes_count": notes, "updated_at": t});
        let news_of = || s.watch_list("alice").unwrap()[0].news.clone();
        // 時區寫法不同：以時間比較，不是字串
        let (old, new) = ("2026-12-01T09:00:00.000Z", "2026-12-01T18:00:00.000+08:00");
        s.watch_add("alice", &mr(1), &at(old, 1)).unwrap();
        s.seen_mark("alice", &mr(1), Some(&at(new, 2))).unwrap();
        s.watch_update(&mr(1), &at(old, 1)).unwrap();
        s.watch_update(&mr(1), &at(new, 2)).unwrap();
        assert_eq!(news_of(), None);
        // 之後的更新與沒有時間的照常比較
        s.watch_update(&mr(1), &at("2026-12-01T10:00:01.000Z", 3)).unwrap();
        assert_eq!(news_of(), Some(json!({"notes": 1})));
        s.watch_update(&mr(1), &json!({"user_notes_count": 5})).unwrap();
        assert_eq!(news_of(), Some(json!({"notes": 3})));
    }

    #[test]
    fn watch_is_per_user_and_capped() {
        let (_d, s) = store();
        let st = json!({"user_notes_count": 0});
        assert_eq!(s.watch_add("alice", &mr(1), &st).unwrap(), Added::Added);
        assert_eq!(s.watch_add("alice", &mr(1), &st).unwrap(), Added::Already);
        assert_eq!(s.watch_add("bob", &mr(1), &st).unwrap(), Added::Added);
        for n in 2..=MAX_WATCH as u64 {
            assert_eq!(s.watch_add("alice", &mr(n), &st).unwrap(), Added::Added);
        }
        assert_eq!(s.watch_add("alice", &mr(999), &st).unwrap(), Added::Full);
        assert_eq!(s.watch_list("alice").unwrap().len(), MAX_WATCH);
        assert_eq!(s.watch_list("bob").unwrap().len(), 1);
        assert!(s.watch_remove("alice", &mr(1)).unwrap());
        assert!(!s.watch_remove("alice", &mr(1)).unwrap());
        assert_eq!(s.watch_add("alice", &mr(999), &st).unwrap(), Added::Added);
    }

    #[test]
    fn polling_accumulates_news_until_seen() {
        let (_d, s) = store();
        s.watch_add("alice", &mr(1), &json!({"user_notes_count": 1, "state": "opened"}))
            .unwrap();
        s.watch_add("alice", &mr(2), &json!({"user_notes_count": 1, "state": "opened"}))
            .unwrap();
        s.watch_update(&mr(1), &json!({"user_notes_count": 3, "state": "opened", "extra": 1}))
            .unwrap();
        let l = s.watch_list("alice").unwrap();
        assert_eq!(l[0].item, mr(1), "有新動態的在前");
        assert_eq!(l[0].news, Some(json!({"notes": 2})));
        assert_eq!(
            l[0].state,
            Some(json!({"user_notes_count": 3, "state": "opened"})),
            "只保存狀態欄位"
        );
        assert!(l[0].news_ms.is_some());
        assert_eq!(l[1].news, None);
        assert!(
            s.seen_mark(
                "alice",
                &mr(1),
                Some(&json!({"user_notes_count": 3, "state": "opened"}))
            )
            .unwrap()
        );
        assert_eq!(
            s.watch_list("alice")
                .unwrap()
                .iter()
                .find(|w| w.item == mr(1))
                .unwrap()
                .news,
            None
        );
        // 10 秒內不重複記
        assert!(!s.seen_mark("alice", &mr(1), None).unwrap());
        assert_eq!(
            s.seen_states("alice", &[mr(1), mr(2)]).unwrap(),
            vec![(mr(1), json!({"user_notes_count": 3, "state": "opened"}))]
        );
        assert!(s.seen_states("bob", &[mr(1)]).unwrap().is_empty());
        // 狀態沒變不重複記；重讀後看到新留言的照記，成為新的基準
        let same = json!({"user_notes_count": 3, "state": "opened"});
        assert!(!s.seen_mark("alice", &mr(1), Some(&same)).unwrap());
        let newer = json!({"user_notes_count": 4, "state": "opened"});
        assert!(s.seen_mark("alice", &mr(1), Some(&newer)).unwrap());
        assert_eq!(s.seen_states("alice", &[mr(1)]).unwrap(), vec![(mr(1), newer)]);
        s.watch_gone(&mr(1)).unwrap();
        assert_eq!(s.watch_list("alice").unwrap().len(), 1);
        assert!(s.seen_states("alice", &[mr(1)]).unwrap().is_empty());
    }

    #[test]
    fn seen_is_pruned_by_age_and_count() {
        let (_d, s) = store();
        let old = time::now_ms() - (SEEN_KEEP_DAYS + 1) * time::DAY_MS;
        s.conn_for_tests()
            .execute(
                "INSERT INTO gitlab_seen (user, kind, project_id, iid, seen_ms) VALUES ('alice', 'mr', 7, 1, ?1)",
                [old],
            )
            .unwrap();
        for n in 0..MAX_SEEN as i64 + 5 {
            s.conn_for_tests()
                .execute(
                    "INSERT INTO gitlab_seen (user, kind, project_id, iid, seen_ms) VALUES ('bob', 'issue', 7, ?1, ?2)",
                    params![n + 10, old + time::DAY_MS * 2 + n],
                )
                .unwrap();
        }
        assert!(s.seen_mark("alice", &mr(2), None).unwrap());
        let n: i64 = s
            .conn_for_tests()
            .query_row("SELECT COUNT(*) FROM gitlab_seen", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, MAX_SEEN as i64);
        let gone: i64 = s
            .conn_for_tests()
            .query_row(
                "SELECT COUNT(*) FROM gitlab_seen WHERE user = 'alice' AND iid = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(gone, 0, "過期的刪除");
        let kept: i64 = s
            .conn_for_tests()
            .query_row(
                "SELECT COUNT(*) FROM gitlab_seen WHERE user = 'alice' AND iid = 2",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kept, 1, "最新的保留");
    }

    /// GitLab 觸發的、使用者指定而已確認的都算；還沒確認的不算；Thread 只列在項目的任務清單
    #[test]
    fn item_tasks_include_tasks_assigned_by_the_user() {
        let (_d, s) = store();
        let ext = |iid: u64, author: &str| crate::tasks::External {
            kind: "mr".into(),
            project_id: 7,
            iid,
            note_id: None,
            author: author.into(),
            web_url: format!("https://gitlab.example.com/g/p/-/merge_requests/{iid}"),
            path: "g/p".into(),
            creator: String::new(),
        };
        let ids = |iid: u64| -> Vec<i64> { s.item_tasks(&mr(iid)).unwrap().iter().map(|t| t.id).collect() };
        let latest = || {
            let mut l: Vec<(u64, i64)> = s
                .latest_item_tasks(&[mr(1), mr(2), mr(3), mr(4)])
                .unwrap()
                .iter()
                .map(|(it, t)| (it.iid, t.id))
                .collect();
            l.sort_unstable();
            l
        };
        let gitlab = s
            .add_external("t", "", "gitlab", "k1", &ext(1, "alice"), false)
            .unwrap()
            .0;
        s.claim(gitlab, "main").unwrap();
        s.complete(gitlab, "main", crate::tasks::Status::Done, "").unwrap();
        // 使用者指定：確認前不列，確認後列出且是最新的
        let user = s.add_item_request("mr", "7", 1, Some("main"), "").unwrap();
        let other = s.add_item_request("mr", "7", 2, None, "").unwrap();
        assert_eq!((ids(1), latest()), (vec![gitlab], vec![(1, gitlab)]));
        s.resolve_item_request(user, &ext(1, ""), "t", false).unwrap();
        s.resolve_item_request(other, &ext(2, ""), "t", false).unwrap();
        assert_eq!(ids(1), [user, gitlab]);
        assert_eq!(latest(), [(1, user), (2, other)]);
        // 以 MR 為目標的 Thread：只在項目的任務清單
        s.conn_for_tests()
            .execute(
                "INSERT INTO tasks (title, body, source, status, claimed_by, created_ms, updated_ms, ext)
                 VALUES ('t', '', 'thread', 'claimed', 'main', 1, 1, ?1)",
                [serde_json::to_string(&ext(3, "main")).unwrap()],
            )
            .unwrap();
        assert_eq!(ids(3).len(), 1);
        assert_eq!(latest(), [(1, user), (2, other)]);
        // 類型、專案不同的不算
        let issue = Item {
            kind: "issue".into(),
            ..mr(1)
        };
        let elsewhere = Item {
            project_id: 71,
            ..mr(1)
        };
        assert!(s.latest_item_tasks(&[issue, elsewhere]).unwrap().is_empty());
        assert!(s.latest_item_tasks(&[]).unwrap().is_empty());
    }

    #[test]
    fn kind_is_checked() {
        assert!(check_kind("mr").is_ok() && check_kind("issue").is_ok());
        assert!(check_kind("MR").is_err() && check_kind("epic").is_err());
    }
}
