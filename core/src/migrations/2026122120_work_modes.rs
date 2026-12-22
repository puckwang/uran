//! 工作模式：`coordinates` 不是空的 Agent 開指揮 (`modes = ["coordinate"]`)，清單保留 (範圍為勾選的 Agent)；
//! 其他 Agent 不加 `modes` (只有對話)。所有 Agent 的任務佇列都關閉 (要自動接單時自己開)。
//!
//! 不放寬權限 (原本能指揮的仍只能指揮同一批，多出的只有指揮自己的 Thread；任務佇列關閉是收緊)，自動套用。

use super::{Migration, Outcome};
use crate::error::Result;
use toml::Table;

pub const MIGRATION: Migration = Migration {
    id: 2026122120,
    name: "work_modes",
    run,
    fail_closed: super::no_fail_closed,
};

fn run(table: &mut Table, _env: &crate::migrations::Env) -> Result<Outcome> {
    if let Some(agents) = table.get_mut("agents").and_then(toml::Value::as_table_mut) {
        for a in agents.iter_mut().filter_map(|(_, a)| a.as_table_mut()) {
            let coordinates = a
                .get("coordinates")
                .and_then(toml::Value::as_array)
                .is_some_and(|c| !c.is_empty());
            if coordinates && !a.contains_key("modes") {
                a.insert(
                    "modes".into(),
                    toml::Value::Array(vec![toml::Value::String("coordinate".into())]),
                );
            }
        }
    }
    Ok(Outcome::Applied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinators_get_the_coordinate_mode() {
        let mut t: Table = "[agents.lead]\nenvironment = \"default\"\ncoordinates = [\"a\"]\n\n\
                            [agents.a]\nmodel = \"opus\"\n\n[agents.b]\ncoordinates = []\n"
            .parse()
            .unwrap();
        assert_eq!(
            run(&mut t, &crate::migrations::Env::new(false)).unwrap(),
            Outcome::Applied
        );
        let agents = t["agents"].as_table().unwrap();
        assert_eq!(
            agents["lead"]["modes"].as_array().unwrap(),
            &vec![toml::Value::String("coordinate".into())]
        );
        assert_eq!(agents["lead"]["coordinates"].as_array().unwrap().len(), 1);
        assert!(!agents["a"].as_table().unwrap().contains_key("modes"));
        assert!(!agents["b"].as_table().unwrap().contains_key("modes"));
        let cfg = crate::config::Config::parse(&t.to_string()).unwrap();
        assert!(cfg.agents["lead"].coordinates_on() && !cfg.agents["lead"].tasks_on());
        assert!(cfg.agents["lead"].may_coordinate("lead", "a") && cfg.agents["lead"].may_coordinate("lead", "lead"));
        assert!(!cfg.agents["a"].coordinates_on() && !crate::agents::any_tasks(&cfg.agents));
        // agents 不是 table、Agent 不是 table、沒有 agents：不改
        for odd in ["agents = 1\n", "[agents]\na = 1\n", "[gitlab]\n"] {
            let mut o: Table = odd.parse().unwrap();
            let before = o.clone();
            run(&mut o, &crate::migrations::Env::new(false)).unwrap();
            assert_eq!(o, before, "{odd}");
        }
    }
}
