//! 舊版的 `gitlab.projects` (數字 id) 與 `gitlab.authors`：轉成 `gitlab.mr`／`gitlab.issue` 的專案與 `trusted_users`
//! (新欄位已有值時不覆蓋)。範圍與舊版相同，不放寬。

use super::{Migration, Outcome};
use crate::error::{Error, Result};

pub const MIGRATION: Migration = Migration {
    id: 2026111501,
    name: "gitlab_scope_by_kind",
    run,
    fail_closed: super::no_fail_closed,
};

fn run(t: &mut toml::Table, _env: &crate::migrations::Env) -> Result<Outcome> {
    let Some(toml::Value::Table(g)) = t.get_mut("gitlab") else {
        return Ok(Outcome::Applied);
    };
    let bad = |k: &str| Error::new(format!("settings.toml: gitlab.{k} has an unexpected type"));
    // 已是新格式 (有 `[gitlab.allow]`，或專案含路徑)：`projects` 不是舊版的欄位
    let legacy = !g.contains_key("allow")
        && g.get("projects")
            .and_then(toml::Value::as_array)
            .is_some_and(|a| a.iter().all(toml::Value::is_integer));
    if !legacy {
        return Ok(Outcome::Applied);
    }
    if let Some(projects) = g.remove("projects") {
        let ids = projects.as_array().ok_or_else(|| bad("projects"))?.clone();
        if !ids.is_empty() {
            for kind in ["mr", "issue"] {
                let scope = g
                    .entry(kind)
                    .or_insert_with(|| toml::Value::Table(toml::Table::new()))
                    .as_table_mut()
                    .ok_or_else(|| bad(kind))?;
                let empty = |k: &str| {
                    scope
                        .get(k)
                        .and_then(toml::Value::as_array)
                        .is_none_or(|a| a.is_empty())
                };
                if empty("projects") && empty("groups") {
                    scope.insert("projects".into(), toml::Value::Array(ids.clone()));
                }
            }
        }
    }
    if let Some(authors) = g.remove("authors") {
        let trusted_empty = g
            .get("trusted_users")
            .and_then(toml::Value::as_array)
            .is_none_or(|a| a.is_empty());
        if trusted_empty {
            g.insert("trusted_users".into(), authors);
        }
    }
    Ok(Outcome::Applied)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_on(text: &str) -> toml::Table {
        let mut t: toml::Table = toml::from_str(text).unwrap();
        assert_eq!(
            run(&mut t, &crate::migrations::Env::new(false)).unwrap(),
            Outcome::Applied
        );
        t
    }

    #[test]
    fn projects_and_authors_move_to_the_new_fields() {
        let t = run_on("[gitlab]\nprojects = [7]\nauthors = [\"alice\"]\n");
        let g = t["gitlab"].as_table().unwrap();
        assert_eq!(g["mr"]["projects"].as_array().unwrap()[0].as_integer(), Some(7));
        assert_eq!(g["issue"]["projects"].as_array().unwrap()[0].as_integer(), Some(7));
        assert_eq!(g["trusted_users"].as_array().unwrap()[0].as_str(), Some("alice"));
        assert!(!g.contains_key("projects") && !g.contains_key("authors"));
        // 新欄位已有值：不覆蓋
        let t = run_on(
            "[gitlab]\nprojects = [7]\nauthors = [\"alice\"]\ntrusted_users = [\"bob\"]\n[gitlab.mr]\ngroups = [\"team\"]\n",
        );
        let g = t["gitlab"].as_table().unwrap();
        assert!(g["mr"].get("projects").is_none());
        assert_eq!(g["issue"]["projects"].as_array().unwrap().len(), 1);
        assert_eq!(g["trusted_users"].as_array().unwrap()[0].as_str(), Some("bob"));
        // 新格式 (手寫、沒有 config_version)：不動
        for new in [
            "[gitlab]\nprojects = [\"team/app\"]\n",
            "[gitlab]\nprojects = [7]\n[gitlab.allow]\napprove = true\n",
        ] {
            let t = run_on(new);
            assert_eq!(t, toml::from_str::<toml::Table>(new).unwrap(), "{new}");
        }
        // 沒有 gitlab：不變
        assert_eq!(run_on("[agent]\nmemory = \"4g\"\n").len(), 1);
    }
}
