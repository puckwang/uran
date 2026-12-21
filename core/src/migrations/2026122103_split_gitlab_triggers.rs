//! 拆開 GitLab 的觸發者 (`gitlab.trigger_users`) 與信任的使用者 (`gitlab.trusted_users`)。
//!
//! 舊版的 `trusted_users` 同時決定誰能觸發任務與誰寫的內容可信；新版只決定後者。不保留舊行為：
//! 觸發者一律為空 (升級後沒有人能觸發，需自己以 `uran config set gitlab.trigger_users ... --yes` 設定)，
//! `trusted_users` (含 `[gitlab.mr]`、`[gitlab.issue]` 的) 保持原樣。只收緊，自動套用。

use super::{Migration, Outcome};
use crate::error::Result;
use toml::Table;

pub const MIGRATION: Migration = Migration {
    id: 2026122103,
    name: "split_gitlab_triggers",
    run,
    fail_closed: super::no_fail_closed,
};

fn run(table: &mut Table, _env: &crate::migrations::Env) -> Result<Outcome> {
    if let Some(gitlab) = table.get_mut("gitlab").and_then(toml::Value::as_table_mut) {
        gitlab.insert("trigger_users".into(), toml::Value::Array(Vec::new()));
        for kind in ["mr", "issue"] {
            if let Some(t) = gitlab.get_mut(kind).and_then(toml::Value::as_table_mut) {
                t.remove("trigger_users");
            }
        }
    }
    Ok(Outcome::Applied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_can_trigger_after_the_split() {
        let mut t: Table = "[gitlab]\nenabled = true\nurl = \"https://gitlab.example.com\"\nbot_username = \"bot\"\n\
                            groups = [\"team\"]\ntrusted_users = [\"alice\", \"bob\"]\n\n\
                            [gitlab.mr]\ntrusted_users = [\"carol\"]\n\n[gitlab.issue]\ntrusted_users = []\n"
            .parse()
            .unwrap();
        assert_eq!(
            run(&mut t, &crate::migrations::Env::new(false)).unwrap(),
            Outcome::Applied
        );
        let cfg = crate::config::Config::parse(&t.to_string()).unwrap();
        let g = &cfg.gitlab;
        assert!(g.enabled, "GitLab stays on");
        assert!(g.trigger_users.is_empty() && g.mr.trigger_users.is_none() && g.issue.trigger_users.is_none());
        for (kind, user) in [("mr", "alice"), ("mr", "carol"), ("issue", "alice"), ("issue", "bob")] {
            assert!(!g.can_trigger(kind, user), "{kind} {user}");
        }
        // 信任的使用者保持原樣 (內容仍可信)
        assert_eq!(g.trusted_users, ["alice", "bob"]);
        assert_eq!(g.mr.trusted_users.as_deref(), Some(&["carol".to_string()][..]));
        assert!(g.trusted_for("mr", "carol") && !g.trusted_for("mr", "alice") && !g.trusted_for("issue", "bob"));
        // 沒有 GitLab 設定：不新增
        let mut empty: Table = "[agent]\nmemory = \"4g\"\n".parse().unwrap();
        run(&mut empty, &crate::migrations::Env::new(false)).unwrap();
        assert!(!empty.contains_key("gitlab"));
    }
}
