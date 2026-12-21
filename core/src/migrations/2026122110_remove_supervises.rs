//! 移除 Supervisor：刪除每個 Agent 的 `[agents.<名稱>] supervises`。
//!
//! 不放寬權限 (supervisor 不再能看被監督 Agent 的任務與 tool 使用、送建議)，自動套用。

use super::{Migration, Outcome};
use crate::error::Result;
use toml::Table;

pub const MIGRATION: Migration = Migration {
    id: 2026122110,
    name: "remove_supervises",
    run,
    fail_closed: super::no_fail_closed,
};

fn run(table: &mut Table, _env: &crate::migrations::Env) -> Result<Outcome> {
    if let Some(agents) = table.get_mut("agents").and_then(toml::Value::as_table_mut) {
        for a in agents.iter_mut().filter_map(|(_, a)| a.as_table_mut()) {
            a.remove("supervises");
        }
    }
    Ok(Outcome::Applied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supervises_is_removed() {
        let mut t: Table = "[agents.lead]\nenvironment = \"default\"\nsupervises = [\"a\"]\ncoordinates = [\"a\"]\n\n\
                            [agents.a]\nmodel = \"opus\"\n"
            .parse()
            .unwrap();
        assert_eq!(
            run(&mut t, &crate::migrations::Env::new(false)).unwrap(),
            Outcome::Applied
        );
        let out = t.to_string();
        assert!(!out.contains("supervises"), "{out}");
        assert!(
            out.contains("coordinates = [\"a\"]") && out.contains("model = \"opus\""),
            "{out}"
        );
        crate::config::Config::parse(&out).unwrap();
        // agents 不是 table、Agent 不是 table、沒有 agents：不改
        for odd in ["agents = 1\n", "[agents]\na = 1\n", "[gitlab]\n"] {
            let mut o: Table = odd.parse().unwrap();
            let before = o.clone();
            run(&mut o, &crate::migrations::Env::new(false)).unwrap();
            assert_eq!(o, before, "{odd}");
        }
    }
}
