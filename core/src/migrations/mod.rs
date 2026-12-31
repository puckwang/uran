//! 設定檔 (`settings.toml`) 與 Task List (`tasks.db`) 的遷移。
//!
//! 每個遷移一個檔案，以 `yyyymmddNN_<名稱>.rs` 命名 (`NN` 為當天的序號)；`id` 必須等於檔名開頭的數字 (有測試檢查)，
//! 依 `id` 由小到大執行。
//!
//! | 目標 | 版本紀錄 | 檔案 |
//! |---|---|---|
//! | `settings.toml` | 頂層的 `config_version` | 本目錄 |
//! | `tasks.db` | SQLite 的 `user_version` | `tasks/` |
//!
//! 放寬權限的設定遷移不會自動套用：回傳 [`Outcome::NeedsConfirm`]，停在那一步 (之後的不執行)，
//! 由遷移自己的 `fail_closed` 把設定改成安全的狀態 (例如停用 GitLab) 供這次讀取使用，不寫回；
//! 使用者以 `uran config migrate --yes` 確認後才套用。例外為 `2026122801_approve_at_once`、`2026123101_looser_coordinator` (使用者核准自動套用)。版本比 binary 知道的還新時拒絕 (不猜格式)。

pub mod tasks;

use crate::error::{Error, Result};

#[path = "2026110401_legacy_settings.rs"]
mod m2026110401;
#[path = "2026111501_gitlab_scope_by_kind.rs"]
mod m2026111501;
#[path = "2026120101_gitlab_single_scope.rs"]
mod m2026120101;
#[path = "2026120501_agents.rs"]
mod m2026120501;
#[path = "2026120801_web_hostname.rs"]
mod m2026120801;
#[path = "2026121401_remove_auto.rs"]
mod m2026121401;
#[path = "2026122101_compact_window.rs"]
mod m2026122101;
#[path = "2026122103_split_gitlab_triggers.rs"]
mod m2026122103;
#[path = "2026122110_remove_supervises.rs"]
mod m2026122110;
#[path = "2026122120_work_modes.rs"]
mod m2026122120;
#[path = "2026122201_rule_names.rs"]
mod m2026122201;
#[path = "2026122601_builtin_components.rs"]
mod m2026122601;
#[path = "2026122650_features.rs"]
mod m2026122650;
#[path = "2026122801_approve_at_once.rs"]
mod m2026122801;
#[path = "2026122901_far_names.rs"]
mod m2026122901;
#[path = "2026122902_manager.rs"]
mod m2026122902;
#[path = "2026123101_looser_coordinator.rs"]
mod m2026123101;

/// `settings.toml` 記錄版本的欄位
pub const VERSION_KEY: &str = "config_version";

/// 遷移時可參考的、`settings.toml` 以外的狀態。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Env<'a> {
    /// 使用者已以 `--yes` 確認 (放寬權限的遷移才看)
    pub confirmed: bool,
    /// 有 WebUI 的自備憑證檔 (`uran web cert`；任一個檔存在就算，含異常狀態)
    pub web_custom_cert: bool,
    /// `tasks.db` 的位置 (可能不存在)
    pub tasks_db: Option<&'a std::path::Path>,
}

impl Env<'_> {
    /// 只帶確認與否 (沒有自備憑證)
    pub const fn new(confirmed: bool) -> Self {
        Self {
            confirmed,
            web_custom_cert: false,
            tasks_db: None,
        }
    }

    /// `tasks.db` 的 `table` 有沒有符合 `filter` 的列 (兩者都是程式內的常數)。只讀取，不建立也不遷移資料庫；
    /// 沒有資料庫或資料表時為否，讀不到時為是 (不知道有沒有在用)
    pub fn any_row(&self, table: &str, filter: &str) -> bool {
        use rusqlite::{Connection, OpenFlags};
        let Some(path) = self.tasks_db.filter(|p| p.exists()) else {
            return false;
        };
        let read = || -> rusqlite::Result<bool> {
            let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            db.busy_timeout(std::time::Duration::from_secs(5))?;
            let has = "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)";
            Ok(db.query_row(has, [table], |r| r.get(0))?
                && db.query_row(
                    &format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE {filter})"),
                    [],
                    |r| r.get(0),
                )?)
        };
        read().unwrap_or(true)
    }
}

/// 一個遷移的結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// 已轉換 (或不需要轉換)
    Applied,
    /// 會放寬權限：需要使用者確認 (說明給使用者看)
    NeedsConfirm(String),
}

pub struct Migration {
    pub id: u64,
    pub name: &'static str,
    /// 轉換設定
    pub run: fn(&mut toml::Table, env: &Env) -> Result<Outcome>,
    /// 等待確認時，讓這次讀取仍可使用的安全狀態 (例如停用相關功能)
    pub fail_closed: fn(&mut toml::Table),
}

/// 所有設定遷移 (依 id 排序)
pub const SETTINGS: &[Migration] = &[
    m2026110401::MIGRATION,
    m2026111501::MIGRATION,
    m2026120101::MIGRATION,
    m2026120501::MIGRATION,
    m2026120801::MIGRATION,
    m2026121401::MIGRATION,
    m2026122101::MIGRATION,
    m2026122103::MIGRATION,
    m2026122110::MIGRATION,
    m2026122120::MIGRATION,
    m2026122201::MIGRATION,
    m2026122601::MIGRATION,
    m2026122650::MIGRATION,
    m2026122801::MIGRATION,
    m2026122901::MIGRATION,
    m2026122902::MIGRATION,
    m2026123101::MIGRATION,
];

/// 目前的設定版本 (新的 `settings.toml` 直接寫這個值)
pub fn latest() -> u64 {
    SETTINGS.last().map_or(0, |m| m.id)
}

/// 等待確認的遷移
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub id: u64,
    pub name: &'static str,
    pub reason: String,
}

/// 遷移後的設定。
#[derive(Debug)]
pub struct Migrated {
    pub table: toml::Table,
    /// 有遷移套用 (需要寫回)
    pub changed: bool,
    pub pending: Option<Pending>,
}

/// 依序執行比 `config_version` 新的遷移。遇到需要確認 (且未確認) 的遷移時停下：
/// `table` 是已套用部分的結果再經 `fail_closed` (只給這次讀取用，不可寫回)。
pub fn migrate_settings(table: toml::Table, env: &Env) -> Result<Migrated> {
    let mut m = migrate_with(SETTINGS, table, env)?;
    // 停在等確認的遷移：後面的還沒執行，在用的功能仍保持開啟 (不寫回，確認後才正式遷移)
    if m.pending.as_ref().is_some_and(|p| p.id < m2026122650::MIGRATION.id) {
        m2026122650::keep_in_use(&mut m.table, env)?;
    }
    Ok(m)
}

fn migrate_with(list: &[Migration], mut table: toml::Table, env: &Env) -> Result<Migrated> {
    let latest = list.last().map_or(0, |m| m.id);
    let version = match table.get(VERSION_KEY) {
        None => 0,
        Some(toml::Value::Integer(n)) if *n >= 0 => *n as u64,
        Some(_) => return Err(Error::new(format!("settings.toml: {VERSION_KEY} must be a number"))),
    };
    if version > latest {
        return Err(Error::new(format!(
            "settings.toml: {VERSION_KEY} {version} is newer than this uran ({latest}); update uran"
        )));
    }
    let mut changed = false;
    for m in list.iter().filter(|m| m.id > version) {
        let mut next = table.clone();
        match (m.run)(&mut next, env)? {
            Outcome::Applied => {
                next.insert(VERSION_KEY.into(), toml::Value::Integer(m.id as i64));
                table = next;
                changed = true;
            }
            Outcome::NeedsConfirm(reason) => {
                let mut safe = table.clone();
                (m.fail_closed)(&mut safe);
                return Ok(Migrated {
                    table: safe,
                    changed,
                    pending: Some(Pending {
                        id: m.id,
                        name: m.name,
                        reason,
                    }),
                });
            }
        }
    }
    Ok(Migrated {
        table,
        changed,
        pending: None,
    })
}

/// 每種備份 (`tasks.db.bak-*`、`settings.toml.bak-*`) 保留最新的幾個
pub const KEEP_BACKUPS: usize = 3;

/// `dir` 內 `<prefix><數字>` 的備份只留數字最大的 `keep` 個 (數字為版本或毫秒)；其他名稱不動。
/// 只移除項目本身 (symlink 不跟隨)；失敗時略過 (備份留著不影響正確性)
pub fn prune_backups(dir: &std::path::Path, prefix: &str, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut found: Vec<(u64, std::path::PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let n = name.strip_prefix(prefix)?;
            (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                .then(|| n.parse().ok())
                .flatten()
                .map(|n| (n, e.path()))
        })
        .collect();
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    for (_, p) in found.into_iter().skip(keep) {
        let _ = std::fs::remove_file(p);
    }
}

/// 不會放寬權限的遷移用的 `fail_closed` (不會被呼叫)。
pub fn no_fail_closed(_: &mut toml::Table) {}

/// 測試：每個遷移的 id 與檔名一致 (`yyyymmddNN`)，且嚴格遞增。
#[cfg(test)]
pub(crate) fn check_ids(ids: &[(u64, &str)], dir: &str) {
    let mut prev = 0;
    for (id, name) in ids {
        assert!(*id > prev, "{id} must be greater than {prev}");
        prev = *id;
        let file = format!("{dir}/{id}_{name}.rs");
        assert!(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(&file).is_file(),
            "{file} does not exist"
        );
        // yyyymmddNN
        let s = id.to_string();
        assert_eq!(s.len(), 10, "{id}");
        let (month, day) = (&s[4..6], &s[6..8]);
        assert!(("01"..="12").contains(&month) && ("01"..="31").contains(&day), "{id}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> toml::Table {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn ids_match_file_names() {
        let ids: Vec<(u64, &str)> = SETTINGS.iter().map(|m| (m.id, m.name)).collect();
        check_ids(&ids, "src/migrations");
    }

    #[test]
    fn versions_are_recorded_and_newer_files_refused() {
        let m = migrate_settings(table("[agent]\nmemory = \"4g\""), &Env::new(false)).unwrap();
        assert!(m.changed && m.pending.is_none());
        assert_eq!(m.table[VERSION_KEY].as_integer(), Some(latest() as i64));
        // 已是最新：不變
        let again = migrate_settings(m.table.clone(), &Env::new(false)).unwrap();
        assert!(!again.changed);
        // 比 binary 新、型別錯誤、負數：拒絕
        for bad in [
            format!("{VERSION_KEY} = {}", latest() + 1),
            format!("{VERSION_KEY} = \"1\""),
            format!("{VERSION_KEY} = -1"),
        ] {
            assert!(migrate_settings(table(&bad), &Env::new(false)).is_err(), "{bad}");
        }
    }

    #[test]
    fn needs_confirm_stops_and_fails_closed() {
        fn widen(t: &mut toml::Table, env: &Env) -> Result<Outcome> {
            if !env.confirmed {
                return Ok(Outcome::NeedsConfirm("widens".into()));
            }
            t.insert("x".into(), toml::Value::Boolean(true));
            Ok(Outcome::Applied)
        }
        fn safe(t: &mut toml::Table) {
            t.insert("x".into(), toml::Value::Boolean(false));
        }
        fn rename(t: &mut toml::Table, _: &Env) -> Result<Outcome> {
            t.insert("renamed".into(), toml::Value::Boolean(true));
            Ok(Outcome::Applied)
        }
        let list = [
            Migration {
                id: 1,
                name: "rename",
                run: rename,
                fail_closed: no_fail_closed,
            },
            Migration {
                id: 2,
                name: "widen",
                run: widen,
                fail_closed: safe,
            },
            Migration {
                id: 3,
                name: "later",
                run: rename,
                fail_closed: no_fail_closed,
            },
        ];
        // 未確認：1 套用，停在 2 (fail_closed)，3 不執行；版本只到 1
        let m = migrate_with(&list, toml::Table::new(), &Env::new(false)).unwrap();
        assert!(m.changed);
        assert_eq!(
            m.pending.as_ref().map(|p| (p.id, p.reason.as_str())),
            Some((2, "widens"))
        );
        assert_eq!(m.table["x"].as_bool(), Some(false));
        assert_eq!(m.table[VERSION_KEY].as_integer(), Some(1));
        // 確認後全部套用
        let m = migrate_with(&list, m.table, &Env::new(true)).unwrap();
        assert!(m.pending.is_none());
        assert_eq!(m.table["x"].as_bool(), Some(true));
        assert_eq!(m.table[VERSION_KEY].as_integer(), Some(3));
    }
}
