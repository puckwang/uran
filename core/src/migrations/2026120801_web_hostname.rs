//! WebUI 的預設網域改為 `uran.localhost` (與其他 localhost 伺服器不同 site，收不到 session cookie)。
//!
//! | `web.hostname` | 自備憑證 | 結果 |
//! |---|---|---|
//! | `"localhost"` | 沒有 | 改為 `uran.localhost` (本機 CA 簽發) |
//! | `"localhost"` | 有 | 不變 (自備憑證可能只涵蓋 `localhost`) |
//! | 沒有這個鍵 | 有 | 明寫 `localhost`，不跟著新的預設值 |
//! | 沒有這個鍵 | 沒有 | 不變 (用新的預設值) |
//! | 其他名稱 | | 不變 |
//!
//! 不放寬權限，自動套用。

use super::{Env, Migration, Outcome};
use crate::error::Result;
use toml::{Table, Value};

pub const MIGRATION: Migration = Migration {
    id: 2026120801,
    name: "web_hostname",
    run,
    fail_closed: super::no_fail_closed,
};

const OLD: &str = "localhost";
const NEW: &str = "uran.localhost";

fn run(table: &mut Table, env: &Env) -> Result<Outcome> {
    let current = table
        .get("web")
        .and_then(Value::as_table)
        .map(|w| w.get("hostname").cloned());
    let set = match (current.flatten(), env.web_custom_cert) {
        (Some(Value::String(h)), false) if h == OLD => Some(NEW),
        (None, true) => Some(OLD),
        _ => None,
    };
    if let Some(h) = set {
        let web = table
            .entry("web")
            .or_insert_with(|| Value::Table(Table::new()))
            .as_table_mut()
            .ok_or_else(|| crate::error::Error::new("settings.toml: web must be a table"))?;
        web.insert("hostname".into(), Value::String(h.into()));
    }
    Ok(Outcome::Applied)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(text: &str, web_custom_cert: bool) -> String {
        let mut t: Table = text.parse().unwrap();
        let env = Env {
            confirmed: false,
            web_custom_cert,
        };
        assert_eq!(run(&mut t, &env).unwrap(), Outcome::Applied);
        t.to_string().trim().to_string()
    }

    #[test]
    fn localhost_without_a_certificate_moves_to_uran_localhost() {
        let old = "[web]\nenabled = true\nhostname = \"localhost\"\nport = 1781";
        assert_eq!(
            after(old, false),
            "[web]\nenabled = true\nhostname = \"uran.localhost\"\nport = 1781"
        );
        // 有自備憑證：不變
        assert_eq!(after(old, true), old);
    }

    #[test]
    fn missing_key_with_a_certificate_keeps_localhost() {
        assert_eq!(
            after("[web]\nenabled = true", true),
            "[web]\nenabled = true\nhostname = \"localhost\""
        );
        assert_eq!(
            after("engine = \"docker\"", true),
            "engine = \"docker\"\n\n[web]\nhostname = \"localhost\""
        );
        // 沒有自備憑證：用新的預設值，不寫入
        assert_eq!(after("[web]\nenabled = true", false), "[web]\nenabled = true");
        assert_eq!(after("", false), "");
    }

    #[test]
    fn other_names_are_kept() {
        for h in [
            "uran.home.test",
            "dev.localhost",
            "uran.localhost",
            "Localhost",
            "localhost.evil.example",
        ] {
            for cert in [false, true] {
                let text = format!("[web]\nhostname = \"{h}\"");
                assert_eq!(after(&text, cert), text, "{h} {cert}");
            }
        }
        // 型別錯誤留給設定檢查
        assert_eq!(after("[web]\nhostname = 1", false), "[web]\nhostname = 1");
    }

    /// 經整個遷移流程與設定解析：新版本號、結果通過設定檢查
    #[test]
    fn through_the_settings_migration() {
        let table: Table = "config_version = 2026120501\n[web]\nhostname = \"localhost\""
            .parse()
            .unwrap();
        let m = super::super::migrate_settings(table, &Env::new(false)).unwrap();
        assert!(m.changed && m.pending.is_none());
        assert_eq!(m.table["web"]["hostname"].as_str(), Some(NEW));
        assert_eq!(
            m.table[super::super::VERSION_KEY].as_integer(),
            Some(super::super::latest() as i64)
        );
    }
}
