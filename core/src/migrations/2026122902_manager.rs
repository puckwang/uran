//! 這台的設定跟著的那台電腦，還沒有名稱時取名為 `manager` (同 `uran host allow` 的預設)。已經有名稱的不改。

use super::{Env, Migration, Outcome};
use crate::error::Result;
use crate::hosts::MANAGER;
use toml::{Table, Value};

pub const MIGRATION: Migration = Migration {
    id: 2026122902,
    name: "manager",
    run,
    fail_closed: super::no_fail_closed,
};

fn run(table: &mut Table, _: &Env) -> Result<Outcome> {
    let used = table
        .get("hosts")
        .and_then(Value::as_table)
        .is_some_and(|h| h.contains_key(MANAGER));
    let Some(access) = table.get_mut("host_access").and_then(Value::as_table_mut) else {
        return Ok(Outcome::Applied);
    };
    let Some(key) = access.get("follows").and_then(Value::as_str).map(String::from) else {
        return Ok(Outcome::Applied);
    };
    let names = access
        .entry("names")
        .or_insert_with(|| Value::Table(Table::new()))
        .as_table_mut();
    // 格式不對的不動，由讀取設定時檢查
    if let Some(names) = names
        && !used
        && !names.contains_key(&key)
        && !names.values().any(|n| n.as_str() == Some(MANAGER))
    {
        names.insert(key, MANAGER.into());
    }
    Ok(Outcome::Applied)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(s: &str) -> Table {
        let mut t: Table = s.parse().unwrap();
        assert_eq!(run(&mut t, &Env::new(false)).unwrap(), Outcome::Applied);
        t
    }

    #[test]
    fn only_an_unnamed_leader_gets_the_name() {
        let t = after("[host_access]\nenabled = true\nfollows = \"SHA256:a\"\n");
        assert_eq!(t["host_access"]["names"]["SHA256:a"].as_str(), Some("manager"));
        for same in [
            "",
            "[host_access]\nenabled = true\n",
            "[host_access]\nfollows = \"SHA256:a\"\nnames = { \"SHA256:a\" = \"laptop\" }\n",
            "[host_access]\nfollows = \"SHA256:a\"\nnames = { \"SHA256:b\" = \"manager\" }\n",
            "[host_access]\nfollows = \"SHA256:a\"\nnames = 3\n",
        ] {
            assert_eq!(after(same), same.parse::<Table>().unwrap(), "{same}");
        }
        let t = after("[hosts.manager]\ndestination = \"a@b:22\"\n[host_access]\nfollows = \"SHA256:a\"\n");
        assert!(
            t["host_access"]
                .get("names")
                .is_none_or(|n| n.as_table().unwrap().is_empty())
        );
    }
}
