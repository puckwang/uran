//! `agents.<名稱>` 的 `coordinates`、`handoff_to` 與 `web.new_chat_agent`：其他主機的 Agent 由 `<主機>/<Agent>` 改寫成 `<主機>:<Agent>`。對象不變。

use super::{Env, Migration, Outcome};
use crate::agents::{far_name, valid_name};
use crate::error::Result;
use toml::{Table, Value};

pub const MIGRATION: Migration = Migration {
    id: 2026122901,
    name: "far_names",
    run,
    fail_closed: super::no_fail_closed,
};

fn run(table: &mut Table, _: &Env) -> Result<Outcome> {
    let agents = table.get_mut("agents").and_then(Value::as_table_mut);
    for (_, a) in agents.into_iter().flatten() {
        for field in ["coordinates", "handoff_to"] {
            let list = a.get_mut(field).and_then(Value::as_array_mut);
            list.into_iter().flatten().for_each(rewrite);
        }
    }
    let web = table.get_mut("web").and_then(Value::as_table_mut);
    if let Some(v) = web.and_then(|w| w.get_mut("new_chat_agent")) {
        rewrite(v);
    }
    Ok(Outcome::Applied)
}

/// 格式不對的不動，由讀取設定時檢查
fn rewrite(v: &mut Value) {
    let new = v
        .as_str()
        .and_then(|s| s.split_once('/'))
        .filter(|(host, agent)| valid_name(host) && valid_name(agent))
        .map(|(host, agent)| far_name(host, agent));
    if let Some(new) = new {
        *v = Value::String(new);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_agents_on_other_hosts_are_rewritten() {
        let mut t: Table = "[agents.a]\ncoordinates = [\"*\", \"vm/dev\", \"dev\"]\nhandoff_to = [\"lab/main\"]\n\
                            directory = \"x/y\"\n[agents.b]\ncoordinates = [\"vm/../dev\", \"a/b/c\", \"VM/dev\", \"/x\", 3]\n\
                            [agents.c]\ncoordinates = \"vm/dev\"\n"
            .parse()
            .unwrap();
        assert_eq!(run(&mut t, &Env::new(false)).unwrap(), Outcome::Applied);
        let want: Table = "[agents.a]\ncoordinates = [\"*\", \"vm:dev\", \"dev\"]\nhandoff_to = [\"lab:main\"]\n\
                           directory = \"x/y\"\n[agents.b]\ncoordinates = [\"vm/../dev\", \"a/b/c\", \"VM/dev\", \"/x\", 3]\n\
                           [agents.c]\ncoordinates = \"vm/dev\"\n"
            .parse()
            .unwrap();
        assert_eq!(t, want);
        let once = t.clone();
        run(&mut t, &Env::new(false)).unwrap();
        assert_eq!(t, once);
    }

    #[test]
    fn the_agent_of_a_new_chat_is_rewritten() {
        for (old, new) in [("vm/dev", "vm:dev"), ("dev", "dev"), ("", ""), ("a/b/c", "a/b/c")] {
            let mut t: Table = format!("[web]\nnew_chat_agent = \"{old}\"\n").parse().unwrap();
            run(&mut t, &Env::new(false)).unwrap();
            assert_eq!(t["web"]["new_chat_agent"].as_str(), Some(new));
        }
    }
}
