//! 內建的 `uran` Skill：教 agent 使用、設定、排除與回報 uran 的問題。
//!
//! 內容 (`runtime/skills/uran/`，在 [`crate::assets::ASSETS`]) 加上同版本的使用文件 ([`DOCS`])，寫到
//! `build/skills/uran/`，唯讀掛在 [`MOUNT`]：managed 的 Skill 優先於使用者層級與 repo 的同名 Skill。

/// `build/` 之下的目錄，也是掛載來源
pub const DIR: &str = "skills/uran";
/// agent 容器內的位置 (`runtime/compose.yml`)；編輯容器不掛
pub const MOUNT: &str = "/etc/claude-code/.claude/skills/uran";

macro_rules! docs {
    ($($path:literal),+ $(,)?) => {
        &[$(($path, include_str!(concat!("../../docs/", $path)))),+]
    };
}

/// 附給 agent 的文件 (相對於 `docs/`)：只有使用者的操作與設定。安全設計、架構、開發、roadmap 不附；
/// 新增文件不會自動附上
pub const DOCS: &[(&str, &str)] = docs![
    "backup.md",
    "claude-settings.md",
    "cli/README.md",
    "cli/agents.md",
    "cli/claude.md",
    "cli/policy.md",
    "cli/ssh.md",
    "cli/tasks.md",
    "configuration.md",
    "github/README.md",
    "github/configuration.md",
    "encryption.md",
    "hosts.md",
    "gitlab/README.md",
    "gitlab/configuration.md",
    "improve.md",
    "installation.md",
    "mcp-servers.md",
    "mcp-tools.md",
    "packages.md",
    "quickstart.md",
    "tasks.md",
    "web/README.md",
    "web/artifacts.md",
    "web/chats.md",
    "web/flows.md",
    "web/gitlab.md",
    "web/inbox.md",
    "web/lobby.md",
    "web/modes.md",
    "web/reviews.md",
    "web/schedules.md",
    "web/screens.md",
    "web/threads.md",
];

/// 誘餌檔的章節在 agent 的版本中換成這一行
const DECOY_NOTE: &str = "碰到誘餌檔時 uran 會停止並鎖住整個 Environment。位置不提供給 agent；\
     使用者確認稽核後以 `uran decoy ack <Environment>` 或 WebUI 解除。";

/// 寫到 [`DIR`] 的文件：(相對於 `build/` 的路徑, 內容)
pub fn docs() -> impl Iterator<Item = (String, String)> {
    DOCS.iter()
        .map(|(path, text)| (format!("{DIR}/docs/{path}"), without_decoys(text)))
}

/// 拿掉誘餌檔的位置 (其他內容不變)：「誘餌檔」章節的內文，以及寫出位置的清單項目與它的子項目
fn without_decoys(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    // 略過中的章節 (標題的層級)、清單項目 (縮排)
    let (mut section, mut item): (Option<usize>, Option<usize>) = (None, None);
    for line in text.lines() {
        let level = line.bytes().take_while(|b| *b == b'#').count();
        let heading = level > 0 && line[level..].starts_with(' ');
        if heading && section.is_none_or(|s| level <= s) {
            section = None;
            item = None;
            if line[level..].trim() == "誘餌檔" {
                section = Some(level);
                out.push_str(&format!("{line}\n\n{DECOY_NOTE}\n\n"));
                continue;
            }
        }
        if section.is_some() {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        if item.is_some_and(|i| indent > i && !line.trim().is_empty()) {
            continue;
        }
        item = None;
        if line.trim_start().starts_with("- ") && names_decoys(line) {
            item = Some(indent);
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// 這一項寫出誘餌檔的位置：設定鍵的說明，或說明哪裡有誘餌檔
fn names_decoys(line: &str) -> bool {
    line.contains("- `agent.decoy_locations`") || (line.contains("誘餌檔") && line.contains("~/.ssh"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::ASSETS;

    fn doc(path: &str) -> String {
        docs()
            .find(|(p, _)| p == &format!("{DIR}/docs/{path}"))
            .unwrap_or_else(|| panic!("{path}"))
            .1
    }

    /// 誘餌檔的位置與假主機不在 agent 讀得到的內容；其他章節、同一節的其他設定還在
    #[test]
    fn decoy_locations_are_not_given_to_the_agent() {
        let skill = ASSETS
            .iter()
            .filter(|(p, _, _)| p.starts_with(DIR))
            .map(|(p, data, _)| (p.to_string(), String::from_utf8(data.to_vec()).unwrap()));
        for (path, text) in docs().chain(skill) {
            for host in crate::commands::decoy::HONEY_HOSTS {
                assert!(!text.contains(host), "{path}: {host}");
            }
            for (_, file, _) in crate::commands::decoy::DECOYS {
                assert!(!text.contains(file), "{path}: {file}");
                let dir = file.rsplit_once('/').unwrap().0;
                if !dir.starts_with("/home/agent") {
                    assert!(!text.contains(dir), "{path}: {dir}");
                }
            }
            for line in text.lines().filter(|l| l.contains("誘餌")) {
                assert!(!line.contains("~/.ssh") && !line.contains("/root"), "{path}: {line}");
            }
        }
        let tasks = doc("tasks.md");
        assert!(tasks.contains("## 誘餌檔") && tasks.contains(DECOY_NOTE));
        assert!(tasks.contains("## 稽核的 hook") && tasks.contains("## 訂閱配額"));
        let cfg = doc("configuration.md");
        assert!(cfg.contains("- `agent.decoys`") && cfg.contains("- `agent.lsp`"));
        assert!(!cfg.contains("- `agent.decoy_locations`"));
        // 沒有誘餌檔內容的文件一字不差
        let (path, raw) = DOCS.iter().find(|(p, _)| *p == "web/modes.md").unwrap();
        assert_eq!(doc(path), *raw);
    }

    #[test]
    fn decoy_filter_stops_at_the_next_item_or_section() {
        let text = "# A\n- `agent.decoy_locations` (x)\n    - `/opt/x`\n        - deep\n- next\n## 誘餌檔\n/opt/x\n### sub\n\
                    /opt/y\n## B\n- `~/.ssh` 有誘餌檔\n    - child\nend\n";
        let want = format!("# A\n- next\n## 誘餌檔\n\n{DECOY_NOTE}\n\n## B\nend\n");
        assert_eq!(without_decoys(text), want);
    }

    /// 附上的只有列出的使用文件：安全設計、架構、開發文件不附
    #[test]
    fn only_user_docs_are_attached() {
        let root = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../docs"));
        for (path, _) in DOCS {
            assert!(!path.contains("..") && !path.starts_with('/'), "{path}");
            assert!(std::fs::symlink_metadata(root.join(path)).unwrap().is_file(), "{path}");
        }
        for no in [
            "security.md",
            "architecture.md",
            "gitlab/architecture.md",
            "development.md",
            "roadmap.md",
            "code-analysis.md",
            "web/api.md",
            "web/validation.md",
            "web/components.md",
        ] {
            assert!(root.join(no).is_file(), "{no}");
            assert!(DOCS.iter().all(|(p, _)| *p != no), "{no}");
        }
    }

    /// SKILL.md：名稱與目錄相同、說明一行、內文精簡；提到的檔案都存在，附上的文件都有人指到
    #[test]
    fn skill_links_resolve() {
        let files: Vec<(String, String)> = ASSETS
            .iter()
            .filter_map(|(p, data, _)| {
                let rel = p.strip_prefix(DIR)?.strip_prefix('/')?;
                Some((rel.to_string(), String::from_utf8(data.to_vec()).unwrap()))
            })
            .collect();
        let main = &files.iter().find(|(p, _)| p == "SKILL.md").unwrap().1;
        assert!(main.starts_with("---\nname: uran\ndescription: "));
        assert!(main.len() <= 3072, "{}", main.len());
        for (path, _) in files.iter().filter(|(p, _)| p != "SKILL.md") {
            assert!(main.contains(&format!("]({path})")), "{path}");
        }
        for (path, text) in &files {
            for link in text.split("](").skip(1).filter_map(|s| s.split(')').next()) {
                let dir = path.rsplit_once('/').map_or(String::new(), |(d, _)| format!("{d}/"));
                assert!(
                    files.iter().any(|(p, _)| *p == format!("{dir}{link}")),
                    "{path}: {link}"
                );
            }
            for name in text.split("`docs/").skip(1).filter_map(|s| s.split('`').next()) {
                assert!(
                    name.is_empty()
                        || DOCS
                            .iter()
                            .any(|(p, _)| *p == name || (name.ends_with('/') && p.starts_with(name))),
                    "{path}: {name}"
                );
            }
        }
    }
}
