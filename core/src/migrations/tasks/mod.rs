//! `tasks.db` 的 schema 遷移：每個遷移一個 `yyyymmddNN_<名稱>.rs`，版本記在 SQLite 的 `user_version`
//! (舊版的 1、2、3 對應到前三個遷移)。每一步以 `BEGIN IMMEDIATE` 取得寫入鎖後再確認版本
//! (daemon 與 `uran task` 同時開啟時只有一個執行)。版本比 binary 知道的還新時拒絕 (不猜格式)。

use rusqlite::Connection;

use crate::error::{Error, Result};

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
    check(version(conn).map_err(db)?)?;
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
        c.execute_batch("SELECT id FROM todos; SELECT id FROM auto_runs;")
            .unwrap();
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
