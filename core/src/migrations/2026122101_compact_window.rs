//! 自動壓縮改以 token 數為準：刪除每個 Agent 的 `compact` 百分比 (`1..=100`，改用預設的容量)，
//! `compact_tokens` 低於 100000 的改成 100000 (Claude Code 本來就把低於 100k 的值當成 100k，行為不變)。
//!
//! 不放寬權限，自動套用。`compact = 0` (關閉) 與型別不符的值不動，交給設定檢查。

use super::{Migration, Outcome};
use crate::error::Result;
use toml::{Table, Value};

pub const MIGRATION: Migration = Migration {
    id: 2026122101,
    name: "compact_window",
    run,
    fail_closed: super::no_fail_closed,
};

/// `compact_tokens` 的下限 (同 `agents::COMPACT_TOKENS`；遷移固定當時的值，不跟著常數變)
const MIN_TOKENS: i64 = 100_000;

fn run(table: &mut Table, _env: &crate::migrations::Env) -> Result<Outcome> {
    let Some(agents) = table.get_mut("agents").and_then(Value::as_table_mut) else {
        return Ok(Outcome::Applied);
    };
    for a in agents.iter_mut().filter_map(|(_, a)| a.as_table_mut()) {
        if a.get("compact")
            .and_then(Value::as_integer)
            .is_some_and(|c| (1..=100).contains(&c))
        {
            a.remove("compact");
        }
        if let Some(t) = a.get_mut("compact_tokens")
            && t.as_integer().is_some_and(|n| (0..MIN_TOKENS).contains(&n))
        {
            *t = Value::Integer(MIN_TOKENS);
        }
    }
    Ok(Outcome::Applied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentages_are_removed_and_small_windows_raised() {
        let mut t: Table = "[agents.a]\nenvironment = \"default\"\ncompact = 50\ncompact_tokens = 60000\n\n\
                            [agents.b]\nenvironment = \"default\"\ncompact = 0\ncompact_tokens = 20000\n\n\
                            [agents.c]\nenvironment = \"default\"\ncompact = 100\ncompact_tokens = 150000\n\n\
                            [agents.d]\nenvironment = \"default\"\ncompact_tokens = 100000\n"
            .parse()
            .unwrap();
        assert_eq!(
            run(&mut t, &crate::migrations::Env::new(false)).unwrap(),
            Outcome::Applied
        );
        let get = |n: &str, k: &str| t["agents"][n].get(k).and_then(Value::as_integer);
        assert_eq!((get("a", "compact"), get("a", "compact_tokens")), (None, Some(100_000)));
        // 關閉 (0) 保留
        assert_eq!(
            (get("b", "compact"), get("b", "compact_tokens")),
            (Some(0), Some(100_000))
        );
        assert_eq!((get("c", "compact"), get("c", "compact_tokens")), (None, Some(150_000)));
        assert_eq!((get("d", "compact"), get("d", "compact_tokens")), (None, Some(100_000)));
        crate::config::Config::parse(&t.to_string()).unwrap();
    }

    #[test]
    fn malformed_values_are_left_for_the_check() {
        // 範圍外、負數、字串：不動 (設定檢查拒絕，不默默改掉)
        let mut t: Table =
            "[agents.a]\ncompact = 300\ncompact_tokens = -1\n\n[agents.b]\ncompact = \"50\"\ncompact_tokens = \"1\"\n"
                .parse()
                .unwrap();
        let before = t.clone();
        run(&mut t, &crate::migrations::Env::new(false)).unwrap();
        assert_eq!(t, before);
        // 沒有 Agent：不變
        let mut empty = Table::new();
        run(&mut empty, &crate::migrations::Env::new(false)).unwrap();
        assert!(empty.is_empty());
    }
}
