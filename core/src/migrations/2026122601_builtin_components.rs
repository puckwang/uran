//! .NET SDK 與 Playwright 的 Chromium 由 image 內建改成環境元件：現有的 Environment 自動加上，升級後照常可用
//! (core daemon 在背景安裝)。已選了那一種的不動；新的 Environment 不預設安裝。
//!
//! 不放寬權限 (原本就在 image 內)，自動套用。

use super::{Migration, Outcome};
use crate::error::Result;
use toml::{Table, Value};

pub const MIGRATION: Migration = Migration {
    id: 2026122601,
    name: "builtin_components",
    run,
    fail_closed: super::no_fail_closed,
};

/// 內建的 .NET 是 10.0；Playwright 跟著最新版
const BUILTIN: [(&str, &str); 2] = [("dotnet@", "dotnet@10.0"), ("playwright@", "playwright@1")];

fn run(table: &mut Table, _env: &crate::migrations::Env) -> Result<Outcome> {
    let Some(envs) = table
        .entry("environments")
        .or_insert_with(|| Value::Table(Table::new()))
        .as_table_mut()
    else {
        return Ok(Outcome::Applied);
    };
    // `default` 沒寫在檔案裡時也存在
    envs.entry(crate::agents::DEFAULT_ENV)
        .or_insert_with(|| Value::Table(Table::new()));
    for env in envs.iter_mut().filter_map(|(_, e)| e.as_table_mut()) {
        let Some(list) = env
            .entry("components")
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
        else {
            continue;
        };
        for (kind, component) in BUILTIN {
            let has = list.iter().any(|c| c.as_str().is_some_and(|c| c.starts_with(kind)));
            if !has && list.len() < uran_web_proto::MAX_COMPONENTS {
                list.push(Value::String(component.into()));
            }
        }
    }
    Ok(Outcome::Applied)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn components(text: &str) -> Vec<(String, Vec<String>)> {
        let mut t: Table = text.parse().unwrap();
        run(&mut t, &crate::migrations::Env::new(false)).unwrap();
        let cfg = crate::config::Config::parse(&t.to_string()).unwrap();
        cfg.environments
            .iter()
            .map(|(n, e)| (n.clone(), e.components.clone()))
            .collect()
    }

    #[test]
    fn existing_environments_keep_dotnet_and_chromium() {
        let both = ["dotnet@10.0", "playwright@1"].map(String::from).to_vec();
        assert_eq!(components(""), [("default".to_string(), both.clone())]);
        // 其他欄位不變；已選了 .NET 的只加 Playwright，順序不變
        let got = components(
            "[environments.web]\nslot = 1\ncomponents = [\"node@26\", \"dotnet@8.0\"]\n\n[environments.plain]\nslot = 2\n",
        );
        assert_eq!(
            got,
            [
                ("default".to_string(), both.clone()),
                ("plain".to_string(), both),
                (
                    "web".to_string(),
                    ["node@26", "dotnet@8.0", "playwright@1"].map(String::from).to_vec()
                ),
            ]
        );
        // 已滿：不超過上限
        let full: Vec<String> = (1..=uran_web_proto::MAX_COMPONENTS)
            .map(|i| format!("\"node@{i}\""))
            .collect();
        let got = components(&format!("[environments.default]\ncomponents = [{}]\n", full.join(",")));
        assert_eq!(got[0].1.len(), uran_web_proto::MAX_COMPONENTS);
        // 不是 table、不是清單：不改
        for odd in ["environments = 1\n", "[environments.default]\ncomponents = 1\n"] {
            let mut o: Table = odd.parse().unwrap();
            let before = o.clone();
            run(&mut o, &crate::migrations::Env::new(false)).unwrap();
            assert_eq!(o, before, "{odd}");
        }
    }
}
