//! Task List：`~/.uran/state/tasks.db` (SQLite、WAL、0600)。core daemon 與 `uran task` 共用。
//!
//! 狀態轉換只有這幾種，都以單一 `UPDATE … WHERE` 完成 (同時兩個 agent claim 只有一個成功)：
//!
//! | 轉換 | 誰 |
//! |---|---|
//! | (新增) → queued | 使用者 (`uran task add`)、GitLab (oberon 輪詢到的 MR review、Issue；以 `dedup_key` 去重) |
//! | queued → claimed | agent (`claim_task`) |
//! | claimed → done、failed | claim 它的 agent (`complete_task`) |
//! | queued、claimed → cancelled | 使用者 (`uran task cancel`) |
//!
//! 每次轉換寫一筆 `events` 與主機稽核 (`state/audit/`)。
//!
//! v0 沒有 ACL：agent 名稱來自 MCP 請求的 `X-Uran-Agent` header，沒有認證，agent 可以冒用其他名稱。
//! 「只有 claim 它的 agent 能完成」防的是誤操作，不是惡意的 agent。
//!
//! 外部來源 (GitLab) 的任務：建立者不在 `trusted_users` 時標示 `untrusted`；`ext` 記錄對應的 MR 或 Issue
//! (GitLab 操作只用 `ext` 的數字欄位，不用標題或內文)。
//!
//! `approvals`：需要使用者核准的 agent 操作 (改 CI 設定的 push、approve)。agent 請求 → `pending`，
//! 使用者 `uran approval approve|deny` → `approved`／`denied`，agent 以同樣的內容重試時 → `used` (只能用一次)；
//! 24 小時未處理或未使用 → `expired`。核准綁定請求內容的 hash：內容不同即不適用。

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::json;

use crate::audit::Audit;
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::time;

pub const FILE: &str = "state/tasks.db";
/// 核准的有效期 (未處理、或核准後未使用)
pub const APPROVAL_TTL_MS: i64 = 24 * 3600 * 1000;
pub const MAX_TITLE: usize = 200;
/// 核准摘要的上限 (字元數)；超過的部分截掉，重要的內容要放在前面
pub const MAX_SUMMARY: usize = 2000;
pub const MAX_BODY: usize = 64 * 1024;
pub const MAX_RESULT: usize = 64 * 1024;
/// 以 `notice <state>` 事件排隊、送到 GitLab 的狀態 (大 MR 的確認結果、使用者取消)
pub const NOTICE_STATES: [&str; 4] = ["queued", "declined", "expired", "cancelled"];
/// `list_tasks` 一次最多回傳的筆數
pub const LIST_LIMIT: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Queued,
    Claimed,
    Done,
    Failed,
    Cancelled,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Queued => "queued",
            Status::Claimed => "claimed",
            Status::Done => "done",
            Status::Failed => "failed",
            Status::Cancelled => "cancelled",
        }
    }

    fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "queued" => Status::Queued,
            "claimed" => Status::Claimed,
            "done" => Status::Done,
            "failed" => Status::Failed,
            "cancelled" => Status::Cancelled,
            other => return Err(Error::new(format!("tasks.db: unknown status {other:?}"))),
        })
    }
}

/// 外部來源 (GitLab) 的 MR 或 Issue
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct External {
    /// `mr`、`issue` 或 `repo` (agent 以 `clone` 建立，只能 push 與開 MR)
    pub kind: String,
    pub project_id: u64,
    pub iid: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_id: Option<u64>,
    pub author: String,
    pub web_url: String,
    /// `group/project` (oberon 回報)
    #[serde(default)]
    pub path: String,
    /// MR 或 Issue 的建立者
    #[serde(default)]
    pub creator: String,
}

/// 需要使用者核准的操作
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Approval {
    pub id: i64,
    pub task_id: i64,
    pub agent: String,
    pub action: String,
    /// 給使用者看的摘要 (已清除控制字元)
    pub summary: String,
    /// 核准綁定的內部資料 (例如 commit)：重送時由 core 讀回，不由 agent 提供
    pub detail: String,
    pub status: String,
    pub created: String,
    pub expires: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Task {
    pub id: i64,
    pub title: String,
    pub body: String,
    pub source: String,
    pub status: Status,
    pub claimed_by: Option<String>,
    pub created: String,
    pub updated: String,
    pub result: Option<String>,
    /// 標題與內文來自外部 (不可信)
    pub untrusted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ext: Option<External>,
    /// 等待使用者確認 (agent 看不到、不能 claim)
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub held: bool,
}

/// 資料庫的一列 (狀態仍是字串)
struct RawRow {
    id: i64,
    title: String,
    body: String,
    source: String,
    status: String,
    claimed_by: Option<String>,
    created_ms: i64,
    updated_ms: i64,
    result: Option<String>,
    untrusted: bool,
    ext: Option<String>,
    held: bool,
}

pub struct Store {
    conn: Connection,
    audit: Option<Audit>,
}

/// 預先以 0600 建立 (SQLite 依 umask 建檔)；已存在時檢查擁有者、權限、非 symlink。
fn prepare_file(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => create_private(path),
        Err(e) => Err(Error::io(path.display(), e)),
        Ok(_) => home::check_private(path, false),
    }
}

/// 切換為 WAL。多個程序同時第一次開啟時，切換 journal mode 可能立即回 `SQLITE_BUSY`
/// (不經 busy handler)：在 [`WAL_RETRY`] 內重試，仍失敗才回報錯誤。
const WAL_RETRY: std::time::Duration = std::time::Duration::from_secs(5);

fn set_wal(conn: &Connection) -> rusqlite::Result<()> {
    let start = std::time::Instant::now();
    loop {
        match conn.pragma_update(None, "journal_mode", "WAL") {
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::DatabaseBusy && start.elapsed() < WAL_RETRY =>
            {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            other => return other,
        }
    }
}

/// 以 0600 建立新檔 (不跟隨 symlink)。另一個程序 (daemon、`uran task`) 在檢查後搶先建立時，
/// 改為檢查已存在的檔案：擁有者、權限、非 symlink (在競態期間放入的 symlink 一樣拒絕)。
fn create_private(path: &Path) -> Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    match opts.open(path) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => home::check_private(path, false),
        Err(e) => Err(Error::io(path.display(), e)),
    }
}

/// slot 編號上限 (同一個 agent、同一個專案)
const MAX_SLOT: i64 = 999_999;
const SLOT_COLUMNS: &str = "id, agent, project_id, path, n, task_id, lease, head, repo";

/// clone 的 slot：agent 資料夾內的 `gitlab/<path>/<n>`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub id: i64,
    pub agent: String,
    pub project_id: u64,
    /// 建立時的專案路徑 (專案改名後沿用舊的資料夾)
    pub path: String,
    pub n: i64,
    pub task_id: Option<i64>,
    /// 權杖 (閒置時為 None)
    pub lease: Option<String>,
    pub head: Option<String>,
    /// 登記的資料夾 (`link_repo`)：agent 資料夾內的 repo 路徑
    pub linked: Option<String>,
}

impl Slot {
    fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get(0)?,
            agent: r.get(1)?,
            project_id: r.get::<_, i64>(2)? as u64,
            path: r.get(3)?,
            n: r.get(4)?,
            task_id: r.get(5)?,
            lease: r.get(6)?,
            head: r.get(7)?,
            linked: r.get(8)?,
        })
    }

    /// agent 資料夾內的 slot 資料夾
    pub fn dir(&self) -> String {
        format!("gitlab/{}/{}", self.path, self.n)
    }

    pub fn repo_rel(&self) -> String {
        match &self.linked {
            Some(repo) => repo.clone(),
            None => format!("{}/repo", self.dir()),
        }
    }
}

fn random_hex(n: usize) -> Result<String> {
    use std::io::Read;
    let mut buf = vec![0u8; n];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .map_err(|e| Error::io("/dev/urandom", e))?;
    Ok(crate::assets::hex(&buf))
}

impl Store {
    /// 資料目錄的 Task List。
    /// 主機稽核開不了時拒絕 (每次狀態轉換都必須留下稽核，fail closed)。
    pub fn open(home: &Home) -> Result<Self> {
        let audit = Audit::open_host(&home.root)?;
        Self::open_at(&home.path(FILE), Some(audit))
    }

    pub fn open_at(path: &Path, audit: Option<Audit>) -> Result<Self> {
        prepare_file(path)?;
        let ctx = |e: rusqlite::Error| Error::new(format!("{}: {e}", path.display()));
        let conn = Connection::open(path).map_err(ctx)?;
        conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(ctx)?;
        set_wal(&conn).map_err(ctx)?;
        crate::migrations::tasks::run(&conn)?;
        Ok(Self { conn, audit })
    }

    fn db(&self, e: rusqlite::Error) -> Error {
        Error::new(format!("tasks.db: {e}"))
    }

    pub fn event(&self, id: i64, actor: &str, event: &str) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO events (task_id, ts_ms, actor, event) VALUES (?1, ?2, ?3, ?4)",
                params![id, time::now_ms(), actor, event],
            )
            .map_err(|e| self.db(e))?;
        if let Some(a) = &self.audit {
            a.record("task", json!({"task_id": id, "actor": actor, "op": event}));
        }
        Ok(())
    }

    /// 使用者新增任務 (`source` 例如 `user`)。
    pub fn add(&self, title: &str, body: &str, source: &str) -> Result<i64> {
        let title = title.trim();
        if title.is_empty() || title.chars().count() > MAX_TITLE {
            return Err(Error::new(format!("title must be 1..={MAX_TITLE} characters")));
        }
        if body.len() > MAX_BODY {
            return Err(Error::new(format!("body is larger than {MAX_BODY} bytes")));
        }
        let now = time::now_ms();
        self.conn
            .execute(
                "INSERT INTO tasks (title, body, source, status, created_ms, updated_ms) VALUES (?1, ?2, ?3, 'queued', ?4, ?4)",
                params![title, body, source, now],
            )
            .map_err(|e| self.db(e))?;
        let id = self.conn.last_insert_rowid();
        self.event(id, source, "add")?;
        Ok(id)
    }

    /// 外部來源的任務。`dedup_key` 已存在時不新增，回傳既有的 id 與 `false`。
    pub fn add_external(
        &self,
        title: &str,
        body: &str,
        source: &str,
        dedup_key: &str,
        ext: &External,
        untrusted: bool,
    ) -> Result<(i64, bool)> {
        let title = title.trim();
        if title.is_empty() || title.chars().count() > MAX_TITLE || body.len() > MAX_BODY || dedup_key.is_empty() {
            return Err(Error::new("invalid external task"));
        }
        let ext_json = serde_json::to_string(ext).map_err(|e| Error::new(e.to_string()))?;
        let now = time::now_ms();
        let n = self
            .conn
            .execute(
                "INSERT OR IGNORE INTO tasks (title, body, source, status, created_ms, updated_ms, untrusted, dedup_key, ext)
                 VALUES (?1, ?2, ?3, 'queued', ?4, ?4, ?7, ?5, ?6)",
                params![title, body, source, now, dedup_key, ext_json, untrusted],
            )
            .map_err(|e| self.db(e))?;
        let id: i64 = self
            .conn
            .query_row("SELECT id FROM tasks WHERE dedup_key = ?1", [dedup_key], |r| r.get(0))
            .map_err(|e| self.db(e))?;
        if n == 1 {
            self.event(id, source, "add")?;
        }
        Ok((id, n == 1))
    }

    /// agent 自己建立並直接 claim 的外部任務 (`clone`)：不經過 queued，其他 agent 無法先 claim。
    pub fn add_claimed_external(&self, title: &str, dedup_key: &str, ext: &External, agent: &str) -> Result<i64> {
        let title = title.trim();
        if title.is_empty() || title.chars().count() > MAX_TITLE || dedup_key.is_empty() {
            return Err(Error::new("invalid external task"));
        }
        let ext_json = serde_json::to_string(ext).map_err(|e| Error::new(e.to_string()))?;
        let now = time::now_ms();
        self.conn
            .execute(
                "INSERT INTO tasks (title, body, source, status, claimed_by, created_ms, updated_ms, untrusted, dedup_key, ext)
                 VALUES (?1, '', 'agent', 'claimed', ?2, ?3, ?3, 0, ?4, ?5)",
                params![title, agent, now, dedup_key, ext_json],
            )
            .map_err(|e| self.db(e))?;
        let id = self.conn.last_insert_rowid();
        self.event(id, agent, "add")?;
        self.event(id, agent, "claim")?;
        Ok(id)
    }

    fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawRow> {
        Ok(RawRow {
            id: r.get(0)?,
            title: r.get(1)?,
            body: r.get(2)?,
            source: r.get(3)?,
            status: r.get(4)?,
            claimed_by: r.get(5)?,
            created_ms: r.get(6)?,
            updated_ms: r.get(7)?,
            result: r.get(8)?,
            untrusted: r.get(9)?,
            ext: r.get(10)?,
            held: r.get(11)?,
        })
    }

    fn query(&self, sql: &str, args: &[&dyn rusqlite::ToSql]) -> Result<Vec<Task>> {
        let mut stmt = self.conn.prepare(sql).map_err(|e| self.db(e))?;
        let rows = stmt.query_map(args, Self::row).map_err(|e| self.db(e))?;
        let mut out = Vec::new();
        for r in rows {
            let r = r.map_err(|e| self.db(e))?;
            out.push(Task {
                id: r.id,
                title: r.title,
                body: r.body,
                source: r.source,
                status: Status::parse(&r.status)?,
                claimed_by: r.claimed_by,
                created: time::rfc3339(r.created_ms),
                updated: time::rfc3339(r.updated_ms),
                result: r.result,
                untrusted: r.untrusted,
                held: r.held,
                ext: match r.ext {
                    None => None,
                    Some(j) => Some(serde_json::from_str(&j).map_err(|e| Error::new(format!("tasks.db: ext: {e}")))?),
                },
            });
        }
        Ok(out)
    }

    const COLUMNS: &'static str =
        "id, title, body, source, status, claimed_by, created_ms, updated_ms, result, untrusted, ext, held";

    /// 使用者看的清單：預設只有未結束的任務。
    pub fn list(&self, all: bool) -> Result<Vec<Task>> {
        let filter = if all {
            ""
        } else {
            "WHERE status IN ('queued','claimed')"
        };
        self.query(
            &format!("SELECT {} FROM tasks {filter} ORDER BY id", Self::COLUMNS),
            &[],
        )
    }

    /// agent 看的清單：等待中的任務與自己 claim 的任務 (最多 [`LIST_LIMIT`] 筆)。
    pub fn list_for(&self, agent: &str) -> Result<Vec<Task>> {
        self.query(
            &format!(
                "SELECT {} FROM tasks WHERE (status = 'queued' AND held = 0) OR (status = 'claimed' AND claimed_by = ?1) ORDER BY id LIMIT {LIST_LIMIT}",
                Self::COLUMNS
            ),
            &[&agent],
        )
    }

    pub fn get(&self, id: i64) -> Result<Option<Task>> {
        Ok(self
            .query(&format!("SELECT {} FROM tasks WHERE id = ?1", Self::COLUMNS), &[&id])?
            .into_iter()
            .next())
    }

    fn status_of(&self, id: i64) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT status FROM tasks WHERE id = ?1", [id], |r| r.get(0))
            .optional()
            .map_err(|e| self.db(e))
    }

    /// queued → claimed (原子操作：同時兩個 agent claim 只有一個成功)。
    pub fn claim(&self, id: i64, agent: &str) -> Result<Task> {
        let n = self
            .conn
            .execute(
                "UPDATE tasks SET status = 'claimed', claimed_by = ?2, updated_ms = ?3 WHERE id = ?1 AND status = 'queued' AND held = 0",
                params![id, agent, time::now_ms()],
            )
            .map_err(|e| self.db(e))?;
        if n != 1 {
            if self.get(id)?.is_some_and(|t| t.held) {
                return Err(Error::new(format!("task {id} is waiting for the user's approval")));
            }
            return Err(match self.status_of(id)? {
                None => Error::new(format!("task {id} does not exist")),
                Some(s) => Error::new(format!("task {id} is {s}, not queued")),
            });
        }
        self.event(id, agent, "claim")?;
        self.get(id)?
            .ok_or_else(|| Error::new(format!("task {id} does not exist")))
    }

    /// claimed → done / failed：只有 claim 它的 agent 可以完成。
    pub fn complete(&self, id: i64, agent: &str, status: Status, result: &str) -> Result<()> {
        if !matches!(status, Status::Done | Status::Failed) {
            return Err(Error::new("status must be done or failed"));
        }
        if result.len() > MAX_RESULT {
            return Err(Error::new(format!("result is larger than {MAX_RESULT} bytes")));
        }
        let n = self
            .conn
            .execute(
                "UPDATE tasks SET status = ?3, result = ?4, updated_ms = ?5 WHERE id = ?1 AND status = 'claimed' AND claimed_by = ?2",
                params![id, agent, status.as_str(), result, time::now_ms()],
            )
            .map_err(|e| self.db(e))?;
        if n != 1 {
            return Err(Error::new(format!("task {id} is not claimed by {agent}")));
        }
        self.release_task(id)?;
        self.event(id, agent, status.as_str())
    }

    /// 使用者取消 (queued 或 claimed)。
    pub fn cancel(&self, id: i64) -> Result<()> {
        let n = self
            .conn
            .execute(
                "UPDATE tasks SET status = 'cancelled', updated_ms = ?2 WHERE id = ?1 AND status IN ('queued','claimed')",
                params![id, time::now_ms()],
            )
            .map_err(|e| self.db(e))?;
        if n != 1 {
            return Err(match self.status_of(id)? {
                None => Error::new(format!("task {id} does not exist")),
                Some(s) => Error::new(format!("task {id} is already {s}")),
            });
        }
        self.release_task(id)?;
        self.event(id, "user", "cancel")
    }

    pub fn path(home: &Home) -> PathBuf {
        home.path(FILE)
    }

    /// 保留 (等待使用者確認) 或放行。
    pub fn set_held(&self, id: i64, held: bool) -> Result<()> {
        self.conn
            .execute(
                "UPDATE tasks SET held = ?2, updated_ms = ?3 WHERE id = ?1 AND status = 'queued'",
                params![id, held, time::now_ms()],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// `uran auto` 可以處理的任務：queued、未保留、可信的 GitLab MR／Issue (依 id 排序)。
    pub fn auto_candidates(&self) -> Result<Vec<Task>> {
        Ok(self
            .list(false)?
            .into_iter()
            .filter(|t| {
                t.status == Status::Queued
                    && !t.held
                    && !t.untrusted
                    && t.ext
                        .as_ref()
                        .is_some_and(|e| matches!(e.kind.as_str(), "mr" | "issue"))
            })
            .collect())
    }

    /// `uran auto` 在 `since_ms` 之後啟動的任務數 (每日上限以 24 小時滾動計算)。
    pub fn auto_started_since(&self, since_ms: i64) -> Result<u64> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM events WHERE actor = 'uran' AND event LIKE 'auto start %' AND ts_ms >= ?1",
                [since_ms],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n.max(0) as u64)
            .map_err(|e| self.db(e))
    }

    /// 由這個 agent claim、尚未完成的任務。
    pub fn claimed_by(&self, agent: &str) -> Result<Vec<i64>> {
        Ok(self
            .list(false)?
            .into_iter()
            .filter(|t| t.status == Status::Claimed && t.claimed_by.as_deref() == Some(agent))
            .map(|t| t.id)
            .collect())
    }

    /// WebUI 的任務數字：佇列中、處理中，以及 `since_ms` 之後完成、失敗的數量。
    pub fn counts(&self, since_ms: i64) -> Result<[u64; 4]> {
        self.conn
            .query_row(
                "SELECT
                   COALESCE(SUM(status = 'queued'), 0),
                   COALESCE(SUM(status = 'claimed'), 0),
                   COALESCE(SUM(status = 'done' AND updated_ms >= ?1), 0),
                   COALESCE(SUM(status = 'failed' AND updated_ms >= ?1), 0)
                 FROM tasks",
                [since_ms],
                |r| {
                    let n = |i| r.get::<_, i64>(i).map(|v| v.max(0) as u64);
                    Ok([n(0)?, n(1)?, n(2)?, n(3)?])
                },
            )
            .map_err(|e| self.db(e))
    }

    /// `since_ms` 之後處理過任務的 agent (名稱排序)。
    pub fn recent_agents(&self, since_ms: i64) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT claimed_by FROM tasks WHERE claimed_by IS NOT NULL AND (status = 'claimed' OR updated_ms >= ?1)
                 UNION SELECT agent FROM approvals WHERE status = 'pending' OR created_ms >= ?1
                 ORDER BY 1",
            )
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map([since_ms], |r| r.get::<_, String>(0))
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// `since_ms` 之後的任務事件 (新到舊，最多 `limit` 筆)：(時間, task id, actor, event)。
    pub fn events_since(&self, since_ms: i64, limit: usize) -> Result<Vec<(i64, i64, String, String)>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT ts_ms, task_id, actor, event FROM events WHERE ts_ms >= ?1 ORDER BY ts_ms DESC, id DESC LIMIT ?2",
            )
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map(params![since_ms, limit as i64], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    #[cfg(test)]
    pub fn conn_for_tests(&self) -> &Connection {
        &self.conn
    }

    /// 這個 MR／Issue 目前的任務鏈深度：它最新的任務 (沒有時為開出它的任務，`created <kind> <專案>!<iid>`) 的 `chain`。
    /// 人再觸發時新任務的深度為 0，之後 bot 觸發從 0 重新算。
    pub fn item_chain(&self, kind: &str, project_id: u64, iid: u64) -> Result<i64> {
        let prefix = format!("gitlab:{project_id}:{kind}:{iid}:");
        let created = format!("created {kind} {project_id}!{iid}");
        let own: Option<i64> = self
            .conn
            .query_row(
                "SELECT chain FROM tasks WHERE substr(dedup_key, 1, length(?1)) = ?1 ORDER BY id DESC LIMIT 1",
                [&prefix],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| self.db(e))?;
        if let Some(c) = own {
            return Ok(c);
        }
        self.conn
            .query_row(
                "SELECT COALESCE(MAX(chain), 0) FROM tasks WHERE id IN (SELECT task_id FROM events WHERE event = ?1)",
                [&created],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))
    }

    /// 這個任務開的 MR (`created mr <專案>!<iid>`) 的專案。
    pub fn created_mr(&self, task_id: i64, iid: u64) -> Result<Option<u64>> {
        let mut stmt = self
            .conn
            .prepare("SELECT event FROM events WHERE task_id = ?1 AND actor = 'uran' AND event LIKE 'created mr %'")
            .map_err(|e| self.db(e))?;
        let rows: Vec<String> = stmt
            .query_map([task_id], |r| r.get(0))
            .map_err(|e| self.db(e))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| self.db(e))?;
        Ok(rows.iter().find_map(|e| {
            let (p, i) = e.strip_prefix("created mr ")?.split_once('!')?;
            (i.parse::<u64>().ok()? == iid).then(|| p.parse::<u64>().ok()).flatten()
        }))
    }

    /// 這個 agent 目前 claim 中的任務裡最深的任務鏈 (clone 建立的任務沿用：不能藉新任務把深度歸零)。
    pub fn claimed_chain(&self, agent: &str) -> Result<i64> {
        self.conn
            .query_row(
                "SELECT COALESCE(MAX(chain), 0) FROM tasks WHERE status = 'claimed' AND claimed_by = ?1",
                [agent],
                |r| r.get(0),
            )
            .map_err(|e| self.db(e))
    }

    pub fn set_chain(&self, id: i64, chain: i64) -> Result<()> {
        self.conn
            .execute("UPDATE tasks SET chain = ?2 WHERE id = ?1", params![id, chain])
            .map(drop)
            .map_err(|e| self.db(e))
    }

    pub fn chain(&self, id: i64) -> Result<i64> {
        self.conn
            .query_row("SELECT chain FROM tasks WHERE id = ?1", [id], |r| r.get(0))
            .map_err(|e| self.db(e))
    }

    /// 保留中的任務。
    pub fn held_tasks(&self) -> Result<Vec<Task>> {
        self.query(
            &format!(
                "SELECT {} FROM tasks WHERE status = 'queued' AND held = 1 ORDER BY id",
                Self::COLUMNS
            ),
            &[],
        )
    }

    /// 任務最新的一個 `action` 核准 (過期的先標為 expired)。
    pub fn latest_approval(&self, task_id: i64, action: &str) -> Result<Option<Approval>> {
        Ok(self
            .approval_rows("WHERE task_id = ?1 AND action = ?2", &[&task_id, &action])?
            .into_iter()
            .max_by_key(|a| a.id))
    }

    /// 核准已用掉 (例如放行了保留的任務)。
    pub fn use_approval(&self, id: i64) -> Result<()> {
        self.conn
            .execute(
                "UPDATE approvals SET status = 'used' WHERE id = ?1 AND status = 'approved'",
                [id],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 結束 (取消) 並寫下原因 (例如使用者拒絕了大 MR)。
    pub fn close(&self, id: i64, actor: &str, result: &str) -> Result<()> {
        self.conn
            .execute(
                "UPDATE tasks SET status = 'cancelled', held = 0, result = ?2, updated_ms = ?3 WHERE id = ?1 AND status IN ('queued','claimed')",
                params![id, result, time::now_ms()],
            )
            .map_err(|e| self.db(e))?;
        self.release_task(id)?;
        self.event(id, actor, &format!("close {result}"))
    }

    /// 已取消、還沒在 GitLab 上標示的任務 (使用者以 `uran task cancel` 取消的)。
    pub fn cancelled_unnotified(&self) -> Result<Vec<Task>> {
        self.query(
            &format!(
                "SELECT {} FROM tasks t WHERE status = 'cancelled' AND source = 'gitlab'
                 AND NOT EXISTS (SELECT 1 FROM events e WHERE e.task_id = t.id AND (e.event IN ('notified cancelled', 'notice cancelled') OR e.event LIKE 'close %'))
                 ORDER BY id LIMIT {LIST_LIMIT}",
                Self::COLUMNS
            ),
            &[],
        )
    }

    /// 等待送到 GitLab 的狀態通知：有 `notice <state>`、之後沒有 `notified <state>` 的 (任務, 狀態, 失敗次數)。
    pub fn pending_notices(&self) -> Result<Vec<(Task, String, u32)>> {
        // 只有 uran 自己寫的、固定的狀態 (事件文字不會來自外部)
        let states = NOTICE_STATES
            .iter()
            .map(|s| format!("'notice {s}'"))
            .collect::<Vec<_>>()
            .join(",");
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT e.task_id, substr(e.event, 8),
                   (SELECT COUNT(*) FROM events f WHERE f.task_id = e.task_id AND f.id > e.id
                      AND f.actor = 'uran' AND f.event = 'notify failed ' || substr(e.event, 8))
                 FROM events e WHERE e.actor = 'uran' AND e.event IN ({states})
                   AND NOT EXISTS (SELECT 1 FROM events n WHERE n.task_id = e.task_id AND n.id > e.id
                                   AND n.actor = 'uran' AND n.event = 'notified ' || substr(e.event, 8))
                 ORDER BY e.id LIMIT {LIST_LIMIT}"
            ))
            .map_err(|e| self.db(e))?;
        let rows: Vec<(i64, String, u32)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|e| self.db(e))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| self.db(e))?;
        let mut out = Vec::new();
        for (id, state, failed) in rows {
            if let Some(t) = self.get(id)? {
                out.push((t, state, failed));
            }
        }
        Ok(out)
    }

    /// 以去重鍵找任務 (同一個觸發再次送來時)。
    pub fn by_dedup_key(&self, key: &str) -> Result<Option<i64>> {
        self.conn
            .query_row("SELECT id FROM tasks WHERE dedup_key = ?1", [key], |r| r.get(0))
            .optional()
            .map_err(|e| self.db(e))
    }

    /// 同一個 MR／Issue 進行中 (queued 或 claimed) 的 GitLab 任務。
    pub fn open_external(&self, kind: &str, project_id: u64, iid: u64) -> Result<Option<i64>> {
        self.conn
            .query_row(
                "SELECT id FROM tasks WHERE source = 'gitlab' AND status IN ('queued','claimed')
                 AND json_extract(ext, '$.kind') = ?1 AND json_extract(ext, '$.project_id') = ?2
                 AND json_extract(ext, '$.iid') = ?3 ORDER BY id LIMIT 1",
                params![kind, project_id as i64, iid as i64],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| self.db(e))
    }

    /// 新的觸發併入進行中的任務：記下事件 (同一個觸發只記一次)，有新的留言時換成觸發的留言。
    /// 這個觸發已經併入過這個任務。
    pub fn has_merged(&self, id: i64, key: &str) -> Result<bool> {
        self.conn
            .query_row(
                "SELECT 1 FROM events WHERE task_id = ?1 AND event = ?2 LIMIT 1",
                params![id, format!("merge {key}")],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map(|r| r.is_some())
            .map_err(|e| self.db(e))
    }

    pub fn merge_trigger(&self, id: i64, key: &str, note_id: Option<u64>) -> Result<bool> {
        let event = format!("merge {key}");
        if self.has_merged(id, key)? {
            return Ok(false);
        }
        if let Some(n) = note_id {
            self.conn
                .execute(
                    "UPDATE tasks SET ext = json_set(ext, '$.note_id', ?2), updated_ms = ?3 WHERE id = ?1",
                    params![id, n as i64, time::now_ms()],
                )
                .map_err(|e| self.db(e))?;
        } else {
            self.conn
                .execute(
                    "UPDATE tasks SET updated_ms = ?2 WHERE id = ?1",
                    params![id, time::now_ms()],
                )
                .map_err(|e| self.db(e))?;
        }
        self.event(id, "gitlab", &event)?;
        Ok(true)
    }

    /// 併入的觸發數 (給 agent 看「有新的留言」)。
    pub fn merged_count(&self, id: i64) -> Result<u64> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM events WHERE task_id = ?1 AND event LIKE 'merge %'",
                [id],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n as u64)
            .map_err(|e| self.db(e))
    }

    /// push 過的分支與推到的專案 (`push <branch> @<project>`；舊版的 `push <branch>` 沒有專案)。
    pub fn pushed_project(&self, id: i64, branch: &str) -> Result<Option<Option<u64>>> {
        let mut stmt = self
            .conn
            .prepare("SELECT event FROM events WHERE task_id = ?1 AND event LIKE 'push %' ORDER BY id DESC")
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map([id], |r| r.get::<_, String>(0))
            .map_err(|e| self.db(e))?;
        for r in rows {
            let ev = r.map_err(|e| self.db(e))?;
            let rest = ev.strip_prefix("push ").unwrap_or_default();
            match rest.rsplit_once(" @") {
                Some((b, p)) if b == branch => return Ok(Some(p.parse().ok())),
                None if rest == branch => return Ok(Some(None)),
                _ => {}
            }
        }
        Ok(None)
    }

    /// 登記 agent 資料夾內的 repo (`link_repo`) 為這個任務的 slot：之後 push、開 MR 照 slot 的規則。
    /// 編號為負數 (不與 clone 的 slot 衝突)；同一個任務登記同一個路徑時沿用。
    pub fn link_slot(&self, agent: &str, project_id: u64, path: &str, task_id: i64, repo: &str) -> Result<Slot> {
        if let Some(s) = self.slot_for_repo(task_id, repo)? {
            return if s.project_id == project_id {
                Ok(s)
            } else {
                Err(Error::new(
                    "this folder is already linked to another project for this task",
                ))
            };
        }
        self.conn.execute_batch("BEGIN IMMEDIATE;").map_err(|e| self.db(e))?;
        let res = (|| -> Result<i64> {
            let pid = project_id as i64;
            let n: i64 = self
                .conn
                .query_row(
                    "SELECT COALESCE(MIN(n), 0) - 1 FROM slots WHERE agent = ?1 AND project_id = ?2",
                    params![agent, pid],
                    |r| r.get(0),
                )
                .map(|n: i64| n.min(-1))
                .map_err(|e| self.db(e))?;
            self.conn
                .execute(
                    "INSERT INTO slots (agent, project_id, path, n, task_id, lease, leased_ms, repo)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![agent, pid, path, n, task_id, random_hex(16)?, time::now_ms(), repo],
                )
                .map_err(|e| self.db(e))?;
            Ok(self.conn.last_insert_rowid())
        })();
        match res {
            Ok(id) => {
                self.conn.execute_batch("COMMIT;").map_err(|e| self.db(e))?;
                self.conn
                    .query_row(
                        &format!("SELECT {SLOT_COLUMNS} FROM slots WHERE id = ?1"),
                        [id],
                        Slot::row,
                    )
                    .map_err(|e| self.db(e))
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK;");
                Err(e)
            }
        }
    }

    /// 取得 (或沿用) 這個任務在這個專案的 slot：任務已持有就沿用；否則拿這個 agent 閒置的 slot (編號最小)，
    /// 都沒有時新開一個。權杖為隨機值，同時只屬於一個任務。
    pub fn lease_slot(&self, agent: &str, project_id: u64, path: &str, task_id: i64) -> Result<Slot> {
        self.conn.execute_batch("BEGIN IMMEDIATE;").map_err(|e| self.db(e))?;
        let res = (|| -> Result<Slot> {
            let find = |sql: &str, args: &[&dyn rusqlite::ToSql]| -> Result<Option<Slot>> {
                self.conn
                    .query_row(
                        &format!("SELECT {SLOT_COLUMNS} FROM slots WHERE {sql}"),
                        args,
                        Slot::row,
                    )
                    .optional()
                    .map_err(|e| self.db(e))
            };
            let pid = project_id as i64;
            if let Some(s) = find(
                "agent = ?1 AND project_id = ?2 AND task_id = ?3 AND repo IS NULL ORDER BY n LIMIT 1",
                &[&agent, &pid, &task_id],
            )? {
                return Ok(s);
            }
            let lease = random_hex(16)?;
            let now = time::now_ms();
            let id = match find(
                "agent = ?1 AND project_id = ?2 AND task_id IS NULL AND repo IS NULL ORDER BY n LIMIT 1",
                &[&agent, &pid],
            )? {
                Some(idle) => {
                    self.conn
                        .execute(
                            "UPDATE slots SET task_id = ?2, lease = ?3, leased_ms = ?4 WHERE id = ?1",
                            params![idle.id, task_id, lease, now],
                        )
                        .map_err(|e| self.db(e))?;
                    idle.id
                }
                None => {
                    let n: i64 = self
                        .conn
                        .query_row(
                            // 資料夾以路徑命名：同一路徑 (不分大小寫，APFS) 的其他專案 (例如改名後被新專案佔用) 也要避開
                            "SELECT COALESCE(MAX(n), 0) + 1 FROM slots
                             WHERE agent = ?1 AND (project_id = ?2 OR lower(path) = lower(?3))",
                            params![agent, pid, path],
                            |r| r.get(0),
                        )
                        .map_err(|e| self.db(e))?;
                    if n > MAX_SLOT {
                        return Err(Error::new("too many clones of this project"));
                    }
                    self.conn
                        .execute(
                            "INSERT INTO slots (agent, project_id, path, n, task_id, lease, leased_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                            params![agent, pid, path, n, task_id, lease, now],
                        )
                        .map_err(|e| self.db(e))?;
                    self.conn.last_insert_rowid()
                }
            };
            find("id = ?1", &[&id])?.ok_or_else(|| Error::new("slot vanished"))
        })();
        match res {
            Ok(s) => {
                self.conn.execute_batch("COMMIT;").map_err(|e| self.db(e))?;
                self.event(task_id, agent, &format!("lease {}", s.dir()))?;
                Ok(s)
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK;");
                Err(e)
            }
        }
    }

    /// 交付後記下 commit (下次增量 bundle 的起點)。
    pub fn set_slot_head(&self, slot_id: i64, head: &str) -> Result<()> {
        self.conn
            .execute("UPDATE slots SET head = ?2 WHERE id = ?1", params![slot_id, head])
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// 任務持有、且 repo 路徑為 `rel` 的 slot (push 只能推自己持有權杖的 clone)。
    pub fn slot_for_repo(&self, task_id: i64, rel: &str) -> Result<Option<Slot>> {
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT {SLOT_COLUMNS} FROM slots WHERE task_id = ?1"))
            .map_err(|e| self.db(e))?;
        let rows = stmt.query_map([task_id], Slot::row).map_err(|e| self.db(e))?;
        for r in rows {
            let s = r.map_err(|e| self.db(e))?;
            if s.repo_rel() == rel {
                return Ok(Some(s));
            }
        }
        Ok(None)
    }

    /// 歸還任務持有的所有權杖 (任務結束時)。
    fn release_task(&self, task_id: i64) -> Result<()> {
        // 登記的資料夾只屬於這個任務：刪除
        self.conn
            .execute("DELETE FROM slots WHERE task_id = ?1 AND repo IS NOT NULL", [task_id])
            .map_err(|e| self.db(e))?;
        self.conn
            .execute(
                "UPDATE slots SET task_id = NULL, lease = NULL, leased_ms = NULL WHERE task_id = ?1",
                [task_id],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// agent 提早歸還一個權杖 (`release_clone`)。
    pub fn release_lease(&self, agent: &str, lease: &str) -> Result<()> {
        // 登記的資料夾：刪除；clone 的 slot：閒置 (之後可重用)
        let linked = self
            .conn
            .execute(
                "DELETE FROM slots WHERE lease = ?1 AND agent = ?2 AND repo IS NOT NULL",
                params![lease, agent],
            )
            .map_err(|e| self.db(e))?;
        if linked == 1 {
            return Ok(());
        }
        let n = self
            .conn
            .execute(
                "UPDATE slots SET task_id = NULL, lease = NULL, leased_ms = NULL WHERE lease = ?1 AND agent = ?2",
                params![lease, agent],
            )
            .map_err(|e| self.db(e))?;
        if n != 1 {
            return Err(Error::new("no such lease for this agent"));
        }
        Ok(())
    }

    /// 過期的核准標為 expired。
    pub fn expire(&self) -> Result<()> {
        self.expire_at(time::now_ms())
    }

    /// `expires_ms` 當下仍有效，之後 (嚴格大於) 才過期。
    fn expire_at(&self, now_ms: i64) -> Result<()> {
        self.conn
            .execute(
                // 已核准的大 MR 確認不過期：daemon 稍後才處理 (例如當時 oberon 沒連線) 時仍照使用者的決定放行
                "UPDATE approvals SET status = 'expired' WHERE expires_ms < ?1
                 AND (status = 'pending' OR (status = 'approved' AND action != ?2))",
                params![now_ms, crate::commands::oberon::LARGE_MR_ACTION],
            )
            .map(drop)
            .map_err(|e| self.db(e))
    }

    /// agent 請求核准；同樣的請求 (任務、agent、操作、內容 hash) 已在等待或已核准時回傳既有的 id。
    pub fn request_approval(
        &self,
        task_id: i64,
        agent: &str,
        action: &str,
        hash: &str,
        summary: &str,
        detail: &str,
    ) -> Result<i64> {
        self.expire()?;
        if let Some(id) = self
            .conn
            .query_row(
                "SELECT id FROM approvals WHERE task_id = ?1 AND agent = ?2 AND action = ?3 AND payload_hash = ?4
                 AND status IN ('pending','approved') ORDER BY id DESC LIMIT 1",
                params![task_id, agent, action, hash],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| self.db(e))?
        {
            return Ok(id);
        }
        let now = time::now_ms();
        let summary: String = summary
            .chars()
            .filter(|c| !crate::sanitize::is_unsafe(*c))
            .take(MAX_SUMMARY)
            .collect();
        self.conn
            .execute(
                "INSERT INTO approvals (task_id, agent, action, payload_hash, summary, detail, status, created_ms, expires_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7, ?8)",
                params![task_id, agent, action, hash, summary, detail, now, now + APPROVAL_TTL_MS],
            )
            .map_err(|e| self.db(e))?;
        let id = self.conn.last_insert_rowid();
        self.event(task_id, agent, &format!("approval_requested {id} {action}"))?;
        Ok(id)
    }

    fn approval_rows(&self, filter: &str, args: &[&dyn rusqlite::ToSql]) -> Result<Vec<Approval>> {
        self.expire()?;
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT id, task_id, agent, action, summary, detail, status, created_ms, expires_ms FROM approvals {filter} ORDER BY id"
            ))
            .map_err(|e| self.db(e))?;
        let rows = stmt
            .query_map(args, |r| {
                Ok(Approval {
                    id: r.get(0)?,
                    task_id: r.get(1)?,
                    agent: r.get(2)?,
                    action: r.get(3)?,
                    summary: r.get(4)?,
                    detail: r.get(5)?,
                    status: r.get(6)?,
                    created: time::rfc3339(r.get(7)?),
                    expires: time::rfc3339(r.get(8)?),
                })
            })
            .map_err(|e| self.db(e))?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| self.db(e))
    }

    /// 使用者看的核准清單 (預設只有等待中的)。
    pub fn approvals(&self, all: bool) -> Result<Vec<Approval>> {
        if all {
            self.approval_rows("", &[])
        } else {
            self.approval_rows("WHERE status = 'pending'", &[])
        }
    }

    pub fn approval(&self, id: i64) -> Result<Option<Approval>> {
        Ok(self.approval_rows("WHERE id = ?1", &[&id])?.into_iter().next())
    }

    /// 使用者核准或拒絕 (只限等待中、未過期)。
    pub fn decide(&self, id: i64, approve: bool) -> Result<()> {
        self.expire()?;
        let status = if approve { "approved" } else { "denied" };
        let n = self
            .conn
            .execute(
                "UPDATE approvals SET status = ?2, decided_ms = ?3 WHERE id = ?1 AND status = 'pending'",
                params![id, status, time::now_ms()],
            )
            .map_err(|e| self.db(e))?;
        if n != 1 {
            return Err(Error::new(format!("approval {id} is not pending (or does not exist)")));
        }
        let task: i64 = self
            .conn
            .query_row("SELECT task_id FROM approvals WHERE id = ?1", [id], |r| r.get(0))
            .map_err(|e| self.db(e))?;
        self.event(task, "user", &format!("approval_{status} {id}"))
    }

    /// 使用一次核准：必須已核准、未過期，且任務、agent、操作、內容 hash 都相同。
    pub fn consume(&self, id: i64, task_id: i64, agent: &str, action: &str, hash: &str) -> Result<()> {
        self.expire()?;
        let n = self
            .conn
            .execute(
                "UPDATE approvals SET status = 'used' WHERE id = ?1 AND status = 'approved' AND task_id = ?2
                 AND agent = ?3 AND action = ?4 AND payload_hash = ?5",
                params![id, task_id, agent, action, hash],
            )
            .map_err(|e| self.db(e))?;
        if n != 1 {
            return Err(Error::new(format!(
                "approval {id} is not approved for this exact request (check uran approval list, or request again)"
            )));
        }
        self.event(task_id, agent, &format!("approval_used {id}"))
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn concurrent_first_open_does_not_fail() {
        // daemon 與 `uran task` 同時第一次開啟：建檔的競態不可讓其中一方失敗
        for _ in 0..20 {
            let tmp = tempfile::tempdir().unwrap();
            let db = tmp.path().join("tasks.db");
            let handles: Vec<_> = (0..4)
                .map(|_| {
                    let db = db.clone();
                    std::thread::spawn(move || Store::open_at(&db, None).map(drop))
                })
                .collect();
            for h in handles {
                h.join().unwrap().unwrap();
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_database_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("tasks.db");
        std::os::unix::fs::symlink(tmp.path().join("elsewhere"), &db).unwrap();
        assert!(Store::open_at(&db, None).is_err());
        assert!(!tmp.path().join("elsewhere").exists(), "the link target is not created");
    }

    /// 檢查 (不存在) 與建立之間被放入 symlink 或別人的檔案：`create_new` 失敗後的檢查必須拒絕
    #[cfg(unix)]
    #[test]
    fn symlink_planted_during_the_creation_race_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("tasks.db");
        std::os::unix::fs::symlink(tmp.path().join("elsewhere"), &db).unwrap();
        assert!(create_private(&db).is_err(), "symlink");
        assert!(!tmp.path().join("elsewhere").exists());
        let loose = tmp.path().join("loose.db");
        std::fs::write(&loose, b"").unwrap();
        std::fs::set_permissions(&loose, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(create_private(&loose).is_err(), "readable by others");
        let ok = tmp.path().join("ok.db");
        create_private(&ok).unwrap();
        create_private(&ok).unwrap();
        assert_eq!(std::fs::metadata(&ok).unwrap().permissions().mode() & 0o777, 0o600);
    }

    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let tmp = tempfile::tempdir().unwrap();
        let s = Store::open_at(&tmp.path().join("tasks.db"), None).unwrap();
        (tmp, s)
    }

    #[test]
    fn lifecycle() {
        let (_t, s) = store();
        let id = s.add("  review MR !3  ", "please look", "user").unwrap();
        let t = s.get(id).unwrap().unwrap();
        assert_eq!(
            (t.title.as_str(), t.status, t.claimed_by.as_deref()),
            ("review MR !3", Status::Queued, None)
        );
        let t = s.claim(id, "main").unwrap();
        assert_eq!(
            (t.status, t.claimed_by.as_deref(), t.body.as_str()),
            (Status::Claimed, Some("main"), "please look")
        );
        s.complete(id, "main", Status::Done, "LGTM").unwrap();
        let t = s.get(id).unwrap().unwrap();
        assert_eq!((t.status, t.result.as_deref()), (Status::Done, Some("LGTM")));
        assert!(s.list(false).unwrap().is_empty());
        assert_eq!(s.list(true).unwrap().len(), 1);
    }

    #[test]
    fn transitions_cannot_be_forced() {
        let (_t, s) = store();
        let id = s.add("t", "", "user").unwrap();
        s.claim(id, "a").unwrap();
        // 已被 claim：其他 agent 不能 claim，也不能完成
        assert!(s.claim(id, "b").unwrap_err().0.contains("not queued"));
        assert!(s.complete(id, "b", Status::Done, "x").is_err());
        // claim 的人不能把狀態改成 queued、cancelled
        assert!(s.complete(id, "a", Status::Queued, "x").is_err());
        assert!(s.complete(id, "a", Status::Cancelled, "x").is_err());
        s.complete(id, "a", Status::Failed, "nope").unwrap();
        // 結束後不能再 claim、完成或取消
        assert!(s.claim(id, "a").is_err());
        assert!(s.complete(id, "a", Status::Done, "x").is_err());
        assert!(s.cancel(id).unwrap_err().0.contains("already failed"));
        assert!(s.claim(999, "a").unwrap_err().0.contains("does not exist"));
        assert!(s.cancel(999).is_err());
    }

    #[test]
    fn agents_only_see_queued_and_their_own() {
        let (_t, s) = store();
        let a = s.add("a", "", "user").unwrap();
        let b = s.add("b", "", "user").unwrap();
        let c = s.add("c", "", "user").unwrap();
        s.claim(a, "main").unwrap();
        s.claim(b, "other").unwrap();
        let ids = |agent| s.list_for(agent).unwrap().iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(ids("main"), [a, c]);
        assert_eq!(ids("other"), [b, c]);
        s.cancel(c).unwrap();
        assert_eq!(ids("main"), [a]);
    }

    #[test]
    fn agent_list_is_capped_at_100() {
        let (_t, s) = store();
        assert!(s.list_for("main").unwrap().is_empty());
        for i in 0..LIST_LIMIT {
            s.add(&format!("t{i}"), "", "user").unwrap();
        }
        assert_eq!(s.list_for("main").unwrap().len(), 100);
        let extra = s.add("t100", "", "user").unwrap();
        let list = s.list_for("main").unwrap();
        assert_eq!(list.len(), 100, "101 queued tasks still list 100");
        assert!(list.iter().all(|t| t.id != extra), "oldest first: the newest is cut");
        // 其他 agent claim 的任務不列出；自己 claim 的仍算在 100 筆內
        let first = list[0].id;
        s.claim(first, "other").unwrap();
        assert!(s.list_for("main").unwrap().iter().all(|t| t.id != first));
        assert_eq!(s.list_for("main").unwrap().len(), 100, "the cut task now fits");
        assert!(s.list_for("other").unwrap().iter().any(|t| t.id == first));
    }

    #[test]
    fn limits() {
        let (_t, s) = store();
        assert!(s.add("", "", "user").is_err());
        assert!(s.add("   ", "", "user").is_err());
        assert!(s.add(&"字".repeat(MAX_TITLE + 1), "", "user").is_err());
        assert!(s.add(&"字".repeat(MAX_TITLE), "", "user").is_ok());
        assert!(s.add("t", &"x".repeat(MAX_BODY + 1), "user").is_err());
        let id = s.add("t", "", "user").unwrap();
        s.claim(id, "a").unwrap();
        assert!(s.complete(id, "a", Status::Done, &"x".repeat(MAX_RESULT + 1)).is_err());
        s.complete(id, "a", Status::Done, &"x".repeat(MAX_RESULT)).unwrap();
        // body 以 bytes 計：64 KiB 剛好可以，多一個 byte 不行；多位元組字元跨越上限也不行
        assert!(s.add("t", &"x".repeat(MAX_BODY), "user").is_ok());
        assert!(
            s.add("t", &format!("{}界", "x".repeat(MAX_BODY - 2)), "user").is_err(),
            "65537 bytes"
        );
        assert!(
            s.add("t", &format!("{}界", "x".repeat(MAX_BODY - 3)), "user").is_ok(),
            "exactly 65536 bytes"
        );
        // 標題以字元計 (200 個「界」= 600 bytes 可以，201 個不行)，前後空白不算
        assert!(s.add(&format!("  {}  ", "界".repeat(MAX_TITLE)), "", "user").is_ok());
        assert!(s.add(&"界".repeat(MAX_TITLE + 1), "", "user").is_err());
        assert!(s.add("a", "", "user").is_ok(), "one character");
        // SQL 中的特殊字元只是資料
        let id = s.add("'); DROP TABLE tasks; --", "", "user").unwrap();
        assert_eq!(s.get(id).unwrap().unwrap().title, "'); DROP TABLE tasks; --");
    }

    fn ext(iid: u64) -> External {
        External {
            kind: "mr".into(),
            project_id: 7,
            iid,
            note_id: None,
            author: "alice".into(),
            web_url: "https://gitlab.example.com/g/p/-/merge_requests/3".into(),
            path: "g/p".into(),
            creator: "alice".into(),
        }
    }

    #[test]
    fn external_tasks_are_deduplicated_and_untrusted() {
        let (_t, s) = store();
        let (a, new) = s
            .add_external("MR !3", "body", "gitlab", "gitlab:7:mr:3:todo:1", &ext(3), true)
            .unwrap();
        assert!(new);
        let (b, new) = s
            .add_external("MR !3 again", "x", "gitlab", "gitlab:7:mr:3:todo:1", &ext(3), true)
            .unwrap();
        assert_eq!((b, new), (a, false), "same To-Do is not added twice");
        let t = s.get(a).unwrap().unwrap();
        assert!(t.untrusted);
        assert_eq!(t.ext, Some(ext(3)));
        assert_eq!(t.title, "MR !3");
        // 使用者的任務不是 untrusted、沒有 ext
        let u = s.add("mine", "", "user").unwrap();
        let t = s.get(u).unwrap().unwrap();
        assert!(!t.untrusted && t.ext.is_none());
        assert!(s.add_external("", "", "gitlab", "k", &ext(1), true).is_err());
        assert!(s.add_external("t", "", "gitlab", "", &ext(1), true).is_err());
    }

    #[test]
    fn v1_database_is_migrated() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("tasks.db");
        {
            let c = Connection::open(&p).unwrap();
            c.execute_batch(
                "CREATE TABLE tasks (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, body TEXT NOT NULL,
                 source TEXT NOT NULL, status TEXT NOT NULL, claimed_by TEXT, created_ms INTEGER NOT NULL,
                 updated_ms INTEGER NOT NULL, result TEXT);
                 CREATE TABLE events (id INTEGER PRIMARY KEY AUTOINCREMENT, task_id INTEGER NOT NULL, ts_ms INTEGER NOT NULL,
                 actor TEXT NOT NULL, event TEXT NOT NULL);
                 INSERT INTO tasks (title, body, source, status, created_ms, updated_ms) VALUES ('old', '', 'user', 'queued', 1, 1);
                 PRAGMA user_version = 1;",
            )
            .unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let s = Store::open_at(&p, None).unwrap();
        let t = s.get(1).unwrap().unwrap();
        assert_eq!((t.title.as_str(), t.untrusted), ("old", false));
        assert!(s.add_external("x", "", "gitlab", "k1", &ext(1), true).unwrap().1);
    }

    #[test]
    fn approvals_are_single_use_and_bound_to_the_request() {
        let (_t, s) = store();
        let id = s.add("t", "", "user").unwrap();
        let a = s
            .request_approval(id, "main", "push", "h1", "push \u{1b}[2Juran/x", "")
            .unwrap();
        assert_eq!(
            s.request_approval(id, "main", "push", "h1", "again", "").unwrap(),
            a,
            "same request"
        );
        let b = s.request_approval(id, "main", "push", "h2", "other", "").unwrap();
        assert_ne!(a, b);
        assert_eq!(s.approvals(false).unwrap().len(), 2);
        assert!(!s.approval(a).unwrap().unwrap().summary.contains('\u{1b}'));
        // 未核准不能使用
        assert!(s.consume(a, id, "main", "push", "h1").is_err());
        s.decide(a, true).unwrap();
        assert!(s.decide(a, false).is_err(), "already decided");
        // 內容、agent、操作、任務不同都不適用
        for (task, agent, action, hash) in [
            (id, "main", "push", "h2"),
            (id, "other", "push", "h1"),
            (id, "main", "review", "h1"),
            (id + 1, "main", "push", "h1"),
        ] {
            assert!(
                s.consume(a, task, agent, action, hash).is_err(),
                "{agent} {action} {hash}"
            );
        }
        s.consume(a, id, "main", "push", "h1").unwrap();
        assert!(s.consume(a, id, "main", "push", "h1").is_err(), "single use");
        s.decide(b, false).unwrap();
        assert!(s.consume(b, id, "main", "push", "h2").is_err(), "denied");
        assert_eq!(s.approval(b).unwrap().unwrap().status, "denied");
        // 過期
        let c = s.request_approval(id, "main", "push", "h3", "x", "").unwrap();
        s.conn
            .execute("UPDATE approvals SET expires_ms = 0 WHERE id = ?1", [c])
            .unwrap();
        assert!(s.decide(c, true).is_err());
        assert_eq!(s.approval(c).unwrap().unwrap().status, "expired");
        // 有效期限剛好 24 小時；到期的那一毫秒仍有效，下一毫秒過期
        let d = s.request_approval(id, "main", "push", "h4", "x", "").unwrap();
        let (created, expires): (i64, i64) = s
            .conn
            .query_row("SELECT created_ms, expires_ms FROM approvals WHERE id = ?1", [d], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(expires - created, 86_400_000);
        s.expire_at(expires).unwrap();
        assert_eq!(s.approval(d).unwrap().unwrap().status, "pending");
        s.expire_at(expires + 1).unwrap();
        assert_eq!(s.approval(d).unwrap().unwrap().status, "expired");
        // 已核准的大 MR 確認不過期 (daemon 之後才處理時仍放行)；其他已核准的照常過期、待核准的照常過期
        let big = s
            .request_approval(id, "uran", crate::commands::oberon::LARGE_MR_ACTION, "h7", "x", "")
            .unwrap();
        let other = s.request_approval(id, "main", "push", "h8", "x", "").unwrap();
        let waiting = s
            .request_approval(id, "uran", crate::commands::oberon::LARGE_MR_ACTION, "h9", "x", "")
            .unwrap();
        s.decide(big, true).unwrap();
        s.decide(other, true).unwrap();
        s.expire_at(i64::MAX).unwrap();
        let st = |a| s.approval(a).unwrap().unwrap().status;
        assert_eq!(
            (st(big), st(other), st(waiting)),
            ("approved".into(), "expired".into(), "expired".into())
        );
        // 摘要最多 2000 個字元 (多位元組也以字元計)
        let e = s
            .request_approval(id, "main", "push", "h5", &"界".repeat(2001), "")
            .unwrap();
        assert_eq!(s.approval(e).unwrap().unwrap().summary.chars().count(), 2000);
        let f = s
            .request_approval(id, "main", "push", "h6", &"界".repeat(2000), "")
            .unwrap();
        assert_eq!(s.approval(f).unwrap().unwrap().summary, "界".repeat(2000));
        // push 紀錄：分支與專案 (舊版沒有專案)
        assert_eq!(s.pushed_project(id, "uran/x").unwrap(), None);
        s.event(id, "main", "push uran/x").unwrap();
        assert_eq!(s.pushed_project(id, "uran/x").unwrap(), Some(None));
        s.event(id, "main", "push uran/x @8").unwrap();
        assert_eq!(s.pushed_project(id, "uran/x").unwrap(), Some(Some(8)), "latest wins");
        assert_eq!(s.pushed_project(id, "uran/y").unwrap(), None);
        assert_eq!(s.pushed_project(id, "uran/").unwrap(), None, "prefix only");
    }

    #[cfg(unix)]
    #[test]
    fn file_is_private_and_not_a_symlink() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("tasks.db");
        drop(Store::open_at(&p, None).unwrap());
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        // 權限被放寬
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(Store::open_at(&p, None).is_err());
        // symlink 指向其他檔案
        let link = tmp.path().join("link.db");
        let other = tmp.path().join("other");
        std::fs::write(&other, "").unwrap();
        std::os::unix::fs::symlink(&other, &link).unwrap();
        assert!(Store::open_at(&link, None).is_err());
    }

    /// slot 與權杖：同一個任務沿用、閒置的重用 (編號最小)、使用中的開新的、任務結束時歸還、權杖只屬於一個 agent
    #[test]
    fn slots_are_leased_exclusively_and_reused() {
        let (_t, s) = store();
        let a = s.add("a", "", "user").unwrap();
        let b = s.add("b", "", "user").unwrap();
        s.claim(a, "main").unwrap();
        s.claim(b, "main").unwrap();
        let s1 = s.lease_slot("main", 7, "g/p", a).unwrap();
        assert_eq!(
            (s1.dir(), s1.repo_rel()),
            ("gitlab/g/p/1".to_string(), "gitlab/g/p/1/repo".to_string())
        );
        assert_eq!(s1.lease.as_ref().map(String::len), Some(32));
        assert_eq!(
            s.lease_slot("main", 7, "g/p", a).unwrap(),
            s1,
            "same task keeps its slot"
        );
        let s2 = s.lease_slot("main", 7, "g/p", b).unwrap();
        assert_eq!(s2.n, 2, "slot 1 is taken");
        assert_ne!(s1.lease, s2.lease);
        let c = s.add("c", "", "user").unwrap();
        s.claim(c, "other").unwrap();
        assert_eq!(s.lease_slot("other", 7, "g/p", c).unwrap().n, 1, "per agent");
        assert_eq!(
            s.slot_for_repo(a, "gitlab/g/p/1/repo").unwrap().map(|x| x.id),
            Some(s1.id)
        );
        assert!(s.slot_for_repo(a, "gitlab/g/p/2/repo").unwrap().is_none());
        assert!(s.slot_for_repo(b, "gitlab/g/p/1/repo").unwrap().is_none());
        s.set_slot_head(s1.id, &"a".repeat(40)).unwrap();
        s.complete(a, "main", Status::Done, "ok").unwrap();
        let d = s.add("d", "", "user").unwrap();
        s.claim(d, "main").unwrap();
        let again = s.lease_slot("main", 7, "g/p", d).unwrap();
        assert_eq!((again.n, again.head.clone()), (1, Some("a".repeat(40))));
        assert_ne!(again.lease, s1.lease, "a new lease");
        assert!(
            s.slot_for_repo(a, "gitlab/g/p/1/repo").unwrap().is_none(),
            "old task lost it"
        );
        assert!(s.release_lease("other", again.lease.as_deref().unwrap()).is_err());
        assert!(
            s.release_lease("main", s1.lease.as_deref().unwrap()).is_err(),
            "stale lease"
        );
        s.release_lease("main", again.lease.as_deref().unwrap()).unwrap();
        assert!(
            s.release_lease("main", again.lease.as_deref().unwrap()).is_err(),
            "only once"
        );
        s.cancel(b).unwrap();
        assert!(
            s.slot_for_repo(b, "gitlab/g/p/2/repo").unwrap().is_none(),
            "cancel releases"
        );
        // 專案改名後另一個專案佔用同一路徑 (大小寫不同也算，APFS)：資料夾不重疊
        let e = s.add("e", "", "user").unwrap();
        s.claim(e, "main").unwrap();
        let other = s.lease_slot("main", 8, "G/P", e).unwrap();
        assert_eq!(other.n, 3, "slots 1 and 2 of g/p belong to project 7");
        assert!(s.slot_for_repo(e, "gitlab/G/P/1/repo").unwrap().is_none());
    }

    #[test]
    fn newer_schema_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("tasks.db");
        drop(Store::open_at(&p, None).unwrap());
        Connection::open(&p)
            .unwrap()
            .pragma_update(None, "user_version", 4)
            .unwrap();
        assert!(Store::open_at(&p, None).err().unwrap().0.contains("unsupported schema"));
    }

    #[test]
    fn auto_picks_only_trusted_queued_gitlab_tasks() {
        let (_t, s) = store();
        let mr = s.add_external("MR", "", "gitlab", "k-mr", &ext(1), false).unwrap().0;
        let issue = s
            .add_external(
                "Issue",
                "",
                "gitlab",
                "k-issue",
                &External {
                    kind: "issue".into(),
                    ..ext(2)
                },
                false,
            )
            .unwrap()
            .0;
        // 不可信的建立者、保留中 (等待確認)、已被 claim、使用者的任務、clone 的 repo 任務：都不挑
        s.add_external("untrusted", "", "gitlab", "k-u", &ext(3), true).unwrap();
        let held = s.add_external("held", "", "gitlab", "k-h", &ext(4), false).unwrap().0;
        s.set_held(held, true).unwrap();
        let claimed = s
            .add_external("claimed", "", "gitlab", "k-c", &ext(5), false)
            .unwrap()
            .0;
        s.claim(claimed, "main").unwrap();
        s.add("user task", "", "user").unwrap();
        s.add_claimed_external(
            "repo",
            "k-r",
            &External {
                kind: "repo".into(),
                ..ext(0)
            },
            "main",
        )
        .unwrap();
        let ids: Vec<i64> = s.auto_candidates().unwrap().iter().map(|t| t.id).collect();
        assert_eq!(ids, [mr, issue]);
        assert_eq!(s.claimed_by("main").unwrap().len(), 2);
        assert_eq!(s.claimed_by("auto-1").unwrap(), Vec::<i64>::new());
    }

    #[test]
    fn auto_daily_count_is_a_rolling_window_of_uran_events() {
        let (_t, s) = store();
        let id = s.add_external("MR", "", "gitlab", "k", &ext(1), false).unwrap().0;
        let now = time::now_ms();
        assert_eq!(s.auto_started_since(now - 86_400_000).unwrap(), 0);
        s.event(id, "uran", "auto start auto-1").unwrap();
        s.event(id, "uran", "auto start auto-2").unwrap();
        // agent 寫的同名事件不算 (只有 core 寫的才算)；其他事件不算
        s.event(id, "auto-1", "auto start auto-1").unwrap();
        s.event(id, "uran", "auto stop").unwrap();
        assert_eq!(s.auto_started_since(now - 86_400_000).unwrap(), 2);
        // 24 小時前的不算 (邊界：剛好在起點算進去)
        s.conn
            .execute(
                "UPDATE events SET ts_ms = ?1 WHERE event = 'auto start auto-1' AND actor = 'uran'",
                [now - 86_400_001],
            )
            .unwrap();
        assert_eq!(s.auto_started_since(now - 86_400_000).unwrap(), 1);
        s.conn
            .execute(
                "UPDATE events SET ts_ms = ?1 WHERE event = 'auto start auto-2'",
                [now - 86_400_000],
            )
            .unwrap();
        assert_eq!(s.auto_started_since(now - 86_400_000).unwrap(), 1);
    }
}
