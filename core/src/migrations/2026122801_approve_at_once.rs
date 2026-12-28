//! 代核准的等待預設由 30 秒改為立即生效：WebUI 改過任何指揮的細項時，`agents.<名稱>.conduct` 會寫入每個欄位，
//! 所以存著的 30 多半是舊的預設，改成 0。分不出特意設的 30，要的人再調回來；其他數值不動。
//!
//! 縮短等待屬於放寬，由使用者核准 (`CHANGELOG.md` 的升級注意)，自動套用。

use super::{Env, Migration, Outcome};
use crate::error::Result;
use toml::{Table, Value};

pub const MIGRATION: Migration = Migration {
    id: 2026122801,
    name: "approve_at_once",
    run,
    fail_closed: super::no_fail_closed,
};

const OLD_DEFAULT: i64 = 30;

fn run(table: &mut Table, _: &Env) -> Result<Outcome> {
    let agents = table.get_mut("agents").and_then(Value::as_table_mut);
    for (_, a) in agents.into_iter().flatten() {
        if let Some(v) = a.get_mut("conduct").and_then(|c| c.get_mut("approve_delay"))
            && v.as_integer() == Some(OLD_DEFAULT)
        {
            *v = Value::Integer(0);
        }
    }
    Ok(Outcome::Applied)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn only_the_old_default_becomes_immediate() {
        let mut t: Table = "[agents.a.conduct]\nmax_threads = 7\napprove_delay = 30\n\
                            [agents.b.conduct]\napprove_delay = 31\n\
                            [agents.c.conduct]\napprove_delay = 0\n\
                            [agents.d.conduct]\nmax_threads = 9\n[agents.e]\n"
            .parse()
            .unwrap();
        assert_eq!(run(&mut t, &Env::new(false)).unwrap(), Outcome::Applied);
        let c = Config::from_current(t).unwrap();
        let delay = |n: &str| c.agents[n].conduct.approve_delay;
        assert_eq!(["a", "b", "c", "d", "e"].map(delay), [0, 31, 0, 0, 0]);
        assert_eq!(c.agents["a"].conduct.max_threads, 7);
        // 沒有 Agent、型別不對：不動 (型別由讀取設定時檢查)
        for s in [
            "",
            "agents = 1",
            "[agents.a]\nconduct = 1",
            "[agents.a.conduct]\napprove_delay = \"30\"",
        ] {
            let mut t: Table = s.parse().unwrap();
            let before = t.clone();
            run(&mut t, &Env::new(false)).unwrap();
            assert_eq!(t, before, "{s}");
        }
    }
}
