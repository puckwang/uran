//! 主對話每回合的代核准預設由 5 筆改為不限 (`0`)，每小時的喚醒由 12 次改為 60 次：WebUI 改過任何指揮的細項時，
//! `agents.<名稱>.conduct` 會寫入每個欄位，所以存著的 5、12 多半是舊的預設，改成新的。分不出特意設的，要的人再調回來；
//! 其他數值不動。
//!
//! 提高上限屬於放寬，由使用者核准 (`CHANGELOG.md` 的升級注意)，自動套用。

use super::{Env, Migration, Outcome};
use crate::error::Result;
use toml::{Table, Value};

pub const MIGRATION: Migration = Migration {
    id: 2026123101,
    name: "looser_coordinator",
    run,
    fail_closed: super::no_fail_closed,
};

/// (欄位, 舊的預設, 新的預設)
const DEFAULTS: [(&str, i64, i64); 2] = [("approve_per_turn", 5, 0), ("wakes_per_hour", 12, 60)];

fn run(table: &mut Table, _: &Env) -> Result<Outcome> {
    let agents = table.get_mut("agents").and_then(Value::as_table_mut);
    for (_, a) in agents.into_iter().flatten() {
        for (key, old, new) in DEFAULTS {
            if let Some(v) = a.get_mut("conduct").and_then(|c| c.get_mut(key))
                && v.as_integer() == Some(old)
            {
                *v = Value::Integer(new);
            }
        }
    }
    Ok(Outcome::Applied)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn only_the_old_defaults_change() {
        let mut t: Table = "[agents.a.conduct]\nmax_threads = 7\napprove_per_turn = 5\nwakes_per_hour = 12\n\
                            [agents.b.conduct]\napprove_per_turn = 6\nwakes_per_hour = 13\n\
                            [agents.c.conduct]\napprove_per_turn = 12\nwakes_per_hour = 5\n\
                            [agents.d.conduct]\nmax_threads = 9\n[agents.e]\n"
            .parse()
            .unwrap();
        assert_eq!(run(&mut t, &Env::new(false)).unwrap(), Outcome::Applied);
        let c = Config::from_current(t).unwrap();
        let n = |a: &str| (c.agents[a].conduct.approve_per_turn, c.agents[a].conduct.wakes_per_hour);
        assert_eq!(
            ["a", "b", "c", "d", "e"].map(n),
            [(0, 60), (6, 13), (12, 5), (0, 60), (0, 60)]
        );
        assert_eq!(c.agents["a"].conduct.max_threads, 7);
        // 沒有 Agent、型別不對：不動 (型別由讀取設定時檢查)
        for s in [
            "",
            "agents = 1",
            "[agents.a]\nconduct = 1",
            "[agents.a.conduct]\napprove_per_turn = \"5\"\nwakes_per_hour = \"12\"",
        ] {
            let mut t: Table = s.parse().unwrap();
            let before = t.clone();
            run(&mut t, &Env::new(false)).unwrap();
            assert_eq!(t, before, "{s}");
        }
    }
}
