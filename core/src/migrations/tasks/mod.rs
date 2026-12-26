//! `tasks.db` 的 schema 遷移：每個遷移一個 `yyyymmddNN_<名稱>.rs`，版本記在 SQLite 的 `user_version`
//! (舊版的 1、2、3 對應到前三個遷移)。每一步以 `BEGIN IMMEDIATE` 取得寫入鎖後再確認版本
//! (daemon 與 `uran task` 同時開啟時只有一個執行)。版本比 binary 知道的還新時拒絕 (不猜格式)。
//! 既有的資料庫要改 schema 前，先以 `VACUUM INTO` 備份成同目錄的 `tasks.db.bak-<原本的版本>` (0600)：
//! 升級後要退回上一版時，以備份取代 tasks.db。備份失敗時不遷移 (fail closed)；備份最多留 [`super::KEEP_BACKUPS`] 個。

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rusqlite::Connection;

use crate::error::{Error, Result};

/// 中斷的備份留下的暫存檔保留多久 (之內的可能還在寫)
const TMP_KEEP: Duration = Duration::from_secs(3600);

#[path = "2026110401_create_tasks.rs"]
mod m2026110401;
#[path = "2026110402_external_tasks.rs"]
mod m2026110402;
#[path = "2026111001_approvals.rs"]
mod m2026111001;
#[path = "2026120102_clone_slots.rs"]
mod m2026120102;
#[path = "2026120103_held_tasks.rs"]
mod m2026120103;
#[path = "2026120201_task_chain.rs"]
mod m2026120201;
#[path = "2026120202_linked_slots.rs"]
mod m2026120202;
#[path = "2026120301_repos.rs"]
mod m2026120301;
#[path = "2026120302_todos.rs"]
mod m2026120302;
#[path = "2026120303_handovers.rs"]
mod m2026120303;
#[path = "2026120304_approval_items.rs"]
mod m2026120304;
#[path = "2026120501_agents.rs"]
mod m2026120501;
#[path = "2026120502_usage.rs"]
mod m2026120502;
#[path = "2026120601_auto_run_slot.rs"]
mod m2026120601;
#[path = "2026120701_checklists.rs"]
mod m2026120701;
#[path = "2026120702_guidance.rs"]
mod m2026120702;
#[path = "2026120801_questions.rs"]
mod m2026120801;
#[path = "2026121001_chats.rs"]
mod m2026121001;
#[path = "2026121002_auto_run_by_user.rs"]
mod m2026121002;
#[path = "2026121003_chat_untrusted.rs"]
mod m2026121003;
#[path = "2026121004_guidance_task.rs"]
mod m2026121004;
#[path = "2026121101_approval_session.rs"]
mod m2026121101;
#[path = "2026121102_gitlab_watch.rs"]
mod m2026121102;
#[path = "2026121201_chat_threads.rs"]
mod m2026121201;
#[path = "2026121401_chat_inbox.rs"]
mod m2026121401;
#[path = "2026121402_task_dispatch.rs"]
mod m2026121402;
#[path = "2026121403_chat_plan.rs"]
mod m2026121403;
#[path = "2026121404_wake_shown.rs"]
mod m2026121404;
#[path = "2026121501_usage_cost.rs"]
mod m2026121501;
#[path = "2026121701_usage_columns.rs"]
mod m2026121701;
#[path = "2026121702_chat_runs.rs"]
mod m2026121702;
#[path = "2026121703_self_tunings.rs"]
mod m2026121703;
#[path = "2026121704_approval_args.rs"]
mod m2026121704;
#[path = "2026121801_chat_title_by.rs"]
mod m2026121801;
#[path = "2026122105_chat_model.rs"]
mod m2026122105;
#[path = "2026122110_drop_guidance.rs"]
mod m2026122110;
#[path = "2026122111_drop_todos.rs"]
mod m2026122111;
#[path = "2026122130_thread_tasks.rs"]
mod m2026122130;
#[path = "2026122201_query_indexes.rs"]
mod m2026122201;
#[path = "2026122202_pending_notices.rs"]
mod m2026122202;
#[path = "2026122203_revoked_approval_expiry.rs"]
mod m2026122203;
#[path = "2026122204_schedules.rs"]
mod m2026122204;
#[path = "2026122205_chat_peers.rs"]
mod m2026122205;
#[path = "2026122210_approval_body.rs"]
mod m2026122210;
#[path = "2026122211_notice_due.rs"]
mod m2026122211;
#[path = "2026122330_handoffs.rs"]
mod m2026122330;
#[path = "2026122331_notice_chat.rs"]
mod m2026122331;
#[path = "2026122332_confirmations.rs"]
mod m2026122332;
#[path = "2026122333_watches.rs"]
mod m2026122333;
#[path = "2026122334_quota_waits.rs"]
mod m2026122334;
#[path = "2026122401_flows.rs"]
mod m2026122401;
#[path = "2026122402_flow_run_chat.rs"]
mod m2026122402;
#[path = "2026122440_inbox_sender.rs"]
mod m2026122440;
#[path = "2026122441_agent_skills.rs"]
mod m2026122441;
#[path = "2026122442_uploads.rs"]
mod m2026122442;
#[path = "2026122510_chat_passed_model.rs"]
mod m2026122510;
#[path = "2026122610_chat_quotes.rs"]
mod m2026122610;
#[path = "2026122620_improve.rs"]
mod m2026122620;
#[path = "2026122630_flow_versions.rs"]
mod m2026122630;
#[path = "2026122670_lobby.rs"]
mod m2026122670;
#[path = "2026122710_host_requests.rs"]
mod m2026122710;
#[path = "2026122711_host_agents.rs"]
mod m2026122711;
#[path = "2026122712_flow_far.rs"]
mod m2026122712;
#[path = "2026122810_comment_reviews.rs"]
mod m2026122810;
#[path = "2026122901_far_names.rs"]
mod m2026122901;
#[path = "2026122910_restored.rs"]
mod m2026122910;
#[path = "2026123010_host_relay.rs"]
mod m2026123010;
#[path = "2026123011_host_lobby.rs"]
mod m2026123011;
#[path = "2026123012_server_shares.rs"]
mod m2026123012;
#[path = "2026123020_talks.rs"]
mod m2026123020;
#[path = "2026123030_reasons.rs"]
mod m2026123030;
#[path = "2026123120_scan_holds.rs"]
mod m2026123120;
#[path = "2027010210_flow_reviews.rs"]
mod m2027010210;
#[path = "2027010220_artifacts.rs"]
mod m2027010220;

pub struct Migration {
    pub id: i64,
    pub name: &'static str,
    /// 在交易內執行的 SQL (不含 `user_version` 與 `COMMIT`)
    pub sql: &'static str,
}

pub const ALL: &[Migration] = &[
    m2026110401::MIGRATION,
    m2026110402::MIGRATION,
    m2026111001::MIGRATION,
    m2026120102::MIGRATION,
    m2026120103::MIGRATION,
    m2026120201::MIGRATION,
    m2026120202::MIGRATION,
    m2026120301::MIGRATION,
    m2026120302::MIGRATION,
    m2026120303::MIGRATION,
    m2026120304::MIGRATION,
    m2026120501::MIGRATION,
    m2026120502::MIGRATION,
    m2026120601::MIGRATION,
    m2026120701::MIGRATION,
    m2026120702::MIGRATION,
    m2026120801::MIGRATION,
    m2026121001::MIGRATION,
    m2026121002::MIGRATION,
    m2026121003::MIGRATION,
    m2026121004::MIGRATION,
    m2026121101::MIGRATION,
    m2026121102::MIGRATION,
    m2026121201::MIGRATION,
    m2026121401::MIGRATION,
    m2026121402::MIGRATION,
    m2026121403::MIGRATION,
    m2026121404::MIGRATION,
    m2026121501::MIGRATION,
    m2026121701::MIGRATION,
    m2026121702::MIGRATION,
    m2026121703::MIGRATION,
    m2026121704::MIGRATION,
    m2026121801::MIGRATION,
    m2026122105::MIGRATION,
    m2026122110::MIGRATION,
    m2026122111::MIGRATION,
    m2026122130::MIGRATION,
    m2026122201::MIGRATION,
    m2026122202::MIGRATION,
    m2026122203::MIGRATION,
    m2026122204::MIGRATION,
    m2026122205::MIGRATION,
    m2026122210::MIGRATION,
    m2026122211::MIGRATION,
    m2026122330::MIGRATION,
    m2026122331::MIGRATION,
    m2026122332::MIGRATION,
    m2026122333::MIGRATION,
    m2026122334::MIGRATION,
    m2026122401::MIGRATION,
    m2026122402::MIGRATION,
    m2026122440::MIGRATION,
    m2026122441::MIGRATION,
    m2026122442::MIGRATION,
    m2026122510::MIGRATION,
    m2026122610::MIGRATION,
    m2026122620::MIGRATION,
    m2026122630::MIGRATION,
    m2026122670::MIGRATION,
    m2026122710::MIGRATION,
    m2026122711::MIGRATION,
    m2026122712::MIGRATION,
    m2026122810::MIGRATION,
    m2026122901::MIGRATION,
    m2026122910::MIGRATION,
    m2026123010::MIGRATION,
    m2026123011::MIGRATION,
    m2026123012::MIGRATION,
    m2026123020::MIGRATION,
    m2026123030::MIGRATION,
    m2026123120::MIGRATION,
    m2027010210::MIGRATION,
    m2027010220::MIGRATION,
];

/// 舊版以序號 (1..) 記錄版本：換成對應遷移的 id。
fn normalize(v: i64) -> Option<i64> {
    match v {
        0 => Some(0),
        n if n >= 1 && (n as usize) <= 3 => Some(ALL[n as usize - 1].id),
        n if n >= 1_000_000_000 => Some(n),
        _ => None,
    }
}

fn version(conn: &Connection) -> rusqlite::Result<i64> {
    conn.pragma_query_value(None, "user_version", |r| r.get(0))
}

/// 這個 binary 認得的最新版本
pub fn latest() -> i64 {
    ALL.last().map_or(0, |m| m.id)
}

/// 執行尚未套用的遷移。
pub fn run(conn: &Connection) -> Result<()> {
    run_list(conn, ALL)
}

fn run_list(conn: &Connection, list: &[Migration]) -> Result<()> {
    let db = |e: rusqlite::Error| Error::new(format!("tasks.db: {e}"));
    let latest = list.last().map_or(0, |m| m.id);
    let check = |v: i64| -> Result<i64> {
        match normalize(v) {
            Some(n) if n <= latest => Ok(n),
            _ => Err(Error::new(format!("tasks.db: unsupported schema version {v}"))),
        }
    };
    let current = check(version(conn).map_err(db)?)?;
    // 已是最新 (每次開啟資料庫都會到這裡)：不取寫入鎖
    if current == latest {
        return Ok(());
    }
    // 新的資料庫 (版本 0) 不需要備份
    if current != 0 {
        backup(conn, current)?;
    }
    for m in list {
        conn.execute_batch("BEGIN IMMEDIATE;").map_err(db)?;
        let res = (|| -> Result<()> {
            let current = check(version(conn).map_err(db)?)?;
            if current < m.id {
                conn.execute_batch(m.sql).map_err(db)?;
                // id 為常數 (非外部輸入)
                conn.execute_batch(&format!("PRAGMA user_version = {};", m.id))
                    .map_err(db)?;
            }
            Ok(())
        })();
        match res {
            Ok(()) => conn.execute_batch("COMMIT;").map_err(db)?,
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK;");
                return Err(e);
            }
        }
    }
    Ok(())
}

/// 遷移前的備份：`<資料庫>.bak-<版本>`。先以 0600、create_new 建立暫存檔再 `VACUUM INTO` (目標必須是空檔)，完成後才改成
/// 正式檔名：中途被中斷時不會留下看似已備份的檔案。已存在 (另一個程序同時開啟、或之前已備份這個版本) 時沿用，
/// 空檔 (中斷的備份) 除外。記憶體內的資料庫不備份
fn backup(conn: &Connection, from: i64) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let Some(path) = conn.path().filter(|p| !p.is_empty()).map(std::path::Path::new) else {
        return Ok(());
    };
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        return Ok(());
    };
    let prefix = format!("{name}.bak-");
    let target = dir.join(format!("{prefix}{from}"));
    let done = || std::fs::symlink_metadata(&target).is_ok_and(|m| !m.is_file() || m.len() > 0);
    if done() {
        return Ok(());
    }
    // 暫存檔名每次不同 (其他程序、執行緒可能同時備份)；中斷的備份留下超過 1 小時的刪除
    static N: AtomicU64 = AtomicU64::new(0);
    let tmp = dir.join(format!(
        "{prefix}{from}.tmp-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let f = e.file_name();
        let old = |m: std::fs::Metadata| m.modified().is_ok_and(|t| t.elapsed().is_ok_and(|d| d > TMP_KEEP));
        if f.to_str()
            .is_some_and(|f| f.starts_with(&prefix) && f.contains(".tmp-"))
            && e.metadata().is_ok_and(old)
        {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let failed = |e: String| {
        let _ = std::fs::remove_file(&tmp);
        Err(Error::new(format!(
            "tasks.db: cannot back up before upgrading the schema ({e}); nothing was changed"
        )))
    };
    if let Err(e) = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
    {
        return Err(Error::io(tmp.display(), e));
    }
    let Some(t) = tmp.to_str() else {
        return failed(format!("{}: not UTF-8", tmp.display()));
    };
    if let Err(e) = conn.execute("VACUUM INTO ?1", [t]) {
        return failed(e.to_string());
    }
    // 另一個程序已先備份好 (可能也已經升級，這份的內容不一定是舊的 schema)：用它的
    if done() {
        let _ = std::fs::remove_file(&tmp);
        return Ok(());
    }
    if let Err(e) = std::fs::rename(&tmp, &target) {
        return failed(e.to_string());
    }
    super::prune_backups(dir, &prefix, super::KEEP_BACKUPS);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_match_file_names() {
        let ids: Vec<(u64, &str)> = ALL.iter().map(|m| (m.id as u64, m.name)).collect();
        super::super::check_ids(&ids, "src/migrations/tasks");
    }

    #[test]
    fn legacy_versions_continue_and_newer_are_refused() {
        // 新資料庫：全部套用
        let c = Connection::open_in_memory().unwrap();
        run(&c).unwrap();
        assert_eq!(version(&c).unwrap(), ALL.last().unwrap().id);
        run(&c).unwrap();
        // 舊版 v1 (序號)：從第二個繼續
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(ALL[0].sql).unwrap();
        c.execute_batch("PRAGMA user_version = 1;").unwrap();
        run(&c).unwrap();
        assert_eq!(version(&c).unwrap(), ALL.last().unwrap().id);
        c.execute_batch("SELECT dedup_key FROM tasks; SELECT id FROM approvals;")
            .unwrap();
        // 比 binary 新、不認得的版本：拒絕
        for v in [ALL.last().unwrap().id + 1, 4, 999, -1] {
            let c = Connection::open_in_memory().unwrap();
            c.execute_batch(&format!("PRAGMA user_version = {v};")).unwrap();
            assert!(run(&c).is_err(), "{v}");
        }
    }

    /// 既有的資料庫改 schema 前備份 (0600、內容是遷移前的版本)；新的或已是最新的不備份；最多留 3 個
    #[test]
    fn existing_databases_are_backed_up_before_migrating() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("tasks.db");
        let half = ALL.len() / 2;
        run_list(&Connection::open(&p).unwrap(), &ALL[..half]).unwrap();
        let bak = |v: i64| t.path().join(format!("tasks.db.bak-{v}"));
        let count = || {
            std::fs::read_dir(t.path())
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("tasks.db.bak-"))
                .count()
        };
        assert_eq!(count(), 0, "a new database is not backed up");
        let c = Connection::open(&p).unwrap();
        c.execute_batch("CREATE TABLE marker (x); INSERT INTO marker VALUES (42);")
            .unwrap();
        run(&c).unwrap();
        let old = ALL[half - 1].id;
        let b = bak(old);
        assert_eq!(std::fs::metadata(&b).unwrap().permissions().mode() & 0o777, 0o600);
        let bc = Connection::open(&b).unwrap();
        assert_eq!(version(&bc).unwrap(), old, "the backup has the old schema");
        assert_eq!(
            bc.query_row("SELECT x FROM marker", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            42
        );
        assert_eq!(version(&c).unwrap(), ALL.last().unwrap().id);
        // 已是最新：不再備份
        run(&c).unwrap();
        assert_eq!(count(), 1);
        // 舊的備份最多留 3 個 (數字最大的)；其他名稱不動
        for v in [1, 2, 3] {
            std::fs::write(bak(v), "").unwrap();
        }
        std::fs::write(t.path().join("tasks.db.bak-x"), "").unwrap();
        super::super::prune_backups(t.path(), "tasks.db.bak-", super::super::KEEP_BACKUPS);
        assert_eq!(count(), 4, "3 numbered + the unrelated one");
        assert!(b.exists() && bak(3).exists() && bak(2).exists() && !bak(1).exists());
        // 備份的位置已有非空的檔案 (或無法寫入)：沿用，不覆蓋
        let c2 = t.path().join("t2.db");
        run_list(&Connection::open(&c2).unwrap(), &ALL[..half]).unwrap();
        std::fs::write(t.path().join(format!("t2.db.bak-{old}")), "keep").unwrap();
        run(&Connection::open(&c2).unwrap()).unwrap();
        assert_eq!(
            std::fs::read_to_string(t.path().join(format!("t2.db.bak-{old}"))).unwrap(),
            "keep"
        );
    }

    /// 中斷的備份 (空檔) 不算備份：重新備份後才升級；沒有留下暫存檔
    #[test]
    fn an_interrupted_backup_is_made_again() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("tasks.db");
        let half = ALL.len() / 2;
        run_list(&Connection::open(&p).unwrap(), &ALL[..half]).unwrap();
        let old = ALL[half - 1].id;
        let bak = t.path().join(format!("tasks.db.bak-{old}"));
        std::fs::write(&bak, "").unwrap();
        // 之前中斷的暫存檔：舊的刪除，新的 (可能還在寫) 留著
        let stale = t.path().join(format!("tasks.db.bak-{old}.tmp-1-0"));
        let recent = t.path().join(format!("tasks.db.bak-{old}.tmp-2-0"));
        std::fs::write(&recent, "x").unwrap();
        let f = std::fs::File::create(&stale).unwrap();
        f.set_modified(std::time::SystemTime::now() - 2 * TMP_KEEP).unwrap();
        run(&Connection::open(&p).unwrap()).unwrap();
        assert_eq!(version(&Connection::open(&bak).unwrap()).unwrap(), old);
        let tmp: Vec<_> = std::fs::read_dir(t.path())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.to_string_lossy().contains(".tmp-"))
            .collect();
        assert_eq!(tmp, [recent]);
    }

    /// 已是最新時不取寫入鎖：其他連線正在寫入也能開啟
    #[test]
    fn an_up_to_date_database_opens_while_another_writes() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("tasks.db");
        let writer = Connection::open(&p).unwrap();
        run(&writer).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE;").unwrap();
        let c = Connection::open(&p).unwrap();
        c.busy_timeout(std::time::Duration::ZERO).unwrap();
        run(&c).unwrap();
    }

    /// 依任務、事件的查詢使用 index，不掃整張表
    #[test]
    fn lookups_by_task_use_an_index() {
        let c = Connection::open_in_memory().unwrap();
        run(&c).unwrap();
        for sql in [
            "SELECT 1 FROM events WHERE task_id = 1 AND event = 'x'",
            "SELECT MAX(id) FROM events WHERE task_id = 1 AND event LIKE 'requeue (%'",
            "SELECT task_id FROM events WHERE event IN ('a', 'b') ORDER BY id DESC LIMIT 1",
            "SELECT id FROM approvals WHERE task_id = 1 AND action = 'x' ORDER BY id DESC LIMIT 1",
            "SELECT MAX(id) FROM auto_runs WHERE task_id = 1",
        ] {
            let plan: String = c
                .query_row(&format!("EXPLAIN QUERY PLAN {sql}"), [], |r| r.get(3))
                .unwrap();
            assert!(plan.starts_with("SEARCH") && plan.contains("INDEX"), "{sql}: {plan}");
        }
    }

    /// 既有的資料庫：還沒送到的通知留在待送清單，送過的與別人寫的不列；核准的期限查詢使用 index
    #[test]
    fn unsent_notices_are_carried_over() {
        let c = Connection::open_in_memory().unwrap();
        let before = ALL.iter().position(|m| m.name == "pending_notices").unwrap();
        run_list(&c, &ALL[..before]).unwrap();
        c.execute_batch(
            "INSERT INTO events (id, task_id, ts_ms, actor, event) VALUES
               (1, 1, 5, 'uran', 'notice queued'),
               (2, 1, 5, 'uran', 'notified queued'),
               (3, 1, 5, 'uran', 'notice working'),
               (4, 2, 5, 'uran', 'notified working'),
               (5, 2, 5, 'uran', 'notice queued'),
               (6, 2, 5, 'a', 'notice expired'),
               (7, 2, 5, 'uran', 'notice expired'),
               (8, 2, 5, 'a', 'notified expired');",
        )
        .unwrap();
        run(&c).unwrap();
        let rows: Vec<(i64, i64, String)> = c
            .prepare("SELECT event_id, task_id, state FROM pending_notices ORDER BY event_id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let want = [(3, 1, "working"), (5, 2, "queued"), (7, 2, "expired")];
        assert_eq!(rows, want.map(|(e, t, s)| (e, t, s.to_string())));
        for cond in [
            "status IN ('pending', 'approved') AND expires_ms < 1 AND (status = 'pending' OR action NOT IN ('x'))",
            "status IN ('denied', 'expired', 'used') AND COALESCE(decided_ms, created_ms) < 1 AND expires_ms < 1",
        ] {
            let sql = format!("EXPLAIN QUERY PLAN SELECT 1 FROM approvals WHERE {cond}");
            let plan: String = c.query_row(&sql, [], |r| r.get(3)).unwrap();
            assert!(plan.contains("approvals_status"), "{plan}");
        }
    }

    #[test]
    fn approvals_revoked_by_older_versions_expire_now() {
        let c = Connection::open_in_memory().unwrap();
        let before = ALL.iter().position(|m| m.name == "revoked_approval_expiry").unwrap();
        run_list(&c, &ALL[..before]).unwrap();
        let later = crate::time::now_ms() + 86_400_000;
        c.execute_batch(&format!(
            "INSERT INTO approvals (id, agent, task_id, action, payload_hash, summary, status, created_ms, expires_ms) VALUES
               (1, 'a', 1, 'x', '', '', 'expired', 1, {later}),
               (2, 'a', 1, 'x', '', '', 'expired', 1, 5),
               (3, 'a', 1, 'x', '', '', 'pending', 1, {later}),
               (4, 'a', 1, 'x', '', '', 'approved', 1, {later});"
        ))
        .unwrap();
        run(&c).unwrap();
        let expires = |id: i64| -> i64 {
            c.query_row("SELECT expires_ms FROM approvals WHERE id = ?1", [id], |r| r.get(0))
                .unwrap()
        };
        let now = crate::time::now_ms();
        // 升級後才寫的通知一定不早於期限
        assert!(expires(1) <= now && expires(1) > now - 60_000);
        assert_eq!((expires(2), expires(3), expires(4)), (5, later, later));
    }

    /// 移除的功能的表 (Supervisor 的 guidance、Agent 的 todos)：有資料的既有資料庫也刪除
    #[test]
    fn removed_tables_are_dropped() {
        let c = Connection::open_in_memory().unwrap();
        let before = ALL.iter().position(|m| m.name == "drop_guidance").unwrap();
        run_list(&c, &ALL[..before]).unwrap();
        c.execute_batch(
            "INSERT INTO guidance (from_agent, to_agent, text, created_ms) VALUES ('a', 'b', 'x', 1);
             INSERT INTO todos (agent, text, status, created_ms, updated_ms) VALUES ('a', 'x', 'open', 1, 1);",
        )
        .unwrap();
        run(&c).unwrap();
        for t in ["guidance", "todos"] {
            let n: i64 = c
                .query_row("SELECT COUNT(*) FROM sqlite_master WHERE name = ?1", [t], |r| r.get(0))
                .unwrap();
            assert_eq!(n, 0, "{t}");
        }
    }

    /// 遷移前已在執行、由 WebUI 開始 (對話的 origin 是 web) 的執行標為使用者開始；Auto 的與已結束的不變
    #[test]
    fn running_web_started_runs_are_marked_by_user() {
        let c = Connection::open_in_memory().unwrap();
        let before = ALL.iter().position(|m| m.name == "auto_run_by_user").unwrap();
        run_list(&c, &ALL[..before]).unwrap();
        c.execute_batch(
            "INSERT INTO tasks (id, title, body, status, source, created_ms, updated_ms) VALUES (1, 't', '', 'claimed', 'user', 5, 6);
             INSERT INTO chats (id, agent, environment, origin, state, task_id, title, created_ms, updated_ms) VALUES
               ('w', 'a', 'default', 'web', 'running', 1, 't', 5, 6),
               ('u', 'a', 'default', 'auto', 'running', 1, 't', 5, 6);
             INSERT INTO auto_runs (id, agent, task_id, session, started_ms, ended_ms, slot, chat_id) VALUES
               (1, 'a', 1, 's1', 5, NULL, 1, 'w'),
               (2, 'a', 1, 's2', 5, NULL, 2, 'u'),
               (3, 'a', 1, 's3', 5, 9, 3, 'w'),
               (4, 'a', 1, 's4', 5, NULL, 4, NULL);",
        )
        .unwrap();
        run(&c).unwrap();
        let rows: Vec<(i64, i64)> = c
            .prepare("SELECT id, by_user FROM auto_runs ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(rows, [(1, 1), (2, 0), (3, 0), (4, 0)]);
    }

    /// 既有的對話回填「曾經不受信任」：目前的任務或 Auto 執行過的任務不受信任 (或已不存在) 的設定；
    /// 只處理過受信任任務的與一般對話不變
    #[test]
    fn chats_that_ran_untrusted_tasks_are_marked() {
        let c = Connection::open_in_memory().unwrap();
        let before = ALL.iter().position(|m| m.name == "chat_untrusted").unwrap();
        run_list(&c, &ALL[..before]).unwrap();
        c.execute_batch(
            "INSERT INTO tasks (id, title, body, status, source, created_ms, updated_ms, untrusted) VALUES
               (1, 't', '', 'done', 'user', 5, 6, 0),
               (2, 'u', '', 'done', 'gitlab', 5, 6, 1);
             INSERT INTO chats (id, agent, environment, origin, state, task_id, title, created_ms, updated_ms) VALUES
               ('plain', 'a', 'default', 'web', 'idle', NULL, 't', 5, 6),
               ('trusted', 'a', 'default', 'auto', 'idle', 1, 't', 5, 6),
               ('now', 'a', 'default', 'auto', 'idle', 2, 't', 5, 6),
               ('laundered', 'a', 'default', 'web', 'idle', 1, 't', 5, 6),
               ('deleted', 'a', 'default', 'auto', 'idle', 99, 't', 5, 6),
               ('ran_deleted', 'a', 'default', 'web', 'idle', 1, 't', 5, 6);
             INSERT INTO auto_runs (id, agent, task_id, session, started_ms, ended_ms, slot, chat_id) VALUES
               (1, 'a', 1, 's1', 5, 9, 1, 'trusted'),
               (2, 'a', 2, 's2', 5, 9, 1, 'laundered'),
               (3, 'a', 1, 's3', 5, 9, 1, 'laundered'),
               (4, 'a', 98, 's4', 5, 9, 1, 'ran_deleted');",
        )
        .unwrap();
        run(&c).unwrap();
        let rows: Vec<(String, i64)> = c
            .prepare("SELECT id, untrusted FROM chats ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let rows: Vec<(&str, i64)> = rows.iter().map(|(a, b)| (a.as_str(), *b)).collect();
        assert_eq!(
            rows,
            [
                ("deleted", 1),
                ("laundered", 1),
                ("now", 1),
                ("plain", 0),
                ("ran_deleted", 1),
                ("trusted", 0)
            ]
        );
    }

    /// 加入 held 之前就取消的 GitLab 任務：升級時標為已通知 (不會在 GitLab 上全部改標 cancelled)
    #[test]
    fn old_cancelled_tasks_are_marked_notified() {
        let c = Connection::open_in_memory().unwrap();
        let before = ALL.iter().position(|m| m.name == "held_tasks").unwrap();
        run_list(&c, &ALL[..before]).unwrap();
        c.execute_batch(
            "INSERT INTO tasks (id, title, body, status, source, created_ms, updated_ms) VALUES
             (1, 't', '', 'cancelled', 'gitlab', 5, 6),
             (2, 't', '', 'queued', 'gitlab', 5, 6),
             (3, 't', '', 'cancelled', 'user', 5, 6);",
        )
        .unwrap();
        run(&c).unwrap();
        let rows: Vec<(i64, i64, String)> = c
            .prepare("SELECT task_id, ts_ms, event FROM events WHERE actor = 'uran' ORDER BY task_id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(rows, [(1, 6, "notified cancelled".to_string())]);
    }

    /// slot → repos：clone 的 slot 的 repo 與 link 的資料夾登記進來 (大小寫不同的同一路徑只留先建立的)，slots 刪除
    #[test]
    fn slots_become_registered_repos() {
        let c = Connection::open_in_memory().unwrap();
        let before = ALL.iter().position(|m| m.name == "repos").unwrap();
        run_list(&c, &ALL[..before]).unwrap();
        c.execute_batch(
            "INSERT INTO slots (agent, project_id, path, n, task_id, lease, leased_ms, head, repo) VALUES
             ('main', 7, 'g/p', 1, NULL, NULL, NULL, NULL, NULL),
             ('main', 7, 'g/p', 2, 5, 'aa', 1000, NULL, NULL),
             ('main', 8, 'g/q', -1, 6, 'bb', 2000, NULL, 'work/app'),
             ('main', 9, 'g/r', -1, 7, 'cc', 3000, NULL, 'WORK/APP'),
             ('other', 7, 'g/p', 1, NULL, NULL, NULL, NULL, NULL);",
        )
        .unwrap();
        run(&c).unwrap();
        let rows: Vec<(String, String, i64, String, i64)> = c
            .prepare("SELECT agent, path, project_id, project_path, created_ms FROM repos ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let row = |a: &str, p: &str, id: i64, pp: &str, ms: i64| (a.to_string(), p.to_string(), id, pp.to_string(), ms);
        assert_eq!(
            rows,
            [
                row("main", "gitlab/g/p/1/repo", 7, "g/p", 0),
                row("main", "gitlab/g/p/2/repo", 7, "g/p", 1000),
                row("main", "work/app", 8, "g/q", 2000),
                row("other", "gitlab/g/p/1/repo", 7, "g/p", 0),
            ]
        );
        assert!(c.execute_batch("SELECT 1 FROM slots;").is_err(), "slots dropped");
        // 之後的表也建立了
        c.execute_batch("SELECT id FROM checklists; SELECT id FROM auto_runs;")
            .unwrap();
    }

    /// 重建 schedules：資料與 id 的序號都留著 (刪除過的 id 不重用)
    #[test]
    fn schedules_are_kept_when_watches_are_added() {
        let c = Connection::open_in_memory().unwrap();
        let before = ALL.iter().position(|m| m.name == "watches").unwrap();
        run_list(&c, &ALL[..before]).unwrap();
        c.execute_batch(
            "INSERT INTO schedules (kind, agent, title, text, cron, next_wall, state, by_agent, created_ms, fails, note)
                 VALUES ('recurring', 'main', 't', 'x', '0 9 * * *', 5, 'paused', 1, 7, 2, 'why');
             INSERT INTO schedules (kind, agent, chat, title, text, due_ms, state, created_ms)
                 VALUES ('wake', 'main', 'c', 't', 'x', 9, 'active', 8), ('wake', 'main', 'c', 't', 'x', 9, 'active', 8);
             DELETE FROM schedules WHERE id = 3;",
        )
        .unwrap();
        run(&c).unwrap();
        type Row = (i64, String, Option<i64>, Option<i64>, String, i64, Option<String>);
        let rows: Vec<Row> = c
            .prepare("SELECT id, kind, next_wall, due_ms, state, fails, note FROM schedules ORDER BY id")
            .unwrap()
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            rows,
            [
                (
                    1,
                    "recurring".into(),
                    Some(5),
                    None,
                    "paused".into(),
                    2,
                    Some("why".into())
                ),
                (2, "wake".into(), None, Some(9), "active".into(), 0, None),
            ]
        );
        let add = |kind: &str, watch: &str| {
            c.execute_batch(&format!(
                "INSERT INTO schedules (kind, agent, chat, title, text, watch, state, created_ms)
                     VALUES ('{kind}', 'main', 'c', 't', 'x', {watch}, 'active', 1)"
            ))
        };
        add("watch", "'{}'").unwrap();
        assert_eq!(c.last_insert_rowid(), 4);
        assert!(add("watch", "NULL").is_err() && add("other", "'{}'").is_err());
    }

    #[test]
    fn agents_on_other_hosts_are_written_with_a_colon() {
        let c = Connection::open_in_memory().unwrap();
        let before = ALL.iter().position(|m| m.id == 2026122901).unwrap();
        run_list(&c, &ALL[..before]).unwrap();
        let node = |id: &str, agents: &str| {
            format!(r#"{{"id":"{id}","name":"a/b","agents":{agents},"text":"ask vm/dev \\u00e9","x":1}}"#)
        };
        let def = |a: &str, b: &str| format!(r#"{{"start":"n1","nodes":[{},{}]}}"#, node("n1", a), node("n2", b));
        let (old, new) = (
            def(r#"["vm/dev","main","lab/x-1"]"#, r#"["vm/dev"]"#),
            def(r#"["vm:dev","main","lab:x-1"]"#, r#"["vm:dev"]"#),
        );
        let state = |d: &str, far: &str| {
            format!(
                r#"{{"def":{d},"steps":[{{"node":"n1","seats":[{{"agent":"{far}","text":"see a/b"}},{{"agent":"main","text":"vm/dev"}}]}}],"arrived":{{"a/b":{{}}}}}}"#
            )
        };
        let local = def(r#"["main"]"#, "[]");
        c.execute(
            "INSERT INTO flows (name, def, updated_ms) VALUES ('f', ?1, 1), ('local', ?2, 1), ('broken', 'vm/dev', 1)",
            [&old, &local],
        )
        .unwrap();
        c.execute(
            "INSERT INTO flow_versions (flow, rev, name, def, updated_ms) VALUES (1, 1, 'f', ?1, 1)",
            [&old],
        )
        .unwrap();
        c.execute(
            "INSERT INTO flow_runs (flow, name, text, status, state, created_ms, updated_ms) VALUES (1, 'f', '', 'run', ?1, 1, 1)",
            [state(&old, "vm/dev")],
        )
        .unwrap();
        c.execute_batch(
            "INSERT INTO handoffs (from_agent, to_agent, note, files, bytes, created_ms) VALUES ('mac/main', 'dev', 'a/b', '[]', 1, 1);
             INSERT INTO chats (id, agent, environment, origin, state, title, created_ms, updated_ms)
               VALUES ('c1', 'mac/main', '', 'host', 'idle', 'a/b', 1, 1);",
        )
        .unwrap();
        run_list(&c, ALL).unwrap();
        let get = |sql: &str| c.query_row(sql, [], |r| r.get::<_, String>(0)).unwrap();
        assert_eq!(get("SELECT def FROM flows WHERE name = 'f'"), new);
        assert_eq!(get("SELECT def FROM flows WHERE name = 'local'"), local);
        assert_eq!(get("SELECT def FROM flows WHERE name = 'broken'"), "vm/dev");
        assert_eq!(get("SELECT def FROM flow_versions"), new);
        assert_eq!(get("SELECT state FROM flow_runs"), state(&new, "vm:dev"));
        assert_eq!(
            get("SELECT from_agent || ' ' || to_agent || ' ' || note FROM handoffs"),
            "mac:main dev a/b"
        );
        assert_eq!(get("SELECT agent || ' ' || title FROM chats"), "mac:main a/b");
    }

    #[test]
    fn failed_step_rolls_back() {
        let list = [
            Migration {
                id: 2026110401,
                name: "a",
                sql: "CREATE TABLE a (x);",
            },
            Migration {
                id: 2026110402,
                name: "b",
                sql: "CREATE TABLE b (x); SELECT nope FROM missing;",
            },
        ];
        let c = Connection::open_in_memory().unwrap();
        assert!(run_list(&c, &list).is_err());
        assert_eq!(version(&c).unwrap(), 2026110401);
        assert!(c.execute_batch("SELECT x FROM b;").is_err(), "b rolled back");
    }
}
