//! 對話中的 `/名稱` (`docs/web/chats.md`)：可以用的 Skill 與指令，以及送出的文字是不是其中之一。
//!
//! 只有清單上的名稱原樣交給 claude 展開；其他以 `/` 開頭的文字照一般訊息送出 (前面有標記，claude 不會當成指令)，
//! 所以 `/clear` 等 Claude Code 自己的指令不會在對話中執行。

use std::collections::BTreeMap;
use std::path::Path;

use uran_web_proto::chats::SlashCommand;

use crate::claude;
use crate::home::Home;
use crate::tasks::Store;

/// Claude Code 內建的 Skill 中，設定由 uran 管理、只適用終端機，或會自己排程的：不列出
/// `clear` 不是 Skill：回報的清單來自容器，可以偽造，所以明確排除
const HIDDEN: [&str; 9] = [
    "clear",
    "doctor",
    "fewer-permission-prompts",
    "loop",
    "plugin-authoring",
    "run-skill-generator",
    "schedule",
    "update-config",
    "workflow-authoring",
];
/// Claude Code 自己的指令中可以在對話使用的
const COMPACT: &str = "compact";
/// 最多列幾個
const MAX: usize = 300;
const MAX_DESCRIPTION: usize = 200;
const MAX_HINT: usize = 80;

pub(super) fn valid_name(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.starts_with(|c: char| c.is_ascii_alphanumeric())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'))
}

#[derive(Default)]
struct Found {
    description: Option<String>,
    hint: Option<String>,
    hidden: bool,
}

/// Skill、指令的 Markdown 開頭 (`---` 之間) 中顯示用的欄位；只認單行的值，看不懂的略過
fn front(text: &str) -> Found {
    let mut out = Found::default();
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    if lines.next().map(str::trim_end) != Some("---") {
        return out;
    }
    let mut folded = false;
    for line in lines.take_while(|l| l.trim_end() != "---") {
        // `description: >` 之後縮排的行
        if folded && line.starts_with([' ', '\t']) {
            let d = out.description.get_or_insert_default();
            if d.len() < 4 * MAX_DESCRIPTION {
                d.push_str(line.trim());
                d.push(' ');
            }
            continue;
        }
        folded = false;
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        let plain = match value.as_bytes() {
            [q @ (b'"' | b'\''), .., e] if q == e && value.len() >= 2 => &value[1..value.len() - 1],
            _ => value,
        };
        match key.trim_end() {
            "description" if value.is_empty() || value.starts_with(['>', '|']) => folded = true,
            "description" => out.description = Some(plain.into()),
            "argument-hint" => out.hint = Some(plain.into()),
            "user-invocable" => out.hidden = plain.eq_ignore_ascii_case("false"),
            _ => {}
        }
    }
    out
}

fn short(s: Option<String>, max: usize) -> Option<String> {
    let one = s?.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = crate::sanitize::terminal_safe(&one);
    let cut: String = clean.chars().take(max).collect();
    (!cut.is_empty()).then_some(cut)
}

/// `base` 之下的 `skills/<名稱>/SKILL.md` 與 `commands/<名稱>.md`；`prefix` 為 plugin 的 `<名稱>:`
fn scan(base: &Path, prefix: &str, out: &mut BTreeMap<String, Found>) {
    let names = |dir: &str| -> Vec<String> {
        std::fs::read_dir(base.join(dir))
            .map(|d| d.flatten().filter_map(|e| e.file_name().into_string().ok()).collect())
            .unwrap_or_default()
    };
    let mut add = |name: &str, path: std::path::PathBuf| {
        let name = format!("{prefix}{name}");
        if valid_name(&name)
            && let Ok(text) = claude::read_regular(&path, claude::MAX_FILE_BYTES)
        {
            out.insert(name, front(&text));
        }
    };
    for n in names("commands") {
        if let Some(stem) = n.strip_suffix(".md") {
            add(stem, base.join("commands").join(&n));
        }
    }
    for n in names("skills") {
        add(&n, base.join("skills").join(&n).join("SKILL.md"));
    }
}

fn found(store: &Store, home: &Home, agent: &str) -> BTreeMap<String, Found> {
    // Agent 上一個回合回報的 (含專案與內建的 Skill)：只有名稱
    let mut out: BTreeMap<String, Found> = store
        .agent_skills(agent)
        .unwrap_or_default()
        .into_iter()
        .filter(|n| valid_name(n))
        .map(|n| (n, Found::default()))
        .collect();
    // 使用者層級的設定：第一個回合之前就有，也有說明
    let base = claude::dir(home);
    scan(&base, "", &mut out);
    for p in claude::installed_plugins(home) {
        scan(&base.join(claude::PLUGINS).join(&p), &format!("{p}:"), &mut out);
    }
    out.insert(COMPACT.into(), Found::default());
    out.retain(|n, f| !f.hidden && !HIDDEN.contains(&n.as_str()));
    out
}

/// 可以在這個 Agent 的對話用的 `/名稱` (依名稱排序)
pub(super) fn list(store: &Store, home: &Home, agent: &str) -> Vec<SlashCommand> {
    found(store, home, agent)
        .into_iter()
        .take(MAX)
        .map(|(name, f)| SlashCommand {
            name,
            description: short(f.description, MAX_DESCRIPTION),
            hint: short(f.hint, MAX_HINT),
        })
        .collect()
}

/// 訊息是清單上的 `/名稱`，後面可以接空白與參數
pub(super) fn is_command(store: &Store, home: &Home, agent: &str, text: &str) -> bool {
    let Some(rest) = text.strip_prefix('/') else {
        return false;
    };
    let name = rest.split(char::is_whitespace).next().unwrap_or("");
    valid_name(name) && found(store, home, agent).contains_key(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn front_reads_only_what_is_shown() {
        let f = front("---\nname: x\ndescription: \"Say: hi\"\nargument-hint: [name]\n---\nbody\ndescription: no");
        assert_eq!(
            (f.description.as_deref(), f.hint.as_deref(), f.hidden),
            (Some("Say: hi"), Some("[name]"), false)
        );
        let f = front("---\ndescription: >\n  one\n  two\nuser-invocable: false\n---\n");
        assert_eq!((f.description.as_deref(), f.hidden), (Some("one two "), true));
        assert!(front("description: x").description.is_none());
    }

    #[test]
    fn only_listed_names_are_commands() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("uran")).unwrap();
        let store = Store::open(&home).unwrap();
        let base = claude::dir(&home);
        let write = |rel: &str, text: &str| {
            let p = base.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        write("skills/review/SKILL.md", "---\ndescription: Review it\n---\n");
        write("skills/internal/SKILL.md", "---\nuser-invocable: false\n---\n");
        write("commands/ship.md", "Ship $ARGUMENTS");
        write("commands/a b.md", "x");
        write("plugins/p/.claude-plugin/plugin.json", "{}");
        write("plugins/p/skills/do/SKILL.md", "---\ndescription: D\n---\n");
        std::os::unix::fs::symlink("/etc/passwd", base.join("commands/link.md")).unwrap();
        store
            .set_agent_skills(
                "main",
                &["project-skill".into(), "loop".into(), "clear".into(), "../x".into()],
            )
            .unwrap();
        let names: Vec<String> = list(&store, &home, "main").into_iter().map(|c| c.name).collect();
        assert_eq!(names, ["compact", "p:do", "project-skill", "review", "ship"]);
        // 別的 Agent 回報的不算
        assert!(!is_command(&store, &home, "other", "/project-skill"));
        for yes in [
            "/review",
            "/review !12\nsecond line",
            "/p:do x",
            "/project-skill\n",
            "/compact",
        ] {
            assert!(is_command(&store, &home, "main", yes), "{yes}");
        }
        // 不在清單上的 (含 Claude Code 自己的指令、大小寫與路徑的變形) 一律當一般文字
        for no in [
            "/clear",
            "/CLEAR",
            "/Review",
            "/loop 1m x",
            "/internal",
            "/",
            "/ review",
            " /review",
            "//review",
            "/review/../clear",
            "/review;/clear",
            "/../x",
            "/link",
            "review",
            "/etc/hosts is wrong",
            "/a b",
            "\u{200b}/review",
            "/config",
            "/model opus",
        ] {
            assert!(!is_command(&store, &home, "main", no), "{no}");
        }
    }
}
