//! 移除 Auto (core 不再自動開始任務；GitLab 的觸發只建立任務)：刪除 `[auto]` 與每個 Agent 的 `[agents.<名稱>.auto]`
//! (規則、並行數、每個任務的分鐘數)。
//!
//! 不放寬權限 (少了無人看管執行的設定)，自動套用。接手任務改依 `gitlab.allow.claim`、`gitlab.approval.claim`。

use super::{Migration, Outcome};
use crate::error::Result;
use toml::Table;

pub const MIGRATION: Migration = Migration {
    id: 2026121401,
    name: "remove_auto",
    run,
    fail_closed: super::no_fail_closed,
};

fn run(table: &mut Table, _env: &crate::migrations::Env) -> Result<Outcome> {
    table.remove("auto");
    if let Some(agents) = table.get_mut("agents").and_then(toml::Value::as_table_mut) {
        for a in agents.iter_mut().map(|(_, a)| a) {
            if let Some(a) = a.as_table_mut() {
                a.remove("auto");
            }
        }
    }
    Ok(Outcome::Applied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_settings_are_removed() {
        let mut t: Table = "[auto]\nduration_minutes = 45\norder = [\"a\"]\n\n[agents.a]\nenvironment = \"default\"\n\n\
                            [agents.a.auto]\nconcurrency = 2\nrules = [{ kinds = [\"mr\"] }]\n\n[agents.b]\nmodel = \"opus\"\n"
            .parse()
            .unwrap();
        assert_eq!(
            run(&mut t, &crate::migrations::Env::new(false)).unwrap(),
            Outcome::Applied
        );
        let out = t.to_string();
        assert!(!out.contains("auto") && !out.contains("rules"), "{out}");
        assert!(
            out.contains("environment = \"default\"") && out.contains("model = \"opus\""),
            "{out}"
        );
        crate::config::Config::parse(&out).unwrap();
        // 沒有 Auto 的設定：不變
        let mut empty = Table::new();
        run(&mut empty, &crate::migrations::Env::new(false)).unwrap();
        assert!(empty.is_empty());
    }
}
