//! GitLab 改成一組範圍 (`gitlab.projects`、`gitlab.groups`) 與能力開關 (`[gitlab.allow]`)。
//!
//! | 舊 | 新 |
//! |---|---|
//! | `gitlab.mr`／`gitlab.issue` 的 `projects`、`groups` | `gitlab.projects`、`gitlab.groups` (聯集) |
//! | `gitlab.mr.mode = "off"`／`gitlab.issue.mode = "off"` | `allow.review_mr`／`allow.process_issue = false` |
//! | `gitlab.mr.allow_approve` | `allow.approve` |
//! | 沒有設定 `label` (舊版預設不用) | `label = ""` (維持關閉；新版預設是 `ai-review`／`ai-task`) |
//! | (舊版沒有 clone) | `allow.clone = false` (新安裝預設開啟；升級者需 `--yes` 開啟) |
//!
//! 合併不放寬時自動套用：兩類的範圍相同，或其中一類沒有範圍 (該類的開關設為 false，行為不變)。
//! 兩類都有範圍但不同時，合併會讓原本只在其中一類的專案也能做另一類的事 (例如 push)：需要使用者確認；
//! 未確認時停用 GitLab (fail closed)。

use super::{Migration, Outcome};
use crate::error::{Error, Result};
use toml::{Table, Value};

pub const MIGRATION: Migration = Migration {
    id: 2026120101,
    name: "gitlab_single_scope",
    run,
    fail_closed,
};

/// 一類的舊設定：(範圍, 是否處理)
struct Kind {
    projects: Vec<Value>,
    groups: Vec<Value>,
    on: bool,
}

fn take_kind(g: &mut Table, name: &str) -> Result<Kind> {
    let bad = |k: &str| Error::new(format!("settings.toml: gitlab.{name}.{k} has an unexpected type"));
    let Some(t) = g.get_mut(name) else {
        return Ok(Kind {
            projects: vec![],
            groups: vec![],
            on: true,
        });
    };
    let t = t.as_table_mut().ok_or_else(|| bad(""))?;
    let mut list = |k: &str| -> Result<Vec<Value>> {
        match t.remove(k) {
            None => Ok(vec![]),
            Some(Value::Array(a)) => Ok(a),
            Some(_) => Err(bad(k)),
        }
    };
    let (projects, groups) = (list("projects")?, list("groups")?);
    // 舊版 MR 與 Issue 共用同一個結構，存檔時 Issue 也寫出 `allow_approve = false` (Issue 不允許 true)
    if name == "issue" {
        match t.remove("allow_approve") {
            None | Some(Value::Boolean(false)) => {}
            Some(Value::Boolean(true)) => {
                return Err(Error::new(
                    "settings.toml: gitlab.issue.allow_approve is only for merge requests; remove it",
                ));
            }
            Some(_) => return Err(bad("allow_approve")),
        }
    }
    let on = match t.remove("mode") {
        None => true,
        Some(Value::String(m)) if m == "off" || m == "mention" => m != "off",
        Some(_) => return Err(bad("mode")),
    };
    // 舊版沒有 label 時不用 label 觸發：明確寫成空字串，避免新版的預設值開啟它
    if !t.contains_key("label") {
        t.insert("label".into(), Value::String(String::new()));
    }
    Ok(Kind { projects, groups, on })
}

/// 比對用的鍵：id 原樣、路徑不分大小寫
fn key(v: &Value) -> String {
    match v {
        Value::String(s) => s.to_ascii_lowercase(),
        other => other.to_string(),
    }
}

fn union(a: &[Value], b: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for v in a.iter().chain(b) {
        if !out.iter().any(|x| key(x) == key(v)) {
            out.push(v.clone());
        }
    }
    out
}

fn same(a: &[Value], b: &[Value]) -> bool {
    let set = |x: &[Value]| x.iter().map(key).collect::<std::collections::BTreeSet<_>>();
    set(a) == set(b)
}

/// 轉換；`allow_union` 為 false 且兩類範圍不同時回傳 `None` (需確認)。
fn convert(t: &mut Table, allow_union: bool) -> Result<Option<()>> {
    let Some(Value::Table(g)) = t.get_mut("gitlab") else {
        return Ok(Some(()));
    };
    // 已是新格式 (例如手動改過)：舊欄位都不在就不動
    let old_shape = ["mr", "issue"].iter().any(|k| {
        g.get(*k).and_then(Value::as_table).is_some_and(|s| {
            ["projects", "groups", "mode", "allow_approve"]
                .iter()
                .any(|f| s.contains_key(*f))
        })
    });
    if !old_shape {
        return Ok(Some(()));
    }
    let approve = match g
        .get_mut("mr")
        .and_then(Value::as_table_mut)
        .and_then(|m| m.remove("allow_approve"))
    {
        None => false,
        Some(Value::Boolean(b)) => b,
        Some(_) => {
            return Err(Error::new(
                "settings.toml: gitlab.mr.allow_approve has an unexpected type",
            ));
        }
    };
    let mr = take_kind(g, "mr")?;
    let issue = take_kind(g, "issue")?;
    // 關閉的類型視為沒有範圍
    let scope = |k: &Kind| {
        if k.on {
            (k.projects.clone(), k.groups.clone())
        } else {
            (vec![], vec![])
        }
    };
    let (mp, mg) = scope(&mr);
    let (ip, ig) = scope(&issue);
    let m_empty = mp.is_empty() && mg.is_empty();
    let i_empty = ip.is_empty() && ig.is_empty();
    let compatible = m_empty || i_empty || (same(&mp, &ip) && same(&mg, &ig));
    if !compatible && !allow_union {
        return Ok(None);
    }
    g.insert("projects".into(), Value::Array(union(&mp, &ip)));
    g.insert("groups".into(), Value::Array(union(&mg, &ig)));
    let allow = g
        .entry("allow")
        .or_insert_with(|| Value::Table(Table::new()))
        .as_table_mut()
        .ok_or_else(|| Error::new("settings.toml: gitlab.allow has an unexpected type"))?;
    allow.insert("review_mr".into(), Value::Boolean(mr.on && !m_empty));
    allow.insert("process_issue".into(), Value::Boolean(issue.on && !i_empty));
    allow.insert("approve".into(), Value::Boolean(approve));
    // clone (與之後的 push、開 MR) 可用在範圍內任一專案，不需要 GitLab 上的觸發：升級時一律關閉，
    // 由使用者以 `uran config set gitlab.allow.clone true --yes` 開啟 (新安裝的預設仍是開啟)
    allow.insert("clone".into(), Value::Boolean(false));
    Ok(Some(()))
}

fn run(t: &mut Table, env: &crate::migrations::Env) -> Result<Outcome> {
    let mut next = t.clone();
    match convert(&mut next, env.confirmed)? {
        Some(()) => {
            *t = next;
            Ok(Outcome::Applied)
        }
        None => Ok(Outcome::NeedsConfirm(
            "gitlab.mr and gitlab.issue have different projects or groups. They become one scope \
             (gitlab.projects, gitlab.groups); projects that were only in one of them can then be used \
             for everything gitlab.allow permits (for example push and create_mr)."
                .into(),
        )),
    }
}

/// 未確認：以聯集轉換 (讓設定讀得進來) 但停用 GitLab。
fn fail_closed(t: &mut Table) {
    if convert(t, true).is_err() {
        t.remove("gitlab");
        return;
    }
    if let Some(Value::Table(g)) = t.get_mut("gitlab") {
        g.insert("enabled".into(), Value::Boolean(false));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Table {
        toml::from_str(s).unwrap()
    }

    fn gl(t: &Table) -> &Table {
        t["gitlab"].as_table().unwrap()
    }

    fn strs(v: &Value) -> Vec<String> {
        v.as_array().unwrap().iter().map(key).collect()
    }

    #[test]
    fn same_scopes_are_merged_without_asking() {
        let mut t = parse(
            "[gitlab]\nenabled = true\n[gitlab.mr]\nprojects = [7, \"Team/App\"]\nallow_approve = true\n\
             [gitlab.issue]\nprojects = [\"team/app\", 7]\nlabel = \"ai-task\"\n",
        );
        assert_eq!(
            run(&mut t, &crate::migrations::Env::new(false)).unwrap(),
            Outcome::Applied
        );
        let g = gl(&t);
        assert_eq!(strs(&g["projects"]), ["7", "team/app"]);
        assert_eq!(g["allow"]["approve"].as_bool(), Some(true));
        assert_eq!(g["allow"]["review_mr"].as_bool(), Some(true));
        assert_eq!(g["allow"]["process_issue"].as_bool(), Some(true));
        // 沒設 label：寫成空字串 (維持關閉)；有設的保留
        assert_eq!(g["mr"]["label"].as_str(), Some(""));
        assert_eq!(g["issue"]["label"].as_str(), Some("ai-task"));
        for k in ["projects", "groups", "mode", "allow_approve"] {
            assert!(!g["mr"].as_table().unwrap().contains_key(k), "{k}");
        }
        assert_eq!(g["enabled"].as_bool(), Some(true));
    }

    /// 舊版 `uran config set` 實際存出的檔案 (MR 與 Issue 共用結構：每個欄位都寫出，Issue 也有 `allow_approve`)
    #[test]
    fn files_saved_by_the_old_version_load() {
        let old = "config_version = 2026111501\n\
            [gitlab]\nenabled = true\nurl = \"https://gitlab.example.com\"\ntrusted_users = [\"alice\"]\n\
            bot_username = \"uran-bot\"\nbranch_prefix = \"uran/\"\npoll_interval = 60\ncomment_visibility = \"internal\"\n\
            [gitlab.mr]\nprojects = [\"team/app\"]\ngroups = []\nmode = \"mention\"\nallow_untrusted_creators = false\nallow_approve = false\n\
            [gitlab.issue]\nprojects = [\"team/app\"]\ngroups = []\nmode = \"mention\"\nallow_untrusted_creators = false\nallow_approve = false\n";
        let cfg = crate::config::Config::parse(old).unwrap_or_else(|e| panic!("{}", e.0));
        assert!(cfg.pending_migration.is_none());
        assert_eq!(cfg.gitlab.projects.len(), 1);
        assert!(!cfg.gitlab.allow.approve && !cfg.gitlab.allow.clone);
        // Issue 的 allow_approve = true (舊版本身就拒絕)：說明後拒絕；型別錯誤：拒絕
        for bad in ["allow_approve = true", "allow_approve = \"no\""] {
            let mut t = parse(&format!("[gitlab.issue]\nprojects = [8]\n{bad}\n"));
            assert!(run(&mut t, &crate::migrations::Env::new(false)).is_err(), "{bad}");
        }
    }

    #[test]
    fn one_empty_or_off_kind_keeps_behavior() {
        // 只有 MR 有範圍：Issue 關閉
        let mut t = parse("[gitlab]\n[gitlab.mr]\ngroups = [\"team\"]\n");
        assert_eq!(
            run(&mut t, &crate::migrations::Env::new(false)).unwrap(),
            Outcome::Applied
        );
        let g = gl(&t);
        assert_eq!(strs(&g["groups"]), ["team"]);
        assert_eq!(g["allow"]["review_mr"].as_bool(), Some(true));
        assert_eq!(g["allow"]["process_issue"].as_bool(), Some(false));
        // Issue 有範圍但 mode = off：視為沒有範圍，不併入
        let mut t = parse("[gitlab]\n[gitlab.mr]\nprojects = [7]\n[gitlab.issue]\nprojects = [8]\nmode = \"off\"\n");
        assert_eq!(
            run(&mut t, &crate::migrations::Env::new(false)).unwrap(),
            Outcome::Applied
        );
        let g = gl(&t);
        assert_eq!(strs(&g["projects"]), ["7"]);
        assert_eq!(g["allow"]["process_issue"].as_bool(), Some(false));
        assert_eq!(
            g["allow"]["clone"].as_bool(),
            Some(false),
            "upgrades never turn clone on"
        );
        // 只有 Issue 有範圍 (或 mr 關閉)、範圍相同：clone 一律關閉
        for old in [
            "[gitlab.mr]\ngroups = [\"team\"]\n[gitlab.issue]\ngroups = [\"Team\"]\n",
            "[gitlab.issue]\nprojects = [8]\n",
            "[gitlab.mr]\nprojects = [7]\nmode = \"off\"\n[gitlab.issue]\nprojects = [8]\n",
        ] {
            let mut t = parse(old);
            assert_eq!(
                run(&mut t, &crate::migrations::Env::new(false)).unwrap(),
                Outcome::Applied
            );
            let g = gl(&t);
            assert_eq!(g["allow"]["clone"].as_bool(), Some(false), "{old}");
        }
        // 沒有 gitlab、已是新格式：不動
        let mut t = parse("[agent]\nmemory = \"4g\"\n");
        assert_eq!(
            run(&mut t, &crate::migrations::Env::new(false)).unwrap(),
            Outcome::Applied
        );
        assert!(!t.contains_key("gitlab"));
        let new =
            "[gitlab]\nprojects = [7]\n[gitlab.allow]\npush = false\ncreate_mr = false\n[gitlab.mr]\nlabel = \"x\"\n";
        let mut t = parse(new);
        assert_eq!(
            run(&mut t, &crate::migrations::Env::new(false)).unwrap(),
            Outcome::Applied
        );
        assert_eq!(t, parse(new));
    }

    #[test]
    fn different_scopes_need_confirmation_and_fail_closed() {
        let old = "[gitlab]\nenabled = true\n[gitlab.mr]\nprojects = [7]\n[gitlab.issue]\nprojects = [8]\ngroups = [\"docs\"]\n";
        let mut t = parse(old);
        assert!(matches!(
            run(&mut t, &crate::migrations::Env::new(false)).unwrap(),
            Outcome::NeedsConfirm(_)
        ));
        assert_eq!(t, parse(old), "unchanged until confirmed");
        // fail closed：讀得進來，但 GitLab 停用
        let mut safe = parse(old);
        fail_closed(&mut safe);
        assert_eq!(gl(&safe)["enabled"].as_bool(), Some(false));
        // 確認後：聯集、兩類都開
        assert_eq!(
            run(&mut t, &crate::migrations::Env::new(true)).unwrap(),
            Outcome::Applied
        );
        let g = gl(&t);
        assert_eq!(strs(&g["projects"]), ["7", "8"]);
        assert_eq!(strs(&g["groups"]), ["docs"]);
        assert_eq!(g["allow"]["process_issue"].as_bool(), Some(true));
        assert_eq!(g["enabled"].as_bool(), Some(true));
        // 大小寫不同的同一個路徑視為相同；群組不同視為不同
        let mut t = parse("[gitlab.mr]\ngroups = [\"Team\"]\n[gitlab.issue]\ngroups = [\"team\"]\n");
        assert_eq!(
            run(&mut t, &crate::migrations::Env::new(false)).unwrap(),
            Outcome::Applied
        );
        let mut t = parse("[gitlab.mr]\ngroups = [\"team\"]\n[gitlab.issue]\ngroups = [\"team/sub\"]\n");
        assert!(matches!(
            run(&mut t, &crate::migrations::Env::new(false)).unwrap(),
            Outcome::NeedsConfirm(_)
        ));
    }

    #[test]
    fn wrong_types_are_refused() {
        for bad in [
            "[gitlab.mr]\nmode = \"all\"\n",
            "[gitlab.mr]\nprojects = 7\n",
            "[gitlab.mr]\nmode = 1\n",
            "[gitlab.mr]\nallow_approve = \"yes\"\n",
        ] {
            assert!(
                run(&mut parse(bad), &crate::migrations::Env::new(false)).is_err(),
                "{bad}"
            );
        }
    }
}
