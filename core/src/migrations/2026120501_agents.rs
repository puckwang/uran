//! Auto 改以 Agent 為主體 (`[agents.<名稱>.auto]`)：全域的 `auto.max_agents`、`auto.task_minutes`、`auto.daily_limit`
//! 拿掉 (並行數、每個任務的分鐘數在各 Agent；沒有每日上限)。
//!
//! 舊值不轉到任何 Agent：Agent 沒有規則時 Auto 只處理指定給它的任務 (`uran task add --agent`)，
//! 使用者設定規則後才處理其他任務 (不放寬)，自動套用。

use super::{Migration, Outcome};
use crate::error::Result;
use toml::Table;

pub const MIGRATION: Migration = Migration {
    id: 2026120501,
    name: "agents",
    run,
    fail_closed: |_| {},
};

fn run(table: &mut Table, _env: &crate::migrations::Env) -> Result<Outcome> {
    if let Some(auto) = table.get_mut("auto").and_then(toml::Value::as_table_mut) {
        for k in ["max_agents", "task_minutes", "daily_limit"] {
            auto.remove(k);
        }
    }
    Ok(Outcome::Applied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_auto_limits_are_dropped() {
        let mut t: Table = "[auto]\nduration_minutes = 45\nmax_agents = 3\ntask_minutes = 20\ndaily_limit = 50\n"
            .parse()
            .unwrap();
        assert_eq!(
            run(&mut t, &crate::migrations::Env::new(false)).unwrap(),
            Outcome::Applied
        );
        assert_eq!(t.to_string().trim(), "[auto]\nduration_minutes = 45");
        let mut empty = Table::new();
        assert_eq!(
            run(&mut empty, &crate::migrations::Env::new(false)).unwrap(),
            Outcome::Applied
        );
        assert!(empty.is_empty());
    }
}
