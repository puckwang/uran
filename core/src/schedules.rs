//! 排程的資料 (`docs/web/schedules.md`)：`schedules` 表，是 [`Store`] 的子模組。
//!
//! - `recurring`：定期排程。`next_wall` 是下一次的當地時間 (1970-01-01 00:00 起的分鐘)，不存絕對時刻：
//!   夏令時間或時區改變時不必重算，時鐘倒退也不重複執行
//! - `wake`：一段對話的稍後喚醒，`due_ms` 是絕對時刻；送達後刪除
//! - `watch`：主對話盯的 MR，有變動時喚醒它 (執行見 `commands/watches.rs`)

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uran_web_proto::schedules::Cron;

use super::Store;
use super::chats::State;
use crate::error::{Error, Result};
use crate::time;

/// 定期排程的總數上限 (含暫停、等你啟用的)
pub const MAX_RECURRING: usize = 30;
/// 每個 Agent 自己建立的定期排程上限
pub const MAX_BY_AGENT: usize = 5;
/// Agent 建立的定期排程，兩次之間最短的間隔 (分鐘)
pub const MIN_AGENT_GAP: i64 = 15;
/// 每段對話等待中的稍後喚醒上限
pub const MAX_WAKES: usize = 5;
/// 稍後喚醒最久多久之後 (分鐘；7 天)
pub const MAX_WAKE_MINUTES: i64 = 7 * 24 * 60;
/// 每段對話的盯 MR 上限 (含暫停、等你啟用的)
pub const MAX_WATCHES: usize = 5;
/// 盯 MR 的總數上限
pub const MAX_ALL_WATCHES: usize = 30;
/// 一個盯 MR 最多指定幾個 MR
pub const MAX_WATCH_MRS: usize = 20;
/// uran 推上的 commit 記多久
const PUSHED_KEEP_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// 連續失敗幾次就暫停 (定期排程) 或放棄 (稍後喚醒)
pub const MAX_FAILS: i64 = 3;
/// 比現在的下一次多這麼久就重算 (分鐘)：主機時鐘曾經調快再調回來。夏令時間結束只差 60 分鐘，不重算
const CLOCK_SLACK: i64 = 120;
/// `last_result`：這一次開始不了 (顯示為 `failed`，見 [`Schedule::last_shown`])
const START_FAILED: &str = "start_failed";

/// 指定的 MR
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MrRef {
    pub project_id: u64,
    pub path: String,
    pub iid: u64,
}

impl std::fmt::Display for MrRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}!{}", self.path, self.iid)
    }
}

/// 盯 MR 的對象
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WatchOn {
    /// 指派給這個人審查、開啟中的 MR (bot 的範圍內)
    Reviewer(String),
    Mrs(Vec<MrRef>),
}

/// pipeline 結束時要不要喚醒：盯 MR 時選的，與使用者允許的 (`web.watch_pipelines`)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Pipelines {
    #[default]
    Off,
    Failed,
    Success,
    All,
}

impl Pipelines {
    pub fn as_str(self) -> &'static str {
        match self {
            Pipelines::Off => "off",
            Pipelines::Failed => "failed",
            Pipelines::Success => "success",
            Pipelines::All => "all",
        }
    }

    /// 結果為成功 (`ok`) 或失敗時要喚醒
    pub fn wants(self, ok: bool) -> bool {
        self == Pipelines::All || self == if ok { Pipelines::Success } else { Pipelines::Failed }
    }

    /// 兩邊都要的
    pub fn and(self, other: Pipelines) -> Pipelines {
        match [false, true].map(|ok| self.wants(ok) && other.wants(ok)) {
            [true, true] => Pipelines::All,
            [true, false] => Pipelines::Failed,
            [false, true] => Pipelines::Success,
            [false, false] => Pipelines::Off,
        }
    }
}

/// `schedules.watch` 的內容
#[derive(Serialize, Deserialize)]
struct Watched {
    #[serde(flatten)]
    on: WatchOn,
    #[serde(default, skip_serializing_if = "is_off")]
    pipelines: Pipelines,
}

fn is_off(p: &Pipelines) -> bool {
    *p == Pipelines::Off
}

/// 結束的 pipeline。重跑後 `id` 相同、`at` 不同
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub id: u64,
    pub ok: bool,
    /// 結束的時間 (GitLab 的時鐘；讀不到時為 0)
    pub at: i64,
}

/// 上次查到的一個 MR
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MrSeen {
    pub sha: String,
    pub notes: u64,
    /// 上次查詢沒有出現：翻頁途中可能漏一筆，連續兩次才算離開清單
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub missed: bool,
    /// 記下時清單超過讀取上限 (只有最新的)：之後從末端遞補進來的不是新的指派
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
    /// 目前 HEAD 的 pipeline 的結果；還在跑、不需要喚醒的為 `None`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<Run>,
    /// 最後一個處理過的結果：同一個不重複喚醒
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told: Option<Run>,
    /// 連續失敗幾次；成功、別人推了新的 commit 或使用者說話後歸零
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fails: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// `專案 id:iid` → 狀態
pub type Seen = BTreeMap<String, MrSeen>;

/// 一個 MR 還沒送達的變動。只有編號、數量與 sha，沒有外部人寫的文字
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MrNews {
    /// `group/project!iid`
    pub mr: String,
    pub assigned: bool,
    /// 新的 HEAD
    pub sha: Option<String>,
    /// 別人的新留言數
    pub notes: u64,
    /// pipeline 結束了，與這是連續第幾次失敗 (成功為 0)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipeline: Option<(Run, u32)>,
}

impl MrNews {
    pub fn is_empty(&self) -> bool {
        !self.assigned && self.sha.is_none() && self.notes == 0 && self.pipeline.is_none()
    }
}

pub type News = BTreeMap<String, MrNews>;

/// 把後來的變動併進還沒送達的
fn merge(old: &mut News, new: &News) {
    for (k, n) in new {
        let o = old.entry(k.clone()).or_default();
        o.mr.clone_from(&n.mr);
        o.assigned |= n.assigned;
        o.sha = n.sha.clone().or(o.sha.take());
        o.notes += n.notes;
        o.pipeline = n.pipeline.or(o.pipeline);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Recurring,
    Wake,
    Watch,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Recurring => "recurring",
            Kind::Wake => "wake",
            Kind::Watch => "watch",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schedule {
    pub id: i64,
    pub kind: Kind,
    pub agent: String,
    /// 稍後喚醒、盯 MR 的對話
    pub chat: Option<String>,
    pub title: String,
    pub text: String,
    pub cron: Option<String>,
    pub next_wall: Option<i64>,
    pub due_ms: Option<i64>,
    /// `active`、`proposed`、`paused`
    pub state: String,
    pub same_chat: bool,
    pub catch_up: bool,
    pub run_now: bool,
    /// `run_now` 是等容器或等重啟而留著的 ([`Store::schedule_hold`]、[`Store::schedule_hold_restart`])，不是使用者剛要求的
    pub held: bool,
    pub by_agent: bool,
    pub created_ms: i64,
    pub last_ms: Option<i64>,
    /// `started`、`done`、`failed`、`start_failed`、`missed`、`skipped`。給人看的用 [`Schedule::last_shown`]
    pub last_result: Option<String>,
    pub last_chat: Option<String>,
    pub fails: i64,
    pub note: Option<String>,
    /// 盯 MR 的對象、上次查到的狀態、還沒送達的變動
    pub watch: Option<WatchOn>,
    pub pipelines: Pipelines,
    pub seen: Option<Seen>,
    pub news: News,
}

impl Schedule {
    pub fn active(&self) -> bool {
        self.state == "active"
    }

    /// 上一次的結果與那次的對話。沒有開始的沒有對話：`last_chat` 是更早一次的，只供接續
    pub fn last_shown(&self) -> (Option<&str>, Option<&str>) {
        let chat = self.last_chat.as_deref();
        match self.last_result.as_deref() {
            Some(START_FAILED) => (Some("failed"), None),
            r @ (Some("missed") | Some("skipped")) => (r, None),
            r => (r, chat),
        }
    }
}

/// 新增或修改定期排程的內容
#[derive(Debug, Clone, Copy)]
pub struct Recurring<'a> {
    pub agent: &'a str,
    pub title: &'a str,
    pub text: &'a str,
    pub cron: &'a Cron,
    pub same_chat: bool,
    pub catch_up: bool,
}

/// `run_now` 的值：等容器或等重啟而留著 (使用者要求的為 1)
const HELD: i64 = 2;

const COLS: &str = "id, kind, agent, chat, title, text, cron, next_wall, due_ms, state, same_chat, catch_up, run_now, \
                    by_agent, created_ms, last_ms, last_result, last_chat, fails, note, watch, seen, news";

fn parse<T: serde::de::DeserializeOwned>(s: Option<String>) -> Option<T> {
    s.and_then(|s| serde_json::from_str(&s).ok())
}

fn text<T: Serialize>(v: &T) -> Result<String> {
    serde_json::to_string(v).map_err(|e| Error::new(e.to_string()))
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Schedule> {
    let (watch, pipelines) = parse::<Watched>(r.get(20)?).map(|w| (w.on, w.pipelines)).unzip();
    Ok(Schedule {
        id: r.get(0)?,
        kind: match r.get::<_, String>(1)?.as_str() {
            "wake" => Kind::Wake,
            "watch" => Kind::Watch,
            _ => Kind::Recurring,
        },
        agent: r.get(2)?,
        chat: r.get(3)?,
        title: r.get(4)?,
        text: r.get(5)?,
        cron: r.get(6)?,
        next_wall: r.get(7)?,
        due_ms: r.get(8)?,
        state: r.get(9)?,
        same_chat: r.get(10)?,
        catch_up: r.get(11)?,
        run_now: r.get::<_, i64>(12)? != 0,
        held: r.get::<_, i64>(12)? == HELD,
        by_agent: r.get(13)?,
        created_ms: r.get(14)?,
        last_ms: r.get(15)?,
        last_result: r.get(16)?,
        last_chat: r.get(17)?,
        fails: r.get(18)?,
        note: r.get(19)?,
        watch,
        pipelines: pipelines.unwrap_or_default(),
        seen: parse(r.get(21)?),
        news: parse(r.get(22)?).unwrap_or_default(),
    })
}

impl Store {
    fn schedules_where(&self, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Result<Vec<Schedule>> {
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT {COLS} FROM schedules WHERE {cond}"))
            .map_err(|e| self.db(e))?;
        let rows = stmt.query_map(p, row).map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    fn schedules_exec(&self, sql: &str, p: &[&dyn rusqlite::ToSql]) -> Result<usize> {
        self.conn.execute(sql, p).map_err(|e| self.db(e))
    }

    /// 全部：定期排程在前，各自先建立的在前
    pub fn schedules(&self) -> Result<Vec<Schedule>> {
        self.schedules_where("1 ORDER BY kind != 'recurring', id", &[])
    }

    pub fn schedule(&self, id: i64) -> Result<Option<Schedule>> {
        Ok(self.schedules_where("id = ?1", &[&id])?.pop())
    }

    pub fn schedule_remove(&self, id: i64) -> Result<bool> {
        Ok(self.schedules_exec("DELETE FROM schedules WHERE id = ?1", &[&id])? > 0)
    }

    // ------------------------------------------------------------ 定期排程

    /// 新增定期排程；`next_wall` 是第一次的時間。總數達 [`MAX_RECURRING`]，或 Agent 建立的 (`by_agent`)
    /// 達 [`MAX_BY_AGENT`] 時拒絕
    pub fn schedule_add(&self, r: &Recurring, next_wall: i64, state: &str, by_agent: bool) -> Result<i64> {
        self.immediate(|| {
            let all = self.schedules_where("kind = 'recurring'", &[])?;
            if all.len() >= MAX_RECURRING {
                return Err(Error::new(format!(
                    "there are already {MAX_RECURRING} schedules; remove some first"
                )));
            }
            if by_agent && all.iter().filter(|s| s.by_agent && s.agent == r.agent).count() >= MAX_BY_AGENT {
                return Err(Error::new(format!(
                    "{} already created {MAX_BY_AGENT} schedules; cancel one first",
                    r.agent
                )));
            }
            self.schedules_exec(
                "INSERT INTO schedules (kind, agent, title, text, cron, next_wall, state, same_chat, catch_up, by_agent, created_ms)
                 VALUES ('recurring', ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![r.agent, r.title, r.text, r.cron.as_str(), next_wall, state, r.same_chat, r.catch_up, by_agent, time::now_ms()],
            )?;
            Ok(self.conn.last_insert_rowid())
        })
    }

    /// 使用者修改：內容由使用者確認過，之後算使用者建立的
    // 時間改了：等著補上的執行 (`commands::schedules::hold_due`) 不再執行
    pub fn schedule_update(&self, id: i64, r: &Recurring, next_wall: i64) -> Result<bool> {
        Ok(self.schedules_exec(
            "UPDATE schedules SET agent = ?2, title = ?3, text = ?4, cron = ?5, next_wall = ?6, same_chat = ?7,
                 catch_up = ?8, by_agent = 0, fails = 0,
                 run_now = CASE WHEN run_now = 2 AND cron IS NOT ?5 THEN 0 ELSE run_now END WHERE id = ?1 AND kind = 'recurring'",
            params![
                id,
                r.agent,
                r.title,
                r.text,
                r.cron.as_str(),
                next_wall,
                r.same_chat,
                r.catch_up
            ],
        )? > 0)
    }

    /// 啟用：從現在起算下一次 (暫停期間的不補跑)
    pub fn schedule_resume(&self, id: i64, next_wall: i64) -> Result<bool> {
        Ok(self.schedules_exec(
            "UPDATE schedules SET state = 'active', next_wall = ?2, fails = 0, note = NULL
             WHERE id = ?1 AND kind = 'recurring' AND state != 'active'",
            params![id, next_wall],
        )? > 0)
    }

    /// 暫停 (定期排程、盯 MR)；`why` 顯示給使用者 (使用者自己暫停時沒有)。等你啟用的不變
    pub fn schedule_pause(&self, id: i64, why: Option<&str>) -> Result<bool> {
        Ok(self.schedules_exec(
            "UPDATE schedules SET state = 'paused', run_now = 0, note = ?2, news = NULL
             WHERE id = ?1 AND kind IN ('recurring', 'watch') AND state = 'active'",
            params![id, why],
        )? > 0)
    }

    /// 到時間但正在等待重啟：重啟後執行。和你按的立即執行 (1) 分開記為 [`HELD`]：改了時間就不補上
    pub fn schedule_hold_restart(&self, id: i64) -> Result<bool> {
        Ok(self.schedules_exec(
            "UPDATE schedules SET run_now = ?2 WHERE id = ?1 AND kind = 'recurring' AND state = 'active' AND run_now = 0",
            params![id, HELD],
        )? > 0)
    }

    /// 立即執行一次 (暫停中的也可以)；等你啟用的要先啟用
    pub fn schedule_run_now(&self, id: i64) -> Result<bool> {
        Ok(self.schedules_exec(
            "UPDATE schedules SET run_now = 1 WHERE id = ?1 AND kind = 'recurring' AND state != 'proposed'",
            &[&id],
        )? > 0)
    }

    /// 這一次等容器可以用再執行。期間被暫停、刪除或換了 Agent 時回傳 false (不再執行)
    pub fn schedule_hold(&self, s: &Schedule) -> Result<bool> {
        Ok(self.schedules_exec(
            "UPDATE schedules SET run_now = CASE run_now WHEN 0 THEN ?3 ELSE run_now END
             WHERE id = ?1 AND agent = ?2 AND kind = 'recurring' AND state = 'active'",
            params![s.id, s.agent, HELD],
        )? > 0)
    }

    /// 不能再執行 (它的 Agent 不見了)：暫停，也不再立即執行；已經停著、沒有要執行的回傳 false
    pub fn schedule_stop(&self, id: i64, why: &str) -> Result<bool> {
        Ok(self.schedules_exec(
            "UPDATE schedules SET state = 'paused', run_now = 0, note = ?2
             WHERE id = ?1 AND kind = 'recurring' AND (state = 'active' OR run_now != 0)",
            params![id, why],
        )? > 0)
    }

    /// Agent 被刪除：它的定期排程一併停下 (同名的新 Agent 不會自動接手)。等你啟用的維持：啟用前仍先列出內容
    pub fn schedules_pause_agent(&self, agent: &str, why: &str) -> Result<()> {
        self.schedules_exec(
            "UPDATE schedules SET state = CASE WHEN state = 'proposed' THEN state ELSE 'paused' END, run_now = 0, note = ?2
             WHERE agent = ?1 AND kind = 'recurring'",
            params![agent, why],
        )
        .map(drop)
    }

    /// 到時間的定期排程。`wall` 是現在的當地時間 (分鐘)，讀不到時區時為 None (只看立即執行的)
    pub fn schedules_due(&self, wall: Option<i64>) -> Result<Vec<Schedule>> {
        self.schedules_where(
            "kind = 'recurring' AND (run_now != 0 OR (state = 'active' AND next_wall <= ?1)) ORDER BY id",
            &[&wall],
        )
    }

    /// 下一次比應有的晚太多 (主機時鐘曾經調快再調回來)：改回從現在起算的下一次
    pub fn schedules_fix_clock(&self, wall: i64) -> Result<()> {
        for s in self.schedules_where(
            "kind = 'recurring' AND state = 'active' AND next_wall > ?1",
            &[&(wall + CLOCK_SLACK)],
        )? {
            let Some(cron) = s.cron.as_deref().and_then(|c| Cron::parse(c).ok()) else {
                continue;
            };
            if s.next_wall > cron.next(wall + CLOCK_SLACK) {
                self.schedules_exec(
                    "UPDATE schedules SET next_wall = ?2 WHERE id = ?1 AND next_wall = ?3",
                    params![s.id, cron.next(wall), s.next_wall],
                )?;
            }
        }
        Ok(())
    }

    /// 取走這一次：先把下一次往後推再執行 (中途當機時少跑一次，不會重複跑)。期間被改過時回傳 false
    pub fn schedule_claim(&self, s: &Schedule, next_wall: Option<i64>) -> Result<bool> {
        Ok(self.schedules_exec(
            "UPDATE schedules SET next_wall = ?2, run_now = 0
             WHERE id = ?1 AND next_wall IS ?3 AND (run_now != 0) = ?4 AND state = ?5",
            params![s.id, next_wall, s.next_wall, s.run_now, s.state],
        )? > 0)
    }

    /// 這一次開始了：之後由 [`Store::schedules_settle`] 依對話的狀態改為 `done` 或 `failed`
    pub fn schedule_started(&self, id: i64, chat: &str) -> Result<()> {
        self.schedules_exec(
            "UPDATE schedules SET last_result = 'started', last_chat = ?2, last_ms = ?3, note = NULL WHERE id = ?1",
            params![id, chat, time::now_ms()],
        )
        .map(drop)
    }

    /// 這一次沒有執行：`missed` (錯過)、`skipped` (上一次還在執行)。上一次還沒結束時只記原因：
    /// 它的結果 (含失敗次數) 之後照常結算
    pub fn schedule_not_run(&self, id: i64, result: &str, note: &str) -> Result<()> {
        self.schedules_exec(
            "UPDATE schedules SET note = ?3, last_ms = CASE WHEN last_result IS 'started' THEN last_ms ELSE ?4 END,
                 last_result = CASE WHEN last_result IS 'started' THEN last_result ELSE ?2 END WHERE id = ?1",
            params![id, result, note, time::now_ms()],
        )
        .map(drop)
    }

    /// 這一次失敗：開始的回合失敗 (`failed`)，或開始不了 ([`START_FAILED`]，`last_chat` 仍是更早那次的)；
    /// 連續 [`MAX_FAILS`] 次時暫停並回傳 true
    pub fn schedule_failed(&self, id: i64, why: &str) -> Result<bool> {
        self.immediate(|| {
            self.schedules_exec(
                "UPDATE schedules SET last_ms = CASE WHEN last_result IS 'started' THEN last_ms ELSE ?3 END,
                     last_result = CASE WHEN last_result IS 'started' THEN 'failed' ELSE ?4 END,
                     fails = fails + 1, note = ?2 WHERE id = ?1",
                params![id, why, time::now_ms(), START_FAILED],
            )?;
            Ok(self.schedules_exec(
                "UPDATE schedules SET state = 'paused' WHERE id = ?1 AND state = 'active' AND fails >= ?2",
                params![id, MAX_FAILS],
            )? > 0)
        })
    }

    /// 已結束的執行：對話失敗的記為失敗 (回傳它們)，其他的記為 `done` 並歸零失敗次數
    pub fn schedules_settle(&self) -> Result<Vec<Schedule>> {
        let mut failed = Vec::new();
        for s in self.schedules_where("kind = 'recurring' AND last_result = 'started'", &[])? {
            let state = match &s.last_chat {
                Some(c) => self.chat(c)?.map(|c| c.state),
                None => None,
            };
            match state {
                Some(st) if st.active() => {}
                Some(State::Failed) => failed.push(s),
                _ => {
                    self.schedules_exec(
                        "UPDATE schedules SET last_result = 'done', fails = 0 WHERE id = ?1 AND last_result = 'started'",
                        &[&s.id],
                    )?;
                }
            }
        }
        Ok(failed)
    }

    /// 開這段對話的定期排程
    pub fn chat_schedule(&self, chat: &str) -> Result<Option<i64>> {
        self.conn
            .query_row("SELECT schedule FROM chats WHERE id = ?1", [chat], |r| r.get(0))
            .optional()
            .map(Option::flatten)
            .map_err(|e| self.db(e))
    }

    /// 這段對話由排程開始 (或接續)：連續自己喚醒的次數重新計算
    pub fn chat_set_schedule(&self, chat: &str, schedule: i64) -> Result<()> {
        self.schedules_exec(
            "UPDATE chats SET schedule = ?2, self_wakes = 0 WHERE id = ?1",
            params![chat, schedule],
        )
        .map(drop)
    }

    /// 執行中的排程對話
    pub fn schedule_runs_active(&self) -> Result<usize> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM chats WHERE schedule IS NOT NULL AND state IN ('running', 'waiting')",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n.max(0) as usize)
            .map_err(|e| self.db(e))
    }

    /// 這個排程開過、可以自動封存的對話：最新的 `keep` 段以外、回合已結束、使用者沒有接著說過話、
    /// 沒有還在執行、排入或等你審查的 Thread、沒有等待中的喚醒、盯的 MR、通知、訊息與核准，也沒有從它開始、還沒結束的流程
    pub fn schedule_old_chats(&self, schedule: i64, keep: usize) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare(
                "WITH RECURSIVE run(id) AS (
                     SELECT id FROM chats WHERE schedule = ?1 AND state IN ('idle', 'review', 'failed') AND user_spoke = 0
                         AND id NOT IN (SELECT id FROM chats WHERE schedule = ?1 ORDER BY created_ms DESC, rowid DESC LIMIT ?2)),
                 tree(root, id, n) AS (
                     SELECT id, id, 0 FROM run
                     UNION ALL SELECT t.root, c.id, t.n + 1 FROM chats c JOIN tree t ON c.parent = t.id WHERE t.n < 8)
                 SELECT id FROM run WHERE NOT EXISTS (
                     SELECT 1 FROM tree t JOIN chats c ON c.id = t.id WHERE t.root = run.id AND (
                         c.state IN ('running', 'waiting')
                         OR (c.parent IS NOT NULL AND c.state = 'review')
                         OR EXISTS (SELECT 1 FROM chat_queue q WHERE q.thread = c.id)
                         OR EXISTS (SELECT 1 FROM chat_wakes w WHERE w.chat = c.id AND w.delivered_ms IS NULL)
                         OR EXISTS (SELECT 1 FROM chat_inbox i WHERE i.chat = c.id)
                         OR EXISTS (SELECT 1 FROM flow_runs f WHERE f.chat = c.id AND f.status NOT IN ('done', 'stopped'))
                         OR EXISTS (SELECT 1 FROM schedules s WHERE s.kind IN ('wake', 'watch') AND s.chat = c.id)
                         OR EXISTS (SELECT 1 FROM approvals a WHERE a.session = c.last_session AND a.status = 'pending')))",
            )
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map(params![schedule, keep as i64], |r| r.get(0))
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    // ------------------------------------------------------------ 稍後喚醒

    /// 設定稍後喚醒：每段對話最多 [`MAX_WAKES`] 個等待中；使用者下次開口前，整棵 Thread 樹合計最多設定 `limit` 次
    /// `limit` 為 0：使用者關掉了
    pub fn wake_set(&self, chat: &str, agent: &str, text: &str, due_ms: i64, limit: u32) -> Result<i64> {
        if limit == 0 {
            return Err(Error::new(
                "the user turned off waking a chat later (web.self_wakes is 0); stop and tell the user where things stand",
            ));
        }
        self.immediate(|| {
            if self.wakes_set(chat)?.len() >= MAX_WAKES {
                return Err(Error::new(format!(
                    "this chat already has {MAX_WAKES} pending wakes; cancel one first"
                )));
            }
            let root = self.chat_root(chat)?;
            if self.schedules_exec(
                "UPDATE chats SET self_wakes = self_wakes + 1 WHERE id = ?1 AND self_wakes < ?2",
                params![root.id, limit],
            )? == 0
            {
                return Err(Error::new(format!(
                    "wakes were set {limit} times since the user last wrote here (web.self_wakes); stop and tell the user \
                     where things stand, the count starts over when they reply"
                )));
            }
            self.schedules_exec(
                "INSERT INTO schedules (kind, agent, chat, title, text, due_ms, state, by_agent, created_ms)
                 VALUES ('wake', ?1, ?2, ?3, ?4, ?5, 'active', 1, ?6)",
                params![agent, chat, super::chats::title_of(text), text, due_ms, time::now_ms()],
            )?;
            Ok(self.conn.last_insert_rowid())
        })
    }

    /// 這段對話等待中的稍後喚醒 (先到期的在前)
    pub fn wakes_set(&self, chat: &str) -> Result<Vec<Schedule>> {
        self.schedules_where("kind = 'wake' AND chat = ?1 ORDER BY due_ms, id", &[&chat])
    }

    /// 有稍後喚醒到期的對話
    pub fn wakes_due_chats(&self, now_ms: i64) -> Result<Vec<String>> {
        let list = self.schedules_where("kind = 'wake' AND due_ms <= ?1 ORDER BY due_ms, id", &[&now_ms])?;
        Ok(list.into_iter().filter_map(|s| s.chat).collect())
    }

    /// 立即喚醒
    pub fn wake_now(&self, id: i64) -> Result<bool> {
        Ok(self.schedules_exec(
            "UPDATE schedules SET due_ms = ?2 WHERE id = ?1 AND kind = 'wake'",
            params![id, time::now_ms()],
        )? > 0)
    }

    /// 送達：刪除。`count` 時算一次喚醒回合 (每小時的上限)；同時送達的 Thread 通知已經算過時不再算
    pub fn wakes_done(&self, chat: &str, ids: &[i64], count: bool) -> Result<()> {
        self.immediate(|| {
            for id in ids {
                self.schedule_remove(*id)?;
            }
            if count {
                let now = time::now_ms();
                self.schedules_exec(
                    "INSERT INTO chat_wakes (chat, text, created_ms, delivered_ms) VALUES (?1, 'self', ?2, ?2)",
                    params![chat, now],
                )?;
            }
            Ok(())
        })
    }

    /// 開始不了：`retry_ms` 之後再試；第 [`MAX_FAILS`] 次時放棄並刪除，回傳放棄的
    pub fn wakes_failed(&self, list: &[Schedule], why: &str, retry_ms: i64) -> Result<Vec<Schedule>> {
        let mut gone = Vec::new();
        for s in list {
            if s.fails + 1 >= MAX_FAILS {
                self.schedule_remove(s.id)?;
                gone.push(s.clone());
            } else {
                self.schedules_exec(
                    "UPDATE schedules SET fails = fails + 1, due_ms = ?2, note = ?3 WHERE id = ?1",
                    params![s.id, time::now_ms() + retry_ms, why],
                )?;
            }
        }
        Ok(gone)
    }

    /// 對話已封存或刪除：丟棄它的稍後喚醒與盯的 MR (先讀再寫：平常每秒只讀，不佔寫入鎖)
    pub fn wakes_sweep(&self) -> Result<()> {
        let gone = "kind IN ('wake', 'watch') AND NOT EXISTS (SELECT 1 FROM chats c WHERE c.id = schedules.chat AND c.state != 'closed')";
        for s in self.schedules_where(gone, &[])? {
            self.schedule_remove(s.id)?;
        }
        Ok(())
    }

    // ------------------------------------------------------------ 盯 MR

    /// 盯 MR：每段對話最多 [`MAX_WATCHES`] 個，全部最多 [`MAX_ALL_WATCHES`] 個。
    /// `due_ms` 記從何時起結束的 pipeline 要喚醒：等使用者啟用期間結束的不會漏掉
    pub fn watch_new(
        &self,
        chat: &str,
        agent: &str,
        on: &WatchOn,
        pipelines: Pipelines,
        note: &str,
        state: &str,
    ) -> Result<i64> {
        let on = text(&Watched {
            on: on.clone(),
            pipelines,
        })?;
        self.immediate(|| {
            let all = self.schedules_where("kind = 'watch'", &[])?;
            if all.iter().filter(|s| s.chat.as_deref() == Some(chat)).count() >= MAX_WATCHES {
                return Err(Error::new(format!(
                    "this chat already has {MAX_WATCHES} watches; cancel one first"
                )));
            }
            if all.len() >= MAX_ALL_WATCHES {
                return Err(Error::new(format!(
                    "there are already {MAX_ALL_WATCHES} watches; remove some first"
                )));
            }
            self.schedules_exec(
                "INSERT INTO schedules (kind, agent, chat, title, text, watch, state, by_agent, created_ms, due_ms)
                 VALUES ('watch', ?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?7)",
                params![
                    agent,
                    chat,
                    super::chats::title_of(note),
                    note,
                    on,
                    state,
                    time::now_ms()
                ],
            )?;
            Ok(self.conn.last_insert_rowid())
        })
    }

    /// 啟用盯 MR：從現在的狀態重新算起 (暫停期間的變動不喚醒；第一次啟用時，等待期間結束的 pipeline 除外)
    pub fn watch_resume(&self, id: i64) -> Result<bool> {
        Ok(self.schedules_exec(
            "UPDATE schedules SET due_ms = CASE WHEN state = 'proposed' THEN due_ms ELSE ?2 END,
                 state = 'active', seen = NULL, news = NULL, note = NULL
             WHERE id = ?1 AND kind = 'watch' AND state != 'active'",
            params![id, time::now_ms()],
        )? > 0)
    }

    /// 啟用中的盯 MR
    pub fn watches_active(&self) -> Result<Vec<Schedule>> {
        self.schedules_where("kind = 'watch' AND state = 'active' ORDER BY id", &[])
    }

    /// 這段對話有變動還沒送達的盯 MR
    pub fn watches_due(&self, chat: &str) -> Result<Vec<Schedule>> {
        self.schedules_where(
            "kind = 'watch' AND state = 'active' AND news IS NOT NULL AND chat = ?1 ORDER BY id",
            &[&chat],
        )
    }

    /// 有變動還沒送達的對話
    pub fn watch_chats(&self) -> Result<Vec<String>> {
        let list = self.schedules_where("kind = 'watch' AND state = 'active' AND news IS NOT NULL", &[])?;
        Ok(list.into_iter().filter_map(|s| s.chat).collect())
    }

    /// 查詢的結果：`seen` 換成新的狀態，`news` 併進還沒送達的。查詢期間暫停、刪除或重新啟用的不改 (回傳 `false`)
    pub fn watch_polled(&self, s: &Schedule, seen: &Seen, news: &News) -> Result<bool> {
        self.immediate(|| {
            let Some(now) = self.schedule(s.id)?.filter(|n| n.active() && n.seen == s.seen) else {
                return Ok(false);
            };
            let mut all = now.news;
            merge(&mut all, news);
            // 還沒送達的 pipeline 結果：重跑或有新的 pipeline 後已經過時
            for (k, n) in &mut all {
                n.pipeline = n.pipeline.filter(|(r, _)| seen.get(k).and_then(|s| s.run) == Some(*r));
            }
            all.retain(|_, n| !n.is_empty());
            let all = if all.is_empty() { None } else { Some(text(&all)?) };
            self.schedules_exec(
                "UPDATE schedules SET seen = ?2, news = ?3 WHERE id = ?1",
                params![s.id, text(seen)?, all],
            )
            .map(|n| n > 0)
        })
    }

    /// 顯示給使用者的說明 (例如到達每日上限)；沒變時不寫
    pub fn watch_note(&self, id: i64, note: Option<&str>) -> Result<()> {
        self.schedules_exec(
            "UPDATE schedules SET note = ?2 WHERE id = ?1 AND kind = 'watch' AND note IS NOT ?2",
            params![id, note],
        )
        .map(drop)
    }

    /// 變動已在喚醒回合送達：清除送出的 (之後又有新的變動時保留，下次一起送)。
    /// `counted`：同一個回合已經計入每小時的上限，用同一個時間，不重複計算
    pub fn watches_sent(&self, chat: &str, sent: &[Schedule], counted: bool) -> Result<()> {
        self.immediate(|| {
            let now = time::now_ms();
            for s in sent {
                self.schedules_exec(
                    "UPDATE schedules SET news = CASE WHEN news = ?2 THEN NULL ELSE news END, last_ms = ?3, note = NULL WHERE id = ?1",
                    params![s.id, text(&s.news)?, now],
                )?;
            }
            self.schedules_exec(
                "INSERT INTO chat_wakes (chat, text, created_ms, delivered_ms) VALUES (?1, 'watch', ?2,
                     CASE WHEN ?3 THEN COALESCE((SELECT MAX(delivered_ms) FROM chat_wakes WHERE chat = ?1), ?2) ELSE ?2 END)",
                params![chat, now, counted],
            )
            .map(drop)
        })
    }

    /// 最近 24 小時因為 MR 變動而開的回合數
    pub fn watch_wakes_last_day(&self, chat: &str, now_ms: i64) -> Result<usize> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM chat_wakes WHERE chat = ?1 AND text = 'watch' AND created_ms > ?2 AND delivered_ms IS NOT NULL",
                params![chat, now_ms - time::DAY_MS],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n.max(0) as usize)
            .map_err(|e| self.db(e))
    }

    /// 記下 uran 自己推上的 commit
    pub fn pushed_head(&self, project_id: u64, sha: &str) -> Result<()> {
        let now = time::now_ms();
        self.schedules_exec("DELETE FROM pushed_heads WHERE ms < ?1", &[&(now - PUSHED_KEEP_MS)])?;
        self.schedules_exec(
            "INSERT OR REPLACE INTO pushed_heads (project_id, sha, ms) VALUES (?1, ?2, ?3)",
            params![project_id as i64, sha, now],
        )?;
        // push 還沒回覆前輪詢已看到這個 commit：從還沒送達的變動拿掉
        self.immediate(|| {
            for s in self.schedules_where("kind = 'watch' AND news IS NOT NULL", &[])? {
                let mut news = s.news.clone();
                for (k, n) in &mut news {
                    if k.starts_with(&format!("{project_id}:")) && n.sha.as_deref() == Some(sha) {
                        n.sha = None;
                    }
                }
                news.retain(|_, n| !n.is_empty());
                if news != s.news {
                    let left = if news.is_empty() { None } else { Some(text(&news)?) };
                    self.schedules_exec("UPDATE schedules SET news = ?2 WHERE id = ?1", params![s.id, left])?;
                }
            }
            Ok(())
        })
    }

    pub fn is_pushed_head(&self, project_id: u64, sha: &str) -> Result<bool> {
        self.conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM pushed_heads WHERE project_id = ?1 AND sha = ?2)",
                params![project_id as i64, sha],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))
    }

    /// 使用者在這棵 Thread 樹說話了：連續自己喚醒的次數與盯的 pipeline 連續失敗的次數歸零，排程開的對話之後不自動封存
    pub fn user_spoke(&self, chat: &str) -> Result<()> {
        let root = self.chat_root(chat)?;
        self.schedules_exec(
            "UPDATE chats SET self_wakes = 0, user_spoke = 1 WHERE id = ?1",
            &[&root.id],
        )?;
        for s in self.schedules_where("kind = 'watch' AND seen IS NOT NULL AND chat = ?1", &[&root.id])? {
            let mut seen = s.seen.unwrap_or_default();
            if seen.values().all(|m| m.fails == 0) {
                continue;
            }
            seen.values_mut().for_each(|m| m.fails = 0);
            self.schedules_exec(
                "UPDATE schedules SET seen = ?2 WHERE id = ?1",
                params![s.id, text(&seen)?],
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::chats::Transition;

    const A: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";

    fn uuid(n: u32) -> String {
        format!("{n:08x}-d9cb-469f-a165-70867728950e")
    }

    fn store() -> (tempfile::TempDir, Store) {
        let tmp = tempfile::tempdir().unwrap();
        let s = Store::open_at(&tmp.path().join("tasks.db"), None).unwrap();
        (tmp, s)
    }

    fn add(s: &Store, agent: &str, next: i64, by_agent: bool) -> Result<i64> {
        let cron = Cron::parse("0 9 * * *").unwrap();
        let r = Recurring {
            agent,
            title: "t",
            text: "x",
            cron: &cron,
            same_chat: false,
            catch_up: true,
        };
        s.schedule_add(&r, next, "active", by_agent)
    }

    #[test]
    fn recurring_limits() {
        let (_t, s) = store();
        for _ in 0..MAX_BY_AGENT {
            add(&s, "main", 0, true).unwrap();
        }
        assert!(add(&s, "main", 0, true).unwrap_err().0.contains("already created 5"));
        // 其他 Agent 與使用者不受這個上限影響；總數 30
        add(&s, "dev", 0, true).unwrap();
        for _ in 0..MAX_RECURRING - MAX_BY_AGENT - 1 {
            add(&s, "main", 0, false).unwrap();
        }
        assert!(add(&s, "main", 0, false).unwrap_err().0.contains("already 30"));
        assert_eq!(s.schedules().unwrap().len(), 30);
    }

    /// 同一次只取走一次；期間被修改、暫停的不執行
    #[test]
    fn claims_are_exclusive() {
        let (_t, s) = store();
        let id = add(&s, "main", 540, false).unwrap();
        assert!(s.schedules_due(Some(539)).unwrap().is_empty());
        assert!(
            s.schedules_due(None).unwrap().is_empty(),
            "no time zone: nothing is due"
        );
        let due = s.schedules_due(Some(540)).unwrap().remove(0);
        assert!(s.schedule_claim(&due, Some(1980)).unwrap());
        assert!(!s.schedule_claim(&due, Some(1980)).unwrap());
        assert!(s.schedules_due(Some(1979)).unwrap().is_empty());
        let due = s.schedules_due(Some(1980)).unwrap().remove(0);
        s.schedule_pause(id, None).unwrap();
        assert!(!s.schedule_claim(&due, Some(3420)).unwrap(), "paused meanwhile");
        assert!(s.schedules_due(Some(9999)).unwrap().is_empty());
        // 暫停中仍可立即執行 (不看時間)
        assert!(s.schedule_run_now(id).unwrap());
        assert_eq!(s.schedules_due(None).unwrap().len(), 1);
    }

    #[test]
    fn clock_jumps_are_fixed_but_dst_is_not() {
        let (_t, s) = store();
        // 每天 09:00。現在第 10 天 08:30 → 應為第 10 天 09:00 = 14940
        let day = 1440;
        let id = add(&s, "main", 400 * day + 540, false).unwrap();
        s.schedules_fix_clock(10 * day + 510).unwrap();
        assert_eq!(s.schedule(id).unwrap().unwrap().next_wall, Some(14_940));
        // 09:00 執行過、下一次是明天；時鐘因夏令時間結束回到 08:10：不重跑今天的
        let id = add(&s, "main", 11 * day + 540, false).unwrap();
        s.schedules_fix_clock(10 * day + 490).unwrap();
        assert_eq!(s.schedule(id).unwrap().unwrap().next_wall, Some(11 * day + 540));
    }

    #[test]
    fn three_failures_in_a_row_pause() {
        let (_t, s) = store();
        let id = add(&s, "main", 0, false).unwrap();
        s.chat_create(A, "main", "default", "web", None, "x").unwrap();
        let run = |fail: bool| {
            s.chat_transition(A, Transition::StartTurn).unwrap();
            s.schedule_started(id, A).unwrap();
            assert!(s.schedules_settle().unwrap().is_empty(), "still running");
            let t = if fail {
                Transition::TurnFailed
            } else {
                Transition::TurnDone
            };
            s.chat_transition(A, t).unwrap();
            let bad = s.schedules_settle().unwrap();
            assert_eq!(bad.len(), usize::from(fail));
            fail && s.schedule_failed(id, "why").unwrap()
        };
        assert!(!run(true) && !run(true));
        assert!(!run(false), "a success starts the count over");
        assert!(!run(true) && !run(true));
        assert!(run(true));
        let x = s.schedule(id).unwrap().unwrap();
        assert_eq!((x.state.as_str(), x.note.as_deref()), ("paused", Some("why")));
        s.schedule_resume(id, 5).unwrap();
        let x = s.schedule(id).unwrap().unwrap();
        assert_eq!((x.active(), x.fails, x.next_wall, x.note), (true, 0, Some(5), None));
    }

    /// 上限以整棵樹計，使用者說話後歸零
    #[test]
    fn self_wakes_are_counted_per_tree() {
        let (_t, s) = store();
        s.chat_create(A, "main", "default", "web", None, "x").unwrap();
        let t = uuid(2);
        s.thread_create(&t, "main", "default", A, "t", 0).unwrap();
        let set = |c: &str| s.wake_set(c, "main", "check", 0, 3);
        let first = set(A).unwrap();
        set(&t).unwrap();
        // 取消不退回次數
        s.schedule_remove(first).unwrap();
        set(A).unwrap();
        for c in [A, &t] {
            assert!(set(c).unwrap_err().0.contains("web.self_wakes"), "{c}");
        }
        s.user_spoke(&t).unwrap();
        set(A).unwrap();
        // 0：使用者關掉了；已經約好的留著
        let n = s.wakes_set(A).unwrap().len();
        let e = s.wake_set(A, "main", "check", 0, 0).unwrap_err();
        assert!(e.0.contains("turned off"), "{}", e.0);
        assert_eq!(s.wakes_set(A).unwrap().len(), n);
        // 每段對話等待中的上限
        for _ in 0..3 {
            s.wake_set(A, "main", "check", 0, 1000).unwrap();
        }
        assert!(
            s.wake_set(A, "main", "check", 0, 1000)
                .unwrap_err()
                .0
                .contains("pending")
        );
        // 封存後丟棄
        s.chat_transition(A, Transition::Close).unwrap();
        s.wakes_sweep().unwrap();
        assert!(s.wakes_set(A).unwrap().is_empty());
        assert_eq!(s.wakes_set(&t).unwrap().len(), 1);
    }

    #[test]
    fn wakes_retry_then_give_up() {
        let (_t, s) = store();
        s.chat_create(A, "main", "default", "web", None, "x").unwrap();
        s.wake_set(A, "main", "check", 0, 9).unwrap();
        for _ in 0..2 {
            let w = s.wakes_set(A).unwrap();
            assert!(s.wakes_failed(&w, "locked", 1000).unwrap().is_empty());
        }
        let w = s.wakes_set(A).unwrap();
        assert!(w[0].due_ms.unwrap() > time::now_ms() - 5000);
        assert_eq!(s.wakes_failed(&w, "locked", 1000).unwrap().len(), 1);
        assert!(s.wakes_set(A).unwrap().is_empty());
    }

    /// 最新的 3 段、說過話的、還有事的不封存
    #[test]
    fn old_run_chats() {
        let (_t, s) = store();
        for n in 1..=9 {
            s.chat_create(&uuid(n), "main", "default", "web", None, "x").unwrap();
            s.chat_set_schedule(&uuid(n), 7).unwrap();
        }
        s.user_spoke(&uuid(1)).unwrap();
        s.wake_set(&uuid(2), "main", "check", 0, 9).unwrap();
        s.chat_transition(&uuid(3), Transition::StartTurn).unwrap();
        let t = uuid(100);
        s.thread_create(&t, "main", "default", &uuid(4), "t", 0).unwrap();
        s.chat_transition(&t, Transition::StartTurn).unwrap();
        // 從對話開始的流程還沒結束：留著等結果
        for status in ["running", "waiting", "limit", "failed", "stuck"] {
            s.schedules_exec(
                "INSERT INTO flow_runs (flow, name, text, status, state, created_ms, updated_ms, chat) VALUES (1, 'f', 't', ?1, '{}', 0, 0, ?2)",
                &[&status, &uuid(5)],
            )
            .unwrap();
            assert_eq!(s.schedule_old_chats(7, 3).unwrap(), [uuid(6)], "{status}");
            s.schedules_exec("UPDATE flow_runs SET status = 'done' WHERE status = ?1", &[&status])
                .unwrap();
        }
        let mut old = s.schedule_old_chats(7, 3).unwrap();
        old.sort();
        assert_eq!(old, [uuid(5), uuid(6)]);
        // Thread 等你審查的留著；取消封存的之後也不再自動封存
        let t = uuid(101);
        s.thread_create(&t, "main", "default", &uuid(5), "t", 0).unwrap();
        s.chat_transition(&t, Transition::StartTurn).unwrap();
        s.chat_transition(&t, Transition::TurnReview).unwrap();
        assert_eq!(s.schedule_old_chats(7, 3).unwrap(), [uuid(6)]);
        s.chat_transition(&uuid(6), Transition::Close).unwrap();
        s.chat_reopen(&Default::default(), &uuid(6)).unwrap();
        assert!(s.schedule_old_chats(7, 3).unwrap().is_empty());
        assert!(s.schedule_old_chats(8, 3).unwrap().is_empty());
        assert_eq!(s.schedule_runs_active().unwrap(), 1);
    }

    #[test]
    fn agents_renamed_or_removed() {
        let (_t, s) = store();
        let id = add(&s, "main", 0, false).unwrap();
        s.rename_agent("main", "lead", "web:u").unwrap();
        assert_eq!(s.schedule(id).unwrap().unwrap().agent, "lead");
        // 停下啟用中的；等你啟用的不能變成已暫停 (否則可以立即執行，也不再先列出內容)
        let cron = Cron::parse("0 9 * * *").unwrap();
        let r = Recurring {
            agent: "lead",
            title: "t",
            text: "x",
            cron: &cron,
            same_chat: false,
            catch_up: true,
        };
        let proposed = s.schedule_add(&r, 0, "proposed", true).unwrap();
        s.schedules_pause_agent("lead", "its agent was deleted").unwrap();
        assert!(s.schedules_due(Some(i64::MAX)).unwrap().is_empty());
        assert_eq!(s.schedule(id).unwrap().unwrap().state, "paused");
        assert_eq!(s.schedule(proposed).unwrap().unwrap().state, "proposed");
        assert!(!s.schedule_run_now(proposed).unwrap());
    }
}
