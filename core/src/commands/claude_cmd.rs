//! `uran claude add|list|remove`：把主機上的 skill、rule、command、agent、output style、hook 加入
//! 所有 agent 共用的使用者層級設定 (`~/.uran/claude/`，容器內唯讀掛載為 `~/.claude/`)。
//! 只接受本機路徑 (不連網路)；檢查後列出內容，確認才整個取代 (中斷時復原)，下次 `uran start` 重建 agent 容器。

use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;

use super::Context;
use crate::claude;
use crate::cli::{ClaudeCmd, ClaudeKind};
use crate::error::{Error, Result};
use crate::sanitize::terminal_safe;

/// 名稱：英數與 `._-`，不以 `.` 或 `-` 開頭，1..=64 字元。
fn valid_name(n: &str) -> bool {
    (1..=64).contains(&n.len())
        && !n.starts_with(['.', '-'])
        && n.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn subdir(kind: ClaudeKind) -> &'static str {
    match kind {
        ClaudeKind::Skill => "skills",
        ClaudeKind::Rule => "rules",
        ClaudeKind::Command => "commands",
        ClaudeKind::Agent => "agents",
        ClaudeKind::OutputStyle => "output-styles",
        ClaudeKind::Hook => "hooks",
    }
}

/// (相對路徑, 內容) 的清單
type Files = Vec<(String, Vec<u8>)>;

/// 加入後的位置 (相對於 `~/.uran/claude/`) 與內容：資料夾為 `<種類>/<名稱>/...`、檔案為 `<種類>/<名稱>`。
/// 種類未指定時：有 `SKILL.md` 的資料夾是 skill；單一檔案要指定 (`--as`)。
pub fn plan(src: &Path, kind: Option<ClaudeKind>, name: Option<&str>) -> Result<(String, Files)> {
    let files = claude::read_source(src)?;
    let is_file = files.len() == 1 && files[0].0.is_empty();
    let kind = match kind {
        Some(k) => k,
        None if !is_file && files.iter().any(|(r, _)| r == "SKILL.md") => ClaudeKind::Skill,
        None => {
            return Err(Error::new(
                "cannot tell what this is; add --as skill|rule|command|agent|output-style|hook",
            ));
        }
    };
    if kind == ClaudeKind::Skill && (is_file || !files.iter().any(|(r, _)| r == "SKILL.md")) {
        return Err(Error::new("a skill must be a folder with SKILL.md"));
    }
    let default_name = src.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let name = name.unwrap_or(default_name);
    if !valid_name(name) {
        return Err(Error::new(format!(
            "invalid name {:?}: letters, digits, . _ - (add --name)",
            terminal_safe(name)
        )));
    }
    if is_file && !name.contains('.') && kind != ClaudeKind::Hook {
        return Err(Error::new(
            "the file name needs an extension, e.g. style.md (add --name)",
        ));
    }
    let base = format!("{}/{name}", subdir(kind));
    let out = files
        .into_iter()
        .map(|(rel, data)| {
            (
                if rel.is_empty() {
                    base.clone()
                } else {
                    format!("{base}/{rel}")
                },
                data,
            )
        })
        .collect();
    Ok((base, out))
}

/// `path` 在 `dir` 底下 (兩者都先解析 symlink；不分大小寫，macOS 的 APFS)。解析不了時視為在底下 (fail closed)。
fn inside(path: &Path, dir: &Path) -> bool {
    let (Ok(p), Ok(d)) = (path.canonicalize(), dir.canonicalize()) else {
        return dir.exists();
    };
    let (p, d) = (p.to_string_lossy().to_lowercase(), d.to_string_lossy().to_lowercase());
    p == d || p.starts_with(&format!("{}/", d.trim_end_matches('/')))
}

/// 現有的檔案加上 (或取代) `base` 底下的新檔案。
fn merged(current: Vec<(String, Vec<u8>)>, base: &str, add: Vec<(String, Vec<u8>)>) -> Vec<(String, Vec<u8>)> {
    let under = |rel: &str| rel == base || rel.starts_with(&format!("{base}/"));
    let mut files: Vec<_> = current.into_iter().filter(|(r, _)| !under(r)).collect();
    files.extend(add);
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

/// 已加入的項目：(種類/名稱, 檔案數, bytes)。
pub fn items(files: &[(String, Vec<u8>)]) -> Vec<(String, usize, usize)> {
    let mut out: Vec<(String, usize, usize)> = Vec::new();
    for (rel, data) in files {
        let mut parts = rel.splitn(3, '/');
        let (Some(kind), Some(name)) = (parts.next(), parts.next()) else {
            continue;
        };
        let key = format!("{kind}/{name}");
        match out.iter_mut().find(|(k, _, _)| *k == key) {
            Some(e) => {
                e.1 += 1;
                e.2 += data.len();
            }
            None => out.push((key, 1, data.len())),
        }
    }
    out
}

fn confirm(question: &str) -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        return Err(Error::new("not a terminal; add --yes to confirm"));
    }
    eprint!("{question} [y/N] ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| Error::io("stdin", e))?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes"))
}

pub fn run(ctx: &Context, cmd: ClaudeCmd) -> Result<()> {
    let dir = claude::ensure(&ctx.home)?;
    let current = claude::check(&dir)?;
    match cmd {
        ClaudeCmd::List => {
            let list = items(&current);
            if list.is_empty() {
                println!("no skills, rules, commands, agents, output styles or hooks (uran claude add <path>)");
            }
            for (key, n, bytes) in list {
                println!(
                    "{}  ({n} file{}, {bytes} bytes)",
                    terminal_safe(&key),
                    if n == 1 { "" } else { "s" }
                );
            }
            Ok(())
        }
        ClaudeCmd::Add { path, kind, name, yes } => {
            // agent 可寫的 workspace 內的來源：讀取途中可被換成 symlink，把主機的檔案帶進所有 agent 讀得到的設定 (拒絕)
            let src = Path::new(&path);
            if let Ok(ws) = super::agent::workspace_path(&ctx.cfg)
                && inside(src, &ws)
            {
                return Err(Error::new(format!(
                    "{} is inside the agent workspace ({}); review it and copy it elsewhere first (agents can change files there while uran reads them)",
                    terminal_safe(&path),
                    ws.display()
                )));
            }
            let (base, add) = plan(src, kind, name.as_deref())?;
            let replacing = current
                .iter()
                .any(|(r, _)| r == &base || r.starts_with(&format!("{base}/")));
            println!(
                "{} {}:",
                if replacing { "replace" } else { "add" },
                terminal_safe(&base)
            );
            for (rel, data) in &add {
                println!("  {}  ({} bytes)", terminal_safe(rel), data.len());
            }
            if base.starts_with("hooks/") {
                println!("note: hooks run commands inside the agent container; settings.json must reference them");
            }
            if !yes && !confirm("apply?")? {
                return Err(Error::new("cancelled"));
            }
            claude::replace(&ctx.home, &merged(current, &base, add))?;
            println!(
                "saved to {}; applies on the next `uran start` (the agent is recreated when no session is open)",
                dir.join(&base).display()
            );
            Ok(())
        }
        ClaudeCmd::Remove { item, yes } => {
            let (kind, name) = item
                .split_once('/')
                .filter(|(k, n)| claude::SUBDIRS.contains(k) && valid_name(n))
                .ok_or_else(|| {
                    Error::new("item must be <kind>/<name> as shown by `uran claude list` (e.g. skills/review)")
                })?;
            let base = format!("{kind}/{name}");
            let under = |rel: &str| rel == base || rel.starts_with(&format!("{base}/"));
            let n = current.iter().filter(|(r, _)| under(r)).count();
            if n == 0 {
                return Err(Error::new(format!("{} is not installed", terminal_safe(&base))));
            }
            if !yes && !confirm(&format!("remove {} ({n} files)?", terminal_safe(&base)))? {
                return Err(Error::new("cancelled"));
            }
            claude::replace(&ctx.home, &merged(current, &base, Vec::new()))?;
            println!("removed {}; applies on the next `uran start`", terminal_safe(&base));
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_kinds() {
        for ok in ["review", "a.b_c-1", "x"] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in ["", ".hidden", "-x", "a/b", "..", "a b", "界", &"a".repeat(65)] {
            assert!(!valid_name(bad), "{bad}");
        }
        let files = vec![
            ("skills/a/SKILL.md".to_string(), b"x".to_vec()),
            ("skills/a/ref.md".to_string(), b"yy".to_vec()),
            ("skills/ab/SKILL.md".to_string(), b"z".to_vec()),
            ("rules/style.md".to_string(), b"r".to_vec()),
            ("settings.json".to_string(), b"{}".to_vec()),
        ];
        assert_eq!(
            items(&files),
            [
                ("skills/a".into(), 2, 3),
                ("skills/ab".into(), 1, 1),
                ("rules/style.md".into(), 1, 1)
            ]
        );
        // 取代只影響同一個名稱 (skills/a 不會動到 skills/ab)
        let m = merged(
            files.clone(),
            "skills/a",
            vec![("skills/a/SKILL.md".into(), b"new".to_vec())],
        );
        let names: Vec<&str> = m.iter().map(|(r, _)| r.as_str()).collect();
        assert_eq!(
            names,
            [
                "rules/style.md",
                "settings.json",
                "skills/a/SKILL.md",
                "skills/ab/SKILL.md"
            ]
        );
    }

    #[test]
    fn workspace_sources_are_detected() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        std::fs::create_dir_all(ws.join("main/skill")).unwrap();
        std::fs::create_dir_all(tmp.path().join("ws2")).unwrap();
        assert!(inside(&ws.join("main/skill"), &ws));
        assert!(inside(&ws, &ws));
        assert!(!inside(&tmp.path().join("ws2"), &ws), "prefix of the name only");
        // symlink 指進 workspace 也算
        std::os::unix::fs::symlink(ws.join("main"), tmp.path().join("link")).unwrap();
        assert!(inside(&tmp.path().join("link/skill"), &ws));
    }

    /// 來源的判斷：有 SKILL.md 的資料夾是 skill；檔案要 --as；symlink、名稱不合法、路徑穿越的名稱拒絕
    #[test]
    fn plan_reads_sources_safely() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let skill = tmp.path().join("review");
        std::fs::create_dir_all(skill.join("docs")).unwrap();
        std::fs::write(skill.join("SKILL.md"), "# review").unwrap();
        std::fs::write(skill.join("docs/x.md"), "x").unwrap();
        for d in [tmp.path().to_path_buf(), skill.clone(), skill.join("docs")] {
            std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let (base, files) = plan(&skill, None, None).unwrap();
        assert_eq!(base, "skills/review");
        let rels: Vec<&str> = files.iter().map(|(r, _)| r.as_str()).collect();
        assert_eq!(rels, ["skills/review/SKILL.md", "skills/review/docs/x.md"]);
        let rule = tmp.path().join("style.md");
        std::fs::write(&rule, "be brief").unwrap();
        std::fs::set_permissions(&rule, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(plan(&rule, None, None).unwrap_err().0.contains("--as"));
        assert_eq!(plan(&rule, Some(ClaudeKind::Rule), None).unwrap().0, "rules/style.md");
        assert!(
            plan(&rule, Some(ClaudeKind::Skill), None).is_err(),
            "a skill must be a folder"
        );
        assert!(plan(&rule, Some(ClaudeKind::Rule), Some("../x")).is_err());
        assert!(plan(&rule, Some(ClaudeKind::Rule), Some("noext")).is_err());
        // symlink (來源本身或裡面)：拒絕
        let link = tmp.path().join("link.md");
        std::os::unix::fs::symlink("/etc/passwd", &link).unwrap();
        assert!(plan(&link, Some(ClaudeKind::Rule), None).is_err());
        std::os::unix::fs::symlink("/etc/passwd", skill.join("docs/p.md")).unwrap();
        assert!(plan(&skill, None, None).is_err());
    }
}
