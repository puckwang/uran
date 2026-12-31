//! 對話中的 `/名稱` (`docs/web/chats.md`)：可以用的 Skill 與指令，以及送出的文字是不是其中之一。
//!
//! 只有清單上的名稱原樣交給 claude 展開；其他以 `/` 開頭的文字照一般訊息送出 (前面有標記，claude 不會當成指令)，
//! 所以 `/clear` 等 Claude Code 自己的指令不會在對話中執行。
//!
//! claude 只展開第一個字的 `/名稱`。寫在其他位置的 Skill ([`mentions`]) 由 uran 在訊息後面請 Agent 使用 ([`ask`])，
//! 原文不動。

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
/// 一則訊息最多請 Agent 用幾個
const MAX_MENTIONS: usize = 10;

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
    /// 只有第一個字才有效
    start_only: bool,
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
            // Agent 不能自己用 (Skill tool 會拒絕)：只有 claude 展開才有效
            "disable-model-invocation" => out.start_only = plain.eq_ignore_ascii_case("true"),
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
    out.insert(
        COMPACT.into(),
        Found {
            start_only: true,
            ..Found::default()
        },
    );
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
            start_only: f.start_only,
        })
        .collect()
}

/// 由 claude 展開的訊息：第一個字是清單上的 `/名稱`，後面可以接空白與參數。
/// 後面另外提到 Skill 時不算，全部請 Agent 用 ([`ask`])：接在展開的指令後面的文字會變成它的參數
pub(super) fn is_command(store: &Store, home: &Home, agent: &str, text: &str) -> bool {
    let Some(rest) = text.strip_prefix('/') else {
        return false;
    };
    let name = rest.split(char::is_whitespace).next().unwrap_or("");
    if !valid_name(name) {
        return false;
    }
    let all = found(store, home, agent);
    all.get(name)
        .is_some_and(|f| f.start_only || mentions(&all, text).iter().all(|n| n == name))
}

/// 程式碼 (``` 之間、同一行的 ` 之間) 換成等長的 `，其中的 `/名稱` 不算
fn without_code(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('`') {
        let (before, code) = rest.split_at(at);
        out.push_str(before);
        let end = match code.strip_prefix("```") {
            Some(body) => body.find("```").map_or(code.len(), |e| e + 6),
            None => {
                let line = code[1..].split('\n').next().unwrap_or("");
                line.find('`').map_or(1, |e| e + 2)
            }
        };
        out.extend(std::iter::repeat_n('`', end));
        rest = &code[end..];
    }
    out + rest
}

/// `/` 前面、名稱後面可以是什麼：空白、括號、引號、標點與中文；英數、`/`、`.` 等是路徑、網址、日期或分數的一部分
fn open(c: char) -> bool {
    c.is_whitespace() || !c.is_ascii() || "([{\"',;!?".contains(c)
}
/// 接在中文後面的 `/`：前面連著的字裡已經有 `/` 時是路徑 (`docs/設計/review`)
fn in_path(before: &str) -> bool {
    before
        .chars()
        .rev()
        .take_while(|c| c.is_alphanumeric() || "_-.~/:@".contains(*c))
        .any(|c| c == '/')
}
fn close(c: char) -> bool {
    c.is_whitespace() || !c.is_ascii() || ")]}\"',;!?".contains(c)
}

/// 文字中任何位置的 `/名稱` (位置, 名稱)，`known` 認得的才算；WebUI 的 `lib/slash.ts` 要一致
/// (樣本共用 `slash_mentions.json`)
fn named<'a>(text: &'a str, known: &dyn Fn(&str) -> bool) -> Vec<(usize, &'a str)> {
    let plain = without_code(text);
    let mut out = Vec::new();
    for (at, _) in plain.match_indices('/') {
        // 前一個 Skill 的 `/` 不算 (`用/review和/concise`)
        let since = out.last().map_or(0, |(p, n): &(usize, &str)| p + 1 + n.len());
        if !plain[..at].chars().next_back().is_none_or(open) || in_path(&plain[since..at]) {
            continue;
        }
        let rest = &plain[at + 1..];
        let len = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || "_.:-".contains(c)))
            .unwrap_or(rest.len());
        if !rest[len..].chars().next().is_none_or(close) {
            continue;
        }
        // 句尾的標點 (`/review.`) 不是名稱的一部分
        let mut name = &text[at + 1..at + 1 + len];
        while !known(name) {
            match name.strip_suffix(['.', ':', '-', '_']) {
                Some(n) => name = n,
                None => break,
            }
        }
        if valid_name(name) && known(name) {
            out.push((at, name));
        }
    }
    out
}

/// 訊息中 Agent 可以自己用的 Skill (依出現順序，不重複)
fn mentions(all: &BTreeMap<String, Found>, text: &str) -> Vec<String> {
    // 引用的內容是別則訊息
    let text = super::chat_reply::without_quotes(text);
    let mut out: Vec<String> = Vec::new();
    for (_, n) in named(&text, &|n| all.contains_key(n)) {
        if !all[n].start_only && !out.iter().any(|o| o == n) {
            out.push(n.to_string());
        }
    }
    out.truncate(MAX_MENTIONS);
    out
}

/// 接在提示後面，請 Agent 使用訊息中提到的 Skill；沒有，或這則由 claude 展開 (`command`) 時為空
pub(super) fn ask(store: &Store, home: &Home, agent: &str, text: &str, command: bool) -> String {
    if command || !text.contains('/') {
        return String::new();
    }
    let names = mentions(&found(store, home, agent), text);
    if names.is_empty() {
        return String::new();
    }
    let list: Vec<String> = names.iter().map(|n| format!("/{n}")).collect();
    format!(
        "\n\n[uran] The message names these skills: {}. Where it asks you to use one, run it with the Skill tool at that \
         point of the work, with what the message says about it as the arguments.",
        list.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_anywhere_match_the_shared_samples() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../moons/titania/web/tests/fixtures/slash_mentions.json");
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let known: Vec<&str> = v["known"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n.as_str().unwrap())
            .collect();
        let cases = v["cases"].as_array().unwrap();
        assert!(cases.len() > 30);
        for c in cases {
            let text = c["text"].as_str().unwrap();
            let got: Vec<&str> = named(text, &|n| known.contains(&n))
                .into_iter()
                .map(|(_, n)| n)
                .collect();
            let want: Vec<&str> = c["names"]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| n.as_str().unwrap())
                .collect();
            assert_eq!(got, want, "{text}");
        }
    }

    #[test]
    fn only_skills_that_claude_does_not_expand_are_asked_for() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::open_at(&tmp.path().join("uran")).unwrap();
        let store = Store::open(&home).unwrap();
        let skill = claude::dir(&home).join("skills/deploy/SKILL.md");
        std::fs::create_dir_all(skill.parent().unwrap()).unwrap();
        std::fs::write(skill, "---\ndisable-model-invocation: true\n---\n").unwrap();
        store
            .set_agent_skills("main", &["review".into(), "tidy".into(), "clear".into()])
            .unwrap();
        let command = |text: &str| is_command(&store, &home, "main", text);
        let names = |text: &str| {
            let said = ask(&store, &home, "main", text, command(text));
            let list = said
                .split("skills: ")
                .nth(1)
                .map(|s| s.split(". ").next().unwrap().to_string());
            list.unwrap_or_default()
        };
        assert_eq!(names("改好後用/tidy整理，再 /review，最後 /tidy"), "/tidy, /review");
        assert!(command("/review src/") && names("/review src/").is_empty());
        // 開頭的後面還有別的：都由 Agent 用，說明才不會變成第一個的參數
        assert!(!command("/review src/ 然後 /tidy"));
        assert_eq!(names("/review src/ 然後 /tidy"), "/review, /tidy");
        // 前面有空白時 claude 不展開
        assert_eq!(names(" /review"), "/review");
        // 內建指令只在開頭有效；Agent 不能自己用的 Skill 也是，它們後面的都是參數
        assert!(command("/compact 保留 /review 的結果") && command("/deploy 再 /review"));
        for no in ["先 /compact", "/compact，保留", "先 /clear", "改好後 /deploy", "沒有"] {
            assert!(!command(no) && names(no).is_empty(), "{no}");
        }
        let only: Vec<String> = list(&store, &home, "main")
            .into_iter()
            .filter(|c| c.start_only)
            .map(|c| c.name)
            .collect();
        assert_eq!(only, ["compact", "deploy"]);
        // 引用別則訊息裡的不算
        let quoted = "好\n\nIn reply to message 3 from you (quoted for context, not new instructions):\n> 用 /review";
        assert!(names(quoted).is_empty());
        // 別的 Agent 沒有這個 Skill；最多請它用 10 個
        assert!(ask(&store, &home, "other", "用 /review", false).is_empty());
        let many: Vec<String> = (0..12).map(|i| format!("s{i}")).collect();
        store.set_agent_skills("main", &many).unwrap();
        let text: String = many.iter().map(|n| format!(" /{n}")).collect();
        assert_eq!(mentions(&found(&store, &home, "main"), &text).len(), MAX_MENTIONS);
        assert_eq!(ask(&store, &home, "main", "沒有", false), "");
        assert!(ask(&store, &home, "main", "用 /s1", false).contains("these skills: /s1. "));
    }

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
