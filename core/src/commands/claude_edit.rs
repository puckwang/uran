//! `uran agent --edit-claude`：在專用的編輯容器 (`agent-edit`) 內修改使用者層級的 Claude 設定。
//!
//! 1. `~/.uran/claude/` 檢查後複製到 staging (`~/.uran/claude-edit/claude/`)
//! 2. 啟動編輯容器 (staging 可寫，其餘與 agent 相同；空的 workspace；沒有 MCP server)，驗證掛載配置後開 session
//! 3. 結束後移除容器，staging 再檢查一次 ([`claude::check`])，顯示差異；改到 hook、權限、會執行程式的內容 (plugin 的 hook 與 MCP server、frontmatter 的 hooks；同 `uran claude add`) 等 ([`claude::risky_changes`])
//!    時需輸入 `yes`，其他變更 `y`；確認後以 [`claude::replace`] 取代，新的 session 生效
//!
//! 預設 (`ask`) 編輯容器的 managed-settings 讓 agent 改檔與執行指令前先詢問 ([`claude::edit_managed_settings`])。

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use serde_json::json;

use super::services::{self, Layout};
use super::{Context, agent};
use crate::audit::Audit;
use crate::claude;
use crate::error::{Error, Result};
use crate::home::{self, Home};
use crate::lock::{self, Lock};
use crate::{assets, process, sanitize};

pub const CONTAINER: &str = "uran-agent-edit";
const SERVICE: &str = "agent-edit";
/// 資料目錄下的工作目錄 (每次編輯前後整個移除)
const EDIT_DIR: &str = "claude-edit";
/// 同時只有一個編輯 session
const EDIT_LOCK: &str = "state/claude-edit.lock";
const MANAGED_SETTINGS: &str = "config/managed-settings.json";
const EDIT_MANAGED_SETTINGS: &str = "config/managed-settings.edit.json";
const EDIT_MANAGED_MCP: &str = "config/managed-mcp.edit.json";

/// 編輯容器的 `~/.claude/` 使用者設定 (可寫的複本)
pub fn staging_path(home: &Home) -> PathBuf {
    home.path(EDIT_DIR).join("claude")
}

/// 編輯容器的 `/workspace` (空的專用目錄：不讓 repo 內容影響設定的修改)
pub fn workspace_path(home: &Home) -> PathBuf {
    home.path(EDIT_DIR).join("workspace")
}

pub fn run(ctx: &Context, ask: bool) -> Result<ExitCode> {
    if !std::io::stdin().is_terminal() {
        return Err(Error::new(
            "uran agent --edit-claude needs a terminal (changes are reviewed and confirmed before they apply)",
        ));
    }
    let _edit = Lock::acquire_at(&ctx.path(EDIT_LOCK), "another `uran agent --edit-claude` is open")?;
    agent::prepare(ctx)?;
    let lock = Lock::wait_at(&ctx.path(lock::START_FILE), "another uran is starting services", 900)?;
    services::start_locked(ctx)?;
    // 編輯 session 也算 session：期間不重建 agent 容器、不停止系統
    let session = agent::Session::start(&ctx.path(home::STATE), "")?;
    let started = stage(ctx, ask).and_then(|before| start_container(ctx).map(|()| before));
    drop(lock);
    let before = match started {
        Ok(before) => before,
        Err(e) => {
            remove_container(ctx);
            let _ = assets::remove_tree(&ctx.home.path(EDIT_DIR));
            session.finish();
            return Err(e);
        }
    };
    if !ask {
        eprintln!(
            "[uran] --no-ask: the agent can change files without asking; review the changes before applying them"
        );
    }
    let status = process::status(&mut exec_command(ctx.engine()?, ctx.cfg.agent.telemetry));
    remove_container(ctx);
    session.finish();
    if let Err(e) = status {
        let _ = assets::remove_tree(&ctx.home.path(EDIT_DIR));
        return Err(e);
    }
    review(ctx, &before, confirm)?;
    Ok(ExitCode::SUCCESS)
}

/// staging、空的 workspace、編輯容器的 managed 設定。回傳目前的內容 (套用時比對是否被其他程序改過)。
fn stage(ctx: &Context, ask: bool) -> Result<Vec<(String, Vec<u8>)>> {
    let before = claude::read(&ctx.home)?;
    let root = ctx.home.path(EDIT_DIR);
    assets::remove_tree(&root)?;
    home::ensure_private_dir(&root)?;
    claude::write_tree(&staging_path(&ctx.home), &before)?;
    let ws = workspace_path(&ctx.home);
    std::fs::create_dir(&ws).map_err(|e| Error::io(ws.display(), e))?;
    agent::prepare_mountpoints(&ws)?;
    let build = ctx.home.build_dir();
    let base = std::fs::read_to_string(build.join(MANAGED_SETTINGS))
        .map_err(|e| Error::io(build.join(MANAGED_SETTINGS).display(), e))?;
    assets::write_file(
        &build,
        EDIT_MANAGED_SETTINGS,
        claude::edit_managed_settings(&base, ask)?.as_bytes(),
        false,
    )?;
    assets::write_file(&build, EDIT_MANAGED_MCP, b"{\n  \"mcpServers\": {}\n}\n", false)?;
    Ok(before)
}

/// 建立編輯容器並驗證掛載配置 (不符時移除容器，fail closed)。
fn start_container(ctx: &Context) -> Result<()> {
    process::run(
        ctx.compose_all()?
            .args(["up", "-d", "--no-build", "--no-deps", "--force-recreate", SERVICE]),
    )?;
    services::verify_mounts(ctx, CONTAINER, Layout::Edit)
}

fn remove_container(ctx: &Context) {
    let removed = ctx
        .compose_all()
        .map(|mut cmd| process::succeeds(cmd.args(["rm", "-s", "-f", SERVICE])))
        .unwrap_or(false);
    if !removed {
        eprintln!("[uran] warning: could not remove {CONTAINER}; `uran down` removes it");
    }
}

fn exec_command(engine: &crate::engine::Engine, telemetry: bool) -> Command {
    let mut cmd = engine.cli();
    cmd.args(["exec", "-it", "-w", "/workspace"]);
    cmd.arg("-e").arg("OTEL_RESOURCE_ATTRIBUTES=uran.project=claude-edit");
    cmd.arg(CONTAINER);
    if telemetry {
        cmd.args(agent::TELEMETRY_ON);
    }
    cmd.arg("claude");
    cmd
}

/// 結束後：檢查、顯示差異、確認、套用。沒有套用成功 (檢查失敗、設定已被別處改過、寫入失敗) 時保留修改後的複本
/// 給使用者 (下次編輯時才移除)；其他情形移除工作目錄。
fn review(ctx: &Context, before: &[(String, Vec<u8>)], confirm: impl FnOnce(&[String]) -> Result<bool>) -> Result<()> {
    let root = ctx.home.path(EDIT_DIR);
    let staging = staging_path(&ctx.home);
    let kept = |why: &str| {
        Error::new(format!(
            "{why} (the edited copy stays in {} until the next edit)",
            staging.display()
        ))
    };
    let after = claude::check(&staging).map_err(|e| kept(&format!("{}; nothing was applied", e.0)))?;
    let result = (|| {
        if after == before {
            println!("no changes");
            return Ok(());
        }
        print_changes(&root, "~/.uran/claude", before, &after)?;
        let risky = claude::risky_changes(before, &after);
        if !confirm(&risky)? {
            println!("discarded; ~/.uran/claude is unchanged");
            return Ok(());
        }
        // 編輯期間有其他程序 (`uran config edit`、WebUI) 改過時不覆蓋：比對與取代在同一把鎖內
        let _lock = Lock::wait_at(&ctx.path(lock::START_FILE), "another uran is starting services", 900)?;
        let dir = claude::dir(&ctx.home);
        if claude::read(&ctx.home)? != before {
            return Err(Error::new(format!(
                "{} changed during the edit session; nothing was applied",
                dir.display()
            )));
        }
        claude::replace(&ctx.home, &after)?;
        if let Ok(a) = Audit::open_host(&ctx.home.root) {
            a.record(
                "settings_changed",
                json!({"key": "claude", "op": "edit-container", "files": changed(before, &after).len(), "risky": risky}),
            );
        }
        // 各 Environment 合併後的 settings.json。已經套用了：失敗時只警告，下次 `uran start` 重寫
        if let Err(e) = crate::config::Config::load_readonly(&ctx.home)
            .and_then(|cfg| assets::write_claude_layers(&ctx.home.build_dir(), &cfg))
        {
            eprintln!("warning: settings.json was not updated in the containers: {e}; run `uran start`");
        }
        println!("applied to {}; new sessions use it", dir.display());
        Ok(())
    })();
    if let Err(e) = result {
        return Err(kept(&e.0));
    }
    let _ = assets::remove_tree(&root);
    Ok(())
}

/// 新增、刪除、修改的檔案 (相對路徑與標記)，依路徑排序。
fn changed<'a>(before: &'a [(String, Vec<u8>)], after: &'a [(String, Vec<u8>)]) -> Vec<(&'a str, char)> {
    let a: std::collections::BTreeMap<&str, &Vec<u8>> = before.iter().map(|(n, d)| (n.as_str(), d)).collect();
    let b: std::collections::BTreeMap<&str, &Vec<u8>> = after.iter().map(|(n, d)| (n.as_str(), d)).collect();
    let names: std::collections::BTreeSet<&str> = a.keys().chain(b.keys()).copied().collect();
    names
        .into_iter()
        .filter_map(|n| match (a.get(n), b.get(n)) {
            (None, Some(_)) => Some((n, '+')),
            (Some(_), None) => Some((n, '-')),
            (Some(x), Some(y)) if x != y => Some((n, '~')),
            _ => None,
        })
        .collect()
}

/// 變更的檔案清單與 `diff -ruN` (檢查過的內容另外寫成兩份再比較；輸出清除終端機控制字元)。
pub(super) fn print_changes(
    root: &Path,
    what: &str,
    before: &[(String, Vec<u8>)],
    after: &[(String, Vec<u8>)],
) -> Result<()> {
    println!("changes to {what}:");
    for (name, mark) in changed(before, after) {
        println!("  {mark} {}", sanitize::terminal_safe(name));
    }
    claude::write_tree(&root.join("current"), before)?;
    claude::write_tree(&root.join("edited"), after)?;
    let out = Command::new("diff")
        .args(["-ruN", "--", "current", "edited"])
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .output();
    match out {
        Ok(out) => {
            println!();
            let stdout = std::io::stdout();
            sanitize::copy_terminal_safe(&out.stdout[..], stdout.lock()).map_err(|e| Error::io("stdout", e))?;
        }
        Err(_) => println!("(diff is not available; review the files listed above)"),
    }
    Ok(())
}

/// 一般變更 `y` 套用；改到 hook、權限等時列出並需輸入完整的 `yes`。其他輸入一律不套用。
fn confirm(risky: &[String]) -> Result<bool> {
    let mut err = std::io::stderr();
    if risky.is_empty() {
        let _ = write!(err, "\napply these changes? [y/N] ");
    } else {
        let _ = writeln!(
            err,
            "\nWARNING: these changes run programs or change permissions in every agent session:"
        );
        for r in risky {
            let _ = writeln!(err, "  - {}", sanitize::terminal_safe(r));
        }
        let _ = write!(err, "type `yes` to apply them (anything else discards): ");
    }
    let _ = err.flush();
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| Error::io("stdin", e))?;
    Ok(accepts(&line, !risky.is_empty()))
}

/// 確認的回答：需要完整 `yes` 時只接受 `yes`；否則 `y`、`yes` (不分大小寫)。
fn accepts(answer: &str, strict: bool) -> bool {
    let a = answer.trim();
    if strict {
        a == "yes"
    } else {
        a.eq_ignore_ascii_case("y") || a.eq_ignore_ascii_case("yes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmation_answers() {
        for yes in ["y", "Y", "yes", "YES", " y\n"] {
            assert!(accepts(yes, false), "{yes:?}");
        }
        for no in ["", "\n", "n", "no", "ye", "yy", "y es"] {
            assert!(!accepts(no, false), "{no:?}");
        }
        // 改到 hook 或權限時只接受完整的 yes
        assert!(accepts("yes\n", true));
        for no in ["y", "Y", "YES", "Yes", "yes please", ""] {
            assert!(!accepts(no, true), "{no:?}");
        }
    }

    /// 編輯期間設定被別處改過：不套用，修改後的複本留著並說明位置；放棄與套用後才移除
    #[test]
    fn a_failed_apply_keeps_the_edited_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("u")).unwrap();
        let ctx = Context::for_test(home, Default::default());
        let global = claude::ensure(&ctx.home).unwrap().join("CLAUDE.md");
        let staged = staging_path(&ctx.home).join("CLAUDE.md");
        let edit = || {
            let before = stage(&ctx, true).unwrap();
            std::fs::write(&staged, "edited\n").unwrap();
            before
        };
        let before = edit();
        let e = review(&ctx, &before, |_| {
            std::fs::write(&global, "changed elsewhere\n").unwrap();
            Ok(true)
        })
        .unwrap_err()
        .0;
        assert!(e.contains("nothing was applied"), "{e}");
        assert!(e.contains(&staging_path(&ctx.home).display().to_string()), "{e}");
        assert_eq!(std::fs::read_to_string(&staged).unwrap(), "edited\n");
        assert_eq!(std::fs::read_to_string(&global).unwrap(), "changed elsewhere\n");
        review(&ctx, &edit(), |_| Ok(false)).unwrap();
        assert!(!staged.exists());
        review(&ctx, &edit(), |_| Ok(true)).unwrap();
        assert!(!staged.exists());
        assert_eq!(std::fs::read_to_string(&global).unwrap(), "edited\n");
    }

    #[test]
    fn changed_files_are_listed_by_kind() {
        let f = |n: &str, d: &str| (n.to_string(), d.as_bytes().to_vec());
        let before = vec![f("CLAUDE.md", "a"), f("rules/a.md", "x"), f("settings.json", "{}")];
        let after = vec![
            f("CLAUDE.md", "b"),
            f("settings.json", "{}"),
            f("skills/s/SKILL.md", "s"),
        ];
        assert_eq!(
            changed(&before, &after),
            [("CLAUDE.md", '~'), ("rules/a.md", '-'), ("skills/s/SKILL.md", '+')]
        );
        assert!(changed(&before, &before).is_empty());
    }

    /// 編輯容器的工作目錄都在資料目錄裡 (agent、oberon 都沒有掛載的位置)，與 agent 可寫的位置不重疊
    #[test]
    fn edit_paths_are_inside_the_data_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let h = Home::open_at(&tmp.path().join("u")).unwrap();
        for p in [staging_path(&h), workspace_path(&h)] {
            assert!(p.starts_with(h.path(EDIT_DIR)), "{}", p.display());
            assert!(!p.starts_with(agent::agent_home_path(&h)));
            assert!(!p.starts_with(agent::agent_claude_path(&h)));
        }
    }
}
