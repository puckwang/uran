//! 移除 Auto (core 不再自動開始任務；GitLab 的觸發只建立任務)：刪除 `[auto]` 與每個 Agent 的 `[agents.<名稱>.auto]`
//! (規則、並行數、每個任務的分鐘數)。
//!
//! 不放寬權限 (少了無人看管執行的設定)，自動套用。接手任務改依 `gitlab.allow.claim`、`gitlab.approval.claim`。
//!
//! 新版放寬的預設不套用到既有的設定 (舊的行為較嚴時保留)：沒有寫的 `gitlab.allow.approve`、`gitlab.allow.mr_update`
//! (舊預設關閉) 寫成 `false`；`gitlab.approval.claim` (舊版接手不符合 Auto 規則的任務要核准) 寫成 `"ask"`。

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
    keep_stricter(table);
    Ok(Outcome::Applied)
}

/// 舊版沒寫的鍵以舊的 (較嚴的) 預設寫入；已寫的不動
fn keep_stricter(table: &mut Table) {
    let Some(gitlab) = table
        .entry("gitlab")
        .or_insert_with(|| toml::Value::Table(Table::new()))
        .as_table_mut()
    else {
        return;
    };
    for (section, key, value) in [
        ("allow", "approve", toml::Value::Boolean(false)),
        ("allow", "mr_update", toml::Value::Boolean(false)),
        ("approval", "claim", toml::Value::String("ask".into())),
    ] {
        if let Some(t) = gitlab
            .entry(section)
            .or_insert_with(|| toml::Value::Table(Table::new()))
            .as_table_mut()
        {
            t.entry(key).or_insert(value);
        }
    }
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
        // 沒有 Auto 的設定：只補上較嚴的舊預設
        let mut empty = Table::new();
        run(&mut empty, &crate::migrations::Env::new(false)).unwrap();
        let cfg = crate::config::Config::parse(&empty.to_string()).unwrap();
        assert!(!cfg.gitlab.allow.approve && !cfg.gitlab.allow.mr_update);
        assert_eq!(cfg.gitlab.permission("claim"), crate::config::Permission::Ask);
        assert_eq!(cfg.gitlab.permission("approve"), crate::config::Permission::Deny);
        // 已寫的值不動 (使用者明確開啟的保留；gitlab 不是 table 時不改)
        let mut set: Table = "[gitlab.allow]\napprove = true\n\n[gitlab.approval]\nclaim = \"auto\"\n"
            .parse()
            .unwrap();
        run(&mut set, &crate::migrations::Env::new(false)).unwrap();
        let cfg = crate::config::Config::parse(&set.to_string()).unwrap();
        assert!(cfg.gitlab.allow.approve && !cfg.gitlab.allow.mr_update);
        assert_eq!(cfg.gitlab.permission("claim"), crate::config::Permission::Allow);
        let mut odd: Table = "gitlab = 1\n".parse().unwrap();
        run(&mut odd, &crate::migrations::Env::new(false)).unwrap();
        assert_eq!(odd["gitlab"].as_integer(), Some(1));
        // 新安裝 (沒有設定檔) 用新的預設
        let fresh = crate::config::Config::default();
        assert_eq!(fresh.gitlab.permission("claim"), crate::config::Permission::Allow);
    }
}
