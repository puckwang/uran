//! 進階功能改為預設關閉：升級前已在使用的保持開啟，其他照新的預設。
//!
//! | 設定 | 保持開啟的條件 |
//! |---|---|
//! | `flows.enabled` | 有存起來的流程或執行過 |
//! | `schedules.enabled` | 有定期排程或盯 MR |
//! | `agent.remote_control` | 沒有寫這個鍵 (之前預設開啟，終端機的 `--remote` 不留紀錄) |
//!
//! GitLab、GitHub、資料庫原本就預設關閉。不放寬權限 (只保留原本能做的)，自動套用。

use super::{Env, Migration, Outcome};
use crate::error::{Error, Result};
use toml::{Table, Value};

pub const MIGRATION: Migration = Migration {
    id: 2026122650,
    name: "features",
    run,
    fail_closed: super::no_fail_closed,
};

fn run(table: &mut Table, env: &Env) -> Result<Outcome> {
    keep_in_use(table, env)?;
    Ok(Outcome::Applied)
}

/// 在用的功能設為開啟
pub fn keep_in_use(table: &mut Table, env: &Env) -> Result<()> {
    keep(table, "agent", "remote_control")?;
    if env.any_row("flows", "1") || env.any_row("flow_runs", "1") {
        keep(table, "flows", "enabled")?;
    }
    if env.any_row("schedules", "kind != 'wake'") {
        keep(table, "schedules", "enabled")?;
    }
    Ok(())
}

/// 沒有寫這個鍵時設為 `true`
fn keep(table: &mut Table, section: &str, key: &str) -> Result<()> {
    table
        .entry(section)
        .or_insert_with(|| Value::Table(Table::new()))
        .as_table_mut()
        .ok_or_else(|| Error::new(format!("settings.toml: {section} must be a table")))?
        .entry(key)
        .or_insert(Value::Boolean(true));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    /// (流程, 排程, 遠端控制)
    fn after(text: &str, db: Option<&std::path::Path>) -> (bool, bool, bool) {
        let mut t: Table = text.parse().unwrap();
        let env = Env {
            tasks_db: db,
            ..Env::new(false)
        };
        assert_eq!(run(&mut t, &env).unwrap(), Outcome::Applied);
        let c = Config::from_current(t).unwrap();
        (c.flows.enabled, c.schedules.enabled, c.agent.remote_control)
    }

    #[test]
    fn features_in_use_stay_on() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("tasks.db");
        // 沒有 tasks.db：沒用過
        assert_eq!(after("", None), (false, false, true));
        assert_eq!(after("", Some(&db)), (false, false, true));
        assert!(!db.exists(), "reading must not create the database");
        drop(crate::tasks::Store::open_at(&db, None).unwrap());
        assert_eq!(after("", Some(&db)), (false, false, true));
        let sql = |s: &str| rusqlite::Connection::open(&db).unwrap().execute(s, []).unwrap();
        // 稍後喚醒不算用過排程
        sql(
            "INSERT INTO schedules (kind, agent, chat, title, text, due_ms, state, created_ms)
             VALUES ('wake', 'a', 'c', 't', 'x', 1, 'active', 1)",
        );
        assert_eq!(after("", Some(&db)), (false, false, true));
        sql(
            "INSERT INTO schedules (kind, agent, title, text, cron, state, created_ms)
             VALUES ('recurring', 'a', 't', 'x', '0 9 * * *', 'paused', 1)",
        );
        assert_eq!(after("", Some(&db)), (false, true, true));
        sql("INSERT INTO flows (name, def, updated_ms) VALUES ('f', '{}', 1)");
        assert_eq!(after("", Some(&db)), (true, true, true));
        // 使用者關掉的不動
        assert_eq!(after("[agent]\nremote_control = false", Some(&db)), (true, true, false));
    }

    /// 前面有等確認的遷移 (MR 與 Issue 的範圍不同) 時，遷移還沒執行，在用的仍不會先關掉
    #[test]
    fn an_earlier_unconfirmed_migration_does_not_turn_features_off() {
        let old = "[gitlab.mr]\nprojects = [\"a/b\"]\n[gitlab.issue]\nprojects = [\"c/d\"]\n";
        let m = super::super::migrate_settings(old.parse().unwrap(), &Env::new(false)).unwrap();
        assert!(m.pending.is_some_and(|p| p.id < MIGRATION.id));
        assert_eq!(m.table["agent"]["remote_control"], Value::Boolean(true));
        let off = format!("{old}[agent]\nremote_control = false\n");
        let m = super::super::migrate_settings(off.parse().unwrap(), &Env::new(false)).unwrap();
        assert_eq!(m.table["agent"]["remote_control"], Value::Boolean(false));
    }

    #[test]
    fn older_or_unreadable_databases() {
        let tmp = tempfile::tempdir().unwrap();
        // 舊版的資料庫沒有這些資料表：沒用過
        let old = tmp.path().join("old.db");
        rusqlite::Connection::open(&old)
            .unwrap()
            .execute("CREATE TABLE tasks (id INTEGER)", [])
            .unwrap();
        assert_eq!(after("", Some(&old)), (false, false, true));
        // 讀不到：不知道有沒有在用，保持開啟
        let bad = tmp.path().join("bad.db");
        std::fs::write(&bad, "not a database, but long enough to be read as one".repeat(20)).unwrap();
        assert_eq!(after("", Some(&bad)), (true, true, true));
    }
}
