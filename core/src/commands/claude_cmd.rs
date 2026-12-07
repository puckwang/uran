//! `uran claude add|list|remove`：把 skill、rule、command、agent、output style、hook、plugin 加入
//! 所有 agent 共用的使用者層級設定 (`~/.uran/claude/`，容器內唯讀掛載為 `~/.claude/`；plugin 掛在
//! `/etc/uran/plugins`，以 `--plugin-dir` 載入)。來源是本機路徑，或 `github:` (經 oberon-github 取得，見 [`super::github`])；
//! 檢查後列出內容，確認才整個取代 (中斷時復原)，下次 `uran start` 重建 agent 容器。
//! 含 hook 或 MCP server (會在 agent 容器內執行程式) 時要輸入 `yes` 才寫入。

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
        ClaudeKind::Plugin => claude::PLUGINS,
    }
}

const PLUGIN_MANIFEST: &str = ".claude-plugin/plugin.json";
const MARKETPLACE_MANIFEST: &str = ".claude-plugin/marketplace.json";

/// Markdown frontmatter (`---` 之間) 有沒有頂層的 `hooks`、`mcpServers` (skill、subagent、command 可在此宣告 hook)。
/// 頂層只接受 `key:`、`"key":`、`'key':` (key 為英數、`_`、`-`)、註解與空行；其他 YAML 寫法 (flow mapping、`?`、
/// `<<`、anchor、tag、跳脫字元) 與沒有結尾的 `---` 都視為有 (fail closed)。
fn frontmatter_runs_code(data: &[u8]) -> bool {
    let text = String::from_utf8_lossy(data);
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    if lines.next().map(str::trim_end) != Some("---") {
        return false;
    }
    for line in lines {
        if line.trim_end() == "---" {
            return false;
        }
        if line.starts_with([' ', '\t']) || line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        // 頂層的 key (不論大小寫)：`hooks:`、`"mcpServers":`；看不懂的寫法視為有
        let Some((raw, _)) = line.split_once(':') else {
            return true;
        };
        let raw = raw.trim_end();
        let key = match raw.as_bytes() {
            [q @ (b'"' | b'\''), .., e] if q == e && raw.len() >= 2 => &raw[1..raw.len() - 1],
            _ => raw,
        };
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            return true;
        }
        if ["hooks", "mcpservers"].contains(&key.to_ascii_lowercase().as_str()) {
            return true;
        }
    }
    true
}

/// 會在 agent 容器內執行程式的內容：hook 腳本、plugin 的 hook 與 MCP server (`hooks/hooks.json`、`.mcp.json`，
/// 或 plugin.json 的 `hooks`、`mcpServers`、`lspServers`)、Markdown frontmatter 的 `hooks`、`mcpServers`。
/// 檔名不分大小寫 (macOS 的掛載不分大小寫)。回傳原因 (空的表示沒有)。
pub fn runs_code(base: &str, files: &[(String, Vec<u8>)]) -> Vec<String> {
    let mut why = Vec::new();
    if base.to_ascii_lowercase().starts_with("hooks/") {
        why.push("a hook script".to_string());
    }
    for (rel, data) in files {
        // 單一檔案 (rule、command 等) 的相對路徑是空的
        let tail = if rel.is_empty() || rel == base {
            base.to_string()
        } else {
            match rel.strip_prefix(&format!("{base}/")) {
                Some(t) => t.to_string(),
                None => continue,
            }
        };
        let tail = tail.to_ascii_lowercase();
        let tail = tail.as_str();
        if tail.ends_with(".md") && frontmatter_runs_code(data) {
            why.push(format!(
                "hooks or MCP servers in the frontmatter of {}",
                terminal_safe(if rel.is_empty() { base } else { rel })
            ));
        }
        if tail == "hooks/hooks.json" {
            why.push("plugin hooks (hooks/hooks.json)".into());
        }
        if tail == ".mcp.json" {
            why.push("MCP servers (.mcp.json)".into());
        }
        if tail == ".lsp.json" {
            why.push("LSP servers (.lsp.json)".into());
        }
        if tail == PLUGIN_MANIFEST {
            // 解析失敗時視為可能含有 (fail closed)
            let v: serde_json::Value = serde_json::from_slice(data).unwrap_or(serde_json::Value::Null);
            for key in ["hooks", "mcpServers", "lspServers"] {
                if v.is_null() || v.get(key).is_some() {
                    why.push(format!("{key} in plugin.json"));
                }
            }
        }
    }
    why.dedup();
    why
}

/// (相對路徑, 內容) 的清單
type Files = Vec<(String, Vec<u8>)>;

/// 加入後的位置 (相對於 `~/.uran/claude/`) 與內容：資料夾為 `<種類>/<名稱>/...`、檔案為 `<種類>/<名稱>`。
/// 種類未指定時：有 `SKILL.md` 的資料夾是 skill；單一檔案要指定 (`--as`)。
pub fn plan(src: &Path, kind: Option<ClaudeKind>, name: Option<&str>) -> Result<(String, Files)> {
    let files = claude::read_source(src)?;
    let is_file = files.len() == 1 && files[0].0.is_empty();
    let has = |p: &str| files.iter().any(|(r, _)| r == p);
    let kind = match kind {
        Some(k) => k,
        None if !is_file && has(PLUGIN_MANIFEST) => ClaudeKind::Plugin,
        None if !is_file && has("SKILL.md") => ClaudeKind::Skill,
        None if !is_file && has(MARKETPLACE_MANIFEST) => {
            return Err(Error::new(
                "this is a plugin marketplace; add one plugin's folder instead (e.g. github:<owner>/<repo>@<sha>/plugins/<name>)",
            ));
        }
        None => {
            return Err(Error::new(
                "cannot tell what this is; add --as skill|rule|command|agent|output-style|hook|plugin",
            ));
        }
    };
    if kind == ClaudeKind::Plugin && (is_file || !has(PLUGIN_MANIFEST)) {
        return Err(Error::new("a plugin must be a folder with .claude-plugin/plugin.json"));
    }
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

/// 一般內容 `y`；會執行程式的內容要完整輸入 `yes`
fn confirm_level(risky: &[String]) -> Result<bool> {
    if risky.is_empty() {
        return confirm("apply?");
    }
    if !std::io::stdin().is_terminal() {
        return Err(Error::new("not a terminal; add --yes to confirm"));
    }
    eprint!("type yes to apply: ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| Error::io("stdin", e))?;
    Ok(line.trim() == "yes")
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
                println!(
                    "no skills, rules, commands, agents, output styles, hooks or plugins (uran claude add <path>)"
                );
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
            let fetched = match path.strip_prefix(super::github::PREFIX) {
                Some(spec) => Some(super::github::fetch(ctx, spec)?),
                None => None,
            };
            if fetched.is_some() {
                // GitHub 的 fork 共用物件：上游 repo 的網址也取得到只在 fork 裡的 commit
                println!(
                    "note: the commit SHA fixes the content, not who wrote it (GitHub also serves commits that exist only in forks); add it only if you trust this SHA"
                );
            }
            let src = fetched.as_ref().map_or(Path::new(&path), |f| f.source());
            let name = name.or_else(|| fetched.as_ref().map(|f| f.name.clone()));
            // agent 可寫的 workspace 內的來源：讀取途中可被換成 symlink，把主機的檔案帶進所有 agent 讀得到的設定 (拒絕)
            if fetched.is_none()
                && let Ok(ws) = super::agent::workspace_path(&ctx.cfg)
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
            let risky = runs_code(&base, &add);
            if !risky.is_empty() {
                println!(
                    "warning: this runs programs inside every agent container: {}",
                    risky.join(", ")
                );
            }
            if !yes && !confirm_level(&risky)? {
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
                .filter(|(k, n)| claude::TREES.contains(k) && valid_name(n))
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

    fn put(dir: &Path, rel: &str, data: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    }

    /// plugin：.claude-plugin/plugin.json 的資料夾自動判斷；marketplace 拒絕 (要指定其中一個 plugin)；
    /// 檔案或缺 manifest 的 --as plugin 拒絕
    #[test]
    fn plugins_are_detected_and_marketplaces_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let kit = tmp.path().join("review-kit");
        put(&kit, ".claude-plugin/plugin.json", r#"{"name":"review-kit"}"#);
        put(&kit, "skills/a/SKILL.md", "x");
        let (base, files) = plan(&kit, None, None).unwrap();
        assert_eq!(base, "plugins/review-kit");
        assert!(
            files
                .iter()
                .any(|(r, _)| r == "plugins/review-kit/.claude-plugin/plugin.json")
        );
        assert!(runs_code(&base, &files).is_empty());
        let mkt = tmp.path().join("mkt");
        put(&mkt, ".claude-plugin/marketplace.json", "{}");
        assert!(plan(&mkt, None, None).unwrap_err().0.contains("marketplace"));
        assert!(
            plan(&mkt, Some(ClaudeKind::Plugin), None)
                .unwrap_err()
                .0
                .contains("plugin.json")
        );
        let file = tmp.path().join("p.json");
        put(tmp.path(), "p.json", "{}");
        assert!(plan(&file, Some(ClaudeKind::Plugin), Some("p.json")).is_err());
        // 名稱：--name 或 github 的預設名稱也要合法 (不能變成其他路徑或 --plugin-dir 以外的參數)
        for bad in ["../x", "--x", ".x", "a/b"] {
            assert!(plan(&kit, None, Some(bad)).is_err(), "{bad}");
        }
    }

    /// 會執行程式的 plugin 要輸入 yes：hooks.json、.mcp.json、plugin.json 的 hooks、mcpServers、lspServers，
    /// 以及解析不了的 plugin.json (fail closed)；只比對這個項目底下的檔案
    #[test]
    fn code_running_plugins_are_flagged() {
        let f = |r: &str, d: &str| (r.to_string(), d.as_bytes().to_vec());
        let base = "plugins/p";
        for (files, want) in [
            (vec![f("plugins/p/hooks/hooks.json", "{}")], "hooks.json"),
            (vec![f("plugins/p/.mcp.json", "{}")], ".mcp.json"),
            (vec![f("plugins/p/.lsp.json", "{}")], ".lsp.json"),
            (
                vec![f("plugins/p/.claude-plugin/plugin.json", r#"{"hooks":"./h.json"}"#)],
                "hooks in",
            ),
            (
                vec![f("plugins/p/.claude-plugin/plugin.json", r#"{"mcpServers":{}}"#)],
                "mcpServers",
            ),
            (
                vec![f("plugins/p/.claude-plugin/plugin.json", r#"{"lspServers":{}}"#)],
                "lspServers",
            ),
            (
                vec![f("plugins/p/.claude-plugin/plugin.json", "not json")],
                "plugin.json",
            ),
        ] {
            let why = runs_code(base, &files);
            assert!(why.iter().any(|w| w.contains(want)), "{want}: {why:?}");
        }
        assert!(
            runs_code(
                base,
                &[f("plugins/pp/.mcp.json", "{}"), f("plugins/p/skills/a/SKILL.md", "x")]
            )
            .is_empty()
        );
        assert!(
            runs_code(base, &[f("plugins/p/x/hooks/hooks.json", "{}")]).is_empty(),
            "nested is not loaded"
        );
        assert_eq!(runs_code("hooks/check.sh", &[]), ["a hook script"]);
        assert!(runs_code("skills/a", &[f("skills/a/SKILL.md", "x")]).is_empty());
        // frontmatter 的 hooks、mcpServers (skill、subagent、command、單一檔案)：大小寫、引號、BOM、沒結尾都算
        for (base, rel, body) in [
            (
                "skills/a",
                "skills/a/SKILL.md",
                "---\nname: a\nhooks:\n  PreToolUse: []\n---\n",
            ),
            ("skills/a", "skills/a/SKILL.md", "\u{feff}---\nHooks: x\n---\n"),
            ("agents/r.md", "agents/r.md", "---\n\"mcpServers\": {}\n---\n"),
            ("commands/c.md", "", "---\nname: c\n"),
            ("plugins/p", "plugins/p/skills/s/SKILL.md", "---\nhooks: {}\n---\n"),
        ] {
            assert!(!runs_code(base, &[f(rel, body)]).is_empty(), "{rel}: {body:?}");
        }
        // YAML 的其他寫法 (flow mapping、跳脫、explicit key、merge key、anchor、tag)：看不懂就算
        for body in [
            "---\n{hooks: {}, name: x}\n---\n",
            "---\n\"hoo\\x6bs\": {}\n---\n",
            "---\n? hooks\n: {}\n---\n",
            "---\n<<: {hooks: {}}\n---\n",
            "---\n&a hooks: {}\n---\n",
            "---\n!!str hooks: {}\n---\n",
            "---\nname x\n---\n",
        ] {
            assert!(
                !runs_code("skills/a", &[f("skills/a/SKILL.md", body)]).is_empty(),
                "{body:?}"
            );
        }
        // 不在 frontmatter 內、縮排的 (不是頂層)、沒有 frontmatter、註解與空行：不算
        for body in [
            "---\n# hooks: x\nname: a\n\ndescription: \"b: c\"\n---\n",
            "# hooks: x\n",
            "---\nname: a\n---\nhooks: x\n",
            "---\nx:\n  hooks: 1\n---\n",
        ] {
            assert!(
                runs_code("skills/a", &[f("skills/a/SKILL.md", body)]).is_empty(),
                "{body:?}"
            );
        }
        // 檔名大小寫變形 (macOS 的掛載不分大小寫)
        for rel in [
            "plugins/p/Hooks/hooks.json",
            "plugins/p/.MCP.json",
            "plugins/p/.Lsp.JSON",
        ] {
            assert!(!runs_code("plugins/p", &[f(rel, "{}")]).is_empty(), "{rel}");
        }
        assert!(!runs_code("Hooks/x.sh", &[]).is_empty());
    }
}
